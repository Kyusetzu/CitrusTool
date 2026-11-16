//! The app settings behind the CitrusTool menu: one sheet each for the keys and seeds, the
//! console, the emulator, the appearance, the keyboard shortcuts and the version.

use eframe::egui::{self, FontFamily, RichText, ThemePreference, Ui};

use super::{PILL, filled, outlined, paint_state_layer, palette, segmented};
use crate::state::{GuiState, Sheet, Status};
use crate::theme::{MEDIUM, Palette};
use citrustool::front::guide;
use citrustool::front::setup::seeddb_ready;
use citrustool::keys_cmd::ExportFormat;

/// The keys the GUI answers to, for the Keyboard shortcuts sheet.
pub const SHORTCUTS: &[(&str, &str)] = &[
    ("X", "Unpack the title, or decompress code"),
    ("B", "Build the project"),
    ("M", "Send the project's changes as a mod"),
    ("F", "The project's files"),
    ("N", "New project from a homebrew ELF"),
    ("E", "Export the code for Ghidra"),
    ("T", "Send the CIA to the 3DS"),
    ("I", "Info"),
    ("V", "Verify"),
    ("Ctrl+Enter", "Run the editor's action"),
    ("Up/Down, PgUp/PgDn", "Move in the list"),
    ("Enter", "Open the selected folder"),
    ("Backspace, Alt+Up", "The parent folder"),
    ("S", "The CitrusTool menu"),
    ("K", "Key details"),
    ("?", "These shortcuts"),
    ("Esc", "Back, or close a sheet"),
];

impl Sheet {
    /// The sheet's heading, also its entry in the CitrusTool menu.
    pub fn title(self) -> &'static str {
        match self {
            Sheet::Keys => "Keys and seeds",
            Sheet::Console => "Console",
            Sheet::Emulator => "Emulator",
            Sheet::Appearance => "Appearance",
            Sheet::Shortcuts => "Keyboard shortcuts",
            Sheet::About => "About CitrusTool",
        }
    }
}

/// The open sheet.
pub(super) fn sheet(ui: &mut Ui, state: &mut GuiState) {
    let Some(sheet) = state.sheet else {
        return;
    };
    let p = palette(ui);
    let key_file = state.key_file();
    let shown = key_file
        .clone()
        .unwrap_or_else(|| std::path::PathBuf::from("keys.txt"));
    let azahar = state.azahar();
    let sections = guide::setup_sections(
        &shown,
        state.keys_count,
        key_file.as_deref().is_some_and(seeddb_ready),
        &guide::GUI_ACTIONS,
        state.settings.console.as_deref(),
        azahar.as_deref(),
    );
    let shows: &[&str] = match sheet {
        Sheet::Keys => &["Keys", "Seeds"],
        Sheet::Console => &["Console"],
        Sheet::Emulator => &["Emulator"],
        _ => &[],
    };
    let idle = state.running().is_none();
    let mut close = false;
    let modal = egui::Modal::new(egui::Id::unique("citrustool-sheet"))
        .frame(super::sheet_frame(ui))
        .show(ui.ctx(), |ui| {
            ui.set_width(600.0);
            ui.heading(sheet.title());
            ui.add_space(12.0);
            egui::ScrollArea::vertical()
                .max_height(ui.ctx().content_rect().height() * 0.7)
                .show(ui, |ui| {
                    for section in sections.iter().filter(|s| shows.contains(&s.title)) {
                        // a sheet of one section has its title as the heading already
                        let title = (section.title != sheet.title()).then_some(section.title);
                        section_head(ui, &p, title, section.status.as_deref());
                        for line in &section.lines {
                            ui.add(
                                egui::Label::new(RichText::new(line).color(p.on_surface_variant))
                                    .wrap(),
                            );
                        }
                        ui.add_space(6.0);
                        match section.title {
                            "Keys" => key_actions(ui, &p, state, idle),
                            "Console" => console_fields(ui, &p, state, idle),
                            "Emulator" => emulator_folder(ui, &p, state),
                            _ => {}
                        }
                        ui.add_space(16.0);
                    }
                    match sheet {
                        Sheet::Appearance => {
                            ui.horizontal(|ui| theme_switch(ui, &p, state));
                        }
                        Sheet::Shortcuts => shortcuts(ui, &p),
                        Sheet::About => about(ui, &p),
                        _ => {}
                    }
                });
            ui.add_space(16.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(outlined(&p, "Close")).on_hover_text("Esc").clicked() {
                    close = true;
                }
            });
        });
    super::ground::top_line(
        &ui.ctx().layer_painter(modal.response.layer_id),
        modal.response.rect,
        crate::look::Look::PANEL_RADIUS,
        ui.ctx().theme(),
    );
    if modal.should_close() {
        close = true;
    }
    if close {
        state.sheet = None;
    }
}

/// A section's title with its status in the ok or warn tone.
fn section_head(ui: &mut Ui, p: &Palette, title: Option<&str>, status: Option<&str>) {
    ui.horizontal(|ui| {
        if let Some(title) = title {
            ui.label(RichText::new(title).family(FontFamily::Name(MEDIUM.into())));
        }
        if let Some(status) = status {
            let colour = if ["Ready", "Set", "Found"]
                .iter()
                .any(|word| status.starts_with(word))
            {
                p.ok
            } else {
                p.warn
            };
            ui.label(RichText::new(status).color(colour));
        }
    });
}

/// The keys and what they do.
fn shortcuts(ui: &mut Ui, p: &Palette) {
    egui::Grid::new("shortcuts")
        .num_columns(2)
        .spacing([24.0, 8.0])
        .show(ui, |ui| {
            for (keys, what) in SHORTCUTS {
                ui.label(RichText::new(*keys).monospace().color(p.on_surface_variant));
                ui.label(*what);
                ui.end_row();
            }
        });
}

/// The version, and where the keys come from.
fn about(ui: &mut Ui, p: &Palette) {
    ui.label(RichText::new("CitrusTool").family(FontFamily::Name(MEDIUM.into())));
    ui.label(concat!("Version ", env!("CARGO_PKG_VERSION")));
    ui.label("Licence: none yet; CitrusTool is a private project.");
    ui.add_space(6.0);
    ui.add(
        egui::Label::new(
            RichText::new(
                "Unpacks and rebuilds Nintendo 3DS titles. It ships no keys: they come from your own console.",
            )
            .color(p.on_surface_variant),
        )
        .wrap(),
    );
}

/// Putting the keys in place: from a console dump or an existing key file.
pub(super) fn key_actions(ui: &mut Ui, p: &Palette, state: &mut GuiState, idle: bool) {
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
        let has_keys = state.keys_count.is_some();
        if ui
            .add_enabled(idle && has_keys, outlined(p, "Export key file…"))
            .on_hover_text("Writes the keys for another emulator, in the format chosen beside")
            .clicked()
            && let Some(file) = rfd::FileDialog::new()
                .set_directory(&start)
                .set_file_name(match state.keys_format {
                    ExportFormat::Azahar => "keys.txt",
                    ExportFormat::Legacy => "aes_keys.txt",
                })
                .save_file()
        {
            let format = state.keys_format;
            state.export_keys(file, format);
        }
        let formats = [
            (ExportFormat::Azahar, "Azahar"),
            (ExportFormat::Legacy, "Citra"),
        ];
        if let Some(format) = segmented(ui, p, &formats, Some(state.keys_format)) {
            state.keys_format = format;
        }
        if ui
            .add_enabled(idle, outlined(p, "Show key details"))
            .clicked()
        {
            state.keys_status();
            state.sheet = None;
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

/// The 3DS on the network: its address, ftpd's port and the folder CIAs are copied to.
fn console_fields(ui: &mut Ui, p: &Palette, state: &mut GuiState, idle: bool) {
    let mut changed = false;
    egui::Grid::new("console-fields")
        .num_columns(2)
        .spacing([16.0, 8.0])
        .show(ui, |ui| {
            let label = ui.label("Address");
            let mut address = state.settings.console.clone().unwrap_or_default();
            let field = ui
                .add(super::text_input(
                    egui::TextEdit::singleline(&mut address).hint_text("192.168.1.30"),
                ))
                .labelled_by(label.id);
            if field.changed() {
                let address = address.trim();
                state.settings.console = (!address.is_empty()).then(|| address.to_string());
                changed = true;
            }
            ui.end_row();
            let label = ui.label("FTP port");
            let mut port = state.settings.ftp_port.to_string();
            let field = ui
                .add(super::text_input(
                    egui::TextEdit::singleline(&mut port).desired_width(80.0),
                ))
                .labelled_by(label.id);
            if field.changed()
                && let Some(port) = citrustool::front::settings::parse_port(&port)
            {
                state.settings.ftp_port = port;
                changed = true;
            }
            ui.end_row();
            let label = ui.label("CIA folder");
            let field = ui
                .add(super::text_input(egui::TextEdit::singleline(
                    &mut state.settings.cia_folder,
                )))
                .labelled_by(label.id);
            changed |= field.changed();
            ui.end_row();
        });
    if changed {
        state.save_settings();
    }
    let ready = idle && state.settings.console.is_some();
    if ui
        .add_enabled(ready, outlined(p, "Test connection"))
        .on_hover_text("Logs in to ftpd on the 3DS and out again")
        .clicked()
    {
        state.test_connection();
    }
    if let Some(result) = &state.console_result {
        let (text, colour) = match result {
            Status::Info(text) => (text, p.on_surface_variant),
            Status::Error(text) => (text, p.error),
        };
        ui.add(egui::Label::new(RichText::new(text).color(colour)).wrap());
    }
}

/// AzaharPlus's data folder, when it is not where CitrusTool looks.
fn emulator_folder(ui: &mut Ui, p: &Palette, state: &mut GuiState) {
    ui.horizontal_wrapped(|ui| {
        if ui.add(outlined(p, "Choose folder…")).clicked()
            && let Some(dir) = rfd::FileDialog::new().pick_folder()
        {
            state.settings.azahar_dir = Some(dir);
            state.save_settings();
        }
        if state.settings.azahar_dir.is_some() && ui.add(outlined(p, "Find it again")).clicked() {
            state.settings.azahar_dir = None;
            state.save_settings();
        }
    });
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
