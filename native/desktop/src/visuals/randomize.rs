use super::*;
use fastrand::Rng;

// Inspect each arranged pattern once. Temporary mute and solo choices should
// not decide which tracks get a visual when the full mix comes back.
fn add_song_layers(song: &mut Song) {
    let mut used = [false; MAX_TRACKS];
    let mut visited = vec![false; song.patterns.len()];
    for &id in &song.order {
        if std::mem::replace(&mut visited[id], true) {
            continue;
        }
        let pattern = &song.patterns[id];
        for (ch, active) in used.iter_mut().take(song.tracks.len()).enumerate() {
            if *active {
                continue;
            }
            *active = pattern
                .rows
                .iter()
                .take(pattern.track_length(ch))
                .any(|row| {
                    let cell = &row[ch];
                    if cell.volume == 0
                        || (cell.note == Some(OFF) && !cell.primary_only)
                        || !std::iter::once(cell.note)
                            .chain(cell.extra_notes)
                            .flatten()
                            .any(|n| n < OFF)
                    {
                        return false;
                    }
                    let instrument = &song.instruments[cell.instrument];
                    match instrument.kind {
                        Kind::Midi => !instrument.device.is_empty(),
                        Kind::Sampler => instrument.sample.is_some(),
                        Kind::Video => instrument.video.is_some(),
                        _ => true,
                    }
                });
        }
    }
    for (ch, active) in used.into_iter().enumerate() {
        if active {
            song.add_video_layer(ch);
        }
    }
}

pub(super) fn apply(song: &mut Song, selected: usize, all: bool, rng: &mut Rng) {
    roll(song, selected, all, false, rng);
}

pub(super) fn in_place(song: &mut Song, selected: usize, rng: &mut Rng) {
    roll(song, selected, false, true, rng);
}

fn roll(song: &mut Song, selected: usize, all: bool, keep_layout: bool, rng: &mut Rng) {
    if all {
        add_song_layers(song);
    }
    if !all || song.video_layers.is_empty() {
        song.add_video_layer(selected);
    }
    let hue = rng.f32();
    let reverse = rng.bool();
    let mut modes = GRAPHICS;
    rng.shuffle(&mut modes);
    let count = song.video_layers.len();
    let mut next = 0;
    for i in 0..count {
        let ch = song.video_layers[i].track;
        if !all && ch != selected {
            continue;
        }
        let video = song.video_layers[i].source == LayerSource::Picture || video_track(song, ch);
        let layer = &mut song.video_layers[i];
        if video {
            if !matches!(layer.source, LayerSource::Clip(_) | LayerSource::Picture) {
                layer.source = LayerSource::Instrument
            }
        } else {
            // Prefer a fresh mode from the shuffled deck.
            let slot = next % modes.len();
            if modes[slot] == layer.source {
                let other = (slot + 1) % modes.len();
                modes.swap(slot, other);
            }
            layer.source = modes[slot];
            next += 1;
        }
        let mut range = |lo: f32, hi: f32| lo + (hi - lo) * rng.f32();
        if !keep_layout {
            let base = i == 0;
            let spread = if base { 0.045 } else { 0.22 };
            if !layer.pinned {
                layer.center = [
                    range(0.5 - spread, 0.5 + spread),
                    range(0.5 - spread * 0.7, 0.5 + spread * 0.7),
                ];
            }
            layer.scale = if base {
                range(1., 1.16)
            } else {
                range(0.64, 1.08)
            };
            layer.opacity = if base {
                range(0.82, 1.)
            } else {
                range(0.48, 0.79)
            };
        }
        let previous = song.tracks[ch].visual_params(layer.source);
        let params = VisualParams {
            note_font: previous.note_font,
            shape: if video {
                range(1.05, 1.56)
            } else {
                range(0.65, 1.54)
            },
            detail: range(0.45, 1.65),
            response: if video {
                range(0.6, 1.4)
            } else {
                range(0.84, 1.76)
            },
            beat_zoom: range(0.08, 0.62),
            drift: range(0.06, 0.48),
            ghost: range(0., 0.35),
            soft_edges: previous.soft_edges,
            clip_mirror: previous.clip_mirror,
            clip_datamosh: previous.clip_datamosh,
            grade: visual_fx::palette(
                hue + (i % 3) as f32 * 0.065,
                match layer.source {
                    LayerSource::Horizon
                    | LayerSource::Plasma
                    | LayerSource::Echo
                    | LayerSource::Orbit => 4,
                    _ => 3,
                },
                reverse ^ (i % 2 == 1),
                rng,
            ),
        };
        song.tracks[ch].set_visual_params(layer.source, params);
    }
    if all {
        song.scene_depth = 0.4 + 0.6 * rng.f32();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn in_place_changes_only_the_clicked_graphic() {
        let mut song = Song::blank();
        song.add_video_layer(0);
        song.add_video_layer(1);
        let original = song.video_layers[1].clone();
        let other = serde_json::to_value(&song.tracks[0]).unwrap();
        let mut rng = Rng::with_seed(1234);
        for _ in 0..32 {
            let previous = song.video_layers[1].source;
            in_place(&mut song, 1, &mut rng);
            let result = &song.video_layers[1];
            assert_ne!(previous, result.source);
            assert_eq!(result.scale, original.scale);
            assert_eq!(result.center, original.center);
            assert_eq!(result.opacity, original.opacity);
            assert_eq!(serde_json::to_value(&song.tracks[0]).unwrap(), other);
        }
    }

    #[test]
    fn all_adds_sounding_tracks_across_the_arrangement_once() {
        let mut song = Song::blank();
        song.patterns[0].rows[0][0].note = Some(36);
        let mut second = Pattern::new(16, song.tracks.len());
        second.rows[7][2].extra_notes[1] = Some(42);
        second.note_columns[2] = 3;
        second.rows[1][3].note = Some(OFF);
        second.rows[2][4].fx = 1;
        second.rows[6][5].note = Some(39);
        second.track_lengths[5] = 4;
        second.rows[0][6].note = Some(60); // empty sampler
        second.rows[0][7].note = Some(60);
        song.instruments[7].device = "Synth".into();
        second.rows[0][8].note = Some(60);
        second.rows[0][8].volume = 0;
        song.patterns.push(second);
        let mut unused = Pattern::new(16, song.tracks.len());
        unused.rows[0][10].note = Some(60);
        song.patterns.push(unused);
        song.order = vec![0, 1, 0, 1];
        song.tracks[2].mute = true;
        let mut rng = Rng::with_seed(19);
        for _ in 0..2 {
            apply(&mut song, 12, true, &mut rng);
            assert_eq!(
                song.video_layers
                    .iter()
                    .map(|l| l.track)
                    .collect::<Vec<_>>(),
                [0, 2, 7]
            );
            assert!(song.tracks[2].mute);
            for layer in &song.video_layers {
                assert!(
                    song.tracks[layer.track]
                        .visual_params(layer.source)
                        .grade
                        .gradient
                );
            }
            song.validate().unwrap();
        }
    }

    #[test]
    fn all_keeps_existing_layers_and_single_never_adds_other_tracks() {
        let mut song = Song::blank();
        song.patterns[0].rows[0][1].note = Some(38);
        song.patterns[0].rows[1][4].note = Some(60);
        let mut rng = Rng::with_seed(17);
        apply(&mut song, 4, false, &mut rng);
        assert_eq!(song.video_layers.len(), 1);
        song.video_layers[0].solo = true;
        apply(&mut song, 4, true, &mut rng);
        assert_eq!(song.video_layers.len(), 2);
        assert_eq!(song.video_layers[0].track, 4);
        assert!(song.video_layers[0].solo);
        assert_eq!(song.video_layers[1].track, 1);
    }

    #[test]
    fn both_actions_generate_fresh_colors_including_video() {
        let mut song = Song::blank();
        song.instruments[1] = Instrument::preset(Kind::Video);
        song.add_video_layer(0);
        song.add_video_layer(1);
        let mut rng = Rng::with_seed(42);
        let mut last = [ColorGrade::default(); 2];
        for i in 0..32 {
            let all = i % 2 == 0;
            apply(&mut song, 1, all, &mut rng);
            for (layer, previous) in song.video_layers.iter().zip(&mut last) {
                let grade = song.tracks[layer.track].visual_params(layer.source).grade;
                assert!(grade.gradient && (3..=4).contains(&grade.colors));
                assert_eq!(grade.stops != previous.stops, all || layer.track == 1);
                *previous = grade;
            }
        }
    }

    #[test]
    fn empty_scene_and_clip_routing() {
        let mut song = Song::blank();
        let mut rng = Rng::with_seed(19);
        apply(&mut song, 3, true, &mut rng);
        assert_eq!(song.video_layers.len(), 1);
        assert_eq!(song.video_layers[0].track, 3);
        song.instruments[0] = Instrument::preset(Kind::Video);
        song.instruments[1] = Instrument::preset(Kind::Video);
        song.add_video_layer(0);
        song.video_layers[1].source = LayerSource::Clip(1);
        song.video_layers[1].solo = true;
        let before = serde_json::to_value(&song.video_layers[0]).unwrap();
        apply(&mut song, 0, false, &mut rng);
        assert_eq!(before, serde_json::to_value(&song.video_layers[0]).unwrap());
        assert_eq!(song.video_layers[1].source, LayerSource::Clip(1));
        assert!(song.video_layers[1].solo);
    }

    #[test]
    fn only_selected_or_assigned_layers_change() {
        let mut song = Song::blank();
        let mut rng = Rng::with_seed(73);
        song.instruments[1] = Instrument::preset(Kind::Video);
        song.add_video_layer(1);
        song.video_layers[0].mute = true;
        let mut original = serde_json::to_value(&song).unwrap();
        apply(&mut song, 2, false, &mut rng);
        assert_eq!(song.video_layers.len(), 2);
        let after = serde_json::to_value(&song).unwrap();
        assert_eq!(original["video_layers"][0], after["video_layers"][0]);
        assert_eq!(original["tracks"][1], after["tracks"][1]);
        assert_eq!(original["scene_depth"], after["scene_depth"]);
        for _ in 0..32 {
            apply(&mut song, 2, true, &mut rng);
            song.validate().unwrap();
            assert_eq!(song.video_layers.len(), 2);
            assert_eq!(song.video_layers[0].source, LayerSource::Instrument);
            assert!(song.video_layers[0].mute);
            assert!(GRAPHICS.contains(&song.video_layers[1].source));
        }
        let after = serde_json::to_value(&song).unwrap();
        for name in ["video_layers", "scene_depth"] {
            original[name] = after[name].clone();
        }
        for ch in [1, 2] {
            original["tracks"][ch]["visuals"] = after["tracks"][ch]["visuals"].clone();
        }
        assert_eq!(original, after);
    }
}
