//! Two bounded SPSC queues. The controller callback feeds the audio clock
//! directly. Only the UI mutates patterns, after the mixer consumed their row.
use super::*;
use engine::{LiveConfig, MAX_TRACKS, PadRoute};
use midi::{InputEvent, InputMessage};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowStamp {
    pub pattern: usize,
    pub row: usize,
    pub serial: u64,
}

#[derive(Debug, Clone, Copy)]
pub enum LiveEvent {
    Raw(InputEvent),
    Hit {
        pad: usize,
        route: PadRoute,
        velocity: u8,
        time: Instant,
        position: Option<RowStamp>,
    },
    Boundary(RowStamp, [u8; MAX_TRACKS]),
    Reset,
}

pub struct InputSender {
    tx: Producer<InputEvent>,
    panic: Arc<AtomicBool>,
}

impl InputSender {
    pub fn send(&mut self, event: InputEvent) {
        if self.tx.push(event).is_err() {
            // A dropped note-off must never leave a sustained note.
            self.panic.store(true, Ordering::Release);
        }
    }
}

pub(super) struct Controller {
    input: Option<InputSender>,
    rx: Consumer<LiveEvent>,
    panic: Arc<AtomicBool>,
}

impl Player {
    pub fn live_config(&mut self, config: LiveConfig) {
        self.send(Command::Live(Box::new(config)));
    }

    pub fn take_input(&mut self) -> Option<InputSender> {
        self.controller.input.take()
    }

    pub fn panic_live(&mut self) {
        self.controller.panic.store(true, Ordering::Release);
    }

    pub fn live_event(&mut self) -> Option<LiveEvent> {
        self.controller.rx.pop().ok()
    }
}

#[derive(Clone, Copy)]
struct Boundary {
    time: Instant,
    stamp: RowStamp,
    rows: [u8; MAX_TRACKS],
}

#[derive(Clone, Copy)]
struct Hit {
    pad: usize,
    route: PadRoute,
    velocity: u8,
    time: Instant,
}

impl Hit {
    fn event(self, left: Option<Boundary>, right: Option<Boundary>) -> LiveEvent {
        let closest = match (left, right) {
            (Some(l), Some(r))
                if self.time.saturating_duration_since(l.time)
                    < r.time.saturating_duration_since(self.time) =>
            {
                Some(l)
            }
            _ => right.or(left),
        };
        LiveEvent::Hit {
            pad: self.pad,
            route: self.route,
            velocity: self.velocity,
            time: self.time,
            position: closest.map(|b| RowStamp {
                row: b.rows[self.route.track] as usize,
                ..b.stamp
            }),
        }
    }
}

pub(super) struct Live {
    pub block: Instant,
    config: LiveConfig,
    input: Consumer<InputEvent>,
    tx: Producer<LiveEvent>,
    panic: Arc<AtomicBool>,
    held: [Option<PadRoute>; 16],
    recording: [bool; 16],
    previous: Option<Boundary>,
    current: Option<Boundary>,
    serial: u64,
    pending: Vec<Hit>,
}

impl Live {
    pub fn new() -> (Self, Controller) {
        let (tx, input) = RingBuffer::new(512);
        let (events, rx) = RingBuffer::new(2048);
        let panic = Arc::new(AtomicBool::new(false));
        (
            Self {
                block: Instant::now(),
                config: LiveConfig::default(),
                input,
                tx: events,
                panic: panic.clone(),
                held: [None; 16],
                recording: [false; 16],
                previous: None,
                current: None,
                serial: 0,
                pending: Vec::with_capacity(512),
            },
            Controller {
                input: Some(InputSender {
                    tx,
                    panic: panic.clone(),
                }),
                rx,
                panic,
            },
        )
    }

    fn emit(&mut self, event: LiveEvent) {
        // Reserve the last slot for resetting any incomplete UI gate.
        if self.tx.slots() > 1 {
            let _ = self.tx.push(event);
        } else {
            let _ = self.tx.push(LiveEvent::Reset);
        }
    }

    fn flush(&mut self, next: Option<Boundary>) {
        for i in 0..self.pending.len() {
            self.emit(self.pending[i].event(self.current, next));
        }
        self.pending.clear();
    }

    pub fn row(&mut self, tick: engine::Tick, frame: usize, rate: u32) {
        self.serial += 1;
        let next = Boundary {
            time: self.block + Duration::from_secs_f64(frame as f64 / rate as f64),
            stamp: RowStamp {
                pattern: tick.pattern,
                row: tick.row,
                serial: self.serial,
            },
            rows: tick.track_rows,
        };
        if self.config.armed {
            self.flush(Some(next));
            self.emit(LiveEvent::Boundary(next.stamp, next.rows));
        }
        self.previous = self.current.replace(next);
    }

    fn record(&mut self, hit: Hit, playing: bool) {
        if !self.config.armed {
            return;
        }
        if !playing {
            self.emit(hit.event(None, None));
        } else if self.current.is_some_and(|b| hit.time <= b.time) {
            self.emit(hit.event(self.previous, self.current));
        } else if self.pending.len() < self.pending.capacity() {
            // The next pattern, local row and tempo can change until the tick.
            self.pending.push(hit);
        } else {
            self.pending.clear();
            self.emit(LiveEvent::Reset);
        }
    }
}

impl Runtime {
    pub(super) fn configure_live(&mut self, config: LiveConfig) {
        if self.live.config.armed && !config.armed {
            self.live.recording.fill(false);
            self.live.flush(None);
            self.live.emit(LiveEvent::Reset);
        }
        if self.live.config.forward && !config.forward {
            for pad in 0..16 {
                self.midi.live_off(pad, 0);
            }
        }
        self.live.config = config;
    }

    pub(super) fn reset_live(&mut self, transport_change: bool) {
        self.live.flush(None);
        if transport_change {
            self.live.current = None;
            self.live.previous = None;
        }
        for pad in 0..16 {
            self.live.held[pad] = None;
            self.midi.live_off(pad, 0);
            self.mixer.live_off(pad);
        }
        self.live.emit(LiveEvent::Reset);
    }

    fn release_pad(&mut self, pad: usize, time: Instant) {
        if let Some(route) = self.live.held[pad].take() {
            self.midi.live_off(pad, 0);
            if route.gated {
                self.mixer.live_off(pad);
                if !self.live.recording[pad] {
                    return;
                }
                self.live.record(
                    Hit {
                        pad,
                        route,
                        velocity: 0,
                        time,
                    },
                    self.transport.is_some(),
                );
            }
        }
    }

    pub(super) fn process_input(&mut self) {
        let panic = self.live.panic.swap(false, Ordering::AcqRel);
        if panic {
            self.reset_live(false);
        }
        for _ in 0..self.live.input.slots() {
            let Ok(event) = self.live.input.pop() else {
                break;
            };
            if panic {
                continue;
            }
            self.live.emit(LiveEvent::Raw(event));
            let (key, velocity) = match event.message {
                InputMessage::On(key, velocity) => (key, velocity),
                InputMessage::Off(key) => (key, 0),
                InputMessage::Cc(..) => continue,
                InputMessage::Panic => {
                    self.reset_live(false);
                    continue;
                }
            };
            // Release the original pad even if a bank or track changed.
            let matches = |r: &PadRoute| r.key == key && r.channel == event.channel;
            if let Some(pad) = self
                .live
                .held
                .iter()
                .position(|r| r.as_ref().is_some_and(matches))
            {
                self.release_pad(pad, event.time);
            }
            if velocity == 0 {
                continue;
            }
            let direct = self.live.config.drum_track.and_then(|track| {
                if track >= self.song.tracks.len() {
                    return None;
                }
                let kind = self.song.instruments.get(track)?.kind;
                let drum = kind.mapped_drum(key)?;
                Some((
                    drum.slot(),
                    PadRoute {
                        channel: event.channel,
                        key,
                        track,
                        instrument: track,
                        note: key,
                        gated: false,
                    },
                ))
            });
            let Some((pad, route)) = direct.or_else(|| {
                self.live
                    .config
                    .pads
                    .iter()
                    .copied()
                    .enumerate()
                    .find(|(_, r)| matches(r) && r.track < self.song.tracks.len())
            }) else {
                continue;
            };
            self.release_pad(pad, event.time);
            let Some(inst) = self.song.instruments.get(route.instrument) else {
                continue;
            };
            if inst.kind == engine::Kind::Midi {
                if !self.live.config.forward {
                    continue;
                }
                self.midi.live_on(pad, inst, route.note, velocity, 0);
            } else {
                self.mixer.live_on(pad, route, velocity, &self.song);
                if self.transport.is_none() {
                    self.tail_frames = self.rate * 30;
                    self.quiet_frames = 0;
                }
            }
            self.live.held[pad] = Some(route);
            self.live.recording[pad] = self.live.config.armed;
            self.live.record(
                Hit {
                    pad,
                    route,
                    velocity,
                    time: event.time,
                },
                self.transport.is_some(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::{Instrument, Kind};

    fn event(message: InputMessage) -> InputEvent {
        InputEvent {
            channel: 0,
            time: Instant::now(),
            message,
        }
    }

    fn patch(key: u8, track: usize) -> PadRoute {
        PadRoute {
            key,
            track,
            instrument: track,
            ..Default::default()
        }
    }

    #[test]
    fn full_kit_records_keys_outside_the_pad_bank() {
        let mut song = Song::blank();
        song.instruments[0] = Instrument::preset(Kind::Kit808);
        let (mut rt, mut player) = Runtime::new(song, 48000);
        let mut input = player.take_input().unwrap();
        player.live_config(LiveConfig {
            drum_track: Some(0),
            armed: true,
            ..Default::default()
        });
        input.send(event(InputMessage::On(75, 93)));
        let mut out = [0f32; 1024];
        rt.fill(&mut out, 1, Duration::ZERO);
        assert!(out.iter().any(|v| v.abs() > 0.001));
        assert!(matches!(player.live_event(), Some(LiveEvent::Raw(_))));
        assert!(matches!(
            player.live_event(),
            Some(LiveEvent::Hit {
                route: PadRoute {
                    note: 75,
                    gated: false,
                    ..
                },
                velocity: 93,
                ..
            })
        ));
    }

    #[test]
    fn stopped_monitoring_step_velocity_and_original_release() {
        let (mut rt, mut p) = Runtime::new(Song::blank(), 48000);
        let mut input = p.take_input().unwrap();
        assert!(p.take_input().is_none());
        let mut config = LiveConfig::default();
        config.pads[0] = patch(36, 4);
        p.live_config(config);
        input.send(event(InputMessage::On(36, 85)));
        let mut out = [0f32; 1024];
        rt.fill(&mut out, 1, Duration::ZERO);
        assert!(out.iter().any(|v| v.abs() > 0.001));
        assert!(matches!(p.live_event(), Some(LiveEvent::Raw(_))));
        assert!(p.live_event().is_none());
        config.armed = true;
        p.live_config(config);
        input.send(event(InputMessage::On(36, 93)));
        rt.fill(&mut out, 1, Duration::ZERO);
        assert!(matches!(p.live_event(), Some(LiveEvent::Raw(_))));
        assert!(matches!(
            p.live_event(),
            Some(LiveEvent::Hit {
                position: None,
                velocity: 93,
                ..
            })
        ));
        config.pads[0] = patch(40, 5);
        p.live_config(config);
        input.send(event(InputMessage::On(36, 0)));
        rt.fill(&mut out, 1, Duration::ZERO);
        assert!(matches!(p.live_event(), Some(LiveEvent::Raw(_))));
        assert!(matches!(
            p.live_event(),
            Some(LiveEvent::Hit {
                position: None,
                route: PadRoute { track: 4, .. },
                velocity: 0,
                ..
            })
        ));
        assert!(rt.live.held[0].is_none());
    }

    #[test]
    fn pending_recording_uses_actual_next_pattern_and_local_row() {
        let (mut rt, mut p) = Runtime::new(Song::blank(), 48000);
        let mut config = LiveConfig {
            armed: true,
            ..Default::default()
        };
        config.pads[0] = patch(36, 4);
        p.live_config(config);
        p.play(Some(0));
        rt.fill(&mut [0f32; 1], 1, Duration::ZERO);
        assert!(matches!(p.live_event(), Some(LiveEvent::Reset)));
        assert!(matches!(p.live_event(), Some(LiveEvent::Boundary(_, _))));
        let t = rt.live.block;
        let mut input = p.take_input().unwrap();
        for (ms, message) in [(49, InputMessage::On(36, 61)), (51, InputMessage::Off(36))] {
            input.send(InputEvent {
                time: t + Duration::from_millis(ms),
                channel: 0,
                message,
            });
        }
        rt.process_input();
        for _ in 0..2 {
            assert!(matches!(p.live_event(), Some(LiveEvent::Raw(_))));
        }
        assert!(p.live_event().is_none());
        let mut next = Transport::new(None).advance(&rt.song, 48000).unwrap();
        next.pattern = 2;
        next.track_rows[4] = 3;
        rt.live.row(next, 4800, 48000);
        for (velocity, pattern, row, serial) in [(61, 0, 0, 1), (0, 2, 3, 2)] {
            let Some(LiveEvent::Hit {
                position: Some(stamp),
                velocity: v,
                ..
            }) = p.live_event()
            else {
                panic!()
            };
            assert_eq!(v, velocity);
            assert_eq!(
                stamp,
                RowStamp {
                    pattern,
                    row,
                    serial
                }
            );
        }
        assert!(matches!(
            p.live_event(),
            Some(LiveEvent::Boundary(
                RowStamp {
                    serial: 2,
                    row: 0,
                    ..
                },
                _
            ))
        ));
    }

    #[test]
    fn independent_video_voices_panic_and_input_overflow() {
        let mut song = Song::blank();
        let mut config = LiveConfig::default();
        for pad in 0..2 {
            song.instruments[pad] = Instrument {
                video: Some(engine::Video {
                    pixels: vec![0; 4 * 512 * 288 * 3].into(),
                    ..Default::default()
                }),
                sample: Some(engine::Sample {
                    rate: 48000,
                    pcm: vec![0.2; 4 * 2400].into(),
                    ..Default::default()
                }),
                ..Instrument::preset(Kind::Video)
            };
            song.add_video_layer(pad);
            config.pads[pad] = patch(36 + pad as u8, pad);
        }
        let (mut rt, mut p) = Runtime::new(song, 48000);
        let mut input = p.take_input().unwrap();
        p.live_config(config);
        p.play(None);
        input.send(event(InputMessage::On(36, 100)));
        input.send(event(InputMessage::On(37, 50)));
        rt.fill(&mut [0f32; 2500], 1, Duration::ZERO);
        assert_eq!(p.track_video(0), Some((0, 1)));
        assert_eq!(p.track_video(1), Some((1, 1)));
        assert!(p.track_meter(0) > p.track_meter(1));
        input.send(event(InputMessage::Off(36)));
        rt.fill(&mut [0f32; 128], 1, Duration::ZERO);
        assert_eq!(p.track_video(0), None);
        assert_eq!(p.track_video(1), Some((1, 1)));
        for _ in 0..600 {
            input.send(event(InputMessage::Cc(1, 2)));
        }
        rt.fill(&mut [0f32; 128], 1, Duration::ZERO);
        assert_eq!(p.track_video(1), None);
        assert!(rt.transport.is_some());
        assert!(rt.live.held.iter().all(Option::is_none));
        input.send(event(InputMessage::On(36, 100)));
        rt.fill(&mut [0f32; 128], 1, Duration::ZERO);
        p.panic_live();
        rt.fill(&mut [0f32; 128], 1, Duration::ZERO);
        assert_eq!(p.track_video(0), None);
    }
}
