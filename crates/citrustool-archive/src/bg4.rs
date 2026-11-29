//! BG4 (`.dat`, Mario & Luigi): a 16-byte header, a table of 14-byte entries, a name table and
//! the members' data.
//!
//! The header is the magic `BG4\0`, a u16 version (0x0004, 0x0104, 0x0105, 0x0304 or 0x0305, one
//! layout), the entry count N (u16), the header's length H (u32, the table and the names, on 4
//! bytes) and two u16 fields of unknown use, kept as they are. Each entry, all little-endian, is
//! the member's offset (bit 31 set: the member is BLZ-packed), its stored size, a hash of its
//! name and the name's offset from the name table's start. An entry of offset 0, size 0x80000000,
//! hash 0xFFFFFFFF and name offset 0 is an empty slot, no member.
//!
//! Every member has a name, NUL-terminated ASCII, and is named by it ([`crate::address`] takes
//! it as it is, `/` included). The hash is the ×31 hash of the name read backwards
//! ([`name_hash`]); a read counts the entries it does not match ([`Bg4::hash_mismatches`]), a
//! note, never an error. A rebuild never renames, so it keeps every hash, the name table and the
//! slots byte for byte.
//!
//! The data starts at H. Members start on 4 bytes, with 0xFF after a member whose size is no
//! multiple of 4; their data order is not the table order, and a rebuild keeps it, every gap and
//! what follows the last member. A version-0x0004 BG4 whose header is the whole file is an index:
//! its offsets point into data kept in another file, so it shows no members
//! ([`Bg4::index_only`]). A whole-file BLZ BG4 is BLZ first (its first bytes may read `BG4\x11`
//! or `BG4\x17`; only `BG4\0` with a sound table is a BG4 here).
//!
//! A BG4 is never read whole: its header, then each member by its range; [`rewrite`] streams the
//! untouched data (real BG4s reach 276 MB).

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::ops::Range;

use crate::container::Stated;
use crate::{ArchiveError, blz, container, sarc};

const WHAT: &str = "BG4";

/// The magic.
pub const MAGIC: &[u8; 4] = b"BG4\0";

/// The header's fixed part.
pub const HEADER: usize = 0x10;

/// The bytes of one table entry.
pub const ENTRY: usize = 14;

/// The versions read, all of one layout.
pub const VERSIONS: [u16; 5] = [0x0004, 0x0104, 0x0105, 0x0304, 0x0305];

/// The version of the index-only files.
pub const INDEX_VERSION: u16 = 0x0004;

/// The most entries a BG4 is read with (the samples' largest has 4,064).
pub const MAX_ENTRIES: usize = 8192;

/// The longest header (table and names) a BG4 is read with: what detection sees of a file
/// ([`container::HEAD`]; the samples' longest is 78,684 bytes).
pub const MAX_HEADER: usize = container::HEAD;

const PACKED: u32 = 1 << 31;
const SLOT_SIZE: u32 = 0x8000_0000;
const FILL: u8 = 0xFF;

/// One table entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    /// The offset field as stored: bit 31 marks a packed member.
    pub offset: u32,
    /// The stored size (packed, for a packed member).
    pub size: u32,
    pub hash: u32,
    /// The name's offset from the name table's start.
    pub name_at: u16,
}

impl Entry {
    /// Whether it is an empty slot (no member).
    pub fn is_slot(&self) -> bool {
        (self.offset, self.size, self.hash, self.name_at) == (0, SLOT_SIZE, u32::MAX, 0)
    }

    /// Whether bit 31 marks the member BLZ-packed.
    pub fn packed(&self) -> bool {
        self.offset & PACKED != 0
    }

    /// Where its data starts.
    pub fn start(&self) -> u64 {
        u64::from(self.offset & !PACKED)
    }

    /// The member's stored bytes in the file.
    pub fn range(&self) -> Range<u64> {
        self.start()..self.start() + u64::from(self.size)
    }
}

/// A BG4's header as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bg4 {
    pub version: u16,
    /// H: the header with its table and names, where the data starts.
    pub header_len: u32,
    /// Every entry, empty slots too, in table order.
    pub entries: Vec<Entry>,
    /// A version-0x0004 index: the header is the whole file, the data is in another one.
    pub index_only: bool,
    /// The header as read (H bytes): the names are kept as ranges into it.
    header: Vec<u8>,
    /// Each entry's name in `header` (None for an empty slot).
    names: Vec<Option<Range<usize>>>,
}

impl Bg4 {
    /// The name of entry `i`, as stored (None for an empty slot).
    pub fn name(&self, i: usize) -> Option<&str> {
        let r = self.names.get(i)?.clone()?;
        // checked as UTF-8 when read
        std::str::from_utf8(&self.header[r]).ok()
    }

    /// The members (no empty slots) in table order: their entry's index, the entry, the name.
    pub fn members(&self) -> impl Iterator<Item = (usize, &Entry, &str)> {
        (self.entries.iter().enumerate()).filter_map(|(i, e)| self.name(i).map(|n| (i, e, n)))
    }

    /// How many members' hashes differ from the hash of their stored name bytes ([`name_hash`]).
    pub fn hash_mismatches(&self) -> usize {
        self.members()
            .filter(|(_, e, n)| e.hash != name_hash(n.as_bytes()))
            .count()
    }
}

/// The ×31 hash of `name` read backwards, as BG4 stores it.
pub fn name_hash(name: &[u8]) -> u32 {
    name.iter()
        .rev()
        .fold(0u32, |h, &c| h.wrapping_mul(31).wrapping_add(u32::from(c)))
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The version, entry count and H of the 16 first bytes `head`, when they are a BG4 header's:
/// its magic, a version read, a count within [`MAX_ENTRIES`] and an H on 4 bytes that holds the
/// table and is within [`MAX_HEADER`].
fn fixed(head: &[u8]) -> Option<(u16, usize, usize)> {
    if head.get(..4)? != MAGIC {
        return None;
    }
    let version = u16_at(head, 4)?;
    let n = usize::from(u16_at(head, 6)?);
    let h = u32_at(head, 8)? as usize;
    let sound = VERSIONS.contains(&version)
        && n <= MAX_ENTRIES
        && HEADER + ENTRY * n <= h
        && h <= MAX_HEADER
        && h % 4 == 0;
    sound.then_some((version, n, h))
}

/// How many first bytes of a BG4 [`read_head`] needs (H, its header with table and names), from
/// its first 16; `None` when they are no BG4's start.
pub fn head_len(head: &[u8]) -> Option<usize> {
    fixed(head).map(|(_, _, h)| h)
}

/// The most name bytes (with their NULs) all members of a BG4 may name together, as a multiple
/// of H: real names are distinct but for a short placeholder, so they fit in H. A table whose
/// entries share one long name would otherwise list it once per entry.
const NAME_BYTES_PER_HEADER: usize = 2;

/// Walks the BG4 whose first bytes are `head`, `len` long, as [`read_head`] checks it, giving
/// each entry and the range of its name in `head` (None for an empty slot) to `each`; nothing is
/// allocated. Gives the version, the entry count, H and whether it is an index.
fn walk(
    head: &[u8],
    len: u64,
    mut each: impl FnMut(Entry, Option<Range<usize>>),
) -> Result<(u16, usize, usize, bool), ArchiveError> {
    let bad = |why: &str| Err(ArchiveError::format(WHAT, why));
    let Some((version, n, h)) = fixed(head) else {
        return bad("no BG4 header");
    };
    if h as u64 > len {
        return bad("the header runs past the end");
    }
    if head.len() < h {
        return bad("the header runs past what was read");
    }
    let table = HEADER + ENTRY * n;
    let index_only = version == INDEX_VERSION && h as u64 == len;
    // every name byte looked at counts, so a shared long name ends the walk early
    let mut left = NAME_BYTES_PER_HEADER * h;
    for at in (HEADER..table).step_by(ENTRY) {
        let e = Entry {
            offset: u32_at(head, at).unwrap_or_default(),
            size: u32_at(head, at + 4).unwrap_or_default(),
            hash: u32_at(head, at + 8).unwrap_or_default(),
            name_at: u16_at(head, at + 12).unwrap_or_default(),
        };
        if e.is_slot() {
            each(e, None);
            continue;
        }
        let from = table + usize::from(e.name_at);
        let Some(window) = head.get(from..h.min(from.saturating_add(left))) else {
            return bad("a name lies outside the name table");
        };
        let Some(end) = window.iter().position(|&c| c == 0) else {
            return bad("a name has no end, or the names are longer than the header");
        };
        left -= end + 1;
        if std::str::from_utf8(&window[..end]).is_err() {
            return bad("a name is no UTF-8");
        }
        if !index_only {
            let r = e.range();
            if r.end > len || r.start < h as u64 {
                return bad("a member lies outside the data");
            }
            if e.size > 0 && r.start % 4 != 0 {
                return bad("a member does not start on 4 bytes");
            }
        }
        each(e, Some(from..from + end));
    }
    Ok((version, n, h, index_only))
}

/// The BG4 whose first bytes are `head` (at least its header, [`head_len`]) and whose whole
/// length is `len`, refused unless every count, name and range fits: each name is UTF-8 and ends
/// in a NUL before H, and all names together take at most twice H; each member lies inside the
/// file, at or after H, and one with bytes starts on 4 bytes. An index-only BG4 (version 0x0004,
/// H = `len`) is not checked for its ranges.
pub fn read_head(head: &[u8], len: u64) -> Result<Bg4, ArchiveError> {
    let mut entries = Vec::new();
    let mut names = Vec::new();
    let (version, n, h, index_only) = walk(head, len, |e, name| {
        entries.push(e);
        names.push(name);
    })?;
    debug_assert_eq!(entries.len(), n);
    Ok(Bg4 {
        version,
        header_len: h as u32,
        entries,
        index_only,
        header: head[..h].to_vec(),
        names,
    })
}

/// Whether `head` (the first bytes of something `len` long, at least its header) is a BG4, as
/// [`read_head`] checks it, allocating nothing. A head shorter than the header says no.
pub fn is_bg4(head: &[u8], len: u64) -> bool {
    walk(head, len, |_, _| {}).is_ok()
}

/// The length a BG4 starting as `head` (at least its table) has by its table: the end of its
/// last member's data on 4 bytes (H when it has none). `None` for no BG4 header, a table past
/// `head` or an index (version 0x0004), whose data is elsewhere.
pub fn stated_len(head: &[u8]) -> Option<u64> {
    let (version, n, h) = fixed(head)?;
    if version == INDEX_VERSION || head.len() < HEADER + ENTRY * n {
        return None;
    }
    let mut end = h as u64;
    for at in (HEADER..HEADER + ENTRY * n).step_by(ENTRY) {
        let e = Entry {
            offset: u32_at(head, at)?,
            size: u32_at(head, at + 4)?,
            hash: u32_at(head, at + 8)?,
            name_at: u16_at(head, at + 12)?,
        };
        if !e.is_slot() {
            end = end.max(e.range().end);
        }
    }
    Some(end.next_multiple_of(4))
}

/// The BG4 read from `src`: its header only.
pub fn read(src: &mut (impl Read + Seek)) -> Result<Bg4, ArchiveError> {
    let len = src.seek(SeekFrom::End(0))?;
    src.seek(SeekFrom::Start(0))?;
    let mut head = Vec::new();
    (&mut *src).take(HEADER as u64).read_to_end(&mut head)?;
    let h = head_len(&head).ok_or_else(|| ArchiveError::format(WHAT, "no BG4 header"))?;
    (&mut *src)
        .take((h as u64).min(len).saturating_sub(head.len() as u64))
        .read_to_end(&mut head)?;
    read_head(&head, len)
}

/// One stretch of the new data.
enum Piece<'a> {
    /// The source's bytes in this range.
    Copy(Range<u64>),
    /// New bytes.
    New(&'a [u8]),
    /// So many fill bytes.
    Fill(u64),
}

/// The BG4 read from `src` written to `out` with the members in `replace` (keyed by name, as
/// stored bytes) swapped in, streaming the untouched data. Refused before anything is written
/// when it would be larger than `max` (or than offsets can say, 2 GiB).
///
/// The header goes out as it was but for the offsets and sizes; the members keep their data
/// order. Each untouched member keeps its bytes and the gap before it; a new one starts on 4 bytes
/// and is followed by 0xFF to 4 bytes, the old fill after it dropped. A member of size 0 moves
/// with the member starting (else ending) where it sat.
///
/// Bit 31 of a new member is what `stated` says of it (by name): [`Stated::Packed`] sets it,
/// [`Stated::Plain`] clears it (BLZ could not shrink the member, so it is stored as it is; its
/// bytes may still look like BLZ). Without a word there, the bit stays set when the new bytes are
/// BLZ, or when the old ones were no BLZ stream either, and is cleared otherwise. Unchanged, the
/// BG4 is copied as it is.
pub fn rewrite(
    src: &mut (impl Read + Seek),
    replace: &BTreeMap<String, Vec<u8>>,
    stated: &BTreeMap<String, Stated>,
    out: &mut impl Write,
    max: u64,
) -> Result<(), ArchiveError> {
    let g = read(src)?;
    let len = src.seek(SeekFrom::End(0))?;
    let h = u64::from(g.header_len);
    let too_large = |limit: u64| {
        ArchiveError::format(
            WHAT,
            format!("the BG4 would be larger than {}", container::mib(limit)),
        )
    };
    // every offset below bit 31
    let limit = max.min(u64::from(PACKED) - 1);
    let mut new: BTreeMap<usize, &[u8]> = BTreeMap::new();
    let mut how: BTreeMap<usize, Stated> = BTreeMap::new();
    if !g.index_only {
        let segments: Vec<&str> = g.members().map(|(_, _, n)| n).collect();
        let index: Vec<usize> = g.members().map(|(i, _, _)| i).collect();
        for (segment, bytes) in replace {
            let named: Vec<usize> = (segments.iter().enumerate())
                .filter(|(_, s)| **s == segment)
                .map(|(k, _)| index[k])
                .collect();
            match named[..] {
                [i] => {
                    if let Some(&s) = stated.get(segment) {
                        how.insert(i, s);
                    }
                    new.insert(i, bytes.as_slice())
                }
                [] => return Err(container::no_member(segment)),
                _ => return Err(sarc::ambiguous(WHAT, segment, named.len())),
            };
        }
    } else if let Some(segment) = replace.keys().next() {
        return Err(container::no_member(segment));
    }
    if new.is_empty() {
        if len > max {
            return Err(too_large(max));
        }
        src.seek(SeekFrom::Start(0))?;
        std::io::copy(&mut src.take(len), out)?;
        return Ok(());
    }
    // the members with bytes, and the ones being replaced, in data order
    let mut placed: Vec<usize> = (g.members())
        .filter(|(i, e, _)| e.size > 0 || new.contains_key(i))
        .map(|(i, _, _)| i)
        .collect();
    placed.sort_by_key(|&i| {
        let r = g.entries[i].range();
        (r.start, r.end, i)
    });
    let mut pieces = Vec::new();
    let mut at = h;
    let mut old_end = h;
    let mut after_new = false;
    // each placed member's old range, new range and whether it is new
    let mut moved: Vec<(Range<u64>, Range<u64>, bool)> = Vec::with_capacity(placed.len());
    let mut new_range = vec![None; g.entries.len()];
    let gap_to = |pieces: &mut Vec<Piece>, at: &mut u64, from: u64, to: u64, after_new: bool| {
        let from = if after_new {
            let fill = at.next_multiple_of(4) - *at;
            pieces.push(Piece::Fill(fill));
            *at += fill;
            from.next_multiple_of(4).min(to)
        } else {
            from
        };
        pieces.push(Piece::Copy(from..to));
        *at += to - from;
    };
    for &i in &placed {
        let r = g.entries[i].range();
        if r.start < old_end {
            return Err(ArchiveError::format(
                WHAT,
                "members overlap or share data; it cannot be rebuilt",
            ));
        }
        gap_to(&mut pieces, &mut at, old_end, r.start, after_new);
        let start;
        match new.get(&i) {
            Some(bytes) => {
                let fill = at.next_multiple_of(4) - at;
                pieces.push(Piece::Fill(fill));
                start = at + fill;
                pieces.push(Piece::New(bytes));
                at = start + bytes.len() as u64;
            }
            None => {
                start = at;
                pieces.push(Piece::Copy(r.clone()));
                at += r.end - r.start;
            }
        }
        if at > limit {
            return Err(too_large(limit));
        }
        new_range[i] = Some(start..at);
        moved.push((r.clone(), start..at, new.contains_key(&i)));
        old_end = r.end;
        after_new = new.contains_key(&i);
    }
    gap_to(&mut pieces, &mut at, old_end, len, after_new);
    if at > limit {
        return Err(too_large(limit));
    }
    // where an untouched member of size 0 at old offset `p` goes
    let follow = |p: u64| -> u64 {
        if let Some((_, n, _)) = moved.iter().find(|(o, _, _)| o.start == p && o.end > p) {
            return n.start;
        }
        if let Some((_, n, _)) = moved.iter().rev().find(|(o, _, _)| o.end == p) {
            return n.end;
        }
        match moved.iter().rev().find(|(o, _, _)| o.end < p) {
            None => p,
            Some((o, n, false)) => n.end + (p - o.end),
            Some((o, n, true)) => {
                let a = o.end.next_multiple_of(4);
                if p >= a {
                    n.end.next_multiple_of(4) + (p - a)
                } else {
                    n.end
                }
            }
        }
    };
    let mut header = vec![0u8; h as usize];
    src.seek(SeekFrom::Start(0))?;
    src.read_exact(&mut header)?;
    for (i, e) in g.entries.iter().enumerate() {
        if g.name(i).is_none() {
            continue;
        }
        let (start, size) = match &new_range[i] {
            Some(r) => (r.start, r.end - r.start),
            None => (follow(e.start()), u64::from(e.size)),
        };
        let packed = match (new.get(&i), how.get(&i)) {
            // what the caller states decides: a member write states an empty member plain
            // ([`container::stored_as`]); a restore states the original's bit, byte for byte
            (Some(_), Some(Stated::Packed(_))) => true,
            (Some(_), Some(Stated::Plain)) => false,
            // zero bytes are no stream: unstated, bit 31 is not set over them anew (an entry
            // that was empty already keeps its bit)
            (Some([]), _) => e.packed() && e.size == 0,
            (Some(bytes), _) if e.packed() && !blz::is_blz(bytes) => {
                if e.size as usize > blz::MAX {
                    // too large for a stream: the old bytes were none either
                    true
                } else {
                    let mut old = vec![0u8; e.size as usize];
                    src.seek(SeekFrom::Start(e.start()))?;
                    src.read_exact(&mut old)?;
                    // raw bytes under bit 31 keep it; an empty entry says nothing of the bit
                    !old.is_empty() && !blz::is_blz(&old)
                }
            }
            _ => e.packed(),
        };
        let offset = start as u32 | if packed { PACKED } else { 0 };
        let at = HEADER + ENTRY * i;
        header[at..at + 4].copy_from_slice(&offset.to_le_bytes());
        header[at + 4..at + 8].copy_from_slice(&(size as u32).to_le_bytes());
    }
    out.write_all(&header)?;
    for p in pieces {
        match p {
            Piece::Copy(r) => {
                src.seek(SeekFrom::Start(r.start))?;
                let n = std::io::copy(&mut (&mut *src).take(r.end - r.start), out)?;
                if n != r.end - r.start {
                    return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
                }
            }
            Piece::New(b) => out.write_all(b)?,
            Piece::Fill(n) => out.write_all(&vec![FILL; n as usize])?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::container::{self, Kind, Member, Stated};
    use crate::nested::{self, Bounds, Budget, Edit};
    use crate::testing::{Bg4Spec, bg4_bytes, blz_bytes};
    use crate::wrap::{self, Wrap};
    use std::io::Cursor;

    fn listed(b: &[u8]) -> Vec<Member> {
        container::list(Kind::Bg4, &mut Cursor::new(b), b.len() as u64).unwrap()
    }

    fn rebuilt(b: &[u8], replace: &[(&str, &[u8])]) -> Result<Vec<u8>, ArchiveError> {
        let replace = replace
            .iter()
            .map(|(s, v)| (s.to_string(), v.to_vec()))
            .collect();
        let mut out = Vec::new();
        container::rebuild(Kind::Bg4, &mut Cursor::new(b), &replace, &mut out).map(|()| out)
    }

    fn stored(b: &[u8], m: &Member) -> Vec<u8> {
        container::read(Kind::Bg4, &mut Cursor::new(b), m).unwrap()
    }

    fn detect(b: &[u8]) -> Option<Kind> {
        container::detect(b, b.len() as u64)
    }

    fn u32_at(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    fn bounds(budget: &Budget) -> Bounds<'_> {
        Bounds {
            max: 1 << 26,
            budget,
            progress: &wrap::no_progress,
        }
    }

    fn segs(s: &[&str]) -> Vec<String> {
        s.iter().map(|s| s.to_string()).collect()
    }

    /// Plain bytes BLZ can shrink, starting with `magic`.
    fn squeezable(magic: &[u8], n: usize) -> Vec<u8> {
        let mut b = magic.to_vec();
        b.extend((0..n).map(|i| (i / 7 % 5) as u8));
        b
    }

    /// Bytes BLZ cannot shrink.
    fn noise(n: usize, seed: u32) -> Vec<u8> {
        let mut x = seed | 1;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect()
    }

    #[test]
    fn bg4_round_trip() {
        let specs: [Bg4Spec; 4] = [
            ("msg/first.msg", false, b"MsgStdBn odd"),
            ("empty", false, b""),
            ("second.bin", false, &[7; 8]),
            ("third", false, b"abc"),
        ];
        let b = bg4_bytes(&specs, 2, &[2, 0, 3, 1]);
        assert_eq!(detect(&b), Some(Kind::Bg4));
        let g = read_head(&b, b.len() as u64).unwrap();
        assert_eq!(g.entries.len(), 6);
        assert!(!g.index_only);
        assert_eq!(g.hash_mismatches(), 0);
        let members = listed(&b);
        let names: Vec<&str> = members.iter().map(|m| m.segment.as_str()).collect();
        assert_eq!(names, ["msg/first.msg", "empty", "second.bin", "third"]);
        for (m, (name, _, bytes)) in members.iter().zip(&specs) {
            assert_eq!(m.name.as_deref(), Some(*name));
            assert_eq!(m.stated, Stated::Plain);
            assert_eq!(stored(&b, m), *bytes);
            assert_eq!(container::find(Kind::Bg4, &members, name), Some(m));
            if !bytes.is_empty() {
                assert_eq!(m.range.start % 4, 0);
            }
        }
        assert_eq!(rebuilt(&b, &[]).unwrap(), b, "unchanged");
        // every member written back as it is: the same bytes
        let all: Vec<(&str, &[u8])> = specs.iter().map(|(n, _, v)| (*n, *v)).collect();
        assert_eq!(rebuilt(&b, &all).unwrap(), b, "rewritten as it was");
        assert_eq!(
            container::stated_len(Kind::Bg4, &b),
            Some(b.len() as u64),
            "the data's end"
        );
    }

    #[test]
    fn bg4_packed_members_see_through() {
        let plain = squeezable(b"BCH\0", 3000);
        let packed = blz_bytes(&plain);
        assert!(crate::blz::is_blz(&packed));
        let b = bg4_bytes(
            &[
                ("packed", true, &packed),
                ("raw but blz", false, &packed),
                (
                    "raw lz11",
                    false,
                    &crate::lz11::compress(b"plain text, plain"),
                ),
            ],
            0,
            &[],
        );
        let m = listed(&b);
        assert_eq!(m[0].stated, Stated::Packed(Wrap::Blz));
        assert_eq!(m[1].stated, Stated::Plain);
        let s = stored(&b, &m[0]);
        assert_eq!(container::member_wrap(0, m[0].stated, &s), Some(Wrap::Blz));
        let (w, p) = container::unwrap_member(0, m[0].stated, &s)
            .unwrap()
            .unwrap();
        assert_eq!((w, &p), (Wrap::Blz, &plain));
        // bit 31 decides: a raw member stays raw, whatever its bytes look like
        for raw in &m[1..] {
            let s = stored(&b, raw);
            assert_eq!(container::member_wrap(0, raw.stated, &s), None);
            assert!(
                container::unwrap_member(0, raw.stated, &s)
                    .unwrap()
                    .is_none()
            );
        }
        let budget = Budget::new(1 << 26);
        let levels = nested::open(
            Kind::Bg4,
            &mut Cursor::new(&b),
            b.len() as u64,
            &segs(&["packed"]),
            &bounds(&budget),
            "f",
        )
        .unwrap();
        assert_eq!(levels[0].wrap, Some(Wrap::Blz));
        assert_eq!(levels[0].plain(), plain);
    }

    #[test]
    fn bg4_unknown_codec_stays_hex() {
        let junk = noise(64, 3);
        let b = bg4_bytes(&[("odd", true, &junk), ("next", false, b"next")], 0, &[]);
        let m = listed(&b);
        assert_eq!(m[0].stated, Stated::Packed(Wrap::Blz), "still said packed");
        let s = stored(&b, &m[0]);
        assert_eq!(container::member_wrap(0, m[0].stated, &s), None);
        let (w, p) = container::plain_member(0, m[0].stated, s.clone(), 1 << 20).unwrap();
        assert_eq!((w, p), (None, junk.clone()), "shown as stored");
        // rebuilt with new bytes, the bit stays: the old bytes were no stream either
        let new = rebuilt(&b, &[("odd", &noise(40, 9))]).unwrap();
        let g = read_head(&new, new.len() as u64).unwrap();
        assert!(g.entries[0].packed());
    }

    #[test]
    fn bg4_nested() {
        let leaf = squeezable(b"SARC", 2000);
        let inner = bg4_bytes(
            &[("leaf", false, &leaf), ("other", false, b"keep me")],
            1,
            &[],
        );
        let raw_inner = bg4_bytes(&[("x", false, b"raw level")], 0, &[]);
        let packed_inner = blz_bytes(&inner);
        let top = bg4_bytes(
            &[
                ("a", false, b"first"),
                ("deep", true, &packed_inner),
                ("flat", false, &raw_inner),
            ],
            0,
            &[2, 1, 0],
        );
        let len = top.len() as u64;
        let budget = Budget::new(1 << 26);
        let b = bounds(&budget);
        let path = segs(&["deep", "leaf"]);
        let levels = nested::open(Kind::Bg4, &mut Cursor::new(&top), len, &path, &b, "f").unwrap();
        assert_eq!(levels.len(), 2);
        assert_eq!(levels[0].wrap, Some(Wrap::Blz));
        assert_eq!(levels[1].kind, Kind::Bg4);
        assert_eq!(levels[1].plain(), leaf);
        drop(levels);
        let raw = nested::open_last(
            Kind::Bg4,
            &mut Cursor::new(&top),
            len,
            &segs(&["flat", "x"]),
            &b,
            "f",
        )
        .unwrap()
        .unwrap();
        assert_eq!(raw.plain(), b"raw level");
        // a write two levels down: the inner BG4 grows and is packed again, the top keeps the rest
        let mut grown = leaf.clone();
        grown.extend(b"more!");
        let mut edit = Edit::default();
        edit.set(&path, grown.clone());
        let replace = nested::apply_members(
            Kind::Bg4,
            &mut Cursor::new(&top),
            len,
            &edit.members,
            1,
            &b,
            "f",
        )
        .unwrap();
        let mut out = Vec::new();
        replace
            .rebuild(Kind::Bg4, &mut Cursor::new(&top), &mut out, u64::MAX)
            .unwrap();
        let before = listed(&top);
        let after = listed(&out);
        for (o, n) in before.iter().zip(&after) {
            if o.segment != "deep" {
                assert_eq!(stored(&top, o), stored(&out, n), "{} kept", o.segment);
            }
        }
        assert_eq!(after[1].stated, Stated::Packed(Wrap::Blz));
        let back = nested::open_last(
            Kind::Bg4,
            &mut Cursor::new(&out),
            out.len() as u64,
            &path,
            &b,
            "f",
        )
        .unwrap()
        .unwrap();
        assert_eq!(back.plain(), grown);
        // the old leaf written back: the top comes back byte for byte
        let mut edit = Edit::default();
        edit.set(&path, leaf.clone());
        let n = out.len() as u64;
        let replace = nested::apply_members(
            Kind::Bg4,
            &mut Cursor::new(&out),
            n,
            &edit.members,
            1,
            &b,
            "f",
        )
        .unwrap();
        let mut again = Vec::new();
        replace
            .rebuild(Kind::Bg4, &mut Cursor::new(&out), &mut again, u64::MAX)
            .unwrap();
        let inner_now = nested::open_last(
            Kind::Bg4,
            &mut Cursor::new(&again),
            again.len() as u64,
            &segs(&["deep"]),
            &b,
            "f",
        )
        .unwrap()
        .unwrap();
        assert_eq!(inner_now.plain(), inner, "the inner BG4 as it was");
        assert_eq!(again, top, "packed again the same way, the top as it was");
    }

    /// A BLZ stream that BLZ cannot shrink again.
    fn incompressible_stream() -> Vec<u8> {
        (1..10_000u32)
            .find_map(|seed| {
                let mut plain = noise(300, seed);
                plain.extend(vec![0u8; 160]);
                let s = crate::blz::compress(&plain)?;
                (crate::blz::compress(&s).is_none()).then_some(s)
            })
            .expect("an incompressible stream")
    }

    #[test]
    fn bg4_incompressible_blz_content_reads_back() {
        let content = incompressible_stream();
        assert!(crate::blz::is_blz(&content));
        let packed = blz_bytes(&squeezable(b"BCH\0", 500));
        let top = bg4_bytes(&[("p", true, &packed), ("q", false, b"keep")], 0, &[]);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("t.dat"), &top).unwrap();
        assert!(crate::members::write(dir.path(), "t.dat::p", &content).unwrap());
        assert_eq!(
            crate::members::read(dir.path(), "t.dat::p").unwrap(),
            content
        );
        let now = std::fs::read(dir.path().join("t.dat")).unwrap();
        let g = read_head(&now, now.len() as u64).unwrap();
        assert!(!g.entries[0].packed(), "stored raw, bit 31 cleared");
        assert!(crate::members::restore(dir.path(), "t.dat::p").unwrap());
        assert_eq!(
            std::fs::read(dir.path().join("t.dat")).unwrap(),
            top,
            "bit 31 back too"
        );
        // one level down, through a nested write
        let inner = bg4_bytes(&[("p", true, &packed)], 0, &[]);
        let outer = bg4_bytes(&[("in", false, &inner)], 0, &[]);
        std::fs::write(dir.path().join("o.dat"), &outer).unwrap();
        assert!(crate::members::write(dir.path(), "o.dat::in::p", &content).unwrap());
        assert_eq!(
            crate::members::read(dir.path(), "o.dat::in::p").unwrap(),
            content
        );
    }

    /// Bit 31 of the members `of` of the BG4 `b` against whether their stored bytes are a BLZ
    /// stream.
    fn bit_31_matches_bytes(b: &[u8], of: &[usize], what: &str) {
        let g = read_head(b, b.len() as u64).unwrap();
        for &i in of {
            let e = g.entries[i];
            let r = e.range();
            let stored = &b[r.start as usize..r.end as usize];
            assert_eq!(
                e.packed(),
                crate::blz::is_blz(stored),
                "{what}: bit 31 of member {i} over {} bytes",
                stored.len()
            );
        }
    }

    #[test]
    fn bg4_empty_then_refill_keeps_bit_31_honest() {
        let text = squeezable(b"MsgStdBn", 1440);
        let packed = blz_bytes(&squeezable(b"BCH\0", 500));
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // a packed member written empty, then refilled; and a member stored empty with bit 31
        let top = bg4_bytes(
            &[("p", true, &packed), ("e", true, b""), ("q", false, b"k")],
            0,
            &[],
        );
        std::fs::write(root.join("t.dat"), &top).unwrap();
        assert!(crate::members::write(root, "t.dat::p", b"").unwrap());
        bit_31_matches_bytes(&std::fs::read(root.join("t.dat")).unwrap(), &[0], "emptied");
        assert!(crate::members::write(root, "t.dat::p", &text).unwrap());
        assert!(crate::members::write(root, "t.dat::e", &text).unwrap());
        let now = std::fs::read(root.join("t.dat")).unwrap();
        bit_31_matches_bytes(&now, &[0, 1], "refilled");
        let g = read_head(&now, now.len() as u64).unwrap();
        assert!(
            g.entries[1].packed(),
            "a stated-packed empty member packs when refilled"
        );
        for a in ["t.dat::p", "t.dat::e"] {
            assert_eq!(crate::members::read(root, a).unwrap(), text, "{a}");
        }
        // one level down
        let inner = bg4_bytes(&[("p", true, &packed)], 0, &[]);
        let outer = bg4_bytes(&[("in", true, &blz_bytes(&inner))], 0, &[]);
        std::fs::write(root.join("o.dat"), &outer).unwrap();
        assert!(crate::members::write(root, "o.dat::in::p", b"").unwrap());
        assert!(crate::members::write(root, "o.dat::in::p", &text).unwrap());
        assert_eq!(crate::members::read(root, "o.dat::in::p").unwrap(), text);
        let in_now = crate::members::read(root, "o.dat::in").unwrap();
        bit_31_matches_bytes(&in_now, &[0], "nested");
    }

    #[test]
    fn bg4_unstated_rebuild_never_leaves_bit_31_over_raw_bytes_after_an_empty_entry() {
        let top = bg4_bytes(&[("e", true, b""), ("q", false, b"k")], 0, &[]);
        let len = top.len() as u64;
        let replace = nested::Written {
            bytes: [("e".to_string(), b"raw raw raw".to_vec())].into(),
            ..Default::default()
        };
        let mut out = Vec::new();
        replace
            .rebuild(Kind::Bg4, &mut Cursor::new(&top), &mut out, len + 64)
            .unwrap();
        bit_31_matches_bytes(&out, &[0], "refilled unstated");
        // an empty entry with bit 31 untouched keeps it
        let replace = nested::Written {
            bytes: [("q".to_string(), b"K".to_vec())].into(),
            ..Default::default()
        };
        let mut out = Vec::new();
        replace
            .rebuild(Kind::Bg4, &mut Cursor::new(&top), &mut out, len + 64)
            .unwrap();
        let g = read_head(&out, out.len() as u64).unwrap();
        assert!(g.entries[0].packed() && g.entries[0].size == 0);
    }

    #[test]
    fn bg4_three_packed_levels_write_and_restore() {
        let leaf = squeezable(b"SARC", 1200);
        let pad = [0u8; 512];
        let l3 = bg4_bytes(
            &[
                ("leaf", true, &blz_bytes(&leaf)),
                ("k3", false, b"k3"),
                ("z", false, &pad),
            ],
            0,
            &[],
        );
        let l2 = bg4_bytes(
            &[
                ("k2", false, b"k2"),
                ("c", true, &blz_bytes(&l3)),
                ("z", false, &pad),
            ],
            1,
            &[1, 0, 2],
        );
        let l1 = bg4_bytes(
            &[
                ("b", true, &blz_bytes(&l2)),
                ("k1", false, b"k1"),
                ("z", false, &pad),
            ],
            0,
            &[],
        );
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("t.dat"), &l1).unwrap();
        let at = "t.dat::b::c::leaf";
        assert_eq!(crate::members::read(root, at).unwrap(), leaf);
        assert_eq!(
            crate::members::wraps(root, at).unwrap(),
            [None, Some(Wrap::Blz), Some(Wrap::Blz), Some(Wrap::Blz)]
        );
        let mut grown = leaf.clone();
        grown.extend(b"three levels down");
        assert!(crate::members::write(root, at, &grown).unwrap());
        assert_eq!(crate::members::read(root, at).unwrap(), grown);
        for (a, want) in [
            ("t.dat::k1", &b"k1"[..]),
            ("t.dat::b::k2", b"k2"),
            ("t.dat::b::c::k3", b"k3"),
        ] {
            assert_eq!(crate::members::read(root, a).unwrap(), want, "{a}");
        }
        assert!(crate::members::restore(root, at).unwrap());
        assert_eq!(
            std::fs::read(root.join("t.dat")).unwrap(),
            l1,
            "restored exactly"
        );
    }

    #[test]
    fn bg4_walk_peeks_a_plain_member_that_looks_packed() {
        // a raw member starting 0x11 and ending as BLZ does: bit 31 is clear, so the walk peeks
        let mut looks = crate::lz11::compress(&noise(6000, 7));
        looks.resize(looks.len().next_multiple_of(4), 0);
        let looks = [looks, blz_bytes(&squeezable(b"x", 600))].concat();
        let top = bg4_bytes(
            &[
                ("raw", false, &looks),
                ("p", true, &blz_bytes(&squeezable(b"y", 6000))),
            ],
            0,
            &[],
        );
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("t.dat"), &top).unwrap();
        let mut first = BTreeMap::new();
        crate::members::walk(dir.path(), "t.dat", &mut |seen| {
            first.entry(seen.address.to_string()).or_insert(seen.whole);
            crate::members::Step::Skip
        })
        .unwrap();
        assert_eq!(
            first.get("t.dat::raw"),
            Some(&false),
            "peeked, not read whole"
        );
        assert_eq!(
            first.get("t.dat::p"),
            Some(&true),
            "a packed member unpacked whole"
        );
    }

    #[test]
    fn bg4_replace_and_grow() {
        let packed = blz_bytes(&squeezable(b"PTX\0", 1500));
        let specs: [Bg4Spec; 5] = [
            ("one", false, b"1111"),
            ("zero", false, b""),
            ("two", true, &packed),
            ("three", false, b"333"),
            ("four", false, b"4444"),
        ];
        // data order differs from table order; "zero" sits where "three" starts
        let b = bg4_bytes(&specs, 3, &[3, 1, 0, 2, 4]);
        let h = read_head(&b, b.len() as u64).unwrap().header_len as usize;
        let new = rebuilt(&b, &[("three", b"three grown, odd")]).unwrap();
        let (g0, g1) = (
            read_head(&b, b.len() as u64).unwrap(),
            read_head(&new, new.len() as u64).unwrap(),
        );
        assert_eq!(g1.hash_mismatches(), 0);
        assert_eq!(new[..0x10], b[..0x10], "the header as it was");
        assert_eq!(new[0x10 + 14 * 8..h], b[0x10 + 14 * 8..h], "names kept");
        for (i, (e0, e1)) in g0.entries.iter().zip(&g1.entries).enumerate() {
            assert_eq!((e0.hash, e0.name_at), (e1.hash, e1.name_at), "entry {i}");
            assert_eq!(e0.packed(), e1.packed());
            if e1.size > 0 {
                assert_eq!(e1.start() % 4, 0, "entry {i} on 4 bytes");
            }
        }
        assert_eq!(g1.entries[5..], g0.entries[5..], "slots kept");
        let (m0, m1) = (listed(&b), listed(&new));
        for (o, n) in m0.iter().zip(&m1) {
            let want: &[u8] = if o.segment == "three" {
                b"three grown, odd"
            } else {
                &stored(&b, o)
            };
            assert_eq!(stored(&new, n), want, "{}", o.segment);
        }
        // data order kept: three, zero, one, two, four
        let starts: Vec<u64> = [3, 1, 0, 2, 4].iter().map(|&i| m1[i].range.start).collect();
        assert!(starts.windows(2).all(|w| w[0] <= w[1]), "{starts:?}");
        assert_eq!(
            m1[1].range.start, m1[0].range.start,
            "the empty member moves along"
        );
        // 0xFF fill after the grown member, to 4 bytes
        let end = m1[3].range.end as usize;
        assert!(
            new[end..m1[1].range.start as usize]
                .iter()
                .all(|&c| c == 0xFF)
        );
        assert_eq!(new.len() % 4, 0);
        // the packed member: a stream keeps bit 31, data BLZ cannot shrink clears it
        let restream = blz_bytes(&squeezable(b"PTX\0", 900));
        let kept = rebuilt(&b, &[("two", &restream)]).unwrap();
        assert!(read_head(&kept, kept.len() as u64).unwrap().entries[2].packed());
        let raw = rebuilt(&b, &[("two", &noise(77, 5))]).unwrap();
        let g = read_head(&raw, raw.len() as u64).unwrap();
        assert!(!g.entries[2].packed(), "stored raw, bit 31 cleared");
        assert_eq!(listed(&raw)[2].stated, Stated::Plain);
        // an empty member that gets bytes, and one emptied
        let filled = rebuilt(&b, &[("zero", b"now filled"), ("one", b"")]).unwrap();
        let m = listed(&filled);
        assert_eq!(stored(&filled, &m[1]), b"now filled");
        assert!(stored(&filled, &m[0]).is_empty());
        assert_eq!(m[1].range.start % 4, 0);
        // a name that names nothing
        assert!(rebuilt(&b, &[("nine", b"x")]).is_err());
        // a rebuild past the limit is refused before anything is written
        let big = BTreeMap::from([("four".to_string(), vec![0u8; 4096])]);
        let mut out = Vec::new();
        let err = container::rebuild_within(Kind::Bg4, &mut Cursor::new(&b), &big, &mut out, 4096)
            .unwrap_err();
        assert!(err.to_string().contains("larger than"), "{err}");
        assert!(out.is_empty());
    }

    #[test]
    fn bg4_ambiguous_names_are_refused() {
        let b = bg4_bytes(&[("same", false, b"a"), ("same", false, b"b")], 0, &[]);
        assert_eq!(detect(&b), Some(Kind::Bg4));
        let m = listed(&b);
        assert_eq!(container::find(Kind::Bg4, &m, "same"), None);
        let err = container::lookup(
            Kind::Bg4,
            &mut Cursor::new(&b),
            b.len() as u64,
            &["same"],
            "f",
        )
        .unwrap_err();
        assert!(err.to_string().contains("more than one"), "{err}");
        assert!(rebuilt(&b, &[("same", b"c")]).is_err());
    }

    #[test]
    fn bg4_hash_kept_and_reported() {
        let mut b = bg4_bytes(&[("good", false, b"good"), ("bad", false, b"bad!")], 0, &[]);
        // the second entry's hash off by one
        let at = 0x10 + 14 + 8;
        let wrong = u32_at(&b, at) ^ 1;
        b[at..at + 4].copy_from_slice(&wrong.to_le_bytes());
        assert_eq!(name_hash(b"good"), u32_at(&b, 0x10 + 8));
        let g = read_head(&b, b.len() as u64).unwrap();
        assert_eq!(g.hash_mismatches(), 1, "a note, not an error");
        assert_eq!(detect(&b), Some(Kind::Bg4));
        let new = rebuilt(&b, &[("bad", b"longer than before")]).unwrap();
        assert_eq!(u32_at(&new, at), wrong, "kept as it is");
        assert_eq!(u32_at(&new, 0x10 + 8), name_hash(b"good"));
        // the reversed ×31 hash
        let mut h = 0u32;
        for &c in b"ab".iter().rev() {
            h = h.wrapping_mul(31).wrapping_add(u32::from(c));
        }
        assert_eq!(name_hash(b"ab"), h);
        assert_eq!(name_hash(b"ab"), u32::from(b'b') * 31 + u32::from(b'a'));
    }

    #[test]
    fn bg4_variants() {
        // index only: version 0x0004, the header is the whole file, the data elsewhere
        let mut index = bg4_bytes(
            &[("far", false, &[1; 40]), ("away", true, &[2; 20])],
            1,
            &[],
        );
        let h = u32_at(&index, 8) as usize;
        index.truncate(h);
        index[4..6].copy_from_slice(&0x0004u16.to_le_bytes());
        assert_eq!(detect(&index), Some(Kind::Bg4));
        let g = read_head(&index, index.len() as u64).unwrap();
        assert!(g.index_only);
        assert_eq!(g.members().count(), 2, "its entries still name the members");
        assert!(listed(&index).is_empty(), "no data here: no members");
        assert_eq!(rebuilt(&index, &[]).unwrap(), index);
        assert!(rebuilt(&index, &[("far", b"x")]).is_err());
        // not index only under another version
        let mut cut = index.clone();
        cut[4..6].copy_from_slice(&0x0104u16.to_le_bytes());
        assert_eq!(detect(&cut), None);

        // magic variants never make a BG4 by themselves
        let plain = bg4_bytes(&[("a", false, b"data")], 0, &[]);
        for v in [0x11u8, 0x17] {
            let mut b = plain.clone();
            b[3] = v;
            assert_eq!(detect(&b), None, "BG4 {v:#x}");
        }
        for v in [0x0000u16, 0x0204, 0x0106] {
            let mut b = plain.clone();
            b[4..6].copy_from_slice(&v.to_le_bytes());
            assert_eq!(detect(&b), None, "version {v:#x}");
        }

        // a whole-file BLZ BG4: BLZ first, then the BG4 inside
        let inner = bg4_bytes(
            &[
                ("x", false, &squeezable(b"BCH\0", 900)),
                ("y", false, &[0; 64]),
            ],
            2,
            &[],
        );
        let whole = blz_bytes(&inner);
        let tail = &whole[whole.len().saturating_sub(crate::blz::TAIL)..];
        let len = whole.len() as u64;
        assert_eq!(container::detect_file(&whole, len, None, None, tail), None);
        assert_eq!(wrap::detect(&whole), Some(Wrap::Blz));
        let (_, unpacked) = wrap::unwrap(&whole).unwrap();
        assert_eq!(detect(&unpacked), Some(Kind::Bg4));

        // a plain BG4 whose last member is BLZ ends as BLZ does: its head says BG4
        let ends_blz = bg4_bytes(
            &[
                ("a", false, b"head"),
                ("z", true, &blz_bytes(&squeezable(b"SARC", 800))),
            ],
            0,
            &[],
        );
        let n = ends_blz.len() as u64;
        let tail = &ends_blz[ends_blz.len().saturating_sub(crate::blz::TAIL)..];
        assert!(wrap::by_footer(tail, n).is_some());
        assert_eq!(
            container::detect_file(&ends_blz, n, None, None, tail),
            Some(Kind::Bg4)
        );
        assert_eq!(wrap::detect(&ends_blz), None, "no BLZ file");

        // through the members level: the file opens, lists, reads and takes a write
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("w.dat"), &whole).unwrap();
        std::fs::write(dir.path().join("p.dat"), &ends_blz).unwrap();
        std::fs::write(dir.path().join("i.dat"), &index).unwrap();
        let (kind, m) = crate::members::list(dir.path(), "w.dat").unwrap();
        assert_eq!((kind, m.len()), (Kind::Bg4, 2));
        assert_eq!(
            crate::members::read(dir.path(), "w.dat::y").unwrap(),
            [0; 64]
        );
        assert!(crate::members::write(dir.path(), "w.dat::y", &[5; 64]).unwrap());
        assert_eq!(
            crate::members::read(dir.path(), "w.dat::y").unwrap(),
            [5; 64]
        );
        let now = std::fs::read(dir.path().join("w.dat")).unwrap();
        assert_eq!(wrap::detect(&now), Some(Wrap::Blz), "packed again");
        let (kind, m) = crate::members::list(dir.path(), "p.dat").unwrap();
        assert_eq!((kind, m.len()), (Kind::Bg4, 2));
        assert_eq!(
            crate::members::read(dir.path(), "p.dat::z").unwrap(),
            squeezable(b"SARC", 800)
        );
        let (kind, m) = crate::members::list(dir.path(), "i.dat").unwrap();
        assert_eq!((kind, m.len()), (Kind::Bg4, 0));
    }

    #[test]
    fn bg4_large_top_file_streams() {
        // a top file past 64 MiB is rewritten by streaming, never refused for its size
        let big = vec![0x5Au8; (64 << 20) + 16];
        let b = bg4_bytes(
            &[("small", false, b"tiny"), ("big", false, &big)],
            0,
            &[0, 1],
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.dat");
        std::fs::write(&path, &b).unwrap();
        drop(b);
        assert!(crate::members::write(dir.path(), "big.dat::small", b"grown tiny").unwrap());
        assert_eq!(
            crate::members::read(dir.path(), "big.dat::small").unwrap(),
            b"grown tiny"
        );
        let (kind, m) = crate::members::list(dir.path(), "big.dat").unwrap();
        assert_eq!(kind, Kind::Bg4);
        assert_eq!(m[1].len(), big.len() as u64);
        let root = dir.path();
        assert!(crate::members::changed(root, "big.dat::small").unwrap());
        // a member past 64 MiB is beyond every member read, as in any container
        assert!(crate::members::changed(root, "big.dat::big").is_err());
        assert!(crate::members::archive_changed(root, "big.dat").unwrap());
        let changed = crate::members::changed_addresses_until(root, "big.dat", &|| false).unwrap();
        assert_eq!(
            changed.unwrap().into_iter().collect::<Vec<_>>(),
            ["big.dat::small"]
        );
        assert!(crate::members::restore(dir.path(), "big.dat::small").unwrap());
        assert_eq!(
            crate::members::read(dir.path(), "big.dat::small").unwrap(),
            b"tiny"
        );
    }

    #[test]
    fn bg4_walk_reads_a_nested_header_past_the_peek() {
        // a raw nested BG4 whose header is longer than the walk's first look, not ending as BLZ
        let names: Vec<String> = (0..400).map(|i| format!("member/{i:04}.bin")).collect();
        let specs: Vec<Bg4Spec> = names
            .iter()
            .map(|n| (n.as_str(), false, &b"data"[..]))
            .collect();
        let inner = bg4_bytes(&specs, 0, &[]);
        assert!(head_len(&inner).unwrap() > crate::members::PEEK);
        let top = bg4_bytes(
            &[("first", false, b"plain"), ("inner", false, &inner)],
            0,
            &[],
        );
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("t.dat"), &top).unwrap();
        let (kind, m) = crate::members::list(dir.path(), "t.dat::inner").unwrap();
        assert_eq!((kind, m.len()), (Kind::Bg4, 400));
        let opened = crate::members::open_container(dir.path(), "t.dat::inner").unwrap();
        assert_eq!((opened.kind, opened.members.len()), (Kind::Bg4, 400));
        let mut deep = 0;
        crate::members::walk(dir.path(), "t.dat", &mut |seen| {
            deep += usize::from(seen.address.starts_with("t.dat::inner::"));
            crate::members::Step::Enter
        })
        .unwrap();
        assert_eq!(deep, 400);
        assert_eq!(
            crate::members::read(dir.path(), "t.dat::inner::member/0399.bin").unwrap(),
            b"data"
        );
    }

    #[test]
    fn bg4_hostile_counts() {
        let good = bg4_bytes(&[("a", false, b"aaaa"), ("b", false, b"bb")], 1, &[]);
        let patched = |at: usize, v: &[u8]| {
            let mut b = good.clone();
            b[at..at + v.len()].copy_from_slice(v);
            b
        };
        let cases = [
            ("count past the cap", patched(6, &0xFFFFu16.to_le_bytes())),
            ("count past the header", patched(6, &40u16.to_le_bytes())),
            (
                "header past the end",
                patched(8, &0x7FFF_FFF0u32.to_le_bytes()),
            ),
            (
                "header off 4 bytes",
                patched(8, &(u32_at(&good, 8) - 2).to_le_bytes()),
            ),
            (
                "header inside the table",
                patched(8, &0x14u32.to_le_bytes()),
            ),
            (
                "offset past the end",
                patched(0x10, &0x0FFF_FFF0u32.to_le_bytes()),
            ),
            (
                "size past the end",
                patched(0x14, &0x7FFF_FFFFu32.to_le_bytes()),
            ),
            (
                "offset inside the header",
                patched(0x10, &0x10u32.to_le_bytes()),
            ),
            (
                "offset off 4 bytes",
                patched(0x10, &(u32_at(&good, 0x10) + 1).to_le_bytes()),
            ),
            (
                "name past the names",
                patched(0x10 + 12, &0x7FFFu16.to_le_bytes()),
            ),
            (
                "a broken empty slot",
                patched(0x10 + 28 + 8, &0u32.to_le_bytes()),
            ),
        ];
        for (why, b) in &cases {
            let len = b.len() as u64;
            assert_eq!(detect(b), None, "{why}");
            assert!(
                container::list(Kind::Bg4, &mut Cursor::new(b), len).is_err(),
                "{why}"
            );
            let mut out = Vec::new();
            let r = container::rebuild(Kind::Bg4, &mut Cursor::new(b), &BTreeMap::new(), &mut out);
            assert!(r.is_err(), "{why}");
        }
        // a name without its NUL before the header's end
        let mut b = bg4_bytes(&[("abc", false, b"x")], 0, &[]);
        let h = u32_at(&b, 8) as usize;
        b[0x10 + 14..h].fill(b'z');
        assert_eq!(detect(&b), None, "no NUL");
        // a name shared by every entry: refused in bounded time, not listed 8,192 times
        let shared = crate::testing::bg4_shared_name(8192, 147_400);
        let t = std::time::Instant::now();
        assert_eq!(detect(&shared), None, "names past what the header holds");
        assert!(t.elapsed() < std::time::Duration::from_secs(1));
        // names are UTF-8: a broken one is no BG4, a sound one is hashed by its bytes
        let mut b = bg4_bytes(&[("\u{e9}t\u{e9}", false, b"x")], 0, &[]);
        assert_eq!(detect(&b), Some(Kind::Bg4));
        let g = read_head(&b, b.len() as u64).unwrap();
        assert_eq!(g.hash_mismatches(), 0);
        let at = 0x10 + 14 + 2;
        b[at] = 0xC3;
        b[at + 1] = 0x28;
        assert_eq!(detect(&b), None, "no UTF-8");
        // a head shorter than the header tells nothing
        assert!(!is_bg4(&good[..0x10 + 14], good.len() as u64));
        assert_eq!(head_len(&good[..0x10]), Some(u32_at(&good, 8) as usize));
        assert_eq!(head_len(b"BG4\0"), None);
    }

    #[test]
    fn bg4_every_prefix() {
        let b = bg4_bytes(
            &[
                ("a", false, b"aaaaa"),
                ("b", true, &blz_bytes(&squeezable(b"x", 300))),
            ],
            2,
            &[1, 0],
        );
        let ends = listed(&b).iter().map(|m| m.range.end).max().unwrap();
        for n in 0..b.len() {
            let p = &b[..n];
            let kind = detect(p);
            assert_eq!(kind.is_some(), n as u64 >= ends, "prefix {n}");
            let r = container::list(Kind::Bg4, &mut Cursor::new(p), n as u64);
            assert_eq!(r.is_ok(), n as u64 >= ends, "prefix {n}");
        }
    }

    #[test]
    fn bg4_random_buffers_no_false_positive() {
        let mut seen = 0;
        for seed in 1..20_000u32 {
            let mut b = noise(64 + (seed as usize % 512), seed);
            if seed % 2 == 0 {
                b[..4].copy_from_slice(b"BG4\0");
            }
            if detect(&b) == Some(Kind::Bg4) {
                seen += 1;
            }
        }
        assert_eq!(seen, 0);
    }
}
