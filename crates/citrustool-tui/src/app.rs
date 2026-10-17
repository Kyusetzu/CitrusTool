//! The TUI's state machine: what is on screen, and how keys change it.

use std::path::PathBuf;
use std::time::Instant;

use anyhow::Result;
use citrus_core::output::Cancel;
use citrustool::ops::Outcome;
use ratatui::Frame;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Clear, Paragraph};

use crate::browser::{Browser, Draw, EntryKind};
use crate::dialog::Dialog;
use crate::worker::Job;

/// The smallest terminal the layout is drawn in.
pub const MIN_WIDTH: u16 = 40;
/// Tall enough for the help overlay.
pub const MIN_HEIGHT: u16 = HELP.len() as u16 + 2;

/// The keys, for the help overlay.
/// The width of the help's key column.
const HELP_KEYS_WIDTH: usize = 20;

pub const HELP: &[(&str, &str)] = &[
    ("Up/Down, PgUp/PgDn", "move or scroll"),
    ("Enter", "open the selected folder"),
    ("i", "info of the selected title or project"),
    ("v", "verify the selected title"),
    ("x", "extract the selected title into a project"),
    ("b", "build the selected project"),
    ("k", "key status"),
    ("Esc", "back, or cancel the running action"),
    ("Ctrl-C", "cancel the running action, or quit"),
    ("?", "this help"),
    ("q", "quit"),
];

/// What the main area shows.
pub enum Screen {
    Browser,
    Report {
        title: String,
        outcome: std::result::Result<Outcome, String>,
        /// The report's lines, built once.
        lines: Vec<Line<'static>>,
        scroll: usize,
    },
    Running {
        what: String,
        started: Instant,
    },
    Dialog(Dialog),
}

impl Screen {
    /// A report of `outcome`, its lines built once.
    pub fn report(title: String, outcome: std::result::Result<Outcome, String>) -> Screen {
        let lines = crate::report::lines(&title, &outcome);
        Screen::Report {
            title,
            outcome,
            lines,
            scroll: 0,
        }
    }
}

/// A message in the status line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Info(String),
    Error(String),
}

pub struct App {
    pub browser: Browser,
    pub keys: Option<PathBuf>,
    pub screen: Screen,
    pub status: Option<Status>,
    pub help: bool,
    /// Run actions on the UI thread (tests and headless use).
    pub run_now: bool,
    /// Set by SIGINT, SIGTERM or SIGHUP: cancel the running action, then quit.
    pub terminate: Cancel,
    job: Option<Job>,
    quit: bool,
    /// After the running action succeeds, select this new entry in the browser.
    select_after: Option<PathBuf>,
    /// The report's visible height and line count at the last draw, for paging.
    view: std::cell::Cell<(usize, usize)>,
}

impl App {
    pub fn new(dir: PathBuf, keys: Option<PathBuf>) -> App {
        App {
            browser: Browser::new(dir),
            keys,
            screen: Screen::Browser,
            status: None,
            help: false,
            run_now: false,
            terminate: Cancel::default(),
            job: None,
            quit: false,
            select_after: None,
            view: std::cell::Cell::new((0, 0)),
        }
    }

    pub fn should_quit(&self) -> bool {
        self.quit
    }

    pub fn is_running(&self) -> bool {
        self.job.is_some()
    }

    /// Starts `f` as the running action, titled `what`.
    pub fn start(
        &mut self,
        what: impl Into<String>,
        f: impl FnOnce(&Cancel) -> Result<Outcome> + Send + 'static,
    ) {
        let what = what.into();
        let job = if self.run_now {
            Job::now(what.clone(), f)
        } else {
            Job::spawn(what.clone(), f)
        };
        self.job = Some(job);
        self.screen = Screen::Running {
            what,
            started: Instant::now(),
        };
        self.tick();
    }

    /// Takes the result of a finished action; after a termination signal, cancels it and quits
    /// once it has ended.
    pub fn tick(&mut self) {
        self.browser.detect_pending_within(
            citrustool::front::listing::DETECT_PER_TICK,
            citrustool::front::listing::DETECT_TIME_PER_TICK,
        );
        if self.terminate.is_cancelled() {
            match &self.job {
                Some(job) => job.cancel(),
                None => {
                    self.quit = true;
                    return;
                }
            }
        }
        let Some(job) = &self.job else { return };
        let Some((result, notes)) = job.poll() else {
            return;
        };
        let job = self.job.take().expect("checked above");
        match result {
            Err(err) if job.is_cancelled() && citrustool::is_cancelled(&err) => {
                self.select_after = None;
                self.screen = Screen::Browser;
                self.status = Some(Status::Info(format!("{}: cancelled", job.what)));
            }
            Err(err) => {
                self.select_after = None;
                self.status = Some(Status::Error(format!("{}: failed", job.what)));
                let mut text = notes.join("\n");
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&format!("{err:#}"));
                self.screen = Screen::report(job.what, Err(text));
            }
            Ok(mut outcome) => {
                outcome.notes.splice(0..0, notes);
                self.status = None;
                self.reselect();
                self.screen = Screen::report(job.what, Ok(outcome));
            }
        }
    }

    pub fn handle(&mut self, event: Event) {
        if let Event::Paste(text) = &event {
            // a paste only ever types into a dialog's text field; its newlines never run anything
            if self.job.is_none()
                && let Screen::Dialog(dialog) = &mut self.screen
            {
                dialog.paste(text);
            }
            return;
        }
        let Event::Key(key) = event else { return };
        if key.kind != KeyEventKind::Press {
            return;
        }
        if is_ctrl_c(&key) {
            match &self.job {
                Some(job) => job.cancel(),
                None => self.quit = true,
            }
            return;
        }
        if self.help {
            self.help = false;
            return;
        }
        if let Some(job) = &self.job {
            if key.code == KeyCode::Esc {
                job.cancel();
            }
            return;
        }
        if let Screen::Dialog(dialog) = &mut self.screen {
            match key.code {
                KeyCode::Esc => self.screen = Screen::Browser,
                KeyCode::Enter => self.run_dialog(),
                _ => dialog.handle(key),
            }
            return;
        }
        match key.code {
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char('q') if matches!(self.screen, Screen::Browser) => self.quit = true,
            KeyCode::Esc => self.back(),
            KeyCode::Char('k') => {
                let keys = self.keys.clone();
                self.start("key status", move |_| {
                    citrustool::ops::keys_status(keys.as_deref())
                });
            }
            _ => self.handle_screen(key),
        }
    }

    /// `i`: the info report of the selected title, or the manifest of the selected project.
    fn info(&mut self) {
        let Some(entry) = self.browser.selected().cloned() else {
            return;
        };
        let keys = self.keys.clone();
        match entry.kind {
            EntryKind::Title(_) => self.start(format!("info {}", entry.name), move |_| {
                citrustool::ops::info(&entry.path, keys.as_deref())
            }),
            EntryKind::Project => self.start(format!("info {}", entry.name), move |_| {
                manifest_text(&entry.path)
            }),
            _ => {}
        }
    }

    /// `v`: the verify report of the selected title.
    fn verify(&mut self) {
        let Some(entry) = self.browser.selected().cloned() else {
            return;
        };
        if let EntryKind::Title(_) = entry.kind {
            let keys = self.keys.clone();
            self.start(format!("verify {}", entry.name), move |cancel| {
                citrustool::ops::verify(&entry.path, keys.as_deref(), cancel)
            });
        }
    }

    /// Enter in a dialog: start its action.
    fn run_dialog(&mut self) {
        let Screen::Dialog(dialog) = &self.screen else {
            return;
        };
        let output = dialog.output_in(&self.browser.dir);
        self.select_after = Some(output);
        let (what, action) = dialog.action(self.keys.clone(), &self.browser.dir);
        self.start(what, action);
    }

    /// Lists the browser's folder again and selects what the last action wrote, if it is there.
    fn reselect(&mut self) {
        let Some(path) = self.select_after.take() else {
            let keep = self.browser.selected().map(|e| e.name.clone());
            self.browser.refresh_at(keep.as_deref());
            return;
        };
        if path.parent() == Some(self.browser.dir.as_path()) {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let as_folder = format!("{name}/");
            let keep = self.browser.selected().map(|e| e.name.clone());
            self.browser.refresh_at(Some(&as_folder));
            if self.browser.selected().map(|e| e.name.as_str()) != Some(as_folder.as_str()) {
                self.browser.refresh_at(Some(&name));
                if self.browser.selected().map(|e| e.name.as_str()) != Some(name.as_str()) {
                    self.browser.refresh_at(keep.as_deref());
                }
            }
        }
    }

    fn back(&mut self) {
        match self.screen {
            Screen::Browser => {}
            _ => self.screen = Screen::Browser,
        }
    }

    fn handle_screen(&mut self, key: KeyEvent) {
        if let Screen::Browser = self.screen {
            self.browser.resolve_selected();
            match key.code {
                KeyCode::Down => self.browser.move_by(1),
                KeyCode::Up => self.browser.move_by(-1),
                KeyCode::PageDown => self.browser.move_by(10),
                KeyCode::PageUp => self.browser.move_by(-10),
                KeyCode::Home => self.browser.home(),
                KeyCode::End => self.browser.end(),
                KeyCode::Enter => {
                    self.status = match self.browser.enter() {
                        Ok(()) => None,
                        Err(message) => Some(Status::Error(message)),
                    }
                }
                KeyCode::Char('i') => self.info(),
                KeyCode::Char('v') => self.verify(),
                KeyCode::Char('x') => {
                    if let Some(entry) = self.browser.selected()
                        && let EntryKind::Title(_) = entry.kind
                    {
                        self.screen = Screen::Dialog(Dialog::extract(&entry.path));
                    }
                }
                KeyCode::Char('b') => {
                    if let Some(entry) = self.browser.selected()
                        && let EntryKind::Project = entry.kind
                    {
                        match Dialog::build(&entry.path) {
                            Ok(dialog) => self.screen = Screen::Dialog(dialog),
                            Err(err) => self.status = Some(Status::Error(format!("{err:#}"))),
                        }
                    }
                }
                _ => {}
            }
            return;
        }
        if let Screen::Report { scroll, .. } = &mut self.screen {
            let (height, total) = self.view.get();
            let last = total.saturating_sub(height);
            let page = height.saturating_sub(1).max(1);
            *scroll = match key.code {
                KeyCode::Down => scroll.saturating_add(1),
                KeyCode::Up => scroll.saturating_sub(1),
                KeyCode::PageDown => scroll.saturating_add(page),
                KeyCode::PageUp => scroll.saturating_sub(page),
                KeyCode::Home => 0,
                KeyCode::End => last,
                _ => *scroll,
            }
            .min(last);
        }
    }

    pub fn draw(&self, frame: &mut Frame) {
        let area = frame.area();
        if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
            frame.render_widget(
                Paragraph::new(format!(
                    "terminal too small (needs {MIN_WIDTH}x{MIN_HEIGHT})"
                )),
                area,
            );
            return;
        }
        let [main, status] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(area);
        match &self.screen {
            Screen::Browser => self.browser.draw(frame, main),
            Screen::Running { what, started } => {
                let text = format!("{what} … {}s\n\nEsc cancels", started.elapsed().as_secs());
                frame.render_widget(
                    Paragraph::new(text).block(Block::bordered().title(" working ")),
                    main,
                );
            }
            Screen::Report {
                title,
                lines,
                scroll,
                ..
            } => crate::report::draw(frame, main, title, lines, *scroll, &self.view),
            Screen::Dialog(dialog) => {
                self.browser.draw(frame, main);
                dialog.draw(frame, main);
            }
        }
        let line = match &self.status {
            Some(Status::Info(text)) => Line::from(text.clone()),
            Some(Status::Error(text)) => Line::styled(text.clone(), Style::new().fg(Color::Red)),
            None => Line::from(format!(
                "? help  q quit  keys: {}",
                self.keys
                    .as_ref()
                    .map_or_else(|| "default".to_string(), |path| path.display().to_string())
            )),
        };
        frame.render_widget(Paragraph::new(line), status);
        if self.help {
            draw_help(frame, area);
        }
    }
}

/// The largest manifest shown.
const MAX_MANIFEST: u64 = 1024 * 1024;

/// A project's `citrus.toml` as a report.
fn manifest_text(project: &std::path::Path) -> Result<Outcome> {
    use std::io::Read;
    let path = project.join(citrus_core::project::MANIFEST);
    let mut text = String::new();
    citrus_core::io::open_regular(&path)
        .and_then(|file| file.take(MAX_MANIFEST).read_to_string(&mut text))
        .map_err(|err| anyhow::anyhow!("cannot read {}: {err}", path.display()))?;
    Ok(Outcome {
        text,
        notes: Vec::new(),
        failure: None,
        summary: None,
    })
}

fn is_ctrl_c(key: &KeyEvent) -> bool {
    key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL)
}

fn draw_help(frame: &mut Frame, area: Rect) {
    // as wide as the longest line plus the border, but never wider than the terminal
    let longest = HELP
        .iter()
        .map(|(_, what)| HELP_KEYS_WIDTH + 1 + what.chars().count())
        .max()
        .unwrap_or(0);
    let width = (longest as u16 + 2).min(area.width);
    let height = (HELP.len() as u16 + 2).min(area.height);
    let popup = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    let lines: Vec<Line> = HELP
        .iter()
        .map(|(keys, what)| Line::from(format!("{keys:<HELP_KEYS_WIDTH$} {what}")))
        .collect();
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(lines).block(Block::bordered().title(" keys ")),
        popup,
    );
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use std::time::Duration;

    pub(crate) fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    pub(crate) fn ctrl_c() -> Event {
        Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL))
    }

    /// The screen as text, after drawing `app` at `width`×`height`.
    pub(crate) fn screen(app: &App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let mut text = String::new();
        for y in 0..height {
            for x in 0..width {
                text.push_str(buffer[(x, y)].symbol());
            }
            text.push('\n');
        }
        text
    }

    fn wait_until_done(app: &mut App) {
        for _ in 0..400 {
            app.tick();
            if !app.is_running() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the job did not end");
    }

    fn waiting_job(cancel: &Cancel) -> Result<Outcome> {
        while !cancel.is_cancelled() {
            std::thread::sleep(Duration::from_millis(2));
        }
        Err(citrus_core::build::BuildError::Cancelled.into())
    }

    #[test]
    fn real_error_after_esc_is_shown() {
        let mut app = App::new(".".into(), None);
        app.start("failing", |cancel: &Cancel| {
            while !cancel.is_cancelled() {
                std::thread::sleep(Duration::from_millis(2));
            }
            anyhow::bail!("the output exists")
        });
        app.handle(key(KeyCode::Esc));
        wait_until_done(&mut app);
        match &app.screen {
            Screen::Report {
                outcome: Err(text), ..
            } => assert!(text.contains("the output exists")),
            _ => panic!("the error is not shown"),
        }
    }

    #[test]
    fn cancelled_job_clears_the_pending_selection() {
        let mut app = App::new(".".into(), None);
        app.select_after = Some("somewhere/new".into());
        app.start("waiting", waiting_job);
        app.handle(key(KeyCode::Esc));
        wait_until_done(&mut app);
        assert!(app.select_after.is_none());
    }

    #[test]
    fn q_quits_from_the_browser() {
        let mut app = App::new(".".into(), None);
        app.handle(key(KeyCode::Char('q')));
        assert!(app.should_quit());
    }

    #[test]
    fn esc_cancels_a_running_job() {
        let mut app = App::new(".".into(), None);
        app.start("waiting", waiting_job);
        assert!(app.is_running());
        app.handle(key(KeyCode::Esc));
        wait_until_done(&mut app);
        assert!(matches!(app.screen, Screen::Browser));
        assert_eq!(app.status, Some(Status::Info("waiting: cancelled".into())));
        assert!(!app.should_quit());
    }

    #[test]
    fn ctrl_c_cancels_then_quits() {
        let mut app = App::new(".".into(), None);
        app.start("waiting", waiting_job);
        app.handle(ctrl_c());
        wait_until_done(&mut app);
        assert!(!app.should_quit());
        app.handle(ctrl_c());
        assert!(app.should_quit());
    }

    #[test]
    fn worker_panic_becomes_an_error() {
        let mut app = App::new(".".into(), None);
        app.start("boom", |_| panic!("kaputt"));
        wait_until_done(&mut app);
        assert!(matches!(app.status, Some(Status::Error(_))));
        match &app.screen {
            Screen::Report {
                outcome: Err(text), ..
            } => assert!(text.contains("kaputt"), "{text}"),
            _ => panic!("no error report"),
        }
        assert!(!app.should_quit());
    }

    #[test]
    fn help_overlay_lists_the_keys() {
        let mut app = App::new(".".into(), None);
        app.handle(key(KeyCode::Char('?')));
        let text = screen(&app, 80, 24);
        for keys in ["q", "Esc", "Enter", "i ", "x ", "b ", "v ", "k ", "Ctrl-C"] {
            assert!(text.contains(keys), "{keys}\n{text}");
        }
        for (_, what) in HELP {
            assert!(text.contains(what), "{what}\n{text}");
        }
        app.handle(key(KeyCode::Char('x')));
        assert!(!app.help);
    }

    #[test]
    fn termination_cancels_then_quits() {
        let mut app = App::new(".".into(), None);
        app.start("waiting", waiting_job);
        app.terminate.cancel();
        wait_until_done(&mut app);
        app.tick();
        assert!(app.should_quit());
    }

    #[test]
    fn notes_of_an_action_reach_its_report() {
        for run_now in [true, false] {
            let mut app = App::new(".".into(), None);
            app.run_now = run_now;
            app.start("noting", |_| {
                citrustool::notes::note("note: from the action");
                Ok(Outcome {
                    text: "done".into(),
                    notes: Vec::new(),
                    failure: None,
                    summary: None,
                })
            });
            wait_until_done(&mut app);
            let text = screen(&app, 80, 24);
            assert!(
                text.contains("note: from the action") && text.contains("done"),
                "{text}"
            );
            app.handle(key(KeyCode::Esc));
            app.start("noting then failing", |_| {
                citrustool::notes::note("note: before the error");
                anyhow::bail!("broken")
            });
            wait_until_done(&mut app);
            let text = screen(&app, 80, 24);
            assert!(
                text.contains("note: before the error") && text.contains("broken"),
                "{text}"
            );
        }
    }

    #[test]
    fn info_status_is_not_a_warning_colour() {
        let mut app = App::new(".".into(), None);
        app.status = Some(Status::Info("just so you know".into()));
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer();
        let cell = (0..80)
            .flat_map(|x| (0..24).map(move |y| (x, y)))
            .find(|&(x, y)| buffer[(x, y)].symbol() == "j")
            .map(|at| buffer[at].clone())
            .unwrap();
        assert_eq!(cell.fg, ratatui::style::Color::Reset);
    }

    #[test]
    fn help_fits_the_smallest_terminal() {
        let mut app = App::new(".".into(), None);
        app.handle(key(KeyCode::Char('?')));
        let text = screen(&app, MIN_WIDTH, MIN_HEIGHT);
        assert!(
            text.contains("quit") && text.contains("this help"),
            "{text}"
        );
    }
}
