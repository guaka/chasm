//! F6 keeps the source pattern and destination step independent.
use super::*;

const LIMIT: usize = 4096;
const COLORS: [Color32; 6] = [
    AQUA,
    PEACH,
    LIME,
    Color32::from_rgb(185, 162, 251),
    Color32::from_rgb(114, 178, 251),
    Color32::from_rgb(246, 148, 182),
];
fn color(pattern: usize) -> Color32 {
    COLORS[pattern % COLORS.len()]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edit {
    New,
    Duplicate,
    Insert,
    DropAt(usize, usize),
    Unique,
    Append,
    Replace,
    Repeat,
    Move(usize, usize),
    Remove,
}
impl Edit {
    fn enabled(self, song: &Song, src: usize, step: usize) -> bool {
        let n = song.order.len();
        match self {
            Self::New | Self::Duplicate => song.patterns.len() < 256 && n < LIMIT,
            Self::Insert | Self::Append | Self::Repeat => n < LIMIT,
            Self::DropAt(pattern, index) => {
                n < LIMIT && pattern < song.patterns.len() && index <= n
            }
            Self::Unique => {
                song.patterns.len() < 256
                    && song
                        .order
                        .iter()
                        .filter(|&&id| id == song.order[step])
                        .nth(1)
                        .is_some()
            }
            Self::Replace => song.order[step] != src,
            Self::Move(a, b) => a < n && b < n && a != b,
            Self::Remove => n > 1,
        }
    }

    fn apply(self, song: &mut Song, src: usize, step: usize) -> (usize, usize) {
        debug_assert!(self.enabled(song, src, step));
        let order = &mut song.order;
        let target = match self {
            Self::New | Self::Duplicate => {
                let p = &song.patterns[src];
                let pattern = if self == Self::New {
                    Pattern::new(p.length(), song.tracks.len())
                } else {
                    p.clone()
                };
                song.patterns.push(pattern);
                let id = song.patterns.len() - 1;
                order.push(id);
                return (id, order.len() - 1);
            }
            Self::Append => {
                order.push(src);
                order.len() - 1
            }
            Self::DropAt(pattern, index) => {
                order.insert(index, pattern);
                index
            }
            Self::Unique => {
                let id = song.patterns.len();
                song.patterns.push(song.patterns[order[step]].clone());
                order[step] = id;
                return (id, step);
            }
            Self::Insert | Self::Repeat => {
                let pattern = if self == Self::Repeat {
                    order[step]
                } else {
                    src
                };
                order.insert(step + 1, pattern);
                step + 1
            }
            Self::Replace => {
                order[step] = src;
                step
            }
            Self::Move(a, b) => {
                let item = order.remove(a);
                order.insert(b, item);
                b
            }
            Self::Remove => {
                order.remove(step);
                step.min(order.len() - 1)
            }
        };
        (src, target)
    }
}

#[derive(Default, Clone, Copy)]
struct Selection {
    visible_source: Option<usize>,
    step: usize,
    reveal_step: bool,
    reveal_pattern: bool,
}

struct DragStep(usize);
struct DragPattern(usize);

fn starts(song: &Song) -> Vec<usize> {
    let mut offsets = Vec::with_capacity(song.order.len() + 1);
    offsets.push(0);
    for &p in &song.order {
        offsets.push(offsets.last().unwrap() + song.patterns[p].length());
    }
    offsets
}

fn duration(song: &Song, rows: usize) -> String {
    let tenths = (rows as f64 * song.ticks as f64 * 25. / song.bpm).round() as usize;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

fn caption(p: &Painter, pos: Pos2, text: impl ToString, size: f32, color: Color32) {
    p.text(
        pos,
        Align2::LEFT_CENTER,
        text,
        FontId::monospace(size),
        color,
    );
}

// A compact piano roll. Bin note onsets horizontally so large patterns still
// have bounded paint cost. The vertical scale follows the pattern's pitch range.
fn preview(p: &Painter, r: Rect, pattern: &Pattern, tint: Color32) {
    p.rect_filled(r, 3., INK);
    for i in 1..4 {
        let x = r.left() + r.width() * i as f32 / 4.;
        p.vline(x, r.y_range(), Stroke::new(1_f32, Color32::from_gray(41)));
    }
    let columns = ((r.width() / 3.).floor() as usize).clamp(1, 128);
    let mut bins = [0u128; 128];
    let (mut low, mut high) = (127, 0);
    for (row, cells) in pattern.rows.iter().enumerate() {
        for (ch, cell) in cells.iter().enumerate() {
            let len = pattern.track_length(ch);
            if row >= len {
                continue;
            }
            for key in std::iter::once(cell.note)
                .chain(cell.extra_notes)
                .flatten()
                .filter(|&k| k < OFF)
            {
                low = low.min(key);
                high = high.max(key);
                bins[row * columns / len] |= 1u128 << key;
            }
        }
    }
    if high < low {
        p.text(
            r.center(),
            Align2::CENTER_CENTER,
            "EMPTY",
            FontId::monospace(10.),
            MUTED,
        );
        return;
    }
    let span = (high - low).max(12) as f32;
    let dx = r.width() / columns as f32;
    for (col, mut bits) in bins.into_iter().take(columns).enumerate() {
        while bits != 0 {
            let key = bits.trailing_zeros() as f32;
            bits &= bits - 1;
            let y = r.center().y
                - ((key - (high as f32 + low as f32) * 0.5) / span) * (r.height() - 6.);
            let x = r.left() + col as f32 * dx;
            p.rect_filled(
                Rect::from_min_size(pos2(x, y - 1.), vec2(dx - 0.4, 2.)),
                0.,
                tint,
            );
        }
    }
}

fn timeline(
    ui: &mut Ui,
    song: &Song,
    offsets: &[usize],
    selected: &mut Selection,
    live: Option<(usize, usize)>,
) {
    let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), 34.), Sense::click());
    let total = *offsets.last().unwrap() as f32;
    let x = |row: usize| r.left() + row as f32 / total * r.width();
    let p = ui.painter();
    for (step, &pat) in song.order.iter().enumerate() {
        let left = x(offsets[step]);
        let right = x(offsets[step + 1]);
        let width = (right - left).max(1.);
        let block = Rect::from_min_size(
            pos2(left, r.top()),
            vec2(if width > 4. { width - 2. } else { width }, r.height() - 4.),
        );
        let tint = color(pat);
        let playing = live.is_some_and(|(n, _)| n == step);
        p.rect_filled(
            block,
            2.,
            tint.gamma_multiply(if playing { 0.65 } else { 0.23 }),
        );
        if width > 32. {
            p.text(
                block.center(),
                Align2::CENTER_CENTER,
                format!("{pat:02X}"),
                FontId::monospace(13.),
                if playing { Color32::WHITE } else { tint },
            );
        }
        if selected.step == step {
            p.rect_filled(
                Rect::from_min_size(pos2(left, r.bottom() - 3.), vec2(block.width(), 3.)),
                0.,
                LIME,
            );
        }
    }
    if let Some((step, row)) = live {
        let pos = x((offsets[step] + row).min(offsets[step + 1]));
        p.vline(pos, r.y_range(), Stroke::new(2_f32, Color32::WHITE));
    }
    if let Some(pos) = response.hover_pos() {
        let row = ((pos.x - r.left()) / r.width() * total) as usize;
        let step = offsets
            .partition_point(|&offset| offset <= row)
            .saturating_sub(1)
            .min(song.order.len() - 1);
        if response.clicked() {
            selected.step = step;
            selected.reveal_step = true;
        }
        response
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(format!(
                "Step {step:03X} · Pattern {:02X} · {}",
                song.order[step],
                duration(song, offsets[step])
            ));
    }
}

// Only build enough cards to fill the viewport, including for 4096-step songs.
fn list(
    ui: &mut Ui,
    id: &str,
    height: f32,
    n: usize,
    selected: usize,
    reveal: &mut bool,
    mut paint: impl FnMut(&mut Ui, usize),
) {
    let mut scroll = ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink([false, false]);
    if std::mem::take(reveal) {
        let y = selected as f32 * (height + ui.spacing().item_spacing.y);
        scroll = scroll.vertical_scroll_offset((y - (ui.available_height() - height) / 2.).max(0.));
    }
    scroll.show_rows(ui, height, n, |ui, range| {
        for i in range {
            paint(ui, i);
        }
    });
}

fn card(ui: &mut Ui, height: f32, selected: bool, playing: bool, sense: Sense) -> (Rect, Response) {
    let (r, response) = ui.allocate_exact_size(vec2(ui.available_width() - 7., height), sense);
    let background = if selected {
        Color32::from_rgb(45, 64, 55)
    } else if response.hovered() {
        Color32::from_rgb(50, 58, 71)
    } else {
        Color32::from_rgb(33, 39, 50)
    };
    ui.painter().rect_filled(r, 4., background);
    if selected {
        ui.painter()
            .rect_stroke(r, 4., Stroke::new(1_f32, LIME), StrokeKind::Inside);
    }
    if playing {
        ui.painter()
            .rect_filled(Rect::from_min_size(r.min, vec2(4., r.height())), 1., AQUA);
    }
    (r, response)
}

impl App {
    pub(super) fn new_pattern_button(&mut self, ui: &mut Ui) {
        let enabled = Edit::Duplicate.enabled(&self.song, self.pattern, 0);
        if ui
            .add_enabled(enabled, Button::new("+"))
            .on_hover_text("Duplicate this pattern and append it to the song")
            .on_disabled_hover_text("Pattern or song order limit reached")
            .clicked()
        {
            self.duplicate_pattern();
        }
    }

    pub(super) fn duplicate_pattern(&mut self) {
        self.remember();
        let (pattern, _) = Edit::Duplicate.apply(&mut self.song, self.pattern, 0);
        self.select_pool(pattern);
        self.change();
    }

    fn select_pool(&mut self, pattern: usize) {
        self.pattern = pattern;
        self.reset_pattern_cursor();
        self.follow = false;
    }

    fn order_keys(&mut self, ctx: &Context, selection: &mut Selection) -> Option<Edit> {
        if self.settings_open
            || self.mp4.is_some()
            || self.view != View::Order
            || ctx.wants_keyboard_input()
            || self.confirm.is_some()
        {
            return None;
        }
        let step = selection.step;
        let last = self.song.order.len() - 1;
        ctx.input(|i| {
            let m = i.modifiers;
            if m.command || m.alt || m.ctrl {
                return None;
            }
            let key = |key| i.key_pressed(key);
            if key(Key::ArrowUp) || key(Key::ArrowDown) || key(Key::Home) || key(Key::End) {
                let target = if key(Key::Home) {
                    0
                } else if key(Key::End) {
                    last
                } else if key(Key::ArrowUp) {
                    step.saturating_sub(1)
                } else {
                    (step + 1).min(last)
                };
                if m.shift {
                    return Some(Edit::Move(step, target));
                }
                selection.step = target;
                selection.reveal_step = true;
            }
            if key(Key::ArrowLeft) || key(Key::ArrowRight) {
                let target = if key(Key::ArrowLeft) {
                    self.pattern.saturating_sub(1)
                } else {
                    (self.pattern + 1).min(self.song.patterns.len() - 1)
                };
                self.select_pool(target);
                selection.reveal_pattern = true;
            }
            // Avoid hundreds of inserts when a destructive shortcut is held.
            i.events.iter().find_map(|event| {
                let Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    ..
                } = event
                else {
                    return None;
                };
                match key {
                    Key::Enter if m.shift => Some(Edit::Append),
                    Key::Enter | Key::Insert => Some(Edit::Insert),
                    Key::R => Some(Edit::Replace),
                    Key::D => Some(Edit::Repeat),
                    Key::U => Some(Edit::Unique),
                    Key::Delete | Key::Backspace => Some(Edit::Remove),
                    Key::E => {
                        self.select_pool(self.song.order[selection.step]);
                        self.view = View::Pattern;
                        None
                    }
                    _ => None,
                }
            })
        })
    }

    pub fn order(&mut self, ui: &mut Ui) {
        let id = ui.make_persistent_id("order-selection");
        let mut selection = ui.data_mut(|d| d.get_temp::<Selection>(id).unwrap_or_default());
        selection.step = selection.step.min(self.song.order.len() - 1);
        selection.reveal_pattern |= selection.visible_source != Some(self.pattern);
        let mut undo = false;
        let mut edit = self.order_keys(ui.ctx(), &mut selection);
        let offsets = starts(&self.song);
        let mut uses = vec![0usize; self.song.patterns.len()];
        for &pattern in &self.song.order {
            uses[pattern] += 1;
        }
        let play = self.player.position();
        let live = self
            .player
            .order_position()
            .filter(|&n| n < self.song.order.len())
            .zip(play)
            .map(|(n, (_, row))| (n, row));
        ui.spacing_mut().button_padding = vec2(7., 5.);
        ui.horizontal(|ui| {
            ui.label(RichText::new("ARRANGEMENT").size(17.).strong());
            ui.colored_label(AQUA, duration(&self.song, *offsets.last().unwrap()));
            label(ui, format!("{} STEPS", self.song.order.len()));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if accent(ui, "▶ Play song") {
                    self.song_mode = true;
                    self.play();
                }
                if ui
                    .add_enabled(!self.undo.is_empty(), Button::new("Undo"))
                    .clicked()
                {
                    undo = true;
                }
                if let Some((step, _)) = live
                    && ui.button(format!("Go to {step:03X}")).clicked()
                {
                    selection.step = step;
                    selection.reveal_step = true;
                }
            });
        });
        timeline(ui, &self.song, &offsets, &mut selection, live);
        let bounds = ui.available_rect_before_wrap();
        let pool_width = (bounds.width() * 0.35).clamp(210., 350.);
        let pool = Rect::from_min_size(bounds.min, vec2(pool_width, bounds.height()));
        let order = Rect::from_min_max(pos2(pool.right() + 10., bounds.top()), bounds.max);
        let mut column = |rect: Rect, id: &str, body: &mut dyn FnMut(&mut Ui)| {
            let mut child = ui.new_child(
                UiBuilder::new()
                    .id_salt(id)
                    .max_rect(rect)
                    .layout(Layout::top_down(Align::Min)),
            );
            child.shrink_clip_rect(rect);
            panel().inner_margin(10).show(&mut child, |ui| {
                ui.set_min_size(rect.size() - vec2(20., 20.));
                ui.spacing_mut().item_spacing = vec2(5., 5.);
                body(ui);
            });
        };
        column(pool, "pool", &mut |ui| {
            ui.horizontal(|ui| {
                ui.colored_label(AQUA, "PATTERN POOL");
                label(ui, format!("· {}", self.song.patterns.len()));
            });
            ui.horizontal(|ui| {
                for (title, action) in [("+ New", Edit::New), ("Duplicate", Edit::Duplicate)] {
                    if ui
                        .add_enabled(
                            action.enabled(&self.song, self.pattern, selection.step),
                            Button::new(title),
                        )
                        .on_hover_text("Create a pattern and append it to the song")
                        .clicked()
                    {
                        edit = Some(action);
                    }
                }
                if ui.button("Edit").clicked() {
                    self.view = View::Pattern;
                    self.follow = false;
                }
            });
            label(ui, "Drag to insert · Shift-click appends");
            let mut choice = None;
            list(
                ui,
                "patterns",
                77.,
                self.song.patterns.len(),
                self.pattern,
                &mut selection.reveal_pattern,
                |ui, n| {
                    let pattern = &self.song.patterns[n];
                    let tint = color(n);
                    let current = play.is_some_and(|(pat, _)| pat == n);
                    let (r, response) =
                        card(ui, 77., n == self.pattern, current, Sense::click_and_drag());
                    let p = ui.painter();
                    caption(p, r.min + vec2(10., 15.), format!("PAT {n:02X}"), 14., tint);
                    if r.width() > 181. {
                        caption(
                            p,
                            r.min + vec2(77., 15.),
                            if uses[n] == 0 {
                                "unused".into()
                            } else {
                                format!("×{}", uses[n])
                            },
                            11.,
                            if uses[n] == 0 { MUTED } else { tint },
                        );
                    }
                    caption(
                        p,
                        pos2(r.right() - 70., r.top() + 15.),
                        format!("{:3} rows", pattern.length()),
                        11.,
                        MUTED,
                    );
                    let roll = Rect::from_min_max(r.min + vec2(10., 29.), r.max - vec2(10., 8.));
                    preview(p, roll, pattern, tint);
                    if let Some((_, row)) = play.filter(|_| current) {
                        let x = roll.left()
                            + roll.width() * row.min(pattern.length()) as f32
                                / pattern.length() as f32;
                        p.vline(x, roll.y_range(), Stroke::new(1_f32, Color32::WHITE));
                    }
                    if self.song.order.len() < LIMIT {
                        response.dnd_set_drag_payload(DragPattern(n));
                    }
                    if response.clicked() && ui.input(|i| i.modifiers.shift) {
                        edit = Some(Edit::DropAt(n, self.song.order.len()));
                    } else if response.clicked() {
                        choice = Some((n, response.double_clicked()));
                    }
                    response
                        .on_hover_cursor(CursorIcon::Grab)
                        .on_hover_text(format!(
                            "{} · used {} times\nDouble-click to edit · Drop above or below a step",
                            duration(&self.song, pattern.length()),
                            uses[n]
                        ));
                },
            );
            if let Some((n, open)) = choice {
                self.select_pool(n);
                if open {
                    self.view = View::Pattern;
                }
            }
        });
        column(order, "arrangement", &mut |ui| {
            let step = selection.step;
            let source = self.pattern;
            let mut open = None;
            let song = &self.song;
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(LIME, format!("STEP {step:03X}"));
                let pat = song.order[step];
                ui.colored_label(color(pat), format!("PAT {pat:02X}"));
                if uses[pat] > 1 {
                    label(ui, format!("shared ×{}", uses[pat]));
                }
                ui.separator();
                ui.colored_label(color(source), format!("SOURCE {source:02X}"));
            });
            let mut button = |ui: &mut Ui, title: &str, cmd: Edit, hint: &str| {
                if ui
                    .add_enabled(cmd.enabled(song, source, step), Button::new(title))
                    .on_hover_text(hint)
                    .clicked()
                {
                    edit = Some(cmd);
                }
            };
            ui.horizontal_wrapped(|ui| {
                button(
                    ui,
                    "Insert after",
                    Edit::Insert,
                    "Enter · Add source after selected step",
                );
                button(
                    ui,
                    "Replace",
                    Edit::Replace,
                    "R · Replace selected step with source",
                );
                button(
                    ui,
                    "Append",
                    Edit::Append,
                    "Shift + Enter · Add source at the end",
                );
            });
            ui.horizontal_wrapped(|ui| {
                button(
                    ui,
                    "↑",
                    Edit::Move(step, step.saturating_sub(1)),
                    "Shift + ↑ · Move step up",
                );
                button(
                    ui,
                    "↓",
                    Edit::Move(step, step + 1),
                    "Shift + ↓ · Move step down",
                );
                button(ui, "Repeat", Edit::Repeat, "D · Repeat this step");
                button(
                    ui,
                    "Make unique",
                    Edit::Unique,
                    "U · Copy a shared pattern for this step only",
                );
                button(ui, "Remove", Edit::Remove, "Delete · Remove this step");
                if ui
                    .button("Edit")
                    .on_hover_text("E · Open this step in the editor")
                    .clicked()
                {
                    open = Some(self.song.order[step]);
                }
            });
            let (header, _) =
                ui.allocate_exact_size(vec2(ui.available_width() - 7., 18.), Sense::hover());
            for (x, name) in [
                (12., "STEP"),
                (62., "PAT"),
                (107., "ROWS"),
                (header.width() - 151., "START"),
                (header.width() - 73., "LENGTH"),
            ] {
                caption(
                    ui.painter(),
                    header.left_center() + vec2(x, 0.),
                    name,
                    11.,
                    MUTED,
                );
            }
            let height = ui.available_height() - 25.;
            ui.allocate_ui(vec2(ui.available_width(), height), |ui| {
                list(
                    ui,
                    "steps",
                    39.,
                    self.song.order.len(),
                    step,
                    &mut selection.reveal_step,
                    |ui, n| {
                        let pat = self.song.order[n];
                        let rows = self.song.patterns[pat].length();
                        let playing = live.is_some_and(|(position, _)| position == n);
                        let (r, response) =
                            card(ui, 39., step == n, playing, Sense::click_and_drag());
                        let p = ui.painter();
                        let at = |x| r.left_center() + vec2(x, 0.);
                        caption(
                            p,
                            at(12.),
                            format!("{n:03X}"),
                            13.,
                            if playing {
                                AQUA
                            } else if step == n {
                                LIME
                            } else {
                                MUTED
                            },
                        );
                        caption(p, at(62.), format!("{pat:02X}"), 15., color(pat));
                        if pat == source {
                            p.rect_filled(
                                Rect::from_center_size(at(54.), vec2(3., 17.)),
                                1.,
                                color(pat),
                            );
                        }
                        caption(p, at(107.), format!("{rows:3}"), 12., MUTED);
                        let thumb =
                            Rect::from_min_max(r.min + vec2(148., 6.), r.max - vec2(160., 6.));
                        if thumb.width() > 44. {
                            preview(p, thumb, &self.song.patterns[pat], color(pat));
                        }
                        caption(
                            p,
                            at(r.width() - 151.),
                            duration(&self.song, offsets[n]),
                            12.,
                            Color32::WHITE,
                        );
                        caption(
                            p,
                            at(r.width() - 73.),
                            duration(&self.song, rows),
                            12.,
                            MUTED,
                        );
                        if let Some((_, row)) = live.filter(|_| playing) {
                            let w = (row + 1).min(rows) as f32 / rows as f32 * r.width();
                            p.rect_filled(
                                Rect::from_min_size(r.left_bottom() - vec2(0., 3.), vec2(w, 3.)),
                                2.,
                                AQUA,
                            );
                        }
                        if response.clicked() {
                            selection.step = n;
                            if response.double_clicked() {
                                open = Some(pat);
                            }
                        }
                        response.dnd_set_drag_payload(DragStep(n));
                        if let Some(from) = response.dnd_hover_payload::<DragStep>()
                            && from.0 != n
                        {
                            let y = if from.0 < n { r.bottom() } else { r.top() };
                            p.hline(r.x_range(), y, Stroke::new(2_f32, LIME));
                        }
                        if let Some(pattern) = response.dnd_hover_payload::<DragPattern>() {
                            let below = ui.input(|i| {
                                i.pointer
                                    .hover_pos()
                                    .is_some_and(|pos| pos.y >= r.center().y)
                            });
                            let y = if below { r.bottom() } else { r.top() };
                            p.hline(r.x_range(), y, Stroke::new(3_f32, color(pattern.0)));
                            if response.dnd_release_payload::<DragPattern>().is_some() {
                                edit = Some(Edit::DropAt(pattern.0, n + usize::from(below)));
                            }
                        } else if let Some(from) = response.dnd_release_payload::<DragStep>() {
                            edit = Some(Edit::Move(from.0, n));
                        }
                        response
                            .on_hover_cursor(CursorIcon::Grab)
                            .on_hover_text("Drag to reorder · Double-click to edit this pattern");
                    },
                );
            });
            if let Some(pattern) = open {
                self.select_pool(pattern);
                self.view = View::Pattern;
            }
            label(
                ui,
                "↑ ↓ Select   Shift + ↑ ↓ Move   Enter Insert   D Repeat",
            );
        });
        if undo {
            self.undo();
            selection.step = selection.step.min(self.song.order.len() - 1);
            selection.reveal_step = true;
            selection.reveal_pattern = true;
        } else if let Some(cmd) =
            edit.filter(|e| e.enabled(&self.song, self.pattern, selection.step))
        {
            self.remember();
            let (pat, step) = cmd.apply(&mut self.song, self.pattern, selection.step);
            if pat != self.pattern {
                self.select_pool(pat);
                selection.reveal_pattern = true;
            }
            selection.step = step;
            selection.reveal_step = true;
            self.change();
        }
        selection.visible_source = Some(self.pattern);
        ui.data_mut(|d| d.insert_temp(id, selection));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_keep_source_and_destination_independent() {
        let mut s = Song::blank();
        let selection = Edit::New.apply(&mut s, 0, 0);
        assert_eq!(selection, (1, 1));
        assert_eq!(s.order, [0, 1]);
        assert_eq!(Edit::Insert.apply(&mut s, 1, 0), (1, 1));
        assert_eq!(s.order, [0, 1, 1]);
        assert_eq!(Edit::Repeat.apply(&mut s, 0, 1), (0, 2));
        assert_eq!(s.order, [0, 1, 1, 1]);
        assert_eq!(Edit::Move(0, 3).apply(&mut s, 1, 0), (1, 3));
        assert_eq!(s.order, [1, 1, 1, 0]);
        assert_eq!(Edit::Move(3, 1).apply(&mut s, 1, 3), (1, 1));
        assert_eq!(s.order, [1, 0, 1, 1]);
        assert_eq!(Edit::Replace.apply(&mut s, 0, 3), (0, 3));
        assert_eq!(s.order, [1, 0, 1, 0]);
        assert_eq!(Edit::Remove.apply(&mut s, 0, 3), (0, 2));
        assert_eq!(s.order, [1, 0, 1]);
        s.validate().unwrap();
    }

    #[test]
    fn duplicate_is_independent_and_master_rows_determine_times() {
        let mut s = Song::blank();
        s.bpm = 120.;
        s.ticks = 6;
        s.patterns[0].rows[0][0].note = Some(60);
        s.patterns[0].track_lengths[0] = 5;
        s.patterns[0].note_columns[0] = 3;
        assert_eq!(Edit::Duplicate.apply(&mut s, 0, 0), (1, 1));
        assert_eq!(s.order, [0, 1]);
        assert_eq!(s.patterns[1].track_length(0), 5);
        assert_eq!(s.patterns[1].note_columns[0], 3);
        assert_eq!(s.patterns[1].rows[0][0].note, Some(60));
        s.patterns[1].rows[0][0].note = Some(63);
        assert_eq!(s.patterns[0].rows[0][0].note, Some(60));
        s.patterns[1].resize(16, 0, 48);
        s.order = vec![0, 1, 1];
        assert_eq!(starts(&s), [0, 32, 48, 64]);
        assert_eq!(duration(&s, 64), "0:08.0");
        assert_eq!(duration(&s, 480), "1:00.0");
    }

    #[test]
    fn pool_drops_preserve_source_and_unique_only_detaches_one_step() {
        let mut s = Song::blank();
        Edit::New.apply(&mut s, 0, 0);
        assert_eq!(Edit::DropAt(1, 0).apply(&mut s, 0, 0), (0, 0));
        assert_eq!(Edit::DropAt(1, 1).apply(&mut s, 0, 0), (0, 1));
        assert_eq!(s.order, [1, 1, 0, 1]);
        s.patterns[1].rows[0][0].note = Some(48);
        assert!(!Edit::Unique.enabled(&s, 1, 2));
        assert_eq!(Edit::Unique.apply(&mut s, 0, 1), (2, 1));
        assert_eq!(s.order, [1, 2, 0, 1]);
        assert_eq!(s.patterns[2].rows[0][0].note, Some(48));
        s.patterns[2].rows[0][0].note = Some(60);
        assert_eq!(s.patterns[1].rows[0][0].note, Some(48));
        assert!(!Edit::DropAt(3, 0).enabled(&s, 0, 0));
        assert!(!Edit::DropAt(0, 5).enabled(&s, 0, 0));
        s.validate().unwrap();
    }

    #[test]
    fn disable_invalid_or_no_op_changes() {
        let mut s = Song::blank();
        for action in [
            Edit::Remove,
            Edit::Move(0, 0),
            Edit::Move(0, 1),
            Edit::Replace,
        ] {
            assert!(!action.enabled(&s, 0, 0));
        }
        s.order = vec![0; LIMIT];
        for action in [
            Edit::New,
            Edit::Duplicate,
            Edit::Insert,
            Edit::Append,
            Edit::Repeat,
            Edit::DropAt(0, 0),
        ] {
            assert!(!action.enabled(&s, 0, 0));
        }
        s.patterns.resize_with(256, || Pattern::new(1, 16));
        assert!(!Edit::New.enabled(&s, 0, 0));
        assert!(!Edit::Duplicate.enabled(&s, 0, 0));
        assert!(!Edit::Unique.enabled(&s, 0, 0));
    }
}
