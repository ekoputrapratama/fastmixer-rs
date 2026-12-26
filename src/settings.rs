//! The settings window. It runs as its own process (`fastmixer --settings`)
//! so the always-running audio process never loads any UI code. Every change
//! is saved to config.json a moment later, and the engine picks it up.

use crate::config::{is_cable, Config, Input, Output, Source};
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Layout, Margin, RichText, Sense, Stroke, TextStyle,
    pos2, vec2,
};
use std::time::{Duration, Instant};

#[cfg(windows)]
use crate::win::{app as winapp, devices, meters::Meters, startup};

// ---------- theme ----------

mod theme {
    use super::*;
    pub const BG: Color32 = Color32::from_rgb(14, 16, 22);
    pub const PANEL: Color32 = Color32::from_rgb(22, 25, 34);
    pub const STRIP: Color32 = Color32::from_rgb(28, 32, 44);
    pub const RAISED: Color32 = Color32::from_rgb(38, 43, 58);
    pub const HOVER: Color32 = Color32::from_rgb(48, 54, 72);
    pub const BORDER: Color32 = Color32::from_rgb(44, 49, 66);
    pub const TEXT: Color32 = Color32::from_rgb(226, 230, 240);
    pub const MUTED: Color32 = Color32::from_rgb(130, 138, 158);
    pub const ACCENT: Color32 = Color32::from_rgb(47, 211, 180);
    pub const ACCENT_DIM: Color32 = Color32::from_rgb(24, 92, 82);
    pub const RED: Color32 = Color32::from_rgb(255, 92, 108);
    pub const YELLOW: Color32 = Color32::from_rgb(250, 204, 21);
    pub const GREEN: Color32 = Color32::from_rgb(52, 211, 120);

    pub fn apply(ctx: &egui::Context) {
        ctx.set_theme(egui::Theme::Dark);
        ctx.all_styles_mut(|s| {
            s.text_styles.insert(TextStyle::Body, FontId::proportional(14.0));
            s.text_styles.insert(TextStyle::Button, FontId::proportional(13.5));
            s.text_styles.insert(TextStyle::Small, FontId::proportional(11.5));
            s.text_styles.insert(TextStyle::Heading, FontId::proportional(22.0));
            s.spacing.item_spacing = vec2(8.0, 8.0);
            s.spacing.button_padding = vec2(10.0, 5.0);
            s.spacing.interact_size.y = 26.0;

            let v = &mut s.visuals;
            *v = egui::Visuals::dark();
            v.panel_fill = BG;
            v.window_fill = PANEL;
            v.extreme_bg_color = Color32::from_rgb(10, 12, 17);
            v.faint_bg_color = STRIP;
            v.override_text_color = Some(TEXT);
            v.selection.bg_fill = ACCENT_DIM;
            v.selection.stroke = Stroke::new(1.0, ACCENT);
            v.window_corner_radius = CornerRadius::same(10);
            v.menu_corner_radius = CornerRadius::same(8);
            v.window_stroke = Stroke::new(1.0, BORDER);
            let r = CornerRadius::same(7);
            for (w, fill) in [
                (&mut v.widgets.noninteractive, STRIP),
                (&mut v.widgets.inactive, RAISED),
                (&mut v.widgets.hovered, HOVER),
                (&mut v.widgets.active, HOVER),
                (&mut v.widgets.open, RAISED),
            ] {
                w.bg_fill = fill;
                w.weak_bg_fill = fill;
                w.corner_radius = r;
                w.bg_stroke = Stroke::NONE;
            }
            v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
            v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, MUTED);
            v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
            v.widgets.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);
            v.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_DIM);
            v.widgets.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
        });
    }
}
use theme::*;

// ---------- device lists ----------

struct Lists {
    playback: Vec<String>,
    recording: Vec<String>,
    apps: Vec<String>,
    cable: Option<String>,
    default_playback: Option<String>,
}

impl Lists {
    fn preset(&self) -> Config {
        Config::preset_for(self.default_playback.as_deref(), &self.playback)
    }

    fn windows_plays_into_cable(&self) -> bool {
        self.default_playback.as_deref().is_some_and(is_cable)
    }

    /// Device lookups use COM in its multithreaded mode, which the window's
    /// own thread can't switch to, so they run on a helper thread.
    fn load() -> Lists {
        std::thread::spawn(Lists::load_here).join().unwrap_or(Lists {
            playback: vec![],
            recording: vec![],
            apps: vec![],
            cable: None,
            default_playback: None,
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
                default_playback: devices::default_playback(),
            }
        }
        #[cfg(not(windows))]
        {
            // Sample lists so the window can be previewed off Windows.
            Lists {
                playback: vec![
                    "Speakers (Realtek(R) Audio)".into(),
                    "CABLE Input (VB-Audio Virtual Cable)".into(),
                ],
                recording: vec!["Microphone (USB Audio)".into()],
                apps: vec!["chrome.exe".into(), "Spotify.exe".into()],
                cable: Some("CABLE Input (VB-Audio Virtual Cable)".into()),
                default_playback: Some("CABLE Input (VB-Audio Virtual Cable)".into()),
            }
        }
    }
}

// ---------- app ----------

pub struct SettingsApp {
    cfg: Config,
    saved: Config,
    changed_at: Option<Instant>,
    lists: Lists,
    startup_on: bool,
    status: String,
    show_help: bool,
    engine_on: bool,
    engine_checked: Instant,
    started: Instant,
    shown_in: Vec<f32>,
    shown_out: Vec<f32>,
    #[cfg(windows)]
    meters: Meters,
}

impl SettingsApp {
    fn new(cc: &eframe::CreationContext) -> Self {
        theme::apply(&cc.egui_ctx);
        let cfg = Config::load().unwrap_or_else(|| Config::call_preset(None));
        #[cfg(windows)]
        let meters = {
            let ctx = cc.egui_ctx.clone();
            Meters::start(&cfg, move || ctx.request_repaint())
        };
        #[cfg(windows)]
        let startup_on = startup::is_enabled();
        #[cfg(not(windows))]
        let startup_on = true;
        SettingsApp {
            saved: cfg.clone(),
            changed_at: None,
            lists: Lists::load(),
            startup_on,
            status: String::new(),
            show_help: false,
            engine_on: engine_running(),
            engine_checked: Instant::now(),
            started: Instant::now(),
            shown_in: Vec::new(),
            shown_out: Vec::new(),
            #[cfg(windows)]
            meters,
            cfg,
        }
    }

    fn autosave(&mut self, ctx: &egui::Context) {
        // Don't save half-typed names: each save of a renamed output restarts
        // the audio. Wait until typing stops (the field loses focus).
        if ctx.egui_wants_keyboard_input() && self.cfg.shape() != self.saved.shape() {
            ctx.request_repaint_after(Duration::from_millis(300));
            return;
        }
        if self.cfg != self.saved {
            let t = *self.changed_at.get_or_insert_with(Instant::now);
            if t.elapsed() >= Duration::from_millis(400) {
                match self.cfg.save() {
                    Ok(()) => {
                        self.saved = self.cfg.clone();
                        self.status = "All changes saved".into();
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

    /// Meters jump up at once and fall back gently.
    fn update_meters(&mut self, _ctx: &egui::Context) {
        #[cfg(windows)]
        let (ins, outs) = {
            self.meters.set_config(&self.cfg);
            let l = self.meters.levels.lock().map(|l| l.clone()).unwrap_or_default();
            (l.inputs, l.outputs)
        };
        #[cfg(not(windows))]
        let (ins, outs) = {
            // A made-up signal so the look can be checked off Windows.
            let t = self.started.elapsed().as_secs_f32();
            _ctx.request_repaint_after(Duration::from_millis(40));
            (
                (0..self.cfg.inputs.len())
                    .map(|i| (0.35 + 0.3 * (t * 3.0 + i as f32).sin()).abs())
                    .collect::<Vec<f32>>(),
                (0..self.cfg.outputs.len())
                    .map(|i| (0.45 + 0.3 * (t * 2.0 + i as f32).cos()).abs())
                    .collect::<Vec<f32>>(),
            )
        };
        let _ = self.started;
        // A muted input has let go of its device, so show it as silent.
        let ins: Vec<f32> = ins
            .iter()
            .enumerate()
            .map(|(i, v)| if self.cfg.inputs.get(i).is_some_and(|x| x.mute) { 0.0 } else { *v })
            .collect();
        fall(&mut self.shown_in, &ins, self.cfg.inputs.len());
        fall(&mut self.shown_out, &outs, self.cfg.outputs.len());
    }
}

fn fall(shown: &mut Vec<f32>, new: &[f32], n: usize) {
    shown.resize(n, 0.0);
    for (i, s) in shown.iter_mut().enumerate() {
        let v = new.get(i).copied().unwrap_or(0.0);
        *s = if v > *s { v } else { *s * 0.86 };
    }
}

fn engine_running() -> bool {
    #[cfg(windows)]
    {
        winapp::engine_running()
    }
    #[cfg(not(windows))]
    {
        true
    }
}

pub fn run() {
    let mut viewport = egui::ViewportBuilder::default();
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!(
        "../windows/msix/Assets/Square44x44Logo.targetsize-256_altform-unplated.png"
    )) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport: viewport
            .with_title(crate::WINDOW_TITLE)
            .with_inner_size([1040.0, 680.0])
            .with_min_inner_size([640.0, 480.0]),
        ..Default::default()
    };
    if let Err(e) = eframe::run_native(
        crate::WINDOW_TITLE,
        options,
        Box::new(|cc| Ok(Box::new(SettingsApp::new(cc)))),
    ) {
        log::error!("Settings window failed: {e}");
    }
}

impl eframe::App for SettingsApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.engine_checked.elapsed() > Duration::from_secs(1) {
            self.engine_on = engine_running();
            self.engine_checked = Instant::now();
        }
        self.update_meters(&ctx);
        egui::Frame::new().fill(BG).inner_margin(Margin::same(18)).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            self.top_bar(ui);
            ui.add_space(14.0);
            if self.show_help {
                self.help_card(ui);
                ui.add_space(10.0);
            }
            if self.needs_headphones() {
                self.cable_banner(ui);
                ui.add_space(10.0);
            }
            let bottom_h = 62.0;
            let body_h = (ui.available_height() - bottom_h - 12.0).max(200.0);
            egui::ScrollArea::both()
                .max_height(body_h)
                .auto_shrink([false, false])
                .show(ui, |ui| self.mixer(ui));
            ui.add_space(12.0);
            self.bottom_bar(ui);
        });
        self.autosave(&ctx);
    }
}

// ---------- page sections ----------

impl SettingsApp {
    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            logo(ui);
            ui.label(RichText::new("FastMixer").size(22.0).strong().color(Color32::WHITE));
            ui.add_space(6.0);
            let (dot, text) = if self.engine_on {
                (GREEN, "Audio running")
            } else {
                (MUTED, "Audio stopped")
            };
            pill(ui, dot, text);
            #[cfg(windows)]
            if !self.engine_on && ui.add(accent_button("Start audio")).clicked() {
                winapp::start_engine();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let help = if self.show_help { "Close help" } else { "How to use in calls" };
                if ui.add(egui::Button::new(help).min_size(vec2(0.0, 30.0))).clicked() {
                    self.show_help = !self.show_help;
                }
                if !self.status.is_empty() {
                    ui.label(RichText::new(&self.status).color(MUTED).small());
                }
            });
        });
    }

    /// Windows plays everything into the cable, but nothing in FastMixer
    /// plays to a real device, so you would hear nothing.
    fn needs_headphones(&self) -> bool {
        self.lists.windows_plays_into_cable()
            && !self.cfg.outputs.iter().any(|o| {
                !o.mute
                    && !o.device.is_empty()
                    && !is_cable(&o.device)
                    && self.cfg.inputs.iter().any(|i| !i.mute && i.send_to.contains(&o.name))
            })
    }

    fn cable_banner(&mut self, ui: &mut egui::Ui) {
        egui::Frame::new()
            .fill(Color32::from_rgb(52, 44, 16))
            .stroke(Stroke::new(1.0, Color32::from_rgb(120, 98, 20)))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new("You won't hear anything yet").strong().color(YELLOW));
                        ui.label(
                            RichText::new(
                                "Windows plays everything into CABLE Input, so you only hear what FastMixer \
                                 sends to your headphones.",
                            )
                            .color(TEXT),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(accent_button("Set up headphones")).clicked() {
                            self.cfg = self.lists.preset();
                            self.status = "Set up for CABLE Input as the Windows default".into();
                        }
                    });
                });
            });
    }

    fn help_card(&self, ui: &mut egui::Ui) {
        card(PANEL).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Your mic and desktop sound in a call").strong().size(15.0));
            let cable = match &self.lists.cable {
                Some(c) => format!("1.  Virtual cable found: {c}. The Call mic output sends to it."),
                None => "1.  Install VB-Cable (free, vb-audio.com), then press Reset to call setup.".into(),
            };
            for line in [
                cable.as_str(),
                "2.  In your call app, choose CABLE Output as the microphone.",
                "3.  If people hear themselves, set Desktop to One app and pick the app they should hear.",
                "4.  If your own sound gets quieter during calls: Sound settings → More sound settings → Communications → Do nothing.",
                "5.  If Windows plays into CABLE Input: send Desktop to your headphones (not to Call mic), and set your call app's speaker to your headphones.",
            ] {
                ui.label(RichText::new(line).color(MUTED));
            }
        });
    }

    fn mixer(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                section_label(ui, "INPUTS");
                ui.horizontal_top(|ui| {
                    let out_names: Vec<String> =
                        self.cfg.outputs.iter().map(|o| o.name.clone()).collect();
                    let mut remove = None;
                    let mut h = STRIP_H;
                    for (i, input) in self.cfg.inputs.iter_mut().enumerate() {
                        let level = self.shown_in.get(i).copied().unwrap_or(0.0);
                        if input_strip(ui, i, input, &out_names, &self.lists, level, &mut h) {
                            remove = Some(i);
                        }
                    }
                    if let Some(i) = remove {
                        self.cfg.inputs.remove(i);
                    }
                    if add_strip_button(ui, "Add input", h).clicked() {
                        self.cfg.inputs.push(Input {
                            name: format!("Input {}", self.cfg.inputs.len() + 1),
                            ..Default::default()
                        });
                    }
                });
            });

            ui.add_space(4.0);
            let (rect, _) = ui.allocate_exact_size(vec2(1.0, STRIP_H + 40.0), Sense::hover());
            ui.painter().rect_filled(rect, 0.0, BORDER);
            ui.add_space(4.0);

            ui.vertical(|ui| {
                section_label(ui, "OUTPUTS");
                ui.horizontal_top(|ui| {
                    let mut remove = None;
                    let mut renames = Vec::new();
                    let mut h = STRIP_H;
                    for (o, output) in self.cfg.outputs.iter_mut().enumerate() {
                        let level = self.shown_out.get(o).copied().unwrap_or(0.0);
                        let before = output.name.clone();
                        if output_strip(ui, o, output, &self.lists, level, &mut h) {
                            remove = Some(o);
                        }
                        if output.name != before {
                            renames.push((before, output.name.clone()));
                        }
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
                    if let Some(o) = remove {
                        let name = self.cfg.outputs.remove(o).name;
                        for i in &mut self.cfg.inputs {
                            i.send_to.retain(|n| *n != name);
                        }
                    }
                    if add_strip_button(ui, "Add output", h).clicked() {
                        self.cfg.outputs.push(Output {
                            name: format!("Output {}", self.cfg.outputs.len() + 1),
                            ..Default::default()
                        });
                    }
                });
            });
        });
    }

    fn bottom_bar(&mut self, ui: &mut egui::Ui) {
        card(PANEL).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("Buffer").color(MUTED));
                ui.spacing_mut().slider_width = 140.0;
                ui.add(egui::Slider::new(&mut self.cfg.latency_ms, 10..=200).suffix(" ms"))
                    .on_hover_text("Lower means less delay. Raise it if you hear crackles.");
                divider(ui);
                let mut on = self.startup_on;
                if toggle(ui, &mut on).changed() {
                    #[cfg(windows)]
                    {
                        if on {
                            self.status = startup::enable();
                        } else {
                            startup::disable();
                            self.status = "Won't start with Windows".into();
                        }
                        self.startup_on = startup::is_enabled();
                    }
                    #[cfg(not(windows))]
                    {
                        self.startup_on = on;
                    }
                }
                ui.label("Start with Windows");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Reset to recommended setup").clicked() {
                        self.cfg = self.lists.preset();
                    }
                    if ui.button("Refresh devices").clicked() {
                        self.lists = Lists::load();
                    }
                });
            });
        });
    }
}

// ---------- strips ----------

const STRIP_W: f32 = 172.0;
const INNER_W: f32 = STRIP_W - 24.0;
const FADER_H: f32 = 200.0;
const STRIP_H: f32 = 470.0;

fn card(fill: Color32) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(12))
        .stroke(Stroke::new(1.0, BORDER))
        .inner_margin(Margin::same(12))
}

fn section_label(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(11.5).strong().color(MUTED).extra_letter_spacing(1.5));
}

#[derive(Clone, Copy)]
enum Icon {
    Mic,
    Speaker,
    Monitor,
    Window,
}

fn source_icon(s: &Source) -> Icon {
    match s {
        Source::Mic { .. } => Icon::Mic,
        Source::PlaybackDevice { .. } => Icon::Speaker,
        Source::AllApps => Icon::Monitor,
        Source::App { .. } => Icon::Window,
    }
}

/// Small line icons drawn in code, so they look the same on every PC.
fn draw_icon(ui: &mut egui::Ui, icon: Icon, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
    let p = ui.painter();
    let c = rect.center();
    let st = Stroke::new(1.6, color);
    match icon {
        Icon::Mic => {
            p.rect_stroke(
                egui::Rect::from_center_size(c - vec2(0.0, 3.0), vec2(6.0, 10.0)),
                CornerRadius::same(3),
                st,
                egui::StrokeKind::Middle,
            );
            p.line_segment([c + vec2(-5.0, 0.0), c + vec2(-5.0, 1.5)], st);
            p.line_segment([c + vec2(5.0, 0.0), c + vec2(5.0, 1.5)], st);
            p.line_segment([c + vec2(-5.0, 1.5), c + vec2(0.0, 5.0)], st);
            p.line_segment([c + vec2(5.0, 1.5), c + vec2(0.0, 5.0)], st);
            p.line_segment([c + vec2(0.0, 5.0), c + vec2(0.0, 8.0)], st);
        }
        Icon::Speaker => {
            let pts = vec![
                c + vec2(-7.0, -2.5),
                c + vec2(-3.5, -2.5),
                c + vec2(1.0, -6.5),
                c + vec2(1.0, 6.5),
                c + vec2(-3.5, 2.5),
                c + vec2(-7.0, 2.5),
            ];
            p.add(egui::Shape::closed_line(pts, st));
            p.line_segment([c + vec2(4.0, -3.0), c + vec2(5.5, 0.0)], st);
            p.line_segment([c + vec2(5.5, 0.0), c + vec2(4.0, 3.0)], st);
            p.line_segment([c + vec2(6.5, -5.5), c + vec2(8.5, 0.0)], st);
            p.line_segment([c + vec2(8.5, 0.0), c + vec2(6.5, 5.5)], st);
        }
        Icon::Monitor => {
            p.rect_stroke(
                egui::Rect::from_center_size(c - vec2(0.0, 2.0), vec2(15.0, 10.0)),
                CornerRadius::same(2),
                st,
                egui::StrokeKind::Middle,
            );
            p.line_segment([c + vec2(0.0, 3.0), c + vec2(0.0, 6.5)], st);
            p.line_segment([c + vec2(-4.0, 6.5), c + vec2(4.0, 6.5)], st);
        }
        Icon::Window => {
            let r = egui::Rect::from_center_size(c, vec2(15.0, 12.0));
            p.rect_stroke(r, CornerRadius::same(2), st, egui::StrokeKind::Middle);
            p.line_segment([pos2(r.left(), r.top() + 3.5), pos2(r.right(), r.top() + 3.5)], st);
        }
    }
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
        Kind::Mic => "Microphone",
        Kind::Playback => "Playback device",
        Kind::AllApps => "All apps",
        Kind::App => "One app",
    }
}

fn short(name: &str, max: usize) -> String {
    if name.chars().count() <= max {
        name.to_string()
    } else {
        format!("{}…", name.chars().take(max - 1).collect::<String>())
    }
}

fn device_combo(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    value: &mut String,
    list: &[String],
    default_label: &str,
) {
    let shown = if value.is_empty() {
        default_label.to_string()
    } else if list.iter().any(|d| d == value) {
        value.clone()
    } else {
        format!("Missing: {value}")
    };
    egui::ComboBox::from_id_salt(id)
        .width(INNER_W)
        .selected_text(RichText::new(short(&shown, 17)).small())
        .show_ui(ui, |ui| {
            ui.set_min_width(280.0);
            ui.selectable_value(value, String::new(), default_label);
            for d in list {
                ui.selectable_value(value, d.clone(), d);
            }
        })
        .response
        .on_hover_text(shown);
}

/// Icon, editable name and a remove button. Returns true if remove was pressed.
fn strip_header(ui: &mut egui::Ui, icon: Icon, name: &mut String, accent: Color32) -> bool {
    let mut remove = false;
    ui.horizontal(|ui| {
        draw_icon(ui, icon, accent);
        ui.add(
            egui::TextEdit::singleline(name)
                .frame(egui::Frame::NONE)
                .font(FontId::proportional(15.0))
                .desired_width(INNER_W - 50.0),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .add(egui::Button::new(RichText::new("×").size(16.0).color(MUTED)).frame(false))
                .on_hover_text("Remove")
                .clicked()
            {
                remove = true;
            }
        });
    });
    remove
}

fn fader(ui: &mut egui::Ui, gain_db: &mut f32, level: f32, muted: bool) {
    ui.horizontal(|ui| {
        ui.add_space(28.0);
        meter(ui, level, muted);
        ui.add_space(3.0);
        meter(ui, level * 0.94, muted);
        ui.add_space(16.0);
        ui.scope(|ui| {
            ui.spacing_mut().slider_width = FADER_H;
            let r = ui.add(
                egui::Slider::new(gain_db, -60.0..=12.0)
                    .vertical()
                    .show_value(false)
                    .trailing_fill(true)
                    .step_by(0.5),
            );
            if r.double_clicked() {
                *gain_db = 0.0;
            }
            r.on_hover_text("Drag to change volume. Double-click for 0 dB.");
        });
    });
    let text = if *gain_db <= -60.0 { "−∞ dB".to_string() } else { format!("{:+.1} dB", gain_db) };
    ui.allocate_ui_with_layout(vec2(INNER_W, 18.0), Layout::top_down(Align::Center), |ui| {
        ui.label(RichText::new(text).monospace().size(12.5).color(if muted { MUTED } else { TEXT }));
    });
}

fn meter(ui: &mut egui::Ui, peak: f32, muted: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(7.0, FADER_H), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(3), Color32::from_rgb(10, 12, 17));
    let db = if peak > 0.0 { 20.0 * peak.log10() } else { -90.0 };
    let frac = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
    if frac <= 0.0 {
        return;
    }
    // Green up to -12 dB, yellow to -3 dB, red above.
    let seg = |from: f32, to: f32, color: Color32| {
        let a = from.min(frac);
        let b = to.min(frac);
        if b > a {
            let y0 = rect.bottom() - rect.height() * b;
            let y1 = rect.bottom() - rect.height() * a;
            let c = if muted { color.gamma_multiply(0.3) } else { color };
            p.rect_filled(
                egui::Rect::from_min_max(pos2(rect.left(), y0), pos2(rect.right(), y1)),
                CornerRadius::same(2),
                c,
            );
        }
    };
    seg(0.0, 0.8, GREEN);
    seg(0.8, 0.95, YELLOW);
    seg(0.95, 1.0, RED);
}

fn mute_button(ui: &mut egui::Ui, mute: &mut bool) {
    let (fill, text_color) = if *mute { (RED, Color32::from_rgb(40, 6, 12)) } else { (RAISED, MUTED) };
    let (rect, resp) = ui.allocate_exact_size(vec2(INNER_W, 30.0), Sense::click());
    let fill = if resp.hovered() && !*mute { HOVER } else { fill };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(8), fill);
    p.text(rect.center(), egui::Align2::CENTER_CENTER, "MUTE", FontId::proportional(12.5), text_color);
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        *mute = !*mute;
    }
}

fn route_pill(ui: &mut egui::Ui, label: &str, on: bool) -> bool {
    let (fill, color) = if on { (ACCENT, Color32::from_rgb(4, 30, 26)) } else { (RAISED, MUTED) };
    ui.add(
        egui::Button::new(RichText::new(short(label, 12)).size(12.0).strong().color(color))
            .fill(fill)
            .corner_radius(CornerRadius::same(13))
            .min_size(vec2(0.0, 24.0)),
    )
    .on_hover_text(format!("Send to {label}"))
    .clicked()
}

/// Lays out a strip as a fixed-size card, so every strip lines up.
/// Returns the card's height so the "add" cards next to it can match it.
fn strip_card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) -> f32 {
    card(STRIP)
        .show(ui, |ui| {
            ui.set_width(INNER_W);
            ui.set_min_height(STRIP_H - 24.0);
            ui.vertical(add);
        })
        .response
        .rect
        .height()
}

fn input_strip(
    ui: &mut egui::Ui,
    i: usize,
    input: &mut Input,
    outputs: &[String],
    lists: &Lists,
    level: f32,
    height: &mut f32,
) -> bool {
    let mut remove = false;
    *height = strip_card(ui, |ui| {
        remove = strip_header(ui, source_icon(&input.source), &mut input.name, ACCENT);

        let mut kind = kind_of(&input.source);
        egui::ComboBox::from_id_salt(("kind", i))
            .width(INNER_W)
            .selected_text(RichText::new(kind_label(kind)).small())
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
        match &mut input.source {
            Source::Mic { device } => {
                device_combo(ui, ("in-dev", i), device, &lists.recording, "Default mic")
            }
            Source::PlaybackDevice { device } => {
                device_combo(ui, ("in-pb", i), device, &lists.playback, "Default speakers")
            }
            Source::AllApps => {
                ui.add_sized(
                    vec2(INNER_W, 26.0),
                    egui::Label::new(RichText::new("Every app but FastMixer").small().color(MUTED)),
                );
            }
            Source::App { exe } => {
                let shown = if exe.is_empty() { "Pick an app…".to_string() } else { exe.clone() };
                egui::ComboBox::from_id_salt(("app", i))
                    .width(INNER_W)
                    .selected_text(RichText::new(short(&shown, 17)).small())
                    .show_ui(ui, |ui| {
                        ui.set_min_width(220.0);
                        if lists.apps.is_empty() {
                            ui.label(RichText::new("No app is playing sound").color(MUTED));
                        }
                        for a in &lists.apps {
                            ui.selectable_value(exe, a.clone(), a);
                        }
                        ui.separator();
                        ui.label(RichText::new("Or type the exe name").small().color(MUTED));
                        ui.add(egui::TextEdit::singleline(exe).hint_text("chrome.exe"));
                    });
            }
        }

        ui.add_space(6.0);
        fader(ui, &mut input.gain_db, level, input.mute);

        ui.label(RichText::new("SEND TO").size(10.5).color(MUTED).extra_letter_spacing(1.0));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
            for name in outputs {
                let on = input.send_to.contains(name);
                if route_pill(ui, name, on) {
                    if on {
                        input.send_to.retain(|n| n != name);
                    } else {
                        input.send_to.push(name.clone());
                    }
                }
            }
            if outputs.is_empty() {
                ui.label(RichText::new("Add an output first").small().color(MUTED));
            }
        });
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            mute_button(ui, &mut input.mute);
        });
    });
    remove
}

fn output_strip(
    ui: &mut egui::Ui,
    o: usize,
    output: &mut Output,
    lists: &Lists,
    level: f32,
    height: &mut f32,
) -> bool {
    let mut remove = false;
    *height = strip_card(ui, |ui| {
        remove = strip_header(ui, Icon::Speaker, &mut output.name, YELLOW);
        device_combo(ui, ("out-dev", o), &mut output.device, &lists.playback, "Default speakers");
        // Same height as the source picker on input strips, so faders line up.
        ui.add_space(34.0);
        ui.add_space(6.0);
        fader(ui, &mut output.gain_db, level, output.mute);
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            mute_button(ui, &mut output.mute);
        });
    });
    remove
}

fn add_strip_button(ui: &mut egui::Ui, label: &str, height: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(110.0, height), Sense::click());
    let p = ui.painter();
    let color = if resp.hovered() { ACCENT } else { BORDER };
    p.rect_stroke(rect, CornerRadius::same(12), Stroke::new(1.5, color), egui::StrokeKind::Inside);
    let tc = if resp.hovered() { ACCENT } else { MUTED };
    p.text(rect.center() - vec2(0.0, 12.0), egui::Align2::CENTER_CENTER, "+", FontId::proportional(28.0), tc);
    p.text(rect.center() + vec2(0.0, 16.0), egui::Align2::CENTER_CENTER, label, FontId::proportional(13.0), tc);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

// ---------- small widgets ----------

fn logo(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(8), RAISED);
    for (k, (x, h)) in [(9.0, 0.55), (15.0, 0.3), (21.0, 0.65)].iter().enumerate() {
        let x = rect.left() + x;
        p.line_segment([pos2(x, rect.top() + 7.0), pos2(x, rect.bottom() - 7.0)], Stroke::new(1.5, MUTED));
        let y = rect.top() + 7.0 + (rect.height() - 14.0) * h;
        let c = if k == 1 { YELLOW } else { ACCENT };
        p.rect_filled(egui::Rect::from_center_size(pos2(x, y), vec2(6.0, 4.0)), CornerRadius::same(1), c);
    }
}

fn pill(ui: &mut egui::Ui, dot: Color32, text: &str) {
    egui::Frame::new()
        .fill(RAISED)
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 4.0, dot);
                ui.label(RichText::new(text).size(12.5));
            });
        });
}

fn accent_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text).strong().color(Color32::from_rgb(4, 30, 26)))
        .fill(ACCENT)
        .corner_radius(CornerRadius::same(12))
}

fn divider(ui: &mut egui::Ui) {
    ui.add_space(6.0);
    let (r, _) = ui.allocate_exact_size(vec2(1.0, 22.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, BORDER);
    ui.add_space(6.0);
}

fn toggle(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(40.0, 22.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool(resp.id, *on);
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(11), if *on { ACCENT } else { HOVER });
    let x = egui::lerp((rect.left() + 11.0)..=(rect.right() - 11.0), t);
    p.circle_filled(pos2(x, rect.center().y), 8.0, Color32::WHITE);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}
