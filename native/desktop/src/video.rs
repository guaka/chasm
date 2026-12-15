use super::*;
use library::video::{self, Clip, FPS, FRAME, HEIGHT, Source, WIDTH};

enum ResultData {
    List(Source, Vec<Clip>, bool, u32),
    Loaded(Box<(Video, Sample)>),
}

#[derive(Default)]
struct SoundFilter {
    enabled: bool,
    matches: Vec<bool>,
    skipped: usize,
    worker: Option<mpsc::Receiver<anyhow::Result<bool>>>,
}

impl SoundFilter {
    fn reset(&mut self) {
        self.worker = None;
        self.matches.clear();
        self.skipped = 0;
    }

    fn update(&mut self, clips: &[Clip]) {
        if !self.enabled {
            self.worker = None;
            return;
        }
        if let Some(rx) = &self.worker {
            for result in rx.try_iter() {
                self.skipped += usize::from(result.is_err());
                self.matches.push(result.unwrap_or(false));
            }
        }
        if self.matches.len() == clips.len() {
            self.worker = None;
        } else if self.worker.is_none() {
            let remaining = clips[self.matches.len()..].to_vec();
            // The receiver belongs to this page. Dropping it stops the scan
            // after the current probe and discards any stale replies.
            let (tx, rx) = mpsc::channel();
            self.worker = Some(rx);
            std::thread::spawn(move || {
                for clip in remaining {
                    if tx.send(video::has_sound(&clip)).is_err() {
                        break;
                    }
                }
            });
        }
    }

    fn show(&self, index: usize) -> bool {
        !self.enabled || self.matches.get(index) == Some(&true)
    }
}

pub struct Deck {
    query: String,
    searched: String,
    source: Source,
    provider: Option<Source>,
    page: u32,
    more: bool,
    results: Vec<Clip>,
    sound: SoundFilter,
    job: Option<mpsc::Receiver<anyhow::Result<ResultData>>>,
    message: String,
    candidate: Option<Box<(Video, Sample)>>,
    audition: bool,
    picture: Picture,
}

// Independent textures keep browser auditions from overwriting the playing
// instrument's image when F9 and the miniature stage share a frame.
#[derive(Default)]
pub(super) struct Picture {
    texture: Option<TextureHandle>,
    current: Option<(String, Moment)>,
}
// A quantized crossfade between adjacent decoded frames. Never interpolate
// beyond trim points or across a loop cut.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Moment {
    frame: usize,
    next: usize,
    mix: u8,
}

impl Moment {
    const STEP: usize = 48000 / FPS;
    fn new(pos: usize, start: usize, end: usize, reverse: bool) -> Self {
        let frame = pos / Self::STEP;
        let next = if reverse {
            frame.saturating_sub(1).max(start)
        } else {
            (frame + 1).min(end.saturating_sub(1))
        };
        let mix = if frame == next {
            0
        } else {
            ((pos % Self::STEP) * 256 / Self::STEP) as u8
        };
        Self { frame, next, mix }
    }

    pub fn instrument(i: &Instrument, pos: usize) -> Self {
        let count = i.video.as_ref().map_or(0, |v| v.pixels.len() / FRAME);
        let end = if i.video_end == 0 {
            count
        } else {
            count.min(i.video_end as usize)
        };
        Self::new(pos, i.video_start as usize, end, i.video_reverse)
    }

    fn image(self, video: &Video) -> ColorImage {
        let pixels = |index: usize| &video.pixels[index * FRAME..(index + 1) * FRAME];
        let a = pixels(self.frame);
        if self.mix == 0 || self.next >= video.pixels.len() / FRAME {
            return ColorImage::from_rgb([WIDTH, HEIGHT], a);
        }
        let b = pixels(self.next);
        let mix = u16::from(self.mix);
        let pixels = a
            .as_chunks::<3>()
            .0
            .iter()
            .zip(b.as_chunks::<3>().0.iter())
            .map(|(a, b)| {
                let channel = |k: usize| {
                    ((u16::from(a[k]) * (256 - mix) + u16::from(b[k]) * mix + 128) >> 8) as u8
                };
                Color32::from_rgb(channel(0), channel(1), channel(2))
            })
            .collect();
        ColorImage {
            size: [WIDTH, HEIGHT],
            pixels,
        }
    }
}

impl Default for Deck {
    fn default() -> Self {
        Self {
            query: "waves".into(),
            searched: String::new(),
            source: Source::Auto,
            provider: None,
            page: 0,
            more: false,
            results: vec![],
            sound: Default::default(),
            job: None,
            message: "CC0, CC BY and CC BY-SA  ·  Up to 6s".into(),
            candidate: None,
            audition: false,
            picture: Picture::default(),
        }
    }
}
impl Deck {
    fn reset_search(&mut self) {
        self.results.clear();
        self.sound.reset();
        self.provider = None;
        self.page = 0;
        self.more = false;
    }

    fn run(&mut self, work: impl FnOnce() -> anyhow::Result<ResultData> + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        self.job = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(work());
        });
    }
    fn poll(&mut self) {
        let Some(rx) = &self.job else { return };
        let result = match rx.try_recv() {
            Ok(x) => x,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err(anyhow::anyhow!("Video worker stopped")),
        };
        self.job = None;
        match result {
            Err(e) => self.message = format!("{e:#}"),
            Ok(ResultData::List(provider, list, more, page)) => {
                self.provider = Some(provider);
                self.page = page;
                self.more = more;
                self.sound.reset();
                self.results = list;
                self.message = if self.results.is_empty() {
                    "No matching CC videos on this page.".into()
                } else {
                    "CC0, CC BY or CC BY-SA  ·  First 6s".into()
                };
            }
            Ok(ResultData::Loaded(media)) => {
                self.message = if media.1.format.contains("silent") {
                    "Silent clip · no audio stream".into()
                } else {
                    "Ready to preview".into()
                };
                self.candidate = Some(media);
                self.audition = false;
            }
        }
    }
    pub(super) fn browser(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.heading("Clips");
            if ui
                .add_enabled(self.job.is_none(), Button::new("Open local…"))
                .clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("Video", &["mp4", "mov", "webm", "mkv", "ogv"])
                    .pick_file()
            {
                self.message = "Decoding…".into();
                self.run(move || Ok(ResultData::Loaded(Box::new(video::load_local(&path)?))));
            }
        });
        let mut request = None;
        ui.add_enabled_ui(self.job.is_none(), |ui| {
            let previous = self.source;
            ui.horizontal(|ui| {
                label(ui, "Source");
                ComboBox::from_id_salt("video source")
                    .width(176.)
                    .selected_text(self.source.name())
                    .show_ui(ui, |ui| {
                        for source in [Source::Auto, Source::Commons, Source::Archive] {
                            ui.selectable_value(&mut self.source, source, source.name());
                        }
                    })
                    .response
                    .on_hover_text(
                        "Auto tries Internet Archive if Commons fails or finds no usable clips.",
                    );
            });
            if previous != self.source {
                self.reset_search();
                self.message = "CC0, CC BY and CC BY-SA  ·  Up to 6s".into();
            }
            ui.horizontal(|ui| {
                let query = ui.add(
                    TextEdit::singleline(&mut self.query)
                        .desired_width((ui.available_width() - 86.).max(60.)),
                );
                if accent(ui, "Search")
                    || query.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
                {
                    self.searched = self.query.clone();
                    self.reset_search();
                    request = Some(0);
                }
            });
            ui.horizontal(|ui| {
                if ui.add_enabled(self.page > 0, Button::new("‹")).clicked() {
                    request = Some(self.page - 1);
                }
                label(ui, format!("Page {}", self.page + 1));
                if ui.add_enabled(self.more, Button::new("›")).clicked() {
                    request = Some(self.page + 1);
                }
                if self.job.is_some() {
                    ui.spinner();
                }
            });
        });
        ui.checkbox(&mut self.sound.enabled, "Sound only")
            .on_hover_text("Check the first six seconds of online clips in the background. Downloads up to 2 MiB per clip. Unverified clips stay hidden.");
        if let Some(page) = request {
            self.sound.worker = None;
            let term = self.searched.clone();
            // Page through the provider that answered, even if Commons recovers.
            let source = self.provider.unwrap_or(self.source);
            self.message = "Searching…".into();
            self.run(move || {
                let (provider, list, more) = source.search(&term, page)?;
                Ok(ResultData::List(provider, list, more, page))
            });
        }
        if self.job.is_none() || self.sound.worker.is_some() {
            self.sound.update(&self.results);
        }
        if let Some(provider) = self.provider {
            let count = self.results.len();
            let shown = (0..count).filter(|&idx| self.sound.show(idx)).count();
            ui.colored_label(AQUA, format!("{}  ·  {shown}", provider.name()));
            if self.sound.enabled && count > 0 {
                if self.sound.matches.len() < count {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        label(
                            ui,
                            format!("Checking audio  {} / {count}", self.sound.matches.len()),
                        );
                    });
                } else if shown == 0 {
                    label(ui, "No confirmed sound on this page.");
                }
                if self.sound.skipped > 0 {
                    label(ui, format!("{} could not be verified", self.sound.skipped));
                }
            }
        }
        label(ui, &self.message);
        let mut pick = None;
        ScrollArea::vertical()
            .id_salt((
                "videos",
                self.provider,
                &self.searched,
                self.page,
                self.sound.enabled,
            ))
            .show(ui, |ui| {
                for (idx, clip) in self.results.iter().enumerate() {
                    if !self.sound.show(idx) {
                        continue;
                    }
                    ui.separator();
                    let active = self
                        .candidate
                        .as_ref()
                        .is_some_and(|v| v.0.page == clip.page);
                    let title = RichText::new(format!("▶  {}", clip.title)).color(if active {
                        LIME
                    } else {
                        Color32::WHITE
                    });
                    if ui
                        .add_enabled(
                            self.job.is_none(),
                            Button::new(title).frame(false).truncate(),
                        )
                        .on_hover_text(&clip.title)
                        .clicked()
                    {
                        pick = Some(clip.clone());
                    }
                    ui.horizontal(|ui| {
                        if clip.seconds > 0. {
                            label(ui, format!("{:.1}s", clip.seconds));
                        }
                        ui.hyperlink_to(&clip.license, &clip.license_url);
                        ui.hyperlink_to("Source ↗", &clip.page);
                    });
                    ui.add(
                        Label::new(RichText::new(&clip.creator).small().color(MUTED)).truncate(),
                    )
                    .on_hover_text(&clip.creator);
                }
            });
        if let Some(clip) = pick {
            self.message = "Decoding video and sound…".into();
            self.run(move || Ok(ResultData::Loaded(Box::new(video::load_clip(&clip)?))));
        }
    }

    pub(super) fn monitor(&mut self, ui: &mut Ui, player: &audio::Player, song: &Song, id: usize) {
        self.screen(ui, player, song, id, ui.available_width() * 9. / 16., false);
    }

    fn screen(
        &mut self,
        ui: &mut Ui,
        player: &audio::Player,
        song: &Song,
        id: usize,
        height: f32,
        browser: bool,
    ) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let p = ui.painter_at(r);
        p.rect_filled(r, 5., Color32::BLACK);
        let source = if browser && let Some(media) = &self.candidate {
            let frame = if self.audition {
                player.preview_position().unwrap_or(0)
            } else {
                0
            };
            Some((
                &media.0,
                Moment::new(frame, 0, media.0.pixels.len() / FRAME, false),
                1.,
            ))
        } else {
            let frame = monitor_position(player, id)
                .unwrap_or(song.instruments[id].video_start as usize * Moment::STEP);
            song.instruments
                .get(id)
                .filter(|i| i.kind == Kind::Video)
                .and_then(|i| {
                    i.video
                        .as_ref()
                        .map(|v| (v, Moment::instrument(i, frame), i.video_blend))
                })
        };
        let Some((video, frame, blend)) = source else {
            p.text(
                r.center(),
                Align2::CENTER_CENTER,
                "Select a clip or trigger a video note",
                FontId::monospace(14.),
                MUTED,
            );
            return;
        };
        let count = video.pixels.len() / FRAME;
        if count == 0 {
            return;
        }
        if self.audition || player.video_frame().is_some() {
            ui.ctx().request_repaint();
        }
        self.picture.paint(&p, r, video, frame, blend, None);
        p.rect_filled(
            Rect::from_min_size(
                r.left_bottom() - vec2(0., 2.),
                vec2(r.width() * (frame.frame + 1) as f32 / count as f32, 2.),
            ),
            0.,
            AQUA,
        );
    }
}

impl Picture {
    pub(super) fn paint(
        &mut self,
        p: &Painter,
        r: Rect,
        video: &Video,
        frame: Moment,
        blend: f32,
        camera: Option<space::Camera>,
    ) {
        if blend <= 0. || frame.frame >= video.pixels.len() / FRAME {
            return;
        }
        if self
            .current
            .as_ref()
            .is_none_or(|(path, f)| path != &video.path || *f != frame)
        {
            let image = frame.image(video);
            if let Some(texture) = &mut self.texture {
                texture.set(image, TextureOptions::LINEAR);
            } else {
                self.texture = Some(p.ctx().load_texture("video", image, TextureOptions::LINEAR));
            }
            self.current = Some((video.path.clone(), frame));
        }
        let size = vec2(WIDTH as f32, HEIGHT as f32);
        let fitted = Rect::from_center_size(
            r.center(),
            size * (r.width() / size.x).min(r.height() / size.y),
        );
        let texture = self.texture.as_ref().unwrap().id();
        if let Some(camera) = camera
            && camera.depth > 0.
        {
            p.add(Shape::mesh(camera.screen(fitted, texture, blend)));
            return;
        }
        p.image(
            texture,
            fitted,
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::from_white_alpha((blend * 255.) as u8),
        );
    }
}

pub(super) fn inherit_media(i: &mut Instrument, old: Instrument) {
    i.video = old.video;
    i.video_start = old.video_start;
    i.video_end = old.video_end;
    i.video_loop = old.video_loop;
    i.video_reverse = old.video_reverse;
    i.video_beats = old.video_beats;
    i.video_pitch = old.video_pitch;
    i.video_blend = old.video_blend;
    (i.sample, i.video_audio) = if (i.kind == Kind::Video) != (old.kind == Kind::Video) {
        (old.video_audio, old.sample)
    } else {
        (old.sample, old.video_audio)
    };
}

fn assign(i: &mut Instrument, video: Video, sample: Sample) {
    if i.kind != Kind::Video {
        let previous = std::mem::replace(i, Instrument::preset(Kind::Video));
        i.channel = previous.channel;
        i.device = previous.device;
        i.program = previous.program;
        i.video_audio = previous.sample;
    }
    i.name = video.title.chars().take(24).collect();
    i.sample = Some(sample);
    i.video_start = 0;
    i.video_end = (video.pixels.len() / FRAME) as u16;
    i.video = Some(video);
}

fn credit(ui: &mut Ui, v: &Video) {
    ui.horizontal_wrapped(|ui| {
        if v.page.starts_with("https://") {
            ui.hyperlink_to("Source", &v.page);
        }
        if v.license_url.starts_with("https://") {
            ui.hyperlink_to(&v.license, &v.license_url);
        }
        if ui.button("Copy credit").clicked() {
            ui.ctx().copy_text(format!(
                "{} — {} · {} {} · {} (excerpt)",
                v.title, v.creator, v.license, v.license_url, v.page
            ));
        }
    });
}
pub(super) fn controls(ui: &mut Ui, i: &mut Instrument, frame: Option<usize>) -> bool {
    let Some(v) = i.video.as_ref() else {
        label(ui, "Choose a clip in F9");
        return false;
    };
    ui.add(Label::new(RichText::new(&v.title).color(AQUA)).truncate())
        .on_hover_text(&v.creator);
    let count = (v.pixels.len() / FRAME) as u16;
    if count == 0 {
        return false;
    }
    let mut edit = false;
    ui.horizontal_wrapped(|ui| {
        edit |= ui.checkbox(&mut i.video_loop, "Loop").changed();
        edit |= ui.checkbox(&mut i.video_reverse, "Reverse").changed();
        label(
            ui,
            format!("Frame {:03}", frame.unwrap_or(i.video_start as usize)),
        );
    });
    ui.horizontal_wrapped(|ui| {
        for (n, name) in [(0, "Free"), (2, "2 beats"), (4, "4"), (8, "8"), (16, "16")] {
            edit |= ui.selectable_value(&mut i.video_beats, n, name).changed();
        }
    });
    ui.horizontal_wrapped(|ui| {
        let mut end = if i.video_end == 0 { count } else { i.video_end };
        edit |= ui
            .add(
                DragValue::new(&mut i.video_start)
                    .range(0..=end - 1)
                    .prefix("In "),
            )
            .changed();
        if ui
            .add(
                DragValue::new(&mut end)
                    .range(i.video_start + 1..=count)
                    .prefix("Out "),
            )
            .changed()
        {
            i.video_end = end;
            edit = true;
        }
        edit |= ui
            .add(Slider::new(&mut i.video_blend, 0.0..=1.).text("Blend"))
            .on_hover_text("Picture opacity in the player and behind the F7 graphics")
            .changed();
        edit |= ui
            .add(
                Slider::new(&mut i.video_pitch, -48.0..=48.)
                    .step_by(1.)
                    .text("Pitch"),
            )
            .changed();
    });
    credit(ui, v);
    if ui.small_button("Detach clip").clicked() {
        i.video = None;
        if i.kind == Kind::Video {
            i.sample = None;
        } else {
            i.video_audio = None;
        }
        i.video_start = 0;
        i.video_end = 0;
        edit = true;
    }
    edit
}

// Keep the selected monitor pinned when another track starts a clip.
fn monitor_position(player: &audio::Player, id: usize) -> Option<usize> {
    let matching = |(instrument, pos)| (instrument == id).then_some(pos);
    player
        .audition_video_position()
        .and_then(matching)
        .or_else(|| player.track_video_position(id).and_then(matching))
        .or_else(|| player.video_position().and_then(matching))
        .or_else(|| {
            (0..MAX_TRACKS).find_map(|ch| player.track_video_position(ch).and_then(matching))
        })
}

fn spare_track(song: &Song) -> Option<usize> {
    let mut used = [false; MAX_TRACKS];
    for layer in &song.video_layers {
        used[layer.track] = true;
    }
    for p in &song.patterns {
        for row in &p.rows {
            for (ch, cell) in row.iter().enumerate() {
                if *cell
                    != (Cell {
                        instrument: ch,
                        ..Default::default()
                    })
                {
                    used[ch] = true;
                    if cell.instrument < MAX_TRACKS {
                        used[cell.instrument] = true;
                    }
                }
            }
        }
    }
    (0..song.tracks.len())
        .rev()
        .filter(|&ch| {
            let i = &song.instruments[ch];
            let t = &song.tracks[ch];
            !used[ch]
                && i.sample.is_none()
                && i.video.is_none()
                && i.video_audio.is_none()
                && i.device.is_empty()
                && !t.mute
                && t.effects.is_empty()
        })
        .min_by_key(|&ch| match song.instruments[ch].kind {
            Kind::Video => 0,
            Kind::Analog => 1,
            _ => 2,
        })
}

fn load_video(song: &mut Song, id: usize, video: Video, sample: Sample) {
    let rename = song
        .tracks
        .get(id)
        .is_some_and(|t| t.name == song.instruments[id].name);
    assign(&mut song.instruments[id], video, sample);
    if id >= song.tracks.len() {
        return;
    }
    if rename {
        song.tracks[id].name = song.instruments[id].name.chars().take(16).collect();
    }
    song.add_video_layer(id);
    if let Some(l) = song.video_layers.iter_mut().find(|l| l.track == id) {
        l.source = LayerSource::Instrument;
    }
}

impl App {
    pub(super) fn video_panel(&mut self, ui: &mut Ui) {
        self.deck.poll();
        let target = self.media_track();
        ui.ctx().request_repaint_after(Duration::from_millis(25));
        ScrollArea::horizontal()
            .id_salt("loaded clips")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    label(ui, "VIDEOS");
                    for (id, i) in self
                        .song
                        .instruments
                        .iter()
                        .take(self.song.tracks.len())
                        .enumerate()
                    {
                        if i.kind != Kind::Video || i.video.is_none() {
                            continue;
                        }
                        let active = monitor_position(&self.player, id).is_some();
                        let name = format!(
                            "{}{:02X}  {}",
                            if active { "▶ " } else { "" },
                            id,
                            self.song.tracks[id].name
                        );
                        if ui
                            .selectable_label(target == id && self.deck.candidate.is_none(), name)
                            .clicked()
                        {
                            self.browser_target = Some(id);
                            self.deck.candidate = None;
                            if self.deck.audition {
                                self.player.preview(std::sync::Arc::from([]), 48000);
                            }
                            self.deck.audition = false;
                            self.visuals.selected = Some(id);
                        }
                    }
                    label(ui, "Choose another clip in the browser to add it.");
                });
            });
        ui.horizontal_wrapped(|ui| {
            self.media_track_picker(ui);
            if ui.button("▶ Test C-4").clicked() {
                self.deck.candidate = None;
                self.player.preview_note(self.media_track(), 60);
            }
            if ui.button("■ Stop").clicked() {
                self.player.stop();
            }
        });
        let target = self.media_track();
        let height = (ui.available_height() - 198.).max(125.);
        self.deck
            .screen(ui, &self.player, &self.song, target, height, true);
        ScrollArea::vertical()
            .id_salt("video settings")
            .show(ui, |ui| self.video_settings(ui));
    }

    fn video_settings(&mut self, ui: &mut Ui) {
        let target = self.media_track();
        if let Some(media) = &self.deck.candidate {
            ui.add(Label::new(format!("{}  ·  {}", media.0.title, media.0.creator)).truncate());
            let mut load = None;
            let mut cancel = false;
            let spare = spare_track(&self.song);
            ui.horizontal_wrapped(|ui| {
                if ui.button("▶ Preview").clicked() {
                    self.deck.audition = true;
                    self.player.preview(media.1.pcm.clone(), media.1.rate);
                }
                if let Some(id) = spare {
                    if accent(
                        ui,
                        &format!("+ Add video on {id:02X} · {}", self.song.tracks[id].name),
                    ) {
                        load = Some(id);
                    }
                } else {
                    label(ui, "No unused track available");
                }
                if spare != Some(target)
                    && ui
                        .button(format!(
                            "Replace {:02X} · {}",
                            target, self.song.tracks[target].name
                        ))
                        .clicked()
                {
                    load = Some(target);
                }
                cancel = ui.button("Cancel").clicked();
            });
            label(
                ui,
                "Add uses an empty track. Replace changes the sound and picture of the target.",
            );
            credit(ui, &media.0);
            if cancel || load.is_some() {
                self.player.preview(std::sync::Arc::from([]), 48000);
                self.deck.audition = false;
                let (video, sample) = *self.deck.candidate.take().unwrap();
                if let Some(id) = load {
                    self.remember();
                    load_video(&mut self.song, id, video, sample);
                    self.browser_target = Some(id);
                    self.visuals.selected = Some(id);
                    self.change();
                    self.status = format!("Video {id:02X} ready · Add a C-4 to trigger it");
                }
            }
        } else if self.song.instruments[target].kind == Kind::Video {
            let id = target;
            if id < self.song.tracks.len() && self.song.instruments[id].video.is_some() {
                let p = &self.song.patterns[self.pattern];
                let row = self.cursor.row.min(p.track_length(id) - 1);
                let cell = p.rows[row][id];
                let empty = cell.note.is_none() && cell.extra_notes.iter().all(Option::is_none);
                if ui
                    .add_enabled(
                        empty,
                        Button::new(format!(
                            "Insert C-4 · Pattern {:02X} · Row {row:02X} · Track {id:02X}",
                            self.pattern
                        )),
                    )
                    .on_disabled_hover_text(
                        "This row already has a note. Choose another row in F2.",
                    )
                    .clicked()
                {
                    self.remember();
                    let cell = &mut self.song.patterns[self.pattern].rows[row][id];
                    cell.instrument = id;
                    cell.primary_only = false;
                    cell.note = Some(60);
                    self.change();
                }
            }
            let frame = monitor_position(&self.player, id).map(|pos| pos / Moment::STEP);
            if controls(ui, &mut self.song.instruments[id], frame) {
                self.change();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sound_only_hides_unchecked_results_and_resets_on_page_change() {
        let mut filter = SoundFilter {
            enabled: true,
            matches: vec![true, false],
            ..Default::default()
        };
        assert!(filter.show(0));
        assert!(!filter.show(1));
        assert!(!filter.show(2));
        let (tx, rx) = mpsc::channel();
        filter.worker = Some(rx);
        filter.reset();
        assert!(tx.send(Ok(true)).is_err());
        assert!(!filter.show(0));
        filter.enabled = false;
        assert!(filter.show(0));
    }

    #[test]
    fn adding_two_videos_keeps_separate_instruments_and_layers() {
        let mut song = Song::blank();
        let last = song.tracks.len() - 1;
        song.patterns[0].rows[1][0].note = Some(60);
        song.patterns[0].rows[1][0].instrument = last;
        song.add_video_layer(last - 1);
        let mut ids = Vec::new();
        for n in [12, 34] {
            let id = spare_track(&song).unwrap();
            assert!(id < last - 1 && id != 0);
            ids.push(id);
            load_video(
                &mut song,
                id,
                Video {
                    pixels: vec![n; FRAME].into(),
                    title: format!("video {n}"),
                    ..Default::default()
                },
                Sample {
                    rate: 48000,
                    pcm: vec![0.; 2400].into(),
                    ..Default::default()
                },
            );
        }
        assert_ne!(ids[0], ids[1]);
        assert_eq!(
            song.instruments[ids[0]].video.as_ref().unwrap().pixels[0],
            12
        );
        assert_eq!(
            song.instruments[ids[1]].video.as_ref().unwrap().pixels[0],
            34
        );
        assert_eq!(song.video_layers.len(), 3);
        assert_eq!(song.video_layers[1].track, ids[0]);
        assert_eq!(song.video_layers[2].track, ids[1]);
        song.validate().unwrap();
        for i in 0..song.tracks.len() {
            song.patterns[0].rows[0][i].note = Some(48);
        }
        assert_eq!(spare_track(&song), None);
    }

    #[test]
    fn interpolation_respects_reverse_and_trim() {
        let mut pixels = vec![0; FRAME * 2];
        pixels[FRAME..].fill(200);
        let v = Video {
            pixels: pixels.into(),
            ..Default::default()
        };
        for reverse in [false, true] {
            let frame = usize::from(reverse);
            let m = Moment::new(frame * Moment::STEP + Moment::STEP / 2, 0, 2, reverse);
            assert_eq!(m.image(&v).pixels[0], Color32::from_gray(100));
            assert_eq!(
                Moment::new(frame * Moment::STEP + 1000, frame, frame + 1, reverse).mix,
                0
            );
        }
    }

    #[test]
    fn attaching_video_preserves_sampler_when_switching_engines() {
        let mut i = Instrument::preset(Kind::Sampler);
        i.sample = Some(Sample {
            title: "kick".into(),
            ..Default::default()
        });
        let video = Video {
            pixels: vec![0; FRAME].into(),
            ..Default::default()
        };
        let audio = Sample {
            title: "soundtrack".into(),
            ..Default::default()
        };
        assign(&mut i, video, audio);
        assert_eq!(i.kind, Kind::Video);
        let player = i;
        assert_eq!(player.sample.as_ref().unwrap().title, "soundtrack");
        let mut sampler = Instrument::preset(Kind::Sampler);
        inherit_media(&mut sampler, player);
        assert_eq!(sampler.sample.as_ref().unwrap().title, "kick");
        assert_eq!(sampler.video_end, 1);
    }
}
