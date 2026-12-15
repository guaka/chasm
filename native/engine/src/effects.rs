use crate::{Cell, OFF};

pub const RETRIG: u8 = b'Q';
pub const LOCAL_LOOP: u8 = b'L';

/// Schism player/effects.c fx_retrig_note and player/tables.c retrig_table_1/2.
/// Keep Schism's 0..256 precision between hits, including multiplier truncation.
fn modify_volume(volume: u16, x: u8) -> u16 {
    let v = i32::from(volume);
    let next = match x {
        1..=5 => v - (4 << (x - 1)),
        6 => v * 10 / 16,
        7 => v / 2,
        9..=13 => v + (4 << (x - 9)),
        14 => v * 24 / 16,
        15 => v * 2,
        _ => v,
    };
    next.clamp(0, 256) as u16
}

#[derive(Default, Clone, Copy)]
pub(crate) struct TrackClock {
    pub row: usize,
    next: usize,
    start: usize,
    repeats: u8,
    pub tempo: u8,
    memory: u8,
    countdown: u8,
    volume: u16,
    retrig: bool,
    held: u8,
}
impl TrackClock {
    pub fn reset_position(&mut self) {
        self.next = 0;
        self.start = 0;
        self.repeats = 0;
    }

    pub fn seek(&mut self, row: usize) {
        self.next = row;
    }

    pub fn song_loop(&mut self, count: u8) -> Option<usize> {
        self.pattern_loop(count);
        (count != 0 && self.repeats != 0).then_some(self.next)
    }

    pub fn begin_row(&mut self, length: usize) {
        if self.next >= length {
            self.reset_position();
        }
        self.row = self.next;
        self.next += 1;
    }

    // Schism fx_pattern_loop, applied to this track's cursor only.
    fn pattern_loop(&mut self, count: u8) {
        if count == 0 {
            self.start = self.row;
        } else {
            if self.repeats == 0 {
                self.repeats = count;
            } else {
                self.repeats -= 1;
                if self.repeats == 0 {
                    self.start = self.row + 1;
                    return;
                }
            }
            self.next = self.start;
        }
    }

    pub fn tick(&mut self, cell: Cell, first: bool) -> Option<u16> {
        if first {
            if cell.fx == LOCAL_LOOP && cell.value >> 4 == 0xB {
                self.pattern_loop(cell.value & 15);
            }
            self.retrig = cell.fx == RETRIG;
            if self.retrig && cell.value != 0 {
                self.memory = cell.value;
            }
            let mut onset = false;
            if cell.note == Some(OFF) {
                self.held = 0;
            } else {
                for (i, note) in std::iter::once(cell.note)
                    .chain(cell.extra_notes)
                    .enumerate()
                {
                    match note {
                        Some(OFF) => self.held &= !(1 << i),
                        Some(_) => {
                            self.held |= 1 << i;
                            onset = true;
                        }
                        None => {}
                    }
                }
            }
            if onset || cell.note == Some(OFF) {
                self.volume = (u16::from(cell.volume) * 256 + 63) / 127;
                if self.retrig {
                    self.countdown = self.memory & 15;
                }
                return None;
            }
        }
        if !self.retrig || self.held == 0 {
            return None;
        }
        self.countdown = self.countdown.saturating_sub(1);
        if self.countdown != 0 {
            return None;
        }
        self.countdown = self.memory & 15;
        self.volume = modify_volume(self.volume, self.memory >> 4);
        Some(self.volume)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn schism_volume_table() {
        assert_eq!(
            std::array::from_fn::<_, 16, _>(|x| modify_volume(96, x as u8)),
            [
                96, 92, 88, 80, 64, 32, 60, 48, 96, 100, 104, 112, 128, 160, 144, 192
            ]
        );
        assert_eq!(modify_volume(3, 1), 0);
        assert_eq!(modify_volume(190, 15), 256);
        assert_eq!(modify_volume(99, 6), 61);
    }
}
