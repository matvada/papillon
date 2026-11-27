//! Papillon Monitor: the bow tie in the menu bar and its dashboard
//! (disk, memory, CPU, battery, network, Trash), like CleanMyMac's menu.
//!
//! Built to cost almost nothing while it runs:
//! - native AppKit only (macOS draws the text; no graphics engine),
//! - numbers read straight from the kernel (no subprocesses),
//! - one timer every few seconds, with tolerance so macOS can batch the
//!   wake-up with its own, and no updates while the screen is off,
//! - disk space, which changes slowly, is read once a minute.
//!
//! It is started by Papillon (as a login item) only if the user turns it on.

// On other systems only the shared logic is built (for tests).
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

#[allow(dead_code)] // render() is only used by Papillon itself
mod shared;
mod stats;

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("Papillon Monitor funziona solo su macOS.");
}

#[cfg(target_os = "macos")]
fn main() {
    mac::run();
}

#[cfg(target_os = "macos")]
mod mac {
    use crate::stats::{self, Battery, Config, Sampler, Snapshot};
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject, ProtocolObject, Sel};
    use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBezelStyle, NSBox, NSBoxType, NSButton, NSCellImagePosition, NSColor,
        NSControlSize, NSFont, NSFontWeightBold, NSFontWeightMedium, NSFontWeightRegular, NSFontWeightSemibold, NSImage,
        NSImageSymbolConfiguration, NSImageView, NSLineBreakMode, NSMenu, NSMenuDelegate, NSMenuItem, NSStatusBar, NSStatusItem,
        NSTextAlignment, NSTextField, NSTitlePosition, NSVariableStatusItemLength, NSView, NSWorkspace,
        NSWorkspaceScreensDidSleepNotification, NSWorkspaceScreensDidWakeNotification,
        NSWorkspaceSessionDidBecomeActiveNotification, NSWorkspaceSessionDidResignActiveNotification,
    };
    use objc2_foundation::{
        NSArray, NSData, NSNotification, NSNumber, NSObjectProtocol, NSPoint, NSRect, NSRunLoop, NSRunLoopCommonModes, NSSize,
        NSString, NSTimer, NSURL, NSURLVolumeAvailableCapacityForImportantUsageKey, ns_string,
    };
    use std::cell::{Cell, RefCell};
    use std::ffi::{CString, c_char, c_void};
    use std::path::PathBuf;
    use std::ptr::NonNull;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    use crate::shared::{CONF, LABEL, OPEN_PANE, RELOAD};

    unsafe extern "C" {
        static _dispatch_main_q: c_void;
        fn notify_register_dispatch(
            name: *const c_char,
            out_token: *mut i32,
            queue: *const c_void,
            handler: &block2::Block<dyn Fn(i32)>,
        ) -> u32;
    }

    /// Bow tie for the menu bar: black on transparent, drawn by macOS in
    /// the menu bar's own colour (template image).
    const BOWTIE_TEMPLATE: &[u8] = include_bytes!("../assets/bowtie-template@2x.png");
    /// Gold bow tie for the dashboard's header.
    const BOWTIE_GOLD: &[u8] = include_bytes!("../assets/bowtie-gold@2x.png");

    fn home() -> PathBuf {
        std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
    }

    fn config() -> Config {
        let p = home().join(CONF);
        Config::parse(&std::fs::read_to_string(p).unwrap_or_default())
    }

    /// Papillon.app, found from where this helper lives inside it:
    /// Papillon.app/Contents/Library/LoginItems/Papillon Monitor.app/Contents/MacOS/…
    fn main_app() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        exe.ancestors()
            .filter(|p| p.extension().is_some_and(|e| e == "app"))
            .nth(1)
            .map(PathBuf::from)
    }

    fn open_path(path: &str) {
        let url = NSURL::fileURLWithPath(&NSString::from_str(path));
        NSWorkspace::sharedWorkspace().openURL(&url);
    }

    /// Opens Papillon on one section ("junk", "health"…): the name is left in
    /// a small file that Papillon picks up as soon as it shows.
    fn open_papillon(pane: Option<&str>) {
        if let Some(pane) = pane {
            let p = home().join(OPEN_PANE);
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(p, pane);
        }
        if let Some(app) = main_app() {
            open_path(&app.to_string_lossy());
        }
    }

    /// Free space the way Finder counts it (includes purgeable space).
    fn disk_free() -> Option<u64> {
        let url = NSURL::fileURLWithPath(ns_string!("/"));
        let key = unsafe { NSURLVolumeAvailableCapacityForImportantUsageKey };
        let keys = NSArray::from_slice(&[key]);
        let found = url
            .resourceValuesForKeys_error(&keys)
            .ok()
            .and_then(|d| d.objectForKey(key))
            .and_then(|v| v.downcast::<NSNumber>().ok())
            .map(|n| n.longLongValue())
            .filter(|&n| n > 0)
            .map(|n| n as u64);
        found.or_else(stats::disk_free_plain)
    }

    // ----- Trash size, measured on a background thread -----

    const UNKNOWN: u64 = u64::MAX;
    const NO_ACCESS: u64 = u64::MAX - 1;
    static TRASH: AtomicU64 = AtomicU64::new(UNKNOWN);
    static TRASH_BUSY: AtomicBool = AtomicBool::new(false);

    fn measure_trash() {
        if TRASH_BUSY.swap(true, Ordering::SeqCst) {
            return;
        }
        std::thread::spawn(|| {
            let v = stats::trash_size(&home().join(".Trash")).unwrap_or(NO_ACCESS);
            TRASH.store(v, Ordering::SeqCst);
            TRASH_BUSY.store(false, Ordering::SeqCst);
        });
    }

    /// Everything the monitor keeps between updates. Lives on the main thread.
    struct Monitor {
        mtm: MainThreadMarker,
        item: Retained<NSStatusItem>,
        menu: Retained<NSMenu>,
        dash: Dashboard,
        footer: Retained<NSTextField>,
        sampler: RefCell<Sampler>,
        config: Cell<Config>,
        disk: Cell<Option<u64>>,
        disk_size: Cell<Option<u64>>,
        disk_at: Cell<f64>,
        cpu: Cell<f64>,
        /// Last network totals and when they were read.
        net_prev: Cell<Option<(u64, u64, f64)>>,
        /// Download and upload speed, bytes per second.
        net_rate: Cell<(f64, f64)>,
        battery: RefCell<Option<Battery>>,
        battery_at: Cell<f64>,
        title: RefCell<String>,
        timer: RefCell<Option<Retained<NSTimer>>>,
        asleep: Cell<bool>,
        menu_open: Cell<bool>,
    }

    thread_local! {
        static MONITOR: RefCell<Option<Rc<Monitor>>> = const { RefCell::new(None) };
    }

    fn with_monitor(f: impl FnOnce(&Rc<Monitor>)) {
        if let Some(m) = MONITOR.with(|m| m.borrow().clone()) {
            f(&m);
        }
    }

    fn now() -> f64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0)
    }

    impl Monitor {
        /// Takes a new sample and redraws. Called once per interval.
        fn tick(&self) {
            if self.asleep.get() {
                return;
            }
            self.cpu.set(self.sampler.borrow_mut().cpu());
            // Disk space changes slowly: every 30 s is plenty.
            if now() - self.disk_at.get() > 30.0 {
                self.disk_at.set(now());
                self.disk.set(disk_free());
            }
            if let Some((rx, tx)) = stats::net_totals() {
                let t = now();
                if let Some((prx, ptx, pt)) = self.net_prev.get() {
                    let dt = (t - pt).max(0.1);
                    // The kernel's counters are 32-bit and wrap: a step back counts as 0.
                    let d = |a: u64, b: u64| if a >= b { (a - b) as f64 / dt } else { 0.0 };
                    self.net_rate.set((d(rx, prx), d(tx, ptx)));
                }
                self.net_prev.set(Some((rx, tx, t)));
            }
            if self.menu_open.get() && now() - self.battery_at.get() > 30.0 {
                self.refresh_slow();
            }
            self.redraw();
        }

        /// The readings that cost a little more: only while the dashboard is open.
        fn refresh_slow(&self) {
            self.battery_at.set(now());
            *self.battery.borrow_mut() = stats::battery();
            measure_trash();
        }

        fn trash(&self) -> Option<u64> {
            match TRASH.load(Ordering::SeqCst) {
                UNKNOWN | NO_ACCESS => None,
                v => Some(v),
            }
        }

        /// Updates the menu-bar text, and the dashboard only while it's open.
        fn redraw(&self) {
            let s = self.sampler.borrow();
            let (used, total, p) = (s.ram_used(), s.ram_total, stats::pressure());
            let title = stats::title(&self.config.get(), self.cpu.get(), used, total, self.disk.get(), p);
            // Redrawing costs more than sampling: skip it when nothing changed.
            if *self.title.borrow() != title {
                if let Some(button) = self.item.button(self.mtm) {
                    button.setTitle(&NSString::from_str(&if title.is_empty() {
                        title.clone()
                    } else {
                        format!(" {title}")
                    }));
                }
                *self.title.borrow_mut() = title;
            }
            if !self.menu_open.get() {
                return;
            }
            let d = &self.dash;
            let warn = NSColor::systemOrangeColor();
            let bad = NSColor::systemRedColor();

            // Disk
            match (self.disk.get(), self.disk_size.get()) {
                (Some(free), Some(size)) if size > 0 => {
                    let share = 1.0 - free as f64 / size as f64;
                    let tint = (share > 0.9).then(|| warn.clone());
                    d.disk.show(
                        &format!("{} liberi", stats::fmt_bytes(free)),
                        &format!("su {}", stats::fmt_bytes(size)),
                        share,
                        tint.as_deref(),
                    );
                }
                (Some(free), _) => d.disk.show(&format!("{} liberi", stats::fmt_bytes(free)), "", 0.0, None),
                _ => d.disk.show("—", "", 0.0, None),
            }

            // Memory, in the same units as Activity Monitor (8.00 GB).
            let gb = |b: u64| b as f64 / 1_073_741_824.0;
            let tint = match p {
                stats::Pressure::Normal => None,
                stats::Pressure::Warning => Some(warn.clone()),
                stats::Pressure::Critical => Some(bad.clone()),
            };
            d.memory.show(
                &format!("{:.1} GB usati", gb(used)).replace('.', ","),
                &format!("su {:.0} GB · pressione {}", gb(total), p.label()),
                if total > 0 { used as f64 / total as f64 } else { 0.0 },
                tint.as_deref(),
            );

            // CPU
            let cpu = self.cpu.get();
            let mut load = [0f64; 3];
            let caption = if unsafe { libc::getloadavg(load.as_mut_ptr(), 3) } > 0 {
                format!("carico medio {:.1}", load[0]).replace('.', ",")
            } else {
                String::new()
            };
            let tint = (cpu >= 90.0).then(|| warn.clone());
            d.cpu.show(&format!("{cpu:.0}%"), &caption, cpu / 100.0, tint.as_deref());

            // Battery
            match &*self.battery.borrow() {
                Some(b) => {
                    let tint = (!b.on_ac && b.pct <= 15).then(|| bad.clone());
                    d.battery.show(
                        &format!("{}%", b.pct),
                        &b.caption(),
                        f64::from(b.pct) / 100.0,
                        tint.as_deref(),
                    );
                }
                None => d.battery.show("Alimentatore", "nessuna batteria", 1.0, None),
            }

            // Network
            let (down, up) = self.net_rate.get();
            d.network.show(
                &format!("↓ {}", stats::fmt_rate(down)),
                &format!("↑ {}", stats::fmt_rate(up)),
                0.0,
                None,
            );

            // Trash
            match TRASH.load(Ordering::SeqCst) {
                NO_ACCESS => d.trash.show("—", "serve l'accesso al disco", 0.0, None),
                UNKNOWN => d.trash.show("…", "lo sto misurando", 0.0, None),
                0 => d.trash.show("Vuoto", "niente da eliminare", 0.0, None),
                v => d.trash.show(&stats::fmt_bytes(v), "nel Cestino", 0.0, None),
            }

            // Header: all well, or what needs attention.
            let snap = Snapshot {
                cpu,
                pressure: Some(p),
                disk_free: self.disk.get(),
                disk_total: self.disk_size.get(),
                trash: self.trash(),
                battery: self.battery.borrow().clone(),
            };
            let issues = stats::issues(&snap);
            let (text, color) = match issues.len() {
                0 => ("Il tuo Mac è in ordine".to_string(), NSColor::systemGreenColor()),
                1 => (issues[0].clone(), warn.clone()),
                n => (format!("{} · e altre {}", issues[0], n - 1), warn.clone()),
            };
            d.status.setStringValue(&NSString::from_str(&text));
            d.dot.setFillColor(&color);

            self.footer.setStringValue(&NSString::from_str(&format!(
                "Il cruscotto usa {:.1} MB · {}",
                stats::own_memory() as f64 / 1e6,
                match self.config.get().interval {
                    1 => "aggiornato in tempo reale".to_string(),
                    n => format!("aggiornato ogni {n} s"),
                }
            )));
        }

        /// (Re)starts the update timer at the configured interval.
        fn schedule(self: &Rc<Self>) {
            if let Some(old) = self.timer.borrow_mut().take() {
                old.invalidate();
            }
            let interval = f64::from(self.config.get().interval);
            let me = Rc::downgrade(self);
            let tick = RcBlock::new(move |_: NonNull<NSTimer>| {
                if let Some(m) = me.upgrade() {
                    m.tick();
                }
            });
            let timer = unsafe { NSTimer::timerWithTimeInterval_repeats_block(interval, true, &tick) };
            // A little slack lets macOS batch our wake-up with its own.
            timer.setTolerance(interval * 0.1);
            // "Common modes" keeps it running while the menu is open, too.
            unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };
            *self.timer.borrow_mut() = Some(timer);
        }

        /// Gives the item a fixed width, wide enough for the largest numbers.
        ///
        /// Most of the monitor's CPU time is macOS redrawing the menu-bar
        /// item after each change. With a variable width, every change also
        /// resized the item and re-ran the menu bar's layout; with a fixed
        /// width only the text is redrawn.
        fn fix_width(&self) {
            let Some(button) = self.item.button(self.mtm) else { return };
            let widest = stats::title(
                &self.config.get(),
                100.0,
                100,
                100,
                Some(999_000_000_000),
                stats::Pressure::Warning,
            );
            if widest.is_empty() {
                button.setImagePosition(NSCellImagePosition::ImageOnly);
                button.setTitle(ns_string!(""));
            } else {
                button.setImagePosition(NSCellImagePosition::ImageLeft);
                button.setTitle(&NSString::from_str(&format!(" {widest}")));
            }
            let w = button.fittingSize().width;
            self.item.setLength(w.ceil() + 4.0);
            self.title.borrow_mut().clear(); // force the real text on the next redraw
            self.title.borrow_mut().push('\u{0}');
        }

        /// Nobody can see the menu bar (screen off, or another user's
        /// session in front): stop the timer completely, so the Mac isn't
        /// woken every second for nothing.
        fn pause(&self) {
            self.asleep.set(true);
            if let Some(t) = self.timer.borrow_mut().take() {
                t.invalidate();
            }
        }

        fn resume(self: &Rc<Self>) {
            if !self.asleep.replace(false) {
                return;
            }
            self.disk_at.set(0.0); // refresh disk space at once
            self.net_prev.set(None);
            self.schedule();
            self.tick();
        }

        /// New settings from Papillon: apply at once, no restart.
        fn reload(self: &Rc<Self>) {
            let old = self.config.get();
            let new = config();
            self.config.set(new);
            if new.interval != old.interval && !self.asleep.get() {
                self.schedule();
            }
            self.fix_width();
            self.redraw();
        }

        fn close_menu(&self) {
            self.menu.cancelTracking();
        }
    }

    define_class!(
        // Receives the dashboard's clicks and the menu's open/close events.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "PapillonMonitorActions"]
        struct Actions;

        unsafe impl NSObjectProtocol for Actions {}

        unsafe impl NSMenuDelegate for Actions {
            #[unsafe(method(menuWillOpen:))]
            fn menu_will_open(&self, _menu: &NSMenu) {
                with_monitor(|m| {
                    m.menu_open.set(true);
                    m.refresh_slow();
                    m.redraw();
                });
            }

            #[unsafe(method(menuDidClose:))]
            fn menu_did_close(&self, _menu: &NSMenu) {
                with_monitor(|m| m.menu_open.set(false));
            }
        }

        impl Actions {
            #[unsafe(method(openPapillon:))]
            fn open_papillon_action(&self, _sender: Option<&AnyObject>) {
                with_monitor(|m| m.close_menu());
                open_papillon(None);
            }

            #[unsafe(method(smartScan:))]
            fn smart_scan(&self, _sender: Option<&AnyObject>) {
                with_monitor(|m| m.close_menu());
                open_papillon(Some("smart"));
            }

            #[unsafe(method(cleanDisk:))]
            fn clean_disk(&self, _sender: Option<&AnyObject>) {
                with_monitor(|m| m.close_menu());
                open_papillon(Some("junk"));
            }

            #[unsafe(method(macHealth:))]
            fn mac_health(&self, _sender: Option<&AnyObject>) {
                with_monitor(|m| m.close_menu());
                open_papillon(Some("health"));
            }

            #[unsafe(method(activityMonitor:))]
            fn activity_monitor(&self, _sender: Option<&AnyObject>) {
                with_monitor(|m| m.close_menu());
                open_path("/System/Applications/Utilities/Activity Monitor.app");
            }

            /// Asks Finder to empty the Trash, so it's the same as doing it
            /// by hand (Finder asks to confirm if the user wants it to).
            #[unsafe(method(emptyTrash:))]
            fn empty_trash(&self, _sender: Option<&AnyObject>) {
                with_monitor(|m| m.close_menu());
                std::thread::spawn(|| {
                    let _ = std::process::Command::new("/usr/bin/osascript")
                        .args(["-e", "tell application \"Finder\" to empty trash"])
                        .status();
                    TRASH.store(UNKNOWN, Ordering::SeqCst);
                    measure_trash();
                });
            }

            /// Removes the login item and quits. Papillon can turn it back on.
            #[unsafe(method(turnOff:))]
            fn turn_off(&self, _sender: Option<&AnyObject>) {
                let plist = home().join(format!("Library/LaunchAgents/{LABEL}.plist"));
                let _ = std::fs::remove_file(&plist);
                // Tell launchd to forget us, without waiting for the answer.
                let _ = std::process::Command::new("/bin/launchctl")
                    .args(["remove", LABEL])
                    .spawn();
                std::process::exit(0);
            }
        }
    );

    impl Actions {
        fn new(mtm: MainThreadMarker) -> Retained<Self> {
            unsafe { msg_send![Self::alloc(mtm), init] }
        }
    }

    // ----- The dashboard -----
    //
    // One view inside the menu, laid out like CleanMyMac's: a header with
    // the Mac's state and a Smart Scan button, then a grid of cards. Plain
    // views never highlight on hover, so only the buttons look clickable.
    // Coordinates start at the bottom left, as AppKit's do.

    const WIDTH: f64 = 360.0;
    const SIDE: f64 = 14.0;
    const GAP: f64 = 8.0;
    const HEADER_H: f64 = 70.0;
    const CARD_W: f64 = (WIDTH - 2.0 * SIDE - GAP) / 2.0;
    const CARD_H: f64 = 104.0;
    const ROWS: f64 = 3.0;
    const GRID_H: f64 = ROWS * CARD_H + (ROWS - 1.0) * GAP;
    const DASH_H: f64 = HEADER_H + GRID_H + 12.0;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
        NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
    }

    fn label(mtm: MainThreadMarker, text: &str, font: &NSFont, color: &NSColor, frame: NSRect) -> Retained<NSTextField> {
        let l = NSTextField::labelWithString(&NSString::from_str(text), mtm);
        l.setFont(Some(font));
        l.setTextColor(Some(color));
        l.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        l.setFrame(frame);
        l
    }

    /// A filled, rounded rectangle (cards, bars, the status dot).
    fn rounded(mtm: MainThreadMarker, color: &NSColor, frame: NSRect, radius: f64) -> Retained<NSBox> {
        let b = NSBox::initWithFrame(NSBox::alloc(mtm), frame);
        b.setBoxType(NSBoxType::Custom);
        b.setTitlePosition(NSTitlePosition::NoTitle);
        b.setBorderWidth(0.0);
        b.setCornerRadius(radius);
        b.setFillColor(color);
        b.setContentViewMargins(NSSize::new(0.0, 0.0));
        b
    }

    fn button(mtm: MainThreadMarker, title: &str, action: Sel, target: &Actions, frame: NSRect) -> Retained<NSButton> {
        let b = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(title), Some(target), Some(action), mtm) };
        b.setBezelStyle(NSBezelStyle::Push);
        b.setControlSize(NSControlSize::Small);
        b.setFont(Some(&NSFont::systemFontOfSize_weight(11.0, unsafe { NSFontWeightMedium })));
        b.setFrame(frame);
        b
    }

    /// A PNG drawn at 2× for Retina, shown at `w`×`h` points.
    fn png(bytes: &[u8], w: f64, h: f64, template: bool) -> Option<Retained<NSImage>> {
        let data = NSData::with_bytes(bytes);
        let img = NSImage::initWithData(NSImage::alloc(), &data)?;
        img.setSize(NSSize::new(w, h));
        img.setTemplate(template);
        Some(img)
    }

    fn gold() -> Retained<NSColor> {
        NSColor::colorWithSRGBRed_green_blue_alpha(0xd8 as f64 / 255.0, 0xb0 as f64 / 255.0, 0x62 as f64 / 255.0, 1.0)
    }

    /// One card: coloured icon and name, a big value, a caption, a thin bar
    /// and, for some, a button.
    struct Card {
        value: Retained<NSTextField>,
        caption: Retained<NSTextField>,
        fill: Option<Retained<NSBox>>,
        bar_w: f64,
        tint: Retained<NSColor>,
    }

    impl Card {
        #[allow(clippy::too_many_arguments)]
        fn new(
            mtm: MainThreadMarker,
            parent: &NSView,
            col: usize,
            row: usize,
            symbol: &str,
            tint: Retained<NSColor>,
            name: &str,
            bar: bool,
            action: Option<(&str, Sel, &Actions)>,
        ) -> Self {
            let x = SIDE + col as f64 * (CARD_W + GAP);
            // row 0 is the top row
            let y = 12.0 + (ROWS - 1.0 - row as f64) * (CARD_H + GAP);
            let card = NSView::initWithFrame(NSView::alloc(mtm), rect(x, y, CARD_W, CARD_H));
            card.addSubview(&rounded(
                mtm,
                &NSColor::quaternaryLabelColor().colorWithAlphaComponent(0.35),
                rect(0.0, 0.0, CARD_W, CARD_H),
                12.0,
            ));

            if let Some(img) = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(symbol), None) {
                let icon = NSImageView::imageViewWithImage(&img, mtm);
                let config = NSImageSymbolConfiguration::configurationWithPointSize_weight(13.0, unsafe { NSFontWeightSemibold });
                icon.setSymbolConfiguration(Some(&config));
                icon.setContentTintColor(Some(&tint));
                icon.setFrame(rect(10.0, CARD_H - 28.0, 20.0, 18.0));
                card.addSubview(&icon);
            }
            let name_font = NSFont::systemFontOfSize_weight(12.0, unsafe { NSFontWeightMedium });
            card.addSubview(&label(
                mtm,
                name,
                &name_font,
                &NSColor::secondaryLabelColor(),
                rect(34.0, CARD_H - 27.0, CARD_W - 44.0, 16.0),
            ));

            let value_font = NSFont::monospacedDigitSystemFontOfSize_weight(17.0, unsafe { NSFontWeightSemibold });
            let value = label(
                mtm,
                "…",
                &value_font,
                &NSColor::labelColor(),
                rect(10.0, CARD_H - 54.0, CARD_W - 20.0, 22.0),
            );
            card.addSubview(&value);

            let cap_font = NSFont::systemFontOfSize_weight(11.0, unsafe { NSFontWeightRegular });
            let caption = label(
                mtm,
                "",
                &cap_font,
                &NSColor::secondaryLabelColor(),
                rect(10.0, CARD_H - 71.0, CARD_W - 20.0, 15.0),
            );
            card.addSubview(&caption);

            let mut bar_w = CARD_W - 20.0;
            if let Some((title, sel, target)) = action {
                let bw = 72.0;
                card.addSubview(&button(mtm, title, sel, target, rect(CARD_W - 10.0 - bw, 7.0, bw, 22.0)));
                bar_w -= bw + 8.0;
            }
            let fill = bar.then(|| {
                card.addSubview(&rounded(
                    mtm,
                    &NSColor::quaternaryLabelColor(),
                    rect(10.0, 15.0, bar_w, 5.0),
                    2.5,
                ));
                let f = rounded(mtm, &tint, rect(10.0, 15.0, 0.0, 5.0), 2.5);
                card.addSubview(&f);
                f
            });
            parent.addSubview(&card);
            Card {
                value,
                caption,
                fill,
                bar_w,
                tint,
            }
        }

        /// New readings; `share` is how full the bar is (0–1). The bar keeps
        /// the card's colour unless `warn` gives a warning colour.
        fn show(&self, value: &str, caption: &str, share: f64, warn: Option<&NSColor>) {
            self.value.setStringValue(&NSString::from_str(value));
            self.caption.setStringValue(&NSString::from_str(caption));
            if let Some(fill) = &self.fill {
                let mut f = fill.frame();
                f.size.width = (share.clamp(0.0, 1.0) * self.bar_w).round();
                fill.setFrame(f);
                fill.setFillColor(warn.unwrap_or(&self.tint));
            }
        }
    }

    struct Dashboard {
        status: Retained<NSTextField>,
        dot: Retained<NSBox>,
        disk: Card,
        memory: Card,
        cpu: Card,
        battery: Card,
        network: Card,
        trash: Card,
    }

    fn dashboard(mtm: MainThreadMarker, menu: &NSMenu, actions: &Actions) -> Dashboard {
        let view = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, WIDTH, DASH_H));
        let item = NSMenuItem::new(mtm);
        item.setView(Some(&view));
        menu.addItem(&item);

        // Header: bow tie, name, the Mac's state, Smart Scan.
        let top = DASH_H - HEADER_H;
        if let Some(img) = png(BOWTIE_GOLD, 32.0, 20.0, false) {
            let iv = NSImageView::imageViewWithImage(&img, mtm);
            iv.setFrame(rect(SIDE, top + 30.0, 32.0, 20.0));
            view.addSubview(&iv);
        }
        let name_font = NSFont::systemFontOfSize_weight(16.0, unsafe { NSFontWeightBold });
        view.addSubview(&label(
            mtm,
            "Papillon",
            &name_font,
            &NSColor::labelColor(),
            rect(SIDE + 42.0, top + 37.0, 120.0, 20.0),
        ));
        let dot = rounded(
            mtm,
            &NSColor::systemGreenColor(),
            rect(SIDE + 43.0, top + 22.0, 7.0, 7.0),
            3.5,
        );
        view.addSubview(&dot);
        let status_font = NSFont::systemFontOfSize_weight(12.0, unsafe { NSFontWeightRegular });
        let status = label(
            mtm,
            "Controllo…",
            &status_font,
            &NSColor::secondaryLabelColor(),
            rect(SIDE + 55.0, top + 17.0, WIDTH - 2.0 * SIDE - 55.0 - 128.0, 16.0),
        );
        view.addSubview(&status);
        let scan = button(
            mtm,
            "Scansione rapida",
            sel!(smartScan:),
            actions,
            rect(WIDTH - SIDE - 122.0, top + 24.0, 122.0, 26.0),
        );
        scan.setControlSize(NSControlSize::Regular);
        scan.setBezelColor(Some(&gold()));
        view.addSubview(&scan);

        let disk = Card::new(
            mtm,
            &view,
            0,
            0,
            "internaldrive",
            NSColor::systemBlueColor(),
            "Disco",
            true,
            Some(("Pulisci", sel!(cleanDisk:), actions)),
        );
        let memory = Card::new(
            mtm,
            &view,
            1,
            0,
            "memorychip",
            NSColor::systemPurpleColor(),
            "Memoria",
            true,
            Some(("Dettagli", sel!(activityMonitor:), actions)),
        );
        let cpu = Card::new(mtm, &view, 0, 1, "cpu", NSColor::systemTealColor(), "CPU", true, None);
        let battery = Card::new(
            mtm,
            &view,
            1,
            1,
            "battery.75percent",
            NSColor::systemGreenColor(),
            "Batteria",
            true,
            Some(("Salute", sel!(macHealth:), actions)),
        );
        let network = Card::new(mtm, &view, 0, 2, "network", NSColor::systemIndigoColor(), "Rete", false, None);
        let trash = Card::new(
            mtm,
            &view,
            1,
            2,
            "trash",
            NSColor::systemPinkColor(),
            "Cestino",
            false,
            Some(("Svuota", sel!(emptyTrash:), actions)),
        );
        Dashboard {
            status,
            dot,
            disk,
            memory,
            cpu,
            battery,
            network,
            trash,
        }
    }

    fn action_item(mtm: MainThreadMarker, menu: &NSMenu, title: &str, action: Sel, target: &Actions) {
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(title),
                Some(action),
                ns_string!(""),
            )
        };
        unsafe { item.setTarget(Some(target)) };
        menu.addItem(&item);
    }

    pub fn run() {
        let mtm = MainThreadMarker::new().expect("must start on the main thread");
        let app = NSApplication::sharedApplication(mtm);
        // No Dock icon, no app menu: just the bow tie in the menu bar.
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

        // The real width is set by fix_width() once the font is in place.
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        if let Some(button) = item.button(mtm) {
            // Digits of equal width, so the item doesn't wobble as numbers change.
            let font = NSFont::monospacedDigitSystemFontOfSize_weight(12.0, unsafe { NSFontWeightRegular });
            button.setFont(Some(&font));
            if let Some(img) = png(BOWTIE_TEMPLATE, 22.0, 14.0, true) {
                button.setImage(Some(&img));
            }
            button.setImagePosition(NSCellImagePosition::ImageOnly);
        }

        let actions = Actions::new(mtm);
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        menu.setDelegate(Some(ProtocolObject::from_ref(&*actions)));
        let dash = dashboard(mtm, &menu, &actions);
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        let footer_view = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, WIDTH, 22.0));
        let footer_item = NSMenuItem::new(mtm);
        footer_item.setView(Some(&footer_view));
        menu.addItem(&footer_item);
        let footer_font = NSFont::systemFontOfSize_weight(11.0, unsafe { NSFontWeightRegular });
        let footer = label(
            mtm,
            "",
            &footer_font,
            &NSColor::tertiaryLabelColor(),
            rect(SIDE, 4.0, WIDTH - 2.0 * SIDE, 14.0),
        );
        footer.setAlignment(NSTextAlignment::Left);
        footer_view.addSubview(&footer);
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        action_item(mtm, &menu, "Apri Papillon", sel!(openPapillon:), &actions);
        action_item(mtm, &menu, "Disattiva il cruscotto", sel!(turnOff:), &actions);
        item.setMenu(Some(&menu));

        let m = Rc::new(Monitor {
            mtm,
            item,
            menu,
            dash,
            footer,
            sampler: RefCell::new(Sampler::new()),
            config: Cell::new(config()),
            disk: Cell::new(disk_free()),
            disk_size: Cell::new(stats::disk_total()),
            disk_at: Cell::new(now()),
            cpu: Cell::new(0.0),
            net_prev: Cell::new(None),
            net_rate: Cell::new((0.0, 0.0)),
            battery: RefCell::new(None),
            battery_at: Cell::new(0.0),
            title: RefCell::new(String::new()),
            timer: RefCell::new(None),
            asleep: Cell::new(false),
            menu_open: Cell::new(false),
        });
        MONITOR.with(|g| *g.borrow_mut() = Some(m.clone()));
        m.fix_width();
        m.tick();
        m.schedule();

        // Settings changed in Papillon: apply instantly. Costs nothing until it fires.
        let reload = RcBlock::new(|_token: i32| with_monitor(|m| m.reload()));
        let name = CString::new(RELOAD).unwrap();
        let mut token = 0;
        unsafe { notify_register_dispatch(name.as_ptr(), &mut token, &_dispatch_main_q, &reload) };

        // Stop entirely while the displays sleep or another user's session is
        // in front; catch up the moment the menu bar is visible again.
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        let pause = RcBlock::new(|_: NonNull<NSNotification>| with_monitor(|m| m.pause()));
        let resume = RcBlock::new(|_: NonNull<NSNotification>| with_monitor(|m| m.resume()));
        let _observers: Vec<_> = unsafe {
            [
                (NSWorkspaceScreensDidSleepNotification, &pause),
                (NSWorkspaceSessionDidResignActiveNotification, &pause),
                (NSWorkspaceScreensDidWakeNotification, &resume),
                (NSWorkspaceSessionDidBecomeActiveNotification, &resume),
            ]
            .into_iter()
            .map(|(name, block)| center.addObserverForName_object_queue_usingBlock(Some(name), None, None, block))
            .collect()
        };

        app.run();
    }
}
