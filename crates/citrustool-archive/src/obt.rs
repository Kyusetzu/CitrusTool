//! OBT (`.obt`, Puzzle & Dragons): a table of entries and the members right after it, with no
//! magic and no count.
//!
//! Each entry is 12 bytes, all little-endian u32: the member's offset, its stored size and a
//! flag (1: the member is LZ11, zero-padded to 4 bytes; 0: raw). The first offset is the table's
//! length, so N = entry 0's offset / 12. Members lie back to back in table order with no gaps,
//! alignment or padding, the last ending at the file's end. Members are numbered `0`, `1`, …; an
//! OBT member can be an OBT again (raw or inside LZ11).
//!
//! Detection is by content under any name ([`is_obt`]): every entry must fit the layout exactly
//! and an LZ11 member must start with 0x11. A one-member raw OBT is fixed by its first 12 bytes
//! alone, so it counts only under an `.obt` name or inside an OBT. An empty file is no OBT.

use std::collections::BTreeMap;
use std::ops::Range;

use crate::{ArchiveError, address, container, lz11};

const WHAT: &str = "OBT";

/// The bytes of one table entry.
pub const ENTRY: usize = 12;

/// The most members an OBT is read with (the samples' largest has 666).
pub const MAX_MEMBERS: usize = 4096;

/// One table entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub offset: u32,
    /// The stored size (packed, for an LZ11 member).
    pub size: u32,
    /// 1 for an LZ11 member, 0 for a raw one.
    pub flag: u32,
}

impl Entry {
    /// Whether the member is stored LZ11-packed.
    pub fn packed(&self) -> bool {
        self.flag == 1
    }

    /// The member's stored bytes in the file.
    pub fn range(&self) -> Range<u64> {
        u64::from(self.offset)..u64::from(self.offset) + u64::from(self.size)
    }
}

/// How many first bytes of an OBT [`read_head`] needs (its table), from its first four; `None`
/// when they are no OBT's start.
pub fn head_len(head: &[u8]) -> Option<usize> {
    let t = u32_at(head, 0)? as usize;
    (t > 0 && t % ENTRY == 0 && t / ENTRY <= MAX_MEMBERS).then_some(t)
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The entries of the OBT whose first bytes are `head` (holding at least the table) and whose
/// whole length is `len`, refused unless they fit the layout exactly. An LZ11 member that starts
/// inside `head` must start with 0x11; one past it is not looked at.
pub fn read_head(head: &[u8], len: u64) -> Result<Vec<Entry>, ArchiveError> {
    let bad = |why: &str| Err(ArchiveError::format(WHAT, why));
    let Some(t) = head_len(head) else {
        return bad("no OBT table");
    };
    if head.len() < t || head.len() as u64 > len || t as u64 > len {
        return bad("the table runs past the end");
    }
    let mut entries = Vec::with_capacity(t / ENTRY);
    let mut end = t as u64;
    for at in (0..t).step_by(ENTRY) {
        let field = |k: usize| u32_at(head, at + 4 * k).unwrap_or_default();
        let e = Entry {
            offset: field(0),
            size: field(1),
            flag: field(2),
        };
        if u64::from(e.offset) != end {
            return bad("a member does not start where the one before ends");
        }
        if e.size == 0 || e.flag > 1 {
            return bad("a member is empty or has an unknown flag");
        }
        end += u64::from(e.size);
        if end > len {
            return bad("a member runs past the end");
        }
        // Only a start inside `head` is checked: detection sees a file's first `HEAD` bytes and
        // `list` reads the table alone, and neither reads a member to look at it. The table check
        // alone had no false positive in the survey; `rebuild` passes the whole file, so there
        // every LZ11 member is checked.
        if e.packed() && head.get(e.offset as usize).is_some_and(|&c| c != 0x11) {
            return bad("an LZ11 member does not start with 0x11");
        }
        entries.push(e);
    }
    if end != len {
        return bad("the last member does not end at the end");
    }
    Ok(entries)
}

/// Whether `head` (the first bytes of something `len` long, at least its table) is an OBT, as
/// [`read_head`] checks it. A one-member raw OBT counts only when `hinted` (an `.obt` name, an
/// OBT parent).
pub fn is_obt(head: &[u8], len: u64, hinted: bool) -> bool {
    read_head(head, len).is_ok_and(|e| hinted || !matches!(e[..], [Entry { flag: 0, .. }]))
}

/// A new LZ11 member's bytes as stored: the stream, then zeros to 4 bytes. Refused unless it is
/// one stream with fewer than 4 zero bytes after it.
fn lz11_stored(bytes: &[u8], at: &str) -> Result<Vec<u8>, ArchiveError> {
    let used = lz11::validate(bytes).map_err(|e| {
        ArchiveError::format(
            WHAT,
            format!("{at} is LZ11-packed; the new bytes are no LZ11 stream ({e})"),
        )
    })?;
    let rest = &bytes[used..];
    if rest.len() >= 4 || rest.iter().any(|&c| c != 0) {
        return Err(ArchiveError::format(
            WHAT,
            format!("{at} is LZ11-packed; the new bytes go on past their stream"),
        ));
    }
    let mut b = bytes.to_vec();
    b.resize(b.len().next_multiple_of(4), 0);
    Ok(b)
}

/// The OBT `b` with the members in `replace` (keyed by number, as stored bytes) swapped in, laid
/// out again back to back with the offsets rewritten and every flag kept. A new LZ11 member must
/// be an LZ11 stream (zeros after it, fewer than 4) and is zero-padded to 4 bytes; no member may
/// be empty. Refused before it is built when it would be larger than `max`.
pub fn rebuild(
    b: &[u8],
    replace: &BTreeMap<String, Vec<u8>>,
    max: u64,
) -> Result<Vec<u8>, ArchiveError> {
    let entries = read_head(b, b.len() as u64)?;
    let mut new: BTreeMap<usize, Vec<u8>> = BTreeMap::new();
    let mut spelled: BTreeMap<usize, &str> = BTreeMap::new();
    for (segment, bytes) in replace {
        let i = address::number(segment)
            .filter(|&i| i < entries.len())
            .ok_or_else(|| container::no_member(segment))?;
        if let Some(other) = spelled.insert(i, segment) {
            return Err(ArchiveError::format(
                WHAT,
                format!("{other} and {segment} name the same member"),
            ));
        }
        if bytes.is_empty() {
            return Err(ArchiveError::format(
                WHAT,
                format!("member {segment} cannot be empty"),
            ));
        }
        let stored = if entries[i].packed() {
            lz11_stored(bytes, &format!("member {segment}"))?
        } else {
            bytes.clone()
        };
        new.insert(i, stored);
    }
    let table = (entries.len() * ENTRY) as u64;
    let sizes: Vec<u64> = (entries.iter().enumerate())
        .map(|(i, e)| new.get(&i).map_or(u64::from(e.size), |n| n.len() as u64))
        .collect();
    let total = table + sizes.iter().sum::<u64>();
    let limit = max.min(u64::from(u32::MAX));
    if total > limit {
        return Err(ArchiveError::format(
            WHAT,
            format!("the OBT would be larger than {}", container::mib(limit)),
        ));
    }
    let mut out = Vec::with_capacity(total as usize);
    let mut at = table;
    for (e, size) in entries.iter().zip(&sizes) {
        for v in [at, *size, u64::from(e.flag)] {
            out.extend((v as u32).to_le_bytes());
        }
        at += size;
    }
    for (i, e) in entries.iter().enumerate() {
        match new.get(&i) {
            Some(bytes) => out.extend(bytes),
            None => out.extend(&b[e.range().start as usize..e.range().end as usize]),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::container::{self, Kind, Member, Stated};
    use crate::nested::{self, Bounds, Budget, Edit};
    use crate::testing::{obt_bytes, obt_lz11, pack_bytes};
    use crate::wrap::{self, Wrap};
    use std::io::Cursor;

    fn listed(b: &[u8]) -> Vec<Member> {
        container::list(Kind::Obt, &mut Cursor::new(b), b.len() as u64).unwrap()
    }

    fn rebuilt(b: &[u8], replace: &[(&str, &[u8])]) -> Result<Vec<u8>, ArchiveError> {
        let replace = replace
            .iter()
            .map(|(s, v)| (s.to_string(), v.to_vec()))
            .collect();
        let mut out = Vec::new();
        container::rebuild(Kind::Obt, &mut Cursor::new(b), &replace, &mut out).map(|()| out)
    }

    fn stored(b: &[u8], m: &Member) -> Vec<u8> {
        container::read(Kind::Obt, &mut Cursor::new(b), m).unwrap()
    }

    fn u32_at(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    fn detect(b: &[u8]) -> Option<Kind> {
        container::detect(b, b.len() as u64)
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

    /// Three members: LZ11, raw with an odd size, LZ11.
    fn sample() -> Vec<u8> {
        obt_bytes(&[
            (1, &obt_lz11(b"first member, packed first member")),
            (0, b"raw, odd"),
            (1, &obt_lz11(&[7u8; 300])),
        ])
    }

    #[test]
    fn obt_round_trip() {
        let b = sample();
        assert!(is_obt(&b, b.len() as u64, false));
        assert_eq!(detect(&b), Some(Kind::Obt));
        let members = listed(&b);
        assert_eq!(members.len(), 3);
        let mut end = 36;
        for (i, m) in members.iter().enumerate() {
            assert_eq!(m.segment, i.to_string());
            assert_eq!(m.name, None);
            assert_eq!(m.range.start, end, "back to back");
            end = m.range.end;
            assert_eq!(stored(&b, m).len() as u64, m.len());
        }
        assert_eq!(end, b.len() as u64);
        assert_eq!(stored(&b, &members[1]), b"raw, odd");
        assert_eq!(rebuilt(&b, &[]).unwrap(), b, "unchanged");
        // the same bytes swapped in change nothing
        let same = stored(&b, &members[0]);
        assert_eq!(rebuilt(&b, &[("0", &same)]).unwrap(), b);
        // an empty file is no OBT, and no container
        assert!(!is_obt(&[], 0, true));
        assert_eq!(detect(&[]), None);
        // packs and OBTs are told apart both ways
        let pack = pack_bytes(b"PK", 4, &[b"a", b"bb"]);
        assert_eq!(detect(&pack), Some(Kind::Pack));
        assert!(!is_obt(&pack, pack.len() as u64, true));
        assert!(crate::pack::pack(&b).is_none());
    }

    #[test]
    fn obt_lz11_members_see_through() {
        for plain in [&b"x"[..], b"ab", b"abc", b"abcd", &[9u8; 1000]] {
            let packed = obt_lz11(plain);
            assert_eq!(packed.len() % 4, 0);
            let b = obt_bytes(&[(1, &packed), (0, b"tail")]);
            let members = listed(&b);
            let padding = container::padding(Kind::Obt, &members);
            assert_eq!(padding, 0);
            let s = stored(&b, &members[0]);
            assert_eq!(
                container::member_wrap(padding, Stated::Unsaid, &s),
                Some(Wrap::Lz11)
            );
            let (w, p) = container::unwrap_member(padding, Stated::Unsaid, &s)
                .unwrap()
                .unwrap();
            assert_eq!((w, &p[..]), (Wrap::Lz11, plain));
            assert_eq!(
                container::member_wrap(padding, Stated::Unsaid, b"tail"),
                None
            );

            let budget = Budget::new(1 << 30);
            let bo = bounds(&budget);
            let n = b.len() as u64;
            let level =
                nested::open_last(Kind::Obt, &mut Cursor::new(&b), n, &segs(&["0"]), &bo, "f")
                    .unwrap()
                    .unwrap();
            assert_eq!(level.wrap, Some(Wrap::Lz11));
            assert_eq!(level.plain(), plain);
        }
    }

    /// An OBT whose member 1 is an OBT in LZ11 holding (raw) an OBT, and whose member 2 is a
    /// one-member raw OBT (only an OBT parent makes it one).
    fn deep() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let inner = obt_bytes(&[(0, b"leaf zero"), (1, &obt_lz11(b"leaf one, packed"))]);
        let middle = obt_bytes(&[(1, &obt_lz11(b"middle zero")), (0, &inner)]);
        let weak = obt_bytes(&[(0, b"only member")]);
        let top = obt_bytes(&[(0, b"top zero"), (1, &obt_lz11(&middle)), (0, &weak)]);
        (top, middle, inner)
    }

    #[test]
    fn obt_nested() {
        let (top, middle, inner) = deep();
        let n = top.len() as u64;
        let budget = Budget::new(1 << 30);
        let b = bounds(&budget);
        let open = |top: &[u8], path: &[&str]| {
            nested::open(
                Kind::Obt,
                &mut Cursor::new(top),
                top.len() as u64,
                &segs(path),
                &b,
                "f",
            )
            .unwrap()
        };
        let levels = open(&top, &["1", "1", "1"]);
        assert_eq!(levels[0].wrap, Some(Wrap::Lz11));
        assert_eq!(levels[0].plain(), middle);
        assert_eq!(levels[1].wrap, None);
        assert_eq!(levels[1].plain(), inner);
        assert_eq!(levels[2].wrap, Some(Wrap::Lz11));
        assert_eq!(levels[2].plain(), b"leaf one, packed");
        drop(levels);
        // the one-member raw OBT opens inside its OBT parent, never on its own
        let weak = obt_bytes(&[(0, b"only member")]);
        assert_eq!(detect(&weak), None);
        assert_eq!(
            container::detect_at(&weak, weak.len() as u64, Some("a/b.OBT"), None),
            Some(Kind::Obt)
        );
        assert_eq!(
            container::detect_at(&weak, weak.len() as u64, None, Some(Kind::Obt)),
            Some(Kind::Obt)
        );
        assert_eq!(
            container::detect_at(&weak, weak.len() as u64, Some("b.bin"), Some(Kind::Darc)),
            None
        );
        let levels = open(&top, &["2", "0"]);
        assert_eq!(levels[1].plain(), b"only member");
        drop(levels);

        // a write three levels deep: OBT, LZ11, OBT, LZ11 member
        let path = segs(&["1", "1", "1"]);
        let mut edit = Edit::default();
        edit.set(&path, b"leaf one, changed and longer than before".to_vec());
        let replace = nested::apply_members(
            Kind::Obt,
            &mut Cursor::new(&top),
            n,
            &edit.members,
            1,
            &b,
            "f",
        )
        .unwrap();
        assert_eq!(replace.bytes.keys().collect::<Vec<_>>(), ["1"]);
        let mut new = Vec::new();
        container::rebuild(Kind::Obt, &mut Cursor::new(&top), &replace.bytes, &mut new).unwrap();
        assert_eq!(detect(&new), Some(Kind::Obt));
        let levels = open(&new, &["1", "1", "1"]);
        assert_eq!(levels[2].wrap, Some(Wrap::Lz11));
        assert_eq!(
            levels[2].plain(),
            b"leaf one, changed and longer than before"
        );
        assert_eq!(open(&new, &["1", "1", "0"])[2].plain(), b"leaf zero");
        assert_eq!(open(&new, &["1", "0"])[1].plain(), b"middle zero");
        let (old_m, new_m) = (listed(&top), listed(&new));
        for i in [0, 2] {
            assert_eq!(
                stored(&new, &new_m[i]),
                stored(&top, &old_m[i]),
                "member {i} kept"
            );
        }
        // and back: the original bytes give the original file
        let mut edit = Edit::default();
        edit.set(&path, b"leaf one, packed".to_vec());
        let nn = new.len() as u64;
        let replace = nested::apply_members(
            Kind::Obt,
            &mut Cursor::new(&new),
            nn,
            &edit.members,
            1,
            &b,
            "f",
        )
        .unwrap();
        let mut back = Vec::new();
        container::rebuild(Kind::Obt, &mut Cursor::new(&new), &replace.bytes, &mut back).unwrap();
        let levels = open(&back, &["1", "1", "1"]);
        assert_eq!(levels[2].plain(), b"leaf one, packed");
        assert_eq!(levels[1].plain(), inner, "the inner OBT restored exactly");
        assert_eq!(back, top, "the whole file restored exactly");
    }

    #[test]
    fn obt_replace_and_grow_keep_gaps() {
        let b = sample();
        let old = listed(&b);
        // grow the first (LZ11) member: the others move, keep their bytes and flags
        let grown = lz11_unpadded(&[b'q'; 777]);
        let new = rebuilt(&b, &[("0", &grown)]).unwrap();
        assert_eq!(detect(&new), Some(Kind::Obt));
        let after = listed(&new);
        let mut padded = grown.clone();
        padded.resize(padded.len().div_ceil(4) * 4, 0);
        assert_eq!(stored(&new, &after[0]), padded, "zero-padded to 4");
        for i in 1..3 {
            assert_eq!(stored(&new, &after[i]), stored(&b, &old[i]), "member {i}");
        }
        let mut end = 36;
        for (i, m) in after.iter().enumerate() {
            assert_eq!(u32_at(&new, i * 12) as u64, m.range.start);
            assert_eq!(u32_at(&new, i * 12 + 4) as u64, m.len());
            assert_eq!(
                u32_at(&new, i * 12 + 8),
                u32_at(&b, i * 12 + 8),
                "flag kept"
            );
            assert_eq!(m.range.start, end);
            end = m.range.end;
        }
        assert_eq!(end, new.len() as u64);
        // a raw member shrinks to an odd size, with nothing padded
        let new = rebuilt(&b, &[("1", b"abc")]).unwrap();
        let after = listed(&new);
        assert_eq!(stored(&new, &after[1]), b"abc");
        assert_eq!(after[2].range.start, after[1].range.end);
        assert_eq!(stored(&new, &after[2]), stored(&b, &old[2]));
        // refused: an LZ11 member that is no stream, an empty member, junk after a stream
        assert!(rebuilt(&b, &[("0", b"raw bytes")]).is_err());
        assert!(rebuilt(&b, &[("2", b"\x11")]).is_err());
        assert!(rebuilt(&b, &[("1", b"")]).is_err());
        let mut junk = lz11_unpadded(b"abcdef");
        junk.extend([0, 0, 0, 0]);
        assert!(rebuilt(&b, &[("0", &junk)]).is_err());
        // too large for the limit
        let mut out = Vec::new();
        let big = BTreeMap::from([("1".to_string(), vec![1u8; 1000])]);
        let err = container::rebuild_within(Kind::Obt, &mut Cursor::new(&b), &big, &mut out, 200);
        assert!(err.unwrap_err().to_string().contains("larger than"));
        assert!(out.is_empty());
    }

    fn lz11_unpadded(plain: &[u8]) -> Vec<u8> {
        crate::lz11::compress(plain)
    }

    #[test]
    fn obt_strict_check_rejects_tables() {
        let good = sample();
        let put = |at: usize, v: u32| {
            let mut h = good.clone();
            h[at..at + 4].copy_from_slice(&v.to_le_bytes());
            h
        };
        let first = u32_at(&good, 4);
        let mut no_0x11 = good.clone();
        no_0x11[36] = 0x10;
        let mut past = good.clone();
        past.push(0);
        let mut counted = vec![0u8; 4];
        counted[..4].copy_from_slice(&3u32.to_le_bytes());
        counted.extend(&good);
        for (why, b) in [
            ("a table of 0", put(0, 0)),
            ("a table off 12", put(0, 35)),
            ("a table past the end", put(0, good.len() as u32 + 12)),
            ("a gap after member 0", put(12, 36 + first + 1)),
            ("an overlap", put(12, 36 + first - 1)),
            ("a size of 0", put(4, 0)),
            ("flag 2", put(8, 2)),
            ("a last end short of the file", past),
            ("a size past the end", put(28, 0xFFFF_FFF0)),
            ("an LZ11 member not starting 0x11", no_0x11),
            ("a count before the table", counted),
            ("too many members", put(0, 12 * (MAX_MEMBERS as u32 + 1))),
            ("a big-endian table", {
                let mut h = good.clone();
                h[..4].copy_from_slice(&36u32.to_be_bytes());
                h
            }),
        ] {
            assert!(!is_obt(&b, b.len() as u64, true), "{why}");
            assert_eq!(detect(&b), None, "{why}");
            assert!(read_head(&b, b.len() as u64).is_err(), "{why}");
            assert!(rebuilt(&b, &[]).is_err(), "{why}");
        }
        // a one-member raw table is only a hint's OBT
        for size in [1usize, 5, 100] {
            let weak = obt_bytes(&[(0, &vec![0xAB; size])]);
            assert!(!is_obt(&weak, weak.len() as u64, false));
            assert!(is_obt(&weak, weak.len() as u64, true));
            assert_eq!(detect(&weak), None);
            assert_eq!(listed(&weak).len(), 1, "once told, it lists");
        }
        // an all-raw table of two or more members counts on its own (a documented choice: the
        // second entry's running offset already constrains it, and the survey measured no false
        // positive without the 0x11 rule)
        let raw = obt_bytes(&[(0, b"one"), (0, b"two")]);
        assert_eq!(detect(&raw), Some(Kind::Obt));
        // a one-member LZ11 table counts on its own
        let one = obt_bytes(&[(1, &obt_lz11(b"one"))]);
        assert_eq!(detect(&one), Some(Kind::Obt));
    }

    /// A small xorshift generator, so the test needs no dependency.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    #[test]
    fn obt_tables_off_by_one_are_refused() {
        let mut rng = Rng(0x0B70_0FF1_2026_1128);
        for _ in 0..10_000 {
            let n = 1 + (rng.next() % 40) as usize;
            let sizes: Vec<usize> = (0..n).map(|_| 1 + (rng.next() % 64) as usize).collect();
            let members: Vec<Vec<u8>> = sizes.iter().map(|&k| vec![0x5A; k]).collect();
            let good = obt_bytes(&members.iter().map(|m| (0, &m[..])).collect::<Vec<_>>());
            if n > 1 {
                assert!(is_obt(&good, good.len() as u64, false));
            }
            // one offset or size one off, up or down
            let field = (rng.next() % (2 * n as u64)) as usize;
            let at = (field / 2) * ENTRY + (field % 2) * 4;
            let v = u32_at(&good, at);
            let bad = if rng.next() % 2 == 0 || v == 1 {
                v + 1
            } else {
                v - 1
            };
            let mut b = good.clone();
            b[at..at + 4].copy_from_slice(&bad.to_le_bytes());
            assert!(
                !is_obt(&b, b.len() as u64, true),
                "{n} members, field {field}"
            );
            assert!(read_head(&b, b.len() as u64).is_err());
        }
    }

    #[test]
    fn obt_random_buffers_no_false_positive() {
        let mut rng = Rng(0x0B70_2026_1128_0003);
        let mut hits = 0;
        for k in 0..100_000 {
            let len = 12 + (rng.next() % 4085) as usize;
            let mut b: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
            if k % 2 == 1 {
                // little-endian small ints: 0, 1, below 256, below the length
                for w in b.chunks_exact_mut(4) {
                    let v = match rng.next() % 4 {
                        0 => 0,
                        1 => 1,
                        2 => rng.next() % 256,
                        _ => rng.next() % len as u64,
                    } as u32;
                    w.copy_from_slice(&v.to_le_bytes());
                }
            }
            hits += usize::from(detect(&b).is_some_and(|k| k == Kind::Obt));
            // a plausible one-entry raw header: an OBT by construction, but no hint, so none
            let mut weak = b.clone();
            weak[..4].copy_from_slice(&12u32.to_le_bytes());
            weak[4..8].copy_from_slice(&(len as u32 - 12).to_le_bytes());
            weak[8..12].copy_from_slice(&0u32.to_le_bytes());
            assert_eq!(container::detect(&weak, len as u64), None);
        }
        assert_eq!(hits, 0);
    }

    #[test]
    fn obt_every_prefix() {
        let (top, _, _) = deep();
        let len = top.len() as u64;
        let table = 3 * ENTRY;
        for cut in 0..top.len() {
            let part = &top[..cut];
            assert_eq!(detect(part), None, "cut {cut} as a whole file");
            assert!(read_head(part, cut as u64).is_err(), "cut {cut}");
            assert!(
                container::list(Kind::Obt, &mut Cursor::new(part), cut as u64).is_err(),
                "cut {cut}"
            );
            let mut out = Vec::new();
            let none = BTreeMap::new();
            assert!(
                container::rebuild(Kind::Obt, &mut Cursor::new(part), &none, &mut out).is_err()
            );
            // as the head of the whole file: an OBT once it holds the table
            let as_head = container::detect(part, len);
            assert_eq!(as_head.is_some(), cut >= table, "cut {cut} as a head");
        }
    }

    #[test]
    fn obt_numbered_segments() {
        let b = sample();
        let members = listed(&b);
        let segments: Vec<&str> = members.iter().map(|m| m.segment.as_str()).collect();
        assert_eq!(segments, ["0", "1", "2"]);
        assert_eq!(container::find(Kind::Obt, &members, "1"), Some(&members[1]));
        assert_eq!(
            container::find(Kind::Obt, &members, "01"),
            Some(&members[1])
        );
        assert_eq!(container::find(Kind::Obt, &members, "3"), None);
        assert_eq!(container::find(Kind::Obt, &members, "a"), None);
        assert_eq!(container::find(Kind::Obt, &members, ""), None);
        let n = b.len() as u64;
        let (found, padding) =
            container::lookup(Kind::Obt, &mut Cursor::new(&b), n, &["2", "0"], "f").unwrap();
        assert_eq!(
            (found, padding),
            (vec![members[2].clone(), members[0].clone()], 0)
        );
        let err = container::lookup(Kind::Obt, &mut Cursor::new(&b), n, &["7"], "f").unwrap_err();
        assert!(matches!(err, ArchiveError::Missing(_)), "{err}");
        assert!(rebuilt(&b, &[("3", b"x")]).is_err(), "no member 3");
        assert!(rebuilt(&b, &[("x", b"x")]).is_err());
        assert!(
            rebuilt(&b, &[("1", b"one"), ("01", b"two")]).is_err(),
            "two spellings of one member"
        );
        assert_eq!(Kind::Obt.name(), "OBT");
    }
}
