use super::*;
use library::video::{self, Clip, FPS, FRAME, HEIGHT, WIDTH};
use std::f32::consts::TAU;

enum ResultData {
    List(Vec<Clip>, bool, u32),
    Loop(Clip, Vec<u8>),
}

struct Loop {
    clip: Clip,
    pixels: Vec<u8>,
    start: usize,
    end: usize,
    current: Option<usize>,
    texture: Option<TextureHandle>,
}

pub struct Stage {
    query: String,
    searched: String,
    page: u32,
    more: bool,
    results: Vec<Clip>,
    job: Option<mpsc::Receiver<anyhow::Result<ResultData>>>,
    message: String,
    video: Option<Loop>,
    browse: bool,
    scene: usize,
    beats: usize,
    energy: f32,
    opacity: f32,
}

impl Default for Stage {
    fn default() -> Self {
        Self {
            query: "waves".into(),
            searched: String::new(),
            page: 0,
            more: false,
            results: vec![],
            job: None,
            message: "Search CC0, CC BY and CC BY-SA videos.".into(),
            video: None,
            browse: true,
            scene: 0,
            beats: 4,
            energy: 0.,
            opacity: 0.68,
        }
    }
}

impl Stage {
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
            Ok(ResultData::List(list, more, page)) => {
                self.page = page;
                self.more = more;
                self.results = list;
                self.message = if self.results.is_empty() {
                    "No matching CC videos on this page.".into()
                } else {
                    "Shortest first   ·   Click to loop up to 6s".into()
                };
            }
            Ok(ResultData::Loop(clip, pixels)) => {
                self.video = Some(Loop {
                    clip,
                    start: 0,
                    end: pixels.len() / FRAME,
                    pixels,
                    current: None,
                    texture: None,
                });
                self.message = "Silent preview   ·   Up to 6s".into();
            }
        }
    }
    fn browser(&mut self, ui: &mut Ui) {
        ui.set_width(287.);
        ui.heading("Commons clips");
        label(ui, "Wikimedia Commons   /   video");
        let mut request = None;
        ui.add_enabled_ui(self.job.is_none(), |ui| {
            ui.horizontal(|ui| {
                let query = ui.add(TextEdit::singleline(&mut self.query).desired_width(183.));
                if accent(ui, "Search")
                    || query.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
                {
                    self.searched = self.query.clone();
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
        if let Some(page) = request {
            let term = self.searched.clone();
            self.message = "Searching…".into();
            self.run(move || {
                let (list, more) = video::search(&term, page)?;
                Ok(ResultData::List(list, more, page))
            });
        }
        label(ui, &self.message);
        let mut pick = None;
        ScrollArea::vertical()
            .id_salt(("videos", self.page))
            .show(ui, |ui| {
                for clip in &self.results {
                    ui.separator();
                    let active = self
                        .video
                        .as_ref()
                        .is_some_and(|v| v.clip.page == clip.page);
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
                        label(ui, format!("{:.1}s", clip.seconds));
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
            self.message = "Loading silent preview…".into();
            self.run(move || Ok(ResultData::Loop(clip.clone(), video::preview(&clip)?)));
        }
    }

    fn paint(&mut self, ui: &Ui, player: &audio::Player, rect: Rect) {
        let (signal, beats) = player.visual_signal();
        let playing = player.position().is_some();
        let t = ui.input(|i| i.time) as f32;
        let level = signal
            .iter()
            .fold(0f32, |a, x| a.max(x.abs()))
            .max(player.meter());
        self.energy = (self.energy * 0.92).max(level.sqrt());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 6., Color32::from_rgb(6, 9, 20));
        if let Some(v) = &mut self.video {
            let span = v.end - v.start;
            let fraction = if playing && self.beats > 0 {
                (beats / self.beats as f32).fract()
            } else {
                (t * FPS as f32 / span as f32).fract()
            };
            let frame = v.start + ((fraction * span as f32) as usize).min(span - 1);
            if v.current != Some(frame) {
                let image = ColorImage::from_rgb(
                    [WIDTH, HEIGHT],
                    &v.pixels[frame * FRAME..(frame + 1) * FRAME],
                );
                if let Some(texture) = &mut v.texture {
                    texture.set(image, TextureOptions::LINEAR);
                } else {
                    v.texture = Some(ui.ctx().load_texture("clip", image, TextureOptions::LINEAR));
                }
                v.current = Some(frame);
            }
            let native = vec2(WIDTH as f32, HEIGHT as f32);
            let size = native * (rect.width() / native.x).min(rect.height() / native.y);
            let tint = if self.scene == 3 {
                Color32::WHITE
            } else {
                Color32::from_white_alpha((self.opacity * 255.) as u8)
            };
            painter.image(
                v.texture.as_ref().unwrap().id(),
                Rect::from_center_size(rect.center(), size),
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                tint,
            );
        }
        let pulse = if playing {
            (1. - beats.fract()).powi(4)
        } else {
            0.
        };
        scene(&painter, rect, self.scene, t, self.energy, pulse, &signal);
    }

    pub fn draw(&mut self, ui: &mut Ui, player: &audio::Player) {
        self.poll();
        ui.ctx().request_repaint_after(Duration::from_millis(16));
        ui.horizontal(|ui| {
            for (i, name) in ["Horizon", "Orbit", "Scope", "Video only"]
                .iter()
                .enumerate()
            {
                ui.add_enabled_ui(i < 3 || self.video.is_some(), |ui| {
                    ui.selectable_value(&mut self.scene, i, *name);
                });
            }
            ui.separator();
            ui.toggle_value(&mut self.browse, "Browse clips");
            if self.video.is_some() && ui.button("Clear clip").clicked() {
                self.video = None;
                self.scene = self.scene.min(2);
            }
        });
        let h = ui.available_height();
        let w = (ui.available_width() - if self.browse { 330. } else { 0. }).max(260.);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(vec2(w, h), Layout::top_down(Align::Min), |ui| {
                let height = (h - if self.video.is_some() { 110. } else { 0. }).max(120.);
                let (rect, _) = ui.allocate_exact_size(vec2(w, height), Sense::hover());
                self.paint(ui, player, rect);
                if let Some(v) = &mut self.video {
                    let frame = v.current.unwrap_or(v.start);
                    ui.horizontal_wrapped(|ui| {
                        label(ui, "Loop");
                        for (n, title) in
                            [(0, "Free"), (2, "2 beats"), (4, "4"), (8, "8"), (16, "16")]
                        {
                            ui.selectable_value(&mut self.beats, n, title);
                        }
                        if self.scene != 3 {
                            ui.add(Slider::new(&mut self.opacity, 0.0..=1.).text("Blend"));
                        }
                    });
                    ui.horizontal(|ui| {
                        label(ui, format!("Frame {:03}", frame + 1));
                        ui.add(
                            DragValue::new(&mut v.start)
                                .range(0..=v.end - 1)
                                .prefix("In "),
                        );
                        ui.add(
                            DragValue::new(&mut v.end)
                                .range(v.start + 1..=v.pixels.len() / FRAME)
                                .prefix("Out "),
                        );
                        if ui.button("Copy credit").clicked() {
                            ui.ctx().copy_text(format!(
                                "{} — {} · {} {} · {} (silent excerpt)",
                                v.clip.title,
                                v.clip.creator,
                                v.clip.license,
                                v.clip.license_url,
                                v.clip.page
                            ));
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.hyperlink_to(&v.clip.license, &v.clip.license_url);
                        ui.hyperlink_to("Source", &v.clip.page);
                        ui.add(
                            Label::new(format!("{} · {}", v.clip.title, v.clip.creator)).truncate(),
                        );
                    });
                }
            });
            if self.browse {
                ui.vertical(|ui| {
                    panel().show(ui, |ui| self.browser(ui));
                });
            }
        });
    }
}

impl App {
    // Reserve a separate rectangle so controls scroll above or beside the preview.
    pub(super) fn with_preview(
        &mut self,
        ui: &mut Ui,
        beside: bool,
        content: impl FnOnce(&mut App, &mut Ui),
    ) {
        let bounds = ui.available_rect_before_wrap();
        let width = bounds.width().min(252.).min(bounds.height() * 0.55);
        let size = vec2(width, width * 9. / 16.);
        let preview = Rect::from_min_size(bounds.max - size, size);
        let mut body = bounds;
        if beside {
            body.max.x = preview.left() - 12.;
        } else {
            body.max.y = preview.top() - 10.;
        }
        let mut child = ui.new_child(
            UiBuilder::new()
                .max_rect(body)
                .layout(Layout::top_down(Align::Min)),
        );
        child.shrink_clip_rect(body.expand(2.));
        content(self, &mut child);
        self.visuals.poll();
        ui.ctx().request_repaint_after(Duration::from_millis(33));
        self.visuals.paint(ui, &self.player, preview);
        let response = ui
            .allocate_rect(preview, Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("Open Visuals (F7)");
        if response.hovered() {
            ui.painter()
                .rect_stroke(preview, 4., Stroke::new(1.0_f32, AQUA), StrokeKind::Inside);
        }
        if response.clicked() {
            self.view = View::Visuals;
        }
    }
}

fn scene(p: &Painter, r: Rect, mode: usize, t: f32, energy: f32, pulse: f32, wave: &[f32; 256]) {
    let c = r.center();
    let s = r.width().min(r.height());
    let point = |x: f32, y: f32| pos2(r.left() + x * r.width(), r.top() + y * r.height());
    let mini = s < 180.;
    let glow = |path: Vec<Pos2>, color: Color32| {
        for (width, alpha) in [(9.0_f32, 0.06), (4., 0.16), (1.5, 0.95)] {
            p.add(Shape::line(
                path.clone(),
                Stroke::new(
                    if mini { width * 0.45 } else { width },
                    color.gamma_multiply(alpha),
                ),
            ));
        }
    };
    match mode {
        0 => {
            for i in 1..if mini { 50 } else { 160 } {
                let f = i as f32;
                let x = (f * 0.618034 + t * 0.003).fract();
                let y = (f * 17.3331).sin().abs() * 0.55;
                p.circle_filled(
                    point(x, y),
                    0.7 + energy * (f + t).sin().abs(),
                    AQUA.gamma_multiply(0.5),
                );
            }
            let sun = point(0.5, 0.41);
            let radius = s * (0.14 + 0.018 * pulse + energy * 0.025);
            for k in (1..=9).rev() {
                p.circle_filled(
                    sun,
                    radius * (1. + k as f32 * 0.07),
                    PEACH.gamma_multiply(0.035),
                );
            }
            for i in -28..=28 {
                let y = i as f32 / 29.;
                let half = radius * (1. - y * y).sqrt();
                let color = Color32::from_rgb(255, (159. - y * 65.) as u8, 117);
                p.line_segment(
                    [sun + vec2(-half, y * radius), sun + vec2(half, y * radius)],
                    Stroke::new(radius / 32., color),
                );
            }
            let lines = if mini { 14 } else { 28 };
            for k in 0..lines {
                let z = (k as f32 / lines as f32 + t * 1.6 / 28.).fract();
                let path = (0..=160)
                    .step_by(if mini { 2 } else { 1 })
                    .map(|i| {
                        let x = i as f32 / 160.;
                        let hill = (x * 12. + t * 0.5 + z * 4.).sin() * 0.07
                            + (x * 19. - z * 6. + t * 0.3).cos() * 0.04;
                        let y = 0.52 + z * z * 0.57 + hill * ((x - 0.5).abs() * 2. + 0.25)
                            - wave[i + 42] * 0.095;
                        point(x, y)
                    })
                    .collect();
                p.add(Shape::line(
                    path,
                    Stroke::new(
                        if mini {
                            0.65_f32 + z * 0.5
                        } else {
                            1.0_f32 + z
                        },
                        Color32::from_rgb((70. + z * 120.) as u8, 224, (220. - z * 100.) as u8)
                            .gamma_multiply(0.4 + z * 0.55),
                    ),
                ));
            }
        }
        1 => {
            for j in 0..9 {
                let k = j as f32;
                let path = (0..=256)
                    .step_by(if mini { 2 } else { 1 })
                    .map(|i| {
                        let a = TAU * i as f32 / 256.;
                        let radius = s
                            * (0.15
                                + k * 0.022
                                + 0.04 * pulse
                                + 0.045 * (a * 5. + t + k * 0.53).sin()
                                + 0.08 * wave[i % 256]);
                        c + Vec2::angled(a + t * 0.2) * radius
                    })
                    .collect();
                glow(
                    path,
                    Color32::from_rgb((80. + k * 18.) as u8, 225, (230. - k * 18.) as u8),
                );
            }
        }
        2 => {
            for i in 1..10 {
                p.line_segment(
                    [point(0., i as f32 / 10.), point(1., i as f32 / 10.)],
                    Stroke::new(1.0_f32, Color32::from_white_alpha(22)),
                );
            }
            for (scale, color) in [(0.8, AQUA), (-0.4, LIME)] {
                glow(
                    wave.iter()
                        .enumerate()
                        .map(|(i, x)| point(i as f32 / 255., 0.5 - x * scale))
                        .collect(),
                    color,
                );
            }
        }
        _ => {}
    }
}
