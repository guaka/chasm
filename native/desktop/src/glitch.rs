use super::*;

const BANDS: usize = 96;

pub(super) struct Glitch {
    last: Option<f64>,
    bands: [[f32; 2]; BANDS],
}

impl Default for Glitch {
    fn default() -> Self {
        Self {
            last: None,
            bands: [[0.; 2]; BANDS],
        }
    }
}

impl Glitch {
    fn update(&mut self, time: f64, energy: f32, pulse: f32, wave: &[f32; 256]) {
        // Time-based damping gives the miniature and fullscreen views the same motion.
        let dt = self
            .last
            .replace(time)
            .map_or(1., |last| (time - last).max(0.) as f32);
        let follow = 1. - (-dt * 16.).exp();
        let t = time as f32;
        for (j, band) in self.bands.iter_mut().enumerate() {
            let group = (j / 5) as f32;
            let y = j as f32 / BANDS as f32;
            let tear = (group * 73.1 + t * 4.3).sin() * 0.65 + (group * 3.4 - t * 7.7).cos() * 0.35;
            let sample = wave[j * 255 / BANDS].clamp(-1., 1.);
            let drift = (y * 8. - t * 1.6).sin() * 0.085;
            let x = drift + tear * (0.075 + 0.17 * pulse) + 0.21 * sample;
            let width = (0.055 + sample.abs() * 0.22 + 0.13 * energy)
                * (0.48 + 0.52 * (y * std::f32::consts::PI).sin());
            band[0] += (x - band[0]) * follow;
            band[1] += (width - band[1]) * follow;
        }
    }

    pub fn paint(
        &mut self,
        p: &Painter,
        r: Rect,
        energy: f32,
        pulse: f32,
        wave: &[f32; 256],
        params: VisualParams,
    ) {
        let time = p.ctx().input(|i| i.time);
        self.update(time, energy, pulse, wave);
        let t = time as f32;
        let step = if r.height() < 200. { 3 } else { 1 };
        let height = r.height() * step as f32 / BANDS as f32;
        let mut mesh = Mesh::default();
        for j in (0..BANDS).step_by(step) {
            let [x, width] = self.bands[j];
            let y = (j as f32 + step as f32 * 0.5) / BANDS as f32;
            let center = r.lerp_inside(vec2(0.5 + x * params.shape, y));
            let split = params.detail * (0.012 + 0.16 * width);
            // Phase-shifted scan lines sweep through the RGB fragments.
            let scan = (y * 10. - t * 2.9).cos().max(0.).powi(9);
            let pearl =
                Color32::from_rgb((138. + 112. * scan) as u8, (188. + 65. * scan) as u8, 255);
            for side in [-1., 1.] {
                let travel = (y * 14. + t * 1.35 * side).sin() * 0.5 + 0.5;
                let tip = center
                    + vec2(
                        side * r.width() * (width + split + 0.012 + travel * 0.13 * params.shape),
                        0.,
                    );
                let dash = vec2(side * r.width() * (0.012 + 0.06 * scan + 0.04 * pulse), 0.);
                let tint = if side > 0. {
                    AQUA
                } else {
                    Color32::from_rgb(255, 72, 148)
                };
                scanline(
                    &mut mesh,
                    tip + dash * 0.5,
                    dash.x * 0.5,
                    height * 0.35,
                    tint.gamma_multiply(0.26 + 0.58 * travel),
                );
            }
            for (shift, extent, color, alpha) in [
                (0., 1.4, Color32::from_rgb(111, 77, 229), 0.14),
                (-split, 1., Color32::from_rgb(255, 66, 142), 0.78),
                (split, 1., AQUA, 0.84),
                (0., 0.88, pearl, 0.82),
            ] {
                let half = height * if extent > 1. { 1.8 } else { 0.62 };
                scanline(
                    &mut mesh,
                    center + vec2(shift * r.width(), 0.),
                    extent * width * r.width(),
                    half,
                    color.gamma_multiply(alpha),
                );
            }
        }
        p.add(Shape::mesh(mesh));
    }
}

// Keep the RGB scan lines, but soften both their tips and their long edges.
fn scanline(mesh: &mut Mesh, center: Pos2, w: f32, h: f32, tint: Color32) {
    let start = mesh.vertices.len() as u32;
    for u in [-1., -0.8, 0., 0.8, 1.] {
        let k = mesh.vertices.len() as u32;
        for v in [-1., -0.35, 0., 0.35, 1.] {
            let gain = if u == -1. || u == 1. || v == -1. || v == 1. {
                0.
            } else if v == 0. {
                1.
            } else {
                0.69
            };
            mesh.colored_vertex(center + vec2(w * u, h * v), tint.gamma_multiply(gain));
        }
        if k != start {
            for i in k..k + 4 {
                mesh.add_triangle(i - 5, i, i + 1);
                mesh.add_triangle(i - 5, i + 1, i - 4);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_on_transients_and_duplicate_frames() {
        let mut fx = Glitch::default();
        fx.update(1., 0., 0., &[0.; 256]);
        let before = fx.bands;
        fx.update(1., 1., 1., &[1.; 256]);
        assert_eq!(before, fx.bands);
        fx.update(1. + 1. / 60., 1., 1., &[1.; 256]);
        for (a, b) in before.iter().zip(fx.bands) {
            assert!((a[0] - b[0]).abs() < 0.13);
            assert!(b[1] > a[1]);
        }
    }
}
