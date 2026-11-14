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
        // a file inside an archive shows under its archive
        if let Some((archive, _)) = path.split_once(citrustool_text::project::IN_ARCHIVE) {
            view.selected = Some(archive.to_string());
            pane.member = Some(path.clone());
            pane.archive_text = true;
        } else {
            view.selected = Some(path);
        }
    }
    // a file the text pane saved is changed now
    let saved = state
        .texts
        .iter_mut()
        .find(|t| t.project == project)
        .and_then(|t| t.saved.take());
    if let (Some(path), Some(view)) = (saved, state.files.as_mut())
        && crate::text::mark_saved(&mut view.tree, &path)
    {
        view.changes = citrustool::front::files::changes_only(&view.tree);
        view.changed = citrustool::front::files::changed_count(&view.tree);
    }
}

/// The rows of `tree` with the open file highlighted; a click opens a file (after the leave
/// question of unsaved text), a double-click also its expert window.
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
            show: view.show,
            open_all: searching,
            expert: std::cell::RefCell::new(false),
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
        open_expert = rows.expert.into_inner();
    }
    if let Some(path) = chosen {
        choose(state, project, &path, open_expert);
    }
}

/// Opens `path` in the file view, asking first about unsaved text; `expert` also opens its
/// expert window (as a double-click does).
fn choose(state: &mut GuiState, project: &std::path::Path, path: &str, open_expert: bool) {
    let ask = state
        .texts
        .iter_mut()
        .find(|t| t.project == project)
        .is_some_and(|pane| pane.ask_before(path));
    let has = |set: fn(&crate::state::FilesView) -> &std::collections::BTreeSet<String>| {
        state.files.as_ref().is_some_and(|v| set(v).contains(path))
    };
    let texture = has(|v| &v.texture_files);
    let audio = has(|v| &v.audio_files);
    let model = has(|v| &v.model_files);
    let layout = has(|v| &v.layout_files);
    if !ask && let Some(view) = state.files.as_mut() {
        view.selected = Some(path.to_string());
    }
    // not while the leave question waits: the window would show the file being left
    if !open_expert || ask {
        return;
    }
    open_expert_window(state, project, path, model, layout, texture, audio);
}

/// Opens the expert window of the file at `path`.
fn open_expert_window(
    state: &mut GuiState,
    project: &std::path::Path,
    path: &str,
    model: bool,
    layout: bool,
    texture: bool,
    audio: bool,
) {
    if model {
        let threads = state.model_threads;
        if let Some(pane) = state.model_pane() {
            pane.choose(path, threads);
            pane.expert = true;
        }
    } else if layout {
        if let Some(pane) = state.layout_pane() {
            pane.choose(path);
            pane.expert = true;
        }
    } else if texture {
        if let Some(pane) = state.texture_pane() {
            pane.choose(path);
            pane.expert = true;
        }
    } else if audio {
        if let Some(pane) = state.audio_pane() {
            pane.choose(path);
            pane.expert = true;
        }
    } else if let Some(pane) = state.texts.iter_mut().find(|t| t.project == project) {
        pane.expert = true;
    }
}

/// Opens the expert window of the open file, as a double-click on its row does; false when it
/// has none.
pub(super) fn open_expert(state: &mut GuiState, project: &std::path::Path, path: &str) -> bool {
    let Some(view) = state.files.as_ref() else {
        return false;
    };
    let model = view.model_files.contains(path);
    let layout = view.layout_files.contains(path);
    let texture = view.texture_files.contains(path) || layout;
    let audio = view.audio_files.contains(path);
    let text = super::text::editable_text(state.texts.iter().find(|t| t.project == project), path);
    if !(model || texture || audio || text) {
        return false;
    }
    open_expert_window(state, project, path, model, layout, texture, audio);
    true
}

/// Whether the expert window of the file at `path` is open.
pub(super) fn expert_open(state: &mut GuiState, project: &std::path::Path, path: &str) -> bool {
    let Some(view) = state.files.as_ref() else {
        return false;
    };
    let model = view.model_files.contains(path);
    let layout = view.layout_files.contains(path);
    let texture = view.texture_files.contains(path);
    let audio = view.audio_files.contains(path);
    if model {
        state.model_pane().is_some_and(|p| p.expert)
    } else if layout {
        state.layout_pane().is_some_and(|p| p.expert)
    } else if texture {
        state.texture_pane().is_some_and(|p| p.expert)
    } else if audio {
        state.audio_pane().is_some_and(|p| p.expert)
    } else {
        state.texts.iter().any(|t| t.project == project && t.expert)
    }
}

/// Closes the expert window of the file at `path`.
pub(super) fn close_expert(state: &mut GuiState, project: &std::path::Path, path: &str) {
    let Some(view) = state.files.as_ref() else {
        return;
    };
    let model = view.model_files.contains(path);
    let layout = view.layout_files.contains(path);
    let texture = view.texture_files.contains(path);
    let audio = view.audio_files.contains(path);
    if model {
        if let Some(pane) = state.model_pane() {
            pane.expert = false;
        }
    } else if layout {
        if let Some(pane) = state.layout_pane() {
            pane.expert = false;
        }
    } else if texture {
        if let Some(pane) = state.texture_pane() {
            pane.expert = false;
        }
    } else if audio {
        if let Some(pane) = state.audio_pane() {
            pane.expert = false;
        }
    } else if let Some(pane) = state.texts.iter_mut().find(|t| t.project == project) {
        pane.expert = false;
    }
}

/// The tag the tree gives the file at `path` ("Dialogue", "Model"), if any.
pub(super) fn word_of(state: &GuiState, project: &std::path::Path, path: &str) -> Option<String> {
    let view = state.files.as_ref()?;
    let node = find(&view.tree, path)?;
    let rows = Rows {
        pane: state.texts.iter().find(|t| t.project == project),
        textures: &view.texture_files,
        layouts: &view.layout_files,
        audio: &view.audio_files,
        models: &view.model_files,
        show: None,
        open_all: false,
        expert: std::cell::RefCell::new(false),
    };
    rows.word(node)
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

/// What tree rows need: the text pane's class words, and the category filter.
struct Rows<'a> {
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
    /// Every folder open: the tree is a search's result.
    open_all: bool,
    /// Set by a double-click on an editable text file.
    expert: std::cell::RefCell<bool>,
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
        let Some(show) = self.show else {
            return true;
        };
        if node.dir {
            node.children.iter().any(|c| self.shows(c))
        } else {
            // an archive with a layout holds images too, a banner a model and a sound
            self.held(node).or(node.kind.as_ref().map(|k| k.category)) == Some(show)
                || (show == Category::Texture && self.textures.contains(&node.path))
                || (show == Category::Model && self.models.contains(&node.path))
                || (show == Category::Sound && self.audio.contains(&node.path))
        }
    }
}

/// "Model files": a filter choice.
pub(super) fn files_of(category: Category) -> String {
    format!("{} files", category.label())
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
    if node.dir {
        // a search's folders start open under ids of their own, so the tree's own folders stay
        // as they were
        let salt = if rows.open_all {
            "files-search"
        } else {
            "files"
        };
        egui::CollapsingHeader::new(&node.name)
            .id_salt((salt, &node.path))
            .default_open(rows.open_all || node.state != FileState::Unchanged)
            .show(ui, |ui| {
                for child in &node.children {
                    tree_row(ui, p, child, selected, chosen, rows);
                }
            });
        return;
    }
    ui.horizontal(|ui| {
        let response = ui.selectable_label(selected == Some(node.path.as_str()), &node.name);
        if response.clicked() || response.double_clicked() {
            *chosen = Some(node.path.clone());
        }
        // a double-click on an editable text or texture file opens its expert window
        let layout = rows.layouts.contains(&node.path);
        let texture = rows.textures.contains(&node.path) || layout;
        let audio = rows.audio.contains(&node.path);
        let model = rows.models.contains(&node.path);
        if response.double_clicked()
            && (texture || audio || model || super::text::editable_text(rows.pane, &node.path))
        {
            *rows.expert.borrow_mut() = true;
        }
        if let Some(word) = rows.word(node) {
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
        ui.label(format!("{} · {}", kind.category.label(), kind.describe()));
        // the panes above took all a tool can open
        if !node.dir {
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
