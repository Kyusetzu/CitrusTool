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
use crate::formats::romfs::check_entry_name;

pub const MANIFEST: &str = "citrus.toml";
pub const SCHEMA: u32 = 1;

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
    pub source: Source,
    pub cia: CiaPart,
    pub content: Vec<ContentPart>,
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

/// A project whose every file and blob still has its manifest hash.
#[derive(Debug)]
pub struct LoadedProject {
    pub root: PathBuf,
    pub manifest: Manifest,
    /// The RomFS index of each content (same order as `manifest.content`).
    pub romfs: Vec<Option<RomFsIndex>>,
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
    Ok(root.join(path))
}

/// The SHA-256 of the project file `rel`, or `Modified` when it is missing.
fn file_hash(root: &Path, rel: &str, cancel: &Cancel) -> Result<String, BuildError> {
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
        Ok(_) => {}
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

fn check_blob(root: &Path, blob: &Blob, cancel: &Cancel) -> Result<(), BuildError> {
    if file_hash(root, &blob.file, cancel)? != blob.sha256 {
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

/// Relative paths ('/'-separated) of all files and directories below `dir`, sorted. A symlink
/// anywhere below `dir` gives `BuildError::Symlink`.
fn listing(dir: &Path) -> Result<(BTreeSet<String>, BTreeSet<String>), BuildError> {
    fn walk(
        root: &Path,
        dir: &Path,
        files: &mut BTreeSet<String>,
        dirs: &mut BTreeSet<String>,
    ) -> io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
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
            } else {
                files.insert(rel);
            }
        }
        Ok(())
    }
    let (mut files, mut dirs) = (BTreeSet::new(), BTreeSet::new());
    if dir.exists() {
        walk(dir, dir, &mut files, &mut dirs).map_err(|source| {
            let prefix = dir.strip_prefix(project_root_hint(dir)).unwrap_or(dir);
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

/// Fails with `Modified` for the first entry of `actual` not in `expected`, or the reverse.
fn same_set(
    prefix: &str,
    actual: &BTreeSet<String>,
    expected: &BTreeSet<String>,
) -> Result<(), BuildError> {
    if let Some(extra) = actual.difference(expected).next() {
        return Err(modified(format!("{prefix}/{extra}")));
    }
    if let Some(missing) = expected.difference(actual).next() {
        return Err(modified(format!("{prefix}/{missing}")));
    }
    Ok(())
}

impl LoadedProject {
    /// Loads the project at `root` and checks that nothing in it was changed.
    pub fn load(root: &Path, cancel: &Cancel) -> Result<LoadedProject, BuildError> {
        let text = fs::read_to_string(root.join(MANIFEST))
            .map_err(|err| BuildError::Manifest(err.to_string()))?;
        let manifest =
            Manifest::from_toml(&text).map_err(|err| BuildError::Manifest(err.to_string()))?;
        if manifest.schema != SCHEMA {
            return Err(FormatError::Unsupported {
                what: "manifest schema",
            }
            .into());
        }
        let cia = &manifest.cia;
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
            check_blob(root, blob, cancel)?;
        }
        let mut romfs = Vec::new();
        for content in &manifest.content {
            if content.folder != content_folder(content.index) {
                return Err(BuildError::Manifest(format!(
                    "content {:04x} must live in the folder {}",
                    content.index,
                    content_folder(content.index)
                )));
            }
            let ncch = &content.ncch;
            check_blob(root, &ncch.header, cancel)?;
            for blob in [&ncch.exheader, &ncch.logo, &ncch.plain]
                .into_iter()
                .flatten()
            {
                check_blob(root, blob, cancel)?;
            }
            if let Some(exefs) = &ncch.exefs {
                check_blob(root, &exefs.header, cancel)?;
                let mut expected = BTreeSet::new();
                for file in &exefs.files {
                    check_blob(root, &file.file, cancel)?;
                    if let Some(original) = &file.compressed {
                        check_blob(root, original, cancel)?;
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
                let (files, _) = listing(&root.join(&content.folder).join("exefs"))?;
                same_set(&format!("{}/exefs", content.folder), &files, &expected)?;
            }
            romfs.push(match &ncch.romfs {
                None => None,
                Some(part) => {
                    for blob in [&part.ivfc, &part.meta, &part.index] {
                        check_blob(root, blob, cancel)?;
                    }
                    let text = fs::read_to_string(inside(root, &part.index.file)?)
                        .map_err(|err| BuildError::Manifest(err.to_string()))?;
                    let index = RomFsIndex::from_toml(&text)
                        .map_err(|err| BuildError::Manifest(err.to_string()))?;
                    let prefix = format!("{}/romfs", content.folder);
                    let (files, dirs) = listing(&root.join(&content.folder).join("romfs"))?;
                    let expected_dirs: BTreeSet<String> = index
                        .dirs
                        .iter()
                        .filter(|d| !d.is_empty())
                        .cloned()
                        .collect();
                    let expected_files: BTreeSet<String> =
                        index.files.iter().map(|f| f.path.clone()).collect();
                    same_set(&prefix, &files, &expected_files)?;
                    same_set(&prefix, &dirs, &expected_dirs)?;
                    for file in &index.files {
                        let rel = format!("{prefix}/{}", file.path);
                        if file_hash(root, &rel, cancel)? != file.sha256 {
                            return Err(modified(rel));
                        }
                    }
                    Some(index)
                }
            });
        }
        let (patches, patch_dirs) = listing(&root.join("patches"))?;
        if let Some(entry) = patches.iter().chain(patch_dirs.iter()).next() {
            return Err(modified(format!("patches/{entry}")));
        }
        Ok(LoadedProject {
            root: root.to_path_buf(),
            manifest,
            romfs,
        })
    }
}

#[cfg(test)]
mod tests {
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

    #[test]
    fn edited_file_is_refused() {
        let (_dir, root) = extracted();
        std::fs::write(root.join("0000/romfs/a.txt"), b"hellO").unwrap();
        assert_eq!(modified(&root), "0000/romfs/a.txt");
    }

    #[test]
    fn extra_romfs_file_is_refused() {
        let (_dir, root) = extracted();
        std::fs::write(root.join("0000/romfs/new.bin"), b"new").unwrap();
        assert_eq!(modified(&root), "0000/romfs/new.bin");
    }

    #[test]
    fn missing_file_is_refused() {
        let (_dir, root) = extracted();
        std::fs::remove_file(root.join("0000/exefs/icon.bin")).unwrap();
        assert_eq!(modified(&root), "0000/exefs/icon.bin");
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
    fn patches_must_be_empty() {
        let (_dir, root) = extracted();
        std::fs::write(root.join("patches/code.ips"), b"PATCH").unwrap();
        assert_eq!(modified(&root), "patches/code.ips");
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
            cia: CiaPart {
                header: blob(".citrus/cia/header.bin"),
                certs: Some(blob(".citrus/cia/certs.bin")),
                ticket: blob(".citrus/cia/ticket.bin"),
                tmd: blob(".citrus/cia/tmd.bin"),
                meta: None,
            },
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
}
