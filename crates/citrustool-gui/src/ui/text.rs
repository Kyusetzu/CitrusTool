//! CitrusTool-Text's views: the Text card (search, export, import) and the text pane of the
//! Files view (a file's messages, the editor and the fit preview).

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Frame, Margin, RichText, TextFormat, Ui,
    text::LayoutJob,
};

use super::editor::{Pick, action_head, card as card_frame, main_action, output_row, path_row};
use crate::icons::Icon;
use crate::look::Tokens;
use crate::scheme::Roles;
use crate::state::{GuiState, Status};
use crate::text::{Leave, TextPane, TextTask};
use crate::theme::MEDIUM;
use crate::widgets::{self, MarkGround};
use citrustool::front::text::count;

/// The Text card of a project: search, export or import its text.
pub(super) fn card(ui: &mut Ui, roles: &Roles, state: &mut GuiState) {
    let t = crate::look::of(ui);
    let idle = state.running().is_none();
    let browse_dir = state.listing.dir.clone();
    let project = state.text_project();
    let Some(pane) = state.text_pane() else {
        card_frame(ui, roles, |ui| {
            action_head(ui, roles, "Text", "This project's text cannot be read.");
        });
        return;
    };
    let profile = pane.text.profile;
    let classes: Vec<(String, String)> = {
        let mut seen: Vec<(String, String)> = Vec::new();
        for class in pane.entries.values().filter_map(|e| e.class.as_ref()) {
            if class.editable && !seen.iter().any(|(id, _)| *id == class.id) {
                seen.push((class.id.clone(), class.label.clone()));
            }
        }
        seen
    };
    let parts = profile.parts.clone();
    let files = pane.entries.values().filter(|e| e.editable()).count();
    let mut run = false;
    let mut apply = false;
    let mut open_hit = None;
    let card = &mut state.text_card;
    card_frame(ui, roles, |ui| {
        action_head(
            ui,
            roles,
            "Text",
            &format!(
                "Search, export or import the game text: {} ({}).",
                count(files, "text file", "text files"),
                profile.name
            ),
        );
        let tasks = [
            (TextTask::Search, "Search"),
            (TextTask::Export, "Export"),
            (TextTask::Import, "Import"),
            (TextTask::Check, "Check"),
        ];
        widgets::segmented(ui, &t, &tasks, &mut card.task);
        ui.add_space(10.0);
        super::card_fields(ui, "text-fields", |ui| {
            match card.task {
                TextTask::Search => {
                    let label = ui.label("Find");
                    let field = ui
                        .add(super::tall_text_input(
                            egui::TextEdit::singleline(&mut card.query)
                                .hint_text("words or {tags}")
                                .desired_width(f32::INFINITY),
                        ))
                        .labelled_by(label.id);
                    run |= field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.end_row();
                }
                TextTask::Export => {
                    let (_, entered) = output_row(ui, &mut card.export_output, &browse_dir, true);
                    run |= entered;
                    super::no_label(ui);
                    ui.checkbox(&mut card.export_replace, "Replace if it exists");
                    ui.end_row();
                    let label = ui.label("Only this file");
                    ui.add(super::tall_text_input(
                        egui::TextEdit::singleline(&mut card.export_file)
                            .hint_text("its path in the project; empty: every file")
                            .desired_width(f32::INFINITY),
                    ))
                    .labelled_by(label.id);
                    ui.end_row();
                }
                TextTask::Check => {}
                TextTask::Import => {
                    path_row(
                        ui,
                        "CSV",
                        &mut card.csv,
                        &browse_dir,
                        Pick::File,
                        "a CSV made by Export",
                    );
                }
            }
            if card.task != TextTask::Import {
                let kind_label = ui.label("Kind");
                let current = card
                    .class
                    .as_ref()
                    .and_then(|id| classes.iter().find(|(c, _)| c == id))
                    .map_or("All kinds", |(_, label)| label.as_str())
                    .to_string();
                // one row for both, so the hits below keep their room
                super::editor::field_row(ui, |ui| {
                    let width = ((ui.available_width() - 110.0) / 2.0).clamp(80.0, 150.0);
                    widgets::select(ui, &t, "text-class", &current, width, |ui| {
                        ui.selectable_value(&mut card.class, None, "All kinds");
                        for (id, label) in &classes {
                            ui.selectable_value(&mut card.class, Some(id.clone()), label);
                        }
                    })
                    .labelled_by(kind_label.id);
                    if card.task != TextTask::Search {
                        return;
                    }
                    ui.add_space(8.0);
                    let part_label = ui.label("Language");
                    let current = card
                        .part
                        .map_or("All".to_string(), |i| profile.part_name(i));
                    widgets::select(ui, &t, "text-part", &current, width, |ui| {
                        ui.selectable_value(&mut card.part, None, "All");
                        for (i, name) in parts.iter().enumerate() {
                            ui.selectable_value(&mut card.part, Some(i), name);
                        }
                    })
                    .labelled_by(part_label.id);
                });
                ui.end_row();
            }
            if card.task == TextTask::Search {
                super::no_label(ui);
                ui.checkbox(&mut card.markup, "Match tags too (search the markup)");
                ui.end_row();
            }
        });
        ui.add_space(8.0);
        // with a field focused the window leaves Ctrl+Enter to the card
        if ui.ctx().text_edit_focused()
            && ui.input_mut(|i| {
                i.consume_shortcut(&egui::KeyboardShortcut::new(
                    egui::Modifiers::COMMAND,
                    egui::Key::Enter,
                ))
            })
        {
            run = true;
        }
        let (label, hint) = match card.task {
            TextTask::Search => ("Search", shortcut!("Search the text (", "+Enter)")),
            TextTask::Check => (
                "Check",
                shortcut!("Find lines too wide and files too large (", "+Enter)"),
            ),
            TextTask::Export => ("Export", shortcut!("Write the CSV (", "+Enter)")),
            TextTask::Import => (
                "Check",
                shortcut!("Show what the import changes (", "+Enter)"),
            ),
        };
        if main_action(ui, label, hint, idle) {
            run = true;
        }
        ui.add_space(10.0);
        match card.task {
            TextTask::Check => {
                if let Some((_, report, unreadable)) = card.checked.as_ref() {
                    if *unreadable {
                        ui.label(
                            RichText::new("Some files could not be read.").color(roles.warning),
                        );
                    }
                    egui::ScrollArea::vertical()
                        .id_salt("text-check")
                        .show(ui, |ui| {
                            ui.add(egui::Label::new(RichText::new(report).small()).wrap());
                        });
                }
            }
            TextTask::Search => {
                if let Some((_, hits, summary)) = card
                    .hits
                    .as_ref()
                    .filter(|(p, _, _)| Some(p) == project.as_ref())
                {
                    ui.label(
                        RichText::new(format!(
                            "{} in {}",
                            count(summary.hits, "hit", "hits"),
                            count(summary.files, "file", "files")
                        ))
                        .color(roles.on_surface_variant),
                    );
                    ui.spacing_mut().item_spacing.y = 2.0;
                    egui::ScrollArea::vertical()
                        .id_salt("text-hits")
                        .max_height(320.0)
                        .auto_shrink([false, true])
                        .show_rows(ui, t.size.tree_row, hits.len(), |ui, range| {
                            for hit in &hits[range] {
                                let name = hit.path.rsplit('/').next().unwrap_or(&hit.path);
                                let text = format!(
                                    "{}, {name}, {} #{} {} - {}",
                                    hit.class_label,
                                    profile.part_name(hit.part),
                                    hit.index,
                                    hit.label.as_deref().unwrap_or(""),
                                    hit.line
                                );
                                if widgets::dense_row(ui, &t, &text, None, false).clicked() {
                                    open_hit = Some(hit.clone());
                                }
                            }
                        });
                }
            }
            TextTask::Export => {
                if let Some((_, line)) = card
                    .exported
                    .as_ref()
                    .filter(|(p, _)| Some(p) == project.as_ref())
                {
                    ui.label(RichText::new(line).color(roles.success));
                }
            }
            TextTask::Import => {
                if let Some((_, csv, report, applied)) = card
                    .import
                    .as_ref()
                    .filter(|(p, ..)| Some(p) == project.as_ref())
                {
                    let tone = if report.errors.is_empty() {
                        roles.success
                    } else {
                        roles.warning
                    };
                    let head = if *applied {
                        format!("{} written", count(report.written.len(), "file", "files"))
                    } else {
                        format!(
                            "{} change",
                            count(report.changed.len(), "message", "messages")
                        )
                    };
                    ui.label(RichText::new(head).color(tone));
                    egui::ScrollArea::vertical()
                        .id_salt("text-import")
                        .max_height(240.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            for error in &report.errors {
                                ui.label(
                                    RichText::new(format!("Line {}: {}", error.line, error.what))
                                        .color(roles.warning),
                                );
                            }
                            for path in &report.skipped_files {
                                ui.label(
                                    RichText::new(format!(
                                        "Not written: {path} (a row has an error)"
                                    ))
                                    .color(roles.warning),
                                );
                            }
                            for warning in &report.warnings {
                                ui.label(RichText::new(warning).color(roles.on_surface_variant));
                            }
                        });
                    let ready = !*applied && !report.changed.is_empty() && *csv == card.csv.trim();
                    if ready {
                        ui.add_space(6.0);
                        let response = ui.add_enabled(idle, widgets::filled(&t, "Apply"));
                        if response
                            .on_hover_text("Write the files whose rows have no errors")
                            .clicked()
                        {
                            apply = true;
                        }
                    }
                }
            }
        }
    });
    if run {
        state.run_text_card();
    }
    if apply {
        state.text_import(true);
    }
    if let Some(hit) = open_hit {
        state.open_hit(&hit);
    }
}

/// The class word a Files tree row shows for a text file.
pub(super) fn tree_word(pane: Option<&TextPane>, path: &str) -> Option<String> {
    let entry = pane?.entry(path)?;
    entry.class.as_ref().map(|c| c.label.clone())
}

/// Whether `path` is a text file the text pane edits: its tree word becomes the blue text tag.
pub(super) fn editable_text(pane: Option<&TextPane>, path: &str) -> bool {
    pane.and_then(|pane| pane.entry(path))
        .is_some_and(citrustool_text::project::TextEntry::editable)
}

/// The editable text files inside the archive at `path`.
/// Whether the file is a flow: by its extension, or by its class (a flow under another name).
fn is_flow(path: &str, entry: &citrustool_text::project::TextEntry) -> bool {
    path.to_ascii_lowercase().ends_with(".msbf")
        || entry.class.as_ref().is_some_and(|c| c.id == "flow")
}

pub(super) fn members_of(pane: Option<&TextPane>, path: &str) -> Vec<String> {
    let prefix = format!("{path}{}", citrustool_text::project::IN_ARCHIVE);
    pane.map_or(Vec::new(), |pane| {
        pane.entries
            .range(prefix.clone()..)
            .take_while(|(k, _)| k.starts_with(&prefix))
            .filter(|(k, e)| {
                e.editable() || is_flow(k, e) || k.to_ascii_lowercase().ends_with(".rst")
            })
            .map(|(k, _)| k.clone())
            .collect()
    })
}

/// Whether the archive at `path` holds editable text.
pub(super) fn holds_text(pane: Option<&TextPane>, path: &str) -> bool {
    !members_of(pane, path).is_empty()
}

/// The text files of an archive: a list to choose from, and the one chosen.
pub(super) fn archive_pane(
    ui: &mut Ui,
    roles: &Roles,
    state: &mut GuiState,
    path: &str,
    members: &[String],
) -> bool {
    let Some(pane) = state.text_pane() else {
        return false;
    };
    ui.label(
        RichText::new(path.rsplit('/').next().unwrap_or(path))
            .family(FontFamily::Name(MEDIUM.into())),
    );
    ui.label(
        RichText::new(count(
            members.len(),
            "text file inside",
            "text files inside",
        ))
        .color(roles.on_surface_variant)
        .small(),
    );
    let t = crate::look::of(ui);
    let current = pane.member.clone().filter(|m| members.contains(m));
    let mut chosen = None;
    let spacing = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 2.0);
    egui::ScrollArea::vertical()
        .id_salt("archive-text-files")
        .max_height(120.0)
        .show(ui, |ui| {
            for member in members {
                let top = citrustool_archive::address::top(member);
                let name = member
                    .strip_prefix(top)
                    .and_then(|m| m.strip_prefix(citrustool_text::project::IN_ARCHIVE))
                    .unwrap_or(member.as_str());
                let on = current.as_ref() == Some(member);
                if widgets::dense_row(ui, &t, name, None, on).clicked() {
                    chosen = Some(member.clone());
                }
            }
        });
    ui.spacing_mut().item_spacing.y = spacing;
    if let Some(member) = chosen
        && !pane.ask_before(&member)
    {
        pane.member = Some(member);
    }
    super::rule(ui);
    let open = state.text_pane().and_then(|pane| pane.member.clone());
    match open.filter(|m| members.contains(m)) {
        Some(member) => self::pane(ui, roles, state, &member),
        None => {
            // from another archive: no file of this one is open to ask it
            if let Some(pane) = state.text_pane()
                && let Some(target) = pane.leave.clone()
            {
                leave_block(ui, roles, pane, &target);
            }
            ui.label(RichText::new("Choose a file above.").color(roles.on_surface_variant));
            true
        }
    }
}

/// The selected text file in the Files view's right column. Returns false when `path` is not a
/// text file (the plain details show instead).
pub(super) fn pane(ui: &mut Ui, roles: &Roles, state: &mut GuiState, path: &str) -> bool {
    let Some(pane) = state.text_pane() else {
        return false;
    };
    let Some(entry) = pane.entry(path).cloned() else {
        return false;
    };
    let label = entry
        .class
        .as_ref()
        .map_or("Text file", |c| c.label.as_str());
    let name = path.rsplit('/').next().unwrap_or(path).to_string();
    if is_flow(path, &entry) {
        super::at_least(ui, "flow", egui::vec2(300.0, 460.0), |ui| {
            super::flow::pane(ui, roles, pane, path);
        });
        return true;
    }
    if path.to_ascii_lowercase().ends_with(".rst") {
        super::flow::plain(ui, roles, pane, path);
        return true;
    }
    if !entry.editable() {
        ui.label(RichText::new(&name).family(FontFamily::Name(MEDIUM.into())));
        ui.label(RichText::new(path).color(roles.on_surface_variant).small());
        ui.label(format!(
            "{label}, {}",
            citrustool::deliver::size_text(entry.size)
        ));
        ui.add_space(6.0);
        ui.label(RichText::new("Shown, not edited.").color(roles.on_surface_variant));
        return true;
    }
    pane.choose(path);
    if let Some(target) = pane.leave.clone() {
        leave_block(ui, roles, pane, &target);
    }
    if let Some((failed, why)) = pane.load_error.clone().filter(|(f, _)| f == path) {
        ui.label(RichText::new(&name).family(FontFamily::Name(MEDIUM.into())));
        ui.label(RichText::new(format!("This file cannot be read: {why}")).color(roles.warning));
        let _ = failed;
        return true;
    }
    let profile = pane.text.profile;
    let Some(open) = pane.open.as_ref().filter(|o| o.path == path) else {
        // the open file is another one, kept until its edits are saved or discarded
        return true;
    };
    let parts = open.file.parts.len();
    let names: Vec<String> = (0..parts).map(|i| profile.part_name(i)).collect();
    super::at_least(ui, "text-simple", MIN, |ui| {
        let room = ui.available_size();
        let gap = crate::look::SIZE.gap;
        let list_width = (room.x * 0.3).clamp(180.0, 300.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            let list = egui::vec2(list_width, room.y);
            super::tool_card(ui, roles.surface_container_low, list, |ui| {
                message_list(ui, roles, pane);
            });
            ui.vertical(|ui| {
                egui::ScrollArea::vertical()
                    .id_salt("text-simple-editor")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if parts > 1 {
                            language_chips(ui, pane, &names);
                            ui.add_space(8.0);
                        }
                        editor(ui, roles, pane);
                    });
            });
        });
    });
    true
}

/// "The open file has unsaved edits": Save, Discard or Cancel before another file opens.
pub(super) fn leave_block(ui: &mut Ui, roles: &Roles, pane: &mut TextPane, target: &str) {
    let open = pane
        .open
        .as_ref()
        .map(|o| o.path.clone())
        .unwrap_or_default();
    let open_name = open.rsplit('/').next().unwrap_or(&open).to_string();
    let target_name = target.rsplit('/').next().unwrap_or(target).to_string();
    let mut answer = None;
    let t = crate::look::of(ui);
    super::section_card(ui, t.roles.surface_container_high, |ui| {
        ui.label(
            RichText::new(format!("{open_name} has unsaved edits"))
                .color(roles.warning)
                .family(FontFamily::Name(MEDIUM.into())),
        );
        ui.label(format!("Save them before opening {target_name}?"));
        ui.horizontal(|ui| {
            if ui.add(widgets::filled(&t, "Save")).clicked() {
                answer = Some(Leave::Save);
            }
            if ui.add(widgets::tonal(&t, "Discard")).clicked() {
                answer = Some(Leave::Discard);
            }
            if ui.add(widgets::text(&t, "Cancel")).clicked() {
                answer = Some(Leave::Stay);
            }
        });
    });
    ui.add_space(8.0);
    if let Some(answer) = answer {
        pane.answer_leave(answer);
    }
}

/// The languages of the file as chips, the chosen one with its check.
pub(super) fn language_chips(ui: &mut Ui, pane: &mut TextPane, names: &[String]) {
    let t = crate::look::of(ui);
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let mut chosen = None;
    ui.horizontal_wrapped(|ui| {
        for (i, name) in names.iter().enumerate() {
            let selected = open.part == i;
            let chip = widgets::filter_chip(&t, name, selected);
            if ui.add(chip).clicked() && !selected {
                chosen = Some(i);
            }
        }
    });
    if let Some(part) = chosen {
        open.part = part;
        let count = open.file.parts[part].messages.len();
        open.index = open.index.min(count.saturating_sub(1));
    }
}

/// The messages of the selected language: how many, a filter, then each with its label (muted)
/// over its first line.
fn message_list(ui: &mut Ui, roles: &Roles, pane: &mut TextPane) {
    let text = pane.text.clone();
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let t = crate::look::of(ui);
    let id = Some(egui::Id::unique("text-message-filter"));
    let hint = "Find a message";
    widgets::named_search_pill(ui, &t, &mut open.filter, hint, None, id, "Find");
    let count = open.file.parts[open.part].messages.len();
    let mut head = match count {
        1 => "1 message in this file".to_string(),
        n => format!("{n} messages in this file"),
    };
    let unsaved = open.unsaved();
    if unsaved > 0 {
        head.push_str(&format!(", {unsaved} unsaved"));
    }
    ui.add_space(4.0);
    ui.label(
        RichText::new(head)
            .color(roles.on_surface_variant)
            .family(FontFamily::Name(MEDIUM.into())),
    );
    ui.add_space(4.0);
    let visible = open.visible(&text).to_vec();
    let row = t.size.list_row;
    let mut chosen = None;
    ui.spacing_mut().item_spacing.y = 2.0;
    egui::ScrollArea::vertical()
        .id_salt(("text-messages", &open.path, open.part))
        .auto_shrink([false, false])
        .show_rows(ui, row, visible.len(), |ui, range| {
            for &i in &visible[range] {
                let label = open.file.parts[open.part].labels[i]
                    .clone()
                    .unwrap_or_else(|| format!("#{i}"));
                let first = open.preview(&text, i);
                let changed = open.changed(i);
                if message_row(ui, &t, &label, &first, changed, open.index == i).clicked() {
                    chosen = Some(i);
                }
            }
        });
    if visible.is_empty() {
        ui.label(RichText::new("No message matches.").color(roles.on_surface_variant));
    }
    if let Some(i) = chosen {
        open.index = i;
    }
}

/// One message in the list: its label in muted monospace, the mark "changed" beside it when
/// edited, and its first line below; the chosen one on the secondary container.
fn message_row(
    ui: &mut Ui,
    t: &Tokens,
    label: &str,
    first: &str,
    changed: bool,
    selected: bool,
) -> egui::Response {
    let r = &t.roles;
    let enabled = ui.is_enabled();
    let size = egui::vec2(ui.available_width(), t.size.list_row);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let mark = if changed { ", changed" } else { "" };
    let name = format!("{label}  {first}{mark}");
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::accesskit::Role::Button, enabled, selected, &name)
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let content = widgets::paint_dense_row(ui, t, &response, rect, selected, t.radius.card);
    let quiet = if selected {
        content
    } else {
        r.on_surface_variant
    };
    let inner = rect.shrink2(egui::vec2(12.0, 8.0));
    let note = "changed";
    let mark_width = widgets::mark_width(ui, t, note);
    let room = inner.width() - if changed { mark_width + 8.0 } else { 0.0 };
    let small = FontId::monospace(t.type_scale.body_small.size);
    let top = widgets::one_line(ui.painter(), label, small, room);
    let font = t.type_scale.body_medium.font();
    let low = widgets::one_line(ui.painter(), first, font, inner.width());
    let (head, low_at) = (
        inner.left_top(),
        egui::pos2(inner.left(), inner.bottom() - low.size().y),
    );
    if changed {
        let right = egui::pos2(inner.right(), inner.top() + top.size().y / 2.0);
        let ground = MarkGround::Filled(r.tertiary_container);
        let id = response.id.with("changed");
        widgets::mark(ui, t, id, right, note, ground, r.on_tertiary_container);
    }
    ui.painter().galley(head, top, quiet);
    ui.painter().galley(low_at, low, content);
    response
}

/// The line under the editor that says what the marks are.
pub(super) const CODES: &str =
    "The grey marks are the game's own codes. They stay where they are; you write around them.";

/// The room the simple view needs; a smaller window scrolls it.
const MIN: egui::Vec2 = egui::vec2(560.0, 240.0);

/// The id of the simple editor of a message.
pub(super) fn editor_id(path: &str, part: usize, index: usize) -> egui::Id {
    super::text_editor::editor_id(("text-editor", path, part, index))
}

/// The text box preview's paper and ink: the light theme's in both themes, as the game draws its
/// dark text (and the colours of its MSBP) on a light box.
fn paper(ui: &Ui) -> Tokens {
    crate::look::tokens(crate::look::seed(ui.ctx()), egui::Theme::Light)
}

/// The selected message's label, the chip editor, the text box preview with the fit, and the
/// buttons.
fn editor(ui: &mut Ui, roles: &Roles, pane: &mut TextPane) {
    let text = pane.text.clone();
    let epoch = pane.undo_epoch(false);
    let fit = pane.fit();
    let lines = pane.box_lines();
    let colors = pane.colors().to_vec();
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let (part, index) = (open.part, open.index);
    if !open.has_message() {
        ui.label(RichText::new("This part has no messages.").color(roles.on_surface_variant));
        return;
    }
    let label = open.file.parts[part].labels[index]
        .clone()
        .unwrap_or_else(|| format!("#{index}"));
    let t = crate::look::of(ui);
    let mut save = ui.is_enabled()
        && ui.input_mut(|i| {
            i.consume_shortcut(&egui::KeyboardShortcut::new(
                egui::Modifiers::COMMAND,
                egui::Key::S,
            ))
        });
    let mut revert = false;
    super::section_card(ui, t.roles.surface_container_lowest, |ui| {
        // "English, greeting_morning": the language, then the label in monospace
        let mut job = LayoutJob::default();
        let muted = roles.on_surface_variant;
        job.append(
            &format!("{}, ", text.profile.part_name(part)),
            0.0,
            TextFormat::simple(t.type_scale.body_medium.font(), muted),
        );
        job.append(
            &label,
            0.0,
            TextFormat::simple(FontId::monospace(13.0), muted),
        );
        let heading = ui.label(job);
        ui.add_space(6.0);
        let mut markup_text = open.markup(&text, part, index);
        let parses = |m: &str| citrustool_text::markup::parse(m, text.profile).is_ok();
        // tags are protected; a lone brace would start or end one: refused like a tag edit
        let gate = |before: &str, after: &str| {
            citrustool_text::markup::protected_edit(before, after)
                && (parses(after) || !parses(before))
        };
        let options = super::text_editor::ChipOptions {
            id: editor_id(&open.path, part, index),
            label: Some(heading.id),
            rows: 4,
            whole_tags: false,
            size: 16.0,
            epoch,
        };
        let out = super::text_editor::chip_editor(ui, roles, &mut markup_text, options, &gate);
        if out.changed {
            open.edit(&text, markup_text);
        } else if out.refused {
            open.result = Some(Status::Error(PROTECTED.into()));
        }
        ui.add_space(6.0);
        let font = t.type_scale.body_small.font();
        widgets::icon_text(
            ui,
            (Icon::Lock, 16.0),
            roles.on_surface_variant,
            font,
            CODES,
        );
        ui.add_space(10.0);
        let mut beside = |ui: &mut Ui| {
            if let Some(Ok(fit)) = &fit {
                let (fits, line) = crate::text::fit_line(fit, lines);
                // the shape says it, not only the tone
                let (icon, tone) = if fits {
                    (Icon::CheckCircle, roles.success)
                } else {
                    (Icon::Warning, roles.warning)
                };
                let font = t.type_scale.body_medium.font();
                widgets::icon_text(ui, (icon, t.size.icon_small), tone, font, &line);
                for note in &fit.notes {
                    ui.label(RichText::new(note).small().color(roles.on_surface_variant));
                }
                ui.add_space(6.0);
            }
            ui.horizontal_wrapped(|ui| {
                let button = widgets::filled(&t, "Save").icon(Icon::Save);
                if ui
                    .add_enabled(open.unsaved() > 0, button)
                    .on_hover_text(shortcut!("Save the file (", "+S)"))
                    .clicked()
                {
                    save = true;
                }
                let button = widgets::tonal(&t, "Revert").icon(Icon::Undo);
                if ui
                    .add_enabled(open.has_edit((part, index)), button)
                    .on_hover_text("Drop the unsaved edit of this message")
                    .clicked()
                {
                    revert = true;
                }
            });
            if let Some(result) = &open.result {
                let (line, tone) = match result {
                    Status::Info(line) => (line, roles.success),
                    Status::Error(line) => (line, roles.warning),
                };
                ui.add(egui::Label::new(RichText::new(line).color(tone)).wrap());
            }
        };
        match &fit {
            Some(Ok(fit)) => {
                // the fit and the buttons beside the box, or under it in a narrow card
                let widest = widgets::tonal(&t, "Revert").icon(Icon::Undo).width(ui);
                let gaps = 8.0 + 2.0 * ui.spacing().item_spacing.x;
                let beside_fits =
                    ui.available_width() - box_width(ui, fit) - BOX_FRAME - gaps >= widest;
                // one level in both, so the buttons keep their ids (and the focus)
                let content = |ui: &mut Ui| {
                    text_box(ui, fit, lines, &colors);
                    ui.add_space(8.0);
                    ui.vertical(beside);
                };
                if beside_fits {
                    ui.horizontal_top(content);
                } else {
                    ui.vertical(content);
                }
            }
            Some(Err(err)) => {
                ui.label(RichText::new(err.to_string()).color(roles.warning));
                beside(ui);
            }
            None if text.profile.is_generic() => {
                widgets::info_card(ui, &t, citrustool_text::profile::NO_PROFILE);
                beside(ui);
            }
            None => {
                widgets::info_card(ui, &t, "This kind of file has no text box to measure.");
                beside(ui);
            }
        }
    });
    if revert {
        open.remove_draft((part, index));
    }
    if save && open.unsaved() > 0 {
        pane.save();
    }
}

/// The width of the text box's lines, without its frame.
fn box_width(ui: &Ui, fit: &citrustool_text::measure::Fit) -> f32 {
    let limit = fit
        .pages
        .iter()
        .flatten()
        .map(|l| l.limit)
        .max()
        .unwrap_or(320);
    (limit as f32 * 1.25)
        .min(ui.available_width() * 0.6)
        .max(160.0)
}

/// The text box's margins and edge.
const BOX_FRAME: f32 = 2.0 * (16.0 + 1.0);

/// The text box as the game shows it: one light box per page with its lines, a line too long
/// marked with "!"; page captions only when there are several.
pub(super) fn text_box(
    ui: &mut Ui,
    fit: &citrustool_text::measure::Fit,
    lines: Option<u32>,
    colors: &[citrustool_text::msbp::NamedColor],
) {
    let paper = paper(ui).roles;
    let quiet = crate::look::of(ui).roles.on_surface_variant;
    let ink = &Ink {
        colors,
        text: paper.on_surface,
        muted: paper.on_surface_variant,
        chip: paper.surface_container_highest,
    };
    let width = box_width(ui, fit);
    let row = 24.0;
    let pages = fit.pages.len();
    ui.vertical(|ui| {
        for (n, page) in fit.pages.iter().enumerate() {
            if pages > 1 {
                ui.label(
                    RichText::new(format!("Page {} of {pages}", n + 1))
                        .small()
                        .color(quiet),
                );
            }
            let rows = (lines.unwrap_or(1) as usize).max(page.len());
            Frame::new()
                .fill(paper.surface_container_lowest)
                .stroke(egui::Stroke::new(1.0, paper.outline_variant))
                .corner_radius(CornerRadius::same(14))
                .inner_margin(Margin::symmetric(16, 12))
                .show(ui, |ui| {
                    ui.set_width(width);
                    ui.set_min_height(rows as f32 * row);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for line in page {
                        ui.horizontal(|ui| {
                            ui.set_min_height(row - 2.0);
                            if line.over().is_some() {
                                ui.label(RichText::new("!").color(paper.warning).strong())
                                    .on_hover_text("This line is wider than the box");
                            }
                            ui.label(line_job(line, ink));
                        });
                    }
                });
            ui.add_space(6.0);
        }
    });
}

/// The note when a basic edit would touch a tag.
pub(super) const PROTECTED: &str =
    "Tags are protected here (braces too): double-click the file for the expert view.";

/// The preview: one box per page, each line with its width against the box.
/// How the preview draws a line: the game's colours by index, the text colour for the rest,
/// and the muted chip colours for tags.
pub(super) struct Ink<'a> {
    pub colors: &'a [citrustool_text::msbp::NamedColor],
    pub text: Color32,
    pub muted: Color32,
    pub chip: Color32,
}

/// One preview line as a layout: each run in its colour and size, each tag as a small chip.
pub(super) fn line_job(line: &citrustool_text::measure::LineFit, ink: &Ink) -> LayoutJob {
    let mut job = LayoutJob::default();
    let mut after_marker = false;
    for run in &line.runs {
        let size = 14.0 * f32::from(run.size) / 100.0;
        let format = if run.marker {
            TextFormat {
                font_id: FontId::monospace(10.0),
                color: ink.muted,
                background: ink.chip,
                ..Default::default()
            }
        } else {
            let color = run
                .color
                .and_then(|i| ink.colors.iter().find(|c| c.index == i))
                .map_or(ink.text, |c| {
                    Color32::from_rgb(c.rgba[0], c.rgba[1], c.rgba[2])
                });
            TextFormat::simple(FontId::proportional(size.clamp(4.0, 64.0)), color)
        };
        // a tag keeps a little room on both sides, so it runs into neither text nor tags
        let space = if run.marker || after_marker { 4.0 } else { 0.0 };
        after_marker = run.marker;
        job.append(&run.text, space, format);
    }
    job
}

/// "212 / 320 px" with a bar, in the warn tone past the limit.
pub(super) fn width_bar(ui: &mut Ui, roles: &Roles, width: u32, limit: u32) {
    let over = width > limit;
    let tone = if over {
        roles.warning
    } else {
        roles.on_surface_variant
    };
    let (rect, _) = ui.allocate_exact_size(egui::vec2(60.0, 6.0), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 3.0, roles.surface_container_highest);
    let share = if limit == 0 {
        1.0
    } else {
        (width as f32 / limit as f32).min(1.0)
    };
    let mut fill = rect;
    fill.set_width(rect.width() * share);
    painter.rect_filled(fill, 3.0, if over { roles.warning } else { roles.primary });
    ui.label(
        RichText::new(format!("{width} / {limit} px"))
            .small()
            .color(tone),
    );
}

#[cfg(test)]
pub(super) mod tests {
    use eframe::egui;
    use egui_kittest::kittest::Queryable;

    use super::super::tests::{Fixture, fixture, harness, state_at};
    use citrustool::front::actions::QuickAction;
    use citrustool_text::testing::{
        Piece, bcfnt_bytes, message, msbt_bytes, msbt_raw, text, umsbt_bytes,
    };

    const TALK: &str = "0000/romfs/Script/Talk/NPC_Test.umsbt";
    const OTHER: &str = "0000/romfs/Script/Talk/NPC_Other.umsbt";

    /// The fixture's project with two dialogue files, the ACNL marker (a colours-only MSBP, as the
    /// shipped games have) and a font where every letter is 10 px.
    pub(crate) fn with_text(f: &Fixture) {
        let project = f.dir.path().join("project");
        let write = |rel: &str, bytes: Vec<u8>| {
            let path = project.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        write(
            TALK,
            umsbt_bytes(&[
                msbt_bytes(&[("001", "Hello there"), ("002", "Bye")]),
                msbt_bytes(&[("001", "Hola"), ("002", "Adios")]),
                msbt_raw(Some(&[]), &[], &[]),
            ]),
        );
        write(
            OTHER,
            umsbt_bytes(&[msbt_raw(
                Some(&["001", "002"]),
                &[
                    text("Other"),
                    message(&[Piece::T("Hi "), Piece::Tag(5, 8, &[])]),
                ],
                &[],
            )]),
        );
        // as the shipped games' MSBP: colours, their names and CTI1, no tag list
        let cti1: Vec<u8> = [1u32, 8, 0x0000_0061]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        write(
            "0000/romfs/Script/CTR_GardenPlus.msbp",
            citrustool_text::testing::msbp_catalogue_bytes(&citrustool_text::testing::MsbpSpec {
                colors: &[
                    ("Black", [42, 38, 34, 255]),
                    ("Red", [210, 60, 60, 255]),
                    ("Blue", [46, 100, 200, 255]),
                ],
                extra: &[(*b"CTI1", cti1)],
                ..Default::default()
            }),
        );
        let mut widths = vec![('?', 7u8), (' ', 4)];
        widths.extend(('a'..='z').map(|c| (c, 10)));
        widths.extend(('A'..='Z').map(|c| (c, 12)));
        write(
            "0000/romfs/Font/Garden_msg_size16.bcfnt",
            bcfnt_bytes(&widths),
        );
    }

    pub(crate) fn files_harness(
        f: &Fixture,
    ) -> egui_kittest::Harness<'static, crate::state::GuiState> {
        with_text(f);
        let mut harness = harness(state_at(f, "project/"));
        harness.get_by_label("Files (F)").click();
        harness.run();
        harness
    }

    pub(crate) fn open_talk(harness: &mut egui_kittest::Harness<'static, crate::state::GuiState>) {
        harness.get_by_label("NPC_Test.umsbt").click();
        harness.run();
    }

    pub(crate) fn saved_text(f: &Fixture, path: &str, part: usize, index: usize) -> String {
        let project = citrustool::front::text::open(&f.dir.path().join("project")).unwrap();
        project.load(path).unwrap().parts[part].messages[index].plain_text()
    }

    /// Clicks the field labelled `label` (or the message editor) and types `text` into it.
    pub(crate) fn type_into(
        harness: &mut egui_kittest::Harness<'static, crate::state::GuiState>,
        label: Option<&str>,
        text: &str,
    ) {
        for typing in [false, true] {
            let node = match label {
                Some(label) => harness.get_by_label(label),
                None => editor_node(harness),
            };
            if typing {
                node.type_text(text);
            } else {
                node.click();
            }
            harness.run();
        }
    }

    /// The unsaved edit of the selected message.
    pub(crate) fn draft(
        harness: &egui_kittest::Harness<'static, crate::state::GuiState>,
    ) -> Option<String> {
        let open = harness.state().texts[0].open.as_ref().unwrap();
        open.drafts().get(&(open.part, open.index)).cloned()
    }

    pub(crate) fn editor_node<'a>(
        harness: &'a egui_kittest::Harness<'static, crate::state::GuiState>,
    ) -> egui_kittest::Node<'a> {
        harness.get_by_role(egui::accesskit::Role::MultilineTextInput)
    }

    #[test]
    fn only_editable_text_files_get_the_text_tag() {
        let f = fixture();
        let mut harness = files_harness(&f);
        let pane = harness.state_mut().text_pane().map(|p| &*p);
        assert!(super::editable_text(
            pane,
            "0000/romfs/Script/Talk/NPC_Test.umsbt"
        ));
        assert!(!super::editable_text(
            pane,
            "0000/romfs/Font/Garden_msg_size16.bcfnt"
        ));
        assert!(!super::editable_text(pane, "0000/romfs/a.txt"));
        assert!(!super::editable_text(
            None,
            "0000/romfs/Script/Talk/NPC_Test.umsbt"
        ));
    }

    #[test]
    fn text_files_show_their_class() {
        let f = fixture();
        let harness = files_harness(&f);
        assert_eq!(harness.query_all_by_label("Dialogue").count(), 2);
        // the category chips of the explorer
        harness.get_by_label("All files");
        harness.get_by_label("Text files");
    }

    #[test]
    fn other_files_show_their_kind() {
        let f = fixture();
        let mut cgfx = b"CGFX\xff\xfe\x14\x00".to_vec();
        cgfx.extend([0; 12]);
        cgfx.extend(b"DATA\0\0\0\0");
        cgfx.extend(1u32.to_le_bytes());
        cgfx.extend([0; 124]);
        std::fs::write(f.dir.path().join("project/0000/romfs/m.bcres"), cgfx).unwrap();
        let mut harness = files_harness(&f);
        harness.get_by_label("Model");
        // the row is below the test window's fold, where a click does not land
        harness.state_mut().files.as_mut().unwrap().selected = Some("0000/romfs/m.bcres".into());
        harness.run();
        harness.get_by_label("Model, CGFX, 1 model");
    }

    #[test]
    fn text_files_only_hides_the_rest() {
        let f = fixture();
        std::fs::write(f.dir.path().join("project/0000/romfs/a.txt"), b"edited").unwrap();
        let mut harness = files_harness(&f);
        harness.get_by_label("a.txt");
        harness.get_by_label("Text files").click();
        harness.run();
        assert!(harness.query_by_label("a.txt").is_none());
        harness.get_by_label("NPC_Test.umsbt");
    }

    #[test]
    fn selecting_a_text_file_opens_the_text_pane() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_talk(&mut harness);
        harness.get_by_label("English");
        harness.get_by_label("Spanish");
        harness.get_by_label("001  Hello there");
        // the basic view: the fit line and the box, no page captions, no original
        harness.get_by_label("Fits: 1 of 3 lines");
        assert!(harness.query_by_label("Page 1").is_none());
        assert!(harness.query_by_label("Restore original").is_none());
        // the bar's switch is the one way to the expert view
        assert!(harness.query_by_label_contains("Expert view").is_none());
        harness.get_by_label("Spanish").click();
        harness.run();
        harness.get_by_label("001  Hola");
    }

    #[test]
    fn editing_marks_unsaved_and_ctrl_s_saves() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_talk(&mut harness);
        type_into(&mut harness, None, "!");
        assert!(
            harness
                .query_all_by_label_contains("1 unsaved")
                .next()
                .is_some()
        );
        harness.get_by_label("001  Hello there!, changed");
        assert_eq!(
            saved_text(&f, TALK, 0, 0),
            "Hello there",
            "nothing saved yet"
        );
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
        harness.run();
        assert!(saved_text(&f, TALK, 0, 0).contains('!'));
        assert!(
            harness
                .query_all_by_label_contains("Saved: 1 message changed")
                .next()
                .is_some()
        );
        assert!(
            harness
                .query_all_by_label_contains("unsaved")
                .next()
                .is_none()
        );
    }

    #[test]
    fn over_width_line_shows_warn() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_talk(&mut harness);
        type_into(&mut harness, None, &"x".repeat(30));
        assert!(
            harness
                .query_all_by_label_contains("px over")
                .next()
                .is_some()
        );
    }

    #[test]
    fn the_basic_view_protects_tags() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_talk(&mut harness);
        type_into(&mut harness, None, "{page");
        assert!(
            harness
                .query_all_by_label_contains("Tags are protected here")
                .next()
                .is_some()
        );
        assert!(
            harness
                .query_all_by_label_contains("unsaved")
                .next()
                .is_none()
        );
    }

    #[test]
    fn the_basic_view_refuses_a_lone_brace() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_talk(&mut harness);
        type_into(&mut harness, None, "}");
        assert!(
            harness
                .query_all_by_label_contains("unsaved")
                .next()
                .is_none()
        );
    }

    /// The caret (secondary, primary) of the simple editor of `path`'s message.
    fn caret(
        harness: &egui_kittest::Harness<'static, crate::state::GuiState>,
        path: &str,
        part: usize,
        index: usize,
    ) -> (usize, usize) {
        let range =
            egui::text_edit::TextEditState::load(&harness.ctx, super::editor_id(path, part, index))
                .and_then(|s| s.cursor.char_range())
                .unwrap();
        (range.secondary.index.0, range.primary.index.0)
    }

    fn set_caret(
        harness: &mut egui_kittest::Harness<'static, crate::state::GuiState>,
        path: &str,
        at: usize,
    ) {
        let id = super::editor_id(path, 0, 1);
        let mut state = egui::text_edit::TextEditState::load(&harness.ctx, id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(at),
            )));
        state.store(&harness.ctx, id);
        harness.run();
    }

    /// The simple view of NPC_Other's second message, "Hi {player_nickname}", with the editor
    /// focused.
    fn open_tagged(harness: &mut egui_kittest::Harness<'static, crate::state::GuiState>) {
        harness.get_by_label("NPC_Other.umsbt").click();
        harness.run();
        harness.get_by_label("002  Hi {player_nickname}").click();
        harness.run();
        editor_node(harness).click();
        harness.run();
    }

    #[test]
    fn simple_shows_list_editor_and_preview() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_talk(&mut harness);
        harness.get_by_label("2 messages in this file");
        let row = harness.get_by_label("001  Hello there").rect();
        let editor = editor_node(&harness).rect();
        // the preview draws the line as the box shows it
        let line = harness.get_by_label("Hello there").rect();
        let fits = harness.get_by_label("Fits: 1 of 3 lines").rect();
        assert!(row.right() <= editor.left(), "list left of the editor");
        assert!(line.top() >= editor.bottom(), "the box below the editor");
        assert!(fits.left() > line.right(), "the fit beside the box");
        harness.get_by_label(super::CODES);
        harness.get_by_role_and_label(egui::accesskit::Role::Button, "Save");
        harness.get_by_role_and_label(egui::accesskit::Role::Button, "Revert");
    }

    /// The text tool's views in both themes, Lime (and Lemon for two of them), as PNGs into
    /// `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_text_tool() {
        use super::super::tests::{gpu_sized, looks};
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        for (look, theme, seed, size) in looks() {
            let f = fixture();
            with_text(&f);
            let mut h = gpu_sized(state_at(&f, "project/"), theme, seed, size);
            h.state_mut().open_files(Some(TALK.into()));
            h.run_steps(6);
            let save = |h: &mut egui_kittest::Harness<'static, crate::state::GuiState>,
                        view: &str| {
                let name = format!("{look}{view}.png");
                h.render().unwrap().save(dir.join(name)).unwrap();
            };
            h.state_mut()
                .choose_action(citrustool::front::actions::QuickAction::Text);
            h.run_steps(4);
            h.state_mut().text_card.query = "e".into();
            h.state_mut().run_text_card();
            h.run_steps(6);
            save(&mut h, "text-card");
            // the fields, below the fold of a small window
            h.get_by_label("Match tags too (search the markup)")
                .scroll_to_me();
            h.run_steps(8);
            save(&mut h, "text-card-fields");
            h.state_mut().open_files(Some(TALK.into()));
            h.run_steps(4);
            let pane = h.state_mut().text_pane().unwrap();
            let text = pane.text.clone();
            let open = pane.open.as_mut().unwrap();
            open.edit(
                        &text,
                        "Dear {player_name},\n{color:1}lovely{color:65535} gift!{wait_frames:30}{5.8:} {page}See you".into(),
                    );
            h.state_mut().status = None;
            h.run_steps(4);
            save(&mut h, "text-simple");
            h.state_mut().texts[0].expert = true;
            for tab in crate::text::ExpertTab::ALL {
                h.state_mut().texts[0].view.tab = tab;
                h.run_steps(4);
                save(&mut h, &format!("text-{}", tab.label()));
                if seed == 2 {
                    break;
                }
            }
            if seed == 0 {
                let view = &mut h.state_mut().texts[0].view;
                view.tab = crate::text::ExpertTab::Editor;
                view.find = Some(Default::default());
                view.diff = true;
                h.run_steps(4);
                save(&mut h, "text-find");
            }
            if seed == 0 {
                // as many tags as a large file uses
                let pane = h.state_mut().text_pane().unwrap();
                let names: Vec<String> = text
                    .profile
                    .tags
                    .iter()
                    .filter(|t| t.value != citrustool_text::profile::Value::U32)
                    .take(30)
                    .map(|t| format!("{{{}.{}:}}", t.group, t.kind))
                    .collect();
                let open = pane.open.as_mut().unwrap();
                open.edit(&text, names.join(""));
                let view = &mut pane.view;
                view.find = None;
                view.diff = false;
                h.run_steps(4);
                save(&mut h, "text-tags-30");
            }
        }
    }

    #[test]
    fn expert_tabs_are_m3_tabs() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::NodeT as _;
        let f = fixture();
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let mut h = files_harness(&f);
            h.state_mut().theme = theme.into();
            h.ctx.set_theme(theme);
            open_talk(&mut h);
            h.state_mut().texts[0].expert = true;
            h.run();
            let primary = super::super::tests::roles_in(&h.ctx, theme).primary;
            for tab in crate::text::ExpertTab::ALL {
                let node = h.get_by_role_and_label(Role::Tab, tab.label());
                assert_eq!(node.rect().height(), 48.0, "{}", tab.label());
                node.click();
                h.run();
                assert_eq!(h.state().texts[0].view.tab, tab);
                let node = h.get_by_role_and_label(Role::Tab, tab.label());
                assert_eq!(
                    node.accesskit_node().toggled(),
                    Some(egui::accesskit::Toggled::True),
                    "{}",
                    tab.label()
                );
                // the indicator under it, in primary
                let at = node.rect();
                assert!(
                    h.output().shapes.iter().any(|s| matches!(
                        &s.shape,
                        egui::epaint::Shape::Rect(r) if r.fill == primary
                            && (r.rect.height() - 3.0).abs() < 0.1
                            && at.contains_rect(r.rect)
                    )),
                    "{}",
                    tab.label()
                );
            }
        }
    }

    #[test]
    fn the_editor_keeps_its_room_with_find_and_diff_open() {
        use super::super::tests::harness_sized;
        let f = fixture();
        with_text(&f);
        let size = egui::vec2(1280.0, 800.0);
        let mut h = harness_sized(state_at(&f, "project/"), 0.25, size);
        h.state_mut().open_files(Some(TALK.into()));
        h.run_steps(8);
        h.state_mut().texts[0].expert = true;
        let view = &mut h.state_mut().texts[0].view;
        view.find = Some(Default::default());
        view.diff = true;
        h.run_steps(8);
        let field = editor_node(&h).rect();
        // the field's own backdrop, clipped by the part of the column that scrolls
        let seen = h
            .output()
            .shapes
            .iter()
            .filter(|s| match &s.shape {
                egui::epaint::Shape::Vec(v) => matches!(
                    v.first(),
                    Some(egui::epaint::Shape::Rect(r)) if r.rect == field
                ),
                _ => false,
            })
            .map(|s| s.clip_rect)
            .next()
            .unwrap();
        let height = seen.intersect(field).height();
        assert!(height >= 140.0, "{height} px of the editor");
    }

    fn expert_at(
        f: &Fixture,
        size: egui::Vec2,
    ) -> egui_kittest::Harness<'static, crate::state::GuiState> {
        with_text(f);
        let state = state_at(f, "project/");
        let mut h = super::super::tests::harness_sized(state, 0.25, size);
        h.state_mut().open_files(Some(TALK.into()));
        h.run_steps(8);
        h.state_mut().texts[0].expert = true;
        h.run_steps(8);
        h
    }

    #[test]
    fn restore_this_message_fits_the_inspector() {
        for width in [900.0, 920.0, 960.0, 1000.0, 1100.0, 1280.0] {
            let f = fixture();
            let h = expert_at(&f, egui::vec2(width, 700.0));
            let at = h.get_by_label("Restore this message").rect();
            let fill = super::super::tests::roles_in(&h.ctx, h.ctx.theme()).surface_container;
            let card = super::super::tests::painted_rects(&h.output().shapes)
                .into_iter()
                .filter(|(r, c)| {
                    *c == fill && r.x_range().contains(at.left()) && r.height() > 200.0
                })
                .map(|(r, _)| r)
                .next_back()
                .unwrap();
            assert!(
                card.right() - 12.0 >= at.right(),
                "{width}: {at:?} {card:?}"
            );
            // the whole label is drawn
            let label = h
                .output()
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == "Restore this message" => {
                        Some(t.galley.elided)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert!(!label.contains(&true), "{width}");
        }
    }

    #[test]
    fn revert_stays_in_its_card_in_a_narrow_view() {
        use egui_kittest::kittest::NodeT;
        let f = fixture();
        with_text(&f);
        let mut h = super::super::tests::harness_sized(
            state_at(&f, "project/"),
            0.25,
            egui::vec2(900.0, 600.0),
        );
        h.state_mut().open_files(Some(TALK.into()));
        h.run_steps(8);
        type_into(&mut h, None, "!");
        h.get_by_label("Revert").focus();
        h.run();
        for width in [900.0, 920.0, 960.0, 1000.0, 1280.0, 900.0] {
            h.set_size(egui::vec2(width, 600.0));
            h.run_steps(6);
            let revert = h.get_by_label("Revert");
            assert!(revert.accesskit_node().is_focused(), "{width}");
            let at = revert.rect();
            let fill =
                super::super::tests::roles_in(&h.ctx, h.ctx.theme()).surface_container_lowest;
            let card = super::super::tests::painted_rects(&h.output().shapes)
                .into_iter()
                .filter(|(r, c)| *c == fill && r.contains(at.left_center()))
                .map(|(r, _)| r)
                .next()
                .unwrap();
            // nothing in the card widens it past the view (laid out 560 px wide at least)
            let right = (width - 44.0).max(308.0 + 560.0);
            assert!(card.right() <= right + 1.0, "{width}: {card:?}");
            assert!(
                card.right() - 12.0 >= at.right() - 0.5,
                "{width}: {at:?} {card:?}"
            );
        }
    }

    #[test]
    fn what_is_asked_into_view_reaches_the_outer_area() {
        type H = egui_kittest::Harness<'static, crate::state::GuiState>;
        // the wheel takes the view to its left end
        let leave = |h: &mut H| {
            h.hover_at(egui::pos2(450.0, 300.0));
            h.event(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(800.0, 0.0),
                modifiers: Default::default(),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
            });
            h.run_steps(12);
            h.get_by_label("Revert").rect()
        };
        for by_focus in [false, true] {
            let f = fixture();
            with_text(&f);
            let size = egui::vec2(1100.0, 700.0);
            let mut h = super::super::tests::harness_sized(state_at(&f, "project/"), 0.25, size);
            h.state_mut().open_files(Some(TALK.into()));
            h.run_steps(8);
            type_into(&mut h, None, "!");
            h.set_size(egui::vec2(560.0, 420.0));
            h.run_steps(8);
            let at = leave(&mut h);
            assert!(at.right() > 552.0, "outside at first: {at:?}");
            let button = h.get_by_label("Revert");
            if by_focus {
                button.focus();
            } else {
                button.scroll_to_me();
            }
            h.run_steps(12);
            let at = h.get_by_label("Revert").rect();
            assert!(at.right() <= 552.0, "{by_focus} {at:?}");
            assert!(by_focus || at.bottom() <= 400.0, "{at:?}");
            // followed once: the wheel goes elsewhere again
            let back = leave(&mut h);
            assert!(back.left() > at.left() + 50.0, "{at:?} {back:?}");
        }
    }

    #[test]
    fn typing_after_ctrl_f_lands_in_find_in_a_low_window() {
        let f = fixture();
        let mut h = expert_at(&f, egui::vec2(1100.0, 700.0));
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::F);
        h.run_steps(6);
        h.event(egui::Event::Text("bye".into()));
        h.run_steps(2);
        let find = h.state().texts[0].view.find.as_ref().unwrap();
        assert_eq!(find.replace.pattern, "bye");
    }

    #[test]
    fn the_find_fields_focus_survives_the_columns_threshold() {
        let f = fixture();
        let tall = egui::vec2(1280.0, 800.0);
        let low = egui::vec2(1280.0, 640.0);
        let mut h = expert_at(&f, tall);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::F);
        h.run_steps(6);
        for (n, size) in [low, tall, low].into_iter().enumerate() {
            h.set_size(size);
            h.run_steps(6);
            h.event(egui::Event::Text("x".into()));
            h.run_steps(2);
            let find = h.state().texts[0].view.find.as_ref().unwrap();
            assert_eq!(find.replace.pattern.len(), n + 1, "{size:?}");
        }
    }

    #[test]
    fn the_find_hint_shows_on_the_field_and_on_disabled_buttons() {
        let hint = "Tags are never changed; only the text between them.";
        for label in ["Find", "Replace", "Replace all"] {
            let f = fixture();
            let mut h = expert_at(&f, egui::vec2(1280.0, 800.0));
            h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::F);
            h.run_steps(6);
            let node = h
                .query_all_by_label(label)
                .last()
                .unwrap_or_else(|| panic!("{label}"));
            let at = node.rect().center();
            h.hover_at(at);
            h.run_steps(8);
            assert!(h.query_by_label_contains(hint).is_some(), "{label}");
        }
    }

    #[test]
    fn the_caret_stays_in_view_at_the_end_of_the_text() {
        for size in [egui::vec2(1100.0, 700.0), egui::vec2(1280.0, 640.0)] {
            let f = fixture();
            let mut h = expert_at(&f, size);
            h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::F);
            h.run_steps(6);
            let node = editor_node(&h);
            node.focus();
            h.run_steps(4);
            h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::End);
            h.run_steps(2);
            for _ in 0..14 {
                h.key_press(egui::Key::Enter);
                h.run_steps(2);
            }
            h.run_steps(20);
            // the caret and its clip: the last line painted in the caret's colour
            let primary = super::super::tests::roles_in(&h.ctx, h.ctx.theme()).primary;
            let (caret, clip) = h
                .output()
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::epaint::Shape::LineSegment { points, stroke }
                        if stroke.color == primary && points[0].x == points[1].x =>
                    {
                        Some((egui::Rect::from_two_pos(points[0], points[1]), s.clip_rect))
                    }
                    _ => None,
                })
                .next_back()
                .expect("a caret");
            let bottom = h
                .get_by_role_and_label(egui::accesskit::Role::Button, "Save")
                .rect()
                .top();
            assert!(
                caret.top() >= clip.top() - 1.0
                    && caret.bottom() <= clip.bottom() + 1.0
                    && caret.bottom() <= bottom,
                "{size:?}: {caret:?} in {clip:?}"
            );
        }
    }

    #[test]
    fn a_wheel_over_the_body_scrolls_the_low_column() {
        let f = fixture();
        let mut h = expert_at(&f, egui::vec2(1100.0, 700.0));
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::F);
        h.run_steps(6);
        let before = h.get_by_label("Page break").rect().top();
        let editor = editor_node(&h).rect();
        h.event(egui::Event::PointerMoved(egui::pos2(
            editor.center().x,
            editor.top() + 8.0,
        )));
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -120.0),
            modifiers: egui::Modifiers::NONE,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
        });
        h.run_steps(10);
        let after = h.get_by_label("Page break").rect().top();
        assert!(after < before - 50.0, "{before} {after}");
    }

    #[test]
    fn a_text_card_field_below_the_fold_is_reached() {
        for size in [egui::vec2(900.0, 420.0), egui::vec2(640.0, 420.0)] {
            let f = fixture();
            with_text(&f);
            let state = state_at(&f, "project/");
            let mut h = super::super::tests::harness_sized(state, 0.25, size);
            h.state_mut().choose_action(QuickAction::Text);
            h.run_steps(8);
            let label = "Match tags too (search the markup)";
            h.get_by_label(label).scroll_to_me();
            h.run_steps(12);
            let at = h.get_by_label(label).rect();
            assert!(at.bottom() <= 344.0, "{size:?} {at:?}");
            assert!(at.right() <= size.x - 24.0, "{size:?} {at:?}");
            // the main action is as wide as the card
            let action = h
                .query_all_by_label("Search")
                .max_by(|a, b| a.rect().width().total_cmp(&b.rect().width()))
                .unwrap()
                .rect();
            assert!(action.right() <= size.x - 36.0, "{size:?} {action:?}");
        }
    }

    #[test]
    fn a_card_field_keeps_the_focus_when_the_fields_stack() {
        use egui_kittest::kittest::NodeT;
        let f = fixture();
        with_text(&f);
        let size = |w| egui::vec2(w, 700.0);
        let mut h =
            super::super::tests::harness_sized(state_at(&f, "project/"), 0.25, size(1100.0));
        h.state_mut().choose_action(QuickAction::Text);
        h.state_mut().text_card.task = crate::text::TextTask::Export;
        h.run_steps(8);
        // past the empty label before "Replace if it exists"
        h.get_by_label("Only this file").focus();
        h.run_steps(3);
        let mut stacked = [false; 2];
        for width in [700.0, 640.0, 1100.0, 640.0] {
            h.set_size(size(width));
            h.run_steps(6);
            let field = h.get_by_label("Only this file");
            assert!(field.accesskit_node().is_focused(), "{width}");
            // the main action starts at the card's edge, as a stacked field does
            let edge = h
                .query_all_by_label("Export")
                .max_by(|a, b| a.rect().width().total_cmp(&b.rect().width()))
                .unwrap()
                .rect()
                .left();
            stacked[usize::from(field.rect().left() - edge < 4.0)] = true;
        }
        assert_eq!(stacked, [true; 2], "both layouts were drawn");
        // stacked, the empty label takes no line: the checkbox is right under the field over it
        let line = h.get_by_label("Replace if it exists").rect().top()
            - h.get_by_label("Output").rect().bottom();
        assert!(line < 14.0, "{line}");
    }

    #[test]
    fn the_text_box_stays_light_in_both_themes() {
        let f = fixture();
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let mut h = files_harness(&f);
            h.state_mut().theme = theme.into();
            h.ctx.set_theme(theme);
            open_talk(&mut h);
            let light = super::super::tests::roles_in(&h.ctx, egui::Theme::Light);
            let line = h.get_by_label("Hello there").rect();
            let paper = h
                .output()
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::epaint::Shape::Rect(r) if r.rect.contains_rect(line) => Some(r),
                    _ => None,
                })
                .min_by(|a, b| a.rect.area().total_cmp(&b.rect.area()))
                .unwrap();
            assert_eq!(paper.fill, light.surface_container_lowest, "{theme:?}");
        }
    }

    #[test]
    fn a_small_window_scrolls_the_expert_view_to_its_right_edge() {
        use super::super::tests::harness_sized;
        let f = fixture();
        with_text(&f);
        let mut h = harness_sized(state_at(&f, "project/"), 0.25, egui::vec2(640.0, 420.0));
        h.state_mut().open_files(Some(TALK.into()));
        h.run();
        h.state_mut().texts[0].expert = true;
        h.run();
        let format = |h: &egui_kittest::Harness<'static, crate::state::GuiState>| {
            h.get_by_role_and_label(egui::accesskit::Role::Tab, "Format")
                .rect()
        };
        assert!(format(&h).right() > 620.0, "outside at first");
        h.get_by_role_and_label(egui::accesskit::Role::Tab, "Format")
            .scroll_to_me();
        h.run();
        assert!(format(&h).right() <= 620.0, "{:?}", format(&h));
        h.get_by_role_and_label(egui::accesskit::Role::Tab, "Format")
            .click();
        h.run();
        assert_eq!(h.state().texts[0].view.tab, crate::text::ExpertTab::Format);
    }

    #[test]
    fn caret_never_enters_a_tag() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_tagged(&mut harness);
        // "Hi " then the tag at 3..20
        set_caret(&mut harness, OTHER, 6);
        assert_eq!(caret(&harness, OTHER, 0, 1), (3, 3));
        set_caret(&mut harness, OTHER, 18);
        assert_eq!(caret(&harness, OTHER, 0, 1), (20, 20));
        harness.key_press(egui::Key::ArrowLeft);
        harness.run();
        assert_eq!(
            caret(&harness, OTHER, 0, 1),
            (3, 3),
            "a step crosses the tag"
        );
    }

    #[test]
    fn simple_cannot_remove_a_tag() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_tagged(&mut harness);
        set_caret(&mut harness, OTHER, 20);
        for _ in 0..2 {
            harness.key_press(egui::Key::Backspace);
            harness.run();
        }
        set_caret(&mut harness, OTHER, 3);
        harness.key_press(egui::Key::Delete);
        harness.run();
        assert!(
            harness
                .query_all_by_label_contains("Tags are protected here")
                .next()
                .is_some()
        );
        assert!(
            harness
                .query_all_by_label_contains("unsaved")
                .next()
                .is_none()
        );
        assert_eq!(draft(&harness), None);
        let (a, b) = caret(&harness, OTHER, 0, 1);
        assert!(!(4..20).contains(&a) && !(4..20).contains(&b), "{a} {b}");
    }

    #[test]
    fn fits_line_counts_lines() {
        use citrustool_text::measure::{Fit, LineFit};
        let line = |width| LineFit {
            width,
            limit: 320,
            ..Default::default()
        };
        let fit = |pages: Vec<Vec<LineFit>>| Fit {
            pages,
            notes: Vec::new(),
        };
        let one = fit(vec![vec![line(100), line(200)]]);
        assert_eq!(
            crate::text::fit_line(&one, Some(3)),
            (true, "Fits: 2 of 3 lines".to_string())
        );
        assert_eq!(
            crate::text::fit_line(&one, None),
            (true, "Fits: 2 lines".to_string())
        );
        let two = fit(vec![vec![line(1); 3], vec![line(1)]]);
        assert_eq!(
            crate::text::fit_line(&two, Some(3)),
            (true, "Fits: 3 of 3 lines, 2 pages".to_string())
        );
        let over = fit(vec![vec![line(1), line(332), line(400)]]);
        assert_eq!(
            crate::text::fit_line(&over, Some(3)),
            (false, "Too long: line 2 is 12 px over (1 more)".to_string())
        );
        let later = fit(vec![vec![line(1)], vec![line(330)]]);
        assert_eq!(
            crate::text::fit_line(&later, Some(3)),
            (false, "Too long: page 2, line 1 is 10 px over".to_string())
        );
        // the view counts the lines the editor holds
        let f = fixture();
        let mut harness = files_harness(&f);
        open_talk(&mut harness);
        harness.get_by_label("Fits: 1 of 3 lines");
        type_into(&mut harness, None, "\nyes");
        harness.get_by_label("Fits: 2 of 3 lines");
    }

    #[test]
    fn no_profile_hides_preview_and_says_so() {
        let f = fixture();
        with_text(&f);
        std::fs::remove_file(
            f.dir
                .path()
                .join("project/0000/romfs/Script/CTR_GardenPlus.msbp"),
        )
        .unwrap();
        let mut harness = harness(state_at(&f, "project/"));
        harness.get_by_label("Files (F)").click();
        harness.run();
        open_talk(&mut harness);
        harness.get_by_label(citrustool_text::profile::NO_PROFILE);
        assert!(harness.query_all_by_label_contains("Fits").next().is_none());
        assert!(
            harness
                .query_all_by_label_contains("Too long")
                .next()
                .is_none()
        );
        assert!(harness.query_all_by_label_contains(" px").next().is_none());
        assert!(harness.query_by_label("Hello there").is_none(), "no box");
        // the editor and the buttons stay
        editor_node(&harness);
        harness.get_by_role_and_label(egui::accesskit::Role::Button, "Save");
    }

    #[test]
    fn language_chips_switch_part() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_talk(&mut harness);
        for name in ["English", "Spanish", "French"] {
            harness.get_by_role_and_label(egui::accesskit::Role::Button, name);
        }
        assert_eq!(
            egui_kittest::kittest::NodeT::accesskit_node(
                &harness.get_by_role_and_label(egui::accesskit::Role::Button, "English")
            )
            .toggled(),
            Some(egui::accesskit::Toggled::True)
        );
        harness.get_by_label("Spanish").click();
        harness.run();
        harness.get_by_label("001  Hola");
        assert_eq!(
            harness
                .state_mut()
                .text_pane()
                .unwrap()
                .open
                .as_ref()
                .unwrap()
                .part,
            1
        );
        assert_eq!(
            egui_kittest::kittest::NodeT::accesskit_node(
                &harness.get_by_role_and_label(egui::accesskit::Role::Button, "Spanish")
            )
            .toggled(),
            Some(egui::accesskit::Toggled::True)
        );
    }

    #[test]
    fn leaving_with_unsaved_edits_asks() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_talk(&mut harness);
        type_into(&mut harness, None, "!");
        harness.get_by_label("NPC_Other.umsbt").click();
        harness.run();
        harness.get_by_label("NPC_Test.umsbt has unsaved edits");
        harness.get_by_label("Cancel").click();
        harness.run();
        assert!(
            harness
                .query_by_label("NPC_Test.umsbt has unsaved edits")
                .is_none()
        );
        assert!(
            harness
                .query_all_by_label_contains("1 unsaved")
                .next()
                .is_some()
        );
        harness.get_by_label("NPC_Other.umsbt").click();
        harness.run();
        harness.get_by_label("Discard").click();
        harness.run();
        harness.get_by_label("001  Other");
        // a variable shows by its name, and the box keeps its room
        harness.get_by_label("002  Hi {player_nickname}").click();
        harness.run();
        harness.get_by_label("Fits: 1 of 3 lines");
        assert_eq!(saved_text(&f, TALK, 0, 0), "Hello there");
    }

    #[test]
    fn back_to_the_path_asks_about_unsaved_text() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_talk(&mut harness);
        type_into(&mut harness, None, "!");
        let back = |h: &mut egui_kittest::Harness<'static, crate::state::GuiState>| {
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Back to the path")
                .click();
            h.run();
        };
        back(&mut harness);
        harness.get_by_label("NPC_Test.umsbt has unsaved edits");
        assert!(harness.state().open.is_some());
        harness.get_by_label("Cancel").click();
        harness.run();
        assert!(harness.state().open.is_some(), "Cancel stays");
        assert_eq!(harness.state().texts[0].unsaved(), 1);
        back(&mut harness);
        harness.get_by_label("Discard").click();
        harness.run();
        assert!(harness.state().open.is_none(), "Discard leaves");
        assert_eq!(saved_text(&f, TALK, 0, 0), "Hello there");
    }

    #[test]
    fn hits_that_keep_the_file_view_do_not_ask() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_talk(&mut harness);
        type_into(&mut harness, None, "!");
        let project = harness.state().listing.selected;
        for hit in [
            crate::state::Hit::Action(QuickAction::Files),
            crate::state::Hit::Entry(project),
        ] {
            harness.state_mut().choose_hit(hit.clone());
            harness.run();
            assert!(
                harness
                    .query_by_label("NPC_Test.umsbt has unsaved edits")
                    .is_none(),
                "{hit:?}"
            );
            assert!(harness.state().open.is_some(), "{hit:?}");
            assert_eq!(
                harness.state().files.as_ref().unwrap().selected.as_deref(),
                Some(TALK),
                "{hit:?}"
            );
        }
    }

    #[test]
    fn back_asks_with_no_file_chosen_in_the_view() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_talk(&mut harness);
        type_into(&mut harness, None, "!");
        let state = harness.state_mut();
        state.files.as_mut().unwrap().selected = None;
        state.open.as_mut().unwrap().path = None;
        harness.run();
        harness.get_by_label("Choose a file on the left.");
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Back to the path")
            .click();
        harness.run();
        harness.get_by_label("NPC_Test.umsbt has unsaved edits");
        assert!(harness.state().open.is_some());
    }

    #[test]
    fn a_report_waits_until_the_file_view_is_left() {
        let f = fixture();
        let mut harness = files_harness(&f);
        // a job started before finishes with its report
        let state = harness.state_mut();
        state.report = Some(crate::state::Report::new(
            "build project".into(),
            Err(anyhow::anyhow!("failed")),
            Vec::new(),
        ));
        state.pane = crate::state::Pane::Report;
        harness.run();
        assert!(harness.state().open.is_some(), "the view stays");
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Back to the path")
            .click();
        harness.run();
        assert!(harness.state().open.is_none());
        assert_eq!(harness.state().pane, crate::state::Pane::Report);
    }

    #[test]
    fn the_rail_keeps_the_answer_to_the_leave_question() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_talk(&mut harness);
        type_into(&mut harness, None, "!");
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::B);
        harness.run();
        assert!(harness.state().open.as_ref().unwrap().folded);
        // a Ctrl K hit for another text file, with the explorer folded
        harness
            .state_mut()
            .choose_hit(crate::state::Hit::File(OTHER.into()));
        harness.run();
        harness.get_by_label("NPC_Test.umsbt has unsaved edits");
        harness.get_by_label("Cancel").click();
        harness.run();
        assert!(
            harness
                .query_by_label("NPC_Test.umsbt has unsaved edits")
                .is_none(),
            "Cancel sticks"
        );
        assert_eq!(
            harness.state().files.as_ref().unwrap().selected.as_deref(),
            Some(TALK)
        );
        // a save with the rail showing is taken into the tree
        harness.get_all_by_label("Save").next().unwrap().click();
        harness.run();
        assert_eq!(harness.state().texts[0].unsaved(), 0);
        assert!(
            harness.state().texts[0].saved.is_none(),
            "the save was marked"
        );
    }

    #[test]
    fn ctrl_k_out_of_the_file_view_asks_about_unsaved_text() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_talk(&mut harness);
        type_into(&mut harness, None, "!");
        let game = harness
            .state()
            .listing
            .entries
            .iter()
            .position(|e| e.name == "game.cia")
            .unwrap();
        harness
            .state_mut()
            .choose_hit(crate::state::Hit::Entry(game));
        harness.run();
        harness.get_by_label("NPC_Test.umsbt has unsaved edits");
        assert!(harness.state().open.is_some());
        assert_eq!(harness.state().listing.selected().unwrap().name, "project/");
        harness.get_by_label("Discard").click();
        harness.run();
        assert!(harness.state().open.is_none());
        assert_eq!(harness.state().listing.selected().unwrap().name, "game.cia");
        // an action hit asks too
        let f = fixture();
        let mut harness = files_harness(&f);
        open_talk(&mut harness);
        type_into(&mut harness, None, "!");
        harness
            .state_mut()
            .choose_hit(crate::state::Hit::Action(QuickAction::Build));
        harness.run();
        harness.get_by_label("NPC_Test.umsbt has unsaved edits");
        assert_eq!(harness.state().action, Some(QuickAction::Files));
        harness.get_by_label("Discard").click();
        harness.run();
        assert_eq!(harness.state().action, Some(QuickAction::Build));
    }

    #[test]
    fn code_for_ghidra_asks_about_unsaved_text() {
        let f = fixture();
        let code = f.dir.path().join("project/0000/exefs");
        std::fs::create_dir_all(&code).unwrap();
        std::fs::write(code.join("code.bin"), [0u8; 16]).unwrap();
        with_text(&f);
        let mut state = state_at(&f, "project/");
        state.elf_allowed = true;
        let mut harness = harness(state);
        harness.get_by_label("Files (F)").click();
        harness.run();
        // the text file is below the fold with exefs open: choose it directly
        harness.state_mut().files.as_mut().unwrap().selected = Some(TALK.into());
        harness.run();
        type_into(&mut harness, None, "!");
        harness.state_mut().files.as_mut().unwrap().selected = Some("0000/exefs/code.bin".into());
        harness.run();
        harness.get_by_label("Code for Ghidra…").click();
        harness.run();
        harness.get_by_label("NPC_Test.umsbt has unsaved edits");
        assert_eq!(harness.state().action, Some(QuickAction::Files));
        harness.get_by_label("Discard").click();
        harness.run();
        assert_eq!(harness.state().action, Some(QuickAction::Elf));
        assert!(harness.state().open.is_none());
    }

    #[test]
    fn close_asks_once_about_unsaved_text() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_talk(&mut harness);
        type_into(&mut harness, None, "!");
        let state = harness.state_mut();
        assert_eq!(crate::close_step(state, true), crate::CloseStep::Hold);
        assert!(
            matches!(&state.status, Some(crate::state::Status::Error(s)) if s.contains("Unsaved text edits"))
        );
        assert_eq!(crate::close_step(state, true), crate::CloseStep::Close);
    }

    #[test]
    fn text_card_search_lists_hits_and_opens_one() {
        let f = fixture();
        with_text(&f);
        let mut harness = harness(state_at(&f, "project/"));
        harness.get_by_label("Text (W)").click();
        harness.run();
        type_into(&mut harness, Some("Find"), "adios");
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
        harness.run();
        assert_eq!(
            harness.query_all_by_label("1 hit in 2 files").count(),
            2,
            "card and status"
        );
        let hit = "Dialogue, NPC_Test.umsbt, Spanish #1 002 - Adios";
        harness.get_by_label(hit).click();
        harness.run();
        assert_eq!(harness.state().action, Some(QuickAction::Files));
        harness.run();
        // the hit's language and message are selected
        harness.get_by_label("Spanish, 002");
    }

    #[test]
    fn text_card_export_then_import_dry_run() {
        let f = fixture();
        with_text(&f);
        let csv = f.dir.path().join("text.csv");
        let mut harness = harness(state_at(&f, "project/"));
        harness.get_by_label("Text (W)").click();
        harness.run();
        harness.get_by_label("Export").click();
        harness.run();
        type_into(&mut harness, Some("Output"), &csv.display().to_string());
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
        harness.run();
        assert!(
            harness
                .query_all_by_label_contains("Exported 6 messages")
                .next()
                .is_some(),
            "{:?} {:?}",
            harness.state().status,
            harness.state().text_card.export_output
        );
        let edited = std::fs::read_to_string(&csv)
            .unwrap()
            .replace(",Bye\r\n", ",Goodbye\r\n");
        std::fs::write(&csv, edited).unwrap();
        harness.get_by_label("Import").click();
        harness.run();
        type_into(&mut harness, Some("CSV"), &csv.display().to_string());
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
        harness.run();
        harness.get_by_label("1 message change");
        assert_eq!(saved_text(&f, TALK, 0, 1), "Bye", "a check writes nothing");
        harness.get_by_label("Apply").click();
        harness.run();
        harness.get_by_label("1 file written");
        assert_eq!(saved_text(&f, TALK, 0, 1), "Goodbye");
    }

    #[test]
    fn a_part_without_messages_shows_so() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_talk(&mut harness);
        harness.get_by_label("French").click();
        harness.run();
        harness.get_by_label("This part has no messages.");
    }

    #[test]
    fn cancel_after_opening_a_hit_stays_on_the_open_file() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_talk(&mut harness);
        type_into(&mut harness, None, "!");
        let hit = citrustool_text::search::Hit {
            path: OTHER.into(),
            class_label: "Dialogue".into(),
            part: 0,
            index: 1,
            label: Some("002".into()),
            line: String::new(),
        };
        harness.state_mut().open_hit(&hit);
        harness.run();
        harness.get_by_label("NPC_Test.umsbt has unsaved edits");
        harness.get_by_label("Cancel").click();
        harness.run();
        harness.run();
        assert!(
            harness
                .query_by_label("NPC_Test.umsbt has unsaved edits")
                .is_none()
        );
        assert_eq!(
            harness.state().files.as_ref().unwrap().selected.as_deref(),
            Some(TALK)
        );
        harness.state_mut().open_hit(&hit);
        harness.run();
        harness.get_by_label("Discard").click();
        harness.run();
        harness.run();
        // the hit's message, not the first one
        harness.get_by_label("English, 002");
    }

    #[test]
    fn close_asks_again_after_a_save() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_talk(&mut harness);
        type_into(&mut harness, None, "!");
        assert_eq!(
            crate::close_step(harness.state_mut(), true),
            crate::CloseStep::Hold
        );
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
        harness.run();
        // a frame of the app without unsaved edits
        assert_eq!(
            crate::close_step(harness.state_mut(), false),
            crate::CloseStep::Open
        );
        type_into(&mut harness, None, "?");
        assert_eq!(
            crate::close_step(harness.state_mut(), true),
            crate::CloseStep::Hold
        );
    }

    #[test]
    fn an_unreadable_file_is_read_again_only_on_refresh() {
        let f = fixture();
        let broken = "0000/romfs/Script/Talk/Broken.umsbt";
        std::fs::create_dir_all(f.dir.path().join("project/0000/romfs/Script/Talk")).unwrap();
        std::fs::write(f.dir.path().join("project").join(broken), [1, 2, 3]).unwrap();
        let mut harness = files_harness(&f);
        harness.get_by_label("Broken.umsbt").click();
        harness.run();
        assert!(
            harness
                .query_all_by_label_contains("cannot be read")
                .next()
                .is_some()
        );
        let good = umsbt_bytes(&[msbt_bytes(&[("001", "Fixed")])]);
        std::fs::write(f.dir.path().join("project").join(broken), &good).unwrap();
        harness.run();
        assert!(
            harness
                .query_all_by_label_contains("cannot be read")
                .next()
                .is_some()
        );
        harness.get_by_label("Refresh").click();
        harness.run();
        harness.run();
        harness.get_by_label("001  Fixed");
    }

    #[test]
    fn literal_braces_are_text_not_chips() {
        // the chip editor's layout: tags in the muted ink
        let job = super::super::text_editor::chip_job(
            "{{b}} {page}x",
            14.0,
            egui::Color32::WHITE,
            egui::Color32::GRAY,
        );
        let chips: Vec<&str> = job
            .sections
            .iter()
            .filter(|s| s.format.color == egui::Color32::GRAY)
            .map(|s| &job.text[s.byte_range.start.0..s.byte_range.end.0])
            .collect();
        assert_eq!(chips, vec!["page"]);
    }
}

#[cfg(test)]
mod preview_tests {
    use super::*;
    use citrustool_text::measure::{LineFit, Run};
    use citrustool_text::msbp::NamedColor;

    #[test]
    fn a_line_draws_colours_sizes_and_tag_chips() {
        let run = |text: &str, color, size, marker| Run {
            text: text.into(),
            color,
            size,
            marker,
        };
        let line = LineFit {
            runs: vec![
                run("a", None, 100, false),
                run("b", Some(2), 150, false),
                run("pause:30", None, 100, true),
                run("c", Some(9), 100, false),
            ],
            ..LineFit::default()
        };
        let colors = [NamedColor {
            index: 2,
            name: Some("Blue".into()),
            rgba: [0, 0, 255, 255],
        }];
        let ink = Ink {
            colors: &colors,
            text: Color32::BLACK,
            muted: Color32::GRAY,
            chip: Color32::LIGHT_GRAY,
        };
        let job = line_job(&line, &ink);
        let formats: Vec<_> = job
            .sections
            .iter()
            .map(|s| (s.format.color, s.format.font_id.size))
            .collect();
        assert_eq!(job.text, "abpause:30c");
        assert_eq!(formats[0], (Color32::BLACK, 14.0));
        assert_eq!(formats[1], (Color32::from_rgb(0, 0, 255), 21.0));
        assert_eq!(formats[2].0, Color32::GRAY);
        assert_eq!(job.sections[2].format.background, Color32::LIGHT_GRAY);
        // tags stand apart from each other and from the text
        assert!(job.sections[2].leading_space > 0.0);
        // a colour the project does not have falls back to the text colour
        assert_eq!(formats[3].0, Color32::BLACK);
    }

    #[test]
    fn text_in_an_archive_opens_from_the_tree() {
        use super::super::tests::{fixture, harness, state_at};
        use citrustool_text::testing::msbt_bytes;
        use citrustool_texture::{lz11, testing::darc_bytes};
        use egui_kittest::kittest::Queryable;
        let f = fixture();
        let archive = darc_bytes(&[
            ("message/a.msbt", msbt_bytes(&[("one", "Hello")])),
            ("message/b.msbt", msbt_bytes(&[("two", "World")])),
        ]);
        let path = f
            .dir
            .path()
            .join("project/0000/romfs/layout/menu_LZ.bin.en");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, lz11::compress(&archive)).unwrap();
        let mut h = harness(state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        // the search for them runs on a thread
        for _ in 0..500 {
            h.run();
            if h.query_by_label("menu_LZ.bin.en").is_some() {
                let ready = h.state().texts.iter().any(|t| t.text.index_ready());
                if ready {
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        h.run();
        h.get_by_label("menu_LZ.bin.en").click();
        h.run();
        assert!(h.query_by_label("2 text files inside").is_some());
        h.get_by_label("message/b.msbt").click();
        h.run();
        let pane = h.state().texts.iter().find(|t| t.member.is_some()).unwrap();
        assert!(
            pane.member
                .as_deref()
                .unwrap()
                .ends_with("::message/b.msbt")
        );
    }

    /// Two archives of one message file each, the search through them done, the view on Files.
    fn two_archives(
        f: &super::super::tests::Fixture,
    ) -> egui_kittest::Harness<'static, crate::state::GuiState> {
        use super::super::tests::{harness, state_at};
        use citrustool_text::testing::msbt_bytes;
        use citrustool_texture::testing::darc_bytes;
        use egui_kittest::kittest::Queryable;
        let folder = f.dir.path().join("project/0000/romfs/layout");
        std::fs::create_dir_all(&folder).unwrap();
        for (name, inside) in [("one_LZ.bin", "first.msbt"), ("two_LZ.bin", "second.msbt")] {
            let archive = darc_bytes(&[(inside, msbt_bytes(&[("one", "Hello")]))]);
            std::fs::write(
                folder.join(name),
                citrustool_texture::lz11::compress(&archive),
            )
            .unwrap();
        }
        let mut h = harness(state_at(f, "project/"));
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

    #[test]
    fn found_text_shows_in_the_tree_without_a_click() {
        use egui_kittest::kittest::Queryable;
        let f = super::super::tests::fixture();
        let h = two_archives(&f);
        assert!(
            h.query_all_by_label("Text").next().is_some(),
            "the archives carry the text tag"
        );
    }

    #[test]
    fn the_text_filter_shows_an_archive_that_holds_text() {
        use egui_kittest::kittest::Queryable;
        let f = super::super::tests::fixture();
        let mut h = two_archives(&f);
        h.state_mut().files.as_mut().unwrap().show = Some(citrustool::front::kinds::Category::Text);
        h.run();
        assert!(h.query_by_label("one_LZ.bin").is_some());
    }

    #[test]
    fn back_and_esc_ask_about_edits_in_an_archive() {
        use egui_kittest::kittest::Queryable;
        let f = super::super::tests::fixture();
        let mut h = two_archives(&f);
        h.get_by_label("one_LZ.bin").click();
        h.run();
        h.get_by_label("first.msbt").click();
        h.run();
        {
            let pane = h.state_mut().text_pane().unwrap();
            let open = pane.open.as_mut().unwrap();
            let (part, index) = (open.part, open.index);
            open.set_draft((part, index), "Changed".into());
        }
        // another file of the project is shown when Back is pressed
        h.get_by_label("Z.bin").click();
        h.run();
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Back to the path")
            .click();
        h.run();
        assert!(h.query_by_label_contains("has unsaved edits").is_some());
        h.get_by_label("Cancel").click();
        h.run();
        assert!(h.state().open.is_some());
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(h.query_by_label_contains("has unsaved edits").is_some());
        h.get_by_label("Discard").click();
        h.run();
        assert!(h.state().open.is_none());
    }

    #[test]
    fn leaving_edits_in_an_archive_for_another_archive_asks() {
        use egui_kittest::kittest::Queryable;
        let f = super::super::tests::fixture();
        let mut h = two_archives(&f);
        h.get_by_label("one_LZ.bin").click();
        h.run();
        h.get_by_label("first.msbt").click();
        h.run();
        {
            let pane = h.state_mut().text_pane().unwrap();
            let open = pane.open.as_mut().unwrap();
            let (part, index) = (open.part, open.index);
            open.set_draft((part, index), "Changed".into());
        }
        h.get_by_label("two_LZ.bin").click();
        h.run();
        h.get_by_label("second.msbt").click();
        h.run();
        assert!(h.query_by_label_contains("has unsaved edits").is_some());
        h.get_by_label("Discard").click();
        h.run();
        let pane = h.state_mut().text_pane().unwrap();
        assert!(pane.member.as_deref().unwrap().ends_with("::second.msbt"));
        assert!(pane.open.as_ref().unwrap().path.ends_with("::second.msbt"));
    }
}
