use super::*;

#[derive(Default)]
pub(super) struct Cue {
    event: Option<(usize, usize)>,
    pub text: String,
    start: f64,
    initial: f32,
    cell: Option<Cell>,
    release: Option<f64>,
    pub opacity: f32,
    anchor: Option<(Vec2, f64)>,
}

impl Cue {
    pub fn update(&mut self, step: Option<(usize, usize)>, song: &Song, track: usize, time: f64) {
        let next = step.and_then(|(id, row)| {
            let pattern = song.patterns.get(id)?;
            let cell = *pattern.rows.get(row)?.get(track)?;
            (cell.note.is_some() || cell.extra_notes.iter().any(Option::is_some) || cell.fx != 0)
                .then_some(((id, row), cell))
        });
        if let Some((key, cell)) = next {
            if self.event != Some(key) || self.release.is_some() {
                self.initial = self.opacity;
                self.start = time;
                self.release = None;
                self.event = Some(key);
            }
            if self.cell != Some(cell) {
                self.cell = Some(cell);
                self.text = caption(cell);
            }
        } else {
            self.release.get_or_insert(time);
        }
        let ease = |v: f64| {
            let x = v.clamp(0., 1.) as f32;
            x * x * (3. - 2. * x)
        };
        let beat = 60. / song.bpm;
        let attack = ease((time - self.start + 0.016) / (beat * 0.10).clamp(0.035, 0.06));
        let tail = self.release.map_or(1., |end| {
            1. - ease((time - end) / (beat * 0.55).clamp(0.16, 0.36))
        });
        self.opacity = (self.initial + (1. - self.initial) * attack) * tail;
        if tail == 0. {
            *self = Self::default();
        }
    }

    pub fn colors(&self) -> [Color32; 5] {
        let mut colors = [Color32::from_rgb(255, 154, 82); 5];
        if let Some(cell) = self.cell {
            for (slot, note) in colors
                .iter_mut()
                .zip(std::iter::once(cell.note).chain(cell.extra_notes).flatten())
            {
                *slot = visual_fx::pitch_color(note);
                if note == OFF && !cell.primary_only {
                    break;
                }
            }
        }
        colors
    }

    pub fn glide(&mut self, label: &mut Label, screen: Rect, time: f64, params: VisualParams) {
        let target = (label.at - screen.min) / screen.size().max(Vec2::splat(1.));
        let current = self.anchor.map_or(target, |(old, last)| {
            let dt = (time - last).max(0.) as f32;
            old + (target - old) * (1. - (-dt / 0.065).exp())
        });
        self.anchor = Some((current, time));
        label.at = screen.lerp_inside(current);
        label.font = params.note_font;
        label.colors = self
            .colors()
            .map(|c| visual_fx::text_color(c, params.grade));
    }

    pub fn row(&self, pattern: usize) -> Option<usize> {
        self.event
            .filter(|(id, _)| *id == pattern)
            .map(|(_, row)| row)
    }
}

pub(super) struct Label {
    colors: [Color32; 5],
    font: NoteFont,
    at: Pos2,
    area: Rect,
    text: String,
}

fn caption(cell: Cell) -> String {
    let mut parts = Vec::new();
    for note in std::iter::once(cell.note).chain(cell.extra_notes).flatten() {
        if note == OFF && cell.primary_only {
            parts.push("=1=".into());
        } else {
            parts.push(editor::note_name(Some(note)));
        }
        if note == OFF && !cell.primary_only {
            break;
        }
    }
    if cell.fx != 0 {
        parts.push(format!(
            "{}{:02X}",
            editor::effect_name(cell.fx).trim(),
            cell.value
        ));
    }
    parts.join(" ")
}

// Draw above the composited layers so filters and ghost images don't smear glyphs.
pub(super) fn paint_labels(p: &Painter, screen: Rect, labels: Vec<(Label, f32)>) {
    let mut occupied = Vec::<Rect>::new();
    for (label, opacity) in labels {
        let bounds = screen.intersect(label.area);
        if !bounds.contains(label.at) || opacity <= 0. {
            continue;
        }
        let size = (label.area.height() * 0.036).clamp(10., screen.height().max(250.) * 0.06);
        let mut ink = p.clone();
        ink.multiply_opacity(opacity);
        let font = match label.font {
            NoteFont::Mono => FontId::monospace(size),
            NoteFont::Sans => FontId::proportional(size),
        };
        let mut job = egui::text::LayoutJob::default();
        for (i, word) in label.text.split_inclusive(' ').enumerate() {
            job.append(word, 0., TextFormat::simple(font.clone(), label.colors[i]));
        }
        job.wrap.max_width = f32::INFINITY;
        let galley = ink.layout_job(job);
        let extent = galley.size() + vec2(size * 0.8, size * 0.25);
        if extent.x > bounds.width() || extent.y > bounds.height() {
            continue;
        }
        let limits = bounds.shrink2(extent * 0.5);
        let base = limits.clamp(label.at + vec2(0., -size * (1.3 + 0.42 * opacity)));
        for i in 0..=occupied.len() * 2 + 2 {
            let dy = i.div_ceil(2) as f32 * extent.y * if i % 2 == 0 { -1. } else { 1. };
            let center = limits.clamp(base + vec2(0., dy));
            let rect = Rect::from_center_size(center, extent);
            if occupied.iter().any(|r| r.intersects(rect.shrink(0.5))) {
                continue;
            }
            let accent = label.colors[0];
            light::flare(&ink, label.at, size * 1.15, accent.gamma_multiply(0.7));
            let origin = rect.center() - galley.size() * 0.5;
            // A diffuse pool of light and a recessed edge replace the panel.
            for j in 0..=3 {
                let x = galley.size().x * (j as f32 + 0.5) * 0.25;
                let at = pos2(origin.x + x, center.y);
                light::flare(&ink, at, size * 1.65, Color32::from_black_alpha(185));
                light::flare(&ink, at, size * 0.94, accent.gamma_multiply(0.18));
            }
            ink.galley_with_override_text_color(
                origin + vec2(0., (size * 0.07).max(1.)),
                galley.clone(),
                INK,
            );
            ink.galley(origin, galley, accent);
            occupied.push(rect);
            break;
        }
    }
}

// Draw one cycle of the actual playing track. Row angle and note pitch
// stay stable when the same pattern repeats or the editor moves elsewhere.
pub(super) fn stars(
    p: &Painter,
    area: Rect,
    camera: space::Camera,
    mode: LayerSource,
    pattern: &Pattern,
    track: usize,
    (playhead, caption_row): (usize, Option<usize>),
) -> Option<Label> {
    let count = pattern.track_length(track);
    let mut label = None;
    let s = area.width().min(area.height());
    let phase = camera.phase + camera.time * 0.095;
    let tilt = (0.44 + 0.20 * phase.sin()) * camera.depth;
    let mut mesh = Mesh::default();
    for (row, data) in pattern.rows.iter().take(count).enumerate() {
        let cell = data[track];
        let u = (row as f32 + 0.5) / count as f32;
        let project = |note: u8| {
            let pitch = (note as f32 - 60.) / 48.;
            if mode == LayerSource::Orbit {
                let (y, x) = (TAU * u + phase).sin_cos();
                let radius = s * (0.34 + pitch * 0.14);
                let near = 1. / (1. + y * tilt * 0.48);
                (
                    area.center() + vec2(x, y * tilt.cos()) * radius * near,
                    near,
                )
            } else {
                let near = 1. + 0.16 * camera.depth * (note as f32 * 2.4).sin();
                let x = u + 0.025 * (near - 1.) * (phase * 2.).cos();
                (area.lerp_inside(vec2(x, 0.235 - 0.155 * pitch)), near)
            }
        };
        if Some(row) == caption_row {
            let text = caption(cell);
            if !text.is_empty() {
                let key = std::iter::once(cell.note)
                    .chain(cell.extra_notes)
                    .flatten()
                    .find(|&n| n < OFF)
                    .unwrap_or(60);
                label = Some(Label {
                    colors: [AQUA; 5],
                    font: NoteFont::Mono,
                    at: project(key).0,
                    area,
                    text,
                });
            }
        }
        if cell.volume == 0 || (cell.note == Some(OFF) && !cell.primary_only) {
            continue;
        }
        let age = (playhead + count - row) % count;
        let reach = 1. / (1. + age as f32 * 2.);
        let velocity = cell.volume as f32 / 127.;
        for note in std::iter::once(cell.note)
            .chain(cell.extra_notes)
            .flatten()
            .filter(|&n| n < OFF)
        {
            let (at, near) = project(note);
            let size = (s * 0.009).max(1.6) * near * (0.65 + velocity) * (1. + 2.5 * reach);
            let tint = visual_fx::pitch_color(note)
                .gamma_multiply((0.2 + 0.8 * velocity) * (0.5 + 0.5 * reach));
            let start = mesh.vertices.len() as u32;
            mesh.colored_vertex(at, tint);
            for j in 0..8 {
                let axis = Vec2::angled(j as f32 * TAU / 8.);
                mesh.colored_vertex(
                    at + axis * size * if j % 2 == 0 { 1. } else { 0.38 },
                    Color32::TRANSPARENT,
                );
                mesh.add_triangle(start, start + 1 + j, start + 1 + (j + 1) % 8);
            }
            if age == 0 {
                light::flare(p, at, size * 1.6, tint);
            }
        }
    }
    if !mesh.vertices.is_empty() {
        p.add(Shape::mesh(mesh));
    }
    label
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn captions_linger_then_fade_or_recover_on_new_notes() {
        let mut song = Song::blank();
        song.bpm = 120.;
        song.patterns[0].rows[0][0].note = Some(48);
        song.patterns[0].rows[2][0].note = Some(52);
        let mut cue = Cue::default();
        cue.update(Some((0, 0)), &song, 0, 0.);
        assert!(cue.opacity > 0. && cue.opacity < 1.);
        cue.update(Some((0, 0)), &song, 0, 0.1);
        cue.update(Some((0, 1)), &song, 0, 0.125);
        assert_eq!(cue.opacity, 1.);
        cue.update(Some((0, 1)), &song, 0, 0.24);
        assert_eq!(cue.row(0), Some(0));
        let fading = cue.opacity;
        assert!(fading > 0. && fading < 1.);
        cue.update(Some((0, 2)), &song, 0, 0.25);
        assert!(cue.opacity >= fading);
        assert_eq!(cue.text, "E-3");
        cue.update(Some((0, 3)), &song, 0, 0.375);
        cue.update(Some((0, 4)), &song, 0, 0.7);
        assert_eq!(cue.opacity, 0.);
        assert!(cue.text.is_empty());
    }

    #[test]
    fn playing_synth_renders_tracker_text_on_both_star_layers() -> anyhow::Result<()> {
        let mut song = Song::blank();
        song.patterns[0].rows.truncate(4);
        song.instruments[0] = Instrument::preset(Kind::Analog);
        let cell = &mut song.patterns[0].rows[0][0];
        cell.note = Some(48);
        cell.fx = MIDI_MACRO;
        cell.value = 0x8f;
        song.add_video_layer(0);
        let tmp = tempfile::tempdir()?;
        for source in [LayerSource::Horizon, LayerSource::Orbit] {
            song.video_layers[0].source = source;
            let ctx = Context::default();
            let mut stage = Stage::default();
            let mut seen = false;
            audio::export_frames(&song, &tmp.path().join("score.wav"), |index, signal| {
                if index > 3 {
                    return Ok(());
                }
                let input = RawInput {
                    time: Some(index as f64 / audio::FPS as f64),
                    ..Default::default()
                };
                let frame = ctx.run(input, |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        stage.paint(
                            ui,
                            signal,
                            &song,
                            Rect::from_min_size(pos2(10., 10.), vec2(640., 360.)),
                        );
                    });
                });
                seen |= frame.shapes.iter().any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == "C-3 Z8F" && t.opacity_factor > 0.5 && t.override_text_color.is_none() && t.galley.job.sections[0].format.color != t.galley.job.sections[1].format.color));
                Ok(())
            })?;
            assert!(seen, "no visible tracker label in {source:?}");
        }
        Ok(())
    }

    #[test]
    fn overlapping_tracks_stack_at_the_screen_edge() {
        let area = Rect::from_min_size(Pos2::ZERO, vec2(320., 180.));
        let frame = Context::default().run(RawInput::default(), |ctx| {
            let labels = ["C-3 Z8F", "E-4", "Q02"].map(|text| {
                (
                    Label {
                        colors: [AQUA; 5],
                        font: NoteFont::Mono,
                        at: pos2(1., 1.),
                        area,
                        text: text.into(),
                    },
                    1.,
                )
            });
            paint_labels(
                &ctx.layer_painter(LayerId::background()),
                area,
                labels.into(),
            );
        });
        let lines: Vec<_> = frame
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(t) if t.override_text_color.is_none() => {
                    Some(Rect::from_min_size(t.pos, t.galley.size()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(lines.len(), 3);
        assert!(lines.iter().all(|r| area.contains_rect(*r)));
        assert!(lines.windows(2).all(|pair| !pair[0].intersects(pair[1])));
    }

    #[test]
    fn captions_include_chords_and_standalone_commands() {
        let mut cell = Pattern::new(16, 1).rows[0][0];
        assert_eq!(caption(cell), "");
        cell.fx = MIDI_MACRO;
        cell.value = 0x8f;
        assert_eq!(caption(cell), "Z8F");
        cell.note = Some(48);
        assert_eq!(caption(cell), "C-3 Z8F");
        cell.extra_notes[0] = Some(54);
        cell.fx = RETRIG;
        assert_eq!(caption(cell), "C-3 F#3 Q8F");
    }

    #[test]
    fn score_follows_local_rows_chords_pitch_and_velocity() {
        let ctx = Context::default();
        let mut pattern = Pattern::new(16, 1);
        pattern.track_lengths[0] = 5;
        pattern.rows[0][0].note = Some(OFF);
        pattern.rows[1][0].note = Some(36);
        pattern.rows[1][0].extra_notes[0] = Some(72);
        pattern.rows[2][0].note = Some(36);
        pattern.rows[2][0].volume = 10;
        pattern.rows[5][0].note = Some(48);
        let frame = ctx.run(RawInput::default(), |ctx| {
            let label = stars(
                &ctx.layer_painter(LayerId::background()),
                Rect::from_min_size(Pos2::ZERO, vec2(500., 300.)),
                space::Camera {
                    depth: 0.,
                    time: 0.,
                    phase: 0.,
                },
                LayerSource::Horizon,
                &pattern,
                0,
                (1, Some(1)),
            )
            .unwrap();
            assert_eq!(label.text, "C-2 C-5");
            assert_eq!(label.at.x, 150.);
        });
        let Shape::Mesh(mesh) = &frame.shapes.last().unwrap().shape else {
            panic!()
        };
        assert!(mesh.is_valid());
        assert_eq!(mesh.vertices.len(), 27);
        let v = &mesh.vertices;
        assert_eq!(v[0].pos.x, 150.);
        assert!(v[9].pos.y < v[0].pos.y);
        assert!(v[0].color.a() > v[18].color.a());
    }
}
