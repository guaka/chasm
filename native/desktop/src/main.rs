use eframe::egui::{self, *};
use engine::*;
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};
mod camera;
mod cast;
mod controller;
mod editor;
mod envelope;
mod fullscreen;
mod glitch;
mod input;
mod midi_island;
mod mixer;
mod movie;
mod order;
mod panels;
mod picture_drop;
mod recording;
mod samples;
mod session;
mod settings;
mod space;
mod video;
mod visual_fx;
mod visuals;
use editor::Cursor;
use samples::Browser;

const LIME: Color32 = Color32::from_rgb(194, 242, 104);
const AQUA: Color32 = Color32::from_rgb(101, 214, 209);
const PEACH: Color32 = Color32::from_rgb(255, 161, 116);
const MUTED: Color32 = Color32::from_rgb(147, 159, 178);
const INK: Color32 = Color32::from_rgb(15, 18, 24);
const PANEL: Color32 = Color32::from_rgb(24, 28, 36);
fn accent(ui: &mut Ui, label: &str) -> bool {
    ui.add(Button::new(RichText::new(label).color(INK).strong()).fill(LIME))
        .clicked()
}
fn label(ui: &mut Ui, text: impl Into<String>) {
    ui.label(RichText::new(text).size(11.).color(MUTED));
}
fn panel() -> Frame {
    Frame::new().fill(PANEL).inner_margin(12)
}
fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!("../Chasm.png"))
                    .expect("embedded Chasm icon"),
            )
            .with_inner_size([1280., 800.])
            .with_maximized(true)
            .with_min_inner_size([950., 630.]),
        ..Default::default()
    };
    eframe::run_native(
        "Chasm Native",
        options,
        Box::new(|cc| {
            let mut app = App::resume(&cc.egui_ctx);
            if std::env::args().any(|arg| arg == "--visuals") {
                app.view = View::Visuals;
            }
            Ok(Box::new(app))
        }),
    )
}

#[derive(PartialEq, Clone, Copy)]
enum View {
    Midi,
    Pattern,
    Mixer,
    Samples,
    Visuals,
    Video,
    Order,
    Help,
}

fn save_destination(project: Option<&Path>, save_as: bool) -> Option<PathBuf> {
    if !save_as && let Some(path) = project.filter(|p| !library::is_it(p)) {
        return Some(path.to_owned());
    }
    let (directory, filename) = save_defaults(project);
    let mut dialog = rfd::FileDialog::new()
        .add_filter("Chasm", &["json"])
        .set_file_name(filename);
    if let Some(dir) = directory {
        dialog = dialog.set_directory(dir);
    }
    dialog.save_file()
}

fn save_defaults(project: Option<&Path>) -> (Option<&Path>, &str) {
    let directory = project.and_then(Path::parent).filter(|dir| dir.is_dir());
    let filename = project
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .unwrap_or("song.json");
    (directory, filename)
}

enum Completed {
    Loaded(Box<Song>, PathBuf, u64),
    Saved(PathBuf, u64),
    Exported(PathBuf),
    Found(Vec<library::Item>),
    Fetched(Box<(library::Item, Sample)>),
}
struct Presentation {
    previous: View,
    already_fullscreen: bool,
    entered: bool,
}
struct App {
    target: Option<fullscreen::Target>,
    settings: settings::Settings,
    settings_open: bool,
    input: input::Controller,
    song: Song,
    player: audio::Player,
    view: View,
    cast: Option<cast::Preview>,
    presentation: Option<Presentation>,
    preview_click: Option<(View, f64, Pos2)>,
    pattern: usize,
    browser_target: Option<usize>,
    cursor: Cursor,
    undo: Vec<Song>,
    clip: Vec<Vec<Cell>>,
    octave: u8,
    step: usize,
    follow: bool,
    song_mode: bool,
    queued_pattern: Option<usize>,
    status: String,
    devices: Vec<String>,
    browser: Browser,
    camera: camera::Input,
    visuals: visuals::Stage,
    picture_drop: picture_drop::Target,
    deck: video::Deck,
    movie: Option<std::sync::Arc<movie::Progress>>,
    mp4: Option<movie::Options>,
    job: Option<mpsc::Receiver<anyhow::Result<Completed>>>,
    path: Option<PathBuf>,
    revision: u64,
    dirty: bool,
    confirm: Option<&'static str>,
    session: session::Autosave,
    mixer_track: usize,
    master_rack: bool,
}
impl App {
    fn new(ctx: &Context) -> Self {
        let mut style = (*ctx.style()).clone();
        let mut v = Visuals::dark();
        v.panel_fill = INK;
        v.window_fill = PANEL;
        v.extreme_bg_color = INK;
        v.widgets.inactive.bg_fill = Color32::from_rgb(44, 51, 63);
        v.widgets.inactive.weak_bg_fill = v.widgets.inactive.bg_fill;
        v.widgets.hovered.bg_fill = Color32::from_rgb(62, 74, 89);
        v.selection.bg_fill = Color32::from_rgb(53, 78, 66);
        v.selection.stroke = Stroke::new(1.0_f32, LIME);
        v.override_text_color = Some(Color32::from_rgb(221, 227, 234));
        style.visuals = v;
        style.spacing.item_spacing = vec2(7., 6.);
        style.spacing.button_padding = vec2(9., 5.);
        for (k, font) in &mut style.text_styles {
            if *k != TextStyle::Heading {
                *font = FontId::monospace(13.);
            }
        }
        ctx.set_style(style);
        let mut song = Song::default();
        visuals::initialize(&mut song);
        let player = audio::Player::new(song.clone());
        Self {
            song,
            player,
            input: Default::default(),
            view: View::Pattern,
            cast: None,
            presentation: None,
            target: None,
            settings: Default::default(),
            settings_open: false,
            preview_click: None,
            pattern: 0,
            browser_target: None,
            cursor: Cursor::default(),
            undo: vec![],
            clip: vec![],
            octave: 3,
            step: 1,
            follow: true,
            song_mode: false,
            queued_pattern: None,
            status: "Demo  /  Glass Circuit".into(),
            devices: midi::devices(),
            browser: Browser::default(),
            camera: Default::default(),
            visuals: Default::default(),
            picture_drop: Default::default(),
            deck: Default::default(),
            movie: None,
            mp4: None,
            job: None,
            path: None,
            revision: 0,
            dirty: false,
            confirm: None,
            session: Default::default(),
            mixer_track: 0,
            master_rack: false,
        }
    }
    fn change(&mut self) {
        visuals::reconcile(&mut self.song);
        self.dirty = true;
        self.revision += 1;
        self.player.update(self.song.clone());
    }
    fn remember(&mut self) {
        let cells = self
            .song
            .patterns
            .iter()
            .map(|p| p.rows.len() * self.song.tracks.len())
            .sum::<usize>();
        let cap = (2_000_000 / cells).clamp(2, 48);
        while self.undo.len() >= cap {
            self.undo.remove(0);
        }
        self.undo.push(self.song.clone());
    }
    fn undo(&mut self) {
        if let Some(song) = self.undo.pop() {
            self.visuals.cancel_fade();
            self.reset_input();
            self.song = song;
            self.mixer_track = self.mixer_track.min(self.song.tracks.len() - 1);
            self.pattern = self.pattern.min(self.song.patterns.len() - 1);
            self.reset_pattern_cursor();
            self.change();
        }
    }
    fn play(&mut self) {
        self.queued_pattern = None;
        self.player.play((!self.song_mode).then_some(self.pattern));
    }
    fn job(
        &mut self,
        desc: &str,
        work: impl FnOnce() -> anyhow::Result<Completed> + Send + 'static,
    ) {
        if self.job.is_some() {
            return;
        }
        self.status = desc.to_string();
        let (tx, rx) = mpsc::channel();
        self.job = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(work());
        });
    }
    fn poll(&mut self) {
        self.player.poll();
        if self
            .player
            .position()
            .is_none_or(|(p, _)| Some(p) == self.queued_pattern)
        {
            self.queued_pattern = None;
        }
        if let Some(err) = midi::last_error() {
            self.status = err;
        }
        let Some(rx) = &self.job else { return };
        let result = match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err(anyhow::anyhow!("Worker stopped")),
            Ok(r) => r,
        };
        self.job = None;
        self.movie = None;
        match result {
            Err(e) => self.status = format!("{e:#}"),
            Ok(Completed::Loaded(song, path, revision)) => {
                if self.revision == revision {
                    if library::is_it(&path) {
                        self.replace(*song, None);
                        self.pattern = self.song.order[0];
                        self.reset_pattern_cursor();
                        self.song_mode = true;
                        self.follow = true;
                        self.dirty = true;
                        let warning = if self
                            .song
                            .instruments
                            .iter()
                            .any(|i| i.name.starts_with("[partial]"))
                        {
                            "Damaged audio · affected samples marked [partial] · "
                        } else {
                            ""
                        };
                        self.status = format!(
                            "{warning}Imported {} · {} tracks · IT effects and envelopes are approximate · Save as JSON",
                            path.file_name().unwrap_or_default().to_string_lossy(),
                            self.song.tracks.len()
                        );
                    } else {
                        self.replace(*song, Some(path));
                    }
                } else {
                    self.status =
                        "Open cancelled because you edited the project during loading".into();
                }
            }
            Ok(Completed::Saved(path, revision)) => {
                self.dirty = self.revision != revision;
                self.status = format!("Saved {}", path.display());
                self.path = Some(path);
            }
            Ok(Completed::Exported(path)) => self.status = format!("Rendered {}", path.display()),
            Ok(Completed::Found(items)) => {
                self.status = format!("{} results from Openverse", items.len());
                self.browser.results = items;
            }
            Ok(Completed::Fetched(pair)) => {
                let (item, sample) = *pair;
                self.status = format!("Preview  /  {}", item.title);
                self.player.preview(sample.pcm.clone(), sample.rate);
                self.browser.history.touch(&item);
                if let Err(e) = self.browser.history.save() {
                    self.status = e.to_string();
                }
                self.browser.selected = Some((item, sample));
            }
        }
    }
    fn replace(&mut self, song: Song, path: Option<PathBuf>) {
        self.cast = None;
        self.reset_input();
        self.player.stop();
        self.status = path.as_ref().map_or_else(
            || "New project".into(),
            |p| format!("Opened {}", p.display()),
        );
        self.deck = Default::default();
        self.camera = Default::default();
        self.visuals = Default::default();
        self.visuals.sync_performance(&self.player);
        self.song = song;
        visuals::initialize(&mut self.song);
        self.mixer_track = 0;
        self.revision += 1;
        self.cursor = Cursor::default();
        self.undo.clear();
        self.clip.clear();
        self.pattern = 0;
        self.browser_target = None;
        self.player.update(self.song.clone());
        self.path = path;
        self.dirty = false;
        self.view = View::Pattern;
    }
    fn file(&mut self, action: &'static str) {
        if self.job.is_some() {
            self.status = "Wait for the current operation to finish".into();
            return;
        }
        if matches!(action, "New" | "Open") && self.dirty {
            self.confirm = Some(action);
            return;
        }
        self.run_action(action);
    }
    fn run_action(&mut self, action: &str) {
        let dialog = rfd::FileDialog::new();
        match action {
            "New" => self.replace(Song::blank(), None),

            "Open" => {
                if let Some(path) = dialog
                    .add_filter("Chasm and Impulse Tracker", &["json", "it", "IT"])
                    .pick_file()
                {
                    let revision = self.revision;
                    self.job("Opening project", move || {
                        Ok(Completed::Loaded(
                            Box::new(library::load(&path)?),
                            path,
                            revision,
                        ))
                    });
                }
            }
            "Save" | "Save As" => {
                if let Some(path) = save_destination(self.path.as_deref(), action == "Save As") {
                    let song = self.song.clone();
                    let rev = self.revision;
                    self.job("Saving project", move || {
                        library::save(&path, &song)?;
                        Ok(Completed::Saved(path, rev))
                    });
                }
            }
            "MP4" => {
                self.cursor.held = None;
                self.preview_click = None;
                self.mp4 = Some(movie::Options::new(self.song.clone(), self.settings.output));
            }
            "WAV" => {
                if let Some(path) = dialog
                    .add_filter("WAV", &["wav"])
                    .set_file_name("mix.wav")
                    .save_file()
                {
                    let song = self.song.clone();
                    self.job("Rendering song", move || {
                        audio::export(&song, &path)?;
                        Ok(Completed::Exported(path))
                    });
                }
            }
            _ => {}
        }
    }
    fn header(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let (logo, _) = ui.allocate_exact_size(vec2(32., 26.), Sense::hover());
            for (i, h) in [8., 17., 25., 13., 20., 8.].iter().enumerate() {
                let c = logo.left_center() + vec2(3. + i as f32 * 5., 0.);
                ui.painter()
                    .rect_filled(Rect::from_center_size(c, vec2(3., *h)), 1., LIME);
            }
            ui.label(
                RichText::new("CHASM")
                    .size(21.)
                    .strong()
                    .color(Color32::WHITE),
            );
            ui.separator();
            if self.player.position().is_some() {
                if ui.button("■ Stop").clicked() {
                    self.player.stop();
                }
            } else if accent(ui, "▶ Play") {
                self.play();
            }
            let mode = self.song_mode;
            ui.selectable_value(&mut self.song_mode, false, "Pattern");
            ui.selectable_value(&mut self.song_mode, true, "Song");
            if mode != self.song_mode && self.player.position().is_some() {
                self.play();
            }
            ui.separator();
            label(ui, "BPM");
            let mut changed = ui
                .add(
                    DragValue::new(&mut self.song.bpm)
                        .range(32.0..=255.)
                        .speed(0.25),
                )
                .changed();
            label(ui, "TICKS");
            changed |= ui
                .add(DragValue::new(&mut self.song.ticks).range(1..=24))
                .changed();
            if changed {
                self.change();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Settings").on_hover_text("Cmd/Ctrl+,").clicked() {
                    self.settings_open = true;
                    self.cursor.held = None;
                }
                for action in ["MP4", "WAV", "Save As", "Save", "Open", "New"] {
                    if ui.button(action).clicked() {
                        self.file(action);
                    }
                }
                let title = self
                    .path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .and_then(|s| s.to_str())
                    .unwrap_or("Untitled");
                if ui.available_width() > 100. {
                    label(
                        ui,
                        format!(
                            "{}{}",
                            title.chars().take(17).collect::<String>(),
                            if self.dirty { " *" } else { "" }
                        ),
                    );
                }
            });
        });
        ui.add_space(4.);
        ui.horizontal(|ui| {
            for (name, view) in [
                ("F2  Editor", View::Pattern),
                ("F3  Mixer", View::Mixer),
                ("F4  Samples", View::Samples),
                ("F6  Order", View::Order),
                ("F7  Visuals", View::Visuals),
                ("F9  Video", View::Video),
                ("F1  Keys", View::Help),
            ] {
                let text = RichText::new(name).color(if self.view == view { LIME } else { MUTED });
                ui.selectable_value(&mut self.view, view, text);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.camera.running()
                    && ui
                        .button(RichText::new("● Stop camera").color(PEACH))
                        .clicked()
                {
                    self.stop_camera();
                }
                let meter = self.player.meter().clamp(0., 1.);
                let (rect, _) = ui.allocate_exact_size(vec2(105., 12.), Sense::hover());
                for i in 0..21 {
                    let c = if i as f32 >= meter * 21. {
                        Color32::from_gray(55)
                    } else if i >= 18 {
                        PEACH
                    } else {
                        LIME
                    };
                    ui.painter().rect_filled(
                        Rect::from_min_size(rect.min + vec2(i as f32 * 5., 0.), vec2(3., 12.)),
                        0.,
                        c,
                    );
                }
                label(ui, "OUT");
                if let Some((p, r)) = self.player.position() {
                    let next = self
                        .queued_pattern
                        .map_or_else(String::new, |q| format!(" → {q:02X}"));
                    ui.colored_label(AQUA, format!("PAT {p:02X}{next}   ROW {r:02X}"));
                } else {
                    label(ui, "STOPPED");
                }
            });
        });
    }
}
impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &Context, input: &mut RawInput) {
        if self.view == View::Pattern
            && !self.settings_open
            && self.mp4.is_none()
            && self.confirm.is_none()
            && !ctx.wants_keyboard_input()
        {
            self.transpose_scroll(input);
        }
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.release_target();
        if let Err(e) = self.flush_session() {
            eprintln!("Session save failed: {e:#}");
        }
    }
    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        self.poll_picture();
        self.poll_camera(ctx);
        self.prepare_target(frame);
        self.picture_drop = picture_drop::Target::read(ctx, frame);
        self.draw(ctx);
        self.finish_picture_drop(ctx);
        self.update_cast(ctx);
    }
}
impl App {
    fn enter_presentation(&mut self, ctx: &Context, previous: View) {
        let already_fullscreen = ctx.input(|i| i.viewport().fullscreen == Some(true));
        self.presentation = Some(Presentation {
            previous,
            already_fullscreen,
            entered: already_fullscreen,
        });
        self.preview_click = None;
        self.cursor.held = None;
        self.view = View::Visuals;
        if !already_fullscreen {
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(true));
        }
        ctx.request_repaint();
    }

    fn show_presentation(&mut self, ctx: &Context) -> bool {
        let shortcut = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                Event::Key {
                    key: key @ (Key::Comma | Key::F | Key::R),
                    pressed: true,
                    repeat: false,
                    modifiers: m,
                    ..
                } if m.command && !m.shift && !m.alt && self.confirm.is_none() => Some(*key),
                _ => None,
            })
        });
        if shortcut == Some(Key::Comma) {
            self.cursor.held = None;
            self.preview_click = None;
            self.settings_open = true;
        }
        if shortcut == Some(Key::F) && self.presentation.is_none() {
            self.settings_open = false;
            self.enter_presentation(ctx, self.view);
            return true;
        }
        let (now, click) = ctx.input(|i| {
            (
                i.time,
                i.pointer
                    .interact_pos()
                    .filter(|_| i.pointer.primary_clicked()),
            )
        });
        let mut double = false;
        if let Some((origin, when, pos)) = self.preview_click {
            if self.view != View::Visuals || now - when > 0.35 || self.confirm.is_some() {
                self.preview_click = None;
            } else if let Some(next) = click {
                self.preview_click = None;
                double = next.distance(pos) < 8.;
                if double && self.presentation.is_none() {
                    self.enter_presentation(ctx, origin);
                    return true;
                }
            }
        }
        let Some(state) = &mut self.presentation else {
            return false;
        };
        let full = ctx.input(|i| i.viewport().fullscreen);
        state.entered |= full == Some(true);
        let object = double.then_some(self.visuals.field.clicked_track).flatten();
        if (double && object.is_none())
            || matches!(shortcut, Some(Key::Comma | Key::F))
            || ctx.input(|i| i.key_pressed(Key::Escape))
            || self.confirm.is_some()
            || (state.entered && full == Some(false))
        {
            if !state.already_fullscreen {
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
            }
            self.view = state.previous;
            self.visuals.clear_pointer();
            self.visuals.reset_zoom();
            self.visuals.sync_performance(&self.player);
            self.presentation = None;
            self.preview_click = None;
            ctx.request_repaint();
            return true;
        }
        if let Some(track) = object {
            if self.song.video_layers.iter().any(|l| l.track == track) {
                self.visuals.selected = Some(track);
                self.randomize_visuals(ctx, track, false);
            }
        } else if shortcut == Some(Key::R) {
            let track = self
                .visuals
                .selected
                .filter(|&ch| ch < self.song.tracks.len())
                .unwrap_or(self.cursor.ch);
            self.randomize_visuals(ctx, track, true);
        }
        if let Some(pos) = click.filter(|_| !double) {
            self.preview_click = Some((self.view, now, pos));
        }
        if ctx.input(|i| i.key_pressed(Key::F8)) {
            self.player.stop();
        } else if ctx.input(|i| i.key_pressed(Key::F5)) {
            self.play();
        } else if ctx.input(|i| i.key_pressed(Key::Space)) {
            if self.player.position().is_some() {
                self.player.stop()
            } else {
                self.play()
            }
        }
        ctx.set_cursor_icon(CursorIcon::None);
        CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
            if let Some(target) = &mut self.target {
                target.paint(ui, &mut self.visuals, &self.player, &self.song);
            } else {
                self.visuals.fullscreen_pointer(ui, ui.max_rect());
                self.visuals
                    .paint(ui, &self.player, &self.song, ui.max_rect());
            }
        });
        self.visuals.sync_performance(&self.player);
        self.commit_visual_drag();
        ctx.request_repaint();
        true
    }

    fn draw(&mut self, ctx: &Context) {
        self.poll_input();
        self.poll();
        ctx.request_repaint_after(Duration::from_millis(
            if self.player.position().is_some() || self.input.connected {
                16
            } else {
                70
            },
        ));
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.job.is_some() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.status = "Wait for the current operation to finish before closing".into();
            } else if let Err(e) = self.flush_session() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.status =
                    format!("Session save failed. Save your project before closing. {e:#}");
                self.confirm = Some("Close without restoring");
            } else {
                return;
            }
        }
        if self.mp4.is_none() && self.show_presentation(ctx) {
            self.sync_input();
            self.autosave();
            return;
        }
        let initial_settings = self.settings;
        let track_tab = self.mp4.is_none()
            && !self.settings_open
            && self.view == View::Pattern
            && self.confirm.is_none()
            && !ctx.wants_keyboard_input()
            && ctx.input(|i| i.key_pressed(Key::Tab));
        if ctx.wants_keyboard_input() || self.confirm.is_some() {
            self.cursor.held = None;
        }
        if let Some(action) = self.confirm {
            egui::Modal::new(Id::new("confirm")).show(ctx, |ui| {
                ui.heading(if action == "Close without restoring" {
                    "Session save failed. Close anyway?"
                } else {
                    "Discard unsaved changes?"
                });
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        self.confirm = None;
                    }
                    if ui
                        .button(if action == "Close without restoring" {
                            "Close without saving".into()
                        } else {
                            format!("Discard and {}", action.to_lowercase())
                        })
                        .clicked()
                    {
                        self.confirm = None;
                        if action == "Close without restoring" {
                            self.session = Default::default();
                            ctx.send_viewport_cmd(ViewportCommand::Close);
                        } else {
                            self.run_action(action);
                        }
                    }
                });
            });
        } else if self.mp4.is_some() {
            self.export_dialog(ctx);
        } else if self.settings_open {
            self.settings_dialog(ctx);
        } else if !ctx.wants_keyboard_input() {
            self.keys(ctx);
        }
        let previous_pattern = self.pattern;
        let previous_track = self.cursor.ch;
        TopBottomPanel::top("transport")
            .exact_height(88.)
            .frame(panel())
            .show(ctx, |ui| self.header(ui));
        TopBottomPanel::bottom("status")
            .frame(panel())
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    self.midi_strip(ui);
                    self.input.island.strip(ui);
                    if self.job.is_some() {
                        ui.spinner();
                        if let Some(movie) = &self.movie {
                            movie.ui(ui);
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add(
                            Label::new(
                                RichText::new(env!("CHASM_BUILD_TIME"))
                                    .monospace()
                                    .size(11.)
                                    .color(MUTED),
                            )
                            .extend(),
                        )
                        .on_hover_text("Chasm Native build time · local time on the build machine");
                        ui.add_space(6.);
                        label(
                            ui,
                            format!(
                                "{}  /  {} stream errors",
                                self.player.status,
                                self.player.xruns()
                            ),
                        );
                        ui.add(Label::new(RichText::new(&self.status).color(AQUA)).truncate())
                            .on_hover_text(&self.status);
                    });
                });
            });
        self.midi_monitor(ctx);
        if !matches!(self.view, View::Video | View::Samples) {
            self.browser_target = None;
        }
        if self.view == View::Video {
            SidePanel::right("clip browser")
                .default_width(292.)
                .min_width(268.)
                .frame(panel())
                .show(ctx, |ui| {
                    self.with_preview(ui, false, |app, ui| {
                        app.deck.browser(ui, &mut app.settings.import)
                    });
                });
        }
        if matches!(self.view, View::Pattern | View::Samples) {
            SidePanel::right("instrument")
                .default_width(287.)
                .min_width(262.)
                .max_width(410.)
                .frame(panel())
                .show(ctx, |ui| {
                    self.with_preview(ui, false, |app, ui| {
                        ScrollArea::vertical().show(ui, |ui| {
                            app.inspector(ui);
                            if app.view == View::Pattern {
                                ui.separator();
                                app.track_graphics(ui, app.cursor.ch);
                            }
                        });
                    })
                });
        }
        CentralPanel::default()
            .frame(Frame::new().fill(INK).inner_margin(12))
            .show(ctx, |ui| match self.view {
                View::Midi => self.with_preview(ui, true, |app, ui| app.midi_panel(ui)),
                View::Pattern => self.grid(ui),
                View::Mixer => self.mixer(ui),
                View::Samples => self.samples(ui),
                View::Order => self.with_preview(ui, true, |app, ui| app.order(ui)),
                View::Visuals => self.stage(ui),
                View::Video => self.video_panel(ui),
                View::Help => self.with_preview(ui, true, |_, ui| panels::help(ui)),
            });
        if self.pattern != previous_pattern && !self.follow && self.player.position().is_some() {
            self.player.queue_pattern(self.pattern);
            self.queued_pattern = Some(self.pattern);
        }
        if self.view == View::Pattern
            && self.cursor.ch != previous_track
            && self
                .song
                .video_layers
                .iter()
                .any(|l| l.track == self.cursor.ch)
        {
            self.visuals.selected = Some(self.cursor.ch);
        }
        if self.settings != initial_settings {
            self.save_settings();
        }
        // The tracker uses Tab to change tracks. egui also tries to focus a toolbar button.
        self.sync_input();
        self.autosave();
        if track_tab {
            ctx.memory_mut(|m| m.stop_text_input());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_reuses_the_loaded_json_without_a_dialog() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("my song.json");
        library::save(&path, &Song::blank())?;
        let mut song = library::load(&path)?;
        song.bpm = 157.;
        let destination = save_destination(Some(&path), false).unwrap();
        assert_eq!(destination, path);
        library::save(&destination, &song)?;
        assert_eq!(library::load(&path)?.bpm, 157.);
        Ok(())
    }

    #[test]
    fn save_dialog_uses_current_project_name_and_folder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("song v2.final.json");
        assert_eq!(
            save_defaults(Some(&path)),
            (Some(dir.path()), "song v2.final.json")
        );
        assert_eq!(save_defaults(None), (None, "song.json"));
        drop(dir);
        assert_eq!(save_defaults(Some(&path)), (None, "song v2.final.json"));
    }

    fn draw(ctx: &Context, app: &mut App, events: Vec<Event>) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100., 680.))),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| app.draw(ctx));
    }
    fn key(k: Key) -> Event {
        Event::Key {
            key: k,
            physical_key: Some(k),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    #[ignore = "Opens the default audio device"]
    fn pattern_copy_and_browsing_keep_the_track_instrument() {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        app.replace(Song::blank(), None);
        app.cursor.ch = 3;
        app.cursor.row = 4;
        app.song.patterns[0].rows[4][3].note = Some(48);
        app.song.patterns[0].rows[4][3].instrument = 7;
        app.duplicate_pattern();
        assert_eq!(app.song.order, [0, 1]);
        assert_eq!(
            (
                app.pattern,
                app.cursor.ch,
                app.cursor.row,
                app.track_sound()
            ),
            (1, 3, 0, 7)
        );
        app.view = View::Video;
        app.browser_target = Some(2);
        draw(&ctx, &mut app, vec![]);
        assert_eq!(app.browser_target, Some(2));
        draw(&ctx, &mut app, vec![key(Key::F2), key(Key::Z)]);
        assert_eq!(app.song.patterns[1].rows[0][3].instrument, 7);
        assert!(app.song.patterns[1].rows[0][3].note.is_some());
        assert_eq!(app.song.patterns[0].rows[0][3].note, None);
        app.undo();
        app.undo();
        assert_eq!(app.song.order, [0]);
        assert_eq!((app.pattern, app.cursor.ch, app.track_sound()), (0, 3, 7));
    }

    #[test]
    #[ignore = "Opens the default audio device"]
    fn settings_and_presentation_shortcuts() {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        let command = |k| {
            let mut e = key(k);
            if let Event::Key { modifiers, .. } = &mut e {
                *modifiers = Modifiers::COMMAND;
            }
            let mut up = e.clone();
            if let Event::Key { pressed, .. } = &mut up {
                *pressed = false;
            }
            vec![e, up]
        };
        draw(&ctx, &mut app, command(Key::Comma));
        assert!(app.settings_open);
        draw(&ctx, &mut app, vec![key(Key::Escape)]);
        assert!(!app.settings_open);
        for view in [View::Pattern, View::Mixer, View::Order, View::Visuals] {
            app.view = view;
            draw(&ctx, &mut app, command(Key::F));
            assert!(app.presentation.is_some() && app.view == View::Visuals);
            draw(&ctx, &mut app, command(Key::F));
            assert!(app.presentation.is_none() && app.view == view);
        }
        assert!(!app.dirty);
        app.replace(Song::blank(), None);
        app.song.patterns[0].rows[0][1].note = Some(38);
        app.song.patterns[0].rows[1][4].note = Some(60);
        let before = serde_json::to_value(&app.song).unwrap();
        draw(&ctx, &mut app, command(Key::F));
        draw(&ctx, &mut app, command(Key::R));
        assert!(app.presentation.is_some());
        assert_eq!(app.undo.len(), 1);
        for ch in [1, 4] {
            assert!(app.song.video_layers.iter().any(|layer| layer.track == ch));
        }
        draw(&ctx, &mut app, command(Key::F));
        draw(&ctx, &mut app, command(Key::Z));
        assert_eq!(serde_json::to_value(&app.song).unwrap(), before);
    }

    #[test]
    #[ignore = "Opens the default audio device"]
    fn double_click_presents_and_restores_view() {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        let mut time = 0.;
        let mut click = |app: &mut App, pos: Pos2| {
            for pressed in [true, false] {
                time += 0.045;
                let input = RawInput {
                    time: Some(time),
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100., 680.))),
                    events: vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        },
                    ],
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| app.draw(ctx));
            }
        };
        let corner = pos2(990., 565.);
        draw(&ctx, &mut app, vec![Event::PointerMoved(corner)]);
        click(&mut app, corner);
        assert!(app.view == View::Visuals && app.presentation.is_none());
        click(&mut app, corner);
        assert!(app.presentation.is_some());
        app.song = Song::blank();
        app.song.add_video_layer(0);
        app.song.video_layers[0].scale = 0.4;
        app.song.video_layers[0].source = LayerSource::Picture;
        app.song.tracks[0].picture = Some(Still {
            title: "Test".into(),
            path: "test.rgba".into(),
            size: [1, 1],
            rgba: vec![255; 4].into(),
            notes_only: false,
        });
        let center = pos2(550., 340.);
        for _ in 0..3 {
            draw(&ctx, &mut app, vec![Event::PointerMoved(center)]);
        }
        click(&mut app, center);
        click(&mut app, center);
        assert!(app.presentation.is_some());
        assert_ne!(
            app.song.tracks[0].visual_params(LayerSource::Picture),
            VisualParams::default()
        );
        assert_eq!(app.song.video_layers[0].scale, 0.4);
        let center = pos2(35., 35.);
        click(&mut app, center);
        click(&mut app, center);
        assert!(app.presentation.is_none() && app.view == View::Pattern);
        app.view = View::Visuals;
        draw(&ctx, &mut app, vec![Event::PointerMoved(corner)]);
        click(&mut app, corner);
        click(&mut app, corner);
        assert!(app.presentation.is_some());
        draw(&ctx, &mut app, vec![key(Key::Escape)]);
        assert!(app.presentation.is_none() && app.view == View::Visuals);
    }

    #[test]
    #[ignore = "Opens the default audio device"]
    fn preview_opens_visuals_from_every_view() {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        let pos = pos2(990., 565.);
        for view in [
            View::Pattern,
            View::Mixer,
            View::Samples,
            View::Order,
            View::Help,
            View::Video,
        ] {
            app.view = view;
            draw(&ctx, &mut app, vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                draw(
                    &ctx,
                    &mut app,
                    vec![Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    }],
                );
            }
            assert!(
                app.view == View::Visuals,
                "preview failed for view {}",
                view as usize
            );
        }
    }

    #[test]
    #[ignore = "Opens the default audio device"]
    fn drag_preview_moves_only_selected_layer() {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        app.song.video_layers.clear();
        app.song.add_video_layer(1);
        app.song.add_video_layer(2);
        app.visuals.selected = Some(1);
        let start = pos2(975., 560.);
        let end = pos2(1015., 540.);
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        draw(&ctx, &mut app, vec![Event::PointerMoved(start)]);
        draw(&ctx, &mut app, vec![button(start, true)]);
        draw(&ctx, &mut app, vec![Event::PointerMoved(end)]);
        draw(&ctx, &mut app, vec![button(end, false)]);
        assert!(app.view == View::Pattern);
        let [x, y] = app.song.video_layers[0].center;
        assert!(x > 0.5 && y < 0.5);
        assert_eq!(app.song.video_layers[1].center, [0.5; 2]);
        app.undo();
        assert_eq!(app.song.video_layers[0].center, [0.5; 2]);
        app.view = View::Visuals;
        draw(&ctx, &mut app, vec![]);
    }

    #[test]
    #[ignore = "Uses CoreAudio and Openverse. Plays a quiet demo."]
    fn live_editor() -> anyhow::Result<()> {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        app.song.master = 0.05;
        app.change();
        app.follow = false;
        app.play();
        let (tx, rx) = mpsc::channel();
        app.job("Testing Openverse", move || {
            let items = library::search("hat", 1, 5)?;
            let sample =
                library::fetch(items.first().ok_or_else(|| anyhow::anyhow!("No sounds"))?)?;
            tx.send(sample)?;
            Ok(Completed::Found(items))
        });
        let mut peak = 0f32;
        let start = std::time::Instant::now();
        let mut frames = 0;
        while frames < 120 || app.job.is_some() {
            assert!(start.elapsed() < Duration::from_secs(65), "Network timeout");
            let mut events = vec![
                Event::PointerMoved(pos2(300., 400.)),
                Event::MouseWheel {
                    unit: MouseWheelUnit::Point,
                    delta: vec2(0., if frames % 20 < 10 { -40. } else { 40. }),
                    modifiers: Modifiers::NONE,
                },
            ];
            if frames < 100 && frames % 5 == 1 {
                events.push(key(Key::Z));
                let mut release = key(Key::Z);
                if let Event::Key { pressed, .. } = &mut release {
                    *pressed = false;
                }
                events.push(release);
            }
            draw(&ctx, &mut app, events);
            peak = peak.max(app.player.meter());
            std::thread::sleep(Duration::from_millis(12));
            frames += 1;
        }
        app.player.stop();
        eprintln!(
            "{frames} frames, {} edits, {}, peak {peak}, {} stream errors, {}",
            app.revision - 1,
            app.player.status,
            app.player.xruns(),
            app.status
        );
        assert!(rx.try_recv()?.pcm.len() > 100);
        assert_eq!(app.revision, 21);
        assert_eq!(app.player.xruns(), 0);
        assert!(peak > 0.);
        draw(&ctx, &mut app, vec![key(Key::Tab)]);
        draw(&ctx, &mut app, vec![key(Key::Semicolon)]);
        assert_eq!(app.song.patterns[0].rows[20][1].note, Some(OFF));
        draw(&ctx, &mut app, vec![key(Key::ArrowUp), Event::Copy]);
        draw(
            &ctx,
            &mut app,
            vec![key(Key::ArrowDown), Event::Paste("".into())],
        );
        assert_eq!(app.song.patterns[0].rows[21][1].note, Some(OFF));
        app.undo();
        assert_eq!(app.song.patterns[0].rows[21][1].note, None);
        for view in [
            View::Visuals,
            View::Mixer,
            View::Order,
            View::Samples,
            View::Help,
            View::Pattern,
        ] {
            app.view = view;
            draw(&ctx, &mut app, vec![]);
        }
        Ok(())
    }
}
