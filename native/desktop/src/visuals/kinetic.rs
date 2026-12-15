use super::*;
use glam::{Mat3, Vec3, vec3};

// A closed, deforming membrane. Squash the cross section as it stretches,
// then derive normals from the deformed neighbors for moving specular bands.
pub(super) fn rubber(
    p: &Painter,
    r: Rect,
    params: VisualParams,
    depth: f32,
    t: f32,
    energy: f32,
    wave: &[f32; 256],
) {
    let size = r.height().min(r.width());
    let cols = if size < 240. { 48 } else { 96 };
    let rows = cols / 2;
    let stretch = 1. + params.shape * (energy * 0.33 + 0.12 * (t * 2.7).sin());
    let turn = Mat3::from_rotation_z(0.52 * (t * 0.7).sin())
        * Mat3::from_rotation_x(depth * 0.66 * (t * 0.56).cos())
        * Mat3::from_rotation_y(t * 0.65);
    let mut points = Vec::with_capacity(cols * (rows + 1));
    for j in 0..=rows {
        let v = j as f32 / rows as f32;
        let (y, width) = ((v - 0.5) * TAU * 0.5).sin_cos();
        let displacement = wave[(v * 255.) as usize];
        let axis = vec3(
            0.19 * (y * 3.4 + t * 1.25).cos(),
            0.,
            0.15 * (t * 1.8 - y * 3.).sin(),
        ) * params.shape;
        for i in 0..cols {
            let a = i as f32 / cols as f32 * TAU;
            let ripple = (a * 3. + 4. * y + t * 1.9).sin() * 0.16
                + (a * 6. - t * 1.6 - y * 5.).cos() * 0.052;
            let radius = width / stretch.sqrt()
                * (1. + params.detail * (0.14 * displacement + width * ripple));
            let (z, x) = (a + 0.56 * y * (t * 0.89).sin()).sin_cos();
            let pos = turn * (axis + vec3(radius * x, y * stretch, radius * z)) * 0.257;
            points.push(pos);
        }
    }
    let mut m = Mesh::default();
    let mut faces = Vec::with_capacity(cols * rows);
    let key = vec3(-0.45, -0.65, 0.65).normalize();
    for j in 0..=rows {
        for i in 0..cols {
            let k = j * cols + i;
            let pos = points[k];
            let next = j * cols + (i + 1) % cols;
            let dx = points[next] - points[j * cols + (i + cols - 1) % cols];
            let dy = points[(j + 1).min(rows) * cols + i] - points[j.saturating_sub(1) * cols + i];
            let normal = if j == 0 || j == rows {
                turn * Vec3::Y * if j == 0 { -1. } else { 1. }
            } else {
                dy.cross(dx).normalize_or_zero()
            };
            let diffuse = (normal.dot(key) * 0.46 + 0.48).max(0.);
            let rim = (1. - normal.z.abs()).max(0.).powi(3);
            let shine = normal.dot((key + Vec3::Z).normalize()).max(0.).powi(32);
            let stripe = (normal.y * 7. + pos.x * 9. + t * 0.44)
                .sin()
                .max(0.)
                .powi(12);
            let tint = vec3(46., 9., 76.)
                + vec3(205., 48., 48.) * diffuse
                + vec3(18., 174., 196.) * rim
                + vec3(255., 233., 200.) * shine
                + vec3(45., 85., 117.) * stripe * diffuse;
            let point = r.center() + vec2(pos.x, pos.y) * (size / (1. - pos.z * depth * 0.73));
            m.colored_vertex(
                point,
                Color32::from_rgb(tint.x as u8, tint.y as u8, tint.z as u8),
            );
            if j < rows {
                faces.push((
                    pos.z + points[next].z + points[k + cols].z + points[next + cols].z,
                    k as u32,
                    next as u32,
                ));
            }
        }
    }
    faces.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    for (_, a, b) in faces {
        m.add_triangle(a, b, a + cols as u32);
        m.add_triangle(b, b + cols as u32, a + cols as u32);
    }
    light::flare(p, r.center(), size * 0.49, PEACH.gamma_multiply(0.32));
    p.add(Shape::mesh(m));
}
