use engine::{Cell, Instrument, Kind};
use fundsp::hacker32::{An, LowpassMode, Svf, U1, WaveSynth, lowpass, saw, square};
use std::f32::consts::TAU;

// One monophonic lane per tracker column. FunDSP prepares its band-limited
// wavetables here, before the device stream starts.
pub(crate) struct Voice {
    pub instrument: Option<usize>,
    saw: An<WaveSynth<U1>>,
    square: An<WaveSynth<U1>>,
    filter: An<Svf<f32, LowpassMode<f32>>>,
    age: u64,
    release: Option<(u64, f32)>,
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
        Self {
            saw,
            square,
            filter,
            instrument: None,
            age: 0,
            release: None,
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
        self.release.get_or_insert((self.age, self.amplitude));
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
            self.sample_pos = 0.;
            self.pitch_hz = 0.;
            self.saw.reset();
            self.square.reset();
            self.filter.reset();
        } else {
            self.release = None;
        }
    }

    fn envelope(&mut self, t: f32, inst: &Instrument) -> f32 {
        if let Some((at, level)) = self.release {
            (level * (1. - (self.age - at) as f32 / (inst.release * self.hz).max(1.))).max(0.)
        } else if t < inst.attack {
            t / inst.attack
        } else {
            let frac = ((t - inst.attack) / inst.decay.max(1. / self.hz)).min(1.);
            1. + frac * (inst.sustain - 1.)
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
                let burst = if t < 0.042 {
                    (-180. * (t % 0.014)).exp()
                } else {
                    0.
                };
                hi * (0.45 * burst + 0.24 * (-11. * t).exp())
            }
            _ => 0.,
        }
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
            self.envelope(t, inst)
        };
        if self.release.is_some() && self.amplitude <= 0. {
            self.instrument = None;
            return 0.;
        }
        let raw = match inst.kind {
            Kind::Sampler => self.sample(inst, ratio),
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
                let cutoff = (inst.cutoff * env).clamp(20., 0.43 * self.hz);
                let q = 0.65 + inst.resonance * 8.;
                self.filter.tick(&[sig, cutoff, q].into())[0].tanh()
            }
            Kind::Midi => 0.,
            other => self.drum(other, t, ratio),
        };
        self.age += 1;
        raw * self.amplitude * self.velocity * (1. + self.accent)
    }
}
