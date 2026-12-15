use super::*;
use std::f32::consts::TAU;

const GRAPHICS: [LayerSource; 4] = [
    LayerSource::Horizon,
    LayerSource::Orbit,
    LayerSource::Scope,
    LayerSource::Glitch,
];

fn video_track(song: &Song, track: usize) -> bool {
    song.instruments[track].kind == Kind::Video
        || song.patterns.iter().any(|pattern| {
            pattern
                .rows
                .iter()
                .take(pattern.track_length(track))
                .any(|row| {
                    let cell = row[track];
                    song.instruments[cell.instrument].kind == Kind::Video
                        && std::iter::once(cell.note)
                            .chain(cell.extra_notes)
                            .flatten()
                            .any(|n| n < OFF)
                })
        })
}

// Older songs stored a global overlay. Give it a track only for an otherwise
// empty scene, respecting an explicit removal of the final layer.
pub(super) fn initialize(song: &mut Song) {
    if song.video_layers.is_empty()
        && !song.video_layers_cleared
        && song.master_scene != 3
        && let Some(&source) = GRAPHICS.get(song.master_scene)
        && let Some(track) = (0..song.tracks.len()).find(|&ch| !video_track(song, ch))
    {
        song.add_video_layer(track);
        song.video_layers[0].source = source;
    }
    song.master_scene = 3;
    reconcile(song);
}

pub(super) fn reconcile(song: &mut Song) {
    for index in 0..song.video_layers.len() {
        let layer = &song.video_layers[index];
        song.video_layers[index].source = match (video_track(song, layer.track), layer.source) {
            (true, LayerSource::Clip(id)) if song.instruments[id].kind == Kind::Video => {
                layer.source
            }
            (true, _) => LayerSource::Instrument,
            (false, source) if GRAPHICS.contains(&source) => source,
            (false, _) => LayerSource::Orbit,
        };
    }
}

fn set_graphics(song: &mut Song, track: usize, source: Option<LayerSource>) {
    if let Some(source) = source {
        song.add_video_layer(track);
        if let Some(layer) = song.video_layers.iter_mut().find(|l| l.track == track) {
            layer.source = source;
        }
    } else {
        song.video_layers.retain(|l| l.track != track);
        song.video_layers_cleared = song.video_layers.is_empty();
    }
}

pub struct Stage {
    pictures: [video::Picture; MAX_TRACKS],
    glitches: [glitch::Glitch; MAX_TRACKS],
    pub(super) selected: Option<usize>,
    hide_layers: bool,
}

impl Default for Stage {
    fn default() -> Self {
        Self {
            pictures: std::array::from_fn(|_| video::Picture::default()),
            glitches: std::array::from_fn(|_| glitch::Glitch::default()),
            selected: None,
            hide_layers: false,
        }
    }
}

fn layer_rect(canvas: Rect, layer: &VideoLayer) -> Rect {
    Rect::from_center_size(
        canvas.lerp_inside(vec2(layer.center[0], layer.center[1])),
        canvas.size() * layer.scale,
    )
}

fn move_layer(layer: &mut VideoLayer, delta: Vec2, canvas: Rect) {
    layer.center[0] = (layer.center[0] + delta.x / canvas.width()).clamp(0., 1.);
    layer.center[1] = (layer.center[1] + delta.y / canvas.height()).clamp(0., 1.);
}

impl Stage {
    pub(super) fn paint(
        &mut self,
        ui: &Ui,
        player: &dyn audio::SceneSignal,
        song: &Song,
        rect: Rect,
    ) {
        if player.playing() || player.audition_video_position().is_some() {
            ui.ctx().request_repaint();
        }
        let beats = player.visual_beats();
        let pulse = if player.playing() {
            (1. - beats.fract()).powi(4)
        } else {
            0.
        };
        let t = ui.input(|i| i.time) as f32;
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 6., Color32::from_rgb(6, 9, 20));
        for layer in &song.video_layers {
            let track = layer.track;
            if layer.opacity <= 0. || !song.audible(track) {
                continue;
            }
            let camera = space::Camera {
                time: t,
                depth: song.scene_depth,
                phase: track as f32 * 2.4,
            };
            let area = layer_rect(rect, layer);
            match layer.source {
                LayerSource::Instrument | LayerSource::Clip(_) => {
                    let active = player.track_video_position(track).or_else(|| {
                        let source = match layer.source {
                            LayerSource::Clip(id) => id,
                            _ => track,
                        };
                        player
                            .audition_video_position()
                            .filter(|(id, _)| *id == source)
                    });
                    self.paint_clip(&painter, area, song, layer, active, Some(camera));
                }
                source => {
                    let mode = match source {
                        LayerSource::Horizon => 0,
                        LayerSource::Orbit => 1,
                        _ => 2,
                    };
                    let mut p = painter.with_clip_rect(area);
                    p.multiply_opacity(layer.opacity);
                    let wave = player.visual_track(track);
                    let energy = player.track_meter(track).clamp(0., 1.).sqrt();
                    if source == LayerSource::Glitch {
                        self.glitches[track].paint(&p, area, energy, pulse * energy, &wave);
                        continue;
                    }
                    if camera.graphics(&p, area, source, energy, &wave) {
                        continue;
                    }
                    scene(&p, area, mode, t, energy, pulse * energy, &wave);
                }
            }
        }
    }

    fn paint_clip(
        &mut self,
        painter: &Painter,
        rect: Rect,
        song: &Song,
        layer: &VideoLayer,
        active: Option<(usize, usize)>,
        camera: Option<space::Camera>,
    ) {
        if let Some((id, frame)) = active
            && let Some(i) = song.instruments.get(id)
            && let Some(clip) = &i.video
        {
            self.pictures[layer.track].paint(
                painter,
                rect,
                clip,
                video::Moment::instrument(i, frame),
                i.video_blend * layer.opacity,
                camera,
            );
        }
    }
}

fn source_name(source: LayerSource, song: &Song) -> String {
    match source {
        LayerSource::Instrument => "Instrument video".into(),
        LayerSource::Clip(id) => format!(
            "{id:02X}  {}",
            song.instruments[id]
                .video
                .as_ref()
                .map_or("No clip", |v| &v.title)
        ),
        LayerSource::Horizon => "Horizon".into(),
        LayerSource::Orbit => "Orbit".into(),
        LayerSource::Scope => "Scope".into(),
        LayerSource::Glitch => "Glitch".into(),
    }
}

impl App {
    pub(super) fn track_graphics(&mut self, ui: &mut Ui, track: usize) {
        let layer = self.song.video_layers.iter().find(|l| l.track == track);
        if layer.map_or_else(
            || video_track(&self.song, track),
            |l| !GRAPHICS.contains(&l.source),
        ) {
            return;
        }
        let current = layer.map(|l| l.source);
        let mut next = current;
        label(ui, format!("TRACK {track:02X}  /  VISUALS"));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().button_padding = vec2(5., 4.);
            ui.spacing_mut().item_spacing.x = 4.;
            ui.selectable_value(&mut next, None, "Off");
            for source in GRAPHICS {
                ui.selectable_value(&mut next, Some(source), source_name(source, &self.song));
            }
        });
        if next != current {
            self.remember();
            set_graphics(&mut self.song, track, next);
            self.visuals.selected = next.map(|_| track);
            self.change();
        }
        ui.separator();
    }

    fn stage_canvas(&mut self, ui: &mut Ui, r: Rect, mini: bool) {
        self.visuals.paint(ui, &self.player, &self.song, r);
        let hit = ui.allocate_rect(r, Sense::click_and_drag());
        let selected = self
            .visuals
            .selected
            .filter(|id| self.song.video_layers.iter().any(|l| l.track == *id))
            .or_else(|| self.song.video_layers.last().map(|l| l.track));
        if let Some(track) = selected {
            if hit.drag_started() {
                self.remember();
            }
            let layer = self
                .song
                .video_layers
                .iter_mut()
                .find(|l| l.track == track)
                .unwrap();
            if hit.dragged() {
                move_layer(layer, hit.drag_delta(), r);
                self.dirty = true;
                self.revision += 1;
            }
            if hit.hovered() || hit.dragged() {
                let p = ui.painter_at(r);
                p.rect_stroke(
                    layer_rect(r, layer),
                    3.,
                    Stroke::new(1.0_f32, AQUA),
                    StrokeKind::Inside,
                );
                p.text(
                    r.min + vec2(6., 6.),
                    Align2::LEFT_TOP,
                    format!("MOVE  {track:02X}"),
                    FontId::monospace(11.),
                    LIME,
                );
                ui.ctx().set_cursor_icon(CursorIcon::Move);
            }
        }
        if hit.clicked() {
            // The second click can land on F7's sidebar after a preview opens.
            self.preview_click =
                ui.input(|i| i.pointer.interact_pos().map(|pos| (self.view, i.time, pos)));
            self.view = View::Visuals;
        }
        if mini {
            hit.on_hover_text("Click for F7 · Double-click for fullscreen · Drag to move");
        }
    }

    pub(super) fn stage(&mut self, ui: &mut Ui) {
        ui.ctx().request_repaint_after(Duration::from_millis(16));
        ui.horizontal(|ui| {
            if ui
                .button(if self.visuals.hide_layers {
                    "Show layers"
                } else {
                    "Hide controls"
                })
                .clicked()
            {
                self.visuals.hide_layers = !self.visuals.hide_layers;
            }
            if ui
                .button("Fullscreen")
                .on_hover_text("Double-click the scene · Esc to exit")
                .clicked()
            {
                self.enter_presentation(ui.ctx(), View::Visuals);
            }
            if !self.visuals.hide_layers {
                ui.separator();
                let mut depth = self.song.scene_depth;
                let slider = ui.add(Slider::new(&mut depth, 0.0..=1.0).text("3D depth"));
                if slider.drag_started() || (slider.changed() && !slider.dragged()) {
                    self.remember();
                }
                if slider.changed() {
                    self.song.scene_depth = depth;
                    self.dirty = true;
                    self.revision += 1;
                }
            }
        });
        let h = ui.available_height();
        let w = ui.available_width() - if self.visuals.hide_layers { 0. } else { 291. };
        ui.horizontal_top(|ui| {
            let rect = Rect::from_min_size(ui.next_widget_position(), vec2(w, h));
            self.stage_canvas(ui, rect, false);
            if !self.visuals.hide_layers {
                ui.vertical(|ui| {
                    panel().show(ui, |ui| {
                        ui.set_width(253.);
                        ui.set_min_height(h - 26.);
                        self.layers(ui);
                    });
                });
            }
        });
    }

    fn layers(&mut self, ui: &mut Ui) {
        let mut add = None;
        ui.horizontal(|ui| {
            ui.heading("Layers");
            ui.menu_button("+ Track", |ui| {
                for (id, track) in self.song.tracks.iter().enumerate() {
                    let used = self.song.video_layers.iter().any(|l| l.track == id);
                    if ui
                        .add_enabled(!used, Button::new(format!("{id:02X}  {}", track.name)))
                        .clicked()
                    {
                        add = Some(id);
                        ui.close_menu();
                    }
                }
            });
        });
        if let Some(id) = add {
            self.remember();
            self.song.add_video_layer(id);
            self.visuals.selected = Some(id);
            self.change();
        }
        if self.song.video_layers.is_empty() {
            label(
                ui,
                "Add a track for audio graphics or a Video track for clips.",
            );
            return;
        }
        let mut selected = self
            .visuals
            .selected
            .unwrap_or(self.song.video_layers.last().unwrap().track);
        let mut change = None;
        label(ui, "TOP LAYER FIRST");
        ScrollArea::vertical()
            .id_salt("layers")
            .max_height((ui.available_height() - 274.).max(95.))
            .show(ui, |ui| {
                let n = self.song.video_layers.len();
                for (index, layer) in self.song.video_layers.iter().enumerate().rev() {
                    let id = layer.track;
                    ui.push_id(id, |ui| {
                        ui.horizontal(|ui| {
                            let name = format!("{id:02X}  {}", self.song.tracks[id].name);
                            if ui
                                .add_sized(
                                    [139., 23.],
                                    Button::new(name).selected(selected == id).truncate(),
                                )
                                .clicked()
                            {
                                selected = id;
                            }
                            for (button, delta, enabled) in [
                                ("↑", 1, index + 1 < n),
                                ("↓", -1, index > 0),
                                ("×", 0, true),
                            ] {
                                if ui.add_enabled(enabled, Button::new(button)).clicked() {
                                    change = Some((index, delta));
                                }
                            }
                        })
                    });
                }
            });
        if let Some((index, delta)) = change {
            self.remember();
            if delta == 0 {
                self.song.video_layers.remove(index);
                self.song.video_layers_cleared = self.song.video_layers.is_empty();
            } else {
                self.song
                    .video_layers
                    .swap(index, index.saturating_add_signed(delta));
            }
            self.change();
        }
        let Some(index) = self
            .song
            .video_layers
            .iter()
            .position(|l| l.track == selected)
            .or_else(|| self.song.video_layers.len().checked_sub(1))
        else {
            return;
        };
        let mut layer = self.song.video_layers[index].clone();
        self.visuals.selected = Some(layer.track);
        ui.separator();
        label(ui, format!("TRACK {:02X}  /  SOURCE", layer.track));
        let old = layer.source;
        let video = !GRAPHICS.contains(&old);
        if video {
            ComboBox::from_id_salt("layer source")
                .width(231.)
                .selected_text(source_name(old, &self.song))
                .show_ui(ui, |ui| {
                    for source in std::iter::once(LayerSource::Instrument).chain(
                        self.song
                            .instruments
                            .iter()
                            .enumerate()
                            .filter(|(_, i)| i.kind == Kind::Video && i.video.is_some())
                            .map(|(id, _)| LayerSource::Clip(id)),
                    ) {
                        ui.selectable_value(
                            &mut layer.source,
                            source,
                            source_name(source, &self.song),
                        );
                    }
                });
        } else {
            label(
                ui,
                format!("{} · Edit in track settings", source_name(old, &self.song)),
            );
        }
        let mut edit = layer.source != old;
        ui.spacing_mut().slider_width = 104.;
        edit |= ui
            .add(Slider::new(&mut layer.opacity, 0.0..=1.).text("Opacity"))
            .changed();
        edit |= ui
            .add(Slider::new(&mut layer.scale, 0.1..=2.).text("Size"))
            .changed();
        ui.horizontal(|ui| {
            if ui.small_button("Center").clicked() {
                layer.center = [0.5; 2];
                edit = true;
            }
            if video && ui.small_button("Choose clip  F9").clicked() {
                self.browser_target = Some(layer.track);
                self.view = View::Video;
            }
        });
        label(
            ui,
            "Drag in the scene or corner preview to move this track.",
        );
        if edit {
            if old != layer.source {
                self.remember();
            }
            self.song.video_layers[index] = layer;
            self.change();
        }
    }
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

        ui.ctx().request_repaint_after(Duration::from_millis(33));
        self.stage_canvas(ui, preview, true);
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn track_settings_add_switch_and_disable_a_layer() {
        let mut song = Song::blank();
        set_graphics(&mut song, 2, Some(LayerSource::Orbit));
        song.video_layers[0].center = [0.2, 0.6];
        set_graphics(&mut song, 1, Some(LayerSource::Scope));
        set_graphics(&mut song, 2, Some(LayerSource::Horizon));
        assert_eq!(song.video_layers.len(), 2);
        assert_eq!(song.video_layers[0].center, [0.2, 0.6]);
        assert_eq!(song.video_layers[0].source, LayerSource::Horizon);
        set_graphics(&mut song, 2, None);
        assert_eq!(song.video_layers[0].source, LayerSource::Scope);
        set_graphics(&mut song, 1, None);
        initialize(&mut song);
        assert!(song.video_layers.is_empty());
    }
    #[test]
    fn scenes_are_track_local_and_follow_instrument_changes() {
        let mut song = Song::blank();
        song.master_scene = 2;
        initialize(&mut song);
        song.add_video_layer(1);
        song.video_layers[1].source = LayerSource::Horizon;
        song.instruments[2] = Instrument::preset(Kind::Video);
        song.add_video_layer(2);
        reconcile(&mut song);
        assert_eq!(song.video_layers[0].source, LayerSource::Scope);
        assert_eq!(song.video_layers[1].source, LayerSource::Horizon);
        assert_eq!(song.video_layers[2].source, LayerSource::Instrument);
        song.instruments[2] = Instrument::preset(Kind::Kick);
        song.video_layers[1].source = LayerSource::Clip(2);
        reconcile(&mut song);
        assert_eq!(song.video_layers[1].source, LayerSource::Orbit);
        assert_eq!(song.video_layers[2].source, LayerSource::Orbit);
        song.video_layers.clear();
        song.video_layers_cleared = true;
        initialize(&mut song);
        assert!(song.video_layers.is_empty());
    }
    #[test]
    fn only_playing_frames_are_composited_at_instrument_opacity() {
        let ctx = Context::default();
        let mut stage = Stage::default();
        let mut song = Song::blank();
        song.instruments[2].video = Some(Video {
            pixels: vec![120; library::video::FRAME * 2].into(),
            ..Default::default()
        });
        song.add_video_layer(2);
        for (active, blend, visible) in [
            (None, 1., false),
            (Some((2, 0)), 0., false),
            (Some((2, 1)), 0.5, true),
            (Some((1, 0)), 1., false),
            (None, 1., false),
        ] {
            song.instruments[2].video_blend = blend;
            let output = ctx.run(RawInput::default(), |ctx| {
                let p = ctx.layer_painter(LayerId::background());
                for size in [vec2(252., 141.75), vec2(900., 600.)] {
                    stage.paint_clip(
                        &p,
                        Rect::from_min_size(Pos2::ZERO, size),
                        &song,
                        &song.video_layers[0],
                        active,
                        None,
                    );
                }
            });
            let images = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Mesh(m) => Some(m),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(images.len(), if visible { 2 } else { 0 });
            for image in images {
                assert!(image.vertices.iter().all(|v| v.color.a() == 127));
            }
        }
    }
}
