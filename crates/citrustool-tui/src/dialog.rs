//! The extract and build dialogs: an output path, the options, and the action they start.

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use citrus_core::output::Cancel;
use citrus_core::project::{Container, MANIFEST, Manifest};
use citrustool::ops::{BuildOptions, Outcome};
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

/// How a build encrypts: as `build` does without a flag, `--no-crypto` or `--keep-crypto`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildMode {
    Auto,
    NoCrypto,
    KeepCrypto,
}

/// What a build produces: the project's own kind, or `--as cia` / `--as cci`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildKind {
    Same,
    Cia,
    Cci,
}

const MODES: [BuildMode; 3] = [BuildMode::Auto, BuildMode::NoCrypto, BuildMode::KeepCrypto];

/// The action a dialog starts: its title and the work.
pub type Action = (String, Box<dyn FnOnce(&Cancel) -> Result<Outcome> + Send>);

pub enum Dialog {
    Extract {
        source: PathBuf,
        output: TextField,
        replace: bool,
        focus: usize,
    },
    Build {
        project: PathBuf,
        container: Container,
        /// The extension of a same-kind NCCH build: "cxi" or "cfa".
        ncch_ext: &'static str,
        output: TextField,
        edited: bool,
        mode: BuildMode,
        kind: BuildKind,
        replace: bool,
        verify: bool,
        focus: usize,
    },
}

impl Dialog {
    /// Extracting `source` into `<stem>` beside it.
    pub fn extract(source: &Path) -> Dialog {
        let stem = source.file_stem().unwrap_or_default();
        let output = source.with_file_name(stem);
        Dialog::Extract {
            source: source.to_path_buf(),
            output: TextField::new(&output.display().to_string()),
            replace: false,
            focus: 0,
        }
    }

    /// Building `project` into `<project name>-build.<extension>` beside it.
    pub fn build(project: &Path) -> Result<Dialog> {
        let manifest_path = project.join(MANIFEST);
        let text = std::fs::read_to_string(&manifest_path)
            .map_err(|err| anyhow!("cannot read {}: {err}", manifest_path.display()))?;
        let manifest = Manifest::from_toml(&text)
            .map_err(|err| anyhow!("{}: {err}", manifest_path.display()))?;
        let ncch_ext = match manifest.content.first() {
            Some(content) if content.ncch.kind == "CFA" => "cfa",
            _ => "cxi",
        };
        let mut dialog = Dialog::Build {
            project: project.to_path_buf(),
            container: manifest.container,
            ncch_ext,
            output: TextField::new(""),
            edited: false,
            mode: BuildMode::Auto,
            kind: BuildKind::Same,
            replace: false,
            verify: true,
            focus: 0,
        };
        dialog.default_output();
        Ok(dialog)
    }

    /// The build kinds the project allows, as the CLI's `--as` rules.
    pub fn kinds(&self) -> Vec<BuildKind> {
        match self {
            Dialog::Extract { .. } => Vec::new(),
            Dialog::Build { container, .. } => match container {
                Container::Cia => vec![BuildKind::Same, BuildKind::Cci],
                Container::Cci | Container::Ncch => vec![BuildKind::Same, BuildKind::Cia],
            },
        }
    }

    pub fn output(&self) -> String {
        match self {
            Dialog::Extract { output, .. } | Dialog::Build { output, .. } => output.value(),
        }
    }

    /// Sets a build's output to the default for its kind, unless the user edited it.
    fn default_output(&mut self) {
        if let Dialog::Build {
            project,
            container,
            ncch_ext,
            output,
            edited,
            kind,
            ..
        } = self
        {
            if *edited {
                return;
            }
            let ext = match (kind, container) {
                (BuildKind::Cia, _) | (BuildKind::Same, Container::Cia) => "cia",
                (BuildKind::Cci, _) | (BuildKind::Same, Container::Cci) => "cci",
                (BuildKind::Same, Container::Ncch) => ncch_ext,
            };
            let name = project
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "build".into());
            // never the extracted source's name: after `extract game.cia` the project is `game/`,
            // and `game.cia` would be overwritten with "replace" on
            *output = TextField::new(
                &project
                    .with_file_name(format!("{name}-build.{ext}"))
                    .display()
                    .to_string(),
            );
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
        let kinds = self.kinds();
        let mut kind_changed = false;
        match self {
            Dialog::Extract {
                output,
                replace,
                focus,
                ..
            } => match focus {
                0 => edit(output, key, &mut false),
                _ => toggle(replace, key),
            },
            Dialog::Build {
                output,
                edited,
                mode,
                kind,
                replace,
                verify,
                focus,
                ..
            } => match focus {
                0 => edit(output, key, edited),
                1 => *mode = cycle(&MODES, *mode, key),
                2 => {
                    let next = cycle(&kinds, *kind, key);
                    kind_changed = next != *kind;
                    *kind = next;
                }
                3 => toggle(replace, key),
                _ => toggle(verify, key),
            },
        }
        if kind_changed {
            self.default_output();
        }
    }

    /// Where the output goes: a relative path is taken in `base`, the browsed folder.
    pub fn output_in(&self, base: &Path) -> PathBuf {
        base.join(self.output())
    }

    /// Pasted text: typed into the output field when it has the focus, without control characters
    /// (a pasted newline must not run the action).
    pub fn paste(&mut self, text: &str) {
        match self {
            Dialog::Extract {
                output, focus: 0, ..
            } => text
                .chars()
                .filter(|c| !c.is_control())
                .for_each(|c| output.insert(c)),
            Dialog::Build {
                output,
                edited,
                focus: 0,
                ..
            } => {
                text.chars()
                    .filter(|c| !c.is_control())
                    .for_each(|c| output.insert(c));
                *edited = true;
            }
            _ => {}
        }
    }

    /// The work this dialog starts, with the key file `keys`; a relative output is taken in
    /// `base`.
    pub fn action(&self, keys: Option<PathBuf>, base: &Path) -> Action {
        let resolved = self.output_in(base);
        match self {
            Dialog::Extract {
                source,
                output,
                replace,
                ..
            } => {
                let (source, output, replace) =
                    (source.clone(), PathBuf::from(output.value()), *replace);
                let name = source
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                (
                    format!("extract {name}"),
                    Box::new(move |cancel: &Cancel| {
                        citrustool::ops::extract(&source, &output, keys.as_deref(), replace, cancel)
                    }),
                )
            }
            Dialog::Build {
                project,
                output,
                mode,
                kind,
                replace,
                verify,
                ..
            } => {
                let options = BuildOptions {
                    force: *replace,
                    no_verify: !*verify,
                    no_crypto: *mode == BuildMode::NoCrypto,
                    keep_crypto: *mode == BuildMode::KeepCrypto,
                    as_cia: *kind == BuildKind::Cia,
                    as_cci: *kind == BuildKind::Cci,
                };
                let _ = output;
                let (project, output) = (project.clone(), resolved);
                let name = project
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                (
                    format!("build {name}"),
                    Box::new(move |cancel: &Cancel| {
                        citrustool::ops::build(&project, &output, keys.as_deref(), options, cancel)
                    }),
                )
            }
        }
    }

    pub fn draw(&self, frame: &mut Frame, area: Rect) {
        // borders, the focus mark and the label column
        let field_width = usize::from(area.width).saturating_sub(2 + 2 + 9);
        let mut rows: Vec<(String, String)> = Vec::new();
        let (title, focus) = match self {
            Dialog::Extract {
                source,
                output,
                replace,
                focus,
            } => {
                rows.push(("into".into(), output.shown(field_width)));
                rows.push(("replace".into(), check(*replace)));
                (format!(" extract {} ", source.display()), *focus)
            }
            Dialog::Build {
                project,
                output,
                mode,
                kind,
                replace,
                verify,
                focus,
                ..
            } => {
                rows.push(("output".into(), output.shown(field_width)));
                rows.push((
                    "crypto".into(),
                    match mode {
                        BuildMode::Auto => "as build decides (unchanged: like the source)",
                        BuildMode::NoCrypto => "unencrypted (--no-crypto)",
                        BuildMode::KeepCrypto => "like the source (--keep-crypto)",
                    }
                    .into(),
                ));
                rows.push((
                    "as".into(),
                    match kind {
                        BuildKind::Same => "the project's own kind",
                        BuildKind::Cia => "CIA (--as cia)",
                        BuildKind::Cci => "CCI (--as cci)",
                    }
                    .into(),
                ));
                rows.push(("replace".into(), check(*replace)));
                rows.push(("verify".into(), check(*verify)));
                (format!(" build {} ", project.display()), *focus)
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
    use citrus_core::test_support::cci::{CciSpec, build_cci};
    use citrus_core::test_support::ncch::dummy_keys;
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
    fn build_dialog_offers_only_valid_kinds() {
        let f = fixture();
        let keys = dummy_keys();
        std::fs::write(
            f.dir.path().join("card.cci"),
            build_cci(&CciSpec::sample(&keys)),
        )
        .unwrap();
        let cancel = citrus_core::output::Cancel::default();
        for (file, project) in [("card.cci", "cci-project"), ("app.cxi", "cxi-project")] {
            citrustool::ops::extract(
                &f.dir.path().join(file),
                &f.dir.path().join(project),
                Some(&f.keys),
                false,
                &cancel,
            )
            .unwrap();
        }
        for (project, kinds) in [
            ("project", vec![BuildKind::Same, BuildKind::Cci]),
            ("cci-project", vec![BuildKind::Same, BuildKind::Cia]),
            ("cxi-project", vec![BuildKind::Same, BuildKind::Cia]),
        ] {
            let dialog = Dialog::build(&f.dir.path().join(project)).unwrap();
            assert_eq!(dialog.kinds(), kinds, "{project}");
        }
        let dialog = Dialog::build(&f.dir.path().join("cxi-project")).unwrap();
        assert!(
            dialog.output().ends_with("cxi-project-build.cxi"),
            "{}",
            dialog.output()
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
    fn cancelled_extract_writes_nothing() {
        let f = fixture();
        let dialog = Dialog::extract(&f.dir.path().join("game.cia"));
        let (_, action) = dialog.action(Some(f.keys.clone()), f.dir.path());
        let cancel = citrus_core::output::Cancel::default();
        cancel.cancel();
        assert!(action(&cancel).is_err());
        assert!(!f.dir.path().join("game").exists());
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
}
