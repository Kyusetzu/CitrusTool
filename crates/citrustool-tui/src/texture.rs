//! The Textures screen: a project's texture files, a file's textures with their facts, and the
//! PNG folder export and import (a dry run first, `a` applies).

use std::path::{Path, PathBuf};

use citrus_core::output::Cancel;
use citrustool::front::text::count;
use citrustool::front::texture::{export_summary, holder_word, import_summary};
use citrustool::ops::Outcome;
use citrustool_texture::folder::{self, Filter};
use citrustool_texture::project::{TextureEntry, TextureFile, TextureProject};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Block, Paragraph};

use crate::app::Status;
use crate::dialog::TextField;
use crate::text::{list, move_in};

/// A job for the app to run in the background.
pub type Job = Box<dyn FnOnce(&Cancel) -> anyhow::Result<Outcome> + Send>;

/// What the app does after a key on the Textures screen.
pub enum Reply {
    Stay,
    Status(Status),
    /// Back to where the screen came from.
    Close,
    /// Run this in the background and show its report.
    Start(String, Job),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    Files,
    Textures,
    /// A dry run's report, waiting for `a`.
    Import,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Input {
    /// Export everything (or, with a file open, that file) to a folder.
    Export,
    Import,
}

pub struct TextureScreen {
    pub project: PathBuf,
    textures: TextureProject,
    files: Vec<TextureFile>,
    level: Level,
    file: usize,
    entries: Vec<TextureEntry>,
    cursor: usize,
    input: Option<(Input, TextField)>,
    /// The checked folder and the dry run's lines.
    import: Option<(PathBuf, Vec<String>)>,
}

/// The folder next to the project an export suggests: "<project> textures".
fn suggested(project: &Path) -> String {
    let name = project
        .file_name()
        .map_or_else(|| "project".into(), |n| n.to_string_lossy().into_owned());
    project
        .parent()
        .unwrap_or(project)
        .join(format!("{name} textures"))
        .display()
        .to_string()
}

impl TextureScreen {
    pub fn open(project: &Path) -> Result<TextureScreen, String> {
        let textures = TextureProject::open(project).map_err(|e| e.to_string())?;
        Ok(TextureScreen {
            project: project.to_path_buf(),
            files: textures.files(),
            textures,
            level: Level::Files,
            file: 0,
            entries: Vec::new(),
            cursor: 0,
            input: None,
            import: None,
        })
    }

    /// The screen with the file at `path` open, as the Files screen opens it.
    pub fn open_at(project: &Path, path: &str) -> Result<TextureScreen, String> {
        let mut screen = TextureScreen::open(project)?;
        screen.file = screen
            .files
            .iter()
            .position(|f| f.path == path)
            .ok_or_else(|| format!("{path} holds no textures"))?;
        screen.open_file()?;
        Ok(screen)
    }

    fn open_file(&mut self) -> Result<(), String> {
        let file = self.files.get(self.file).ok_or("no texture file")?;
        self.entries = self
            .textures
            .entries(&file.path)
            .map_err(|e| e.to_string())?;
        self.cursor = 0;
        self.level = Level::Textures;
        Ok(())
    }

    pub fn handle(&mut self, key: KeyEvent) -> Reply {
        if let Some((input, field)) = &mut self.input {
            let input = *input;
            match key.code {
                KeyCode::Esc => self.input = None,
                KeyCode::Enter => {
                    let value = field.value();
                    self.input = None;
                    return self.run(input, value.trim());
                }
                KeyCode::Backspace => field.backspace(),
                KeyCode::Left => field.left(),
                KeyCode::Right => field.right(),
                KeyCode::Home => field.home(),
                KeyCode::End => field.end(),
                KeyCode::Char(c) => field.insert(c),
                _ => {}
            }
            return Reply::Stay;
        }
        match (self.level, key.code) {
            (Level::Files, KeyCode::Esc) => return Reply::Close,
            (Level::Textures | Level::Import, KeyCode::Esc) => self.level = Level::Files,
            (Level::Files, KeyCode::Enter) => {
                if let Err(err) = self.open_file() {
                    return Reply::Status(Status::Error(err));
                }
            }
            (Level::Files | Level::Textures, KeyCode::Char('x')) => {
                self.input = Some((Input::Export, TextField::new(&suggested(&self.project))));
            }
            (Level::Files, KeyCode::Char('r')) => {
                let Some(path) = self.files.get(self.file).map(|f| f.path.clone()) else {
                    return Reply::Stay;
                };
                let reply = match self.textures.restore(&path) {
                    Ok(true) => Status::Info(format!("restored {path} as unpacked")),
                    Ok(false) => Status::Info(format!("{path} is as unpacked already")),
                    Err(err) => Status::Error(err.to_string()),
                };
                self.files = self.textures.files();
                return Reply::Status(reply);
            }
            (Level::Files, KeyCode::Char('i')) => {
                self.input = Some((Input::Import, TextField::new(&suggested(&self.project))));
            }
            (Level::Import, KeyCode::Char('a')) => {
                if let Some((folder_path, _)) = self.import.take() {
                    self.level = Level::Files;
                    let project = self.project.clone();
                    return Reply::Start(
                        "import the textures".into(),
                        Box::new(move |cancel| {
                            let textures = TextureProject::open(&project)?;
                            let report = folder::import(&textures, &folder_path, true, cancel)?;
                            Ok(Outcome {
                                text: import_summary(&report, true),
                                ..Outcome::default()
                            })
                        }),
                    );
                }
            }
            (Level::Files, code) => move_in(&mut self.file, self.files.len(), code),
            (Level::Textures, code) => move_in(&mut self.cursor, self.entries.len(), code),
            _ => {}
        }
        Reply::Stay
    }

    fn run(&mut self, input: Input, value: &str) -> Reply {
        if value.is_empty() {
            return Reply::Stay;
        }
        let out = PathBuf::from(value);
        match input {
            Input::Export => {
                if out.exists() && std::fs::read_dir(&out).is_ok_and(|mut d| d.next().is_some()) {
                    return Reply::Status(Status::Error(format!(
                        "{} is not empty: choose a new folder",
                        out.display()
                    )));
                }
                let prefix = (self.level == Level::Textures)
                    .then(|| self.files.get(self.file).map(|f| f.path.clone()))
                    .flatten();
                let project = self.project.clone();
                Reply::Start(
                    "export the textures".into(),
                    Box::new(move |cancel| {
                        let textures = TextureProject::open(&project)?;
                        let filter = Filter {
                            prefix,
                            only_changed: false,
                            romfs: None,
                        };
                        let report = folder::export(&textures, &filter, &out, cancel)?;
                        Ok(Outcome {
                            text: export_summary(&report, &out),
                            ..Outcome::default()
                        })
                    }),
                )
            }
            Input::Import => {
                match folder::import(&self.textures, &out, false, &Cancel::default()) {
                    Ok(report) => {
                        let mut lines: Vec<String> = import_summary(&report, false)
                            .lines()
                            .map(|l| l.replace("(--apply writes)", "(a writes them)"))
                            .collect();
                        if report.changes.is_empty() {
                            lines.push("nothing to write".into());
                        }
                        self.import =
                            (!report.changes.is_empty()).then(|| (out.clone(), lines.clone()));
                        if self.import.is_none() {
                            return Reply::Status(Status::Info(lines.join(" · ")));
                        }
                        self.level = Level::Import;
                        Reply::Stay
                    }
                    Err(err) => Reply::Status(Status::Error(err.to_string())),
                }
            }
        }
    }

    pub fn draw(&self, frame: &mut Frame, area: Rect) {
        let name = self
            .project
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let title = match self.level {
            Level::Files => format!(
                " textures · {name} ({}) ",
                count(self.files.len(), "file", "files")
            ),
            Level::Textures => {
                let file = self.files.get(self.file).map_or("", |f| f.path.as_str());
                let short = file.rsplit('/').next().unwrap_or(file);
                format!(
                    " textures · {short} ({}) ",
                    count(self.entries.len(), "texture", "textures")
                )
            }
            Level::Import => " textures · import (dry run) ".into(),
        };
        let block = Block::bordered().title(title);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let [body, input] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner);
        let height = usize::from(body.height);
        let lines: Vec<Line> = match self.level {
            Level::Files => list(
                self.files
                    .iter()
                    .map(|f| {
                        let changed = if f.changed { ", changed" } else { "" };
                        format!("{:<15} {}{changed}", holder_word(f.holder), f.path)
                    })
                    .collect(),
                self.file,
                height,
            ),
            Level::Textures => list(
                self.entries
                    .iter()
                    .map(|e| {
                        format!(
                            "{:<28} {}",
                            e.inner.as_deref().unwrap_or(&e.name),
                            e.facts()
                        )
                    })
                    .collect(),
                self.cursor,
                height,
            ),
            Level::Import => self
                .import
                .as_ref()
                .map(|(_, lines)| lines.iter().map(|l| Line::from(l.clone())).collect())
                .unwrap_or_default(),
        };
        frame.render_widget(Paragraph::new(lines), body);
        if let Some((what, field)) = &self.input {
            let label = match what {
                Input::Export => "export to: ",
                Input::Import => "import from: ",
            };
            let width = usize::from(input.width).saturating_sub(label.len());
            frame.render_widget(
                Paragraph::new(format!("{label}{}", field.shown(width))),
                input,
            );
        }
    }

    pub fn footer(&self) -> String {
        if let Some((input, _)) = &self.input {
            return match input {
                Input::Export => "Enter export  Esc cancel".into(),
                Input::Import => "Enter check the folder  Esc cancel".into(),
            };
        }
        match self.level {
            Level::Files => "Enter open  x export  i import  r restore  Esc back".into(),
            Level::Textures => "x export this file  Up/Down move  Esc back".into(),
            Level::Import => "a apply  Esc back".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::KeyCode;

    use crate::app::tests::{key, screen};
    use crate::app::{App, Screen};
    use citrustool_texture::pica::Format;
    use citrustool_texture::testing::{cgfx_bytes, clim_bytes, darc_bytes};

    const MODEL: &str = "0000/romfs/Model/tree.bcres";

    /// The fixture's project with a model file and a layout archive, `g` pressed on it.
    fn opened() -> (citrustool::front::testing::Fixture, App) {
        let f = crate::browser::tests::fixture();
        let project = f.dir.path().join("project");
        for (rel, bytes) in [
            (
                MODEL,
                cgfx_bytes(&[("bark", 16, 8, Format::Rgb565, 1)], &[]),
            ),
            (
                "0000/romfs/Layout/menu.arc",
                darc_bytes(&[("timg/button.bclim", clim_bytes(8, 8, Format::Rgba4))]),
            ),
        ] {
            let path = project.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        let mut app = App::new(f.dir.path().into(), Some(f.keys.clone()));
        while app.browser.selected().unwrap().name != "project/" {
            app.handle(key(KeyCode::Down));
        }
        app.handle(key(KeyCode::Char('g')));
        (f, app)
    }

    fn typed(app: &mut App, text: &str) {
        for c in text.chars() {
            app.handle(key(KeyCode::Char(c)));
        }
    }

    #[test]
    fn g_lists_the_texture_files_and_enter_their_textures() {
        let (_f, mut app) = opened();
        assert!(matches!(app.screen, Screen::Textures(_)));
        let text = screen(&app, 100, 24);
        assert!(
            text.contains("Layout images   0000/romfs/Layout/menu.arc"),
            "{text}"
        );
        assert!(
            text.contains("Model textures  0000/romfs/Model/tree.bcres"),
            "{text}"
        );
        app.handle(key(KeyCode::Down));
        app.handle(key(KeyCode::Enter));
        let text = screen(&app, 100, 24);
        assert!(text.contains("bark"), "{text}");
        assert!(text.contains("16×8 · RGB565"), "{text}");
        app.handle(key(KeyCode::Esc));
        app.handle(key(KeyCode::Esc));
        assert!(matches!(app.screen, Screen::Browser));
    }

    #[test]
    fn r_restores_a_changed_file() {
        let (f, mut app) = opened();
        let project = f.dir.path().join("project");
        let textures = citrustool_texture::project::TextureProject::open(&project).unwrap();
        let before = std::fs::read(project.join(MODEL)).unwrap();
        let (entry, mut image) = textures.images(MODEL).unwrap().remove(0);
        image
            .pixels
            .iter_mut()
            .for_each(|p| *p = [255, 255, 255, 255]);
        textures.replace(MODEL, &[(entry, image)]).unwrap();
        app.handle(key(KeyCode::Esc));
        app.handle(key(KeyCode::Char('g')));
        assert!(screen(&app, 100, 24).contains("tree.bcres, changed"));
        app.handle(key(KeyCode::Down));
        app.handle(key(KeyCode::Char('r')));
        assert_eq!(std::fs::read(project.join(MODEL)).unwrap(), before);
        assert!(!screen(&app, 100, 24).contains("tree.bcres, changed"));
    }

    #[test]
    fn export_then_import_dry_run_then_apply() {
        let (f, mut app) = opened();
        let out = f.dir.path().join("pngs");
        app.handle(key(KeyCode::Char('x')));
        // the field suggests a folder; replace it
        for _ in 0..200 {
            app.handle(key(KeyCode::Backspace));
        }
        typed(&mut app, &out.display().to_string());
        app.handle(key(KeyCode::Enter));
        crate::app::tests::wait_until_done(&mut app);
        let text = screen(&app, 100, 24);
        assert!(text.contains("exported 2 textures of 2 files"), "{text}");
        // edit one PNG
        let png = out.join("0000/romfs/Model/tree.bcres/bark.png");
        let mut image = citrustool_texture::folder::read_png(&png).unwrap();
        image
            .pixels
            .iter_mut()
            .for_each(|p| *p = [255, 255, 255, 255]);
        citrustool_texture::folder::write_png(&png, &image).unwrap();
        app.handle(key(KeyCode::Esc));
        app.handle(key(KeyCode::Char('g')));
        app.handle(key(KeyCode::Char('i')));
        for _ in 0..200 {
            app.handle(key(KeyCode::Backspace));
        }
        typed(&mut app, &out.display().to_string());
        app.handle(key(KeyCode::Enter));
        let text = screen(&app, 100, 24);
        assert!(text.contains("1 texture change"), "{text}");
        assert!(text.contains("a writes them"), "{text}");
        let before = std::fs::read(f.dir.path().join("project").join(MODEL)).unwrap();
        app.handle(key(KeyCode::Char('a')));
        crate::app::tests::wait_until_done(&mut app);
        assert!(screen(&app, 100, 24).contains("wrote 1 file"));
        assert_ne!(
            std::fs::read(f.dir.path().join("project").join(MODEL)).unwrap(),
            before
        );
    }
}
