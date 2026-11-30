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
use citrustool_archive::{Garc, address, members, pack_head};
use serde::{Deserialize, Serialize};

use super::{
    ArchiveKinds, Cache, HEAD, Key, Limits, MemberKind, NESTED_RULES, Reader, TAIL, member_back,
    member_kind, member_line, pack_file_kind, sub_kind,
};
use crate::front::kinds::{
    Category, FileKind, chain_kind, container_kind, count_empty, cri_audio, crilayla_kind,
    detect_bytes, known_format, packed, settled, sound_inside,
};

/// A member of a container other than a top GARC's own sub-files: its segment, its stored size
/// and what it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub segment: String,
    pub size: u64,
    pub kind: Option<FileKind>,
    /// Its name where the segment is its number (an RZPK member sharing its name with another).
    pub name: Option<String>,
    /// The hash a hashed table keys it by (a hashed FARC's), shown in 8 hex digits; its name is
    /// shown where the project's name set knows the hash.
    pub hash: Option<u32>,
}

impl Slot {
    /// The slot of `m`, a member of `size` stored bytes, with `kind`.
    pub fn of(m: &Member, kind: Option<FileKind>) -> Slot {
        Slot {
            segment: m.segment.clone(),
            size: m.len(),
            kind,
            name: m
                .name
                .clone()
                .filter(|n| *n != m.segment && m.hash.is_none()),
            hash: m.hash,
        }
    }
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
        "GARC"
            | "SARC"
            | "NARC"
            | "DARC"
            | "OBT"
            | "BG4"
            | "Pack"
            | "RZPK"
            | "FARC"
            | "CPK"
            | "LZ10 chain"
            | "LZ11 chain"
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
        r.unpacked_within();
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
        Some("RZPK") => Kind::Rzpk,
        Some("FARC") => Kind::Farc,
        Some("LZ10 chain" | "LZ11 chain") => Kind::LzChain,
        Some("CPK") => Kind::Cpk,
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
) -> Result<(ArchiveKinds, Nested, Option<String>)> {
    if address::split(address).is_none_or(|p| p.segments.is_empty()) {
        return walked_pass(root, address, cancel, limits, cached);
    }
    let mut c = members::open_container(root, address)?;
    let full = members::inside(root, address::top(address))?;
    let mut r = Reader {
        f: File::open(&full).with_context(|| format!("{}", full.display()))?,
        left: limits.read,
        members: limits.members,
        decoded: limits.decoded,
        base: citrustool_archive::wrap::unpacked_so_far().1,
        prefixes: 0,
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
                return Some(Got::Told(told(kind, &head, &tail, m.len())));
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
        None,
    ))
}

/// [`top_pass`] of the top file `file`: the members' kinds told as the walk shows them, by
/// [`WalkPass`]; and why its kinds are not to be kept, when the walk failed.
fn walked_pass(
    root: &Path,
    file: &str,
    cancel: &Cancel,
    limits: Limits,
    cached: bool,
) -> Result<(ArchiveKinds, Nested, Option<String>)> {
    let mut c = members::open_container(root, file)?;
    let full = members::inside(root, file)?;
    let r = Reader {
        f: File::open(&full).with_context(|| format!("{}", full.display()))?,
        left: limits.read,
        members: limits.members,
        decoded: limits.decoded,
        base: citrustool_archive::wrap::unpacked_so_far().1,
        prefixes: 0,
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
        pending: None,
        top: c,
    };
    let (kind, padding) = (pass.top.kind, pass.top.padding);
    let mut failed = None;
    // a packed top file, unpacked above, is not unpacked again by the walk
    let shared = pass.top.shared_top();
    if pass.open(kind, padding, list, file, 0, 0, None) {
        let pass = std::cell::RefCell::new(&mut pass);
        let walked = members::walk_shared(
            root,
            file,
            cached,
            shared,
            &mut members::Hooks {
                admit: &mut |at, _| pass.borrow_mut().begin(at, true),
                listed: &mut |at, kind, list, entered| {
                    pass.borrow_mut().listed(at, kind, list, entered)
                },
                whole: true,
            },
            &mut |m| pass.borrow_mut().visit(m),
        );
        // a top file the walk cannot open (it was opened above) leaves its members unknown,
        // and its kinds are not kept: the next pass reads it again
        failed = walked
            .err()
            .map(|e| format!("the walk of {file} failed: {e}"));
        if pass.borrow().cancelled {
            bail!("cancelled");
        }
    }
    let (kinds, nested) = pass.done(kind, limits, file);
    Ok((kinds, nested, failed))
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
    /// Whether the walk goes in: the members of a container it does not go into (the levels
    /// above hold too much) count as left unknown past a limit.
    walked: bool,
}

/// A container member the kind pass asked the walk to go into, until the walk lists it.
struct Pending {
    at: String,
    /// The frame and index of the member.
    frame: usize,
    index: usize,
    inner: Kind,
    kind: Option<FileKind>,
    level: usize,
    held: u64,
}

/// The member being told: its address, its frame and index, and whether it is told yet.
struct Current {
    at: String,
    frame: usize,
    index: usize,
    told: bool,
}

/// The kind pass of a top file over its walk: the same rules as [`Pass`] (the same limits,
/// spent on the same stored lengths, in the same order), its bytes taken from the walk, which
/// shows the members of every container in table order, depth first, as [`Pass`] goes. The walk
/// asks [`WalkPass::begin`] before it reads a member, tells [`WalkPass::listed`] the containers
/// it lists and shows each member to [`WalkPass::visit`], whole.
struct WalkPass<'a> {
    r: Reader,
    nested: Nested,
    cancel: &'a Cancel,
    cancelled: bool,
    /// Members left unknown past a limit.
    limited: usize,
    frames: Vec<Frame>,
    current: Option<Current>,
    pending: Option<Pending>,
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
            walked: true,
        });
        true
    }

    /// The walk lists the container `at`: the one the pass asked to go into gets its frame
    /// (the top file has one already).
    fn listed(&mut self, at: &str, kind: Kind, list: &[Member], entered: bool) {
        if self.pending.as_ref().is_none_or(|p| p.at != at) {
            self.settle_pending();
            return;
        }
        let Some(p) = self.pending.take() else {
            return;
        };
        let padding = container::padding(kind, list);
        let held_kind = p.kind.clone();
        if self.open(
            kind,
            padding,
            list.to_vec(),
            at,
            p.level,
            p.held,
            Some((p.index, p.kind)),
        ) {
            if let Some(frame) = self.frames.last_mut() {
                frame.walked = entered;
            }
        } else {
            self.frames[p.frame].kinds[p.index] = held_kind.map(|k| count_empty(k, 0));
        }
    }

    /// A container the pass asked to go into that the walk did not list (its table does not
    /// read): recorded without members, as [`Pass::nest`] records it.
    fn settle_pending(&mut self) {
        if let Some(p) = self.pending.take() {
            self.nested
                .insert(p.at, ContainerKinds::new(p.inner, Vec::new()));
            if let Some(frame) = self.frames.get_mut(p.frame) {
                frame.kinds[p.index] = p.kind.map(|k| count_empty(k, 0));
            }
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

    /// Tells the members of frame `f` before `to` the walk did not come to: those it never
    /// shows (empty slots, and those stored larger than 64 MiB or past a limit, as
    /// [`Pass::members`] tells them); any other stays unknown, and counts as past a limit when
    /// the walk did not go into the container.
    fn pass_over(&mut self, f: usize, to: usize) {
        let hit = self.r.hit;
        let frame = &mut self.frames[f];
        for i in frame.next..to {
            let m = &frame.shown[i];
            if m.is_empty() {
                frame.kinds[i] = Some(FileKind::empty());
            } else if hit || m.len() > members::MAX_MEMBER || !frame.walked {
                frame.limited += 1;
            }
        }
        frame.next = frame.next.max(to);
    }

    /// Comes to the member at `address`: one the walk is about to read (`fresh`, even when it
    /// is named as the one before), or one it shows (the member being told, again, unless it is
    /// told already: then another named alike, shown from the walk cache). Spends the limits on
    /// a member come to anew as [`Pass::members`] does. Whether its bytes are wanted.
    fn begin(&mut self, address: &str, fresh: bool) -> bool {
        if self.cancelled || self.cancel.is_cancelled() {
            self.cancelled = true;
            return false;
        }
        if let Some(c) = &self.current
            && c.at == address
            && !fresh
            && !c.told
        {
            return true;
        }
        self.current = None;
        self.settle_pending();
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
        if !self.r.unpacked_within() || m.len() > members::MAX_MEMBER {
            self.frames[f].limited += 1;
            return false;
        }
        // a CRILAYLA member of the top file is told by the plain prefix at its end, unpacked
        // (by the walk) only when that holds a container
        if f == 0 && m.stated == Stated::Packed(Wrap::Crilayla) {
            let len = m.len();
            let n = citrustool_archive::crilayla::PREFIX.min(len as usize);
            if let (Ok(head), Ok(tail)) = (
                self.top
                    .stored_part(&m, 0, citrustool_archive::crilayla::HEADER),
                self.top.stored_part(&m, len - n as u64, n),
            ) && let Some(kind) = crilayla_told(&head, &tail, len, self.frames[f].kind)
            {
                if self.r.spend((head.len() + n) as u64) {
                    self.frames[f].kinds[i] = Some(kind);
                } else {
                    self.frames[f].limited += 1;
                }
                return false;
            }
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
                self.frames[f].kinds[i] = told(self.frames[f].kind, &head, &tail, m.len());
                return false;
            }
        }
        if !self.r.spend(m.len()) {
            self.frames[f].limited += 1;
            return false;
        }
        self.current = Some(Current {
            at: address.to_string(),
            frame: f,
            index: i,
            told: false,
        });
        true
    }

    /// What the kind pass asks of the member the walk shows: its bytes whole, then into it when
    /// it holds a container.
    fn visit(&mut self, m: &members::Seen) -> Step {
        if !self.begin(m.address, false) {
            return Step::Skip;
        }
        if m.short || !m.whole {
            return Step::More;
        }
        let Some(c) = self.current.as_mut() else {
            return Step::Skip;
        };
        c.told = true;
        let (f, i) = (c.frame, c.index);
        let frame = &self.frames[f];
        let (holder, padding, level, held) = (frame.kind, frame.padding, frame.level, frame.held);
        let room = (2 * members::MAX_MEMBER)
            .saturating_sub(held)
            .min(members::MAX_MEMBER);
        // more than the levels above leave room for: unpacked by the walk, not by the pass
        let (kind, inner) = if m.codec.is_some() && m.head.len() as u64 > room {
            (None, None)
        } else {
            judged(holder, padding, m.codec, m.head)
        };
        match inner {
            Some(inner) if level + 1 < MAX_DEPTH => {
                let n = m.head.len() as u64;
                self.pending = Some(Pending {
                    at: m.address.to_string(),
                    frame: f,
                    index: i,
                    inner,
                    kind,
                    level: level + 1,
                    held: held + n,
                });
                Step::Enter
            }
            _ => {
                self.frames[f].kinds[i] = kind;
                Step::Skip
            }
        }
    }

    /// Closes the innermost frame: its record kept, the empty slots in it counted in the kind
    /// of the member holding it.
    fn close(&mut self) {
        self.settle_pending();
        let f = self.frames.len() - 1;
        if self.current.as_ref().is_some_and(|c| c.frame == f) {
            self.current = None;
        }
        let n = self.frames[f].shown.len();
        self.pass_over(f, n);
        let frame = self.frames.pop().expect("a frame to close");
        let slots: Vec<Slot> = frame
            .shown
            .iter()
            .zip(frame.kinds)
            .map(|(m, kind)| Slot::of(m, settled(kind, m.len())))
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

    /// The kinds of the top file `file` (a `kind` container) read within `limits`.
    fn done(&mut self, kind: Kind, limits: Limits, file: &str) -> (ArchiveKinds, Nested) {
        self.settle_pending();
        while !self.frames.is_empty() {
            self.close();
        }
        let limited = self.limited;
        let mut nested = std::mem::take(&mut self.nested);
        // the container asked for always has its record, if only to say how much was left unknown
        nested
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
            nested,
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
/// than leaves the levels above, holding `held` bytes, within 128 MiB), a container by
/// [`container::detect_whole`], else by [`detect_bytes`] (a pack member's texture footer before
/// its padding). A CRILAYLA member is told by its plain prefix ([`crilayla_told`]), unpacked only
/// when that holds a container.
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
    if stated == Stated::Packed(Wrap::Crilayla)
        && let Some(kind) = crilayla_told(&stored, &stored, stored.len() as u64, holder)
    {
        return Inside {
            kind: Some(kind),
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
    let (kind, inner) = judged(holder, padding, wrap, &plain);
    Inside {
        kind,
        inner: inner.map(|k| (k, plain)),
    }
}

/// What the member of a `holder` container (whose members carry `padding` bytes) holds whose
/// plain bytes are `plain`, stored as `wrap` packed them: [`stored_kind`] past the unpack, the
/// kind and the container in it, if any.
fn judged(
    holder: Kind,
    padding: usize,
    wrap: Option<Wrap>,
    plain: &[u8],
) -> (Option<FileKind>, Option<Kind>) {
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
    if let Some((inner, chain)) = container::detect_whole(plain, None, Some(holder)) {
        let kind = match (inner, chain) {
            (Kind::Pack, _) => pack_head(plain, len).map(|p| pack_file_kind(&p)),
            (Kind::LzChain, Some(c)) => Some(chain_kind(c.codec, Some(c.streams.len()))),
            (Kind::Obt | Kind::Bg4 | Kind::Rzpk | Kind::Farc | Kind::Cpk, _) => {
                container_kind(inner, plain, len as u64)
            }
            _ => detect_bytes("", head, tail, len as u64),
        }
        .unwrap_or(FileKind {
            category: Category::Archive,
            format: known_format(inner.name()).unwrap_or("Pack"),
            detail: None,
        });
        return (mark(Some(kind)), Some(inner));
    }
    let kind = if holder == Kind::Pack && wrap.is_none() {
        let last = &plain[len.saturating_sub(padding + TAIL)..];
        member_kind(head, last, len, padding)
    } else if wrap.is_some() {
        sound_inside(detect_bytes("", head, tail, len as u64), head, len as u64)
    } else {
        detect_bytes("", head, tail, len as u64)
    };
    (mark(kind.or_else(|| cri_in(holder, head))), None)
}

/// A member of a `holder` container told by its head and tail alone (a large plain one):
/// [`detect_bytes`], or CRI audio in a CPK ([`cri_in`]).
fn told(holder: Kind, head: &[u8], tail: &[u8], len: u64) -> Option<FileKind> {
    detect_bytes("", head, tail, len).or_else(|| cri_in(holder, head))
}

/// A CPK's ACB cue sheet or AWB wave bank, starting as `head`: only inside a CPK does an `@UTF`
/// or `AFS2` start tell.
fn cri_in(holder: Kind, head: &[u8]) -> Option<FileKind> {
    (holder == Kind::Cpk && citrustool_archive::cpk::is_cri_audio(head)).then(cri_audio)
}

/// The kind of a CRILAYLA member (in a `holder` container) of `len` stored bytes, from its first
/// stored bytes `head` and its last ones `tail` ([`crilayla_kind`], nothing decoded); none when it
/// is no sound CRILAYLA header or its plain prefix may hold a container (then it is unpacked).
fn crilayla_told(head: &[u8], tail: &[u8], len: u64, holder: Kind) -> Option<FileKind> {
    let kind = crilayla_kind(head, tail, len)?;
    let plain_len = citrustool_archive::crilayla::plain_len(head)?;
    let prefix = citrustool_archive::crilayla::prefix_of(tail)?;
    (!holds_container(prefix, plain_len, holder)).then_some(kind)
}

/// What the kind pass read of a member: its stored bytes, or its kind told from its head and
/// tail alone.
enum Got {
    Stored(Vec<u8>),
    Told(Option<FileKind>),
}

/// Whether a member of `len` bytes in a `holder` container, whose first stored bytes are `head`,
/// may hold a container: its head says so, starts a BG4, OBT, RZPK, FARC or CPK whose table runs
/// past it, or starts an LZ chain by the head probe ([`citrustool_archive::wrap::chain_by_head`]).
fn holds_container(head: &[u8], len: u64, holder: Kind) -> bool {
    use citrustool_archive::{bg4, cpk, farc, obt, rzpk, wrap};
    let past = |t: usize| t > head.len() && t as u64 <= len;
    container::detect_at(head, len, None, Some(holder)).is_some()
        || wrap::chain_by_head(head, len).is_some()
        || bg4::head_len(head).is_some_and(past)
        || obt::head_len(head).is_some_and(past)
        || rzpk::head_len(head).is_some_and(past)
        || farc::head_len(head).is_some_and(past)
        || cpk::head_len(head).is_some_and(past)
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
            } else if !self.r.unpacked_within() || m.len() > members::MAX_MEMBER {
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
            slots.push(Slot::of(m, settled(kind_here, m.len())));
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
    /// Per member, its name where the segment is its number ("" for none); left out when no
    /// member has one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    name: Vec<String>,
    /// Per member, the hash a hashed table keys it by in 8 hex digits ("" for none); left out
    /// when no member has one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hash: Vec<String>,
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
            name: if c.members.iter().any(|m| m.name.is_some()) {
                c.members
                    .iter()
                    .map(|m| m.name.clone().unwrap_or_default())
                    .collect()
            } else {
                Vec::new()
            },
            hash: if c.members.iter().any(|m| m.hash.is_some()) {
                c.members
                    .iter()
                    .map(|m| m.hash.map_or_else(String::new, |h| format!("{h:08x}")))
                    .collect()
            } else {
                Vec::new()
            },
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
            Kind::Rzpk,
            Kind::Farc,
            Kind::LzChain,
            Kind::Cpk,
        ]
        .into_iter()
        .find(|k| k.name() == c.container)?;
        let n = c.segment.len();
        if c.member.len() != n || ![0, n].contains(&c.name.len()) || ![0, n].contains(&c.hash.len())
        {
            return None;
        }
        let members = (0..n)
            .map(|i| {
                let m = member_back(&c.member[i])?;
                let name = c.name.get(i).filter(|n| !n.is_empty()).cloned();
                let hash = match c.hash.get(i).map(String::as_str) {
                    None | Some("") => None,
                    Some(h) if h.len() == 8 && h.bytes().all(|b| b.is_ascii_hexdigit()) => {
                        Some(u32::from_str_radix(h, 16).ok()?)
                    }
                    Some(_) => return None,
                };
                Some(Slot {
                    segment: c.segment[i].clone(),
                    size: m.size,
                    kind: settled(m.kind, m.size),
                    name,
                    hash,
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
                decoded: cache.decoded_limit,
            },
        },
    })
}
