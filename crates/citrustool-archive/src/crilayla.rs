//! CRILAYLA: CRI's LZ wrapper inside CPK members, decoded and packed ([`compress`]).
//!
//! The layout, derived from the Mario & Sonic CPKs (all 111,722 packed members decode by it to
//! exactly their ExtractSize, with the checks below):
//!
//! - `CRILAYLA`, a u32 (little-endian) plain size `u` *not* counting the prefix, a u32 packed
//!   size `c`; the bit stream is the `c` bytes at 0x10, and the last 0x100 bytes of the file are
//!   the first 0x100 plain bytes, stored as they are. The file is exactly `0x10 + c + 0x100`
//!   bytes; the plain file `0x100 + u`.
//! - The stream is read **backwards**: from its last byte towards 0x10, each byte's bits most
//!   significant first. It makes the plain bytes after the prefix **from the end backwards**.
//! - Each token starts with one bit. **0**: a literal, the next 8 bits are the byte. **1**: a
//!   match: 13 bits of distance (`+ 3`, so 3 to 8194), then the length, 3 plus a ladder of fields
//!   of 2, 3, 5 and 8 bits, each added and read on while it is all ones (the 8-bit field repeats
//!   while it is 0xFF). The match copies byte by byte from `distance` bytes further on (towards
//!   the end, already written), so a distance shorter than the length repeats the bytes.
//! - Once `u` bytes are made, what the reader has not reached is zero: the rest of the current
//!   byte and every byte before it (the encoder fills the stream's start with zeros).
//!
//! The decoder is strict: a match that runs past the bytes left to make, reaches past the end,
//! a stream that runs out or one that leaves bits over is refused. A claimed plain size is
//! bounded before anything is allocated: by what the stream can make at most ([`max_plain`]) and
//! by the caller's cap ([`decompress_within`], 64 MiB by default).

use crate::{ArchiveError, members::MAX_MEMBER, wrap};

const WHAT: &str = "CRILAYLA";

/// The magic every stream starts with.
pub const MAGIC: &[u8; 8] = b"CRILAYLA";

/// The header's length: the bit stream starts here.
pub const HEADER: usize = 0x10;

/// The plain bytes stored as they are at the end of the file: the plain file's first bytes.
pub const PREFIX: usize = 0x100;

/// The most plain bytes past the prefix a stream of `packed` bytes can make: a match of 32 bits
/// makes 299 bytes and each further 8 bits at most 255, under 256 bytes per stored byte.
pub fn max_plain(packed: u32) -> u64 {
    u64::from(packed) * 256
}

fn le(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The plain size past the prefix and the packed size the header of `b` states, when the file
/// is `len` bytes: the magic and `0x10 + packed + 0x100 == len`. The plain size is not bounded.
fn header(b: &[u8], len: u64) -> Option<(u32, u32)> {
    if !b.starts_with(MAGIC) {
        return None;
    }
    let (u, c) = (le(b, 8)?, le(b, 12)?);
    (HEADER as u64 + u64::from(c) + PREFIX as u64 == len).then_some((u, c))
}

/// Whether `b`, the first bytes of a file of `len` bytes, is CRILAYLA by its header: the magic,
/// a packed size that makes the file's length with the header and prefix, and a plain size the
/// stream can make ([`max_plain`]). Nothing is decoded.
pub fn is_crilayla(b: &[u8], len: u64) -> bool {
    header(b, len).is_some_and(|(u, c)| u64::from(u) <= max_plain(c))
}

/// The plain length the header at the start of `b` states (its magic), the prefix counted.
pub fn plain_len(b: &[u8]) -> Option<u64> {
    if !b.starts_with(MAGIC) {
        return None;
    }
    Some(u64::from(le(b, 8)?) + PREFIX as u64)
}

/// The plain bytes of the whole stream `b`, at most 64 MiB.
pub fn decompress(b: &[u8]) -> Result<Vec<u8>, ArchiveError> {
    decompress_within(b, MAX_MEMBER)
}

/// Whether the whole stream `b` decodes (at most 64 MiB); the output is dropped.
pub fn validate(b: &[u8]) -> Result<(), ArchiveError> {
    decompress(b).map(|_| ())
}

/// The plain bytes of the whole stream `b`, refused when they would be more than `max`.
pub fn decompress_within(b: &[u8], max: u64) -> Result<Vec<u8>, ArchiveError> {
    let bad = |why: &str| ArchiveError::format(WHAT, why.to_string());
    let (u, c) = header(b, b.len() as u64).ok_or_else(|| bad("no CRILAYLA header"))?;
    if u64::from(u) > max_plain(c) {
        return Err(bad(
            "the stated plain size is larger than the stream can make",
        ));
    }
    let n = u as usize + PREFIX;
    if n as u64 > max {
        return Err(ArchiveError::format(
            WHAT,
            format!(
                "the plain bytes are larger than {}",
                crate::container::mib(max)
            ),
        ));
    }
    wrap::note_decode(b.len(), b.len());
    decode(
        &b[HEADER..HEADER + c as usize],
        &b[HEADER + c as usize..],
        n,
    )
    .map_err(bad)
}

/// The shortest and longest match distance a token can state.
const MIN_DIST: usize = 3;
const MAX_DIST: usize = 8194;
/// The fewest bytes a match makes.
const MIN_LEN: usize = 3;
/// How many earlier places of the same three bytes are tried per position.
const CANDIDATES: usize = 256;

/// `plain` packed as a CRILAYLA stream, or `plain` itself when that would not be smaller (or it
/// holds no more than the stored prefix): a CPK then stores it plain (ExtractSize = FileSize).
/// The stream reads back through [`decompress`]; it is not CRI's packer byte for byte.
pub fn compress(plain: &[u8]) -> Vec<u8> {
    if plain.len() <= PREFIX || plain.len() - PREFIX > u32::MAX as usize {
        return plain.to_vec();
    }
    // the decoder makes the bytes after the prefix from the end backwards: LZ over them reversed
    let r: Vec<u8> = plain[PREFIX..].iter().rev().copied().collect();
    let m = r.len();
    let mut w = BitWriter::default();
    let key = |i: usize| {
        let v = (usize::from(r[i]) << 16) | (usize::from(r[i + 1]) << 8) | usize::from(r[i + 2]);
        (v.wrapping_mul(2_654_435_761) >> 16) & 0xFFFF
    };
    let mut head = vec![u32::MAX; 0x10000];
    let mut prev = vec![u32::MAX; m];
    let insert = |i: usize, head: &mut Vec<u32>, prev: &mut Vec<u32>| {
        if i + 2 < m {
            let k = key(i);
            prev[i] = head[k];
            head[k] = i as u32;
        }
    };
    let mut q = 0;
    while q < m {
        let (mut best, mut dist) = (0, 0);
        if q + MIN_LEN <= m {
            let mut cand = head[key(q)];
            let mut tries = 0;
            while cand != u32::MAX && tries < CANDIDATES {
                let c = cand as usize;
                let d = q - c;
                if d > MAX_DIST {
                    break;
                }
                if d >= MIN_DIST {
                    let mut l = 0;
                    while q + l < m && r[c + l] == r[q + l] {
                        l += 1;
                    }
                    if l > best {
                        (best, dist) = (l, d);
                    }
                }
                cand = prev[c];
                tries += 1;
            }
        }
        if best >= MIN_LEN {
            w.put(1, 1);
            w.put((dist - MIN_DIST) as u32, 13);
            let mut rest = best - MIN_LEN;
            let mut done = false;
            for level in [2u32, 3, 5] {
                let all = (1usize << level) - 1;
                if rest < all {
                    w.put(rest as u32, level);
                    done = true;
                    break;
                }
                w.put(all as u32, level);
                rest -= all;
            }
            if !done {
                while rest >= 0xFF {
                    w.put(0xFF, 8);
                    rest -= 0xFF;
                }
                w.put(rest as u32, 8);
            }
            for i in q..q + best {
                insert(i, &mut head, &mut prev);
            }
            q += best;
        } else {
            w.put(0, 1);
            w.put(u32::from(r[q]), 8);
            insert(q, &mut head, &mut prev);
            q += 1;
        }
    }
    // the first bit read is the top bit of the stream's last byte
    let mut stream = w.finish();
    stream.reverse();
    let total = HEADER + stream.len() + PREFIX;
    if total >= plain.len() {
        return plain.to_vec();
    }
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(m as u32).to_le_bytes());
    out.extend_from_slice(&(stream.len() as u32).to_le_bytes());
    out.extend_from_slice(&stream);
    out.extend_from_slice(&plain[..PREFIX]);
    out
}

/// Bits most significant first into bytes, in the order the decoder reads them.
#[derive(Default)]
struct BitWriter {
    bytes: Vec<u8>,
    acc: u32,
    used: u32,
}

impl BitWriter {
    fn put(&mut self, v: u32, n: u32) {
        for i in (0..n).rev() {
            self.acc = self.acc << 1 | (v >> i & 1);
            self.used += 1;
            if self.used == 8 {
                self.bytes.push(self.acc as u8);
                (self.acc, self.used) = (0, 0);
            }
        }
    }

    /// The bytes, the last one filled with zero bits.
    fn finish(mut self) -> Vec<u8> {
        if self.used > 0 {
            self.bytes.push((self.acc << (8 - self.used)) as u8);
        }
        self.bytes
    }
}

/// The backward bit reader over a stream.
struct Bits<'a> {
    s: &'a [u8],
    /// The next byte to load is `s[pos - 1]`.
    pos: usize,
    acc: u32,
    left: u32,
}

impl Bits<'_> {
    fn take(&mut self, n: u32) -> Result<u32, &'static str> {
        while self.left < n {
            if self.pos == 0 {
                return Err("the stream runs out");
            }
            self.pos -= 1;
            self.acc = self.acc << 8 | u32::from(self.s[self.pos]);
            self.left += 8;
        }
        self.left -= n;
        let v = self.acc >> self.left;
        self.acc &= (1 << self.left) - 1;
        Ok(v)
    }
}

/// The plain file of `n` bytes from `stream` and its stored `prefix`.
fn decode(stream: &[u8], prefix: &[u8], n: usize) -> Result<Vec<u8>, &'static str> {
    let mut out = vec![0u8; n];
    out[..PREFIX].copy_from_slice(prefix);
    let mut r = Bits {
        s: stream,
        pos: stream.len(),
        acc: 0,
        left: 0,
    };
    // the next byte made goes to `w - 1`
    let mut w = n;
    while w > PREFIX {
        if r.take(1)? == 0 {
            w -= 1;
            out[w] = r.take(8)? as u8;
            continue;
        }
        let dist = r.take(13)? as usize + 3;
        let mut len = 3usize;
        for level in [2u32, 3, 5, 8] {
            let v = r.take(level)?;
            len += v as usize;
            if v != (1 << level) - 1 {
                break;
            }
            if level == 8 {
                loop {
                    let v = r.take(8)?;
                    len += v as usize;
                    if v != 0xFF {
                        break;
                    }
                }
            }
        }
        if len > w - PREFIX {
            return Err("a match runs past the bytes left to make");
        }
        if w + dist > n {
            return Err("a match reaches past the end");
        }
        for _ in 0..len {
            w -= 1;
            out[w] = out[w + dist];
        }
    }
    if r.acc != 0 || stream[..r.pos].iter().any(|&c| c != 0) {
        return Err("bits are left over");
    }
    Ok(out)
}

/// The first `limit` plain bytes of the whole stream `b`: the stored prefix when they lie in it
/// (read directly from the end, nothing decoded), else the decode cut to `limit`.
pub fn decompress_prefix(b: &[u8], limit: usize) -> Result<Vec<u8>, ArchiveError> {
    let (u, c) = header(b, b.len() as u64)
        .ok_or_else(|| ArchiveError::format(WHAT, "no CRILAYLA header"))?;
    let n = (u as usize).saturating_add(PREFIX);
    if limit <= PREFIX {
        let at = HEADER + c as usize;
        return Ok(b[at..at + limit.min(n)].to_vec());
    }
    let mut plain = decompress(b)?;
    plain.truncate(limit);
    Ok(plain)
}

/// The first 0x100 plain bytes of a CRILAYLA file from its last bytes `tail` (at least 0x100 of
/// them): for a listing that has the end of a member and its header said CRILAYLA.
pub fn prefix_of(tail: &[u8]) -> Option<&[u8]> {
    tail.len().checked_sub(PREFIX).map(|at| &tail[at..])
}

#[cfg(test)]
mod tests {
    #[test]
    fn crilayla_round_trips() {
        let text: Vec<u8> = b"the quick brown fox jumps over the lazy dog; "
            .iter()
            .copied()
            .cycle()
            .take(5000)
            .collect();
        let mut x = 0x2545_F491_u32;
        let noise: Vec<u8> = (0..3000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        let mut pattern = vec![0u8; 0x100];
        pattern.extend((0..20_000u32).map(|i| (i % 7) as u8 * 31));
        for (name, plain, shrinks) in [
            ("text", text, true),
            ("zeros", vec![0u8; 70_000], true),
            ("pattern", pattern, true),
            ("noise", noise, false),
            ("prefix only", vec![7u8; 0x100], false),
            ("prefix and one", vec![7u8; 0x101], false),
        ] {
            let packed = compress(&plain);
            if shrinks {
                assert!(packed.len() < plain.len(), "{name}");
            }
            if is_crilayla(&packed, packed.len() as u64) {
                assert_eq!(decompress(&packed).unwrap(), plain, "{name}");
                assert!(
                    packed.len() < plain.len(),
                    "{name}: packed only when smaller"
                );
            } else {
                assert_eq!(packed, plain, "{name}: kept plain");
            }
        }
    }

    use super::*;
    use crate::testing::{CriToken, crilayla_bytes, crilayla_literals};

    fn prefix() -> Vec<u8> {
        (0..PREFIX).map(|i| (i * 7) as u8).collect()
    }

    fn plain(tail: &[u8]) -> Vec<u8> {
        let mut p = prefix();
        p.extend(tail);
        p
    }

    #[test]
    fn crilayla_decodes_hand_built_stream() {
        // one literal "A" (0x41): bits 0 0100_0001, read from the last stream byte backwards,
        // most significant bit first
        let p = plain(b"A");
        let b = crilayla_bytes(&p, &[CriToken::Lit(b'A')], 0);
        assert_eq!(&b[..8], MAGIC);
        assert_eq!(b[8..12], 1u32.to_le_bytes(), "plain size past the prefix");
        assert_eq!(b[12..16], 2u32.to_le_bytes(), "packed size");
        assert_eq!(b[16..18], [0x80, 0x20], "the bits by hand");
        assert_eq!(b[18..], p[..PREFIX], "the prefix at the end");
        assert_eq!(decompress(&b).unwrap(), p);
        assert_eq!(plain_len(&b), Some(p.len() as u64));
        assert!(is_crilayla(&b, b.len() as u64));
        // literals and an overlapping match (distance 3, length 9), written from the end
        let p = plain(b"Qabcabcabcabc Z");
        let toks = [
            CriToken::Lit(b'Z'),
            CriToken::Lit(b' '),
            CriToken::Lit(b'c'),
            CriToken::Lit(b'b'),
            CriToken::Lit(b'a'),
            CriToken::Match { dist: 3, len: 9 },
            CriToken::Lit(b'Q'),
        ];
        let b = crilayla_bytes(&p, &toks, 3);
        assert_eq!(b[16..19], [0, 0, 0], "zero fill before the bits");
        assert_eq!(decompress(&b).unwrap(), p);
        // the whole length ladder: 2, 3, 5 bits, then 8 bits while they are all ones
        let mut tail = vec![b'k'];
        tail.extend(b"mno".repeat(103));
        tail.push(b'p');
        let p = plain(&tail);
        let toks = [
            CriToken::Lit(b'p'),
            CriToken::Lit(b'o'),
            CriToken::Lit(b'n'),
            CriToken::Lit(b'm'),
            CriToken::Match { dist: 3, len: 306 },
            CriToken::Lit(b'k'),
        ];
        let b = crilayla_bytes(&p, &toks, 0);
        assert_eq!(decompress(&b).unwrap(), p);
        // a far match into what was written first
        let mut tail = b"0123456789".repeat(900);
        tail.extend(b"0123456789");
        let p = plain(&tail);
        let mut toks: Vec<CriToken> = b"9876543210".iter().map(|&c| CriToken::Lit(c)).collect();
        toks.push(CriToken::Match {
            dist: 10,
            len: 9000,
        });
        let b = crilayla_bytes(&p, &toks, 0);
        assert_eq!(decompress(&b).unwrap(), p);
        assert_eq!(decompress(&crilayla_literals(&p)).unwrap(), p);
        // the prefix is read from the end, nothing decoded
        assert_eq!(decompress_prefix(&b, 0x40).unwrap(), p[..0x40]);
        assert_eq!(decompress_prefix(&b, 0x1000).unwrap(), p[..0x1000]);
        assert_eq!(prefix_of(&b[b.len() - PREFIX..]), Some(&p[..PREFIX]));
        assert!(validate(&b).is_ok());
    }

    #[test]
    fn crilayla_hostile_sizes_bounded() {
        let p = plain(b"hello hostile");
        let good = crilayla_literals(&p);
        let set =
            |b: &mut Vec<u8>, at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        // a plain size the stream cannot make: refused before anything is allocated
        let mut bad = good.clone();
        set(&mut bad, 8, u32::MAX);
        let err = decompress(&bad).unwrap_err().to_string();
        assert!(err.contains("larger than"), "{err}");
        assert!(!is_crilayla(&bad, bad.len() as u64));
        let packed = (good.len() - HEADER - PREFIX) as u32;
        let mut bad = good.clone();
        set(&mut bad, 8, max_plain(packed) as u32 + 1);
        assert!(decompress(&bad).is_err());
        // a packed size that runs past the file, or leaves bytes over
        let mut bad = good.clone();
        set(&mut bad, 12, packed + 1);
        assert!(!is_crilayla(&bad, bad.len() as u64));
        assert!(decompress(&bad).is_err());
        let mut long = good.clone();
        long.push(0);
        assert!(!is_crilayla(&long, long.len() as u64));
        // more plain bytes claimed than the bits make: the stream runs out
        let mut bad = good.clone();
        set(&mut bad, 8, 14);
        assert!(decompress(&bad).is_err());
        // fewer claimed: bits are left over
        let mut bad = good.clone();
        set(&mut bad, 8, 12);
        assert!(decompress(&bad).is_err());
        // a match reaching past what is written
        let b = crilayla_bytes(&plain(b"abc"), &[CriToken::Match { dist: 3, len: 3 }], 0);
        assert!(decompress(&b).is_err());
        // a fill byte that is not zero
        let toks: Vec<CriToken> = b"hello hostile"
            .iter()
            .rev()
            .map(|&c| CriToken::Lit(c))
            .collect();
        let mut b = crilayla_bytes(&p, &toks, 2);
        assert_eq!(decompress(&b).unwrap(), p);
        b[HEADER] = 1;
        assert!(decompress(&b).is_err());
        // a bound below the plain size
        let err = decompress_within(&good, p.len() as u64 - 1)
            .unwrap_err()
            .to_string();
        assert!(err.contains("larger than"), "{err}");
        assert_eq!(decompress_within(&good, p.len() as u64).unwrap(), p);
        // no magic, no header
        assert_eq!(plain_len(b"CRILAYL"), None);
        assert!(!is_crilayla(b"CRILAYLB\x01\0\0\0\x02\0\0\0", 16));
    }

    #[test]
    fn crilayla_every_prefix() {
        let mut tail = b"every prefix ".repeat(20);
        tail.push(b'!');
        let p = plain(&tail);
        // "!", the 13-byte phrase literally, then a match for the rest
        let mut toks = vec![CriToken::Lit(b'!')];
        toks.extend(b"every prefix ".iter().rev().map(|&c| CriToken::Lit(c)));
        toks.push(CriToken::Match {
            dist: 13,
            len: 13 * 19,
        });
        let b = crilayla_bytes(&p, &toks, 1);
        assert_eq!(decompress(&b).unwrap(), p);
        for n in 0..b.len() {
            let cut = &b[..n];
            assert!(decompress(cut).is_err(), "prefix {n}");
            assert!(!is_crilayla(cut, n as u64), "prefix {n}");
            assert!(validate(cut).is_err());
            let _ = decompress_prefix(cut, 0x40);
            let _ = prefix_of(cut);
        }
    }
}
