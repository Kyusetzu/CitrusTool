//! The expert view of a text file, in the file view's middle: seven tabs (Editor, Messages,
//! Source, Languages, Tags, Limits, Format) over the open file, and Save, Revert and Restore
//! under them. Ctrl Tab and Ctrl Shift Tab go through the tabs.

use eframe::egui::{self, FontFamily, RichText, Ui};

use crate::icons::Icon;
use crate::keys::ALWAYS_CTRL;
use crate::scheme::Roles;
use crate::state::Status;
use crate::text::{ExpertTab, TextPane};
use crate::theme::MEDIUM;
use crate::widgets;

/// The room the view needs; a smaller window scrolls it.
const MIN: egui::Vec2 = egui::vec2(760.0, 420.0);

/// The expert view's content, drawn in the file view's middle.
pub(super) fn expert(ui: &mut Ui, roles: &Roles, pane: &mut TextPane) {
    let Some(open) = pane.open.as_ref() else {
        return;
    };
    let name = open
        .path
        .rsplit('/')
        .next()
        .unwrap_or(&open.path)
        .to_string();
    let parts = open.file.parts.len();
    let unsaved = open.unsaved();
    let class = open.class;
    keys(ui, pane);
    super::at_least(ui, "text-expert", MIN, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(&name)
                    .family(FontFamily::Name(MEDIUM.into()))
                    .size(18.0),
            );
            let mut facts = vec![class.map_or("Text file", |c| c.label.as_str()).to_string()];
            if parts > 1 {
                facts.push(format!("{parts} languages"));
            }
            if unsaved > 0 {
                facts.push(format!("{unsaved} unsaved"));
            }
            ui.label(RichText::new(facts.join(", ")).color(roles.on_surface_variant));
        });
        let tabs = ExpertTab::ALL.map(|t| (t, t.label()));
        if let Some(tab) = tab_bar(ui, &tabs, pane.view.tab) {
            pane.view.tab = tab;
        }
        ui.add_space(6.0);
        // the buttons under the tab, and the question above them
        let rows = if pane.view.revert_all { 2.0 } else { 1.0 };
        let height = ui.available_height() - 14.0 - rows * 46.0;
        let gf = pane.is_gf();
        match pane.view.tab {
            ExpertTab::Source | ExpertTab::Languages if gf => {
                super::text_info_tabs::not_for_gf(ui, roles)
            }
            ExpertTab::Tags if gf => super::text_info_tabs::gf_codes_tab(ui, roles, pane),
            ExpertTab::Format if gf => super::text_info_tabs::gf_format_tab(ui, roles, pane),
            ExpertTab::Editor => super::text_editor_tab::editor_tab(ui, roles, pane, height),
            ExpertTab::Messages => super::text_tabs::messages_tab(ui, roles, pane, height),
            ExpertTab::Source => super::text_tabs::source_tab(ui, roles, pane, height),
            ExpertTab::Languages => super::text_tabs::languages_tab(ui, roles, pane, height),
            ExpertTab::Tags => super::text_info_tabs::tags_tab(ui, roles, pane, height),
            ExpertTab::Limits => super::text_info_tabs::limits_tab(ui, roles, pane, height),
            ExpertTab::Format => super::text_info_tabs::format_tab(ui, roles, pane, height),
        }
        buttons(ui, roles, pane);
    });
    // a file-wide check waiting for the edits to rest draws again then, whatever the tab
    if pane.settling() {
        // once rested, they run here, so a tab that does not show them stops asking
        pane.size_report();
        pane.violations();
        if pane.settling() {
            ui.ctx().request_repaint_after(pane.idle);
        }
    }
}

/// Ctrl Tab and Ctrl Shift Tab change the tab; Ctrl F and Ctrl H open the find bar (with the
/// pattern or the replacement focused) in the Editor tab.
fn keys(ui: &mut Ui, pane: &mut TextPane) {
    let shortcut = |ui: &mut Ui, modifiers, key| {
        ui.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(modifiers, key)))
    };
    if let Some(step) = super::expert::tab_step(ui) {
        pane.view.tab = pane.view.tab.step(step);
    }
    for (modifiers, key, replace) in [
        (egui::Modifiers::COMMAND, egui::Key::F, false),
        (ALWAYS_CTRL, egui::Key::H, true),
    ] {
        if shortcut(ui, modifiers, key) {
            pane.view.tab = ExpertTab::Editor;
            let find = pane.view.find.get_or_insert_with(Default::default);
            find.focus = Some(replace);
        }
    }
}

/// Ctrl Tab (1) or Ctrl Shift Tab (-1) pressed this frame, consumed: the step every expert
/// view's tab row takes.
pub(super) fn tab_step(ui: &mut Ui) -> Option<isize> {
    let shortcut = |ui: &mut Ui, modifiers| {
        ui.input_mut(|i| {
            i.consume_shortcut(&egui::KeyboardShortcut::new(modifiers, egui::Key::Tab))
        })
    };
    // Shift first: Ctrl Tab would match Ctrl Shift Tab too
    if shortcut(ui, ALWAYS_CTRL | egui::Modifiers::SHIFT) {
        Some(-1)
    } else if shortcut(ui, ALWAYS_CTRL) {
        Some(1)
    } else {
        None
    }
}

/// The tab row of an expert view. The tab clicked this frame, if it is a new one.
pub(super) fn tab_bar<T: Copy + PartialEq>(
    ui: &mut Ui,
    tabs: &[(T, &str)],
    current: T,
) -> Option<T> {
    let t = crate::look::of(ui);
    let labels: Vec<&str> = tabs.iter().map(|(_, label)| *label).collect();
    let mut at = tabs
        .iter()
        .position(|(tab, _)| *tab == current)
        .unwrap_or(0);
    widgets::tabs(ui, &t, &labels, &mut at).map(|i| tabs[i].0)
}

/// Save, Revert, Revert all (after a question), Restore original file, and what the last one
/// did.
fn buttons(ui: &mut Ui, roles: &Roles, pane: &mut TextPane) {
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    // the question goes once nothing is left to drop
    pane.view.revert_all &= open.unsaved() > 0;
    let asked = pane.view.revert_all;
    let t = crate::look::of(ui);
    let (part, index) = (open.part, open.index);
    let mut save = false;
    let mut revert = false;
    let mut restore = false;
    let mut revert_all = None;
    ui.add_space(6.0);
    if asked {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "Drop all {} of this file?",
                    citrustool::front::text::count(open.unsaved(), "unsaved edit", "unsaved edits")
                ))
                .color(roles.warning),
            );
            if ui.add(widgets::filled(&t, "Drop all edits")).clicked() {
                revert_all = Some(true);
            }
            if ui.add(widgets::tonal(&t, "Keep them")).clicked() {
                revert_all = Some(false);
            }
        });
    }
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                open.unsaved() > 0,
                widgets::filled(&t, "Save").icon(Icon::Save),
            )
            .on_hover_text(shortcut!("Save the file (", "+S)"))
            .clicked()
        {
            save = true;
        }
        if ui
            .add_enabled(
                open.has_edit((part, index)),
                widgets::tonal(&t, "Revert").icon(Icon::Undo),
            )
            .on_hover_text("Drop the unsaved edit of this message")
            .clicked()
        {
            revert = true;
        }
        if ui
            .add_enabled(
                open.unsaved() > 0 && !asked,
                widgets::text(&t, "Revert all"),
            )
            .on_hover_text("Drop every unsaved edit of this file (asks first)")
            .clicked()
        {
            pane.view.revert_all = true;
        }
        if ui
            .add_enabled(
                open.original.is_some(),
                widgets::text(&t, "Restore original file").icon(Icon::History),
            )
            .on_hover_text("Put the whole file back as unpacked; unsaved edits are dropped")
            .clicked()
        {
            restore = true;
        }
        if let Some(result) = &open.result {
            let (line, tone) = match result {
                Status::Info(line) => (line, roles.success),
                Status::Error(line) => (line, roles.warning),
            };
            ui.add(egui::Label::new(RichText::new(line).color(tone)).truncate());
        }
    });
    save |= ui.is_enabled()
        && ui.input_mut(|i| {
            i.consume_shortcut(&egui::KeyboardShortcut::new(
                egui::Modifiers::COMMAND,
                egui::Key::S,
            ))
        });
    if revert {
        open.remove_draft((part, index));
        pane.view.raw_text = None;
    }
    let save = save && open.unsaved() > 0;
    match revert_all {
        Some(true) => pane.revert_all(),
        Some(false) => pane.view.revert_all = false,
        None => {}
    }
    if save {
        pane.save();
    }
    if restore {
        pane.restore_file();
    }
}

/// "1,234 B".
pub(super) fn bytes_text(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    format!("{out} B")
}

/// Up to `rows` lines of `per` bytes as hex and ASCII.
pub(super) fn hex_lines(ui: &mut Ui, bytes: &[u8], per: usize, rows: usize) {
    for (n, line) in bytes.chunks(per).take(rows).enumerate() {
        let hex: Vec<String> = line.iter().map(|b| format!("{b:02X}")).collect();
        let text: String = line
            .iter()
            .map(|&b| {
                if b.is_ascii_graphic() || b == b' ' {
                    b as char
                } else {
                    '.'
                }
            })
            .collect();
        ui.label(
            RichText::new(format!(
                "{:04X}  {:<w$}  {text}",
                n * per,
                hex.join(" "),
                w = per * 3 - 1
            ))
            .monospace()
            .size(11.0),
        );
    }
}
