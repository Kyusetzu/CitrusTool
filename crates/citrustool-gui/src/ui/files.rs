//! A project's files with what changed since unpacking: the explorer's tree, how its rows read
//! and what choosing one does, and the facts of a file no tool opens.

use eframe::egui::{self, FontFamily, RichText, Ui};

use super::outlined;
use crate::state::GuiState;
use crate::theme::{MEDIUM, Palette};
use citrustool::front::files::{FileNode, FileState};
use citrustool::front::kinds::Category;

/// The reading states of `project`'s files: failed or cancelled (with Refresh), or being read.
/// Starts the read when nothing runs. Returns whether the files are read.
pub(super) fn reading(
    ui: &mut Ui,
    p: &Palette,
    state: &mut GuiState,
    project: &std::path::Path,
) -> bool {
    let idle = state.running().is_none();
    if let Some((_, why)) = state.files_failed.clone().filter(|(p, _)| *p == project) {
        // cancelled or failed: read again only when asked
        ui.add(
            egui::Label::new(
                RichText::new(format!(
                    "The files were not read ({why}). Refresh to read again."
                ))
                .color(p.warn),
            )
            .wrap(),
        );
        if ui.add_enabled(idle, outlined(p, "Refresh")).clicked() {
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
    // a saved entry of an archive changed the archive: the files are read again
    if let Some(path) = saved.as_deref()
        && state
            .files
            .as_ref()
            .is_some_and(|v| crate::archive::written_in(&v.archives, path).is_some())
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
    p: &Palette,
    state: &mut GuiState,
    project: &std::path::Path,
    tree: &[FileNode],
    searching: bool,
) {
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
            ui.label(RichText::new(empty).color(p.on_surface_variant));
        }
        for node in tree {
            tree_row(ui, p, node, selected, &mut chosen, &rows);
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
    // a DARC's own image or layout is one of the DARC's entries in its tool: the DARC opens
    let darc = state
        .files
        .as_ref()
        .and_then(|view| darc_of_own_member(view, path).map(|d| (d, view)));
    state.go_to_image = darc.and_then(|(darc, view)| {
        let image = crate::archive::find(&view.tree, path)
            .and_then(|n| n.kind.as_ref())
            .is_some_and(|k| matches!(k.format, "BCLIM" | "BFLIM"));
        let inner = path
            .strip_prefix(darc)?
            .strip_prefix(citrustool_archive::address::JOIN)?;
        image.then(|| (darc.to_string(), inner.to_string()))
    });
    let path = darc.map_or(path, |(d, _)| d).to_string();
    let path = path.as_str();
    if let Some(view) = state.files.as_mut() {
        view.selected = Some(path.to_string());
    }
    if expert && let (_, Some(tool)) = super::single::mode_at(state, project, path) {
        super::single::enter_expert(state, tool);
    }
}

/// The DARC holding `path` when `path` is one of its own images, layouts or layout animations
/// that no tool takes by itself, and the DARC opens in CitrusTool-Texture (its images) or as a
/// layout.
fn darc_of_own_member<'a>(view: &crate::state::FilesView, path: &'a str) -> Option<&'a str> {
    let darc = citrustool_archive::address::parent(path)?;
    let in_tool = |p: &str| view.texture_files.contains(p) || view.layout_files.contains(p);
    let member = crate::archive::find(&view.tree, path)?;
    let taken = in_tool(path)
        || view.audio_files.contains(path)
        || view.model_files.contains(path)
        || view.support_files.contains(path)
        || view.text_members.contains_key(path);
    // its images, and the layouts and animations its layout lists (no kind of their own); any
    // other member stays itself and opens in hex
    let lower = path.to_ascii_lowercase();
    let image = match &member.kind {
        Some(k) => matches!(k.format, "BCLIM" | "BFLIM"),
        None => lower.ends_with(".bclyt") || lower.ends_with(".bclan"),
    };
    let is_darc = crate::archive::find(&view.tree, darc)
        .and_then(|n| n.kind.as_ref())
        .is_some_and(|k| k.format == "DARC");
    (is_darc && in_tool(darc) && !taken && image).then_some(darc)
}

pub(super) fn is_module(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.contains("/romfs/") && (lower.ends_with(".cro") || lower.ends_with(".crs"))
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
    pub(super) archives: Archives<'a>,
}

impl Rows<'_> {
    /// What the file holds, not how it is packed; `None` where its name and head say all there is.
    fn held(&self, node: &FileNode) -> Option<Category> {
        // what is a kind of its own stays that, whichever tool opens it
        let own = node.kind.as_ref().map(|k| k.category).filter(|c| {
            matches!(
                c,
                Category::Font | Category::Effect | Category::Shader | Category::System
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

/// One row of the tree: a folder (expanded when it holds changes) or a file with its state.
fn tree_row(
    ui: &mut Ui,
    p: &Palette,
    node: &FileNode,
    selected: Option<&str>,
    chosen: &mut Option<String>,
    rows: &Rows,
) {
    if !rows.shows(node) {
        return;
    }
    if citrustool::front::files::is_container(node) && !node.children.is_empty() {
        super::archive::archive_row(ui, p, node, selected, chosen, rows);
        return;
    }
    if node.dir {
        // a search's folders start open under ids of their own, so the tree's own folders stay
        // as they were
        let salt = if rows.open_all {
            "files-search"
        } else {
            "files"
        };
        let open_by_default = rows.open_all || node.state != FileState::Unchanged;
        // the folder's row comes before its children, whose ids the body pushes first
        let slot = rows.visible.borrow().len();
        rows.visible.borrow_mut().push(egui::Id::NULL);
        let shown = egui::CollapsingHeader::new(&node.name)
            .id_salt((salt, &node.path))
            .default_open(open_by_default)
            .show(ui, |ui| {
                for child in &node.children {
                    tree_row(ui, p, child, selected, chosen, rows);
                }
            });
        rows.visible.borrow_mut()[slot] = shown.header_response.id;
        hold_arrows(ui, &shown.header_response);
        // Right opens and Left closes the focused folder
        if shown.header_response.has_focus() {
            let right =
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight));
            let left = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft));
            if right || left {
                let id = shown.header_response.id;
                let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
                    ui.ctx(),
                    id,
                    open_by_default,
                );
                state.set_open(right);
                state.store(ui.ctx());
                ui.request_repaint();
            }
        }
        return;
    }
    ui.horizontal(|ui| file_row(ui, p, node, selected, chosen, rows));
}

/// A file's row: its name to choose it, its tag and its state. Returns the name's response.
pub(super) fn file_row(
    ui: &mut Ui,
    p: &Palette,
    node: &FileNode,
    selected: Option<&str>,
    chosen: &mut Option<String>,
    rows: &Rows,
) -> egui::Response {
    let response = file_name(ui, node, selected, chosen, rows, false, None);
    file_chips(ui, p, node, rows, false);
    response
}

/// A file's name to choose it (the scroll, focus and double-click of the tree's rows), cut with
/// an ellipsis to the width left when `truncate` (the full name on hover then); `tag`, a kind
/// tag given way for room, is named on hover too.
pub(super) fn file_name(
    ui: &mut Ui,
    node: &FileNode,
    selected: Option<&str>,
    chosen: &mut Option<String>,
    rows: &Rows,
    truncate: bool,
    tag: Option<&str>,
) -> egui::Response {
    let is_open = selected == Some(node.path.as_str());
    let button = egui::Button::selectable(is_open, node.name.as_str());
    let response = if truncate {
        let full = egui::WidgetText::from(node.name.as_str())
            .into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Button,
            )
            .size()
            .x;
        let response = ui.add(button.truncate());
        let room = response.rect.width() - 2.0 * ui.spacing().button_padding.x;
        match tag {
            Some(tag) => response.on_hover_text(format!("{}, {tag}", node.name)),
            None if full > room + 0.5 => response.on_hover_text(&node.name),
            None => response,
        }
    } else {
        ui.add(button)
    };
    rows.visible.borrow_mut().push(response.id);
    hold_arrows(ui, &response);
    // the file just opened comes into view, once
    if is_open {
        let key = egui::Id::NULL.with("explorer-scrolled");
        let seen = ui.data(|d| d.get_temp::<(u64, String)>(key));
        let now = (rows.generation, node.path.clone());
        if seen.as_ref() != Some(&now) {
            response.scroll_to_me(None);
            // a search's tree is not the one to settle in
            if !rows.open_all {
                ui.data_mut(|d| d.insert_temp(key, now));
            }
        }
    }
    if response.clicked() || response.double_clicked() {
        *chosen = Some(node.path.clone());
    }
    // a double-click on an editable text or texture file opens its expert view
    let layout = rows.layouts.contains(&node.path);
    let texture = rows.textures.contains(&node.path) || layout;
    let audio = rows.audio.contains(&node.path);
    let model = rows.models.contains(&node.path);
    if response.double_clicked()
        && (texture || audio || model || super::text::editable_text(rows.pane, &node.path))
    {
        *rows.expert.borrow_mut() = true;
    }
    response
}

/// A file's tag and state beside its name; `rtl`: drawn into a right-to-left layout (the state
/// first, so it ends up rightmost).
pub(super) fn file_chips(ui: &mut Ui, p: &Palette, node: &FileNode, rows: &Rows, rtl: bool) {
    if rtl {
        state_chip(ui, p, node);
        tag_chip(ui, p, node, rows);
    } else {
        tag_chip(ui, p, node, rows);
        state_chip(ui, p, node);
    }
}

/// The width a text takes in the small style, as the chips draw it.
pub(super) fn small_width(ui: &Ui, text: &str) -> f32 {
    egui::WidgetText::from(RichText::new(text).small())
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Small,
        )
        .size()
        .x
}

/// The width a name takes on its button with `padding` at each side, whole or cut to `chars`
/// characters and an ellipsis.
pub(super) fn name_width(ui: &Ui, name: &str, chars: usize, padding: f32) -> f32 {
    let shown: String = if name.chars().count() > chars {
        name.chars()
            .take(chars)
            .chain(std::iter::once('…'))
            .collect()
    } else {
        name.to_string()
    };
    egui::WidgetText::from(shown)
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Button,
        )
        .size()
        .x
        + 2.0 * padding
}

/// The kind tag's word and the width its chip takes (the coloured chips' margin counted).
pub(super) fn tag_of(ui: &Ui, node: &FileNode, rows: &Rows) -> Option<(String, f32)> {
    let word = rows.word(node)?;
    let width = small_width(ui, &word) + 12.0;
    Some((word, width))
}

pub(super) fn state_chip(ui: &mut Ui, p: &Palette, node: &FileNode) {
    if let Some(word) = node.state.word() {
        let colour = match node.state {
            FileState::Removed => p.warn,
            _ => p.on_surface_variant,
        };
        ui.label(RichText::new(word).small().color(colour));
    }
}

pub(super) fn tag_chip(ui: &mut Ui, p: &Palette, node: &FileNode, rows: &Rows) {
    let layout = rows.layouts.contains(&node.path);
    let texture = rows.textures.contains(&node.path) || layout;
    let audio = rows.audio.contains(&node.path);
    let model = rows.models.contains(&node.path);
    let Some(word) = rows.word(node) else {
        return;
    };
    if model {
        // a model to look at and export: the model tag, the tree's fourth hue
        egui::Frame::new()
            .fill(p.model_tag)
            .corner_radius(egui::CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(6, 1))
            .show(ui, |ui| {
                ui.label(RichText::new(word).small().color(p.on_model_tag));
            })
            .response
            .on_hover_text(
                "A 3D model: select the file to see it, double-click for all its settings",
            );
    } else if texture {
        // editable as textures: the texture tag, the tree's second hue
        egui::Frame::new()
            .fill(p.texture_tag)
            .corner_radius(egui::CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(6, 1))
            .show(ui, |ui| {
                ui.label(RichText::new(word).small().color(p.on_texture_tag));
            })
            .response
            .on_hover_text(if layout {
                "A layout, a screen of the game's menus: select the file to see it, double-click for all its settings"
            } else {
                "Editable textures: select the file to see them"
            });
    } else if audio {
        // editable as audio: the audio tag, the tree's third hue
        egui::Frame::new()
            .fill(p.audio_tag)
            .corner_radius(egui::CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(6, 1))
            .show(ui, |ui| {
                ui.label(RichText::new(word).small().color(p.on_audio_tag));
            })
            .response
            .on_hover_text("Editable audio: select the file to listen and replace it");
    } else if super::text::editable_text(rows.pane, &node.path)
        || super::text::holds_text(rows.pane, &node.path)
    {
        // editable as text: a blue tag, the one coloured mark in the tree
        egui::Frame::new()
            .fill(p.text_tag)
            .corner_radius(egui::CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(6, 1))
            .show(ui, |ui| {
                ui.label(RichText::new(word).small().color(p.on_text_tag));
            })
            .response
            .on_hover_text("Editable text: select the file to edit it");
    } else {
        ui.label(RichText::new(word).small().color(p.on_surface_variant));
    }
}

/// The selected file: where it is, how big, what changed, and what a build or mod does with it.
pub(super) fn details(
    ui: &mut Ui,
    p: &Palette,
    project: &std::path::Path,
    node: Option<&FileNode>,
) {
    let Some(node) = node else {
        ui.label(
            RichText::new("Select a file to see what happens to it.").color(p.on_surface_variant),
        );
        return;
    };
    ui.label(RichText::new(&node.name).family(FontFamily::Name(MEDIUM.into())));
    ui.label(
        RichText::new(&node.path)
            .color(p.on_surface_variant)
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
            ui.add(
                egui::Label::new(RichText::new(line).color(p.on_surface_variant).small()).wrap(),
            );
        } else if !node.dir {
            ui.label(
                RichText::new("No tool opens this yet: a build or mod still carries it.")
                    .color(p.on_surface_variant)
                    .small(),
            );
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
    ui.add(egui::Label::new(RichText::new(effect).color(p.on_surface_variant)).wrap());
    ui.add_space(8.0);
    let on_disk = on_disk_of(project, &node.path);
    let entry = on_disk != project.join(&node.path);
    ui.horizontal(|ui| {
        let button = ui.add_enabled(on_disk.exists(), outlined(p, "Show in folder"));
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
