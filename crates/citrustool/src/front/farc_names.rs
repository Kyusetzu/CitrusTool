//! The names a project's hashed FARCs may have: every name the project itself holds (its loose
//! files' names, the members of its named FARCs and the members of its other named containers),
//! keyed by the CRC-32 of their UTF-16LE bytes ([`farc::farc_hash`]). Nothing is shipped and
//! nothing is written back to a FARC: a name only shows what a hash stands for.
//!
//! The set is collected once per project and cached at [`CACHE`], keyed by the project's file
//! list (paths, sizes, modification and change times, inodes, devices; `.citrus` folders left
//! out; see `Listed` for what a filesystem without reliable change times may miss). The cache holds the names
//! only; their hashes are made again when it is read. A cache that is too large, cut off, made for
//! another file list or not this format is dropped and made again.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use citrustool_archive::container::{self, Kind};
use citrustool_archive::farc::{self, NameSet};
use sha2::{Digest, Sha256};

/// Where in a project the name set is cached.
pub const CACHE: &str = ".citrus/farc-names.bin";
/// The cache's magic and format version.
const MAGIC: &[u8; 4] = b"CTFN";
const VERSION: u32 = 2;
/// The most names a set holds.
pub const MAX_NAMES: usize = 1 << 20;
/// The most bytes (UTF-8) a name in the set has.
pub const MAX_NAME: usize = 1024;
/// The largest cache file that is read.
pub const MAX_CACHE: u64 = 32 << 20;
/// How many projects' sets are kept in memory.
const KEPT: usize = 8;

/// The names of one project, by hash.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FarcNames {
    /// Every name, sorted, once.
    names: Vec<String>,
    /// The name of each hash exactly one name has.
    by_hash: HashMap<u32, usize>,
}

impl NameSet for FarcNames {
    fn name_of(&self, hash: u32) -> Option<&str> {
        self.by_hash.get(&hash).map(|&i| self.names[i].as_str())
    }
}

impl FarcNames {
    /// The set of `names` (each kept once, at most [`MAX_NAMES`] of at most [`MAX_NAME`] bytes;
    /// empty ones left out). A hash two names share names nothing: no guess is shown.
    pub fn from_names(names: impl IntoIterator<Item = String>) -> FarcNames {
        let set: BTreeSet<String> = names
            .into_iter()
            .filter(|n| !n.is_empty() && n.len() <= MAX_NAME)
            .take(MAX_NAMES)
            .collect();
        let names: Vec<String> = set.into_iter().collect();
        let mut seen: HashMap<u32, Option<usize>> = HashMap::new();
        for (i, n) in names.iter().enumerate() {
            let h = farc::farc_hash(&farc::utf16le(n));
            seen.entry(h).and_modify(|v| *v = None).or_insert(Some(i));
        }
        let by_hash = seen
            .into_iter()
            .filter_map(|(h, i)| Some((h, i?)))
            .collect();
        FarcNames { names, by_hash }
    }

    /// How many names it holds.
    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// Its names, sorted.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.names.iter().map(String::as_str)
    }
}

/// One file of a project as the key sees it: its path from the root, size, modification and
/// change times (seconds, nanoseconds), inode and device. The change time and inode see a
/// rewrite that keeps size and modification time (as `cp -p` does) on the filesystems whose
/// change time every write sets (see [`citrustool_archive::verdicts`]). Elsewhere (vfat, exFAT,
/// some FUSE mounts) such a rewrite may go unseen until another change; the set then shows names
/// of before. That only shows names: no address, change mark or write depends on them.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Listed {
    pub(super) path: PathBuf,
    pub(super) len: u64,
    modified: (i64, i64),
    changed: (i64, i64),
    inode: u64,
    device: u64,
}

impl Listed {
    #[cfg(unix)]
    fn of(path: PathBuf, m: &std::fs::Metadata) -> Listed {
        use std::os::unix::fs::MetadataExt;
        Listed {
            path,
            len: m.len(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
            inode: m.ino(),
            device: m.dev(),
        }
    }

    #[cfg(not(unix))]
    fn of(path: PathBuf, m: &std::fs::Metadata) -> Listed {
        let at = (m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .unwrap_or_default();
        Listed {
            path,
            len: m.len(),
            modified: (at.as_secs() as i64, i64::from(at.subsec_nanos())),
            changed: (0, 0),
            inode: 0,
            device: 0,
        }
    }
}

/// The files under `root`, sorted, without `.citrus` folders and links.
pub(super) fn file_list(root: &Path) -> Vec<Listed> {
    LISTED.with(|c| c.set(c.get() + 1));
    let mut out = Vec::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(dir) = todo.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let Ok(t) = e.file_type() else { continue };
            let p = e.path();
            if t.is_dir() {
                if e.file_name() != ".citrus" {
                    todo.push(p);
                }
            } else if t.is_file()
                && let Ok(m) = e.metadata()
            {
                let rel = p.strip_prefix(root).unwrap_or(&p).to_path_buf();
                out.push(Listed::of(rel, &m));
            }
        }
    }
    out.sort();
    out
}

/// The key of a file list.
pub(super) fn key_of(files: &[Listed]) -> [u8; 32] {
    let mut h = Sha256::new();
    for f in files {
        let p = f.path.to_string_lossy();
        h.update((p.len() as u64).to_le_bytes());
        h.update(p.as_bytes());
        for v in [
            f.len,
            f.modified.0 as u64,
            f.modified.1 as u64,
            f.changed.0 as u64,
            f.changed.1 as u64,
            f.inode,
            f.device,
        ] {
            h.update(v.to_le_bytes());
        }
    }
    h.finalize().into()
}

/// A name and, when it is a path, its last part.
fn with_base(name: &str, out: &mut Vec<String>) {
    out.push(name.to_string());
    if let Some((_, base)) = name.rsplit_once('/') {
        out.push(base.to_string());
    }
}

/// The names the file `path` (`len` bytes) holds as a named container: a FARC's (read whole as
/// its table), or the members of a SARC, DARC, NARC, BG4, RZPK or LCPK told by its magic. Only tables
/// are read.
fn container_names(path: &Path, len: u64, out: &mut Vec<String>) {
    let Ok(mut f) = File::open(path) else { return };
    let mut magic = [0u8; 4];
    if f.read_exact(&mut magic).is_err() {
        return;
    }
    if &magic == farc::MAGIC {
        if let Ok(t) = farc::read(&mut f) {
            for e in t.entries {
                if let (Some(n), true) = (e.name, e.valid) {
                    with_base(&n, out);
                }
            }
        }
        return;
    }
    let kind = match &magic {
        b"SARC" => Kind::Sarc,
        b"darc" => Kind::Darc,
        b"NARC" => Kind::Narc,
        b"BG4\0" => Kind::Bg4,
        b"RZPK" => Kind::Rzpk,
        b"LCPK" => Kind::Lcpk,
        _ => return,
    };
    if let Ok(members) = container::list(kind, &mut f, len) {
        for m in members {
            if let Some(n) = m.name {
                with_base(&n, out);
            }
        }
    }
}

thread_local! {
    /// How often this thread collected a set from the files (for the tests).
    static COLLECTED: Cell<usize> = const { Cell::new(0) };
    /// How often this thread listed a project's files for the key (for the tests).
    static LISTED: Cell<usize> = const { Cell::new(0) };
}

/// The name set of the files `files` under `root`.
fn names_of(root: &Path, files: &[Listed]) -> FarcNames {
    names_within(root, files, MAX_NAMES)
}

/// [`names_of`] with at most `max` names, the bound kept while collecting: no more are held than
/// one file's table adds past it.
fn names_within(root: &Path, files: &[Listed], max: usize) -> FarcNames {
    COLLECTED.with(|c| c.set(c.get() + 1));
    let mut set = BTreeSet::new();
    let mut here = Vec::new();
    for f in files {
        if let Some(n) = f.path.file_name().and_then(|n| n.to_str()) {
            here.push(n.to_string());
        }
        container_names(&root.join(&f.path), f.len, &mut here);
        for n in here.drain(..) {
            if set.len() >= max {
                break;
            }
            if !n.is_empty() && n.len() <= MAX_NAME {
                set.insert(n);
            }
        }
        if set.len() >= max {
            break;
        }
    }
    FarcNames::from_names(set)
}

/// The name set of the project `root`, collected from its files; nothing is written.
pub fn collect(root: &Path) -> FarcNames {
    names_of(root, &file_list(root))
}

/// The cache bytes of `names` for `key`.
fn encode(key: &[u8; 32], names: &FarcNames) -> Vec<u8> {
    encode_list(MAGIC, VERSION, key, &names.names)
}

/// The bytes of a cache of names: its magic and version, the key it was made for, the names.
pub(super) fn encode_list(
    magic: &[u8; 4],
    version: u32,
    key: &[u8; 32],
    names: &[String],
) -> Vec<u8> {
    let mut b = magic.to_vec();
    b.extend(version.to_le_bytes());
    b.extend(key);
    b.extend((names.len() as u32).to_le_bytes());
    for n in names {
        b.extend((n.len() as u16).to_le_bytes());
        b.extend(n.as_bytes());
    }
    b
}

/// The names a cache `b` holds when it was made for `key` and reads in full: none for anything
/// else.
fn decode(b: &[u8], key: &[u8; 32]) -> Option<FarcNames> {
    decode_list(MAGIC, VERSION, b, key).map(FarcNames::from_names)
}

/// The names in the bytes [`encode_list`] gave for the same magic, version and key.
pub(super) fn decode_list(
    magic: &[u8; 4],
    version: u32,
    b: &[u8],
    key: &[u8; 32],
) -> Option<Vec<String>> {
    let mut at = 0usize;
    let mut take = |n: usize| -> Option<&[u8]> {
        let s = b.get(at..at.checked_add(n)?)?;
        at += n;
        Some(s)
    };
    if take(4)? != magic || take(4)? != version.to_le_bytes() || take(32)? != key {
        return None;
    }
    let count = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
    if count > MAX_NAMES {
        return None;
    }
    // each name takes at least three bytes
    let mut names = Vec::with_capacity(count.min(b.len() / 3));
    for _ in 0..count {
        let n = u16::from_le_bytes(take(2)?.try_into().ok()?) as usize;
        if n == 0 || n > MAX_NAME {
            return None;
        }
        names.push(std::str::from_utf8(take(n)?).ok()?.to_string());
    }
    (take(1).is_none()).then_some(names)
}

/// The cache of `root` read, when it is no larger than [`MAX_CACHE`] and no link.
fn read_cache(root: &Path) -> Option<Vec<u8>> {
    read_cache_at(root, CACHE)
}

/// The name cache at `rel` in `root`, under the same bounds.
pub(super) fn read_cache_at(root: &Path, rel: &str) -> Option<Vec<u8>> {
    let path = root.join(rel);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > MAX_CACHE {
        return None;
    }
    let mut b = Vec::new();
    File::open(&path)
        .ok()?
        .take(MAX_CACHE + 1)
        .read_to_end(&mut b)
        .ok()?;
    (b.len() as u64 <= MAX_CACHE).then_some(b)
}

type Kept = BTreeMap<PathBuf, ([u8; 32], Arc<FarcNames>)>;

fn kept() -> &'static Mutex<Kept> {
    static KEPT_SETS: Mutex<Kept> = Mutex::new(BTreeMap::new());
    &KEPT_SETS
}

/// Shows the names the name set of the project `root` knows for the hashed members among
/// `nodes`, at any depth ("3 model.bcres 1a2b3c4d", by [`crate::front::archives::label`]): the
/// set is taken once ([`project_names`]), and only when a hashed member is there.
pub fn show_in(root: &Path, nodes: &mut [crate::front::files::FileNode]) {
    show_with(nodes, || project_names(root));
}

/// [`show_in`] with the set `names` gives, taken only when a hashed member is there.
fn show_with(nodes: &mut [crate::front::files::FileNode], names: impl FnOnce() -> Arc<FarcNames>) {
    use crate::front::files::FileNode;
    fn any(nodes: &[FileNode]) -> bool {
        nodes.iter().any(|n| n.hash.is_some() || any(&n.children))
    }
    fn set(nodes: &mut [FileNode], names: &FarcNames) {
        for n in nodes {
            if let Some(h) = n.hash {
                let segment = n
                    .path
                    .rsplit_once(citrustool_archive::address::JOIN)
                    .map_or(n.path.as_str(), |(_, s)| s);
                n.name = crate::front::archives::label(segment, names.name_of(h), Some(h));
            }
            set(&mut n.children, names);
        }
    }
    if any(nodes) {
        set(nodes, &names());
    }
}

/// [`show_in`] for a listing right after another of the same project (an unfold in a file tree
/// that showed the names already): the set kept in memory is taken as it is, the project's files
/// not listed again; with none kept, as [`show_in`].
pub fn show_in_kept(root: &Path, nodes: &mut [crate::front::files::FileNode]) {
    show_with(nodes, || {
        let at = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let kept = kept()
            .lock()
            .ok()
            .and_then(|k| k.get(&at).map(|(_, n)| n.clone()));
        kept.unwrap_or_else(|| project_names(root))
    });
}

/// The name set of the project `root`, the same for the CLI and the GUI: kept in memory while
/// its file list stays, else read from [`CACHE`] when it was made for this file list, else
/// collected from the files and cached (a cache that cannot be written is only not cached). Each
/// call lists the project's files (one `stat` per file, no file read) to check the key; files are
/// read only when the set is collected.
pub fn project_names(root: &Path) -> Arc<FarcNames> {
    let files = file_list(root);
    let key = key_of(&files);
    let at = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    if let Ok(k) = kept().lock()
        && let Some((was, names)) = k.get(&at)
        && *was == key
    {
        return names.clone();
    }
    let names = match read_cache(root).and_then(|b| decode(&b, &key)) {
        Some(names) => names,
        None => {
            let names = names_of(root, &files);
            // a file that changed while it was read: the set is used, but kept nowhere, so the
            // next call collects again
            if key_of(&file_list(root)) != key {
                return Arc::new(names);
            }
            let _ = crate::front::archives::write_inside(
                root,
                &root.join(CACHE),
                &encode(&key, &names),
            );
            names
        }
    };
    let names = Arc::new(names);
    if let Ok(mut k) = kept().lock() {
        if k.len() >= KEPT && !k.contains_key(&at) {
            k.clear();
        }
        k.insert(at, (key, names.clone()));
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use citrustool_archive::testing::{farc_bytes, sarc_bytes};
    use std::io::Cursor;

    fn collected() -> usize {
        COLLECTED.with(Cell::get)
    }

    #[test]
    fn an_unfold_after_the_tree_takes_the_kept_names_without_listing_again() {
        use crate::front::files::FileNode;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("x.bcres"), b"loose").unwrap();
        forget(dir.path());
        let h = farc::farc_hash(&farc::utf16le("x.bcres"));
        let node = || FileNode {
            path: "a.farc::0".into(),
            name: "0".into(),
            dir: false,
            state: crate::front::files::FileState::Unchanged,
            size: None,
            kind: None,
            children: Vec::new(),
            hash: Some(h),
        };
        // the tree's listing takes the set once
        let mut tree = vec![node()];
        show_in(dir.path(), &mut tree);
        assert_eq!(tree[0].name, format!("0 x.bcres {h:08x}"));
        // an unfold after it takes the set kept in memory: no listing of the files
        let listed = LISTED.with(Cell::get);
        let mut unfolded = vec![node()];
        show_in_kept(dir.path(), &mut unfolded);
        assert_eq!(unfolded[0].name, format!("0 x.bcres {h:08x}"));
        assert_eq!(LISTED.with(Cell::get) - listed, 0);
        // with nothing kept it lists once
        forget(dir.path());
        let mut fresh = vec![node()];
        show_in_kept(dir.path(), &mut fresh);
        assert_eq!(fresh[0].name, format!("0 x.bcres {h:08x}"));
        assert_eq!(LISTED.with(Cell::get) - listed, 1);
    }

    fn forget(root: &Path) {
        let at = std::fs::canonicalize(root).unwrap();
        kept().lock().unwrap().remove(&at);
    }

    fn hash(n: &str) -> u32 {
        farc::farc_hash(&farc::utf16le(n))
    }

    /// The names a hashed FARC at `rel` in `root` shows with the project's set.
    fn shown(root: &Path, rel: &str) -> Vec<Option<String>> {
        let b = std::fs::read(root.join(rel)).unwrap();
        let mut m = container::list(Kind::Farc, &mut Cursor::new(&b), b.len() as u64).unwrap();
        farc::show_names(&mut m, &*project_names(root));
        m.into_iter().map(|m| m.name).collect()
    }

    #[test]
    fn farc_name_set_cached_and_invalidated_by_file_list() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let romfs = root.join("0000/romfs");
        std::fs::create_dir_all(romfs.join("sub")).unwrap();
        let p = b"some bytes".to_vec();
        // the hashed FARC: three members, named by a loose file, a named FARC and a SARC member
        std::fs::write(
            romfs.join("hashed.bin"),
            farc_bytes(
                5,
                true,
                &[("loose.bch", &p), ("in_farc.cgfx", &p), ("leaf.bin", &p)],
            ),
        )
        .unwrap();
        std::fs::write(romfs.join("sub/loose.bch"), b"x").unwrap();
        std::fs::write(
            romfs.join("named.farc"),
            farc_bytes(4, false, &[("in_farc.cgfx", &p)]),
        )
        .unwrap();
        let before = collected();
        let names = project_names(root);
        assert_eq!(collected(), before + 1, "collected once");
        assert_eq!(names.name_of(hash("loose.bch")), Some("loose.bch"));
        assert_eq!(names.name_of(hash("in_farc.cgfx")), Some("in_farc.cgfx"));
        assert_eq!(
            names.name_of(hash("leaf.bin")),
            None,
            "not in the project yet"
        );
        assert!(root.join(CACHE).is_file());
        assert_eq!(
            collect(root),
            *names,
            "the cache holds what collecting finds"
        );
        let before = collected();
        // kept in memory, and read back from the cache when not
        assert_eq!(project_names(root), names);
        forget(root);
        assert_eq!(project_names(root), names);
        assert_eq!(collected(), before, "from memory, then from the cache");
        let s = shown(root, "0000/romfs/hashed.bin");
        assert_eq!(s.iter().filter(|n| n.is_some()).count(), 2);
        // a new file changes the file list: the set is made again and names the third member
        std::fs::write(
            romfs.join("pack.sarc"),
            sarc_bytes(false, 4, &[("dir/leaf.bin", b"leaf")]),
        )
        .unwrap();
        let before = collected();
        let again = project_names(root);
        assert_eq!(collected(), before + 1);
        assert_eq!(again.name_of(hash("leaf.bin")), Some("leaf.bin"));
        assert_eq!(again.name_of(hash("dir/leaf.bin")), Some("dir/leaf.bin"));
        assert_eq!(
            shown(root, "0000/romfs/hashed.bin")
                .iter()
                .flatten()
                .count(),
            3
        );
        // the cache itself is no part of the file list
        let before = collected();
        forget(root);
        project_names(root);
        assert_eq!(collected(), before);
        // a hostile or foreign cache is dropped and made again
        let good = std::fs::read(root.join(CACHE)).unwrap();
        let key = key_of(&file_list(root));
        assert_eq!(decode(&good, &key).as_ref(), Some(&*again));
        let mut cut = good.clone();
        cut.pop();
        let mut more = good.clone();
        more.push(0);
        let mut count = good.clone();
        count[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
        let mut long = good.clone();
        long[44..46].copy_from_slice(&u16::MAX.to_le_bytes());
        let mut utf8 = good.clone();
        utf8[46] = 0xFF;
        for bad in [cut, more, count, long, utf8, Vec::new(), b"CTFN".to_vec()] {
            assert_eq!(decode(&bad, &key), None);
            std::fs::write(root.join(CACHE), &bad).unwrap();
            forget(root);
            let before = collected();
            assert_eq!(project_names(root), again);
            assert_eq!(collected(), before + 1);
        }
        assert_eq!(decode(&good, &[0; 32]), None, "another file list");
        // a cache past the bound is not read
        std::fs::write(root.join(CACHE), vec![0u8; MAX_CACHE as usize + 1]).unwrap();
        assert_eq!(read_cache(root), None);
        forget(root);
        assert_eq!(project_names(root), again);
        assert!(std::fs::metadata(root.join(CACHE)).unwrap().len() < MAX_CACHE);
    }

    #[test]
    fn farc_name_set_drops_shared_hashes_and_bounds_names() {
        let set = FarcNames::from_names(["a".to_string(), "a".into(), String::new()]);
        assert_eq!(set.len(), 1);
        let long = "n".repeat(MAX_NAME + 1);
        assert!(FarcNames::from_names([long]).is_empty());
        // two names with one hash (a pair found by trying): neither is shown, others still are
        let (a, b) = ("n7746184".to_string(), "n30000000".to_string());
        assert_eq!(hash(&a), hash(&b));
        let set = FarcNames::from_names([a.clone(), b, "c".into()]);
        assert_eq!(set.len(), 3);
        assert_eq!(set.name_of(hash(&a)), None);
        assert_eq!(set.name_of(hash("c")), Some("c"));
    }

    #[test]
    #[cfg(unix)]
    fn farc_name_set_sees_a_change_that_keeps_size_and_mtime() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let p = b"bytes".to_vec();
        let path = root.join("named.farc");
        std::fs::write(&path, farc_bytes(4, false, &[("x1.bch", &p)])).unwrap();
        let mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
        assert_eq!(project_names(root).name_of(hash("x1.bch")), Some("x1.bch"));
        // the same length, the modified time put back (as cp -p does)
        std::fs::write(&path, farc_bytes(4, false, &[("x2.bch", &p)])).unwrap();
        let f = std::fs::File::options().write(true).open(&path).unwrap();
        f.set_modified(mtime).unwrap();
        drop(f);
        assert_eq!(project_names(root).name_of(hash("x2.bch")), Some("x2.bch"));
    }

    #[test]
    fn farc_name_set_capped_while_collected() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for i in 0..20 {
            std::fs::write(root.join(format!("f{i:02}.bin")), b"x").unwrap();
        }
        let files = file_list(root);
        let names = names_within(root, &files, 5);
        assert_eq!(names.len(), 5);
        assert_eq!(names_within(root, &files, 100).len(), 20);
    }

    #[cfg(unix)]
    #[test]
    fn farc_name_cache_not_written_through_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("f.bin"), b"x").unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join(".citrus")).unwrap();
        let names = project_names(dir.path());
        assert_eq!(names.name_of(hash("f.bin")), Some("f.bin"));
        assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
    }
}
