//! A folder's entries, what each one is, and the selection in it.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use citrus_core::detect::FileKind;

use citrus_core::io::{FileSource, ReadAt};
use citrus_core::keys::KeySet;
use citrus_core::project::Manifest;
use citrus_core::reader::{CciReader, CiaReader, NcchReader};

use crate::front::title::{TitleKind, TitleLine, parse_file_name};
use crate::ops::{Target, kind_of};

/// What an entry of a listing is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryKind {
    Parent,
    Folder,
    Project,
    Title(FileKind),
    /// An ARM ELF, as devkitARM links homebrew: it can become a project.
    Elf,
    /// BLZ-compressed code (an ExeFS `.code`): it can be decompressed.
    Code,
    /// An ARM ELF beside the title or project it was exported from: for Ghidra, not a project.
    ExportedCode,
    Other,
    /// Cannot be read or opened; the reason.
    Unreadable(String),
    /// A regular file whose kind is not detected yet (see [`Listing::detect_pending`]).
    Pending,
}

/// How many files a listing detects at once; the rest follow in the background, so a huge folder
/// does not stop the UI.
pub const DETECT_AT_ONCE: usize = 256;
/// How many pending files one UI tick detects.
pub const DETECT_PER_TICK: usize = 64;
/// How long a listing may spend detecting at once, and one UI tick: slow (network) folders then
/// fill in over several frames instead of freezing the UI.
pub const DETECT_TIME_AT_ONCE: std::time::Duration = std::time::Duration::from_millis(100);
pub const DETECT_TIME_PER_TICK: std::time::Duration = std::time::Duration::from_millis(8);

/// Detects a pending entry: its kind and, for a title, its title line.
fn detect(entry: &mut Entry) {
    if entry.kind == EntryKind::Project {
        let manifest = manifest_of(&entry.path);
        entry.title = Some(title_of_project(&entry.path, manifest.as_ref()));
        entry.needs_keys = manifest.is_some_and(|m| m.needs_keys());
        return;
    }
    // one open per file: its kind and, for a title, its IDs come from the same source
    let source = match FileSource::open(&entry.path) {
        Ok(source) => source,
        Err(err) => {
            entry.kind =
                EntryKind::Unreadable(format!("cannot open {}: {err}", entry.path.display()));
            return;
        }
    };
    entry.kind = match citrus_core::detect::detect(&source) {
        Ok(Some(kind)) => EntryKind::Title(kind),
        Ok(None) => plain_kind(&source, &entry.path),
        Err(err) => EntryKind::Unreadable(format!("{:#}", anyhow::Error::from(err))),
    };
    if let EntryKind::Title(kind) = entry.kind {
        entry.title = Some(title_line_from(&source, &entry.path, kind));
        entry.needs_keys = needs_keys(&source, kind);
    }
}

/// How many contents of a CIA [`needs_keys`] looks into: a DLC can hold thousands, and they are
/// encrypted alike.
const CONTENTS_LOOKED_AT: usize = 16;

/// Whether the title in `source` can be read only with keys. A decrypted one can do without, also
/// where its flags still say encrypted; one that cannot be read at all would gain nothing by keys.
pub fn needs_keys<S: ReadAt + ?Sized>(source: &S, kind: FileKind) -> bool {
    let none = KeySet::default();
    match kind {
        FileKind::Cia => CiaReader::open(source).is_ok_and(|cia| {
            cia.contents().iter().take(CONTENTS_LOOKED_AT).any(|c| {
                cia.is_stored_encrypted(c)
                    || (cia.ncch(c, &none)).is_ok_and(|n| !n.missing_keys().is_empty())
            })
        }),
        FileKind::Ncsd => CciReader::open(source).is_ok_and(|cci| {
            (cci.partitions().iter())
                .any(|p| (cci.ncch(p, &none)).is_ok_and(|n| !n.missing_keys().is_empty()))
        }),
        FileKind::Ncch => {
            NcchReader::open(source, &none).is_ok_and(|n| !n.missing_keys().is_empty())
        }
        _ => false,
    }
}

/// What an undetected file is: an ARM ELF, compressed code, or something else.
fn plain_kind<S: ReadAt + ?Sized>(source: &S, path: &Path) -> EntryKind {
    let len = source.len();
    let mut head = [0u8; 0x14];
    if len >= 52 && source.read_exact_at(0, &mut head).is_ok() {
        let machine = u16::from_le_bytes([head[0x12], head[0x13]]);
        if head.starts_with(b"\x7fELF") && head[4] == 1 && head[5] == 1 && machine == 40 {
            return if exported_from_beside(path) {
                EntryKind::ExportedCode
            } else {
                EntryKind::Elf
            };
        }
    }
    let named_code = path
        .file_name()
        .is_some_and(|name| name.to_string_lossy().to_ascii_lowercase().contains("code"));
    if named_code && is_blz(source, len) {
        return EntryKind::Code;
    }
    EntryKind::Other
}

/// Whether the `len` bytes of `source` end in a plausible BLZ footer: header length 8 to 11,
/// 0xFF padding before the footer, a stream inside the file and a decompressed size the
/// decompressor accepts.
fn is_blz<S: ReadAt + ?Sized>(source: &S, len: u64) -> bool {
    use citrus_core::formats::blz::{MAX_CODE, MAX_COMPRESSED_CODE};
    if !(12..=MAX_COMPRESSED_CODE).contains(&len) {
        return false;
    }
    let mut tail = [0u8; 12];
    if source.read_exact_at(len - 12, &mut tail).is_err() {
        return false;
    }
    let w0 = u32::from_le_bytes([tail[4], tail[5], tail[6], tail[7]]);
    let delta = u32::from_le_bytes([tail[8], tail[9], tail[10], tail[11]]);
    let (end_distance, header_len) = (u64::from(w0 & 0x00FF_FFFF), (w0 >> 24) as usize);
    (8..=11).contains(&header_len)
        && end_distance <= len
        && end_distance >= header_len as u64
        && tail[12 - header_len..4].iter().all(|&b| b == 0xFF)
        && len + u64::from(delta) <= MAX_CODE as u64
}

/// Whether the ELF at `path` sits beside a title or project of the same name, the way Code for
/// Ghidra writes it (`game.cia` → `game.elf`, `Game v1.0.0/` → `Game v1.0.0.elf`).
fn exported_from_beside(path: &Path) -> bool {
    let Some(stem) = path.file_stem() else {
        return false;
    };
    let folder = path.with_file_name(stem);
    folder.join(citrus_core::project::MANIFEST).is_file()
        || ["cia", "cxi", "cci", "3ds", "app"]
            .iter()
            .any(|ext| folder.with_extension(ext).is_file())
}

/// The detail line of an entry that is not a title: what an ELF or compressed code is.
pub fn kind_detail(kind: &EntryKind) -> Option<&'static str> {
    match kind {
        EntryKind::Elf => Some("Homebrew ELF"),
        EntryKind::ExportedCode => Some("Exported code for Ghidra"),
        EntryKind::Code => Some("Compressed code"),
        _ => None,
    }
}

/// Whether `entry` has game code to export as an ELF: a project with code, a CXI, or a CIA
/// that is not DLC or a data archive (a CIA's code may be encrypted, so its title ID decides).
pub fn has_code(entry: &Entry) -> bool {
    match &entry.kind {
        EntryKind::Project => crate::front::guide::elf_allowed(&entry.path),
        EntryKind::Title(FileKind::Cia) => entry
            .title
            .as_ref()
            .and_then(|title| title.title_id)
            .is_none_or(title_has_code),
        EntryKind::Title(FileKind::Ncch) => ncch_is_cxi(&entry.path),
        _ => false,
    }
}

/// Whether the title `id` carries code: not DLC, not a system or shared data archive.
fn title_has_code(id: u64) -> bool {
    let high = (id >> 32) as u32;
    !matches!(high, 0x0004_008C | 0x0004_001B | 0x0004_009B | 0x0004_00DB)
}

/// Whether the NCCH at `path` is a CXI (its header is never encrypted).
fn ncch_is_cxi(path: &Path) -> bool {
    let Ok(source) = FileSource::open(path) else {
        return false;
    };
    let mut header = vec![0u8; 0x200];
    source.read_exact_at(0, &mut header).is_ok()
        && citrus_core::formats::ncch::NcchHeader::parse(&header)
            .is_ok_and(|header| header.kind_name() == "CXI")
}

/// Whether `extract` unpacks files of `kind` (the others are only inspected).
pub fn extractable(kind: FileKind) -> bool {
    matches!(
        kind,
        FileKind::Cia
            | FileKind::Ncch
            | FileKind::Ncsd
            | FileKind::ExeFs
            | FileKind::RomFs
            | FileKind::Ivfc
            | FileKind::Firm
    )
}

/// Whether an entry still waits for detection: a file of unknown kind, or a project not named yet.
fn needs_detection(entry: &Entry) -> bool {
    entry.kind == EntryKind::Pending || (entry.kind == EntryKind::Project && entry.title.is_none())
}

/// The title line of the title file at `path`: the clean name and region from its file name, and
/// the title ID and version from its headers where they can be read without keys.
pub fn title_line(path: &Path, kind: FileKind) -> TitleLine {
    match FileSource::open(path) {
        Ok(source) => title_line_from(&source, path, kind),
        Err(_) => title_line_from(&[][..], path, kind),
    }
}

/// [`title_line`] for a title already opened as `source`.
fn title_line_from<S: ReadAt + ?Sized>(source: &S, path: &Path, kind: FileKind) -> TitleLine {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let parts = parse_file_name(&file_name);
    let (title_id, version) = header_ids(source, kind);
    let version = version.or_else(|| parts.version_tag.as_deref().and_then(version_from_tag));
    TitleLine {
        name: parts.name,
        kind: title_id.map(TitleKind::from_title_id),
        title_id,
        version,
        region: parts.region,
        project: false,
    }
}

/// The title ID and version in a title's headers; `None` where they cannot be read.
fn header_ids<S: ReadAt + ?Sized>(source: &S, kind: FileKind) -> (Option<u64>, Option<u16>) {
    match kind {
        FileKind::Cia => match CiaReader::open(source) {
            Ok(cia) => (Some(cia.tmd().title_id), Some(cia.tmd().title_version)),
            Err(_) => (None, None),
        },
        FileKind::Ncsd => match CciReader::open(source) {
            Ok(cci) => (
                Some(cci.header().media_id),
                Some(cci.header().title_version),
            ),
            Err(_) => (None, None),
        },
        FileKind::Ncch => match NcchReader::open(source, &KeySet::default()) {
            Ok(ncch) => (Some(ncch.header().program_id), None),
            Err(_) => (None, None),
        },
        _ => (None, None),
    }
}

/// A `v1.2.3` tag as a title version.
pub fn version_from_tag(tag: &str) -> Option<u16> {
    let mut numbers = tag
        .strip_prefix('v')?
        .split('.')
        .map(|n| n.parse::<u16>().ok());
    let major = numbers.next()??;
    let minor = numbers.next().unwrap_or(Some(0))?;
    let micro = numbers.next().unwrap_or(Some(0))?;
    if major > 63 || minor > 63 || micro > 15 {
        return None;
    }
    Some(major << 10 | minor << 4 | micro)
}

/// The title line of the project folder `dir`: named after the file it was extracted from, with
/// the title ID and version from the TMD (CIA) or NCSD header (CCI) it keeps.
pub fn project_title(dir: &Path) -> TitleLine {
    title_of_project(dir, manifest_of(dir).as_ref())
}

fn manifest_of(dir: &Path) -> Option<Manifest> {
    let text = citrus_core::project::read_manifest_text(dir).ok()?;
    Manifest::from_toml(&text).ok()
}

/// [`project_title`] with the project's manifest, if it can be read.
fn title_of_project(dir: &Path, manifest: Option<&Manifest>) -> TitleLine {
    let name = manifest.map_or_else(
        || {
            dir.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        },
        |m| m.source.name.clone(),
    );
    let ids = manifest.and_then(|m| project_ids(dir, m));
    let parts = parse_file_name(&name);
    TitleLine {
        name: parts.name,
        kind: ids.map(|(id, _)| TitleKind::from_title_id(id)),
        title_id: ids.map(|(id, _)| id),
        version: ids.map(|(_, version)| version),
        region: parts.region,
        project: true,
    }
}

/// The largest TMD or NCSD header a project listing reads.
const PROJECT_HEADER_CAP: u64 = 1 << 20;

/// The title ID and version a project keeps in its TMD (CIA) or NCSD header (CCI).
fn project_ids(dir: &Path, manifest: &Manifest) -> Option<(u64, u16)> {
    let read = |file: &str| -> Option<Vec<u8>> {
        // the blob path comes from the manifest: stay inside the project, read regular files only
        let path = dir.join(file);
        if !path.starts_with(dir) || file.contains("..") {
            return None;
        }
        let mut bytes = Vec::new();
        citrus_core::io::open_regular(&path)
            .ok()?
            .take(PROJECT_HEADER_CAP)
            .read_to_end(&mut bytes)
            .ok()?;
        Some(bytes)
    };
    if let Some(cia) = &manifest.cia {
        let tmd = citrus_core::formats::tmd::Tmd::parse(&read(&cia.tmd.file)?).ok()?;
        return Some((tmd.title_id, tmd.title_version));
    }
    if let Some(cci) = &manifest.cci {
        let header =
            citrus_core::formats::ncsd::NcsdHeader::parse(&read(&cci.header.file)?).ok()?;
        return Some((header.media_id, header.title_version));
    }
    None
}

#[derive(Debug, Clone)]
pub struct Entry {
    /// The file name, folders with a trailing '/'.
    pub name: String,
    pub path: PathBuf,
    pub kind: EntryKind,
    /// The entry named as a title: titles and projects only, once detected.
    pub title: Option<TitleLine>,
    /// Whether it takes keys to read this title, or to build this project as it was; once detected.
    pub needs_keys: bool,
}

/// The entries of `dir` with every kind detected; see [`list_quick`].
pub fn list(dir: &Path) -> Vec<Entry> {
    let mut entries = list_quick(dir);
    for entry in &mut entries {
        if needs_detection(entry) {
            detect(entry);
        }
    }
    entries
}

/// The entries of `dir`: `..` (if it has a parent), then folders and projects, then files, each
/// sorted by name. Regular files are [`EntryKind::Pending`]: detecting them opens each one. An
/// entry that cannot be read is listed as [`EntryKind::Unreadable`]; nothing here fails or panics.
pub fn list_quick(dir: &Path) -> Vec<Entry> {
    let mut folders = Vec::new();
    let mut files = Vec::new();
    if let Ok(read) = fs::read_dir(dir) {
        for entry in read.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_link = fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink());
            match fs::metadata(&path) {
                Err(_) if is_link => files.push(Entry {
                    name,
                    path,
                    kind: EntryKind::Unreadable("broken link".into()),
                    title: None,
                    needs_keys: false,
                }),
                Err(err) => files.push(Entry {
                    name,
                    path,
                    kind: EntryKind::Unreadable(err.to_string()),
                    title: None,
                    needs_keys: false,
                }),
                Ok(meta) if meta.is_dir() => {
                    let kind = match fs::read_dir(&path) {
                        Err(err) => EntryKind::Unreadable(err.to_string()),
                        Ok(_) => match kind_of(&path) {
                            Ok(Target::Project) => EntryKind::Project,
                            _ => EntryKind::Folder,
                        },
                    };
                    folders.push(Entry {
                        name: format!("{name}/"),
                        path,
                        kind,
                        // projects are named during detection, which keeps to its time budget
                        title: None,
                        needs_keys: false,
                    });
                }
                // FIFOs and devices are never opened: opening one can block or have side effects
                Ok(meta) if !meta.is_file() => files.push(Entry {
                    name,
                    path,
                    kind: EntryKind::Unreadable("not a regular file".into()),
                    title: None,
                    needs_keys: false,
                }),
                Ok(_) => files.push(Entry {
                    name,
                    path,
                    kind: EntryKind::Pending,
                    title: None,
                    needs_keys: false,
                }),
            }
        }
    }
    folders.sort_by(|a, b| a.name.cmp(&b.name));
    files.sort_by(|a, b| a.name.cmp(&b.name));
    let mut entries = Vec::with_capacity(folders.len() + files.len() + 1);
    if let Some(parent) = dir.parent() {
        entries.push(Entry {
            name: "..".into(),
            path: parent.to_path_buf(),
            kind: EntryKind::Parent,
            title: None,
            needs_keys: false,
        });
    }
    entries.extend(folders);
    entries.extend(files);
    entries
}

/// The folder being browsed and the selection in it.
pub struct Listing {
    pub dir: PathBuf,
    pub entries: Vec<Entry>,
    pub selected: usize,
}

impl Listing {
    /// The listing of `dir`, made absolute first: outputs beside a selected entry are joined to
    /// the folder, so a relative folder would nest them twice.
    pub fn new(dir: PathBuf) -> Listing {
        let dir = std::path::absolute(&dir).unwrap_or(dir);
        let mut browser = Listing {
            dir,
            entries: Vec::new(),
            selected: 0,
        };
        browser.refresh_at(None);
        browser
    }

    pub fn selected(&self) -> Option<&Entry> {
        self.entries.get(self.selected)
    }

    /// Detects up to `budget` pending entries, the selected one first. Returns whether any remain.
    pub fn detect_pending(&mut self, budget: usize) -> bool {
        self.detect_pending_within(budget, std::time::Duration::MAX)
    }

    /// Detects up to `budget` pending entries within `time`, the selected one first (always).
    /// Returns whether any remain.
    pub fn detect_pending_within(&mut self, budget: usize, time: std::time::Duration) -> bool {
        let started = std::time::Instant::now();
        self.resolve_selected();
        let mut left = budget;
        for entry in &mut self.entries {
            if !needs_detection(entry) {
                continue;
            }
            if left == 0 || started.elapsed() >= time {
                return true;
            }
            detect(entry);
            left -= 1;
        }
        false
    }

    /// Whether some entries are not detected yet.
    pub fn has_pending(&self) -> bool {
        self.entries.iter().any(needs_detection)
    }

    /// Detects the selected entry now, if it is pending (before an action needs its kind).
    pub fn resolve_selected(&mut self) {
        // no let-chain: this crate keeps the workspace's Rust 1.85
        if let Some(entry) = self.entries.get_mut(self.selected) {
            if needs_detection(entry) {
                detect(entry);
            }
        }
    }

    /// Lists the folder again, keeping the selection on the entry named `name` if it is there.
    pub fn refresh_at(&mut self, name: Option<&str>) {
        self.entries = list_quick(&self.dir);
        self.selected = name
            .and_then(|name| self.entries.iter().position(|e| e.name == name))
            .unwrap_or(0)
            .min(self.entries.len().saturating_sub(1));
        self.detect_pending_within(DETECT_AT_ONCE, DETECT_TIME_AT_ONCE);
    }

    pub fn move_by(&mut self, delta: isize) {
        let last = self.entries.len().saturating_sub(1);
        self.selected = self.selected.saturating_add_signed(delta).min(last);
    }

    pub fn home(&mut self) {
        self.selected = 0;
    }

    pub fn end(&mut self) {
        self.selected = self.entries.len().saturating_sub(1);
    }

    /// Opens the selected folder or goes up. A file does nothing; an unreadable entry is an error.
    pub fn enter(&mut self) -> Result<(), String> {
        let Some(entry) = self.selected().cloned() else {
            return Ok(());
        };
        match entry.kind {
            EntryKind::Parent => {
                let child = self
                    .dir
                    .file_name()
                    .map(|name| format!("{}/", name.to_string_lossy()));
                self.dir = entry.path;
                self.refresh_at(child.as_deref());
            }
            EntryKind::Folder | EntryKind::Project => {
                self.dir = entry.path;
                self.refresh_at(None);
            }
            EntryKind::Unreadable(reason) => return Err(format!("{}: {reason}", entry.name)),
            EntryKind::Title(_)
            | EntryKind::Elf
            | EntryKind::ExportedCode
            | EntryKind::Code
            | EntryKind::Other
            | EntryKind::Pending => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::front::testing::fixture;

    #[test]
    fn a_relative_folder_becomes_absolute() {
        let listing = Listing::new(PathBuf::from("."));
        assert!(listing.dir.is_absolute(), "{}", listing.dir.display());
    }

    #[test]
    fn titles_get_a_title_line() {
        let f = fixture();
        let entries = list(f.dir.path());
        let game = entries.iter().find(|e| e.name == "game.cia").unwrap();
        let line = game.title.as_ref().unwrap();
        assert_eq!(line.name, "game");
        assert_eq!(line.title_id, Some(0x0004_0000_00AB_C000));
        assert_eq!(line.detail(), "Game · v2.3.0");
        let project = entries.iter().find(|e| e.name == "project/").unwrap();
        let line = project.title.as_ref().unwrap();
        assert!(line.project && line.name == "game", "{line:?}");
        assert!(
            entries
                .iter()
                .find(|e| e.name == "sub/")
                .unwrap()
                .title
                .is_none()
        );
        assert!(
            entries
                .iter()
                .find(|e| e.name == "notes.txt")
                .unwrap()
                .title
                .is_none()
        );
    }

    #[test]
    fn projects_are_named_during_detection() {
        let f = fixture();
        let quick = list_quick(f.dir.path());
        let project = quick.iter().find(|e| e.name == "project/").unwrap();
        assert!(project.title.is_none(), "list_quick reads no manifest");
        let entries = list(f.dir.path());
        let project = entries.iter().find(|e| e.name == "project/").unwrap();
        assert_eq!(
            project.title.as_ref().unwrap().detail(),
            "Project · Game · v2.3.0"
        );
    }

    #[test]
    fn only_what_is_encrypted_needs_keys() {
        use citrus_core::test_support::cci::{CciSpec, build_cci};
        use citrus_core::test_support::cia::{CiaSpec, build_cia};
        use citrus_core::test_support::dummy_keys;
        use citrus_core::test_support::ncch::{NcchSpec, build_ncch_spec};
        let f = fixture();
        let keys = dummy_keys();
        let dir = f.dir.path();
        // the same titles with the NCCHs marked as unencrypted, and without the CIA's own layer
        let plain = |spec: NcchSpec| {
            let spec = NcchSpec {
                other_flags: 0x04,
                ..spec
            };
            build_ncch_spec(&spec, &keys)
        };
        let app = plain(NcchSpec::sample_cxi_with_romfs(false));
        let manual = plain(NcchSpec::sample_cfa_with_romfs());
        std::fs::write(dir.join("plain.cxi"), &app).unwrap();
        let mut cia = CiaSpec::sample_with_romfs(&keys, false);
        let locked = cia.contents[0].data.clone();
        for (content, data) in cia.contents.iter_mut().zip([&app, &manual]) {
            (content.data, content.encrypted) = (data.clone(), false);
        }
        std::fs::write(dir.join("plain.cia"), build_cia(&cia, &keys)).unwrap();
        // a tool may leave the mark of the CIA's layer behind
        cia.contents[0].tmd_encrypted_flag = Some(true);
        std::fs::write(dir.join("marked.cia"), build_cia(&cia, &keys)).unwrap();
        // without that layer the NCCH can still be encrypted
        cia.contents[0].data = locked;
        std::fs::write(dir.join("half.cia"), build_cia(&cia, &keys)).unwrap();
        let mut cci = CciSpec::sample(&keys);
        std::fs::write(dir.join("game.3ds"), build_cci(&cci)).unwrap();
        for (n, partition) in cci.partitions.iter_mut().enumerate() {
            partition.1 = [&app, &manual, &manual][n].clone();
        }
        std::fs::write(dir.join("plain.3ds"), build_cci(&cci)).unwrap();
        crate::ops::extract(
            &dir.join("plain.cia"),
            &dir.join("plain project"),
            None,
            false,
            &citrus_core::output::Cancel::default(),
        )
        .unwrap();
        let entries = list(dir);
        let needs = |name: &str| {
            let entry = entries.iter().find(|e| e.name == name);
            entry.unwrap_or_else(|| panic!("{name}")).needs_keys
        };
        for name in ["game.cia", "app.cxi", "game.3ds", "half.cia", "project/"] {
            assert!(needs(name), "{name}");
        }
        let free = [
            "plain.cia",
            "marked.cia",
            "plain.cxi",
            "plain.3ds",
            "plain project/",
            "notes.txt",
            "sub/",
        ];
        for name in free {
            assert!(!needs(name), "{name}");
        }
    }

    #[test]
    fn a_damaged_title_keeps_its_file_name() {
        let dir = tempfile::tempdir().unwrap();
        let f = fixture();
        let bytes = std::fs::read(f.dir.path().join("game.cia")).unwrap();
        let name = "0004000E0008C400 Cut Short (v3.4.0) (E).cia";
        std::fs::write(dir.path().join(name), &bytes[..0x3000]).unwrap();
        let entries = list(dir.path());
        let entry = entries.iter().find(|e| e.name == name).unwrap();
        assert_eq!(entry.kind, EntryKind::Title(FileKind::Cia));
        let line = entry
            .title
            .as_ref()
            .expect("a title line from the file name");
        assert_eq!(line.name, "Cut Short");
        assert_eq!(line.region.as_deref(), Some("Europe"));
        assert_eq!(line.title_id, None);
    }

    fn names_and_kinds(entries: &[Entry]) -> Vec<(String, EntryKind)> {
        entries
            .iter()
            .map(|e| (e.name.clone(), e.kind.clone()))
            .collect()
    }

    #[test]
    fn entries_are_sorted_and_typed() {
        let f = fixture();
        assert_eq!(
            names_and_kinds(&list(f.dir.path())),
            [
                ("..".to_string(), EntryKind::Parent),
                ("keys/".to_string(), EntryKind::Folder),
                ("project/".to_string(), EntryKind::Project),
                ("sub/".to_string(), EntryKind::Folder),
                ("app.cxi".to_string(), EntryKind::Title(FileKind::Ncch)),
                ("game.cia".to_string(), EntryKind::Title(FileKind::Cia)),
                ("notes.txt".to_string(), EntryKind::Other),
            ]
        );
    }

    #[test]
    fn listing_moves_and_opens() {
        let f = fixture();
        let mut listing = Listing::new(f.dir.path().into());
        assert_eq!(listing.selected().unwrap().name, "..");
        listing.move_by(3);
        assert_eq!(listing.selected().unwrap().name, "sub/");
        listing.enter().unwrap();
        assert_eq!(listing.dir, f.dir.path().join("sub"));
        listing.enter().unwrap();
        assert_eq!(listing.selected().unwrap().name, "sub/");
        listing.end();
        listing.move_by(-1);
        assert_eq!(listing.selected().unwrap().name, "game.cia");
    }

    #[cfg(unix)]
    #[test]
    fn fifos_are_listed_without_being_opened() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("pipe");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        let path = dir.path().to_path_buf();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(list(&path)).unwrap());
        let entries = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("listing a folder with a FIFO blocked");
        let pipe = entries.iter().find(|e| e.name == "pipe").unwrap();
        assert_eq!(
            pipe.kind,
            EntryKind::Unreadable("not a regular file".into())
        );
    }

    #[test]
    fn large_folders_are_detected_lazily() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..(DETECT_AT_ONCE + 300) {
            std::fs::write(dir.path().join(format!("f{i:04}.bin")), b"x").unwrap();
        }
        let mut listing = Listing::new(dir.path().into());
        let pending = |l: &Listing| {
            l.entries
                .iter()
                .filter(|e| e.kind == EntryKind::Pending)
                .count()
        };
        // as many as the time allows are told at once, and never more than that
        let waiting = pending(&listing);
        assert!((300..=DETECT_AT_ONCE + 300).contains(&waiting), "{waiting}");
        listing.end();
        listing.resolve_selected();
        assert_eq!(listing.selected().unwrap().kind, EntryKind::Other);
        while listing.detect_pending(DETECT_PER_TICK) {}
        assert_eq!(pending(&listing), 0);
    }

    #[test]
    fn detection_stops_at_its_time_budget() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..(DETECT_AT_ONCE + 300) {
            std::fs::write(dir.path().join(format!("f{i:04}.bin")), b"x").unwrap();
        }
        let mut listing = Listing::new(dir.path().into());
        let pending = |l: &Listing| {
            l.entries
                .iter()
                .filter(|e| e.kind == EntryKind::Pending)
                .count()
        };
        let before = pending(&listing);
        assert!(listing.detect_pending_within(usize::MAX, std::time::Duration::ZERO));
        assert_eq!(
            pending(&listing),
            before,
            "a spent time budget detects nothing more"
        );
        assert!(!listing.detect_pending_within(usize::MAX, std::time::Duration::from_secs(60)));
        assert_eq!(pending(&listing), 0);
    }

    /// The first 52 bytes of an ELF: 32-bit, little endian, for `machine`.
    fn elf_header(machine: u16) -> Vec<u8> {
        let mut bytes = vec![0u8; 52];
        bytes[..4].copy_from_slice(b"\x7fELF");
        bytes[4] = 1;
        bytes[5] = 1;
        bytes[6] = 1;
        bytes[0x12..0x14].copy_from_slice(&machine.to_le_bytes());
        bytes
    }

    fn kind_in(dir: &Path, name: &str, bytes: &[u8]) -> EntryKind {
        std::fs::write(dir.join(name), bytes).unwrap();
        list(dir).into_iter().find(|e| e.name == name).unwrap().kind
    }

    #[test]
    fn arm_elf_is_detected() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            kind_in(dir.path(), "hello.elf", &elf_header(40)),
            EntryKind::Elf
        );
        assert_eq!(kind_detail(&EntryKind::Elf), Some("Homebrew ELF"));
    }

    #[test]
    fn x86_elf_is_other() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            kind_in(dir.path(), "tool.elf", &elf_header(3)),
            EntryKind::Other
        );
    }

    #[test]
    fn blz_code_is_detected() {
        let dir = tempfile::tempdir().unwrap();
        let blz = citrus_core::test_support::BLZ_VECTOR;
        assert_eq!(kind_in(dir.path(), "code.lz", &blz), EntryKind::Code);
        assert_eq!(kind_in(dir.path(), ".code", &blz), EntryKind::Code);
        assert_eq!(kind_detail(&EntryKind::Code), Some("Compressed code"));
    }

    #[test]
    fn a_file_named_code_that_is_not_blz_is_other() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            kind_in(dir.path(), "code.bin", b"plain code, not compressed at all"),
            EntryKind::Other
        );
    }

    #[test]
    fn a_blz_file_without_code_in_its_name_is_other() {
        let dir = tempfile::tempdir().unwrap();
        let blz = citrus_core::test_support::BLZ_VECTOR;
        assert_eq!(kind_in(dir.path(), "data.bin", &blz), EntryKind::Other);
    }

    #[test]
    fn only_containers_are_extractable() {
        for kind in [
            FileKind::Cia,
            FileKind::Ncch,
            FileKind::Ncsd,
            FileKind::ExeFs,
            FileKind::RomFs,
            FileKind::Firm,
            FileKind::Ivfc,
        ] {
            assert!(extractable(kind), "{kind}");
        }
        for kind in [
            FileKind::Tmd,
            FileKind::Ticket,
            FileKind::Certificate,
            FileKind::Crr,
            FileKind::Cro,
            FileKind::Smdh,
        ] {
            assert!(!extractable(kind), "{kind}");
        }
    }

    #[test]
    fn only_32_bit_little_endian_arm_elfs_are_homebrew() {
        let dir = tempfile::tempdir().unwrap();
        let mut wide = elf_header(40);
        wide[4] = 2;
        assert_eq!(kind_in(dir.path(), "wide.elf", &wide), EntryKind::Other);
        let mut big = elf_header(40);
        big[5] = 2;
        assert_eq!(kind_in(dir.path(), "big.elf", &big), EntryKind::Other);
    }

    #[test]
    fn an_elf_beside_its_title_is_exported_code() {
        let f = crate::front::testing::fixture();
        std::fs::write(f.dir.path().join("game.elf"), elf_header(40)).unwrap();
        std::fs::write(f.dir.path().join("project.elf"), elf_header(40)).unwrap();
        std::fs::write(f.dir.path().join("hello.elf"), elf_header(40)).unwrap();
        let entries = list(f.dir.path());
        let kind = |name: &str| {
            entries
                .iter()
                .find(|e| e.name == name)
                .unwrap()
                .kind
                .clone()
        };
        assert_eq!(kind("game.elf"), EntryKind::ExportedCode);
        assert_eq!(kind("project.elf"), EntryKind::ExportedCode);
        assert_eq!(kind("hello.elf"), EntryKind::Elf);
        assert_eq!(
            kind_detail(&EntryKind::ExportedCode),
            Some("Exported code for Ghidra")
        );
    }

    #[test]
    fn code_is_offered_only_for_titles_with_code() {
        use citrus_core::test_support::ncch::{NcchSpec, build_ncch_spec, dummy_keys};
        let f = crate::front::testing::fixture();
        let entries = list(f.dir.path());
        let entry = |name: &str| entries.iter().find(|e| e.name == name).unwrap().clone();
        assert!(has_code(&entry("app.cxi")));
        assert!(has_code(&entry("game.cia")));
        assert!(has_code(&entry("project/")));
        std::fs::write(
            f.dir.path().join("data.cfa"),
            build_ncch_spec(&NcchSpec::sample_cfa(), &dummy_keys()),
        )
        .unwrap();
        let entries = list(f.dir.path());
        let cfa = entries.iter().find(|e| e.name == "data.cfa").unwrap();
        assert!(!has_code(cfa));
        let mut dlc = entry("game.cia");
        if let Some(title) = &mut dlc.title {
            title.title_id = Some(0x0004_008C_0008_C400);
        }
        assert!(!has_code(&dlc));
    }
}
