use super::*;
use library::video;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub(super) enum OutputSize {
    Hd,
    #[default]
    FullHd,
    Qhd,
    Uhd,
}

impl OutputSize {
    pub const ALL: [Self; 4] = [Self::Hd, Self::FullHd, Self::Qhd, Self::Uhd];

    pub fn dimensions(self) -> [u32; 2] {
        match self {
            Self::Hd => [1280, 720],
            Self::FullHd => [1920, 1080],
            Self::Qhd => [2560, 1440],
            Self::Uhd => [3840, 2160],
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(default)]
pub(super) struct Settings {
    pub import: VideoResolution,
    pub output: OutputSize,
    pub fullscreen: Option<OutputSize>,
}

impl Settings {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        if !path.try_exists()? {
            return Ok(Self::default());
        }
        Ok(serde_json::from_slice(&std::fs::read(path)?)?)
    }

    pub fn save(self, path: &Path) -> anyhow::Result<()> {
        let dir = path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(&mut file, &self)?;
        file.persist(path)?;
        Ok(())
    }
}

pub(super) fn import_options(ui: &mut Ui, current: &mut VideoResolution) {
    ui.horizontal_wrapped(|ui| {
        label(ui, "Import");
        for size in [
            VideoResolution::Compact,
            VideoResolution::Standard,
            VideoResolution::Hd,
            VideoResolution::FullHd,
        ] {
            let [w, h] = size.size();
            ui.selectable_value(current, size, format!("{h}p"))
                .on_hover_text(format!("{w} × {h} · Next clip"));
        }
    });
    let count = video::frame_limit(*current);
    let seconds = count as f32 / video::FPS as f32;
    let mib = (current.frame_bytes() * count).div_ceil(1024 * 1024);
    ui.label(
        RichText::new(format!(
            "Up to {seconds:.1}s · {mib} MiB per clip · 512 MiB per project"
        ))
        .color(MUTED)
        .small(),
    );
}

impl App {
    pub(super) fn settings_dialog(&mut self, ctx: &Context) {
        let modal = Modal::new(Id::new("settings")).show(ctx, |ui| {
            ui.set_width(420.);
            ui.heading("Settings");
            ui.add_space(10.);
            ui.colored_label(AQUA, "FULLSCREEN  ·  Cmd/Ctrl+F");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.settings.fullscreen, None, "Native");
                for size in OutputSize::ALL {
                    let [w, h] = size.dimensions();
                    let name = if h == 2160 {
                        "4K".into()
                    } else {
                        format!("{h}p")
                    };
                    ui.selectable_value(&mut self.settings.fullscreen, Some(size), name)
                        .on_hover_text(format!("{w} × {h}"));
                }
            });
            label(
                ui,
                self.settings.fullscreen.map_or_else(
                    || "Use display resolution".to_string(),
                    |size| {
                        let [w, h] = size.dimensions();
                        format!("{w} × {h}  ·  Fit to display")
                    },
                ),
            );
            ui.separator();
            ui.colored_label(AQUA, "MP4 EXPORT");
            ui.horizontal(|ui| {
                for size in OutputSize::ALL {
                    let [w, h] = size.dimensions();
                    let name = if h == 2160 {
                        "4K".into()
                    } else {
                        format!("{h}p")
                    };
                    ui.selectable_value(&mut self.settings.output, size, name)
                        .on_hover_text(format!("{w} × {h}"));
                }
            });
            let [w, h] = self.settings.output.dimensions();
            label(ui, format!("{w} × {h}  ·  {} fps  ·  H.264", audio::FPS));
            ui.separator();
            ui.colored_label(AQUA, "VIDEO CLIPS");
            import_options(ui, &mut self.settings.import);
            ui.label("Applies to new imports. Existing clips keep their resolution.");
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Restore defaults").clicked() {
                    self.settings = Settings::default();
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if accent(ui, "Done") {
                        self.settings_open = false;
                    }
                });
            });
        });
        if modal.should_close() {
            self.settings_open = false;
        }
    }

    pub(super) fn save_settings(&mut self) {
        if let Some(path) = self.session_settings_path()
            && let Err(e) = self.settings.save(&path)
        {
            self.status = format!("Cannot save settings · {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_round_trip_and_gpu_rows_align() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.json");
        assert_eq!(Settings::load(&path)?.output.dimensions(), [1920, 1080]);
        for output in OutputSize::ALL {
            let [w, h] = output.dimensions();
            assert_eq!(w * 9, h * 16);
            assert_eq!(w * 4 % wgpu::COPY_BYTES_PER_ROW_ALIGNMENT, 0);
            let settings = Settings {
                fullscreen: Some(output),
                import: VideoResolution::FullHd,
                output,
            };
            settings.save(&path)?;
            assert_eq!(Settings::load(&path)?, settings);
        }
        Ok(())
    }
}
