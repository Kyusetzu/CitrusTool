//! A folder's entries, what each one is, and the selection in it.

use std::fs;
use std::path::{Path, PathBuf};

use citrus_core::detect::FileKind;

use crate::ops::{Target, kind_of};

/// What an entry of a listing is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryKind {
    Parent,
    Folder,
    Project,
    Title(FileKind),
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

/// The kind of the regular file at `path`.
pub fn file_kind(path: &Path) -> EntryKind {
    match kind_of(path) {
        Ok(Target::File(kind)) => EntryKind::Title(kind),
        Ok(_) => EntryKind::Other,
        Err(err) => EntryKind::Unreadable(format!("{err:#}")),
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    /// The file name, folders with a trailing '/'.
    pub name: String,
    pub path: PathBuf,
    pub kind: EntryKind,
}

/// The entries of `dir` with every kind detected; see [`list_quick`].
pub fn list(dir: &Path) -> Vec<Entry> {
    let mut entries = list_quick(dir);
    for entry in &mut entries {
        if entry.kind == EntryKind::Pending {
            entry.kind = file_kind(&entry.path);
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
                }),
                Err(err) => files.push(Entry {
                    name,
                    path,
                    kind: EntryKind::Unreadable(err.to_string()),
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
                    });
                }
                // FIFOs and devices are never opened: opening one can block or have side effects
                Ok(meta) if !meta.is_file() => files.push(Entry {
                    name,
                    path,
                    kind: EntryKind::Unreadable("not a regular file".into()),
                }),
                Ok(_) => files.push(Entry {
                    name,
                    path,
                    kind: EntryKind::Pending,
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
    pub fn new(dir: PathBuf) -> Listing {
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
            if entry.kind != EntryKind::Pending {
                continue;
            }
            if left == 0 || started.elapsed() >= time {
                return true;
            }
            entry.kind = file_kind(&entry.path);
            left -= 1;
        }
        false
    }

    /// Whether some entries are not detected yet.
    pub fn has_pending(&self) -> bool {
        self.entries.iter().any(|e| e.kind == EntryKind::Pending)
    }

    /// Detects the selected entry now, if it is pending (before an action needs its kind).
    pub fn resolve_selected(&mut self) {
        // no let-chain: this crate keeps the workspace's Rust 1.85
        if let Some(entry) = self.entries.get_mut(self.selected) {
            if entry.kind == EntryKind::Pending {
                entry.kind = file_kind(&entry.path);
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
            EntryKind::Title(_) | EntryKind::Other | EntryKind::Pending => {}
        }
        Ok(())
    }

    /// The actions that fit the selection, for the footer.
    pub fn actions(&self) -> &'static str {
        match self.selected().map(|e| &e.kind) {
            Some(EntryKind::Title(_)) => "i info  v verify  x extract",
            Some(EntryKind::Project) => "Enter open  i info  b build",
            Some(EntryKind::Folder | EntryKind::Parent) => "Enter open",
            _ => "",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::front::testing::fixture;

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
    fn listing_moves_opens_and_names_actions() {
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
        assert_eq!(listing.actions(), "i info  v verify  x extract");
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
        assert_eq!(pending(&listing), 300);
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
}
