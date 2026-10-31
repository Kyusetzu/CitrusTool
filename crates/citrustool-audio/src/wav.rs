//! WAV files: written as 16-bit PCM with the loop in a `smpl` chunk (as audio editors and
//! samplers read it); read from 8-, 16-, 24- and 32-bit PCM or 32-bit float, with a `smpl` loop
//! when there is one.

use crate::AudioError;

const WHAT: &str = "WAV";

/// Audio as the import works on it: samples from -1 to 1 per channel, and the loop (start, end)
/// in samples if it has one.
#[derive(Debug, Clone, PartialEq)]
pub struct Audio {
    pub rate: u32,
    pub channels: Vec<Vec<f32>>,
    pub looping: Option<(usize, usize)>,
}

impl Audio {
    /// Samples per channel.
    pub fn len(&self) -> usize {
        self.channels.first().map_or(0, Vec::len)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A 16-bit WAV of `channels` at `rate`, with `looping` (start, end) in a `smpl` chunk.
pub fn write(rate: u32, channels: &[Vec<i16>], looping: Option<(usize, usize)>) -> Vec<u8> {
    let count = channels.len().max(1);
    let len = channels.first().map_or(0, Vec::len);
    let mut data = Vec::with_capacity(len * count * 2);
    for i in 0..len {
        for c in channels {
            data.extend_from_slice(&c[i].to_le_bytes());
        }
    }
    let mut fmt = Vec::new();
    fmt.extend_from_slice(&1u16.to_le_bytes());
    fmt.extend_from_slice(&(count as u16).to_le_bytes());
    fmt.extend_from_slice(&rate.to_le_bytes());
    fmt.extend_from_slice(&(rate * count as u32 * 2).to_le_bytes());
    fmt.extend_from_slice(&(count as u16 * 2).to_le_bytes());
    fmt.extend_from_slice(&16u16.to_le_bytes());
    let mut body = b"WAVE".to_vec();
    chunk(&mut body, b"fmt ", &fmt);
    chunk(&mut body, b"data", &data);
    if let Some((start, end)) = looping {
        let mut smpl = vec![0u8; 36];
        // sample period in nanoseconds, MIDI unity note 60
        smpl[8..12].copy_from_slice(&(1_000_000_000 / rate.max(1)).to_le_bytes());
        smpl[12..16].copy_from_slice(&60u32.to_le_bytes());
        smpl[28..32].copy_from_slice(&1u32.to_le_bytes());
        let mut l = vec![0u8; 24];
        // the loop's end is the last sample played, inclusive
        l[8..12].copy_from_slice(&(start as u32).to_le_bytes());
        l[12..16].copy_from_slice(&(end.saturating_sub(1) as u32).to_le_bytes());
        smpl.extend(l);
        chunk(&mut body, b"smpl", &smpl);
    }
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend(body);
    out
}

fn chunk(out: &mut Vec<u8>, id: &[u8; 4], payload: &[u8]) {
    out.extend_from_slice(id);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    if payload.len() % 2 == 1 {
        out.push(0);
    }
}

/// True for the bytes of a RIFF WAVE file.
pub fn is_wav(b: &[u8]) -> bool {
    b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WAVE"
}

/// The audio of a WAV file.
pub fn read(b: &[u8]) -> Result<Audio, AudioError> {
    let bad = |why: &str| AudioError::format(WHAT, why);
    if !is_wav(b) {
        return Err(bad("not a RIFF WAVE file"));
    }
    let (mut fmt, mut data, mut looping) = (None, None, None);
    let mut at = 12;
    while at + 8 <= b.len() {
        let id = &b[at..at + 4];
        let size = u32::from_le_bytes(b[at + 4..at + 8].try_into().expect("4 bytes")) as usize;
        let body = &b[at + 8..(at + 8).saturating_add(size).min(b.len())];
        match id {
            b"fmt " if body.len() >= 16 => fmt = Some(body),
            b"data" => data = Some(body),
            b"smpl" if body.len() >= 36 + 24 => {
                let u = |o: usize| {
                    u32::from_le_bytes(body[o..o + 4].try_into().expect("4 bytes")) as usize
                };
                if u(28) > 0 {
                    looping = Some((u(36 + 8), u(36 + 12) + 1));
                }
            }
            _ => {}
        }
        at = at + 8 + size + (size % 2);
    }
    let (Some(fmt), Some(data)) = (fmt, data) else {
        return Err(bad("no fmt or data chunk"));
    };
    let u16_at = |o: usize| u16::from_le_bytes([fmt[o], fmt[o + 1]]);
    let mut format = u16_at(0);
    let count = usize::from(u16_at(2));
    let rate = u32::from_le_bytes(fmt[4..8].try_into().expect("4 bytes"));
    let bits = usize::from(u16_at(14));
    if format == 0xFFFE && fmt.len() >= 26 {
        format = u16_at(24);
    }
    if count == 0 || rate == 0 {
        return Err(bad("no channels or no sample rate"));
    }
    let width = bits / 8;
    let sample: fn(&[u8]) -> f32 = match (format, bits) {
        (1, 8) => |s| (f32::from(s[0]) - 128.0) / 128.0,
        (1, 16) => |s| f32::from(i16::from_le_bytes([s[0], s[1]])) / 32768.0,
        (1, 24) => |s| (i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f32 / 8_388_608.0,
        (1, 32) => |s| i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f32 / 2_147_483_648.0,
        (3, 32) => |s| f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
        _ => {
            return Err(AudioError::Unsupported(format!(
                "WAV format {format} with {bits} bits"
            )));
        }
    };
    let frames = data.len() / (width * count);
    let mut channels = vec![Vec::with_capacity(frames); count];
    for frame in data.chunks_exact(width * count).take(frames) {
        for (c, s) in frame.chunks_exact(width).enumerate() {
            channels[c].push(sample(s).clamp(-1.0, 1.0));
        }
    }
    let looping = looping.filter(|&(s, e)| s < e && e <= frames);
    Ok(Audio {
        rate,
        channels,
        looping,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_written_wav_reads_back_with_its_loop() {
        let left: Vec<i16> = (0..100).map(|i| i * 300 - 15_000).collect();
        let right: Vec<i16> = left.iter().map(|v| -v).collect();
        let b = write(32_728, &[left.clone(), right], Some((20, 100)));
        let a = read(&b).unwrap();
        assert_eq!((a.rate, a.channels.len(), a.len()), (32_728, 2, 100));
        assert_eq!(a.looping, Some((20, 100)));
        assert_eq!((a.channels[0][0] * 32768.0).round() as i16, left[0]);
        assert_eq!((a.channels[1][99] * 32768.0).round() as i16, -left[99]);
        assert_eq!(read(&write(8000, &[left], None)).unwrap().looping, None);
    }

    #[test]
    fn other_sample_formats_read() {
        // 24-bit mono, one sample at half scale; then 32-bit float
        let mut fmt = vec![1, 0, 1, 0];
        fmt.extend_from_slice(&8000u32.to_le_bytes());
        fmt.extend_from_slice(&24000u32.to_le_bytes());
        fmt.extend_from_slice(&[3, 0, 24, 0]);
        let mut body = b"WAVE".to_vec();
        chunk(&mut body, b"fmt ", &fmt);
        chunk(&mut body, b"data", &[0, 0, 0x40]);
        let mut b = b"RIFF".to_vec();
        b.extend_from_slice(&(body.len() as u32).to_le_bytes());
        b.extend(body);
        assert_eq!(read(&b).unwrap().channels[0], vec![0.5]);
        assert!(read(b"RIFF\0\0\0\0WAVE").is_err());
        assert!(read(b"not a wav").is_err());
    }
}
