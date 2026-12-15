//! Background notes retain their oscillator, sample position and envelope.
//! The pool is allocated once, with the oldest sounding note replaced first.
use crate::voice::Voice;
use engine::{Kind, Nna, Song};

struct Past {
    voice: Voice,
    level: u16,
    fading: bool,
}

pub(crate) struct Background {
    slots: Vec<Past>,
    count: usize,
}

impl Background {
    pub fn new(rate: u32) -> Self {
        Self {
            slots: (0..16)
                .map(|_| Past {
                    voice: Voice::new(rate),
                    level: 1024,
                    fading: false,
                })
                .collect(),
            count: 0,
        }
    }

    pub fn active(&self) -> bool {
        self.count != 0
    }

    pub fn displace(&mut self, voice: &mut Voice, action: Option<Nna>, song: &Song) {
        let Some(inst) = voice.instrument.and_then(|id| song.instruments.get(id)) else {
            return;
        };
        let action = action.unwrap_or(inst.nna);
        if action == Nna::Cut
            || matches!(inst.kind, Kind::Video | Kind::Midi)
            || !inst.kind.drum_map().is_empty()
        {
            return;
        }
        if self.count == self.slots.len() {
            self.slots.rotate_left(1);
            self.count -= 1;
        }
        let slot = &mut self.slots[self.count];
        self.count += 1;
        std::mem::swap(&mut slot.voice, voice);
        voice.silence();
        slot.level = 1024;
        slot.fading = action == Nna::Fade;
        if action == Nna::Off {
            slot.voice.key_off(&song.instruments);
        }
    }

    pub fn apply(&mut self, action: Nna) {
        if action == Nna::Cut {
            self.count = 0;
            return;
        }
        for slot in &mut self.slots[..self.count] {
            match action {
                Nna::Off => slot.voice.off(),
                Nna::Fade => slot.fading = true,
                _ => {}
            }
        }
    }

    pub fn tick(&mut self, song: &Song) {
        for slot in &mut self.slots[..self.count] {
            if slot.fading
                && slot
                    .voice
                    .instrument
                    .and_then(|id| song.instruments.get(id))
                    .is_some_and(|inst| inst.it.is_some())
            {
                // IT fade and envelope completion share the same fadeout counter.
                slot.voice.fade_note();
                slot.fading = false;
            }
            slot.voice.envelope_tick(&song.instruments);
            if slot.fading
                && let Some(i) = slot
                    .voice
                    .instrument
                    .and_then(|id| song.instruments.get(id))
            {
                slot.level = slot.level.saturating_sub(i.fadeout);
            }
        }
    }

    pub fn render(&mut self, song: &Song) -> f32 {
        let mut sum = 0.;
        let mut index = 0;
        while index < self.count {
            let slot = &mut self.slots[index];
            if slot.level > 0
                && slot
                    .voice
                    .instrument
                    .is_none_or(|id| id < song.instruments.len())
            {
                sum +=
                    slot.voice.render_at(&song.instruments, song.bpm) * (slot.level as f32 / 1024.);
                if slot.voice.active() {
                    index += 1;
                    continue;
                }
            }
            self.slots[index..self.count].rotate_left(1);
            self.count -= 1;
        }
        sum
    }
}
