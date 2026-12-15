use super::*;

fn name(kind: Kind, drum: Drum) -> &'static str {
    match (kind, drum) {
        (Kind::Kit808, Drum::Crash) => "Cymbal",
        _ => drum.label(),
    }
}

fn selection(sound: usize) -> Id {
    Id::new(("selected kit note", sound))
}

pub(super) fn selected(ui: &Ui, sound: usize, kind: Kind) -> u8 {
    let n = ui
        .data(|d| d.get_temp::<u8>(selection(sound)))
        .unwrap_or(36);
    if kind.drum_map().iter().any(|&(key, _)| key == n) {
        n
    } else {
        36
    }
}

impl App {
    pub(super) fn kit_inspector(&mut self, ui: &mut Ui, track: usize, sound: usize) -> bool {
        let inst = &self.song.instruments[sound];
        let kind = inst.kind;
        let mut note = selected(ui, sound, kind);
        let mut solo = inst.drum_solo;
        let mut level = self.song.tracks[track].volume;
        let mut pitch = inst.pitch;
        let mut decay = inst.decay;
        let mut tone = inst.brightness;
        let mut drive = inst.drive;
        ui.spacing_mut().slider_width = 98.;
        ui.add(Slider::new(&mut level, 0.0..=1.).text("Kit volume"));
        ui.collapsing("Whole kit", |ui| {
            ui.add(
                Slider::new(&mut pitch, -48.0..=48.)
                    .step_by(1.)
                    .text("Pitch"),
            );
            ui.add(Slider::new(&mut decay, 0.25..=2.).text("Decay").suffix("×"));
            slider(ui, "Tone", &mut tone, 1.);
            slider(ui, "Drive", &mut drive, 1.);
        });
        ui.horizontal(|ui| {
            label(ui, "DRUMS");
            if let Some(piece) = solo
                && ui
                    .small_button(format!("Clear solo · {}", name(kind, piece)))
                    .clicked()
            {
                solo = None;
            }
        });
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing = vec2(4., 3.);
            ui.spacing_mut().button_padding = vec2(3., 1.);
            let width = (ui.available_width() - 4.) / 2.;
            for pair in kind.drum_map().chunks(2) {
                ui.horizontal(|ui| {
                    for &(key, piece) in pair {
                        let muted = inst.drum_params(piece).mute;
                        let color = if muted {
                            PEACH
                        } else if solo == Some(piece) {
                            LIME
                        } else if solo.is_some() {
                            MUTED
                        } else {
                            Color32::WHITE
                        };
                        let caption =
                            format!("{} {}", editor::note_name(Some(key)), name(kind, piece));
                        let button =
                            Button::new(RichText::new(caption).monospace().size(12.).color(color))
                                .selected(note == key)
                                .truncate();
                        if ui
                            .add_sized([width, 22.], button)
                            .on_hover_text(format!(
                                "MIDI {key} · Select and play {}{}",
                                name(kind, piece),
                                if muted { " (muted)" } else { "" }
                            ))
                            .clicked()
                        {
                            note = key;
                            ui.data_mut(|d| d.insert_temp(selection(sound), key));
                            self.player.preview_note(sound, key);
                        }
                    }
                });
            }
        });
        let drum = kind.mapped_drum(note).expect("kit note");
        let before = inst.drum_params(drum);
        let mut params = before;
        let factory = DrumParams::preset(kind, drum);
        ui.separator();
        ui.horizontal(|ui| {
            ui.colored_label(
                AQUA,
                format!(
                    "{} · {} · {}",
                    note,
                    editor::note_name(Some(note)),
                    name(kind, drum)
                ),
            );
            if ui
                .small_button("Reset")
                .on_hover_text("Reset this drum only")
                .clicked()
            {
                params = factory;
                if solo == Some(drum) {
                    solo = None;
                }
            }
        });
        ui.horizontal(|ui| {
            ui.toggle_value(&mut params.mute, "Mute");
            if ui.selectable_label(solo == Some(drum), "Solo").clicked() {
                solo = (solo != Some(drum)).then_some(drum);
            }
            if ui.small_button("▶ Play").clicked() {
                self.player.preview_note(sound, note);
            }
        });
        ui.push_id((sound, note), |ui| {
            ui.add(
                Slider::new(&mut params.volume, 0.0..=2.)
                    .text("Volume")
                    .suffix("×"),
            )
            .on_hover_text("1× is the original level");
            ui.add(Slider::new(&mut params.pan, -1.0..=1.).text("Pan"))
                .on_hover_text("−1 left · 0 center · +1 right");
            ui.add(
                Slider::new(&mut params.pitch, -48.0..=48.)
                    .step_by(1.)
                    .text("Pitch"),
            );
            ui.add(
                Slider::new(&mut params.decay, 0.035..=4.)
                    .logarithmic(true)
                    .suffix(" s")
                    .text("Decay"),
            );
            slider(ui, "Tone", &mut params.tone, 1.);
            slider(ui, "Drive", &mut params.drive, 1.);
            slider(ui, "Delay A", &mut params.sends[0], 1.);
            slider(ui, "Reverb B", &mut params.sends[1], 1.);
        });
        let gesture = ui.id().with(("kit drag", sound));
        let dragging = ui.ctx().dragged_id();
        if dragging.is_none() {
            ui.data_mut(|d| d.remove::<Id>(gesture));
        }
        if params == before
            && solo == inst.drum_solo
            && level == self.song.tracks[track].volume
            && (pitch, decay, tone, drive) == (inst.pitch, inst.decay, inst.brightness, inst.drive)
        {
            return false;
        }
        if dragging.is_none() || dragging != ui.data(|d| d.get_temp::<Id>(gesture)) {
            self.remember();
            if let Some(id) = dragging {
                ui.data_mut(|d| d.insert_temp(gesture, id));
            }
        }
        self.song.tracks[track].volume = level;
        let inst = &mut self.song.instruments[sound];
        (inst.pitch, inst.decay, inst.brightness, inst.drive) = (pitch, decay, tone, drive);
        inst.drum_solo = solo;
        if params == factory {
            inst.drums.remove(&drum);
        } else {
            inst.drums.insert(drum, params);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Opens the default audio device"]
    fn kit_inspector_select_mute_reset_and_undo() {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        for kind in [Kind::Kit808, Kind::Kit909] {
            let mut song = Song::blank();
            song.instruments[0] = Instrument::preset(kind);
            app.replace(song, None);
            let frame = |app: &mut App, events| {
                ctx.run(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(286., 1100.))),
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        CentralPanel::default().show(ctx, |ui| app.inspector(ui));
                    },
                )
            };
            let click = |app: &mut App, text: &str| {
                let pos = frame(app, vec![])
                    .shapes
                    .into_iter()
                    .find_map(|s| match s.shape {
                        epaint::Shape::Text(t) if t.galley.text() == text => {
                            Some(t.pos + vec2(3., 3.))
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("missing {text}"));
                for pressed in [true, false] {
                    frame(
                        app,
                        vec![
                            Event::PointerMoved(pos),
                            Event::PointerButton {
                                pos,
                                button: PointerButton::Primary,
                                pressed,
                                modifiers: Modifiers::NONE,
                            },
                        ],
                    );
                }
            };
            click(&mut app, "D-2 Snare");
            assert!(app.undo.is_empty());
            click(&mut app, "Mute");
            assert!(app.song.instruments[0].drum_params(Drum::Snare).mute);
            assert!(!app.song.instruments[0].drum_params(Drum::Kick).mute);
            click(&mut app, "Reset");
            assert!(app.song.instruments[0].drums.is_empty());
            app.undo();
            assert!(app.song.instruments[0].drum_params(Drum::Snare).mute);
        }
    }
}
