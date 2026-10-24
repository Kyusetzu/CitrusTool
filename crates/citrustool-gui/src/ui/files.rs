//! The Files sub-module: a project's files with what changed since unpacking, and the selected
//! file's facts. Its right pane is where a sub-tool will later open a file it can edit.

use eframe::egui::{self, FontFamily, RichText, Ui};

use super::outlined;
use crate::state::{Form, GuiState};
use crate::theme::{MEDIUM, Palette};
use citrustool::front::files::{FileNode, FileState};

/// The project's files, read in the background when the view opens.
pub(super) fn files(ui: &mut Ui, p: &Palette, state: &mut GuiState) {
    let Some(Form::Build(request)) = &state.form else {
        return;
    };
    let project = request.project.clone();
    let idle = state.running().is_none();
    let ours = state.files.as_ref().is_some_and(|f| f.project == project);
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
        return;
    }
    if !ours {
        // a view read for another project is never shown; this one is read now
        if idle {
            state.load_files();
        }
        if !state.files.as_ref().is_some_and(|f| f.project == project) {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(if idle {
                    "Reading the project's files…"
                } else {
                    "Waiting for the running action to end…"
                });
            });
            return;
        }
    }
    let Some(view) = state.files.as_mut() else {
        return;
    };
    let mut refresh = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new("Files").family(FontFamily::Name(MEDIUM.into())));
        ui.add_space(12.0);
        ui.checkbox(&mut view.only_changes, "Show only changes");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add_enabled(idle, outlined(p, "Refresh"))
                .on_hover_text("Read the project's files again")
                .clicked()
            {
                refresh = true;
            }
        });
    });
    ui.add_space(8.0);
    let view = &*view;
    let tree = if view.only_changes {
        &view.changes
    } else {
        &view.tree
    };
    let mut chosen = None;
    ui.columns(2, |columns| {
        egui::ScrollArea::vertical()
            .id_salt("files-tree")
            .auto_shrink([false, true])
            .show(&mut columns[0], |ui| {
                if tree.is_empty() {
                    ui.label(
                        RichText::new("Nothing changed since unpacking.")
                            .color(p.on_surface_variant),
                    );
                }
                for node in tree {
                    tree_row(ui, p, node, view.selected.as_deref(), &mut chosen);
                }
            });
        let selected = view
            .selected
            .as_deref()
            .and_then(|path| find(&view.tree, path));
        details(&mut columns[1], p, &project, selected);
    });
    if let Some(path) = chosen
        && let Some(view) = state.files.as_mut()
    {
        view.selected = Some(path);
    }
    if refresh {
        state.refresh_files();
    }
}

/// One row of the tree: a folder (expanded when it holds changes) or a file with its state.
fn tree_row(
    ui: &mut Ui,
    p: &Palette,
    node: &FileNode,
    selected: Option<&str>,
    chosen: &mut Option<String>,
) {
    if node.dir {
        egui::CollapsingHeader::new(&node.name)
            .id_salt(("files", &node.path))
            .default_open(node.state != FileState::Unchanged)
            .show(ui, |ui| {
                for child in &node.children {
                    tree_row(ui, p, child, selected, chosen);
                }
            });
        return;
    }
    ui.horizontal(|ui| {
        let response = ui.selectable_label(selected == Some(node.path.as_str()), &node.name);
        if response.clicked() {
            *chosen = Some(node.path.clone());
        }
        if let Some(word) = node.state.word() {
            let colour = match node.state {
                FileState::Removed => p.warn,
                _ => p.on_surface_variant,
            };
            ui.label(RichText::new(word).small().color(colour));
        }
    });
}

/// The selected file: where it is, how big, what changed, and what a build or mod does with it.
fn details(ui: &mut Ui, p: &Palette, project: &std::path::Path, node: Option<&FileNode>) {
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
    let mut facts = Vec::new();
    if let Some(size) = node.size {
        facts.push(citrustool::deliver::size_text(size));
    }
    facts.push(node.state.word().unwrap_or("unchanged").to_string());
    ui.label(facts.join(" · "));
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
    let on_disk = project.join(&node.path);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(on_disk.exists(), outlined(p, "Show in folder"))
            .clicked()
        {
            super::editor::show_in_folder(&on_disk);
        }
    });
}

/// The node at `path` in `tree`.
fn find<'a>(tree: &'a [FileNode], path: &str) -> Option<&'a FileNode> {
    tree.iter().find_map(|node| {
        if node.path == path {
            Some(node)
        } else {
            find(&node.children, path)
        }
    })
}
