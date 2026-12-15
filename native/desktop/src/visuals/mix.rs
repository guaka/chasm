use super::*;
use crate::mixer::{Control, Sweep, bar, text, toggle};

pub(super) fn visible(song: &Song, layer: &VideoLayer, solo: bool) -> bool {
    layer.opacity > 0. && !layer.mute && (!solo || layer.solo) && song.audible(layer.track)
}

fn source_menu(ui: &mut Ui, song: &Song, ch: usize, source: &mut Option<LayerSource>) {
    ui.selectable_value(source, None, "Off");
    if song.tracks[ch].picture.is_some() {
        ui.selectable_value(source, Some(LayerSource::Picture), "Picture");
    }
    if video_track(song, ch) {
        ui.selectable_value(
            source,
            Some(LayerSource::Instrument),
            if song.instruments[ch].camera.is_some() {
                "Camera"
            } else {
                "Track clip"
            },
        );
        for (id, instrument) in song.instruments.iter().enumerate() {
            if id != ch && instrument.kind == Kind::Video && instrument.video.is_some() {
                let clip = LayerSource::Clip(id);
                ui.selectable_value(source, Some(clip), source_name(clip, song));
            }
        }
    } else {
        for mode in GRAPHICS {
            ui.selectable_value(source, Some(mode), source_name(mode, song));
        }
    }
}

fn faders(ui: &mut Ui, widths: &[f32], layer: &mut VideoLayer, sweep: Option<Sweep>) -> bool {
    let mut size = layer.scale / 2.;
    let mut edit = bar(ui, widths[0], &mut layer.opacity, Control::Opacity, sweep);
    edit |= bar(ui, widths[1], &mut size, Control::Size, sweep);
    layer.scale = size * 2.;
    edit |= bar(
        ui,
        widths[2],
        &mut layer.center[0],
        Control::PositionX,
        sweep,
    );
    edit |= bar(
        ui,
        widths[3],
        &mut layer.center[1],
        Control::PositionY,
        sweep,
    );
    edit
}

impl App {
    pub(crate) fn stage(&mut self, ui: &mut Ui) {
        ui.ctx().request_repaint_after(Duration::from_millis(16));
        ui.horizontal(|ui| {
            ui.heading("Visual mixer");
            self.cast_controls(ui);
            ui.separator();
            if ui
                .button(if self.visuals.hide_layers {
                    "Show mixer"
                } else {
                    "Large preview"
                })
                .clicked()
            {
                self.visuals.hide_layers = !self.visuals.hide_layers;
            }
            if ui
                .button("Fullscreen")
                .on_hover_text(
                    "Double-click an object in fullscreen to change its look · Esc to exit",
                )
                .clicked()
            {
                self.enter_presentation(ui.ctx(), View::Visuals);
            }
            ui.spacing_mut().slider_width = 72.;
            let mut camera = self.song.camera_motion;
            let response = ui
                .add(Slider::new(&mut camera, 0.0..=1.).text("Camera"))
                .on_hover_text(
                    "Shared beat-synced dolly and parallax. Pinned layers stay in place.",
                );
            if response.drag_started() || (response.changed() && !response.dragged()) {
                self.remember();
            }
            if response.changed() {
                self.song.camera_motion = camera;
                self.dirty = true;
                self.revision += 1;
            }
            if self.visuals.hide_layers {
                return;
            }
            for (title, active, solo) in [
                (
                    "Unmute all",
                    self.song.video_layers.iter().any(|l| l.mute),
                    false,
                ),
                (
                    "Clear solos",
                    self.song.video_layers.iter().any(|l| l.solo),
                    true,
                ),
            ] {
                if ui.add_enabled(active, Button::new(title)).clicked() {
                    self.remember();
                    for layer in &mut self.song.video_layers {
                        if solo {
                            layer.solo = false;
                        } else {
                            layer.mute = false;
                        }
                    }
                    self.change();
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().slider_width = 72.;
                let mut gravity = self.song.gravity;
                let pull = ui
                    .add(Slider::new(&mut gravity, 0.0..=1.).text("Gravity"))
                    .on_hover_text(
                        "Pull glowing particles down as they travel. Zero removes the particles.",
                    );
                if pull.drag_started() || (pull.changed() && !pull.dragged()) {
                    self.remember();
                }
                if pull.changed() {
                    self.song.gravity = gravity;
                    self.dirty = true;
                    self.revision += 1;
                }
                let mut depth = self.song.scene_depth;
                let slider = ui.add(Slider::new(&mut depth, 0.0..=1.).text("3D depth"));
                if slider.drag_started() || (slider.changed() && !slider.dragged()) {
                    self.remember();
                }
                if slider.changed() {
                    self.song.scene_depth = depth;
                    self.dirty = true;
                    self.revision += 1;
                }
            });
        });
        ui.add_space(6.);
        if self.visuals.hide_layers {
            label(
                ui,
                "Click to ripple · Drag to pull · Shift-drag to move or resize the selected layer",
            );
            self.stage_canvas(ui, ui.available_rect_before_wrap(), false);
            return;
        }
        let height = ui.available_height();
        let width = ui.available_width() - 289.;
        let mut selected = self
            .visuals
            .selected
            .filter(|&ch| ch < self.song.tracks.len())
            .unwrap_or(self.cursor.ch);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(vec2(width, height), Layout::top_down(Align::Min), |ui| {
                self.visual_rows(ui, width, height, &mut selected);
            });
            self.visuals.selected = Some(selected);
            ui.vertical(|ui| {
                panel().show(ui, |ui| {
                    ui.set_width(252.);
                    ui.set_min_height(height - 26.);
                    self.with_preview(ui, false, |app, ui| {
                        ScrollArea::vertical()
                            .id_salt(("visual rack", selected))
                            .show(ui, |ui| app.visual_rack(ui, selected));
                    });
                });
            });
        });
    }

    fn visual_rows(&mut self, ui: &mut Ui, width: f32, height: f32, selected: &mut usize) {
        ui.spacing_mut().item_spacing = vec2(5., 3.);
        let flex = width - 307.;
        let widths = [
            106.,
            57.,
            96.,
            flex * 0.31,
            flex * 0.25,
            flex * 0.22,
            flex * 0.22,
        ];
        ui.horizontal(|ui| {
            for (title, w) in ["TRACK", "M   S", "SOURCE", "OPACITY", "SIZE", "X", "Y"]
                .into_iter()
                .zip(widths)
            {
                let (r, _) = ui.allocate_exact_size(vec2(w, 24.), Sense::hover());
                text(ui, r.center(), title, MUTED);
            }
        });
        let h = ((height - 48.) / self.song.tracks.len() as f32 - 3.).clamp(29., 42.);
        let solo = self.song.video_layers.iter().any(|l| l.solo);
        let mut layers = self.song.video_layers.clone();
        let mut changed = false;
        let mut source_change = None;
        ScrollArea::vertical()
            .id_salt("visual tracks")
            .show(ui, |ui| {
                let sweep = Sweep::read(ui);
                for (ch, track) in self.song.tracks.iter().enumerate() {
                    let layer = layers.iter_mut().find(|l| l.track == ch);
                    let current = layer.as_ref().map(|l| l.source);
                    let mut source = current;
                    let active = *selected == ch;
                    let rect = Rect::from_min_size(ui.next_widget_position(), vec2(width - 12., h));
                    let bg = if active {
                        Color32::from_rgb(41, 57, 51)
                    } else if ch % 2 == 0 {
                        PANEL
                    } else {
                        Color32::from_rgb(20, 24, 31)
                    };
                    ui.painter().rect_filled(rect, 4., bg);
                    self.picture_drop.track(ui, ch, rect);
                    let mut edited = false;
                    ui.push_id(ch, |ui| {
                        ui.horizontal(|ui| {
                            ui.set_height(h);
                            let color = if active {
                                LIME
                            } else if layer.as_ref().is_some_and(|l| visible(&self.song, l, solo)) {
                                Color32::WHITE
                            } else {
                                MUTED
                            };
                            let name = format!("{ch:02X}  {}", track.name);
                            if ui
                                .add_sized(
                                    [widths[0], 24.],
                                    Button::new(RichText::new(&name).color(color))
                                        .frame(false)
                                        .truncate(),
                                )
                                .on_hover_text(&name)
                                .clicked()
                            {
                                *selected = ch;
                            }
                            let mut layer = layer;
                            if let Some(l) = layer.as_deref_mut() {
                                edited |= toggle(ui, "M", &mut l.mute, PEACH, "Mute picture only");
                                edited |= toggle(ui, "S", &mut l.solo, LIME, "Solo picture only");
                            } else {
                                if ui
                                    .add_sized([widths[1], 24.], Button::new("+"))
                                    .on_hover_text("Enable this track’s visual layer")
                                    .clicked()
                                {
                                    source = Some(if self.song.tracks[ch].picture.is_some() {
                                        LayerSource::Picture
                                    } else if video_track(&self.song, ch) {
                                        LayerSource::Instrument
                                    } else {
                                        LayerSource::Orbit
                                    });
                                }
                            }
                            let title = current.map_or_else(
                                || "Off".into(),
                                |s| {
                                    if s == LayerSource::Instrument
                                        && self.song.instruments[ch].camera.is_some()
                                    {
                                        "Camera".into()
                                    } else {
                                        source_name(s, &self.song)
                                    }
                                },
                            );
                            ComboBox::from_id_salt("source")
                                .width(widths[2])
                                .truncate()
                                .selected_text(title)
                                .show_ui(ui, |ui| source_menu(ui, &self.song, ch, &mut source));
                            if source != current {
                                source_change = Some((ch, source));
                                *selected = ch;
                            }
                            if let Some(layer) = layer {
                                edited |= faders(ui, &widths[3..], layer, sweep);
                            } else {
                                for w in &widths[3..] {
                                    let (rail, _) =
                                        ui.allocate_exact_size(vec2(*w, 24.), Sense::hover());
                                    ui.painter().hline(
                                        rail.x_range(),
                                        rail.center().y,
                                        Stroke::new(1_f32, Color32::from_rgb(43, 50, 62)),
                                    );
                                }
                            }
                        })
                    });
                    if edited {
                        changed = true;
                        if sweep.is_none_or(|s| rect.y_range().contains(s.to.y)) {
                            *selected = ch;
                        }
                    }
                }
                if (changed && sweep.is_none()) || sweep.is_some_and(|s| s.started) {
                    self.remember();
                }
            });
        if changed {
            self.song.video_layers = layers;
            self.dirty = true;
            self.revision += 1;
        }
        if let Some((ch, source)) = source_change {
            self.remember();
            set_graphics(&mut self.song, ch, source);
            self.change();
        }
    }

    pub(crate) fn randomize_visuals(&mut self, ctx: &Context, ch: usize, all: bool) {
        if let Some(cast) = &mut self.cast {
            cast.randomized((!all).then_some(ch));
        }
        self.visuals.start_fade(
            &self.song,
            (!all).then_some(ch),
            ctx.input(|i| i.time),
            self.player.visual_beats(),
            self.player.position().is_some(),
        );
        self.remember();
        if self.presentation.is_some() && !all {
            randomize::in_place(&mut self.song, ch, &mut fastrand::Rng::new());
        } else {
            randomize::apply(&mut self.song, ch, all, &mut fastrand::Rng::new());
        }
        self.change();
    }

    fn visual_rack(&mut self, ui: &mut Ui, ch: usize) {
        ui.colored_label(LIME, format!("{ch:02X}  {}", self.song.tracks[ch].name));
        ui.horizontal(|ui| {
            ui.spacing_mut().button_padding = vec2(6., 4.);
            for (name, all, hint) in [
                (
                    "Randomize",
                    false,
                    "New look for this track. Adds a layer if it is off.",
                ),
                (
                    "Randomize all",
                    true,
                    "Add layers for tracks with notes in the song order and remix all layers. Keep clips, mutes and solos.",
                ),
            ] {
                if ui.button(name).on_hover_text(hint).clicked() {
                    self.randomize_visuals(ui.ctx(), ch, all);
                }
            }
        });
        if !self.song.audible(ch) {
            label(ui, "Hidden by audio mute or solo");
        }
        self.picture_controls(ui, ch);
        if video_track(&self.song, ch) && ui.button("Choose clip  F9").clicked() {
            self.browser_target = Some(ch);
            self.view = View::Video;
        }
        if let Some(index) = self.song.video_layers.iter().position(|l| l.track == ch) {
            let count = self.song.video_layers.len();
            ui.horizontal(|ui| {
                label(ui, format!("Layer {} / {count}", index + 1));
                for (title, next) in [("↑", index + 1), ("↓", index.wrapping_sub(1))] {
                    if ui
                        .add_enabled(next < count, Button::new(title))
                        .on_hover_text(if next == index + 1 {
                            "Bring forward"
                        } else {
                            "Send backward"
                        })
                        .clicked()
                    {
                        self.remember();
                        self.song.video_layers.swap(index, next);
                        self.change();
                    }
                }
                if ui.small_button("Center").clicked() {
                    self.remember();
                    self.song.video_layers[index].center = [0.5; 2];
                    self.change();
                }
            });
            let mut pinned = self.song.video_layers[index].pinned;
            if ui.checkbox(&mut pinned,"Pin position").on_hover_text("Keep the layer in place while the music animates its shape. Dragging pins it here.").changed() {
                self.remember();
                self.song.video_layers[index].pinned=pinned;
                self.change();
            }
            ui.separator();
        } else {
            label(ui, "Choose a source in this row to add a layer.");
        }
        self.track_graphics(ui, ch);
        self.visuals.selected = Some(ch);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn picture_mute_and_solo_leave_audio_alone() {
        let mut song = Song::blank();
        song.add_video_layer(0);
        song.add_video_layer(1);
        song.video_layers[0].solo = true;
        assert!(visible(&song, &song.video_layers[0], true));
        assert!(!visible(&song, &song.video_layers[1], true));
        song.video_layers[0].mute = true;
        assert!(!visible(&song, &song.video_layers[0], true));
        assert!(song.audible(0) && song.audible(1));
        song.tracks[1].mute = true;
        assert!(!visible(&song, &song.video_layers[1], false));
    }

    #[test]
    fn sweep_visual_opacity_preserves_other_settings() {
        let mut song = Song::blank();
        for ch in 0..3 {
            song.add_video_layer(ch);
        }
        let ctx = egui::Context::default();
        let mut frame = |events| {
            let _ = ctx.run(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                        ui.spacing_mut().item_spacing = vec2(4., 6.);
                        let sweep = Sweep::read(ui);
                        for l in &mut song.video_layers {
                            ui.horizontal(|ui| {
                                faders(ui, &[100.; 4], l, sweep);
                            });
                        }
                    });
                },
            );
        };
        let start = pos2(20., 12.);
        let end = pos2(80., 72.);
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(vec![]);
        frame(vec![Event::PointerMoved(start), button(start, true)]);
        frame(vec![Event::PointerMoved(end)]);
        frame(vec![button(end, false)]);
        for (layer, expected) in song.video_layers.iter().zip([0.2, 0.5, 0.8]) {
            assert_eq!(layer.opacity, expected);
            assert_eq!(layer.scale, 1.);
            assert_eq!(layer.center, [0.5; 2]);
        }
        song.validate().unwrap();
    }
}
