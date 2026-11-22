//! Game Freak's small packs inside GARC entries: two ASCII capitals, a u16 member count and
//! count + 1 u32 offsets (ascending, the last one the length of the pack).
//!
//! Measured on real files: the members start on a common alignment (4, or 0x80 with zeros
//! between the table and the first member); the first member starts at the end of the table
//! rounded up to that alignment, and each member's range runs to the next offset, so it carries
//! its own zero padding.

use std::collections::BTreeMap;
use std::ops::Range;

/// A pack's magic and the byte range of each member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pack {
    pub magic: [u8; 2],
    /// Each member's bytes, up to the next member: a member carries its trailing padding (zeros
    /// to the pack's alignment), since the pack does not store its true length.
    pub members: Vec<Range<usize>>,
}

/// The largest alignment a pack is checked for (real packs use 4 and 0x80).
const MOST: usize = 0x1000;

fn u32_at(b: &[u8], at: usize) -> usize {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) as usize
}

/// The alignment all member starts share (a power of two up to `MOST`).
fn alignment(members: &[Range<usize>]) -> usize {
    let mut a = MOST;
    while a > 1 && members.iter().any(|m| m.start % a != 0) {
        a /= 2;
    }
    a
}

fn table_end(count: usize) -> usize {
    4 + 4 * (count + 1)
}

/// How many first bytes of a pack [`pack_head`] needs (its offset table), from its first four;
/// `None` when they are no pack's start.
pub fn head_len(head: &[u8]) -> Option<usize> {
    let b = head.get(..4)?;
    if !b[..2].iter().all(u8::is_ascii_uppercase) {
        return None;
    }
    Some(table_end(usize::from(u16::from_le_bytes([b[2], b[3]]))))
}

/// `b` read as a pack, or `None` when it is not one (anything not fitting the layout exactly).
pub fn pack(b: &[u8]) -> Option<Pack> {
    pack_head(b, b.len())
}

/// The pack whose first bytes are `head` and whose whole length is `len`, or `None` when it is
/// not one: [`pack`] for a file only partly read (or partly unpacked). `head` must hold the
/// offset table; nothing after it is looked at.
pub fn pack_head(head: &[u8], len: usize) -> Option<Pack> {
    let b = head;
    let magic = [*b.first()?, *b.get(1)?];
    if !magic.iter().all(u8::is_ascii_uppercase) || b.len() < 4 || len < b.len() {
        return None;
    }
    let count = usize::from(u16::from_le_bytes([b[2], b[3]]));
    let end = table_end(count);
    if count == 0 || end > b.len() {
        return None;
    }
    let offsets: Vec<usize> = (0..=count).map(|i| u32_at(b, 4 + 4 * i)).collect();
    if offsets.windows(2).any(|w| w[0] > w[1]) || offsets[count] != len {
        return None;
    }
    let members: Vec<Range<usize>> = offsets.windows(2).map(|w| w[0]..w[1]).collect();
    let a = alignment(&members);
    if a < 4 || offsets[0] != end.div_ceil(a) * a {
        return None;
    }
    Some(Pack { magic, members })
}

/// The length [`rebuild_pack`] gives for the pack read as `p` with the members in `replace` (by
/// index) at these lengths: a size check before anything is built, which never overflows.
pub fn rebuilt_len(p: &Pack, replace: &BTreeMap<usize, u64>) -> u64 {
    let Some(end) = p.members.last().map(|m| m.end) else {
        return 0;
    };
    let a = alignment(&p.members) as u64;
    let last = p.members.len() - 1;
    let pad_last = end as u64 % a == 0;
    let first = p.members.first().map_or(0, |m| m.start) as u64;
    p.members.iter().enumerate().fold(first, |at, (i, m)| {
        let len = match replace.get(&i) {
            Some(&n) if i != last || pad_last => n.div_ceil(a).saturating_mul(a),
            Some(&n) => n,
            None => (m.end - m.start) as u64,
        };
        at.saturating_add(len)
    })
}

/// The pack `b` (read as `p`) with the members in `replace` (by index) swapped in. A new member
/// is padded with zeros to the pack's alignment (the last one only when the source's end is
/// aligned); everything else keeps its bytes.
///
/// `p` must be what [`pack`] read from `b`: a `Pack` of other bytes panics. Panics too when the
/// result would be larger than 4 GiB.
pub fn rebuild_pack(b: &[u8], p: &Pack, replace: &BTreeMap<usize, Vec<u8>>) -> Vec<u8> {
    assert_eq!(
        p.members.last().map(|m| m.end),
        Some(b.len()),
        "the pack was not read from these bytes"
    );
    let a = alignment(&p.members);
    let last = p.members.len() - 1;
    let pad_last = b.len() % a == 0;
    let end = table_end(p.members.len());
    let first = p.members.first().map_or(end, |m| m.start);
    let mut body = Vec::with_capacity(b.len());
    let mut offsets = Vec::with_capacity(p.members.len() + 1);
    for (i, m) in p.members.iter().enumerate() {
        offsets.push(first + body.len());
        match replace.get(&i) {
            Some(new) => {
                body.extend(new);
                if i != last || pad_last {
                    body.resize(body.len().div_ceil(a) * a, 0);
                }
            }
            None => body.extend(&b[m.clone()]),
        }
    }
    offsets.push(first + body.len());
    let mut out = Vec::with_capacity(first + body.len());
    out.extend(p.magic);
    out.extend((p.members.len() as u16).to_le_bytes());
    for o in offsets {
        out.extend(
            u32::try_from(o)
                .expect("a pack larger than 4 GiB")
                .to_le_bytes(),
        );
    }
    // what lies between the table and the first member (zeros in real packs)
    out.extend(&b[end..first]);
    out.extend(body);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::pack_bytes;

    #[test]
    fn pack_from_its_head() {
        let b = pack_bytes(b"AD", 0x80, &[&[7u8; 300], b"x"]);
        let whole = pack(&b).unwrap();
        assert_eq!(pack_head(&b[..16], b.len()), Some(whole));
        assert_eq!(pack_head(&b[..16], b.len() + 1), None);
        assert_eq!(pack_head(&b[..8], b.len()), None);
    }

    #[test]
    fn rebuilt_len_is_what_rebuild_gives() {
        // an unpadded end, as `an_unpadded_end_stays_unpadded` makes it
        let mut unpadded = pack_bytes(b"PK", 4, &[b"first", b"second!", b"thi"]);
        unpadded.pop();
        let len = unpadded.len() as u32;
        let at = 4 + 4 * 3;
        unpadded[at..at + 4].copy_from_slice(&len.to_le_bytes());
        for b in [
            pack_bytes(b"PK", 4, &[b"first", b"second!", b"third"]),
            pack_bytes(b"PK", 0x80, &[b"first", b"second!", b"third"]),
            unpadded,
        ] {
            let p = pack(&b).expect("a pack");
            for replace in [
                BTreeMap::new(),
                BTreeMap::from([(0, b"x".to_vec())]),
                BTreeMap::from([(1, vec![9u8; 300]), (2, b"ab".to_vec())]),
            ] {
                let lens = replace.iter().map(|(k, v)| (*k, v.len() as u64)).collect();
                assert_eq!(
                    rebuilt_len(&p, &lens),
                    rebuild_pack(&b, &p, &replace).len() as u64
                );
            }
            let huge = BTreeMap::from([(0, 3u64 << 32), (1, u64::MAX)]);
            assert_eq!(rebuilt_len(&p, &huge), u64::MAX, "saturates, never panics");
        }
    }

    #[test]
    fn pack_round_trip() {
        for align in [4, 0x80] {
            let b = pack_bytes(b"AD", align, &[b"one", b"", b"three!!"]);
            let p = pack(&b).unwrap();
            assert_eq!(p.magic, *b"AD");
            assert_eq!(p.members.len(), 3);
            assert!(b[p.members[0].clone()].starts_with(b"one"));
            assert!(p.members[1].is_empty());
            assert_eq!(rebuild_pack(&b, &p, &BTreeMap::new()), b);
            let new = rebuild_pack(&b, &p, &BTreeMap::from([(1, b"two".to_vec())]));
            assert_eq!(new, pack_bytes(b"AD", align, &[b"one", b"two", b"three!!"]));
            assert_eq!(pack(&new).unwrap().members.len(), 3);
        }
    }

    #[test]
    fn an_unpadded_end_stays_unpadded() {
        let mut b = pack_bytes(b"ZO", 4, &[b"abcd", b"efg"]);
        b.pop();
        let len = b.len() as u32;
        b[12..16].copy_from_slice(&len.to_le_bytes());
        let p = pack(&b).unwrap();
        assert_eq!(rebuild_pack(&b, &p, &BTreeMap::new()), b);
        let new = rebuild_pack(&b, &p, &BTreeMap::from([(1, b"xy".to_vec())]));
        assert_eq!(new.len(), 16 + 4 + 2);
        assert_eq!(&new[20..], b"xy");
        // a padded end stays padded
        let b = pack_bytes(b"ZO", 4, &[b"abcd", b"efg"]);
        let p = pack(&b).unwrap();
        let new = rebuild_pack(&b, &p, &BTreeMap::from([(1, b"xy".to_vec())]));
        assert_eq!(new, pack_bytes(b"ZO", 4, &[b"abcd", b"xy"]));
    }

    #[test]
    fn wide_alignments_are_packs() {
        for align in [0x100, 0x1000] {
            let b = pack_bytes(b"GR", align, &[b"one", b"two"]);
            let p = pack(&b).unwrap();
            assert_eq!(rebuild_pack(&b, &p, &BTreeMap::new()), b);
            let new = rebuild_pack(&b, &p, &BTreeMap::from([(0, b"1".to_vec())]));
            assert_eq!(new, pack_bytes(b"GR", align, &[b"1", b"two"]));
        }
    }

    #[test]
    fn pack_needs_a_valid_table() {
        assert!(pack(b"").is_none());
        assert!(pack(b"CGFX\xff\xfe\x14\x00").is_none());
        assert!(pack(&[0u8; 64]).is_none());
        assert!(pack(b"ab\x01\x00\x0c\x00\x00\x00\x0c\x00\x00\x00").is_none()); // lower case
        let good = pack_bytes(b"ZO", 4, &[b"abcd", b"efgh"]);
        assert!(pack(&good).is_some());
        let mut short = good.clone();
        short.pop();
        assert!(pack(&short).is_none()); // last offset is not the length
        let mut down = good.clone();
        down[8..12].copy_from_slice(&100u32.to_le_bytes());
        assert!(pack(&down).is_none()); // not ascending
        let mut late = good.clone();
        late[4..8].copy_from_slice(&20u32.to_le_bytes());
        assert!(pack(&late).is_none()); // first member not right after the table
        let mut none = good;
        none[2..4].copy_from_slice(&0u16.to_le_bytes());
        assert!(pack(&none).is_none());
    }

    #[test]
    fn every_prefix_and_hostile_counts() {
        let b = pack_bytes(b"BG", 0x80, &[b"one", b"two"]);
        for n in 0..b.len() {
            let _ = pack(&b[..n]);
        }
        let mut huge = b.clone();
        huge[2..4].copy_from_slice(&0xFFFFu16.to_le_bytes());
        assert!(pack(&huge).is_none());
        let mut far = b;
        far[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(pack(&far).is_none());
    }
}
