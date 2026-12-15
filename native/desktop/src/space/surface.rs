use super::*;
use glam::{Mat3, Vec3, vec3};

// Parameterize the surface in object space, then light it with normals from
// neighboring vertices. Sort faces back to front for egui's alpha compositor.
impl Camera {
    pub(super) fn surface(
        self,
        p: &Painter,
        r: Rect,
        (flower, caption, alpha, colors): (bool, &str, f32, [Color32; 5]),
        energy: f32,
        wave: &[f32; 256],
        params: VisualParams,
    ) {
        let mini = r.height() < 220.;
        let arms = (10. * params.shape).round().max(2.);
        let cols = if mini { 64 } else { 128 };
        let rows = if mini { 20 } else { 44 };
        let d = self.depth;
        let t = self.time + self.phase;
        let size = r.width().min(r.height());
        let turn = Mat3::from_rotation_z(t * 0.2)
            * Mat3::from_rotation_x(d * (0.66 + 0.46 * (t * 0.43).sin()))
            * Mat3::from_rotation_y(d * 0.43 * (t * 0.32).cos());
        let mut points = Vec::with_capacity(rows * cols);
        for j in 0..rows {
            let v = TAU * j as f32 / rows as f32;
            let (sv, cv) = v.sin_cos();
            for i in 0..cols {
                let u = TAU * i as f32 / cols as f32;
                let signal = wave[i.min(cols - i) * 510 / cols];
                let (radius, z, ink) = if flower {
                    let fold = (arms * u + params.detail * (v + t * 0.9).sin()).cos();
                    let tube = 0.084 + 0.022 * energy + 0.025 * signal;
                    (
                        0.25 + tube * cv + 0.068 * fold,
                        tube * sv + 0.084 * fold + 0.025 * (3. * u - t).sin(),
                        2.8 * fold + v + 0.5 * t,
                    )
                } else {
                    let swirl = (u * 3. + t + 2. * sv).sin() + (v * 2. - t * 0.8 + u * 2.).cos();
                    let field = (swirl * params.shape * 1.6 + t * 0.44).sin();
                    let tube = 0.137 + 0.033 * field + 0.022 * energy + 0.013 * signal;
                    (
                        0.209 + tube * cv + 0.026 * swirl,
                        tube * sv + 0.066 * (2. * u + t).sin(),
                        swirl * params.shape * 2.7 + t * params.detail,
                    )
                };
                let (y, x) = u.sin_cos();
                let pos = turn * vec3(radius * x, radius * y, z);
                points.push((pos, ink));
            }
        }
        let mut mesh = Mesh::default();
        let mut faces = Vec::with_capacity(points.len());
        let key = vec3(-0.48, -0.65, 0.59).normalize();
        let half = (key + Vec3::Z).normalize();
        for j in 0..rows {
            for i in 0..cols {
                let a = j * cols + i;
                let b = j * cols + (i + 1) % cols;
                let c = ((j + 1) % rows) * cols + i;
                let e = ((j + 1) % rows) * cols + (i + 1) % cols;
                let (pos, ink) = points[a];
                let dx = points[b].0 - points[j * cols + (i + cols - 1) % cols].0;
                let dy = points[c].0 - points[((j + rows - 1) % rows) * cols + i].0;
                let n = dx.cross(dy).normalize_or_zero();
                let rim = (1. - n.z.abs().min(1.)).powi(3);
                let gloss = n.dot(half).max(0.).powi(18);
                let light = (0.44 + 0.50 * n.dot(key).max(0.) + 0.46 * pos.z * d).max(0.1);
                let channel = |phase: f32| {
                    ((140. + 106. * (ink + phase).cos()) * light + 122. * rim + 214. * gloss) as u8
                };
                let color =
                    Color32::from_rgb(channel(0.), channel(2.1), channel(4.2).saturating_add(38));
                let projected = r.center()
                    + vec2(pos.x, pos.y) * (size * (1. + 0.11 * energy) / (1. - d * pos.z * 0.88));
                mesh.colored_vertex(projected, color);
                let z = pos.z + points[b].0.z + points[c].0.z + points[e].0.z;
                faces.push((z, [a as u32, b as u32, c as u32, e as u32]));
            }
        }
        faces.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        mesh.reserve_triangles(faces.len() * 2);
        for (_, [a, b, c, e]) in faces {
            mesh.add_triangle(a, b, c);
            mesh.add_triangle(b, e, c);
        }
        light::flare(p, r.center(), size * 0.48, AQUA.gamma_multiply(0.36));
        // Trace a strip on the near side of the rotating tube. Blend the
        // front vertices of each cross-section to avoid snapping between faces.
        let strip = if !flower && !caption.is_empty() && alpha > 0. {
            let front = turn.transpose() * Vec3::Z;
            let u = front.y.atan2(front.x) + 0.23 * (0.62 * t).sin();
            let at = |i: usize| {
                let mut sum = Vec2::ZERO;
                let mut total = 0.;
                for j in 0..rows {
                    let k = j * cols + i;
                    let weight = (points[k].0.z * 28.).exp();
                    sum += mesh.vertices[k].pos.to_vec2() * weight;
                    total += weight;
                }
                (sum / total).to_pos2()
            };
            let sample = |angle: f32| {
                let x = angle.rem_euclid(TAU) * cols as f32 / TAU;
                let i = x as usize % cols;
                at(i).lerp(at((i + 1) % cols), x.fract())
            };
            Some(std::array::from_fn::<_, 25, _>(|i| {
                sample(u + (i as f32 - 12.) * 0.052)
            }))
        } else {
            None
        };
        p.add(Shape::mesh(mesh));
        if let Some(strip) = strip {
            lettering(p, strip, caption, size, alpha, params.note_font, colors);
        }
    }
}

fn lettering(
    p: &Painter,
    mut strip: [Pos2; 25],
    caption: &str,
    size: f32,
    alpha: f32,
    font: NoteFont,
    colors: [Color32; 5],
) {
    // Fade as the strip turns edge-on so the reading direction can reverse
    // without an abrupt upside-down flip.
    let visibility = smooth((strip[24].x - strip[0].x).abs() / (size * 0.095).max(1.));
    if strip[0].x > strip[24].x {
        strip.reverse();
    }
    let mut distance = [0.; 25];
    for i in 1..25 {
        distance[i] = distance[i - 1] + strip[i].distance(strip[i - 1]);
    }
    let width = distance[24];
    let advance = (width * 0.88 / caption.len() as f32).min(size * 0.044);
    if advance < 3. {
        return;
    }
    let along = |x: f32| {
        let i = distance.partition_point(|&v| v < x).clamp(1, 24);
        strip[i - 1].lerp(
            strip[i],
            ((x - distance[i - 1]) / (distance[i] - distance[i - 1]).max(0.001)).clamp(0., 1.),
        )
    };
    let mut ink = p.clone();
    ink.multiply_opacity(alpha * visibility * smooth((advance - 3.) / 1.5));
    let mut word = 0;
    for (i, ch) in caption.chars().enumerate() {
        if ch == ' ' {
            word += 1;
            continue;
        }
        let x = width * 0.5 + (i as f32 + 0.5 - caption.len() as f32 * 0.5) * advance;
        let axis = (along(x + advance) - along(x - advance)).normalized();
        let galley = ink.layout_no_wrap(
            ch.to_string(),
            match font {
                NoteFont::Mono => FontId::monospace((advance * 1.48).round()),
                NoteFont::Sans => FontId::proportional((advance * 1.35).round()),
            },
            Color32::PLACEHOLDER,
        );
        let origin = along(x) - (axis * galley.size().x - axis.rot90() * galley.size().y) * 0.5;
        let shadow = -axis.rot90() * (advance * 0.09).max(0.8);
        for (offset, color) in [(shadow, INK), (Vec2::ZERO, colors[word])] {
            ink.add(Shape::Text(
                egui::epaint::TextShape::new(origin + offset, galley.clone(), color)
                    .with_angle(axis.angle()),
            ));
        }
    }
}

// Staggered particle launches. In beat time, vertical velocity falls linearly
// under gravity. The same trajectory is sampled for the tail and the head.
pub(crate) fn particles(p: &Painter, r: Rect, clock: (f32, f32), strength: f32, energy: f32) {
    if strength <= 0. || energy <= 0. {
        return;
    }
    let (beats, phase) = clock;
    let size = r.width().min(r.height());
    let mut mesh = Mesh::default();
    for k in 0..if size < 220. { 18 } else { 58 } {
        let seed = k as f32 * 2.399963 + phase;
        let age = (beats + 2. * (k as f32 * 0.381966).fract()).rem_euclid(2.);
        let speed = 0.22 + 0.14 * (seed * 3.1).cos();
        let vy = 0.36 + 0.15 * (seed * 1.73).sin() + 0.16 * strength;
        let acceleration = 0.22 + 0.68 * strength;
        let position = |a: f32| {
            let z = speed * seed.sin() * a;
            let scale = size / (1.4 - z);
            let xy = vec2(
                speed * seed.cos() * a,
                0.18 - vy * a + 0.5 * acceleration * a * a,
            );
            (r.center() + xy * scale, scale)
        };
        let (head, scale) = position(age);
        let (tail, _) = position((age - 0.09).max(0.));
        let offset = (head - tail).normalized().rot90() * scale * 0.004;
        let alpha = strength * energy.sqrt() * smooth(age * 8.) * smooth((2. - age) * 3.);
        let tint = if k % 3 == 0 { PEACH } else { AQUA };
        let start = mesh.vertices.len() as u32;
        for (pt, c) in [
            (tail, Color32::TRANSPARENT),
            (head - offset, Color32::TRANSPARENT),
            (head, tint.gamma_multiply(alpha)),
            (head + offset, Color32::TRANSPARENT),
            (head + (head - tail) * 0.18, Color32::TRANSPARENT),
        ] {
            mesh.colored_vertex(pt, c);
        }
        for [a, b, c] in [[0, 1, 2], [0, 2, 3], [1, 4, 2], [2, 4, 3]] {
            mesh.add_triangle(start + a, start + b, start + c);
        }
    }
    p.add(Shape::mesh(mesh));
}
