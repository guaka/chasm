use super::*;
mod blocks;
mod field;
pub(crate) use field::Field;
mod handles;
mod history;
mod kinetic;
mod lens;
pub(crate) mod light;
mod mirror;
mod mix;
mod randomize;
mod score;
mod transition;
use std::f32::consts::TAU;

const GRAPHICS: [LayerSource; 18] = [
    LayerSource::Horizon,
    LayerSource::Orbit,
    LayerSource::Scope,
    LayerSource::Kaleido,
    LayerSource::Tunnel,
    LayerSource::Plasma,
    LayerSource::Glitch,
    LayerSource::Echo,
    LayerSource::Blocks,
    LayerSource::Feedback,
    LayerSource::Rubber,
    LayerSource::Mirror,
    LayerSource::Datamosh,
    LayerSource::Melt,
    LayerSource::SlitScan,
    LayerSource::PacketLoss,
    LayerSource::BlackHole,
    LayerSource::Wormhole,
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
        && let Some(&source) = song
            .master_scene
            .checked_sub(1)
            .and_then(|i| GRAPHICS.get(i))
        && let Some(track) = (0..song.tracks.len()).find(|&ch| !video_track(song, ch))
    {
        song.add_video_layer(track);
        song.video_layers[0].source = source;
    }
    song.master_scene = 0;
    reconcile(song);
}

pub(super) fn reconcile(song: &mut Song) {
    for index in 0..song.video_layers.len() {
        let layer = &song.video_layers[index];
        song.video_layers[index].source = match (video_track(song, layer.track), layer.source) {
            (_, LayerSource::Picture) if song.tracks[layer.track].picture.is_some() => {
                LayerSource::Picture
            }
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
    pub(super) live: Option<Video>,
    history: history::Frames,
    pub(crate) field: field::Field,
    cues: [score::Cue; MAX_TRACKS],
    activity: [transition::Activity; MAX_TRACKS],
    fade: Option<transition::Fade>,
    feather: Option<TextureHandle>,
    pictures: [video::Picture; MAX_TRACKS],
    glitches: [glitch::Glitch; MAX_TRACKS],
    motion: [visual_fx::Motion; MAX_TRACKS],
    echoes: [EchoTrail; MAX_TRACKS],
    pub(super) selected: Option<usize>,
    hide_layers: bool,
}

impl Default for Stage {
    fn default() -> Self {
        Self {
            live: None,
            history: Default::default(),
            field: field::Field::default(),
            cues: std::array::from_fn(|_| score::Cue::default()),
            activity: [Default::default(); MAX_TRACKS],
            fade: None,
            feather: None,
            pictures: std::array::from_fn(|_| video::Picture::default()),
            glitches: std::array::from_fn(|_| glitch::Glitch::default()),
            motion: std::array::from_fn(|_| visual_fx::Motion::default()),
            echoes: std::array::from_fn(|_| EchoTrail::default()),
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

impl Stage {
    pub(super) fn for_movie() -> Self {
        let mut stage = Self::default();
        stage.history.movie = true;
        stage
    }

    pub(super) fn movie_memory(&self) -> Option<TextureId> {
        self.history.movie_target()
    }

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
        let time = ui.input(|i| i.time);
        let t = time as f32;
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 6., Color32::from_rgb(6, 9, 20));
        let mut fade = self.fade.take();
        let mix = fade
            .as_mut()
            .map_or(1., |f| f.advance(time, beats, player.playing(), song.bpm));
        let depth = fade
            .as_ref()
            .map_or(song.scene_depth, |f| f.depth(song.scene_depth, mix));
        let solo = song.video_layers.iter().any(|l| l.solo);
        let mut gains = [0.; MAX_TRACKS];
        for layer in &song.video_layers {
            let track = layer.track;
            let activity = &mut self.activity[track];
            // A silent clip still has a running picture clock. Cache its last
            // frame for the release, without treating that cache as playback.
            let active = match layer.source {
                LayerSource::Picture => song.tracks[track].picture.as_ref().is_some_and(|pic| {
                    !pic.notes_only
                        || player.sounding(track)
                        || player.track_video_position(track).is_some()
                }),
                LayerSource::Instrument | LayerSource::Clip(_) => {
                    let source = match layer.source {
                        LayerSource::Clip(id) => id,
                        _ => track,
                    };
                    let gate = player.track_video_position(track).or_else(|| {
                        player
                            .audition_video_position()
                            .filter(|(id, _)| *id == source)
                    });
                    let frame = match song.instruments[source].camera {
                        Some(CameraMode::Live) if self.live.is_some() => Some((source, 0)),
                        Some(CameraMode::Notes) if self.live.is_some() => gate.map(|_| (source, 0)),
                        Some(_) => None,
                        None => gate,
                    };
                    activity.clip = frame.or(activity.clip);
                    frame.is_some()
                }
                _ => player.sounding(track),
            };
            let gain = if mix::visible(song, layer, solo) {
                activity.advance(time, active, song.bpm)
            } else {
                *activity = Default::default();
                0.
            };
            if gain > 0. && (gain < 1. || !active) {
                ui.ctx().request_repaint();
            }
            gains[track] = gain;
        }
        let weights = {
            let mut weights = gains;
            for l in &song.video_layers {
                weights[l.track] *= l.opacity;
            }
            weights
        };
        self.field
            .advance(rect, song, &weights, player.master_bands(), time);
        self.field.begin_frame();
        self.history.begin();
        let [bass, mid, _] = player.master_bands();
        let path = beats * TAU / 32.;
        let pan = vec2(0.055 * path.sin(), 0.035 * (path * 2.).sin());
        let push = song.camera_motion * (0.085 * (1. - path.cos()) + 0.052 * bass.clamp(0., 1.));
        let mut labels = Vec::new();
        for layer in &song.video_layers {
            let track = layer.track;
            let gain = gains[track];
            let activity = &mut self.activity[track];
            let cue = &mut self.cues[track];
            if gain == 0. {
                *cue = Default::default();
                activity.clip = None;
                self.echoes[track].frames.clear();
                self.echoes[track].last = None;
                continue;
            }
            let step = player.track_step(track);
            cue.update(step, song, track, time);
            let camera = space::Camera {
                time: t,
                depth,
                phase: track as f32 * 2.4,
            };
            let params = song.tracks[track].visual_params(layer.source);
            let mut render = |layer: &VideoLayer,
                              params: VisualParams,
                              weight: f32,
                              picture: Option<&mut video::Picture>| {
                let weight = weight * gain;
                if weight <= 0. {
                    return;
                }
                let mut fading;
                let layer = if weight < 1. {
                    fading = layer.clone();
                    fading.opacity *= weight;
                    &fading
                } else {
                    layer
                };
                let video = matches!(
                    layer.source,
                    LayerSource::Instrument | LayerSource::Clip(_) | LayerSource::Picture
                );
                let mut area = layer_rect(rect, layer);
                let phase = t * 0.83 + camera.phase;
                let energy = player.track_meter(track).clamp(0., 1.).sqrt();
                let drift = if layer.pinned || self.field.dragging(track) {
                    Vec2::ZERO
                } else {
                    vec2(phase.sin(), (phase * 1.37).cos()) * area.size() * (0.06 * params.drift)
                };
                let beat = if video { pulse } else { pulse * energy };
                area = Rect::from_center_size(
                    area.center() + drift + self.field.offset(track) * rect.size(),
                    area.size() * (1. + 0.35 * params.beat_zoom * beat),
                );
                if song.camera_motion > 0. && !layer.pinned && !self.field.dragging(track) {
                    let parallax = 1. + depth * (layer.scale - 1.) * 0.4;
                    let shift = pan
                        * rect.size()
                        * song.camera_motion
                        * parallax
                        * (1. + 0.25 * mid.clamp(0., 1.));
                    let zoom = 1. + push * parallax;
                    area = Rect::from_center_size(
                        rect.center() + (area.center() - rect.center()) * zoom + shift,
                        area.size() * zoom,
                    );
                }
                area = self.field.zoomed(track, rect, area);
                let start = visual_fx::begin(&painter, params, video);
                match layer.source {
                    LayerSource::Instrument | LayerSource::Clip(_) | LayerSource::Picture => {
                        let active = activity.clip;
                        let zoom = params.shape.max(1.);
                        let pan = vec2(params.detail - 1., params.response - 1.);
                        let crop = Rect::from_center_size(
                            area.center() - pan * area.size() * ((zoom - 1.) * 0.5),
                            area.size() * zoom,
                        );
                        let clip = if zoom > 1. && params.soft_edges == 0. {
                            painter.with_clip_rect(area)
                        } else {
                            painter.clone()
                        };
                        let screen = space::VideoScreen {
                            camera,
                            soft_edges: params.soft_edges,
                            crop: (zoom > 1.).then_some(area),
                        };
                        let picture = picture.unwrap_or(&mut self.pictures[track]);
                        if layer.source == LayerSource::Picture {
                            if let Some(still) = &song.tracks[track].picture {
                                picture.set_effects(params);
                                picture.paint_still(&clip, crop, still, layer.opacity, screen);
                            }
                        } else {
                            Self::paint_clip(
                                picture,
                                &clip,
                                crop,
                                (song, self.live.as_ref()),
                                (layer, params),
                                active,
                                Some(screen),
                            );
                        }
                    }
                    source => {
                        // Keep the stage clip. The soft mask travels with each layer
                        // and its ghost, including when dragged or scaled.
                        let mut p = painter.clone();
                        p.multiply_opacity(layer.opacity);
                        let mut wave = player
                            .visual_track(track)
                            .map(|v| (v * params.response).clamp(-1., 1.));
                        if !matches!(source, LayerSource::Glitch | LayerSource::Plasma) {
                            self.motion[track].smooth(time, &mut wave);
                        }
                        let energy = (energy * params.response).min(1.);
                        match source {
                            LayerSource::Horizon => {
                                light::sky(&p, area, t + camera.phase, energy, &wave)
                            }
                            LayerSource::Orbit => {
                                light::corona(&p, area, t + camera.phase, energy, &wave)
                            }
                            _ => {}
                        }
                        if history::MODES.contains(&source)
                            && let Some(frame) = self.history.sample(time)
                        {
                            history::warp(
                                &p,
                                (area, rect),
                                frame,
                                source,
                                params,
                                (t, beats),
                                energy,
                            );
                        }
                        if source == LayerSource::Glitch {
                            self.glitches[track].paint(
                                &p,
                                area,
                                energy,
                                pulse * energy,
                                &wave,
                                params,
                            );
                        } else if source == LayerSource::Echo {
                            self.echoes[track].paint(&p, area, (t, depth), energy, &wave, params);
                        } else if !camera.graphics(
                            &p,
                            area,
                            (source, &cue.text, cue.opacity, cue.colors()),
                            energy,
                            &wave,
                            params,
                        ) {
                            scene(
                                &p,
                                area,
                                (source, params, depth, beats),
                                t,
                                energy,
                                pulse * energy,
                                &wave,
                            );
                        }
                        if matches!(source, LayerSource::Orbit | LayerSource::Horizon)
                            && let Some((id, row)) = step
                            && let Some(pattern) = song.patterns.get(id)
                            && let Some(mut label) = score::stars(
                                &p,
                                area,
                                camera,
                                source,
                                pattern,
                                track,
                                (row, cue.row(id)),
                            )
                        {
                            cue.glide(&mut label, rect, time, params);
                            labels.push((label, layer.opacity * cue.opacity));
                        }
                        space::particles(
                            &p,
                            area,
                            (beats, camera.phase),
                            depth * song.gravity,
                            energy,
                        );
                    }
                }
                let offset = Vec2::angled(phase) * area.height() * (0.05 + energy * 0.08);
                let mask = (!video).then(|| {
                    let texture = self
                        .feather
                        .get_or_insert_with(|| visual_fx::feather_texture(ui.ctx()));
                    (area, texture.id())
                });
                visual_fx::finish(&painter, start, params, mask, offset);
            };
            if let Some(f) = &mut fade
                && mix < 1.
                && f.applies(track)
            {
                for look in &mut f.from[track] {
                    render(&look.layer, look.params, 1. - mix, Some(&mut look.picture));
                }
                render(layer, params, mix, None);
            } else {
                render(layer, params, 1., None);
            }
        }
        self.history.capture(&painter, rect, time);
        self.field.paint(&painter, rect, beats, time);
        score::paint_labels(&painter, rect, labels);
        if mix < 1. {
            ui.ctx().request_repaint();
            self.fade = fade;
        }
    }

    fn paint_clip(
        picture: &mut video::Picture,
        painter: &Painter,
        rect: Rect,
        (song, live): (&Song, Option<&Video>),
        (layer, params): (&VideoLayer, VisualParams),
        active: Option<(usize, usize)>,
        screen: Option<space::VideoScreen>,
    ) {
        if let Some((id, frame)) = active
            && let Some(i) = song.instruments.get(id)
            && let Some(clip) = (if i.camera.is_some() {
                live
            } else {
                i.video.as_ref()
            })
        {
            picture.set_effects(params);
            picture.crop = i.video_crop;
            picture.paint(
                painter,
                rect,
                clip,
                video::Moment::instrument(i, frame),
                i.video_blend * layer.opacity,
                screen,
            );
        }
    }
}

fn source_name(source: LayerSource, song: &Song) -> String {
    match source {
        LayerSource::Picture => "Picture".into(),
        LayerSource::Instrument => "Track clip".into(),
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
        LayerSource::Kaleido => "Kaleido".into(),
        LayerSource::Tunnel => "Tunnel".into(),
        LayerSource::Plasma => "Plasma".into(),
        LayerSource::Glitch => "Glitch".into(),
        LayerSource::Echo => "Echo".into(),
        LayerSource::Blocks => "Blocks".into(),
        LayerSource::Feedback => "Feedback".into(),
        LayerSource::Rubber => "Rubber".into(),
        LayerSource::Mirror => "Mirror".into(),
        LayerSource::Datamosh => "Datamosh".into(),
        LayerSource::Melt => "Melt".into(),
        LayerSource::SlitScan => "Slit Scan".into(),
        LayerSource::PacketLoss => "Packet Loss".into(),
        LayerSource::BlackHole => "Black Hole".into(),
        LayerSource::Wormhole => "Wormhole".into(),
    }
}

impl App {
    fn visual_controls(&mut self, ui: &mut Ui, track: usize, source: LayerSource) {
        use LayerSource::*;
        let mut params = self.song.tracks[track].visual_params(source);
        let initial = params;
        let mut remember = false;
        ui.push_id(("visual controls", track, format!("{source:?}")), |ui| {
            ui.spacing_mut().slider_width = 100.;
            ui.horizontal(|ui| {
                ui.colored_label(AQUA, source_name(source, &self.song));
                if ui
                    .add_enabled(
                        initial != VisualParams::default(),
                        Button::new("Reset").small(),
                    )
                    .clicked()
                {
                    remember = true;
                    params = VisualParams::default();
                }
            });
            if matches!(source, Horizon | Orbit | Plasma) {
                ui.horizontal(|ui| {
                    ui.label("Note font");
                    for (font, name) in [(NoteFont::Mono, "Mono"), (NoteFont::Sans, "Sans")] {
                        remember |= ui
                            .selectable_value(&mut params.note_font, font, name)
                            .changed();
                    }
                });
            }
            let mut knob = |value: &mut f32, title: &str, min: f32, count: f32| {
                let mut shown = *value * count;
                let mut slider = Slider::new(&mut shown, min..=2. * count).text(title);
                if count > 1. {
                    slider = slider.integer();
                }
                let response = ui.add(slider);
                remember |= response.drag_started() || (response.changed() && !response.dragged());
                if response.changed() {
                    *value = shown / count;
                }
            };
            let (shape, detail) = match source {
                Horizon => ("Sun size", "Terrain"),
                Orbit => ("Ring spread", "Ripple"),
                Scope => ("Width", "Line weight"),
                Kaleido => ("Arms", "Bend"),
                Tunnel => ("Sides", "Twist"),
                Plasma => ("Frequency", "Color cycle"),
                Glitch => ("Tear", "RGB split"),
                Echo => ("Trails", "Tilt"),
                Blocks => ("Grid", "Height"),
                Feedback => ("Twist", "Decay"),
                Rubber => ("Stretch", "Folds"),
                Mirror => ("Fracture", "Bend"),
                Datamosh => ("Density", "Memory"),
                Melt => ("Flow", "Memory"),
                SlitScan => ("Sweep", "Memory"),
                PacketLoss => ("Dropouts", "Memory"),
                BlackHole => ("Mass", "Disk tilt"),
                Wormhole => ("Speed", "Bend"),
                Instrument | Clip(_) | Picture => {
                    knob(&mut params.shape, "Zoom", 1., 1.);
                    knob(&mut params.detail, "Pan X", 0., 1.);
                    knob(&mut params.response, "Pan Y", 0., 1.);
                    for (value, label, tip) in [
                        (
                            &mut params.clip_mirror,
                            "Mirror",
                            "Fold and ripple this clip around its center.",
                        ),
                        (
                            &mut params.clip_datamosh,
                            "Datamosh",
                            "Drag displaced blocks from previous frames of this clip.",
                        ),
                    ] {
                        if source == Picture && label == "Datamosh" {
                            continue;
                        }
                        let mut percent = *value * 100.;
                        let slider = ui
                            .add(
                                Slider::new(&mut percent, 0.0..=100.)
                                    .integer()
                                    .suffix("%")
                                    .text(label),
                            )
                            .on_hover_text(tip);
                        remember |=
                            slider.drag_started() || (slider.changed() && !slider.dragged());
                        if slider.changed() {
                            *value = percent / 100.;
                        }
                    }
                    let mut percent = params.soft_edges * 100.;
                    let edge = ui
                        .add(
                            Slider::new(&mut percent, 0.0..=100.)
                                .integer()
                                .suffix("%")
                                .text("Soft edges"),
                        )
                        .on_hover_text(
                            "Fade the visible clip into the scene. Zero keeps the original edges.",
                        );
                    remember |= edge.drag_started() || (edge.changed() && !edge.dragged());
                    if edge.changed() {
                        params.soft_edges = percent / 100.;
                    }
                    return;
                }
            };
            knob(&mut params.response, "Reactivity", 0., 1.);
            let (min, count) = match source {
                Kaleido => (2., 10.),
                Tunnel => (3., 8.),
                Echo => (1., 16.),
                Blocks => (3., 10.),
                Scope | Plasma => (0.1, 1.),
                _ => (0., 1.),
            };
            knob(&mut params.shape, shape, min, count);
            knob(
                &mut params.detail,
                detail,
                if source == Scope { 0.1 } else { 0. },
                1.,
            );
        });
        ui.push_id(("visual effects", track, format!("{source:?}")), |ui| {
            visual_fx::controls(ui, &mut params, &mut remember);
        });
        if remember {
            self.remember();
        }
        if initial != params {
            self.song.tracks[track].set_visual_params(source, params);
            self.dirty = true;
            self.revision += 1;
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn track_graphics(&mut self, ui: &mut Ui, track: usize) {
        let layer = self.song.video_layers.iter().find(|l| l.track == track);
        if let Some(layer) = layer.filter(|l| !GRAPHICS.contains(&l.source)) {
            self.visual_controls(ui, track, layer.source);
            ui.separator();
            return;
        }
        if layer.is_none() && video_track(&self.song, track) {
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
        if let Some(source) = next {
            self.visual_controls(ui, track, source);
        }
        ui.separator();
    }

    fn stage_canvas(&mut self, ui: &mut Ui, r: Rect, mini: bool) {
        let perform = !mini && !ui.input(|i| i.modifiers.shift);
        if perform {
            self.visuals.point(ui, r);
        } else {
            self.visuals.clear_pointer();
        }
        self.visuals.paint(ui, &self.player, &self.song, r);
        self.commit_visual_drag();
        let hit = ui.allocate_rect(r, Sense::click_and_drag());
        let selected = self
            .visuals
            .selected
            .or_else(|| self.song.video_layers.last().map(|l| l.track))
            .filter(|id| self.song.video_layers.iter().any(|l| l.track == *id));
        if let Some(track) = selected.filter(|_| !perform) {
            if hit.drag_started() {
                self.remember();
            }
            let layer = self
                .song
                .video_layers
                .iter_mut()
                .find(|l| l.track == track)
                .unwrap();
            if handles::interact(ui, &hit, r, layer) {
                layer.pinned = true;
                self.dirty = true;
                self.revision += 1;
            }
        }
        if hit.clicked() {
            // The second click can land on F7's sidebar after a preview opens.
            self.preview_click =
                ui.input(|i| i.pointer.interact_pos().map(|pos| (self.view, i.time, pos)));
            self.view = View::Visuals;
        }
        if mini {
            hit.on_hover_text("Drag to move · Drag a corner to resize · Click for F7 · Double-click for fullscreen");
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

#[derive(Default)]
struct EchoTrail {
    last: Option<f32>,
    frames: std::collections::VecDeque<([f32; 256], f32)>,
}

impl EchoTrail {
    fn paint(
        &mut self,
        p: &Painter,
        r: Rect,
        (t, depth): (f32, f32),
        energy: f32,
        wave: &[f32; 256],
        params: VisualParams,
    ) {
        // Sample history by time so opening a second preview cannot accelerate it.
        if self.last.is_none_or(|last| t - last >= 0.045) {
            if self.last.is_some_and(|last| t - last > 0.5) {
                self.frames.clear();
            }
            if self.frames.len() == 32 {
                self.frames.pop_back();
            }
            self.frames.push_front((*wave, energy));
            self.last = Some(t);
        }
        let trails = (16. * params.shape).round().max(1.) as usize;
        for (i, (samples, level)) in self.frames.iter().take(trails).enumerate().rev() {
            let age = i as f32 / trails as f32;
            let tilt = params.detail * age * (t * 0.7 + age * 1.35).sin() * 0.85;
            let axis = Vec2::angled(tilt);
            let path: Vec<_> = (0..256)
                .step_by(if r.height() < 180. { 4 } else { 2 })
                .map(|j| {
                    let x = (j as f32 / 255. - 0.5) * r.width() * (1. - age * 0.55);
                    let y = (0.32 - age * 0.72 - samples[j] * 0.22) * r.height();
                    let yaw = depth * 0.84 * (t * 0.42).sin();
                    let z = age * depth * 1.35 + x * yaw.sin() / r.width().max(1.);
                    let parallax = age * depth * r.width() * 0.32 * (t * 0.33).cos();
                    r.center() + (axis * (x * yaw.cos() + parallax) + axis.rot90() * y) / (1. + z)
                })
                .collect();
            let color = Color32::from_rgb(255, (205. - age * 170.) as u8, (95. + age * 160.) as u8);
            let spark_color = Color32::from_rgb(255, 226, 210).gamma_multiply(1. - age);
            light::comet(
                p,
                &path,
                t * 0.24 - age * 0.62,
                r.height() * (0.024 + level * 0.025),
                spark_color,
            );
            visual_fx::ribbon(
                p,
                path,
                color.gamma_multiply(1. - age),
                (r.height() * 0.024).clamp(3., 22.) * (0.8 + level),
                false,
            );
        }
    }
}

fn scene(
    p: &Painter,
    r: Rect,
    (mode, params, depth, beats): (LayerSource, VisualParams, f32, f32),
    t: f32,
    energy: f32,
    pulse: f32,
    wave: &[f32; 256],
) {
    let c = r.center();
    let s = r.width().min(r.height());
    let point = |x: f32, y: f32| pos2(r.left() + x * r.width(), r.top() + y * r.height());
    let mini = s < 180.;
    let softness = (s * 0.023).clamp(3., 23.);
    let glow = |path: Vec<Pos2>, color: Color32| {
        let width = match mode {
            LayerSource::Scope => 1.65 * params.detail,
            LayerSource::Kaleido => 0.85,
            _ => 1.,
        };
        visual_fx::ribbon(
            p,
            path,
            color,
            softness * width * (1. + 0.35 * energy),
            false,
        );
    };
    match mode {
        LayerSource::Rubber => kinetic::rubber(p, r, params, depth, t, energy, wave),
        LayerSource::Mirror => mirror::silver(p, r, params, t, energy, wave),
        LayerSource::Feedback
        | LayerSource::Datamosh
        | LayerSource::SlitScan
        | LayerSource::PacketLoss
        | LayerSource::Melt => history::seed(p, r, mode, t, energy, wave),
        LayerSource::BlackHole => lens::disk(p, r, params, t, energy, wave),
        LayerSource::Wormhole => lens::throat(p, r, params, beats, energy, wave),
        LayerSource::Blocks => blocks::paint(p, r, params, depth, t, energy, wave),
        LayerSource::Horizon => {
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
            let radius = params.shape * s * (0.14 + 0.018 * pulse + energy * 0.025);
            light::flare(p, sun, radius * 2.35, PEACH.gamma_multiply(0.7));
            let mut disc = Mesh::default();
            disc.colored_vertex(sun, PEACH);
            for j in 0..=64 {
                let v = Vec2::angled(j as f32 * TAU / 64.);
                disc.colored_vertex(
                    sun + v * radius,
                    Color32::from_rgb(255, (159. - v.y * 65.) as u8, 117),
                );
                if j > 0 {
                    disc.add_triangle(0, j, j + 1);
                }
            }
            p.add(Shape::mesh(disc));
            let lines = if mini { 9 } else { 16 };
            for k in 0..lines {
                let z = (k as f32 / lines as f32 + t * 1.6 / 28.).fract();
                let path = (0..=160)
                    .step_by(if mini { 2 } else { 1 })
                    .map(|i| {
                        let x = i as f32 / 160.;
                        let hill = (x * 12. + t * 0.5 + z * 4.).sin() * 0.07
                            + (x * 19. - z * 6. + t * 0.3).cos() * 0.04;
                        let y = 0.52
                            + z * z * 0.57
                            + params.detail * hill * ((x - 0.5).abs() * 2. + 0.25)
                            - wave[i + 42] * 0.095;
                        point(x, y)
                    })
                    .collect();
                let color = Color32::from_rgb((70. + z * 120.) as u8, 224, (220. - z * 100.) as u8);
                visual_fx::ribbon(
                    p,
                    path,
                    color.gamma_multiply(0.26 + z * 0.58),
                    softness * (0.7 + 1.9 * z),
                    true,
                );
            }
        }
        LayerSource::Orbit => {
            for j in 0..6 {
                let k = j as f32 * 1.6;
                let path: Vec<_> = (0..=256)
                    .step_by(if mini { 2 } else { 1 })
                    .map(|i| {
                        let a = TAU * i as f32 / 256.;
                        let radius = s
                            * (0.15
                                + params.shape * k * 0.022
                                + 0.04 * pulse
                                + params.detail * 0.045 * (a * 5. + t + k * 0.53).sin()
                                + 0.08 * wave[i % 256] * (1. - a.cos().powi(16)));
                        c + Vec2::angled(a + t * 0.2) * radius
                    })
                    .collect();
                light::comet(p, &path, t * 0.12 + k * 0.21, softness * 1.6, AQUA);
                glow(
                    path,
                    Color32::from_rgb((80. + k * 18.) as u8, 225, (230. - k * 18.) as u8),
                );
            }
        }
        LayerSource::Scope => {
            for (scale, color) in [(0.8, AQUA), (-0.4, LIME)] {
                let path: Vec<_> = wave
                    .iter()
                    .enumerate()
                    .map(|(i, x)| {
                        point(
                            0.5 + (i as f32 / 255. - 0.5) * params.shape,
                            0.5 - x * scale,
                        )
                    })
                    .collect();
                if scale > 0. {
                    light::silk(p, &path, t, s * params.detail, energy);
                }
                glow(path, color);
            }
        }
        LayerSource::Kaleido => {
            let arms = (10. * params.shape).round().max(2.) as usize;
            light::flare(
                p,
                c,
                s * (0.24 + 0.18 * energy),
                Color32::from_rgb(255, 180, 112),
            );
            let mut facets = Mesh::default();
            for arm in 0..arms {
                let angle = arm as f32 * TAU / arms as f32 + t * 0.16;
                for sign in [-1., 1.] {
                    let steps = if mini { 24 } else { 64 };
                    let path: Vec<_> = (0..=steps)
                        .map(|j| {
                            let u = j as f32 / steps as f32;
                            let bend =
                                (TAU * u + t * 0.8).sin() * 0.16 + wave[j * 255 / steps] * 0.2;
                            let radius = s * (0.04 + u * (0.39 + 0.07 * pulse));
                            c + Vec2::angled(angle + sign * (0.14 + params.detail * bend)) * radius
                        })
                        .collect();
                    let color = if sign > 0. {
                        AQUA
                    } else {
                        Color32::from_rgb(255, 91, 187)
                    };
                    for (i, &pos) in path.iter().enumerate() {
                        let u = i as f32 / steps as f32;
                        let k = facets.vertices.len() as u32;
                        let shine = (0.5 + 0.5 * (u * 11. - t * 2.).cos()).powi(3);
                        facets.colored_vertex(
                            c + Vec2::angled(angle) * pos.distance(c) * 0.82,
                            Color32::TRANSPARENT,
                        );
                        facets.colored_vertex(
                            pos,
                            color.gamma_multiply((0.08 + 0.45 * shine) * (1. - u)),
                        );
                        if i > 0 {
                            facets.add_triangle(k - 2, k - 1, k);
                            facets.add_triangle(k, k - 1, k + 1);
                        }
                    }
                    light::comet(p, &path, t * 0.19 + sign * 0.28, s * 0.027, color);
                    glow(
                        path,
                        if arm % 2 == 0 {
                            AQUA
                        } else {
                            Color32::from_rgb(255, 91, 187)
                        },
                    );
                }
            }
            p.add(Shape::mesh(facets));
        }
        LayerSource::Tunnel => light::tunnel(p, r, t, energy, pulse, wave, params),
        LayerSource::Plasma => {
            let (cols, rows) = if mini { (36, 20) } else { (112, 64) };
            let mut mesh = egui::Mesh::default();
            for y in 0..=rows {
                for x in 0..=cols {
                    let u = x as f32 / cols as f32;
                    let v = y as f32 / rows as f32;
                    let swirl = (v * 8. + t * 0.74 + (u * 5. - t * 0.3).sin() * 2.).sin();
                    let field = (u * params.shape * 10. + t + swirl * (1.2 + energy)).sin()
                        + (v * params.shape * 8. - t * 1.2).cos()
                        + ((u + v) * params.shape * 6. + t * 0.7 + wave[x * 255 / cols] * 0.65)
                            .sin();
                    let hue = field * 1.7 + t * 0.5 * params.detail + pulse;
                    // Keep the narrow highlights below the mesh sampling frequency.
                    let caustic = (field * 1.65 + t * 0.4).cos().powi(6);
                    let channel =
                        |shift: f32| (114. + 106. * (hue + shift).cos() + 127. * caustic) as u8;
                    let edge = (u.min(1. - u) * v.min(1. - v) * 12.).clamp(0., 1.);
                    let color =
                        Color32::from_rgb(channel(0.), channel(2.1), (174. + 81. * caustic) as u8)
                            .gamma_multiply(edge * (0.35 + energy * 0.36 + 0.25 * caustic));
                    let i = mesh.vertices.len() as u32;
                    mesh.colored_vertex(point(u, v), color);
                    if x > 0 && y > 0 {
                        let above = i - cols as u32 - 1;
                        mesh.add_triangle(above - 1, above, i);
                        mesh.add_triangle(above - 1, i, i - 1);
                    }
                }
            }
            p.add(Shape::mesh(mesh));
        }
        LayerSource::Glitch
        | LayerSource::Picture
        | LayerSource::Instrument
        | LayerSource::Clip(_)
        | LayerSource::Echo => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn zero_is_off_and_each_numbered_scene_draws() {
        let mut song = Song::blank();
        song.master_scene = 0;
        initialize(&mut song);
        assert!(song.video_layers.is_empty());
        for (index, source) in GRAPHICS.into_iter().enumerate() {
            let mut song = Song::blank();
            song.master_scene = index + 1;
            song.validate().unwrap();
            initialize(&mut song);
            assert_eq!(song.video_layers[0].source, source);
            assert_eq!(song.master_scene, 0);
            let ctx = Context::default();
            let output = ctx.run(Default::default(), |ctx| {
                let p = ctx.layer_painter(LayerId::background());
                let r = Rect::from_min_size(Pos2::ZERO, vec2(640., 360.));
                let wave = [0.2; 256];
                if source == LayerSource::Glitch {
                    glitch::Glitch::default().paint(
                        &p,
                        r,
                        0.6,
                        0.3,
                        &wave,
                        VisualParams::default(),
                    );
                } else if source == LayerSource::Echo {
                    let mut trail = EchoTrail::default();
                    for i in 0..40 {
                        trail.paint(
                            &p,
                            r,
                            (i as f32 * 0.06, 1.),
                            0.6,
                            &wave,
                            VisualParams::default(),
                        );
                    }
                    assert_eq!(trail.frames.len(), 32);
                } else {
                    scene(
                        &p,
                        r,
                        (source, VisualParams::default(), 1., 2.),
                        1.,
                        0.6,
                        0.3,
                        &wave,
                    );
                }
            });
            assert!(
                !ctx.tessellate(output.shapes, output.pixels_per_point)
                    .is_empty()
            );
        }
    }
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
        song.master_scene = 3;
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
    fn paused_clip_is_graded_once_per_change() {
        let ctx = Context::default();
        let mut stage = Stage::default();
        let mut song = Song::blank();
        song.instruments[0].kind = Kind::Video;
        song.instruments[0].video = Some(Video {
            pixels: vec![80; library::video::FRAME].into(),
            ..Default::default()
        });
        song.add_video_layer(0);
        for (filter, expected) in [
            (VisualFilter::Off, Some(80)),
            (VisualFilter::Negative, Some(175)),
            (VisualFilter::Negative, None),
        ] {
            let grade = ColorGrade {
                filter,
                ..Default::default()
            };
            song.tracks[0].set_visual_params(
                LayerSource::Instrument,
                VisualParams {
                    grade,
                    ..Default::default()
                },
            );
            let output = ctx.run(Default::default(), |ctx| {
                let p = ctx.layer_painter(LayerId::background());
                Stage::paint_clip(
                    &mut stage.pictures[song.video_layers[0].track],
                    &p,
                    Rect::from_min_size(Pos2::ZERO, vec2(256., 144.)),
                    (&song, None),
                    (
                        &song.video_layers[0],
                        VisualParams {
                            grade,
                            ..Default::default()
                        },
                    ),
                    Some((0, 0)),
                    None,
                );
            });
            let uploaded = output.textures_delta.set.iter().find_map(|(_, delta)| {
                if let ImageData::Color(image) = &delta.image {
                    Some(image.pixels[0].r())
                } else {
                    None
                }
            });
            assert_eq!(uploaded, expected);
        }
    }

    #[test]
    fn camera_track_restores_without_pixels_and_updates_each_frame() {
        let mut song = Song::blank();
        camera::assign(&mut song, 2);
        let song: Song = serde_json::from_str(&serde_json::to_string(&song).unwrap()).unwrap();
        song.validate().unwrap();
        assert_eq!(song.instruments[2].camera, Some(CameraMode::Live));
        assert!(song.instruments[2].video.is_none());
        let layer = song.video_layers.iter().find(|l| l.track == 2).unwrap();
        assert_eq!(layer.source, LayerSource::Instrument);
        let mut stage = Stage::default();
        let ctx = Context::default();
        for red in [None, Some(40), Some(180), None] {
            stage.live = red.map(|v| Video {
                path: format!("camera:{v}"),
                pixels: vec![v; library::video::FRAME].into(),
                ..Default::default()
            });
            let output = ctx.run(RawInput::default(), |ctx| {
                Stage::paint_clip(
                    &mut stage.pictures[2],
                    &ctx.layer_painter(LayerId::background()),
                    Rect::from_min_size(Pos2::ZERO, vec2(256., 144.)),
                    (&song, stage.live.as_ref()),
                    (layer, VisualParams::default()),
                    Some((2, 0)),
                    None,
                );
            });
            assert_eq!(
                output
                    .shapes
                    .iter()
                    .any(|s| matches!(s.shape, Shape::Mesh(_))),
                red.is_some()
            );
            if let Some(expected) = red {
                assert!(output.textures_delta.set.iter().any(|(_, delta)| {
                    matches!(&delta.image, ImageData::Color(img) if img.pixels[0].r() == expected)
                }));
            }
        }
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
                    Stage::paint_clip(
                        &mut stage.pictures[song.video_layers[0].track],
                        &p,
                        Rect::from_min_size(Pos2::ZERO, size),
                        (&song, None),
                        (&song.video_layers[0], VisualParams::default()),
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
