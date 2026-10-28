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
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};

use crate::text::move_in;

/// What the app does after a key on the Files screen.
pub enum Reply {
    Stay,
    /// Back to the browser.
    Close,
    /// Open this project-relative text file in the Text screen.
    OpenText(String),
    /// Open this project-relative texture file in the Textures screen.
    OpenTextures(String),
}

struct Row {
    path: String,
    word: Option<String>,
    describe: Option<String>,
    state: FileState,
    category: Option<Category>,
    /// Editable as text: the word shows as the blue tag.
    editable: bool,
    /// Editable as textures: the word shows as the texture tag.
    texture: bool,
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
        let texture_files: std::collections::BTreeSet<String> =
            citrustool_texture::project::TextureProject::open(project)
                .map(|t| t.files().into_iter().map(|f| f.path).collect())
                .unwrap_or_default();
        let classes = text_classes(project);
        let editable: std::collections::HashSet<String> = citrustool::front::text::open(project)
            .map(|text| {
                text.files()
                    .into_iter()
                    .filter(|entry| entry.editable())
                    .map(|entry| entry.path)
                    .collect()
            })
            .unwrap_or_default();
        let rows: Vec<Row> = flatten(&tree)
            .into_iter()
            .map(|node| Row {
                path: node.path.clone(),
                word: word(node, &classes),
                describe: node.kind.as_ref().map(|k| k.describe()),
                state: node.state,
                category: node.kind.as_ref().map(|k| k.category),
                editable: editable.contains(&node.path),
                texture: texture_files.contains(&node.path),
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
            KeyCode::Enter => match self.visible().get(self.cursor) {
                Some(row) if row.texture => return Reply::OpenTextures(row.path.clone()),
                Some(row) if row.category == Some(Category::Text) => {
                    return Reply::OpenText(row.path.clone());
                }
                _ => {}
            },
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
        let tag = crate::palette::status().text_tag;
        let height = usize::from(inner.height).max(1);
        let first = self.cursor.saturating_sub(height - 1);
        let lines: Vec<Line> = if visible.is_empty() {
            vec!["  nothing to show".into()]
        } else {
            visible
                .iter()
                .enumerate()
                .skip(first)
                .take(height)
                .map(|(i, r)| {
                    let mut facts: Vec<&str> = r.describe.iter().map(String::as_str).collect();
                    facts.extend(r.state.word());
                    let word = r.word.as_deref().unwrap_or("-");
                    let rest = format!(
                        "{} {}  {}",
                        " ".repeat(12usize.saturating_sub(word.chars().count())),
                        r.path,
                        facts.join(", ")
                    );
                    let word = if r.texture {
                        Span::styled(word.to_string(), crate::palette::status().texture_tag)
                    } else if r.editable {
                        Span::styled(word.to_string(), tag)
                    } else {
                        Span::raw(word.to_string())
                    };
                    let line = Line::from(vec![
                        Span::raw(if i == self.cursor { "> " } else { "  " }),
                        word,
                        Span::raw(rest.trim_end().to_string()),
                    ]);
                    if i == self.cursor {
                        line.style(Style::new().add_modifier(Modifier::BOLD))
                    } else {
                        line
                    }
                })
                .collect()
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

    /// The style of the first cell of `word` on the row holding `path`.
    fn word_style(app: &App, path: &str, word: &str) -> ratatui::style::Style {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        for y in 0..30 {
            let line: String = (0..100).map(|x| buffer[(x, y)].symbol()).collect();
            if line.contains(path) {
                let x = line.find(word).unwrap() as u16;
                return buffer[(x, y)].style();
            }
        }
        panic!("no row for {path}");
    }

    #[test]
    fn editable_text_files_carry_the_blue_tag() {
        let (_f, app) = opened();
        let tag = crate::palette::status().text_tag;
        let talk = word_style(&app, "NPC_Test.umsbt", "Dialogue");
        assert_eq!((talk.fg, talk.bg), (tag.fg, tag.bg));
        let plain = word_style(&app, "exheader.bin", "System");
        assert_ne!(plain.bg, tag.bg);
        // the marker file is text the profile shows but does not edit
        let marker = word_style(&app, "CTR_GardenPlus.msbp", "Message project");
        assert_ne!(marker.bg, tag.bg);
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
    fn enter_on_a_texture_file_opens_its_textures() {
        let f = crate::browser::tests::fixture();
        let model = f.dir.path().join("project/0000/romfs/Model/tree.bcres");
        std::fs::create_dir_all(model.parent().unwrap()).unwrap();
        std::fs::write(
            &model,
            citrustool_texture::testing::cgfx_bytes(
                &[("bark", 8, 8, citrustool_texture::pica::Format::L8, 1)],
                &[],
            ),
        )
        .unwrap();
        let mut app = App::new(f.dir.path().into(), Some(f.keys.clone()));
        while app.browser.selected().unwrap().name != "project/" {
            app.handle(key(KeyCode::Down));
        }
        app.handle(key(KeyCode::Enter));
        // a CGFX of textures alone is of the kind Texture; f cycles the kinds to it
        for _ in 0..20 {
            if screen(&app, 100, 30).contains("> Texture") {
                break;
            }
            app.handle(key(KeyCode::Char('f')));
        }
        assert!(screen(&app, 100, 30).contains("> Texture"));
        app.handle(key(KeyCode::Enter));
        assert!(matches!(app.screen, Screen::Textures(_)));
        assert!(screen(&app, 100, 30).contains("bark"));
        app.handle(key(KeyCode::Esc));
        app.handle(key(KeyCode::Esc));
        assert!(matches!(app.screen, Screen::Files(_)));
    }

    #[test]
    fn right_enters_the_project_folder() {
        let (f, mut app) = opened();
        app.handle(key(KeyCode::Esc));
        app.handle(key(KeyCode::Right));
        assert_eq!(app.browser.dir, f.dir.path().join("project"));
    }
}
