//! The containers below a top file, at any depth, and a top file that is no GARC: their
//! members' kinds, read by the kind pass from memory (each container at most 64 MiB, the levels
//! together at most 128 MiB, 8 levels deep at most), and their records in the top file's kind
//! cache, keyed by address.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Cursor;
use std::path::Path;

use anyhow::{Context, Result, bail};
use citrus_core::output::Cancel;
use citrustool_archive::container::{self, Kind, MAX_DEPTH, Member, Stated};
use citrustool_archive::members::Step;
use citrustool_archive::wrap::Wrap;
use citrustool_archive::{Garc, address, members, narc, pack_head};
use serde::{Deserialize, Serialize};

use super::{
    ArchiveKinds, Cache, HEAD, Key, Limits, MemberKind, NESTED_RULES, Reader, TAIL, member_back,
    member_kind, member_line, pack_file_kind, sub_kind,
};
use crate::front::kinds::{
    Category, FileKind, container_kind, count_empty, detect_bytes, known_format, packed, settled,
    sound_inside,
};

/// A member of a container other than a top GARC's own sub-files: its segment, its stored size
/// and what it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub segment: String,
    pub size: u64,
    pub kind: Option<FileKind>,
}

/// The members of one container, as the kind pass read them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerKinds {
    pub kind: Kind,
    pub members: Vec<Slot>,
    /// Members no address can name (a name holding `::`), left out.
    pub hidden: usize,
    /// Members of this container left unknown past a limit.
    pub limited: usize,
}

impl ContainerKinds {
    /// `members` of a `kind` container, none hidden or limited.
    pub fn new(kind: Kind, members: Vec<Slot>) -> ContainerKinds {
        ContainerKinds {
            kind,
            members,
            hidden: 0,
            limited: 0,
        }
    }
}

/// The containers below a top file (and a top file that is no GARC itself), by address.
pub type Nested = BTreeMap<String, ContainerKinds>;

/// The pack sub-files of the GARC read through `r` (as `g`) told again in `kinds`, as
/// [`kinds_after_write`] tells a written one.
pub(super) fn repack_kinds(
    r: &mut Reader,
    g: &Garc,
    kinds: &mut ArchiveKinds,
    cancel: &Cancel,
) -> Result<()> {
    for (e, subs) in kinds.entries.iter_mut().enumerate() {
        for (s, slot) in subs.iter_mut().enumerate() {
            if cancel.is_cancelled() {
                bail!("cancelled");
            }
            let pack = slot.kind.as_ref().is_some_and(|k| k.format == "Pack");
            if let (true, Some(sub)) = (pack, g.sub(e, s)) {
                *slot = sub_kind(r, g.data_offset(), sub).unwrap_or_default();
            }
        }
    }
    Ok(())
}

/// The formats of the containers the kind pass goes into.
fn is_container_kind(kind: &FileKind) -> bool {
    matches!(
        kind.format,
        "GARC" | "SARC" | "NARC" | "DARC" | "OBT" | "BG4" | "Pack"
    )
}

/// The addresses below the GARC `path` (with `kinds`) whose nested record `nested` lacks, by the
/// sub-file holding them: a sub-file that is a container other than a pack, a pack's members that
/// are containers.
pub(super) fn missing_nested(
    path: &str,
    kinds: &ArchiveKinds,
    nested: &Nested,
) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for (e, subs) in kinds.entries.iter().enumerate() {
        for (s, k) in subs.iter().enumerate() {
            let at = format!("{path}{}{}", address::JOIN, address::garc_segment(e, s));
            let Some(kind) = &k.kind else {
                continue;
            };
            let wanted: Vec<String> = if kind.format == "Pack" {
                k.members
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| m.kind.as_ref().is_some_and(is_container_kind))
                    .map(|(m, _)| format!("{at}{}{m}", address::JOIN))
                    .collect()
            } else if is_container_kind(kind) {
                vec![at]
            } else {
                Vec::new()
            };
            if wanted.iter().any(|w| !nested.contains_key(w)) {
                out.push((e, s));
            }
        }
    }
    out
}

/// The nested records below the GARC `path` (read through `r`, which holds what is left of the
/// limits the sub-files were read within, as `g` with `kinds`): those of
/// `have` kept, those it lacks read from the sub-files holding them, and how many members were
/// left unknown past a limit (there and in the records kept). A sub-file that cannot be read for
/// them (larger than 64 MiB, not unpacking) gets empty records, so it is not read again for
/// nothing; one past a limit gets none, and is read again next time.
pub(super) fn garc_nested(
    r: &mut Reader,
    path: &str,
    g: &Garc,
    kinds: &ArchiveKinds,
    mut have: Nested,
    cancel: &Cancel,
) -> Result<(Nested, usize)> {
    let missing = missing_nested(path, kinds, &have);
    let kept: usize = have.values().map(|c| c.limited).sum();
    if missing.is_empty() {
        return Ok((have, kept));
    }
    let mut limited_subs = 0;
    for (e, s) in missing {
        if cancel.is_cancelled() {
            bail!("cancelled");
        }
        let at = format!("{path}{}{}", address::JOIN, address::garc_segment(e, s));
        let below = format!("{at}{}", address::JOIN);
        have.retain(|a, _| *a != at && !a.starts_with(&below));
        let k = &kinds.entries[e][s];
        let read = g
            .sub(e, s)
            .filter(|sub| sub.length <= members::MAX_MEMBER)
            .and_then(|sub| {
                r.read(g.data_offset() + sub.start, sub.length as usize)
                    .ok()
            });
        if read.is_none() && r.hit {
            limited_subs += 1;
            continue;
        }
        let inside = read.map(|stored| stored_kind(Kind::Garc, 0, Stated::Unsaid, stored, 0));
        match inside.and_then(|i| i.inner) {
            Some((inner, plain)) => {
                // a pack's own members were counted against the limit when the sub-file was
                // told; they are listed again here, not counted twice
                if inner == Kind::Pack {
                    r.members += k.members.len();
                }
                let mut ctx = Pass {
                    r: &mut *r,
                    nested: &mut have,
                    cancel,
                    limited: 0,
                };
                ctx.nest(inner, &plain, &at, 1, plain.len() as u64)?;
                let total = ctx.limited;
                // a pack's own members are the GARC record's
                if inner == Kind::Pack {
                    have.remove(&at);
                }
                // what the records kept do not count of what was left unknown is counted here
                let still: usize = have
                    .iter()
                    .filter(|(a, _)| **a == at || a.starts_with(&below))
                    .map(|(_, c)| c.limited)
                    .sum();
                limited_subs += total - still;
            }
            None => {
                if k.kind.as_ref().is_some_and(|k| k.format != "Pack") {
                    have.insert(at.clone(), empty_record(k.kind.as_ref()));
                }
            }
        }
        // every record the GARC's kinds ask for is there now, read or not; one left out by a
        // limit stays missing, to be read on the next pass
        if !r.hit && k.kind.as_ref().is_some_and(|k| k.format == "Pack") {
            for (m, member) in k.members.iter().enumerate() {
                if member.kind.as_ref().is_some_and(is_container_kind) {
                    let a = format!("{at}{}{m}", address::JOIN);
                    have.entry(a)
                        .or_insert_with(|| empty_record(member.kind.as_ref()));
                }
            }
        }
    }
    let kept: usize = have.values().map(|c| c.limited).sum();
    // the records count what they left unknown; a sub-file past a limit has no record
    Ok((have, kept + limited_subs))
}

/// A record without members for a container whose members could not be read.
fn empty_record(kind: Option<&FileKind>) -> ContainerKinds {
    let kind = match kind.map(|k| k.format) {
        Some("GARC") => Kind::Garc,
        Some("SARC") => Kind::Sarc,
        Some("NARC") => Kind::Narc,
        Some("DARC") => Kind::Darc,
        Some("OBT") => Kind::Obt,
        Some("BG4") => Kind::Bg4,
        _ => Kind::Pack,
    };
    ContainerKinds::new(kind, Vec::new())
}

/// The kinds of the container `address` (a top file that is no GARC, or a member at any depth),
/// every member read whole (each at most 64 MiB) within `limits`, and the containers below it.
/// A top file is read by the walk ([`members::walk_admitted`]), which unpacks each packed member
/// once and, with `cached`, keeps what it found in the walk cache for the walks after it (the
/// text index's); a member deeper down is read from the levels above it, cached nowhere.
pub(super) fn top_pass(
    root: &Path,
    address: &str,
    cancel: &Cancel,
    limits: Limits,
    cached: bool,
) -> Result<(ArchiveKinds, Nested)> {
    if address::split(address).is_none_or(|p| p.segments.is_empty()) {
        return walked_pass(root, address, cancel, limits, cached);
    }
    let mut c = members::open_container(root, address)?;
    let full = members::inside(root, address::top(address))?;
    let mut r = Reader {
        f: File::open(&full).with_context(|| format!("{}", full.display()))?,
        left: limits.read,
        members: limits.members,
        hit: false,
    };
    let mut nested = Nested::new();
    let level = address::split(address).map_or(0, |p| p.segments.len());
    let (kind, padding) = (c.kind, c.padding);
    let list = std::mem::take(&mut c.members);
    let mut ctx = Pass {
        r: &mut r,
        nested: &mut nested,
        cancel,
        limited: 0,
    };
    ctx.members(kind, padding, &list, address, level, 0, &mut |m, r| {
        // a member its table states plain (a BG4's) is told by its head and tail, as a GARC's
        // sub-files are, and read whole only when its head holds a container
        if m.stated == Stated::Plain && m.len() > (HEAD + TAIL) as u64 {
            let head = c.stored_part(m, 0, HEAD).ok()?;
            let tail = c.stored_part(m, m.len() - TAIL as u64, TAIL).ok()?;
            if !r.spend((HEAD + TAIL) as u64) {
                return None;
            }
            if !holds_container(&head, m.len(), kind) {
                return Some(Got::Told(detect_bytes("", &head, &tail, m.len())));
            }
        }
        if !r.spend(m.len()) {
            return None;
        }
        c.stored(m).ok().map(Got::Stored)
    })?;
    let limited = ctx.limited;
    // the container asked for always has its record, if only to say how much was left unknown
    nested
        .entry(address.to_string())
        .or_insert_with(|| ContainerKinds {
            limited,
            ..ContainerKinds::new(kind, Vec::new())
        });
    Ok((
        ArchiveKinds {
            entries: Vec::new(),
            limited,
            limits,
        },
        nested,
    ))
}

/// [`top_pass`] of the top file `file`: the members' kinds told as the walk shows them, by
/// [`WalkPass`].
fn walked_pass(
    root: &Path,
    file: &str,
    cancel: &Cancel,
    limits: Limits,
    cached: bool,
) -> Result<(ArchiveKinds, Nested)> {
    let mut c = members::open_container(root, file)?;
    let full = members::inside(root, file)?;
    let r = Reader {
        f: File::open(&full).with_context(|| format!("{}", full.display()))?,
        left: limits.read,
        members: limits.members,
        hit: false,
    };
    let list = std::mem::take(&mut c.members);
    let mut pass = WalkPass {
        r,
        nested: Nested::new(),
        cancel,
        cancelled: false,
        limited: 0,
        frames: Vec::new(),
        current: None,
        top: c,
    };
    let (kind, padding) = (pass.top.kind, pass.top.padding);
    if pass.open(kind, padding, list, file, 0, 0, None) {
        let pass = std::cell::RefCell::new(pass);
        // a top file the walk cannot open (it was opened above) leaves its members unknown
        let _ = members::walk_admitted(
            root,
            file,
            cached,
            &mut |at, _| pass.borrow_mut().begin(at, true),
            &mut |m| pass.borrow_mut().visit(m),
        );
        let mut pass = pass.into_inner();
        pass.close_all();
        if pass.cancelled {
            bail!("cancelled");
        }
        return Ok(pass.done(kind, limits, file));
    }
    Ok(pass.done(kind, limits, file))
}

/// A container the walk of [`walked_pass`] is in: its members as its table lists them, and the
/// kinds told of them so far.
struct Frame {
    at: String,
    kind: Kind,
    padding: usize,
    /// Segments below the top file.
    level: usize,
    /// The plain bytes the levels above hold.
    held: u64,
    shown: Vec<Member>,
    /// Where each segment is in `shown` (a name may be there more than once).
    by_segment: std::collections::HashMap<String, Vec<usize>>,
    /// The first member not come to yet.
    next: usize,
    kinds: Vec<Option<FileKind>>,
    hidden: usize,
    limited: usize,
    /// The member of the frame below holding this container, and its kind as told before the
    /// empty slots inside are counted.
    holder: Option<(usize, Option<FileKind>)>,
    /// A NARC's plain bytes, held below the top file: a member the walk could not unpack may be
    /// a Camelot one, told by its stored bytes.
    narc: Option<Vec<u8>>,
}

/// The kind pass of a top file over its walk: the same rules as [`Pass`] (the same limits,
/// spent on the same stored lengths, in the same order), its bytes taken from the walk, which
/// shows the members of every container in table order, depth first, as [`Pass`] goes. The walk
/// asks [`WalkPass::begin`] before it reads a member and shows it to [`WalkPass::visit`].
struct WalkPass<'a> {
    r: Reader,
    nested: Nested,
    cancel: &'a Cancel,
    cancelled: bool,
    /// Members left unknown past a limit.
    limited: usize,
    frames: Vec<Frame>,
    /// The member being told: its address, its frame and index, and whether it is told yet.
    current: Option<(String, usize, usize, bool)>,
    /// The top file, for the heads and tails of the members its table states plain.
    top: members::Opened,
}

impl WalkPass<'_> {
    /// Opens the frame of the `kind` container `at` listing `list`, unless its members are past
    /// the member limit (then nothing is recorded, as [`Pass::members`] does). Whether it opened.
    #[allow(clippy::too_many_arguments)]
    fn open(
        &mut self,
        kind: Kind,
        padding: usize,
        list: Vec<Member>,
        at: &str,
        level: usize,
        held: u64,
        holder: Option<(usize, Option<FileKind>)>,
    ) -> bool {
        let total = list.len();
        let shown: Vec<Member> = list.into_iter().filter(Member::is_addressable).collect();
        if shown.len() > self.r.members {
            self.r.hit = true;
            self.limited += shown.iter().filter(|m| !m.is_empty()).count();
            return false;
        }
        self.r.members -= shown.len();
        let mut by_segment = std::collections::HashMap::<String, Vec<usize>>::new();
        for (i, m) in shown.iter().enumerate() {
            by_segment.entry(m.segment.clone()).or_default().push(i);
        }
        self.frames.push(Frame {
            at: at.to_string(),
            kind,
            padding,
            level,
            held,
            hidden: total - shown.len(),
            kinds: vec![None; shown.len()],
            shown,
            by_segment,
            next: 0,
            limited: 0,
            holder,
            narc: None,
        });
        true
    }

    /// The member come to last, when the walk did not show it whole (it could not read or
    /// unpack it): unknown, as for [`Pass`], but for a NARC's Camelot member, told by its
    /// stored bytes as [`stored_kind`] tells it.
    fn untold(&mut self) {
        let Some((_, f, i, false)) = self.current.take() else {
            return;
        };
        let Some(frame) = self.frames.get(f) else {
            return;
        };
        if frame.kind != Kind::Narc {
            return;
        }
        let m = frame.shown[i].clone();
        let stored = match &frame.narc {
            Some(plain) => plain
                .get(m.range.start as usize..m.range.end as usize)
                .map(<[u8]>::to_vec),
            None if f == 0 => self.top.stored(&m).ok(),
            None => None,
        };
        if stored.is_some_and(|b| narc::is_camelot(&b)) {
            self.frames[f].kinds[i] = Some(FileKind::unknown_codec());
        }
    }

    /// The frame and index of the member at `address` (of those named so, the first not come
    /// to yet), the frames of the containers the walk has left closed; none for a member of no
    /// open frame.
    fn locate(&mut self, address: &str) -> Option<(usize, usize)> {
        let (parent, segment) = address.rsplit_once(address::JOIN)?;
        let f = self.frames.iter().rposition(|f| f.at == parent)?;
        while self.frames.len() > f + 1 {
            self.close();
        }
        let frame = &self.frames[f];
        let i = *frame
            .by_segment
            .get(segment)?
            .iter()
            .find(|&&i| i >= frame.next)?;
        Some((f, i))
    }

    /// Tells the members of frame `f` before `to` the walk did not come to: empty slots, and
    /// those past a limit (the walk shows neither); any other stays unknown.
    fn pass_over(&mut self, f: usize, to: usize) {
        let hit = self.r.hit;
        let frame = &mut self.frames[f];
        for i in frame.next..to {
            let m = &frame.shown[i];
            if m.is_empty() {
                frame.kinds[i] = Some(FileKind::empty());
            } else if hit || m.len() > members::MAX_MEMBER {
                frame.limited += 1;
            }
        }
        frame.next = frame.next.max(to);
    }

    /// Comes to the member at `address`: one the walk is about to read (`fresh`, even when it
    /// is named as the one before), or one it shows (the member come to last, again, unless it
    /// is another: one shown from the walk cache). Spends the limits on a member come to anew
    /// as [`Pass::members`] does. Whether its bytes are wanted.
    fn begin(&mut self, address: &str, fresh: bool) -> bool {
        if self.cancelled || self.cancel.is_cancelled() {
            self.cancelled = true;
            return false;
        }
        if let Some((at, _, _, told)) = &self.current
            && at == address
            && !fresh
        {
            return !told;
        }
        self.untold();
        let Some((f, i)) = self.locate(address) else {
            return false;
        };
        self.pass_over(f, i);
        self.frames[f].next = i + 1;
        let m = self.frames[f].shown[i].clone();
        if m.is_empty() {
            self.frames[f].kinds[i] = Some(FileKind::empty());
            return false;
        }
        if self.r.hit || m.len() > members::MAX_MEMBER {
            self.frames[f].limited += 1;
            return false;
        }
        // a member the top file's table states plain (a BG4's) is told by its head and tail, as
        // a GARC's sub-files are, and read whole only when its head holds a container
        if f == 0 && m.stated == Stated::Plain && m.len() > (HEAD + TAIL) as u64 {
            let Ok(head) = self.top.stored_part(&m, 0, HEAD) else {
                return false;
            };
            let Ok(tail) = self.top.stored_part(&m, m.len() - TAIL as u64, TAIL) else {
                return false;
            };
            if !self.r.spend((HEAD + TAIL) as u64) {
                self.frames[f].limited += 1;
                return false;
            }
            if !holds_container(&head, m.len(), self.frames[f].kind) {
                self.frames[f].kinds[i] = detect_bytes("", &head, &tail, m.len());
                return false;
            }
        }
        if !self.r.spend(m.len()) {
            self.frames[f].limited += 1;
            return false;
        }
        self.current = Some((address.to_string(), f, i, false));
        true
    }

    /// What the kind pass asks of the member the walk shows: its bytes whole, then into it when
    /// it holds a container.
    fn visit(&mut self, m: &members::Seen) -> Step {
        if !self.begin(m.address, false) {
            return Step::Skip;
        }
        if m.short {
            return Step::More;
        }
        if !m.whole {
            return Step::Whole;
        }
        let Some((_, f, i, told)) = self.current.as_mut() else {
            return Step::Skip;
        };
        *told = true;
        let (f, i) = (*f, *i);
        let frame = &self.frames[f];
        let (holder, padding, level, held) = (frame.kind, frame.padding, frame.level, frame.held);
        let room = (2 * members::MAX_MEMBER)
            .saturating_sub(held)
            .min(members::MAX_MEMBER);
        let inside = if holder == Kind::Narc && m.codec.is_none() && narc::is_camelot(m.head) {
            Inside {
                kind: Some(FileKind::unknown_codec()),
                inner: None,
            }
        } else if m.codec.is_some() && m.head.len() as u64 > room {
            // more than the levels above leave room for: unpacked by the walk, not by the pass
            Inside {
                kind: None,
                inner: None,
            }
        } else {
            judged(holder, padding, m.codec, m.head.to_vec())
        };
        match inside.inner {
            Some((inner, plain)) if level + 1 < MAX_DEPTH => {
                let at = m.address;
                let n = plain.len() as u64;
                let Ok(list) = container::list(inner, &mut Cursor::new(&plain), n) else {
                    self.nested
                        .insert(at.to_string(), ContainerKinds::new(inner, Vec::new()));
                    self.frames[f].kinds[i] = inside.kind.map(|k| count_empty(k, 0));
                    return Step::Skip;
                };
                let padding = container::padding(inner, &list);
                let more = held + n;
                let narc = (inner == Kind::Narc).then(|| plain.clone());
                if self.open(
                    inner,
                    padding,
                    list,
                    at,
                    level + 1,
                    more,
                    Some((i, inside.kind.clone())),
                ) {
                    if let Some(frame) = self.frames.last_mut() {
                        frame.narc = narc;
                    }
                    Step::Enter
                } else {
                    self.frames[f].kinds[i] = inside.kind.map(|k| count_empty(k, 0));
                    Step::Skip
                }
            }
            _ => {
                self.frames[f].kinds[i] = inside.kind;
                Step::Skip
            }
        }
    }

    /// Closes the innermost frame: its record kept, the empty slots in it counted in the kind
    /// of the member holding it.
    fn close(&mut self) {
        let f = self.frames.len() - 1;
        if self.current.as_ref().is_some_and(|c| c.1 == f) {
            self.untold();
        }
        let n = self.frames[f].shown.len();
        self.pass_over(f, n);
        let frame = self.frames.pop().expect("a frame to close");
        let slots: Vec<Slot> = frame
            .shown
            .iter()
            .zip(frame.kinds)
            .map(|(m, kind)| Slot {
                segment: m.segment.clone(),
                size: m.len(),
                kind: settled(kind, m.len()),
            })
            .collect();
        let empty = slots
            .iter()
            .filter(|s| {
                s.kind
                    .as_ref()
                    .is_some_and(|k| k.category == Category::Empty)
            })
            .count();
        self.limited += frame.limited;
        self.nested.insert(
            frame.at,
            ContainerKinds {
                kind: frame.kind,
                members: slots,
                hidden: frame.hidden,
                limited: frame.limited,
            },
        );
        if let (Some((i, kind)), Some(below)) = (frame.holder, self.frames.last_mut()) {
            below.kinds[i] = kind.map(|k| count_empty(k, empty));
        }
    }

    fn close_all(&mut self) {
        while !self.frames.is_empty() {
            self.close();
        }
    }

    /// The kinds of the top file `file` (a `kind` container) read within `limits`.
    fn done(mut self, kind: Kind, limits: Limits, file: &str) -> (ArchiveKinds, Nested) {
        self.close_all();
        let limited = self.limited;
        // the container asked for always has its record, if only to say how much was left unknown
        self.nested
            .entry(file.to_string())
            .or_insert_with(|| ContainerKinds {
                limited,
                ..ContainerKinds::new(kind, Vec::new())
            });
        (
            ArchiveKinds {
                entries: Vec::new(),
                limited,
                limits,
            },
            self.nested,
        )
    }
}

/// What a member holds: its kind, and the container in it with its plain bytes.
pub(super) struct Inside {
    pub(super) kind: Option<FileKind>,
    pub(super) inner: Option<(Kind, Vec<u8>)>,
}

/// What the member stored as `stored` in a `holder` container (whose members carry `padding`
/// bytes, its table saying `stated` of it) holds: unpacked by [`container::unwrap_member`]'s rule (no more than 64 MiB, nor more
/// than leaves the levels above, holding `held` bytes, within 128 MiB), a NARC's Camelot member
/// of an unknown codec, a container by [`container::detect`], else by [`detect_bytes`] (a pack
/// member's texture footer before its padding).
pub(super) fn stored_kind(
    holder: Kind,
    padding: usize,
    stated: Stated,
    stored: Vec<u8>,
    held: u64,
) -> Inside {
    if stored.is_empty() {
        return Inside {
            kind: Some(FileKind::empty()),
            inner: None,
        };
    }
    if holder == Kind::Narc && narc::is_camelot(&stored) {
        return Inside {
            kind: Some(FileKind::unknown_codec()),
            inner: None,
        };
    }
    let room = (2 * members::MAX_MEMBER)
        .saturating_sub(held)
        .min(members::MAX_MEMBER);
    let Ok((wrap, plain)) = container::plain_member(padding, stated, stored, room) else {
        return Inside {
            kind: None,
            inner: None,
        };
    };
    judged(holder, padding, wrap, plain)
}

/// What the member of a `holder` container (whose members carry `padding` bytes) holds whose
/// plain bytes are `plain`, stored as `wrap` packed them: [`stored_kind`] past the unpack.
fn judged(holder: Kind, padding: usize, wrap: Option<Wrap>, plain: Vec<u8>) -> Inside {
    let len = plain.len();
    let head = &plain[..len.min(HEAD)];
    let tail = &plain[len.saturating_sub(TAIL)..];
    let mark = |kind: Option<FileKind>| match (kind, wrap) {
        (Some(k), Some(w)) => Some(packed(k, w)),
        (None, Some(w)) => Some(FileKind {
            category: Category::Compressed,
            format: w.name(),
            detail: None,
        }),
        (k, None) => k,
    };
    if let Some(inner) = container::detect_at(&plain, len as u64, None, Some(holder)) {
        let kind = match inner {
            Kind::Pack => pack_head(&plain, len).map(|p| pack_file_kind(&p)),
            Kind::Obt | Kind::Bg4 => container_kind(inner, &plain, len as u64),
            _ => detect_bytes("", head, tail, len as u64),
        }
        .unwrap_or(FileKind {
            category: Category::Archive,
            format: known_format(inner.name()).unwrap_or("Pack"),
            detail: None,
        });
        return Inside {
            kind: mark(Some(kind)),
            inner: Some((inner, plain)),
        };
    }
    let kind = if holder == Kind::Pack && wrap.is_none() {
        let last = &plain[len.saturating_sub(padding + TAIL)..];
        member_kind(head, last, len, padding)
    } else if wrap.is_some() {
        sound_inside(detect_bytes("", head, tail, len as u64), head, len as u64)
    } else {
        detect_bytes("", head, tail, len as u64)
    };
    Inside {
        kind: mark(kind),
        inner: None,
    }
}

/// What the kind pass read of a member: its stored bytes, or its kind told from its head and
/// tail alone.
enum Got {
    Stored(Vec<u8>),
    Told(Option<FileKind>),
}

/// Whether a member of `len` bytes in a `holder` container, whose first stored bytes are `head`,
/// may hold a container: its head says so, or starts a BG4 or OBT whose table runs past it.
fn holds_container(head: &[u8], len: u64, holder: Kind) -> bool {
    use citrustool_archive::{bg4, obt};
    let past = |t: usize| t > head.len() && t as u64 <= len;
    container::detect_at(head, len, None, Some(holder)).is_some()
        || bg4::head_len(head).is_some_and(past)
        || obt::head_len(head).is_some_and(past)
}

/// A walk of the kind pass into containers held in memory.
struct Pass<'a> {
    r: &'a mut Reader,
    nested: &'a mut Nested,
    cancel: &'a Cancel,
    /// Members left unknown past a limit.
    limited: usize,
}

impl Pass<'_> {
    /// Records the members of the `kind` container `at` (`level` segments deep), whose plain
    /// bytes are `plain`, and of every container below it.
    fn nest(
        &mut self,
        kind: Kind,
        plain: &[u8],
        at: &str,
        level: usize,
        held: u64,
    ) -> Result<usize> {
        let n = plain.len() as u64;
        let Ok(list) = container::list(kind, &mut Cursor::new(plain), n) else {
            self.nested
                .insert(at.to_string(), ContainerKinds::new(kind, Vec::new()));
            return Ok(0);
        };
        let padding = container::padding(kind, &list);
        // members may overlap: each copy out of memory counts as a read
        self.members(kind, padding, &list, at, level, held, &mut |m, r| {
            if !r.spend(m.len()) {
                return None;
            }
            plain
                .get(m.range.start as usize..m.range.end as usize)
                .map(<[u8]>::to_vec)
                .map(Got::Stored)
        })
    }

    /// Records the members `list` of the `kind` container `at` (`level` segments deep), each
    /// read by `read`; how many are empty slots.
    #[allow(clippy::too_many_arguments)]
    fn members(
        &mut self,
        kind: Kind,
        padding: usize,
        list: &[Member],
        at: &str,
        level: usize,
        held: u64,
        read: &mut dyn FnMut(&Member, &mut Reader) -> Option<Got>,
    ) -> Result<usize> {
        let shown: Vec<&Member> = list.iter().filter(|m| m.is_addressable()).collect();
        if shown.len() > self.r.members {
            // past the member limit: no record, so the next pass lists it again
            self.r.hit = true;
            self.limited += shown.iter().filter(|m| !m.is_empty()).count();
            return Ok(0);
        }
        self.r.members -= shown.len();
        let hidden = list.len() - shown.len();
        let mut limited = 0;
        let mut slots = Vec::with_capacity(shown.len());
        for m in shown {
            if self.cancel.is_cancelled() {
                bail!("cancelled");
            }
            let here = format!("{at}{}{}", address::JOIN, m.segment);
            let kind_here = if m.is_empty() {
                Some(FileKind::empty())
            } else if self.r.hit || m.len() > members::MAX_MEMBER {
                limited += 1;
                None
            } else {
                match read(m, self.r) {
                    None => {
                        limited += usize::from(self.r.hit);
                        None
                    }
                    Some(Got::Told(kind)) => kind,
                    Some(Got::Stored(stored)) => {
                        let inside = stored_kind(kind, padding, m.stated, stored, held);
                        match inside.inner {
                            Some((inner, plain)) if level + 1 < MAX_DEPTH => {
                                let more = held + plain.len() as u64;
                                let empty = self.nest(inner, &plain, &here, level + 1, more)?;
                                inside.kind.map(|k| count_empty(k, empty))
                            }
                            _ => inside.kind,
                        }
                    }
                }
            };
            slots.push(Slot {
                segment: m.segment.clone(),
                size: m.len(),
                kind: settled(kind_here, m.len()),
            });
        }
        let empty = slots
            .iter()
            .filter(|s| {
                s.kind
                    .as_ref()
                    .is_some_and(|k| k.category == Category::Empty)
            })
            .count();
        self.limited += limited;
        self.nested.insert(
            at.to_string(),
            ContainerKinds {
                kind,
                members: slots,
                hidden,
                limited,
            },
        );
        Ok(empty)
    }
}

/// A container's record: its address, its format and one segment and member line (as
/// [`member_line`]) per member. No field is called `size`: the archive crate finds the top
/// file's key by that name ([`members::cache_key`]).
#[derive(Serialize, Deserialize)]
pub(super) struct CachedContainer {
    address: String,
    container: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    hidden: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    limited: usize,
    #[serde(default)]
    segment: Vec<String>,
    #[serde(default)]
    member: Vec<String>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// The records of `nested`, as the cache keeps them.
pub(super) fn records(nested: &Nested) -> Vec<CachedContainer> {
    nested
        .iter()
        .map(|(address, c)| CachedContainer {
            address: address.clone(),
            container: c.kind.name().to_string(),
            hidden: c.hidden,
            limited: c.limited,
            segment: c.members.iter().map(|m| m.segment.clone()).collect(),
            member: c
                .members
                .iter()
                .map(|m| {
                    member_line(&MemberKind {
                        size: m.size,
                        kind: m.kind.clone(),
                    })
                })
                .collect(),
        })
        .collect()
}

/// The nested records a cache text holds, when it was made for `key` with these rules.
pub(super) struct NestedRead {
    pub(super) containers: Nested,
    /// The limits and the count they left unknown, of a top file that is no GARC.
    pub(super) kinds: ArchiveKinds,
}

/// The nested records of `cache`, when it was made for `key` with these rules.
pub(super) fn decode_nested(cache: &Cache, key: Key) -> Option<NestedRead> {
    if cache.nested_rules != NESTED_RULES || (cache.size, cache.modified, cache.nanos) != key {
        return None;
    }
    let listed: usize = cache.nested.iter().map(|c| c.member.len()).sum();
    if listed > Limits::default().members {
        return None;
    }
    let mut containers = Nested::new();
    for c in &cache.nested {
        let kind = [
            Kind::Garc,
            Kind::Pack,
            Kind::Sarc,
            Kind::Narc,
            Kind::Darc,
            Kind::Obt,
            Kind::Bg4,
        ]
        .into_iter()
        .find(|k| k.name() == c.container)?;
        if c.segment.len() != c.member.len() {
            return None;
        }
        let members = c
            .segment
            .iter()
            .zip(&c.member)
            .map(|(segment, line)| {
                let m = member_back(line)?;
                Some(Slot {
                    segment: segment.clone(),
                    size: m.size,
                    kind: settled(m.kind, m.size),
                })
            })
            .collect::<Option<Vec<_>>>()?;
        containers.insert(
            c.address.clone(),
            ContainerKinds {
                kind,
                members,
                hidden: c.hidden,
                limited: c.limited,
            },
        );
    }
    Some(NestedRead {
        containers,
        kinds: ArchiveKinds {
            entries: Vec::new(),
            limited: cache.limited,
            limits: Limits {
                read: cache.read_limit,
                members: cache.member_limit,
            },
        },
    })
}
