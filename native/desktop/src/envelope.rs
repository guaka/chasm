//! An editor for both amplitude and filter envelopes.
use super::*;

const LIMIT: f32 = 10.;
const HEIGHT: f32 = 82.;
const PADDING: f32 = 12.;
const HINTS: [&str; 4] = [
    "Drag left or right for attack",
    "Drag left or right for decay",
    "Drag up or down for sustain",
    "Drag left or right for release",
];
const LABELS: [&str; 4] = ["A", "D", "S", "R"];
const NAMES: [&str; 4] = ["Attack s", "Decay s", "Sustain", "Release s"];

// Each time handle owns a fixed horizontal range. The cubic scale gives short
// attacks room to move without rescaling the graph under the pointer.
struct Plot {
    rect: Rect,
    slots: [Rangef; 4],
}

impl Plot {
    fn new(rect: Rect) -> Self {
        let gap = 22.;
        let span = (rect.width() - 3. * gap) / 3.;
        let left = rect.left();
        let decay = left + span + gap;
        let sustain = decay + span + gap;
        Self {
            rect,
            slots: [
                Rangef::new(left, left + span),
                Rangef::new(decay, decay + span),
                Rangef::new(sustain, sustain),
                Rangef::new(sustain + gap, rect.right()),
            ],
        }
    }

    fn points(&self, values: [f32; 4]) -> [Pos2; 4] {
        let level = self.rect.bottom() - self.rect.height() * values[2];
        let time = |i: usize| self.slots[i].min + self.slots[i].span() * (values[i] / LIMIT).cbrt();
        [
            pos2(time(0), self.rect.top()),
            pos2(time(1), level),
            pos2(self.slots[2].min, level),
            pos2(time(3), self.rect.bottom()),
        ]
    }

    fn value(&self, i: usize, pos: Pos2) -> f32 {
        if i == 2 {
            ((self.rect.bottom() - pos.y) / self.rect.height()).clamp(0., 1.)
        } else {
            let slot = self.slots[i];
            let unit = ((pos.x - slot.min) / slot.span()).clamp(0., 1.);
            LIMIT * unit.powi(3)
        }
    }
}

pub(super) fn envelope(
    ui: &mut Ui,
    color: Color32,
    attack: &mut f32,
    decay: &mut f32,
    sustain: &mut f32,
    release: &mut f32,
) -> bool {
    let params = [attack, decay, sustain, release];
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width().max(145.) - 2., HEIGHT),
        Sense::hover(),
    );
    let plot = Plot::new(rect.shrink(PADDING));
    let before = params.each_ref().map(|x| **x);
    let mut values = before;
    let mut active = None;
    for (i, point) in plot.points(before).into_iter().enumerate() {
        let id = response.id.with(i);
        let hit = Rect::from_center_size(point, Vec2::splat(21.));
        let handle = ui
            .interact(hit, id, Sense::drag())
            .on_hover_cursor(if i == 2 {
                CursorIcon::ResizeVertical
            } else {
                CursorIcon::ResizeHorizontal
            })
            .on_hover_text(HINTS[i]);
        if handle.hovered() || handle.dragged() {
            active = Some(i);
        }
        if handle.drag_started() {
            let origin = ui
                .input(|input| input.pointer.press_origin())
                .unwrap_or(point);
            ui.data_mut(|d| d.insert_temp(id, origin - point));
        }
        if (handle.dragged() || handle.drag_stopped())
            && let Some(pos) = handle.interact_pointer_pos()
        {
            let offset = ui.data(|d| d.get_temp::<Vec2>(id)).unwrap_or_default();
            let target = pos - offset;
            let distance = if i == 2 {
                target.y - point.y
            } else {
                target.x - point.x
            };
            if distance.abs() > 0.001 {
                values[i] = plot.value(i, target);
            }
        }
    }

    let paint = ui.painter_at(rect);
    paint.rect_filled(rect, 4., INK);
    for frac in [0., 0.5, 1.] {
        paint.hline(
            plot.rect.x_range(),
            plot.rect.top() + frac * plot.rect.height(),
            Stroke::new(1_f32, Color32::from_gray(44)),
        );
    }
    let points = plot.points(values);
    let [a, d, s, r] = points;
    paint.add(Shape::line(
        vec![plot.rect.left_bottom(), a, d, s, r],
        Stroke::new(1.7_f32, color),
    ));
    for (i, point) in points.into_iter().enumerate() {
        let hovered = active == Some(i);
        if hovered {
            let guide = Stroke::new(2_f32, color.gamma_multiply(0.55));
            if i == 2 {
                paint.vline(point.x, plot.rect.y_range(), guide);
            } else {
                paint.hline(plot.slots[i], point.y, guide);
            }
        }
        paint.circle_filled(
            point,
            if hovered { 10. } else { 8. },
            if hovered { Color32::WHITE } else { color },
        );
        paint.text(
            point,
            Align2::CENTER_CENTER,
            LABELS[i],
            FontId::monospace(12.),
            INK,
        );
    }
    let mut edited = values != before;
    for (i, param) in params.into_iter().enumerate() {
        *param = values[i];
        let max = if i == 2 { 1. } else { LIMIT };
        // Do not round the graph value to the slider's displayed precision on every frame.
        let slider = Slider::new(param, 0.0..=max)
            .clamping(SliderClamping::Edits)
            .text(NAMES[i])
            .max_decimals(3);
        edited |= ui
            .add(if i == 2 {
                slider
            } else {
                slider.logarithmic(true).smallest_positive(0.001)
            })
            .changed();
    }
    edited
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_handles_and_inverse_mapping() {
        let plot = Plot::new(Rect::from_min_size(pos2(16., 32.), vec2(210., 60.)));
        for values in [
            [0., 0., 1., 0.],
            [10., 10., 0., 10.],
            [0.005, 0.25, 0.42, 0.8],
        ] {
            let points = plot.points(values);
            assert!(points.windows(2).all(|p| p[1].x - p[0].x >= 21.));
            for (i, p) in points.into_iter().enumerate() {
                assert!((plot.value(i, p) - values[i]).abs() < 0.0001);
            }
        }
        assert_eq!(plot.value(0, pos2(-200., 0.)), 0.);
        assert_eq!(plot.value(3, pos2(500., 0.)), LIMIT);
        assert_eq!(plot.value(2, pos2(0., -50.)), 1.);
        assert_eq!(plot.value(2, pos2(0., 500.)), 0.);
    }

    #[test]
    fn drag_one_envelope_without_affecting_the_other() {
        let ctx = Context::default();
        let initial = [0.1, 0.2, 0.5, 0.75];
        let mut envelopes = [initial; 2];
        let frame = |states: &mut [[f32; 4]; 2], events: Vec<Event>| {
            let mut handles = [Pos2::ZERO; 4];
            let mut changes = [false; 2];
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(290., 600.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        ui.set_width(265.);
                        for (n, values) in states.iter_mut().enumerate() {
                            let rect = Rect::from_min_size(
                                ui.next_widget_position(),
                                vec2(ui.available_width() - 2., HEIGHT),
                            );
                            handles = Plot::new(rect.shrink(PADDING)).points(*values);
                            let [a, d, s, r] = values;
                            changes[n] = envelope(ui, Color32::WHITE, a, d, s, r);
                        }
                    });
                },
            );
            (handles, changes)
        };
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        for idx in 0..4 {
            let before = envelopes;
            let (origin, _) = frame(&mut envelopes, vec![]);
            let press = origin[idx] + vec2(4., 4.);
            frame(&mut envelopes, vec![Event::PointerMoved(press)]);
            frame(
                &mut envelopes,
                vec![Event::PointerMoved(press), button(press, true)],
            );
            assert_eq!(envelopes, before);
            let delta = if idx == 2 {
                vec2(0., -14.5)
            } else {
                vec2(15., 0.)
            };
            let target = press + delta;
            let (_, changes) = frame(&mut envelopes, vec![Event::PointerMoved(target)]);
            assert_eq!(changes, [false, true], "{idx}: {press:?} {target:?}");
            assert_eq!(envelopes[0], initial);
            for (i, &value) in before[1].iter().enumerate() {
                if i == idx {
                    assert!(envelopes[1][i] > value);
                } else {
                    assert_eq!(envelopes[1][i], value);
                }
            }
            let (updated, changes) = frame(&mut envelopes, vec![Event::PointerMoved(target)]);
            assert!(updated[idx].distance(origin[idx] + delta) < 0.01);
            assert_eq!(changes, [false, false]);
            frame(&mut envelopes, vec![button(target, false)]);
        }
    }
}
