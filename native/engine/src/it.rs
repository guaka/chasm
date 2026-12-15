//! IT metadata that cannot be represented by a native note and one effect.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItCell {
    /// 0..64 marks an explicit volume (the editable value is Cell::volume).
    pub column: Option<u8>,
    pub instrument_set: bool,
    pub cut: bool,
    pub fade: bool,
    pub reuse_volume: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Envelope {
    pub points: Vec<(u16, u8)>,
    pub sustain: Option<(u16, u16)>,
    pub repeat: Option<(u16, u16)>,
}

impl Envelope {
    pub fn level(&self, tick: u16) -> f32 {
        let n = self.points.partition_point(|&(x, _)| x <= tick);
        let Some(&(x, y)) = self.points.get(n.saturating_sub(1)) else {
            return 1.;
        };
        let mut v = f32::from(y);
        if let Some(&(end, to)) = self.points.get(n)
            && end > x
        {
            v += (f32::from(to) - v) * f32::from(tick.saturating_sub(x)) / f32::from(end - x);
        }
        (v / 64.).clamp(0., 1.)
    }

    pub fn next(&self, tick: u16, released: bool) -> Option<u16> {
        let range = if released { None } else { self.sustain }.or(self.repeat);
        if let Some((start, end)) = range
            && tick >= end
        {
            return Some(start);
        }
        (tick < self.points.last()?.0).then(|| tick + 1)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ItSample {
    pub sample_gain: u8,
    pub instrument_gain: u8,
    pub pan: Option<u8>,
    pub modulation: Modulation,
    pub flags: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Modulation {
    pub volume: Option<Envelope>,
    pub pan: Option<Envelope>,
    pub pitch: Option<Envelope>,
    pub filter: bool,
    pub cutoff: Option<u8>,
    pub resonance: Option<u8>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cell, Song, Transport};

    fn event(fx: u8, value: u8) -> Cell {
        Cell {
            it: Some(ItCell::default()),
            fx,
            value,
            ..Cell::default()
        }
    }

    #[test]
    fn loop_rewinds_all_channels_and_break_seeks_next_order() {
        let mut song = Song::blank();
        song.ticks = 1;
        song.patterns.push(song.patterns[0].clone());
        song.order.push(1);
        let rows = &mut song.patterns[0].rows;
        rows[1][1] = event(b'S', 0xb0);
        rows[2][1] = event(b'S', 0xb2);
        rows[3][0] = event(b'C', 7);
        let mut transport = Transport::new(None);
        for row in [0, 1, 2, 1, 2, 1, 2, 3, 7] {
            let tick = transport.advance(&song, 50).unwrap();
            assert_eq!(tick.row, row);
            assert_eq!(tick.pattern, usize::from(row == 7));
            assert_eq!(tick.track_rows[..2], [row as u8; 2]);
        }
    }

    #[test]
    fn tempo_slide_remembers_parameter_and_skips_first_tick() {
        let mut song = Song::blank();
        song.ticks = 3;
        song.patterns[0].rows[0][0] = event(b'T', 0x12);
        song.patterns[0].rows[1][0] = event(b'T', 0);
        let mut transport = Transport::new(None);
        for expected in [125., 127., 129., 129., 131., 133., 133.] {
            while transport.advance(&song, 1000).is_none() {}
            assert_eq!(transport.tempo(&song), expected);
        }
    }
}
