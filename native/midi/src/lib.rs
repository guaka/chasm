//! A single-producer MIDI queue. The audio callback computes deadlines but never
//! calls a device API, sleeps, allocates a message, or waits for the sender.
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

#[derive(Default)]
struct Output {
    port: Option<Port>,
    retry: Option<Instant>,
    playing: bool,
    channels: u16,
    notes: [u128; 16],
}

impl Output {
    fn send(&mut self, msg: Message) {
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

    fn silence(&mut self, clock: &Clock) {
        let Some(port) = self.port.as_mut() else {
            return;
        };
        if !self.playing && self.channels == 0 {
            return;
        }
        port.flush();
        let now = clock.now();
        if self.playing {
            port.send(now, &[0xfc]);
        }
        for ch in 0..16 {
            if self.channels & (1 << ch) == 0 {
                continue;
            }
            for key in 0..128 {
                if self.notes[ch] & (1 << key) != 0 {
                    port.send(now, &[0x80 + ch as u8, key, 0]);
                }
            }
            // Flushing the output can also cancel a pending note-off.
            port.send(now, &[0xb0 + ch as u8, 123, 0]);
        }
        self.channels = 0;
        self.notes = [0; 16];
        self.playing = false;
    }
}

fn sender(mut queue: Consumer<Message>, generation: Arc<AtomicU64>) {
    let clock = Clock::new();
    let mut outputs = HashMap::<Device, Output>::new();
    let mut current = 0;
    loop {
        let event = queue.pop().ok();
        let next = generation.load(Ordering::Acquire);
        if next != current {
            for out in outputs.values_mut() {
                out.silence(&clock);
            }
            if next == u64::MAX {
                return;
            }
            current = next;
        }
        if let Some(msg) = event {
            if msg.generation == current {
                outputs.entry(msg.device).or_default().send(msg);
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
}

pub struct Sink {
    worker: Option<thread::JoinHandle<()>>,
    queue: Producer<Message>,
    generation: Arc<AtomicU64>,
    clock: Clock,
    block: Deadline,
    sample_rate: u32,
    routes: [Option<Route>; MAX_TRACKS],
    audition: Option<(Device, u8, u8)>,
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
        let (mut sink, queue) = Self::channel();
        let generation = sink.generation.clone();
        sink.worker = Some(thread::spawn(move || sender(queue, generation)));
        sink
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
                routes: [None; MAX_TRACKS],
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
        self.routes.fill(None);
        self.clocks.fill(None);
        self.playing = false;
    }

    pub fn audition(&mut self, instrument: &Instrument, key: u8) {
        self.end_audition(0);
        if key >= 128 || instrument.kind != Kind::Midi {
            return;
        }
        let Some(d) = Device::new(&instrument.device) else {
            return;
        };
        let ch = instrument.channel.min(15);
        if instrument.program < 128 {
            self.send(d, self.block, [0xc0 | ch, instrument.program, 0]);
        }
        self.send(d, self.block, [0x90 | ch, key, 100]);
        self.audition = Some((d, ch, key));
    }

    pub fn end_audition(&mut self, frame: usize) {
        if let Some((device, ch, key)) = self.audition.take() {
            let time = self.clock.add(
                self.block,
                Duration::from_secs_f64(frame as f64 / self.sample_rate as f64),
            );
            self.send(device, time, [0x80 | ch, key, 0]);
        }
    }

    fn release(&mut self, track: usize, time: Deadline) {
        if let Some(route) = self.routes[track].take() {
            self.send(route.device, time, [0x80 | route.channel, route.key, 0]);
        }
    }

    /// Prepare ports and immediately release notes invalidated by a live edit.
    pub fn update(&mut self, song: &Song) {
        self.refresh(song, self.block.max(self.clock.now()));
    }

    fn refresh(&mut self, song: &Song, time: Deadline) {
        let now = self.clock.now();
        for ch in 0..MAX_TRACKS {
            if let Some(route) = self.routes[ch]
                && (ch >= song.tracks.len()
                    || !song.audible(ch)
                    || !song.instruments.get(route.instrument).is_some_and(|i| {
                        i.kind == Kind::Midi
                            && i.device == route.device.name()
                            && i.channel == route.channel
                    }))
            {
                self.release(ch, time);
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
        let time = self.clock.add(
            self.block,
            Duration::from_secs_f64(frame as f64 / self.sample_rate as f64),
        );
        if !self.playing {
            self.playing = true;
            self.refresh(song, time);
        }
        for d in self.clocks.into_iter().flatten() {
            self.send(d, time, [0xf8, 0, 0]);
        }
        if tick.tick != 0 {
            return;
        }
        let row = &song.patterns[tick.pattern].rows[tick.row];
        for (ch, cell) in row.iter().enumerate().take(MAX_TRACKS) {
            if !song.audible(ch) {
                self.release(ch, time);
                continue;
            }
            let old = self.routes[ch];
            if cell.note.is_some() {
                self.release(ch, time);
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
            if let Some(key) = cell.note.filter(|&k| k < 128) {
                if i.program < 128
                    && !old.is_some_and(|r| {
                        r.channel == channel && r.device == device && r.program == i.program
                    })
                {
                    self.send(device, time, [0xc0 | channel, i.program, 0]);
                }
                let volume = (cell.volume as f32 * song.tracks[ch].volume)
                    .round()
                    .clamp(0., 127.) as u8;
                if volume > 0 {
                    self.send(device, time, [0x90 | channel, key, volume]);
                    self.routes[ch] = Some(Route {
                        device,
                        channel,
                        program: i.program,
                        instrument: cell.instrument,
                        key,
                    });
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
