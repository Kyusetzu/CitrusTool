//! Camelot 0x60: the LZ77 codec of Camelot's 3DS games (Mario Golf, Mario Tennis). It was found
//! in their `code.bin` (a type dispatcher checks 0x10–0x50, 0x60 and 0x80; this is its
//! 0x60 decoder) and checked against every stream of the samples.
//!
//! The layout:
//! - **Header:** 4 bytes, the byte 0x60 and the plain size as a u24 little-endian (under 16 MiB).
//!   There is no 32-bit form and no checksum.
//! - **Groups:** the items come in groups of eight, each after a flag byte `f`. The flags are
//!   `(-f) mod 256`, read most significant bit first: 0 a literal byte, 1 a match. `f` = 0 means
//!   eight literals.
//! - **Match:** two bytes `b1`, `b2`; `n = b1 & 0xF`, distance `(b1 >> 4) | (b2 << 4)` (12 bits,
//!   1 to 4095). `n` 2–15 is the length. `n` 0 adds one byte `e`, length `e + 16` (16–271); `n` 1
//!   adds a u16 LE `e`, length `e + 272` (272–65807).
//! - **End:** a match code with `n` ≤ 1 and distance 0, two bytes, nothing read after it. A
//!   distance of 0 with `n` ≥ 2, or one past the output, is broken.
//! - **Copy:** byte by byte, so a match may overlap its own output.
//!
//! The magic is one byte, so the full check is strict ([`validate`]): the stream reaches its end
//! token, makes exactly its stated size (never more on the way) and ends with the end token: no
//! bytes after it (a member's container padding is the container's, never the stream's). A size of
//! 0 is no stream. A CSTM behind a 4-byte prefix that happens to start with 0x60 fails it. Listing
//! uses a bounded prefix decode ([`decompress_prefix`], through [`crate::wrap::head`]), and the
//! caller judges the unpacked magic; the full check runs on open, on write and in the real checks.
//!
//! The encoder ([`compress_with`]) is our own greedy one over hash chains: at each place the
//! longest match of 3 bytes on within 4095 bytes back (64 candidates at most, nearest first), on
//! equal length the nearest, else a literal; the end token in the `n` = 0 form. Its output is valid
//! but not Camelot's own, so untouched data keeps its original bytes ([`crate::wrap::rewrap`]).

use crate::ArchiveError;
use crate::wrap::{Progress, no_progress};

const WHAT: &str = "Camelot 0x60";

/// The type byte.
pub const TYPE: u8 = 0x60;
/// The header's length.
pub const HEADER: usize = 4;
/// The largest plain size a header states (24 bits).
pub const MAX: usize = 0xFF_FFFF;

/// The plain size the header of `b` states, 0 included.
pub fn size(b: &[u8]) -> Option<u32> {
    match b {
        [TYPE, x, y, z, ..] => Some(u32::from_le_bytes([*x, *y, *z, 0])),
        _ => None,
    }
}

/// The plain size the header of `b` states, when it is above 0 (read before anything is decoded).
pub fn plain_len(b: &[u8]) -> Option<u64> {
    size(b).filter(|&n| n > 0).map(u64::from)
}

/// Whether the whole of `b` is one Camelot 0x60 stream by the full check ([`validate`]).
pub fn is_camelot(b: &[u8]) -> bool {
    validate(b).is_ok()
}

/// The farthest a match reaches back.
const WINDOW: usize = 0xFFF;
/// The longest match (`n` = 1 and a u16 of 0xFFFF).
const MAX_LEN: usize = 0xFFFF + 272;
/// The shortest match the encoder writes (its hash takes 3 bytes).
const MIN_MATCH: usize = 3;
/// How many earlier places the encoder tries per byte.
const TRIES: usize = 64;
/// How often the encoder reports, in input bytes.
const REPORT: usize = 1 << 20;

fn bad(why: &str) -> ArchiveError {
    ArchiveError::format(WHAT, why)
}

/// Whether `b` may be a whole stream at all, before its items are walked: a size above 0, room for
/// a flag byte and the end token, an end token as its last two bytes, and no more bytes than all
/// literals would take (a literal stores one byte per plain byte, any match at most as many).
fn may_be_whole(b: &[u8]) -> Result<usize, ArchiveError> {
    let tail = &b[b.len().saturating_sub(2)..];
    gate(b, tail, b.len() as u64)
}

/// [`may_be_whole`] of a stream of `len` bytes from its first bytes `head` (4 are enough) and its
/// last ones `tail` (2 are enough) alone, nothing else read: for a listing or a walk that must
/// not read a 0x60 start whole that cannot be a stream.
pub fn may_be_whole_at(head: &[u8], tail: &[u8], len: u64) -> bool {
    gate(head, tail, len).is_ok()
}

fn gate(head: &[u8], tail: &[u8], len: u64) -> Result<usize, ArchiveError> {
    let size = size(head).ok_or_else(|| bad("no Camelot 0x60 header"))? as usize;
    if size == 0 {
        return Err(bad("a size of 0 is no stream"));
    }
    let end = tail.get(tail.len().saturating_sub(2)..);
    if len < (HEADER + 3) as u64 || !matches!(end, Some([0 | 1, 0])) {
        return Err(bad("no end token at its end"));
    }
    if len > (HEADER + size + (size + 1).div_ceil(8) + 2) as u64 {
        return Err(bad("more bytes than its size takes"));
    }
    Ok(size)
}

/// The full check of `b` as one whole stream, walked without output: it reaches its end token,
/// makes exactly its stated size and has no bytes after the end token. Gives the plain size.
pub fn validate(b: &[u8]) -> Result<usize, ArchiveError> {
    let size = may_be_whole(b)?;
    run(b, size, true, None).map_err(bad)?;
    Ok(size)
}

/// The plain bytes of the whole stream `b`, by the full check. The output grows with the stream,
/// never reserved by the claim, so a broken one allocates only what its items made (at most the
/// 24-bit size).
pub fn decompress(b: &[u8]) -> Result<Vec<u8>, ArchiveError> {
    let size = may_be_whole(b)?;
    let mut out = Vec::new();
    run(b, size, true, Some(&mut out)).map_err(bad)?;
    Ok(out)
}

/// The first `limit` plain bytes (all of them when there are fewer); `b` may be cut off after the
/// items that make them. Fails at the first item that reaches before the start or past the stated
/// size, or at an end token before it; the end token itself is not looked for. A `limit` of 0
/// is refused: no item would be read, so it would tell nothing of `b`.
pub fn decompress_prefix(b: &[u8], limit: usize) -> Result<Vec<u8>, ArchiveError> {
    if limit == 0 {
        return Err(bad("a prefix of 0 bytes tells nothing"));
    }
    let size = plain_len(b).ok_or_else(|| bad("no Camelot 0x60 header with a size"))? as usize;
    let mut out = Vec::new();
    run(b, size.min(limit), false, Some(&mut out)).map_err(bad)?;
    Ok(out)
}

/// Walks the items of `b` (into `out` when given): up to `want` plain bytes, or with `whole` on to
/// the end token, which must then come at exactly the stated size and end `b`. Gives the plain
/// bytes made.
fn run(
    b: &[u8],
    want: usize,
    whole: bool,
    mut out: Option<&mut Vec<u8>>,
) -> Result<usize, &'static str> {
    let bound = if whole {
        usize::MAX
    } else {
        want.saturating_mul(9) / 8 + 32
    };
    crate::wrap::note_decode(b.len(), bound);
    let size = size(b).ok_or("no Camelot 0x60 header")? as usize;
    let mut r = Bytes { b, at: HEADER };
    let mut made = 0usize;
    loop {
        if !whole && made >= want {
            return Ok(made);
        }
        let flags = r.next()?.wrapping_neg();
        for i in 0..8 {
            if !whole && made >= want {
                return Ok(made);
            }
            if flags & (0x80 >> i) == 0 {
                let c = r.next()?;
                if made >= size {
                    return Err("more than its size");
                }
                if let Some(o) = out.as_deref_mut() {
                    o.push(c);
                }
                made += 1;
                continue;
            }
            let (b1, b2) = (r.next()?, r.next()?);
            let dist = usize::from(b1 >> 4) | usize::from(b2) << 4;
            let len = match b1 & 0xF {
                0 | 1 if dist == 0 => {
                    if made != size {
                        return Err("the end token before its size");
                    }
                    if whole && r.at != b.len() {
                        return Err("bytes after its end token");
                    }
                    return Ok(made);
                }
                0 => usize::from(r.next()?) + 16,
                1 => usize::from(u16::from_le_bytes([r.next()?, r.next()?])) + 272,
                n => usize::from(n),
            };
            if dist == 0 || dist > made {
                return Err("a match before the start");
            }
            if len > size - made {
                return Err("more than its size");
            }
            let n = if whole { len } else { len.min(want - made) };
            if let Some(o) = out.as_deref_mut() {
                for _ in 0..n {
                    o.push(o[o.len() - dist]);
                }
            }
            made += n;
        }
    }
}

/// The stream's bytes read in order.
struct Bytes<'a> {
    b: &'a [u8],
    at: usize,
}

impl Bytes<'_> {
    fn next(&mut self) -> Result<u8, &'static str> {
        let c = self.b.get(self.at).copied().ok_or("the data ends early")?;
        self.at += 1;
        Ok(c)
    }
}

/// `data` packed ([`compress_with`] without reports).
pub fn compress(data: &[u8]) -> Result<Vec<u8>, ArchiveError> {
    compress_with(data, &no_progress)
}

fn hash3(d: &[u8]) -> usize {
    let v = u32::from(d[0]) << 16 | u32::from(d[1]) << 8 | u32::from(d[2]);
    (v.wrapping_mul(2_654_435_761) >> 17) as usize
}

/// `data` packed by the greedy encoder (see the module), reporting the input bytes done to
/// `progress` at least every MiB; false from it stops with [`ArchiveError::Cancelled`]. Nothing
/// (a size of 0 is no stream) and more than 16 MiB less one byte (a 24-bit size) are refused.
pub fn compress_with(data: &[u8], progress: Progress) -> Result<Vec<u8>, ArchiveError> {
    if data.is_empty() {
        return Err(bad("nothing to pack: a size of 0 is no stream"));
    }
    if data.len() > MAX {
        return Err(bad("16 MiB or more cannot be stated in its 24-bit size"));
    }
    encode(data, progress)
}

/// The flag byte of the open group and its items so far.
struct Group {
    at: Option<usize>,
    flags: u8,
    items: u32,
}

impl Group {
    /// Makes room for one item, a match when `is_match`: a new flag byte after every eighth.
    fn item(&mut self, out: &mut Vec<u8>, is_match: bool) {
        if self.at.is_none() || self.items == 8 {
            self.close(out);
            self.at = Some(out.len());
            out.push(0);
            self.flags = 0;
            self.items = 0;
        }
        if is_match {
            self.flags |= 0x80 >> self.items;
        }
        self.items += 1;
    }

    /// Writes the open group's flags, negated.
    fn close(&self, out: &mut [u8]) {
        if let Some(at) = self.at {
            out[at] = self.flags.wrapping_neg();
        }
    }
}

fn encode(data: &[u8], progress: Progress) -> Result<Vec<u8>, ArchiveError> {
    let total = data.len() as u64;
    let mut out = vec![TYPE];
    out.extend(&(data.len() as u32).to_le_bytes()[..3]);
    const EMPTY: u32 = u32::MAX;
    const RING: usize = 2 * (WINDOW + 1);
    let mut heads = vec![EMPTY; 1 << 15];
    let mut prev = vec![EMPTY; RING];
    let insert = |p: usize, heads: &mut [u32], prev: &mut [u32]| {
        if p + MIN_MATCH <= data.len() {
            let h = hash3(&data[p..]);
            prev[p % RING] = heads[h];
            heads[h] = p as u32;
        }
    };
    let mut group = Group {
        at: None,
        flags: 0,
        items: 0,
    };
    let mut pos = 0;
    let mut report = 0;
    while pos < data.len() {
        if pos >= report {
            if !progress(pos as u64, total) {
                return Err(ArchiveError::Cancelled);
            }
            report = pos + REPORT;
        }
        let (mut best, mut from) = (0, 0);
        if pos + MIN_MATCH <= data.len() {
            // a match never crosses the next report, so reports come at most a MiB apart
            let most = MAX_LEN.min(data.len() - pos).min(report - pos);
            let mut cand = heads[hash3(&data[pos..])];
            let mut tries = 0;
            // the chain runs nearest first: a farther place wins only by being longer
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
        if best >= MIN_MATCH {
            group.item(&mut out, true);
            let dist = pos - from;
            let low = ((dist & 0xF) << 4) as u8;
            let high = (dist >> 4) as u8;
            if best <= 15 {
                out.extend([low | best as u8, high]);
            } else if best <= 271 {
                out.extend([low, high, (best - 16) as u8]);
            } else {
                out.extend([low | 1, high]);
                out.extend(((best - 272) as u16).to_le_bytes());
            }
            for p in pos..pos + best {
                insert(p, &mut heads, &mut prev);
            }
            pos += best;
        } else {
            group.item(&mut out, false);
            out.push(data[pos]);
            insert(pos, &mut heads, &mut prev);
            pos += 1;
        }
    }
    // the end token: a match code of n = 0 and distance 0
    group.item(&mut out, true);
    out.extend([0, 0]);
    group.close(&mut out);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::container::{self, Kind, Stated, Unpacked};
    use crate::nested::{self, Bounds, Budget, Edit};
    use crate::testing::CamToken::{self, End, Lit, Match};
    use crate::testing::{camelot_bytes, darc_bytes, narc_bytes};
    use crate::wrap::{self, Wrap};
    use std::cell::RefCell;
    use std::io::Cursor;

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

    fn text(n: usize) -> Vec<u8> {
        (0..n as u32)
            .map(|i| (i * 7 % 13) as u8 ^ (i / 50) as u8)
            .collect()
    }

    /// What `tokens` make by the rules, apart from any decoder.
    fn expand(tokens: &[CamToken]) -> Vec<u8> {
        let mut out = Vec::new();
        for t in tokens {
            match *t {
                Lit(c) => out.push(c),
                Match { dist, len } => {
                    for _ in 0..len {
                        out.push(out[out.len() - dist]);
                    }
                }
                End(_) => break,
            }
        }
        out
    }

    /// The stream of `tokens` stating what they make, and those plain bytes.
    fn stream(tokens: &[CamToken]) -> (Vec<u8>, Vec<u8>) {
        let p = expand(tokens);
        (camelot_bytes(p.len() as u32, tokens), p)
    }

    /// Every match of the whole stream `b` as (output place, distance, length), read by the rules
    /// apart from the decoder; and the end token's form.
    fn matches_of(b: &[u8]) -> (Vec<(usize, usize, usize)>, u8) {
        let mut at = HEADER;
        let mut made = 0;
        let mut found = Vec::new();
        loop {
            let flags = b[at].wrapping_neg();
            at += 1;
            for i in 0..8 {
                if flags & (0x80 >> i) == 0 {
                    at += 1;
                    made += 1;
                    continue;
                }
                let (b1, b2) = (b[at], b[at + 1]);
                at += 2;
                let n = usize::from(b1 & 0xF);
                let dist = usize::from(b1 >> 4) | usize::from(b2) << 4;
                let len = match n {
                    0 | 1 if dist == 0 => {
                        assert_eq!(at, b.len(), "the end token ends the stream");
                        return (found, b1);
                    }
                    0 => {
                        at += 1;
                        usize::from(b[at - 1]) + 16
                    }
                    1 => {
                        at += 2;
                        usize::from(u16::from_le_bytes([b[at - 2], b[at - 1]])) + 272
                    }
                    n => n,
                };
                found.push((made, dist, len));
                made += len;
            }
        }
    }

    fn bounds(budget: &Budget) -> Bounds<'_> {
        Bounds {
            max: 1 << 26,
            budget,
            progress: &no_progress,
        }
    }

    #[test]
    fn camelot_decodes_hand_built_stream_all_length_forms() {
        for end in [0, 1] {
            let mut tokens: Vec<CamToken> = b"abcdefgh".iter().map(|&c| Lit(c)).collect();
            tokens.extend([
                Match { dist: 8, len: 2 },
                Match { dist: 3, len: 15 },
                Match { dist: 5, len: 16 },
                Match { dist: 7, len: 271 },
                Match { dist: 1, len: 272 },
                Match {
                    dist: 500,
                    len: 65807,
                },
                Lit(b'z'),
                Match {
                    dist: 4095,
                    len: 300,
                },
                End(end),
            ]);
            let (b, p) = stream(&tokens);
            assert_eq!(p.len(), 8 + 2 + 15 + 16 + 271 + 272 + 65807 + 1 + 300);
            assert_eq!(decompress(&b).unwrap(), p);
            assert!(validate(&b).is_ok());
            assert!(is_camelot(&b));
            assert_eq!(wrap::detect(&b), Some(Wrap::Camelot));
            assert_eq!(wrap::by_type(&b), Some(Wrap::Camelot));
            assert_eq!(wrap::codec_of(&b), Some(Wrap::Camelot));
            assert_eq!(wrap::plain_len(&b), Some(p.len() as u64));
            assert_eq!(wrap::unpacked_len(Wrap::Camelot, &b), Some(p.len() as u64));
            assert_eq!(wrap::unwrap(&b).unwrap(), (Some(Wrap::Camelot), p.clone()));
            assert!(
                decompress_prefix(&b, 0).is_err(),
                "a 0-byte prefix tells nothing"
            );
            assert_eq!(wrap::head(&b, b.len(), 0), None);
            for limit in [1, 8, 9, 10, 25, 600, 70_000, usize::MAX] {
                let got = decompress_prefix(&b, limit).unwrap();
                assert_eq!(got, p[..limit.min(p.len())], "{limit}");
            }
            let (found, form) = matches_of(&b);
            assert_eq!(found.len(), 7);
            assert_eq!(form, end);
        }
        assert_eq!(Wrap::Camelot.name(), "Camelot 0x60");
    }

    #[test]
    fn camelot_overlapping_match() {
        let (b, p) = stream(&[
            Lit(b'a'),
            Match { dist: 1, len: 20 },
            Lit(b'b'),
            Lit(b'c'),
            Match { dist: 2, len: 9 },
            End(0),
        ]);
        let want = [vec![b'a'; 21], b"bc".repeat(5), b"b".to_vec()].concat();
        assert_eq!(p, want);
        assert_eq!(decompress(&b).unwrap(), want);
        // the encoder makes overlapping matches too
        let run = vec![7u8; 5000];
        let c = compress(&run).unwrap();
        assert!(c.len() < 20, "{}", c.len());
        assert_eq!(matches_of(&c).0, [(1, 1, 4999)]);
        assert_eq!(decompress(&c).unwrap(), run);
    }

    #[test]
    fn camelot_round_trip_short_long_incompressible() {
        let mut cases: Vec<Vec<u8>> = (1..=40).map(text).collect();
        cases.extend((1..=17).map(|n| noise(n, n as u32)));
        cases.extend([
            text(255),
            text(256),
            text(4000),
            text(70_000),
            vec![0; 200_000],
            noise(100_000, 3),
            [noise(3000, 4), text(9000), noise(3000, 4)].concat(),
        ]);
        for d in &cases {
            let c = compress(d).unwrap();
            assert_eq!(decompress(&c).unwrap(), *d, "{}", d.len());
            assert_eq!(wrap::detect(&c), Some(Wrap::Camelot), "{}", d.len());
            assert_eq!(wrap::pack(Wrap::Camelot, d.clone()).unwrap(), c);
            // at most a flag byte per eight literals, the header and the end token
            assert!(c.len() <= HEADER + d.len() + (d.len() + 1).div_ceil(8) + 2);
            assert_eq!(c[c.len() - 2..], [0, 0], "the n = 0 end token");
        }
        // every length form at its edges, from runs the greedy encoder takes whole
        for len in [2, 3, 15, 16, 17, 271, 272, 273, 65807] {
            let edge: Vec<u8> = noise(30, 1).into_iter().map(|c| c | 0x80).collect();
            let d = [
                edge.clone(),
                vec![9; len + 1],
                edge.iter().rev().copied().collect(),
            ]
            .concat();
            let c = compress(&d).unwrap();
            assert_eq!(decompress(&c).unwrap(), d);
            if len >= 3 {
                assert!(matches_of(&c).0.contains(&(31, 1, len)), "{len}");
            }
        }
        let long = [vec![9; 65809], text(10)].concat();
        let c = compress(&long).unwrap();
        assert_eq!(decompress(&c).unwrap(), long);
        assert!(
            matches_of(&c)
                .0
                .iter()
                .all(|&(_, d, l)| (1..=4095).contains(&d) && l <= 65807)
        );
        // nothing packs to nothing; 16 MiB is the most a header states
        assert!(compress(&[]).is_err());
        assert!(wrap::pack(Wrap::Camelot, Vec::new()).unwrap().is_empty());
        let at_cap = compress(&vec![0; MAX]).unwrap();
        assert_eq!(decompress(&at_cap).unwrap().len(), MAX);
        let big = vec![0; MAX + 1];
        assert!(compress(&big).is_err());
        assert!(wrap::pack(Wrap::Camelot, big.clone()).is_err());
        let small = compress(b"small small small").unwrap();
        let err = wrap::rewrap(Some(Wrap::Camelot), &small, big).unwrap_err();
        assert!(err.to_string().contains("16 MiB"), "{err}");
    }

    #[test]
    fn camelot_encoder_prefers_longest_then_nearest() {
        // unique filler bytes, so nothing else matches
        let fill = |from: u8, n: u8| (from..from + n).collect::<Vec<u8>>();
        // a far copy of 10 bytes and a near one of 5: the longest wins
        let d = [
            b"abcdefghij".to_vec(),
            fill(0x80, 20),
            b"abcde".to_vec(),
            fill(0xA0, 20),
            b"abcdefghij".to_vec(),
            fill(0xC0, 20),
        ]
        .concat();
        let target = 10 + 20 + 5 + 20;
        let c = compress(&d).unwrap();
        assert_eq!(decompress(&c).unwrap(), d);
        let at: Vec<_> = matches_of(&c)
            .0
            .into_iter()
            .filter(|m| m.0 == target)
            .collect();
        assert_eq!(at, [(target, target, 10)]);
        // two copies of equal length: the nearest wins
        let d = [
            b"abcdefg".to_vec(),
            fill(0x80, 20),
            b"abcdefg".to_vec(),
            fill(0xA0, 20),
            b"abcdefg".to_vec(),
            fill(0xC0, 20),
        ]
        .concat();
        let (near, target) = (7 + 20, 7 + 20 + 7 + 20);
        let c = compress(&d).unwrap();
        assert_eq!(decompress(&c).unwrap(), d);
        let at: Vec<_> = matches_of(&c)
            .0
            .into_iter()
            .filter(|m| m.0 == target)
            .collect();
        assert_eq!(at, [(target, target - near, 7)]);
    }

    #[test]
    fn camelot_rejects_missing_end_token_wrong_size_trailing_bytes() {
        let tokens = [
            Lit(b'x'),
            Lit(b'y'),
            Match { dist: 2, len: 6 },
            Lit(b'z'),
            End(0),
        ];
        let (good, p) = stream(&tokens);
        assert!(is_camelot(&good));
        let mut bad: Vec<(&str, Vec<u8>)> = vec![
            ("no end token", camelot_bytes(9, &tokens[..4])),
            ("one short", camelot_bytes(8, &tokens)),
            ("one more", camelot_bytes(10, &tokens)),
            ("a zero size", camelot_bytes(0, &[End(0)])),
            (
                "a far match",
                camelot_bytes(5, &[Lit(1), Lit(2), Match { dist: 3, len: 3 }, End(0)]),
            ),
            (
                "distance 0",
                camelot_bytes(5, &[Lit(1), Lit(2), Match { dist: 0, len: 3 }, End(0)]),
            ),
            (
                "an item after the end token (the gate)",
                camelot_bytes(1, &[Lit(1), End(0), Lit(2)]),
            ),
            (
                "an end token before its size (the walk)",
                camelot_bytes(
                    102,
                    &[Lit(1), Match { dist: 1, len: 100 }, End(0), Lit(2), End(0)],
                ),
            ),
            (
                "past its size",
                camelot_bytes(5, &[Lit(1), Match { dist: 1, len: 9 }, End(0)]),
            ),
            ("another type", [&[0x61][..], &good[1..]].concat()),
            ("cut", good[..good.len() - 1].to_vec()),
        ];
        for tail in [&[0u8][..], &[0, 0, 0], &[0xFF]] {
            bad.push(("bytes after its end", [&good[..], tail].concat()));
        }
        for (why, b) in &bad {
            // the cases named for the walk pass the cheap gate and fail inside the walk
            if why.ends_with("(the walk)") {
                assert!(may_be_whole_at(b, b, b.len() as u64), "{why}");
            }
            assert!(!is_camelot(b), "{why}");
            assert!(validate(b).is_err(), "{why}");
            assert_eq!(wrap::detect(b), None, "{why}");
            assert_eq!(wrap::detect_padded(b, 0x80), None, "{why}");
            assert_eq!(
                container::member_wrap(0x80, Stated::Unsaid, b),
                None,
                "{why}"
            );
            assert_eq!(wrap::unwrap(b).unwrap(), (None, b.clone()), "{why}");
            assert!(decompress(b).is_err(), "{why}");
        }
        // a broken start gives no head either
        for (why, b) in &bad[4..6] {
            assert_eq!(wrap::head(b, b.len(), 16), None, "{why}");
        }
        assert_eq!(decompress(&good).unwrap(), p);
    }

    #[test]
    fn cstm_behind_0x60_prefix_is_not_camelot() {
        let mut cstm = b"CSTM\xFF\xFE\x40\x00\x00\x02\x00\x00".to_vec();
        cstm.extend(noise(0x400, 5));
        for size in [0x10_0000u32, 0x2000, 0x40, cstm.len() as u32] {
            let b = [&(size << 8 | 0x60).to_le_bytes()[..], &cstm].concat();
            assert_eq!(wrap::detect(&b), None, "{size:#x}");
            assert_eq!(wrap::head(&b, b.len(), 16), None, "{size:#x}");
            assert_eq!(wrap::unwrap(&b).unwrap(), (None, b.clone()));
            assert_eq!(container::member_wrap(0, Stated::Unsaid, &b), None);
            assert_eq!(
                container::unpack_member(0, Stated::Unsaid, &b, 1 << 26).unwrap(),
                Unpacked::Plain
            );
        }
        // a prefix that survives the first items is still no stream
        let b = [&[0x60, 0x00, 0x04, 0x00, 0x00][..], &cstm].concat();
        assert!(wrap::head(&b, b.len(), 4).is_some_and(|(_, p)| p == b"CSTM"));
        assert_eq!(wrap::detect(&b), None);
        assert_eq!(wrap::unwrap(&b).unwrap(), (None, b.clone()));
    }

    #[test]
    fn camelot_random_buffers_no_false_positive() {
        let mut x = 0x1234_5678u32;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x
        };
        const N: usize = 300_000;
        // per kind of buffer: noise with a small size, noise with any 24-bit size, and a small
        // size with an end token forced as the last two bytes (past the cheap gate)
        let mut detected = [0usize; 3];
        let mut heads = [0usize; 3];
        for i in 0..N {
            let len = 8 + next() as usize % 512;
            let mut b: Vec<u8> = (0..len).map(|_| next() as u8).collect();
            b[0] = TYPE;
            let size = match i % 3 {
                1 => next() & 0xFF_FFFF,
                _ => 1 + next() % (4 * len as u32),
            };
            b[1..4].copy_from_slice(&size.to_le_bytes()[..3]);
            if i % 3 == 2 {
                b[len - 2] = (next() & 1) as u8;
                b[len - 1] = 0;
            }
            if wrap::detect(&b).is_some() {
                detected[i % 3] += 1;
                // a forced end token can make a real stream: then it is one, and tiny
                assert_eq!(decompress(&b).unwrap().len(), size as usize);
                assert!(size <= 16, "{size}");
            }
            heads[i % 3] += usize::from(wrap::head(&b, len, 16).is_some());
        }
        println!(
            "camelot random ({} each): detected {detected:?}, 16-byte heads {heads:?}",
            N / 3
        );
        assert_eq!(detected[..2], [0, 0], "plain noise is never a stream");
        assert!(detected[2] * 10_000 <= N / 3, "{detected:?}");
        // the inner magic is the caller's gate; the head itself stays rare on noise
        for h in heads {
            assert!(h * 100 <= N / 3, "{heads:?}");
        }
    }

    #[test]
    fn camelot_hostile_size_bounded() {
        // a sound stream of the largest size, from about a kilobyte
        let mut tokens = vec![Lit(0)];
        let mut left = MAX - 1;
        while left > 0 {
            let len = left.min(65807);
            tokens.push(Match { dist: 1, len });
            left -= len;
        }
        tokens.push(End(0));
        let huge = camelot_bytes(MAX as u32, &tokens);
        assert!(huge.len() < 2000);
        assert!(is_camelot(&huge));
        let before = wrap::unpacked_so_far();
        assert_eq!(
            container::unpack_member(0, Stated::Unsaid, &huge, 1 << 20).unwrap(),
            Unpacked::TooLarge(Wrap::Camelot, MAX as u64)
        );
        assert_eq!(
            wrap::unpacked_so_far(),
            before,
            "nothing unpacked for the claim"
        );
        match container::unpack_member(0, Stated::Unsaid, &huge, 1 << 26).unwrap() {
            Unpacked::Packed(Wrap::Camelot, p) => assert_eq!(p.len(), MAX),
            other => panic!("{other:?}"),
        }
        // the largest claim over a stream that makes little: no stream, nothing unpacked
        let liar = camelot_bytes(
            MAX as u32,
            &[
                Lit(1),
                Match {
                    dist: 1,
                    len: 65807,
                },
                End(0),
            ],
        );
        let before = wrap::unpacked_so_far();
        assert!(!is_camelot(&liar));
        assert!(decompress(&liar).is_err());
        assert_eq!(
            container::unpack_member(0, Stated::Unsaid, &liar, 1 << 26).unwrap(),
            Unpacked::Plain
        );
        assert_eq!(wrap::unpacked_so_far(), before);
        // a claim far past what the items make
        let short = camelot_bytes(MAX as u32, &[Lit(1), End(0)]);
        assert!(validate(&short).is_err());
    }

    #[test]
    fn camelot_every_prefix() {
        let p = [text(2000), noise(500, 7), text(500)].concat();
        let b = compress(&p).unwrap();
        let (hand, hp) = stream(&[
            Lit(1),
            Lit(2),
            Match { dist: 2, len: 300 },
            Lit(3),
            Match { dist: 5, len: 40 },
            Match { dist: 1, len: 2 },
            End(1),
        ]);
        for (b, p) in [(&b, &p), (&hand, &hp)] {
            let len = b.len();
            for cut in 0..len {
                let part = &b[..cut];
                assert_eq!(wrap::detect(part), None, "{cut}");
                assert!(decompress(part).is_err(), "{cut}");
                if let Some((w, got)) = wrap::head(part, len, 64) {
                    assert_eq!(w, Wrap::Camelot);
                    assert!(p.starts_with(&got), "{cut}");
                }
                if let Ok(got) = decompress_prefix(part, 64) {
                    assert!(p.starts_with(&got), "{cut}");
                }
            }
        }
    }

    #[test]
    fn camelot_unchanged_member_keeps_original_bytes() {
        // literals only and the n = 1 end: not what the greedy encoder writes
        let plain = [b"BCH\0".to_vec(), text(300)].concat();
        let mut tokens: Vec<CamToken> = plain.iter().map(|&c| Lit(c)).collect();
        tokens.push(End(1));
        let cam = camelot_bytes(plain.len() as u32, &tokens);
        assert_ne!(cam, compress(&plain).unwrap());
        assert_eq!(
            wrap::rewrap(Some(Wrap::Camelot), &cam, plain.clone()).unwrap(),
            cam
        );
        assert_eq!(wrap::again(&cam, plain.clone()).unwrap(), cam);

        let top = narc_bytes(false, false, 4, &[("a", &cam), ("b", b"sibling")]);
        let len = top.len() as u64;
        let budget = Budget::new(1 << 30);
        let b = bounds(&budget);
        let path = ["0".to_string()];
        let levels = nested::open(Kind::Narc, &mut Cursor::new(&top), len, &path, &b, "f").unwrap();
        assert_eq!(levels[0].wrap, Some(Wrap::Camelot));
        assert_eq!(levels[0].plain(), plain.as_slice());
        drop(levels);
        let stored = |narc: &[u8], i: usize| {
            let n = narc.len() as u64;
            let ms = container::list(Kind::Narc, &mut Cursor::new(narc), n).unwrap();
            container::read(Kind::Narc, &mut Cursor::new(narc), &ms[i]).unwrap()
        };
        let write = |edit: &Edit| {
            let w = nested::apply_members(
                Kind::Narc,
                &mut Cursor::new(&top),
                len,
                &edit.members,
                1,
                &b,
                "f",
            )
            .unwrap();
            let mut out = Vec::new();
            w.rebuild(Kind::Narc, &mut Cursor::new(&top), &mut out, 1 << 30)
                .unwrap();
            (w, out)
        };
        // a changed sibling: the stream keeps its very bytes
        let mut edit = Edit::default();
        edit.set(&["1".to_string()], b"another sibling".to_vec());
        let (_, out) = write(&edit);
        assert_eq!(stored(&out, 0), cam);
        assert_eq!(stored(&out, 1), b"another sibling");
        // the same content again: nothing to write
        let mut edit = Edit::default();
        edit.set(&path, plain.clone());
        assert!(write(&edit).0.is_empty());
        // changed: packed again with the greedy encoder, and it reads back
        let new = [b"BCH\0".to_vec(), text(500)].concat();
        let mut edit = Edit::default();
        edit.set(&path, new.clone());
        let (_, out) = write(&edit);
        assert_eq!(stored(&out, 0), compress(&new).unwrap());
        let n = out.len() as u64;
        let levels = nested::open(Kind::Narc, &mut Cursor::new(&out), n, &path, &b, "f").unwrap();
        assert_eq!(levels[0].wrap, Some(Wrap::Camelot));
        assert_eq!(levels[0].plain(), new.as_slice());
    }

    #[test]
    fn camelot_progress_and_cancel() {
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
        let seen = RefCell::new(Vec::new());
        let note = |done: u64, total: u64| {
            seen.borrow_mut().push((done, total));
            true
        };
        wrap::pack_with(Wrap::Camelot, data.clone(), &note).unwrap();
        let seen = seen.into_inner();
        assert_eq!(
            seen.iter().filter(|&&(done, _)| done == 0).count(),
            1,
            "{seen:?}"
        );
        let end = data.len() as u64;
        assert_eq!(seen.last(), Some(&(end, end)));
        assert_eq!(seen.iter().filter(|&&(done, _)| done == end).count(), 1);
        assert!(matches!(
            wrap::pack_with(Wrap::Camelot, data, &stop),
            Err(ArchiveError::Cancelled)
        ));
    }

    #[test]
    fn camelot_prefix_decode_tags_inner_kind() {
        let darc = darc_bytes(&[("a.bin", text(3000))]);
        let mut cgfx = b"CGFX\xFF\xFE\x14\x00\x00\x00\x00\x05".to_vec();
        cgfx.extend([0; 4]);
        cgfx.extend(text(5000));
        let n = cgfx.len() as u32;
        cgfx[12..16].copy_from_slice(&n.to_le_bytes());
        let bch = [b"BCH\0\x08\x08\x90\x9b".to_vec(), text(4000)].concat();
        // its images start at 0x80 and reach the end
        let mut ctpk = [b"CTPK\x01\0\x01\0".to_vec(), text(4000)].concat();
        let images = ctpk.len() as u32 - 0x80;
        ctpk[8..12].copy_from_slice(&0x80u32.to_le_bytes());
        ctpk[12..16].copy_from_slice(&images.to_le_bytes());
        for plain in [&cgfx, &bch, &ctpk, &darc] {
            let b = compress(plain).unwrap();
            let len = b.len();
            // a listing reads a head only
            let head = &b[..len.min(64)];
            let (w, got) = wrap::head(head, len, 16).unwrap();
            assert_eq!((w, &got[..]), (Wrap::Camelot, &plain[..16]));
            assert!(wrap::inner_sound(w, &got, plain.len() as u64));
            assert_eq!(wrap::unpacked_len(w, head), Some(plain.len() as u64));
            let mut r = wrap::rounds(&b, len);
            assert_eq!(r.head(16), Some((Wrap::Camelot, plain[..16].to_vec())));
            let read = wrap::read_head(&mut Cursor::new(&b), 64, len, None).unwrap();
            assert_eq!(read, head);
            assert!(wrap::stored_for(head, len, 16) >= 16);
        }
        // a packed DARC is a container from its first bytes
        let b = compress(&darc).unwrap();
        let need = wrap::stored_for(&b, b.len(), container::HEAD).min(b.len());
        let (_, got) = wrap::head(&b[..need], b.len(), container::HEAD).unwrap();
        assert_eq!(
            container::detect_at(&got, darc.len() as u64, None, None),
            Some(Kind::Darc)
        );
    }
}
