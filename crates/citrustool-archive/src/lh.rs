//! CX LH: Nintendo's LZ77 with two Huffman trees (type byte 0x40, then the unpacked size in 3
//! bytes or, when they are zero, in the next 4). After the header come two tree blocks and the
//! stream, all read most significant bit first, byte by byte:
//!
//! - the length tree: a u16 field T, the block (T + 1) × 4 bytes long with the field, its 9-bit
//!   nodes stored from index 1; a symbol below 0x100 is a literal, else a copy of symbol − 0x100 + 3
//!   bytes (3 to 258);
//! - the offset tree: a u8 field T and the block likewise, its nodes 5 bits; a copy's symbol k gives
//!   d (0 or 1 for k of 0 or 1, else 2^(k − 1) and the next k − 1 bits), the copy reaches d + 1 back.
//!
//! A node's low bits − 2 bits are an offset, its top bit says its left child is a leaf and the next
//! its right one; the child for bit b of node i is (i & !1) + (offset + 1) × 2 + b, the root is 1
//! and a leaf's symbol is the entry at the child's index. Up to 31 zero bytes follow the stream.

use thiserror::Error;

use crate::ArchiveError;
use crate::wrap::{Progress, no_progress};

/// Bytes that are not CX LH, or CX LH that is broken.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("CX LH: {0}")]
pub struct LhError(pub &'static str);

/// The largest size this reads or writes (as for the other codecs).
const MAX: usize = 64 << 20;
/// The most bytes one stored byte can make: a 1-bit length code and a 1-bit offset code for a
/// copy of 258 bytes, 129 bytes per bit.
const MAX_RATIO: usize = 1032;
/// The most zero bytes after the stream that still count as CX LH (seen: 0 to 31).
const TRAILER: usize = 31;
/// The shortest and longest copy.
const MIN_LEN: usize = 3;
const MAX_LEN: usize = 258;
/// The farthest the encoder reaches back (offset symbols up to 15).
const WINDOW: usize = 1 << 15;
/// How many earlier places the encoder tries per byte.
const TRIES: usize = 64;
/// How often the encoder reports, in input bytes.
const REPORT: usize = 1 << 20;

/// The size the header states and where the trees start.
fn size_and_start(b: &[u8]) -> Option<(usize, usize)> {
    if b.first() != Some(&0x40) {
        return None;
    }
    let short = u32::from_le_bytes([*b.get(1)?, *b.get(2)?, *b.get(3)?, 0]);
    if short != 0 {
        return Some((short as usize, 4));
    }
    let long = u32::from_le_bytes(b.get(4..8)?.try_into().ok()?);
    Some((usize::try_from(long).ok()?, 8))
}

/// The unpacked size the header of `b` states, if `b` starts with the type byte 0x40.
pub fn plain_len(b: &[u8]) -> Option<u64> {
    size_and_start(b).map(|(n, _)| n as u64)
}

/// Whether the header of `b`, a stream `len` bytes long, states a size CX LH can make: above 0,
/// at most 64 MiB and at most [`MAX_RATIO`] per byte after the header.
fn plausible(b: &[u8], len: usize) -> Option<usize> {
    let (size, at) = size_and_start(b)?;
    let room = len.checked_sub(at)?.saturating_mul(MAX_RATIO);
    (size > 0 && size <= MAX && size <= room).then_some(at)
}

/// Whether `head`, the first bytes of a file of `len` bytes, starts as CX LH does: a size
/// [`plausible`] for `len` and both trees inside `head` and sound. Nothing is decoded.
pub fn looks_lh(head: &[u8], len: usize) -> bool {
    plausible(head, len)
        .and_then(|at| read_tree(head, at, LENGTHS).ok())
        .is_some_and(|(_, at, _)| read_tree(head, at, OFFSETS).is_ok())
}

/// Bytes of stream a probe reads past the trees: enough for the few unpacked bytes a magic
/// takes.
const HEAD_SLACK: usize = 64;
/// The most bytes [`head_need`] asks for: the largest header and trees, and the slack.
pub const HEAD_MAX: usize = 8 + 4 * 0x10000 + 4 * 0x100 + HEAD_SLACK;

/// How many first bytes of a file starting as `head` (CX LH, type byte 0x40) a probe needs to
/// hold its header, both tree blocks and a little stream ([`HEAD_SLACK`]), as far as `head`
/// tells: when it ends before the offset tree's size field, only up to that field. Call it again
/// with the longer head until it asks for no more. None when `head` is too short for the header
/// and the length tree's field, or is no CX LH start: its size has to be [`plausible`] for a
/// file of `len` bytes (`usize::MAX` when the length is not known); at most [`HEAD_MAX`].
pub fn head_need(head: &[u8], len: usize) -> Option<usize> {
    plausible(head, len)?;
    let offsets = offsets_field(head)?;
    Some(trees_end(head).map_or(offsets + 1, |end| end + HEAD_SLACK))
}

/// Where the offset tree's size field is, from the header and the length tree's field.
fn offsets_field(head: &[u8]) -> Option<usize> {
    let (_, at) = size_and_start(head)?;
    let t = usize::from(u16::from_le_bytes(head.get(at..at + 2)?.try_into().ok()?));
    Some(at + (t + 1) * 4)
}

/// Where the stream starts (both trees end), when `head` holds both trees' size fields.
pub fn trees_end(head: &[u8]) -> Option<usize> {
    let offsets = offsets_field(head)?;
    Some(offsets + (usize::from(*head.get(offsets)?) + 1) * 4)
}

/// Checks the whole stream of `b` without making the output: a plausible size, sound trees, a
/// stream that makes exactly that size, and zeros in the bits the trees' blocks and the stream's
/// last byte leave unused (as in every sample: 26,931 of 26,931). The number of bytes the stream
/// takes.
pub fn validate(b: &[u8]) -> Result<usize, LhError> {
    if plausible(b, b.len()).is_none() {
        return Err(LhError("no CX LH header with a size it can make"));
    }
    match run(b, usize::MAX, None)? {
        (used, true) => Ok(used),
        (_, false) => Err(LhError("bits left over are not zero")),
    }
}

/// Whether `b` is CX LH: it passes [`validate`] and at most 31 bytes follow the stream, all
/// zero. A first byte of 0x40 alone says nothing: it is "@" in text. Costs a walk over `b`, no
/// output.
pub fn is_lh(b: &[u8]) -> bool {
    validate(b).is_ok_and(|used| {
        let rest = &b[used..];
        rest.len() <= TRAILER && rest.iter().all(|&c| c == 0)
    })
}

/// The unpacked bytes.
pub fn decompress(b: &[u8]) -> Result<Vec<u8>, LhError> {
    let mut out = Vec::new();
    run(b, usize::MAX, Some(&mut out))?;
    Ok(out)
}

/// The first `limit` unpacked bytes (all of them when there are fewer); `b` may be cut off after
/// the data that makes them, but not inside the trees.
pub fn decompress_prefix(b: &[u8], limit: usize) -> Result<Vec<u8>, LhError> {
    let mut out = Vec::new();
    run(b, limit, Some(&mut out))?;
    Ok(out)
}

/// A CX LH stream decoded in rounds, each taking it further ([`Prefix::extend_to`]): its header
/// and trees are parsed once, and each round decodes only the bytes past the last one. Every
/// round gives what [`decompress_prefix`] gives for its `n`, the same bytes or the same error.
pub struct Prefix<'a> {
    d: Decoder<'a>,
    out: Vec<u8>,
    /// The error a round met: a later round that needs to go past it meets it again.
    failed: Option<LhError>,
    /// Whether a round has been asked yet (the first one counts the trees' bytes).
    asked: bool,
}

impl<'a> Prefix<'a> {
    /// The decoder of `stream`, its header and trees checked as [`decompress_prefix`] checks
    /// them; `stream` may be cut off after the data that makes the bytes asked for.
    pub fn new(stream: &'a [u8]) -> Result<Prefix<'a>, LhError> {
        Ok(Prefix {
            d: Decoder::new(stream)?,
            out: Vec::new(),
            failed: None,
            asked: false,
        })
    }

    /// The first `n` unpacked bytes (all of them when there are fewer), decoded on from where
    /// the rounds before stopped.
    pub fn extend_to(&mut self, n: usize) -> Result<&[u8], LhError> {
        let want = self.d.size.min(n);
        let made = self.d.made;
        if want > made {
            if let Some(e) = &self.failed {
                return Err(e.clone());
            }
            let first = if std::mem::replace(&mut self.asked, true) {
                0
            } else {
                0x600
            };
            crate::wrap::note_decode(self.d.b.len(), (want - made).saturating_mul(21) / 8 + first);
            if let Err(e) = self.d.advance(want, Some(&mut self.out)) {
                self.failed = Some(e.clone());
                return Err(e);
            }
        }
        Ok(&self.out[..want])
    }
}

/// The state of one decode of a stream: its trees, where its bits are, how much it has made and
/// the copy a limit cut off.
struct Decoder<'a> {
    b: &'a [u8],
    size: usize,
    lengths: Vec<u16>,
    offsets: Vec<u16>,
    clean_trees: bool,
    bits: Bits<'a>,
    made: usize,
    /// The rest of a copy the last limit cut off: its bytes left and its distance.
    copy: (usize, usize),
}

impl<'a> Decoder<'a> {
    /// The header and both trees of `b`.
    fn new(b: &'a [u8]) -> Result<Decoder<'a>, LhError> {
        let bad = LhError;
        let (size, at) = size_and_start(b).ok_or(bad("no CX LH header"))?;
        if size > MAX {
            return Err(bad("larger than 64 MiB"));
        }
        let (lengths, at, clean_lengths) = read_tree(b, at, LENGTHS)?;
        let (offsets, at, clean_offsets) = read_tree(b, at, OFFSETS)?;
        Ok(Decoder {
            b,
            size,
            lengths,
            offsets,
            clean_trees: clean_lengths && clean_offsets,
            bits: Bits { b, at: at * 8 },
            made: 0,
            copy: (0, 0),
        })
    }

    /// Decodes on until `want` (at most the size) bytes are made, into `out` (which holds the
    /// bytes made so far) when given, else only counting them.
    fn advance(&mut self, want: usize, mut out: Option<&mut Vec<u8>>) -> Result<(), LhError> {
        let bad = LhError;
        let start = self.made;
        if let Some(out) = out.as_deref_mut() {
            // a tiny stream may claim 64 MiB: reserve only what the input plausibly makes, the
            // vector grows on demand beyond that
            let room = self.b.len().saturating_mul(8).saturating_add(64);
            out.reserve((want - start).min(room.saturating_sub(start)));
        }
        while self.made < want {
            let (left, distance) = self.copy;
            if left > 0 {
                let n = left.min(want - self.made);
                if let Some(out) = out.as_deref_mut() {
                    for _ in 0..n {
                        out.push(out[out.len() - distance]);
                    }
                }
                self.copy.0 -= n;
                self.made += n;
                continue;
            }
            let sym = symbol(&self.lengths, LENGTHS, &mut self.bits)?;
            if sym < 0x100 {
                if let Some(out) = out.as_deref_mut() {
                    out.push(sym as u8);
                }
                self.made += 1;
                continue;
            }
            let len = sym - 0x100 + MIN_LEN;
            let k = symbol(&self.offsets, OFFSETS, &mut self.bits)? as u32;
            let d = if k <= 1 {
                k as usize
            } else {
                1 << (k - 1) | self.bits.take(k - 1)?
            };
            let distance = d + 1;
            if distance > self.made {
                return Err(bad("a reference before the start"));
            }
            if self.made + len > self.size {
                return Err(bad("a copy past the size"));
            }
            self.copy = (len, distance);
        }
        note_work(0, self.made - start);
        Ok(())
    }

    /// How many input bytes the part decoded so far took, and whether every bit left unused is
    /// zero (in the trees' blocks and after the last code).
    fn finish(mut self) -> Result<(usize, bool), LhError> {
        let used = self.bits.at.div_ceil(8);
        let last = (used * 8 - self.bits.at) as u32;
        let clean = self.clean_trees && self.bits.take(last)? == 0;
        Ok((used, clean))
    }
}

thread_local! {
    static WORK: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((0, 0)) };
}

/// How many trees this thread's CX LH decoders have parsed so far, and how many plain bytes
/// they have made (or counted, for a check): the counting hook for decode costs.
#[cfg(test)]
pub(crate) fn work_so_far() -> (u64, u64) {
    WORK.with(std::cell::Cell::get)
}

fn note_work(trees: u64, made: usize) {
    WORK.with(|w| {
        let (t, m) = w.get();
        w.set((t + trees, m + made as u64));
    });
}

/// Bits of `b` read most significant first, byte by byte.
struct Bits<'a> {
    b: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn bit(&mut self) -> Result<usize, LhError> {
        let byte = self
            .b
            .get(self.at >> 3)
            .ok_or(LhError("the data ends early"))?;
        let bit = usize::from(byte >> (7 - (self.at & 7)) & 1);
        self.at += 1;
        Ok(bit)
    }

    fn take(&mut self, n: u32) -> Result<usize, LhError> {
        let mut v = 0;
        for _ in 0..n {
            v = v << 1 | self.bit()?;
        }
        Ok(v)
    }
}

/// One of the two trees: the width of its nodes and of its size field.
#[derive(Debug, Clone, Copy)]
struct Form {
    bits: u32,
    field: usize,
}

impl Form {
    /// The largest offset a node holds.
    fn max_offset(self) -> usize {
        (1 << (self.bits - 2)) - 1
    }

    /// Where the child for `bit` of the node `node` at `i` lies, and whether it is a leaf.
    fn child(self, i: usize, node: u16, bit: usize) -> (usize, bool) {
        let offset = usize::from(node) & self.max_offset();
        let leaf = node >> (self.bits - 1 - bit as u32) & 1 == 1;
        ((i & !1) + (offset + 1) * 2 + bit, leaf)
    }
}

const LENGTHS: Form = Form { bits: 9, field: 2 };
const OFFSETS: Form = Form { bits: 5, field: 1 };

/// A tree's table, where its block ends, and whether the bits its nodes leave unused are zero.
type Tree = (Vec<u16>, usize, bool);

/// The tree whose block starts at `at`. Every node reachable from the root is checked once
/// (nodes may share children): its children lie inside the table.
fn read_tree(b: &[u8], at: usize, form: Form) -> Result<Tree, LhError> {
    note_work(1, 0);
    let bad = LhError;
    let field = b
        .get(at..at + form.field)
        .ok_or(bad("the header ends early"))?;
    let t = field
        .iter()
        .rev()
        .fold(0usize, |v, &c| v << 8 | usize::from(c));
    let end = at + (t + 1) * 4;
    let block = b
        .get(at + form.field..end)
        .ok_or(bad("a tree runs past the data"))?;
    let n = block.len() * 8 / form.bits as usize;
    let mut table = vec![0u16; n + 1];
    let mut bits = Bits { b: block, at: 0 };
    for node in table.iter_mut().skip(1) {
        *node = bits.take(form.bits)? as u16;
    }
    if n < 1 {
        return Err(bad("an empty tree"));
    }
    let mut seen = vec![false; n + 1];
    let mut stack = vec![1usize];
    while let Some(i) = stack.pop() {
        if std::mem::replace(&mut seen[i], true) {
            continue;
        }
        for bit in 0..2 {
            let (child, leaf) = form.child(i, table[i], bit);
            if child > n {
                return Err(bad("a tree node points past the table"));
            }
            if !leaf {
                stack.push(child);
            }
        }
    }
    let clean = bits.take((block.len() * 8 - bits.at) as u32)? == 0;
    Ok((table, end, clean))
}

/// The next symbol of `bits` in `table` (checked by [`read_tree`]).
fn symbol(table: &[u16], form: Form, bits: &mut Bits) -> Result<usize, LhError> {
    let mut i = 1;
    loop {
        let (child, leaf) = form.child(i, table[i], bits.bit()?);
        let node = *table
            .get(child)
            .ok_or(LhError("a tree node points past the table"))?;
        if leaf {
            return Ok(usize::from(node));
        }
        i = child;
    }
}

/// Decodes up to `limit` bytes into `out`, or only counts them when there is no `out`; how many
/// input bytes the decoded part took, and whether every bit left unused is zero (in the trees'
/// blocks and after the last code).
fn run(b: &[u8], limit: usize, out: Option<&mut Vec<u8>>) -> Result<(usize, bool), LhError> {
    crate::wrap::note_decode(b.len(), limit.saturating_mul(21) / 8 + 0x600);
    let mut d = Decoder::new(b)?;
    let want = d.size.min(limit);
    d.advance(want, out)?;
    d.finish()
}

/// The header for `n` unpacked bytes: 24 bits below 16 MiB (and above 0), else 0 and 32 bits.
fn header(n: usize) -> Vec<u8> {
    if n > 0 && n < 1 << 24 {
        let mut h = vec![0x40];
        h.extend(&(n as u32).to_le_bytes()[..3]);
        h
    } else {
        let mut h = vec![0x40, 0, 0, 0];
        h.extend((n as u32).to_le_bytes());
        h
    }
}

/// `data` packed, padded with zeros to 4 bytes. Like the other encoders it does not check the
/// 64 MiB this crate reads back; [`compress_with`] refuses more.
///
/// # Panics
///
/// On more than 4 GiB, which a CX LH header cannot state.
pub fn compress(data: &[u8]) -> Vec<u8> {
    assert!(
        u32::try_from(data.len()).is_ok(),
        "CX LH holds at most 4 GiB"
    );
    match encode(data, &no_progress) {
        Ok(b) => b,
        Err(_) => unreachable!("never cancelled"),
    }
}

/// [`compress`] reporting the input bytes done to `progress` at least every MiB; false from it
/// stops with [`ArchiveError::Cancelled`]. More than the 64 MiB [`decompress`] reads is refused.
/// Greedy LZ matching over hash chains with one step of lazy matching, then a Huffman code for
/// each tree: valid output that [`decompress`] reads back, not the smallest.
pub fn compress_with(data: &[u8], progress: Progress) -> Result<Vec<u8>, ArchiveError> {
    if data.len() > MAX {
        return Err(ArchiveError::format(
            "CX LH",
            "more than 64 MiB cannot be packed to read back",
        ));
    }
    encode(data, progress)
}

/// A match token: the top bit set, the length − 3 in bits 16 to 23, the distance − 1 below.
const COPY: u32 = 1 << 31;

fn hash3(d: &[u8]) -> usize {
    let v = u32::from(d[0]) << 16 | u32::from(d[1]) << 8 | u32::from(d[2]);
    (v.wrapping_mul(2_654_435_761) >> 17) as usize
}

/// The literals and copies `data` is made of.
fn tokens(data: &[u8], progress: Progress) -> Result<Vec<u32>, ArchiveError> {
    const EMPTY: u32 = u32::MAX;
    let total = data.len() as u64;
    let mut heads = vec![EMPTY; 1 << 15];
    let mut prev = vec![EMPTY; WINDOW];
    let mut inserted = 0;
    // every place before `to` in the chains
    let mut insert_to = |to: usize, heads: &mut [u32], prev: &mut [u32]| {
        while inserted < to {
            if inserted + MIN_LEN <= data.len() {
                let h = hash3(&data[inserted..]);
                prev[inserted % WINDOW] = heads[h];
                heads[h] = inserted as u32;
            }
            inserted += 1;
        }
    };
    // the longest match at `pos` of at most `most` bytes: its length and distance
    let find = |pos: usize, most: usize, heads: &[u32], prev: &[u32]| {
        let (mut best, mut from) = (0, 0);
        if pos + MIN_LEN > data.len() || most < MIN_LEN {
            return (0, 0);
        }
        let mut cand = heads[hash3(&data[pos..])];
        let mut tries = 0;
        while cand != EMPTY && tries < TRIES {
            let c = cand as usize;
            if c >= pos || pos - c > WINDOW {
                break;
            }
            // no copy reaches only 1 back: none of the 26,931 samples has one
            let len = if pos - c < 2 {
                0
            } else {
                data[c..]
                    .iter()
                    .zip(&data[pos..pos + most])
                    .take_while(|(a, b)| a == b)
                    .count()
            };
            if len > best {
                (best, from) = (len, c);
                if len == most {
                    break;
                }
            }
            let up = prev[c % WINDOW];
            if up == EMPTY || up as usize >= c {
                break;
            }
            cand = up;
            tries += 1;
        }
        (best, pos - from)
    };
    let mut out = Vec::with_capacity(data.len() / 4 + 16);
    let mut pos = 0;
    let mut report = 0;
    while pos < data.len() {
        if pos >= report {
            if !progress(pos as u64, total) {
                return Err(ArchiveError::Cancelled);
            }
            report = pos + REPORT;
        }
        // a copy never crosses the next report, so reports come at most a MiB apart
        let most = |p: usize| MAX_LEN.min(data.len() - p).min(report.saturating_sub(p));
        insert_to(pos, &mut heads, &mut prev);
        let (len, dist) = find(pos, most(pos), &heads, &prev);
        if len < MIN_LEN {
            out.push(u32::from(data[pos]));
            pos += 1;
            continue;
        }
        if len < most(pos) && pos + 1 < report {
            insert_to(pos + 1, &mut heads, &mut prev);
            if find(pos + 1, most(pos + 1), &heads, &prev).0 > len {
                out.push(u32::from(data[pos]));
                pos += 1;
                continue;
            }
        }
        out.push(COPY | ((len - MIN_LEN) as u32) << 16 | (dist - 1) as u32);
        pos += len;
    }
    Ok(out)
}

/// The offset symbol of the distance − 1 `d`: how many bits it has.
fn offset_symbol(d: u32) -> u32 {
    32 - d.leading_zeros()
}

/// Bits written most significant first.
#[derive(Default)]
struct Writer {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl Writer {
    fn put(&mut self, v: u64, len: u32) {
        for k in (0..len).rev() {
            self.acc = self.acc << 1 | (v >> k & 1);
            self.n += 1;
            if self.n == 8 {
                self.out.push(self.acc as u8);
                (self.acc, self.n) = (0, 0);
            }
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.n > 0 {
            self.out.push((self.acc << (8 - self.n)) as u8);
        }
        self.out
    }
}

/// The block of a tree: its size field and its nodes from index 1, padded to 4 bytes.
fn tree_block(table: &[u16], form: Form) -> Vec<u8> {
    let mut w = Writer::default();
    for &node in &table[1..] {
        w.put(u64::from(node), form.bits);
    }
    let mut nodes = w.finish();
    nodes.resize((form.field + nodes.len()).div_ceil(4) * 4 - form.field, 0);
    let t = (form.field + nodes.len()) / 4 - 1;
    let mut block = t.to_le_bytes()[..form.field].to_vec();
    block.extend(nodes);
    block
}

fn encode(data: &[u8], progress: Progress) -> Result<Vec<u8>, ArchiveError> {
    let tokens = tokens(data, progress)?;
    let mut length_freq = vec![0u64; 512];
    let mut offset_freq = vec![0u64; 32];
    for &t in &tokens {
        if t & COPY == 0 {
            length_freq[t as usize] += 1;
        } else {
            length_freq[0x100 + (t >> 16 & 0xFF) as usize] += 1;
            offset_freq[offset_symbol(t & 0xFFFF) as usize] += 1;
        }
    }
    let (length_table, length_codes) = build_tree(&length_freq, LENGTHS);
    let (offset_table, offset_codes) = build_tree(&offset_freq, OFFSETS);
    let mut out = header(data.len());
    out.extend(tree_block(&length_table, LENGTHS));
    out.extend(tree_block(&offset_table, OFFSETS));
    let mut w = Writer {
        out: Vec::with_capacity(data.len() / 2 + 16),
        ..Writer::default()
    };
    for &t in &tokens {
        if t & COPY == 0 {
            let (code, len) = length_codes[t as usize];
            w.put(code, len);
            continue;
        }
        let (code, len) = length_codes[0x100 + (t >> 16 & 0xFF) as usize];
        w.put(code, len);
        let d = t & 0xFFFF;
        let k = offset_symbol(d);
        let (code, len) = offset_codes[k as usize];
        w.put(code, len);
        if k >= 2 {
            w.put(u64::from(d), k - 1);
        }
    }
    out.extend(w.finish());
    out.resize(out.len().div_ceil(4) * 4, 0);
    Ok(out)
}

/// A Huffman tree: leaves with their symbols, inner nodes with their two children.
#[derive(Debug, Clone, Copy)]
enum Node {
    Leaf(u16),
    Inner(usize, usize),
}

/// The tree over the symbols of `freq` that have a frequency (and as many others as make two),
/// its nodes and root.
fn huffman(freq: &[u64]) -> (Vec<Node>, usize) {
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;
    let mut used: Vec<usize> = (0..freq.len()).filter(|&s| freq[s] > 0).collect();
    for s in 0..freq.len() {
        if used.len() >= 2 {
            break;
        }
        if !used.contains(&s) {
            used.push(s);
        }
    }
    let mut nodes: Vec<Node> = Vec::new();
    let mut heap = BinaryHeap::new();
    for s in used {
        heap.push(Reverse((freq[s], nodes.len())));
        nodes.push(Node::Leaf(s as u16));
    }
    while heap.len() > 1 {
        let (Some(Reverse((fa, a))), Some(Reverse((fb, b)))) = (heap.pop(), heap.pop()) else {
            unreachable!("two left")
        };
        heap.push(Reverse((fa.saturating_add(fb), nodes.len())));
        nodes.push(Node::Inner(a, b));
    }
    let root = nodes.len() - 1;
    (nodes, root)
}

/// A tree of the same symbols that always lays out in `form`: a chain whose every link holds, on
/// its left, a balanced tree of up to `max_offset + 1` symbols (the most frequent first) and, on
/// its right, the next link. A group's inner nodes fit in its link's reach, and the next link's
/// children come right after the group.
fn chained(freq: &[u64], form: Form) -> (Vec<Node>, usize) {
    let (nodes, _) = huffman(freq);
    let mut symbols: Vec<u16> = nodes
        .iter()
        .filter_map(|n| match n {
            Node::Leaf(s) => Some(*s),
            Node::Inner(..) => None,
        })
        .collect();
    symbols.sort_by_key(|&s| std::cmp::Reverse(freq[usize::from(s)]));
    let mut nodes = Vec::new();
    let mut groups = Vec::new();
    for group in symbols.chunks(form.max_offset() + 1) {
        // a balanced tree over the group
        let mut level: Vec<usize> = group
            .iter()
            .map(|&s| {
                nodes.push(Node::Leaf(s));
                nodes.len() - 1
            })
            .collect();
        while level.len() > 1 {
            level = level
                .chunks(2)
                .map(|pair| match *pair {
                    [a, b] => {
                        nodes.push(Node::Inner(a, b));
                        nodes.len() - 1
                    }
                    [a] => a,
                    _ => unreachable!("chunks of two"),
                })
                .collect();
        }
        groups.push(level[0]);
    }
    let mut root = groups.pop().unwrap_or_default();
    while let Some(g) = groups.pop() {
        nodes.push(Node::Inner(g, root));
        root = nodes.len() - 1;
    }
    if let Node::Leaf(_) = nodes[root] {
        unreachable!("two symbols at least");
    }
    (nodes, root)
}

/// The table for the tree (`nodes`, `root`, the root an inner node) in the node layout of
/// `form`, or None when some node's children lie farther on than its offset can reach.
///
/// Children pairs are placed one after another. While a pending subtree of at most
/// `max_offset + 1` inner nodes fits as a whole without any other pending node missing its
/// reach, the largest one is placed whole, breadth first; otherwise the pending node whose reach
/// ends first gets its children placed.
fn layout(nodes: &[Node], root: usize, form: Form) -> Option<Vec<u16>> {
    let max = form.max_offset();
    // inner nodes per subtree
    let mut inner = vec![0usize; nodes.len()];
    for (i, n) in nodes.iter().enumerate() {
        if let Node::Inner(a, b) = *n {
            inner[i] = 1 + inner[a] + inner[b];
        }
    }
    let mut table = vec![0u16; 2];
    // inner nodes placed (their table index) whose children are not yet
    let mut pending: Vec<(usize, usize)> = vec![(1, root)];
    // the last pair the children of the node at `slot` may take
    let reach = |slot: usize| slot / 2 + 1 + max;
    // places the children of `node` (at `slot`) in the next pair; their inner ones go to `to`
    let place = |table: &mut Vec<u16>, slot: usize, node: usize, to: &mut Vec<(usize, usize)>| {
        let Node::Inner(a, b) = nodes[node] else {
            return false;
        };
        let pair = table.len() / 2;
        let offset = pair - slot / 2 - 1;
        if offset > max {
            return false;
        }
        let mut entry = offset as u16;
        for (bit, child) in [a, b].into_iter().enumerate() {
            match nodes[child] {
                Node::Leaf(s) => {
                    entry |= 1 << (form.bits - 1 - bit as u32);
                    table.push(s);
                }
                Node::Inner(..) => {
                    table.push(0);
                    to.push((2 * pair + bit, child));
                }
            }
        }
        table[slot] = entry;
        true
    };
    while !pending.is_empty() {
        let next = table.len() / 2;
        let mut reaches: Vec<usize> = pending.iter().map(|&(s, _)| reach(s)).collect();
        reaches.sort_unstable();
        if reaches[0] < next {
            return None;
        }
        // a subtree of `n` inner nodes placed now leaves every other node its reach when the
        // k-th of them by reach (k from 0) still reaches next + n + k
        let fits = |own: usize, n: usize| {
            let mut skipped = false;
            reaches.iter().enumerate().all(|(k, &r)| {
                if !skipped && r == own {
                    skipped = true;
                    return true;
                }
                r >= next + n + k - usize::from(skipped)
            })
        };
        let whole = pending
            .iter()
            .enumerate()
            .filter(|&(_, &(slot, node))| {
                inner[node] <= max + 1 && reach(slot) >= next && fits(reach(slot), inner[node])
            })
            .max_by_key(|&(_, &(slot, node))| (inner[node], std::cmp::Reverse(reach(slot))))
            .map(|(k, _)| k);
        if let Some(k) = whole {
            let mut queue = std::collections::VecDeque::from([pending.swap_remove(k)]);
            while let Some((slot, node)) = queue.pop_front() {
                let mut children = Vec::new();
                if !place(&mut table, slot, node, &mut children) {
                    return None;
                }
                queue.extend(children);
            }
            continue;
        }
        let k = (0..pending.len()).min_by_key(|&k| reach(pending[k].0))?;
        let (slot, node) = pending.swap_remove(k);
        let mut children = Vec::new();
        if !place(&mut table, slot, node, &mut children) {
            return None;
        }
        pending.extend(children);
    }
    Some(table)
}

/// The longest code the encoder writes: the longest in the samples (survey ruling). A Huffman
/// code over skewed counts may be longer; its counts are then flattened.
pub(crate) const MAX_CODE: u32 = 21;

/// Each symbol's bits and their count in the tree (`nodes`, `root`), or None when a code is
/// longer than [`MAX_CODE`].
fn codes(nodes: &[Node], root: usize, symbols: usize) -> Option<Vec<(u64, u32)>> {
    let mut codes = vec![(0u64, 0u32); symbols];
    let mut stack = vec![(root, 0u64, 0u32)];
    while let Some((n, code, len)) = stack.pop() {
        match nodes[n] {
            Node::Leaf(s) => codes[usize::from(s)] = (code, len),
            Node::Inner(..) if len == MAX_CODE => return None,
            Node::Inner(a, b) => {
                stack.push((a, code << 1, len + 1));
                stack.push((b, code << 1 | 1, len + 1));
            }
        }
    }
    Some(codes)
}

/// The code of every symbol of `freq` that has a frequency: a table in the block's node layout of
/// `form` and each symbol's bits and their count. A Huffman code when it has codes of at most
/// [`MAX_CODE`] bits and lays out, its counts halved (each used one kept at 1 at least) until it
/// does; else, once every count is 1, the chained code that always does.
fn build_tree(freq: &[u64], form: Form) -> (Vec<u16>, Vec<(u64, u32)>) {
    let mut flat = freq.to_vec();
    loop {
        let (nodes, root) = huffman(&flat);
        if let Some(c) = codes(&nodes, root, freq.len())
            && let Some(t) = layout(&nodes, root, form)
        {
            return (t, c);
        }
        if flat.iter().all(|&f| f <= 1) {
            break;
        }
        for f in flat.iter_mut().filter(|f| **f > 0) {
            *f = (*f >> 1).max(1);
        }
    }
    let (nodes, root) = chained(freq, form);
    match (layout(&nodes, root, form), codes(&nodes, root, freq.len())) {
        (Some(t), Some(c)) => (t, c),
        _ => unreachable!("a chain of groups always lays out, its codes short"),
    }
}

/// The symbol the bits `code` lead to in `table`, when they end on a leaf.
#[cfg(test)]
fn walk_code(table: &[u16], form: Form, code: &[u8]) -> Option<u16> {
    let mut i = 1;
    for (k, &bit) in code.iter().enumerate() {
        let (child, leaf) = form.child(i, *table.get(i)?, usize::from(bit));
        if leaf {
            return (k + 1 == code.len()).then(|| table.get(child).copied())?;
        }
        i = child;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::container::{self, Kind};
    use crate::nested::{self, Bounds, Budget, Edit};
    use crate::testing::{darc_bytes, garc_bytes, lh_literals, msb_bits};
    use crate::wrap::{self, Wrap, no_progress};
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

    /// "ABCABCABC" by hand: a length tree with the leaves A, B, C and the length 6 (codes 00, 01,
    /// 10, 11), an offset tree with the leaves 2 and 0 (codes 0, 1), then A B C and a copy of 6
    /// from 3 back (offset symbol 2 with the extra bit 0: d = 2, distance d + 1).
    fn abc(size: u8, extra: &str, node3: &str) -> Vec<u8> {
        let mut b = vec![0x40, size, 0, 0];
        // T = 2: a block of 12 bytes, its 7 nodes from index 1
        b.extend([2, 0]);
        let nodes = format!("000000000 110000000 {node3} 001000001 001000010 001000011 100000011");
        let mut tree = msb_bits(&nodes);
        tree.resize(10, 0);
        b.extend(tree);
        // T = 0: a block of 4 bytes, 3 nodes of 5 bits
        b.push(0);
        let mut tree = msb_bits("11000 00010 00000");
        tree.resize(3, 0);
        b.extend(tree);
        b.extend(msb_bits(&format!("00 01 10 11 0 {extra}")));
        b.resize(b.len().div_ceil(4) * 4, 0);
        b
    }

    fn good_abc() -> Vec<u8> {
        abc(9, "0", "110000001")
    }

    #[test]
    fn lh_decodes_a_hand_built_stream() {
        let b = good_abc();
        assert_eq!(decompress(&b).unwrap(), b"ABCABCABC");
        assert!(is_lh(&b));
        assert_eq!(plain_len(&b), Some(9));
        assert_eq!(decompress_prefix(&b, 4).unwrap(), b"ABCA");
        // 22 bytes of header, trees and stream, then two of padding
        assert_eq!(validate(&b), Ok(22));
        assert_eq!(wrap::detect(&b), Some(Wrap::Lh));

        // the complete literal tree in heap order, with padding up to 31 zeros after it
        let text = b"SARC and some text that only literals carry, 0123456789".to_vec();
        let mut b = lh_literals(&text);
        assert_eq!(decompress(&b).unwrap(), text);
        assert!(is_lh(&b));
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(decompress(&lh_literals(&all)).unwrap(), all);
        let end = validate(&b).unwrap();
        b.resize(end + 31, 0);
        assert!(is_lh(&b), "31 bytes of zeros after the stream");
        b.push(0);
        assert!(!is_lh(&b), "32 are too many");
        b.truncate(end + 4);
        b[end + 2] = 1;
        assert!(!is_lh(&b), "the bytes after the stream are zeros");
        assert_eq!(decompress(&b).unwrap(), text, "a decode ignores them");
    }

    #[test]
    fn lh_round_trip_short_long_incompressible() {
        let text: Vec<u8> = (0..70_000u32).map(|i| (i * 7 % 13) as u8).collect();
        let mut mixed = noise(9000, 3);
        mixed.extend(vec![0xAB; 5000]);
        mixed.extend(noise(3000, 4));
        mixed.extend_from_within(100..4000);
        // a repeat from farther back than 4 KiB, and runs of every length up to 258 and past it
        let mut far = noise(20_000, 5);
        far.extend_from_within(0..3000);
        let mut runs = Vec::new();
        for n in 1..300 {
            runs.extend(vec![(n % 251) as u8; n]);
            runs.push(0xEE);
        }
        let all: Vec<u8> = (0..=255).collect();
        for data in [
            b"a".to_vec(),
            b"ab".to_vec(),
            b"abcabcabcabcabcabcabc".to_vec(),
            all,
            noise(5000, 1),
            vec![0; 100_000],
            text,
            mixed,
            far,
            runs,
        ] {
            let packed = compress(&data);
            assert!(is_lh(&packed), "{} bytes", data.len());
            assert_eq!(packed.len() % 4, 0, "padded to 4");
            assert_eq!(plain_len(&packed), Some(data.len() as u64));
            assert_eq!(decompress(&packed).unwrap(), data);
            assert_eq!(wrap::detect(&packed), Some(Wrap::Lh));
            assert_eq!(
                wrap::unwrap(&packed).unwrap(),
                (Some(Wrap::Lh), data.clone())
            );
        }
        assert!(compress(&[0; 100_000]).len() < 400, "repeats shrink");
        let noisy = noise(50_000, 7);
        assert!(compress(&noisy).len() < 50_000 + 2000, "noise grows little");
        let text: Vec<u8> = (0..70_000u32).map(|i| (i * 7 % 13) as u8).collect();
        let periodic = compress(&text);
        assert!(periodic.len() < 2000, "{} bytes", periodic.len());
    }

    #[test]
    fn lh_32bit_size_form() {
        // no sample has it: the codec's convention, as for LZ10 and LZ11
        let mut b = good_abc();
        b.splice(1..4, [0, 0, 0, 9, 0, 0, 0]);
        assert_eq!(plain_len(&b), Some(9));
        assert_eq!(decompress(&b).unwrap(), b"ABCABCABC");
        assert!(is_lh(&b));
        assert_eq!(wrap::plain_len(&b), Some(9));
        // the writer: 24 bits below 16 MiB, else 0 and 32 bits
        assert_eq!(header(9), [0x40, 9, 0, 0]);
        assert_eq!(header((1 << 24) - 1), [0x40, 0xFF, 0xFF, 0xFF]);
        assert_eq!(header(1 << 24), [0x40, 0, 0, 0, 0, 0, 0, 1]);
        // a size of 0 in both forms is no stream
        let mut zero = good_abc();
        zero.splice(1..4, [0, 0, 0, 0, 0, 0, 0]);
        assert!(!is_lh(&zero));
    }

    #[test]
    fn lh_hostile_trees_and_sizes_bounded() {
        let reserved = |b: &[u8]| {
            let mut out = Vec::new();
            let r = run(b, usize::MAX, Some(&mut out));
            assert!(out.capacity() < 4096, "{} reserved", out.capacity());
            r
        };
        // a length tree claiming 256 KiB in a short buffer
        let mut huge_tree = vec![0x40, 9, 0, 0, 0xFF, 0xFF];
        huge_tree.extend([0; 30]);
        assert!(reserved(&huge_tree).is_err());
        // 4 GiB and 64 MiB claimed by a few bytes
        let mut four = good_abc();
        four.splice(1..4, [0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF]);
        assert_eq!(plain_len(&four), Some(u64::from(u32::MAX)));
        assert!(reserved(&four).is_err());
        assert!(!is_lh(&four));
        let mut big = good_abc();
        big.splice(1..4, [0, 0, 0, 0, 0, 0, 4]);
        assert!(reserved(&big).is_err());
        assert!(!is_lh(&big));
        assert!(!looks_lh(&big, big.len()));
        // more than 1032 bytes per stored byte cannot be
        let mut ratio = good_abc();
        ratio[1..4].copy_from_slice(&(1032 * 21u32).to_le_bytes()[..3]);
        assert!(!is_lh(&ratio));
        assert!(!looks_lh(&ratio, ratio.len()));
        // a node whose child lies past the table, a copy past the size, a distance past the start
        assert!(decompress(&abc(9, "0", "110001111")).is_err());
        assert!(!is_lh(&abc(9, "0", "110001111")));
        assert!(
            decompress(&abc(8, "0", "110000001")).is_err(),
            "past the size"
        );
        assert!(
            decompress(&abc(9, "1", "110000001")).is_err(),
            "past the start"
        );
        // a deep chain whose two nodes per pair share their children: each checked once, not
        // per path, and a code of 1501 bits still decodes
        let pairs = 1500usize;
        let mut deep = vec![0x40, 1, 0, 0];
        let mut bits = String::from("000000000");
        for i in 2..=2 * pairs + 1 {
            bits.push_str(if i / 2 < pairs {
                "000000000"
            } else {
                "110000000"
            });
        }
        bits.push_str("001100001 001100010");
        let mut tree = msb_bits(&bits);
        let block = (2 + tree.len()).div_ceil(4) * 4;
        tree.resize(block - 2, 0);
        deep.extend(((block / 4 - 1) as u16).to_le_bytes());
        deep.extend(tree);
        deep.push(0);
        deep.extend(msb_bits("11000 00000 00001"));
        deep.push(0);
        deep.extend(vec![0; (pairs + 1).div_ceil(8)]);
        deep.resize(deep.len().div_ceil(4) * 4, 0);
        assert_eq!(decompress(&deep).unwrap(), b"a");
        assert!(is_lh(&deep));
        // an offset symbol of 31 asks for 30 extra bits and a distance far past the start
        let mut far = vec![0x40, 9, 0, 0, 2, 0];
        let mut tree =
            msb_bits("000000000 110000000 110000001 001000001 001000010 001000011 100000011");
        tree.resize(10, 0);
        far.extend(tree);
        far.push(0);
        far.extend(msb_bits("11000 11111 00000"));
        far.push(0);
        far.extend(msb_bits(&format!("00 01 10 11 0 {}", "1".repeat(30))));
        far.resize(far.len() + 4, 0);
        assert!(decompress(&far).is_err());
        // nothing past the cap is packed
        let over = vec![0u8; (64 << 20) + 1];
        assert!(matches!(
            compress_with(&over, &no_progress),
            Err(ArchiveError::Format { .. })
        ));
        assert!(!is_lh(b"\x40"));
        assert!(!is_lh(b""));
        assert!(!is_lh(&[0x40, 9, 0, 0]));
    }

    #[test]
    fn lh_every_prefix() {
        let data: Vec<u8> = (0..600u32).map(|i| (i * 7 % 13) as u8).collect();
        let packed = compress(&data);
        let end = validate(&packed).unwrap();
        for cut in 0..packed.len() {
            let part = &packed[..cut];
            if cut < end {
                assert!(decompress(part).is_err(), "cut {cut}");
                assert!(!is_lh(part), "cut {cut}");
            } else {
                assert_eq!(decompress(part).unwrap(), data, "cut {cut} in the padding");
            }
            let _ = wrap::detect(part);
            let _ = looks_lh(part, packed.len());
            if let Ok(p) = decompress_prefix(part, 50) {
                assert_eq!(p, data[..p.len()]);
            }
        }
        assert_eq!(decompress_prefix(&packed, 50).unwrap(), data[..50]);
        let hand = good_abc();
        for cut in 0..hand.len() {
            let _ = decompress(&hand[..cut]);
            let _ = is_lh(&hand[..cut]);
        }
    }

    #[test]
    fn lh_prefix_rounds_parse_the_trees_once() {
        let data: Vec<u8> = (0..20_000u32)
            .map(|i| (i * 7 % 251) as u8 ^ (i / 97) as u8)
            .collect();
        let packed = compress(&data);
        let (trees, made) = work_so_far();
        let mut p = Prefix::new(&packed).unwrap();
        for n in [100, 1000, 5000, 12_000] {
            assert_eq!(p.extend_to(n).unwrap(), &data[..n]);
        }
        let (t, m) = work_so_far();
        assert_eq!(t - trees, 2, "both trees parsed once");
        assert_eq!(
            m - made,
            12_000,
            "the bytes of the largest round, not their sum"
        );
        // a smaller round after a larger one decodes nothing
        assert_eq!(p.extend_to(10).unwrap(), &data[..10]);
        assert_eq!(p.extend_to(usize::MAX).unwrap(), &data[..]);
        assert_eq!(work_so_far().1 - m, (20_000 - 12_000) as u64);
    }

    #[test]
    fn lh_prefix_fails_like_the_one_shot_decoder() {
        let data: Vec<u8> = (0..600u32).map(|i| (i * 7 % 13) as u8).collect();
        let streams = [
            compress(&data),
            good_abc(),
            abc(9, "0", "110001111"),
            abc(8, "0", "110000001"),
            abc(9, "1", "110000001"),
            lh_literals(b"literals only, literals only"),
        ];
        let rounds: [&[usize]; 5] = [
            &[usize::MAX],
            &[1, 3, 7, 50, 700],
            &[4, 5, 6, 8, 9, 10],
            &[0, 2, 2, 1, 600, 599, 601],
            &[700, 3, 700, 5, 9],
        ];
        for (i, s) in streams.iter().enumerate() {
            for cut in 0..=s.len() {
                let part = &s[..cut];
                for steps in rounds {
                    let mut p = Prefix::new(part);
                    for &n in steps.iter() {
                        let one = decompress_prefix(part, n);
                        let resumed = match &mut p {
                            Ok(p) => p.extend_to(n).map(<[u8]>::to_vec),
                            Err(e) => Err(e.clone()),
                        };
                        assert_eq!(
                            resumed, one,
                            "stream {i}, cut {cut}, rounds {steps:?} at {n}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn at_sign_text_is_not_lh() {
        let mut texts: Vec<Vec<u8>> = [
            &b"@echo off\r\nset a=1\r\n"[..],
            b"@import url(style.css);\n",
            b"@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@",
            b"@\0\0\0\0\0\0\0",
            b"@\x01\0\0\0\0\0\0\0\0\0\0",
        ]
        .iter()
        .map(|t| t.to_vec())
        .collect();
        texts.push(vec![b'@'; 4096]);
        let mut x = 99u32;
        for k in 0..20_000usize {
            let n = 8 + k % 600;
            let mut t = vec![b'@'];
            t.extend((1..n).map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                b' ' + (x % 95) as u8
            }));
            texts.push(t);
        }
        for t in &texts {
            assert!(
                !is_lh(t),
                "{:?}",
                String::from_utf8_lossy(&t[..t.len().min(16)])
            );
            assert_eq!(wrap::detect(t), None);
            assert!(wrap::head(t, t.len(), 4).is_none());
        }
    }

    #[test]
    fn lh_random_buffers_no_false_positive() {
        let mut x = 7u32;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x
        };
        for k in 0..100_000usize {
            let n = 8 + (next() as usize) % 2048;
            let mut b: Vec<u8> = (0..n).map(|_| next() as u8).collect();
            b[0] = 0x40;
            if k % 2 == 0 {
                // small sizes and small trees, the likeliest to pass
                b[2] = 0;
                b[3] = 0;
                b[5] = 0;
            }
            assert!(!is_lh(&b), "buffer {k}");
        }
    }

    #[test]
    fn lh_tree_flattens_when_the_layout_fails() {
        // near-equal counts over 32 offsets: Huffman's tree is short but does not lay out within
        // the offset tree's reach of 7; flattened counts give one that does
        let mut freq = vec![
            25u64, 44, 23, 27, 22, 28, 29, 22, 35, 40, 33, 31, 37, 34, 39, 26, 39, 33, 38, 43, 22,
            30, 23, 31, 41, 44, 29, 29, 27, 26, 22, 31,
        ];
        let (nodes, root) = huffman(&freq);
        assert!(codes(&nodes, root, 32).is_some() && layout(&nodes, root, OFFSETS).is_none());
        let (table, c) = build_tree(&freq, OFFSETS);
        let (nodes, root) = chained(&freq, OFFSETS);
        let chain = codes(&nodes, root, 32).unwrap();
        let cost = |c: &[(u64, u32)]| -> u64 {
            c.iter()
                .zip(&freq)
                .map(|(&(_, n), f)| u64::from(n) * f)
                .sum()
        };
        assert!(
            cost(&c) < cost(&chain),
            "{} vs the chain's {}",
            cost(&c),
            cost(&chain)
        );
        for (sym, &(code, len)) in c.iter().enumerate() {
            let bits: Vec<u8> = (0..len).rev().map(|k| (code >> k) as u8 & 1).collect();
            assert_eq!(walk_code(&table, OFFSETS, &bits), Some(sym as u16));
        }
        // equal counts cannot flatten into another tree: the chain, every code walking back
        freq.fill(1);
        let (table, c) = build_tree(&freq, OFFSETS);
        let (nodes, root) = chained(&freq, OFFSETS);
        assert_eq!(c, codes(&nodes, root, 32).unwrap(), "the chain");
        assert_eq!(Some(table.clone()), layout(&nodes, root, OFFSETS));
        for (sym, &(code, len)) in c.iter().enumerate() {
            let bits: Vec<u8> = (0..len).rev().map(|k| (code >> k) as u8 & 1).collect();
            assert_eq!(walk_code(&table, OFFSETS, &bits), Some(sym as u16));
        }
    }

    #[test]
    fn lh_head_need_wants_a_plausible_size() {
        // "@echo off": a size of 0x686365 cannot come from 40 bytes
        let text = b"@echo off\r\nrem a batch file, not a stream\r\n";
        assert_eq!(head_need(text, text.len()), None);
        let head =
            wrap::read_head(&mut std::io::Cursor::new(&text[..]), 0x10, text.len(), None).unwrap();
        assert_eq!(head.len(), 0x10);
        // a size of 0 or above 64 MiB is no stream whatever the length
        let mut b = crate::testing::lh_long_literals(b"abc", 0);
        assert!(head_need(&b, usize::MAX).is_some());
        b[1..4].fill(0);
        b.splice(4..4, (65u32 << 20).to_le_bytes());
        assert_eq!(head_need(&b, usize::MAX), None);
    }

    #[test]
    fn lh_codes_stay_within_21_bits() {
        // Fibonacci counts: a plain Huffman code over 30 symbols is 29 bits deep
        let mut freq = vec![1u64, 1];
        while freq.len() < 30 {
            freq.push(freq[freq.len() - 1] + freq[freq.len() - 2]);
        }
        freq.resize(512, 0);
        let (table, codes) = build_tree(&freq, LENGTHS);
        let longest = codes.iter().map(|&(_, len)| len).max().unwrap();
        assert!(longest <= 21, "{longest} bits");
        // still a Huffman code over flattened counts, not the chain (5 bits for all 30)
        assert!(codes[29].1 <= 2, "the most frequent: {} bits", codes[29].1);
        for (sym, &(code, len)) in codes.iter().enumerate().take(30) {
            let bits: Vec<u8> = (0..len).rev().map(|k| (code >> k) as u8 & 1).collect();
            assert_eq!(walk_code(&table, LENGTHS, &bits), Some(sym as u16));
        }
        // a stream of such counts round-trips
        let mut data = Vec::new();
        for (sym, &f) in freq.iter().enumerate().take(30) {
            data.extend(std::iter::repeat_n(sym as u8 * 7, (f as usize).min(4000)));
        }
        assert_eq!(decompress(&compress(&data)).unwrap(), data);
    }

    #[test]
    fn lh_head_need_and_read_head() {
        // a long literal tree: its trees take more than the 0x40 bytes a probe reads first
        let plain = b"darc and more and more".to_vec();
        let b = crate::testing::lh_long_literals(&plain, 3);
        assert_eq!(decompress(&b).unwrap(), plain);
        assert!(is_lh(&b));
        let trees = 4 + 2 + (517 * 9usize).div_ceil(8).div_ceil(4) * 4 + 4;
        assert!(trees > 0x40);
        // the header alone tells where the offset tree's field is; then all
        let field = head_need(&b[..8], b.len()).unwrap();
        assert!(field > 8 && field <= trees - 3, "{field}");
        assert!(head_need(&b[..field], b.len()).unwrap() >= trees);
        assert_eq!(head_need(&b[..3], b.len()), None);
        assert_eq!(head_need(b"darc", 4), None);
        let head = wrap::read_head(&mut std::io::Cursor::new(&b[..]), 0x40, b.len(), None).unwrap();
        assert!(looks_lh(&head, b.len()));
        let (w, p) = wrap::head(&head, b.len(), 4).unwrap();
        assert_eq!((w, p.as_slice()), (Wrap::Lh, b"darc".as_slice()));
        // other bytes: just the base
        assert_eq!(
            wrap::read_head(&mut std::io::Cursor::new(&[7u8; 100][..]), 0x40, 100, None)
                .unwrap()
                .len(),
            0x40
        );
        // 11 bits a literal: more than 9 stored bytes per 8
        let need = wrap::stored_for(&head, b.len(), 1000);
        assert!(decompress_prefix(&b[..need.min(b.len())], 1000).is_ok());
        let long = crate::testing::lh_long_literals(&noise(4000, 2), 3);
        let need = wrap::stored_for(&long, long.len(), 4000);
        assert_eq!(
            decompress_prefix(&long[..need.min(long.len())], 4000)
                .unwrap()
                .len(),
            4000
        );
    }

    #[test]
    fn lh_chained_fallback_fits_every_count() {
        for (form, symbols) in [(LENGTHS, 512), (OFFSETS, 32)] {
            for n in 2..=symbols {
                // skewed counts, so the groups differ in depth
                let mut freq: Vec<u64> = (0..n as u64).map(|i| 1 + i * i).collect();
                freq.resize(symbols, 0);
                let (nodes, root) = chained(&freq, form);
                let table = layout(&nodes, root, form).expect("the chain lays out");
                let codes = codes(&nodes, root, symbols).expect("short codes");
                for (sym, &(code, len)) in codes.iter().enumerate().take(n) {
                    let bits: Vec<u8> = (0..len).rev().map(|k| (code >> k) as u8 & 1).collect();
                    assert_eq!(
                        walk_code(&table, form, &bits),
                        Some(sym as u16),
                        "{n}: {sym}"
                    );
                }
            }
        }
    }

    #[test]
    fn lh_padded_member_is_seen_up_to_its_alignment() {
        let plain = b"padded padded padded padded".to_vec();
        let mut packed = compress(&plain);
        let end = validate(&packed).unwrap();
        packed.resize(end + 0x7F, 0);
        assert_eq!(wrap::detect(&packed), None, "more than 31 zeros");
        assert_eq!(wrap::detect_padded(&packed, 0x80), Some(Wrap::Lh));
        assert_eq!(wrap::detect_padded(&packed, 0x7F), None);
        assert_eq!(
            wrap::unwrap_padded(&packed, 0x80).unwrap(),
            (Some(Wrap::Lh), plain)
        );
        packed.push(1);
        assert_eq!(
            wrap::detect_padded(&packed, 0x1000),
            None,
            "padding is zeros"
        );
    }

    #[test]
    fn lh_trees_fit_every_shape() {
        let check = |freq: &[u64], form: Form| {
            let (table, codes) = build_tree(freq, form);
            for (sym, &(code, len)) in codes.iter().enumerate() {
                if freq[sym] == 0 {
                    continue;
                }
                let bits: Vec<u8> = (0..len).rev().map(|k| (code >> k) as u8 & 1).collect();
                assert_eq!(
                    walk_code(&table, form, &bits),
                    Some(sym as u16),
                    "symbol {sym}"
                );
            }
        };
        let mut shapes: Vec<Vec<u64>> = vec![vec![1; 512], vec![5; 256]];
        let mut few = vec![1000; 256];
        few.extend([1, 1, 2, 3, 0, 0, 1]);
        few.resize(512, 0);
        shapes.push(few);
        shapes.push((0..512).map(|i| 1u64 << (i % 40)).collect());
        let mut fib = vec![1u64, 1];
        while fib.len() < 512 {
            let n = fib[fib.len() - 1].saturating_add(fib[fib.len() - 2]);
            fib.push(n.min(1 << 50));
        }
        shapes.push(fib);
        let mut x = 3u32;
        for _ in 0..200 {
            shapes.push(
                (0..512)
                    .map(|_| {
                        x ^= x << 13;
                        x ^= x >> 17;
                        x ^= x << 5;
                        u64::from(x % 4) * u64::from(x >> 20)
                    })
                    .collect(),
            );
        }
        for n in [0, 1, 2, 3, 100, 255, 256, 257, 300, 511] {
            let mut f = vec![1u64; n];
            f.resize(512, 0);
            shapes.push(f);
        }
        for f in &shapes {
            check(f, LENGTHS);
        }
        for f in [
            vec![1u64; 16],
            vec![1; 32],
            vec![0; 32],
            (0..32).map(|i| 1 << i).collect(),
        ] {
            check(&f, OFFSETS);
        }
    }

    #[test]
    fn lh_member_packed_again() {
        let inner = darc_bytes(&[("a.bin", b"deep deep deep deep".to_vec())]);
        let mut lh = compress(&inner);
        lh.resize(lh.len().div_ceil(32) * 32, 0);
        assert!(is_lh(&lh));
        let top = garc_bytes(0x0400, 4, &[vec![(0, lh.clone(), 0)]]);
        let path: Vec<String> = ["0000", "a.bin"].iter().map(|s| s.to_string()).collect();
        let len = top.len() as u64;
        let budget = Budget::new(1 << 20);
        let b = Bounds {
            max: 1 << 20,
            budget: &budget,
            progress: &no_progress,
        };
        let levels = nested::open(Kind::Garc, &mut Cursor::new(&top), len, &path, &b, "f").unwrap();
        assert_eq!(levels[0].wrap, Some(Wrap::Lh));
        assert_eq!(levels[1].plain(), b"deep deep deep deep");
        drop(levels);
        let mut edit = Edit::default();
        edit.set(&path, b"deeper, longer and changed".to_vec());
        let replace = nested::apply_members(
            Kind::Garc,
            &mut Cursor::new(&top),
            len,
            &edit.members,
            1,
            &b,
            "f",
        )
        .unwrap();
        let mut out = Vec::new();
        container::rebuild(Kind::Garc, &mut Cursor::new(&top), &replace.bytes, &mut out).unwrap();
        let new = nested::open(
            Kind::Garc,
            &mut Cursor::new(&out),
            out.len() as u64,
            &path,
            &b,
            "f",
        )
        .unwrap();
        assert_eq!(new[0].wrap, Some(Wrap::Lh), "packed again with its codec");
        assert_eq!(new[1].plain(), b"deeper, longer and changed");
        assert_eq!(
            new[0].stored.len() % 32,
            0,
            "padded to 32 as the original was"
        );
        // padded to 4 when the original was not a multiple of 32
        let short = compress(b"some some some some");
        let short = if short.len() % 32 == 0 {
            [short, vec![0; 4]].concat()
        } else {
            short
        };
        let again = wrap::rewrap(Some(Wrap::Lh), &short, b"other other".to_vec()).unwrap();
        assert_eq!(decompress(&again).unwrap(), b"other other");
        assert_eq!(again.len(), compress(b"other other").len());
        // unchanged: the very bytes
        assert_eq!(
            wrap::rewrap(Some(Wrap::Lh), &lh, inner.clone()).unwrap(),
            lh
        );
        assert!(wrap::pack(Wrap::Lh, Vec::new()).unwrap().is_empty());
        assert_eq!(Wrap::Lh.name(), "CX LH");
        assert_eq!(wrap::by_type(&lh), Some(Wrap::Lh));
        let (w, p) = wrap::head(&lh, lh.len(), 4).unwrap();
        assert_eq!((w, p.as_slice()), (Wrap::Lh, b"darc".as_slice()));
    }

    #[test]
    fn lh_progress_and_cancel() {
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
        wrap::pack_with(Wrap::Lh, data.clone(), &note).unwrap();
        let seen = seen.into_inner();
        assert_eq!(
            seen.iter().filter(|&&(done, _)| done == 0).count(),
            1,
            "{seen:?}"
        );
        let end = data.len() as u64;
        assert_eq!(seen.last(), Some(&(end, end)));
        let ends = seen.iter().filter(|&&(done, _)| done == end).count();
        assert_eq!(ends, 1, "the end reported once");
        assert!(matches!(
            wrap::pack_with(Wrap::Lh, data, &stop),
            Err(ArchiveError::Cancelled)
        ));
    }
}
