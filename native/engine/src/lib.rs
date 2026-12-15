//! Shared, serializable song data and allocation-free sample clock.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
mod controller;
pub use controller::{Kit, LiveConfig, PadRoute, Scale};
mod effects;
mod import;
pub mod it;
use effects::TrackClock;
pub use effects::{LOCAL_LOOP, RETRIG};
pub const MIDI_MACRO: u8 = b'Z';
pub const SPECIAL: u8 = b'S';
pub const MAX_TRACKS: usize = 64;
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

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub enum LayerSource {
    Picture,
    Instrument,
    Clip(usize),
    Horizon,
    Orbit,
    Scope,
    Kaleido,
    Tunnel,
    Plasma,
    Glitch,
    Echo,
    Blocks,
    Feedback,
    Rubber,
    #[serde(alias = "Machinery")]
    Mirror,
    Datamosh,
    Melt,
    SlitScan,
    PacketLoss,
    BlackHole,
    Wormhole,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum VisualFilter {
    #[default]
    Off,
    Grayscale,
    Negative,
    Posterize,
    Solarize,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColorGrade {
    pub gradient: bool,
    // Keep the original shadow and highlight pair readable by older versions.
    pub stops: [[u8; 3]; 2],
    pub colors: u8,
    pub midtones: [[u8; 3]; 2],
    pub filter: VisualFilter,
    pub mix: f32,
}

impl Default for ColorGrade {
    fn default() -> Self {
        Self {
            gradient: false,
            stops: [[30, 12, 72], [85, 255, 215]],
            colors: 2,
            midtones: [[152, 64, 255], [39, 139, 255]],
            filter: VisualFilter::Off,
            mix: 1.,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum NoteFont {
    #[default]
    Mono,
    Sans,
}

/// Per-mode multipliers. Unity reproduces the original scene.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VisualParams {
    pub note_font: NoteFont,
    pub grade: ColorGrade,
    pub beat_zoom: f32,
    pub drift: f32,
    pub ghost: f32,
    pub soft_edges: f32,
    pub clip_mirror: f32,
    pub clip_datamosh: f32,
    pub response: f32,
    pub shape: f32,
    pub detail: f32,
}

impl Default for VisualParams {
    fn default() -> Self {
        Self {
            note_font: NoteFont::default(),
            grade: ColorGrade::default(),
            beat_zoom: 0.,
            drift: 0.,
            ghost: 0.,
            soft_edges: 0.,
            clip_mirror: 0.,
            clip_datamosh: 0.,
            response: 1.,
            shape: 1.,
            detail: 1.,
        }
    }
}

impl LayerSource {
    // Both ways of routing video use the same track-local picture controls.
    fn settings_key(self) -> Self {
        match self {
            Self::Clip(_) => Self::Instrument,
            other => other,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VideoLayer {
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub mute: bool,
    #[serde(default)]
    pub solo: bool,
    pub source: LayerSource,
    pub track: usize,
    pub opacity: f32,
    pub center: [f32; 2],
    pub scale: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Song {
    #[serde(default)]
    pub controller: Kit,
    #[serde(default)]
    pub video_layers: Vec<VideoLayer>,
    #[serde(default)]
    pub video_layers_cleared: bool,
    #[serde(default)]
    pub master_scene: usize,
    #[serde(default = "default_scene_depth")]
    pub scene_depth: f32,
    #[serde(default)]
    pub camera_motion: f32,
    #[serde(default = "default_gravity")]
    pub gravity: f32,
    pub version: u32,
    pub bpm: f64,
    pub ticks: u8,
    pub master: f32,
    #[serde(default)]
    pub master_fx: MasterFx,
    #[serde(default)]
    pub returns: TimeFx,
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
    #[serde(
        default = "zero_lengths",
        serialize_with = "write_channels",
        deserialize_with = "read_lengths"
    )]
    pub track_lengths: [u16; MAX_TRACKS],
    #[serde(
        default = "single_columns",
        serialize_with = "write_channels",
        deserialize_with = "read_columns"
    )]
    pub note_columns: [u8; MAX_TRACKS],
    pub rows: Vec<Vec<Cell>>,
}
// Chasm 0.5 originally saved 16 entries. Expand those arrays on read.
fn write_channels<T: Serialize, S: serde::Serializer>(
    values: &[T; MAX_TRACKS],
    s: S,
) -> std::result::Result<S::Ok, S::Error> {
    values.as_slice().serialize(s)
}
fn zero_lengths() -> [u16; MAX_TRACKS] {
    [0; MAX_TRACKS]
}
fn read_lengths<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<[u16; MAX_TRACKS], D::Error> {
    read_channels(d, zero_lengths())
}
fn read_columns<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<[u8; MAX_TRACKS], D::Error> {
    read_channels(d, single_columns())
}
fn read_channels<'de, T: Copy + Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
    mut values: [T; MAX_TRACKS],
) -> std::result::Result<[T; MAX_TRACKS], D::Error> {
    let data = Vec::<T>::deserialize(d)?;
    if !matches!(data.len(), 16 | MAX_TRACKS) {
        return Err(serde::de::Error::custom("Invalid channel array length"));
    }
    values[..data.len()].copy_from_slice(&data);
    Ok(values)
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub it: Option<it::ItCell>,
    /// A recorded release for just the first column. Manual OFF releases a chord.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub primary_only: bool,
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
            it: None,
            primary_only: false,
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
pub struct Still {
    pub title: String,
    pub path: String,
    pub size: [usize; 2],
    #[serde(default)]
    pub notes_only: bool,
    #[serde(skip)]
    pub rgba: Arc<[u8]>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Track {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<Still>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    visuals: std::collections::BTreeMap<LayerSource, VisualParams>,
    pub name: String,
    pub mute: bool,
    pub solo: bool,
    pub volume: f32,
    pub pan: f32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub surround: bool,
    pub sends: [f32; 2],
    pub effects: Vec<Effect>,
}
impl Track {
    pub fn visual_params(&self, source: LayerSource) -> VisualParams {
        self.visuals
            .get(&source.settings_key())
            .copied()
            .unwrap_or_default()
    }

    pub fn set_visual_params(&mut self, source: LayerSource, params: VisualParams) {
        if params == VisualParams::default() {
            self.visuals.remove(&source.settings_key());
        } else {
            self.visuals.insert(source.settings_key(), params);
        }
    }
}
impl Default for Track {
    fn default() -> Self {
        Self {
            name: String::new(),
            visuals: Default::default(),
            picture: None,
            mute: false,
            solo: false,
            volume: 0.72,
            pan: 0.,
            surround: false,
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
    #[serde(default)]
    pub params: TimeFx,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reverb {
    #[default]
    Classic,
    Studio,
    Plate,
    Hall,
    Cathedral,
}

/// Both the shared sends and each insert retain their own settings when the
/// insert type changes. Delay divisions are expressed in 24 PPQN MIDI ticks.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TimeFx {
    pub reverb: Reverb,
    pub predelay_ms: f32,
    pub diffusion: f32,
    pub delay_ticks: u8,
    pub feedback: f32,
    pub tone: f32,
    pub room_size: f32,
    pub decay: f32,
    pub damping: f32,
}

impl Default for TimeFx {
    fn default() -> Self {
        Self {
            reverb: Reverb::Classic,
            predelay_ms: 0.,
            diffusion: 0.65,
            delay_ticks: 12,
            feedback: 0.46,
            tone: 1.,
            room_size: 1.,
            decay: 0.94,
            damping: 0.3,
        }
    }
}

impl TimeFx {
    pub fn select_reverb(&mut self, model: Reverb) {
        self.reverb = model;
        (
            self.room_size,
            self.decay,
            self.damping,
            self.predelay_ms,
            self.diffusion,
        ) = match model {
            Reverb::Classic => (1., 0.94, 0.3, 0., 0.65),
            Reverb::Studio => (0.75, 0.65, 0.48, 4., 0.5),
            Reverb::Plate => (1., 0.87, 0.18, 12., 0.94),
            Reverb::Hall => (1.2, 0.88, 0.42, 24., 0.78),
            Reverb::Cathedral => (1.55, 0.94, 0.56, 42., 0.88),
        };
    }

    pub const DIVISIONS: [(u8, &'static str); 9] = [
        (3, "1/32"),
        (4, "1/16 triplet"),
        (6, "1/16"),
        (8, "1/8 triplet"),
        (9, "1/16 dotted"),
        (12, "1/8"),
        (16, "1/4 triplet"),
        (18, "1/8 dotted"),
        (24, "1/4"),
    ];

    pub fn delay_seconds(&self, bpm: f32) -> f32 {
        f32::from(self.delay_ticks) * 2.5 / bpm
    }

    fn valid(&self) -> bool {
        Self::DIVISIONS.iter().any(|&(n, _)| n == self.delay_ticks)
            && (0.0..=0.98).contains(&self.feedback)
            && (0.0..=1.0).contains(&self.tone)
            && (0.25..=2.0).contains(&self.room_size)
            && (0.0..=0.99).contains(&self.decay)
            && (0.0..=0.98).contains(&self.damping)
            && (0.0..=160.).contains(&self.predelay_ms)
            && (0.0..=1.).contains(&self.diffusion)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Sampler,
    Video,
    Analog,
    Kick,
    Snare,
    Hat,
    Clap,
    Kit808,
    Kit909,
    Drum808(Drum),
    Drum909(Drum),
    Acid,
    Tines,
    Glass,
    Strings,
    Midi,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Drum {
    Kick,
    Snare,
    ClosedHat,
    OpenHat,
    Clap,
    Tom,
    Rim,
    Cowbell,
    Ride,
    PedalHat,
    LowTom,
    HighTom,
    Crash,
    LowConga,
    MidConga,
    HighConga,
    Maracas,
    Clave,
}

/// Independent settings for a kit piece. Key by drum, never by choke slot.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DrumParams {
    pub volume: f32,
    pub pan: f32,
    pub pitch: f32,
    pub decay: f32,
    pub tone: f32,
    pub drive: f32,
    pub sends: [f32; 2],
    pub mute: bool,
}

impl DrumParams {
    pub fn preset(kind: Kind, drum: Drum) -> Self {
        let hard = matches!(kind, Kind::Kit909 | Kind::Drum909(_));
        Self {
            volume: 1.,
            pan: 0.,
            pitch: 0.,
            decay: drum.decay(hard),
            tone: if hard { 0.72 } else { 0.5 },
            drive: if hard { 0.46 } else { 0.14 },
            sends: [0.; 2],
            mute: false,
        }
    }

    fn valid(self) -> bool {
        (0.0..=2.).contains(&self.volume)
            && (-1.0..=1.).contains(&self.pan)
            && (-48.0..=48.).contains(&self.pitch)
            && (0.035..=4.).contains(&self.decay)
            && [self.tone, self.drive, self.sends[0], self.sends[1]]
                .iter()
                .all(|v| (0.0..=1.).contains(v))
    }
}

impl Drum {
    pub fn decay(self, hard: bool) -> f32 {
        match self {
            Drum::Kick => {
                if hard {
                    0.58
                } else {
                    1.65
                }
            }
            Drum::Snare => {
                if hard {
                    0.38
                } else {
                    0.28
                }
            }
            Drum::ClosedHat => {
                if hard {
                    0.12
                } else {
                    0.09
                }
            }
            Drum::OpenHat => {
                if hard {
                    0.75
                } else {
                    0.58
                }
            }
            Drum::Clap => 0.39,
            Drum::LowTom | Drum::Tom | Drum::HighTom => 0.72,
            Drum::Rim => 0.11,
            Drum::Cowbell => 0.48,
            Drum::Ride => 1.8,
            Drum::PedalHat => 0.16,
            Drum::Crash => 1.35,
            Drum::LowConga | Drum::MidConga | Drum::HighConga => 0.42,
            Drum::Maracas => 0.19,
            Drum::Clave => 0.12,
        }
    }

    // Both kits fit in the controller's sixteen one-shot voices. All hats
    // share one voice, so the closed or pedal hat cuts off the open hat.
    pub fn slot(self) -> usize {
        match self {
            Self::Kick => 0,
            Self::Rim => 1,
            Self::Snare => 2,
            Self::Clap => 3,
            Self::ClosedHat | Self::PedalHat | Self::OpenHat => 4,
            Self::LowTom => 5,
            Self::Tom => 6,
            Self::HighTom => 7,
            Self::Crash => 8,
            Self::Cowbell => 9,
            Self::Ride => 10,
            Self::LowConga => 11,
            Self::MidConga => 12,
            Self::HighConga => 13,
            Self::Maracas => 14,
            Self::Clave => 15,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Kick => "Kick",
            Self::Snare => "Snare",
            Self::ClosedHat => "Closed hat",
            Self::OpenHat => "Open hat",
            Self::Clap => "Clap",
            Self::Tom => "Mid tom",
            Self::Rim => "Rim",
            Self::Cowbell => "Cowbell",
            Self::Ride => "Ride",
            Self::PedalHat => "Pedal hat",
            Self::LowTom => "Low tom",
            Self::HighTom => "High tom",
            Self::Crash => "Crash",
            Self::LowConga => "Low conga",
            Self::MidConga => "Mid conga",
            Self::HighConga => "High conga",
            Self::Maracas => "Maracas",
            Self::Clave => "Claves",
        }
    }
}

impl Kind {
    // Match noistracker4, including its non-GM cowbell assignment.
    pub fn drum_map(self) -> &'static [(u8, Drum)] {
        use Drum::*;
        match self {
            Self::Kit808 => &[
                (36, Kick),
                (37, Rim),
                (38, Snare),
                (39, Clap),
                (42, ClosedHat),
                (43, LowTom),
                (44, PedalHat),
                (46, OpenHat),
                (47, Tom),
                (49, Crash),
                (50, HighTom),
                (51, Cowbell),
                (62, LowConga),
                (63, MidConga),
                (64, HighConga),
                (70, Maracas),
                (75, Clave),
            ],
            Self::Kit909 => &[
                (36, Kick),
                (37, Rim),
                (38, Snare),
                (39, Clap),
                (42, ClosedHat),
                (43, LowTom),
                (46, OpenHat),
                (47, Tom),
                (49, Crash),
                (50, HighTom),
                (51, Ride),
            ],
            _ => &[],
        }
    }

    pub fn mapped_drum(self, note: u8) -> Option<Drum> {
        let map = self.drum_map();
        if map.is_empty() {
            return None;
        }
        Some(
            map.iter()
                .find(|(key, _)| *key == note)
                .map_or(Drum::Kick, |(_, drum)| *drum),
        )
    }

    pub fn percussion(self) -> bool {
        matches!(
            self,
            Self::Kick
                | Self::Snare
                | Self::Hat
                | Self::Clap
                | Self::Kit808
                | Self::Kit909
                | Self::Drum808(_)
                | Self::Drum909(_)
        )
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoResolution {
    #[default]
    Compact,
    Standard,
    Hd,
    FullHd,
}

impl VideoResolution {
    pub const fn size(self) -> [usize; 2] {
        match self {
            Self::Compact => [512, 288],
            Self::Standard => [960, 540],
            Self::Hd => [1280, 720],
            Self::FullHd => [1920, 1080],
        }
    }

    pub const fn frame_bytes(self) -> usize {
        let [w, h] = self.size();
        w * h * 3
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CameraMode {
    Live,
    Notes,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Video {
    #[serde(default)]
    pub resolution: VideoResolution,
    pub title: String,
    pub creator: String,
    pub license: String,
    pub license_url: String,
    pub page: String,
    pub path: String,
    #[serde(skip)]
    pub pixels: Arc<[u8]>,
}
impl Video {
    pub fn frames(&self) -> usize {
        self.pixels.len() / self.resolution.frame_bytes()
    }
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Nna {
    #[default]
    Cut,
    Continue,
    Off,
    Fade,
}
impl Nna {
    pub const ALL: [Self; 4] = [Self::Cut, Self::Continue, Self::Off, Self::Fade];
}

fn default_fadeout() -> u16 {
    32
}

/// Absolute sample frames, with an exclusive end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SampleLoop {
    pub start: usize,
    pub end: usize,
    pub ping_pong: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Instrument {
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub drums: std::collections::BTreeMap<Drum, DrumParams>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drum_solo: Option<Drum>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub it: Option<it::ItSample>,
    #[serde(default)]
    pub nna: Nna,
    /// IT units. Each tick subtracts fadeout / 1024 from a fading voice.
    #[serde(default = "default_fadeout")]
    pub fadeout: u16,
    #[serde(default = "default_drive")]
    pub drive: f32,
    #[serde(default)]
    pub square_mix: f32,
    #[serde(default)]
    pub brightness: f32,
    #[serde(default)]
    pub filter_env: FilterEnvelope,
    #[serde(default)]
    pub sample_filter: bool,
    pub name: String,
    pub kind: Kind,
    pub sample: Option<Sample>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<Video>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<CameraMode>,
    /// Alternate soundtrack. The active engine always reads sample.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_audio: Option<Sample>,
    /// Normalized source rectangle [left, top, right, bottom].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_crop: Option<[f32; 4]>,
    #[serde(default)]
    pub video_start: u16,
    #[serde(default)]
    pub video_end: u16,
    #[serde(default)]
    pub video_reverse: bool,
    #[serde(default)]
    pub video_loop: bool,
    #[serde(default)]
    pub video_beats: u8,
    #[serde(default)]
    pub video_pitch: f32,
    #[serde(default = "full_blend")]
    pub video_blend: f32,
    pub device: String,
    pub channel: u8,
    pub program: u8,
    pub reverse: bool,
    pub looping: bool,
    #[serde(default)]
    pub loop_from: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_end: Option<usize>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ping_pong: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sustain_loop: Option<SampleLoop>,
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
fn default_drive() -> f32 {
    0.38
}
fn full_blend() -> f32 {
    1.
}
impl Default for Instrument {
    fn default() -> Self {
        Self {
            drums: Default::default(),
            drum_solo: None,
            nna: Nna::Cut,
            it: None,
            fadeout: default_fadeout(),
            filter_env: FilterEnvelope::default(),
            drive: default_drive(),
            square_mix: 0.,
            brightness: 0.65,
            sample_filter: false,
            name: "Analog".into(),
            kind: Kind::Analog,
            sample: None,
            video: None,
            camera: None,
            video_audio: None,
            video_crop: None,
            video_start: 0,
            video_end: 0,
            video_reverse: false,
            video_loop: false,
            video_beats: 0,
            video_pitch: 0.,
            video_blend: 1.,
            device: String::new(),
            channel: 0,
            program: 128,
            reverse: false,
            looping: false,
            loop_from: 0,
            loop_end: None,
            ping_pong: false,
            sustain_loop: None,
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
    pub fn drum_params(&self, drum: Drum) -> DrumParams {
        self.drums
            .get(&drum)
            .copied()
            .unwrap_or_else(|| DrumParams::preset(self.kind, drum))
    }

    pub fn preset(kind: Kind) -> Self {
        let mut i = Self {
            kind,
            name: format!("{kind:?}"),
            ..Self::default()
        };
        match kind {
            Kind::Kit808 | Kind::Kit909 => {
                let hard = kind == Kind::Kit909;
                i.name = if hard { "909 kit" } else { "808 kit" }.into();
                let base = DrumParams::preset(kind, Drum::Kick);
                i.decay = 1.;
                i.brightness = base.tone;
                i.drive = base.drive;
                i.release = 0.04;
            }
            Kind::Drum808(drum) | Kind::Drum909(drum) => {
                let hard = matches!(kind, Kind::Drum909(_));
                i.name = format!("{} {}", if hard { "909" } else { "808" }, drum.label());
                let base = DrumParams::preset(kind, drum);
                i.decay = base.decay;
                i.brightness = base.tone;
                i.drive = base.drive;
                i.release = 0.04;
            }
            Kind::Acid => {
                i.resonance = 0.78;
                i.cutoff = 620.;
                i.attack = 0.002;
                i.decay = 0.32;
                i.sustain = 0.42;
                i.release = 0.065;
                i.filter_env = FilterEnvelope {
                    depth: 1.,
                    attack: 0.002,
                    decay: 0.19,
                    sustain: 0.,
                    release: 0.07,
                };
            }
            Kind::Tines | Kind::Glass => {
                let bell = kind == Kind::Glass;
                i.attack = 0.002;
                i.decay = if bell { 2.5 } else { 1.4 };
                i.release = if bell { 1.6 } else { 0.24 };
                i.sustain = if bell { 0. } else { 0.2 };
                i.cutoff = 9400.;
                i.resonance = 0.;
            }
            Kind::Strings => {
                i.attack = 0.24;
                i.sustain = 0.8;
                i.release = 1.2;
                i.detune = 9.;
                i.lfo = 0.24;
                i.cutoff = 3200.;
                i.resonance = 0.04;
            }
            Kind::Sampler | Kind::Video => {
                i.attack = 0.;
                i.sustain = 1.;
            }
            _ => {}
        }
        i
    }
}

fn default_gravity() -> f32 {
    0.55
}

fn default_scene_depth() -> f32 {
    0.72
}

impl Song {
    pub fn add_video_layer(&mut self, track: usize) {
        if track < self.tracks.len() && !self.video_layers.iter().any(|l| l.track == track) {
            let source = if self.instruments[track].video.is_some()
                || self.instruments[track].camera.is_some()
            {
                LayerSource::Instrument
            } else {
                LayerSource::Orbit
            };
            self.video_layers_cleared = false;
            self.video_layers.push(VideoLayer {
                pinned: false,
                mute: false,
                solo: false,
                source,
                track,
                opacity: if self.video_layers.is_empty() {
                    1.
                } else {
                    0.65
                },
                center: [0.5; 2],
                scale: 1.,
            });
        }
    }

    pub fn track_limit(&self) -> Option<&'static str> {
        if self.tracks.len() >= MAX_TRACKS {
            Some("64-track limit reached")
        } else if self.instruments.len() >= 256 {
            Some("This project already uses all 256 instrument slots")
        } else {
            None
        }
    }

    /// The first N instrument indices belong to tracks. Imported songs may
    /// already use the next index, so relocate that sound and its references.
    pub fn add_track(&mut self) -> Option<usize> {
        if self.track_limit().is_some() {
            return None;
        }
        let ch = self.tracks.len();
        let spare = self.instruments.len();
        let mut sound = Instrument::preset(Kind::Analog);
        sound.channel = (ch % 16) as u8;
        let mut track = Track::default();
        track.name.clone_from(&sound.name);
        self.tracks.push(track);
        self.instruments.push(sound);
        self.instruments.swap(ch, spare);
        for layer in &mut self.video_layers {
            if layer.source == LayerSource::Clip(ch) {
                layer.source = LayerSource::Clip(spare);
            }
        }
        for pattern in &mut self.patterns {
            pattern.track_lengths[ch] = 0;
            pattern.note_columns[ch] = 1;
            for row in &mut pattern.rows {
                if ch != spare {
                    for cell in row.iter_mut() {
                        if cell.instrument == ch {
                            cell.instrument = spare;
                        }
                    }
                }
                row.push(Cell {
                    instrument: ch,
                    ..Default::default()
                });
            }
        }
        Some(ch)
    }

    pub fn blank() -> Self {
        use Kind::*;
        let instruments: Vec<_> = [
            Kick, Snare, Hat, Acid, Analog, Clap, Sampler, Midi, Tines, Glass, Strings, Analog,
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
            controller: Kit::default(),
            version: 1,
            bpm: 125.,
            ticks: 6,
            master: 0.75,
            master_fx: MasterFx::default(),
            scene_depth: default_scene_depth(),
            camera_motion: 0.,
            gravity: default_gravity(),
            video_layers: Vec::new(),
            video_layers_cleared: false,
            master_scene: 1,
            returns: TimeFx::default(),
            midi_clock: true,
            patterns: vec![Pattern::new(32, 16)],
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
        ensure!(
            self.controller.root < 12
                && self
                    .controller
                    .tracks
                    .iter()
                    .flatten()
                    .all(|&ch| ch < self.tracks.len()),
            "Invalid controller mapping"
        );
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
        ensure!(unit(&self.gravity), "Invalid gravity");
        ensure!(unit(&self.camera_motion), "Invalid camera motion");
        ensure!(unit(&self.scene_depth), "Invalid scene depth");
        ensure!(unit(&self.master), "Invalid master level");
        ensure!(self.returns.valid(), "Invalid send settings");
        ensure!(self.master_scene <= 18, "Invalid master scene");
        let mut used = [false; MAX_TRACKS];
        for layer in &self.video_layers {
            ensure!(
                layer.track < self.tracks.len()
                    && !used[layer.track]
                    && unit(&layer.opacity)
                    && layer.center.iter().all(unit)
                    && (0.1..=2.).contains(&layer.scale),
                "Invalid video layer"
            );
            if layer.source == LayerSource::Picture {
                ensure!(self.tracks.get(layer.track).is_some_and(|t| t.picture.is_some()), "Missing track picture");
            }
            if let LayerSource::Clip(id) = layer.source {
                ensure!(id < self.instruments.len(), "Invalid video instrument");
            }
            used[layer.track] = true;
        }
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
                t.visuals
                    .iter()
                    .all(|(source, p)| !matches!(source, LayerSource::Clip(_))
                        && (2..=4).contains(&p.grade.colors)
                        && [
                            p.grade.mix,
                            p.beat_zoom,
                            p.drift,
                            p.ghost,
                            p.soft_edges,
                            p.clip_mirror,
                            p.clip_datamosh
                        ]
                        .iter()
                        .all(unit)
                        && [p.response, p.shape, p.detail]
                            .iter()
                            .all(|v| (0.0..=2.).contains(v))),
                "Invalid track visual settings"
            );
            ensure!(
                t.effects.len() <= 4
                    && t.effects
                        .iter()
                        .all(|e| unit(&e.amount) && e.params.valid())
                    && unit(&t.volume)
                    && unit(&t.pan.abs())
                    && t.sends.iter().all(unit),
                "Invalid mixer settings"
            );
        }
        for i in &self.instruments {
            let mapped = |drum: Drum| i.kind.drum_map().iter().any(|&(_, d)| d == drum);
            ensure!(
                i.drum_solo.is_none_or(mapped)
                    && i.drums.iter().all(|(&d, p)| mapped(d) && p.valid()),
                "Invalid drum settings for {}",
                i.name
            );
            ensure!(
                i.video_crop.is_none_or(|b| {
                    b.iter().all(unit) && b[0] < b[2] && b[1] < b[3]
                }) && i.video_start < 120
                    && i.video_end <= 120
                    && (i.video_end == 0 || i.video_start < i.video_end)
                    && matches!(i.video_beats, 0 | 2 | 4 | 8 | 16)
                    && unit(&i.video_blend)
                    && i.video_pitch.abs() <= 48.
                    && i.channel < 16
                    && i.program <= 128
                    && unit(&i.start)
                    && unit(&i.end)
                    && i.end > i.start
                    && i.pitch.abs() <= 48.
                    && i.detune.abs() <= 100.
                    && unit(&i.lfo)
                    && unit(&i.drive)
                    && unit(&i.square_mix)
                    && unit(&i.brightness)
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
            params: TimeFx::default(),
        });
        for section in 0..2 {
            let mut p = Pattern::new(32, s.tracks.len());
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
    loop_row: Option<usize>,
    break_row: Option<usize>,
    loop_jumps: u16,
    tempo: Option<f64>,
    speed: Option<u8>,
    tracks: [TrackClock; MAX_TRACKS],
    track_count: usize,
    last_pattern: Option<usize>,
    queued: Option<usize>,
    one_shot: Option<usize>,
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
            loop_row: None,
            break_row: None,
            loop_jumps: 0,
            tempo: None,
            speed: None,
            tracks: [TrackClock::default(); MAX_TRACKS],
            track_count: 0,
            last_pattern: None,
            queued: None,
            one_shot: None,
        }
    }
    pub fn queue_pattern(&mut self, pattern: usize) {
        self.queued = Some(pattern);
    }
    pub fn order_position(&self) -> Option<usize> {
        self.pattern
            .or(self.one_shot)
            .is_none()
            .then_some(self.order)
    }

    pub fn tempo(&self, s: &Song) -> f64 {
        self.tempo.unwrap_or(s.bpm)
    }

    /// Phase in BPM-samples preserves fractional ticks across live tempo edits.
    pub fn advance(&mut self, s: &Song, rate: u32) -> Option<Tick> {
        let threshold = rate as f64 * 2.5;
        if !self.first && self.phase < threshold {
            self.phase += self.tempo(s);
            return None;
        }
        if !self.first {
            self.phase -= threshold;
        }
        self.first = false;
        self.order %= s.order.len();
        let mut pattern = self
            .pattern
            .or(self.one_shot)
            .unwrap_or(s.order[self.order])
            .min(s.patterns.len() - 1);
        let mut wrapped = false;
        if self.tick >= self.speed.unwrap_or(s.ticks) {
            self.tick = 0;
            if self.break_row.is_some() {
                self.row = s.patterns[pattern].length();
            } else if let Some(target) = self.loop_row.take() {
                self.row = target;
                for clock in &mut self.tracks {
                    clock.seek(target);
                }
            } else {
                self.row += 1;
            }
        }
        if self.row >= s.patterns[pattern].length() {
            self.row = 0;
            self.tick = 0;
            let queued = self.queued.take().filter(|&p| p < s.patterns.len());
            if let Some(current) = &mut self.pattern {
                if let Some(next) = queued {
                    *current = next;
                    pattern = next;
                }
            } else {
                self.one_shot = None;
                let next = (self.order + 1) % s.order.len();
                if let Some(target) = queued {
                    // Cue the next occurrence. An unlisted pattern plays once
                    // before resuming the original sequence.
                    if let Some(index) = (next..s.order.len())
                        .chain(0..next)
                        .find(|&i| s.order[i] == target)
                    {
                        self.order = index;
                    } else {
                        self.one_shot = Some(target);
                    }
                } else {
                    self.order = next;
                }
                pattern = self.one_shot.unwrap_or(s.order[self.order]);
            }
            wrapped = self.order == 0 && self.one_shot.is_none();
            self.loop_row = None;
            self.loop_jumps = 0;
            if let Some(target) = self.break_row.take() {
                self.row = if target < s.patterns[pattern].length() {
                    target
                } else {
                    0
                };
                for clock in &mut self.tracks {
                    clock.reset_position();
                    clock.seek(self.row);
                }
                self.last_pattern = Some(pattern);
            }
        }
        let p = &s.patterns[pattern];
        let mut track_rows = [0; MAX_TRACKS];
        let mut retriggers = [None; MAX_TRACKS];
        for (ch, clock) in self.tracks.iter_mut().enumerate().take(s.tracks.len()) {
            if ch >= self.track_count && self.last_pattern.is_some() {
                // A track added mid-row must follow the current playhead.
                *clock = TrackClock::default();
                clock.seek(self.row % p.track_length(ch));
                clock.begin_row(p.track_length(ch));
            } else if self.tick == 0 {
                if self.last_pattern != Some(pattern) {
                    clock.reset_position();
                }
                clock.begin_row(p.track_length(ch));
            }
            // A live resize may remove the current row between two ticks.
            let r = clock.row.min(p.rows.len() - 1);
            track_rows[ch] = r as u8;
            let cell = p.rows[r][ch];
            if self.tick == 0 {
                match cell.fx {
                    b'A' if cell.value != 0 => self.speed = Some(cell.value),
                    b'T' => {
                        if cell.value != 0 {
                            clock.tempo = cell.value;
                        }
                        if clock.tempo >= 32 {
                            self.tempo = Some(f64::from(clock.tempo));
                        }
                    }
                    b'C' if cell.it.is_some() => self.break_row = Some(usize::from(cell.value)),
                    b'S' if cell.it.is_some()
                        && cell.value >> 4 == 11
                        && self.loop_jumps < 4096 =>
                    {
                        // Bound conflicting nested loops so offline renders terminate.
                        if let Some(target) = clock.song_loop(cell.value & 15) {
                            self.loop_row = Some(target);
                            self.loop_jumps += 1;
                        }
                    }
                    _ => {}
                }
            }
            if self.tick != 0
                && cell.fx == b'T'
                && cell.it.is_some()
                && (1..32).contains(&clock.tempo)
            {
                let delta = f64::from(clock.tempo & 15) * if clock.tempo < 16 { -1. } else { 1. };
                self.tempo = Some((self.tempo.unwrap_or(s.bpm) + delta).clamp(32., 255.));
            }
            retriggers[ch] = clock.tick(cell, self.tick == 0);
        }
        self.phase += self.tempo(s);
        self.last_pattern = Some(pattern);
        self.track_count = s.tracks.len();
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

#[cfg(test)]
mod time_fx_tests {
    use super::*;

    #[test]
    fn old_projects_load_and_new_projects_keep_independent_send_and_insert_settings() {
        let mut legacy = serde_json::to_value(Song::default()).unwrap();
        legacy.as_object_mut().unwrap().remove("returns");
        legacy["tracks"][3]["effects"][0]
            .as_object_mut()
            .unwrap()
            .remove("params");
        let mut song: Song = serde_json::from_value(legacy).unwrap();
        assert_eq!(song.returns, TimeFx::default());
        let insert = &mut song.tracks[3].effects[0];
        assert_eq!(insert.params, TimeFx::default());
        insert.kind = FxKind::Delay;
        insert.params.delay_ticks = 18;
        song.returns.feedback = 0.22;
        song.returns.damping = 0.82;
        let mut loaded: Song = serde_json::from_slice(&serde_json::to_vec(&song).unwrap()).unwrap();
        loaded.validate().unwrap();
        assert_eq!(loaded.returns, song.returns);
        assert_eq!(
            loaded.tracks[3].effects[0].params,
            song.tracks[3].effects[0].params
        );
        loaded.tracks[3].effects[0].params.delay_ticks = 0;
        assert!(loaded.validate().is_err());
        loaded.tracks[3].effects.clear();
        loaded.returns.feedback = 1.;
        assert!(loaded.validate().is_err());
    }
}
