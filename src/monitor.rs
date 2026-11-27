//! Menu Bar Monitor: turns the tiny helper app on or off and sets what it shows.
//!
//! The helper ("Papillon Monitor.app", inside Papillon.app) runs on its own as
//! a login item, so Papillon itself never has to stay open. It is off until
//! the user turns it on here, and turning it off removes it completely.
use crate::fsutil;
use crate::job::{self, Job};
use crate::theme::{self, Palette, icon};
use eframe::egui::{self, Color32, Ui};
use std::path::PathBuf;
use std::process::Command;

use crate::shared::RELOAD;
pub use crate::shared::{CONF, Config, LABEL};

/// What the menu bar will look like (with example numbers).
trait Preview {
    fn preview(&self) -> String;
}

impl Preview for Config {
    /// What the menu bar will look like (with example numbers).
    fn preview(&self) -> String {
        let mut v = Vec::new();
        if self.cpu {
            v.push("CPU 12%");
        }
        if self.ram {
            v.push("RAM 61%");
        }
        if self.disk {
            v.push("120 GB liberi");
        }
        v.join("  ")
    }
}

fn conf_path() -> PathBuf {
    fsutil::home().join(CONF)
}

fn plist_path() -> PathBuf {
    fsutil::home().join(format!("Library/LaunchAgents/{LABEL}.plist"))
}

/// The helper's executable inside this copy of Papillon.app.
fn helper_exe() -> Option<PathBuf> {
    let contents = std::env::current_exe().ok()?.parent()?.parent()?.to_path_buf();
    let exe = contents.join("Library/LoginItems/Papillon Monitor.app/Contents/MacOS/papillon-monitor");
    exe.exists().then_some(exe)
}

fn uid() -> u32 {
    unsafe { libc::getuid() }
}

fn launchctl(args: &[&str]) -> bool {
    Command::new("/bin/launchctl")
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub fn is_on() -> bool {
    plist_path().exists()
}

/// The login item that starts the helper at login (and now).
fn login_item(exe: &std::path::Path) -> plist::Value {
    let mut d = plist::Dictionary::new();
    d.insert("Label".into(), LABEL.into());
    d.insert(
        "ProgramArguments".into(),
        plist::Value::Array(vec![exe.to_string_lossy().into_owned().into()]),
    );
    d.insert("RunAtLoad".into(), true.into());
    // Start again only if it crashed, never after "Turn Off".
    let mut keep = plist::Dictionary::new();
    keep.insert("SuccessfulExit".into(), false.into());
    d.insert("KeepAlive".into(), plist::Value::Dictionary(keep));
    d.insert("LimitLoadToSessionType".into(), "Aqua".into());
    plist::Value::Dictionary(d)
}

/// A login item must point at a copy of Papillon that will still be there
/// after a restart. Apps opened from Downloads are run by macOS from a hidden
/// temporary folder ("App Translocation"), and disk images get unmounted.
fn install_problem(exe: &std::path::Path) -> Option<&'static str> {
    let p = exe.to_string_lossy();
    if p.contains("/AppTranslocation/") || p.starts_with("/Volumes/") || p.starts_with("/private/var/folders/") {
        Some("Sposta Papillon nella cartella Applicazioni, aprilo da lì e poi attiva il cruscotto.")
    } else {
        None
    }
}

fn turn_on() -> Result<(), String> {
    let exe = helper_exe().ok_or("Questa copia di Papillon non include il monitor. Installa l'ultima versione.")?;
    if let Some(problem) = install_problem(&exe) {
        return Err(problem.into());
    }
    let path = plist_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    login_item(&exe)
        .to_file_xml(&path)
        .map_err(|e| format!("Impossibile salvare l'elemento login: {e}"))?;
    let domain = format!("gui/{}", uid());
    let _ = launchctl(&["bootout", &format!("{domain}/{LABEL}")]);
    if launchctl(&["bootstrap", &domain, &path.to_string_lossy()]) {
        remember_version();
        Ok(())
    } else {
        let _ = std::fs::remove_file(&path);
        Err("macOS non ha avviato il monitor. Riprova o controlla Impostazioni di Sistema › Generali › Elementi login.".into())
    }
}

/// Records which Papillon version started the monitor.
fn version_path() -> PathBuf {
    conf_path().with_file_name("monitor.version")
}

fn remember_version() {
    let _ = std::fs::write(version_path(), env!("CARGO_PKG_VERSION"));
}

/// The running monitor is older than the helper inside this Papillon: the
/// app was updated (new version), or rebuilt/re-copied after it started.
fn running_is_outdated(exe: &std::path::Path) -> bool {
    let recorded = std::fs::read_to_string(version_path()).unwrap_or_default();
    if recorded.trim() != env!("CARGO_PKG_VERSION") {
        return true;
    }
    let changed = std::fs::metadata(exe)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs());
    match (crate::health::find_process("papillon-monitor"), changed) {
        (Some(p), Some(c)) => c > p.started,
        _ => false,
    }
}

fn turn_off() {
    let _ = launchctl(&["bootout", &format!("gui/{}/{LABEL}", uid())]);
    let _ = std::fs::remove_file(plist_path());
}

/// Tells a running monitor to re-read its settings. Instant, never blocks:
/// a Darwin notification, which the monitor receives at no cost while idle.
fn notify_monitor() {
    let _name = RELOAD;
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn notify_post(name: *const std::ffi::c_char) -> u32;
        }
        let name = std::ffi::CString::new(RELOAD).unwrap();
        unsafe { notify_post(name.as_ptr()) };
    }
}

/// If Papillon was moved or updated, point the login item at this copy and
/// restart the monitor, so it never keeps running an old version until logout.
pub fn repair_on_launch() {
    if !is_on() {
        first_launch_turn_on();
        return;
    }
    let Some(exe) = helper_exe() else { return };
    if install_problem(&exe).is_some() {
        return; // never point the login item at a temporary copy
    }
    let current = plist::Value::from_file(plist_path()).ok().and_then(|v| {
        v.as_dictionary()?
            .get("ProgramArguments")?
            .as_array()?
            .first()?
            .as_string()
            .map(PathBuf::from)
    });
    if current.as_deref() != Some(exe.as_path()) {
        let _ = turn_on();
    } else if running_is_outdated(&exe) {
        // Already in the background: restarting it here never blocks the UI.
        let _ = launchctl(&["kickstart", "-k", &format!("gui/{}/{LABEL}", uid())]);
        remember_version();
    }
}

/// Like CleanMyMac, the menu-bar dashboard comes on by itself the first
/// time Papillon runs from a lasting place (Applications). Only once: if the
/// user turns it off later, it stays off.
fn first_launch_turn_on() {
    let marker = conf_path().with_file_name("monitor.offered");
    if marker.exists() {
        return;
    }
    let Some(exe) = helper_exe() else { return };
    if install_problem(&exe).is_some() {
        return; // try again when it runs from Applications
    }
    if let Some(dir) = marker.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&marker, "");
    let _ = turn_on();
}

/// What a poll of the helper finds, measured from outside without starting
/// any programs.
#[derive(Clone, Copy)]
struct Probe {
    /// Its login item exists (it is switched on).
    on: bool,
    running: Option<crate::health::Proc>,
    /// Memory as Activity Monitor counts it.
    memory: Option<u64>,
    at: std::time::Instant,
}

fn probe() -> Probe {
    let running = crate::health::find_process("papillon-monitor");
    Probe {
        on: is_on(),
        memory: running.and_then(|p| footprint(p.pid)),
        running,
        at: std::time::Instant::now(),
    }
}

/// Activity Monitor's memory figure for a process (see stats.rs).
#[cfg(target_os = "macos")]
fn footprint(pid: i32) -> Option<u64> {
    crate::health::footprint(pid)
}

#[cfg(not(target_os = "macos"))]
fn footprint(_pid: i32) -> Option<u64> {
    None
}

/// CPU % between two probes of the same process.
fn cpu_between(a: &Probe, b: &Probe) -> Option<f32> {
    let (pa, pb) = (a.running?, b.running?);
    let wall = b.at.duration_since(a.at).as_nanos() as f64;
    (pa.pid == pb.pid && wall > 0.0).then(|| (pb.cpu_ns.saturating_sub(pa.cpu_ns) as f64 / wall * 100.0) as f32)
}

pub struct Monitor {
    config: Config,
    on: bool,
    /// Turning on/off talks to launchd, which can take a moment: off the UI thread.
    switching: Option<Job<Result<bool, String>>>,
    /// The last two polls of the helper (CPU % comes from their difference).
    last: Option<Probe>,
    prev: Option<Probe>,
    probe_job: Option<Job<Probe>>,
    probe_at: f64,
    /// When it was last turned on here (to allow a few seconds to start).
    on_since: f64,
    error: Option<String>,
}

impl Default for Monitor {
    fn default() -> Self {
        Self {
            config: Config::parse(&std::fs::read_to_string(conf_path()).unwrap_or_default()),
            on: is_on(),
            switching: None,
            last: None,
            prev: None,
            probe_job: None,
            probe_at: -100.0,
            on_since: -100.0,
            error: None,
        }
    }
}

impl Monitor {
    fn save(&mut self) {
        let p = conf_path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&p, self.config.render());
        if self.on {
            notify_monitor();
        }
    }

    /// The Menu Bar Monitor card inside Mac Health.
    pub fn card(&mut self, ui: &mut Ui, p: Palette) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        // Look at the helper every few seconds, only while this screen is open.
        // Reads kernel data directly: no programs are started.
        if self.probe_job.is_none() && now - self.probe_at > 3.0 {
            self.probe_at = now;
            self.probe_job = Some(Job::spawn(&ctx, |_, _| probe()));
        }
        if let Some(pr) = job::poll(&mut self.probe_job, &ctx) {
            // The helper's own menu can turn it off while Papillon is open.
            if self.switching.is_none() {
                self.on = pr.on;
            }
            self.prev = self.last.replace(pr);
        }
        let running = self.last.is_some_and(|p| p.running.is_some());
        let usage = match (&self.prev, &self.last) {
            (Some(a), Some(b)) => b.memory.zip(cpu_between(a, b)),
            _ => None,
        };
        if let Some(r) = job::poll(&mut self.switching, &ctx) {
            match r {
                Ok(on) => {
                    self.on = on;
                    self.on_since = now;
                    self.last = None;
                    self.prev = None;
                    self.probe_at = now - 2.0; // look soon after it starts
                }
                Err(e) => {
                    self.on = is_on();
                    self.error = Some(e);
                }
            }
        }
        ctx.request_repaint_after(std::time::Duration::from_secs(3));

        theme::card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                theme::icon_tile(ui, icon::GAUGE, p.accent, 34.0);
                ui.vertical(|ui| {
                    ui.label(theme::semi("Cruscotto nella barra dei menu", 15.0));
                    let starting = now - self.on_since < 8.0 || self.last.is_none();
                    let (sub, warn) = match (&self.error, self.on, running, usage) {
                        (Some(e), ..) => (e.clone(), true),
                        (None, false, ..) => ("Disattivo · non gira niente in background".to_string(), false),
                        (None, true, true, Some((mem, cpu))) => (
                            format!(
                                "Attivo · il cruscotto usa {:.1} MB di memoria e {cpu:.1}% di CPU",
                                mem as f64 / 1e6
                            ),
                            false,
                        ),
                        (None, true, true, None) => ("Attivo · sto misurando…".to_string(), false),
                        (None, true, false, _) if starting => ("Attivo · in avvio…".to_string(), false),
                        // Switched on, but not running: usually blocked in Login Items.
                        (None, true, false, _) => (
                            "Attivo, ma non in esecuzione. Forse macOS lo blocca: in Impostazioni di Sistema › Generali › Elementi login, \
                             consenti papillon-monitor in background, poi disattivalo e riattivalo qui."
                                .to_string(),
                            true,
                        ),
                    };
                    if warn {
                        ui.label(theme::text(sub, 12.5).color(theme::WARN));
                    } else {
                        ui.label(theme::dim(sub, 12.5));
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let busy = self.switching.is_some();
                    let (label, fill) = match (busy, self.on) {
                        (true, true) => ("Disattivo…", Color32::from_white_alpha(35)),
                        (true, false) => ("Attivo…", Color32::from_white_alpha(35)),
                        (false, true) => ("Disattiva", Color32::from_white_alpha(35)),
                        (false, false) => ("Attiva", p.accent.gamma_multiply(0.8)),
                    };
                    if theme::pill(ui, label, fill).clicked() && !busy {
                        self.error = None;
                        let turning_on = !self.on;
                        if turning_on {
                            self.save();
                        }
                        self.switching = Some(Job::spawn(&ctx, move |_, _| {
                            if turning_on {
                                turn_on().map(|_| true)
                            } else {
                                turn_off();
                                Ok(false)
                            }
                        }));
                    }
                });
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                // A small mock of the menu bar, so the choice is easy to judge.
                egui::Frame::new()
                    .fill(Color32::from_black_alpha(90))
                    .corner_radius(6)
                    .inner_margin(egui::Margin::symmetric(12, 5))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(egui::vec2(22.0, 16.0), egui::Sense::hover());
                            theme::bowtie(ui.painter(), r.center(), 20.0, Color32::WHITE);
                            let t = self.config.preview();
                            if !t.is_empty() {
                                ui.label(theme::text(t, 13.0).monospace());
                            }
                        });
                    });
                ui.add_space(8.0);
                ui.label(theme::dim("Accanto all'icona:", 12.5));
                let mut changed = false;
                changed |= ui.checkbox(&mut self.config.cpu, "CPU").changed();
                changed |= ui.checkbox(&mut self.config.ram, "Memoria").changed();
                changed |= ui.checkbox(&mut self.config.disk, "Spazio libero su disco").changed();
                if changed {
                    self.save();
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(theme::dim("Aggiornamento", 12.5));
                for (s, name) in [(1u32, "In tempo reale"), (2, "Ogni 2 s"), (5, "Ogni 5 s")] {
                    let fill = if self.config.interval == s {
                        Color32::from_white_alpha(70)
                    } else {
                        Color32::from_white_alpha(18)
                    };
                    if theme::pill(ui, name, fill).clicked() && self.config.interval != s {
                        self.config.interval = s;
                        self.save();
                    }
                }
            });
            ui.add_space(6.0);
            ui.label(theme::dim(
                "Clic sull'icona nella barra per il cruscotto: disco, memoria, CPU, batteria, rete e Cestino. È un piccolo aiutante separato, Papillon non resta aperto. Le modifiche valgono subito; disattivandolo viene rimosso del tutto.",
                12.0,
            ));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_preview() {
        let c = Config {
            cpu: false,
            ram: true,
            disk: true,
            interval: 10,
        };
        assert_eq!(Config::parse(&c.render()), c);
        assert_eq!(c.preview(), "RAM 61%  120 GB liberi");
        assert_eq!(Config::parse("").preview(), "", "just the bow tie by default");
    }

    #[test]
    fn temporary_copies_are_refused() {
        let ok = std::path::Path::new("/Applications/Papillon.app/Contents/Library/LoginItems/x");
        assert!(install_problem(ok).is_none());
        for bad in [
            "/private/var/folders/ab/T/AppTranslocation/1234/d/Papillon.app/Contents/x",
            "/Volumes/Papillon/Papillon.app/Contents/x",
        ] {
            assert!(install_problem(std::path::Path::new(bad)).is_some(), "{bad}");
        }
    }

    #[test]
    fn login_item_restarts_only_after_a_crash() {
        let v = login_item(std::path::Path::new("/Applications/Papillon.app/x"));
        let d = v.as_dictionary().unwrap();
        assert_eq!(d.get("Label").and_then(|v| v.as_string()), Some(LABEL));
        assert_eq!(d.get("RunAtLoad").and_then(|v| v.as_boolean()), Some(true));
        let keep = d.get("KeepAlive").and_then(|v| v.as_dictionary()).unwrap();
        assert_eq!(keep.get("SuccessfulExit").and_then(|v| v.as_boolean()), Some(false));
    }
}
