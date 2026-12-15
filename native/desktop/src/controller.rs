//! MIDI controller surface. The audio thread only receives routing snapshots.
use super::*;
use crate::input::{Bank, Learn, Mode};
use std::time::Instant;

const NOTES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];
const KIT: [&str; 8] = [
    "Kick", "Snare", "Hat", "Clap", "Bass", "Synth", "Sampler", "Video",
];

#[derive(Clone, Copy, PartialEq, Debug)]
struct Target {
    bank: Bank,
    index: usize,
    track: usize,
    kind: Kind,
    source: Option<LayerSource>,
}

#[derive(Default)]
pub(super) struct KnobState {
    // The target and its expected value must still match for a crossing to count.
    pickup: [Option<(Target, u8, u8)>; 8],
    gesture: Option<(Target, u64, Instant)>,
}

impl KnobState {
    fn picked_up(&mut self, target: Target, current: u8, raw: u8) -> bool {
        let last = &mut self.pickup[target.index];
        let captured = current.abs_diff(raw) <= 1
            || last.is_some_and(|(key, expected, prev)| {
                key == target
                    && expected == current
                    && (prev.min(raw)..=prev.max(raw)).contains(&current)
            });
        *last = Some((target, current, if captured { current } else { raw }));
        captured
    }

    fn continuing(&self, target: Target, revision: u64) -> bool {
        self.gesture.is_some_and(|(key, rev, when)| {
            key == target && revision == rev && when.elapsed() < Duration::from_millis(550)
        })
    }
}

struct Readout {
    title: &'static str,
    position: u8,
    changed: bool,
}

impl Target {
    fn new(song: &Song, bank: Bank, index: usize, selected: usize) -> Option<Self> {
        if index >= 8 {
            return None;
        }
        let track = if bank == Bank::Levels {
            song.kit_track(index)?
        } else {
            selected
        };
        let kind = song.instruments.get(track)?.kind;
        let source = if bank == Bank::Visuals {
            song.video_layers
                .iter()
                .find(|l| l.track == track)
                .map(|l| l.source)
        } else {
            None
        };
        Some(Self {
            bank,
            index,
            track,
            kind,
            source,
        })
    }

    // Reading and applying use exactly the same range and taper. A dry run lets us
    // skip redundant undo snapshots, including adjacent CCs on a semitone step.
    fn parameter(self, song: &mut Song, value: Option<u8>, apply: bool) -> Option<Readout> {
        let k = self.index;
        let drum = self.kind.percussion();
        let melodic = self.bank == Bank::Sound && !drum;
        let logarithmic = melodic && k == 0;
        let envelope_time = melodic && matches!(k, 4 | 5 | 7);
        let semitones = self.bank == Bank::Sound && k == if drum { 0 } else { 3 };
        let control = |title: &'static str, field: &mut f32, min: f32, max: f32| {
            let taper = |x: f32| {
                if logarithmic {
                    (x.max(min) / min).ln() / (max / min).ln()
                } else if envelope_time {
                    (x / max).sqrt()
                } else {
                    (x - min) / (max - min)
                }
            };
            let mut changed = false;
            if let Some(raw) = value {
                let t = f32::from(raw) / 127.;
                let mut next = if logarithmic {
                    min * (max / min).powf(t)
                } else if envelope_time {
                    max * t * t
                } else {
                    min + (max - min) * t
                };
                if min == -max && (63..=64).contains(&raw) {
                    next = 0.;
                }
                if semitones {
                    next = next.round();
                }
                changed = *field != next;
                if apply {
                    *field = next;
                }
            }
            Readout {
                title,
                position: (taper(*field).clamp(0., 1.) * 127.).round() as u8,
                changed,
            }
        };
        let unit = |name, field: &mut f32| control(name, field, 0., 1.);
        let track = song.tracks.get_mut(self.track)?;
        Some(match self.bank {
            Bank::Levels => unit(KIT[k], &mut track.volume),
            Bank::Visuals if k == 7 => unit("Depth", &mut song.scene_depth),
            Bank::Visuals => {
                let layer = song
                    .video_layers
                    .iter_mut()
                    .find(|l| l.track == self.track)?;
                match k {
                    0 => unit("Opacity", &mut layer.opacity),
                    1 => control("Size", &mut layer.scale, 0.1, 2.),
                    2 => unit("X", &mut layer.center[0]),
                    3 => unit("Y", &mut layer.center[1]),
                    _ => visual_control(track, self.source?, k, apply, control),
                }
            }
            Bank::Sound if self.kind == Kind::Midi => return None,
            Bank::Sound => {
                let i = song.instruments.get_mut(self.track)?;
                if drum {
                    return Some(match k {
                        0 => control("Pitch", &mut i.pitch, -48., 48.),
                        1 => unit("Level", &mut track.volume),
                        2 => control("Pan", &mut track.pan, -1., 1.),
                        3 => unit("Delay", &mut track.sends[0]),
                        4 => unit("Reverb", &mut track.sends[1]),
                        _ => unit(
                            ["FX 1", "FX 2", "FX 3"][k - 5],
                            &mut track.effects.get_mut(k - 5)?.amount,
                        ),
                    });
                }
                let param = match k {
                    0 => control("Cutoff", &mut i.cutoff, 20., 20000.),
                    1 => unit("Resonance", &mut i.resonance),
                    2 => control("Env depth", &mut i.filter_env.depth, -6., 6.),
                    3 if i.kind == Kind::Video => control("Pitch", &mut i.video_pitch, -48., 48.),
                    3 => control("Pitch", &mut i.pitch, -24., 24.),
                    4 => control("Attack", &mut i.attack, 0., 10.),
                    5 => control("Decay", &mut i.decay, 0., 10.),
                    6 => unit("Sustain", &mut i.sustain),
                    _ => control("Release", &mut i.release, 0., 10.),
                };
                if apply && param.changed && k <= 2 && matches!(i.kind, Kind::Sampler | Kind::Video)
                {
                    i.sample_filter = true;
                }
                param
            }
        })
    }
}

fn visual_control(
    track: &mut Track,
    source: LayerSource,
    index: usize,
    apply: bool,
    control: impl Fn(&'static str, &mut f32, f32, f32) -> Readout,
) -> Readout {
    use LayerSource::*;
    let mut p = track.visual_params(source);
    let read = match (source, index) {
        (Instrument | Clip(_), 4) => control("Zoom", &mut p.shape, 1., 2.),
        (Instrument | Clip(_), 5) => control("Pan X", &mut p.detail, 0., 2.),
        (Instrument | Clip(_), _) => control("Pan Y", &mut p.response, 0., 2.),
        (_, 4) => control("Response", &mut p.response, 0., 2.),
        (_, 5) => {
            let min = match source {
                Kaleido => 0.2,
                Tunnel => 3. / 8.,
                Echo => 1. / 16.,
                Blocks => 0.3,
                Scope | Plasma => 0.1,
                _ => 0.,
            };
            control("Shape", &mut p.shape, min, 2.)
        }
        _ => control(
            "Detail",
            &mut p.detail,
            if source == Scope { 0.1 } else { 0. },
            2.,
        ),
    };
    if apply && read.changed {
        track.set_visual_params(source, p);
    }
    read
}

fn scale_name(scale: engine::Scale) -> &'static str {
    use engine::Scale::*;
    match scale {
        Minor => "Minor",
        Major => "Major",
        MinorPentatonic => "Minor pentatonic",
        MajorPentatonic => "Major pentatonic",
        Dorian => "Dorian",
        Phrygian => "Phrygian",
        Chromatic => "Chromatic",
    }
}

impl App {
    fn knob_target(&self, index: usize) -> Option<Target> {
        let bank = self.input.prefs.bank;
        let track = if bank == Bank::Visuals {
            self.visuals.selected.unwrap_or_else(|| self.input_track())
        } else {
            self.input_track()
        };
        Target::new(&self.song, bank, index, track)
    }

    pub(super) fn knob(&mut self, index: usize, value: u8) {
        let Some(target) = self.knob_target(index) else {
            return;
        };
        let Some(read) = target.parameter(&mut self.song, Some(value), false) else {
            return;
        };
        if !self.input.knobs.picked_up(target, read.position, value) || !read.changed {
            return;
        }
        if !self.input.knobs.continuing(target, self.revision) {
            self.remember();
        }
        let updated = target.parameter(&mut self.song, Some(value), true).unwrap();
        self.change();
        self.input.knobs.pickup[index] = Some((target, updated.position, updated.position));
        self.input.knobs.gesture = Some((target, self.revision, Instant::now()));
    }

    fn arm_button(&mut self, ui: &mut Ui) {
        let armed = self.input.armed;
        let button = if armed {
            Button::new(RichText::new("● REC").color(INK).strong()).fill(PEACH)
        } else {
            Button::new("○ REC")
        };
        if ui
            .add(button)
            .on_hover_text(
                "Arm pads for step entry when stopped and live recording during playback",
            )
            .clicked()
        {
            self.input.learn = None;
            self.set_armed(!armed);
        }
    }

    fn bank_menu(&mut self, ui: &mut Ui) {
        let bank = &mut self.input.prefs.bank;
        let before = *bank;
        ComboBox::from_id_salt("CC bank")
            .width(86.)
            .selected_text(format!("{bank:?}"))
            .show_ui(ui, |ui| {
                for b in [Bank::Levels, Bank::Sound, Bank::Visuals] {
                    ui.selectable_value(bank, b, format!("{b:?}"));
                }
            })
            .response
            .on_hover_text("LPD8 knob bank");
        if *bank != before {
            self.input.knobs = KnobState::default();
        }
    }

    pub(super) fn midi_strip(&mut self, ui: &mut Ui) {
        let color = if self.input.velocities.iter().any(|v| *v > 0) {
            LIME
        } else if self.input.connected {
            AQUA
        } else {
            MUTED
        };
        ui.scope(|ui| {
            ui.spacing_mut().button_padding = vec2(5., 3.);
            ui.spacing_mut().item_spacing.x = 4.;
            if ui
                .button(RichText::new("● F10").color(color))
                .on_hover_text("MIDI input and controller settings")
                .clicked()
            {
                self.view = View::Midi;
            }
            self.arm_button(ui);
            self.bank_menu(ui);
        });
    }

    fn learn_button(&mut self, ui: &mut Ui, control: Learn, binding: String) {
        let listening = self.input.learn == Some(control);
        let text = if listening {
            "Listening…".to_string()
        } else {
            binding
        };
        let learn = ui.selectable_label(listening, RichText::new(text).size(11.));
        if learn
            .on_hover_text("Play a pad or turn a knob after clicking. Click again to cancel.")
            .clicked()
        {
            if !listening {
                self.set_armed(false);
            }
            self.input.learn = (!listening).then_some(control);
        }
    }

    fn pad_bank(&mut self, ui: &mut Ui, offset: usize, config: &LiveConfig) {
        let pitch = self.input.prefs.mode == Mode::Pitch
            || (self.input.prefs.mode == Mode::Auto && offset == 8);
        let color = if offset == 0 { LIME } else { PEACH };
        let bank = if offset == 0 { "A" } else { "B" };
        let title = if config.drum_track.is_some() {
            "DRUM MAP"
        } else if pitch {
            "PITCH"
        } else {
            "KIT"
        };
        ui.colored_label(color, format!("BANK {bank}   /   {title}"));
        for first in [4, 0] {
            ui.columns(4, |cols| {
                for (col, ui) in cols.iter_mut().enumerate() {
                    let pad = first + col;
                    let id = offset + pad;
                    let binding = self.input.prefs.pads[id];
                    let route = config.pads[id];
                    let velocity = self.input.velocities[id];
                    let note = self.song.controller.scale.pitch(
                        self.song.controller.root,
                        self.octave,
                        pad,
                    );
                    let title = if let Some(track) = config.drum_track {
                        self.song.instruments[track]
                            .kind
                            .mapped_drum(route.note)
                            .map_or_else(String::new, |d| d.label().to_owned())
                    } else if pitch {
                        format!("{}{}", NOTES[note as usize % 12], note as i16 / 12 - 1)
                    } else {
                        if self.song.controller.tracks[pad].is_some()
                            && let Some(ch) = self.song.kit_track(pad)
                        {
                            self.song.tracks[ch]
                                .name
                                .chars()
                                .take(7)
                                .collect::<String>()
                        } else {
                            KIT[pad].into()
                        }
                    };
                    let active = velocity > 0;
                    let target = if active {
                        format!("VEL {velocity}")
                    } else if route.track == usize::MAX {
                        "—".into()
                    } else {
                        format!("TR {:02X}", route.track)
                    };
                    let rect = ui.allocate_space(vec2(ui.available_width(), 37.)).1;
                    ui.painter()
                        .rect_filled(rect, 3., if active { color } else { INK });
                    for (line, text) in [format!("{}  {title}", pad + 1), target]
                        .into_iter()
                        .enumerate()
                    {
                        let tint = if active {
                            INK
                        } else if line == 0 {
                            color
                        } else {
                            MUTED
                        };
                        ui.painter().text(
                            rect.center() + vec2(0., line as f32 * 16. - 8.),
                            Align2::CENTER_CENTER,
                            text,
                            FontId::monospace(11.),
                            tint,
                        );
                    }
                    self.learn_button(
                        ui,
                        Learn::Pad(id),
                        format!("{} · N{}", binding.channel + 1, binding.key),
                    );
                }
            });
        }
    }

    fn knob_grid(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            label(ui, "KNOBS");
            self.bank_menu(ui);
            let text = match self.input.prefs.bank {
                Bank::Levels => "Kit tracks".to_owned(),
                Bank::Sound => format!("Sound · TR {:02X}", self.input_track()),
                Bank::Visuals => format!(
                    "F7 · TR {:02X}",
                    self.visuals.selected.unwrap_or_else(|| self.input_track())
                ),
            };
            ui.colored_label(AQUA, text);
        });
        for first in [0, 4] {
            ui.columns(4, |cols| {
                for (col, ui) in cols.iter_mut().enumerate() {
                    let k = first + col;
                    let binding = self.input.prefs.knobs[k];
                    let raw = self.input.values[k];
                    let target = self.knob_target(k);
                    let read =
                        target.and_then(|target| target.parameter(&mut self.song, None, false));
                    let (title, position) =
                        read.map_or(("—", None), |r| (r.title, Some(r.position)));
                    let title = if self.input.prefs.bank == Bank::Levels
                        && self.song.controller.tracks[k].is_some()
                    {
                        self.song
                            .kit_track(k)
                            .map_or_else(|| "—".to_string(), |ch| format!("TR {ch:02X}"))
                    } else {
                        title.into()
                    };
                    ui.label(
                        RichText::new(format!("K{}  {title}", k + 1))
                            .size(12.)
                            .color(AQUA),
                    );
                    let rect = ui.allocate_space(vec2(ui.available_width(), 5.)).1;
                    ui.painter().rect_filled(rect, 2., INK);
                    if let Some(pos) = position {
                        let x = |p: u8| rect.left() + rect.width() * f32::from(p) / 127.;
                        ui.painter().rect_filled(
                            Rect::from_min_max(rect.min, pos2(x(pos), rect.bottom())),
                            2.,
                            AQUA,
                        );
                        if let Some(value) = raw {
                            let marker = Rect::from_center_size(
                                pos2(x(value), rect.center().y),
                                vec2(3., 9.),
                            );
                            ui.painter().rect_filled(marker, 1., PEACH);
                        }
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.;
                        self.learn_button(
                            ui,
                            Learn::Knob(k),
                            format!("{} · CC{}", binding.channel + 1, binding.key),
                        );
                        if let Some(pos) = position {
                            let hint = match raw {
                                Some(v) if v.abs_diff(pos) > 1 => {
                                    if v > pos {
                                        "↓"
                                    } else {
                                        "↑"
                                    }
                                }
                                _ => "",
                            };
                            label(ui, format!("{hint}{pos}"));
                        }
                    });
                }
            });
        }
        label(
            ui,
            "Turn the orange marker to the end of the blue bar to take control. Knobs edit settings even when REC is off.",
        );
    }

    pub(super) fn midi_panel(&mut self, ui: &mut Ui) {
        ScrollArea::both()
            .id_salt("midi surface")
            .show(ui, |ui| self.controller_body(ui));
    }

    fn controller_body(&mut self, ui: &mut Ui) {
        ui.set_width(ui.available_width().max(530.));
        ui.spacing_mut().button_padding = vec2(5., 3.);
        ui.spacing_mut().item_spacing = vec2(6., 4.);
        panel().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let mut device = self.input.prefs.device.clone();
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    if self.input.connected { LIME } else { MUTED },
                    if self.input.connected {
                        "● MIDI IN"
                    } else {
                        "○ MIDI IN"
                    },
                );
                ComboBox::from_id_salt("input port")
                    .width(180.)
                    .selected_text(if device.is_empty() { "Off" } else { &device })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut device, String::new(), "Off");
                        for name in &self.input.devices {
                            ui.selectable_value(&mut device, name.clone(), name);
                        }
                    });
                if ui.button("Refresh").clicked() {
                    self.input.refresh = true;
                }
                self.arm_button(ui);
                if ui.button("Panic").clicked() {
                    self.panic_input();
                }
                let forward = ui.checkbox(&mut self.input.forward, "Forward to MIDI tracks");
                forward
                    .on_hover_text("Play configured MIDI outputs. Avoid feedback into the input.");
            });
            if device != self.input.prefs.device {
                self.panic_input();
                self.input.learn = None;
                self.input.prefs.device = device;
                self.input.refresh = true;
            }
            ui.horizontal_wrapped(|ui| {
                if self.input.learn.is_some() {
                    ui.colored_label(PEACH, "Learning");
                    if ui.button("Cancel").clicked() {
                        self.input.learn = None;
                    }
                }
                label(ui, "Click a channel · note or CC to learn.");
                if ui.small_button("Reset LPD8 bindings").clicked() {
                    let defaults = crate::input::Preferences::default();
                    self.panic_input();
                    self.input.prefs.pads = defaults.pads;
                    self.input.prefs.knobs = defaults.knobs;
                    self.input.learn = None;
                }
                ui.colored_label(AQUA, &self.input.last);
            });
        });
        ui.add_space(6.);
        panel().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let mut kit = self.song.controller;
            ui.horizontal_wrapped(|ui| {
                label(ui, "PADS");
                for mode in [Mode::Auto, Mode::Kit, Mode::Pitch] {
                    ui.selectable_value(&mut self.input.prefs.mode, mode, format!("{mode:?}"));
                }
                ui.separator();
                label(ui, "PITCH");
                ComboBox::from_id_salt("root")
                    .width(47.)
                    .selected_text(NOTES[kit.root as usize % 12])
                    .show_ui(ui, |ui| {
                        for (i, pitch) in NOTES.iter().enumerate() {
                            ui.selectable_value(&mut kit.root, i as u8, *pitch);
                        }
                    });
                use engine::Scale::*;
                ComboBox::from_id_salt("scale")
                    .width(148.)
                    .selected_text(scale_name(kit.scale))
                    .show_ui(ui, |ui| {
                        for scale in [
                            Minor,
                            Major,
                            MinorPentatonic,
                            MajorPentatonic,
                            Dorian,
                            Phrygian,
                            Chromatic,
                        ] {
                            ui.selectable_value(&mut kit.scale, scale, scale_name(scale));
                        }
                    });
                ComboBox::from_id_salt("pitch track")
                    .width(78.)
                    .selected_text(format!("TR {:02X}", self.input_track()))
                    .show_ui(ui, |ui| {
                        for (ch, track) in self.song.tracks.iter().enumerate() {
                            ui.selectable_value(
                                &mut self.input.selected,
                                ch,
                                format!("{:02X}  {}", ch, track.name),
                            );
                        }
                    })
                    .response
                    .on_hover_text("Pitch pads and Sound knobs on F10");
                ui.add(DragValue::new(&mut self.octave).range(0..=8).prefix("OCT "));
            });
            let config = self.live_config();
            if ui.available_width() > 717. {
                ui.columns(2, |cols| {
                    self.pad_bank(&mut cols[0], 0, &config);
                    self.pad_bank(&mut cols[1], 8, &config);
                });
            } else {
                self.pad_bank(ui, 0, &config);
                self.pad_bank(ui, 8, &config);
            }
            ui.separator();
            label(ui, "KIT TRACKS   /   LEVEL KNOBS");
            for first in [0, 4] {
                ui.columns(4, |cols| {
                    for (col, ui) in cols.iter_mut().enumerate() {
                        let pad = first + col;
                        let current = &mut kit.tracks[pad];
                        let title = current.map_or_else(
                            || format!("Auto {}", KIT[pad]),
                            |ch| format!("TR {ch:02X}"),
                        );
                        ComboBox::from_id_salt(("kit", pad))
                            .width(ui.available_width())
                            .selected_text(format!("{}  {title}", pad + 1))
                            .show_ui(ui, |ui| {
                                ui.selectable_value(current, None, format!("Auto {}", KIT[pad]));
                                for (ch, track) in self.song.tracks.iter().enumerate() {
                                    ui.selectable_value(
                                        current,
                                        Some(ch),
                                        format!("{:02X}  {}", ch, track.name),
                                    );
                                }
                            });
                    }
                });
            }
            if kit != self.song.controller {
                self.remember();
                self.song.controller = kit;
                self.change();
            }
        });
        ui.add_space(6.);
        panel().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            self.knob_grid(ui);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_destinations_and_external_edits_require_fresh_pickup() {
        let song = Song::default();
        let mut state = KnobState::default();
        let a = Target::new(&song, Bank::Sound, 0, 0).unwrap();
        let b = Target::new(&song, Bank::Sound, 0, 1).unwrap();
        assert!(!state.picked_up(a, 64, 5));
        assert!(state.picked_up(a, 64, 81));
        assert!(!state.picked_up(b, 64, 45));
        assert!(!state.picked_up(b, 80, 95));
        assert!(state.picked_up(b, 80, 79));
    }

    #[test]
    fn levels_follow_kit_and_one_gesture_undoes_in_one_step() {
        let mut app = App::new(&Context::default());
        app.input.prefs.bank = Bank::Levels;
        app.song.controller.tracks[0] = Some(2);
        app.song.tracks[2].volume = 0.5;
        let original = app.song.tracks[0].volume;
        app.knob(0, 0);
        assert!(app.undo.is_empty());
        app.knob(0, 65);
        app.knob(0, 100);
        app.knob(0, 127);
        assert_eq!(app.song.tracks[0].volume, original);
        assert_eq!(app.song.tracks[2].volume, 1.);
        assert_eq!(app.undo.len(), 1);
        app.undo();
        assert_eq!(app.song.tracks[2].volume, 0.5);
        app.knob(0, 120);
        assert_eq!(app.song.tracks[2].volume, 0.5);
    }

    #[test]
    fn previewing_a_cutoff_change_does_not_enable_the_filter() {
        let mut song = Song::default();
        song.instruments[0] = Instrument::preset(Kind::Sampler);
        song.instruments[0].sample_filter = false;
        let cutoff = Target::new(&song, Bank::Sound, 0, 0).unwrap();
        cutoff.parameter(&mut song, Some(64), false).unwrap();
        assert!(!song.instruments[0].sample_filter);
        assert_eq!(
            cutoff
                .parameter(&mut song, Some(64), true)
                .unwrap()
                .position,
            64
        );
        assert!(song.instruments[0].sample_filter);
        assert!((600.0..700.0).contains(&song.instruments[0].cutoff));
    }

    #[test]
    fn visuals_modify_only_the_target_layer() {
        let mut song = Song {
            video_layers: (0..2)
                .map(|track| VideoLayer {
                    pinned: false,
                    track,
                    source: LayerSource::Horizon,
                    scale: 1.,
                    center: [0.5; 2],
                    opacity: 1.,
                    mute: false,
                    solo: false,
                })
                .collect(),
            ..Song::default()
        };
        let x = Target::new(&song, Bank::Visuals, 2, 1).unwrap();
        x.parameter(&mut song, Some(127), true).unwrap();
        assert_eq!(song.video_layers[1].center, [1., 0.5]);
        assert_eq!(song.video_layers[0].center, [0.5; 2]);
    }
}
