use super::Voice;
use engine::{Instrument, SampleLoop};

impl Voice {
    pub(super) fn region(&self, inst: &Instrument, start: usize, end: usize) -> Option<SampleLoop> {
        let valid = |mut r: SampleLoop| {
            r.start = r.start.max(start);
            r.end = r.end.min(end);
            (r.start < r.end).then_some(r)
        };
        if !self.it.released
            && self.release.is_none()
            && let Some(sustain) = inst.sustain_loop.and_then(valid)
        {
            return Some(sustain);
        }
        inst.looping
            .then_some(SampleLoop {
                start: inst.loop_from,
                end: inst.loop_end.unwrap_or(end),
                ping_pong: inst.ping_pong,
            })
            .and_then(valid)
    }

    pub(super) fn sample(&mut self, inst: &Instrument, ratio: f32) -> f32 {
        let Some(s) = &inst.sample else {
            self.instrument = None;
            return 0.;
        };
        let start = (s.pcm.len() as f32 * inst.start) as usize;
        let end = ((s.pcm.len() as f32 * inst.end) as usize).min(s.pcm.len());
        let region = self.region(inst, start, end);
        let len = region.map_or(end, |r| r.end).saturating_sub(start);
        if len == 0 || (region.is_none() && self.sample_pos >= len as f64) {
            self.instrument = None;
            return 0.;
        }
        let repeat = region.map_or(0, |r| r.start - start);
        let ping = region.is_some_and(|r| r.ping_pong);
        // Sustain release or a live loop mode change can end a reverse leg.
        if !ping {
            self.backwards = false;
        }
        let low = repeat as f64;
        let high = len as f64;
        if self.backwards && self.sample_pos < low {
            self.sample_pos = low + (low - self.sample_pos);
            self.backwards = false;
        }
        self.sample_pos = self.sample_pos.max(0.);
        if self.sample_pos >= high {
            let span = high - low;
            if ping {
                // Schism mixer.c uses PINGPONG_OFFSET=1: repeat the last
                // frame once, but play the low endpoint only once per cycle.
                // Fold large pitch steps in constant time.
                let phase = (self.sample_pos - low) % (2. * span - 1.);
                self.backwards = phase >= span;
                self.sample_pos = low
                    + if self.backwards {
                        2. * span - 1. - phase
                    } else {
                        phase
                    };
            } else {
                self.sample_pos = low + (self.sample_pos - low) % span;
            }
        }
        let p = (self.sample_pos as usize).min(len - 1);
        let next = if p + 1 < len {
            p + 1
        } else if region.is_some() && !ping {
            repeat
        } else {
            p
        };
        let index = |i| {
            if inst.reverse {
                start + len - 1 - i
            } else {
                start + i
            }
        };
        let sample = s.pcm[index(p)];
        let value = sample + self.sample_pos.fract() as f32 * (s.pcm[index(next)] - sample);
        let step = f64::from(ratio) * f64::from(s.rate) / f64::from(self.hz);
        self.sample_pos += if self.backwards { -step } else { step };
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::{Cell, Kind, Sample, it::ItSample};

    fn sampler() -> Instrument {
        Instrument {
            looping: true,
            loop_from: 1,
            loop_end: Some(4),
            ping_pong: true,
            sample: Some(Sample {
                rate: 48000,
                pcm: vec![0., 1., 2., 3., 4., 5.].into(),
                ..Default::default()
            }),
            it: Some(ItSample {
                sample_gain: 64,
                instrument_gain: 128,
                pan: None,
                modulation: Default::default(),
                flags: 1,
            }),
            ..Instrument::preset(Kind::Sampler)
        }
    }

    #[test]
    fn ping_pong_keeps_attack_and_schism_turnaround() {
        let i = sampler();
        let mut v = Voice::new(48000);
        let seq: [f32; 12] = std::array::from_fn(|_| v.sample(&i, 1.));
        assert_eq!(seq, [0., 1., 2., 3., 3., 2., 1., 2., 3., 3., 2., 1.]);
        let mut v = Voice::new(48000);
        let seq: [f32; 14] = std::array::from_fn(|_| v.sample(&i, 0.5));
        assert_eq!(
            seq,
            [0., 0.5, 1., 1.5, 2., 2.5, 3., 3., 3., 2.5, 2., 1.5, 1., 1.5]
        );
    }

    #[test]
    fn skip_whole_cycles_and_retrigger_on_reverse_leg() {
        let i = sampler();
        let mut v = Voice::new(48000);
        v.start(
            Cell {
                note: Some(60),
                ..Default::default()
            },
            &i,
        );
        let seq: [f32; 5] = std::array::from_fn(|_| v.sample(&i, 11.));
        assert_eq!(seq, [0., 1., 2., 3., 3.]);
        assert!(v.backwards);
        v.retrigger(std::slice::from_ref(&i), 256);
        assert_eq!(v.sample(&i, 1.), 0.);
        assert_eq!(v.sample(&i, 1.), 1.);
    }

    #[test]
    fn key_off_exits_reverse_sustain_into_tail_or_main_loop() {
        for looping in [false, true] {
            let mut i = sampler();
            i.looping = looping;
            i.ping_pong = false;
            i.loop_from = 3;
            i.loop_end = Some(5);
            i.sustain_loop = Some(SampleLoop {
                start: 1,
                end: 4,
                ping_pong: true,
            });
            let mut v = Voice::new(48000);
            v.start(
                Cell {
                    note: Some(60),
                    ..Default::default()
                },
                &i,
            );
            let held: [f32; 5] = std::array::from_fn(|_| v.sample(&i, 1.));
            assert_eq!(held, [0., 1., 2., 3., 3.]);
            v.key_off(std::slice::from_ref(&i));
            let tail: [f32; 5] = std::array::from_fn(|_| v.sample(&i, 1.));
            assert_eq!(
                tail,
                if looping {
                    [2., 3., 4., 3., 4.]
                } else {
                    [2., 3., 4., 5., 0.]
                }
            );
            assert_eq!(v.instrument.is_some(), looping);
        }
    }
}
