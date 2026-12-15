use crate::{master::Master, voice::Voice};
use engine::{Cell, FxKind, Kind, MAX_TRACKS, OFF, Song, Track};

// An insert has a fixed memory budget. Taps older than 'valid' read as zero
// after a patch change, so clearing state never touches a full delay line.
struct Insert {
    line: Vec<f32>,
    head: usize,
    valid: usize,
    tone: f32,
    phase: f32,
    rate: f32,
    kind: Option<FxKind>,
}

impl Insert {
    fn new(rate: u32) -> Self {
        Self {
            // An eighth note at the minimum of 32 BPM needs 937.5 ms.
            line: vec![0.; rate as usize],
            head: 0,
            valid: 0,
            tone: 0.,
            phase: 0.,
            rate: rate as f32,
            kind: None,
        }
    }

    fn tap(&self, seconds: f32) -> f32 {
        let n = ((self.rate * seconds) as usize).clamp(1, self.line.len());
        if n > self.valid {
            return 0.;
        }
        self.line[(self.head + self.line.len() - n) % self.line.len()]
    }

    fn push(&mut self, value: f32) {
        self.line[self.head] = value;
        self.head = (self.head + 1) % self.line.len();
        self.valid = (self.valid + 1).min(self.line.len());
    }

    fn process(&mut self, input: f32, kind: FxKind, amount: f32, bpm: f32) -> f32 {
        if self.kind != Some(kind) {
            self.kind = Some(kind);
            self.valid = 0;
            self.tone = 0.;
            self.phase = 0.;
        }
        let wet = match kind {
            FxKind::Distortion => (input * (1. + 18. * amount)).tanh(),
            FxKind::Filter => {
                self.tone += (input - self.tone) * (1. - 0.99 * amount);
                self.tone
            }
            FxKind::Chorus => {
                self.phase = (self.phase + 2.4 / self.rate) % std::f32::consts::TAU;
                let x = self.tap(0.018 + 0.004 * self.phase.sin());
                self.push(input);
                0.5 * (input + x)
            }
            FxKind::Delay => {
                let x = self.tap(30. / bpm);
                self.push(input + 0.46 * x);
                x
            }
            FxKind::Reverb => {
                let x = (self.tap(0.0311) + self.tap(0.0437) - self.tap(0.0593) + self.tap(0.0761))
                    * 0.25;
                self.tone += 0.7 * (x - self.tone);
                self.push(input + 0.94 * self.tone);
                self.tone
            }
        };
        input + (wet - input) * amount
    }
}

struct Lane {
    // Preallocate off the audio thread, then visit only sounding slots.
    voices: [Voice; 4],
    active: u8,
    inserts: [Insert; 4],
    automation: [Option<f32>; 6],
}

impl Lane {
    fn new(rate: u32) -> Self {
        Self {
            voices: std::array::from_fn(|_| Voice::new(rate)),
            active: 0,
            inserts: std::array::from_fn(|_| Insert::new(rate)),
            automation: [None; 6],
        }
    }

    fn row(&mut self, cell: Cell, song: &Song) {
        let param = f32::from(cell.value) / 255.;
        match cell.fx {
            1..=4 => self.automation[(cell.fx - 1) as usize] = Some(param),
            7..=8 => self.automation[(cell.fx - 3) as usize] = Some(param),
            _ => (),
        }
        if cell.note == Some(OFF) {
            self.release();
            return;
        }
        let notes = std::iter::once(cell.note).chain(cell.extra_notes);
        for (slot, note) in notes.enumerate() {
            let voice = &mut self.voices[slot];
            match note {
                Some(OFF..) => voice.off(),
                Some(_) => {
                    if let Some(inst) = song.instruments.get(cell.instrument)
                        && inst.kind != Kind::Midi
                    {
                        voice.start(Cell { note, ..cell }, inst);
                        self.active |= 1 << slot;
                    } else {
                        // Hardware events are scheduled separately by the MIDI sink.
                        voice.instrument = None;
                        self.active &= !(1 << slot);
                    }
                }
                None if cell.note.is_some() => {
                    // A fresh main note replaces the entire previous chord.
                    voice.instrument = None;
                    self.active &= !(1 << slot);
                }
                None => {}
            }
        }
    }

    fn silence(&mut self) {
        self.active = 0;
        for voice in &mut self.voices {
            voice.instrument = None;
        }
    }

    fn release(&mut self) {
        for voice in &mut self.voices {
            voice.off();
        }
    }

    fn retrigger(&mut self, song: &Song, volume: u16) {
        for voice in &mut self.voices {
            voice.retrigger(&song.instruments, volume);
        }
    }

    fn render(&mut self, track: &Track, song: &Song, sends: &mut [f32; 2]) -> [f32; 2] {
        let mut x = 0.;
        let mut remaining = self.active;
        while remaining != 0 {
            let slot = remaining.trailing_zeros() as usize;
            remaining &= remaining - 1;
            let voice = &mut self.voices[slot];
            x += voice.render(&song.instruments);
            if voice.instrument.is_none() {
                self.active &= !(1 << slot);
            }
        }
        for (i, (fx, unit)) in track.effects.iter().zip(&mut self.inserts).enumerate() {
            x = unit.process(
                x,
                fx.kind,
                self.automation[i].unwrap_or(fx.amount),
                song.bpm as f32,
            );
        }
        x *= track.volume;
        for (i, send) in sends.iter_mut().enumerate() {
            *send += x * self.automation[i + 4].unwrap_or(track.sends[i]);
        }
        [x * (1. - track.pan.max(0.)), x * (1. + track.pan.min(0.))]
    }
}

pub(crate) struct Mixer {
    pub peaks: [f32; MAX_TRACKS],
    lanes: Vec<Lane>,
    aux: [Insert; 2],
    audible: [bool; MAX_TRACKS],
    master: Master,
    pub reduction: [f32; 4],
    rate: f32,
}

impl Mixer {
    pub fn new(song: &Song, rate: u32) -> Self {
        let mut mixer = Self {
            peaks: [0.; MAX_TRACKS],
            lanes: (0..MAX_TRACKS).map(|_| Lane::new(rate)).collect(),
            aux: [Insert::new(rate), Insert::new(rate)],
            audible: [false; MAX_TRACKS],
            master: Master::default(),
            reduction: [0.; 4],
            rate: rate as f32,
        };
        mixer.master.reset();
        mixer.update(song);
        mixer
    }

    pub fn reset(&mut self) {
        self.master.reset();
        self.reduction = [0.; 4];
        for lane in &mut self.lanes {
            lane.silence();
            lane.automation = [None; 6];
            for fx in &mut lane.inserts {
                fx.kind = None;
            }
        }
        for fx in &mut self.aux {
            fx.kind = None;
        }
    }

    pub fn update(&mut self, song: &Song) {
        self.master.update(&song.master_fx, self.rate);
        let solo = song.tracks.iter().any(|t| t.solo);
        for (index, lane) in self.lanes.iter_mut().enumerate() {
            self.audible[index] = song
                .tracks
                .get(index)
                .is_some_and(|t| !t.mute && (!solo || t.solo));
            if !self.audible[index] {
                lane.silence();
            }
        }
    }

    pub fn tick(&mut self, song: &Song, tick: engine::Tick) {
        let rows = &song.patterns[tick.pattern].rows;
        for (i, lane) in self.lanes.iter_mut().take(song.tracks.len()).enumerate() {
            if !self.audible[i] {
                continue;
            }
            if tick.tick == 0 {
                lane.row(rows[tick.track_rows[i] as usize][i], song);
            }
            if let Some(volume) = tick.retriggers[i] {
                lane.retrigger(song, volume);
            }
        }
    }

    pub fn release(&mut self) {
        for lane in &mut self.lanes {
            lane.release();
        }
    }

    pub fn render(&mut self, song: &Song) -> [f32; 2] {
        let mut stereo = [0.; 2];
        let mut sends = [0.; 2];
        for (i, (track, lane)) in song.tracks.iter().zip(&mut self.lanes).enumerate() {
            if self.audible[i] {
                let s = lane.render(track, song, &mut sends);
                self.peaks[i] = self.peaks[i].max(s[0].abs()).max(s[1].abs());
                stereo[0] += s[0];
                stereo[1] += s[1];
            }
        }
        let delay = self.aux[0].process(sends[0], FxKind::Delay, 1., song.bpm as f32);
        let room = self.aux[1].process(sends[1], FxKind::Reverb, 1., song.bpm as f32);
        stereo[0] = (stereo[0] + delay + 0.8 * room) * song.master;
        stereo[1] = (stereo[1] + room + 0.8 * delay) * song.master;
        self.master.process(stereo, &mut self.reduction)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::{Instrument, RETRIG, Sample, Transport};

    fn sampler() -> Song {
        let mut song = Song::blank();
        song.tracks[0].volume = 1.;
        song.master = 1.;
        song.instruments[0] = Instrument {
            sample: Some(Sample {
                rate: 48000,
                pcm: (1..=16).map(|n| n as f32 / 64.).collect(),
                ..Default::default()
            }),
            looping: true,
            release: 0.,
            ..Instrument::preset(Kind::Sampler)
        };
        song
    }

    fn chord() -> Cell {
        Cell {
            note: Some(60),
            extra_notes: [Some(72), Some(84), Some(96)],
            volume: 127,
            ..Cell::default()
        }
    }

    #[test]
    fn four_pitches_mix_and_retrigger_on_the_same_tick() {
        let mut song = sampler();
        song.patterns[0].rows[0][0] = Cell {
            fx: RETRIG,
            value: 1,
            ..chord()
        };
        let mut mixer = Mixer::new(&song, 48000);
        let mut clock = Transport::new(None);
        let tick = clock.advance(&song, 48000).unwrap();
        mixer.tick(&song, tick);
        assert_eq!(mixer.render(&song), [4. / 64.; 2]);
        // Four independent sample cursors advance by 1, 2, 4 and 8 frames.
        assert_eq!(mixer.render(&song), [19. / 64.; 2]);
        let tick = (0..48000)
            .find_map(|_| clock.advance(&song, 48000))
            .expect("second tick");
        assert_eq!(tick.retriggers[0], Some(256));
        mixer.tick(&song, tick);
        assert_eq!(mixer.render(&song), [4. / 64.; 2]);
    }

    #[test]
    fn sparse_edits_release_one_slot_and_main_note_replaces_chord() {
        let song = sampler();
        let mut lane = Lane::new(48000);
        let render = |lane: &mut Lane| lane.render(&song.tracks[0], &song, &mut [0.; 2]);
        lane.row(chord(), &song);
        render(&mut lane);
        lane.row(
            Cell {
                extra_notes: [None, Some(OFF), None],
                ..Cell::default()
            },
            &song,
        );
        render(&mut lane);
        render(&mut lane);
        assert_eq!(lane.active, 0b1011);
        lane.row(
            Cell {
                note: Some(60),
                volume: 127,
                ..Cell::default()
            },
            &song,
        );
        assert_eq!(render(&mut lane), [1. / 64.; 2]);
        assert_eq!(lane.active, 1);
        lane.row(
            Cell {
                note: Some(OFF),
                ..Cell::default()
            },
            &song,
        );
        render(&mut lane);
        assert_eq!(render(&mut lane), [0.; 2]);
        lane.row(
            Cell {
                extra_notes: [None, None, Some(60)],
                volume: 127,
                ..Cell::default()
            },
            &song,
        );
        assert_eq!(render(&mut lane), [1. / 64.; 2]);
        assert_eq!(lane.active, 0b1000);
        lane.row(
            Cell {
                note: Some(OFF),
                ..Cell::default()
            },
            &song,
        );
        render(&mut lane);
        assert_eq!(render(&mut lane), [0.; 2]);
        assert_eq!(lane.active, 0);
    }
}
