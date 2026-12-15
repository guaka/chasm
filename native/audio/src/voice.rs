use engine::{Cell, Instrument, Kind};
use fundsp::hacker32::{An, LowpassMode, Svf, U1, WaveSynth, lowpass, saw, square};
use fundsp::hacker32::{BandpassMode, bandpass};
use std::f32::consts::TAU;
mod it;
mod machines;
mod sample;

// Video clips use 20 fps RGB and a 48 kHz source timebase, including
// silent clips attached to drums, MIDI and other independently gated sounds.
const FRAME_SAMPLES: usize = 48000 / 20;

#[derive(Default)]
pub(super) struct VideoClock {
    instrument: usize,
    age: u64,
    cursor: f64,
    position: usize,
    wrapped: bool,
}

impl VideoClock {
    pub(super) fn new(instrument: usize) -> Self {
        Self {
            instrument,
            ..Default::default()
        }
    }
    pub(super) fn packed(&self) -> usize {
        1 + (self.position << 8) + self.instrument
    }
    pub(super) fn step(
        &mut self,
        bank: &[Instrument],
        note: f32,
        rate: f32,
        bpm: f64,
    ) -> Option<f32> {
        let inst = bank
            .get(self.instrument)
            .filter(|i| i.kind == Kind::Video)?;
        // The camera runs on the UI side. Only carry its note gate here.
        if inst.camera.is_some() {
            self.age += 1;
            return Some(0.);
        }
        let frames = inst.video.as_ref()?.frames();
        let start = usize::from(inst.video_start) * FRAME_SAMPLES;
        let end = if inst.video_end == 0 {
            frames
        } else {
            frames.min(inst.video_end as usize)
        } * FRAME_SAMPLES;
        let len = end.saturating_sub(start);
        if len == 0 {
            return None;
        }
        // Snap tiny accumulated floating point errors at beat boundaries.
        self.wrapped = self.cursor + 1e-6 >= len as f64;
        if self.wrapped {
            if !inst.video_loop {
                return None;
            }
            self.cursor = self.cursor.max(len as f64) % len as f64;
        }
        let offset = (self.cursor + 1e-6) as usize;
        let index = |i| {
            if inst.video_reverse {
                end - 1 - i
            } else {
                start + i
            }
        };
        let source = index(offset);
        // Absolute picture index plus progress in playback direction, also in reverse.
        self.position = source / FRAME_SAMPLES * FRAME_SAMPLES + offset % FRAME_SAMPLES;
        let mut audio = 0.;
        if let Some(s) = inst.sample.as_ref() {
            let next = if offset + 1 < len {
                offset + 1
            } else if inst.video_loop {
                0
            } else {
                offset
            };
            let from = s.pcm.get(source).copied().unwrap_or(0.);
            let to = s.pcm.get(index(next)).copied().unwrap_or(0.);
            audio = from + (to - from) * (self.cursor - offset as f64).max(0.) as f32;
        }
        let samples_per_second = if inst.video_beats == 0 {
            48000.
        } else {
            len as f64 * bpm / (60. * f64::from(inst.video_beats))
        };
        let ratio = (f64::from(note - 60. + inst.video_pitch) / 12.).exp2();
        self.cursor += samples_per_second * ratio / f64::from(rate);
        self.age += 1;
        Some(audio)
    }
}

// Two milliseconds in output samples, independent of transpose and tempo.
// The new source advances from its first sample even during the transition.
#[derive(Default)]
struct EdgeFade {
    last: f32,
    from: f32,
    left: u32,
    length: u32,
    video: bool,
    pitched: bool,
}
impl EdgeFade {
    fn begin(&mut self, rate: f32) {
        self.from = self.last;
        self.length = (rate * 0.002).round().max(1.) as u32;
        self.left = self.length;
    }
    fn apply(&mut self, value: f32) -> f32 {
        self.last = if self.left == 0 {
            value
        } else {
            let t = 1. - self.left as f32 / self.length as f32;
            self.left -= 1;
            self.from + (value - self.from) * t * t * (3. - 2. * t)
        };
        self.last
    }
}

// One independently gated voice per note slot. FunDSP prepares its band-limited
// wavetables here, before the device stream starts.
pub(crate) struct Voice {
    pub(crate) it: it::Playback,
    pub instrument: Option<usize>,
    saw: An<WaveSynth<U1>>,
    square: An<WaveSynth<U1>>,
    filter: An<Svf<f32, LowpassMode<f32>>>,
    drum_bands: [An<Svf<f32, BandpassMode<f32>>>; 2],
    age: u64,
    release: Option<(u64, f32, f32)>,
    filter_level: f32,
    amplitude: f32,
    pub(crate) note: f32,
    pub(crate) velocity: f32,
    accent: f32,
    sample_pos: f64,
    backwards: bool,
    edge: EdgeFade,
    video: Option<VideoClock>,
    pitch_hz: f32,
    phases: [f32; 2],
    acid_pole: f32,
    noise: u32,
    drum_phase: f32,
    kit_hit: Option<engine::Drum>,
    pub(super) drum_mix: Option<engine::DrumParams>,
    hz: f32,
}

impl Voice {
    pub fn new(rate: u32) -> Self {
        let mut saw = saw();
        let mut square = square();
        let mut filter = lowpass();
        saw.set_sample_rate(rate as f64);
        square.set_sample_rate(rate as f64);
        filter.set_sample_rate(rate as f64);
        let mut drum_bands = [bandpass(), bandpass()];
        for band in &mut drum_bands {
            band.set_sample_rate(rate as f64);
        }
        Self {
            it: it::Playback::default(),
            drum_bands,
            saw,
            square,
            filter,
            instrument: None,
            age: 0,
            release: None,
            filter_level: 0.,
            amplitude: 0.,
            note: 0.,
            velocity: 0.,
            accent: 0.,
            sample_pos: 0.,
            backwards: false,
            edge: EdgeFade::default(),
            video: None,
            pitch_hz: 0.,
            phases: [0.; 2],
            acid_pole: 0.,
            noise: 0x12ab34cd,
            drum_phase: 0.,
            kit_hit: None,
            drum_mix: None,
            hz: rate as f32,
        }
    }

    pub fn silence(&mut self) {
        self.edge = EdgeFade::default();
        self.instrument = None;
        self.video = None;
    }

    pub fn active(&self) -> bool {
        self.instrument.is_some() || self.video.is_some() || self.edge.left > 0
    }

    pub fn off(&mut self) {
        self.video = None;
        self.release_audio();
    }

    pub fn release_audio(&mut self) {
        self.release
            .get_or_insert((self.age, self.amplitude, self.filter_level));
    }

    pub fn retrigger(&mut self, bank: &[Instrument], volume: u16) {
        if let Some(video) = &mut self.video {
            video.cursor = 0.;
            video.age = 0;
        }
        // Completed one-shots and note-offs cannot be revived by Qxy.
        let Some(id) = self.instrument else { return };
        let Some(inst) = bank.get(id) else { return };
        if self.release.is_some() || inst.kind == Kind::Midi {
            return;
        }
        if matches!(inst.kind, Kind::Sampler | Kind::Video) {
            // Schism rewinds the sample without resetting instrument envelopes.
            self.sample_pos = 0.;
            self.backwards = false;
        } else {
            self.start(
                Cell {
                    note: Some(self.note as u8),
                    instrument: id,
                    ..Cell::default()
                },
                inst,
            );
        }
        self.velocity = volume as f32 / 256.;
    }

    pub fn start(&mut self, cell: Cell, inst: &Instrument) {
        let slide =
            cell.fx == 5 && inst.kind == Kind::Acid && self.instrument == Some(cell.instrument);
        self.instrument = (inst.kind != Kind::Midi).then_some(cell.instrument);
        self.video = (inst.kind == Kind::Video && (inst.video.is_some() || inst.camera.is_some()))
            .then_some(VideoClock {
                instrument: cell.instrument,
                ..Default::default()
            });
        self.it = it::Playback::new(inst);
        self.note = f32::from(cell.note.unwrap_or(60));
        self.kit_hit = inst.kind.mapped_drum(self.note as u8);
        self.velocity = f32::from(cell.volume) / 127.;
        self.accent = if cell.fx == 6 {
            f32::from(cell.value).max(64.) / 255.
        } else {
            0.
        };
        if !slide {
            self.age = 0;
            self.release = None;
            self.amplitude = 0.;
            self.filter_level = 0.;
            self.sample_pos = 0.;
            self.backwards = false;
            self.pitch_hz = 0.;
            self.phases = [0.; 2];
            self.acid_pole = 0.;
            self.drum_phase = 0.;
            self.saw.reset();
            self.square.reset();
            self.filter.reset();
            for band in &mut self.drum_bands {
                band.reset();
            }
        } else {
            self.release = None;
        }
    }

    fn envelope(
        &self,
        t: f32,
        attack: f32,
        decay: f32,
        sustain: f32,
        release: f32,
        filter: bool,
    ) -> f32 {
        if let Some((at, amp, cutoff)) = self.release {
            let level = if filter { cutoff } else { amp };
            (level * (1. - (self.age - at) as f32 / (release * self.hz).max(1.))).max(0.)
        } else if t < attack {
            t / attack
        } else {
            let frac = ((t - attack) / decay.max(1. / self.hz)).min(1.);
            1. + frac * (sustain - 1.)
        }
    }

    pub fn video_frame(&self) -> Option<(u64, usize, usize)> {
        self.video
            .as_ref()
            .map(|v| (v.age, v.instrument, v.position))
    }

    // Keep tonal pitches exact until close to Nyquist. Compress the upper
    // partials of noisy percussion earlier so their bands still move at C-8.
    fn drum_frequency(&self, frequency: f32, knee: f32) -> f32 {
        let knee = self.hz * knee;
        if frequency <= knee {
            return frequency;
        }
        let span = self.hz * 0.43 - knee;
        let excess = frequency - knee;
        knee + span * excess / (span + excess)
    }

    fn drum_tone(&mut self, frequency: f32) -> f32 {
        let out = (TAU * self.drum_phase).sin();
        self.drum_phase =
            (self.drum_phase + self.drum_frequency(frequency, 0.28) / self.hz).fract();
        out
    }

    fn drum_band(&mut self, index: usize, noise: f32, frequency: f32, q: f32) -> f32 {
        let center = self.drum_frequency(frequency, 0.10);
        // Compensate for narrower bandwidth when transposing down.
        let gain = (1080. / center).sqrt().clamp(0.65, 3.);
        self.drum_bands[index].tick(&[noise, center, q].into())[0] * gain
    }

    fn drum(&mut self, inst: &Instrument, t: f32, ratio: f32) -> f32 {
        self.noise ^= self.noise << 13;
        self.noise ^= self.noise >> 17;
        self.noise ^= self.noise << 5;
        let noise = (self.noise as i32) as f32 / 2147483648.;
        // C-2 is the reference pitch. Keep decay and clap timing in real
        // seconds so even very high notes retain a full transient and body.
        let tune = 4. * ratio;
        if matches!(inst.kind, Kind::Kit808 | Kind::Kit909) {
            let Some(drum) = self.kit_hit else {
                self.instrument = None;
                return 0.;
            };
            return self.machine(inst, drum, t, ratio, noise);
        }
        if let Kind::Drum808(piece) | Kind::Drum909(piece) = inst.kind {
            return self.machine(inst, piece, t, tune, noise);
        }
        if t > 1. {
            self.instrument = None;
            return 0.;
        }
        match inst.kind {
            Kind::Kick => {
                let tone = self.drum_tone((49. + 182.4 * (-57. * t).exp()) * tune);
                tone * (-7. * t).exp() + noise * 0.15 * (-680. * t).exp()
            }
            Kind::Snare => {
                let tone = self.drum_tone(183. * tune);
                let wire = self.drum_band(0, noise, 3100. * tune, 0.9);
                (noise * 0.48 + wire * 0.85) * (-17. * t).exp() + tone * 0.65 * (-26. * t).exp()
            }
            Kind::Hat => {
                let bell = self.drum_band(0, noise, 3350. * tune, 2.4);
                let sizzle = self.drum_band(1, noise, 8250. * tune, 1.3);
                (0.44 * bell + 0.9 * sizzle) * (-49. * t).exp()
            }
            Kind::Clap => {
                let body = self.drum_band(0, noise, 1080. * tune, 1.65);
                let snap = self.drum_band(1, noise, 2750. * tune, 0.85);
                let (onset, level) = if t < 0.009 {
                    (0., 0.72)
                } else if t < 0.020 {
                    (0.009, 0.91)
                } else if t < 0.033 {
                    (0.020, 0.68)
                } else {
                    (0.033, 1.)
                };
                let dt = t - onset;
                let hit = level * (-310. * dt).exp();
                // The room opens on the final strike and loses treble first.
                let tail = (t - 0.033).max(0.);
                let room = (tail * 1400.).min(1.) * (-23. * tail).exp();
                (body * (1.65 * hit + 0.92 * room)
                    + snap * (1.18 * hit + 0.48 * room * (-34. * tail).exp()))
                .tanh()
            }
            _ => 0.,
        }
    }

    fn acid(&mut self, inst: &Instrument, t: f32) -> f32 {
        let saw = self.saw.filter_mono(self.pitch_hz);
        let square = self.square.filter_mono(self.pitch_hz);
        let wave = saw + inst.square_mix * (square - saw);
        // A short accent opens the filter faster than the main cutoff sweep.
        let bite = self.accent * (-18. * t).exp();
        let sweep = 0.35 + (2.5 + 3. * bite) * (-9. * t).exp();
        let input = (wave * (1. + 2.8 * inst.drive + bite)).tanh();
        let filtered = self.lowpass(input, t, inst, sweep);
        // Third pole after the resonant pair rounds off the driven high end.
        let cutoff = inst.cutoff * sweep * (inst.filter_env.depth * self.filter_level).exp2();
        let g = 1. - (-TAU * (1.6 * cutoff).clamp(40., self.hz * 0.45) / self.hz).exp();
        self.acid_pole += g * (filtered - self.acid_pole);
        (self.acid_pole * (1. + 1.9 * inst.drive)).tanh() * 0.85
    }

    fn keys(&mut self, inst: &Instrument, t: f32) -> f32 {
        let bell = inst.kind == Kind::Glass;
        let step = self.pitch_hz / self.hz;
        let ratio = if bell { 3.514 } else { 2. };
        self.phases[0] = (self.phases[0] + step).fract();
        self.phases[1] = (self.phases[1] + step * ratio).fract();
        let phase = TAU * self.phases[0];
        let modulator = (TAU * self.phases[1]).sin();
        // Fade upper partials out before they fold back on high notes.
        let headroom = (1. - step * (1. + 2. * ratio) / 0.48).max(0.);
        let strike = inst.brightness * self.velocity * headroom;
        let raw = if bell {
            let shimmer = strike * (-1.6 * t).exp();
            (phase + shimmer * modulator).sin() + 0.6 * shimmer * modulator
        } else {
            let bark = strike * (0.18 + 1.7 * (-12. * t).exp());
            (phase + bark * modulator).sin() + 0.32 * strike * (-4. * t).exp() * modulator
        };
        self.lowpass(raw * 0.8, t, inst, 1.)
    }

    fn strings(&mut self, inst: &Instrument, t: f32) -> f32 {
        let vibrato = inst.lfo * (TAU * 5.2 * t).sin() * 0.012;
        let spread = (inst.detune / 1200.).exp2();
        let center = self.pitch_hz * (1. + vibrato);
        let a = self.saw.filter_mono(center / spread);
        let b = self.square.filter_mono(center * spread);
        self.phases[0] = (self.phases[0] + self.pitch_hz / self.hz).fract();
        let body = (TAU * self.phases[0]).sin();
        self.lowpass(0.52 * a + 0.23 * b + 0.25 * body, t, inst, 1.)
    }

    fn lowpass(&mut self, sig: f32, t: f32, inst: &Instrument, modulation: f32) -> f32 {
        let e = &inst.filter_env;
        self.filter_level = self.envelope(t, e.attack, e.decay, e.sustain, e.release, true);
        let sweep = (e.depth * self.filter_level).exp2();
        let cutoff = (inst.cutoff * modulation * sweep).clamp(20., 0.43 * self.hz);
        let q = 0.65 + inst.resonance * 8.;
        self.filter.tick(&[sig, cutoff, q].into())[0].tanh()
    }

    #[cfg(test)]
    fn render(&mut self, instruments: &[Instrument]) -> f32 {
        self.render_at(instruments, 120.)
    }

    pub fn render_at(&mut self, instruments: &[Instrument], bpm: f64) -> f32 {
        let kind = self
            .instrument
            .and_then(|id| instruments.get(id))
            .map(|i| i.kind);
        // Keep first strikes and drum transients intact. When a pitched voice
        // restarts, fade from the last audible level instead of snapping to zero.
        let replacement = self.age == 0 && self.edge.last != 0. && self.edge.pitched;
        let output = self.render_inner(instruments, bpm);
        let video = kind == Some(Kind::Video) && self.video.is_some();
        let boundary = video && self.video.as_ref().is_some_and(|c| c.age == 1 || c.wrapped);
        if replacement || boundary || (self.edge.video && !video) {
            self.edge.begin(self.hz);
        }
        self.edge.video = video;
        self.edge.pitched =
            kind.is_some_and(|k| !k.percussion() && !matches!(k, Kind::Sampler | Kind::Midi));
        self.edge.apply(output)
    }

    fn render_inner(&mut self, instruments: &[Instrument], bpm: f64) -> f32 {
        let mut video_audio = 0.;
        if let Some(clock) = &mut self.video {
            if let Some(value) = clock.step(instruments, self.note, self.hz, bpm) {
                video_audio = value;
            } else {
                self.video = None;
            }
        }
        let Some(inst) = self.instrument.and_then(|id| instruments.get(id)) else {
            return 0.;
        };
        let t = self.age as f32 / self.hz;
        self.drum_mix = self.kit_hit.map(|d| inst.drum_params(d));
        let semitones = if let Some(params) = self.drum_mix {
            inst.pitch + params.pitch
        } else {
            self.note - 60. + inst.pitch + self.it.pitch + self.it.transpose
        };
        let ratio = (semitones / 12.).exp2();
        let drum = inst.kind.percussion();
        self.amplitude = if drum && self.release.is_none() {
            1.
        } else {
            self.envelope(
                t,
                inst.attack,
                inst.decay,
                inst.sustain,
                inst.release,
                false,
            )
        };
        if self.release.is_some() && self.amplitude <= 0. {
            self.instrument = None;
            return 0.;
        }
        let raw = match inst.kind {
            Kind::Sampler | Kind::Video => {
                let dry = if inst.kind == Kind::Video {
                    if self.video.is_none() {
                        self.instrument = None;
                        return 0.;
                    }
                    video_audio
                } else {
                    self.sample(inst, ratio)
                };
                if inst.sample_filter {
                    self.lowpass(dry, t, inst, 1.)
                } else {
                    dry
                }
            }
            Kind::Analog | Kind::Acid | Kind::Strings | Kind::Glass | Kind::Tines => {
                let target = (261.62555 * ratio).min(self.hz * 0.42);
                if self.pitch_hz == 0. || inst.kind != Kind::Acid {
                    self.pitch_hz = target;
                }
                self.pitch_hz += (target - self.pitch_hz) * (32. / self.hz);
                match inst.kind {
                    Kind::Acid => self.acid(inst, t),
                    Kind::Tines | Kind::Glass => self.keys(inst, t),
                    Kind::Strings => self.strings(inst, t),
                    _ => {
                        let a = self.saw.filter_mono(self.pitch_hz);
                        let b = self
                            .square
                            .filter_mono(self.pitch_hz * (inst.detune / 1200.).exp2());
                        self.lowpass(
                            0.6 * a + 0.4 * b,
                            t,
                            inst,
                            1. + inst.lfo * (TAU * 4. * t).sin(),
                        )
                    }
                }
            }
            Kind::Midi => 0.,
            _ => self.drum(inst, t, ratio),
        };
        self.age += 1;
        let gain = inst.it.as_ref().map_or(1., |it| {
            self.it.gain
                * f32::from(it.sample_gain.min(64))
                * f32::from(it.instrument_gain.min(128))
                / 8192.
        });
        raw * self.amplitude * self.velocity * (1. + self.accent) * gain
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_gate_is_silent_and_stops_on_note_off() {
        let mut i = Instrument::preset(Kind::Video);
        i.camera = Some(engine::CameraMode::Notes);
        let mut voice = Voice::new(48000);
        voice.start(
            Cell {
                instrument: 0,
                note: Some(60),
                ..Default::default()
            },
            &i,
        );
        for _ in 0..4800 {
            assert_eq!(voice.render(std::slice::from_ref(&i)), 0.);
        }
        assert_eq!(voice.video_frame(), Some((4800, 0, 0)));
        voice.off();
        assert_eq!(voice.video_frame(), None);
    }

    #[test]
    fn melodic_presets_sound_respond_and_release() {
        for kind in [Kind::Acid, Kind::Tines, Kind::Glass, Kind::Strings] {
            let mut inst = Instrument::preset(kind);
            let render = |i: &Instrument| {
                let mut v = Voice::new(44100);
                let bank = std::slice::from_ref(i);
                v.start(
                    Cell {
                        note: Some(48),
                        ..Cell::default()
                    },
                    i,
                );
                let samples: Vec<_> = (0..12000).map(|_| v.render(bank)).collect();
                assert!(samples.iter().all(|x| x.is_finite() && x.abs() <= 1.));
                assert!(samples.iter().any(|x| x.abs() > 0.1), "{kind:?}");
                v.off();
                for _ in 0..(i.release * 44100.) as usize + 3 {
                    assert!(v.render(bank).is_finite());
                }
                assert!(!v.active());
                samples
            };
            let original = render(&inst);
            match kind {
                Kind::Acid => inst.square_mix = 1.,
                Kind::Strings => inst.detune = 25.,
                _ => inst.brightness = 0.,
            }
            assert!(
                original
                    .iter()
                    .zip(render(&inst))
                    .any(|(a, b)| (a - b).abs() > 0.01)
            );
        }
    }

    #[test]
    fn kick_and_snare_double_per_octave_above_the_old_limit() {
        for (kind, root) in [(Kind::Kick, 49.), (Kind::Snare, 183.)] {
            for octave in 0..=8 {
                let mut v = Voice::new(48000);
                let mut inst = Instrument::preset(kind);
                inst.pitch = 12.;
                v.start(
                    Cell {
                        note: Some(octave * 12),
                        ..Cell::default()
                    },
                    &inst,
                );
                // Measure oscillator phase after the kick sweep has settled.
                v.age = 24000;
                for _ in 0..4800 {
                    v.render(std::slice::from_ref(&inst));
                }
                let mut cycles = 0.;
                for _ in 0..4800 {
                    let before = v.drum_phase;
                    v.render(std::slice::from_ref(&inst));
                    cycles += (v.drum_phase - before).rem_euclid(1.) as f64;
                }
                let expected = root * 2_f64.powi(octave as i32 - 2);
                assert!(
                    (cycles * 10. - expected).abs() < expected * 0.001,
                    "{kind:?} C-{octave}"
                );
            }
        }
    }

    #[test]
    fn noise_percussion_gets_brighter_across_the_keyboard() {
        for kind in [Kind::Hat, Kind::Clap] {
            let mut last = 0.;
            for octave in 0..=8 {
                let mut v = Voice::new(48000);
                let bank = [Instrument::preset(kind)];
                v.start(
                    Cell {
                        note: Some(12 + octave * 12),
                        ..Cell::default()
                    },
                    &bank[0],
                );
                let mut prev = 0.;
                let mut energy = 0.;
                let mut diff = 0.;
                for _ in 0..9600 {
                    let x = v.render(&bank);
                    diff += (x - prev) * (x - prev);
                    energy += x * x;
                    prev = x;
                }
                let brightness = diff / energy;
                assert!(
                    energy > 0. && brightness > last,
                    "{kind:?} C-{octave}: {brightness} after {last}"
                );
                last = brightness;
            }
        }
    }

    #[test]
    fn clap_keeps_separate_attacks_at_different_pitches() {
        for key in [36, 60] {
            let mut v = Voice::new(48000);
            let bank = [Instrument::preset(Kind::Clap)];
            v.start(
                Cell {
                    note: Some(key),
                    ..Cell::default()
                },
                &bank[0],
            );
            let audio: Vec<_> = (0..12000).map(|_| v.render(&bank)).collect();
            let energy = |ms: usize| {
                audio[ms * 48..(ms + 2) * 48]
                    .iter()
                    .map(|x| x * x)
                    .sum::<f32>()
            };
            for onset in [9, 20, 33] {
                assert!(energy(onset) > 4. * energy(onset - 3));
            }
            assert!(energy(60) > energy(150) * 5.);
            assert!(energy(60) > 0.001);
        }
    }

    #[test]
    fn filter_releases_from_current_level_independently_of_amplitude() {
        for kind in [Kind::Acid, Kind::Analog] {
            let mut v = Voice::new(48000);
            let mut i = Instrument::preset(kind);
            i.attack = 0.;
            i.sustain = 1.;
            i.release = 1.;
            i.filter_env.attack = 0.1;
            i.filter_env.release = 0.05;
            i.filter_env.depth = -2.;
            let bank = [i];
            v.start(
                Cell {
                    note: Some(48),
                    ..Cell::default()
                },
                &bank[0],
            );
            for _ in 0..=2400 {
                v.render(&bank);
            }
            assert!((v.filter_level - 0.5).abs() < 0.001);
            v.off();
            for _ in 0..=1200 {
                v.render(&bank);
            }
            assert!((v.filter_level - 0.25).abs() < 0.001);
            for _ in 0..1200 {
                v.render(&bank);
            }
            assert_eq!(v.filter_level, 0.);
            assert!(v.amplitude > 0.9);
        }
    }
}

#[cfg(test)]
mod sampler_tests {
    use super::*;
    use engine::Sample;
    #[test]
    fn sampler_sweep_and_bypass() {
        let mut inst = Instrument::preset(Kind::Sampler);
        inst.sample = Some(Sample {
            rate: 48000,
            pcm: (0..4800)
                .map(|n| (TAU * 2000. * n as f32 / 48000.).sin() * 0.5)
                .collect(),
            ..Default::default()
        });
        inst.cutoff = 160.;
        inst.resonance = 0.;
        inst.filter_env.depth = 5.;
        inst.filter_env.attack = 0.;
        inst.filter_env.decay = 0.02;
        inst.filter_env.sustain = 0.;
        let energy = |inst: &Instrument| {
            let mut v = Voice::new(48000);
            v.start(
                Cell {
                    note: Some(60),
                    ..Default::default()
                },
                inst,
            );
            let mut bands = [0.; 2];
            for n in 0..2400 {
                let x = v.render(std::slice::from_ref(inst));
                if n < 240 {
                    bands[0] += x * x;
                }
                if n >= 2160 {
                    bands[1] += x * x;
                }
            }
            bands
        };
        let dry = energy(&inst);
        assert!((dry[0] - dry[1]).abs() < 0.001);
        inst.sample_filter = true;
        let wet = energy(&inst);
        assert!(wet[0] > wet[1] * 100.);
        assert!(wet[1] < dry[1] * 0.01);
    }
}

#[test]
fn sample_attack_is_not_replayed_when_the_loop_wraps() {
    let mut i = Instrument::preset(Kind::Sampler);
    i.loop_from = 2;
    i.looping = true;
    i.sample = Some(engine::Sample {
        rate: 48000,
        pcm: vec![0.1, 0.2, 0.3, 0.4].into(),
        ..Default::default()
    });
    let mut voice = Voice::new(48000);
    let values: [f32; 8] = std::array::from_fn(|_| voice.sample(&i, 1.));
    assert_eq!(values, [0.1, 0.2, 0.3, 0.4, 0.3, 0.4, 0.3, 0.4]);
}
