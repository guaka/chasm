use super::*;

// Model the glass in a unit disk. Each vertical slice has its own tilt,
// separated by a wandering seam. The reflection and silver use the same cuts.
struct Glass {
    area: Rect,
    x: Vec2,
    y: Vec2,
    t: f32,
    split: f32,
    bend: f32,
}

impl Glass {
    fn new(area: Rect, params: VisualParams, t: f32, energy: f32) -> Self {
        let size = area.width().min(area.height());
        let axis = Vec2::angled(0.19 * (t * 0.52).sin() - 0.12);
        Self {
            area,
            x: axis * size * (0.255 + 0.026 * energy),
            y: -axis.rot90() * size * 0.37,
            t,
            split: params.shape * (0.32 + 0.68 * energy),
            bend: params.detail * (0.78 + energy * 0.28),
        }
    }

    fn mesh(
        &self,
        texture: TextureId,
        mut shade: impl FnMut(Vec2, Vec2, f32) -> (Pos2, Color32),
    ) -> Mesh {
        let mut mesh = Mesh::with_texture(texture);
        let mini = self.area.height() < 240.;
        let (cols, rows) = if mini { (5, 22) } else { (11, 54) };
        for slice in 0..7 {
            let k = slice as f32 - 3.;
            let turn = (k * 2.39 + self.t * 0.83).sin() * self.split;
            let start = mesh.vertices.len() as u32;
            for j in 0..=rows {
                let v = 2. * j as f32 / rows as f32 - 1.;
                let width = (1. - v * v).max(0.).sqrt();
                let seam = (v * 3.1 + self.t * 0.96).sin() * 0.13 + 0.09 * v;
                for i in 0..=cols {
                    let u = i as f32 / cols as f32;
                    let a = (k + u - 0.5) / 3.5;
                    let q = vec2((a + seam * (1. - a * a)) * width, v);
                    let ripple = (q.y * 5. + self.t + q.x * 3.).sin();
                    let point = self.area.center()
                        + self.x
                            * (q.x * (1. + 0.056 * ripple * self.bend) + 0.029 * k * self.split)
                        + self.y
                            * (q.y + turn * 0.073 + 0.04 * self.bend * (q.x * 5. - self.t).cos());
                    let normal = vec2(
                        q.x + turn * 0.34 + 0.135 * ripple * self.bend,
                        v + 0.11 * self.bend * (q.x * 4. + self.t * 1.1).cos(),
                    );
                    let (uv, color) = shade(q, normal, u);
                    mesh.vertices.push(egui::epaint::Vertex {
                        pos: point,
                        uv,
                        color,
                    });
                    if j > 0 && i > 0 {
                        let d = start + (j * (cols + 1) + i) as u32;
                        let b = d - cols as u32 - 1;
                        mesh.add_triangle(b - 1, b, d);
                        mesh.add_triangle(b - 1, d, d - 1);
                    }
                }
            }
        }
        mesh
    }
}

pub(super) fn reflect(
    p: &Painter,
    area: Rect,
    stage: Rect,
    (id, flip): (TextureId, bool),
    params: VisualParams,
    t: f32,
    energy: f32,
) {
    let glass = Glass::new(area, params, t, energy);
    let at = (area.center() - stage.min) / stage.size().max(Vec2::splat(1.));
    let mesh = glass.mesh(id, |q, n, _| {
        let curve = 1. + glass.bend * (0.39 - 0.81 * q.length_sq());
        let sample = (q + (n - q) * 1.24) * curve;
        let mut uv = at + sample * vec2(-0.49, 0.46);
        // Triangle-wave wrapping reflects the edges when dragging off center.
        let fold = |x: f32| 1. - (x.rem_euclid(2.) - 1.).abs();
        uv = vec2(fold(uv.x), fold(uv.y));
        if flip {
            uv.y = 1. - uv.y;
        }
        (uv.to_pos2(), Color32::WHITE.gamma_multiply(0.91))
    });
    p.add(Shape::mesh(mesh));
}

pub(super) fn silver(
    p: &Painter,
    area: Rect,
    params: VisualParams,
    t: f32,
    energy: f32,
    wave: &[f32; 256],
) {
    let glass = Glass::new(area, params, t, energy);
    let mesh = glass.mesh(TextureId::default(), |q, n, u| {
        let signal = wave[((q.y + 1.) * 127.5) as usize];
        let band = n.x * 1.32
            + n.y * 0.45
            + 0.21 * (n.y * 6. + t).sin()
            + 0.18 * signal
            + 0.4 * (t * 0.75).cos();
        let shine = (-38. * band * band).exp();
        let cool = (-16. * (band + 0.68).powi(2)).exp();
        let rose = (-24. * (band - 0.63).powi(2)).exp();
        let rim = q.length_sq().powi(8);
        let edge = if u == 0. { 0.35 * glass.split } else { 0. };
        let spec = shine + rim * 0.65 + edge;
        let color = Color32::from_rgb(
            (29. + 194. * spec + 139. * rose) as u8,
            (41. + 213. * spec + 135. * cool + 39. * rose) as u8,
            (72. + 184. * spec + 151. * cool + 107. * rose) as u8,
        );
        (
            egui::epaint::WHITE_UV,
            color.gamma_multiply((0.16 + spec * 0.65 + 0.37 * cool + 0.33 * rose).min(1.)),
        )
    });
    p.add(Shape::mesh(mesh));
}
