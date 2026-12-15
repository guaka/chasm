use super::*;
use std::f32::consts::TAU;

#[derive(Default)]
pub struct Stage {
    scene: usize,
    energy: f32,
}
impl Stage {
    fn paint(&mut self, ui: &Ui, player: &audio::Player, rect: Rect) {
        let (signal, beats) = player.visual_signal();
        let playing = player.position().is_some();
        let t = ui.input(|i| i.time) as f32;
        let level = signal
            .iter()
            .fold(0f32, |a, x| a.max(x.abs()))
            .max(player.meter());
        self.energy = (self.energy * 0.92).max(level.sqrt());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 6., Color32::from_rgb(6, 9, 20));
        let pulse = if playing {
            (1. - beats.fract()).powi(4)
        } else {
            0.
        };
        scene(&painter, rect, self.scene, t, self.energy, pulse, &signal);
    }

    pub fn draw(&mut self, ui: &mut Ui, player: &audio::Player) {
        ui.ctx().request_repaint_after(Duration::from_millis(16));
        ui.horizontal(|ui| {
            for (i, name) in ["Horizon", "Orbit", "Scope"].into_iter().enumerate() {
                ui.selectable_value(&mut self.scene, i, name);
            }
        });
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        self.paint(ui, player, rect);
    }
}

impl App {
    // Reserve a separate rectangle so controls scroll above or beside the preview.
    pub(super) fn with_preview(
        &mut self,
        ui: &mut Ui,
        beside: bool,
        content: impl FnOnce(&mut App, &mut Ui),
    ) {
        let bounds = ui.available_rect_before_wrap();
        let width = bounds.width().min(252.).min(bounds.height() * 0.55);
        let size = vec2(width, width * 9. / 16.);
        let preview = Rect::from_min_size(bounds.max - size, size);
        let mut body = bounds;
        if beside {
            body.max.x = preview.left() - 12.;
        } else {
            body.max.y = preview.top() - 10.;
        }
        let mut child = ui.new_child(
            UiBuilder::new()
                .max_rect(body)
                .layout(Layout::top_down(Align::Min)),
        );
        child.shrink_clip_rect(body.expand(2.));
        content(self, &mut child);

        ui.ctx().request_repaint_after(Duration::from_millis(33));
        self.visuals.paint(ui, &self.player, preview);
        let response = ui
            .allocate_rect(preview, Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("Open Visuals (F7)");
        if response.hovered() {
            ui.painter()
                .rect_stroke(preview, 4., Stroke::new(1.0_f32, AQUA), StrokeKind::Inside);
        }
        if response.clicked() {
            self.view = View::Visuals;
        }
    }
}

fn scene(p: &Painter, r: Rect, mode: usize, t: f32, energy: f32, pulse: f32, wave: &[f32; 256]) {
    let c = r.center();
    let s = r.width().min(r.height());
    let point = |x: f32, y: f32| pos2(r.left() + x * r.width(), r.top() + y * r.height());
    let mini = s < 180.;
    let glow = |path: Vec<Pos2>, color: Color32| {
        for (width, alpha) in [(9.0_f32, 0.06), (4., 0.16), (1.5, 0.95)] {
            p.add(Shape::line(
                path.clone(),
                Stroke::new(
                    if mini { width * 0.45 } else { width },
                    color.gamma_multiply(alpha),
                ),
            ));
        }
    };
    match mode {
        0 => {
            for i in 1..if mini { 50 } else { 160 } {
                let f = i as f32;
                let x = (f * 0.618034 + t * 0.003).fract();
                let y = (f * 17.3331).sin().abs() * 0.55;
                p.circle_filled(
                    point(x, y),
                    0.7 + energy * (f + t).sin().abs(),
                    AQUA.gamma_multiply(0.5),
                );
            }
            let sun = point(0.5, 0.41);
            let radius = s * (0.14 + 0.018 * pulse + energy * 0.025);
            for k in (1..=9).rev() {
                p.circle_filled(
                    sun,
                    radius * (1. + k as f32 * 0.07),
                    PEACH.gamma_multiply(0.035),
                );
            }
            for i in -28..=28 {
                let y = i as f32 / 29.;
                let half = radius * (1. - y * y).sqrt();
                let color = Color32::from_rgb(255, (159. - y * 65.) as u8, 117);
                p.line_segment(
                    [sun + vec2(-half, y * radius), sun + vec2(half, y * radius)],
                    Stroke::new(radius / 32., color),
                );
            }
            let lines = if mini { 14 } else { 28 };
            for k in 0..lines {
                let z = (k as f32 / lines as f32 + t * 1.6 / 28.).fract();
                let path = (0..=160)
                    .step_by(if mini { 2 } else { 1 })
                    .map(|i| {
                        let x = i as f32 / 160.;
                        let hill = (x * 12. + t * 0.5 + z * 4.).sin() * 0.07
                            + (x * 19. - z * 6. + t * 0.3).cos() * 0.04;
                        let y = 0.52 + z * z * 0.57 + hill * ((x - 0.5).abs() * 2. + 0.25)
                            - wave[i + 42] * 0.095;
                        point(x, y)
                    })
                    .collect();
                p.add(Shape::line(
                    path,
                    Stroke::new(
                        if mini {
                            0.65_f32 + z * 0.5
                        } else {
                            1.0_f32 + z
                        },
                        Color32::from_rgb((70. + z * 120.) as u8, 224, (220. - z * 100.) as u8)
                            .gamma_multiply(0.4 + z * 0.55),
                    ),
                ));
            }
        }
        1 => {
            for j in 0..9 {
                let k = j as f32;
                let path = (0..=256)
                    .step_by(if mini { 2 } else { 1 })
                    .map(|i| {
                        let a = TAU * i as f32 / 256.;
                        let radius = s
                            * (0.15
                                + k * 0.022
                                + 0.04 * pulse
                                + 0.045 * (a * 5. + t + k * 0.53).sin()
                                + 0.08 * wave[i % 256]);
                        c + Vec2::angled(a + t * 0.2) * radius
                    })
                    .collect();
                glow(
                    path,
                    Color32::from_rgb((80. + k * 18.) as u8, 225, (230. - k * 18.) as u8),
                );
            }
        }
        2 => {
            for i in 1..10 {
                p.line_segment(
                    [point(0., i as f32 / 10.), point(1., i as f32 / 10.)],
                    Stroke::new(1.0_f32, Color32::from_white_alpha(22)),
                );
            }
            for (scale, color) in [(0.8, AQUA), (-0.4, LIME)] {
                glow(
                    wave.iter()
                        .enumerate()
                        .map(|(i, x)| point(i as f32 / 255., 0.5 - x * scale))
                        .collect(),
                    color,
                );
            }
        }
        _ => {}
    }
}
