//! Loopback-only visuals for Chrome tab casting. No desktop capture or audio.
use super::*;
use anyhow::{Context as _, Result};
use audio::SceneSignal;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
    thread,
    time::Instant,
};

const PAGE: &str = r#"<!doctype html><meta charset="utf-8"><title>Chasm · Cast preview</title>
<style>body{margin:0;background:#000}img{display:block;width:100vw;height:100vh;object-fit:contain}</style>
<img src="live" alt="">"#;
const PERIOD: Duration = Duration::from_nanos(1_000_000_000 / audio::FPS as u64);

struct Track {
    row: Option<(usize, usize)>,
    meter: f32,
    active: bool,
    scope: [f32; 256],
    clip: Option<(usize, usize)>,
}

struct Input {
    song: Arc<Song>,
    field: visuals::Field,
    index: u64,
    fade: (u64, Option<usize>),
    playing: bool,
    beats: f32,
    bands: [f32; 3],
    audition: Option<(usize, usize)>,
    tracks: Vec<Track>,
}

impl SceneSignal for Input {
    fn playing(&self) -> bool {
        self.playing
    }
    fn visual_beats(&self) -> f32 {
        self.beats
    }
    fn master_bands(&self) -> [f32; 3] {
        self.bands
    }
    fn track_step(&self, i: usize) -> Option<(usize, usize)> {
        self.tracks[i].row
    }
    fn track_meter(&self, i: usize) -> f32 {
        self.tracks[i].meter
    }
    fn sounding(&self, i: usize) -> bool {
        self.tracks[i].active
    }
    fn visual_track(&self, i: usize) -> [f32; 256] {
        self.tracks[i].scope
    }
    fn track_video_position(&self, i: usize) -> Option<(usize, usize)> {
        self.tracks[i].clip
    }
    fn audition_video_position(&self) -> Option<(usize, usize)> {
        self.audition
    }
}

#[derive(Default)]
struct Feed {
    stop: AtomicBool,
    viewers: AtomicUsize,
    input: Mutex<Option<Input>>,
    jpeg: Mutex<Option<Arc<Vec<u8>>>>,
}

pub(super) struct Preview {
    feed: Arc<Feed>,
    url: String,
    errors: mpsc::Receiver<String>,
    song: Option<(u64, Arc<Song>)>,
    last: Option<u64>,
    fade: (u64, Option<usize>),
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.feed.stop.store(true, Relaxed);
    }
}

impl Preview {
    pub(crate) fn randomized(&mut self, track: Option<usize>) {
        self.fade = (self.fade.0.wrapping_add(1), track);
    }

    fn start() -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("{e}"))?;
        let token = u128::from_le_bytes(bytes);
        let path = format!("/{token:032x}/");
        let url = format!("http://{}{path}", listener.local_addr()?);
        let feed = Arc::new(Feed::default());
        let (tx, errors) = mpsc::channel();
        let server = feed.clone();
        let renderer = feed.clone();
        let notify = tx.clone();
        thread::Builder::new()
            .name("cast-http".into())
            .spawn(move || {
                if let Err(e) = serve(listener, server, &path) {
                    let _ = notify.send(e.to_string());
                }
            })?;
        let preview = Self {
            feed,
            url,
            errors,
            song: None,
            last: None,
            fade: (0, None),
        };
        thread::Builder::new()
            .name("cast-render".into())
            .spawn(move || {
                if let Err(e) = render(renderer) {
                    let _ = tx.send(format!("{e:#}"));
                }
            })?;
        Ok(preview)
    }

    fn open(&self) -> Result<()> {
        #[cfg(target_os = "macos")]
        let mut cmd = {
            let mut c = std::process::Command::new("open");
            c.args(["-a", "Google Chrome"]);
            c
        };
        #[cfg(target_os = "windows")]
        let mut cmd = std::process::Command::new("chrome.exe");
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let mut cmd = std::process::Command::new("google-chrome");
        let mut child = cmd
            .arg(&self.url)
            .spawn()
            .context("Could not open Chrome")?;
        thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
}

impl App {
    pub(crate) fn cast_controls(&mut self, ui: &mut Ui) {
        if let Some(cast) = &self.cast {
            if ui
                .small_button("Copy URL")
                .on_hover_text("Open this local URL in Chrome on this Mac")
                .clicked()
            {
                ui.ctx().copy_text(cast.url.clone());
            }
            if ui.button("Stop preview").clicked() {
                self.cast = None;
                self.status = "Cast preview stopped".into();
            }
        } else if ui
            .button("Cast preview")
            .on_hover_text("Open visuals only in Chrome · 720p · 30 fps · Cast tab")
            .clicked()
        {
            match Preview::start() {
                Ok(cast) => {
                    self.status = match cast.open() {
                        Ok(()) => {
                            "Chrome → Cast → Sources → Cast tab · Audio stays in Chasm".into()
                        }
                        Err(e) => format!("{e}. Use Copy URL in F7."),
                    };
                    self.cast = Some(cast);
                }
                Err(e) => self.status = format!("Cast preview: {e:#}"),
            }
        }
    }

    pub(super) fn update_cast(&mut self, ctx: &Context) {
        let Some(cast) = &mut self.cast else { return };
        if let Ok(error) = cast.errors.try_recv() {
            self.status = format!("Cast preview: {error}");
            self.cast = None;
            return;
        }
        if cast.feed.viewers.load(Relaxed) == 0 {
            return;
        }
        let time = ctx.input(|i| i.time);
        let index = (time * audio::FPS as f64) as u64;
        ctx.request_repaint_after(Duration::from_secs_f64(
            ((index + 1) as f64 / audio::FPS as f64 - time).max(0.001),
        ));
        if cast.last == Some(index) {
            return;
        }
        if cast.song.as_ref().map(|s| s.0) != Some(self.revision) {
            cast.song = Some((self.revision, Arc::new(self.song.clone())));
        }
        let p = &self.player;
        let input = Input {
            song: cast.song.as_ref().unwrap().1.clone(),
            field: self.visuals.field.clone(),
            index,
            fade: cast.fade,
            playing: p.playing(),
            beats: p.visual_beats(),
            bands: p.master_bands(),
            audition: p.audition_video_position(),
            tracks: (0..self.song.tracks.len())
                .map(|i| Track {
                    row: p.track_step(i),
                    meter: p.track_meter(i),
                    active: p.sounding(i),
                    scope: p.visual_track(i),
                    clip: p.track_video_position(i),
                })
                .collect(),
        };
        // One replaceable snapshot. A slow renderer never queues old beats.
        if let Ok(mut slot) = cast.feed.input.try_lock() {
            *slot = Some(input);
            cast.last = Some(index);
        }
    }
}

fn render(feed: Arc<Feed>) -> Result<()> {
    let mut scene = movie::Scene::new(settings::OutputSize::Hd)?;
    let mut previous: Option<(u64, Arc<Song>)> = None;
    let mut rgba = Vec::new();
    let mut rgb = Vec::with_capacity(1280 * 720 * 3);
    while !feed.stop.load(Relaxed) {
        let input = feed.input.lock().unwrap().take();
        let Some(input) = input else {
            thread::sleep(if feed.viewers.load(Relaxed) == 0 {
                PERIOD
            } else {
                Duration::from_millis(2)
            });
            continue;
        };
        if let Some((id, song)) = &previous
            && *id != input.fade.0
        {
            scene.stage.start_fade(
                song,
                input.fade.1,
                input.index as f64 / audio::FPS as f64,
                input.beats,
                input.playing,
            );
        }
        previous = Some((input.fade.0, input.song.clone()));
        scene.stage.field = input.field.clone();
        rgba.clear();
        scene.write(&input.song, input.index, &input, &mut rgba)?;
        rgb.clear();
        for px in rgba.as_chunks::<4>().0 {
            rgb.extend_from_slice(&px[..3]);
        }
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 84).encode(
            &rgb,
            1280,
            720,
            image::ExtendedColorType::Rgb8,
        )?;
        *feed.jpeg.lock().unwrap() = Some(Arc::new(bytes));
    }
    Ok(())
}

fn serve(listener: TcpListener, feed: Arc<Feed>, path: &str) -> Result<()> {
    let mut clients = Vec::<thread::JoinHandle<()>>::new();
    while !feed.stop.load(Relaxed) {
        match listener.accept() {
            Ok((socket, _)) => {
                clients.retain(|c| !c.is_finished());
                if clients.len() >= 8 {
                    continue;
                }
                let feed = feed.clone();
                let path = path.to_owned();
                clients.push(thread::spawn(move || {
                    let _ = client(socket, &feed, &path);
                }));
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(15))
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

fn client(mut socket: TcpStream, feed: &Feed, path: &str) -> Result<()> {
    socket.set_read_timeout(Some(Duration::from_secs(2)))?;
    socket.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut reader = BufReader::new((&socket).take(8192));
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let route = line
        .strip_prefix("GET ")
        .and_then(|s| s.strip_prefix(path))
        .and_then(|s| s.split_once(' '))
        .map(|(r, _)| r);
    let mut header = String::new();
    loop {
        header.clear();
        if reader.read_line(&mut header)? == 0 {
            return Ok(());
        }
        if header == "\r\n" {
            break;
        }
    }
    let headers = "Cache-Control: no-store\r\nConnection: close\r\nReferrer-Policy: no-referrer\r\nCross-Origin-Resource-Policy: same-origin\r\nContent-Security-Policy: default-src 'none'; img-src 'self'; style-src 'unsafe-inline'; frame-ancestors 'none'\r\n";
    match route {
        Some("") => write!(
            socket,
            "HTTP/1.1 200 OK\r\n{headers}Content-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\r\n{PAGE}",
            PAGE.len()
        )?,
        Some("live") => {
            write!(
                socket,
                "HTTP/1.1 200 OK\r\n{headers}Content-Type: multipart/x-mixed-replace; boundary=chasm\r\n\r\n"
            )?;
            feed.viewers.fetch_add(1, Relaxed);
            let result = stream(socket, feed);
            feed.viewers.fetch_sub(1, Relaxed);
            result?;
        }
        _ => socket.write_all(
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )?,
    }
    Ok(())
}

fn stream(mut socket: TcpStream, feed: &Feed) -> Result<()> {
    let mut last = None;
    let mut sent = Instant::now();
    while !feed.stop.load(Relaxed) {
        let frame = feed.jpeg.lock().unwrap().clone();
        if let Some(frame) = frame
            && (sent.elapsed() > Duration::from_secs(1)
                || last.as_ref().is_none_or(|old| !Arc::ptr_eq(old, &frame)))
        {
            write!(
                socket,
                "--chasm\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                frame.len()
            )?;
            socket.write_all(&frame)?;
            socket.write_all(b"\r\n")?;
            last = Some(frame);
            sent = Instant::now();
        }
        thread::sleep(Duration::from_millis(4));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request(addr: &str, path: &str) -> Result<BufReader<TcpStream>> {
        let mut s = TcpStream::connect(addr)?;
        s.set_read_timeout(Some(Duration::from_secs(8)))?;
        write!(s, "GET {path} HTTP/1.1\r\nHost: {addr}\r\n\r\n")?;
        Ok(BufReader::new(s))
    }

    fn headers(s: &mut BufReader<TcpStream>) -> Result<String> {
        let mut result = String::new();
        while !result.ends_with("\r\n\r\n") {
            anyhow::ensure!(s.read_line(&mut result)? > 0);
        }
        Ok(result)
    }

    #[test]
    #[ignore = "Uses a local socket and graphics adapter"]
    fn loopback_stream() -> Result<()> {
        let preview = Preview::start()?;
        let (addr, key) = preview
            .url
            .strip_prefix("http://")
            .unwrap()
            .split_once('/')
            .unwrap();
        let mut page = String::new();
        request(addr, "/")?.read_to_string(&mut page)?;
        assert!(page.starts_with("HTTP/1.1 404"));
        page.clear();
        request(addr, &format!("/{key}"))?.read_to_string(&mut page)?;
        assert!(page.ends_with(PAGE));
        let mut stream = request(addr, &format!("/{key}live"))?;
        assert!(headers(&mut stream)?.contains("multipart/x-mixed-replace"));
        let mut song = Song::blank();
        song.add_video_layer(0);
        song.video_layers[0].source = LayerSource::Instrument;
        song.video_layers[0].opacity = 1.;
        let len = VideoResolution::Compact.frame_bytes();
        let mut pixels = vec![0; len * 2];
        pixels[len..].fill(235);
        song.instruments[0] = Instrument::preset(Kind::Video);
        song.instruments[0].video = Some(Video {
            pixels: pixels.into(),
            ..Default::default()
        });
        song.instruments[0].video_blend = 1.;
        let song = Arc::new(song);
        let mut start = Instant::now();
        let count = if cfg!(debug_assertions) { 4 } else { 32 };
        for index in 0..count {
            let frame = index as usize % 2;
            *preview.feed.input.lock().unwrap() = Some(Input {
                song: song.clone(),
                field: Default::default(),
                index: index * 3,
                fade: (0, None),
                playing: true,
                beats: 0.,
                bands: [0.; 3],
                audition: None,
                tracks: vec![Track {
                    row: None,
                    meter: 0.,
                    active: false,
                    scope: [0.; 256],
                    clip: Some((0, frame * 2400)),
                }],
            });
            let part = headers(&mut stream)?;
            assert!(part.contains("--chasm\r\nContent-Type: image/jpeg"));
            let n = part
                .split("Content-Length: ")
                .nth(1)
                .unwrap()
                .trim()
                .parse::<usize>()?;
            let mut jpeg = vec![0; n];
            stream.read_exact(&mut jpeg)?;
            let image = image::load_from_memory(&jpeg)?.to_rgb8();
            assert_eq!(image.dimensions(), (1280, 720));
            assert_eq!(image.get_pixel(640, 360)[0] > 100, frame == 1);
            if index == 1 {
                start = Instant::now();
            }
        }
        eprintln!(
            "{} frames incl. loopback + decode in {:?}",
            count - 2,
            start.elapsed()
        );
        drop(preview);
        let mut end = Vec::new();
        stream.read_to_end(&mut end)?;
        Ok(())
    }
}
