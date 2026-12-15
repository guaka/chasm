use super::*;
use std::sync::Arc;

pub(super) const AUDIO_KBPS: u32 = 192;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Quality {
    Compact,
    Balanced,
    High,
}

#[derive(Clone, Copy)]
pub(super) struct Encoding {
    pub size: OutputSize,
    quality: Quality,
}

impl Encoding {
    pub fn new(size: OutputSize) -> Self {
        Self {
            size,
            quality: Quality::High,
        }
    }
    pub fn video_kbps(self) -> u32 {
        let rates = match self.size {
            OutputSize::Hd => [1500, 3500, 6000],
            OutputSize::FullHd => [3000, 6000, 12000],
            OutputSize::Qhd => [6000, 12000, 24000],
            OutputSize::Uhd => [12000, 25000, 48000],
        };
        rates[self.quality as usize]
    }
    fn estimate(self, duration: audio::MovieDuration) -> String {
        // A still ending needs almost no video data. A sustained, moving
        // scene can continue consuming the full bitrate through the outro.
        let size = |motion: f64| {
            let mb = (motion * f64::from(self.video_kbps())
                + duration.total * f64::from(AUDIO_KBPS))
                / 8000.;
            if mb >= 1000. {
                format!("{:.2} GB", mb / 1000.)
            } else {
                format!("{mb:.1} MB")
            }
        };
        let low = size(duration.arrangement);
        let high = size(duration.total);
        if low == high {
            high
        } else {
            format!("{low} – {high}")
        }
    }
}

pub(crate) struct Options {
    song: Arc<Song>,
    encoding: Encoding,
    pending: mpsc::Receiver<Result<audio::MovieDuration>>,
    duration: Option<Result<audio::MovieDuration>>,
}

impl Options {
    pub fn new(song: Song, size: OutputSize) -> Self {
        let song = Arc::new(song);
        let snapshot = song.clone();
        let (tx, pending) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(audio::movie_duration(&snapshot));
        });
        Self {
            song,
            encoding: Encoding::new(size),
            pending,
            duration: None,
        }
    }

    fn controls(&mut self, ui: &mut Ui) -> Option<bool> {
        ui.set_width(410.);
        ui.heading("Export MP4");
        ui.add_space(8.);
        ui.colored_label(AQUA, "RESOLUTION");
        ui.horizontal(|ui| {
            for size in OutputSize::ALL {
                let [w, h] = size.dimensions();
                let name = if h == 2160 {
                    "4K".into()
                } else {
                    format!("{h}p")
                };
                ui.selectable_value(&mut self.encoding.size, size, name)
                    .on_hover_text(format!("{w} × {h}"));
            }
        });
        ui.add_space(6.);
        ui.colored_label(AQUA, "VIDEO QUALITY");
        ui.horizontal(|ui| {
            for (quality, name) in [
                (Quality::Compact, "Compact"),
                (Quality::Balanced, "Balanced"),
                (Quality::High, "High"),
            ] {
                ui.selectable_value(&mut self.encoding.quality, quality, name);
            }
        });
        let rate = self.encoding.video_kbps() as f32 / 1000.;
        label(
            ui,
            format!("H.264  ·  {} fps  ·  {rate:.1} Mb/s target", audio::FPS),
        );
        label(ui, format!("Stereo AAC  ·  {AUDIO_KBPS} kb/s"));
        ui.separator();
        if self.duration.is_none() {
            self.duration = match self.pending.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err(anyhow::anyhow!("Could not estimate duration")))
                }
                Err(mpsc::TryRecvError::Empty) => None,
            };
        }
        let ready = match &self.duration {
            None => {
                ui.spinner();
                false
            }
            Some(Err(e)) => {
                ui.colored_label(PEACH, e.to_string());
                false
            }
            Some(Ok(seconds)) => {
                let total = seconds.total.round() as u64;
                let estimated = self.encoding.estimate(*seconds);
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(format!("≈ {estimated}"))
                            .size(22.)
                            .color(LIME)
                            .strong(),
                    );
                    label(
                        ui,
                        format!("  {}:{:02} including outro", total / 60, total % 60),
                    );
                });
                ui.label("Estimate assumes a still or animated outro. Actual size varies with scene detail and motion.");
                true
            }
        };
        ui.add_space(10.);
        ui.horizontal(|ui| {
            if ui.button("Cancel").clicked() {
                return Some(false);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled(
                    ready,
                    Button::new(RichText::new("Choose file…").color(INK)).fill(LIME),
                )
                .clicked()
                .then_some(true)
            })
            .inner
        })
        .inner
    }
}

impl App {
    pub(crate) fn export_dialog(&mut self, ctx: &Context) {
        let Some(mut options) = self.mp4.take() else {
            return;
        };
        let modal = Modal::new(Id::new("mp4-options")).show(ctx, |ui| options.controls(ui));
        if modal.should_close() || modal.inner == Some(false) {
            return;
        }
        if modal.inner == Some(true) {
            let stem = self
                .path
                .as_deref()
                .and_then(Path::file_stem)
                .and_then(|s| s.to_str())
                .unwrap_or("mix");
            let mut dialog = rfd::FileDialog::new()
                .add_filter("MP4", &["mp4"])
                .set_file_name(format!("{stem}.mp4"));
            if let Some(directory) = save_defaults(self.path.as_deref()).0 {
                dialog = dialog.set_directory(directory);
            }
            if let Some(path) = dialog.save_file() {
                let progress = Arc::new(Progress::default());
                self.movie = Some(progress.clone());
                self.job("Rendering MP4", move || {
                    export(&options.song, &path, &progress, options.encoding)?;
                    Ok(Completed::Exported(path))
                });
                return;
            }
        }
        self.mp4 = Some(options);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Uses a GPU and FFmpeg"]
    fn compare_quality_exports() -> Result<()> {
        let mut song = Song {
            order: vec![0],
            ..Song::default()
        };
        song.patterns[0].resize(16, 0, 0);
        song.add_video_layer(0);
        song.video_layers[0].source = LayerSource::Plasma;
        song.add_video_layer(1);
        let seconds = audio::movie_duration(&song)?;
        let dir = tempfile::tempdir()?;
        let mut previous = 0;
        for quality in [Quality::Compact, Quality::Balanced, Quality::High] {
            let config = Encoding {
                size: OutputSize::Hd,
                quality,
            };
            let path = dir.path().join("demo.mp4");
            export(&song, &path, &Progress::default(), config)?;
            let bytes = path.metadata()?.len();
            println!(
                "{} kbps: estimate {}, actual {:.2} MB",
                config.video_kbps(),
                config.estimate(seconds),
                bytes as f64 / 1e6
            );
            assert!(bytes > previous);
            previous = bytes;
        }
        Ok(())
    }

    #[test]
    #[ignore = "Opens the default audio device"]
    fn cancel_before_choosing_file() {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        app.file("MP4");
        assert!(app.mp4.is_some() && app.job.is_none());
        let _ = ctx.run(Default::default(), |ctx| app.draw(ctx));
        let input = RawInput {
            events: vec![Event::Key {
                key: Key::Escape,
                physical_key: Some(Key::Escape),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| app.draw(ctx));
        assert!(app.mp4.is_none() && app.job.is_none() && app.movie.is_none());
    }

    #[test]
    fn estimate_uses_encoder_rate_audio_and_duration() {
        let mut preset = Encoding::new(OutputSize::FullHd);
        assert_eq!(
            preset.estimate(audio::MovieDuration {
                arrangement: 60.,
                total: 60.
            }),
            "91.4 MB"
        );
        assert_eq!(
            preset.estimate(audio::MovieDuration {
                arrangement: 50.,
                total: 60.
            }),
            "76.4 MB – 91.4 MB"
        );
        preset.quality = Quality::Compact;
        assert_eq!(
            preset.estimate(audio::MovieDuration {
                arrangement: 60.,
                total: 60.
            }),
            "23.9 MB"
        );
        preset.size = OutputSize::Uhd;
        preset.quality = Quality::Balanced;
        assert_eq!(
            preset.estimate(audio::MovieDuration {
                arrangement: 600.,
                total: 600.
            }),
            "1.89 GB"
        );
    }
}
