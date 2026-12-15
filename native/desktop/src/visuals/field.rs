use super::*;

// Store offsets in canvas fractions so previews and fixed-size output agree.
#[derive(Default, Clone, Copy)]
struct Body {
    offset: Vec2,
    velocity: Vec2,
}

#[derive(Clone)]
pub(crate) struct Field {
    zoom: [f32; MAX_TRACKS],
    pan: [f32; MAX_TRACKS],
    pan_start: f32,
    target: Option<(usize, f64, Vec2)>,
    hits: Vec<(usize, Rect)>,
    pub(crate) clicked_track: Option<usize>,
    links: Vec<(usize, usize, f32)>,
    bodies: [Body; MAX_TRACKS],
    time: Option<f64>,
    cursor: Option<Vec2>,
    moved: f64,
    press: Option<(Vec2, f64)>,
    grab: Option<(usize, Vec2)>,
    down: bool,
    dragging: bool,
    drop_at: Option<(usize, Vec2)>,
    bands: [f32; 3],
}

impl Default for Field {
    fn default() -> Self {
        Self {
            zoom: [1.; MAX_TRACKS],
            pan: [0.; MAX_TRACKS],
            pan_start: 0.,
            target: None,
            hits: Vec::new(),
            clicked_track: None,
            links: Vec::new(),
            bodies: [Body::default(); MAX_TRACKS],
            time: None,
            cursor: None,
            moved: 0.,
            press: None,
            grab: None,
            down: false,
            dragging: false,
            drop_at: None,
            bands: [0.; 3],
        }
    }
}

impl App {
    pub(crate) fn commit_visual_drag(&mut self) {
        let Some((track, center)) = self.visuals.field.drop_at.take() else {
            return;
        };
        let Some(index) = self.song.video_layers.iter().position(|l| l.track == track) else {
            return;
        };
        let center = [center.x, center.y];
        if self.song.video_layers[index].center != center || !self.song.video_layers[index].pinned {
            self.remember();
            self.song.video_layers[index].center = center;
            self.song.video_layers[index].pinned = true;
            self.dirty = true;
            self.revision += 1;
        }
        // Transfer displacement into the project exactly once.
        self.visuals.field.bodies[track] = Body::default();
        self.visuals.field.grab = None;
        self.visuals.field.dragging = false;
        self.visuals.field.press = None;
    }
}

impl Stage {
    pub(crate) fn sync_performance(&self, player: &audio::Player) {
        player.set_visual_zoom(&self.field.zoom);
        player.set_visual_pan(&self.field.pan);
    }

    pub(crate) fn reset_zoom(&mut self) {
        self.field.zoom.fill(1.);
        self.field.pan.fill(0.);
        self.field.pan_start = 0.;
        self.field.target = None;
    }

    pub(crate) fn fullscreen_pointer(&mut self, ui: &Ui, viewport: Rect) {
        // Remember the first click's object as it moves or fades between clicks.
        if ui.input(|i| i.pointer.primary_clicked()) {
            self.field.clicked_track = self.field.grab.map(|(track, _)| track).or_else(|| {
                let pos = ui.input(|i| i.pointer.interact_pos())?;
                if !viewport.is_positive() || !viewport.contains(pos) {
                    return None;
                }
                let at = (pos - viewport.min) / viewport.size();
                self.field
                    .hit(at, viewport.size() / viewport.height())
                    .map(|(track, _)| track)
            });
        }
        self.point(ui, viewport);
        let (factor, reset, now) = ui.input(|i| {
            (
                i.zoom_delta() * (i.smooth_scroll_delta.y * 0.0035).exp(),
                i.key_pressed(Key::Num0),
                i.time,
            )
        });
        if reset {
            self.reset_zoom();
            if let Some(at) = self.field.cursor
                && self.field.grab.is_some()
            {
                self.field.press = Some((at, now));
            }
            return;
        }
        let field = &mut self.field;
        // Measure the gesture from pickup, not the animated position of the
        // object. A vertical drag or a camera movement never moves the sound.
        if let Some((track, _)) = field.grab {
            if !field.dragging {
                field.pan_start = field.pan[track];
            } else if let (Some((origin, _)), Some(at)) = (field.press, field.cursor) {
                field.pan[track] = (field.pan_start + 2. * (at.x - origin.x)).clamp(-2., 2.);
            }
        }
        let Some(at) = field.cursor else { return };
        if !factor.is_finite() || factor == 1. {
            return;
        }
        let aspect = viewport.size() / viewport.height().max(1.);
        // Keep a gesture on the same moving object, including inertial scrolling.
        let locked = field.target.filter(|(_, when, origin)| {
            now - when < 0.24 && ((at - *origin) * aspect).length() < 0.08
        });
        let target = field
            .grab
            .map(|(i, _)| i)
            .or_else(|| locked.map(|(i, _, _)| i))
            .or_else(|| field.hit(at, aspect).map(|(i, _)| i));
        if let Some(i) = target {
            field.zoom[i] = (field.zoom[i] * factor).clamp(0.25, 4.);
            field.target = Some((i, now, at));
        }
    }

    pub(crate) fn point(&mut self, ui: &Ui, canvas: Rect) {
        let field = &mut self.field;
        let (now, pos, pressed, down) = ui.input(|i| {
            (
                i.time,
                i.pointer.interact_pos(),
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
            )
        });
        let cursor = pos
            .filter(|p| canvas.contains(*p) && canvas.is_positive())
            .map(|p| (p - canvas.min) / canvas.size());
        if cursor != field.cursor || down {
            field.moved = now;
        }
        let last = field.cursor;
        field.cursor = cursor;
        field.down = down;
        if let Some((track, shift)) = field.grab
            && let Some((origin, _)) = field.press
            && let Some(at) = cursor.or(last)
        {
            field.dragging |= ((at - origin) * canvas.size()).length() >= 4.;
            if field.dragging && !down {
                field.drop_at = Some((track, (at + shift).clamp(Vec2::ZERO, Vec2::splat(1.))));
            }
        }
        if !down && field.drop_at.is_none() {
            field.grab = None;
            field.dragging = false;
        }
        if pressed && let Some(at) = cursor {
            field.dragging = false;
            field.press = Some((at, now));
            field.grab = field.hit(at, canvas.size() / canvas.height().max(1.));
        }
        if cursor.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::None);
            if now - field.moved < 1.5 {
                ui.ctx().request_repaint();
            }
        }
    }

    pub(crate) fn clear_pointer(&mut self) {
        self.field.clicked_track = None;
        self.field.cursor = None;
        self.field.grab = None;
        self.field.down = false;
        self.field.dragging = false;
        self.field.press = None;
    }
}

impl Field {
    fn hit(&self, at: Vec2, aspect: Vec2) -> Option<(usize, Vec2)> {
        self.hits
            .iter()
            .rev()
            .filter(|(_, r)| r.contains(at.to_pos2()))
            .min_by(|(_, a), (_, b)| {
                let distance = |r: &Rect| ((r.center() - at.to_pos2()) * aspect).length_sq();
                distance(a).total_cmp(&distance(b))
            })
            .map(|(i, r)| (*i, r.center().to_vec2() - at))
    }

    pub fn dragging(&self, i: usize) -> bool {
        self.dragging && self.grab.is_some_and(|(track, _)| track == i)
    }

    pub fn begin_frame(&mut self) {
        self.hits.clear();
    }

    pub fn zoomed(&mut self, track: usize, canvas: Rect, area: Rect) -> Rect {
        let area = Rect::from_center_size(area.center(), area.size() * self.zoom[track]);
        let uv = |pos: Pos2| ((pos - canvas.min) / canvas.size().max(Vec2::splat(1.))).to_pos2();
        self.hits
            .push((track, Rect::from_min_max(uv(area.min), uv(area.max))));
        area
    }

    pub fn offset(&self, track: usize) -> Vec2 {
        self.bodies[track].offset
    }

    pub fn advance(
        &mut self,
        rect: Rect,
        song: &Song,
        gains: &[f32; MAX_TRACKS],
        levels: [f32; 3],
        now: f64,
    ) {
        let dt = (now - self.time.replace(now).unwrap_or(now)).clamp(0., 0.08) as f32;
        let aspect = rect.size() / rect.height().max(1.);
        if aspect.min_elem() <= 0. {
            return;
        }
        for (band, value) in self.bands.iter_mut().zip(levels) {
            *band += (value.clamp(0., 1.).sqrt() - *band) * (1. - (-dt * 18.).exp());
        }
        let [bass, mid, _] = self.bands;
        let mut active = Vec::new();
        let mut centers = [Vec2::ZERO; MAX_TRACKS];
        let mut radius = [0.; MAX_TRACKS];
        let mut pinned = [false; MAX_TRACKS];
        for l in &song.video_layers {
            let i = l.track;
            pinned[i] = l.pinned;
            if gains[i] <= 0. || (!GRAPHICS.contains(&l.source) && !self.dragging(i)) {
                continue;
            }
            centers[i] = vec2(l.center[0], l.center[1]);
            radius[i] = l.scale * 0.34;
            active.push(i);
        }
        for (i, b) in self.bodies.iter_mut().enumerate() {
            if radius[i] == 0. {
                *b = Body::default();
            }
        }
        if self.press.is_some_and(|(_, at)| now - at > 0.85) && !self.down {
            self.press = None;
        }
        let steps = (dt * 120.).ceil().max(1.) as usize;
        let h = dt / steps as f32;
        for _ in 0..steps {
            let mut force = [Vec2::ZERO; MAX_TRACKS];
            for (n, &i) in active.iter().enumerate() {
                let pos = centers[i] + self.offset(i);
                for &j in &active[..n] {
                    let delta = (pos - centers[j] - self.offset(j)) * aspect;
                    let dist = delta.length();
                    let axis = if dist < 0.0001 {
                        Vec2::angled((i * 31 + j) as f32 * 2.4)
                    } else {
                        delta / dist
                    };
                    let close = (1. - dist / (radius[i] + radius[j])).max(0.);
                    let push =
                        (axis * (0.65 + 3.25 * bass) + axis.rot90() * (1.7 * mid)) * close * close
                            / aspect;
                    force[i] += push * gains[j];
                    force[j] -= push * gains[i];
                }
                if let Some(cursor) = self.cursor {
                    let delta = (cursor - pos) * aspect;
                    let close = (1. - delta.length() / (radius[i] + 0.15)).max(0.);
                    let strength = if self.down {
                        24.
                    } else {
                        9. * self.visibility(now)
                    };
                    force[i] += delta * strength * close / aspect;
                }
                if let Some((origin, at)) = self.press {
                    let delta = (pos - origin) * aspect;
                    let age = (now - at) as f32;
                    let wave = (1. - (delta.length() - age * 1.25).abs() / 0.16).max(0.);
                    let dir = if delta.length() < 0.001 {
                        Vec2::angled(i as f32 * 2.4)
                    } else {
                        delta.normalized()
                    };
                    force[i] += dir * wave * 10. * (1. - age / 0.85).max(0.) / aspect;
                }
            }
            for &i in &active {
                let b = &mut self.bodies[i];
                if self.dragging
                    && let Some((track, shift)) = self.grab
                    && track == i
                {
                    if let Some(cursor) = self.cursor {
                        b.offset = (cursor + shift).clamp(Vec2::ZERO, Vec2::splat(1.)) - centers[i];
                    }
                    b.velocity = Vec2::ZERO;
                    continue;
                }
                if pinned[i] {
                    *b = Body::default();
                    continue;
                }
                b.velocity += (force[i] - b.offset * 36. - b.velocity * 9.) * h;
                b.offset =
                    (b.offset + b.velocity * h).clamp(-centers[i], Vec2::splat(1.) - centers[i]);
            }
        }
        self.links.clear();
        for (n, &i) in active.iter().enumerate() {
            let a = centers[i] + self.offset(i);
            let mut nearest = None;
            let mut best = 0.65;
            for &j in &active[..n] {
                let b = centers[j] + self.offset(j);
                let d = ((a - b) * aspect).length();
                if d < best && d > 0.012 {
                    nearest = Some((j, gains[j]));
                    best = d;
                }
            }
            if let Some((b, gain)) = nearest {
                self.links
                    .push((i, b, gains[i] * gain * (1. - best / 0.65)));
            }
        }
    }

    fn visibility(&self, now: f64) -> f32 {
        (1. - ((now - self.moved) as f32 - 0.8) * 2.).clamp(0., 1.)
    }

    pub fn paint(&self, p: &Painter, r: Rect, beats: f32, now: f64) {
        let s = r.height().min(r.width());
        let [_, mid, high] = self.bands;
        let mut centers = [Vec2::ZERO; MAX_TRACKS];
        for &(track, area) in &self.hits {
            centers[track] = area.center().to_vec2();
        }
        for &(i, j, alpha) in &self.links {
            let (from, to) = (centers[i], centers[j]);
            let a = r.lerp_inside(from);
            let b = r.lerp_inside(to);
            let bend =
                (b - a).rot90() * (0.14 + mid * 0.44) * (now as f32 * 1.7 + from.x * 9.).sin();
            let path: Vec<_> = (0..=24)
                .map(|i| {
                    let u = i as f32 / 24.;
                    a.lerp(b, u) + bend * (4. * u * (1. - u))
                })
                .collect();
            let light = AQUA.gamma_multiply(alpha * (0.15 + high * 0.82));
            light::comet(
                p,
                &path,
                beats * 0.5 + from.y,
                s * (0.018 + high * 0.05),
                light,
            );
            visual_fx::ribbon(p, path, light, s * 0.009, false);
        }
        let ring = |pos: Vec2, radius: f32, alpha: f32| {
            let path = (0..=72)
                .map(|i| r.lerp_inside(pos) + Vec2::angled(i as f32 * TAU / 72.) * radius * s)
                .collect();
            visual_fx::ribbon(p, path, AQUA.gamma_multiply(alpha), s * 0.009, false);
        };
        if let Some((pos, start)) = self.press {
            let age = (now - start) as f32;
            if age < 0.85 {
                ring(pos, 0.02 + age * 1.25, (1. - age / 0.85).powi(2));
            }
        }
        if let Some(pos) = self.cursor {
            let alpha = self.visibility(now);
            let at = r.lerp_inside(pos);
            let radius = if self.down { 0.068 } else { 0.105 };
            ring(pos, radius, alpha * 0.65);
            light::flare(p, at, s * radius, AQUA.gamma_multiply(alpha * 0.48));
            p.circle_filled(
                at,
                (s * 0.004).max(2.),
                Color32::WHITE.gamma_multiply(alpha),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn canvas() -> Rect {
        Rect::from_min_size(pos2(0., 0.), vec2(1280., 720.))
    }

    #[test]
    fn bands_drive_separation_and_rotation_only_on_active_graphics() {
        let mut song = Song::blank();
        song.add_video_layer(0);
        song.add_video_layer(1);
        let simulate = |levels| {
            let mut field = Field::default();
            for frame in 0..15 {
                field.advance(
                    canvas(),
                    &song,
                    &[1.; MAX_TRACKS],
                    levels,
                    frame as f64 / 60.,
                );
            }
            field
        };
        let quiet = simulate([0.; 3]);
        let bass = simulate([1., 0., 0.]);
        let mut mid = simulate([0., 1., 0.]);
        assert!(bass.offset(0).length() > quiet.offset(0).length());
        assert!(mid.offset(0).normalized().dot(quiet.offset(0).normalized()) < 0.98);
        assert_eq!(bass.links.len(), 1);
        mid.advance(canvas(), &song, &[0.; MAX_TRACKS], [1.; 3], 0.3);
        assert!(mid.links.is_empty());
        assert_eq!(mid.offset(0), Vec2::ZERO);
    }

    #[test]
    fn fullscreen_zoom_changes_only_the_hovered_layer() {
        let ctx = Context::default();
        let mut stage = Stage::default();
        let view = Rect::from_min_size(pos2(0., 100.), vec2(640., 360.));
        let output = Rect::from_min_size(Pos2::ZERO, vec2(3840., 2160.));
        let left = Rect::from_center_size(output.lerp_inside(vec2(0.3, 0.5)), output.size() * 0.7);
        let right = Rect::from_center_size(output.lerp_inside(vec2(0.7, 0.5)), output.size() * 0.7);
        stage.field.zoomed(0, output, left);
        stage.field.zoomed(1, output, right);
        let mut frame = |pos, event| {
            let _ = ctx.run(
                RawInput {
                    events: vec![Event::PointerMoved(pos), event],
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| stage.fullscreen_pointer(ui, view));
                },
            );
            [stage.field.zoom[0], stage.field.zoom[1]]
        };
        assert_eq!(frame(pos2(100., 50.), Event::Zoom(2.)), [1., 1.]);
        assert_eq!(
            frame(view.lerp_inside(vec2(0.43, 0.5)), Event::Zoom(2.)),
            [2., 1.]
        );
        let scales = frame(
            view.lerp_inside(vec2(0.7, 0.5)),
            Event::MouseWheel {
                unit: MouseWheelUnit::Point,
                delta: vec2(0., 6.),
                modifiers: Default::default(),
            },
        );
        assert_eq!(scales[0], 2.);
        assert!(scales[1] > 1.);
        assert_eq!(stage.field.zoomed(0, output, left).center(), left.center());
        stage.reset_zoom();
        assert_eq!(stage.field.zoomed(0, output, left), left);
        assert_eq!(stage.field.zoomed(1, output, right), right);
    }

    #[test]
    #[ignore = "Opens the default audio device"]
    fn drag_commits_once_and_survives_project_reload() -> anyhow::Result<()> {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        app.replace(Song::blank(), None);
        app.song.add_video_layer(0);
        let bounds = canvas();
        app.visuals.field.zoomed(0, bounds, bounds);
        for (i, pos) in [pos2(640., 360.), pos2(928., 270.), pos2(960., 270.)]
            .into_iter()
            .enumerate()
        {
            let mut events = vec![Event::PointerMoved(pos)];
            if i != 1 {
                events.push(Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: i == 0,
                    modifiers: Default::default(),
                });
            }
            let _ = ctx.run(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default()
                        .show(ctx, |ui| app.visuals.fullscreen_pointer(ui, bounds));
                },
            );
            app.commit_visual_drag();
        }
        assert_eq!(app.visuals.field.pan[0], 0.5);
        assert_eq!(app.visuals.field.pan[1], 0.);
        app.visuals.reset_zoom();
        assert_eq!(app.visuals.field.pan[0], 0.);
        assert!(app.dirty);
        assert_eq!(app.undo.len(), 1);
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("drag.json");
        library::save(&path, &app.song)?;
        let saved = library::load(&path)?;
        assert_eq!(saved.video_layers[0].center, [0.75, 0.375]);
        assert!(saved.video_layers[0].pinned);
        app.undo();
        assert_eq!(app.song.video_layers[0].center, [0.5; 2]);
        assert!(!app.song.video_layers[0].pinned);
        Ok(())
    }

    #[test]
    fn dragging_in_a_letterboxed_view_keeps_the_drop_point() {
        let mut song = Song::blank();
        song.add_video_layer(0);
        let mut stage = Stage::default();
        let ctx = Context::default();
        let bounds = Rect::from_min_size(pos2(20., 100.), vec2(640., 360.));
        let input = |stage: &mut Stage, pos: Pos2, pressed: bool, time: f64| {
            let events = vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ];
            let _ = ctx.run(
                RawInput {
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| stage.point(ui, bounds));
                },
            );
        };
        input(&mut stage, pos2(320., 50.), false, 0.);
        assert!(stage.field.cursor.is_none());
        stage.field.zoomed(0, canvas(), canvas());
        input(&mut stage, bounds.center(), true, 0.1);
        assert_eq!(stage.field.cursor, Some(vec2(0.5, 0.5)));
        let f = &mut stage.field;
        f.advance(canvas(), &song, &[1.; MAX_TRACKS], [0.; 3], 0.1);
        assert_eq!(f.grab.unwrap().0, 0);
        let _ = ctx.run(
            RawInput {
                time: Some(0.11),
                events: vec![Event::PointerMoved(bounds.lerp_inside(vec2(0.8, 0.5)))],
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| stage.point(ui, bounds));
            },
        );
        let f = &mut stage.field;
        assert!(f.dragging);
        for n in 1..=15 {
            f.advance(
                canvas(),
                &song,
                &[1.; MAX_TRACKS],
                [0.; 3],
                0.1 + n as f64 / 30.,
            );
        }
        assert!(f.offset(0).x > 0.25);
        f.advance(canvas(), &song, &[0.; MAX_TRACKS], [0.; 3], 0.605);
        input(&mut stage, bounds.lerp_inside(vec2(0.8, 0.5)), false, 0.61);
        let (track, center) = stage.field.drop_at.take().unwrap();
        assert_eq!(track, 0);
        song.video_layers[0].center = [center.x, center.y];
        song.video_layers[0].pinned = true;
        song.add_video_layer(1);
        song.video_layers[1].center = [0.78, 0.5];
        stage.clear_pointer();
        stage.field.bodies[track] = Body::default();
        for n in 1..=80 {
            stage.field.advance(
                canvas(),
                &song,
                &[1.; MAX_TRACKS],
                [0.; 3],
                0.61 + n as f64 / 30.,
            );
        }
        assert!(stage.field.offset(0).length() < 0.001);
        assert_eq!(song.video_layers[0].center, [0.8, 0.5]);
    }
}
