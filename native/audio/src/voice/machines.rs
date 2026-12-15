//! Synthesized drum-machine voices. Each track keeps its own pitch and tail.
use super::{Instrument, Kind, TAU, Voice};
use engine::Drum;

impl Voice {
    fn partial(&self, hz: f32, t: f32) -> f32 {
        (TAU * self.drum_frequency(hz, 0.26) * t).sin()
    }

    pub(super) fn machine(
        &mut self,
        inst: &Instrument,
        drum: Drum,
        t: f32,
        tune: f32,
        noise: f32,
    ) -> f32 {
        let hard = matches!(inst.kind, Kind::Drum909(_) | Kind::Kit909);
        let (tone, drive, decay, volume) = if let Some(p) = self.drum_mix {
            // Global knobs trim the individual sounds around the factory kit.
            let base = engine::DrumParams::preset(inst.kind, drum);
            let muted = p.mute || inst.drum_solo.is_some_and(|solo| solo != drum);
            (
                (inst.brightness + (p.tone - base.tone)).clamp(0., 1.),
                (inst.drive + (p.drive - base.drive)).clamp(0., 1.),
                p.decay * inst.decay,
                if muted { 0. } else { p.volume },
            )
        } else {
            (inst.brightness, inst.drive, inst.decay, 1.)
        };
        let decay = decay.max(0.035);
        if t >= decay {
            self.instrument = None;
            return 0.;
        }
        let env = (-6.91 * t / decay).exp();
        let raw = match drum {
            Drum::Kick => {
                // A short pitch impulse excites the 808 sub. The 909 has a
                // longer pitch sweep, a harder body and a filtered beater.
                let hz = if hard {
                    52. + (105. + tone * 98.) * (-53. * t).exp() + 235. * (-580. * t).exp()
                } else {
                    49. + (46. + 98. * tone) * (-125. * t).exp()
                };
                let body = self.drum_tone(hz * tune);
                let click = self.drum_band(0, noise, (900. + 2800. * tone) * tune, 1.);
                let transient = if hard {
                    1.05 * click * (-235. * t).exp() + 0.24 * body * (-32. * t).exp()
                } else {
                    0.38 * click * (-400. * t).exp()
                };
                0.95 * body + transient * tone
            }
            Drum::Snare => {
                let (low, high, wire) = if hard {
                    (180., 330., 4800.)
                } else {
                    (168., 238., 2900.)
                };
                let body = self
                    .drum_tone(low * tune * (1. + if hard { 0.38 * (-90. * t).exp() } else { 0. }));
                let ring = self.partial(high * tune, t);
                let buzz = self.drum_band(0, noise, wire * tune, 0.85);
                let rasp = self.drum_band(1, noise, (1050. + 900. * tone) * tune, 1.4);
                (body * 0.65 + ring * 0.33) * (-t * if hard { 18. } else { 9. }).exp()
                    + (buzz * 1.55 + rasp * 0.85) * (0.25 + tone)
            }
            Drum::ClosedHat | Drum::PedalHat | Drum::OpenHat | Drum::Crash | Drum::Ride => {
                let ride = drum == Drum::Ride;
                // Inharmonic metallic partials plus two bands of filtered noise.
                let pitch = tune
                    * match drum {
                        Drum::Ride => 0.55,
                        Drum::Crash => 0.77,
                        Drum::PedalHat => 0.86,
                        _ => 1.,
                    };
                let metal = [3260., 4077., 5231., 6317., 8017., 9293.]
                    .into_iter()
                    .map(|f| self.partial(f * pitch, t))
                    .sum::<f32>()
                    * 0.105;
                let fizz = self.drum_band(0, noise, (5200. + 5500. * tone) * pitch, 1.3);
                let bell = self.drum_band(1, noise, 3850. * pitch, 3.);
                let stick = if ride {
                    0.26 * self.partial(890. * tune, t) * (-6. * t).exp()
                } else {
                    0.
                };
                let metallic = if drum == Drum::Crash {
                    0.3
                } else if hard {
                    0.52
                } else {
                    1.
                };
                let attack = if drum == Drum::ClosedHat {
                    1.
                } else {
                    0.75 + 0.65 * (-80. * t).exp()
                };
                stick
                    + attack
                        * (metal * metallic
                            + bell * 0.48
                            + fizz * (0.35 + tone) * if hard { 1.35 } else { 0.85 })
            }
            Drum::Clap => {
                let spacing = if hard { 0.009 } else { 0.011 };
                let hit = (t / spacing).floor().min(3.);
                let age = t - hit * spacing;
                let palm = self.drum_band(0, noise, if hard { 1250. } else { 880. } * tune, 1.55);
                let snap = self.drum_band(1, noise, (1900. + 2100. * tone) * tune, 1.);
                let burst = (-330. * age).exp() * (1. + 0.42 * hit);
                let room = if hit >= 3. { 1. } else { 0. };
                palm * (1.4 * burst + room) + snap * (0.45 + tone) * (burst + 0.78 * room)
            }
            Drum::LowTom | Drum::Tom | Drum::HighTom => {
                let tune = tune
                    * match drum {
                        Drum::LowTom => 0.75,
                        Drum::HighTom => 1.5,
                        _ => 1.,
                    };
                let root = if hard { 118. } else { 103. };
                let membrane =
                    self.drum_tone(root * tune * (1. + (0.16 + tone * 0.5) * (-38. * t).exp()));
                let knock = self.partial(root * tune * 1.63, t);
                0.82 * membrane
                    + tone
                        * (0.38 * knock + noise * if hard { 0.38 } else { 0.14 })
                        * (-32. * t).exp()
            }
            Drum::Rim => {
                let root = if hard { 480. } else { 590. };
                let wood =
                    self.partial(root * tune, t) + 0.64 * self.partial(root * tune * 1.47, t);
                let snap = self.drum_band(0, noise, 2200. * tune, 2.);
                0.62 * wood
                    + tone * (snap + 0.4 * self.partial(1750. * tune, t)) * (-110. * t).exp()
            }
            Drum::Cowbell => {
                let low = self.partial(540. * tune, t);
                let high = self.partial(800. * tune, t);
                let overtone = self.partial(1620. * tune, t) + self.partial(2400. * tune, t);
                0.48 * (low + high) + 0.21 * tone * overtone * (-14. * t).exp()
            }
            Drum::LowConga | Drum::MidConga | Drum::HighConga => {
                let hz = tune
                    * match drum {
                        Drum::LowConga => 165.,
                        Drum::MidConga => 220.,
                        _ => 294.,
                    };
                let body = self.drum_tone(hz * (1. + 0.18 * (-90. * t).exp()));
                0.8 * body
                    + tone * (0.45 * self.partial(hz * 1.54, t) + 0.28 * noise) * (-55. * t).exp()
            }
            Drum::Maracas => {
                let grit = self.drum_band(0, noise, (4700. + 3500. * tone) * tune, 1.4);
                grit * 1.9 * (1. - (-260. * t).exp())
            }
            Drum::Clave => {
                let wood = self.partial(2440. * tune, t);
                0.72 * wood + tone * 0.36 * self.partial(3480. * tune, t) * (-110. * t).exp()
            }
        };
        (raw * env * (1. + 3. * drive)).tanh() * (1. - 0.18 * drive) * volume
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::Cell;

    fn hit(kind: Kind, note: u8) -> Vec<f32> {
        let bank = [Instrument::preset(kind)];
        let mut voice = Voice::new(48000);
        voice.start(
            Cell {
                note: Some(note),
                volume: 127,
                ..Cell::default()
            },
            &bank[0],
        );
        let frames = (48000. * bank[0].decay).ceil() as usize;
        let signal: Vec<_> = (0..frames + 2).map(|_| voice.render(&bank)).collect();
        assert!(!voice.active(), "{kind:?} did not finish");
        assert!(signal.iter().all(|x| x.is_finite() && x.abs() <= 1.));
        assert!(
            signal[..1000].iter().any(|x| x.abs() > 0.05),
            "{kind:?} at {note}"
        );
        signal
    }

    #[test]
    fn kits_play_and_decay_across_octaves() {
        for note in [12, 36, 84] {
            for drum in [
                Drum::Kick,
                Drum::Snare,
                Drum::ClosedHat,
                Drum::OpenHat,
                Drum::Clap,
                Drum::Tom,
                Drum::Rim,
            ] {
                let a = hit(Kind::Drum808(drum), note);
                let b = hit(Kind::Drum909(drum), note);
                assert!(
                    a.iter()
                        .zip(b)
                        .take(1000)
                        .any(|(x, y)| (x - y).abs() > 0.05)
                );
            }
            hit(Kind::Drum808(Drum::Cowbell), note);
            hit(Kind::Drum909(Drum::Ride), note);
        }
    }

    #[test]
    fn kit_edits_change_only_the_target_hit() {
        let render = |inst: &Instrument, note| {
            let mut voice = Voice::new(48000);
            voice.start(
                Cell {
                    note: Some(note),
                    ..Default::default()
                },
                inst,
            );
            (0..4096)
                .map(|_| voice.render(std::slice::from_ref(inst)))
                .collect::<Vec<_>>()
        };
        for kind in [Kind::Kit808, Kind::Kit909] {
            let mut inst = Instrument::preset(kind);
            let original = render(&inst, 36);
            let snare = render(&inst, 38);
            for param in 0..4 {
                let mut kick = engine::DrumParams::preset(kind, Drum::Kick);
                match param {
                    0 => kick.pitch = 12.,
                    1 => kick.tone = 0.,
                    2 => kick.drive = 1.,
                    _ => kick.decay = 0.04,
                }
                inst.drums.insert(Drum::Kick, kick);
                let changed = render(&inst, 36);
                assert!(
                    changed
                        .iter()
                        .zip(&original)
                        .any(|(a, b)| (a - b).abs() > 0.01)
                );
                if param == 3 {
                    assert!(changed[2000..].iter().all(|&x| x == 0.));
                }
                assert_eq!(render(&inst, 38), snare);
            }
        }
    }

    #[test]
    fn kick_tuning_and_tail() {
        let mut tails = vec![];
        for (kind, base) in [
            (Kind::Drum808(Drum::Kick), 49.),
            (Kind::Drum909(Drum::Kick), 52.),
        ] {
            for (note, ratio) in [(36, 1.), (48, 2.)] {
                let pcm = hit(kind, note);
                let crossings = pcm[4800..14400]
                    .windows(2)
                    .filter(|s| s[0] <= 0. && s[1] > 0.)
                    .count();
                assert!((crossings as f32 - base * ratio * 0.2).abs() < 1.);
                if note == 36 {
                    tails.push(pcm[19200..21600].iter().map(|x| x * x).sum::<f32>());
                }
            }
        }
        assert!(tails[0] > 10. * tails[1]);
    }
}
