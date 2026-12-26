//! Containers inside containers: [`open`] follows an address's segments level by level, each
//! segment read against the container actually found at that level (so a DARC member named
//! `0012` stays a name). [`apply_members`] writes bottom-up: the innermost container rebuilds
//! with its new member, is packed again if it was packed, and becomes the replaced member of the
//! container above.
//!
//! Two bounds hold on hostile input. Nesting stops at [`MAX_DEPTH`] container levels, which also
//! stops a container that contains itself. What the levels hold in memory together is counted
//! against a [`Budget`], checked before each member is read or unpacked, so nothing past it is
//! allocated.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read, Seek};

use crate::container::{self, Kind, MAX_DEPTH, Member, Stated, Unpacked, mib};
use crate::wrap::{self, Progress, Wrap};
use crate::{ArchiveError, address, lzchain};

const WHAT: &str = "container";

fn too_deep(at: &str) -> ArchiveError {
    ArchiveError::format(
        WHAT,
        format!("{at} is nested deeper than {MAX_DEPTH} levels"),
    )
}

/// The bytes the levels of a walk may hold at once.
///
/// The top file is held outside it, so an operation's peak memory is a constant above the
/// budget, whatever the input: a write holds the top's stored bytes (at most 64 MiB, a larger one
/// is refused), its plain bytes when it is packed (64 MiB), a copy of an LZ chain, RZPK, OBT, SARC
/// or NARC top for its rebuild (64 MiB) and the rebuilt output (64 MiB) besides the levels'
/// 2 × `HELD` (256 MiB, `members`): about 512 MiB. A walk holds the top's stored and plain
/// bytes (64 + 64 MiB) besides its levels (at most `HELD`, 128 MiB): about
/// 256 MiB, plus what one member's decode holds for a moment.
#[derive(Debug)]
pub struct Budget {
    left: Cell<u64>,
    total: u64,
}

impl Budget {
    /// A budget of `bytes`.
    pub fn new(bytes: u64) -> Budget {
        Budget {
            left: Cell::new(bytes),
            total: bytes,
        }
    }

    /// The bytes still free.
    pub fn left(&self) -> u64 {
        self.left.get()
    }

    /// Takes `n` bytes for good (until [`give`](Self::give)), refused past the budget.
    fn take(&self, n: u64, at: &str) -> Result<(), ArchiveError> {
        if n > self.left.get() {
            return Err(ArchiveError::format(
                WHAT,
                format!(
                    "{at}: the levels on the way would hold more than {}",
                    mib(self.total)
                ),
            ));
        }
        self.left.set(self.left.get() - n);
        Ok(())
    }

    fn give(&self, n: u64) {
        self.left.set(self.left.get() + n);
    }

    /// Takes `n` bytes while the returned hold lives.
    fn hold(&self, n: u64, at: &str) -> Result<Hold<'_>, ArchiveError> {
        self.take(n, at)?;
        Ok(Hold { budget: self, n })
    }
}

/// Bytes taken from a [`Budget`], given back when it is dropped.
struct Hold<'a> {
    budget: &'a Budget,
    n: u64,
}

impl Drop for Hold<'_> {
    fn drop(&mut self) {
        self.budget.give(self.n);
    }
}

/// The bounds of a walk: the largest member (stored or unpacked) and rebuilt container, what
/// the levels may hold together, and the progress of a write.
#[derive(Clone, Copy)]
pub struct Bounds<'a> {
    pub max: u64,
    pub budget: &'a Budget,
    pub progress: Progress<'a>,
}

/// A member opened along an address: one per level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Level {
    /// The container holding the member.
    pub kind: Kind,
    pub member: Member,
    /// Its bytes as the container stores them.
    pub stored: Vec<u8>,
    /// How they are packed.
    pub wrap: Option<Wrap>,
    /// Its unpacked bytes when it is packed (else they are `stored`).
    unpacked: Option<Vec<u8>>,
}

impl Level {
    /// Its bytes unpacked: the container of the next level, or what the address names.
    pub fn plain(&self) -> &[u8] {
        self.unpacked.as_deref().unwrap_or(&self.stored)
    }

    /// [`plain`](Self::plain), owned.
    pub fn into_plain(self) -> Vec<u8> {
        self.unpacked.unwrap_or(self.stored)
    }

    /// The bytes it holds.
    fn held(&self) -> u64 {
        (self.stored.len() + self.unpacked.as_ref().map_or(0, Vec::len)) as u64
    }
}

/// The bytes all of `levels` hold.
pub fn held(levels: &[Level]) -> u64 {
    levels.iter().map(Level::held).sum()
}

/// Unpacks `stored` (a member of a container whose members carry `padding` bytes, its table
/// saying `stated` of it) when it is packed, its plain size checked against `b` from its header
/// before anything is unpacked. The bytes taken stay taken. A member its table says is packed
/// but that holds nothing is packed with that codec and empty: bytes written to it are packed
/// again, and [`container::stored_as`] decides how they are stored.
fn unpack_within(
    padding: usize,
    stated: Stated,
    stored: &[u8],
    b: &Bounds,
    at: &str,
) -> Result<(Option<Wrap>, Option<Vec<u8>>), ArchiveError> {
    if let (Stated::Packed(w), true) = (stated, stored.is_empty()) {
        return Ok((Some(w), Some(Vec::new())));
    }
    // bounded by what the budget has left, so a sound stream is decoded in one walk and a
    // claim past it is refused before anything is unpacked
    let room = b.max.min(b.budget.left());
    let (w, plain) = match container::unpack_member(padding, stated, stored, room)? {
        Unpacked::Plain => return Ok((None, None)),
        Unpacked::TooLarge(_, n) if n > b.max => {
            return Err(ArchiveError::format(
                WHAT,
                format!("{at} unpacks to more than {}", mib(b.max)),
            ));
        }
        Unpacked::TooLarge(_, n) => {
            // past what is left: the budget's own refusal
            b.budget.take(n, at)?;
            b.budget.give(n);
            return Err(ArchiveError::format(
                WHAT,
                format!("{at} unpacks to more than the memory left"),
            ));
        }
        Unpacked::Packed(w, plain) => (w, plain),
    };
    // a bare zlib member states no size: its stream ending exactly was the check
    let n = match w {
        Wrap::Zlib => plain.len() as u64,
        _ => wrap::unpacked_len(w, stored).unwrap_or(0),
    };
    if plain.len() as u64 != n {
        return Err(ArchiveError::format(
            WHAT,
            format!("{at} unpacks to a size its header does not give"),
        ));
    }
    b.budget.take(n, at)?;
    Ok((Some(w), Some(plain)))
}

/// The member `segment` of the container `kind` read from `src` (`len` bytes), its bytes taken
/// from the budget; `up` names the container in errors.
fn open_member(
    kind: Kind,
    src: &mut (impl Read + Seek),
    len: u64,
    segment: &str,
    b: &Bounds,
    up: &str,
) -> Result<Level, ArchiveError> {
    let here = format!("{up}{}{segment}", address::JOIN);
    let (mut found, padding) = container::lookup(kind, src, len, &[segment], up)?;
    let member = found.remove(0);
    if member.len() > b.max {
        return Err(ArchiveError::format(
            WHAT,
            format!("{here} is larger than {}", mib(b.max)),
        ));
    }
    b.budget.take(member.len(), &here)?;
    let read = container::read(kind, src, &member).and_then(|stored| {
        Ok((
            unpack_within(padding, member.stated, &stored, b, &here)?,
            stored,
        ))
    });
    let ((wrap, unpacked), stored) = read.inspect_err(|_| b.budget.give(member.len()))?;
    Ok(Level {
        kind,
        member,
        stored,
        wrap,
        unpacked,
    })
}

/// Follows `segments` from the container `kind` read from `src` (`len` bytes): one level each,
/// a level's container the plain bytes of the level before. With `keep` every level is kept and
/// stays counted against the budget; without, each level is dropped once the next is open.
fn walk(
    kind: Kind,
    src: &mut (impl Read + Seek),
    len: u64,
    segments: &[String],
    b: &Bounds,
    at: &str,
    keep: bool,
) -> Result<Vec<Level>, ArchiveError> {
    let mut up = at.to_string();
    let mut levels: Vec<Level> = Vec::new();
    let done = |levels: &Vec<Level>| b.budget.give(held(levels));
    for (depth, segment) in segments.iter().enumerate() {
        let opened = if depth >= MAX_DEPTH {
            Err(too_deep(&format!("{up}{}{segment}", address::JOIN)))
        } else {
            match levels.last() {
                None => open_member(kind, src, len, segment, b, &up),
                Some(prev) => {
                    let plain = prev.plain();
                    let n = plain.len() as u64;
                    match container::detect_whole(plain, None, Some(prev.kind)) {
                        None => Err(container::none_found(&up)),
                        Some((inner, chain)) => {
                            // a chain found by its full check is not scanned again to list it
                            let _known = lzchain::known(chain.as_ref());
                            open_member(inner, &mut Cursor::new(plain), n, segment, b, &up)
                        }
                    }
                }
            }
        };
        let next = opened.inspect_err(|_| done(&levels))?;
        if !keep {
            done(&levels);
            levels.clear();
        }
        levels.push(next);
        up = format!("{up}{}{segment}", address::JOIN);
    }
    Ok(levels)
}

/// The members `segments` name, level by level, from the container `kind` read from `src` (`len`
/// bytes): each member at most `b.max` long stored or unpacked, all levels together within
/// `b.budget`, which they stay counted against (a second walk sharing the budget gets the rest).
/// `at` (the top file) names them in errors.
pub fn open(
    kind: Kind,
    src: &mut (impl Read + Seek),
    len: u64,
    segments: &[String],
    b: &Bounds,
    at: &str,
) -> Result<Vec<Level>, ArchiveError> {
    walk(kind, src, len, segments, b, at, true)
}

/// [`open`] keeping only the last level: each level is dropped once the next one is open, and
/// nothing stays counted against the budget.
pub fn open_last(
    kind: Kind,
    src: &mut (impl Read + Seek),
    len: u64,
    segments: &[String],
    b: &Bounds,
    at: &str,
) -> Result<Option<Level>, ArchiveError> {
    let mut levels = walk(kind, src, len, segments, b, at, false)?;
    b.budget.give(held(&levels));
    Ok(levels.pop())
}

/// Changes below one member: its new plain bytes, and changes to its own members (made on top of
/// the new bytes, if there are any).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Edit {
    pub bytes: Option<Vec<u8>>,
    pub members: BTreeMap<String, Edit>,
}

impl Edit {
    /// Sets the new plain bytes of the member that `segments` name below this one (this one
    /// itself when there are none).
    pub fn set(&mut self, segments: &[String], bytes: Vec<u8>) {
        match segments.split_first() {
            None => self.bytes = Some(bytes),
            Some((first, rest)) => self
                .members
                .entry(first.clone())
                .or_default()
                .set(rest, bytes),
        }
    }
}

/// What [`apply_members`] gives: the new stored bytes of the members that change, and for those
/// whose table says how they are stored ([`Member::stated`], a BG4's bit 31), how the new bytes
/// are: a BG4 member BLZ could not shrink is stored [`Stated::Plain`], whatever its bytes look
/// like. A rebuild takes both ([`container::rebuild_stated`]). `raw` names (by full address)
/// every level, at this depth or below, that was BLZ-packed and is now stored as it is because
/// BLZ could not shrink its new bytes: what a front end tells the user, found while writing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Written {
    pub bytes: BTreeMap<String, Vec<u8>>,
    pub stated: BTreeMap<String, Stated>,
    pub raw: BTreeSet<String>,
}

impl Written {
    /// Whether nothing changes.
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// The container `kind` read from `src` rebuilt with these members, refused past `max`.
    pub fn rebuild(
        &self,
        kind: Kind,
        src: &mut (impl Read + Seek),
        out: &mut impl std::io::Write,
        max: u64,
    ) -> Result<(), ArchiveError> {
        container::rebuild_stated(kind, src, &self.bytes, &self.stated, out, max)
    }
}

/// The new w stored bytes of the members that `edits` change in the container `kind` read from
/// `src` (`len` bytes), keyed by each member's own segment ([`Member::segment`]); members whose
/// content stays are left out. Two spellings of one member (`0001` and `1`) are refused. `depth`
/// is this container's level (1 for the top file); `b` bounds every member and rebuilt container
/// below and what the levels below hold, and reports the members done; `at` names the container
/// in errors.
pub fn apply_members(
    kind: Kind,
    src: &mut (impl Read + Seek),
    len: u64,
    edits: &BTreeMap<String, Edit>,
    depth: usize,
    b: &Bounds,
    at: &str,
) -> Result<Written, ArchiveError> {
    let mut out = Written::default();
    let Some(first) = edits.keys().next() else {
        return Ok(out);
    };
    if depth > MAX_DEPTH {
        return Err(too_deep(&format!("{at}{}{first}", address::JOIN)));
    }
    let segments: Vec<&str> = edits.keys().map(String::as_str).collect();
    let (members, padding) = container::lookup(kind, src, len, &segments, at)?;
    let mut seen: BTreeMap<&str, &str> = BTreeMap::new();
    for (m, segment) in members.iter().zip(&segments) {
        if let Some(other) = seen.insert(&m.segment, segment) {
            return Err(ArchiveError::format(
                WHAT,
                format!("{at}: {other} and {segment} name the same member"),
            ));
        }
    }
    let total = members.len() as u64;
    for (i, ((m, segment), edit)) in members
        .iter()
        .zip(&segments)
        .zip(edits.values())
        .enumerate()
    {
        if !(b.progress)(i as u64, total) {
            return Err(ArchiveError::Cancelled);
        }
        let here = format!("{at}{}{segment}", address::JOIN);
        if m.len() > b.max {
            return Err(ArchiveError::format(
                WHAT,
                format!("{here} is larger than {}", mib(b.max)),
            ));
        }
        let _stored_hold = b.budget.hold(m.len(), &here)?;
        let stored = container::read(kind, src, m)?;
        let made = apply(
            kind,
            &stored,
            padding,
            m.stated,
            edit,
            depth,
            b,
            &here,
            &mut out.raw,
        )?;
        if let Some((new, how)) = made {
            if how == Some(Stated::Plain) && !new.is_empty() {
                // only a packed level is given a how: Plain is BLZ that could not shrink (an
                // emptied member is plain too, but nothing was left unpacked)
                out.raw.insert(here.clone());
            }
            out.bytes.insert(m.segment.clone(), new);
            if let Some(how) = how.filter(|_| m.stated != Stated::Unsaid) {
                out.stated.insert(m.segment.clone(), how);
            }
        }
    }
    Ok(out)
}

/// The new stored bytes of a member stored as `stored` (in a container of kind `parent` at level
/// `depth`, whose members carry up to `padding` bytes, its table saying `stated` of it) once
/// `edit` is made, packed again as it
/// was, and how they are stored (see [`store`]); `None` when its content stays (packing anew may
/// give other bytes for the same content, so the content decides). `at` names it in errors; the
/// levels below it stored raw are added to `raw` ([`Written::raw`]).
#[allow(clippy::too_many_arguments)]
fn apply(
    parent: Kind,
    stored: &[u8],
    padding: usize,
    stated: Stated,
    edit: &Edit,
    depth: usize,
    b: &Bounds,
    at: &str,
    raw: &mut BTreeSet<String>,
) -> Result<Option<Stored>, ArchiveError> {
    let (wrap, unpacked) = unpack_within(padding, stated, stored, b, at)?;
    let _plain_hold = Hold {
        budget: b.budget,
        n: unpacked.as_ref().map_or(0, |p| p.len() as u64),
    };
    let plain: &[u8] = unpacked.as_deref().unwrap_or(stored);
    let mut new: Cow<[u8]> = match &edit.bytes {
        Some(bytes) if bytes.len() as u64 > b.max => {
            return Err(ArchiveError::format(
                WHAT,
                format!("{at} would be larger than {}", mib(b.max)),
            ));
        }
        Some(bytes) => Cow::Borrowed(bytes),
        None => Cow::Borrowed(plain),
    };
    let mut _rebuilt_hold = None;
    if !edit.members.is_empty() {
        let len = new.len() as u64;
        let (kind, chain) = container::detect_whole(&new, None, Some(parent))
            .ok_or_else(|| container::none_found(at))?;
        // the chain's full check serves its listing and its rebuild
        let _known = lzchain::known(chain.as_ref());
        let mut replace = apply_members(
            kind,
            &mut Cursor::new(&new[..]),
            len,
            &edit.members,
            depth + 1,
            b,
            at,
        )?;
        raw.append(&mut replace.raw);
        if !replace.is_empty() {
            // the new members and the rebuilt container: at most the old one and the new members
            let grown = len + replace.bytes.values().map(|v| v.len() as u64).sum::<u64>();
            _rebuilt_hold = Some(b.budget.hold(grown, at)?);
            let mut out = Vec::new();
            replace.rebuild(kind, &mut Cursor::new(&new[..]), &mut out, b.max)?;
            new = Cow::Owned(out);
        }
    }
    if *new == *plain {
        return Ok(None);
    }
    store(wrap, stored, new.into_owned(), padding, stated, b, at).map(Some)
}

/// A member's new stored bytes and how they are stored, where that is said ([`store`]).
type Stored = (Vec<u8>, Option<Stated>);

/// Plain bytes stored the way `wrap` says: packed again if they were packed, keeping the header
/// bytes of `original` (the old stored bytes) the codec keeps, and how they are stored: packed,
/// or [`Stated::Plain`] where BLZ could not shrink them (stored as they are); `None` for a plain
/// member, which keeps what its table says. A plain member must read back as written, so bytes
/// that would read as packed (with the container's `padding` and what its table says, `stated`)
/// are refused for it.
fn store(
    wrap: Option<Wrap>,
    original: &[u8],
    plain: Vec<u8>,
    padding: usize,
    stated: Stated,
    b: &Bounds,
    at: &str,
) -> Result<Stored, ArchiveError> {
    match wrap {
        Some(w) => {
            let n = plain.len();
            let packed = wrap::keep_header(w, original, wrap::pack_with(w, plain, b.progress)?);
            let how = container::stored_as(w, n, &packed);
            Ok((packed, Some(how)))
        }
        None => match container::member_wrap(padding, stated, &plain) {
            Some(w) => Err(ArchiveError::format(
                WHAT,
                format!(
                    "{at}: these bytes would read as {}-packed; a plain member cannot hold them",
                    w.name()
                ),
            )),
            None => Ok((plain, None)),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{darc_bytes, garc_bytes, pack_bytes};
    use crate::{lz10, lz11};

    #[test]
    fn a_packed_blz_member_is_unpacked_in_one_walk_within_the_budget() {
        let plain = b"nested member text, nested member text ".repeat(60);
        let stored = crate::testing::blz_bytes(&plain);
        let budget = Budget::new(1 << 20);
        let (walks, _) = wrap::decoded_so_far();
        let got = unpack_within(
            0,
            Stated::Packed(Wrap::Blz),
            &stored,
            &bounds(1 << 20, &budget),
            "m",
        );
        assert_eq!(got.unwrap(), (Some(Wrap::Blz), Some(plain.clone())));
        assert_eq!(wrap::decoded_so_far().0 - walks, 1, "one walk");
        assert_eq!(
            budget.left(),
            (1 << 20) - plain.len() as u64,
            "its plain bytes taken"
        );
        // past the budget: refused, nothing taken; past the bound: refused as larger
        let small = Budget::new(16);
        let err = unpack_within(
            0,
            Stated::Packed(Wrap::Blz),
            &stored,
            &bounds(1 << 20, &small),
            "m",
        );
        assert!(err.is_err());
        assert_eq!(small.left(), 16);
        let err = unpack_within(
            0,
            Stated::Packed(Wrap::Blz),
            &stored,
            &bounds(16, &budget),
            "m",
        );
        assert!(
            err.unwrap_err()
                .to_string()
                .contains("unpacks to more than")
        );
        // a plain member whose last bytes look like a BLZ footer is no BLZ, whatever the budget
        // (its first token a copy past the end)
        let mut fake = vec![0u8; 4096];
        fake[4095] = 0x80;
        fake.extend(((4096u32 + 8) | (8 << 24)).to_le_bytes());
        fake.extend(4096u32.to_le_bytes());
        assert!(!crate::blz::is_blz(&fake) && crate::blz::footer_of(&fake).is_some());
        let got = unpack_within(0, Stated::Unsaid, &fake, &bounds(1 << 20, &small), "m");
        assert_eq!(got.unwrap(), (None, None));
        assert_eq!(small.left(), 16);
    }

    fn bounds(max: u64, budget: &Budget) -> Bounds<'_> {
        Bounds {
            max,
            budget,
            progress: &wrap::no_progress,
        }
    }

    fn segs(s: &[&str]) -> Vec<String> {
        s.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn open_and_apply_walk_nested_and_packed_levels() {
        let inner = darc_bytes(&[("a.bin", b"deep".to_vec())]);
        let pack = pack_bytes(b"PK", 4, &[b"first", &lz10::compress(&inner)]);
        let top = garc_bytes(0x0400, 4, &[vec![(0, lz11::compress(&pack), 0)]]);
        let path = segs(&["0000", "1", "a.bin"]);
        let len = top.len() as u64;
        let budget = Budget::new(1 << 20);
        let b = bounds(1 << 20, &budget);
        let levels = open(Kind::Garc, &mut Cursor::new(&top), len, &path, &b, "f").unwrap();
        assert_eq!(levels.len(), 3);
        assert_eq!(levels[0].wrap, Some(Wrap::Lz11));
        assert_eq!(levels[1].kind, Kind::Pack);
        assert_eq!(levels[2].kind, Kind::Darc);
        assert_eq!(levels[2].plain(), b"deep");
        assert_eq!(
            budget.left(),
            (1 << 20) - held(&levels),
            "the kept levels count"
        );
        drop(levels);
        let budget = Budget::new(1 << 20);
        let b = bounds(1 << 20, &budget);
        let last = open_last(Kind::Garc, &mut Cursor::new(&top), len, &path, &b, "f").unwrap();
        assert_eq!(last.unwrap().into_plain(), b"deep");
        assert_eq!(budget.left(), 1 << 20, "nothing stays counted");
        let mut edit = Edit::default();
        edit.set(&path, b"deeper and longer".to_vec());
        let replace = apply_members(
            Kind::Garc,
            &mut Cursor::new(&top),
            len,
            &edit.members,
            1,
            &b,
            "f",
        )
        .unwrap();
        assert_eq!(budget.left(), 1 << 20, "a write gives back what it held");
        let mut out = Vec::new();
        container::rebuild(Kind::Garc, &mut Cursor::new(&top), &replace.bytes, &mut out).unwrap();
        let new = open(
            Kind::Garc,
            &mut Cursor::new(&out),
            out.len() as u64,
            &path,
            &b,
            "f",
        )
        .unwrap();
        assert_eq!(new[2].plain(), b"deeper and longer");
        assert_eq!(new[1].wrap, Some(Wrap::Lz10), "packed again with its codec");
        // the same content is no change
        let mut same = Edit::default();
        same.set(&path, b"deep".to_vec());
        let budget = Budget::new(1 << 20);
        let b = bounds(1 << 20, &budget);
        let none = apply_members(
            Kind::Garc,
            &mut Cursor::new(&top),
            len,
            &same.members,
            1,
            &b,
            "f",
        )
        .unwrap();
        assert!(none.is_empty());
        // a member that holds no container cannot be walked into
        let wrong = segs(&["0000", "0", "x"]);
        let err = open(Kind::Garc, &mut Cursor::new(&top), len, &wrong, &b, "f").unwrap_err();
        assert!(
            matches!(&err, ArchiveError::Missing(m) if m == "f::0000::0: no container found (GARC, pack, SARC, NARC, DARC, OBT, BG4, RZPK, LCPK, GF model pack, 2D bundle, FARC, LZ chain or CPK)")
        );
        assert_eq!(
            budget.left(),
            1 << 20,
            "a failed walk gives back what it took"
        );
    }

    /// A DARC of `size` bytes whose one file is the whole DARC.
    fn self_containing(size: usize) -> Vec<u8> {
        let mut darc = darc_bytes(&[("a", vec![7; size - 0x40])]);
        let file = 0x1C + 12;
        let len = darc.len() as u32;
        darc[file + 4..file + 8].copy_from_slice(&0u32.to_le_bytes());
        darc[file + 8..file + 12].copy_from_slice(&len.to_le_bytes());
        darc
    }

    #[test]
    fn a_self_containing_darc_stops_at_the_budget() {
        let darc = self_containing(600);
        let n = darc.len() as u64;
        let budget = Budget::new(3 * n);
        let b = bounds(1 << 20, &budget);
        let cur = || Cursor::new(darc.as_slice());
        // three levels fit, the fourth is refused before it is read
        assert!(open(Kind::Darc, &mut cur(), n, &segs(&["a"; 3]), &b, "s").is_ok());
        let budget = Budget::new(3 * n);
        let b = bounds(1 << 20, &budget);
        let err = open(Kind::Darc, &mut cur(), n, &segs(&["a"; 4]), &b, "s").unwrap_err();
        assert!(err.to_string().contains("would hold more than"), "{err}");
        assert_eq!(budget.left(), 3 * n);
        // dropping each level on the way, a reader goes all eight deep
        assert!(open_last(Kind::Darc, &mut cur(), n, &segs(&["a"; 8]), &b, "s").is_ok());
        // and a write is held to the budget too
        let mut edit = Edit::default();
        edit.set(&segs(&["a"; 4]), b"x".to_vec());
        let err = apply_members(Kind::Darc, &mut cur(), n, &edit.members, 1, &b, "s").unwrap_err();
        assert!(err.to_string().contains("would hold more than"), "{err}");
        assert_eq!(budget.left(), 3 * n);
    }

    #[test]
    fn lz11_inflated_levels_are_refused_before_they_are_unpacked() {
        // each level a pack holding the next, LZ11-packed: a few bytes stored, 3,000 unpacked
        let x0 = pack_bytes(b"ZZ", 4, &[&[0u8; 3000]]);
        let x1 = pack_bytes(b"ZZ", 4, &[&lz11::compress(&x0)]);
        let x2 = pack_bytes(b"ZZ", 4, &[&lz11::compress(&x1)]);
        let n = x2.len() as u64;
        let path = segs(&["0", "0", "0"]);
        let cur = || Cursor::new(x2.as_slice());
        let budget = Budget::new(1 << 20);
        let b = bounds(1 << 20, &budget);
        let levels = open(Kind::Pack, &mut cur(), n, &path, &b, "z").unwrap();
        assert_eq!(levels[2].plain(), &[0u8; 3000][..]);
        // the unpacked size counts from the header, before anything is unpacked
        let budget = Budget::new(2000);
        let b = bounds(1 << 20, &budget);
        let err = open(Kind::Pack, &mut cur(), n, &path, &b, "z").unwrap_err();
        assert!(err.to_string().contains("z::0::0: the levels"), "{err}");
        let b = bounds(2000, &budget);
        let err = open(Kind::Pack, &mut cur(), n, &path, &b, "z").unwrap_err();
        assert!(err.to_string().contains("unpacks to more than"), "{err}");
        assert_eq!(budget.left(), 2000);
    }

    #[test]
    fn progress_can_stop_a_write() {
        let top = pack_bytes(b"PK", 4, &[&lz11::compress(b"packed packed"), b"b"]);
        let mut edit = Edit::default();
        edit.set(&segs(&["0"]), b"new new new".to_vec());
        let budget = Budget::new(1 << 20);
        let stop = |_: u64, _: u64| false;
        let b = Bounds {
            max: 1 << 20,
            budget: &budget,
            progress: &stop,
        };
        let n = top.len() as u64;
        let err = apply_members(
            Kind::Pack,
            &mut Cursor::new(&top),
            n,
            &edit.members,
            1,
            &b,
            "p",
        );
        assert!(matches!(err, Err(ArchiveError::Cancelled)));
    }
}
