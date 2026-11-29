//! Yaz0: Nintendo's LZ77 behind a 16-byte header (`Yaz0`, the plain size big-endian, then 8
//! bytes the encoder keeps). Each code byte announces 8 items, high bit first: 1 a literal byte,
//! 0 a back reference of two bytes (length 3 to 17 in the high nibble as length - 2, distance 1
//! to 4096) or three (a high nibble of 0, the third byte the length - 0x12, up to 0x111).

use thiserror::Error;

use crate::ArchiveError;
use crate::wrap::{Progress, no_progress};

/// Bytes that are not Yaz0, or Yaz0 that is broken.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("Yaz0: {0}")]
pub struct Yaz0Error(pub &'static str);

/// The header's length.
pub const HEADER: usize = 16;
/// The largest size this reads or writes (as for LZ10 and LZ11).
const MAX: usize = 64 << 20;
/// The longest reference.
const MAX_LEN: usize = 0x111;
/// The farthest a reference reaches back.
const WINDOW: usize = 0x1000;
/// How many earlier places the encoder tries per byte.
const TRIES: usize = 64;
/// How often the encoder reports, in input bytes.
const REPORT: usize = 1 << 20;

/// The plain size the header of `b` states.
pub fn size(b: &[u8]) -> Option<u32> {
    if !b.starts_with(b"Yaz0") {
        return None;
    }
    Some(u32::from_be_bytes(b.get(4..8)?.try_into().ok()?))
}

/// Whether `b` starts as Yaz0: the magic, a whole header and a size above 0.
pub fn is_yaz0(b: &[u8]) -> bool {
    b.len() >= HEADER && size(b).is_some_and(|n| n > 0)
}

/// The unpacked bytes.
pub fn decompress(b: &[u8]) -> Result<Vec<u8>, Yaz0Error> {
    decompress_prefix(b, usize::MAX)
}

/// The first `limit` unpacked bytes (all of them when there are fewer); `b` may be cut off
/// after the data that makes them.
pub fn decompress_prefix(b: &[u8], limit: usize) -> Result<Vec<u8>, Yaz0Error> {
    let mut out = Vec::new();
    run(b, limit, &mut out)?;
    Ok(out)
}

/// Decodes up to `limit` bytes into `out`. Nothing is reserved past what the input can make: the
/// output grows with the stream, so a header claiming more than the data holds fails early.
fn run(b: &[u8], limit: usize, out: &mut Vec<u8>) -> Result<(), Yaz0Error> {
    crate::wrap::note_decode(b.len(), limit.saturating_mul(9) / 8 + 32);
    let bad = Yaz0Error;
    let size = size(b).ok_or(bad("no Yaz0 header"))? as usize;
    if b.len() < HEADER {
        return Err(bad("the header ends early"));
    }
    if size > MAX {
        return Err(bad("larger than 64 MiB"));
    }
    let want = size.min(limit);
    let mut at = HEADER;
    let mut next = || {
        let c = b.get(at).copied().ok_or(bad("the data ends early"));
        at += 1;
        c
    };
    while out.len() < want {
        let code = next()?;
        for bit in 0..8 {
            if out.len() >= want {
                break;
            }
            if code & (0x80 >> bit) != 0 {
                out.push(next()?);
                continue;
            }
            let (b1, b2) = (usize::from(next()?), usize::from(next()?));
            let distance = ((b1 & 0xF) << 8 | b2) + 1;
            let len = match b1 >> 4 {
                0 => usize::from(next()?) + 0x12,
                n => n + 2,
            };
            if distance > out.len() {
                return Err(bad("a reference before the start"));
            }
            for _ in 0..len.min(want - out.len()) {
                out.push(out[out.len() - distance]);
            }
        }
    }
    Ok(())
}

/// `data` packed. Like the LZ10 and LZ11 encoders it does not check the 64 MiB this crate
/// reads back; [`compress_with`] refuses more.
///
/// # Panics
///
/// On more than 4 GiB, which a Yaz0 header cannot state (no read path here holds that much).
pub fn compress(data: &[u8]) -> Vec<u8> {
    assert!(
        u32::try_from(data.len()).is_ok(),
        "Yaz0 holds at most 4 GiB"
    );
    match encode(data, &no_progress) {
        Ok(b) => b,
        Err(_) => unreachable!("never cancelled"),
    }
}

fn hash3(d: &[u8]) -> usize {
    let v = u32::from(d[0]) << 16 | u32::from(d[1]) << 8 | u32::from(d[2]);
    (v.wrapping_mul(2_654_435_761) >> 17) as usize
}

/// [`compress`] reporting the input bytes done to `progress` at least every MiB; false from it
/// stops with [`ArchiveError::Cancelled`]. More than the 64 MiB [`decompress`] reads is refused.
/// A greedy encoder over hash chains: valid output that [`decompress`] reads back, not the
/// smallest.
pub fn compress_with(data: &[u8], progress: Progress) -> Result<Vec<u8>, ArchiveError> {
    if data.len() > MAX {
        return Err(ArchiveError::format(
            "Yaz0",
            "more than 64 MiB cannot be packed to read back",
        ));
    }
    encode(data, progress)
}

fn encode(data: &[u8], progress: Progress) -> Result<Vec<u8>, ArchiveError> {
    let total = data.len() as u64;
    let mut out = b"Yaz0".to_vec();
    out.extend((data.len() as u32).to_be_bytes());
    out.extend([0; 8]);
    const EMPTY: u32 = u32::MAX;
    const RING: usize = 2 * WINDOW;
    let mut heads = vec![EMPTY; 1 << 15];
    let mut prev = vec![EMPTY; RING];
    let insert = |p: usize, heads: &mut [u32], prev: &mut [u32]| {
        if p + 3 <= data.len() {
            let h = hash3(&data[p..]);
            prev[p % RING] = heads[h];
            heads[h] = p as u32;
        }
    };
    let mut pos = 0;
    let mut report = 0;
    let mut code_at = 0;
    let mut bit = 8;
    while pos < data.len() {
        if pos >= report {
            if !progress(pos as u64, total) {
                return Err(ArchiveError::Cancelled);
            }
            report = pos + REPORT;
        }
        if bit == 8 {
            code_at = out.len();
            out.push(0);
            bit = 0;
        }
        let (mut best, mut from) = (0, 0);
        if pos + 3 <= data.len() {
            // a reference never crosses the next report, so reports come at most a MiB apart
            let most = MAX_LEN.min(data.len() - pos).min(report - pos);
            let mut cand = heads[hash3(&data[pos..])];
            let mut tries = 0;
            while cand != EMPTY && tries < TRIES {
                let c = cand as usize;
                if c >= pos || pos - c > WINDOW {
                    break;
                }
                let len = data[c..]
                    .iter()
                    .zip(&data[pos..pos + most])
                    .take_while(|(a, b)| a == b)
                    .count();
                if len > best {
                    (best, from) = (len, c);
                    if len == most {
                        break;
                    }
                }
                let up = prev[c % RING];
                if up == EMPTY || up as usize >= c {
                    break;
                }
                cand = up;
                tries += 1;
            }
        }
        if best >= 3 {
            let d = pos - from - 1;
            if best >= 0x12 {
                out.extend([(d >> 8) as u8, d as u8, (best - 0x12) as u8]);
            } else {
                out.extend([((best - 2) << 4 | d >> 8) as u8, d as u8]);
            }
            for p in pos..pos + best {
                insert(p, &mut heads, &mut prev);
            }
            pos += best;
        } else {
            out[code_at] |= 0x80 >> bit;
            out.push(data[pos]);
            insert(pos, &mut heads, &mut prev);
            pos += 1;
        }
        bit += 1;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wrap::{self, Wrap};
    use std::cell::RefCell;

    fn noise(n: usize, seed: u32) -> Vec<u8> {
        let mut x = seed.wrapping_mul(2_654_435_761).max(1);
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect()
    }

    fn header(size: u32) -> Vec<u8> {
        let mut b = b"Yaz0".to_vec();
        b.extend(size.to_be_bytes());
        b.extend([0; 8]);
        b
    }

    #[test]
    fn yaz0_round_trip() {
        let text: Vec<u8> = (0..70_000u32).map(|i| (i * 7 % 13) as u8).collect();
        let mut mixed = noise(9000, 3);
        mixed.extend(vec![0xAB; 5000]);
        mixed.extend(noise(3000, 4));
        mixed.extend_from_within(100..4000);
        for data in [
            b"a".to_vec(),
            b"abcabcabcabcabcabcabc".to_vec(),
            noise(5000, 1),
            vec![0; 100_000],
            text,
            mixed,
        ] {
            let packed = compress(&data);
            assert!(is_yaz0(&packed));
            assert_eq!(size(&packed), Some(data.len() as u32));
            assert_eq!(decompress(&packed).unwrap(), data);
        }
        assert!(compress(&[0; 100_000]).len() < 2000, "repeats shrink");

        // a stream made by hand: a literal, a long and a short reference
        let mut b = header(0x23);
        b.extend([0b1000_0000, b'A', 0x00, 0x00, 0x1F - 0x12, 0x10, 0x00]);
        assert_eq!(decompress(&b).unwrap(), vec![b'A'; 0x23]);
        assert_eq!(decompress_prefix(&b, 5).unwrap(), vec![b'A'; 5]);

        // through wrap: seen, unpacked, kept when unchanged, its header kept when changed
        let plain = b"SARC and more, and more, and more".to_vec();
        let mut packed = compress(&plain);
        packed[8..16].copy_from_slice(&[0, 0, 0x20, 0, 1, 2, 3, 4]);
        assert_eq!(wrap::detect(&packed), Some(Wrap::Yaz0));
        assert_eq!(wrap::by_type(&packed), Some(Wrap::Yaz0));
        assert_eq!(wrap::plain_len(&packed), Some(plain.len() as u64));
        assert_eq!(
            wrap::unwrap(&packed).unwrap(),
            (Some(Wrap::Yaz0), plain.clone())
        );
        let (w, p) = wrap::head(&packed[..24], packed.len(), 4).unwrap();
        assert_eq!((w, p.as_slice()), (Wrap::Yaz0, b"SARC".as_slice()));
        assert_eq!(
            wrap::rewrap(Some(Wrap::Yaz0), &packed, plain.clone()).unwrap(),
            packed
        );
        let new = wrap::again(&packed, b"new new new new".to_vec()).unwrap();
        assert_eq!(&new[8..16], &packed[8..16]);
        assert_eq!(wrap::unwrap(&new).unwrap().1, b"new new new new");
        assert!(wrap::pack(Wrap::Yaz0, Vec::new()).unwrap().is_empty());
    }

    #[test]
    fn yaz0_hostile_size_bounded() {
        let mut huge = header(u32::MAX);
        huge.extend([0xFF; 9]);
        let mut big = header(60 << 20);
        big.extend([0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let mut early = header(10);
        early.extend([0x7F, 0x00, 0x00]);
        for b in [&huge, &big, &early] {
            let mut out = Vec::new();
            assert!(run(b, usize::MAX, &mut out).is_err());
            assert!(out.capacity() < 4096, "{} reserved", out.capacity());
        }
        assert_eq!(wrap::plain_len(&huge), Some(u64::from(u32::MAX)));
        assert!(!is_yaz0(&header(0)), "a size of 0");
        assert!(!is_yaz0(b"Yaz0\0\0\0\x01"), "a cut header");
        assert_eq!(wrap::detect(&header(0)), None);
        // nothing past the cap is packed
        let over = vec![0u8; (64 << 20) + 1];
        assert!(matches!(
            compress_with(&over, &no_progress),
            Err(ArchiveError::Format { .. })
        ));
    }

    #[test]
    fn yaz0_cancel_stops() {
        let data = noise(5 << 19, 9);
        let seen = RefCell::new(Vec::new());
        let note = |done: u64, total: u64| {
            seen.borrow_mut().push((done, total));
            true
        };
        let packed = compress_with(&data, &note).unwrap();
        assert_eq!(decompress(&packed).unwrap(), data);
        let seen = seen.into_inner();
        assert!(seen.iter().all(|&(_, total)| total == data.len() as u64));
        let mut last = 0;
        for &(done, _) in &seen {
            assert!(done >= last && done - last <= 1 << 20, "{last} then {done}");
            last = done;
        }
        assert!(data.len() as u64 - last <= 1 << 20);

        let calls = RefCell::new(0);
        let stop = |done: u64, _: u64| {
            *calls.borrow_mut() += 1;
            done < 1 << 20
        };
        assert!(matches!(
            compress_with(&data, &stop),
            Err(ArchiveError::Cancelled)
        ));
        assert!(*calls.borrow() >= 2);
        // pack_with reports the start once
        let seen = RefCell::new(Vec::new());
        let note = |done: u64, total: u64| {
            seen.borrow_mut().push((done, total));
            true
        };
        wrap::pack_with(Wrap::Yaz0, data.clone(), &note).unwrap();
        let seen = seen.into_inner();
        let starts = seen.iter().filter(|&&(done, _)| done == 0).count();
        assert_eq!(starts, 1, "{seen:?}");
        let end = data.len() as u64;
        assert_eq!(seen.last(), Some(&(end, end)));
        assert!(matches!(
            wrap::pack_with(Wrap::Yaz0, data, &stop),
            Err(ArchiveError::Cancelled)
        ));
    }

    #[test]
    fn yaz0_every_prefix() {
        let data: Vec<u8> = (0..600u32).map(|i| (i * 7 % 13) as u8).collect();
        let packed = compress(&data);
        for cut in 0..packed.len() {
            let part = &packed[..cut];
            assert!(decompress(part).is_err(), "cut {cut}");
            let _ = is_yaz0(part);
            let _ = wrap::detect(part);
            if let Ok(p) = decompress_prefix(part, 50) {
                assert_eq!(p, data[..p.len()]);
            }
        }
        assert_eq!(decompress_prefix(&packed, 50).unwrap(), data[..50]);
    }
}
