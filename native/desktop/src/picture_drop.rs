use super::*;

#[cfg(target_os = "macos")]
fn pointer(ctx: &Context, frame: &eframe::Frame) -> Option<Pos2> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    unsafe extern "C" {
        fn chasm_drop_position(view: *mut std::ffi::c_void, x: &mut f32, y: &mut f32) -> bool;
    }
    let RawWindowHandle::AppKit(handle) = frame.window_handle().ok()?.as_raw() else {
        return None;
    };
    let mut p = Pos2::ZERO;
    // The view belongs to this frame. Only query it synchronously on the UI thread.
    unsafe { chasm_drop_position(handle.ns_view.as_ptr(), &mut p.x, &mut p.y) }
        .then(|| p / ctx.zoom_factor())
}

#[cfg(not(target_os = "macos"))]
fn pointer(ctx: &Context, _: &eframe::Frame) -> Option<Pos2> {
    ctx.pointer_hover_pos()
}

fn supported(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["png", "jpg", "jpeg"]
                .iter()
                .any(|e| ext.eq_ignore_ascii_case(e))
        })
}

#[derive(Default)]
pub(super) struct Target {
    pointer: Option<Pos2>,
    hit: Option<(usize, Rect)>,
}

impl Target {
    pub(super) fn read(ctx: &Context, frame: &eframe::Frame) -> Self {
        let dragging = ctx.input(|i| !i.raw.dropped_files.is_empty() ||
            matches!(i.raw.hovered_files.as_slice(), [f] if f.path.as_deref().is_some_and(supported)));
        if !dragging {
            return Self::default();
        }
        ctx.request_repaint_after(Duration::from_millis(16));
        Self {
            pointer: pointer(ctx, frame),
            hit: None,
        }
    }

    pub(super) fn track(&mut self, ui: &Ui, ch: usize, rect: Rect) {
        let Some(pos) = self.pointer else { return };
        let visible = rect.intersect(ui.clip_rect());
        if visible.is_positive()
            && visible.contains(pos)
            && ui
                .ctx()
                .layer_id_at(pos)
                .is_none_or(|layer| layer == ui.layer_id())
        {
            self.hit = Some((ch, visible));
        }
    }
}

impl App {
    pub(super) fn finish_picture_drop(&mut self, ctx: &Context) {
        if !matches!(self.view, View::Pattern | View::Mixer | View::Visuals)
            || self.presentation.is_some()
            || self.settings_open
            || self.confirm.is_some()
            || self.mp4.is_some()
        {
            return;
        }
        let target = self.picture_drop.hit;
        let drop = ctx.input(|i| match i.raw.dropped_files.as_slice() {
            [] => None,
            [file] => Some(file.path.clone()),
            _ => Some(None),
        });
        if let Some(path) = drop {
            match (path, target) {
                (Some(path), Some((ch, _))) if supported(&path) => self.load_picture(ctx, ch, path),
                (Some(path), None) if supported(&path) => {
                    self.status = "Drop the picture on a track column or mixer row".into()
                }
                _ => self.status = "Drop one PNG or JPEG on a track".into(),
            }
        } else if let Some((ch, rect)) = target {
            let paint = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("picture target")));
            paint.rect_filled(rect, 3., LIME.gamma_multiply(0.13));
            paint.rect_stroke(rect, 3., Stroke::new(2_f32, LIME), StrokeKind::Inside);
            let badge = Rect::from_center_size(rect.center(), vec2(106., 21.));
            let paint = paint.with_clip_rect(rect);
            paint.rect_filled(badge, 3., LIME);
            paint.text(
                rect.center(),
                Align2::CENTER_CENTER,
                format!("Picture → {ch:02X}"),
                FontId::monospace(13.),
                Color32::BLACK,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_visible_tracks_accept_pictures() {
        assert!(supported(Path::new("cover.JpEg")));
        assert!(!supported(Path::new("cover.jpg.wav")));
        let ctx = Context::default();
        let _ = ctx.run(RawInput::default(), |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                ui.set_clip_rect(Rect::from_min_max(pos2(40., 20.), pos2(220., 160.)));
                for (x, y, expected) in [
                    (12., 50., None),
                    (60., 50., Some(0)),
                    (135., 50., Some(1)),
                    (135., 170., None),
                ] {
                    let mut target = Target {
                        pointer: Some(pos2(x, y)),
                        hit: None,
                    };
                    for ch in 0..2 {
                        target.track(
                            ui,
                            ch,
                            Rect::from_min_size(pos2(100. * ch as f32, 0.), vec2(100., 300.)),
                        );
                    }
                    assert_eq!(target.hit.map(|(ch, _)| ch), expected);
                }
            });
        });
    }

    #[test]
    #[ignore = "Opens the default audio device"]
    fn drop_on_editor_and_mixer_tracks() {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        app.song.tracks[2].name = "TARGET".into();
        let before = serde_json::to_value(&app.song).unwrap();
        for view in [View::Pattern, View::Mixer, View::Visuals] {
            app.view = view;
            let render = |app: &mut App, pointer: Option<Pos2>| {
                let input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 860.))),
                    dropped_files: pointer
                        .map(|_| DroppedFile {
                            path: Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Chasm.png")),
                            ..Default::default()
                        })
                        .into_iter()
                        .collect(),
                    ..Default::default()
                };
                ctx.run(input, |ctx| {
                    app.picture_drop = Target { pointer, hit: None };
                    CentralPanel::default().show(ctx, |ui| match view {
                        View::Pattern => app.grid(ui),
                        View::Mixer => app.mixer(ui),
                        _ => app.stage(ui),
                    });
                    app.finish_picture_drop(ctx);
                })
            };
            let pos = render(&mut app, None)
                .shapes
                .into_iter()
                .find_map(|s| match s.shape {
                    Shape::Text(t) if t.galley.text().contains("TARGET") => {
                        Some(t.pos + vec2(4., 6.))
                    }
                    _ => None,
                })
                .unwrap();
            render(&mut app, Some(pos));
            assert_eq!(app.picture_drop.hit.map(|(ch, _)| ch), Some(2));
            for _ in 0..500 {
                app.poll_picture();
                if app.song.tracks[2].picture.is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(app.song.tracks[2].picture.is_some(), "{}", app.status);
            assert!(
                app.song
                    .video_layers
                    .iter()
                    .any(|l| l.track == 2 && l.source == LayerSource::Picture)
            );
            assert_eq!(
                serde_json::to_value(&app.song.instruments).unwrap(),
                before["instruments"]
            );
            assert_eq!(
                serde_json::to_value(&app.song.patterns).unwrap(),
                before["patterns"]
            );
            app.undo();
            assert_eq!(serde_json::to_value(&app.song).unwrap(), before);
        }
    }
}
