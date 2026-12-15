//! Input connections own their callbacks. Keep the handle alive while listening.
use std::time::Instant;

pub use backend::{Input, inputs};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputMessage {
    On(u8, u8),
    Off(u8),
    Cc(u8, u8),
    Panic,
}

#[derive(Clone, Copy, Debug)]
pub struct InputEvent {
    pub time: Instant,
    /// Zero-based MIDI channel.
    pub channel: u8,
    pub message: InputMessage,
}

fn decode(time: Instant, status: u8, a: u8, b: u8) -> Option<InputEvent> {
    if a >= 128 || b >= 128 {
        return None;
    }
    let message = match status >> 4 {
        8 => InputMessage::Off(a),
        9 if b == 0 => InputMessage::Off(a),
        9 => InputMessage::On(a, b),
        11 if matches!(a, 120 | 123) => InputMessage::Panic,
        11 => InputMessage::Cc(a, b),
        _ => return None,
    };
    Some(InputEvent {
        time,
        channel: status & 15,
        message,
    })
}

#[cfg(target_os = "macos")]
mod backend {
    use super::*;
    use crate::platform::Clock;
    use anyhow::{Result, anyhow};
    use coremidi::{Client, InputPortWithContext, Protocol, Sources};

    pub fn inputs() -> Vec<String> {
        Sources
            .into_iter()
            .filter(|s| {
                !s.get_property(&coremidi::Properties::offline())
                    .unwrap_or(false)
            })
            .filter_map(|s| s.display_name())
            .collect()
    }

    pub struct Input {
        _port: InputPortWithContext<()>,
        _client: Client,
    }

    impl Input {
        pub fn connect(
            name: &str,
            mut callback: impl FnMut(InputEvent) + Send + 'static,
        ) -> Result<Self> {
            let client =
                Client::new("Chasm Input").map_err(|s| anyhow!("CoreMIDI client failed ({s})"))?;
            let source = Sources
                .into_iter()
                .filter(|s| {
                    !s.get_property(&coremidi::Properties::offline())
                        .unwrap_or(false)
                })
                .find(|s| s.display_name().as_deref() == Some(name))
                .ok_or_else(|| anyhow!("MIDI input unavailable: {name}"))?;
            let clock = Clock::new();
            let mut port = client
                .input_port_with_protocol("Chasm In", Protocol::Midi10, move |list, _: &mut ()| {
                    for packet in list.iter() {
                        let time = clock.instant(packet.timestamp());
                        let mut words = packet.data().iter();
                        while let Some(word) = words.next() {
                            let [header, status, a, b] = word.to_be_bytes();
                            // UMPs may share a packet. Skip whole non-channel messages
                            // so SysEx payload words cannot turn into accidental notes.
                            let kind = header >> 4;
                            if kind == 2 {
                                if let Some(event) = decode(time, status, a, b) {
                                    callback(event);
                                }
                            } else {
                                let extra = match kind {
                                    3 | 4 | 8..=10 => 1,
                                    11 | 12 => 2,
                                    5 | 13..=15 => 3,
                                    _ => 0,
                                };
                                for _ in 0..extra {
                                    words.next();
                                }
                            }
                        }
                    }
                })
                .map_err(|s| anyhow!("CoreMIDI input port failed ({s})"))?;
            port.connect_source(&source, ())
                .map_err(|s| anyhow!("Cannot connect to {name} ({s})"))?;
            Ok(Self {
                _port: port,
                _client: client,
            })
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod backend {
    use super::*;
    use anyhow::{Result, anyhow};
    use midir::{MidiInput, MidiInputConnection};
    use std::time::Duration;

    pub fn inputs() -> Vec<String> {
        let Ok(input) = MidiInput::new("Chasm Input") else {
            return Vec::new();
        };
        input
            .ports()
            .iter()
            .filter_map(|p| input.port_name(p).ok())
            .collect()
    }

    pub struct Input {
        _connection: MidiInputConnection<()>,
    }

    impl Input {
        pub fn connect(
            name: &str,
            mut callback: impl FnMut(InputEvent) + Send + 'static,
        ) -> Result<Self> {
            let input = MidiInput::new("Chasm Input")?;
            let port = input
                .ports()
                .into_iter()
                .find(|p| input.port_name(p).ok().as_deref() == Some(name))
                .ok_or_else(|| anyhow!("MIDI input unavailable: {name}"))?;
            let mut anchor = None;
            let connection = input
                .connect(
                    &port,
                    "Chasm In",
                    move |stamp, bytes, _| {
                        if let &[status, a, b] = bytes {
                            let (first, start) =
                                *anchor.get_or_insert_with(|| (stamp, Instant::now()));
                            let time = start + Duration::from_micros(stamp.saturating_sub(first));
                            if let Some(event) = decode(time, status, a, b) {
                                callback(event);
                            }
                        }
                    },
                    (),
                )
                .map_err(|e| anyhow!("Cannot connect to {name}: {e}"))?;
            Ok(Self {
                _connection: connection,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn channel_messages() {
        let now = Instant::now();
        let event = decode(now, 0x9a, 36, 110).unwrap();
        assert_eq!(event.channel, 10);
        assert_eq!(event.message, InputMessage::On(36, 110));
        for status in [0x9a, 0x8a] {
            assert_eq!(
                decode(now, status, 36, 0).unwrap().message,
                InputMessage::Off(36)
            );
        }
        assert_eq!(
            decode(now, 0xb0, 1, 73).unwrap().message,
            InputMessage::Cc(1, 73)
        );
        assert_eq!(
            decode(now, 0xb0, 123, 0).unwrap().message,
            InputMessage::Panic
        );
        assert!(decode(now, 0xf8, 0, 0).is_none());
        assert!(decode(now, 0x9a, 128, 100).is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "Creates a temporary virtual CoreMIDI source"]
    fn virtual_input() {
        use coremidi::{Client, PacketBuffer};
        use std::{sync::mpsc::sync_channel, thread, time::Duration};
        let client = Client::new("Chasm input timing").unwrap();
        let source = client
            .virtual_source(&format!("Chasm timing {}", std::process::id()))
            .unwrap();
        let name = source.display_name().unwrap();
        let (tx, rx) = sync_channel(128);
        let _input = Input::connect(&name, move |event| {
            let _ = tx.try_send((Instant::now(), event));
        })
        .unwrap();
        thread::sleep(Duration::from_millis(100));
        let clock = crate::platform::Clock::new();
        for n in 0..100 {
            source
                .received(&PacketBuffer::new(clock.now(), &[0x9a, 36, n + 1]))
                .unwrap();
            thread::sleep(Duration::from_millis(10));
        }
        let latency: Vec<_> = (0..100)
            .map(|n| {
                let (received, event) = rx.recv_timeout(Duration::from_secs(1)).unwrap();
                assert_eq!(event.channel, 10);
                assert_eq!(event.message, InputMessage::On(36, n + 1));
                received.duration_since(event.time).as_micros()
            })
            .collect();
        let jitter: Vec<_> = latency.windows(2).map(|p| p[0].abs_diff(p[1])).collect();
        for (metric, mut values) in [("latency", latency), ("absolute interval error", jitter)] {
            values.sort_unstable();
            eprintln!(
                "Virtual input {metric} in us: median {} p95 {} max {}",
                values[values.len() / 2],
                values[values.len() * 95 / 100],
                values.last().unwrap()
            );
        }
    }
}
