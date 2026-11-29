//! LZ10: Nintendo's plain LZ77 (type byte 0x10, the size in the next 3 bytes or, when they are
//! zero, the next 4). Each flag byte announces 8 items, high bit first: a literal byte, or a back
//! reference of two bytes (length 3 to 18, distance 1 to 4096).
//!
//! A first byte of 0x10 says little, so [`is_lz10`] asks for more without decoding the stream:
//! a size above 0 and no larger than the codec can make of the stored bytes (see [`max_made`]),
//! and a first flag block whose
//! references stay inside the output made so far.

use thiserror::Error;

/// Bytes that are not LZ10, or LZ10 that is broken.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("LZ10: {0}")]
pub struct LzError(pub &'static str);

/// The largest size this reads.
const MAX: usize = 64 << 20;
/// The longest reference: 18 bytes.
const MAX_LEN: usize = 18;

/// The most bytes `stored` bytes of stream can make: a flag byte and 8 references of 2 bytes make
/// 8 × 18 = 144 per 17 stored, about 8.47 times, plus one more block's worth of slack.
pub fn max_made(stored: usize) -> usize {
    stored.saturating_mul(144) / 17 + MAX_LEN
}
/// The most bytes after the stream that still count as LZ10: padding to 4 bytes.
const SLACK: usize = 3;

/// The claimed size and where the data starts, from the header.
fn header(b: &[u8]) -> Option<(usize, usize)> {
    if b.first() != Some(&0x10) {
        return None;
    }
    let short = u32::from_le_bytes([*b.get(1)?, *b.get(2)?, *b.get(3)?, 0]);
    if short != 0 {
        return Some((short as usize, 4));
    }
    let long = u32::from_le_bytes(b.get(4..8)?.try_into().ok()?);
    Some((long as usize, 8))
}

/// Whether `head`, the first bytes of a file of `len` bytes, starts as LZ10 does: the type byte,
/// a size above 0 and no larger than [`max_made`] of the bytes after the header, and a first flag block
/// whose references stay inside the output so far. Nothing is decoded beyond that block.
pub fn looks_lz10(head: &[u8], len: usize) -> bool {
    let Some((size, at)) = header(head) else {
        return false;
    };
    if size == 0 || size > MAX || size > max_made(len.saturating_sub(at)) {
        return false;
    }
    let Some(&flags) = head.get(at) else {
        return false;
    };
    let mut at = at + 1;
    let mut made = 0usize;
    for bit in 0..8 {
        if made >= size {
            break;
        }
        if flags & (0x80 >> bit) == 0 {
            if head.get(at).is_none() {
                return false;
            }
            at += 1;
            made += 1;
            continue;
        }
        let (Some(&b0), Some(&b1)) = (head.get(at), head.get(at + 1)) else {
            return false;
        };
        at += 2;
        let distance = (usize::from(b0) & 15) << 8 | usize::from(b1);
        if distance + 1 > made {
            return false;
        }
        made += usize::from(b0 >> 4) + 3;
    }
    true
}

/// Whether the whole of `b` passes [`looks_lz10`].
pub fn is_lz10(b: &[u8]) -> bool {
    looks_lz10(b, b.len())
}

/// Whether `b` is a whole LZ10 stream: [`is_lz10`], and it decodes in full taking every byte of
/// `b` but for up to three bytes of padding (all 0x00 or all 0xFF). Costs a walk, no output.
pub fn is_whole(b: &[u8]) -> bool {
    is_lz10(b)
        && run(b, usize::MAX, None, false).is_ok_and(|used| {
            let rest = &b[used..];
            rest.len() <= SLACK && (rest.iter().all(|&c| c == 0) || rest.iter().all(|&c| c == 0xFF))
        })
}

/// [`validate`], strict as an LZ chain's check is: the last copy must end at the stated size,
/// not past it (a loose stream's decode clips it). The number of input bytes it takes.
pub fn validate_exact(b: &[u8]) -> Result<usize, LzError> {
    run(b, usize::MAX, None, true)
}

/// Checks the whole stream without making the output (nothing is allocated); the number of input
/// bytes it takes.
pub fn validate(b: &[u8]) -> Result<usize, LzError> {
    run(b, usize::MAX, None, false)
}

/// The decompressed bytes.
pub fn decompress(b: &[u8]) -> Result<Vec<u8>, LzError> {
    let mut out = Vec::new();
    run(b, usize::MAX, Some(&mut out), false)?;
    Ok(out)
}

/// The first `limit` decompressed bytes (all of them when there are fewer); `b` may be cut off
/// after the data that makes them.
pub fn decompress_prefix(b: &[u8], limit: usize) -> Result<Vec<u8>, LzError> {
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
) -> Result<usize, LzError> {
    crate::wrap::note_decode(b.len(), limit.saturating_mul(9) / 8 + 32);
    let bad = LzError;
    let (size, mut at) = header(b).ok_or(bad("no LZ10 header"))?;
    if size > MAX {
        return Err(bad("larger than 64 MiB"));
    }
    let size = size.min(limit);
    let byte = |at: usize| b.get(at).copied().ok_or(bad("the data ends early"));
    if let Some(out) = out.as_deref_mut() {
        // a tiny header may claim 64 MiB: reserve only what the input can make
        out.reserve(size.min(b.len().saturating_mul(9).saturating_add(64)));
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
            let (b0, b1) = (byte(at)?, byte(at + 1)?);
            at += 2;
            let distance = ((usize::from(b0) & 15) << 8 | usize::from(b1)) + 1;
            if distance > made {
                return Err(bad("a reference before the start"));
            }
            let length = usize::from(b0 >> 4) + 3;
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
        out.push(0x10);
        out.extend(&(data.len() as u32).to_le_bytes()[..3]);
    } else {
        out.extend([0x10, 0, 0, 0]);
        out.extend((data.len() as u32).to_le_bytes());
    }
    const WINDOW: usize = 0x1000;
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
                out.push(((len - 3) << 4 | d >> 8) as u8);
                out.push(d as u8);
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
mod tests {
    use super::*;

    /// Deterministic noise.
    fn noise(n: usize, seed: u32) -> Vec<u8> {
        let mut x = seed.wrapping_mul(2_654_435_761) | 1;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x >> 24) as u8
            })
            .collect()
    }

    #[test]
    fn lz10_round_trip() {
        let mixed: Vec<u8> = (0..20_000u32)
            .map(|i| (i * 7 % 251) as u8 ^ (i / 300) as u8)
            .collect();
        for data in [
            b"a".to_vec(),
            b"abcabcabcabcabcabcabcabc".to_vec(),
            vec![7u8; 4096],
            vec![0u8; 100_000],
            noise(3000, 1),
            mixed,
        ] {
            let packed = compress(&data);
            assert_eq!(packed[0], 0x10);
            assert_eq!(decompress(&packed).unwrap(), data, "{} bytes", data.len());
            // everything written is found again, also the most compressible data
            assert!(
                is_lz10(&packed) && is_whole(&packed),
                "{} bytes",
                data.len()
            );
        }
        assert!(compress(&[1u8; 4096]).len() < 4096 / 7);
        // full 18-byte references: zeros pack tighter than 8 times, and are still found
        assert!(compress(&[0u8; 100_000]).len() * 8 < 100_000);
        // the long header form for 16 MiB and more decodes too
        let big = vec![0u8; 1 << 24];
        let packed = compress(&big);
        assert_eq!(&packed[..4], [0x10, 0, 0, 0]);
        assert_eq!(decompress(&packed).unwrap(), big);
    }

    #[test]
    fn lz10_false_positive_rejected() {
        let mut rejected = 0;
        for seed in 0..200 {
            let mut b = noise(2048, seed);
            b[0] = 0x10;
            assert!(!is_whole(&b), "seed {seed}");
            rejected += usize::from(!is_lz10(&b));
        }
        // the header rule alone already refuses nearly all
        assert!(rejected >= 195, "{rejected}");
        // a plausible size, but a first reference before the start
        assert!(!is_lz10(&[0x10, 8, 0, 0, 0x80, 0x00, 0x00, 1, 2]));
        // a size of 0, or more than the data can make (9 bytes make at most 94)
        assert!(!is_lz10(&[0x10, 0, 0, 0, 0, 0, 0, 0, 0, b'a']));
        assert!(is_lz10(&[0x10, 0x5E, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]));
        assert!(!is_lz10(&[0x10, 0x5F, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]));
        assert!(!is_lz10(b"\x11\x04\x00\x00\x00abcd"));
        // a stream with raw data after it is not a whole stream
        let mut packed = compress(b"hello hello hello");
        assert!(is_whole(&packed));
        packed.extend(b"and a raw file goes on");
        assert!(!is_whole(&packed));
    }

    #[test]
    fn lz10_hostile_size_bounded() {
        for b in [
            &[0x10, 0xFF, 0xFF, 0xFF, 0][..],
            &[0x10, 0, 0, 0, 0, 0, 0, 4, 0],
            &[0x10, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF],
        ] {
            let mut out = Vec::new();
            assert!(run(b, usize::MAX, Some(&mut out), false).is_err());
            assert!(out.capacity() < 4096, "{} reserved", out.capacity());
            assert!(!is_lz10(b) && !is_whole(b));
        }
    }

    #[test]
    fn lz10_every_prefix() {
        let data: Vec<u8> = (0..600u32).map(|i| (i * 7 % 13) as u8).collect();
        let packed = compress(&data);
        for cut in 0..packed.len() {
            let part = &packed[..cut];
            assert!(decompress(part).is_err(), "cut {cut}");
            let _ = is_lz10(part);
            assert!(!is_whole(part), "cut {cut}");
            if let Ok(p) = decompress_prefix(part, 50) {
                assert_eq!(p, data[..p.len()]);
            }
        }
        assert_eq!(decompress_prefix(&packed, 50).unwrap(), data[..50]);
    }
}
