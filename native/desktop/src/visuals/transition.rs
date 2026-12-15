use super::*;

#[derive(Default, Clone, Copy)]
pub(super) struct Activity {
    time: Option<f64>,
    phase: f32,
    pub clip: Option<(usize, usize)>,
}

impl Activity {
    pub fn advance(&mut self, time: f64, sounding: bool, bpm: f64) -> f32 {
        // Count a frame on first contact so even a one-frame drum hit registers.
        // Repeated previews at the same timestamp must not advance twice.
        let dt = self.time.map_or(1. / 60., |last| (time - last).max(0.)) as f32;
        self.time = Some(time);
        let beat = 60. / bpm as f32;
        let delta = if sounding {
            let attack = (beat / 10.).clamp(0.035, 0.065);
            let elapsed = if self.phase == 0. {
                dt.min(1. / 30.)
            } else {
                dt
            };
            elapsed / attack
        } else {
            -dt / (beat * 0.4).clamp(0.12, 0.32)
        };
        self.phase = (self.phase + delta).clamp(0., 1.);
        let x = self.phase;
        x * x * (3. - 2. * x)
    }
}

// Store only the visible parameters, never a copy of the song or its audio.
pub(super) struct Look {
    pub layer: VideoLayer,
    pub params: VisualParams,
    pub picture: video::Picture,
}

pub(super) struct Fade {
    pub from: Vec<Vec<Look>>,
    target: Option<usize>,
    depth: f32,
    beat: f32,
    time: f64,
    elapsed: f32,
    playing: bool,
}

impl Fade {
    pub fn applies(&self, ch: usize) -> bool {
        self.target.is_none_or(|target| target == ch)
    }

    pub fn advance(&mut self, time: f64, beat: f32, playing: bool, bpm: f64) -> f32 {
        // Use the sequencer's actual beat clock, including tempo effects. When
        // stopped or restarting, finish the dissolve at the project tempo.
        if self.playing && playing && beat >= self.beat {
            self.elapsed += beat - self.beat;
        } else {
            self.elapsed += ((time - self.time).max(0.) * bpm / 60.) as f32;
        }
        self.time = time;
        self.beat = beat;
        self.playing = playing;
        let x = self.elapsed.min(1.);
        x * x * (3. - 2. * x)
    }

    pub fn depth(&self, target: f32, mix: f32) -> f32 {
        self.depth + mix * (target - self.depth)
    }
}

impl Stage {
    pub(crate) fn start_fade(
        &mut self,
        song: &Song,
        target: Option<usize>,
        time: f64,
        beat: f32,
        playing: bool,
    ) {
        let mut previous = self.fade.take();
        let mix = previous
            .as_mut()
            .map_or(1., |f| f.advance(time, beat, playing, song.bpm));
        let depth = previous
            .as_ref()
            .map_or(song.scene_depth, |f| f.depth(song.scene_depth, mix));
        let mut fade = Fade {
            from: (0..MAX_TRACKS).map(|_| Vec::new()).collect(),
            target,
            depth,
            time,
            beat,
            playing,
            elapsed: 0.,
        };
        for layer in &song.video_layers {
            let track = layer.track;
            if !fade.applies(track) {
                continue;
            }
            let looks = &mut fade.from[track];
            let mut layer = layer.clone();
            if let Some(old) = &mut previous
                && old.applies(track)
                && mix < 1.
            {
                // A second roll starts at the current blend. Bound the number
                // of render passes even when the shortcut is tapped rapidly.
                *looks = std::mem::take(&mut old.from[track]);
                for look in &mut *looks {
                    look.layer.opacity *= 1. - mix;
                }
                layer.opacity *= mix;
            }
            if layer.opacity > 0. {
                looks.push(Look {
                    params: song.tracks[track].visual_params(layer.source),
                    picture: std::mem::take(&mut self.pictures[track]),
                    layer,
                });
            }
            if looks.len() > 3 {
                let weakest = looks
                    .iter()
                    .enumerate()
                    .min_by(|a, b| a.1.layer.opacity.total_cmp(&b.1.layer.opacity))
                    .unwrap()
                    .0;
                looks.remove(weakest);
            }
        }
        self.fade = Some(fade);
    }

    // Texture IDs are local to the preview and fullscreen egui contexts.
    pub(crate) fn clear_textures(&mut self) {
        self.feather = None;
        self.history = Default::default();
        for picture in &mut self.pictures {
            *picture = Default::default();
        }
        if let Some(fade) = &mut self.fade {
            for look in fade.from.iter_mut().flatten() {
                look.picture = Default::default();
            }
        }
    }

    pub(crate) fn cancel_fade(&mut self) {
        self.fade = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_beat_even_with_tempo_changes_pause_and_repeated_previews() {
        let mut stage = Stage::default();
        let song = Song::blank();
        stage.start_fade(&song, None, 0., 4., true);
        let fade = stage.fade.as_mut().unwrap();
        assert_eq!(fade.advance(0.25, 4.5, true, 120.), 0.5);
        assert_eq!(fade.advance(0.25, 4.5, true, 120.), 0.5);
        assert_eq!(fade.advance(0.75, 5., true, 60.), 1.);
        for bpm in [60., 120., 180.] {
            stage.start_fade(&song, None, 0., 0., false);
            let fade = stage.fade.as_mut().unwrap();
            assert_eq!(fade.advance(30. / bpm, 0., false, bpm), 0.5);
            assert_eq!(fade.advance(60. / bpm, 0., false, bpm), 1.);
        }
    }

    #[test]
    fn activity_reverses_without_reset_and_reaches_black() {
        let mut a = Activity::default();
        assert_eq!(a.advance(0., false, 120.), 0.);
        let first = a.advance(1., true, 120.);
        assert!(first > 0. && first < 1.);
        assert_eq!(a.advance(1., true, 120.), first);
        assert_eq!(a.advance(1.1, true, 120.), 1.);
        let mut faster = a;
        let tail = a.advance(1.2, false, 120.);
        assert!((tail - 0.5).abs() < 0.001);
        assert!(faster.advance(1.2, false, 180.) < tail);
        let retrigger = a.advance(1.21, true, 120.);
        assert!(retrigger > tail && retrigger < 1.);
        assert_eq!(a.advance(1.5, false, 120.), 0.);
    }

    #[test]
    fn both_live_modes_draw_during_the_fade_and_respect_silence() {
        struct Signal(f32, bool);
        impl audio::SceneSignal for Signal {
            fn playing(&self) -> bool {
                true
            }
            fn visual_beats(&self) -> f32 {
                self.0
            }
            fn track_meter(&self, _: usize) -> f32 {
                if self.1 { 0.5 } else { 0. }
            }
            fn visual_track(&self, _: usize) -> [f32; 256] {
                [0.2; 256]
            }
            fn track_video_position(&self, _: usize) -> Option<(usize, usize)> {
                None
            }
        }
        let ctx = Context::default();
        let mut stage = Stage::default();
        let mut song = Song::blank();
        song.add_video_layer(0);
        song.video_layers[0].source = LayerSource::Kaleido;
        stage.start_fade(&song, None, 0., 0., true);
        song.video_layers[0].source = LayerSource::Plasma;
        for (beat, active, expected) in [
            (0., true, 1),
            (0.5, true, 2),
            (0.75, false, 2),
            (1., true, 1),
            (2., false, 0),
        ] {
            let frame = ctx.run(
                RawInput {
                    time: Some(beat as f64 * 0.4),
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                        stage.paint(
                            ui,
                            &Signal(beat, active),
                            &song,
                            Rect::from_min_size(Pos2::ZERO, vec2(640., 360.)),
                        );
                    });
                },
            );
            let surfaces = frame
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Mesh(m) if m.vertices.len() == 128 * 44 => Some(m.vertices[0].color.a()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(surfaces.len(), expected);
            if beat == 0.5 {
                assert!(surfaces.iter().all(|v| (125..=130).contains(v)));
            }
        }
        assert!(stage.fade.is_none());
    }

    #[test]
    fn rapid_rolls_keep_the_visible_mix_bounded_and_track_local() {
        let mut stage = Stage::default();
        let mut song = Song::blank();
        song.add_video_layer(0);
        song.add_video_layer(1);
        for n in 0..15 {
            stage.start_fade(&song, Some(0), 0., n as f32 * 0.5, true);
            let fade = stage.fade.as_ref().unwrap();
            assert!(fade.from[1].is_empty());
            assert!(fade.from[0].len() <= 3);
            if n == 1 {
                assert_eq!(fade.from[0].len(), 2);
                assert_eq!(fade.from[0][0].layer.opacity, 0.5);
            }
        }
    }
}
