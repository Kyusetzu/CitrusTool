//! One container model over GARC, Game Freak packs and DARC (SARC and NARC follow): each lists
//! its members, reads one and rebuilds itself with some of them replaced, keeping every other
//! member's bytes, order, gaps and padding. An unchanged container rebuilds byte-identical.
//!
//! Containers nest: a member, unpacked if it is LZ10- or LZ11-packed, may be a container again.
//! [`open`] follows an address's segments level by level, each segment read against the container
//! actually found at that level (so a DARC member named `0012` stays a name). [`apply`] writes
//! bottom-up: the innermost container rebuilds with its new member, is packed again if it was
//! packed, and becomes the replaced member of the container above. Nesting stops at
//! [`MAX_DEPTH`] container levels, which also stops a container that contains itself.

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::ops::Range;

use crate::wrap::{self, Wrap};
use crate::{ArchiveError, address, darc, garc, pack};

const WHAT: &str = "container";

/// The containers this crate opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Garc,
    Pack,
    /// Read from Task 5 on; [`detect`] does not return it yet.
    Sarc,
    /// Read from Task 6 on; [`detect`] does not return it yet.
    Narc,
    Darc,
}

impl Kind {
    /// The format's name, as the CLI and the GUI show it.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Garc => "GARC",
            Kind::Pack => "pack",
            Kind::Sarc => "SARC",
            Kind::Narc => "NARC",
            Kind::Darc => "DARC",
        }
    }
}

/// One member of a container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// The member as an address writes it: `0012`/`0012.1` (GARC), `3` (pack), its path (DARC).
    pub segment: String,
    /// Its stored bytes in the container (absolute offsets); a pack member's range carries its
    /// trailing padding.
    pub range: Range<u64>,
    /// Its name, for a named container.
    pub name: Option<String>,
}

impl Member {
    /// The length of its stored bytes.
    pub fn len(&self) -> u64 {
        self.range.end - self.range.start
    }

    /// Whether it stores no bytes (an empty slot).
    pub fn is_empty(&self) -> bool {
        self.range.is_empty()
    }

    /// Whether an address can name it: a name containing `::` cannot be told from two levels,
    /// so such a member opens only in its container's hex view.
    pub fn is_addressable(&self) -> bool {
        !self.segment.contains(address::JOIN)
    }
}

/// The most container levels an address goes through.
pub const MAX_DEPTH: usize = 8;

/// The most first bytes [`detect`] needs to see of a file: a pack's largest offset table.
pub const HEAD: usize = 4 + 4 * 0x10000;

/// The container whose first bytes are `head` and whose whole length is `len`, if it is one: GARC
/// and DARC by their magic (DARC with its byte-order mark), a pack by a table that fits it exactly
/// (`head` must hold the table: up to [`HEAD`] bytes, or the whole file).
pub fn detect(head: &[u8], len: u64) -> Option<Kind> {
    if head.starts_with(b"CRAG") {
        return Some(Kind::Garc);
    }
    if head.starts_with(b"darc") && head.get(4..6) == Some(&[0xFF, 0xFE][..]) {
        return Some(Kind::Darc);
    }
    let len = usize::try_from(len).ok()?;
    pack::pack_head(head, len).map(|_| Kind::Pack)
}

fn unsupported(kind: Kind) -> ArchiveError {
    ArchiveError::Unsupported(format!("a {}", kind.name()))
}

fn no_member(at: &str) -> ArchiveError {
    ArchiveError::format(WHAT, format!("{at} is no member"))
}

fn too_deep(at: &str) -> ArchiveError {
    ArchiveError::format(
        WHAT,
        format!("{at} is nested deeper than {MAX_DEPTH} levels"),
    )
}

/// `n` bytes as MiB, for messages.
fn mib(n: u64) -> String {
    format!("{} MiB", n.div_ceil(1 << 20))
}

/// The bytes of `range` in `r`, refused when they run past its end (nothing allocated then).
fn read_range(r: &mut (impl Read + Seek), range: Range<u64>) -> Result<Vec<u8>, ArchiveError> {
    let len = r.seek(SeekFrom::End(0))?;
    if range.start > range.end || range.end > len {
        return Err(ArchiveError::format(WHAT, "a member runs past the end"));
    }
    let n = usize::try_from(range.end - range.start)
        .map_err(|_| ArchiveError::format(WHAT, "a member too large"))?;
    r.seek(SeekFrom::Start(range.start))?;
    let mut b = vec![0u8; n];
    r.read_exact(&mut b)?;
    Ok(b)
}

/// All of `r`, refused when it is longer than `max`.
fn read_all(kind: Kind, r: &mut (impl Read + Seek), max: u64) -> Result<Vec<u8>, ArchiveError> {
    let len = r.seek(SeekFrom::End(0))?;
    if len > max {
        return Err(ArchiveError::format(
            WHAT,
            format!("the {} is larger than {}", kind.name(), mib(max)),
        ));
    }
    read_range(r, 0..len)
}

/// The members of the container `kind` read from `r` (`len` bytes long). Only the header and
/// tables are read; GARC sub-files come in entry order, pack members in index order, DARC files
/// in table order.
pub fn list(kind: Kind, r: &mut (impl Read + Seek), len: u64) -> Result<Vec<Member>, ArchiveError> {
    let first = |r: &mut _, n: u64| read_range(r, 0..n.min(len));
    match kind {
        Kind::Garc => {
            let g = garc::read_tables(r)?;
            let base = g.data_offset();
            Ok(g.entries
                .iter()
                .enumerate()
                .flat_map(|(e, entry)| {
                    entry.subs.iter().enumerate().map(move |(k, s)| Member {
                        segment: address::garc_segment(e, k),
                        range: base + s.start..base + s.start + s.length,
                        name: None,
                    })
                })
                .collect())
        }
        Kind::Pack => {
            let bad = || ArchiveError::format("pack", "no pack table");
            let n = pack::head_len(&first(r, 4)?).ok_or_else(bad)?;
            let head = first(r, n as u64)?;
            let whole = usize::try_from(len).map_err(|_| bad())?;
            let p = pack::pack_head(&head, whole).ok_or_else(bad)?;
            Ok(p.members
                .iter()
                .enumerate()
                .map(|(i, m)| Member {
                    segment: i.to_string(),
                    range: m.start as u64..m.end as u64,
                    name: None,
                })
                .collect())
        }
        Kind::Darc => {
            let bad = || ArchiveError::format("DARC", "no darc header");
            let n = darc::head_len(&first(r, 0x1C)?).ok_or_else(bad)?;
            let head = first(r, n as u64)?;
            let whole = usize::try_from(len).map_err(|_| bad())?;
            Ok(darc::files_head(&head, whole)?
                .into_iter()
                .map(|f| Member {
                    segment: f.path.clone(),
                    range: f.offset as u64..(f.offset + f.size) as u64,
                    name: Some(f.path),
                })
                .collect())
        }
        Kind::Sarc | Kind::Narc => Err(unsupported(kind)),
    }
}

/// The member of `members` (as [`list`] gave them for `kind`) that `segment` names: a GARC
/// segment by its entry and sub-file (`12`, `0012` and `0012.0` name the same), a pack's by its
/// index, a DARC's by its exact path.
pub fn find<'a>(kind: Kind, members: &'a [Member], segment: &str) -> Option<&'a Member> {
    match kind {
        Kind::Garc => {
            let want = address::garc_entry(segment)?;
            let at = members
                .binary_search_by_key(&want, |m| {
                    address::garc_entry(&m.segment).unwrap_or_default()
                })
                .ok()?;
            members.get(at)
        }
        Kind::Pack => members.get(address::number(segment)?),
        Kind::Darc | Kind::Sarc | Kind::Narc => members.iter().find(|m| m.segment == segment),
    }
}

/// The stored bytes of `m` (a member [`list`] gave for `kind`) from `r`.
pub fn read(kind: Kind, r: &mut (impl Read + Seek), m: &Member) -> Result<Vec<u8>, ArchiveError> {
    match kind {
        Kind::Sarc | Kind::Narc => Err(unsupported(kind)),
        _ => read_range(r, m.range.clone()),
    }
}

/// The container `kind` read from `src` written to `out` with the members in `replace` (keyed by
/// segment, as stored bytes) swapped in; see [`rebuild_within`].
pub fn rebuild(
    kind: Kind,
    src: &mut (impl Read + Seek),
    replace: &BTreeMap<String, Vec<u8>>,
    out: &mut impl Write,
) -> Result<(), ArchiveError> {
    rebuild_within(kind, src, replace, out, u64::MAX)
}

/// A writer that refuses to take more than `left` bytes.
struct Limited<'a, W: Write> {
    out: &'a mut W,
    left: u64,
    hit: bool,
}

impl<W: Write> Write for Limited<'_, W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if buf.len() as u64 > self.left {
            self.hit = true;
            return Err(std::io::Error::other("the limit is reached"));
        }
        self.left -= buf.len() as u64;
        self.out.write_all(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

/// [`rebuild`], refused when the result would be larger than `max`. A GARC streams its untouched
/// data from `src`; a pack or DARC (at most `max` bytes) is read whole. A pack's size is checked
/// before it is built. A key naming no member is an error.
pub fn rebuild_within(
    kind: Kind,
    src: &mut (impl Read + Seek),
    replace: &BTreeMap<String, Vec<u8>>,
    out: &mut impl Write,
    max: u64,
) -> Result<(), ArchiveError> {
    let too_large = |limit: u64| {
        ArchiveError::format(
            WHAT,
            format!("the {} would be larger than {}", kind.name(), mib(limit)),
        )
    };
    match kind {
        Kind::Garc => {
            src.seek(SeekFrom::Start(0))?;
            let g = garc::read_tables(src)?;
            let mut keyed = BTreeMap::new();
            for (segment, bytes) in replace {
                let key = address::garc_entry(segment)
                    .filter(|&(e, s)| g.sub(e, s).is_some())
                    .ok_or_else(|| no_member(segment))?;
                keyed.insert(key, bytes.clone());
            }
            let mut w = Limited {
                out,
                left: max,
                hit: false,
            };
            match garc::rewrite(src, &g, &keyed, &mut w) {
                Err(ArchiveError::Io(_)) if w.hit => Err(too_large(max)),
                done => done,
            }
        }
        Kind::Pack => {
            let b = read_all(kind, src, max)?;
            let p = pack::pack(&b).ok_or_else(|| ArchiveError::format("pack", "no pack table"))?;
            let mut keyed = BTreeMap::new();
            for (segment, bytes) in replace {
                let i = address::number(segment)
                    .filter(|&i| i < p.members.len())
                    .ok_or_else(|| no_member(segment))?;
                keyed.insert(i, bytes.clone());
            }
            let lens = keyed.iter().map(|(i, b)| (*i, b.len() as u64)).collect();
            let limit = max.min(u64::from(u32::MAX));
            if pack::rebuilt_len(&p, &lens) > limit {
                return Err(too_large(limit));
            }
            out.write_all(&pack::rebuild_pack(&b, &p, &keyed))?;
            Ok(())
        }
        Kind::Darc => {
            let mut b = read_all(kind, src, max)?;
            for (segment, bytes) in replace {
                let f = darc::files(&b)?
                    .into_iter()
                    .find(|f| f.path == *segment)
                    .ok_or_else(|| no_member(segment))?;
                b = darc::resized(&b, &f, bytes)?;
                if b.len() as u64 > max {
                    return Err(too_large(max));
                }
            }
            out.write_all(&b)?;
            Ok(())
        }
        Kind::Sarc | Kind::Narc => Err(unsupported(kind)),
    }
}

/// How far past its stream a packed member of a `kind` container may carry zero padding: a pack
/// member runs to the next one, so up to the pack's alignment (0 where [`wrap::detect`]'s own
/// slack applies).
fn padding(kind: Kind, members: &[Member]) -> usize {
    match kind {
        Kind::Pack => members
            .iter()
            .map(|m| 1usize << m.range.start.trailing_zeros().min(12))
            .min()
            .unwrap_or(0),
        _ => 0,
    }
}

/// A member's stored bytes unpacked, as its container's [`padding`] allows.
fn unwrap_in(padding: usize, stored: &[u8]) -> Result<(Option<Wrap>, Vec<u8>), ArchiveError> {
    if padding > 4 {
        wrap::unwrap_padded(stored, padding)
    } else {
        wrap::unwrap(stored)
    }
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
    /// Its bytes unpacked: the container of the next level, or what the address names.
    pub plain: Vec<u8>,
}

/// The member `segment` of the container `kind` read from `src` (`len` bytes), its stored bytes
/// at most `max` long; `at` names it in errors.
fn open_member(
    kind: Kind,
    src: &mut (impl Read + Seek),
    len: u64,
    segment: &str,
    max: u64,
    at: &str,
) -> Result<Level, ArchiveError> {
    let (member, padding) = match kind {
        // one sub-file straight from the tables: a GARC may hold 300,000 of them
        Kind::Garc => {
            let g = garc::read_tables(src)?;
            let (e, k) = address::garc_entry(segment).ok_or_else(|| no_member(at))?;
            let s = g.sub(e, k).ok_or_else(|| no_member(at))?;
            let start = g.data_offset() + s.start;
            let member = Member {
                segment: address::garc_segment(e, k),
                range: start..start + s.length,
                name: None,
            };
            (member, 0)
        }
        _ => {
            let members = list(kind, src, len)?;
            let member = find(kind, &members, segment).ok_or_else(|| no_member(at))?;
            (member.clone(), padding(kind, &members))
        }
    };
    if member.len() > max {
        return Err(ArchiveError::format(
            WHAT,
            format!("{at} is larger than {}", mib(max)),
        ));
    }
    let stored = read(kind, src, &member)?;
    let (wrap, plain) = unwrap_in(padding, &stored)?;
    Ok(Level {
        kind,
        member,
        stored,
        wrap,
        plain,
    })
}

/// The members `segments` name, level by level, from the container `kind` read from `src` (`len`
/// bytes): each member's stored bytes at most `max` long, each level's container the plain bytes
/// of the level before. `at` (the top file) names them in errors. Only the members on the way
/// are held.
pub fn open(
    kind: Kind,
    src: &mut (impl Read + Seek),
    len: u64,
    segments: &[String],
    max: u64,
    at: &str,
) -> Result<Vec<Level>, ArchiveError> {
    let mut here = at.to_string();
    let mut levels: Vec<Level> = Vec::new();
    for (depth, segment) in segments.iter().enumerate() {
        let up = here.clone();
        here = format!("{here}{}{segment}", address::JOIN);
        if depth >= MAX_DEPTH {
            return Err(too_deep(&here));
        }
        let next = match levels.last() {
            None => open_member(kind, src, len, segment, max, &here)?,
            Some(prev) => {
                let n = prev.plain.len() as u64;
                let inner = detect(&prev.plain, n).ok_or_else(|| {
                    ArchiveError::format(WHAT, format!("{up} holds no container"))
                })?;
                open_member(
                    inner,
                    &mut Cursor::new(prev.plain.as_slice()),
                    n,
                    segment,
                    max,
                    &here,
                )?
            }
        };
        levels.push(next);
    }
    Ok(levels)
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

/// The new stored bytes of the members that `edits` change in the container `kind` read from
/// `src` (`len` bytes), keyed by segment; members whose content stays are left out. `depth` is
/// this container's level (1 for the top file), `max` bounds every member and every rebuilt
/// container below, `at` names the container in errors.
pub fn apply_members(
    kind: Kind,
    src: &mut (impl Read + Seek),
    len: u64,
    edits: &BTreeMap<String, Edit>,
    depth: usize,
    max: u64,
    at: &str,
) -> Result<BTreeMap<String, Vec<u8>>, ArchiveError> {
    let mut out = BTreeMap::new();
    if edits.is_empty() {
        return Ok(out);
    }
    let first = format!(
        "{at}{}{}",
        address::JOIN,
        edits.keys().next().unwrap_or(&String::new())
    );
    if depth > MAX_DEPTH {
        return Err(too_deep(&first));
    }
    let members = list(kind, src, len)?;
    let padding = padding(kind, &members);
    for (segment, edit) in edits {
        let here = format!("{at}{}{segment}", address::JOIN);
        let m = find(kind, &members, segment).ok_or_else(|| no_member(&here))?;
        if m.len() > max {
            return Err(ArchiveError::format(
                WHAT,
                format!("{here} is larger than {}", mib(max)),
            ));
        }
        let stored = read(kind, src, m)?;
        if let Some(new) = apply(&stored, padding, edit, depth, max, &here)? {
            out.insert(segment.clone(), new);
        }
    }
    Ok(out)
}

/// The new stored bytes of a member stored as `stored` (in a container at level `depth`, whose
/// members carry up to `padding` bytes) once `edit` is made, packed again as it was; `None` when
/// its content stays (packing anew may give other bytes for the same content, so the content
/// decides). `at` names it in errors.
fn apply(
    stored: &[u8],
    padding: usize,
    edit: &Edit,
    depth: usize,
    max: u64,
    at: &str,
) -> Result<Option<Vec<u8>>, ArchiveError> {
    let (wrap, plain) = unwrap_in(padding, stored)?;
    let mut new = match &edit.bytes {
        Some(b) if b.len() as u64 > max => {
            return Err(ArchiveError::format(
                WHAT,
                format!("{at} would be larger than {}", mib(max)),
            ));
        }
        Some(b) => b.clone(),
        None => plain.clone(),
    };
    if !edit.members.is_empty() {
        let len = new.len() as u64;
        let kind = detect(&new, len)
            .ok_or_else(|| ArchiveError::format(WHAT, format!("{at} holds no container")))?;
        let replace = apply_members(
            kind,
            &mut Cursor::new(new.as_slice()),
            len,
            &edit.members,
            depth + 1,
            max,
            at,
        )?;
        if !replace.is_empty() {
            let mut out = Vec::new();
            rebuild_within(
                kind,
                &mut Cursor::new(new.as_slice()),
                &replace,
                &mut out,
                max,
            )?;
            new = out;
        }
    }
    if new == plain {
        return Ok(None);
    }
    store(wrap, new, padding, at).map(Some)
}

/// Plain bytes stored the way `wrap` says: packed again if they were packed. A plain member must
/// read back as written, so bytes that would read as packed (with the container's `padding`) are
/// refused for it.
fn store(
    wrap: Option<Wrap>,
    plain: Vec<u8>,
    padding: usize,
    at: &str,
) -> Result<Vec<u8>, ArchiveError> {
    match wrap {
        Some(w) => Ok(wrap::pack(w, plain)),
        None => match wrap::detect_padded(&plain, padding) {
            Some(w) => Err(ArchiveError::format(
                WHAT,
                format!(
                    "{at}: these bytes would read as {}-packed; a plain member cannot hold them",
                    w.name()
                ),
            )),
            None => Ok(plain),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{darc_bytes, garc_bytes, pack_bytes};
    use crate::{lz10, lz11};

    fn listed(kind: Kind, b: &[u8]) -> Vec<Member> {
        list(kind, &mut Cursor::new(b), b.len() as u64).unwrap()
    }

    fn rebuilt(kind: Kind, b: &[u8], replace: &[(&str, &[u8])]) -> Vec<u8> {
        let replace = replace
            .iter()
            .map(|(s, v)| (s.to_string(), v.to_vec()))
            .collect();
        let mut out = Vec::new();
        rebuild(kind, &mut Cursor::new(b), &replace, &mut out).unwrap();
        out
    }

    fn samples() -> Vec<(Kind, Vec<u8>)> {
        vec![
            (
                Kind::Garc,
                garc_bytes(
                    0x0400,
                    4,
                    &[
                        vec![(0, b"zero".to_vec(), 0)],
                        vec![(0, b"one".to_vec(), 0), (2, b"one.1".to_vec(), 0)],
                    ],
                ),
            ),
            (Kind::Pack, pack_bytes(b"PK", 4, &[b"a", b"bb", b"ccc"])),
            (
                Kind::Darc,
                darc_bytes(&[("x/0012", vec![1; 5]), ("12", vec![2; 7])]),
            ),
        ]
    }

    #[test]
    fn each_kind_is_detected_listed_and_rebuilt_unchanged() {
        for (kind, b) in samples() {
            assert_eq!(detect(&b, b.len() as u64), Some(kind));
            let members = listed(kind, &b);
            assert!(!members.is_empty());
            for m in &members {
                assert!(m.is_addressable());
                assert_eq!(find(kind, &members, &m.segment), Some(m));
                let bytes = read(kind, &mut Cursor::new(&b), m).unwrap();
                assert_eq!(bytes.len() as u64, m.len());
            }
            assert_eq!(rebuilt(kind, &b, &[]), b, "{kind:?} unchanged");
        }
        assert_eq!(detect(b"CGFX\xff\xfe", 6), None);
        assert_eq!(detect(b"darc\xfe\xff", 6), None, "no 3DS DARC");
        assert_eq!(detect(&[], 0), None);
    }

    #[test]
    fn segments_name_members_by_their_container() {
        let (_, garc) = samples().remove(0);
        let m = listed(Kind::Garc, &garc);
        let seg: Vec<&str> = m.iter().map(|m| m.segment.as_str()).collect();
        assert_eq!(seg, ["0000", "0001", "0001.1"]);
        assert_eq!(find(Kind::Garc, &m, "1.1"), Some(&m[2]));
        assert_eq!(find(Kind::Garc, &m, "0001.0"), Some(&m[1]));
        assert_eq!(find(Kind::Garc, &m, "0002"), None);
        let new = rebuilt(Kind::Garc, &garc, &[("0001.1", b"changed")]);
        let n = listed(Kind::Garc, &new);
        assert_eq!(
            read(Kind::Garc, &mut Cursor::new(&new), &n[2]).unwrap(),
            b"changed"
        );
        assert_eq!(
            read(Kind::Garc, &mut Cursor::new(&new), &n[0]).unwrap(),
            b"zero"
        );
        let darc = darc_bytes(&[("0012", vec![1; 5]), ("12", vec![2; 7])]);
        let m = listed(Kind::Darc, &darc);
        assert_eq!(find(Kind::Darc, &m, "0012").unwrap().len(), 5);
        assert_eq!(find(Kind::Darc, &m, "12").unwrap().len(), 7);
        assert_eq!(m[0].name.as_deref(), Some("0012"));
        let mut out = Vec::new();
        let bad = BTreeMap::from([("9".to_string(), Vec::new())]);
        for (kind, b) in samples() {
            assert!(rebuild(kind, &mut Cursor::new(&b), &bad, &mut out).is_err());
        }
    }

    #[test]
    fn a_rebuild_too_large_is_refused() {
        let b = pack_bytes(b"PK", 4, &[b"a", b"bb"]);
        let big = BTreeMap::from([("0".to_string(), vec![0u8; 100])]);
        let mut out = Vec::new();
        let err = rebuild_within(Kind::Pack, &mut Cursor::new(&b), &big, &mut out, 64).unwrap_err();
        assert!(err.to_string().contains("larger than"), "{err}");
        assert!(out.is_empty(), "refused before it is built");
        let garc = garc_bytes(0x0400, 4, &[vec![(0, b"zero".to_vec(), 0)]]);
        let big = BTreeMap::from([("0000".to_string(), vec![0u8; 100])]);
        let err = rebuild_within(Kind::Garc, &mut Cursor::new(&garc), &big, &mut out, 64);
        assert!(err.unwrap_err().to_string().contains("larger than"));
    }

    #[test]
    fn open_and_apply_walk_nested_and_packed_levels() {
        let inner = darc_bytes(&[("a.bin", b"deep".to_vec())]);
        let pack = pack_bytes(b"PK", 4, &[b"first", &lz10::compress(&inner)]);
        let top = garc_bytes(0x0400, 4, &[vec![(0, lz11::compress(&pack), 0)]]);
        let segs = ["0000", "1", "a.bin"].map(String::from);
        let len = top.len() as u64;
        let levels = open(Kind::Garc, &mut Cursor::new(&top), len, &segs, 1 << 20, "f").unwrap();
        assert_eq!(levels.len(), 3);
        assert_eq!(levels[0].wrap, Some(Wrap::Lz11));
        assert_eq!(levels[1].kind, Kind::Pack);
        assert_eq!(levels[2].kind, Kind::Darc);
        assert_eq!(levels[2].plain, b"deep");
        let mut edit = Edit::default();
        edit.set(&segs, b"deeper and longer".to_vec());
        let replace = apply_members(
            Kind::Garc,
            &mut Cursor::new(&top),
            len,
            &edit.members,
            1,
            1 << 20,
            "f",
        )
        .unwrap();
        let mut out = Vec::new();
        rebuild(Kind::Garc, &mut Cursor::new(&top), &replace, &mut out).unwrap();
        let new = open(
            Kind::Garc,
            &mut Cursor::new(&out),
            out.len() as u64,
            &segs,
            1 << 20,
            "f",
        )
        .unwrap();
        assert_eq!(new[2].plain, b"deeper and longer");
        assert_eq!(new[1].wrap, Some(Wrap::Lz10), "packed again with its codec");
        // the same content is no change
        let mut same = Edit::default();
        same.set(&segs, b"deep".to_vec());
        let none = apply_members(
            Kind::Garc,
            &mut Cursor::new(&top),
            len,
            &same.members,
            1,
            1 << 20,
            "f",
        )
        .unwrap();
        assert!(none.is_empty());
        // a member that holds no container cannot be walked into
        let wrong = ["0000", "0", "x"].map(String::from);
        let err = open(
            Kind::Garc,
            &mut Cursor::new(&top),
            len,
            &wrong,
            1 << 20,
            "f",
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("f::0000::0 holds no container"),
            "{err}"
        );
    }
}
