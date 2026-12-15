use super::*;

const CORNERS: [Vec2; 4] = [
    Vec2::new(-1., -1.),
    Vec2::new(1., -1.),
    Vec2::new(-1., 1.),
    Vec2::new(1., 1.),
];

// Keep handles accessible when a layer extends beyond the preview.
fn handles(canvas: Rect, layer: &VideoLayer) -> [(Vec2, Pos2); 4] {
    let bounds = layer_rect(canvas, layer).intersect(canvas);
    let margin = 4_f32.min(bounds.width().min(bounds.height()) * 0.18);
    let bounds = bounds.shrink(margin);
    CORNERS.map(|dir| (dir, bounds.center() + dir * bounds.size() * 0.5))
}

fn corner_at(canvas: Rect, layer: &VideoLayer, pos: Pos2) -> Option<Vec2> {
    let center = layer_rect(canvas, layer).intersect(canvas).center();
    handles(canvas, layer)
        .into_iter()
        .filter(|(_, p)| p.distance(pos) <= 11. && p.distance(pos) < center.distance(pos))
        .min_by(|(_, a), (_, b)| a.distance_sq(pos).total_cmp(&b.distance_sq(pos)))
        .map(|(dir, _)| dir)
}

#[derive(Clone, Copy)]
struct Drag {
    origin: Pos2,
    corner: Option<Vec2>,
    center: [f32; 2],
    scale: f32,
}

impl Drag {
    fn apply(self, layer: &mut VideoLayer, canvas: Rect, pointer: Pos2) {
        let delta = pointer - self.origin;
        let shift = if let Some(dir) = self.corner {
            // Project the whole gesture onto the diagonal. Uniform scaling
            // keeps the opposite corner anchored until the center hits a limit.
            let diagonal = dir * canvas.size();
            layer.scale = (self.scale + delta.dot(diagonal) / diagonal.length_sq()).clamp(0.1, 2.);
            dir * ((layer.scale - self.scale) * 0.5)
        } else {
            delta / canvas.size()
        };
        layer.center = [
            (self.center[0] + shift.x).clamp(0., 1.),
            (self.center[1] + shift.y).clamp(0., 1.),
        ];
    }
}

pub(super) fn interact(ui: &Ui, hit: &Response, canvas: Rect, layer: &mut VideoLayer) -> bool {
    if !canvas.is_positive() {
        return false;
    }
    let id = hit.id.with(("layer drag", layer.track));
    if hit.drag_started()
        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
    {
        let drag = Drag {
            origin,
            corner: corner_at(canvas, layer, origin),
            center: layer.center,
            scale: layer.scale,
        };
        ui.data_mut(|d| d.insert_temp(id, drag));
    }
    let drag = ui.data_mut(|d| {
        let current = d.get_temp::<Drag>(id);
        if hit.drag_stopped() {
            d.remove::<Drag>(id);
        }
        current
    });
    let before = (layer.center, layer.scale);
    if (hit.dragged() || hit.drag_stopped())
        && let Some(drag) = drag
        && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
    {
        drag.apply(layer, canvas, pos);
    }
    if hit.hovered() || hit.dragged() {
        let corner = if hit.dragged() {
            drag.and_then(|d| d.corner)
        } else {
            hit.hover_pos()
                .and_then(|pos| corner_at(canvas, layer, pos))
        };
        let p = ui.painter_at(canvas);
        p.rect_stroke(
            layer_rect(canvas, layer),
            3.,
            Stroke::new(1_f32, AQUA),
            StrokeKind::Inside,
        );
        for (dir, pos) in handles(canvas, layer) {
            let handle = Rect::from_center_size(pos, Vec2::splat(8.));
            p.rect_filled(handle, 2., if Some(dir) == corner { LIME } else { AQUA });
            p.rect_stroke(handle, 2., Stroke::new(1_f32, INK), StrokeKind::Inside);
        }
        let mode = if corner.is_some() { "SIZE" } else { "MOVE" };
        p.text(
            canvas.min + vec2(13., 10.),
            Align2::LEFT_TOP,
            format!("{mode}  {:02X}   {:.0}%", layer.track, layer.scale * 100.),
            FontId::monospace(11.),
            LIME,
        );
        ui.ctx().set_cursor_icon(match corner {
            Some(dir) if dir.x == dir.y => CursorIcon::ResizeNwSe,
            Some(_) => CursorIcon::ResizeNeSw,
            None => CursorIcon::Move,
        });
    }
    before != (layer.center, layer.scale)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn corner_gestures_keep_the_opposite_corner_fixed() {
        let ctx = egui::Context::default();
        let canvas = Rect::from_min_size(pos2(20., 20.), vec2(240., 135.));
        let mut song = Song::blank();
        song.add_video_layer(0);
        let layer = &mut song.video_layers[0];
        let frame = |layer: &mut VideoLayer, events| {
            let _ = ctx.run(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        let hit = ui.allocate_rect(canvas, Sense::click_and_drag());
                        interact(ui, &hit, canvas, layer);
                    });
                },
            );
        };
        for (dir, start) in handles(canvas, layer) {
            layer.center = [0.5; 2];
            layer.scale = 1.;
            let end = start - dir * canvas.size() * 0.4;
            let button = |pos, pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(layer, vec![Event::PointerMoved(start)]);
            frame(layer, vec![button(start, true)]);
            frame(layer, vec![Event::PointerMoved(end)]);
            frame(layer, vec![button(end, false)]);
            assert!((layer.scale - 0.6).abs() < 0.001);
            let area = layer_rect(canvas, layer);
            let anchor = area.center() - dir * area.size() * 0.5;
            assert!(anchor.distance(canvas.center() - dir * canvas.size() * 0.5) < 0.001);
        }
    }

    #[test]
    fn clipped_handles_work_at_both_scale_limits() {
        let canvas = Rect::from_min_size(Pos2::ZERO, vec2(240., 135.));
        let mut song = Song::blank();
        song.add_video_layer(0);
        let layer = &mut song.video_layers[0];
        for (scale, delta, expected) in [(2., -3., 0.1), (0.1, 3., 2.)] {
            layer.scale = scale;
            layer.center = [0.5; 2];
            assert_eq!(corner_at(canvas, layer, canvas.center()), None);
            let (dir, origin) = handles(canvas, layer)[3];
            assert_eq!(corner_at(canvas, layer, origin), Some(dir));
            Drag {
                origin,
                corner: Some(dir),
                scale,
                center: layer.center,
            }
            .apply(layer, canvas, origin + canvas.size() * delta);
            assert_eq!(layer.scale, expected);
        }
        song.validate().unwrap();
    }
}
