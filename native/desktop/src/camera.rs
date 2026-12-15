use super::*;

#[cfg(target_os = "macos")]
mod native {
    use std::{
        ffi::{CStr, CString, c_char, c_void},
        ptr::NonNull,
    };

    #[derive(Clone, PartialEq)]
    pub(super) struct Device {
        pub id: CString,
        pub name: String,
        pub continuity: bool,
    }

    pub(super) fn devices() -> Vec<Device> {
        unsafe extern "C" fn visit(
            context: *mut c_void,
            id: *const c_char,
            name: *const c_char,
            continuity: bool,
        ) {
            if id.is_null() || name.is_null() {
                return;
            }
            // The synchronous AVFoundation enumeration owns both strings until return.
            unsafe {
                let list = &mut *context.cast::<Vec<Device>>();
                let name = CStr::from_ptr(name).to_string_lossy();
                list.push(Device {
                    id: CStr::from_ptr(id).to_owned(),
                    name: if continuity {
                        format!("iPhone · {name} · Continuity Camera")
                    } else {
                        name.into_owned()
                    },
                    continuity,
                });
            }
        }
        let mut devices = Vec::new();
        unsafe { chasm_camera_list((&raw mut devices).cast(), visit) };
        devices
    }

    unsafe extern "C" {
        fn chasm_camera_list(
            context: *mut c_void,
            visit: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, bool),
        );
        fn chasm_camera_start(id: *const c_char) -> *mut c_void;
        fn chasm_camera_poll(handle: *mut c_void, dst: *mut u8, capacity: usize) -> i32;
        fn chasm_camera_stop(handle: *mut c_void);
    }

    pub(super) struct Capture(NonNull<c_void>);
    impl Capture {
        pub(super) fn start(device: Option<&Device>) -> Option<Self> {
            let id = device.map_or(std::ptr::null(), |d| d.id.as_ptr());
            // The retained Objective-C object is owned exclusively by Capture.
            NonNull::new(unsafe { chasm_camera_start(id) }).map(Self)
        }
        pub(super) fn poll(&self, dst: &mut [u8]) -> i32 {
            // The synchronous copy checks capacity and never keeps this pointer.
            unsafe { chasm_camera_poll(self.0.as_ptr(), dst.as_mut_ptr(), dst.len()) }
        }
    }
    impl Drop for Capture {
        fn drop(&mut self) {
            unsafe { chasm_camera_stop(self.0.as_ptr()) }
        }
    }
}

#[cfg(target_os = "macos")]
#[derive(Default)]
struct Picker {
    selected: Option<native::Device>,
    devices: Option<Vec<native::Device>>,
    scan: Option<mpsc::Receiver<Vec<native::Device>>>,
    last_scan: Option<std::time::Instant>,
}

#[cfg(target_os = "macos")]
impl Picker {
    fn available(&self) -> bool {
        self.selected.as_ref().is_none_or(|selected| {
            self.devices
                .as_ref()
                .is_some_and(|devices| devices.iter().any(|d| d.id == selected.id))
        })
    }

    fn scan_due(&self, running: bool, refresh: bool) -> bool {
        !running
            && self.scan.is_none()
            && (refresh
                || self
                    .last_scan
                    .is_none_or(|t| t.elapsed() >= Duration::from_secs(3)))
    }

    fn show(&mut self, ui: &mut Ui, running: bool) {
        if let Some(rx) = &self.scan {
            match rx.try_recv() {
                Ok(list) => {
                    if let Some(selected) = &mut self.selected
                        && let Some(current) = list.iter().find(|d| d.id == selected.id)
                    {
                        selected.clone_from(current);
                    }
                    self.devices = Some(list);
                    self.scan = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.devices = Some(Vec::new());
                    self.scan = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        ui.horizontal_wrapped(|ui| {
            label(ui, "CAMERA");
            let menu = ui.add_enabled_ui(!running, |ui| {
                ComboBox::from_id_salt("camera device")
                    .width(265.)
                    .truncate()
                    .selected_text(
                        self.selected
                            .as_ref()
                            .map_or("Automatic", |d| d.name.as_str()),
                    )
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.selected, None, "Automatic")
                            .on_hover_text("Use the camera macOS prefers when you start capture.");
                        for device in self.devices.iter().flatten() {
                            ui.push_id(&device.id, |ui| {
                                ui.selectable_value(
                                    &mut self.selected,
                                    Some(device.clone()),
                                    &device.name,
                                );
                            });
                        }
                    });
            });
            menu.response
                .on_disabled_hover_text("Stop capture to switch cameras.");
            let refresh = ui
                .add_enabled(!running && self.scan.is_none(), Button::new("Refresh"))
                .clicked();
            if self.scan_due(running, refresh) {
                self.last_scan = Some(std::time::Instant::now());
                let (tx, rx) = mpsc::channel();
                self.scan = Some(rx);
                let ctx = ui.ctx().clone();
                std::thread::spawn(move || {
                    let _ = tx.send(native::devices());
                    ctx.request_repaint();
                });
            }
            if self.scan.is_some() && self.devices.is_none() {
                ui.spinner();
            } else if !running && !self.available() {
                ui.colored_label(PEACH, "Disconnected · Refresh or choose another camera");
            }
            if !running && self.devices.is_some() {
                let mut phones = self.devices.iter().flatten().filter(|d| d.continuity);
                if let Some(phone) = phones.next() {
                    if phones.next().is_none() {
                        ui.selectable_value(&mut self.selected, Some(phone.clone()), "iPhone")
                            .on_hover_text(&phone.name);
                    }
                } else {
                    ui.hyperlink_to("Use iPhone ↗", "https://support.apple.com/en-us/102546")
                    .on_hover_text(
                        "Place your locked iPhone near the Mac in landscape, then click Refresh.",
                    );
                }
            }
        });
    }
}

#[cfg(target_os = "macos")]
#[derive(Default)]
struct Signal {
    started: Option<std::time::Instant>,
    last_frame: Option<std::time::Instant>,
    dark_since: Option<std::time::Instant>,
    frames: u64,
    peak: u8,
}

#[cfg(target_os = "macos")]
impl Signal {
    fn observe(&mut self, pixels: &[u8], now: std::time::Instant) {
        self.last_frame = Some(now);
        self.frames += 1;
        // A sparse sample is enough for the monitor. Never log frame data.
        self.peak = pixels.iter().step_by(101).copied().max().unwrap_or(0);
        if self.peak <= 4 {
            self.dark_since.get_or_insert(now);
        } else {
            self.dark_since = None;
        }
    }

    fn gap(&self, now: std::time::Instant) -> Duration {
        self.last_frame
            .or(self.started)
            .map_or(Duration::ZERO, |t| now.saturating_duration_since(t))
    }

    fn warning(&self, now: std::time::Instant) -> Option<&'static str> {
        if self.gap(now) >= Duration::from_secs(3) {
            Some(if self.frames == 0 {
                "Waiting for video"
            } else {
                "Video interrupted"
            })
        } else if self
            .dark_since
            .is_some_and(|t| now.saturating_duration_since(t) >= Duration::from_secs(2))
        {
            Some("Receiving black frames")
        } else {
            None
        }
    }
}

#[derive(Default)]
pub(super) struct Input {
    #[cfg(target_os = "macos")]
    picker: Picker,
    #[cfg(target_os = "macos")]
    capture: Option<native::Capture>,
    #[cfg(target_os = "macos")]
    signal: Signal,
    #[cfg(target_os = "macos")]
    pending: Option<Video>,
    error: Option<&'static str>,
    monitor: video::Picture,
}

impl Input {
    pub(super) fn running(&self) -> bool {
        #[cfg(target_os = "macos")]
        return self.capture.is_some();
        #[cfg(not(target_os = "macos"))]
        false
    }
}

pub(super) fn assign(song: &mut Song, track: usize) {
    let i = &mut song.instruments[track];
    let mut camera = Instrument::preset(Kind::Video);
    camera.camera = Some(CameraMode::Live);
    camera.name = "Camera".into();
    camera.channel = i.channel;
    camera.device = i.device.clone();
    camera.program = i.program;
    let t = &mut song.tracks[track];
    if t.name == i.name || t.name.is_empty() {
        t.name.clone_from(&camera.name);
    }
    *i = camera;
    song.add_video_layer(track);
    if let Some(l) = song.video_layers.iter_mut().find(|l| l.track == track) {
        l.source = LayerSource::Instrument;
    }
}

impl App {
    pub(super) fn stop_camera(&mut self) {
        let previous = std::mem::take(&mut self.camera);
        #[cfg(target_os = "macos")]
        {
            self.camera.picker = previous.picker;
        }
        #[cfg(not(target_os = "macos"))]
        drop(previous);
        self.visuals.live = None;
        self.visuals.clear_textures();
    }

    pub(super) fn poll_camera(&mut self, ctx: &Context) {
        if !self.camera.running() {
            return;
        }
        if !self
            .song
            .instruments
            .iter()
            .take(self.song.tracks.len())
            .any(|i| i.kind == Kind::Video && i.camera.is_some())
        {
            self.stop_camera();
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(33));
        #[cfg(target_os = "macos")]
        if let Some(capture) = &self.camera.capture {
            let resolution = VideoResolution::Standard;
            // Reuse the single frame across UI ticks. Its changing key also
            // invalidates each layer's independently graded texture.
            let mut frame = self
                .visuals
                .live
                .take()
                .or_else(|| self.camera.pending.take())
                .unwrap_or_else(|| Video {
                    resolution,
                    pixels: vec![0; resolution.frame_bytes()].into(),
                    ..Default::default()
                });
            let code = capture.poll(std::sync::Arc::make_mut(&mut frame.pixels));
            let now = std::time::Instant::now();
            let gap = self.camera.signal.gap(now);
            match code {
                // A locked iPhone can resume the same session. Give it time to
                // recover, hiding the stale picture until fresh frames arrive.
                0 if gap < Duration::from_secs(30) => {
                    if self.camera.signal.last_frame.is_some() && gap < Duration::from_secs(3) {
                        self.visuals.live = Some(frame);
                    } else {
                        self.camera.pending = Some(frame);
                    }
                }
                1 => {
                    static SERIAL: std::sync::atomic::AtomicU64 =
                        std::sync::atomic::AtomicU64::new(0);
                    let id = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    frame.path = format!("camera:{id}");
                    self.camera.signal.observe(&frame.pixels, now);
                    self.visuals.live = Some(frame);
                }
                _ => {
                    self.stop_camera();
                    let error = match code {
                        0 => "No video for 30 seconds. Check the camera and start again.",
                        -1 => "Allow Chasm in System Settings → Privacy & Security → Camera.",
                        -2 => "Camera unavailable. Reconnect it and click Refresh.",
                        -4 => "Start Chasm Native.app to use the camera.",
                        _ => "Camera unavailable. Check the device and try again.",
                    };
                    self.camera.error = Some(error);
                    self.status = error.into();
                }
            }
        }
    }

    pub(super) fn camera_panel(&mut self, ui: &mut Ui, id: usize, height: f32) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let p = ui.painter_at(r);
        p.rect_filled(r, 5., Color32::BLACK);
        if let Some(frame) = &self.visuals.live {
            self.camera.monitor.paint(
                &p,
                r,
                frame,
                video::Moment::instrument(&self.song.instruments[id], 0),
                1.,
                None,
            );
        } else {
            p.text(
                r.center(),
                Align2::CENTER_CENTER,
                if self.camera.running() {
                    "Waiting for video…"
                } else {
                    "Camera off"
                },
                FontId::monospace(14.),
                MUTED,
            );
        }
        #[cfg(target_os = "macos")]
        {
            self.camera.picker.show(ui, self.camera.running());
            let signal = &self.camera.signal;
            if let Some(reason) = signal.warning(std::time::Instant::now()) {
                ui.colored_label(
                    PEACH,
                    format!(
                        "{reason} · {} frames · peak {}/255",
                        signal.frames, signal.peak
                    ),
                );
                if self
                    .camera
                    .picker
                    .selected
                    .as_ref()
                    .is_some_and(|d| d.continuity)
                {
                    ui.small("On iPhone, tap Resume if shown, lock it and uncover the rear cameras. Try USB if needed.");
                }
            }
        }
        ui.horizontal_wrapped(|ui| {
            if self.camera.running() {
                if ui.button("Stop camera").clicked() {
                    self.stop_camera();
                }
            } else if ui.button("Start camera").clicked() {
                self.camera.error = None;
                #[cfg(target_os = "macos")]
                {
                    self.camera.signal.started = Some(std::time::Instant::now());
                    self.camera.capture =
                        native::Capture::start(self.camera.picker.selected.as_ref());
                }
                #[cfg(not(target_os = "macos"))]
                {
                    self.camera.error = Some("Camera input currently requires macOS.");
                }
                ui.ctx().request_repaint();
            }
            let old = self.song.instruments[id].camera;
            let mut next = old;
            ui.selectable_value(&mut next, Some(CameraMode::Live), "Continuous");
            ui.selectable_value(&mut next, Some(CameraMode::Notes), "While held")
                .on_hover_text(
                    "Show in F7 from note-on to note-off. The camera stays on between notes.",
                );
            if next != old {
                self.remember();
                self.song.instruments[id].camera = next;
                self.change();
            }
        });
        if let Some(msg) = self.camera.error {
            ui.colored_label(PEACH, msg);
        }
        ui.small("Shared by all camera tracks · No mic · Local visuals only");
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_black_video_from_interruption_and_recovers() {
        let start = std::time::Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut signal = Signal {
            started: Some(start),
            ..Default::default()
        };
        assert_eq!(signal.warning(at(3)), Some("Waiting for video"));
        signal.observe(&[0; 256], at(4));
        assert_eq!(signal.warning(at(5)), None);
        signal.observe(&[0; 256], at(6));
        assert_eq!(signal.warning(at(6)), Some("Receiving black frames"));
        assert_eq!(signal.warning(at(9)), Some("Video interrupted"));
        signal.observe(&[180; 256], at(10));
        assert_eq!(signal.warning(at(10)), None);
        assert_eq!((signal.frames, signal.peak), (3, 180));
    }

    #[test]
    fn camera_picker_rescans_only_while_idle() {
        let mut picker = Picker::default();
        assert!(picker.scan_due(false, false));
        picker.last_scan = Some(std::time::Instant::now());
        assert!(!picker.scan_due(false, false));
        assert!(picker.scan_due(false, true));
        picker.last_scan = Some(std::time::Instant::now() - Duration::from_secs(4));
        assert!(picker.scan_due(false, false));
        assert!(!picker.scan_due(true, true));
        picker.scan = Some(mpsc::channel().1);
        assert!(!picker.scan_due(false, true));
    }

    #[test]
    fn camera_picker_tracks_ids_and_keeps_missing_device() {
        let device = |id: &str| native::Device {
            id: std::ffi::CString::new(id).unwrap(),
            name: "iPhone".into(),
            continuity: true,
        };
        let mut picker = Picker::default();
        assert!(picker.available());
        picker.selected = Some(device("phone-a"));
        picker.devices = Some(vec![device("phone-b")]);
        assert!(!picker.available());
        assert_eq!(picker.selected.as_ref().unwrap().id.to_bytes(), b"phone-a");
        picker.devices = Some(vec![device("phone-b"), device("phone-a")]);
        assert!(picker.available());
    }

    #[test]
    #[ignore = "Enumerates macOS camera devices without starting capture"]
    fn camera_discovery() {
        let devices = native::devices();
        for device in &devices {
            assert!(!device.id.as_bytes().is_empty());
            assert!(!device.name.is_empty());
        }
        let phones = devices.iter().filter(|d| d.continuity).count();
        assert_eq!(
            phones,
            devices
                .iter()
                .filter(|d| d.name.starts_with("iPhone · "))
                .count()
        );
        println!("{} cameras, {phones} Continuity cameras", devices.len());
    }
}
