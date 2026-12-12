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
