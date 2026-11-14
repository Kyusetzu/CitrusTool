//! The middle of the file view: the open file in the tool that shows it, simple or expert, or,
//! with no file chosen, what the project holds.

use eframe::egui::{RichText, Ui};

use super::files::{details, find, is_module, module_export};
use super::{outlined, palette};
use crate::state::{FilesView, GuiState};
use crate::text::TextPane;
use citrustool::front::files::FileNode;
use citrustool::front::kinds::Category;
use citrustool::front::path::View;

/// The open file's view, or the project's counts while no file is chosen.
pub(super) fn view(ui: &mut Ui, state: &mut GuiState) {
    let p = &palette(ui);
    let Some(project) = state.open.as_ref().map(|o| o.project.clone()) else {
        return;
    };
    // the explorer says how far the reading is
    if state.files_here().is_none() {
        return;
    }
    let selected = state.files.as_ref().and_then(|v| v.selected.clone());
    if selected.is_none() {
        nothing_chosen(ui, p, state);
        return;
    }
    let node = selected
        .as_deref()
        .and_then(|path| state.files.as_ref().and_then(|v| find(&v.tree, path)))
        .cloned();
    // the tools' expert flags belong to one file
    if state
        .open
        .as_ref()
        .is_some_and(|o| o.expert_path != selected)
    {
        clear_flags(state);
        if let Some(open) = state.open.as_mut() {
            open.expert_path = selected.clone();
        }
    }
    if let Some(node) = &node {
        let (kind, default) = mode_of(state, &project, node);
        // a pane's "Expert view…" asks for its own tool
        let flagged = flagged(state, &project);
        if flagged.is_some() {
            state.expert_views.insert(kind);
        }
        let tool = flagged.or(default);
        let expert = state.expert_views.contains(&kind) && tool.is_some();
        set_expert(state, expert);
        if let (true, Some(tool)) = (expert, tool) {
            inline(ui, p, state, &project, node, kind, tool);
            return;
        }
    } else {
        set_expert(state, false);
    }
    simple(ui, p, state, &project, node.as_ref());
    if flagged(state, &project).is_some() {
        ui.ctx().request_repaint();
    }
}

/// The open file's simple view: its tool's pane with the sub-tab switches, or for a file no
/// tool opens its details, its bytes and the way to Ghidra.
fn simple(
    ui: &mut Ui,
    p: &crate::theme::Palette,
    state: &mut GuiState,
    project: &std::path::Path,
    node: Option<&FileNode>,
) {
    let project = project.to_path_buf();
    let node = node.cloned();
    let elf_allowed = state.elf_allowed;
    let mut to_ghidra = false;
    let mut module_to = None;
    let is_texture = |path: &str| {
        state
            .files
            .as_ref()
            .is_some_and(|v| v.texture_files.contains(path))
    };
    let is_layout = |path: &str| {
        state
            .files
            .as_ref()
            .is_some_and(|v| v.layout_files.contains(path))
    };
    let is_model = |path: &str| {
        state
            .files
            .as_ref()
            .is_some_and(|v| v.model_files.contains(path))
    };
    let is_audio = |path: &str| {
        state
            .files
            .as_ref()
            .is_some_and(|v| v.audio_files.contains(path))
    };
    let members = node.as_ref().filter(|n| !n.dir).map_or(Vec::new(), |n| {
        let pane = state.texts.iter().find(|t| t.project == project);
        super::text::members_of(pane, &n.path)
    });
    // an archive can hold images and text
    let mut wants_text = false;
    if !members.is_empty()
        && let Some(node) = &node
        && let Some(pane) = state.texts.iter_mut().find(|t| t.project == project)
    {
        if is_layout(&node.path) || is_texture(&node.path) || is_model(&node.path) {
            let tabs = [
                (
                    false,
                    if is_layout(&node.path) {
                        "Layout"
                    } else {
                        "Images"
                    },
                ),
                (true, "Text"),
            ];
            if let Some(choice) = super::segmented(ui, p, &tabs, Some(pane.archive_text)) {
                pane.archive_text = choice;
            }
            wants_text = pane.archive_text;
        } else {
            wants_text = true;
        }
    }
    let shown = match &node {
        Some(node) if wants_text => super::text::archive_pane(ui, p, state, &node.path, &members),
        Some(node)
            if !node.dir
                && node
                    .kind
                    .as_ref()
                    .is_some_and(|k| k.category == Category::Shader) =>
        {
            super::model::shader_pane(ui, p, state, &node.path)
        }
        Some(node)
            if !node.dir
                && is_texture(&node.path)
                && node.path.to_ascii_lowercase().ends_with(".ptcl") =>
        {
            let tabs = [(false, "Images"), (true, "Emitters")];
            if let Some(choice) = super::segmented(ui, p, &tabs, Some(state.emitter_tab)) {
                state.emitter_tab = choice;
            }
            ui.add_space(4.0);
            if state.emitter_tab {
                super::model::emitters_pane(ui, p, state, &node.path)
            } else {
                super::texture::pane(ui, p, state, &node.path)
            }
        }
        Some(node)
            if !node.dir
                && state
                    .files
                    .as_ref()
                    .is_some_and(|v| v.support_files.contains(&node.path))
                && !is_texture(&node.path) =>
        {
            super::model::support_pane(ui, p, state, &node.path)
        }
        Some(node)
            if !node.dir
                && state
                    .files
                    .as_ref()
                    .is_some_and(|v| v.plain_files.contains(&node.path)) =>
        {
            match state.text_pane() {
                Some(pane) => super::flow::plain_pane(ui, p, pane, &node.path),
                None => false,
            }
        }
        Some(node) if !node.dir && node.path.ends_with("/exefs/icon.bin") => {
            super::texture::icon_pane(ui, p, state, &node.path)
        }
        Some(node)
            if !node.dir && node.path.ends_with("/exefs/banner.bin") && is_audio(&node.path) =>
        {
            let tabs = [(false, "Banner"), (true, "Sound")];
            if let Some(choice) = super::segmented(ui, p, &tabs, Some(state.banner_sound)) {
                state.banner_sound = choice;
            }
            ui.add_space(4.0);
            if state.banner_sound {
                super::audio::pane(ui, p, state, &node.path)
            } else {
                super::model::pane(ui, p, state, &node.path)
            }
        }
        Some(node) if !node.dir && is_layout(&node.path) => {
            let also = is_texture(&node.path);
            super::layout::pane(ui, p, state, &node.path, also)
        }
        Some(node) if !node.dir && is_model(&node.path) => {
            // a few model files hold shaders of their own
            let key = (project.clone(), node.path.clone());
            let (shaders, particles) = match state.shader_counts.get(&key) {
                Some(&counts) => counts,
                None => {
                    let bytes = state
                        .model_pane()
                        .and_then(|m| m.models.read(&node.path).ok())
                        .unwrap_or_default();
                    let counts = (
                        citrustool_model::shader::programs(&bytes).len(),
                        citrustool_model::cgfx::particle_names(&bytes).map_or(0, |n| n.len()),
                    );
                    state.shader_counts.insert(key, counts);
                    counts
                }
            };
            if particles > 0 {
                ui.label(
                    RichText::new(format!(
                        "{particles} particle sets and emitters: only their names are read"
                    ))
                    .color(p.on_surface_variant)
                    .small(),
                );
            }
            if shaders > 0 {
                let tabs = [(false, "Model"), (true, "Shader")];
                if let Some(choice) = super::segmented(ui, p, &tabs, Some(state.shader_tab)) {
                    state.shader_tab = choice;
                }
                ui.add_space(4.0);
            }
            if shaders > 0 && state.shader_tab {
                super::model::shader_pane(ui, p, state, &node.path)
            } else {
                super::model::pane(ui, p, state, &node.path)
            }
        }
        Some(node) if !node.dir && is_texture(&node.path) => {
            super::texture::pane(ui, p, state, &node.path)
        }
        Some(node) if !node.dir && is_audio(&node.path) => {
            super::audio::pane(ui, p, state, &node.path)
        }
        Some(node) if !node.dir => super::text::pane(ui, p, state, &node.path),
        _ => false,
    };
    if !shown {
        details(ui, p, &project, node.as_ref());
        // what no tool reads, byte by byte
        if let Some(node) = node
            .as_ref()
            .filter(|n| !n.dir && n.path.contains("/romfs/"))
        {
            super::hex::pane(ui, p, state, &project, &node.path);
        }
        // the game's code; unpacking it here would leave its output in the project
        if elf_allowed
            && node
                .as_ref()
                .is_some_and(|n| n.path.ends_with("/exefs/code.bin"))
            && ui.add(outlined(p, "Code for Ghidra…")).clicked()
        {
            to_ghidra = true;
        }
        // a module goes as it is; nothing about it needs the project built
        if node.as_ref().is_some_and(|n| is_module(&n.path))
            && ui.add(outlined(p, "Module for Ghidra…")).clicked()
            && let Some(target) = rfd::FileDialog::new()
                .add_filter("ELF", &["elf"])
                .set_file_name("module.elf")
                .save_file()
        {
            module_to = node.as_ref().map(|n| (n.path.clone(), target));
        }
    }
    if to_ghidra {
        state.choose_action(citrustool::front::actions::QuickAction::Elf);
    }
    if let Some((path, target)) = module_to {
        state.status = Some(module_export(&project, &path, &target));
    }
}

/// The tool whose pane shows `node`: the same decisions, in the same order, as [`simple`]
/// makes. Of the sub-tabs only the archive's (text or images) changes the tool; the others
/// pick the expert view ([`mode_of`]).
pub(super) fn view_kind(view: &FilesView, node: &FileNode, text: Option<&TextPane>) -> View {
    if node.dir {
        return View::Bytes;
    }
    let path = node.path.as_str();
    let texture = view.texture_files.contains(path);
    let layout = view.layout_files.contains(path);
    let model = view.model_files.contains(path);
    let audio = view.audio_files.contains(path);
    if !super::text::members_of(text, path).is_empty()
        && (!(layout || texture || model) || text.is_some_and(|t| t.archive_text))
    {
        View::Text
    } else if node
        .kind
        .as_ref()
        .is_some_and(|k| k.category == Category::Shader)
    {
        View::Model
    } else if texture && path.to_ascii_lowercase().ends_with(".ptcl") {
        View::Texture
    } else if view.support_files.contains(path) && !texture {
        View::Model
    } else if view.plain_files.contains(path) {
        View::Plain
    } else if path.ends_with("/exefs/icon.bin") {
        View::Texture
    } else if path.ends_with("/exefs/banner.bin") && audio {
        View::Model
    } else if layout {
        View::Layout
    } else if model {
        View::Model
    } else if texture {
        View::Texture
    } else if audio {
        View::Audio
    } else if text.is_some_and(|t| t.entry(path).is_some()) {
        View::Text
    } else if path.ends_with("/exefs/code.bin") || is_module(path) {
        View::Code
    } else {
        View::Bytes
    }
}

/// The file's view and the tool whose expert view shows it, if any: the sub-tab of the simple
/// view picks it (a banner's sound, a layout's or a model's images); shaders, emitters, what
/// models use, the icon and flows have none yet.
pub(super) fn mode_of(
    state: &GuiState,
    project: &std::path::Path,
    node: &FileNode,
) -> (View, Option<View>) {
    let Some(view) = state.files.as_ref() else {
        return (View::Bytes, None);
    };
    let pane = state.texts.iter().find(|t| t.project == project);
    let kind = view_kind(view, node, pane);
    let path = node.path.as_str();
    let lower = path.to_ascii_lowercase();
    let texture = view.texture_files.contains(path);
    let tool = match kind {
        View::Text => {
            let members = super::text::members_of(pane, path);
            let editable = if members.is_empty() {
                !lower.ends_with(".msbf")
                    && !lower.ends_with(".rst")
                    && super::text::editable_text(pane, path)
            } else {
                pane.and_then(|t| t.member.as_ref())
                    .is_some_and(|m| members.contains(m) && super::text::editable_text(pane, m))
            };
            editable.then_some(View::Text)
        }
        View::Layout => {
            let images = state
                .layout_panes
                .iter()
                .find(|t| t.project == project)
                .and_then(|t| t.open.as_ref())
                .is_some_and(|o| o.path == path && o.show_images);
            Some(if texture && images {
                View::Texture
            } else {
                View::Layout
            })
        }
        View::Texture => {
            let icon = path.ends_with("/exefs/icon.bin");
            let emitters = lower.ends_with(".ptcl") && state.emitter_tab;
            (!icon && !emitters).then_some(View::Texture)
        }
        View::Model => {
            let shader = node
                .kind
                .as_ref()
                .is_some_and(|k| k.category == Category::Shader);
            if shader || !view.model_files.contains(path) && !path.ends_with("/exefs/banner.bin") {
                // a shader, or what models use
                None
            } else if path.ends_with("/exefs/banner.bin")
                && view.audio_files.contains(path)
                && state.banner_sound
            {
                Some(View::Audio)
            } else if state.shader_tab
                && state
                    .shader_counts
                    .get(&(project.to_path_buf(), path.to_string()))
                    .is_some_and(|&(shaders, _)| shaders > 0)
            {
                None
            } else {
                let images = state
                    .model_panes
                    .iter()
                    .find(|t| t.project == project)
                    .and_then(|t| t.open.as_ref())
                    .is_some_and(|o| o.path == path && o.show_textures);
                Some(if texture && images {
                    View::Texture
                } else {
                    View::Model
                })
            }
        }
        View::Audio => Some(View::Audio),
        View::Plain | View::Bytes | View::Code => None,
    };
    // a file its tool cannot read shows why in the simple view
    let tool = tool.filter(|&tool| !unreadable(state, project, tool, path));
    (kind, tool)
}

/// Whether `tool` failed to read the file at `path` (an archive's text: its chosen member).
fn unreadable(state: &GuiState, project: &std::path::Path, tool: View, path: &str) -> bool {
    let ours = |p: &std::path::Path| p == project;
    let failed = |error: &Option<(String, String)>, path: &str| {
        error.as_ref().is_some_and(|(f, _)| f == path)
    };
    match tool {
        View::Text => state.texts.iter().filter(|t| ours(&t.project)).any(|t| {
            let member = t.member.as_deref().filter(|m| {
                m.starts_with(&format!("{path}{}", citrustool_text::project::IN_ARCHIVE))
            });
            failed(&t.load_error, member.unwrap_or(path))
        }),
        View::Layout => state
            .layout_panes
            .iter()
            .any(|t| ours(&t.project) && failed(&t.load_error, path)),
        View::Texture => state
            .texture_panes
            .iter()
            .any(|t| ours(&t.project) && failed(&t.load_error, path)),
        View::Audio => state
            .audio_panes
            .iter()
            .any(|t| ours(&t.project) && failed(&t.load_error, path)),
        View::Model => state
            .model_panes
            .iter()
            .any(|t| ours(&t.project) && failed(&t.load_error, path)),
        View::Plain | View::Bytes | View::Code => true,
    }
}

/// The view of the file at `path` and the tool whose expert view shows it ([`mode_of`]).
pub(super) fn mode_at(
    state: &GuiState,
    project: &std::path::Path,
    path: &str,
) -> (View, Option<View>) {
    match state.files.as_ref().and_then(|v| find(&v.tree, path)) {
        Some(node) => mode_of(state, project, node),
        None => (View::Bytes, None),
    }
}

/// The tool whose pane asked for its expert view (its "Expert view…"), if any.
pub(super) fn flagged(state: &GuiState, project: &std::path::Path) -> Option<View> {
    let ours = |p: &std::path::Path| p == project;
    if state.texts.iter().any(|t| ours(&t.project) && t.expert) {
        Some(View::Text)
    } else if state
        .layout_panes
        .iter()
        .any(|t| ours(&t.project) && t.expert)
    {
        Some(View::Layout)
    } else if state
        .texture_panes
        .iter()
        .any(|t| ours(&t.project) && t.expert)
    {
        Some(View::Texture)
    } else if state
        .audio_panes
        .iter()
        .any(|t| ours(&t.project) && t.expert)
    {
        Some(View::Audio)
    } else if state
        .model_panes
        .iter()
        .any(|t| ours(&t.project) && t.expert)
    {
        Some(View::Model)
    } else {
        None
    }
}

/// Clears every tool's expert flag.
fn clear_flags(state: &mut GuiState) {
    state.texts.iter_mut().for_each(|t| t.expert = false);
    state.layout_panes.iter_mut().for_each(|t| t.expert = false);
    state
        .texture_panes
        .iter_mut()
        .for_each(|t| t.expert = false);
    state.audio_panes.iter_mut().for_each(|t| t.expert = false);
    state.model_panes.iter_mut().for_each(|t| t.expert = false);
}

/// Shows the open file simple or expert: expert folds the explorer and remembers how it was,
/// simple puts it back.
fn set_expert(state: &mut GuiState, expert: bool) {
    let Some(open) = state.open.as_mut() else {
        return;
    };
    if open.expert == expert {
        return;
    }
    if expert {
        open.folded_before_expert = open.folded;
        open.folded = true;
    } else {
        open.folded = open.folded_before_expert;
    }
    open.expert = expert;
}

/// Back to simple for files of `kind`.
pub(super) fn leave_expert(state: &mut GuiState, kind: View) {
    state.expert_views.remove(&kind);
    clear_flags(state);
    set_expert(state, false);
}

/// The expert view of `tool` on `node`, drawn in the middle; its Close goes back to simple.
fn inline(
    ui: &mut Ui,
    p: &crate::theme::Palette,
    state: &mut GuiState,
    project: &std::path::Path,
    node: &FileNode,
    kind: View,
    tool: View,
) {
    let path = node.path.as_str();
    let threads = state.model_threads;
    let ours = |p: &std::path::Path| p == project;
    let mut close = false;
    match tool {
        View::Text => {
            // an archive's text file is its member
            let member = state
                .texts
                .iter()
                .find(|t| ours(&t.project))
                .and_then(|t| t.member.clone())
                .filter(|m| {
                    m.starts_with(&format!("{path}{}", citrustool_text::project::IN_ARCHIVE))
                });
            let target = member.unwrap_or_else(|| path.to_string());
            let Some(pane) = state.text_pane() else {
                return;
            };
            pane.choose(&target);
            pane.expert = true;
            // the leave question, as the simple view asks it
            if let Some(leave) = pane.leave.clone() {
                super::text::leave_block(ui, p, pane, &leave);
            }
            if pane.open.is_none() {
                // nothing to show: the simple view says why
                ui.ctx().request_repaint();
                return;
            }
            super::expert::expert(ui, p, pane, &mut close);
        }
        View::Layout => {
            let Some(pane) = state.layout_pane() else {
                return;
            };
            pane.choose(path);
            pane.expert = true;
            super::layout::expert(ui, p, pane, &mut close);
        }
        View::Texture => {
            let Some(pane) = state.texture_pane() else {
                return;
            };
            pane.choose(path);
            pane.expert = true;
            super::texture::expert(ui, p, pane, &mut close);
        }
        View::Audio => {
            let Some(pane) = state.audio_pane() else {
                return;
            };
            pane.choose(path);
            pane.expert = true;
            let player = &mut state.player;
            let Some(pane) = state.audio_panes.iter_mut().find(|t| ours(&t.project)) else {
                return;
            };
            super::audio::expert(ui, p, pane, player, &mut close);
            if player.playing().is_some() {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(40));
            }
        }
        View::Model => {
            let Some(pane) = state.model_pane() else {
                return;
            };
            pane.choose(path, threads);
            pane.expert = true;
            pane.finish_loading();
            if pane.busy() {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(60));
            }
            super::model::expert(ui, p, pane, threads, &mut close);
        }
        View::Plain | View::Bytes | View::Code => {}
    }
    if close {
        leave_expert(state, kind);
    }
}

/// No file chosen: where to choose one, and what the project holds.
fn nothing_chosen(ui: &mut Ui, p: &crate::theme::Palette, state: &GuiState) {
    let Some(view) = state.files_here() else {
        return;
    };
    ui.label("Choose a file on the left.");
    ui.add_space(8.0);
    let files = view.file_count;
    ui.label(
        RichText::new(format!(
            "{}, {} changed since unpacking",
            citrustool::deliver::files_text(files),
            view.changed
        ))
        .color(p.on_surface_variant),
    );
    let counts: Vec<String> = view
        .counts
        .iter()
        .map(|(category, n)| format!("{} {n}", category.label()))
        .collect();
    if !counts.is_empty() {
        ui.add(
            eframe::egui::Label::new(RichText::new(counts.join(", ")).color(p.on_surface_variant))
                .wrap(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Fixture, fixture, harness_sized, state_at};
    use super::super::text::tests::{type_into, with_text};
    use crate::state::{FilesView, GuiState};
    use citrustool::front::files::{FileNode, FileState};
    use citrustool::front::kinds::{Category, FileKind};
    use citrustool::front::path::View;
    use eframe::egui;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    const TALK: &str = "0000/romfs/Script/Talk/NPC_Test.umsbt";
    /// The expert text view's editor.
    const EXPERT_EDITOR: &str = "English · 001 · markup";

    /// The text fixture's file view, opened with Files (F).
    fn files(f: &Fixture, step_dt: f32) -> Harness<'static, GuiState> {
        with_text(f);
        let mut h = harness_sized(state_at(f, "project/"), step_dt, egui::vec2(1440.0, 900.0));
        h.get_by_label("Files (F)").click();
        h.run();
        h
    }

    fn click(h: &mut Harness<'static, GuiState>, label: &str) {
        h.get_by_label(label).click();
        h.run();
    }

    fn button<'a>(h: &'a Harness<'static, GuiState>, name: &'a str) -> egui_kittest::Node<'a> {
        h.get_by_role_and_label(egui::accesskit::Role::Button, name)
    }

    fn switch(h: &mut Harness<'static, GuiState>, expert: bool) {
        button(h, if expert { "Expert" } else { "Simple" }).click();
        h.run();
    }

    fn open(h: &Harness<'static, GuiState>) -> crate::state::OpenFile {
        h.state().open.clone().expect("the file view is open")
    }

    fn node(path: &str, kind: Option<Category>) -> FileNode {
        FileNode {
            path: path.into(),
            name: path.rsplit('/').next().unwrap().into(),
            dir: false,
            state: FileState::Unchanged,
            size: Some(1),
            kind: kind.map(|category| FileKind {
                category,
                format: "test",
                detail: None,
            }),
            children: Vec::new(),
        }
    }

    fn set(paths: &[&str]) -> std::collections::BTreeSet<String> {
        paths.iter().map(|p| (*p).to_string()).collect()
    }

    #[test]
    fn view_kind_matches_the_old_dispatch() {
        let f = fixture();
        with_text(&f);
        let project = f.dir.path().join("project");
        let mut pane = crate::text::TextPane::open(&project).unwrap();
        let entry = |path: &str| citrustool_text::project::TextEntry {
            path: path.into(),
            romfs: path.into(),
            class: None,
            changed: false,
            size: 1,
        };
        let inside = citrustool_text::project::IN_ARCHIVE;
        for archive in ["r/arc.sarc", "r/pics.sarc"] {
            let member = format!("{archive}{inside}msg.rst");
            pane.entries.insert(member.clone(), entry(&member));
        }
        pane.entries
            .insert("r/talk.msbt".into(), entry("r/talk.msbt"));
        let view = FilesView {
            project: project.clone(),
            stamp: None,
            tree: Vec::new(),
            changes: Vec::new(),
            changed: 0,
            only_changes: false,
            counts: Default::default(),
            undoable: Default::default(),
            show: None,
            categories: Vec::new(),
            texture_files: set(&[
                "r/pics.sarc",
                "r/fx.ptcl",
                "r/both.bclyt",
                "r/both.bcmdl",
                "r/look.bcres",
                "r/tex.bcres",
            ]),
            layout_files: set(&["r/ui.arc", "r/both.bclyt"]),
            audio_files: set(&["0000/exefs/banner.bin", "r/a.bcstm", "r/plain.txt"]),
            model_files: set(&["r/m.bcres", "r/both.bcmdl"]),
            support_files: set(&["r/look.bcres", "r/sup.bcres"]),
            plain_files: set(&["r/plain.txt"]),
            selected: None,
            file_names: Vec::new(),
            file_count: 0,
        };
        let kind = |n: FileNode, text: bool| {
            super::view_kind(&view, &n, if text { Some(&pane) } else { None })
        };
        // an archive with text: text, unless it also holds images and shows them
        assert_eq!(kind(node("r/arc.sarc", None), true), View::Text);
        assert_eq!(kind(node("r/pics.sarc", None), true), View::Texture);
        pane.archive_text = true;
        let kind = |n: FileNode, text: bool| {
            super::view_kind(&view, &n, if text { Some(&pane) } else { None })
        };
        assert_eq!(kind(node("r/pics.sarc", None), true), View::Text);
        assert_eq!(kind(node("r/pics.sarc", None), false), View::Texture);
        // shaders, particles, what models use, plain text
        assert_eq!(
            kind(node("r/s.shbin", Some(Category::Shader)), false),
            View::Model
        );
        assert_eq!(kind(node("r/fx.ptcl", None), false), View::Texture);
        assert_eq!(kind(node("r/sup.bcres", None), false), View::Model);
        assert_eq!(kind(node("r/look.bcres", None), false), View::Texture);
        assert_eq!(kind(node("r/plain.txt", None), false), View::Plain);
        // the ExeFS's icon and banner
        assert_eq!(
            kind(node("0000/exefs/icon.bin", None), false),
            View::Texture
        );
        assert_eq!(
            kind(node("0000/exefs/banner.bin", None), false),
            View::Model
        );
        // layouts before models before textures before audio
        assert_eq!(kind(node("r/ui.arc", None), false), View::Layout);
        assert_eq!(kind(node("r/both.bclyt", None), false), View::Layout);
        assert_eq!(kind(node("r/m.bcres", None), false), View::Model);
        assert_eq!(kind(node("r/both.bcmdl", None), false), View::Model);
        assert_eq!(kind(node("r/tex.bcres", None), false), View::Texture);
        assert_eq!(kind(node("r/a.bcstm", None), false), View::Audio);
        // the text pane's files, the code, the rest
        assert_eq!(kind(node("r/talk.msbt", None), true), View::Text);
        assert_eq!(kind(node("r/talk.msbt", None), false), View::Bytes);
        assert_eq!(kind(node("0000/exefs/code.bin", None), false), View::Code);
        assert_eq!(kind(node("0000/romfs/m.cro", None), false), View::Code);
        assert_eq!(kind(node("0000/romfs/z.bin", None), false), View::Bytes);
        let mut dir = node("r/folder", None);
        dir.dir = true;
        assert_eq!(kind(dir, true), View::Bytes);
    }

    #[test]
    fn simple_shows_the_tools_pane() {
        let f = fixture();
        let mut h = files(&f, 0.25);
        click(&mut h, "NPC_Test.umsbt");
        assert!(!open(&h).expert);
        h.get_by_label("Text, simple");
        button(&h, "Expert view…");
        h.get_by_label("Fits the text box");
        assert!(h.query_by_label("Page break").is_none());
        // the pane takes the middle's width, beside the explorer
        let search = h.get_by_label("Search files").rect();
        let expert = button(&h, "Expert view…").rect();
        assert!(expert.left() > search.right(), "{expert:?}");
    }

    #[test]
    fn expert_draws_inline_not_in_a_window() {
        let f = fixture();
        let mut h = files(&f, 0.25);
        click(&mut h, "NPC_Test.umsbt");
        switch(&mut h, true);
        assert!(open(&h).expert);
        h.get_by_label("Text, expert");
        h.get_by_label("Page break");
        h.get_by_label(EXPERT_EDITOR);
        assert!(
            h.query_by_label("Expert view…").is_none(),
            "the simple view gives way"
        );
        // no window: neither an OS viewport nor an embedded one, which egui draws as a window
        assert!(
            h.query_by_label_contains("CitrusTool Text").is_none(),
            "no window title"
        );
        let windows = h.ctx.memory(|m| {
            m.layer_ids()
                .filter(|l| l.order == egui::Order::Middle)
                .count()
        });
        assert_eq!(windows, 0);
        // inside the middle, under the bar
        let bar = button(&h, "Back to the path").rect();
        let editor = h.get_by_label(EXPERT_EDITOR).rect();
        assert!(editor.top() > bar.bottom() && editor.left() >= bar.left() - 1.0);
        // its Close goes back to simple
        click(&mut h, "Close");
        assert!(!open(&h).expert);
        button(&h, "Expert view…");
        assert!(!h.state().expert_views.contains(&View::Text));
    }

    #[test]
    fn expert_folds_and_simple_restores_the_explorer() {
        let f = fixture();
        let mut h = files(&f, 0.25);
        click(&mut h, "NPC_Test.umsbt");
        switch(&mut h, true);
        assert!(open(&h).folded);
        assert!(h.query_by_label("Search files").is_none());
        switch(&mut h, false);
        assert!(!open(&h).folded);
        h.get_by_label("Search files");
        // folded before: still folded after
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::B);
        h.run();
        switch(&mut h, true);
        assert!(open(&h).folded);
        switch(&mut h, false);
        assert!(open(&h).folded);
    }

    #[test]
    fn mode_is_remembered_per_tool() {
        let f = fixture();
        let mut h = files(&f, 0.25);
        click(&mut h, "NPC_Test.umsbt");
        switch(&mut h, true);
        assert!(h.state().expert_views.contains(&View::Text));
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::B);
        h.run();
        // another text file opens in expert
        click(&mut h, "NPC_Other.umsbt");
        assert!(open(&h).expert);
        h.get_by_label("Page break");
        // a plain file has none, and opens simple with the explorer as it was
        click(&mut h, "a.txt");
        assert!(!open(&h).expert);
        h.get_by_label("Plain text, simple");
        assert!(!open(&h).folded);
        // back to text: expert again
        click(&mut h, "NPC_Test.umsbt");
        assert!(open(&h).expert);
        assert!(open(&h).folded);
        h.get_by_label(EXPERT_EDITOR);
    }

    #[test]
    fn double_click_opens_expert() {
        let f = fixture();
        // short frames, so the two clicks count as a double-click
        let mut h = files(&f, 1.0 / 60.0);
        for _ in 0..30 {
            h.step();
        }
        h.get_by_label("NPC_Test.umsbt").click();
        h.get_by_label("NPC_Test.umsbt").click();
        h.run();
        assert!(open(&h).expert);
        assert!(open(&h).folded);
        h.get_by_label(EXPERT_EDITOR);
    }

    #[test]
    fn a_file_its_tool_cannot_read_shows_simple() {
        let f = fixture();
        let mut h = files(&f, 0.25);
        click(&mut h, "NPC_Test.umsbt");
        switch(&mut h, true);
        click(&mut h, "Close");
        // the other dialogue file cannot be read: its error shows, not an empty expert view
        let other = "0000/romfs/Script/Talk/NPC_Other.umsbt";
        let state = h.state_mut();
        state.texts[0].load_error = Some((other.into(), "broken".into()));
        state.expert_views.insert(View::Text);
        state.files.as_mut().unwrap().selected = Some(other.into());
        h.run();
        assert_eq!(open(&h).path.as_deref(), Some(other));
        assert!(!open(&h).expert);
        h.get_by_label("This file cannot be read: broken");
    }

    #[test]
    fn no_expert_view_disables_the_switch() {
        let f = fixture();
        let mut h = files(&f, 0.25);
        click(&mut h, "a.txt");
        h.get_by_label("Plain text, simple");
        let expert = button(&h, "Expert");
        assert!(expert.accesskit_node().is_disabled());
        expert.hover();
        h.run();
        assert!(
            h.query_all_by_label("This file has no expert view yet.")
                .next()
                .is_some()
        );
        assert!(!open(&h).expert);
        assert!(h.state().expert_views.is_empty());
    }

    #[test]
    fn unsaved_text_asks_before_switching_file() {
        let f = fixture();
        let mut h = files(&f, 0.25);
        click(&mut h, "NPC_Test.umsbt");
        switch(&mut h, true);
        type_into(&mut h, Some(EXPERT_EDITOR), "!");
        // the mode changes keep the edit and ask nothing
        switch(&mut h, false);
        switch(&mut h, true);
        assert_eq!(h.state().texts[0].unsaved(), 1);
        assert!(
            h.query_by_label("NPC_Test.umsbt has unsaved edits")
                .is_none()
        );
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::B);
        h.run();
        click(&mut h, "NPC_Other.umsbt");
        h.get_by_label("NPC_Test.umsbt has unsaved edits");
        assert_eq!(open(&h).path.as_deref(), Some(TALK));
        // Cancel stays on the edited file, still in expert
        click(&mut h, "Cancel");
        assert_eq!(open(&h).path.as_deref(), Some(TALK));
        assert!(open(&h).expert);
        assert_eq!(h.state().texts[0].unsaved(), 1);
    }

    /// One 1440 × 900 dark PNG each of a text file simple and expert, to `$CITRUSTOOL_PNG_DIR`
    /// (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_a_text_file_simple_and_expert() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        with_text(&f);
        for (expert, png) in [
            (false, "gui-32-stage3-text-simple.png"),
            (true, "gui-32-stage3-text-expert.png"),
        ] {
            let mut state = state_at(&f, "project/");
            state.theme = egui::ThemePreference::Dark;
            state.sync_form();
            state.open_files(Some(TALK.into()));
            state.tick();
            if expert {
                state.expert_views.insert(View::Text);
            }
            let mut h = egui_kittest::Harness::builder()
                .with_size(egui::vec2(1440.0, 900.0))
                .wgpu()
                .with_accessibility_check(false)
                .with_context_setup(|ctx| {
                    crate::theme::install_fonts(ctx, false);
                    crate::theme::install_style(ctx, egui::ThemePreference::Dark);
                })
                .build_ui_state(
                    |ui, state: &mut GuiState| super::super::draw(ui, state),
                    state,
                );
            h.run();
            h.render().unwrap().save(dir.join(png)).unwrap();
        }
    }
}
