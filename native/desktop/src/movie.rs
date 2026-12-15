//! Offline F7 scene capture. Keep GPU and encoder work on the export worker.
use super::*;
use anyhow::{Context as _, Result, ensure};
use std::io::Write;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;
const STRIDE: u32 = WIDTH * 4; // Already aligned to wgpu's 256-byte copy rows.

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

pub(super) fn export(song: &Song, path: &Path, progress: &Progress) -> Result<()> {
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
    let mut scene = Scene::new()?;
    let mut child = library::video::ffmpeg()
        .args([
            "-f",
            "rawvideo",
            "-pixel_format",
            "rgba",
            "-video_size",
            &format!("{WIDTH}x{HEIGHT}"),
            "-framerate",
            &audio::FPS.to_string(),
            "-i",
            "pipe:0",
            "-an",
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-crf",
            "18",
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
            "192k",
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

struct Scene {
    ctx: egui::Context,
    stage: visuals::Stage,
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: egui_wgpu::Renderer,
    texture: wgpu::Texture,
    buffer: wgpu::Buffer,
}

impl Scene {
    fn new() -> Result<Self> {
        let (device, queue) = tokio::runtime::Builder::new_current_thread()
            .build()?
            .block_on(async {
                let adapter = wgpu::Instance::default()
                    .request_adapter(&Default::default())
                    .await
                    .context("No compatible graphics adapter for MP4 export")?;
                adapter
                    .request_device(&Default::default(), None)
                    .await
                    .context("Could not start MP4 renderer")
            })?;
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let renderer = egui_wgpu::Renderer::new(&device, format, None, 1, false);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Movie frame"),
            size: wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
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
            size: u64::from(STRIDE * HEIGHT),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(Self {
            ctx: Default::default(),
            stage: Default::default(),
            device,
            queue,
            renderer,
            texture,
            buffer,
        })
    }

    fn write(
        &mut self,
        song: &Song,
        index: u64,
        signal: &dyn audio::SceneSignal,
        writer: &mut impl Write,
    ) -> Result<()> {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                vec2(WIDTH as f32, HEIGHT as f32),
            )),
            time: Some(index as f64 / f64::from(audio::FPS)),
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
            size_in_pixels: [WIDTH, HEIGHT],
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
        encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(STRIDE),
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
        export(&song, &path, &progress)?;
        let decoded = library::video::ffmpeg()
            .arg("-i")
            .arg(&path)
            .args([
                "-map",
                "0:v",
                "-vf",
                "scale=64:36",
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
        assert!(frames.len() > 60);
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
        assert!(export(&song, &path, &progress).is_err());
        assert_eq!(original, std::fs::read(path)?);
        Ok(())
    }
}
