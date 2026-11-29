//! LZ11: Nintendo's LZ77 variant (type byte 0x11, the size in the next 3 bytes or, when they are
//! zero, the next 4). Each flag byte announces 8 items, high bit first: a literal byte, or a back
//! reference whose length takes 1, 2 or 3 nibble groups.

use thiserror::Error;

/// Bytes that are not LZ11, or LZ11 that is broken.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("LZ11: {0}")]
pub struct Lz11Error(pub &'static str);

/// The largest size this reads (a texture archive or a GARC entry is far smaller).
const MAX: usize = 64 << 20;

/// The decompressed bytes.
pub fn decompress(b: &[u8]) -> Result<Vec<u8>, Lz11Error> {
    let mut out = Vec::new();
    run(b, usize::MAX, Some(&mut out), false)?;
    Ok(out)
}

/// The most plain bytes `stored` bytes of LZ11 can make: a flag byte and 8 references of 4 bytes
/// make 8 × 0x10110 per 33 stored, plus one reference's worth of slack.
pub fn max_made(stored: usize) -> usize {
    stored.saturating_mul(8 * 0x10110) / 33 + 0x10110
}

/// [`validate`], strict as an LZ chain's check is: the last copy must end at the stated size,
/// not past it (a loose stream's decode clips it). The number of input bytes it takes.
pub fn validate_exact(b: &[u8]) -> Result<usize, Lz11Error> {
    run(b, usize::MAX, None, true)
}

/// Checks the whole stream without making the output (nothing is allocated); the number of input
/// bytes it takes.
pub fn validate(b: &[u8]) -> Result<usize, Lz11Error> {
    run(b, usize::MAX, None, false)
}

/// The most bytes after the stream that still count as LZ11: a GARC slot's padding.
const SLACK: usize = 3;

/// Whether `b` is LZ11: a stream that decodes in full and takes every byte of `b` but for up to
/// three bytes of padding (all 0x00 or all 0xFF). A first byte of 0x11 alone says little: a raw
/// file may start like a short stream and go on with its own data. Costs a walk over `b`, no
/// output.
pub fn is_lz11(b: &[u8]) -> bool {
    validate(b).is_ok_and(|used| {
        let rest = &b[used..];
        rest.len() <= SLACK && (rest.iter().all(|&c| c == 0) || rest.iter().all(|&c| c == 0xFF))
    })
}

/// `plain` stored the way `original` was: LZ11-packed again when `original` is LZ11, as is
/// otherwise.
pub fn again(original: &[u8], plain: Vec<u8>) -> Vec<u8> {
    if is_lz11(original) {
        compress(&plain)
    } else {
        plain
    }
}

/// Whether a file's name says it is packed: `name_LZ.bin`, `name_LZ.bin.en`, `name.lz`. A first
/// byte of 0x11 alone says little, so both are asked for.
pub fn packed_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".lz")
        || lower.ends_with("_lz")
        || lower
            .match_indices("_lz")
            .any(|(at, _)| lower[at + 3..].starts_with(['.', '_']))
}

/// The first `limit` decompressed bytes (all of them when there are fewer); `b` may be cut off
/// after the data that makes them.
pub fn decompress_prefix(b: &[u8], limit: usize) -> Result<Vec<u8>, Lz11Error> {
    let mut out = Vec::new();
    run(b, limit, Some(&mut out), false)?;
    Ok(out)
}

/// Decodes up to `limit` bytes into `out`, or only counts them when there is no `out`; how many
/// input bytes the decoded part took.
fn run(
    b: &[u8],
    limit: usize,
    mut out: Option<&mut Vec<u8>>,
    exact: bool,
) -> Result<usize, Lz11Error> {
    crate::wrap::note_decode(b.len(), limit.saturating_mul(9) / 8 + 32);
    let bad = Lz11Error;
    if b.first() != Some(&0x11) || b.len() < 4 {
        return Err(bad("no LZ11 header"));
    }
    let mut size = (u32::from(b[1]) | u32::from(b[2]) << 8 | u32::from(b[3]) << 16) as usize;
    let mut at = 4;
    if size == 0 {
        size = u32::from_le_bytes(
            b.get(4..8)
                .ok_or_else(|| bad("the header ends early"))?
                .try_into()
                .unwrap_or_default(),
        ) as usize;
        at = 8;
    }
    if size > MAX {
        return Err(bad("larger than 64 MiB"));
    }
    let size = size.min(limit);
    let byte = |at: usize| b.get(at).copied().ok_or_else(|| bad("the data ends early"));
    if let Some(out) = out.as_deref_mut() {
        // a tiny header may claim 64 MiB: reserve only what the input plausibly makes, the
        // vector grows on demand beyond that
        out.reserve(size.min(b.len().saturating_mul(8).saturating_add(64)));
    }
    let mut made = 0usize;
    while made < size {
        let flags = byte(at)?;
        at += 1;
        for bit in 0..8 {
            if made >= size {
                break;
            }
            if flags & (0x80 >> bit) == 0 {
                let c = byte(at)?;
                if let Some(out) = out.as_deref_mut() {
                    out.push(c);
                }
                made += 1;
                at += 1;
                continue;
            }
            let first = byte(at)?;
            let (length, distance) = match first >> 4 {
                0 => {
                    let (b1, b2) = (byte(at + 1)?, byte(at + 2)?);
                    at += 3;
                    (
                        ((usize::from(first) & 15) << 4 | usize::from(b1) >> 4) + 0x11,
                        (usize::from(b1) & 15) << 8 | usize::from(b2),
                    )
                }
                1 => {
                    let (b1, b2, b3) = (byte(at + 1)?, byte(at + 2)?, byte(at + 3)?);
                    at += 4;
                    (
                        ((usize::from(first) & 15) << 12
                            | usize::from(b1) << 4
                            | usize::from(b2) >> 4)
                            + 0x111,
                        (usize::from(b2) & 15) << 8 | usize::from(b3),
                    )
                }
                n => {
                    let b1 = byte(at + 1)?;
                    at += 2;
                    (
                        usize::from(n) + 1,
                        (usize::from(first) & 15) << 8 | usize::from(b1),
                    )
                }
            };
            let distance = distance + 1;
            if distance > made {
                return Err(bad("a reference before the start"));
            }
            if exact && length > size - made {
                return Err(bad("a copy past the stated size"));
            }
            let n = length.min(size - made);
            if let Some(out) = out.as_deref_mut() {
                for _ in 0..n {
                    out.push(out[out.len() - distance]);
                }
            }
            made += n;
        }
    }
    Ok(at)
}

/// `data` compressed (greedy: the longest match in the last 4 KiB, hash chains on 3 bytes).
pub fn compress(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 2 + 16);
    if data.len() < 1 << 24 && !data.is_empty() {
        out.push(0x11);
        out.extend(&(data.len() as u32).to_le_bytes()[..3]);
    } else {
        out.extend([0x11, 0, 0, 0]);
        out.extend((data.len() as u32).to_le_bytes());
    }
    const WINDOW: usize = 0x1000;
    const MAX_LEN: usize = 0x10110;
    let mut head = vec![usize::MAX; 1 << 15];
    let mut prev = vec![usize::MAX; data.len()];
    let hash = |i: usize| -> usize {
        let v = u32::from(data[i]) << 16 | u32::from(data[i + 1]) << 8 | u32::from(data[i + 2]);
        (v.wrapping_mul(2_654_435_761) >> 17) as usize
    };
    let insert = |i: usize, head: &mut [usize], prev: &mut [usize]| {
        if i + 2 < data.len() {
            let h = hash(i);
            prev[i] = head[h];
            head[h] = i;
        }
    };
    let mut i = 0;
    while i < data.len() {
        let flag_at = out.len();
        out.push(0);
        for bit in 0..8 {
            if i >= data.len() {
                break;
            }
            let mut best = (0usize, 0usize);
            if i + 2 < data.len() {
                let mut cand = head[hash(i)];
                let mut tries = 0;
                while cand != usize::MAX && i - cand <= WINDOW && tries < 64 {
                    let limit = (data.len() - i).min(MAX_LEN);
                    let mut len = 0;
                    while len < limit && data[cand + len] == data[i + len] {
                        len += 1;
                    }
                    if len > best.0 {
                        best = (len, i - cand);
                    }
                    cand = prev[cand];
                    tries += 1;
                }
            }
            let (len, dist) = best;
            if len >= 3 {
                out[flag_at] |= 0x80 >> bit;
                let d = dist - 1;
                if len <= 0x10 {
                    out.push(((len - 1) << 4 | d >> 8) as u8);
                    out.push(d as u8);
                } else if len <= 0x110 {
                    let l = len - 0x11;
                    out.push((l >> 4) as u8);
                    out.push(((l & 15) << 4 | d >> 8) as u8);
                    out.push(d as u8);
                } else {
                    let l = len - 0x111;
                    out.push((0x10 | l >> 12) as u8);
                    out.push((l >> 4) as u8);
                    out.push(((l & 15) << 4 | d >> 8) as u8);
                    out.push(d as u8);
                }
                for k in i..i + len {
                    insert(k, &mut head, &mut prev);
                }
                i += len;
            } else {
                out.push(data[i]);
                insert(i, &mut head, &mut prev);
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
/// Texture's LZ11 tests, run against the moved code.
mod lz11_matches_texture_tests {
    use super::*;

    fn round_trip(data: &[u8]) {
        let packed = compress(data);
        assert_eq!(decompress(&packed).unwrap(), data, "{} bytes", data.len());
    }

    #[test]
    fn a_prefix_stops_early_and_needs_only_its_part() {
        let data: Vec<u8> = (0..4000u32).map(|i| (i * 7 % 251) as u8).collect();
        let packed = compress(&data);
        assert_eq!(decompress_prefix(&packed, 100).unwrap(), data[..100]);
        assert_eq!(
            decompress_prefix(&packed[..packed.len() / 2], 100).unwrap(),
            data[..100]
        );
        assert_eq!(decompress_prefix(&packed, 1 << 20).unwrap(), data);
    }

    #[test]
    fn data_comes_back_unchanged() {
        round_trip(b"");
        round_trip(b"a");
        round_trip(b"abcabcabcabcabcabcabcabc");
        round_trip(&[7u8; 100]);
        // a run long enough for the 4-byte form
        round_trip(&vec![9u8; 0x2000]);
        // longer than the longest reference (0x10110): several references
        round_trip(&vec![3u8; 0x30000]);
        let mixed: Vec<u8> = (0..20_000u32)
            .map(|i| (i * 7 % 251) as u8 ^ (i / 300) as u8)
            .collect();
        round_trip(&mixed);
    }

    #[test]
    fn repeats_shrink() {
        assert!(compress(&[1u8; 4096]).len() < 64);
    }

    #[test]
    fn broken_data_is_an_error() {
        assert!(decompress(b"\x10\x04\x00\x00abcd").is_err());
        assert!(decompress(b"\x11\x10\x00\x00").is_err());
        // a reference before the first byte
        assert!(decompress(&[0x11, 4, 0, 0, 0x80, 0x20, 0x05]).is_err());
    }

    #[test]
    fn a_packed_name_is_known_whatever_its_case() {
        for yes in [
            "a_LZ.bin",
            "a_lz.bin",
            "layout_x_LZ.bin.en",
            "a.lz",
            "a_LZ",
            "a_LZ_01.bin",
        ] {
            assert!(packed_name(yes), "{yes}");
        }
        for no in ["a.bin", "lzma.bin", "a_lzx.bin", "dazzle.bin"] {
            assert!(!packed_name(no), "{no}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_streams_are_lz11() {
        let packed = compress(b"abcabcabcabcabc");
        assert!(is_lz11(&packed));
        assert!(!is_lz11(&packed[..packed.len() - 1]));
        assert!(!is_lz11(b"\x11\x40\x00\x00ab"));
        assert!(!is_lz11(b"CGFX"));
        assert!(!is_lz11(b""));
    }

    #[test]
    fn a_raw_blob_that_decodes_is_not_lz11() {
        // decodes to "ab" from its first 7 bytes
        let mut b = vec![0x11, 2, 0, 0, 0, b'a', b'b'];
        assert!(is_lz11(&b));
        b.extend([0xFF, 0xFF, 0xFF]); // a slot's padding
        assert!(is_lz11(&b));
        b.extend(b"a raw file goes on here");
        assert!(!is_lz11(&b));
        assert_eq!(decompress(&b).unwrap(), b"ab");
    }

    #[test]
    fn validate_walks_without_output() {
        let data: Vec<u8> = (0..5000u32).map(|i| (i * 7 % 251) as u8).collect();
        let packed = compress(&data);
        assert_eq!(validate(&packed), Ok(packed.len()));
        assert!(validate(&packed[..packed.len() - 1]).is_err());
        assert!(validate(&[0x11, 4, 0, 0, 0x80, 0x20, 0x05]).is_err());
        assert!(validate(b"\x10\x04\x00\x00abcd").is_err());
    }

    #[test]
    fn a_tiny_header_reserves_little() {
        for b in [&[0x11, 0xFF, 0xFF, 0xFF][..], &[0x11, 0, 0, 0, 0, 0, 0, 4]] {
            let mut out = Vec::new();
            assert!(run(b, usize::MAX, Some(&mut out), false).is_err());
            assert!(out.capacity() < 4096, "{} reserved", out.capacity());
        }
    }

    #[test]
    fn again_packs_only_what_was_packed() {
        let packed = compress(b"old old old old");
        let new = again(&packed, b"new new new new".to_vec());
        assert_eq!(decompress(&new).unwrap(), b"new new new new");
        assert_eq!(again(b"raw", b"new".to_vec()), b"new");
    }
}
