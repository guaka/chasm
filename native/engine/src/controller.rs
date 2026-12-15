//! Musical choices travel with the song. Physical MIDI bindings are local.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scale {
    #[default]
    Minor,
    Major,
    MinorPentatonic,
    MajorPentatonic,
    Dorian,
    Phrygian,
    Chromatic,
}

impl Scale {
    pub fn pitch(self, root: u8, octave: u8, pad: usize) -> u8 {
        let intervals: &[u8] = match self {
            Self::Minor => &[0, 2, 3, 5, 7, 8, 10, 12],
            Self::Major => &[0, 2, 4, 5, 7, 9, 11, 12],
            Self::MinorPentatonic => &[0, 3, 5, 7, 10, 12, 15, 17],
            Self::MajorPentatonic => &[0, 2, 4, 7, 9, 12, 14, 16],
            Self::Dorian => &[0, 2, 3, 5, 7, 9, 10, 12],
            Self::Phrygian => &[0, 1, 3, 5, 7, 8, 10, 12],
            Self::Chromatic => &[0, 1, 2, 3, 4, 5, 6, 7],
        };
        let mut pitch = 12 * (octave.min(8) + 1) + root % 12 + intervals[pad % 8];
        if pitch > 127 {
            pitch -= 12;
        }
        pitch
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kit {
    pub tracks: [Option<usize>; 8],
    pub root: u8,
    pub scale: Scale,
}

impl Song {
    pub fn kit_track(&self, index: usize) -> Option<usize> {
        if let Some(ch) = *self.controller.tracks.get(index)? {
            return (ch < self.tracks.len()).then_some(ch);
        }
        let kind = [
            Kind::Kick,
            Kind::Snare,
            Kind::Hat,
            Kind::Clap,
            Kind::Acid,
            Kind::Analog,
            Kind::Sampler,
            Kind::Video,
        ][index];
        self.instruments
            .iter()
            .take(self.tracks.len())
            .position(|i| {
                i.kind == kind
                    && match kind {
                        Kind::Sampler => i.sample.is_some(),
                        Kind::Video => i.video.is_some() || i.camera.is_some(),
                        _ => true,
                    }
            })
    }
}

/// A complete copyable routing snapshot for the audio thread.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LiveConfig {
    pub drum_track: Option<usize>,
    pub pads: [PadRoute; 16],
    pub armed: bool,
    pub forward: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PadRoute {
    pub channel: u8,
    pub key: u8,
    pub track: usize,
    pub instrument: usize,
    pub note: u8,
    pub gated: bool,
}
impl Default for PadRoute {
    fn default() -> Self {
        Self {
            channel: 0,
            key: 0,
            track: usize::MAX,
            instrument: 0,
            note: 60,
            gated: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn kit_and_legacy_defaults() {
        let mut song = Song::blank();
        assert_eq!(
            std::array::from_fn(|i| song.kit_track(i)),
            [
                Some(0),
                Some(1),
                Some(2),
                Some(5),
                Some(3),
                Some(4),
                None,
                None
            ]
        );
        let mut legacy = serde_json::to_value(&song).unwrap();
        legacy.as_object_mut().unwrap().remove("controller");
        let restored: Song = serde_json::from_value(legacy).unwrap();
        assert_eq!(restored.controller, Kit::default());
        song.controller.tracks[0] = Some(7);
        song.controller.scale = Scale::Major;
        song.patterns[0].rows[2][0].primary_only = true;
        song.patterns[0].rows[2][0].note = Some(OFF);
        let back: Song = serde_json::from_value(serde_json::to_value(&song).unwrap()).unwrap();
        assert_eq!(back.kit_track(0), Some(7));
        assert_eq!(back.controller.scale, Scale::Major);
        assert!(back.patterns[0].rows[2][0].primary_only);
    }
    #[test]
    fn pitch_layout() {
        assert_eq!(
            std::array::from_fn(|i| Scale::Minor.pitch(0, 3, i)),
            [48, 50, 51, 53, 55, 56, 58, 60]
        );
        assert!(Scale::MinorPentatonic.pitch(11, 8, 7) < 128);
    }
}
