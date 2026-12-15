use super::*;

fn face(mesh: &mut Mesh, corners: [Pos2; 4], top: Color32, bottom: Color32) {
    let a = mesh.vertices.len() as u32;
    for (i, p) in corners.into_iter().enumerate() {
        mesh.colored_vertex(p, if i < 2 { top } else { bottom });
    }
    mesh.add_triangle(a, a + 1, a + 2);
    mesh.add_triangle(a, a + 2, a + 3);
}

// A square lattice seen from above at depth zero, tilting toward an
// isometric view. Increasing both grid coordinates moves toward the camera.
pub(super) fn paint(
    p: &Painter,
    r: Rect,
    params: VisualParams,
    depth: f32,
    t: f32,
    energy: f32,
    wave: &[f32; 256],
) {
    let n = (params.shape * 10.).round().clamp(3., 20.) as usize;
    let size = r.width().min(r.height());
    let pitch = size * 0.82 / n as f32;
    let axis = Vec2::angled(depth * (TAU / 8. + 0.13 * (t * 0.35).sin()));
    let projection = vec2(1., 1. - 0.54 * depth) * pitch;
    let (x, y) = (axis * projection, -axis.rot90() * projection);
    let center = r.center() + vec2(0., size * depth * 0.075);
    let mut mesh = Mesh::default();
    for row in 0..n {
        for col in 0..n {
            let u = col as f32 + 0.5 - n as f32 * 0.5;
            let v = row as f32 + 0.5 - n as f32 * 0.5;
            let radius = u.hypot(v) / n as f32;
            let signal = wave[(col * 255 / (n - 1) + row * 13) % 256].abs();
            let swell = 0.5 + 0.5 * (radius * 18. - t * 2.7).cos();
            let level = (0.12 + 0.52 * signal + energy * (0.14 + 0.57 * swell)).min(1.);
            let lift = vec2(0., depth * size * params.detail * (0.013 + level * 0.17));
            let base = center + x * u + y * v;
            let h = 0.36 + 0.095 * level;
            let [a, b, c, d] = [-x - y, x - y, x + y, -x + y].map(|dir| base + dir * h - lift);
            let hue = (0.54 + 0.23 * radius + 0.23 * level + 0.04 * (t * 0.28).sin()).fract();
            let tint = |brightness: f32| {
                Color32::from(egui::ecolor::Hsva::new(
                    hue,
                    0.82 - 0.48 * level,
                    brightness,
                    1.,
                ))
            };
            if lift.y > 0. {
                face(
                    &mut mesh,
                    [d, c, c + lift, d + lift],
                    tint(0.42),
                    tint(0.11),
                );
                face(
                    &mut mesh,
                    [c, b, b + lift, c + lift],
                    tint(0.24),
                    tint(0.045),
                );
            }
            face(
                &mut mesh,
                [a, b, c, d],
                tint((0.42 + level).min(1.)),
                tint(0.24 + level * 0.68),
            );
            let lip = (a - d) * 0.065;
            face(
                &mut mesh,
                [d + lip, c + lip, c, d],
                tint(0.72 + level * 0.28),
                tint(0.49),
            );
        }
    }
    p.add(Shape::mesh(mesh));
}
