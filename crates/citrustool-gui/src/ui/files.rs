//! The Files sub-module: a project's files with what changed since unpacking.

use eframe::egui::Ui;

use crate::state::GuiState;
use crate::theme::Palette;

/// The project's files (filled in by the Files task).
pub(super) fn files(ui: &mut Ui, _p: &Palette, state: &mut GuiState) {
    if state.files.is_none() {
        ui.label("Reading the project's files…");
    }
}
