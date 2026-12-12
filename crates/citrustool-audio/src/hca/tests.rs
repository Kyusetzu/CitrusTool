use super::*;

/// A header for `channels` at `rate` with `frames` frames of `frame_size`, its CRC appended.
pub(crate) fn header(
    channels: u8,
    rate: u32,
    frames: u32,
    frame_size: u16,
    comp: [u8; 8],
) -> Vec<u8> {
    let mut h = b"HCA\0".to_vec();
    h.extend(0x0200u16.to_be_bytes());
    h.extend(0u16.to_be_bytes()); // length, set below
    h.extend(b"fmt\0");
    h.extend(((u32::from(channels) << 24) | rate).to_be_bytes());
    h.extend(frames.to_be_bytes());
    h.extend(0u16.to_be_bytes());
    h.extend(0u16.to_be_bytes());
    h.extend(b"comp");
    h.extend(frame_size.to_be_bytes());
    h.extend(comp);
    h.extend([0, 0]);
    h.extend(b"pad\0");
    let len = (h.len() + 2) as u16;
    h[6..8].copy_from_slice(&len.to_be_bytes());
    let crc = crc16(&h);
    h.extend(crc.to_be_bytes());
    h
}

/// A frame of `size` bytes with every channel's scale factors zero (silence), its CRC appended.
fn silent_frame(size: usize) -> Vec<u8> {
    let mut f = vec![0u8; size];
    f[0] = 0xFF;
    f[1] = 0xFF;
    let crc = crc16(&f[..size - 2]);
    f[size - 2..].copy_from_slice(&crc.to_be_bytes());
    f
}

#[test]
fn crc16_of_a_known_string() {
    // CRC-16/UMTS (poly 0x8005, no reflection, init 0) of "123456789"
    assert_eq!(crc16(b"123456789"), 0xFEE8);
}

#[test]
fn hca_silent_frames_decode_to_silence() {
    let comp = [1, 15, 1, 0, 128, 128, 0, 0];
    let mut b = header(2, 44_100, 2, 0x100, comp);
    b.extend(silent_frame(0x100));
    b.extend(silent_frame(0x100));
    let (i, pcm) = decode(&b).unwrap();
    assert_eq!(
        (i.channels, i.rate, i.frames, i.samples()),
        (2, 44_100, 2, 2048)
    );
    assert_eq!(pcm.len(), 2);
    assert!(
        pcm.iter()
            .all(|c| c.len() == 2048 && c.iter().all(|&x| x == 0))
    );
}

#[test]
fn hca_refuses_a_broken_frame_crc() {
    let mut b = header(1, 32_000, 1, 0x80, [1, 15, 1, 0, 128, 128, 0, 0]);
    let mut f = silent_frame(0x80);
    f[10] ^= 1;
    b.extend(f);
    assert!(decode(&b).unwrap_err().to_string().contains("frame 0"));
}

#[test]
fn hca_refuses_versions_and_ciphers_it_does_not_read() {
    let mut b = header(1, 32_000, 0, 0x80, [1, 15, 1, 0, 128, 128, 0, 0]);
    b[5] = 0x01; // version 2.1, CRC now wrong too
    assert!(matches!(info(&b), Err(AudioError::Unsupported(_))));
}

#[test]
fn hca_stereo_pairs_and_hfr_groups() {
    let mut b = header(2, 44_100, 0, 0x100, [1, 15, 1, 0, 128, 100, 20, 4]);
    let i = info(&b).unwrap();
    assert_eq!(i.channel_types(), vec![1, 2]);
    assert_eq!((i.coded(1), i.coded(2), i.hfr_groups()), (120, 100, 2));
    b = header(1, 44_100, 0, 0x100, [1, 15, 1, 0, 128, 100, 20, 4]);
    assert_eq!(info(&b).unwrap().channel_types(), vec![0]);
}

fn snr(a: &[i16], b: &[i16]) -> f64 {
    let s: f64 = a.iter().map(|&x| f64::from(x).powi(2)).sum();
    let e: f64 = a
        .iter()
        .zip(b)
        .map(|(&x, &y)| (f64::from(x) - f64::from(y)).powi(2))
        .sum();
    if e == 0.0 {
        f64::INFINITY
    } else {
        10.0 * (s / e).log10()
    }
}

#[test]
fn hca_analysis_inverts_the_synthesis() {
    let t = Imdct::new();
    let y: Vec<f32> = (0..SUB * 6)
        .map(|k| ((k * 37 % 101) as f32 / 101.0 - 0.5) * if k < SUB { 0.0 } else { 1.0 })
        .collect();
    let mut prev = [0f32; SUB];
    let mut out = vec![0f32; SUB * 5];
    for g in 0..5 {
        let next = if g + 1 < 6 {
            &y[(g + 1) * SUB..(g + 2) * SUB]
        } else {
            &[0f32; SUB][..]
        };
        let x = encode::analyze(&t, &y[g * SUB..(g + 1) * SUB], next);
        t.run(&x, &mut prev, &mut out[g * SUB..(g + 1) * SUB]);
    }
    for k in 0..SUB * 5 {
        assert!((out[k] - y[k]).abs() < 1e-4, "{k}: {} vs {}", out[k], y[k]);
    }
}

fn like(channels: u8, frame_size: u16, comp: [u8; 8]) -> HcaInfo {
    info(&header(channels, 32_000, 0, frame_size, comp)).unwrap()
}

#[test]
fn hca_encode_round_trip() {
    let n = 20_000;
    for (name, sig) in crate::testing::signals(n) {
        for (channels, fs) in [(1u8, 0x200u16), (2, 0x400)] {
            let pcm: Vec<Vec<i16>> = (0..channels)
                .map(|c| {
                    if c == 0 {
                        sig.clone()
                    } else {
                        sig.iter().map(|&x| x / 2).collect()
                    }
                })
                .collect();
            let b = encode(
                &like(channels, fs, [1, 15, 1, 0, 128, 128, 0, 0]),
                &pcm,
                Some((500, 18_000)),
            )
            .unwrap();
            let (i, out) = decode(&b).unwrap();
            assert_eq!(i.looping(), Some((500, 18_000)));
            assert_eq!(i.samples() as usize, n);
            for c in 0..usize::from(channels) {
                let s = snr(&pcm[c], &out[c]);
                let floor = if name == "noise" { 12.0 } else { 20.0 };
                assert!(
                    name == "silence" || s >= floor,
                    "{name} {channels}: {s:.1} dB"
                );
                if name == "silence" {
                    assert!(out[c].iter().all(|&x| x == 0));
                }
            }
        }
    }
}

#[test]
fn hca_encode_with_intensity_stereo_and_hfr() {
    let sig = crate::testing::signals(20_000).remove(0).1;
    let pcm = vec![sig.clone(), sig.iter().map(|&x| x / 2).collect()];
    let comp = [1, 15, 1, 0, 128, 100, 20, 4];
    let b = encode(&like(2, 0x200, comp), &pcm, None).unwrap();
    let (i, out) = decode(&b).unwrap();
    assert_eq!((i.comp, i.loop_chunk), (comp, None));
    for c in 0..2 {
        let s = snr(&pcm[c], &out[c]);
        assert!(s >= 20.0, "{c}: {s:.1} dB");
    }
}

#[test]
fn hca_encode_refuses_what_does_not_fit() {
    let l = like(2, 0x200, [1, 15, 1, 0, 128, 128, 0, 0]);
    assert!(encode(&l, &[vec![0; 10]], None).is_err());
    assert!(encode(&l, &[vec![0; 10], vec![0; 9]], None).is_err());
    assert!(encode(&l, &[vec![0; 10], vec![0; 10]], Some((5, 11))).is_err());
}

/// `h` with its fmt delay and padding set and the header CRC renewed.
fn with_delay(mut h: Vec<u8>, delay: u16, padding: u16) -> Vec<u8> {
    h[20..22].copy_from_slice(&delay.to_be_bytes());
    h[22..24].copy_from_slice(&padding.to_be_bytes());
    let n = h.len();
    let crc = crc16(&h[..n - 2]);
    h[n - 2..].copy_from_slice(&crc.to_be_bytes());
    h
}

#[test]
fn hca_headers_that_cannot_be_decoded_are_refused() {
    let comp = [0, 0, 1, 1, 128, 128, 0, 0];
    // a delay past the frames
    let mut b = with_delay(header(1, 48_000, 1, 8, comp), 2000, 0);
    b.extend(silent_frame(8));
    assert!(info(&b).is_err());
    assert!(decode(&b).is_err());
    // more samples than the decoder will hold, before any frame is read
    let frames = (MAX_SAMPLES / FRAME_SAMPLES / 16 + 1) as u32;
    let b = header(16, 48_000, frames, 8, comp);
    let err = info(&b).unwrap_err().to_string();
    assert!(err.contains("too long"), "{err}");
}

#[test]
fn hca_sample_counts_do_not_overflow_and_bad_loops_are_dropped() {
    let comp = [0, 0, 1, 1, 128, 128, 0, 0];
    let mut i = info(&header(1, 48_000, 0, 8, comp)).unwrap();
    i.frames = u32::MAX;
    assert_eq!(i.samples(), u32::MAX);
    i.frames = 10;
    i.loop_chunk = Some((5, 2, 0, 0));
    assert_eq!(i.looping(), None, "start after end");
    i.loop_chunk = Some((u32::MAX, u32::MAX, 0, 0));
    assert_eq!(i.looping(), None, "past the samples");
    i.loop_chunk = Some((1, 3, 0, 0));
    assert_eq!(i.looping(), Some((1024, 4096)));
}
