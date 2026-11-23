//! GARC archives in a project's file tree: their entries, read from the tables alone, and what
//! each entry holds, found from its first bytes (LZ11 unpacked only as far as the test needs) and
//! cached in `.citrus/archive-kinds/<path>.toml`, keyed by the archive's size and modified time.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result, bail};
use citrus_core::output::Cancel;
use citrustool_archive::wrap::{self, Wrap};
use citrustool_archive::{Address, Garc, Pack, Sub, lz10, lz11, pack_head, read_tables};
use serde::{Deserialize, Serialize};

use crate::front::files::{FileNode, FileState};
use crate::front::kinds::{
    Category, FileKind, count_empty, detect_bytes, known_format, packed, settled,
};

/// The version of the kind rules: a cache made with other rules (or none) is read again. 1: kinds
/// by content (footer sizes, SARC/NARC/CTPK/CIA), Empty slots, the BCH note. 2: LZ10. 3: loose
/// packed files by their inner kind, details with commas. 4: NARC by its chunk chain.
const RULES: u32 = 4;

/// Where the kind cache lives, below the project.
pub const KINDS: &str = citrustool_archive::members::KINDS;

/// How much of an entry (or a member) the kind test looks at, at most, as for a project file.
const HEAD: usize = 64 * 1024;
/// How much is read first; more only where the format's table of contents asks for it.
const PROBE: usize = 4 * 1024;
/// A CLIM/FLIM texture names itself in its last 0x28 bytes.
const TAIL: usize = 0x28;
/// How much of an LZ11-packed pack is unpacked to tell its members' kinds; members past it stay
/// unknown. A pack stored plain is read member by member instead.
const PACK_VIEW: usize = 8 << 20;

/// What reading the kinds of one archive may cost at most. Sub-files may overlap, so a small
/// archive can name the same large pack thousands of times; past a limit the rest stays unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Bytes read from the archive.
    pub read: u64,
    /// Pack members listed.
    pub members: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            read: 256 << 20,
            members: 1_000_000,
        }
    }
}

impl Limits {
    /// The limits for `g`: 256 MiB or twice its data, whichever is more (a pack's members are
    /// told by unpacking it, so an archive of packs is read about once over).
    pub fn of(g: &Garc) -> Limits {
        let data = g
            .entries
            .iter()
            .flat_map(|e| &e.subs)
            .map(|s| s.end)
            .max()
            .unwrap_or(0);
        let l = Limits::default();
        Limits {
            read: l.read.max(data.saturating_mul(2)),
            ..l
        }
    }
}

/// What one sub-file holds; for a pack, its members too.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SubKind {
    pub kind: Option<FileKind>,
    pub members: Vec<MemberKind>,
}

/// A pack member: its size (with its trailing padding) and what it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberKind {
    pub size: u64,
    pub kind: Option<FileKind>,
}

/// The kinds of a GARC's sub-files, entry by entry and sub-file by sub-file in table order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ArchiveKinds {
    pub entries: Vec<Vec<SubKind>>,
    /// How many sub-files were left unknown (or without their members) past a [`Limits`] value.
    pub limited: usize,
    /// The limits the kinds were read with.
    pub limits: Limits,
}

impl ArchiveKinds {
    /// Whether these kinds have the shape of `g`'s tables.
    fn fits(&self, g: &Garc) -> bool {
        self.entries.len() == g.entries.len()
            && self
                .entries
                .iter()
                .zip(&g.entries)
                .all(|(k, e)| k.len() == e.subs.len())
    }

    /// The line a front end shows when a limit cut the reading short.
    pub fn problem(&self, path: &str) -> Option<String> {
        let l = self.limits;
        (self.limited > 0).then(|| {
            format!(
                "{path}: {} not read in full (limits: {} read, {} pack members)",
                crate::front::text::count(self.limited, "sub-file", "sub-files"),
                read_limit(l.read),
                l.members
            )
        })
    }
}

/// A read limit as a front end names it: in MiB, or in bytes when it is not a whole MiB.
fn read_limit(bytes: u64) -> String {
    if bytes % (1 << 20) == 0 {
        format!("{} MiB", bytes >> 20)
    } else {
        format!("{bytes} bytes")
    }
}

/// The tables of the GARC at `path`; no data is read.
pub fn tables(path: &Path) -> Result<Garc> {
    let mut file = File::open(path).with_context(|| format!("{}", path.display()))?;
    Ok(read_tables(&mut file)?)
}

/// The nodes below the GARC `path` (project-relative): one per sub-file, named `0012` (sub-file
/// 0) or `0012.1`, its path the member address, its size the stored length; a pack's members
/// (`::3`) below its entry. Kinds and members come from `kinds` when given. Entries without
/// sub-files are left out: no address names them.
pub fn nodes(path: &str, g: &Garc, kinds: Option<&ArchiveKinds>) -> Vec<FileNode> {
    let mut out = Vec::new();
    for (e, entry) in g.entries.iter().enumerate() {
        for (s, sub) in entry.subs.iter().enumerate() {
            let at = citrustool_archive::format(&Address {
                file: path.to_string(),
                entry: e,
                sub: s,
                member: None,
            });
            let name = at.rsplit_once("::").map_or("", |(_, n)| n).to_string();
            let known = kinds.and_then(|k| k.entries.get(e)?.get(s));
            let children: Vec<FileNode> = known
                .map(|k| {
                    k.members
                        .iter()
                        .enumerate()
                        .map(|(m, member)| leaf(format!("{at}::{m}"), format!("::{m}"), member))
                        .collect()
                })
                .unwrap_or_default();
            let empty = children.iter().filter(|c| is_empty(c)).count();
            let kind = settled(known.and_then(|k| k.kind.clone()), sub.length)
                .map(|kind| count_empty(kind, empty));
            out.push(FileNode {
                path: at,
                name,
                dir: false,
                state: FileState::Unchanged,
                size: Some(sub.length),
                kind,
                children,
            });
        }
    }
    out
}

fn leaf(path: String, name: String, member: &MemberKind) -> FileNode {
    FileNode {
        path,
        name,
        dir: false,
        state: FileState::Unchanged,
        size: Some(member.size),
        kind: settled(member.kind.clone(), member.size),
        children: Vec::new(),
    }
}

/// Whether `node` is an empty slot.
pub fn is_empty(node: &FileNode) -> bool {
    node.kind
        .as_ref()
        .is_some_and(|k| k.category == Category::Empty)
}

/// The nodes below the GARC `path` of the project at `root`, with the cached kinds when the cache
/// is still fresh; none when the archive does not read. Reads the tables and the cache only.
pub fn children(root: &Path, path: &str) -> Vec<FileNode> {
    let Ok(g) = tables(&root.join(path)) else {
        return Vec::new();
    };
    let kinds = cached(root, path, &g);
    nodes(path, &g, kinds.as_ref())
}

/// Marks the entries of the GARC `path` (the [`nodes`] below it) and their pack members that
/// differ from the archive's kept original as changed; nothing when no original is kept or the
/// comparison fails (the archive itself still shows its own state).
pub fn mark_changed(root: &Path, path: &str, nodes: &mut [FileNode]) {
    mark_changed_until(root, path, nodes, &Cancel::default());
}

/// [`mark_changed`], the compare stopping (and marking nothing) once `cancel` is set.
pub fn mark_changed_until(root: &Path, path: &str, nodes: &mut [FileNode], cancel: &Cancel) {
    let stop = || cancel.is_cancelled();
    let Ok(Some(changes)) = citrustool_archive::members::changes_until(root, path, &stop) else {
        return;
    };
    if changes.is_empty() {
        return;
    }
    for node in nodes {
        let Some(a) = citrustool_archive::parse(&node.path) else {
            continue;
        };
        let Some(members) = changes.get(&(a.entry, a.sub)) else {
            continue;
        };
        node.state = FileState::Changed;
        for (m, member) in node.children.iter_mut().enumerate() {
            if members.contains(&m) {
                member.state = FileState::Changed;
            }
        }
    }
}

/// An archive's tables and kinds, and why the kinds could not be cached, if they could not.
#[derive(Debug)]
pub struct KindsRead {
    pub garc: Garc,
    pub kinds: ArchiveKinds,
    pub not_cached: Option<String>,
}

/// The kinds of every sub-file of the GARC `path` (project-relative): from the cache when it is
/// fresh, else read from the entries' first bytes and stored in the cache. A cache that cannot be
/// written (a read-only project, a link out of the project) leaves the kinds as they are and says
/// why in [`KindsRead::not_cached`].
pub fn archive_kinds(root: &Path, path: &str, cancel: &Cancel) -> Result<KindsRead> {
    let file = root.join(path);
    let garc = tables(&file)?;
    if let Some(kinds) = cached(root, path, &garc) {
        return Ok(KindsRead {
            garc,
            kinds,
            not_cached: None,
        });
    }
    let before = key(&file)?;
    let kinds = detect_kinds(&file, &garc, cancel, Limits::of(&garc))?;
    // an archive changed while it was read gets no cache: the next call reads it again
    let not_cached = if key(&file)? == before {
        store(root, path, before, &kinds)
            .err()
            .map(|e| format!("{e:#}"))
    } else {
        Some("the archive changed while it was read".into())
    };
    Ok(KindsRead {
        garc,
        kinds,
        not_cached,
    })
}

/// The kinds of every sub-file of the GARC at `file`, read now and cached nowhere: a loose file
/// outside any project, only read.
pub fn file_kinds(file: &Path, cancel: &Cancel) -> Result<KindsRead> {
    let garc = tables(file)?;
    let kinds = detect_kinds(file, &garc, cancel, Limits::of(&garc))?;
    Ok(KindsRead {
        garc,
        kinds,
        not_cached: None,
    })
}

/// [`nodes`] of the GARC `path` with the kinds of [`archive_kinds`], built from the same tables.
pub fn expand(root: &Path, path: &str, cancel: &Cancel) -> Result<(Vec<FileNode>, KindsRead)> {
    let read = archive_kinds(root, path, cancel)?;
    Ok((nodes(path, &read.garc, Some(&read.kinds)), read))
}

/// What the kind cache of an archive is keyed by (its size and modified time), taken while the
/// cache fits: [`kinds_after_write`] takes the cache only for that state of the archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KindsKey(Key);

/// The key of the GARC `path` as it is now.
pub fn kinds_key(root: &Path, path: &str) -> Option<KindsKey> {
    key(&root.join(path)).ok().map(KindsKey)
}

/// After a write of the sub-files `written` of the GARC `path`: the kind cache made for the
/// archive as it was (`was`) is kept for every other sub-file, only the written ones are read
/// again, and it is stored for the archive as it is now. False when there was no such cache (the
/// next read finds every kind again). Writes of other sub-files by other programs since `was`
/// are not seen.
pub fn kinds_after_write(
    root: &Path,
    path: &str,
    was: KindsKey,
    written: &[(usize, usize)],
) -> Result<bool> {
    let file = root.join(path);
    let g = tables(&file)?;
    let Some(cache) = cache_path(root, path) else {
        return Ok(false);
    };
    let Ok(text) = std::fs::read_to_string(cache) else {
        return Ok(false);
    };
    let Some(mut kinds) = decode(&text, was.0, &g) else {
        return Ok(false);
    };
    let now = key(&file)?;
    let mut r = Reader {
        f: File::open(&file).with_context(|| format!("{}", file.display()))?,
        left: kinds.limits.read,
        members: kinds.limits.members,
        hit: false,
    };
    for &(e, s) in written {
        let (Some(sub), Some(slot)) = (
            g.sub(e, s),
            kinds.entries.get_mut(e).and_then(|subs| subs.get_mut(s)),
        ) else {
            continue;
        };
        *slot = sub_kind(&mut r, g.data_offset(), sub).unwrap_or_default();
    }
    if key(&file)? != now {
        return Ok(false);
    }
    store(root, path, now, &kinds)?;
    Ok(true)
}

/// Reads the archive within the limits; once one is reached, `hit` stays set.
struct Reader {
    f: File,
    left: u64,
    members: usize,
    hit: bool,
}

impl Reader {
    fn read(&mut self, at: u64, n: usize) -> std::io::Result<Vec<u8>> {
        if self.hit || n as u64 > self.left {
            self.hit = true;
            return Err(std::io::Error::other("the read limit is reached"));
        }
        self.left -= n as u64;
        self.f.seek(SeekFrom::Start(at))?;
        let mut out = vec![0; n];
        self.f.read_exact(&mut out)?;
        Ok(out)
    }
}

/// The kinds of every sub-file of the GARC at `file` (read as `g`), without the cache. A sub-file
/// that does not read (the archive changed under it) is unknown; so is the rest past a limit.
pub fn detect_kinds(
    file: &Path,
    g: &Garc,
    cancel: &Cancel,
    limits: Limits,
) -> Result<ArchiveKinds> {
    let mut r = Reader {
        f: File::open(file).with_context(|| format!("{}", file.display()))?,
        left: limits.read,
        members: limits.members,
        hit: false,
    };
    let mut kinds = ArchiveKinds {
        limits,
        ..ArchiveKinds::default()
    };
    for entry in &g.entries {
        let mut subs = Vec::with_capacity(entry.subs.len());
        for sub in &entry.subs {
            if cancel.is_cancelled() {
                bail!("cancelled");
            }
            // an empty slot is Empty past a limit too: nothing of it needs reading
            let kind = if sub.length == 0 {
                known(FileKind::empty())
            } else if r.hit {
                SubKind::default()
            } else {
                sub_kind(&mut r, g.data_offset(), sub).unwrap_or_default()
            };
            kinds.limited += usize::from(r.hit && sub.length != 0);
            subs.push(kind);
        }
        kinds.entries.push(subs);
    }
    Ok(kinds)
}

/// How an entry starting with `b` of `len` stored bytes seems packed, and the unpacked size its
/// header claims, when the stored length can be a stream of it: a stream stores at most 9 bytes
/// per 8 it makes, plus its header and a slot's padding. LZ10 also has to pass
/// [`lz10::looks_lz10`]: no trial decode beyond the head.
fn lz_size(b: &[u8], len: usize) -> Option<(Wrap, usize)> {
    let wrap = match b.first() {
        Some(0x11) => Wrap::Lz11,
        Some(0x10) if lz10::looks_lz10(b, len) => Wrap::Lz10,
        _ => return None,
    };
    let short = u32::from_le_bytes([*b.get(1)?, *b.get(2)?, *b.get(3)?, 0]);
    let size = if short == 0 {
        u32::from_le_bytes(b.get(4..8)?.try_into().ok()?)
    } else {
        short
    };
    let size = usize::try_from(size).ok().filter(|&s| s > 0)?;
    (size.saturating_add(size / 8).saturating_add(16) >= len).then_some((wrap, size))
}

/// The first `limit` unpacked bytes of `b`, packed with `wrap`.
fn prefix(wrap: Wrap, b: &[u8], limit: usize) -> Option<Vec<u8>> {
    match wrap {
        Wrap::Lz10 => lz10::decompress_prefix(b, limit).ok(),
        Wrap::Lz11 => lz11::decompress_prefix(b, limit).ok(),
        Wrap::Yaz0 => citrustool_archive::yaz0::decompress_prefix(b, limit).ok(),
    }
}

/// The first `limit` unpacked bytes of a packed entry of `len` stored bytes at `at`, claiming
/// `size`: a stream makes at least 8 bytes per 9 it stores, so that many stored bytes suffice.
fn unpacked(
    r: &mut Reader,
    at: u64,
    len: usize,
    (wrap, size): (Wrap, usize),
    limit: usize,
) -> std::io::Result<Option<Vec<u8>>> {
    let want = limit.min(size);
    let stored = r.read(at, len.min(want + want / 8 + 16))?;
    Ok(prefix(wrap, &stored, want))
}

fn known(kind: FileKind) -> SubKind {
    SubKind {
        kind: Some(kind),
        members: Vec::new(),
    }
}

/// How many first bytes the kind test wants of a file starting with `b`: a DARC's or SARC's names,
/// a CGFX's dictionaries, a pack's offset table; the probe for everything else.
fn wanted(b: &[u8]) -> usize {
    let at = |i: usize| b.get(i).copied().map_or(0, usize::from);
    let want = match b.get(..4) {
        Some(b"darc" | b"SARC") => HEAD,
        Some(b"CGFX") => (at(6) | at(7) << 8) + 8 + 16 * 8,
        _ if b.len() >= 4 && b[..2].iter().all(u8::is_ascii_uppercase) => {
            4 + 4 * ((at(2) | at(3) << 8) + 1)
        }
        _ => PROBE,
    };
    want.clamp(PROBE, HEAD)
}

/// `head` (the first bytes of a plain file of `len` at `at`) grown to what [`wanted`] asks for.
fn grow(r: &mut Reader, at: u64, len: usize, head: Vec<u8>) -> std::io::Result<Vec<u8>> {
    let want = wanted(&head).min(len);
    if want > head.len() {
        r.read(at, want)
    } else {
        Ok(head)
    }
}

fn sub_kind(r: &mut Reader, base: u64, sub: &Sub) -> std::io::Result<SubKind> {
    if sub.length == 0 {
        return Ok(known(FileKind::empty()));
    }
    let at = base + sub.start;
    let len = usize::try_from(sub.length).map_err(std::io::Error::other)?;
    let head = r.read(at, len.min(PROBE))?;
    // LZ first: a packed file's last stored bytes may look like a texture's footer
    if let Some(claim) = lz_size(&head, len)
        && let Some(kind) = lz_kind(r, at, len, claim)?
    {
        return Ok(kind);
    }
    let head = grow(r, at, len, head)?;
    if let Some(p) = pack_head(&head, len) {
        return raw_pack(r, at, &p);
    }
    let tail = if len <= head.len() {
        head[len.saturating_sub(TAIL)..].to_vec()
    } else {
        r.read(at + (len - TAIL) as u64, TAIL)?
    };
    Ok(detect_bytes("", &head, &tail, len as u64)
        .map(known)
        .unwrap_or_default())
}

/// The kind of a packed entry of `len` stored bytes with the claim of [`lz_size`], or none when
/// it is no stream after all.
fn lz_kind(
    r: &mut Reader,
    at: u64,
    len: usize,
    claim: (Wrap, usize),
) -> std::io::Result<Option<SubKind>> {
    let (wrap, size) = claim;
    let whole = len <= HEAD;
    let plain = if whole {
        // read whole, the stream must take every byte
        let whole = r.read(at, len)?;
        if wrap::detect(&whole) != Some(wrap) {
            return Ok(None);
        }
        prefix(wrap, &whole, size.min(HEAD))
    } else {
        // read in part, its start must unpack
        match unpacked(r, at, len, claim, PROBE)? {
            Some(plain) if wanted(&plain).min(size) > plain.len() => {
                unpacked(r, at, len, claim, wanted(&plain))?
            }
            plain => plain,
        }
    };
    let Some(plain) = plain else {
        return Ok(None);
    };
    if let Some(p) = pack_head(&plain, size) {
        let view = unpacked(r, at, len, claim, PACK_VIEW)?.unwrap_or(plain);
        let mut kind = pack_kind(r, &p, |m| {
            let end = m.end.min(view.len());
            let head = &view[m.start.min(end)..end.min(m.start.saturating_add(HEAD))];
            let last = if m.end <= view.len() {
                &view[m.start.max(m.end.saturating_sub(pack_align(&p) + TAIL))..m.end]
            } else {
                &[]
            };
            member_kind(head, last, m.len(), pack_align(&p))
        });
        kind.kind = kind.kind.map(|k| packed(k, wrap));
        return Ok(Some(kind));
    }
    let tail = if plain.len() == size {
        &plain[size.saturating_sub(TAIL)..]
    } else {
        &[]
    };
    let kind = match detect_bytes("", &plain, tail, size as u64) {
        Some(kind) => packed(kind, wrap),
        // only its head was looked at: a false LZ10 stays unknown, never a wrong kind
        None if wrap == Wrap::Lz10 && !whole => return Ok(None),
        None => FileKind {
            category: Category::Compressed,
            format: wrap.name(),
            detail: None,
        },
    };
    Ok(Some(known(kind)))
}

/// A pack stored plain: each member's first bytes and end read from the file.
fn raw_pack(r: &mut Reader, at: u64, p: &Pack) -> std::io::Result<SubKind> {
    let align = pack_align(p);
    let kind = pack_kind(r, p, |_| None);
    if kind.members.is_empty() {
        return Ok(kind);
    }
    let mut members = Vec::with_capacity(p.members.len());
    for m in &p.members {
        let size = m.len();
        let found = (|| -> std::io::Result<Option<FileKind>> {
            let head = r.read(at + m.start as u64, size.min(PROBE))?;
            let head = grow(r, at + m.start as u64, size, head)?;
            let last = if size <= head.len() {
                head[size.saturating_sub(align + TAIL)..].to_vec()
            } else {
                let n = size.min(align + TAIL);
                r.read(at + (m.end - n) as u64, n)?
            };
            Ok(member_kind(&head, &last, size, align))
        })();
        members.push(MemberKind {
            size: size as u64,
            kind: settled(found.unwrap_or_default(), size as u64),
        });
    }
    Ok(SubKind {
        kind: kind.kind,
        members,
    })
}

/// The alignment all member starts share (a power of two up to 0x1000), as the pack reader
/// measures it.
fn pack_align(p: &Pack) -> usize {
    let mut a = 0x1000;
    while a > 4 && p.members.iter().any(|m| m.start % a != 0) {
        a /= 2;
    }
    a
}

/// A member's kind from its first bytes and its last ones (`last`, ending at the member's end).
/// A member carries zero padding to the pack's alignment after its own end, so a texture's footer
/// is looked for before the padding: a CLIM/FLIM footer counts where its file size says the
/// member ends.
fn member_kind(head: &[u8], last: &[u8], size: usize, align: usize) -> Option<FileKind> {
    if size == 0 {
        return Some(FileKind::empty());
    }
    if head.is_empty() {
        return None;
    }
    let footer = (0..align)
        .step_by(4)
        .take_while(|pad| pad + TAIL <= last.len())
        .find_map(|pad| {
            let foot = last.len() - (pad + TAIL);
            let bytes = &last[foot..foot + TAIL];
            let named = matches!(&bytes[..4], b"CLIM" | b"FLIM");
            let length = u32::from_le_bytes(bytes[0x0C..0x10].try_into().ok()?) as usize;
            (named && length == size - pad).then_some((bytes, length))
        });
    let (tail, len) = footer.unwrap_or((&last[last.len().saturating_sub(TAIL)..], size));
    detect_bytes("", head, tail, len as u64)
}

/// A pack's kind and its members' (each told by `member`), unless the members would pass the
/// member limit: then the pack is listed without them and the limit counts as reached.
fn pack_kind(
    r: &mut Reader,
    p: &Pack,
    member: impl Fn(&std::ops::Range<usize>) -> Option<FileKind>,
) -> SubKind {
    let n = p.members.len();
    let magic = String::from_utf8_lossy(&p.magic);
    let kind = FileKind {
        category: Category::Archive,
        format: "Pack",
        detail: Some(format!(
            "{magic}, {n} {}",
            if n == 1 { "member" } else { "members" }
        )),
    };
    if n > r.members {
        r.hit = true;
        return known(kind);
    }
    r.members -= n;
    let members = p
        .members
        .iter()
        .map(|m| MemberKind {
            size: m.len() as u64,
            kind: member(m),
        })
        .collect();
    SubKind {
        kind: Some(kind),
        members,
    }
}

/// What the cache is keyed by: the archive's size and modified time (seconds, nanoseconds).
type Key = (u64, u64, u32);

fn key(file: &Path) -> Result<Key> {
    let meta = std::fs::metadata(file)?;
    let modified = meta
        .modified()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    Ok((meta.len(), modified.as_secs(), modified.subsec_nanos()))
}

/// The cache file of the GARC `path`; none for a path that would leave the project.
fn cache_path(root: &Path, path: &str) -> Option<PathBuf> {
    let rel = Path::new(path);
    if path.is_empty() || !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    Some(root.join(KINDS).join(format!("{path}.toml")))
}

#[derive(Serialize, Deserialize)]
struct Cache {
    /// The kind rules the cache was made with ([`RULES`]); none in a cache from before them.
    #[serde(default)]
    rules: u32,
    size: u64,
    modified: u64,
    nanos: u32,
    #[serde(default)]
    limited: usize,
    #[serde(default = "default_read")]
    read_limit: u64,
    #[serde(default = "default_members")]
    member_limit: usize,
    #[serde(default)]
    sub: Vec<CachedSub>,
}

fn default_read() -> u64 {
    Limits::default().read
}

fn default_members() -> usize {
    Limits::default().members
}

#[derive(Serialize, Deserialize)]
struct CachedSub {
    entry: usize,
    sub: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kind: Option<CachedKind>,
    /// One line per pack member, kept short (a pack may have thousands): `size`, or
    /// `size:Category:FORMAT` with `:detail` when there is one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    member: Vec<String>,
}

fn member_line(m: &MemberKind) -> String {
    match &m.kind {
        None => m.size.to_string(),
        Some(k) => {
            let mut line = format!("{}:{}:{}", m.size, k.category.label(), k.format);
            if let Some(detail) = &k.detail {
                line.push(':');
                line.push_str(detail);
            }
            line
        }
    }
}

/// A member line back; none when it does not read (the cache counts as stale).
fn member_back(line: &str) -> Option<MemberKind> {
    let mut parts = line.splitn(4, ':');
    let size = parts.next()?.parse().ok()?;
    let kind = match parts.next() {
        None => None,
        Some(category) => Some(FileKind {
            category: Category::parse(category)?,
            format: known_format(parts.next()?)?,
            detail: parts.next().map(str::to_string),
        }),
    };
    Some(MemberKind { size, kind })
}

#[derive(Serialize, Deserialize)]
struct CachedKind {
    category: String,
    format: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
}

impl CachedKind {
    fn of(kind: &FileKind) -> CachedKind {
        CachedKind {
            category: kind.category.label().to_string(),
            format: kind.format.to_string(),
            detail: kind.detail.clone(),
        }
    }

    /// The kind back; none when a name is not known (a cache of another version).
    fn kind(&self) -> Option<FileKind> {
        Some(FileKind {
            category: Category::parse(&self.category)?,
            format: known_format(&self.format)?,
            detail: self.detail.clone(),
        })
    }
}

/// Reads a cached kind back: `Err` when it does not read, so the whole cache counts as stale.
fn back(kind: &Option<CachedKind>) -> std::result::Result<Option<FileKind>, ()> {
    match kind {
        Some(k) => k.kind().map(Some).ok_or(()),
        None => Ok(None),
    }
}

/// The cached kinds of the GARC `path` (read as `g`), when the cache is there, reads, matches the
/// archive's size and modified time and has the shape of its tables.
pub fn cached(root: &Path, path: &str, g: &Garc) -> Option<ArchiveKinds> {
    let text = std::fs::read_to_string(cache_path(root, path)?).ok()?;
    decode(&text, key(&root.join(path)).ok()?, g)
}

/// The kinds a cache text holds, when it was made for `key` and has the shape of `g`.
fn decode(text: &str, key: Key, g: &Garc) -> Option<ArchiveKinds> {
    let cache: Cache = toml::from_str(text).ok()?;
    if cache.rules != RULES || (cache.size, cache.modified, cache.nanos) != key {
        return None;
    }
    let listed: usize = cache.sub.iter().map(|s| s.member.len()).sum();
    if listed > Limits::default().members {
        return None;
    }
    let mut records = cache.sub.into_iter();
    let mut entries = Vec::with_capacity(g.entries.len());
    for (e, entry) in g.entries.iter().enumerate() {
        let mut subs = Vec::with_capacity(entry.subs.len());
        for s in 0..entry.subs.len() {
            let r = records.next()?;
            if (r.entry, r.sub) != (e, s) {
                return None;
            }
            // an older cache has no Empty and no BCH note
            let members = r
                .member
                .iter()
                .map(|m| {
                    member_back(m).map(|m| MemberKind {
                        kind: settled(m.kind, m.size),
                        ..m
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            subs.push(SubKind {
                kind: settled(back(&r.kind).ok()?, entry.subs[s].length),
                members,
            });
        }
        entries.push(subs);
    }
    let kinds = ArchiveKinds {
        entries,
        limited: cache.limited,
        limits: Limits {
            read: cache.read_limit,
            members: cache.member_limit,
        },
    };
    (records.next().is_none() && kinds.fits(g)).then_some(kinds)
}

/// The cache text of `kinds`, made for `key`.
fn encode(key: Key, kinds: &ArchiveKinds) -> Result<String> {
    let mut sub = Vec::new();
    for (e, subs) in kinds.entries.iter().enumerate() {
        for (s, k) in subs.iter().enumerate() {
            sub.push(CachedSub {
                entry: e,
                sub: s,
                kind: k.kind.as_ref().map(CachedKind::of),
                member: k.members.iter().map(member_line).collect(),
            });
        }
    }
    let cache = Cache {
        rules: RULES,
        size: key.0,
        modified: key.1,
        nanos: key.2,
        limited: kinds.limited,
        read_limit: kinds.limits.read,
        member_limit: kinds.limits.members,
        sub,
    };
    Ok(toml::to_string(&cache)?)
}

fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// Refuses `dir` unless its deepest existing folder lies inside the project: no link on the way
/// out of it.
fn inside(root: &Path, dir: &Path) -> Result<()> {
    let root = std::fs::canonicalize(root)?;
    let existing = dir
        .ancestors()
        .find(|a| a.exists())
        .context("no folder of the cache exists")?;
    if !std::fs::canonicalize(existing)?.starts_with(&root) {
        bail!("{} leads out of the project", existing.display());
    }
    Ok(())
}

fn store(root: &Path, path: &str, key: Key, kinds: &ArchiveKinds) -> Result<()> {
    let target = cache_path(root, path).context("not a project path")?;
    let text = encode(key, kinds)?;
    let dir = target.parent().context("no parent")?;
    inside(root, dir)?;
    std::fs::create_dir_all(dir)?;
    inside(root, dir)?;
    let tmp = target.with_extension("toml.tmp");
    if is_link(&target) || is_link(&tmp) {
        bail!("{} is a link", target.display());
    }
    if tmp.exists() {
        std::fs::remove_file(&tmp)?;
    }
    let written = (|| -> Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(text.as_bytes())?;
        drop(f);
        std::fs::rename(&tmp, &target)?;
        Ok(())
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use citrus_core::project::LoadedProject;
    use citrustool_archive::testing::{SubSpec, garc_bytes, pack_bytes};

    use crate::front::files::file_tree;

    const GARC: &str = "0000/romfs/a/0/8/0";

    fn msbt() -> Vec<u8> {
        let mut b = b"MsgStdBn".to_vec();
        b.extend([0u8; 40]);
        b
    }

    fn cstm() -> Vec<u8> {
        let mut b = b"CSTM".to_vec();
        b.extend([1u8; 60]);
        b
    }

    /// Bytes no LZ11 stream makes much smaller, with an LZ11-like start.
    fn noise(n: usize, seed: u32) -> Vec<u8> {
        let mut x = seed | 1;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect()
    }

    fn one(bytes: Vec<u8>) -> Vec<SubSpec> {
        vec![(0, bytes, 0)]
    }

    /// The fixture project with `garc` written at [`GARC`].
    fn project_with(garc: &[u8]) -> (crate::front::testing::Fixture, PathBuf) {
        let f = crate::front::testing::fixture();
        let project = f.dir.path().join("project");
        let file = project.join(GARC);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, garc).unwrap();
        (f, project)
    }

    fn find<'a>(nodes: &'a [FileNode], path: &str) -> Option<&'a FileNode> {
        nodes.iter().find_map(|n| {
            if n.path == path {
                Some(n)
            } else {
                find(&n.children, path)
            }
        })
    }

    fn tree(project: &Path) -> Vec<FileNode> {
        file_tree(&LoadedProject::load(project, &Cancel::default()).unwrap())
    }

    #[test]
    fn garc_lists_its_entries() {
        let garc = garc_bytes(0x0400, 4, &[one(msbt()), vec![], one(b"abc".to_vec())]);
        let (_f, project) = project_with(&garc);
        let tree = tree(&project);
        let node = find(&tree, GARC).unwrap();
        assert!(!node.dir);
        assert_eq!(node.kind.as_ref().unwrap().format, "GARC");
        assert_eq!(
            node.kind.as_ref().unwrap().detail.as_deref(),
            Some("3 entries")
        );
        let names: Vec<&str> = node.children.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["0000", "0002"]);
        let last = &node.children[1];
        assert_eq!(last.path, format!("{GARC}::0002"));
        assert_eq!(last.size, Some(3));
        // nothing read yet: no kinds
        assert!(node.children.iter().all(|c| c.kind.is_none()));
    }

    #[test]
    fn sub_files_listed() {
        let garc = garc_bytes(
            0x0600,
            0x80,
            &[vec![(0, msbt(), 0), (3, b"xy".to_vec(), 0)], one(cstm())],
        );
        let (_f, project) = project_with(&garc);
        let tree = tree(&project);
        let node = find(&tree, GARC).unwrap();
        let rows: Vec<(&str, &str, Option<u64>)> = node
            .children
            .iter()
            .map(|c| (c.name.as_str(), c.path.as_str(), c.size))
            .collect();
        assert_eq!(
            rows,
            [
                ("0000", &*format!("{GARC}::0000"), Some(48)),
                ("0000.1", &*format!("{GARC}::0000.1"), Some(2)),
                ("0001", &*format!("{GARC}::0001"), Some(64)),
            ]
        );
    }

    #[test]
    fn a_narc_sub_file_is_tagged_by_its_chunks() {
        use citrustool_archive::testing::narc_bytes;
        let files: Vec<(String, Vec<u8>)> =
            (0..3000).map(|i| (format!("f{i}"), vec![1; 40])).collect();
        let files: Vec<(&str, &[u8])> = files.iter().map(|(n, b)| (n.as_str(), &b[..])).collect();
        let large = narc_bytes(false, true, 4, &files);
        assert!(large.len() > HEAD, "its tables run past the head");
        let mut bare = b"NARC\xfe\xff".to_vec();
        bare.resize(0x40, 0);
        let garc = garc_bytes(
            0x0400,
            4,
            &[
                one(narc_bytes(false, false, 4, &[("x", b"abc")])),
                one(large),
                one(lz11::compress(&narc_bytes(true, true, 4, &[("y", b"z")]))),
                one(bare),
            ],
        );
        let (_f, project) = project_with(&garc);
        let kinds = archive_kinds(&project, GARC, &Cancel::default())
            .unwrap()
            .kinds;
        let k = |e: usize| kinds.entries[e][0].kind.clone().map(|k| k.describe());
        assert_eq!(k(0).as_deref(), Some("NARC"));
        assert_eq!(k(1).as_deref(), Some("NARC"));
        assert_eq!(k(2).as_deref(), Some("NARC, LZ11"));
        assert_eq!(k(3), None, "magic and mark alone");
    }

    #[test]
    fn kinds_from_content_after_lz11() {
        let mut big = b"CSTM".to_vec();
        big.extend(noise(200_000, 7));
        let mut fake = vec![0x11, 0x08, 0, 0];
        fake.extend(noise(40, 3));
        let garc = garc_bytes(
            0x0400,
            4,
            &[
                one(lz11::compress(&msbt())),
                one(cstm()),
                one(fake),
                one(lz11::compress(&noise(500, 9))),
                one(lz11::compress(&big)),
                one(b"plain".to_vec()),
            ],
        );
        assert!(lz11::compress(&big).len() > HEAD + HEAD / 8 + 16);
        let (_f, project) = project_with(&garc);
        let kinds = archive_kinds(&project, GARC, &Cancel::default())
            .unwrap()
            .kinds;
        let k = |e: usize| kinds.entries[e][0].kind.clone();
        let msbt = k(0).unwrap();
        assert_eq!((msbt.category, msbt.format), (Category::Text, "MSBT"));
        assert_eq!(msbt.describe(), "MSBT, LZ11");
        assert_eq!(k(1).unwrap().format, "BCSTM");
        assert_eq!(k(1).unwrap().detail, None);
        assert_eq!(k(2), None, "a 0x11 start that is no stream");
        let packed = k(3).unwrap();
        assert_eq!(
            (packed.category, packed.format),
            (Category::Compressed, "LZ11")
        );
        assert_eq!(k(4).unwrap().describe(), "BCSTM, LZ11");
        assert_eq!(k(5), None);
    }

    #[test]
    fn kinds_from_content_after_lz10() {
        use citrustool_archive::lz10;
        let mut big = b"CSTM".to_vec();
        big.extend(noise(200_000, 7));
        // the type byte and a fitting size, but a first reference before the start
        let mut fake = vec![0x10, 0x08, 0, 0, 0x80, 0, 0];
        fake.extend(noise(40, 3));
        let garc = garc_bytes(
            0x0400,
            4,
            &[
                one(lz10::compress(&msbt())),
                one(fake),
                one(lz10::compress(&noise(500, 9))),
                one(lz10::compress(&big)),
                one(lz10::compress(&pack_bytes(
                    b"AD",
                    0x80,
                    &[&msbt(), &cstm()],
                ))),
            ],
        );
        assert!(lz10::compress(&big).len() > HEAD + HEAD / 8 + 16);
        let (_f, project) = project_with(&garc);
        let kinds = archive_kinds(&project, GARC, &Cancel::default())
            .unwrap()
            .kinds;
        let k = |e: usize| kinds.entries[e][0].kind.clone();
        assert_eq!(k(0).unwrap().describe(), "MSBT, LZ10");
        assert_eq!(k(1), None, "a 0x10 start that is no stream");
        let packed = k(2).unwrap();
        assert_eq!(
            (packed.category, packed.format),
            (Category::Compressed, "LZ10")
        );
        assert_eq!(k(3).unwrap().describe(), "BCSTM, LZ10");
        assert!(k(4).unwrap().describe().ends_with("LZ10"), "{:?}", k(4));
        assert_eq!(kinds.entries[4][0].members.len(), 2);
    }

    #[test]
    fn pack_shows_its_members() {
        let inner = pack_bytes(b"AD", 0x80, &[&msbt(), &cstm(), b""]);
        let raw = pack_bytes(b"BM", 4, &[&cstm()]);
        let garc = garc_bytes(0x0400, 4, &[one(lz11::compress(&inner)), one(raw)]);
        let (_f, project) = project_with(&garc);
        // before the kinds are read, an entry has no members
        assert!(
            find(&tree(&project), &format!("{GARC}::0000"))
                .unwrap()
                .children
                .is_empty()
        );
        archive_kinds(&project, GARC, &Cancel::default()).unwrap();
        let tree = tree(&project);
        let entry = find(&tree, &format!("{GARC}::0000")).unwrap();
        assert_eq!(
            entry.kind.as_ref().unwrap().describe(),
            "Pack, AD, 3 members, 1 empty, LZ11"
        );
        let rows: Vec<(&str, &str, Option<u64>, Option<&str>)> = entry
            .children
            .iter()
            .map(|c| {
                (
                    c.name.as_str(),
                    c.path.as_str(),
                    c.size,
                    c.kind.as_ref().map(|k| k.format),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                (
                    "::0",
                    &*format!("{GARC}::0000::0"),
                    Some(0x80),
                    Some("MSBT")
                ),
                (
                    "::1",
                    &*format!("{GARC}::0000::1"),
                    Some(0x80),
                    Some("BCSTM")
                ),
                ("::2", &*format!("{GARC}::0000::2"), Some(0), Some("Empty")),
            ]
        );
        let raw = find(&tree, &format!("{GARC}::0001")).unwrap();
        assert_eq!(raw.kind.as_ref().unwrap().describe(), "Pack, BM, 1 member");
        assert_eq!(raw.children[0].kind.as_ref().unwrap().format, "BCSTM");
    }

    #[test]
    fn changed_entries_and_members_are_marked() {
        let inner = pack_bytes(b"AD", 4, &[&msbt(), &cstm()]);
        let garc = garc_bytes(
            0x0400,
            4,
            &[
                one(b"plain".to_vec()),
                one(lz11::compress(&inner)),
                one(cstm()),
            ],
        );
        let (_f, project) = project_with(&garc);
        archive_kinds(&project, GARC, &Cancel::default()).unwrap();
        let state =
            |tree: &[FileNode], at: &str| find(tree, &format!("{GARC}::{at}")).unwrap().state;
        let before = tree(&project);
        assert_eq!(state(&before, "0001"), FileState::Unchanged);
        citrustool_archive::members::write(&project, &format!("{GARC}::0001::1"), b"CSTMnew")
            .unwrap();
        citrustool_archive::members::write(&project, &format!("{GARC}::0002"), b"CSTMother")
            .unwrap();
        // the kinds are read again for the changed archive
        let (mut nodes, _) = expand(&project, GARC, &Cancel::default()).unwrap();
        mark_changed(&project, GARC, &mut nodes);
        assert_eq!(state(&nodes, "0000"), FileState::Unchanged);
        assert_eq!(state(&nodes, "0001"), FileState::Changed);
        assert_eq!(state(&nodes, "0001::0"), FileState::Unchanged);
        assert_eq!(state(&nodes, "0001::1"), FileState::Changed);
        assert_eq!(state(&nodes, "0002"), FileState::Changed);
        // the file tree marks them too
        let after = tree(&project);
        assert_eq!(state(&after, "0002"), FileState::Changed);
        assert_eq!(state(&after, "0000"), FileState::Unchanged);
    }

    #[test]
    fn same_size_and_grown_edits_are_both_marked_and_a_stop_marks_none() {
        let garc = garc_bytes(
            0x0400,
            4,
            &[
                one(b"aaaa".to_vec()),
                one(b"bbbb".to_vec()),
                one(b"cc".to_vec()),
            ],
        );
        let (_f, project) = project_with(&garc);
        let at = |e: &str| format!("{GARC}::{e}");
        // the same size: the tables stay as they were, only the bytes tell
        citrustool_archive::members::write(&project, &at("0000"), b"AAAA").unwrap();
        citrustool_archive::members::write(&project, &at("0002"), b"grown longer").unwrap();
        let state = |nodes: &[FileNode], e: &str| find(nodes, &at(e)).unwrap().state;
        let mut nodes = children(&project, GARC);
        mark_changed(&project, GARC, &mut nodes);
        assert_eq!(state(&nodes, "0000"), FileState::Changed);
        assert_eq!(state(&nodes, "0001"), FileState::Unchanged);
        assert_eq!(state(&nodes, "0002"), FileState::Changed);
        let stopped = Cancel::default();
        stopped.cancel();
        let mut nodes = children(&project, GARC);
        mark_changed_until(&project, GARC, &mut nodes, &stopped);
        assert!(nodes.iter().all(|n| n.state == FileState::Unchanged));
    }

    #[test]
    fn kind_cache_reused_and_rebuilt_on_change() {
        let garc = garc_bytes(0x0400, 4, &[one(msbt()), one(cstm())]);
        let (_f, project) = project_with(&garc);
        let cancel = Cancel::default();
        let first = archive_kinds(&project, GARC, &cancel).unwrap().kinds;
        let cache = project.join(KINDS).join(format!("{GARC}.toml"));
        let text = std::fs::read_to_string(&cache).unwrap();
        assert!(text.contains("format = \"MSBT\""), "{text}");
        // reused: an edit of the cache shows
        std::fs::write(&cache, text.replace("\"MSBT\"", "\"BCH\"")).unwrap();
        let again = archive_kinds(&project, GARC, &cancel).unwrap().kinds;
        assert_eq!(again.entries[0][0].kind.as_ref().unwrap().format, "BCH");
        // a cache that does not read or names an unknown format is read again
        std::fs::write(&cache, text.replace("\"MSBT\"", "\"NOPE\"")).unwrap();
        assert_eq!(archive_kinds(&project, GARC, &cancel).unwrap().kinds, first);
        std::fs::write(&cache, "garbage = [").unwrap();
        assert_eq!(archive_kinds(&project, GARC, &cancel).unwrap().kinds, first);
        std::fs::write(&cache, text.replace("\"MSBT\"", "\"BCH\"")).unwrap();
        // rebuilt: the archive changed (another size)
        let changed = garc_bytes(0x0400, 4, &[one(cstm()), one(msbt()), one(msbt())]);
        std::fs::write(project.join(GARC), changed).unwrap();
        let rebuilt = archive_kinds(&project, GARC, &cancel).unwrap().kinds;
        assert_eq!(rebuilt.entries.len(), 3);
        assert_eq!(rebuilt.entries[0][0].kind.as_ref().unwrap().format, "BCSTM");
        assert_eq!(rebuilt.entries[1][0].kind.as_ref().unwrap().format, "MSBT");
        // the tree reads the fresh cache
        let tree = tree(&project);
        let entry = find(&tree, &format!("{GARC}::0002")).unwrap();
        assert_eq!(entry.kind.as_ref().unwrap().format, "MSBT");
    }

    #[test]
    fn a_cache_of_other_rules_is_read_again() {
        let garc = garc_bytes(0x0400, 4, &[one(msbt())]);
        let (_f, project) = project_with(&garc);
        let cancel = Cancel::default();
        let first = archive_kinds(&project, GARC, &cancel).unwrap().kinds;
        let cache = project.join(KINDS).join(format!("{GARC}.toml"));
        let text = std::fs::read_to_string(&cache).unwrap();
        assert!(text.starts_with(&format!("rules = {RULES}\n")), "{text}");
        // a cache from before the rules (no field) or of other rules holds old-rule tags
        let tagged = text.replace("\"MSBT\"", "\"BCH\"");
        for old in [
            tagged.replacen(&format!("rules = {RULES}\n"), "", 1),
            tagged.replacen(&format!("rules = {RULES}\n"), "rules = 0\n", 1),
        ] {
            std::fs::write(&cache, &old).unwrap();
            let read = archive_kinds(&project, GARC, &cancel).unwrap();
            assert_eq!(read.kinds, first);
            assert_eq!(std::fs::read_to_string(&cache).unwrap(), text, "rebuilt");
        }
    }

    #[test]
    fn cancelled_detection_writes_no_cache() {
        let garc = garc_bytes(0x0400, 4, &[one(msbt())]);
        let (_f, project) = project_with(&garc);
        let cancel = Cancel::default();
        cancel.cancel();
        assert!(archive_kinds(&project, GARC, &cancel).is_err());
        assert!(!project.join(KINDS).exists());
    }

    #[test]
    fn no_cache_outside_the_project() {
        assert!(cache_path(Path::new("/p"), "../x").is_none());
        assert!(cache_path(Path::new("/p"), "/abs").is_none());
        assert!(cache_path(Path::new("/p"), "").is_none());
        assert!(cache_path(Path::new("/p"), "0000/romfs/a").is_some());
    }

    /// The bytes this thread has read so far (Linux); none elsewhere.
    fn thread_reads() -> Option<u64> {
        let io = std::fs::read_to_string("/proc/thread-self/io").ok()?;
        io.lines()
            .find_map(|l| l.strip_prefix("rchar: "))?
            .trim()
            .parse()
            .ok()
    }

    /// `garc` with the sub-files of entries `1..` pointing at entry 0's bytes (sub-files may
    /// overlap; the reader allows it).
    fn overlapping(garc: &mut [u8], entries: usize) {
        let fatb = 0x1C + 12 + 4 * entries + 12;
        let first = garc[fatb + 4..fatb + 16].to_vec();
        for e in 1..entries {
            let at = fatb + 16 * e + 4;
            garc[at..at + 12].copy_from_slice(&first);
        }
    }

    #[test]
    fn overlapping_sub_files_stop_at_the_limits() {
        let members: Vec<Vec<u8>> = (0..100).map(|_| cstm()).collect();
        let refs: Vec<&[u8]> = members.iter().map(Vec::as_slice).collect();
        let pack = pack_bytes(b"AD", 4, &refs);
        let mut specs = vec![one(pack.clone())];
        specs.extend((1..50).map(|_| one(b"x".to_vec())));
        let mut garc = garc_bytes(0x0400, 4, &specs);
        overlapping(&mut garc, 50);
        let (_f, project) = project_with(&garc);
        let file = project.join(GARC);
        let g = tables(&file).unwrap();
        assert!(
            g.entries
                .iter()
                .all(|e| e.subs[0].length == pack.len() as u64)
        );
        let cancel = Cancel::default();
        let few_members = Limits {
            read: u64::MAX,
            members: 1000,
        };
        let k = detect_kinds(&file, &g, &cancel, few_members).unwrap();
        let listed: Vec<usize> = k.entries.iter().map(|e| e[0].members.len()).collect();
        assert_eq!(listed[..10], [100; 10]);
        assert!(listed[10..].iter().all(|&n| n == 0));
        assert_eq!(k.entries[10][0].kind.as_ref().unwrap().format, "Pack");
        assert!(k.entries[11..].iter().all(|e| e[0].kind.is_none()));
        assert_eq!(k.limited, 40);
        assert_eq!(
            k.problem(GARC).unwrap(),
            format!(
                "{GARC}: 40 sub-files not read in full (limits: {} bytes read, 1000 pack members)",
                u64::MAX
            )
        );
        let little_read = Limits {
            read: 20 * pack.len() as u64,
            members: usize::MAX,
        };
        let k = detect_kinds(&file, &g, &cancel, little_read).unwrap();
        assert!(k.limited > 0 && k.limited < 50, "{}", k.limited);
        assert!(k.problem(GARC).unwrap().contains(&format!(
            "(limits: {} bytes read, {} pack members)",
            20 * pack.len(),
            usize::MAX
        )));
        // the limits used are kept in the cache
        let key = key(&file).unwrap();
        assert_eq!(decode(&encode(key, &k).unwrap(), key, &g).unwrap(), k);
        assert!(k.entries[49][0].kind.is_none());
        // the default limits grow with the archive, never below 256 MiB
        assert_eq!(Limits::of(&g).read, 256 << 20);
        assert_eq!(
            detect_kinds(&file, &g, &cancel, Limits::of(&g))
                .unwrap()
                .limited,
            0
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_kind_cache_folder_is_not_written_through() {
        let garc = garc_bytes(0x0400, 4, &[one(msbt())]);
        let (_f, project) = project_with(&garc);
        let outside = tempfile::tempdir().unwrap();
        let kinds_dir = project.join(KINDS);
        std::fs::create_dir_all(kinds_dir.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(outside.path(), &kinds_dir).unwrap();
        let cancel = Cancel::default();
        let read = archive_kinds(&project, GARC, &cancel).unwrap();
        assert_eq!(
            read.kinds.entries[0][0].kind.as_ref().unwrap().format,
            "MSBT"
        );
        assert!(read.not_cached.unwrap().contains("out of the project"));
        assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
        // a linked temporary file is not written through either
        std::fs::remove_file(&kinds_dir).unwrap();
        let target = cache_path(&project, GARC).unwrap();
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        let victim = outside.path().join("victim");
        std::fs::write(&victim, b"keep").unwrap();
        let tmp = target.with_extension("toml.tmp");
        std::os::unix::fs::symlink(&victim, &tmp).unwrap();
        assert!(
            archive_kinds(&project, GARC, &cancel)
                .unwrap()
                .not_cached
                .is_some()
        );
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep");
        // a failed rename leaves no temporary file
        std::fs::remove_file(&tmp).unwrap();
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("x"), b"").unwrap();
        assert!(
            archive_kinds(&project, GARC, &cancel)
                .unwrap()
                .not_cached
                .is_some()
        );
        assert!(!tmp.exists());
    }

    /// A BCLIM of `n` image bytes: the image, then the 0x28-byte footer with its file size.
    fn bclim(n: usize) -> Vec<u8> {
        let mut b = vec![0u8; n];
        b.extend(b"CLIM");
        b.extend(0xFEFFu16.to_le_bytes());
        b.extend(0x14u16.to_le_bytes());
        b.extend(0x0202_0000u32.to_le_bytes());
        b.extend(((n + TAIL) as u32).to_le_bytes());
        b.resize(n + TAIL, 0);
        b
    }

    #[test]
    fn padded_texture_members_are_told_by_their_footer() {
        let image = bclim(100);
        let pack = pack_bytes(b"AD", 0x80, &[&image, &cstm()]);
        let garc = garc_bytes(0x0400, 4, &[one(pack.clone()), one(lz11::compress(&pack))]);
        let (_f, project) = project_with(&garc);
        let k = archive_kinds(&project, GARC, &Cancel::default())
            .unwrap()
            .kinds;
        for e in 0..2 {
            let members = &k.entries[e][0].members;
            assert_eq!(members[0].size, 0x80 * 2, "padded to the alignment");
            assert_eq!(
                members[0].kind.as_ref().unwrap().format,
                "BCLIM",
                "entry {e}"
            );
            assert_eq!(members[1].kind.as_ref().unwrap().format, "BCSTM");
        }
        // a footer whose size does not say the member ends there does not count
        let mut wrong = bclim(100);
        wrong[100 + 0x0C] = 0x77;
        let pack = pack_bytes(b"AD", 0x80, &[&wrong]);
        let (_f, project) = project_with(&garc_bytes(0x0400, 4, &[one(pack)]));
        let k = archive_kinds(&project, GARC, &Cancel::default())
            .unwrap()
            .kinds;
        assert_eq!(k.entries[0][0].members[0].kind, None);
    }

    #[test]
    fn plain_pack_members_far_in_are_read() {
        let big = vec![0u8; 1_300_000];
        let pack = pack_bytes(b"AD", 4, &[&big, &cstm()]);
        let (_f, project) = project_with(&garc_bytes(0x0400, 4, &[one(pack)]));
        let k = archive_kinds(&project, GARC, &Cancel::default())
            .unwrap()
            .kinds;
        assert_eq!(
            k.entries[0][0].members[1].kind.as_ref().unwrap().format,
            "BCSTM"
        );
    }

    #[test]
    fn a_large_entry_claiming_a_small_stream_is_no_lz11() {
        // a whole stream of 0x100 bytes, then far more than it could have stored
        let mut fake = literal_stream(&[0x41; 0x100]);
        fake.extend(noise(HEAD + 10_000, 5));
        let (_f, project) = project_with(&garc_bytes(0x0400, 4, &[one(fake)]));
        let k = archive_kinds(&project, GARC, &Cancel::default())
            .unwrap()
            .kinds;
        assert_eq!(k.entries[0][0].kind, None);
    }

    /// An LZ11 stream of literals only: a flag byte of 0 before each 8 bytes.
    fn literal_stream(plain: &[u8]) -> Vec<u8> {
        let n = plain.len() as u32;
        let mut out = vec![0x11, n as u8, (n >> 8) as u8, (n >> 16) as u8];
        for chunk in plain.chunks(8) {
            out.push(0);
            out.extend(chunk);
        }
        out
    }

    #[test]
    fn a_packed_entry_with_a_footer_like_end_is_lz11() {
        // find a length whose stored end puts "CLIM" inside one group of literals
        let (plain, stored) = (800usize..900)
            .find_map(|n| {
                let len = 4 + n.div_ceil(8) * 9;
                let t = len - TAIL;
                let (group, place) = ((t - 4) / 9, (t - 4) % 9);
                (n % 8 == 0 && (1..=5).contains(&place)).then(|| {
                    let mut plain = vec![0u8; n];
                    let at = group * 8 + place - 1;
                    plain[at..at + 4].copy_from_slice(b"CLIM");
                    let stored = literal_stream(&plain);
                    (plain, stored)
                })
            })
            .unwrap();
        assert_eq!(&stored[stored.len() - TAIL..][..4], b"CLIM");
        assert_eq!(lz11::decompress(&stored).unwrap(), plain);
        let (_f, project) = project_with(&garc_bytes(0x0400, 4, &[one(stored)]));
        let k = archive_kinds(&project, GARC, &Cancel::default())
            .unwrap()
            .kinds;
        let kind = k.entries[0][0].kind.clone().unwrap();
        assert_eq!((kind.category, kind.format), (Category::Compressed, "LZ11"));
    }

    #[test]
    fn a_sub_file_that_does_not_read_is_unknown() {
        let garc = garc_bytes(0x0400, 4, &[one(msbt()), one(cstm())]);
        let (_f, project) = project_with(&garc);
        let file = project.join(GARC);
        let g = tables(&file).unwrap();
        // the archive shrinks under the reader
        let f = std::fs::OpenOptions::new().write(true).open(&file).unwrap();
        f.set_len(g.data_offset() + 10).unwrap();
        let k = detect_kinds(&file, &g, &Cancel::default(), Limits::default()).unwrap();
        assert_eq!(
            k.entries,
            [vec![SubKind::default()], vec![SubKind::default()]]
        );
        assert_eq!(k.limited, 0);
    }

    #[test]
    fn kinds_after_write_reads_only_the_written_entries() {
        let garc = garc_bytes(
            0x0400,
            4,
            &[one(msbt()), one(cstm()), one(b"plain".to_vec())],
        );
        let (_f, project) = project_with(&garc);
        let before = archive_kinds(&project, GARC, &Cancel::default()).unwrap();
        let old = before.kinds.clone();
        let key = kinds_key(&project, GARC).unwrap();
        citrustool_archive::members::write(&project, &format!("{GARC}::0002"), &cstm()).unwrap();
        // the cache no longer fits the archive; after the write only entry 2 is read again
        assert!(cached(&project, GARC, &tables(&project.join(GARC)).unwrap()).is_none());
        // a cache made for another state of the archive than the one named is not taken
        let after = kinds_key(&project, GARC).unwrap();
        assert!(!kinds_after_write(&project, GARC, after, &[(2, 0)]).unwrap());
        assert!(kinds_after_write(&project, GARC, key, &[(2, 0)]).unwrap());
        let g = tables(&project.join(GARC)).unwrap();
        let now = cached(&project, GARC, &g).expect("fresh again");
        assert_eq!(now.entries[0], old.entries[0]);
        assert_eq!(now.entries[1], old.entries[1]);
        assert_eq!(
            now.entries[2][0].kind.as_ref().map(|k| k.format),
            Some("BCSTM")
        );
        // no cache: nothing to update
        std::fs::remove_dir_all(project.join(KINDS)).unwrap();
        assert!(!kinds_after_write(&project, GARC, key, &[(2, 0)]).unwrap());
    }

    #[test]
    fn another_program_then_a_member_save_reads_everything_again() {
        let garc = garc_bytes(
            0x0400,
            4,
            &[one(msbt()), one(cstm()), one(b"plain".to_vec())],
        );
        let (_f, project) = project_with(&garc);
        archive_kinds(&project, GARC, &Cancel::default()).unwrap();
        let seen = kinds_key(&project, GARC).unwrap();
        // another program puts a stream into entry 0 (the cache is left as it was)
        let other = garc_bytes(
            0x0400,
            4,
            &[one(cstm()), one(cstm()), one(b"plain".to_vec())],
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(project.join(GARC), other).unwrap();
        // then a member save: the cache no longer belongs to the archive and goes
        citrustool_archive::members::write(&project, &format!("{GARC}::0002"), b"other").unwrap();
        assert!(!kinds_after_write(&project, GARC, seen, &[(2, 0)]).unwrap());
        let read = archive_kinds(&project, GARC, &Cancel::default()).unwrap();
        assert_eq!(
            read.kinds.entries[0][0].kind.as_ref().map(|k| k.format),
            Some("BCSTM"),
            "a full read"
        );
    }

    #[test]
    fn the_archive_crate_reads_the_cache_key() {
        let kinds = ArchiveKinds::default();
        let text = encode((12, 34, 56), &kinds).unwrap();
        assert_eq!(
            citrustool_archive::members::cache_key(&text),
            Some((12, 34, 56))
        );
        assert_eq!(KINDS, citrustool_archive::members::KINDS);
    }

    #[test]
    fn same_size_change_rebuilds_the_cache() {
        let garc = garc_bytes(0x0400, 4, &[one(msbt())]);
        let (_f, project) = project_with(&garc);
        let cancel = Cancel::default();
        archive_kinds(&project, GARC, &cancel).unwrap();
        let mut other = garc.clone();
        let data = tables(&project.join(GARC)).unwrap().data_offset() as usize;
        other[data..data + 4].copy_from_slice(b"CSTM");
        std::fs::write(project.join(GARC), &other).unwrap();
        let f = std::fs::OpenOptions::new()
            .write(true)
            .open(project.join(GARC))
            .unwrap();
        f.set_modified(UNIX_EPOCH + std::time::Duration::from_secs(1_000_000))
            .unwrap();
        let k = archive_kinds(&project, GARC, &cancel).unwrap().kinds;
        assert_eq!(k.entries[0][0].kind.as_ref().unwrap().format, "BCSTM");
    }

    #[test]
    fn a_tiny_member_with_a_huge_alignment_is_quick() {
        let started = std::time::Instant::now();
        assert_eq!(
            member_kind(b"CSTM", b"CSTM", 4, 1 << 40).unwrap().format,
            "BCSTM"
        );
        assert!(
            started.elapsed() < std::time::Duration::from_millis(100),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn member_lines_read_back() {
        for m in [
            MemberKind {
                size: 7,
                kind: None,
            },
            MemberKind {
                size: 9,
                kind: Some(FileKind {
                    category: Category::Model,
                    format: "CGFX",
                    detail: Some("2 models, a:b".into()),
                }),
            },
        ] {
            assert_eq!(member_back(&member_line(&m)), Some(m));
        }
        assert_eq!(member_back("x"), None);
        assert_eq!(member_back("1:Model:NOPE"), None);
    }

    #[test]
    fn empty_slots_are_empty_past_the_limits() {
        let pack = pack_bytes(b"AD", 4, &[&cstm(), b""]);
        let garc = garc_bytes(
            0x0400,
            4,
            &[one(cstm()), one(Vec::new()), one(pack), one(Vec::new())],
        );
        let (_f, project) = project_with(&garc);
        let file = project.join(GARC);
        let g = tables(&file).unwrap();
        let tiny = Limits {
            read: 8,
            members: usize::MAX,
        };
        let k = detect_kinds(&file, &g, &Cancel::default(), tiny).unwrap();
        assert_eq!(k.entries[1][0].kind, Some(FileKind::empty()));
        assert_eq!(k.entries[3][0].kind, Some(FileKind::empty()));
        assert_eq!(k.limited, 2, "only the slots with data count as not read");
        // fresh and cached agree
        let fresh = archive_kinds(&project, GARC, &Cancel::default())
            .unwrap()
            .kinds;
        let cached = archive_kinds(&project, GARC, &Cancel::default())
            .unwrap()
            .kinds;
        assert_eq!(fresh, cached);
        assert_eq!(fresh.entries[2][0].members[1].kind, Some(FileKind::empty()));
    }

    #[test]
    fn empty_slot_kind_and_hidden_count() {
        let pack = pack_bytes(b"AD", 4, &[&msbt(), b"", b""]);
        let garc = garc_bytes(
            0x0400,
            4,
            &[
                one(msbt()),
                one(Vec::new()),
                vec![(0, Vec::new(), 0), (1, cstm(), 0)],
                one(lz11::compress(&pack)),
            ],
        );
        let (_f, project) = project_with(&garc);
        let empty = Some(FileKind::empty());
        // from the tables alone: the slots are Empty and the archive counts them
        let first = tree(&project);
        let node = find(&first, GARC).unwrap();
        assert_eq!(
            node.kind.as_ref().unwrap().describe(),
            "GARC, 4 entries, 2 empty"
        );
        assert_eq!(find(&first, &format!("{GARC}::0001")).unwrap().kind, empty);
        assert_eq!(find(&first, &format!("{GARC}::0002")).unwrap().kind, empty);
        // read: the pack counts its empty members before its LZ11 mark
        let read = archive_kinds(&project, GARC, &Cancel::default()).unwrap();
        assert_eq!(read.kinds.entries[1][0].kind, empty);
        let read_tree = tree(&project);
        let entry = find(&read_tree, &format!("{GARC}::0003")).unwrap();
        assert_eq!(
            entry.kind.as_ref().unwrap().describe(),
            "Pack, AD, 3 members, 2 empty, LZ11"
        );
        assert_eq!(entry.children[1].kind, empty);
        // a cache of these rules written without Empty (no kind for the slots, a bare size for
        // the members) is settled on read
        let cache = project.join(KINDS).join(format!("{GARC}.toml"));
        let text = std::fs::read_to_string(&cache).unwrap();
        assert!(text.contains("\"Empty\""), "{text}");
        let old = text
            .replace("\"0:Empty:Empty\"", "\"0\"")
            .replace("[sub.kind]\ncategory = \"Empty\"\nformat = \"Empty\"\n", "");
        assert!(!old.contains("Empty"), "{old}");
        std::fs::write(&cache, &old).unwrap();
        let again = archive_kinds(&project, GARC, &Cancel::default()).unwrap();
        assert_eq!(again.kinds, read.kinds);
        assert_eq!(
            std::fs::read_to_string(&cache).unwrap(),
            old,
            "the old cache was read"
        );
        assert_eq!(tree(&project), read_tree);
        // the GUI's tree leaves them out
        let shown = crate::front::files::hide_empty(read_tree.clone());
        let node = find(&shown, GARC).unwrap();
        let names: Vec<&str> = node.children.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["0000", "0002.1", "0003"]);
        assert_eq!(node.children[2].children.len(), 1);
        assert!(node.kind.as_ref().unwrap().describe().ends_with("2 empty"));
    }

    /// A v4 GARC whose two entries of 1.5 GB each lie in a sparse file (nothing on disk).
    fn sparse_garc(file: &Path) -> u64 {
        const BIG: u32 = 1_500_000_000;
        let mut fatb = Vec::new();
        for i in 0..2u32 {
            fatb.extend(1u32.to_le_bytes());
            for v in [i * BIG, (i + 1) * BIG, BIG] {
                fatb.extend(v.to_le_bytes());
            }
        }
        let data = 2 * u64::from(BIG);
        let data_offset = 0x1C + (12 + 8) + (12 + fatb.len()) + 12;
        let mut out = Vec::new();
        out.extend(b"CRAG");
        out.extend(0x1Cu32.to_le_bytes());
        out.extend(0xFEFFu16.to_le_bytes());
        out.extend(0x0400u16.to_le_bytes());
        out.extend(4u32.to_le_bytes());
        out.extend((data_offset as u32).to_le_bytes());
        out.extend(((data_offset as u64 + data) as u32).to_le_bytes());
        out.extend(BIG.to_le_bytes());
        out.extend(b"OTAF");
        out.extend(20u32.to_le_bytes());
        out.extend(2u16.to_le_bytes());
        out.extend(0xFFFFu16.to_le_bytes());
        out.extend(0u32.to_le_bytes());
        out.extend(16u32.to_le_bytes());
        out.extend(b"BTAF");
        out.extend(((12 + fatb.len()) as u32).to_le_bytes());
        out.extend(2u32.to_le_bytes());
        out.extend(fatb);
        out.extend(b"BMIF");
        out.extend(12u32.to_le_bytes());
        out.extend((data as u32).to_le_bytes());
        assert_eq!(out.len(), data_offset);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let f = File::create(file).unwrap();
        use std::io::Write;
        (&f).write_all(&out).unwrap();
        f.set_len(data_offset as u64 + data).unwrap();
        // a sound at each entry's start: a kind read would find it
        for at in [0, u64::from(BIG)] {
            (&f).seek(SeekFrom::Start(data_offset as u64 + at)).unwrap();
            (&f).write_all(b"CSTM").unwrap();
        }
        data_offset as u64
    }

    /// Counts what is read, to show listing reads the tables only.
    struct Counting {
        inner: File,
        read: usize,
    }

    impl Read for Counting {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.inner.read(buf)?;
            self.read += n;
            Ok(n)
        }
    }

    impl Seek for Counting {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.inner.seek(pos)
        }
    }

    #[test]
    fn tree_of_a_huge_sparse_garc_reads_no_data() {
        let f = crate::front::testing::fixture();
        let project = f.dir.path().join("project");
        let tables_end = sparse_garc(&project.join(GARC));
        let mut r = Counting {
            inner: File::open(project.join(GARC)).unwrap(),
            read: 0,
        };
        let g = read_tables(&mut r).unwrap();
        // the header is read twice (its size first); no data byte
        assert!(r.read as u64 <= 2 * tables_end, "{} bytes read", r.read);
        let started = std::time::Instant::now();
        let read_before = thread_reads();
        let tree = tree(&project);
        if let (Some(before), Some(after)) = (read_before, thread_reads()) {
            assert!(after - before < 1 << 20, "{} bytes read", after - before);
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
        let node = find(&tree, GARC).unwrap();
        let sizes: Vec<Option<u64>> = node.children.iter().map(|c| c.size).collect();
        assert_eq!(sizes, [Some(1_500_000_000), Some(1_500_000_000)]);
        assert!(node.children.iter().all(|c| c.kind.is_none()));
        assert_eq!(nodes(GARC, &g, None), node.children);
    }
}

/// The real check: every GARC of the project in `CITRUSTOOL_GARC_PROJECT`, read only (no cache
/// written): entries listed from the tables, kinds read, counts and times printed.
#[cfg(test)]
mod real {
    use super::*;
    use crate::front::files::{file_tree, flatten, is_garc};
    use citrus_core::project::LoadedProject;

    #[test]
    #[ignore = "needs CITRUSTOOL_GARC_PROJECT"]
    fn real_garcs_list_and_detect() {
        let root = PathBuf::from(std::env::var("CITRUSTOOL_GARC_PROJECT").unwrap());
        let cancel = Cancel::default();
        let started = std::time::Instant::now();
        let tree = file_tree(&LoadedProject::load(&root, &cancel).unwrap());
        let listed = started.elapsed();
        let garcs: Vec<&FileNode> = flatten(&tree).into_iter().filter(|n| is_garc(n)).collect();
        let entries: usize = garcs.iter().map(|g| g.children.len()).sum();
        let started = std::time::Instant::now();
        let mut found = std::collections::BTreeMap::<String, usize>::new();
        let mut member_kinds = std::collections::BTreeMap::<String, usize>::new();
        let (mut subs, mut members, mut limited) = (0usize, 0usize, 0usize);
        let mut texts = Vec::new();
        let word = |k: &Option<FileKind>| {
            k.as_ref().map_or("unknown".into(), |k| {
                format!("{} {}", k.category.label(), k.format)
            })
        };
        for g in &garcs {
            let file = root.join(&g.path);
            let t = tables(&file).unwrap();
            let kinds = detect_kinds(&file, &t, &cancel, Limits::of(&t)).unwrap();
            limited += kinds.limited;
            for sub in kinds.entries.iter().flatten() {
                subs += 1;
                members += sub.members.len();
                *found.entry(word(&sub.kind)).or_default() += 1;
                for m in &sub.members {
                    *member_kinds.entry(word(&m.kind)).or_default() += 1;
                }
            }
            texts.push((
                encode(key(&file).unwrap(), &kinds).unwrap(),
                key(&file).unwrap(),
                t,
            ));
        }
        let detected = started.elapsed();
        let bytes: usize = texts.iter().map(|(t, ..)| t.len()).sum();
        let started = std::time::Instant::now();
        let parsed: Vec<ArchiveKinds> = texts
            .iter()
            .map(|(text, key, t)| decode(text, *key, t).unwrap())
            .collect();
        let decoded = started.elapsed();
        let started = std::time::Instant::now();
        let built: usize = garcs
            .iter()
            .zip(&texts)
            .zip(&parsed)
            .map(|((g, (_, _, t)), k)| nodes(&g.path, t, Some(k)).len())
            .sum();
        assert_eq!(built, entries);
        println!(
            "{} GARCs, {entries} sub-files listed in {listed:?} (project load included); \
             {subs} kinds read in {detected:?} ({limited} limited); {members} pack members; \
             caches {} KiB parsed in {decoded:?}, nodes built in {:?}",
            garcs.len(),
            bytes >> 10,
            started.elapsed()
        );
        for (word, n) in found {
            println!("  {word}: {n}");
        }
        println!("members:");
        for (word, n) in member_kinds {
            println!("  {word}: {n}");
        }
        assert_eq!(entries, subs);
    }
}
