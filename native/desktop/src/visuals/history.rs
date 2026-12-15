//! Previous-frame texture shared by all recursive layers. Only the stage is
//! captured. History stays on the GPU between frames.
use super::*;

pub(super) const MODES: [LayerSource; 8] = [
    LayerSource::Mirror,
    LayerSource::Feedback,
    LayerSource::Datamosh,
    LayerSource::Melt,
    LayerSource::SlitScan,
    LayerSource::PacketLoss,
    LayerSource::BlackHole,
    LayerSource::Wormhole,
];
use eframe::{
    egui_glow,
    glow::{self, HasContext},
};
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Frames {
    image: Option<TextureHandle>,
    last: Option<f64>,
    pub movie: bool,
    idle: Option<f64>,
    requested: bool,
}

impl Frames {
    pub fn begin(&mut self) {
        self.requested = false;
    }

    pub fn sample(&mut self, time: f64) -> Option<(TextureId, bool, f32)> {
        self.requested = true;
        let dt = (time - self.last?) as f32;
        if !(0.0..0.35).contains(&dt) {
            return None;
        }
        Some((
            self.image.as_ref()?.id(),
            !self.movie,
            (dt * 30.).clamp(0.10, 3.),
        ))
    }

    pub fn movie_target(&self) -> Option<TextureId> {
        self.last
            .and_then(|_| self.image.as_ref().map(TextureHandle::id))
    }

    pub fn capture(&mut self, p: &Painter, rect: Rect, time: f64) {
        if !self.requested || !rect.is_positive() {
            self.last = None;
            // Keep storage across short drum rests, without replaying stale pixels.
            if time - *self.idle.get_or_insert(time) > 1. {
                self.image = None;
            }
            return;
        }
        self.idle = None;
        let size = (rect.size() * p.ctx().pixels_per_point()).round();
        let size = [size.x as usize, size.y as usize];
        if size.contains(&0)
            || size
                .iter()
                .any(|&v| v > p.ctx().input(|i| i.max_texture_side))
        {
            self.last = None;
            self.image = None;
            return;
        }
        if self.image.as_ref().is_none_or(|image| image.size() != size) {
            self.image = Some(p.ctx().load_texture(
                "Chasm stage memory",
                ColorImage::new(size, Color32::BLACK),
                TextureOptions::LINEAR,
            ));
        }
        self.last = Some(time);
        // The movie renderer records its GPU copy after the render pass.
        if self.movie {
            return;
        }
        let id = self.image.as_ref().unwrap().id();
        p.add(PaintCallback {
            rect,
            callback: Arc::new(egui_glow::CallbackFn::new(move |info, painter| {
                let Some(texture) = painter.texture(id) else {
                    return;
                };
                let gl = painter.gl();
                let v = info.viewport_in_pixels();
                let clip = info.clip_rect_in_pixels();
                let x = v.left_px.max(clip.left_px);
                let y = v.from_bottom_px.max(clip.from_bottom_px);
                let right = (v.left_px + size[0] as i32).min(clip.left_px + clip.width_px);
                let top =
                    (v.from_bottom_px + size[1] as i32).min(clip.from_bottom_px + clip.height_px);
                if right <= x || top <= y {
                    return;
                }
                // SAFETY: this callback runs on egui's GL thread after all draws
                // sampling this texture. The copy is clipped to its allocated size.
                unsafe {
                    gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                    gl.copy_tex_sub_image_2d(
                        glow::TEXTURE_2D,
                        0,
                        x - v.left_px,
                        y - v.from_bottom_px,
                        x,
                        y,
                        right - x,
                        top - y,
                    );
                    gl.bind_texture(glow::TEXTURE_2D, None);
                }
            })),
        });
    }
}

// Both backends use the same GPU texture shader. Interpolate the feedback
// field across a continuous grid, or split it into independent motion blocks.
pub(super) fn warp(
    p: &Painter,
    (area, stage): (Rect, Rect),
    frame: (TextureId, bool, f32),
    mode: LayerSource,
    params: VisualParams,
    clock: (f32, f32),
    energy: f32,
) {
    let (id, flip, dt) = frame;
    let (t, beats) = clock;
    if mode == LayerSource::Mirror {
        mirror::reflect(p, area, stage, (id, flip), params, t, energy);
        return;
    }
    use LayerSource::*;
    let mut mesh = Mesh::with_texture(id);
    let (columns, rows) = match mode {
        Datamosh => {
            let n = (12. + params.shape * 26.).round() as usize;
            (n, n * 2 / 3)
        }
        PacketLoss => (32, 22),
        Melt => (96, 12),
        SlitScan => (28, 60),
        BlackHole | Wormhole => (84, 54),
        _ => (40, 26),
    };
    let decay = match mode {
        BlackHole | Wormhole => 0.88_f32,
        Melt | SlitScan | PacketLoss => 0.87 + 0.063 * params.detail,
        _ => 0.79 + 0.096 * params.detail,
    }
    .powf(dt);
    let aspect = area.width() / area.height().max(1.);
    let rotation = egui::emath::Rot2::from_angle(
        dt * (0.012 + 0.036 * energy) * params.shape * (t * 0.52).cos(),
    );
    let stretch = 1. + dt * (0.009 + 0.017 * params.shape + energy * 0.02);
    for y in 0..rows {
        for x in 0..columns {
            let hash = (x as u32 / 3).wrapping_mul(741103597)
                ^ (y as u32).wrapping_mul(1597334677)
                ^ ((beats * 3.).floor() as u32).wrapping_mul(3812015801);
            let noise = (hash ^ (hash >> 15)).wrapping_mul(2246822519);
            let roll = (noise & 255) as f32 / 255.;
            let slide = vec2(
                ((noise >> 8) & 255) as f32 / 127.5 - 1.,
                ((noise >> 16) & 255) as f32 / 520. - 0.25,
            );
            let a = mesh.vertices.len() as u32;
            for (dx, dy) in [(0, 0), (1, 0), (1, 1), (0, 1)] {
                let uv = vec2(
                    (x + dx) as f32 / columns as f32,
                    (y + dy) as f32 / rows as f32,
                );
                let q = uv - Vec2::splat(0.5);
                let mut src = match mode {
                    Datamosh => {
                        uv + slide
                            * dt
                            * (0.003 + energy * 0.037)
                            * if roll < 0.7 { 1. } else { 0.12 }
                    }
                    PacketLoss => {
                        if roll < (0.18 + 0.32 * params.shape + 0.15 * energy).min(0.96) {
                            uv
                        } else {
                            uv + vec2((slide.x * 4.).round() / 32., (slide.y * 7.).round() / 22.)
                        }
                    }
                    Melt => {
                        let x = uv.x * TAU;
                        let flow = (0.6 * (x * 4. + t * 0.83).sin()
                            + 0.4 * (x * 13. - t * 0.44).cos())
                        .abs();
                        uv - vec2(
                            0.002 * (q.y * 13. + t).sin(),
                            0.002 + flow * flow * (0.012 + 0.044 * energy),
                        ) * dt
                            * params.shape
                    }
                    SlitScan => {
                        let direction = (q.x * 80.).tanh();
                        uv - vec2(
                            direction * (0.006 + 0.019 * energy),
                            0.0025 * (t + q.y * 12.).cos(),
                        ) * dt
                            * params.shape
                    }
                    BlackHole | Wormhole => {
                        let v = q * vec2(aspect, 1.);
                        let radius = v.length();
                        let near = (1. - radius * 2.).max(0.).powi(2);
                        let (angle, zoom) = if mode == BlackHole {
                            let mass = 0.45 + params.shape + energy;
                            (0.19 * near * mass, 1. + near * mass * 0.12)
                        } else {
                            (
                                0.028 * params.detail * (t * 0.6 + radius * 7.).cos(),
                                1. - 0.044 * params.shape * (1. + energy),
                            )
                        };
                        Vec2::splat(0.5)
                            + egui::emath::Rot2::from_angle(angle * dt)
                                * v
                                * zoom.max(0.12).powf(dt)
                                / vec2(aspect.max(0.001), 1.)
                    }
                    _ => {
                        let bend = (q.length() * 18. - t * 1.9).sin() * 0.008 * dt * params.shape;
                        Vec2::splat(0.5) + rotation * q * (1. / stretch + bend)
                    }
                };
                // Sample in stage coordinates so moving a lens changes what
                // passes through it. Keep the original recursive modes intact.
                if !matches!(mode, Datamosh | Feedback) {
                    src = (area.lerp_inside(src) - stage.min) / stage.size().max(Vec2::splat(1.));
                }
                if flip {
                    src.y = 1. - src.y;
                }
                // Reserve a fully transparent outer cell even on coarse motion grids.
                let margin = vec2(0.5 - 1. / columns as f32, 0.5 - 1. / rows as f32);
                let edge = ((margin - q.abs()).min_elem() / 0.10).clamp(0., 1.);
                let opacity = decay
                    * edge
                    * edge
                    * (3. - 2. * edge)
                    * match mode {
                        Datamosh if roll > 0.88 => 0.25,
                        PacketLoss if roll < 0.18 + params.shape * 0.32 => 1. / decay,
                        PacketLoss if roll > 0.95 => 0.1,
                        _ => 1.,
                    };
                mesh.vertices.push(egui::epaint::Vertex {
                    pos: area.lerp_inside(uv),
                    uv: src.clamp(Vec2::ZERO, Vec2::splat(1.)).to_pos2(),
                    color: Color32::WHITE.gamma_multiply(opacity),
                });
            }
            mesh.add_triangle(a, a + 1, a + 2);
            mesh.add_triangle(a, a + 2, a + 3);
        }
    }
    p.add(Shape::mesh(mesh));
}

// Fresh luminous geometry keeps each effect playable on a solo track.
pub(super) fn seed(
    p: &Painter,
    r: Rect,
    mode: LayerSource,
    t: f32,
    energy: f32,
    wave: &[f32; 256],
) {
    let s = r.width().min(r.height());
    if matches!(mode, LayerSource::Melt | LayerSource::SlitScan) {
        let vertical = mode == LayerSource::SlitScan;
        for band in 0..3 {
            let phase = t * 1.6 + band as f32 * 0.64;
            let path = (0..=170)
                .map(|i| {
                    let u = i as f32 / 170.;
                    let wobble = (u * 10. + phase).sin() * 0.06 + wave[i] * 0.095;
                    let v = if vertical {
                        vec2(wobble * 0.38, 0.64 * (u - 0.5))
                    } else {
                        vec2(u - 0.5, wobble - 0.15 + 0.045 * band as f32)
                    };
                    r.center() + s * v
                })
                .collect();
            let color = if vertical {
                [AQUA, Color32::from_rgb(125, 102, 255), Color32::WHITE][band]
            } else {
                [
                    PEACH,
                    Color32::from_rgb(245, 63, 118),
                    Color32::from_rgb(141, 53, 206),
                ][band]
            };
            visual_fx::ribbon(p, path, color, s * (0.009 + 0.02 * energy), false);
        }
    } else if mode == LayerSource::PacketLoss {
        let mut m = Mesh::default();
        for j in 0..42 {
            let u = j as f32 / 42.;
            let a = u * TAU + t * 0.92;
            let at = r.center()
                + Vec2::angled(a) * s * (0.2 + 0.052 * (a * 3. + t).sin() + wave[j * 6] * 0.14);
            let block = vec2(0.034 + 0.08 * energy, 0.006 + 0.022 * wave[j * 6].abs()) * s;
            let color = if j % 6 == 0 {
                LIME
            } else if j % 3 == 0 {
                Color32::from_rgb(255, 73, 125)
            } else {
                Color32::from_rgb(108, 150, 233)
            };
            m.add_colored_rect(Rect::from_center_size(at, block), color);
        }
        p.add(Shape::mesh(m));
    } else if mode == LayerSource::Datamosh {
        let mut mesh = Mesh::default();
        for j in 0..56 {
            let u = j as f32 / 56.;
            let power = wave[j * 4].abs().sqrt();
            let x = 0.5 + 0.24 * (t * 1.4 + u * 5.).sin() + 0.1 * wave[j * 4];
            let at = r.lerp_inside(vec2(x, 0.12 + 0.76 * u));
            let size = vec2(s * (0.025 + 0.26 * power), s * (0.003 + 0.012 * energy));
            let color = if j % 7 < 2 {
                PEACH
            } else if j % 5 == 1 {
                LIME
            } else {
                AQUA
            };
            mesh.add_colored_rect(
                Rect::from_center_size(at, size),
                color.gamma_multiply(0.28 + 0.7 * power),
            );
        }
        p.add(Shape::mesh(mesh));
    } else {
        let path: Vec<_> = (0..=192)
            .map(|i| {
                let a = TAU * i as f32 / 192.;
                let rad = 0.18
                    + 0.04 * (a * 5. + t * 1.6).cos()
                    + 0.035 * energy
                    + 0.08 * wave[i.min(192 - i) * 2];
                r.center() + Vec2::angled(a + t * 0.36) * rad * s
            })
            .collect();
        light::comet(p, &path, t * 0.29, s * 0.12, PEACH);
        visual_fx::ribbon(p, path, AQUA, s * (0.012 + 0.016 * energy), false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_shares_one_texture_and_clears_on_silence() {
        let ctx = Context::default();
        let mut frames = Frames {
            movie: true,
            ..Default::default()
        };
        let capture = |frames: &mut Frames, t: f64| {
            let _ = ctx.run(RawInput::default(), |ctx| {
                frames.capture(
                    &ctx.layer_painter(LayerId::background()),
                    Rect::from_min_size(Pos2::ZERO, vec2(128., 72.)),
                    t,
                );
            });
        };
        frames.begin();
        assert!(frames.sample(0.).is_none());
        capture(&mut frames, 0.);
        let id = frames.movie_target().unwrap();
        frames.begin();
        let read = frames.sample(1. / 30.).unwrap();
        assert_eq!(read, (id, false, 1.));
        assert_eq!(frames.sample(1. / 30.), Some(read));
        capture(&mut frames, 1. / 30.);
        frames.begin();
        capture(&mut frames, 2. / 30.);
        assert!(frames.movie_target().is_none());
        frames.begin();
        assert!(frames.sample(3. / 30.).is_none());
        capture(&mut frames, 3. / 30.);
        assert_eq!(frames.movie_target(), Some(id));
        assert!(frames.sample(10.).is_none());
    }

    #[test]
    fn temporal_mesh_is_bounded_and_flips_only_the_gl_sampler() {
        for mode in MODES {
            let frame = |flip| {
                Context::default().run(Default::default(), |ctx| {
                    warp(
                        &ctx.layer_painter(LayerId::background()),
                        (
                            Rect::from_min_size(pos2(640., 12.), vec2(1280., 720.)),
                            Rect::from_min_size(Pos2::ZERO, vec2(1920., 1080.)),
                        ),
                        (TextureId::User(42), flip, 1.),
                        mode,
                        VisualParams::default(),
                        (1.5, 3.),
                        0.72,
                    );
                })
            };
            let (live, movie) = (frame(true), frame(false));
            let (Shape::Mesh(a), Shape::Mesh(b)) = (&live.shapes[0].shape, &movie.shapes[0].shape)
            else {
                panic!()
            };
            assert!(a.is_valid() && b.is_valid());
            for (v, w) in a.vertices.iter().zip(&b.vertices) {
                assert_eq!(v.pos, w.pos);
                assert!(Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)).contains(v.uv));
                assert_eq!(v.uv.x, w.uv.x);
                assert!((v.uv.y + w.uv.y - 1.).abs() < 1e-5);
            }
        }
    }
}
