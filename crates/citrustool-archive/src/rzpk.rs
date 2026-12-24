//! RZPK (Mario Party): a table of named members, each a zlib stream.
//!
//! The 0x20-byte header is `RZPK`, the version (2), the entry count, the data start, an unknown
//! field at 0x10, the name pool's size, an unknown field at 0x18 and a zero field (all u32,
//! little-endian). Two table layouts follow it:
//!
//! - **Name pool** (pool size above 0): the NUL-terminated names, then one 16-byte entry per
//!   member {name offset into the pool, plain size, packed size, data offset}.
//! - **Inline names** (pool size 0): one 44-byte entry per member {name in 0x20 bytes, zero-filled
//!   (a name may fill all 0x20), plain size, packed size, data offset}.
//!
//! The data start is header + pool + table. Data offsets count from the data start. The members
//! lie back to back in table order from it, with no gaps or alignment, the last ending at the
//! file's end; an empty member (packed and plain size 0) has no place in the data (its offset is
//! 0xFFFFFFFF in the samples). Every member is stated as zlib ([`Stated::Packed`]).
//!
//! The fields at 0x10 and 0x18 are unknown: they are kept, never checked ([`NOTE`]), also when a
//! member changes size. A rebuild lays the members out back to back again and rewrites their
//! sizes and offsets and the data start; the header's other fields, the pool and the names stay.

use std::collections::BTreeMap;
use std::ops::Range;

use crate::container::{self, Member, Stated};
use crate::wrap::Wrap;
use crate::{ArchiveError, address, zlib};

const WHAT: &str = "RZPK";

/// The header's length.
pub const HEADER: usize = 0x20;
/// The bytes of a name-pool entry.
pub const POOL_ENTRY: usize = 16;
/// The bytes of an inline-name entry.
pub const INLINE_ENTRY: usize = 44;
/// The most bytes an inline name takes.
pub const INLINE_NAME: usize = 0x20;
/// The most members an RZPK is read with (the samples' largest has 334).
pub const MAX_MEMBERS: usize = 1 << 16;
/// The most bytes of header, pool and table an RZPK is read with.
pub const MAX_HEAD: usize = 16 << 20;
/// The offset an empty member has: it has no place in the data.
pub const NO_OFFSET: u32 = u32::MAX;
/// What the CLI and the explorer say of every RZPK: its field at 0x10 is unknown.
pub const NOTE: &str = "field 0x10 kept, not checked";

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// One table entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The name as shown (invalid UTF-8 replaced).
    pub name: String,
    /// The name's bytes as stored.
    pub raw_name: Vec<u8>,
    pub plain: u32,
    pub packed: u32,
    /// The data offset as stored (from the data start; [`NO_OFFSET`] for the empty member of the
    /// samples).
    pub offset: u32,
    /// Where its stored bytes are in the file: an empty member's range is empty, where the next
    /// member starts.
    pub range: Range<u64>,
}

/// An RZPK's header and table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rzpk {
    /// The inline-name layout (pool size 0).
    pub inline: bool,
    /// Header + pool + table: where the data starts.
    pub data_start: u32,
    /// The unknown fields at 0x10 and 0x18, kept as they are.
    pub field_10: u32,
    pub field_18: u32,
    pub entries: Vec<Entry>,
}

/// The table's start and entry length for a pool of `pool` bytes.
fn layout(pool: u32) -> (usize, usize) {
    if pool == 0 {
        (HEADER, INLINE_ENTRY)
    } else {
        (HEADER + pool as usize, POOL_ENTRY)
    }
}

/// Where in the entry at `i` its plain size starts (the packed size and offset follow).
fn sizes_at(pool: u32, i: usize) -> usize {
    let (table, entry) = layout(pool);
    table + i * entry + if pool == 0 { INLINE_NAME } else { 4 }
}

/// How many first bytes of an RZPK [`read_head`] needs (header, pool and table: its data
/// start), from its first [`HEADER`]; `None` when they are no RZPK's start: the magic, version 2,
/// at most [`MAX_MEMBERS`] entries and a data start that is header + pool + table.
pub fn head_len(head: &[u8]) -> Option<usize> {
    // 0x1C is 0 in all 10,995 sample files
    if !head.starts_with(b"RZPK") || u32_at(head, 4)? != 2 || u32_at(head, 0x1C)? != 0 {
        return None;
    }
    let count = u32_at(head, 8)? as usize;
    let pool = u32_at(head, 0x14)?;
    if count > MAX_MEMBERS {
        return None;
    }
    let (table, entry) = layout(pool);
    let start = table.checked_add(count * entry)?;
    (start == u32_at(head, 0x0C)? as usize && start <= MAX_HEAD).then_some(start)
}

/// The header and table of the RZPK whose first bytes are `head` (at least its data start,
/// [`head_len`]) and whose whole length is `len`, refused unless they fit the layout exactly:
/// every name inside its pool or field, every non-empty member starting where the one before
/// ends (the first at the data start), the last ending at the file's end, an empty member empty
/// in both sizes.
pub fn read_head(head: &[u8], len: u64) -> Result<Rzpk, ArchiveError> {
    let bad = |why: &str| Err(ArchiveError::format(WHAT, why));
    let Some(start) = head_len(head) else {
        return bad("no RZPK header");
    };
    if head.len() < start || start as u64 > len {
        return bad("the table runs past the end");
    }
    let count = u32_at(head, 8).unwrap_or_default() as usize;
    let pool = u32_at(head, 0x14).unwrap_or_default();
    let (table, entry) = layout(pool);
    let names = &head[HEADER..table];
    let mut entries = Vec::with_capacity(count);
    let mut end = start as u64;
    for i in 0..count {
        let at = table + i * entry;
        let raw: &[u8] = if pool == 0 {
            let field = &head[at..at + INLINE_NAME];
            let n = field.iter().position(|&c| c == 0).unwrap_or(INLINE_NAME);
            if field[n..].iter().any(|&c| c != 0) {
                return bad("an inline name is not zero-filled");
            }
            &field[..n]
        } else {
            let from = u32_at(head, at).unwrap_or_default() as usize;
            let Some(rest) = names.get(from..) else {
                return bad("a name runs past the pool");
            };
            let Some(n) = rest.iter().position(|&c| c == 0) else {
                return bad("a name runs past the pool");
            };
            &rest[..n]
        };
        let s = sizes_at(pool, i);
        let field = |k: usize| u32_at(head, s + 4 * k).unwrap_or_default();
        let (plain, packed, offset) = (field(0), field(1), field(2));
        let range = if packed == 0 {
            if plain != 0 {
                return bad("an empty member states a plain size");
            }
            end..end
        } else {
            if u64::from(offset) + start as u64 != end {
                return bad("a member does not start where the one before ends");
            }
            end += u64::from(packed);
            if end > len {
                return bad("a member runs past the end");
            }
            end - u64::from(packed)..end
        };
        entries.push(Entry {
            name: String::from_utf8_lossy(raw).into_owned(),
            raw_name: raw.to_vec(),
            plain,
            packed,
            offset,
            range,
        });
    }
    if end != len {
        return bad("the last member does not end at the end");
    }
    Ok(Rzpk {
        inline: pool == 0,
        data_start: start as u32,
        field_10: u32_at(head, 0x10).unwrap_or_default(),
        field_18: u32_at(head, 0x18).unwrap_or_default(),
        entries,
    })
}

/// Whether `head` (the first bytes of something `len` long, at least its data start) is an RZPK,
/// as [`read_head`] checks it.
pub fn is_rzpk(head: &[u8], len: u64) -> bool {
    read_head(head, len).is_ok()
}

/// Whether the member `e` is addressed by its name: a name no other member of the table has
/// (`shared` counts each name's bytes) that is valid UTF-8, not empty, all digits (it would read
/// as a number), nor holding `::` or `/`, nor `.` or `..` (a folder's name when written out). Any
/// other member is addressed by its table index.
fn by_name(e: &Entry, shared: &BTreeMap<&[u8], usize>) -> bool {
    let raw = &e.raw_name[..];
    shared.get(raw) == Some(&1)
        && std::str::from_utf8(raw).is_ok()
        && address::number(&e.name).is_none()
        && !raw.is_empty()
        && !e.name.contains(address::JOIN)
        && !raw.contains(&b'/')
        && !matches!(raw, b"." | b"..")
}

/// The members of a table's `entries` as [`container::list`] gives them, each stated zlib: the segment is the
/// entry's name where [`by_name`] allows it, else its table index (`0`, `1`, …), so every member
/// has an address of its own that stays as long as the table does (a rebuild never renames or
/// reorders). The name is shown either way (none when empty).
pub(crate) fn members(entries: &[Entry]) -> Vec<Member> {
    let mut shared: BTreeMap<&[u8], usize> = BTreeMap::new();
    for e in entries {
        *shared.entry(&e.raw_name[..]).or_default() += 1;
    }
    entries
        .iter()
        .enumerate()
        .map(|(i, e)| Member {
            segment: if by_name(e, &shared) {
                e.name.clone()
            } else {
                i.to_string()
            },
            range: e.range.clone(),
            name: (!e.raw_name.is_empty()).then(|| e.name.clone()),
            stated: Stated::Packed(Wrap::Zlib),
            hash: None,
        })
        .collect()
}

/// The index of the member of `members` (as [`members`] gave them) that `segment` names: a
/// numbered member by its index in any spelling of digits, a named one by its exact name.
pub fn index_of(members: &[Member], segment: &str) -> Option<usize> {
    match address::number(segment) {
        Some(i) => members
            .get(i)
            .filter(|m| address::number(&m.segment) == Some(i))
            .map(|_| i),
        None => members.iter().position(|m| m.segment == segment),
    }
}

/// The plain size of `bytes`, new stored bytes for the member `at`: 0 for none, else the size of
/// the one whole zlib stream they must be.
fn new_plain(what: &'static str, bytes: &[u8], at: &str) -> Result<u32, ArchiveError> {
    if bytes.is_empty() {
        return Ok(0);
    }
    let n = zlib::validate(bytes).map_err(|e| {
        ArchiveError::format(
            what,
            format!("{at} is zlib-packed; the new bytes are no whole zlib stream ({e})"),
        )
    })?;
    Ok(n as u32)
}

/// The new stored bytes of `replace` (keyed by segment) with their plain sizes, by index in
/// `members`, for a `what` whose members are all zlib. Two keys naming one member are refused.
pub(crate) fn new_members<'a>(
    what: &'static str,
    members: &[Member],
    replace: &'a BTreeMap<String, Vec<u8>>,
) -> Result<BTreeMap<usize, (&'a [u8], u32)>, ArchiveError> {
    let mut new: BTreeMap<usize, (&[u8], u32)> = BTreeMap::new();
    for (segment, bytes) in replace {
        let i = index_of(members, segment).ok_or_else(|| container::no_member(segment))?;
        let at = format!("member {segment}");
        if new
            .insert(i, (bytes, new_plain(what, bytes, &at)?))
            .is_some()
        {
            return Err(ArchiveError::format(
                what,
                format!("{segment} and another key name the same member"),
            ));
        }
    }
    Ok(new)
}

/// The RZPK `b` with the members in `replace` (keyed by segment, [`index_of`]; as stored bytes:
/// one whole zlib stream each, or none for an empty member) swapped in, laid out again back to
/// back in table order with sizes, offsets and the data start rewritten; the header's other
/// fields, the pool and the names are kept. A member that becomes empty gets [`NO_OFFSET`]; one that stays empty
/// keeps its offset. Two keys naming one member are refused. Refused before it is built when it
/// would be larger than `max`.
pub fn rebuild(
    b: &[u8],
    replace: &BTreeMap<String, Vec<u8>>,
    max: u64,
) -> Result<Vec<u8>, ArchiveError> {
    let r = read_head(b, b.len() as u64)?;
    let new = new_members(WHAT, &members(&r.entries), replace)?;
    let start = u64::from(r.data_start);
    let sizes: Vec<u64> = (r.entries.iter().enumerate())
        .map(|(i, e)| {
            new.get(&i)
                .map_or(u64::from(e.packed), |n| n.0.len() as u64)
        })
        .collect();
    let total = start + sizes.iter().sum::<u64>();
    let limit = max.min(u64::from(u32::MAX));
    if total > limit {
        return Err(ArchiveError::format(
            WHAT,
            format!("the RZPK would be larger than {}", container::mib(limit)),
        ));
    }
    let pool = u32_at(b, 0x14).unwrap_or_default();
    let mut out = Vec::with_capacity(total as usize);
    out.extend(&b[..start as usize]);
    out[0x0C..0x10].copy_from_slice(&r.data_start.to_le_bytes());
    let mut at = 0u64;
    for (i, (e, &size)) in r.entries.iter().zip(&sizes).enumerate() {
        let (plain, offset) = match new.get(&i) {
            Some(&(_, plain)) if size == 0 => {
                (plain, if e.packed == 0 { e.offset } else { NO_OFFSET })
            }
            Some(&(_, plain)) => (plain, at as u32),
            None if size == 0 => (e.plain, e.offset),
            None => (e.plain, at as u32),
        };
        let s = sizes_at(pool, i);
        for (k, v) in [plain, size as u32, offset].into_iter().enumerate() {
            out[s + 4 * k..s + 4 * k + 4].copy_from_slice(&v.to_le_bytes());
        }
        at += size;
    }
    for (i, e) in r.entries.iter().enumerate() {
        match new.get(&i) {
            Some((bytes, _)) => out.extend(*bytes),
            None => out.extend(&b[e.range.start as usize..e.range.end as usize]),
        }
    }
    Ok(out)
}

/// A new RZPK of `members` (name, plain bytes; each packed with [`zlib::compress`], an empty one
/// stored empty with [`NO_OFFSET`]) in the `inline` layout or with a name pool, its unknown
/// fields at 0x10 and 0x18 set to `fields`. An inline name must fit its 0x20 bytes; no name may
/// hold a NUL.
pub fn build(
    inline: bool,
    fields: (u32, u32),
    members: &[(&str, &[u8])],
) -> Result<Vec<u8>, ArchiveError> {
    for (name, _) in members {
        if name.as_bytes().contains(&0) {
            return Err(ArchiveError::format(WHAT, "a name holds a NUL byte"));
        }
        if inline && name.len() > INLINE_NAME {
            return Err(ArchiveError::format(
                WHAT,
                format!("the inline name {name} is longer than 0x20 bytes"),
            ));
        }
    }
    let mut pool = Vec::new();
    let mut name_at = Vec::new();
    if !inline {
        for (name, _) in members {
            name_at.push(pool.len() as u32);
            pool.extend(name.as_bytes());
            pool.push(0);
        }
        // a pool of size 0 would read as the inline layout
        pool.resize(pool.len().max(1).next_multiple_of(4), 0);
    }
    let streams: Vec<Vec<u8>> = members
        .iter()
        .map(|(_, p)| {
            if p.is_empty() {
                Ok(Vec::new())
            } else {
                zlib::compress(p)
            }
        })
        .collect::<Result<_, _>>()?;
    let entry = if inline { INLINE_ENTRY } else { POOL_ENTRY };
    let start = HEADER + pool.len() + members.len() * entry;
    let mut b = Vec::new();
    b.extend(b"RZPK");
    for v in [
        2,
        members.len() as u32,
        start as u32,
        fields.0,
        pool.len() as u32,
        fields.1,
        0,
    ] {
        b.extend(v.to_le_bytes());
    }
    b.extend(&pool);
    let mut at = 0u32;
    for (i, ((name, plain), s)) in members.iter().zip(&streams).enumerate() {
        if inline {
            let mut field = [0u8; INLINE_NAME];
            field[..name.len()].copy_from_slice(name.as_bytes());
            b.extend(field);
        } else {
            b.extend(name_at[i].to_le_bytes());
        }
        let offset = if s.is_empty() { NO_OFFSET } else { at };
        for v in [plain.len() as u32, s.len() as u32, offset] {
            b.extend(v.to_le_bytes());
        }
        at += s.len() as u32;
    }
    for s in &streams {
        b.extend(s);
    }
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::container::{self, Kind, Member};
    use crate::nested::{self, Bounds, Budget, Edit};
    use crate::testing::{rzpk_bytes, sarc_bytes};
    use crate::wrap;
    use std::io::Cursor;

    fn listed(b: &[u8]) -> Vec<Member> {
        container::list(Kind::Rzpk, &mut Cursor::new(b), b.len() as u64).unwrap()
    }

    fn rebuilt(b: &[u8], replace: &[(&str, &[u8])]) -> Result<Vec<u8>, ArchiveError> {
        let replace = replace
            .iter()
            .map(|(s, v)| (s.to_string(), v.to_vec()))
            .collect();
        let mut out = Vec::new();
        container::rebuild(Kind::Rzpk, &mut Cursor::new(b), &replace, &mut out).map(|()| out)
    }

    fn stored(b: &[u8], m: &Member) -> Vec<u8> {
        container::read(Kind::Rzpk, &mut Cursor::new(b), m).unwrap()
    }

    fn detect(b: &[u8]) -> Option<Kind> {
        container::detect(b, b.len() as u64)
    }

    fn at(b: &[u8], at: usize) -> u32 {
        u32_at(b, at).unwrap()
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

    fn text(n: usize, seed: u8) -> Vec<u8> {
        (0..n)
            .map(|i| b"citrus members "[i % 15] ^ seed ^ (i / 97) as u8)
            .collect()
    }

    /// Lists, unpacks and rebuilds unchanged the RZPK of `members` in the `inline` layout.
    fn round_trip(inline: bool, members: &[(&str, &[u8])]) {
        let b = rzpk_bytes(inline, (0xABCD, 7), members);
        assert_eq!(detect(&b), Some(Kind::Rzpk));
        assert_eq!(head_len(&b), Some(at(&b, 0x0C) as usize));
        let r = read_head(&b, b.len() as u64).unwrap();
        assert_eq!(r.inline, inline);
        assert_eq!((r.field_10, r.field_18), (0xABCD, 7));
        let m = listed(&b);
        assert_eq!(m.len(), members.len());
        let mut end = u64::from(r.data_start);
        for ((mem, (name, plain)), e) in m.iter().zip(members).zip(&r.entries) {
            assert_eq!(mem.segment, *name);
            assert_eq!(mem.name.as_deref(), Some(*name));
            assert_eq!(mem.stated, Stated::Packed(Wrap::Zlib));
            assert_eq!(container::find(Kind::Rzpk, &m, name), Some(mem));
            assert_eq!(mem.range.start, end, "back to back");
            end = mem.range.end;
            assert_eq!(e.plain as usize, plain.len());
            let s = stored(&b, mem);
            assert_eq!(s, zlib::compress(plain).unwrap());
            let (w, p) = container::unwrap_member(0, mem.stated, &s)
                .unwrap()
                .unwrap();
            assert_eq!((w, &p[..]), (Wrap::Zlib, *plain));
        }
        assert_eq!(end, b.len() as u64, "the last member ends at the end");
        assert_eq!(rebuilt(&b, &[]).unwrap(), b, "unchanged");
        // each member written back as it is packed: the same bytes
        for (name, plain) in members {
            assert_eq!(
                rebuilt(&b, &[(name, &zlib::compress(plain).unwrap())]).unwrap(),
                b
            );
        }
    }

    #[test]
    fn rzpk_pool_layout_round_trip() {
        let (a, c, d) = (text(500, 1), text(3, 2), text(9000, 3));
        round_trip(
            false,
            &[("model_a.bch", &a), ("c", &c), ("sound.d.bcsar", &d)],
        );
        let b = rzpk_bytes(false, (0, 0), &[("x", &a), ("yy", &c)]);
        assert_eq!(at(&b, 0x14) % 4, 0, "pool padded to 4");
        assert_eq!(
            at(&b, 0x0C),
            (HEADER + at(&b, 0x14) as usize + 2 * POOL_ENTRY) as u32
        );
        assert_eq!(Kind::Rzpk.name(), "RZPK");
    }

    #[test]
    fn rzpk_inline_layout_round_trip() {
        let full = "n".repeat(INLINE_NAME);
        let (a, c) = (text(700, 4), text(40, 5));
        round_trip(true, &[("first.cgfx", &a), (&full, &c), ("z", &a)]);
        let b = rzpk_bytes(true, (1, 2), &[("x", &a)]);
        assert_eq!(at(&b, 0x14), 0, "no pool");
        assert_eq!(at(&b, 0x0C), (HEADER + INLINE_ENTRY) as u32);
        // a name filling its field reads whole; a name with bytes after its NUL is refused
        let m = listed(&rzpk_bytes(true, (0, 0), &[(&full, &a)]));
        assert_eq!(m[0].segment, full);
        let mut bad = b.clone();
        bad[HEADER + 5] = b'q';
        assert!(read_head(&bad, bad.len() as u64).is_err());
    }

    #[test]
    fn rzpk_zero_members_and_zero_size_member() {
        for inline in [true, false] {
            let b = rzpk_bytes(inline, (5, 6), &[]);
            assert_eq!(b.len(), at(&b, 0x0C) as usize, "data start is the end");
            assert_eq!(detect(&b), Some(Kind::Rzpk));
            assert!(listed(&b).is_empty());
            assert_eq!(rebuilt(&b, &[]).unwrap(), b);
            // a zero-size member: empty in both sizes, offset 0xFFFFFFFF, kept as it is
            let p = text(300, 6);
            let b = rzpk_bytes(inline, (0, 0), &[("a", &p), ("empty", &[]), ("b", &p)]);
            let r = read_head(&b, b.len() as u64).unwrap();
            assert_eq!(
                (r.entries[1].plain, r.entries[1].packed, r.entries[1].offset),
                (0, 0, NO_OFFSET)
            );
            let m = listed(&b);
            assert!(m[1].is_empty());
            assert_eq!(m[1].range.start, m[2].range.start);
            assert!(stored(&b, &m[1]).is_empty());
            assert_eq!(rebuilt(&b, &[]).unwrap(), b);
            assert_eq!(rebuilt(&b, &[("empty", &[])]).unwrap(), b);
            // filled: it takes its place in the data; emptied: no place, no sizes
            let filled = rebuilt(&b, &[("empty", &zlib::compress(b"now some").unwrap())]).unwrap();
            let r2 = read_head(&filled, filled.len() as u64).unwrap();
            assert_eq!(r2.entries[1].plain, 8);
            assert_eq!(r2.entries[1].offset, r.entries[0].packed);
            assert_eq!(stored(&filled, &listed(&filled)[2]), stored(&b, &m[2]));
            let emptied = rebuilt(&b, &[("a", &[])]).unwrap();
            let r3 = read_head(&emptied, emptied.len() as u64).unwrap();
            assert_eq!(
                (
                    r3.entries[0].plain,
                    r3.entries[0].packed,
                    r3.entries[0].offset
                ),
                (0, 0, NO_OFFSET)
            );
            assert_eq!(r3.entries[2].offset, 0);
            // the empty member opens as an empty zlib member
            let budget = Budget::new(1 << 26);
            let level = nested::open_last(
                Kind::Rzpk,
                &mut Cursor::new(&b),
                b.len() as u64,
                &segs(&["empty"]),
                &bounds(&budget),
                "f",
            )
            .unwrap()
            .unwrap();
            assert_eq!(level.wrap, Some(Wrap::Zlib));
            assert!(level.plain().is_empty());
        }
    }

    #[test]
    fn rzpk_members_are_stated_zlib_and_see_through() {
        let leaf = text(2000, 7);
        let sarc = sarc_bytes(false, 4, &[("leaf.bin", &leaf), ("other", b"keep me")]);
        let other = text(100, 8);
        let top = rzpk_bytes(false, (0, 0), &[("x.sarc", &sarc), ("y", &other)]);
        let len = top.len() as u64;
        let m = listed(&top);
        for mem in &m {
            let s = stored(&top, mem);
            assert_eq!(s[..2], [0x78, 0x9C]);
            assert_eq!(container::member_wrap(0, mem.stated, &s), Some(Wrap::Zlib));
            // the same bytes where no table says zlib stay as they are
            assert_eq!(container::member_wrap(0, Stated::Unsaid, &s), None);
            assert_eq!(wrap::detect(&s), None);
        }
        let s = stored(&top, &m[0]);
        let (w, p) = container::plain_member(0, m[0].stated, s.clone(), 1 << 20).unwrap();
        assert_eq!((w, p), (Some(Wrap::Zlib), sarc.clone()));
        // bounded: a member past the limit is refused, not unpacked
        assert!(container::plain_member(0, m[0].stated, s.clone(), 64).is_err());
        // a stated member whose bytes are no stream shows as stored
        let junk = b"not zlib at all".to_vec();
        assert_eq!(container::member_wrap(0, m[0].stated, &junk), None);
        assert_eq!(
            container::plain_member(0, m[0].stated, junk.clone(), 1 << 20).unwrap(),
            (None, junk)
        );
        // two levels: RZPK member, SARC member
        let budget = Budget::new(1 << 26);
        let b = bounds(&budget);
        let path = segs(&["x.sarc", "leaf.bin"]);
        let levels = nested::open(Kind::Rzpk, &mut Cursor::new(&top), len, &path, &b, "f").unwrap();
        assert_eq!(levels.len(), 2);
        assert_eq!(levels[0].wrap, Some(Wrap::Zlib));
        assert_eq!(levels[1].kind, Kind::Sarc);
        assert_eq!(levels[1].plain(), leaf);
        drop(levels);
        // a write two levels down packs the SARC again as zlib and keeps the other member
        let mut grown = leaf.clone();
        grown.extend(b"more!");
        let mut edit = Edit::default();
        edit.set(&path, grown.clone());
        let replace = nested::apply_members(
            Kind::Rzpk,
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
            .rebuild(Kind::Rzpk, &mut Cursor::new(&top), &mut out, u64::MAX)
            .unwrap();
        let after = listed(&out);
        assert_eq!(stored(&out, &after[1]), stored(&top, &m[1]), "y kept");
        let r = read_head(&out, out.len() as u64).unwrap();
        let back = nested::open_last(
            Kind::Rzpk,
            &mut Cursor::new(&out),
            out.len() as u64,
            &path,
            &b,
            "f",
        )
        .unwrap()
        .unwrap();
        assert_eq!(back.plain(), grown);
        let sarc_now = nested::open_last(
            Kind::Rzpk,
            &mut Cursor::new(&out),
            out.len() as u64,
            &segs(&["x.sarc"]),
            &b,
            "f",
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            r.entries[0].plain as usize,
            sarc_now.plain().len(),
            "plain size rewritten"
        );
    }

    #[test]
    fn rzpk_replace_and_grow_recomputes_0x0c_keeps_0x10_0x18() {
        for inline in [true, false] {
            let (a, c) = (text(400, 9), text(600, 10));
            let b = rzpk_bytes(inline, (0x1234_5678, 0x9ABC), &[("a", &a), ("c", &c)]);
            let pool = at(&b, 0x14);
            let big = text(5000, 11);
            let new = rebuilt(&b, &[("a", &zlib::compress(&big).unwrap())]).unwrap();
            assert_eq!(new[..0x0C], b[..0x0C], "magic, version, count");
            assert_eq!(at(&new, 0x0C), at(&b, 0x0C));
            let (table, entry) = layout(pool);
            assert_eq!(
                at(&new, 0x0C) as usize,
                table + 2 * entry,
                "header + pool + table"
            );
            assert_eq!(
                new[0x10..0x20],
                b[0x10..0x20],
                "0x10, pool size, 0x18, 0x1C kept"
            );
            assert_eq!(new[HEADER..table], b[HEADER..table], "pool kept");
            let r = read_head(&new, new.len() as u64).unwrap();
            assert_eq!(r.entries[0].plain as usize, big.len());
            assert_eq!(
                r.entries[0].packed as usize,
                zlib::compress(&big).unwrap().len()
            );
            assert_eq!(r.entries[1].offset, r.entries[0].packed, "back to back");
            assert_eq!(r.entries[1].range.end, new.len() as u64);
            assert_eq!((r.field_10, r.field_18), (0x1234_5678, 0x9ABC));
            // the data start is recomputed, whatever the field said: a broken one is no RZPK
            let mut odd = b.clone();
            odd[0x0C] ^= 4;
            assert_eq!(detect(&odd), None);
            // the new bytes must be one whole zlib stream
            let err = rebuilt(&b, &[("a", b"plain bytes")]).unwrap_err();
            assert!(err.to_string().contains("no whole zlib stream"), "{err}");
            let mut long = zlib::compress(&big).unwrap();
            long.push(0);
            assert!(rebuilt(&b, &[("a", &long)]).is_err());
            assert!(rebuilt(&b, &[("nothing", &[])]).is_err());
            // refused before it is built when too large
            let mut out = Vec::new();
            let big = BTreeMap::from([("a".to_string(), zlib::compress(&text(9000, 1)).unwrap())]);
            let err =
                container::rebuild_within(Kind::Rzpk, &mut Cursor::new(&b), &big, &mut out, 1500);
            assert!(err.unwrap_err().to_string().contains("larger than"));
            assert!(out.is_empty());
        }
    }

    fn segments(m: &[Member]) -> Vec<&str> {
        m.iter().map(|m| m.segment.as_str()).collect()
    }

    #[test]
    fn rzpk_shared_names_numbered_and_replaceable() {
        let (p, q) = (text(50, 1), text(70, 2));
        for inline in [true, false] {
            let dup = rzpk_bytes(inline, (0, 0), &[("same", &p), ("same", &q), ("one", &p)]);
            let m = listed(&dup);
            // a shared name is no address: those members are numbered and show their name
            assert_eq!(segments(&m), ["0", "1", "one"]);
            assert_eq!(m[0].name.as_deref(), Some("same"));
            assert_eq!(m[1].name.as_deref(), Some("same"));
            assert!(m.iter().all(|m| m.is_addressable()));
            assert_eq!(container::find(Kind::Rzpk, &m, "0"), Some(&m[0]));
            assert_eq!(container::find(Kind::Rzpk, &m, "01"), Some(&m[1]));
            assert_eq!(container::find(Kind::Rzpk, &m, "same"), None);
            assert_eq!(
                container::find(Kind::Rzpk, &m, "2"),
                None,
                "member 2 is named"
            );
            assert_eq!(container::find(Kind::Rzpk, &m, "one"), Some(&m[2]));
            let (found, _) = container::lookup(
                Kind::Rzpk,
                &mut Cursor::new(&dup),
                dup.len() as u64,
                &["1", "one"],
                "f",
            )
            .unwrap();
            assert_eq!(found, [m[1].clone(), m[2].clone()]);
            // replaced by number, every other member kept
            let new = rebuilt(&dup, &[("1", &zlib::compress(b"the second").unwrap())]).unwrap();
            let n = listed(&new);
            assert_eq!(segments(&n), ["0", "1", "one"]);
            assert_eq!(stored(&new, &n[0]), stored(&dup, &m[0]));
            assert_eq!(stored(&new, &n[2]), stored(&dup, &m[2]));
            let back = container::unwrap_member(0, n[1].stated, &stored(&new, &n[1]));
            assert_eq!(back.unwrap().unwrap().1, b"the second");
            assert_eq!(
                rebuilt(&dup, &[("01", &zlib::compress(b"the second").unwrap())]).unwrap(),
                new
            );
            // two spellings of one member, a name that is no address, a named member by number
            let x = zlib::compress(b"x").unwrap();
            assert!(rebuilt(&dup, &[("1", &x), ("001", &x)]).is_err());
            assert!(rebuilt(&dup, &[("same", &x)]).is_err());
            assert!(rebuilt(&dup, &[("2", &x)]).is_err());
            assert!(rebuilt(&dup, &[("one", &x)]).is_ok());
        }
    }

    #[test]
    fn rzpk_bad_names_numbered() {
        let p = text(40, 3);
        let names = [
            "",
            "a::b",
            "dir/x.bin",
            "123",
            "bad-utf8",
            "12a",
            "plain.bin",
        ];
        for inline in [true, false] {
            let spec: Vec<(&str, &[u8])> = names.iter().map(|n| (*n, &p[..])).collect();
            let mut b = rzpk_bytes(inline, (0, 0), &spec);
            // the fifth name made invalid UTF-8 in place
            let at = b.windows(8).position(|w| w == b"bad-utf8").unwrap();
            b[at..at + 2].copy_from_slice(&[0xFF, 0xFE]);
            let m = listed(&b);
            assert_eq!(segments(&m), ["0", "1", "2", "3", "4", "12a", "plain.bin"]);
            assert_eq!(m[0].name, None, "an empty name shows none");
            assert_eq!(m[1].name.as_deref(), Some("a::b"));
            assert_eq!(m[2].name.as_deref(), Some("dir/x.bin"));
            assert_eq!(m[3].name.as_deref(), Some("123"));
            assert!(m[4].name.as_deref().unwrap().ends_with("d-utf8"));
            assert!(m.iter().all(|m| m.is_addressable()));
            for (i, mem) in m.iter().enumerate() {
                assert_eq!(
                    container::find(Kind::Rzpk, &m, &mem.segment),
                    Some(mem),
                    "{i}"
                );
            }
            assert_eq!(
                container::find(Kind::Rzpk, &m, "123"),
                None,
                "a name of digits is no address"
            );
            // two invalid names that read alike are both numbered, never one segment
            let mut two = rzpk_bytes(inline, (0, 0), &[("xa", &p), ("ya", &p)]);
            for (n, c) in [(&b"xa"[..], 0xFF), (b"ya", 0xFE)] {
                let at = two.windows(2).position(|w| w == n).unwrap();
                two[at] = c;
            }
            assert_eq!(segments(&listed(&two)), ["0", "1"]);
        }
    }

    #[test]
    fn rzpk_numbered_address_stable_across_rebuild() {
        let (p, q) = (text(300, 4), text(500, 5));
        let b = rzpk_bytes(false, (9, 9), &[("d", &p), ("u", &q), ("d", &q), ("", &p)]);
        let before = listed(&b);
        assert_eq!(segments(&before), ["0", "u", "2", "3"]);
        let budget = Budget::new(1 << 26);
        let bo = bounds(&budget);
        let grown = text(2000, 6);
        let mut edit = Edit::default();
        edit.set(&segs(&["2"]), grown.clone());
        let len = b.len() as u64;
        let replace = nested::apply_members(
            Kind::Rzpk,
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
            .rebuild(Kind::Rzpk, &mut Cursor::new(&b), &mut out, u64::MAX)
            .unwrap();
        let after = listed(&out);
        assert_eq!(segments(&after), segments(&before), "the same addresses");
        let open = |b: &[u8], seg: &str| {
            nested::open_last(
                Kind::Rzpk,
                &mut Cursor::new(b),
                b.len() as u64,
                &segs(&[seg]),
                &bo,
                "f",
            )
            .unwrap()
            .unwrap()
            .plain()
            .to_vec()
        };
        assert_eq!(open(&out, "2"), grown);
        assert_eq!(open(&out, "0"), p);
        // written back by the same address: the file as it was
        let mut edit = Edit::default();
        edit.set(&segs(&["2"]), q.clone());
        let n = out.len() as u64;
        let replace = nested::apply_members(
            Kind::Rzpk,
            &mut Cursor::new(&out),
            n,
            &edit.members,
            1,
            &bo,
            "f",
        )
        .unwrap();
        let mut again = Vec::new();
        replace
            .rebuild(Kind::Rzpk, &mut Cursor::new(&out), &mut again, u64::MAX)
            .unwrap();
        assert_eq!(again, b);
        assert_eq!(segments(&listed(&again)), segments(&before));
    }

    #[test]
    fn rzpk_unchanged_member_keeps_bytes_after_neighbour_grows() {
        let ps: Vec<Vec<u8>> = (0..5).map(|i| text(300 + 100 * i, i as u8)).collect();
        let named: Vec<(String, &[u8])> = ps
            .iter()
            .enumerate()
            .map(|(i, p)| (format!("m{i}"), &p[..]))
            .collect();
        let spec: Vec<(&str, &[u8])> = named.iter().map(|(n, p)| (n.as_str(), *p)).collect();
        for inline in [true, false] {
            let b = rzpk_bytes(inline, (0, 0), &spec);
            let before = listed(&b);
            for (grow, shrink) in [(1, 3), (0, 4), (4, 0)] {
                let new = rebuilt(
                    &b,
                    &[
                        (spec[grow].0, &zlib::compress(&text(4000, 99)).unwrap()),
                        (spec[shrink].0, &zlib::compress(b"tiny").unwrap()),
                    ],
                )
                .unwrap();
                let after = listed(&new);
                for (i, (o, n)) in before.iter().zip(&after).enumerate() {
                    if i != grow && i != shrink {
                        assert_eq!(stored(&new, n), stored(&b, o), "member {i} kept");
                    }
                }
                let mut end = u64::from(at(&new, 0x0C));
                for n in &after {
                    assert_eq!(n.range.start, end, "no gaps");
                    end = n.range.end;
                }
                assert_eq!(end, new.len() as u64);
            }
        }
    }

    #[test]
    fn rzpk_hostile_counts() {
        let p = text(200, 3);
        for inline in [true, false] {
            let good = rzpk_bytes(inline, (0, 0), &[("a", &p), ("b", &p)]);
            let pool = at(&good, 0x14);
            let set = |off: usize, v: u32| {
                let mut b = good.clone();
                b[off..off + 4].copy_from_slice(&v.to_le_bytes());
                b
            };
            let s1 = sizes_at(pool, 1);
            let cases = [
                set(0x1C, 1),          // the zero field
                set(4, 1),             // version
                set(8, u32::MAX),      // count
                set(8, 3),             // count past the table
                set(0x0C, u32::MAX),   // data start
                set(0x14, u32::MAX),   // pool size
                set(s1 + 4, u32::MAX), // packed size past the end
                set(s1 + 4, 1),        // last member short of the end
                set(s1 + 8, 0),        // overlapping
                set(s1 + 8, u32::MAX), // offset past the end
                set(s1, 0x7FFF_FFFF),  // plain size of a sound stream: kept
            ];
            for (k, b) in cases.iter().enumerate() {
                let len = b.len() as u64;
                if k == cases.len() - 1 {
                    assert_eq!(
                        detect(b),
                        Some(Kind::Rzpk),
                        "sizes are the stream's to tell"
                    );
                    continue;
                }
                assert_eq!(detect(b), None, "case {k}");
                assert!(container::list(Kind::Rzpk, &mut Cursor::new(b), len).is_err());
                let mut out = Vec::new();
                let none = BTreeMap::new();
                assert!(
                    container::rebuild(Kind::Rzpk, &mut Cursor::new(b), &none, &mut out).is_err()
                );
            }
            // an empty member stating a plain size is refused
            let e = rzpk_bytes(inline, (0, 0), &[("a", &p), ("e", &[])]);
            let mut bad = e.clone();
            let s = sizes_at(at(&e, 0x14), 1);
            bad[s..s + 4].copy_from_slice(&5u32.to_le_bytes());
            assert_eq!(detect(&bad), None);
        }
        // a pool name with no NUL in the pool
        let b = rzpk_bytes(false, (0, 0), &[("abc", &p)]);
        let mut bad = b.clone();
        let pool = at(&b, 0x14) as usize;
        for c in &mut bad[HEADER..HEADER + pool] {
            *c = b'x';
        }
        assert_eq!(detect(&bad), None);
        let mut far = b.clone();
        far[HEADER + pool..HEADER + pool + 4].copy_from_slice(&(pool as u32).to_le_bytes());
        assert_eq!(detect(&far), None, "name offset past the pool");
    }

    #[test]
    fn rzpk_every_prefix() {
        let (a, c) = (text(300, 1), text(500, 2));
        for inline in [true, false] {
            let b = rzpk_bytes(inline, (0, 0), &[("a", &a), ("e", &[]), ("c", &c)]);
            for cut in 0..b.len() {
                let part = &b[..cut];
                let n = cut as u64;
                assert_eq!(container::detect(part, n), None, "{cut}");
                assert!(
                    container::list(Kind::Rzpk, &mut Cursor::new(part), n).is_err(),
                    "{cut}"
                );
                let mut out = Vec::new();
                let none = BTreeMap::new();
                assert!(
                    container::rebuild(Kind::Rzpk, &mut Cursor::new(part), &none, &mut out)
                        .is_err(),
                    "{cut}"
                );
                // a head of the whole file that holds its table detects it
                let whole = b.len() as u64;
                let want = (cut >= at(&b, 0x0C) as usize).then_some(Kind::Rzpk);
                assert_eq!(container::detect(part, whole), want, "{cut}");
            }
        }
    }

    #[test]
    fn rzpk_inline_name_over_0x20_refused() {
        let p = text(10, 1);
        let long = "n".repeat(INLINE_NAME + 1);
        let err = build(true, (0, 0), &[(&long, &p)]).unwrap_err();
        assert!(err.to_string().contains("longer than 0x20"), "{err}");
        // the pool layout takes it, and an inline name of exactly 0x20 bytes fits
        assert!(build(false, (0, 0), &[(&long, &p)]).is_ok());
        assert!(build(true, (0, 0), &[(&long[1..], &p)]).is_ok());
        assert!(build(false, (0, 0), &[("a\0b", &p)]).is_err());
        assert_eq!(NOTE, "field 0x10 kept, not checked");
    }
}
