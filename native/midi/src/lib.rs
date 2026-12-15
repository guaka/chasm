//! A single-producer MIDI queue. The audio callback computes deadlines but never
//! calls a device API, sleeps, allocates a message, or waits for the sender.
mod input;
pub use input::{Input, InputEvent, InputMessage, inputs};
mod platform;
pub use platform::devices;

use engine::{Instrument, Kind, MAX_TRACKS, Song, Tick};
use platform::{Clock, Deadline, Port};
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

static ERROR: Mutex<Option<String>> = Mutex::new(None);

/// Read once from the UI thread.
pub fn last_error() -> Option<String> {
    ERROR.lock().ok()?.take()
}

fn error(message: String) {
    if let Ok(mut slot) = ERROR.lock() {
        *slot = Some(message);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Device([u8; 255], u8);

impl Device {
    fn new(name: &str) -> Option<Self> {
        if name.is_empty() || name.len() > 255 {
            return None;
        }
        let mut bytes = [0; 255];
        bytes[..name.len()].copy_from_slice(name.as_bytes());
        Some(Self(bytes, name.len() as u8))
    }
    fn name(&self) -> &str {
        std::str::from_utf8(&self.0[..self.1 as usize]).unwrap()
    }
}

#[derive(Clone, Copy)]
struct Message {
    generation: u64,
    time: Deadline,
    device: Device,
    bytes: [u8; 3],
}

impl Message {
    fn payload(&self) -> &[u8] {
        let n = match self.bytes[0] {
            0 => 0, // connect without transmitting
            0xf8 | 0xfa | 0xfc => 1,
            0xc0..=0xcf => 2,
            _ => 3,
        };
        &self.bytes[..n]
    }
}

/// Driver-accepted messages. This second queue never blocks MIDI delivery.
#[derive(Clone, Copy)]
pub struct Sent {
    device: Device,
    pub bytes: [u8; 3],
    pub time: Instant,
}
impl Sent {
    pub fn device(&self) -> &str {
        self.device.name()
    }
}

struct Reporter(Producer<Sent>);
impl Reporter {
    fn sent(&mut self, device: Device, bytes: [u8; 3]) {
        let _ = self.0.push(Sent {
            device,
            bytes,
            time: Instant::now(),
        });
    }
}

#[derive(Default)]
struct Output {
    port: Option<Port>,
    retry: Option<Instant>,
    playing: bool,
    channels: u16,
    notes: [u128; 16],
}

impl Output {
    fn send(&mut self, msg: Message, reporter: &mut Reporter) {
        if self.port.is_none() {
            if self.retry.is_some_and(|t| t > Instant::now()) {
                return;
            }
            self.port = Port::connect(msg.device.name());
            if self.port.is_none() {
                error(format!("MIDI output unavailable: {}", msg.device.name()));
                self.retry = Some(Instant::now() + Duration::from_secs(2));
                return;
            }
        }
        let [status, note, _] = msg.bytes;
        if status == 0 {
            return;
        }
        if !self.port.as_mut().unwrap().send(msg.time, msg.payload()) {
            self.port = None;
            error(format!("MIDI send failed: {}", msg.device.name()));
            return;
        }
        reporter.sent(msg.device, msg.bytes);
        let channel = (status & 15) as usize;
        match status {
            0xfa => self.playing = true,
            0xfc => self.playing = false,
            0x90..=0x9f => {
                self.channels |= 1 << channel;
                self.notes[channel] |= 1 << note;
            }
            0x80..=0x8f => self.notes[channel] &= !(1 << note),
            _ => {}
        }
    }

    fn silence(&mut self, clock: &Clock, device: Device, reporter: &mut Reporter) {
        let Some(port) = self.port.as_mut() else {
            return;
        };
        if !self.playing && self.channels == 0 {
            return;
        }
        port.flush();
        let now = clock.now();
        let mut send = |bytes: [u8; 3]| {
            let len = if bytes[0] == 0xfc { 1 } else { 3 };
            if port.send(now, &bytes[..len]) {
                reporter.sent(device, bytes);
            }
        };
        if self.playing {
            send([0xfc, 0, 0]);
        }
        for ch in 0..16 {
            if self.channels & (1 << ch) == 0 {
                continue;
            }
            for key in 0..128 {
                if self.notes[ch] & (1 << key) != 0 {
                    send([0x80 + ch as u8, key, 0]);
                }
            }
            // Flushing the output can also cancel a pending note-off.
            send([0xb0 + ch as u8, 123, 0]);
        }
        self.channels = 0;
        self.notes = [0; 16];
        self.playing = false;
    }
}

fn sender(mut queue: Consumer<Message>, generation: Arc<AtomicU64>, mut reporter: Reporter) {
    let clock = Clock::new();
    let mut outputs = HashMap::<Device, Output>::new();
    let mut current = 0;
    loop {
        let event = queue.pop().ok();
        let next = generation.load(Ordering::Acquire);
        if next != current {
            for (&device, out) in &mut outputs {
                out.silence(&clock, device, &mut reporter);
            }
            if next == u64::MAX {
                return;
            }
            current = next;
        }
        if let Some(msg) = event {
            if msg.generation == current {
                outputs
                    .entry(msg.device)
                    .or_default()
                    .send(msg, &mut reporter);
            }
        } else {
            thread::sleep(Duration::from_micros(if outputs.is_empty() {
                2000
            } else {
                350
            }));
        }
    }
}

#[derive(Clone, Copy)]
struct Route {
    device: Device,
    channel: u8,
    program: u8,
    instrument: usize,
    key: u8,
    sounding: bool,
}

// Keep the route that started each voice. Extra notes can be entered later
// using a different instrument, channel, or even output device.
type Chord = [Option<Route>; 4];

type Key = (Device, u8, u8);

pub struct Sink {
    worker: Option<thread::JoinHandle<()>>,
    queue: Producer<Message>,
    generation: Arc<AtomicU64>,
    clock: Clock,
    block: Deadline,
    sample_rate: u32,
    routes: [Chord; MAX_TRACKS],
    audition: Option<Key>,
    live: [Option<Key>; 16],
    clocks: [Option<Device>; MAX_TRACKS],
    playing: bool,
}

// Teardown happens when the owning stream is destroyed, outside its callback.
// Wait for the worker so closing the window cannot strand notes on a device.
impl Drop for Sink {
    fn drop(&mut self) {
        self.generation.store(u64::MAX, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Default for Sink {
    fn default() -> Self {
        Self::new()
    }
}

impl Sink {
    pub fn new() -> Self {
        Self::monitored().0
    }

    pub fn monitored() -> (Self, Consumer<Sent>) {
        let (tx, rx) = RingBuffer::new(1024);
        let (mut sink, queue) = Self::channel();
        let generation = sink.generation.clone();
        sink.worker = Some(thread::spawn(move || {
            sender(queue, generation, Reporter(tx))
        }));
        (sink, rx)
    }

    fn channel() -> (Self, Consumer<Message>) {
        let (queue, consumer) = RingBuffer::new(2048);
        let clock = Clock::new();
        (
            Self {
                worker: None,
                queue,
                generation: Arc::new(AtomicU64::new(0)),
                block: clock.now(),
                clock,
                sample_rate: 48000,
                audition: None,
                live: [None; 16],
                routes: [[None; 4]; MAX_TRACKS],
                clocks: [None; MAX_TRACKS],
                playing: false,
            },
            consumer,
        )
    }

    pub fn begin_block(&mut self, lead: Duration, sample_rate: u32) {
        self.block = self.clock.add(self.clock.now(), lead);
        self.sample_rate = sample_rate.max(1);
    }

    fn send(&mut self, device: Device, time: Deadline, bytes: [u8; 3]) {
        let msg = Message {
            generation: self.generation.load(Ordering::Relaxed),
            time,
            device,
            bytes,
        };
        if self.queue.push(msg).is_err() {
            // Force worker-side note cleanup if any event is lost.
            self.stop();
        }
    }

    pub fn stop(&mut self) {
        self.generation.fetch_add(1, Ordering::Release);
        self.audition = None;
        self.live.fill(None);
        self.routes.fill([None; 4]);
        self.clocks.fill(None);
        self.playing = false;
    }

    fn deadline(&self, frame: usize) -> Deadline {
        self.clock.add(
            self.block,
            Duration::from_secs_f64(frame as f64 / self.sample_rate as f64),
        )
    }

    // All owners of one physical key share its note-off, even across tracks.
    fn held(&self) -> impl Iterator<Item = Key> + '_ {
        self.routes
            .iter()
            .flatten()
            .flatten()
            .filter(|r| r.sounding)
            .map(|r| (r.device, r.channel, r.key))
            .chain(self.live.iter().flatten().copied())
            .chain(self.audition)
    }

    fn press(
        &mut self,
        instrument: &Instrument,
        key: u8,
        velocity: u8,
        time: Deadline,
    ) -> Option<Key> {
        if key >= 128 || velocity == 0 || instrument.kind != Kind::Midi {
            return None;
        }
        let d = Device::new(&instrument.device)?;
        let ch = instrument.channel.min(15);
        // Program changes can interrupt every sounding key on the channel.
        if instrument.program < 128
            && !self
                .held()
                .any(|(device, channel, _)| channel == ch && device == d)
        {
            self.send(d, time, [0xc0 | ch, instrument.program, 0]);
        }
        if !self.held().any(|k| k == (d, ch, key)) {
            self.send(d, time, [0x90 | ch, key, velocity.min(127)]);
        }
        Some((d, ch, key))
    }

    fn release_key(&mut self, key: Key, time: Deadline) {
        if !self.held().any(|k| k == key) {
            self.send(key.0, time, [0x80 | key.1, key.2, 0]);
        }
    }

    pub fn audition(&mut self, instrument: &Instrument, key: u8) {
        self.end_audition(0);
        self.audition = self.press(instrument, key, 100, self.block);
    }

    pub fn end_audition(&mut self, frame: usize) {
        if let Some(key) = self.audition.take() {
            self.release_key(key, self.deadline(frame));
        }
    }

    pub fn live_on(
        &mut self,
        slot: usize,
        inst: &Instrument,
        note: u8,
        velocity: u8,
        frame: usize,
    ) {
        if slot >= self.live.len() {
            return;
        }
        self.live_off(slot, frame);
        self.live[slot] = self.press(inst, note, velocity, self.deadline(frame));
    }

    pub fn live_off(&mut self, slot: usize, frame: usize) {
        if let Some(key) = self.live.get_mut(slot).and_then(Option::take) {
            self.release_key(key, self.deadline(frame));
        }
    }

    fn release_voice(&mut self, track: usize, slot: usize, time: Deadline) {
        if let Some(route) = self.routes[track][slot].take()
            && route.sounding
        {
            self.release_key((route.device, route.channel, route.key), time);
        }
    }

    fn release(&mut self, track: usize, time: Deadline) {
        for slot in 0..self.routes[track].len() {
            self.release_voice(track, slot, time);
        }
    }

    fn trigger(
        &mut self,
        track: usize,
        slot: usize,
        mut route: Route,
        velocity: u8,
        time: Deadline,
    ) {
        // MIDI has no independent note IDs for duplicate keys on a channel.
        // Share the note until its last subvoice releases it.
        route.sounding = velocity > 0;
        if route.sounding
            && !self
                .held()
                .any(|k| k == (route.device, route.channel, route.key))
        {
            self.send(
                route.device,
                time,
                [0x90 | route.channel, route.key, velocity],
            );
        }
        // A zero-volume hit may become audible on a later Qxy tick.
        self.routes[track][slot] = Some(route);
    }

    /// Prepare ports and immediately release notes invalidated by a live edit.
    pub fn update(&mut self, song: &Song) {
        self.refresh(song, self.block.max(self.clock.now()));
    }

    fn refresh(&mut self, song: &Song, time: Deadline) {
        let now = self.clock.now();
        for ch in 0..MAX_TRACKS {
            for slot in 0..self.routes[ch].len() {
                if let Some(route) = self.routes[ch][slot]
                    && (ch >= song.tracks.len()
                        || !song.audible(ch)
                        || !song.instruments.get(route.instrument).is_some_and(|i| {
                            i.kind == Kind::Midi
                                && i.device == route.device.name()
                                && i.channel == route.channel
                        }))
                {
                    self.release_voice(ch, slot, time);
                }
            }
        }
        let mut next = [None; MAX_TRACKS];
        for i in &song.instruments {
            if i.kind != Kind::Midi {
                continue;
            }
            let Some(device) = Device::new(&i.device) else {
                continue;
            };
            if next.contains(&Some(device)) {
                continue;
            }
            if let Some(slot) = next.iter_mut().find(|s| s.is_none()) {
                *slot = Some(device);
                self.send(device, now, [0, 0, 0]);
            }
        }
        if !song.midi_clock {
            next.fill(None);
        }
        for device in self.clocks.into_iter().flatten() {
            if !next.contains(&Some(device)) {
                self.send(device, time, [0xfc, 0, 0]);
            }
        }
        if self.playing {
            for device in next.into_iter().flatten() {
                if !self.clocks.contains(&Some(device)) {
                    self.send(device, time, [0xfa, 0, 0]);
                }
            }
            self.clocks = next;
        }
    }

    /// Engine ticks are 24 PPQN regardless of the selected ticks per row.
    pub fn tick(&mut self, frame: usize, song: &Song, tick: Tick) {
        let time = self.deadline(frame);
        if !self.playing {
            self.playing = true;
            self.refresh(song, time);
        }
        for d in self.clocks.into_iter().flatten() {
            self.send(d, time, [0xf8, 0, 0]);
        }
        let rows = &song.patterns[tick.pattern].rows;
        for (ch, track) in song.tracks.iter().enumerate() {
            if tick.tick != 0 && tick.retriggers[ch].is_none() {
                continue;
            }
            let cell = &rows[tick.track_rows[ch] as usize][ch];
            if !song.audible(ch) {
                self.release(ch, time);
                continue;
            }
            let [a, b, c] = cell.extra_notes;
            let keys = [cell.note, a, b, c];
            let old = self.routes[ch];
            if tick.tick == 0 {
                if cell.note == Some(engine::OFF) && !cell.primary_only {
                    self.release(ch, time);
                } else {
                    for (slot, key) in keys.iter().enumerate() {
                        if key.is_some() {
                            self.release_voice(ch, slot, time);
                        }
                    }
                }
            }
            if let Some(level) = tick.retriggers[ch] {
                let velocity = (level as f32 * (127. / 256.) * track.volume).round() as u8;
                let held = self.routes[ch];
                self.release(ch, time);
                for (slot, route) in held.into_iter().enumerate() {
                    if let Some(route) = route {
                        self.trigger(ch, slot, route, velocity, time);
                    }
                }
                continue;
            }
            let Some(i) = song.instruments.get(cell.instrument) else {
                continue;
            };
            if i.kind != Kind::Midi {
                continue;
            }
            let Some(device) = Device::new(&i.device) else {
                continue;
            };
            let channel = i.channel.min(15);
            if (cell.note != Some(engine::OFF) || cell.primary_only)
                && keys.iter().flatten().any(|&k| k < 128)
            {
                if i.program < 128
                    && !old.iter().flatten().any(|r| {
                        r.channel == channel && r.device == device && r.program == i.program
                    })
                {
                    self.send(device, time, [0xc0 | channel, i.program, 0]);
                }
                let volume = (cell.volume as f32 * track.volume).round().clamp(0., 127.) as u8;
                for (slot, key) in keys.into_iter().enumerate() {
                    if let Some(key) = key.filter(|&k| k < 128) {
                        self.trigger(
                            ch,
                            slot,
                            Route {
                                device,
                                channel,
                                program: i.program,
                                instrument: cell.instrument,
                                key,
                                sounding: false,
                            },
                            volume,
                            time,
                        );
                    }
                }
            }
            if cell.fx >= 128 {
                self.send(
                    device,
                    time,
                    [0xb0 | channel, cell.fx - 128, cell.value.min(127)],
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(row: usize) -> Tick {
        Tick {
            pattern: 0,
            row,
            tick: 0,
            wrapped: false,
            track_rows: [row as u8; MAX_TRACKS],
            retriggers: [None; MAX_TRACKS],
        }
    }
    fn song() -> Song {
        let mut s = Song::blank();
        for i in &mut s.instruments[..2] {
            i.kind = Kind::Midi;
            i.device = "Test Port".into();
            i.channel = 2;
            i.program = 36;
        }
        s.tracks[0].volume = 1.;
        s.patterns[0].rows[0][0].note = Some(60);
        s
    }
    fn drain(q: &mut Consumer<Message>) -> Vec<Vec<u8>> {
        std::iter::from_fn(|| q.pop().ok())
            .filter(|msg| !msg.payload().is_empty())
            .map(|msg| msg.payload().to_vec())
            .collect()
    }
    #[test]
    fn one_clock_per_endpoint_and_aligned_message_deadlines() {
        let (mut sink, mut rx) = Sink::channel();
        let mut s = song();
        s.patterns[0].rows[0][0].fx = 0x80 + 74;
        s.patterns[0].rows[0][0].value = 255;
        sink.begin_block(Duration::from_millis(10), 48000);
        sink.tick(480, &s, row(0));
        let target = sink.clock.add(sink.block, Duration::from_millis(10));
        let messages: Vec<_> = std::iter::from_fn(|| rx.pop().ok())
            .filter(|m| !m.payload().is_empty())
            .collect();
        assert!(messages.iter().all(|m| m.time == target));
        assert_eq!(
            messages
                .iter()
                .map(|m| m.payload().to_vec())
                .collect::<Vec<_>>(),
            [
                vec![0xfa],
                vec![0xf8],
                vec![0xc2, 36],
                vec![0x92, 60, 100],
                vec![0xb2, 74, 127]
            ]
        );
        sink.tick(1480, &s, Tick { tick: 1, ..row(0) });
        assert_eq!(drain(&mut rx), [vec![0xf8]]);
    }
    #[test]
    fn retrigger_mute_and_route_change_release_original_note() {
        let (mut sink, mut rx) = Sink::channel();
        let mut s = song();
        s.midi_clock = false;
        sink.tick(0, &s, row(0));
        assert_eq!(drain(&mut rx), [vec![0xc2, 36], vec![0x92, 60, 100]]);
        sink.tick(0, &s, row(0));
        assert_eq!(drain(&mut rx), [vec![0x82, 60, 0], vec![0x92, 60, 100]]);
        s.tracks[0].mute = true;
        sink.update(&s);
        assert_eq!(drain(&mut rx), [vec![0x82, 60, 0]]);
        s.tracks[0].mute = false;
        sink.tick(0, &s, row(0));
        drain(&mut rx);
        s.instruments[0].channel = 3;
        sink.update(&s);
        assert_eq!(drain(&mut rx), [vec![0x82, 60, 0]]);
        s.patterns[0].rows[1][0].note = Some(engine::OFF);
        sink.tick(0, &s, row(0));
        sink.tick(0, &s, row(1));
        assert_eq!(
            drain(&mut rx),
            [vec![0xc3, 36], vec![0x93, 60, 100], vec![0x83, 60, 0]]
        );
    }
    // Drive the real transport at 125 BPM. One 24 PPQN tick is 960 frames.
    fn sequence(song: &Song, ticks: usize) -> Vec<Vec<Vec<u8>>> {
        let (mut sink, mut rx) = Sink::channel();
        sink.begin_block(Duration::from_millis(10), 48000);
        let mut transport = engine::Transport::new(None);
        let mut events = Vec::new();
        for frame in 0..ticks * 960 {
            if let Some(tick) = transport.advance(song, 48000) {
                sink.tick(frame, song, tick);
                let mut payloads = Vec::new();
                while let Ok(msg) = rx.pop() {
                    if !msg.payload().is_empty() {
                        assert_eq!(
                            msg.time,
                            sink.clock
                                .add(sink.block, Duration::from_millis(events.len() as u64 * 20))
                        );
                        payloads.push(msg.payload().to_vec());
                    }
                }
                events.push(payloads);
            }
        }
        assert_eq!(events.len(), ticks);
        events
    }

    #[test]
    fn q72_halves_velocity_on_the_held_route_and_q00_continues_until_off() {
        let mut s = song();
        s.bpm = 125.;
        s.ticks = 4;
        s.tracks[0].volume = 0.8;
        let rows = &mut s.patterns[0].rows;
        rows[0][0].fx = engine::RETRIG;
        rows[0][0].value = 0x72;
        rows[1][0].fx = engine::RETRIG;
        rows[1][0].instrument = 3; // no new note, so the existing MIDI route wins
        rows[2][0].note = Some(engine::OFF);
        rows[2][0].fx = engine::RETRIG;
        let events = sequence(&s, 12);
        assert_eq!(
            events[0],
            [vec![0xfa], vec![0xf8], vec![0xc2, 36], vec![0x92, 60, 80]]
        );
        for (tick, velocity) in [(2, 40), (4, 20), (6, 10)] {
            assert_eq!(
                events[tick],
                [vec![0xf8], vec![0x82, 60, 0], vec![0x92, 60, velocity]]
            );
        }
        assert_eq!(events[8], [vec![0xf8], vec![0x82, 60, 0]]);
        for tick in [1, 3, 5, 7, 9, 10, 11] {
            assert_eq!(events[tick], [vec![0xf8]]);
        }
    }

    #[test]
    fn rising_retrigger_can_start_from_silence_without_spurious_note_off() {
        let mut s = song();
        s.bpm = 125.;
        s.midi_clock = false;
        let cell = &mut s.patterns[0].rows[0][0];
        cell.volume = 0;
        cell.fx = engine::RETRIG;
        cell.value = 0x91;
        let events = sequence(&s, 3);
        assert_eq!(events[0], [vec![0xc2, 36]]);
        assert_eq!(events[1], [vec![0x92, 60, 2]]);
        assert_eq!(events[2], [vec![0x82, 60, 0], vec![0x92, 60, 4]]);
    }

    #[test]
    fn local_loop_repeats_notes_without_rewinding_other_tracks_or_cc() {
        let mut s = song();
        s.bpm = 125.;
        s.ticks = 1;
        s.midi_clock = false;
        s.instruments[1].channel = 4;
        let p = &mut s.patterns[0];
        p.resize(6, 0, 3);
        p.rows[0][0].fx = engine::LOCAL_LOOP;
        p.rows[0][0].value = 0xb0;
        p.rows[1][0].fx = engine::LOCAL_LOOP;
        p.rows[1][0].value = 0xb1;
        p.rows[1][0].note = Some(62);
        p.rows[2][0].note = Some(64);
        for (index, row) in p.rows.iter_mut().enumerate() {
            row[1].fx = 128 + 74;
            row[1].value = index as u8;
        }
        let events = sequence(&s, 6);
        for (tick, key) in [60, 62, 60, 62, 64, 60].into_iter().enumerate() {
            assert_eq!(events[tick][1], [0x92, key, 100]);
            assert_eq!(events[tick][2], [0xb4, 74, tick as u8]);
        }
    }

    #[test]
    fn chord_retrigger_shares_deadline_then_replaces_only_written_columns() {
        let mut s = song();
        s.bpm = 125.;
        s.ticks = 3;
        s.midi_clock = false;
        let rows = &mut s.patterns[0].rows;
        rows[0][0].extra_notes = [Some(64), Some(67), Some(71)];
        rows[0][0].fx = engine::RETRIG;
        rows[0][0].value = 0x72;
        rows[1][0].note = Some(62);
        rows[1][0].extra_notes[2] = Some(69);
        rows[2][0].note = Some(engine::OFF);
        rows[2][0].extra_notes[0] = Some(65); // main OFF overrides extras
        let events = sequence(&s, 7);
        let on = |key, velocity| vec![0x92, key, velocity];
        let off = |key| vec![0x82, key, 0];
        assert_eq!(
            events[0],
            [
                vec![0xc2, 36],
                on(60, 100),
                on(64, 100),
                on(67, 100),
                on(71, 100)
            ]
        );
        assert!(events[1].is_empty());
        assert_eq!(
            events[2],
            [
                off(60),
                off(64),
                off(67),
                off(71),
                on(60, 50),
                on(64, 50),
                on(67, 50),
                on(71, 50)
            ]
        );
        assert_eq!(events[3], [off(60), off(71), on(62, 100), on(69, 100)]);
        assert_eq!(events[6], [off(62), off(64), off(67), off(69)]);
    }

    #[test]
    fn bass_changes_leave_upper_chord_sounding_until_off() {
        let mut s = song();
        s.bpm = 125.;
        s.ticks = 1;
        s.midi_clock = false;
        let rows = &mut s.patterns[0].rows;
        rows[0][0].extra_notes = [Some(67), Some(79), Some(75)];
        rows[1][0].note = Some(48);
        rows[2][0].note = Some(36);
        rows[3][0].note = Some(engine::OFF);
        let events = sequence(&s, 4);
        let off = |key| vec![0x82, key, 0];
        let on = |key| vec![0x92, key, 100];
        assert_eq!(events[1], [off(60), on(48)]);
        assert_eq!(events[2], [off(48), on(36)]);
        assert_eq!(events[3], [off(36), off(67), off(79), off(75)]);
    }

    #[test]
    fn extras_play_independently_and_retain_their_channels_until_off() {
        let mut s = song();
        s.bpm = 125.;
        s.ticks = 1;
        s.midi_clock = false;
        s.instruments[1].channel = 5;
        let rows = &mut s.patterns[0].rows;
        rows[0][0].note = None;
        rows[0][0].extra_notes = [Some(60), None, Some(64)];
        rows[1][0].instrument = 1;
        rows[1][0].extra_notes = [Some(engine::OFF), Some(67), None];
        rows[3][0].extra_notes = [None, None, Some(71)];
        rows[4][0].note = Some(engine::OFF);
        let events = sequence(&s, 5);
        assert_eq!(
            events[0],
            [vec![0xc2, 36], vec![0x92, 60, 100], vec![0x92, 64, 100]]
        );
        assert_eq!(
            events[1],
            [vec![0x82, 60, 0], vec![0xc5, 36], vec![0x95, 67, 100]]
        );
        assert!(events[2].is_empty());
        assert_eq!(events[3], [vec![0x82, 64, 0], vec![0x92, 71, 100]]);
        assert_eq!(events[4], [vec![0x85, 67, 0], vec![0x82, 71, 0]]);
    }

    #[test]
    fn unison_voices_share_a_note_and_mute_releases_the_entire_chord() {
        let (mut sink, mut rx) = Sink::channel();
        let mut s = song();
        s.midi_clock = false;
        s.patterns[0].rows[0][0].extra_notes = [Some(60), Some(67), None];
        s.patterns[0].rows[1][0].extra_notes[0] = Some(engine::OFF);
        sink.tick(0, &s, row(0));
        assert_eq!(
            drain(&mut rx),
            [vec![0xc2, 36], vec![0x92, 60, 100], vec![0x92, 67, 100]]
        );
        sink.tick(0, &s, row(1));
        assert!(drain(&mut rx).is_empty());
        s.tracks[0].mute = true;
        sink.update(&s);
        assert_eq!(drain(&mut rx), [vec![0x82, 60, 0], vec![0x82, 67, 0]]);
    }

    #[test]
    fn stop_invalidates_old_queue_before_restart() {
        let (mut sink, mut rx) = Sink::channel();
        let s = song();
        sink.tick(0, &s, row(0));
        sink.stop();
        assert!(
            std::iter::from_fn(|| rx.pop().ok())
                .all(|m| m.generation != sink.generation.load(Ordering::Acquire))
        );
        sink.tick(0, &s, row(0));
        assert_eq!(drain(&mut rx)[0], [0xfa]);
    }
    #[test]
    fn live_and_sequence_share_key_until_last_release() {
        let mut s = song();
        s.midi_clock = false;
        s.patterns[0].rows[1][0].note = Some(engine::OFF);
        for sequence_first in [true, false] {
            let (mut sink, mut rx) = Sink::channel();
            sink.tick(0, &s, row(0));
            drain(&mut rx);
            sink.live_on(0, &s.instruments[0], 60, 79, 1);
            if sequence_first {
                sink.tick(2, &s, row(1));
            } else {
                sink.live_off(0, 2);
            }
            assert!(drain(&mut rx).is_empty());
            if sequence_first {
                sink.live_off(0, 3);
            } else {
                sink.tick(3, &s, row(1));
            }
            assert_eq!(drain(&mut rx), [vec![0x82, 60, 0]]);
        }
    }

    #[test]
    fn live_tracks_original_destination_and_velocity() {
        let mut s = song();
        let (mut sink, mut rx) = Sink::channel();
        sink.live_on(15, &s.instruments[0], 63, 73, 0);
        s.instruments[0].channel = 3;
        sink.live_on(15, &s.instruments[0], 64, 81, 1);
        sink.live_off(15, 2);
        sink.live_off(15, 3);
        assert_eq!(
            drain(&mut rx),
            [
                vec![0xc2, 36],
                vec![0x92, 63, 73],
                vec![0x82, 63, 0],
                vec![0xc3, 36],
                vec![0x93, 64, 81],
                vec![0x83, 64, 0]
            ]
        );
    }

    #[test]
    fn recorded_primary_off_keeps_extra_notes() {
        let mut s = song();
        s.midi_clock = false;
        s.patterns[0].rows[0][0].extra_notes[0] = Some(67);
        s.patterns[0].rows[1][0].note = Some(engine::OFF);
        s.patterns[0].rows[1][0].primary_only = true;
        s.patterns[0].rows[2][0].note = Some(engine::OFF);
        let (mut sink, mut rx) = Sink::channel();
        sink.tick(0, &s, row(0));
        drain(&mut rx);
        sink.tick(1, &s, row(1));
        assert_eq!(drain(&mut rx), [vec![0x82, 60, 0]]);
        sink.tick(2, &s, row(2));
        assert_eq!(drain(&mut rx), [vec![0x82, 67, 0]]);
    }

    #[test]
    fn audition_uses_its_own_note_lifetime() {
        let (mut sink, mut rx) = Sink::channel();
        let s = song();
        sink.audition(&s.instruments[0], 67);
        sink.end_audition(320);
        sink.end_audition(321);
        assert_eq!(
            drain(&mut rx),
            [vec![0xc2, 36], vec![0x92, 67, 100], vec![0x82, 67, 0]]
        );
    }
}
