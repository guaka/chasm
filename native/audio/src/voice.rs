use engine::{Cell, Instrument, Kind};
use fundsp::hacker32::{An, LowpassMode, Svf, U1, WaveSynth, lowpass, saw, square};
use fundsp::hacker32::{BandpassMode, bandpass};
use std::f32::consts::TAU;

// One monophonic lane per tracker column. FunDSP prepares its band-limited
// wavetables here, before the device stream starts.
pub(crate) struct Voice {
    pub instrument: Option<usize>,
    saw: An<WaveSynth<U1>>,
    square: An<WaveSynth<U1>>,
    filter: An<Svf<f32, LowpassMode<f32>>>,
    clap: [An<Svf<f32, BandpassMode<f32>>>; 2],
    age: u64,
    release: Option<(u64, f32, f32)>,
    filter_level: f32,
    amplitude: f32,
    note: f32,
    velocity: f32,
    accent: f32,
    sample_pos: f64,
    pitch_hz: f32,
    noise: u32,
    last_noise: f32,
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
        let mut clap = [bandpass(), bandpass()];
        for band in &mut clap {
            band.set_sample_rate(rate as f64);
        }
        Self {
            clap,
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
            pitch_hz: 0.,
            noise: 0x12ab34cd,
            last_noise: 0.,
            hz: rate as f32,
        }
    }

    pub fn off(&mut self) {
        self.release
            .get_or_insert((self.age, self.amplitude, self.filter_level));
    }

    pub fn start(&mut self, cell: Cell, inst: &Instrument) {
        let slide =
            cell.fx == 5 && inst.kind == Kind::Acid && self.instrument == Some(cell.instrument);
        self.instrument = Some(cell.instrument);
        self.note = f32::from(cell.note.unwrap_or(60));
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
            self.pitch_hz = 0.;
            self.saw.reset();
            self.square.reset();
            self.filter.reset();
            for band in &mut self.clap {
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

    fn sample(&mut self, inst: &Instrument, ratio: f32) -> f32 {
        let Some(s) = &inst.sample else {
            self.instrument = None;
            return 0.;
        };
        let start = (s.pcm.len() as f32 * inst.start) as usize;
        let end = ((s.pcm.len() as f32 * inst.end) as usize).min(s.pcm.len());
        let len = end.saturating_sub(start);
        if len == 0 || (!inst.looping && self.sample_pos >= len as f64) {
            self.instrument = None;
            return 0.;
        }
        self.sample_pos %= len as f64;
        let p = self.sample_pos as usize;
        let next = if p + 1 < len {
            p + 1
        } else if inst.looping {
            0
        } else {
            p
        };
        let at = |i| s.pcm[if inst.reverse { end - 1 - i } else { start + i }];
        let value = at(p) + self.sample_pos.fract() as f32 * (at(next) - at(p));
        self.sample_pos += f64::from(ratio) * f64::from(s.rate) / f64::from(self.hz);
        value
    }

    fn drum(&mut self, kind: Kind, t: f32, ratio: f32) -> f32 {
        self.noise ^= self.noise << 13;
        self.noise ^= self.noise >> 17;
        self.noise ^= self.noise << 5;
        let noise = (self.noise as i32) as f32 / 2147483648.;
        let hi = noise - self.last_noise;
        self.last_noise = noise;
        // MIDI drum notes are centered around C2, two octaves below sample root.
        let t = t * (4. * ratio).clamp(0.25, 4.);
        if t > 1. {
            self.instrument = None;
            return 0.;
        }
        match kind {
            // Integrate an exponentially decaying pitch sweep.
            Kind::Kick => {
                (TAU * (49. * t + 3.2 * (1. - (-57. * t).exp()))).sin() * (-7. * t).exp()
                    + noise * 0.15 * (-680. * t).exp()
            }
            Kind::Snare => {
                noise * (-17. * t).exp() * 0.82 + (TAU * 183. * t).sin() * 0.65 * (-26. * t).exp()
            }
            Kind::Hat => hi * 0.55 * (-49. * t).exp(),
            Kind::Clap => {
                // Keep the hands a few milliseconds apart even at high notes.
                // Pitch moves the two bands instead of collapsing the flams.
                let seconds = self.age as f32 / self.hz;
                let tune = (4. * ratio).sqrt().clamp(0.65, 1.65);
                let body = self.clap[0].tick(&[noise, 1080. * tune, 1.65].into())[0];
                let snap =
                    self.clap[1].tick(&[noise, (2750. * tune).min(self.hz * 0.4), 0.85].into())[0];
                let (onset, level) = if seconds < 0.009 {
                    (0., 0.72)
                } else if seconds < 0.020 {
                    (0.009, 0.91)
                } else if seconds < 0.033 {
                    (0.020, 0.68)
                } else {
                    (0.033, 1.)
                };
                let dt = seconds - onset;
                let hit = level * (-310. * dt).exp();
                // The room opens on the final strike and loses treble first.
                let tail = (seconds - 0.033).max(0.);
                let room = (tail * 1400.).min(1.) * (-23. * tail).exp();
                (body * (1.65 * hit + 0.92 * room)
                    + snap * (1.18 * hit + 0.48 * room * (-34. * tail).exp()))
                .tanh()
            }
            _ => 0.,
        }
    }

    fn lowpass(&mut self, sig: f32, t: f32, inst: &Instrument, modulation: f32) -> f32 {
        let e = &inst.filter_env;
        self.filter_level = self.envelope(t, e.attack, e.decay, e.sustain, e.release, true);
        let sweep = (e.depth * self.filter_level).exp2();
        let cutoff = (inst.cutoff * modulation * sweep).clamp(20., 0.43 * self.hz);
        let q = 0.65 + inst.resonance * 8.;
        self.filter.tick(&[sig, cutoff, q].into())[0].tanh()
    }

    pub fn render(&mut self, instruments: &[Instrument]) -> f32 {
        let Some(inst) = self.instrument.and_then(|id| instruments.get(id)) else {
            return 0.;
        };
        let t = self.age as f32 / self.hz;
        let ratio = ((self.note - 60. + inst.pitch) / 12.).exp2();
        let drum = matches!(inst.kind, Kind::Kick | Kind::Snare | Kind::Hat | Kind::Clap);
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
            Kind::Sampler => {
                let dry = self.sample(inst, ratio);
                if inst.sample_filter {
                    self.lowpass(dry, t, inst, 1.)
                } else {
                    dry
                }
            }
            Kind::Analog | Kind::Acid => {
                let target = (261.62555 * ratio).min(self.hz * 0.42);
                if self.pitch_hz == 0. || inst.kind == Kind::Analog {
                    self.pitch_hz = target;
                }
                self.pitch_hz += (target - self.pitch_hz) * (32. / self.hz);
                let a = self.saw.filter_mono(self.pitch_hz);
                let (sig, env) = if inst.kind == Kind::Acid {
                    (a, 0.35 + (2.5 + self.accent * 3.) * (-t * 8.).exp())
                } else {
                    let b = self
                        .square
                        .filter_mono(self.pitch_hz * (inst.detune / 1200.).exp2());
                    (0.6 * a + 0.4 * b, 1. + inst.lfo * (TAU * 4. * t).sin())
                };
                self.lowpass(sig, t, inst, env)
            }
            Kind::Midi => 0.,
            other => self.drum(other, t, ratio),
        };
        self.age += 1;
        raw * self.amplitude * self.velocity * (1. + self.accent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
