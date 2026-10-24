//! CitrusTool-Text in the GUI: the text pane of the Files view (one open file, unsaved edits
//! per message) and the Text card (search, export, import), on top of `citrustool_text`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use citrustool::front::text::{count, fit_problems, save_summary};
use citrustool_text::bcfnt::FontWidths;
use citrustool_text::csv_io::{self, ImportReport, Scope};
use citrustool_text::lms::TextFile;
use citrustool_text::markup::{self, MarkupError};
use citrustool_text::measure::{Fit, measure};
use citrustool_text::profile::FileClass;
use citrustool_text::project::{TextEntry, TextProject};
use citrustool_text::search::{self, Hit, Query, SearchSummary};

use crate::state::{Form, GuiState, Status};

/// The most search hits the card lists.
pub const MAX_HITS: usize = 2000;
/// How many projects keep a text pane without unsaved edits.
const PANES: usize = 4;

/// The open text file of a pane.
#[derive(Debug, Clone)]
pub struct OpenFile {
    pub path: String,
    pub class: Option<&'static FileClass>,
    /// The file as saved on disk.
    pub file: TextFile,
    /// The file as unpacked, once it was saved.
    pub original: Option<TextFile>,
    pub part: usize,
    pub index: usize,
    /// The message list's filter.
    pub filter: String,
    /// Unsaved markup per (part, message).
    pub drafts: BTreeMap<(usize, usize), String>,
    /// What the last save or restore did.
    pub result: Option<Status>,
    /// The filtered message indices, for (filter, part).
    filtered: Option<(String, usize, Vec<usize>)>,
}

impl OpenFile {
    /// The markup of a message: its unsaved edit, or as saved.
    pub fn markup(&self, project: &TextProject, part: usize, index: usize) -> String {
        if let Some(draft) = self.drafts.get(&(part, index)) {
            return draft.clone();
        }
        markup::print(
            self.file.parts[part].messages[index].tokens(),
            project.profile,
        )
    }

    /// Takes an edit of the selected message; the saved text again is no edit.
    pub fn edit(&mut self, project: &TextProject, text: String) {
        let key = (self.part, self.index);
        let saved = markup::print(
            self.file.parts[self.part].messages[self.index].tokens(),
            project.profile,
        );
        if text == saved {
            self.drafts.remove(&key);
        } else {
            self.drafts.insert(key, text);
        }
        self.filtered = None;
    }

    /// The messages with unsaved edits.
    pub fn unsaved(&self) -> usize {
        self.drafts.len()
    }

    /// The selected message's tokens, or why its markup does not parse.
    pub fn parsed(
        &self,
        project: &TextProject,
    ) -> Result<Vec<citrustool_text::lms::Token>, MarkupError> {
        markup::parse(
            &self.markup(project, self.part, self.index),
            project.profile,
        )
    }

    /// Whether message `index` of the selected part differs from the original.
    pub fn changed(&self, index: usize) -> bool {
        if self.drafts.contains_key(&(self.part, index)) {
            return true;
        }
        let now = self.file.parts[self.part].messages[index].tokens();
        self.original
            .as_ref()
            .and_then(|o| o.parts.get(self.part))
            .and_then(|p| p.messages.get(index))
            .is_some_and(|o| o.tokens() != now)
    }

    /// The selected part's messages that match the filter (label or text).
    pub fn visible(&mut self, project: &TextProject) -> &[usize] {
        let fresh = self
            .filtered
            .as_ref()
            .is_some_and(|(f, p, _)| *f == self.filter && *p == self.part);
        if !fresh {
            let needle = self.filter.to_lowercase();
            let msbt = &self.file.parts[self.part];
            let indices = (0..msbt.messages.len())
                .filter(|&i| {
                    needle.is_empty()
                        || msbt.labels[i]
                            .as_deref()
                            .is_some_and(|l| l.to_lowercase().contains(&needle))
                        || self
                            .markup(project, self.part, i)
                            .to_lowercase()
                            .contains(&needle)
                })
                .collect();
            self.filtered = Some((self.filter.clone(), self.part, indices));
        }
        self.filtered.as_ref().map_or(&[], |(_, _, v)| v.as_slice())
    }

    /// The first line of message `index` of the selected part, for the list.
    pub fn preview(&self, project: &TextProject, index: usize) -> String {
        let text = self.markup(project, self.part, index);
        let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
        let mut line: String = first.chars().take(60).collect();
        if first.chars().count() > 60 {
            line.push('…');
        }
        line
    }
}

/// One project's text: its text files and the open one.
#[derive(Debug, Clone)]
pub struct TextPane {
    pub project: PathBuf,
    pub text: TextProject,
    /// The text files by project-relative path.
    pub entries: BTreeMap<String, TextEntry>,
    pub open: Option<OpenFile>,
    /// A file chosen while the open one has unsaved edits: waiting for Save, Discard or Cancel.
    pub leave: Option<String>,
    /// The Files tree shows only text files.
    pub only_text: bool,
    /// A file to select in the Files tree once it is read.
    pub pending_select: Option<String>,
    /// A text file that could not be read, and why.
    pub load_error: Option<(String, String)>,
    /// The file the leave question moved to, for the Files tree to select.
    pub moved: Option<String>,
    fonts: BTreeMap<String, Option<FontWidths>>,
}

impl TextPane {
    pub fn open(project: &Path) -> Result<TextPane, String> {
        let text = citrustool::front::text::open(project).map_err(|e| e.to_string())?;
        let mut pane = TextPane {
            project: project.to_path_buf(),
            text,
            entries: BTreeMap::new(),
            open: None,
            leave: None,
            only_text: false,
            pending_select: None,
            load_error: None,
            moved: None,
            fonts: BTreeMap::new(),
        };
        pane.refresh_entries();
        Ok(pane)
    }

    pub fn refresh_entries(&mut self) {
        self.entries = self
            .text
            .files()
            .into_iter()
            .map(|e| (e.path.clone(), e))
            .collect();
    }

    pub fn entry(&self, path: &str) -> Option<&TextEntry> {
        self.entries.get(path)
    }

    /// Whether choosing `path` in the Files tree has to ask first: another text file with
    /// unsaved edits is open. The question is put then.
    pub fn ask_before(&mut self, path: &str) -> bool {
        let other = self.open.as_ref().is_some_and(|o| o.path != path);
        let ask = other && self.unsaved() > 0 && self.entry(path).is_some_and(TextEntry::editable);
        if ask {
            self.leave = Some(path.to_string());
        }
        ask
    }

    pub fn unsaved(&self) -> usize {
        self.open.as_ref().map_or(0, OpenFile::unsaved)
    }

    /// Chooses the file at `path`: it opens, unless the open one has unsaved edits (then
    /// [`TextPane::leave`] asks first).
    pub fn choose(&mut self, path: &str) {
        if self.open.as_ref().is_some_and(|o| o.path == path) {
            return;
        }
        if self.unsaved() > 0 {
            self.leave = Some(path.to_string());
            return;
        }
        self.load(path);
    }

    /// Opens the file at `path` (an editable text file), dropping unsaved edits.
    pub fn load(&mut self, path: &str) {
        self.leave = None;
        if !self.entry(path).is_some_and(TextEntry::editable) {
            self.open = None;
            return;
        }
        let file = match self.text.load(path) {
            Ok(file) => file,
            Err(err) => {
                self.open = None;
                self.load_error = Some((path.to_string(), err.to_string()));
                return;
            }
        };
        self.load_error = None;
        let original = self.text.original(path).ok().flatten();
        self.open = Some(OpenFile {
            path: path.to_string(),
            class: self.text.class_of(path),
            file,
            original,
            part: 0,
            index: 0,
            filter: String::new(),
            drafts: BTreeMap::new(),
            result: None,
            filtered: None,
        });
    }

    /// The font the open file's text box is measured with.
    pub fn font(&mut self) -> Option<&FontWidths> {
        let class = self.open.as_ref()?.class?;
        let text = &self.text;
        self.fonts
            .entry(class.id.clone())
            .or_insert_with(|| text.font(class))
            .as_ref()
    }

    /// The fit check of the selected message, when its class has a text box.
    pub fn fit(&mut self) -> Option<Result<Fit, MarkupError>> {
        let open = self.open.as_ref()?;
        let text_box = open.class?.text_box.clone()?;
        let tokens = open.parsed(&self.text);
        let profile = self.text.profile;
        let font = self.font()?.clone();
        Some(tokens.map(|tokens| measure(&tokens, profile, &text_box, &font)))
    }

    /// Saves the unsaved edits; false when one does not parse (nothing is saved then).
    pub fn save(&mut self) -> bool {
        let Some(open) = self.open.as_mut() else {
            return false;
        };
        let mut file = open.file.clone();
        for (&(part, index), draft) in &open.drafts {
            match markup::parse(draft, self.text.profile) {
                Ok(tokens) => file.parts[part].messages[index].set_tokens(tokens),
                Err(err) => {
                    open.result = Some(Status::Error(format!(
                        "{} #{index}: {err}. Nothing was saved.",
                        self.text.profile.part_name(part)
                    )));
                    open.part = part;
                    open.index = index;
                    return false;
                }
            }
        }
        match self.text.save(&open.path, &file) {
            Ok(report) => {
                let mut lines = vec![format!("Saved: {}", save_summary(&report))];
                lines.extend(report.warnings.iter().cloned());
                let path = open.path.clone();
                let (part, index) = (open.part, open.index);
                self.load(&path);
                if let Some(open) = self.open.as_mut() {
                    (open.part, open.index) = (part, index);
                    open.result = Some(if report.warnings.is_empty() {
                        Status::Info(lines.join("\n"))
                    } else {
                        Status::Error(lines.join("\n"))
                    });
                }
                self.refresh_entries();
                true
            }
            Err(err) => {
                open.result = Some(Status::Error(format!("Not saved: {err}")));
                false
            }
        }
    }

    /// Drops the unsaved edits of the open file.
    pub fn discard(&mut self) {
        if let Some(open) = self.open.as_mut() {
            open.drafts.clear();
            open.filtered = None;
        }
    }

    /// Answers the leave question: save or discard, then open the chosen file; or stay.
    pub fn answer_leave(&mut self, answer: Leave) {
        let Some(target) = self.leave.take() else {
            return;
        };
        let go = match answer {
            Leave::Save => self.save(),
            Leave::Discard => true,
            Leave::Stay => false,
        };
        if go {
            self.load(&target);
            self.moved = Some(target);
        }
    }

    /// Puts the selected message of the original back (and saves the file).
    pub fn restore_message(&mut self) {
        let Some(open) = self.open.as_ref() else {
            return;
        };
        let (path, part, index) = (open.path.clone(), open.part, open.index);
        let result = self.text.restore_message(&path, part, index);
        let drafts = open.drafts.clone();
        self.load(&path);
        if let Some(open) = self.open.as_mut() {
            open.drafts = drafts;
            open.drafts.remove(&(part, index));
            (open.part, open.index) = (part, index);
            open.result = Some(match result {
                Ok(report) => Status::Info(format!("Restored: {}", save_summary(&report))),
                Err(err) => Status::Error(err.to_string()),
            });
        }
        self.refresh_entries();
    }
}

/// The answer to "the open file has unsaved edits".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leave {
    Save,
    Discard,
    Stay,
}

/// What the Text card does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextTask {
    #[default]
    Search,
    Export,
    Import,
}

/// The Text card's fields and last results.
#[derive(Debug, Clone, Default)]
pub struct TextCard {
    pub task: TextTask,
    pub query: String,
    /// A class id; all editable classes when `None`.
    pub class: Option<String>,
    pub part: Option<usize>,
    pub markup: bool,
    /// The last search: its project, hits and summary.
    pub hits: Option<(PathBuf, Vec<Hit>, SearchSummary)>,
    pub export_output: String,
    pub export_replace: bool,
    /// The last export's line.
    pub exported: Option<(PathBuf, String)>,
    pub csv: String,
    /// The last import: its project and CSV, the report, and whether it was applied.
    pub import: Option<(PathBuf, String, ImportReport, bool)>,
}

/// What a finished Text card job hands back.
#[derive(Debug, Clone)]
pub enum TextDone {
    Hits(PathBuf, Vec<Hit>, SearchSummary),
    Exported(PathBuf, String),
    Imported(PathBuf, String, ImportReport, bool),
}

impl GuiState {
    /// The project the Files view or Text card is for.
    pub fn text_project(&self) -> Option<PathBuf> {
        match &self.form {
            Some(Form::Build(request)) => Some(request.project.clone()),
            _ => None,
        }
    }

    /// The text pane of the selected project, opened when first needed.
    pub fn text_pane(&mut self) -> Option<&mut TextPane> {
        let project = self.text_project()?;
        if !self.texts.iter().any(|t| t.project == project) {
            let pane = TextPane::open(&project).ok()?;
            // panes with unsaved edits are never dropped
            while self.texts.len() >= PANES {
                let Some(old) = self.texts.iter().position(|t| t.unsaved() == 0) else {
                    break;
                };
                self.texts.remove(old);
            }
            self.texts.push(pane);
        }
        self.texts.iter_mut().find(|t| t.project == project)
    }

    /// A project and file with unsaved text edits, if any.
    pub fn unsaved_text(&self) -> Option<(PathBuf, String)> {
        self.texts.iter().find_map(|t| {
            let open = t.open.as_ref().filter(|o| o.unsaved() > 0)?;
            Some((t.project.clone(), open.path.clone()))
        })
    }

    /// Opens a search hit in the Files view.
    pub fn open_hit(&mut self, hit: &Hit) {
        self.choose_action(citrustool::front::actions::QuickAction::Files);
        let in_view = self
            .files
            .as_ref()
            .is_some_and(|f| Some(&f.project) == self.text_project().as_ref());
        if in_view && let Some(view) = self.files.as_mut() {
            view.selected = Some(hit.path.clone());
        }
        if let Some(pane) = self.text_pane() {
            pane.choose(&hit.path);
            if !in_view {
                pane.pending_select = Some(hit.path.clone());
            }
            if let Some(open) = pane.open.as_mut().filter(|o| o.path == hit.path) {
                open.part = hit.part;
                open.index = hit.index;
                open.filter.clear();
            }
        }
    }

    fn text_start(
        &mut self,
        what: String,
        f: impl FnOnce(&citrus_core::output::Cancel) -> anyhow::Result<TextDone> + Send + 'static,
    ) {
        let slot = self.text_slot.clone();
        self.text_job = true;
        self.start(what, move |cancel| {
            let done = f(cancel)?;
            let text = match &done {
                TextDone::Hits(_, hits, summary) => format!(
                    "{} in {}{}",
                    count(summary.hits, "hit", "hits"),
                    count(summary.files, "file", "files"),
                    if hits.len() < summary.hits {
                        format!(" (the first {} are listed)", hits.len())
                    } else {
                        String::new()
                    }
                ),
                TextDone::Exported(_, line) => line.clone(),
                TextDone::Imported(_, _, report, applied) => {
                    if *applied {
                        format!(
                            "Imported: {} written",
                            count(report.written.len(), "file", "files")
                        )
                    } else {
                        format!(
                            "Checked: {} change",
                            count(report.changed.len(), "message", "messages")
                        )
                    }
                }
            };
            if let Ok(mut slot) = slot.lock() {
                *slot = Some(done);
            }
            Ok(citrustool::ops::Outcome {
                text: format!("{text}\n"),
                ..Default::default()
            })
        });
    }

    /// Searches the selected project's text in the background.
    pub fn text_search(&mut self) {
        let Some(project) = self.text_project() else {
            return;
        };
        let card = &self.text_card;
        let query = Query {
            text: card.query.trim().to_string(),
            class: card.class.clone(),
            part: card.part,
            markup: card.markup,
        };
        if query.text.is_empty() {
            return;
        }
        self.text_start(
            format!("search the text for “{}”", query.text),
            move |cancel| {
                let text = citrustool::front::text::open(&project)?;
                let mut hits = Vec::new();
                let summary =
                    search::search(&text, &query, &|| cancel.is_cancelled(), &mut |hit| {
                        if hits.len() < MAX_HITS {
                            hits.push(hit);
                        }
                    });
                if summary.cancelled {
                    anyhow::bail!(citrus_core::build::BuildError::Cancelled);
                }
                Ok(TextDone::Hits(project, hits, summary))
            },
        );
    }

    /// Exports the selected project's text as CSV in the background.
    pub fn text_export(&mut self) {
        let Some(project) = self.text_project() else {
            return;
        };
        let output = PathBuf::from(self.text_card.export_output.trim());
        if output.as_os_str().is_empty() {
            return;
        }
        let scope = Scope {
            class: self.text_card.class.clone(),
            file: None,
        };
        let replace = self.text_card.export_replace;
        self.text_start("export the text".into(), move |_| {
            let text = citrustool::front::text::open(&project)?;
            let report = csv_io::export(&text, &scope, &output, replace)?;
            let mut line = format!(
                "Exported {} to {}",
                count(report.rows, "message", "messages"),
                output.display()
            );
            if !report.unreadable.is_empty() {
                line.push_str(&format!(
                    " ({} could not be read)",
                    count(report.unreadable.len(), "file", "files")
                ));
            }
            Ok(TextDone::Exported(project, line))
        });
    }

    /// Checks (or with `apply` writes) the CSV import in the background.
    pub fn text_import(&mut self, apply: bool) {
        let Some(project) = self.text_project() else {
            return;
        };
        let csv = self.text_card.csv.trim().to_string();
        if csv.is_empty() {
            return;
        }
        if apply && self.unsaved_text().is_some_and(|(p, _)| p == project) {
            self.status = Some(Status::Error(
                "Save or discard the unsaved text edits before importing".into(),
            ));
            return;
        }
        let what = if apply {
            "import the text"
        } else {
            "check the import"
        };
        self.text_start(what.into(), move |_| {
            let text = citrustool::front::text::open(&project)?;
            let report = csv_io::import(&text, Path::new(&csv), apply)?;
            Ok(TextDone::Imported(project, csv, report, apply))
        });
    }

    /// Takes a finished Text card job's result (from [`GuiState::tick`]).
    pub(crate) fn text_done(&mut self) {
        let Some(done) = self.text_slot.lock().ok().and_then(|mut s| s.take()) else {
            return;
        };
        match done {
            TextDone::Hits(project, hits, summary) => {
                self.text_card.hits = Some((project, hits, summary));
            }
            TextDone::Exported(project, line) => self.text_card.exported = Some((project, line)),
            TextDone::Imported(project, csv, report, applied) => {
                if applied {
                    // the files changed on disk: read them again
                    for pane in self.texts.iter_mut().filter(|t| t.project == project) {
                        pane.refresh_entries();
                        if let Some(path) = pane.open.as_ref().map(|o| o.path.clone()) {
                            pane.load(&path);
                        }
                    }
                    if let Some(files) = self.files.as_mut().filter(|f| f.project == project) {
                        files.stamp = None;
                    }
                }
                self.text_card.import = Some((project, csv, report, applied));
            }
        }
    }

    /// Runs the Text card's current task (its primary button).
    pub fn run_text_card(&mut self) {
        match self.text_card.task {
            TextTask::Search => self.text_search(),
            TextTask::Export => self.text_export(),
            TextTask::Import => self.text_import(false),
        }
    }
}

/// The problems of a fit, for the preview's footer.
pub fn problems(fit: &Fit) -> Vec<String> {
    fit_problems(fit)
}
