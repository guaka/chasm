//! Exercise Chasm's complete MIDI sink via a temporary virtual destination.
//! Measures packet timestamps and callback arrivals separately, not hardware latency.
#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    use anyhow::{anyhow, ensure};
    use chasm_midi::Sink;
    use coremidi::{Client, PacketList};
    use engine::{Kind, Song, Transport};
    use mach2::mach_time::{mach_timebase_info, mach_timebase_info_data_t};
    use std::{
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };

    let client = Client::new("Chasm test").map_err(|status| anyhow!("CoreMIDI: {status}"))?;
    let (tx, rx) = mpsc::channel();
    let name = format!("Chasm Loopback {}", std::process::id());
    let endpoint = client
        .virtual_destination(&name, move |list: &PacketList| {
            let arrival = Instant::now();
            for packet in list.iter() {
                for &byte in packet.data() {
                    let _ = tx.send((byte, packet.timestamp(), arrival));
                }
            }
        })
        .map_err(|status| anyhow!("Virtual MIDI destination failed: {status}"))?;
    let device = endpoint
        .display_name()
        .ok_or_else(|| anyhow!("Destination has no name"))?;
    ensure!(
        chasm_midi::devices().contains(&device),
        "Virtual destination unavailable"
    );
    let mut song = Song::blank();
    song.bpm = 120.;
    let i = &mut song.instruments[0];
    i.kind = Kind::Midi;
    i.device = device;
    let mut transport = Transport::new(None);
    let mut sink = Sink::new();
    sink.update(&song);
    thread::sleep(Duration::from_millis(100));
    const RATE: u32 = 48_000;
    const FRAMES: usize = 480;
    let start = Instant::now();
    for block in 0..300 {
        let target = start + Duration::from_millis(10 * block);
        thread::sleep(target.saturating_duration_since(Instant::now()));
        let playback = target + Duration::from_millis(20);
        sink.begin_block(playback.saturating_duration_since(Instant::now()), RATE);
        for frame in 0..FRAMES {
            if let Some(tick) = transport.advance(&song, RATE) {
                sink.tick(frame, &song, tick);
            }
        }
    }
    thread::sleep(Duration::from_millis(60));
    sink.stop();
    thread::sleep(Duration::from_millis(50));
    let bytes: Vec<_> = rx.try_iter().collect();
    ensure!(
        bytes.first().map(|x| x.0) == Some(0xfa) && bytes.last().map(|x| x.0) == Some(0xfc),
        "Missing Start/Stop: {:?}, status {:?}",
        bytes.len(),
        chasm_midi::last_error()
    );
    let clocks: Vec<_> = bytes.iter().filter(|x| x.0 == 0xf8).collect();
    println!("{} clocks at 120 BPM", clocks.len());
    ensure!(clocks.len() == 144, "Dropped clocks");
    let mut info = mach_timebase_info_data_t::default();
    // SAFETY: valid timebase storage.
    ensure!(unsafe { mach_timebase_info(&mut info) } == 0);
    let us_per_tick = info.numer as f64 / info.denom as f64 / 1000.;
    let target_us = 60e6 / 120. / 24.;
    for field in ["packet timestamp", "callback arrival"] {
        let mut errors: Vec<f64> = clocks
            .windows(2)
            .map(|p| {
                let dt = if field == "packet timestamp" {
                    (p[1].1 as f64 - p[0].1 as f64) * us_per_tick
                } else {
                    (p[1].2 - p[0].2).as_secs_f64() * 1e6
                };
                (dt - target_us).abs()
            })
            .collect();
        errors.sort_by(f64::total_cmp);
        println!(
            "{field} absolute interval error in µs: mean {:.2}, p95 {:.2}, max {:.2}",
            errors.iter().sum::<f64>() / errors.len() as f64,
            errors[errors.len() * 95 / 100],
            errors.last().unwrap()
        );
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("This CoreMIDI loopback probe requires macOS");
}
