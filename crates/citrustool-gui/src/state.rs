//! The GUI's model: the folder listing, the report on show, the running action and the open
//! dialog. Drawing is in [`crate::ui`]; everything here works without a window.

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::Result;
use citrus_core::output::Cancel;
use citrustool::front::jobs::Job;
use citrustool::front::listing::{DETECT_PER_TICK, DETECT_TIME_PER_TICK, EntryKind, Listing};
use citrustool::front::requests::{BuildRequest, ExtractRequest};
use citrustool::front::summary::Summary;
use citrustool::front::tone::{Tone, exceptions, verify_tones};
use citrustool::ops::Outcome;

/// The last line of a report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResultLine {
    None,
    Verified,
    Problems(String),
    Failed(String),
}

/// A finished action's report: its notes first, then its text, then the result line.
#[derive(Debug, Clone)]
pub struct Report {
    pub title: String,
    pub notes: Vec<String>,
    pub lines: Vec<String>,
    /// The tone of each line of a verify report (empty for other reports).
    pub tones: Vec<Tone>,
    pub result: ResultLine,
    /// What the title is and where it runs (info and verify of a title).
    pub summary: Option<Summary>,
    /// The file or folder the report is about, when it is about one.
    pub subject: Option<PathBuf>,
}

impl Report {
    /// The report of an action titled `title`, from its result and the notes it made.
    pub fn new(title: String, result: Result<Outcome>, mut notes: Vec<String>) -> Report {
        let verifying = title.starts_with("verify");
        match result {
            Err(err) => Report {
                title,
                notes,
                lines: Vec::new(),
                tones: Vec::new(),
                result: ResultLine::Failed(format!("{err:#}")),
                summary: None,
                subject: None,
            },
            Ok(outcome) => {
                notes.extend(outcome.notes);
                let result = match outcome.failure {
                    Some(failure) if verifying => ResultLine::Problems(format!("{failure:#}")),
                    Some(failure) => ResultLine::Failed(format!("{failure:#}")),
                    None if verifying => ResultLine::Verified,
                    None => ResultLine::None,
                };
                let lines: Vec<String> = outcome.text.lines().map(str::to_string).collect();
                let tones = if verifying {
                    verify_tones(&lines)
                } else {
                    Vec::new()
                };
                Report {
                    title,
                    notes,
                    lines,
                    tones,
                    result,
                    summary: outcome.summary,
                    subject: None,
                }
            }
        }
    }

    /// The heading of the report pane: the title's name and the action ("game · Info") when the
    /// report has a summary, the action's own title otherwise.
    pub fn heading(&self) -> String {
        let Some(summary) = &self.summary else {
            return self.title.clone();
        };
        let verb = self.title.split(' ').next().unwrap_or_default();
        let mut chars = verb.chars();
        let verb: String = chars
            .next()
            .map(|c| c.to_uppercase().chain(chars).collect())
            .unwrap_or_default();
        format!("{} · {verb}", summary.title.name)
    }

    /// Whether line `i` is a section heading: a title report's unindented line that is not its
    /// result line.
    pub fn is_heading(&self, i: usize) -> bool {
        self.summary.is_some()
            && self.lines.get(i).is_some_and(|line| {
                !line.starts_with(' ') && !line.is_empty() && !line.starts_with("result:")
            })
    }

    /// The first warning or problem row of a verify report.
    pub fn first_exception(&self) -> Option<usize> {
        self.tones
            .iter()
            .position(|tone| matches!(tone, Tone::Warn | Tone::Error))
    }

    /// How many rows of a verify report are exceptions (warnings or problems).
    pub fn exceptions(&self) -> usize {
        exceptions(&self.tones)
    }

    /// The whole report as text, for copying.
    pub fn text(&self) -> String {
        let mut text = String::new();
        for line in self.notes.iter().chain(&self.lines) {
            text.push_str(line);
            text.push('\n');
        }
        match &self.result {
            ResultLine::None => {}
            ResultLine::Verified => text.push_str("verified\n"),
            ResultLine::Problems(problem) => text.push_str(&format!("problems found: {problem}\n")),
            ResultLine::Failed(error) => text.push_str(&format!("{error}\n")),
        }
        text
    }
}

/// A message in the status bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Info(String),
    Error(String),
}

/// An open dialog.
#[derive(Debug, Clone)]
pub enum GuiDialog {
    Extract(ExtractRequest),
    Build(BuildRequest),
}

pub struct GuiState {
    pub listing: Listing,
    pub keys: Option<PathBuf>,
    pub report: Option<Report>,
    pub dialog: Option<GuiDialog>,
    pub status: Option<Status>,
    /// Run actions on the UI thread (tests and headless use).
    pub run_now: bool,
    /// Where the report view should jump on the next frame.
    pub scroll_to: Option<ScrollTo>,
    /// The folder path as typed in the top bar.
    pub path_input: String,
    /// Scroll the folder list so that the selection is visible on the next frame.
    pub reveal_selection: bool,
    /// Light, dark or the system's choice.
    pub theme: eframe::egui::ThemePreference,
    /// Where the theme choice is remembered (none in tests).
    pub theme_file: Option<PathBuf>,
    job: Option<(Job, Instant)>,
    /// The entry the running action reports on (info and verify).
    subject: Option<PathBuf>,
    /// After the running action succeeds, select this new entry.
    select_after: Option<PathBuf>,
    /// The window was asked to close while an action ran; when.
    closing: Option<Instant>,
}

/// A jump in the report view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollTo {
    Top,
    Bottom,
    /// Line `n` as the top visible row.
    Line(usize),
}

/// How long closing waits for a cancelled action to end.
pub const CLOSE_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

impl GuiState {
    pub fn new(dir: PathBuf, keys: Option<PathBuf>) -> GuiState {
        GuiState {
            listing: Listing::new(dir),
            keys,
            report: None,
            dialog: None,
            status: None,
            run_now: false,
            scroll_to: None,
            path_input: String::new(),
            reveal_selection: true,
            theme: eframe::egui::ThemePreference::System,
            theme_file: None,
            job: None,
            subject: None,
            select_after: None,
            closing: None,
        }
    }

    /// Switches to `theme` and remembers it; a theme that cannot be remembered still applies.
    pub fn set_theme(&mut self, theme: eframe::egui::ThemePreference) {
        self.theme = theme;
        if let Some(file) = &self.theme_file
            && let Err(err) = crate::theme::save_preference(file, theme)
        {
            self.status = Some(Status::Error(format!(
                "cannot remember the theme in {}: {err}",
                file.display()
            )));
        }
    }

    /// Whether something still needs frames: a running action or files not yet detected.
    pub fn is_busy(&self) -> bool {
        self.job.is_some() || self.listing.has_pending()
    }

    /// The running action's title and how long it has run.
    pub fn running(&self) -> Option<(&str, std::time::Duration)> {
        self.job
            .as_ref()
            .map(|(job, started)| (job.what.as_str(), started.elapsed()))
    }

    /// Detects some pending entries and takes the result of a finished action.
    pub fn tick(&mut self) {
        self.listing
            .detect_pending_within(DETECT_PER_TICK, DETECT_TIME_PER_TICK);
        let Some((job, _)) = &self.job else { return };
        let Some((result, notes)) = job.poll() else {
            return;
        };
        let (job, _) = self.job.take().expect("checked above");
        match result {
            Err(err) if job.is_cancelled() && citrustool::is_cancelled(&err) => {
                self.select_after = None;
                self.status = Some(Status::Info(format!("{}: cancelled", job.what)));
            }
            Err(err) => {
                self.select_after = None;
                self.status = Some(Status::Error(format!("{}: failed", job.what)));
                let mut report = Report::new(job.what, Err(err), notes);
                report.subject = self.subject.take();
                self.report = Some(report);
            }
            Ok(outcome) => {
                self.status = None;
                self.reselect();
                let mut report = Report::new(job.what, Ok(outcome), notes);
                report.subject = self.subject.take();
                self.report = Some(report);
            }
        }
    }

    /// Starts `f` as the running action, titled `what`. Nothing starts while one runs.
    pub fn start(
        &mut self,
        what: impl Into<String>,
        f: impl FnOnce(&Cancel) -> Result<Outcome> + Send + 'static,
    ) {
        if self.job.is_some() {
            return;
        }
        let what = what.into();
        let job = if self.run_now {
            Job::now(what, f)
        } else {
            Job::spawn(what, f)
        };
        self.job = Some((job, Instant::now()));
        self.tick();
    }

    /// The window was asked to close: cancel the running action and close once it has ended.
    pub fn request_close(&mut self) {
        self.cancel();
        self.closing.get_or_insert_with(Instant::now);
    }

    /// Whether a close was requested.
    pub fn is_closing(&self) -> bool {
        self.closing.is_some()
    }

    /// Whether the window may close now: no action runs, or the cancelled one did not end in
    /// [`CLOSE_WAIT`].
    pub fn can_close(&self) -> bool {
        self.job.is_none()
            || self
                .closing
                .is_some_and(|since| since.elapsed() > CLOSE_WAIT)
    }

    pub fn cancel(&mut self) {
        if let Some((job, _)) = &self.job {
            job.cancel();
        }
    }

    /// What can be done with the selection: (info, verify, extract, build).
    pub fn enabled(&self) -> (bool, bool, bool, bool) {
        let idle = self.job.is_none();
        match self.listing.selected().map(|e| &e.kind) {
            Some(EntryKind::Title(_)) => (idle, idle, idle, false),
            Some(EntryKind::Project) => (idle, false, false, idle),
            _ => (false, false, false, false),
        }
    }

    /// Info of the selected title, or the manifest of the selected project.
    pub fn info(&mut self) {
        self.listing.resolve_selected();
        let Some(entry) = self.listing.selected().cloned() else {
            return;
        };
        let keys = self.keys.clone();
        if self.job.is_none() {
            self.subject = Some(entry.path.clone());
        }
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

    /// Verify of the selected title.
    pub fn verify(&mut self) {
        self.listing.resolve_selected();
        let Some(entry) = self.listing.selected().cloned() else {
            return;
        };
        if let EntryKind::Title(_) = entry.kind {
            let keys = self.keys.clone();
            if self.job.is_none() {
                self.subject = Some(entry.path.clone());
            }
            self.start(format!("verify {}", entry.name), move |cancel| {
                citrustool::ops::verify(&entry.path, keys.as_deref(), cancel)
            });
        }
    }

    /// Opens the extract dialog for the selected title.
    pub fn extract_dialog(&mut self) {
        self.listing.resolve_selected();
        if let Some(entry) = self.listing.selected()
            && let EntryKind::Title(_) = entry.kind
        {
            self.dialog = Some(GuiDialog::Extract(ExtractRequest::new(&entry.path)));
        }
    }

    /// Opens the build dialog for the selected project.
    pub fn build_dialog(&mut self) {
        if let Some(entry) = self.listing.selected()
            && let EntryKind::Project = entry.kind
        {
            match BuildRequest::new(&entry.path) {
                Ok(request) => self.dialog = Some(GuiDialog::Build(request)),
                Err(err) => self.status = Some(Status::Error(format!("{err:#}"))),
            }
        }
    }

    /// Runs the open dialog's action; a relative output is taken in the browsed folder, and the
    /// new entry is selected when it succeeds.
    pub fn run_dialog(&mut self) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        let dir = self.listing.dir.clone();
        let (output, (what, action)) = match &dialog {
            GuiDialog::Extract(request) => (
                request.output_in(&dir),
                request.action(self.keys.clone(), &dir),
            ),
            GuiDialog::Build(request) => (
                request.output_in(&dir),
                request.action(self.keys.clone(), &dir),
            ),
        };
        self.select_after = Some(output);
        self.subject = None;
        self.start(what, action);
    }

    /// The key status of the key file in use.
    pub fn keys_status(&mut self) {
        if self.job.is_none() {
            self.subject = None;
        }
        let keys = self.keys.clone();
        self.start("key status", move |_| {
            citrustool::ops::keys_status(keys.as_deref())
        });
    }

    /// Lists the folder again and selects what the last action wrote, if it is there.
    fn reselect(&mut self) {
        self.reveal_selection = true;
        let keep = self.listing.selected().map(|e| e.name.clone());
        let Some(path) = self.select_after.take() else {
            self.listing.refresh_at(keep.as_deref());
            return;
        };
        if path.parent() != Some(self.listing.dir.as_path()) {
            self.listing.refresh_at(keep.as_deref());
            return;
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        for candidate in [format!("{name}/"), name] {
            self.listing.refresh_at(Some(&candidate));
            if self.listing.selected().is_some_and(|e| e.name == candidate) {
                return;
            }
        }
        self.listing.refresh_at(keep.as_deref());
    }

    /// Opens the folder `dir`.
    pub fn open(&mut self, dir: PathBuf) {
        self.reveal_selection = true;
        self.listing.dir = dir;
        self.listing.refresh_at(None);
    }

    /// The selected entry: opens a folder or project, goes up for `..`.
    pub fn activate(&mut self, index: usize) {
        self.reveal_selection = true;
        self.listing.selected = index.min(self.listing.entries.len().saturating_sub(1));
        if let Err(message) = self.listing.enter() {
            self.status = Some(Status::Error(message));
        }
    }

    /// Opens the folder typed in the top bar; a path that is no folder is an error.
    pub fn open_typed(&mut self) {
        let path = PathBuf::from(self.path_input.trim());
        if path.is_dir() {
            self.open(path);
        } else {
            self.status = Some(Status::Error(format!("{} is not a folder", path.display())));
        }
    }

    /// A path dropped on the window: a folder is opened, a file is selected in its folder. While
    /// a dialog is open, drops are ignored: its relative output depends on the folder.
    pub fn drop_path(&mut self, path: &Path) {
        if self.dialog.is_some() {
            self.status = Some(Status::Info(
                "close the dialog before dropping files".to_string(),
            ));
            return;
        }
        self.reveal_selection = true;
        if path.is_dir() {
            self.open(path.to_path_buf());
            return;
        }
        if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
            self.listing.dir = parent.to_path_buf();
            self.listing.refresh_at(Some(&name.to_string_lossy()));
            self.listing.resolve_selected();
        }
    }

    /// Goes to the parent folder.
    pub fn up(&mut self) {
        self.reveal_selection = true;
        if let Some(parent) = self.listing.dir.parent().map(Path::to_path_buf) {
            let child = self
                .listing
                .dir
                .file_name()
                .map(|n| format!("{}/", n.to_string_lossy()));
            self.listing.dir = parent;
            self.listing.refresh_at(child.as_deref());
        }
    }
}

/// The largest manifest shown.
const MAX_MANIFEST: u64 = 1024 * 1024;

/// A project's `citrus.toml` as a report.
fn manifest_text(project: &Path) -> Result<Outcome> {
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
