//! The Text screen (CitrusTool-Text): a project's text files by kind, their messages, one
//! message with its fit check, a multi-line editor, search, export and import.

use std::path::{Path, PathBuf};

use citrustool::front::text::{count, fit_problems, save_summary};
use citrustool_text::bcfnt::FontWidths;
use citrustool_text::csv_io::{self, ImportReport, Scope};
use citrustool_text::lms::TextFile;
use citrustool_text::markup;
use citrustool_text::measure::measure;
use citrustool_text::project::{TextEntry, TextProject};
use citrustool_text::search::{self, Hit, Query};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};

use crate::app::Status;
use crate::dialog::TextField;

/// Where the Text screen is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Classes,
    Files,
    Messages,
    Message,
    Hits,
    Import,
}

/// What a line typed at the bottom is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    Filter,
    Search,
    Export,
    Import,
}

/// What a key did, for the app around the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Stay,
    /// Show this in the status line.
    Status(Status),
    /// Open the help.
    Help,
    /// Back to the browser.
    Close,
}

/// The multi-line editor of one message's markup.
#[derive(Debug, Clone)]
pub struct Editor {
    lines: Vec<Vec<char>>,
    row: usize,
    col: usize,
}

impl Editor {
    pub fn new(text: &str) -> Editor {
        let lines: Vec<Vec<char>> = text.split('\n').map(|l| l.chars().collect()).collect();
        let row = lines.len() - 1;
        let col = lines[row].len();
        Editor { lines, row, col }
    }

    pub fn value(&self) -> String {
        self.lines
            .iter()
            .map(|l| l.iter().collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn insert(&mut self, c: char) {
        if c == '\n' {
            let rest = self.lines[self.row].split_off(self.col);
            self.row += 1;
            self.lines.insert(self.row, rest);
            self.col = 0;
        } else if c != '\r' {
            self.lines[self.row].insert(self.col, c);
            self.col += 1;
        }
    }

    pub fn paste(&mut self, text: &str) {
        text.chars().for_each(|c| self.insert(c));
    }

    fn handle(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char(c) => self.insert(c),
            KeyCode::Enter => self.insert('\n'),
            KeyCode::Backspace if self.col > 0 => {
                self.col -= 1;
                self.lines[self.row].remove(self.col);
            }
            KeyCode::Backspace if self.row > 0 => {
                let line = self.lines.remove(self.row);
                self.row -= 1;
                self.col = self.lines[self.row].len();
                self.lines[self.row].extend(line);
            }
            KeyCode::Delete if self.col < self.lines[self.row].len() => {
                self.lines[self.row].remove(self.col);
            }
            KeyCode::Delete if self.row + 1 < self.lines.len() => {
                let next = self.lines.remove(self.row + 1);
                self.lines[self.row].extend(next);
            }
            KeyCode::Left if self.col > 0 => self.col -= 1,
            KeyCode::Left if self.row > 0 => {
                self.row -= 1;
                self.col = self.lines[self.row].len();
            }
            KeyCode::Right if self.col < self.lines[self.row].len() => self.col += 1,
            KeyCode::Right if self.row + 1 < self.lines.len() => {
                self.row += 1;
                self.col = 0;
            }
            KeyCode::Up if self.row > 0 => {
                self.row -= 1;
                self.col = self.col.min(self.lines[self.row].len());
            }
            KeyCode::Down if self.row + 1 < self.lines.len() => {
                self.row += 1;
                self.col = self.col.min(self.lines[self.row].len());
            }
            KeyCode::Home => self.col = 0,
            KeyCode::End => self.col = self.lines[self.row].len(),
            _ => {}
        }
    }

    /// The lines with a cursor mark on the cursor's line.
    fn shown(&self) -> Vec<String> {
        self.lines
            .iter()
            .enumerate()
            .map(|(r, line)| {
                let mut text: String = line.iter().collect();
                if r == self.row {
                    let at = line[..self.col].iter().collect::<String>().len();
                    text.insert(at, '▏');
                }
                text
            })
            .collect()
    }
}

/// The open file.
#[derive(Debug, Clone)]
struct OpenFile {
    path: String,
    file: TextFile,
    original: Option<TextFile>,
    unsaved: bool,
    /// The font its text box is measured with.
    font: Option<FontWidths>,
}

/// One kind of file, with its files.
#[derive(Debug, Clone)]
struct Group {
    id: String,
    label: String,
    editable: bool,
    files: Vec<TextEntry>,
}

/// The Text screen of one project.
pub struct TextScreen {
    pub project: PathBuf,
    text: TextProject,
    groups: Vec<Group>,
    pub level: Level,
    group: usize,
    file: usize,
    /// The position in the visible messages.
    cursor: usize,
    part: usize,
    filter: String,
    input: Option<(Input, TextField)>,
    pub editor: Option<Editor>,
    open: Option<OpenFile>,
    hits: Vec<Hit>,
    hit: usize,
    import: Option<(PathBuf, ImportReport)>,
    /// Leaving a file with unsaved edits waits for w, d or Esc.
    leaving: bool,
    /// The expert view: tags editable, the tag menu, and the panels.
    expert: bool,
    /// The markup the editor started from (the basic view keeps its tags).
    editing_from: String,
    /// The expert editor's tag menu: (label, markup to insert), and the selected row.
    menu: Option<(Vec<(String, String)>, usize)>,
    panel: Panel,
    /// The project's colours, read once for the tag menu.
    colors: Vec<citrustool_text::msbp::NamedColor>,
}

/// The expert view's panel under the message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Panel {
    Preview,
    Languages,
    Info,
}

/// The note when a basic edit would touch a tag.
const PROTECTED: &str = "Tags are protected here: E opens the expert view, where they are editable";

impl TextScreen {
    pub fn open(project: &Path) -> Result<TextScreen, String> {
        let text = citrustool::front::text::open(project).map_err(|e| e.to_string())?;
        let mut screen = TextScreen {
            project: project.to_path_buf(),
            text,
            groups: Vec::new(),
            level: Level::Classes,
            group: 0,
            file: 0,
            cursor: 0,
            part: 0,
            filter: String::new(),
            input: None,
            editor: None,
            open: None,
            hits: Vec::new(),
            hit: 0,
            import: None,
            leaving: false,
            expert: false,
            editing_from: String::new(),
            menu: None,
            panel: Panel::Preview,
            colors: Vec::new(),
        };
        screen.colors = screen.text.colors();
        screen.regroup();
        Ok(screen)
    }

    /// The Text screen with the file at `path` open, as the Files screen opens it.
    pub fn open_at(project: &Path, path: &str) -> Result<TextScreen, String> {
        let mut screen = TextScreen::open(project)?;
        let found = screen.groups.iter().enumerate().find_map(|(g, group)| {
            let f = group.files.iter().position(|e| e.path == path)?;
            Some((g, f, group.files[f].editable()))
        });
        let Some((group, file, editable)) = found else {
            return Err(format!("{path} is not a text file of this project"));
        };
        (screen.group, screen.file) = (group, file);
        screen.level = Level::Files;
        if editable {
            screen.open_file(path)?;
            screen.level = Level::Messages;
        }
        Ok(screen)
    }

    fn regroup(&mut self) {
        let mut groups: Vec<Group> = Vec::new();
        for entry in self.text.files() {
            let (id, label, editable) = match &entry.class {
                Some(c) => (c.id.clone(), c.label.clone(), c.editable),
                None => ("other".into(), "Text file".into(), false),
            };
            match groups.iter_mut().find(|g| g.id == id) {
                Some(group) => group.files.push(entry),
                None => groups.push(Group {
                    id,
                    label,
                    editable,
                    files: vec![entry],
                }),
            }
        }
        // editable kinds first
        groups.sort_by_key(|g| !g.editable);
        self.groups = groups;
        self.group = self.group.min(self.groups.len().saturating_sub(1));
    }

    fn files(&self) -> &[TextEntry] {
        self.groups
            .get(self.group)
            .map_or(&[], |g| g.files.as_slice())
    }

    /// The visible messages of the open file's part: indices that match the filter.
    fn visible(&self) -> Vec<usize> {
        let Some(open) = &self.open else {
            return Vec::new();
        };
        let msbt = &open.file.parts[self.part];
        let needle = self.filter.to_lowercase();
        (0..msbt.messages.len())
            .filter(|&i| {
                needle.is_empty()
                    || msbt.labels[i]
                        .as_deref()
                        .is_some_and(|l| l.to_lowercase().contains(&needle))
                    || markup::print(msbt.messages[i].tokens(), self.text.profile)
                        .to_lowercase()
                        .contains(&needle)
            })
            .collect()
    }

    fn index(&self) -> Option<usize> {
        self.visible().get(self.cursor).copied()
    }

    fn open_file(&mut self, path: &str) -> Result<(), String> {
        let file = self.text.load(path).map_err(|e| e.to_string())?;
        let original = self.text.original(path).ok().flatten();
        let font = self.text.class_of(path).and_then(|c| self.text.font(c));
        self.open = Some(OpenFile {
            path: path.to_string(),
            file,
            original,
            unsaved: false,
            font,
        });
        let parts = self.open.as_ref().map_or(1, |o| o.file.parts.len());
        self.part = self.part.min(parts.saturating_sub(1));
        self.cursor = 0;
        self.filter.clear();
        Ok(())
    }

    fn write(&mut self) -> Reply {
        let Some(open) = self.open.as_mut() else {
            return Reply::Stay;
        };
        match self.text.save(&open.path, &open.file) {
            Ok(report) => {
                let path = open.path.clone();
                let (part, cursor) = (self.part, self.cursor);
                let mut line = format!("saved: {}", save_summary(&report));
                for warning in &report.warnings {
                    line.push_str(&format!("; {warning}"));
                }
                let _ = self.open_file(&path);
                (self.part, self.cursor) = (part, cursor);
                self.regroup();
                Reply::Status(if report.warnings.is_empty() {
                    Status::Info(line)
                } else {
                    Status::Error(line)
                })
            }
            Err(err) => Reply::Status(Status::Error(format!("not saved: {err}"))),
        }
    }

    /// Whether the open file has unsaved edits.
    pub fn has_unsaved(&self) -> bool {
        self.unsaved() || self.editor.is_some()
    }

    fn unsaved(&self) -> bool {
        self.open.as_ref().is_some_and(|o| o.unsaved)
    }

    /// Handles a pasted text: into the editor or the line being typed.
    pub fn paste(&mut self, text: &str) {
        if let Some(editor) = &mut self.editor {
            editor.paste(text);
        } else if let Some((_, field)) = &mut self.input {
            text.chars()
                .filter(|c| !c.is_control())
                .for_each(|c| field.insert(c));
        }
    }

    pub fn handle(&mut self, key: KeyEvent) -> Reply {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if let (Some((items, at)), Some(editor)) = (&mut self.menu, &mut self.editor) {
            match key.code {
                KeyCode::Esc => self.menu = None,
                KeyCode::Enter => {
                    if let Some((_, insert)) = items.get(*at) {
                        editor.paste(insert);
                    }
                    self.menu = None;
                }
                code => move_in(at, items.len(), code),
            }
            return Reply::Stay;
        }
        if let Some(editor) = &mut self.editor {
            match key.code {
                KeyCode::Esc => self.editor = None,
                KeyCode::Char('s') if ctrl => return self.keep_edit(),
                KeyCode::Char('t') if ctrl && self.expert => {
                    self.menu = Some((self.tag_menu(), 0));
                }
                // other Ctrl or Alt keys are shortcuts, not text
                KeyCode::Char(_) if ctrl || key.modifiers.contains(KeyModifiers::ALT) => {}
                _ => editor.handle(key),
            }
            return Reply::Stay;
        }
        if let Some((input, field)) = &mut self.input {
            let input = *input;
            match key.code {
                KeyCode::Esc => {
                    if input == Input::Filter {
                        self.filter.clear();
                        self.cursor = 0;
                    }
                    self.input = None;
                }
                KeyCode::Enter => {
                    let value = field.value();
                    self.input = None;
                    return self.run_input(input, value.trim());
                }
                KeyCode::Char(_) if ctrl || key.modifiers.contains(KeyModifiers::ALT) => {}
                KeyCode::Char(c) => {
                    field.insert(c);
                    if input == Input::Filter {
                        self.filter = field.value();
                        self.cursor = 0;
                    }
                }
                KeyCode::Backspace => {
                    field.backspace();
                    if input == Input::Filter {
                        self.filter = field.value();
                        self.cursor = 0;
                    }
                }
                KeyCode::Left => field.left(),
                KeyCode::Right => field.right(),
                KeyCode::Home => field.home(),
                KeyCode::End => field.end(),
                _ => {}
            }
            return Reply::Stay;
        }
        if self.leaving {
            self.leaving = false;
            return match key.code {
                KeyCode::Char('w') => {
                    let reply = self.write();
                    if !self.unsaved() {
                        self.level = Level::Files;
                    }
                    reply
                }
                KeyCode::Char('d') => {
                    self.open = None;
                    self.level = Level::Files;
                    Reply::Status(Status::Info("the edits were discarded".into()))
                }
                _ => Reply::Stay,
            };
        }
        match key.code {
            KeyCode::Char('?') => return Reply::Help,
            KeyCode::Esc => return self.back(),
            KeyCode::Char('S') => {
                self.input = Some((Input::Search, TextField::new("")));
                return Reply::Stay;
            }
            KeyCode::Char('x') => {
                let name = self
                    .project
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "project".into());
                let default = self
                    .project
                    .parent()
                    .unwrap_or(&self.project)
                    .join(format!("{name}-text.csv"));
                self.input = Some((
                    Input::Export,
                    TextField::new(&default.display().to_string()),
                ));
                return Reply::Stay;
            }
            KeyCode::Char('i') => {
                self.input = Some((Input::Import, TextField::new("")));
                return Reply::Stay;
            }
            _ => {}
        }
        match self.level {
            Level::Classes => {
                let len = self.groups.len();
                match key.code {
                    KeyCode::Enter if !self.files().is_empty() => {
                        self.file = 0;
                        self.level = Level::Files;
                    }
                    code => move_in(&mut self.group, len, code),
                }
            }
            Level::Files => {
                let len = self.files().len();
                match key.code {
                    KeyCode::Enter => {
                        let Some(entry) = self.files().get(self.file).cloned() else {
                            return Reply::Stay;
                        };
                        if !entry.editable() {
                            return Reply::Status(Status::Info(format!(
                                "{} is shown, not edited",
                                entry.romfs
                            )));
                        }
                        if let Err(err) = self.open_file(&entry.path) {
                            return Reply::Status(Status::Error(err));
                        }
                        self.level = Level::Messages;
                    }
                    code => move_in(&mut self.file, len, code),
                }
            }
            Level::Messages | Level::Message => {
                let len = self.visible().len();
                match key.code {
                    KeyCode::Tab => {
                        let parts = self.open.as_ref().map_or(1, |o| o.file.parts.len());
                        self.part = (self.part + 1) % parts;
                        self.cursor = self.cursor.min(self.visible().len().saturating_sub(1));
                    }
                    KeyCode::Char('/') => {
                        self.input = Some((Input::Filter, TextField::new(&self.filter)));
                    }
                    KeyCode::Enter if self.level == Level::Messages && len > 0 => {
                        self.level = Level::Message;
                    }
                    KeyCode::Char('e') if len > 0 => {
                        if let (Some(open), Some(index)) = (&self.open, self.index()) {
                            let tokens = open.file.parts[self.part].messages[index].tokens();
                            self.editing_from = markup::print(tokens, self.text.profile);
                            self.editor = Some(Editor::new(&self.editing_from));
                            self.level = Level::Message;
                        }
                    }
                    KeyCode::Char('E') => {
                        self.expert = !self.expert;
                        return Reply::Status(Status::Info(if self.expert {
                            "expert view: tags editable, Ctrl+T tag menu in the editor, v panels"
                                .into()
                        } else {
                            "basic view: tags are protected".into()
                        }));
                    }
                    KeyCode::Char('v') if self.expert => {
                        self.panel = match self.panel {
                            Panel::Preview => Panel::Languages,
                            Panel::Languages => Panel::Info,
                            Panel::Info => Panel::Preview,
                        };
                        self.level = Level::Message;
                    }
                    KeyCode::Char('w') => return self.write(),
                    KeyCode::Char('r') => return self.restore(),
                    code => move_in(&mut self.cursor, len, code),
                }
            }
            Level::Hits => {
                let len = self.hits.len();
                match key.code {
                    KeyCode::Enter => return self.open_hit(),
                    code => move_in(&mut self.hit, len, code),
                }
            }
            Level::Import => {
                if key.code == KeyCode::Char('a') {
                    return self.apply_import();
                }
            }
        }
        Reply::Stay
    }

    fn back(&mut self) -> Reply {
        self.level = match self.level {
            Level::Classes => return Reply::Close,
            Level::Files => Level::Classes,
            Level::Messages if self.unsaved() => {
                self.leaving = true;
                return Reply::Status(Status::Error(
                    "unsaved edits: w write  d discard  Esc stay".into(),
                ));
            }
            Level::Messages => Level::Files,
            Level::Message => Level::Messages,
            Level::Hits | Level::Import if self.open.is_some() => Level::Messages,
            Level::Hits | Level::Import => Level::Classes,
        };
        Reply::Stay
    }

    fn keep_edit(&mut self) -> Reply {
        let Some(editor) = &self.editor else {
            return Reply::Stay;
        };
        if !self.expert && !markup::protected_edit(&self.editing_from, &editor.value()) {
            return Reply::Status(Status::Error(PROTECTED.into()));
        }
        let tokens = match markup::parse(&editor.value(), self.text.profile) {
            Ok(tokens) => tokens,
            Err(err) => return Reply::Status(Status::Error(err.to_string())),
        };
        let index = self.index();
        if let (Some(open), Some(index)) = (self.open.as_mut(), index) {
            let message = &mut open.file.parts[self.part].messages[index];
            let before = message.tokens().to_vec();
            message.set_tokens(tokens);
            if message.tokens() != before {
                open.unsaved = true;
            }
        }
        self.editor = None;
        Reply::Status(Status::Info("kept; w writes the file".into()))
    }

    fn restore(&mut self) -> Reply {
        if self.unsaved() {
            return Reply::Status(Status::Error(
                "write or discard the edits first (w, or Esc then d)".into(),
            ));
        }
        let (Some(open), Some(index)) = (self.open.clone(), self.index()) else {
            return Reply::Stay;
        };
        match self.text.restore_message(&open.path, self.part, index) {
            Ok(report) => {
                let (part, cursor) = (self.part, self.cursor);
                let _ = self.open_file(&open.path);
                (self.part, self.cursor) = (part, cursor);
                self.regroup();
                Reply::Status(Status::Info(format!("restored: {}", save_summary(&report))))
            }
            Err(err) => Reply::Status(Status::Error(err.to_string())),
        }
    }

    fn run_input(&mut self, input: Input, value: &str) -> Reply {
        match input {
            Input::Filter => Reply::Stay,
            Input::Search if value.is_empty() => Reply::Stay,
            Input::Search => {
                let query = Query {
                    text: value.to_string(),
                    ..Query::default()
                };
                let mut hits = Vec::new();
                let summary = search::search(&self.text, &query, &|| false, &mut |hit| {
                    hits.push(hit);
                });
                self.hits = hits;
                self.hit = 0;
                self.level = Level::Hits;
                Reply::Status(Status::Info(format!(
                    "{} in {}",
                    count(summary.hits, "hit", "hits"),
                    count(summary.files, "file", "files")
                )))
            }
            Input::Export => {
                let scope = Scope::default();
                match csv_io::export(&self.text, &scope, Path::new(value), false) {
                    Ok(report) => Reply::Status(Status::Info(format!(
                        "exported {} to {value}",
                        count(report.rows, "message", "messages")
                    ))),
                    Err(err) => Reply::Status(Status::Error(err.to_string())),
                }
            }
            Input::Import => {
                if self.unsaved() {
                    return Reply::Status(Status::Error(
                        "write or discard the edits before importing".into(),
                    ));
                }
                match csv_io::import(&self.text, Path::new(value), false) {
                    Ok(report) => {
                        let line = format!(
                            "{} change; a applies",
                            count(report.changed.len(), "message", "messages")
                        );
                        self.import = Some((PathBuf::from(value), report));
                        self.level = Level::Import;
                        Reply::Status(Status::Info(line))
                    }
                    Err(err) => Reply::Status(Status::Error(err.to_string())),
                }
            }
        }
    }

    fn apply_import(&mut self) -> Reply {
        let Some((csv, report)) = &self.import else {
            return Reply::Stay;
        };
        if report.changed.is_empty() {
            return Reply::Status(Status::Info("nothing to apply".into()));
        }
        let csv = csv.clone();
        match csv_io::import(&self.text, &csv, true) {
            Ok(report) => {
                let line = format!(
                    "imported: {} written",
                    count(report.written.len(), "file", "files")
                );
                self.import = Some((csv, report));
                if let Some(path) = self.open.as_ref().map(|o| o.path.clone()) {
                    let _ = self.open_file(&path);
                }
                self.regroup();
                Reply::Status(Status::Info(line))
            }
            Err(err) => Reply::Status(Status::Error(err.to_string())),
        }
    }

    fn open_hit(&mut self) -> Reply {
        let Some(hit) = self.hits.get(self.hit).cloned() else {
            return Reply::Stay;
        };
        if self.unsaved() && self.open.as_ref().is_some_and(|o| o.path != hit.path) {
            return Reply::Status(Status::Error(
                "write or discard the edits of the open file first".into(),
            ));
        }
        if self.open.as_ref().is_none_or(|o| o.path != hit.path)
            && let Err(err) = self.open_file(&hit.path)
        {
            return Reply::Status(Status::Error(err));
        }
        self.part = hit.part;
        self.filter.clear();
        self.cursor = self
            .visible()
            .iter()
            .position(|&i| i == hit.index)
            .unwrap_or(0);
        if let Some(g) = self
            .groups
            .iter()
            .position(|g| g.files.iter().any(|f| f.path == hit.path))
        {
            self.group = g;
            self.file = self.groups[g]
                .files
                .iter()
                .position(|f| f.path == hit.path)
                .unwrap_or(0);
        }
        self.level = Level::Message;
        Reply::Stay
    }

    /// The keys of where the screen is.
    pub fn footer(&self) -> String {
        if self.menu.is_some() {
            return "Enter insert  Up/Down choose  Esc close".into();
        }
        if self.editor.is_some() {
            return if self.expert {
                "Ctrl+S keep  Ctrl+T tags  Esc cancel  Enter new line".into()
            } else {
                "Ctrl+S keep  Esc cancel  Enter new line  (tags protected)".into()
            };
        }
        if let Some((input, _)) = &self.input {
            return match input {
                Input::Filter => "type to filter  Enter keep  Esc clear".into(),
                Input::Search => "Enter search the project  Esc cancel".into(),
                Input::Export => "Enter export  Esc cancel".into(),
                Input::Import => "Enter check the CSV  Esc cancel".into(),
            };
        }
        match self.level {
            Level::Classes | Level::Files => {
                "Enter open  S search  x export  i import  Esc back  ? help".into()
            }
            Level::Messages => {
                "Enter show  e edit  E expert  w write  Tab lang  / filter  S search  Esc back"
                    .into()
            }
            Level::Message => {
                "e edit  E expert  v panel  w write  r restore  Tab language  Esc back".into()
            }
            Level::Hits => "Enter open  Up/Down choose  Esc back".into(),
            Level::Import => "a apply  Esc back".into(),
        }
    }

    pub fn draw(&self, frame: &mut Frame, area: Rect) {
        let mut crumbs = vec!["text".to_string()];
        if matches!(self.level, Level::Files | Level::Messages | Level::Message)
            && let Some(group) = self.groups.get(self.group)
        {
            crumbs.push(group.label.clone());
        }
        if let Some(open) = self
            .open
            .as_ref()
            .filter(|_| matches!(self.level, Level::Messages | Level::Message))
        {
            let name = open.path.rsplit('/').next().unwrap_or(&open.path);
            crumbs.push(name.to_string());
            if open.file.parts.len() > 1 {
                crumbs.push(self.text.profile.part_name(self.part));
            }
            if open.unsaved {
                crumbs.push("unsaved".into());
            }
        }
        if self.expert {
            crumbs.push("expert".into());
        }
        let block = Block::bordered().title(format!(" {} ", crumbs.join(" · ")));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let [body, input] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner);
        let height = body.height as usize;
        let lines: Vec<Line> = match self.level {
            Level::Classes => list(
                self.groups
                    .iter()
                    .map(|g| {
                        let files = count(g.files.len(), "file", "files");
                        if g.editable {
                            format!("{} ({files})", g.label)
                        } else {
                            format!("{} ({files}, shown, not edited)", g.label)
                        }
                    })
                    .collect(),
                self.group,
                height,
            ),
            Level::Files => list(
                self.files()
                    .iter()
                    .map(|f| {
                        if f.changed {
                            format!("{} · changed", f.romfs)
                        } else {
                            f.romfs.clone()
                        }
                    })
                    .collect(),
                self.file,
                height,
            ),
            Level::Messages => {
                let rows = self.message_rows();
                if rows.is_empty() {
                    vec![Line::from("no message matches the filter")]
                } else {
                    list(rows, self.cursor, height)
                }
            }
            Level::Message => self.message_lines(),
            Level::Hits => list(
                self.hits
                    .iter()
                    .map(|h| {
                        let name = h.path.rsplit('/').next().unwrap_or(&h.path);
                        format!(
                            "{name} [{}] #{} {}: {}",
                            self.text.profile.part_name(h.part),
                            h.index,
                            h.label.as_deref().unwrap_or("-"),
                            h.line
                        )
                    })
                    .collect(),
                self.hit,
                height,
            ),
            Level::Import => self.import_lines(),
        };
        frame.render_widget(Paragraph::new(lines), body);
        let typed = match &self.input {
            Some((what, field)) => {
                let label = match what {
                    Input::Filter => "filter: ",
                    Input::Search => "search: ",
                    Input::Export => "export to: ",
                    Input::Import => "import from: ",
                };
                let width = (input.width as usize).saturating_sub(label.len());
                Line::from(format!("{label}{}", field.shown(width)))
            }
            None if !self.filter.is_empty() && self.level == Level::Messages => {
                Line::from(format!("filter: {}", self.filter))
            }
            None => Line::from(""),
        };
        frame.render_widget(Paragraph::new(typed), input);
        if let Some(editor) = &self.editor {
            let width = area.width.saturating_sub(4).max(20);
            let shown = editor.shown();
            let height = (shown.len() as u16 + 2)
                .min(area.height.saturating_sub(2))
                .max(3);
            let popup = Rect {
                x: area.x + (area.width - width) / 2,
                y: area.y + (area.height - height) / 2,
                width,
                height,
            };
            frame.render_widget(Clear, popup);
            frame.render_widget(
                Paragraph::new(shown.into_iter().map(Line::from).collect::<Vec<_>>())
                    .block(Block::bordered().title(" edit · Ctrl+S keep · Esc cancel ")),
                popup,
            );
        }
        if let Some((items, at)) = &self.menu {
            let width = 72.min(area.width.saturating_sub(2));
            // the list, then the selected tag's explanation on up to three lines
            let height = (items.len() as u16 + 6)
                .min(area.height.saturating_sub(2))
                .max(7);
            let popup = Rect {
                x: area.x + area.width.saturating_sub(width) / 2,
                y: area.y + area.height.saturating_sub(height) / 2,
                width,
                height,
            };
            let rows: Vec<String> = items.iter().map(|(label, _)| label.clone()).collect();
            let block = Block::bordered().title(" insert a tag ");
            let inner = block.inner(popup);
            let [list_area, about] =
                Layout::vertical([Constraint::Min(1), Constraint::Length(4)]).areas(inner);
            frame.render_widget(Clear, popup);
            frame.render_widget(block, popup);
            frame.render_widget(
                Paragraph::new(list(rows, *at, usize::from(list_area.height))),
                list_area,
            );
            if let Some((_, insert)) = items.get(*at) {
                let about_text = self.text.profile.describe(crate::text::tag_name(insert));
                frame.render_widget(
                    Paragraph::new(about_text)
                        .wrap(ratatui::widgets::Wrap { trim: true })
                        .style(Style::new().add_modifier(Modifier::DIM)),
                    about,
                );
            }
        }
    }

    fn message_rows(&self) -> Vec<String> {
        let Some(open) = &self.open else {
            return Vec::new();
        };
        let msbt = &open.file.parts[self.part];
        self.visible()
            .into_iter()
            .map(|i| {
                let label = msbt.labels[i].clone().unwrap_or_else(|| format!("#{i}"));
                let text = markup::print(msbt.messages[i].tokens(), self.text.profile);
                let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
                format!("{label}  {first}")
            })
            .collect()
    }

    fn message_lines(&self) -> Vec<Line<'static>> {
        let Some(index) = self.index() else {
            return vec![Line::from("no message")];
        };
        let Some(open) = &self.open else {
            return Vec::new();
        };
        let msbt = &open.file.parts[self.part];
        let label = msbt.labels[index].clone().unwrap_or_else(|| "-".into());
        let tokens = msbt.messages[index].tokens();
        let mut lines = vec![
            Line::from(format!("#{index} {label}")).style(bold()),
            Line::from(""),
        ];
        for line in markup::print(tokens, self.text.profile).split('\n') {
            lines.push(Line::from(format!("  {line}")));
        }
        lines.push(Line::from(""));
        let class = self.text.class_of(&open.path);
        let fit = match (class.and_then(|c| c.text_box.as_ref()), &open.font) {
            (Some(text_box), Some(font)) => {
                Some(measure(tokens, self.text.profile, text_box, font))
            }
            _ => None,
        };
        if !self.expert {
            // the basic view: one line on the fit
            if let Some(fit) = &fit {
                let problems = fit_problems(fit);
                lines.push(match problems.first() {
                    None => Line::from("fits the text box"),
                    Some(first) => {
                        let more = match problems.len() - 1 {
                            0 => String::new(),
                            n => format!(" ({n} more)"),
                        };
                        Line::styled(format!("! {first}{more}"), crate::palette::status().error)
                    }
                });
            }
            return lines;
        }
        match self.panel {
            Panel::Preview => {
                lines.push(Line::from("preview").style(bold()));
                if let Some(fit) = &fit {
                    for (p, page) in fit.pages.iter().enumerate() {
                        lines.push(Line::from(format!("page {}", p + 1)).style(bold()));
                        for line in page {
                            let width = format!("  {:>3}/{} ", line.width, line.limit);
                            let mut spans = vec![if line.over().is_some() {
                                Span::styled(width, crate::palette::status().error)
                            } else {
                                Span::raw(width)
                            }];
                            spans.extend(line.runs.iter().map(|run| self.run_span(run)));
                            lines.push(Line::from(spans));
                        }
                    }
                    for problem in fit_problems(fit) {
                        lines.push(Line::styled(
                            format!("! {problem}"),
                            crate::palette::status().error,
                        ));
                    }
                } else {
                    lines.push(Line::from("no text box to check against"));
                }
            }
            Panel::Languages => {
                lines.push(Line::from("original & languages").style(bold()));
                let original = open
                    .original
                    .as_ref()
                    .unwrap_or(&open.file)
                    .parts
                    .get(self.part)
                    .and_then(|p| p.messages.get(index));
                if let Some(original) = original {
                    lines.push(Line::from("original"));
                    for line in markup::print(original.tokens(), self.text.profile).split('\n') {
                        lines.push(Line::from(format!("  {line}")));
                    }
                }
                let label = msbt.labels[index].clone();
                for (n, part) in open.file.parts.iter().enumerate() {
                    let at = match &label {
                        Some(label) => part
                            .labels
                            .iter()
                            .position(|l| l.as_deref() == Some(label.as_str())),
                        None => (index < part.messages.len()).then_some(index),
                    };
                    let shown = at.map_or("-".to_string(), |at| {
                        markup::print(part.messages[at].tokens(), self.text.profile)
                            .replace('\n', " / ")
                    });
                    lines.push(Line::from(format!(
                        "{}: {shown}",
                        self.text.profile.part_name(n)
                    )));
                }
            }
            Panel::Info => {
                lines.push(Line::from("info").style(bold()));
                let attributes = msbt.attribute(index).map_or("none".into(), |a| {
                    a.iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                });
                let bytes = citrustool_text::lms::encode(tokens, msbt.encoding);
                for (key, value) in [
                    ("label", label.clone()),
                    (
                        "message",
                        format!("{} of {}", index + 1, msbt.messages.len()),
                    ),
                    ("attributes", attributes),
                    ("encoding", format!("{:?}", msbt.encoding)),
                    (
                        "parts",
                        format!(
                            "{} ({})",
                            open.file.parts.len(),
                            if open.file.umsbt { "UMSBT" } else { "MSBT" }
                        ),
                    ),
                    ("kind", class.map_or("-".into(), |c| c.label.clone())),
                    (
                        "bytes",
                        bytes
                            .iter()
                            .map(|b| format!("{b:02x}"))
                            .collect::<Vec<_>>()
                            .join(" "),
                    ),
                ] {
                    lines.push(Line::from(format!("{key:<9} {value}")));
                }
            }
        }
        lines
    }

    /// A preview run: text in the project's colour (bold when larger than normal), a tag dim
    /// in ‹›.
    fn run_span(&self, run: &citrustool_text::measure::Run) -> Span<'static> {
        if run.marker {
            return Span::styled(
                format!("‹{}›", run.text),
                Style::new().add_modifier(Modifier::DIM),
            );
        }
        let mut style = Style::new();
        if let Some(c) = run
            .color
            .and_then(|i| self.colors.iter().find(|c| c.index == i))
        {
            style = style.fg(ratatui::style::Color::Rgb(c.rgba[0], c.rgba[1], c.rgba[2]));
        }
        if run.size > 100 {
            style = style.add_modifier(Modifier::BOLD);
        }
        Span::styled(run.text.clone(), style)
    }

    /// The expert editor's tag menu: page, pause, sizes, the project's colours, then the tags
    /// used in the open part.
    fn tag_menu(&self) -> Vec<(String, String)> {
        let mut items: Vec<(String, String)> = vec![
            ("Page break".into(), "{page}".into()),
            ("Wait 30 frames".into(), "{wait_frames:30}".into()),
        ];
        for size in [75, 100, 150, 200] {
            items.push((format!("Size {size} %"), format!("{{size:{size}}}")));
        }
        let colors = &self.colors;
        if colors.is_empty() {
            for i in 0..7 {
                items.push((format!("Colour {i}"), format!("{{color:{i}}}")));
            }
        } else {
            for c in colors {
                let name = c.name.clone().unwrap_or_else(|| c.index.to_string());
                items.push((format!("Colour {name}"), format!("{{color:{}}}", c.index)));
            }
        }
        items.push(("Default colour".into(), "{color:65535}".into()));
        if let Some(open) = &self.open {
            let mut seen = std::collections::BTreeSet::new();
            for message in &open.file.parts[self.part].messages {
                let shown = markup::print(message.tokens(), self.text.profile);
                for tag in markup::tags(&shown) {
                    if seen.insert(tag.to_string()) && seen.len() <= 40 {
                        items.push((format!("In this file: {tag}"), tag.to_string()));
                    }
                }
            }
        }
        items
    }

    fn import_lines(&self) -> Vec<Line<'static>> {
        let Some((csv, report)) = &self.import else {
            return Vec::new();
        };
        let mut lines = vec![
            Line::from(format!("{}", csv.display())).style(bold()),
            Line::from(format!(
                "{} change",
                count(report.changed.len(), "message", "messages")
            )),
        ];
        for path in &report.written {
            lines.push(Line::from(format!("wrote {path}")));
        }
        for error in &report.errors {
            lines.push(Line::styled(
                format!("line {}: {}", error.line, error.what),
                crate::palette::status().error,
            ));
        }
        for path in &report.skipped_files {
            lines.push(Line::styled(
                format!("not written: {path} (a row has an error)"),
                crate::palette::status().error,
            ));
        }
        for warning in &report.warnings {
            lines.push(Line::from(format!("warning: {warning}")));
        }
        lines
    }
}

fn bold() -> Style {
    Style::new().add_modifier(Modifier::BOLD)
}

/// Moves `at` in a list of `len` by the navigation key `code`.
pub(crate) fn move_in(at: &mut usize, len: usize, code: KeyCode) {
    let last = len.saturating_sub(1);
    *at = match code {
        KeyCode::Down => (*at + 1).min(last),
        KeyCode::Up => at.saturating_sub(1),
        KeyCode::PageDown => (*at + 10).min(last),
        KeyCode::PageUp => at.saturating_sub(10),
        KeyCode::Home => 0,
        KeyCode::End => last,
        _ => *at,
    };
}

/// The rows around `selected` that fit `height`, the selected one marked.
pub(crate) fn list(rows: Vec<String>, selected: usize, height: usize) -> Vec<Line<'static>> {
    let height = height.max(1);
    let start = selected.saturating_sub(height - 1);
    rows.into_iter()
        .enumerate()
        .skip(start)
        .take(height)
        .map(|(i, row)| {
            if i == selected {
                Line::from(format!("> {row}")).style(bold())
            } else {
                Line::from(format!("  {row}"))
            }
        })
        .collect()
}

/// A tag's name in its markup: "color" for `{color:2}`, "/color" for `{/color}`.
fn tag_name(tag: &str) -> &str {
    let inner = tag.trim_start_matches('{').trim_end_matches('}');
    inner.split([':', '|']).next().unwrap_or(inner)
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

    use crate::app::tests::{key, screen};
    use crate::app::{App, HELP, Screen};
    use citrustool_text::testing::{bcfnt_bytes, msbt_bytes, umsbt_bytes};

    const TALK: &str = "0000/romfs/Script/Talk/NPC_Test.umsbt";

    struct Setup {
        f: citrustool::front::testing::Fixture,
        app: App,
    }

    /// The fixture's project with a dialogue file, the ACNL marker and a font where every
    /// letter is 10 px, its Text screen open.
    fn setup() -> Setup {
        let f = crate::browser::tests::fixture();
        let project = f.dir.path().join("project");
        let write = |rel: &str, bytes: Vec<u8>| {
            let path = project.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        write(
            TALK,
            umsbt_bytes(&[
                msbt_bytes(&[("001", "Hello there"), ("002", "Bye")]),
                msbt_bytes(&[("001", "Hola"), ("002", "Adios")]),
            ]),
        );
        write("0000/romfs/Script/CTR_GardenPlus.msbp", vec![0]);
        let mut widths = vec![('?', 7u8), (' ', 4)];
        widths.extend(('a'..='z').map(|c| (c, 10)));
        widths.extend(('A'..='Z').map(|c| (c, 12)));
        write(
            "0000/romfs/Font/Garden_msg_size16.bcfnt",
            bcfnt_bytes(&widths),
        );
        let mut app = App::new(f.dir.path().into(), Some(f.keys.clone()));
        while app.browser.selected().unwrap().name != "project/" {
            app.handle(key(KeyCode::Down));
        }
        app.handle(key(KeyCode::Char('w')));
        Setup { f, app }
    }

    fn ctrl(c: char) -> Event {
        Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL))
    }

    fn typed(app: &mut App, text: &str) {
        for c in text.chars() {
            app.handle(key(KeyCode::Char(c)));
        }
    }

    /// Classes → Dialogue → the file → its first message.
    fn to_first_message(app: &mut App) {
        app.handle(key(KeyCode::Enter));
        app.handle(key(KeyCode::Enter));
        app.handle(key(KeyCode::Enter));
    }

    fn saved_text(s: &Setup, part: usize, index: usize) -> String {
        let project = citrustool::front::text::open(&s.f.dir.path().join("project")).unwrap();
        project.load(TALK).unwrap().parts[part].messages[index].plain_text()
    }

    #[test]
    fn w_opens_text_on_a_project() {
        let s = setup();
        assert!(matches!(s.app.screen, Screen::Text(_)));
        let text = screen(&s.app, 80, 24);
        assert!(text.contains("> Dialogue (1 file)"), "{text}");
        assert!(
            text.contains("Message project (1 file, shown, not edited)"),
            "{text}"
        );
        assert!(text.contains("Enter open  S search"), "{text}");
    }

    #[test]
    fn navigate_to_a_message_shows_markup_and_fit() {
        let mut s = setup();
        to_first_message(&mut s.app);
        let text = screen(&s.app, 80, 24);
        assert!(
            text.contains("text · Dialogue · NPC_Test.umsbt · English"),
            "{text}"
        );
        assert!(text.contains("#0 001"), "{text}");
        assert!(text.contains("  Hello there"), "{text}");
        // the basic view: one fit line; the expert view shows the pages
        assert!(text.contains("fits the text box"), "{text}");
        assert!(!text.contains("106/320"), "{text}");
        s.app.handle(key(KeyCode::Char('E')));
        let text = screen(&s.app, 80, 24);
        assert!(text.contains("expert"), "{text}");
        assert!(text.contains("106/320 Hello there"), "{text}");
        s.app.handle(key(KeyCode::Char('E')));
        s.app.handle(key(KeyCode::Down));
        assert!(screen(&s.app, 80, 24).contains("#1 002"));
        s.app.handle(key(KeyCode::Esc));
        let list = screen(&s.app, 80, 24);
        assert!(list.contains("> 002  Bye"), "{list}");
    }

    #[test]
    fn edit_and_write_saves() {
        let mut s = setup();
        to_first_message(&mut s.app);
        s.app.handle(key(KeyCode::Char('E')));
        s.app.handle(key(KeyCode::Char('e')));
        typed(&mut s.app, "! {page}Again");
        assert!(screen(&s.app, 80, 24).contains("Hello there! {page}Again▏"));
        s.app.handle(ctrl('s'));
        let text = screen(&s.app, 80, 24);
        assert!(text.contains("unsaved"), "{text}");
        assert!(text.contains("page 2"), "{text}");
        assert_eq!(saved_text(&s, 0, 0), "Hello there", "kept, not written");
        // Ctrl-C asks once before unsaved edits are lost
        s.app.handle(ctrl('c'));
        assert!(!s.app.should_quit());
        s.app.handle(key(KeyCode::Char('w')));
        assert_eq!(saved_text(&s, 0, 0), "Hello there! Again");
        assert!(screen(&s.app, 80, 24).contains("saved: 1 message changed"));
        // the original is shown beside the change, and r puts it back
        s.app.handle(key(KeyCode::Char('v')));
        assert!(screen(&s.app, 80, 24).contains("original"));
        s.app.handle(key(KeyCode::Char('r')));
        assert_eq!(saved_text(&s, 0, 0), "Hello there");
    }

    #[test]
    fn the_basic_editor_protects_tags() {
        let mut s = setup();
        to_first_message(&mut s.app);
        s.app.handle(key(KeyCode::Char('e')));
        typed(&mut s.app, "{page}");
        s.app.handle(ctrl('s'));
        let text = screen(&s.app, 80, 24);
        assert!(text.contains("Tags are protected here"), "{text}");
        assert!(text.contains("Ctrl+S keep"), "the editor stays: {text}");
        // text alone is kept
        s.app.handle(key(KeyCode::Esc));
        s.app.handle(key(KeyCode::Char('e')));
        typed(&mut s.app, "!");
        s.app.handle(ctrl('s'));
        assert!(screen(&s.app, 80, 24).contains("Hello there!"));
    }

    #[test]
    fn the_expert_tag_menu_inserts_at_the_cursor() {
        let mut s = setup();
        to_first_message(&mut s.app);
        s.app.handle(key(KeyCode::Char('E')));
        s.app.handle(key(KeyCode::Char('e')));
        s.app.handle(ctrl('t'));
        let text = screen(&s.app, 80, 24);
        assert!(text.contains("Page break"), "{text}");
        assert!(text.contains("Default colour"), "{text}");
        // the selected tag is explained under the list
        assert!(text.contains("new page"), "{text}");
        s.app.handle(key(KeyCode::Down));
        assert!(screen(&s.app, 80, 24).contains("frames"));
        s.app.handle(key(KeyCode::Up));
        s.app.handle(key(KeyCode::Enter));
        assert!(screen(&s.app, 80, 24).contains("Hello there{page}▏"));
    }

    #[test]
    fn the_expert_panels_show_languages_and_info() {
        let mut s = setup();
        to_first_message(&mut s.app);
        s.app.handle(key(KeyCode::Char('E')));
        s.app.handle(key(KeyCode::Char('v')));
        let text = screen(&s.app, 80, 30);
        assert!(text.contains("Spanish: Hola"), "{text}");
        s.app.handle(key(KeyCode::Char('v')));
        let text = screen(&s.app, 80, 30);
        assert!(text.contains("encoding  Utf16"), "{text}");
        assert!(text.contains("label     001"), "{text}");
    }

    #[test]
    fn bad_markup_keeps_the_editor_open() {
        let mut s = setup();
        to_first_message(&mut s.app);
        s.app.handle(key(KeyCode::Char('E')));
        s.app.handle(key(KeyCode::Char('e')));
        typed(&mut s.app, "{page");
        s.app.handle(ctrl('s'));
        let text = screen(&s.app, 80, 24);
        assert!(text.contains("is not closed"), "{text}");
        assert!(text.contains("Ctrl+S keep"), "the editor stays: {text}");
    }

    #[test]
    fn leaving_with_unsaved_edits_asks() {
        let mut s = setup();
        to_first_message(&mut s.app);
        s.app.handle(key(KeyCode::Char('e')));
        typed(&mut s.app, "!");
        s.app.handle(ctrl('s'));
        s.app.handle(key(KeyCode::Esc));
        s.app.handle(key(KeyCode::Esc));
        assert!(screen(&s.app, 80, 24).contains("unsaved edits: w write  d discard"));
        s.app.handle(key(KeyCode::Char('d')));
        assert!(screen(&s.app, 80, 24).contains("> Script/Talk/NPC_Test.umsbt"));
        assert_eq!(saved_text(&s, 0, 0), "Hello there");
    }

    #[test]
    fn tab_switches_language() {
        let mut s = setup();
        to_first_message(&mut s.app);
        s.app.handle(key(KeyCode::Tab));
        let text = screen(&s.app, 80, 24);
        assert!(text.contains("· Spanish"), "{text}");
        assert!(text.contains("  Hola"), "{text}");
    }

    #[test]
    fn search_lists_hits() {
        let mut s = setup();
        s.app.handle(key(KeyCode::Char('S')));
        typed(&mut s.app, "adios");
        s.app.handle(key(KeyCode::Enter));
        let text = screen(&s.app, 80, 24);
        assert!(
            text.contains("> NPC_Test.umsbt [Spanish] #1 002: Adios"),
            "{text}"
        );
        assert!(text.contains("1 hit in 1 file"), "{text}");
        s.app.handle(key(KeyCode::Enter));
        let text = screen(&s.app, 80, 24);
        assert!(
            text.contains("#1 002") && text.contains("· Spanish"),
            "{text}"
        );
    }

    #[test]
    fn filter_narrows_the_messages() {
        let mut s = setup();
        s.app.handle(key(KeyCode::Enter));
        s.app.handle(key(KeyCode::Enter));
        s.app.handle(key(KeyCode::Char('/')));
        typed(&mut s.app, "bye");
        s.app.handle(key(KeyCode::Enter));
        let text = screen(&s.app, 80, 24);
        assert!(
            text.contains("> 002  Bye") && !text.contains("001  Hello"),
            "{text}"
        );
    }

    #[test]
    fn import_dry_run_then_apply() {
        let mut s = setup();
        let csv = s.f.dir.path().join("t.csv");
        s.app.handle(key(KeyCode::Char('x')));
        // the default path is replaced by the typed one
        for _ in 0..200 {
            s.app.handle(key(KeyCode::Backspace));
        }
        typed(&mut s.app, &csv.display().to_string());
        s.app.handle(key(KeyCode::Enter));
        assert!(screen(&s.app, 120, 24).contains("exported 4 messages"));
        let edited = std::fs::read_to_string(&csv)
            .unwrap()
            .replace(",Bye\r\n", ",Goodbye\r\n");
        std::fs::write(&csv, edited).unwrap();
        s.app.handle(key(KeyCode::Char('i')));
        typed(&mut s.app, &csv.display().to_string());
        s.app.handle(key(KeyCode::Enter));
        let text = screen(&s.app, 120, 24);
        assert!(text.contains("1 message change; a applies"), "{text}");
        assert_eq!(saved_text(&s, 0, 1), "Bye", "a check writes nothing");
        s.app.handle(key(KeyCode::Char('a')));
        assert_eq!(saved_text(&s, 0, 1), "Goodbye");
        assert!(screen(&s.app, 120, 24).contains("imported: 1 file written"));
    }

    #[test]
    fn help_and_footers_fit_80_columns() {
        for (keys, what) in HELP {
            assert!(20 + 1 + what.chars().count() + 2 <= 80, "{keys}: {what}");
        }
        let mut s = setup();
        assert!(s.app.footer_text().chars().count() <= 80);
        to_first_message(&mut s.app);
        assert!(
            s.app.footer_text().chars().count() <= 80,
            "{}",
            s.app.footer_text()
        );
        s.app.handle(key(KeyCode::Esc));
        assert!(
            s.app.footer_text().chars().count() <= 80,
            "{}",
            s.app.footer_text()
        );
        s.app.handle(key(KeyCode::Esc));
        s.app.handle(key(KeyCode::Esc));
        s.app.handle(key(KeyCode::Esc));
        assert!(matches!(s.app.screen, Screen::Browser));
        let project = s.app.footer_text();
        assert!(project.contains("w text"), "{project}");
    }

    #[test]
    fn an_open_editor_counts_as_unsaved() {
        let mut s = setup();
        to_first_message(&mut s.app);
        s.app.handle(key(KeyCode::Char('e')));
        typed(&mut s.app, "!");
        s.app.handle(ctrl('c'));
        assert!(!s.app.should_quit(), "the first Ctrl-C only warns");
    }

    #[test]
    fn ctrl_letters_do_not_type() {
        let mut s = setup();
        to_first_message(&mut s.app);
        s.app.handle(key(KeyCode::Char('e')));
        s.app.handle(ctrl('a'));
        assert!(screen(&s.app, 80, 24).contains("Hello there▏"));
        s.app.handle(key(KeyCode::Esc));
        s.app.handle(key(KeyCode::Char('/')));
        s.app.handle(ctrl('x'));
        assert!(!screen(&s.app, 80, 24).contains("filter: x"));
    }

    #[test]
    fn quit_asks_again_after_a_write() {
        let mut s = setup();
        to_first_message(&mut s.app);
        let edit = |app: &mut App, text: &str| {
            app.handle(key(KeyCode::Char('e')));
            typed(app, text);
            app.handle(ctrl('s'));
        };
        edit(&mut s.app, "!");
        s.app.handle(ctrl('c'));
        s.app.handle(key(KeyCode::Char('w')));
        edit(&mut s.app, "?");
        s.app.handle(ctrl('c'));
        assert!(!s.app.should_quit(), "new edits warn again");
    }
}
