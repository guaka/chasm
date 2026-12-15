use super::*;
use tempfile::tempdir;

fn fixture(dir: &Path) -> Result<Item> {
    let file = dir.join("hit.wav");
    let mut wav = hound::WavWriter::create(
        &file,
        hound::WavSpec {
            channels: 2,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for _ in 0..1024 {
        wav.write_sample(16384_i16)?;
        wav.write_sample(0_i16)?;
    }
    wav.finalize()?;
    Ok(Item::local(&file))
}

#[test]
fn decode_and_cache_offline() -> Result<()> {
    let tmp = tempdir()?;
    let item = fixture(tmp.path())?;
    let a = fetch_in(tmp.path(), &item)?;
    assert_eq!(a.rate, 48000);
    assert_eq!(a.pcm.len(), 1024);
    assert_eq!(a.pcm[0], 0.25);
    let path = tmp.path().join("moved.wav");
    fs::rename(item.local_path.as_ref().unwrap(), &path)?;
    assert_eq!(fetch_in(tmp.path(), &item)?.pcm, a.pcm);
    assert_eq!(fetch_in(tmp.path(), &Item::local(&path))?.path, a.path);
    fs::write(&path, "broken")?;
    assert!(fetch_in(tmp.path(), &Item::local(&path)).is_err());
    Ok(())
}

#[test]
fn portable_samples_preserve_origins_and_reject_missing_assets() -> Result<()> {
    let tmp = tempdir()?;
    let path = tmp.path().join("demo/song.json");
    {
        let cache = tempdir()?;
        let mut item = fixture(cache.path())?;
        item.creator = "Musician".into();
        item.license = "CC0".into();
        item.page_url = "https://example.org/audio".into();
        let sample = fetch_in(cache.path(), &item)?;
        let mut song = Song::default();
        song.instruments[6].sample = Some(sample.clone());
        song.instruments[7].sample = Some(sample);
        save(&path, &song)?;
    }
    assert_eq!(fs::read_dir(tmp.path().join("demo/samples"))?.count(), 1);
    fs::rename(tmp.path().join("demo"), tmp.path().join("moved"))?;
    let new_path = tmp.path().join("moved/song.json");
    let loaded = load(&new_path)?;
    let sample = loaded.instruments[6].sample.as_ref().unwrap();
    assert_eq!(sample.creator, "Musician");
    assert_eq!(sample.url, "https://example.org/audio");
    assert_eq!(sample.license, "CC0");
    assert_eq!(sample.pcm[0], 0.25);
    assert!(Arc::ptr_eq(
        &sample.pcm,
        &loaded.instruments[7].sample.as_ref().unwrap().pcm
    ));
    fs::remove_file(&sample.path)?;
    assert!(
        load(&new_path)
            .unwrap_err()
            .to_string()
            .contains("Missing sample")
    );
    Ok(())
}

#[test]
#[ignore = "uses the public Openverse API and one CC0 audio preview"]
fn openverse_live() -> Result<()> {
    let tmp = tempdir()?;
    let results = search("kick", 1, 5)?;
    let item = results.first().context("No sounds")?;
    let audio = fetch_in(tmp.path(), item)?;
    println!(
        "{} by {}, {} Hz and {} frames",
        audio.title,
        audio.creator,
        audio.rate,
        audio.pcm.len()
    );
    assert!(audio.pcm.iter().any(|v| v.abs() > 0.01));
    assert_eq!(fetch_in(tmp.path(), item)?.pcm, audio.pcm);
    Ok(())
}

#[test]
fn history_is_persistent_and_unique() -> Result<()> {
    let dir = tempdir()?;
    let item = fixture(dir.path())?;
    let mut history = History::default();
    history.toggle(&item);
    history.touch(&item);
    history.touch(&item);
    let mut restored: History = serde_json::from_slice(&serde_json::to_vec(&history)?)?;
    assert_eq!(restored.recent, std::slice::from_ref(&item));
    assert_eq!(restored.favorites, std::slice::from_ref(&item));
    restored.toggle(&item);
    assert!(restored.favorites.is_empty());
    Ok(())
}

#[test]
fn reject_paths_outside_project() -> Result<()> {
    let tmp = tempdir()?;
    let path = tmp.path().join("song.json");
    let mut song = Song::default();
    song.instruments[6].sample = Some(Sample {
        path: "samples/../track.wav".into(),
        ..Default::default()
    });
    fs::write(&path, serde_json::to_vec(&song)?)?;
    assert!(
        load(&path)
            .unwrap_err()
            .to_string()
            .contains("Invalid project sample path")
    );
    Ok(())
}

#[test]
#[ignore = "requires ffmpeg with FLAC, vorbis and libmp3lame encoders"]
fn compressed_formats() -> Result<()> {
    let tmp = tempdir()?;
    for (ext, codec) in [("flac", "flac"), ("ogg", "vorbis"), ("mp3", "libmp3lame")] {
        let path = tmp.path().join(format!("sine.{ext}"));
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1:sample_rate=48000",
                "-ac",
                "2",
                "-c:a",
                codec,
                "-strict",
                "experimental",
            ])
            .arg(&path)
            .status()?;
        ensure!(status.success(), "Cannot generate {ext}");
        let sample = fetch_in(tmp.path(), &Item::local(&path))?;
        assert_eq!(sample.rate, 48000);
        assert!(sample.pcm.len().abs_diff(48000) < 2048);
        assert!(sample.pcm.iter().any(|v| v.abs() > 0.05));
    }
    Ok(())
}

#[test]
fn session_owns_sample_audio_and_preserves_last_good_snapshot() -> Result<()> {
    let tmp = tempdir()?;
    let path = tmp.path().join("session/last.json");
    let state = EditorState {
        pattern: 1,
        track: 6,
        instrument: 6,
        row: 12,
        field: 0,
        octave: 3,
        step: 4,
        follow: false,
        song_mode: true,
        project: None,
        dirty: true,
    };
    assert!(load_session(&path)?.is_none());
    let mut song = Song::default();
    {
        let cache = tempdir()?;
        song.instruments[6].sample = Some(fetch_in(cache.path(), &fixture(cache.path())?)?);
        save_session(&path, &song, state.clone())?;
    }
    song.bpm = 180.;
    assert!(save_session(&path, &song, state.clone()).is_err());
    let (restored, editor) = load_session(&path)?.unwrap();
    assert_eq!(restored.bpm, 125.);
    assert_eq!(editor, state);
    assert_eq!(
        restored.instruments[6].sample.as_ref().unwrap().pcm[1],
        0.25
    );
    Ok(())
}

#[test]
fn two_videos_keep_their_own_soundtracks_offline() -> Result<()> {
    let dir = tempdir()?;
    let project = dir.path().join("song/song.json");
    {
        let inputs = tempdir()?;
        let mut song = Song::blank();
        for ch in [6, 15] {
            let path = inputs.path().join(format!("{ch}.wav"));
            let mut wav = hound::WavWriter::create(
                &path,
                hound::WavSpec {
                    channels: 1,
                    sample_rate: 48000,
                    bits_per_sample: 16,
                    sample_format: hound::SampleFormat::Int,
                },
            )?;
            for _ in 0..2400 {
                wav.write_sample(ch as i16 * 1024)?;
            }
            wav.finalize()?;
            let i = &mut song.instruments[ch];
            i.kind = engine::Kind::Video;
            i.sample = Some(fetch_in(inputs.path(), &Item::local(&path))?);
            i.video = Some(engine::Video {
                pixels: vec![ch as u8; video::FRAME].into(),
                ..Default::default()
            });
            i.video_end = 1;
            i.video_loop = ch == 6;
            song.add_video_layer(ch);
        }
        save(&project, &song)?;
    }
    let restored = load(&project)?;
    assert_eq!(restored.video_layers.len(), 2);
    for ch in [6, 15] {
        let i = &restored.instruments[ch];
        assert_eq!(i.video.as_ref().unwrap().pixels[0], ch as u8);
        assert_eq!(i.sample.as_ref().unwrap().pcm[0], ch as f32 / 32.);
        assert_eq!(i.video_loop, ch == 6);
    }
    Ok(())
}
