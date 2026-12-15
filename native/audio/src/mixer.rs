use crate::{
    master::Master,
    voice::{VideoClock, Voice},
};
use engine::{Cell, FxKind, Kind, MAX_TRACKS, OFF, Song, TimeFx, Track};

// An insert has a fixed memory budget. Taps older than 'valid' read as zero
// after a patch change, so clearing state never touches a full delay line.
struct Insert {
    line: Vec<f32>,
    head: usize,
    valid: usize,
    tone: f32,
    phase: f32,
    rate: f32,
    kind: Option<FxKind>,
}

impl Insert {
    fn new(rate: u32) -> Self {
        Self {
            // A quarter note at the minimum of 32 BPM needs 1.875 s.
            line: vec![0.; 2 * rate as usize],
            head: 0,
            valid: 0,
            tone: 0.,
            phase: 0.,
            rate: rate as f32,
            kind: None,
        }
    }

    fn tap(&self, seconds: f32) -> f32 {
        let n = ((self.rate * seconds) as usize).clamp(1, self.line.len());
        if n > self.valid {
            return 0.;
        }
        self.line[(self.head + self.line.len() - n) % self.line.len()]
    }

    fn push(&mut self, value: f32) {
        self.line[self.head] = value;
        self.head = (self.head + 1) % self.line.len();
        self.valid = (self.valid + 1).min(self.line.len());
    }

    fn process(&mut self, input: f32, kind: FxKind, amount: f32, bpm: f32, params: &TimeFx) -> f32 {
        if self.kind != Some(kind) {
            self.kind = Some(kind);
            self.valid = 0;
            self.tone = 0.;
            self.phase = 0.;
        }
        let wet = match kind {
            FxKind::Distortion => (input * (1. + 18. * amount)).tanh(),
            FxKind::Filter => {
                self.tone += (input - self.tone) * (1. - 0.99 * amount);
                self.tone
            }
            FxKind::Chorus => {
                self.phase = (self.phase + 2.4 / self.rate) % std::f32::consts::TAU;
                let x = self.tap(0.018 + 0.004 * self.phase.sin());
                self.push(input);
                0.5 * (input + x)
            }
            FxKind::Delay => {
                let x = self.tap(params.delay_seconds(bpm));
                // Darker repeats are progressively filtered through the feedback path.
                self.tone = if params.tone == 1. {
                    x
                } else {
                    self.tone + (0.01 + 0.99 * params.tone * params.tone) * (x - self.tone)
                };
                self.push(input + params.feedback * self.tone);
                self.tone
            }
            FxKind::Reverb => {
                let size = params.room_size;
                let x = (self.tap(0.0311 * size) + self.tap(0.0437 * size)
                    - self.tap(0.0593 * size)
                    + self.tap(0.0761 * size))
                    * 0.25;
                self.tone += (1. - params.damping) * (x - self.tone);
                self.push(input + params.decay * self.tone);
                self.tone
            }
        };
        input + (wet - input) * amount
    }
}

struct Lane {
    // Preallocate off the audio thread, then visit only sounding slots.
    voices: [Voice; 4],
    clip: Option<usize>,
    override_clock: Option<(VideoClock, usize, f32)>,
    active: u8,
    live_sample: f32,
    inserts: [Insert; 4],
    automation: [Option<f32>; 6],
}

impl Lane {
    fn new(rate: u32) -> Self {
        Self {
            voices: std::array::from_fn(|_| Voice::new(rate)),
            active: 0,
            live_sample: 0.,
            clip: None,
            override_clock: None,
            inserts: std::array::from_fn(|_| Insert::new(rate)),
            automation: [None; 6],
        }
    }

    fn row(&mut self, cell: Cell, song: &Song) {
        let param = f32::from(cell.value) / 255.;
        match cell.fx {
            1..=4 => self.automation[(cell.fx - 1) as usize] = Some(param),
            7..=8 => self.automation[(cell.fx - 3) as usize] = Some(param),
            _ => (),
        }
        if cell.note == Some(OFF) && !cell.primary_only {
            self.release();
            return;
        }
        let notes = std::iter::once(cell.note).chain(cell.extra_notes);
        for (slot, note) in notes.enumerate() {
            let voice = &mut self.voices[slot];
            match note {
                Some(OFF..) => {
                    voice.off();
                    if self
                        .override_clock
                        .as_ref()
                        .is_some_and(|(_, key, _)| *key == slot)
                    {
                        self.override_clock = None;
                    }
                }
                Some(pitch) => {
                    if let Some(inst) = song.instruments.get(cell.instrument)
                        && inst.kind != Kind::Midi
                    {
                        if inst.kind == Kind::Video
                            && let Some(id) = self.clip
                        {
                            self.override_clock = Some((VideoClock::new(id), slot, pitch as f32));
                        }
                        voice.start(Cell { note, ..cell }, inst);
                        self.active |= 1 << slot;
                    } else {
                        // Hardware events are scheduled separately by the MIDI sink.
                        voice.silence();
                        self.active &= !(1 << slot);
                    }
                }
                None => {}
            }
        }
    }

    fn silence(&mut self) {
        self.override_clock = None;
        self.active = 0;
        for voice in &mut self.voices {
            voice.silence();
        }
    }

    fn release(&mut self) {
        if self
            .override_clock
            .as_ref()
            .is_some_and(|(_, slot, _)| *slot < self.voices.len())
        {
            self.override_clock = None;
        }
        for voice in &mut self.voices {
            voice.off();
        }
    }

    fn retrigger(&mut self, song: &Song, volume: u16) {
        if let Some((clock, slot, _)) = &mut self.override_clock
            && *slot < self.voices.len()
            && let Some(id) = self.clip
        {
            *clock = VideoClock::new(id);
        }
        for voice in &mut self.voices {
            voice.retrigger(&song.instruments, volume);
        }
    }

    fn render(&mut self, track: &Track, song: &Song, sends: &mut [f32; 2]) -> [f32; 2] {
        let mut x = std::mem::take(&mut self.live_sample);
        let mut remaining = self.active;
        while remaining != 0 {
            let slot = remaining.trailing_zeros() as usize;
            remaining &= remaining - 1;
            let voice = &mut self.voices[slot];
            x += voice.render_at(&song.instruments, song.bpm);
            if !voice.active() {
                self.active &= !(1 << slot);
            }
        }
        for (i, (fx, unit)) in track.effects.iter().zip(&mut self.inserts).enumerate() {
            x = unit.process(
                x,
                fx.kind,
                self.automation[i].unwrap_or(fx.amount),
                song.bpm as f32,
                &fx.params,
            );
        }
        x *= track.volume;
        for (i, send) in sends.iter_mut().enumerate() {
            *send += x * self.automation[i + 4].unwrap_or(track.sends[i]);
        }
        [x * (1. - track.pan.max(0.)), x * (1. + track.pan.min(0.))]
    }
}

struct LiveVoice {
    track: usize,
    instrument: usize,
    voice: Voice,
}

pub(crate) struct Mixer {
    pub peaks: [f32; MAX_TRACKS],
    pub signal: [f32; MAX_TRACKS],
    lanes: Vec<Lane>,
    // Controller voices are independent of the four sequencer columns.
    live: Vec<LiveVoice>,
    live_mask: u16,
    aux: [Insert; 2],
    audible: [bool; MAX_TRACKS],
    master: Master,
    pub reduction: [f32; 4],
    pub silence_limit: u32,
    rate: f32,
}

impl Mixer {
    pub fn new(song: &Song, rate: u32) -> Self {
        let mut mixer = Self {
            peaks: [0.; MAX_TRACKS],
            signal: [0.; MAX_TRACKS],
            live: (0..16)
                .map(|_| LiveVoice {
                    track: 0,
                    instrument: 0,
                    voice: Voice::new(rate),
                })
                .collect(),
            live_mask: 0,
            lanes: (0..MAX_TRACKS).map(|_| Lane::new(rate)).collect(),
            aux: [Insert::new(rate), Insert::new(rate)],
            audible: [false; MAX_TRACKS],
            master: Master::default(),
            reduction: [0.; 4],
            silence_limit: 0,
            rate: rate as f32,
        };
        mixer.master.reset();
        mixer.update(song);
        mixer
    }

    pub fn has_live(&self) -> bool {
        self.live_mask != 0
    }

    pub fn live_on(&mut self, pad: usize, route: engine::PadRoute, velocity: u8, song: &Song) {
        self.live_off(pad);
        if !self.audible[route.track] {
            return;
        }
        let LiveVoice {
            track,
            instrument,
            voice,
        } = &mut self.live[pad];
        *instrument = route.instrument;
        *track = route.track;
        let inst = &song.instruments[route.instrument];
        let lane = &mut self.lanes[*track];
        if inst.kind == Kind::Video
            && let Some(id) = lane.clip
        {
            lane.override_clock = Some((VideoClock::new(id), 4 + pad, route.note as f32));
        }
        voice.start(
            Cell {
                note: Some(route.note),
                instrument: route.instrument,
                volume: velocity,
                ..Cell::default()
            },
            inst,
        );
        self.live_mask |= 1 << pad;
    }

    pub fn live_off(&mut self, pad: usize) {
        let LiveVoice { track, voice, .. } = &mut self.live[pad];
        voice.off();
        let clock = &mut self.lanes[*track].override_clock;
        if clock.as_ref().is_some_and(|(_, slot, _)| *slot == 4 + pad) {
            *clock = None;
        }
    }

    pub fn reset(&mut self) {
        self.live_mask = 0;
        for LiveVoice { voice, .. } in &mut self.live {
            voice.silence();
        }
        self.master.reset();
        self.reduction = [0.; 4];
        for lane in &mut self.lanes {
            lane.silence();
            lane.automation = [None; 6];
            for fx in &mut lane.inserts {
                fx.kind = None;
            }
        }
        for fx in &mut self.aux {
            fx.kind = None;
        }
    }

    pub fn update(&mut self, song: &Song) {
        self.master.update(&song.master_fx, self.rate);
        let longest_chain = song
            .tracks
            .iter()
            .map(|t| {
                t.effects
                    .iter()
                    .filter(|effect| effect.kind == FxKind::Delay)
                    .map(|fx| fx.params.delay_seconds(song.bpm as f32))
                    .sum::<f32>()
            })
            .fold(0., f32::max);
        // Include the shared delay plus margin for room and modulation taps.
        self.silence_limit = ((longest_chain + song.returns.delay_seconds(song.bpm as f32) + 1.)
            * self.rate)
            .ceil() as u32;
        let solo = song.tracks.iter().any(|t| t.solo);
        for (index, lane) in self.lanes.iter_mut().enumerate() {
            let clip = song
                .video_layers
                .iter()
                .find(|l| l.track == index)
                .and_then(|l| match l.source {
                    engine::LayerSource::Clip(id) if song.instruments[id].kind == Kind::Video => {
                        Some(id)
                    }
                    _ => None,
                });
            if lane.clip != clip {
                lane.override_clock = None;
                lane.clip = clip;
            }
            self.audible[index] = song
                .tracks
                .get(index)
                .is_some_and(|t| !t.mute && (!solo || t.solo));
            if !self.audible[index] {
                self.signal[index] = 0.;
                lane.silence();
            }
        }
        for (
            pad,
            LiveVoice {
                track,
                instrument,
                voice,
            },
        ) in self.live.iter_mut().enumerate()
        {
            if !self.audible[*track] || song.instruments.get(*instrument).is_none() {
                voice.silence();
                self.live_mask &= !(1 << pad);
            }
        }
    }

    pub fn tick(&mut self, song: &Song, tick: engine::Tick) {
        let rows = &song.patterns[tick.pattern].rows;
        for (i, lane) in self.lanes.iter_mut().take(song.tracks.len()).enumerate() {
            if !self.audible[i] {
                continue;
            }
            if tick.tick == 0 {
                lane.row(rows[tick.track_rows[i] as usize][i], song);
            }
            if let Some(volume) = tick.retriggers[i] {
                lane.retrigger(song, volume);
            }
        }
    }

    pub fn release(&mut self) {
        for lane in &mut self.lanes {
            lane.release();
        }
    }

    /// Called once per block. Later slots win simultaneous triggers.
    pub fn video_frame(
        &self,
        audition: &Voice,
        tracks: &mut [usize; MAX_TRACKS],
    ) -> Option<(usize, usize)> {
        let mut latest = audition.video_frame();
        for (i, (dest, lane)) in tracks.iter_mut().zip(&self.lanes).enumerate() {
            if let Some((clock, _, _)) = &lane.override_clock {
                *dest = clock.packed();
            }
            if lane.active == 0 && !self.has_live() {
                continue;
            }
            let mut active = None;
            for voice in lane.voices.iter().chain(
                self.live
                    .iter()
                    .filter(|slot| slot.track == i)
                    .map(|slot| &slot.voice),
            ) {
                if let Some(candidate) = voice.video_frame()
                    && active.is_none_or(|current: (u64, usize, usize)| candidate.0 <= current.0)
                {
                    active = Some(candidate);
                }
            }
            if let Some((age, id, frame)) = active {
                if lane.clip.is_none() {
                    *dest = 1 + (frame << 8) + id;
                }
                if latest.is_none_or(|current| age <= current.0) {
                    latest = active;
                }
            }
        }
        latest.map(|(_, id, frame)| (id, frame))
    }

    pub fn render(&mut self, song: &Song) -> [f32; 2] {
        let mut mask = self.live_mask;
        while mask != 0 {
            let pad = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            let LiveVoice { track, voice, .. } = &mut self.live[pad];
            self.lanes[*track].live_sample += voice.render_at(&song.instruments, song.bpm);
            if !voice.active() {
                self.live_mask &= !(1 << pad);
            }
        }
        let mut stereo = [0.; 2];
        let mut sends = [0.; 2];
        for (i, (track, lane)) in song.tracks.iter().zip(&mut self.lanes).enumerate() {
            if self.audible[i] {
                if let Some((clock, _, note)) = &mut lane.override_clock
                    && clock
                        .step(&song.instruments, *note, self.rate, song.bpm)
                        .is_none()
                {
                    lane.override_clock = None;
                }
                let s = lane.render(track, song, &mut sends);
                self.signal[i] = (s[0] + s[1]) * 0.5;
                self.peaks[i] = self.peaks[i].max(s[0].abs()).max(s[1].abs());
                stereo[0] += s[0];
                stereo[1] += s[1];
            }
        }
        let delay =
            self.aux[0].process(sends[0], FxKind::Delay, 1., song.bpm as f32, &song.returns);
        let room =
            self.aux[1].process(sends[1], FxKind::Reverb, 1., song.bpm as f32, &song.returns);
        stereo[0] = (stereo[0] + delay + 0.8 * room) * song.master;
        stereo[1] = (stereo[1] + room + 0.8 * delay) * song.master;
        self.master.process(stereo, &mut self.reduction)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::{Instrument, RETRIG, Sample, Transport};

    #[test]
    fn impulse_response_reflects_timing_feedback_tone_size_decay_and_damping() {
        fn impulse(kind: FxKind, fx: TimeFx) -> Vec<f32> {
            let mut unit = Insert::new(10000);
            (0..10000)
                .map(|i| unit.process(if i == 0 { 1. } else { 0. }, kind, 1., 120., &fx))
                .collect()
        }
        let mut fx = TimeFx::default();
        let a = impulse(FxKind::Delay, fx);
        assert_eq!(a[2500], 1.);
        assert_eq!(a[5000], 0.46);
        fx.delay_ticks = 6;
        fx.feedback = 0.25;
        let b = impulse(FxKind::Delay, fx);
        assert_eq!(b[1250], 1.);
        assert_eq!(b[2500], 0.25);
        fx.tone = 0.2;
        let c = impulse(FxKind::Delay, fx);
        assert!(c[1250] < 0.1 && c[1251] > 0.);

        let room = impulse(FxKind::Reverb, fx);
        assert_eq!(room[311], 0.175);
        fx.room_size = 2.;
        fx.damping = 0.;
        let big = impulse(FxKind::Reverb, fx);
        assert!(big[..622].iter().all(|&x| x == 0.));
        assert_eq!(big[622], 0.25);
        assert!(big[1244] > 0.);
        fx.decay = 0.;
        let short = impulse(FxKind::Reverb, fx);
        assert_eq!(short[1244], 0.);
    }

    fn sampler() -> Song {
        let mut song = Song::blank();
        song.tracks[0].volume = 1.;
        song.master = 1.;
        song.instruments[0] = Instrument {
            sample: Some(Sample {
                rate: 48000,
                pcm: (1..=16).map(|n| n as f32 / 64.).collect(),
                ..Default::default()
            }),
            looping: true,
            release: 0.,
            ..Instrument::preset(Kind::Sampler)
        };
        song
    }

    fn chord() -> Cell {
        Cell {
            note: Some(60),
            extra_notes: [Some(72), Some(84), Some(96)],
            volume: 127,
            ..Cell::default()
        }
    }

    #[test]
    fn four_pitches_mix_and_retrigger_on_the_same_tick() {
        let mut song = sampler();
        song.patterns[0].rows[0][0] = Cell {
            fx: RETRIG,
            value: 1,
            ..chord()
        };
        let mut mixer = Mixer::new(&song, 48000);
        let mut clock = Transport::new(None);
        let tick = clock.advance(&song, 48000).unwrap();
        mixer.tick(&song, tick);
        assert_eq!(mixer.render(&song), [4. / 64.; 2]);
        // Four independent sample cursors advance by 1, 2, 4 and 8 frames.
        assert_eq!(mixer.render(&song), [19. / 64.; 2]);
        let tick = (0..48000)
            .find_map(|_| clock.advance(&song, 48000))
            .expect("second tick");
        assert_eq!(tick.retriggers[0], Some(256));
        mixer.tick(&song, tick);
        assert_eq!(mixer.render(&song), [4. / 64.; 2]);
    }

    #[test]
    fn primary_off_preserves_upper_columns_and_live_pads() {
        let song = sampler();
        let mut mixer = Mixer::new(&song, 48000);
        mixer.lanes[0].row(chord(), &song);
        let route = engine::PadRoute {
            track: 0,
            ..Default::default()
        };
        mixer.live_on(0, route, 127, &song);
        mixer.live_on(1, route, 127, &song);
        assert_eq!(mixer.render(&song), [6. / 64.; 2]);
        mixer.lanes[0].row(
            Cell {
                note: Some(OFF),
                primary_only: true,
                ..Cell::default()
            },
            &song,
        );
        mixer.live_off(0);
        mixer.render(&song);
        // Zero release takes one sample to finish.
        mixer.render(&song);
        assert_eq!(mixer.lanes[0].active, 0b1110);
        assert_eq!(mixer.live_mask, 0b10);
    }

    #[test]
    fn sparse_edits_and_bass_changes_preserve_other_sample_cursors() {
        let song = sampler();
        let mut lane = Lane::new(48000);
        let render = |lane: &mut Lane| lane.render(&song.tracks[0], &song, &mut [0.; 2]);
        lane.row(chord(), &song);
        render(&mut lane);
        lane.row(
            Cell {
                extra_notes: [None, Some(OFF), None],
                ..Cell::default()
            },
            &song,
        );
        render(&mut lane);
        render(&mut lane);
        assert_eq!(lane.active, 0b1011);
        lane.row(
            Cell {
                note: Some(60),
                volume: 127,
                ..Cell::default()
            },
            &song,
        );
        // The new bass starts at sample 1. The held voices have advanced
        // three frames at 2x and 8x, so they contribute samples 7 and 9.
        assert_eq!(render(&mut lane), [17. / 64.; 2]);
        assert_eq!(lane.active, 0b1011);
        lane.row(
            Cell {
                note: Some(OFF),
                ..Cell::default()
            },
            &song,
        );
        render(&mut lane);
        assert_eq!(render(&mut lane), [0.; 2]);
        lane.row(
            Cell {
                extra_notes: [None, None, Some(60)],
                volume: 127,
                ..Cell::default()
            },
            &song,
        );
        assert_eq!(render(&mut lane), [1. / 64.; 2]);
        assert_eq!(lane.active, 0b1000);
        lane.row(
            Cell {
                note: Some(OFF),
                ..Cell::default()
            },
            &song,
        );
        render(&mut lane);
        assert_eq!(render(&mut lane), [0.; 2]);
        assert_eq!(lane.active, 0);
    }
}
