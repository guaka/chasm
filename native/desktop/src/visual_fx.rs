use super::*;
use egui::epaint::shape_transform::adjust_colors;
use egui::layers::ShapeIdx;

#[derive(Default)]
pub(super) struct Motion {
    last: Option<(f64, Box<[f32; 256]>)>,
}

impl Motion {
    pub(super) fn smooth(&mut self, time: f64, wave: &mut [f32; 256]) {
        // Sweep in both directions to soften short spikes without shifting peaks.
        for i in 1..wave.len() {
            wave[i] += 0.81 * (wave[i - 1] - wave[i]);
        }
        for i in (0..wave.len() - 1).rev() {
            wave[i] += 0.81 * (wave[i + 1] - wave[i]);
        }
        let (last, previous) = self.last.get_or_insert_with(|| (time, Box::new(*wave)));
        let follow = 1. - (-32. * (time - *last).max(0.) as f32).exp();
        for (sample, old) in wave.iter_mut().zip(previous.iter_mut()) {
            *old += (*sample - *old) * follow;
            *sample = *old;
        }
        *last = time;
    }
}

// One feathered strip per curve. A continuous alpha falloff avoids stacking
// hard-edged strokes, and the longer lower edge gives terrain a hazy slope.
pub(super) fn ribbon(p: &Painter, path: Vec<Pos2>, color: Color32, radius: f32, terrain: bool) {
    strip(p, path, color, radius, terrain, |_| 1.);
}

pub(super) fn orbit(p: &Painter, path: Vec<Pos2>, color: Color32, radius: f32) {
    strip(p, path, color, radius, false, |u| {
        0.54 - 0.31 * (u * std::f32::consts::TAU).sin()
    });
}

fn strip(
    p: &Painter,
    path: Vec<Pos2>,
    color: Color32,
    radius: f32,
    terrain: bool,
    intensity: impl Fn(f32) -> f32,
) {
    let n = path.len();
    if n < 2 {
        return;
    }
    let closed = n > 3 && path[0].distance_sq(path[n - 1]) < 0.001;
    let mut mesh = Mesh::default();
    mesh.reserve_vertices(n * 5);
    mesh.reserve_triangles((n - 1) * 8);
    let colors = [
        Color32::TRANSPARENT,
        color.gamma_multiply(0.25),
        color.gamma_multiply(0.76),
        color.gamma_multiply(0.25),
        Color32::TRANSPARENT,
    ];
    let widths = if terrain {
        [-0.38, -0.10, 0., 0.62, 1.8]
    } else {
        [-1., -0.35, 0., 0.35, 1.]
    };
    for (i, &point) in path.iter().enumerate() {
        let before = if closed && i == 0 {
            n - 2
        } else {
            i.saturating_sub(1)
        };
        let after = if closed && i + 1 == n {
            1
        } else {
            (i + 1).min(n - 1)
        };
        let axis = if terrain {
            Vec2::Y
        } else {
            (path[after] - path[before]).normalized().rot90()
        };
        let taper = if closed || terrain {
            1.
        } else {
            (i.min(n - 1 - i) as f32 / 5.).min(1.)
        };
        let gain = intensity(i as f32 / (n - 1) as f32);
        for (offset, tint) in widths.into_iter().zip(colors) {
            mesh.colored_vertex(
                point + axis * (radius * offset * taper),
                tint.gamma_multiply(gain),
            );
        }
        if i > 0 {
            for j in 0..4 {
                let a = (i as u32 - 1) * 5 + j;
                mesh.add_triangle(a, a + 1, a + 5);
                mesh.add_triangle(a + 1, a + 6, a + 5);
            }
        }
    }
    p.add(Shape::mesh(mesh));
}

pub(super) fn active(grade: ColorGrade) -> bool {
    grade.gradient || (grade.filter != VisualFilter::Off && grade.mix > 0.)
}

// A shared hue ties a scene together. Alternate the direction around the
// wheel to keep adjacent layers distinct, even with the same shadow color.
pub(super) fn palette(hue: f32, colors: u8, reverse: bool, rng: &mut fastrand::Rng) -> ColorGrade {
    let direction = if reverse { -1. } else { 1. };
    let span = direction * (0.43 + 0.31 * rng.f32());
    let rgb = |offset: f32, s: f32, v: f32| {
        egui::ecolor::rgb_from_hsv(((hue + offset * span).rem_euclid(1.), s, v))
            .map(|x| (255. * x).round() as u8)
    };
    ColorGrade {
        gradient: true,
        colors,
        stops: [rgb(0., 0.88, 0.22), rgb(1., 0.28 + 0.35 * rng.f32(), 1.)],
        midtones: [rgb(0.28, 0.88, 0.86), rgb(0.73, 0.84, 1.)],
        ..Default::default()
    }
}

fn ramp(grade: &ColorGrade, value: u8) -> [u8; 3] {
    let [shadow, light] = grade.stops;
    let [first, second] = grade.midtones;
    let (lo, hi, w, width) = match grade.colors {
        3 if value < 128 => (shadow, first, value, 128),
        3 => (first, light, value - 128, 127),
        4 if value < 85 => (shadow, first, value, 85),
        4 if value < 170 => (first, second, value - 85, 85),
        4 => (second, light, value - 170, 85),
        _ => (shadow, light, value, 255),
    };
    let w = u32::from(w);
    std::array::from_fn(|i| {
        ((u32::from(lo[i]) * (width - w) + u32::from(hi[i]) * w + width / 2) / width) as u8
    })
}

fn luma([r, g, b]: [u8; 3]) -> u8 {
    ((54 * u32::from(r) + 183 * u32::from(g) + 19 * u32::from(b) + 128) >> 8) as u8
}

// A graded opaque video frame has only 256 possible outputs. Sample the
// gradient and filter once per brightness level, even for HD clips.
pub(super) fn grade_frame(pixels: &mut [Color32], grade: ColorGrade) {
    if !grade.gradient {
        for pixel in pixels {
            recolor(pixel, grade);
        }
        return;
    }
    let table: [Color32; 256] = std::array::from_fn(|level| {
        let mut color = Color32::from_gray(level as u8);
        recolor(&mut color, grade);
        color
    });
    for pixel in pixels {
        if pixel.a() == 255 {
            *pixel = table[luma([pixel.r(), pixel.g(), pixel.b()]) as usize];
        } else {
            recolor(pixel, grade);
        }
    }
}

// Use unpremultiplied colors for the filter so the same hue survives fading.
fn recolor(pixel: &mut Color32, grade: ColorGrade) {
    apply_color(pixel, grade, false);
}

pub(super) fn pitch_color(note: u8) -> Color32 {
    if note == OFF {
        return Color32::LIGHT_GRAY;
    }
    // A repeating octave of hues, shared between stars and lettering.
    let hue = (0.50 + f32::from(note % 12) / 12.).fract();
    egui::ecolor::Hsva::new(hue, 0.62, 1., 1.).into()
}

pub(super) fn text_color(mut color: Color32, grade: ColorGrade) -> Color32 {
    apply_color(&mut color, grade, true);
    // Keep dark palettes legible over the stage.
    let boost = 155_u8.saturating_sub(luma([color.r(), color.g(), color.b()]));
    Color32::from_rgb(
        color.r().saturating_add(boost),
        color.g().saturating_add(boost),
        color.b().saturating_add(boost),
    )
}

fn apply_color(pixel: &mut Color32, grade: ColorGrade, graphic: bool) {
    if pixel.a() == 0 || *pixel == Color32::PLACEHOLDER {
        return;
    }
    let [r, g, b, a] = pixel.to_srgba_unmultiplied();
    let mut rgb = [r, g, b];
    if grade.gradient {
        // The neon meshes concentrate most of their visible color in the
        // midtones. Stretch that interval for the new multicolor ramps.
        let mut value = luma(rgb);
        if graphic && grade.colors > 2 {
            value = ((i32::from(value) - 145) * 3 / 2 + 128).clamp(0, 255) as u8;
        }
        rgb = ramp(&grade, value);
    }
    let gray = luma(rgb);
    for v in &mut rgb {
        let target = match grade.filter {
            VisualFilter::Off => break,
            VisualFilter::Grayscale => gray,
            VisualFilter::Negative => 255 - *v,
            VisualFilter::Posterize => ((*v as u16 + 42) / 85 * 85) as u8,
            VisualFilter::Solarize => {
                if *v < 128 {
                    *v * 2
                } else {
                    (255 - *v) * 2
                }
            }
        };
        *v = (*v as f32 + grade.mix * (target as f32 - *v as f32)).round() as u8;
    }
    *pixel = Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], a);
}

pub(super) fn controls(ui: &mut Ui, params: &mut VisualParams, remember: &mut bool) {
    let grade = &mut params.grade;
    ui.separator();
    ui.horizontal(|ui| {
        *remember |= ui.checkbox(&mut grade.gradient, "Color range").changed();
        ui.spacing_mut().item_spacing.x = 3.;
        ui.spacing_mut().button_padding.x = 5.;
        for n in 2..=4 {
            if ui
                .selectable_value(&mut grade.colors, n, n.to_string())
                .on_hover_text(format!("{n} colors"))
                .changed()
            {
                grade.gradient = true;
                *remember = true;
            }
        }
    });
    let count = grade.colors.clamp(2, 4) as usize;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.;
        for i in 0..count {
            let (color, title) = if i == 0 {
                (&mut grade.stops[0], "Shadows")
            } else if i == count - 1 {
                (&mut grade.stops[1], "Highlights")
            } else {
                (&mut grade.midtones[i - 1], "Midtones")
            };
            if ui
                .color_edit_button_srgb(color)
                .on_hover_text(title)
                .changed()
            {
                *remember = true;
                grade.gradient = true;
            }
        }
        if ui
            .small_button("Shuffle colors")
            .on_hover_text("New palette only · keep this effect and its motion")
            .clicked()
        {
            let mut rng = fastrand::Rng::new();
            let next = palette(rng.f32(), grade.colors, rng.bool(), &mut rng);
            grade.gradient = true;
            grade.stops = next.stops;
            grade.midtones = next.midtones;
            *remember = true;
        }
    });
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.), Sense::hover());
    let mut mesh = Mesh::default();
    for i in 0..count {
        let u = i as f32 / (count - 1) as f32;
        let x = bar.left() + u * bar.width();
        let [r, g, b] = ramp(grade, (u * 255.).round() as u8);
        let color =
            Color32::from_rgb(r, g, b).gamma_multiply(if grade.gradient { 1. } else { 0.4 });
        mesh.colored_vertex(pos2(x, bar.top()), color);
        mesh.colored_vertex(pos2(x, bar.bottom()), color);
        if i > 0 {
            let k = i as u32 * 2;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k, k + 1);
        }
    }
    ui.painter().add(Shape::mesh(mesh));

    let old = grade.filter;
    ComboBox::from_id_salt("filter")
        .width(134.)
        .selected_text(format!("Filter · {old:?}"))
        .show_ui(ui, |ui| {
            use VisualFilter::*;
            for filter in [Off, Grayscale, Negative, Posterize, Solarize] {
                ui.selectable_value(&mut grade.filter, filter, format!("{filter:?}"));
            }
        });
    *remember |= grade.filter != old;
    let mut amount = |ui: &mut Ui, name, value: &mut f32| {
        let response = ui.add(Slider::new(value, 0.0..=1.).text(name));
        *remember |= response.drag_started() || (response.changed() && !response.dragged());
    };
    if grade.filter != VisualFilter::Off {
        amount(ui, "Filter mix", &mut grade.mix);
    }
    ui.collapsing("Motion effects", |ui| {
        amount(ui, "Beat zoom", &mut params.beat_zoom);
        amount(ui, "Drift", &mut params.drift);
        amount(ui, "Ghost", &mut params.ghost);
    });
}

// A rounded falloff evaluated per fragment keeps even long triangles
// (aurora curtains, scan lines) transparent at the layer boundary.
fn falloff(uv: Vec2) -> f32 {
    let v = uv * 2. - Vec2::splat(1.);
    let edge = v.x.powi(4) + v.y.powi(4);
    let x = ((0.88 - edge) / 0.70).clamp(0., 1.);
    x * x * (3. - 2. * x)
}

pub(super) fn feather_texture(ctx: &Context) -> TextureHandle {
    const N: usize = 192;
    let mut image = ColorImage::new([N, N], Color32::TRANSPARENT);
    for (i, pixel) in image.pixels.iter_mut().enumerate() {
        let uv = (vec2((i % N) as f32, (i / N) as f32) + Vec2::splat(0.5)) / N as f32;
        *pixel = Color32::WHITE.gamma_multiply(falloff(uv));
    }
    ctx.load_texture("Visual layer feather", image, TextureOptions::LINEAR)
}

fn feather(shape: &mut Shape, area: Rect, texture: TextureId) {
    let size = area.size().max(Vec2::splat(0.001));
    match shape {
        Shape::Mesh(mesh) if mesh.texture_id == TextureId::default() => {
            let mesh = std::sync::Arc::make_mut(mesh);
            mesh.texture_id = texture;
            for v in &mut mesh.vertices {
                v.uv = ((v.pos - area.min) / size).to_pos2();
            }
        }
        // Stars and moving highlights are subpixel dots in the preview.
        Shape::Circle(circle) => {
            let fade = falloff((circle.center - area.min) / size);
            circle.fill = circle.fill.gamma_multiply(fade);
            circle.stroke.color = circle.stroke.color.gamma_multiply(fade);
        }
        _ => {}
    }
}

// Scope post-processing to this track's draw calls. Texture pixels are graded
// before upload, leaving the mesh tint and its perspective shading intact.
pub(super) fn begin(p: &Painter, params: VisualParams, video: bool) -> Option<ShapeIdx> {
    (params.ghost > 0. || !video)
        .then(|| p.ctx().graphics_mut(|g| g.entry(p.layer_id()).next_idx()))
}

pub(super) fn finish(
    p: &Painter,
    start: Option<ShapeIdx>,
    params: VisualParams,
    mask: Option<(Rect, TextureId)>,
    offset: Vec2,
) {
    let Some(start) = start else { return };
    p.ctx().graphics_mut(|g| {
        let list = g.entry(p.layer_id());
        let end = list.next_idx();
        for index in start.0..end.0 {
            let mut ghost = None;
            list.mutate_shape(ShapeIdx(index), |entry| {
                if mask.is_some() && active(params.grade) {
                    adjust_colors(&mut entry.shape, move |c| {
                        apply_color(c, params.grade, true)
                    });
                }
                if let Some((area, texture)) = mask {
                    feather(&mut entry.shape, area, texture);
                }
                if params.ghost > 0. {
                    let mut copy = entry.shape.clone();
                    copy.translate(offset);
                    adjust_colors(&mut copy, move |c| {
                        *c = c.gamma_multiply(params.ghost * 0.55)
                    });
                    ghost = Some((entry.clip_rect, copy));
                }
            });
            if let Some((clip, shape)) = ghost {
                list.add(clip, shape);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_softens_spikes_and_duplicate_previews_do_not_advance_it() {
        let mut motion = Motion::default();
        let mut wave = [0.; 256];
        wave[128] = 1.;
        motion.smooth(0., &mut wave);
        assert!(wave[128] < 0.2 && wave[128] > wave[127] && wave[127] > 0.);
        let mut next = [1.; 256];
        motion.smooth(0., &mut next);
        assert_eq!(wave, next);
        for i in 1..=8 {
            next.fill(1.);
            motion.smooth(i as f64 / 60., &mut next);
            if i == 1 {
                assert!((0.3..0.6).contains(&next[128]));
            }
        }
        assert!(next[128] > 0.98);
    }

    #[test]
    fn feathered_loop_closes_with_transparent_edges() {
        let output = Context::default().run(Default::default(), |ctx| {
            let p = ctx.layer_painter(LayerId::background());
            let path = (0..=32)
                .map(|i| {
                    pos2(100., 100.) + Vec2::angled(std::f32::consts::TAU * i as f32 / 32.) * 60.
                })
                .collect();
            ribbon(&p, path, AQUA, 10., false);
        });
        let Shape::Mesh(mesh) = &output.shapes[0].shape else {
            panic!("expected ribbon")
        };
        assert!(mesh.is_valid());
        for row in mesh.vertices.as_chunks::<5>().0 {
            assert_eq!(row[0].color.a(), 0);
            assert!(row[2].color.a() > row[1].color.a());
            assert_eq!(row[4].color.a(), 0);
        }
        for i in 0..5 {
            assert!(mesh.vertices[i].pos.distance(mesh.vertices[160 + i].pos) < 0.001);
        }
    }

    #[test]
    fn video_palette_lookup_matches_individual_pixels() {
        let mut pixels: Vec<_> = (0..=255)
            .map(|i| Color32::from_rgb(i, 255 - i, i / 2))
            .collect();
        pixels.push(Color32::from_rgba_unmultiplied(52, 142, 84, 108));
        let grade = ColorGrade {
            colors: 4,
            gradient: true,
            filter: VisualFilter::Solarize,
            ..Default::default()
        };
        let mut expected = pixels.clone();
        for p in &mut expected {
            recolor(p, grade);
        }
        grade_frame(&mut pixels, grade);
        assert_eq!(pixels, expected);
    }

    #[test]
    fn intermediate_swatches_and_legacy_blend() {
        let mut grade = ColorGrade {
            gradient: true,
            colors: 4,
            ..Default::default()
        };
        for (level, expected) in [
            (0, grade.stops[0]),
            (85, grade.midtones[0]),
            (170, grade.midtones[1]),
            (255, grade.stops[1]),
        ] {
            let mut pixel = Color32::from_gray(level);
            recolor(&mut pixel, grade);
            assert_eq!(pixel.to_array()[..3], expected);
        }
        grade.colors = 3;
        assert_eq!(ramp(&grade, 128), grade.midtones[0]);
        grade.colors = 2;
        for v in 0u8..=255 {
            let w = u32::from(v);
            assert_eq!(
                ramp(&grade, v),
                std::array::from_fn(|i| ((u32::from(grade.stops[0][i]) * (255 - w)
                    + u32::from(grade.stops[1][i]) * w
                    + 127)
                    / 255) as u8)
            );
        }
    }

    #[test]
    fn color_range_and_filters_preserve_alpha() {
        let grade = ColorGrade {
            gradient: true,
            ..Default::default()
        };
        for (mut pixel, expected) in [
            (Color32::BLACK, grade.stops[0]),
            (Color32::WHITE, grade.stops[1]),
        ] {
            recolor(&mut pixel, grade);
            assert_eq!(pixel.to_array()[..3], expected);
        }
        let mut transparent = Color32::TRANSPARENT;
        recolor(&mut transparent, grade);
        assert_eq!(transparent, Color32::TRANSPARENT);
        for filter in [
            VisualFilter::Negative,
            VisualFilter::Grayscale,
            VisualFilter::Solarize,
            VisualFilter::Posterize,
        ] {
            let input = Color32::from_rgba_unmultiplied(55, 112, 220, 125);
            let mut pixel = input;
            recolor(
                &mut pixel,
                ColorGrade {
                    filter,
                    ..Default::default()
                },
            );
            assert_eq!(pixel.a(), input.a());
            assert_ne!(pixel, input);
        }
    }

    #[test]
    fn rounded_layer_falloff_is_smooth_and_transparent_at_all_edges() {
        for i in 0..=100 {
            let t = i as f32 / 100.;
            for v in [vec2(0., t), vec2(1., t), vec2(t, 0.), vec2(t, 1.)] {
                assert_eq!(falloff(v), 0.);
            }
        }
        assert_eq!(falloff(vec2(0.5, 0.5)), 1.);
        let mut last = 0.;
        for i in 0..=100 {
            let f = falloff(vec2(i as f32 / 200., 0.5));
            assert!(f >= last && f - last < 0.08);
            last = f;
        }
    }

    #[test]
    fn grading_and_ghost_are_scoped_to_the_current_layer() {
        let params = VisualParams {
            grade: ColorGrade {
                filter: VisualFilter::Negative,
                ..Default::default()
            },
            ghost: 1.,
            ..Default::default()
        };
        for size in [140., 720.] {
            let output = Context::default().run(Default::default(), |ctx| {
                let p = ctx.layer_painter(LayerId::background());
                p.circle_filled(pos2(10., 10.), 5., Color32::RED);
                let start = begin(&p, params, false);
                p.circle_filled(pos2(size, 10.), 5., Color32::RED);
                finish(
                    &p,
                    start,
                    params,
                    Some((
                        Rect::from_center_size(pos2(size, 10.), vec2(80., 80.)),
                        TextureId::User(3),
                    )),
                    vec2(20., 0.),
                );
                p.circle_filled(pos2(30., 10.), 5., Color32::RED);
            });
            let dots: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|s| {
                    if let Shape::Circle(c) = &s.shape {
                        Some(c)
                    } else {
                        None
                    }
                })
                .collect();
            assert_eq!(dots.len(), 4);
            assert_eq!(dots[0].fill, Color32::RED);
            assert_eq!(dots[1].fill, Color32::from_rgb(0, 255, 255));
            assert_eq!(dots[2].center.x, size + 20.);
            assert!(dots[2].fill.a() < 255);
            assert_eq!(dots[3].fill, Color32::RED);
        }
    }
}
