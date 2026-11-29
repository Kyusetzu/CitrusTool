//! BLZ ("bottom LZ"), the backward LZ of the 3DS (ExeFS `.code`, and members and whole files of
//! some games' archives). A packed file of `N` bytes is laid out from the start as:
//!
//! - `[0, P)`: a raw prefix, the plain file's first `P` bytes as they are;
//! - `[P, N - H)`: the LZ stream, read backwards from its end. A flag byte gives eight tokens,
//!   most significant bit first; a set bit is a copy of two bytes (the lower one first, as a u16:
//!   length − 3 in the top 4 bits, distance − 3 below, so 3 to 18 bytes from 3 to 0x1002 bytes
//!   further on), a clear one a literal byte;
//! - `[N - H, N - 8)`: 0xFF padding (H is 8 to 11, so `N` is a multiple of 4);
//! - an 8-byte footer: a u32 of `N − P` in 24 bits and `H` in the top byte, then a u32 delta, the
//!   plain length minus `N`.
//!
//! Decoding runs from the end towards `P`, writing the plain file from its end; the console does
//! it in place, in one buffer of the plain length, so a write never lands on a byte not yet read.
//! There is no magic: a file is BLZ by its footer and a stream that ends exactly at `P`.

use thiserror::Error;

use crate::ArchiveError;
use crate::wrap::{Progress, no_progress};

/// Bytes that are not BLZ, or BLZ that is broken.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("BLZ: {0}")]
pub struct BlzError(pub &'static str);

/// The largest plain size this reads or writes (as for the other codecs).
pub const MAX: usize = 64 << 20;
/// The footer's length.
const FOOTER: usize = 8;
/// The longest header (footer and padding) and the most last bytes [`footer`] needs.
pub const TAIL: usize = 11;
/// The most plain bytes one stored stream byte can make: a flag byte and eight copies of 18
/// bytes make 144 from 17, and fewer copies make less per byte.
const MAX_RATIO: usize = 9;
/// The shortest and longest copy, and the nearest and farthest it reaches.
const MIN_LEN: usize = 3;
const MAX_LEN: usize = 18;
const MIN_DIST: usize = 3;
const MAX_DIST: usize = 0x1002;
/// The largest `N − P` the footer's 24 bits hold.
const MAX_REGION: usize = 0xFF_FFFF;
/// How many earlier places the encoder tries per byte.
const TRIES: usize = 64;
/// How often the encoder reports, in input bytes.
const REPORT: usize = 1 << 20;

/// What the footer of a BLZ file says, checked against the file's length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Footer {
    /// The raw prefix's length (P).
    pub prefix: usize,
    /// Where the stream ends (`N − H`).
    pub stream_end: usize,
    /// The plain length (`N` + delta).
    pub plain_len: usize,
}

/// The footer of a file of `len` bytes whose last bytes are `tail` (at least [`TAIL`] of them, or
/// the whole file when it is shorter), when it is one BLZ can have: a length that is a multiple
/// of 4 (the header pads to it; every BLZ file and member in the samples is), a header of 8 to 11
/// bytes padded with 0xFF, a stream region inside the file, a plain length above `len`, at most
/// [`MAX`] and at most [`MAX_RATIO`] bytes per stream byte. Nothing is decoded.
pub fn footer(tail: &[u8], len: u64) -> Option<Footer> {
    let n = usize::try_from(len).ok()?;
    let t = tail.len();
    if n < FOOTER || n % 4 != 0 || t < n.min(TAIL) || t > n {
        return None;
    }
    let w0 = u32::from_le_bytes(tail[t - 8..t - 4].try_into().ok()?);
    let delta = u32::from_le_bytes(tail[t - 4..].try_into().ok()?);
    let header = (w0 >> 24) as usize;
    let region = (w0 & 0x00FF_FFFF) as usize;
    if !(FOOTER..=TAIL).contains(&header) || region > n || region < header || delta == 0 {
        return None;
    }
    if !tail[t - header..t - FOOTER].iter().all(|&c| c == 0xFF) {
        return None;
    }
    let prefix = n - region;
    let plain_len = n.checked_add(delta as usize).filter(|&p| p <= MAX)?;
    let stream = region - header;
    (plain_len - prefix <= stream.saturating_mul(MAX_RATIO)).then_some(Footer {
        prefix,
        stream_end: n - header,
        plain_len,
    })
}

/// The footer of `b`, a whole file, as [`footer`] reads it.
pub fn footer_of(b: &[u8]) -> Option<Footer> {
    footer(&b[b.len().saturating_sub(TAIL)..], b.len() as u64)
}

/// Whether the whole of `b` is BLZ: a sound [`footer`] and a stream that ends exactly at the raw
/// prefix, every copy inside what is already written.
pub fn is_blz(b: &[u8]) -> bool {
    validate(b).is_ok()
}

/// Walks the stream of `b` without writing anything: the plain length when it is whole BLZ.
pub fn validate(b: &[u8]) -> Result<usize, BlzError> {
    let f = footer_of(b).ok_or(BlzError("no BLZ footer"))?;
    run(b, f, None)?;
    Ok(f.plain_len)
}

/// The plain bytes of `b`, a whole BLZ file: the stream is walked first (positions only), so a
/// broken one allocates nothing for the size its footer claims.
pub fn decompress(b: &[u8]) -> Result<Vec<u8>, BlzError> {
    let f = footer_of(b).ok_or(BlzError("no BLZ footer"))?;
    run(b, f, None)?;
    let mut out = vec![0u8; f.plain_len];
    out[..f.prefix].copy_from_slice(&b[..f.prefix]);
    run(b, f, Some(&mut out))?;
    Ok(out)
}

/// [`decompress`] in one walk of the stream: the plain bytes of `b` when it is whole BLZ (as
/// [`validate`] checks it, with the same errors), its plain length allocated first. The footer
/// bounds that to [`MAX`] and to [`MAX_RATIO`] bytes per stream byte; a caller that must not
/// allocate even that for a broken stream uses [`decompress`].
pub fn decompress_checked(b: &[u8]) -> Result<Vec<u8>, BlzError> {
    let f = footer_of(b).ok_or(BlzError("no BLZ footer"))?;
    let mut out = vec![0u8; f.plain_len];
    out[..f.prefix].copy_from_slice(&b[..f.prefix]);
    run(b, f, Some(&mut out))?;
    Ok(out)
}

/// The first `limit` plain bytes of `b` (all of them when there are fewer), the stream checked in
/// one walk. BLZ is read from the end, so `b` must be the whole file; a prefix within the raw part
/// is had without writing the rest.
pub fn decompress_prefix(b: &[u8], limit: usize) -> Result<Vec<u8>, BlzError> {
    let f = footer_of(b).ok_or(BlzError("no BLZ footer"))?;
    if limit <= f.prefix {
        run(b, f, None)?;
        return Ok(b[..limit].to_vec());
    }
    let mut out = decompress(b)?;
    out.truncate(limit);
    Ok(out)
}

/// The stream of `b` from its end to the raw prefix, as `f` places it; into `out` (the plain
/// length, its prefix filled) when given, else only walked.
fn run(b: &[u8], f: Footer, mut out: Option<&mut [u8]>) -> Result<(), BlzError> {
    crate::wrap::note_decode(b.len(), b.len());
    let p = f.prefix;
    let mut index = f.stream_end;
    let mut o = f.plain_len;
    while index > p {
        index -= 1;
        let mut flags = b[index];
        if index == p {
            return Err(BlzError("a flag byte ends the stream"));
        }
        for _ in 0..8 {
            if index <= p {
                break;
            }
            if flags & 0x80 != 0 {
                if index < p + 2 {
                    return Err(BlzError("a copy is cut off"));
                }
                index -= 2;
                let v = usize::from(b[index]) | usize::from(b[index + 1]) << 8;
                let (len, dist) = ((v >> 12) + MIN_LEN, (v & 0xFFF) + MIN_DIST);
                if o < p + len {
                    return Err(BlzError("a copy runs into the raw prefix"));
                }
                if o - 1 + dist >= f.plain_len {
                    return Err(BlzError("a copy reaches past the end"));
                }
                if let Some(out) = out.as_deref_mut() {
                    for _ in 0..len {
                        o -= 1;
                        out[o] = out[o + dist];
                    }
                } else {
                    o -= len;
                }
            } else {
                if o <= p {
                    return Err(BlzError("a literal runs into the raw prefix"));
                }
                index -= 1;
                o -= 1;
                if let Some(out) = out.as_deref_mut() {
                    out[o] = b[index];
                }
            }
            flags <<= 1;
        }
    }
    if o != p {
        return Err(BlzError("the stream does not make the plain length"));
    }
    Ok(())
}

/// `data` packed as BLZ, or None when BLZ cannot make it smaller (its delta is unsigned), the
/// stream would not fit the footer's 24 bits or `data` is larger than [`MAX`]. See
/// [`compress_with`].
pub fn compress(data: &[u8]) -> Option<Vec<u8>> {
    // never cancelled: the only error is the size
    compress_with(data, &no_progress).ok().flatten()
}

/// [`compress`] reporting the input bytes done to `progress` at least every MiB; false from it
/// stops with [`ArchiveError::Cancelled`]. More than the 64 MiB [`decompress`] reads is refused.
///
/// As the reference tools do: greedy LZ over hash chains on the reversed data, then the raw
/// prefix chosen where the stream so far plus the bytes left raw is smallest. That keeps an
/// incompressible start raw, and it is what makes the in-place decode safe: from any point of the
/// decode on, the plain bytes still to write are at least the stream bytes still to read.
pub fn compress_with(data: &[u8], progress: Progress) -> Result<Option<Vec<u8>>, ArchiveError> {
    if data.len() > MAX {
        return Err(ArchiveError::format(
            "BLZ",
            "more than 64 MiB cannot be packed to read back",
        ));
    }
    let total = data.len() as u64;
    if !progress(0, total) {
        return Err(ArchiveError::Cancelled);
    }
    let n = data.len();
    let r: Vec<u8> = data.iter().rev().copied().collect();
    const EMPTY: u32 = u32::MAX;
    let mut heads = vec![EMPTY; 1 << 15];
    let mut prev = vec![EMPTY; n];
    let hash = |i: usize| -> usize {
        let v = u32::from(r[i]) << 16 | u32::from(r[i + 1]) << 8 | u32::from(r[i + 2]);
        (v.wrapping_mul(2_654_435_761) >> 17) as usize
    };
    let insert = |i: usize, heads: &mut [u32], prev: &mut [u32]| {
        if i + 2 < n {
            let h = hash(i);
            prev[i] = heads[h];
            heads[h] = i as u32;
        }
    };
    // the tokens in decode order; the best cut: stream bytes, raw bytes left
    let mut packed = Vec::with_capacity(n / 2 + 16);
    let mut best = (0usize, n);
    let mut flag_at = 0;
    let mut bit = 8;
    let mut i = 0;
    let mut reported = 0;
    while i < n {
        if i - reported >= REPORT {
            if !progress(i as u64, total) {
                return Err(ArchiveError::Cancelled);
            }
            reported = i;
        }
        if bit == 8 {
            flag_at = packed.len();
            packed.push(0);
            bit = 0;
        }
        let mut found = (0usize, 0usize);
        if i + 2 < n {
            let limit = (n - i).min(MAX_LEN);
            let mut cand = heads[hash(i)];
            let mut tries = 0;
            while cand != EMPTY && tries < TRIES {
                let c = cand as usize;
                if i - c > MAX_DIST {
                    break;
                }
                if i - c >= MIN_DIST {
                    let mut len = 0;
                    while len < limit && r[c + len] == r[i + len] {
                        len += 1;
                    }
                    if len > found.0 {
                        found = (len, i - c);
                        if len == limit {
                            break;
                        }
                    }
                }
                cand = prev[c];
                tries += 1;
            }
        }
        let (len, dist) = found;
        if len >= MIN_LEN {
            packed[flag_at] |= 0x80 >> bit;
            let v = (len - MIN_LEN) << 12 | (dist - MIN_DIST);
            // read backwards: the high byte sits above the low one
            packed.push((v >> 8) as u8);
            packed.push(v as u8);
            for k in i..i + len {
                insert(k, &mut heads, &mut prev);
            }
            i += len;
        } else {
            packed.push(r[i]);
            insert(i, &mut heads, &mut prev);
            i += 1;
        }
        bit += 1;
        let raw = n - i;
        if packed.len() + raw < best.0 + best.1 && packed.len() + TAIL <= MAX_REGION {
            best = (packed.len(), raw);
        }
    }
    let (stream, prefix) = best;
    let header = FOOTER + (4 - (prefix + stream) % 4) % 4;
    let stored = prefix + stream + header;
    if stream == 0 || stored >= n {
        return Ok(None);
    }
    let mut out = Vec::with_capacity(stored);
    out.extend(&data[..prefix]);
    out.extend(packed[..stream].iter().rev());
    out.resize(stored - FOOTER, 0xFF);
    out.extend(((stream + header) as u32 | (header as u32) << 24).to_le_bytes());
    out.extend(((n - stored) as u32).to_le_bytes());
    if !progress(total, total) {
        return Err(ArchiveError::Cancelled);
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::testing;
    use crate::wrap::{self, Wrap};
    use crate::{container, members};

    /// The hand-built stream of `citrus-core`'s tests: "XY" raw, then three literals and a copy of
    /// 18 bytes at distance 3 make "ABC" seven times.
    const VECTOR: [u8; 16] = [
        b'X', b'Y', 0x00, 0xF0, b'A', b'B', b'C', 0x10, 0x0E, 0x00, 0x00, 0x08, 0x07, 0x00, 0x00,
        0x00,
    ];

    fn noise(n: usize, seed: u32) -> Vec<u8> {
        let mut x = seed.max(1);
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect()
    }

    /// `body` as a stream with no raw prefix and a header of 8, its delta what the stream makes
    /// (copies unchecked): random streams that pass the footer and end where they should.
    fn fit(body: &[u8]) -> Option<Vec<u8>> {
        let (mut index, mut made) = (body.len(), 0usize);
        while index > 0 {
            index -= 1;
            let mut flags = body[index];
            for _ in 0..8 {
                if index == 0 {
                    break;
                }
                if flags & 0x80 != 0 {
                    index = index.checked_sub(2)?;
                    made += (usize::from(body[index + 1]) >> 4) + 3;
                } else {
                    index -= 1;
                    made += 1;
                }
                flags <<= 1;
            }
        }
        let delta = made.checked_sub(body.len() + 8).filter(|&d| d > 0)?;
        let mut b = body.to_vec();
        b.extend(((body.len() + 8) as u32 | 8 << 24).to_le_bytes());
        b.extend((delta as u32).to_le_bytes());
        Some(b)
    }

    /// A random stream of `groups` flag groups whose copies reach only what is written, with no
    /// raw prefix and its footer; None when it makes no more than it stores.
    fn random_stream(seed: u32, groups: usize) -> Option<Vec<u8>> {
        let r = noise(groups * 25, seed);
        let mut r = r.iter().copied();
        let mut next = || r.next().unwrap_or(0) as usize;
        let (mut dec, mut made) = (Vec::new(), 0usize);
        for _ in 0..groups {
            let at = dec.len();
            dec.extend([0u8]); // the flag byte, its bits set below
            for bit in 0..8 {
                if made >= MIN_DIST && next() % 2 == 1 {
                    let dist = MIN_DIST + next() * 17 % (made.min(MAX_DIST) - MIN_DIST + 1);
                    let len = MIN_LEN + next() % 16;
                    let v = (len - MIN_LEN) << 12 | (dist - MIN_DIST);
                    dec[at] |= 0x80 >> bit;
                    dec.extend([(v >> 8) as u8, v as u8]);
                    made += len;
                } else {
                    dec.push(next() as u8);
                    made += 1;
                }
            }
        }
        let header = 8 + (4 - (dec.len() + 8) % 4) % 4;
        let n = dec.len() + header;
        let delta = made.checked_sub(n).filter(|&d| d > 0)?;
        let mut b: Vec<u8> = dec.into_iter().rev().collect();
        b.resize(n - 8, 0xFF);
        b.extend((n as u32 | (header as u32) << 24).to_le_bytes());
        b.extend((delta as u32).to_le_bytes());
        Some(b)
    }

    fn samples() -> Vec<Vec<u8>> {
        let text = b"darc and a first archive, and more, and more of it again ".repeat(40);
        let mut ramp: Vec<u8> = (0..0x3000u32).map(|i| (i / 7) as u8).collect();
        ramp.extend(noise(300, 9));
        vec![
            b"ABCABCABCABCABCABCABCABCABC".to_vec(),
            text,
            vec![0; 5000],
            vec![0xFF; 70_000],
            [noise(2000, 3), b"abc".repeat(2000)].concat(),
            [b"abc".repeat(2000), noise(2000, 4)].concat(),
            ramp,
            (0..200_000u32)
                .map(|i| (i % 251) as u8 ^ (i / 4096) as u8)
                .collect(),
        ]
    }

    /// The console's decode: `b` at the start of one buffer of the plain length, read and written
    /// in it; None when a write would land on a stream byte not yet read.
    fn in_place(b: &[u8]) -> Option<Vec<u8>> {
        let f = footer_of(b)?;
        let mut buf = vec![0u8; f.plain_len];
        buf[..b.len()].copy_from_slice(b);
        let (p, mut index, mut o) = (f.prefix, f.stream_end, f.plain_len);
        while index > p {
            index -= 1;
            let mut flags = buf[index];
            for _ in 0..8 {
                if index <= p {
                    break;
                }
                if flags & 0x80 != 0 {
                    index -= 2;
                    let v = usize::from(buf[index]) | usize::from(buf[index + 1]) << 8;
                    let (len, dist) = ((v >> 12) + 3, (v & 0xFFF) + 3);
                    for _ in 0..len {
                        o -= 1;
                        if o < index {
                            return None;
                        }
                        buf[o] = buf[o + dist];
                    }
                } else {
                    index -= 1;
                    o -= 1;
                    if o < index {
                        return None;
                    }
                    buf[o] = buf[index];
                }
                flags <<= 1;
            }
        }
        Some(buf)
    }

    #[test]
    fn blz_round_trip() {
        for plain in samples() {
            let packed = compress(&plain).expect("compressible");
            assert_eq!(packed.len() % 4, 0);
            assert!(packed.len() < plain.len());
            assert_eq!(wrap::detect(&packed), Some(Wrap::Blz));
            assert_eq!(validate(&packed), Ok(plain.len()));
            assert_eq!(
                wrap::unpacked_len(Wrap::Blz, &packed),
                Some(plain.len() as u64)
            );
            assert_eq!(decompress(&packed).unwrap(), plain);
            assert_eq!(in_place(&packed).as_deref(), Some(&plain[..]), "in place");
            assert_eq!(wrap::unpack(Wrap::Blz, &packed).unwrap(), plain);
        }
        // an incompressible start stays raw, as the reference tools leave it
        let mixed = [noise(2000, 3), b"abc".repeat(2000)].concat();
        let packed = compress(&mixed).unwrap();
        let f = footer_of(&packed).unwrap();
        assert!(f.prefix >= 1900, "raw prefix {}", f.prefix);
        assert_eq!(packed[..f.prefix], mixed[..f.prefix]);
        // nothing to gain: no BLZ form, and pack stores the plain bytes
        for raw in [noise(4096, 5), b"ab".to_vec(), b"abcabcabc".to_vec()] {
            assert_eq!(compress(&raw), None);
            assert_eq!(wrap::pack(Wrap::Blz, raw.clone()).unwrap(), raw);
            assert!(wrap::stored_unpacked(Some(Wrap::Blz), &raw));
            assert!(!wrap::stored_unpacked(Some(Wrap::Lz11), &raw));
        }
        assert!(wrap::pack(Wrap::Blz, Vec::new()).unwrap().is_empty());
        assert_eq!(Wrap::Blz.name(), "BLZ");
        // progress and cancel
        let big = vec![7u8; 3 << 20];
        let calls = std::cell::Cell::new(0);
        let note = |_: u64, _: u64| {
            calls.set(calls.get() + 1);
            true
        };
        wrap::pack_with(Wrap::Blz, big.clone(), &note).unwrap();
        assert!(calls.get() >= 4, "{} reports", calls.get());
        let stop = |_: u64, _: u64| false;
        assert!(matches!(
            wrap::pack_with(Wrap::Blz, big, &stop),
            Err(ArchiveError::Cancelled)
        ));
    }

    #[test]
    fn blz_hand_built_stream() {
        assert_eq!(
            footer_of(&VECTOR),
            Some(Footer {
                prefix: 2,
                stream_end: 8,
                plain_len: 23
            })
        );
        let plain = [b"XY".as_slice(), &b"ABC".repeat(7)].concat();
        assert_eq!(decompress(&VECTOR).unwrap(), plain);
        assert_eq!(in_place(&VECTOR).unwrap(), plain);
        assert_eq!(wrap::detect(&VECTOR), Some(Wrap::Blz));
        assert_eq!(decompress_prefix(&VECTOR, 1).unwrap(), b"X");
        assert_eq!(decompress_prefix(&VECTOR, 4).unwrap(), b"XYAB");
        assert_eq!(decompress_prefix(&VECTOR, 100).unwrap(), plain);
        // "XYZ" raw, then over two flag bytes eight literals and two copies of 18 at distance 3,
        // three bytes of 0xFF padding (a header of 11)
        let mut b = b"XYZ".to_vec();
        b.extend([0x00, 0xF0, 0x00, 0xF0]); // two copies, v = 0xF000 each, low byte first
        b.push(0xC0); // second flag: two copies
        b.extend(b"abcdefgh"); // literals, read from "h" down
        b.push(0x00); // first flag: eight literals
        b.extend([0xFF; 3]);
        b.extend(((14u32 + 11) | (11 << 24)).to_le_bytes());
        let want = [b"XYZ".as_slice(), &b"abc".repeat(12), b"abcdefgh"].concat();
        b.extend(((want.len() - b.len() - 4) as u32).to_le_bytes());
        assert_eq!(b.len() % 4, 0);
        assert_eq!(decompress(&b).unwrap(), want);
        assert_eq!(in_place(&b).unwrap(), want);
        assert_eq!(footer_of(&b).unwrap().prefix, 3);
    }

    #[test]
    fn blz_hostile_footer_bounded() {
        let foot = |body: &[u8], region: u32, header: u32, delta: u32| {
            let mut b = body.to_vec();
            b.extend((region | header << 24).to_le_bytes());
            b.extend(delta.to_le_bytes());
            b
        };
        let broken: Vec<(&str, Vec<u8>)> = vec![
            ("60 MiB from 16 bytes", foot(&[0; 8], 16, 8, 60 << 20)),
            ("past 64 MiB", foot(&[0; 8], 16, 8, 0x7FFF_FFF0)),
            ("4 GiB", foot(&[0; 8], 16, 8, u32::MAX)),
            ("header of 12", foot(&[0xFF; 8], 16, 12, 4)),
            ("header of 7", foot(&[0; 8], 16, 7, 4)),
            ("region past the file", foot(&[0; 8], 17, 8, 4)),
            ("region inside the header", foot(&[0; 8], 7, 8, 4)),
            ("delta 0", foot(&VECTOR[..8], 14, 8, 0)),
            (
                "padding not 0xFF",
                foot(&[0, 0, 0, 0, 0, 0, 0x10, 1], 12, 9, 4),
            ),
            ("a copy first", foot(&[0x00, 0x00, 0x80, 0xFF], 12, 9, 3)),
            (
                "a flag ends the stream",
                foot(&[b'a', 0x00, 0xFF, 0xFF, 0xFF], 12, 11, 1),
            ),
            ("one byte too many", {
                let mut v = VECTOR;
                v[12] = 8;
                v.to_vec()
            }),
            ("too far", {
                let mut v = VECTOR;
                v[2] = 0x10;
                v.to_vec()
            }),
            ("short", VECTOR[..7].to_vec()),
            (
                "length not a multiple of 4",
                [b"Z".as_slice(), &VECTOR].concat(),
            ),
        ];
        for (why, b) in broken {
            assert!(validate(&b).is_err(), "{why}");
            assert!(decompress(&b).is_err(), "{why}");
            assert_eq!(wrap::detect(&b), None, "{why}");
        }
        // the stated size is the footer's, refused before anything is decoded
        for b in [
            foot(&[0; 8], 16, 8, 60 << 20),
            foot(&[0; 8], 16, 8, u32::MAX),
        ] {
            assert_eq!(wrap::unpacked_len(Wrap::Blz, &b), None);
        }
        // a footer is read from the last bytes and the length alone
        let tail = &VECTOR[VECTOR.len() - TAIL..];
        assert!(footer(tail, 16).is_some());
        assert_eq!(footer(&tail[1..], 16), None, "too few last bytes");
        assert_eq!(wrap::by_footer(tail, 16), Some(Wrap::Blz));
        assert_eq!(wrap::by_footer(tail, 1 << 30), None, "region past the file");
    }

    #[test]
    fn blz_every_prefix() {
        let plain = b"SARC and a member, and more, and more, and the rest ".repeat(30);
        let packed = compress(&plain).unwrap();
        for k in 0..packed.len() {
            let cut = &packed[..k];
            assert!(decompress(cut).is_err(), "cut {k}");
            assert_ne!(wrap::detect(cut), Some(Wrap::Blz), "cut {k}");
            let _ = wrap::head(cut, cut.len(), 4);
        }
        // and every byte changed: no panic, and what is accepted makes the plain length
        for k in 0..packed.len() {
            for flip in [0x01u8, 0x80, 0xFF] {
                let mut b = packed.clone();
                b[k] ^= flip;
                if let Ok(out) = decompress(&b) {
                    assert_eq!(Ok(out.len()), validate(&b));
                }
            }
        }
    }

    #[test]
    fn blz_random_buffers_no_false_positive() {
        let mut seed = 1u32;
        let mut seen = 0;
        for k in 0..100_000usize {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let b = noise(1 + k % 2048, seed);
            seen += usize::from(wrap::detect(&b) == Some(Wrap::Blz));
        }
        assert_eq!(seen, 0, "random buffers taken for BLZ");
        // random streams under a sound footer: no panic, and what is accepted is consistent
        for k in 0..20_000usize {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let Some(b) = fit(&noise(8 + k % 500, seed)) else {
                continue;
            };
            if let Ok(out) = decompress(&b) {
                assert_eq!(Ok(out.len()), validate(&b));
            }
        }
        // a one-member raw OBT (weak: an OBT only with a hint) ending in a BLZ member stays a file
        let member = compress(&b"inner inner inner inner inner".repeat(8)).unwrap();
        let obt = testing::obt_bytes(&[(0, &member)]);
        assert!(is_blz(&obt), "the test needs an OBT that ends in BLZ");
        assert!(container::detect(&obt, obt.len() as u64).is_none(), "weak");
        assert_eq!(wrap::detect(&obt), None);
        // a container whose last member is a BLZ stream ending the file is the container
        let member = compress(&b"inner inner inner inner inner".repeat(8)).unwrap();
        let darc = testing::darc_bytes(&[("a.bin", b"first".to_vec()), ("b.bin", member)]);
        assert!(is_blz(&darc), "the test needs a file that ends in BLZ");
        assert!(container::detect(&darc, darc.len() as u64).is_some());
        assert_eq!(wrap::detect(&darc), None);
    }

    #[test]
    fn blz_large_file_is_probed_whole() {
        // compressible first, so the DARC header goes into the stream (as in real `.arz` files)
        let mut big = b"head head head head ".repeat(20_000);
        big.extend(noise(2_600_000, 11));
        let darc = testing::darc_bytes(&[("big.bin", big)]);
        let arz = compress(&darc).unwrap();
        assert!(arz.len() > 2 << 20, "the test needs more than 2 MiB");
        let (dir, file) = project("big.arz", &arz);
        let path = dir.path().join(&file);
        let mut f = std::fs::File::open(&path).unwrap();
        let head = wrap::read_head(&mut f, 0x40, arz.len(), None).unwrap();
        assert_eq!(head.len(), arz.len(), "read whole");
        assert!(members::may_walk(&path));
    }

    #[test]
    fn blz_container_with_its_header_raw_is_blz() {
        // an incompressible member first: the encoder keeps the start raw, the DARC header too
        let mut first = noise(300_000, 13);
        first.truncate(300_000);
        let darc = testing::darc_bytes(&[
            ("noise.bin", first.clone()),
            ("text.bin", b"text text text text ".repeat(20_000)),
        ]);
        let arz = compress(&darc).unwrap();
        assert!(crate::darc::is_darc(&arz), "the test needs the header raw");
        let len = arz.len() as u64;
        let tail = &arz[arz.len() - TAIL..];
        assert_eq!(container::detect_file(&arz, len, None, None, tail), None);
        assert_eq!(
            container::detect_file(
                &darc,
                darc.len() as u64,
                None,
                None,
                &darc[darc.len() - TAIL..]
            ),
            Some(container::Kind::Darc)
        );
        assert_eq!(wrap::detect(&arz), Some(Wrap::Blz));
        let (dir, file) = project("noise.arz", &arz);
        let root = dir.path();
        let path = root.join(&file);
        let mut f = std::fs::File::open(&path).unwrap();
        assert_eq!(
            wrap::read_head(&mut f, 0x40, arz.len(), None)
                .unwrap()
                .len(),
            arz.len(),
            "whole"
        );
        assert!(members::may_walk(&path));
        let (kind, listed) = members::list(root, &file).unwrap();
        assert_eq!((kind, listed.len()), (container::Kind::Darc, 2));
        assert_eq!(
            members::read(root, &format!("{file}::noise.bin")).unwrap(),
            first
        );
        assert_eq!(crate::members::top_plain(&file, arz.clone()).unwrap(), darc);
        // a write of an incompressible member: packed again, and it lists and reads back
        let other = noise(200_000, 17);
        members::write(root, &format!("{file}::text.bin"), &other).unwrap();
        let now = std::fs::read(&path).unwrap();
        assert_eq!(wrap::detect(&now), Some(Wrap::Blz));
        let (kind, listed) = members::list(root, &file).unwrap();
        assert_eq!((kind, listed.len()), (container::Kind::Darc, 2));
        assert_eq!(
            members::read(root, &format!("{file}::text.bin")).unwrap(),
            other
        );
        assert_eq!(
            members::read(root, &format!("{file}::noise.bin")).unwrap(),
            first
        );
    }

    /// A reader that counts the bytes read from it.
    struct Counted<'a>(std::io::Cursor<&'a [u8]>, u64);

    impl std::io::Read for Counted<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.0.read(buf)?;
            self.1 += n as u64;
            Ok(n)
        }
    }

    impl std::io::Seek for Counted<'_> {
        fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
            self.0.seek(to)
        }
    }

    #[test]
    fn blz_probe_skips_a_container_that_ends_in_blz() {
        let member = compress(&b"inner inner inner inner inner".repeat(40)).unwrap();
        let darc = testing::darc_bytes(&[("a.bin", noise(70_000, 5)), ("b.bin", member)]);
        assert!(is_blz(&darc), "the test needs a file that ends in BLZ");
        assert!(darc.len() > 64 << 10);
        let mut r = Counted(std::io::Cursor::new(&darc), 0);
        let head = wrap::read_head(&mut r, 0x40, darc.len(), None).unwrap();
        assert_eq!(head.len(), 0x40, "the base head alone");
        assert_eq!(r.1, 0x40, "nothing more read");
        let len = darc.len() as u64;
        assert!(!wrap::may_read_whole(&darc[..0x10000], len, Some("a.arc")));
        // a Yaz0 header and a plain CGFX by its header are no BLZ either; an LZ11 start may be
        // BLZ's raw start, so only the whole file tells (as detect reads it)
        let lz = crate::lz11::compress(&b"lz lz lz lz".repeat(30));
        assert!(wrap::may_read_whole(&lz, 1 << 20, None));
        let yaz = crate::yaz0::compress(&b"yz yz yz yz".repeat(30));
        assert!(!wrap::may_read_whole(&yaz, 1 << 20, None));
        let mut cgfx = b"CGFX\xff\xfe\x14\x00".to_vec();
        cgfx.extend([0; 8]);
        cgfx[12..16].copy_from_slice(&(1u32 << 20).to_le_bytes());
        assert!(!wrap::may_read_whole(&cgfx, 1 << 20, None));
        // a BLZ-packed DARC (its header size is not 0x1C) is read whole
        let arz = compress(&testing::darc_bytes(&[("x.bin", b"xx".repeat(3000))])).unwrap();
        assert!(wrap::may_read_whole(
            &arz[..0x40],
            arz.len() as u64,
            Some("x.arz")
        ));
    }

    #[test]
    fn blz_too_large_to_pack_is_stored_plain() {
        let huge = vec![0u8; MAX + 1];
        assert_eq!(compress(&huge), None);
        assert!(compress_with(&huge, &no_progress).is_err());
        assert_eq!(wrap::pack(Wrap::Blz, huge.clone()).unwrap(), huge);
    }

    fn project(name: &str, bytes: &[u8]) -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let file = format!("0000/romfs/{name}");
        let full = dir.path().join(&file);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, bytes).unwrap();
        (dir, file)
    }

    fn sarc_member(root: &Path, file: &str, name: &str) -> Vec<u8> {
        let b = std::fs::read(root.join(file)).unwrap();
        let len = b.len() as u64;
        let listed = container::list(container::Kind::Sarc, &mut std::io::Cursor::new(&b), len);
        let m = listed
            .unwrap()
            .into_iter()
            .find(|m| m.segment == name)
            .unwrap();
        b[m.range.start as usize..m.range.end as usize].to_vec()
    }

    #[test]
    fn blz_member_packed_again() {
        let plain_a = b"a member packed with BLZ, a member packed with BLZ ".repeat(20);
        let packed_a = testing::blz_bytes(&plain_a);
        let sarc = testing::sarc_bytes(
            false,
            0x80,
            &[("a.bin", &packed_a), ("b.bin", b"plain b, untouched")],
        );
        let (dir, file) = project("x.sarc", &sarc);
        let root = dir.path();
        let a = format!("{file}::a.bin");
        assert_eq!(members::read(root, &a).unwrap(), plain_a);
        assert_eq!(
            members::wraps(root, &a).unwrap().last(),
            Some(&Some(Wrap::Blz))
        );
        let new = b"a changed member, a changed member, a changed one ".repeat(12);
        members::write(root, &a, &new).unwrap();
        let stored = sarc_member(root, &file, "a.bin");
        assert_eq!(
            wrap::detect(&stored),
            Some(Wrap::Blz),
            "packed again as BLZ"
        );
        assert_eq!(decompress(&stored).unwrap(), new);
        assert_eq!(sarc_member(root, &file, "b.bin"), b"plain b, untouched");
        members::restore(root, &a).unwrap();
        assert_eq!(std::fs::read(root.join(&file)).unwrap(), sarc);

        // a BLZ-packed DARC as a top file (as `.arz` files are): it lists, reads and writes
        let darc = testing::darc_bytes(&[
            ("one.bin", b"one one one one one one one one".repeat(9)),
            ("two.bin", b"two two two two two two two two".repeat(9)),
        ]);
        let arz = compress(&darc).unwrap();
        assert!(container::detect(&arz, arz.len() as u64).is_none());
        let (dir, file) = project("x.arz", &arz);
        let root = dir.path();
        assert!(members::may_walk(&root.join(&file)));
        let (kind, listed) = members::list(root, &file).unwrap();
        assert_eq!((kind, listed.len()), (container::Kind::Darc, 2));
        let one = format!("{file}::one.bin");
        assert_eq!(
            members::read(root, &one).unwrap(),
            b"one one one one one one one one".repeat(9)
        );
        assert_eq!(
            members::wraps(root, &one).unwrap().first(),
            Some(&Some(Wrap::Blz))
        );
        let top = std::fs::read(root.join(&file)).unwrap();
        assert_eq!(crate::members::top_plain(&file, top).unwrap(), darc);
        members::write(root, &one, b"changed").unwrap();
        let now = std::fs::read(root.join(&file)).unwrap();
        assert_eq!(
            wrap::detect(&now),
            Some(Wrap::Blz),
            "the top file packed again"
        );
        assert_eq!(members::read(root, &one).unwrap(), b"changed");
        assert_eq!(
            members::read(root, &format!("{file}::two.bin")).unwrap(),
            b"two two two two two two two two".repeat(9)
        );
        members::restore(root, &one).unwrap();
        assert_eq!(std::fs::read(root.join(&file)).unwrap(), arz);
    }

    #[test]
    fn blz_matches_core_decoder() {
        use citrus_core::formats::blz::{MAX_CODE, blz_decompress};
        let mut packed: Vec<Vec<u8>> = samples().iter().map(|p| compress(p).unwrap()).collect();
        packed.push(VECTOR.to_vec());
        for b in &packed {
            assert_eq!(blz_decompress(b, MAX_CODE).unwrap(), decompress(b).unwrap());
        }
        // random streams: both read them the same
        let mut accepted = 0;
        for k in 0..5_000u32 {
            let Some(b) = random_stream(k + 1, 1 + k as usize % 40) else {
                continue;
            };
            accepted += 1;
            assert_eq!(
                blz_decompress(&b, MAX_CODE).unwrap(),
                decompress(&b).unwrap()
            );
        }
        assert!(accepted > 1000, "{accepted} streams");
    }
}
