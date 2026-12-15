//! Offline F7 scene capture. Keep GPU and encoder work on the export worker.
use super::*;
use anyhow::{Context as _, Result, ensure};
use std::io::Write;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use settings::OutputSize;
mod options;
pub(super) use options::Options;
use options::{AUDIO_KBPS, Encoding};

#[derive(Default)]
pub(super) struct Progress {
    cancel: AtomicBool,
    frames: AtomicU64,
}

impl Progress {
    pub fn ui(&self, ui: &mut Ui) {
        let seconds = self.frames.load(Ordering::Relaxed) / u64::from(audio::FPS);
        ui.label(format!("MP4  {}:{:02}", seconds / 60, seconds % 60));
        if ui.small_button("Cancel").clicked() {
            self.cancel.store(true, Ordering::Relaxed);
        }
    }
    fn check(&self) -> Result<()> {
        ensure!(!self.cancel.load(Ordering::Relaxed), "MP4 export canceled");
        Ok(())
    }
}

fn export(song: &Song, path: &Path, progress: &Progress, encoding: Encoding) -> Result<()> {
    let size = encoding.size;
    progress.check()?;
    let dir = tempfile::tempdir_in(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    let wav = dir.path().join("audio.wav");
    let video = dir.path().join("video.mp4");
    let output = dir.path().join("mix.mp4");
    let errors = dir.path().join("encoder.log");
    let [width, height] = size.dimensions();
    let mut scene = Scene::new(size)?;
    let mut child = library::video::ffmpeg()
        .args([
            "-f",
            "rawvideo",
            "-pixel_format",
            "rgba",
            "-video_size",
            &format!("{width}x{height}"),
            "-framerate",
            &audio::FPS.to_string(),
            "-i",
            "pipe:0",
            "-an",
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-b:v",
            &format!("{}k", encoding.video_kbps()),
            "-threads",
            "3",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&video)
        .stdin(Stdio::piped())
        .stderr(std::fs::File::create(&errors)?)
        .spawn()
        .context("MP4 export requires FFmpeg with libx264")?;
    let mut pipe = child.stdin.take().unwrap();
    let result = audio::export_frames(song, &wav, |index, signal| {
        progress.check()?;
        scene.write(song, index, signal, &mut pipe)?;
        progress.frames.store(index + 1, Ordering::Relaxed);
        Ok(())
    });
    drop(pipe);
    let status = child.wait()?;
    progress.check()?;
    if !status.success() {
        let log = std::fs::read_to_string(errors)?;
        if !log.trim().is_empty() {
            anyhow::bail!("Video encoding failed — {}", log.trim())
        }
    }
    result?;
    ensure!(status.success(), "Video encoding failed ({status})");
    let mux = library::video::ffmpeg()
        .arg("-i")
        .arg(video)
        .arg("-i")
        .arg(wav)
        .args([
            "-map",
            "0:v:0",
            "-map",
            "1:a:0",
            "-c:v",
            "copy",
            "-c:a",
            "aac",
            "-b:a",
            &format!("{AUDIO_KBPS}k"),
            "-movflags",
            "+faststart",
        ])
        .arg(&output)
        .output()?;
    progress.check()?;
    ensure!(
        mux.status.success(),
        "MP4 encoding failed — {}",
        String::from_utf8_lossy(&mux.stderr)
    );
    // Publish only the finished movie, even when replacing a previous export.
    std::fs::rename(output, path)?;
    Ok(())
}

pub(super) struct Scene {
    ctx: egui::Context,
    pub(super) stage: visuals::Stage,
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: egui_wgpu::Renderer,
    texture: wgpu::Texture,
    buffer: wgpu::Buffer,
}

impl Scene {
    pub(super) fn new(size: OutputSize) -> Result<Self> {
        let [width, height] = size.dimensions();
        let (device, queue) = tokio::runtime::Builder::new_current_thread()
            .build()?
            .block_on(async {
                let adapter = wgpu::Instance::default()
                    .request_adapter(&Default::default())
                    .await
                    .context("No compatible graphics adapter for video output")?;
                adapter
                    .request_device(&Default::default(), None)
                    .await
                    .context("Could not start video renderer")
            })?;
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let renderer = egui_wgpu::Renderer::new(&device, format, None, 1, false);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Movie frame"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Movie pixels"),
            size: u64::from(width * 4 * height),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(Self {
            ctx: Default::default(),
            stage: visuals::Stage::for_movie(),
            device,
            queue,
            renderer,
            texture,
            buffer,
        })
    }

    pub(super) fn write(
        &mut self,
        song: &Song,
        index: u64,
        signal: &dyn audio::SceneSignal,
        writer: &mut impl Write,
    ) -> Result<()> {
        let (width, height) = (self.texture.width(), self.texture.height());
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                vec2(width as f32, height as f32),
            )),
            time: Some(index as f64 / f64::from(audio::FPS)),
            max_texture_side: Some(4096),
            predicted_dt: 1. / audio::FPS as f32,
            ..Default::default()
        };
        let output = self.ctx.run(input, |ctx| {
            CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                self.stage.paint(ui, signal, song, ui.max_rect());
            });
        });
        let jobs = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        for (id, delta) in &output.textures_delta.set {
            self.renderer
                .update_texture(&self.device, &self.queue, *id, delta);
        }
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [width, height],
            pixels_per_point: output.pixels_per_point,
        };
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let extra =
            self.renderer
                .update_buffers(&self.device, &self.queue, &mut encoder, &jobs, &screen);
        let view = self.texture.create_view(&Default::default());
        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                })
                .forget_lifetime();
            self.renderer.render(&mut pass, &jobs, &screen);
        }
        if let Some(id) = self.stage.movie_memory() {
            let history = self
                .renderer
                .texture(&id)
                .and_then(|t| t.texture.as_ref())
                .context("Frame history unavailable")?;
            encoder.copy_texture_to_texture(
                self.texture.as_image_copy(),
                history.as_image_copy(),
                self.texture.size(),
            );
        }
        encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: None,
                },
            },
            self.texture.size(),
        );
        self.queue
            .submit(extra.into_iter().chain([encoder.finish()]));
        for id in &output.textures_delta.free {
            self.renderer.free_texture(id);
        }
        let slice = self.buffer.slice(..);
        let (tx, rx) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = self.device.poll(wgpu::Maintain::Wait);
        rx.recv()??;
        let result = writer.write_all(&slice.get_mapped_range());
        self.buffer.unmap();
        Ok(result?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Requires a graphics adapter and FFmpeg with libx264 and AAC"]
    fn encode_scene() -> Result<()> {
        verify_movie(OutputSize::FullHd)
    }

    #[test]
    #[ignore = "Requires a graphics adapter and FFmpeg with libx264 and AAC"]
    fn encode_4k() -> Result<()> {
        verify_movie(OutputSize::Uhd)
    }

    #[test]
    #[ignore = "Requires a graphics adapter and FFmpeg"]
    fn kinetic_mix() -> Result<()> {
        use LayerSource::*;
        let mut song = Song {
            camera_motion: 0.72,
            scene_depth: 0.85,
            master_scene: 0,
            ..Song::default()
        };
        for (track, source, x, y, scale, opacity) in [
            (2, Feedback, 0.5, 0.5, 1.08, 0.89),
            (0, Mirror, 0.61, 0.54, 1.0, 1.),
            (3, Rubber, 0.36, 0.48, 0.88, 1.),
            (1, Datamosh, 0.5, 0.5, 1.05, 0.62),
        ] {
            song.add_video_layer(track);
            let layer = song.video_layers.last_mut().unwrap();
            layer.source = source;
            layer.center = [x, y];
            layer.scale = scale;
            layer.opacity = opacity;
        }
        let temp = tempfile::tempdir()?;
        let root = std::env::var_os("CHASM_KINETIC_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| temp.path().to_owned());
        let project = root.join("Kinetic.json");
        library::save(&project, &song)?;
        let restored = library::load(&project)?;
        assert_eq!(restored.camera_motion, song.camera_motion);
        let path = root.join("Kinetic.mp4");
        export(
            &restored,
            &path,
            &Progress::default(),
            Encoding::new(OutputSize::FullHd),
        )?;
        ensure!(path.metadata()?.len() > 1024, "Empty movie");
        Ok(())
    }

    #[test]
    #[ignore = "Checks per-track video compositing on a graphics adapter"]
    fn video_soft_edges() -> Result<()> {
        struct Playing(u64, usize);
        impl audio::SceneSignal for Playing {
            fn playing(&self) -> bool {
                true
            }
            fn visual_beats(&self) -> f32 {
                0.
            }
            // Silent footage must still appear and fade when its clock stops.
            fn track_meter(&self, _: usize) -> f32 {
                0.
            }
            fn visual_track(&self, _: usize) -> [f32; 256] {
                [0.; 256]
            }
            fn track_video_position(&self, track: usize) -> Option<(usize, usize)> {
                (self.0 & (1 << track) != 0).then_some((if track == 1 { self.1 } else { 0 }, 0))
            }
        }
        let mut song = Song::blank();
        song.scene_depth = 0.;
        let mut scene = Scene::new(OutputSize::Hd)?;
        for ch in 0..2 {
            song.instruments[ch] = Instrument::preset(Kind::Video);
            song.add_video_layer(ch);
            let l = &mut song.video_layers[ch];
            l.source = if ch == 0 {
                LayerSource::Instrument
            } else {
                LayerSource::Clip(0)
            };
            l.opacity = 1.;
            l.scale = 0.4;
            l.center = [0.25 + ch as f32 * 0.5, 0.5];
        }
        song.instruments[0].video = Some(Video {
            pixels: vec![232; VideoResolution::Compact.frame_bytes()].into(),
            ..Default::default()
        });
        song.instruments[0].video_blend = 1.;
        for (start, zoom) in [(0, 1.), (30, 1.8)] {
            song.tracks[1].set_visual_params(
                LayerSource::Clip(0),
                VisualParams {
                    soft_edges: 0.8,
                    shape: zoom,
                    detail: 1.35,
                    ..Default::default()
                },
            );
            let mut pixels = vec![];
            for index in start..=start + 4 {
                pixels.clear();
                scene.write(&song, index, &Playing(3, 0), &mut pixels)?;
            }
            let red = |x: usize| pixels[(360 * 1280 + x) * 4];
            // The same paused frame is sharp on the left and fades on the right.
            assert!(red(70) > 210 && red(710) < 20);
            assert!(red(710) < red(760) && red(760) < red(810) && red(810) < red(960));
            assert!(red(960) > 210 && red(1210) < 20);
            pixels.clear();
            scene.write(&song, start + 6, &Playing(1, 0), &mut pixels)?;
            assert!((20..210).contains(&pixels[(360 * 1280 + 960) * 4]));
            pixels.clear();
            scene.write(&song, start + 16, &Playing(1, 0), &mut pixels)?;
            assert!(pixels[(360 * 1280 + 320) * 4] > 210);
            assert!(pixels[(360 * 1280 + 960) * 4] < 20);
            pixels.clear();
            scene.write(&song, start + 28, &Playing(0, 0), &mut pixels)?;
            assert!(pixels.as_chunks::<4>().0.iter().all(|p| p[0] < 20));
        }
        // A shared split frame should show only the selected half on each track.
        let mut frame = vec![0; VideoResolution::Compact.frame_bytes()];
        let width = VideoResolution::Compact.size()[0];
        for row in frame.chunks_exact_mut(width * 3) {
            row[..width * 3 / 2].fill(232);
        }
        let split = Video {
            path: "split.rgb".into(),
            pixels: frame.into(),
            ..Default::default()
        };
        song.instruments[0].video = Some(split.clone());
        song.instruments[1].video = Some(split);
        song.instruments[1].video_blend = 1.;
        song.video_layers[1].source = LayerSource::Instrument;
        song.tracks[1].set_visual_params(
            LayerSource::Instrument,
            VisualParams { soft_edges: 0.3, ..Default::default() },
        );
        let left = Some([0., 0., 0.5, 1.]);
        let right = Some([0.5, 0., 1., 1.]);
        for (start, a, b) in [(60, left, right), (70, right, left)] {
            song.instruments[0].video_crop = a;
            song.instruments[1].video_crop = b;
            let mut pixels = vec![];
            for index in start..start + 5 {
                pixels.clear();
                scene.write(&song, index, &Playing(3, 1), &mut pixels)?;
            }
            let red = |x: usize| pixels[(360 * 1280 + x) * 4];
            assert_eq!(red(320) > 210, a == left);
            assert_eq!(red(960) > 210, b == left);
            assert!(red(100) < 20 && red(1180) < 20);
        }
        // A picture on a synth track keeps its alpha and can follow the track gate.
        song.video_layers.truncate(1);
        song.video_layers[0].source = LayerSource::Picture;
        song.instruments[0] = Instrument::preset(Kind::Analog);
        song.tracks[0].picture = Some(Still {
            title: "Split".into(),
            path: "pictures/test.rgba".into(),
            size: [2, 1],
            rgba: vec![255, 255, 255, 255, 255, 255, 255, 0].into(),
            notes_only: false,
        });
        crate::visuals::reconcile(&mut song);
        for (start, gate, expected) in [(80, 0, true), (110, 0, false), (140, 1, true)] {
            song.tracks[0].picture.as_mut().unwrap().notes_only = start != 80;
            let mut pixels = vec![];
            for index in start..start + 18 {
                pixels.clear();
                scene.write(&song, index, &Playing(gate, 0), &mut pixels)?;
            }
            assert_eq!(pixels[(360 * 1280 + 160) * 4] > 200, expected);
            assert!(pixels[(360 * 1280 + 480) * 4] < 20);
        }
        Ok(())
    }

    fn verify_movie(size: OutputSize) -> Result<()> {
        let [w, h] = size.dimensions();
        let mut song = Song {
            order: vec![0],
            ..Song::default()
        };
        song.patterns[0].resize(16, 0, 0);
        song.add_video_layer(0);
        song.add_video_layer(1);
        song.video_layers[1].source = LayerSource::Horizon;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("demo.mp4");
        let progress = Progress::default();
        export(&song, &path, &progress, Encoding::new(size))?;
        let decoded = library::video::ffmpeg()
            .arg("-i")
            .arg(&path)
            .args([
                "-map",
                "0:v",
                "-vf",
                &format!(r"select=eq(iw\,{w})*eq(ih\,{h}),scale=64:36"),
                "-pix_fmt",
                "rgb24",
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .output()?;
        ensure!(decoded.status.success(), "Could not decode exported movie");
        let (frames, remainder) = decoded.stdout.as_chunks::<{ 64 * 36 * 3 }>();
        assert!(remainder.is_empty());
        assert_eq!(frames.len() as u64, progress.frames.load(Ordering::Relaxed));
        // 16 rows plus 16 blank rows at 125 BPM, then two seconds of release.
        assert_eq!(frames.len(), 176);
        let mut frames = frames.iter();
        let first = frames.next().unwrap();
        assert!(frames.any(|frame| frame != first && frame.iter().any(|&v| v > 100)));
        let audio = library::video::ffmpeg()
            .arg("-i")
            .arg(&path)
            .args(["-map", "0:a", "-f", "s16le", "pipe:1"])
            .output()?;
        assert!(audio.status.success() && audio.stdout.iter().any(|&v| v != 0));
        let duration = audio.stdout.len() as f64 / (48000. * 4.);
        assert!((duration - progress.frames.load(Ordering::Relaxed) as f64 / 30.).abs() < 1. / 30.);
        if let Some(dest) = std::env::var_os("CHASM_DEMO_MP4") {
            std::fs::copy(&path, dest)?;
        }
        let original = std::fs::read(&path)?;
        progress.cancel.store(true, Ordering::Relaxed);
        assert!(export(&song, &path, &progress, Encoding::new(size)).is_err());
        assert_eq!(original, std::fs::read(path)?);
        Ok(())
    }
}

#[cfg(test)]
#[test]
#[ignore = "Renders all visual modes on a graphics adapter"]
fn visual_gallery() -> Result<()> {
    struct Signal(f32);
    impl audio::SceneSignal for Signal {
        fn playing(&self) -> bool {
            true
        }
        fn visual_beats(&self) -> f32 {
            self.0 * 2.
        }
        fn track_meter(&self, _: usize) -> f32 {
            0.42
        }
        fn visual_track(&self, _: usize) -> [f32; 256] {
            std::array::from_fn(|i| {
                let x = i as f32 * 0.075 + self.0 * 3.;
                0.21 * (x + (x * 0.53).cos() * 1.7).sin() + 0.09 * (x * 3.1).cos()
            })
        }
        fn track_video_position(&self, _: usize) -> Option<(usize, usize)> {
            None
        }
    }
    let [width, height] = OutputSize::default().dimensions();
    let mut scene = Scene::new(OutputSize::default())?;
    let mut out = std::env::var_os("CHASM_GALLERY_RGBA")
        .map(std::fs::File::create)
        .transpose()?;
    let mut song = Song::blank();
    song.add_video_layer(0);
    use LayerSource::*;
    for (i, source) in [
        Horizon, Orbit, Scope, Kaleido, Tunnel, Plasma, Glitch, Echo, Blocks, Rubber, Mirror,
        Feedback, Datamosh, Melt, SlitScan, PacketLoss, BlackHole, Wormhole,
    ]
    .into_iter()
    .enumerate()
    {
        song.video_layers[0].source = source;
        song.video_layers[0].scale = 0.79;
        if std::env::var_os("CHASM_GALLERY_COLORS").is_some() {
            let mut rng = fastrand::Rng::with_seed(73 + i as u64);
            let grade = visual_fx::palette(rng.f32(), 4, rng.bool(), &mut rng);
            song.tracks[0].set_visual_params(
                source,
                VisualParams {
                    grade,
                    ..Default::default()
                },
            );
        }
        let mut frame = Vec::new();
        for j in 0..if matches!(
            source,
            Echo | Feedback
                | Mirror
                | Datamosh
                | Melt
                | SlitScan
                | PacketLoss
                | BlackHole
                | Wormhole
        ) {
            32
        } else {
            2
        } {
            let index = 61 + i as u64 * 40 + j * 2;
            frame.clear();
            scene.write(
                &song,
                index,
                &Signal(index as f32 / audio::FPS as f32),
                &mut frame,
            )?;
            assert!(
                frame
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|p| p[0] > 64 || p[1] > 64 || p[2] > 64),
                "{source:?}"
            );
        }
        // The soft layer boundary must blend back into the stage on every side.
        let pixels = frame.as_chunks::<4>().0;
        let background = pixels[(width * 12 + 12) as usize];
        for (i, pixel) in pixels.iter().enumerate() {
            let x = i % width as usize;
            let y = i / width as usize;
            if (x == width as usize / 9
                || x == width as usize * 8 / 9
                || y == height as usize / 9
                || y == height as usize * 8 / 9)
                && *pixel != background
            {
                anyhow::bail!("{source:?} has a hard boundary at {x},{y}");
            }
        }
        if let Some(file) = &mut out {
            file.write_all(&frame)?;
        }
    }
    Ok(())
}
