//! The expert view of a text file, in the file view's middle: seven tabs (Editor, Messages,
//! Source, Languages, Tags, Limits, Format) over the open file, and Save, Revert and Restore
//! under them. Ctrl Tab and Ctrl Shift Tab go through the tabs.

use eframe::egui::{self, FontFamily, RichText, Ui};

use super::{filled, outlined};
use crate::state::Status;
use crate::text::{ExpertTab, TextPane};
use crate::theme::{MEDIUM, Palette};

/// The expert view's content, drawn in the file view's middle.
pub(super) fn expert(ui: &mut Ui, p: &Palette, pane: &mut TextPane) {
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
        ui.label(RichText::new(facts.join(", ")).color(p.on_surface_variant));
    });
    ui.add_space(4.0);
    let tabs = ExpertTab::ALL.map(|t| (t, t.label()));
    if let Some(tab) = tab_bar(ui, p, &tabs, pane.view.tab) {
        pane.view.tab = tab;
    }
    ui.add_space(8.0);
    let height = ui.available_height() - 64.0;
    match pane.view.tab {
        ExpertTab::Editor => super::text_editor_tab::editor_tab(ui, p, pane, height),
        ExpertTab::Messages => super::text_tabs::messages_tab(ui, p, pane, height),
        ExpertTab::Source => super::text_tabs::source_tab(ui, p, pane, height),
        ExpertTab::Languages => super::text_tabs::languages_tab(ui, p, pane, height),
        ExpertTab::Tags => super::text_info_tabs::tags_tab(ui, p, pane, height),
        ExpertTab::Limits => super::text_info_tabs::limits_tab(ui, p, pane, height),
        ExpertTab::Format => super::text_info_tabs::format_tab(ui, p, pane, height),
    }
    buttons(ui, p, pane);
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
    for (key, replace) in [(egui::Key::F, false), (egui::Key::H, true)] {
        if shortcut(ui, egui::Modifiers::COMMAND, key) {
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
    if shortcut(ui, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT) {
        Some(-1)
    } else if shortcut(ui, egui::Modifiers::COMMAND) {
        Some(1)
    } else {
        None
    }
}

/// The tab row: the current tab in the medium weight with a line under it (shape, not only
/// tone). The tab clicked this frame, if it is a new one.
pub(super) fn tab_bar<T: Copy + PartialEq>(
    ui: &mut Ui,
    p: &Palette,
    tabs: &[(T, &str)],
    current: T,
) -> Option<T> {
    let mut chosen = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for &(tab, label) in tabs {
            let selected = tab == current;
            let mut text = RichText::new(label).color(if selected {
                p.on_surface
            } else {
                p.on_surface_variant
            });
            if selected {
                text = text.family(FontFamily::Name(MEDIUM.into()));
            }
            let response =
                ui.add(egui::Button::selectable(selected, text).frame_when_inactive(false));
            if selected {
                let r = response.rect;
                let line = egui::Rect::from_min_max(
                    egui::pos2(r.left() + 6.0, r.bottom() - 2.0),
                    egui::pos2(r.right() - 6.0, r.bottom()),
                );
                ui.painter().rect_filled(line, 1.0, p.on_surface);
            }
            if response.clicked() && !selected {
                chosen = Some(tab);
            }
        }
    });
    super::rule(ui);
    chosen
}

/// Save, Revert, Revert all (after a question), Restore original file, and what the last one
/// did.
fn buttons(ui: &mut Ui, p: &Palette, pane: &mut TextPane) {
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    // the question goes once nothing is left to drop
    pane.view.revert_all &= open.unsaved() > 0;
    let asked = pane.view.revert_all;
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
                .color(p.warn),
            );
            if ui.add(filled(p, "Drop all edits")).clicked() {
                revert_all = Some(true);
            }
            if ui.add(outlined(p, "Keep them")).clicked() {
                revert_all = Some(false);
            }
        });
    }
    ui.horizontal(|ui| {
        if ui
            .add_enabled(open.unsaved() > 0, filled(p, "Save"))
            .on_hover_text("Save the file (Ctrl+S)")
            .clicked()
        {
            save = true;
        }
        if ui
            .add_enabled(open.has_edit((part, index)), outlined(p, "Revert"))
            .on_hover_text("Drop the unsaved edit of this message")
            .clicked()
        {
            revert = true;
        }
        if ui
            .add_enabled(open.unsaved() > 0 && !asked, outlined(p, "Revert all"))
            .on_hover_text("Drop every unsaved edit of this file (asks first)")
            .clicked()
        {
            pane.view.revert_all = true;
        }
        if ui
            .add_enabled(
                open.original.is_some(),
                outlined(p, "Restore original file"),
            )
            .on_hover_text("Put the whole file back as unpacked; unsaved edits are dropped")
            .clicked()
        {
            restore = true;
        }
        if let Some(result) = &open.result {
            let (line, tone) = match result {
                Status::Info(line) => (line, p.ok),
                Status::Error(line) => (line, p.warn),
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
