//! GARC archives in a project's file tree: their entries, read from the tables alone, and what
//! each entry holds, found from its first bytes (LZ11 unpacked only as far as the test needs) and
//! cached in `.citrus/archive-kinds/<path>.toml`, keyed by the archive's size and modified time.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result, bail};
use citrus_core::output::Cancel;
use citrustool_archive::{Address, Garc, Pack, Sub, lz11, pack_head, read_tables};
use serde::{Deserialize, Serialize};

use crate::front::files::{FileNode, FileState};
use crate::front::kinds::{Category, FileKind, detect_bytes, known_format};

/// Where the kind cache lives, below the project.
pub const KINDS: &str = ".citrus/archive-kinds";

/// How much of an entry (or a member) the kind test looks at, as for a project file.
const HEAD: usize = 64 * 1024;
/// A CLIM/FLIM texture names itself in its last 0x28 bytes.
const TAIL: usize = 0x28;
/// How much of a pack is unpacked to tell its members' kinds; members past it stay unknown.
const PACK_VIEW: usize = 1 << 20;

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
            let children = known
                .map(|k| {
                    k.members
                        .iter()
                        .enumerate()
                        .map(|(m, member)| leaf(format!("{at}::{m}"), format!("::{m}"), member))
                        .collect()
                })
                .unwrap_or_default();
            out.push(FileNode {
                path: at,
                name,
                dir: false,
                state: FileState::Unchanged,
                size: Some(sub.length),
                kind: known.and_then(|k| k.kind.clone()),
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
        kind: member.kind.clone(),
        children: Vec::new(),
    }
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

/// The kinds of every sub-file of the GARC `path` (project-relative): from the cache when it is
/// fresh, else read from the entries' first bytes and stored in the cache. A cache that cannot be
/// written (a read-only project) is skipped: the kinds are returned all the same.
pub fn archive_kinds(root: &Path, path: &str, cancel: &Cancel) -> Result<ArchiveKinds> {
    let file = root.join(path);
    let g = tables(&file)?;
    if let Some(kinds) = cached(root, path, &g) {
        return Ok(kinds);
    }
    let before = key(&file)?;
    let kinds = detect_kinds(&file, &g, cancel)?;
    // an archive changed while it was read gets no cache: the next call reads it again
    if key(&file)? == before {
        let _ = store(root, path, before, &kinds);
    }
    Ok(kinds)
}

/// [`nodes`] of the GARC `path` with the kinds of [`archive_kinds`].
pub fn expand(root: &Path, path: &str, cancel: &Cancel) -> Result<Vec<FileNode>> {
    let kinds = archive_kinds(root, path, cancel)?;
    let g = tables(&root.join(path))?;
    Ok(nodes(path, &g, Some(&kinds)))
}

/// The kinds of every sub-file of the GARC at `file` (read as `g`), without the cache.
pub fn detect_kinds(file: &Path, g: &Garc, cancel: &Cancel) -> Result<ArchiveKinds> {
    let mut f = File::open(file).with_context(|| format!("{}", file.display()))?;
    let mut entries = Vec::with_capacity(g.entries.len());
    for entry in &g.entries {
        let mut subs = Vec::with_capacity(entry.subs.len());
        for sub in &entry.subs {
            if cancel.is_cancelled() {
                bail!("cancelled");
            }
            subs.push(sub_kind(&mut f, g.data_offset(), sub)?);
        }
        entries.push(subs);
    }
    Ok(ArchiveKinds { entries })
}

fn read_at(f: &mut File, at: u64, n: usize) -> Result<Vec<u8>> {
    f.seek(SeekFrom::Start(at))?;
    let mut out = vec![0; n];
    f.read_exact(&mut out)?;
    Ok(out)
}

/// The unpacked size an LZ11 header claims.
fn lz_size(b: &[u8]) -> Option<usize> {
    if b.first() != Some(&0x11) {
        return None;
    }
    let short = u32::from_le_bytes([*b.get(1)?, *b.get(2)?, *b.get(3)?, 0]);
    let size = if short == 0 {
        u32::from_le_bytes(b.get(4..8)?.try_into().ok()?)
    } else {
        short
    };
    usize::try_from(size).ok().filter(|&s| s > 0)
}

/// The first `limit` unpacked bytes of an LZ11 entry of `len` stored bytes at `at`, claiming
/// `size`: a stream makes at least 8 bytes per 9 it stores, so that many stored bytes suffice.
fn unpacked(f: &mut File, at: u64, len: usize, size: usize, limit: usize) -> Option<Vec<u8>> {
    let want = limit.min(size);
    let stored = read_at(f, at, len.min(want + want / 8 + 16)).ok()?;
    lz11::decompress_prefix(&stored, want).ok()
}

fn sub_kind(f: &mut File, base: u64, sub: &Sub) -> Result<SubKind> {
    let at = base + sub.start;
    let len = usize::try_from(sub.length)?;
    let head = read_at(f, at, len.min(HEAD))?;
    if let Some(p) = pack_head(&head, len) {
        let view = read_at(f, at, len.min(PACK_VIEW))?;
        return Ok(pack_kind(&p, &view, false));
    }
    let tail = if len <= head.len() {
        head[len.saturating_sub(TAIL)..].to_vec()
    } else {
        read_at(f, at + (len - TAIL) as u64, TAIL)?
    };
    if let Some(kind) = detect_bytes("", &head, &tail) {
        return Ok(SubKind {
            kind: Some(kind),
            members: Vec::new(),
        });
    }
    let Some(size) = lz_size(&head) else {
        return Ok(SubKind::default());
    };
    // read whole, the stream must take every byte; read in part, its start must unpack
    if len <= head.len() && !lz11::is_lz11(&head) {
        return Ok(SubKind::default());
    }
    let Some(plain) = unpacked(f, at, len, size, HEAD) else {
        return Ok(SubKind::default());
    };
    if let Some(p) = pack_head(&plain, size) {
        let view = unpacked(f, at, len, size, PACK_VIEW).unwrap_or(plain);
        return Ok(pack_kind(&p, &view, true));
    }
    let tail = if plain.len() == size {
        &plain[size.saturating_sub(TAIL)..]
    } else {
        &[]
    };
    let kind = match detect_bytes("", &plain, tail) {
        Some(kind) => packed(kind),
        None => FileKind {
            category: Category::Compressed,
            format: "LZ11",
            detail: None,
        },
    };
    Ok(SubKind {
        kind: Some(kind),
        members: Vec::new(),
    })
}

/// `kind` marked as stored LZ11-packed.
fn packed(mut kind: FileKind) -> FileKind {
    kind.detail = Some(match kind.detail {
        Some(detail) => format!("{detail} · LZ11"),
        None => "LZ11".into(),
    });
    kind
}

/// A pack's kind and its members' from `view`, the pack's first bytes.
fn pack_kind(p: &Pack, view: &[u8], lz: bool) -> SubKind {
    let n = p.members.len();
    let magic = String::from_utf8_lossy(&p.magic);
    let kind = FileKind {
        category: Category::Archive,
        format: "Pack",
        detail: Some(format!(
            "{magic} · {n} {}",
            if n == 1 { "member" } else { "members" }
        )),
    };
    let members = p
        .members
        .iter()
        .map(|m| {
            let end = m.end.min(view.len()).min(m.start.saturating_add(HEAD));
            let kind = (m.start < end)
                .then(|| detect_bytes("", &view[m.start..end], &[]))
                .flatten();
            MemberKind {
                size: m.len() as u64,
                kind,
            }
        })
        .collect();
    SubKind {
        kind: Some(if lz { packed(kind) } else { kind }),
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
    size: u64,
    modified: u64,
    nanos: u32,
    #[serde(default)]
    sub: Vec<CachedSub>,
}

#[derive(Serialize, Deserialize)]
struct CachedSub {
    entry: usize,
    sub: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kind: Option<CachedKind>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    member: Vec<CachedMember>,
}

#[derive(Serialize, Deserialize)]
struct CachedMember {
    size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kind: Option<CachedKind>,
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
    let cache: Cache = toml::from_str(&text).ok()?;
    if (cache.size, cache.modified, cache.nanos) != key(&root.join(path)).ok()? {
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
            let members = r
                .member
                .iter()
                .map(|m| {
                    Ok(MemberKind {
                        size: m.size,
                        kind: back(&m.kind)?,
                    })
                })
                .collect::<std::result::Result<Vec<_>, ()>>()
                .ok()?;
            subs.push(SubKind {
                kind: back(&r.kind).ok()?,
                members,
            });
        }
        entries.push(subs);
    }
    let kinds = ArchiveKinds { entries };
    (records.next().is_none() && kinds.fits(g)).then_some(kinds)
}

fn store(root: &Path, path: &str, key: Key, kinds: &ArchiveKinds) -> Result<()> {
    let target = cache_path(root, path).context("not a project path")?;
    let mut sub = Vec::new();
    for (e, subs) in kinds.entries.iter().enumerate() {
        for (s, k) in subs.iter().enumerate() {
            sub.push(CachedSub {
                entry: e,
                sub: s,
                kind: k.kind.as_ref().map(CachedKind::of),
                member: k
                    .members
                    .iter()
                    .map(|m| CachedMember {
                        size: m.size,
                        kind: m.kind.as_ref().map(CachedKind::of),
                    })
                    .collect(),
            });
        }
    }
    let cache = Cache {
        size: key.0,
        modified: key.1,
        nanos: key.2,
        sub,
    };
    let text = toml::to_string(&cache)?;
    let dir = target.parent().context("no parent")?;
    std::fs::create_dir_all(dir)?;
    let tmp = target.with_extension("toml.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &target)?;
    Ok(())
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
        let kinds = archive_kinds(&project, GARC, &Cancel::default()).unwrap();
        let k = |e: usize| kinds.entries[e][0].kind.clone();
        let msbt = k(0).unwrap();
        assert_eq!((msbt.category, msbt.format), (Category::Text, "MSBT"));
        assert_eq!(msbt.describe(), "MSBT · LZ11");
        assert_eq!(k(1).unwrap().format, "BCSTM");
        assert_eq!(k(1).unwrap().detail, None);
        assert_eq!(k(2), None, "a 0x11 start that is no stream");
        let packed = k(3).unwrap();
        assert_eq!(
            (packed.category, packed.format),
            (Category::Compressed, "LZ11")
        );
        assert_eq!(k(4).unwrap().describe(), "BCSTM · LZ11");
        assert_eq!(k(5), None);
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
            "Pack · AD · 3 members · LZ11"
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
                ("::2", &*format!("{GARC}::0000::2"), Some(0), None),
            ]
        );
        let raw = find(&tree, &format!("{GARC}::0001")).unwrap();
        assert_eq!(
            raw.kind.as_ref().unwrap().describe(),
            "Pack · BM · 1 member"
        );
        assert_eq!(raw.children[0].kind.as_ref().unwrap().format, "BCSTM");
    }

    #[test]
    fn kind_cache_reused_and_rebuilt_on_change() {
        let garc = garc_bytes(0x0400, 4, &[one(msbt()), one(cstm())]);
        let (_f, project) = project_with(&garc);
        let cancel = Cancel::default();
        let first = archive_kinds(&project, GARC, &cancel).unwrap();
        let cache = project.join(KINDS).join(format!("{GARC}.toml"));
        let text = std::fs::read_to_string(&cache).unwrap();
        assert!(text.contains("format = \"MSBT\""), "{text}");
        // reused: an edit of the cache shows
        std::fs::write(&cache, text.replace("\"MSBT\"", "\"BCH\"")).unwrap();
        let again = archive_kinds(&project, GARC, &cancel).unwrap();
        assert_eq!(again.entries[0][0].kind.as_ref().unwrap().format, "BCH");
        // a cache that does not read or names an unknown format is read again
        std::fs::write(&cache, text.replace("\"MSBT\"", "\"NOPE\"")).unwrap();
        assert_eq!(archive_kinds(&project, GARC, &cancel).unwrap(), first);
        std::fs::write(&cache, "garbage = [").unwrap();
        assert_eq!(archive_kinds(&project, GARC, &cancel).unwrap(), first);
        std::fs::write(&cache, text.replace("\"MSBT\"", "\"BCH\"")).unwrap();
        // rebuilt: the archive changed (another size)
        let changed = garc_bytes(0x0400, 4, &[one(cstm()), one(msbt()), one(msbt())]);
        std::fs::write(project.join(GARC), changed).unwrap();
        let rebuilt = archive_kinds(&project, GARC, &cancel).unwrap();
        assert_eq!(rebuilt.entries.len(), 3);
        assert_eq!(rebuilt.entries[0][0].kind.as_ref().unwrap().format, "BCSTM");
        assert_eq!(rebuilt.entries[1][0].kind.as_ref().unwrap().format, "MSBT");
        // the tree reads the fresh cache
        let tree = tree(&project);
        let entry = find(&tree, &format!("{GARC}::0002")).unwrap();
        assert_eq!(entry.kind.as_ref().unwrap().format, "MSBT");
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
        let tree = tree(&project);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
        let node = find(&tree, GARC).unwrap();
        let sizes: Vec<Option<u64>> = node.children.iter().map(|c| c.size).collect();
        assert_eq!(sizes, [Some(1_500_000_000), Some(1_500_000_000)]);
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
        let (mut subs, mut members) = (0usize, 0usize);
        for g in &garcs {
            let t = tables(&root.join(&g.path)).unwrap();
            for sub in detect_kinds(&root.join(&g.path), &t, &cancel)
                .unwrap()
                .entries
                .iter()
                .flatten()
            {
                subs += 1;
                members += sub.members.len();
                let word = sub.kind.as_ref().map_or("unknown".into(), |k| {
                    format!("{} {}", k.category.label(), k.format)
                });
                *found.entry(word).or_default() += 1;
            }
        }
        println!(
            "{} GARCs, {entries} sub-files listed in {listed:?} (project load included); \
             {subs} kinds read in {:?}; {members} pack members",
            garcs.len(),
            started.elapsed()
        );
        for (word, n) in found {
            println!("  {word}: {n}");
        }
        assert_eq!(entries, subs);
    }
}
