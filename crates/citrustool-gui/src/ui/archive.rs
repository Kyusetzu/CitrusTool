//! Containers in the explorer and in step 2: a GARC, pack, SARC, NARC or DARC unfolds like a
//! folder into its members (and a member holding a container into its own, at any depth), drawn
//! only as far as they show, and the Archives card writes a container to a folder and back.

use eframe::egui::{self, Margin, RichText, Sense, Ui};

use super::editor::{
    Pick, action_head, card as card_frame, main_action_unless, output_row, path_row,
};
use super::files::{
    Fit, INDENT, Note, Place, RowLook, Rows, TIGHT_INDENT, file_row, fit, row_height,
};
use crate::archive::{ArchiveTask, import_line};
use crate::icons::Icon;
use crate::look::Tokens;
use crate::scheme::Roles;
use crate::state::{GuiState, Status};
use crate::widgets;
use citrustool::front::archive_folder::FolderImport;
use citrustool::front::files::{FileNode, FileState};

/// A member of an archive at any depth: its index among the archive's children, then among
/// that member's children, and so on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Line(Vec<usize>);

impl Line {
    /// How far in the member sits: 0 for the archive's own.
    fn depth(&self) -> usize {
        self.0.len() - 1
    }

    /// The line of the container that holds this member; none for the archive's own.
    fn parent(&self) -> Option<Line> {
        (self.0.len() > 1).then(|| Line(self.0[..self.0.len() - 1].to_vec()))
    }
}

/// The archive's row and, unfolded, its entries.
pub(super) fn archive_row(
    ui: &mut Ui,
    node: &FileNode,
    selected: Option<&str>,
    chosen: &mut Option<String>,
    rows: &Rows,
) {
    let salt = if rows.open_all {
        "files-search"
    } else {
        "files"
    };
    let id = ui.make_persistent_id((salt, "archive", &node.path));
    // an archive opens by itself only for a search or once changed (the files read mark a
    // container changed with its members; no scan of thousands of members per frame)
    let open_by_default = rows.open_all || node.state == FileState::Changed;
    let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
        ui.ctx(),
        id,
        open_by_default,
    );
    let reading = rows.archives.reading.contains_key(&node.path);
    let note = if reading {
        Some(Note::Reading)
    } else {
        rows.archives
            .problems
            .get(&node.path)
            .map(|why| Note::Problem(why))
    };
    let width = ui.available_width();
    let (line, slot) = ui.allocate_exact_size(egui::vec2(width, row_height()), Sense::hover());
    let place = Place::on(line);
    let row_id = ui.make_persistent_id(("file", &node.path));
    let look = RowLook {
        place,
        caret: Some(state.is_open()),
        fit: fit(ui, node, place, note.as_ref(), rows),
        note,
    };
    let (row, caret) = file_row(ui, row_id, node, look, selected, chosen, rows);
    // Right unfolds and Left folds the focused archive; a double-click does either
    if row.has_focus() {
        let key = |k| {
            row.ctx
                .input_mut(|i| i.consume_key(egui::Modifiers::NONE, k))
        };
        let right = key(egui::Key::ArrowRight);
        let left = !right && key(egui::Key::ArrowLeft);
        if right || left {
            state.set_open(right);
            row.ctx.request_repaint();
        }
    }
    if row.double_clicked() {
        state.toggle(ui);
    }
    if caret.is_some_and(|c| c.clicked()) {
        state.toggle(ui);
    }
    let open = state.is_open();
    state.show_body_indented(&slot, ui, |ui| entries(ui, node, selected, chosen, rows));
    // only an archive in view asks: a search can unfold hundreds
    if open
        && !reading
        && ui.is_rect_visible(row.rect)
        && !rows.archives.kinds_read.contains(&node.path)
        && !rows.archives.wants.borrow().contains(&node.path)
    {
        rows.archives.wants.borrow_mut().push(node.path.clone());
    }
}

/// The lines of an archive as the explorer shows them: its entries one by one, or with packs
/// unfolded (or a search) a list made once and kept until the tree or the packs change.
#[derive(Clone)]
enum Lines {
    Entries(usize),
    Listed(std::sync::Arc<Vec<Line>>),
}

impl Lines {
    fn len(&self) -> usize {
        match self {
            Lines::Entries(n) => *n,
            Lines::Listed(list) => list.len(),
        }
    }

    fn get(&self, k: usize) -> Line {
        match self {
            Lines::Entries(_) => Line(vec![k]),
            Lines::Listed(list) => list[k].clone(),
        }
    }

    /// The line of the node at `path`.
    fn position(&self, archive: &FileNode, path: &str) -> Option<usize> {
        match self {
            Lines::Entries(_) => archive.children.iter().position(|n| n.path == path),
            Lines::Listed(list) => list.iter().position(|l| node_of(archive, l).path == path),
        }
    }
}

/// What a kept list of lines was made for: the archive reads, the packs unfolded, the filtered
/// tree, a search and the number of entries.
type LinesKey = (u64, u64, usize, bool, usize);

fn lines(ui: &Ui, archive: &FileNode, rows: &Rows) -> Lines {
    let prefix = format!("{}::", archive.path);
    let packs_open = rows
        .archives
        .open_packs
        .range(prefix.clone()..)
        .next()
        .is_some_and(|p| p.starts_with(&prefix));
    let search_packs = rows.open_all && archive.children.iter().any(|e| !e.children.is_empty());
    if !packs_open && !search_packs {
        return Lines::Entries(archive.children.len());
    }
    let id = egui::Id::NULL.with(("archive-lines", &archive.path));
    let key: LinesKey = (
        rows.archives.generation,
        rows.archives.packs_version,
        rows.archives.filters,
        rows.open_all,
        archive.children.len(),
    );
    if let Some((was, list)) = ui.data(|d| d.get_temp::<(LinesKey, std::sync::Arc<Vec<Line>>)>(id))
        && was == key
    {
        return Lines::Listed(list);
    }
    // each member, and below a member holding a container that is unfolded its members, at
    // any depth
    fn walk(nodes: &[FileNode], at: &mut Vec<usize>, rows: &Rows, out: &mut Vec<Line>) {
        for (i, node) in nodes.iter().enumerate() {
            at.push(i);
            out.push(Line(at.clone()));
            if !node.children.is_empty()
                && (rows.open_all || rows.archives.open_packs.contains(&node.path))
            {
                walk(&node.children, at, rows, out);
            }
            at.pop();
        }
    }
    let mut out = Vec::with_capacity(archive.children.len());
    walk(&archive.children, &mut Vec::new(), rows, &mut out);
    let list = std::sync::Arc::new(out);
    ui.data_mut(|d| d.insert_temp(id, (key, list.clone())));
    Lines::Listed(list)
}

/// The node of `line` in `archive`.
fn node_of<'a>(archive: &'a FileNode, line: &Line) -> &'a FileNode {
    let mut node = archive;
    for &i in &line.0 {
        node = &node.children[i];
    }
    node
}

/// The archive's entries, one fixed-height line each. Only the lines in view are drawn (and the
/// first and last, so the keys reach the archive from above and below); the arrow keys move
/// between lines, drawn or not, and the view follows.
fn entries(
    ui: &mut Ui,
    archive: &FileNode,
    selected: Option<&str>,
    chosen: &mut Option<String>,
    rows: &Rows,
) {
    let lines = lines(ui, archive, rows);
    let n = lines.len();
    if n == 0 {
        return;
    }
    let height = row_height();
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, n as f32 * height), Sense::hover());
    let line_rect = |k: usize| {
        egui::Rect::from_min_size(
            rect.min + egui::vec2(0.0, k as f32 * height),
            egui::vec2(width, height),
        )
    };
    let clip = ui.clip_rect();
    let first = (((clip.top() - rect.top()) / height).floor().max(0.0) as usize).min(n);
    let last = ((((clip.bottom() - rect.top()) / height).ceil()).max(0.0) as usize).min(n);
    let mut drawn: Vec<usize> = std::iter::once(0)
        .chain(first..last)
        .chain(std::iter::once(n - 1))
        .collect();
    drawn.dedup();
    drawn.sort_unstable();
    drawn.dedup();
    // a line the keys moved to takes the focus once it is drawn
    let pending_key = egui::Id::NULL.with(("archive-focus", &archive.path));
    let pending: Option<String> = ui.data(|d| d.get_temp(pending_key));
    let focused = ui.memory(|m| m.focused());
    let mut focused_at = None;
    // what gives way when lines are tight: the kind tag first (still named on hover and to a
    // screen reader), then the indent to 12 px a level from the archive's own, then the name,
    // cut as far as needed (whole on hover); the change mark always stays whole. The indent is
    // the same for every line drawn, so each member stays right of its container.
    let fits: Vec<Fit> = drawn
        .iter()
        .map(|&k| {
            let line = lines.get(k);
            let place = Place::on(line_rect(k)).indented(INDENT * line.depth() as f32);
            fit(ui, node_of(archive, &line), place, None, rows)
        })
        .collect();
    let per = if fits.iter().any(|f| f.tight) {
        TIGHT_INDENT
    } else {
        INDENT
    };
    for (&k, f) in drawn.iter().zip(fits) {
        let line = lines.get(k);
        let node = node_of(archive, &line);
        // ids of their own, whichever lines are drawn before them: the focus stays on a line
        let id = ui.make_persistent_id(("entry", &node.path));
        let place = Place::on(line_rect(k)).indented(per * line.depth() as f32);
        let open = rows.open_all || rows.archives.open_packs.contains(&node.path);
        let caret = (!node.children.is_empty()).then_some(open);
        let look = RowLook {
            place,
            caret,
            fit: f,
            note: None,
        };
        let (name, caret) = file_row(ui, id, node, look, selected, chosen, rows);
        if caret.is_some_and(|c| c.clicked()) && !rows.open_all {
            rows.archives
                .toggles
                .borrow_mut()
                .push((node.path.clone(), !open));
        }
        if pending.as_deref() == Some(node.path.as_str()) {
            name.request_focus();
            ui.data_mut(|d| d.remove::<String>(pending_key));
        }
        if focused == Some(name.id) {
            focused_at = Some(k);
        }
    }
    // the open entry comes into view once, drawn or not
    if let Some(open) = selected.filter(|s| s.starts_with(&format!("{}::", archive.path))) {
        let key = egui::Id::NULL.with("explorer-scrolled");
        let seen = ui.data(|d| d.get_temp::<(u64, String)>(key));
        if seen.as_ref() != Some(&(rows.generation, open.to_string()))
            && let Some(k) = lines.position(archive, open)
            && !(first..last).contains(&k)
        {
            ui.scroll_to_rect(line_rect(k), None);
        }
    }
    let Some(k) = focused_at else {
        return;
    };
    let line = lines.get(k);
    let node = node_of(archive, &line);
    let pressed = |ui: &Ui, key| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
    let to = if k + 1 < n && pressed(ui, egui::Key::ArrowDown) {
        Some(k + 1)
    } else if k > 0 && pressed(ui, egui::Key::ArrowUp) {
        Some(k - 1)
    } else {
        // Right unfolds and Left folds a member holding a container; Left from any other
        // member goes to its container
        let open = !node.children.is_empty() && rows.archives.open_packs.contains(&node.path);
        if !node.children.is_empty() && !open && pressed(ui, egui::Key::ArrowRight) {
            rows.archives
                .toggles
                .borrow_mut()
                .push((node.path.clone(), true));
            None
        } else if open && pressed(ui, egui::Key::ArrowLeft) {
            rows.archives
                .toggles
                .borrow_mut()
                .push((node.path.clone(), false));
            None
        } else if let Some(parent) = line.parent()
            && pressed(ui, egui::Key::ArrowLeft)
        {
            lines.position(archive, &node_of(archive, &parent).path)
        } else {
            None
        }
    };
    if let Some(to) = to {
        let path = node_of(archive, &lines.get(to)).path.clone();
        ui.data_mut(|d| d.insert_temp(pending_key, path));
        ui.scroll_to_rect(line_rect(to), None);
        ui.ctx().request_repaint();
    }
}

/// The Archives card: an archive of the project to a folder of numbered files, and such a
/// folder back into the archive with a check first.
pub(super) fn card(ui: &mut Ui, roles: &Roles, state: &mut GuiState) {
    let t = crate::look::of(ui);
    let idle = state.running().is_none();
    // how far the card's own job got, once it says so
    let packed = state.archive_job.then(|| state.progress_share());
    let browse_dir = state.listing.dir.clone();
    let project = state.text_project();
    let read = state.files_here().is_some();
    if !read && idle && project.is_some() {
        // the card names the project's archives: read the files first
        state.load_files();
    }
    let read = read || state.files_here().is_some();
    let archives = state
        .files_here()
        .map(|v| v.containers.clone())
        .unwrap_or_default();
    let chosen = state.card_archive();
    let garc = chosen.as_deref().is_some_and(|a| state.is_garc_file(a));
    // a container held as a member is a choice while the explorer has it open
    let member = chosen.clone().filter(|a| a.contains("::"));
    // what an Apply would let go of, asked at the click
    let unsaved = match (&project, &chosen) {
        (Some(project), Some(archive)) => state.unsaved_in_archive(project, archive),
        _ => Vec::new(),
    };
    let mut run = false;
    let mut apply = false;
    let card = &mut state.archive_card;
    card_frame(ui, roles, |ui| {
        let purpose = if read && archives.is_empty() {
            "Write an archive's members into a folder and bring changed files back. This project has no archives."
        } else {
            "Write an archive's members into a folder, change them with any program, and bring the changed files back."
        };
        action_head(ui, roles, "Archives", purpose);
        if !read {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Reading the files…");
            });
            ui.add_space(8.0);
        }
        let tasks = [
            (ArchiveTask::ToFolder, "Archive to folder"),
            (ArchiveTask::FromFolder, "Folder to archive"),
        ];
        widgets::segmented(ui, &t, &tasks, &mut card.task);
        ui.add_space(10.0);
        super::card_fields(ui, "archive-fields", |ui| {
            let label = ui.label("Archive");
            let shown = chosen
                .as_deref()
                .map(|a| super::path::ellipsised(a, 40))
                .unwrap_or_else(|| "none".into());
            widgets::select(ui, &t, "archive-choice", &shown, 260.0, |ui| {
                // thousands in a large project: only the lines in view are drawn
                let choices: Vec<&String> = member.iter().chain(archives.iter()).collect();
                let height = ui.spacing().interact_size.y;
                egui::ScrollArea::vertical().max_height(320.0).show_rows(
                    ui,
                    height,
                    choices.len(),
                    |ui, range| {
                        for archive in &choices[range] {
                            let on = chosen.as_deref() == Some(archive.as_str());
                            if ui
                                .selectable_label(on, super::path::ellipsised(archive, 48))
                                .clicked()
                            {
                                card.archive = (*archive).clone();
                            }
                        }
                    },
                );
            })
            .labelled_by(label.id);
            ui.end_row();
            match card.task {
                ArchiveTask::ToFolder => {
                    let (_, entered) = output_row(ui, &mut card.output, &browse_dir, false);
                    run |= entered;
                }
                ArchiveTask::FromFolder => {
                    path_row(
                        ui,
                        "Folder",
                        &mut card.folder,
                        &browse_dir,
                        Pick::Folder,
                        "a folder made by Archive to folder",
                    );
                }
            }
        });
        ui.add_space(8.0);
        let (label, hint) = match card.task {
            ArchiveTask::ToFolder => (
                "Write files",
                "Write every member as a file, unpacked (a new or empty folder)",
            ),
            ArchiveTask::FromFolder => ("Check", "Show which members the changed files replace"),
        };
        let why = if !idle {
            Some("An action is running")
        } else if chosen.is_none() {
            Some("Choose an archive first")
        } else if card.task == ArchiveTask::ToFolder && card.output.trim().is_empty() {
            Some("Name the folder to write to first")
        } else if card.task == ArchiveTask::FromFolder && card.folder.trim().is_empty() {
            Some("Name the folder made by Archive to folder first")
        } else {
            None
        };
        if main_action_unless(ui, label, hint, why) {
            run = true;
        }
        if let Some(fraction) = packed {
            ui.add_space(6.0);
            let height = widgets::PROGRESS_HEIGHT;
            match fraction {
                Some(fraction) => {
                    widgets::progress_bar(ui, &t, fraction);
                }
                // its room, so nothing moves when the job first reports
                None => {
                    ui.allocate_space(egui::vec2(ui.available_width(), height));
                }
            }
        }
        ui.add_space(10.0);
        let ours = |pr: &std::path::PathBuf, a: &String| {
            Some(pr) == project.as_ref() && Some(a) == chosen.as_ref()
        };
        if let Some((_, why)) = card
            .failed
            .as_ref()
            .filter(|(pr, _)| Some(pr) == project.as_ref())
        {
            outcome(ui, &t, Tone::Warning, &format!("Failed: {why}"));
        }
        if card.cancelled.as_ref() == project.as_ref() && card.cancelled.is_some() {
            let text = "Cancelled: nothing was written, the archive is as it was";
            outcome(ui, &t, Tone::Info, text);
        }
        match card.task {
            ArchiveTask::ToFolder => {
                if let Some((_, _, line)) = card.exported.as_ref().filter(|(pr, a, _)| ours(pr, a))
                {
                    let (text, tone) = match line {
                        Status::Info(text) => (text, Tone::Done),
                        Status::Error(text) => (text, Tone::Warning),
                    };
                    outcome(ui, &t, tone, text);
                }
            }
            ArchiveTask::FromFolder => {
                if let Some((_, _, folder, report, applied)) =
                    card.import.as_ref().filter(|(pr, a, ..)| ours(pr, a))
                {
                    let tone = if report.refused.is_empty() {
                        Tone::Done
                    } else {
                        Tone::Warning
                    };
                    outcome(ui, &t, tone, &import_line(report, *applied, garc));
                    if !report.changes.is_empty() || !report.refused.is_empty() {
                        ui.add_space(6.0);
                        changes(ui, &t, report, garc);
                    }
                    if !*applied
                        && !report.changes.is_empty()
                        && report.refused.is_empty()
                        && *folder == card.folder.trim()
                    {
                        ui.add_space(6.0);
                        if let Some(files) = card.ask_apply.clone() {
                            let names = files
                                .iter()
                                .map(|f| f.rsplit('/').next().unwrap_or(f))
                                .collect::<Vec<_>>()
                                .join(", ");
                            let text = format!(
                                "Unsaved edits in {names} are discarded when the archive is written."
                            );
                            let answer = discard_ask(ui, &t, &text, idle);
                            apply = answer == Some(true);
                            if answer.is_some() {
                                card.ask_apply = None;
                            }
                        } else if ui
                            .add(widgets::filled(&t, "Apply").icon(Icon::Check).enabled(idle))
                            .on_hover_text(
                                "Write the changed members into the archive; its original is kept. \
                                 Unsaved edits of its files in open panes are discarded: you are \
                                 asked first",
                            )
                            .clicked()
                        {
                            if unsaved.is_empty() {
                                apply = true;
                            } else {
                                card.ask_apply = Some(unsaved.clone());
                            }
                        }
                    }
                }
            }
        }
    });
    if run {
        if let Some(archive) = chosen {
            state.archive_card.archive = archive;
        }
        state.run_archive_card();
    }
    if apply {
        state.archive_import(true);
    }
}

/// What a line of the card says happened.
#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Done,
    Info,
    Warning,
}

/// What the last action did: its symbol and the line, wrapped.
fn outcome(ui: &mut Ui, t: &Tokens, tone: Tone, text: &str) {
    let r = &t.roles;
    let (icon, ink) = match tone {
        Tone::Done => (Icon::CheckCircle, r.success),
        Tone::Info => (Icon::Info, r.on_surface_variant),
        Tone::Warning => (Icon::Warning, r.warning),
    };
    let font = t.type_scale.body_medium.font();
    widgets::icon_text(ui, (icon, t.size.icon_small), ink, font, text);
}

/// The members a folder changes and what is refused, on a card of their own.
fn changes(ui: &mut Ui, t: &Tokens, report: &FolderImport, garc: bool) {
    let r = &t.roles;
    egui::Frame::new()
        .fill(r.surface_container_highest)
        .corner_radius(t.radius.card)
        .inner_margin(Margin {
            left: 16,
            right: 16 - crate::theme::SCROLL_GUTTER as i8,
            top: 12,
            bottom: 12,
        })
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("archive-import")
                .max_height(200.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_max_width(ui.available_width() - crate::theme::SCROLL_GUTTER);
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                    let word = if garc { "Entry" } else { "Member" };
                    for name in &report.changes {
                        ui.label(format!("{word} {name}"));
                    }
                    for (name, why) in &report.refused {
                        ui.label(RichText::new(format!("Refused: {name}: {why}")).color(r.warning));
                    }
                    for name in &report.stored_unpacked {
                        ui.label(
                            RichText::new(format!(
                                "Stored unpacked: {name}: BLZ cannot shrink the new data"
                            ))
                            .color(r.on_surface_variant),
                        );
                    }
                });
        });
}

/// Asks before unsaved edits are discarded: true to apply, false to keep editing.
fn discard_ask(ui: &mut Ui, t: &Tokens, text: &str, idle: bool) -> Option<bool> {
    let mut answer = None;
    egui::Frame::new()
        .fill(t.roles.surface_container_highest)
        .corner_radius(t.radius.card)
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            outcome(ui, t, Tone::Warning, text);
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                let discard = widgets::filled(t, "Apply and discard edits").enabled(idle);
                if ui.add(discard).clicked() {
                    answer = Some(true);
                }
                if ui.add(widgets::outlined(t, "Keep editing")).clicked() {
                    answer = Some(false);
                }
            });
        });
    answer
}

#[cfg(test)]
mod tests {
    use super::super::tests::{
        assert_reads_in_dark, assert_reads_in_light, harness_sized, state_at, to_dark, to_light,
    };
    use crate::state::GuiState;
    use citrus_core::keys::{KeyFileFormat, write_key_file};
    use citrus_core::output::Cancel;
    use citrus_core::test_support::cia::{CiaSpec, build_cia};
    use citrus_core::test_support::ncch::{NcchSpec, build_ncch_spec, dummy_keys};
    use citrus_core::test_support::romfs::{build_ivfc, build_romfs, sample_romfs_files};
    use citrustool::front::testing::Fixture;
    use citrustool_archive::lz11;
    use citrustool_archive::testing::{SubSpec, garc_bytes, pack_bytes};
    use eframe::egui;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    const GARC: &str = "0000/romfs/arc/7";

    fn at(entry: &str) -> String {
        format!("{GARC}::{entry}")
    }

    fn one(bytes: Vec<u8>) -> Vec<SubSpec> {
        vec![(0, bytes, 0)]
    }

    /// A model (LZ11-packed), a pack of two members and eight bytes no tool reads.
    fn sample_garc() -> Vec<u8> {
        garc_bytes(
            0x0400,
            4,
            &[
                one(lz11::compress(&citrustool_model::testing::cgfx_model())),
                one(pack_bytes(b"AD", 4, &[b"first", b"second"])),
                one(b"ABCDEFGH".to_vec()),
            ],
        )
    }

    /// The front ends' fixture, with `garc` at `arc/7` in the RomFS the project was unpacked
    /// from: the archive is unchanged until something writes it.
    fn garc_fixture(garc: &[u8]) -> Fixture {
        fixture_with(garc, &[])
    }

    /// [`garc_fixture`] with `more` files (RomFS path, bytes) unpacked beside it.
    fn fixture_with(garc: &[u8], more: &[(&'static str, Vec<u8>)]) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let keys = dummy_keys();
        let root = dir.path();
        let mut files = sample_romfs_files();
        files.push(("arc/7", garc.to_vec()));
        files.extend(more.iter().cloned());
        let files: Vec<(&str, &[u8])> = files.iter().map(|(p, d)| (*p, d.as_slice())).collect();
        let mut cxi = NcchSpec::sample_cxi_with_romfs(false);
        cxi.romfs = build_ivfc(&build_romfs(&files));
        let mut spec = CiaSpec::sample_with_romfs(&keys, false);
        spec.contents[0].data = build_ncch_spec(&cxi, &keys);
        std::fs::write(root.join("game.cia"), build_cia(&spec, &keys)).unwrap();
        std::fs::create_dir(root.join("keys")).unwrap();
        let key_file = root.join("keys/keys.txt");
        std::fs::write(&key_file, write_key_file(&keys, KeyFileFormat::Azahar)).unwrap();
        citrustool::ops::extract(
            &root.join("game.cia"),
            &root.join("project"),
            Some(&key_file),
            false,
            &Cancel::default(),
        )
        .unwrap();
        Fixture {
            dir,
            keys: key_file,
        }
    }

    type H = Harness<'static, GuiState>;

    /// The file view of the project at 1440 x 900, with the archive's folder open.
    fn files(state: GuiState) -> H {
        let mut h = harness_sized(state, 0.25, egui::vec2(1440.0, 900.0));
        h.get_by_label("Files (F)").click();
        h.run();
        open_folders(&mut h);
        h
    }

    /// Opens the folders down to the archive: the content, the RomFS and `arc`.
    fn open_folders(h: &mut H) {
        for folder in ["0000", "romfs", "arc"] {
            if row(h, "7").is_none() {
                h.get_all_by_label(folder).next().unwrap().click();
                h.run();
                h.run();
            }
        }
    }

    /// The row labelled `name` that sits furthest in (entries share names with the content
    /// folders `0000` and `0001`).
    fn row<'a>(h: &'a H, name: &'a str) -> Option<egui_kittest::Node<'a>> {
        // in the explorer only: the file view's head names the open file too
        h.query_all_by_label(name)
            .filter(|n| n.rect().left() < super::super::explorer::WIDTH)
            .max_by(|a, b| a.rect().left().total_cmp(&b.rect().left()))
            .filter(|n| name == "7" || name.starts_with("::") || n.rect().left() > 60.0)
    }

    fn get<'a>(h: &'a H, name: &'a str) -> egui_kittest::Node<'a> {
        row(h, name).unwrap_or_else(|| panic!("no row {name}"))
    }

    fn press(h: &mut H, name: &str, key: egui::Key) {
        get(h, name).focus();
        h.run();
        h.key_press(key);
        h.run();
        h.run();
    }

    fn settle(h: &mut H) {
        for _ in 0..400 {
            h.run_steps(2);
            if h.state().running().is_none() && h.state().archive_reads.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        h.run();
    }

    /// The words of the row of `name`: the tags and states drawn beside it.
    fn beside(h: &H, name: &str, word: &str) -> bool {
        let row = get(h, name).rect();
        h.query_all_by_label(word).any(|n| {
            (n.rect().center().y - row.center().y).abs() < 4.0 && n.rect().left() > row.left()
        })
    }

    #[test]
    fn garc_opens_like_a_folder() {
        for light in [false, true] {
            let f = garc_fixture(&sample_garc());
            let mut h = files(state_at(&f, "project/"));
            if light {
                to_light(&mut h);
            }
            // a file with the Archive tag, folded
            assert!(beside(&h, "7", "Archive"), "the archive's tag");
            assert!(row(&h, "0000").is_none());
            h.get_by_label("Unfold 7");
            press(&mut h, "7", egui::Key::ArrowRight);
            settle(&mut h);
            for entry in ["0000", "0001", "0002"] {
                get(&h, entry);
            }
            // the pack entry unfolds into its members
            assert!(row(&h, "::0").is_none());
            h.get_by_label("Unfold 0001").click();
            h.run();
            h.run();
            get(&h, "::0");
            get(&h, "::1");
            press(&mut h, "0001", egui::Key::ArrowLeft);
            assert!(row(&h, "::0").is_none(), "Left folds it again");
            // the entries sit below the archive, indented
            let archive = get(&h, "7").rect();
            let entry = get(&h, "0000").rect();
            assert!(entry.top() > archive.bottom() - 1.0 && entry.left() > archive.left());
            if light {
                assert_reads_in_light(&h, &["7", "0000", "Archive"]);
            }
            // Left folds the archive
            press(&mut h, "7", egui::Key::ArrowLeft);
            assert!(row(&h, "0000").is_none());
        }
    }

    #[test]
    fn a_bch_entry_opens_in_hex_with_the_note() {
        let garc = garc_bytes(0x0400, 4, &[one(b"BCH\0ABCDEFGH".to_vec())]);
        let f = garc_fixture(&garc);
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        get(&h, "0000").click();
        settle(&mut h);
        assert!(h.state().hex.is_some(), "the entry is in the hex editor");
        assert!(
            h.query_by_label("Model cannot read this BCH yet; it opens in hex.")
                .is_some()
        );
        // the open row's outlined tag keeps its edge on the selection's container
        let row = get(&h, "0000").rect();
        let edge = super::super::tests::roles_in(&h.ctx, h.ctx.theme()).on_secondary_container;
        assert!(h.output().shapes.iter().any(|s| match &s.shape {
            egui::epaint::Shape::Rect(r) =>
                r.stroke.color == edge && r.stroke.width == 1.0 && row.contains_rect(r.rect),
            _ => false,
        }));
    }

    #[test]
    fn empty_slots_are_hidden_and_counted() {
        let pack = pack_bytes(b"AD", 4, &[b"abcd", b""]);
        let garc = garc_bytes(
            0x0400,
            4,
            &[one(b"first".to_vec()), one(Vec::new()), one(pack)],
        );
        let f = garc_fixture(&garc);
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        get(&h, "0000");
        get(&h, "0002");
        assert!(row(&h, "0001").is_none(), "the empty entry is hidden");
        h.get_by_label("Unfold 0002").click();
        h.run();
        h.run();
        get(&h, "::0");
        assert!(row(&h, "::1").is_none(), "the empty member is hidden");
        let view = h.state().files.as_ref().unwrap();
        assert!(h.query_by_label("Empty files").is_none(), "no Empty chip");
        let archive = citrustool::front::files::flatten_all(&view.tree)
            .into_iter()
            .find(|(n, _)| n.path.ends_with("arc/7"))
            .unwrap()
            .0;
        assert_eq!(
            archive.kind.as_ref().unwrap().describe(),
            "GARC, 3 entries, 1 empty"
        );
    }

    #[test]
    fn an_unfold_is_stopped_when_its_view_goes() {
        let f = garc_fixture(&sample_garc());
        let mut state = state_at(&f, "project/");
        state.archive_threads = true;
        state
            .archive_pause
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let mut h = files(state);
        get(&h, "7").focus();
        h.run();
        h.key_press(egui::Key::ArrowRight);
        h.run_steps(2);
        let cancel = h.state().archive_reads[GARC].cancel.clone();
        assert!(!cancel.is_cancelled());
        // the files view closes: the read on its way is told to stop
        h.state_mut().files = None;
        h.state_mut().poll_archives();
        assert!(cancel.is_cancelled());
        assert!(h.state().archive_reads.is_empty());
        h.state()
            .archive_pause
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }

    #[test]
    fn kinds_fill_in_from_the_background() {
        let f = garc_fixture(&sample_garc());
        let mut state = state_at(&f, "project/");
        state.archive_threads = true;
        state
            .archive_pause
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let mut h = files(state);
        get(&h, "7").focus();
        h.run();
        h.key_press(egui::Key::ArrowRight);
        h.run_steps(4);
        // the entries show at once, their kinds once they are read
        get(&h, "0000");
        assert!(beside(&h, "7", "Reading…"), "Reading… beside the archive");
        assert!(!beside(&h, "0000", "Model"));
        assert!(
            h.query_by_label("Unfold 0001").is_none(),
            "no pack known yet"
        );
        let filters = h.state().explorer_filters;
        h.run_steps(5);
        assert_eq!(
            h.state().explorer_filters,
            filters,
            "nothing worked out per frame"
        );
        h.state()
            .archive_pause
            .store(false, std::sync::atomic::Ordering::SeqCst);
        settle(&mut h);
        assert!(h.query_by_label("Reading…").is_none());
        assert!(beside(&h, "0000", "Model"), "the model entry's tag");
        h.get_by_label("Unfold 0001");
        // read once: folding and unfolding again reads nothing
        press(&mut h, "7", egui::Key::ArrowLeft);
        press(&mut h, "7", egui::Key::ArrowRight);
        assert!(h.state().archive_reads.is_empty());
        assert!(beside(&h, "0000", "Model"));
    }

    #[test]
    fn cgfx_entry_opens_in_model() {
        let f = garc_fixture(&sample_garc());
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        // Enter opens the entry in its tool
        press(&mut h, "0000", egui::Key::Enter);
        settle(&mut h);
        let selected = h.state().files.as_ref().unwrap().selected.clone();
        assert_eq!(selected.as_deref(), Some(at("0000").as_str()));
        let model = h.state().model_panes.first().and_then(|m| m.open.as_ref());
        assert_eq!(model.map(|o| o.path.as_str()), Some(at("0000").as_str()));
        assert!(h.state().hex.is_none(), "not the hex editor");
        h.get_by_label("Save for Blender (glTF)");
        h.get_by_label("1 particle set and its emitters: only their names are read");
        // the rail names the tool
        let open = h.state().open.clone().unwrap();
        let (view, tool) = super::super::single::mode_at(h.state(), &open.project, &at("0000"));
        assert_eq!(view, citrustool::front::path::View::Model);
        assert_eq!(tool, Some(citrustool::front::path::View::Model));
    }

    /// The file view on the archive's third entry, whose bytes only the hex editor shows.
    fn on_bytes(f: &Fixture) -> H {
        let mut h = files(state_at(f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        get(&h, "0002").click();
        h.run();
        h
    }

    fn write_bytes(h: &mut H) {
        assert!(h.query_by_label_contains("00000000  41 42 43").is_some());
        {
            let open = h.state_mut().hex.as_mut().unwrap();
            open.offset = 2;
            open.input = "7a 7a".into();
        }
        h.run();
        h.get_by_label("Write").click();
        h.run();
        settle(h);
    }

    #[test]
    fn hex_edit_of_an_entry_marks_the_archive_changed() {
        let f = garc_fixture(&sample_garc());
        let root = f.dir.path().join("project");
        let mut h = on_bytes(&f);
        assert!(!beside(&h, "7", "changed"));
        assert!(!beside(&h, "0002", "changed"));
        write_bytes(&mut h);
        assert_eq!(
            citrustool_archive::members::read(&root, &at("0002")).unwrap(),
            b"ABzzEFGH"
        );
        // the archive and the entry say so, the others do not
        assert!(beside(&h, "7", "changed"), "the archive is changed");
        assert!(beside(&h, "0002", "changed"), "the entry is changed");
        assert!(!beside(&h, "0000", "changed"));
        assert!(!beside(&h, "0001", "changed"));
        assert_eq!(h.state().files.as_ref().unwrap().changed, 1);
        // Only changes keeps the archive with that entry alone
        h.get_by_label("Only changes").click();
        h.run();
        h.run();
        get(&h, "0002");
        assert!(row(&h, "0000").is_none());
        // the model entry still opens in its tool after the re-read
        h.get_by_label("Only changes").click();
        h.run();
        get(&h, "0000").click();
        settle(&mut h);
        assert!(
            h.state()
                .model_panes
                .first()
                .and_then(|m| m.open.as_ref())
                .is_some_and(|o| o.path == at("0000"))
        );
    }

    #[test]
    fn restore_a_member() {
        let f = garc_fixture(&sample_garc());
        let root = f.dir.path().join("project");
        let before = std::fs::read(root.join(GARC)).unwrap();
        let mut h = on_bytes(&f);
        write_bytes(&mut h);
        assert!(beside(&h, "0002", "changed"));
        h.get_by_label("Restore original").click();
        h.run();
        settle(&mut h);
        assert_eq!(
            std::fs::read(root.join(GARC)).unwrap(),
            before,
            "byte for byte"
        );
        assert!(!beside(&h, "0002", "changed"));
        assert!(!beside(&h, "7", "changed"));
        assert!(h.query_by_label_contains("00000000  41 42 43 44").is_some());
        // step 2 undoes the whole archive, after its question
        write_bytes(&mut h);
        h.get_by_label("Back to the path").click();
        settle(&mut h);
        h.get_by_role_and_label(egui::accesskit::Role::Button, &format!("Undo {GARC}"))
            .click();
        h.run();
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Yes, undo")
            .click();
        settle(&mut h);
        assert!(
            h.query_all_by_label(&format!("restored {GARC} as unpacked"))
                .next()
                .is_some(),
            "{:?}",
            h.state().status
        );
        assert_eq!(std::fs::read(root.join(GARC)).unwrap(), before);
        assert_eq!(h.state().files.as_ref().unwrap().changed, 0);
    }

    #[test]
    fn archive_to_folder_and_back_dry_run() {
        for light in [false, true] {
            let f = garc_fixture(&sample_garc());
            let root = f.dir.path().join("project");
            let before = std::fs::read(root.join(GARC)).unwrap();
            let mut state = state_at(&f, "project/");
            state.sync_form();
            state.load_files();
            let mut h = harness_sized(state, 0.25, egui::vec2(1440.0, 900.0));
            settle(&mut h);
            if light {
                to_light(&mut h);
            }
            h.get_by_label("Archives (R)").click();
            h.run();
            h.get_by_label("Archive to folder");
            let out = tempfile::tempdir().unwrap();
            let folder = out.path().join("entries");
            h.state_mut().archive_card.output = folder.display().to_string();
            h.run();
            h.get_by_label("Write files").click();
            settle(&mut h);
            assert!(
                h.query_all_by_label_contains("3 files written to")
                    .next()
                    .is_some()
            );
            assert_eq!(std::fs::read(folder.join("0002")).unwrap(), b"ABCDEFGH");
            // three changed files: the dry run says so and writes nothing
            let mut model = std::fs::read(folder.join("0000")).unwrap();
            let last = model.len() - 1;
            model[last] ^= 1;
            std::fs::write(folder.join("0000"), model).unwrap();
            std::fs::write(
                folder.join("0001"),
                pack_bytes(b"AD", 4, &[b"FIRST", b"second"]),
            )
            .unwrap();
            std::fs::write(folder.join("0002"), b"abcdefgh").unwrap();
            h.get_by_label("Folder to archive").click();
            h.run();
            h.state_mut().archive_card.folder = folder.display().to_string();
            h.run();
            h.get_by_label("Check").click();
            settle(&mut h);
            assert!(
                h.query_all_by_label("3 entries would change")
                    .next()
                    .is_some()
            );
            h.get_by_label("Entry 0001");
            assert_eq!(std::fs::read(root.join(GARC)).unwrap(), before, "a dry run");
            if light {
                assert_reads_in_light(&h, &["3 entries would change", "Apply"]);
            }
            h.get_by_label("Apply").click();
            settle(&mut h);
            assert!(h.query_all_by_label("3 entries written").next().is_some());
            assert_eq!(
                citrustool_archive::members::read(&root, &at("0002")).unwrap(),
                b"abcdefgh"
            );
            assert_eq!(
                citrustool_archive::members::read(&root, &at("0001::0")).unwrap(),
                b"FIRST\0\0\0"
            );
            assert_ne!(std::fs::read(root.join(GARC)).unwrap(), before);
            assert_eq!(h.state().files.as_ref().unwrap().changed, 1, "read again");
        }
    }

    #[test]
    fn the_card_imports_pack_member_edits() {
        let f = garc_fixture(&sample_garc());
        let root = f.dir.path().join("project");
        let mut state = state_at(&f, "project/");
        state.sync_form();
        state.load_files();
        let mut h = harness_sized(state, 0.25, egui::vec2(1440.0, 900.0));
        settle(&mut h);
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("entries");
        // a folder with the packs' members, as `citrustool archive extract --packs` makes it
        let done = citrustool::front::archive_folder::to_folder(
            &root,
            GARC,
            &folder,
            true,
            &Cancel::default(),
        )
        .unwrap();
        assert_eq!(done.members, 2);
        std::fs::write(folder.join("0001.members/1"), b"SECOND!").unwrap();
        h.get_by_label("Archives (R)").click();
        h.run();
        h.get_by_label("Folder to archive").click();
        h.run();
        h.state_mut().archive_card.folder = folder.display().to_string();
        h.run();
        h.get_by_label("Check").click();
        settle(&mut h);
        assert!(
            h.query_all_by_label_contains("1 entry would change")
                .next()
                .is_some(),
            "the member edit is seen"
        );
        h.get_by_label("Apply").click();
        settle(&mut h);
        assert!(
            h.query_all_by_label_contains("1 entry written")
                .next()
                .is_some()
        );
        let read =
            |n: &str| citrustool_archive::members::read(&root, &format!("{GARC}::{n}")).unwrap();
        assert!(read("0001::1").starts_with(b"SECOND!"));
        assert_eq!(read("0001::0"), b"first\0\0\0");
    }

    #[test]
    fn fifty_thousand_entries_stay_smooth() {
        let f = citrustool::front::testing::fixture();
        let entries: Vec<Vec<SubSpec>> = (0..50_000u32)
            .map(|i| one(i.to_le_bytes().to_vec()))
            .collect();
        let file = f.dir.path().join("project").join(GARC);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, garc_bytes(0x0400, 4, &entries)).unwrap();
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        get(&h, "0000");
        get(&h, "49999");
        assert!(row(&h, "25000").is_none(), "not drawn out of view");
        let drawn = (0..50_000)
            .filter(|i| row(&h, &format!("{i:04}")).is_some())
            .take(200)
            .count();
        assert!(drawn > 5 && drawn < 80, "{drawn} rows drawn");
        let filters = h.state().explorer_filters;
        let started = std::time::Instant::now();
        for _ in 0..10 {
            h.step();
        }
        let per_frame = started.elapsed() / 10;
        assert!(
            per_frame < std::time::Duration::from_millis(100),
            "{per_frame:?} a frame"
        );
        assert_eq!(
            h.state().explorer_filters,
            filters,
            "the tree is not filtered per frame"
        );
        // the keys walk the entries and the view follows
        press(&mut h, "0000", egui::Key::ArrowDown);
        for _ in 0..59 {
            h.key_press(egui::Key::ArrowDown);
            h.run();
        }
        h.run();
        let row = get(&h, "0060");
        assert!(row.accesskit_node().is_focused(), "the row has the focus");
        h.key_press(egui::Key::ArrowUp);
        h.run();
        h.run();
        assert!(get(&h, "0059").accesskit_node().is_focused());
    }

    /// The members of a SARC reach the tools from the file tree's kinds: no tool walks the
    /// container while the project loads.
    #[test]
    fn sarc_members_reach_their_tools_from_the_tree() {
        use citrustool_texture::pica::Format;
        let image = citrustool_texture::testing::clim_bytes(8, 8, Format::Rgba4);
        let flim = citrustool_texture::testing::flim_bytes(5, 20, Format::Rgba4, 4);
        let mut bad = flim.clone();
        let swizzle = bad.len() - 0x14 + 15;
        bad[swizzle] = 1;
        let model = citrustool_model::testing::cgfx_model();
        let sarc = citrustool_archive::testing::sarc_bytes(
            false,
            0x80,
            &[
                ("timg/i.bclim", &image),
                ("timg/f.bflim", &flim),
                ("timg/bad.bflim", &bad),
                ("m.bcres", &model),
            ],
        );
        let f = garc_fixture(&sarc);
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        let view = h.state().files.as_ref().unwrap();
        assert!(
            view.texture_files.contains(&at("timg/i.bclim")),
            "{:?}",
            view.texture_files
        );
        assert!(
            view.texture_files.contains(&at("timg/f.bflim")),
            "a BFLIM opens in CitrusTool-Texture: {:?}",
            view.texture_files
        );
        assert!(
            !view.texture_files.contains(&at("timg/bad.bflim")),
            "one Texture cannot read stays in hex"
        );
        assert!(
            view.model_files.contains(&at("m.bcres")),
            "{:?}",
            view.model_files
        );
        assert_eq!(view.own_files.0, 0, "the tools listed no member themselves");
        assert_eq!(view.own_files.2, 0);
    }

    /// A Pokemon model that is packed on its own opens in the model view as others do; one of a
    /// version that is not read opens in hex, packed or not.
    #[test]
    fn packed_pokemon_models_reach_the_model_view() {
        use citrustool_texture::lz11::compress;
        let model = citrustool_model::testing::gf_model("Fs", "skin");
        let mut later = model.clone();
        later[..4].copy_from_slice(&0x1504_1213u32.to_le_bytes());
        let (packed, unread) = (compress(&model), compress(&later));
        let sarc = citrustool_archive::testing::sarc_bytes(
            false,
            0x80,
            &[
                ("a.bin", &model),
                ("b.bin", &packed),
                ("c.bin", &later),
                ("d.bin", &unread),
            ],
        );
        let f = garc_fixture(&sarc);
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        let view = h.state().files.as_ref().unwrap();
        let there = ["a.bin", "b.bin", "c.bin", "d.bin"].map(|n| view.model_files.contains(&at(n)));
        assert_eq!(there, [true, true, false, false]);
    }

    /// A DARC's own images are its textures' entries, not texture files of their own: the GUI
    /// lists the same texture files as CitrusTool-Texture does, an old `_LZ.bin` DARC included.
    #[test]
    fn a_darcs_own_images_are_no_texture_files_of_their_own() {
        use citrustool_texture::pica::Format;
        let image = citrustool_texture::testing::clim_bytes(8, 8, Format::Rgba4);
        let sarc = citrustool_archive::testing::sarc_bytes(false, 0x80, &[("deep.bclim", &image)]);
        let darc = citrustool_texture::testing::darc_bytes(&[
            ("timg/x.bclim", image.clone()),
            ("in.sarc", sarc),
        ]);
        let f = garc_fixture(&darc);
        let lz = "0000/romfs/msg/talk_LZ.bin";
        let full = f.dir.path().join("project").join(lz);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        let packed = citrustool_texture::testing::darc_bytes(&[("timg/y.bclim", image)]);
        std::fs::write(&full, lz11::compress(&packed)).unwrap();
        let mut h = harness_sized(state_at(&f, "project/"), 0.25, egui::vec2(1440.0, 900.0));
        h.get_by_label("Files (F)").click();
        h.run();
        settle(&mut h);
        let view = h.state().files.as_ref().unwrap();
        assert!(
            view.texture_files.contains(GARC),
            "{:?}",
            view.texture_files
        );
        assert!(view.texture_files.contains(lz));
        assert!(
            !view.texture_files.contains(&at("timg/x.bclim")),
            "{:?}",
            view.texture_files
        );
        assert!(!view.texture_files.contains(&format!("{lz}::timg/y.bclim")));
        assert!(
            view.texture_files.contains(&at("in.sarc::deep.bclim")),
            "deeper ones stay"
        );
        let cli: std::collections::BTreeSet<String> =
            citrustool_texture::project::TextureProject::open(&f.dir.path().join("project"))
                .unwrap()
                .files()
                .into_iter()
                .map(|t| t.path)
                .collect();
        assert_eq!(cli, view.texture_files, "the GUI and the CLI list the same");
    }

    #[test]
    fn a_darc_inside_another_container_opens_in_texture() {
        use citrustool_texture::pica::Format;
        let image = citrustool_texture::testing::clim_bytes(8, 8, Format::Rgba4);
        let darc = citrustool_texture::testing::darc_bytes(&[("timg/a.bclim", image)]);
        let sarc = citrustool_archive::testing::sarc_bytes(false, 0x80, &[("ui.arc", &darc)]);
        let f = garc_fixture(&garc_bytes(0x0400, 4, &[one(b"x".to_vec())]));
        let file = "0000/romfs/ui.sarc";
        std::fs::write(f.dir.path().join("project").join(file), &sarc).unwrap();
        let mut h = harness_sized(state_at(&f, "project/"), 0.25, egui::vec2(1440.0, 900.0));
        h.get_by_label("Files (F)").click();
        h.run();
        settle(&mut h);
        let view = h.state().files.as_ref().unwrap();
        let inner = format!("{file}::ui.arc");
        assert!(
            view.texture_files.contains(&inner),
            "{:?}",
            view.texture_files
        );
        assert!(
            !view
                .texture_files
                .contains(&format!("{inner}::timg/a.bclim"))
        );
        let cli: std::collections::BTreeSet<String> =
            citrustool_texture::project::TextureProject::open(&f.dir.path().join("project"))
                .unwrap()
                .files()
                .into_iter()
                .map(|t| t.path)
                .collect();
        assert_eq!(cli, view.texture_files, "the GUI and the CLI list the same");
    }

    #[test]
    fn a_darc_is_judged_by_its_own_members() {
        use citrustool_texture::pica::Format;
        let image = citrustool_texture::testing::clim_bytes(8, 8, Format::Rgba4);
        let sarc = citrustool_archive::testing::sarc_bytes(false, 0x80, &[("deep.bclim", &image)]);
        // the DARC's only images lie in a SARC inside it
        let darc = citrustool_texture::testing::darc_bytes(&[("in.sarc", sarc)]);
        let outer = citrustool_archive::testing::sarc_bytes(false, 0x80, &[("ui.arc", &darc)]);
        let f = fixture_with(
            &garc_bytes(0x0400, 4, &[one(b"x".to_vec())]),
            &[("arc/x.sarc", outer)],
        );
        let mut h = harness_sized(state_at(&f, "project/"), 0.25, egui::vec2(1440.0, 900.0));
        h.get_by_label("Files (F)").click();
        h.run();
        settle(&mut h);
        let view = h.state().files.as_ref().unwrap();
        let darc = "0000/romfs/arc/x.sarc::ui.arc";
        assert!(
            !view.texture_files.contains(darc) && !view.layout_files.contains(darc),
            "{:?}",
            view.texture_files
        );
        assert!(
            view.texture_files
                .contains(&format!("{darc}::in.sarc::deep.bclim")),
            "{:?}",
            view.texture_files
        );
    }

    /// Every kind routed to a tool opens there: no "cannot be read", not the hex editor.
    #[test]
    fn every_routed_kind_opens_in_its_tool() {
        use citrustool::front::path::View;
        use citrustool_audio::testing::{cstm_bytes, cwar_bytes, tone};
        use citrustool_texture::pica::Format;
        use citrustool_texture::testing::{clim_bytes, font_bytes, ptcl_bytes};
        let wave = citrustool_audio::cwav::write(
            0x0201_0000,
            16_000,
            &[tone(800, 16_000, 300.0, 9000.0)],
            None,
        )
        .unwrap();
        let warc = cwar_bytes(&[wave.clone(), wave.clone()]);
        let kinds: Vec<(Vec<u8>, View)> = vec![
            (clim_bytes(8, 8, Format::Rgba8), View::Texture),
            (font_bytes(0x20), View::Texture),
            (ptcl_bytes(), View::Texture),
            (
                cstm_bytes(&[tone(800, 16_000, 300.0, 9000.0)], 16_000, None, None),
                View::Audio,
            ),
            (wave.clone(), View::Audio),
            (cwar_bytes(&[wave.clone(), wave.clone()]), View::Audio),
            (citrustool_model::testing::cgfx_animated(), View::Model),
            (
                citrustool_model::testing::cgfx_textures_only(),
                View::Texture,
            ),
            (
                citrustool_text::testing::msbt_bytes(&[("001", "Hello")]),
                View::Text,
            ),
            (
                citrustool_text::testing::gf_text(&["Hello", "Bye"]),
                View::Text,
            ),
            (
                citrustool_audio::testing::csar_bytes(&citrustool_audio::testing::ArchiveSpec {
                    wave_archives: vec![warc.clone(), warc.clone(), warc],
                    extra_sounds: 0,
                }),
                View::Audio,
            ),
        ];
        let entries: Vec<Vec<SubSpec>> = kinds.iter().map(|(b, _)| one(b.clone())).collect();
        let f = garc_fixture(&garc_bytes(0x0400, 4, &entries));
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        // the cards count the project's files, not the entries routed to their tools
        let view = h.state().files.as_ref().unwrap();
        assert!(!view.texture_files.is_empty() && !view.audio_files.is_empty());
        assert_eq!(view.own_files.0, 0);
        assert_eq!(view.own_files.1, 0);
        for (i, (_, want)) in kinds.iter().enumerate() {
            let name = format!("{i:04}");
            get(&h, &name).click();
            settle(&mut h);
            let open = h.state().open.clone().unwrap();
            let (view, _) = super::super::single::mode_at(h.state(), &open.project, &at(&name));
            assert_eq!(view, *want, "{name}");
            assert!(h.state().hex.is_none(), "{name} is not in the hex editor");
            assert!(
                h.query_all_by_label_contains("cannot be read")
                    .next()
                    .is_none(),
                "{name} reads in its tool"
            );
            let st = h.state();
            let failed = st
                .texture_panes
                .iter()
                .map(|t| &t.load_error)
                .chain(st.audio_panes.iter().map(|t| &t.load_error))
                .chain(st.model_panes.iter().map(|t| &t.load_error))
                .any(|e| e.as_ref().is_some_and(|(path, _)| *path == at(&name)));
            assert!(!failed, "{name}: a tool failed to read it");
        }
    }

    #[test]
    fn a_search_reads_a_few_archives_at_a_time() {
        let f = citrustool::front::testing::fixture();
        let garc = sample_garc();
        for n in 0..6 {
            let file = f.dir.path().join(format!("project/0000/romfs/arc/{n}"));
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, &garc).unwrap();
        }
        let mut state = state_at(&f, "project/");
        state.archive_threads = true;
        state
            .archive_pause
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let mut h = harness_sized(state, 0.25, egui::vec2(1440.0, 900.0));
        h.get_by_label("Files (F)").click();
        h.run();
        // every archive matches and unfolds
        h.state_mut().explorer_query = "arc".into();
        h.run_steps(6);
        let reading = h.state().archive_reads.len();
        assert!((1..=2).contains(&reading), "{reading} reads at once");
        h.state()
            .archive_pause
            .store(false, std::sync::atomic::Ordering::SeqCst);
        settle(&mut h);
        h.run_steps(4);
        settle(&mut h);
        // the others in turn, as far as they are in view
        let read = h.state().files.as_ref().unwrap().kinds_read.len();
        assert!((3..=6).contains(&read), "{read} read");
        assert!(h.state().archive_reads.is_empty());
    }

    #[test]
    fn down_leaves_an_archive_row() {
        let f = garc_fixture(&sample_garc());
        let mut h = files(state_at(&f, "project/"));
        let focused = |h: &H, name: &str| get(h, name).accesskit_node().is_focused();
        // folded: Down goes to the next row below the archive
        press(&mut h, "7", egui::Key::ArrowDown);
        assert!(!focused(&h, "7"), "Down left the archive");
        // unfolded: Down goes to the first entry, Up back to the archive
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        press(&mut h, "7", egui::Key::ArrowDown);
        assert!(focused(&h, "0000"));
        h.key_press(egui::Key::ArrowUp);
        h.run();
        h.run();
        assert!(focused(&h, "7"));
    }

    /// An archive with an MSBT and a stream, entries the text and audio panes open.
    fn text_and_sound_garc() -> Vec<u8> {
        use citrustool_audio::testing::{cstm_bytes, tone};
        garc_bytes(
            0x0400,
            4,
            &[
                one(citrustool_text::testing::msbt_bytes(&[("001", "Hello")])),
                one(cstm_bytes(
                    &[tone(800, 16_000, 300.0, 9000.0)],
                    16_000,
                    None,
                    None,
                )),
            ],
        )
    }

    #[test]
    fn a_gf_text_line_edits_with_its_marks_protected() {
        use citrustool_text::lms::Token;
        for light in [false, true] {
            let gf = citrustool_text::testing::gf_text(&["Hello", "Bye"]);
            let f = garc_fixture(&garc_bytes(0x0400, 4, &[one(gf)]));
            let mut h = files(state_at(&f, "project/"));
            if light {
                to_light(&mut h);
            }
            press(&mut h, "7", egui::Key::ArrowRight);
            settle(&mut h);
            // the explorer knows the entry by its kind
            let tree = &h.state().files.as_ref().unwrap().tree;
            let node = crate::archive::find(tree, "0000/romfs/arc/7::0000").unwrap();
            assert_eq!(node.kind.as_ref().map(|k| k.format), Some("GF text"));
            get(&h, "0000").click();
            settle(&mut h);
            let member = "0000/romfs/arc/7::0000";
            {
                let pane = h.state_mut().texts.first_mut().unwrap();
                let open = pane.open.as_mut().unwrap();
                assert_eq!(open.path, member);
                // a mark kept, the text around it changed
                open.set_draft((0, 1), "Bye {pua:E07F}{gf:BE01} now".into());
                assert!(pane.save());
            }
            settle(&mut h);
            let project = citrustool::front::text::open(&f.dir.path().join("project")).unwrap();
            let file = project.load(member).unwrap();
            assert_eq!(
                file.parts[0].messages[1].tokens(),
                [
                    Token::Text("Bye ".into()),
                    Token::Pua(0xE07F),
                    Token::Gf {
                        code: 0xBE01,
                        params: vec![]
                    },
                    Token::Text(" now".into()),
                ]
            );
            // the simple view keeps every mark: an edit that drops one is no text edit
            assert!(!citrustool_text::markup::protected_edit(
                "Bye {pua:E07F}{gf:BE01} now",
                "Bye {pua:E07F} now"
            ));
            if light {
                assert_reads_in_light(&h, &["0000"]);
            }
        }
    }

    #[test]
    fn the_expert_tabs_know_gf_text() {
        use crate::text::ExpertTab;
        // the Editor offers the known codes, each with its parameter count
        let offers = super::super::text_editor_tab::gf_offers();
        assert_eq!(offers.len(), citrustool_text::gfcodes::KNOWN.len());
        assert!(offers.iter().any(|o| o.markup == "{gf:BE01}"));
        assert!(offers.iter().any(|o| o.markup == "{gf:FF00:0}"));
        // found by name and by meaning
        let found = super::super::text_editor_tab::filtered(&offers, "trainer name");
        assert_eq!(
            found.first().map(|o| o.markup.as_str()),
            Some("{gf:0100:0}")
        );
        let found = super::super::text_editor_tab::filtered(&offers, "wait_clear");
        assert_eq!(found.first().map(|o| o.markup.as_str()), Some("{gf:BE01}"));
        for light in [false, true] {
            let gf = citrustool_text::testing::gf_text(&["Hello", "Bye"]);
            let f = garc_fixture(&garc_bytes(0x0400, 4, &[one(gf)]));
            let mut h = files(state_at(&f, "project/"));
            if light {
                to_light(&mut h);
            }
            press(&mut h, "7", egui::Key::ArrowRight);
            settle(&mut h);
            get(&h, "0000").click();
            settle(&mut h);
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Expert")
                .click();
            h.run();
            let tab = |h: &mut H, tab: ExpertTab| {
                h.state_mut().texts[0].view.tab = tab;
                h.run();
                h.run();
            };
            tab(&mut h, ExpertTab::Tags);
            h.get_by_label_contains("152 known Game Freak codes");
            h.get_by_label("0100, trainer_name, Trainer name, 1, 0");
            for t in [ExpertTab::Source, ExpertTab::Languages] {
                tab(&mut h, t);
                h.get_by_label("Not for Game Freak text.");
            }
            // Limits: a changed line against the file's own originals
            h.state_mut().texts[0]
                .open
                .as_mut()
                .unwrap()
                .set_draft((0, 1), "Bye, and a longer line".into());
            tab(&mut h, ExpertTab::Limits);
            let wide = "wider than any original line of this file (22 > 5 characters)";
            assert!(h.query_all_by_label_contains(wide).next().is_some());
            // the yardstick is stated, not an MSBT box
            h.get_by_label("Widest original line: 5 characters");
            h.get_by_label("Fullest original page: 1 line");
            // a draft that does not parse hides nothing else
            h.state_mut().texts[0]
                .open
                .as_mut()
                .unwrap()
                .set_draft((0, 0), "{gf:".into());
            h.run();
            h.run();
            assert!(h.query_all_by_label_contains(wide).next().is_some());
            assert_eq!(h.state_mut().texts[0].unparsed(), 1);
            h.state_mut().texts[0]
                .open
                .as_mut()
                .unwrap()
                .remove_draft((0, 0));
            h.state_mut().texts[0]
                .open
                .as_mut()
                .unwrap()
                .remove_draft((0, 1));
            tab(&mut h, ExpertTab::Format);
            h.get_by_label("Game Freak text, 2 lines, 0 commands");
            if light {
                assert_reads_in_light(&h, &["Game Freak text, 2 lines, 0 commands"]);
            }
        }
    }

    #[test]
    fn a_text_save_into_a_sarc_marks_the_member_changed() {
        let sarc = citrustool_archive::testing::sarc_bytes(
            false,
            4,
            &[(
                "a.msbt",
                &citrustool_text::testing::msbt_bytes(&[("001", "Hello")]),
            )],
        );
        let f = fixture_with(&text_and_sound_garc(), &[("arc/msg.sarc", sarc)]);
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "msg.sarc", egui::Key::ArrowRight);
        settle(&mut h);
        get(&h, "a.msbt").click();
        settle(&mut h);
        let member = "0000/romfs/arc/msg.sarc::a.msbt";
        let changed = |h: &H| h.state().files.as_ref().unwrap().changed;
        let before = changed(&h);
        {
            let pane = h.state_mut().texts.first_mut().unwrap();
            assert_eq!(pane.open.as_ref().map(|o| o.path.as_str()), Some(member));
            pane.open.as_mut().unwrap().set_draft((0, 0), "Bye".into());
            assert!(pane.save());
        }
        settle(&mut h);
        assert!(changed(&h) > before, "the count follows the save");
        let node = crate::archive::find(&h.state().files.as_ref().unwrap().tree, member).unwrap();
        assert_ne!(node.state, citrustool::front::files::FileState::Unchanged);
    }

    #[test]
    fn apply_forgets_what_the_panes_hold() {
        use citrustool_audio::testing::{cstm_bytes, tone};
        let f = garc_fixture(&text_and_sound_garc());
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        for entry in ["0000", "0001"] {
            get(&h, entry).click();
            settle(&mut h);
        }
        let holds = |h: &H, entry: &str| {
            let st = h.state();
            st.audio_panes
                .iter()
                .filter_map(|p| p.open.as_ref().map(|o| o.path.clone()))
                .chain(
                    st.texts
                        .iter()
                        .filter_map(|t| t.open.as_ref().map(|o| o.path.clone())),
                )
                .any(|path| path == at(entry))
        };
        assert!(holds(&h, "0000") && holds(&h, "0001"), "both are open");
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("entries");
        let root = f.dir.path().join("project");
        citrustool::front::archive_folder::to_folder(
            &root,
            GARC,
            &folder,
            false,
            &Cancel::default(),
        )
        .unwrap();
        std::fs::write(
            folder.join("0000"),
            citrustool_text::testing::msbt_bytes(&[("001", "Hello there")]),
        )
        .unwrap();
        std::fs::write(
            folder.join("0001"),
            cstm_bytes(&[tone(900, 16_000, 500.0, 9000.0)], 16_000, None, None),
        )
        .unwrap();
        h.get_by_label("Back to the path").click();
        settle(&mut h);
        h.get_by_label("Archives (R)").click();
        h.run();
        h.get_by_label("Folder to archive").click();
        h.run();
        h.state_mut().archive_card.folder = folder.display().to_string();
        h.run();
        h.get_by_label("Check").click();
        settle(&mut h);
        h.get_by_label("Apply").click();
        settle(&mut h);
        assert!(h.query_all_by_label("2 entries written").next().is_some());
        assert!(
            !holds(&h, "0000") && !holds(&h, "0001"),
            "no pane keeps the old bytes"
        );
    }

    #[test]
    fn apply_asks_before_it_drops_unsaved_edits() {
        let f = garc_fixture(&sample_garc());
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        press(&mut h, "0000", egui::Key::Enter);
        settle(&mut h);
        let model_open = |h: &H| {
            h.state()
                .model_panes
                .iter()
                .any(|m| m.open.as_ref().is_some_and(|o| o.path == at("0000")))
        };
        assert!(model_open(&h));
        // an edit shown, not saved: leaving the file view keeps it
        {
            let st = h.state_mut();
            let pane = st
                .model_panes
                .iter_mut()
                .find(|m| m.open.is_some())
                .unwrap();
            let open = pane.open.as_mut().unwrap();
            open.edits.shown.push(("mesh".into(), false));
        }
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("entries");
        let root = f.dir.path().join("project");
        citrustool::front::archive_folder::to_folder(
            &root,
            GARC,
            &folder,
            false,
            &Cancel::default(),
        )
        .unwrap();
        std::fs::write(folder.join("0002"), b"abcdefgh").unwrap();
        h.get_by_label("Back to the path").click();
        settle(&mut h);
        h.get_by_label("Archives (R)").click();
        h.run();
        h.get_by_label("Folder to archive").click();
        h.run();
        h.state_mut().archive_card.archive = GARC.into();
        h.state_mut().archive_card.folder = folder.display().to_string();
        h.run();
        h.get_by_label("Check").click();
        settle(&mut h);
        let before = std::fs::read(root.join(GARC)).unwrap();
        h.get_by_label("Apply").click();
        settle(&mut h);
        // asked, nothing written, the edit still there
        assert!(
            h.query_all_by_label_contains("are discarded when the archive is written")
                .next()
                .is_some()
        );
        assert_eq!(std::fs::read(root.join(GARC)).unwrap(), before);
        assert!(model_open(&h));
        h.get_by_label("Keep editing").click();
        settle(&mut h);
        assert_eq!(std::fs::read(root.join(GARC)).unwrap(), before);
        assert!(model_open(&h), "the edit is kept");
        h.get_by_label("Apply").click();
        settle(&mut h);
        h.get_by_label("Apply and discard edits").click();
        settle(&mut h);
        assert!(
            h.query_all_by_label_contains("1 entry written")
                .next()
                .is_some()
        );
        assert!(!model_open(&h));
    }

    #[test]
    fn a_sound_edit_not_written_counts_as_unsaved() {
        let f = garc_fixture(&text_and_sound_garc());
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        get(&h, "0001").click();
        settle(&mut h);
        let root = f.dir.path().join("project");
        assert!(h.state().unsaved_in_archive(&root, GARC).is_empty());
        {
            let st = h.state_mut();
            let pane = st
                .audio_panes
                .iter_mut()
                .find(|a| a.open.is_some())
                .unwrap();
            pane.form().unwrap();
        }
        assert!(
            h.state().unsaved_in_archive(&root, GARC).is_empty(),
            "a form only filled is no edit"
        );
        {
            let st = h.state_mut();
            let pane = st
                .audio_panes
                .iter_mut()
                .find(|a| a.open.is_some())
                .unwrap();
            pane.form().unwrap().gain_db = -3.0;
        }
        assert_eq!(h.state().unsaved_in_archive(&root, GARC), [at("0001")]);
    }

    #[test]
    fn bytes_typed_in_the_hex_editor_count_as_unsaved() {
        let f = garc_fixture(&sample_garc());
        let mut h = on_bytes(&f);
        let root = f.dir.path().join("project");
        assert_eq!(
            h.state().hex.as_ref().map(|x| x.path.clone()),
            Some(at("0002"))
        );
        let typed = |h: &mut H, input: &str| {
            h.state_mut().hex.as_mut().unwrap().input = input.into();
            h.state().unsaved_in_archive(&root, GARC)
        };
        assert!(typed(&mut h, "").is_empty());
        assert!(typed(&mut h, "41").is_empty(), "the byte there already");
        assert_eq!(typed(&mut h, "42 42"), [at("0002")]);
        assert_eq!(typed(&mut h, "4"), [at("0002")], "typed, not yet bytes");
    }

    #[test]
    fn drafts_of_an_archive_count_and_go_with_an_apply() {
        let f = garc_fixture(&text_and_sound_garc());
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        get(&h, "0000").click();
        settle(&mut h);
        let root = f.dir.path().join("project");
        assert!(h.state().unsaved_in_archive(&root, GARC).is_empty());
        {
            let st = h.state_mut();
            let pane = st.texts.iter_mut().find(|t| t.project == root).unwrap();
            pane.plain_drafts.insert(at("0001"), "not saved".into());
            pane.flow_drafts
                .insert("0000/romfs/elsewhere.bin".into(), vec![1]);
        }
        assert_eq!(h.state().unsaved_in_archive(&root, GARC), [at("0001")]);
        h.state_mut().forget_archive(&root, GARC);
        let pane = h.state().texts.iter().find(|t| t.project == root).unwrap();
        assert!(pane.plain_drafts.is_empty(), "the archive's draft goes");
        assert_eq!(pane.flow_drafts.len(), 1, "another file's draft stays");
        assert!(h.state().unsaved_in_archive(&root, GARC).is_empty());
    }

    #[test]
    fn the_card_waits_for_the_files_and_its_fields() {
        let f = garc_fixture(&sample_garc());
        let mut state = state_at(&f, "project/");
        state.sync_form();
        let mut h = harness_sized(state, 0.25, egui::vec2(1440.0, 900.0));
        h.get_by_label("Archives (R)").click();
        h.run();
        settle(&mut h);
        let write = h.get_by_role_and_label(egui::accesskit::Role::Button, "Write files");
        assert!(
            write.accesskit_node().is_disabled(),
            "no folder to write to"
        );
        h.state_mut().archive_card.output = "/nowhere/entries".into();
        h.run();
        let write = h.get_by_role_and_label(egui::accesskit::Role::Button, "Write files");
        assert!(!write.accesskit_node().is_disabled());
        h.get_by_label("Folder to archive").click();
        h.run();
        let check = h.get_by_role_and_label(egui::accesskit::Role::Button, "Check");
        assert!(check.accesskit_node().is_disabled(), "no folder to check");
    }

    #[test]
    fn the_card_says_it_reads_the_files_first() {
        let f = garc_fixture(&sample_garc());
        let mut state = state_at(&f, "project/");
        state.sync_form();
        let mut h = harness_sized(state, 0.25, egui::vec2(1440.0, 900.0));
        // a job holds the files back: the card waits for them
        h.state_mut().files = None;
        h.state_mut().files_cache.clear();
        h.state_mut().run_now = false;
        h.state_mut().start("hold", |_| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            Ok(citrustool::ops::Outcome::default())
        });
        h.get_by_label("Archives (R)").click();
        h.run_steps(2);
        assert!(
            h.query_all_by_label_contains("Reading the files")
                .next()
                .is_some(),
            "the card says why it waits"
        );
        assert!(h.query_by_label_contains("no archives").is_none());
    }

    #[test]
    fn ctrl_k_finds_an_entry_by_address() {
        let f = garc_fixture(&sample_garc());
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        for query in ["7::0002", "7::2", "arc/7::2"] {
            let hits = crate::state::search_hits(h.state(), query);
            assert!(
                hits.contains(&crate::state::Hit::File(at("0002"))),
                "{query}"
            );
        }
        let hits = crate::state::search_hits(h.state(), "7::9");
        assert!(
            !hits
                .iter()
                .any(|hit| matches!(hit, crate::state::Hit::File(_)))
        );
    }

    #[test]
    fn show_in_folder_of_an_entry_is_its_archive() {
        let f = garc_fixture(&sample_garc());
        let h = on_bytes(&f);
        let button = h.get_by_role_and_label(egui::accesskit::Role::Button, "Show in folder");
        assert!(!button.accesskit_node().is_disabled());
        let root = f.dir.path().join("project");
        assert_eq!(
            super::super::files::on_disk_of(&root, &at("0002")),
            root.join(GARC)
        );
        assert_eq!(
            super::super::files::on_disk_of(&root, GARC),
            root.join(GARC)
        );
    }

    #[test]
    fn text_members_are_listed_once_and_moves_land_on_the_entry() {
        let f = garc_fixture(&text_and_sound_garc());
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        get(&h, "0000").click();
        settle(&mut h);
        let added = h.state().texts[0].members_added;
        assert!(added > 0);
        h.run_steps(5);
        assert_eq!(h.state().texts[0].members_added, added, "not every frame");
        // the text pane moves to the entry (a search hit, a leave answer): the entry, not the
        // archive row, is selected
        get(&h, "0001").click();
        settle(&mut h);
        h.state_mut().texts[0].moved = Some(at("0000"));
        h.run();
        h.run();
        assert_eq!(
            h.state().files.as_ref().unwrap().selected.as_deref(),
            Some(at("0000").as_str())
        );
    }

    #[test]
    fn a_read_drops_text_members_the_archive_no_longer_holds() {
        let f = garc_fixture(&sample_garc());
        let mut h = files(state_at(&f, "project/"));
        h.state_mut()
            .files
            .as_mut()
            .unwrap()
            .text_members
            .insert(at("0002"), (8, false));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        assert!(
            !h.state()
                .files
                .as_ref()
                .unwrap()
                .text_members
                .contains_key(&at("0002"))
        );
    }

    #[test]
    fn a_read_that_stops_is_not_asked_again() {
        let f = garc_fixture(&sample_garc());
        let mut h = files(state_at(&f, "project/"));
        let (tx, rx) = std::sync::mpsc::channel();
        drop(tx);
        let (project, stamp) = {
            let v = h.state().files.as_ref().unwrap();
            (v.project.clone(), v.stamp)
        };
        h.state_mut().archive_reads.insert(
            GARC.into(),
            crate::archive::PendingRead {
                project,
                stamp,
                rx,
                cancel: citrus_core::output::Cancel::default(),
            },
        );
        h.state_mut().poll_archives();
        let v = h.state().files.as_ref().unwrap();
        assert!(v.kinds_read.contains(GARC));
        assert_eq!(
            v.archive_problems.get(GARC).map(String::as_str),
            Some("the read stopped")
        );
        press(&mut h, "7", egui::Key::ArrowRight);
        assert!(h.state().archive_reads.is_empty(), "not asked again");
        assert!(beside(&h, "7", "Some entries not read"));
    }

    #[test]
    fn chips_count_what_the_entries_hold() {
        let f = garc_fixture(&sample_garc());
        let mut h = files(state_at(&f, "project/"));
        assert!(h.query_by_label("Model files").is_none());
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        h.get_by_label("Model files").click();
        h.run();
        h.run();
        // the archive stays with its model entry alone
        get(&h, "0000");
        assert!(row(&h, "0002").is_none());
    }

    #[test]
    fn saves_from_the_tools_rebuild_the_archive_and_mark_the_entry() {
        use citrustool_texture::pica::Format;
        let garc = garc_bytes(
            0x0400,
            4,
            &[
                one(lz11::compress(&citrustool_model::testing::cgfx_model())),
                one(citrustool_texture::testing::clim_bytes(
                    16,
                    8,
                    Format::Rgb565,
                )),
                one(citrustool_audio::testing::cstm_bytes(
                    &[citrustool_audio::testing::tone(800, 16_000, 300.0, 9000.0)],
                    16_000,
                    None,
                    None,
                )),
            ],
        );
        let f = garc_fixture(&garc);
        let root = f.dir.path().join("project");
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        let member = |n: &str| citrustool_archive::members::read(&root, &at(n)).unwrap();
        // Model: a colour edit saved
        get(&h, "0000").click();
        settle(&mut h);
        let model_before = member("0000");
        {
            use citrustool_model::patch::{ColorEdit, ColorSlot};
            let pane = &mut h.state_mut().model_panes[0];
            pane.change(|e| {
                e.colors.push(ColorEdit {
                    material: "skin_material".into(),
                    slot: ColorSlot::Diffuse,
                    rgba: [1.0, 0.0, 0.0, 1.0],
                })
            });
            pane.save_edits(false);
        }
        settle(&mut h);
        assert_ne!(member("0000"), model_before, "the model entry changed");
        assert!(beside(&h, "0000", "changed"));
        // Texture: a PNG of the image's size replaces it
        get(&h, "0001").click();
        settle(&mut h);
        let png = f.dir.path().join("white.png");
        citrustool_texture::folder::write_png(
            &png,
            &citrustool_texture::pica::Rgba {
                width: 16,
                height: 8,
                pixels: vec![[255, 255, 255, 255]; 16 * 8],
            },
        )
        .unwrap();
        let texture_before = member("0001");
        h.state_mut().texture_panes[0].replace_png(&png);
        settle(&mut h);
        assert_ne!(member("0001"), texture_before, "the texture entry changed");
        assert!(beside(&h, "0001", "changed"));
        // Audio: a WAV replaces the stream
        get(&h, "0002").click();
        settle(&mut h);
        let wav = f.dir.path().join("mine.wav");
        let tone = citrustool_audio::testing::tone(4000, 22_050, 500.0, 8000.0);
        std::fs::write(&wav, citrustool_audio::wav::write(22_050, &[tone], None)).unwrap();
        let sound_before = member("0002");
        h.state_mut().audio_panes[0].replace_with(&wav);
        settle(&mut h);
        assert_ne!(member("0002"), sound_before, "the sound entry changed");
        assert!(beside(&h, "0002", "changed"));
        assert!(beside(&h, "7", "changed"));
        // the model entry is still packed, and keeps its tool
        let mut r = std::io::BufReader::new(std::fs::File::open(root.join(GARC)).unwrap());
        let g = citrustool_archive::read_tables(&mut r).unwrap();
        assert!(lz11::is_lz11(
            &citrustool_archive::read_sub(&mut r, &g, 0, 0).unwrap()
        ));
        assert!(beside(&h, "0000", "Model"));
    }

    /// A SARC of a few bytes no tool reads (`a.bin`) and a SARC (`in.sarc`) holding eight such
    /// bytes (`deep.bin`) and a BFLIM (`f.bflim`).
    fn nested_sarc() -> Vec<u8> {
        use citrustool_texture::pica::Format;
        let flim = citrustool_texture::testing::flim_bytes(5, 20, Format::Rgba4, 4);
        let inner = citrustool_archive::testing::sarc_bytes(
            false,
            0x80,
            &[("deep.bin", b"ABCDEFGH"), ("f.bflim", &flim)],
        );
        citrustool_archive::testing::sarc_bytes(
            false,
            0x80,
            &[("a.bin", b"abcd"), ("in.sarc", &inner)],
        )
    }

    /// Unfolds the archive `7` and its member `in.sarc`.
    fn unfold_nested(h: &mut H) {
        press(h, "7", egui::Key::ArrowRight);
        settle(h);
        h.get_by_label("Unfold in.sarc").click();
        h.run();
        h.run();
    }

    /// An OBT holding an LZ11-packed image, beside the GARC.
    fn obt_picture() -> Vec<u8> {
        use citrustool_archive::testing::{obt_bytes, obt_lz11};
        let image =
            citrustool_texture::testing::clim_bytes(8, 8, citrustool_texture::pica::Format::Rgba4);
        obt_bytes(&[(0, b"abcd"), (1, &obt_lz11(&image))])
    }

    /// A BG4 of a text, a BLZ-packed text and a member whose name hash differs from its name's.
    fn bg4_with_a_hash_note() -> Vec<u8> {
        use citrustool_archive::testing::{bg4_bytes, blz_bytes};
        let mut msbt = b"MsgStdBn".to_vec();
        msbt.extend(b"some text, some more text ".repeat(20));
        let mut b = bg4_bytes(
            &[
                ("a.msbt", false, &msbt),
                ("b.msbt", true, &blz_bytes(&msbt)),
                ("c.bin", false, b"cccc"),
            ],
            0,
            &[],
        );
        b[0x10 + 2 * 14 + 8] ^= 1;
        b
    }

    /// [`bg4_with_a_hash_note`] cut to its header, as an index whose data is in another file.
    fn bg4_index() -> Vec<u8> {
        let mut b = bg4_with_a_hash_note();
        b[4..6].copy_from_slice(&0x0004u16.to_le_bytes());
        let h = u32::from_le_bytes(b[8..12].try_into().unwrap()) as usize;
        b.truncate(h);
        b
    }

    /// The fixture with an OBT, a BG4, a BG4 index and a CX LH model beside the GARC.
    fn new_containers() -> Fixture {
        let model = citrustool_archive::lh::compress(&citrustool_model::testing::cgfx_model());
        fixture_with(
            &sample_garc(),
            &[
                ("pic.obt", obt_picture()),
                ("msg.dat", bg4_with_a_hash_note()),
                ("idx.dat", bg4_index()),
                ("m.cx", model),
            ],
        )
    }

    #[test]
    fn obt_member_image_opens_in_texture() {
        for light in [false, true] {
            let f = new_containers();
            let mut h = files(state_at(&f, "project/"));
            if light {
                to_light(&mut h);
            }
            settle(&mut h);
            assert!(beside(&h, "pic.obt", "Archive"), "the OBT's tag");
            press(&mut h, "pic.obt", egui::Key::ArrowRight);
            settle(&mut h);
            get(&h, "0");
            let address = "0000/romfs/pic.obt::1".to_string();
            let view = h.state().files.as_ref().unwrap();
            assert!(
                view.texture_files.contains(&address),
                "{:?}",
                view.texture_files
            );
            press(&mut h, "1", egui::Key::Enter);
            settle(&mut h);
            let open = h.state().open.clone().unwrap();
            let (view, _) = super::super::single::mode_at(h.state(), &open.project, &address);
            assert_eq!(view, citrustool::front::path::View::Texture);
            assert!(h.state().hex.is_none(), "not the hex editor");
            let failed = h
                .state()
                .texture_panes
                .iter()
                .any(|t| t.load_error.is_some());
            assert!(!failed, "Texture reads it");
            if light {
                assert_reads_in_light(&h, &["pic.obt", "1"]);
            }
        }
    }

    #[test]
    fn cx_cgfx_opens_in_model() {
        for light in [false, true] {
            let f = new_containers();
            let mut h = files(state_at(&f, "project/"));
            if light {
                to_light(&mut h);
            }
            settle(&mut h);
            assert!(beside(&h, "m.cx", "Model"), "tagged by what it holds");
            press(&mut h, "m.cx", egui::Key::Enter);
            settle(&mut h);
            let path = "0000/romfs/m.cx";
            let model = h.state().model_panes.first().and_then(|m| m.open.as_ref());
            assert_eq!(model.map(|o| o.path.as_str()), Some(path));
            assert!(h.state().hex.is_none(), "not the hex editor");
            h.get_by_label("Save for Blender (glTF)");
            if light {
                assert_reads_in_light(&h, &["m.cx"]);
            }
        }
    }

    #[test]
    fn a_bg4_says_its_hash_note_and_an_index_opens_in_hex() {
        for light in [false, true] {
            let f = new_containers();
            let mut h = files(state_at(&f, "project/"));
            if light {
                to_light(&mut h);
            }
            settle(&mut h);
            get(&h, "msg.dat").click();
            settle(&mut h);
            h.get_by_label_contains("1 member's name hash differs from the hash of its name");
            press(&mut h, "msg.dat", egui::Key::ArrowRight);
            settle(&mut h);
            // its packed text opens in Text
            let view = h.state().files.as_ref().unwrap();
            assert!(
                view.text_members.contains_key("0000/romfs/msg.dat::b.msbt"),
                "{:?}",
                view.text_members
            );
            get(&h, "idx.dat").click();
            settle(&mut h);
            assert!(h.state().hex.is_some(), "an index opens in hex");
            h.get_by_label("A BG4 index: its members' data is in another file; it opens in hex.");
            if light {
                assert_reads_in_light(&h, &["msg.dat", "idx.dat"]);
            }
        }
    }

    #[test]
    fn sarc_opens_like_a_folder() {
        for light in [false, true] {
            let f = garc_fixture(&nested_sarc());
            let mut h = files(state_at(&f, "project/"));
            if light {
                to_light(&mut h);
            }
            assert!(beside(&h, "7", "Archive"), "the SARC's tag");
            assert!(row(&h, "a.bin").is_none(), "folded");
            h.get_by_label("Unfold 7");
            press(&mut h, "7", egui::Key::ArrowRight);
            settle(&mut h);
            get(&h, "a.bin");
            get(&h, "in.sarc");
            assert!(beside(&h, "in.sarc", "Archive"), "the inner SARC's tag");
            // the SARC inside unfolds too, its members further in
            assert!(row(&h, "deep.bin").is_none());
            h.get_by_label("Unfold in.sarc").click();
            h.run();
            h.run();
            let inner = get(&h, "in.sarc").rect();
            let deep = get(&h, "deep.bin").rect();
            assert!(deep.top() > inner.bottom() - 1.0 && deep.left() > inner.left());
            // Left from a member goes to its container, and Left there folds it
            press(&mut h, "deep.bin", egui::Key::ArrowLeft);
            assert!(get(&h, "in.sarc").accesskit_node().is_focused());
            h.key_press(egui::Key::ArrowLeft);
            h.run();
            h.run();
            assert!(row(&h, "deep.bin").is_none(), "Left folds it again");
            if light {
                assert_reads_in_light(&h, &["7", "a.bin", "Archive"]);
            }
        }
    }

    /// A parameter table shows as CSV in the text view, a GF texture (here in a GF model pack) in
    /// Texture.
    #[test]
    fn a_table_and_a_gf_texture_in_an_archive_open_in_their_tools() {
        use citrustool_archive::testing::{gf_model_bytes, sarc_bytes};
        use citrustool_texture::pica::Format;
        let one = 1i32.to_le_bytes().to_vec();
        let table = citrustool_text::testing::table_bytes(0, &["Mario"], &["Speed"], &[one]);
        let tree = citrustool_text::testing::byml_bytes("Id: 7\n");
        let cup = citrustool_texture::testing::gftex_bytes("cup.tga", 16, 8, Format::Rgba8, 1);
        let pack = gf_model_bytes([&[("m", &[7; 9])], &[("cup", &cup)], &[], &[], &[]]);
        let sarc = sarc_bytes(
            false,
            0x80,
            &[("p.bin", &pack), ("t.bin", &table), ("y.bin", &tree)],
        );
        let f = garc_fixture(&sarc);
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        press(&mut h, "t.bin", egui::Key::Enter);
        settle(&mut h);
        let view = h.state().files.as_ref().unwrap();
        assert!(
            view.plain_files.contains(&at("t.bin")),
            "{:?}",
            view.plain_files
        );
        h.get_by_label_contains("Table as CSV");
        press(&mut h, "y.bin", egui::Key::Enter);
        settle(&mut h);
        h.get_by_label_contains("Parameters as YAML");
        let view = h.state().files.as_ref().unwrap();
        assert!(
            view.texture_files.contains(&at("p.bin::textures/cup")),
            "{:?}",
            view.texture_files
        );
    }

    /// A table saved, undone in the changes and saved again: the list follows each step, and the
    /// undone cells do not come back.
    #[test]
    fn a_saved_table_is_a_change_and_its_undo_reaches_the_pane() {
        use citrustool_archive::testing::sarc_bytes;
        let cells = [1i32.to_le_bytes().to_vec(), 2i32.to_le_bytes().to_vec()];
        let names = ["Speed", "Weight"];
        let table = citrustool_text::testing::table_bytes(0, &["Mario"], &names, &cells);
        let sarc = sarc_bytes(false, 0x80, &[("t.bin", &table)]);
        let f = garc_fixture(&sarc);
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        press(&mut h, "t.bin", egui::Key::Enter);
        settle(&mut h);
        let changed = |h: &H| h.state().files.as_ref().unwrap().changed;
        let text = |h: &H| {
            let pane = &h.state().texts[0];
            pane.plain.as_ref().map(|p| p.text.clone())
        };
        let edit = |h: &mut H, from: &str, to: &str| {
            let pane = &mut h.state_mut().texts[0];
            let open = pane.plain.as_mut().unwrap();
            assert!(open.text.contains(from), "{}", open.text);
            open.text = open.text.replace(from, to);
            pane.save_plain();
            settle(h);
        };
        assert_eq!(changed(&h), 0);
        edit(&mut h, "Mario,1,2", "Mario,5,2");
        assert_eq!(changed(&h), 1);
        let archive = citrustool_archive::address::top(&at("t.bin")).to_string();
        assert!(
            h.state()
                .files
                .as_ref()
                .unwrap()
                .undoable
                .contains(&archive)
        );
        h.state_mut().ask_undo(&archive);
        h.state_mut().confirm_undo();
        settle(&mut h);
        assert_eq!(changed(&h), 0);
        assert!(text(&h).unwrap().contains("Mario,1,2"), "{:?}", text(&h));
        edit(&mut h, "Mario,1,2", "Mario,1,3");
        assert_eq!(changed(&h), 1);
        h.state_mut().texts[0].restore_plain();
        settle(&mut h);
        assert_eq!(changed(&h), 0);
    }

    /// The question before an undo names the edits in the same archive that are not saved.
    #[test]
    fn undo_names_the_unsaved_edits_it_takes_along() {
        use citrustool_archive::testing::sarc_bytes;
        let cells = [1i32.to_le_bytes().to_vec(), 2i32.to_le_bytes().to_vec()];
        let names = ["Speed", "Weight"];
        let table = citrustool_text::testing::table_bytes(0, &["Mario"], &names, &cells);
        let sarc = sarc_bytes(false, 0x80, &[("t.bin", &table), ("u.bin", &table)]);
        let f = garc_fixture(&sarc);
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        let edit = |h: &mut H, name: &str, save: bool| {
            press(h, name, egui::Key::Enter);
            settle(h);
            let pane = &mut h.state_mut().texts[0];
            let open = pane.plain.as_mut().unwrap();
            open.text = open.text.replace("Mario,1,2", "Mario,5,2");
            if save {
                pane.save_plain();
            }
            settle(h);
        };
        edit(&mut h, "t.bin", true);
        let archive = citrustool_archive::address::top(&at("t.bin")).to_string();
        h.state_mut().ask_undo(&archive);
        let text = h.state_mut().confirm.take().unwrap().text;
        assert!(!text.contains("not saved"), "{text}");
        edit(&mut h, "u.bin", false);
        h.state_mut().ask_undo(&archive);
        let text = h.state().confirm.as_ref().unwrap().text.clone();
        let says = format!("Edits not saved are lost too: {}.", at("u.bin"));
        assert!(text.ends_with(&says), "{text}");
    }

    /// One message saved and brought back: the changes follow both.
    #[test]
    fn a_restored_message_leaves_the_changes() {
        const TALK: &str = "0000/romfs/talk.msbt";
        let garc = citrustool_archive::testing::garc_bytes(0x0400, 4, &[vec![(0, vec![1; 9], 0)]]);
        let talk = citrustool_text::testing::msbt_bytes(&[("a", "Hello"), ("b", "Bye")]);
        let f = fixture_with(&garc, &[("talk.msbt", talk)]);
        let mut h = harness_sized(state_at(&f, "project/"), 0.25, egui::vec2(1440.0, 900.0));
        h.state_mut().open_files(Some(TALK.into()));
        settle(&mut h);
        let changed = |h: &H| h.state().files.as_ref().unwrap().changed;
        assert_eq!(changed(&h), 0);
        let pane = &mut h.state_mut().texts[0];
        pane.open
            .as_mut()
            .unwrap()
            .set_draft((0, 0), "Hello there".into());
        assert!(pane.save());
        settle(&mut h);
        assert_eq!(changed(&h), 1);
        let pane = &mut h.state_mut().texts[0];
        let open = pane.open.as_mut().unwrap();
        (open.part, open.index) = (0, 0);
        pane.restore_message();
        settle(&mut h);
        assert_eq!(changed(&h), 0);
    }

    /// A text file broken by other bytes and undone is read again.
    #[test]
    fn a_text_that_could_not_be_read_opens_after_its_undo() {
        const PLAIN: &str = "0000/romfs/notes.txt";
        let garc = citrustool_archive::testing::garc_bytes(0x0400, 4, &[vec![(0, vec![1; 9], 0)]]);
        let f = fixture_with(&garc, &[("notes.txt", b"name = one\n".to_vec())]);
        let project = f.dir.path().join("project");
        citrustool::front::hex::save(&project, PLAIN, 0, &[0xFF, 0xFF, 0xFF]).unwrap();
        let mut h = harness_sized(state_at(&f, "project/"), 0.25, egui::vec2(1440.0, 900.0));
        h.state_mut().open_files(Some(PLAIN.into()));
        settle(&mut h);
        assert!(h.state().texts[0].plain_error.is_some());
        h.state_mut().ask_undo(PLAIN);
        h.state_mut().confirm_undo();
        settle(&mut h);
        let open = h.state().texts[0].plain.as_ref();
        assert_eq!(open.map(|p| p.text.as_str()), Some("name = one\n"));
    }

    #[test]
    fn bflim_in_sarc_opens_in_texture() {
        let f = garc_fixture(&nested_sarc());
        let mut h = files(state_at(&f, "project/"));
        unfold_nested(&mut h);
        // Enter opens the member in its tool
        press(&mut h, "f.bflim", egui::Key::Enter);
        settle(&mut h);
        let address = at("in.sarc::f.bflim");
        let selected = h.state().files.as_ref().unwrap().selected.clone();
        assert_eq!(selected.as_deref(), Some(address.as_str()));
        let open = h.state().open.clone().unwrap();
        let (view, _) = super::super::single::mode_at(h.state(), &open.project, &address);
        assert_eq!(view, citrustool::front::path::View::Texture);
        assert!(h.state().hex.is_none(), "not the hex editor");
        let failed = h
            .state()
            .texture_panes
            .iter()
            .any(|t| t.load_error.is_some());
        assert!(!failed, "Texture reads it");
    }

    /// The archive file `7` is a NARC holding a Camelot 0x60 BCH (with a model, a texture and
    /// animations), as Mario Golf and Mario Tennis store theirs, and a BCH of one texture.
    fn bch_narc() -> Vec<u8> {
        let mut textures = citrustool_h3d::testing::model_scene();
        textures.models.clear();
        textures.luts.clear();
        let texture = citrustool_h3d::testing::scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &textures);
        let cam = citrustool_archive::camelot::compress(&citrustool_h3d::testing::bch_animated())
            .unwrap();
        // only lookup tables: nothing a tool shows
        let mut tables = citrustool_h3d::testing::model_scene();
        tables.models.clear();
        let tables = citrustool_h3d::testing::scene(0x22, 15, &[], &tables);
        // only skeletal, material and visibility animations: for the models to use
        let mut moves = citrustool_h3d::testing::animated_scene();
        moves.models.clear();
        moves.luts.clear();
        moves.animations.retain(|a| a.slot <= 10);
        let moves = citrustool_h3d::testing::scene(0x22, 15, &[], &moves);
        citrustool_archive::testing::narc_bytes(
            false,
            true,
            4,
            &[
                ("m.bch", &cam),
                ("t.bch", &texture),
                ("l.bch", &tables),
                ("a.bch", &moves),
            ],
        )
    }

    /// A BCH of lookup tables alone, as a loose file.
    fn loose_tables() -> Vec<u8> {
        let mut tables = citrustool_h3d::testing::model_scene();
        tables.models.clear();
        citrustool_h3d::testing::scene(0x22, 15, &[], &tables)
    }

    #[test]
    fn bch_without_a_model_goes_by_what_it_holds() {
        for light in [false, true] {
            let f = fixture_with(&bch_narc(), &[("lut.bch", loose_tables())]);
            let mut h = files(state_at(&f, "project/"));
            if light {
                to_light(&mut h);
            } else {
                to_dark(&mut h);
            }
            press(&mut h, "7", egui::Key::ArrowRight);
            settle(&mut h);
            assert!(beside(&h, "a.bch", "Animation"), "tagged by what it holds");
            // animations alone: in Model, for the models to use
            press(&mut h, "a.bch", egui::Key::Enter);
            settle(&mut h);
            let open = h.state().open.clone().unwrap();
            let (view, _) = super::super::single::mode_at(h.state(), &open.project, &at("a.bch"));
            assert_eq!(view, citrustool::front::path::View::Model);
            assert!(h.state().hex.is_none(), "not the hex editor");
            let failed = h
                .state()
                .model_panes
                .iter()
                .find_map(|m| m.load_error.clone());
            assert_eq!(failed, None, "Model reads it");
            // lookup tables alone: no tool shows them, so the bytes
            press(&mut h, "l.bch", egui::Key::Enter);
            settle(&mut h);
            let (view, _) = super::super::single::mode_at(h.state(), &open.project, &at("l.bch"));
            assert_eq!(view, citrustool::front::path::View::Bytes);
            // and so does a loose one: no tool lists it either
            let (view, _) =
                super::super::single::mode_at(h.state(), &open.project, "0000/romfs/lut.bch");
            assert_eq!(view, citrustool::front::path::View::Bytes, "a loose one");
            if light {
                assert_reads_in_light(&h, &["a.bch", "l.bch"]);
            } else {
                assert_reads_in_dark(&h, &["a.bch", "l.bch"]);
            }
        }
    }

    #[test]
    fn the_dark_check_refuses_a_light_view() {
        let f = garc_fixture(&bch_narc());
        let mut h = files(state_at(&f, "project/"));
        to_dark(&mut h);
        assert_reads_in_dark(&h, &["7"]);
        to_light(&mut h);
        let light = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            assert_reads_in_dark(&h, &["7"]);
        }));
        assert!(light.is_err(), "a light view passed the dark check");
    }

    #[test]
    fn camelot_bch_opens_in_model() {
        for light in [false, true] {
            let f = garc_fixture(&bch_narc());
            let mut h = files(state_at(&f, "project/"));
            if light {
                to_light(&mut h);
            } else {
                to_dark(&mut h);
            }
            press(&mut h, "7", egui::Key::ArrowRight);
            settle(&mut h);
            assert!(beside(&h, "m.bch", "Model"), "tagged by what it holds");
            press(&mut h, "m.bch", egui::Key::Enter);
            settle(&mut h);
            let address = at("m.bch");
            let model = h.state().model_panes.first().and_then(|m| m.open.as_ref());
            assert_eq!(model.map(|o| o.path.as_str()), Some(address.as_str()));
            assert!(h.state().hex.is_none(), "not the hex editor");
            let read = h.state().model_panes.iter().any(|m| {
                m.open
                    .as_ref()
                    .is_some_and(|o| o.path == address && !o.models.is_empty())
            });
            assert!(read, "Model reads it");
            h.get_by_label("Save for Blender (glTF)");
            let open = h.state().open.clone().unwrap();
            let (view, tool) = super::super::single::mode_at(h.state(), &open.project, &address);
            assert_eq!(view, citrustool::front::path::View::Model);
            assert_eq!(tool, Some(citrustool::front::path::View::Model));
            if light {
                assert_reads_in_light(&h, &["m.bch"]);
            } else {
                assert_reads_in_dark(&h, &["m.bch"]);
            }
        }
    }

    #[test]
    fn bch_texture_opens_in_texture() {
        for light in [false, true] {
            let f = garc_fixture(&bch_narc());
            let mut h = files(state_at(&f, "project/"));
            if light {
                to_light(&mut h);
            } else {
                to_dark(&mut h);
            }
            press(&mut h, "7", egui::Key::ArrowRight);
            settle(&mut h);
            assert!(beside(&h, "t.bch", "Texture"), "tagged by what it holds");
            press(&mut h, "t.bch", egui::Key::Enter);
            settle(&mut h);
            let address = at("t.bch");
            let open = h.state().open.clone().unwrap();
            let (view, _) = super::super::single::mode_at(h.state(), &open.project, &address);
            assert_eq!(view, citrustool::front::path::View::Texture);
            assert!(h.state().hex.is_none(), "not the hex editor");
            let failed = h
                .state()
                .texture_panes
                .iter()
                .any(|t| t.load_error.is_some());
            assert!(!failed, "Texture reads it");
            assert!(
                h.query_by_label("Model cannot read this BCH yet; it opens in hex.")
                    .is_none(),
                "no hex note"
            );
            if light {
                assert_reads_in_light(&h, &["t.bch"]);
            } else {
                assert_reads_in_dark(&h, &["t.bch"]);
            }
        }
    }

    #[test]
    fn bch_texture_replaces_in_texture() {
        for light in [false, true] {
            let f = garc_fixture(&bch_narc());
            let garc = f.dir.path().join("project").join(GARC);
            let before = std::fs::read(&garc).unwrap();
            let mut h = files(state_at(&f, "project/"));
            if light {
                to_light(&mut h);
            } else {
                to_dark(&mut h);
            }
            press(&mut h, "7", egui::Key::ArrowRight);
            settle(&mut h);
            press(&mut h, "t.bch", egui::Key::Enter);
            settle(&mut h);
            let png = f.dir.path().join("green.png");
            let image = citrustool_texture::pica::Rgba {
                width: 8,
                height: 8,
                pixels: vec![[0, 255, 0, 255]; 64],
            };
            citrustool_texture::folder::write_png(&png, &image).unwrap();
            let pane = h
                .state_mut()
                .texture_panes
                .iter_mut()
                .find(|t| t.open.is_some())
                .expect("the texture is open");
            pane.replace_png(&png);
            settle(&mut h);
            assert!(
                h.query_by_label_contains("Not replaced").is_none(),
                "no refusal"
            );
            h.get_by_label_contains("Replaced tex");
            assert_ne!(std::fs::read(&garc).unwrap(), before, "written");
            let pane = h.state().texture_panes.iter().find(|t| t.open.is_some());
            let shown = &pane.unwrap().open.as_ref().unwrap().images[0].1;
            assert_eq!(shown.get(0, 0), [0, 255, 0, 255]);
            if light {
                assert_reads_in_light(&h, &["t.bch"]);
            } else {
                assert_reads_in_dark(&h, &["t.bch"]);
            }
            h.get_by_label("Restore original").click();
            settle(&mut h);
            assert_eq!(std::fs::read(&garc).unwrap(), before, "restored");
        }
    }

    #[test]
    fn a_cgfx_member_shows_its_new_pixels_after_replace() {
        use citrustool_texture::pica::{Format, Rgba};
        let tex = citrustool_h3d::testing::bch(0x22, &[("tex", 8, 8, 0, 1)]);
        let wood =
            citrustool_texture::testing::cgfx_bytes(&[("wood", 8, 8, Format::Rgba8, 1)], &[]);
        let narc = citrustool_archive::testing::narc_bytes(
            false,
            true,
            4,
            &[("t.bch", &tex), ("w.bcres", &wood)],
        );
        let f = garc_fixture(&narc);
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        press(&mut h, "t.bch", egui::Key::Enter);
        settle(&mut h);
        let png = f.dir.path().join("red.png");
        let red = Rgba {
            width: 8,
            height: 8,
            pixels: vec![[255, 0, 0, 255]; 64],
        };
        citrustool_texture::folder::write_png(&png, &red).unwrap();
        let member = at("w.bcres");
        let pane = h
            .state_mut()
            .texture_panes
            .iter_mut()
            .find(|t| t.open.is_some())
            .expect("a texture pane");
        pane.choose(&member);
        assert_eq!(pane.open.as_ref().unwrap().path, member);
        pane.replace_png(&png);
        let open = pane.open.as_ref().unwrap();
        assert!(open.stamp.is_some(), "a member's stamp is its file's");
        assert_eq!(
            open.images[0].1.get(0, 0),
            [255, 0, 0, 255],
            "the CGFX member reloads"
        );
    }

    /// The archive file `7` is a GARC whose one entry is [`nested_sarc`].
    fn garc_of_nested() -> Vec<u8> {
        garc_bytes(0x0400, 4, &[one(nested_sarc())])
    }

    /// Whether the model pane has the model at `path` open, its model read.
    fn model_open_at(h: &H, path: &str) -> bool {
        h.state().model_panes.iter().any(|m| {
            m.open.as_ref().is_some_and(|o| {
                o.path == path && o.models.first().is_some_and(|m| m.name == "thing")
            })
        })
    }

    #[test]
    fn camelot_cgfx_opens_in_model() {
        use citrustool_archive::camelot;
        let cam = camelot::compress(&citrustool_model::testing::cgfx_model()).unwrap();
        let narc = citrustool_archive::testing::narc_bytes(
            false,
            true,
            4,
            &[("m.bcres", &cam), ("b.bin", b"other")],
        );
        for light in [false, true] {
            let f = fixture_with(&narc, &[("arc/c.cam", cam.clone())]);
            let mut h = files(state_at(&f, "project/"));
            if light {
                to_light(&mut h);
            }
            // a loose Camelot file
            assert!(beside(&h, "c.cam", "Model"), "its tag");
            get(&h, "c.cam").click();
            settle(&mut h);
            assert!(
                model_open_at(&h, "0000/romfs/arc/c.cam"),
                "the loose file opens"
            );
            // a NARC's Camelot member, as the loose file
            press(&mut h, "7", egui::Key::ArrowRight);
            settle(&mut h);
            assert!(beside(&h, "m.bcres", "Model"), "the member's tag");
            get(&h, "m.bcres").click();
            settle(&mut h);
            assert!(model_open_at(&h, &at("m.bcres")), "the member opens");
        }
    }

    #[test]
    fn a_hashed_farc_unfolds_with_names_and_hashes() {
        use citrustool_archive::farc::{farc_hash, utf16le};
        let farc = citrustool_archive::testing::farc_bytes(
            5,
            true,
            &[("x.bcres", b"model one"), ("y.bin", b"blob")],
        );
        let (x, y) = (farc_hash(&utf16le("x.bcres")), farc_hash(&utf16le("y.bin")));
        let (nx, ny) = if x < y { (0, 1) } else { (1, 0) };
        for light in [false, true] {
            // the project holds a file of the one name
            let f = fixture_with(&farc, &[("arc/x.bcres", b"loose".to_vec())]);
            let mut h = files(state_at(&f, "project/"));
            if light {
                to_light(&mut h);
            }
            press(&mut h, "7", egui::Key::ArrowRight);
            settle(&mut h);
            get(&h, &format!("{nx} x.bcres {x:08x}"));
            get(&h, &format!("{ny} {y:08x}"));
        }
    }

    #[test]
    fn rzpk_member_model_two_levels_marks_parents() {
        use citrustool_archive::testing::{darc_bytes, rzpk_bytes};
        let darc = darc_bytes(&[
            ("m.bcres", citrustool_model::testing::cgfx_model()),
            ("a.bin", b"other".to_vec()),
        ]);
        let rzpk = rzpk_bytes(true, (7, 9), &[("in.darc", &darc), ("b.bin", b"sibling")]);
        for light in [false, true] {
            let f = garc_fixture(&rzpk);
            let root = f.dir.path().join("project");
            let mut h = files(state_at(&f, "project/"));
            if light {
                to_light(&mut h);
            }
            assert!(beside(&h, "7", "Archive"), "the RZPK's tag");
            get(&h, "7").click();
            settle(&mut h);
            // the RZPK's note, as an info card
            assert!(
                h.query_all_by_label_contains(citrustool_archive::rzpk::NOTE)
                    .next()
                    .is_some(),
                "the note"
            );
            press(&mut h, "7", egui::Key::ArrowRight);
            settle(&mut h);
            press(&mut h, "in.darc", egui::Key::ArrowRight);
            settle(&mut h);
            get(&h, "m.bcres").click();
            settle(&mut h);
            let member = at("in.darc::m.bcres");
            assert!(model_open_at(&h, &member));
            {
                let pane = h
                    .state_mut()
                    .model_panes
                    .iter_mut()
                    .find(|m| m.open.is_some())
                    .unwrap();
                use citrustool_model::patch::{ColorEdit, ColorSlot};
                pane.change(|e| {
                    e.colors.push(ColorEdit {
                        material: "skin_material".into(),
                        slot: ColorSlot::Diffuse,
                        rgba: [1.0, 0.0, 0.0, 1.0],
                    })
                });
                pane.save_edits(false);
            }
            settle(&mut h);
            let before = citrustool_model::testing::cgfx_model();
            assert_ne!(
                citrustool_archive::members::read(&root, &member).unwrap(),
                before
            );
            // every level on the way says so, the siblings do not
            for name in ["7", "in.darc", "m.bcres"] {
                assert!(beside(&h, name, "changed"), "{name} is changed");
            }
            assert!(!beside(&h, "a.bin", "changed"));
            assert!(!beside(&h, "b.bin", "changed"));
            // the sibling keeps its bytes
            assert_eq!(
                citrustool_archive::members::read(&root, &at("b.bin")).unwrap(),
                b"sibling"
            );
        }
    }

    #[test]
    fn hex_edit_two_levels_deep_marks_parents() {
        let f = garc_fixture(&garc_of_nested());
        let root = f.dir.path().join("project");
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        h.get_by_label("Unfold 0000").click();
        h.run();
        h.run();
        h.get_by_label("Unfold in.sarc").click();
        h.run();
        h.run();
        get(&h, "deep.bin").click();
        settle(&mut h);
        assert!(!beside(&h, "in.sarc", "changed"));
        write_bytes(&mut h);
        assert_eq!(
            citrustool_archive::members::read(&root, &at("0000::in.sarc::deep.bin")).unwrap(),
            b"ABzzEFGH"
        );
        // every level on the way says so, the others do not
        for name in ["7", "0000", "in.sarc", "deep.bin"] {
            assert!(beside(&h, name, "changed"), "{name} is changed");
        }
        assert!(!beside(&h, "a.bin", "changed"));
        assert!(!beside(&h, "f.bflim", "changed"));
        assert_eq!(h.state().files.as_ref().unwrap().changed, 1);
    }

    #[test]
    fn restore_nested_member() {
        let f = garc_fixture(&nested_sarc());
        let root = f.dir.path().join("project");
        let before = std::fs::read(root.join(GARC)).unwrap();
        let mut h = files(state_at(&f, "project/"));
        unfold_nested(&mut h);
        get(&h, "deep.bin").click();
        settle(&mut h);
        write_bytes(&mut h);
        for name in ["7", "in.sarc", "deep.bin"] {
            assert!(beside(&h, name, "changed"), "{name} is changed");
        }
        h.get_by_label("Restore original").click();
        h.run();
        settle(&mut h);
        assert_eq!(
            std::fs::read(root.join(GARC)).unwrap(),
            before,
            "byte for byte"
        );
        for name in ["7", "in.sarc", "deep.bin"] {
            assert!(!beside(&h, name, "changed"), "{name} is as it was");
        }
        assert!(
            !root
                .join(citrustool_archive::members::ORIGINALS)
                .join(GARC)
                .exists(),
            "no original kept"
        );
        assert_eq!(h.state().files.as_ref().unwrap().changed, 0);
    }

    #[test]
    fn empty_slots_hidden_with_count() {
        let narc = citrustool_archive::testing::narc_bytes(
            false,
            false,
            4,
            &[("a", b"first"), ("b", b""), ("c", b"third")],
        );
        let f = garc_fixture(&narc);
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        get(&h, "0");
        get(&h, "2");
        assert!(row(&h, "1").is_none(), "the empty member is hidden");
        assert!(h.query_by_label("Empty files").is_none(), "no Empty chip");
        let view = h.state().files.as_ref().unwrap();
        let archive = citrustool::front::files::flatten_all(&view.tree)
            .into_iter()
            .find(|(n, _)| n.path == GARC)
            .unwrap()
            .0;
        assert_eq!(archive.kind.as_ref().unwrap().describe(), "NARC, 1 empty");
    }

    #[test]
    fn archives_action_takes_narc() {
        for light in [false, true] {
            let narc = citrustool_archive::testing::narc_bytes(
                false,
                false,
                4,
                &[("a", b"first"), ("b", b"second"), ("c", b"third")],
            );
            let f = garc_fixture(&narc);
            let root = f.dir.path().join("project");
            let before = std::fs::read(root.join(GARC)).unwrap();
            let mut state = state_at(&f, "project/");
            state.sync_form();
            state.load_files();
            let mut h = harness_sized(state, 0.25, egui::vec2(1440.0, 900.0));
            settle(&mut h);
            if light {
                to_light(&mut h);
            }
            // step 2's Archives counts it
            assert_eq!(*h.state().files_here().unwrap().containers, [GARC]);
            h.get_by_label("Archives (R)").click();
            h.run();
            assert_eq!(h.state().card_archive().as_deref(), Some(GARC));
            let out = tempfile::tempdir().unwrap();
            let folder = out.path().join("members");
            h.state_mut().archive_card.output = folder.display().to_string();
            h.run();
            h.get_by_label("Write files").click();
            settle(&mut h);
            assert!(
                h.query_all_by_label_contains("3 files written to")
                    .next()
                    .is_some()
            );
            std::fs::write(folder.join("1"), b"SECOND").unwrap();
            h.get_by_label("Folder to archive").click();
            h.run();
            h.state_mut().archive_card.folder = folder.display().to_string();
            h.run();
            h.get_by_label("Check").click();
            settle(&mut h);
            assert!(
                h.query_all_by_label_contains("1 member would change")
                    .next()
                    .is_some(),
                "the dry run names the members"
            );
            h.get_by_label("Member 1");
            assert_eq!(std::fs::read(root.join(GARC)).unwrap(), before, "a dry run");
            if light {
                assert_reads_in_light(&h, &["1 member would change", "Apply"]);
            }
            h.get_by_label("Apply").click();
            settle(&mut h);
            assert!(
                h.query_all_by_label_contains("1 member written")
                    .next()
                    .is_some()
            );
            assert_eq!(
                citrustool_archive::members::read(&root, &at("1")).unwrap(),
                b"SECOND"
            );
        }
    }

    /// A container held as a member is the card's when the explorer selects it.
    #[test]
    fn archives_action_takes_a_member_container() {
        let f = garc_fixture(&garc_of_nested());
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        h.get_by_label("Unfold 0000").click();
        h.run();
        h.run();
        get(&h, "in.sarc").click();
        settle(&mut h);
        assert_eq!(
            h.state().card_archive().as_deref(),
            Some(at("0000::in.sarc").as_str())
        );
        get(&h, "a.bin").click();
        settle(&mut h);
        assert_eq!(
            h.state().card_archive().as_deref(),
            Some(at("0000").as_str()),
            "a member's container"
        );
    }

    /// `h` with a hex save of the open member running, held back.
    fn hex_job(h: &mut egui_kittest::Harness<'static, GuiState>) {
        h.state_mut().run_now = false;
        h.state()
            .save_pause
            .store(true, std::sync::atomic::Ordering::SeqCst);
        {
            let open = h.state_mut().hex.as_mut().unwrap();
            open.offset = 2;
            open.input = "7a 7a".into();
        }
        h.run_steps(2);
        h.get_by_label("Write").click();
        for _ in 0..200 {
            h.run_steps(2);
            if h.state().running().is_some() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("no job");
    }

    #[test]
    fn a_running_hex_save_shows_a_progress_bar() {
        use egui::accesskit::Role;
        let f = garc_fixture(&citrustool_archive::yaz0::compress(&nested_sarc()));
        let mut h = files(state_at(&f, "project/"));
        unfold_nested(&mut h);
        get(&h, "deep.bin").click();
        settle(&mut h);
        // the bottom bar's spinner has no value
        let bars = |h: &egui_kittest::Harness<'static, GuiState>| {
            h.query_all_by_role(Role::ProgressIndicator)
                .filter(|n| n.accesskit_node().numeric_value().is_some())
                .count()
        };
        assert_eq!(bars(&h), 0);
        hex_job(&mut h);
        assert_eq!(bars(&h), 1);
        h.state()
            .save_pause
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }

    /// The explorer with an OBT unfolded, a BG4 with its hash note, a BG4 index in hex and a CX LH
    /// model, in every look, to `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with
    /// `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_new_containers() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        for (look, theme, seed, size) in super::super::tests::looks() {
            let f = new_containers();
            let state = state_at(&f, "project/");
            let mut h = super::super::tests::gpu_sized(state, theme, seed, size);
            h.get_by_label("Files (F)").click();
            h.run();
            open_folders(&mut h);
            settle(&mut h);
            let shot = |h: &mut egui_kittest::Harness<'static, GuiState>, png: &str| {
                h.run_steps(6);
                h.render()
                    .unwrap()
                    .save(dir.join(format!("{look}containers-{png}.png")))
                    .unwrap();
            };
            press(&mut h, "pic.obt", egui::Key::ArrowRight);
            settle(&mut h);
            get(&h, "1").click();
            settle(&mut h);
            shot(&mut h, "obt");
            press(&mut h, "pic.obt", egui::Key::ArrowLeft);
            press(&mut h, "msg.dat", egui::Key::ArrowRight);
            settle(&mut h);
            get(&h, "msg.dat").click();
            settle(&mut h);
            shot(&mut h, "bg4");
            press(&mut h, "msg.dat", egui::Key::ArrowLeft);
            get(&h, "idx.dat").click();
            settle(&mut h);
            shot(&mut h, "bg4-index");
            get(&h, "m.cx").click();
            settle(&mut h);
            shot(&mut h, "cx");
        }
    }

    /// The hex editor: an entry, the same while a save runs, and a file with a note, in every
    /// look, to `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_hex_editor() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        for (look, theme, seed, size) in super::super::tests::looks() {
            let f = garc_fixture(&citrustool_archive::yaz0::compress(&nested_sarc()));
            let bch = f.dir.path().join("project/0000/romfs/Model/a.bch");
            std::fs::create_dir_all(bch.parent().unwrap()).unwrap();
            let bytes: Vec<u8> = (0..=255).cycle().take(4096).collect();
            std::fs::write(bch, [b"BCH\0", &bytes[..]].concat()).unwrap();
            let shot = |h: &mut egui_kittest::Harness<'static, GuiState>, png: &str| {
                h.run_steps(6);
                h.render()
                    .unwrap()
                    .save(dir.join(format!("{look}hex-{png}.png")))
                    .unwrap();
            };
            let open = |path: String| {
                let mut state = state_at(&f, "project/");
                state.sync_form();
                state.open_files(Some(path));
                state.tick();
                let mut h = super::super::tests::gpu_sized(state, theme, seed, size);
                h.run_steps(12);
                h
            };
            let mut h = open("0000/romfs/Model/a.bch".into());
            shot(&mut h, "note");
            let f = garc_fixture(&citrustool_archive::yaz0::compress(&nested_sarc()));
            let full = egui::vec2(1280.0, 1400.0);
            let state = state_at(&f, "project/");
            let mut h = super::super::tests::gpu_sized(state, theme, seed, full);
            h.get_by_label("Files (F)").click();
            h.run();
            open_folders(&mut h);
            unfold_nested(&mut h);
            get(&h, "deep.bin").click();
            settle(&mut h);
            h.set_size(size);
            shot(&mut h, "entry");
            h.set_size(full);
            hex_job(&mut h);
            h.set_size(size);
            shot(&mut h, "job");
            h.state()
                .save_pause
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }

    #[test]
    fn tool_saves_wait_while_a_job_rewrites_the_container() {
        let szs = citrustool_archive::yaz0::compress(&nested_sarc());
        let f = garc_fixture(&szs);
        let mut h = files(state_at(&f, "project/"));
        unfold_nested(&mut h);
        get(&h, "deep.bin").click();
        settle(&mut h);
        h.state_mut().run_now = false;
        h.state()
            .save_pause
            .store(true, std::sync::atomic::Ordering::SeqCst);
        {
            let open = h.state_mut().hex.as_mut().unwrap();
            open.offset = 2;
            open.input = "7a 7a".into();
        }
        h.run();
        h.get_by_label("Write").click();
        for _ in 0..200 {
            h.run_steps(2);
            if h.state().running().is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(h.state().running().is_some(), "a job");
        // another member opens in its tool, its writes held back until the job ends
        get(&h, "f.bflim").click();
        h.run_steps(4);
        assert!(
            h.get_by_label("Replace with a PNG")
                .accesskit_node()
                .is_disabled(),
            "no write while the container is rewritten"
        );
        h.state()
            .save_pause
            .store(false, std::sync::atomic::Ordering::SeqCst);
        for _ in 0..400 {
            h.state_mut().tick();
            if h.state().running().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // frames, not `settle`: the pane may keep a spinner going
        for _ in 0..200 {
            h.run_steps(2);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(
            !h.get_by_label("Replace with a PNG")
                .accesskit_node()
                .is_disabled()
        );
    }

    #[test]
    fn yaz0_save_shows_progress_and_cancels() {
        let szs = citrustool_archive::yaz0::compress(&nested_sarc());
        let f = garc_fixture(&szs);
        let root = f.dir.path().join("project");
        let before = std::fs::read(root.join(GARC)).unwrap();
        let mut h = files(state_at(&f, "project/"));
        unfold_nested(&mut h);
        get(&h, "deep.bin").click();
        settle(&mut h);
        // the save runs as a job, held at its first progress until the test lets it go
        h.state_mut().run_now = false;
        h.state()
            .save_pause
            .store(true, std::sync::atomic::Ordering::SeqCst);
        {
            let open = h.state_mut().hex.as_mut().unwrap();
            open.offset = 2;
            open.input = "7a 7a".into();
        }
        h.run();
        h.get_by_label("Write").click();
        for _ in 0..200 {
            h.run_steps(2);
            if h.state().progress().is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // drawn once more: the progress may have come after the last frame
        h.run_steps(2);
        assert!(h.state().running().is_some(), "a job");
        let progress = h.state().progress().expect("its progress");
        assert!(
            h.query_all_by_label_contains(&progress).next().is_some(),
            "shown with the job"
        );
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel")
            .click();
        h.run_steps(2);
        h.state()
            .save_pause
            .store(false, std::sync::atomic::Ordering::SeqCst);
        // the app ticks the job each frame
        for _ in 0..400 {
            h.state_mut().tick();
            if h.state().running().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        settle(&mut h);
        assert_eq!(std::fs::read(root.join(GARC)).unwrap(), before, "untouched");
        assert!(
            !root
                .join(citrustool_archive::members::ORIGINALS)
                .join(GARC)
                .exists(),
            "no original kept"
        );
        assert!(
            h.query_all_by_label_contains("Cancelled: nothing was written")
                .next()
                .is_some(),
            "{:?}",
            h.state().hex.as_ref().map(|o| o.status.clone())
        );
        assert_eq!(h.state().files.as_ref().unwrap().changed, 0);
        // let go, the save writes and the levels say so
        h.get_by_label("Write").click();
        h.run_steps(2);
        for _ in 0..400 {
            h.state_mut().tick();
            if h.state().running().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        h.state_mut().run_now = true;
        settle(&mut h);
        settle(&mut h);
        assert_eq!(
            citrustool_archive::members::read(&root, &at("in.sarc::deep.bin")).unwrap(),
            b"ABzzEFGH"
        );
        assert!(citrustool_archive::yaz0::is_yaz0(
            &std::fs::read(root.join(GARC)).unwrap()
        ));
        for name in ["7", "in.sarc", "deep.bin"] {
            assert!(beside(&h, name, "changed"), "{name} is changed");
        }
    }

    /// Waits for the running job, ticking it as the app does each frame.
    fn finish_job(h: &mut H) {
        for _ in 0..400 {
            h.state_mut().tick();
            if h.state().running().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// A Yaz0 level below the top file (a member packed whole) makes the save a job too.
    #[test]
    fn a_yaz0_member_below_the_top_saves_as_a_job() {
        let inner =
            citrustool_archive::testing::sarc_bytes(false, 0x80, &[("deep.bin", b"ABCDEFGH")]);
        let szs = citrustool_archive::yaz0::compress(&inner);
        let top = citrustool_archive::testing::sarc_bytes(
            false,
            0x80,
            &[("a.bin", b"abcd"), ("in.szs", &szs)],
        );
        let f = garc_fixture(&top);
        let root = f.dir.path().join("project");
        let before = std::fs::read(root.join(GARC)).unwrap();
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        h.get_by_label("Unfold in.szs").click();
        h.run();
        h.run();
        get(&h, "deep.bin").click();
        settle(&mut h);
        h.state_mut().run_now = false;
        h.state()
            .save_pause
            .store(true, std::sync::atomic::Ordering::SeqCst);
        {
            let open = h.state_mut().hex.as_mut().unwrap();
            open.offset = 2;
            open.input = "7a 7a".into();
        }
        h.run();
        h.get_by_label("Write").click();
        h.run_steps(2);
        assert!(h.state().running().is_some(), "a job");
        h.state_mut().cancel();
        h.state()
            .save_pause
            .store(false, std::sync::atomic::Ordering::SeqCst);
        finish_job(&mut h);
        assert_eq!(std::fs::read(root.join(GARC)).unwrap(), before, "untouched");
    }

    /// Layouts in a SARC that keeps no names, as Mario Kart 7 has them: the archive opens as a
    /// layout and shows the one clicked, its images stay texture files of their own.
    #[test]
    fn a_layout_in_a_sarc_opens_its_archive_at_that_layout() {
        use citrustool::front::path::View;
        use citrustool_archive::sarc;
        use citrustool_texture::pica::Format;
        use citrustool_texture::testing as tex;
        let screen = |width: f32| {
            let mut root = tex::TestPane::new("root", tex::TestKind::Null, [width, 20.0]);
            root.children
                .push(tex::TestPane::picture("back", [width, 20.0]));
            let mat = [tex::TestMaterial::with_image("mat", 0)];
            tex::layout_bytes([width, 20.0], &["a.bclim"], &[], &mat, &root)
        };
        let (one_, two) = (screen(40.0), screen(60.0));
        let image = tex::clim_bytes(8, 8, Format::Rgba4);
        let ui = citrustool_archive::testing::sarc_bytes(
            false,
            0x80,
            &[
                ("#a.bclim", &image),
                ("#one.bclyt", &one_),
                ("#two.bclyt", &two),
            ],
        );
        let hash = |n: &str| sarc::hash_segment(sarc::hash(n.as_bytes(), sarc::MULTIPLIER));
        // the rows show the names the project gives the hashes (here a layout names its image,
        // and loose files the layouts), the addresses stay
        let shown = |n: &str| format!("{n} {}", hash(n));
        let f = fixture_with(
            &garc_bytes(0x0400, 4, &[one(b"x".to_vec())]),
            &[
                ("ui.sarc", ui),
                ("one.txt", b"1".to_vec()),
                ("two.txt", b"2".to_vec()),
            ],
        );
        const UI: &str = "0000/romfs/ui.sarc";
        let mut h = files(state_at(&f, "project/"));
        settle(&mut h);
        let view = h.state().files.as_ref().unwrap();
        assert!(view.layout_files.contains(UI), "{:?}", view.layout_files);
        let picture = format!("{UI}::{}", hash("a.bclim"));
        assert!(
            view.texture_files.contains(&picture),
            "{:?}",
            view.texture_files
        );
        press(&mut h, "ui.sarc", egui::Key::ArrowRight);
        settle(&mut h);
        for (name, width) in [("two.bclyt", 60.0), ("one.bclyt", 40.0)] {
            get(&h, &shown(name)).click();
            settle(&mut h);
            h.run();
            let selected = h.state().files.as_ref().unwrap().selected.clone();
            assert_eq!(selected.as_deref(), Some(UI), "{name} opens its archive");
            let at = h.state().open.clone().unwrap();
            let (_, tool) = super::super::single::mode_at(h.state(), &at.project, UI);
            assert_eq!(tool, Some(View::Layout), "{name}");
            let open = h.state().layout_panes[0].open.as_ref().unwrap();
            assert_eq!(open.layouts[open.chosen], hash(name));
            assert_eq!(open.base.width, width, "{name}");
            assert!(open.assets.images.contains_key("a.bclim"), "its image");
        }
        assert!(h.state().hex.is_none());
        // the image is a texture file, as before
        get(&h, &shown("a.bclim")).click();
        settle(&mut h);
        let selected = h.state().files.as_ref().unwrap().selected.clone();
        assert_eq!(selected, Some(picture));
    }

    /// A DARC's own image and layout rows open the DARC in its tool, as its entries.
    #[test]
    fn a_darcs_own_members_open_in_their_tools() {
        use citrustool::front::path::View;
        use citrustool_texture::pica::Format;
        use citrustool_texture::testing as tex;
        let mut root = tex::TestPane::new("root", tex::TestKind::Null, [40.0, 20.0]);
        root.children
            .push(tex::TestPane::picture("back", [40.0, 20.0]));
        let screen = tex::layout_bytes(
            [40.0, 20.0],
            &[],
            &[],
            &[tex::TestMaterial::plain("mat")],
            &root,
        );
        let darc = tex::darc_bytes(&[
            ("blyt/menu.bclyt", screen),
            ("timg/a_first.bclim", tex::clim_bytes(8, 8, Format::Rgba4)),
            ("timg/button.bclim", tex::clim_bytes(16, 8, Format::Rgba4)),
            ("misc/odd.bin", b"ABCDEFGH".to_vec()),
        ]);
        let f = garc_fixture(&darc);
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        for (name, want) in [
            ("timg/button.bclim", View::Texture),
            ("blyt/menu.bclyt", View::Layout),
        ] {
            get(&h, name).click();
            settle(&mut h);
            h.run();
            let selected = h.state().files.as_ref().unwrap().selected.clone();
            assert_eq!(selected.as_deref(), Some(GARC), "{name} opens its DARC");
            let open = h.state().open.clone().unwrap();
            let (_, tool) = super::super::single::mode_at(h.state(), &open.project, GARC);
            assert_eq!(tool, Some(want), "{name}");
            assert!(h.state().hex.is_none(), "{name} is not in the hex editor");
            if want == View::Texture {
                // the image clicked is the one shown
                let images = h.state().texture_panes[0].open.as_ref().unwrap();
                let shown = &images.images[images.selected].0;
                assert_eq!(shown.inner.as_deref(), Some("timg/button.bclim"));
                assert!(h.query_all_by_label_contains("16×8").next().is_some());
                // the layout of the DARC shows again from its own row
                h.state_mut().layout_panes[0]
                    .open
                    .as_mut()
                    .unwrap()
                    .show_images = false;
            }
        }
        // a member no tool knows stays itself, in the hex editor
        get(&h, "misc/odd.bin").click();
        settle(&mut h);
        let selected = h.state().files.as_ref().unwrap().selected.clone();
        assert_eq!(selected, Some(at("misc/odd.bin")));
        assert!(
            h.state()
                .hex
                .as_ref()
                .is_some_and(|o| o.path == at("misc/odd.bin")),
            "in the hex editor"
        );
    }

    /// The card writes a container held as a member to a folder and back.
    #[test]
    fn archives_card_round_trip_on_a_member_container() {
        let f = garc_fixture(&garc_of_nested());
        let root = f.dir.path().join("project");
        let inner = at("0000::in.sarc");
        let mut h = files(state_at(&f, "project/"));
        press(&mut h, "7", egui::Key::ArrowRight);
        settle(&mut h);
        h.get_by_label("Unfold 0000").click();
        h.run();
        h.run();
        get(&h, "in.sarc").click();
        settle(&mut h);
        h.get_by_label("Back to the path").click();
        settle(&mut h);
        h.get_by_label("Archives (R)").click();
        h.run();
        assert_eq!(h.state().card_archive(), Some(inner.clone()));
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("members");
        h.state_mut().archive_card.output = folder.display().to_string();
        h.run();
        h.get_by_label("Write files").click();
        settle(&mut h);
        assert!(
            h.query_all_by_label_contains("2 files written to")
                .next()
                .is_some()
        );
        std::fs::write(folder.join("deep.bin"), b"abcdefgh").unwrap();
        let mut flim = std::fs::read(folder.join("f.bflim")).unwrap();
        flim[0] ^= 1;
        std::fs::write(folder.join("f.bflim"), flim).unwrap();
        h.get_by_label("Folder to archive").click();
        h.run();
        h.state_mut().archive_card.folder = folder.display().to_string();
        h.run();
        h.get_by_label("Check").click();
        settle(&mut h);
        assert!(
            h.query_all_by_label_contains("2 members would change")
                .next()
                .is_some()
        );
        h.get_by_label("Member deep.bin");
        h.get_by_label("Apply").click();
        settle(&mut h);
        assert!(
            h.query_all_by_label_contains("2 members written")
                .next()
                .is_some(),
            "{:?}",
            h.state().status
        );
        assert_eq!(
            citrustool_archive::members::read(&root, &format!("{inner}::deep.bin")).unwrap(),
            b"abcdefgh"
        );
        assert_eq!(h.state().files.as_ref().unwrap().changed, 1);
    }

    /// The texts painted on screen: each as its glyphs are drawn (a cut text ends in `…`), its
    /// drawn rectangle and the clip it is drawn in.
    fn painted_texts(h: &H) -> Vec<(String, egui::Rect, egui::Rect)> {
        use egui::epaint::Shape;
        fn walk(shape: &Shape, clip: egui::Rect, out: &mut Vec<(String, egui::Rect, egui::Rect)>) {
            match shape {
                Shape::Vec(v) => v.iter().for_each(|s| walk(s, clip, out)),
                Shape::Text(t) => {
                    let shown: String = t
                        .galley
                        .rows
                        .iter()
                        .flat_map(|r| r.glyphs.iter().map(|g| g.chr))
                        .collect();
                    out.push((shown, t.galley.rect.translate(t.pos.to_vec2()), clip));
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        for s in &h.output().shapes {
            walk(&s.shape, s.clip_rect, &mut out);
        }
        out
    }

    /// A GARC whose entry holds a SARC three levels deep, the deepest member changed.
    fn three_levels() -> Vec<u8> {
        use citrustool_archive::testing::sarc_bytes;
        let inner = sarc_bytes(false, 0x80, &[("deepest_member_name.bin", b"ABCDEFGH")]);
        let mid = sarc_bytes(false, 0x80, &[("in.sarc", &inner)]);
        let top = sarc_bytes(false, 0x80, &[("a.bin", b"abcd"), ("mid.sarc", &mid)]);
        garc_bytes(0x0400, 4, &[one(top)])
    }

    #[test]
    fn archive_card_dry_run_in_new_style() {
        use super::super::tests::{painted_rects, roles_in};
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let f = garc_fixture(&sample_garc());
            let mut state = state_at(&f, "project/");
            state.theme = theme.into();
            state.sync_form();
            state.load_files();
            let mut h = harness_sized(state, 0.25, egui::vec2(1440.0, 900.0));
            h.ctx.set_theme(theme);
            settle(&mut h);
            h.get_by_label("Archives (R)").click();
            h.run();
            let out = tempfile::tempdir().unwrap();
            let folder = out.path().join("entries");
            h.state_mut().archive_card.output = folder.display().to_string();
            h.run();
            h.get_by_label("Write files").click();
            settle(&mut h);
            let entry = std::fs::read_dir(&folder)
                .unwrap()
                .map(|e| e.unwrap().path())
                .find(|p| p.to_string_lossy().contains("0002"))
                .unwrap();
            std::fs::write(entry, b"ABzzEFGH").unwrap();
            h.get_by_label("Folder to archive").click();
            h.run();
            h.state_mut().archive_card.folder = folder.display().to_string();
            h.run();
            h.get_by_label("Check").click();
            settle(&mut h);
            let r = roles_in(&h.ctx, theme);
            let rect = |name: &str| h.get_by_label(name).rect();
            let filled = |at: egui::Rect, fill: egui::Color32| {
                painted_rects(&h.output().shapes).contains(&(at, fill))
            };
            // the chosen task on the secondary container, the large check, the filled Apply
            assert!(
                filled(rect("Folder to archive"), r.secondary_container),
                "{theme:?}"
            );
            assert_eq!(rect("Check").height(), 56.0);
            assert!(filled(rect("Check"), r.primary));
            assert_eq!(rect("Apply").height(), 40.0);
            assert!(filled(rect("Apply"), r.primary));
            assert_eq!(rect("Browse…").height(), 40.0);
            // the choice of the archive is as high as the fields
            let choice = h
                .get_by_role_and_label(egui::accesskit::Role::ComboBox, "Archive")
                .rect();
            assert_eq!(choice.height(), 40.0);
            // the way back over the card is a kit button
            assert_eq!(rect("Back to the path").height(), 40.0);
            // an outcome's line has nothing under its one line
            let line = h
                .get_all_by_label("1 entry would change, 2 unchanged")
                .map(|n| n.rect())
                .min_by(|a, b| a.top().total_cmp(&b.top()))
                .unwrap();
            let card_top = painted_rects(&h.output().shapes)
                .into_iter()
                .filter(|(c, fill)| {
                    *fill == r.surface_container_highest && c.contains_rect(rect("Entry 0002"))
                })
                .map(|(c, _)| c.top())
                .fold(f32::MAX, f32::min);
            assert!(card_top - line.bottom() <= 20.0, "{line:?} over {card_top}");
            // the changes on a card of their own
            let change = rect("Entry 0002");
            assert!(
                painted_rects(&h.output().shapes)
                    .iter()
                    .any(|(card, fill)| {
                        *fill == r.surface_container_highest && card.contains_rect(change)
                    })
            );
            // asked first, with both answers as kit buttons
            h.state_mut().archive_card.ask_apply = Some(vec!["x/7::0002".into()]);
            h.run();
            let rect = |name: &str| h.get_by_label(name).rect();
            assert_eq!(rect("Apply and discard edits").height(), 40.0);
            assert_eq!(rect("Keep editing").height(), 40.0);
        }
    }

    #[test]
    fn chips_stay_whole_three_levels_deep() {
        for light in [false, true] {
            let f = garc_fixture(&three_levels());
            let root = f.dir.path().join("project");
            citrustool_archive::members::write(
                &root,
                &at("0000::mid.sarc::in.sarc::deepest_member_name.bin"),
                b"ABzzEFGH",
            )
            .unwrap();
            let mut state = state_at(&f, "project/");
            for open in ["0000", "0000::mid.sarc", "0000::mid.sarc::in.sarc"] {
                state.open_packs.insert(at(open));
            }
            let mut h = files(state);
            if light {
                to_light(&mut h);
            }
            settle(&mut h);
            let right = h.get_by_label("Refresh").rect().right();
            let texts = painted_texts(&h);
            let same_line =
                |r: &egui::Rect, row: egui::Rect| (r.center().y - row.center().y).abs() < 4.0;
            for name in ["in.sarc", "deepest_member_name.bin"] {
                let row = get(&h, name).rect();
                // the name may be cut as far as needed: the tree's levels come first
                let (_, name_text, _) = texts
                    .iter()
                    .find(|(t, r, _)| {
                        same_line(r, row)
                            && !t.is_empty()
                            && name.starts_with(t.trim_end_matches('…'))
                    })
                    .unwrap_or_else(|| panic!("{name} is drawn"));
                // its change mark is drawn whole, inside the explorer, right of the name
                let (_, drawn, clip) = texts
                    .iter()
                    .find(|(t, r, _)| t == "changed" && same_line(r, row) && r.left() > row.left())
                    .unwrap_or_else(|| panic!("changed beside {name}"));
                let bar = crate::theme::SCROLL_GUTTER;
                assert!(
                    clip.contains_rect(*drawn) && drawn.right() <= right - bar + 0.5,
                    "changed beside {name} is drawn whole, clear of the scroll bar: {drawn:?} in {clip:?}, explorer to {right}"
                );
                assert!(
                    drawn.left() >= name_text.right(),
                    "changed beside {name} does not cover it"
                );
                // a kind tag drawn is whole too; one given way is still named beside the row
                if let Some((_, tag, clip)) = texts
                    .iter()
                    .find(|(t, r, _)| t == "Archive" && same_line(r, row) && r.left() > row.left())
                {
                    assert!(clip.contains_rect(*tag) && tag.left() >= name_text.right());
                }
            }
            assert!(beside(&h, "in.sarc", "Archive"), "the tag is still named");
            // every member's name lies right of its container's, every triangle right of its
            // container's, the archive's own included
            let chain = [
                "7",
                "0000",
                "mid.sarc",
                "in.sarc",
                "deepest_member_name.bin",
            ];
            for pair in chain.windows(2) {
                let (outer, inner) = (get(&h, pair[0]).rect(), get(&h, pair[1]).rect());
                assert!(
                    inner.left() > outer.left(),
                    "{} {inner:?} right of {} {outer:?}",
                    pair[1],
                    pair[0]
                );
            }
            assert!(get(&h, "a.bin").rect().left() > get(&h, "0000").rect().left());
            let triangle = |name: &str| h.get_by_label(&format!("Fold {name}")).rect();
            for pair in ["7", "0000", "mid.sarc", "in.sarc"].windows(2) {
                let (outer, inner) = (triangle(pair[0]), triangle(pair[1]));
                assert!(
                    inner.left() > outer.left(),
                    "the triangle of {} {inner:?} right of {}'s {outer:?}",
                    pair[1],
                    pair[0]
                );
            }
            // the long name is cut with an ellipsis and named in full on hover
            let deepest = get(&h, "deepest_member_name.bin").rect();
            assert!(
                texts.iter().any(|(t, r, _)| {
                    (r.center().y - deepest.center().y).abs() < 4.0
                        && t.ends_with('…')
                        && "deepest_member_name.bin".starts_with(t.trim_end_matches('…'))
                }),
                "the name is cut"
            );
            get(&h, "deepest_member_name.bin").hover();
            h.run_steps(8);
            assert!(
                painted_texts(&h)
                    .iter()
                    .any(|(t, r, _)| t == "deepest_member_name.bin" && r.right() > right),
                "the whole name on hover"
            );
        }
    }

    /// A save's line stays with the member it wrote: cancelled while the pane shows another
    /// file, that file's pane says nothing of it.
    #[test]
    fn a_cancelled_save_leaves_another_files_pane_alone() {
        let szs = citrustool_archive::yaz0::compress(&nested_sarc());
        let f = garc_fixture(&szs);
        let mut h = files(state_at(&f, "project/"));
        unfold_nested(&mut h);
        get(&h, "deep.bin").click();
        settle(&mut h);
        h.state_mut().run_now = false;
        h.state()
            .save_pause
            .store(true, std::sync::atomic::Ordering::SeqCst);
        {
            let open = h.state_mut().hex.as_mut().unwrap();
            open.offset = 2;
            open.input = "7a 7a".into();
        }
        h.run();
        h.get_by_label("Write").click();
        h.run_steps(2);
        assert!(h.state().running().is_some(), "a job");
        // the pane moves on to another member while the save waits
        get(&h, "a.bin").click();
        h.run_steps(2);
        assert_eq!(
            h.state().hex.as_ref().map(|o| o.path.clone()),
            Some(at("a.bin"))
        );
        h.state_mut().cancel();
        h.state()
            .save_pause
            .store(false, std::sync::atomic::Ordering::SeqCst);
        finish_job(&mut h);
        assert!(
            h.state().hex.as_ref().unwrap().status.is_none(),
            "{:?}",
            h.state().hex.as_ref().unwrap().status
        );
    }

    /// The card's Apply into a Yaz0 SARC packs as a job with progress; Cancel leaves it as it was
    /// and says so.
    #[test]
    fn archives_apply_through_yaz0_shows_progress_and_cancels() {
        let szs = citrustool_archive::yaz0::compress(&nested_sarc());
        let f = garc_fixture(&szs);
        let root = f.dir.path().join("project");
        let before = std::fs::read(root.join(GARC)).unwrap();
        let mut state = state_at(&f, "project/");
        state.sync_form();
        state.load_files();
        let mut h = harness_sized(state, 0.25, egui::vec2(1440.0, 900.0));
        settle(&mut h);
        h.get_by_label("Archives (R)").click();
        h.run();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("members");
        h.state_mut().archive_card.output = folder.display().to_string();
        h.run();
        h.get_by_label("Write files").click();
        settle(&mut h);
        std::fs::write(folder.join("a.bin"), b"ABCD").unwrap();
        h.get_by_label("Folder to archive").click();
        h.run();
        h.state_mut().archive_card.folder = folder.display().to_string();
        h.run();
        h.get_by_label("Check").click();
        settle(&mut h);
        // the write waits at its first progress
        h.state_mut().run_now = false;
        h.state()
            .save_pause
            .store(true, std::sync::atomic::Ordering::SeqCst);
        h.get_by_label("Apply").click();
        for _ in 0..200 {
            h.run_steps(2);
            if h.state().progress().is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        h.run_steps(2);
        let progress = h.state().progress().expect("its progress");
        assert!(progress.ends_with("% packed"), "{progress}");
        assert!(
            h.query_all_by_label_contains(&progress).next().is_some(),
            "shown with the job"
        );
        let bar = h
            .get_by_role_and_label(egui::accesskit::Role::ProgressIndicator, "Progress")
            .accesskit_node()
            .numeric_value()
            .expect("the share done");
        assert!((0.0..=100.0).contains(&bar), "{bar}");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel")
            .click();
        h.run_steps(2);
        h.state()
            .save_pause
            .store(false, std::sync::atomic::Ordering::SeqCst);
        finish_job(&mut h);
        h.run_steps(2);
        assert_eq!(std::fs::read(root.join(GARC)).unwrap(), before, "untouched");
        assert!(
            h.query_all_by_label_contains(
                "Cancelled: nothing was written, the archive is as it was"
            )
            .next()
            .is_some(),
            "said so"
        );
        assert!(
            h.query_all_by_label_contains("Failed").next().is_none(),
            "no failure"
        );
    }

    #[test]
    fn a_small_window_keeps_the_archives_card_in_the_pane() {
        let f = garc_fixture(&sample_garc());
        let size = egui::vec2(640.0, 420.0);
        let state = state_at(&f, "project/");
        let mut h = super::super::tests::harness_sized(state, 0.25, size);
        h.state_mut()
            .choose_action(citrustool::front::actions::QuickAction::Archives);
        h.run_steps(10);
        // the card's main action is as wide as the card
        let action = get(&h, "Write files").rect();
        assert!(action.right() <= 600.0, "{action:?}");
        // the detail line of the header stays clear of the way back
        let back = h.get_by_label("Back to the path").rect();
        let detail = h.get_by_label_contains("Project, Game").rect();
        assert!(!back.expand(4.0).intersects(detail), "{back:?} {detail:?}");
    }

    /// The explorer (a project, a nested SARC, the rail), the file bar on a texture and a text,
    /// the Archives card and small windows, in light and dark for Lime (two of them for Lemon
    /// too), as PNGs into `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_explorer_and_file_frame() {
        use super::super::tests::{fixture, gpu_sized};
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let wide = egui::vec2(1280.0, 800.0);
        for (seed, seed_name) in [(0, "lime"), (2, "lemon")] {
            for (theme, theme_name) in [(egui::Theme::Light, "light"), (egui::Theme::Dark, "dark")]
            {
                let save = |h: &mut H, view: &str| {
                    let name = format!("{seed_name}-{theme_name}-{view}.png");
                    h.render().unwrap().save(dir.join(name)).unwrap();
                };
                let browse = |state: GuiState, size: egui::Vec2| {
                    let mut state = state;
                    state.sync_form();
                    state.load_files();
                    state.tick();
                    state.status = None;
                    state.open_files(None);
                    state.tick();
                    gpu_sized(state, theme, seed, size)
                };
                let open = |h: &mut H, path: &str| {
                    h.state_mut().open_files(Some(path.into()));
                    settle(h);
                    h.state_mut().status = None;
                    h.run_steps(4);
                };
                // a project of several kinds, one file changed
                let f = fixture();
                super::super::text::tests::with_text(&f);
                let image = super::super::texture::tests::MODEL;
                super::super::texture::tests::with_textures(&f);
                let edited = f.dir.path().join("project/0000/romfs/a.txt");
                std::fs::write(edited, b"edited").unwrap();
                let mut h = browse(state_at(&f, "project/"), wide);
                open(&mut h, image);
                save(&mut h, "files-texture");
                if seed == 2 {
                    open(&mut h, "0000/romfs/Script/Talk/NPC_Test.umsbt");
                    save(&mut h, "files-text");
                    continue;
                }
                h.state_mut().open.as_mut().unwrap().folded = true;
                h.run_steps(4);
                save(&mut h, "rail");
                h.state_mut().open.as_mut().unwrap().folded = false;
                open(&mut h, "0000/romfs/Script/Talk/NPC_Test.umsbt");
                save(&mut h, "files-text");
                open(&mut h, "0000/romfs/a.txt");
                save(&mut h, "files-plain");
                let mut h = browse(state_at(&f, "project/"), wide);
                h.run_steps(4);
                save(&mut h, "files-none");
                for (name, size) in [
                    ("default", egui::vec2(1100.0, 700.0)),
                    ("smallest", egui::vec2(640.0, 420.0)),
                ] {
                    let mut h = browse(state_at(&f, "project/"), size);
                    open(&mut h, image);
                    save(&mut h, name);
                }
                // three levels of containers, the deepest member changed
                let f = garc_fixture(&three_levels());
                let root = f.dir.path().join("project");
                citrustool_archive::members::write(
                    &root,
                    &at("0000::mid.sarc::in.sarc::deepest_member_name.bin"),
                    b"ABzzEFGH",
                )
                .unwrap();
                let mut state = state_at(&f, "project/");
                for pack in ["0000", "0000::mid.sarc", "0000::mid.sarc::in.sarc"] {
                    state.open_packs.insert(at(pack));
                }
                let mut h = browse(state, wide);
                settle(&mut h);
                get(&h, "a.bin").click();
                settle(&mut h);
                h.run_steps(4);
                save(&mut h, "nested");
                // a note on its card, and an archive not read whole
                let f = garc_fixture(&garc_bytes(0x0400, 4, &[one(b"BCH\0ABCDEFGH".to_vec())]));
                let mut h = browse(state_at(&f, "project/"), wide);
                open_folders(&mut h);
                press(&mut h, "7", egui::Key::ArrowRight);
                settle(&mut h);
                get(&h, "0000").click();
                settle(&mut h);
                h.state_mut()
                    .files
                    .as_mut()
                    .unwrap()
                    .archive_problems
                    .insert(GARC.into(), "a member cannot be read".into());
                h.run_steps(4);
                save(&mut h, "note");
                // the Archives card: idle, its dry run and the question before an Apply
                let f = garc_fixture(&sample_garc());
                let mut state = state_at(&f, "project/");
                state.sync_form();
                state.load_files();
                let mut h = gpu_sized(state, theme, seed, egui::vec2(1440.0, 900.0));
                settle(&mut h);
                h.get_by_label("Archives (R)").click();
                settle(&mut h);
                h.state_mut().status = None;
                h.run();
                save(&mut h, "archives");
                h.set_size(egui::vec2(640.0, 420.0));
                h.run_steps(6);
                save(&mut h, "archives-smallest");
                h.set_size(wide);
                h.run_steps(6);
                let out = tempfile::tempdir().unwrap();
                let folder = out.path().join("entries");
                h.state_mut().archive_card.output = folder.display().to_string();
                h.run();
                h.get_by_label("Write files").click();
                settle(&mut h);
                save(&mut h, "archives-written");
                let entry = std::fs::read_dir(&folder)
                    .unwrap()
                    .map(|e| e.unwrap().path())
                    .find(|p| p.to_string_lossy().contains("0002"))
                    .unwrap();
                std::fs::write(entry, b"ABzzEFGH").unwrap();
                h.get_by_label("Folder to archive").click();
                h.run();
                h.state_mut().archive_card.folder = folder.display().to_string();
                h.run();
                h.get_by_label("Check").click();
                settle(&mut h);
                save(&mut h, "archives-dry-run");
                h.state_mut().archive_card.ask_apply = Some(vec!["0000/romfs/arc/7::0002".into()]);
                h.run();
                save(&mut h, "archives-ask");
            }
        }
    }

    /// The explorer with a SARC holding a SARC, both unfolded, a member two levels deep changed
    /// and open, at 1440 x 900 in both looks, into `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by
    /// hand with `-- --ignored`).
    #[test]
    #[ignore = "renders a PNG on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_explorer_with_a_nested_sarc() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        for (theme, look, name) in [
            (
                egui::ThemePreference::Dark,
                egui::Theme::Dark,
                "sarc-explorer-dark.png",
            ),
            (
                egui::ThemePreference::Light,
                egui::Theme::Light,
                "sarc-explorer-light.png",
            ),
        ] {
            let f = garc_fixture(&nested_sarc());
            let root = f.dir.path().join("project");
            citrustool_archive::members::write(&root, &at("in.sarc::deep.bin"), b"ABzzEFGH")
                .unwrap();
            let mut state = state_at(&f, "project/");
            state.theme = theme;
            state.open_packs.insert(at("in.sarc"));
            let mut h = Harness::builder()
                .with_size(egui::vec2(1440.0, 900.0))
                .with_step_dt(0.25)
                .wgpu()
                .with_accessibility_check(false)
                .with_context_setup(move |ctx| {
                    crate::theme::install_fonts(ctx, false);
                    crate::theme::install_style(ctx, theme);
                })
                .build_ui_state(
                    |ui, state: &mut GuiState| super::super::draw(ui, state),
                    state,
                );
            h.ctx.set_theme(look);
            h.run_steps(8);
            h.get_by_label("Files (F)").click();
            h.run();
            open_folders(&mut h);
            settle(&mut h);
            get(&h, "deep.bin").click();
            settle(&mut h);
            h.run_steps(4);
            h.render().unwrap().save(dir.join(name)).unwrap();
        }
    }

    /// The explorer with the archive unfolded (a pack open, an entry changed, the model entry
    /// open) at 1440 x 900 in dark, into `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with
    /// `-- --ignored`).
    #[test]
    #[ignore = "renders a PNG on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_explorer_with_an_archive() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        for (theme, look, name) in [
            (
                egui::ThemePreference::Dark,
                egui::Theme::Dark,
                "garc-explorer-dark.png",
            ),
            (
                egui::ThemePreference::Light,
                egui::Theme::Light,
                "garc-explorer-light.png",
            ),
        ] {
            let f = garc_fixture(&sample_garc());
            let root = f.dir.path().join("project");
            citrustool_archive::members::write(&root, &at("0002"), b"ABzzEFGH").unwrap();
            let mut state = state_at(&f, "project/");
            state.theme = theme;
            state.open_packs.insert(at("0001"));
            let mut h = Harness::builder()
                .with_size(egui::vec2(1440.0, 900.0))
                .with_step_dt(0.25)
                .wgpu()
                .with_accessibility_check(false)
                .with_context_setup(move |ctx| {
                    crate::theme::install_fonts(ctx, false);
                    crate::theme::install_style(ctx, theme);
                })
                .build_ui_state(
                    |ui, state: &mut GuiState| super::super::draw(ui, state),
                    state,
                );
            h.ctx.set_theme(look);
            h.run_steps(8);
            h.get_by_label("Files (F)").click();
            h.run();
            open_folders(&mut h);
            settle(&mut h);
            get(&h, "0000").click();
            settle(&mut h);
            h.run_steps(4);
            h.render().unwrap().save(dir.join(name)).unwrap();
        }
    }
}
