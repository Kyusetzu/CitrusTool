//! Setup: what CitrusTool needs and where it goes. Keys (from a console dump or an existing key
//! file), seeds, how to play what was built, and the appearance.

use eframe::egui::{self, FontFamily, Frame, RichText, ThemePreference, Ui};

use super::{PILL, filled, outlined, paint_state_layer, palette, segmented};
use crate::state::{GuiState, Status};
use crate::theme::{MEDIUM, Palette};
use citrustool::front::guide;
use citrustool::front::setup::seeddb_ready;

/// The setup sheet, while it is open.
pub(super) fn setup(ui: &mut Ui, state: &mut GuiState) {
    if !state.setup_open {
        return;
    }
    let p = palette(ui);
    let key_file = state.key_file();
    let shown = key_file
        .clone()
        .unwrap_or_else(|| std::path::PathBuf::from("keys.txt"));
    let sections = guide::setup_sections(
        &shown,
        state.keys_count,
        key_file.as_deref().is_some_and(seeddb_ready),
        &guide::GUI_ACTIONS,
        None,
        None,
    );
    let idle = state.running().is_none();
    let mut close = false;
    let frame = Frame::new()
        .fill(p.container_high)
        .corner_radius(ui.visuals().window_corner_radius)
        .shadow(ui.visuals().window_shadow)
        .inner_margin(ui.spacing().window_margin);
    let modal = egui::Modal::new(egui::Id::unique("citrustool-setup"))
        .frame(frame)
        .show(ui.ctx(), |ui| {
            ui.set_width(640.0);
            ui.heading("Setup");
            ui.add_space(12.0);
            egui::ScrollArea::vertical()
                .max_height(ui.ctx().content_rect().height() * 0.7)
                .show(ui, |ui| {
                    for section in &sections {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(section.title)
                                    .family(FontFamily::Name(MEDIUM.into())),
                            );
                            if let Some(status) = &section.status {
                                let colour = if status.starts_with("Ready") {
                                    p.ok
                                } else {
                                    p.warn
                                };
                                ui.label(RichText::new(status).color(colour));
                            }
                        });
                        for line in &section.lines {
                            ui.add(
                                egui::Label::new(RichText::new(line).color(p.on_surface_variant))
                                    .wrap(),
                            );
                        }
                        if section.title == "Keys" {
                            ui.add_space(6.0);
                            key_actions(ui, &p, state, idle);
                        }
                        ui.add_space(16.0);
                    }
                    ui.label(RichText::new("Appearance").family(FontFamily::Name(MEDIUM.into())));
                    ui.add_space(4.0);
                    ui.horizontal(|ui| theme_switch(ui, &p, state));
                });
            ui.add_space(16.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(outlined(&p, "Close")).on_hover_text("Esc").clicked() {
                    close = true;
                }
            });
        });
    if modal.should_close() {
        close = true;
    }
    if close {
        state.setup_open = false;
    }
}

/// Putting the keys in place: from a console dump or an existing key file.
fn key_actions(ui: &mut Ui, p: &Palette, state: &mut GuiState, idle: bool) {
    let start = state.listing.dir.clone();
    ui.horizontal_wrapped(|ui| {
        let dump = ui.add_enabled(idle, filled(p, "Use console dump…"));
        if idle {
            paint_state_layer(ui, &dump, p.on_primary, PILL);
        }
        if dump.clicked()
            && let Some(dir) = rfd::FileDialog::new().set_directory(&start).pick_folder()
        {
            state.setup_from_dump(dir);
        }
        if ui
            .add_enabled(idle, outlined(p, "Import key file…"))
            .clicked()
            && let Some(file) = rfd::FileDialog::new().set_directory(&start).pick_file()
        {
            state.setup_import(file);
        }
        if ui
            .add_enabled(idle, outlined(p, "Show key details"))
            .clicked()
        {
            state.keys_status();
            state.setup_open = false;
        }
    });
    // also for a key file that exists but cannot be read: it can only be replaced
    if state.key_file().is_some_and(|file| file.exists()) {
        ui.checkbox(&mut state.replace_keys, "Replace the existing keys");
    }
    if let Some(result) = &state.setup_result {
        let (text, colour) = match result {
            Status::Info(text) => (text, p.on_surface_variant),
            Status::Error(text) => (text, p.error),
        };
        ui.add(egui::Label::new(RichText::new(text).color(colour)).wrap());
    }
}

/// The light/dark switch: a segmented button of System, Light and Dark.
fn theme_switch(ui: &mut Ui, p: &Palette, state: &mut GuiState) {
    let choices = [
        (ThemePreference::System, "System"),
        (ThemePreference::Light, "Light"),
        (ThemePreference::Dark, "Dark"),
    ];
    if let Some(choice) = segmented(ui, p, &choices, Some(state.theme)) {
        state.set_theme(choice);
        ui.ctx().set_theme(choice);
    }
}
