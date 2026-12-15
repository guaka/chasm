//! Read-only stage inputs for live playback and sample-clock-driven export.
use super::*;
use engine::MAX_TRACKS;

pub const FPS: u32 = 30;
pub(crate) const RATE: u32 = 48000;

pub trait SceneSignal {
    fn playing(&self) -> bool;
    fn visual_beats(&self) -> f32;
    fn track_meter(&self, track: usize) -> f32;
    fn visual_track(&self, track: usize) -> [f32; 256];
    fn track_video_position(&self, track: usize) -> Option<(usize, usize)>;
    fn audition_video_position(&self) -> Option<(usize, usize)> {
        None
    }
}

impl SceneSignal for Player {
    fn playing(&self) -> bool {
        self.position().is_some()
    }
    fn visual_beats(&self) -> f32 {
        self.visual_beats()
    }
    fn track_meter(&self, track: usize) -> f32 {
        self.track_meter(track)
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
    pub sample: u64,
    pub beats: f64,
    playing: bool,
    scope: Vec<[f32; 256]>,
    head: usize,
    peaks: [f32; MAX_TRACKS],
    clips: [usize; MAX_TRACKS],
    idle: Voice,
}

impl SceneSignal for Frame {
    fn playing(&self) -> bool {
        self.playing
    }
    fn visual_beats(&self) -> f32 {
        self.beats as f32
    }
    fn track_meter(&self, track: usize) -> f32 {
        self.peaks[track]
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
            sample: 0,
            beats: 0.,
            playing: true,
            scope: vec![[0.; 256]; song.tracks.len()],
            head: 0,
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
