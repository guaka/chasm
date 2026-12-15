use super::*;

pub(super) fn uv(bounds: Option<[f32; 4]>) -> Rect {
    let [l, t, r, b] = bounds.unwrap_or([0., 0., 1., 1.]);
    Rect::from_min_max(pos2(l, t), pos2(r, b))
}

pub(super) fn fit(area: Rect, size: Vec2) -> Rect {
    Rect::from_center_size(
        area.center(),
        size * (area.width() / size.x).min(area.height() / size.y),
    )
}

pub(super) struct Editor {
    pub track: usize,
    selection: Rect,
    drag: Option<Drag>,
}

enum Drag {
    Corner(Pos2),
    Move(Vec2),
}

impl Editor {
    pub fn new(track: usize, bounds: Option<[f32; 4]>) -> Self {
        Self {
            track,
            selection: uv(bounds),
            drag: None,
        }
    }

    pub fn bounds(&self) -> Option<[f32; 4]> {
        let r = self.selection;
        (r != uv(None)).then_some([r.left(), r.top(), r.right(), r.bottom()])
    }

    fn update(&mut self, point: Pos2) {
        let point = uv(None).clamp(point);
        match self.drag {
            Some(Drag::Move(offset)) => {
                let size = self.selection.size();
                let min = Rect::from_min_max(Pos2::ZERO, pos2(1., 1.) - size).clamp(point - offset);
                self.selection = Rect::from_min_size(min, size);
            }
            Some(Drag::Corner(anchor)) => {
                let r = Rect::from_two_pos(anchor, point);
                if r.width() >= 0.01 && r.height() >= 0.01 {
                    self.selection = r;
                }
            }
            None => {}
        }
    }

    pub fn overlay(&mut self, ui: &mut Ui, frame: Rect) {
        let map = emath::RectTransform::from_to(uv(None), frame);
        let response = ui.interact(frame, ui.id().with("video crop"), Sense::drag());
        let corners = |r: Rect| {
            [
                r.left_top(),
                r.right_top(),
                r.right_bottom(),
                r.left_bottom(),
            ]
        };
        let handles = corners(map.transform_rect(self.selection));
        let hit = |p: Pos2| handles.iter().position(|h| h.distance(p) <= 12.);
        let movable =
            |p: Pos2| self.selection != uv(None) && self.selection.contains(map.inverse() * p);
        if let Some(p) = response.hover_pos() {
            ui.ctx().set_cursor_icon(match hit(p) {
                Some(0 | 2) => CursorIcon::ResizeNwSe,
                Some(_) => CursorIcon::ResizeNeSw,
                None if movable(p) => CursorIcon::Move,
                _ => CursorIcon::Crosshair,
            });
        }
        if response.drag_started()
            && let Some(p) = ui.input(|i| i.pointer.press_origin())
        {
            let at = map.inverse() * p;
            self.drag = Some(if let Some(k) = hit(p) {
                Drag::Corner(corners(self.selection)[(k + 2) % 4])
            } else if movable(p) {
                Drag::Move(at - self.selection.min)
            } else {
                Drag::Corner(uv(None).clamp(at))
            });
        }
        if (response.dragged() || response.drag_stopped())
            && let Some(p) = response.interact_pointer_pos()
        {
            self.update(map.inverse() * p);
        }
        if response.drag_stopped() {
            self.drag = None;
        }
        let painter = ui.painter();
        let r = map.transform_rect(self.selection);
        for area in [
            Rect::from_min_max(frame.min, pos2(frame.right(), r.top())),
            Rect::from_min_max(pos2(frame.left(), r.bottom()), frame.max),
            Rect::from_min_max(pos2(frame.left(), r.top()), r.left_bottom()),
            Rect::from_min_max(r.right_top(), pos2(frame.right(), r.bottom())),
        ] {
            painter.rect_filled(area, 0., Color32::from_black_alpha(165));
        }
        painter.rect_stroke(r, 0., (1.5, AQUA), StrokeKind::Inside);
        for point in corners(r) {
            painter.circle(point, 5., AQUA, (1., Color32::BLACK));
        }
    }
}

#[test]
fn crop_can_reverse_drag_move_and_preserve_aspect() {
    let mut editor = Editor::new(9, None);
    assert_eq!(editor.bounds(), None);
    editor.drag = Some(Drag::Corner(pos2(0.75, 0.75)));
    editor.update(pos2(0.5, 0.25));
    assert_eq!(editor.bounds(), Some([0.5, 0.25, 0.75, 0.75]));
    editor.drag = Some(Drag::Move(Vec2::ZERO));
    editor.update(pos2(-1., 2.));
    assert_eq!(editor.bounds(), Some([0., 0.5, 0.25, 1.]));
    let area = Rect::from_min_size(Pos2::ZERO, vec2(160., 90.));
    assert_eq!(
        fit(area, area.size() * uv(editor.bounds()).size()).size(),
        vec2(80., 90.)
    );
}
