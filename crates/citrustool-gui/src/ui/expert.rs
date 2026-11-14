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
    if let Some(tab) = tab_bar(ui, p, pane.view.tab) {
        pane.view.tab = tab;
    }
    ui.add_space(8.0);
    let height = ui.available_height() - 64.0;
    match pane.view.tab {
        ExpertTab::Editor => super::text_editor_tab::editor_tab(ui, p, pane, height),
        ExpertTab::Messages => super::text_tabs::messages_tab(ui, p, pane, height),
        ExpertTab::Source => super::text_tabs::source_tab(ui, p, pane, height),
        ExpertTab::Languages => super::text_tabs::languages_tab(ui, p, pane, height),
        tab => {
            ui.allocate_ui(egui::vec2(ui.available_width(), height), |ui| {
                ui.set_min_height(height);
                ui.label(RichText::new(not_yet(tab)).color(p.on_surface_variant));
            });
        }
    }
    buttons(ui, p, pane);
}

/// What a tab that is not built yet will show, in one line.
pub(super) fn not_yet(tab: ExpertTab) -> &'static str {
    match tab {
        ExpertTab::Editor | ExpertTab::Messages | ExpertTab::Source | ExpertTab::Languages => "",
        ExpertTab::Tags => "Not yet: every tag of the MSBP and the profile, and where it is used.",
        ExpertTab::Limits => {
            "Not yet: the limits from the game profile and the messages that break one."
        }
        ExpertTab::Format => "Not yet: the file's sections, header, attributes and styles.",
    }
}

/// Ctrl Tab and Ctrl Shift Tab change the tab; Ctrl F and Ctrl H open the find bar (with the
/// pattern or the replacement focused) in the Editor tab.
fn keys(ui: &mut Ui, pane: &mut TextPane) {
    let shortcut = |ui: &mut Ui, modifiers, key| {
        ui.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(modifiers, key)))
    };
    // Shift first: Ctrl Tab would match Ctrl Shift Tab too
    if shortcut(
        ui,
        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        egui::Key::Tab,
    ) {
        pane.view.tab = pane.view.tab.step(-1);
    } else if shortcut(ui, egui::Modifiers::COMMAND, egui::Key::Tab) {
        pane.view.tab = pane.view.tab.step(1);
    }
    for (key, replace) in [(egui::Key::F, false), (egui::Key::H, true)] {
        if shortcut(ui, egui::Modifiers::COMMAND, key) {
            pane.view.tab = ExpertTab::Editor;
            let find = pane.view.find.get_or_insert_with(Default::default);
            find.focus = Some(replace);
        }
    }
}

/// The tab row: the current tab in the medium weight with a line under it (shape, not only
/// tone). The tab clicked this frame, if it is a new one.
fn tab_bar(ui: &mut Ui, p: &Palette, current: ExpertTab) -> Option<ExpertTab> {
    let mut chosen = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for tab in ExpertTab::ALL {
            let selected = tab == current;
            let mut text = RichText::new(tab.label()).color(if selected {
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
    ui.separator();
    chosen
}

/// Save, Revert, Restore original file, and what the last one did.
fn buttons(ui: &mut Ui, p: &Palette, pane: &mut TextPane) {
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let (part, index) = (open.part, open.index);
    let mut save = false;
    let mut revert = false;
    let mut restore = false;
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(open.unsaved() > 0, filled(p, "Save"))
            .on_hover_text("Save the file (Ctrl+S)")
            .clicked()
        {
            save = true;
        }
        if ui
            .add_enabled(
                open.drafts.contains_key(&(part, index)),
                outlined(p, "Revert"),
            )
            .on_hover_text("Drop the unsaved edit of this message")
            .clicked()
        {
            revert = true;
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
    save |= ui.input_mut(|i| {
        i.consume_shortcut(&egui::KeyboardShortcut::new(
            egui::Modifiers::COMMAND,
            egui::Key::S,
        ))
    });
    if revert {
        open.drafts.remove(&(part, index));
        pane.view.raw_text = None;
    }
    if save && open.unsaved() > 0 {
        pane.save();
    }
    if restore {
        pane.restore_file();
    }
}
