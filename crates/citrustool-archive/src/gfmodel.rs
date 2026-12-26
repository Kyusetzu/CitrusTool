//! GF model pack (Game Freak, Pokémon Sun and Moon on): one model with the textures and shaders
//! it uses.
//!
//! The word 0x00010000, then five counts (u32): models, textures, vertex shaders, a second
//! list of shaders that is nearly always empty, fragment shaders. Then one u32 per item, list by
//! list, that points at its name record: the name's length (u8), the name, and where the item
//! starts (u32). The records lie back to back; the items follow in the same order, each on a
//! multiple of 0x80 with zeros between, the last up to the end of the file. All little-endian.
//!
//! No item says here how long it is, so a member runs to the next one, zeros included, as in a
//! pack. A rebuild lays the items out again and rewrites where they start.

use std::collections::BTreeMap;
use std::ops::Range;

use crate::container::{self, Member, Stated};
use crate::{ArchiveError, address, rzpk};

const WHAT: &str = "GF model pack";
const MAGIC: [u8; 4] = [0, 0, 1, 0];
/// The magic and the five counts.
pub const HEADER: usize = 0x18;
/// What an item starts on.
const STEP: usize = 0x80;
/// More items than this are not looked for (the samples have 47 at most).
const MAX_ITEMS: usize = 0x1000;
/// The folders the five lists show as.
const FOLDERS: [&str; 5] = ["models", "textures", "shaders", "shaders", "shaders"];

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// One item of a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Which of the five lists it is in.
    pub list: usize,
    pub name: Vec<u8>,
    /// Where its name record says where it starts.
    field: usize,
    /// Its bytes, with the zeros up to the next item.
    pub range: Range<u64>,
}

/// How many items the five lists have, from the first [`HEADER`] bytes of a pack.
fn count(head: &[u8]) -> Option<usize> {
    if !head.starts_with(&MAGIC) {
        return None;
    }
    let mut n = 0usize;
    for i in 0..5 {
        n = n.checked_add(u32_at(head, 4 + 4 * i)? as usize)?;
    }
    (1..=MAX_ITEMS).contains(&n).then_some(n)
}

/// How many first bytes of a pack [`read_head`] needs, as far as `head` tells: first the table
/// of name records, then (from that many bytes) the end of the last record. `None` when they are
/// no pack's start: [`HEADER`] and 4 bytes tell that.
pub fn head_len(head: &[u8]) -> Option<usize> {
    let n = count(head)?;
    let table = HEADER + 4 * n;
    // the first record follows the table, in every pack and in nothing else that starts so
    if head.len() >= HEADER + 4 && u32_at(head, HEADER)? as usize != table {
        return None;
    }
    let Some(last) = u32_at(head, table - 4).map(|v| v as usize) else {
        return Some(table);
    };
    // records are at most 260 bytes each
    if last < table || last > table + 260 * n {
        return None;
    }
    let name = head.get(last).map_or(255, |&n| usize::from(n));
    Some(last + 1 + name + 4)
}

/// The items of the pack whose first bytes are `head` (at least [`head_len`]) and whose whole
/// length is `len`, refused unless they fit the layout exactly.
pub fn read_head(head: &[u8], len: u64) -> Result<Vec<Item>, ArchiveError> {
    let bad = |why: &str| ArchiveError::format(WHAT, why);
    let n = count(head).ok_or_else(|| bad("no GF model pack header"))?;
    let short = || bad("the names run past the end");
    let mut list = 0;
    let mut left = u32_at(head, 4).ok_or_else(short)? as usize;
    let mut at = HEADER + 4 * n;
    let mut items: Vec<Item> = Vec::with_capacity(n);
    for i in 0..n {
        while left == 0 {
            list += 1;
            left = u32_at(head, 4 + 4 * list).ok_or_else(short)? as usize;
        }
        left -= 1;
        if u32_at(head, HEADER + 4 * i).ok_or_else(short)? as usize != at {
            return Err(bad("the names do not follow one another"));
        }
        let name = usize::from(*head.get(at).ok_or_else(short)?);
        let field = at + 1 + name;
        let start = u64::from(u32_at(head, field).ok_or_else(short)?);
        items.push(Item {
            list,
            name: head[at + 1..field].to_vec(),
            field,
            range: start..start,
        });
        at = field + 4;
    }
    // the first item follows the names, each other one the one before, the last ends the file
    let mut least = at.next_multiple_of(STEP) as u64;
    if items[0].range.start != least {
        return Err(bad("the first item does not follow the names"));
    }
    for i in 0..n {
        let start = items[i].range.start;
        let end = items.get(i + 1).map_or(len, |next| next.range.start);
        if start < least || start % STEP as u64 != 0 || end <= start {
            return Err(bad("the items do not follow one another"));
        }
        items[i].range.end = end;
        least = end;
    }
    Ok(items)
}

/// Whether `head` (the first bytes of something `len` long, at least [`head_len`]) is a GF model
/// pack, as [`read_head`] checks it.
pub fn is_model_pack(head: &[u8], len: u64) -> bool {
    head_len(head).is_some_and(|n| n <= head.len()) && read_head(head, len).is_ok()
}

/// The members of `items` as [`container::list`] gives them: `models/<name>`, `textures/<name>`,
/// `shaders/<name>`, or the item's number where that names no one item, or no file.
pub(crate) fn members(items: &[Item]) -> Vec<Member> {
    let path = |i: &Item| {
        let name = std::str::from_utf8(&i.name).ok()?;
        let plain = !name.is_empty()
            && !name.contains(address::JOIN)
            && !name.contains(['/', '\\', '\0'])
            && !matches!(name, "." | "..");
        plain.then(|| format!("{}/{name}", FOLDERS[i.list]))
    };
    let mut shared: BTreeMap<String, usize> = BTreeMap::new();
    for p in items.iter().filter_map(path) {
        *shared.entry(p).or_default() += 1;
    }
    (items.iter().enumerate())
        .map(|(n, i)| Member {
            segment: path(i)
                .filter(|p| shared[p] == 1)
                .unwrap_or_else(|| n.to_string()),
            range: i.range.clone(),
            name: Some(String::from_utf8_lossy(&i.name).into_owned()),
            stated: Stated::Plain,
            hash: None,
        })
        .collect()
}

/// The pack `b` with the members in `replace` (keyed by segment, [`rzpk::index_of`]) swapped in,
/// laid out again in order. A member that is none or empty, two keys for one, and a result larger
/// than `max` are refused.
pub fn rebuild(
    b: &[u8],
    replace: &BTreeMap<String, Vec<u8>>,
    max: u64,
) -> Result<Vec<u8>, ArchiveError> {
    let items = read_head(b, b.len() as u64)?;
    let members = members(&items);
    let mut new: BTreeMap<usize, &[u8]> = BTreeMap::new();
    for (segment, bytes) in replace {
        let i = rzpk::index_of(&members, segment).ok_or_else(|| container::no_member(segment))?;
        let refuse = |why: &str| Err(ArchiveError::format(WHAT, format!("{segment} {why}")));
        if bytes.is_empty() {
            return refuse("cannot be empty");
        }
        if new.insert(i, bytes).is_some() {
            return refuse("and another key name the same member");
        }
    }
    let limit = max.min(u64::from(u32::MAX));
    let mut out = b[..items[0].range.start as usize].to_vec();
    for (i, item) in items.iter().enumerate() {
        let bytes = match new.get(&i) {
            Some(bytes) => bytes,
            None => &b[item.range.start as usize..item.range.end as usize],
        };
        out.resize(out.len().next_multiple_of(STEP), 0);
        if (out.len() + bytes.len()) as u64 > limit {
            return Err(ArchiveError::format(
                WHAT,
                format!("the pack would be larger than {}", container::mib(limit)),
            ));
        }
        let start = (out.len() as u32).to_le_bytes();
        out[item.field..item.field + 4].copy_from_slice(&start);
        out.extend(bytes);
    }
    Ok(out)
}

/// A new pack of the five lists of `items` (name, bytes).
pub fn build(lists: [&[(&str, &[u8])]; 5]) -> Result<Vec<u8>, ArchiveError> {
    let bad = |why: &str| ArchiveError::format(WHAT, why);
    let items: Vec<_> = lists.iter().copied().flatten().collect();
    if items.is_empty() || items.len() > MAX_ITEMS {
        return Err(bad("it holds no items, or too many"));
    }
    let mut out = MAGIC.to_vec();
    for list in lists {
        out.extend((list.len() as u32).to_le_bytes());
    }
    let (mut records, mut fields) = (Vec::new(), Vec::new());
    let table = HEADER + 4 * items.len();
    for (name, _) in &items {
        out.extend(((table + records.len()) as u32).to_le_bytes());
        records.push(u8::try_from(name.len()).map_err(|_| bad("a name is too long"))?);
        records.extend(name.as_bytes());
        fields.push(table + records.len());
        records.extend([0; 4]);
    }
    out.extend(records);
    for ((_, bytes), field) in items.iter().zip(fields) {
        out.resize(out.len().next_multiple_of(STEP), 0);
        let start = (out.len() as u32).to_le_bytes();
        out[field..field + 4].copy_from_slice(&start);
        out.extend(*bytes);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::container::Kind;
    use std::io::Cursor;

    fn pack() -> Vec<u8> {
        build([
            &[("body", &[1; 300])],
            &[("skin", &[2; 128]), ("eye", &[3; 200]), ("eye", &[4; 10])],
            &[("body_v", &[5; 40])],
            &[],
            &[("a/b", &[6; 7])],
        ])
        .unwrap()
    }

    fn listed(b: &[u8]) -> Vec<Member> {
        container::list(Kind::GfModel, &mut Cursor::new(b), b.len() as u64).unwrap()
    }

    fn part<'a>(b: &'a [u8], m: &Member) -> &'a [u8] {
        &b[m.range.start as usize..m.range.end as usize]
    }

    #[test]
    fn members_go_by_list_and_name() {
        let b = pack();
        assert_eq!(container::detect(&b, b.len() as u64), Some(Kind::GfModel));
        let list = listed(&b);
        let names: Vec<&str> = list.iter().map(|m| m.segment.as_str()).collect();
        // two of one name and one no file can have go by their number
        assert_eq!(
            names,
            [
                "models/body",
                "textures/skin",
                "2",
                "3",
                "shaders/body_v",
                "5"
            ]
        );
        assert!(list.iter().all(|m| m.range.start % 0x80 == 0));
        assert_eq!(part(&b, &list[0])[..300], [1; 300]);
        assert_eq!(part(&b, &list[5]), [6; 7]);
        for (i, m) in list.iter().enumerate() {
            let found = container::find(Kind::GfModel, &list, &m.segment);
            assert_eq!(found, Some(&list[i]));
        }
    }

    #[test]
    fn a_rebuild_moves_what_follows_and_keeps_the_rest() {
        let b = pack();
        let list = listed(&b);
        let with = |replace: &[(&str, &[u8])], max| {
            let replace = replace
                .iter()
                .map(|(s, v)| (s.to_string(), v.to_vec()))
                .collect();
            rebuild(&b, &replace, max)
        };
        assert_eq!(with(&[], u64::MAX).unwrap(), b);
        assert_eq!(
            with(&[("textures/skin", &[2; 128]), ("5", &[6; 7])], u64::MAX).unwrap(),
            b
        );
        let out = with(&[("textures/skin", &[9; 129])], u64::MAX).unwrap();
        let now = listed(&out);
        assert_eq!(out.len(), b.len() + 0x80);
        for (i, (old, new)) in list.iter().zip(&now).enumerate() {
            assert_eq!(old.segment, new.segment);
            if i == 1 {
                assert_eq!(part(&out, new)[..129], [9; 129]);
                assert!(part(&out, new)[129..].iter().all(|&v| v == 0));
            } else {
                assert_eq!(part(&out, new), part(&b, old));
            }
        }
        assert!(with(&[("textures/skin", &[])], u64::MAX).is_err());
        assert!(with(&[("textures/none", &[1])], u64::MAX).is_err());
        assert!(with(&[("4", &[1])], u64::MAX).is_err(), "it has a name");
        assert!(with(&[], b.len() as u64 - 1).is_err());
    }

    #[test]
    fn what_does_not_fit_is_no_model_pack() {
        let b = pack();
        let len = b.len() as u64;
        // the head is asked for in two steps
        let table = HEADER + 4 * 6;
        assert_eq!(head_len(&b[..HEADER]), Some(table));
        let need = head_len(&b[..table]).unwrap();
        assert!(need >= head_len(&b).unwrap() && head_len(&b).unwrap() < 0x80);
        assert!(is_model_pack(&b[..head_len(&b).unwrap()], len));
        assert!(!is_model_pack(&b[..head_len(&b).unwrap() - 1], len));
        for (at, v) in [
            (0, 1),
            (2, 2),
            (4, 0),
            (8, 9),
            (0x18, 1),
            (0x1C, 1),
            (table, 9),
        ] {
            let mut bad = b.clone();
            bad[at] = v;
            assert!(!is_model_pack(&bad, len), "{at:#x}");
        }
        // a table of sections starts with the same word
        let sections: Vec<u8> = [0x10000u32, 1, 5, 0x20, 0x20, 0, 0, 0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .chain([0; 0x20])
            .collect();
        assert!(!is_model_pack(&sections, sections.len() as u64));
        assert!(!is_model_pack(&b, len - 7));
    }
}
