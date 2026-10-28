//! The Files screen: a project's files with what each one is (text, model, texture, …), filtered
//! by kind; a text file opens in the Text screen.

use std::path::{Path, PathBuf};

use citrus_core::output::Cancel;
use citrus_core::project::LoadedProject;
use citrustool::front::files::{FileState, file_tree, flatten, text_classes, word};
use citrustool::front::kinds::Category;
use citrustool::front::text::count;
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::widgets::{Block, Paragraph};

use crate::text::{list, move_in};

/// What the app does after a key on the Files screen.
pub enum Reply {
    Stay,
    /// Back to the browser.
    Close,
    /// Open this project-relative text file in the Text screen.
    OpenText(String),
}

struct Row {
    path: String,
    word: Option<String>,
    describe: Option<String>,
    state: FileState,
    category: Option<Category>,
}

pub struct FilesScreen {
    pub project: PathBuf,
    rows: Vec<Row>,
    categories: Vec<Category>,
    show: Option<Category>,
    only_changes: bool,
    cursor: usize,
}

impl FilesScreen {
    pub fn open(project: &Path) -> Result<FilesScreen, String> {
        let loaded =
            LoadedProject::load(project, &Cancel::default()).map_err(|e| format!("{e:#}"))?;
        let tree = file_tree(&loaded);
        let classes = text_classes(project);
        let rows: Vec<Row> = flatten(&tree)
            .into_iter()
            .map(|node| Row {
                path: node.path.clone(),
                word: word(node, &classes),
                describe: node.kind.as_ref().map(|k| k.describe()),
                state: node.state,
                category: node.kind.as_ref().map(|k| k.category),
            })
            .collect();
        let present: std::collections::BTreeSet<Category> =
            rows.iter().filter_map(|r| r.category).collect();
        Ok(FilesScreen {
            project: project.to_path_buf(),
            rows,
            categories: present.into_iter().collect(),
            show: None,
            only_changes: false,
            cursor: 0,
        })
    }

    fn visible(&self) -> Vec<&Row> {
        self.rows
            .iter()
            .filter(|r| self.show.is_none_or(|show| r.category == Some(show)))
            .filter(|r| !self.only_changes || r.state != FileState::Unchanged)
            .collect()
    }

    /// The next filter: all files, then each category present, then all again.
    fn next_filter(&mut self) {
        self.show = match self.show {
            None => self.categories.first().copied(),
            Some(show) => {
                let at = self.categories.iter().position(|&c| c == show);
                at.and_then(|at| self.categories.get(at + 1)).copied()
            }
        };
        self.cursor = 0;
    }

    pub fn handle(&mut self, key: KeyEvent) -> Reply {
        let len = self.visible().len();
        match key.code {
            KeyCode::Esc => return Reply::Close,
            KeyCode::Char('f') => self.next_filter(),
            KeyCode::Char('c') => {
                self.only_changes = !self.only_changes;
                self.cursor = 0;
            }
            KeyCode::Enter => {
                if let Some(row) = self.visible().get(self.cursor)
                    && row.category == Some(Category::Text)
                {
                    return Reply::OpenText(row.path.clone());
                }
            }
            code => move_in(&mut self.cursor, len, code),
        }
        Reply::Stay
    }

    pub fn draw(&self, frame: &mut Frame, area: Rect) {
        let name = self
            .project
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let filter = match self.show {
            Some(show) => format!("{} files", show.label()),
            None => "all files".to_string(),
        };
        let changes = if self.only_changes { ", changed" } else { "" };
        let visible = self.visible();
        let block = Block::bordered().title(format!(
            " files · {name} · {filter}{changes} ({}) ",
            count(visible.len(), "file", "files")
        ));
        let inner = block.inner(area);
        let rows: Vec<String> = visible
            .iter()
            .map(|r| {
                let mut facts: Vec<&str> = r.describe.iter().map(String::as_str).collect();
                facts.extend(r.state.word());
                format!(
                    "{:<12} {}  {}",
                    r.word.as_deref().unwrap_or("-"),
                    r.path,
                    facts.join(", ")
                )
                .trim_end()
                .to_string()
            })
            .collect();
        let lines = if rows.is_empty() {
            vec!["  nothing to show".into()]
        } else {
            list(rows, self.cursor, usize::from(inner.height))
        };
        frame.render_widget(Paragraph::new(lines).block(block), area);
    }

    pub fn footer(&self) -> String {
        "Enter open text  f filter kind  c only changes  Esc back".into()
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::KeyCode;

    use crate::app::tests::{key, screen};
    use crate::app::{App, Screen};
    use citrustool_text::testing::{msbt_bytes, umsbt_bytes};

    const TALK: &str = "0000/romfs/Script/Talk/NPC_Test.umsbt";

    /// The fixture's project with a dialogue file, Enter pressed on it.
    fn opened() -> (citrustool::front::testing::Fixture, App) {
        let f = crate::browser::tests::fixture();
        let project = f.dir.path().join("project");
        let talk = project.join(TALK);
        std::fs::create_dir_all(talk.parent().unwrap()).unwrap();
        std::fs::write(&talk, umsbt_bytes(&[msbt_bytes(&[("001", "Hello there")])])).unwrap();
        std::fs::write(project.join("0000/romfs/Script/CTR_GardenPlus.msbp"), [0]).unwrap();
        let mut app = App::new(f.dir.path().into(), Some(f.keys.clone()));
        while app.browser.selected().unwrap().name != "project/" {
            app.handle(key(KeyCode::Down));
        }
        app.handle(key(KeyCode::Enter));
        (f, app)
    }

    #[test]
    fn enter_on_a_project_lists_its_files_with_their_kind() {
        let (f, app) = opened();
        assert!(matches!(app.screen, Screen::Files(_)));
        assert_eq!(app.browser.dir, f.dir.path());
        let text = screen(&app, 100, 30);
        assert!(
            text.contains("Dialogue     0000/romfs/Script/Talk/NPC_Test.umsbt  UMSBT, new"),
            "{text}"
        );
        assert!(
            text.contains("System       0000/exheader.bin  NCCH"),
            "{text}"
        );
        assert!(text.contains("all files"), "{text}");
    }

    #[test]
    fn f_cycles_the_kind_filter() {
        let (_f, mut app) = opened();
        // System comes after Text and Code in the order of the kinds
        app.handle(key(KeyCode::Char('f')));
        let text = screen(&app, 100, 30);
        assert!(text.contains("Text files (1 file)"), "{text}");
        assert!(!text.contains("exheader"), "{text}");
        for _ in 0..3 {
            app.handle(key(KeyCode::Char('f')));
        }
        assert!(screen(&app, 100, 30).contains("all files"));
    }

    #[test]
    fn enter_on_a_text_file_opens_it_and_esc_comes_back() {
        let (_f, mut app) = opened();
        app.handle(key(KeyCode::Char('f')));
        app.handle(key(KeyCode::Enter));
        assert!(matches!(app.screen, Screen::Text(_)));
        assert!(screen(&app, 100, 30).contains("Hello there"));
        for _ in 0..3 {
            app.handle(key(KeyCode::Esc));
        }
        assert!(matches!(app.screen, Screen::Files(_)));
        app.handle(key(KeyCode::Esc));
        assert!(matches!(app.screen, Screen::Browser));
    }

    #[test]
    fn right_enters_the_project_folder() {
        let (f, mut app) = opened();
        app.handle(key(KeyCode::Esc));
        app.handle(key(KeyCode::Right));
        assert_eq!(app.browser.dir, f.dir.path().join("project"));
    }
}
