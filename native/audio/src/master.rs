//! Linked stereo peak compression and a zero-lookahead sample peak limiter.
use engine::MasterFx;
use std::f32::consts::PI;

fn linear(db: f32) -> f32 {
    10f32.powf(db / 20.)
}

fn peak(pair: [f32; 2]) -> f32 {
    pair[0].abs().max(pair[1].abs())
}

#[derive(Default)]
struct Split {
    coef: f32,
    memory: [f32; 2],
}

impl Split {
    fn tune(&mut self, hz: f32, rate: f32) {
        let g = (PI * (hz / rate).min(0.48)).tan();
        self.coef = g / (1. + g);
    }

    // Trapezoidal one-pole low-pass and its exact complementary residual.
    fn process(&mut self, input: [f32; 2]) -> ([f32; 2], [f32; 2]) {
        let mut low = [0.; 2];
        for i in 0..2 {
            let change = (input[i] - self.memory[i]) * self.coef;
            low[i] = self.memory[i] + change;
            self.memory[i] = low[i] + change;
        }
        (low, [input[0] - low[0], input[1] - low[1]])
    }
}

#[derive(Default)]
pub(crate) struct Master {
    low: Split,
    high: Split,
    enabled: bool,
    thresholds: [f32; 3],
    slope: f32,
    attack: f32,
    release: f32,
    pub(crate) envelope: [f32; 3],
    drive: f32,
    ceiling: f32,
    recovery: f32,
    limiter: f32,
}

impl Master {
    pub fn reset(&mut self) {
        self.low.memory = [0.; 2];
        self.high.memory = [0.; 2];
        self.envelope = [0.; 3];
        self.limiter = 1.;
    }

    pub fn update(&mut self, fx: &MasterFx, rate: f32) {
        self.enabled = fx.enabled;
        self.low.tune(fx.low_hz, rate);
        self.high.tune(fx.high_hz, rate);
        self.thresholds = fx.thresholds.map(linear);
        self.slope = 1. - 1. / fx.ratio.max(1.);
        let smoothing = |ms: f32| -(-1000. / (rate * ms.max(0.001))).exp_m1();
        self.attack = smoothing(fx.attack_ms);
        self.release = smoothing(fx.release_ms);
        self.drive = linear(fx.drive_db);
        self.ceiling = linear(fx.ceiling_db).min(0.99999);
        self.recovery = smoothing(100.);
    }

    pub fn process(&mut self, input: [f32; 2], reduction: &mut [f32; 4]) -> [f32; 2] {
        let (low, rest) = self.low.process(input);
        let (mid, high) = self.high.process(rest);
        let mut mix = input;
        for (i, band) in [low, mid, high].into_iter().enumerate() {
            let value = peak(band);
            let env = &mut self.envelope[i];
            // Instant attack for peak detection. Apply attack to gain reduction,
            // so the detector does not underestimate short or alternating peaks.
            *env = value.max(*env * (1. - self.release));
            if !self.enabled || self.slope == 0. {
                reduction[i] = 0.;
                continue;
            }
            let target = if *env > self.thresholds[i] {
                20. * self.slope * (*env / self.thresholds[i]).log10()
            } else {
                0.
            };
            let db = &mut reduction[i];
            *db = target.min(*db + self.attack * (target - *db));
            // Add only the change in each band, leaving unity bit-transparent.
            if *db > 0. {
                let delta = linear(-*db) - 1.;
                mix[0] += band[0] * delta;
                mix[1] += band[1] * delta;
            }
        }

        let driven = mix.map(|s| s * self.drive);
        let gain_limit = self.ceiling / peak(driven).max(self.ceiling);
        self.limiter = (self.limiter + self.recovery * (1. - self.limiter)).min(gain_limit);
        reduction[3] = -20. * self.limiter.log10();
        driven.map(|s| (s * self.limiter).clamp(-self.ceiling, self.ceiling))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(enabled: bool) -> (Master, MasterFx) {
        let fx = MasterFx {
            enabled,
            low_hz: 200.,
            high_hz: 3000.,
            thresholds: [-12.; 3],
            ratio: 4.,
            attack_ms: 2.,
            release_ms: 100.,
            drive_db: 0.,
            ceiling_db: -0.3,
        };
        let mut master = Master::default();
        master.reset();
        master.update(&fx, 48000.);
        (master, fx)
    }

    #[test]
    fn bypass_and_unity_are_transparent() {
        let (mut master, mut fx) = setup(false);
        let mut reduction = [0.; 4];
        for active in [false, true] {
            fx.enabled = active;
            fx.ratio = if active { 1. } else { 4. };
            master.update(&fx, 48000.);
            for n in 0..512 {
                let x = (n as f32 * 0.27).sin() * 0.86;
                assert_eq!(master.process([x, -x / 3.], &mut reduction), [x, -x / 3.]);
                assert_eq!(reduction, [0.; 4]);
            }
        }
    }

    #[test]
    fn each_band_responds_independently_and_preserves_pan() {
        for (index, hz) in [30., 800., 12000.].into_iter().enumerate() {
            let (mut master, _) = setup(true);
            let mut reduction = [0.; 4];
            for n in 0..24000 {
                let x = 0.8 * (2. * PI * hz * n as f32 / 48000.).sin();
                let [l, r] = master.process([x, -x / 4.], &mut reduction);
                assert!((r + l / 4.).abs() < 1e-6);
            }
            assert!(reduction[index] > 6., "{reduction:?}");
            reduction[index] = 0.;
            assert_eq!(reduction, [0.; 4]);
        }
    }

    #[test]
    fn maximizer_links_channels_and_recovers() {
        let (mut master, mut fx) = setup(false);
        fx.drive_db = 6.;
        fx.ceiling_db = -3.;
        master.update(&fx, 48000.);
        let mut reduction = [0.; 4];
        let [l, r] = master.process([-2., 1.], &mut reduction);
        assert!((l + linear(-3.)).abs() < 1e-6);
        assert_eq!(r, -l / 2.);
        assert!((reduction[3] - 15.0206).abs() < 0.001);
        for _ in 0..48000 {
            master.process([0.; 2], &mut reduction);
        }
        assert!(reduction[3] < 0.002);
    }
}
