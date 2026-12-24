//! The GUI's model: the folder listing, the report on show, the running action and the open
//! workbench form. Drawing is in [`crate::ui`]; everything here works without a window.

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::Result;
use citrus_core::output::Cancel;
use citrustool::deliver::Progress;
use citrustool::deliver::places::{PlacesEnv, find_azahar, find_sd_cards};
use citrustool::front::actions::{QuickAction, quick_actions};
use citrustool::front::guide::ModPreview;
use citrustool::front::guide::{self, Target};
use citrustool::front::jobs::Job;
use citrustool::front::listing::extractable;
use citrustool::front::listing::{DETECT_PER_TICK, DETECT_TIME_PER_TICK, EntryKind, Listing};
use citrustool::front::requests::{
    BuildRequest, DecompressRequest, ExportElfRequest, ExtractRequest, KeysExportRequest,
    NewRequest, SendChoice, SendRequest,
};
use citrustool::front::settings::{ModDestination, Settings};
use citrustool::front::setup;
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
                result: ResultLine::Failed(setup::for_front_ends(&err)),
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

impl Status {
    /// This one and then `other`; an error where one of them is.
    fn and(self, other: Status) -> Status {
        let wrong = matches!(self, Status::Error(_)) || matches!(other, Status::Error(_));
        let text = |s| match s {
            Status::Info(text) | Status::Error(text) => text,
        };
        let both = format!("{}. {}", text(self), text(other));
        if wrong {
            Status::Error(both)
        } else {
            Status::Info(both)
        }
    }
}

/// The workbench form of the selection: unpacking a title or building a project.
#[derive(Debug, Clone)]
pub enum Form {
    Unpack(ExtractRequest),
    Build(BuildRequest),
    /// A project whose manifest cannot be read: why it cannot be built.
    Broken {
        project: PathBuf,
        error: String,
    },
    /// A homebrew ELF that can become a project.
    New(NewRequest),
    /// Compressed code that can be decompressed.
    Decompress(DecompressRequest),
    /// A file that is only inspected (TMD, ticket, …).
    Inspect(PathBuf),
}

impl Form {
    /// The title file or project folder the form is for.
    pub fn subject(&self) -> &Path {
        match self {
            Form::Unpack(request) => &request.source,
            Form::Build(request) => &request.project,
            Form::Broken { project, .. } => project,
            Form::New(request) => &request.elf,
            Form::Decompress(request) => &request.input,
            Form::Inspect(path) => path,
        }
    }
}

/// What the workbench shows for the selection: its job card, or the report of Info or Verify.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Pane {
    #[default]
    Job,
    Report,
}

impl BuiltKind {
    /// The card that shows this result.
    pub fn card(self) -> Option<QuickAction> {
        Some(match self {
            BuiltKind::File | BuiltKind::New => QuickAction::Build,
            BuiltKind::Mod => QuickAction::Mod,
            BuiltKind::Elf => QuickAction::Elf,
            BuiltKind::Plain => QuickAction::Decompress,
        })
    }
}

/// What a finished card action produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltKind {
    /// An installable file (CIA, CCI, NCCH).
    File,
    /// A mod sent to a destination.
    Mod,
    /// The project's code as an ELF.
    Elf,
    /// A project made from an ELF.
    New,
    /// Another file written (decompressed code).
    Plain,
}

/// A finished build: where its result went and what it was built for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Built {
    pub project: PathBuf,
    /// The file or folder written; empty for a mod sent over FTP.
    pub output: PathBuf,
    pub target: Option<Target>,
    pub kind: BuiltKind,
    /// Where a mod went.
    pub destination: Option<ModDestination>,
    /// The action's report text, line by line (filled in when it ends).
    pub lines: Vec<String>,
}

/// A destination holds a mod CitrusTool may only replace after the user agreed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confirm {
    pub text: String,
    /// The project whose mod the question is about; the answer only counts for it.
    pub project: PathBuf,
    /// The destination and output it asked about; the answer only counts for them.
    pub destination: Option<ModDestination>,
    pub output: String,
}

/// A build of a CCI would overwrite the data after its last partition; it goes on only without it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropTailAsk {
    /// The tail's length.
    pub bytes: u64,
    /// The project and output the build was for; the answer only counts for them.
    pub project: PathBuf,
    pub output: String,
}

impl DropTailAsk {
    pub fn text(&self) -> String {
        format!(
            "The data after the last partition ({} bytes) would be overwritten. Build without it?",
            self.bytes
        )
    }
}

/// A settings sheet of the CitrusTool menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sheet {
    Keys,
    Console,
    Emulator,
    Appearance,
    Shortcuts,
    About,
}

/// The sheets in the order the menu and the settings' list of pages show them.
pub const SHEETS: [Sheet; 6] = [
    Sheet::Appearance,
    Sheet::Keys,
    Sheet::Console,
    Sheet::Emulator,
    Sheet::Shortcuts,
    Sheet::About,
];

/// The state of the key file in use, as the top bar shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyStatus {
    /// It reads and holds this many keys.
    Ready(usize),
    /// There is none (yet).
    Missing,
    /// It exists but cannot be read or holds no keys.
    Broken,
}

/// How many changed files step 2 lists, so how many get their undo owner read.
pub const UNDO_LISTED: usize = 8;

/// The Files sub-module's data for one project.
#[derive(Debug, Clone)]
pub struct FilesView {
    pub project: PathBuf,
    /// The newest modification time under the project when it was read.
    pub stamp: Option<std::time::SystemTime>,
    pub tree: Vec<citrustool::front::files::FileNode>,
    /// The tree with only what changed (computed once).
    pub changes: Vec<citrustool::front::files::FileNode>,
    /// How many files changed (computed once).
    pub changed: usize,
    pub only_changes: bool,
    /// How many files of each category the project has (computed once).
    pub counts: std::collections::BTreeMap<citrustool::front::kinds::Category, usize>,
    /// The first changed files CitrusTool can undo (computed once; step 2 lists no more).
    pub undoable: std::collections::BTreeSet<String>,
    /// The category the tree is filtered to, if any.
    pub show: Option<citrustool::front::kinds::Category>,
    /// The categories of the project's files, for the filter (computed once).
    pub categories: Vec<citrustool::front::kinds::Category>,
    /// The files CitrusTool-Texture edits (project-relative).
    pub texture_files: std::collections::BTreeSet<String>,
    /// The archives with layouts (project-relative).
    pub layout_files: std::collections::BTreeSet<String>,
    /// The files CitrusTool-Audio edits (project-relative).
    pub audio_files: std::collections::BTreeSet<String>,
    /// The files with 3D models CitrusTool-Model shows (project-relative).
    pub model_files: std::collections::BTreeSet<String>,
    /// The CGFX files without a model, which hold what models use (project-relative).
    pub support_files: std::collections::BTreeSet<String>,
    /// The plain text files (project-relative).
    pub plain_files: std::collections::BTreeSet<String>,
    /// The selected file's project-relative path.
    pub selected: Option<String>,
    /// Each file's lower-cased name with its path, for the search (computed once).
    pub file_names: Vec<(String, String)>,
    /// How many files the project has (computed once).
    pub file_count: usize,
    /// The project's GARC archives (project-relative), in tree order.
    pub archives: Vec<String>,
    /// The project's files that are containers of any kind (GARC, pack, SARC, NARC, DARC, plain
    /// or packed), in tree order: the Archives card's choices (shared, the card reads them every
    /// frame).
    pub containers: std::sync::Arc<Vec<String>>,
    /// The archives whose entries' kinds are read in this view.
    pub kinds_read: std::collections::BTreeSet<String>,
    /// What could not be read of an archive's entries, by archive.
    pub archive_problems: std::collections::BTreeMap<String, String>,
    /// The archives' keys while their kind caches fit (the next files read updates a cache for
    /// a write of one of their members).
    pub kinds_keys: std::collections::BTreeMap<String, citrustool::front::archives::KindsKey>,
    /// The MSBT entries of archives, with their size and whether they changed: CitrusTool-Text
    /// opens them.
    pub text_members: std::collections::BTreeMap<String, (u64, bool)>,
    /// How many files on disk the texture, audio and model tools take (the sets above take
    /// archive entries too; the cards work on files).
    pub own_files: (usize, usize, usize),
}

/// What the explorer's tree was filtered for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExplorerKey {
    pub project: PathBuf,
    pub stamp: Option<std::time::SystemTime>,
    pub changed: usize,
    pub only_changes: bool,
    pub query: String,
    /// The chip's category.
    pub show: Option<citrustool::front::kinds::Category>,
    /// The text pane's file count and whether its search through archives is done.
    pub texts: Option<(usize, bool)>,
    /// How many archive reads arrived: their entries' kinds are in the tree.
    pub archives: u64,
}

/// The top bar's search: the typed text, whether its result list is open, and the highlighted hit.
#[derive(Debug, Default, Clone)]
pub struct Search {
    pub text: String,
    pub open: bool,
    pub cursor: usize,
}

/// One search result: an entry of the folder list, a quick action of the selection, or a file of
/// the selected project (project-relative) once its files are read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hit {
    Entry(usize),
    Action(QuickAction),
    File(String),
}

/// A way out of the file view, taken once unsaved text edits are answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Exit {
    /// Back to the path.
    Path,
    /// A search hit for a title or an action.
    Hit(Hit),
    /// Another action of the project (Code for Ghidra).
    Action(QuickAction),
    /// A dropped file or folder.
    Drop(PathBuf),
}

/// The file view of a project: its explorer (or the rail it folds to) and the open file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenFile {
    pub project: PathBuf,
    /// The open file (project-relative); none when the view opened without one.
    pub path: Option<String>,
    /// The open file shows in its tool's expert view.
    pub expert: bool,
    /// The file the tools' expert flags were last set for; another file clears them.
    pub expert_path: Option<String>,
    /// The explorer is folded to its rail.
    pub folded: bool,
    /// Whether the explorer was folded before the expert view folded it.
    pub folded_before_expert: bool,
}

/// The most hits the search lists.
pub const MAX_HITS: usize = 8;

/// The hits for `query`: entries whose name or second line contain it, then the selection's quick
/// actions whose label does (case-insensitive), at most [`MAX_HITS`]. An empty query has none.
pub fn search_hits(state: &GuiState, query: &str) -> Vec<Hit> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let has = |text: &str| text.to_lowercase().contains(&query);
    let titles = state
        .listing
        .entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            let (name, detail) = crate::ui::list::row_texts(entry);
            has(&name) || has(&entry.name) || detail.is_some_and(|d| has(&d))
        });
    let actions = state
        .quick_actions()
        .into_iter()
        .filter(|a| has(a.label()))
        .map(Hit::Action);
    // the selected project's files by name, once they are read (names lower-cased once)
    let files = state
        .files_here()
        .into_iter()
        .flat_map(|view| view.file_names.iter())
        .filter(|(name, _)| name.contains(&query))
        .map(|(_, path)| Hit::File(path.clone()));
    // an entry of an archive by its address: "7::0002", "a/0/8/0::12::3"
    let entry = state
        .files_here()
        .and_then(|view| entry_by_address(view, &query))
        .map(Hit::File);
    let files = entry.into_iter().chain(files);
    let titles = titles.map(|(i, _)| Hit::Entry(i));
    // in the file view its files lead
    let hits: Vec<Hit> = if state.open.is_some() {
        files.chain(titles).chain(actions).take(MAX_HITS).collect()
    } else {
        titles.chain(actions).chain(files).take(MAX_HITS).collect()
    };
    hits
}

/// The entry of an archive of `view` that `query` (lower case) names by address: the part before
/// `::` is the end of the archive's path, the rest its entry (and member) as numbers.
fn entry_by_address(view: &FilesView, query: &str) -> Option<String> {
    let file = citrustool_archive::address::top(query);
    let rest = query
        .strip_prefix(file)?
        .strip_prefix(citrustool_archive::address::JOIN)?;
    if file.is_empty() {
        return None;
    }
    view.archives
        .iter()
        .filter(|a| {
            let a = a.to_lowercase();
            a == file || a.ends_with(&format!("/{file}"))
        })
        .find_map(|archive| {
            let a = citrustool_archive::parse(&format!("{archive}::{rest}"))?;
            let address = citrustool_archive::format(&a);
            crate::archive::find(&view.tree, &address).map(|n| n.path.clone())
        })
}

pub struct GuiState {
    pub listing: Listing,
    /// The top bar's search.
    pub search: Search,
    pub keys: Option<PathBuf>,
    pub report: Option<Report>,
    /// The workbench form of the selected title or project.
    pub form: Option<Form>,
    /// The open settings sheet.
    pub sheet: Option<Sheet>,
    /// The CitrusTool menu is open.
    pub menu_open: bool,
    /// Setup may replace an existing key file.
    pub replace_keys: bool,
    /// Use the default key file when no `keys` is given (the app; tests leave it off so they
    /// never read the real config).
    pub default_keys: bool,
    /// How many keys the key file in use holds; `None` when it is missing or unreadable.
    pub keys_count: Option<usize>,
    /// The last successful build.
    pub built: Option<Built>,
    /// A result just arrived or its card was opened again: the subject and the action whose
    /// card scrolls its end, where the result is, into view once. Only that card takes it.
    pub reveal_result: Option<(PathBuf, QuickAction)>,
    /// The workbench shows the job card or the report.
    pub pane: Pane,
    /// What the last Setup action did, for the setup sheet.
    pub setup_result: Option<Status>,
    pub status: Option<Status>,
    /// What saves in the background have to say while an action runs: it comes after that.
    said: Option<Status>,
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
    /// The seed colour of the scheme, an index into [`crate::scheme::SEEDS`] (Lime first).
    pub seed: usize,
    /// Where the theme and seed choice is remembered (none in tests).
    pub theme_file: Option<PathBuf>,
    /// The console, AzaharPlus and the last mod destination.
    pub settings: Settings,
    /// Where `settings` are remembered (none in tests).
    pub settings_file: Option<PathBuf>,
    /// The browsed folder last remembered in the settings (checked once per change).
    pub browsed: Option<PathBuf>,
    /// Where to look for AzaharPlus besides `settings` (none in tests, so they never find the
    /// owner's emulator).
    pub places: Option<PlacesEnv>,
    /// Where SD cards are mounted (none in tests).
    pub mount_roots: Vec<PathBuf>,
    /// The SD cards found when the mod destinations were last shown.
    pub sd_cards: Vec<PathBuf>,
    /// A replace waiting for the user's yes.
    pub confirm: Option<Confirm>,
    /// The question after a CCI build that would overwrite its tail.
    pub drop_tail_ask: Option<DropTailAsk>,
    /// Where Code for Ghidra writes the ELF, as typed.
    pub elf_output: String,
    /// Code for Ghidra may replace an existing ELF.
    pub elf_replace: bool,
    /// The format Setup's "Export key file…" writes.
    pub keys_format: citrustool::keys_cmd::ExportFormat,
    /// What Setup's "Test connection" found.
    pub console_result: Option<Status>,
    /// What a mod export of the selected project would send (computed once per project).
    pub mod_preview: Option<(PathBuf, std::result::Result<ModPreview, String>)>,
    /// The selected project has game code (it can become a mod and export an ELF).
    pub elf_allowed: bool,
    /// The quick action the editor shows.
    pub action: Option<QuickAction>,
    /// The build targets of the selected project, read once when it is selected.
    pub targets: Vec<Target>,
    /// How Send to 3DS sends.
    pub send_choice: SendChoice,
    /// The Files sub-module's data, for the project it was read for.
    pub files: Option<FilesView>,
    /// The Files views of other projects read before, newest last (a few, so switching back
    /// does not read a large project again).
    pub(crate) files_cache: Vec<FilesView>,
    /// Where a running Files job puts its result.
    files_slot: std::sync::Arc<std::sync::Mutex<Option<FilesView>>>,
    /// The project whose files could not be read (cancelled or failed), and why; the view waits
    /// for Refresh instead of reading again by itself.
    pub files_failed: Option<(PathBuf, String)>,
    /// A tool wrote into the open project (outside the text pane): the files are read again.
    pub files_wrote: bool,
    /// The file view, while it has the window.
    pub open: Option<OpenFile>,
    /// What the explorer's search field holds.
    pub explorer_query: String,
    /// The explorer's tree for its query, and what it was filtered for.
    pub(crate) explorer_tree: Option<(ExplorerKey, Vec<citrustool::front::files::FileNode>)>,
    /// Back was pressed with unsaved text edits: the file view closes once they are answered.
    pub(crate) leaving: Option<Exit>,
    /// How often the explorer filtered its tree (tests count it).
    pub(crate) explorer_filters: usize,
    /// The open file's place in the tree (child indices from the top), found once for the path.
    pub(crate) node_cache: std::cell::RefCell<Option<(String, Vec<usize>)>>,
    /// How often the tree was searched for a file (tests count it).
    pub(crate) node_finds: std::cell::Cell<usize>,
    /// Counts the times the file view opened or closed: its scroll memory starts over.
    pub(crate) files_generation: u64,
    /// The file view changed: open popups of it close at the next frame.
    pub(crate) popups_stale: bool,
    /// The running action reads a project's files.
    pub(crate) files_job: bool,
    /// What an undo said; shown once the files are read again.
    pub(crate) undo_status: Option<Status>,
    /// The item the running card action is for: its result only changes that item's view.
    card_subject: Option<PathBuf>,
    job: Option<(Job, Instant)>,
    /// The entry the running action reports on (info and verify).
    subject: Option<PathBuf>,
    /// After the running action succeeds, select this new entry.
    select_after: Option<PathBuf>,
    /// The running action is a build; on success it becomes [`GuiState::built`].
    building: Option<Built>,
    /// The running action changes the key file: count the keys again when it ends.
    rereads_keys: bool,
    /// The running action is the workbench card's (unpack or build).
    card_job: bool,
    /// The running action is a Setup action.
    setup_job: bool,
    /// The running action is Setup's connection test.
    console_job: bool,
    /// The window was asked to close while an action ran; when.
    closing: Option<Instant>,
    /// CitrusTool-Text: the text panes of projects (unsaved edits survive switching items).
    pub texts: Vec<crate::text::TextPane>,
    /// The Text card's fields and results.
    pub text_card: crate::text::TextCard,
    /// The running action is a Text card job.
    pub(crate) text_job: bool,
    /// Where a running Text card job puts its result.
    pub(crate) text_slot: std::sync::Arc<std::sync::Mutex<Option<crate::text::TextDone>>>,
    /// A close was asked for once with unsaved text edits; the next one closes.
    pub(crate) close_anyway: bool,
    /// CitrusTool-Texture: the texture panes of projects.
    pub texture_panes: Vec<crate::texture::TexturePane>,
    /// CitrusTool-Texture: the layout panes of projects.
    pub layout_panes: Vec<crate::layout::LayoutPane>,
    /// A file open in the hex editor.
    pub hex: Option<crate::ui::OpenHex>,
    /// The shader being looked at in the Files view.
    pub shader: Option<crate::model::OpenShader>,
    /// The Files view shows a model file's shaders, not the model.
    pub shader_tab: bool,
    /// Shader texts not saved, by project, file and program: leaving keeps them.
    pub shader_drafts: std::collections::BTreeMap<(PathBuf, String, usize), String>,
    /// How many shaders and particle sets each model file holds, once asked.
    pub shader_counts: std::collections::HashMap<(PathBuf, String), (usize, usize)>,
    /// A particle file's emitters in the Files view.
    pub emitters: Option<crate::model::OpenEmitters>,
    /// The Files view shows a particle file's emitters, not its images.
    pub emitter_tab: bool,
    /// What the Files view shows of the icon file.
    pub icon_tab: crate::texture::IconTab,
    /// The Files view shows the banner's sound, not its model.
    pub banner_sound: bool,
    /// A sequence's or a bank's view shows its bytes, not its listing.
    pub score_bytes: bool,
    /// The file views that open in expert, for the session.
    pub expert_views: std::collections::BTreeSet<citrustool::front::path::View>,
    /// The Textures card's fields and results.
    pub texture_card: crate::texture::TextureCard,
    /// The running action is a Textures card job.
    pub(crate) texture_job: bool,
    /// Where a running Textures card job puts its result.
    pub(crate) texture_slot: std::sync::Arc<std::sync::Mutex<Option<crate::texture::TextureDone>>>,
    /// CitrusTool-Audio: the audio panes of projects.
    pub audio_panes: Vec<crate::audio::AudioPane>,
    /// CitrusTool-Model: the model panes of projects.
    pub model_panes: Vec<crate::model::ModelPane>,
    /// The Models card's fields and last result.
    pub model_card: crate::model::ModelCard,
    /// The running action is a Models card job.
    pub(crate) model_job: bool,
    /// Where a running Models card job puts its result.
    pub(crate) model_slot: std::sync::Arc<std::sync::Mutex<Option<(PathBuf, String)>>>,
    /// Draw models and load them on threads (tests do it at once).
    pub model_threads: bool,
    /// The reads of archives' kinds on their way, by archive.
    pub(crate) archive_reads: std::collections::HashMap<String, crate::archive::PendingRead>,
    /// How many archive reads arrived (the explorer filters its tree again).
    pub(crate) archives_generation: u64,
    /// Read archives' kinds on threads (tests do it at once).
    pub archive_threads: bool,
    /// Reads of archives wait while this is set (tests hold them with it).
    #[cfg(test)]
    pub(crate) archive_pause: crate::archive::Pause,
    /// A save running as a job waits at its progress while this is set (tests hold it with it).
    #[cfg(test)]
    pub(crate) save_pause: crate::archive::Pause,
    /// Members of archives written since the files were read (their kind caches take them).
    pub(crate) written_members: Vec<String>,
    /// The pack entries of archives unfolded in the explorer.
    pub(crate) open_packs: std::collections::BTreeSet<String>,
    /// Counts the packs folded or unfolded.
    pub(crate) open_packs_version: u64,
    /// The Archives card's fields and results.
    pub archive_card: crate::archive::ArchiveCard,
    /// The running action is an Archives card job.
    pub(crate) archive_job: bool,
    /// A DARC's own image chosen in the explorer: the DARC's path and the image's path inside it,
    /// shown once the DARC's images are.
    pub(crate) go_to_image: Option<(String, String)>,
    /// A layout chosen in the explorer: its archive's path and its own inside it, shown once the
    /// archive's layouts are.
    pub(crate) go_to_layout: Option<(String, String)>,
    /// The running action is the hex editor's save through a Yaz0 level.
    pub(crate) hex_job: bool,
    /// The project and member a running hex save writes (set when it starts) and whether it
    /// changed them.
    pub(crate) hex_slot: std::sync::Arc<
        std::sync::Mutex<Option<(std::path::PathBuf, String, citrustool::front::hex::Saved)>>,
    >,
    /// Where a running Archives card job puts its result.
    pub(crate) archive_slot: std::sync::Arc<std::sync::Mutex<Option<crate::archive::ArchiveDone>>>,
    /// The Audio card's fields and results.
    pub audio_card: crate::audio::AudioCard,
    /// The running action is an Audio card job.
    pub(crate) audio_job: bool,
    /// Where a running Audio card job puts its result.
    pub(crate) audio_slot: std::sync::Arc<std::sync::Mutex<Option<crate::audio::AudioDone>>>,
    /// Plays audio (silent until the app sets the system's output).
    pub player: crate::player::Player,
    /// The file view's project, open file and the tool showing it, of the last frame: playing
    /// stops when they change.
    pub(crate) heard_in: Option<(
        PathBuf,
        Option<String>,
        Option<citrustool::front::path::View>,
    )>,
}

/// A jump in the report view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollTo {
    Top,
    Bottom,
    /// Line `n` as the top visible row.
    Line(usize),
}

/// How many other projects' Files views are kept.
const FILES_CACHE: usize = 4;

/// How long closing waits for a cancelled action to end.
pub const CLOSE_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

impl GuiState {
    pub fn new(dir: PathBuf, keys: Option<PathBuf>) -> GuiState {
        GuiState {
            listing: Listing::new(dir),
            keys,
            report: None,
            form: None,
            sheet: None,
            menu_open: false,
            replace_keys: false,
            default_keys: false,
            keys_count: None,
            built: None,
            reveal_result: None,
            pane: Pane::Job,
            setup_result: None,
            status: None,
            said: None,
            run_now: false,
            scroll_to: None,
            search: Search::default(),
            path_input: String::new(),
            reveal_selection: true,
            theme: eframe::egui::ThemePreference::System,
            seed: 0,
            theme_file: None,
            settings: Settings::default(),
            settings_file: None,
            browsed: None,
            places: None,
            mount_roots: Vec::new(),
            sd_cards: Vec::new(),
            confirm: None,
            drop_tail_ask: None,
            elf_output: String::new(),
            elf_replace: false,
            keys_format: citrustool::keys_cmd::ExportFormat::Azahar,
            console_result: None,
            mod_preview: None,
            elf_allowed: false,
            action: None,
            targets: Vec::new(),
            send_choice: SendChoice::FtpToSd,
            files: None,
            files_slot: Default::default(),
            files_cache: Vec::new(),
            files_failed: None,
            files_wrote: false,
            open: None,
            explorer_query: String::new(),
            explorer_tree: None,
            leaving: None,
            explorer_filters: 0,
            node_cache: Default::default(),
            node_finds: Default::default(),
            files_generation: 0,
            popups_stale: false,
            files_job: false,
            undo_status: None,
            card_subject: None,
            job: None,
            subject: None,
            select_after: None,
            building: None,
            rereads_keys: false,
            card_job: false,
            setup_job: false,
            console_job: false,
            closing: None,
            texts: Vec::new(),
            text_card: Default::default(),
            text_job: false,
            text_slot: Default::default(),
            close_anyway: false,
            texture_panes: Vec::new(),
            layout_panes: Vec::new(),
            hex: None,
            shader: None,
            shader_tab: false,
            shader_drafts: Default::default(),
            shader_counts: Default::default(),
            emitters: None,
            emitter_tab: false,
            icon_tab: crate::texture::IconTab::default(),
            banner_sound: false,
            score_bytes: false,
            expert_views: std::collections::BTreeSet::new(),
            texture_card: Default::default(),
            texture_job: false,
            texture_slot: Default::default(),
            audio_panes: Vec::new(),
            model_panes: Vec::new(),
            model_card: Default::default(),
            model_job: false,
            model_slot: Default::default(),
            model_threads: false,
            archive_reads: Default::default(),
            archives_generation: 0,
            archive_threads: false,
            #[cfg(test)]
            archive_pause: Default::default(),
            #[cfg(test)]
            save_pause: Default::default(),
            written_members: Vec::new(),
            open_packs: Default::default(),
            open_packs_version: 0,
            archive_card: Default::default(),
            archive_job: false,
            go_to_image: None,
            go_to_layout: None,
            hex_job: false,
            hex_slot: Default::default(),
            archive_slot: Default::default(),
            audio_card: Default::default(),
            audio_job: false,
            audio_slot: Default::default(),
            player: crate::player::Player::silent(),
            heard_in: None,
        }
    }

    /// The key file in use: the one given, or the default one when the app allows it.
    pub fn key_file(&self) -> Option<PathBuf> {
        self.keys.clone().or_else(|| {
            self.default_keys
                .then(citrus_core::keys::default_key_file)
                .flatten()
        })
    }

    /// Counts the keys of the key file in use again.
    pub fn reread_keys(&mut self) {
        self.keys_count = self.key_file().as_deref().and_then(setup::keys_ready);
    }

    /// Makes the workbench form follow the selection: a title gets an unpack form, a project a
    /// build form (for the emulator), anything else none. A form for the selection is kept.
    pub fn sync_form(&mut self) {
        let Some(entry) = self.listing.selected() else {
            self.form = None;
            return;
        };
        if self
            .form
            .as_ref()
            .is_some_and(|f| f.subject() == entry.path)
        {
            return;
        }
        self.pane = Pane::Job;
        self.mod_preview = None;
        // a question about another item's mod or build is dropped with the selection
        self.confirm = None;
        self.drop_tail_ask = None;
        self.action = citrustool::front::path::first_action(&entry.kind);
        self.elf_output = ExportElfRequest::new(&entry.path)
            .output
            .display()
            .to_string();
        self.elf_replace = false;
        self.elf_allowed = citrustool::front::listing::has_code(entry);
        let destination = self.default_destination();
        self.form = match entry.kind {
            EntryKind::Title(kind) if extractable(kind) => {
                Some(Form::Unpack(ExtractRequest::new(&entry.path)))
            }
            EntryKind::Title(_) => Some(Form::Inspect(entry.path.clone())),
            EntryKind::Elf => Some(Form::New(NewRequest::new(&entry.path))),
            EntryKind::Code => Some(Form::Decompress(DecompressRequest::new(&entry.path))),
            EntryKind::Project => Some(match BuildRequest::new(&entry.path) {
                Ok(mut request) => {
                    request.destination = destination;
                    Target::Emulator.apply(&mut request);
                    // read once here, not on every frame the card is drawn
                    self.targets = guide::targets(&request);
                    Form::Build(request)
                }
                // kept, so a broken project is told once and not read again every frame
                Err(err) => Form::Broken {
                    project: entry.path.clone(),
                    error: format!("{err:#}"),
                },
            }),
            _ => None,
        };
        // an entry whose last result is still there opens the card that shows it: a build, a
        // mod, a project New project made, a code export
        let resumed = self
            .built
            .as_ref()
            .filter(|b| b.project == entry.path)
            .and_then(|b| b.kind.card())
            .filter(|a| *a != QuickAction::Decompress)
            .filter(|a| quick_actions(&entry.kind, self.elf_allowed).contains(a));
        if let Some(action) = resumed {
            self.action = Some(action);
            self.reveal_result = Some((entry.path.clone(), action));
            if action == QuickAction::Mod {
                self.choose_target(Target::Mod);
            }
        }
    }

    /// Switches to `theme` and remembers it; a theme that cannot be remembered still applies.
    pub fn set_theme(&mut self, theme: eframe::egui::ThemePreference) {
        self.theme = theme;
        self.save_appearance();
    }

    /// Switches to the seed colour `seed` (an index into [`crate::scheme::SEEDS`]) and remembers
    /// it; the next frame restyles the GUI.
    pub fn set_seed(&mut self, seed: usize) {
        self.seed = seed.min(crate::scheme::SEEDS.len() - 1);
        self.save_appearance();
    }

    /// The seed colour itself.
    pub fn seed_colour(&self) -> eframe::egui::Color32 {
        crate::scheme::SEEDS[self.seed.min(crate::scheme::SEEDS.len() - 1)].1
    }

    /// Remembers the theme and the seed; failing to only shows in the status.
    fn save_appearance(&mut self) {
        if let Some(file) = &self.theme_file
            && let Err(err) = crate::theme::save_preference(file, self.theme, self.seed)
        {
            self.status = Some(Status::Error(format!(
                "cannot remember the theme in {}: {err}",
                file.display()
            )));
        }
    }

    /// AzaharPlus's user folder: the one in the settings, or the one found on this machine.
    pub fn azahar(&self) -> Option<PathBuf> {
        let chosen = self.settings.azahar_dir.as_deref();
        match &self.places {
            Some(env) => find_azahar(env, chosen),
            None => chosen.filter(|dir| dir.is_dir()).map(Path::to_path_buf),
        }
    }

    /// The destination a new mod form starts with: the last one used, else AzaharPlus if it is
    /// here, else a folder.
    pub fn default_destination(&self) -> ModDestination {
        self.settings
            .mod_destination
            .unwrap_or(if self.azahar().is_some() {
                ModDestination::Azahar
            } else {
                ModDestination::Folder
            })
    }

    /// Writes the settings; a failure goes to the status line.
    pub fn save_settings(&mut self) {
        if let Some(file) = &self.settings_file
            && let Err(err) = self.settings.save(file)
        {
            self.status = Some(Status::Error(format!(
                "cannot remember the settings in {}: {err}",
                file.display()
            )));
        }
    }

    /// Looks for mounted SD cards again.
    pub fn refresh_sd_cards(&mut self) {
        self.sd_cards = find_sd_cards(&self.mount_roots);
    }

    /// Chooses `target` for the build form; the mod target looks for SD cards and its preview.
    pub fn choose_target(&mut self, target: Target) {
        if target == Target::Mod {
            self.refresh_sd_cards();
        }
        let cards = self.sd_cards.clone();
        if let Some(Form::Build(request)) = &mut self.form {
            target.apply(request);
            if target == Target::Mod {
                let destination = request.destination;
                request.set_destination(destination, &cards);
            }
        }
        if target == Target::Mod {
            self.preview();
        }
    }

    /// Chooses where the mod goes and remembers it.
    pub fn choose_destination(&mut self, destination: ModDestination) {
        // the question was about the old destination
        self.confirm = None;
        let cards = self.sd_cards.clone();
        if let Some(Form::Build(request)) = &mut self.form {
            request.set_destination(destination, &cards);
        }
        self.settings.mod_destination = Some(destination);
        self.save_settings();
    }

    /// What a mod export of the build form's project would send; computed once per project.
    pub fn preview(&mut self) -> Option<&std::result::Result<ModPreview, String>> {
        let Some(Form::Build(request)) = &self.form else {
            return None;
        };
        let project = request.project.clone();
        if self.mod_preview.as_ref().is_none_or(|(p, _)| *p != project) {
            let preview = guide::mod_preview(&project);
            self.mod_preview = Some((project, preview));
        }
        self.mod_preview.as_ref().map(|(_, preview)| preview)
    }

    /// Why the build form cannot run now, if it cannot (a mod destination that is not ready).
    pub fn blocked(&self) -> Option<&'static str> {
        let Some(Form::Build(request)) = &self.form else {
            return None;
        };
        if request.target != Target::Mod {
            return None;
        }
        guide::destination_target(request, &self.settings, self.azahar(), &self.listing.dir).err()
    }

    /// The CIA "Send to 3DS" sends: the selected one, or the one the selected project was just
    /// built into.
    pub fn sendable(&self) -> Option<PathBuf> {
        let entry = self.listing.selected()?;
        match &entry.kind {
            EntryKind::Title(citrus_core::detect::FileKind::Cia) => Some(entry.path.clone()),
            EntryKind::Project => self
                .built
                .as_ref()
                .filter(|built| built.project == entry.path && built.kind == BuiltKind::File)
                .map(|built| built.output.clone())
                .filter(|output| {
                    output
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("cia"))
                }),
            _ => None,
        }
    }

    /// What the selection allows beyond its kind, for its path.
    pub fn facts(&self) -> citrustool::front::path::Facts {
        citrustool::front::path::Facts {
            elf_allowed: self.elf_allowed,
            sendable: self.sendable().is_some(),
        }
    }

    /// Sends the sendable CIA to the 3DS.
    pub fn send(&mut self, choice: SendChoice) {
        let Some(cia) = self.sendable() else { return };
        if self.job.is_some() {
            return;
        }
        let request = SendRequest::new(&cia, choice);
        match request.action(&self.settings) {
            Err(reason) => self.status = Some(Status::Error(reason.to_string())),
            Ok((what, action)) => {
                self.card_for_selection();
                self.start_with(what, Some(request.progress.clone()), action);
            }
        }
    }

    /// The key file a job (info, verify, unpack, build, ELF export) is given: only one the user
    /// gave. Without one the job reads the default key file if it is there, and else works on
    /// unencrypted titles only, as the CLI does without `--keys`. Setup keeps [`Self::key_file`].
    pub fn job_key_file(&self) -> Option<PathBuf> {
        self.keys.clone()
    }

    /// Exports the selected project's code as an ELF beside it.
    pub fn export_elf(&mut self) {
        let (subject, keys) = match &self.form {
            Some(Form::Build(request)) => (request.project.clone(), None),
            Some(Form::Unpack(request)) => (request.source.clone(), self.job_key_file()),
            _ => return,
        };
        if self.job.is_some() || !self.elf_allowed {
            return;
        }
        let mut elf = ExportElfRequest::new(&subject);
        if !self.elf_output.trim().is_empty() {
            elf.output = self.listing.dir.join(self.elf_output.trim());
        }
        let (what, action) = elf.action(keys, self.elf_replace);
        self.building = Some(Built {
            project: subject,
            output: elf.output.clone(),
            target: None,
            kind: BuiltKind::Elf,
            destination: None,
            lines: Vec::new(),
        });
        self.card_for_selection();
        self.start(what, action);
    }

    /// The user agreed to replace the mod: runs the build form again, replacing. Only for the
    /// project the question was about; for anything else the question is dropped.
    pub fn confirm_replace(&mut self) {
        let Some(confirm) = self.confirm.take() else {
            return;
        };
        let same = matches!(&self.form,
            Some(Form::Build(r)) if asks_about(&confirm, r));
        if same {
            self.run_form_with(true);
        } else {
            self.status = Some(Status::Info("nothing was replaced".into()));
        }
    }

    /// The user agreed to leave the tail out: builds the form once more without it. Only for the
    /// project and output the question was about.
    pub fn build_without_tail(&mut self) {
        let Some(ask) = self.drop_tail_ask.take() else {
            return;
        };
        let same = matches!(&self.form,
            Some(Form::Build(r)) if r.project == ask.project && r.output == ask.output);
        if !same {
            self.status = Some(Status::Info("nothing was built".into()));
            return;
        }
        if let Some(Form::Build(request)) = &mut self.form {
            request.drop_cci_tail = true;
        }
        self.run_form();
        // the yes was for this build only
        if let Some(Form::Build(request)) = &mut self.form {
            request.drop_cci_tail = false;
        }
    }

    /// The user kept the tail: nothing is built.
    pub fn cancel_drop_tail(&mut self) {
        if self.drop_tail_ask.take().is_some() {
            self.status = Some(Status::Info("nothing was built".into()));
        }
    }

    /// The tail question waiting for the selected project, if any.
    pub fn drop_tail_here(&self) -> Option<&DropTailAsk> {
        self.drop_tail_ask.as_ref().filter(|ask| {
            matches!(&self.form,
                Some(Form::Build(r)) if r.project == ask.project && r.output == ask.output)
        })
    }

    /// The question waiting for the selected project, if any.
    pub fn confirm_here(&self) -> Option<&Confirm> {
        self.confirm
            .as_ref()
            .filter(|c| matches!(&self.form, Some(Form::Build(r)) if asks_about(c, r)))
    }

    /// The running action is the card's: its result is for the selected item.
    fn card_for_selection(&mut self) {
        self.subject = None;
        self.card_job = true;
        self.card_subject = self
            .form
            .as_ref()
            .map(|form| form.subject().to_path_buf())
            .or_else(|| self.listing.selected().map(|entry| entry.path.clone()));
    }

    /// Selects the entry at `index` as a click in the folder list does, and shows it.
    pub fn select_entry(&mut self, index: usize) {
        self.reveal_selection = true;
        self.listing.selected = index.min(self.listing.entries.len().saturating_sub(1));
        self.listing.resolve_selected();
    }

    /// Takes a search hit: an entry is selected, an action chosen (as clicking it). Closes the
    /// search; nothing runs.
    pub fn choose_hit(&mut self, hit: Hit) {
        // a file, Files and the project itself keep the file view: nothing to ask
        let stays = match &hit {
            Hit::File(_) | Hit::Action(QuickAction::Files) => true,
            Hit::Entry(i) => *i == self.listing.selected,
            Hit::Action(_) => false,
        };
        if !stays && !self.may_leave(Exit::Hit(hit.clone())) {
            self.search = Search::default();
            return;
        }
        match hit {
            Hit::Entry(i) => self.select_entry(i),
            Hit::Action(a) => self.choose_action(a),
            Hit::File(path) => self.open_files(Some(path)),
        }
        self.search = Search::default();
    }

    /// Makes `action` the editor's; Info and Verify run at once, Build and As a mod set the
    /// target, Files reads the project's files.
    pub fn choose_action(&mut self, action: QuickAction) {
        if action != QuickAction::Files && !self.may_leave(Exit::Action(action)) {
            return;
        }
        // a project offers Send to 3DS for the CIA it was just built into
        let offered = self.listing.selected().is_some_and(|entry| {
            quick_actions(&entry.kind, self.elf_allowed).contains(&action)
                || (action == QuickAction::Send && self.sendable().is_some())
        });
        if !offered {
            return;
        }
        self.action = Some(action);
        match action {
            QuickAction::Info => self.info(),
            QuickAction::Verify => self.verify(),
            QuickAction::Mod => {
                self.pane = Pane::Job;
                self.choose_target(Target::Mod);
            }
            QuickAction::Build => {
                self.pane = Pane::Job;
                if matches!(&self.form, Some(Form::Build(r)) if r.target == Target::Mod) {
                    self.choose_target(Target::Emulator);
                }
            }
            // already in the file view: it stays on its file
            QuickAction::Files
                if self.open.as_ref().is_some_and(|o| {
                    self.listing.selected().is_some_and(|e| e.path == o.project)
                }) =>
            {
                self.pane = Pane::Job
            }
            QuickAction::Files => self.open_files(None),
            _ => {
                self.open = None;
                self.pane = Pane::Job;
            }
        }
    }

    /// Enters the file view of the selected project, on `path` when given (else with no file
    /// chosen), and reads its files.
    pub fn open_files(&mut self, path: Option<String>) {
        let Some(Form::Build(request)) = &self.form else {
            return;
        };
        let offered = self.listing.selected().is_some_and(|entry| {
            quick_actions(&entry.kind, self.elf_allowed).contains(&QuickAction::Files)
        });
        if !offered {
            return;
        }
        let project = request.project.clone();
        self.action = Some(QuickAction::Files);
        self.pane = Pane::Job;
        self.files_failed = None;
        self.leaving = None;
        // the view read before (or being read again) opens on the file
        for view in self
            .files
            .iter_mut()
            .chain(self.files_cache.iter_mut())
            .filter(|v| v.project == project)
        {
            view.selected = path.clone();
        }
        // the same project keeps its fold and the mode: the view settles the new file's mode
        // and Simple puts back the fold from before Expert
        let (expert, folded, folded_before_expert) = self
            .open
            .as_ref()
            .filter(|o| o.project == project)
            .map_or((false, false, false), |o| {
                (o.expert, o.folded, o.folded_before_expert)
            });
        self.files_generation += 1;
        self.popups_stale = true;
        self.open = Some(OpenFile {
            project,
            path,
            expert,
            expert_path: None,
            folded,
            folded_before_expert,
        });
        self.load_files();
    }

    /// Leaves the file view for the path, the project still selected; asks first about
    /// unsaved text edits ([`GuiState::may_leave`]).
    pub fn close_files(&mut self) {
        if self.may_leave(Exit::Path) {
            self.back_to_the_path();
        }
    }

    /// The one guard of every way out of the file view: true when it may close now. With
    /// unsaved text edits it puts the question the explorer asks when switching files (on the
    /// edited file, an archive's member under its archive), keeps `exit` and returns false;
    /// [`GuiState::settle_leaving`] takes the way out once the edits are saved or discarded.
    pub(crate) fn may_leave(&mut self, exit: Exit) -> bool {
        let Some(project) = self.open.as_ref().map(|o| o.project.clone()) else {
            return true;
        };
        // the file with the edits: unsaved edits are always the open text file's
        let edited = self
            .texts
            .iter_mut()
            .find(|t| t.project == project)
            .and_then(|pane| {
                let file = pane
                    .open
                    .as_ref()
                    .filter(|o| o.unsaved() > 0)
                    .map(|o| o.path.clone())?;
                Some((pane, file))
            });
        let Some((pane, file)) = edited else {
            self.leaving = None;
            return true;
        };
        pane.leave = Some(file.clone());
        let shown = match citrustool_archive::address::parent(&file) {
            Some(archive) => {
                let archive = archive.to_string();
                pane.member = Some(file.clone());
                pane.archive_text = true;
                archive
            }
            None => file,
        };
        if let Some(view) = self.files.as_mut().filter(|v| v.project == project) {
            view.selected = Some(shown);
        }
        self.leaving = Some(exit);
        false
    }

    /// After the leave question: take the kept way out when the edits are gone, else stay.
    pub(crate) fn settle_leaving(&mut self) {
        if self.leaving.is_none() {
            return;
        }
        let project = self.open.as_ref().map(|o| o.project.clone());
        let pane = project.and_then(|p| self.texts.iter().find(|t| t.project == p));
        if pane.is_some_and(|pane| pane.leave.is_some()) {
            return;
        }
        let gone = pane.is_none_or(|pane| pane.unsaved() == 0);
        let Some(exit) = self.leaving.take() else {
            return;
        };
        if !gone {
            return;
        }
        match exit {
            Exit::Path => self.back_to_the_path(),
            Exit::Hit(hit) => self.choose_hit(hit),
            Exit::Action(action) => self.choose_action(action),
            Exit::Drop(path) => self.drop_path(&path),
        }
    }

    /// Ends the file view when its project is no longer the selection or Files no longer the
    /// action.
    pub(crate) fn sync_open(&mut self) {
        let Some(open) = &self.open else {
            return;
        };
        let ours = matches!(&self.form, Some(Form::Build(r)) if r.project == open.project)
            && self.action == Some(QuickAction::Files);
        if !ours {
            self.open = None;
            self.leaving = None;
            return;
        }
        // the open file follows the explorer's selection; a file asked for before the files
        // were read is chosen once they are
        if let Some(view) = self.files.as_mut().filter(|v| v.project == open.project) {
            let open = self.open.as_mut().expect("checked above");
            if view.selected.is_none() && open.path.is_some() {
                view.selected = open.path.clone();
            } else {
                open.path = view.selected.clone();
            }
        }
    }

    /// Stops playing when the open file or the tool showing it (`shown`) changes, or the file
    /// view closes: no control would be left on screen to stop it. Simple and Expert of one
    /// tool keep playing.
    pub(crate) fn stop_sound_on_leave(&mut self, shown: Option<citrustool::front::path::View>) {
        let now = self
            .open
            .as_ref()
            .map(|o| (o.project.clone(), o.path.clone(), shown));
        if now != self.heard_in {
            self.player.stop();
            for pane in &mut self.audio_panes {
                pane.put_song_away();
                if let Some(s) = pane.open.as_mut().and_then(|o| o.screening.as_mut()) {
                    s.pause();
                }
            }
            self.heard_in = now;
        }
    }

    /// Leaves a wide view or a report for the selection's path, with its first card.
    pub fn back_to_the_path(&mut self) {
        // a report a job opened while the file view had the window shows now
        let waiting = self.open.is_some() && self.pane == Pane::Report && self.report.is_some();
        self.open = None;
        self.files_generation += 1;
        self.popups_stale = true;
        self.leaving = None;
        self.pane = if waiting { Pane::Report } else { Pane::Job };
        self.action = self
            .listing
            .selected()
            .and_then(|entry| citrustool::front::path::first_action(&entry.kind));
    }

    /// Runs the editor's action (its primary button).
    pub fn run_primary(&mut self) {
        match self.action {
            Some(QuickAction::Send) => {
                let choice = self.send_choice;
                self.send(choice);
            }
            Some(QuickAction::Elf) => self.export_elf(),
            Some(QuickAction::Info) => self.info(),
            Some(QuickAction::Verify) => self.verify(),
            Some(QuickAction::Files) => self.refresh_files(),
            Some(QuickAction::Text) => self.run_text_card(),
            Some(QuickAction::Textures) => self.run_texture_card(),
            Some(QuickAction::Audio) => self.run_audio_card(),
            Some(QuickAction::Models) => self.run_model_card(),
            Some(QuickAction::Archives) => self.run_archive_card(),
            Some(_) => self.run_form(),
            None => {}
        }
    }

    /// The key file's state for the top bar.
    pub fn key_status(&self) -> KeyStatus {
        match (self.key_file(), self.keys_count) {
            (_, Some(n)) => KeyStatus::Ready(n),
            (Some(file), None) if file.exists() => KeyStatus::Broken,
            _ => KeyStatus::Missing,
        }
    }

    /// The quick actions of the selection; a project also offers Send to 3DS for the CIA it was
    /// just built into.
    pub fn quick_actions(&self) -> Vec<QuickAction> {
        let Some(entry) = self.listing.selected() else {
            return Vec::new();
        };
        let mut actions = quick_actions(&entry.kind, self.elf_allowed);
        if entry.kind == EntryKind::Project && self.sendable().is_some() {
            actions.insert(1, QuickAction::Send);
        }
        actions
    }

    /// No key file yet: the editor shows the key setup first.
    pub fn first_start(&self) -> bool {
        self.key_status() == KeyStatus::Missing
    }

    /// Reads the selected project's files with their changes, in the background. The job first
    /// compares the project's newest change with the view it has, and keeps that view when
    /// nothing changed on disk.
    pub fn load_files(&mut self) {
        let Some(Form::Build(request)) = &self.form else {
            return;
        };
        if self.job.is_some() {
            return;
        }
        let project = request.project.clone();
        let cached = self
            .files
            .clone()
            .filter(|f| f.project == project)
            .or_else(|| {
                self.files_cache
                    .iter()
                    .find(|f| f.project == project)
                    .cloned()
            });
        let slot = self.files_slot.clone();
        let name = file_name_of(&project);
        // the archives unfolded before keep their entries' kinds
        let kinds_read = cached
            .as_ref()
            .map(|v| v.kinds_read.clone())
            .unwrap_or_default();
        let (archives_before, keys_before) = cached
            .as_ref()
            .map(|v| (v.archives.clone(), v.kinds_keys.clone()))
            .unwrap_or_default();
        let written = std::mem::take(&mut self.written_members);
        self.files_failed = None;
        self.card_for_selection();
        self.files_job = true;
        self.start(format!("read the files of {name}"), move |cancel| {
            let stamp = newest_mtime(&project);
            let view = match cached {
                Some(view) if view.stamp.is_some() && view.stamp == stamp => view,
                cached => {
                    // a re-read keeps the filter and the selection the user had
                    let (only_changes, show, selected) = cached
                        .map(|view| (view.only_changes, view.show, view.selected))
                        .unwrap_or_default();
                    // the members written since: only they are read again for the kind caches
                    crate::archive::after_writes(
                        &project,
                        &archives_before,
                        &keys_before,
                        &written,
                    );
                    let loaded = citrus_core::project::LoadedProject::load(&project, cancel)?;
                    let mut tree = citrustool::front::files::file_tree_until(&loaded, cancel);
                    // a tree whose archive compares stopped is not kept
                    if cancel.is_cancelled() {
                        return Err(citrus_core::extract::ExtractError::Cancelled.into());
                    }
                    let (mut kinds_read, mut archive_problems, mut kinds_keys) =
                        crate::archive::read_again(&project, &mut tree, &kinds_read);
                    let (read, problems, keys) =
                        crate::archive::read_containers(&project, &mut tree, cancel);
                    if cancel.is_cancelled() {
                        return Err(citrus_core::extract::ExtractError::Cancelled.into());
                    }
                    kinds_read.extend(read);
                    archive_problems.extend(problems);
                    kinds_keys.extend(keys);
                    let archives = citrustool::front::files::flatten(&tree)
                        .into_iter()
                        .filter(|n| citrustool::front::files::is_garc(n))
                        .map(|n| n.path.clone())
                        .collect();
                    // the tools list their own files; the members inside containers come from
                    // the tree, by the kinds it has for them (see `archive::route` below)
                    let textures = citrustool_texture::project::TextureProject::open(&project);
                    let texture_files = textures
                        .as_ref()
                        .map(|t| t.loose_files().into_iter().map(|f| f.path).collect())
                        .unwrap_or_default();
                    if cancel.is_cancelled() {
                        return Err(citrus_core::extract::ExtractError::Cancelled.into());
                    }
                    let layout_files = textures
                        .as_ref()
                        .map(|t| t.loose_layout_files().into_iter().map(|f| f.path).collect())
                        .unwrap_or_default();
                    let audio_files = citrustool_audio::project::AudioProject::open(&project)
                        .map(|a| a.loose_files().into_iter().map(|f| f.path).collect())
                        .unwrap_or_default();
                    let models = citrustool_model::project::ModelProject::open(&project);
                    let model_files = models
                        .as_ref()
                        .map(|m| m.loose_files().into_iter().collect())
                        .unwrap_or_default();
                    if cancel.is_cancelled() {
                        return Err(citrus_core::extract::ExtractError::Cancelled.into());
                    }
                    let support_files = models
                        .as_ref()
                        .map(|m| m.support_files().into_iter().collect())
                        .unwrap_or_default();
                    let mut counts = std::collections::BTreeMap::new();
                    for node in citrustool::front::files::flatten(&tree) {
                        if let Some(kind) = &node.kind {
                            *counts.entry(kind.category).or_insert(0) += 1;
                        }
                    }
                    let changes = citrustool::front::files::changes_only(&tree);
                    let undoable = citrustool::front::files::flatten(&changes)
                        .into_iter()
                        .take(UNDO_LISTED)
                        .filter(|n| {
                            citrustool::front::undo::undo_owner(&project, &n.path).is_some()
                        })
                        .map(|n| n.path.clone())
                        .collect();
                    let containers = std::sync::Arc::new(
                        citrustool::front::files::flatten(&tree)
                            .into_iter()
                            .filter(|n| citrustool::front::files::is_container(n))
                            .map(|n| n.path.clone())
                            .collect(),
                    );
                    let file_names: Vec<(String, String)> =
                        citrustool::front::files::flatten(&tree)
                            .into_iter()
                            .filter(|n| !n.dir)
                            .map(|n| (n.name.to_lowercase(), n.path.clone()))
                            .collect();
                    let mut view = FilesView {
                        counts,
                        undoable,
                        categories: categories(&tree),
                        texture_files,
                        layout_files,
                        audio_files,
                        model_files,
                        support_files,
                        plain_files: citrustool_text::project::TextProject::open(&project, None)
                            .map(|t| t.leave_nested_to_tree())
                            .map(|t| t.plain_files().into_iter().collect())
                            .unwrap_or_default(),
                        changes,
                        changed: citrustool::front::files::changed_count(&tree),
                        project,
                        stamp,
                        tree,
                        only_changes,
                        show,
                        selected,
                        file_count: file_names.len(),
                        file_names,
                        archives,
                        containers,
                        kinds_read,
                        archive_problems,
                        kinds_keys,
                        text_members: Default::default(),
                        own_files: (0, 0, 0),
                    };
                    view.own_files = (
                        view.texture_files.len(),
                        view.audio_files.len(),
                        view.model_files.len(),
                    );
                    let tree = std::mem::take(&mut view.tree);
                    crate::archive::route(&mut view, &tree);
                    view.tree = tree;
                    view
                }
            };
            let changed = view.changed;
            if let Ok(mut slot) = slot.lock() {
                *slot = Some(view);
            }
            Ok(Outcome {
                text: format!(
                    "{name}: {} changed since unpacking\n",
                    citrustool::deliver::files_text(changed)
                ),
                ..Outcome::default()
            })
        });
    }

    /// Reads the selected project's files again.
    pub fn refresh_files(&mut self) {
        self.files_failed = None;
        // text files that could not be read are tried again too
        for pane in &mut self.texts {
            pane.load_error = None;
            pane.plain_error = None;
        }
        if let Some(files) = &mut self.files {
            files.stamp = None;
        }
        self.load_files();
    }

    /// The user declined to replace the mod.
    pub fn cancel_confirm(&mut self) {
        if self.confirm.take().is_some() {
            self.status = Some(Status::Info("nothing was replaced".into()));
        }
    }

    /// The selected project's files, when they were read for it.
    pub fn files_here(&self) -> Option<&FilesView> {
        let Some(Form::Build(request)) = &self.form else {
            return None;
        };
        self.files.as_ref().filter(|f| f.project == request.project)
    }

    /// Asks whether to undo the change to `file` of the selected project; nothing is written
    /// before the answer.
    pub fn ask_undo(&mut self, file: &str) {
        // a running job owns the project
        if self.job.is_some() {
            return;
        }
        // another question stays, and says why the click did nothing
        if self.confirm.is_some() {
            if self.undo_question().is_none() {
                self.status = Some(Status::Info("Answer the open question first.".into()));
            }
            return;
        }
        let Some(Form::Build(request)) = &self.form else {
            return;
        };
        let project = request.project.clone();
        // what a pane holds of it and has not saved goes too ([`Self::confirm_undo`])
        let with = citrustool::front::undo::goes_with(&project, file);
        let mut others = self.unsaved_in_archive(&project, file);
        for other in &with {
            others.extend(self.unsaved_in_archive(&project, other));
        }
        others.retain(|p| p != file && !with.contains(p));
        let mut text = format!("Undo the change to {file}? Your edit is lost.");
        if !with.is_empty() {
            text += &format!(
                " A sound archive and its loose group files go back together, so these changes are lost too: {}.",
                with.join(", ")
            );
        }
        if !others.is_empty() {
            text += &format!(" Edits not saved are lost too: {}.", others.join(", "));
        }
        self.confirm = Some(Confirm {
            text,
            project,
            destination: None,
            output: file.to_string(),
        });
    }

    /// The undo question waiting for the selected project, if any.
    pub fn undo_question(&self) -> Option<&Confirm> {
        let Some(Form::Build(request)) = &self.form else {
            return None;
        };
        self.confirm
            .as_ref()
            .filter(|c| c.destination.is_none() && c.project == request.project)
    }

    /// The user agreed: puts the file back through the tools that hold its original, says what
    /// happened and reads the files again.
    pub fn confirm_undo(&mut self) {
        let Some(confirm) = self.undo_question().cloned() else {
            return;
        };
        if self.job.is_some() {
            return;
        }
        self.confirm = None;
        // told by the originals, which the undo removes
        let with = citrustool::front::undo::goes_with(&confirm.project, &confirm.output);
        let line = match citrustool::front::undo::undo_change(&confirm.project, &confirm.output) {
            Ok(line) => {
                // what a pane still shows of them is the undone state
                for file in with.iter().chain([&confirm.output]) {
                    self.forget_archive(&confirm.project, file);
                }
                Status::Info(line.trim().to_string())
            }
            Err(err) => Status::Error(err),
        };
        self.status = Some(line.clone());
        self.refresh_files();
        // the re-read's own status line would replace this one
        if self.files_job {
            self.undo_status = Some(line);
        } else {
            // it ended at once, or did not start
            self.status = Some(line);
        }
    }

    /// The user kept the change.
    pub fn cancel_undo(&mut self) {
        if self.undo_question().is_some() {
            self.confirm = None;
            self.status = Some(Status::Info("nothing was undone".into()));
        }
    }

    /// Setup's "Test connection": logs in to the console's FTP server and out again.
    pub fn test_connection(&mut self) {
        let Some(addr) = self.settings.ftp_addr() else {
            self.console_result = Some(Status::Error("Enter the console's address first".into()));
            return;
        };
        self.console_job = self.job.is_none();
        self.subject = None;
        self.start("test connection", move |_| {
            citrustool::deliver::ftp::test_connection(&addr, citrustool::ops::NET_TIMEOUT)
                .map(|text| Outcome {
                    text,
                    ..Outcome::default()
                })
                .map_err(anyhow::Error::from)
        });
    }

    /// How far the running action has got, if it reports progress.
    pub fn progress(&self) -> Option<String> {
        self.job.as_ref().and_then(|(job, _)| job.progress())
    }

    /// The share done (0 to 1) of the running job, if it packs.
    pub fn progress_share(&self) -> Option<f32> {
        self.job.as_ref().and_then(|(job, _)| job.share())
    }

    /// Whether something still needs frames: a running action, files not yet detected or sound and
    /// videos being saved.
    pub fn is_busy(&self) -> bool {
        let saves = || self.audio_panes.iter().any(|p| p.saves());
        self.job.is_some() || self.listing.has_pending() || saves()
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
        if self.browsed.as_ref() != Some(&self.listing.dir) {
            self.browsed = Some(self.listing.dir.clone());
            self.settings
                .remember_folder(&self.listing.dir, self.settings_file.as_deref());
        }
        // also those whose view is not on the screen
        for pane in &mut self.audio_panes {
            let shown = self.open.as_ref().is_some_and(|o| {
                let path = pane.open.as_ref().map(|a| &a.path);
                o.project == pane.project && path.is_some() && o.path.as_ref() == path
            });
            if let Some(new) = pane.step_saves(shown) {
                self.said = Some(match self.said.take() {
                    Some(said) => said.and(new),
                    None => new,
                });
            }
        }
        let ran = self.job.is_some();
        self.step_job();
        if self.job.is_none()
            && let Some(said) = self.said.take()
        {
            self.status = Some(match self.status.take().filter(|_| ran) {
                Some(result) => said.and(result),
                None => said,
            });
        }
    }

    /// Takes the result of a finished action.
    fn step_job(&mut self) {
        let Some((job, _)) = &self.job else { return };
        let Some((result, notes)) = job.poll() else {
            return;
        };
        let (job, _) = self.job.take().expect("checked above");
        if std::mem::take(&mut self.rereads_keys) {
            self.reread_keys();
        }
        let mut building = self.building.take();
        let building_project = building.as_ref().map(|b| b.project.clone());
        if let Some(view) = self.files_slot.lock().ok().and_then(|mut slot| slot.take()) {
            self.files_cache
                .retain(|cached| cached.project != view.project);
            if let Some(old) = self.files.take().filter(|old| old.project != view.project) {
                self.files_cache.push(old);
                if self.files_cache.len() > FILES_CACHE {
                    self.files_cache.remove(0);
                }
            }
            self.files = Some(view);
        }
        if let (Some(built), Ok(outcome)) = (&mut building, &result) {
            built.lines = outcome
                .text
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| line.trim().to_string())
                .collect();
        }
        match &result {
            // a send or a connection test has no result card: the last build's stays
            Ok(outcome) if outcome.failure.is_none() && building.is_some() => {
                self.reveal_result = building
                    .as_ref()
                    .and_then(|b| b.kind.card().map(|a| (b.project.clone(), a)));
                self.built = building;
            }
            // a failed build shows no earlier result
            _ if building.is_some() => self.built = None,
            _ => {}
        }
        let card_job = std::mem::take(&mut self.card_job);
        let card_subject = self.card_subject.take();
        let files_job = std::mem::take(&mut self.files_job);
        let text_job = std::mem::take(&mut self.text_job);
        let texture_job = std::mem::take(&mut self.texture_job);
        let audio_job = std::mem::take(&mut self.audio_job);
        let model_job = std::mem::take(&mut self.model_job);
        let archive_job = std::mem::take(&mut self.archive_job);
        let hex_job = std::mem::take(&mut self.hex_job);
        if text_job || texture_job || audio_job || model_job || archive_job || hex_job {
            // a Text card job shows its result in the card and the status line, never a report
            self.status = Some(match &result {
                Ok(outcome) => Status::Info(outcome.text.trim().to_string()),
                Err(err) if job.is_cancelled() && citrustool::is_cancelled(err) => {
                    Status::Info(format!("{}: cancelled", job.what))
                }
                Err(err) => Status::Error(format!("{}: {err:#}", job.what)),
            });
            // a Cancel is told apart from a failure
            let failed = result.as_ref().err().map(|e| {
                if job.is_cancelled() && citrustool::is_cancelled(e) {
                    None
                } else {
                    Some(format!("{e:#}"))
                }
            });
            if archive_job {
                self.archive_done(failed);
            } else if hex_job {
                self.hex_done(failed);
            } else if text_job {
                self.text_done();
            } else if texture_job {
                self.texture_done();
            } else if model_job {
                self.model_done();
            } else {
                self.audio_done();
            }
            return;
        }
        // the item the user looks at now, before a finished unpack selects its project
        let here = card_subject
            .as_ref()
            .is_some_and(|s| self.listing.selected().is_some_and(|e| &e.path == s));
        if std::mem::take(&mut self.console_job) {
            self.console_result = Some(match &result {
                Ok(outcome) => Status::Info(outcome.text.trim().to_string()),
                Err(err) => Status::Error(format!("{err:#}")),
            });
        }
        if std::mem::take(&mut self.setup_job) {
            self.setup_result = Some(match &result {
                Ok(outcome) => {
                    self.replace_keys = false;
                    Status::Info(outcome.text.trim().to_string())
                }
                Err(err) => Status::Error(setup::for_front_ends(err)),
            });
        }
        match result {
            Err(err)
                if card_job
                    && err
                        .downcast_ref::<citrustool::ops::NeedsConfirmation>()
                        .is_some() =>
            {
                let text = err
                    .downcast_ref::<citrustool::ops::NeedsConfirmation>()
                    .map(|needs| needs.0.clone())
                    .unwrap_or_default();
                self.select_after = None;
                self.status = Some(Status::Info(format!(
                    "{}: waiting for your answer",
                    job.what
                )));
                let (destination, output) = match &self.form {
                    Some(Form::Build(r)) => (Some(r.destination), r.output.clone()),
                    _ => (None, String::new()),
                };
                self.confirm = Some(Confirm {
                    text,
                    project: building_project.unwrap_or_default(),
                    destination,
                    output,
                });
            }
            Err(err)
                if card_job
                    && matches!(
                        err.downcast_ref::<citrus_core::build::BuildError>(),
                        Some(citrus_core::build::BuildError::TailInTheWay { .. })
                    ) =>
            {
                let bytes = match err.downcast_ref::<citrus_core::build::BuildError>() {
                    Some(citrus_core::build::BuildError::TailInTheWay { bytes }) => *bytes,
                    _ => 0,
                };
                self.select_after = None;
                self.status = Some(Status::Info(format!(
                    "{}: waiting for your answer",
                    job.what
                )));
                let output = match &self.form {
                    Some(Form::Build(r)) => r.output.clone(),
                    _ => String::new(),
                };
                self.drop_tail_ask = Some(DropTailAsk {
                    bytes,
                    project: building_project.unwrap_or_default(),
                    output,
                });
            }
            Err(err) if job.is_cancelled() && citrustool::is_cancelled(&err) => {
                self.select_after = None;
                self.status = Some(Status::Info(format!("{}: cancelled", job.what)));
                if files_job {
                    self.undo_status = None;
                }
                if files_job && let Some(project) = card_subject {
                    self.files_failed = Some((project, "cancelled".into()));
                }
            }
            Err(err) if files_job => {
                self.undo_status = None;
                // the Files view says why and waits for Refresh; the report stays as it was
                self.status = Some(Status::Error(format!("{}: failed", job.what)));
                if let Some(project) = card_subject {
                    self.files_failed = Some((project, format!("{err:#}")));
                }
            }
            Err(err) => {
                self.select_after = None;
                self.status = Some(Status::Error(format!("{}: failed", job.what)));
                if card_job && here {
                    // a failed unpack or build shows why, if its item is still on screen
                    self.pane = Pane::Report;
                }
                let mut report = Report::new(job.what, Err(err), notes);
                report.subject = if card_job {
                    card_subject
                } else {
                    self.subject.take()
                };
                self.report = Some(report);
            }
            Ok(outcome) => {
                self.status = None;
                if card_job {
                    // the card stays; its result is the report's first line, problems open it
                    let first = outcome.text.lines().find(|l| !l.trim().is_empty());
                    self.status = match &outcome.failure {
                        Some(failure) => Some(Status::Error(format!("{}: {failure:#}", job.what))),
                        None => first.map(|line| Status::Info(line.trim().to_string())),
                    };
                    if here {
                        self.pane = if outcome.failure.is_some() {
                            Pane::Report
                        } else {
                            Pane::Job
                        };
                    }
                }
                if files_job {
                    // a Files read only needs its status line: the listing and report stay
                    if let Some(line) = self.undo_status.take() {
                        self.status = Some(line);
                    }
                    return;
                }
                self.reselect();
                let mut report = Report::new(job.what, Ok(outcome), notes);
                report.subject = if card_job {
                    card_subject
                } else {
                    self.subject.take()
                };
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
        self.start_with(what, None, f);
    }

    /// [`GuiState::start`], with the progress `f` reports to.
    pub fn start_with(
        &mut self,
        what: impl Into<String>,
        progress: Option<Progress>,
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
        let job = match progress {
            Some(progress) => job.with_progress(progress),
            None => job,
        };
        self.job = Some((job, Instant::now()));
        self.tick();
    }

    /// The window was asked to close: cancel the running action and close once it has ended.
    pub fn request_close(&mut self) {
        self.cancel();
        self.audio_panes.iter_mut().for_each(|p| p.stop_saves());
        self.closing.get_or_insert_with(Instant::now);
    }

    /// Whether a close was requested.
    pub fn is_closing(&self) -> bool {
        self.closing.is_some()
    }

    /// Whether the window may close now: no action runs and nothing is being written, or what was
    /// cancelled did not end in [`CLOSE_WAIT`].
    pub fn can_close(&self) -> bool {
        self.job.is_none() && !self.audio_panes.iter().any(|p| p.writes())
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
            Some(EntryKind::Title(kind)) => (idle, idle, idle && extractable(*kind), false),
            Some(EntryKind::Project) => (idle, false, false, idle),
            // decompressing is the code's unpacking
            Some(EntryKind::Code) => (false, false, idle, false),
            _ => (false, false, false, false),
        }
    }

    /// Info of the selected title, or the manifest of the selected project.
    pub fn info(&mut self) {
        self.listing.resolve_selected();
        let Some(entry) = self.listing.selected().cloned() else {
            return;
        };
        let keys = self.job_key_file();
        if self.job.is_none() {
            self.subject = Some(entry.path.clone());
            self.pane = Pane::Report;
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
            let keys = self.job_key_file();
            if self.job.is_none() {
                self.subject = Some(entry.path.clone());
                self.pane = Pane::Report;
            }
            self.start(format!("verify {}", entry.name), move |cancel| {
                citrustool::ops::verify(&entry.path, keys.as_deref(), cancel)
            });
        }
    }

    /// Unpacks the selected title (or decompresses the selected code) as its form says.
    pub fn unpack(&mut self) {
        self.listing.resolve_selected();
        self.sync_form();
        if matches!(self.form, Some(Form::Unpack(_) | Form::Decompress(_))) {
            self.run_form();
        }
    }

    /// Makes a project from the selected ELF as its form says.
    pub fn new_project(&mut self) {
        self.listing.resolve_selected();
        self.sync_form();
        if matches!(self.form, Some(Form::New(_))) {
            self.run_form();
        }
    }

    /// Exports the key file in use to `output` in `format`; the native save dialog has already
    /// asked before replacing a file.
    pub fn export_keys(&mut self, output: PathBuf, format: citrustool::keys_cmd::ExportFormat) {
        let mut request = KeysExportRequest::new(&output);
        request.format = format;
        request.replace = true;
        let (what, action) = request.action(self.key_file());
        self.setup_job = self.job.is_none();
        self.subject = None;
        self.start(what, action);
    }

    /// Builds the selected project as its workbench form says.
    pub fn build(&mut self) {
        self.sync_form();
        if matches!(self.form, Some(Form::Build(_))) {
            self.run_form();
        }
    }

    /// Runs the workbench form; a relative output is taken in the browsed folder, and the new
    /// entry is selected when it succeeds.
    pub fn run_form(&mut self) {
        self.run_form_with(false);
    }

    /// [`GuiState::run_form`]; `replace` replaces a mod even if this project did not write it.
    fn run_form_with(&mut self, replace: bool) {
        if self.job.is_some() {
            return;
        }
        let Some(mut form) = self.form.clone() else {
            return;
        };
        if let Form::Build(request) = &mut form
            && request.target == Target::Mod
        {
            // a mod on a device replaces what is there only after the user's yes; the checkbox
            // only overwrites an earlier export into a folder
            if request.destination != ModDestination::Folder {
                request.replace = replace;
            } else {
                request.replace |= replace;
            }
            let target = match guide::destination_target(
                request,
                &self.settings,
                self.azahar(),
                &self.listing.dir,
            ) {
                Ok(target) => target,
                Err(reason) => {
                    self.status = Some(Status::Error(reason.to_string()));
                    return;
                }
            };
            let output = match &target {
                citrustool::ops::ModTarget::Folder(path)
                | citrustool::ops::ModTarget::SdCard(path)
                | citrustool::ops::ModTarget::Azahar(path) => path.clone(),
                citrustool::ops::ModTarget::Ftp(_) => PathBuf::new(),
            };
            self.building = Some(Built {
                project: request.project.clone(),
                output,
                target: Some(Target::Mod),
                kind: BuiltKind::Mod,
                destination: Some(request.destination),
                lines: Vec::new(),
            });
            let (what, action) = request.mod_action(target);
            self.select_after = Some(request.project.clone());
            self.pane = Pane::Job;
            self.card_for_selection();
            let progress = request.progress.clone();
            self.start_with(what, Some(progress), action);
            return;
        }
        let dir = self.listing.dir.clone();
        let keys = self.job_key_file();
        let (output, (what, action)) = match &form {
            Form::Broken { error, .. } => {
                self.status = Some(Status::Error(format!("cannot build: {error}")));
                return;
            }
            Form::Inspect(_) => return,
            Form::Unpack(request) => (request.output_in(&dir), request.action(keys, &dir)),
            Form::New(request) => {
                let output = request.output_in(&dir);
                self.building = Some(Built {
                    project: output.clone(),
                    output: output.clone(),
                    target: None,
                    kind: BuiltKind::New,
                    destination: None,
                    lines: Vec::new(),
                });
                (output, request.action(&dir))
            }
            Form::Decompress(request) => {
                let output = request.output_in(&dir);
                self.building = Some(Built {
                    project: request.input.clone(),
                    output: output.clone(),
                    target: None,
                    kind: BuiltKind::Plain,
                    destination: None,
                    lines: Vec::new(),
                });
                (output, request.action(&dir))
            }
            Form::Build(request) => {
                let output = request.output_in(&dir);
                self.building = Some(Built {
                    project: request.project.clone(),
                    output: output.clone(),
                    target: guide::target_of(request),
                    kind: BuiltKind::File,
                    destination: None,
                    lines: Vec::new(),
                });
                (output, request.action(keys, &dir))
            }
        };
        // an unpack or a new project selects the new project; a build or a decompress keeps its
        // subject, whose card shows the result
        self.select_after = Some(match &form {
            Form::Build(request) => request.project.clone(),
            Form::Decompress(request) => request.input.clone(),
            _ => output,
        });
        self.pane = Pane::Job;
        self.card_for_selection();
        self.start(what, action);
    }

    /// Derives the keys from the console dump folder `dump` into the key file in use.
    pub fn setup_from_dump(&mut self, dump: PathBuf) {
        let Some(target) = self.key_file() else {
            self.status = Some(Status::Error("no key file to write to".into()));
            return;
        };
        let force = self.replace_keys;
        self.rereads_keys = self.job.is_none();
        self.setup_job = self.job.is_none();
        self.subject = None;
        self.start("keys from the console dump", move |_| {
            setup::derive_from_dump(&dump, &target, force)
        });
    }

    /// Imports the Azahar or Citra key file `file` into the key file in use.
    pub fn setup_import(&mut self, file: PathBuf) {
        let Some(target) = self.key_file() else {
            self.status = Some(Status::Error("no key file to write to".into()));
            return;
        };
        let force = self.replace_keys;
        self.rereads_keys = self.job.is_none();
        self.setup_job = self.job.is_none();
        self.subject = None;
        self.start("key import", move |_| {
            setup::import_key_file(&file, &target, force)
        });
    }

    /// The key status of the key file in use.
    pub fn keys_status(&mut self) {
        if self.job.is_none() {
            self.subject = None;
            self.pane = Pane::Report;
        }
        let keys = self.key_file();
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
        // absolute, as in Listing::new: outputs beside an entry are joined to the folder
        self.listing.dir = std::path::absolute(&dir).unwrap_or(dir);
        self.listing.refresh_at(None);
    }

    /// The selected entry: opens a folder or project, goes up for `..`.
    pub fn activate(&mut self, index: usize) {
        self.reveal_selection = true;
        self.listing.selected = index.min(self.listing.entries.len().saturating_sub(1));
        self.listing.resolve_selected();
        // a project opens in its Files view, with every file's kind; its folder stays reachable
        // through the path bar
        if self
            .listing
            .selected()
            .is_some_and(|entry| entry.kind == EntryKind::Project)
        {
            self.sync_form();
            self.choose_action(QuickAction::Files);
            return;
        }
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
    /// Setup is open, drops are ignored.
    pub fn drop_path(&mut self, path: &Path) {
        if !self.may_leave(Exit::Drop(path.to_path_buf())) {
            return;
        }
        if self.confirm.is_some() {
            self.status = Some(Status::Info(
                "answer the open question before dropping files".to_string(),
            ));
            return;
        }
        if self.sheet.is_some() {
            self.status = Some(Status::Info(
                "close the sheet before dropping files".to_string(),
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

/// The newest modification time of anything under `dir` (files and folders), to tell whether a
/// project changed on disk since it was read.
fn newest_mtime(dir: &Path) -> Option<std::time::SystemTime> {
    let mut newest = std::fs::metadata(dir).ok()?.modified().ok();
    // the tools' walk and verdict caches change when a tool lists the project, not the project
    // itself
    let walks = dir.join(citrustool_archive::members::WALKS);
    let verdicts = dir.join(citrustool_archive::verdicts::VERDICTS);
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.path() == walks || entry.path() == verdicts {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if let Ok(time) = meta.modified() {
                newest = newest.max(Some(time));
            }
            if meta.is_dir() {
                stack.push(entry.path());
            }
        }
    }
    newest
}

/// The last component of `path`, for messages.
fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Whether the question `confirm` is about what `request` would send now: the same project,
/// destination and output.
fn asks_about(confirm: &Confirm, request: &BuildRequest) -> bool {
    request.project == confirm.project
        && request.target == Target::Mod
        && Some(request.destination) == confirm.destination
        && request.output == confirm.output
}

/// The categories present in `tree`, in their order.
pub(crate) fn categories(
    tree: &[citrustool::front::files::FileNode],
) -> Vec<citrustool::front::kinds::Category> {
    // what archives' entries hold counts too, once their kinds are read
    let present: std::collections::BTreeSet<_> = citrustool::front::files::flatten_all(tree)
        .into_iter()
        .filter_map(|(node, _)| node.kind.as_ref().map(|k| k.category))
        .collect();
    present.into_iter().collect()
}

#[cfg(test)]
mod stamp_tests {
    use super::newest_mtime;

    #[test]
    fn a_tool_writing_the_walk_cache_leaves_the_project_stamp() {
        let dir = tempfile::tempdir().unwrap();
        let walks = dir.path().join(citrustool_archive::members::WALKS);
        std::fs::create_dir_all(&walks).unwrap();
        std::fs::write(dir.path().join("citrus.toml"), b"x").unwrap();
        let before = newest_mtime(dir.path());
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(walks.join("a.walk"), b"cache").unwrap();
        assert_eq!(newest_mtime(dir.path()), before);
        std::fs::write(dir.path().join("citrus.toml"), b"y").unwrap();
        assert_ne!(newest_mtime(dir.path()), before);
    }

    #[test]
    fn a_listing_writing_its_verdicts_leaves_the_project_stamp() {
        let dir = tempfile::tempdir().unwrap();
        let verdicts = dir.path().join(citrustool_archive::verdicts::VERDICTS);
        std::fs::create_dir_all(&verdicts).unwrap();
        std::fs::write(dir.path().join("citrus.toml"), b"x").unwrap();
        let before = newest_mtime(dir.path());
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(verdicts.join("kinds.bin"), b"cache").unwrap();
        assert_eq!(newest_mtime(dir.path()), before);
    }
}
