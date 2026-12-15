//! Schism's default SF0 and Z80–Z8F internal filter macros.
//! Coefficients follow player/filters.c with normalized floating-point samples.
use engine::{Cell, MIDI_MACRO, OFF, SPECIAL};

pub(super) struct Filter {
    rate: f32,
    cutoff: u8,
    resonance: u8,
    bank: u8,
    coefficients: Option<[f32; 3]>,
    history: [f32; 2],
}

impl Filter {
    pub fn new(rate: u32) -> Self {
        Self {
            rate: rate as f32,
            cutoff: 127,
            resonance: 0,
            bank: 0,
            coefficients: None,
            history: [0.; 2],
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new(self.rate as u32);
    }

    pub fn instrument(&mut self, modulation: &engine::it::Modulation) {
        self.cutoff = modulation.cutoff.unwrap_or(self.cutoff).min(127);
        self.resonance = modulation.resonance.unwrap_or(self.resonance).min(127);
    }

    pub fn row(&mut self, cell: Cell) {
        let new_note = cell
            .note
            .into_iter()
            .chain(cell.extra_notes.into_iter().flatten())
            .any(|n| n < OFF);
        let changed = match (cell.fx, cell.value) {
            (SPECIAL, v @ 0xf0..=0xff) => {
                self.bank = v & 15;
                false
            }
            (MIDI_MACRO, v @ 0..=127) if self.bank == 0 => {
                self.cutoff = v;
                true
            }
            (MIDI_MACRO, v @ 0x80..=0x8f) => {
                self.resonance = (v & 15) * 8;
                true
            }
            _ => false,
        };
        if !changed && !new_note {
            return;
        }
        self.tune(1., new_note);
    }

    pub fn tune(&mut self, scale: f32, new_note: bool) {
        // Fully open with zero resonance bypasses only on a fresh note.
        if self.cutoff == 127 && self.resonance == 0 && scale >= 1. {
            if new_note {
                self.coefficients = None;
            }
            return;
        }
        if new_note || self.coefficients.is_none() {
            self.history = [0.; 2];
        }
        let hz = (110. * (self.cutoff as f32 * scale / 24. + 0.25).exp2()).min(self.rate * 0.5);
        let r = self.rate / (std::f32::consts::TAU * hz);
        let damping = 10_f32.powf(-3. * self.resonance as f32 / 320.);
        let d = damping * (r + 1.) - 1.;
        let e = r * r;
        let gain = 1. / (1. + d + e);
        self.coefficients = Some([gain, (d + 2. * e) * gain, -e * gain]);
    }

    pub fn process(&mut self, input: f32) -> f32 {
        let Some([a, b, c]) = self.coefficients else {
            return input;
        };
        let [last, prev] = self.history;
        let output = a * input + b * last + c * prev;
        self.history = [output.clamp(-2., 2.), last];
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn z(value: u8) -> Cell {
        Cell {
            fx: MIDI_MACRO,
            value,
            ..Cell::default()
        }
    }

    #[test]
    fn macros_keep_channel_memory_and_bypass_on_new_notes() {
        let mut f = Filter::new(48000);
        f.row(z(0));
        assert!(f.process(1.) < 0.001);
        let low = f.coefficients;
        f.row(z(0x7f));
        assert_eq!(f.coefficients, low);
        f.row(Cell {
            note: Some(60),
            ..Cell::default()
        });
        assert_eq!(f.process(1.), 1.);
        f.row(z(0x8f));
        assert_eq!(f.resonance, 120);
        f.row(z(0x90));
        assert_eq!(f.resonance, 120);
        f.row(Cell {
            fx: SPECIAL,
            value: 0xf1,
            ..Cell::default()
        });
        f.row(z(0x12));
        assert_eq!(f.cutoff, 127);
        f.row(Cell {
            fx: SPECIAL,
            value: 0xf0,
            ..Cell::default()
        });
        f.row(z(0x12));
        assert_eq!(f.cutoff, 0x12);
        f.row(z(0x80));
        assert_eq!(f.resonance, 0);
        f.reset();
        assert_eq!(f.process(1.), 1.);
    }
}
