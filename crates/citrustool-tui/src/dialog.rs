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

use citrustool::front::guide::{self, Target};
use citrustool::front::requests::field;
pub use citrustool::front::requests::{
    Action, BUILD_MODES, BuildKind, BuildMode, BuildRequest, DecompressRequest, ExtractRequest,
    LOGO_CHOICES, LogoChoice, NewRequest,
};
use citrustool::front::settings::{MOD_DESTINATIONS, ModDestination};

/// An open dialog: the shared request, the text being typed as its output, and the focused row.
#[derive(Clone)]
pub enum Dialog {
    Extract {
        request: ExtractRequest,
        output: TextField,
        focus: usize,
        /// No key file is ready: encrypted titles will not unpack.
        keys_missing: bool,
    },
    Build {
        request: BuildRequest,
        output: TextField,
        focus: usize,
        /// The mounted SD cards, for the mod target's "SD card".
        sd_cards: Vec<PathBuf>,
    },
    /// A project from a homebrew ELF: the text rows (see [`NEW_ROWS`]) and the logo choice.
    New {
        request: NewRequest,
        fields: Vec<TextField>,
        focus: usize,
    },
    Decompress {
        request: DecompressRequest,
        output: TextField,
        focus: usize,
    },
}

/// The New dialog's rows: its text fields in order, then Logo and Replace.
const NEW_ROWS: [&str; 10] = [
    "Output",
    "Name",
    "Icon",
    "Banner",
    "RomFS",
    "Title ID",
    "Product code",
    "Stack",
    "Logo",
    "Replace",
];
/// The New dialog's row of the logo (its text field holds the logo file).
const LOGO_ROW: usize = 8;

impl Dialog {
    /// Extracting `source` into `<stem>` beside it.
    pub fn extract(source: &Path) -> Dialog {
        let request = ExtractRequest::new(source);
        let output = TextField::new(&request.output);
        Dialog::Extract {
            request,
            output,
            focus: 0,
            keys_missing: false,
        }
    }

    /// Making a project from the homebrew ELF `elf`, every field at the CLI's default.
    pub fn new_project(elf: &Path) -> Dialog {
        let request = NewRequest::new(elf);
        let fields = [
            &request.output,
            &request.name,
            &request.icon,
            &request.banner,
            &request.romfs,
            &request.title_id,
            &request.product_code,
            &request.stack_size,
            &request.logo_file,
        ]
        .iter()
        .map(|text| TextField::new(text))
        .collect();
        Dialog::New {
            request,
            fields,
            focus: 0,
        }
    }

    /// Decompressing the code `input` into `<stem>-decompressed.bin` beside it.
    pub fn decompress(input: &Path) -> Dialog {
        let request = DecompressRequest::new(input);
        let output = TextField::new(&request.output);
        Dialog::Decompress {
            request,
            output,
            focus: 0,
        }
    }

    /// Marks an unpack dialog as having no keys ready, so it warns before running.
    pub fn set_keys_missing(&mut self, missing: bool) {
        if let Dialog::Extract { keys_missing, .. } = self {
            *keys_missing = missing;
        }
    }

    /// Building `project` into `<project name>-build.<extension>` beside it.
    pub fn build(project: &Path) -> Result<Dialog> {
        let mut request = BuildRequest::new(project)?;
        Target::Emulator.apply(&mut request);
        let output = TextField::new(&request.output);
        // the output has the focus; the target row is one up
        Ok(Dialog::Build {
            request,
            output,
            focus: 1,
            sd_cards: Vec::new(),
        })
    }

    /// The build dialog, its mod target starting at `destination` with `sd_cards` mounted.
    pub fn with_destination(mut self, destination: ModDestination, cards: &[PathBuf]) -> Dialog {
        if let Dialog::Build {
            request, sd_cards, ..
        } = &mut self
        {
            request.destination = destination;
            *sd_cards = cards.to_vec();
        }
        self
    }

    /// The build dialog on its mod target, the focus on the "Send to" row.
    pub fn as_mod(mut self) -> Dialog {
        if let Dialog::Build {
            request,
            output,
            focus,
            sd_cards,
        } = &mut self
        {
            request.output = output.value();
            Target::Mod.apply(request);
            let destination = request.destination;
            request.set_destination(destination, sd_cards);
            if !request.edited {
                *output = TextField::new(&request.output);
            }
            *focus = 1;
        }
        self
    }

    /// The build request with the typed output, if this is a build dialog sending a mod.
    pub fn mod_request(&self) -> Option<BuildRequest> {
        match self {
            Dialog::Build {
                request, output, ..
            } if request.target == Target::Mod => {
                let mut request = request.clone();
                request.output = output.value();
                Some(request)
            }
            _ => None,
        }
    }

    /// What a build dialog builds for, if its settings match a target.
    pub fn target(&self) -> Option<Target> {
        match self {
            Dialog::Build { request, .. } => guide::target_of(request),
            _ => None,
        }
    }

    /// The build kinds the project allows, as the CLI's `--as` rules.
    pub fn kinds(&self) -> Vec<BuildKind> {
        match self {
            Dialog::Build { request, .. } => request.kinds(),
            _ => Vec::new(),
        }
    }

    pub fn output(&self) -> String {
        match self {
            Dialog::Extract { output, .. }
            | Dialog::Build { output, .. }
            | Dialog::Decompress { output, .. } => output.value(),
            Dialog::New { fields, .. } => fields[0].value(),
        }
    }

    fn field_count(&self) -> usize {
        match self {
            Dialog::Extract { .. } | Dialog::Decompress { .. } => 2,
            Dialog::New { .. } => NEW_ROWS.len(),
            Dialog::Build { request, .. } if request.target == Target::Mod => 4,
            Dialog::Build { .. } => 6,
        }
    }

    fn focus_mut(&mut self) -> &mut usize {
        match self {
            Dialog::Extract { focus, .. }
            | Dialog::Build { focus, .. }
            | Dialog::New { focus, .. }
            | Dialog::Decompress { focus, .. } => focus,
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
                ..
            } => match focus {
                0 => edit(output, key, &mut false),
                _ => toggle(&mut request.replace, key),
            },
            Dialog::Decompress {
                request,
                output,
                focus,
            } => match focus {
                0 => edit(output, key, &mut request.edited),
                _ => toggle(&mut request.replace, key),
            },
            Dialog::New {
                request,
                fields,
                focus,
            } => match *focus {
                LOGO_ROW => match key.code {
                    KeyCode::Left | KeyCode::Right => {
                        request.logo = cycle(&LOGO_CHOICES, request.logo, key);
                    }
                    _ if request.logo == LogoChoice::File => {
                        edit(&mut fields[LOGO_ROW], key, &mut false);
                    }
                    _ => {}
                },
                row if row < LOGO_ROW => edit(&mut fields[row], key, &mut request.edited),
                _ => toggle(&mut request.replace, key),
            },
            Dialog::Build {
                request,
                output,
                focus,
                sd_cards,
            } if request.target == Target::Mod => match focus {
                0 => choose_target(request, output, sd_cards, key),
                1 => {
                    let next = cycle(&MOD_DESTINATIONS, request.destination, key);
                    if next != request.destination {
                        request.output = output.value();
                        request.set_destination(next, sd_cards);
                        if !request.edited {
                            *output = TextField::new(&request.output);
                        }
                    }
                }
                2 if takes_path(request.destination) => edit(output, key, &mut request.edited),
                2 => {}
                // a mod on a device is replaced only after the y/n question
                _ if request.destination == ModDestination::Folder => {
                    toggle(&mut request.replace, key)
                }
                _ => {}
            },
            Dialog::Build {
                request,
                output,
                focus,
                sd_cards,
            } => match focus {
                0 => choose_target(request, output, sd_cards, key),
                1 => edit(output, key, &mut request.edited),
                2 => request.mode = cycle(&BUILD_MODES, request.mode, key),
                3 => {
                    let next = cycle(&request.kinds(), request.kind, key);
                    if next != request.kind {
                        request.output = output.value();
                        request.set_kind(next);
                        if !request.edited {
                            *output = TextField::new(&request.output);
                        }
                    }
                }
                4 => toggle(&mut request.replace, key),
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
            Dialog::Decompress {
                request,
                output,
                focus: 0,
            } => (output, Some(&mut request.edited)),
            // the logo row's field takes text only while the logo is a file
            Dialog::New {
                request,
                fields,
                focus,
            } if *focus < LOGO_ROW || (*focus == LOGO_ROW && request.logo == LogoChoice::File) => {
                (&mut fields[*focus], None)
            }
            Dialog::Build {
                request,
                output,
                focus,
                ..
            } if (request.target == Target::Mod
                && *focus == 2
                && takes_path(request.destination))
                || (request.target != Target::Mod && *focus == 1) =>
            {
                (output, Some(&mut request.edited))
            }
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
            Dialog::Decompress {
                request, output, ..
            } => {
                let mut request = request.clone();
                request.output = output.value();
                request.action(base)
            }
            Dialog::New {
                request, fields, ..
            } => {
                let mut request = request.clone();
                for (text, field) in [
                    &mut request.output,
                    &mut request.name,
                    &mut request.icon,
                    &mut request.banner,
                    &mut request.romfs,
                    &mut request.title_id,
                    &mut request.product_code,
                    &mut request.stack_size,
                    &mut request.logo_file,
                ]
                .into_iter()
                .zip(fields)
                {
                    *text = field.value();
                }
                request.action(base)
            }
        }
    }

    /// Draws the dialog; `blocked` is why its action cannot run now.
    pub fn draw(&self, frame: &mut Frame, area: Rect, blocked: Option<&str>) {
        // borders, the focus mark and the label column
        let field_width = usize::from(area.width).saturating_sub(2 + 2 + 9);
        let mut rows: Vec<(String, String)> = Vec::new();
        let (title, focus) = match self {
            Dialog::Extract {
                request,
                output,
                focus,
                ..
            } => {
                rows.push((field::OUTPUT.into(), output.shown(field_width)));
                rows.push((field::REPLACE.into(), check(request.replace)));
                (format!(" unpack {} ", request.source.display()), *focus)
            }
            Dialog::Decompress {
                request,
                output,
                focus,
            } => {
                rows.push((field::OUTPUT.into(), output.shown(field_width)));
                rows.push((field::REPLACE.into(), check(request.replace)));
                (format!(" decompress {} ", request.input.display()), *focus)
            }
            Dialog::New {
                request,
                fields,
                focus,
            } => {
                let width = field_width.saturating_sub(4);
                for (label, field) in NEW_ROWS.iter().zip(&fields[..LOGO_ROW]) {
                    rows.push(((*label).into(), field.shown(width)));
                }
                let logo = match request.logo {
                    LogoChoice::File => format!("File: {}", fields[LOGO_ROW].shown(width)),
                    choice => choice.label().into(),
                };
                rows.push(("Logo".into(), logo));
                rows.push((field::REPLACE.into(), check(request.replace)));
                (
                    format!(" new project from {} ", request.elf.display()),
                    *focus,
                )
            }
            Dialog::Build {
                request,
                output,
                focus,
                ..
            } if request.target == Target::Mod => {
                rows.push(("Target".into(), Target::Mod.label().into()));
                rows.push(("Send to".into(), request.destination.label().into()));
                let shown = if takes_path(request.destination) {
                    output.shown(field_width)
                } else {
                    "(not needed)".into()
                };
                rows.push((field::OUTPUT.into(), shown));
                let replace = if request.destination == ModDestination::Folder {
                    check(request.replace)
                } else {
                    "(asks first)".into()
                };
                rows.push((field::REPLACE.into(), replace));
                (format!(" mod {} ", request.project.display()), *focus)
            }
            Dialog::Build {
                request,
                output,
                focus,
                ..
            } => {
                let target = guide::target_of(request);
                rows.push((
                    "Target".into(),
                    target
                        .map_or("(see Crypto and Build as)", Target::label)
                        .into(),
                ));
                rows.push((field::OUTPUT.into(), output.shown(field_width)));
                rows.push((field::CRYPTO.into(), request.mode.label().into()));
                rows.push((field::BUILD_AS.into(), request.kind.label().into()));
                rows.push((field::REPLACE.into(), check(request.replace)));
                rows.push((field::VERIFY.into(), check(request.verify)));
                (format!(" build {} ", request.project.display()), *focus)
            }
        };
        let label_width = rows
            .iter()
            .map(|(label, _)| label.len())
            .max()
            .unwrap_or(0)
            .max(8);
        let mut lines: Vec<Line> = rows
            .into_iter()
            .enumerate()
            .map(|(i, (label, value))| {
                let line = Line::from(format!(
                    "{} {label:<label_width$} {value}",
                    if i == focus { '>' } else { ' ' }
                ));
                if i == focus {
                    line.style(Style::new().add_modifier(Modifier::BOLD))
                } else {
                    line
                }
            })
            .collect();
        if let Some(target) = self.target() {
            lines.push(Line::from(""));
            lines.push(Line::from(format!("  {}", target.explain())));
        }
        if let Some(reason) = blocked {
            lines.push(Line::styled(
                format!("  {reason}"),
                crate::palette::status().warn,
            ));
        }
        if let Dialog::Extract {
            keys_missing: true, ..
        } = self
        {
            lines.push(Line::from(""));
            lines.push(Line::styled(
                "  Encrypted titles need your console's keys: Esc, then s opens Setup.",
                crate::palette::status().warn,
            ));
        }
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

/// The target row: Left/Right cycle the project's targets.
fn choose_target(
    request: &mut BuildRequest,
    output: &mut TextField,
    sd_cards: &[PathBuf],
    key: KeyEvent,
) {
    let targets = guide::targets(request);
    let current = guide::target_of(request).unwrap_or(targets[0]);
    let next = cycle(&targets, current, key);
    if guide::target_of(request) != Some(next) {
        request.output = output.value();
        next.apply(request);
        if next == Target::Mod {
            let destination = request.destination;
            request.set_destination(destination, sd_cards);
        }
        if !request.edited {
            *output = TextField::new(&request.output);
        }
    }
}

/// Whether the mod destination writes to a path the Output row names.
fn takes_path(destination: ModDestination) -> bool {
    matches!(destination, ModDestination::Folder | ModDestination::SdCard)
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

pub(crate) fn edit(field: &mut TextField, key: KeyEvent, edited: &mut bool) {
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
    use citrustool::front::settings::ModDestination;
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
        assert!(text.contains("unpack"), "{text}");
        assert!(
            text.contains(&f.dir.path().join("game v2.3.0").display().to_string()),
            "{text}"
        );
        app.handle(key(KeyCode::Enter));
        assert!(f.dir.path().join("game v2.3.0/citrus.toml").exists());
        assert!(screen(&app, 100, 30).contains("extracted"));
        app.handle(key(KeyCode::Esc));
        assert!(matches!(app.screen, Screen::Browser));
        assert_eq!(app.browser.selected().unwrap().name, "game v2.3.0/");
    }

    #[test]
    fn extract_into_existing_folder_needs_replace() {
        let f = fixture();
        let target = f.dir.path().join("game v2.3.0");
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
    fn dialog_fields_have_the_gui_names() {
        let f = fixture();
        let mut app = app_at(f.dir.path(), &f.keys, "project/");
        app.handle(key(KeyCode::Char('b')));
        let text = screen(&app, 120, 40);
        for label in ["Output", "Crypto", "Build as", "Replace", "Verify"] {
            assert!(text.contains(label), "{label}\n{text}");
        }
    }

    #[test]
    fn build_target_row_chooses_where_it_runs() {
        let f = fixture();
        let mut app = app_at(f.dir.path(), &f.keys, "project/");
        app.handle(key(KeyCode::Char('b')));
        let text = screen(&app, 160, 40);
        assert!(text.contains("Target"), "{text}");
        assert!(text.contains("For the emulator"), "{text}");
        assert!(text.contains(Target::Emulator.explain()), "{text}");
        app.handle(key(KeyCode::Up));
        app.handle(key(KeyCode::Right));
        let text = screen(&app, 160, 40);
        assert!(text.contains("For the console"), "{text}");
    }

    #[test]
    fn a_build_says_what_to_do_next() {
        let f = fixture();
        let mut app = app_at(f.dir.path(), &f.keys, "project/");
        app.handle(key(KeyCode::Char('b')));
        app.handle(key(KeyCode::Enter));
        let text = screen(&app, 160, 60);
        assert!(text.contains("Built project-build.cia"), "{text}");
        assert!(text.contains("Install it in AzaharPlus"), "{text}");
    }

    #[test]
    fn build_dialog_builds_identically() {
        let f = fixture();
        let mut app = app_at(f.dir.path(), &f.keys, "project/");
        app.handle(key(KeyCode::Char('b')));
        // an unchanged project built for the console is the source again
        app.handle(key(KeyCode::Up));
        app.handle(key(KeyCode::Right));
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
        let dialog = Dialog::build(&f.dir.path().join("game v2.3.0")).unwrap();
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
        assert!(!f.dir.path().join("game v2.3.0").exists());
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

    /// The fixture's project with one RomFS file edited, so it can become a mod.
    fn edited(dir: &Path) {
        std::fs::write(dir.join("project/0000/romfs/a.txt"), b"edited").unwrap();
    }

    /// Opens the build dialog of the selected project and chooses the mod target.
    fn choose_mod(app: &mut App) {
        app.handle(key(KeyCode::Char('b')));
        app.handle(key(KeyCode::Up));
        for _ in 0..3 {
            app.handle(key(KeyCode::Right));
        }
    }

    #[test]
    fn build_dialog_offers_mod_destinations() {
        let f = fixture();
        let mut app = app_at(f.dir.path(), &f.keys, "project/");
        choose_mod(&mut app);
        let text = screen(&app, 160, 40);
        assert!(text.contains("As a mod (LayeredFS)"), "{text}");
        assert!(text.contains("Send to"), "{text}");
        app.handle(key(KeyCode::Down));
        app.handle(key(KeyCode::Right));
        let text = screen(&app, 160, 40);
        assert!(text.contains("SD card"), "{text}");
    }

    #[test]
    fn mod_to_azahar_from_the_tui() {
        let f = fixture();
        edited(f.dir.path());
        let az = tempfile::tempdir().unwrap();
        let mut app = app_at(f.dir.path(), &f.keys, "project/");
        app.settings.azahar_dir = Some(az.path().to_path_buf());
        app.settings.mod_destination = Some(ModDestination::Azahar);
        choose_mod(&mut app);
        app.handle(key(KeyCode::Enter));
        let file = az.path().join("load/mods/0004000000ABC000/romfs/a.txt");
        assert_eq!(std::fs::read(file).unwrap(), b"edited");
        let text = screen(&app, 160, 40);
        assert!(text.contains("sent"), "{text}");
        assert!(text.contains("Start the game in AzaharPlus"), "{text}");
    }

    #[test]
    fn foreign_mod_asks_y_or_n() {
        let f = fixture();
        edited(f.dir.path());
        let az = tempfile::tempdir().unwrap();
        let title = az.path().join("load/mods/0004000000ABC000");
        std::fs::create_dir_all(title.join("romfs")).unwrap();
        std::fs::write(title.join("romfs/x.bin"), b"theirs").unwrap();
        let mut app = app_at(f.dir.path(), &f.keys, "project/");
        app.settings.azahar_dir = Some(az.path().to_path_buf());
        app.settings.mod_destination = Some(ModDestination::Azahar);
        choose_mod(&mut app);
        app.handle(key(KeyCode::Enter));
        assert!(matches!(app.screen, Screen::Confirm { .. }));
        let text = screen(&app, 160, 40);
        assert!(text.contains("did not write"), "{text}");
        app.handle(key(KeyCode::Char('n')));
        assert!(title.join("romfs/x.bin").exists());
        assert!(matches!(app.screen, Screen::Browser));
        choose_mod(&mut app);
        app.handle(key(KeyCode::Enter));
        app.handle(key(KeyCode::Char('y')));
        assert!(!title.join("romfs/x.bin").exists());
        assert!(title.join("romfs/a.txt").exists());
    }

    #[test]
    fn a_ticked_replace_still_asks_in_the_tui() {
        let f = fixture();
        edited(f.dir.path());
        let az = tempfile::tempdir().unwrap();
        let title = az.path().join("load/mods/0004000000ABC000");
        std::fs::create_dir_all(title.join("romfs")).unwrap();
        std::fs::write(title.join("romfs/x.bin"), b"theirs").unwrap();
        let mut app = app_at(f.dir.path(), &f.keys, "project/");
        app.settings.azahar_dir = Some(az.path().to_path_buf());
        app.settings.mod_destination = Some(ModDestination::Azahar);
        choose_mod(&mut app);
        for _ in 0..3 {
            app.handle(key(KeyCode::Down));
        }
        app.handle(key(KeyCode::Char(' ')));
        app.handle(key(KeyCode::Enter));
        assert!(matches!(app.screen, Screen::Confirm { .. }));
        assert!(title.join("romfs/x.bin").exists());
    }

    #[test]
    fn t_sends_a_cia_over_ftp() {
        let f = fixture();
        let console = citrustool::deliver::testing::FakeFtpd::start();
        let (host, port) = console.addr.rsplit_once(':').unwrap();
        let mut app = app_at(f.dir.path(), &f.keys, "game.cia");
        assert!(screen(&app, 160, 40).contains("t send to 3DS"));
        app.settings.console = Some(host.to_string());
        app.settings.ftp_port = port.parse().unwrap();
        app.handle(key(KeyCode::Char('t')));
        let text = screen(&app, 160, 40);
        assert!(text.contains("Copy to SD card (FTP)"), "{text}");
        assert!(text.contains("Install with FBI"), "{text}");
        app.handle(key(KeyCode::Enter));
        assert!(console.root.path().join("cias/game.cia").is_file());
        assert!(screen(&app, 160, 40).contains("sent game.cia to"));
    }

    #[test]
    fn t_without_a_console_points_at_setup() {
        let f = fixture();
        let mut app = app_at(f.dir.path(), &f.keys, "game.cia");
        app.handle(key(KeyCode::Char('t')));
        assert!(matches!(app.screen, Screen::Browser));
        assert!(screen(&app, 160, 40).contains("Set the console address in Setup"));
    }

    #[test]
    fn e_exports_the_elf() {
        use citrus_core::test_support::cia::{CiaSpec, build_cia};
        use citrus_core::test_support::ncch::{NcchSpec, build_ncch_spec, dummy_keys};
        let f = fixture();
        // a title whose code fills its ExHeader code set: 0x10 text, 2 rodata and 1 data pages
        let keys = dummy_keys();
        let mut cxi = NcchSpec::sample_cxi_with_romfs(false);
        cxi.exefs_files[0].1 = (0..0x13000u32).map(|i| (i * 7) as u8).collect();
        let mut spec = CiaSpec::sample_with_romfs(&keys, false);
        spec.contents[0].data = build_ncch_spec(&cxi, &keys);
        let cia = f.dir.path().join("full.cia");
        std::fs::write(&cia, build_cia(&spec, &keys)).unwrap();
        citrustool::ops::extract(
            &cia,
            &f.dir.path().join("code"),
            Some(&f.keys),
            false,
            &citrus_core::output::Cancel::default(),
        )
        .unwrap();
        let mut app = app_at(f.dir.path(), &f.keys, "code/");
        app.handle(key(KeyCode::Char('e')));
        assert!(f.dir.path().join("code.elf").is_file());
        let text = screen(&app, 160, 40);
        assert!(text.contains("Import it in Ghidra"), "{text}");
    }

    #[test]
    fn setup_sets_the_console_address() {
        let f = fixture();
        let settings = tempfile::tempdir().unwrap();
        let file = settings.path().join("settings.toml");
        let mut app = app_at(f.dir.path(), &f.keys, "game.cia");
        app.settings_file = Some(file.clone());
        app.handle(key(KeyCode::Char('s')));
        let text = screen(&app, 160, 60);
        assert!(text.contains("Console"), "{text}");
        assert!(text.contains("Emulator"), "{text}");
        app.handle(key(KeyCode::Char('c')));
        for c in "192.168.1.30".chars() {
            app.handle(key(KeyCode::Char(c)));
        }
        app.handle(key(KeyCode::Enter));
        let saved = citrustool::front::settings::Settings::load(&file);
        assert_eq!(saved.console.as_deref(), Some("192.168.1.30"));
        assert!(screen(&app, 160, 60).contains("Set: 192.168.1.30"));
    }

    #[test]
    fn n_makes_a_project_from_an_elf() {
        let f = fixture();
        std::fs::write(
            f.dir.path().join("hello.elf"),
            citrustool::front::testing::sample_elf(),
        )
        .unwrap();
        let mut app = app_at(f.dir.path(), &f.keys, "hello.elf");
        assert!(screen(&app, 160, 40).contains("n new project"));
        app.handle(key(KeyCode::Char('n')));
        let text = screen(&app, 160, 40);
        for label in [
            "Output", "Name", "Icon", "Banner", "RomFS", "Title ID", "Logo", "Replace",
        ] {
            assert!(text.contains(label), "{label}\n{text}");
        }
        assert!(text.contains("000400000FF3FF00"), "{text}");
        app.handle(key(KeyCode::Enter));
        assert!(f.dir.path().join("hello/citrus.toml").is_file());
        assert!(screen(&app, 160, 40).contains("Created"));
    }

    #[test]
    fn x_decompresses_code() {
        let f = fixture();
        std::fs::write(
            f.dir.path().join("code.lz"),
            citrus_core::test_support::BLZ_VECTOR,
        )
        .unwrap();
        let mut app = app_at(f.dir.path(), &f.keys, "code.lz");
        assert!(screen(&app, 160, 40).contains("x decompress"));
        app.handle(key(KeyCode::Char('x')));
        app.handle(key(KeyCode::Enter));
        assert!(f.dir.path().join("code-decompressed.bin").is_file());
        assert!(screen(&app, 160, 40).contains("decompressed"));
    }

    #[test]
    fn x_does_nothing_on_a_ticket() {
        use citrus_core::test_support::cia::{TicketSpec, build_ticket};
        let f = fixture();
        let ticket = build_ticket(&TicketSpec {
            title_id: 0x0004_0000_0005_5E00,
            ticket_version: 0x10,
            common_key_index: 0,
            encrypted_title_key: [0x5A; 16],
            ticket_id: 0,
            device_id: 0,
            account_id: 0,
        });
        std::fs::write(f.dir.path().join("t.tik"), ticket).unwrap();
        let mut app = app_at(f.dir.path(), &f.keys, "t.tik");
        assert!(!screen(&app, 160, 40).contains("x unpack"));
        app.handle(key(KeyCode::Char('x')));
        assert!(matches!(app.screen, Screen::Browser));
    }

    #[test]
    fn e_exports_a_cia() {
        let f = fixture();
        citrustool::front::testing::full_code_cia(f.dir.path(), "full.cia");
        let mut app = app_at(f.dir.path(), &f.keys, "full.cia");
        app.handle(key(KeyCode::Char('e')));
        assert!(f.dir.path().join("full.elf").is_file());
        assert!(screen(&app, 160, 40).contains("Import it in Ghidra"));
    }

    /// Types `text` into the open field after clearing `clear` characters.
    fn retype(app: &mut App, clear: usize, text: &str) {
        for _ in 0..clear {
            app.handle(key(KeyCode::Backspace));
        }
        for c in text.chars() {
            app.handle(key(KeyCode::Char(c)));
        }
        app.handle(key(KeyCode::Enter));
    }

    #[test]
    fn setup_sets_folder_and_port() {
        let f = fixture();
        let settings = tempfile::tempdir().unwrap();
        let file = settings.path().join("settings.toml");
        let mut app = app_at(f.dir.path(), &f.keys, "game.cia");
        app.settings_file = Some(file.clone());
        app.handle(key(KeyCode::Char('s')));
        app.handle(key(KeyCode::Char('f')));
        retype(&mut app, 10, "/games");
        app.handle(key(KeyCode::Char('p')));
        retype(&mut app, 10, "5001");
        let saved = citrustool::front::settings::Settings::load(&file);
        assert_eq!(saved.cia_folder, "/games");
        assert_eq!(saved.ftp_port, 5001);
        app.handle(key(KeyCode::Char('p')));
        retype(&mut app, 10, "port");
        assert!(matches!(app.status, Some(crate::app::Status::Error(_))));
        assert_eq!(app.settings.ftp_port, 5001);
    }

    #[test]
    fn jobs_pass_only_a_key_file_the_user_gave() {
        let mut app = App::new(std::env::temp_dir(), None);
        app.default_keys = true;
        assert!(
            app.key_file().is_some(),
            "Setup still shows the default key file"
        );
        assert_eq!(app.job_key_file(), None);
    }

    #[test]
    fn key_export_onto_an_existing_file_follows_the_replace_toggle() {
        let f = fixture();
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("keys-copy.txt");
        std::fs::write(&file, "old").unwrap();
        let mut app = app_at(f.dir.path(), &f.keys, "game.cia");
        app.handle(key(KeyCode::Char('s')));
        app.handle(key(KeyCode::Char('e')));
        retype(&mut app, 0, &file.display().to_string());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "old");
        assert!(!screen(&app, 160, 60).contains("--force"));
        app.handle(key(KeyCode::Esc));
        app.handle(key(KeyCode::Char('s')));
        app.handle(key(KeyCode::Char('r')));
        app.handle(key(KeyCode::Char('e')));
        retype(&mut app, 0, &file.display().to_string());
        assert_ne!(std::fs::read_to_string(&file).unwrap(), "old");
    }

    #[test]
    fn setup_exports_keys() {
        let f = fixture();
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("aes_keys.txt");
        let mut app = app_at(f.dir.path(), &f.keys, "game.cia");
        app.handle(key(KeyCode::Char('s')));
        app.handle(key(KeyCode::Char('e')));
        app.handle(key(KeyCode::Tab));
        assert!(screen(&app, 160, 60).contains("Citra"));
        retype(&mut app, 0, &file.display().to_string());
        assert!(file.is_file());
        let text = screen(&app, 160, 60);
        assert!(text.contains("Wrote"), "{text}");
        let hex_run = text
            .split(|c: char| !c.is_ascii_hexdigit())
            .any(|run| run.len() >= 32);
        assert!(!hex_run, "a key value reached the screen");
    }

    #[test]
    fn m_opens_the_mod_dialog() {
        let f = fixture();
        let mut app = app_at(f.dir.path(), &f.keys, "project/");
        assert!(screen(&app, 160, 40).contains("m mod"));
        app.handle(key(KeyCode::Char('m')));
        let text = screen(&app, 160, 40);
        assert!(text.contains("As a mod (LayeredFS)"), "{text}");
        assert!(text.contains("Send to"), "{text}");
    }

    #[test]
    fn paste_on_the_logo_row_needs_the_file_choice() {
        let f = fixture();
        std::fs::write(
            f.dir.path().join("hello.elf"),
            citrustool::front::testing::sample_elf(),
        )
        .unwrap();
        let mut app = app_at(f.dir.path(), &f.keys, "hello.elf");
        app.handle(key(KeyCode::Char('n')));
        for _ in 0..LOGO_ROW {
            app.handle(key(KeyCode::Down));
        }
        app.handle(Event::Paste("hidden.bin".into()));
        let Screen::Dialog(Dialog::New { fields, .. }) = &app.screen else {
            panic!("the New dialog");
        };
        assert_eq!(fields[LOGO_ROW].value(), "");
    }

    #[test]
    fn shift_e_replaces_an_existing_elf() {
        let f = fixture();
        citrustool::front::testing::full_code_cia(f.dir.path(), "full.cia");
        let mut app = app_at(f.dir.path(), &f.keys, "full.cia");
        let elf = f.dir.path().join("full.elf");
        std::fs::write(&elf, b"old").unwrap();
        app.handle(key(KeyCode::Char('e')));
        assert_eq!(std::fs::read(&elf).unwrap(), b"old");
        assert!(screen(&app, 160, 40).contains("E replaces it"));
        app.handle(Event::Key(KeyEvent::new(
            KeyCode::Char('E'),
            KeyModifiers::SHIFT,
        )));
        assert!(std::fs::read(&elf).unwrap().starts_with(b"\x7fELF"));
    }

    #[test]
    fn help_names_what_e_exports() {
        assert!(
            crate::app::HELP
                .iter()
                .any(|(keys, what)| *keys == "e" && what.contains("CIA or CXI"))
        );
    }
}
