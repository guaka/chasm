//! Per-channel IT effect memory. Timing follows Schism player/effects.c.
//! Pitch modulation is transient, slides change the underlying note.
use super::{Cell, Lane, OFF, Song};

#[derive(Default)]
pub(super) struct Effects {
    pub pan: Option<f32>,
    pub surround: Option<bool>,
    pub volume: Option<f32>,
    slide: u8,
    column_slide: u8,
    offset: u32,
    arp: u8,
    pitch_slide: u8,
    porta: u8,
    target: Option<f32>,
    vibrato_speed: u8,
    depth: f32,
    phase: f32,
}

fn remember(mem: &mut u8, value: u8) -> u8 {
    if value != 0 {
        *mem = value;
    }
    *mem
}

fn volume_delta(param: u8, first: bool) -> f32 {
    match (param >> 4, param & 15) {
        (x, 0) if !first || x == 15 => f32::from(x),
        (0, y) if !first || y == 15 => -f32::from(y),
        (x, 15) if first => f32::from(x),
        (15, y) if first => -f32::from(y),
        _ => 0.,
    }
}

impl Effects {
    fn set_pan(&mut self, pan: f32) {
        self.pan = Some(pan);
        self.surround = Some(false);
    }
}

impl Lane {
    pub(super) fn play_tick(&mut self, mut cell: Cell, tick: u8, song: &Song) {
        let Some(meta) = cell.it else {
            if tick == 0 {
                self.row(cell, song);
            }
            if self.voices[0]
                .instrument
                .and_then(|id| song.instruments.get(id))
                .is_some_and(|i| i.it.is_some())
            {
                self.voices[0].it.pitch = 0.;
                self.voices[0].envelope_tick(&song.instruments);
            }
            return;
        };
        let (fx, v) = (cell.fx, cell.value);
        let delay = if fx == b'S' && v >> 4 == 13 {
            (v & 15).max(1)
        } else {
            0
        };
        let col = meta.column.unwrap_or(255);
        let glide = matches!(fx, b'G' | b'l') || (193..=202).contains(&col);
        let bank = &song.instruments;
        if tick == delay {
            let voice = &mut self.voices[0];
            if cell.note == Some(OFF) {
                if meta.cut {
                    voice.silence();
                } else if meta.fade {
                    voice.fade_note();
                } else {
                    voice.key_off(bank);
                }
                cell.note = None;
            } else if let Some(note) = cell.note {
                let held = voice.instrument.is_some();
                if glide && held {
                    self.it.target = Some(f32::from(note));
                    cell.note = None;
                } else {
                    self.it.target = None;
                    self.it.phase = 0.;
                    if meta.reuse_volume && held {
                        cell.volume = (voice.velocity * 127.).round() as u8;
                    }
                }
                if meta.instrument_set
                    && let Some(pan) = bank.get(cell.instrument).and_then(|i| i.it.as_ref()?.pan)
                {
                    self.it.set_pan(f32::from(pan.min(64)) / 32. - 1.);
                }
            }
            self.row(cell, song);
            let voice = &mut self.voices[0];
            if col <= 64 || (cell.note.is_none() && cell.instrument != 0 && meta.instrument_set) {
                voice.velocity = f32::from(cell.volume) / 127.;
            }
            if (128..=192).contains(&col) {
                self.it.set_pan(f32::from(col - 128) / 32. - 1.);
            }
            match fx {
                b'M' if v <= 64 => self.it.volume = Some(f32::from(v) / 64.),
                b'X' => self.it.set_pan(f32::from(v) / 128. - 1.),
                b'S' if v >> 4 == 8 => self.it.set_pan(f32::from(v & 15) / 7.5 - 1.),
                b'S' if v == 0x90 => self.it.surround = Some(false),
                b'S' if v == 0x91 => {
                    self.it.pan = Some(0.);
                    self.it.surround = Some(
                        voice
                            .instrument
                            .and_then(|id| bank.get(id)?.it.as_ref())
                            .is_none_or(|it| it.flags & 1 != 0),
                    );
                }
                b'S' if v >> 4 == 10 => {
                    self.it.offset = (self.it.offset & 0xffff) | (u32::from(v & 15) << 16)
                }
                b'O' => {
                    if v != 0 {
                        self.it.offset = (self.it.offset & 0xf0000) | (u32::from(v) << 8);
                    }
                    if cell.note.is_some()
                        && let Some(inst) = bank.get(cell.instrument)
                    {
                        voice.offset(inst, self.it.offset);
                    }
                }
                _ => {}
            }
        }
        let voice = &mut self.voices[0];
        voice.it.pitch = 0.;
        let flags = voice
            .instrument
            .and_then(|id| bank.get(id)?.it.as_ref())
            .map_or(0, |it| it.flags);
        if tick >= delay {
            let first = tick == delay;
            let state = &mut self.it;
            if fx == b'S' && v >> 4 == 12 && tick == (v & 15).max(1) {
                voice.silence();
            }
            let mut delta = 0.;
            if (65..=104).contains(&col) {
                let amount = f32::from(remember(&mut state.column_slide, (col - 65) % 10));
                if first == (col < 85) {
                    delta = if (col - 65) % 20 < 10 {
                        amount
                    } else {
                        -amount
                    };
                }
            }
            if matches!(fx, b'D' | b'K' | b'l') {
                delta += volume_delta(remember(&mut state.slide, v), first);
            }
            voice.velocity = (voice.velocity + delta / 64.).clamp(0., 1.);
            if fx == b'J' {
                let arp = remember(&mut state.arp, v);
                voice.it.pitch = f32::from(match tick % 3 {
                    1 => arp >> 4,
                    2 => arp & 15,
                    _ => 0,
                });
            }
            if matches!(fx, b'E' | b'F') || (105..=124).contains(&col) {
                let (up, speed) = if matches!(fx, b'E' | b'F') {
                    (fx == b'F', v)
                } else {
                    (col >= 115, (col - 105) % 10 * 4)
                };
                let speed = remember(&mut state.pitch_slide, speed);
                if flags & 32 == 0 {
                    state.porta = speed;
                }
                let step = match speed >> 4 {
                    15 if first => f32::from(speed & 15) / 16.,
                    14 if first => f32::from(speed & 15) / 64.,
                    0..=13 if !first => f32::from(speed) / 16.,
                    _ => 0.,
                };
                voice.note = (voice.note + if up { step } else { -step }).clamp(-96., 192.);
            }
            if glide {
                let speed = match col {
                    193..=202 => [0, 1, 4, 8, 16, 32, 64, 96, 128, 255][usize::from(col - 193)],
                    _ if fx == b'G' => v,
                    _ => 0,
                };
                let step = f32::from(remember(&mut state.porta, speed)) / 16.;
                if flags & 32 == 0 {
                    state.pitch_slide = state.porta;
                }
                if !first && let Some(target) = state.target {
                    voice.note += (target - voice.note).clamp(-step, step);
                }
            }
            if matches!(fx, b'H' | b'U' | b'K') || (203..=212).contains(&col) {
                if matches!(fx, b'H' | b'U') {
                    remember(&mut state.vibrato_speed, v >> 4);
                    if v & 15 != 0 {
                        state.depth = f32::from(v & 15) / if fx == b'U' { 64. } else { 16. };
                    }
                }
                if (204..=212).contains(&col) {
                    state.depth = f32::from(col - 203) / 16.;
                }
                let old = flags & 16 != 0;
                voice.it.pitch += state.phase.sin() * state.depth * if old { -2. } else { 1. };
                if !old || !first {
                    state.phase = (state.phase
                        + std::f32::consts::TAU * f32::from(state.vibrato_speed) / 64.)
                        % std::f32::consts::TAU;
                }
            }
        }
        voice.envelope_tick(bank);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::{
        Instrument, Kind, Sample,
        it::{Envelope, ItCell, ItSample},
    };

    fn setup() -> (Lane, Song, Cell) {
        let mut song = Song::blank();
        song.instruments[0] = Instrument {
            sample: Some(Sample {
                rate: 48000,
                pcm: (0..512).map(|i| if i < 256 { 0.25 } else { 0.5 }).collect(),
                ..Default::default()
            }),
            it: Some(ItSample {
                sample_gain: 32,
                instrument_gain: 64,
                pan: Some(16),
                modulation: Default::default(),
                flags: 13,
            }),
            ..Instrument::preset(Kind::Sampler)
        };
        (
            Lane::new(48000),
            song,
            Cell {
                it: Some(ItCell {
                    instrument_set: true,
                    ..Default::default()
                }),
                note: Some(60),
                volume: 127,
                ..Cell::default()
            },
        )
    }

    #[test]
    fn surround_inverts_left_until_panned() {
        let (mut lane, song, mut c) = setup();
        c.fx = b'S';
        c.value = 0x91;
        lane.play_tick(c, 0, &song);
        let [l, r] = lane.render(&song.tracks[0], &song, &mut [0.; 2]);
        assert!(r > 0.);
        assert_eq!(l, -r);
        c.note = None;
        c.value = 0x80;
        lane.play_tick(c, 0, &song);
        assert_eq!(lane.render(&song.tracks[0], &song, &mut [0.; 2]), [r, 0.]);
    }

    #[test]
    fn delay_cut_gain_offset_and_memory() {
        let (mut lane, song, mut c) = setup();
        c.fx = b'S';
        c.value = 0xd2;
        for t in 0..2 {
            lane.play_tick(c, t, &song);
            assert_eq!(lane.render(&song.tracks[0], &song, &mut [0.; 2]), [0.; 2]);
        }
        lane.play_tick(c, 2, &song);
        assert_eq!(lane.it.pan, Some(-0.5));
        assert_eq!(
            lane.voices[0].render_at(&song.instruments, song.bpm),
            0.0625
        );
        c.fx = b'O';
        for v in [1, 0] {
            c.value = v;
            lane.play_tick(c, 0, &song);
            assert_eq!(lane.voices[0].render_at(&song.instruments, song.bpm), 0.125);
        }
        c.note = None;
        c.fx = b'S';
        c.value = 0xc0;
        lane.play_tick(c, 0, &song);
        assert!(lane.voices[0].active());
        lane.play_tick(c, 1, &song);
        assert!(!lane.voices[0].active());
    }

    #[test]
    fn volume_only_combines_with_arpeggio_and_pan_with_volume_slides() {
        let (mut lane, song, mut c) = setup();
        lane.play_tick(c, 0, &song);
        c.note = None;
        c.it.as_mut().unwrap().column = Some(32);
        c.volume = 64;
        c.fx = b'J';
        c.value = 0x47;
        for (t, pitch) in [0., 4., 7., 0.].into_iter().enumerate() {
            lane.play_tick(c, t as u8, &song);
            assert_eq!(lane.voices[0].it.pitch, pitch);
            assert_eq!(lane.voices[0].velocity, 64. / 127.);
        }
        c.it.as_mut().unwrap().column = Some(192);
        c.fx = b'D';
        c.value = 0x04;
        for v in [4, 0] {
            c.value = v;
            lane.play_tick(c, 0, &song);
            lane.play_tick(c, 1, &song);
        }
        assert_eq!(lane.it.pan, Some(1.));
        assert_eq!(lane.voices[0].velocity, 64. / 127. - 8. / 64.);
        c.note = Some(64);
        c.fx = b'G';
        c.value = 16;
        for t in 0..6 {
            lane.play_tick(c, t, &song);
            assert_eq!(lane.voices[0].note, 60. + f32::from(t.min(4)));
        }
    }

    #[test]
    fn signed_pitch_and_pan_are_independent_of_filter_envelopes() {
        let (mut lane, mut song, c) = setup();
        let m = &mut song.instruments[0].it.as_mut().unwrap().modulation;
        m.pitch = Some(Envelope {
            points: vec![(0, 20), (2, 44)],
            ..Default::default()
        });
        m.pan = Some(Envelope {
            points: vec![(0, 0), (2, 64)],
            ..Default::default()
        });
        for t in 0..3 {
            lane.play_tick(c, t, &song);
            assert_eq!(lane.voices[0].it.transpose, (f32::from(t) - 1.) * 6.);
            assert_eq!(lane.voices[0].it.pan, f32::from(t) - 1.);
        }
        song.instruments[0].it.as_mut().unwrap().modulation.filter = true;
        lane.play_tick(c, 0, &song);
        assert_eq!(lane.voices[0].it.filter, Some(20. / 64.));
        assert_eq!(lane.voices[0].it.transpose, 0.);
    }

    #[test]
    fn sustain_until_off_then_follow_remaining_nodes() {
        let (mut lane, mut song, mut c) = setup();
        song.instruments[0].it.as_mut().unwrap().modulation.volume = Some(Envelope {
            points: vec![(0, 64), (2, 32), (4, 0)],
            sustain: Some((2, 2)),
            repeat: None,
        });
        for (t, gain) in [1., 0.75, 0.5, 0.5].into_iter().enumerate() {
            lane.play_tick(c, t as u8, &song);
            assert_eq!(lane.voices[0].it.gain, gain);
        }
        c.note = Some(OFF);
        lane.play_tick(c, 0, &song);
        lane.play_tick(c, 1, &song);
        assert_eq!(lane.voices[0].it.gain, 0.25);
        lane.play_tick(c, 2, &song);
        assert!(!lane.voices[0].active());
    }
}
