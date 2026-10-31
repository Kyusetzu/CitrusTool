//! Synthetic audio files for tests: streams and tones built in code, never game audio.

use crate::cstm;

/// `len` samples of a sine at `freq` Hz for `rate`, peak `amp`.
pub fn tone(len: usize, rate: u32, freq: f64, amp: f64) -> Vec<i16> {
    (0..len)
        .map(|i| {
            (amp * (2.0 * std::f64::consts::PI * freq * i as f64 / f64::from(rate)).sin()) as i16
        })
        .collect()
}

fn reference(kind: u16, offset: u32) -> [u8; 8] {
    let mut r = [0u8; 8];
    r[..2].copy_from_slice(&kind.to_le_bytes());
    r[4..].copy_from_slice(&offset.to_le_bytes());
    r
}

/// An empty stream's shell: `channels` DSP-ADPCM channels at `rate`, with a track table when
/// `tracks` is given (each track's channel indices), as the 0x0201 streams have; without one,
/// as the 0x0202 streams.
fn shell(channels: usize, rate: u32, tracks: Option<&[&[u8]]>) -> Vec<u8> {
    let version: u32 = if tracks.is_some() {
        0x0201_0000
    } else {
        0x0202_0000
    };
    // INFO payload, offsets from its start (INFO + 8)
    let mut p = vec![0u8; 0x18];
    let stream_info = p.len();
    let mut si = vec![2u8, 0, channels as u8, 0];
    for v in [rate, 0, 14, 1, 0x2000, 14_336, 8, 14, 0x20, 4, 14_336] {
        si.extend_from_slice(&v.to_le_bytes());
    }
    si.extend_from_slice(&reference(0x1F00, 0x18));
    si.extend_from_slice(&[0, 1, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF]);
    p.extend(si);
    let mut track_table = None;
    if let Some(tracks) = tracks {
        let table = p.len();
        track_table = Some(table);
        p.extend_from_slice(&(tracks.len() as u32).to_le_bytes());
        let entries = p.len();
        p.resize(entries + 8 * tracks.len(), 0);
        for (i, t) in tracks.iter().enumerate() {
            let at = p.len();
            p[entries + 8 * i..entries + 8 * i + 8]
                .copy_from_slice(&reference(0x4101, (at - table) as u32));
            p.extend_from_slice(&[100, 64, 0, 0]);
            p.extend_from_slice(&reference(0x0100, 12));
            p.extend_from_slice(&(t.len() as u32).to_le_bytes());
            p.extend_from_slice(t);
            p.resize(p.len().div_ceil(4) * 4, 0);
        }
    }
    let table = p.len();
    p.extend_from_slice(&(channels as u32).to_le_bytes());
    let entries = p.len();
    p.resize(entries + 8 * channels, 0);
    for c in 0..channels {
        let at = p.len();
        p[entries + 8 * c..entries + 8 * c + 8]
            .copy_from_slice(&reference(0x4102, (at - table) as u32));
        p.extend_from_slice(&reference(0x0300, 8));
        p.resize(p.len() + 0x30, 0);
    }
    p[..8].copy_from_slice(&reference(0x4100, stream_info as u32));
    p[8..16].copy_from_slice(&match track_table {
        Some(t) => reference(0x0101, t as u32),
        None => reference(0, u32::MAX),
    });
    p[16..24].copy_from_slice(&reference(0x0101, table as u32));
    let info_size = (8 + p.len()).div_ceil(0x20) * 0x20;
    let mut info = b"INFO".to_vec();
    info.extend_from_slice(&(info_size as u32).to_le_bytes());
    info.extend(p);
    info.resize(info_size, 0);
    let seek = {
        let mut s = b"SEEK".to_vec();
        s.extend_from_slice(&0x20u32.to_le_bytes());
        s.resize(0x20, 0);
        s
    };
    let data_size = 0x20 + 0x20 * channels;
    let mut data = b"DATA".to_vec();
    data.extend_from_slice(&(data_size as u32).to_le_bytes());
    data.resize(data_size, 0);
    let mut out = b"CSTM".to_vec();
    out.extend_from_slice(&0xFEFFu16.to_le_bytes());
    out.extend_from_slice(&0x40u16.to_le_bytes());
    out.extend_from_slice(&version.to_le_bytes());
    let total = 0x40 + info.len() + seek.len() + data.len();
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&3u16.to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    let mut at = 0x40;
    for (kind, len) in [
        (0x4000u16, info.len()),
        (0x4001, seek.len()),
        (0x4002, data.len()),
    ] {
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&(at as u32).to_le_bytes());
        out.extend_from_slice(&(len as u32).to_le_bytes());
        at += len;
    }
    out.resize(0x40, 0);
    out.extend(info);
    out.extend(seek);
    out.extend(data);
    out
}

/// A stream of `pcm` (one `Vec` per channel) at `rate`, looping from `loop_start` if given.
pub fn cstm_bytes(
    pcm: &[Vec<i16>],
    rate: u32,
    tracks: Option<&[&[u8]]>,
    loop_start: Option<u32>,
) -> Vec<u8> {
    cstm::write(&shell(pcm.len(), rate, tracks), pcm, loop_start).expect("a valid synthetic stream")
}
