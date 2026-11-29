//! NARC (`.narc`, and the NARCs Camelot and others name `.ctpk`, `.nbch`, `.ctplt`, `.arc`):
//! the Nitro archive.
//!
//! A 0x10-byte header (magic, byte-order mark `FE FF` for little-endian or `FF FE` for big,
//! version, file size, header size, chunk count), then three chunks, each a magic and its size:
//! BTAF (the file count and one start/end pair per file, relative to GMIF's data), BTNF (the
//! Nitro name table: one 8-byte entry per folder, the root's last field the folder count, and per
//! folder a sub-table of names, a file's length byte below 0x80 and a folder's above with its id)
//! and GMIF (the data). A BTNF with more than the root gives every file a path (`dir/file`, the
//! segment); without, a file's segment is its index.
//!
//! A rebuild keeps the members' order, gaps and padding; a member that grows past the next one
//! moves everything after it by a multiple of 4, so every member stays on 4 bytes, and GMIF
//! ends where it did modulo 4. A member that is a whole Camelot 0x60 stream
//! ([`crate::camelot::validate`]) is seen through like any packed member; [`is_camelot`] is only
//! its header.

use std::collections::BTreeMap;
use std::ops::Range;

use crate::container::{lay_out, no_member};
use crate::sarc::{Order, ambiguous};
use crate::{ArchiveError, address};

const WHAT: &str = "NARC";

/// The fixed header's length.
pub const HEADER: usize = 0x10;
/// The most first bytes (header and tables, up to GMIF's data) a NARC may need read.
pub const MAX_TABLES: usize = 16 << 20;
/// The alignment members keep.
const STEP: u64 = 4;

/// One file of a NARC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    /// Its data, relative to GMIF's data.
    pub start: u32,
    pub end: u32,
    /// Its path from BTNF (folders joined by `/`), in a named NARC.
    pub path: Option<Vec<u8>>,
}

/// A NARC's tables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Narc {
    pub order: Order,
    /// Where BTAF's first pair is.
    pub pairs: usize,
    /// Where GMIF is, and its data.
    pub gmif: usize,
    pub data: usize,
    /// Whether BTNF names the files.
    pub named: bool,
    pub files: Vec<File>,
}

/// Where the chunks sit.
struct Chunks {
    btaf: usize,
    count: usize,
    btnf: Range<usize>,
    gmif: Range<usize>,
}

/// How far a walk of the chunk chain got.
enum Walk {
    /// No NARC.
    No,
    /// The head ends before `at`; `sure` once the header and BTAF are seen and right.
    Need {
        at: usize,
        sure: bool,
    },
    Found(Order, Chunks),
}

fn order_of(head: &[u8]) -> Option<Order> {
    match head.get(4..6)? {
        [0xFE, 0xFF] => Some(Order::Little),
        [0xFF, 0xFE] => Some(Order::Big),
        _ => None,
    }
}

/// The chunk chain of the NARC `head` starts (`len` bytes long): each chunk's magic where the one
/// before ends, BTAF large enough for its count, BTNF for the root's entry, GMIF within `len`.
fn walk(head: &[u8], len: u64) -> Walk {
    let whole = head.len() as u64 >= len;
    let need = |at: usize, sure: bool| {
        if whole {
            Walk::No
        } else {
            Walk::Need { at, sure }
        }
    };
    if head.len() < HEADER {
        return need(HEADER, false);
    }
    let Some(order) = order_of(head).filter(|_| head.starts_with(b"NARC")) else {
        return Walk::No;
    };
    let u32_at = |at: usize| order.u32(head, at).map(|v| v as usize);
    let hs = order.u16(head, 0xC).map_or(0, usize::from);
    // the file size field: equal to the length in every sample, so a rebuild may rewrite it
    if hs < HEADER || order.u32(head, 8).map(u64::from) != Some(len) {
        return Walk::No;
    }
    let mut at = hs;
    let mut chunks = Vec::with_capacity(3);
    for (magic, least) in [(b"BTAF", 12), (b"BTNF", 16), (b"GMIF", 8)] {
        let sure = !chunks.is_empty();
        let Some(size) = u32_at(at + 4) else {
            return need(at + 8, sure);
        };
        if head.get(at..at + 4) != Some(magic.as_slice()) || size < least {
            return Walk::No;
        }
        let end = at as u64 + size as u64;
        if end > len {
            return Walk::No;
        }
        chunks.push(at..end as usize);
        if magic == b"BTAF" {
            // a u16 count at +8 in either order; big-endian NARCs are only synthetic (no sample)
            let Some(count) = order.u16(head, at + 8) else {
                return need(at + 12, false);
            };
            if 12 + 8 * usize::from(count) > size {
                return Walk::No;
            }
        }
        at = end as usize;
    }
    let btaf = chunks[0].start;
    let count = order.u16(head, btaf + 8).map_or(0, usize::from);
    Walk::Found(
        order,
        Chunks {
            btaf,
            count,
            btnf: chunks[1].clone(),
            gmif: chunks[2].clone(),
        },
    )
}

/// Whether `head` (the first bytes of a file `len` bytes long) starts as a NARC: the magic, a
/// byte-order mark at 4 and the BTAF, BTNF and GMIF chunks one after another within `len`. Chunks
/// past a cut `head` are taken on what it shows of the header and BTAF.
pub fn is_narc(head: &[u8], len: u64) -> bool {
    match walk(head, len) {
        Walk::No => false,
        Walk::Need { sure, .. } => sure,
        Walk::Found(..) => true,
    }
}

/// How many first bytes [`read_head`] needs, as far as `head` (the first bytes of a file `len`
/// bytes long) shows: read that many and ask again until it no longer grows. `None` when they
/// are no NARC.
pub fn head_len(head: &[u8], len: u64) -> Option<usize> {
    match walk(head, len) {
        Walk::No => None,
        Walk::Need { at, .. } => Some(at),
        Walk::Found(_, c) => Some(c.gmif.start + 8),
    }
}

/// Whether a member's stored bytes start with the Camelot 0x60 header: the byte 0x60, then an
/// unpacked size (24 bits, little-endian) above 0 and at least the stream's length (the stored
/// bytes less the header's 4). 24 bits keep it under 16 MiB, so no upper bound is needed. A header
/// only: whether the member is a stream is for [`crate::camelot::validate`].
pub fn is_camelot(stored: &[u8]) -> bool {
    is_camelot_head(stored, stored.len() as u64)
}

/// [`is_camelot`] of a member stored as `len` bytes whose first ones are `head` (4 are enough).
pub fn is_camelot_head(head: &[u8], len: u64) -> bool {
    match head {
        [0x60, a, b, c, ..] => {
            let size = u64::from(u32::from_le_bytes([*a, *b, *c, 0]));
            size > 0 && size >= len.saturating_sub(4)
        }
        _ => false,
    }
}

impl File {
    /// Its stored bytes' length.
    pub fn len(&self) -> u32 {
        self.end - self.start
    }

    /// Whether it stores no bytes.
    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }

    /// Its name as a member gives it: its path when it is UTF-8.
    pub fn shown_name(&self) -> Option<String> {
        let path = std::str::from_utf8(self.path.as_deref()?).ok()?;
        Some(path.to_string())
    }
}

impl Narc {
    /// The absolute range of `f`'s data.
    pub fn range(&self, f: &File) -> Range<u64> {
        let base = self.data as u64;
        base + u64::from(f.start)..base + u64::from(f.end)
    }

    /// How an address names file `i`: its path, or its index in a nameless NARC (or when its
    /// path is not UTF-8).
    pub fn segment(&self, i: usize) -> String {
        self.files[i].shown_name().unwrap_or_else(|| i.to_string())
    }

    /// Whether its files are addressed by index: no file has a UTF-8 path (a nameless NARC, or
    /// one whose paths are all not UTF-8), as its members show no name.
    pub fn numbered(&self) -> bool {
        self.files.iter().all(|f| f.shown_name().is_none())
    }

    /// The file `segment` names ([`pick`]).
    pub fn find(&self, segment: &str) -> Result<Option<usize>, ArchiveError> {
        let segments: Vec<String> = (0..self.files.len()).map(|i| self.segment(i)).collect();
        pick(&segments, self.numbered(), segment)
    }
}

/// The place in `segments` (a NARC's, in file order) that `segment` names: its index (any number
/// of leading zeros) when `numbered`, else the one segment spelled so; a segment naming more than
/// one is an error. The container model and [`rebuild`] both go through it.
pub fn pick<S: AsRef<str>>(
    segments: &[S],
    numbered: bool,
    segment: &str,
) -> Result<Option<usize>, ArchiveError> {
    if numbered {
        return Ok(address::number(segment).filter(|&i| i < segments.len()));
    }
    let mut hits = (segments.iter().enumerate()).filter(|(_, s)| s.as_ref() == segment);
    match (hits.next(), hits.count()) {
        (None, _) => Ok(None),
        (Some((i, _)), 0) => Ok(Some(i)),
        (Some(_), more) => Err(ambiguous(WHAT, segment, more + 1)),
    }
}

/// The NARC in `b`.
pub fn read(b: &[u8]) -> Result<Narc, ArchiveError> {
    read_head(b, b.len() as u64)
}

/// The NARC whose first bytes are `head` (at least [`head_len`] of them) and whose length is
/// `len`. Every count, offset and range is checked against them.
pub fn read_head(head: &[u8], len: u64) -> Result<Narc, ArchiveError> {
    let bad = |why: &str| ArchiveError::format(WHAT, why);
    let (order, c) = match walk(head, len) {
        Walk::Found(order, c) if c.gmif.start + 8 <= head.len() => (order, c),
        Walk::No => return Err(bad("no NARC header with BTAF, BTNF and GMIF")),
        _ => return Err(bad("the tables end early")),
    };
    let data = c.gmif.start + 8;
    let room = (c.gmif.end - data) as u64;
    let pairs = c.btaf + 12;
    let mut files = Vec::with_capacity(c.count);
    for i in 0..c.count {
        let at = pairs + 8 * i;
        let (Some(start), Some(end)) = (order.u32(head, at), order.u32(head, at + 4)) else {
            return Err(bad("the tables end early"));
        };
        if start > end || u64::from(end) > room {
            return Err(bad("a file runs past the data"));
        }
        files.push(File {
            start,
            end,
            path: None,
        });
    }
    let fnt = &head[c.btnf.start + 8..c.btnf.end];
    let named = match names(fnt, order, c.count, len)? {
        Some(paths) => {
            for (f, path) in files.iter_mut().zip(paths) {
                f.path = Some(path);
            }
            true
        }
        None => false,
    };
    Ok(Narc {
        order,
        pairs,
        gmif: c.gmif.start,
        data,
        named,
        files,
    })
}

/// The paths of a NARC's `count` files from its name table `fnt` (in a file of `len` bytes), or
/// `None` when it holds only an empty root. Each folder is read once (a folder reached twice is a
/// loop, refused) and every file must get exactly one path. Folders keep their parent and name,
/// so no path is copied before all are known; the bytes scanned are bounded by a multiple of the
/// table's length, and the paths together by 4 times it (the samples need 1.07 at most) and by
/// `len`.
fn names(
    fnt: &[u8],
    order: Order,
    count: usize,
    len: u64,
) -> Result<Option<Vec<Vec<u8>>>, ArchiveError> {
    let bad = |why: &str| ArchiveError::format(WHAT, why);
    let u16_at = |at: usize| order.u16(fnt, at).map(usize::from);
    let u32_at = |at: usize| order.u32(fnt, at).map(|v| v as usize);
    let dirs = u16_at(6).ok_or_else(|| bad("no root folder"))?;
    if dirs == 0 || 8 * dirs > fnt.len() {
        return Err(bad("a folder count past the name table"));
    }
    let sub_table = |d: usize| {
        u32_at(8 * d)
            .filter(|&at| at < fnt.len())
            .ok_or_else(|| bad("a sub-table past the name table"))
    };
    if dirs == 1 && fnt[sub_table(0)?] == 0 {
        return Ok(None);
    }
    let mut scan_left = 4 * fnt.len() + 0x1000;
    // each folder's parent and name, and its path's length with the closing `/`
    let mut folder: Vec<Option<(usize, Range<usize>)>> = vec![None; dirs];
    let mut prefix = vec![0usize; dirs];
    let mut seen = vec![false; dirs];
    let mut file: Vec<Option<(usize, Range<usize>)>> = vec![None; count];
    let mut total = 0usize;
    let mut stack = vec![0usize];
    while let Some(d) = stack.pop() {
        if std::mem::replace(&mut seen[d], true) {
            return Err(bad("a folder loop"));
        }
        let mut at = sub_table(d)?;
        let mut id = u16_at(8 * d + 4).ok_or_else(|| bad("a folder entry ends early"))?;
        loop {
            let unended = || bad("a sub-table without its end");
            let c = *fnt.get(at).ok_or_else(unended)?;
            at += 1;
            if c == 0 {
                break;
            }
            let n = usize::from(c & 0x7F);
            if n == 0 || at + n > fnt.len() {
                return Err(unended());
            }
            let name = at..at + n;
            at += n;
            scan_left = scan_left
                .checked_sub(1 + n)
                .ok_or_else(|| bad("names read more than once"))?;
            if c < 0x80 {
                let slot = file
                    .get_mut(id)
                    .ok_or_else(|| bad("a name past the files"))?;
                if slot.replace((d, name)).is_some() {
                    return Err(bad("a file named twice"));
                }
                total += prefix[d] + n;
                id += 1;
            } else {
                let sub = u16_at(at).ok_or_else(unended)?;
                at += 2;
                let k = sub & 0x0FFF;
                if sub & 0xF000 != 0xF000 || k >= dirs {
                    return Err(bad("a folder id past the folders"));
                }
                if folder[k].is_none() && !seen[k] {
                    prefix[k] = prefix[d] + n + 1;
                }
                folder[k] = Some((d, name));
                stack.push(k);
            }
        }
    }
    let limit = (4 * fnt.len()).min(usize::try_from(len).unwrap_or(usize::MAX)) + 0x1000;
    if total > limit {
        return Err(bad("paths longer than the name table allows"));
    }
    let mut paths = Vec::with_capacity(count);
    for f in file {
        let (mut d, name) = f.ok_or_else(|| bad("a file without a name"))?;
        let mut path = Vec::with_capacity(prefix[d] + name.len());
        path.extend(&fnt[name]);
        // the folders from the file up, each reversed in, the whole reversed at the end
        path.reverse();
        while let Some((parent, name)) = folder[d].clone() {
            path.push(b'/');
            path.extend(fnt[name].iter().rev());
            d = parent;
        }
        path.reverse();
        paths.push(path);
    }
    Ok(Some(paths))
}

/// The NARC in `b` with the files `replace` names (by segment) swapped in, by the rules in the
/// module notes. A segment naming no file, or more than one, is an error.
pub fn rebuild(b: &[u8], replace: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>, ArchiveError> {
    let n = read(b)?;
    let order = n.order;
    let mut new: Vec<Option<&[u8]>> = vec![None; n.files.len()];
    let segments: Vec<String> = (0..n.files.len()).map(|i| n.segment(i)).collect();
    let numbered = n.numbered();
    for (segment, bytes) in replace {
        let i = pick(&segments, numbered, segment)?.ok_or_else(|| no_member(segment))?;
        new[i] = Some(bytes);
    }
    let ranges: Vec<Range<u64>> = n.files.iter().map(|f| n.range(f)).collect();
    let mut out = b[..n.data].to_vec();
    let placed = lay_out(&mut out, b, n.data as u64, &ranges, &new, STEP, WHAT)?;
    // GMIF ends where it did modulo 4: the padding after the last member grows by up to 3 bytes
    // (of its own fill, else zeros) when that member's new length moved it off
    let gmif_end = (n.gmif as u64) + u64::from(order.u32(b, n.gmif + 4).unwrap_or_default());
    let last = ranges.iter().map(|r| r.end).max().unwrap_or(n.data as u64);
    let new_last = placed.iter().map(|p| p.1).max().unwrap_or(n.data as u64);
    let new_gmif_end = gmif_end + new_last - last;
    let extra = (gmif_end % 4 + 4 - new_gmif_end % 4) % 4;
    if extra > 0 {
        let fill = if gmif_end > last { b[last as usize] } else { 0 };
        let tail = out.split_off(new_last as usize);
        out.resize(out.len() + extra as usize, fill);
        out.extend(tail);
    }

    let too_large = || ArchiveError::format(WHAT, "the NARC would be larger than 4 GiB");
    let rel = |v: u64| u32::try_from(v - n.data as u64).map_err(|_| too_large());
    for (i, (start, end)) in placed.into_iter().enumerate() {
        let at = n.pairs + 8 * i;
        out[at..at + 4].copy_from_slice(&order.bytes32(rel(start)?));
        out[at + 4..at + 8].copy_from_slice(&order.bytes32(rel(end)?));
    }
    let grown = out.len() as i64 - b.len() as i64;
    let old = i64::from(order.u32(b, n.gmif + 4).unwrap_or_default());
    let gmif_size = u32::try_from(old + grown).map_err(|_| too_large())?;
    out[n.gmif + 4..n.gmif + 8].copy_from_slice(&order.bytes32(gmif_size));
    // the file size field equals the length ([`is_narc`] checks it)
    let size = u32::try_from(out.len()).map_err(|_| too_large())?;
    out[8..12].copy_from_slice(&order.bytes32(size));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::container::{self, Kind, Member};
    use crate::nested::{self, Bounds, Budget, Edit};
    use crate::testing::{darc_bytes, narc_bytes};
    use crate::wrap::{self, Wrap};
    use std::collections::BTreeMap;
    use std::io::Cursor;

    const FILES: [(&str, &[u8]); 4] = [
        ("a.bin", b"alpha"),
        ("tex/b.ctpk", b"bravo bravo"),
        ("tex/sub/c", b""),
        ("d", b"delta!"),
    ];

    fn listed(b: &[u8]) -> Vec<Member> {
        container::list(Kind::Narc, &mut Cursor::new(b), b.len() as u64).unwrap()
    }

    fn bytes_of(b: &[u8], segment: &str) -> Vec<u8> {
        let members = listed(b);
        let m = container::find(Kind::Narc, &members, segment).unwrap();
        container::read(Kind::Narc, &mut Cursor::new(b), m).unwrap()
    }

    fn rebuilt(b: &[u8], replace: &[(&str, &[u8])]) -> Vec<u8> {
        let replace = replace
            .iter()
            .map(|(s, v)| (s.to_string(), v.to_vec()))
            .collect();
        let mut out = Vec::new();
        container::rebuild(Kind::Narc, &mut Cursor::new(b), &replace, &mut out).unwrap();
        out
    }

    fn u32_of(big: bool, b: &[u8], at: usize) -> u32 {
        let x = b[at..at + 4].try_into().unwrap();
        if big {
            u32::from_be_bytes(x)
        } else {
            u32::from_le_bytes(x)
        }
    }

    #[test]
    fn narc_round_trip_named_and_nameless() {
        for big in [false, true] {
            let b = narc_bytes(big, true, 4, &FILES);
            assert!(is_narc(&b, b.len() as u64));
            assert_eq!(container::detect(&b, b.len() as u64), Some(Kind::Narc));
            let members = listed(&b);
            let mut segments: Vec<&str> = members.iter().map(|m| m.segment.as_str()).collect();
            segments.sort();
            assert_eq!(segments, ["a.bin", "d", "tex/b.ctpk", "tex/sub/c"]);
            for m in &members {
                assert_eq!(m.name.as_deref(), Some(m.segment.as_str()));
            }
            for (name, data) in FILES {
                assert_eq!(bytes_of(&b, name), data, "{name}");
            }
            assert!(
                container::find(Kind::Narc, &members, "0").is_none(),
                "names only"
            );
            assert_eq!(rebuilt(&b, &[]), b, "unchanged");
            assert_eq!(rebuilt(&b, &[("d", b"delta!")]), b, "the same bytes");

            let b = narc_bytes(big, false, 4, &FILES);
            assert_eq!(container::detect(&b, b.len() as u64), Some(Kind::Narc));
            let members = listed(&b);
            let segments: Vec<&str> = members.iter().map(|m| m.segment.as_str()).collect();
            assert_eq!(segments, ["0", "1", "2", "3"]);
            assert!(members.iter().all(|m| m.name.is_none()));
            assert_eq!(bytes_of(&b, "0"), b"alpha");
            // numbered folder by folder: the root's a.bin and d, then tex/b.ctpk
            assert_eq!(bytes_of(&b, "02"), b"bravo bravo", "numbered like a pack");
            assert!(container::find(Kind::Narc, &members, "4").is_none());
            assert_eq!(rebuilt(&b, &[]), b, "unchanged");
        }
    }

    #[test]
    fn narc_replace_and_grow() {
        for (big, step) in [(false, 4usize), (true, 0x20), (false, 0x80)] {
            let b = narc_bytes(big, true, step, &FILES);
            let before = listed(&b);
            // the same size: only its bytes differ
            let a = before.iter().find(|m| m.segment == "a.bin").unwrap();
            let new = rebuilt(&b, &[("a.bin", b"ALPHA")]);
            assert_eq!(new.len(), b.len());
            for (i, (x, y)) in b.iter().zip(&new).enumerate() {
                assert!(x == y || a.range.contains(&(i as u64)), "byte {i}");
            }
            // shrunk: the others keep their places
            let new = rebuilt(&b, &[("a.bin", b"al")]);
            assert_eq!(bytes_of(&new, "a.bin"), b"al");
            for m in listed(&new).iter().filter(|m| m.segment != "a.bin") {
                let old = before.iter().find(|o| o.segment == m.segment).unwrap();
                assert_eq!(m.range, old.range);
            }
            // grown: later members move in 4-byte steps, keep their bytes and the gaps before them
            let grown = vec![7u8; 0x123];
            let new = rebuilt(&b, &[("a.bin", &grown)]);
            for m in listed(&new) {
                let old = before.iter().find(|o| o.segment == m.segment).unwrap();
                assert_eq!(m.range.start % 4, 0, "{}", m.segment);
                assert_eq!((m.range.start - old.range.start) % 4, 0);
                let want = if m.segment == "a.bin" {
                    grown.clone()
                } else {
                    bytes_of(&b, &m.segment)
                };
                assert_eq!(bytes_of(&new, &m.segment), want);
            }
            let gmif = new.windows(4).position(|w| w == b"GMIF").unwrap();
            assert_eq!(u32_of(big, &new, 8) as usize, new.len(), "the file size");
            assert_eq!(
                gmif + u32_of(big, &new, gmif + 4) as usize,
                new.len(),
                "GMIF"
            );
            // the last member grown or shrunk by a length off 4: the file stays on 4 bytes
            for (segment, bytes) in [
                ("tex/sub/c", b"12345".as_slice()),
                ("tex/b.ctpk", b"bravo bravo!"),
                ("tex/b.ctpk", b"b"),
            ] {
                let new = rebuilt(&b, &[(segment, bytes)]);
                assert_eq!(new.len() % 4, 0, "{segment} {}", bytes.len());
                assert_eq!(bytes_of(&new, segment), bytes);
                let gmif = new.windows(4).position(|w| w == b"GMIF").unwrap();
                assert_eq!(gmif + u32_of(big, &new, gmif + 4) as usize, new.len());
                assert_eq!(u32_of(big, &new, 8) as usize, new.len());
                for m in listed(&new).iter().filter(|m| m.segment != segment) {
                    assert_eq!(bytes_of(&new, &m.segment), bytes_of(&b, &m.segment));
                }
            }
            let mut out = Vec::new();
            let bad = BTreeMap::from([("nope".to_string(), vec![1])]);
            assert!(container::rebuild(Kind::Narc, &mut Cursor::new(&b), &bad, &mut out).is_err());
        }
    }

    fn bounds(budget: &Budget) -> Bounds<'_> {
        Bounds {
            max: 1 << 26,
            budget,
            progress: &wrap::no_progress,
        }
    }

    #[test]
    fn narc_in_yaz0() {
        let narc = narc_bytes(false, true, 4, &FILES);
        let szs = wrap::pack(Wrap::Yaz0, narc.clone()).unwrap();
        let (w, plain) = wrap::unwrap(&szs).unwrap();
        assert_eq!((w, &plain), (Some(Wrap::Yaz0), &narc));
        assert_eq!(
            container::detect(&plain, plain.len() as u64),
            Some(Kind::Narc)
        );

        let darc = darc_bytes(&[("stage.narc", szs)]);
        let budget = Budget::new(1 << 30);
        let b = bounds(&budget);
        let path = ["stage.narc".to_string(), "tex/b.ctpk".to_string()];
        let n = darc.len() as u64;
        let levels = nested::open(Kind::Darc, &mut Cursor::new(&darc), n, &path, &b, "x").unwrap();
        assert_eq!(levels[0].wrap, Some(Wrap::Yaz0));
        assert_eq!(levels[1].plain(), b"bravo bravo");
        drop(levels);

        let mut edit = Edit::default();
        edit.set(&path, b"changed, and longer".to_vec());
        let replace = nested::apply_members(
            Kind::Darc,
            &mut Cursor::new(&darc),
            n,
            &edit.members,
            1,
            &b,
            "x",
        )
        .unwrap();
        let mut new = Vec::new();
        container::rebuild(
            Kind::Darc,
            &mut Cursor::new(&darc),
            &replace.bytes,
            &mut new,
        )
        .unwrap();
        let n = new.len() as u64;
        let levels = nested::open(Kind::Darc, &mut Cursor::new(&new), n, &path, &b, "x").unwrap();
        assert_eq!(levels[0].wrap, Some(Wrap::Yaz0));
        assert_eq!(levels[1].plain(), b"changed, and longer");
        let other = ["stage.narc".to_string(), "d".to_string()];
        let levels = nested::open(Kind::Darc, &mut Cursor::new(&new), n, &other, &b, "x").unwrap();
        assert_eq!(levels[1].plain(), b"delta!");
    }

    /// A Camelot-packed member: 0x60, the unpacked size in 24 bits, then its stream.
    fn camelot(size: u32, stream: &[u8]) -> Vec<u8> {
        let mut b = (size << 8 | 0x60).to_le_bytes().to_vec();
        b.extend(stream);
        b
    }

    #[test]
    fn camelot_member_stays_hex() {
        let packed = camelot(40, &[0x55; 12]);
        assert!(is_camelot(&packed));
        assert_eq!(wrap::detect(&packed), None, "not a wrapper");
        assert_eq!(container::detect(&packed, packed.len() as u64), None);
        // a size of at least the stream's length (stored less the 4 header bytes), any above
        assert!(is_camelot(&camelot(12, &[0; 12])));
        assert!(!is_camelot(&camelot(11, &[0; 12])));
        assert!(
            is_camelot(&camelot(0xFF_FFFF, &[0; 12])),
            "far above 9 times"
        );
        assert!(!is_camelot(&camelot(0, &[])), "a zero size");
        assert!(!is_camelot(&[0x60, 1, 0]));
        assert!(!is_camelot(&camelot(40, &[0; 12])[1..]));

        let narc = narc_bytes(false, false, 4, &[("x", &packed), ("y", b"plain")]);
        let budget = Budget::new(1 << 30);
        let b = bounds(&budget);
        let n = narc.len() as u64;
        let path = ["0".to_string()];
        let levels = nested::open(Kind::Narc, &mut Cursor::new(&narc), n, &path, &b, "x").unwrap();
        assert_eq!(levels[0].wrap, None, "no decode attempted");
        assert_eq!(levels[0].plain(), packed.as_slice());
        let deeper = ["0".to_string(), "0".to_string()];
        assert!(nested::open(Kind::Narc, &mut Cursor::new(&narc), n, &deeper, &b, "x").is_err());
    }

    #[test]
    fn ambiguous_names_are_refused() {
        // two folders of one name, each with a file "y", give the path "p/y" twice
        let mut b = narc_bytes(
            false,
            true,
            4,
            &[("p/y", b"one"), ("q/y", b"two"), ("z", b"3")],
        );
        let at = b.windows(2).position(|w| w == [0x81, b'q']).unwrap();
        b[at + 1] = b'p';
        let members = listed(&b);
        assert_eq!(members.iter().filter(|m| m.segment == "p/y").count(), 2);
        assert!(container::find(Kind::Narc, &members, "p/y").is_none());
        let err = container::lookup(
            Kind::Narc,
            &mut Cursor::new(&b),
            b.len() as u64,
            &["p/y"],
            "x",
        )
        .unwrap_err();
        assert!(err.to_string().contains("more than one"), "{err}");
        let mut out = Vec::new();
        let replace = BTreeMap::from([("p/y".to_string(), b"new".to_vec())]);
        assert!(container::rebuild(Kind::Narc, &mut Cursor::new(&b), &replace, &mut out).is_err());
        assert_eq!(bytes_of(&b, "z"), b"3", "the others stay reachable");
    }

    #[test]
    fn narc_lookalikes_are_none() {
        let good = narc_bytes(false, true, 4, &FILES);
        let hit = |at: usize, v: &[u8]| {
            let mut h = good.clone();
            h[at..at + v.len()].copy_from_slice(v);
            h
        };
        let btnf = good.windows(4).position(|w| w == b"BTNF").unwrap();
        let gmif = good.windows(4).position(|w| w == b"GMIF").unwrap();
        for b in [
            hit(4, &[0, 0]),           // no byte-order mark
            hit(0x10, b"BTAX"),        // no BTAF
            hit(btnf, b"BTNX"),        // no BTNF
            hit(gmif, b"GMIX"),        // no GMIF
            hit(gmif + 4, &[0xFF; 4]), // a GMIF past the end
            hit(0x18, &[0xFF; 2]),     // a BTAF too short for its count
            b"NARC\xfe\xff".to_vec(),
            good[..good.len() - 1].to_vec(),
        ] {
            assert!(!is_narc(&b, b.len() as u64));
            assert_eq!(container::detect(&b, b.len() as u64), None);
            assert!(container::list(Kind::Narc, &mut Cursor::new(&b), b.len() as u64).is_err());
        }
    }

    #[test]
    fn narc_every_prefix_and_hostile_fields() {
        for named in [false, true] {
            let b = narc_bytes(true, named, 0x10, &FILES);
            for cut in 0..b.len() {
                let part = &b[..cut];
                let _ = container::detect(part, cut as u64);
                if let Ok(m) = container::list(Kind::Narc, &mut Cursor::new(part), cut as u64) {
                    assert!(m.iter().all(|m| m.range.end <= cut as u64), "cut {cut}");
                }
                let mut out = Vec::new();
                let _ = container::rebuild(
                    Kind::Narc,
                    &mut Cursor::new(part),
                    &BTreeMap::new(),
                    &mut out,
                );
            }
        }
        let good = narc_bytes(false, true, 4, &FILES);
        let btnf = good.windows(4).position(|w| w == b"BTNF").unwrap();
        let fnt = btnf + 8;
        let hostile = |at: usize, v: &[u8]| {
            let mut h = good.clone();
            h[at..at + v.len()].copy_from_slice(v);
            h
        };
        for h in [
            hostile(0x20, &[0xFF, 0xFF, 0, 0]), // a member end past the data
            hostile(0x1C, &[0xFF, 0, 0, 0]),    // a start after its end
            hostile(fnt + 6, &[0xFF, 0xFF]),    // a folder count past the table
            hostile(fnt, &[0xFF, 0xFF, 0, 0]),  // a sub-table past the table
            hostile(fnt + 4, &[0xFF, 0x00]),    // a first file past the count
        ] {
            assert!(container::list(Kind::Narc, &mut Cursor::new(&h), h.len() as u64).is_err());
        }
        // a folder that names itself as its sub-folder is a loop, refused
        let mut looped = good.clone();
        let at = looped.windows(4).position(|w| w == b"\x83tex").unwrap();
        looped[at + 4..at + 6].copy_from_slice(&0xF000u16.to_le_bytes());
        assert!(
            container::list(Kind::Narc, &mut Cursor::new(&looped), looped.len() as u64).is_err()
        );
    }

    /// `good` with `v` written at the first place `find` is found plus `skip`.
    fn patched(good: &[u8], find: &[u8], skip: usize, v: &[u8]) -> Vec<u8> {
        let at = good.windows(find.len()).position(|w| w == find).unwrap() + skip;
        let mut h = good.to_vec();
        h[at..at + v.len()].copy_from_slice(v);
        h
    }

    fn lists(b: &[u8]) -> Result<Vec<Member>, ArchiveError> {
        container::list(Kind::Narc, &mut Cursor::new(b), b.len() as u64)
    }

    #[test]
    fn name_table_refusals() {
        // root: a, c (ids 0 and 1); folder d (entry 1 of the folder table): b (id 2)
        let good = narc_bytes(false, true, 4, &[("a", b"1"), ("c", b"2"), ("d/b", b"3")]);
        assert!(lists(&good).is_ok());
        let fnt = good.windows(4).position(|w| w == b"BTNF").unwrap() + 8;
        let mut twice = good.clone();
        twice[fnt + 12..fnt + 14].copy_from_slice(&0u16.to_le_bytes()); // d's first file is 0
        let unnamed = patched(&good, b"\x81d", 0, &[0]); // the root's table ends before d
        let zero = patched(&good, b"\x81d", 0, &[0x80]); // a folder name of length 0
        let count = patched(&good, b"BTAF", 8, &[0xFF, 0xFF]); // 65535 files in a small BTAF
        for (b, why) in [
            (&twice, "a file named twice"),
            (&unnamed, "a file without a name"),
            (&zero, "a sub-table without its end"),
        ] {
            let err = lists(b).unwrap_err();
            assert!(err.to_string().contains(why), "{err}");
        }
        assert!(!is_narc(&count, count.len() as u64));
        assert!(lists(&count).is_err());
    }

    #[test]
    fn deep_folders_read_and_long_paths_are_bounded() {
        // 4000 nested one-letter folders: a path of 8000 bytes, read without recursion
        let deep = format!("{}f", "x/".repeat(4000));
        let b = narc_bytes(false, true, 4, &[(&deep, b"deep"), ("top", b"t")]);
        assert_eq!(bytes_of(&b, &deep), b"deep");
        // 30 folders of 127 bytes, 3000 files at the bottom: 11 MB of paths from a 30 KB table
        let chain = vec!["n".repeat(127); 30].join("/");
        let paths: Vec<String> = (0..3000).map(|i| format!("{chain}/{i}")).collect();
        let files: Vec<(&str, &[u8])> = paths.iter().map(|p| (p.as_str(), &b""[..])).collect();
        let b = narc_bytes(false, true, 4, &files);
        let t = std::time::Instant::now();
        let err = lists(&b).unwrap_err();
        assert!(err.to_string().contains("paths longer"), "{err}");
        assert!(t.elapsed().as_secs() < 2, "bounded work");
    }

    #[test]
    fn all_paths_not_utf8_are_numbered_everywhere() {
        let mut b = narc_bytes(false, true, 4, &[("ab", b"one"), ("cd", b"two")]);
        for name in [b"\x02ab", b"\x02cd"] {
            let at = b.windows(3).position(|w| w == name).unwrap();
            b[at + 1] = 0xFF;
        }
        let members = listed(&b);
        assert!(members.iter().all(|m| m.name.is_none()));
        assert_eq!(bytes_of(&b, "01"), b"two");
        let new = rebuilt(&b, &[("01", b"TWO")]);
        assert_eq!(bytes_of(&new, "1"), b"TWO");
    }

    #[test]
    fn a_file_size_field_off_the_length_is_no_narc() {
        let good = narc_bytes(false, false, 4, &FILES);
        let mut off = good.clone();
        off[8] ^= 4;
        assert!(!is_narc(&off, off.len() as u64));
        assert!(lists(&off).is_err());
    }
}
