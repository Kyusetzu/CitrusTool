//! The workbench: what the selection is and the one job it offers. A title gets the Unpack card,
//! a project the Build card, anything else the Start card with the three steps. Info and Verify
//! sit below as details, with their report.

use eframe::egui::{self, Align, CornerRadius, FontFamily, Frame, Layout, Margin, RichText, Ui};

use super::list::row_texts;
use super::report;
use super::{
    BROWSE_WIDTH, PILL, file_name, filled, outlined, paint_state_layer, palette, segmented, tonal,
};
use crate::state::{Form, GuiState, Pane};
use crate::theme::{MEDIUM, Palette};
use citrustool::front::guide::{self, Target};
use citrustool::front::listing::EntryKind;
use citrustool::front::requests::{BUILD_MODES, BuildRequest, field};

/// The workbench for the selection: its job card with Info and Verify below, or (after one of
/// them) their report, which then has the room.
pub(super) fn workbench(ui: &mut Ui, state: &mut GuiState) {
    let p = palette(ui);
    let selected = state.listing.selected().cloned();
    let Some(entry) = selected.filter(|_| state.form.is_some()) else {
        start_card(ui, &p);
        ui.add_space(12.0);
        report::report(ui, state, None);
        return;
    };
    let (name, detail) = row_texts(&entry);
    ui.add(egui::Label::new(RichText::new(name).heading()).truncate());
    if let Some(detail) = detail {
        ui.label(RichText::new(detail).color(p.on_surface_variant));
    }
    // the file name and title ID, readable without hovering
    ui.add(
        egui::Label::new(
            RichText::new(file_line(&entry))
                .color(p.on_surface_variant)
                .small(),
        )
        .wrap(),
    );
    ui.add_space(12.0);
    let title = matches!(entry.kind, EntryKind::Title(_));
    let job = if title { "Unpack" } else { "Build" };
    if state.pane == Pane::Report && state.report.is_some() {
        report::report(ui, state, Some(job));
        return;
    }
    if let Some(Form::Broken { error, .. }) = &state.form {
        let error = error.clone();
        card(ui, &p, |ui| {
            ui.label(
                RichText::new("This project cannot be built.")
                    .family(FontFamily::Name(MEDIUM.into())),
            );
            ui.add(egui::Label::new(RichText::new(error).color(p.error)).wrap());
        });
    } else if title {
        unpack_card(ui, &p, state);
    } else {
        build_card(ui, &p, state);
    }
    ui.add_space(12.0);
    details_row(ui, &p, state, title);
}

/// The selected entry's file name, and its title ID when known.
fn file_line(entry: &citrustool::front::listing::Entry) -> String {
    match entry.title.as_ref().and_then(|t| t.title_id) {
        Some(id) => format!("{} · Title ID {id:016X}", entry.name),
        None => entry.name.clone(),
    }
}

/// A card: a tonal surface with a generous inset.
fn card<R>(ui: &mut Ui, p: &Palette, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(p.container_low)
        .corner_radius(CornerRadius::same(16))
        .inner_margin(Margin::same(20))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// The card's one primary button, at the right; whether it was pressed.
fn primary_button(ui: &mut Ui, p: &Palette, text: &str, hint: &str, enabled: bool) -> bool {
    // one row high: a right-to-left layout would otherwise take all the height left
    let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
        let response = ui.add_enabled(enabled, filled(p, text));
        if enabled {
            paint_state_layer(ui, &response, p.on_primary, PILL);
        }
        response
            .on_hover_text(hint)
            .on_disabled_hover_text("An action is running")
            .clicked()
    })
    .inner
}

/// The three steps when nothing to work on is selected.
fn start_card(ui: &mut Ui, p: &Palette) {
    ui.label(RichText::new("Unpack, change, build again").heading());
    ui.add_space(12.0);
    card(ui, p, |ui| {
        for (i, step) in guide::start_steps().iter().enumerate() {
            if i > 0 {
                ui.add_space(14.0);
            }
            ui.horizontal_top(|ui| {
                ui.label(
                    RichText::new(format!("{}", i + 1))
                        .family(FontFamily::Name(MEDIUM.into()))
                        .color(p.on_surface_variant),
                );
                ui.vertical(|ui| {
                    ui.label(RichText::new(step.title).family(FontFamily::Name(MEDIUM.into())));
                    ui.add(
                        egui::Label::new(RichText::new(&step.body).color(p.on_surface_variant))
                            .wrap(),
                    );
                });
            });
        }
    });
}

/// Unpacking the selected title into a project folder.
fn unpack_card(ui: &mut Ui, p: &Palette, state: &mut GuiState) {
    let browse_dir = state.listing.dir.clone();
    let idle = state.running().is_none();
    let keys_missing = state.keys_count.is_none();
    let mut run = false;
    let mut open_setup = false;
    let Some(Form::Unpack(request)) = &mut state.form else {
        return;
    };
    card(ui, p, |ui| {
        ui.label(
            RichText::new("Unpack into a project folder you can edit.")
                .family(FontFamily::Name(MEDIUM.into())),
        );
        ui.add_space(10.0);
        egui::Grid::new("unpack-fields")
            .num_columns(2)
            .spacing([16.0, 10.0])
            .show(ui, |ui| {
                let (_, entered) = output_row(ui, p, &mut request.output, &browse_dir, false);
                run |= entered;
                ui.label("");
                ui.checkbox(&mut request.replace, "Replace if it exists");
                ui.end_row();
            });
        if keys_missing {
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Encrypted titles need your console's keys.").color(p.warn));
                if ui.link("Setup…").clicked() {
                    open_setup = true;
                }
            });
        }
        ui.add_space(8.0);
        if primary_button(ui, p, "Unpack", "Unpack the title (X)", idle) {
            run = true;
        }
    });
    if open_setup {
        state.setup_open = true;
    }
    if run {
        state.run_form();
    }
}

/// Building the selected project into an installable file.
fn build_card(ui: &mut Ui, p: &Palette, state: &mut GuiState) {
    let browse_dir = state.listing.dir.clone();
    let idle = state.running().is_none();
    let built = state.built.clone();
    let mut run = false;
    let Some(Form::Build(request)) = &mut state.form else {
        return;
    };
    let project = request.project.clone();
    card(ui, p, |ui| {
        ui.label(
            RichText::new("Pack the project into an installable file.")
                .family(FontFamily::Name(MEDIUM.into())),
        );
        ui.add_space(10.0);
        target_switch(ui, p, request);
        if let Some(target) = guide::target_of(request) {
            ui.add(
                egui::Label::new(RichText::new(target.explain()).color(p.on_surface_variant))
                    .wrap(),
            );
        }
        ui.add_space(10.0);
        egui::Grid::new("build-fields")
            .num_columns(2)
            .spacing([16.0, 10.0])
            .show(ui, |ui| {
                let (changed, entered) = output_row(ui, p, &mut request.output, &browse_dir, true);
                if changed {
                    request.edited = true;
                }
                run |= entered;
                ui.label("");
                ui.checkbox(&mut request.replace, "Replace if it exists");
                ui.end_row();
                ui.label("");
                ui.checkbox(&mut request.verify, "Verify after building");
                ui.end_row();
            });
        egui::CollapsingHeader::new(RichText::new("Advanced").color(p.on_surface_variant))
            .id_salt("build-advanced")
            .show(ui, |ui| advanced(ui, p, request));
        ui.add_space(8.0);
        if primary_button(ui, p, "Build", "Build the project (B)", idle) {
            run = true;
        }
        if let Some(built) = built.filter(|b| b.project == project) {
            ui.add_space(12.0);
            result(ui, p, &built);
        }
    });
    if run {
        state.run_form();
    }
}

/// The end of the loop: the built file, where it is, and what to do with it.
fn result(ui: &mut Ui, p: &Palette, built: &crate::state::Built) {
    Frame::new()
        .fill(p.container)
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(format!("Built {}", file_name(&built.output)))
                    .color(p.ok)
                    .family(FontFamily::Name(MEDIUM.into())),
            );
            ui.add(
                egui::Label::new(
                    RichText::new(built.output.display().to_string()).color(p.on_surface_variant),
                )
                .wrap(),
            );
            if let Some(target) = built.target {
                ui.add(egui::Label::new(RichText::new(target.next_step())).wrap());
            }
            ui.add_space(6.0);
            if ui.add(outlined(p, "Show in folder")).clicked() {
                show_in_folder(&built.output);
            }
        });
}

/// Opens the folder holding `file` in the system's file manager.
fn show_in_folder(file: &std::path::Path) {
    let dir = file.parent().unwrap_or(file);
    let opener = if cfg!(target_os = "windows") {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    // best effort: without a file manager nothing happens, the path is on screen anyway
    let _ = std::process::Command::new(opener).arg(dir).spawn();
}

/// The build targets as a segmented button.
fn target_switch(ui: &mut Ui, p: &Palette, request: &mut BuildRequest) {
    let targets = guide::targets(request);
    let current = guide::target_of(request);
    let choices: Vec<(Target, &str)> = targets.iter().map(|t| (*t, t.label())).collect();
    if let Some(chosen) = segmented(ui, p, &choices, current) {
        chosen.apply(request);
    }
}

/// The crypto mode and the kind to build, for builds the targets do not cover.
fn advanced(ui: &mut Ui, p: &Palette, request: &mut BuildRequest) {
    egui::Grid::new("build-advanced-fields")
        .num_columns(2)
        .spacing([16.0, 10.0])
        .show(ui, |ui| {
            let label = ui.label(field::CRYPTO);
            egui::ComboBox::from_id_salt("crypto")
                .width(ui.available_width())
                .selected_text(request.mode.label())
                .show_ui(ui, |ui| {
                    for mode in BUILD_MODES {
                        ui.selectable_value(&mut request.mode, mode, mode.label());
                    }
                })
                .response
                .labelled_by(label.id);
            ui.end_row();
            ui.label("");
            ui.add(
                egui::Label::new(RichText::new(request.mode.outcome()).color(p.on_surface_variant))
                    .wrap(),
            );
            ui.end_row();
            let label = ui.label(field::BUILD_AS);
            let mut kind = request.kind;
            egui::ComboBox::from_id_salt("build-as")
                .width(ui.available_width())
                .selected_text(kind.label())
                .show_ui(ui, |ui| {
                    for choice in request.kinds() {
                        ui.selectable_value(&mut kind, choice, choice.label());
                    }
                })
                .response
                .labelled_by(label.id);
            if kind != request.kind {
                request.set_kind(kind);
            }
            ui.end_row();
        });
}

/// Info and Verify of the selection, as secondary actions.
fn details_row(ui: &mut Ui, p: &Palette, state: &mut GuiState, title: bool) {
    let idle = state.running().is_none();
    ui.horizontal(|ui| {
        ui.label(RichText::new("Details").color(p.on_surface_variant));
        if ui
            .add_enabled(idle, tonal("Info"))
            .on_hover_text("What the file or project holds (I)")
            .clicked()
        {
            state.info();
        }
        if title
            && ui
                .add_enabled(idle, tonal("Verify"))
                .on_hover_text("Check structure, hashes and signatures (V)")
                .clicked()
        {
            state.verify();
        }
    });
}

/// A card's output row: label, field and a folder (unpack) or file (build) picker. Whether the
/// user changed the output, and whether they pressed Enter in it.
fn output_row(
    ui: &mut Ui,
    p: &Palette,
    output: &mut String,
    browse_dir: &std::path::Path,
    file: bool,
) -> (bool, bool) {
    let label = ui.label(field::OUTPUT);
    let mut changed = false;
    let mut entered = false;
    ui.horizontal(|ui| {
        let field = ui
            .add(
                egui::TextEdit::singleline(output)
                    .desired_width(ui.available_width() - BROWSE_WIDTH),
            )
            .labelled_by(label.id);
        changed = field.changed();
        entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if ui.add(outlined(p, "Browse…")).clicked() {
            let picker = rfd::FileDialog::new().set_directory(browse_dir);
            let picked = if file {
                picker.save_file()
            } else {
                picker.pick_folder()
            };
            if let Some(path) = picked {
                *output = path.display().to_string();
                changed = true;
            }
        }
    });
    ui.end_row();
    (changed, entered)
}
