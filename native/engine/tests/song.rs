use chasm_engine::*;
#[test]
fn transport() {
    let s = Song {
        bpm: 120.,
        ..Song::default()
    };
    let mut t = Transport::new(None);
    let events: Vec<_> = (0..=384000)
        .filter_map(|n| t.advance(&s, 48000).map(|p| (n, p)))
        .collect();
    assert_eq!(events.len(), 385);
    for (i, (frame, p)) in events.iter().enumerate() {
        assert_eq!(*frame, i * 1000);
        assert_eq!(p.tick as usize, i % 6);
        assert_eq!(p.row, i / 6 % 32);
        assert_eq!(p.pattern, i / 192 % 2);
        assert_eq!(p.wrapped, i == 384);
    }
}
#[test]
fn live_tempo() {
    let mut s = Song {
        bpm: 120.,
        ..Song::default()
    };
    let mut t = Transport::new(Some(1));
    for n in 0..=750 {
        if n == 500 {
            s.bpm = 240.;
        }
        let event = t.advance(&s, 48000);
        assert_eq!(event.is_some(), n == 0 || n == 750);
        if let Some(e) = event {
            assert_eq!(e.pattern, 1);
        }
    }
}
#[test]
fn legacy() {
    let s = Song::from_json(include_str!("../../../idm-songs/idm-break-52.json")).unwrap();
    let c = s.patterns[0].rows[0][0];
    assert_eq!(c.note, Some(28));
    assert_eq!(c.volume, 114);
    assert_eq!(s.patterns.len(), 52);
    assert!(
        Song::from_json(r#"{"patterns":[{"channels":[{"0":{"n":"C-4"}}]}],"order":[9]}"#).is_err()
    );
}
#[test]
fn roundtrip() {
    let s = Song::default();
    let json = serde_json::to_string(&s).unwrap();
    assert_eq!(
        serde_json::to_string(&Song::from_json(&json).unwrap()).unwrap(),
        json
    );
}

#[test]
fn fractional_intervals_do_not_accumulate_drift() {
    let song = Song {
        bpm: 137.5,
        ..Song::default()
    };
    let mut transport = Transport::new(Some(1));
    let mut count = 0;
    for frame in 0..441_000 {
        if let Some(tick) = transport.advance(&song, 44_100) {
            assert_eq!(tick.pattern, 1);
            let ideal = count as f64 * 44_100.0 * 2.5 / song.bpm;
            assert_eq!(frame, ideal.ceil() as usize);
            count += 1;
        }
    }
    assert_eq!(count, 550);
}

#[test]
fn web_song_order_and_note_off() {
    let song=Song::from_json(r#"{"bpm":100,"patterns":[{"channels":[{"0":{"n":"C#4"},"1":{"n":"=="}}],"length":2}],"order":[{"pattern":0,"repeat":2}]}"#).unwrap();
    assert_eq!(song.patterns[0].rows[0][0].note, Some(61));
    assert_eq!(song.patterns[0].rows[1][0].note, Some(OFF));
    assert_eq!(song.order, [0, 0]);
    for json in [
        include_str!("../../../idm-songs/idm-drill-55.json"),
        include_str!("../../../idm-songs/idm-glitch-50.json"),
    ] {
        Song::from_json(json).unwrap();
    }
}

#[test]
fn filter_envelope_compatibility() {
    let mut json = serde_json::to_value(Song::default()).unwrap();
    let instrument = json["instruments"][3].as_object_mut().unwrap();
    instrument.remove("filter_env");
    let mut old = Song::from_json(&json.to_string()).unwrap();
    assert_eq!(old.instruments[3].filter_env.depth, 0.);
    old.instruments[3].filter_env.depth = -3.5;
    let restored = Song::from_json(&serde_json::to_string(&old).unwrap()).unwrap();
    assert_eq!(restored.instruments[3].filter_env.depth, -3.5);
    old.instruments[3].filter_env.sustain = 1.5;
    assert!(old.validate().is_err());
}

fn collect_ticks(song: &Song, pattern: Option<usize>, count: usize) -> Vec<Tick> {
    song.validate().unwrap();
    let mut transport = Transport::new(pattern);
    (0..count * 4000)
        .filter_map(|_| transport.advance(song, 48_000))
        .take(count)
        .collect()
}

#[test]
fn qxy_counts_ticks_remembers_parameter_and_stops_at_note_off() {
    let mut song = Song::blank();
    song.ticks = 6;
    let rows = &mut song.patterns[0].rows;
    rows[0][0] = Cell {
        note: Some(60),
        volume: 127,
        fx: RETRIG,
        value: 0x72,
        ..Cell::default()
    };
    rows[1][0].fx = RETRIG; // Q00 continues the countdown even on tick zero.
    rows[2][0].fx = RETRIG;
    rows[2][0].note = Some(OFF);
    rows[3][0].fx = RETRIG;
    rows[0][1].fx = RETRIG;
    rows[0][1].value = 1; // No held note on the adjacent track.
    let ticks = collect_ticks(&song, None, 24);
    let hits: Vec<_> = ticks
        .iter()
        .filter_map(|t| {
            assert_eq!(t.retriggers[1], None);
            t.retriggers[0].map(|v| (t.row, t.tick, v))
        })
        .collect();
    assert_eq!(
        hits,
        [(0, 2, 128), (0, 4, 64), (1, 0, 32), (1, 2, 16), (1, 4, 8)]
    );
}

#[test]
fn lb2_repeats_only_the_marked_track_twice() {
    let mut song = Song::blank();
    song.ticks = 3;
    let rows = &mut song.patterns[0].rows;
    rows[1][0].fx = LOCAL_LOOP;
    rows[1][0].value = 0xb0;
    rows[2][0].fx = LOCAL_LOOP;
    rows[2][0].value = 0xb2;
    let expected = [0, 1, 2, 1, 2, 1, 2, 3, 4];
    let ticks = collect_ticks(&song, Some(0), expected.len() * 3);
    for (n, tick) in ticks.iter().enumerate() {
        assert_eq!(tick.row, n / 3);
        assert_eq!(tick.track_rows[0], expected[n / 3]);
        assert_eq!(tick.track_rows[1], tick.row as u8);
    }
}

#[test]
fn polymetric_tracks_keep_phase_until_pattern_changes() {
    let mut song = Song::blank();
    song.ticks = 1;
    song.patterns[0].resize(4, 0, 3);
    song.patterns[0].resize(4, 1, 5);
    song.patterns.push(song.patterns[0].clone());
    song.order = vec![0, 0, 1];
    let ticks = collect_ticks(&song, None, 13);
    for (n, tick) in ticks.iter().enumerate() {
        let phase = if n < 8 { n } else { n % 4 };
        assert_eq!(tick.pattern, usize::from((8..12).contains(&n)));
        assert_eq!(tick.wrapped, n == 12);
        assert_eq!(tick.row, n % 4);
        assert_eq!(tick.track_rows[0], (phase % 3) as u8);
        assert_eq!(tick.track_rows[1], (phase % 5) as u8);
        assert_eq!(tick.track_rows[2], (n % 4) as u8);
    }
    let looping = collect_ticks(&song, Some(0), 8);
    assert_eq!(looping[4].track_rows[..3], [1, 4, 0]);
    assert!(looping[4].wrapped);
}

#[test]
fn lane_lengths_and_commands_roundtrip_and_old_projects_follow_master() {
    let mut song = Song::blank();
    let pattern = &mut song.patterns[0];
    pattern.resize(4, 0, 7);
    pattern.rows[6][0].fx = RETRIG;
    pattern.rows[6][0].value = 0x93;
    pattern.rows[1][1].fx = LOCAL_LOOP;
    pattern.rows[1][1].value = 0xb1;
    let mut json = serde_json::to_value(&song).unwrap();
    let restored = Song::from_json(&json.to_string()).unwrap();
    let pattern = &restored.patterns[0];
    assert_eq!(pattern.length(), 4);
    assert_eq!(pattern.track_length(0), 7);
    assert_eq!(pattern.track_length(1), 4);
    assert_eq!(pattern.rows, song.patterns[0].rows);
    json["patterns"][0]["track_lengths"][0] = 8.into();
    assert!(Song::from_json(&json.to_string()).is_err());
    let old = json["patterns"][0].as_object_mut().unwrap();
    old.remove("master_rows");
    old.remove("track_lengths");
    let restored = Song::from_json(&json.to_string()).unwrap();
    let pattern = &restored.patterns[0];
    assert_eq!(pattern.length(), 7);
    assert!((0..MAX_TRACKS).all(|ch| pattern.track_length(ch) == 7));
}

#[test]
fn master_dynamics_roundtrip_and_legacy_defaults() {
    let mut song = Song::blank();
    song.master_fx.enabled = true;
    song.master_fx.drive_db = 6.;
    let mut json = serde_json::to_value(&song).unwrap();
    assert_eq!(
        Song::from_json(&json.to_string()).unwrap().master_fx,
        song.master_fx
    );
    json["master_fx"]["ceiling_db"] = 1.into();
    assert!(Song::from_json(&json.to_string()).is_err());
    json.as_object_mut().unwrap().remove("master_fx");
    assert_eq!(
        Song::from_json(&json.to_string()).unwrap().master_fx,
        MasterFx::default()
    );
}

#[test]
fn chord_columns_roundtrip_and_retrigger_without_a_root() {
    let mut song = Song::blank();
    let p = &mut song.patterns[0];
    p.note_columns[0] = 4;
    p.rows[0][0].extra_notes = [Some(64), None, Some(72)];
    p.rows[0][0].fx = RETRIG;
    p.rows[0][0].value = 2;
    p.rows[1][0].extra_notes = [Some(OFF), None, Some(OFF)];
    p.rows[1][0].fx = RETRIG;
    let restored = Song::from_json(&serde_json::to_string(&song).unwrap()).unwrap();
    assert_eq!(restored.patterns[0].note_columns[0], 4);
    assert_eq!(restored.patterns[0].rows, song.patterns[0].rows);
    let ticks = collect_ticks(&restored, None, 12);
    assert!(ticks[2].retriggers[0].is_some());
    assert!(ticks[6..].iter().all(|t| t.retriggers[0].is_none()));
    song.patterns[0].rows[0][0].extra_notes[0] = Some(129);
    assert!(song.validate().is_err());
    let mut legacy = serde_json::to_value(Song::blank()).unwrap();
    legacy["patterns"][0]
        .as_object_mut()
        .unwrap()
        .remove("note_columns");
    let restored = Song::from_json(&legacy.to_string()).unwrap();
    assert_eq!(restored.patterns[0].note_columns, [1; MAX_TRACKS]);
}

#[test]
fn queued_song_patterns_resolve_repeats_and_unlisted_one_shots() {
    let mut song = Song::blank();
    song.bpm = 125.;
    song.ticks = 1;
    song.patterns = vec![Pattern::new(2, MAX_TRACKS); 4];
    song.order = vec![0, 1, 2, 1];
    let mut clock = Transport::new(None);
    let next = |clock: &mut Transport| clock.advance(&song, 50).unwrap().pattern;
    assert_eq!(next(&mut clock), 0);
    clock.queue_pattern(1);
    clock.queue_pattern(2);
    assert_eq!(next(&mut clock), 0);
    assert_eq!(next(&mut clock), 2);
    assert_eq!(clock.order_position(), Some(2));
    clock.queue_pattern(3);
    assert_eq!(next(&mut clock), 2);
    assert_eq!(next(&mut clock), 3);
    assert_eq!(clock.order_position(), None);
    assert_eq!(next(&mut clock), 3);
    assert_eq!(next(&mut clock), 1);
    assert_eq!(clock.order_position(), Some(3));
}

#[test]
fn layers_keep_their_order_and_positions() {
    let mut song = Song::blank();
    song.add_video_layer(6);
    song.add_video_layer(3);
    song.add_video_layer(6);
    song.video_layers[0].center = [0.1, 0.8];
    song.video_layers[1].source = LayerSource::Clip(2);
    let restored = Song::from_json(&serde_json::to_string(&song).unwrap()).unwrap();
    assert_eq!(restored.video_layers.len(), 2);
    assert_eq!(restored.video_layers[0].track, 6);
    assert_eq!(restored.video_layers[0].center, [0.1, 0.8]);
    assert_eq!(restored.video_layers[1].source, LayerSource::Clip(2));
    song.video_layers[0].track = 3;
    assert!(song.validate().is_err());
}
