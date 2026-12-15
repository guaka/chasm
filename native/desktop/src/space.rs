//! Perspective geometry shared by the F7 scene and the small preview.
mod surface;
use super::*;
use crate::visuals::light;
use std::f32::consts::TAU;
pub(super) use surface::particles;

#[derive(Clone, Copy)]
pub(super) struct Camera {
    pub depth: f32,
    pub time: f32,
    pub phase: f32,
}

fn smooth(t: f32) -> f32 {
    let x = t.clamp(0., 1.);
    x * x * (3. - 2. * x)
}

fn grid(mesh: &mut Mesh, x: u32, y: u32, cols: u32) {
    if x > 0 && y > 0 {
        let i = y * (cols + 1) + x;
        let a = i - cols - 1;
        mesh.add_triangle(a - 1, a, i);
        mesh.add_triangle(a - 1, i, i - 1);
    }
}

pub(super) struct VideoScreen {
    pub camera: Camera,
    pub soft_edges: f32,
    pub crop: Option<Rect>,
}

// Distance from each pair of edges, measured in the clip's own coordinates.
// Blend the corner falloff smoothly instead of drawing a diagonal seam.
fn edge_fade(uv: Vec2, width: f32) -> f32 {
    let edge = Vec2::splat(0.5) - (uv - Vec2::splat(0.5)).abs();
    smooth(edge.x / width) * smooth(edge.y / width)
}

impl VideoScreen {
    // Subdivision keeps affine UV interpolation close to the camera projection.
    pub fn mesh(self, rect: Rect, texture: TextureId, opacity: f32) -> Mesh {
        let mut mesh = Mesh::with_texture(texture);
        let (cols, rows) = if self.soft_edges > 0. {
            // Keep enough samples inside the fade, including when zoom crops
            // the projected frame and the clip is held on a paused image.
            if rect.height() < 240. {
                (48, 32)
            } else {
                (96, 64)
            }
        } else if rect.height() < 200. {
            (16, 10)
        } else {
            (40, 24)
        };
        let d = self.camera.depth;
        let yaw = d
            * (0.42 * self.camera.phase.cos()
                + 0.21 * (self.camera.time * 0.32 + self.camera.phase).sin());
        let (sy, cy) = yaw.sin_cos();
        let (sx, cx) = (d * 0.22 * (self.camera.time * 0.24 + self.camera.phase).cos()).sin_cos();
        let aspect = rect.height() / rect.width().max(1.);
        let fade_width = 0.46 * self.soft_edges;
        for j in 0..=rows {
            let v = j as f32 / rows as f32;
            for i in 0..=cols {
                let u = i as f32 / cols as f32;
                let x = 2. * u - 1.;
                let y = (2. * v - 1.) * aspect;
                let z = -0.32 * d * x * x;
                let side = x * cy + z * sy;
                let away = z * cy - x * sy;
                let up = y * cx - away * sx;
                let distance = 3.4 - (away * cx + y * sx);
                let pos = rect.center() + vec2(side, up) * (1.7 * rect.width() / distance);
                let edge = (u.min(1. - u) * 7.).min(v.min(1. - v) * 6.);
                let mut alpha = opacity * (1. - smooth(d * 2.) * (1. - smooth(edge)));
                if fade_width > 0. {
                    let mut fade = edge_fade(vec2(u, v), fade_width);
                    if let Some(crop) = self.crop {
                        let uv = (pos - crop.min) / crop.size().max(Vec2::splat(0.001));
                        fade = fade.min(edge_fade(uv, fade_width));
                    }
                    alpha *= fade;
                }
                let light = 1. - d * (0.08 + 0.19 * x * x + 0.11 * sy * x);
                let color = Color32::from_rgba_unmultiplied(
                    (255. * light) as u8,
                    (255. * light) as u8,
                    (255. * light + d * 14.) as u8,
                    (255. * alpha) as u8,
                );
                mesh.vertices.push(egui::epaint::Vertex {
                    pos,
                    uv: pos2(u, v),
                    color,
                });
                grid(&mut mesh, i, j, cols);
            }
        }
        mesh
    }
}

impl Camera {
    pub fn graphics(
        self,
        p: &Painter,
        r: Rect,
        (source, caption, alpha, colors): (LayerSource, &str, f32, [Color32; 5]),
        energy: f32,
        wave: &[f32; 256],
        params: VisualParams,
    ) -> bool {
        if self.depth == 0. {
            return false;
        }
        let d = self.depth;
        let t = self.time;
        let mini = r.height() < 200.;
        let s = r.width().min(r.height());
        let c = r.center();
        let phase = self.phase;
        let stroke = if mini { 0.72 } else { 1.35 };
        match source {
            LayerSource::Kaleido | LayerSource::Plasma => {
                self.surface(
                    p,
                    r,
                    (source == LayerSource::Kaleido, caption, alpha, colors),
                    energy,
                    wave,
                    params,
                );
            }
            LayerSource::Orbit => {
                globe(p, c, s * d * (0.088 + 0.044 * energy), mini);
                let steps = if mini { 64 } else { 160 };
                for k in 0..6 {
                    let f = k as f32 / 5.;
                    let tilt = d * (1.07 + 0.54 * (t * 0.35 + phase + 1.8 * f).sin());
                    let axis = Vec2::angled(0.18 * t + phase + f * 0.64);
                    let color =
                        Color32::from_rgb((86. + 126. * f) as u8, (224. - f * 78.) as u8, 255);
                    // Keep the path closed and vary the light continuously with depth.
                    let path: Vec<_> = (0..=2 * steps)
                        .map(|i| {
                            let a = i as f32 * TAU / (2 * steps) as f32;
                            let (y, x) = a.sin_cos();
                            let radius = 0.24
                                + 0.15 * f * params.shape
                                + 0.035 * energy
                                + 0.075 * wave[i.min(2 * steps - i) * 255 / steps]
                                + 0.019 * params.detail * (a * 4. + t + phase + f * 3.).sin();
                            let z = y * tilt.sin() * radius;
                            c + (axis * x + axis.rot90() * (y * tilt.cos()))
                                * (s * radius / (1. + z))
                        })
                        .collect();
                    light::comet(
                        p,
                        &path,
                        (t * (0.24 + f * 0.19) + f * 1.65) * 0.5,
                        (s * 0.045).max(4.),
                        color,
                    );
                    visual_fx::orbit(
                        p,
                        path,
                        color,
                        (s * 0.024).clamp(3., 24.) * (1. + energy * 0.35),
                    );
                }
            }
            LayerSource::Horizon => {
                // Coincident horizons share one light source, even with separate terrain.
                let sun = c + vec2(0.13 * d * (t * 0.14).sin(), -0.135) * s;
                for i in 1..if mini { 24 } else { 82 } {
                    let k = i as f32;
                    let z = (k * 0.38197).fract();
                    let at = r.lerp_inside(vec2(
                        (k * 0.741 + 0.004 * t * z).fract(),
                        (k * 0.153).fract() * 0.47,
                    ));
                    p.circle_filled(
                        at,
                        stroke * (0.32 + z * 0.58),
                        AQUA.gamma_multiply(0.12 + z * 0.4),
                    );
                }
                let radius = params.shape * s * (0.112 + 0.024 * energy);
                light::flare(p, sun, radius * 3.1, PEACH.gamma_multiply(0.6));
                globe(p, sun, radius, mini);
                let n = if mini { 9 } else { 16 };
                for k in 0..n {
                    let z = (k as f32 / n as f32 + t * 0.043).fract();
                    let near = 1. / (1. + d * 4. * (1. - z));
                    let path = (0..=120)
                        .map(|i| {
                            let x = i as f32 / 120. - 0.5;
                            let world = x / near + phase;
                            let ridge = (world * 7. + t * 0.42 + z * 4.).sin() * 0.06
                                + (world * 13. - t * 0.31).cos() * 0.034
                                - wave[2 * i] * 0.1;
                            let y = 0.49 + near * (z * 0.63 + ridge * params.detail);
                            r.lerp_inside(vec2(x + 0.5, y))
                        })
                        .collect();
                    let color =
                        Color32::from_rgb((96. + near * 48.) as u8, (145. + near * 90.) as u8, 237);
                    visual_fx::ribbon(
                        p,
                        path,
                        color.gamma_multiply(near.sqrt() * 0.8),
                        (s * 0.05).clamp(6., 48.) * near,
                        true,
                    );
                }
            }
            LayerSource::Scope => {
                for k in 0..5 {
                    let z = k as f32 / 4.;
                    let path: Vec<_> = wave
                        .iter()
                        .enumerate()
                        .map(|(i, x)| {
                            let u = i as f32 / 255. - 0.5;
                            let width = 1. + d * (0.52 * z + 0.28 * u * (phase + t * 0.26).sin());
                            c + vec2(u * r.width() * params.shape, (d * z * 0.16 - x * 0.7) * s)
                                / width
                        })
                        .collect();
                    if k == 0 {
                        light::silk(p, &path, t + phase, s * params.detail, energy);
                    }
                    visual_fx::ribbon(
                        p,
                        path,
                        AQUA.gamma_multiply(0.92 / (1. + 5. * z)),
                        (s * 0.038).clamp(4., 38.) * params.detail,
                        false,
                    );
                }
            }
            _ => return false,
        }
        true
    }
}

// Concentric rings on a hemisphere, lit from above and edged with a cool rim.
fn globe(p: &Painter, c: Pos2, radius: f32, mini: bool) {
    let (cols, rows) = if mini { (32, 10) } else { (80, 26) };
    let mut mesh = Mesh::default();
    for j in 0..=rows {
        let (r, z) = (j as f32 / rows as f32 * TAU * 0.25).sin_cos();
        for i in 0..=cols {
            let xy = Vec2::angled(TAU * i as f32 / cols as f32) * r;
            let sun = (-0.44 * xy.x - 0.8 * xy.y + 0.41 * z).max(0.);
            let rim = (1. - z).powi(3);
            let color = Color32::from_rgb(
                (110. + 170. * sun + 110. * rim) as u8,
                (46. + 145. * sun + 115. * rim) as u8,
                (115. + 26. * sun + 130. * rim) as u8,
            );
            mesh.colored_vertex(c + xy * radius, color);
            grid(&mut mesh, i, j, cols);
        }
    }
    light::flare(p, c, radius * 1.95, Color32::from_rgb(255, 87, 135));
    p.add(Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_spatial_modes_tessellate_at_both_preview_sizes() {
        let ctx = Context::default();
        for source in [
            LayerSource::Horizon,
            LayerSource::Scope,
            LayerSource::Orbit,
            LayerSource::Kaleido,
            LayerSource::Plasma,
        ] {
            for h in [142., 720.] {
                let output = ctx.run(RawInput::default(), |ctx| {
                    let p = ctx.layer_painter(LayerId::background());
                    let camera = Camera {
                        time: 1.2,
                        depth: 1.,
                        phase: 3.5,
                    };
                    let r = Rect::from_min_size(Pos2::ZERO, vec2(h * 16. / 9., h));
                    assert!(camera.graphics(
                        &p,
                        r,
                        (source, "C-3 Z8F", 1., [AQUA; 5]),
                        0.8,
                        &[0.1; 256],
                        VisualParams::default()
                    ));
                    assert!(
                        !Camera {
                            depth: 0.,
                            ..camera
                        }
                        .graphics(
                            &p,
                            r,
                            (source, "C-3 Z8F", 1., [AQUA; 5]),
                            0.8,
                            &[0.1; 256],
                            VisualParams::default()
                        )
                    );
                });
                if source == LayerSource::Plasma && h > 200. {
                    let letters: String = output
                        .shapes
                        .iter()
                        .filter_map(|s| match &s.shape {
                            Shape::Text(t) if t.fallback_color == AQUA && t.opacity_factor > 0. => {
                                Some(t.galley.text())
                            }
                            _ => None,
                        })
                        .collect();
                    assert_eq!(letters, "C-3Z8F");
                }
                let shapes = ctx.tessellate(output.shapes, output.pixels_per_point);
                assert!(!shapes.is_empty());
                for shape in shapes {
                    if let egui::epaint::Primitive::Mesh(m) = shape.primitive {
                        assert!(m.is_valid() && m.vertices.iter().all(|v| v.pos.is_finite()));
                    }
                }
            }
        }
    }

    #[test]
    fn video_soft_edges_follow_crop_and_perspective() {
        let crop = Rect::from_center_size(Pos2::ZERO, vec2(320., 180.));
        for depth in [0., 0.4, 1.] {
            for zoom in [1., 1.7] {
                let screen = VideoScreen {
                    camera: Camera {
                        depth,
                        time: 1.5,
                        phase: 0.7,
                    },
                    soft_edges: 0.8,
                    crop: (zoom > 1.).then_some(crop),
                };
                let rect = Rect::from_center_size(crop.center(), crop.size() * zoom);
                let mesh = screen.mesh(rect, TextureId::default(), 0.8);
                assert!(mesh.is_valid());
                assert!(mesh.vertices.iter().any(|v| v.color.a() == 204));
                assert!(
                    mesh.vertices
                        .iter()
                        .any(|v| (40..160).contains(&v.color.a()))
                );
                for v in mesh.vertices {
                    if v.uv.x == 0.
                        || v.uv.y == 0.
                        || v.uv.x == 1.
                        || v.uv.y == 1.
                        || (zoom > 1. && !crop.contains(v.pos))
                    {
                        assert_eq!(v.color.a(), 0);
                    }
                }
            }
        }
    }

    #[test]
    fn projections_are_finite_feathered_and_keep_uvs_in_bounds() {
        for h in [142., 720.] {
            let r = Rect::from_center_size(Pos2::ZERO, vec2(h * 16. / 9., h));
            for phase in [0., 1., 3., 5.] {
                let camera = Camera {
                    depth: 1.,
                    time: 6.,
                    phase,
                };
                let mesh = VideoScreen {
                    camera,
                    soft_edges: 0.,
                    crop: None,
                }
                .mesh(r, TextureId::default(), 0.5);
                assert!(mesh.is_valid());
                assert_eq!(mesh.vertices[0].color.a(), 0);
                assert!(mesh.vertices.iter().any(|v| v.color.a() == 127));
                assert!(mesh.vertices.iter().all(|v| v.pos.is_finite()
                    && v.color.a() <= 127
                    && Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)).contains(v.uv)));
            }
        }
    }
}
