use crate::{master::Master, voice::Voice};
use engine::{Cell, FxKind, MAX_TRACKS, Song, Track};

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
    voice: Voice,
    inserts: [Insert; 4],
    automation: [Option<f32>; 6],
}

impl Lane {
    fn new(rate: u32) -> Self {
        Self {
            voice: Voice::new(rate),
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
        match cell.note {
            Some(128..) => self.voice.off(),
            Some(_) => {
                if let Some(inst) = song.instruments.get(cell.instrument) {
                    self.voice.start(cell, inst);
                }
            }
            None => (),
        }
    }

    fn render(&mut self, track: &Track, song: &Song, sends: &mut [f32; 2]) -> [f32; 2] {
        let mut x = self.voice.render(&song.instruments);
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
            lane.voice.instrument = None;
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
                lane.voice.instrument = None;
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
                lane.voice.retrigger(&song.instruments, volume);
            }
        }
    }

    pub fn release(&mut self) {
        for lane in &mut self.lanes {
            lane.voice.off();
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
