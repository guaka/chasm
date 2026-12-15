use super::*;

fn stitch(m: &mut Mesh, stride: u32) {
    let end = m.vertices.len() as u32;
    for i in end - stride + 1..end {
        m.add_triangle(i - stride - 1, i - stride, i);
        m.add_triangle(i - stride - 1, i, i - 1);
    }
}

// Split the disk into near and far halves. The far side curves over the
// silhouette, while the nearer dust lanes pass in front of it.
pub(super) fn disk(
    p: &Painter,
    r: Rect,
    params: VisualParams,
    t: f32,
    energy: f32,
    wave: &[f32; 256],
) {
    let s = r.width().min(r.height());
    let c = r.center();
    let radius = s * (0.068 + 0.048 * params.shape + 0.024 * energy);
    let axis = Vec2::angled(-0.2 + 0.11 * (t * 0.36).sin());
    let tilt = 0.075 + params.detail * 0.11;
    let project = |x: f32, y: f32| c + axis * x - axis.rot90() * y;
    let gold = Color32::from_rgb(255, 157, 86);
    light::flare(p, c, radius * 3.1, gold.gamma_multiply(0.7));
    let steps = if s < 220. { 64 } else { 172 };
    for front in [false, true] {
        let mut mesh = Mesh::default();
        for lane in 0..28 {
            let u = lane as f32 / 27.;
            let rho = radius * (1.17 + 2.55 * u);
            let phase = t * (1.7 - 1.25 * u) + lane as f32 * 2.39996;
            for i in 0..=steps {
                let angle = TAU * 0.5 * i as f32 / steps as f32;
                let (y, x) = angle.sin_cos();
                let grain = (angle * 9. + phase * 2.).sin() * (angle * 4. - phase).cos();
                let turb = wave[i * 255 / steps] * 0.029 + grain * 0.012;
                let bend = if front {
                    tilt
                } else {
                    -(tilt + (1.12 - tilt) * (-u * 3.7).exp())
                };
                let at = project(x * rho, rho * y * (bend + turb));
                let heat = ((1. - u).powf(1.6) * (0.78 + 0.38 * grain) * (1.02 - 0.58 * x)).min(1.);
                let tint = Color32::from_rgb(255, (226. - u * 150.) as u8, (182. - u * 153.) as u8);
                let spread = (radius * (0.026 + 0.043 * u)).max(0.82);
                for (d, gain) in [(-1., 0.), (0., 1.), (1., 0.)] {
                    mesh.colored_vertex(
                        at + axis.rot90() * spread * d,
                        tint.gamma_multiply(heat * gain),
                    );
                }
                if i > 0 {
                    stitch(&mut mesh, 3);
                }
            }
        }
        p.add(Shape::mesh(mesh));
        if !front {
            p.circle_filled(c, radius, Color32::from_rgb(2, 2, 6));
            let rim: Vec<_> = (0..=steps)
                .map(|i| {
                    let a = TAU * i as f32 / steps as f32;
                    c + Vec2::angled(a) * radius
                })
                .collect();
            visual_fx::orbit(p, rim.clone(), gold, radius * 0.12);
            visual_fx::orbit(
                p,
                rim,
                Color32::from_rgb(255, 237, 204),
                (radius * 0.025).max(0.9),
            );
        }
    }
}

pub(super) fn throat(
    p: &Painter,
    r: Rect,
    params: VisualParams,
    beats: f32,
    energy: f32,
    wave: &[f32; 256],
) {
    let s = r.width().min(r.height());
    let phase = beats * params.shape * 0.19;
    let segments = if s < 220. { 48 } else { 112 };
    let center = |z: f32| {
        let angle = phase * 0.82 + z * 4.3;
        r.center() + vec2(angle.cos(), (angle * 1.35).sin()) * s * 0.138 * params.detail * (1. - z)
    };
    light::flare(p, center(0.), s * 0.32, Color32::from_rgb(107, 80, 224));
    let mut m = Mesh::default();
    for ring in 0..36 {
        let z = (ring as f32 + (phase * 4.).fract()) / 36.;
        let radius = s * 0.048 * (z * 2.47).exp();
        let fade = (z * 11.).min(1.) * (1. - z.powi(6));
        let axis = phase + z * 3.4;
        let width = (radius * 0.055).max(1.);
        for i in 0..=segments {
            let a = TAU * i as f32 / segments as f32;
            let ripple = (a * 3. + axis).sin() * 0.055 + (a * 7. - axis * 2.).cos() * energy * 0.07;
            let displacement = wave[i.min(segments - i) * 510 / segments];
            let dir = Vec2::angled(a);
            let at = center(z) + dir * radius * (1. + ripple + 0.065 * displacement);
            let bright = 0.28 + 0.64 * (a * 2. + axis).cos().powi(4);
            let tint =
                Color32::from_rgb((100. + 119. * (1. - z)) as u8, (110. + 140. * z) as u8, 255);
            for (d, gain) in [(-1., 0.), (-0.15, 0.42), (0., 1.), (1., 0.)] {
                m.colored_vertex(
                    at + dir * d * width,
                    tint.gamma_multiply(fade * bright * gain),
                );
            }
            if i > 0 {
                stitch(&mut m, 4);
            }
        }
    }
    p.add(Shape::mesh(m));
}
