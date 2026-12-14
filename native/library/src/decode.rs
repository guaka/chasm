use anyhow::{Context, Result, ensure};
use std::io::{Cursor, ErrorKind};
use std::sync::Arc;
use symphonia::core::{
    audio::SampleBuffer, errors::Error, formats::FormatOptions, io::MediaSourceStream, probe::Hint,
};

/// Downmix once at import. Playback uses the source rate for interpolation.
pub fn audio(data: Arc<[u8]>) -> Result<(u32, Arc<[f32]>)> {
    let stream = MediaSourceStream::new(Box::new(Cursor::new(data)), Default::default());
    let options = FormatOptions {
        enable_gapless: true,
        ..Default::default()
    };
    let mut format = symphonia::default::get_probe()
        .format(&Hint::new(), stream, &options, &Default::default())?
        .format;
    let track = format.default_track().context("No audio track")?;
    let id = track.id;
    let mut decoder =
        symphonia::default::get_codecs().make(&track.codec_params, &Default::default())?;
    let mut mono = Vec::new();
    let mut rate = 0;
    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(Error::IoError(err)) if err.kind() == ErrorKind::UnexpectedEof => break,
            Err(err) => return Err(err.into()),
        };
        if packet.track_id() != id {
            continue;
        }
        let audio = decoder.decode(&packet)?;
        // Vorbis priming packets can contain no usable frames.
        if audio.frames() == 0 {
            continue;
        }
        let spec = *audio.spec();
        let channels = spec.channels.count();
        ensure!(channels > 0 && spec.rate > 0, "Invalid sample format");
        ensure!(
            rate == 0 || rate == spec.rate,
            "Rate changes are unsupported"
        );
        rate = spec.rate;
        ensure!(
            mono.len() + audio.frames() <= 16 * 1024 * 1024,
            "Sample exceeds 16M frames"
        );
        let mut buf = SampleBuffer::<f32>::new(audio.frames() as u64, spec);
        buf.copy_interleaved_ref(audio);
        for frame in buf.samples().chunks_exact(channels) {
            let value = frame.iter().sum::<f32>() / channels as f32;
            ensure!(value.is_finite(), "Nonfinite sample");
            mono.push(value.clamp(-1., 1.));
        }
    }
    ensure!(!mono.is_empty(), "Empty sample");
    Ok((rate, mono.into()))
}
