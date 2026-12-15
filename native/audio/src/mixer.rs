pub(crate) mod nna;
use engine::Nna;
mod it;
mod zxx;
use crate::{
    master::Master,
    voice::{VideoClock, Voice},
};
use engine::{Cell, FxKind, Kind, MAX_TRACKS, OFF, Reverb, Song, TimeFx, Track};

// An insert has a fixed memory budget. Taps older than 'valid' read as zero
// after a patch change, so clearing state never touches a full delay line.
struct Insert {
    model: Reverb,
    damped: [f32; 4],
    side: f32,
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
            model: Reverb::Classic,
            damped: [0.; 4],
            side: 0.,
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

    // Partition the existing delay memory into pre-delay, two allpasses
    // and four independently damped feedback paths. No allocation on changes.
    fn space(&mut self, input: f32, params: &TimeFx) -> f32 {
        let length = self.line.len() / 7;
        let read = |line: &[f32], section: usize, seconds: f32| {
            let delay = ((seconds * self.rate).round() as usize).clamp(1, length);
            if delay > self.valid {
                0.
            } else {
                line[section * length + (self.head + length - delay) % length]
            }
        };
        let mut x = if params.predelay_ms == 0. {
            input
        } else {
            read(&self.line, 0, params.predelay_ms * 0.001)
        };
        self.line[self.head] = input;
        let g = 0.78 * params.diffusion;
        for (i, time) in [(1, 0.00473), (2, 0.00791)] {
            let previous = read(&self.line, i, time * params.room_size);
            let y = previous - g * x;
            self.line[i * length + self.head] = x + g * y;
            x = y;
        }
        let delays = match params.reverb {
            Reverb::Studio => [0.0101, 0.0137, 0.0173, 0.0209],
            Reverb::Plate => [0.0197, 0.0233, 0.0277, 0.0311],
            Reverb::Hall => [0.0299, 0.0371, 0.0433, 0.0539],
            Reverb::Cathedral => [0.0449, 0.0587, 0.0677, 0.0811],
            Reverb::Classic => unreachable!(),
        };
        for (i, time) in delays.into_iter().enumerate() {
            let sample = read(&self.line, i + 3, time * params.room_size);
            self.damped[i] += (sample - self.damped[i]) * (1. - params.damping);
        }
        // Orthogonal feedback preserves energy before decay and damping.
        let [a, b, c, d] = self.damped;
        let feedback = [a + b + c + d, a - b + c - d, a + b - c - d, a - b - c + d];
        for (i, value) in feedback.into_iter().enumerate() {
            self.line[(i + 3) * length + self.head] = 0.5 * (x + value * params.decay);
        }
        self.head = (self.head + 1) % length;
        self.valid = (self.valid + 1).min(length);
        self.side = (a - b + c - d) * 0.32;
        (a + b - c + d) * 0.45
    }

    fn process(&mut self, input: f32, kind: FxKind, amount: f32, bpm: f32, params: &TimeFx) -> f32 {
        if self.kind != Some(kind) || (kind == FxKind::Reverb && self.model != params.reverb) {
            self.kind = Some(kind);
            self.model = params.reverb;
            self.damped = [0.; 4];
            self.side = 0.;
            self.head = 0;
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
            FxKind::Reverb if params.reverb != Reverb::Classic => self.space(input, params),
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

// Shared inserts take a mono input. Keep each hit's dry stereo position
// and direct send contributions separate until the track fader.
#[derive(Default)]
struct DrumMix {
    mono: f32,
    attenuation: [f32; 2],
    sends: [f32; 2],
}

impl DrumMix {
    fn add(&mut self, voice: &mut Voice, song: &Song) {
        let x = voice.render_at(&song.instruments, song.bpm);
        self.mono += x;
        if let Some(p) = voice.drum_mix {
            self.attenuation[0] += x * p.pan.max(0.);
            self.attenuation[1] += x * (-p.pan).max(0.);
            for (sum, amount) in self.sends.iter_mut().zip(p.sends) {
                *sum += x * amount;
            }
        }
    }

    pub fn stereo(&self) -> [f32; 2] {
        self.attenuation.map(|cut| self.mono - cut)
    }
}

// Drum tails belong to the hit, not the tracker column. Allocate at stream
// setup and process only active groups, including during offline export.
pub(super) struct KitVoices {
    voices: Vec<Voice>,
    active: u16,
    columns: [Option<usize>; 4],
}

impl KitVoices {
    pub fn new(rate: u32) -> Self {
        Self {
            voices: (0..16).map(|_| Voice::new(rate)).collect(),
            active: 0,
            columns: [None; 4],
        }
    }

    pub fn hit(&mut self, column: usize, cell: Cell, inst: &engine::Instrument) -> bool {
        let Some(drum) = cell.note.and_then(|n| inst.kind.mapped_drum(n)) else {
            self.columns[column] = None;
            return false;
        };
        let slot = drum.slot();
        for owner in &mut self.columns {
            if *owner == Some(slot) {
                *owner = None;
            }
        }
        self.columns[column] = Some(slot);
        self.voices[slot].start(cell, inst);
        self.active |= 1 << slot;
        true
    }

    pub fn clear(&mut self) {
        self.active = 0;
        self.columns.fill(None);
    }

    pub fn active(&self) -> bool {
        self.active != 0
    }

    fn render(&mut self, song: &Song, mut emit: impl FnMut(&mut Voice)) {
        let mut mask = self.active;
        while mask != 0 {
            let slot = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            let voice = &mut self.voices[slot];
            if !voice
                .instrument
                .and_then(|id| song.instruments.get(id))
                .is_some_and(|i| !i.kind.drum_map().is_empty())
            {
                self.active &= !(1 << slot);
                continue;
            }
            emit(voice);
            if !voice.active() {
                self.active &= !(1 << slot);
            }
        }
    }
}

struct Lane {
    pan_offset: f32,
    pan_target: f32,
    zoom_gain: f32,
    zoom_target: f32,
    zoom_step: f32,
    it: it::Effects,
    past: nna::Background,
    overrides: [Option<Nna>; 4],
    filter: zxx::Filter,
    kit: KitVoices,
    // Preallocate off the audio thread, then visit only sounding slots.
    voices: [Voice; 4],
    clip: Option<usize>,
    override_clock: Option<(VideoClock, usize, f32)>,
    active: u8,
    live_sample: DrumMix,
    inserts: [Insert; 4],
    automation: [Option<f32>; 6],
}

impl Lane {
    fn new(rate: u32) -> Self {
        Self {
            pan_offset: 0.,
            pan_target: 0.,
            zoom_gain: 1.,
            zoom_target: 1.,
            zoom_step: 1. / (0.02 * rate as f32),
            it: it::Effects::default(),
            past: nna::Background::new(rate),
            overrides: [None; 4],
            voices: std::array::from_fn(|_| Voice::new(rate)),
            kit: KitVoices::new(rate),
            filter: zxx::Filter::new(rate),
            active: 0,
            live_sample: DrumMix::default(),
            clip: None,
            override_clock: None,
            inserts: std::array::from_fn(|_| Insert::new(rate)),
            automation: [None; 6],
        }
    }

    fn row(&mut self, cell: Cell, song: &Song) {
        if cell.note.is_some_and(|n| n < OFF)
            && let Some(it) = song
                .instruments
                .get(cell.instrument)
                .and_then(|i| i.it.as_ref())
        {
            self.filter.instrument(&it.modulation);
        }
        self.filter.row(cell);
        let param = f32::from(cell.value) / 255.;
        match cell.fx {
            1..=4 => self.automation[(cell.fx - 1) as usize] = Some(param),
            7..=8 => self.automation[(cell.fx - 3) as usize] = Some(param),
            _ => (),
        }
        self.notes(cell, song);
        // S7x runs after the note event. Overrides stay with the foreground
        // note until it is displaced, including when entered on a blank row.
        if cell.fx == engine::SPECIAL {
            match cell.value {
                0x70 => self.past.apply(Nna::Cut),
                0x71 => self.past.apply(Nna::Off),
                0x72 => self.past.apply(Nna::Fade),
                v @ 0x73..=0x76 => self.overrides.fill(Some(Nna::ALL[(v - 0x73) as usize])),
                _ => {}
            }
        }
    }

    fn notes(&mut self, cell: Cell, song: &Song) {
        if cell.note == Some(OFF) && !cell.primary_only {
            self.release();
            return;
        }
        let notes = std::iter::once(cell.note).chain(cell.extra_notes);
        for (slot, note) in notes.enumerate() {
            let voice = &mut self.voices[slot];
            match note {
                Some(OFF..) => {
                    if let Some(hit) = self.kit.columns[slot].take() {
                        self.kit.voices[hit].off();
                    }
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
                    let action = self.overrides[slot].take();
                    let slide = cell.fx == 5
                        && voice.instrument == Some(cell.instrument)
                        && song
                            .instruments
                            .get(cell.instrument)
                            .is_some_and(|i| i.kind == Kind::Acid);
                    if !slide {
                        self.past.displace(voice, action, song);
                    }
                    if let Some(inst) = song.instruments.get(cell.instrument)
                        && inst.kind != Kind::Midi
                    {
                        if self.kit.hit(slot, Cell { note, ..cell }, inst) {
                            voice.silence();
                            self.active &= !(1 << slot);
                            continue;
                        }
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
        self.it = it::Effects::default();
        self.past.apply(Nna::Cut);
        self.overrides.fill(None);
        self.kit.clear();
        self.override_clock = None;
        self.active = 0;
        for voice in &mut self.voices {
            voice.silence();
        }
    }

    fn release(&mut self) {
        for voice in &mut self.kit.voices {
            voice.off();
        }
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
        for &slot in self.kit.columns.iter().flatten() {
            self.kit.voices[slot].retrigger(&song.instruments, volume);
        }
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
        let mut drums = std::mem::take(&mut self.live_sample);
        self.kit.render(song, |v| drums.add(v, song));
        let mut x = drums.mono + self.past.render(song);
        let mut dry = 1.;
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
        x = self.filter.process(x);
        for (i, (fx, unit)) in track.effects.iter().zip(&mut self.inserts).enumerate() {
            let amount = self.automation[i].unwrap_or(fx.amount);
            dry *= 1. - amount;
            x = unit.process(x, fx.kind, amount, song.bpm as f32, &fx.params);
        }
        // Slew by one gain unit per 20 ms, including post-fader sends.
        if self.zoom_gain != self.zoom_target {
            self.zoom_gain +=
                (self.zoom_target - self.zoom_gain).clamp(-self.zoom_step, self.zoom_step);
        }
        let level = self.it.volume.unwrap_or(track.volume) * self.zoom_gain;
        x *= level;
        for (i, send) in sends.iter_mut().enumerate() {
            *send += x * self.automation[i + 4].unwrap_or(track.sends[i]) + level * drums.sends[i];
        }
        if self.it.surround.unwrap_or(track.surround) {
            return [-x, x];
        }
        let pan = self.it.pan.unwrap_or(track.pan);
        let pan = pan + self.voices[0].it.pan * (1. - pan.abs());
        if self.pan_offset != self.pan_target {
            self.pan_offset +=
                (self.pan_target - self.pan_offset).clamp(-self.zoom_step, self.zoom_step);
        }
        let pan = (pan + self.pan_offset).clamp(-1., 1.);
        let [l, r] = drums.attenuation.map(|cut| x - cut * level * dry);
        [l * (1. - pan.max(0.)), r * (1. + pan.min(0.))]
    }
}

struct LiveVoice {
    track: usize,
    instrument: usize,
    voice: Voice,
}

pub(crate) struct Mixer {
    pub peaks: [f32; MAX_TRACKS],
    // Hold a transient for one movie frame, independent of meter decay.
    visual_hold: u32,
    visual_left: [u32; MAX_TRACKS],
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
    pub(crate) fn bands(&self) -> [f32; 3] {
        self.master.envelope
    }
    pub fn new(song: &Song, rate: u32) -> Self {
        let mut mixer = Self {
            peaks: [0.; MAX_TRACKS],
            visual_hold: rate.div_ceil(crate::FPS),
            visual_left: [0; MAX_TRACKS],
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

    /// Audition through the track mixer, using separate voices so a preview
    /// does not choke a sequenced hit. Legacy shared sounds have no own lane.
    pub fn preview_drums(&mut self, kit: &mut KitVoices, song: &Song) -> [f32; 2] {
        let mut direct = DrumMix::default();
        kit.render(song, |voice| {
            if let Some(ch) = voice
                .instrument
                .filter(|&ch| ch < song.tracks.len() && self.audible[ch])
            {
                self.lanes[ch].live_sample.add(voice, song);
            } else {
                direct.add(voice, song);
            }
        });
        direct.stereo()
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

    pub fn sounding_tracks(&self) -> u64 {
        self.visual_left
            .iter()
            .enumerate()
            .fold(0, |mask, (ch, &left)| mask | (u64::from(left > 0) << ch))
    }

    pub fn clear_activity(&mut self) {
        self.visual_left.fill(0);
    }

    pub(super) fn set_performance(&mut self, track: usize, gain: f32, pan: f32) {
        self.lanes[track].pan_target = pan;
        self.lanes[track].zoom_target = gain;
    }

    pub fn reset(&mut self) {
        self.clear_activity();
        self.live_mask = 0;
        for LiveVoice { voice, .. } in &mut self.live {
            voice.silence();
        }
        self.master.reset();
        self.reduction = [0.; 4];
        for lane in &mut self.lanes {
            lane.silence();
            lane.automation = [None; 6];
            lane.filter.reset();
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
                self.visual_left[index] = 0;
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
            lane.play_tick(rows[tick.track_rows[i] as usize][i], tick.tick, song);
            if let Some(scale) = lane.voices[0].it.filter {
                lane.filter.tune(scale, false);
            }
            lane.past.tick(song);
            if let Some(volume) = tick.retriggers[i] {
                lane.retrigger(song, volume);
            }
        }
    }

    pub fn release(&mut self) {
        for lane in &mut self.lanes {
            lane.past.apply(Nna::Off);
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
            self.lanes[*track].live_sample.add(voice, song);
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
                self.signal[i] = if lane.it.surround.unwrap_or(track.surround) {
                    s[1]
                } else {
                    (s[0] + s[1]) * 0.5
                };
                let level = s[0].abs().max(s[1].abs());
                self.peaks[i] = self.peaks[i].max(level);
                self.visual_left[i] = if level > crate::movie::SILENCE {
                    self.visual_hold
                } else {
                    self.visual_left[i].saturating_sub(1)
                };
                stereo[0] += s[0];
                stereo[1] += s[1];
            }
        }
        let delay =
            self.aux[0].process(sends[0], FxKind::Delay, 1., song.bpm as f32, &song.returns);
        let room =
            self.aux[1].process(sends[1], FxKind::Reverb, 1., song.bpm as f32, &song.returns);
        let side = self.aux[1].side;
        stereo[0] = (stereo[0] + delay + 0.8 * room + side) * song.master;
        stereo[1] = (stereo[1] + room - side + 0.8 * delay) * song.master;
        self.master.process(stereo, &mut self.reduction)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drag_pan_slews_relative_to_the_track_and_resets() {
        let mut song = Song::blank();
        song.tracks[0].pan = -0.25;
        song.tracks[0].volume = 1.;
        let mut lane = Lane::new(48000);
        for (offset, expected) in [(0.75, [0.5, 1.]), (-1., [1., 0.]), (0., [1., 0.75])] {
            lane.pan_target = offset;
            let mut last = lane.pan_offset;
            let mut output = [0.; 2];
            for _ in 0..2000 {
                lane.live_sample.mono = 1.;
                output = lane.render(&song.tracks[0], &song, &mut [0.; 2]);
                assert!((lane.pan_offset - last).abs() < 0.002);
                last = lane.pan_offset;
            }
            assert_eq!(output, expected);
        }
    }

    #[test]
    fn reverb_spaces_have_distinct_tails_and_sample_accurate_predelay() {
        let mut starts = Vec::new();
        for model in [
            Reverb::Studio,
            Reverb::Plate,
            Reverb::Hall,
            Reverb::Cathedral,
        ] {
            let mut params = TimeFx::default();
            params.select_reverb(model);
            let impulse = |fx: &TimeFx| {
                let mut unit = Insert::new(12000);
                let out: Vec<_> = (0..24000)
                    .map(|i| {
                        unit.process(if i == 0 { 1. } else { 0. }, FxKind::Reverb, 1., 120., fx)
                    })
                    .collect();
                assert!(out.iter().all(|v| v.is_finite() && v.abs() < 1.));
                assert!(out.iter().filter(|v| v.abs() > 1e-6).count() > 500);
                out.iter().position(|v| v.abs() > 1e-6).unwrap()
            };
            let start = impulse(&params);
            starts.push(start);
            params.predelay_ms += 50.;
            assert_eq!(impulse(&params), start + 600);
        }
        assert!(starts.windows(2).all(|a| a[0] < a[1]));
    }

    #[test]
    fn kit_pieces_mix_independently_and_react_to_edits() {
        use engine::Drum;
        for kind in [Kind::Kit808, Kind::Kit909] {
            let mut song = Song::blank();
            song.instruments[0] = Instrument::preset(kind);
            song.tracks[0].volume = 1.;
            let mut kick = song.instruments[0].drum_params(Drum::Kick);
            kick.pan = -1.;
            kick.volume = 0.5;
            kick.sends = [0.25, 0.75];
            song.instruments[0].drums.insert(Drum::Kick, kick);
            let mut lane = Lane::new(48000);
            let mut reference = Lane::new(48000);
            let mut original = song.clone();
            original.instruments[0].drums.clear();
            let cell = Cell {
                note: Some(36),
                ..Default::default()
            };
            lane.row(cell, &song);
            reference.row(cell, &original);
            let mut peak = 0f32;
            for _ in 0..512 {
                let [x, _] = reference.render(&original.tracks[0], &original, &mut [0.; 2]);
                let mut sends = [0.; 2];
                let pair = lane.render(&song.tracks[0], &song, &mut sends);
                assert_eq!(pair, [x * 0.5, 0.]);
                assert_eq!(sends, [x * 0.125, x * 0.375]);
                peak = peak.max(x.abs());
            }
            assert!(peak > 0.1);
            song.instruments[0].drum_solo = Some(Drum::Snare);
            assert_eq!(lane.render(&song.tracks[0], &song, &mut [0.; 2]), [0.; 2]);
            lane.row(
                Cell {
                    note: Some(38),
                    ..cell
                },
                &song,
            );
            let [l, r] = lane.render(&song.tracks[0], &song, &mut [0.; 2]);
            assert_eq!(l, r);
            assert_ne!(l, 0.);
            let mut snare = song.instruments[0].drum_params(Drum::Snare);
            snare.mute = true;
            song.instruments[0].drums.insert(Drum::Snare, snare);
            assert_eq!(lane.render(&song.tracks[0], &song, &mut [0.; 2]), [0.; 2]);
        }
    }

    #[test]
    fn drum_keys_sound_and_hats_share_one_voice() {
        let mut song = Song::blank();
        for kind in [Kind::Kit808, Kind::Kit909] {
            song.instruments[0] = Instrument::preset(kind);
            let mut rack = KitVoices::new(48000);
            let hit = |rack: &mut KitVoices, key| {
                assert!(rack.hit(
                    0,
                    Cell {
                        note: Some(key),
                        ..Default::default()
                    },
                    &song.instruments[0]
                ))
            };
            for &(key, drum) in kind.drum_map() {
                rack.clear();
                hit(&mut rack, key);
                assert_eq!(rack.active, 1 << drum.slot());
                let energy: f32 = (0..1024)
                    .map(|_| {
                        let mut out = DrumMix::default();
                        rack.render(&song, |v| out.add(v, &song));
                        out.mono.abs()
                    })
                    .sum();
                assert!(energy.is_finite() && energy > 0.01, "{kind:?} key {key}");
            }
            rack.clear();
            hit(&mut rack, 36);
            hit(&mut rack, 46);
            hit(&mut rack, 42);
            assert_eq!(rack.active, 0b10001);
        }
    }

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
    fn nna_uses_outgoing_instrument_and_preserves_sample_position() {
        let mut song = sampler();
        song.instruments[0].release = 2. / 48000.;
        song.instruments[0].fadeout = 256;
        let hit = Cell {
            note: Some(60),
            volume: 127,
            ..Cell::default()
        };
        for (action, expected) in [
            (Nna::Cut, [0., 0.]),
            (Nna::Continue, [2., 3.]),
            (Nna::Off, [2., 1.5]),
            (Nna::Fade, [1.5, 2.25]),
        ] {
            song.instruments[0].nna = action;
            let mut lane = Lane::new(48000);
            lane.row(hit, &song);
            lane.render(&song.tracks[0], &song, &mut [0.; 2]);
            lane.row(
                Cell {
                    instrument: 1,
                    ..hit
                },
                &song,
            );
            lane.past.tick(&song);
            for level in expected {
                assert!(
                    (lane.past.render(&song) * 64. - level).abs() < 0.0001,
                    "{action:?}"
                );
            }
            for _ in 0..3 {
                lane.past.tick(&song);
            }
            lane.past.render(&song);
            assert_eq!(lane.past.active(), action == Nna::Continue);
        }
    }

    #[test]
    fn s7_overrides_only_current_note_and_past_commands_leave_foreground_alone() {
        let mut song = sampler();
        song.instruments[0].fadeout = 1024;
        let mut lane = Lane::new(48000);
        let hit = Cell {
            note: Some(60),
            ..Cell::default()
        };
        let special = |value| Cell {
            fx: engine::SPECIAL,
            value,
            ..Cell::default()
        };
        for op in [0x70, 0x71, 0x72] {
            lane.row(
                Cell {
                    note: Some(60),
                    ..special(0x74)
                },
                &song,
            );
            lane.row(hit, &song);
            assert!(lane.past.active());
            lane.row(special(op), &song);
            lane.past.tick(&song);
            lane.past.render(&song);
            assert!(!lane.past.active());
            assert!(lane.voices[0].active());
            lane.row(hit, &song);
            assert!(!lane.past.active());
        }
        song.instruments[0].nna = Nna::Continue;
        for _ in 0..64 {
            lane.row(chord(), &song);
        }
        assert_eq!(lane.past.render(&song), 16. / 64.);
        lane.silence();
        assert!(!lane.past.active());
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
