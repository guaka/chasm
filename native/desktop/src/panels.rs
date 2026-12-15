use super::*;
fn slider(ui: &mut Ui, name: &str, x: &mut f32, max: f32) -> bool {
    ui.add(Slider::new(x, 0.0..=max).text(name).max_decimals(3))
        .changed()
}
use crate::envelope::envelope;
impl App {
    pub(super) fn media_track(&self) -> usize {
        self.browser_target
            .filter(|&ch| ch < self.song.tracks.len())
            .unwrap_or(self.cursor.ch)
    }

    pub(super) fn media_track_picker(&mut self, ui: &mut Ui) {
        let mut target = self.media_track();
        label(ui, "TRACK");
        ComboBox::from_id_salt("media track")
            .width(164.)
            .selected_text(format!("{target:02X}  {}", self.song.tracks[target].name))
            .show_ui(ui, |ui| {
                for (ch, track) in self.song.tracks.iter().enumerate() {
                    ui.selectable_value(&mut target, ch, format!("{ch:02X}  {}", track.name));
                }
            });
        self.browser_target = Some(target);
    }

    pub fn inspector(&mut self, ui: &mut Ui) {
        ui.spacing_mut().slider_width = 117.;
        let browsing = self.view == View::Samples;
        if browsing {
            ui.horizontal(|ui| self.media_track_picker(ui));
        }
        let (track, sound) = if browsing {
            let target = self.media_track();
            (target, target)
        } else {
            (self.cursor.ch, self.track_sound())
        };
        ui.horizontal(|ui| {
            if !browsing {
                label(ui, format!("TRACK {track:02X}"));
            }
            if ui.small_button("▶ Test").clicked() {
                self.player.preview_note(
                    sound,
                    if matches!(
                        self.song.instruments[sound].kind,
                        Kind::Kick | Kind::Snare | Kind::Hat | Kind::Clap
                    ) {
                        36
                    } else {
                        60
                    },
                );
            }
        });
        let old_kind = self.song.instruments[sound].kind;
        let mut kind = old_kind;
        if track != sound {
            ui.colored_label(PEACH, format!("Shared sound · {}", self.song.instruments[sound].name))
                .on_hover_text("This note uses a sound from an older or imported song. Edits affect all notes using it.");
        }
        ui.horizontal(|ui| {
            label(ui, "Sound");
            ComboBox::from_id_salt("kind")
                .width(146.)
                .selected_text(format!("{kind:?}"))
                .show_ui(ui, |ui| {
                    for k in [
                        Kind::Analog,
                        Kind::Acid,
                        Kind::Sampler,
                        Kind::Video,
                        Kind::Kick,
                        Kind::Snare,
                        Kind::Hat,
                        Kind::Clap,
                        Kind::Midi,
                    ] {
                        ui.selectable_value(&mut kind, k, format!("{k:?}"));
                    }
                });
        });
        let mut edit = old_kind != kind;
        if edit {
            self.remember();
            let i = &mut self.song.instruments[sound];
            let previous = std::mem::replace(i, Instrument::preset(kind));
            if track == sound && self.song.tracks[track].name == previous.name {
                self.song.tracks[track].name.clone_from(&i.name);
            }
            i.channel = previous.channel;
            video::inherit_media(i, previous.clone());
            i.device = previous.device;
            i.program = previous.program;
        }
        ui.horizontal(|ui| {
            label(ui, "Name");
            let name = &mut self.song.tracks[track].name;
            if ui
                .add(
                    TextEdit::singleline(name)
                        .char_limit(16)
                        .desired_width(168.),
                )
                .changed()
            {
                edit = true;
            }
        });
        if kind == Kind::Video {
            self.deck.monitor(ui, &self.player, &self.song, sound);
        }
        let i = &mut self.song.instruments[sound];
        ui.separator();
        if i.kind == Kind::Video {
            if ui.button("Video player   F9").clicked() {
                self.view = View::Video;
            }
            edit |= video::controls(
                ui,
                i,
                self.player
                    .video_frame()
                    .filter(|(id, _)| *id == sound)
                    .map(|(_, f)| f),
            );
            ui.separator();
        }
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
            if i.kind != Kind::Video {
                label(ui, "VOICE");
                let percussion =
                    matches!(i.kind, Kind::Kick | Kind::Snare | Kind::Clap | Kind::Hat);
                let range = if percussion { 48. } else { 24. };
                edit |= ui
                    .add(
                        Slider::new(&mut i.pitch, -range..=range)
                            .text("Pitch")
                            .step_by(1.),
                    )
                    .changed();
                match i.kind {
                    Kind::Analog => {
                        edit |= slider(ui, "Detune ¢", &mut i.detune, 100.);
                        edit |= slider(ui, "LFO", &mut i.lfo, 1.);
                    }
                    Kind::Acid => {}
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
                            .add(
                                Slider::new(&mut i.end, (i.start + 0.001).min(1.)..=1.).text("End"),
                            )
                            .changed();
                        ui.horizontal(|ui| {
                            edit |= ui.checkbox(&mut i.looping, "Loop").changed();
                            edit |= ui.checkbox(&mut i.reverse, "Reverse").changed();
                        });
                    }
                    _ => {
                        label(ui, "C-2 is the root. Pitch adjusts ±4 octaves.");
                    }
                }
            }
            if matches!(
                i.kind,
                Kind::Analog | Kind::Acid | Kind::Sampler | Kind::Video
            ) {
                ui.separator();
                if matches!(i.kind, Kind::Sampler | Kind::Video) {
                    edit |= ui
                        .checkbox(&mut i.sample_filter, "Low-pass filter")
                        .changed();
                }
                let mut filter_edit = false;
                filter_edit |= ui
                    .add(
                        Slider::new(&mut i.cutoff, 20.0..=20000.)
                            .logarithmic(true)
                            .text("Cutoff")
                            .suffix(" Hz"),
                    )
                    .changed();
                filter_edit |= slider(ui, "Resonance", &mut i.resonance, 1.);

                label(ui, "FILTER ENVELOPE");
                let e = &mut i.filter_env;
                filter_edit|=ui.add(Slider::new(&mut e.depth,-6.0..=6.).text("Depth").suffix(" oct").step_by(0.05)).on_hover_text("Positive opens the filter, negative closes it. Zero bypasses this envelope.").changed();
                filter_edit |= envelope(
                    ui,
                    PEACH,
                    &mut e.attack,
                    &mut e.decay,
                    &mut e.sustain,
                    &mut e.release,
                );
                if filter_edit && matches!(i.kind, Kind::Sampler | Kind::Video) {
                    i.sample_filter = true;
                }
                edit |= filter_edit;
                ui.separator();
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
        if edit {
            self.change();
        }
    }
}

pub fn help(ui: &mut Ui) {
    ScrollArea::both().show(ui, |ui| {
        ui.heading("Keyboard & automation");
        ui.add_space(12.);
        Grid::new("reference").spacing([32.,12.]).striped(true).show(ui,|ui|{
 for (key,info) in [
 ("Cmd/Ctrl + 1–9","Same actions as F1–F9 without needing Fn."),
 ("Space / F5 / F8","Toggle playback / restart / stop with effect tails"),
 ("Pattern change","Selecting a pattern during playback queues it for the next boundary."),
 ("F3   Mixer","Select a track and scroll to Shared Sends to edit delay and room settings."),
 ("Z S X D C V G B H N J M","Chromatic notes from C in the selected octave"),
 ("Q 2 W 3 E R 5 T 6 Y 7 U","One octave higher. Use I through ] for the next octave."),
 ("Hold a note","Keep entering it by STEP. Undo restores the whole run."),
 (".   /   ;   /   Delete","Clear only the note / enter note off / clear selected cells"),
 ("/   and   *","Lower and raise the octave"),
 ("Arrows / Tab / Shift+Tab","Move by field or track. Shift + arrows selects a rectangle."),
 ("Home / End / Page Up / Page Down","Pattern start / end / jump 16 rows"),
 ("Cmd/Ctrl + scroll","Transpose selected notes up or down by semitones. Undo restores one gesture."),
 ("Cmd/Ctrl + C X V Z","Copy, cut, paste and undo tracker edits"),
 ("Track + / −","Add a note column for a chord or remove an empty one. Up to four notes per track."),
 ("Track sound","Select a track in F2 and choose Sound. Pasting notes keeps the destination sound."),
 ("F7   Visuals","Choose Horizon, Orbit or Scope per audio layer. Video layers play clips."),
 ("F10 / Cmd+0","MIDI input, pad routing and knobs. Arm MIDI REC for step or live recording."),
 ("F9   Video","Browse Commons or local clips. Load a clip and its audio onto a Video track."),
 ("Envelopes","Drag A, D and R horizontally. Drag S vertically."),
 ("VL   FX   VV","Enter two hex digits for velocity, effect and value"),
 ("Qxy","Retrigger every y ticks. Q72 halves volume every 2 ticks. Q00 recalls the last setting."),
 ("LB0 / LB1–LBF","Mark a local loop start / repeat that track section 1–15 extra times."),
 ("TRK LEN","0 follows ROWS. Other lengths cycle across repeats of the same pattern."),
 ("01–04","Set insert wet amount in slots 1–4 (00–FF)"),
 ("05 / 06","Acid slide / accent"),
 ("07 / 08","Set delay / reverb send (00–FF)"),
 ("80–FF","MIDI controller number + 80 hex. Value 00–7F."),
 ("F4   Samples","Preview, then load onto the selected track. Root note C-4."),
 ("F6   Order","← → pattern, ↑ ↓ step, Enter insert, Shift+Enter append, R replace, D repeat."),
 ("F6   Arrange","Drag a step or Shift+↑ ↓ to reorder. E edits a step. Delete removes it."),
 ("WAV","Render the complete order with a two-second tail. External MIDI is excluded."),
 ]{ui.colored_label(AQUA,key);ui.label(info);ui.end_row();}
 });
    });
}
