//! The middle of the file view: the open file in the tool that shows it, simple or expert, or,
//! with no file chosen, what the project holds.

use eframe::egui::{RichText, Ui};

use super::files::{details, is_module, is_name_list, module_export, node_at};
use crate::state::{FilesView, GuiState};
use crate::text::TextPane;
use crate::widgets;
use citrustool::front::files::FileNode;
use citrustool::front::kinds::Category;
use citrustool::front::path::View;

/// The open file's view, or the project's counts while no file is chosen.
pub(super) fn view(ui: &mut Ui, state: &mut GuiState) {
    let roles = &crate::look::of(ui).roles;
    let Some(project) = state.open.as_ref().map(|o| o.project.clone()) else {
        return;
    };
    // the explorer says how far the reading is
    if state.files_here().is_none() {
        return;
    }
    let selected = state.files.as_ref().and_then(|v| v.selected.clone());
    // a spectrogram of a file no longer shown is not waited for
    for pane in &mut state.audio_panes {
        if pane
            .open
            .as_ref()
            .is_some_and(|o| Some(&o.path) != selected.as_ref())
        {
            pane.cancel_spectrum();
        }
    }
    if selected.is_none() {
        set_expert(state, false);
        nothing_chosen(ui, state);
        return;
    }
    let node = selected
        .as_deref()
        .and_then(|path| node_at(state, path))
        .cloned();
    let Some(node) = node else {
        set_expert(state, false);
        simple(ui, roles, state, &project, None);
        return;
    };
    // the tools' expert flags belong to one file; a file opens in the mode last used for the
    // tool that shows it, and flipping a sub-tab later never changes the mode
    if state
        .open
        .as_ref()
        .is_some_and(|o| o.expert_path != selected)
    {
        clear_flags(state);
        if let Some(open) = state.open.as_mut() {
            open.expert_path = selected.clone();
        }
        // the Shader tab of a model with shaders has no expert view: know them first
        if state
            .files
            .as_ref()
            .is_some_and(|v| v.model_files.contains(&node.path))
        {
            shader_counts(state, &project, &node.path);
        }
        if let (_, Some(tool)) = mode_of(state, &project, &node)
            && state.expert_views.contains(&tool)
        {
            set_flag(state, tool);
        }
    }
    // the flag is the mode: set by the switch or a double-click
    let mut tool = flagged(state, &project);
    if let Some(shown) = tool {
        if unreadable(state, &project, shown, &node.path) {
            // the simple view says why
            clear_flags(state);
            tool = None;
        } else {
            state.expert_views.insert(shown);
        }
    }
    // the bar, drawn first, shows the new mode on the next frame
    if set_expert(state, tool.is_some()) {
        ui.ctx().request_repaint();
    }
    // a job rewriting a container (a hex save packed again, Archives Apply) reads the file at
    // its start and writes it whole at its end: a tool's write meanwhile would be lost, so the
    // tools wait until it ends
    let rewriting = state.rewriting();
    if rewriting {
        let t = crate::look::of(ui);
        widgets::info_card(ui, &t, "An action is running: saving waits until it ends");
        ui.add_space(4.0);
    }
    if let Some(tool) = tool
        && ui
            .add_enabled_ui(!rewriting, |ui| {
                inline(ui, roles, state, &project, &node, tool)
            })
            .inner
    {
        return;
    }
    ui.add_enabled_ui(!rewriting, |ui| {
        simple(ui, roles, state, &project, Some(&node));
    });
    if flagged(state, &project).is_some() {
        ui.ctx().request_repaint();
    }
}

/// How many shaders and particle sets the model file at `path` holds, read once.
fn shader_counts(state: &mut GuiState, project: &std::path::Path, path: &str) -> (usize, usize) {
    let key = (project.to_path_buf(), path.to_string());
    if let Some(&counts) = state.shader_counts.get(&key) {
        return counts;
    }
    let bytes = state
        .model_pane()
        .and_then(|m| m.models.read(path).ok())
        .unwrap_or_default();
    let counts = (
        citrustool_model::shader::programs(&bytes).len(),
        citrustool_model::cgfx::particle_names(&bytes).map_or(0, |n| n.len()),
    );
    state.shader_counts.insert(key, counts);
    counts
}

/// The open file's simple view: its tool's pane with the sub-tab switches, or for a file no
/// tool opens its details, its bytes and the way to Ghidra.
fn simple(
    ui: &mut Ui,
    p: &crate::scheme::Roles,
    state: &mut GuiState,
    project: &std::path::Path,
    node: Option<&FileNode>,
) {
    let project = project.to_path_buf();
    let node = node.cloned();
    let elf_allowed = state.elf_allowed;
    let t = crate::look::of(ui);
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
            widgets::segmented(ui, &t, &tabs, &mut pane.archive_text);
            wants_text = pane.archive_text;
        } else {
            wants_text = true;
        }
    }
    // a BG4 whose name hashes do not all match, and an RZPK, say so, whatever pane shows them
    let kind = node.as_ref().and_then(|n| n.kind.as_ref());
    for note in [
        kind.and_then(citrustool::front::kinds::bg4_hash_note),
        kind.and_then(citrustool::front::kinds::rzpk_note),
    ]
    .into_iter()
    .flatten()
    {
        widgets::info_card(ui, &t, &note);
        ui.add_space(4.0);
    }
    let shown = match &node {
        Some(node) if wants_text => super::text::archive_pane(ui, p, state, &node.path, &members),
        Some(node) if !node.dir && node.kind.as_ref().is_some_and(is_program) => {
            super::model::shader_pane(ui, p, state, &node.path)
        }
        Some(node) if !node.dir && is_texture(&node.path) && is_ptcl(node) => {
            let tabs = [(false, "Images"), (true, "Emitters")];
            widgets::segmented(ui, &t, &tabs, &mut state.emitter_tab);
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
            let threads = state.model_threads;
            let menu = state.menu_open;
            match state.text_pane() {
                Some(pane) if is_course(node) => {
                    super::course::pane(ui, p, pane, &node.path, (threads, menu))
                }
                Some(pane) => super::flow::plain(ui, p, pane, &node.path),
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
            widgets::segmented(ui, &t, &tabs, &mut state.banner_sound);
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
            let (shaders, particles) = shader_counts(state, &project, &node.path);
            if particles > 0 {
                let note = if particles == 1 {
                    "1 particle set and its emitters: only their names are read".to_string()
                } else {
                    format!(
                        "{particles} particle sets and their emitters: only their names are read"
                    )
                };
                widgets::info_card(ui, &t, &note);
                ui.add_space(4.0);
            }
            if shaders > 0 {
                let tabs = [(false, "Model"), (true, "Shader")];
                widgets::segmented(ui, &t, &tabs, &mut state.shader_tab);
                ui.add_space(4.0);
            }
            if shaders > 0 && state.shader_tab {
                super::model::shader_pane(ui, p, state, &node.path)
            } else {
                super::model::pane(ui, p, state, &node.path)
            }
        }
        Some(node) if !node.dir && is_texture(&node.path) => {
            super::texture::image_pane(ui, p, state, &node.path)
        }
        Some(node) if !node.dir && is_audio(&node.path) => {
            super::audio::pane(ui, p, state, &node.path)
        }
        Some(node) if !node.dir && is_score(node) => {
            let tabs = [(false, "Listing"), (true, "Bytes")];
            widgets::segmented(ui, &t, &tabs, &mut state.score_bytes);
            ui.add_space(4.0);
            // its bytes show as any file's that no tool reads
            !state.score_bytes && super::audio::score_pane(ui, p, state, &node.path)
        }
        Some(node) if !node.dir => super::text::pane(ui, p, state, &node.path),
        _ => false,
    };
    if !shown {
        let room = ui.available_height();
        eframe::egui::ScrollArea::vertical()
            .id_salt(("file-details", node.as_ref().map(|n| &n.path)))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // the scroll bar lies beside the content
                ui.set_max_width(ui.available_width() - crate::theme::SCROLL_GUTTER);
                let top = ui.cursor().top();
                details(ui, &project, node.as_ref());
                // what no tool reads, byte by byte
                if let Some(node) = node
                    .as_ref()
                    .filter(|n| !n.dir && n.path.contains("/romfs/"))
                {
                    if let Some(note) = hex_note(node) {
                        ui.add_space(4.0);
                        widgets::info_card(ui, &t, note);
                    }
                    let left = room - (ui.cursor().top() - top);
                    super::hex::pane(ui, p, state, &project, &node.path, left);
                }
                // the game's code; unpacking it here would leave its output in the project
                if elf_allowed
                    && node
                        .as_ref()
                        .is_some_and(|n| n.path.ends_with("/exefs/code.bin"))
                    && ui.add(widgets::outlined(&t, "Code for Ghidra…")).clicked()
                {
                    to_ghidra = true;
                }
                if node.as_ref().is_some_and(|n| is_name_list(&n.path)) {
                    let line = "Names in the game's code: Code for Ghidra puts them into its ELF.";
                    ui.label(RichText::new(line).color(p.on_surface_variant));
                }
                // a module goes as it is; nothing about it needs the project built
                if node.as_ref().is_some_and(|n| is_module(&n.path))
                    && ui
                        .add(widgets::outlined(&t, "Module for Ghidra…"))
                        .clicked()
                    && let Some(target) = rfd::FileDialog::new()
                        .add_filter("ELF", &["elf"])
                        .set_file_name("module.elf")
                        .save_file()
                {
                    module_to = node.as_ref().map(|n| (n.path.clone(), target));
                }
            });
    }
    if to_ghidra {
        state.choose_action(citrustool::front::actions::QuickAction::Elf);
    }
    if let Some((path, target)) = module_to {
        state.status = Some(module_export(&project, &path, &target));
    }
}

/// Whether the file is a shader program the shader view shows; other shaders open in hex.
fn is_program(kind: &citrustool::front::kinds::FileKind) -> bool {
    kind.category == Category::Shader && kind.format == "SHBIN"
}

/// Whether the file is a PTCL (particle effects): by its kind, which its magic gives, whatever
/// its name; by its name while its kind is not known yet.
fn is_ptcl(node: &FileNode) -> bool {
    match &node.kind {
        Some(kind) => kind.format == "PTCL",
        None => node.path.to_ascii_lowercase().ends_with(".ptcl"),
    }
}

/// Whether the file is a sequence or a bank: its listing shows, and its bytes.
fn is_score(node: &FileNode) -> bool {
    node.kind
        .as_ref()
        .is_some_and(|k| matches!(k.format, "BCSEQ" | "BCBNK"))
}

/// Whether the file is a course layout: a map shows it.
fn is_course(node: &FileNode) -> bool {
    node.kind.as_ref().is_some_and(|k| k.format == "KMP")
}

/// Whether the file is a video: its simple view is all there is.
fn is_video(node: &FileNode) -> bool {
    node.kind.as_ref().is_some_and(|k| k.format == "MOFLEX")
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
    } else if node.kind.as_ref().is_some_and(is_program) {
        View::Model
    } else if texture && is_ptcl(node) {
        View::Texture
    } else if view.support_files.contains(path) && !texture {
        View::Model
    } else if view.plain_files.contains(path) {
        if is_course(node) {
            View::Course
        } else {
            View::Plain
        }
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
    } else if audio && is_video(node) {
        View::Video
    } else if audio {
        View::Audio
    } else if is_score(node) {
        View::Score
    } else if text.is_some_and(|t| t.entry(path).is_some()) {
        View::Text
    } else if path.ends_with("/exefs/code.bin") || is_module(path) || is_name_list(path) {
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
            let emitters = is_ptcl(node) && state.emitter_tab;
            (!icon && !emitters).then_some(View::Texture)
        }
        View::Model => {
            let shader = node.kind.as_ref().is_some_and(is_program);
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
        View::Course => Some(View::Course),
        View::Score | View::Video | View::Plain | View::Bytes | View::Code => None,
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
        View::Course => state
            .texts
            .iter()
            .any(|t| ours(&t.project) && failed(&t.plain_error, path)),
        View::Score | View::Video | View::Plain | View::Bytes | View::Code => true,
    }
}

/// The view of the file at `path` and the tool whose expert view shows it ([`mode_of`]).
pub(super) fn mode_at(
    state: &GuiState,
    project: &std::path::Path,
    path: &str,
) -> (View, Option<View>) {
    match node_at(state, path) {
        Some(node) => mode_of(state, project, node),
        None => (View::Bytes, None),
    }
}

/// The tool whose expert flag is set (by the switch or a double-click), if any.
pub(super) fn flagged(state: &GuiState, project: &std::path::Path) -> Option<View> {
    let ours = |p: &std::path::Path| p == project;
    if state.texts.iter().any(|t| ours(&t.project) && t.expert) {
        Some(View::Text)
    } else if state
        .texts
        .iter()
        .any(|t| ours(&t.project) && t.course_tables)
    {
        Some(View::Course)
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
    for pane in &mut state.texts {
        (pane.expert, pane.course_tables) = (false, false);
    }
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
fn set_expert(state: &mut GuiState, expert: bool) -> bool {
    let Some(open) = state.open.as_mut() else {
        return false;
    };
    if open.expert == expert {
        return false;
    }
    if expert {
        open.folded_before_expert = open.folded;
        open.folded = true;
    } else {
        open.folded = open.folded_before_expert;
    }
    open.expert = expert;
    true
}

/// Back to simple, for the tool shown and the files it shows from now on.
pub(super) fn leave_expert(state: &mut GuiState) {
    if let Some(project) = state.open.as_ref().map(|o| o.project.clone())
        && let Some(tool) = flagged(state, &project)
    {
        state.expert_views.remove(&tool);
    }
    clear_flags(state);
    set_expert(state, false);
}

/// Shows the open file in `tool`'s expert view (from the next frame), and files it shows
/// from now on.
pub(super) fn enter_expert(state: &mut GuiState, tool: View) {
    state.expert_views.insert(tool);
    set_flag(state, tool);
}

/// Sets `tool`'s expert flag, which [`view`] reads as the mode.
fn set_flag(state: &mut GuiState, tool: View) {
    clear_flags(state);
    match tool {
        View::Text => {
            if let Some(pane) = state.text_pane() {
                pane.expert = true;
            }
        }
        View::Layout => {
            if let Some(pane) = state.layout_pane() {
                pane.expert = true;
            }
        }
        View::Texture => {
            if let Some(pane) = state.texture_pane() {
                pane.expert = true;
            }
        }
        View::Audio => {
            if let Some(pane) = state.audio_pane() {
                pane.expert = true;
            }
        }
        View::Model => {
            if let Some(pane) = state.model_pane() {
                pane.expert = true;
            }
        }
        View::Course => {
            if let Some(pane) = state.text_pane() {
                pane.course_tables = true;
            }
        }
        View::Score | View::Video | View::Plain | View::Bytes | View::Code => {}
    }
}

/// The expert view of `tool` on `node`, drawn in the middle. False when it has nothing to show
/// (a text file that did not open): the simple view shows instead, and the mode is simple.
fn inline(
    ui: &mut Ui,
    p: &crate::scheme::Roles,
    state: &mut GuiState,
    project: &std::path::Path,
    node: &FileNode,
    tool: View,
) -> bool {
    let path = node.path.as_str();
    let threads = state.model_threads;
    let ours = |p: &std::path::Path| p == project;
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
                return false;
            };
            pane.choose(&target);
            if pane.open.is_none() {
                clear_flags(state);
                set_expert(state, false);
                return false;
            }
            // the leave question, as the simple view asks it
            if let Some(leave) = pane.leave.clone() {
                super::text::leave_block(ui, p, pane, &leave);
            }
            super::expert::expert(ui, p, pane);
        }
        View::Layout => {
            let mut go_to = state.go_to_layout.take();
            let Some(pane) = state.layout_pane() else {
                return false;
            };
            pane.choose_entry(path, &mut go_to);
            super::layout_expert::expert(ui, p, pane);
        }
        View::Texture => {
            let Some(pane) = state.texture_pane() else {
                return false;
            };
            pane.choose(path);
            super::texture_expert::expert(ui, p, pane, threads);
        }
        View::Audio => {
            let Some(pane) = state.audio_pane() else {
                return false;
            };
            pane.choose(path);
            let player = &mut state.player;
            let Some(pane) = state.audio_panes.iter_mut().find(|t| ours(&t.project)) else {
                return false;
            };
            super::audio_expert::expert(ui, p, pane, player, threads);
            if player.playing().is_some() {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(40));
            }
        }
        View::Model => {
            let Some(pane) = state.model_pane() else {
                return false;
            };
            pane.choose(path, threads);
            pane.finish_loading();
            if pane.busy() {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(60));
            }
            super::model_expert::expert(ui, p, pane, threads);
        }
        View::Course => {
            let Some(pane) = state.text_pane() else {
                return false;
            };
            if !super::flow::plain(ui, p, pane, path) {
                return false;
            }
        }
        View::Score | View::Video | View::Plain | View::Bytes | View::Code => {
            return false;
        }
    }
    true
}

/// No file chosen: where to choose one, and what the project holds.
fn nothing_chosen(ui: &mut Ui, state: &GuiState) {
    let Some(view) = state.files_here() else {
        return;
    };
    let t = crate::look::of(ui);
    let (r, ts) = (&t.roles, &t.type_scale);
    ui.label(
        RichText::new("Choose a file on the left.")
            .font(ts.title_medium.font())
            .color(r.on_surface),
    );
    ui.add_space(8.0);
    let files = view.file_count;
    ui.label(
        RichText::new(format!(
            "{}, {} changed since unpacking",
            citrustool::deliver::files_text(files),
            view.changed
        ))
        .color(r.on_surface_variant),
    );
    let counts: Vec<String> = view
        .counts
        .iter()
        .map(|(category, n)| format!("{} {n}", category.label()))
        .collect();
    if !counts.is_empty() {
        let text = RichText::new(counts.join(", ")).color(r.on_surface_variant);
        ui.add(eframe::egui::Label::new(text).wrap());
    }
}

/// Why a file a tool will read one day opens in hex for now.
fn hex_note(node: &FileNode) -> Option<&'static str> {
    let kind = node.kind.as_ref()?;
    if citrustool::front::kinds::bch_unreadable(kind) {
        Some("Model cannot read this BCH yet; it opens in hex.")
    } else if kind.format == "BG4 index" {
        Some("A BG4 index: its members' data is in another file; it opens in hex.")
    } else if !citrustool::front::kinds::texture_reads(kind) {
        Some("Texture cannot read this BFLIM; it opens in hex.")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Fixture, fixture, harness_sized, state_at};
    use super::super::text::tests::{type_into, with_text};
    use crate::state::GuiState;
    use citrustool::front::path::View;
    use eframe::egui;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    const TALK: &str = "0000/romfs/Script/Talk/NPC_Test.umsbt";
    /// The expert text view's editor.
    const EXPERT_EDITOR: &str = "English, 001, markup";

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

    /// Clicks the control labelled `label` in the middle (not the explorer's row or chip).
    fn middle(h: &mut Harness<'static, GuiState>, label: &str) {
        h.get_all_by_label(label)
            .find(|n| n.rect().left() > 300.0)
            .unwrap_or_else(|| panic!("{label} in the middle"))
            .click();
        h.run();
    }

    fn switch(h: &mut Harness<'static, GuiState>, expert: bool) {
        button(h, if expert { "Expert" } else { "Simple" }).click();
        h.run();
    }

    fn open(h: &Harness<'static, GuiState>) -> crate::state::OpenFile {
        h.state().open.clone().expect("the file view is open")
    }

    /// A DVLB with one empty program: a shader file, or shaders inside a model file.
    fn shader_bytes() -> Vec<u8> {
        let mut bytes = b"DVLB".to_vec();
        for v in [1u32, 0] {
            bytes.extend(v.to_le_bytes());
        }
        bytes.extend(b"DVLP");
        for v in [0u32, 0x18, 1, 0x1C, 0, 0x22 << 26] {
            bytes.extend(v.to_le_bytes());
        }
        bytes
    }

    const TEXT_ARCHIVE: &str = "0000/romfs/msg/talk_LZ.bin";
    const MIXED_ARCHIVE: &str = "0000/romfs/msg/menu_LZ.bin";
    const SHADER: &str = "0000/romfs/shader/a.shbin";
    const PARTICLES: &str = "0000/romfs/Particle/a.ptcl";
    const SUPPORT: &str = "0000/romfs/Model/walk.bcres";
    const ICON: &str = "0000/exefs/icon.bin";
    const BANNER: &str = "0000/exefs/banner.bin";
    const LAYOUT: &str = "0000/romfs/Layout/menu.arc";
    const MODEL: &str = "0000/romfs/Model/thing.bcres";
    const SHADED: &str = "0000/romfs/Model/shaded.bcres";
    const TEXTURE: &str = "0000/romfs/timg/a.bclim";
    const CODE: &str = "0000/exefs/code.bin";
    const MODULE: &str = "0000/romfs/mod.cro";

    /// The text fixture plus a file of every kind the file view tells apart.
    fn every_kind(f: &Fixture) {
        use citrustool_texture::pica::Format;
        use citrustool_texture::testing as tex;
        with_text(f);
        let project = f.dir.path().join("project");
        let write = |rel: &str, bytes: Vec<u8>| {
            let path = project.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        let clim = || tex::clim_bytes(8, 8, Format::Rgba4);
        let msbt = || citrustool_text::testing::msbt_bytes(&[("one", "Hello")]);
        let packed =
            |files: &[(&str, Vec<u8>)]| citrustool_texture::lz11::compress(&tex::darc_bytes(files));
        write(TEXT_ARCHIVE, packed(&[("a.msbt", msbt())]));
        write(
            MIXED_ARCHIVE,
            packed(&[("b.msbt", msbt()), ("timg/b.bclim", clim())]),
        );
        write(SHADER, shader_bytes());
        write(PARTICLES, tex::ptcl_bytes());
        write(
            SUPPORT,
            citrustool_model::testing::cgfx_named(&[(9, "walk")]),
        );
        write(ICON, tex::smdh_bytes());
        let model = citrustool_model::testing::cgfx_model();
        let tone = citrustool_audio::testing::tone(800, 8000, 300.0, 9000.0);
        let sound = citrustool_audio::cwav::write(0x0201_0000, 8000, &[tone], None).unwrap();
        write(
            BANNER,
            // a second part, so no zero at the end of the packed model is taken for padding
            tex::cbmd_bytes(
                &[
                    (0, citrustool_texture::lz11::compress(&model)),
                    (1, vec![1; 8]),
                ],
                &sound,
            ),
        );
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
        write(
            LAYOUT,
            tex::darc_bytes(&[("blyt/menu.bclyt", screen), ("timg/button.bclim", clim())]),
        );
        write(MODEL, model.clone());
        let mut shaded = model;
        shaded.extend(shader_bytes());
        write(SHADED, shaded);
        write(TEXTURE, clim());
        let sample = citrustool_audio::testing::sample_project();
        let stream = citrustool_audio::testing::STREAM;
        std::fs::create_dir_all(project.join(stream).parent().unwrap()).unwrap();
        std::fs::copy(sample.path().join(stream), project.join(stream)).unwrap();
        write(CODE, vec![0; 16]);
        write(MODULE, vec![0; 16]);
    }

    /// [`every_kind`]'s file view, its files read and the search through archives done.
    fn every_kind_view(f: &Fixture) -> Harness<'static, GuiState> {
        every_kind(f);
        let mut h = harness_sized(state_at(f, "project/"), 0.25, egui::vec2(1440.0, 900.0));
        h.get_by_label("Files (F)").click();
        h.run();
        for _ in 0..500 {
            h.run();
            if h.state().texts.iter().any(|t| t.text.index_ready()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        h.run();
        h
    }

    /// Opens `path` in the file view.
    fn select(h: &mut Harness<'static, GuiState>, path: &str) {
        h.state_mut().files.as_mut().unwrap().selected = Some(path.into());
        h.run();
    }

    #[test]
    fn view_kind_matches_the_old_dispatch() {
        let f = fixture();
        let mut h = every_kind_view(&f);
        let state = h.state_mut();
        let view = state.files.clone().unwrap();
        let node = |path: &str| {
            super::super::files::find(&view.tree, path)
                .unwrap_or_else(|| panic!("{path} is in the tree"))
                .clone()
        };
        let pane = &mut state.texts[0];
        pane.archive_text = false;
        let kind = |pane: &crate::text::TextPane, path: &str| {
            super::view_kind(&view, &node(path), Some(pane))
        };
        // an archive with text: text, unless it also holds images and shows them
        assert_eq!(kind(pane, TEXT_ARCHIVE), View::Text);
        assert_eq!(kind(pane, MIXED_ARCHIVE), View::Texture);
        pane.archive_text = true;
        assert_eq!(kind(pane, MIXED_ARCHIVE), View::Text);
        pane.archive_text = false;
        // shaders, particles, what models use, plain text
        assert_eq!(kind(pane, SHADER), View::Model);
        assert_eq!(kind(pane, PARTICLES), View::Texture);
        assert_eq!(kind(pane, SUPPORT), View::Model);
        assert_eq!(kind(pane, "0000/romfs/a.txt"), View::Plain);
        // the ExeFS's icon and banner (model and sound)
        assert_eq!(kind(pane, ICON), View::Texture);
        assert!(view.audio_files.contains(BANNER));
        assert_eq!(kind(pane, BANNER), View::Model);
        // a layout with images is a layout; models, textures, audio
        assert!(view.texture_files.contains(LAYOUT));
        assert_eq!(kind(pane, LAYOUT), View::Layout);
        assert_eq!(kind(pane, MODEL), View::Model);
        assert_eq!(kind(pane, TEXTURE), View::Texture);
        assert_eq!(kind(pane, citrustool_audio::testing::STREAM), View::Audio);
        // the text pane's files, the code, the rest
        assert_eq!(kind(pane, TALK), View::Text);
        assert_eq!(
            super::view_kind(&view, &node(TALK), None),
            View::Bytes,
            "without the text pane nothing reads it"
        );
        assert_eq!(kind(pane, CODE), View::Code);
        assert_eq!(kind(pane, MODULE), View::Code);
        assert_eq!(kind(pane, "0000/romfs/Z.bin"), View::Bytes);
        assert_eq!(kind(pane, "0000/romfs"), View::Bytes);
    }

    #[test]
    fn a_banner_remembers_the_tool_its_sub_tab_shows() {
        let f = fixture();
        let mut h = every_kind_view(&f);
        // the sound's expert view
        select(&mut h, BANNER);
        middle(&mut h, "Sound");
        switch(&mut h, true);
        h.get_by_label("Audio, expert");
        assert!(h.state().expert_views.contains(&View::Audio));
        assert!(!h.state().expert_views.contains(&View::Model));
        // back: the sub-tab is as it was, and flipping it does not change the mode
        switch(&mut h, false);
        assert!(h.state().banner_sound);
        middle(&mut h, "Banner");
        assert!(!open(&h).expert);
        // a model file opens simple; audio left expert above
        select(&mut h, MODEL);
        assert!(!open(&h).expert);
        switch(&mut h, true);
        assert!(h.state().expert_views.contains(&View::Model));
        select(&mut h, citrustool_audio::testing::STREAM);
        assert!(!open(&h).expert, "audio left expert above");
        // the banner's model side remembers Model's expert
        select(&mut h, BANNER);
        assert!(open(&h).expert);
        h.get_by_label("Model, expert");
    }

    #[test]
    fn a_banners_sound_stops_when_its_tool_leaves_the_screen() {
        let f = fixture();
        let mut h = every_kind_view(&f);
        select(&mut h, BANNER);
        middle(&mut h, "Sound");
        let pcm = std::sync::Arc::new(vec![vec![0i16; 100_000]]);
        h.state_mut()
            .player
            .play("banner".into(), pcm, 22_050, None);
        h.run();
        // Simple and Expert of the same tool keep playing
        switch(&mut h, true);
        switch(&mut h, false);
        assert!(h.state().player.playing().is_some());
        // the Banner sub-tab shows the model: nothing on screen could stop the sound
        middle(&mut h, "Banner");
        assert!(h.state().player.playing().is_none());
    }

    #[test]
    fn flipping_the_shader_sub_tab_keeps_the_mode() {
        let f = fixture();
        let mut h = every_kind_view(&f);
        select(&mut h, MODEL);
        switch(&mut h, true);
        assert!(h.state().expert_views.contains(&View::Model));
        // a model with shaders on its Shader tab has no expert view: simple
        h.state_mut().shader_tab = true;
        select(&mut h, SHADED);
        for _ in 0..50 {
            if h.query_all_by_label("Shader").next().is_some() {
                break;
            }
            h.run();
        }
        assert!(!open(&h).expert);
        // its Model tab is a click on the sub-tab, not on Expert: still simple
        middle(&mut h, "Model");
        assert!(!h.state().shader_tab);
        assert!(!open(&h).expert);
    }

    #[test]
    fn esc_goes_to_simple_first_then_leaves() {
        let f = fixture();
        let mut h = files(&f, 0.25);
        click(&mut h, "NPC_Test.umsbt");
        switch(&mut h, true);
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(!open(&h).expert, "Esc in expert goes to simple");
        h.get_by_label("Text, simple");
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(h.state().open.is_none(), "Esc in simple leaves the view");
    }

    #[test]
    fn simple_shows_the_tools_pane() {
        let f = fixture();
        let mut h = files(&f, 0.25);
        click(&mut h, "NPC_Test.umsbt");
        assert!(!open(&h).expert);
        h.get_by_label("Text, simple");
        // the bar's switch is the one way to the expert view
        assert!(h.query_by_label_contains("Expert view").is_none());
        h.get_by_label("Fits: 1 of 3 lines");
        assert!(h.query_by_label("Page break").is_none());
        // the pane takes the middle's width, beside the explorer
        let search = h.get_by_label("Search files").rect();
        let save = button(&h, "Save").rect();
        assert!(save.left() > search.right(), "{save:?}");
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
            h.query_by_label("Fits: 1 of 3 lines").is_none(),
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
        // its facts list with commas
        h.get_by_label_contains("px, font ");
        h.get_by_label_contains("), limit ");
        // the switch is the one way back to simple: no Close of its own
        assert!(h.query_by_label("Close").is_none());
        switch(&mut h, false);
        assert!(!open(&h).expert);
        h.get_by_label("Text, simple");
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
    fn a_search_hit_from_expert_keeps_the_fold_from_before() {
        let f = fixture();
        let mut h = files(&f, 0.25);
        click(&mut h, "NPC_Test.umsbt");
        switch(&mut h, true);
        assert!(open(&h).folded);
        // another text file from Ctrl K stays expert; Simple brings the explorer back
        let other = "0000/romfs/Script/Talk/NPC_Other.umsbt";
        h.state_mut()
            .choose_hit(crate::state::Hit::File(other.into()));
        h.run();
        assert!(open(&h).expert);
        switch(&mut h, false);
        assert!(!open(&h).folded, "the explorer was open before Expert");
        // a plain file from Ctrl K has no expert view: the explorer comes back at once
        switch(&mut h, true);
        h.state_mut()
            .choose_hit(crate::state::Hit::File("0000/romfs/a.txt".into()));
        h.run();
        assert!(!open(&h).expert);
        assert!(!open(&h).folded, "the explorer was open before Expert");
    }

    #[test]
    fn the_open_file_is_searched_for_once() {
        let f = fixture();
        let mut h = files(&f, 0.25);
        click(&mut h, "NPC_Test.umsbt");
        // the view, the bar and the rail ask for it every frame: found again by its place
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::B);
        h.run();
        let finds = h.state().node_finds.get();
        for _ in 0..5 {
            h.run();
        }
        assert_eq!(h.state().node_finds.get(), finds);
        // another file is searched for
        h.state_mut().files.as_mut().unwrap().selected =
            Some(TALK.replace("NPC_Test", "NPC_Other"));
        h.run();
        assert!(h.state().node_finds.get() > finds);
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
        switch(&mut h, false);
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
    fn a_text_that_does_not_open_shows_simple_and_settles() {
        let f = fixture();
        let mut h = files(&f, 0.25);
        click(&mut h, "NPC_Test.umsbt");
        switch(&mut h, true);
        // the file closes and no longer counts as editable: nothing to show, no error either
        let pane = &mut h.state_mut().texts[0];
        pane.open = None;
        pane.entries.get_mut(TALK).unwrap().class = None;
        // `run` panics on a frame that keeps asking for the next
        h.run();
        assert!(!open(&h).expert);
        assert!(h.query_by_label("Page break").is_none());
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

    #[test]
    fn enter_on_a_row_asks_before_leaving_unsaved_text() {
        let f = fixture();
        let mut h = files(&f, 0.25);
        click(&mut h, "NPC_Test.umsbt");
        switch(&mut h, true);
        type_into(&mut h, Some(EXPERT_EDITOR), "!");
        switch(&mut h, false);
        h.get_all_by_label("NPC_Other.umsbt")
            .find(|n| n.rect().left() < 300.0)
            .unwrap()
            .focus();
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        h.get_by_label("NPC_Test.umsbt has unsaved edits");
        assert_eq!(open(&h).path.as_deref(), Some(TALK));
    }

    /// One 1440 × 900 dark PNG each of a text file simple and expert, to `$CITRUSTOOL_PNG_DIR`
    /// (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_a_text_file_simple_and_expert() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        with_text(&f);
        for (expert, rail, png) in [
            (false, false, "gui-22-stage3-simple.png"),
            (true, false, "gui-22-stage3-expert.png"),
            (false, true, "gui-22-stage3-rail.png"),
        ] {
            let mut state = state_at(&f, "project/");
            state.theme = egui::ThemePreference::Dark;
            state.sync_form();
            state.open_files(Some(TALK.into()));
            state.tick();
            if expert {
                state.expert_views.insert(View::Text);
            }
            if let Some(open) = state.open.as_mut() {
                open.folded = expert || rail;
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

    /// The simple text view at 1440 × 900 dark, a draft with a tag on show, to
    /// `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_simple_text_view() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        with_text(&f);
        let mut state = state_at(&f, "project/");
        state.theme = egui::ThemePreference::Dark;
        state.sync_form();
        state.open_files(Some(TALK.into()));
        state.tick();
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
        if let Some(open) = h.state_mut().text_pane().and_then(|t| t.open.as_mut()) {
            open.set_draft(
                (0, 0),
                "Hello there, {player_nickname}!\nHow are you today?".into(),
            );
        }
        h.run();
        h.render()
            .unwrap()
            .save(dir.join("stage4-text-simple.png"))
            .unwrap();
    }

    /// The text expert's Editor tab at 1440 × 900 dark, a draft with tags, the find bar and the
    /// diff on show, to `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_text_expert_editor() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        with_text(&f);
        let mut state = state_at(&f, "project/");
        state.theme = egui::ThemePreference::Dark;
        state.sync_form();
        state.open_files(Some(TALK.into()));
        state.tick();
        state.expert_views.insert(View::Text);
        if let Some(open) = state.open.as_mut() {
            open.folded = true;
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
        if let Some(pane) = h.state_mut().text_pane() {
            if let Some(open) = pane.open.as_mut() {
                open.set_draft(
                    (0, 0),
                    "Hello there, {player_nickname}!\nHow are you {color:2}today{color:65535}?{page}\nSee you soon."
                        .into(),
                );
            }
            pane.view.diff = true;
            pane.view.find = Some(crate::text::FindBar {
                replace: citrustool_text::search::Replace {
                    pattern: "you".into(),
                    with: "ye".into(),
                    ..Default::default()
                },
                ..Default::default()
            });
        }
        h.run();
        h.render()
            .unwrap()
            .save(dir.join("stage4-text-editor.png"))
            .unwrap();
    }

    /// The text expert's Messages, Source and Languages tabs at 1440 × 900 dark, with an edit,
    /// to `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_text_expert_tables() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        with_text(&f);
        let mut state = state_at(&f, "project/");
        state.theme = egui::ThemePreference::Dark;
        state.sync_form();
        state.open_files(Some(TALK.into()));
        state.tick();
        state.expert_views.insert(View::Text);
        if let Some(open) = state.open.as_mut() {
            open.folded = true;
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
        for (tab, png) in [
            (crate::text::ExpertTab::Messages, "stage4-text-messages.png"),
            (crate::text::ExpertTab::Source, "stage4-text-source.png"),
            (
                crate::text::ExpertTab::Languages,
                "stage4-text-languages.png",
            ),
            (crate::text::ExpertTab::Tags, "stage4-text-tags.png"),
            (crate::text::ExpertTab::Limits, "stage4-text-limits.png"),
            (crate::text::ExpertTab::Format, "stage4-text-format.png"),
        ] {
            if let Some(pane) = h.state_mut().text_pane() {
                if let Some(open) = pane.open.as_mut() {
                    open.set_draft(
                        (0, 0),
                        "Hello there, {player_nickname}!\nHow are you {color:2}today{color:65535}?"
                            .into(),
                    );
                    // a line too wide and a page too long, for the Limits tab
                    open.set_draft(
                        (1, 1),
                        "Adios, adios, adios, adios, adios, adios, adios\na\nb\nc".into(),
                    );
                }
                pane.view.tab = tab;
                pane.view.sort = (crate::text::Column::Size, true);
                pane.view.tag_selected = Some((0, 3));
            }
            h.run();
            h.render().unwrap().save(dir.join(png)).unwrap();
        }
    }

    /// The texture and layout experts at 1024 × 700 dark, to `$CITRUSTOOL_PNG_DIR` (needs a GPU;
    /// run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_texture_and_layout_experts_small() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        every_kind(&f);
        for (path, tool, png) in [
            (
                TEXTURE,
                View::Texture,
                "gui-33-stage3-texture-expert-1024.png",
            ),
            (LAYOUT, View::Layout, "gui-33-stage3-layout-expert-1024.png"),
        ] {
            let mut state = state_at(&f, "project/");
            state.theme = egui::ThemePreference::Dark;
            state.sync_form();
            state.open_files(Some(path.into()));
            state.tick();
            state.expert_views.insert(tool);
            let mut h = egui_kittest::Harness::builder()
                .with_size(egui::vec2(1024.0, 700.0))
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
