#[cfg(target_os = "macos")]
mod imp {
    use coremidi::{Client, Destination, Destinations, OutputPort, PacketBuffer};
    use mach2::mach_time::{mach_absolute_time, mach_timebase_info, mach_timebase_info_data_t};
    use std::time::Duration;

    pub fn devices() -> Vec<String> {
        Destinations
            .into_iter()
            .filter_map(|d| d.display_name())
            .collect()
    }

    /// CoreMIDI packet timestamps are measured in Mach absolute ticks, not nanoseconds.
    pub struct Clock(mach_timebase_info_data_t);
    pub type Deadline = u64;

    impl Clock {
        pub fn new() -> Self {
            let mut info = mach_timebase_info_data_t::default();
            // SAFETY: info is valid, writable storage for the duration of this call.
            assert_eq!(unsafe { mach_timebase_info(&mut info) }, 0);
            Self(info)
        }
        pub fn now(&self) -> Deadline {
            // SAFETY: a side-effect-free read of the host time counter.
            unsafe { mach_absolute_time() }
        }
        pub fn add(&self, time: Deadline, delay: Duration) -> Deadline {
            time + (delay.as_nanos() * self.0.denom as u128 / self.0.numer as u128) as u64
        }
        pub fn instant(&self, time: Deadline) -> std::time::Instant {
            let now = std::time::Instant::now();
            if time == 0 {
                return now;
            }
            let host = self.now();
            let delta = Duration::from_nanos(
                (time.abs_diff(host) as u128 * self.0.numer as u128 / self.0.denom as u128) as u64,
            );
            if time <= host {
                now.checked_sub(delta)
            } else {
                now.checked_add(delta)
            }
            .unwrap_or(now)
        }
    }

    pub struct Port {
        endpoint: Destination,
        output: OutputPort,
        _client: Client,
    }

    impl Port {
        pub fn connect(name: &str) -> Option<Self> {
            let endpoint = Destinations
                .into_iter()
                .find(|d| d.display_name().as_deref() == Some(name))?;
            let client = Client::new("Chasm").ok()?;
            let output = client.output_port("Chasm Out").ok()?;
            Some(Self {
                endpoint,
                output,
                _client: client,
            })
        }
        pub fn send(&mut self, time: Deadline, bytes: &[u8]) -> bool {
            let packet = PacketBuffer::new(time, bytes);
            self.output.send(&self.endpoint, &packet).is_ok()
        }
        pub fn flush(&self) {
            let _ = self.endpoint.flush();
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use midir::{MidiOutput, MidiOutputConnection};
    use std::time::{Duration, Instant};

    pub fn devices() -> Vec<String> {
        let Ok(midi) = MidiOutput::new("Chasm") else {
            return Vec::new();
        };
        midi.ports()
            .iter()
            .filter_map(|port| midi.port_name(port).ok())
            .collect()
    }

    pub struct Clock;
    pub type Deadline = Instant;
    impl Clock {
        pub fn new() -> Self {
            Self
        }
        pub fn now(&self) -> Deadline {
            Instant::now()
        }
        pub fn add(&self, time: Deadline, delay: Duration) -> Deadline {
            time + delay
        }
    }

    pub struct Port(MidiOutputConnection);
    impl Port {
        pub fn connect(name: &str) -> Option<Self> {
            let midi = MidiOutput::new("Chasm").ok()?;
            let port = midi
                .ports()
                .into_iter()
                .find(|port| midi.port_name(port).ok().as_deref() == Some(name))?;
            Some(Self(midi.connect(&port, "Chasm Out").ok()?))
        }
        pub fn send(&mut self, time: Deadline, bytes: &[u8]) -> bool {
            // midir has no timestamped send API. Wait here, never in the audio callback.
            std::thread::sleep(time.saturating_duration_since(Instant::now()));
            self.0.send(bytes).is_ok()
        }
        pub fn flush(&self) {}
    }
}

pub use imp::*;
