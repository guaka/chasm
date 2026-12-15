use super::*;
fn slider(ui: &mut Ui, name: &str, x: &mut f32, max: f32) -> bool {
    ui.add(Slider::new(x, 0.0..=max).text(name).max_decimals(3))
        .changed()
}
fn envelope(
    ui: &mut Ui,
    color: Color32,
    attack: &mut f32,
    decay: &mut f32,
    sustain: &mut f32,
    release: &mut f32,
) -> bool {
    let mut edit = false;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width() - 2., 55.), Sense::hover());
    let width = rect.width() / (*attack + *decay + 0.5 + *release);
    let h = rect.height() - 6.;
    let p = rect.left_bottom() - vec2(0., 3.);
    let points = vec![
        p,
        p + vec2(*attack * width, -h),
        p + vec2((*attack + *decay) * width, -*sustain * h),
        p + vec2(rect.width() - *release * width, -*sustain * h),
        p + vec2(rect.width(), 0.),
    ];
    ui.painter().rect_filled(rect, 3., INK);
    ui.painter()
        .add(Shape::line(points, Stroke::new(1.7_f32, color)));
    edit |= slider(ui, "Attack s", attack, 3.);
    edit |= slider(ui, "Decay s", decay, 3.);
    edit |= slider(ui, "Sustain", sustain, 1.);
    edit |= slider(ui, "Release s", release, 5.);

    edit
}
impl App {
    pub fn inspector(&mut self, ui: &mut Ui) {
        ui.spacing_mut().slider_width = 117.;
        ui.horizontal(|ui| {
            label(ui, "INSTRUMENT");
            if ui.small_button("−").clicked() {
                self.instrument = self.instrument.saturating_sub(1);
            }
            if ui.small_button("+").clicked() {
                self.instrument = (self.instrument + 1).min(self.song.instruments.len() - 1);
            }
            if ui.small_button("▶ Test").clicked() {
                self.player.preview_note(
                    self.instrument,
                    if matches!(
                        self.song.instruments[self.instrument].kind,
                        Kind::Kick | Kind::Snare | Kind::Hat | Kind::Clap
                    ) {
                        36
                    } else {
                        60
                    },
                );
            }
        });
        ComboBox::from_id_salt("instrument")
            .width(ui.available_width() - 2.)
            .selected_text(format!(
                "{:02X}   {}",
                self.instrument, self.song.instruments[self.instrument].name
            ))
            .show_ui(ui, |ui| {
                for (j, i) in self.song.instruments.iter().enumerate() {
                    ui.selectable_value(&mut self.instrument, j, format!("{j:02X}  {}", i.name));
                }
            });
        let i = &mut self.song.instruments[self.instrument];
        let old_kind = i.kind;
        ui.horizontal(|ui| {
            label(ui, "Engine");
            ComboBox::from_id_salt("kind")
                .width(146.)
                .selected_text(format!("{:?}", i.kind))
                .show_ui(ui, |ui| {
                    for k in [
                        Kind::Analog,
                        Kind::Acid,
                        Kind::Sampler,
                        Kind::Kick,
                        Kind::Snare,
                        Kind::Hat,
                        Kind::Clap,
                        Kind::Midi,
                    ] {
                        ui.selectable_value(&mut i.kind, k, format!("{k:?}"));
                    }
                });
        });
        let mut edit = old_kind != i.kind;
        if edit {
            let previous = std::mem::replace(i, Instrument::preset(i.kind));
            i.channel = previous.channel;
            i.sample = previous.sample;
            i.device = previous.device;
            i.program = previous.program;
        }
        ui.horizontal(|ui| {
            label(ui, "Name");
            edit |= ui
                .add(
                    TextEdit::singleline(&mut i.name)
                        .char_limit(24)
                        .desired_width(168.),
                )
                .changed();
        });
        ui.separator();
        if i.kind == Kind::Midi {
            label(ui, "MIDI OUTPUT");
            ComboBox::from_id_salt("port")
                .width(ui.available_width() - 4.)
                .selected_text(if i.device.is_empty() {
                    "Disconnected"
                } else {
                    &i.device
                })
                .show_ui(ui, |ui| {
                    edit |= ui
                        .selectable_value(&mut i.device, String::new(), "Disconnected")
                        .changed();
                    for port in &self.devices {
                        edit |= ui
                            .selectable_value(&mut i.device, port.clone(), port)
                            .changed();
                    }
                });
            if ui.button("Refresh outputs").clicked() {
                self.devices = midi::devices();
            }
            let mut ch = i.channel + 1;
            if ui
                .add(Slider::new(&mut ch, 1..=16).text("Channel"))
                .changed()
            {
                i.channel = ch - 1;
                edit = true;
            }
            let mut program = i.program < 128;
            if ui.checkbox(&mut program, "Send program").changed() {
                i.program = if program { 0 } else { 128 };
                edit = true;
            }
            if program {
                edit |= ui
                    .add(Slider::new(&mut i.program, 0..=127).text("Program"))
                    .changed();
            }
            edit |= ui
                .checkbox(&mut self.song.midi_clock, "Send clock to MIDI outputs")
                .changed();
            label(
                ui,
                "FX 80–FF selects CC 0–127. Set VV to the controller value.",
            );
        } else {
            label(ui, "VOICE");
            edit |= ui
                .add(
                    Slider::new(&mut i.pitch, -24.0..=24.)
                        .text("Pitch")
                        .step_by(1.),
                )
                .changed();
            match i.kind {
                Kind::Analog | Kind::Acid => {
                    edit |= ui
                        .add(
                            Slider::new(&mut i.cutoff, 20.0..=20000.)
                                .logarithmic(true)
                                .text("Cutoff")
                                .suffix(" Hz"),
                        )
                        .changed();
                    edit |= slider(ui, "Resonance", &mut i.resonance, 1.);
                    if i.kind == Kind::Analog {
                        edit |= slider(ui, "Detune ¢", &mut i.detune, 100.);
                        edit |= slider(ui, "LFO", &mut i.lfo, 1.);
                    }
                }
                Kind::Sampler => {
                    if let Some(s) = &i.sample {
                        ui.colored_label(AQUA, &s.title);
                        label(
                            ui,
                            format!("{} Hz  /  {}  /  {}", s.rate, s.format, s.license),
                        );
                    }
                    if ui.button("Browse samples   F4").clicked() {
                        self.view = View::Samples;
                    }
                    edit |= slider(ui, "Start", &mut i.start, (i.end - 0.001).max(0.));
                    edit |= ui
                        .add(Slider::new(&mut i.end, (i.start + 0.001).min(1.)..=1.).text("End"))
                        .changed();
                    ui.horizontal(|ui| {
                        edit |= ui.checkbox(&mut i.looping, "Loop").changed();
                        edit |= ui.checkbox(&mut i.reverse, "Reverse").changed();
                    });
                }
                _ => {
                    label(ui, "Percussion voices are tuned to C-2.");
                }
            }
            if matches!(i.kind, Kind::Analog | Kind::Acid | Kind::Sampler) {
                ui.separator();
                if matches!(i.kind, Kind::Analog | Kind::Acid) {
                    label(ui, "FILTER ENVELOPE");
                    let e = &mut i.filter_env;
                    edit|=ui.add(Slider::new(&mut e.depth,-6.0..=6.).text("Depth").suffix(" oct").step_by(0.05)).on_hover_text("Positive opens the filter, negative closes it. Zero bypasses this envelope.").changed();
                    edit |= envelope(
                        ui,
                        PEACH,
                        &mut e.attack,
                        &mut e.decay,
                        &mut e.sustain,
                        &mut e.release,
                    );
                    ui.separator();
                }
                label(ui, "AMP ENVELOPE");
                edit |= envelope(
                    ui,
                    AQUA,
                    &mut i.attack,
                    &mut i.decay,
                    &mut i.sustain,
                    &mut i.release,
                );
            }
        }
        ui.separator();
        label(ui, "INSTRUMENT BANK");
        for (n, item) in self.song.instruments.iter().enumerate() {
            let color = if n == self.instrument { LIME } else { MUTED };
            if ui
                .selectable_label(
                    n == self.instrument,
                    RichText::new(format!("{n:02X}  {}", item.name)).color(color),
                )
                .clicked()
            {
                self.instrument = n;
            }
        }
        if edit {
            self.change();
        }
    }

    pub fn mixer(&mut self, ui: &mut Ui) {
        let mut changed = false;
        ui.horizontal(|ui| {
            label(ui, "MASTER");
            changed |= slider(ui, "", &mut self.song.master, 1.);
            ui.separator();
            ui.colored_label(AQUA, "A   Delay");
            ui.colored_label(PEACH, "B   Reverb");
            label(ui, "Stereo output  /  limiter");
        });
        ui.separator();
        ScrollArea::both().show(ui, |ui| {
            ui.horizontal_top(|ui| {
                for (n, t) in self.song.tracks.iter_mut().enumerate() {
                    panel().show(ui, |ui| {
                        ui.set_width(178.);
                        ui.spacing_mut().slider_width = 100.;
                        ui.push_id(n, |ui| {
                            ui.horizontal(|ui| {
                                ui.colored_label(LIME, format!("{n:02X}"));
                                changed |= ui
                                    .add(
                                        TextEdit::singleline(&mut t.name)
                                            .char_limit(16)
                                            .desired_width(120.),
                                    )
                                    .changed();
                            });
                            ui.horizontal(|ui| {
                                changed |= ui.toggle_value(&mut t.mute, "Mute").changed();
                                changed |= ui.toggle_value(&mut t.solo, "Solo").changed();
                            });
                            ui.separator();
                            label(ui, "VOLUME");
                            changed |= slider(ui, "", &mut t.volume, 1.);
                            label(ui, "PAN");
                            changed |= ui.add(Slider::new(&mut t.pan, -1.0..=1.)).changed();
                            ui.separator();
                            label(ui, "SENDS");
                            changed |= slider(ui, "A", &mut t.sends[0], 1.);
                            changed |= slider(ui, "B", &mut t.sends[1], 1.);
                            ui.separator();
                            label(ui, "INSERT CHAIN");
                            let mut remove = None;
                            for (slot, e) in t.effects.iter_mut().enumerate() {
                                ui.horizontal(|ui| {
                                    ComboBox::from_id_salt(slot)
                                        .selected_text(format!("{:?}", e.kind))
                                        .show_ui(ui, |ui| {
                                            for fx in [
                                                FxKind::Delay,
                                                FxKind::Reverb,
                                                FxKind::Filter,
                                                FxKind::Chorus,
                                                FxKind::Distortion,
                                            ] {
                                                changed |= ui
                                                    .selectable_value(
                                                        &mut e.kind,
                                                        fx,
                                                        format!("{fx:?}"),
                                                    )
                                                    .changed();
                                            }
                                        });
                                    if ui.small_button("×").clicked() {
                                        remove = Some(slot);
                                    }
                                });
                                changed |= slider(ui, "", &mut e.amount, 1.);
                            }
                            if let Some(j) = remove {
                                t.effects.remove(j);
                                changed = true;
                            }
                            if t.effects.len() < 4 && ui.button("+ Insert").clicked() {
                                t.effects.push(Effect {
                                    kind: FxKind::Delay,
                                    amount: 0.25,
                                });
                                changed = true;
                            }
                        });
                    });
                }
            });
        });
        if changed {
            self.change();
        }
    }

    pub fn order(&mut self, ui: &mut Ui) {
        let mut change = false;
        ui.horizontal_wrapped(|ui| {
            label(ui, "PATTERNS");
            if self.song.patterns.len() < 256 {
                for (name, duplicate) in [("+ Empty", false), ("+ Duplicate", true)] {
                    if ui.button(name).clicked() {
                        self.remember();
                        let p = self.song.patterns[self.pattern].clone();
                        self.song.patterns.push(if duplicate {
                            p
                        } else {
                            Pattern::new(p.rows.len(), self.song.tracks.len())
                        });
                        self.pattern = self.song.patterns.len() - 1;
                        self.cursor = Cursor::default();
                        self.follow = false;
                        change = true;
                    }
                }
            }
            if ui.button("Edit selected").clicked() {
                self.view = View::Pattern;
            }
            if self.song.order.len() < 4096 && accent(ui, "Append to order") {
                self.remember();
                self.song.order.push(self.pattern);
                change = true;
            }
        });
        ScrollArea::horizontal()
            .id_salt("all-patterns")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (n, p) in self.song.patterns.iter().enumerate() {
                        if ui
                            .selectable_label(
                                n == self.pattern,
                                format!("{n:02X} · {} rows", p.rows.len()),
                            )
                            .clicked()
                        {
                            self.pattern = n;
                            self.cursor = Cursor::default();
                            self.follow = false;
                        }
                    }
                })
            });
        ui.separator();
        label(
            ui,
            "SONG ORDER    /    Select a pattern for each position or repeat it",
        );
        ScrollArea::vertical().show(ui, |ui| {
            let mut action = None;
            for (n, &p) in self.song.order.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.colored_label(AQUA, format!("{n:03X}"));
                    ComboBox::from_id_salt(("order", n))
                        .selected_text(format!("Pattern {p:02X}"))
                        .show_ui(ui, |ui| {
                            for j in 0..self.song.patterns.len() {
                                if ui
                                    .selectable_label(p == j, format!("Pattern {j:02X}"))
                                    .clicked()
                                {
                                    action = Some((n, j, "set"));
                                }
                            }
                        });
                    for (name, enabled) in [
                        ("↑", n > 0),
                        ("↓", n + 1 < self.song.order.len()),
                        ("Repeat", self.song.order.len() < 4096),
                        ("Remove", self.song.order.len() > 1),
                    ] {
                        if ui.add_enabled(enabled, Button::new(name)).clicked() {
                            action = Some((n, p, name));
                        }
                    }
                });
            }
            if let Some((n, p, op)) = action {
                self.remember();
                let order = &mut self.song.order;
                match op {
                    "↑" => order.swap(n, n - 1),
                    "↓" => order.swap(n, n + 1),
                    "Repeat" => order.insert(n, p),
                    "Remove" => {
                        order.remove(n);
                    }
                    _ => order[n] = p,
                }
                change = true;
            }
        });
        if change {
            self.change();
        }
    }
}

pub fn help(ui: &mut Ui) {
    ScrollArea::vertical().show(ui, |ui| {
        ui.heading("Keyboard & automation");
        ui.add_space(12.);
        Grid::new("reference").spacing([32.,12.]).striped(true).show(ui,|ui|{
 for (key,info) in [
 ("Space / F5 / F8","Toggle playback / restart / stop and silence"),
 ("Z S X D C V G B H N J M","Chromatic notes from C in the selected octave"),
 ("Q 2 W 3 E R 5 T 6 Y 7 U","One octave higher. Use I through ] for the next octave."),
 ("Hold a note","Keep entering it by STEP. Undo restores the whole run."),
 (".   /   ;   /   Delete","Clear only the note / enter note off / clear selected cells"),
 ("/   and   *","Lower and raise the octave"),
 ("Arrows / Tab / Shift+Tab","Move by field or track. Shift + arrows selects a rectangle."),
 ("Home / End / Page Up / Page Down","Pattern start / end / jump 16 rows"),
 ("Cmd/Ctrl + C X V Z","Copy, cut, paste and undo tracker edits"),
 ("IN   VL   FX   VV","Enter two hex digits for instrument, velocity, effect and value"),
 ("01–04","Set insert wet amount in slots 1–4 (00–FF)"),
 ("05 / 06","Acid slide / accent"),
 ("07 / 08","Set delay / reverb send (00–FF)"),
 ("80–FF","MIDI controller number + 80 hex. Value 00–7F."),
 ("F4   Samples","Preview, then load into the selected instrument. Root note C-4."),
 ("F6   Order","Create patterns and arrange repeats. Select Song for playback."),
 ("WAV","Render the complete order with a two-second tail. External MIDI is excluded."),
 ]{ui.colored_label(AQUA,key);ui.label(info);ui.end_row();}
 });
    });
}
