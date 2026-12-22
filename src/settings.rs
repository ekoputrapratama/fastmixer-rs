//! The settings window. It runs as its own process (`fastmixer --settings`)
//! so the always-running audio process never loads any UI code. Every change
//! is saved to config.json a moment later, and the engine picks it up.

use crate::config::{Config, Input, Output, Source};
use eframe::egui;
use std::time::{Duration, Instant};

#[cfg(windows)]
use crate::win::{devices, startup};

struct Lists {
    playback: Vec<String>,
    recording: Vec<String>,
    apps: Vec<String>,
    cable: Option<String>,
}

impl Lists {
    /// Device lookups use COM in its multithreaded mode, which the window's
    /// own thread can't switch to, so they run on a helper thread.
    fn load() -> Lists {
        std::thread::spawn(Lists::load_here).join().unwrap_or(Lists {
            playback: vec![],
            recording: vec![],
            apps: vec![],
            cable: None,
        })
    }

    fn load_here() -> Lists {
        #[cfg(windows)]
        {
            Lists {
                playback: devices::playback(),
                recording: devices::recording(),
                apps: devices::apps_with_sound(),
                cable: devices::find_cable(),
            }
        }
        #[cfg(not(windows))]
        {
            Lists { playback: vec![], recording: vec![], apps: vec![], cable: None }
        }
    }
}

pub struct SettingsApp {
    cfg: Config,
    saved: Config,
    changed_at: Option<Instant>,
    lists: Lists,
    #[cfg_attr(not(windows), allow(dead_code))]
    startup_on: bool,
    status: String,
}

impl SettingsApp {
    fn new() -> Self {
        let cfg = Config::load().unwrap_or_else(|| Config::call_preset(None));
        #[cfg(windows)]
        let startup_on = startup::is_enabled();
        #[cfg(not(windows))]
        let startup_on = false;
        SettingsApp {
            saved: cfg.clone(),
            cfg,
            changed_at: None,
            lists: Lists::load(),
            startup_on,
            status: String::new(),
        }
    }

    fn autosave(&mut self, ctx: &egui::Context) {
        if self.cfg != self.saved {
            let t = *self.changed_at.get_or_insert_with(Instant::now);
            if t.elapsed() >= Duration::from_millis(400) {
                match self.cfg.save() {
                    Ok(()) => {
                        self.saved = self.cfg.clone();
                        self.status = "Saved".into();
                    }
                    Err(e) => self.status = format!("Could not save: {e}"),
                }
                self.changed_at = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(410));
            }
        } else {
            self.changed_at = None;
        }
    }
}

pub fn run() {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(crate::WINDOW_TITLE)
            .with_inner_size([760.0, 620.0])
            .with_min_inner_size([520.0, 360.0]),
        ..Default::default()
    };
    if let Err(e) = eframe::run_native(
        crate::WINDOW_TITLE,
        options,
        Box::new(|_cc| Ok(Box::new(SettingsApp::new()))),
    ) {
        log::error!("Settings window failed: {e}");
    }
}

fn device_combo(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, value: &mut String, list: &[String], default_label: &str) {
    let shown = if value.is_empty() {
        default_label.to_string()
    } else if list.iter().any(|d| d == value) {
        value.clone()
    } else {
        format!("{value} (not found)")
    };
    egui::ComboBox::from_id_salt(id)
        .width(300.0)
        .selected_text(shown)
        .show_ui(ui, |ui| {
            ui.selectable_value(value, String::new(), default_label);
            for d in list {
                ui.selectable_value(value, d.clone(), d);
            }
        });
}

#[derive(PartialEq, Clone, Copy)]
enum Kind {
    Mic,
    Playback,
    AllApps,
    App,
}

fn kind_of(s: &Source) -> Kind {
    match s {
        Source::Mic { .. } => Kind::Mic,
        Source::PlaybackDevice { .. } => Kind::Playback,
        Source::AllApps => Kind::AllApps,
        Source::App { .. } => Kind::App,
    }
}

fn kind_label(k: Kind) -> &'static str {
    match k {
        Kind::Mic => "Microphone or recording device",
        Kind::Playback => "Everything on a playback device",
        Kind::AllApps => "All apps' sound",
        Kind::App => "One app's sound",
    }
}

impl eframe::App for SettingsApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        egui::Frame::central_panel(ui.style()).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                self.body(ui);
            });
        });
        self.autosave(&ctx);
    }
}

impl SettingsApp {
    fn body(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("FastMixer");
            ui.label(egui::RichText::new("Changes apply right away.").weak());
            if !self.status.is_empty() {
                ui.label(egui::RichText::new(&self.status).weak());
            }
        });
        ui.add_space(6.0);

        // ---- Inputs ----
        ui.heading("Inputs");
        let out_names: Vec<String> = self.cfg.outputs.iter().map(|o| o.name.clone()).collect();
        let mut remove_input = None;
        for (i, input) in self.cfg.inputs.iter_mut().enumerate() {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut input.name).desired_width(140.0));
                    let mut kind = kind_of(&input.source);
                    egui::ComboBox::from_id_salt(("kind", i))
                        .width(240.0)
                        .selected_text(kind_label(kind))
                        .show_ui(ui, |ui| {
                            for k in [Kind::Mic, Kind::Playback, Kind::AllApps, Kind::App] {
                                ui.selectable_value(&mut kind, k, kind_label(k));
                            }
                        });
                    if kind != kind_of(&input.source) {
                        input.source = match kind {
                            Kind::Mic => Source::Mic { device: String::new() },
                            Kind::Playback => Source::PlaybackDevice { device: String::new() },
                            Kind::AllApps => Source::AllApps,
                            Kind::App => Source::App { exe: String::new() },
                        };
                    }
                    if ui.button("Remove").clicked() {
                        remove_input = Some(i);
                    }
                });
                ui.horizontal(|ui| match &mut input.source {
                    Source::Mic { device } => {
                        ui.label("Device");
                        device_combo(ui, ("in-dev", i), device, &self.lists.recording, "Windows default mic");
                    }
                    Source::PlaybackDevice { device } => {
                        ui.label("Device");
                        device_combo(ui, ("in-pb", i), device, &self.lists.playback, "Windows default playback");
                    }
                    Source::AllApps => {
                        ui.label(
                            egui::RichText::new("Every app's sound, except FastMixer's own output.").weak(),
                        );
                    }
                    Source::App { exe } => {
                        ui.label("App");
                        ui.add(egui::TextEdit::singleline(exe).hint_text("chrome.exe").desired_width(160.0));
                        egui::ComboBox::from_id_salt(("app", i))
                            .selected_text("Playing now…")
                            .show_ui(ui, |ui| {
                                for a in &self.lists.apps {
                                    ui.selectable_value(exe, a.clone(), a);
                                }
                            });
                    }
                });
                ui.horizontal(|ui| {
                    ui.add(egui::Slider::new(&mut input.gain_db, -60.0..=12.0).suffix(" dB").step_by(0.5));
                    ui.checkbox(&mut input.mute, "Mute");
                    ui.separator();
                    ui.label("Send to");
                    for name in &out_names {
                        let mut on = input.send_to.contains(name);
                        if ui.checkbox(&mut on, name).changed() {
                            if on {
                                input.send_to.push(name.clone());
                            } else {
                                input.send_to.retain(|n| n != name);
                            }
                        }
                    }
                });
            });
        }
        if let Some(i) = remove_input {
            self.cfg.inputs.remove(i);
        }
        if ui.button("+ Add input").clicked() {
            self.cfg.inputs.push(Input {
                name: format!("Input {}", self.cfg.inputs.len() + 1),
                ..Default::default()
            });
        }

        ui.add_space(10.0);
        // ---- Outputs ----
        ui.heading("Outputs");
        let mut remove_output = None;
        let mut renames: Vec<(String, String)> = Vec::new();
        for (o, output) in self.cfg.outputs.iter_mut().enumerate() {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    let before = output.name.clone();
                    ui.add(egui::TextEdit::singleline(&mut output.name).desired_width(140.0));
                    if output.name != before {
                        renames.push((before, output.name.clone()));
                    }
                    device_combo(ui, ("out-dev", o), &mut output.device, &self.lists.playback, "Windows default playback");
                    if ui.button("Remove").clicked() {
                        remove_output = Some(o);
                    }
                });
                ui.horizontal(|ui| {
                    ui.add(egui::Slider::new(&mut output.gain_db, -60.0..=12.0).suffix(" dB").step_by(0.5));
                    ui.checkbox(&mut output.mute, "Mute");
                });
            });
        }
        for (old, new) in renames {
            for i in &mut self.cfg.inputs {
                for n in &mut i.send_to {
                    if *n == old {
                        *n = new.clone();
                    }
                }
            }
        }
        if let Some(o) = remove_output {
            let name = self.cfg.outputs.remove(o).name;
            for i in &mut self.cfg.inputs {
                i.send_to.retain(|n| *n != name);
            }
        }
        if ui.button("+ Add output").clicked() {
            self.cfg.outputs.push(Output {
                name: format!("Output {}", self.cfg.outputs.len() + 1),
                ..Default::default()
            });
        }

        ui.add_space(10.0);
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Buffer");
            ui.add(egui::Slider::new(&mut self.cfg.latency_ms, 10..=200).suffix(" ms"))
                .on_hover_text("Lower means less delay. Raise it if you hear crackles.");
        });
        #[cfg(windows)]
        ui.horizontal(|ui| {
            let mut on = self.startup_on;
            if ui.checkbox(&mut on, "Start with Windows").changed() {
                if on {
                    self.status = startup::enable();
                } else {
                    startup::disable();
                    self.status = "Won't start with Windows".into();
                }
                self.startup_on = startup::is_enabled();
            }
        });
        ui.horizontal(|ui| {
            if ui.button("Refresh device and app lists").clicked() {
                self.lists = Lists::load();
            }
            if ui.button("Reset to call setup").clicked() {
                self.cfg = Config::call_preset(self.lists.cable.clone());
            }
        });

        ui.add_space(10.0);
        ui.collapsing("Using it in voice calls", |ui| {
            match &self.lists.cable {
                Some(c) => ui.label(format!(
                    "Virtual cable found: {c}. Send your inputs to an output on this device, then pick \
                     the matching recording device (usually \"CABLE Output\") as the microphone in your call app."
                )),
                None => ui.label(
                    "No virtual cable found. Install VB-Cable (free, from vb-audio.com), restart FastMixer, \
                     then press \"Reset to call setup\". Your call app then uses \"CABLE Output\" as its microphone.",
                ),
            };
            ui.label(
                "If other people hear themselves, change the Desktop input to \"One app's sound\" and pick \
                 the app you want them to hear (browser, game, music player).",
            );
            ui.label(
                "If your own desktop sound gets quieter during calls, that's Windows: Sound settings → More \
                 sound settings → Communications tab → \"Do nothing\".",
            );
        });
    }
}
