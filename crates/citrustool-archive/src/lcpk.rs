//! LCPK (`.lcdt`, Mario Party: Island Tour): the members of a pack that differ by language, each a
//! zlib stream, in a file of its own per region and language beside the pack ([`crate::rzpk`]).
//!
//! `LCPK`, a zero u16 and the member count (u16), then one 48-byte entry per member from 0x08
//! {name in 0x20 bytes, zero-filled, plain size, packed size, offset in the file, what it is (1 a
//! DARC, 2 a CGFX, 0 anything else)}, then the members back to back in table order to the file's
//! end. A pack with nothing to say in its language is the header alone. All little-endian. Every member is stated as zlib ([`Stated::Packed`]); the last field is
//! kept, never checked. A rebuild lays the members out back to back again and rewrites their
//! sizes and offsets; everything else stays.

use std::collections::BTreeMap;

use crate::ArchiveError;
use crate::container::{self, Member};
use crate::rzpk::{self, Entry};

const WHAT: &str = "LCPK";

/// The header's length: the table starts right behind it.
pub const HEADER: usize = 8;
/// The bytes of a table entry, and of the name it starts with.
pub const ENTRY: usize = 48;
pub const NAME: usize = 0x20;

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// How many first bytes of an LCPK [`read_head`] needs (header and table), from its first
/// [`HEADER`]; `None` when they are no LCPK's start.
pub fn head_len(head: &[u8]) -> Option<usize> {
    let h = head.get(..HEADER)?;
    let count = usize::from(u16::from_le_bytes([h[6], h[7]]));
    h.starts_with(b"LCPK\0\0").then_some(HEADER + count * ENTRY)
}

/// The table of the LCPK whose first bytes are `head` (at least [`head_len`]) and whose whole
/// length is `len`, refused unless it fits the layout exactly: every name zero-filled, the first
/// member right behind the table, every other one where the one before ends, the last ending at
/// the file's end, an empty member empty in both sizes.
pub fn read_head(head: &[u8], len: u64) -> Result<Vec<Entry>, ArchiveError> {
    let bad = |why: &str| Err(ArchiveError::format(WHAT, why));
    let Some(start) = head_len(head) else {
        return bad("no LCPK header");
    };
    let Some(table) = head.get(HEADER..start).filter(|_| start as u64 <= len) else {
        return bad("the table runs past the end");
    };
    let mut end = start as u64;
    let mut entries = Vec::with_capacity(table.len() / ENTRY);
    for e in table.chunks_exact(ENTRY) {
        let n = e[..NAME].iter().position(|&c| c == 0).unwrap_or(NAME);
        if e[n..NAME].iter().any(|&c| c != 0) {
            return bad("a name is not zero-filled");
        }
        let field = |k: usize| u32_at(e, NAME + 4 * k).unwrap_or_default();
        let (plain, packed, offset) = (field(0), field(1), field(2));
        if u64::from(offset) != end {
            return bad("a member does not start where the one before ends");
        }
        if packed == 0 && plain != 0 {
            return bad("an empty member states a plain size");
        }
        end += u64::from(packed);
        entries.push(Entry {
            name: String::from_utf8_lossy(&e[..n]).into_owned(),
            raw_name: e[..n].to_vec(),
            plain,
            packed,
            offset,
            range: end - u64::from(packed)..end,
        });
    }
    if end != len {
        return bad("the last member does not end at the end");
    }
    Ok(entries)
}

/// Whether `head` (the first bytes of something `len` long, at least [`head_len`]) is an LCPK, as
/// [`read_head`] checks it.
pub fn is_lcpk(head: &[u8], len: u64) -> bool {
    read_head(head, len).is_ok()
}

/// The LCPK `b` with the members in `replace` (keyed by segment, [`rzpk::index_of`]; as stored
/// bytes: one whole zlib stream each, or none for an empty member) swapped in, laid out again
/// back to back in table order. Two keys naming one member are refused, and so is a result larger
/// than `max`.
pub fn rebuild(
    b: &[u8],
    replace: &BTreeMap<String, Vec<u8>>,
    max: u64,
) -> Result<Vec<u8>, ArchiveError> {
    let entries = read_head(b, b.len() as u64)?;
    let members: Vec<Member> = rzpk::members(&entries);
    let new = rzpk::new_members(WHAT, &members, replace)?;
    let start = HEADER + entries.len() * ENTRY;
    let size = |i: usize, e: &Entry| {
        new.get(&i)
            .map_or(u64::from(e.packed), |n| n.0.len() as u64)
    };
    let total = start as u64
        + (entries.iter().enumerate())
            .map(|(i, e)| size(i, e))
            .sum::<u64>();
    let limit = max.min(u64::from(u32::MAX));
    if total > limit {
        return Err(ArchiveError::format(
            WHAT,
            format!("the LCPK would be larger than {}", container::mib(limit)),
        ));
    }
    let mut out = Vec::with_capacity(total as usize);
    out.extend(&b[..start]);
    for (i, e) in entries.iter().enumerate() {
        let (stored, plain) = match new.get(&i) {
            Some(&(bytes, plain)) => (bytes, plain),
            None => (&b[e.range.start as usize..e.range.end as usize], e.plain),
        };
        let at = HEADER + i * ENTRY + NAME;
        for (k, v) in [plain, stored.len() as u32, out.len() as u32]
            .into_iter()
            .enumerate()
        {
            out[at + 4 * k..at + 4 * k + 4].copy_from_slice(&v.to_le_bytes());
        }
        out.extend(stored);
    }
    Ok(out)
}

/// A new LCPK of `members` (name, plain bytes; each packed with [`crate::zlib::compress`]). A name
/// must fit its 0x20 bytes and hold no NUL.
pub fn build(members: &[(&str, &[u8])]) -> Result<Vec<u8>, ArchiveError> {
    let mut table = Vec::new();
    let mut data = Vec::new();
    let start = HEADER + members.len() * ENTRY;
    for (name, plain) in members {
        if name.len() > NAME || name.as_bytes().contains(&0) {
            return Err(ArchiveError::format(
                WHAT,
                format!("the name {name:?} does not fit"),
            ));
        }
        let stored = if plain.is_empty() {
            Vec::new()
        } else {
            crate::zlib::compress(plain)?
        };
        let mut field = [0; NAME];
        field[..name.len()].copy_from_slice(name.as_bytes());
        table.extend(field);
        let what = match plain.get(..4) {
            Some(b"darc") => 1,
            Some(b"CGFX") => 2,
            _ => 0,
        };
        for v in [plain.len(), stored.len(), start + data.len(), what] {
            table.extend((v as u32).to_le_bytes());
        }
        data.extend(stored);
    }
    let count = u16::try_from(members.len())
        .map_err(|_| ArchiveError::format(WHAT, "more than 65,535 members"))?;
    Ok([
        &b"LCPK\0\0"[..],
        &count.to_le_bytes(),
        &table[..],
        &data[..],
    ]
    .concat())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::container::{Kind, Stated};
    use crate::testing::lcpk_bytes;
    use crate::wrap::Wrap;
    use crate::zlib;
    use std::io::Cursor;

    fn listed(b: &[u8]) -> Vec<Member> {
        container::list(Kind::Lcpk, &mut Cursor::new(b), b.len() as u64).unwrap()
    }

    fn rebuilt(b: &[u8], replace: &[(&str, &[u8])]) -> Result<Vec<u8>, ArchiveError> {
        let replace = replace
            .iter()
            .map(|(s, v)| (s.to_string(), v.to_vec()))
            .collect();
        let mut out = Vec::new();
        container::rebuild(Kind::Lcpk, &mut Cursor::new(b), &replace, &mut out).map(|()| out)
    }

    #[test]
    fn members_list_unpack_and_go_back() {
        let long = [7u8; 5000];
        let members: [(&str, &[u8]); 4] = [
            ("a.arc", b"darc and more"),
            ("empty.txt", b""),
            ("model.bmdl", &long),
            (
                "0123456789abcdef0123456789abcdef",
                b"a name of all 0x20 bytes",
            ),
        ];
        let b = lcpk_bytes(&members);
        assert_eq!(container::detect(&b, b.len() as u64), Some(Kind::Lcpk));
        assert_eq!(b[6..8], [4, 0]);
        // the first entry, field by field: 13 bytes, a DARC, right behind the table
        assert_eq!(&b[8..14], b"a.arc\0");
        assert_eq!(u32_at(&b, 0x28), Some(13));
        assert_eq!(u32_at(&b, 0x30), Some(8 + 4 * 48));
        assert_eq!(u32_at(&b, 0x34), Some(1));
        let list = listed(&b);
        for (m, (name, plain)) in list.iter().zip(members) {
            assert_eq!((&m.segment[..], m.name.as_deref()), (name, Some(name)));
            assert_eq!(m.stated, Stated::Packed(Wrap::Zlib));
            let stored = &b[m.range.start as usize..m.range.end as usize];
            let got = container::unwrap_member(0, m.stated, stored).unwrap();
            assert_eq!(got.map_or(vec![], |(_, p)| p), plain);
        }
        assert_eq!(rebuilt(&b, &[]).unwrap(), b);
        // one member grows: the others keep their bytes, the table follows
        let new = zlib::compress(&[9; 9000]).unwrap();
        let out = rebuilt(&b, &[("a.arc", &new)]).unwrap();
        let now = listed(&out);
        assert_eq!(now[0].range, 200..200 + new.len() as u64);
        assert_eq!(u32_at(&out, 0x28), Some(9000));
        for i in 1..4 {
            let old = &b[list[i].range.start as usize..list[i].range.end as usize];
            assert_eq!(
                &out[now[i].range.start as usize..now[i].range.end as usize],
                old
            );
        }
        let old = &b[list[0].range.start as usize..list[0].range.end as usize];
        assert_eq!(rebuilt(&out, &[("a.arc", old)]).unwrap(), b);
    }

    #[test]
    fn a_table_that_does_not_fit_is_no_lcpk() {
        let b = lcpk_bytes(&[("a", b"one"), ("b", b"two")]);
        let len = b.len() as u64;
        assert!(is_lcpk(&b, len));
        assert!(!is_lcpk(&b, len + 1) && !is_lcpk(&b, len - 1) && !is_lcpk(&b[..60], len));
        for (at, v) in [(4, 1), (6, 0), (6, 3), (0x0A, 1), (0x2C, 1), (0x30, 9)] {
            let mut bad = b.clone();
            bad[at] = v;
            assert!(!is_lcpk(&bad, len), "{at:#x}");
        }
        // a pack without members is its header alone
        assert!(is_lcpk(&lcpk_bytes(&[]), 8) && !is_lcpk(b"LCPK\0\0\0\0", 9));
        // anything but one whole zlib stream is refused, and so is a member it does not have
        let why = rebuilt(&b, &[("a", b"plain")]).unwrap_err().to_string();
        assert!(why.contains("zlib"), "{why}");
        assert!(rebuilt(&b, &[("c", b"")]).is_err());
        assert!(rebuild(&b, &BTreeMap::new(), len - 1).is_err());
        assert!(build(&[(&"n".repeat(33), b"x")]).is_err());
    }
}
