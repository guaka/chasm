use super::*;
use crate::openverse::prefix;

// Limit background traffic to 2 MiB of media per result. A file with its index
// at the end may be unverifiable until it has been imported and cached.
const PROBE_BYTES: usize = 2 * 1024 * 1024;

pub fn has_sound(clip: &Clip) -> Result<bool> {
    let dir = cache_dir()?;
    let index = dir.join("index").join(digest(clip.url.as_bytes()));
    if let Some((_, audio, silent)) = read(&index)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<(String, String, bool)>(&bytes).ok())
        && crate::is_asset(&audio)
        && audio.ends_with(".wav")
        && let Ok(wav) = read(&dir.join(&audio))
        && crate::asset_name(&wav) == audio
    {
        if silent {
            return Ok(false);
        }
        let (_, pcm) = crate::decode::audio(wav.into())?;
        return Ok(audible(pcm.iter().copied()));
    }
    let mut file = tempfile::NamedTempFile::new()?;
    file.write_all(&prefix(&media_url(clip)?, PROBE_BYTES)?)?;
    probe(file.path())
}

// Require at least 48 samples above roughly -60 dBFS, not just an audio
// stream in the container or an isolated nonzero sample.
fn audible(samples: impl Iterator<Item = f32>) -> bool {
    samples.filter(|x| x.abs() > 0.001).take(48).count() == 48
}

pub(super) fn probe(path: &Path) -> Result<bool> {
    let out = input(path)
        .args([
            "-map", "0:a:0", "-vn", "-sn", "-dn", "-t", "6", "-ac", "1", "-ar", "48000", "-f",
            "s16le", "pipe:1",
        ])
        .output()
        .context("Install FFmpeg to check clip audio")?;
    let signal = audible(
        out.stdout
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.),
    );
    if signal {
        return Ok(true);
    }
    if String::from_utf8_lossy(&out.stderr).contains("matches no streams") {
        return Ok(false);
    }
    ensure!(out.status.success(), "Could not verify clip audio");
    Ok(false)
}

#[test]
fn silent_tracks_and_single_clicks_do_not_match() {
    assert!(!audible(std::iter::repeat_n(0., 48000)));
    assert!(!audible(
        std::iter::once(1.).chain(std::iter::repeat_n(0.00001, 48000))
    ));
    assert!(audible(
        std::iter::repeat_n(0., 1000).chain(std::iter::repeat_n(-0.02, 200))
    ));
}

#[test]
#[ignore = "Uses Internet Archive and FFmpeg"]
fn live_audio_check() -> Result<()> {
    let (_, clips, _) = Source::Archive.search("waves", 0)?;
    for clip in clips.iter().take(4) {
        let result = has_sound(clip);
        println!("{} {result:?}", clip.title);
        if matches!(result, Ok(true)) {
            let decoded = remote(clip)?;
            let (_, pcm) = crate::decode::audio(decoded.wav.into())?;
            assert!(audible(pcm.iter().copied()));
            return Ok(());
        }
    }
    anyhow::bail!("No confirmed soundtrack in the first four clips")
}
