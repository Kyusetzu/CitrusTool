//! Writing animation keys in place (survey §13.9, table C7): the stored fields of a key as they
//! are, so that what is not changed is written back bit for bit.

/// The bytes of one key of each format (survey §9.3).
pub const KEY_SIZE: [usize; 8] = [16, 8, 6, 12, 6, 4, 8, 4];

/// One key's stored fields: the f32 bits in formats 0, 3 and 6, the integers otherwise. `slopes`
/// holds the in- and out-slope as stored (formats 0, 1, 2); formats 3, 4 and 5 store one slope,
/// in `slopes[0]`; formats 6 and 7 none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RawKey {
    pub frame: u32,
    pub value: u32,
    pub slopes: [u32; 2],
}

/// The bits of a quantised format's value field; None in the f32 formats.
pub fn value_bits(format: u8) -> Option<u32> {
    match format {
        1 | 7 => Some(20),
        2 | 4 => Some(16),
        5 => Some(12),
        _ => None,
    }
}

/// The largest stored frame of a quantised format; None in the f32 formats.
pub fn frame_limit(format: u8) -> Option<u32> {
    match format {
        1 | 7 => Some(0xFFF),
        2 | 5 => Some(0xFF),
        4 => Some(0xFFFF),
        _ => None,
    }
}

fn word(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().expect("four bytes"))
}

fn half(b: &[u8], at: usize) -> u32 {
    u32::from(u16::from_le_bytes(
        b[at..at + 2].try_into().expect("two bytes"),
    ))
}

/// The stored fields of a key of `format` (0–7) at the start of `b`, which holds at least
/// [`KEY_SIZE`] bytes.
pub fn decode_raw(format: u8, b: &[u8]) -> RawKey {
    let k = |frame, value, a, b| RawKey {
        frame,
        value,
        slopes: [a, b],
    };
    match format {
        0 => k(word(b, 0), word(b, 4), word(b, 8), word(b, 12)),
        1 => {
            let w = word(b, 0);
            k(w & 0xFFF, w >> 12, half(b, 4), half(b, 6))
        }
        2 => {
            let s = u32::from(b[3]) | u32::from(b[4]) << 8 | u32::from(b[5]) << 16;
            k(u32::from(b[0]), half(b, 1), s & 0xFFF, s >> 12)
        }
        3 => k(word(b, 0), word(b, 4), word(b, 8), 0),
        4 => k(half(b, 0), half(b, 2), half(b, 4), 0),
        5 => {
            let w = word(b, 0);
            k(w & 0xFF, w >> 8 & 0xFFF, w >> 20, 0)
        }
        6 => k(word(b, 0), word(b, 4), 0, 0),
        _ => {
            let w = word(b, 0);
            k(w & 0xFFF, w >> 12, 0, 0)
        }
    }
}

/// Writes `key` as `format` (0–7) over the first [`KEY_SIZE`] bytes of `b`; the fields must fit
/// their bits.
pub fn encode_raw(format: u8, key: RawKey, b: &mut [u8]) {
    let RawKey {
        frame,
        value,
        slopes: [a, c],
    } = key;
    let mut put = |at: usize, bytes: &[u8]| b[at..at + bytes.len()].copy_from_slice(bytes);
    let h = |v: u32| (v as u16).to_le_bytes();
    match format {
        0 => {
            put(0, &frame.to_le_bytes());
            put(4, &value.to_le_bytes());
            put(8, &a.to_le_bytes());
            put(12, &c.to_le_bytes());
        }
        1 => {
            put(0, &(frame & 0xFFF | value << 12).to_le_bytes());
            put(4, &h(a));
            put(6, &h(c));
        }
        2 => {
            let s = (a & 0xFFF | (c & 0xFFF) << 12).to_le_bytes();
            put(0, &[frame as u8]);
            put(1, &h(value));
            put(3, &s[..3]);
        }
        3 => {
            put(0, &frame.to_le_bytes());
            put(4, &value.to_le_bytes());
            put(8, &a.to_le_bytes());
        }
        4 => {
            put(0, &h(frame));
            put(2, &h(value));
            put(4, &h(a));
        }
        5 => put(
            0,
            &(frame & 0xFF | (value & 0xFFF) << 8 | (a & 0xFFF) << 20).to_le_bytes(),
        ),
        6 => {
            put(0, &frame.to_le_bytes());
            put(4, &value.to_le_bytes());
        }
        _ => put(0, &(frame & 0xFFF | value << 12).to_le_bytes()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::key_bytes;

    /// Edge keys of every format as `key_bytes` takes them: (frame, value, a, b).
    fn edges(format: u8) -> Vec<[u32; 4]> {
        let f = |v: f32| v.to_bits();
        match format {
            0 => vec![
                [f(0.0), f(-1.5), f(3.25), f(-0.0)],
                [f(7.5), f(1e30), f(0.0), f(2.0)],
            ],
            1 => vec![[0, 0, 0x8000, 0x7FFF], [0xFFF, 0xF_FFFF, 0xFFFF, 1]],
            2 => vec![[0, 0, 0x800, 0x7FF], [0xFF, 0xFFFF, 0xFFF, 0]],
            3 => vec![[f(0.0), f(2.0), f(-4.0), 0], [f(9.0), f(-0.5), f(0.0), 0]],
            4 => vec![[0, 0, 0x8000, 0], [0xFFFF, 0xFFFF, 0xFFFF, 0]],
            5 => vec![[0, 0, 0x800, 0], [0xFF, 0xFFF, 0xFFF, 0]],
            6 => vec![[f(0.0), f(1.0), 0, 0], [f(3.0), f(-2.0), 0, 0]],
            _ => vec![[0, 0, 0, 0], [0xFFF, 0xF_FFFF, 0, 0]],
        }
    }

    #[test]
    fn every_format_decodes_and_encodes_back_bit_for_bit() {
        for format in 0..8u8 {
            for k in edges(format) {
                let stored = key_bytes(format, k);
                assert_eq!(stored.len(), KEY_SIZE[usize::from(format)]);
                let raw = decode_raw(format, &stored);
                let mut out = vec![0xAA; stored.len()];
                encode_raw(format, raw, &mut out);
                assert_eq!(out, stored, "format {format}: {k:?}");
            }
        }
    }

    #[test]
    fn encoding_touches_only_the_key() {
        for format in 0..8u8 {
            let size = KEY_SIZE[usize::from(format)];
            let k = edges(format)[1];
            let mut b = vec![0x5Au8; size + 8];
            encode_raw(
                format,
                decode_raw(format, &key_bytes(format, k)),
                &mut b[4..],
            );
            assert!(b[..4].iter().chain(&b[4 + size..]).all(|&x| x == 0x5A));
        }
    }

    #[test]
    fn the_value_and_frame_fields_have_their_bits() {
        assert_eq!(value_bits(1), Some(20));
        assert_eq!(value_bits(5), Some(12));
        assert_eq!(value_bits(0), None);
        assert_eq!(frame_limit(4), Some(0xFFFF));
        assert_eq!(frame_limit(2), Some(0xFF));
        assert_eq!(frame_limit(6), None);
    }
}
