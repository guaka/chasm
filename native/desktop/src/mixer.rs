use super::*;

fn db(gain: f32) -> String {
    if gain <= 0.0001 {
        "−∞".into()
    } else {
        format!("{:.1}", 20. * gain.log10())
    }
}
pub(super) fn text(ui: &Ui, at: Pos2, value: &str, color: Color32) {
    ui.painter().text(
        at,
        Align2::CENTER_CENTER,
        value,
        FontId::monospace(12.),
        color,
    );
}

#[derive(Clone, Copy)]
pub(super) enum Control {
    Master { peak: f32 },
    Volume { peak: f32 },
    Pan,
    SendA,
    SendB,
    Opacity,
    Size,
    PositionX,
    PositionY,
}

// egui keeps drag ownership on the first widget. Share its column and
// pointer segment before laying out rows so upward and downward sweeps agree.
#[derive(Clone, Copy)]
pub(super) struct Sweep {
    column: Control,
    from: Pos2,
    pub(super) to: Pos2,
    pub(super) started: bool,
}

impl Sweep {
    pub(super) fn read(ui: &Ui) -> Option<Self> {
        let ctx = ui.ctx();
        let id = ctx.dragged_id().or_else(|| ctx.drag_stopped_id())?;
        let to = ui.input(|i| i.pointer.interact_pos())?;
        let (column, from) = ctx.data_mut(|d| {
            let previous = d.get_temp::<(Control, Pos2)>(id)?;
            d.insert_temp(id, (previous.0, to));
            Some(previous)
        })?;
        Some(Self {
            column,
            from,
            to,
            started: ctx.drag_started_id() == Some(id),
        })
    }

    fn position(self, kind: Control, rect: Rect) -> Option<f32> {
        if std::mem::discriminant(&kind) != std::mem::discriminant(&self.column) {
            return None;
        }
        if !rect.is_positive() {
            return None;
        }
        let row = rect.y_range();
        if row.contains(self.to.y) {
            return Some(self.to.x);
        }
        if row.contains(self.from.y) {
            return self.started.then_some(self.from.x);
        }
        // A fast diagonal drag can jump over several complete rows.
        let dy = self.to.y - self.from.y;
        if dy == 0. {
            return None;
        }
        let t = (rect.center().y - self.from.y) / dy;
        (0.0..=1.0)
            .contains(&t)
            .then_some(self.from.x + t * (self.to.x - self.from.x))
    }
}

pub(super) fn bar(
    ui: &mut Ui,
    width: f32,
    x: &mut f32,
    kind: Control,
    sweep: Option<Sweep>,
) -> bool {
    let (color, caption, reset) = match kind {
        Control::Volume { .. } | Control::Master { .. } => (LIME, "Volume in dB", 0.72),
        Control::Pan => (Color32::LIGHT_BLUE, "Pan", 0.),
        Control::SendA => (AQUA, "Send A · Delay", 0.),
        Control::SendB => (PEACH, "Send B · Reverb", 0.),
        Control::Opacity => (LIME, "Opacity", 1.),
        Control::Size => (AQUA, "Layer size", 0.5),
        Control::PositionX => (Color32::LIGHT_BLUE, "Horizontal position", 0.5),
        Control::PositionY => (PEACH, "Vertical position", 0.5),
    };
    let pan = matches!(kind, Control::Pan);
    let before = *x;
    let (mut rect, response) = ui.allocate_exact_size(vec2(width, 24.), Sense::click_and_drag());
    // Keep the entire strip draggable, including the live peak display.
    if let Control::Volume { peak } | Control::Master { peak } = kind {
        let mut strip = rect;
        strip.set_top(rect.bottom() - 5.);
        meter(ui, strip, peak);
        rect.set_bottom(strip.top() - 1.);
    }
    if !matches!(kind, Control::Master { .. })
        && response.is_pointer_button_down_on()
        && ui.input(|i| i.pointer.primary_pressed())
        && let Some(start) = ui.input(|i| i.pointer.press_origin())
    {
        ui.data_mut(|d| d.insert_temp(response.id, (kind, start)));
    }
    let pointer = if let Some(sweep) = sweep {
        sweep.position(kind, response.rect.intersect(ui.clip_rect()))
    } else if response.clicked() || response.dragged() {
        response.interact_pointer_pos().map(|p| p.x)
    } else {
        None
    };
    if response.double_clicked() {
        *x = reset;
    } else if let Some(px) = pointer {
        let pos = ((px - rect.left()) / width).clamp(0., 1.);
        *x = if pan {
            if (pos - 0.5).abs() < 0.035 {
                0.
            } else {
                pos * 2. - 1.
            }
        } else if matches!(kind, Control::PositionX | Control::PositionY)
            && (pos - 0.5).abs() < 0.025
        {
            0.5
        } else if matches!(kind, Control::Size) {
            pos.max(0.05)
        } else {
            pos
        };
    }
    let pos = if pan { (*x + 1.) * 0.5 } else { *x };
    let end = rect.left() + width * pos;
    let base = if pan { rect.center().x } else { rect.left() };
    let painter = ui.painter();
    painter.rect_filled(rect, 3., INK);
    painter.rect_filled(
        Rect::from_two_pos(pos2(base, rect.top()), pos2(end, rect.bottom())),
        2.,
        color.gamma_multiply(0.25),
    );
    let handle = end.clamp(rect.left() + 1., rect.right() - 1.);
    let stroke = Stroke::new(2_f32, color);
    if (handle - rect.center().x).abs() < 23. {
        painter.vline(handle, rect.top()..=rect.top() + 4., stroke);
        painter.vline(handle, rect.bottom() - 4. ..=rect.bottom(), stroke);
    } else {
        painter.vline(handle, rect.y_range(), stroke);
    }
    let value = match kind {
        Control::Volume { .. } | Control::Master { .. } => db(*x),
        Control::Pan if *x == 0. => "C".into(),
        Control::Pan => format!("{} {:.0}", if *x < 0. { "L" } else { "R" }, x.abs() * 100.),
        Control::Size => format!("{:.0}%", *x * 200.),
        _ => format!("{:.0}%", *x * 100.),
    };
    text(ui, rect.center(), &value, Color32::WHITE);
    let mut help = format!("{caption} · Drag to adjust, double-click to reset");
    if !matches!(kind, Control::Master { .. }) {
        help.push_str("\nSweep vertically to adjust the same control across tracks");
    }
    if let Control::Volume { peak } | Control::Master { peak } = kind {
        help.push_str(&format!("\nPost-fader peak  {} dBFS", db(peak)));
    }
    response
        .on_hover_cursor(CursorIcon::ResizeHorizontal)
        .on_hover_text(help);
    *x != before
}

fn meter(ui: &Ui, r: Rect, peak: f32) {
    let count = (r.width() / 4.).round().max(1.) as usize;
    let step = r.width() / count as f32;
    let level = (1. + 20. * peak.max(0.001).log10() / 60.).clamp(0., 1.);
    for n in 0..count {
        let fraction = n as f32 / count as f32;
        let color = if fraction >= level {
            Color32::from_rgb(50, 58, 70)
        } else if fraction > 0.88 {
            PEACH
        } else {
            LIME
        };
        ui.painter().rect_filled(
            Rect::from_min_size(
                r.min + vec2(n as f32 * step, 0.),
                vec2(step - 1., r.height()),
            ),
            0.,
            color,
        );
    }
}

pub(super) fn toggle(ui: &mut Ui, name: &str, on: &mut bool, color: Color32, help: &str) -> bool {
    let bg = if *on {
        color
    } else {
        Color32::from_rgb(47, 54, 67)
    };
    let label = RichText::new(name).color(if *on { INK } else { MUTED });
    let hit = ui
        .add_sized([26., 24.], Button::new(label).fill(bg))
        .on_hover_text(help)
        .clicked();
    if hit {
        *on = !*on;
    }
    hit
}

impl App {
    pub(super) fn mixer(&mut self, ui: &mut Ui) {
        let mut changed = false;
        let mut added = false;
        let solo = self.song.tracks.iter().any(|t| t.solo);
        let muted = self.song.tracks.iter().any(|t| t.mute);
        ui.horizontal(|ui| {
            ui.heading("Mixer");
            added = self.add_track_button(ui);
            ui.separator();
            if ui.add_enabled(muted, Button::new("Unmute all")).clicked() {
                for t in &mut self.song.tracks {
                    t.mute = false;
                }
                changed = true;
            }
            if ui.add_enabled(solo, Button::new("Clear solos")).clicked() {
                for t in &mut self.song.tracks {
                    t.solo = false;
                }
                changed = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                changed |= bar(
                    ui,
                    192.,
                    &mut self.song.master,
                    Control::Master {
                        peak: self.player.meter(),
                    },
                    None,
                );
                if ui
                    .selectable_label(self.master_rack, "Master FX")
                    .on_hover_text("Multiband compressor and maximizer")
                    .clicked()
                {
                    self.master_rack = !self.master_rack;
                }
            });
        });
        ui.add_space(6.);
        let height = ui.available_height();
        let width = ui.available_width() - 268.;
        let mut selected = self.mixer_track.min(self.song.tracks.len() - 1);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(vec2(width, height), Layout::top_down(Align::Min), |ui| {
                changed |= self.tracks(ui, width, height, &mut selected, added);
            });
            ui.vertical(|ui| {
                panel().show(ui, |ui| {
                    ui.set_width(232.);
                    ui.set_min_height(height - 26.);
                    self.with_preview(ui, false, |app, ui| {
                        ScrollArea::vertical()
                            .id_salt(("rack", app.master_rack))
                            .show(ui, |ui| {
                                if app.master_rack {
                                    changed |= app.master_controls(ui);
                                } else {
                                    ui.push_id(selected, |ui| {
                                        changed |= app.rack(ui, selected);
                                    });
                                }
                            });
                    });
                })
            });
        });
        self.mixer_track = selected;
        if changed {
            self.change();
        }
    }

    fn tracks(
        &mut self,
        ui: &mut Ui,
        width: f32,
        height: f32,
        selected: &mut usize,
        added: bool,
    ) -> bool {
        let mut changed = false;
        let solo = self.song.tracks.iter().any(|t| t.solo);
        ui.spacing_mut().item_spacing = vec2(5., 3.);
        let flex = width - 243.;
        let widths = [
            108.,
            57.,
            flex * 0.46,
            flex * 0.18,
            flex * 0.18,
            flex * 0.18,
            48.,
        ];
        ui.horizontal(|ui| {
            for (j, title) in ["TRACK", "M   S", "VOL dB", "PAN", "A DELAY", "B ROOM", "FX"]
                .iter()
                .enumerate()
            {
                let (r, _) = ui.allocate_exact_size(vec2(widths[j], 24.), Sense::hover());
                text(
                    ui,
                    r.center(),
                    title,
                    match j {
                        4 => AQUA,
                        5 => PEACH,
                        _ => MUTED,
                    },
                );
            }
        });
        let h = ((height - 48.) / self.song.tracks.len() as f32 - 3.).clamp(29., 42.);
        ScrollArea::vertical()
            .id_salt("mixer tracks")
            .show(ui, |ui| {
                let sweep = Sweep::read(ui);
                for (n, t) in self.song.tracks.iter_mut().enumerate() {
                    ui.push_id(n, |ui| {
                        let active = !self.master_rack && n == *selected;
                        let inactive = t.mute || (solo && !t.solo);
                        let bg = if active {
                            Color32::from_rgb(41, 57, 51)
                        } else if n % 2 == 0 {
                            PANEL
                        } else {
                            Color32::from_rgb(20, 24, 31)
                        };
                        let r =
                            Rect::from_min_size(ui.next_widget_position(), vec2(width - 12., h));
                        if added && active {
                            ui.scroll_to_rect(r, Some(Align::BOTTOM));
                        }
                        ui.painter().rect_filled(r, 4., bg);
                        self.picture_drop.track(ui, n, r);
                        let mut edited = false;
                        ui.horizontal(|ui| {
                            ui.set_height(h);
                            let color = if active {
                                LIME
                            } else if inactive {
                                MUTED
                            } else {
                                Color32::WHITE
                            };
                            let name =
                                format!("{n:02X}  {}", t.name.chars().take(8).collect::<String>());
                            if ui
                                .add_sized(
                                    [widths[0], 24.],
                                    Button::new(RichText::new(name).color(color))
                                        .frame(false)
                                        .truncate(),
                                )
                                .on_hover_text(&t.name)
                                .clicked()
                            {
                                self.master_rack = false;
                                *selected = n;
                            }
                            edited |= toggle(ui, "M", &mut t.mute, PEACH, "Mute");
                            edited |= toggle(ui, "S", &mut t.solo, LIME, "Solo");
                            edited |= bar(
                                ui,
                                widths[2],
                                &mut t.volume,
                                Control::Volume {
                                    peak: self.player.track_meter(n),
                                },
                                sweep,
                            );
                            edited |= bar(ui, widths[3], &mut t.pan, Control::Pan, sweep);
                            edited |= bar(ui, widths[4], &mut t.sends[0], Control::SendA, sweep);
                            edited |= bar(ui, widths[5], &mut t.sends[1], Control::SendB, sweep);
                            let fx = if t.effects.is_empty() {
                                "+".into()
                            } else {
                                t.effects.len().to_string()
                            };
                            if ui
                                .add_sized([widths[6], 24.], Button::new(fx).truncate())
                                .on_hover_text("Edit inserts")
                                .clicked()
                            {
                                self.master_rack = false;
                                *selected = n;
                            }
                        });
                        if edited {
                            changed = true;
                            if sweep.is_none_or(|s| r.y_range().contains(s.to.y)) {
                                *selected = n;
                            }
                        }
                    });
                }
            });

        changed
    }
    fn master_controls(&mut self, ui: &mut Ui) -> bool {
        let fx = &mut self.song.master_fx;
        let before = *fx;
        let reduction = self.player.reduction();
        ui.spacing_mut().slider_width = 88.;
        ui.horizontal(|ui| {
            ui.colored_label(LIME, "MASTER FX");
            if ui.small_button("Reset").clicked() {
                *fx = MasterFx::default();
            }
        });
        label(ui, "Mix + returns → compressor → maximizer");
        ui.separator();
        ui.checkbox(&mut fx.enabled, "3-band compressor");
        ui.add_enabled_ui(fx.enabled, |ui| {
            label(ui, "CROSSOVERS  ·  Hz");
            ui.horizontal(|ui| {
                ui.add(
                    DragValue::new(&mut fx.low_hz)
                        .speed(1.)
                        .range(40.0..=500.)
                        .suffix(" Hz"),
                );
                ui.add(
                    DragValue::new(&mut fx.high_hz)
                        .speed(20.)
                        .range(800.0..=12000.)
                        .suffix(" Hz"),
                );
            });
            ui.add_space(6.);
            label(ui, "THRESHOLD  /  GAIN REDUCTION");
            for (i, band) in ["Low", "Mid", "High"].into_iter().enumerate() {
                ui.push_id(i, |ui| {
                    ui.add(
                        Slider::new(&mut fx.thresholds[i], -60.0..=0.)
                            .fixed_decimals(1)
                            .suffix(" dB")
                            .text(band),
                    );
                    reduction_meter(ui, reduction[i]);
                });
            }
            ui.add_space(6.);
            ui.add(
                Slider::new(&mut fx.ratio, 1.0..=20.)
                    .fixed_decimals(1)
                    .suffix(":1")
                    .text("Ratio"),
            );
            ui.add(
                Slider::new(&mut fx.attack_ms, 0.1..=100.)
                    .logarithmic(true)
                    .suffix(" ms")
                    .text("Attack"),
            );
            ui.add(
                Slider::new(&mut fx.release_ms, 10.0..=1000.)
                    .logarithmic(true)
                    .suffix(" ms")
                    .text("Release"),
            );
        });
        ui.separator();
        ui.colored_label(AQUA, "MAXIMIZER");
        ui.add(
            Slider::new(&mut fx.drive_db, 0.0..=24.)
                .fixed_decimals(1)
                .suffix(" dB")
                .text("Drive"),
        );
        ui.add(
            Slider::new(&mut fx.ceiling_db, -12.0..=-0.1)
                .fixed_decimals(1)
                .suffix(" dB")
                .text("Ceiling"),
        );
        reduction_meter(ui, reduction[3]);
        label(
            ui,
            "Raise drive for loudness. The ceiling limits stereo sample peaks.",
        );
        *fx != before
    }

    fn rack(&mut self, ui: &mut Ui, selected: usize) -> bool {
        let mut changed = false;
        let track = &mut self.song.tracks[selected];
        ui.colored_label(LIME, format!("TRACK {selected:02X}"));
        changed |= ui
            .add(
                TextEdit::singleline(&mut track.name)
                    .char_limit(16)
                    .desired_width(222.),
            )
            .changed();
        ui.separator();
        self.track_graphics(ui, selected);
        let track = &mut self.song.tracks[selected];
        label(ui, "INSERT CHAIN");
        let mut action = None;
        let count = track.effects.len();
        for (slot, e) in track.effects.iter_mut().enumerate() {
            ui.push_id(slot, |ui| {
                ui.horizontal(|ui| {
                    ui.colored_label(AQUA, format!("{:02}", slot + 1));
                    ComboBox::from_id_salt("fx")
                        .width(104.)
                        .selected_text(format!("{:?}", e.kind))
                        .show_ui(ui, |ui| {
                            for fx in [
                                FxKind::Delay,
                                FxKind::Reverb,
                                FxKind::Filter,
                                FxKind::Chorus,
                                FxKind::Distortion,
                            ] {
                                changed |= ui
                                    .selectable_value(&mut e.kind, fx, format!("{fx:?}"))
                                    .changed();
                            }
                        });
                    ui.spacing_mut().button_padding = vec2(3., 3.);
                    for (dir, enabled, help) in [
                        ("↑", slot > 0, "Earlier"),
                        ("↓", slot + 1 < count, "Later"),
                        ("×", true, "Remove"),
                    ] {
                        if ui
                            .add_enabled(enabled, Button::new(dir))
                            .on_hover_text(help)
                            .clicked()
                        {
                            action = Some((slot, dir));
                        }
                    }
                });
                ui.spacing_mut().slider_width = 130.;
                changed |= ui
                    .add(Slider::new(&mut e.amount, 0.0..=1.).text("Wet"))
                    .changed();
                changed |= effect_controls(ui, e.kind, &mut e.params, self.song.bpm);
                ui.separator();
            });
        }
        if let Some((slot, dir)) = action {
            match dir {
                "↑" => track.effects.swap(slot, slot - 1),
                "↓" => track.effects.swap(slot, slot + 1),
                _ => {
                    track.effects.remove(slot);
                }
            }
            changed = true;
        }
        if count < 4 && accent(ui, "+ Add insert") {
            track.effects.push(Effect {
                kind: FxKind::Delay,
                amount: 0.25,
                params: TimeFx::default(),
            });
            changed = true;
        }
        ui.add_space(18.);
        label(ui, "SHARED SENDS  /  ALL TRACKS");
        for (kind, color, name) in [
            (FxKind::Delay, AQUA, "A   Tempo delay"),
            (FxKind::Reverb, PEACH, "B   Reverb"),
        ] {
            ui.push_id(name, |ui| {
                ui.colored_label(color, name);
                changed |= effect_controls(ui, kind, &mut self.song.returns, self.song.bpm);
                ui.add_space(6.);
            });
        }
        label(ui, "Both returns feed Master FX.");
        ui.separator();
        label(
            ui,
            "Click a track to edit its inserts. Drag a bar to adjust it or double-click to reset.",
        );

        changed
    }
}

fn percent(ui: &mut Ui, title: &str, value: &mut f32, min: f32, max: f32) {
    let mut display = *value * 100.;
    if ui
        .add(
            Slider::new(&mut display, min..=max)
                .step_by(1.)
                .suffix("%")
                .text(title),
        )
        .changed()
    {
        *value = display / 100.;
    }
}

fn effect_controls(ui: &mut Ui, kind: FxKind, params: &mut TimeFx, bpm: f64) -> bool {
    let before = *params;
    ui.spacing_mut().slider_width = 76.;
    match kind {
        FxKind::Delay => {
            let time = TimeFx::DIVISIONS
                .iter()
                .find(|&&(n, _)| n == params.delay_ticks)
                .map_or("Sync", |x| x.1);
            ui.horizontal(|ui| {
                ComboBox::from_id_salt("sync")
                    .width(121.)
                    .selected_text(time)
                    .show_ui(ui, |ui| {
                        for (n, title) in TimeFx::DIVISIONS {
                            ui.selectable_value(&mut params.delay_ticks, n, title);
                        }
                    });
                label(
                    ui,
                    format!("{:.0} ms", params.delay_seconds(bpm as f32) * 1000.),
                );
            });
            percent(ui, "Feedback", &mut params.feedback, 0., 98.);
            percent(ui, "Tone", &mut params.tone, 0., 100.);
        }
        FxKind::Reverb => {
            ui.horizontal(|ui| {
                ComboBox::from_id_salt("reverb model")
                    .width(124.)
                    .selected_text(format!("{:?}", params.reverb))
                    .show_ui(ui, |ui| {
                        for model in [
                            Reverb::Classic,
                            Reverb::Studio,
                            Reverb::Plate,
                            Reverb::Hall,
                            Reverb::Cathedral,
                        ] {
                            if ui
                                .selectable_label(params.reverb == model, format!("{model:?}"))
                                .clicked()
                            {
                                params.select_reverb(model);
                            }
                        }
                    });
                if ui.small_button("Reset").clicked() {
                    params.select_reverb(params.reverb);
                }
            });
            if params.reverb != Reverb::Classic {
                ui.add(
                    Slider::new(&mut params.predelay_ms, 0.0..=160.)
                        .suffix(" ms")
                        .text("Pre-delay"),
                );
                percent(ui, "Diffusion", &mut params.diffusion, 0., 100.);
            }
            percent(ui, "Size", &mut params.room_size, 25., 200.);
            percent(ui, "Decay", &mut params.decay, 0., 99.);
            percent(ui, "Damping", &mut params.damping, 0., 98.);
        }
        _ => {}
    }
    *params != before
}

fn reduction_meter(ui: &mut Ui, db: f32) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(130., 6.), Sense::hover());
        ui.painter().rect_filled(r, 2., INK);
        let mut bar = r;
        bar.min.x = r.right() - r.width() * (db / 18.).clamp(0., 1.);
        ui.painter().rect_filled(bar, 2., PEACH);
        label(ui, format!("{:.1} dB", db));
    });
}

#[test]
fn volume_meter_shares_the_fader_hit_area() {
    let ctx = egui::Context::default();
    let mut gain = 0.72;
    let mut frame = |peak, events| {
        let _ = ctx.run(
            RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                    bar(ui, 200., &mut gain, Control::Volume { peak }, None);
                });
            },
        );
        gain
    };
    assert_eq!(frame(0., vec![]), 0.72);
    assert_eq!(frame(1., vec![]), 0.72);
    let pos = pos2(50., 22.);
    let button = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(0.5, vec![Event::PointerMoved(pos), button(true)]);
    assert_eq!(frame(0.5, vec![button(false)]), 0.25);
    frame(0.5, vec![button(true)]);
    assert_eq!(frame(0.5, vec![button(false)]), 0.72);
}

#[test]
fn sweep_crosses_rows_in_both_directions_and_locks_column() {
    let ctx = egui::Context::default();
    let mut sends = [0.; 3];
    let mut pans = [0.; 3];
    let mut frame = |events| {
        let _ = ctx.run(
            RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                    ui.spacing_mut().item_spacing = vec2(4., 6.);
                    let sweep = Sweep::read(ui);
                    for i in 0..3 {
                        ui.horizontal(|ui| {
                            bar(ui, 100., &mut sends[i], Control::SendA, sweep);
                            bar(ui, 100., &mut pans[i], Control::Pan, sweep);
                        });
                    }
                });
            },
        );
        (sends, pans)
    };
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(vec![]);
    let start = pos2(20., 12.);
    frame(vec![Event::PointerMoved(start), button(start, true)]);
    assert_eq!(
        frame(vec![Event::PointerMoved(pos2(80., 72.))]),
        ([0.2, 0.5, 0.8], [0.; 3])
    );
    assert_eq!(
        frame(vec![Event::PointerMoved(pos2(150., 42.))]),
        ([0.2, 1., 0.8], [0.; 3])
    );
    let end = pos2(40., 12.);
    assert_eq!(
        frame(vec![Event::PointerMoved(end), button(end, false)]),
        ([0.4, 1., 0.8], [0.; 3])
    );
    assert_eq!(
        frame(vec![Event::PointerMoved(pos2(10., 72.))]),
        ([0.4, 1., 0.8], [0.; 3])
    );
}
