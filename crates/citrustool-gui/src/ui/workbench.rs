//! The workbench: what the selection is and the one job it offers. A title gets the Unpack card,
//! a project the Build card, anything else the Start card with the three steps. Info and Verify
//! sit below as details, with their report.

use eframe::egui::{self, Align, CornerRadius, FontFamily, Frame, Layout, Margin, RichText, Ui};

use super::list::row_texts;
use super::report;
use super::{
    BROWSE_WIDTH, PILL, file_name, filled, outlined, paint_state_layer, palette, segmented, tonal,
};
use crate::state::{BuiltKind, Form, GuiState, Pane};
use crate::theme::{MEDIUM, Palette};
use citrustool::front::guide::{self, Target};
use citrustool::front::listing::EntryKind;
use citrustool::front::requests::{BUILD_MODES, BuildRequest, LOGO_CHOICES, LogoChoice, field};
use citrustool::front::settings::{MOD_DESTINATIONS, ModDestination};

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
    let job = match &state.form {
        Some(Form::Build(_) | Form::Broken { .. }) => "Build",
        Some(Form::New(_)) => "New project",
        Some(Form::Decompress(_)) => "Decompress",
        _ => "Unpack",
    };
    if state.pane == Pane::Report && state.report.is_some() {
        report::report(ui, state, Some(job));
        return;
    }
    // a long card (New project with Advanced open) scrolls in a small window
    egui::ScrollArea::vertical()
        .auto_shrink([false, true])
        .show(ui, |ui| {
            if let Some(Form::Broken { error, .. }) = &state.form {
                let error = error.clone();
                card(ui, &p, |ui| {
                    ui.label(
                        RichText::new("This project cannot be built.")
                            .family(FontFamily::Name(MEDIUM.into())),
                    );
                    ui.add(egui::Label::new(RichText::new(error).color(p.error)).wrap());
                });
            } else {
                match &state.form {
                    Some(Form::Unpack(_)) => unpack_card(ui, &p, state),
                    Some(Form::Build(_)) => build_card(ui, &p, state),
                    Some(Form::New(_)) => new_card(ui, &p, state),
                    Some(Form::Decompress(_)) => decompress_card(ui, &p, state),
                    Some(Form::Inspect(_)) => card(ui, &p, |ui| {
                        ui.add(egui::Label::new(RichText::new(guide::INSPECT_ONLY)).wrap());
                    }),
                    _ => {}
                }
            }
            // Info and Verify read titles and projects; an ELF or plain code has neither
            if matches!(entry.kind, EntryKind::Title(_) | EntryKind::Project) {
                ui.add_space(12.0);
                details_row(ui, &p, state, title);
            }
        });
}

/// Making a project from the selected homebrew ELF, with `citrustool new`'s fields.
fn new_card(ui: &mut Ui, p: &Palette, state: &mut GuiState) {
    let browse_dir = state.listing.dir.clone();
    let idle = state.running().is_none();
    let built = state.built.clone();
    let mut run = false;
    let Some(Form::New(request)) = &mut state.form else {
        return;
    };
    // only this ELF's result: another ELF's card must not show "Created …" for it
    let built =
        built.filter(|b| b.kind == BuiltKind::New && b.output == request.output_in(&browse_dir));
    card(ui, p, |ui| {
        ui.label(
            RichText::new("Make a project from this homebrew ELF.")
                .family(FontFamily::Name(MEDIUM.into())),
        );
        ui.add_space(10.0);
        egui::Grid::new("new-fields")
            .num_columns(2)
            .spacing([16.0, 10.0])
            .show(ui, |ui| {
                let (changed, entered) = output_row(ui, p, &mut request.output, &browse_dir, false);
                request.edited |= changed;
                run |= entered;
                text_row(
                    ui,
                    "Name",
                    &mut request.name,
                    "1 to 8 letters, digits, _ or -",
                );
                path_row(
                    ui,
                    p,
                    "Icon",
                    &mut request.icon,
                    &browse_dir,
                    Pick::File,
                    "optional SMDH",
                );
                path_row(
                    ui,
                    p,
                    "Banner",
                    &mut request.banner,
                    &browse_dir,
                    Pick::File,
                    "optional BNR",
                );
                path_row(
                    ui,
                    p,
                    "RomFS folder",
                    &mut request.romfs,
                    &browse_dir,
                    Pick::Folder,
                    "optional",
                );
                ui.label("");
                ui.checkbox(&mut request.replace, "Replace if it exists");
                ui.end_row();
            });
        egui::CollapsingHeader::new(RichText::new("Advanced").color(p.on_surface_variant))
            .id_salt("new-advanced")
            .show(ui, |ui| {
                egui::Grid::new("new-advanced-fields")
                    .num_columns(2)
                    .spacing([16.0, 10.0])
                    .show(ui, |ui| {
                        text_row(
                            ui,
                            "Title ID",
                            &mut request.title_id,
                            "starts with 00040000",
                        );
                        text_row(ui, "Product code", &mut request.product_code, "");
                        text_row(
                            ui,
                            "Stack size",
                            &mut request.stack_size,
                            "a multiple of 0x1000",
                        );
                        ui.label("Logo");
                        let choices: Vec<(LogoChoice, &str)> =
                            LOGO_CHOICES.iter().map(|c| (*c, c.label())).collect();
                        if let Some(choice) = segmented(ui, p, &choices, Some(request.logo)) {
                            request.logo = choice;
                        }
                        ui.end_row();
                        if request.logo == LogoChoice::File {
                            path_row(
                                ui,
                                p,
                                "Logo file",
                                &mut request.logo_file,
                                &browse_dir,
                                Pick::File,
                                "",
                            );
                        }
                    });
            });
        ui.add_space(8.0);
        if primary_button(ui, p, "Create project", "Make the project (N)", idle) {
            run = true;
        }
        if let Some(built) = &built {
            ui.add_space(12.0);
            result(ui, p, built, false);
        }
    });
    if run {
        state.run_form();
    }
}

/// Decompressing the selected BLZ code, as `citrustool decompress` does.
fn decompress_card(ui: &mut Ui, p: &Palette, state: &mut GuiState) {
    let browse_dir = state.listing.dir.clone();
    let idle = state.running().is_none();
    let built = state.built.clone();
    let mut run = false;
    let Some(Form::Decompress(request)) = &mut state.form else {
        return;
    };
    let input = request.input.clone();
    card(ui, p, |ui| {
        ui.label(
            RichText::new("Decompress this code into plain code.")
                .family(FontFamily::Name(MEDIUM.into())),
        );
        ui.add_space(10.0);
        egui::Grid::new("decompress-fields")
            .num_columns(2)
            .spacing([16.0, 10.0])
            .show(ui, |ui| {
                let (changed, entered) = output_row(ui, p, &mut request.output, &browse_dir, true);
                request.edited |= changed;
                run |= entered;
                ui.label("");
                ui.checkbox(&mut request.replace, "Replace if it exists");
                ui.end_row();
            });
        ui.add_space(8.0);
        if primary_button(ui, p, "Decompress", "Decompress the code (X)", idle) {
            run = true;
        }
        if let Some(built) = built.filter(|b| b.project == input) {
            ui.add_space(12.0);
            result(ui, p, &built, false);
        }
    });
    if run {
        state.run_form();
    }
}

/// What a path row picks.
#[derive(Clone, Copy)]
enum Pick {
    File,
    Folder,
}

/// A labelled text row of a grid.
fn text_row(ui: &mut Ui, label: &str, text: &mut String, hint: &str) {
    let label = ui.label(label);
    ui.add(egui::TextEdit::singleline(text).hint_text(hint))
        .labelled_by(label.id);
    ui.end_row();
}

/// A labelled path row of a grid with a Browse… button.
fn path_row(
    ui: &mut Ui,
    p: &Palette,
    label: &str,
    text: &mut String,
    browse_dir: &std::path::Path,
    pick: Pick,
    hint: &str,
) {
    let label = ui.label(label);
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(text)
                .hint_text(hint)
                .desired_width(ui.available_width() - BROWSE_WIDTH),
        )
        .labelled_by(label.id);
        if ui.add(outlined(p, "Browse…")).clicked() {
            let picker = rfd::FileDialog::new().set_directory(browse_dir);
            let picked = match pick {
                Pick::File => picker.pick_file(),
                Pick::Folder => picker.pick_folder(),
            };
            if let Some(path) = picked {
                *text = path.display().to_string();
            }
        }
    });
    ui.end_row();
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
    let sendable = state.sendable().is_some();
    let console_set = state.settings.console.is_some();
    let elf_allowed = state.elf_allowed;
    let built = state.built.clone();
    let mut run = false;
    let mut open_setup = false;
    let mut send = false;
    let mut elf = false;
    let Some(Form::Unpack(request)) = &mut state.form else {
        return;
    };
    let source = request.source.clone();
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
        if elf_allowed {
            egui::CollapsingHeader::new(RichText::new("Advanced").color(p.on_surface_variant))
                .id_salt("unpack-advanced")
                .show(ui, |ui| {
                    if ui
                        .add_enabled(idle, outlined(p, "Export code for Ghidra"))
                        .on_hover_text("Writes the code as an ARM ELF beside the file (E)")
                        .clicked()
                    {
                        elf = true;
                    }
                });
        }
        ui.add_space(8.0);
        if primary_button(ui, p, "Unpack", "Unpack the title (X)", idle) {
            run = true;
        }
        if let Some(built) = built.filter(|b| b.project == source && b.kind == BuiltKind::Elf) {
            ui.add_space(12.0);
            result(ui, p, &built, false);
        }
        if sendable {
            ui.add_space(8.0);
            send = send_button(ui, p, idle && console_set);
            if !console_set {
                no_console_hint(ui, p);
            }
        }
    });
    if open_setup {
        state.sheet = Some(crate::state::Sheet::Keys);
    }
    if send {
        state.send_open = true;
    }
    if elf {
        state.export_elf();
    }
    if run {
        state.run_form();
    }
}

/// Building the selected project into an installable file, or sending its changes as a mod.
fn build_card(ui: &mut Ui, p: &Palette, state: &mut GuiState) {
    let browse_dir = state.listing.dir.clone();
    let idle = state.running().is_none();
    let built = state.built.clone();
    let blocked = state.blocked();
    let elf_allowed = state.elf_allowed;
    let console_set = state.settings.console.is_some();
    let is_mod = matches!(&state.form, Some(Form::Build(r)) if r.target == Target::Mod);
    let preview = if is_mod {
        state.preview().cloned()
    } else {
        None
    };
    let mut chosen_target = None;
    let mut chosen_destination = None;
    let mut run = false;
    let mut elf = false;
    let mut send = false;
    let Some(Form::Build(request)) = &mut state.form else {
        return;
    };
    let project = request.project.clone();
    card(ui, p, |ui| {
        ui.label(
            RichText::new("Pack the project into an installable file, or send only its changes.")
                .family(FontFamily::Name(MEDIUM.into())),
        );
        ui.add_space(10.0);
        chosen_target = target_switch(ui, p, request);
        if let Some(target) = guide::target_of(request) {
            ui.add(
                egui::Label::new(RichText::new(target.explain()).color(p.on_surface_variant))
                    .wrap(),
            );
        }
        if is_mod {
            ui.add_space(10.0);
            ui.label(RichText::new("Send to").color(p.on_surface_variant));
            let choices: Vec<(ModDestination, &str)> =
                MOD_DESTINATIONS.iter().map(|d| (*d, d.label())).collect();
            chosen_destination = segmented(ui, p, &choices, Some(request.destination));
            match &preview {
                Some(Ok(preview)) => {
                    ui.label(format!(
                        "{} will be sent",
                        citrustool::deliver::files_text(preview.files)
                    ));
                    for line in &preview.not_exported {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("not sent: {line}")).color(p.warn),
                            )
                            .wrap(),
                        );
                    }
                }
                Some(Err(error)) => {
                    ui.add(egui::Label::new(RichText::new(error).color(p.warn)).wrap());
                }
                None => {}
            }
            if let Some(reason) = blocked {
                ui.add(egui::Label::new(RichText::new(reason).color(p.warn)).wrap());
            }
        }
        ui.add_space(10.0);
        let shows_output = !is_mod
            || matches!(
                request.destination,
                ModDestination::Folder | ModDestination::SdCard
            );
        egui::Grid::new("build-fields")
            .num_columns(2)
            .spacing([16.0, 10.0])
            .show(ui, |ui| {
                if shows_output {
                    let (changed, entered) =
                        output_row(ui, p, &mut request.output, &browse_dir, !is_mod);
                    if changed {
                        request.edited = true;
                    }
                    run |= entered;
                }
                // a mod on a device is replaced only through the confirm sheet
                if !is_mod || request.destination == ModDestination::Folder {
                    ui.label("");
                    ui.checkbox(&mut request.replace, "Replace if it exists");
                    ui.end_row();
                }
                if !is_mod {
                    ui.label("");
                    ui.checkbox(&mut request.verify, "Verify after building");
                    ui.end_row();
                }
            });
        egui::CollapsingHeader::new(RichText::new("Advanced").color(p.on_surface_variant))
            .id_salt("build-advanced")
            .show(ui, |ui| {
                if !is_mod {
                    advanced(ui, p, request);
                }
                if elf_allowed {
                    ui.add_space(6.0);
                    if ui
                        .add_enabled(idle, outlined(p, "Export code for Ghidra"))
                        .on_hover_text("Writes the code as an ARM ELF beside the project (E)")
                        .clicked()
                    {
                        elf = true;
                    }
                }
            });
        ui.add_space(8.0);
        let (label, hint) = if is_mod {
            ("Build", "Send the changes as a mod (B)")
        } else {
            ("Build", "Build the project (B)")
        };
        if primary_button(ui, p, label, hint, idle && blocked.is_none()) {
            run = true;
        }
        if let Some(built) = built.filter(|b| b.project == project) {
            ui.add_space(12.0);
            send |= result(ui, p, &built, console_set && idle);
        }
    });
    if let Some(target) = chosen_target {
        state.choose_target(target);
    }
    if let Some(destination) = chosen_destination {
        state.choose_destination(destination);
    }
    if elf {
        state.export_elf();
    }
    if send {
        state.send_open = true;
    }
    if run {
        state.run_form();
    }
}

/// The end of the loop: what was made, where it is, and what to do with it. Whether the user
/// asked to send the built CIA to the 3DS.
fn result(ui: &mut Ui, p: &Palette, built: &crate::state::Built, can_send: bool) -> bool {
    let mut send = false;
    Frame::new()
        .fill(p.container)
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let heading = match built.kind {
                BuiltKind::File => format!("Built {}", file_name(&built.output)),
                BuiltKind::New => format!("Created {}", file_name(&built.output)),
                BuiltKind::Mod | BuiltKind::Elf | BuiltKind::Plain => {
                    built.lines.first().cloned().unwrap_or_default()
                }
            };
            ui.label(
                RichText::new(heading)
                    .color(p.ok)
                    .family(FontFamily::Name(MEDIUM.into())),
            );
            if !built.output.as_os_str().is_empty() {
                ui.add(
                    egui::Label::new(
                        RichText::new(built.output.display().to_string())
                            .color(p.on_surface_variant),
                    )
                    .wrap(),
                );
            }
            let next = match built.kind {
                BuiltKind::Elf => built.lines.get(1).cloned(),
                BuiltKind::New => Some(guide::new_next_step().to_string()),
                BuiltKind::Plain => None,
                _ => built
                    .target
                    .map(|target| target.next_step_for(built.destination).to_string()),
            };
            if let Some(next) = next {
                ui.add(egui::Label::new(RichText::new(next)).wrap());
            }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if built.output.exists() && ui.add(outlined(p, "Show in folder")).clicked() {
                    if built.output.is_dir() {
                        open_folder(&built.output);
                    } else {
                        show_in_folder(&built.output);
                    }
                }
                let cia = built.kind == BuiltKind::File
                    && built
                        .output
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("cia"));
                if cia && send_button(ui, p, can_send) {
                    send = true;
                }
            });
            if !can_send && built.kind == BuiltKind::File {
                no_console_hint(ui, p);
            }
        });
    send
}

/// "Send to 3DS": opens the choice between copying and installing. Whether it was clicked.
fn send_button(ui: &mut Ui, p: &Palette, enabled: bool) -> bool {
    ui.add_enabled(enabled, outlined(p, "Send to 3DS"))
        .on_hover_text("Copy it to the SD card or install it with FBI (T)")
        .clicked()
}

/// Why "Send to 3DS" is off.
fn no_console_hint(ui: &mut Ui, p: &Palette) {
    ui.label(RichText::new("Set the console address in Setup").color(p.on_surface_variant));
}

/// Opens `dir` in the system's file manager.
fn open_folder(dir: &std::path::Path) {
    let opener = if cfg!(target_os = "windows") {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(opener).arg(dir).spawn();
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

/// The build targets as a segmented button; the one chosen this frame.
fn target_switch(ui: &mut Ui, p: &Palette, request: &mut BuildRequest) -> Option<Target> {
    let targets = guide::targets(request);
    let current = guide::target_of(request);
    let choices: Vec<(Target, &str)> = targets.iter().map(|t| (*t, t.label())).collect();
    segmented(ui, p, &choices, current)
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
