//! Shared, serializable song data and allocation-free sample clock.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
mod effects;
mod import;
use effects::TrackClock;
pub use effects::{LOCAL_LOOP, RETRIG};
pub const MAX_TRACKS: usize = 16;
pub const OFF: u8 = 128;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MasterFx {
    pub enabled: bool,
    pub low_hz: f32,
    pub high_hz: f32,
    pub thresholds: [f32; 3],
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub drive_db: f32,
    pub ceiling_db: f32,
}

impl Default for MasterFx {
    fn default() -> Self {
        Self {
            enabled: false,
            low_hz: 160.,
            high_hz: 3200.,
            thresholds: [-18., -21., -24.],
            ratio: 2.,
            attack_ms: 15.,
            release_ms: 120.,
            drive_db: 0.,
            ceiling_db: -0.3,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Song {
    pub version: u32,
    pub bpm: f64,
    pub ticks: u8,
    pub master: f32,
    #[serde(default)]
    pub master_fx: MasterFx,
    pub midi_clock: bool,
    pub tracks: Vec<Track>,
    pub instruments: Vec<Instrument>,
    pub patterns: Vec<Pattern>,
    pub order: Vec<usize>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pattern {
    /// None means the stored row count, as in older projects.
    #[serde(default)]
    pub master_rows: Option<usize>,
    /// Zero follows the master. Longer lanes extend storage, not the song.
    #[serde(default)]
    pub track_lengths: [u16; MAX_TRACKS],
    #[serde(default = "single_columns")]
    pub note_columns: [u8; MAX_TRACKS],
    pub rows: Vec<Vec<Cell>>,
}
fn single_columns() -> [u8; MAX_TRACKS] {
    [1; MAX_TRACKS]
}
impl Pattern {
    pub fn length(&self) -> usize {
        self.master_rows.unwrap_or(self.rows.len())
    }
    pub fn track_length(&self, ch: usize) -> usize {
        match self.track_lengths[ch] {
            0 => self.length(),
            n => n as usize,
        }
    }
    pub fn resize(&mut self, master: usize, track: usize, length: u16) {
        self.master_rows = Some(master);
        self.track_lengths[track] = length;
        let size = master.max(*self.track_lengths.iter().max().unwrap() as usize);
        let tracks = self.rows[0].len();
        self.rows.resize_with(size, || {
            (0..tracks)
                .map(|instrument| Cell {
                    instrument,
                    ..Default::default()
                })
                .collect()
        });
    }

    pub fn new(rows: usize, tracks: usize) -> Self {
        Self {
            master_rows: None,
            note_columns: single_columns(),
            track_lengths: [0; MAX_TRACKS],
            rows: vec![
                (0..tracks)
                    .map(|instrument| Cell {
                        instrument,
                        ..Default::default()
                    })
                    .collect();
                rows
            ],
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cell {
    pub note: Option<u8>,
    #[serde(default, skip_serializing_if = "empty_chord")]
    pub extra_notes: [Option<u8>; 3],
    pub instrument: usize,
    pub volume: u8,
    pub fx: u8,
    pub value: u8,
}
fn empty_chord(notes: &[Option<u8>; 3]) -> bool {
    notes.iter().all(Option::is_none)
}
impl Default for Cell {
    fn default() -> Self {
        Self {
            note: None,
            extra_notes: [None; 3],
            instrument: 0,
            volume: 100,
            fx: 0,
            value: 0,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Track {
    pub name: String,
    pub mute: bool,
    pub solo: bool,
    pub volume: f32,
    pub pan: f32,
    pub sends: [f32; 2],
    pub effects: Vec<Effect>,
}
impl Default for Track {
    fn default() -> Self {
        Self {
            name: String::new(),
            mute: false,
            solo: false,
            volume: 0.72,
            pan: 0.,
            sends: [0., 0.],
            effects: vec![],
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FxKind {
    Delay,
    Reverb,
    Distortion,
    Chorus,
    Filter,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Effect {
    pub kind: FxKind,
    pub amount: f32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Sampler,
    Analog,
    Kick,
    Snare,
    Hat,
    Clap,
    Acid,
    Midi,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Sample {
    pub path: String,
    pub title: String,
    pub creator: String,
    pub source: String,
    pub url: String,
    pub license: String,
    pub format: String,
    pub rate: u32,
    #[serde(skip)]
    pub pcm: Arc<[f32]>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FilterEnvelope {
    /// Signed peak cutoff displacement, in octaves.
    pub depth: f32,
    pub attack: f32,
    pub decay: f32,
    pub sustain: f32,
    pub release: f32,
}
impl Default for FilterEnvelope {
    fn default() -> Self {
        Self {
            depth: 0.,
            attack: 0.005,
            decay: 0.28,
            sustain: 0.2,
            release: 0.16,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Instrument {
    #[serde(default)]
    pub filter_env: FilterEnvelope,
    #[serde(default)]
    pub sample_filter: bool,
    pub name: String,
    pub kind: Kind,
    pub sample: Option<Sample>,
    pub device: String,
    pub channel: u8,
    pub program: u8,
    pub reverse: bool,
    pub looping: bool,
    pub start: f32,
    pub end: f32,
    pub pitch: f32,
    pub attack: f32,
    pub decay: f32,
    pub sustain: f32,
    pub release: f32,
    pub cutoff: f32,
    pub resonance: f32,
    pub detune: f32,
    pub lfo: f32,
}
impl Default for Instrument {
    fn default() -> Self {
        Self {
            filter_env: FilterEnvelope::default(),
            sample_filter: false,
            name: "Analog".into(),
            kind: Kind::Analog,
            sample: None,
            device: String::new(),
            channel: 0,
            program: 128,
            reverse: false,
            looping: false,
            start: 0.,
            end: 1.,
            pitch: 0.,
            attack: 0.005,
            decay: 0.18,
            sustain: 0.48,
            release: 0.22,
            cutoff: 2300.,
            resonance: 0.28,
            detune: 7.,
            lfo: 0.08,
        }
    }
}
impl Instrument {
    pub fn preset(kind: Kind) -> Self {
        let mut i = Self {
            kind,
            name: format!("{kind:?}"),
            ..Self::default()
        };
        match kind {
            Kind::Acid => {
                i.resonance = 0.7;
                i.cutoff = 850.;
                i.sustain = 0.27;
            }
            Kind::Sampler => {
                i.attack = 0.;
                i.sustain = 1.;
            }
            _ => {}
        }
        i
    }
}

impl Song {
    pub fn blank() -> Self {
        use Kind::*;
        let instruments: Vec<_> = [
            Kick, Snare, Hat, Acid, Analog, Clap, Sampler, Midi, Analog, Analog, Analog, Analog,
            Analog, Analog, Analog, Analog,
        ]
        .into_iter()
        .enumerate()
        .map(|(n, k)| Instrument {
            channel: n as u8,
            ..Instrument::preset(k)
        })
        .collect();
        let tracks = instruments
            .iter()
            .map(|i| Track {
                name: i.name.clone(),
                ..Track::default()
            })
            .collect();
        Self {
            version: 1,
            bpm: 125.,
            ticks: 6,
            master: 0.75,
            master_fx: MasterFx::default(),
            midi_clock: true,
            patterns: vec![Pattern::new(32, MAX_TRACKS)],
            order: vec![0],
            tracks,
            instruments,
        }
    }
    pub fn audible(&self, track: usize) -> bool {
        let t = &self.tracks[track];
        !t.mute && (t.solo || !self.tracks.iter().any(|t| t.solo))
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(self.version == 1, "Unknown project version");
        ensure!(
            (32.0..=255.).contains(&self.bpm) && (1..=24).contains(&self.ticks),
            "Invalid tempo"
        );
        ensure!(
            (1..=MAX_TRACKS).contains(&self.tracks.len())
                && (self.tracks.len()..=256).contains(&self.instruments.len()),
            "Invalid track/instrument count"
        );
        ensure!(
            (1..=256).contains(&self.patterns.len())
                && !self.order.is_empty()
                && self.order.len() <= 4096
                && self.order.iter().all(|&p| p < self.patterns.len()),
            "Invalid song order"
        );
        let unit = |x: &f32| (0.0..=1.).contains(x);
        ensure!(unit(&self.master), "Invalid master level");
        let fx = self.master_fx;
        ensure!(
            (40.0..=500.).contains(&fx.low_hz)
                && (800.0..=12000.).contains(&fx.high_hz)
                && fx.thresholds.iter().all(|t| (-60.0..=0.).contains(t))
                && (1.0..=20.).contains(&fx.ratio)
                && (0.1..=100.).contains(&fx.attack_ms)
                && (10.0..=1000.).contains(&fx.release_ms)
                && (0.0..=24.).contains(&fx.drive_db)
                && (-12.0..=-0.1).contains(&fx.ceiling_db),
            "Invalid master dynamics"
        );
        for t in &self.tracks {
            ensure!(
                t.effects.len() <= 4
                    && t.effects.iter().all(|e| unit(&e.amount))
                    && unit(&t.volume)
                    && unit(&t.pan.abs())
                    && t.sends.iter().all(unit),
                "Invalid mixer settings"
            );
        }
        for i in &self.instruments {
            ensure!(
                i.channel < 16
                    && i.program <= 128
                    && unit(&i.start)
                    && unit(&i.end)
                    && i.end > i.start
                    && i.pitch.abs() <= 48.
                    && i.detune.abs() <= 100.
                    && unit(&i.lfo)
                    && unit(&i.sustain)
                    && unit(&i.resonance)
                    && (20.0..=20000.).contains(&i.cutoff)
                    && unit(&i.filter_env.sustain)
                    && i.filter_env.depth.abs() <= 6.
                    && [
                        i.attack,
                        i.decay,
                        i.release,
                        i.filter_env.attack,
                        i.filter_env.decay,
                        i.filter_env.release
                    ]
                    .iter()
                    .all(|v| (0.0..=10.).contains(v)),
                "Invalid settings for {}",
                i.name
            );
        }
        for p in &self.patterns {
            ensure!((1..=256).contains(&p.rows.len()), "Invalid pattern length");
            ensure!(
                (1..=p.rows.len()).contains(&p.length())
                    && p.track_lengths.iter().all(|&n| n as usize <= p.rows.len()),
                "Invalid track lengths"
            );
            ensure!(
                p.note_columns.iter().all(|n| (1..=4).contains(n)),
                "Invalid note column count"
            );
            for row in &p.rows {
                ensure!(
                    row.len() == self.tracks.len()
                        && row.iter().all(|c| c.instrument < self.instruments.len()
                            && c.note.unwrap_or(0) <= OFF
                            && c.extra_notes.iter().flatten().all(|&n| n <= OFF)
                            && c.volume < 128),
                    "Invalid pattern cell"
                );
            }
        }
        Ok(())
    }
}

impl Default for Song {
    fn default() -> Self {
        let mut s = Self::blank();
        s.tracks[1].sends[1] = 0.22;
        s.tracks[2].pan = 0.2;
        s.tracks[4].sends = [0.24, 0.2];
        s.tracks[3].effects.push(Effect {
            kind: FxKind::Distortion,
            amount: 0.18,
        });
        for section in 0..2 {
            let mut p = Pattern::new(32, MAX_TRACKS);
            for (r, row) in p.rows.iter_mut().enumerate() {
                if r % 4 == 0 || r == 27 {
                    row[0].note = Some(36)
                }
                if r % 8 == 4 {
                    row[1].note = Some(38)
                }
                if r % 2 == 0 || r % 16 == 15 {
                    row[2].note = Some(42);
                    row[2].volume = if r % 4 == 2 { 76 } else { 39 };
                }
                let root = [36, 31, 34, 29][section * 2 + r / 16];
                if matches!(r % 8, 0 | 3 | 5 | 6) {
                    row[3].note = Some(root + if r % 8 == 5 { 12 } else { 0 });
                    row[3].fx = if r % 8 == 6 { 5 } else { 6 };
                    row[3].value = 96;
                }
                if r % 8 == 7 {
                    row[3].note = Some(OFF)
                }
                if r % 8 == 2 {
                    row[4].note = Some(root + 24 + [0, 7, 3, 7][r / 8]);
                    row[4].volume = 62;
                }
                if r % 8 == 5 {
                    row[4].note = Some(OFF)
                }
                if section == 1 && r % 8 == 4 {
                    row[5].note = Some(39);
                    row[5].volume = 55;
                }
            }
            if section == 0 {
                s.patterns[0] = p
            } else {
                s.patterns.push(p)
            }
        }
        s.order = vec![0, 1];
        s
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tick {
    pub pattern: usize,
    pub row: usize,
    pub tick: u8,
    pub wrapped: bool,
    pub track_rows: [u8; MAX_TRACKS],
    pub retriggers: [Option<u16>; MAX_TRACKS],
}
pub struct Transport {
    pattern: Option<usize>,
    order: usize,
    row: usize,
    tick: u8,
    phase: f64,
    first: bool,
    tracks: [TrackClock; MAX_TRACKS],
    last_pattern: Option<usize>,
}
impl Transport {
    pub fn new(pattern: Option<usize>) -> Self {
        Self {
            pattern,
            order: 0,
            row: 0,
            tick: 0,
            phase: 0.,
            first: true,
            tracks: [TrackClock::default(); MAX_TRACKS],
            last_pattern: None,
        }
    }
    /// Phase in BPM-samples preserves fractional ticks across live tempo edits.
    pub fn advance(&mut self, s: &Song, rate: u32) -> Option<Tick> {
        let threshold = rate as f64 * 2.5;
        if !self.first && self.phase < threshold {
            self.phase += s.bpm;
            return None;
        }
        if !self.first {
            self.phase -= threshold;
        }
        self.first = false;
        self.phase += s.bpm;
        self.order %= s.order.len();
        let mut pattern = self
            .pattern
            .unwrap_or(s.order[self.order])
            .min(s.patterns.len() - 1);
        let mut wrapped = false;
        if self.tick >= s.ticks {
            self.tick = 0;
            self.row += 1;
        }
        if self.row >= s.patterns[pattern].length() {
            self.row = 0;
            self.tick = 0;
            if self.pattern.is_none() {
                self.order = (self.order + 1) % s.order.len();
                pattern = s.order[self.order];
            }
            wrapped = self.order == 0;
        }
        let p = &s.patterns[pattern];
        let mut track_rows = [0; MAX_TRACKS];
        let mut retriggers = [None; MAX_TRACKS];
        for (ch, clock) in self.tracks.iter_mut().enumerate().take(s.tracks.len()) {
            if self.tick == 0 {
                if self.last_pattern != Some(pattern) {
                    clock.reset_position();
                }
                clock.begin_row(p.track_length(ch));
            }
            // A live resize may remove the current row between two ticks.
            let r = clock.row.min(p.rows.len() - 1);
            track_rows[ch] = r as u8;
            retriggers[ch] = clock.tick(p.rows[r][ch], self.tick == 0);
        }
        self.last_pattern = Some(pattern);
        let t = Tick {
            track_rows,
            retriggers,
            pattern,
            row: self.row,
            tick: self.tick,
            wrapped,
        };
        self.tick += 1;
        Some(t)
    }
}
