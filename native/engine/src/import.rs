use super::*;
use anyhow::{Context, bail};
use serde_json::Value;

impl Song {
    pub fn from_json(text: &str) -> Result<Self> {
        let json: Value = serde_json::from_str(text)?;
        let song = if json.get("version").is_some() {
            serde_json::from_value(json)?
        } else {
            legacy(&json)?
        };
        song.validate()?;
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
        let mut pat = Pattern::new(len, MAX_TRACKS);
        let channels = p["channels"].as_array().context("Missing channels")?;
        ensure!(channels.len() <= MAX_TRACKS, "More than 16 channels");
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
