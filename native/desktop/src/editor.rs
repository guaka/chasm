use super::*;
const KEYS: [Key; 32] = {
    use Key::*;
    [
        Z,
        S,
        X,
        D,
        C,
        V,
        G,
        B,
        H,
        N,
        J,
        M,
        Q,
        Num2,
        W,
        Num3,
        E,
        R,
        Num5,
        T,
        Num6,
        Y,
        Num7,
        U,
        I,
        Num9,
        O,
        Num0,
        P,
        OpenBracket,
        Equals,
        CloseBracket,
    ]
};
const HEX: [Key; 16] = {
    use Key::*;
    [
        Num0, Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9, A, B, C, D, E, F,
    ]
};
const ROW: f32 = 21.;
// Session field ids 0..=4 must stay stable even as visible columns change.
const FIELD_ORDER: [usize; 7] = [0, 5, 6, 7, 2, 3, 4];
const HEADINGS: [&str; 8] = ["NTE", "", "VL", "FX", "VV", "N2", "N3", "N4"];
const WIDTHS: [f32; 8] = [36., 29., 29., 29., 34., 36., 36., 36.];

fn note_field(field: usize) -> bool {
    matches!(field, 0 | 5..=7)
}
fn note_at(cell: &Cell, field: usize) -> Option<u8> {
    if field == 0 {
        cell.note
    } else {
        cell.extra_notes[field - 5]
    }
}
fn set_note(cell: &mut Cell, field: usize, note: Option<u8>) {
    if field == 0 {
        cell.primary_only = false;
        cell.note = note;
    } else {
        cell.extra_notes[field - 5] = note;
    }
}
fn note_count(cell: &Cell) -> u8 {
    cell.extra_notes
        .iter()
        .rposition(Option::is_some)
        .map_or(1, |i| i as u8 + 2)
}
fn has_pitch(cell: &Cell) -> bool {
    std::iter::once(cell.note)
        .chain(cell.extra_notes)
        .flatten()
        .any(|n| n != OFF)
}

struct Lane {
    left: f32,
    width: f32,
    columns: u8,
    required: u8,
    instrument: Option<usize>,
    fields: Vec<(usize, f32)>,
}
impl Lane {
    fn new(pattern: &Pattern, ch: usize, left: f32) -> Self {
        let mut instrument = None;
        let mut mixed = false;
        let mut required = 1;
        for row in pattern.rows.iter().take(pattern.track_length(ch)) {
            let cell = &row[ch];
            required = required.max(note_count(cell));
            if has_pitch(cell) {
                mixed |= instrument.is_some_and(|id| id != cell.instrument);
                instrument = Some(cell.instrument);
            }
        }
        let columns = pattern.note_columns[ch].max(required);
        let mut width = 0.;
        let mut fields = Vec::with_capacity(8);
        for id in FIELD_ORDER {
            if id >= 5 && id >= 4 + columns as usize {
                continue;
            }
            fields.push((id, width));
            width += WIDTHS[id];
        }
        Self {
            left,
            width,
            columns,
            required,
            instrument: instrument.filter(|_| !mixed),
            fields,
        }
    }
    fn hit(&self, x: f32) -> Option<usize> {
        let local = x - self.left;
        self.fields
            .iter()
            .find(|&&(id, offset)| local >= offset && local < offset + WIDTHS[id])
            .map(|v| v.0)
    }
    fn instrument_for(&self, cell: &Cell, ch: usize) -> usize {
        if has_pitch(cell) {
            cell.instrument
        } else {
            self.instrument.unwrap_or(ch)
        }
    }
}

#[derive(Default)]
struct TransposeGesture {
    last: f64,
    remainder: f32,
    revision: Option<u64>,
}

#[derive(Default)]
pub struct Cursor {
    pub(super) row: usize,
    pub(super) ch: usize,
    pub(super) field: usize,
    anchor: Option<(usize, usize)>,
    digit: Option<u8>,
    scroll: bool,
    transpose: TransposeGesture,
    pub held: Option<(Key, f64)>,
}
impl Cursor {
    pub(super) fn reconcile(&mut self, pattern: &Pattern) {
        let lane = Lane::new(pattern, self.ch, 0.);
        self.check_field(&lane);
    }
    fn check_field(&mut self, lane: &Lane) {
        if !lane.fields.iter().any(|v| v.0 == self.field) {
            self.field = 0;
            self.held = None;
            self.digit = None;
        }
    }
    fn horizontal(&mut self, pattern: &Pattern, right: bool) {
        let lane = Lane::new(pattern, self.ch, 0.);
        self.check_field(&lane);
        let i = lane.fields.iter().position(|v| v.0 == self.field).unwrap();
        let tracks = pattern.rows[0].len();
        if right && i + 1 == lane.fields.len() {
            self.ch = (self.ch + 1) % tracks;
            self.field = 0;
        } else if !right && i == 0 {
            self.ch = (self.ch + tracks - 1) % tracks;
            self.field = 4;
        } else {
            self.field = lane.fields[if right { i + 1 } else { i - 1 }].0;
        }
    }

    fn bounds(&self) -> (usize, usize, usize, usize) {
        let (r, t) = self.anchor.unwrap_or((self.row, self.ch));
        (
            r.min(self.row),
            r.max(self.row),
            t.min(self.ch),
            t.max(self.ch),
        )
    }
    pub(super) fn select(&mut self, shift: bool) {
        if !shift {
            self.anchor = None;
        } else {
            self.anchor.get_or_insert((self.row, self.ch));
        }
        self.transpose = TransposeGesture::default();
        self.digit = None;
        self.scroll = true;
    }
}
pub(super) fn effect_name(fx: u8) -> String {
    match fx {
        RETRIG | LOCAL_LOOP | MIDI_MACRO | SPECIAL => format!(" {}", char::from(fx)),
        _ => format!("{fx:02X}"),
    }
}

pub(super) fn note_name(n: Option<u8>) -> String {
    match n {
        None => "...".into(),
        Some(OFF) => "===".into(),
        Some(k) => format!(
            "{}{}",
            [
                "C-", "C#", "D-", "D#", "E-", "F-", "F#", "G-", "G#", "A-", "A#", "B-"
            ][k as usize % 12],
            k as i16 / 12 - 1
        ),
    }
}
const BLOCK_PREFIX: &str = "Chasm pattern v1\n";

fn read_block(text: &str) -> Option<Vec<Vec<Cell>>> {
    if text.len() > 4 * 1024 * 1024 {
        return None;
    }
    let block: Vec<Vec<Cell>> = serde_json::from_str(text.strip_prefix(BLOCK_PREFIX)?).ok()?;
    let width = block.first()?.len();
    (block.len() <= 256
        && (1..=MAX_TRACKS).contains(&width)
        && block.iter().all(|row| {
            row.len() == width
                && row.iter().all(|c| {
                    c.volume < 128
                        && c.note
                            .into_iter()
                            .chain(c.extra_notes.into_iter().flatten())
                            .all(|n| n <= OFF)
                })
        }))
    .then_some(block)
}

impl App {
    pub fn keys(&mut self, ctx: &Context) {
        let now = ctx.input(|i| i.time);
        let mut events = ctx.input(|i| i.events.clone()).into_iter().peekable();
        while let Some(event) = events.next() {
            match event {
                // egui has no asterisk key. The keypad emits only text, while
                // Shift+8 also emits a physical digit event before that text.
                Event::Text(text) if self.view == View::Pattern && text == "*" => {
                    self.cursor.held = None;
                    self.edit(Key::Plus, false, false);
                }
                Event::Copy if self.view == View::Pattern => self.copy(ctx),
                Event::Cut if self.view == View::Pattern => {
                    self.copy(ctx);
                    self.erase();
                }
                Event::Paste(text) if self.view == View::Pattern => {
                    if text.is_empty() {
                        self.paste();
                    } else if let Some(block) = read_block(&text) {
                        self.clip = block;
                        self.paste();
                    } else {
                        self.status = "Clipboard contains no Chasm pattern cells".into();
                    }
                }
                Event::Key {
                    key,
                    modifiers: m,
                    pressed: true,
                    repeat,
                    ..
                } => {
                    if self.view == View::Pattern
                        && matches!(events.peek(),Some(Event::Text(text)) if text=="*")
                    {
                        continue;
                    }
                    if !repeat {
                        self.cursor.held = None;
                    }
                    let key = if m.command && !m.shift && !m.alt {
                        match key {
                            Key::Num1 => Key::F1,
                            Key::Num2 => Key::F2,
                            Key::Num3 => Key::F3,
                            Key::Num4 => Key::F4,
                            Key::Num5 => Key::F5,
                            Key::Num6 => Key::F6,
                            Key::Num7 => Key::F7,
                            Key::Num8 => Key::F8,
                            Key::Num9 => Key::F9,
                            Key::Num0 => Key::F10,
                            other => other,
                        }
                    } else {
                        key
                    };
                    if m.command
                        && !matches!(
                            key,
                            Key::F1
                                | Key::F2
                                | Key::F3
                                | Key::F4
                                | Key::F5
                                | Key::F6
                                | Key::F7
                                | Key::F8
                                | Key::F9
                                | Key::F10
                        )
                    {
                        match key {
                            Key::C if self.view == View::Pattern && !repeat => self.copy(ctx),
                            Key::V if self.view == View::Pattern && !repeat => self.paste(),
                            Key::Z => self.undo(),
                            Key::S if !repeat => {
                                self.file(if m.shift { "Save As" } else { "Save" })
                            }
                            Key::O => self.file("Open"),
                            Key::N => self.file("New"),
                            _ => {}
                        }
                        continue;
                    }
                    match key {
                        Key::F1 => self.view = View::Help,
                        Key::F2 => self.view = View::Pattern,
                        Key::F3 => self.view = View::Mixer,
                        Key::F4 => self.view = View::Samples,
                        Key::F6 => self.view = View::Order,
                        Key::F7 => self.view = View::Visuals,
                        Key::F9 => self.view = View::Video,
                        Key::F10 => self.view = View::Midi,
                        Key::F5 => self.play(),
                        Key::F8 => self.player.stop(),
                        Key::Space if !repeat => {
                            if self.player.position().is_some() {
                                self.player.stop()
                            } else {
                                self.play()
                            }
                        }
                        _ if self.view == View::Pattern => {
                            // macOS may consume native letter repeats for accent menus.
                            // Use the physical hold duration and ignore OS repeat events.
                            if note_field(self.cursor.field)
                                && (KEYS.contains(&key) || key == Key::Period)
                            {
                                if !repeat {
                                    self.edit(key, m.shift, false);
                                    self.cursor.held = Some((key, now + 0.32));
                                }
                            } else {
                                self.edit(key, m.shift, repeat);
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        if let Some((key, deadline)) = self.cursor.held {
            let active = ctx.input(|i| {
                i.focused && i.key_down(key) && !i.modifiers.command && !i.pointer.any_down()
            });
            if !active || self.view != View::Pattern || self.confirm.is_some() {
                self.cursor.held = None;
            } else if now >= deadline {
                self.edit(key, false, false);
                self.cursor.held = Some((key, now + 0.075));
                ctx.request_repaint_after(Duration::from_millis(75));
            } else {
                ctx.request_repaint_after(Duration::from_secs_f64(deadline - now));
            }
        }
    }
    // Consume the original wheel events before egui converts Cmd-scroll to zoom.
    pub(super) fn transpose_scroll(&mut self, input: &mut RawInput) {
        if self.cursor.anchor.is_none() {
            return;
        }
        let mut steps = 0.;
        input.events.retain(|event| {
            let Event::MouseWheel {
                unit,
                delta,
                modifiers,
            } = event
            else {
                return true;
            };
            if !modifiers.command || delta.y == 0. {
                return true;
            }
            steps += match unit {
                MouseWheelUnit::Point => delta.y / 14.,
                MouseWheelUnit::Line => delta.y,
                MouseWheelUnit::Page => delta.y.signum(),
            };
            false
        });
        if steps == 0. {
            return;
        }
        let now = input.time.unwrap_or_default();
        let gesture = &mut self.cursor.transpose;
        if now - gesture.last > 0.35 || gesture.revision.is_some_and(|r| r != self.revision) {
            *gesture = TransposeGesture::default();
        }
        gesture.last = now;
        if steps * gesture.remainder < 0. {
            gesture.remainder = 0.;
        }
        gesture.remainder += steps;
        let shift = gesture.remainder.trunc() as i16;
        gesture.remainder = gesture.remainder.fract();
        if shift == 0 {
            return;
        }

        let (a, b, c, d) = self.cursor.bounds();
        let pattern = &self.song.patterns[self.pattern];
        // Limit the whole block together so chords keep their intervals.
        let mut amount = shift;
        let mut notes = Vec::new();
        for r in a..=b {
            for ch in c..=d {
                if r >= pattern.track_length(ch) {
                    continue;
                }
                for field in [0, 5, 6, 7] {
                    if let Some(n @ 0..=127) = note_at(&pattern.rows[r][ch], field) {
                        notes.push((r, ch, field, n));
                        amount = amount.clamp(-i16::from(n), 127 - i16::from(n));
                    }
                }
            }
        }
        if amount == 0 || notes.is_empty() {
            return;
        }
        if self.cursor.transpose.revision.is_none() {
            self.remember();
        }
        for (r, ch, field, n) in notes {
            set_note(
                &mut self.song.patterns[self.pattern].rows[r][ch],
                field,
                Some((i16::from(n) + amount) as u8),
            );
        }
        self.cursor.held = None;
        self.change();
        self.cursor.transpose.revision = Some(self.revision);
    }

    pub(super) fn track_sound(&self) -> usize {
        let pattern = &self.song.patterns[self.pattern];
        let ch = self.cursor.ch;
        Lane::new(pattern, ch, 0.).instrument_for(&pattern.rows[self.cursor.row][ch], ch)
    }

    pub(super) fn reset_pattern_cursor(&mut self) {
        self.cursor = Cursor {
            ch: self.cursor.ch.min(self.song.tracks.len() - 1),
            ..Default::default()
        };
    }

    fn copy(&mut self, ctx: &Context) {
        self.cursor.held = None;
        let (a, b, c, d) = self.cursor.bounds();
        self.clip = self.song.patterns[self.pattern].rows[a..=b]
            .iter()
            .map(|r| r[c..=d].to_vec())
            .collect();
        ctx.copy_text(format!(
            "{BLOCK_PREFIX}{}",
            serde_json::to_string(&self.clip).unwrap()
        ));
        self.status = format!("Copied {} × {} cells", b - a + 1, d - c + 1);
    }
    fn paste(&mut self) {
        if self.clip.is_empty() {
            return;
        }
        self.cursor.held = None;
        self.cursor.digit = None;
        let (row, _, first, _) = self.cursor.bounds();
        self.remember();
        let pattern = &mut self.song.patterns[self.pattern];
        // Resolve once before overwriting any of the destination's notes.
        let lanes: Vec<_> = (first..self.song.tracks.len())
            .take(self.clip[0].len())
            .map(|ch| Lane::new(pattern, ch, 0.))
            .collect();
        for (r, data) in (row..pattern.rows.len()).zip(&self.clip) {
            for (ch, src) in (first..self.song.tracks.len()).zip(data) {
                if r < pattern.track_length(ch) {
                    let lane = &lanes[ch - first];
                    let mut cell = *src;
                    // Preserve existing sound assignments on mixed legacy tracks.
                    cell.instrument = lane.instrument_for(&pattern.rows[r][ch], ch);
                    pattern.rows[r][ch] = cell;
                    pattern.note_columns[ch] = pattern.note_columns[ch].max(note_count(src));
                }
            }
        }
        self.status = format!(
            "Pasted {} × {} cells",
            self.clip.len().min(pattern.rows.len() - row),
            lanes.len()
        );
        self.change();
    }
    fn erase(&mut self) {
        self.remember();
        let (a, b, c, d) = self.cursor.bounds();
        for row in &mut self.song.patterns[self.pattern].rows[a..=b] {
            for (ch, cell) in row.iter_mut().enumerate().take(d + 1).skip(c) {
                *cell = Cell {
                    instrument: ch,
                    ..Default::default()
                };
            }
        }
        self.change();
    }
    fn edit(&mut self, key: Key, shift: bool, repeat: bool) {
        use Key::*;
        let pattern = &self.song.patterns[self.pattern];
        let last = pattern.track_length(self.cursor.ch) - 1;
        let tracks = self.song.tracks.len();
        let c = &mut self.cursor;
        match key {
            ArrowDown | Enter | ArrowUp | PageUp | PageDown | Home | End | ArrowLeft
            | ArrowRight | Tab => {
                c.select(shift && key != Tab);
                match key {
                    ArrowDown | Enter => c.row = (c.row + 1).min(last),
                    ArrowUp => c.row = c.row.saturating_sub(1),
                    PageDown => c.row = (c.row + 16).min(last),
                    PageUp => c.row = c.row.saturating_sub(16),
                    Home => c.row = 0,
                    End => c.row = last,
                    Tab => {
                        c.ch = (c.ch + if shift { tracks - 1 } else { 1 }) % tracks;
                        c.field = 0;
                    }
                    _ => c.horizontal(pattern, key == ArrowRight),
                }
                c.row = c.row.min(pattern.track_length(c.ch) - 1);
                return;
            }
            Slash | Minus => {
                self.octave = self.octave.saturating_sub(1);
                return;
            }
            Plus => {
                self.octave = (self.octave + 1).min(8);
                return;
            }
            Delete | Backspace => {
                self.erase();
                self.cursor.digit = None;
                return;
            }
            Escape => {
                c.select(false);
                return;
            }
            _ => {}
        }
        if repeat {
            return;
        }
        let (row, ch, field) = (c.row, c.ch, c.field);
        let mut cell = self.song.patterns[self.pattern].rows[row][ch];
        let command = field == 3 && matches!(key, Q | L | Z | S);
        if command {
            cell.fx = match key {
                Q => RETRIG,
                Z => MIDI_MACRO,
                S => SPECIAL,
                _ => LOCAL_LOOP,
            };
            cell.value = 0;
        } else if matches!(field, 3 | 4) && key == Period {
            cell.fx = 0;
            cell.value = 0;
        } else if note_field(field) && key == Period {
            set_note(&mut cell, field, None);
        } else if note_field(field) {
            let n = if key == Semicolon {
                OFF
            } else if let Some(k) = KEYS.iter().position(|k| *k == key) {
                let note = 12 * (self.octave + 1) + k as u8;
                if note > 127 {
                    return;
                }
                note
            } else {
                return;
            };
            // The whole chord shares its instrument and velocity.
            if n != OFF && !has_pitch(&cell) {
                cell.instrument = self.track_sound();
            }
            if field == 0 && n == OFF {
                cell.extra_notes = [None; 3];
            } else if field != 0 && n != OFF && cell.note == Some(OFF) {
                cell.note = None;
            }
            set_note(&mut cell, field, Some(n));
            if n != OFF {
                self.player.preview_note(cell.instrument, n);
            }
        } else if let Some(d) = HEX.iter().position(|k| *k == key) {
            let Some(high) = c.digit.take() else {
                c.digit = Some(d as u8);
                return;
            };
            let byte = high * 16 + d as u8;
            match field {
                2 => cell.volume = byte.min(127),
                3 => cell.fx = byte,
                _ => cell.value = byte,
            }
        } else {
            return;
        }
        // One undo restores every row written by a continuous hold.
        if self.cursor.held.is_none() {
            self.remember();
        }
        self.song.patterns[self.pattern].rows[row][ch] = cell;
        self.cursor.select(false);
        if command {
            self.cursor.field = 4;
        } else {
            if field == 4 && matches!(cell.fx, RETRIG | LOCAL_LOOP | MIDI_MACRO | SPECIAL) {
                self.cursor.field = 3;
            }
            self.cursor.row = (row + self.step) % (last + 1);
        }
        self.change();
    }
    pub(super) fn add_track_button(&mut self, ui: &mut Ui) -> bool {
        let limit = self.song.track_limit();
        if ui
            .add_enabled(limit.is_none(), Button::new("+ Track"))
            .on_hover_text("Add an empty track to every pattern. Choose its sound in F2.")
            .on_disabled_hover_text(limit.unwrap_or_default())
            .clicked()
        {
            self.add_track();
            return true;
        }
        false
    }

    pub(super) fn add_track(&mut self) {
        if self.song.track_limit().is_some() {
            return;
        }
        self.remember();
        let ch = self.song.add_track().expect("checked track capacity");
        self.cursor = Cursor {
            ch,
            row: self
                .cursor
                .row
                .min(self.song.patterns[self.pattern].length() - 1),
            scroll: true,
            ..Default::default()
        };
        self.mixer_track = ch;
        self.master_rack = false;
        self.status = format!("Added track {ch:02X} · Choose a sound in F2");
        self.change();
    }

    pub fn grid(&mut self, ui: &mut Ui) {
        let pos = self.player.position();
        if let Some((p, _)) = pos
            && self.follow
            && self.queued_pattern.is_none()
            && p != self.pattern
            && p < self.song.patterns.len()
        {
            self.pattern = p;
            self.reset_pattern_cursor();
        }
        ui.horizontal_wrapped(|ui| {
            label(ui, "PAT");
            let old = self.pattern;
            ui.add(
                DragValue::new(&mut self.pattern)
                    .range(0..=self.song.patterns.len() - 1)
                    .hexadecimal(2, false, true),
            );
            if self.pattern != old {
                self.reset_pattern_cursor();
                self.follow = false;
            }
            self.new_pattern_button(ui);
            self.add_track_button(ui);
            let ch = self.cursor.ch;
            let mut n = self.song.patterns[self.pattern].length();
            let mut len = self.song.patterns[self.pattern].track_lengths[ch];
            label(ui, "ROWS");
            let resized = ui.add(DragValue::new(&mut n).range(1..=256)).changed();
            label(ui, format!("TRK {ch:02X} LEN"));
            let resized_track = ui.add(DragValue::new(&mut len).range(0..=256)
                .custom_formatter(|n,_| if n == 0. { "Auto".into() } else { format!("{n:.0}") }))
                .on_hover_text("0 follows pattern length. Set 1–256 rows to cycle independently across repeats.").changed();
            if resized || resized_track {
                self.remember();
                let p = &mut self.song.patterns[self.pattern];
                p.resize(n, ch, len);
                self.cursor.row = self.cursor.row.min(p.track_length(ch) - 1);
                self.cursor.select(false);
                self.change();
            }
            label(ui, "OCT");
            ui.add(DragValue::new(&mut self.octave).range(0..=8));
            label(ui, "STEP");
            ui.add(DragValue::new(&mut self.step).range(0..=16));
            ui.checkbox(&mut self.follow, "Follow");
            if ui.small_button("Copy").clicked() {
                self.copy(ui.ctx());
            }
            if ui.small_button("Paste").clicked() {
                self.paste();
            }
            if ui.small_button("Undo").clicked() {
                self.undo();
            }
        });
        ui.add_space(4.);
        let pattern = &self.song.patterns[self.pattern];
        let rows = &pattern.rows;
        let playheads: [usize; MAX_TRACKS] = std::array::from_fn(|ch| self.player.track_row(ch));
        let mut width = 42.;
        let lanes: Vec<_> = (0..self.song.tracks.len())
            .map(|ch| {
                let lane = Lane::new(pattern, ch, width - 42.);
                width += lane.width;
                lane
            })
            .collect();
        self.cursor.check_field(&lanes[self.cursor.ch]);
        let mut resize_notes = None;
        let mut changed = false;
        ScrollArea::both()
            .auto_shrink([false, false])
            .show_viewport(ui, |ui, viewport| {
                let (rect, response) = ui.allocate_exact_size(
                    vec2(width, 47. + rows.len() as f32 * ROW),
                    Sense::click_and_drag(),
                );
                let origin = rect.min + vec2(42., 47.);
                let head = rect.min.y + viewport.min.y;
                let paint = ui.painter();
                let first = (viewport.min.y / ROW) as usize;
                let last = ((viewport.max.y / ROW).ceil() as usize).min(rows.len());
                let (a, b, c, d) = self.cursor.bounds();
                let focus = |row, ch: usize| {
                    Rect::from_min_size(
                        origin + vec2(lanes[ch].left, row as f32 * ROW),
                        vec2(lanes[ch].width, ROW),
                    )
                };
                if self.cursor.scroll {
                    ui.scroll_to_rect(
                        focus(self.cursor.row, self.cursor.ch).expand2(vec2(0., 49.)),
                        None,
                    );
                    self.cursor.scroll = false;
                } else if self.follow
                    && let Some((p, _)) = pos
                    && p == self.pattern
                {
                    let f = focus(playheads[self.cursor.ch], self.cursor.ch);
                    if f.top() < head + 47. || f.bottom() > ui.clip_rect().bottom() {
                        ui.scroll_to_rect(f, Some(Align::Center));
                    }
                }
                if (response.clicked() || response.dragged())
                    && let Some(point) = response.interact_pointer_pos()
                    && point.y >= head + 47.
                    && let Some((ch, field)) = lanes.iter().enumerate().find_map(|(ch, lane)| {
                        lane.hit(point.x - origin.x).map(|field| (ch, field))
                    })
                {
                    let row = (((point.y - origin.y) / ROW) as usize).min(rows.len() - 1);
                    if response.drag_started()
                        && let Some(start) = ui.input(|i| i.pointer.press_origin())
                        && start.x >= origin.x
                        && start.y >= head + 47.
                        && let Some(start_ch) = lanes
                            .iter()
                            .position(|lane| lane.hit(start.x - origin.x).is_some())
                    {
                        let start_row = ((start.y - origin.y) / ROW) as usize;
                        self.cursor.anchor =
                            Some((start_row.min(pattern.track_length(start_ch) - 1), start_ch));
                    }
                    self.cursor
                        .select(response.dragged() || ui.input(|i| i.modifiers.shift));
                    self.cursor.scroll = false;
                    self.cursor.row = row.min(pattern.track_length(ch) - 1);
                    self.cursor.ch = ch;
                    self.cursor.field = field;
                }
                for (r, row) in rows.iter().enumerate().take(last).skip(first) {
                    let y = origin.y + r as f32 * ROW;
                    let playing = pos == Some((self.pattern, r));
                    let bg = if r % 4 == 0 {
                        Color32::from_rgb(32, 39, 51)
                    } else if r % 2 == 0 {
                        Color32::from_rgb(21, 25, 32)
                    } else {
                        INK
                    };
                    paint.rect_filled(
                        Rect::from_min_size(pos2(rect.min.x, y), vec2(width, ROW)),
                        0.,
                        bg,
                    );
                    paint.text(
                        pos2(rect.min.x + 8., y + 10.),
                        Align2::LEFT_CENTER,
                        format!("{r:02X}"),
                        FontId::monospace(13.),
                        if playing {
                            LIME
                        } else if r % 4 == 0 {
                            AQUA
                        } else {
                            MUTED
                        },
                    );
                    for (ch, cell) in row.iter().enumerate() {
                        let f = focus(r, ch);
                        if !ui.is_rect_visible(f) {
                            continue;
                        }
                        if (a..=b).contains(&r) && (c..=d).contains(&ch) {
                            paint.rect_filled(f, 0., Color32::from_rgb(39, 62, 73));
                        }
                        if r >= pattern.track_length(ch) {
                            paint.rect_filled(f, 0., Color32::from_rgb(11, 14, 19));
                            continue;
                        }
                        if pos.is_some_and(|(p, _)| p == self.pattern) && playheads[ch] == r {
                            paint.rect_filled(f, 0., Color32::from_rgb(50, 72, 48));
                            paint.vline(f.left() + 1., f.y_range(), Stroke::new(2.0_f32, LIME));
                        }
                        let empty = cell.note.is_none() && note_count(cell) == 1 && cell.fx == 0;
                        for &(k, offset) in &lanes[ch].fields {
                            let selected = r == self.cursor.row
                                && ch == self.cursor.ch
                                && k == self.cursor.field;
                            let x = f.left() + offset;
                            if selected {
                                paint.rect_filled(
                                    Rect::from_min_size(pos2(x, y), vec2(WIDTHS[k] - 2., ROW)),
                                    2.,
                                    LIME,
                                );
                            }
                            let blank = match k {
                                0 | 5..=7 => note_at(cell, k).is_none(),
                                2 => empty && cell.volume == 100,
                                _ => cell.fx == 0 && cell.value == 0,
                            };
                            let color = if selected {
                                INK
                            } else if self.song.tracks[ch].mute || blank {
                                Color32::from_rgb(74, 85, 101)
                            } else {
                                [
                                    LIME,
                                    AQUA,
                                    Color32::LIGHT_GRAY,
                                    PEACH,
                                    PEACH,
                                    LIME,
                                    LIME,
                                    LIME,
                                ][k]
                            };
                            let text = if selected && let Some(digit) = self.cursor.digit {
                                format!("{digit:X}_")
                            } else if k == 0 && cell.primary_only && cell.note == Some(OFF) {
                                "=1=".into()
                            } else if note_field(k) {
                                note_name(note_at(cell, k))
                            } else if blank && !selected {
                                "..".into()
                            } else {
                                match k {
                                    2 => format!("{:02X}", cell.volume),
                                    3 => effect_name(cell.fx),
                                    _ => format!("{:02X}", cell.value),
                                }
                            };
                            paint.text(
                                pos2(x + 4., y + 10.),
                                Align2::LEFT_CENTER,
                                text,
                                FontId::monospace(13.),
                                color,
                            );
                        }
                    }
                }
                paint.rect_filled(
                    Rect::from_min_size(pos2(rect.min.x, head), vec2(width, 47.)),
                    0.,
                    PANEL,
                );
                for (ch, t) in self.song.tracks.iter_mut().enumerate() {
                    let lane = &lanes[ch];
                    let x = origin.x + lane.left;
                    let column =
                        Rect::from_min_max(pos2(x, head), pos2(x + lane.width, rect.bottom()));
                    self.picture_drop.track(ui, ch, column);
                    paint.vline(
                        x - 1.,
                        head..=rect.bottom(),
                        Stroke::new(1.0_f32, Color32::from_gray(49)),
                    );
                    let name_width = lane.width
                        - 50.
                        - if lane.columns == 1 || lane.columns == 4 {
                            22.
                        } else {
                            44.
                        };
                    let name_rect = Rect::from_min_size(pos2(x, head), vec2(name_width, 24.));
                    let name_paint = paint.with_clip_rect(name_rect);
                    if response.clicked()
                        && response
                            .interact_pointer_pos()
                            .is_some_and(|p| name_rect.contains(p))
                    {
                        self.cursor.select(false);
                        self.cursor.ch = ch;
                        self.cursor.row = self.cursor.row.min(pattern.track_length(ch) - 1);
                        self.cursor.field = 0;
                        self.cursor.held = None;
                    }
                    let prefix = if pattern.track_lengths[ch] == 0 {
                        format!("{ch:02X}")
                    } else {
                        format!("{ch:02X}×{}", pattern.track_length(ch))
                    };
                    name_paint.text(
                        pos2(x + 4., head + 12.),
                        Align2::LEFT_CENTER,
                        format!("{prefix} {}", t.name),
                        FontId::monospace(12.),
                        if ch == self.cursor.ch {
                            LIME
                        } else {
                            Color32::WHITE
                        },
                    );
                    for &(field, offset) in &lane.fields {
                        paint.text(
                            pos2(x + offset + 4., head + 34.),
                            Align2::LEFT_CENTER,
                            HEADINGS[field],
                            FontId::monospace(10.5),
                            MUTED,
                        );
                    }
                    let mut button_x = x + name_width;
                    for (text, show, enabled, next) in [
                        (
                            "−",
                            lane.columns > 1,
                            lane.columns > lane.required,
                            lane.columns - 1,
                        ),
                        ("+", lane.columns < 4, true, lane.columns + 1),
                    ] {
                        if !show {
                            continue;
                        }
                        let r = Rect::from_min_size(pos2(button_x, head + 3.), vec2(20., 20.));
                        button_x += 22.;
                        paint.rect_filled(r, 2., Color32::from_rgb(44, 51, 63));
                        paint.text(
                            r.center(),
                            Align2::CENTER_CENTER,
                            text,
                            FontId::monospace(14.),
                            if enabled { AQUA } else { MUTED },
                        );
                        if response.clicked()
                            && response
                                .interact_pointer_pos()
                                .is_some_and(|p| r.contains(p))
                        {
                            if enabled {
                                resize_notes = Some((ch, next));
                            } else {
                                self.status =
                                    "Clear the last note column before removing it".into();
                            }
                        }
                    }
                    for (i, (name, on)) in [("M", &mut t.mute), ("S", &mut t.solo)]
                        .into_iter()
                        .enumerate()
                    {
                        let r = Rect::from_min_size(
                            pos2(x + lane.width - 50. + 22. * i as f32, head + 3.),
                            vec2(20., 20.),
                        );
                        paint.rect_filled(
                            r,
                            2.,
                            if *on {
                                if i == 0 { PEACH } else { LIME }
                            } else {
                                Color32::from_rgb(44, 51, 63)
                            },
                        );
                        paint.text(
                            r.center(),
                            Align2::CENTER_CENTER,
                            name,
                            FontId::monospace(12.),
                            if *on { INK } else { MUTED },
                        );
                        if response.clicked()
                            && response
                                .interact_pointer_pos()
                                .is_some_and(|p| r.contains(p))
                        {
                            *on = !*on;
                            changed = true;
                        }
                    }
                }
            });
        if let Some((ch, next)) = resize_notes {
            self.remember();
            self.song.patterns[self.pattern].note_columns[ch] = next;
            self.cursor.reconcile(&self.song.patterns[self.pattern]);
            changed = true;
        }
        if changed {
            self.change();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Opens the default audio device"]
    fn clipboard_rectangle_round_trip() {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        app.replace(Song::blank(), None);
        app.song.patterns[0].rows[1][0].note = Some(36);
        app.song.patterns[0].rows[2][1].fx = b'Z';
        app.song.patterns[0].rows[2][1].value = 0x40;
        app.cursor.anchor = Some((1, 0));
        app.cursor.row = 2;
        app.cursor.ch = 1;
        let output = ctx.run(
            RawInput {
                events: vec![Event::Copy],
                ..Default::default()
            },
            |ctx| app.keys(ctx),
        );
        let text = output
            .platform_output
            .commands
            .into_iter()
            .find_map(|op| {
                if let egui::OutputCommand::CopyText(t) = op {
                    Some(t)
                } else {
                    None
                }
            })
            .unwrap();
        app.clip.clear();
        app.cursor.anchor = Some((6, 2));
        app.cursor.row = 7;
        app.cursor.ch = 3;
        let _ = ctx.run(
            RawInput {
                events: vec![Event::Paste(text.clone())],
                ..Default::default()
            },
            |ctx| app.keys(ctx),
        );
        let rows = &app.song.patterns[0].rows;
        assert_eq!(rows[6][2].note, Some(36));
        assert_eq!((rows[7][3].fx, rows[7][3].value), (b'Z', 0x40));
        app.undo();
        assert_eq!(app.song.patterns[0].rows[6][2].note, None);
    }

    #[test]
    #[ignore = "Opens the default audio device"]
    fn add_track_from_pattern_and_mixer() {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        for view in [View::Pattern, View::Mixer] {
            app.view = view;
            app.master_rack = true;
            let n = app.song.tracks.len();
            let frame = |app: &mut App, events| {
                ctx.run(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1150., 650.))),
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        CentralPanel::default().show(ctx, |ui| match view {
                            View::Pattern => app.grid(ui),
                            _ => app.mixer(ui),
                        });
                    },
                )
            };
            let pos = frame(&mut app, vec![])
                .shapes
                .into_iter()
                .find_map(|s| match s.shape {
                    epaint::Shape::Text(t) if t.galley.text() == "+ Track" => {
                        Some(t.pos + vec2(3., 3.))
                    }
                    _ => None,
                })
                .expect("visible + Track button");
            for pressed in [true, false] {
                frame(
                    &mut app,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        },
                    ],
                );
            }
            assert_eq!(app.song.tracks.len(), n + 1);
            assert_eq!(
                (app.cursor.ch, app.mixer_track, app.track_sound()),
                (n, n, n)
            );
            assert!(!app.master_rack);
            assert!(app.dirty);
            app.undo();
            assert_eq!(app.song.tracks.len(), n);
            assert!(app.cursor.ch < n && app.mixer_track < n);
        }
    }

    fn press(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    #[ignore = "Opens the default audio device with a disconnected MIDI instrument"]
    fn held_key_and_schism_controls() {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        app.replace(Song::blank(), None);
        app.song.instruments[0] = Instrument::preset(Kind::Midi);
        app.step = 3;
        let frame = |app: &mut App, time: f64, events: Vec<Event>| {
            let _ = ctx.run(
                RawInput {
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ctx| app.keys(ctx),
            );
        };
        frame(&mut app, 0., vec![press(Key::Z)]);
        frame(&mut app, 0.2, vec![press(Key::Z)]);
        assert_eq!(app.cursor.row, 3);
        frame(&mut app, 0.33, vec![]);
        frame(&mut app, 0.42, vec![]);
        let mut up = press(Key::Z);
        if let Event::Key { pressed, .. } = &mut up {
            *pressed = false;
        }
        frame(&mut app, 0.53, vec![up]);
        frame(&mut app, 1., vec![]);
        assert_eq!(app.cursor.row, 9);
        for r in [0, 3, 6] {
            assert_eq!(app.song.patterns[0].rows[r][0].note, Some(48));
        }
        app.undo();
        for r in [0, 3, 6] {
            assert_eq!(app.song.patterns[0].rows[r][0].note, None);
        }
        let original = Cell {
            it: None,
            primary_only: false,
            note: Some(51),
            extra_notes: [None; 3],
            instrument: 6,
            volume: 82,
            fx: 4,
            value: 66,
        };
        app.song.patterns[0].rows[0][0] = original;
        frame(&mut app, 1.1, vec![press(Key::Period)]);
        assert_eq!(
            app.song.patterns[0].rows[0][0],
            Cell {
                note: None,
                ..original
            }
        );
        assert_eq!(app.cursor.row, 3);
        frame(
            &mut app,
            1.2,
            vec![press(Key::Slash), Event::Text("/".into())],
        );
        assert_eq!(app.octave, 2);
        app.cursor.field = 2;
        frame(
            &mut app,
            1.3,
            vec![press(Key::Num8), Event::Text("*".into())],
        );
        assert_eq!(app.octave, 3);
        assert_eq!(app.cursor.digit, None);
        frame(&mut app, 1.4, vec![Event::Text("*".into())]);
        assert_eq!(app.octave, 4);
        app.cursor.field = 3;
        frame(
            &mut app,
            1.5,
            vec![press(Key::Q), press(Key::Num7), press(Key::Num2)],
        );
        frame(
            &mut app,
            1.6,
            vec![press(Key::L), press(Key::B), press(Key::Num3)],
        );
        for (row, fx, value) in [(3, RETRIG, 0x72), (6, LOCAL_LOOP, 0xb3)] {
            let cell = app.song.patterns[0].rows[row][0];
            assert_eq!((cell.fx, cell.value), (fx, value));
        }
        assert_eq!((app.cursor.row, app.cursor.field), (9, 3));
    }

    #[test]
    #[ignore = "Opens the default audio device"]
    fn transpose_selected_block() {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        app.replace(Song::blank(), None);
        let rows = &mut app.song.patterns[0].rows;
        rows[0][0].note = Some(60);
        rows[0][0].fx = RETRIG;
        rows[0][1].extra_notes = [Some(71), Some(OFF), Some(125)];
        rows[0][2].note = Some(40);
        rows[1][0].note = Some(OFF);
        let original = rows.clone();
        let send = |app: &mut App, time: f64, unit, y, command| {
            let mut input = RawInput {
                time: Some(time),
                events: vec![Event::MouseWheel {
                    unit,
                    delta: vec2(0., y),
                    modifiers: Modifiers {
                        command,
                        ..Default::default()
                    },
                }],
                ..Default::default()
            };
            eframe::App::raw_input_hook(app, &ctx, &mut input);
            input.events.is_empty()
        };
        use MouseWheelUnit::*;
        assert!(!send(&mut app, 0., Line, 1., true));
        app.cursor.anchor = Some((1, 1));
        assert!(!send(&mut app, 0., Line, 1., false));
        assert!(send(&mut app, 0., Point, 7., true));
        assert_eq!(app.song.patterns[0].rows, original);
        assert!(send(&mut app, 0.1, Point, 7., true));
        assert_eq!(app.song.patterns[0].rows[0][0].note, Some(61));
        assert!(send(&mut app, 0.2, Line, 3., true));
        let mut expected = original.clone();
        expected[0][0].note = Some(62);
        expected[0][1].extra_notes = [Some(73), Some(OFF), Some(127)];
        assert_eq!(app.song.patterns[0].rows, expected);
        assert_eq!(app.cursor.bounds(), (0, 1, 0, 1));
        assert!(send(&mut app, 1., Line, -1., true));
        assert_eq!(app.song.patterns[0].rows[0][0].note, Some(61));
        app.undo();
        assert_eq!(app.song.patterns[0].rows, expected);
        app.undo();
        assert_eq!(app.song.patterns[0].rows, original);
    }

    #[test]
    fn legacy_note_sounds_survive_without_an_instrument_column() {
        let mut pattern = Pattern::new(4, 2);
        pattern.rows[0][0].note = Some(49);
        pattern.rows[0][0].instrument = 7;
        pattern.rows[1][0].note = Some(OFF);
        let lane = Lane::new(&pattern, 0, 12.);
        assert_eq!(lane.hit(48.), Some(2));
        pattern.rows[2][0].instrument = 4;
        assert_eq!(lane.instrument_for(&pattern.rows[2][0], 0), 7);
        pattern.rows[2][0].extra_notes[2] = Some(67);
        let mixed = Lane::new(&pattern, 0, 12.);
        assert_eq!(mixed.columns, 4);
        assert_eq!(mixed.required, 4);
        assert_eq!(mixed.hit(12. + 36. * 4.), Some(2));
        assert_eq!(mixed.instrument_for(&pattern.rows[0][0], 0), 7);
        assert_eq!(mixed.instrument_for(&pattern.rows[2][0], 0), 4);
        assert_eq!(mixed.instrument_for(&pattern.rows[3][0], 0), 0);
        assert_eq!(mixed.hit(12. + mixed.width), None);
    }

    #[test]
    fn arrows_and_restore_skip_hidden_fields() {
        let mut pattern = Pattern::new(4, 2);
        pattern.note_columns[0] = 4;
        let mut cursor = Cursor::default();
        for field in [5, 6, 7, 2, 3, 4] {
            cursor.horizontal(&pattern, true);
            assert_eq!(cursor.field, field);
        }
        cursor.horizontal(&pattern, true);
        assert_eq!((cursor.ch, cursor.field), (1, 0));
        cursor.horizontal(&pattern, false);
        assert_eq!((cursor.ch, cursor.field), (0, 4));
        cursor.field = 7;
        cursor.reconcile(&pattern);
        assert_eq!(cursor.field, 7);
        pattern.note_columns[0] = 2;
        cursor.reconcile(&pattern);
        assert_eq!(cursor.field, 0);
        cursor.field = 1;
        cursor.digit = Some(7);
        cursor.reconcile(&pattern);
        assert_eq!((cursor.field, cursor.digit), (0, None));
    }

    #[test]
    #[ignore = "Opens the default audio device with a disconnected MIDI instrument"]
    fn edit_four_notes_copy_clear_and_stop() {
        let mut app = App::new(&Context::default());
        app.replace(Song::blank(), None);
        app.song.patterns[0].note_columns[0] = 4;
        app.step = 0;
        app.song.instruments[0] = Instrument::preset(Kind::Midi);
        for key in [
            Key::Z,
            Key::ArrowRight,
            Key::C,
            Key::ArrowRight,
            Key::B,
            Key::ArrowRight,
            Key::M,
        ] {
            app.edit(key, false, false);
        }
        let chord = app.song.patterns[0].rows[0][0];
        assert_eq!(chord.note, Some(48));
        assert_eq!(chord.extra_notes, [Some(52), Some(55), Some(59)]);
        app.copy(&Context::default());
        app.edit(Key::Tab, false, false);
        app.paste();
        assert_eq!(app.song.patterns[0].rows[0][1].instrument, 1);
        assert_eq!(app.song.patterns[0].note_columns[1], 4);
        assert_eq!(
            app.song.patterns[0].rows[0][1],
            Cell {
                instrument: 1,
                ..chord
            }
        );
        app.edit(Key::ArrowRight, false, false);
        app.edit(Key::Period, false, false);
        assert_eq!(
            app.song.patterns[0].rows[0][1].extra_notes,
            [None, Some(55), Some(59)]
        );
        app.edit(Key::Semicolon, false, false);
        assert_eq!(
            app.song.patterns[0].rows[0][1].extra_notes,
            [Some(OFF), Some(55), Some(59)]
        );
        app.edit(Key::ArrowLeft, false, false);
        app.edit(Key::Semicolon, false, false);
        let stopped = app.song.patterns[0].rows[0][1];
        assert_eq!(stopped.note, Some(OFF));
        assert_eq!(stopped.extra_notes, [None; 3]);
    }
}
