//! FARC (Pokémon Mystery Dungeon): a table of members, named or hashed, in three versions.
//!
//! The header starts with `FARC`; the u32 at 0x20 is the version. The fields at 0x04–0x17, 0x18
//! (7 in every sample) and 0x1C are unknown and kept as they are.
//!
//! - **Version 1:** an inline table at 0x30 (the offset at 0x28) of 0x50-byte entries {UTF-16LE
//!   name in 0x40 bytes, NUL-terminated unless it fills them; u32 offset; u32 length; 8 bytes
//!   kept}, the count at 0x24 and the data start at 0x2C, which is the table's end. Members are
//!   aligned to 128 bytes.
//! - **Versions 4 and 5:** a SIR0 block, the FAT, at the offset at 0x24 (0x80 in the samples),
//!   its length at 0x28, the data start at 0x2C (the FAT's end aligned to 128) and at 0x30 the
//!   file's length less the FAT's end. The SIR0 header {`SIR0`, sub-header offset, pointer list
//!   offset, 0} leads to a sub-header {entries offset, count, table type}. Version 4 has 16-byte
//!   entries {name offset, offset, length, 0}, version 5 12-byte ones {name offset or hash,
//!   offset, length}; type 0 names its members (UTF-16LE, NUL-terminated, inside the FAT), type 1
//!   (version 5 only) gives the CRC-32 of each name instead ([`farc_hash`]), sorted ascending.
//!   Members are aligned to 16 bytes.
//!
//! Offsets count from the data start. In every sample the table is in data order, the gaps and
//! the tail are zero bytes and the file ends at the last member's end aligned as its members are;
//! [`read_head`] holds a FARC to that.
//!
//! A hashed member is addressed by its number; its name is only shown, when a project's name set
//! knows its hash ([`show_names`]). A named member is addressed by its name unless no address can
//! say it (empty, shared, all digits, holding `::` or `/`, not UTF-16): then by its number too.
//!
//! A rebuild keeps every member in its table place, so the FAT (and its SIR0 pointer list) changes
//! only in offsets and lengths; 0x28, 0x2C and 0x30 are recomputed by the formulas above and every
//! other header byte is kept. The data is streamed from the source: only the new members are held.

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::ops::Range;

use crate::container::{self, Member, Stated};
use crate::{ArchiveError, address, rzpk};

const WHAT: &str = "FARC";

/// The magic.
pub const MAGIC: &[u8; 4] = b"FARC";
/// The most header bytes [`head_len`] looks at.
pub const HEADER: usize = 0x34;
/// Where a version 1 table starts.
pub const V1_TABLE: usize = 0x30;
/// The bytes of a version 1 entry.
pub const V1_ENTRY: usize = 0x50;
/// The bytes of a version 1 name field.
pub const V1_NAME: usize = 0x40;
/// What the data start of versions 4 and 5 is aligned to.
pub const FAT_ALIGN: u64 = 0x80;
/// The most members a FARC is read with (the samples' largest has 25,602).
pub const MAX_MEMBERS: usize = 1 << 18;
/// The most bytes of header and table a FARC is read with (the samples' largest FAT has 398 KiB).
pub const MAX_HEAD: usize = 16 << 20;
/// The most bytes (UTF-16LE, without the NUL) a member's name has: 512 units.
pub const MAX_NAME: usize = 1024;
/// The SIR0 magic.
const SIR0: &[u8; 4] = b"SIR0";

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The CRC-32 (zlib's polynomial) of `name_utf16le`: a hashed FARC's key for a member whose name
/// is these UTF-16LE bytes, with its extension, as stored.
pub fn farc_hash(name_utf16le: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut t = [0u32; 256];
        let mut i = 0;
        while i < 256 {
            let mut c = i as u32;
            let mut k = 0;
            while k < 8 {
                c = if c & 1 != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
                k += 1;
            }
            t[i] = c;
            i += 1;
        }
        t
    };
    !name_utf16le.iter().fold(!0u32, |c, &b| {
        TABLE[((c ^ u32::from(b)) & 0xFF) as usize] ^ (c >> 8)
    })
}

/// `name` as the UTF-16LE bytes a FARC stores and hashes.
pub fn utf16le(name: &str) -> Vec<u8> {
    name.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// The names a hashed FARC's members may have, by hash: a project's own names.
pub trait NameSet {
    /// The name whose UTF-16LE bytes hash to `hash` ([`farc_hash`]), if one is known.
    fn name_of(&self, hash: u32) -> Option<&str>;
}

/// The table layouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Table {
    /// Version 1: names inline in the table.
    Inline,
    /// Versions 4 and 5, type 0: names in the FAT.
    Named,
    /// Version 5, type 1: hashes of the names.
    Hashed,
}

/// One table entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The name as shown (unpaired surrogates replaced); none for a hashed table or an empty name.
    pub name: Option<String>,
    /// The name's UTF-16LE bytes as stored, without the NUL (empty for a hashed table).
    pub raw_name: Vec<u8>,
    /// Whether the stored name is valid UTF-16.
    pub valid: bool,
    /// The hash a hashed table gives.
    pub hash: Option<u32>,
    /// The offset (from the data start) and length as stored.
    pub offset: u32,
    pub length: u32,
    /// Where its stored bytes are in the file.
    pub range: Range<u64>,
    /// Where in the file its offset field is (its length follows).
    field: usize,
}

/// A FARC's header and table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Farc {
    pub version: u32,
    pub table: Table,
    /// Where the data starts (0x2C).
    pub data_start: u32,
    /// The FAT's offset and length (versions 4 and 5).
    pub fat: Option<(u32, u32)>,
    pub entries: Vec<Entry>,
}

impl Farc {
    /// What its members are aligned to, counted from the data start.
    pub fn align(&self) -> u64 {
        align_of(self.version)
    }
}

fn align_of(version: u32) -> u64 {
    if version == 1 { 128 } else { 16 }
}

/// How many first bytes of a FARC [`read_head`] needs (header and table: a version 1 table's end,
/// a FAT's end), from its first [`HEADER`] bytes; `None` when they are no FARC's start: the magic,
/// version 1, 4 or 5, at most [`MAX_MEMBERS`] entries in a version 1 table at 0x30 whose end is
/// the data start, a FAT after the header whose end aligned to 128 is the data start, and at most
/// [`MAX_HEAD`] bytes.
pub fn head_len(head: &[u8]) -> Option<usize> {
    if !head.starts_with(MAGIC) {
        return None;
    }
    match u32_at(head, 0x20)? {
        1 => {
            let count = u32_at(head, 0x24)? as usize;
            if count > MAX_MEMBERS || u32_at(head, 0x28)? as usize != V1_TABLE {
                return None;
            }
            let end = V1_TABLE + count * V1_ENTRY;
            (u32_at(head, 0x2C)? as usize == end && end <= MAX_HEAD).then_some(end)
        }
        4 | 5 => {
            let fo = u64::from(u32_at(head, 0x24)?);
            let end = fo + u64::from(u32_at(head, 0x28)?);
            if fo < HEADER as u64 || end - fo < 16 || end > MAX_HEAD as u64 {
                return None;
            }
            let start = u64::from(u32_at(head, 0x2C)?);
            (start == end.next_multiple_of(FAT_ALIGN)).then_some(end as usize)
        }
        _ => None,
    }
}

/// The UTF-16LE units of `b` up to the first NUL unit: their bytes, or none when no NUL ends them
/// inside `b` (a field `whole` may be filled to its end) or within [`MAX_NAME`] bytes.
fn until_nul(b: &[u8], whole: bool) -> Option<&[u8]> {
    let b = &b[..b.len().min(MAX_NAME + 2)];
    match b.chunks_exact(2).position(|u| u == [0, 0]) {
        Some(n) => Some(&b[..2 * n]),
        None if whole => Some(&b[..b.len() & !1]),
        None => None,
    }
}

/// The SIR0 block's sub-header: where it is, and the entries offset, count and table type it
/// gives.
struct Sub {
    at: usize,
    list: usize,
    entries: usize,
    count: usize,
    kind: u32,
}

/// The sub-header of the SIR0 block `f`, when its header and sub-header lie inside it.
fn sir0(f: &[u8]) -> Option<Sub> {
    if !f.starts_with(SIR0) {
        return None;
    }
    let at = u32_at(f, 4)? as usize;
    Some(Sub {
        at,
        list: u32_at(f, 8)? as usize,
        entries: u32_at(f, at)? as usize,
        count: u32_at(f, at.checked_add(4)?)? as usize,
        kind: u32_at(f, at.checked_add(8)?)?,
    })
}

/// Whether the SIR0 pointer list at `list` in `f` is exactly `want` (ascending) and ends inside
/// `f` with its 0 byte: each step as 7-bit groups, most significant first.
fn pointers_are(f: &[u8], list: usize, mut want: impl Iterator<Item = usize>) -> bool {
    walk_pointers(f, list, &mut |p| want.next() == Some(p)).is_some() && want.next().is_none()
}

/// Walks the SIR0 pointer list at `list` in `f`, giving each pointer to `each` (false stops):
/// some when it ended with its 0 byte inside `f`, every pointer leaving room for a u32.
fn walk_pointers(f: &[u8], list: usize, each: &mut dyn FnMut(usize) -> bool) -> Option<()> {
    let mut at = list;
    let mut to = 0u64;
    loop {
        let mut step = 0u64;
        loop {
            let c = *f.get(at)?;
            at += 1;
            step = (step << 7) | u64::from(c & 0x7F);
            if step > u64::from(u32::MAX) {
                return None;
            }
            if c & 0x80 == 0 {
                break;
            }
        }
        if step == 0 {
            return Some(());
        }
        to += step;
        if to + 4 > f.len() as u64 || !each(to as usize) {
            return None;
        }
    }
}

/// The header and table of the FARC whose first bytes are `head` (at least [`head_len`]) and whose
/// whole length is `len`, refused unless they fit its layout: a FAT whose SIR0 header, sub-header,
/// pointer list, entries and names lie inside it, 0x30 the length after the FAT, every member
/// inside the file and none overlapping, and the file ending at the last member's end aligned.
pub fn read_head(head: &[u8], len: u64) -> Result<Farc, ArchiveError> {
    let bad = |why: &str| Err(ArchiveError::format(WHAT, why));
    let Some(n) = head_len(head) else {
        return bad("no FARC header");
    };
    if head.len() < n || n as u64 > len {
        return bad("the table runs past the end");
    }
    let version = u32_at(head, 0x20).unwrap_or_default();
    let data_start = u32_at(head, 0x2C).unwrap_or_default();
    if u64::from(data_start) > len {
        return bad("the data starts past the end");
    }
    // each entry's name bytes, its hash, its offset field
    let mut rows: Vec<(&[u8], Option<u32>, usize)> = Vec::new();
    let (table, fat) = if version == 1 {
        let count = u32_at(head, 0x24).unwrap_or_default() as usize;
        for i in 0..count {
            let at = V1_TABLE + i * V1_ENTRY;
            let name = until_nul(&head[at..at + V1_NAME], true).unwrap_or_default();
            rows.push((name, None, at + V1_NAME));
        }
        (Table::Inline, None)
    } else {
        let fo = u32_at(head, 0x24).unwrap_or_default() as usize;
        let fl = u32_at(head, 0x28).unwrap_or_default() as usize;
        if u64::from(u32_at(head, 0x30).unwrap_or_default()) != len - (fo + fl) as u64 {
            return bad("0x30 is not the length after the FAT");
        }
        let f = &head[fo..fo + fl];
        let Some(Sub {
            at: sub,
            list,
            entries,
            count,
            kind,
        }) = sir0(f)
        else {
            return bad("no SIR0 FAT");
        };
        let (table, size) = match (version, kind) {
            (4, 0) => (Table::Named, 16),
            (5, 0) => (Table::Named, 12),
            (5, 1) => (Table::Hashed, 12),
            _ => return bad("an unknown table type"),
        };
        if count > MAX_MEMBERS || entries + count * size > fl {
            return bad("the entries run past the FAT");
        }
        // the pointers: the SIR0 header's two, each name offset, the sub-header's
        let names = (table == Table::Named)
            .then_some(0..count)
            .into_iter()
            .flatten();
        let want = [4, 8]
            .into_iter()
            .chain(names.map(|i| entries + i * size))
            .chain([sub]);
        if !pointers_are(f, list, want) {
            return bad("the SIR0 pointer list does not point at the table");
        }
        let mut name_bytes = 0usize;
        let mut last_hash: Option<u32> = None;
        for i in 0..count {
            let at = entries + i * size;
            let first = u32_at(f, at).unwrap_or_default();
            let row = match table {
                Table::Hashed => {
                    if last_hash.is_some_and(|h| h >= first) {
                        return bad("the hashes are not ascending");
                    }
                    last_hash = Some(first);
                    (&[][..], Some(first), fo + at + 4)
                }
                _ => {
                    let name = f.get(first as usize..).and_then(|r| until_nul(r, false));
                    let Some(name) = name else {
                        return bad("a name runs past the FAT or is longer than 1 KiB");
                    };
                    // names may be shared, but not past what the FAT holds
                    name_bytes += name.len();
                    if name_bytes > fl {
                        return bad("more name bytes than the FAT holds");
                    }
                    (name, None, fo + at + 4)
                }
            };
            rows.push(row);
        }
        (table, Some((fo as u32, fl as u32)))
    };
    let start = u64::from(data_start);
    let mut entries = Vec::with_capacity(rows.len());
    for (raw, hash, field) in rows {
        let offset = u32_at(head, field).unwrap_or_default();
        let length = u32_at(head, field + 4).unwrap_or_default();
        let from = start + u64::from(offset);
        let to = from + u64::from(length);
        if to > len {
            return bad("a member runs past the end");
        }
        let units = (raw.chunks_exact(2)).map(|u| u16::from_le_bytes([u[0], u[1]]));
        let mut valid = true;
        let shown: String = char::decode_utf16(units)
            .map(|c| {
                c.unwrap_or_else(|_| {
                    valid = false;
                    char::REPLACEMENT_CHARACTER
                })
            })
            .collect();
        let name = (hash.is_none() && !raw.is_empty()).then_some(shown);
        entries.push(Entry {
            name,
            raw_name: raw.to_vec(),
            valid,
            hash,
            offset,
            length,
            range: from..to,
            field,
        });
    }
    let mut placed: Vec<&Range<u64>> = (entries.iter())
        .map(|e| &e.range)
        .filter(|r| !r.is_empty())
        .collect();
    placed.sort_by_key(|r| (r.start, r.end));
    if placed.windows(2).any(|w| w[1].start < w[0].end) {
        return bad("members overlap");
    }
    let end = placed.last().map_or(start, |r| r.end);
    if len != start + (end - start).next_multiple_of(align_of(version)) {
        return bad("the file does not end where its last member does");
    }
    Ok(Farc {
        version,
        table,
        data_start,
        fat,
        entries,
    })
}

/// Whether `head` (the first bytes of something `len` long, at least its [`head_len`]) is a FARC,
/// as [`read_head`] checks it.
pub fn is_farc(head: &[u8], len: u64) -> bool {
    read_head(head, len).is_ok()
}

/// The FARC read from `src`: its header and table only.
pub fn read(src: &mut (impl Read + Seek)) -> Result<Farc, ArchiveError> {
    let len = src.seek(SeekFrom::End(0))?;
    src.seek(SeekFrom::Start(0))?;
    let mut head = Vec::new();
    (&mut *src).take(HEADER as u64).read_to_end(&mut head)?;
    let n = head_len(&head).ok_or_else(|| ArchiveError::format(WHAT, "no FARC header"))?;
    (&mut *src)
        .take((n as u64).min(len).saturating_sub(head.len() as u64))
        .read_to_end(&mut head)?;
    read_head(&head, len)
}

/// The members of `f` as [`container::list`] gives them: none is stated packed, each shows its
/// name (a hashed one none, but its hash: [`show_names`] adds a name).
pub(crate) fn members(f: &Farc) -> Vec<Member> {
    let mut shared: BTreeMap<&[u8], usize> = BTreeMap::new();
    for e in &f.entries {
        *shared.entry(&e.raw_name[..]).or_default() += 1;
    }
    (f.entries.iter().enumerate())
        .map(|(i, e)| Member {
            segment: match &e.name {
                Some(n) if by_name(e, n, &shared) => n.clone(),
                _ => i.to_string(),
            },
            range: e.range.clone(),
            name: e.name.clone(),
            stated: Stated::Unsaid,
            hash: e.hash,
        })
        .collect()
}

/// Whether the named entry `e` (shown as `name`) is addressed by its name: valid UTF-16 no other
/// entry has (`shared` counts each name's bytes), not all digits, holding neither `::` nor `/`,
/// nor `.` or `..` (a folder's name when written out).
fn by_name(e: &Entry, name: &str, shared: &BTreeMap<&[u8], usize>) -> bool {
    e.valid
        && shared.get(&e.raw_name[..]) == Some(&1)
        && address::number(name).is_none()
        && !name.contains(address::JOIN)
        && !name.contains('/')
        && !matches!(name, "." | "..")
}

/// The names `names` knows for the hashed members of `members` (as [`container::list`] gave them
/// for a FARC), shown as their names; their segments, their numbers, stay.
pub fn show_names(members: &mut [Member], names: &dyn NameSet) {
    for m in members {
        if let Some(h) = m.hash {
            m.name = names.name_of(h).map(str::to_string);
        }
    }
}

/// The index of the member of `members` (as [`members`] gave them) that `segment` names: a
/// numbered member by its index in any spelling of digits, a named one by its exact name.
pub fn index_of(members: &[Member], segment: &str) -> Option<usize> {
    rzpk::index_of(members, segment)
}

/// The FARC read from `src` written to `out` with the members in `replace` (keyed by segment,
/// [`index_of`]) swapped in; see the module's notes.
pub fn rewrite(
    src: &mut (impl Read + Seek),
    replace: &BTreeMap<String, Vec<u8>>,
    out: &mut impl Write,
    max: u64,
) -> Result<(), ArchiveError> {
    let f = read(src)?;
    let len = src.seek(SeekFrom::End(0))?;
    let too_large = |limit: u64| {
        ArchiveError::format(
            WHAT,
            format!("the FARC would be larger than {}", container::mib(limit)),
        )
    };
    let listed = members(&f);
    let mut new: BTreeMap<usize, &[u8]> = BTreeMap::new();
    for (segment, bytes) in replace {
        let i = index_of(&listed, segment).ok_or_else(|| container::no_member(segment))?;
        if new.insert(i, bytes).is_some() {
            return Err(ArchiveError::format(
                WHAT,
                format!("{segment} and another key name the same member"),
            ));
        }
    }
    if new.is_empty() {
        if len > max {
            return Err(too_large(max));
        }
        src.seek(SeekFrom::Start(0))?;
        std::io::copy(&mut src.take(len), out)?;
        return Ok(());
    }
    // offsets are u32
    let limit = max.min(u64::from(u32::MAX));
    let ds = u64::from(f.data_start);
    let a = f.align();
    let mut order: Vec<usize> = (0..f.entries.len()).collect();
    order.sort_by_key(|&i| (f.entries[i].range.start, f.entries[i].range.end, i));
    // laid out as `container::lay_out` does, in offsets from the data start
    let mut pieces = Vec::new();
    let mut shift = 0u64;
    let mut at = 0u64;
    let mut prev = 0u64;
    let mut last_new = false;
    let mut placed = vec![(0u32, 0u32); f.entries.len()];
    for &i in &order {
        let e = &f.entries[i];
        let (o, l) = (u64::from(e.offset), u64::from(e.length));
        if o < prev {
            // only an empty member lies inside another (read_head refuses overlaps): it keeps
            // its place relative to the member around it
            if new.get(&i).is_some_and(|b| !b.is_empty()) {
                return Err(ArchiveError::format(
                    WHAT,
                    "an empty member lies inside another; it cannot be filled",
                ));
            }
            placed[i] = ((o + shift) as u32, 0);
            continue;
        }
        let mut start = o + shift;
        if at > start {
            let extra = (at - start).next_multiple_of(a);
            shift += extra;
            start += extra;
        }
        // up to `start` with the tail of the original gap, zeros before it
        let (want, had) = (start - at, o - prev);
        if want > had {
            pieces.push(Piece::Fill(want - had));
            pieces.push(Piece::Copy(prev..o));
        } else {
            pieces.push(Piece::Copy(o - want..o));
        }
        at = match new.get(&i) {
            Some(bytes) => {
                pieces.push(Piece::New(bytes));
                start + bytes.len() as u64
            }
            None => {
                pieces.push(Piece::Copy(o..o + l));
                start + l
            }
        };
        if ds + at > limit {
            return Err(too_large(limit));
        }
        placed[i] = (start as u32, (at - start) as u32);
        prev = o + l;
        last_new = new.contains_key(&i);
    }
    // the tail: as it was after an unchanged last member, else zeros to the alignment
    let total = if last_new {
        pieces.push(Piece::Fill(at.next_multiple_of(a) - at));
        ds + at.next_multiple_of(a)
    } else {
        pieces.push(Piece::Copy(prev..len - ds));
        ds + at + (len - ds - prev)
    };
    if total > limit {
        return Err(too_large(limit));
    }
    let mut header = vec![0u8; ds as usize];
    src.seek(SeekFrom::Start(0))?;
    src.read_exact(&mut header)?;
    for (e, (offset, length)) in f.entries.iter().zip(&placed) {
        header[e.field..e.field + 4].copy_from_slice(&offset.to_le_bytes());
        header[e.field + 4..e.field + 8].copy_from_slice(&length.to_le_bytes());
    }
    let mut put = |at: usize, v: u64| header[at..at + 4].copy_from_slice(&(v as u32).to_le_bytes());
    match f.fat {
        None => put(0x2C, (V1_TABLE + f.entries.len() * V1_ENTRY) as u64),
        Some((fo, fl)) => {
            let end = u64::from(fo) + u64::from(fl);
            put(0x28, u64::from(fl));
            put(0x2C, end.next_multiple_of(FAT_ALIGN));
            put(0x30, total - end);
        }
    }
    out.write_all(&header)?;
    let zeros = [0u8; 4096];
    for p in pieces {
        match p {
            Piece::Copy(r) => {
                src.seek(SeekFrom::Start(ds + r.start))?;
                let n = std::io::copy(&mut (&mut *src).take(r.end - r.start), out)?;
                if n != r.end - r.start {
                    return Err(ArchiveError::format(WHAT, "the source ended early"));
                }
            }
            Piece::New(b) => out.write_all(b)?,
            Piece::Fill(mut n) => {
                while n > 0 {
                    let k = n.min(zeros.len() as u64);
                    out.write_all(&zeros[..k as usize])?;
                    n -= k;
                }
            }
        }
    }
    Ok(())
}

/// One stretch of the new data, in offsets from the data start.
enum Piece<'a> {
    /// The source's bytes in this range.
    Copy(Range<u64>),
    /// New bytes.
    New(&'a [u8]),
    /// So many zero bytes.
    Fill(u64),
}

/// The SIR0 pointer list of `offsets` (ascending): each step as 7-bit groups, most significant
/// first, the high bit set on all but the last; a 0 byte ends it.
fn encode_pointers(offsets: &[usize]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut last = 0;
    for &o in offsets {
        let mut d = (o - last) as u32;
        last = o;
        let mut groups = vec![(d & 0x7F) as u8];
        d >>= 7;
        while d > 0 {
            groups.push((d & 0x7F) as u8 | 0x80);
            d >>= 7;
        }
        out.extend(groups.iter().rev());
    }
    out.push(0);
    out
}

/// A new FARC of `members` (name, stored bytes) in `version` (1, 4 or 5; `hashed` only in 5, its
/// table sorted by hash and its data in that order), the unknown fields at 0x04, 0x08, 0x0C,
/// 0x10, 0x14 and 0x1C set to `fields` (0x18 is 7), laid out as the samples are: members aligned,
/// zero fill, the file ending at the last member's end aligned. A version 1 name must fit its 0x20
/// UTF-16 units; no name may hold a NUL; hashes must differ.
pub fn build(
    version: u32,
    hashed: bool,
    fields: [u32; 6],
    members: &[(&str, &[u8])],
) -> Result<Vec<u8>, ArchiveError> {
    let bad = |why: String| Err(ArchiveError::format(WHAT, why));
    if !matches!(version, 1 | 4 | 5) || (hashed && version != 5) {
        return bad(format!("no FARC version {version} (hashed: {hashed})"));
    }
    let names: Vec<Vec<u8>> = members.iter().map(|(n, _)| utf16le(n)).collect();
    for ((name, _), raw) in members.iter().zip(&names) {
        if name.contains('\0') {
            return bad("a name holds a NUL".into());
        }
        if version == 1 && raw.len() > V1_NAME {
            return bad(format!("the name {name} is longer than 0x20 UTF-16 units"));
        }
    }
    let hashes: Vec<u32> = names.iter().map(|n| farc_hash(n)).collect();
    let mut order: Vec<usize> = (0..members.len()).collect();
    if hashed {
        order.sort_by_key(|&i| hashes[i]);
        if order.windows(2).any(|w| hashes[w[0]] == hashes[w[1]]) {
            return bad("two names have one hash".into());
        }
    }
    let a = align_of(version) as usize;
    let mut data = Vec::new();
    let mut place = vec![(0u32, 0u32); members.len()];
    for &i in &order {
        data.resize(data.len().next_multiple_of(a), 0);
        place[i] = (data.len() as u32, members[i].1.len() as u32);
        data.extend(members[i].1);
    }
    data.resize(data.len().next_multiple_of(a), 0);
    let mut b = MAGIC.to_vec();
    for v in &fields[..5] {
        b.extend(v.to_le_bytes());
    }
    b.extend(7u32.to_le_bytes());
    b.extend(fields[5].to_le_bytes());
    b.extend(version.to_le_bytes());
    if version == 1 {
        let start = V1_TABLE + members.len() * V1_ENTRY;
        for v in [members.len(), V1_TABLE, start] {
            b.extend((v as u32).to_le_bytes());
        }
        for &i in &order {
            let mut field = [0u8; V1_NAME];
            field[..names[i].len()].copy_from_slice(&names[i]);
            b.extend(field);
            b.extend(place[i].0.to_le_bytes());
            b.extend(place[i].1.to_le_bytes());
            b.extend([0u8; 8]);
        }
        b.extend(data);
        return Ok(b);
    }
    // the FAT: SIR0 header, names, entries, sub-header, pointer list
    let entry = if version == 4 { 16 } else { 12 };
    let mut fat = SIR0.to_vec();
    fat.resize(16, 0);
    let mut name_at = vec![0usize; members.len()];
    if !hashed {
        for &i in &order {
            name_at[i] = fat.len();
            fat.extend(&names[i]);
            fat.extend([0, 0]);
            fat.resize(fat.len().next_multiple_of(4), 0);
        }
        fat.resize(fat.len().next_multiple_of(16), 0);
    }
    let entries_at = fat.len();
    let mut pointers = vec![4, 8];
    for &i in &order {
        let first = if hashed {
            hashes[i]
        } else {
            pointers.push(fat.len());
            name_at[i] as u32
        };
        for v in [first, place[i].0, place[i].1] {
            fat.extend(v.to_le_bytes());
        }
        if entry == 16 {
            fat.extend([0u8; 4]);
        }
    }
    let sub = fat.len();
    pointers.push(sub);
    for v in [entries_at, members.len(), usize::from(hashed)] {
        fat.extend((v as u32).to_le_bytes());
    }
    let list = fat.len().next_multiple_of(16);
    fat.resize(list, 0);
    fat.extend(encode_pointers(&pointers));
    fat.resize(fat.len().next_multiple_of(16), 0);
    fat[4..8].copy_from_slice(&(sub as u32).to_le_bytes());
    fat[8..12].copy_from_slice(&(list as u32).to_le_bytes());
    let fo = FAT_ALIGN as usize;
    let start = (fo + fat.len()).next_multiple_of(FAT_ALIGN as usize);
    let total = start + data.len();
    for v in [fo, fat.len(), start, total - fo - fat.len()] {
        b.extend((v as u32).to_le_bytes());
    }
    b.resize(fo, 0);
    b.extend(fat);
    b.resize(start, 0);
    b.extend(data);
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::container::{self, Kind, Member};
    use crate::nested::{self, Bounds, Budget, Edit};
    use crate::testing::{FARC_FIELDS, farc_bytes, sarc_bytes};
    use crate::wrap;
    use std::collections::HashMap;
    use std::io::Cursor;

    fn listed(b: &[u8]) -> Vec<Member> {
        container::list(Kind::Farc, &mut Cursor::new(b), b.len() as u64).unwrap()
    }

    fn rebuilt(b: &[u8], replace: &[(&str, &[u8])]) -> Result<Vec<u8>, ArchiveError> {
        let replace = replace
            .iter()
            .map(|(s, v)| (s.to_string(), v.to_vec()))
            .collect();
        let mut out = Vec::new();
        container::rebuild(Kind::Farc, &mut Cursor::new(b), &replace, &mut out).map(|()| out)
    }

    fn stored(b: &[u8], m: &Member) -> Vec<u8> {
        container::read(Kind::Farc, &mut Cursor::new(b), m).unwrap()
    }

    fn detect(b: &[u8]) -> Option<Kind> {
        container::detect(b, b.len() as u64)
    }

    fn at(b: &[u8], at: usize) -> u32 {
        u32_at(b, at).unwrap()
    }

    fn head(b: &[u8]) -> Farc {
        read_head(b, b.len() as u64).unwrap()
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

    fn segments(m: &[Member]) -> Vec<&str> {
        m.iter().map(|m| m.segment.as_str()).collect()
    }

    fn text(n: usize, seed: u8) -> Vec<u8> {
        (0..n)
            .map(|i| b"farc members "[i % 13] ^ seed ^ (i / 89) as u8)
            .collect()
    }

    struct Names(HashMap<u32, String>);

    impl NameSet for Names {
        fn name_of(&self, hash: u32) -> Option<&str> {
            self.0.get(&hash).map(String::as_str)
        }
    }

    fn names(list: &[&str]) -> Names {
        Names(
            list.iter()
                .map(|n| (farc_hash(&utf16le(n)), n.to_string()))
                .collect(),
        )
    }

    /// Lists, reads and rebuilds unchanged the named FARC of `members` in `version`.
    fn round_trip(version: u32, members: &[(&str, &[u8])]) {
        let b = farc_bytes(version, false, members);
        assert_eq!(detect(&b), Some(Kind::Farc));
        assert_eq!(Kind::Farc.name(), "FARC");
        let f = head(&b);
        assert_eq!(f.version, version);
        assert_eq!(
            f.table,
            if version == 1 {
                Table::Inline
            } else {
                Table::Named
            }
        );
        let m = listed(&b);
        assert_eq!(m.len(), members.len());
        for (mem, (name, bytes)) in m.iter().zip(members) {
            assert_eq!(mem.segment, *name);
            assert_eq!(mem.name.as_deref(), Some(*name));
            assert_eq!(mem.hash, None);
            assert_eq!(mem.stated, Stated::Unsaid);
            assert_eq!(container::find(Kind::Farc, &m, name), Some(mem));
            assert_eq!(stored(&b, mem), *bytes);
            assert_eq!((mem.range.start - u64::from(f.data_start)) % f.align(), 0);
        }
        assert_eq!(rebuilt(&b, &[]).unwrap(), b, "unchanged");
        for (name, bytes) in members {
            assert_eq!(
                rebuilt(&b, &[(name, bytes)]).unwrap(),
                b,
                "{name} as it was"
            );
        }
    }

    #[test]
    fn farc_v1_round_trip() {
        let full = "n".repeat(0x20);
        let (a, c) = (text(300, 1), text(1000, 2));
        round_trip(1, &[("first.bin", &a), (&full, &c), ("z.bch", &a)]);
        let b = farc_bytes(1, false, &[("x", &a)]);
        assert_eq!(at(&b, 0x28), V1_TABLE as u32);
        assert_eq!(
            at(&b, 0x2C),
            (V1_TABLE + V1_ENTRY) as u32,
            "the table's end"
        );
        assert!(build(1, false, FARC_FIELDS, &[(&"n".repeat(0x21), &a)]).is_err());
        assert!(build(1, true, FARC_FIELDS, &[("x", &a)]).is_err());
        round_trip(1, &[]);
    }

    #[test]
    fn farc_v4_round_trip() {
        let (a, c) = (text(500, 3), text(17, 4));
        round_trip(4, &[("model.bgrs", &a), ("c", &c), ("ü-name.bch", &a)]);
        let b = farc_bytes(4, false, &[("x", &a), ("yy", &c)]);
        assert_eq!(at(&b, 0x24), 0x80);
        let fl = at(&b, 0x28);
        assert_eq!(
            u64::from(at(&b, 0x2C)),
            (0x80 + u64::from(fl)).next_multiple_of(128)
        );
        assert_eq!(at(&b, 0x30) as usize, b.len() - 0x80 - fl as usize);
        assert_eq!(&b[0x80..0x84], b"SIR0");
        round_trip(4, &[]);
    }

    #[test]
    fn farc_v5_named_round_trip() {
        let (a, c) = (text(2000, 5), text(33, 6));
        round_trip(5, &[("a.bin", &a), ("b.sir0", &c), ("c", &[])]);
        let b = farc_bytes(5, false, &[("a", &a)]);
        assert_eq!(head(&b).table, Table::Named);
        // an empty member whose offset lies inside another member
        let mut inside = farc_bytes(5, false, &[("a", &a), ("e", &[])]);
        let field = head(&inside).entries[1].field;
        inside[field..field + 4].copy_from_slice(&16u32.to_le_bytes());
        assert_eq!(detect(&inside), Some(Kind::Farc));
        assert_eq!(rebuilt(&inside, &[]).unwrap(), inside);
        assert_eq!(rebuilt(&inside, &[("e", &[])]).unwrap(), inside);
        let grown = rebuilt(&inside, &[("a", &text(4000, 1))]).unwrap();
        assert_eq!(head(&grown).entries[1].offset, 16);
        assert!(rebuilt(&inside, &[("e", b"bytes")]).is_err());
    }

    #[test]
    fn farc_v5_hashed_numbered_with_hash_shown() {
        let (a, c, d) = (text(100, 7), text(900, 8), text(40, 9));
        let spec: [(&str, &[u8]); 3] = [("alpha.bch", &a), ("beta.cgfx", &c), ("gamma", &d)];
        let b = farc_bytes(5, true, &spec);
        assert_eq!(detect(&b), Some(Kind::Farc));
        let f = head(&b);
        assert_eq!(f.table, Table::Hashed);
        let m = listed(&b);
        assert_eq!(segments(&m), ["0", "1", "2"]);
        let mut want: Vec<(u32, &[u8])> = spec
            .iter()
            .map(|(n, p)| (farc_hash(&utf16le(n)), *p))
            .collect();
        want.sort_by_key(|w| w.0);
        for (i, (mem, (hash, bytes))) in m.iter().zip(&want).enumerate() {
            assert_eq!(mem.hash, Some(*hash), "{i}");
            assert_eq!(mem.name, None, "{i}: no name without a name set");
            assert_eq!(stored(&b, mem), *bytes);
            assert_eq!(container::find(Kind::Farc, &m, &i.to_string()), Some(mem));
        }
        assert!(
            m.windows(2).all(|w| w[0].hash < w[1].hash),
            "sorted by hash"
        );
        assert!(
            m.windows(2).all(|w| w[0].range.end <= w[1].range.start),
            "data in hash order"
        );
        assert_eq!(format!("{:08X}", m[0].hash.unwrap()).len(), 8);
        assert_eq!(container::find(Kind::Farc, &m, "alpha.bch"), None);
        assert_eq!(container::find(Kind::Farc, &m, "3"), None);
        assert_eq!(rebuilt(&b, &[]).unwrap(), b);
        // CRC-32 as zlib computes it, over the UTF-16LE bytes
        assert_eq!(farc_hash(b"123456789"), 0xCBF4_3926);
        assert_eq!(farc_hash(&[]), 0);
        assert_eq!(utf16le("aé"), [0x61, 0, 0xE9, 0]);
    }

    #[test]
    fn farc_v5_hashed_name_resolved_from_set() {
        let p = text(64, 1);
        let b = farc_bytes(5, true, &[("one.bch", &p), ("two.bch", &p), ("three", &p)]);
        let mut m = listed(&b);
        let set = names(&["two.bch", "three", "not.here"]);
        show_names(&mut m, &set);
        let shown: Vec<Option<&str>> = m.iter().map(|m| m.name.as_deref()).collect();
        assert_eq!(shown.iter().filter(|n| n.is_some()).count(), 2);
        for mem in &m {
            let h = mem.hash.unwrap();
            assert_eq!(mem.name.as_deref(), set.name_of(h));
            if let Some(n) = &mem.name {
                assert_eq!(farc_hash(&utf16le(n)), h);
            }
        }
        // lower case or another spelling resolves nothing
        let mut m2 = listed(&b);
        show_names(&mut m2, &names(&["TWO.BCH", "three.bin"]));
        assert!(m2.iter().all(|m| m.name.is_none()));
        // a named FARC's members keep their own names
        let named = farc_bytes(5, false, &[("two.bch", &p)]);
        let mut n = listed(&named);
        show_names(&mut n, &names(&["other"]));
        assert_eq!(n[0].name.as_deref(), Some("two.bch"));
    }

    #[test]
    fn farc_address_same_with_and_without_name() {
        let leaf = text(700, 2);
        let sarc = sarc_bytes(false, 4, &[("leaf.bin", &leaf)]);
        let other = text(200, 3);
        let b = farc_bytes(5, true, &[("x.sarc", &sarc), ("y.bin", &other)]);
        let plain = listed(&b);
        let mut shown = plain.clone();
        show_names(&mut shown, &names(&["x.sarc", "y.bin"]));
        assert_eq!(segments(&plain), segments(&shown));
        assert!(shown.iter().all(|m| m.name.is_some()));
        for (p, s) in plain.iter().zip(&shown) {
            assert_eq!((&p.range, p.hash), (&s.range, s.hash));
            assert_eq!(container::find(Kind::Farc, &shown, &p.segment), Some(s));
            assert_eq!(
                container::find(Kind::Farc, &shown, s.name.as_ref().unwrap()),
                None
            );
        }
        // a nested address goes through the number either way
        let i = plain
            .iter()
            .position(|m| m.hash == Some(farc_hash(&utf16le("x.sarc"))))
            .unwrap();
        let path = segs(&[&i.to_string(), "leaf.bin"]);
        let budget = Budget::new(1 << 26);
        let bo = bounds(&budget);
        let len = b.len() as u64;
        let level = nested::open_last(Kind::Farc, &mut Cursor::new(&b), len, &path, &bo, "f")
            .unwrap()
            .unwrap();
        assert_eq!(level.plain(), leaf);
        // written through the number: the other member and every address kept
        let mut grown = leaf.clone();
        grown.extend(b"more");
        let mut edit = Edit::default();
        edit.set(&path, grown.clone());
        let replace = nested::apply_members(
            Kind::Farc,
            &mut Cursor::new(&b),
            len,
            &edit.members,
            1,
            &bo,
            "f",
        )
        .unwrap();
        let mut out = Vec::new();
        replace
            .rebuild(Kind::Farc, &mut Cursor::new(&b), &mut out, u64::MAX)
            .unwrap();
        let after = listed(&out);
        assert_eq!(segments(&after), segments(&plain));
        let back = nested::open_last(
            Kind::Farc,
            &mut Cursor::new(&out),
            out.len() as u64,
            &path,
            &bo,
            "f",
        )
        .unwrap()
        .unwrap();
        assert_eq!(back.plain(), grown);
        let o = 1 - i;
        assert_eq!(stored(&out, &after[o]), stored(&b, &plain[o]));
    }

    /// The offset/length field ranges of `f`'s entries.
    fn fields_of(f: &Farc) -> Vec<Range<usize>> {
        f.entries.iter().map(|e| e.field..e.field + 8).collect()
    }

    /// `b` with the bytes at `skip` zeroed.
    fn without(b: &[u8], skip: &[Range<usize>]) -> Vec<u8> {
        let mut b = b.to_vec();
        for r in skip {
            b[r.clone()].fill(0);
        }
        b
    }

    #[test]
    fn farc_replace_and_grow_recomputes_0x28_0x2c_0x30_keeps_rest() {
        let ps: Vec<Vec<u8>> = (0..4).map(|i| text(100 + 150 * i, i as u8)).collect();
        for (version, hashed) in [(1, false), (4, false), (5, false), (5, true)] {
            let spec: Vec<(&str, &[u8])> = ["m0", "m1", "m2", "m3"]
                .iter()
                .zip(&ps)
                .map(|(n, p)| (*n, &p[..]))
                .collect();
            let b = farc_bytes(version, hashed, &spec);
            let before = listed(&b);
            let f = head(&b);
            let target = before[1].segment.clone();
            let big = text(5000, 77);
            let new = rebuilt(&b, &[(&target, &big)]).unwrap();
            let g = head(&new);
            let after = listed(&new);
            assert_eq!(segments(&after), segments(&before));
            assert_eq!(stored(&new, &after[1]), big);
            for k in [0, 2, 3] {
                assert_eq!(
                    stored(&new, &after[k]),
                    stored(&b, &before[k]),
                    "member {k}"
                );
            }
            assert_eq!(new[..0x24], b[..0x24], "magic, 0x04-0x1C, version");
            if version == 1 {
                assert_eq!(new[0x24..0x30], b[0x24..0x30], "count, table, its end");
            } else {
                let (fo, fl) = (at(&new, 0x24) as usize, at(&new, 0x28) as usize);
                assert_eq!((fo, fl), (at(&b, 0x24) as usize, at(&b, 0x28) as usize));
                assert_eq!(at(&new, 0x2C) as usize, (fo + fl).next_multiple_of(128));
                assert_eq!(at(&new, 0x30) as usize, new.len() - fo - fl);
                assert_ne!(at(&new, 0x30), at(&b, 0x30), "grown");
                assert_eq!(new[0x34..0x80], b[0x34..0x80]);
            }
            assert_eq!(g.data_start, f.data_start);
            // the table moved only in offsets and lengths
            let ds = f.data_start as usize;
            let mut skip = fields_of(&f);
            skip.push(0x30..0x34);
            if version == 1 {
                skip.pop();
            }
            assert_eq!(without(&new[..ds], &skip), without(&b[..ds], &skip));
            assert!(new.len() > b.len());
            // shrinking a member keeps the others where they were
            let small = rebuilt(&b, &[(&target, b"tiny")]).unwrap();
            let s = listed(&small);
            for k in [0, 2, 3] {
                assert_eq!(
                    s[k].range, before[k].range,
                    "{version}: member {k} in place"
                );
            }
            assert_eq!(small.len(), b.len());
            // keys that name nothing, or one member twice
            assert!(rebuilt(&b, &[("nothing", b"x")]).is_err());
            assert!(rebuilt(&b, &[("9", b"x")]).is_err());
            if hashed {
                assert!(rebuilt(&b, &[("1", b"x"), ("01", b"y")]).is_err());
            }
            // refused before anything is written when too large
            let mut out = Vec::new();
            let r = BTreeMap::from([(target.clone(), vec![1u8; 9000])]);
            let err =
                container::rebuild_within(Kind::Farc, &mut Cursor::new(&b), &r, &mut out, 4000);
            assert!(err.unwrap_err().to_string().contains("larger than"));
            assert!(out.is_empty());
        }
    }

    #[test]
    fn farc_keeps_alignment_and_zero_fill() {
        let ps: Vec<Vec<u8>> = (0..5).map(|i| text(37 + 61 * i, i as u8)).collect();
        for (version, hashed) in [(1, false), (4, false), (5, true)] {
            let spec: Vec<(&str, &[u8])> = ["a", "b", "c", "d", "e"]
                .iter()
                .zip(&ps)
                .map(|(n, p)| (*n, &p[..]))
                .collect();
            let b = farc_bytes(version, hashed, &spec);
            let before = listed(&b);
            for (grow, size) in [(0, 3000), (2, 1), (4, 999), (1, 0)] {
                let seg = before[grow].segment.clone();
                let new = rebuilt(&b, &[(&seg, &text(size, 9))]).unwrap();
                let f = head(&new);
                let a = f.align();
                let ds = u64::from(f.data_start);
                let after = listed(&new);
                let mut end = ds;
                let mut by_start: Vec<&Member> = after.iter().collect();
                by_start.sort_by_key(|m| m.range.start);
                for m in by_start {
                    assert_eq!((m.range.start - ds) % a, 0, "aligned");
                    assert!(
                        new[end as usize..m.range.start as usize]
                            .iter()
                            .all(|&c| c == 0)
                    );
                    end = m.range.end;
                }
                assert_eq!(
                    new.len() as u64,
                    ds + (end - ds).next_multiple_of(a),
                    "tail"
                );
                assert!(new[end as usize..].iter().all(|&c| c == 0), "zero tail");
            }
        }
        // a gap wider than the alignment stays as it is
        let a = text(40, 1);
        let mut b = farc_bytes(4, false, &[("a", &a), ("b", &a)]);
        let f = head(&b);
        let ds = f.data_start as usize;
        let field = f.entries[1].field;
        let moved = at(&b, field) + 64;
        b[field..field + 4].copy_from_slice(&moved.to_le_bytes());
        let from = ds + f.entries[1].offset as usize;
        let mut gap = vec![0u8; 64];
        gap.extend(&b[from..]);
        b.truncate(from);
        b.extend(gap);
        let n = b.len() as u32 - 0x80 - at(&b, 0x28);
        b[0x30..0x34].copy_from_slice(&n.to_le_bytes());
        assert_eq!(detect(&b), Some(Kind::Farc));
        let m = listed(&b);
        assert_eq!(rebuilt(&b, &[]).unwrap(), b);
        let new = rebuilt(&b, &[("a", &text(50, 2))]).unwrap();
        assert_eq!(listed(&new)[1].range, m[1].range, "the wide gap kept");
    }

    #[test]
    fn farc_sir0_pointer_list_unchanged() {
        let ps: Vec<Vec<u8>> = (0..3).map(|i| text(80 + 300 * i, i as u8)).collect();
        for (version, hashed) in [(4, false), (5, false), (5, true)] {
            let spec: Vec<(&str, &[u8])> = ["p", "q", "r"]
                .iter()
                .zip(&ps)
                .map(|(n, p)| (*n, &p[..]))
                .collect();
            let b = farc_bytes(version, hashed, &spec);
            let fo = at(&b, 0x24) as usize;
            let fat = |b: &[u8]| b[fo..fo + at(b, 0x28) as usize].to_vec();
            let list_at = at(&b, fo + 8) as usize;
            let seg = listed(&b)[0].segment.clone();
            let new = rebuilt(&b, &[(&seg, &text(4000, 5))]).unwrap();
            let (old, now) = (fat(&b), fat(&new));
            assert_eq!(old.len(), now.len(), "the FAT keeps its length");
            assert_eq!(old[list_at..], now[list_at..], "pointer list unchanged");
            assert_eq!(old[..16], now[..16], "SIR0 header unchanged");
            let f = head(&b);
            let skip: Vec<Range<usize>> = fields_of(&f)
                .into_iter()
                .map(|r| r.start - fo..r.end - fo)
                .collect();
            assert_eq!(without(&old, &skip), without(&now, &skip));
            // the list is what the pointers say: 4, 8, the name fields, the sub-header
            let names = if hashed { 0 } else { 3 };
            let ptrs = decode_list(&old[list_at..]);
            assert_eq!(ptrs.len(), 3 + names);
            assert_eq!(&ptrs[..2], [4, 8]);
            assert_eq!(*ptrs.last().unwrap(), at(&old, 4) as usize);
        }
    }

    fn decode_list(b: &[u8]) -> Vec<usize> {
        let mut out = Vec::new();
        let (mut acc, mut v) = (0, 0);
        for &c in b {
            v = (v << 7) | usize::from(c & 0x7F);
            if c & 0x80 == 0 {
                if v == 0 {
                    break;
                }
                acc += v;
                out.push(acc);
                v = 0;
            }
        }
        out
    }

    #[test]
    fn farc_hostile_counts_and_sir0() {
        let p = text(120, 3);
        for (version, hashed) in [(1, false), (4, false), (5, false), (5, true)] {
            let good = farc_bytes(version, hashed, &[("a", &p), ("bb", &p)]);
            let f = head(&good);
            let set = |off: usize, v: u32| {
                let mut b = good.clone();
                b[off..off + 4].copy_from_slice(&v.to_le_bytes());
                b
            };
            let e1 = f.entries[1].field;
            let mut cases = vec![
                set(0x20, 2),                    // version
                set(0x20, 6),                    // version
                set(0x2C, at(&good, 0x2C) + 16), // data start
                set(e1 + 4, u32::MAX),           // length past the end
                set(e1, u32::MAX),               // offset past the end
                set(e1, 0),                      // overlapping
                set(e1 + 4, 0),                  // the file ends past the last member
            ];
            if version == 1 {
                cases.push(set(0x24, u32::MAX)); // count
                cases.push(set(0x24, 3)); // count past the table
                cases.push(set(0x28, 0x34)); // table offset
            } else {
                let fo = at(&good, 0x24) as usize;
                let fl = at(&good, 0x28);
                let sub = at(&good, fo + 4) as usize;
                cases.push(set(0x28, u32::MAX)); // FAT length
                cases.push(set(0x28, fl + 0x80)); // FAT past its data start
                cases.push(set(0x24, 0x10)); // FAT inside the header
                cases.push(set(0x30, at(&good, 0x30) + 1)); // size after the FAT
                cases.push(set(fo, 0)); // SIR0 magic
                cases.push(set(fo + 4, fl)); // sub-header past the FAT
                cases.push(set(fo + 4, u32::MAX)); // sub-header far past
                cases.push(set(fo + 8, fl)); // pointer list past the FAT
                cases.push(set(fo + sub + 4, u32::MAX)); // count
                cases.push(set(fo + sub + 4, 1 << 17)); // count past the FAT
                cases.push(set(fo + sub, fl)); // entries past the FAT
                cases.push(set(fo + sub + 8, 2)); // table type
                if version == 4 {
                    cases.push(set(fo + sub + 8, 1)); // no hashed version 4
                }
                // a pointer list without its end, and one pointing past the FAT
                let list = at(&good, fo + 8) as usize;
                let mut open = good.clone();
                open[fo + list..fo + fl as usize].fill(0x81);
                cases.push(open);
                let mut far = good.clone();
                far[fo + list..fo + list + 4].copy_from_slice(&[0x8F, 0xFF, 0x7F, 0]);
                cases.push(far);
                if !hashed {
                    cases.push(set(f.entries[0].field - 4, fl)); // name past the FAT
                    cases.push(set(f.entries[0].field - 4, fl - 1)); // a name without its NUL
                } else {
                    // hashes out of order, or one twice
                    let h0 = at(&good, f.entries[0].field - 4);
                    let h1 = at(&good, f.entries[1].field - 4);
                    cases.push(set(f.entries[0].field - 4, h1));
                    let mut swapped = set(f.entries[0].field - 4, h1);
                    swapped[f.entries[1].field - 4..f.entries[1].field]
                        .copy_from_slice(&h0.to_le_bytes());
                    cases.push(swapped);
                }
                // a pointer list that does not point at the table's pointers
                let mut moved = good.clone();
                moved[fo + list + 1] ^= 0x02; // 8 becomes 10 (or 6)
                cases.push(moved);
                let mut short = good.clone();
                short[fo + list + 2] = 0; // ends after 4 and 8
                cases.push(short);
            }
            for (k, b) in cases.iter().enumerate() {
                let len = b.len() as u64;
                assert_eq!(detect(b), None, "{version}/{hashed}: case {k}");
                assert!(container::list(Kind::Farc, &mut Cursor::new(b), len).is_err());
                let mut out = Vec::new();
                let none = BTreeMap::new();
                assert!(
                    container::rebuild(Kind::Farc, &mut Cursor::new(b), &none, &mut out).is_err(),
                    "{k}"
                );
                assert!(out.is_empty());
            }
        }
        // a header claiming a 4 GiB table reads nothing past the file
        let mut huge = MAGIC.to_vec();
        huge.resize(0x34, 0);
        huge[0x20..0x24].copy_from_slice(&4u32.to_le_bytes());
        huge[0x24..0x28].copy_from_slice(&0x80u32.to_le_bytes());
        huge[0x28..0x2C].copy_from_slice(&0xFFFF_FF00u32.to_le_bytes());
        assert_eq!(head_len(&huge), None);
        assert_eq!(detect(&huge), None);
    }

    /// A reader that counts the bytes read from it.
    struct Counted<'a> {
        inner: Cursor<&'a [u8]>,
        read: u64,
    }

    impl Read for Counted<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.inner.read(buf)?;
            self.read += n as u64;
            Ok(n)
        }
    }

    impl Seek for Counted<'_> {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.inner.seek(pos)
        }
    }

    #[test]
    fn farc_many_entries_one_long_name_bounded() {
        let p = [7u8; 4];
        // one name of more than 1 KiB is refused, one of 1 KiB reads
        for (units, ok) in [(MAX_NAME / 2, true), (MAX_NAME / 2 + 1, false)] {
            let long = "n".repeat(units);
            let b = farc_bytes(4, false, &[(&long, &p), ("b", &p)]);
            assert_eq!(detect(&b).is_some(), ok, "{units}");
        }
        // many entries sharing one long name: more name bytes than the FAT holds
        let names: Vec<String> = (0..2000).map(|i| format!("a{i}")).collect();
        let long = "n".repeat(500);
        let mut spec: Vec<(&str, &[u8])> = vec![(&long, &p)];
        spec.extend(names.iter().map(|n| (n.as_str(), &p[..])));
        let mut b = farc_bytes(4, false, &spec);
        assert_eq!(detect(&b), Some(Kind::Farc));
        let f = head(&b);
        let first = at(&b, f.entries[0].field - 4);
        for e in &f.entries {
            b[e.field - 4..e.field].copy_from_slice(&first.to_le_bytes());
        }
        assert!(2001 * 1000 > at(&b, 0x28) as usize);
        assert_eq!(detect(&b), None);
        let err = read_head(&b, b.len() as u64).unwrap_err();
        assert!(err.to_string().contains("name bytes"), "{err}");
    }

    #[test]
    fn farc_listing_reads_tables_only_and_rebuild_streams() {
        let big = text(3 << 20, 4);
        let small = text(100, 5);
        for (version, hashed) in [(1, false), (5, true)] {
            let b = farc_bytes(version, hashed, &[("big", &big), ("s", &small)]);
            let mut r = Counted {
                inner: Cursor::new(&b),
                read: 0,
            };
            let m = container::list(Kind::Farc, &mut r, b.len() as u64).unwrap();
            assert_eq!(m.len(), 2);
            assert!(r.read < 4096, "tables only");
            let s = m.iter().find(|m| m.len() == 100).unwrap().segment.clone();
            let replace = BTreeMap::from([(s, text(300, 6))]);
            let mut out = Vec::new();
            let mut r = Counted {
                inner: Cursor::new(&b),
                read: 0,
            };
            rewrite(&mut r, &replace, &mut out, u64::MAX).unwrap();
            assert!(r.read < b.len() as u64 + 4096, "each byte read about once");
            assert_eq!(listed(&out).len(), 2);
        }
    }

    #[test]
    fn farc_top_table_past_the_head_lists_and_opens() {
        // a FAT longer than the first bytes a top file is detected by
        let names: Vec<String> = (0..12_000).map(|i| format!("member_{i:05}.bch")).collect();
        let p = text(20, 1);
        let spec: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &p[..])).collect();
        let b = farc_bytes(4, false, &spec);
        assert!(at(&b, 0x28) as usize > container::HEAD);
        assert_eq!(
            container::detect(&b[..container::HEAD], b.len() as u64),
            None
        );
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("big.bin"), &b).unwrap();
        let (kind, m) = crate::members::list(dir.path(), "big.bin").unwrap();
        assert_eq!((kind, m.len()), (Kind::Farc, 12_000));
        let got = crate::members::read(dir.path(), "big.bin::member_11999.bch").unwrap();
        assert_eq!(got, p);
        assert_eq!(crate::members::top_plain("big.bin", b.clone()).unwrap(), b);
        // what every tool asks before it opens an entry, and putting one back
        let entry = "big.bin::member_11999.bch";
        assert!(crate::members::is_member(dir.path(), entry));
        assert!(crate::members::write(dir.path(), entry, b"NEW").unwrap());
        assert!(crate::members::restore(dir.path(), entry).unwrap());
        assert!(std::fs::read(dir.path().join("big.bin")).unwrap() == b);
    }

    #[test]
    fn farc_shared_and_bad_names_numbered() {
        let p = text(30, 1);
        for version in [1, 4, 5] {
            let b = farc_bytes(
                version,
                false,
                &[
                    ("same", &p),
                    ("same", &p),
                    ("", &p),
                    ("a::b", &p),
                    ("d/x", &p),
                    ("123", &p),
                    ("12a", &p),
                ],
            );
            let m = listed(&b);
            assert_eq!(segments(&m), ["0", "1", "2", "3", "4", "5", "12a"]);
            assert_eq!(m[0].name.as_deref(), Some("same"));
            assert_eq!(m[2].name, None);
            assert_eq!(m[5].name.as_deref(), Some("123"));
            assert!(m.iter().all(|m| m.is_addressable()));
            assert_eq!(container::find(Kind::Farc, &m, "123"), None);
            assert_eq!(container::find(Kind::Farc, &m, "005"), Some(&m[5]));
            // an unpaired surrogate is numbered and shown replaced
            let mut bad = farc_bytes(version, false, &[("xq", &p), ("ok", &p)]);
            let at = bad.windows(4).position(|w| w == utf16le("xq")).unwrap();
            bad[at..at + 2].copy_from_slice(&0xD800u16.to_le_bytes());
            let m = listed(&bad);
            assert_eq!(segments(&m), ["0", "ok"]);
            assert!(m[0].name.as_deref().unwrap().ends_with('q'));
        }
    }

    #[test]
    fn farc_every_prefix() {
        let (a, c) = (text(300, 1), text(500, 2));
        for (version, hashed) in [(1, false), (4, false), (5, false), (5, true)] {
            let b = farc_bytes(version, hashed, &[("a", &a), ("c", &c)]);
            let need = head_len(&b).unwrap();
            for cut in 0..b.len() {
                let part = &b[..cut];
                let n = cut as u64;
                assert_eq!(container::detect(part, n), None, "{cut}");
                assert!(container::list(Kind::Farc, &mut Cursor::new(part), n).is_err());
                let mut out = Vec::new();
                let none = BTreeMap::new();
                assert!(
                    container::rebuild(Kind::Farc, &mut Cursor::new(part), &none, &mut out)
                        .is_err(),
                    "{cut}"
                );
                let whole = b.len() as u64;
                let want = (cut >= need).then_some(Kind::Farc);
                assert_eq!(container::detect(part, whole), want, "{cut}");
            }
        }
    }
}
