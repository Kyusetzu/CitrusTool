//! The sidebar: the folder list, and below it the quick actions of the selection.

use eframe::egui::{self, RichText, Ui};

use super::{list, palette};
use crate::state::GuiState;
use citrustool::front::actions::quick_actions;

/// The height of one quick-action row.
const ACTION_ROW: f32 = 30.0;

/// The list, with the selection's quick actions underneath.
pub(super) fn sidebar(ui: &mut Ui, state: &mut GuiState) {
    let p = palette(ui);
    let actions = state
        .listing
        .selected()
        .map(|entry| quick_actions(&entry.kind, state.elf_allowed))
        .unwrap_or_default();
    let spacing = ui.spacing().item_spacing.y;
    let panel = if actions.is_empty() {
        0.0
    } else {
        actions.len() as f32 * (ACTION_ROW + spacing) + 16.0
    };
    let list_height = (ui.available_height() - panel).max(80.0);
    ui.allocate_ui(egui::vec2(ui.available_width(), list_height), |ui| {
        list::folder_list(ui, state);
    });
    if actions.is_empty() {
        return;
    }
    ui.separator();
    for action in actions {
        let selected = state.action == Some(action);
        let button = egui::Button::selectable(selected, action.label())
            .right_text(
                RichText::new(action.key().to_string())
                    .monospace()
                    .color(p.on_surface_variant),
            )
            .min_size(egui::vec2(ui.available_width(), ACTION_ROW));
        let response = ui.add(button);
        let name = format!("{} ({})", action.label(), action.key());
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, &name));
        if response.clicked() {
            state.choose_action(action);
        }
    }
}
