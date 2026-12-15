use super::*;
use anyhow::{Context, bail};
use serde_json::Value;

impl Song {
    pub fn from_json(text: &str) -> Result<Self> {
        Self::from_value(serde_json::from_str(text)?)
    }

    pub fn from_value(json: Value) -> Result<Self> {
        let mut song = if json.get("version").is_some() {
            serde_json::from_value(json)?
        } else {
            legacy(&json)?
        };
        song.validate()?;
        // Sessions made before the layer mixer have attached videos but no
        // routing. Early autosaves also wrote an empty list on first edit.
        if song.video_layers.is_empty()
            && !song.video_layers_cleared
            && song.instruments.iter().any(|i| i.video.is_some())
        {
            for ch in 0..song.tracks.len() {
                if song.instruments[ch].video.is_some()
                    || song.patterns.iter().any(|p| {
                        p.rows.iter().take(p.track_length(ch)).any(|row| {
                            let c = row[ch];
                            song.instruments[c.instrument].video.is_some()
                                && std::iter::once(c.note)
                                    .chain(c.extra_notes)
                                    .flatten()
                                    .any(|n| n < OFF)
                        })
                    })
                {
                    song.add_video_layer(ch);
                    song.video_layers.last_mut().unwrap().source = LayerSource::Instrument;
                }
            }
        }
        Ok(song)
    }
}
fn legacy(v: &Value) -> Result<Song> {
    let mut s = Song::blank();
    let patterns = v["patterns"]
        .as_array()
        .context("Expected Chasm patterns")?;
    ensure!(
        (1..=256).contains(&patterns.len()),
        "Unsupported pattern count"
    );
    s.bpm = v["bpm"].as_f64().unwrap_or(125.);
    s.patterns.clear();
    s.order.clear();
    for (i, t) in s.tracks.iter_mut().enumerate() {
        if let Some(name) = v["trackNames"][i].as_str() {
            t.name = name.into();
        }
        t.mute = v["mutedTracks"]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x == i));
        t.solo = v["soloedTracks"]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x == i));
        let kind = match v["trackInstruments"][i.to_string()].as_str() {
            Some("303") => Kind::Acid,
            Some(_) => Kind::Analog,
            None => s.instruments[i].kind,
        };
        s.instruments[i] = Instrument {
            channel: i as u8,
            ..Instrument::preset(kind)
        };
    }
    for p in patterns {
        let len = p["length"]
            .as_u64()
            .or(v["patternLength"].as_u64())
            .unwrap_or(64) as usize;
        ensure!((1..=256).contains(&len), "Invalid pattern length");
        let mut pat = Pattern::new(len, s.tracks.len());
        let channels = p["channels"].as_array().context("Missing channels")?;
        ensure!(channels.len() <= s.tracks.len(), "More than 16 channels");
        for (ch, channel) in channels.iter().enumerate() {
            let kit = matches!(
                v["trackInstruments"][ch.to_string()].as_str(),
                Some("808" | "909")
            );
            for (r, row) in pat.rows.iter_mut().enumerate() {
                let step = if channel.is_array() {
                    &channel[r]
                } else {
                    &channel[r.to_string()]
                };
                if step.is_null() {
                    continue;
                }
                let c = &mut row[ch];
                let field = |a: &str, b: &str| step[a].as_str().or(step[b].as_str()).unwrap_or("");
                c.note = parse_note(field("n", "note"))?;
                if kit && let Some(n @ 0..=127) = c.note {
                    let k = match n {
                        35 | 36 => Kind::Kick,
                        38 | 40 => Kind::Snare,
                        39 => Kind::Clap,
                        _ => Kind::Hat,
                    };
                    c.instrument = if let Some(idx) = s.instruments.iter().position(|i| i.kind == k)
                    {
                        idx
                    } else {
                        s.instruments.push(Instrument::preset(k));
                        s.instruments.len() - 1
                    };
                }
                let vol = field("v", "vol");
                c.volume = if vol.len() == 2 && vol.bytes().all(|b| b.is_ascii_digit()) {
                    (vol.parse::<f32>()? * 1.27).round() as u8
                } else {
                    u8::from_str_radix(vol, 16)
                        .map_or(64, |v| (v as f32 * 127. / 255.).round() as u8)
                };
                let cmd = field("fx", "fxCmd");
                if cmd.eq_ignore_ascii_case("Q") || cmd.eq_ignore_ascii_case("L") {
                    c.fx = if cmd.eq_ignore_ascii_case("Q") {
                        RETRIG
                    } else {
                        LOCAL_LOOP
                    };
                    c.value = u8::from_str_radix(field("fv", "fxVal"), 16).unwrap_or(0);
                } else if let Ok(cc @ 0..=127) = cmd.parse::<u8>() {
                    c.fx = 128 + cc;
                    c.value = u8::from_str_radix(field("fv", "fxVal"), 16).unwrap_or(0);
                }
            }
        }
        s.patterns.push(pat);
    }
    if let Some(order) = v["order"].as_array() {
        for entry in order {
            let index = entry
                .as_u64()
                .or(entry["pattern"].as_u64())
                .context("Invalid order")? as usize;
            let repeat = entry["repeat"].as_u64().unwrap_or(1) as usize;
            ensure!(repeat <= 4096 - s.order.len(), "Order too long");
            s.order.extend(std::iter::repeat_n(index, repeat));
        }
    }
    if s.order.is_empty() {
        s.order.extend(0..s.patterns.len());
    }
    Ok(s)
}
fn parse_note(text: &str) -> Result<Option<u8>> {
    let text = text.trim();
    match text {
        "" | "---" | "..." => return Ok(None),
        "==" | "===" | "OFF" | "^^^" => return Ok(Some(OFF)),
        _ => {}
    }
    let key = match text.chars().next().unwrap().to_ascii_uppercase() {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => bail!("Invalid note {text}"),
    };
    let (offset, oct) = match &text[1..] {
        s if s.starts_with('#') => (1, &s[1..]),
        s if s.starts_with('b') => (-1, &s[1..]),
        s => (0, s.trim_start_matches('-')),
    };
    let n = 12 * (1 + oct.parse::<u8>()? as i32) + key + offset;
    ensure!((0..=127).contains(&n), "Out of range {text}");
    Ok(Some(n as u8))
}

#[test]
fn migrate_video_tracks_once_including_nondefault_instruments() {
    let mut song = Song::blank();
    for ch in [6, 7, 8] {
        song.instruments[ch].video = Some(Video::default());
    }
    song.patterns[0].rows[2][4].instrument = 6;
    song.patterns[0].rows[2][4].note = Some(60);
    let mut legacy = serde_json::to_value(song).unwrap();
    legacy
        .as_object_mut()
        .unwrap()
        .remove("video_layers_cleared");
    assert_eq!(
        Song::from_value(legacy.clone()).unwrap().video_layers.len(),
        4
    );
    legacy.as_object_mut().unwrap().remove("video_layers");
    let mut restored = Song::from_value(legacy).unwrap();
    assert_eq!(
        restored
            .video_layers
            .iter()
            .map(|l| l.track)
            .collect::<Vec<_>>(),
        [4, 6, 7, 8]
    );
    assert!(
        restored
            .video_layers
            .iter()
            .all(|l| l.source == LayerSource::Instrument)
    );
    restored.video_layers.clear();
    restored.video_layers_cleared = true;
    assert!(
        Song::from_value(serde_json::to_value(restored).unwrap())
            .unwrap()
            .video_layers
            .is_empty()
    );
}

#[test]
fn depth_defaults_and_round_trips() {
    let mut song = Song::blank();
    song.scene_depth = 0.34;
    let mut value = serde_json::to_value(&song).unwrap();
    assert_eq!(Song::from_value(value.clone()).unwrap().scene_depth, 0.34);
    value.as_object_mut().unwrap().remove("scene_depth");
    assert_eq!(
        Song::from_value(value).unwrap().scene_depth,
        Song::blank().scene_depth
    );
    song.scene_depth = 1.1;
    assert!(song.validate().is_err());
}

#[test]
fn old_track_arrays_restore_and_it_timing_runs_on_sample_clock() -> Result<()> {
    let mut json = serde_json::to_value(Song::blank())?;
    for key in ["track_lengths", "note_columns"] {
        json["patterns"][0][key]
            .as_array_mut()
            .unwrap()
            .truncate(16);
    }
    let mut song = Song::from_value(json)?;
    assert_eq!(song.tracks.len(), 16);
    assert_eq!(song.patterns[0].note_columns, [1; MAX_TRACKS]);
    let row = &mut song.patterns[0].rows[0];
    row[0].fx = b'A';
    row[0].value = 3;
    row[1].fx = b'T';
    row[1].value = 100;
    let mut transport = Transport::new(None);
    let events: Vec<_> = (0..=3600)
        .filter_map(|n| transport.advance(&song, 48000).map(|t| (n, t.row, t.tick)))
        .collect();
    assert_eq!(
        events,
        [(0, 0, 0), (1200, 0, 1), (2400, 0, 2), (3600, 1, 0)]
    );
    Ok(())
}
