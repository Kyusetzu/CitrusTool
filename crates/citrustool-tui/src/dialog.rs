//! The extract and build dialogs: an output path, the options, and the action they start.

use std::path::{Path, PathBuf};

use anyhow::Result;
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Clear, Paragraph};

/// A one-line text input; the cursor counts characters, so editing never splits one.
#[derive(Debug, Clone)]
pub struct TextField {
    chars: Vec<char>,
    cursor: usize,
}

impl TextField {
    pub fn new(text: &str) -> TextField {
        let chars: Vec<char> = text.chars().collect();
        let cursor = chars.len();
        TextField { chars, cursor }
    }

    pub fn value(&self) -> String {
        self.chars.iter().collect()
    }

    pub fn insert(&mut self, c: char) {
        self.chars.insert(self.cursor, c);
        self.cursor += 1;
    }

    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            self.chars.remove(self.cursor);
        }
    }

    pub fn left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn right(&mut self) {
        self.cursor = (self.cursor + 1).min(self.chars.len());
    }

    pub fn home(&mut self) {
        self.cursor = 0;
    }

    pub fn end(&mut self) {
        self.cursor = self.chars.len();
    }

    /// The text with a cursor mark, at most `width` characters (at least 3), scrolled so that
    /// the cursor is visible; a cut start is marked with '…'.
    pub fn shown(&self, width: usize) -> String {
        let width = width.max(3);
        let mut all: Vec<char> = self.chars[..self.cursor].to_vec();
        all.push('▏');
        all.extend(&self.chars[self.cursor..]);
        if all.len() <= width {
            return all.into_iter().collect();
        }
        let marker = self.cursor;
        let start = (marker + 2)
            .saturating_sub(width)
            .min(all.len() - width + 1);
        if start == 0 {
            return all[..width].iter().collect();
        }
        std::iter::once('…')
            .chain(all[start..start + width - 1].iter().copied())
            .collect()
    }
}

pub use citrustool::front::requests::{
    Action, BUILD_MODES, BuildKind, BuildMode, BuildRequest, ExtractRequest,
};

/// An open dialog: the shared request, the text being typed as its output, and the focused row.
pub enum Dialog {
    Extract {
        request: ExtractRequest,
        output: TextField,
        focus: usize,
    },
    Build {
        request: BuildRequest,
        output: TextField,
        focus: usize,
    },
}

impl Dialog {
    /// Extracting `source` into `<stem>` beside it.
    pub fn extract(source: &Path) -> Dialog {
        let request = ExtractRequest::new(source);
        let output = TextField::new(&request.output);
        Dialog::Extract {
            request,
            output,
            focus: 0,
        }
    }

    /// Building `project` into `<project name>-build.<extension>` beside it.
    pub fn build(project: &Path) -> Result<Dialog> {
        let request = BuildRequest::new(project)?;
        let output = TextField::new(&request.output);
        Ok(Dialog::Build {
            request,
            output,
            focus: 0,
        })
    }

    /// The build kinds the project allows, as the CLI's `--as` rules.
    pub fn kinds(&self) -> Vec<BuildKind> {
        match self {
            Dialog::Extract { .. } => Vec::new(),
            Dialog::Build { request, .. } => request.kinds(),
        }
    }

    pub fn output(&self) -> String {
        match self {
            Dialog::Extract { output, .. } | Dialog::Build { output, .. } => output.value(),
        }
    }

    fn field_count(&self) -> usize {
        match self {
            Dialog::Extract { .. } => 2,
            Dialog::Build { .. } => 5,
        }
    }

    fn focus_mut(&mut self) -> &mut usize {
        match self {
            Dialog::Extract { focus, .. } | Dialog::Build { focus, .. } => focus,
        }
    }

    /// A key other than Enter and Esc.
    pub fn handle(&mut self, key: KeyEvent) {
        let count = self.field_count();
        match key.code {
            KeyCode::Tab | KeyCode::Down => {
                let focus = self.focus_mut();
                *focus = (*focus + 1) % count;
                return;
            }
            KeyCode::BackTab | KeyCode::Up => {
                let focus = self.focus_mut();
                *focus = (*focus + count - 1) % count;
                return;
            }
            _ => {}
        }
        match self {
            Dialog::Extract {
                request,
                output,
                focus,
            } => match focus {
                0 => edit(output, key, &mut false),
                _ => toggle(&mut request.replace, key),
            },
            Dialog::Build {
                request,
                output,
                focus,
            } => match focus {
                0 => edit(output, key, &mut request.edited),
                1 => request.mode = cycle(&BUILD_MODES, request.mode, key),
                2 => {
                    let next = cycle(&request.kinds(), request.kind, key);
                    if next != request.kind {
                        request.output = output.value();
                        request.set_kind(next);
                        if !request.edited {
                            *output = TextField::new(&request.output);
                        }
                    }
                }
                3 => toggle(&mut request.replace, key),
                _ => toggle(&mut request.verify, key),
            },
        }
    }

    /// Where the output goes: a relative path is taken in `base`, the browsed folder.
    pub fn output_in(&self, base: &Path) -> PathBuf {
        base.join(self.output())
    }

    /// Pasted text: typed into the output field when it has the focus, without control characters
    /// (a pasted newline must not run the action).
    pub fn paste(&mut self, text: &str) {
        let (output, edited) = match self {
            Dialog::Extract {
                output, focus: 0, ..
            } => (output, None),
            Dialog::Build {
                request,
                output,
                focus: 0,
            } => (output, Some(&mut request.edited)),
            _ => return,
        };
        text.chars()
            .filter(|c| !c.is_control())
            .for_each(|c| output.insert(c));
        if let Some(edited) = edited {
            *edited = true;
        }
    }

    /// The work this dialog starts, with the key file `keys`; a relative output is taken in
    /// `base`.
    pub fn action(&self, keys: Option<PathBuf>, base: &Path) -> Action {
        match self {
            Dialog::Extract {
                request, output, ..
            } => {
                let mut request = request.clone();
                request.output = output.value();
                request.action(keys, base)
            }
            Dialog::Build {
                request, output, ..
            } => {
                let mut request = request.clone();
                request.output = output.value();
                request.action(keys, base)
            }
        }
    }

    pub fn draw(&self, frame: &mut Frame, area: Rect) {
        // borders, the focus mark and the label column
        let field_width = usize::from(area.width).saturating_sub(2 + 2 + 9);
        let mut rows: Vec<(String, String)> = Vec::new();
        let (title, focus) = match self {
            Dialog::Extract {
                request,
                output,
                focus,
            } => {
                rows.push(("into".into(), output.shown(field_width)));
                rows.push(("replace".into(), check(request.replace)));
                (format!(" extract {} ", request.source.display()), *focus)
            }
            Dialog::Build {
                request,
                output,
                focus,
            } => {
                rows.push(("output".into(), output.shown(field_width)));
                rows.push((
                    "crypto".into(),
                    match request.mode {
                        BuildMode::Auto => "as build decides (unchanged: like the source)",
                        BuildMode::NoCrypto => "unencrypted (--no-crypto)",
                        BuildMode::KeepCrypto => "like the source (--keep-crypto)",
                    }
                    .into(),
                ));
                rows.push((
                    "as".into(),
                    match request.kind {
                        BuildKind::Same => "the project's own kind",
                        BuildKind::Cia => "CIA (--as cia)",
                        BuildKind::Cci => "CCI (--as cci)",
                    }
                    .into(),
                ));
                rows.push(("replace".into(), check(request.replace)));
                rows.push(("verify".into(), check(request.verify)));
                (format!(" build {} ", request.project.display()), *focus)
            }
        };
        let mut lines: Vec<Line> = rows
            .into_iter()
            .enumerate()
            .map(|(i, (label, value))| {
                let line = Line::from(format!(
                    "{} {label:<8} {value}",
                    if i == focus { '>' } else { ' ' }
                ));
                if i == focus {
                    line.style(Style::new().add_modifier(Modifier::BOLD))
                } else {
                    line
                }
            })
            .collect();
        lines.push(Line::from(""));
        lines.push(Line::from(
            "Tab next  Space toggle  Left/Right choose  Enter run  Esc cancel",
        ));
        let height = (lines.len() as u16 + 2).min(area.height);
        let popup = Rect {
            x: area.x,
            y: area.y + (area.height - height) / 2,
            width: area.width,
            height,
        };
        frame.render_widget(Clear, popup);
        frame.render_widget(
            Paragraph::new(lines).block(Block::bordered().title(title)),
            popup,
        );
    }
}

fn check(on: bool) -> String {
    if on { "[x]" } else { "[ ]" }.to_string()
}

fn toggle(value: &mut bool, key: KeyEvent) {
    if matches!(
        key.code,
        KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right
    ) {
        *value = !*value;
    }
}

fn cycle<T: Copy + PartialEq>(choices: &[T], current: T, key: KeyEvent) -> T {
    let Some(at) = choices.iter().position(|c| *c == current) else {
        return current;
    };
    let n = choices.len();
    match key.code {
        KeyCode::Right | KeyCode::Char(' ') => choices[(at + 1) % n],
        KeyCode::Left => choices[(at + n - 1) % n],
        _ => current,
    }
}

fn edit(field: &mut TextField, key: KeyEvent, edited: &mut bool) {
    match key.code {
        // Ctrl- and Alt-combinations are commands elsewhere, never text
        KeyCode::Char(_)
            if key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {}
        KeyCode::Char(c) => {
            field.insert(c);
            *edited = true;
        }
        KeyCode::Backspace => {
            field.backspace();
            *edited = true;
        }
        KeyCode::Left => field.left(),
        KeyCode::Right => field.right(),
        KeyCode::Home => field.home(),
        KeyCode::End => field.end(),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{key, screen};
    use crate::app::{App, Screen};
    use crate::browser::tests::fixture;
    use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

    fn app_at(dir: &Path, keys: &Path, name: &str) -> App {
        let mut app = App::new(dir.into(), Some(keys.into()));
        app.run_now = true;
        while app.browser.selected().unwrap().name != name {
            app.handle(key(KeyCode::Down));
        }
        app
    }

    #[test]
    fn extract_dialog_extracts_the_sample() {
        let f = fixture();
        let mut app = app_at(f.dir.path(), &f.keys, "game.cia");
        app.handle(key(KeyCode::Char('x')));
        let text = screen(&app, 100, 30);
        assert!(text.contains("extract"), "{text}");
        assert!(
            text.contains(&f.dir.path().join("game").display().to_string()),
            "{text}"
        );
        app.handle(key(KeyCode::Enter));
        assert!(f.dir.path().join("game/citrus.toml").exists());
        assert!(screen(&app, 100, 30).contains("extracted"));
        app.handle(key(KeyCode::Esc));
        assert!(matches!(app.screen, Screen::Browser));
        assert_eq!(app.browser.selected().unwrap().name, "game/");
    }

    #[test]
    fn extract_into_existing_folder_needs_replace() {
        let f = fixture();
        let target = f.dir.path().join("game");
        std::fs::create_dir(&target).unwrap();
        let mut app = app_at(f.dir.path(), &f.keys, "game.cia");
        app.handle(key(KeyCode::Char('x')));
        app.handle(key(KeyCode::Enter));
        assert!(matches!(
            app.screen,
            Screen::Report {
                outcome: Err(_),
                ..
            }
        ));
        assert!(!target.join("citrus.toml").exists());
        app.handle(key(KeyCode::Esc));
        while app.browser.selected().unwrap().name != "game.cia" {
            app.handle(key(KeyCode::Down));
        }
        app.handle(key(KeyCode::Char('x')));
        app.handle(key(KeyCode::Tab));
        app.handle(key(KeyCode::Char(' ')));
        app.handle(key(KeyCode::Enter));
        assert!(
            target.join("citrus.toml").exists(),
            "{}",
            screen(&app, 100, 30)
        );
    }

    #[test]
    fn build_dialog_builds_identically() {
        let f = fixture();
        let mut app = app_at(f.dir.path(), &f.keys, "project/");
        app.handle(key(KeyCode::Char('b')));
        app.handle(key(KeyCode::Enter));
        let text = screen(&app, 120, 60);
        assert!(text.contains("identical to the source"), "{text}");
        assert!(
            std::fs::read(f.dir.path().join("project-build.cia")).unwrap()
                == std::fs::read(f.dir.path().join("game.cia")).unwrap()
        );
    }

    #[test]
    fn text_field_edits_by_character() {
        let mut field = TextField::new("ä/ö");
        field.backspace();
        field.insert('x');
        field.left();
        field.left();
        field.insert('y');
        field.home();
        field.insert('z');
        field.end();
        field.insert('!');
        assert_eq!(field.value(), "zäy/x!");
    }

    #[test]
    fn build_default_never_names_the_extracted_source() {
        let f = fixture();
        let mut app = app_at(f.dir.path(), &f.keys, "game.cia");
        app.handle(key(KeyCode::Char('x')));
        app.handle(key(KeyCode::Enter));
        let dialog = Dialog::build(&f.dir.path().join("game")).unwrap();
        assert_ne!(
            PathBuf::from(dialog.output()),
            f.dir.path().join("game.cia"),
            "the default build output is the source"
        );
    }

    #[test]
    fn relative_output_lands_in_the_browsed_folder() {
        let f = fixture();
        let mut app = app_at(f.dir.path(), &f.keys, "project/");
        app.handle(key(KeyCode::Char('b')));
        for _ in 0..400 {
            app.handle(key(KeyCode::Backspace));
        }
        for c in "mod.cia".chars() {
            app.handle(key(KeyCode::Char(c)));
        }
        app.handle(key(KeyCode::Enter));
        assert!(
            f.dir.path().join("mod.cia").exists(),
            "{}",
            screen(&app, 120, 40)
        );
        app.handle(key(KeyCode::Esc));
        assert_eq!(app.browser.selected().unwrap().name, "mod.cia");
    }

    #[test]
    fn long_output_keeps_the_cursor_visible() {
        let long = format!("/{}/game-build.cia", "x".repeat(200));
        let mut field = TextField::new(&long);
        let shown = field.shown(40);
        assert_eq!(shown.chars().count(), 40);
        assert!(
            shown.starts_with('…') && shown.ends_with("game-build.cia▏"),
            "{shown}"
        );
        field.home();
        let shown = field.shown(40);
        assert!(
            shown.starts_with('▏') && shown.chars().count() == 40,
            "{shown}"
        );
        assert_eq!(TextField::new("short").shown(40), "short▏");
    }

    #[test]
    fn modified_keys_and_pastes_do_not_type_or_run() {
        let f = fixture();
        let mut app = app_at(f.dir.path(), &f.keys, "game.cia");
        app.handle(key(KeyCode::Char('x')));
        let before = match &app.screen {
            Screen::Dialog(dialog) => dialog.output(),
            _ => panic!("no dialog"),
        };
        app.handle(Event::Key(KeyEvent::new(
            KeyCode::Char('u'),
            KeyModifiers::CONTROL,
        )));
        app.handle(Event::Key(KeyEvent::new(
            KeyCode::Char('f'),
            KeyModifiers::ALT,
        )));
        app.handle(Event::Paste("-a\nb".into()));
        match &app.screen {
            Screen::Dialog(dialog) => assert_eq!(dialog.output(), format!("{before}-ab")),
            _ => panic!("a paste with a newline ran the action"),
        }
        assert!(!f.dir.path().join("game").exists());
    }

    #[test]
    fn relative_extract_output_lands_in_the_browsed_folder() {
        let f = fixture();
        let mut app = app_at(f.dir.path(), &f.keys, "game.cia");
        app.handle(key(KeyCode::Char('x')));
        for _ in 0..400 {
            app.handle(key(KeyCode::Backspace));
        }
        for c in "relative".chars() {
            app.handle(key(KeyCode::Char(c)));
        }
        app.handle(key(KeyCode::Enter));
        assert!(
            f.dir.path().join("relative/citrus.toml").exists(),
            "{}",
            screen(&app, 120, 40)
        );
    }
}
