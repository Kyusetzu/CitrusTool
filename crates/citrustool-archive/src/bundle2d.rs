//! 2D bundle (Super Mario Maker's `A2D`, `actor2DData.bin` of Minna de Mini-Land): the pictures of
//! 2D figures and how they move.
//!
//! How long header and table are (u32), the number of figures (u16), a version (u16, 15 or 16) and
//! a word whose low half is zero; then 60 bytes a figure: its name in 36, zero-filled, where its data
//! starts, how long its animations and how long its images (a CTPK) are, and 12 zero bytes. The
//! data follow in the table's order, for each figure its animations, then its images, to the end of
//! the file. All little-endian.
//!
//! A figure shows as two members, `<name>.anim` and `<name>.ctpk`. A rebuild lays them out
//! back to back again and rewrites places and lengths; everything else stays.

use std::collections::BTreeMap;
use std::ops::Range;

use crate::container::{self, Member, Stated};
use crate::{ArchiveError, address, rzpk};

const WHAT: &str = "2D bundle";

pub const HEADER: usize = 12;
const ENTRY: usize = 60;
const NAME: usize = 36;
const ENDINGS: [&str; 2] = ["anim", "ctpk"];

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// A figure: its name, its animations and its images.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Figure {
    pub name: Vec<u8>,
    pub parts: [Range<u64>; 2],
}

/// How many first bytes [`read_head`] needs, from the first [`HEADER`]; `None` when they are no
/// bundle's start.
pub fn head_len(head: &[u8]) -> Option<usize> {
    let h = head.get(..HEADER)?;
    let half = |at: usize| usize::from(u16::from_le_bytes([h[at], h[at + 1]]));
    let len = HEADER + ENTRY * half(4);
    (half(4) > 0 && matches!(half(6), 15 | 16) && half(8) == 0 && u32_at(h, 0)? as usize == len)
        .then_some(len)
}

/// The figures of the bundle whose first bytes are `head` (at least [`head_len`]) and whose whole
/// length is `len`, refused unless they fit the layout exactly.
pub fn read_head(head: &[u8], len: u64) -> Result<Vec<Figure>, ArchiveError> {
    let bad = |why: &str| Err(ArchiveError::format(WHAT, why));
    let Some(start) = head_len(head) else {
        return bad("no 2D bundle header");
    };
    let Some(table) = head.get(HEADER..start) else {
        return bad("the table runs past the end");
    };
    let mut at = start as u64;
    let mut figures = Vec::with_capacity(table.len() / ENTRY);
    for e in table.chunks_exact(ENTRY) {
        let n = e[..NAME].iter().position(|&c| c == 0).unwrap_or(NAME);
        if n == 0 || e[n..NAME].iter().any(|&c| c != 0) {
            return bad("a name is not zero-filled");
        }
        if e[NAME + 12..].iter().any(|&c| c != 0) {
            return bad("a figure states more than it should");
        }
        let field = |k: usize| u64::from(u32_at(e, NAME + 4 * k).unwrap_or_default());
        if field(0) != at {
            return bad("a figure does not start where the one before ends");
        }
        let images = at + field(1);
        let end = images + field(2);
        figures.push(Figure {
            name: e[..n].to_vec(),
            parts: [at..images, images..end],
        });
        at = end;
    }
    if at != len {
        return bad("the last figure does not end at the end");
    }
    Ok(figures)
}

/// Whether `head` (the first bytes of something `len` long, at least [`head_len`]) is a 2D bundle,
/// as [`read_head`] checks it.
pub fn is_bundle(head: &[u8], len: u64) -> bool {
    read_head(head, len).is_ok()
}

/// The members of `figures` as [`container::list`] gives them: two a figure, or their numbers
/// where the name names no one figure, or no file.
pub(crate) fn members(figures: &[Figure]) -> Vec<Member> {
    let name = |f: &Figure| {
        let name = std::str::from_utf8(&f.name).ok()?;
        let plain = !name.contains(address::JOIN) && !name.contains(['/', '\\']);
        plain.then(|| name.to_string())
    };
    let names: Vec<Option<String>> = figures.iter().map(name).collect();
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    for n in names.iter().flatten() {
        *seen.entry(n.as_str()).or_default() += 1;
    }
    let mut out = Vec::with_capacity(2 * figures.len());
    for (i, (f, name)) in figures.iter().zip(&names).enumerate() {
        let name = name.as_ref().filter(|n| seen[n.as_str()] == 1);
        for (k, range) in f.parts.iter().enumerate() {
            let name = name.map(|n| format!("{n}.{}", ENDINGS[k]));
            out.push(Member {
                segment: name.clone().unwrap_or_else(|| (2 * i + k).to_string()),
                range: range.clone(),
                name,
                stated: Stated::Unsaid,
                hash: None,
            });
        }
    }
    out
}

/// The bundle `b` with the members in `replace` (by segment) swapped in, laid out again back to
/// back. Two keys naming one member are refused, and so is a result larger than `max`.
pub fn rebuild(
    b: &[u8],
    replace: &BTreeMap<String, Vec<u8>>,
    max: u64,
) -> Result<Vec<u8>, ArchiveError> {
    let figures = read_head(b, b.len() as u64)?;
    let list = members(&figures);
    let mut new: BTreeMap<usize, &[u8]> = BTreeMap::new();
    for (segment, bytes) in replace {
        let i = rzpk::index_of(&list, segment).ok_or_else(|| container::no_member(segment))?;
        if new.insert(i, bytes).is_some() {
            return Err(ArchiveError::format(
                WHAT,
                format!("{segment} is given twice"),
            ));
        }
    }
    let part = |i: usize| -> &[u8] {
        let r = &list[i].range;
        new.get(&i)
            .copied()
            .unwrap_or(&b[r.start as usize..r.end as usize])
    };
    let start = HEADER + ENTRY * figures.len();
    let total = start as u64 + (0..list.len()).map(|i| part(i).len() as u64).sum::<u64>();
    let limit = max.min(u64::from(u32::MAX));
    if total > limit {
        return Err(ArchiveError::format(
            WHAT,
            format!(
                "the 2D bundle would be larger than {}",
                container::mib(limit)
            ),
        ));
    }
    let mut out = Vec::with_capacity(total as usize);
    out.extend(&b[..start]);
    for i in 0..figures.len() {
        let parts = [part(2 * i), part(2 * i + 1)];
        let fields = [out.len(), parts[0].len(), parts[1].len()];
        for (k, v) in fields.into_iter().enumerate() {
            let at = HEADER + ENTRY * i + NAME + 4 * k;
            out[at..at + 4].copy_from_slice(&(v as u32).to_le_bytes());
        }
        out.extend(parts.concat());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::container::Kind;
    use crate::testing::bundle2d_bytes;
    use std::io::Cursor;

    fn rebuilt(b: &[u8], replace: &[(&str, &[u8])]) -> Result<Vec<u8>, ArchiveError> {
        let replace = replace
            .iter()
            .map(|(s, v)| (s.to_string(), v.to_vec()))
            .collect();
        let mut out = Vec::new();
        container::rebuild(Kind::Bundle2d, &mut Cursor::new(b), &replace, &mut out).map(|()| out)
    }

    #[test]
    fn figures_list_as_two_members_and_go_back() {
        let figures: [(&str, &[u8], &[u8]); 3] = [
            ("COIN", b"moves", b"CTPK one"),
            ("DOOR", b"", b"CTPK"),
            ("COIN_L", b"more moves", b"CTPK three"),
        ];
        let b = bundle2d_bytes(&figures);
        let len = b.len() as u64;
        assert_eq!(head_len(&b[..HEADER]), Some(HEADER + 3 * ENTRY));
        assert_eq!(container::detect(&b, len), Some(Kind::Bundle2d));
        assert_eq!(container::table_len(&b[..HEADER]), Some(HEADER + 3 * ENTRY));
        let list = container::list(Kind::Bundle2d, &mut Cursor::new(&b), len).unwrap();
        let names: Vec<&str> = list.iter().map(|m| m.segment.as_str()).collect();
        assert_eq!(
            names,
            [
                "COIN.anim",
                "COIN.ctpk",
                "DOOR.anim",
                "DOOR.ctpk",
                "COIN_L.anim",
                "COIN_L.ctpk"
            ]
        );
        assert_eq!(rebuilt(&b, &[]).unwrap(), b);
        let grown = rebuilt(&b, &[("DOOR.ctpk", b"CTPK longer"), ("COIN.anim", b"m")]).unwrap();
        let want = bundle2d_bytes(&[
            ("COIN", b"m", b"CTPK one"),
            ("DOOR", b"", b"CTPK longer"),
            ("COIN_L", b"more moves", b"CTPK three"),
        ]);
        assert_eq!(grown, want);
        assert!(rebuilt(&b, &[("WALL.ctpk", b"x")]).is_err());
        let small = rebuild(&b, &BTreeMap::new(), 64).unwrap_err().to_string();
        assert!(small.contains("larger than"), "{small}");
    }

    #[test]
    fn a_name_twice_or_of_no_file_is_a_number() {
        let b = bundle2d_bytes(&[("A", b"1", b"2"), ("A", b"3", b"4"), ("x/y", b"5", b"6")]);
        let list = members(&read_head(&b, b.len() as u64).unwrap());
        let names: Vec<&str> = list.iter().map(|m| m.segment.as_str()).collect();
        assert_eq!(names, ["0", "1", "2", "3", "4", "5"]);
        let new = rebuilt(&b, &[("3", b"44")]).unwrap();
        assert_eq!(
            new,
            bundle2d_bytes(&[("A", b"1", b"2"), ("A", b"3", b"44"), ("x/y", b"5", b"6")])
        );
    }

    #[test]
    fn what_does_not_fit_exactly_is_none() {
        let b = bundle2d_bytes(&[("COIN", b"moves", b"CTPK one"), ("DOOR", b"m", b"CTPK")]);
        for cut in 0..b.len() {
            assert!(!is_bundle(&b[..cut], cut as u64), "{cut}");
        }
        // every byte of the header and table counts, but for the word and a name up to the byte after it
        for at in 0..HEADER + 2 * ENTRY {
            let mut bad = b.clone();
            bad[at] ^= 0x80;
            let row = at.checked_sub(HEADER).map(|a| a % ENTRY);
            let free = matches!(at, 10 | 11) || row.is_some_and(|r| r <= 4);
            assert_eq!(is_bundle(&bad, bad.len() as u64), free, "{at}");
        }
    }
}
