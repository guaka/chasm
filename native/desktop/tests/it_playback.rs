#[test]
#[ignore = "Renders excerpts from the local IT collection"]
fn render_modules() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    for name in [
        "1-2sleepy.it",
        "3MetroM.it",
        "4digginup.it",
        "7LeftAln.it",
        "8DyEver.it",
    ] {
        let path = std::path::Path::new("../../itfiles").join(name);
        let mut song = library::load(&path)?;
        if name == "8DyEver.it" {
            let sample = &song.instruments[12];
            assert!(sample.ping_pong && sample.sustain_loop.is_some_and(|r| r.ping_pong));
        }
        song.order.truncate(1);
        let first = song.order[0];
        song.patterns[first].rows.truncate(32);
        let wav = dir.path().join("excerpt.wav");
        audio::export(&song, &wav)?;
        let bytes = std::fs::read(wav)?;
        let pcm = bytes[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| i16::from_le_bytes([p[0], p[1]]) as f64 / 32768.);
        let rms = (pcm.clone().map(|x| x * x).sum::<f64>() / pcm.len() as f64).sqrt();
        println!("{name}: {} frames, RMS {rms:.4}", pcm.len() / 2);
        assert!(rms > 0.0001, "silent excerpt from {name}");
    }
    Ok(())
}
