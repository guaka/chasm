use super::*;
#[cfg(test)]
use library::video::FRAME;
use library::video::{self, Clip, FPS, Source};

mod crop;
mod still;
mod thumbnails;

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
    thumbnails: thumbnails::Page,
    sound: SoundFilter,
    job: Option<mpsc::Receiver<anyhow::Result<ResultData>>>,
    message: String,
    candidate: Option<Box<(Video, Sample)>>,
    destination: Option<usize>,
    spare: Option<(u64, Option<usize>)>,
    audition: bool,
    picture: Picture,
    crop_editor: Option<crop::Editor>,
    image_job: Option<still::Import>,
}

// Independent textures keep browser auditions from overwriting the playing
// instrument's image when F9 and the miniature stage share a frame.
#[derive(Default)]
pub(super) struct Picture {
    pub(super) crop: Option<[f32; 4]>,
    grade: ColorGrade,
    mirror: f32,
    datamosh: f32,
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
    origin: usize,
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
        Self {
            frame,
            next,
            mix,
            origin: if reverse {
                end.saturating_sub(1)
            } else {
                start
            },
        }
    }

    pub fn instrument(i: &Instrument, pos: usize) -> Self {
        let count = i.video.as_ref().map_or(0, Video::frames);
        let end = if i.video_end == 0 {
            count
        } else {
            count.min(i.video_end as usize)
        };
        Self::new(pos, i.video_start as usize, end, i.video_reverse)
    }

    // Stable block groups hold for several source frames. Index the source
    // directly so seeking, reverse playback and offline renders agree.
    fn displace(self, video: &Video, image: &mut ColorImage, amount: f32) {
        let [w, h] = image.size;
        let block = w / 32;
        let origin = self.origin.min(video.frames().saturating_sub(1));
        let elapsed = self.frame.abs_diff(origin);
        let epoch = elapsed / 5;
        for y in (0..h).step_by(block) {
            for x in (0..w).step_by(block * 2) {
                let key = (epoch * 4099 + y / block * 37 + x / (block * 2)) as u32;
                let hash = key
                    .wrapping_mul(0x9e3779b9)
                    .rotate_left(13)
                    .wrapping_mul(0x85ebca6b);
                if (hash & 255) as f32 >= amount * 202. {
                    continue;
                }
                let age = (1 + ((hash >> 8) & 15) as usize + elapsed % 5).min(elapsed);
                let old = if origin > self.frame {
                    self.frame + age
                } else {
                    self.frame - age
                };
                let width = (w - x).min(block * 2);
                let shift =
                    |n: u32| (((hash >> n) & 255) as f32 / 127.5 - 1.) * amount * block as f32;
                let sx = x
                    .saturating_add_signed((shift(16) * 4.) as isize)
                    .min(w - width);
                let rows = block.min(h - y);
                let sy = y.saturating_add_signed(shift(24) as isize).min(h - rows);
                for row in 0..rows {
                    let src = (old * w * h + (sy + row) * w + sx) * 3;
                    let dst = (y + row) * w + x;
                    for (pixel, rgb) in image.pixels[dst..dst + width]
                        .iter_mut()
                        .zip(video.pixels[src..src + width * 3].as_chunks::<3>().0)
                    {
                        *pixel = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                    }
                }
            }
        }
    }

    fn image(self, video: &Video) -> ColorImage {
        let bytes = video.resolution.frame_bytes();
        let pixels = |index: usize| &video.pixels[index * bytes..(index + 1) * bytes];
        let a = pixels(self.frame);
        if self.mix == 0 || self.next >= video.frames() {
            return ColorImage::from_rgb(video.resolution.size(), a);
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
            size: video.resolution.size(),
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
            thumbnails: Default::default(),
            sound: Default::default(),
            job: None,
            message: String::new(),
            candidate: None,
            destination: None,
            spare: None,
            audition: false,
            picture: Picture::default(),
            crop_editor: None,
            image_job: None,
        }
    }
}
impl Deck {
    fn reset_search(&mut self) {
        self.results.clear();
        self.thumbnails = Default::default();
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
    fn poll(&mut self, player: &mut audio::Player) {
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
                self.thumbnails = Default::default();
                self.results = list;
                self.message = if self.results.is_empty() {
                    "No matching CC videos on this page.".into()
                } else {
                    String::new()
                };
            }
            Ok(ResultData::Loaded(media)) => {
                self.message.clear();
                if self.candidate.is_none() {
                    self.destination = None;
                }
                if self.audition {
                    player.preview(std::sync::Arc::from([]), 48000);
                }
                self.candidate = Some(media);
                self.audition = false;
            }
        }
    }
    pub(super) fn browser(&mut self, ui: &mut Ui, import: &mut VideoResolution) {
        ui.horizontal(|ui| {
            ui.heading("Clips");
            ui.menu_button(format!("{}p ▾", import.size()[1]), |ui| {
                ui.set_min_width(290.);
                settings::import_options(ui, import);
            })
            .response
            .on_hover_text("Import quality and clip length");
            if ui
                .add_enabled(self.job.is_none(), Button::new("Open file…"))
                .clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("Video", &["mp4", "mov", "webm", "mkv", "ogv"])
                    .pick_file()
            {
                self.message = "Decoding…".into();
                let resolution = *import;
                self.run(move || {
                    Ok(ResultData::Loaded(Box::new(video::load_local_at(
                        &path, resolution,
                    )?)))
                });
            }
        });
        let mut request = None;
        ui.add_enabled_ui(self.job.is_none(), |ui| {
            ui.horizontal(|ui| {
                let query = ui.add(
                    TextEdit::singleline(&mut self.query)
                        .hint_text("Search CC videos")
                        .desired_width((ui.available_width() - 84.).max(60.)),
                );
                if accent(ui, "Search")
                    || query.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
                {
                    request = Some(0);
                }
            });
            ui.horizontal_wrapped(|ui| {
                let previous = self.source;
                ComboBox::from_id_salt("video source")
                    .width(112.)
                    .selected_text(short_source(self.source))
                    .show_ui(ui, |ui| {
                        for source in [Source::Auto, Source::Commons, Source::Archive] {
                            ui.selectable_value(&mut self.source, source, source.name());
                        }
                    })
                    .response
                    .on_hover_text("Auto searches Commons first, then Internet Archive.");
                if self.source != previous && !self.query.trim().is_empty() {
                    request = Some(0);
                }
                ui.checkbox(&mut self.sound.enabled, "Sound only")
                    .on_hover_text("Checks the first six seconds in the background. Downloads up to 2 MiB per clip. Unverified clips stay hidden.");
            });
            if request == Some(0) {
                self.searched = self.query.clone();
                self.reset_search();
            }
            if let Some(provider) = self.provider {
                ui.horizontal_wrapped(|ui| {
                    let shown = (0..self.results.len()).filter(|&idx| self.sound.show(idx)).count();
                    ui.colored_label(AQUA, format!("{} · {shown}", short_source(provider)))
                        .on_hover_text(provider.name());
                    if ui.add_enabled(self.page > 0, Button::new("‹")).on_hover_text("Previous page").clicked() {
                        request = Some(self.page - 1);
                    }
                    label(ui, format!("{}", self.page + 1));
                    if ui.add_enabled(self.more, Button::new("›")).on_hover_text("Next page").clicked() {
                        request = Some(self.page + 1);
                    }
                });
            }
        });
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
        if self.provider.is_some() {
            let count = self.results.len();
            if self.sound.enabled && count > 0 {
                if self.sound.matches.len() < count {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        label(
                            ui,
                            format!("Checking audio  {} / {count}", self.sound.matches.len()),
                        );
                    });
                } else if !self.sound.matches.contains(&true) {
                    label(ui, "No confirmed sound on this page.");
                }
                if self.sound.skipped > 0 {
                    label(ui, format!("{} could not be verified", self.sound.skipped));
                }
            }
        }
        if self.job.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                label(ui, &self.message);
            });
        } else if !self.message.is_empty() {
            label(ui, &self.message);
        } else if self.provider.is_none() {
            label(
                ui,
                "Search Commons and Internet Archive for Creative Commons clips.",
            );
        }
        self.thumbnails.update(ui.ctx(), &self.results);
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
                    let title = RichText::new(&clip.title).color(if active {
                        LIME
                    } else {
                        Color32::WHITE
                    });
                    ui.horizontal(|ui| {
                        let preview = self.thumbnails.show(ui, idx).on_hover_text(&clip.title);
                        let play = ui
                            .vertical(|ui| {
                                let play = ui
                                    .add_enabled(
                                        self.job.is_none(),
                                        Button::new(title).frame(false).truncate(),
                                    )
                                    .on_hover_text(&clip.title);
                                ui.add(
                                    Label::new(RichText::new(&clip.creator).small().color(MUTED))
                                        .truncate(),
                                )
                                .on_hover_text(&clip.creator);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 5.;
                                    if clip.seconds > 0. {
                                        label(ui, format!("{:.1}s", clip.seconds));
                                    }
                                    ui.hyperlink_to(
                                        RichText::new(&clip.license).small(),
                                        &clip.license_url,
                                    );
                                    ui.hyperlink_to("↗", &clip.page)
                                        .on_hover_text("Open source page");
                                });
                                play
                            })
                            .inner;
                        if self.job.is_none() && (preview.clicked() || play.clicked()) {
                            pick = Some(clip.clone());
                        }
                    });
                }
            });
        if let Some(clip) = pick {
            self.message = "Decoding video and sound…".into();
            let resolution = *import;
            self.run(move || {
                Ok(ResultData::Loaded(Box::new(video::load_clip_at(
                    &clip, resolution,
                )?)))
            });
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
            Some((&media.0, Moment::new(frame, 0, media.0.frames(), false), 1.))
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
                "Open a file or choose a clip from the browser",
                FontId::monospace(14.),
                MUTED,
            );
            return;
        };
        let count = video.frames();
        if count == 0 {
            return;
        }
        if self.audition || player.video_frame().is_some() {
            ui.ctx().request_repaint();
        }
        let editing = browser && self.crop_editor.is_some();
        self.picture.crop = if editing || (browser && self.candidate.is_some()) {
            None
        } else {
            song.instruments[id].video_crop
        };
        self.picture.paint(&p, r, video, frame, blend, None);
        if editing && let Some(editor) = &mut self.crop_editor {
            let [w, h] = video.resolution.size();
            editor.overlay(ui, crop::fit(r, vec2(w as f32, h as f32)));
        }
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

// Fold in texture space so the screen silhouette and feather stay intact.
fn mirror_uv(uv: Pos2, amount: f32, t: f32) -> Pos2 {
    let seam = 1. - amount.min(0.5);
    let x = (uv.x - seam).abs();
    let ripple = (uv.y * 11. + t * 2. + x * 5.).sin() * amount;
    let fold = |v: f32| 1. - (v.rem_euclid(2.) - 1.).abs();
    pos2(
        fold(seam - x * (1. + 2. * amount) + ripple * 0.12),
        fold(uv.y + x * ripple * 0.28),
    )
}

impl Picture {
    pub(super) fn set_effects(&mut self, params: VisualParams) {
        self.mirror = params.clip_mirror;
        if self.grade != params.grade || self.datamosh != params.clip_datamosh {
            self.grade = params.grade;
            self.datamosh = params.clip_datamosh;
            self.current = None;
        }
    }

    pub(super) fn paint(
        &mut self,
        p: &Painter,
        r: Rect,
        video: &Video,
        frame: Moment,
        blend: f32,
        screen: Option<space::VideoScreen>,
    ) {
        if blend <= 0. || frame.frame >= video.frames() {
            return;
        }
        if self
            .current
            .as_ref()
            .is_none_or(|(path, f)| path != &video.path || *f != frame)
        {
            let mut image = frame.image(video);
            if self.datamosh > 0. {
                frame.displace(video, &mut image, self.datamosh);
            }
            if visual_fx::active(self.grade) {
                visual_fx::grade_frame(&mut image.pixels, self.grade);
            }
            if let Some(texture) = &mut self.texture {
                texture.set(image, TextureOptions::LINEAR);
            } else {
                self.texture = Some(p.ctx().load_texture("video", image, TextureOptions::LINEAR));
            }
            self.current = Some((video.path.clone(), frame));
        }
        let t = (frame.frame as f32 + f32::from(frame.mix) / 256.) / FPS as f32;
        self.draw_texture(p, r, video.resolution.size(), blend, screen, t);
    }

    pub(super) fn paint_still(
        &mut self,
        p: &Painter,
        r: Rect,
        still: &Still,
        blend: f32,
        screen: space::VideoScreen,
    ) {
        self.crop = None;
        if self
            .current
            .as_ref()
            .is_none_or(|(path, _)| path != &still.path)
            || self
                .texture
                .as_ref()
                .is_none_or(|texture| texture.size() != still.size)
        {
            let mut image = ColorImage::from_rgba_unmultiplied(still.size, &still.rgba);
            if visual_fx::active(self.grade) {
                visual_fx::grade_frame(&mut image.pixels, self.grade);
            }
            self.texture = Some(
                p.ctx()
                    .load_texture("picture", image, TextureOptions::LINEAR),
            );
            self.current = Some((still.path.clone(), Moment::new(0, 0, 1, false)));
        }
        let time = screen.camera.time;
        self.draw_texture(p, r, still.size, blend, Some(screen), time);
    }

    fn draw_texture(
        &self,
        p: &Painter,
        r: Rect,
        [w, h]: [usize; 2],
        blend: f32,
        screen: Option<space::VideoScreen>,
        t: f32,
    ) {
        let source = crop::uv(self.crop);
        let fitted = crop::fit(r, vec2(w as f32, h as f32) * source.size());
        let texture = self.texture.as_ref().unwrap().id();
        if let Some(screen) = screen
            && (screen.camera.depth > 0. || screen.soft_edges > 0. || self.mirror > 0.)
        {
            let mut mesh = screen.mesh(fitted, texture, blend);
            if self.mirror > 0. {
                for vertex in &mut mesh.vertices {
                    vertex.uv = mirror_uv(vertex.uv, self.mirror, t);
                }
            }
            if self.crop.is_some() {
                for vertex in &mut mesh.vertices {
                    vertex.uv = source.min + vertex.uv.to_vec2() * source.size();
                }
            }
            p.add(Shape::mesh(mesh));
            return;
        }
        p.image(
            texture,
            fitted,
            source,
            Color32::from_white_alpha((blend * 255.) as u8),
        );
    }
}

pub(super) fn inherit_media(i: &mut Instrument, old: Instrument) {
    i.video = old.video;
    i.video_crop = old.video_crop;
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
    i.camera = None;
    if i.kind != Kind::Video {
        let previous = std::mem::replace(i, Instrument::preset(Kind::Video));
        i.channel = previous.channel;
        i.device = previous.device;
        i.program = previous.program;
        i.video_audio = previous.sample;
    }
    i.name = video.title.chars().take(24).collect();
    i.sample = Some(sample);
    i.video_crop = None;
    i.video_start = 0;
    i.video_end = video.frames() as u16;
    i.video = Some(video);
}

fn fits_project(song: &Song, target: usize, candidate: &Video) -> bool {
    let mut names = std::collections::HashSet::new();
    let bytes = song
        .instruments
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != target)
        .filter_map(|(_, inst)| inst.video.as_ref())
        .chain(std::iter::once(candidate))
        .filter(|v| names.insert(std::path::Path::new(&v.path).file_name()))
        .map(|v| v.pixels.len())
        .sum::<usize>();
    bytes <= video::PROJECT_BYTES
}

fn credit(ui: &mut Ui, v: &Video) {
    ui.horizontal_wrapped(|ui| {
        let [w, h] = v.resolution.size();
        label(
            ui,
            format!("{w} × {h} · {:.1} MiB", v.pixels.len() as f32 / 1048576.),
        );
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
    let count = v.frames() as u16;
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

fn short_source(source: Source) -> &'static str {
    match source {
        Source::Auto => "Auto",
        Source::Commons => "Commons",
        Source::Archive => "Archive",
    }
}

fn empty_video(i: &Instrument) -> bool {
    i.kind == Kind::Video && i.video.is_none() && i.camera.is_none() && i.sample.is_none()
}

fn default_destination(song: &Song, target: usize, spare: Option<usize>) -> usize {
    if empty_video(&song.instruments[target]) {
        return target;
    }
    (0..song.tracks.len())
        .find(|&id| empty_video(&song.instruments[id]))
        .or(spare)
        .unwrap_or(target)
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
                && i.camera.is_none()
                && i.video.is_none()
                && t.picture.is_none()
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
        self.deck.poll(&mut self.player);
        if self.deck.candidate.is_some() {
            self.deck.crop_editor = None;
            self.clip_preview(ui);
            return;
        }
        let target = self.media_track();
        ui.ctx().request_repaint_after(Duration::from_millis(25));
        ScrollArea::horizontal()
            .id_salt("loaded clips")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let limit = self.song.track_limit();
                    if ui
                        .add_enabled(limit.is_none(), Button::new("+ Camera"))
                        .on_hover_text(
                            "Add a live video track. Capture stays off until you start it.",
                        )
                        .on_disabled_hover_text(limit.unwrap_or_default())
                        .clicked()
                    {
                        self.add_track();
                        let id = self.cursor.ch;
                        camera::assign(&mut self.song, id);
                        self.visuals.selected = Some(id);
                        self.browser_target = Some(id);
                        self.deck.candidate = None;
                        if self.deck.audition {
                            self.player.preview(std::sync::Arc::from([]), 48000);
                        }
                        self.deck.audition = false;
                        self.change();
                        self.status = format!("Camera {id:02X} · Mix in F7");
                    }

                    for (id, i) in self
                        .song
                        .instruments
                        .iter()
                        .take(self.song.tracks.len())
                        .enumerate()
                    {
                        if i.kind != Kind::Video {
                            continue;
                        }
                        let active = monitor_position(&self.player, id).is_some();
                        let name = format!(
                            "{}{:02X}  {}",
                            if active { "▶ " } else { "" },
                            id,
                            if empty_video(i) {
                                "Empty video"
                            } else {
                                &self.song.tracks[id].name
                            }
                        );
                        if ui.selectable_label(target == id, name).clicked() {
                            self.browser_target = Some(id);
                            self.deck.candidate = None;
                            if self.deck.audition {
                                self.player.preview(std::sync::Arc::from([]), 48000);
                            }
                            self.deck.audition = false;
                            self.visuals.selected = Some(id);
                        }
                    }
                });
            });
        ui.horizontal_wrapped(|ui| {
            self.media_track_picker(ui);
            self.picture_button(ui, self.media_track());
            if self.song.instruments[self.media_track()].video.is_some()
                && ui.button("▶ Test C-4").clicked()
            {
                self.player.preview_note(self.media_track(), 60);
            }
            if ui.button("■ Stop").clicked() {
                self.player.stop();
            }
            let id = self.media_track();
            let inst = &self.song.instruments[id];
            if inst.video.is_none() || inst.kind != Kind::Video {
                self.deck.crop_editor = None;
            } else {
                if self
                    .deck
                    .crop_editor
                    .as_ref()
                    .is_some_and(|e| e.track != id)
                {
                    self.deck.crop_editor = None;
                }
                if let Some(editor) = &mut self.deck.crop_editor {
                    if ui.button("Reset").clicked() {
                        *editor = crop::Editor::new(id, None);
                    }
                    if accent(ui, "Apply crop") {
                        let bounds = editor.bounds();
                        self.deck.crop_editor = None;
                        if bounds != inst.video_crop {
                            self.remember();
                            self.song.instruments[id].video_crop = bounds;
                            self.change();
                        }
                    } else if ui.button("Cancel").clicked() {
                        self.deck.crop_editor = None;
                    }
                    label(ui, "Drag to select · Move inside · Resize at corners");
                } else if ui
                    .button(if inst.video_crop.is_some() {
                        "Edit crop"
                    } else {
                        "Crop"
                    })
                    .clicked()
                {
                    self.deck.crop_editor = Some(crop::Editor::new(id, inst.video_crop));
                }
            }
        });
        let target = self.media_track();
        let height = (ui.available_height() - 198.).max(125.);
        if self.song.instruments[target].camera.is_some() {
            self.camera_panel(ui, target, height);
            ui.label("Use F7 for placement and effects. Camera frames are excluded from MP4 and casting.");
            return;
        }
        self.deck
            .screen(ui, &self.player, &self.song, target, height, true);
        ScrollArea::vertical()
            .id_salt("video settings")
            .show(ui, |ui| self.video_settings(ui));
    }

    fn clip_preview(&mut self, ui: &mut Ui) {
        let target = self.media_track();
        // Avoid scanning every pattern on every preview frame.
        let spare = match self.deck.spare {
            Some((revision, spare)) if revision == self.revision => spare,
            _ => {
                let spare = spare_track(&self.song);
                self.deck.spare = Some((self.revision, spare));
                spare
            }
        };
        let mut id = self
            .deck
            .destination
            .filter(|&ch| ch < self.song.tracks.len())
            .unwrap_or_else(|| default_destination(&self.song, target, spare));
        let media = self.deck.candidate.as_ref().unwrap();
        ui.horizontal(|ui| {
            ui.colored_label(AQUA, "PREVIEW");
            ui.add(Label::new(format!("{}  ·  {}", media.0.title, media.0.creator)).truncate());
        });
        let height = (ui.available_height()
            - if ui.available_width() < 610. {
                144.
            } else {
                94.
            })
        .max(90.);
        self.deck
            .screen(ui, &self.player, &self.song, target, height, true);
        let media = self.deck.candidate.as_ref().unwrap();
        let mut load = None;
        let mut cancel = false;
        ui.horizontal_wrapped(|ui| {
            let playing = self.deck.audition && self.player.preview_position().is_some();
            if ui
                .button(if playing { "■ Stop" } else { "▶ Preview" })
                .clicked()
            {
                self.deck.audition = !playing;
                if playing {
                    self.player.preview(std::sync::Arc::from([]), 48000);
                } else {
                    self.player.preview(media.1.pcm.clone(), media.1.rate);
                }
            }
            ui.separator();
            label(ui, "TRACK");
            let name = |ch: usize| {
                let note = if empty_video(&self.song.instruments[ch]) {
                    " · Empty video"
                } else if Some(ch) == spare {
                    " · Unused"
                } else {
                    ""
                };
                format!("{ch:02X}  {}{note}", self.song.tracks[ch].name)
            };
            ComboBox::from_id_salt("clip destination")
                .width(210.)
                .truncate()
                .selected_text(name(id))
                .show_ui(ui, |ui| {
                    for ch in 0..self.song.tracks.len() {
                        ui.selectable_value(&mut id, ch, name(ch));
                    }
                });
            let add = empty_video(&self.song.instruments[id]) || Some(id) == spare;
            let action = if add {
                "Add clip"
            } else {
                "Replace sound + video"
            };
            let fits = fits_project(&self.song, id, &media.0);
            let button = if add {
                Button::new(RichText::new(action).color(INK).strong()).fill(LIME)
            } else {
                Button::new(action)
            };
            if ui
                .add_enabled(fits && self.deck.job.is_none(), button)
                .clicked()
            {
                load = Some(id);
            }
            cancel = ui.button("Cancel").clicked();
            if !fits {
                label(
                    ui,
                    "Over 512 MiB. Lower import quality or replace a larger clip.",
                );
            }
        });
        self.deck.destination = Some(id);
        ui.horizontal_wrapped(|ui| {
            if media.1.format.contains("silent") {
                label(ui, "Silent");
            }
            credit(ui, &media.0);
        });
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
    }

    fn video_settings(&mut self, ui: &mut Ui) {
        let target = self.media_track();
        if self.song.instruments[target].kind == Kind::Video {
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
    fn clip_mirror_folds_symmetrically_without_sampling_outside_the_texture() {
        for t in [0., 0.3, 5.] {
            for n in 0..=32 {
                let u = n as f32 / 32.;
                let uv = pos2(u, 0.62);
                assert_eq!(mirror_uv(uv, 0., t), uv);
                let folded = mirror_uv(uv, 0.85, t);
                assert_eq!(folded, mirror_uv(pos2(1. - u, uv.y), 0.85, t));
                assert!((0.0..=1.).contains(&folded.x) && (0.0..=1.).contains(&folded.y));
            }
        }
    }

    #[test]
    fn clip_datamosh_stays_in_trim_in_both_directions() {
        let bytes = VideoResolution::Compact.frame_bytes();
        let video = Video {
            pixels: [0, 40, 100, 255]
                .into_iter()
                .flat_map(|v| std::iter::repeat_n(v, bytes))
                .collect::<Vec<_>>()
                .into(),
            ..Default::default()
        };
        for reverse in [false, true] {
            let frame = Moment::new(if reverse { 1 } else { 2 } * Moment::STEP, 1, 3, reverse);
            let mut image = frame.image(&video);
            let clean = image.clone();
            frame.displace(&video, &mut image, 0.);
            assert_eq!(clean.pixels, image.pixels);
            frame.displace(&video, &mut image, 1.);
            assert_ne!(clean.pixels, image.pixels);
            assert!(image.pixels.iter().all(|p| matches!(p.r(), 40 | 100)));
        }
    }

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
    fn browser_header_fits_narrow_sidebar() {
        let ctx = Context::default();
        let mut deck = Deck {
            provider: Some(Source::Archive),
            source: Source::Archive,
            page: 123,
            more: true,
            ..Default::default()
        };
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(260., 540.))),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                ui.set_width(244.);
                let mut quality = VideoResolution::FullHd;
                deck.browser(ui, &mut quality);
                assert!(ui.min_rect().width() <= 245., "{:?}", ui.min_rect());
            });
        });
    }

    #[test]
    fn preview_prefers_selected_empty_video_even_with_notes() {
        let mut song = Song::blank();
        let id = song.tracks.len() - 2;
        song.instruments[id] = Instrument::preset(Kind::Video);
        song.patterns[0].rows[0][id].note = Some(60);
        let spare = spare_track(&song);
        assert_ne!(spare, Some(id));
        assert_eq!(default_destination(&song, id, spare), id);
        song.instruments[id].video = Some(Video::default());
        assert_ne!(default_destination(&song, id, spare), id);
        assert!(!empty_video(&song.instruments[id]));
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
