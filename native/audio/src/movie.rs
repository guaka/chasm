//! Read-only stage inputs for live playback and sample-clock-driven export.
use super::*;
use engine::MAX_TRACKS;

pub const FPS: u32 = 30;
pub(crate) const SILENCE: f32 = 0.0001; // -80 dBFS
pub(crate) const RATE: u32 = 48000;

pub trait SceneSignal {
    fn playing(&self) -> bool;
    fn master_bands(&self) -> [f32; 3] {
        [0.; 3]
    }
    fn visual_beats(&self) -> f32;
    fn track_step(&self, _track: usize) -> Option<(usize, usize)> {
        None
    }
    fn track_meter(&self, track: usize) -> f32;
    fn sounding(&self, track: usize) -> bool {
        self.track_meter(track) > SILENCE
    }
    fn visual_track(&self, track: usize) -> [f32; 256];
    fn track_video_position(&self, track: usize) -> Option<(usize, usize)>;
    fn audition_video_position(&self) -> Option<(usize, usize)> {
        None
    }
}

impl SceneSignal for Player {
    fn master_bands(&self) -> [f32; 3] {
        std::array::from_fn(|i| f32::from_bits(self.metrics.bands[i].load(Relaxed)))
    }
    fn track_step(&self, track: usize) -> Option<(usize, usize)> {
        self.position()
            .map(|(pattern, _)| (pattern, self.track_row(track)))
    }
    fn playing(&self) -> bool {
        self.position().is_some()
    }
    fn visual_beats(&self) -> f32 {
        self.visual_beats()
    }
    fn track_meter(&self, track: usize) -> f32 {
        self.track_meter(track)
    }
    fn sounding(&self, track: usize) -> bool {
        self.metrics.sounding.load(Relaxed) & (1u64 << track) != 0
    }
    fn visual_track(&self, track: usize) -> [f32; 256] {
        self.visual_track(track)
    }
    fn track_video_position(&self, track: usize) -> Option<(usize, usize)> {
        self.track_video_position(track)
    }
    fn audition_video_position(&self) -> Option<(usize, usize)> {
        self.audition_video_position()
    }
}

pub(crate) struct Frame {
    pub row: Option<engine::Tick>,
    pub sample: u64,
    pub beats: f64,
    playing: bool,
    bands: [f32; 3],
    scope: Vec<[f32; 256]>,
    head: usize,
    sounding: u64,
    peaks: [f32; MAX_TRACKS],
    clips: [usize; MAX_TRACKS],
    idle: Voice,
}

impl SceneSignal for Frame {
    fn master_bands(&self) -> [f32; 3] {
        self.bands
    }
    fn track_step(&self, track: usize) -> Option<(usize, usize)> {
        self.row
            .map(|tick| (tick.pattern, tick.track_rows[track] as usize))
    }
    fn playing(&self) -> bool {
        self.playing
    }
    fn visual_beats(&self) -> f32 {
        self.beats as f32
    }
    fn track_meter(&self, track: usize) -> f32 {
        self.peaks[track]
    }
    fn sounding(&self, track: usize) -> bool {
        self.sounding & (1u64 << track) != 0
    }
    fn visual_track(&self, track: usize) -> [f32; 256] {
        std::array::from_fn(|i| self.scope[track][(self.head + i) % 256])
    }
    fn track_video_position(&self, track: usize) -> Option<(usize, usize)> {
        self.clips[track].checked_sub(1).map(|p| (p & 255, p >> 8))
    }
}

impl Frame {
    pub fn new(song: &Song) -> Self {
        Self {
            row: None,
            sample: 0,
            beats: 0.,
            playing: true,
            bands: [0.; 3],
            scope: vec![[0.; 256]; song.tracks.len()],
            head: 0,
            sounding: 0,
            peaks: [0.; MAX_TRACKS],
            clips: [0; MAX_TRACKS],
            idle: Voice::new(RATE),
        }
    }
    pub fn capture(&mut self, song: &Song, mixer: &mut Mixer, playing: bool) -> bool {
        if self.sample.is_multiple_of(4) {
            for layer in &song.video_layers {
                self.scope[layer.track][self.head] = mixer.signal[layer.track];
            }
            self.head = (self.head + 1) % 256;
        }
        if !self.sample.is_multiple_of(u64::from(RATE / FPS)) {
            return false;
        }
        self.playing = playing;
        self.bands = mixer.bands();
        self.sounding = mixer.sounding_tracks();
        self.clips.fill(0);
        mixer.video_frame(&self.idle, &mut self.clips);
        let decay = (-8. / FPS as f32).exp();
        for (peak, measured) in self.peaks.iter_mut().zip(&mut mixer.peaks) {
            *peak = (*peak * decay).max(*measured);
            *measured = 0.;
        }
        true
    }
}
