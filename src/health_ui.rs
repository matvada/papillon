//! The Mac Health screen: battery, SSD and system readings, plus the menu bar
//! monitor switch. Readings load in the background when the screen opens.
use crate::health::{self, Health};
use crate::job::{self, Job};
use crate::monitor::Monitor;
use crate::theme::{self, Palette, icon};
use eframe::egui::{self, Color32, Layout, Ui};

#[derive(Default)]
pub struct HealthPane {
    data: Option<Health>,
    load: Option<Job<Health>>,
    /// Memory, pressure, swap and thermal state change within seconds, so
    /// they are re-read every 2 s while this screen is open.
    live: Option<Job<health::System>>,
    live_at: f64,
    pub monitor: Monitor,
}

fn grouped(n: u128) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// One "label · value" line; the hint explains where it comes from.
fn line(ui: &mut Ui, label: &str, value: String, hint: &str) {
    ui.label(theme::dim(label, 12.5)).on_hover_text(hint);
    ui.label(theme::text(value, 13.0)).on_hover_text(hint);
    ui.end_row();
}

use crate::shared::fmt_mem;

fn na() -> String {
    "Non disponibile".into()
}

fn grid(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([18.0, 6.0])
        .min_col_width(150.0)
        .show(ui, add);
}

impl HealthPane {
    fn reload(&mut self, ctx: &egui::Context) {
        if self.load.is_none() {
            self.load = Some(Job::spawn(ctx, |_, _| health::collect()));
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, p: Palette) {
        let ctx = ui.ctx().clone();
        if self.data.is_none() {
            self.reload(&ctx);
        }
        if let Some(h) = job::poll(&mut self.load, &ctx) {
            self.data = Some(h);
        }
        let now = ctx.input(|i| i.time);
        if self.data.is_some() && self.load.is_none() && self.live.is_none() && now - self.live_at > 2.0 {
            self.live_at = now;
            self.live = Some(Job::spawn(&ctx, |_, _| health::system_now()));
        }
        if let Some(sys) = job::poll(&mut self.live, &ctx) {
            if let Some(d) = &mut self.data {
                d.system = sys;
            }
        }
        ctx.request_repaint_after(std::time::Duration::from_secs(2));

        ui.horizontal(|ui| {
            theme::icon_tile(ui, icon::HEART, p.accent, 46.0);
            ui.vertical(|ui| {
                ui.label(theme::bold("Salute del Mac", 28.0));
                ui.label(theme::dim("Batteria, archiviazione e sistema, direttamente da macOS", 13.5));
            });
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                let label = if self.load.is_some() {
                    "Lettura…".to_string()
                } else {
                    format!("{}  Aggiorna", icon::ARROW_CLOCKWISE)
                };
                if theme::pill(ui, label, Color32::from_white_alpha(35)).clicked() {
                    self.reload(&ctx);
                }
            });
        });
        ui.add_space(10.0);

        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            match self.data.clone() {
                None => {
                    theme::card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(theme::dim("Leggo le informazioni su batteria, archiviazione e sistema…", 13.0));
                        });
                    });
                }
                Some(h) => {
                    self.battery(ui, &h);
                    ui.add_space(10.0);
                    self.disk(ui, &h, p);
                    ui.add_space(10.0);
                    self.system(ui, &h);
                }
            }
            ui.add_space(10.0);
            self.monitor.card(ui, p);
            ui.add_space(10.0);
            ui.label(theme::dim(
                "Every value comes from macOS itself (system_profiler, the I/O Registry and the drive's own NVMe health log). \
                 Nothing is estimated: if macOS doesn't report something, it says Not available. Hover a value to see its source.",
                11.5,
            ));
        });
    }

    fn battery(&self, ui: &mut Ui, h: &Health) {
        theme::card(ui, |ui| {
            ui.set_width(ui.available_width());
            let Some(b) = &h.battery else {
                ui.horizontal(|ui| {
                    theme::icon_tile(ui, icon::BATTERY, Color32::from_white_alpha(90), 34.0);
                    ui.label(theme::semi("Batteria", 15.0));
                    ui.label(theme::dim("Questo Mac non ha una batteria.", 13.0));
                });
                return;
            };
            ui.horizontal(|ui| {
                let glyph = if b.charging { icon::BATTERY_CHARGING } else { icon::BATTERY };
                theme::icon_tile(ui, glyph, theme::GOOD, 34.0);
                ui.vertical(|ui| {
                    ui.label(theme::semi("Batteria", 15.0));
                    ui.label(theme::dim(
                        "Lo stato come lo riporta Apple in Impostazioni di Sistema › Batteria",
                        12.0,
                    ));
                });
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(c) = &b.condition {
                        let color = if c == "Normal" { theme::GOOD } else { theme::WARN };
                        theme::badge(ui, status_it(c), color);
                        ui.label(theme::dim("Condizione", 12.0));
                    }
                });
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(theme::bold(b.max_capacity_pct.map_or("—".into(), |v| format!("{v}%")), 34.0));
                ui.vertical(|ui| {
                    ui.add_space(6.0);
                    ui.label(theme::text("Capacità massima", 13.0));
                    ui.label(theme::dim("rispetto a quando era nuova", 11.5));
                });
            });
            if let Some(v) = b.max_capacity_pct {
                theme::usage_bar(ui, v as f32 / 100.0, theme::GOOD, 6.0);
            }
            ui.add_space(8.0);
            grid(ui, "battery_grid", |ui| {
                let cycles = match (b.cycles, b.design_cycles) {
                    (Some(c), Some(d)) => format!("{c} su {} previsti dal progetto", grouped(d.into())),
                    (Some(c), None) => c.to_string(),
                    _ => na(),
                };
                line(
                    ui,
                    "Cicli di carica",
                    cycles,
                    "Numero di cicli da Informazioni di sistema; cicli di progetto dalla batteria stessa.",
                );
                let state = match (b.charge_pct, b.charging, b.plugged_in) {
                    (Some(c), true, _) => format!("{c}% · in carica"),
                    (Some(c), false, true) => format!("{c}% · collegato, non in carica"),
                    (Some(c), false, false) => format!("{c}% · a batteria"),
                    _ => na(),
                };
                line(ui, "Carica attuale", state, "Dalla batteria (I/O Registry).");
                let mah = |v: Option<u32>| v.map_or_else(na, |v| format!("{} mAh", grouped(v.into())));
                line(
                    ui,
                    "Capacità di progetto",
                    mah(b.design_mah),
                    "DesignCapacity, come riportata dalla batteria.",
                );
                line(
                    ui,
                    "Capacità a carica completa",
                    match (b.nominal_mah, b.raw_max_mah) {
                        (Some(n), Some(r)) => format!("{} mAh (lettura grezza {} mAh)", grouped(n.into()), grouped(r.into())),
                        (Some(n), None) => format!("{} mAh", grouped(n.into())),
                        _ => na(),
                    },
                    "NominalChargeCapacity e AppleRawMaxCapacity, come riportate dalla batteria.",
                );
            });
            ui.add_space(4.0);
            ui.label(theme::dim(
                "La capacità massima è il dato di Apple, calcolato a modo suo: per questo non coincide esattamente con il rapporto in mAh qui sopra.",
                11.5,
            ));
        });
    }

    fn disk(&self, ui: &mut Ui, h: &Health, _p: Palette) {
        let d = &h.disk;
        theme::card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                theme::icon_tile(ui, icon::HARD_DRIVE, Color32::from_rgb(0x5a, 0xa8, 0xff), 34.0);
                ui.vertical(|ui| {
                    ui.label(theme::semi("Archiviazione", 15.0));
                    let sub = match (&d.model, d.capacity_bytes) {
                        (Some(m), Some(c)) => format!("{m} · {} GB", c / 1_000_000_000),
                        (Some(m), None) => m.clone(),
                        _ => "Disco interno".into(),
                    };
                    ui.label(theme::dim(sub, 12.0));
                });
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(st) = &d.smart_status {
                        let color = if st == "Verified" { theme::GOOD } else { theme::DANGER };
                        theme::badge(ui, status_it(st), color);
                        ui.label(theme::dim("Controllo di macOS", 12.0))
                            .on_hover_text("Stato S.M.A.R.T. da Informazioni di sistema: Verificato o Guasto.");
                    }
                });
            });
            ui.add_space(8.0);
            let Some(s) = &d.smart else {
                ui.label(theme::dim(
                    "Per questo disco non ci sono letture dettagliate. Qui sopra trovi il controllo di macOS.",
                    12.5,
                ));
                return;
            };
            if s.critical_warning != 0 {
                ui.label(
                    theme::text(
                        format!(
                            "{}  Il disco segnala un avviso critico (codice {:#04x}). Fai un backup dei tuoi dati.",
                            icon::WARNING,
                            s.critical_warning
                        ),
                        13.0,
                    )
                    .color(theme::DANGER),
                );
                ui.add_space(4.0);
            }
            ui.horizontal(|ui| {
                ui.label(theme::bold(format!("{}%", s.percentage_used), 34.0));
                ui.vertical(|ui| {
                    ui.add_space(6.0);
                    ui.label(theme::text("della vita utile dichiarata già usata", 13.0));
                    ui.label(theme::dim(
                        "Gli SSD si consumano scrivendo; 100% è la stima del produttore, non il punto di rottura",
                        11.5,
                    ));
                });
            });
            let color = if s.percentage_used >= 90 {
                theme::DANGER
            } else if s.percentage_used >= 70 {
                theme::WARN
            } else {
                theme::GOOD
            };
            theme::usage_bar(ui, (s.percentage_used.min(100)) as f32 / 100.0, color, 6.0);
            ui.add_space(8.0);
            let src = "Dal registro NVMe del disco (gli stessi dati di smartctl).";
            grid(ui, "disk_grid", |ui| {
                line(ui, "Blocchi di riserva rimasti", format!("{}%", s.available_spare), src);
                line(
                    ui,
                    "Dati scritti",
                    health::fmt_bytes(s.data_written_bytes).replace('.', ","),
                    src,
                );
                line(ui, "Dati letti", health::fmt_bytes(s.data_read_bytes).replace('.', ","), src);
                line(
                    ui,
                    "Ore di accensione",
                    format!(
                        "{} ore ({} giorni)",
                        grouped(s.power_on_hours),
                        grouped(s.power_on_hours / 24)
                    ),
                    src,
                );
                line(ui, "Cicli di accensione", grouped(s.power_cycles), src);
                line(ui, "Spegnimenti improvvisi", grouped(s.unsafe_shutdowns), src);
                line(ui, "Errori di integrità dei dati", grouped(s.media_errors), src);
                line(ui, "Voci nel registro errori", grouped(s.error_log_entries), src);
                line(ui, "Temperatura", format!("{} °C", s.temperature_c), src);
            });
        });
    }

    fn system(&self, ui: &mut Ui, h: &Health) {
        let s = &h.system;
        theme::card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                theme::icon_tile(ui, icon::CPU, Color32::from_rgb(0x96, 0x82, 0xff), 34.0);
                ui.label(theme::semi("Sistema", 15.0));
                ui.label(theme::dim("· memoria e stato termico si aggiornano in tempo reale", 12.0));
            });
            ui.add_space(8.0);
            grid(ui, "system_grid", |ui| {
                let src = "Da macOS (sysctl e Foundation).";
                line(ui, "Modello", s.model_id.clone().unwrap_or_else(na), src);
                line(ui, "Chip", s.chip.clone().unwrap_or_else(na), src);
                line(
                    ui,
                    "Memoria",
                    s.memory_bytes.map_or_else(na, |m| format!("{} GB", m / 1_073_741_824)),
                    src,
                );
                let os = match (&s.macos, &s.build) {
                    (Some(v), Some(b)) => format!("macOS {v} ({b})"),
                    (Some(v), None) => format!("macOS {v}"),
                    _ => na(),
                };
                line(ui, "macOS", os, src);
                line(
                    ui,
                    "Acceso dall'ultimo riavvio",
                    s.uptime_secs.map_or_else(na, health::fmt_uptime),
                    src,
                );
                line(
                    ui,
                    "Stato termico",
                    s.thermal.map_or_else(na, |t| t.label().to_string()),
                    "Lo stato termico di macOS: indica se sta rallentando il Mac per raffreddarlo.",
                );
                let mem = match (s.ram_used, s.memory_bytes, s.pressure) {
                    (Some(u), Some(t), Some(p)) => {
                        format!("{} su {} usati · pressione {p}", fmt_mem(u), fmt_mem(t))
                    }
                    _ => na(),
                };
                line(
                    ui,
                    "Memoria in uso",
                    mem,
                    "La \"Memoria utilizzata\" di Monitoraggio Attività: tutta la memoria meno quella libera e i file in cache che macOS può liberare subito.",
                );
                let swap = match (s.swap_used, s.swap_total) {
                    (Some(0), _) => "Nessuno".to_string(),
                    (Some(u), Some(t)) => format!("{} su {}", fmt_mem(u), fmt_mem(t)),
                    _ => na(),
                };
                line(
                    ui,
                    "Swap in uso",
                    swap,
                    "Memoria che macOS ha spostato sul disco (vm.swapusage).",
                );
            });
        });
    }
}

/// Battery condition and S.M.A.R.T. status come from macOS in English.
fn status_it(s: &str) -> &str {
    match s {
        "Normal" => "Normale",
        "Service Recommended" => "Assistenza consigliata",
        "Replace Soon" => "Da sostituire presto",
        "Replace Now" => "Da sostituire",
        "Verified" => "Verificato",
        "Failing" => "Guasto",
        other => other,
    }
}
