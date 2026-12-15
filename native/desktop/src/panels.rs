use super::*;
mod kit;
fn sound_name(kind: Kind) -> String {
    match kind {
        Kind::Kit808 => "808".into(),
        Kind::Drum808(_) => "808 · Single".into(),
        Kind::Kit909 => "909".into(),
        Kind::Drum909(_) => "909 · Single".into(),
        _ => format!("{kind:?}"),
    }
}
fn slider(ui: &mut Ui, name: &str, x: &mut f32, max: f32) -> bool {
    ui.add(Slider::new(x, 0.0..=max).text(name).max_decimals(3))
        .changed()
}
fn loop_region(ui: &mut Ui, region: &mut engine::SampleLoop, frames: usize) -> bool {
    ui.horizontal_wrapped(|ui| {
        let mut changed = ui.checkbox(&mut region.ping_pong, "Ping-pong").changed();
        changed |= ui
            .add(
                DragValue::new(&mut region.start)
                    .prefix("From ")
                    .range(0..=region.end.saturating_sub(1).min(frames - 1)),
            )
            .changed();
        changed |= ui
            .add(
                DragValue::new(&mut region.end)
                    .prefix("To ")
                    .range(region.start.saturating_add(1).min(frames)..=frames),
            )
            .on_hover_text("Exclusive end frame")
            .changed();
        changed
    })
    .inner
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
                    if self.song.instruments[sound].kind.percussion() {
                        kit::selected(ui, sound, self.song.instruments[sound].kind)
                    } else {
                        60
                    },
                );
            }
        });
        let old_kind = self.song.instruments[sound].kind;
        let mut kind = old_kind;
        let is_camera = self.song.instruments[sound].camera.is_some();
        let mut use_camera = is_camera;
        if track != sound {
            ui.colored_label(PEACH, format!("Shared sound · {}", self.song.instruments[sound].name))
                .on_hover_text("This note uses a sound from an older or imported song. Edits affect all notes using it.");
        }
        let piece = match old_kind {
            Kind::Drum808(d) | Kind::Drum909(d) => d,
            Kind::Snare => Drum::Snare,
            Kind::Clap => Drum::Clap,
            Kind::Hat => Drum::ClosedHat,
            _ => Drum::Kick,
        };
        ui.horizontal(|ui| {
            label(ui, "Sound");
            ComboBox::from_id_salt("kind")
                .width(146.)
                .selected_text(if is_camera {
                    "Camera".into()
                } else {
                    sound_name(kind)
                })
                .show_ui(ui, |ui| {
                    for k in [
                        Kind::Analog,
                        Kind::Acid,
                        Kind::Tines,
                        Kind::Glass,
                        Kind::Strings,
                        Kind::Kit808,
                        Kind::Kit909,
                        Kind::Drum808(if piece == Drum::Ride {
                            Drum::Cowbell
                        } else {
                            piece
                        }),
                        Kind::Drum909(if piece == Drum::Cowbell {
                            Drum::Ride
                        } else {
                            piece
                        }),
                        Kind::Sampler,
                        Kind::Video,
                        Kind::Kick,
                        Kind::Snare,
                        Kind::Hat,
                        Kind::Clap,
                        Kind::Midi,
                    ] {
                        if ui
                            .selectable_label(!is_camera && kind == k, sound_name(k))
                            .clicked()
                        {
                            kind = k;
                            use_camera = false;
                        }
                        if k == Kind::Video
                            && sound == track
                            && ui.selectable_label(is_camera, "Camera").clicked()
                        {
                            kind = Kind::Video;
                            use_camera = true;
                        }
                    }
                });
        });
        if let Kind::Drum808(selected) | Kind::Drum909(selected) = kind {
            let hard = matches!(kind, Kind::Drum909(_));
            ui.horizontal(|ui| {
                label(ui, "Drum");
                ComboBox::from_id_salt("drum piece")
                    .width(146.)
                    .selected_text(selected.label())
                    .show_ui(ui, |ui| {
                        for drum in [
                            Drum::Kick,
                            Drum::Snare,
                            Drum::ClosedHat,
                            Drum::OpenHat,
                            Drum::Clap,
                            Drum::Tom,
                            Drum::Rim,
                            if hard { Drum::Ride } else { Drum::Cowbell },
                        ] {
                            let next = if hard {
                                Kind::Drum909(drum)
                            } else {
                                Kind::Drum808(drum)
                            };
                            ui.selectable_value(&mut kind, next, drum.label());
                        }
                    });
            });
        }
        let mut edit = old_kind != kind || is_camera != use_camera;
        if edit && use_camera {
            self.remember();
            camera::assign(&mut self.song, track);
            self.visuals.selected = Some(track);
        } else if edit {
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
        if use_camera {
            if edit {
                self.change();
            }
            self.camera_panel(ui, sound, ui.available_width() * 9. / 16.);
            if ui.button("Video player   F9").clicked() {
                self.browser_target = Some(track);
                self.view = View::Video;
            }
            return;
        }
        if kind == Kind::Video {
            self.deck.monitor(ui, &self.player, &self.song, sound);
        }
        ui.separator();
        if !kind.drum_map().is_empty() {
            edit |= self.kit_inspector(ui, track, sound);
            if edit {
                self.change();
            }
            return;
        }
        let i = &mut self.song.instruments[sound];
        if !matches!(i.kind, Kind::Midi | Kind::Video) {
            label(ui, "NEW NOTE ACTION");
            ui.horizontal(|ui| {
                for (action, help) in Nna::ALL.into_iter().zip([
                    "Stop the old note",
                    "Keep playing the old note until it ends or is stopped",
                    "Release the old note using its amplitude envelope",
                    "Fade the old note at the Fadeout rate",
                ]) {
                    edit |= ui
                        .selectable_value(&mut i.nna, action, format!("{action:?}"))
                        .on_hover_text(help)
                        .changed();
                }
            });
            edit |= ui
                .add(Slider::new(&mut i.fadeout, 0..=1024).text("Fadeout"))
                .on_hover_text("32 fades in 32 ticks. 64 fades in 16 ticks. Zero disables fading.")
                .changed();
            ui.separator();
        }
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
                let percussion = i.kind.percussion();
                let range = if percussion { 48. } else { 24. };
                edit |= ui
                    .add(
                        Slider::new(&mut i.pitch, -range..=range)
                            .text("Pitch")
                            .step_by(1.),
                    )
                    .changed();
                match i.kind {
                    Kind::Drum808(_) | Kind::Drum909(_) => {
                        edit |= ui
                            .add(
                                Slider::new(&mut i.decay, 0.035..=4.0)
                                    .logarithmic(true)
                                    .suffix(" s")
                                    .text("Decay"),
                            )
                            .changed();
                        edit |= slider(ui, "Tone", &mut i.brightness, 1.);
                        edit |= slider(ui, "Drive", &mut i.drive, 1.);
                        label(ui, "C-2 is the root. Pitch adjusts ±4 octaves.");
                    }
                    Kind::Analog => {
                        edit |= slider(ui, "Detune ¢", &mut i.detune, 100.);
                        edit |= slider(ui, "LFO", &mut i.lfo, 1.);
                    }
                    Kind::Acid => {
                        edit |= slider(ui, "Saw → Square", &mut i.square_mix, 1.);
                        edit |= slider(ui, "Drive", &mut i.drive, 1.);
                    }
                    Kind::Tines | Kind::Glass => {
                        edit |= slider(ui, "Brightness", &mut i.brightness, 1.);
                    }
                    Kind::Strings => {
                        edit |= slider(ui, "Detune ¢", &mut i.detune, 100.);
                        edit |= slider(ui, "Vibrato", &mut i.lfo, 1.);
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
                            .add(
                                Slider::new(&mut i.end, (i.start + 0.001).min(1.)..=1.).text("End"),
                            )
                            .changed();
                        ui.horizontal(|ui| {
                            edit |= ui.checkbox(&mut i.looping, "Loop").changed();
                            edit |= ui.checkbox(&mut i.reverse, "Reverse").changed();
                        });
                        if let Some(frames) =
                            i.sample.as_ref().map(|s| s.pcm.len()).filter(|&n| n > 0)
                        {
                            let mut region = engine::SampleLoop {
                                start: i.loop_from,
                                end: i.loop_end.unwrap_or(frames),
                                ping_pong: i.ping_pong,
                            };
                            if i.looping && loop_region(ui, &mut region, frames) {
                                i.loop_from = region.start;
                                i.loop_end = Some(region.end);
                                i.ping_pong = region.ping_pong;
                                edit = true;
                            }
                            let mut held = i.sustain_loop.is_some();
                            if ui
                                .checkbox(&mut held, "Sustain loop")
                                .on_hover_text(
                                    "On note-off, resume the main loop or play the tail.",
                                )
                                .changed()
                            {
                                i.sustain_loop = held.then_some(region);
                                edit = true;
                            }
                            if let Some(sustain) = &mut i.sustain_loop {
                                edit |= ui
                                    .push_id("sustain_loop", |ui| loop_region(ui, sustain, frames))
                                    .inner;
                            }
                        }
                    }
                    _ => {
                        label(ui, "C-2 is the root. Pitch adjusts ±4 octaves.");
                    }
                }
            }
            if matches!(
                i.kind,
                Kind::Analog
                    | Kind::Acid
                    | Kind::Sampler
                    | Kind::Video
                    | Kind::Tines
                    | Kind::Glass
                    | Kind::Strings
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
 ("Cmd/Ctrl + ,","Open Settings for fullscreen, MP4 and clip resolution."),
 ("Cmd/Ctrl + R","Randomize all visuals while in fullscreen graphics."),
 ("Cmd/Ctrl + F","Toggle fullscreen graphics. Esc returns to your previous view."),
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
 ("F9   Video","Browse clips or add a live Camera track. Start capture explicitly."),
 ("Envelopes","Drag A, D and R horizontally. Drag S vertically."),
 ("VL   FX   VV","Enter two hex digits for velocity, effect and value"),
 ("PAT + / F6 New","Duplicate the current pattern or create a blank one. Both append to the song order."),
 ("S70 / S71 / S72","Cut / release / fade past notes on this track."),
 ("S73–S76","Set the current note’s action on replacement to Cut / Continue / Off / Fade."),
 ("Zxx","Z00–Z7F cutoff in SF0. Z80–Z8F resonance. SF1–SFF select empty macro banks."),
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
 ("MP4","Play one extra empty pattern matching the last step, then a two-second release."),
 ("WAV","Render the complete order with a two-second tail. External MIDI is excluded."),
 ]{ui.colored_label(AQUA,key);ui.label(info);ui.end_row();}
 });
    });
}
