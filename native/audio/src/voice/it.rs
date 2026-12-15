use super::Voice;
use engine::Instrument;

#[derive(Default)]
pub(crate) struct Playback {
    tick: u16,
    pan_tick: u16,
    pitch_tick: u16,
    pub pan: f32,
    pub transpose: f32,
    pub filter: Option<f32>,
    pub(super) released: bool,
    fading: bool,
    remaining: u16,
    pub gain: f32,
    pub pitch: f32,
}

impl Playback {
    pub fn new(inst: &Instrument) -> Self {
        Self {
            remaining: 1024,
            gain: inst
                .it
                .as_ref()
                .and_then(|it| it.modulation.volume.as_ref())
                .map_or(1., |env| env.level(0)),
            ..Self::default()
        }
    }
}
impl Voice {
    pub(crate) fn key_off(&mut self, bank: &[Instrument]) {
        if let Some(inst) = self.instrument.and_then(|id| bank.get(id))
            && let Some(it) = &inst.it
        {
            self.it.released = true;
            if it.flags & 4 != 0 {
                self.it.fading |= it
                    .modulation
                    .volume
                    .as_ref()
                    .is_none_or(|env| env.repeat.is_some());
            }
            return;
        }
        self.off();
    }

    pub(crate) fn fade_note(&mut self) {
        self.it.fading = true;
    }

    pub(crate) fn envelope_tick(&mut self, bank: &[Instrument]) {
        let Some(inst) = self.instrument.and_then(|id| bank.get(id)) else {
            return;
        };
        let Some(it) = &inst.it else {
            return;
        };
        let state = &mut self.it;
        if let Some(env) = &it.modulation.pan {
            state.pan = env.level(state.pan_tick) * 2. - 1.;
            if let Some(next) = env.next(state.pan_tick, state.released) {
                state.pan_tick = next;
            }
        }
        if let Some(env) = &it.modulation.pitch {
            let value = env.level(state.pitch_tick);
            if it.modulation.filter {
                state.filter = Some(value);
            } else {
                state.transpose = (value - 0.5) * 32.;
            }
            if let Some(next) = env.next(state.pitch_tick, state.released) {
                state.pitch_tick = next;
            }
        }
        let mut level = 1.;
        if let Some(env) = &it.modulation.volume {
            level = env.level(state.tick);
            if let Some(next) = env.next(state.tick, state.released) {
                state.tick = next;
            } else {
                state.fading = true;
                if level == 0. {
                    self.silence();
                    return;
                }
            }
        }
        if state.fading && it.flags & 4 != 0 {
            state.remaining = state.remaining.saturating_sub(inst.fadeout);
            if state.remaining == 0 {
                self.silence();
                return;
            }
        }
        state.gain = level * f32::from(state.remaining) / 1024.;
    }

    pub(crate) fn offset(&mut self, inst: &Instrument, offset: u32) {
        if let Some(s) = &inst.sample {
            let start = (s.pcm.len() as f32 * inst.start) as usize;
            let end = (s.pcm.len() as f32 * inst.end) as usize;
            let limit = self
                .region(inst, start, end)
                .map_or(end, |r| r.end)
                .saturating_sub(start);
            self.sample_pos = if offset as usize <= limit {
                f64::from(offset)
            } else if inst.it.as_ref().is_some_and(|it| it.flags & 16 != 0) {
                limit as f64
            } else {
                0.
            };
        }
    }
}
