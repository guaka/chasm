//! Mesh lighting shared by flat and perspective scenes.
use super::*;

const ICE: Color32 = Color32::from_rgb(93, 255, 231);
const IRIS: Color32 = Color32::from_rgb(132, 82, 255);
const ROSE: Color32 = Color32::from_rgb(255, 87, 159);

// Connect two consecutive columns of a strip with any number of colour stops.
fn join(m: &mut Mesh, stops: u32) {
    let start = m.vertices.len() as u32 - stops;
    if start == 0 {
        return;
    }
    for i in start..start + stops - 1 {
        m.add_triangle(i - stops, i, i + 1);
        m.add_triangle(i - stops, i + 1, i + 1 - stops);
    }
}

pub(crate) fn flare(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let mut m = Mesh::default();
    for i in 0..=24 {
        let dir = Vec2::angled(TAU * i as f32 / 24.);
        for (size, light) in [(0., 1.), (0.13, 0.8), (0.36, 0.24), (1., 0.)] {
            m.colored_vertex(c + dir * (r * size), color.gamma_multiply(light));
        }
        join(&mut m, 4);
    }
    p.add(Shape::mesh(m));
}

pub(super) fn sky(p: &Painter, r: Rect, t: f32, energy: f32, wave: &[f32; 256]) {
    let steps = if r.height() < 200. { 72 } else { 240 };
    let mut mesh = Mesh::default();
    for i in 0..=steps {
        let u = i as f32 / steps as f32;
        let x = u * 11. + t * 0.29;
        let fold = (x * 1.6 + 1.6 * x.sin() + t * 0.53).sin();
        let curtain = 0.26 + 0.086 * x.sin() + 0.039 * fold + 0.04 * wave[i * 255 / steps];
        let ray = (u * 172. + fold * 8. + t).sin();
        let power =
            (u * TAU * 0.5).sin().max(0.).sqrt() * (0.6 + energy * 0.35) * (0.82 + 0.18 * ray);
        let height = 0.27 + 0.07 * fold + ray * 0.012 + 0.07 * energy;
        for (v, color, alpha) in [
            (-1., IRIS, 0.),
            (-0.52, IRIS, 0.25),
            (-0.14, ICE, 0.24),
            (0., ICE, 0.66),
            (0.07, ICE, 0.13),
            (0.25, IRIS, 0.),
        ] {
            mesh.colored_vertex(
                r.lerp_inside(vec2(u, curtain + v * height)),
                color.gamma_multiply(alpha * power),
            );
        }
        join(&mut mesh, 6);
    }
    p.add(Shape::mesh(mesh));
}

pub(super) fn corona(p: &Painter, r: Rect, t: f32, energy: f32, wave: &[f32; 256]) {
    let s = r.width().min(r.height());
    let c = r.center();
    let radius = s * (0.082 + 0.035 * energy);
    let mut m = Mesh::default();
    let steps = if s < 200. { 64 } else { 160 };
    for i in 0..=steps {
        let a = TAU * i as f32 / steps as f32;
        let dir = Vec2::angled(a);
        let ray = (a * 7. - t * 1.6 + (a * 3. + t).sin() * 2.).sin();
        let flame = (a * 19. + t * 2.7).cos() * 0.16
            + ray * 0.21
            + wave[(i * 256 / steps) % 256].abs() * 0.55;
        let hot = (a + t * 0.72).sin() * 0.5 + 0.5;
        let edge = Color32::from_rgb((105. + 150. * hot) as u8, (234. - 116. * hot) as u8, 255);
        for (radius_mul, tint) in [
            (0., Color32::from_black_alpha(106)),
            (0.8, IRIS.gamma_multiply(0.16)),
            (0.97, edge.gamma_multiply(0.62)),
            (1., Color32::WHITE),
            (1.07, edge.gamma_multiply(0.85)),
            (1.34 + flame * 0.45, edge.gamma_multiply(0.26)),
            (2.4 + flame, Color32::TRANSPARENT),
        ] {
            m.colored_vertex(c + dir * (radius * radius_mul), tint);
        }
        join(&mut m, 7);
    }
    p.add(Shape::mesh(m));
    flare(p, c + Vec2::angled(t * 0.65) * radius, radius * 0.78, ICE);
}

// A pulse of light that travels along the actual projected curve.
pub(crate) fn comet(p: &Painter, path: &[Pos2], phase: f32, size: f32, color: Color32) {
    let u = phase.rem_euclid(1.);
    let at = u * (path.len() - 1) as f32;
    let i = (at as usize).min(path.len() - 2);
    let point = path[i].lerp(path[i + 1], at - i as f32);
    let fade = (u.min(1. - u) * 10.).min(1.);
    flare(p, point, size, color.gamma_multiply(fade));
    p.circle_filled(
        point,
        (size * 0.095).max(0.65),
        Color32::WHITE.gamma_multiply(fade),
    );
}

pub(crate) fn silk(p: &Painter, path: &[Pos2], t: f32, size: f32, energy: f32) {
    let mut m = Mesh::default();
    for (i, &point) in path.iter().enumerate() {
        let u = i as f32 / (path.len() - 1) as f32;
        let phase = u * TAU * 2.5 - t * 1.25;
        let taper = (u * TAU * 0.5).sin().max(0.).sqrt();
        let h =
            size * taper * (0.048 + energy * 0.08) * (phase.sin() + 0.4 * (phase * 1.6 + t).cos());
        for (v, tint, a) in [
            (-1., IRIS, 0.),
            (-0.76, IRIS, 0.43),
            (0., ICE, 0.52),
            (0.92, ROSE, 0.34),
            (1., ROSE, 0.65),
            (1.2, ROSE, 0.),
        ] {
            m.colored_vertex(point + vec2(0., v * h), tint.gamma_multiply(a * taper));
        }
        join(&mut m, 6);
    }
    p.add(Shape::mesh(m));
    comet(p, path, t * 0.22, size * 0.056, ICE);
}

fn smooth(x: f32) -> f32 {
    let v = x.clamp(0., 1.);
    v * v * (3. - 2. * v)
}

// Both rings and streaks use a soft cross section.
struct Tunnel {
    mesh: Mesh,
}

impl Tunnel {
    fn sample(&mut self, start: bool, point: Pos2, normal: Vec2, color: Color32, gain: f32) {
        let idx = self.mesh.vertices.len() as u32;
        for (i, (width, light)) in [
            (-1., 0.),
            (-0.56, 0.12),
            (-0.24, 0.59),
            (0., 1.),
            (0.24, 0.59),
            (0.56, 0.12),
            (1., 0.),
        ]
        .into_iter()
        .enumerate()
        {
            let pos = point + normal * width;
            self.mesh
                .colored_vertex(pos, color.gamma_multiply(light * gain));
            if !start && i > 0 {
                let k = idx + i as u32;
                self.mesh.add_triangle(k - 8, k - 7, k);
                self.mesh.add_triangle(k - 8, k, k - 1);
            }
        }
    }
}

pub(super) fn tunnel(
    p: &Painter,
    r: Rect,
    t: f32,
    energy: f32,
    pulse: f32,
    wave: &[f32; 256],
    params: VisualParams,
) {
    let s = r.width().min(r.height());
    if s < 1. {
        return;
    }
    let mini = s < 180.;
    let (rings, streaks, steps) = if mini { (12, 32, 8) } else { (24, 96, 16) };
    let sides = (8. * params.shape).round().max(3.) as usize;
    let segments = (sides * if mini { 6 } else { 12 }).max(if mini { 48 } else { 120 });
    let mut tunnel = Tunnel {
        mesh: Mesh::default(),
    };
    let samples = (segments + 1) * rings + (steps + 1) * streaks;
    tunnel.mesh.reserve_vertices(samples * 7);
    tunnel.mesh.reserve_triangles(samples * 12);
    let center = |z: f32| r.center() + Vec2::angled(t * 0.65 + z * 3.) * (s * 0.16 * (1. - z));
    let radius = |z: f32| s * (0.025 + z.powi(3) * (1.2 + 0.18 * pulse));
    let twist = |z: f32| z * 1.4 * params.detail - t * 0.42;
    let travel = |z: f32| smooth(z / 0.24) * smooth((1. - z) / 0.14);
    for i in 0..streaks {
        let n = i as f32;
        let z = (n * 0.41421357 + t * 0.23).fract();
        let tint = if i % 5 == 0 { ROSE } else { ICE };
        let length = (0.085 + 0.062 * energy) * (0.86 + 0.14 * (n * 7.).sin());
        for j in 0..=steps {
            let f = j as f32 / steps as f32;
            let depth = (z - (1. - f) * length).max(0.);
            let bend = (TAU * 0.5 * f).sin() * (0.055 + 0.032 * params.detail);
            let angle = n * 2.4 + twist(depth) + 0.085 * (depth * 7. + t * 0.6 + n).sin() - bend;
            let dir = Vec2::angled(angle);
            let spot = center(depth) + dir * radius(depth);
            let envelope = smooth(f / 0.72) * smooth((1. - f) / 0.32);
            let width = (1.15 + s * 0.017 * depth) * (0.38 + 0.62 * envelope);
            tunnel.sample(
                j == 0,
                spot,
                dir.rot90() * width,
                tint,
                0.36 * travel(z) * envelope,
            );
        }
    }
    for k in 0..rings {
        let z = (k as f32 / rings as f32 + t * 0.23).fract();
        let color = if k % 4 == 0 { PEACH } else { IRIS };
        let width = (s * 0.026).clamp(3., 34.) * (0.18 + 1.85 * z * z);
        let gain = 0.73 * z.sqrt() * travel(z);
        let c = center(z);
        let rad = radius(z);
        // Interpolate the audio around the loop, including the seam.
        // Rounded lobes keep the Sides knob without straight polygon segments.
        for j in 0..=segments {
            let u = (j % segments) as f32 / segments as f32;
            let side = u * sides as f32;
            let index = side.floor() as usize;
            let a = wave[index * 256 / sides];
            let b = wave[(index + 1) % sides * 256 / sides];
            let ripple = a + (b - a) * smooth(side.fract());
            let contour = 1. + 0.10 * ripple + 0.75 * (side * TAU).cos() / (sides * sides) as f32;
            let dir = Vec2::angled(u * TAU + twist(z));
            tunnel.sample(j == 0, c + dir * (rad * contour), dir * width, color, gain);
        }
    }
    p.add(Shape::mesh(tunnel.mesh));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tunnel_has_tapered_streaks() {
        for size in [vec2(180., 110.), vec2(900., 720.)] {
            let rect = Rect::from_min_size(pos2(40., 50.), size);
            let output = Context::default().run(Default::default(), |ctx| {
                tunnel(
                    &ctx.layer_painter(LayerId::background()),
                    rect,
                    1.3,
                    0.9,
                    0.6,
                    &[0.3; 256],
                    VisualParams::default(),
                );
            });
            let Shape::Mesh(mesh) = &output.shapes[0].shape else {
                panic!()
            };
            assert!(mesh.is_valid());
            assert!(mesh.vertices.iter().any(|v| v.color.a() > 100));
            for v in &mesh.vertices {
                assert!(v.pos.is_finite());
            }
            let (count, steps) = if size.y < 180. { (32, 8) } else { (96, 16) };
            for streak in mesh.vertices.chunks_exact(7 * (steps + 1)).take(count) {
                assert!(
                    streak[..7]
                        .iter()
                        .chain(&streak[7 * steps..])
                        .all(|v| v.color.a() == 0)
                );
                for row in streak.as_chunks::<7>().0 {
                    assert_eq!((row[0].color.a(), row[6].color.a()), (0, 0));
                }
            }
        }
    }
}
