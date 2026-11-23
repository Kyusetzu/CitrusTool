//! SARC (`.sarc`, and `.szs` once its Yaz0 is undone): Nintendo's archive of named files.
//!
//! A 0x14-byte header (magic, header size, byte-order mark, file size, data offset, version) in
//! the byte order its mark gives; then SFAT (header size, node count, hash multiplier) with one
//! 16-byte node per file sorted by name hash (hash, attributes, data start and end relative to
//! the data offset); then SFNT with the names, each on a 4-byte step. A node whose attributes
//! carry bit 24 has a name at the SFNT offset in their low 16 bits times 4; one without has only
//! its hash, and its segment is `#` and the hash as 8 lowercase hex digits.
//!
//! A rebuild keeps the SFAT order and the data's order, gaps and padding. A member that grows
//! past the next one moves everything after it by a multiple of 0x80, so every member keeps its
//! alignment (up to 0x80); a new member is placed at the end on 0x80 and its node at its hash's
//! sorted place.

use std::collections::BTreeMap;
use std::ops::Range;

use crate::ArchiveError;
use crate::container::no_member;

const WHAT: &str = "SARC";

/// The fixed header's length.
pub const HEADER: usize = 0x14;
const NODE: usize = 16;
/// The attribute bit that says a node has a name.
const NAMED: u32 = 0x0100_0000;
/// The hash multiplier Nintendo's tools write.
pub const MULTIPLIER: u32 = 0x65;
/// The most first bytes [`read_head`] needs: a header of 0xFFFF bytes, 0xFFFF nodes and names
/// whose 16-bit offsets reach 0x3FFFC, with room for the last name.
pub const MAX_HEAD: usize = 4 << 20;
/// The alignment a moved or new member gets: the largest any SARC member needs here.
const STEP: u64 = 0x80;

/// The byte order a SARC's mark gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Little,
    Big,
}

/// One SFAT node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub hash: u32,
    pub attr: u32,
    /// Its data, relative to the data offset.
    pub start: u32,
    pub end: u32,
    /// Its name's bytes, when it has one.
    pub name: Option<Vec<u8>>,
}

/// A SARC's header and nodes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sarc {
    pub order: Order,
    pub data_offset: usize,
    pub multiplier: u32,
    pub nodes: Vec<Node>,
}

impl Order {
    /// The order the byte-order mark at 6 in `head` gives.
    fn of(head: &[u8]) -> Option<Order> {
        match head.get(6..8)? {
            [0xFF, 0xFE] => Some(Order::Little),
            [0xFE, 0xFF] => Some(Order::Big),
            _ => None,
        }
    }

    fn u16(self, b: &[u8], at: usize) -> Option<u16> {
        let x: [u8; 2] = b.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(match self {
            Order::Little => u16::from_le_bytes(x),
            Order::Big => u16::from_be_bytes(x),
        })
    }

    fn u32(self, b: &[u8], at: usize) -> Option<u32> {
        let x: [u8; 4] = b.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(match self {
            Order::Little => u32::from_le_bytes(x),
            Order::Big => u32::from_be_bytes(x),
        })
    }

    fn bytes16(self, v: u16) -> [u8; 2] {
        match self {
            Order::Little => v.to_le_bytes(),
            Order::Big => v.to_be_bytes(),
        }
    }

    fn bytes32(self, v: u32) -> [u8; 4] {
        match self {
            Order::Little => v.to_le_bytes(),
            Order::Big => v.to_be_bytes(),
        }
    }
}

/// Whether `head` starts as a SARC: the magic, a byte-order mark and the SFAT where the header
/// size says. A `SARC` look-alike without them is none.
pub fn is_sarc(head: &[u8]) -> bool {
    (|| {
        let order = Order::of(head)?;
        let sfat = usize::from(order.u16(head, 4)?);
        Some(head.starts_with(b"SARC") && head.get(sfat..sfat + 4)? == b"SFAT")
    })()
    .unwrap_or(false)
}

/// How many first bytes of a SARC [`read_head`] needs (up to its data offset), from the first
/// [`HEADER`] bytes of it; `None` when they are no SARC header.
pub fn head_len(head: &[u8]) -> Option<usize> {
    if !head.starts_with(b"SARC") {
        return None;
    }
    usize::try_from(Order::of(head)?.u32(head, 0xC)?).ok()
}

/// The name hash of `name`: each byte (as a signed char) added to the hash times `multiplier`.
pub fn hash(name: &[u8], multiplier: u32) -> u32 {
    name.iter().fold(0u32, |h, &c| {
        h.wrapping_mul(multiplier).wrapping_add(c as i8 as u32)
    })
}

/// The segment of a node with no name: `#` and its hash as 8 lowercase hex digits.
pub fn hash_segment(hash: u32) -> String {
    format!("#{hash:08x}")
}

/// The hash a `#` segment names, in any case.
fn segment_hash(segment: &str) -> Option<u32> {
    let hex = segment.strip_prefix('#')?;
    if hex.len() != 8 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

impl Node {
    /// How an address names it: its name, or `#` and its hash when it has none (or one that is
    /// not UTF-8).
    pub fn segment(&self) -> String {
        match self.name.as_deref().map(std::str::from_utf8) {
            Some(Ok(name)) => name.to_string(),
            _ => hash_segment(self.hash),
        }
    }

    /// Its name as a member gives it: only a UTF-8 name, so a named member's name is its
    /// segment (a name that is not UTF-8 is addressed by its `#` hash and shown as nameless).
    pub fn shown_name(&self) -> Option<String> {
        let name = std::str::from_utf8(self.name.as_deref()?).ok()?;
        Some(name.to_string())
    }
}

impl Sarc {
    /// The absolute range of `n`'s data.
    pub fn range(&self, n: &Node) -> Range<u64> {
        let base = self.data_offset as u64;
        base + u64::from(n.start)..base + u64::from(n.end)
    }

    /// The node `segment` names ([`named_by`]); a segment naming more than one is an error.
    pub fn find(&self, segment: &str) -> Result<Option<usize>, ArchiveError> {
        let segments: Vec<String> = self.nodes.iter().map(Node::segment).collect();
        match named_by(&segments, segment)[..] {
            [] => Ok(None),
            [i] => Ok(Some(i)),
            ref many => Err(ambiguous(segment, many.len())),
        }
    }
}

/// The places in `segments` that `segment` names: those spelled exactly so, else those whose
/// `#` hash it gives in any case. Two nameless nodes with one hash (or a name that is not UTF-8
/// and a nameless node with its hash) share a segment; neither is then guessed.
pub fn named_by<S: AsRef<str>>(segments: &[S], segment: &str) -> Vec<usize> {
    let hits = |want: &str| -> Vec<usize> {
        (segments.iter().enumerate())
            .filter(|(_, s)| s.as_ref() == want)
            .map(|(i, _)| i)
            .collect()
    };
    let exact = hits(segment);
    if !exact.is_empty() {
        return exact;
    }
    segment_hash(segment).map_or_else(Vec::new, |h| hits(&hash_segment(h)))
}

/// The error for a segment that names `n` members.
pub(crate) fn ambiguous(segment: &str, n: usize) -> ArchiveError {
    ArchiveError::format(
        WHAT,
        format!("{segment} names more than one member ({n}); none of them is taken"),
    )
}

/// The SARC in `b`.
pub fn read(b: &[u8]) -> Result<Sarc, ArchiveError> {
    read_head(b, b.len())
}

/// Where the parts of a SARC sit, besides what [`Sarc`] keeps.
struct Layout {
    /// The SFAT's first node.
    nodes_at: usize,
    /// The SFNT header.
    sfnt: usize,
    /// The first name.
    names_at: usize,
    /// After the last name, on a 4-byte step.
    names_end: usize,
}

/// The SARC whose first bytes are `head` (up to its data offset, [`head_len`], or at least
/// [`MAX_HEAD`] of them) and whose length is `len`. Every count, offset and range is checked
/// against them.
pub fn read_head(head: &[u8], len: usize) -> Result<Sarc, ArchiveError> {
    read_layout(head, len).map(|(s, _)| s)
}

fn read_layout(head: &[u8], len: usize) -> Result<(Sarc, Layout), ArchiveError> {
    let bad = |why: &str| ArchiveError::format(WHAT, why);
    let early = || bad("the header ends early");
    if !is_sarc(head) {
        return Err(bad("no SARC header with a byte-order mark and an SFAT"));
    }
    let order = Order::of(head).ok_or_else(early)?;
    let u16_at = |at| order.u16(head, at).map(usize::from).ok_or_else(early);
    let u32_at = |at| order.u32(head, at).ok_or_else(early);
    let data_offset = u32_at(0xC)? as usize;
    if data_offset > len {
        return Err(bad("a data offset past the end"));
    }
    // the tables end at the data, or at what the caller read of a head larger than MAX_HEAD
    let tables = data_offset.min(head.len());
    if tables < data_offset && head.len() < MAX_HEAD {
        return Err(early());
    }
    let sfat = u16_at(4)?;
    let count = u16_at(sfat + 6)?;
    let multiplier = u32_at(sfat + 8)?;
    let nodes_at = sfat + u16_at(sfat + 4)?;
    let sfnt = nodes_at + NODE * count;
    if sfnt + 8 > tables {
        return Err(bad("a node count that does not fit"));
    }
    if head.get(sfnt..sfnt + 4) != Some(b"SFNT".as_slice()) {
        return Err(bad("no SFNT after the nodes"));
    }
    let names_at = sfnt + u16_at(sfnt + 4)?;
    if names_at > tables {
        return Err(bad("names past the data offset"));
    }
    let mut names_end = names_at;
    // the name bytes all nodes may copy together: no more than the names hold, so nodes sharing
    // one long name cannot make the reader copy or scan it again and again; a SARC whose nodes
    // share a name offset is refused for the same reason (none of the samples has one)
    let mut left = tables - names_at;
    let mut nodes = Vec::with_capacity(count);
    for i in 0..count {
        let at = nodes_at + NODE * i;
        let (hash, attr) = (u32_at(at)?, u32_at(at + 4)?);
        let (start, end) = (u32_at(at + 8)?, u32_at(at + 12)?);
        if start > end || data_offset as u64 + u64::from(end) > len as u64 {
            return Err(bad("a member runs past the end"));
        }
        let name = if attr & NAMED != 0 {
            let from = names_at + (attr & 0xFFFF) as usize * 4;
            let names = head
                .get(from..tables)
                .ok_or_else(|| bad("a name past the names"))?;
            let names = &names[..names.len().min(left)];
            let n = names
                .iter()
                .position(|&c| c == 0)
                .ok_or_else(|| bad("a name without its end, or names read more than once"))?;
            left -= n + 1;
            names_end = names_end.max((from + n + 1).next_multiple_of(4));
            Some(names[..n].to_vec())
        } else {
            None
        };
        nodes.push(Node {
            hash,
            attr,
            start,
            end,
            name,
        });
    }
    let sarc = Sarc {
        order,
        data_offset,
        multiplier,
        nodes,
    };
    let layout = Layout {
        nodes_at,
        sfnt,
        names_at,
        names_end: names_end.min(data_offset),
    };
    Ok((sarc, layout))
}

/// Where a member's new bytes come from.
enum Source<'a> {
    Kept(usize),
    New(&'a [u8]),
}

/// The SARC in `b` with the members `replace` names (by segment) swapped in and the members in
/// `added` (by name) added, by the rules in the module notes. A segment naming no member, or an
/// added name that is empty, starts with `#`, holds a NUL or names a member already there, is
/// an error.
pub fn rebuild(
    b: &[u8],
    replace: &BTreeMap<String, Vec<u8>>,
    added: &BTreeMap<String, Vec<u8>>,
) -> Result<Vec<u8>, ArchiveError> {
    let (s, at) = read_layout(b, b.len())?;
    let order = s.order;
    let mut new: Vec<Option<&[u8]>> = vec![None; s.nodes.len()];
    for (segment, bytes) in replace {
        let i = s.find(segment)?.ok_or_else(|| no_member(segment))?;
        new[i] = Some(bytes);
    }

    // the head: kept as it is, or with the new nodes and names
    let mut nodes: Vec<(Node, Source)> = (s.nodes.iter().cloned().enumerate())
        .map(|(i, n)| (n, Source::Kept(i)))
        .collect();
    let mut out = b[..s.data_offset].to_vec();
    let mut data_offset = s.data_offset;
    if !added.is_empty() {
        let mut names = b[at.names_at..at.names_end].to_vec();
        for (name, bytes) in added {
            // `::` would split an address, `#` reads as a hash
            let taken = !named_by(&s.nodes.iter().map(Node::segment).collect::<Vec<_>>(), name)
                .is_empty()
                || name.starts_with('#')
                || name.contains(crate::address::JOIN);
            if name.is_empty() || name.contains('\0') || taken {
                return Err(ArchiveError::format(
                    WHAT,
                    format!("{name:?} cannot be added as a new member"),
                ));
            }
            let offset = u32::try_from(names.len() / 4)
                .ok()
                .filter(|&o| o <= 0xFFFF)
                .ok_or_else(|| ArchiveError::format(WHAT, "too many names"))?;
            names.extend(name.as_bytes());
            names.push(0);
            names.resize(names.len().next_multiple_of(4), 0);
            let h = hash(name.as_bytes(), s.multiplier);
            let node = Node {
                hash: h,
                attr: NAMED | offset,
                start: 0,
                end: 0,
                name: Some(name.as_bytes().to_vec()),
            };
            let place = nodes.partition_point(|(n, _)| n.hash <= h);
            nodes.insert(place, (node, Source::New(bytes)));
        }
        let count = u16::try_from(nodes.len())
            .map_err(|_| ArchiveError::format(WHAT, "more than 65535 members"))?;
        let mut head = b[..at.nodes_at].to_vec();
        let sfat = usize::from(order.u16(b, 4).unwrap_or_default());
        head[sfat + 6..sfat + 8].copy_from_slice(&order.bytes16(count));
        head.resize(at.nodes_at + NODE * nodes.len(), 0);
        head.extend(&b[at.sfnt..at.names_at]);
        head.extend(names);
        if head.len() > data_offset {
            data_offset += (head.len() - data_offset).next_multiple_of(STEP as usize);
        }
        head.resize(data_offset, 0);
        out = head;
    }

    // the data in its order: gaps kept, a member pushed past the next moves the rest by 0x80s
    let mut shift = (data_offset - s.data_offset) as u64;
    let mut order_of: Vec<usize> = (0..s.nodes.len()).collect();
    order_of.sort_by_key(|&i| (s.nodes[i].start, s.nodes[i].end, i));
    let mut placed = vec![(0u64, 0u64); s.nodes.len()];
    let mut prev_end = s.data_offset as u64;
    let gap = |out: &mut Vec<u8>, from: u64, to: u64, until: u64| {
        // fill `out` up to `until` with the tail of the original gap `from..to`, zeros before it
        let want = until - out.len() as u64;
        let had = to - from;
        if want > had {
            out.resize(out.len() + (want - had) as usize, 0);
            out.extend(&b[from as usize..to as usize]);
        } else {
            out.extend(&b[(to - want) as usize..to as usize]);
        }
    };
    for &i in &order_of {
        let r = s.range(&s.nodes[i]);
        if r.start < prev_end {
            return Err(ArchiveError::format(
                WHAT,
                "members overlap; it cannot be rebuilt",
            ));
        }
        let mut start = r.start + shift;
        if out.len() as u64 > start {
            let extra = (out.len() as u64 - start).next_multiple_of(STEP);
            shift += extra;
            start += extra;
        }
        gap(&mut out, prev_end, r.start, start);
        match new[i] {
            Some(bytes) => out.extend(bytes),
            None => out.extend(&b[r.start as usize..r.end as usize]),
        }
        placed[i] = (start, out.len() as u64);
        prev_end = r.end;
    }
    out.extend(&b[prev_end as usize..]);

    // the new members at the end, on 0x80
    let mut fresh = Vec::new();
    for (_, src) in &nodes {
        if let Source::New(bytes) = src {
            out.resize((out.len() as u64).next_multiple_of(STEP) as usize, 0);
            let start = out.len() as u64;
            out.extend(*bytes);
            fresh.push((start, out.len() as u64));
        }
    }

    // the node table and the header
    let too_large = || ArchiveError::format(WHAT, "the SARC would be larger than 4 GiB");
    let rel = |v: u64| u32::try_from(v - data_offset as u64).map_err(|_| too_large());
    let mut fresh = fresh.into_iter();
    for (k, (node, src)) in nodes.iter().enumerate() {
        let (start, end) = match src {
            Source::Kept(i) => placed[*i],
            Source::New(_) => fresh.next().unwrap_or_default(),
        };
        let at = at.nodes_at + NODE * k;
        out[at..at + 4].copy_from_slice(&order.bytes32(node.hash));
        out[at + 4..at + 8].copy_from_slice(&order.bytes32(node.attr));
        out[at + 8..at + 12].copy_from_slice(&order.bytes32(rel(start)?));
        out[at + 12..at + 16].copy_from_slice(&order.bytes32(rel(end)?));
    }
    let old_size = i64::from(order.u32(b, 8).unwrap_or_default());
    let size =
        u32::try_from(old_size + out.len() as i64 - b.len() as i64).map_err(|_| too_large())?;
    out[8..12].copy_from_slice(&order.bytes32(size));
    let offset = u32::try_from(data_offset).map_err(|_| too_large())?;
    out[0xC..0x10].copy_from_slice(&order.bytes32(offset));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::container::{self, Kind, Member};
    use crate::nested::{self, Bounds, Budget, Edit};
    use crate::testing::{darc_bytes, sarc_bytes};
    use crate::wrap::{self, Wrap};
    use std::io::Cursor;

    const FILES: [(&str, &[u8]); 3] = [
        ("a.bin", b"alpha"),
        ("timg/b.bflim", b"bravo bravo"),
        ("c", b""),
    ];

    fn listed(b: &[u8]) -> Vec<Member> {
        container::list(Kind::Sarc, &mut Cursor::new(b), b.len() as u64).unwrap()
    }

    fn bytes_of(b: &[u8], segment: &str) -> Vec<u8> {
        let members = listed(b);
        let m = container::find(Kind::Sarc, &members, segment).unwrap();
        container::read(Kind::Sarc, &mut Cursor::new(b), m).unwrap()
    }

    fn replaced(replace: &[(&str, &[u8])]) -> BTreeMap<String, Vec<u8>> {
        replace
            .iter()
            .map(|(s, v)| (s.to_string(), v.to_vec()))
            .collect()
    }

    fn rebuilt(b: &[u8], replace: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        container::rebuild(
            Kind::Sarc,
            &mut Cursor::new(b),
            &replaced(replace),
            &mut out,
        )
        .unwrap();
        out
    }

    fn u32_le(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn sarc_round_trip_both_orders() {
        for big in [false, true] {
            let b = sarc_bytes(big, 0x80, &FILES);
            assert_eq!(container::detect(&b, b.len() as u64), Some(Kind::Sarc));
            assert_eq!(listed(&b).len(), 3);
            for (name, data) in FILES {
                assert_eq!(bytes_of(&b, name), data, "{name}");
            }
            assert_eq!(rebuilt(&b, &[]), b, "unchanged");
            assert_eq!(rebuilt(&b, &[("a.bin", b"alpha")]), b, "the same bytes");
            let s = read(&b).unwrap();
            assert_eq!(s.order, if big { Order::Big } else { Order::Little });
            assert_eq!(s.multiplier, MULTIPLIER);
            assert!(s.nodes.windows(2).all(|w| w[0].hash <= w[1].hash));
            for n in &s.nodes {
                assert_eq!(n.hash, hash(n.name.as_deref().unwrap(), MULTIPLIER));
            }
        }
    }

    #[test]
    fn sarc_names_with_folders() {
        let b = sarc_bytes(
            false,
            4,
            &[("blyt/top.bflyt", b"lyt"), ("timg/sub/a.bflim", b"img")],
        );
        let members = listed(&b);
        let mut segments: Vec<&str> = members.iter().map(|m| m.segment.as_str()).collect();
        segments.sort();
        assert_eq!(segments, ["blyt/top.bflyt", "timg/sub/a.bflim"]);
        for m in &members {
            assert!(m.is_addressable());
            assert_eq!(m.name.as_deref(), Some(m.segment.as_str()));
        }
        assert_eq!(bytes_of(&b, "timg/sub/a.bflim"), b"img");
    }

    #[test]
    fn sarc_nameless_entries_by_hash() {
        let b = sarc_bytes(true, 4, &[("#hidden", b"one"), ("shown", b"two")]);
        let members = listed(&b);
        let h = hash(b"hidden", MULTIPLIER);
        let segment = format!("#{h:08x}");
        let nameless = members.iter().find(|m| m.name.is_none()).unwrap();
        assert_eq!(nameless.segment, segment);
        assert!(nameless.is_addressable());
        assert_eq!(bytes_of(&b, &segment), b"one");
        assert_eq!(bytes_of(&b, &format!("#{h:08X}")), b"one", "any case");
        let missing = format!("#{:08x}", h ^ 1);
        assert_eq!(container::find(Kind::Sarc, &members, &missing), None);
        let new = rebuilt(&b, &[(&segment, b"ONE")]);
        assert_eq!(bytes_of(&new, &segment), b"ONE");
        assert_eq!(bytes_of(&new, "shown"), b"two");
    }

    #[test]
    fn sarc_replace_keeps_others() {
        for big in [false, true] {
            let b = sarc_bytes(big, 0x80, &FILES);
            let before = listed(&b);
            let a = before.iter().find(|m| m.segment == "a.bin").unwrap();
            // the same size: only its bytes differ
            let new = rebuilt(&b, &[("a.bin", b"ALPHA")]);
            assert_eq!(new.len(), b.len());
            for (i, (x, y)) in b.iter().zip(&new).enumerate() {
                assert!(x == y || a.range.contains(&(i as u64)), "byte {i}");
            }
            // shrunk: every other member keeps its place and bytes
            let new = rebuilt(&b, &[("a.bin", b"al")]);
            assert_eq!(bytes_of(&new, "a.bin"), b"al");
            for m in listed(&new).iter().filter(|m| m.segment != "a.bin") {
                let old = before.iter().find(|o| o.segment == m.segment).unwrap();
                assert_eq!(m.range, old.range);
                assert_eq!(bytes_of(&new, &m.segment), bytes_of(&b, &m.segment));
            }
            let mut out = Vec::new();
            let bad = replaced(&[("nope", b"x")]);
            assert!(container::rebuild(Kind::Sarc, &mut Cursor::new(&b), &bad, &mut out).is_err());
        }
    }

    #[test]
    fn sarc_grow_keeps_alignment() {
        for (big, align) in [(false, 0x80u64), (true, 4), (false, 0x20)] {
            let b = sarc_bytes(big, align as usize, &FILES);
            let before = listed(&b);
            let first = before.iter().min_by_key(|m| m.range.start).unwrap();
            let grown = vec![7u8; 0x123];
            let new = rebuilt(&b, &[(&first.segment, &grown)]);
            for m in listed(&new) {
                assert_eq!(m.range.start % align, 0, "{} on {align:#x}", m.segment);
                let want = if m.segment == first.segment {
                    grown.clone()
                } else {
                    bytes_of(&b, &m.segment)
                };
                assert_eq!(bytes_of(&new, &m.segment), want);
            }
            let size = if big {
                u32::from_be_bytes(new[8..12].try_into().unwrap())
            } else {
                u32_le(&new, 8)
            };
            assert_eq!(size as usize, new.len(), "the file size field");
        }
    }

    #[test]
    fn sarc_new_member_sorted_by_hash() {
        let b = sarc_bytes(false, 0x80, &FILES);
        let added = replaced(&[("new/file.bin", b"fresh"), ("0", b"zero")]);
        let new = rebuild(&b, &BTreeMap::new(), &added).unwrap();
        let s = read(&new).unwrap();
        assert_eq!(s.nodes.len(), 5);
        assert!(s.nodes.windows(2).all(|w| w[0].hash <= w[1].hash));
        for n in &s.nodes {
            assert_eq!(n.hash, hash(n.name.as_deref().unwrap(), MULTIPLIER));
        }
        for m in listed(&new) {
            let want = match m.segment.as_str() {
                "new/file.bin" => b"fresh".to_vec(),
                "0" => b"zero".to_vec(),
                other => bytes_of(&b, other),
            };
            assert_eq!(bytes_of(&new, &m.segment), want, "{}", m.segment);
            if matches!(m.segment.as_str(), "new/file.bin" | "0") {
                assert_eq!(m.range.start % 0x80, 0);
            }
        }
        let none = BTreeMap::new();
        for name in ["a.bin", "#12345678", "", "a::b"] {
            let added = replaced(&[(name, b"x")]);
            assert!(rebuild(&b, &none, &added).is_err(), "{name:?}");
        }
    }

    #[test]
    fn the_hash_adds_signed_bytes() {
        assert_eq!(hash(&[0x80], MULTIPLIER), 0xFFFF_FF80);
        assert_eq!(hash(b"a\xff", MULTIPLIER), 0x2644);
        assert_eq!(hash(b"", MULTIPLIER), 0);
    }

    #[test]
    fn duplicate_segments_are_refused_not_guessed() {
        let b = sarc_bytes(false, 4, &[("#x", b"one"), ("#x", b"two"), ("y", b"three")]);
        let members = listed(&b);
        let segment = hash_segment(hash(b"x", MULTIPLIER));
        assert_eq!(members.iter().filter(|m| m.segment == segment).count(), 2);
        assert_eq!(container::find(Kind::Sarc, &members, &segment), None);
        let err = container::lookup(
            Kind::Sarc,
            &mut Cursor::new(&b),
            b.len() as u64,
            &[&segment],
            "x",
        )
        .unwrap_err();
        assert!(err.to_string().contains("more than one"), "{err}");
        let mut out = Vec::new();
        let replace = replaced(&[(&segment, b"new")]);
        assert!(container::rebuild(Kind::Sarc, &mut Cursor::new(&b), &replace, &mut out).is_err());
        assert_eq!(bytes_of(&b, "y"), b"three", "the others stay reachable");
    }

    #[test]
    fn a_name_not_utf8_has_no_name_and_its_hash_as_segment() {
        let mut b = sarc_bytes(false, 4, &[("ab", b"one")]);
        let at = b.windows(3).position(|w| w == b"ab\0").unwrap();
        b[at] = 0xFF;
        let m = &listed(&b)[0];
        assert_eq!(m.name, None);
        assert_eq!(m.segment, hash_segment(hash(b"ab", MULTIPLIER)));
    }

    #[test]
    fn many_nodes_on_one_long_name_are_refused() {
        // 0xFFFF nodes all naming one NUL-free run of 4000 bytes
        let count = 0xFFFFusize;
        let mut b = b"SARC\x14\x00\xff\xfe".to_vec();
        let names = 4000;
        let data = 0x14 + 0xC + 16 * count + 8 + names + 4;
        b.extend((data as u32).to_le_bytes());
        b.extend((data as u32).to_le_bytes());
        b.extend([0, 1, 0, 0]);
        b.extend(b"SFAT\x0c\x00");
        b.extend((count as u16).to_le_bytes());
        b.extend(0x65u32.to_le_bytes());
        for _ in 0..count {
            b.extend([0; 4]);
            b.extend(0x0100_0000u32.to_le_bytes());
            b.extend([0; 8]);
        }
        b.extend(b"SFNT\x08\x00\x00\x00");
        b.extend(vec![b'n'; names]);
        b.extend([0; 4]);
        let t = std::time::Instant::now();
        assert!(read(&b).is_err());
        assert!(t.elapsed().as_secs() < 2, "bounded work");
    }

    #[test]
    fn sarc_lookalike_without_sfat_is_none() {
        let good = sarc_bytes(false, 4, &FILES);
        assert!(is_sarc(&good));
        let mut no_sfat = good.clone();
        no_sfat[0x14..0x18].copy_from_slice(b"SFAX");
        let mut no_bom = good.clone();
        no_bom[6..8].copy_from_slice(&[0, 0]);
        for b in [&no_sfat, &no_bom, &b"SARC".to_vec(), &good[..0x16].to_vec()] {
            assert!(!is_sarc(b));
            assert_eq!(container::detect(b, b.len() as u64), None);
            assert!(container::list(Kind::Sarc, &mut Cursor::new(b), b.len() as u64).is_err());
        }
    }

    #[test]
    fn sarc_every_prefix_and_hostile_fields() {
        let b = sarc_bytes(true, 0x10, &FILES);
        for cut in 0..b.len() {
            let part = &b[..cut];
            let _ = container::detect(part, cut as u64);
            if let Ok(m) = container::list(Kind::Sarc, &mut Cursor::new(part), cut as u64) {
                assert!(m.iter().all(|m| m.range.end <= cut as u64), "cut {cut}");
            }
            let _ = rebuild(part, &BTreeMap::new(), &BTreeMap::new());
        }
        let good = sarc_bytes(false, 4, &FILES);
        let hostile = |at: usize, v: &[u8]| {
            let mut h = good.clone();
            h[at..at + v.len()].copy_from_slice(v);
            h
        };
        for h in [
            hostile(0x1A, &[0xFF, 0xFF]),             // a node count past the data
            hostile(0x0C, &[0xFF, 0xFF, 0xFF, 0x7F]), // a data offset past the end
            hostile(0x20 + 12, &[0xFF, 0xFF, 0, 0]),  // a data end past the end
            hostile(0x20 + 8, &[0xFF, 0xFF, 0, 0]),   // a start after the end
            hostile(0x20 + 4, &[0xFF, 0x3F, 0, 1]),   // a name past the names
        ] {
            assert!(read(&h).is_err());
        }
    }

    #[test]
    fn szs_opens_as_sarc() {
        let sarc = sarc_bytes(false, 0x80, &FILES);
        let mut szs = wrap::pack(Wrap::Yaz0, sarc.clone());
        szs[8..16].copy_from_slice(&[0, 0, 0, 0x80, 0, 0, 0, 0]);
        assert_eq!(wrap::detect(&szs), Some(Wrap::Yaz0));
        let (w, plain) = wrap::unwrap(&szs).unwrap();
        assert_eq!((w, &plain), (Some(Wrap::Yaz0), &sarc));
        assert_eq!(
            container::detect(&plain, plain.len() as u64),
            Some(Kind::Sarc)
        );

        let darc = darc_bytes(&[("ui.szs", szs)]);
        let budget = Budget::new(1 << 30);
        let b = Bounds {
            max: 1 << 26,
            budget: &budget,
            progress: &wrap::no_progress,
        };
        let path = ["ui.szs".to_string(), "timg/b.bflim".to_string()];
        let n = darc.len() as u64;
        let levels = nested::open(Kind::Darc, &mut Cursor::new(&darc), n, &path, &b, "x").unwrap();
        assert_eq!(levels[0].wrap, Some(Wrap::Yaz0));
        assert_eq!(levels[1].plain(), b"bravo bravo");
        drop(levels);

        let mut edit = Edit::default();
        edit.set(&path, b"changed".to_vec());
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
        container::rebuild(Kind::Darc, &mut Cursor::new(&darc), &replace, &mut new).unwrap();
        let n = new.len() as u64;
        let levels = nested::open(Kind::Darc, &mut Cursor::new(&new), n, &path, &b, "x").unwrap();
        assert_eq!(levels[0].wrap, Some(Wrap::Yaz0));
        assert_eq!(levels[1].plain(), b"changed");
        assert_eq!(
            &levels[0].stored[8..16],
            &[0, 0, 0, 0x80, 0, 0, 0, 0],
            "header kept"
        );
    }
}
