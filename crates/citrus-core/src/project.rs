//! The project folder: its paths and its TOML manifest.
//!
//! The manifest records where every blob and file of a project lives and its SHA-256, so the
//! build (M3) can rebuild the source exactly. It never holds key bytes, the title key, a KeyY,
//! signatures or personal ticket fields: those stay inside the raw blobs under `.citrus/`.

use std::ops::Range;

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::build::BuildError;
use crate::io::{FileSource, ReadAt, copy_range};
use crate::output::Cancel;

use crate::formats::FormatError;
use crate::formats::ncch::NcchCrypto;
use crate::formats::romfs::check_entry_name;

pub const MANIFEST: &str = "citrus.toml";
pub const SCHEMA: u32 = 2;
/// The manifest schemas `load` reads: 1 (CIA projects before M5a) and 2 (with `container`).
pub const SCHEMAS_READ: [u32; 2] = [1, 2];

/// The folder of the content with TMD index `index`: 4 lowercase hex digits.
pub fn content_folder(index: u16) -> String {
    format!("{index:04x}")
}

/// ctrtool's ExeFS output name: one leading '.' stripped, '.bin' appended.
pub fn exefs_file_name(name: &str) -> Result<String, FormatError> {
    check_entry_name(name)?;
    let stem = name.strip_prefix('.').unwrap_or(name);
    let file = format!("{stem}.bin");
    check_entry_name(&file)?;
    Ok(file)
}

/// The ranges of `[0, total)` that no span covers, in ascending order. Spans may be given in any
/// order and may be empty; overlapping spans or spans past `total` are an error.
pub fn gaps(total: u64, spans: &[Range<u64>]) -> Result<Vec<Range<u64>>, FormatError> {
    let mut sorted: Vec<Range<u64>> = spans.iter().filter(|s| !s.is_empty()).cloned().collect();
    sorted.sort_by_key(|span| span.start);
    let mut gaps = Vec::new();
    let mut at = 0;
    for span in sorted {
        if span.start < at || span.end > total {
            return Err(FormatError::BadValue { what: "layout" });
        }
        if span.start > at {
            gaps.push(at..span.start);
        }
        at = span.end;
    }
    if at < total {
        gaps.push(at..total);
    }
    Ok(gaps)
}

/// A file of the project: its path relative to the root ('/'-separated) and its SHA-256.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blob {
    pub file: String,
    pub sha256: String,
}

/// `citrus.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub schema: u32,
    pub generator: String,
    /// What the source file was; schema 1 manifests have no such field and are CIAs.
    #[serde(default)]
    pub container: Container,
    pub source: Source,
    /// The CIA-level parts; present exactly for [`Container::Cia`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cia: Option<CiaPart>,
    /// The CCI-level parts; present exactly for [`Container::Cci`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cci: Option<CciPart>,
    pub content: Vec<ContentPart>,
}

/// The parts of a game card image that are not partitions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CciPart {
    /// `.citrus/cci/header.bin`: the whole 0x4000-byte header (it holds key material).
    pub header: Blob,
    /// The byte every gap and a blank tail consist of (0xFF for retail images).
    pub fill: u8,
    /// [`CCI_TAIL_FILE`]: the bytes after the last partition, present only when they are not all
    /// `fill`. It starts where the last partition ends and runs to the end of the source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tail: Option<Blob>,
}

/// The project file that keeps a CCI's non-blank tail.
pub const CCI_TAIL_FILE: &str = "cci-tail.bin";

/// The kind of file a project was extracted from and builds back into.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Container {
    #[default]
    Cia,
    /// A standalone NCCH (CXI or CFA): one content, folder `0000`.
    Ncch,
    /// A game card image: its partitions are the contents, indices 0 to 7.
    Cci,
}

impl Container {
    /// The name `citrus.toml` uses.
    pub fn name(self) -> &'static str {
        match self {
            Container::Cia => "cia",
            Container::Ncch => "ncch",
            Container::Cci => "cci",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    /// File name only, never a directory.
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CiaPart {
    pub header: Blob,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certs: Option<Blob>,
    pub ticket: Blob,
    pub tmd: Blob,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Blob>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentPart {
    pub index: u16,
    /// Content ID, 8 lowercase hex digits.
    pub id: String,
    pub type_flags: u16,
    /// Whether the content is stored AES-CBC-encrypted; can differ from the TMD's bit when a tool
    /// decrypted the content but left the bit set.
    pub stored_encrypted: bool,
    pub size: u64,
    /// The TMD hash: SHA-256 of the content without the CIA's AES-CBC layer.
    pub sha256: String,
    pub folder: String,
    pub ncch: NcchPart,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NcchPart {
    pub header: Blob,
    /// "CXI" or "CFA".
    pub kind: String,
    /// The crypto mode as `NcchCrypto` displays it.
    pub crypto: String,
    pub stripped: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exheader: Option<Blob>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<Blob>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plain: Option<Blob>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exefs: Option<ExeFsPart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub romfs: Option<RomFsPart>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExeFsPart {
    pub header: Blob,
    pub files: Vec<ExeFsFilePart>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExeFsFilePart {
    /// The name in the ExeFS header.
    pub name: String,
    pub size: u32,
    /// The extracted file (`code.bin` decompressed).
    pub file: Blob,
    /// The original compressed `.code`, when it was compressed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compressed: Option<Blob>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RomFsPart {
    pub ivfc: Blob,
    pub meta: Blob,
    /// `.citrus/<idx>/romfs.toml`, a [`RomFsIndex`].
    pub index: Blob,
}

/// `romfs.toml`: every directory and file of a RomFS, in table order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RomFsIndex {
    /// '/'-joined paths; `""` is the root.
    pub dirs: Vec<String>,
    pub files: Vec<RomFsFilePart>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RomFsFilePart {
    pub path: String,
    /// Offset relative to the RomFS data offset.
    pub data_offset: u64,
    pub size: u64,
    pub sha256: String,
}

impl Manifest {
    /// Whether rebuilding the project as it was stored needs keys: a content stored with the CIA's
    /// encryption, or an NCCH that no tool decrypted and whose crypto is neither NoCrypto nor the
    /// application fixed key (zero). A crypto text CitrusTool does not know counts as keyed.
    pub fn needs_keys(&self) -> bool {
        let keyless = [
            NcchCrypto::None.to_string(),
            NcchCrypto::FixedKey { system: false }.to_string(),
        ];
        self.content.iter().any(|content| {
            let ncch = &content.ncch;
            content.stored_encrypted || (!keyless.contains(&ncch.crypto) && !ncch.stripped)
        })
    }

    /// The CIA-level parts, or an error for a project that is not a CIA.
    pub fn cia_part(&self) -> Result<&CiaPart, BuildError> {
        self.cia.as_ref().ok_or_else(|| {
            BuildError::Invalid(format!(
                "this is an {} project, not a CIA project",
                self.container.name().to_uppercase()
            ))
        })
    }

    /// The CCI-level parts, or an error for a project that is not a CCI.
    pub fn cci_part(&self) -> Result<&CciPart, BuildError> {
        self.cci
            .as_ref()
            .ok_or_else(|| BuildError::Invalid("this is not a CCI project".to_string()))
    }

    pub fn to_toml(&self) -> String {
        toml::to_string(self).expect("the manifest has only TOML-compatible fields")
    }

    pub fn from_toml(text: &str) -> Result<Manifest, toml::de::Error> {
        toml::from_str(text)
    }
}

impl RomFsIndex {
    pub fn to_toml(&self) -> String {
        toml::to_string(self).expect("the RomFS index has only TOML-compatible fields")
    }

    pub fn from_toml(text: &str) -> Result<RomFsIndex, toml::de::Error> {
        toml::from_str(text)
    }
}

/// What the user changed in one content, compared with the manifest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContentChanges {
    pub exheader: bool,
    pub logo: bool,
    pub plain: bool,
    /// ExeFS names (as in the ExeFS header) whose file changed.
    pub exefs: Vec<String>,
    /// `None` when the RomFS tree is unchanged.
    pub romfs: Option<RomFsChanges>,
}

/// A changed RomFS: the whole current tree plus what differs from `romfs.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RomFsChanges {
    /// Every file of the tree now, '/'-joined, sorted.
    pub files: Vec<String>,
    /// Every directory of the tree now (empty ones included, the root not), sorted.
    pub dirs: Vec<String>,
    pub changed: Vec<String>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

/// A project whose `.citrus/` blobs still have their manifest hashes, with the user's changes.
#[derive(Debug)]
pub struct LoadedProject {
    pub root: PathBuf,
    pub manifest: Manifest,
    /// The RomFS index of each content (same order as `manifest.content`).
    pub romfs: Vec<Option<RomFsIndex>>,
    /// The changes of each content (same order as `manifest.content`).
    pub changes: Vec<ContentChanges>,
    /// The file names in `patches/`, in byte order.
    pub patches: Vec<String>,
    /// Project-relative paths of the OS and editor files that `load` skipped, sorted (see
    /// [`is_os_or_editor_file`]).
    pub ignored: Vec<String>,
    /// Every file the build may read, as it was when `load` looked at it.
    fingerprints: Seen,
}

/// Lowercase hex of a SHA-256.
fn hex(hash: &[u8; 32]) -> String {
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

fn modified(path: impl Into<String>) -> BuildError {
    BuildError::Modified { path: path.into() }
}

/// `rel` inside `root`, refusing anything but plain components ('/'-separated).
fn inside(root: &Path, rel: &str) -> Result<PathBuf, BuildError> {
    let path = Path::new(rel);
    let plain = !rel.is_empty() && path.components().all(|c| matches!(c, Component::Normal(_)));
    if !plain {
        return Err(modified(rel));
    }
    let full = root.join(path);
    refuse_symlinks_below(root, &full)?;
    Ok(full)
}

/// Fails with [`BuildError::Symlink`] when `path` or any folder between `root` and it is a
/// symlink: a project holds only regular files and folders, so nothing outside it is pulled in.
/// The root itself may be a link.
fn refuse_symlinks_below(root: &Path, path: &Path) -> Result<(), BuildError> {
    let Ok(rel) = path.strip_prefix(root) else {
        return Ok(());
    };
    let mut probe = root.to_path_buf();
    for part in rel.components() {
        probe.push(part);
        if fs::symlink_metadata(&probe).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err(BuildError::Symlink {
                path: probe
                    .strip_prefix(root)
                    .unwrap_or(&probe)
                    .display()
                    .to_string(),
            });
        }
    }
    Ok(())
}

/// The SHA-256 of the project file `rel`, or `Modified` when it is missing.
/// What identifies a file's content without reading it: if any of these changed, the file may
/// have changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprint {
    len: u64,
    modified: Option<std::time::SystemTime>,
    #[cfg(unix)]
    inode: (u64, u64),
    #[cfg(unix)]
    changed: (i64, i64),
}

impl Fingerprint {
    fn of(meta: &fs::Metadata) -> Fingerprint {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Fingerprint {
            len: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            inode: (meta.dev(), meta.ino()),
            #[cfg(unix)]
            changed: (meta.ctime(), meta.ctime_nsec()),
        }
    }
}

/// Every project file `load` looked at, with its fingerprint from before it was read.
type Seen = Vec<(String, Fingerprint)>;

fn file_hash(
    seen: &mut Seen,
    root: &Path,
    rel: &str,
    cancel: &Cancel,
) -> Result<String, BuildError> {
    let path = inside(root, rel)?;
    match fs::symlink_metadata(&path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Err(modified(rel)),
        Err(source) => {
            return Err(BuildError::Unreadable {
                path: rel.to_string(),
                source,
            });
        }
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(BuildError::Symlink {
                path: rel.to_string(),
            });
        }
        Ok(meta) => seen.push((rel.to_string(), Fingerprint::of(&meta))),
    }
    let source = FileSource::open(&path).map_err(|source| BuildError::Unreadable {
        path: rel.to_string(),
        source,
    })?;
    let hash = copy_range(&source, 0, source.len(), &mut io::sink(), cancel).map_err(|source| {
        if cancel.is_cancelled() {
            BuildError::Cancelled
        } else {
            BuildError::Unreadable {
                path: rel.to_string(),
                source,
            }
        }
    })?;
    Ok(hex(&hash))
}

/// The most threads [`file_hashes`] hashes on.
const HASH_THREADS: usize = 8;

#[cfg(test)]
thread_local! {
    /// How many threads the last [`file_hashes`] on this thread hashed on.
    static HASH_WORKERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many files the last [`file_hashes`] on this thread hashed.
    static HASHED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// [`file_hash`] of each of `rels`, in their order, as many as the machine has cores at a time
/// (at most [`HASH_THREADS`]): each file's hash or the error its hash gave. After the first
/// error in order no file is hashed; the files after it give [`BuildError::Cancelled`], which a
/// caller stopping at the first error never sees. `seen` gets each file read, in that order.
fn file_hashes(
    seen: &mut Seen,
    root: &Path,
    rels: &[String],
    cancel: &Cancel,
) -> Vec<Result<String, BuildError>> {
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(HASH_THREADS)
        .min(rels.len())
        .max(1);
    let next = std::sync::atomic::AtomicUsize::new(0);
    // the lowest index whose hash failed (or was cancelled): files after it are not hashed, as
    // the first error in order is what the caller gets
    let failed = std::sync::atomic::AtomicUsize::new(usize::MAX);
    let mut slots: Vec<Option<(Seen, Result<String, BuildError>)>> =
        (0..rels.len()).map(|_| None).collect();
    let done = std::sync::Mutex::new(&mut slots);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(rel) = rels.get(i) else {
                        break;
                    };
                    if i > failed.load(std::sync::atomic::Ordering::Relaxed) {
                        continue;
                    }
                    let mut read = Seen::new();
                    let hash = file_hash(&mut read, root, rel, cancel);
                    if hash.is_err() {
                        failed.fetch_min(i, std::sync::atomic::Ordering::Relaxed);
                    }
                    done.lock().unwrap_or_else(|e| e.into_inner())[i] = Some((read, hash));
                }
            });
        }
    });
    #[cfg(test)]
    HASH_WORKERS.with(|w| w.set(workers));
    #[cfg(test)]
    HASHED.with(|h| h.set(slots.iter().flatten().filter(|(_, r)| r.is_ok()).count()));
    slots
        .into_iter()
        .map(|slot| {
            let (read, hash) = slot.unwrap_or_else(|| (Seen::new(), Err(BuildError::Cancelled)));
            seen.extend(read);
            hash
        })
        .collect()
}

fn check_blob(
    seen: &mut Seen,
    root: &Path,
    blob: &Blob,
    cancel: &Cancel,
) -> Result<(), BuildError> {
    if file_hash(seen, root, &blob.file, cancel)? != blob.sha256 {
        return Err(modified(&blob.file));
    }
    Ok(())
}

/// Carries the relative path of a symlink out of `listing`'s walk.
#[derive(Debug)]
struct SymlinkFound(String);

impl std::fmt::Display for SymlinkFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "symbolic link {}", self.0)
    }
}

impl std::error::Error for SymlinkFound {}

/// An entry that is neither a regular file nor a folder, found by [`listing`].
#[derive(Debug)]
struct NotRegular(String);

impl std::fmt::Display for NotRegular {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} is not a regular file", self.0)
    }
}

impl std::error::Error for NotRegular {}

/// A file or folder name that is not valid UTF-8 (shown lossily), found by [`listing`].
#[derive(Debug)]
struct NotUtf8(String);

impl std::fmt::Display for NotUtf8 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: the name is not valid UTF-8", self.0)
    }
}

impl std::error::Error for NotUtf8 {}

/// The largest `citrus.toml` read: far more than any title needs.
pub const MAX_MANIFEST: u64 = 64 * 1024 * 1024;

/// The text of the project's `citrus.toml`. Only a regular file is opened (a FIFO would block)
/// and at most [`MAX_MANIFEST`] bytes are read.
pub fn read_manifest_text(root: &Path) -> Result<String, BuildError> {
    use std::io::Read;
    let path = root.join(MANIFEST);
    if root.is_file() {
        return Err(BuildError::Invalid(format!(
            "{} is a file, not an unpacked project: unpack a title first (`citrustool extract`)",
            root.display()
        )));
    }
    if root.is_dir() && fs::symlink_metadata(&path).is_err() {
        return Err(BuildError::Invalid(format!(
            "{} is not an unpacked project: it has no {MANIFEST}",
            root.display()
        )));
    }
    let mut text = String::new();
    crate::io::open_regular(&path)
        .and_then(|file| file.take(MAX_MANIFEST + 1).read_to_string(&mut text))
        .map_err(|err| BuildError::Manifest(err.to_string()))?;
    if text.len() as u64 > MAX_MANIFEST {
        return Err(BuildError::Manifest(format!(
            "it is larger than {MAX_MANIFEST} bytes"
        )));
    }
    Ok(text)
}

/// Whether the file `rel` of the project at `root` is as it was unpacked, by the hash the project
/// keeps of it. None for a file the title did not have, or where that cannot be told.
pub fn is_as_unpacked(root: &Path, rel: &str) -> Option<bool> {
    let manifest = Manifest::from_toml(&read_manifest_text(root).ok()?).ok()?;
    let content = (manifest.content.iter()).find(|c| {
        rel.strip_prefix(&c.folder)
            .is_some_and(|r| r.starts_with('/'))
    })?;
    let ncch = &content.ncch;
    let romfs = format!("{}/romfs/", content.folder);
    let sha256 = match rel.strip_prefix(&romfs) {
        Some(path) => {
            let index = inside(root, &ncch.romfs.as_ref()?.index.file).ok()?;
            let index = RomFsIndex::from_toml(&fs::read_to_string(index).ok()?).ok()?;
            index.files.into_iter().find(|f| f.path == path)?.sha256
        }
        None => {
            let parts = [&ncch.exheader, &ncch.logo, &ncch.plain];
            let exefs = ncch.exefs.iter().flat_map(|e| &e.files).map(|f| &f.file);
            let mut all = parts.into_iter().flatten().chain(exefs);
            all.find(|b| b.file == rel)?.sha256.clone()
        }
    };
    let now = file_hash(&mut Seen::new(), root, rel, &Cancel::default()).ok()?;
    Some(now == sha256)
}

/// Files that operating systems and editors leave in folders: Finder (`.DS_Store`, `._*`),
/// Explorer (`Thumbs.db`, `desktop.ini`), editor backups (`*~`) and swap files (`.*.swp`,
/// `.*.swo`), and what CitrusTool's own writing leaves when it is cut off midway: the rewrite of an
/// archive (`.*.citrus-new`, removed by the next write of that archive) and any other file
/// (`.citrustool-*`, see [`crate::output::write_file_atomic`]). A project ignores them unless its
/// manifest lists them.
pub fn is_os_or_editor_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    [".DS_Store", "Thumbs.db", "desktop.ini"]
        .iter()
        .any(|junk| name.eq_ignore_ascii_case(junk))
        || name.starts_with("._")
        || name.starts_with(crate::output::TEMP_PREFIX)
        || name.ends_with('~')
        || (name.starts_with('.')
            && (name.ends_with(".swp") || name.ends_with(".swo") || name.ends_with(".citrus-new")))
}

/// Moves the OS and editor files of `files` that `known` does not list into `ignored`, as
/// `<prefix>/<file>`.
fn drop_os_files(
    files: &mut BTreeSet<String>,
    known: &BTreeSet<String>,
    prefix: &str,
    ignored: &mut Vec<String>,
) {
    let dropped: Vec<String> = files
        .iter()
        .filter(|file| is_os_or_editor_file(file) && !known.contains(*file))
        .cloned()
        .collect();
    for file in dropped {
        files.remove(&file);
        ignored.push(format!("{prefix}/{file}"));
    }
}

/// Relative paths ('/'-separated) of all files and directories below `dir`, sorted. A symlink
/// anywhere below `dir` gives `BuildError::Symlink`, a name that is not valid UTF-8
/// `BuildError::Invalid`.
/// [`listing`] of the project folder `root/rel`, which must not be or lie below a symlink.
fn project_listing(
    root: &Path,
    rel: &Path,
) -> Result<(BTreeSet<String>, BTreeSet<String>), BuildError> {
    let dir = root.join(rel);
    refuse_symlinks_below(root, &dir)?;
    listing(&dir)
}

pub(crate) fn listing(dir: &Path) -> Result<(BTreeSet<String>, BTreeSet<String>), BuildError> {
    fn walk(
        root: &Path,
        dir: &Path,
        files: &mut BTreeSet<String>,
        dirs: &mut BTreeSet<String>,
    ) -> io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            let relative = path.strip_prefix(root).expect("below root");
            if relative.to_str().is_none() {
                return Err(io::Error::other(NotUtf8(
                    relative.to_string_lossy().into_owned(),
                )));
            }
            let rel = path
                .strip_prefix(root)
                .expect("below root")
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            let kind = fs::symlink_metadata(&path)?.file_type();
            if kind.is_symlink() {
                return Err(io::Error::other(SymlinkFound(rel)));
            }
            if kind.is_dir() {
                dirs.insert(rel);
                walk(root, &path, files, dirs)?;
            } else if kind.is_file() {
                files.insert(rel);
            } else {
                // a FIFO, socket or device: opening one could block or have side effects
                return Err(io::Error::other(NotRegular(rel)));
            }
        }
        Ok(())
    }
    let (mut files, mut dirs) = (BTreeSet::new(), BTreeSet::new());
    if dir.exists() {
        walk(dir, dir, &mut files, &mut dirs).map_err(|source| {
            let prefix = dir.strip_prefix(project_root_hint(dir)).unwrap_or(dir);
            if let Some(NotRegular(rel)) = source
                .get_ref()
                .and_then(|e| e.downcast_ref::<NotRegular>())
            {
                return BuildError::Invalid(format!(
                    "{}/{rel} is not a regular file",
                    prefix.display()
                ));
            }
            if let Some(NotUtf8(rel)) = source.get_ref().and_then(|e| e.downcast_ref::<NotUtf8>()) {
                return BuildError::Invalid(format!(
                    "{}/{rel}: the name is not valid UTF-8",
                    prefix.display()
                ));
            }
            match source
                .get_ref()
                .and_then(|e| e.downcast_ref::<SymlinkFound>())
            {
                Some(SymlinkFound(rel)) => BuildError::Symlink {
                    path: format!("{}/{rel}", prefix.display()),
                },
                None => BuildError::Read(crate::error::ReadError::Io {
                    what: "project folder",
                    source,
                }),
            }
        })?;
    }
    Ok((files, dirs))
}

/// The project-relative prefix of a listed folder: its last two components (`<idx>/romfs`,
/// `<idx>/exefs`) or `patches`.
fn project_root_hint(dir: &Path) -> &Path {
    let depth = if dir.ends_with("patches") { 1 } else { 2 };
    let mut root = dir;
    for _ in 0..depth {
        root = root.parent().unwrap_or(root);
    }
    root
}

impl LoadedProject {
    /// Loads the project at `root` and checks that nothing in it was changed.
    pub fn load(root: &Path, cancel: &Cancel) -> Result<LoadedProject, BuildError> {
        let text = read_manifest_text(root)?;
        let manifest =
            Manifest::from_toml(&text).map_err(|err| BuildError::Manifest(err.to_string()))?;
        if !SCHEMAS_READ.contains(&manifest.schema) {
            return Err(FormatError::Unsupported {
                what: "manifest schema",
            }
            .into());
        }
        let mismatch = || {
            BuildError::Invalid(format!(
                "citrus.toml: container = \"{}\" does not match the manifest's [cia]/[cci] parts",
                manifest.container.name()
            ))
        };
        match (manifest.container, &manifest.cia, &manifest.cci) {
            (Container::Cia, Some(_), None) => {}
            (Container::Ncch, None, None) if manifest.schema >= 2 => {
                let single = matches!(manifest.content.as_slice(), [part] if part.index == 0 && part.folder == "0000");
                if !single {
                    return Err(BuildError::Invalid(
                        "citrus.toml: an NCCH project (container = \"ncch\") has exactly one content, index 0 in folder 0000"
                            .to_string(),
                    ));
                }
            }
            (Container::Cci, None, Some(_)) if manifest.schema >= 2 => {
                let mut indices = BTreeSet::new();
                for part in &manifest.content {
                    if part.index > 7 || !indices.insert(part.index) {
                        return Err(BuildError::Invalid(format!(
                            "citrus.toml: a CCI has partitions 0 to 7, each once, not {}",
                            part.index
                        )));
                    }
                }
            }
            _ => return Err(mismatch()),
        }
        let mut seen = Seen::new();
        if let Some(cci) = &manifest.cci {
            check_blob(&mut seen, root, &cci.header, cancel)?;
            if let Some(tail) = &cci.tail {
                check_blob(&mut seen, root, tail, cancel)?;
            }
        }
        if let Some(cia) = &manifest.cia {
            for blob in [
                Some(&cia.header),
                cia.certs.as_ref(),
                Some(&cia.ticket),
                Some(&cia.tmd),
                cia.meta.as_ref(),
            ]
            .into_iter()
            .flatten()
            {
                check_blob(&mut seen, root, blob, cancel)?;
            }
            // the CIA header (pristine, checked above) says which contents the original carries;
            // a content it leaves out has no extracted original to build from
            let header = fs::read(inside(root, &cia.header.file)?)
                .map_err(|err| BuildError::Manifest(format!("{}: {err}", cia.header.file)))?;
            let header = crate::formats::cia::CiaHeader::parse(&header)?;
            if let Some(content) = manifest
                .content
                .iter()
                .find(|content| !header.has_content(content.index))
            {
                return Err(BuildError::Invalid(format!(
                    "citrus.toml: content {:04x} is not in the original CIA, so it cannot be built",
                    content.index
                )));
            }
        }
        let mut romfs = Vec::new();
        let mut all_changes = Vec::new();
        let mut ignored = Vec::new();
        for content in &manifest.content {
            if content.folder != content_folder(content.index) {
                return Err(BuildError::Manifest(format!(
                    "content {:04x} must live in the folder {}",
                    content.index,
                    content_folder(content.index)
                )));
            }
            let ncch = &content.ncch;
            let mut changes = ContentChanges::default();
            check_blob(&mut seen, root, &ncch.header, cancel)?;
            if let Some(blob) = &ncch.exheader {
                let size = fs::symlink_metadata(inside(root, &blob.file)?)
                    .map(|meta| meta.len())
                    .unwrap_or(0x800);
                if size != 0x800 {
                    return Err(BuildError::Invalid(format!(
                        "{} must be exactly 0x800 bytes",
                        blob.file
                    )));
                }
            }
            for (blob, flag) in [
                (&ncch.exheader, &mut changes.exheader),
                (&ncch.logo, &mut changes.logo),
                (&ncch.plain, &mut changes.plain),
            ] {
                if let Some(blob) = blob {
                    *flag = file_hash(&mut seen, root, &blob.file, cancel)? != blob.sha256;
                }
            }
            if let Some(exefs) = &ncch.exefs {
                check_blob(&mut seen, root, &exefs.header, cancel)?;
                let mut expected = BTreeSet::new();
                let (mut files, _) =
                    project_listing(root, &Path::new(&content.folder).join("exefs"))?;
                let prefix = format!("{}/exefs", content.folder);
                let known: BTreeSet<String> = exefs
                    .files
                    .iter()
                    .map(|file| {
                        let file = &file.file.file;
                        file.strip_prefix(&format!("{prefix}/"))
                            .unwrap_or(file)
                            .to_string()
                    })
                    .collect();
                drop_os_files(&mut files, &known, &prefix, &mut ignored);
                for file in &exefs.files {
                    let name = file
                        .file
                        .file
                        .strip_prefix(&format!("{}/exefs/", content.folder))
                        .unwrap_or(&file.file.file);
                    if !files.contains(name) {
                        return Err(exefs_set_error(&content.folder));
                    }
                    if file_hash(&mut seen, root, &file.file.file, cancel)? != file.file.sha256 {
                        changes.exefs.push(file.name.clone());
                    }
                    if let Some(original) = &file.compressed {
                        check_blob(&mut seen, root, original, cancel)?;
                    }
                    let prefix = format!("{}/exefs/", content.folder);
                    expected.insert(
                        file.file
                            .file
                            .strip_prefix(&prefix)
                            .unwrap_or(&file.file.file)
                            .to_string(),
                    );
                }
                if files != expected {
                    return Err(exefs_set_error(&content.folder));
                }
            }
            romfs.push(match &ncch.romfs {
                None => None,
                Some(part) => {
                    for blob in [&part.ivfc, &part.meta, &part.index] {
                        check_blob(&mut seen, root, blob, cancel)?;
                    }
                    let text = fs::read_to_string(inside(root, &part.index.file)?)
                        .map_err(|err| BuildError::Manifest(err.to_string()))?;
                    let index = RomFsIndex::from_toml(&text)
                        .map_err(|err| BuildError::Manifest(err.to_string()))?;
                    let prefix = format!("{}/romfs", content.folder);
                    let (mut files, dirs) =
                        project_listing(root, &Path::new(&content.folder).join("romfs"))?;
                    let expected_dirs: BTreeSet<String> = index
                        .dirs
                        .iter()
                        .filter(|d| !d.is_empty())
                        .cloned()
                        .collect();
                    let expected_files: BTreeSet<String> =
                        index.files.iter().map(|f| f.path.clone()).collect();
                    drop_os_files(&mut files, &expected_files, &prefix, &mut ignored);
                    let mut tree = RomFsChanges {
                        files: files.iter().cloned().collect(),
                        dirs: dirs.iter().cloned().collect(),
                        changed: Vec::new(),
                        added: files.difference(&expected_files).cloned().collect(),
                        removed: expected_files.difference(&files).cloned().collect(),
                    };
                    let present: Vec<_> = index
                        .files
                        .iter()
                        .filter(|f| files.contains(&f.path))
                        .collect();
                    let rels: Vec<String> = present
                        .iter()
                        .map(|f| format!("{prefix}/{}", f.path))
                        .collect();
                    for (file, hash) in present
                        .iter()
                        .zip(file_hashes(&mut seen, root, &rels, cancel))
                    {
                        if hash? != file.sha256 {
                            tree.changed.push(file.path.clone());
                        }
                    }
                    tree.changed.sort();
                    for path in &tree.added {
                        let rel = format!("{prefix}/{path}");
                        let meta = fs::symlink_metadata(inside(root, &rel)?).map_err(|source| {
                            BuildError::Unreadable {
                                path: rel.clone(),
                                source,
                            }
                        })?;
                        seen.push((rel, Fingerprint::of(&meta)));
                    }
                    let unchanged = tree.changed.is_empty()
                        && tree.added.is_empty()
                        && tree.removed.is_empty()
                        && dirs == expected_dirs;
                    if !unchanged {
                        changes.romfs = Some(tree);
                    }
                    Some(index)
                }
            });
            all_changes.push(changes);
        }
        let (mut patches, patch_dirs) = project_listing(root, Path::new("patches"))?;
        drop_os_files(&mut patches, &BTreeSet::new(), "patches", &mut ignored);
        ignored.sort();
        if let Some(dir) = patch_dirs.iter().next() {
            return Err(BuildError::Invalid(format!(
                "patches/ may hold only patch files, not the folder patches/{dir}"
            )));
        }
        for name in &patches {
            let rel = format!("patches/{name}");
            let meta =
                fs::symlink_metadata(root.join(&rel)).map_err(|source| BuildError::Unreadable {
                    path: rel.clone(),
                    source,
                })?;
            seen.push((rel, Fingerprint::of(&meta)));
        }
        Ok(LoadedProject {
            root: root.to_path_buf(),
            manifest,
            romfs,
            changes: all_changes,
            patches: patches.into_iter().collect(),
            ignored,
            fingerprints: seen,
        })
    }

    /// The first project file that changed since [`LoadedProject::load`] looked at it, if any.
    pub fn changed_since_load(&self) -> Option<String> {
        self.fingerprints.iter().find_map(|(rel, before)| {
            let now = fs::symlink_metadata(self.root.join(rel)).ok();
            (now.as_ref().map(Fingerprint::of).as_ref() != Some(before)).then(|| rel.clone())
        })
    }

    /// See [`Manifest::needs_keys`].
    pub fn needs_keys(&self) -> bool {
        self.manifest.needs_keys()
    }

    /// No file differs from the manifest and `patches/` is empty.
    pub fn is_unchanged(&self) -> bool {
        self.first_change().is_none()
    }

    /// The project-relative path of the first change, for messages.
    pub fn first_change(&self) -> Option<String> {
        (0..self.manifest.content.len())
            .find_map(|i| self.first_change_in(i))
            .or_else(|| self.patches.first().map(|name| format!("patches/{name}")))
    }

    /// The first change in content `i` (manifest order), patches not included.
    pub fn first_change_in(&self, i: usize) -> Option<String> {
        {
            let (content, changes) = (&self.manifest.content[i], &self.changes[i]);
            let folder = &content.folder;
            for (changed, name) in [
                (changes.exheader, "exheader.bin"),
                (changes.logo, "logo.bin"),
                (changes.plain, "plain.bin"),
            ] {
                if changed {
                    return Some(format!("{folder}/{name}"));
                }
            }
            if let Some(name) = changes.exefs.first() {
                let file = content
                    .ncch
                    .exefs
                    .iter()
                    .flat_map(|exefs| &exefs.files)
                    .find(|file| &file.name == name)
                    .map(|file| file.file.file.clone());
                return file.or_else(|| Some(format!("{folder}/exefs")));
            }
            if let Some(romfs) = &changes.romfs {
                let path = [&romfs.changed, &romfs.added, &romfs.removed]
                    .into_iter()
                    .flatten()
                    .next();
                return Some(match path {
                    Some(path) => format!("{folder}/romfs/{path}"),
                    None => format!("{folder}/romfs"),
                });
            }
        }
        None
    }
}

fn exefs_set_error(folder: &str) -> BuildError {
    BuildError::Invalid(format!(
        "{folder}/exefs: ExeFS files can be edited, but not added or removed"
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_early_error_stops_the_hashing_of_later_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut rels: Vec<String> = (0..200).map(|i| format!("f{i}.bin")).collect();
        for rel in &rels {
            std::fs::write(dir.path().join(rel), vec![7u8; 64 * 1024]).unwrap();
        }
        rels[1] = "missing.bin".into();
        let mut seen = Vec::new();
        let hashes = super::file_hashes(&mut seen, dir.path(), &rels, &Default::default());
        assert!(hashes[0].is_ok());
        assert!(matches!(hashes[1], Err(super::BuildError::Modified { .. })));
        let hashed = super::HASHED.with(std::cell::Cell::get);
        assert!(hashed < 100, "{hashed} of 199 files hashed after the error");
    }

    #[test]
    fn many_files_are_hashed_on_several_threads_in_their_order() {
        let dir = tempfile::tempdir().unwrap();
        let rels: Vec<String> = (0..64).map(|i| format!("f{i}.bin")).collect();
        for (i, rel) in rels.iter().enumerate() {
            std::fs::write(dir.path().join(rel), vec![i as u8; 1000 + i]).unwrap();
        }
        let mut alone = Vec::new();
        let one_by_one: Vec<String> = rels
            .iter()
            .map(|r| super::file_hash(&mut alone, dir.path(), r, &Default::default()).unwrap())
            .collect();
        let mut seen = Vec::new();
        let mut rels_missing = rels.clone();
        // the last one: an error stops the files after it
        rels_missing.push("missing.bin".into());
        let mut hashes =
            super::file_hashes(&mut seen, dir.path(), &rels_missing, &Default::default());
        assert!(matches!(
            hashes.pop(),
            Some(Err(super::BuildError::Modified { .. }))
        ));
        let hashes: Vec<String> = hashes.into_iter().map(|h| h.unwrap()).collect();
        assert_eq!(hashes, one_by_one);
        let names = |s: &super::Seen| s.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
        assert_eq!(names(&seen), names(&alone), "files seen, in order");
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        assert_eq!(
            super::HASH_WORKERS.with(std::cell::Cell::get),
            cores.min(super::HASH_THREADS),
            "threads hashing"
        );
    }

    use crate::build::BuildError;
    use crate::extract::extract_cia;
    use crate::output::Cancel;
    use crate::reader::CiaReader;
    use crate::test_support::cia::{CiaSpec, build_cia};
    use crate::test_support::ncch::dummy_keys;
    use std::path::PathBuf;

    fn extracted() -> (tempfile::TempDir, PathBuf) {
        let keys = dummy_keys();
        let cia = build_cia(&CiaSpec::sample_with_romfs(&keys, true), &keys);
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        extract_cia(
            &CiaReader::open(&cia[..]).unwrap(),
            &keys,
            "sample.cia",
            &root,
            &[],
            false,
            &Cancel::default(),
        )
        .unwrap();
        (dir, root)
    }

    fn modified(root: &std::path::Path) -> String {
        match LoadedProject::load(root, &Cancel::default()) {
            Err(BuildError::Modified { path }) => path,
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn unchanged_project_loads() {
        let (_dir, root) = extracted();
        let project = LoadedProject::load(&root, &Cancel::default()).unwrap();
        assert_eq!(project.manifest.content.len(), 2);
        assert!(project.romfs.iter().all(Option::is_some));
    }

    fn load(root: &std::path::Path) -> LoadedProject {
        LoadedProject::load(root, &Cancel::default()).unwrap()
    }

    fn manifest_error(root: &std::path::Path) -> String {
        match LoadedProject::load(root, &Cancel::default()) {
            Err(BuildError::Invalid(message)) => message,
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn unchanged_project_has_no_changes() {
        let (_dir, root) = extracted();
        let project = load(&root);
        assert!(project.is_unchanged());
        assert_eq!(project.first_change(), None);
        assert!(
            project
                .changes
                .iter()
                .all(|c| *c == ContentChanges::default())
        );
    }

    #[test]
    fn edited_file_is_reported() {
        let (_dir, root) = extracted();
        std::fs::write(root.join("0000/romfs/a.txt"), b"hellO").unwrap();
        let project = load(&root);
        let romfs = project.changes[0].romfs.as_ref().unwrap();
        assert_eq!(romfs.changed, ["a.txt"]);
        assert!(romfs.added.is_empty() && romfs.removed.is_empty());
        assert!(romfs.files.contains(&"a.txt".to_string()));
        assert!(!project.is_unchanged());
        assert_eq!(project.first_change().as_deref(), Some("0000/romfs/a.txt"));
    }

    #[test]
    fn added_romfs_file_is_reported() {
        let (_dir, root) = extracted();
        std::fs::write(root.join("0000/romfs/new.bin"), b"new").unwrap();
        let project = load(&root);
        assert_eq!(
            project.changes[0].romfs.as_ref().unwrap().added,
            ["new.bin"]
        );
    }

    #[test]
    fn removed_romfs_file_is_reported() {
        let (_dir, root) = extracted();
        std::fs::remove_file(root.join("0000/romfs/a.txt")).unwrap();
        let project = load(&root);
        let romfs = project.changes[0].romfs.as_ref().unwrap();
        assert_eq!(romfs.removed, ["a.txt"]);
        assert!(!romfs.files.contains(&"a.txt".to_string()));
    }

    #[test]
    fn empty_romfs_dir_is_kept_in_the_tree() {
        let (_dir, root) = extracted();
        std::fs::create_dir(root.join("0000/romfs/empty")).unwrap();
        let project = load(&root);
        let romfs = project.changes[0].romfs.as_ref().unwrap();
        assert!(romfs.dirs.contains(&"empty".to_string()));
    }

    #[test]
    fn edited_icon_is_reported() {
        let (_dir, root) = extracted();
        std::fs::write(root.join("0000/exefs/icon.bin"), b"icon").unwrap();
        assert_eq!(load(&root).changes[0].exefs, ["icon"]);
    }

    #[test]
    fn edited_exheader_is_reported() {
        let (_dir, root) = extracted();
        let path = root.join("0000/exheader.bin");
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[0] ^= 1;
        std::fs::write(&path, bytes).unwrap();
        let changes = &load(&root).changes[0];
        assert!(changes.exheader && !changes.logo && !changes.plain);
    }

    #[test]
    fn removed_exefs_file_is_refused() {
        let (_dir, root) = extracted();
        std::fs::remove_file(root.join("0000/exefs/icon.bin")).unwrap();
        assert!(manifest_error(&root).contains("ExeFS"));
    }

    #[test]
    fn added_exefs_file_is_refused() {
        let (_dir, root) = extracted();
        std::fs::write(root.join("0000/exefs/extra.bin"), b"x").unwrap();
        assert!(manifest_error(&root).contains("ExeFS"));
    }

    #[test]
    fn exheader_must_keep_its_size() {
        let (_dir, root) = extracted();
        std::fs::write(root.join("0000/exheader.bin"), vec![0u8; 0x7FF]).unwrap();
        assert!(manifest_error(&root).contains("0x800"));
    }

    #[test]
    fn edited_blob_is_refused() {
        let (_dir, root) = extracted();
        let ticket = root.join(".citrus/cia/ticket.bin");
        let mut bytes = std::fs::read(&ticket).unwrap();
        bytes[0x150] ^= 1;
        std::fs::write(&ticket, bytes).unwrap();
        assert_eq!(modified(&root), ".citrus/cia/ticket.bin");
    }

    #[test]
    fn content_folder_must_match_its_index() {
        let (_dir, root) = extracted();
        let manifest = root.join("citrus.toml");
        let text = std::fs::read_to_string(&manifest)
            .unwrap()
            .replace("folder = \"0001\"", "folder = \"../..\"");
        std::fs::write(&manifest, text).unwrap();
        assert!(matches!(
            LoadedProject::load(&root, &Cancel::default()),
            Err(BuildError::Manifest(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_refused() {
        let (dir, root) = extracted();
        let outside = dir.path().join("outside.txt");
        std::fs::copy(root.join("0000/romfs/a.txt"), &outside).unwrap();
        std::fs::remove_file(root.join("0000/romfs/a.txt")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("0000/romfs/a.txt")).unwrap();
        assert!(matches!(
            LoadedProject::load(&root, &Cancel::default()),
            Err(BuildError::Symlink { ref path }) if path == "0000/romfs/a.txt"
        ));
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_file_is_not_reported_as_changed() {
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            return; // root can read anything
        }
        let (_dir, root) = extracted();
        let file = root.join("0000/romfs/a.txt");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
        let result = LoadedProject::load(&root, &Cancel::default());
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(
            matches!(result, Err(BuildError::Unreadable { ref path, .. }) if path == "0000/romfs/a.txt"),
            "{result:?}"
        );
    }

    #[test]
    fn os_and_editor_files_are_ignored() {
        let (_dir, root) = extracted();
        for rel in [
            "patches/.DS_Store",
            "0000/exefs/Thumbs.db",
            "0000/romfs/desktop.ini",
            "0000/romfs/Dir/._a.txt",
            "0000/romfs/a.txt~",
            "0000/romfs/.a.txt.swp",
        ] {
            std::fs::write(root.join(rel), b"junk").unwrap();
        }
        let project = load(&root);
        assert!(project.is_unchanged(), "{:?}", project.first_change());
        assert_eq!(
            project.ignored,
            [
                "0000/exefs/Thumbs.db",
                "0000/romfs/.a.txt.swp",
                "0000/romfs/Dir/._a.txt",
                "0000/romfs/a.txt~",
                "0000/romfs/desktop.ini",
                "patches/.DS_Store",
            ]
        );
    }

    #[test]
    fn a_single_file_tells_whether_it_is_as_unpacked() {
        let (_dir, root) = extracted();
        let files = [
            "0000/romfs/a.txt",
            "0000/exefs/icon.bin",
            "0000/exheader.bin",
        ];
        for file in files {
            assert_eq!(is_as_unpacked(&root, file), Some(true), "{file}");
            let mut bytes = std::fs::read(root.join(file)).unwrap();
            bytes[0] ^= 1;
            std::fs::write(root.join(file), bytes).unwrap();
            assert_eq!(is_as_unpacked(&root, file), Some(false), "{file}");
        }
        std::fs::write(root.join("0000/romfs/new.bin"), b"new").unwrap();
        for file in ["0000/romfs/new.bin", "0000/romfs/none.bin", "a.txt", "../x"] {
            assert_eq!(is_as_unpacked(&root, file), None, "{file}");
        }
    }

    #[test]
    fn os_files_are_recognised_by_name() {
        for name in [
            ".DS_Store",
            "thumbs.db",
            "Desktop.ini",
            "._x",
            "x~",
            ".x.swp",
            "d/.x.swo",
            "a/0/.8.citrus-new",
            "0000/romfs/Sound/.citrustool-gaQoIF",
        ] {
            assert!(is_os_or_editor_file(name), "{name}");
        }
        for name in [
            "DS_Store",
            "a.swp",
            "x.bin",
            "~x",
            "_x",
            "x.citrus-new",
            "citrustool-x",
            ".citrustool",
        ] {
            assert!(!is_os_or_editor_file(name), "{name}");
        }
    }

    #[test]
    fn patches_are_listed() {
        let (_dir, root) = extracted();
        std::fs::write(root.join("patches/b.ips"), b"PATCH").unwrap();
        std::fs::write(root.join("patches/a.bps"), b"BPS1").unwrap();
        let project = load(&root);
        assert_eq!(project.patches, ["a.bps", "b.ips"]);
        assert!(!project.is_unchanged());
        assert_eq!(project.first_change().as_deref(), Some("patches/a.bps"));
    }

    #[test]
    fn subdirectory_in_patches_is_refused() {
        let (_dir, root) = extracted();
        std::fs::create_dir(root.join("patches/sub")).unwrap();
        assert!(manifest_error(&root).contains("patches"));
    }

    use super::*;
    use crate::formats::FormatError;

    fn blob(file: &str) -> Blob {
        Blob {
            file: file.into(),
            sha256: "ab".repeat(32),
        }
    }

    fn sample_manifest() -> Manifest {
        let ncch = |romfs: bool| NcchPart {
            header: blob(".citrus/0000/ncch-header.bin"),
            kind: "CXI".into(),
            crypto: "secure, method 0x01 (7.x)".into(),
            stripped: false,
            exheader: Some(blob("0000/exheader.bin")),
            logo: None,
            plain: Some(blob("0000/plain.bin")),
            exefs: Some(ExeFsPart {
                header: blob(".citrus/0000/exefs-header.bin"),
                files: vec![ExeFsFilePart {
                    name: ".code".into(),
                    size: 0x10,
                    file: blob("0000/exefs/code.bin"),
                    compressed: Some(blob(".citrus/0000/code.lz")),
                }],
            }),
            romfs: romfs.then(|| RomFsPart {
                ivfc: blob(".citrus/0000/ivfc.bin"),
                meta: blob(".citrus/0000/romfs-meta.bin"),
                index: blob(".citrus/0000/romfs.toml"),
            }),
        };
        Manifest {
            schema: SCHEMA,
            generator: "citrustool test".into(),
            source: Source {
                name: "x.cia".into(),
                size: 0x4000,
                sha256: "cd".repeat(32),
            },
            container: Container::Cia,
            cia: Some(CiaPart {
                header: blob(".citrus/cia/header.bin"),
                certs: Some(blob(".citrus/cia/certs.bin")),
                ticket: blob(".citrus/cia/ticket.bin"),
                tmd: blob(".citrus/cia/tmd.bin"),
                meta: None,
            }),
            cci: None,
            content: vec![
                ContentPart {
                    index: 0,
                    id: "00000002".into(),
                    type_flags: 1,
                    stored_encrypted: true,
                    size: 0x7400,
                    sha256: "ef".repeat(32),
                    folder: "0000".into(),
                    ncch: ncch(true),
                },
                ContentPart {
                    index: 1,
                    id: "00000001".into(),
                    type_flags: 1,
                    stored_encrypted: true,
                    size: 0x1600,
                    sha256: "01".repeat(32),
                    folder: "0001".into(),
                    ncch: ncch(false),
                },
            ],
        }
    }

    #[test]
    fn schema_1_manifest_loads_as_cia() {
        let (_dir, root) = extracted();
        let path = root.join(MANIFEST);
        let text = std::fs::read_to_string(&path).unwrap();
        let old: String = text
            .lines()
            .filter(|line| !line.starts_with("container"))
            .map(|line| {
                if line.starts_with("schema") {
                    "schema = 1\n".to_string()
                } else {
                    format!("{line}\n")
                }
            })
            .collect();
        assert_ne!(old, text);
        std::fs::write(&path, old).unwrap();
        let project = load(&root);
        assert_eq!(project.manifest.container, Container::Cia);
        assert!(project.is_unchanged());
    }

    #[test]
    fn ncch_manifest_roundtrips_through_toml() {
        let mut manifest = sample_manifest();
        manifest.content.truncate(1);
        manifest.container = Container::Ncch;
        manifest.cia = None;
        let text = manifest.to_toml();
        assert!(text.contains("container = \"ncch\""), "{text}");
        assert!(!text.contains("[cia]"), "{text}");
        assert_eq!(Manifest::from_toml(&text).unwrap(), manifest);
    }

    fn cci_manifest() -> Manifest {
        let mut manifest = sample_manifest();
        manifest.container = Container::Cci;
        manifest.cia = None;
        manifest.cci = Some(CciPart {
            header: Blob {
                file: ".citrus/cci/header.bin".into(),
                sha256: "ab".repeat(32),
            },
            fill: 0xFF,
            tail: None,
        });
        manifest
    }

    #[test]
    fn cci_manifest_roundtrips_through_toml() {
        let manifest = cci_manifest();
        let text = manifest.to_toml();
        assert!(text.contains("container = \"cci\""), "{text}");
        assert!(text.contains("[cci]") && !text.contains("[cia]"), "{text}");
        assert_eq!(Manifest::from_toml(&text).unwrap(), manifest);
    }

    /// Writes `manifest` over the extracted sample project's `citrus.toml`.
    fn with_manifest(root: &std::path::Path, manifest: &Manifest) {
        std::fs::write(root.join(MANIFEST), manifest.to_toml()).unwrap();
    }

    #[test]
    fn cci_container_needs_its_part() {
        let (_dir, root) = extracted();
        let mut manifest =
            Manifest::from_toml(&std::fs::read_to_string(root.join(MANIFEST)).unwrap()).unwrap();
        manifest.container = Container::Cci;
        manifest.cia = None;
        with_manifest(&root, &manifest);
        assert!(manifest_error(&root).contains("container"));
    }

    #[test]
    fn cci_partition_index_above_7_is_refused() {
        let (_dir, root) = extracted();
        let mut manifest =
            Manifest::from_toml(&std::fs::read_to_string(root.join(MANIFEST)).unwrap()).unwrap();
        let header = manifest.cia.take().unwrap().header;
        manifest.container = Container::Cci;
        manifest.cci = Some(CciPart {
            header,
            fill: 0xFF,
            tail: None,
        });
        manifest.content[1].index = 8;
        manifest.content[1].folder = "0008".into();
        with_manifest(&root, &manifest);
        assert!(manifest_error(&root).contains("partition"));
    }

    #[test]
    fn container_and_cia_part_must_agree() {
        let (_dir, root) = extracted();
        let path = root.join(MANIFEST);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(
            &path,
            text.replace("container = \"cia\"", "container = \"ncch\""),
        )
        .unwrap();
        assert!(manifest_error(&root).contains("container"));
    }

    #[test]
    fn content_folders_and_exefs_names_follow_ctrtool() {
        assert_eq!(content_folder(1), "0001");
        assert_eq!(content_folder(0xABCD), "abcd");
        assert_eq!(exefs_file_name(".code").unwrap(), "code.bin");
        assert_eq!(exefs_file_name("icon").unwrap(), "icon.bin");
        assert!(matches!(
            exefs_file_name(".."),
            Err(FormatError::UnsafeName { .. })
        ));
    }

    #[test]
    fn gaps_are_the_uncovered_ranges() {
        assert_eq!(
            gaps(0x100, &[0x40..0x100, 0x10..0x20]).unwrap(),
            [0..0x10, 0x20..0x40]
        );
        assert_eq!(
            gaps(0x10, &[]).unwrap(),
            [Range {
                start: 0,
                end: 0x10
            }]
        );
        assert_eq!(
            gaps(0x10, &[0..0x8, 0x8..0x8, 0x8..0x10]).unwrap(),
            Vec::<std::ops::Range<u64>>::new()
        );
        assert_eq!(
            gaps(0x100, &[0x10..0x30, 0x20..0x40]).unwrap_err(),
            FormatError::BadValue { what: "layout" }
        );
        assert_eq!(
            gaps(
                0x100,
                &[Range {
                    start: 0xF0,
                    end: 0x110
                }]
            )
            .unwrap_err(),
            FormatError::BadValue { what: "layout" }
        );
    }

    #[test]
    fn manifest_round_trips_through_toml() {
        let manifest = sample_manifest();
        let text = manifest.to_toml();
        assert_eq!(text, sample_manifest().to_toml());
        assert_eq!(Manifest::from_toml(&text).unwrap(), manifest);
        let index = RomFsIndex {
            dirs: vec!["".into(), "Dir".into()],
            files: vec![RomFsFilePart {
                path: "Dir/b.bin".into(),
                data_offset: 0x10,
                size: 3,
                sha256: "aa".repeat(32),
            }],
        };
        assert_eq!(RomFsIndex::from_toml(&index.to_toml()).unwrap(), index);
    }

    #[test]
    fn manifest_has_no_key_or_personal_fields() {
        let text = sample_manifest().to_toml();
        for field in [
            "title_key",
            "key_y",
            "ticket_id",
            "device_id",
            "account_id",
            "signature",
        ] {
            assert!(!text.contains(field), "manifest has a {field} field");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_in_a_project_is_refused_not_opened() {
        let (dir, root) = extracted();
        let fifo = root.join("0000/romfs/fifo.bin");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = LoadedProject::load(&root, &Cancel::default()).map(|_| ());
            tx.send(result.err().map(|e| e.to_string())).unwrap();
        });
        let err = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("loading blocked on the FIFO");
        assert!(err.unwrap().contains("not a regular file"));
        drop(dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_manifest_is_refused_not_opened() {
        let (dir, root) = extracted();
        std::fs::remove_file(root.join(MANIFEST)).unwrap();
        assert!(
            std::process::Command::new("mkfifo")
                .arg(root.join(MANIFEST))
                .status()
                .unwrap()
                .success()
        );
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            tx.send(read_manifest_text(&root).is_err()).unwrap();
        });
        assert!(
            rx.recv_timeout(std::time::Duration::from_secs(5))
                .expect("blocked")
        );
        drop(dir);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_project_folders_are_refused() {
        for linked in ["0000/romfs", ".citrus"] {
            let (dir, root) = extracted();
            let outside = dir.path().join("outside");
            std::fs::rename(root.join(linked), &outside).unwrap();
            std::os::unix::fs::symlink(&outside, root.join(linked)).unwrap();
            let err = LoadedProject::load(&root, &Cancel::default()).unwrap_err();
            assert!(matches!(err, BuildError::Symlink { .. }), "{linked}: {err}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_project_root_is_fine() {
        let (dir, root) = extracted();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&root, &link).unwrap();
        assert!(LoadedProject::load(&link, &Cancel::default()).is_ok());
    }
}
