//! The file browser: a folder's entries, what each one is, and the selection.

use std::fs;
use std::path::{Path, PathBuf};

use citrus_core::detect::FileKind;
use citrustool::ops::{Target, kind_of};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, List, ListItem, ListState, Paragraph};

/// What an entry of the browser is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryKind {
    Parent,
    Folder,
    Project,
    Title(FileKind),
    Other,
    /// Cannot be read or opened; the reason.
    Unreadable(String),
    /// A regular file whose kind is not detected yet (see [`Browser::detect_pending`]).
    Pending,
}

/// How many files a listing detects at once; the rest follow in the background, so a huge folder
/// does not stop the UI.
pub const DETECT_AT_ONCE: usize = 256;
/// How many pending files one UI tick detects.
pub const DETECT_PER_TICK: usize = 64;

/// The kind of the regular file at `path`.
fn file_kind(path: &Path) -> EntryKind {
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
pub struct Browser {
    pub dir: PathBuf,
    pub entries: Vec<Entry>,
    pub selected: usize,
}

impl Browser {
    pub fn new(dir: PathBuf) -> Browser {
        let mut browser = Browser {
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
        self.resolve_selected();
        let mut left = budget;
        for entry in &mut self.entries {
            if left == 0 {
                return true;
            }
            if entry.kind == EntryKind::Pending {
                entry.kind = file_kind(&entry.path);
                left -= 1;
            }
        }
        false
    }

    /// Whether some entries are not detected yet.
    pub fn has_pending(&self) -> bool {
        self.entries.iter().any(|e| e.kind == EntryKind::Pending)
    }

    /// Detects the selected entry now, if it is pending (before an action needs its kind).
    pub fn resolve_selected(&mut self) {
        if let Some(entry) = self.entries.get_mut(self.selected)
            && entry.kind == EntryKind::Pending
        {
            entry.kind = file_kind(&entry.path);
        }
    }

    /// Lists the folder again, keeping the selection on the entry named `name` if it is there.
    pub fn refresh_at(&mut self, name: Option<&str>) {
        self.entries = list_quick(&self.dir);
        self.selected = name
            .and_then(|name| self.entries.iter().position(|e| e.name == name))
            .unwrap_or(0)
            .min(self.entries.len().saturating_sub(1));
        self.detect_pending(DETECT_AT_ONCE);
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

    pub fn draw(&self, frame: &mut Frame, area: Rect) {
        let [list_area, footer] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(area);
        let items: Vec<ListItem> = self
            .entries
            .iter()
            .map(|entry| {
                ListItem::new(Line::from(format!(
                    "{:<9} {}",
                    label(&entry.kind),
                    entry.name
                )))
            })
            .collect();
        let mut state = ListState::default().with_selected(Some(self.selected));
        frame.render_stateful_widget(
            List::new(items)
                .block(Block::bordered().title(format!(" {} ", self.dir.display())))
                .highlight_style(Style::new().add_modifier(Modifier::REVERSED)),
            list_area,
            &mut state,
        );
        frame.render_widget(Paragraph::new(self.actions()), footer);
    }
}

/// The kind column.
fn label(kind: &EntryKind) -> String {
    match kind {
        EntryKind::Parent | EntryKind::Folder | EntryKind::Other => String::new(),
        EntryKind::Project => "project".into(),
        EntryKind::Title(FileKind::Ncsd) => "CCI".into(),
        EntryKind::Title(FileKind::Ncch) => "NCCH".into(),
        EntryKind::Title(kind) => kind.to_string(),
        EntryKind::Unreadable(_) => "(error)".into(),
        EntryKind::Pending => "…".into(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::app::App;
    use crate::app::tests::{key, screen};
    use citrus_core::keys::{KeyFileFormat, write_key_file};
    use citrus_core::output::Cancel;
    use citrus_core::test_support::cia::{CiaSpec, build_cia};
    use citrus_core::test_support::ncch::{NcchSpec, build_ncch_spec, dummy_keys};
    use ratatui::crossterm::event::KeyCode;

    /// A folder with a sample CIA, a CXI, a project extracted from the CIA, a text file, a
    /// subfolder and a key file in `keys/`.
    pub(crate) struct Fixture {
        pub dir: tempfile::TempDir,
        pub keys: PathBuf,
    }

    pub(crate) fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let keys = dummy_keys();
        let root = dir.path();
        std::fs::write(
            root.join("game.cia"),
            build_cia(&CiaSpec::sample_with_romfs(&keys, false), &keys),
        )
        .unwrap();
        std::fs::write(
            root.join("app.cxi"),
            build_ncch_spec(&NcchSpec::sample_cxi_with_romfs(false), &keys),
        )
        .unwrap();
        std::fs::write(root.join("notes.txt"), b"hello").unwrap();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::create_dir(root.join("keys")).unwrap();
        let key_file = root.join("keys/keys.txt");
        std::fs::write(&key_file, write_key_file(&keys, KeyFileFormat::Azahar)).unwrap();
        citrustool::ops::extract(
            &root.join("game.cia"),
            &root.join("project"),
            Some(&key_file),
            false,
            &Cancel::default(),
        )
        .unwrap();
        Fixture {
            dir,
            keys: key_file,
        }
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
        let entries = list(f.dir.path());
        assert_eq!(
            names_and_kinds(&entries),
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
    fn navigation_moves_and_opens() {
        let f = fixture();
        let mut app = App::new(f.dir.path().into(), Some(f.keys.clone()));
        assert_eq!(app.browser.selected().unwrap().name, "..");
        app.handle(key(KeyCode::Down));
        assert_eq!(app.browser.selected().unwrap().name, "keys/");
        app.handle(key(KeyCode::End));
        assert_eq!(app.browser.selected().unwrap().name, "notes.txt");
        app.handle(key(KeyCode::Home));
        app.handle(key(KeyCode::Down));
        app.handle(key(KeyCode::Down));
        app.handle(key(KeyCode::Down));
        app.handle(key(KeyCode::Enter));
        assert_eq!(app.browser.dir, f.dir.path().join("sub"));
        app.handle(key(KeyCode::Enter));
        assert_eq!(app.browser.dir, f.dir.path());
        assert_eq!(app.browser.selected().unwrap().name, "sub/");
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_and_odd_entries_are_listed_safely() {
        use std::os::unix::fs::PermissionsExt;
        let f = fixture();
        let locked = f.dir.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        std::os::unix::fs::symlink(f.dir.path().join("missing"), f.dir.path().join("dangling"))
            .unwrap();
        let entries = list(f.dir.path());
        let kind = |name: &str| {
            entries
                .iter()
                .find(|e| e.name == name)
                .map(|e| e.kind.clone())
        };
        assert!(matches!(kind("locked/"), Some(EntryKind::Unreadable(_))));
        assert_eq!(
            kind("dangling"),
            Some(EntryKind::Unreadable("broken link".into()))
        );
        let mut app = App::new(f.dir.path().into(), None);
        while app.browser.selected().unwrap().name != "locked/" {
            app.handle(key(KeyCode::Down));
        }
        app.handle(key(KeyCode::Enter));
        assert_eq!(app.browser.dir, f.dir.path());
        assert!(matches!(app.status, Some(crate::app::Status::Error(_))));
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn footer_names_the_actions_for_the_selection() {
        let f = fixture();
        let mut app = App::new(f.dir.path().into(), Some(f.keys.clone()));
        while app.browser.selected().unwrap().name != "game.cia" {
            app.handle(key(KeyCode::Down));
        }
        let text = screen(&app, 100, 20);
        for action in ["i info", "v verify", "x extract"] {
            assert!(text.contains(action), "{action}\n{text}");
        }
        app.handle(key(KeyCode::Home));
        while app.browser.selected().unwrap().name != "project/" {
            app.handle(key(KeyCode::Down));
        }
        let text = screen(&app, 100, 20);
        assert!(text.contains("b build"), "{text}");
        assert!(text.contains("project/"), "{text}");
        assert!(text.contains("CIA"), "{text}");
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
        assert!(matches!(
            citrustool::ops::kind_of(&fifo).unwrap(),
            citrustool::ops::Target::Other
        ));
    }

    #[test]
    fn large_folders_are_detected_lazily() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..(DETECT_AT_ONCE + 300) {
            std::fs::write(dir.path().join(format!("f{i:04}.bin")), b"x").unwrap();
        }
        let mut app = App::new(dir.path().into(), None);
        let pending = |app: &App| {
            app.browser
                .entries
                .iter()
                .filter(|e| e.kind == EntryKind::Pending)
                .count()
        };
        assert_eq!(pending(&app), 300);
        app.handle(key(KeyCode::End));
        app.browser.resolve_selected();
        assert_eq!(app.browser.selected().unwrap().kind, EntryKind::Other);
        while pending(&app) > 0 {
            app.tick();
        }
        assert!(
            app.browser
                .entries
                .iter()
                .skip(1)
                .all(|e| e.kind == EntryKind::Other)
        );
    }
}
