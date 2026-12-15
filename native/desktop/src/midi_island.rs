use super::*;
use midi::{InputEvent, InputMessage};
use std::{collections::VecDeque, time::Instant};

const HISTORY: usize = 96;
const COLORS: [Color32; 3] = [AQUA, LIME, PEACH];
const LABELS: [&str; 3] = ["IN", "OUT", "CLK"];

struct Entry {
    time: Instant,
    direction: usize,
    device: String,
    text: String,
}

#[derive(Default)]
pub(super) struct Island {
    open: bool,
    last: [Option<Instant>; 3],
    channels: [[Option<Instant>; 16]; 2],
    totals: [u64; 3],
    events: VecDeque<Entry>,
    clock_device: String,
    filter: Option<usize>,
}

fn describe([status, a, b]: [u8; 3]) -> String {
    let ch = (status & 15) + 1;
    let note = || editor::note_name(Some(a));
    match status {
        0x90..=0x9f if b > 0 => format!("Ch{ch:02}  ON  {}  v{b:03}", note()),
        0x80..=0x9f => format!("Ch{ch:02}  OFF {}", note()),
        0xb0..=0xbf if matches!(a, 120 | 123) => format!("Ch{ch:02}  All notes off"),
        0xb0..=0xbf => format!("Ch{ch:02}  CC{a:03}  {b:03}"),
        0xc0..=0xcf => format!("Ch{ch:02}  Program {a}"),
        0xfa => "Start".into(),
        0xfc => "Stop".into(),
        _ => format!("{status:02X} {a:02X} {b:02X}"),
    }
}

fn pulse(time: Option<Instant>, color: Color32) -> Color32 {
    let age = time.map_or(1., |t| t.elapsed().as_secs_f32());
    Color32::from_gray(62).lerp_to_gamma(color, (1.4 - age * 5.).clamp(0., 1.))
}

impl Island {
    pub fn input(&mut self, event: InputEvent, device: String) {
        let ch = event.channel;
        let bytes = match event.message {
            InputMessage::On(n, v) => [0x90 | ch, n, v],
            InputMessage::Off(n) => [0x80 | ch, n, 0],
            InputMessage::Cc(n, v) => [0xb0 | ch, n, v],
            InputMessage::Panic => [0xb0 | ch, 123, 0],
        };
        self.push(0, event.time, bytes, &device);
    }

    pub fn output(&mut self, event: midi::Sent) {
        self.push(1, event.time, event.bytes, event.device());
    }

    fn push(&mut self, direction: usize, time: Instant, bytes: [u8; 3], device: &str) {
        // Keep 24 PPQN pulses out of the note log, even with multiple ports.
        let kind = if bytes[0] == 0xf8 { 2 } else { direction };
        self.last[kind] = Some(time);
        self.totals[kind] += 1;
        if kind == 2 {
            if self.clock_device != device {
                self.clock_device.clear();
                self.clock_device.push_str(device);
            }
            return;
        }
        if bytes[0] < 0xf0 {
            self.channels[kind][(bytes[0] & 15) as usize] = Some(time);
        }
        let index = self.events.partition_point(|e| e.time > time);
        if index >= HISTORY {
            return;
        }
        if self.events.len() == HISTORY {
            self.events.pop_back();
        }
        self.events.insert(
            index,
            Entry {
                time,
                direction,
                device: device.into(),
                text: describe(bytes),
            },
        );
    }

    pub fn strip(&mut self, ui: &mut Ui) {
        let wide = ui.available_width() > 850.;
        let (r, response) =
            ui.allocate_exact_size(vec2(if wide { 288. } else { 145. }, 24.), Sense::click());
        if response.clicked() {
            self.open = !self.open;
        }
        let p = ui.painter();
        let border = if self.open || response.hovered() {
            AQUA
        } else {
            Color32::from_gray(66)
        };
        p.rect(r, 12., INK, Stroke::new(1_f32, border), StrokeKind::Inside);
        let text = |x: f32, s: &str, color| {
            p.text(
                r.left_center() + vec2(x, 0.),
                Align2::LEFT_CENTER,
                s,
                FontId::monospace(11.),
                color,
            )
        };
        text(10., "MIDI", Color32::WHITE);
        for (i, x) in [49., 78., 112.].into_iter().enumerate() {
            p.circle_filled(
                r.left_center() + vec2(x, 0.),
                3.5,
                pulse(self.last[i], COLORS[i]),
            );
            text(x + 6., LABELS[i], MUTED);
        }
        if wide {
            p.vline(
                r.left() + 146.,
                r.y_range().shrink(5.),
                Stroke::new(1_f32, Color32::from_gray(58)),
            );
            if let Some(e) = self.events.front() {
                text(154., &e.text, COLORS[e.direction]);
            } else {
                text(154., "Monitor", MUTED);
            }
        }
        response.on_hover_ui(|ui| {
            ui.label("Click for MIDI activity and recent messages");
            if let Some(e) = self.events.front() {
                ui.colored_label(
                    COLORS[e.direction],
                    format!("{}  {}  ·  {}", LABELS[e.direction], e.text, e.device),
                );
            }
        });
    }

    fn details(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            for (i, label) in LABELS.iter().enumerate() {
                ui.colored_label(COLORS[i], format!("{label}  {}", self.totals[i]));
                ui.separator();
            }
            if ui.small_button("Clear").clicked() {
                *self = Self {
                    open: true,
                    filter: self.filter,
                    ..Default::default()
                };
            }
        });
        if !self.clock_device.is_empty() {
            let running = self.last[2].is_some_and(|t| t.elapsed() < Duration::from_millis(300));
            ui.label(format!(
                "Clock {}  ·  {}",
                if running { "sending" } else { "idle" },
                self.clock_device
            ));
        }
        for (dir, row) in self.channels.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.;
                ui.add_sized(
                    [32., 20.],
                    Label::new(RichText::new(LABELS[dir]).color(COLORS[dir])),
                );
                for (i, &t) in row.iter().enumerate() {
                    let (r, _) = ui.allocate_exact_size(vec2(23., 20.), Sense::hover());
                    let p = ui.painter();
                    p.rect_filled(r, 3., INK);
                    p.text(
                        r.center() - vec2(0., 1.),
                        Align2::CENTER_CENTER,
                        format!("{:02}", i + 1),
                        FontId::monospace(11.),
                        MUTED,
                    );
                    p.hline(
                        r.x_range().shrink(2.),
                        r.bottom() - 1.,
                        Stroke::new(2_f32, pulse(t, COLORS[dir])),
                    );
                }
            });
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.filter, None, "All");
            ui.selectable_value(&mut self.filter, Some(0), "Input");
            ui.selectable_value(&mut self.filter, Some(1), "Output");
            label(ui, "Newest first");
        });
        ScrollArea::vertical()
            .max_height(240.)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut shown = 0;
                for e in self
                    .events
                    .iter()
                    .filter(|e| self.filter.is_none_or(|d| d == e.direction))
                {
                    shown += 1;
                    ui.horizontal(|ui| {
                        ui.colored_label(
                            MUTED,
                            format!("{:>5.1}s", e.time.elapsed().as_secs_f32().min(999.9)),
                        );
                        ui.colored_label(
                            COLORS[e.direction],
                            format!("{:<3}  {:<19}", LABELS[e.direction], e.text),
                        );
                        ui.add(Label::new(&e.device).truncate())
                            .on_hover_text(&e.device);
                    });
                }
                if shown == 0 {
                    label(ui, "Waiting for notes, CC, program or transport messages");
                }
            });
    }
}

impl App {
    pub(super) fn midi_monitor(&mut self, ctx: &Context) {
        let mut open = self.input.island.open;
        if !open {
            return;
        }
        Window::new("MIDI activity")
            .open(&mut open)
            .default_width(480.)
            .resizable(false)
            .default_pos(pos2(24., (ctx.screen_rect().bottom() - 490.).max(20.)))
            .show(ctx, |ui| {
                ui.set_width(480.);
                ui.horizontal(|ui| {
                    if ui.small_button("F10 Settings").clicked() {
                        self.view = View::Midi;
                    }
                    ui.add(Label::new(format!("Input  ·  {}", self.input_name())).truncate());
                });
                self.input.island.details(ui);
            });
        self.input.island.open = open;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_sorts_both_directions_and_keeps_clocks_out_of_history() {
        let mut island = Island::default();
        let now = Instant::now();
        island.push(1, now, [0xc1, 34, 0], "Synth");
        island.input(
            InputEvent {
                time: now - Duration::from_millis(1),
                channel: 15,
                message: InputMessage::On(36, 86),
            },
            "Keys".into(),
        );
        for _ in 0..144 {
            island.push(1, now, [0xf8, 0, 0], "Synth");
        }
        assert_eq!(island.totals, [1, 1, 144]);
        assert_eq!(island.events.len(), 2);
        assert_eq!(island.events[0].text, "Ch02  Program 34");
        assert_eq!(island.events[1].text, "Ch16  ON  C-2  v086");
        assert!(island.channels[0][15].is_some());
        assert_eq!(island.channels[1][1], Some(now));
        assert_eq!(describe([0x90, 60, 0]), "Ch01  OFF C-4");
        for _ in 0..200 {
            island.push(1, now, [0xb0, 74, 67], "Synth");
        }
        assert_eq!(island.events.len(), HISTORY);
        assert_eq!(island.events[0].text, "Ch01  CC074  067");
    }

    #[test]
    fn footer_reserves_space_for_status_at_both_widths() {
        let ctx = Context::default();
        let mut island = Island::default();
        island.push(1, Instant::now(), [0xb0, 123, 0], "Synth");
        for width in [950., 1280.] {
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 630.))),
                    ..Default::default()
                },
                |ctx| {
                    TopBottomPanel::bottom("footer").show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            ui.allocate_space(vec2(220., 22.));
                            let before = ui.available_width();
                            island.strip(ui);
                            let used = before - ui.available_width();
                            assert!(ui.available_width() > 500.);
                            assert_eq!(used > 240., width > 1000.);
                        });
                    });
                    CentralPanel::default().show(ctx, |ui| {
                        let panel = ui.scope(|ui| {
                            ui.set_width(480.);
                            island.details(ui);
                        });
                        assert!(
                            panel.response.rect.width() <= 481.,
                            "{:?}",
                            panel.response.rect
                        );
                    });
                },
            );
        }
    }
}
