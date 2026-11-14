//! The middle of the file view: the open file in the tool that shows it, or, with no file
//! chosen, what the project holds. Today it shows the per-file pane of each tool; its simple and
//! expert views come next.

use eframe::egui::{RichText, Ui};

use super::files::{details, find, is_module, module_export};
use super::{outlined, palette};
use crate::state::GuiState;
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
    let elf_allowed = state.elf_allowed;
    let mut to_ghidra = false;
    let mut module_to = None;
    let node = selected
        .as_deref()
        .and_then(|path| state.files.as_ref().and_then(|v| find(&v.tree, path)))
        .cloned();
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

/// The tool that shows the file at `path`, as [`view`] picks its pane.
pub(super) fn tool_of(state: &GuiState, project: &std::path::Path, path: &str) -> View {
    let Some(v) = state.files.as_ref() else {
        return View::Bytes;
    };
    let pane = state.texts.iter().find(|t| t.project == project);
    let shader = find(&v.tree, path)
        .and_then(|n| n.kind.as_ref())
        .is_some_and(|k| k.category == Category::Shader);
    if path.ends_with("/exefs/code.bin") || is_module(path) {
        View::Code
    } else if v.layout_files.contains(path) {
        View::Layout
    } else if !super::text::members_of(pane, path).is_empty()
        && !v.texture_files.contains(path)
        && !v.model_files.contains(path)
    {
        View::Text
    } else if shader
        || v.model_files.contains(path)
        || (v.support_files.contains(path) && !v.texture_files.contains(path))
        || path.ends_with("/exefs/banner.bin")
    {
        View::Model
    } else if v.texture_files.contains(path) || path.ends_with("/exefs/icon.bin") {
        View::Texture
    } else if v.plain_files.contains(path) {
        View::Plain
    } else if v.audio_files.contains(path) {
        View::Audio
    } else if pane.is_some_and(|t| t.entry(path).is_some()) {
        View::Text
    } else {
        View::Bytes
    }
}

/// No file chosen: where to choose one, and what the project holds.
fn nothing_chosen(ui: &mut Ui, p: &crate::theme::Palette, state: &GuiState) {
    let Some(view) = state.files_here() else {
        return;
    };
    ui.label("Choose a file on the left.");
    ui.add_space(8.0);
    let files = citrustool::front::files::flatten(&view.tree)
        .into_iter()
        .filter(|n| !n.dir)
        .count();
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
