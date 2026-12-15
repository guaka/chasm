//! IT sample blocks. See Schism Tracker fmt/compression.c and fmt/its.c.
use super::*;
use std::io::Cursor;

struct Bits<'a> {
    data: &'a [u8],
    bit: usize,
}

impl Bits<'_> {
    fn get(&mut self, width: u32) -> Result<u32> {
        ensure!(
            self.bit + width as usize <= self.data.len() * 8,
            "Short compressed sample block"
        );
        let p = self.bit / 8;
        let mut word = u32::from(self.data[p]);
        for n in 1..=2 {
            word |= u32::from(self.data.get(p + n).copied().unwrap_or(0)) << (8 * n);
        }
        let value = (word >> (self.bit % 8)) & ((1 << width) - 1);
        self.bit += width as usize;
        Ok(value)
    }
}

fn unpack(data: &mut &[u8], out: &mut [i32], bits: u32, double: bool) -> Result<()> {
    for chunk in out.chunks_mut(0x8000 / (bits as usize / 8)) {
        let size = word(data, 0)? as usize;
        let mut stream = Bits {
            data: part(data, 2, size)?,
            bit: 0,
        };
        *data = &data[2 + size..];
        let mut width = bits + 1;
        let (mut d1, mut d2) = (0i32, 0i32);
        for dst in chunk {
            loop {
                ensure!(
                    (1..=bits + 1).contains(&width),
                    "Invalid IT compression width {width}"
                );
                let val = stream.get(width)?;
                if width == bits + 1 && val & (1 << bits) != 0 {
                    width = (val + 1) & 255;
                    continue;
                }
                let change = if width < 7 {
                    if val == 1 << (width - 1) {
                        Some(stream.get(bits.ilog2())? + 1)
                    } else {
                        None
                    }
                } else if width <= bits {
                    let border = (((1u32 << bits) - 1) >> (bits + 1 - width)) - bits / 2;
                    (val > border && val <= border + bits).then(|| val - border)
                } else {
                    None
                };
                if let Some(new) = change {
                    width = new + u32::from(new >= width);
                    continue;
                }
                let shift = 32 - width.min(bits);
                let delta = ((val << shift) as i32) >> shift;
                d1 = d1.wrapping_add(delta);
                d2 = d2.wrapping_add(d1);
                let v = if double { d2 } else { d1 };
                *dst = if bits == 8 {
                    i32::from(v as i8) * 256
                } else {
                    i32::from(v as i16)
                };
                break;
            }
        }
    }
    Ok(())
}

fn channel(data: &mut &[u8], out: &mut [i32], flags: u8, cvt: u8) -> Result<()> {
    let wide = flags & 2 != 0;
    if flags & 8 != 0 {
        return unpack(data, out, if wide { 16 } else { 8 }, cvt & 4 != 0);
    }
    let step = if wide { 2 } else { 1 };
    let size = out.len() * step;
    let bytes = part(data, 0, size)?;
    *data = &data[size..];
    let mut prev = 0u16;
    for (dst, b) in out.iter_mut().zip(bytes.chunks_exact(step)) {
        let v = if !wide {
            u16::from(b[0]) << 8
        } else if cvt & 2 != 0 {
            u16::from_be_bytes([b[0], b[1]])
        } else {
            u16::from_le_bytes([b[0], b[1]])
        };
        prev = if cvt & 4 != 0 {
            prev.wrapping_add(v)
        } else if cvt & 1 != 0 {
            v
        } else {
            v ^ 0x8000
        };
        *dst = i32::from(prev as i16);
    }
    Ok(())
}

pub(super) fn read(
    file: &[u8],
    ptr: usize,
    cache: &Path,
    budget: &mut usize,
) -> Result<(Instrument, u8)> {
    let mut inst = Instrument::preset(Kind::Sampler);
    if ptr == 0 {
        return Ok((inst, 64));
    }
    let h = part(file, ptr, 80)?;
    ensure!(&h[..4] == b"IMPS", "Missing IMPS header");
    inst.it = Some(engine::it::ItSample {
        sample_gain: h[17].min(64),
        instrument_gain: 128,
        pan: (h[47] & 128 != 0).then_some((h[47] & 127).min(64)),
        modulation: Default::default(),
        flags: file[44],
    });
    inst.name = text(&h[20..46]);
    let flags = h[18];
    let len = dword(h, 48)?;
    let vol = h[19].min(64);
    if flags & 1 == 0 || len == 0 {
        return Ok((inst, vol));
    }
    ensure!(
        h[46] != 0xff && h[46] != 64,
        "Unsupported ADPCM or OPL sample"
    );
    ensure!(
        len <= 16 * 1024 * 1024 && len <= *budget,
        "IT sample exceeds decode budget"
    );
    *budget -= len;
    let mut data = file
        .get(dword(h, 72)?..)
        .context("Invalid sample data pointer")?;
    let mut pcm = vec![0; len];
    // A corrupt late block must not discard the entire module. Keep only
    // complete blocks, with a silent tail. Stereo needs a reliable second pointer.
    if flags & 12 == 8 {
        let block = if flags & 2 != 0 { 0x4000 } else { 0x8000 };
        for (j, chunk) in pcm.chunks_mut(block).enumerate() {
            if channel(&mut data, chunk, flags, h[46]).is_err() {
                if j == 0 {
                    inst.name = format!("[partial] {}", inst.name);
                    return Ok((inst, vol));
                }
                chunk.fill(0);
                inst.name = format!("[partial] {}", inst.name);
                break;
            }
        }
    } else {
        channel(&mut data, &mut pcm, flags, h[46])?;
    }
    if flags & 4 != 0 {
        let mut right = vec![0; len];
        channel(&mut data, &mut right, flags, h[46])?;
        for (x, y) in pcm.iter_mut().zip(right) {
            *x = (*x + y) / 2;
        }
    }
    // Keep the entire PCM. A sustain loop can extend beyond the normal
    // loop, or release into a tail that is never heard while held.
    let region = |offset, enable, direction| -> Result<Option<engine::SampleLoop>> {
        let start = dword(h, offset)?;
        let end = dword(h, offset + 4)?.min(len);
        Ok(
            (flags & enable != 0 && start < end).then_some(engine::SampleLoop {
                start,
                end,
                ping_pong: flags & direction != 0,
            }),
        )
    };
    if let Some(region) = region(52, 16, 64)? {
        inst.looping = true;
        inst.loop_from = region.start;
        inst.loop_end = Some(region.end);
        inst.ping_pong = region.ping_pong;
    }
    inst.sustain_loop = region(64, 32, 128)?;
    let rate = match dword(h, 60)? {
        0 => 8363,
        n => n.clamp(1, 768000) as u32,
    };
    // IT's reference key is C-5. The native sampler's is C-4.
    inst.pitch = -12.;
    inst.release = 0.01;
    let mut wav = Cursor::new(Vec::new());
    {
        let mut writer = hound::WavWriter::new(
            &mut wav,
            hound::WavSpec {
                channels: 1,
                sample_rate: rate,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        for &x in &pcm {
            writer.write_sample(x as i16)?;
        }
        writer.finalize()?;
    }
    let bytes = wav.into_inner();
    let name = crate::asset_name(&bytes);
    let path = crate::put_asset(cache, &name, &bytes)?;
    inst.sample = Some(engine::Sample {
        path: path.to_str().context("Non-UTF8 cache path")?.to_owned(),
        title: inst.name.clone(),
        rate,
        pcm: pcm.into_iter().map(|v| v as f32 / 32768.).collect(),
        format: "WAV".into(),
        source: "Impulse Tracker".into(),
        ..Default::default()
    });
    Ok((inst, vol))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn block(values: &[(u32, u32)]) -> Vec<u8> {
        let mut data = vec![0u8; 2];
        let mut n = 0;
        for &(value, width) in values {
            for j in 0..width {
                if n % 8 == 0 {
                    data.push(0);
                }
                data[2 + n / 8] |= (((value >> j) & 1) as u8) << (n % 8);
                n += 1;
            }
        }
        let length = (data.len() - 2) as u16;
        data[..2].copy_from_slice(&length.to_le_bytes());
        data
    }

    #[test]
    fn both_precisions_width_transitions_and_integrators() -> Result<()> {
        for bits in [8u32, 16] {
            let gain = if bits == 8 { 256 } else { 1 };
            let border = (((1 << bits) - 1) >> 1) - bits / 2;
            let bytes = block(&[
                ((1 << bits) + bits - 1, bits + 1), // full width to 8 or 16
                (border + 4, bits),                 // method 2 to four bits
                (15, 4),                            // -1
                (8, 4),
                (bits - 1, bits.ilog2()), // expand back to 9 or 17
                (2, bits + 1),
                (0, bits + 1),
            ]);
            for (double, expected) in [(false, [-gain, gain, gain]), (true, [-gain, 0, gain])] {
                let mut out = [0; 3];
                unpack(&mut &bytes[..], &mut out, bits, double)?;
                assert_eq!(out, expected);
            }
            assert!(unpack(&mut &bytes[..bytes.len() - 1], &mut [0; 3], bits, false).is_err());
        }
        Ok(())
    }
}
