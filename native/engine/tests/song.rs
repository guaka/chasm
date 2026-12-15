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
