use super::*;
use midi::{InputEvent, InputMessage};
use serde::{Deserialize, Serialize};
use std::{
    sync::{Arc, Mutex},
    time::Instant,
};

const LPD8: &str = "Akai LPD8 Wireless Bluetooth";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Mode {
    Auto,
    Kit,
    Pitch,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Bank {
    Levels,
    Sound,
    Visuals,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Learn {
    Pad(usize),
    Knob(usize),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Binding {
    pub channel: u8,
    pub key: u8,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Preferences {
    pub device: String,
    pub pads: [Binding; 16],
    pub knobs: [Binding; 8],
    pub mode: Mode,
    pub bank: Bank,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            device: LPD8.into(),
            pads: std::array::from_fn(|i| Binding {
                channel: 10,
                key: 36 + i as u8,
            }),
            knobs: std::array::from_fn(|i| Binding {
                channel: 0,
                key: 1 + i as u8,
            }),
            mode: Mode::Auto,
            bank: Bank::Levels,
        }
    }
}
fn bind(keys: &mut [Binding], index: usize, binding: Binding) {
    if let Some(other) = keys.iter().position(|&b| b == binding) {
        keys.swap(index, other);
    }
    keys[index] = binding;
}
#[derive(Default)]
pub(super) struct Controller {
    pub island: midi_island::Island,
    pub prefs: Preferences,
    pub devices: Vec<String>,
    pub connected: bool,
    pub armed: bool,
    pub forward: bool,
    pub velocities: [u8; 16],
    pub values: [Option<u8>; 8],
    pub learn: Option<Learn>,
    pub last: String,
    pub refresh: bool,
    pub knobs: controller::KnobState,
    pub recording: recording::Recording,
    connection: Option<(String, midi::Input)>,
    sender: Option<Arc<Mutex<audio::InputSender>>>,
    scan: Option<Instant>,
    saved: Option<Preferences>,
    config: Option<LiveConfig>,
    pub selected: usize,
    discard: bool,
}
fn preferences_path() -> anyhow::Result<PathBuf> {
    Ok(library::session_path()?.with_file_name("midi-input.json"))
}
fn save(p: &Preferences) -> anyhow::Result<()> {
    let path = preferences_path()?;
    let dir = path.parent().unwrap();
    std::fs::create_dir_all(dir)?;
    let tmp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(tmp.as_file(), p)?;
    tmp.persist(path)?;
    Ok(())
}
impl App {
    pub(super) fn start_input(&mut self) {
        let input = &mut self.input;
        if let Ok(path) = preferences_path()
            && let Ok(f) = std::fs::File::open(path)
            && let Ok(p) = serde_json::from_reader::<_, Preferences>(f)
            && p.pads
                .iter()
                .chain(&p.knobs)
                .all(|b| b.channel < 16 && b.key < 128)
        {
            input.prefs = p;
        }
        input.saved = Some(input.prefs.clone());
        input.sender = self.player.take_input().map(|s| Arc::new(Mutex::new(s)));
        self.sync_input();
    }
    pub(super) fn input_track(&self) -> usize {
        match self.view {
            View::Mixer => self.mixer_track,
            View::Visuals => self.visuals.selected.unwrap_or(self.cursor.ch),
            View::Midi => self.input.selected,
            _ => self.cursor.ch,
        }
        .min(self.song.tracks.len() - 1)
    }
    pub(super) fn live_config(&self) -> LiveConfig {
        let input = &self.input;
        if input.learn.is_some() {
            return LiveConfig::default();
        }
        let p = &input.prefs;
        let selected = self.input_track();
        let drum_track = (p.mode != Mode::Kit
            && !self.song.instruments[selected].kind.drum_map().is_empty())
        .then_some(selected);
        let pads = std::array::from_fn(|i| {
            let Binding { channel, key } = p.pads[i];
            let mut route = PadRoute {
                channel,
                key,
                ..Default::default()
            };
            let k = i % 8;
            let pitch = p.mode == Mode::Pitch || (p.mode == Mode::Auto && i >= 8);
            let Some(track) = (if drum_track.is_some() {
                drum_track
            } else if pitch {
                Some(self.input_track())
            } else {
                self.song.kit_track(k)
            }) else {
                return route;
            };
            let Some(inst) = self.song.instruments.get(track) else {
                return route;
            };
            route.note = if drum_track.is_some() {
                key
            } else if pitch {
                self.song
                    .controller
                    .scale
                    .pitch(self.song.controller.root, self.octave, k)
            } else {
                [36, 38, 42, 39, 36, 60, 60, 60][k]
            };
            route.gated = match inst.kind {
                kind if kind.percussion() => false,
                Kind::Sampler if inst.sample.is_none() => return route,
                Kind::Sampler => pitch || inst.looping,
                Kind::Video if inst.camera.is_some() => true,
                Kind::Video if inst.video.is_none() => return route,
                Kind::Video => pitch || inst.video_loop,
                Kind::Midi if !input.forward || inst.device.is_empty() => return route,
                _ => true,
            };
            route.instrument = track;
            route.track = track;
            route
        });
        LiveConfig {
            drum_track,
            pads,
            armed: input.armed,
            forward: input.forward,
        }
    }
    pub(super) fn set_armed(&mut self, armed: bool) {
        self.input.armed = armed;
    }
    pub(super) fn panic_input(&mut self) {
        self.player.panic_live();
        self.input.velocities.fill(0);
        self.input.values.fill(None);
        self.input.knobs = Default::default();
    }
    pub(super) fn reset_input(&mut self) {
        self.input.armed = false;
        self.input.forward = false;
        self.input.learn = None;
        self.input.recording = Default::default();
        self.input.discard = self.input.sender.is_some();
        self.panic_input();
    }
    fn scan_input(&mut self) {
        self.input.refresh = false;
        self.input.scan = Some(Instant::now());
        let devices = midi::inputs();
        let requested = &self.input.prefs.device;
        let name = devices
            .iter()
            .find(|n| *n == requested)
            .or_else(|| {
                devices
                    .iter()
                    .find(|n| requested == LPD8 && n.to_ascii_lowercase().contains("lpd8"))
            })
            .cloned();
        self.input.devices = devices;
        if self.input.connection.as_ref().map(|c| &c.0) == name.as_ref() {
            return;
        }
        self.input.connection = None;
        self.input.connected = false;
        self.panic_input();
        let (Some(name), Some(sender)) = (name, self.input.sender.clone()) else {
            return;
        };
        match midi::Input::connect(&name, move |event| {
            if let Ok(mut tx) = sender.try_lock() {
                tx.send(event)
            }
        }) {
            Ok(conn) => {
                self.input.last = format!("Listening to {name}");
                self.input.connection = Some((name, conn));
                self.input.connected = true;
            }
            Err(e) => self.input.last = format!("MIDI input failed · {e}"),
        }
    }
    pub(super) fn sync_input(&mut self) {
        self.input.selected = self.input_track();
        let config = self.live_config();
        if self.input.config != Some(config) {
            self.player.live_config(config);
            self.input.config = Some(config);
        }
        if self.input.sender.is_none() {
            return;
        }
        if self.input.refresh
            || self
                .input
                .scan
                .is_none_or(|t| t.elapsed() > Duration::from_secs(2))
        {
            self.scan_input();
        }
        if self.input.saved.as_ref() != Some(&self.input.prefs) {
            if let Err(e) = save(&self.input.prefs) {
                self.status = format!("Cannot save MIDI preferences · {e}");
            }
            self.input.saved = Some(self.input.prefs.clone());
        }
    }
    pub(super) fn input_name(&self) -> &str {
        self.input.connection.as_ref().map_or("Disconnected", |c| c.0.as_str())
    }
    fn raw_input(&mut self, event: InputEvent) {
        let device = self.input_name().to_owned();
        self.input.island.input(event, device);
        let (key, value, cc) = match event.message {
            InputMessage::On(k, v) => (k, v, false),
            InputMessage::Off(k) => (k, 0, false),
            InputMessage::Cc(k, v) => (k, v, true),
            InputMessage::Panic => return,
        };
        let binding = Binding {
            channel: event.channel,
            key,
        };
        let input = &mut self.input;
        input.last = format!(
            "Ch {}  {} {key}  ·  {value}",
            event.channel + 1,
            if cc { "CC" } else { "Note" }
        );
        if let Some(learn) = input.learn {
            match learn {
                Learn::Pad(i) if !cc && value > 0 => bind(&mut input.prefs.pads, i, binding),
                Learn::Knob(i) if cc => bind(&mut input.prefs.knobs, i, binding),
                _ => return,
            }
            input.learn = None;
            input.knobs = Default::default();
            input.values.fill(None);
            input.velocities.fill(0);
            return;
        }
        if cc {
            if let Some(k) = input.prefs.knobs.iter().position(|&b| b == binding) {
                input.values[k] = Some(value);
                self.knob(k, value);
            }
        } else if let Some(pad) = input.prefs.pads.iter().position(|&b| b == binding) {
            input.velocities[pad] = value;
        }
    }
    pub(super) fn poll_input(&mut self) {
        while let Some(event) = self.player.sent_event() {
            self.input.island.output(event);
        }
        while let Some(event) = self.player.live_event() {
            if matches!(event, audio::LiveEvent::Reset) {
                self.input.discard = false;
                self.input.velocities.fill(0);
            }
            if self.input.discard {
                continue;
            }
            if let audio::LiveEvent::Raw(e) = event {
                self.raw_input(e)
            } else {
                self.record_event(event)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measured_layout_and_learn_swap() {
        let mut p = Preferences::default();
        for (i, key) in p.pads.iter().enumerate() {
            assert_eq!(
                *key,
                Binding {
                    channel: 10,
                    key: 36 + i as u8
                }
            );
        }
        assert_eq!(p.knobs[7], Binding { channel: 0, key: 8 });
        let other = p.pads[9];
        bind(&mut p.pads, 0, other);
        assert_eq!(p.pads[9].key, 36);
        assert_eq!(p.pads[0], other);
        assert_eq!(
            serde_json::from_slice::<Preferences>(&serde_json::to_vec(&p).unwrap()).unwrap(),
            p
        );
    }

    #[test]
    #[ignore = "Listens to the paired LPD8 Wireless on CoreMIDI"]
    fn connect_lpd8() {
        assert!(midi::inputs().iter().any(|n| n == LPD8));
        let _connection = midi::Input::connect(LPD8, |_| {}).unwrap();
    }

    #[test]
    #[ignore = "Opens the default audio device"]
    fn recording_workflow() {
        use audio::{LiveEvent, RowStamp};
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        app.replace(Song::blank(), None);
        app.cursor.ch = 4;
        let cfg = app.live_config();
        assert!(!cfg.armed && !cfg.forward);
        assert_eq!(cfg.pads[3].track, 5);
        assert_eq!(cfg.pads[8].track, 4);
        assert_eq!(cfg.pads[8].note, 48);
        app.set_armed(true);
        let now = Instant::now();
        let hit = |pad: usize, velocity, position| LiveEvent::Hit {
            pad,
            route: cfg.pads[pad],
            velocity,
            time: now,
            position,
        };
        app.step = 3;
        app.record_event(hit(0, 90, None));
        app.record_event(hit(3, 105, None));
        assert_eq!(app.cursor.row, 3);
        assert_eq!(app.song.patterns[0].rows[0][5].volume, 105);
        assert_eq!(app.song.patterns[0].rows[0][0].note, Some(36));
        assert_eq!(app.undo.len(), 1);
        app.record_event(LiveEvent::Reset);
        let at = |row| RowStamp {
            pattern: 0,
            row,
            serial: row as u64 + 1,
        };
        let boundary = |row| LiveEvent::Boundary(at(row), [row as u8; MAX_TRACKS]);
        let cell = &mut app.song.patterns[0].rows[3][4];
        cell.fx = 2;
        cell.value = 48;
        cell.extra_notes[2] = Some(69);
        app.record_event(hit(8, 80, Some(at(3))));
        app.record_event(hit(10, 110, Some(at(3))));
        app.record_event(boundary(3));
        app.record_event(hit(8, 0, Some(at(3))));
        app.record_event(boundary(4));
        app.record_event(hit(10, 0, Some(at(5))));
        app.record_event(boundary(5));
        let p = &app.song.patterns[0];
        let c = p.rows[3][4];
        assert_eq!(
            (c.note, c.extra_notes, c.volume, c.fx, c.value),
            (Some(48), [Some(51), None, None], 110, 2, 48)
        );
        assert_eq!(p.note_columns[4], 2);
        assert_eq!(p.rows[4][4].note, Some(OFF));
        assert!(p.rows[4][4].primary_only);
        assert_eq!(p.rows[5][4].extra_notes[0], Some(OFF));
        assert_eq!(app.undo.len(), 2);
        app.undo();
        assert_eq!(app.song.patterns[0].rows[3][4].extra_notes[2], Some(69));
        assert!(!app.input.armed);
    }
}
