//! CitrusTool-Text in the GUI: the text pane of the Files view (one open file, unsaved edits
//! per message) and the Text card (search, export, import), on top of `citrustool_text`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use citrustool::front::text::{count, fit_problems, save_summary};
use citrustool_text::bcfnt::FontWidths;
use citrustool_text::csv_io::{self, ImportReport, Scope};
use citrustool_text::lms::TextFile;
use citrustool_text::markup::{self, MarkupError};
use citrustool_text::measure::{Fit, measure};
use citrustool_text::profile::FileClass;
use citrustool_text::project::{TextEntry, TextProject};
use citrustool_text::search::{self, Hit, Query, SearchSummary};
use citrustool_text::section::SectionInfo;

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
    /// Unsaved markup per (part, message); changed only through the methods, which count
    /// [`OpenFile::generation`] up.
    drafts: BTreeMap<(usize, usize), String>,
    /// Raw text that does not parse per (part, message), and why: an unsaved edit that Save
    /// refuses until it is fixed.
    broken: BTreeMap<(usize, usize), (String, String)>,
    /// What the last save or restore did.
    pub result: Option<Status>,
    /// The filtered message indices, for (filter, part).
    filtered: Option<(String, usize, Vec<usize>)>,
    /// Counts up on every change of the drafts, unique across files: the caches' key.
    generation: u64,
    /// When the drafts last changed: the file-wide checks wait for a pause in typing.
    changed_at: std::time::Instant,
}

/// The next draft generation; never the same twice, so a file opened again starts fresh.
fn next_generation() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl OpenFile {
    /// The file at `path` as saved, without edits.
    fn new(
        path: &str,
        class: Option<&'static FileClass>,
        file: TextFile,
        original: Option<TextFile>,
    ) -> OpenFile {
        OpenFile {
            path: path.to_string(),
            class,
            file,
            original,
            part: 0,
            index: 0,
            filter: String::new(),
            drafts: BTreeMap::new(),
            broken: BTreeMap::new(),
            result: None,
            filtered: None,
            generation: next_generation(),
            changed_at: std::time::Instant::now(),
        }
    }

    /// Counts up on every change of the drafts.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn touch(&mut self) {
        self.generation = next_generation();
        self.changed_at = std::time::Instant::now();
        self.filtered = None;
    }

    /// The unsaved markup per (part, message).
    pub fn drafts(&self) -> &BTreeMap<(usize, usize), String> {
        &self.drafts
    }

    /// Sets the unsaved markup of (part, message) as it is (see [`OpenFile::edit_at`] for an
    /// edit that may be the saved text again).
    pub fn set_draft(&mut self, key: (usize, usize), markup: String) {
        self.drafts.insert(key, markup);
        self.broken.remove(&key);
        self.touch();
    }

    /// Drops the unsaved edit of (part, message), broken raw text included.
    pub fn remove_draft(&mut self, key: (usize, usize)) {
        if self.drafts.remove(&key).is_some() | self.broken.remove(&key).is_some() {
            self.touch();
        }
    }

    /// Drops every unsaved edit.
    pub fn clear_drafts(&mut self) {
        self.drafts.clear();
        self.broken.clear();
        self.touch();
    }

    /// Keeps raw text of (part, message) that does not parse, and why.
    pub fn set_broken(&mut self, key: (usize, usize), raw: String, why: String) {
        self.broken.insert(key, (raw, why));
        self.touch();
    }

    /// The raw text of (part, message) that does not parse, and why.
    pub fn broken(&self, key: (usize, usize)) -> Option<&(String, String)> {
        self.broken.get(&key)
    }

    /// Whether (part, message) has an unsaved edit.
    pub fn has_edit(&self, key: (usize, usize)) -> bool {
        self.drafts.contains_key(&key) || self.broken.contains_key(&key)
    }

    /// Every message whose raw text does not parse.
    pub fn broken_all(&self) -> &BTreeMap<(usize, usize), (String, String)> {
        &self.broken
    }

    /// The markup of a message: its unsaved edit, or as saved.
    pub fn markup(&self, project: &TextProject, part: usize, index: usize) -> String {
        if let Some(draft) = self.drafts.get(&(part, index)) {
            return draft.clone();
        }
        let Some(message) = self
            .file
            .parts
            .get(part)
            .and_then(|p| p.messages.get(index))
        else {
            return String::new();
        };
        markup::print(message.tokens(), project.profile)
    }

    /// Whether the selected part has a message to show.
    pub fn has_message(&self) -> bool {
        self.file
            .parts
            .get(self.part)
            .is_some_and(|p| self.index < p.messages.len())
    }

    /// Takes an edit of the selected message; the saved text again is no edit.
    pub fn edit(&mut self, project: &TextProject, text: String) {
        if !self.has_message() {
            return;
        }
        self.edit_at(project, self.part, self.index, text);
    }

    /// Takes an edit of message `index` of part `part`; the saved text again is no edit.
    pub fn edit_at(&mut self, project: &TextProject, part: usize, index: usize, text: String) {
        let Some(message) = self
            .file
            .parts
            .get(part)
            .and_then(|p| p.messages.get(index))
        else {
            return;
        };
        let key = (part, index);
        let saved = markup::print(message.tokens(), project.profile);
        if text == saved {
            if self.drafts.remove(&key).is_none() && !self.broken.contains_key(&key) {
                return;
            }
        } else if self.drafts.get(&key) == Some(&text) && !self.broken.contains_key(&key) {
            return;
        } else {
            self.drafts.insert(key, text);
        }
        self.broken.remove(&key);
        self.touch();
    }

    /// The messages with unsaved edits (raw text that does not parse included).
    pub fn unsaved(&self) -> usize {
        self.drafts.len()
            + self
                .broken
                .keys()
                .filter(|k| !self.drafts.contains_key(k))
                .count()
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
        let key = (self.part, index);
        if self.drafts.contains_key(&key) || self.broken.contains_key(&key) {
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
        self.preview_at(project, self.part, index)
    }

    /// The first line of message `index` of part `part`, cut at 60 characters.
    pub fn preview_at(&self, project: &TextProject, part: usize, index: usize) -> String {
        let text = self.markup(project, part, index);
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
/// A flow being looked at or changed.
pub struct OpenFlow {
    pub path: String,
    /// The bytes on disk.
    pub saved: Vec<u8>,
    /// With what is not saved.
    pub bytes: Vec<u8>,
    pub flow: citrustool_text::flow::Flow,
    pub node: usize,
    pub status: Option<crate::state::Status>,
}

impl OpenFlow {
    pub fn unsaved(&self) -> bool {
        self.bytes != self.saved
    }

    /// Applies a change, or says why not.
    pub fn change(
        &mut self,
        make: impl FnOnce(&[u8]) -> Result<Vec<u8>, citrustool_text::TextError>,
    ) {
        match make(&self.bytes).and_then(|new| {
            let flow = citrustool_text::flow::read(&new)?;
            Ok((new, flow))
        }) {
            Ok((new, flow)) => {
                self.bytes = new;
                self.flow = flow;
                self.status = None;
            }
            Err(err) => {
                self.status = Some(crate::state::Status::Error(format!("Not changed: {err}")));
            }
        }
    }
}

/// A plain text file being looked at or changed.
pub struct OpenPlain {
    pub path: String,
    pub text: String,
    pub saved: String,
    pub encoding: citrustool_text::plain::Encoding,
    pub status: Option<crate::state::Status>,
}

pub struct TextPane {
    /// The plain text file open in the Files view.
    pub plain: Option<OpenPlain>,
    /// The map of the open file, where it is a course layout, and whether the expert view
    /// shows its tables instead.
    pub map: Option<crate::course::CourseMap>,
    pub course_tables: bool,
    /// Plain texts not saved, by path: leaving keeps them.
    pub plain_drafts: std::collections::BTreeMap<String, String>,
    /// A plain file that could not be read, and why: read again only when another was chosen.
    pub plain_error: Option<(String, String)>,
    /// The flow open in the Files view.
    pub flow: Option<OpenFlow>,
    /// Changed flows not shown now, by path: leaving keeps them.
    pub flow_drafts: std::collections::BTreeMap<String, Vec<u8>>,
    /// The text file chosen inside an archive in the Files view.
    pub member: Option<String>,
    /// Whether an archive with images and text shows its text.
    pub archive_text: bool,
    /// Whether the list holds the text inside archives yet.
    index_shown: bool,
    pub project: PathBuf,
    pub text: TextProject,
    /// The text files by project-relative path.
    pub entries: BTreeMap<String, TextEntry>,
    /// What the archives' message entries were last listed for (files view, archive reads,
    /// entries): listed again only when it changes.
    pub members_key: Option<(Option<std::time::SystemTime>, u64, usize)>,
    /// How often the archives' message entries were listed (tests count it).
    #[cfg(test)]
    pub members_added: usize,
    pub open: Option<OpenFile>,
    /// A file chosen while the open one has unsaved edits: waiting for Save, Discard or Cancel.
    pub leave: Option<String>,
    /// A file to select in the Files tree once it is read.
    pub pending_select: Option<String>,
    /// A text file that could not be read, and why.
    pub load_error: Option<(String, String)>,
    /// The file the leave question moved to, for the Files tree to select.
    pub moved: Option<String>,
    /// The message (file, part, index) to show once that file opens.
    pub pending_message: Option<(String, usize, usize)>,
    /// A file this pane just saved, for the Files tree to mark changed.
    pub saved: Option<String>,
    /// A file this pane wrote in another way (a table, a plain text or a flow saved, a file
    /// brought back): the files are read again.
    pub wrote: Option<String>,
    /// The file view shows the open file in its expert view.
    pub expert: bool,
    /// The expert view's caches: the project's colours, the open part's tags, the size check.
    pub colors: Option<Vec<citrustool_text::msbp::NamedColor>>,
    file_tags: Option<((String, usize), Vec<TagUses>)>,
    size_check: Option<(u64, Result<citrustool_text::project::SaveReport, String>)>,
    fonts: BTreeMap<String, Option<Arc<FontWidths>>>,
    /// The project's MSBP catalogue (read once, and again once the archives are indexed;
    /// `None` inside when there is none).
    catalogue: Option<Option<Arc<citrustool_text::msbp::Catalogue>>>,
    /// Why the project's MSBP cannot be read (found once; `None` inside when it can or there is
    /// none).
    msbp_problem: Option<Option<String>>,
    /// The rules the open file breaks with its edits, checked per message.
    checks: Option<Checks>,
    /// Game Freak text: its original with the yardstick taken from it (read once per file), and
    /// the rules its changed lines break, by the edits' generation.
    /// `Err` when the original cannot be read.
    gf_base: Option<Result<Arc<(TextFile, citrustool_text::checks::GfBox)>, String>>,
    /// (generation, findings, drafts that do not parse).
    gf_checks: Option<(u64, Vec<citrustool_text::checks::Violation>, usize)>,
    /// The find bar's compiled pattern and its counts per message.
    find_cache: Option<FindCache>,
    /// What the last Replace all changed: (message, markup before, markup after).
    replace_undo: Option<Vec<ReplaceStep>>,
    /// How long the drafts stay unchanged before the file-wide checks (size) run again.
    pub idle: std::time::Duration,
    /// The mode (expert or not) the editors last drew in, and the undo epoch: a switch counts
    /// it up, and an editor starts its undo history again in a new epoch.
    drawn_expert: Option<bool>,
    undo_epoch: u64,
    /// What the expert view shows: its tab and the Editor tab's switches.
    pub view: ExpertView,
    /// The messages of the open part using a tag, for (tag, part, edits).
    tag_index: Option<(u64, Vec<usize>)>,
    /// The Messages tab's rows in their order, for (edits, part, order).
    message_rows: Option<(u64, Arc<[MessageRow]>)>,
    /// The Languages tab's rows, for the edits.
    language_rows: Option<(u64, Arc<[LanguageRow]>)>,
    /// Each part's sections as saving would write them, for the edits.
    sections: Option<(u64, Arc<[Vec<SectionInfo>]>)>,
    /// The Tags tab's table, for the edits.
    tag_table: Option<(u64, Arc<TagTable>)>,
    /// The Limits tab's groups, for the edits.
    limit_groups: Option<(u64, Arc<[LimitGroup]>)>,
    /// The Format tab's facts, for (edits, part, message).
    format_info: Option<(u64, Arc<FormatInfo>)>,
    /// How often [`TextPane::tag_messages`] went through the part (tests check the cache).
    #[cfg(test)]
    pub tag_scans: usize,
    /// How many messages the checks and the find bar went through (tests check they are
    /// incremental).
    #[cfg(test)]
    pub checked_messages: usize,
    #[cfg(test)]
    pub counted_messages: usize,
}

/// How long the drafts stay unchanged before the file-wide checks run (none in tests).
const IDLE: std::time::Duration = if cfg!(test) {
    std::time::Duration::ZERO
} else {
    std::time::Duration::from_millis(300)
};

/// One message Replace all changed: (part, message), its markup before and after.
type ReplaceStep = ((usize, usize), String, String);
type Violations = Vec<citrustool_text::checks::Violation>;

/// The checks of the open file: each message's results kept, so an edit checks only itself.
struct Checks {
    /// The drafts' generation [`Checks::all`] was put together for.
    generation: u64,
    /// The saved file's rules per part and message, and its label rules per part.
    saved: Vec<Vec<Vec<citrustool_text::checks::Violation>>>,
    labels: Vec<Vec<citrustool_text::checks::Violation>>,
    /// The drafted messages': (hash of the draft, its rules or `None` when it does not parse).
    drafted: std::collections::HashMap<(usize, usize), (u64, Option<Violations>)>,
    /// The file size rule, and the generation it was found for.
    size: Option<citrustool_text::checks::Violation>,
    size_generation: u64,
    /// Everything, in the order `checks::check` gives.
    all: Vec<citrustool_text::checks::Violation>,
    /// The messages the checks skip because they do not parse.
    unparsed: usize,
}

/// The find bar's pattern compiled for (pattern, regex, case, file), and the matches per
/// message for its markup (`None`: as saved, else a hash of the draft).
struct FindCache {
    query: (String, bool, bool, String),
    matcher: Result<citrustool_text::search::Replacer, String>,
    counts: std::collections::HashMap<(usize, usize), (Option<u64>, usize)>,
    /// (generation, scope, part, index) of the last total.
    key: (u64, FindScope, usize, usize),
    total: Counted,
}

fn hash_of(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// The expert view's tabs, in the order Ctrl Tab goes through them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExpertTab {
    #[default]
    Editor,
    Messages,
    Source,
    Languages,
    Tags,
    Limits,
    Format,
}

impl ExpertTab {
    pub const ALL: [ExpertTab; 7] = [
        ExpertTab::Editor,
        ExpertTab::Messages,
        ExpertTab::Source,
        ExpertTab::Languages,
        ExpertTab::Tags,
        ExpertTab::Limits,
        ExpertTab::Format,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ExpertTab::Editor => "Editor",
            ExpertTab::Messages => "Messages",
            ExpertTab::Source => "Source",
            ExpertTab::Languages => "Languages",
            ExpertTab::Tags => "Tags",
            ExpertTab::Limits => "Limits",
            ExpertTab::Format => "Format",
        }
    }

    /// The tab `step` places on (Ctrl Tab is 1, Ctrl Shift Tab -1), going round.
    pub fn step(self, step: isize) -> ExpertTab {
        let at = ExpertTab::ALL.iter().position(|t| *t == self).unwrap_or(0) as isize;
        let n = ExpertTab::ALL.len() as isize;
        ExpertTab::ALL[(at + step).rem_euclid(n) as usize]
    }
}

/// Which messages the Editor tab's list shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ListFilter {
    #[default]
    All,
    Changed,
    /// With a broken rule ([`TextPane::violations`]).
    Problems,
    /// Using the tag of this name.
    Tag(String),
}

/// Where find and replace look.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FindScope {
    Message,
    #[default]
    Language,
    /// Every part of the open file.
    All,
}

/// Matches and messages, or why the pattern is not one.
pub type Counted = Result<(usize, usize), String>;

/// The find and replace bar of the Editor tab.
#[derive(Debug, Clone, Default)]
pub struct FindBar {
    pub replace: citrustool_text::search::Replace,
    pub scope: FindScope,
    /// The field to focus next frame: false the pattern, true the replacement.
    pub focus: Option<bool>,
}

/// The tag list after `{` (chips) or `[` (raw).
#[derive(Debug, Clone, Default)]
pub struct Complete {
    /// What was typed after the bracket.
    pub filter: String,
    /// The highlighted entry of the filtered list.
    pub selected: usize,
}

/// The Editor tab's switches.
#[derive(Debug, Clone, Default)]
pub struct ExpertView {
    pub tab: ExpertTab,
    /// The editor shows the raw form (`[group.type:hex]`).
    pub raw: bool,
    /// The raw text of (part, message) as typed while it is edited (raw text that does not
    /// parse is a draft of its own: [`OpenFile::broken`]).
    pub raw_text: Option<((usize, usize), String)>,
    /// The editor shows the message against its original.
    pub diff: bool,
    pub list: ListFilter,
    pub find: Option<FindBar>,
    pub complete: Option<Complete>,
    /// The Messages tab's order: the column, and whether it goes down.
    pub sort: (Column, bool),
    /// The Languages tab's CSV out and in.
    pub csv: CsvBox,
    /// Which rows the Tags tab shows, and the tag (group, type) it shows the details of.
    /// `None` until chosen: All for the MSBP's tags, Used for the profile's (hundreds).
    pub tag_filter: Option<TagFilter>,
    pub tag_selected: Option<(u16, u16)>,
    /// Revert all was pressed: its question is shown.
    pub revert_all: bool,
}

/// Which rows the Tags tab shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TagFilter {
    #[default]
    All,
    Used,
    Unknown,
}

/// Where the Tags tab's names come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagSource {
    /// The MSBP's tag tables.
    Catalogue,
    /// An MSBP without tag tables (as the shipped 3DS games have): the game profile's names.
    NoTagList,
    /// An MSBP whose tag sections cannot be read: (section, why), the game profile's names.
    TagsUnreadable(String, String),
    /// An MSBP that cannot be read, and why: the game profile's names.
    Unreadable(String),
    /// No MSBP: the game profile's names.
    NoMsbp,
}

/// Where a row of the Tags tab is known from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagKnown {
    Catalogue,
    Profile,
    /// Used in the file but in neither: kept as bytes.
    Unknown,
}

/// One row of the Tags tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagRow {
    pub group: u16,
    pub kind: u16,
    pub name: String,
    /// The MSBP's name of its group.
    pub group_name: Option<String>,
    pub params: Vec<citrustool_text::msbp::ParamInfo>,
    /// Openings over every part of the file, with its edits.
    pub used: usize,
    pub known: TagKnown,
}

/// The Tags tab: its rows by group and type, where the names come from, and the counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagTable {
    pub source: TagSource,
    pub rows: Vec<TagRow>,
    pub groups: usize,
}

impl TagTable {
    pub fn unknown(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| r.known == TagKnown::Unknown)
            .count()
    }
}

/// The messages that break one rule, in message order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitGroup {
    pub rule: citrustool_text::checks::Rule,
    pub rows: Vec<LimitRow>,
}

/// One message (or the file, without a part) breaking a rule, with what it breaks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitRow {
    pub part: Option<usize>,
    pub message: Option<usize>,
    pub label: String,
    pub details: Vec<String>,
}

/// What the Format tab shows of the open part (with its edits).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatInfo {
    pub header: citrustool_text::lms::HeaderInfo,
    pub sections: Vec<SectionInfo>,
    pub messages: usize,
    /// ATR1's entry count and bytes per message.
    pub attributes: Option<(u32, u32)>,
    /// The open message's attribute bytes.
    pub attribute: Option<Vec<u8>>,
    /// TSY1's entries, and each style index with its uses (by index).
    pub styles: Option<(usize, Vec<(u32, usize)>)>,
    pub label_slots: Option<u32>,
    pub labels: usize,
}

/// A column of the Messages tab to order by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Column {
    #[default]
    Index,
    Label,
    Text,
    Lines,
    Size,
    State,
}

/// One row of the Messages tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageRow {
    pub index: usize,
    pub label: String,
    pub first: String,
    pub lines: usize,
    /// The encoded size, `None` while the markup does not parse.
    pub bytes: Option<usize>,
    pub changed: bool,
    /// A line too wide, a page too long or a choice too wide.
    pub over: bool,
    pub unknown_tags: bool,
}

impl MessageRow {
    /// The state in words: changed, over limits, unknown tags, markup error.
    pub fn state(&self) -> String {
        let mut words = Vec::new();
        if self.changed {
            words.push("changed");
        }
        if self.bytes.is_none() {
            words.push("markup error");
        }
        if self.over {
            words.push("over limits");
        }
        if self.unknown_tags {
            words.push("unknown tags");
        }
        words.join(", ")
    }

    fn rank(&self) -> u8 {
        u8::from(self.changed)
            + 2 * u8::from(self.over || self.unknown_tags || self.bytes.is_none())
    }
}

/// One row of the Languages tab: a message in every part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageRow {
    pub index: usize,
    pub label: String,
    /// The first line per part; `None` where the part has no such message.
    pub cells: Vec<Option<String>>,
    /// The widest line over the parts: its width, its part and whether it is over the box.
    pub widest: Option<(u32, usize, bool)>,
}

/// The CSV row of the Languages tab.
#[derive(Debug, Clone, Default)]
pub struct CsvBox {
    pub path: String,
    /// Export replaces a file that is there.
    pub replace: bool,
    /// The last dry run: the CSV it read and what it found.
    pub checked: Option<(String, ImportReport)>,
    pub result: Option<Status>,
}

impl ExpertView {
    /// Closes the topmost overlay on screen (the tag list, then the find bar, both in the
    /// Editor tab only); false when none was shown.
    pub fn close_overlay(&mut self) -> bool {
        if self.tab != ExpertTab::Editor {
            return false;
        }
        if self.complete.take().is_some() {
            return true;
        }
        self.find.take().is_some()
    }
}

impl TextPane {
    pub fn open(project: &Path) -> Result<TextPane, String> {
        // the members of SARC and NARC files come from the file tree, by their kinds
        let text = citrustool::front::text::open(project)
            .map_err(|e| e.to_string())?
            .leave_nested_to_tree();
        let mut pane = TextPane {
            project: project.to_path_buf(),
            text,
            entries: BTreeMap::new(),
            open: None,
            leave: None,
            pending_select: None,
            expert: false,
            flow: None,
            flow_drafts: Default::default(),
            plain: None,
            map: None,
            course_tables: false,
            plain_drafts: Default::default(),
            plain_error: None,
            colors: None,
            file_tags: None,
            size_check: None,
            load_error: None,
            moved: None,
            pending_message: None,
            saved: None,
            wrote: None,
            fonts: BTreeMap::new(),
            index_shown: false,
            member: None,
            archive_text: false,
            catalogue: None,
            msbp_problem: None,
            checks: None,
            gf_base: None,
            gf_checks: None,
            find_cache: None,
            replace_undo: None,
            idle: IDLE,
            drawn_expert: None,
            undo_epoch: 0,
            view: ExpertView::default(),
            tag_index: None,
            message_rows: None,
            language_rows: None,
            sections: None,
            tag_table: None,
            limit_groups: None,
            format_info: None,
            #[cfg(test)]
            tag_scans: 0,
            #[cfg(test)]
            checked_messages: 0,
            #[cfg(test)]
            counted_messages: 0,
            #[cfg(test)]
            members_added: 0,
            members_key: None,
        };
        pane.text.index_in_background();
        pane.refresh_entries();
        Ok(pane)
    }

    pub fn refresh_entries(&mut self) {
        self.index_shown = self.text.index_ready();
        self.entries = self
            .text
            .files_so_far()
            .into_iter()
            .map(|e| (e.path.clone(), e))
            .collect();
    }

    /// Lists the MSBT entries of GARC archives (address, size, changed) as message files, so
    /// CitrusTool-Text opens them; the profile's classes match file names, which entries lack.
    pub fn add_members(&mut self, members: &BTreeMap<String, (u64, bool)>) {
        #[cfg(test)]
        {
            self.members_added += 1;
        }
        let Some(class) = self.text.profile.class("messages").cloned() else {
            return;
        };
        for (path, &(size, changed)) in members {
            if self.entries.contains_key(path) {
                continue;
            }
            let romfs = path
                .split_once("/romfs/")
                .map_or(path.as_str(), |(_, rest)| rest)
                .to_string();
            self.entries.insert(
                path.clone(),
                TextEntry {
                    path: path.clone(),
                    romfs,
                    class: Some(class.clone()),
                    changed,
                    size,
                },
            );
        }
    }

    /// Adds the text files inside archives once they have been found; whether it is still looking.
    pub fn poll_index(&mut self) -> bool {
        if self.index_shown {
            return false;
        }
        if self.text.index_ready() {
            self.refresh_entries();
            // the project's colours and MSBP may be inside an archive
            self.colors = None;
            self.catalogue = None;
            self.msbp_problem = None;
            self.checks = None;
            self.tag_table = None;
            self.limit_groups = None;
            self.message_rows = None;
            return false;
        }
        true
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

    /// A flow or plain text with changes not saved, if any.
    pub fn unsaved_flow(&self) -> Option<&str> {
        self.flow
            .as_ref()
            .filter(|f| f.unsaved())
            .map(|f| f.path.as_str())
            .or(self.flow_drafts.keys().next().map(String::as_str))
            .or(self
                .plain
                .as_ref()
                .filter(|p| p.text != p.saved || self.types_on_the_map())
                .map(|p| p.path.as_str()))
            .or(self.plain_drafts.keys().next().map(String::as_str))
    }

    /// Whether a value beside the map of a course is being typed.
    fn types_on_the_map(&self) -> bool {
        self.map.as_ref().is_some_and(|m| m.typed.is_some())
    }

    /// Opens the plain file at `path`, with what was not saved of it.
    pub fn choose_plain(&mut self, path: &str) -> Result<(), String> {
        if self.plain.as_ref().is_some_and(|p| p.path == path) {
            return Ok(());
        }
        if let Some((_, why)) = self.plain_error.as_ref().filter(|(p, _)| p == path) {
            return Err(why.clone());
        }
        self.settle_course();
        if let Some(old) = self.plain.take().filter(|p| p.text != p.saved) {
            self.plain_drafts.insert(old.path, old.text);
        }
        let (saved, encoding, _) = match self.text.plain(path) {
            Ok(read) => read,
            Err(e) => {
                self.plain_error = Some((path.to_string(), e.to_string()));
                return Err(e.to_string());
            }
        };
        self.plain_error = None;
        let text = self
            .plain_drafts
            .remove(path)
            .unwrap_or_else(|| saved.clone());
        self.plain = Some(OpenPlain {
            path: path.to_string(),
            text,
            saved,
            encoding,
            status: None,
        });
        Ok(())
    }

    /// Writes the open plain file.
    pub fn save_plain(&mut self) {
        self.settle_course();
        let Some(open) = self.plain.as_mut() else {
            return;
        };
        let map = self.map.as_mut().filter(|m| m.path == open.path);
        let refused = map.and_then(|m| m.take_refused(&open.text));
        // of the file before it is written; what is wrong with the text shows when saving
        let note = (self.text.plain_note(&open.path, &open.text)).unwrap_or_default();
        open.status = Some(match self.text.save_plain(&open.path, &open.text) {
            Ok(written) => {
                open.saved = open.text.clone();
                self.wrote = written.then(|| open.path.clone());
                let mut said =
                    "Saved to the project; Restore original brings the file back".to_string();
                if let Some(note) = note {
                    said = format!("{said}. {note}");
                }
                match refused {
                    Some(why) => {
                        crate::state::Status::Error(format!("{said}. Not taken over: {why}"))
                    }
                    None => crate::state::Status::Info(said),
                }
            }
            Err(err) => crate::state::Status::Error(format!("Not saved: {err}")),
        });
    }

    /// Puts the open plain file back as unpacked.
    pub fn restore_plain(&mut self) {
        let Some(path) = self.plain.as_ref().map(|p| p.path.clone()) else {
            return;
        };
        let result = self.text.restore_file(&path);
        if matches!(result, Ok(true)) {
            self.wrote = Some(path.clone());
        }
        if let Some(map) = self.map.as_mut().filter(|m| m.path == path) {
            map.take_refused("");
        }
        self.plain = None;
        self.plain_drafts.remove(&path);
        let _ = self.choose_plain(&path);
        if let Some(open) = self.plain.as_mut() {
            open.status = Some(match result {
                Ok(_) => crate::state::Status::Info("Restored as unpacked".into()),
                Err(err) => crate::state::Status::Error(format!("Not restored: {err}")),
            });
        }
    }

    /// Opens the flow at `path`, with what was not saved of it; false when it cannot be read.
    pub fn choose_flow(&mut self, path: &str) -> Result<(), String> {
        if self.flow.as_ref().is_some_and(|f| f.path == path) {
            return Ok(());
        }
        if let Some(old) = self.flow.take().filter(OpenFlow::unsaved) {
            self.flow_drafts.insert(old.path, old.bytes);
        }
        let (saved, flow) = self.text.flow(path).map_err(|e| e.to_string())?;
        let mut open = OpenFlow {
            path: path.to_string(),
            bytes: saved.clone(),
            saved,
            flow,
            node: 0,
            status: None,
        };
        if let Some(draft) = self.flow_drafts.remove(path) {
            open.change(|_| Ok(draft));
        }
        self.flow = Some(open);
        Ok(())
    }

    /// Writes the open flow.
    pub fn save_flow(&mut self) {
        let Some(open) = self.flow.as_mut() else {
            return;
        };
        match self.text.save_flow(&open.path, &open.bytes) {
            Ok(written) => {
                self.wrote = written.then(|| open.path.clone());
                open.saved = open.bytes.clone();
                open.status = Some(crate::state::Status::Info(
                    "Saved to the project; Restore original brings the file back".into(),
                ));
            }
            Err(err) => {
                open.status = Some(crate::state::Status::Error(format!("Not saved: {err}")));
            }
        }
    }

    /// Puts the open flow back as unpacked.
    pub fn restore_flow(&mut self) {
        let Some(path) = self.flow.as_ref().map(|f| f.path.clone()) else {
            return;
        };
        let result = self.text.restore_file(&path);
        if matches!(result, Ok(true)) {
            self.wrote = Some(path.clone());
        }
        self.flow = None;
        self.flow_drafts.remove(&path);
        let _ = self.choose_flow(&path);
        if let Some(open) = self.flow.as_mut() {
            open.status = Some(match result {
                Ok(_) => crate::state::Status::Info("Restored as unpacked".into()),
                Err(err) => crate::state::Status::Error(format!("Not restored: {err}")),
            });
        }
    }

    /// Chooses the file at `path`: it opens, unless the open one has unsaved edits (then
    /// [`TextPane::leave`] asks first).
    pub fn choose(&mut self, path: &str) {
        if self.open.as_ref().is_some_and(|o| o.path == path) {
            return;
        }
        // a file that could not be read is read again only on Refresh
        if self.load_error.as_ref().is_some_and(|(p, _)| p == path) {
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
        // what the expert view computed from the file as it was
        self.file_tags = None;
        self.size_check = None;
        self.checks = None;
        self.gf_base = None;
        self.gf_checks = None;
        self.find_cache = None;
        self.replace_undo = None;
        self.message_rows = None;
        self.language_rows = None;
        self.sections = None;
        self.tag_table = None;
        self.limit_groups = None;
        self.format_info = None;
        self.view.raw_text = None;
        self.view.complete = None;
        self.view.revert_all = false;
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
        self.open = Some(OpenFile::new(
            path,
            self.text.class_of(path),
            file,
            original,
        ));
        if let Some((_, part, index)) = self.pending_message.take_if(|(p, _, _)| p == path)
            && let Some(open) = self.open.as_mut()
        {
            open.part = part.min(open.file.parts.len().saturating_sub(1));
            open.index = index;
        }
    }

    /// The font the open file's text box is measured with.
    pub fn font(&mut self) -> Option<Arc<FontWidths>> {
        let class = self.open.as_ref()?.class?;
        let text = &self.text;
        self.fonts
            .entry(class.id.clone())
            .or_insert_with(|| text.font(class).map(Arc::new))
            .clone()
    }

    /// The lines per page of the open file's text box, when the box counts them.
    pub fn box_lines(&self) -> Option<u32> {
        self.open.as_ref()?.class?.text_box.as_ref()?.lines
    }

    /// The fit check of the selected message, when its class has a text box.
    pub fn fit(&mut self) -> Option<Result<Fit, MarkupError>> {
        let open = self.open.as_ref().filter(|o| o.has_message())?;
        let text_box = open.class?.text_box.clone()?;
        let tokens = open.parsed(&self.text);
        let profile = self.text.profile;
        let font = self.font()?;
        Some(tokens.map(|tokens| measure(&tokens, profile, &text_box, &font)))
    }

    /// Saves the unsaved edits; false when one does not parse (nothing is saved then).
    pub fn save(&mut self) -> bool {
        let Some(open) = self.open.as_mut() else {
            return false;
        };
        if let Some((&(part, index), (_, why))) = open.broken.iter().next() {
            open.result = Some(Status::Error(format!(
                "{} #{index}: the raw text does not parse ({why}). Nothing was saved.",
                self.text.profile.part_name(part)
            )));
            open.part = part;
            open.index = index;
            return false;
        }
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
                self.saved = Some(path);
                true
            }
            Err(err) => {
                open.result = Some(Status::Error(format!("Not saved: {err}")));
                false
            }
        }
    }

    /// The open file with its unsaved edits applied, or the first edit that does not parse.
    fn edited_file(&self) -> Option<Result<TextFile, String>> {
        let open = self.open.as_ref()?;
        let mut file = open.file.clone();
        for (&(part, index), draft) in &open.drafts {
            match markup::parse(draft, self.text.profile) {
                Ok(tokens) => file.parts[part].messages[index].set_tokens(tokens),
                Err(err) => {
                    return Some(Err(format!(
                        "{} #{index}: {err}",
                        self.text.profile.part_name(part)
                    )));
                }
            }
        }
        Some(Ok(file))
    }

    /// What saving now would give: sizes against the original and the class's limit. Computed
    /// again once the edits change and then rest for [`TextPane::idle`].
    pub fn size_report(&mut self) -> Option<Result<citrustool_text::project::SaveReport, String>> {
        let open = self.open.as_ref()?;
        let key = open.generation;
        let rested = open.changed_at.elapsed() >= self.idle;
        let stale = self.size_check.as_ref().is_none_or(|(k, _)| *k != key);
        if stale && (rested || self.size_check.is_none()) {
            let path = open.path.clone();
            let report = self
                .edited_file()?
                .and_then(|file| self.text.report(&path, &file).map_err(|e| e.to_string()));
            self.size_check = Some((key, report));
        }
        self.size_check.as_ref().map(|(_, r)| r.clone())
    }

    /// The project's colours (read once).
    pub fn colors(&mut self) -> &[citrustool_text::msbp::NamedColor] {
        let text = &self.text;
        self.colors.get_or_insert_with(|| text.colors())
    }

    /// The tags of the open part, grouped by name, the most used instances first (at most 12
    /// per name). Read again when the file or part changes.
    pub fn file_tags(&mut self) -> &[TagUses] {
        let Some(open) = self.open.as_ref() else {
            return &[];
        };
        let key = (open.path.clone(), open.part);
        if self.file_tags.as_ref().is_none_or(|(k, _)| *k != key) {
            let mut counts: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
            let messages = open
                .file
                .parts
                .get(open.part)
                .map_or(0, |p| p.messages.len());
            for i in 0..messages {
                let shown = open.markup(&self.text, open.part, i);
                for tag in markup::tags(&shown) {
                    *counts
                        .entry(tag_name(tag).to_string())
                        .or_default()
                        .entry(tag.to_string())
                        .or_default() += 1;
                }
            }
            let grouped = counts
                .into_iter()
                .map(|(name, uses)| {
                    let mut uses: Vec<(String, usize)> = uses.into_iter().collect();
                    uses.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                    (name, uses.into_iter().take(12).map(|(t, _)| t).collect())
                })
                .collect();
            self.file_tags = Some((key, grouped));
        }
        self.file_tags.as_ref().map_or(&[], |(_, t)| t.as_slice())
    }

    /// The project's MSBP catalogue, read once (`None` without a readable MSBP).
    pub fn catalogue(&mut self) -> Option<Arc<citrustool_text::msbp::Catalogue>> {
        let text = &self.text;
        self.catalogue
            .get_or_insert_with(|| text.catalogue().map(Arc::new))
            .clone()
    }

    /// Why the project's MSBP cannot be read, found once; `None` when it can or there is none.
    pub fn msbp_problem(&mut self) -> Option<&str> {
        let text = &self.text;
        self.msbp_problem
            .get_or_insert_with(|| text.msbp_problem())
            .as_deref()
    }

    /// The undo epoch for editors drawn in `expert` (or simple) mode: a switch between the two
    /// starts a new one, so the editors start their undo history from the current text.
    pub fn undo_epoch(&mut self, expert: bool) -> u64 {
        if self.drawn_expert.is_some_and(|e| e != expert) {
            self.undo_epoch += 1;
        }
        self.drawn_expert = Some(expert);
        self.undo_epoch
    }

    /// Whether a file-wide result (size) waits for the edits to rest; the view draws again
    /// after [`TextPane::idle`] then.
    pub fn settling(&self) -> bool {
        let Some(open) = self.open.as_ref() else {
            return false;
        };
        let behind = |k: u64| k != open.generation;
        self.size_check.as_ref().is_some_and(|(k, _)| behind(*k))
            || self.checks.as_ref().is_some_and(|c| {
                open.class.and_then(|c| c.heap_limit).is_some() && behind(c.size_generation)
            })
    }

    /// The rules the changed lines of the open Game Freak text break against its originals, with
    /// the drafts that parse applied (those that do not are counted, [`TextPane::unparsed`]).
    fn gf_violations(&mut self, generation: u64) -> &[citrustool_text::checks::Violation] {
        // the font is picked by the index thread: never waited for here, taken once it is there
        let font = self.text.gf_font_ready();
        let stale = match &self.gf_base {
            None => true,
            Some(Ok(base)) => !base.1.pixels && font.is_some(),
            Some(Err(_)) => false,
        };
        if stale {
            let path = self
                .open
                .as_ref()
                .map(|o| o.path.clone())
                .unwrap_or_default();
            let original = match self.text.original(&path) {
                Ok(Some(original)) => Ok(original),
                Ok(None) => self
                    .open
                    .as_ref()
                    .map(|o| o.file.clone())
                    .ok_or_else(|| "no file is open".to_string()),
                Err(err) => Err(format!("its original cannot be read: {err}")),
            };
            self.gf_base = Some(original.map(|o| {
                let b = citrustool_text::checks::gf_box(&o, font);
                Arc::new((o, b))
            }));
            self.gf_checks = None;
        }
        if self
            .gf_checks
            .as_ref()
            .is_none_or(|(g, ..)| *g != generation)
        {
            let mut unparsed = 0;
            let file = self.open.as_ref().map(|open| {
                let mut file = open.file.clone();
                for (&(part, index), draft) in &open.drafts {
                    match markup::parse(draft, self.text.profile) {
                        Ok(tokens) => file.parts[part].messages[index].set_tokens(tokens),
                        Err(_) => unparsed += 1,
                    }
                }
                file
            });
            let found = match (&self.gf_base, file) {
                (Some(Ok(base)), Some(file)) => {
                    citrustool_text::checks::gf_limits(&file, &base.0, &base.1, font)
                }
                _ => Vec::new(),
            };
            self.gf_checks = Some((generation, found, unparsed));
        }
        self.gf_checks
            .as_ref()
            .map_or(&[], |(_, v, _)| v.as_slice())
    }

    /// The yardstick of the open Game Freak text, or why there is none.
    pub fn gf_yardstick(&mut self) -> Option<Result<citrustool_text::checks::GfBox, String>> {
        self.violations();
        match self.gf_base.as_ref()? {
            Ok(base) => Some(Ok(base.1)),
            Err(why) => Some(Err(why.clone())),
        }
    }

    /// The rules the open file breaks with its unsaved edits, in the order `checks::check`
    /// gives. Each message is checked once for its text: an edit checks only that message
    /// again; the file size waits until the edits rest. Messages that do not parse are left
    /// out ([`TextPane::unparsed`] counts them).
    pub fn violations(&mut self) -> &[citrustool_text::checks::Violation] {
        use citrustool_text::checks::{Checker, label_violations, order, size_violation};
        let Some(generation) = self.open.as_ref().map(OpenFile::generation) else {
            return &[];
        };
        if self.is_gf() {
            return self.gf_violations(generation);
        }
        let font = self.font();
        let catalogue = self.catalogue();
        let Some(open) = self.open.as_ref() else {
            return &[];
        };
        let profile = self.text.profile;
        let checker = Checker::new(&open.path, profile, font.as_deref(), catalogue.as_deref());
        #[cfg(test)]
        let mut checked = 0;
        let checks = self.checks.get_or_insert_with(|| {
            let saved = open
                .file
                .parts
                .iter()
                .enumerate()
                .map(|(part, msbt)| {
                    msbt.messages
                        .iter()
                        .enumerate()
                        .map(|(i, m)| {
                            #[cfg(test)]
                            {
                                checked += 1;
                            }
                            checker.message(part, i, m.tokens())
                        })
                        .collect()
                })
                .collect();
            let labels = open
                .file
                .parts
                .iter()
                .enumerate()
                .map(|(part, msbt)| label_violations(&msbt.labels, part))
                .collect();
            Checks {
                generation: 0,
                saved,
                labels,
                drafted: Default::default(),
                size: None,
                size_generation: 0,
                all: Vec::new(),
                unparsed: 0,
            }
        });
        let limit = open.class.and_then(|c| c.heap_limit);
        let size_due = limit.is_some()
            && checks.size_generation != generation
            && (open.changed_at.elapsed() >= self.idle || checks.size_generation == 0);
        if checks.generation != generation || size_due {
            if checks.generation != generation {
                checks
                    .drafted
                    .retain(|key, _| open.drafts.contains_key(key));
                for (&(part, i), draft) in &open.drafts {
                    let hash = hash_of(draft);
                    if checks
                        .drafted
                        .get(&(part, i))
                        .is_some_and(|(h, _)| *h == hash)
                    {
                        continue;
                    }
                    #[cfg(test)]
                    {
                        checked += 1;
                    }
                    let found = markup::parse(draft, profile)
                        .ok()
                        .map(|tokens| checker.message(part, i, &tokens));
                    checks.drafted.insert((part, i), (hash, found));
                }
            }
            let mut unparsed = 0;
            let mut all = Vec::new();
            for (part, messages) in checks.saved.iter().enumerate() {
                let mut found = Vec::new();
                for (i, saved) in messages.iter().enumerate() {
                    if open.broken.contains_key(&(part, i)) {
                        unparsed += 1;
                        continue;
                    }
                    match checks.drafted.get(&(part, i)) {
                        Some((_, Some(drafted))) => found.extend(drafted.iter().cloned()),
                        Some((_, None)) => unparsed += 1,
                        None => found.extend(saved.iter().cloned()),
                    }
                }
                found.extend(checks.labels[part].iter().cloned());
                order(&mut found);
                all.extend(found);
            }
            if size_due {
                checks.size = match (unparsed, limit) {
                    (0, Some(limit)) => {
                        let mut file = open.file.clone();
                        for (&(part, i), draft) in &open.drafts {
                            if let Ok(tokens) = markup::parse(draft, profile) {
                                file.parts[part].messages[i].set_tokens(tokens);
                            }
                        }
                        // a file that cannot be written has no size to judge
                        file.problem()
                            .is_none()
                            .then(|| size_violation(file.to_bytes().len(), limit))
                            .flatten()
                    }
                    _ => None,
                };
                checks.size_generation = generation;
            }
            if let Some(size) = &checks.size {
                all.insert(0, size.clone());
            }
            checks.all = all;
            checks.unparsed = unparsed;
            checks.generation = generation;
        }
        #[cfg(test)]
        {
            self.checked_messages += checked;
        }
        self.checks.as_ref().map_or(&[], |c| c.all.as_slice())
    }

    /// How many messages the checks skip because their edit does not parse.
    pub fn unparsed(&mut self) -> usize {
        self.violations();
        if self.is_gf() {
            return self.gf_checks.as_ref().map_or(0, |(.., n)| *n);
        }
        self.checks.as_ref().map_or(0, |c| c.unparsed)
    }

    /// The messages of the open part that use the tag `name`; looked for again only when the
    /// tag, the part or the edits change.
    pub fn tag_messages(&mut self, name: &str) -> &[usize] {
        use std::hash::{Hash, Hasher};
        let Some(open) = self.open.as_ref() else {
            return &[];
        };
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (name, open.part, open.generation).hash(&mut hasher);
        let key = hasher.finish();
        if self.tag_index.as_ref().is_none_or(|(k, _)| *k != key) {
            #[cfg(test)]
            {
                self.tag_scans += 1;
            }
            let found = with_tag(open, &self.text, open.part, name);
            self.tag_index = Some((key, found));
        }
        self.tag_index.as_ref().map_or(&[], |(_, v)| v.as_slice())
    }

    /// Shows the messages using the tag `name` in the Editor: in the open language when it
    /// uses the tag, else in the first that does.
    pub fn show_tag(&mut self, name: &str) {
        self.view.list = ListFilter::Tag(name.to_string());
        self.view.tab = ExpertTab::Editor;
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let parts = open.file.parts.len();
        let found = std::iter::once(open.part)
            .chain(0..parts)
            .map(|part| (part, with_tag(open, &self.text, part, name)))
            .find(|(_, found)| !found.is_empty());
        if let Some((part, found)) = found {
            if part != open.part || !found.contains(&open.index) {
                open.index = found[0];
            }
            open.part = part;
        }
    }

    /// The Messages tab's rows: the open part's messages in the view's order. Built again only
    /// when the edits, the part or the order change.
    pub fn messages_table(&mut self) -> Arc<[MessageRow]> {
        use citrustool_text::checks::Rule;
        use std::hash::{Hash, Hasher};
        let Some(open) = self.open.as_ref() else {
            return Arc::from([]);
        };
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (open.generation, open.part, self.view.sort).hash(&mut hasher);
        let key = hasher.finish();
        if self.message_rows.as_ref().is_none_or(|(k, _)| *k != key) {
            let violations = self.violations().to_vec();
            let Some(open) = self.open.as_ref() else {
                return Arc::from([]);
            };
            let (text, part) = (&self.text, open.part);
            let msbt = &open.file.parts[part];
            let mut rows: Vec<MessageRow> = (0..msbt.messages.len())
                .map(|i| {
                    let markup = open.markup(text, part, i);
                    let tokens = match open.drafts.get(&(part, i)) {
                        Some(draft) => markup::parse(draft, text.profile).ok(),
                        None => Some(msbt.messages[i].tokens().to_vec()),
                    };
                    let mine = || {
                        violations
                            .iter()
                            .filter(move |v| v.part == Some(part) && v.message == Some(i))
                    };
                    MessageRow {
                        index: i,
                        label: msbt.labels[i].clone().unwrap_or_else(|| format!("#{i}")),
                        first: open.preview_at(text, part, i),
                        lines: markup.split('\n').count(),
                        bytes: tokens.and_then(|t| {
                            if msbt.is_gf() {
                                // the words as stored, terminator included
                                citrustool_text::gftext::words_of(&t)
                                    .ok()
                                    .map(|w| 2 * w.len())
                            } else {
                                Some(citrustool_text::lms::encode(&t, msbt.encoding).len())
                            }
                        }),
                        changed: open.changed(i),
                        over: mine().any(|v| {
                            matches!(v.rule, Rule::BoxWidth | Rule::BoxLines | Rule::ChoiceWidth)
                        }),
                        unknown_tags: mine().any(|v| v.rule == Rule::UnknownTag),
                    }
                })
                .collect();
            let (column, down) = self.view.sort;
            rows.sort_by(|a, b| {
                let order = match column {
                    Column::Index => a.index.cmp(&b.index),
                    Column::Label => a.label.cmp(&b.label),
                    Column::Text => a.first.to_lowercase().cmp(&b.first.to_lowercase()),
                    Column::Lines => a.lines.cmp(&b.lines),
                    Column::Size => a.bytes.cmp(&b.bytes),
                    Column::State => a.rank().cmp(&b.rank()),
                };
                if down { order.reverse() } else { order }.then(a.index.cmp(&b.index))
            });
            self.message_rows = Some((key, rows.into()));
        }
        self.message_rows
            .as_ref()
            .map_or_else(|| Arc::from([]), |(_, r)| r.clone())
    }

    /// The Languages tab's rows: each message in every part, with its widest line when the
    /// class has a text box and its font is there. Built again only when the edits change.
    pub fn language_rows(&mut self) -> Arc<[LanguageRow]> {
        let Some(key) = self.open.as_ref().map(OpenFile::generation) else {
            return Arc::from([]);
        };
        if self.language_rows.as_ref().is_none_or(|(k, _)| *k != key) {
            let font = self.font();
            let Some(open) = self.open.as_ref() else {
                return Arc::from([]);
            };
            let text = &self.text;
            let text_box = open.class.and_then(|c| c.text_box.clone());
            let parts = &open.file.parts;
            let count = parts.iter().map(|p| p.messages.len()).max().unwrap_or(0);
            let rows: Vec<LanguageRow> = (0..count)
                .map(|i| {
                    let has = |part: usize| i < parts[part].messages.len();
                    let widest = match (&text_box, &font) {
                        (Some(text_box), Some(font)) => (0..parts.len())
                            .filter(|&part| has(part))
                            .filter_map(|part| {
                                let tokens =
                                    markup::parse(&open.markup(text, part, i), text.profile)
                                        .ok()?;
                                let fit = measure(&tokens, text.profile, text_box, font);
                                let line = fit.pages.iter().flatten().max_by_key(|l| l.width)?;
                                Some((line.width, part, line.over().is_some()))
                            })
                            // the first of equals
                            .fold(None, |best: Option<(u32, usize, bool)>, w| match best {
                                Some(b) if b.0 >= w.0 => Some(b),
                                _ => Some(w),
                            }),
                        _ => None,
                    };
                    LanguageRow {
                        index: i,
                        label: parts
                            .iter()
                            .find_map(|p| p.labels.get(i).cloned().flatten())
                            .unwrap_or_else(|| format!("#{i}")),
                        cells: (0..parts.len())
                            .map(|part| has(part).then(|| open.preview_at(text, part, i)))
                            .collect(),
                        widest,
                    }
                })
                .collect();
            self.language_rows = Some((key, rows.into()));
        }
        self.language_rows
            .as_ref()
            .map_or_else(|| Arc::from([]), |(_, r)| r.clone())
    }

    /// Each part's sections as Save would write them (as saved while an edit does not parse).
    /// Found again only when the edits change.
    pub fn sections(&mut self) -> Arc<[Vec<SectionInfo>]> {
        let Some(key) = self.open.as_ref().map(OpenFile::generation) else {
            return Arc::from([]);
        };
        if self.sections.as_ref().is_none_or(|(k, _)| *k != key) {
            let file = match self.edited_file() {
                Some(Ok(file)) => file,
                _ => match self.open.as_ref() {
                    Some(open) => open.file.clone(),
                    None => return Arc::from([]),
                },
            };
            let found: Vec<Vec<SectionInfo>> = file
                .parts
                .iter()
                .map(citrustool_text::lms::Msbt::sections)
                .collect();
            self.sections = Some((key, found.into()));
        }
        self.sections
            .as_ref()
            .map_or_else(|| Arc::from([]), |(_, r)| r.clone())
    }

    /// The open file with its edits, or as saved while an edit does not parse.
    /// Whether the open file is Game Freak text.
    pub fn is_gf(&self) -> bool {
        self.open.as_ref().is_some_and(|o| o.file.is_gf())
    }

    fn file_now(&self) -> Option<TextFile> {
        match self.edited_file() {
            Some(Ok(file)) => Some(file),
            _ => self.open.as_ref().map(|o| o.file.clone()),
        }
    }

    /// The Tags tab's rows: the MSBP's tags (or the profile's names when it lists none), then
    /// the tags the file uses that neither knows, with their uses. Built again only when the
    /// edits change.
    pub fn tag_table(&mut self) -> Arc<TagTable> {
        use std::collections::{BTreeMap, HashSet};
        let key = self.open.as_ref().map_or(0, OpenFile::generation);
        if self.tag_table.as_ref().is_none_or(|(k, _)| *k != key) {
            let catalogue = self.catalogue();
            let uses: BTreeMap<(u16, u16), usize> = self
                .file_now()
                .map(|f| citrustool_text::checks::tag_uses(&f))
                .unwrap_or_default()
                .into_iter()
                .map(|u| ((u.group, u.kind), u.count))
                .collect();
            let used = |g: u16, k: u16| uses.get(&(g, k)).copied().unwrap_or(0);
            let profile = self.text.profile;
            let problem = self.msbp_problem().map(str::to_string);
            let source = match (&catalogue, problem) {
                (None, Some(why)) => TagSource::Unreadable(why),
                (None, None) => TagSource::NoMsbp,
                (Some(c), _) if c.groups.is_empty() => c
                    .problems
                    .iter()
                    .find(|p| matches!(&p.magic, b"TGG2" | b"TAG2" | b"TGP2" | b"TGL2"))
                    .map_or(TagSource::NoTagList, |p| {
                        TagSource::TagsUnreadable(
                            String::from_utf8_lossy(&p.magic).into_owned(),
                            p.why.clone(),
                        )
                    }),
                (Some(_), _) => TagSource::Catalogue,
            };
            let mut rows = Vec::new();
            let mut seen = HashSet::new();
            let mut groups = 0;
            match (&catalogue, &source) {
                (Some(c), TagSource::Catalogue) => {
                    groups = c.groups.len();
                    for g in &c.groups {
                        for t in &g.tags {
                            if seen.insert((g.index, t.index)) {
                                rows.push(TagRow {
                                    group: g.index,
                                    kind: t.index,
                                    name: t.name.clone(),
                                    group_name: Some(g.name.clone()),
                                    params: t.params.clone(),
                                    used: used(g.index, t.index),
                                    known: TagKnown::Catalogue,
                                });
                            }
                        }
                    }
                }
                _ => {
                    for t in profile.all_tags() {
                        if seen.insert((t.group, t.kind)) {
                            rows.push(TagRow {
                                group: t.group,
                                kind: t.kind,
                                name: t.name.clone(),
                                group_name: None,
                                params: Vec::new(),
                                used: used(t.group, t.kind),
                                known: TagKnown::Profile,
                            });
                        }
                    }
                }
            }
            for (&(group, kind), &count) in &uses {
                if seen.insert((group, kind)) {
                    rows.push(TagRow {
                        group,
                        kind,
                        name: profile
                            .tag(group, kind)
                            .map_or_else(|| format!("{group}.{kind}"), |t| t.name.clone()),
                        group_name: None,
                        params: Vec::new(),
                        used: count,
                        known: TagKnown::Unknown,
                    });
                }
            }
            rows.sort_by_key(|r| (r.group, r.kind));
            let table = TagTable {
                source,
                rows,
                groups,
            };
            self.tag_table = Some((key, Arc::new(table)));
        }
        self.tag_table
            .as_ref()
            .map(|(_, t)| t.clone())
            .expect("just built")
    }

    /// The Limits tab's groups: the rules the open file breaks, by rule and then by message
    /// (each message once, with every detail). Built again only when the edits change.
    pub fn limit_groups(&mut self) -> Arc<[LimitGroup]> {
        use std::collections::BTreeMap;
        let Some(key) = self.open.as_ref().map(OpenFile::generation) else {
            return Arc::from([]);
        };
        if self.limit_groups.as_ref().is_none_or(|(k, _)| *k != key) {
            let violations = self.violations().to_vec();
            let Some(open) = self.open.as_ref() else {
                return Arc::from([]);
            };
            type ByMessage = BTreeMap<(Option<usize>, Option<usize>), Vec<String>>;
            let mut by_rule: BTreeMap<citrustool_text::checks::Rule, ByMessage> = BTreeMap::new();
            for v in violations {
                by_rule
                    .entry(v.rule)
                    .or_default()
                    .entry((v.message, v.part))
                    .or_default()
                    .push(v.detail);
            }
            let groups: Vec<LimitGroup> = by_rule
                .into_iter()
                .map(|(rule, messages)| LimitGroup {
                    rule,
                    rows: messages
                        .into_iter()
                        .map(|((message, part), details)| LimitRow {
                            part,
                            message,
                            label: match (part, message) {
                                (Some(p), Some(i)) => open
                                    .file
                                    .parts
                                    .get(p)
                                    .and_then(|m| m.labels.get(i).cloned().flatten())
                                    .unwrap_or_else(|| format!("#{i}")),
                                _ => "File".into(),
                            },
                            details,
                        })
                        .collect(),
                })
                .collect();
            self.limit_groups = Some((key, groups.into()));
        }
        self.limit_groups
            .as_ref()
            .map_or_else(|| Arc::from([]), |(_, g)| g.clone())
    }

    /// The Format tab's facts about the open part as Save would write it. Built again only
    /// when the edits, the part or the message change.
    pub fn format_info(&mut self) -> Option<Arc<FormatInfo>> {
        use std::hash::{Hash, Hasher};
        let open = self.open.as_ref()?;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (open.generation, open.part, open.index).hash(&mut hasher);
        let key = hasher.finish();
        if self.format_info.as_ref().is_none_or(|(k, _)| *k != key) {
            let (part, index) = (open.part, open.index);
            let file = self.file_now()?;
            let msbt = file.parts.get(part)?;
            let read = |b: &[u8], at: usize| {
                b.get(at..at + 4)
                    .map(|v| u32::from_le_bytes(v.try_into().unwrap_or_default()))
            };
            let attributes = msbt
                .section_data(b"ATR1")
                .and_then(|d| Some((read(d, 0)?, read(d, 4)?)));
            let styles = msbt.section_data(b"TSY1").map(|d| {
                let mut uses: std::collections::BTreeMap<u32, usize> = Default::default();
                let indices: Vec<u32> = d
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| u32::from_le_bytes(*c))
                    .collect();
                for i in &indices {
                    *uses.entry(*i).or_default() += 1;
                }
                (indices.len(), uses.into_iter().collect())
            });
            let info = FormatInfo {
                header: msbt.header_info(),
                sections: msbt.sections(),
                messages: msbt.messages.len(),
                attributes,
                attribute: msbt.attribute(index).map(<[u8]>::to_vec),
                styles,
                label_slots: msbt.label_slots(),
                labels: msbt.labels.iter().filter(|l| l.is_some()).count(),
            };
            self.format_info = Some((key, Arc::new(info)));
        }
        self.format_info.as_ref().map(|(_, f)| f.clone())
    }

    /// Exports the open file's text (every part) to the CSV box's path.
    pub fn csv_export(&mut self) {
        let Some(open) = self.open.as_ref() else {
            return;
        };
        let csv = &mut self.view.csv;
        let out = PathBuf::from(csv.path.trim());
        if out.as_os_str().is_empty() {
            return;
        }
        let scope = Scope {
            class: None,
            file: Some(open.path.clone()),
        };
        csv.result = Some(
            match csv_io::export(&self.text, &scope, &out, csv.replace) {
                Ok(report) => Status::Info(format!(
                    "Exported {} to {}{}",
                    count(report.rows, "message", "messages"),
                    out.display(),
                    if open.unsaved() > 0 {
                        " as saved: the unsaved edits are not in it"
                    } else {
                        ""
                    }
                )),
                Err(err) => Status::Error(format!("Not exported: {err}")),
            },
        );
    }

    /// The dry run of importing the CSV box's file: what would change; nothing is written.
    pub fn csv_check(&mut self) {
        let csv = &mut self.view.csv;
        let path = csv.path.trim().to_string();
        if path.is_empty() {
            return;
        }
        csv.checked = None;
        match csv_io::import(&self.text, Path::new(&path), false) {
            Ok(report) => {
                csv.result = None;
                csv.checked = Some((path, report));
            }
            Err(err) => csv.result = Some(Status::Error(format!("Not read: {err}"))),
        }
    }

    /// Why the checked import cannot be applied here, if it cannot.
    pub fn csv_blocked(&self) -> Option<&'static str> {
        let open = self.open.as_ref()?;
        let csv = &self.view.csv;
        let Some((path, report)) = csv.checked.as_ref() else {
            return Some("Check the import first.");
        };
        if *path != csv.path.trim() {
            return Some("Check this CSV first.");
        }
        if !report.errors.is_empty() {
            return Some("A row has an error: fix the CSV and check it again.");
        }
        if report.changed.is_empty() {
            return Some("Nothing would change.");
        }
        if report.changed.iter().any(|r| r.file != open.path) {
            return Some("The CSV changes other files too; import it from the Text card.");
        }
        if open.unsaved() > 0 {
            return Some("Save or revert the unsaved edits first.");
        }
        None
    }

    /// Imports the checked CSV into the open file (written at once, as the Text card does) and
    /// reads the file again. The CSV is checked once more first: it may have changed since.
    pub fn csv_apply(&mut self) {
        if self.csv_blocked().is_some() {
            return;
        }
        self.csv_check();
        if let Some(why) = self.csv_blocked() {
            self.view.csv.result = Some(Status::Error(format!(
                "Not imported: the CSV changed since the check. {why}"
            )));
            return;
        }
        let Some(open) = self.open.as_ref() else {
            return;
        };
        let (path, part, index) = (open.path.clone(), open.part, open.index);
        let Some((csv, _)) = self.view.csv.checked.take() else {
            return;
        };
        let result = match csv_io::import(&self.text, Path::new(&csv), true) {
            Ok(report) if report.written.is_empty() => Status::Error(
                "Nothing was written: a row has an error. Check the import again.".into(),
            ),
            Ok(report) => Status::Info(format!(
                "Imported: {} written",
                count(report.changed.len(), "message", "messages")
            )),
            Err(err) => Status::Error(format!("Not imported: {err}")),
        };
        if matches!(result, Status::Info(_)) {
            self.load(&path);
            if let Some(open) = self.open.as_mut() {
                (open.part, open.index) = (part, index);
            }
            self.refresh_entries();
            self.saved = Some(path);
        }
        self.view.csv.result = Some(result);
    }

    /// The messages (part, index) find and replace go through in `scope`.
    fn scope_messages(&self, scope: FindScope) -> Vec<(usize, usize)> {
        let Some(open) = self.open.as_ref() else {
            return Vec::new();
        };
        let part = |n: usize| {
            let count = open.file.parts.get(n).map_or(0, |p| p.messages.len());
            (0..count).map(move |i| (n, i))
        };
        match scope {
            FindScope::Message if open.has_message() => vec![(open.part, open.index)],
            FindScope::Message => Vec::new(),
            FindScope::Language => part(open.part).collect(),
            FindScope::All => (0..open.file.parts.len()).flat_map(part).collect(),
        }
    }

    /// How many matches the find bar has in its scope, and in how many messages. The pattern
    /// is compiled once; each message is counted once for its text, so an edit counts only
    /// that message again.
    pub fn find_count(&mut self) -> Option<Result<(usize, usize), String>> {
        let find = self.view.find.as_ref()?;
        let open = self.open.as_ref()?;
        let r = &find.replace;
        if r.pattern.is_empty() {
            return Some(Ok((0, 0)));
        }
        let query = (r.pattern.clone(), r.regex, r.case, open.path.clone());
        let key = (open.generation, find.scope, open.part, open.index);
        if self.find_cache.as_ref().is_none_or(|c| c.query != query) {
            self.find_cache = Some(FindCache {
                matcher: r.compile(),
                query,
                counts: Default::default(),
                key: (0, find.scope, 0, 0),
                total: Ok((0, 0)),
            });
        } else if self.find_cache.as_ref().is_some_and(|c| c.key == key) {
            return self.find_cache.as_ref().map(|c| c.total.clone());
        }
        let scope = self.scope_messages(find.scope);
        let cache = self.find_cache.as_mut()?;
        cache.key = key;
        cache.total = match &cache.matcher {
            Err(err) => Err(err.clone()),
            Ok(matcher) => {
                let mut total = (0, 0);
                for at in scope {
                    let draft = open.drafts.get(&at).map(|d| hash_of(d));
                    let n = match cache.counts.get(&at) {
                        Some(&(h, n)) if h == draft => n,
                        _ => {
                            #[cfg(test)]
                            {
                                self.counted_messages += 1;
                            }
                            let n = matcher.count(&open.markup(&self.text, at.0, at.1));
                            cache.counts.insert(at, (draft, n));
                            n
                        }
                    };
                    if n > 0 {
                        total = (total.0 + n, total.1 + 1);
                    }
                }
                Ok(total)
            }
        };
        Some(cache.total.clone())
    }

    /// Replaces the find bar's matches in the selected message, or with `all` in its whole
    /// scope; the results are unsaved edits. Gives the matches and messages replaced. Replace
    /// all can be taken back as one step ([`TextPane::undo_replace`]).
    pub fn replace(&mut self, all: bool) -> Result<(usize, usize), String> {
        let Some(find) = self.view.find.clone() else {
            return Ok((0, 0));
        };
        let replacer = find.replace.compile()?;
        let targets = self.scope_messages(if all { find.scope } else { FindScope::Message });
        let Some(open) = self.open.as_mut() else {
            return Ok((0, 0));
        };
        let mut done = (0, 0);
        let mut undo = Vec::new();
        for (part, index) in targets {
            let before = open.markup(&self.text, part, index);
            let (now, n) = replacer.replace_in(&before);
            if n > 0 {
                open.edit_at(&self.text, part, index, now.clone());
                undo.push(((part, index), before, now));
                done = (done.0 + n, done.1 + 1);
            }
        }
        if all && !undo.is_empty() {
            self.replace_undo = Some(undo);
        }
        self.view.raw_text = None;
        Ok(done)
    }

    /// Whether the last Replace all can be taken back.
    pub fn can_undo_replace(&self) -> bool {
        self.replace_undo.is_some()
    }

    /// Takes the last Replace all back: each message it changed gets its markup from before,
    /// unless it was edited since. Gives how many messages went back.
    pub fn undo_replace(&mut self) -> usize {
        let (Some(undo), Some(open)) = (self.replace_undo.take(), self.open.as_mut()) else {
            return 0;
        };
        let mut back = 0;
        for ((part, index), before, after) in undo {
            if open.markup(&self.text, part, index) == after && open.broken((part, index)).is_none()
            {
                open.edit_at(&self.text, part, index, before);
                back += 1;
            }
        }
        self.view.raw_text = None;
        open.result = Some(Status::Info(format!(
            "Took the replace back in {}",
            count(back, "message", "messages")
        )));
        back
    }

    /// Drops every unsaved edit of the open file (Revert all, after its question).
    pub fn revert_all(&mut self) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let dropped = open.unsaved();
        open.clear_drafts();
        open.result = Some(Status::Info(format!(
            "Dropped {}",
            count(dropped, "unsaved edit", "unsaved edits")
        )));
        self.view.raw_text = None;
        self.view.revert_all = false;
        self.replace_undo = None;
    }

    /// Puts the whole open file back as unpacked, dropping its unsaved edits.
    pub fn restore_file(&mut self) {
        let Some(open) = self.open.as_ref() else {
            return;
        };
        let (path, part, index) = (open.path.clone(), open.part, open.index);
        let restored = match self.text.restore_file(&path) {
            Ok(restored) => restored,
            Err(err) => {
                // nothing changed on disk: the edits stay
                if let Some(open) = self.open.as_mut() {
                    open.result = Some(Status::Error(format!("Not restored: {err}")));
                }
                return;
            }
        };
        self.wrote = restored.then(|| path.clone());
        self.load(&path);
        if let Some(open) = self.open.as_mut() {
            (open.part, open.index) = (part, index);
            let outside = citrustool::front::still_changed(&self.project, &path);
            let said = match (restored, outside) {
                (true, false) => "Restored the file as unpacked",
                (true, true) => {
                    "Restored the file as it was before CitrusTool first changed it; another \
                     program had changed it by then"
                }
                (false, false) => "The file is as unpacked already",
                (false, true) => {
                    "Another program changed the file and left no original: unpack the title \
                     again to get it back"
                }
            };
            open.result = Some(Status::Info(said.into()));
        }
        self.refresh_entries();
    }

    /// Drops the unsaved edits of the open file.
    pub fn discard(&mut self) {
        if let Some(open) = self.open.as_mut() {
            open.clear_drafts();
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
        } else {
            // the tree goes back to the open file, so the question does not come again
            self.moved = self.open.as_ref().map(|o| o.path.clone());
            self.pending_message = None;
        }
    }

    /// Puts the selected message of the original back (and saves the file).
    pub fn restore_message(&mut self) {
        let Some(open) = self.open.as_ref() else {
            return;
        };
        let (path, part, index) = (open.path.clone(), open.part, open.index);
        let result = self.text.restore_message(&path, part, index);
        self.wrote = result.is_ok().then(|| path.clone());
        let (drafts, broken) = (open.drafts.clone(), open.broken.clone());
        self.load(&path);
        if let Some(open) = self.open.as_mut() {
            open.drafts = drafts;
            open.broken = broken;
            open.remove_draft((part, index));
            (open.part, open.index) = (part, index);
            open.result = Some(match result {
                Ok(report) => Status::Info(format!("Restored: {}", save_summary(&report))),
                Err(err) => Status::Error(err.to_string()),
            });
        }
        self.refresh_entries();
    }
}

/// The messages of `part` whose markup uses the tag `name`.
fn with_tag(open: &OpenFile, text: &TextProject, part: usize, name: &str) -> Vec<usize> {
    let count = open.file.parts.get(part).map_or(0, |p| p.messages.len());
    (0..count)
        .filter(|&i| {
            markup::tags(&open.markup(text, part, i))
                .iter()
                .any(|t| tag_name(t) == name)
        })
        .collect()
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
    Check,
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
    /// Only this text file (its project path); all when empty.
    pub export_file: String,
    /// The last check of the project's text: its project, the report, whether all could be read.
    pub checked: Option<(PathBuf, String, bool)>,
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
    Checked(PathBuf, String, bool),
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
                let Some(old) = self
                    .texts
                    .iter()
                    .position(|t| t.unsaved() == 0 && t.unsaved_flow().is_none())
                else {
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
            if let Some(open) = t.open.as_ref().filter(|o| o.unsaved() > 0) {
                return Some((t.project.clone(), open.path.clone()));
            }
            t.unsaved_flow().map(|f| (t.project.clone(), f.to_string()))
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
            if let Some(open) = pane.open.as_mut().filter(|o| o.path == hit.path) {
                open.part = hit.part;
                open.index = hit.index;
                open.filter.clear();
            } else {
                // shown once the file opens, now or after the leave question
                pane.pending_message = Some((hit.path.clone(), hit.part, hit.index));
                pane.choose(&hit.path);
            }
            if !in_view {
                pane.pending_select = Some(hit.path.clone());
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
                TextDone::Checked(_, _, unreadable) => {
                    if *unreadable {
                        "Checked; some files could not be read".to_string()
                    } else {
                        "Checked".to_string()
                    }
                }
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

    /// Checks the selected project's text in the background: lines too wide, files too large.
    pub fn text_check(&mut self) {
        let Some(project) = self.text_project() else {
            return;
        };
        let class = self.text_card.class.clone();
        self.text_start("check the text".into(), move |_| {
            let (report, unreadable) =
                citrustool::text_cmd::check_text(&project, class.as_deref())?;
            Ok(TextDone::Checked(project, report, unreadable))
        });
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
        let only = self.text_card.export_file.trim().to_string();
        let scope = Scope {
            class: self.text_card.class.clone(),
            file: (!only.is_empty()).then_some(only),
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
        if apply
            && self
                .texts
                .iter()
                .any(|t| t.project == project && t.unsaved() > 0)
        {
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
            TextDone::Checked(project, report, unreadable) => {
                self.text_card.checked = Some((project, report, unreadable));
            }
            TextDone::Imported(project, csv, report, applied) => {
                if applied {
                    // the files changed on disk: read them again
                    for pane in self.texts.iter_mut().filter(|t| t.project == project) {
                        pane.refresh_entries();
                        match pane.open.as_mut() {
                            // unsaved edits are never dropped; they are now on the old text
                            Some(open) if open.unsaved() > 0 => {
                                open.result = Some(Status::Error(
                                    "The import changed files on disk. Your unsaved edits are \
                                     on the text from before it."
                                        .into(),
                                ));
                            }
                            Some(open) => {
                                let path = open.path.clone();
                                pane.load(&path);
                            }
                            None => {}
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
            TextTask::Check => self.text_check(),
            TextTask::Import => self.text_import(false),
        }
    }
}

/// Marks the file at `path` changed in a Files tree (and the folders above it), after a save;
/// a new file stays new.
pub fn mark_saved(tree: &mut [citrustool::front::files::FileNode], path: &str) -> bool {
    use citrustool::front::files::FileState;
    for node in tree {
        let found = if node.path == path {
            true
        } else if node.dir && path.starts_with(&format!("{}/", node.path)) {
            mark_saved(&mut node.children, path)
        } else {
            false
        };
        if found {
            if node.state == FileState::Unchanged {
                node.state = FileState::Changed;
            }
            return true;
        }
    }
    false
}

/// The problems of a fit, for the preview's footer.
pub fn problems(fit: &Fit) -> Vec<String> {
    fit_problems(fit)
}

/// The fit in one line: whether it fits, and "Fits: 2 of 3 lines" (the fullest page against the
/// box's lines) or "Too long: line 2 is 12 px over" (the first line past the width).
pub fn fit_line(fit: &Fit, lines: Option<u32>) -> (bool, String) {
    let pages = fit.pages.len();
    let mut over = fit.pages.iter().enumerate().flat_map(|(p, page)| {
        page.iter()
            .enumerate()
            .filter_map(move |(l, line)| line.over().map(|o| (p, l, o)))
    });
    if let Some((p, l, px)) = over.next() {
        let at = if pages > 1 {
            format!("page {}, line {}", p + 1, l + 1)
        } else {
            format!("line {}", l + 1)
        };
        let more = over.count();
        let more = if more > 0 {
            format!(" ({more} more)")
        } else {
            String::new()
        };
        return (false, format!("Too long: {at} is {px} px over{more}"));
    }
    let used = fit.pages.iter().map(Vec::len).max().unwrap_or(0);
    let mut line = match lines {
        Some(n) => format!("Fits: {used} of {n} lines"),
        None if used == 1 => "Fits: 1 line".to_string(),
        None => format!("Fits: {used} lines"),
    };
    if pages > 1 {
        line.push_str(&format!(", {pages} pages"));
    }
    (true, line)
}

/// A tag name and its most used instances in a part ("color", ["{color:2}", …]).
pub type TagUses = (String, Vec<String>);

/// A tag's name: "color" for `{color:2}`, "5.8" for `{5.8:0a00}`, "/color" for `{/color}`.
pub fn tag_name(tag: &str) -> &str {
    let inner = tag.trim_start_matches('{').trim_end_matches('}');
    inner.split([':', '|']).next().unwrap_or(inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use citrustool::front::files::{FileNode, FileState};

    fn node(path: &str, dir: bool, state: FileState, children: Vec<FileNode>) -> FileNode {
        FileNode {
            path: path.into(),
            name: path.rsplit('/').next().unwrap().into(),
            dir,
            state,
            size: None,
            kind: None,
            children,
            hash: None,
        }
    }

    #[test]
    fn a_saved_file_is_marked_changed_in_the_tree() {
        let mut tree = vec![node(
            "0000",
            true,
            FileState::Unchanged,
            vec![
                node("0000/a.umsbt", false, FileState::Unchanged, vec![]),
                node("0000/b.umsbt", false, FileState::New, vec![]),
            ],
        )];
        mark_saved(&mut tree, "0000/a.umsbt");
        mark_saved(&mut tree, "0000/b.umsbt");
        assert_eq!(tree[0].state, FileState::Changed);
        assert_eq!(tree[0].children[0].state, FileState::Changed);
        assert_eq!(
            tree[0].children[1].state,
            FileState::New,
            "a new file stays new"
        );
    }

    #[test]
    fn import_waits_for_unsaved_edits_of_the_project_in_any_pane() {
        let f = citrustool::front::testing::fixture();
        let project = f.dir.path().join("project");
        let second = f.dir.path().join("second");
        citrustool::ops::extract(
            &f.dir.path().join("game.cia"),
            &second,
            Some(&f.keys),
            false,
            &citrus_core::output::Cancel::default(),
        )
        .unwrap();
        let talk = "0000/romfs/Script/Talk/T.umsbt";
        for dir in [&project, &second] {
            let path = dir.join(talk);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(
                path,
                citrustool_text::testing::umsbt_bytes(&[citrustool_text::testing::msbt_bytes(&[
                    ("001", "Hi"),
                ])]),
            )
            .unwrap();
        }
        let mut state = GuiState::new(f.dir.path().into(), Some(f.keys.clone()));
        state.run_now = true;
        for dir in [&second, &project] {
            let mut pane = TextPane::open(dir).unwrap();
            pane.load(talk);
            let text = pane.text.clone();
            pane.open.as_mut().unwrap().edit(&text, "Hey".into());
            state.texts.push(pane);
        }
        state.listing.selected = state
            .listing
            .entries
            .iter()
            .position(|e| e.name == "project/")
            .unwrap();
        state.sync_form();
        state.text_card.csv = f.dir.path().join("x.csv").display().to_string();
        state.text_import(true);
        assert!(
            matches!(&state.status, Some(Status::Error(s)) if s.contains("unsaved")),
            "{:?}",
            state.status
        );
        // a finished import never drops a pane's unsaved edits
        *state.text_slot.lock().unwrap() = Some(TextDone::Imported(
            project.clone(),
            String::new(),
            ImportReport::default(),
            true,
        ));
        state.text_done();
        let pane = state.texts.iter().find(|t| t.project == project).unwrap();
        assert_eq!(pane.unsaved(), 1);
    }

    /// A pane on the fixture's project with one talk file of two messages.
    fn talk_pane() -> (citrustool::front::testing::Fixture, TextPane, &'static str) {
        let f = citrustool::front::testing::fixture();
        let project = f.dir.path().join("project");
        let talk = "0000/romfs/Script/Talk/T.umsbt";
        let path = project.join(talk);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            path,
            citrustool_text::testing::umsbt_bytes(&[citrustool_text::testing::msbt_bytes(&[
                ("001", "Hi"),
                ("002", "Yo"),
            ])]),
        )
        .unwrap();
        let mut pane = TextPane::open(&project).unwrap();
        pane.load(talk);
        (f, pane, talk)
    }

    #[test]
    fn every_draft_change_counts_the_generation_up() {
        let (_f, mut pane, _) = talk_pane();
        let text = pane.text.clone();
        let open = pane.open.as_mut().unwrap();
        let mut last = open.generation();
        let mut step = |open: &mut OpenFile, change: &dyn Fn(&mut OpenFile)| {
            change(open);
            assert_ne!(open.generation(), last);
            last = open.generation();
        };
        step(open, &|o| o.edit(&text, "Hey".into()));
        step(open, &|o| o.set_draft((0, 1), "There".into()));
        step(open, &|o| o.remove_draft((0, 1)));
        step(open, &|o| o.set_broken((0, 1), "[0.3".into(), "why".into()));
        step(open, &|o| o.clear_drafts());
        // the same text again is no change
        open.edit(&text, "Hi".into());
        assert_eq!(open.generation(), last);
    }

    #[test]
    fn a_message_file_in_a_sarc_inside_a_darc_is_listed_once() {
        let (f, pane, _) = talk_pane();
        let msbt = citrustool_text::testing::msbt_bytes(&[("1", "Inside")]);
        let sarc = citrustool_archive::testing::sarc_bytes(false, 0x10, &[("in.msbt", &msbt)]);
        let archive = citrustool_texture::testing::darc_bytes(&[
            ("message/a.msbt", msbt.clone()),
            ("pack.sarc", sarc),
        ]);
        let file = "0000/romfs/layout/msg_LZ.bin";
        let full = f.dir.path().join("project").join(file);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, citrustool_texture::lz11::compress(&archive)).unwrap();
        let mut pane = TextPane::open(&pane.project).unwrap();
        for _ in 0..1000 {
            if pane.text.index_ready() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        pane.poll_index();
        // the file tree routes the same members, by their kinds
        let routed: BTreeMap<String, (u64, bool)> = [
            format!("{file}::message/a.msbt"),
            format!("{file}::pack.sarc::in.msbt"),
        ]
        .into_iter()
        .map(|p| (p, (msbt.len() as u64, false)))
        .collect();
        pane.add_members(&routed);
        pane.refresh_entries();
        pane.add_members(&routed);
        let inside: Vec<&TextEntry> = pane
            .entries
            .values()
            .filter(|e| e.path.starts_with(file))
            .collect();
        assert_eq!(inside.len(), 2, "each once: {inside:?}");
        let romfs: std::collections::BTreeSet<&str> =
            inside.iter().map(|e| e.romfs.as_str()).collect();
        assert_eq!(romfs.len(), 2, "no second spelling of one file");
    }

    #[test]
    fn the_catalogue_is_read_again_once_the_archives_are_indexed() {
        let (f, pane, talk) = talk_pane();
        let archive = citrustool_texture::testing::darc_bytes(&[(
            "message/x.msbp",
            citrustool_text::testing::msbp_bytes(&[("Red", [210, 60, 60, 255])], true),
        )]);
        let dir = f.dir.path().join("project/0000/romfs/layout");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("msg_LZ.bin"),
            citrustool_texture::lz11::compress(&archive),
        )
        .unwrap();
        let mut pane = TextPane::open(&pane.project).unwrap();
        pane.load(talk);
        // as if read before the index found the MSBP inside the archive
        pane.catalogue = Some(None);
        pane.index_shown = false;
        for _ in 0..1000 {
            if pane.text.index_ready() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!pane.poll_index());
        assert!(pane.catalogue().is_some(), "found inside the archive");
    }

    #[test]
    fn a_checked_import_with_row_errors_cannot_be_applied() {
        let (f, mut pane, _) = talk_pane();
        let csv = f.dir.path().join("t.csv");
        pane.view.csv.path = csv.display().to_string();
        pane.csv_export();
        let written = std::fs::read_to_string(&csv).unwrap();
        // one row changed, one row naming a message that is not there
        let mut lines: Vec<String> = written.lines().map(str::to_string).collect();
        let row = lines.iter().position(|l| l.contains("Hi")).unwrap();
        lines[row] = lines[row].replace("Hi", "Hello");
        lines.push(lines[row].replace("001", "999"));
        std::fs::write(&csv, lines.join("\n") + "\n").unwrap();
        pane.csv_check();
        let (_, report) = pane.view.csv.checked.as_ref().unwrap();
        assert!(!report.errors.is_empty(), "{report:?}");
        assert_eq!(
            pane.csv_blocked(),
            Some("A row has an error: fix the CSV and check it again.")
        );
    }

    #[test]
    fn a_csv_export_says_unsaved_edits_are_not_in_it() {
        let (f, mut pane, _) = talk_pane();
        let text = pane.text.clone();
        pane.open.as_mut().unwrap().edit(&text, "Hey".into());
        pane.view.csv.path = f.dir.path().join("t.csv").display().to_string();
        pane.csv_export();
        assert!(
            matches!(&pane.view.csv.result, Some(Status::Info(s)) if s.contains("the unsaved edits are not in it")),
            "{:?}",
            pane.view.csv.result
        );
    }

    #[test]
    fn esc_closes_only_an_overlay_on_screen() {
        let mut view = ExpertView {
            find: Some(FindBar::default()),
            tab: ExpertTab::Messages,
            ..Default::default()
        };
        assert!(!view.close_overlay(), "the find bar is not on screen");
        assert!(view.find.is_some());
        view.tab = ExpertTab::Editor;
        assert!(view.close_overlay());
        assert!(view.find.is_none());
    }
}
