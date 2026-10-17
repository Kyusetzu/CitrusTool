//! The file browser: the shared listing (`citrustool::front::listing`) and how the TUI draws it.

use citrus_core::detect::FileKind;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, List, ListItem, ListState, Paragraph};

pub use citrustool::front::listing::{
    DETECT_AT_ONCE, DETECT_PER_TICK, Entry, EntryKind, Listing, list, list_quick,
};

/// The TUI's browser is the shared listing.
pub type Browser = Listing;

/// Drawing a listing in the terminal.
pub trait Draw {
    fn draw(&self, frame: &mut Frame, area: Rect);
}

impl Draw for Listing {
    fn draw(&self, frame: &mut Frame, area: Rect) {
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
    use std::path::PathBuf;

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
