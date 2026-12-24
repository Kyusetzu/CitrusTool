//! A project's files with what changed since unpacking: the explorer's tree, how its rows read
//! and what choosing one does, and the facts of a file no tool opens.

use eframe::egui::{self, RichText, Ui};

use crate::icons::Icon;
use crate::look::Tokens;
use crate::state::GuiState;
use crate::widgets::{self, MarkGround};
use citrustool::front::files::{FileNode, FileState};
use citrustool::front::kinds::Category;

/// The reading states of `project`'s files: failed or cancelled (with Refresh), or being read.
/// Starts the read when nothing runs. Returns whether the files are read.
pub(super) fn reading(ui: &mut Ui, state: &mut GuiState, project: &std::path::Path) -> bool {
    let t = crate::look::of(ui);
    let idle = state.running().is_none();
    if let Some((_, why)) = state.files_failed.clone().filter(|(p, _)| *p == project) {
        // cancelled or failed: read again only when asked
        ui.add(
            egui::Label::new(
                RichText::new(format!(
                    "The files were not read ({why}). Refresh to read again."
                ))
                .color(t.roles.warning),
            )
            .wrap(),
        );
        let refresh = widgets::outlined(&t, "Refresh").enabled(idle);
        if ui.add(refresh).clicked() {
            state.refresh_files();
        }
        return false;
    }
    if !state.files.as_ref().is_some_and(|f| f.project == project) {
        // a view read for another project is never shown; this one is read now
        if idle {
            state.load_files();
        }
        if !state.files.as_ref().is_some_and(|f| f.project == project) {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label(if idle {
                    "Reading the project's files…"
                } else {
                    "Waiting for the running action to end…"
                });
            });
            return false;
        }
    }
    true
}

/// What the text pane did since the last frame: the archive texts it found, the file it moved
/// to (a search hit, the answer to the leave question) and the file it saved.
pub(super) fn sync_text(ui: &Ui, state: &mut GuiState, project: &std::path::Path) {
    // the text pane opens with the view, so the tree can name text files; those inside archives
    // arrive when their search is through
    if state.text_pane().is_some_and(|pane| pane.poll_index()) {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(200));
    }
    if let (Some(pane), Some(view)) = (
        state.texts.iter_mut().find(|t| t.project == project),
        state.files.as_mut(),
    ) && let Some(path) = pane.pending_select.take().or_else(|| pane.moved.take())
    {
        // an entry of a GARC is a row of its own; a file inside another archive (a DARC's
        // member) shows under its archive
        let garc_entry = crate::archive::written_in(&view.archives, &path).is_some();
        if garc_entry {
            view.selected = Some(path);
        } else if let Some(archive) = citrustool_archive::address::parent(&path) {
            view.selected = Some(archive.to_string());
            pane.member = Some(path.clone());
            pane.archive_text = true;
        } else {
            view.selected = Some(path);
        }
    }
    // the MSBT entries of archives are message files too: listed when the files, the archive
    // reads or the pane's own list changed
    let generation = state.archives_generation;
    if let (Some(pane), Some(view)) = (
        state.texts.iter_mut().find(|t| t.project == project),
        state.files.as_ref(),
    ) && !view.text_members.is_empty()
        && pane.members_key != Some((view.stamp, generation, pane.entries.len()))
    {
        pane.add_members(&view.text_members);
        pane.members_key = Some((view.stamp, generation, pane.entries.len()));
    }
    // a file the text pane saved is changed now
    let saved = state
        .texts
        .iter_mut()
        .find(|t| t.project == project)
        .and_then(|t| t.saved.take());
    // a saved member of any container changed it: the files are read again (a GARC's entry
    // also goes into its kind cache)
    if let Some(path) = saved.as_deref()
        && path.contains(citrustool_archive::address::JOIN)
    {
        state.wrote_member(path);
        state.files_wrote = true;
    }
    if let (Some(path), Some(view)) = (saved, state.files.as_mut())
        && crate::text::mark_saved(&mut view.tree, &path)
    {
        view.changes = citrustool::front::files::changes_only(&view.tree);
        view.changed = citrustool::front::files::changed_count(&view.tree);
    }
}

/// What the other tools wrote into the project since the last frame: the files are read again,
/// so the tree's tags and the rail's count follow a save or a restore.
pub(super) fn sync_writes(ui: &Ui, state: &mut GuiState, project: &std::path::Path) {
    let ours = |p: &std::path::Path| p == project;
    let mut wrote = std::mem::take(&mut state.files_wrote);
    // the file each pane that wrote holds: a member's archive takes it into its kind cache
    let mut written = Vec::new();
    for (flag, path) in state
        .texture_panes
        .iter_mut()
        .filter(|t| ours(&t.project))
        .map(|t| (&mut t.wrote, t.open.as_ref().map(|o| o.path.clone())))
        .chain(
            state
                .audio_panes
                .iter_mut()
                .filter(|t| ours(&t.project))
                .map(|t| (&mut t.wrote, t.open.as_ref().map(|o| o.path.clone()))),
        )
        .chain(
            state
                .model_panes
                .iter_mut()
                .filter(|t| ours(&t.project))
                .map(|t| (&mut t.wrote, t.open.as_ref().map(|o| o.path.clone()))),
        )
        .chain(
            state
                .layout_panes
                .iter_mut()
                .filter(|t| ours(&t.project))
                .map(|t| (&mut t.wrote, t.open.as_ref().map(|o| o.path.clone()))),
        )
    {
        if std::mem::take(flag) {
            wrote = true;
            written.extend(path);
        }
    }
    for t in state.texts.iter_mut().filter(|t| ours(&t.project)) {
        if let Some(path) = t.wrote.take() {
            wrote = true;
            written.push(path);
        }
    }
    for path in written {
        state.wrote_member(&path);
    }
    if !wrote {
        return;
    }
    if state.running().is_some() {
        // read once the running action ends
        state.files_wrote = true;
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(200));
    } else {
        state.refresh_files();
    }
}

/// `tree` with only the files of the chip's category and the folders that hold one (all of it
/// without a chip).
pub(super) fn chip_filter(
    state: &GuiState,
    project: &std::path::Path,
    tree: Vec<FileNode>,
) -> Vec<FileNode> {
    let Some(view) = state.files.as_ref().filter(|v| v.show.is_some()) else {
        return tree;
    };
    let rows = Rows {
        pane: state.texts.iter().find(|t| t.project == project),
        textures: &view.texture_files,
        layouts: &view.layout_files,
        audio: &view.audio_files,
        models: &view.model_files,
        show: view.show,
        open_all: false,
        generation: 0,
        visible: std::cell::RefCell::new(Vec::new()),
        expert: std::cell::RefCell::new(false),
        span: egui::Rangef::NOTHING,
        archives: Archives::of(state, view),
    };
    fn keep(rows: &Rows, nodes: Vec<FileNode>) -> Vec<FileNode> {
        nodes
            .into_iter()
            .filter_map(|mut node| {
                if node.dir {
                    node.children = keep(rows, std::mem::take(&mut node.children));
                    (!node.children.is_empty()).then_some(node)
                } else if rows.shows_itself(&node) {
                    Some(node)
                } else {
                    // an archive stays with the entries of the chip's category
                    node.children = keep(rows, std::mem::take(&mut node.children));
                    (!node.children.is_empty()).then_some(node)
                }
            })
            .collect()
    }
    keep(&rows, tree)
}

/// The rows of `tree` with the open file highlighted; a click opens a file (after the leave
/// question of unsaved text), a double-click in its expert view.
pub(super) fn tree(
    ui: &mut Ui,
    state: &mut GuiState,
    project: &std::path::Path,
    tree: &[FileNode],
    searching: bool,
) {
    let spacing = ui.spacing_mut();
    spacing.item_spacing.y = 0.0;
    spacing.indent = INDENT;
    let mut chosen = None;
    let open_expert;
    let (wants, toggles);
    {
        let Some(view) = state.files.as_ref() else {
            return;
        };
        let rows = Rows {
            pane: state.texts.iter().find(|t| t.project == project),
            textures: &view.texture_files,
            layouts: &view.layout_files,
            audio: &view.audio_files,
            models: &view.model_files,
            // the chip filtered `tree` already ([`chip_filter`])
            show: None,
            open_all: searching,
            generation: state.files_generation,
            visible: std::cell::RefCell::new(Vec::new()),
            expert: std::cell::RefCell::new(false),
            span: ui.max_rect().x_range(),
            archives: Archives::of(state, view),
        };
        let selected = view.selected.as_deref();
        if tree.is_empty() || !tree.iter().any(|n| rows.shows(n)) {
            let empty = if searching {
                "No file matches."
            } else if view.only_changes {
                "Nothing changed since unpacking."
            } else {
                "No files."
            };
            let quiet = crate::look::of(ui).roles.on_surface_variant;
            ui.label(RichText::new(empty).color(quiet));
        }
        for node in tree {
            tree_row(ui, node, selected, &mut chosen, &rows);
        }
        step_focus(ui, &rows.visible.borrow());
        open_expert = rows.expert.into_inner();
        wants = rows.archives.wants.into_inner();
        toggles = rows.archives.toggles.into_inner();
    }
    // archives unfolded for the first time have their kinds read; packs fold and unfold
    for path in wants {
        state.read_archive(&path);
    }
    for (pack, open) in toggles {
        state.open_packs_version += 1;
        if open {
            state.open_packs.insert(pack);
        } else {
            state.open_packs.remove(&pack);
        }
    }
    if let Some(path) = chosen {
        choose(state, project, &path, open_expert);
    }
}

/// Opens `path` in the file view, asking first about unsaved text; `expert` (a double-click)
/// opens it in its expert view.
fn choose(state: &mut GuiState, project: &std::path::Path, path: &str, expert: bool) {
    let ask = state
        .texts
        .iter_mut()
        .find(|t| t.project == project)
        .is_some_and(|pane| pane.ask_before(path));
    if ask {
        // not while the leave question waits: the expert view would show the file being left
        return;
    }
    // a DARC's own image and an archive's own layout are entries of the archive in its tool: the
    // archive opens
    let darc = state
        .files
        .as_ref()
        .and_then(|view| archive_of_own_member(view, path).map(|d| (d, view)));
    let entry = darc.and_then(|(darc, view)| {
        let format = crate::archive::find(&view.tree, path)?
            .kind
            .as_ref()?
            .format;
        let inner = path
            .strip_prefix(darc)?
            .strip_prefix(citrustool_archive::address::JOIN)?;
        Some((format, (darc.to_string(), inner.to_string())))
    });
    (state.go_to_image, state.go_to_layout) = match entry {
        Some(("BCLIM" | "BFLIM", at)) => (Some(at), None),
        Some(("BCLYT", at)) => (None, Some(at)),
        _ => (None, None),
    };
    let path = darc.map_or(path, |(d, _)| d).to_string();
    let path = path.as_str();
    if let Some(view) = state.files.as_mut() {
        view.selected = Some(path.to_string());
    }
    if expert && let (_, Some(tool)) = super::single::mode_at(state, project, path) {
        super::single::enter_expert(state, tool);
    }
}

/// The archive holding `path` when `path` is one of its own entries that no tool takes by itself:
/// a DARC's images, layouts or layout animations when the DARC opens in CitrusTool-Texture (its
/// images) or as a layout, any other container's layouts and layout animations.
fn archive_of_own_member<'a>(view: &crate::state::FilesView, path: &'a str) -> Option<&'a str> {
    let darc = citrustool_archive::address::parent(path)?;
    let in_tool = |p: &str| view.texture_files.contains(p) || view.layout_files.contains(p);
    let member = crate::archive::find(&view.tree, path)?;
    let taken = in_tool(path)
        || view.audio_files.contains(path)
        || view.model_files.contains(path)
        || view.support_files.contains(path)
        || view.text_members.contains_key(path);
    // its images, and the layouts and animations its layout lists (a broken one by its name); any
    // other member stays itself and opens in hex
    let lower = path.to_ascii_lowercase();
    let (image, layout) = match &member.kind {
        Some(k) => (
            matches!(k.format, "BCLIM" | "BFLIM"),
            matches!(k.format, "BCLYT" | "BCLAN"),
        ),
        None => (
            false,
            lower.ends_with(".bclyt") || lower.ends_with(".bclan"),
        ),
    };
    let is_darc = crate::archive::find(&view.tree, darc)
        .and_then(|n| n.kind.as_ref())
        .is_some_and(|k| k.format == "DARC");
    let entry = (is_darc && in_tool(darc) && (image || layout))
        || (layout && view.layout_files.contains(darc));
    (entry && !taken).then_some(darc)
}

/// A module of the game's code.
pub(super) fn is_module(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.contains("/romfs/") && lower.ends_with(".cro")
}

/// The list of names in the game's own code that comes with the modules; it holds no code.
pub(super) fn is_name_list(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.contains("/romfs/") && lower.ends_with(".crs")
}

/// Writes the CRO at `path` as an ELF, outside the project only.
pub(super) fn module_export(
    project: &std::path::Path,
    path: &str,
    target: &std::path::Path,
) -> crate::state::Status {
    use crate::state::Status;
    let result = (|| -> Result<(), String> {
        let inside =
            citrus_core::output::lies_inside(project, target).map_err(|e| e.to_string())?;
        if inside {
            return Err(format!(
                "{} lies inside the project: write it elsewhere",
                target.display()
            ));
        }
        let bytes = std::fs::read(project.join(path)).map_err(|e| e.to_string())?;
        let elf = citrus_core::formats::cro::elf_of(&bytes).map_err(|e| e.to_string())?;
        citrus_core::output::write_file_atomic(
            target,
            &[],
            citrus_core::output::WriteOptions {
                force: true,
                private: false,
            },
            |w| w.write_all(&elf),
        )
        .map_err(|e| e.to_string())
    })();
    match result {
        Ok(()) => Status::Info(format!("Saved {}", target.display())),
        Err(why) => Status::Error(format!("Not saved: {why}")),
    }
}

/// What the rows of archives need: which are read or being read, what failed, the packs
/// unfolded, and what the rows ask for (reads, packs to fold or unfold).
pub(super) struct Archives<'a> {
    pub(super) kinds_read: &'a std::collections::BTreeSet<String>,
    pub(super) problems: &'a std::collections::BTreeMap<String, String>,
    pub(super) reading: &'a std::collections::HashMap<String, crate::archive::PendingRead>,
    pub(super) open_packs: &'a std::collections::BTreeSet<String>,
    /// How many archive reads arrived, how often packs were folded or unfolded and the tree
    /// filtered: the kept lines of an archive hold while these do.
    pub(super) generation: u64,
    pub(super) packs_version: u64,
    pub(super) filters: usize,
    /// Archives unfolded whose kinds are not read yet.
    pub(super) wants: std::cell::RefCell<Vec<String>>,
    /// Packs to unfold (true) or fold.
    pub(super) toggles: std::cell::RefCell<Vec<(String, bool)>>,
}

impl<'a> Archives<'a> {
    fn of(state: &'a GuiState, view: &'a crate::state::FilesView) -> Archives<'a> {
        Archives {
            kinds_read: &view.kinds_read,
            problems: &view.archive_problems,
            reading: &state.archive_reads,
            open_packs: &state.open_packs,
            generation: state.archives_generation,
            packs_version: state.open_packs_version,
            filters: state.explorer_filters,
            wants: Default::default(),
            toggles: Default::default(),
        }
    }
}

/// What tree rows need: the text pane's class words, and the category filter.
pub(super) struct Rows<'a> {
    pane: Option<&'a crate::text::TextPane>,
    /// The files CitrusTool-Texture edits.
    textures: &'a std::collections::BTreeSet<String>,
    /// The archives with layouts.
    layouts: &'a std::collections::BTreeSet<String>,
    /// The files CitrusTool-Audio edits.
    audio: &'a std::collections::BTreeSet<String>,
    /// The files with models CitrusTool-Model shows.
    models: &'a std::collections::BTreeSet<String>,
    show: Option<Category>,
    /// The file view's generation: a scroll to the open file once per generation.
    pub(super) generation: u64,
    /// The rows drawn, in order: their focus id and whether a folder.
    pub(super) visible: std::cell::RefCell<Vec<egui::Id>>,
    /// Every folder open: the tree is a search's result.
    pub(super) open_all: bool,
    /// Set by a double-click on an editable text file.
    expert: std::cell::RefCell<bool>,
    /// The width of the whole tree: a row's pill takes it, however far in the row is.
    span: egui::Rangef,
    pub(super) archives: Archives<'a>,
}

impl Rows<'_> {
    /// The pill of the row on `line`.
    fn pill(&self, line: egui::Rect) -> egui::Rect {
        egui::Rect::from_x_y_ranges(self.span, line.y_range())
    }

    /// What the file holds, not how it is packed; `None` where its name and head say all there is.
    fn held(&self, node: &FileNode) -> Option<Category> {
        // what is a kind of its own stays that, whichever tool opens it
        let own = node.kind.as_ref().map(|k| k.category).filter(|c| {
            matches!(
                c,
                Category::Font
                    | Category::Effect
                    | Category::Shader
                    | Category::System
                    | Category::Video
            )
        });
        if own.is_some() {
            own
        } else if self.models.contains(&node.path) {
            Some(Category::Model)
        } else if self.layouts.contains(&node.path) {
            Some(Category::Layout)
        } else if self.textures.contains(&node.path) {
            Some(Category::Texture)
        } else if self.audio.contains(&node.path) {
            Some(Category::Sound)
        } else if super::text::holds_text(self.pane, &node.path) {
            Some(Category::Text)
        } else {
            None
        }
    }

    /// A text file's class ("Dialogue"), else the file's category ("Model").
    fn word(&self, node: &FileNode) -> Option<String> {
        if let Some(held) = self.held(node) {
            return Some(held.label().to_string());
        }
        super::text::tree_word(self.pane, &node.path)
            .or_else(|| node.kind.as_ref().map(|k| k.category.label().to_string()))
    }

    /// Whether the node is shown: everything, or with the filter only files of its category
    /// and the folders that hold one.
    fn shows(&self, node: &FileNode) -> bool {
        if self.show.is_none() {
            return true;
        }
        if node.dir {
            node.children.iter().any(|c| self.shows(c))
        } else {
            // an archive shows with the entries of the category it holds
            self.shows_itself(node) || node.children.iter().any(|c| self.shows(c))
        }
    }

    /// Whether the file itself (not what it holds as entries) is of the filter's category.
    fn shows_itself(&self, node: &FileNode) -> bool {
        let Some(show) = self.show else {
            return true;
        };
        // an archive with a layout holds images too, a banner a model and a sound
        self.held(node).or(node.kind.as_ref().map(|k| k.category)) == Some(show)
            || (show == Category::Texture && self.textures.contains(&node.path))
            || (show == Category::Model && self.models.contains(&node.path))
            || (show == Category::Sound && self.audio.contains(&node.path))
    }
}

/// "Model files": a filter choice.
pub(super) fn files_of(category: Category) -> String {
    format!("{} files", category.label())
}

/// A focused row keeps its arrow keys from egui's spatial focus jumps: the tree moves them.
pub(super) fn hold_arrows(ui: &Ui, row: &egui::Response) {
    if row.has_focus() {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                row.id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..Default::default()
                },
            );
        });
    }
}

/// Up and Down move the focus between the visible rows in tree order, and stop at the ends.
fn step_focus(ui: &Ui, rows: &[egui::Id]) {
    let Some(at) = ui
        .memory(|m| m.focused())
        .and_then(|f| rows.iter().position(|id| *id == f))
    else {
        return;
    };
    let down = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown));
    let up = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp));
    let to = if down {
        (at + 1).min(rows.len() - 1)
    } else if up {
        at.saturating_sub(1)
    } else {
        return;
    };
    ui.memory_mut(|m| m.request_focus(rows[to]));
}

/// The indent of a level, and of a member's level in tight lines.
pub(super) const INDENT: f32 = 16.0;
pub(super) const TIGHT_INDENT: f32 = 12.0;
/// The room before a row's triangle and after its marks (inside the round ends).
const PAD_LEFT: f32 = 6.0;
const PAD_RIGHT: f32 = 14.0;
/// The triangle's slot (kept free where there is none), the symbol with its gap, and the gap
/// between a name and its marks.
const CARET: f32 = 20.0;
const SYMBOL: f32 = 18.0;
const SYMBOL_GAP: f32 = 6.0;
const MARK_GAP: f32 = 4.0;
/// The least a name keeps beside its symbol.
const NAME_LEAST: f32 = 40.0;

/// The height of a tree's row.
pub(super) fn row_height() -> f32 {
    crate::look::SIZE.tree_row
}

/// A row's place: its line, and where its triangle starts.
#[derive(Clone, Copy)]
pub(super) struct Place {
    pub(super) line: egui::Rect,
    pub(super) x: f32,
}

impl Place {
    /// A row on `line` as far in as the line itself.
    pub(super) fn on(line: egui::Rect) -> Place {
        Place {
            line,
            x: line.left() + PAD_LEFT,
        }
    }

    /// The same row `by` further in.
    pub(super) fn indented(self, by: f32) -> Place {
        Place {
            x: self.x + by,
            ..self
        }
    }
}

/// What a row says beside its kind and state: an archive being read, or not read whole.
pub(super) enum Note<'a> {
    Reading,
    Problem(&'a str),
}

impl Note<'_> {
    fn text(&self) -> &'static str {
        match self {
            Note::Reading => "Reading…",
            Note::Problem(_) => "Some entries not read",
        }
    }
}

/// The room the spinner takes before "Reading…".
const SPINNER: f32 = 14.0;

/// How a row fits its width: its kind tag and whether it is drawn, and whether the row is tight
/// without it.
pub(super) struct Fit {
    tag: Option<(String, f32)>,
    show_tag: bool,
    pub(super) tight: bool,
}

/// What gives way when a row is tight: the kind tag first, then the name is cut; the change
/// mark always stays whole.
pub(super) fn fit(ui: &Ui, node: &FileNode, place: Place, note: Option<&Note>, rows: &Rows) -> Fit {
    let t = crate::look::of(ui);
    let marks = node
        .state
        .word()
        .map_or(0.0, |w| widgets::mark_width(ui, &t, w) + MARK_GAP)
        + note.map_or(0.0, |n| note_width(ui, &t, n) + MARK_GAP);
    let room = place.line.right() - PAD_RIGHT - marks - place.x;
    let font = t.type_scale.title_small.font();
    let name = widgets::one_line(ui.painter(), &node.name, font, f32::INFINITY);
    let whole = CARET + SYMBOL + SYMBOL_GAP + name.size().x;
    let tag = rows.word(node).map(|word| {
        let width = widgets::mark_width(ui, &t, &word) + MARK_GAP;
        (word, width)
    });
    let with_tag = tag.as_ref().map(|(_, w)| whole + w);
    let show_tag = with_tag.is_some_and(|w| w <= room);
    Fit {
        tag,
        show_tag,
        tight: whole > room,
    }
}

fn note_width(ui: &Ui, t: &Tokens, note: &Note) -> f32 {
    let font = t.type_scale.body_small.font();
    let text = widgets::one_line(ui.painter(), note.text(), font, f32::INFINITY);
    let spinner = match note {
        Note::Reading => SPINNER + MARK_GAP,
        Note::Problem(_) => 0.0,
    };
    text.size().x + spinner
}

/// The triangle of a row that unfolds: pointing down while `open`.
fn paint_caret(ui: &Ui, rect: egui::Rect, open: bool, ink: egui::Color32) {
    let icon = if open {
        Icon::ExpandMore
    } else {
        Icon::ChevronRight
    };
    widgets::paint_icon(ui.painter(), icon, false, rect.center(), SYMBOL, ink);
}

fn caret_rect(place: Place) -> egui::Rect {
    egui::Rect::from_min_size(
        egui::pos2(place.x, place.line.top()),
        egui::vec2(CARET, place.line.height()),
    )
}

/// Draws a row's symbol and name at `place`, up to `right`; whether the name was cut.
fn paint_name(
    ui: &Ui,
    t: &Tokens,
    place: Place,
    (icon, ink): (Icon, egui::Color32),
    (name, content, selected): (&str, egui::Color32, bool),
    right: f32,
) -> bool {
    let y = place.line.center().y;
    let mut x = place.x + CARET;
    let font = if selected {
        t.type_scale.title_small.font()
    } else {
        t.type_scale.body_medium.font()
    };
    // far in, a name that is cut needs the symbol's room
    let whole = widgets::one_line(ui.painter(), name, font.clone(), f32::INFINITY);
    let least = whole.size().x.min(NAME_LEAST);
    if right - x >= SYMBOL + SYMBOL_GAP + least {
        let at = egui::pos2(x + SYMBOL / 2.0, y);
        widgets::paint_icon(ui.painter(), icon, selected, at, SYMBOL, ink);
        x += SYMBOL + SYMBOL_GAP;
    }
    let galley = widgets::one_line(ui.painter(), name, font, right - x);
    let cut = galley.elided;
    ui.painter()
        .galley(egui::pos2(x, y - galley.size().y / 2.0), galley, content);
    cut
}

/// The symbol of a file by what it holds.
fn symbol(node: &FileNode, rows: &Rows) -> Icon {
    if citrustool::front::files::is_container(node) && !node.children.is_empty() {
        return Icon::FolderZip;
    }
    match rows.held(node).or(node.kind.as_ref().map(|k| k.category)) {
        Some(Category::Text) => Icon::Chat,
        Some(Category::Model) => Icon::DeployedCode,
        Some(Category::Texture) => Icon::Image,
        Some(Category::Animation) => Icon::Animation,
        Some(Category::Layout) => Icon::Dashboard,
        Some(Category::Archive) => Icon::FolderZip,
        Some(Category::Font) => Icon::FontDownload,
        Some(Category::Sound) => Icon::VolumeUp,
        Some(Category::Video) => Icon::Movie,
        Some(Category::Shader) => Icon::Gradient,
        Some(Category::Effect) => Icon::AutoAwesome,
        Some(Category::Code) => Icon::Code,
        Some(Category::System) => Icon::Memory,
        Some(Category::Compressed) => Icon::Compress,
        Some(Category::Empty) => Icon::CheckBoxOutlineBlank,
        None => Icon::Draft,
    }
}

/// One row of the tree: a folder (expanded when it holds changes) or a file with its state.
fn tree_row(
    ui: &mut Ui,
    node: &FileNode,
    selected: Option<&str>,
    chosen: &mut Option<String>,
    rows: &Rows,
) {
    if !rows.shows(node) {
        return;
    }
    if citrustool::front::files::is_container(node) && !node.children.is_empty() {
        super::archive::archive_row(ui, node, selected, chosen, rows);
        return;
    }
    let width = ui.available_width();
    let (line, slot) =
        ui.allocate_exact_size(egui::vec2(width, row_height()), egui::Sense::hover());
    let place = Place::on(line);
    if node.dir {
        folder_row(ui, node, &slot, place, selected, chosen, rows);
        return;
    }
    let look = RowLook {
        place,
        caret: None,
        fit: fit(ui, node, place, None, rows),
        note: None,
    };
    let id = ui.make_persistent_id(("file", &node.path));
    file_row(ui, id, node, look, selected, chosen, rows);
}

/// The row of a folder, its whole width folding and unfolding it, and its children.
fn folder_row(
    ui: &mut Ui,
    node: &FileNode,
    slot: &egui::Response,
    place: Place,
    selected: Option<&str>,
    chosen: &mut Option<String>,
    rows: &Rows,
) {
    let t = crate::look::of(ui);
    // a search's folders start open under ids of their own, so the tree's own folders stay
    // as they were
    let salt = if rows.open_all {
        "files-search"
    } else {
        "files"
    };
    let open_by_default = rows.open_all || node.state != FileState::Unchanged;
    let id = ui.make_persistent_id((salt, &node.path));
    let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
        ui.ctx(),
        id,
        open_by_default,
    );
    let pill = rows.pill(place.line);
    let press = ui.interact(pill, id.with("line"), egui::Sense::CLICK);
    let own = egui::Rect::from_min_max(egui::pos2(place.x, pill.top()), pill.max);
    let header = ui.interact(own, id, egui::Sense::click());
    rows.visible.borrow_mut().push(header.id);
    hold_arrows(ui, &header);
    let mut row = header.union(press);
    // tooltips stand at the name
    row.rect = own;
    row.interact_rect = own;
    if row.clicked() {
        state.toggle(ui);
    }
    // Right opens and Left closes the focused folder
    if row.has_focus() {
        let right = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight));
        let left = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft));
        if right || left {
            state.set_open(right);
            ui.request_repaint();
        }
    }
    let open = state.is_open();
    row.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::accesskit::Role::DisclosureTriangle,
            ui.is_enabled(),
            &node.name,
        )
    });
    ui.ctx()
        .accesskit_node_builder(row.id, |n| n.set_expanded(open));
    let mut cut = false;
    if ui.is_rect_visible(pill) {
        let content = widgets::paint_tree_row(ui, &t, &row, pill, false);
        let quiet = t.roles.on_surface_variant;
        paint_caret(ui, caret_rect(place), open, quiet);
        let icon = if open { Icon::FolderOpen } else { Icon::Folder };
        let right = place.line.right() - PAD_RIGHT;
        let symbol = (icon, quiet);
        cut = paint_name(ui, &t, place, symbol, (&node.name, content, false), right);
    }
    if cut {
        row.on_hover_text(&node.name);
    }
    state.show_body_indented(slot, ui, |ui| {
        for child in &node.children {
            tree_row(ui, child, selected, chosen, rows);
        }
    });
}

/// How a file's row is drawn: where, with a triangle (pointing down while open) if it unfolds,
/// what fits and what it says of a reading.
pub(super) struct RowLook<'a> {
    pub(super) place: Place,
    pub(super) caret: Option<bool>,
    pub(super) fit: Fit,
    pub(super) note: Option<Note<'a>>,
}

/// A file's row: its name to choose it (the scroll, focus and double-click of the
/// tree's rows), its kind tag and its state; with `caret`, a triangle to fold or unfold it
/// before the name. Returns the row's response and the triangle's.
pub(super) fn file_row(
    ui: &Ui,
    id: egui::Id,
    node: &FileNode,
    look: RowLook,
    selected: Option<&str>,
    chosen: &mut Option<String>,
    rows: &Rows,
) -> (egui::Response, Option<egui::Response>) {
    let t = crate::look::of(ui);
    let r = &t.roles;
    let RowLook {
        place,
        caret,
        fit,
        note,
    } = look;
    let is_open = selected == Some(node.path.as_str());
    let pill = rows.pill(place.line);
    // a press beside the name chooses the file too; it takes no place in the Tab order
    let press = ui.interact(pill, id.with("line"), egui::Sense::CLICK);
    let caret = caret.map(|open| {
        let rect = caret_rect(place);
        let response = ui.interact(rect, id.with("caret"), egui::Sense::click());
        let word = if open { "Fold" } else { "Unfold" };
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::accesskit::Role::Button,
                true,
                format!("{word} {}", node.name),
            )
        });
        (response, open)
    });
    let own = egui::Rect::from_min_max(egui::pos2(place.x + CARET, pill.top()), pill.max);
    let name = ui.interact(own, id, egui::Sense::click());
    name.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::accesskit::Role::Button,
            ui.is_enabled(),
            is_open,
            &node.name,
        )
    });
    let mut row = name.union(press);
    // tooltips stand at the name
    row.rect = own;
    row.interact_rect = own;
    let mut content = r.on_surface;
    let visible = ui.is_rect_visible(pill);
    if visible {
        content = widgets::paint_tree_row(ui, &t, &row, pill, is_open);
        let quiet = if is_open {
            content
        } else {
            r.on_surface_variant
        };
        if let Some((caret, open)) = &caret {
            let rect = caret.rect;
            if let Some(layer) =
                widgets::state_layer(quiet, caret.hovered(), caret.is_pointer_button_down_on())
            {
                ui.painter()
                    .circle_filled(rect.center(), CARET / 2.0, layer);
            }
            if caret.has_focus() {
                let round = egui::Rect::from_center_size(
                    rect.center(),
                    egui::Vec2::splat(CARET + t.size.focus_ring + t.size.focus_gap),
                );
                widgets::inner_focus_ring(ui, &t, round, t.radius.full);
            }
            paint_caret(ui, rect, *open, quiet);
        }
    }
    // the marks from the right: the state, what an archive's reading says, the kind tag
    let mut right = egui::pos2(place.line.right() - PAD_RIGHT, place.line.center().y);
    let mut over_mark = false;
    if let Some(word) = node.state.word() {
        let (fill, on) = match node.state {
            FileState::Removed => (r.error_container, r.on_error_container),
            _ => (r.tertiary_container, r.on_tertiary_container),
        };
        let mark = widgets::mark(
            ui,
            &t,
            id.with("state"),
            right,
            word,
            MarkGround::Filled(fill),
            on,
        );
        right.x = mark.rect.left() - MARK_GAP;
    }
    if let Some(note) = note {
        let (left, over) = row_note(ui, &t, id, right, &note, is_open);
        right.x = left - MARK_GAP;
        over_mark = over;
    }
    if let Some((word, _)) = &fit.tag {
        if fit.show_tag {
            let (tint, hover) = tag_look(&t, node, rows);
            // on the selection's container the outline takes the content's colour to show
            let (ground, on) = match tint {
                Some((fill, on)) => (MarkGround::Filled(fill), on),
                None if is_open => (MarkGround::Outlined(content), content),
                None => (
                    MarkGround::Outlined(r.outline_variant),
                    r.on_surface_variant,
                ),
            };
            let tag = widgets::mark(ui, &t, id.with("tag"), right, word, ground, on);
            right.x = tag.rect.left() - MARK_GAP;
            if let Some(hover) = hover {
                over_mark |= tag.contains_pointer();
                tag.on_hover_text(hover);
            }
        } else {
            // given way for room: still named to a screen reader (and on hover below)
            let at = egui::Rect::from_min_size(right, egui::vec2(0.0, 1.0));
            let hidden = ui.interact(at, id.with("tag"), egui::Sense::hover());
            hidden.widget_info(|| {
                egui::WidgetInfo::labeled(egui::accesskit::Role::Label, true, word.as_str())
            });
        }
    }
    let mut cut = false;
    if visible {
        let icon = symbol(node, rows);
        let ink = match (is_open, icon) {
            (true, _) => content,
            (false, Icon::FolderZip | Icon::Draft) => r.on_surface_variant,
            (false, _) => r.primary,
        };
        let symbol = (icon, ink);
        cut = paint_name(
            ui,
            &t,
            place,
            symbol,
            (&node.name, content, is_open),
            right.x,
        );
    }
    let row = match &fit.tag {
        _ if over_mark => row,
        Some((word, _)) if !fit.show_tag => row.on_hover_text(format!("{}, {word}", node.name)),
        _ if cut => row.on_hover_text(&node.name),
        _ => row,
    };
    rows.visible.borrow_mut().push(row.id);
    hold_arrows(ui, &row);
    // the file just opened comes into view, once
    if is_open {
        let key = egui::Id::NULL.with("explorer-scrolled");
        let seen = ui.data(|d| d.get_temp::<(u64, String)>(key));
        let now = (rows.generation, node.path.clone());
        if seen.as_ref() != Some(&now) {
            row.scroll_to_me(None);
            // a search's tree is not the one to settle in
            if !rows.open_all {
                ui.data_mut(|d| d.insert_temp(key, now));
            }
        }
    }
    if row.clicked() || row.double_clicked() {
        *chosen = Some(node.path.clone());
    }
    // a double-click on an editable text or texture file opens its expert view
    let layout = rows.layouts.contains(&node.path);
    let texture = rows.textures.contains(&node.path) || layout;
    let audio = rows.audio.contains(&node.path);
    let model = rows.models.contains(&node.path);
    if row.double_clicked()
        && (texture || audio || model || super::text::editable_text(rows.pane, &node.path))
    {
        *rows.expert.borrow_mut() = true;
    }
    (row, caret.map(|(response, _)| response))
}

/// Draws `note` with its right end at `right`; returns its left end and whether the pointer is
/// over a hover text of its own.
fn row_note(
    ui: &Ui,
    t: &Tokens,
    id: egui::Id,
    right: egui::Pos2,
    note: &Note,
    selected: bool,
) -> (f32, bool) {
    let r = &t.roles;
    let ink = match note {
        _ if selected => r.on_secondary_container,
        Note::Reading => r.on_surface_variant,
        Note::Problem(_) => r.warning,
    };
    let font = t.type_scale.body_small.font();
    let galley = widgets::one_line(ui.painter(), note.text(), font, f32::INFINITY);
    let size = galley.size();
    let rect =
        egui::Rect::from_min_size(egui::pos2(right.x - size.x, right.y - size.y / 2.0), size);
    let label = ui.interact(rect, id.with("note"), egui::Sense::hover());
    label
        .widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Label, true, note.text()));
    ui.painter().galley(rect.min, galley, ink);
    match note {
        Note::Reading => {
            let at = egui::Rect::from_center_size(
                egui::pos2(rect.left() - MARK_GAP - SPINNER / 2.0, right.y),
                egui::Vec2::splat(SPINNER),
            );
            egui::Spinner::new().color(ink).paint_at(ui, at);
            (at.left(), false)
        }
        Note::Problem(why) => {
            let over = label.contains_pointer();
            label.on_hover_text(*why);
            (rect.left(), over)
        }
    }
}

/// The colours of a file's kind tag (one of the four tag roles for what a tool edits, none for
/// the outlined tag of other kinds) and what its hover says.
fn tag_look(
    t: &Tokens,
    node: &FileNode,
    rows: &Rows,
) -> (Option<(egui::Color32, egui::Color32)>, Option<&'static str>) {
    let r = &t.roles;
    let layout = rows.layouts.contains(&node.path);
    let texture = rows.textures.contains(&node.path) || layout;
    if rows.models.contains(&node.path) {
        (
            Some((r.model_container, r.on_model_container)),
            Some("A 3D model: select the file to see it, double-click for all its settings"),
        )
    } else if texture {
        (
            Some((r.tertiary_container, r.on_tertiary_container)),
            Some(if layout {
                "A layout, a screen of the game's menus: select the file to see it, double-click for all its settings"
            } else {
                "Editable textures: select the file to see them"
            }),
        )
    } else if rows.audio.contains(&node.path) {
        (
            Some((r.audio_container, r.on_audio_container)),
            Some(
                if node
                    .kind
                    .as_ref()
                    .is_some_and(|k| k.category == Category::Video)
                {
                    "A video: select the file to listen to its sound"
                } else {
                    "Editable audio: select the file to listen and replace it"
                },
            ),
        )
    } else if super::text::editable_text(rows.pane, &node.path)
        || super::text::holds_text(rows.pane, &node.path)
    {
        (
            Some((r.primary_container, r.on_primary_container)),
            Some("Editable text: select the file to edit it"),
        )
    } else {
        (None, None)
    }
}

/// The selected file: where it is, how big, what changed, and what a build or mod does with it.
pub(super) fn details(ui: &mut Ui, project: &std::path::Path, node: Option<&FileNode>) {
    let t = crate::look::of(ui);
    let r = &t.roles;
    let ts = &t.type_scale;
    let Some(node) = node else {
        ui.label(
            RichText::new("Select a file to see what happens to it.").color(r.on_surface_variant),
        );
        return;
    };
    ui.label(
        RichText::new(&node.name)
            .font(ts.title_medium.font())
            .color(r.on_surface),
    );
    ui.label(
        RichText::new(&node.path)
            .color(r.on_surface_variant)
            .small(),
    );
    if let Some(kind) = &node.kind {
        ui.label(format!("{}, {}", kind.category.label(), kind.describe()));
        // the panes above took all a tool can open
        if citrustool::front::files::is_container(node) {
            let line = if citrustool::front::files::is_garc(node) {
                "An archive of numbered entries: unfold it on the left to open them, or use Archives in step 2 to write them to a folder and back."
            } else {
                "An archive: unfold it on the left to open its members, or use Archives in step 2 to write them to a folder and back."
            };
            widgets::info_card(ui, &t, line);
        } else if !node.dir {
            let line = "No tool opens this yet: a build or mod still carries it.";
            widgets::info_card(ui, &t, line);
        }
    }
    let mut facts = Vec::new();
    if let Some(size) = node.size {
        facts.push(citrustool::deliver::size_text(size));
    }
    facts.push(node.state.word().unwrap_or("unchanged").to_string());
    ui.label(facts.join(", "));
    ui.add_space(6.0);
    let effect = match node.state {
        FileState::Unchanged => "Unchanged since unpacking: a build keeps it as it was.",
        FileState::Changed => "A build packs the changed file; a mod sends it.",
        FileState::New => "A build adds it to the title; a mod sends it.",
        FileState::Removed => {
            "A build leaves it out. A mod cannot remove files, so the game keeps the original."
        }
        FileState::Patch => "A build or mod applies this patch to the code.",
    };
    ui.add(egui::Label::new(RichText::new(effect).color(r.on_surface_variant)).wrap());
    ui.add_space(8.0);
    let on_disk = on_disk_of(project, &node.path);
    let entry = on_disk != project.join(&node.path);
    ui.horizontal(|ui| {
        let button = ui.add(widgets::outlined(&t, "Show in folder").enabled(on_disk.exists()));
        let button = if entry {
            button.on_hover_text("Shows the archive that holds this entry")
        } else {
            button
        };
        if button.clicked() {
            super::editor::show_in_folder(&on_disk);
        }
    });
}

/// The file on disk that holds `path`: the file itself, or for an entry of an archive
/// (`…::0012`) the archive.
pub(super) fn on_disk_of(project: &std::path::Path, path: &str) -> std::path::PathBuf {
    project.join(citrustool_archive::address::top(path))
}

/// The node at `path` in `tree`.
/// The node of the file at `path` in the files read: searched for once, then found again by
/// its place in the tree (several parts of a frame ask for the open file).
pub(super) fn node_at<'a>(state: &'a GuiState, path: &str) -> Option<&'a FileNode> {
    let view = state.files.as_ref()?;
    // the place found before, while it still holds the file (a re-read may move it)
    let known = state
        .node_cache
        .borrow()
        .as_ref()
        .filter(|(was, _)| was == path)
        .and_then(|(_, at)| resolve(&view.tree, at))
        .filter(|node| node.path == path);
    if known.is_some() {
        return known;
    }
    state.node_finds.set(state.node_finds.get() + 1);
    let at = place(&view.tree, path)?;
    let node = resolve(&view.tree, &at);
    *state.node_cache.borrow_mut() = Some((path.to_string(), at));
    node
}

/// The child indices from the top of `tree` to the node at `path`.
fn place(tree: &[FileNode], path: &str) -> Option<Vec<usize>> {
    tree.iter().enumerate().find_map(|(i, node)| {
        if node.path == path {
            Some(vec![i])
        } else {
            let mut rest = place(&node.children, path)?;
            rest.insert(0, i);
            Some(rest)
        }
    })
}

/// The node at the child indices `at`.
fn resolve<'a>(tree: &'a [FileNode], at: &[usize]) -> Option<&'a FileNode> {
    let (first, rest) = at.split_first()?;
    let node = tree.get(*first)?;
    if rest.is_empty() {
        Some(node)
    } else {
        resolve(&node.children, rest)
    }
}

#[cfg(test)]
pub(super) fn find<'a>(tree: &'a [FileNode], path: &str) -> Option<&'a FileNode> {
    tree.iter().find_map(|node| {
        if node.path == path {
            Some(node)
        } else {
            find(&node.children, path)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{fixture, harness, state_at};
    use citrustool::front::actions::QuickAction;
    use egui_kittest::kittest::Queryable;

    #[test]
    fn the_games_code_goes_to_ghidra_from_the_files_view() {
        let f = fixture();
        let code = f.dir.path().join("project/0000/exefs");
        std::fs::create_dir_all(&code).unwrap();
        std::fs::write(code.join("code.bin"), [0u8; 16]).unwrap();
        let mut state = state_at(&f, "project/");
        state.elf_allowed = true;
        let mut h = harness(state);
        h.get_by_label("Files (F)").click();
        h.run();
        h.state_mut().files.as_mut().unwrap().selected = Some("0000/exefs/code.bin".into());
        h.run();
        h.get_by_label("Code for Ghidra…").click();
        h.run();
        assert_eq!(h.state().action, Some(QuickAction::Elf));
    }

    #[test]
    fn a_module_goes_to_ghidra_from_the_files_view_and_not_into_the_project() {
        let f = fixture();
        let module = "0000/romfs/mod.cro";
        let project = f.dir.path().join("project");
        let mut cro = vec![0u8; 0x138];
        cro[0x80..0x84].copy_from_slice(b"CRO0");
        std::fs::create_dir_all(project.join("0000/romfs")).unwrap();
        std::fs::write(project.join(module), &cro).unwrap();
        let mut h = harness(state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("mod.cro").click();
        h.run();
        h.get_by_label("Module for Ghidra…");
        let out = tempfile::tempdir().unwrap();
        let elf = out.path().join("a.elf");
        assert!(matches!(
            super::module_export(&project, module, &elf),
            crate::state::Status::Info(_)
        ));
        assert_eq!(&std::fs::read(&elf).unwrap()[..4], b"\x7fELF");
        // the list of names beside the modules holds no code
        std::fs::write(project.join("0000/romfs/static.crs"), &cro).unwrap();
        h.state_mut()
            .open_files(Some("0000/romfs/static.crs".into()));
        h.run_steps(4);
        assert!(h.query_by_label("Module for Ghidra…").is_none());
        h.get_by_label_contains("Names in the game's code");
        let inside = project.join("a.elf");
        assert!(matches!(
            super::module_export(&project, module, &inside),
            crate::state::Status::Error(_)
        ));
        assert!(!inside.exists());
    }

    #[test]
    fn a_font_keeps_its_kind_and_shows_under_textures_too() {
        let f = fixture();
        let font = f.dir.path().join("project/0000/romfs/font/f.bcfnt");
        std::fs::create_dir_all(font.parent().unwrap()).unwrap();
        std::fs::write(&font, citrustool_texture::testing::font_bytes(0x41)).unwrap();
        let mut h = harness(state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        assert!(h.get_all_by_label("Font").next().is_some());
        h.state_mut().files.as_mut().unwrap().show =
            Some(citrustool::front::kinds::Category::Texture);
        h.run();
        assert!(h.query_by_label("f.bcfnt").is_some());
        h.state_mut().files.as_mut().unwrap().show = Some(citrustool::front::kinds::Category::Font);
        h.run();
        assert!(h.query_by_label("f.bcfnt").is_some());
    }
}
