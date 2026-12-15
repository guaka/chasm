//! Editable Impulse Tracker import. Layout and bit masks follow Schism Tracker
//! fmt/it.c, fmt/iti.c and fmt/its.c. No external files or MIDI macros are run.
use anyhow::{Context, Result, ensure};
use engine::{Instrument, Kind, MAX_TRACKS, OFF, Pattern, Song, Track};
use std::path::Path;
mod sample;

fn part(data: &[u8], start: usize, len: usize) -> Result<&[u8]> {
    data.get(start..start.checked_add(len).context("IT offset overflow")?)
        .context("Truncated IT data")
}
fn word(data: &[u8], start: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(part(data, start, 2)?.try_into()?))
}
fn dword(data: &[u8], start: usize) -> Result<usize> {
    Ok(u32::from_le_bytes(part(data, start, 4)?.try_into()?) as usize)
}
fn text(data: &[u8]) -> String {
    String::from_utf8_lossy(data.split(|&v| v == 0).next().unwrap_or_default())
        .trim()
        .to_owned()
}

#[derive(Default, Clone, Copy)]
struct Event {
    note: Option<u8>,
    instrument: u8,
    volume: Option<u8>,
    effect: (u8, u8),
}
struct Packed {
    rows: usize,
    events: Vec<(usize, usize, Event)>,
}
fn unpack(file: &[u8], ptr: usize, channels: &mut usize) -> Result<Packed> {
    if ptr == 0 {
        return Ok(Packed {
            rows: 64,
            events: vec![],
        });
    }
    let h = part(file, ptr, 8)?;
    let rows = usize::from(word(h, 2)?);
    ensure!(
        (1..=256).contains(&rows),
        "Unsupported IT pattern length {rows}"
    );
    let mut next = part(file, ptr + 8, usize::from(word(h, 0)?))?
        .iter()
        .copied();
    let mut get = || next.next().context("Truncated IT pattern");
    let mut events = vec![];
    let mut masks = [0; 64];
    let mut last = [Event::default(); 64];
    for row in 0..rows {
        loop {
            let code = get()?;
            if code == 0 {
                break;
            }
            let ch = usize::from((code - 1) & 63);
            *channels = (*channels).max(ch + 1);
            if code & 128 != 0 {
                masks[ch] = get()?;
            }
            let m = masks[ch];
            let prev = &mut last[ch];
            if m & 1 != 0 {
                prev.note = Some(get()?);
            }
            if m & 2 != 0 {
                prev.instrument = get()?;
            }
            if m & 4 != 0 {
                prev.volume = Some(get()?);
            }
            if m & 8 != 0 {
                prev.effect = (get()?, get()?);
            }
            let mut ev = Event::default();
            if m & 0x11 != 0 {
                ev.note = prev.note;
            }
            if m & 0x22 != 0 {
                ev.instrument = prev.instrument;
            }
            if m & 0x44 != 0 {
                ev.volume = prev.volume;
            }
            if m & 0x88 != 0 {
                ev.effect = prev.effect;
            }
            events.push((row, ch, ev));
        }
    }
    Ok(Packed { events, rows })
}

fn convert(
    p: &Packed,
    channels: usize,
    maps: &[&[u8]],
    volumes: &[u8],
    held: &mut [u8; 64],
) -> Pattern {
    let mut result = Pattern::new(p.rows, channels);
    for &(r, ch, ev) in &p.events {
        let c = &mut result.rows[r][ch];
        if ev.instrument != 0 {
            held[ch] = ev.instrument;
        }
        let key = ev.note.filter(|&n| n < 120).unwrap_or(60);
        let id = held[ch];
        let (pitch, sample) = if maps.is_empty() || id == 0 {
            (key, id)
        } else if let Some(map) = maps.get(usize::from(id - 1)).filter(|map| !map.is_empty()) {
            let pos = usize::from(key) * 2;
            let pitch = map[pos];
            (if pitch < 120 { pitch } else { key }, map[pos + 1])
        } else {
            (key, 0)
        };
        // Bank zero is a silent placeholder for an unmapped key.
        let instrument = usize::from(sample);
        let valid = instrument != 0 && instrument < volumes.len();
        if ev.note.is_some() || ev.instrument != 0 {
            c.instrument = if valid { instrument } else { 0 };
        }
        if let Some(n) = ev.note {
            c.note = Some(if n >= 120 || !valid {
                OFF
            } else {
                (pitch + 12).min(127)
            });
        }
        let vol = ev
            .volume
            .filter(|&v| v <= 64)
            .unwrap_or_else(|| volumes.get(instrument).copied().unwrap_or(64));
        c.volume = ((u16::from(vol) * 127 + 32) / 64) as u8;
        let (cmd, value) = ev.effect;
        if (1..=26).contains(&cmd) {
            // Reserve uppercase L for Chasm's local loop. IT L is porta + volume slide.
            c.fx = if cmd == 12 { b'l' } else { b'A' + cmd - 1 };
            c.value = value;
        }
    }
    result
}

pub(super) fn import(data: &[u8], cache: &Path) -> Result<Song> {
    let h = part(data, 0, 192)?;
    ensure!(&h[..4] == b"IMPM", "Not an Impulse Tracker module");
    let orders = usize::from(word(h, 32)?);
    let instruments = usize::from(word(h, 34)?);
    let samples = usize::from(word(h, 36)?);
    let patterns = usize::from(word(h, 38)?);
    ensure!(
        (1..=4096).contains(&orders) && instruments <= 255 && samples <= 255 && patterns <= 256,
        "Invalid IT counts"
    );
    let mut song = Song::blank();
    song.bpm = f64::from(h[51].max(32));
    song.ticks = if h[50] == 0 { 6 } else { h[50].min(24) };
    song.master = f32::from(h[48].min(128)) / 128.;
    song.order = part(data, 192, orders)?
        .iter()
        .copied()
        .take_while(|&n| n != 255)
        .filter(|&n| n != 254)
        .map(usize::from)
        .collect();
    if song.order.is_empty() {
        ensure!(patterns > 0, "No patterns or playable IT orders");
        song.order = (0..patterns).collect();
    }
    let ptr = |i: usize| dword(data, 192 + orders + 4 * i);
    let mut maps = Vec::new();
    if h[44] & 4 != 0 {
        for j in 0..instruments {
            let offset = ptr(j)?;
            if offset == 0 {
                maps.push(&data[..0]);
                continue;
            }
            let ins = part(data, offset, 304)?;
            ensure!(&ins[..4] == b"IMPI", "Invalid IT instrument {}", j + 1);
            maps.push(&ins[64..304]);
        }
    }
    let count = patterns.max(1 + song.order.iter().max().unwrap());
    let mut channels = 1;
    let mut packed = Vec::with_capacity(count);
    let mut rows = 0;
    for j in 0..count {
        let offset = if j < patterns {
            ptr(instruments + samples + j)?
        } else {
            0
        };
        let p = unpack(data, offset, &mut channels).with_context(|| format!("IT pattern {j}"))?;
        rows += p.rows;
        packed.push(p);
    }
    ensure!(
        channels <= MAX_TRACKS && rows * channels <= 1_000_000,
        "IT song too large"
    );
    song.tracks.resize_with(channels, Track::default);
    for (ch, track) in song.tracks.iter_mut().enumerate() {
        track.name = format!("IT {:02}", ch + 1);
        let pan = h[64 + ch];
        track.mute = pan & 128 != 0;
        track.pan = if h[44] & 1 != 0 && pan & 127 <= 64 {
            f32::from(pan & 127) / 32. - 1.
        } else {
            0.
        };
        track.volume = f32::from(h[128 + ch].min(64)) / 64.;
        track.sends = [0.; 2];
    }
    let mut budget = crate::MAX_PROJECT_FRAMES;
    song.instruments = vec![Instrument::preset(Kind::Sampler)];
    let mut volumes = vec![0];
    for j in 0..samples {
        let (mut i, vol) = sample::read(data, ptr(instruments + j)?, cache, &mut budget)
            .with_context(|| format!("IT sample {}", j + 1))?;
        if i.name.is_empty() {
            i.name = format!("Sample {:02X}", j + 1);
        }
        song.instruments.push(i);
        volumes.push(vol);
    }
    song.instruments.resize_with(channels.max(samples + 1), || {
        Instrument::preset(Kind::Sampler)
    });
    // Resolve instrument memory in first-play order. Preserve pattern numbers and repeats.
    let mut converted = vec![None; count];
    let mut held = [0; 64];
    for &idx in &song.order {
        if converted[idx].is_none() {
            converted[idx] = Some(convert(&packed[idx], channels, &maps, &volumes, &mut held));
        } else {
            for &(_, ch, ev) in &packed[idx].events {
                if ev.instrument != 0 {
                    held[ch] = ev.instrument;
                }
            }
        }
    }
    song.patterns = converted
        .into_iter()
        .enumerate()
        .map(|(idx, p)| {
            p.unwrap_or_else(|| convert(&packed[idx], channels, &maps, &volumes, &mut [0; 64]))
        })
        .collect();
    song.validate()?;
    Ok(song)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Imports the local IT collection"]
    fn collection() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut count = 0;
        let mut errors = vec![];
        for entry in std::fs::read_dir("../../itfiles")? {
            let path = entry?.path();
            if !crate::is_it(&path) {
                continue;
            }
            let data = crate::read(&path)?;
            match import(&data, dir.path()) {
                Ok(song) => {
                    song.validate()?;
                    for i in &song.instruments {
                        if i.name.starts_with("[partial]") {
                            println!("{} {}", path.display(), i.name);
                        }
                    }
                    if !song
                        .patterns
                        .iter()
                        .flat_map(|p| p.rows.iter().flatten())
                        .any(|c| {
                            c.note.is_some_and(|n| n < OFF)
                                && song.instruments[c.instrument].sample.is_some()
                        })
                    {
                        errors.push(format!("{} no mapped notes", path.display()));
                    }
                    count += 1;
                }
                Err(e) => errors.push(format!("{} {e:#}", path.display())),
            }
        }
        println!("Imported {count} modules");
        assert!(errors.is_empty(), "{errors:#?}");
        assert!(count > 0);
        Ok(())
    }
}

#[test]
fn packed_masks_maps_and_sixty_four_channels() -> Result<()> {
    // IT keyboard map sends C-5 to sample 1 transposed up a fifth.
    let mut file = vec![0u8; 780];
    file[..4].copy_from_slice(b"IMPM");
    file[32] = 4;
    file[34] = 1;
    file[36] = 1;
    file[38] = 1;
    file[44] = 5;
    file[48] = 128;
    file[50] = 3;
    file[51] = 140;
    file[64..128].fill(32);
    file[128..192].fill(64);
    file[192..196].copy_from_slice(&[0, 254, 0, 255]);
    for (n, ptr) in [220u32, 550, 700].into_iter().enumerate() {
        file[196 + 4 * n..200 + 4 * n].copy_from_slice(&ptr.to_le_bytes());
    }
    file[220..224].copy_from_slice(b"IMPI");
    file[404..406].copy_from_slice(&[67, 1]);
    let h = &mut file[550..630];
    h[..4].copy_from_slice(b"IMPS");
    h[17] = 64;
    h[18] = 17;
    h[19] = 64;
    h[46] = 1;
    h[48] = 4;
    h[52] = 1;
    h[56] = 4;
    h[60..64].copy_from_slice(&8363u32.to_le_bytes());
    h[72..76].copy_from_slice(&650u32.to_le_bytes());
    file[650..654].copy_from_slice(&[0, 64, 128, 255]);
    let events = [192, 15, 60, 1, 32, 17, 0x93, 0, 192, 240, 0, 192, 1, 255, 0];
    file[700] = events.len() as u8;
    file[702] = 3;
    file[708..708 + events.len()].copy_from_slice(&events);
    let dir = tempfile::tempdir()?;
    let song = import(&file, dir.path())?;
    assert_eq!(song.order, [0, 0]);
    assert_eq!(song.tracks.len(), 64);
    let rows = &song.patterns[0].rows;
    assert_eq!(rows[0][63], rows[1][63]);
    let c = rows[0][63];
    assert_eq!(
        (c.note, c.instrument, c.volume, c.fx, c.value),
        (Some(79), 1, 64, b'Q', 0x93)
    );
    assert_eq!(rows[2][63].note, Some(OFF));
    assert_eq!(song.instruments[1].loop_from, 1);
    let project = dir.path().join("project/song.json");
    crate::save(&project, &song)?;
    let loaded = crate::load(&project)?;
    let sample = loaded.instruments[1].sample.as_ref().unwrap();
    assert_eq!(sample.rate, 8363);
    assert_eq!(&*sample.pcm, &[0., 0.5, -1., -1. / 128.]);
    for cut in [0, 190, 218, 509, 699, 711] {
        assert!(import(&file[..cut], dir.path()).is_err());
    }
    Ok(())
}
