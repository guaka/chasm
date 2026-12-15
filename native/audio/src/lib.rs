//! CPAL playback and offline mixdown use the same sample-by-sample DSP graph.
mod live;
pub use live::{InputSender, LiveEvent, RowStamp};
mod master;
mod mixer;
mod movie;
pub use movie::{FPS, SceneSignal};
mod voice;
use anyhow::{Context, Result, ensure};
use cpal::{
    FromSample, SampleFormat, SizedSample,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use engine::{Cell, Song, Transport};
use mixer::Mixer;
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    collections::VecDeque,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant},
};
use voice::Voice;

enum Command {
    Snapshot(Box<Song>),
    Live(Box<engine::LiveConfig>),
    Play(Option<usize>),
    QueuePattern(usize),
    Stop,
    Preview(Arc<[f32]>, u32),
    Note(usize, u8),
}

#[derive(Default)]
struct Metrics {
    scope: [[AtomicU32; 16]; 16],
    scope_end: AtomicUsize,
    track_scope: Vec<[[AtomicU32; 16]; 16]>,
    beats: AtomicU32,
    position: AtomicUsize,
    order: AtomicUsize,
    video: AtomicUsize,
    audition_video: AtomicUsize,
    track_video: Vec<AtomicUsize>,
    preview: AtomicUsize,
    rows: Vec<AtomicUsize>,
    peak: AtomicU32,
    reduction: [AtomicU32; 4],
    bands: [AtomicU32; 3],
    sounding: AtomicU64,
    tracks: Vec<AtomicU32>,
    zoom_gains: Vec<AtomicU32>,
    pan_offsets: Vec<AtomicU32>,
    errors: AtomicUsize,
}

struct Runtime {
    live: live::Live,
    commands: Consumer<Command>,
    retired: Producer<Command>,
    metrics: Arc<Metrics>,
    song: Box<Song>,
    mixer: Mixer,
    midi: midi::Sink,
    rate: u32,
    transport: Option<Transport>,
    tail_frames: u32,
    quiet_frames: u32,
    preview: Arc<[f32]>,
    cursor: f64,
    increment: f64,
    audition: Voice,
    past: mixer::nna::Background,
    preview_tick: f64,
    audition_kit: mixer::KitVoices,
    gate: u32,
    samples: usize,
    beats: f64,
}

impl Runtime {
    fn new(song: Song, rate: u32) -> (Self, Player) {
        let (tx, commands) = RingBuffer::new(32);
        let (retired, rx) = RingBuffer::new(32);
        let metrics = Arc::new(Metrics {
            track_scope: (0..engine::MAX_TRACKS)
                .map(|_| Default::default())
                .collect(),
            track_video: (0..engine::MAX_TRACKS)
                .map(|_| Default::default())
                .collect(),
            rows: (0..engine::MAX_TRACKS)
                .map(|_| Default::default())
                .collect(),
            pan_offsets: (0..engine::MAX_TRACKS).map(|_| AtomicU32::new(0)).collect(),
            zoom_gains: (0..engine::MAX_TRACKS)
                .map(|_| AtomicU32::new(1f32.to_bits()))
                .collect(),
            tracks: (0..engine::MAX_TRACKS)
                .map(|_| Default::default())
                .collect(),
            ..Default::default()
        });
        let (mut midi, sent) = midi::Sink::monitored();
        midi.update(&song);
        let (live, controller) = live::Live::new();
        (
            Self {
                commands,
                live,
                retired,
                metrics: metrics.clone(),
                mixer: Mixer::new(&song, rate),
                song: Box::new(song),
                midi,
                rate,
                transport: None,
                tail_frames: 0,
                quiet_frames: 0,
                preview: Arc::default(),
                cursor: 0.,
                increment: 1.,
                audition: Voice::new(rate),
                past: mixer::nna::Background::new(rate),
                preview_tick: 0.,
                audition_kit: mixer::KitVoices::new(rate),
                gate: 0,
                samples: 0,
                beats: 0.,
            },
            Player {
                sent,
                tx,
                controller,
                rx,
                metrics,
                pending: VecDeque::new(),
                stream: None,
                status: String::new(),
            },
        )
    }

    fn begin(&mut self, lead: Duration) {
        self.live.block = Instant::now() + lead;
        for (track, gain) in self.metrics.zoom_gains.iter().enumerate() {
            self.mixer.set_performance(
                track,
                f32::from_bits(gain.load(Relaxed)),
                f32::from_bits(self.metrics.pan_offsets[track].load(Relaxed)),
            );
        }
        self.midi.begin_block(lead, self.rate);
        // Return ownership of both old songs and previews to the UI for
        // destruction. Reserve space *before* taking the corresponding command.
        for _ in 0..self.retired.slots() {
            let Ok(mut cmd) = self.commands.pop() else {
                break;
            };
            match &mut cmd {
                Command::Live(config) => self.configure_live(**config),
                Command::Snapshot(song) => {
                    std::mem::swap(song, &mut self.song);
                    self.mixer.update(&self.song);
                    self.midi.update(&self.song);
                }
                Command::Play(pattern) => {
                    self.reset_live(true);
                    if self.transport.is_some() {
                        self.midi.stop();
                    }
                    self.mixer.reset();
                    self.tail_frames = 0;
                    self.beats = 0.;
                    self.transport = Some(Transport::new(*pattern));
                }
                Command::QueuePattern(pattern) => {
                    if let Some(transport) = &mut self.transport {
                        transport.queue_pattern(*pattern);
                    }
                }
                Command::Stop => {
                    self.reset_live(true);
                    if self.transport.take().is_some() {
                        self.mixer.release();
                        self.tail_frames = self.rate * 30;
                        self.quiet_frames = 0;
                    }
                    self.metrics.position.store(0, Relaxed);
                    self.metrics.order.store(0, Relaxed);
                    self.midi.stop();
                    self.audition.silence();
                    self.past.apply(engine::Nna::Cut);
                    self.audition_kit.clear();
                    self.cursor = self.preview.len() as f64;
                }
                Command::Preview(pcm, sr) => {
                    std::mem::swap(&mut self.preview, pcm);
                    self.increment = *sr as f64 / self.rate as f64;
                    self.cursor = 0.;
                    self.audition.silence();
                    self.past.apply(engine::Nna::Cut);
                    self.audition_kit.clear();
                }
                Command::Note(instrument, note) => {
                    if let Some(inst) = self.song.instruments.get(*instrument) {
                        self.midi.audition(inst, *note);
                        let hit = Cell {
                            note: Some(*note),
                            instrument: *instrument,
                            ..Cell::default()
                        };
                        if inst.kind == engine::Kind::Video {
                            self.past.apply(engine::Nna::Off);
                        } else {
                            self.past.displace(&mut self.audition, None, &self.song);
                        }
                        if self.audition_kit.hit(0, hit, inst) {
                            self.audition.silence();
                        } else {
                            self.audition_kit.clear();
                            self.audition.start(hit, inst);
                        }
                        self.cursor = self.preview.len() as f64;
                        self.gate = if inst.kind == engine::Kind::Video {
                            0
                        } else {
                            self.rate / 3
                        };
                    }
                }
            }
            // Only this thread can consume the reserved slot.
            assert!(self.retired.push(cmd).is_ok());
        }
        self.process_input();
    }

    fn advance(&mut self, frame: usize) {
        if let Some(transport) = &self.transport {
            self.beats += transport.tempo(&self.song) / (60. * self.rate as f64);
        }
        if self.gate > 0 {
            self.gate -= 1;
            if self.gate == 0 {
                self.audition.release_audio();
                self.past.apply(engine::Nna::Off);
                self.midi.end_audition(frame);
            }
        }
        if let Some(tick) = self
            .transport
            .as_mut()
            .and_then(|t| t.advance(&self.song, self.rate))
        {
            self.midi.tick(frame, &self.song, tick);
            self.mixer.tick(&self.song, tick);
            if tick.tick == 0 {
                self.live.row(tick, frame, self.rate);
                let order = self.transport.as_ref().and_then(Transport::order_position);
                self.metrics
                    .order
                    .store(order.map_or(0, |n| n + 1), Relaxed);
                for (dest, row) in self.metrics.rows.iter().zip(tick.track_rows) {
                    dest.store(row as usize, Relaxed);
                }
                self.metrics
                    .position
                    .store(1 + tick.pattern * 256 + tick.row, Relaxed);
            }
        }
    }

    fn fill<T: SizedSample + FromSample<f32>>(
        &mut self,
        buffer: &mut [T],
        channels: usize,
        lead: Duration,
    ) {
        self.begin(lead);
        self.render_block(buffer, channels);
    }

    fn render_block<T: SizedSample + FromSample<f32>>(
        &mut self,
        buffer: &mut [T],
        channels: usize,
    ) {
        let mut peak = 0f32;
        for (frame, out) in buffer.chunks_exact_mut(channels).enumerate() {
            self.advance(frame);
            let mut monitor = 0.;
            if let Some(value) = self.preview.get(self.cursor as usize) {
                monitor += *value * 0.68;
                self.cursor += self.increment;
            }
            monitor += 0.6
                * self
                    .audition
                    .render_at(&self.song.instruments, self.song.bpm);
            let preview = if self.audition_kit.active() {
                if self.transport.is_none() {
                    self.tail_frames = self.rate * 30;
                    self.quiet_frames = 0;
                }
                self.mixer.preview_drums(&mut self.audition_kit, &self.song)
            } else {
                [0.; 2]
            };
            if self.past.active() {
                self.preview_tick += self.song.bpm / (2.5 * self.rate as f64);
                if self.preview_tick >= 1. {
                    self.preview_tick -= 1.;
                    self.past.tick(&self.song);
                }
                monitor += 0.6 * self.past.render(&self.song);
            }
            let mix = if self.transport.is_some() || self.mixer.has_live() {
                self.mixer.render(&self.song)
            } else if self.tail_frames != 0 {
                // Keep the entire routing graph alive so that e.g. a delayed
                // insert can still feed the room. No transport ticks are sent.
                let mix = self.mixer.render(&self.song);
                self.tail_frames -= 1;
                self.quiet_frames = if mix[0].abs().max(mix[1].abs()) < 1e-6 {
                    self.quiet_frames + 1
                } else {
                    0
                };
                // Leave enough silence for consecutive fully wet delay taps.
                // Very high feedback is bounded by a final 50 ms fade.
                if self.quiet_frames >= self.mixer.silence_limit {
                    self.tail_frames = 0;
                }
                let fade = (self.tail_frames as f32 * 20. / self.rate as f32).min(1.);
                mix.map(|x| x * fade)
            } else {
                [0.; 2]
            };
            let [l, r] =
                std::array::from_fn(|i| (mix[i] + monitor + 0.6 * preview[i]).clamp(-0.99, 0.99));
            if self.samples.is_multiple_of(4) {
                let i = self.samples / 4 % 256;
                for layer in &self.song.video_layers {
                    let x = if self.transport.is_some()
                        || self.tail_frames > 0
                        || self.mixer.has_live()
                    {
                        self.mixer.signal[layer.track]
                    } else {
                        0.
                    };
                    self.metrics.track_scope[layer.track][i / 16][i % 16]
                        .store(x.to_bits(), Relaxed);
                }
                self.metrics.scope[i / 16][i % 16].store(((l + r) * 0.5).to_bits(), Relaxed);
            }
            self.samples = self.samples.wrapping_add(1);
            peak = peak.max(l.abs()).max(r.abs());
            out[0] = T::from_sample(if channels == 1 { (l + r) * 0.5 } else { l });
            if channels > 1 {
                out[1] = T::from_sample(r);
            }
            if channels > 2 {
                out[2..].fill(T::from_sample(0.));
            }
        }
        // A single atomic publishes the frame and its instrument together.
        // Valid projects have at most 256 instruments. Zero means no picture.
        self.metrics.audition_video.store(
            self.audition
                .video_frame()
                .map_or(0, |(_, id, frame)| 1 + (frame << 8) + id),
            Relaxed,
        );
        let mut tracks = [0; engine::MAX_TRACKS];
        let video = self.mixer.video_frame(&self.audition, &mut tracks);
        for (dest, frame) in self.metrics.track_video.iter().zip(tracks) {
            dest.store(frame, Relaxed);
        }
        self.metrics.video.store(
            video.map_or(0, |(id, frame)| 1 + (frame << 8) + id),
            Relaxed,
        );
        let cursor = self.cursor as usize;
        self.metrics.preview.store(
            if cursor < self.preview.len() {
                cursor + 1
            } else {
                0
            },
            Relaxed,
        );
        let active = self.transport.is_some() || self.tail_frames > 0 || self.mixer.has_live();
        for (meter, level) in self.metrics.bands.iter().zip(self.mixer.bands()) {
            meter.store(if active { level.to_bits() } else { 0 }, Relaxed);
        }
        for (meter, db) in self.metrics.reduction.iter().zip(self.mixer.reduction) {
            meter.store(
                if self.transport.is_some() || self.tail_frames != 0 {
                    db.to_bits()
                } else {
                    0
                },
                Relaxed,
            );
        }
        self.metrics
            .scope_end
            .store(self.samples.div_ceil(4) % 256, Relaxed);
        self.metrics
            .beats
            .store((self.beats as f32).to_bits(), Relaxed);
        self.metrics.peak.store(peak.to_bits(), Relaxed);
        if self.transport.is_none() && self.tail_frames == 0 && !self.mixer.has_live() {
            self.mixer.clear_activity();
        }
        self.metrics
            .sounding
            .store(self.mixer.sounding_tracks(), Relaxed);
        // Update once per block with instant attack and an exponential falloff.
        let decay = (-8. * buffer.len() as f32 / (channels as f32 * self.rate as f32)).exp();
        for (meter, peak) in self.metrics.tracks.iter().zip(&mut self.mixer.peaks) {
            let previous = f32::from_bits(meter.load(Relaxed));
            meter.store(peak.max(previous * decay).to_bits(), Relaxed);
            *peak = 0.;
        }
    }

    fn fallback(mut self) {
        // Keep a few ms of lead for timestamped output, with bounded catch-up
        // after sleep. Wall time alone drives this path, never UI frame rate.
        let step = Duration::from_millis(2);
        let mut next = Instant::now();
        while !self.commands.is_abandoned() {
            thread::sleep(next.saturating_duration_since(Instant::now()));
            let now = Instant::now();
            if now.duration_since(next) > step {
                next = now;
            }
            next += step;
            self.begin(next.saturating_duration_since(now));
            self.tail_frames = 0;
            // Without a device, keep video instruments and raw previews moving
            // on the same 48 kHz timeline. Pure MIDI skips the audio graph.
            if (self.cursor as usize) < self.preview.len()
                || self.audition.active()
                || self.audition_kit.active()
                || self.past.active()
                || self.mixer.has_live()
                || (self.transport.is_some()
                    && self.song.instruments.iter().any(|i| i.video.is_some()))
            {
                self.render_block(&mut [0f32; 96], 1);
            } else {
                self.mixer.clear_activity();
                self.metrics.sounding.store(0, Relaxed);
                self.metrics.video.store(0, Relaxed);
                self.metrics.audition_video.store(0, Relaxed);
                for track in &self.metrics.track_video {
                    track.store(0, Relaxed);
                }
                self.metrics.preview.store(0, Relaxed);
                self.metrics
                    .beats
                    .store((self.beats as f32).to_bits(), Relaxed);
                for frame in 0..96 {
                    self.advance(frame);
                }
            }
        }
        self.midi.stop();
    }
}

pub struct Player {
    sent: Consumer<midi::Sent>,
    controller: live::Controller,
    pub status: String,
    stream: Option<cpal::Stream>,
    metrics: Arc<Metrics>,
    tx: Producer<Command>,
    rx: Consumer<Command>,
    pending: VecDeque<Command>,
}

impl Player {
    pub fn sent_event(&mut self) -> Option<midi::Sent> {
        self.sent.pop().ok()
    }

    pub fn new(song: Song) -> Self {
        match Self::open(song.clone()) {
            Ok(p) => p,
            Err(e) => {
                let (rt, mut p) = Runtime::new(song, 48000);
                p.status = format!("MIDI only • {e}");
                thread::spawn(move || rt.fallback());
                p
            }
        }
    }

    fn open(song: Song) -> Result<Self> {
        let device = cpal::default_host()
            .default_output_device()
            .context("No output device")?;
        let config = device.default_output_config()?;
        match config.sample_format() {
            SampleFormat::F32 => Self::build::<f32>(song, device, config.into()),
            SampleFormat::I16 => Self::build::<i16>(song, device, config.into()),
            SampleFormat::U16 => Self::build::<u16>(song, device, config.into()),
            SampleFormat::I32 => Self::build::<i32>(song, device, config.into()),
            format => anyhow::bail!("Unsupported audio format {format}"),
        }
    }
    fn build<T: SizedSample + FromSample<f32>>(
        song: Song,
        device: cpal::Device,
        config: cpal::StreamConfig,
    ) -> Result<Self> {
        let channels = config.channels as usize;
        let (mut rt, mut player) = Runtime::new(song, config.sample_rate);
        let metrics = player.metrics.clone();
        // A fresh "now + buffer length" every callback transfers wakeup jitter
        // to MIDI. Map CPAL's playback timeline into monotonic time once, then
        // track changes in its timestamps, re-anchoring after interruptions.
        let mut origin: Option<(cpal::StreamInstant, Instant)> = None;
        let stream = device.build_output_stream(
            &config,
            move |buf: &mut [T], info| {
                let t = info.timestamp();
                let now = Instant::now();
                let nominal = t.playback.duration_since(&t.callback).unwrap_or_default();
                let deadline = origin
                    .and_then(|(first, local)| {
                        local.checked_add(t.playback.duration_since(&first)?)
                    })
                    .filter(|&instant| {
                        instant.saturating_duration_since(now)
                            <= nominal + Duration::from_millis(10)
                            && now.saturating_duration_since(instant) < Duration::from_millis(10)
                    })
                    .unwrap_or_else(|| {
                        origin = Some((t.callback, now));
                        now + nominal
                    });
                let lead = deadline.saturating_duration_since(now);
                rt.fill(buf, channels, lead);
            },
            move |_| {
                metrics.errors.fetch_add(1, Relaxed);
            },
            None,
        )?;
        stream.play()?;
        player.stream = Some(stream);
        player.status = format!("{} Hz • {} ch", config.sample_rate, channels);
        Ok(player)
    }

    pub fn poll(&mut self) {
        while self.rx.pop().is_ok() {}
        while !self.tx.is_full() {
            let Some(cmd) = self.pending.pop_front() else {
                break;
            };
            let _ = self.tx.push(cmd);
        }
    }

    fn send(&mut self, cmd: Command) {
        if matches!(cmd, Command::Snapshot(_))
            && matches!(self.pending.back(), Some(Command::Snapshot(_)))
        {
            self.pending.pop_back();
        }
        self.pending.push_back(cmd);
        self.poll();
    }

    pub fn play(&mut self, pattern: Option<usize>) {
        self.send(Command::Play(pattern))
    }
    /// Change the playing pattern at the next boundary without resetting sound.
    pub fn queue_pattern(&mut self, pattern: usize) {
        self.send(Command::QueuePattern(pattern))
    }
    pub fn stop(&mut self) {
        self.send(Command::Stop)
    }
    pub fn update(&mut self, song: Song) {
        self.send(Command::Snapshot(Box::new(song)))
    }
    pub fn preview(&mut self, pcm: Arc<[f32]>, sample_rate: u32) {
        self.send(Command::Preview(pcm, sample_rate))
    }
    pub fn preview_note(&mut self, instrument: usize, note: u8) {
        self.send(Command::Note(instrument, note))
    }
    /// Instrument ID and absolute video frame of the newest sounding clip.
    pub fn video_frame(&self) -> Option<(usize, usize)> {
        self.video_position()
            .map(|(id, pos)| (id, pos / (48000 / 20)))
    }
    pub fn video_position(&self) -> Option<(usize, usize)> {
        self.metrics
            .video
            .load(Relaxed)
            .checked_sub(1)
            .map(|p| (p & 255, p >> 8))
    }
    pub fn audition_video(&self) -> Option<(usize, usize)> {
        self.audition_video_position()
            .map(|(id, pos)| (id, pos / (48000 / 20)))
    }
    pub fn audition_video_position(&self) -> Option<(usize, usize)> {
        self.metrics
            .audition_video
            .load(Relaxed)
            .checked_sub(1)
            .map(|p| (p & 255, p >> 8))
    }
    pub fn track_video(&self, track: usize) -> Option<(usize, usize)> {
        self.track_video_position(track)
            .map(|(id, pos)| (id, pos / (48000 / 20)))
    }
    pub fn track_video_position(&self, track: usize) -> Option<(usize, usize)> {
        self.metrics
            .track_video
            .get(track)?
            .load(Relaxed)
            .checked_sub(1)
            .map(|p| (p & 255, p >> 8))
    }
    /// Source PCM cursor for a browser preview, absent once playback finishes.
    pub fn preview_position(&self) -> Option<usize> {
        self.metrics.preview.load(Relaxed).checked_sub(1)
    }
    /// Exact entry of the playing order, including repeated patterns.
    pub fn order_position(&self) -> Option<usize> {
        self.metrics.order.load(Relaxed).checked_sub(1)
    }
    pub fn position(&self) -> Option<(usize, usize)> {
        self.metrics
            .position
            .load(Relaxed)
            .checked_sub(1)
            .map(|p| (p / 256, p % 256))
    }
    pub fn track_row(&self, ch: usize) -> usize {
        self.metrics.rows[ch].load(Relaxed)
    }
    pub fn reduction(&self) -> [f32; 4] {
        std::array::from_fn(|i| f32::from_bits(self.metrics.reduction[i].load(Relaxed)))
    }
    pub fn visual_track(&self, track: usize) -> [f32; 256] {
        let start = self.metrics.scope_end.load(Relaxed);
        std::array::from_fn(|offset| {
            let i = (start + offset) % 256;
            f32::from_bits(self.metrics.track_scope[track][i / 16][i % 16].load(Relaxed))
        })
    }
    pub fn visual_beats(&self) -> f32 {
        f32::from_bits(self.metrics.beats.load(Relaxed))
    }
    pub fn visual_signal(&self) -> ([f32; 256], f32) {
        let start = self.metrics.scope_end.load(Relaxed);
        (
            std::array::from_fn(|offset| {
                let i = (start + offset) % 256;
                f32::from_bits(self.metrics.scope[i / 16][i % 16].load(Relaxed))
            }),
            f32::from_bits(self.metrics.beats.load(Relaxed)),
        )
    }
    pub fn meter(&self) -> f32 {
        f32::from_bits(self.metrics.peak.load(Relaxed))
    }
    /// Temporary performance gain, independent of song faders and automation.
    pub fn set_visual_zoom(&self, zoom: &[f32; engine::MAX_TRACKS]) {
        for (target, &scale) in self.metrics.zoom_gains.iter().zip(zoom) {
            let gain = if scale.is_finite() {
                scale.clamp(0.25, 4.).sqrt()
            } else {
                1.
            };
            if target.load(Relaxed) != gain.to_bits() {
                target.store(gain.to_bits(), Relaxed);
            }
        }
    }

    pub fn set_visual_pan(&self, offsets: &[f32; engine::MAX_TRACKS]) {
        for (target, &offset) in self.metrics.pan_offsets.iter().zip(offsets) {
            let pan = if offset.is_finite() {
                offset.clamp(-2., 2.)
            } else {
                0.
            };
            if target.load(Relaxed) != pan.to_bits() {
                target.store(pan.to_bits(), Relaxed);
            }
        }
    }

    pub fn track_meter(&self, track: usize) -> f32 {
        f32::from_bits(self.metrics.tracks[track].load(Relaxed))
    }
    pub fn xruns(&self) -> usize {
        self.metrics.errors.load(Relaxed)
    }
}

/// Render one traversal of the order list plus a two-second release/FX tail.
pub fn export(song: &Song, path: &Path) -> Result<()> {
    render(song, path, false, |_, _| Ok(()))
}

/// Render the order, one empty pattern at the final tempo, then the release.
/// Drive the video encoder and WAV writer from one sample clock. This never
/// opens an audio device or sends events to external MIDI hardware.
pub fn export_frames(
    song: &Song,
    path: &Path,
    frame: impl FnMut(u64, &dyn SceneSignal) -> Result<()>,
) -> Result<()> {
    render(song, path, true, frame)
}

fn movie_timeline(song: &Song) -> Song {
    // Append only to the offline timeline after validation, so even a project
    // using every pattern/order slot can have an outro. The normal transport
    // carries tick phase, speed and tempo across the boundary without reloading
    // the first row. Sample and video payloads are shared through Arc.
    let mut timeline = song.clone();
    let last = *song.order.last().expect("validated nonempty order");
    let blank = engine::Pattern::new(song.patterns[last].length(), song.tracks.len());
    timeline.order.push(timeline.patterns.len());
    timeline.patterns.push(blank);
    timeline
}

#[derive(Clone, Copy)]
pub struct MovieDuration {
    pub arrangement: f64,
    pub total: f64,
}

/// Walk the same transport as export, without synthesizing or sending MIDI.
/// At 102 Hz the maximum tempo (255 BPM) advances one tick per step.
pub fn movie_duration(song: &Song) -> Result<MovieDuration> {
    song.validate()?;
    let timeline = movie_timeline(song);
    let mut transport = Transport::new(None);
    let mut seconds = 2.; // release after the empty pattern
    let mut arrangement = 0.;
    loop {
        if let Some(tick) = transport.advance(&timeline, 102) {
            if tick.wrapped {
                return Ok(MovieDuration {
                    arrangement,
                    total: seconds,
                });
            }
            let tick_seconds = 2.5 / transport.tempo(&timeline);
            if tick.pattern < song.patterns.len() {
                arrangement += tick_seconds;
            }
            seconds += tick_seconds;
            ensure!(
                seconds * f64::from(movie::RATE) * 4. < f64::from(u32::MAX - 128),
                "Song exceeds stereo WAV size limit"
            );
        }
    }
}

fn render(
    song: &Song,
    path: &Path,
    video: bool,
    mut emit: impl FnMut(u64, &dyn SceneSignal) -> Result<()>,
) -> Result<()> {
    use movie::RATE;
    song.validate()?;
    let timeline = video.then(|| movie_timeline(song));
    let song = timeline.as_ref().unwrap_or(song);
    let frames = song
        .order
        .iter()
        .map(|&i| song.patterns[i].length())
        .sum::<usize>() as f64
        * song.ticks as f64
        * 2.5
        * RATE as f64
        / song.bpm;
    ensure!(
        frames + 2. * (RATE as f64) < (u32::MAX as f64 - 128.) / 4.,
        "Song exceeds stereo WAV size limit"
    );
    let mut wav = hound::WavWriter::create(
        path,
        hound::WavSpec {
            channels: 2,
            sample_rate: RATE,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    let mut transport = Transport::new(None);
    let mut mixer = Mixer::new(song, RATE);
    let mut tail = None;
    let mut scene = video.then(|| movie::Frame::new(song));
    loop {
        if let Some(left) = tail {
            if left == 0 {
                break;
            }
            tail = Some(left - 1);
        } else if let Some(tick) = transport.advance(song, RATE) {
            if tick.wrapped {
                tail = Some(RATE * 2 - 1);
                mixer.release();
            } else {
                if tick.tick == 0
                    && let Some(frame) = &mut scene
                {
                    frame.row = Some(tick);
                }
                mixer.tick(song, tick);
            }
        }
        let stereo = mixer.render(song);
        if let Some(frame) = &mut scene {
            if frame.capture(song, &mut mixer, tail.is_none()) {
                emit(frame.sample / u64::from(RATE / FPS), frame)?;
            }
            if tail.is_none() {
                frame.beats += transport.tempo(song) / (60. * f64::from(RATE));
            }
            frame.sample += 1;
        }
        for x in stereo {
            ensure!(x.is_finite() && x.abs() < 1., "Invalid audio sample");
            wav.write_sample((x * 32767.).round() as i16)?;
        }
    }
    wav.finalize()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::{Instrument, Kind, Sample};

    #[test]
    fn preview_kit_uses_pan_and_direct_delay_send() {
        let mut song = Song::blank();
        song.instruments[0] = Instrument::preset(Kind::Kit909);
        let mut kick = song.instruments[0].drum_params(engine::Drum::Kick);
        kick.decay = 0.04;
        kick.pan = 1.;
        kick.sends[0] = 0.5;
        song.instruments[0].drums.insert(engine::Drum::Kick, kick);
        song.returns.delay_ticks = 3;
        let (mut rt, mut player) = Runtime::new(song, 48000);
        player.preview_note(0, 36);
        let mut out = vec![0f32; 8000];
        rt.fill(&mut out, 2, Duration::ZERO);
        assert!(out[..4000].as_chunks::<2>().0.iter().all(|[l, _]| *l == 0.));
        assert!(
            out[..4000]
                .as_chunks::<2>()
                .0
                .iter()
                .any(|[_, r]| r.abs() > 0.01)
        );
        assert!(
            out[5760..]
                .as_chunks::<2>()
                .0
                .iter()
                .any(|[l, _]| l.abs() > 0.01)
        );
    }

    #[test]
    fn visual_activity_is_track_local_and_outlives_a_single_sample_by_one_frame() -> Result<()> {
        let mut song = Song::blank();
        song.bpm = 120.;
        song.patterns[0].resize(2, 0, 0);
        for ch in 0..2 {
            song.add_video_layer(ch);
            song.instruments[ch] = Instrument {
                sample: Some(Sample {
                    pcm: Arc::from([0.6]),
                    rate: 48000,
                    ..Default::default()
                }),
                looping: ch == 1,
                ..Instrument::preset(Kind::Sampler)
            };
            song.patterns[0].rows[0][ch].note = Some(60);
        }
        song.patterns[0].rows[1][0].note = Some(60);
        let (mut rt, mut player) = Runtime::new(song.clone(), 48000);
        player.play(None);
        rt.fill(&mut [0f32; 1600], 1, Duration::ZERO);
        assert!(player.sounding(0) && player.sounding(1));
        assert!(player.master_bands().iter().any(|v| *v > 0.));
        rt.fill(&mut [0f32; 1], 1, Duration::ZERO);
        assert!(!player.sounding(0) && player.sounding(1));
        assert!(player.track_meter(0) > 0.);
        rt.fill(&mut [0f32; 4400], 1, Duration::ZERO);
        assert!(player.sounding(0));
        let path = std::env::temp_dir().join(format!("chasm-activity-{}.wav", std::process::id()));
        export_frames(&song, &path, |frame, signal| {
            if frame <= 5 {
                assert!(signal.master_bands().iter().any(|v| *v > 0.));
                assert_eq!(signal.track_step(0), Some((0, usize::from(frame >= 4))));
                assert_eq!(signal.sounding(0), matches!(frame, 0 | 4));
                assert!(signal.sounding(1));
            }
            Ok(())
        })?;
        std::fs::remove_file(path)?;
        Ok(())
    }

    #[test]
    fn visual_zoom_slews_above_full_fader_and_returns_to_unity() {
        let mut song = Song::blank();
        song.tracks[0].volume = 1.;
        song.instruments[0] = Instrument {
            sample: Some(Sample {
                pcm: vec![0.1; 8192].into(),
                rate: 48000,
                ..Default::default()
            }),
            ..Instrument::preset(Kind::Sampler)
        };
        song.patterns[0].rows[0][0].note = Some(60);
        let (mut rt, mut player) = Runtime::new(song, 48000);
        player.play(None);
        let mut block = [0f32; 1200];
        let mut zoom = [1.; engine::MAX_TRACKS];
        rt.fill(&mut block, 1, Duration::ZERO);
        let base = rt.mixer.signal[0];
        assert!(base > 0.);
        for (scale, gain) in [(4., 2.), (1., 1.), (0.25, 0.5), (1., 1.)] {
            zoom[0] = scale;
            player.set_visual_zoom(&zoom);
            let before = rt.mixer.signal[0];
            rt.fill(&mut block[..1], 1, Duration::ZERO);
            assert!((rt.mixer.signal[0] - before).abs() < base * 0.01);
            rt.fill(&mut block, 1, Duration::ZERO);
            assert!((rt.mixer.signal[0] - base * gain).abs() < 0.00001);
        }
        assert_eq!(rt.song.tracks[0].volume, 1.);
    }

    #[test]
    fn sample_accurate_loop_reverse_and_release() {
        let mut song = Song::blank();
        song.bpm = 120.;
        song.instruments[0] = Instrument {
            sample: Some(Sample {
                pcm: Arc::from([0.2, 0.4, 0.6, 0.8]),
                rate: 48000,
                ..Default::default()
            }),
            reverse: true,
            looping: true,
            start: 0.25,
            end: 0.75,
            release: 0.,
            ..Instrument::preset(Kind::Sampler)
        };
        let rows = &mut song.patterns[0].rows;
        rows[1][0].note = Some(60);
        rows[2][0].note = Some(engine::OFF);
        let (mut rt, mut player) = Runtime::new(song, 48000);
        player.play(None);
        let mut out = vec![0f32; 12004];
        rt.fill(&mut out, 1, Duration::ZERO);
        assert!(out[..6000].iter().all(|&x| x == 0.));
        assert!(out[6000] > out[6001] && out[6001] > 0.);
        assert_eq!(out[6000], out[6002]);
        assert!(out[12001..].iter().all(|&x| x == 0.));
        assert!(player.track_meter(0) > 0.);
        assert_eq!(player.track_meter(1), 0.);
        let peak = player.track_meter(0);
        player.stop();
        rt.fill(&mut out, 1, Duration::ZERO);
        assert_eq!(player.position(), None);
        assert!(player.track_meter(0) < peak);
        assert!(out.iter().all(|&x| x == 0.));
    }

    #[test]
    fn stop_keeps_insert_and_send_tails_until_quiet_without_advancing_rows() {
        use engine::{Effect, FxKind, TimeFx};
        let mut song = Song::blank();
        song.bpm = 120.;
        song.master = 1.;
        song.instruments[0] = Instrument {
            sample: Some(Sample {
                rate: 48000,
                pcm: Arc::from([0.5]),
                ..Sample::default()
            }),
            ..Instrument::preset(Kind::Sampler)
        };
        song.patterns[0].rows[0][0] = Cell {
            note: Some(60),
            volume: 127,
            ..Cell::default()
        };
        song.tracks[0].volume = 1.;
        song.tracks[0].sends = [1., 1.];
        song.tracks[0].effects.push(Effect {
            kind: FxKind::Delay,
            amount: 1.,
            params: TimeFx {
                delay_ticks: 3,
                feedback: 0.,
                ..TimeFx::default()
            },
        });
        song.returns.delay_ticks = 6;
        song.returns.feedback = 0.5;
        song.returns.decay = 0.;
        let (mut rt, mut player) = Runtime::new(song, 48000);
        player.play(None);
        let mut output = vec![0f32; 240000];
        rt.fill(&mut output[..512], 1, Duration::ZERO);
        player.stop();
        rt.fill(&mut output[512..16000], 1, Duration::ZERO);
        assert_eq!(player.position(), None);
        assert_eq!(player.order_position(), None);
        assert_eq!(output[3000], 0.5);
        assert!(output[3000 + 1492] > 0.);
        // The mono output averages the left and right send gains (1.0, 0.8).
        assert_eq!(output[9000], 0.45);
        assert_eq!(output[15000], 0.225);
        assert_eq!(player.meter(), 0.5);
        assert_eq!(player.track_meter(0), 0.5);
        rt.fill(&mut output[16000..], 1, Duration::ZERO);
        assert_eq!(rt.tail_frames, 0);
        assert_eq!(output.last(), Some(&0.));
        assert!(player.position().is_none());
    }

    #[test]
    fn retriggers_match_export_and_stop_at_sample_end() {
        let mut song = Song::blank();
        song.bpm = 120.;
        song.patterns[0].resize(1, 1, 5);
        let mut pcm = vec![0.; 3000];
        pcm[0] = 0.8;
        song.instruments[0] = Instrument {
            sample: Some(Sample {
                pcm: pcm.into(),
                rate: 48000,
                ..Default::default()
            }),
            ..Instrument::preset(Kind::Sampler)
        };
        song.patterns[0].rows[0][0] = Cell {
            note: Some(60),
            volume: 127,
            fx: engine::RETRIG,
            value: 0x72,
            ..Cell::default()
        };
        let (mut rt, mut player) = Runtime::new(song.clone(), 48000);
        player.play(None);
        let mut out = vec![0f32; 6000];
        rt.fill(&mut out, 1, Duration::ZERO);
        assert!(out[0] > 0.);
        assert_eq!(out[2000], out[0] / 2.);
        assert_eq!(out[4000], out[0] / 4.);
        let path = std::env::temp_dir().join(format!("chasm-q-{}.wav", std::process::id()));
        export(&song, &path).unwrap();
        let mut reader = hound::WavReader::open(&path).unwrap();
        assert_eq!(reader.duration(), 6000 + 96000);
        let hits: Vec<_> = reader
            .samples::<i16>()
            .step_by(2)
            .enumerate()
            .filter_map(|(i, x)| (x.unwrap() != 0).then_some(i))
            .collect();
        assert_eq!(hits, [0, 2000, 4000]);
        drop(reader);
        std::fs::remove_file(path).unwrap();

        song.instruments[0].sample.as_mut().unwrap().pcm = Arc::from([0.8]);
        player.update(song);
        player.play(None);
        rt.fill(&mut out, 1, Duration::ZERO);
        assert!(out[0] > 0. && out[1..].iter().all(|&x| x == 0.));
    }

    #[test]
    fn wav_preserves_held_upper_notes_across_c4_c3_c2() {
        let mut song = Song::blank();
        song.bpm = 120.;
        song.master = 1.;
        song.tracks[0].volume = 1.;
        song.patterns[0].resize(3, 0, 0);
        song.patterns[0].note_columns[0] = 3;
        song.instruments[0] = Instrument {
            sample: Some(Sample {
                pcm: (1..=17).map(|n| n as f32 / 64.).collect(),
                rate: 48000,
                ..Default::default()
            }),
            looping: true,
            ..Instrument::preset(Kind::Sampler)
        };
        for (row, note) in song.patterns[0].rows.iter_mut().zip([60, 48, 36]) {
            row[0].note = Some(note);
            row[0].volume = 127;
        }
        song.patterns[0].rows[0][0].extra_notes = [Some(72), Some(84), None];
        let path = std::env::temp_dir().join(format!("chasm-stacked-{}.wav", std::process::id()));
        export(&song, &path).unwrap();
        let mut reader = hound::WavReader::open(&path).unwrap();
        let actual: Vec<_> = reader
            .samples::<i16>()
            .step_by(2)
            .take(18000)
            .map(Result::unwrap)
            .collect();
        drop(reader);
        std::fs::remove_file(path).unwrap();
        // The ramp length is coprime to a row. A restarted or cut upper note
        // changes the exact sample sum at each bass transition.
        for (frame, x) in actual.into_iter().enumerate() {
            let row = frame / 6000;
            let bass = (frame % 6000) as f32 / [1., 2., 4.][row];
            let i = bass as usize % 17;
            let value = (1 + i) as f32 + bass.fract() * if i == 16 { -16. } else { 1. };
            let upper = (2 + frame * 2 % 17 + frame * 4 % 17) as f32;
            assert_eq!(
                x,
                ((value + upper) * 32767. / 64.).round() as i16,
                "frame {frame}"
            );
        }
    }

    #[test]
    fn movie_clock_keeps_clip_running_through_one_blank_pattern() -> Result<()> {
        let mut song = Song::blank();
        song.patterns[0].resize(1, 0, 0);
        song.instruments[0] = clip(Kind::Video);
        song.add_video_layer(0);
        song.patterns[0].rows[0][0].note = Some(60);
        let wav = std::env::temp_dir().join(format!("chasm-scene-{}.wav", std::process::id()));
        let mix = wav.with_extension("mix.wav");
        export(&song, &wav)?;
        let mut count = 0;
        export_frames(&song, &mix, |index, signal| {
            assert_eq!(index, count);
            if index == 1 {
                assert!((signal.visual_beats() - 125. / 1800.).abs() < 0.00001);
                assert_eq!(signal.track_video_position(0).unwrap().0, 0);
                assert!(signal.track_meter(0) > 0.);
            }
            if index == 5 {
                // The original row ended at 120 ms. The clip must keep
                // advancing instead of starting over or being released.
                assert_eq!(signal.track_video_position(0), Some((0, 8000)));
            }
            assert_eq!(signal.playing(), index < 8);
            count += 1;
            Ok(())
        })?;
        assert_eq!(count, 68);
        assert_eq!(hound::WavReader::open(&wav)?.duration(), 5760 + 96000);
        assert_eq!(hound::WavReader::open(&mix)?.duration(), 2 * 5760 + 96000);
        assert_eq!(song.order, [0]);
        assert_eq!(song.patterns.len(), 1);
        std::fs::remove_file(wav)?;
        std::fs::remove_file(mix)?;
        Ok(())
    }

    #[test]
    fn movie_outro_uses_last_order_length_speed_and_tempo() -> Result<()> {
        let mut song = Song::blank();
        song.patterns[0].resize(3, 0, 7);
        song.patterns
            .push(engine::Pattern::new(1, song.tracks.len()));
        song.order = vec![1, 1, 0];
        for (pattern, tempo, speed) in [(1, 120, 6), (0, 100, 4)] {
            let row = &mut song.patterns[pattern].rows[0];
            row[0].fx = b'T';
            row[0].value = tempo;
            row[1].fx = b'A';
            row[1].value = speed;
        }
        let path = std::env::temp_dir().join(format!("chasm-outro-{}.wav", std::process::id()));
        let mut frames = 0;
        export_frames(&song, &path, |_, _| {
            frames += 1;
            Ok(())
        })?;
        let duration = hound::WavReader::open(&path)?.duration();
        std::fs::remove_file(path)?;
        // Two 6000-sample rows, then three 4800-sample rows twice.
        // The seven-row local lane must not extend the ending.
        assert_eq!(duration, 2 * 6000 + 2 * 3 * 4800 + 96000);
        assert_eq!(frames, 86);
        let estimate = movie_duration(&song)?;
        assert!((estimate.total - f64::from(duration) / 48000.).abs() < 1e-6);
        assert!((estimate.arrangement - 0.55).abs() < 1e-6);
        Ok(())
    }

    fn clip(kind: Kind) -> Instrument {
        Instrument {
            video: Some(engine::Video {
                pixels: vec![0; 8 * 512 * 288 * 3].into(),
                ..Default::default()
            }),
            sample: Some(Sample {
                rate: 48000,
                pcm: (0..8 * 2400).map(|i| (i / 2400 + 1) as f32 / 16.).collect(),
                ..Default::default()
            }),
            ..Instrument::preset(kind)
        }
    }

    #[test]
    fn simultaneous_video_tracks_run_and_release_independently() {
        let mut song = Song::blank();
        for id in [6, 15] {
            song.instruments[id] = clip(Kind::Video);
            song.instruments[id].video_loop = true;
            song.add_video_layer(id);
            song.patterns[0].rows[0][id].note = Some(if id == 6 { 60 } else { 72 });
        }
        song.patterns[0].rows[1][6].note = Some(engine::OFF);
        let (mut rt, mut player) = Runtime::new(song, 48000);
        player.play(None);
        rt.fill(&mut [0f32; 2500], 1, Duration::ZERO);
        assert_eq!(player.track_video(6), Some((6, 1)));
        assert_eq!(player.track_video(15), Some((15, 2)));
        rt.fill(&mut [0f32; 4500], 1, Duration::ZERO);
        assert_eq!(player.track_video(6), None);
        assert_eq!(player.track_video(15), Some((15, 5)));
    }

    #[test]
    fn video_preview_uses_trim_reverse_pitch_and_loop_until_stop() {
        let mut song = Song::blank();
        let inst = &mut song.instruments[0];
        *inst = clip(Kind::Video);
        inst.video_start = 2;
        inst.video_end = 6;
        inst.video_reverse = true;
        inst.video_pitch = 12.;
        inst.video_loop = true;
        let (mut rt, mut player) = Runtime::new(song, 48000);
        player.preview_note(0, 60);
        let mut out = [0f32; 1200];
        for i in 0..18 {
            rt.fill(&mut out, 1, Duration::ZERO);
            let frame = 5 - i % 4;
            assert_eq!(player.video_frame(), Some((0, frame)));
            assert_eq!(player.video_position(), Some((0, frame * 2400 + 2398)));
            let expected = (frame + 1) as f32 / 16. * 100. / 127. * 0.6;
            let fade = if i % 4 == 0 { 96 } else { 0 };
            assert!(out[fade..].iter().all(|x| (x - expected).abs() < 1e-6));
            if fade > 0 {
                let previous = if i == 0 {
                    0.
                } else {
                    3. / 16. * 100. / 127. * 0.6
                };
                assert!((out[0] - previous).abs() < 1e-6);
                assert!(out[..=fade].windows(2).all(|p| (p[1] - p[0]).abs() < 0.004));
            }
        }
        player.stop();
        rt.fill(&mut out, 1, Duration::ZERO);
        assert!(player.video_frame().is_none());
        player.preview(vec![0.; 1200].into(), 24000);
        rt.fill(&mut out, 1, Duration::ZERO);
        assert_eq!(player.preview_position(), Some(600));
        rt.fill(&mut out, 1, Duration::ZERO);
        assert_eq!(player.preview_position(), None);
    }

    #[test]
    fn legacy_attachments_do_not_run_on_drums_or_midi() {
        let mut song = Song::blank();
        song.bpm = 120.;
        song.instruments[0] = clip(Kind::Kick);
        song.instruments[0].video_beats = 4;
        song.instruments[1] = clip(Kind::Midi);
        song.patterns[0].rows[0][0].note = Some(60);
        song.patterns[0].rows[1][1].note = Some(72);
        let (mut rt, mut player) = Runtime::new(song, 48000);
        player.play(None);
        let mut out = vec![0f32; 96000];
        rt.fill(&mut out[..6000], 1, Duration::ZERO);
        assert_eq!(player.video_frame(), None);
        rt.fill(&mut out[6000..15600], 1, Duration::ZERO);
        assert_eq!(player.video_frame(), None);
        assert_eq!(player.track_video(0), None);
        assert_eq!(player.track_video(1), None);
        rt.fill(&mut out[15600..96000], 1, Duration::ZERO);
        assert_eq!(player.video_frame(), None);
        assert_eq!(player.track_video(0), None);
        assert_eq!(player.track_video(1), None);
        assert!(out[50000..].iter().all(|&x| x == 0.));
        rt.fill(&mut out[..1], 1, Duration::ZERO);
        assert_eq!(player.video_frame(), None);
    }

    #[test]
    fn audio_track_ignores_legacy_clip_override() {
        let mut song = Song::blank();
        song.instruments[1] = clip(Kind::Video);
        song.patterns[0].rows[0][0].note = Some(60);
        let (mut reference, mut other) = Runtime::new(song.clone(), 48000);
        song.add_video_layer(0);
        song.video_layers[0].source = engine::LayerSource::Clip(1);
        let (mut rt, mut player) = Runtime::new(song, 48000);
        player.play(None);
        other.play(None);
        let mut actual = [0f32; 2500];
        let mut expected = actual;
        rt.fill(&mut actual, 1, Duration::ZERO);
        reference.fill(&mut expected, 1, Duration::ZERO);
        assert_eq!(player.track_video(0), None);
        assert_eq!(actual, expected);
        assert!(player.visual_track(0).iter().any(|v| v.abs() > 0.));
        assert!(player.visual_track(1).iter().all(|v| *v == 0.));
    }

    #[test]
    fn clip_override_only_follows_video_notes() {
        let mut song = Song::blank();
        song.instruments[1] = clip(Kind::Video);
        song.instruments[2] = clip(Kind::Video);
        song.patterns[0].rows[0][0].note = Some(60);
        song.patterns[0].rows[0][0].instrument = 2;
        song.add_video_layer(0);
        song.video_layers[0].source = engine::LayerSource::Clip(1);
        let (mut rt, mut player) = Runtime::new(song, 48000);
        player.play(None);
        rt.fill(&mut [0f32; 2500], 1, Duration::ZERO);
        assert_eq!(player.track_video(0), Some((1, 1)));
        assert_eq!(player.video_frame(), Some((2, 1)));
    }

    #[test]
    fn video_speed_maps_trimmed_soundtrack_to_beats_before_transposition() {
        let mut song = Song::blank();
        song.bpm = 120.;
        song.master = 1.;
        song.tracks[0].volume = 1.;
        song.patterns[0].resize(4, 0, 0);
        song.instruments[0] = Instrument {
            video_start: 2,
            video_end: 6,
            video_beats: 2,
            ..clip(Kind::Video)
        };
        // At C-5 two synchronized beats take one beat: 4 x 6000 frames.
        song.patterns[0].rows[0][0] = Cell {
            note: Some(72),
            volume: 127,
            ..Cell::default()
        };
        let path =
            std::env::temp_dir().join(format!("chasm-beat-video-{}.wav", std::process::id()));
        export(&song, &path).unwrap();
        let mut reader = hound::WavReader::open(&path).unwrap();
        let pcm: Vec<_> = reader
            .samples::<i16>()
            .step_by(2)
            .take(24000)
            .map(Result::unwrap)
            .collect();
        drop(reader);
        std::fs::remove_file(path).unwrap();
        assert_eq!(pcm[0], 0);
        assert!(pcm[1] > 0);
        assert!(pcm[..=96].windows(2).all(|p| p[1].abs_diff(p[0]) < 100));
        for (frame, x) in pcm.iter().skip(96).step_by(6000).enumerate() {
            assert_eq!(*x, (((frame + 3) as f32 / 16.) * 32767.).round() as i16);
        }
    }

    #[test]
    fn ringing_factory_keys_restart_from_the_last_sample() {
        let song = Song::blank();
        for (id, inst) in song.instruments.iter().enumerate() {
            if matches!(
                inst.kind,
                Kind::Sampler
                    | Kind::Midi
                    | Kind::Video
                    | Kind::Clap
                    | Kind::Kick
                    | Kind::Hat
                    | Kind::Snare
            ) {
                continue;
            }
            let mut voice = Voice::new(48000);
            let hit = Cell {
                instrument: id,
                note: Some(60),
                volume: 127,
                ..Default::default()
            };
            voice.start(hit, inst);
            let previous = (0..4800)
                .map(|_| voice.render_at(&song.instruments, 120.))
                .skip(240)
                .find(|v| v.abs() > 0.05)
                .unwrap();
            voice.start(
                Cell {
                    note: Some(64),
                    ..hit
                },
                inst,
            );
            let first = voice.render_at(&song.instruments, 120.);
            assert_eq!(first, previous, "{:?}", inst.kind);
            let peak = (0..4800)
                .map(|_| voice.render_at(&song.instruments, 120.).abs())
                .fold(0., f32::max);
            assert!(peak > 0.05, "{:?}", inst.kind);
            println!("{:?} transition {:.5} -> {:.5}", inst.kind, previous, first);
        }
    }

    #[test]
    fn video_replacement_retrigger_and_off_have_no_abrupt_edges() {
        let mut song = Song::blank();
        song.instruments[0] = clip(Kind::Video);
        song.instruments[0].sample.as_mut().unwrap().pcm = (0..19200)
            .map(|i| if i < 2400 { 0.85 } else { -0.85 })
            .collect();
        let mut voice = Voice::new(48000);
        let hit = Cell {
            note: Some(60),
            volume: 127,
            ..Default::default()
        };
        let render = |v: &mut Voice| v.render_at(&song.instruments, 120.);
        for action in 0..4 {
            match action {
                0 | 1 => voice.start(hit, &song.instruments[0]),
                2 => voice.retrigger(&song.instruments, 256),
                _ => voice.off(),
            }
            let mut last = if action == 0 { 0. } else { -0.85 };
            for _ in 0..=96 {
                let x = render(&mut voice);
                assert!((x - last).abs() < 0.028);
                last = x;
            }
            if action == 3 {
                assert_eq!(last, 0.);
                break;
            }
            assert_eq!(last, 0.85);
            for _ in 97..3000 {
                render(&mut voice);
            }
        }
    }

    #[test]
    fn video_retrigger_and_repeated_order_sync() {
        let mut song = Song::blank();
        song.bpm = 120.;
        song.order = vec![0, 0];
        song.patterns[0].resize(1, 0, 0);
        song.instruments[0] = clip(Kind::Video);
        song.patterns[0].rows[0][0] = Cell {
            note: Some(60),
            fx: engine::RETRIG,
            value: 3,
            ..Default::default()
        };
        let (mut rt, mut player) = Runtime::new(song, 48000);
        player.play(None);
        let mut out = [0f32; 3000];
        rt.fill(&mut out, 1, Duration::ZERO);
        assert_eq!(player.video_frame(), Some((0, 1)));
        assert_eq!(player.order_position(), Some(0));
        rt.fill(&mut out[..1], 1, Duration::ZERO);
        assert_eq!(player.video_frame(), Some((0, 0)));
        rt.fill(&mut out, 1, Duration::ZERO);
        assert_eq!(player.order_position(), Some(1));
        player.play(Some(0));
        rt.fill(&mut out, 1, Duration::ZERO);
        assert_eq!(player.order_position(), None);
        player.stop();
        rt.fill(&mut out, 1, Duration::ZERO);
        assert_eq!(player.order_position(), None);
        assert_eq!(player.video_frame(), None);
    }

    #[test]
    fn queued_pattern_preserves_held_voice_across_boundary() {
        let mut song = Song::blank();
        song.bpm = 120.;
        song.patterns[0].resize(1, 0, 0);
        song.patterns.push(song.patterns[0].clone());
        song.instruments[0] = Instrument {
            sample: Some(Sample {
                rate: 48000,
                pcm: vec![0.5; 17].into(),
                ..Sample::default()
            }),
            looping: true,
            ..Instrument::preset(Kind::Sampler)
        };
        song.patterns[0].rows[0][0].note = Some(60);
        let (mut rt, mut player) = Runtime::new(song, 48000);
        player.play(Some(0));
        let mut buffer = vec![0f32; 6001];
        rt.fill(&mut buffer[..500], 1, Duration::ZERO);
        player.queue_pattern(1);
        rt.fill(&mut buffer[500..6000], 1, Duration::ZERO);
        assert_eq!(player.position(), Some((0, 0)));
        rt.fill(&mut buffer[6000..], 1, Duration::ZERO);
        assert_eq!(player.position(), Some((1, 0)));
        assert!(buffer[0] > 0.);
        assert!(buffer.iter().all(|&x| x == buffer[0]));
    }

    #[test]
    fn visual_clock_tracks_audio_and_restart() {
        let mut song = Song::blank();
        song.bpm = 120.;
        song.patterns[0].rows[0][0].note = Some(36);
        let (mut rt, mut player) = Runtime::new(song, 48000);
        player.play(None);
        let mut buffer = vec![0f32; 24000];
        rt.fill(&mut buffer, 1, Duration::ZERO);
        let (signal, beats) = player.visual_signal();
        assert_eq!(beats, 1.);
        for (i, sample) in signal.iter().enumerate() {
            assert_eq!(*sample, buffer[24000 - 1024 + i * 4]);
        }
        player.play(None);
        rt.fill(&mut buffer[..6000], 1, Duration::ZERO);
        assert_eq!(player.visual_signal().1, 0.25);
    }

    #[test]
    fn live_edits_and_previews_leave_clock_running() {
        let mut song = Song::default();
        let (mut rt, mut player) = Runtime::new(song.clone(), 48000);
        let mut out = [0f32; 512];
        player.play(Some(1));
        for n in 0..400 {
            song.tracks[0].mute = n % 3 == 0;
            song.tracks[1].pan = n as f32 / 400.;
            player.update(song.clone());
            player.preview(Arc::from([0.2, 0.3]), 44100);
            rt.fill(&mut out, 2, Duration::ZERO);
            assert!(out.iter().all(|x| x.is_finite() && x.abs() < 1.));
            assert_eq!(player.position(), Some((1, (n * 256 + 255) / 5760)));
        }
        player.poll();
        assert!(player.pending.is_empty());
    }

    #[test]
    fn wav_is_one_song_plus_tail_and_cannot_clip() {
        let path =
            std::env::temp_dir().join(format!("chasm-test-export-{}.wav", std::process::id()));
        export(&Song::default(), &path).unwrap();
        let mut reader = hound::WavReader::open(&path).unwrap();
        assert_eq!(reader.spec().channels, 2);
        assert_eq!(reader.spec().sample_rate, 48000);
        assert_eq!(reader.duration(), 64 * 5760 + 96000);
        let peak = reader
            .samples::<i16>()
            .map(|x| x.unwrap().unsigned_abs())
            .max()
            .unwrap();
        assert!((1000..32000).contains(&peak));
        drop(reader);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    #[ignore = "requires a real output and plays a quiet demo"]
    fn device_smoke() {
        let mut song = Song {
            master: 0.07,
            ..Song::default()
        };
        let mut player = Player::open(song.clone()).unwrap();
        player.play(None);
        let mut peak = 0f32;
        for i in 0..100 {
            song.tracks[0].pan = i as f32 / 100.;
            song.instruments[3].cutoff = 320. + 12. * i as f32;
            song.patterns[0].rows[i % 32][2].volume = 40 + (i % 40) as u8;
            if i % 10 == 0 {
                let tone: Vec<f32> = (0..4800)
                    .map(|k| 0.02 * (k as f32 * std::f32::consts::TAU / 120.).sin())
                    .collect();
                player.preview(tone.into(), 48000);
            }
            player.update(song.clone());
            std::thread::sleep(Duration::from_millis(12));
            peak = peak.max(player.meter());
        }
        println!(
            "{} position={:?} peak={peak} errors={}",
            player.status,
            player.position(),
            player.xruns()
        );
        assert!(player.position().is_some_and(|(_, r)| r >= 8));
        assert!(peak > 0.01);
        assert_eq!(player.xruns(), 0);
        player.stop();
    }
}
