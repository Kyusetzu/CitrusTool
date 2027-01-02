//! The main editor: what the selection is, then its path (the three steps with the chosen
//! action's card inside its step), a wide view such as the project's files over the path, or the
//! report of Info and Verify.

use eframe::egui::{self, Align, FontFamily, Frame, Layout, Margin, RichText, Ui};

use super::list::library_texts;
use super::report;
use super::{BROWSE_WIDTH, file_name};
use crate::scheme::Roles;
use crate::state::{BuiltKind, Form, GuiState, Pane, Sheet};
use crate::theme::MEDIUM;
use crate::widgets::{filled, outlined, segmented_of};
use citrustool::front::actions::QuickAction;
use citrustool::front::guide::{self, SEND_CHOICES, SendChoice, Target};
use citrustool::front::listing::EntryKind;
use citrustool::front::path;
use citrustool::front::requests::{BUILD_MODES, BuildRequest, LOGO_CHOICES, LogoChoice, field};
use citrustool::front::settings::{MOD_DESTINATIONS, ModDestination};

/// Whether the editor shows the selection's path (its header and steps, cards of their own):
/// not for a folder, under a wide view or under a report.
pub(super) fn shows_path(state: &GuiState) -> bool {
    !super::explain::work_view(state)
        && state
            .listing
            .selected()
            .is_some_and(|e| path::scenario(&e.kind).is_some())
}

/// The editor for the selection: its header, then the chosen action, or a report after Info or
/// Verify.
pub(super) fn editor(ui: &mut Ui, state: &mut GuiState) {
    let roles = crate::look::of(ui).roles;
    // cards on a pane take the next container tone
    let raised = raised(&roles);
    let selected = state.listing.selected().cloned();
    // a file from elsewhere has no form but still its path
    let Some(entry) =
        selected.filter(|e| state.form.is_some() || path::scenario(&e.kind).is_some())
    else {
        if state.first_start() && state.report.is_none() {
            first_start_card(ui, &raised, state);
            ui.add_space(12.0);
        }
        start_card(ui, &raised);
        ui.add_space(12.0);
        report::report(ui, state, None);
        return;
    };
    let (name, detail) = library_texts(&entry);
    // an entry on a path returns to it; folders and unreadable files have no actions to return to
    let on_path = path::scenario(&entry.kind).is_some();
    let wide = on_path && state.pane == Pane::Job;
    let wide = state.action.filter(|a| wide && path::is_wide(*a));
    let changed = state
        .files
        .as_ref()
        .filter(|files| files.project == entry.path)
        .map(|files| files.changed);
    let detail = match (detail, changed) {
        (Some(detail), Some(n)) => Some(format!(
            "{detail}, {} changed since unpacking",
            citrustool::deliver::files_text(n)
        )),
        (detail, _) => detail,
    };
    // the file name and title ID, readable without hovering
    let file = file_line(&entry, &name);
    if shows_path(state) {
        super::path::head(ui, &entry, &name, detail.as_deref(), file.as_deref());
    } else {
        head(ui, &roles, state, wide.is_some(), &name, detail, file);
    }
    let back = on_path.then_some("the path");
    if state.pane == Pane::Report && state.report.is_some() {
        report::report(ui, state, back);
        return;
    }
    if state.report.is_some() && state.action.is_some_and(QuickAction::runs_at_once) {
        // Back (or Esc) from a report returns to the item's own action
        state.action = path::first_action(&entry.kind);
    }
    if on_path {
        if state.first_start() && entry.needs_keys {
            first_start_card(ui, &roles, state);
            ui.add_space(super::path::GAP - ui.spacing().item_spacing.y);
        }
        if broken_card(ui, &roles, state) {
            return;
        }
        match wide.filter(|a| state.action == Some(*a)) {
            Some(action) => {
                egui::ScrollArea::vertical()
                    .id_salt(("editor", &entry.path, action.key()))
                    .auto_shrink([false, true])
                    .show(ui, |ui| action_card(ui, &roles, state, action, false));
            }
            None => super::path::path(ui, state),
        }
        return;
    }
    // a long editor scrolls in a small window; each item and action scrolls on its own, so a
    // switch never starts beyond the end
    egui::ScrollArea::vertical()
        .id_salt(("editor", &entry.path, state.action.map(QuickAction::key)))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            if state.first_start() && entry.needs_keys {
                first_start_card(ui, &raised, state);
                ui.add_space(12.0);
            }
            if broken_card(ui, &raised, state) {
                return;
            }
            if let Some(action) = state.action {
                action_card(ui, &raised, state, action, false);
            }
        });
}

/// The selection's name and details at the top of a pane, with the way back from a wide view.
fn head(
    ui: &mut Ui,
    roles: &Roles,
    state: &mut GuiState,
    wide: bool,
    name: &str,
    detail: Option<String>,
    file: Option<String>,
) {
    // a wide view lies over the path: the way back sits at the right of the title, around the
    // title's own line, so the view below sits where it always did
    let back_width = if wide { BACK_WIDTH } else { 0.0 };
    let title = ui
        .allocate_ui(
            egui::vec2((ui.available_width() - back_width).max(0.0), 0.0),
            |ui| ui.add(egui::Label::new(RichText::new(name).heading()).truncate()),
        )
        .response
        .rect;
    if wide {
        let at = egui::Rect::from_min_max(
            egui::pos2(ui.max_rect().right() - back_width + 8.0, title.top()),
            egui::pos2(ui.max_rect().right(), title.bottom()),
        );
        // a child that does not move the editor's cursor, a button high around the title's line
        let grow = (crate::look::SIZE.button - at.height()) / 2.0;
        let mut back = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(at.expand2(egui::vec2(0.0, grow)))
                .layout(Layout::right_to_left(Align::Center)),
        );
        let t = crate::look::of(&back);
        if back
            .add(crate::widgets::outlined(&t, "Back to the path"))
            .on_hover_text("Esc")
            .clicked()
        {
            state.back_to_the_path();
        }
    }
    if let Some(detail) = detail {
        // clear of the way back, whose button is taller than the title's line
        let text = RichText::new(detail).color(roles.on_surface_variant);
        let width = (ui.available_width() - back_width).max(0.0);
        ui.allocate_ui(egui::vec2(width, 0.0), |ui| {
            ui.add(egui::Label::new(text).wrap());
        });
    }
    if let Some(line) = file {
        ui.add(
            egui::Label::new(RichText::new(line).color(roles.on_surface_variant).small()).wrap(),
        );
    }
    ui.add_space(12.0);
}

/// The roles of a card one container tone up.
fn raised(roles: &Roles) -> Roles {
    Roles {
        surface_container_low: roles.surface_container,
        surface_container: roles.surface_container_high,
        ..*roles
    }
}

/// A card between the path's header and its steps: a pane of its own.
fn path_card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let t = crate::look::of(ui);
    Frame::new()
        .fill(t.roles.surface_container_low)
        .corner_radius(t.radius.pane)
        .inner_margin(Margin::symmetric(24, 16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

/// Why the selected project cannot be built, if it cannot; whether it said so.
fn broken_card(ui: &mut Ui, roles: &Roles, state: &GuiState) -> bool {
    let Some(Form::Broken { error, .. }) = &state.form else {
        return false;
    };
    let say = |ui: &mut Ui| {
        ui.label(
            RichText::new("This project cannot be built.").family(FontFamily::Name(MEDIUM.into())),
        );
        ui.add(egui::Label::new(RichText::new(error).color(roles.error)).wrap());
    };
    if shows_path(state) {
        path_card(ui, say);
    } else {
        card(ui, roles, say);
    }
    true
}

/// The card of `action`; `in_path` when it is drawn inside its step (the build card then leaves
/// the target switch to the step's target rows).
pub(super) fn action_card(
    ui: &mut Ui,
    roles: &Roles,
    state: &mut GuiState,
    action: QuickAction,
    in_path: bool,
) {
    match action {
        QuickAction::Unpack => unpack_card(ui, roles, state, in_path),
        QuickAction::Build => build_card(ui, roles, state, in_path),
        QuickAction::Mod => mod_card(ui, roles, state),
        QuickAction::Send => send_card(ui, roles, state, in_path),
        QuickAction::Elf => elf_card(ui, roles, state, in_path),
        QuickAction::New => new_card(ui, roles, state),
        QuickAction::Decompress => decompress_card(ui, roles, state),
        QuickAction::Files => super::single::view(ui, state),
        QuickAction::Text => super::text::card(ui, roles, state),
        QuickAction::Textures => super::texture::card(ui, roles, state),
        QuickAction::Audio => super::audio::card(ui, roles, state),
        QuickAction::Models => super::model::card(ui, roles, state),
        QuickAction::Archives => super::archive::card(ui, roles, state),
        QuickAction::Info | QuickAction::Verify => run_card(ui, roles, state, action, in_path),
    }
}

/// The room "Back to the path" takes at the right of the title.
const BACK_WIDTH: f32 = 176.0;

/// The action's title and what it does, at the top of its card.
pub(super) fn action_head(ui: &mut Ui, roles: &Roles, title: &str, purpose: &str) {
    ui.label(RichText::new(title).family(FontFamily::Name(MEDIUM.into())));
    ui.add(egui::Label::new(RichText::new(purpose).color(roles.on_surface_variant)).wrap());
    ui.add_space(10.0);
}

/// The head of a card: in the path only its title, since the step above says what it does.
fn card_head(ui: &mut Ui, roles: &Roles, title: &str, purpose: &str, in_path: bool) {
    if in_path {
        ui.label(RichText::new(title).family(FontFamily::Name(MEDIUM.into())));
        ui.add_space(10.0);
    } else {
        action_head(ui, roles, title, purpose);
    }
}

/// Before there are keys, for what needs them or when nothing is chosen yet: where they come from,
/// and the two ways to put them in place.
fn first_start_card(ui: &mut Ui, roles: &Roles, state: &mut GuiState) {
    let idle = state.running().is_none();
    let start = state.listing.dir.clone();
    let on_path = shows_path(state);
    let t = crate::look::of(ui);
    let why = match state.listing.selected().filter(|e| e.needs_keys) {
        Some(e) if e.kind == EntryKind::Project => {
            "Building this project with its original encryption needs keys; for the emulator it \
             needs none."
        }
        Some(_) => "This title is encrypted.",
        None => {
            "Only encrypted titles need keys. A decrypted one opens without them: select it on the \
             left and press Unpack."
        }
    };
    let ask = |ui: &mut Ui| {
        ui.label(RichText::new("Set up your keys").heading());
        for line in [
            why,
            "CitrusTool ships no keys. They come from your own console, once.",
        ] {
            let line = RichText::new(line).color(roles.on_surface_variant);
            ui.add(egui::Label::new(line).wrap());
        }
        ui.add_space(10.0);
        for (n, step, how) in [
            (
                "1",
                "Dump them on the 3DS",
                "Run CitrusToolDump.lua in GodMode9 and copy the folder it writes.",
            ),
            (
                "2",
                "Pick the dump folder",
                "The one the script wrote, citrustool-<date>-<time>, not one with games.",
            ),
        ] {
            ui.horizontal_top(|ui| {
                ui.label(RichText::new(n).color(roles.on_surface_variant));
                ui.vertical(|ui| {
                    ui.label(RichText::new(step).family(FontFamily::Name(MEDIUM.into())));
                    ui.add(
                        egui::Label::new(RichText::new(how).color(roles.on_surface_variant)).wrap(),
                    );
                });
            });
            ui.add_space(6.0);
        }
        ui.horizontal_wrapped(|ui| {
            let dump = crate::widgets::filled(&t, "Use console dump…").enabled(idle);
            if ui.add(dump).clicked()
                && let Some(dir) = super::menu::pick_dump(&start)
            {
                state.setup_from_dump(dir);
            }
            let import = crate::widgets::outlined(&t, "Import key file…").enabled(idle);
            if ui.add(import).clicked()
                && let Some(file) = rfd::FileDialog::new().set_directory(&start).pick_file()
            {
                state.setup_import(file);
            }
        });
    };
    if on_path {
        path_card(ui, ask);
    } else {
        card(ui, roles, ask);
    }
}

/// Info or Verify before it ran (an inspect-only file starts here).
fn run_card(ui: &mut Ui, roles: &Roles, state: &mut GuiState, action: QuickAction, in_path: bool) {
    let idle = state.running().is_none();
    let inspect_only = matches!(state.form, Some(Form::Inspect(_)));
    let mut run = false;
    card(ui, roles, |ui| {
        let purpose = match action {
            QuickAction::Verify => "Check the structure, every hash and every signature.",
            _ => "What the file or project holds.",
        };
        card_head(ui, roles, action.label(), purpose, in_path);
        // in the path the step above already says so
        if inspect_only && !in_path {
            ui.add(
                egui::Label::new(
                    RichText::new(guide::INSPECT_ONLY).color(roles.on_surface_variant),
                )
                .wrap(),
            );
        }
        ui.add_space(8.0);
        let hint = format!("{} ({})", action.label(), action.key());
        if main_action(ui, &format!("Run {}", action.label()), &hint, idle) {
            run = true;
        }
    });
    if run {
        state.choose_action(action);
    }
}

/// Making a project from the selected homebrew ELF, with `citrustool new`'s fields.
fn new_card(ui: &mut Ui, roles: &Roles, state: &mut GuiState) {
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
    card(ui, roles, |ui| {
        ui.label(
            RichText::new("Make a project from this homebrew ELF.")
                .family(FontFamily::Name(MEDIUM.into())),
        );
        ui.add_space(10.0);
        egui::Grid::new("new-fields")
            .num_columns(2)
            .spacing([16.0, 10.0])
            .show(ui, |ui| {
                let (changed, entered) = output_row(ui, &mut request.output, &browse_dir, false);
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
                    "Icon",
                    &mut request.icon,
                    &browse_dir,
                    Pick::File,
                    "optional SMDH",
                );
                path_row(
                    ui,
                    "Banner",
                    &mut request.banner,
                    &browse_dir,
                    Pick::File,
                    "optional BNR",
                );
                path_row(
                    ui,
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
        egui::CollapsingHeader::new(RichText::new("Advanced").color(roles.on_surface_variant))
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
                        if let Some(choice) =
                            segmented_of(ui, &crate::look::of(ui), &choices, Some(request.logo))
                        {
                            request.logo = choice;
                        }
                        ui.end_row();
                        if request.logo == LogoChoice::File {
                            path_row(
                                ui,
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
        if main_action(ui, "Create project", "Make the project (N)", idle) {
            run = true;
        }
        if let Some(built) = &built {
            ui.add_space(12.0);
            result(ui, roles, built, false);
        }
    });
    if run {
        state.run_form();
    }
}

/// Decompressing the selected BLZ code, as `citrustool decompress` does.
fn decompress_card(ui: &mut Ui, roles: &Roles, state: &mut GuiState) {
    let browse_dir = state.listing.dir.clone();
    let idle = state.running().is_none();
    let built = state.built.clone();
    let mut run = false;
    let Some(Form::Decompress(request)) = &mut state.form else {
        return;
    };
    let input = request.input.clone();
    card(ui, roles, |ui| {
        ui.label(
            RichText::new("Decompress this code into plain code.")
                .family(FontFamily::Name(MEDIUM.into())),
        );
        ui.add_space(10.0);
        egui::Grid::new("decompress-fields")
            .num_columns(2)
            .spacing([16.0, 10.0])
            .show(ui, |ui| {
                let (changed, entered) = output_row(ui, &mut request.output, &browse_dir, true);
                request.edited |= changed;
                run |= entered;
                ui.label("");
                ui.checkbox(&mut request.replace, "Replace if it exists");
                ui.end_row();
            });
        ui.add_space(8.0);
        if main_action(ui, "Decompress", "Decompress the code (X)", idle) {
            run = true;
        }
        if let Some(built) = built.filter(|b| b.project == input) {
            ui.add_space(12.0);
            result(ui, roles, &built, false);
        }
    });
    if run {
        state.run_form();
    }
}

/// What a path row picks.
#[derive(Clone, Copy)]
pub(super) enum Pick {
    File,
    Folder,
}

/// A labelled text row of a grid.
fn text_row(ui: &mut Ui, label: &str, text: &mut String, hint: &str) {
    let label = ui.label(label);
    field_row(ui, |ui| {
        ui.add(super::text_input(
            egui::TextEdit::singleline(text)
                .hint_text(hint)
                .min_size(field_height())
                .align(egui::Align2::LEFT_CENTER),
        ))
        .labelled_by(label.id);
    });
    ui.end_row();
}

/// A path field is as high as the button beside it.
fn field_height() -> egui::Vec2 {
    egui::vec2(0.0, crate::look::SIZE.button)
}

/// A row of a grid's fields, as high as the button in it, so it is centred on its label.
pub(super) fn field_row<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let button = crate::look::SIZE.button;
    let height = std::mem::replace(&mut ui.spacing_mut().interact_size.y, button);
    let inner = ui.horizontal(add).inner;
    ui.spacing_mut().interact_size.y = height;
    inner
}

/// A labelled path row of a grid with a Browse… button.
pub(super) fn path_row(
    ui: &mut Ui,
    label: &str,
    text: &mut String,
    browse_dir: &std::path::Path,
    pick: Pick,
    hint: &str,
) {
    let label = ui.label(label);
    field_row(ui, |ui| {
        ui.add(super::text_input(
            egui::TextEdit::singleline(text)
                .hint_text(hint)
                .min_size(field_height())
                .align(egui::Align2::LEFT_CENTER)
                .desired_width(ui.available_width() - BROWSE_WIDTH),
        ))
        .labelled_by(label.id);
        let t = crate::look::of(ui);
        if ui.add(crate::widgets::outlined(&t, "Browse…")).clicked() {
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
/// The file name, and its title ID when known; none when it would only repeat the `heading`.
fn file_line(entry: &citrustool::front::listing::Entry, heading: &str) -> Option<String> {
    match entry.title.as_ref().and_then(|t| t.title_id) {
        Some(id) => Some(format!("{}, Title ID {id:016X}", entry.name)),
        None => (entry.name != heading).then(|| entry.name.clone()),
    }
}

/// A card: a tonal surface with a generous inset.
pub(super) fn card<R>(ui: &mut Ui, roles: &Roles, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(roles.surface_container_low)
        .corner_radius(crate::look::RADIUS.card)
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// The main action of a card: the large filled button over its width; whether it was pressed.
pub(super) fn main_action(ui: &mut Ui, text: &str, hint: &str, enabled: bool) -> bool {
    main_action_unless(ui, text, hint, (!enabled).then_some("An action is running"))
}

/// [`main_action`], disabled with `why` (shown on hover) when there is one.
pub(super) fn main_action_unless(ui: &mut Ui, text: &str, hint: &str, why: Option<&str>) -> bool {
    let t = crate::look::of(ui);
    let action = crate::widgets::large_action(&t, text).full_width();
    ui.add(action.enabled(why.is_none()))
        .on_hover_text(why.unwrap_or(hint))
        .clicked()
}

/// The three steps when nothing to work on is selected.
fn start_card(ui: &mut Ui, roles: &Roles) {
    ui.label(RichText::new("Unpack, change, build again").heading());
    ui.add_space(12.0);
    card(ui, roles, |ui| {
        for (i, step) in guide::start_steps().iter().enumerate() {
            if i > 0 {
                ui.add_space(14.0);
            }
            ui.horizontal_top(|ui| {
                ui.label(
                    RichText::new(format!("{}", i + 1))
                        .family(FontFamily::Name(MEDIUM.into()))
                        .color(roles.on_surface_variant),
                );
                ui.vertical(|ui| {
                    ui.label(RichText::new(step.title).family(FontFamily::Name(MEDIUM.into())));
                    ui.add(
                        egui::Label::new(RichText::new(&step.body).color(roles.on_surface_variant))
                            .wrap(),
                    );
                });
            });
        }
    });
}

/// Unpacking the selected title into a project folder.
fn unpack_card(ui: &mut Ui, roles: &Roles, state: &mut GuiState, in_path: bool) {
    let browse_dir = state.listing.dir.clone();
    let idle = state.running().is_none();
    let keys_missing = state.keys_count.is_none();
    let needs_keys = state.listing.selected().is_some_and(|e| e.needs_keys);
    let mut run = false;
    let mut open_keys = false;
    let Some(Form::Unpack(request)) = &mut state.form else {
        return;
    };
    card(ui, roles, |ui| {
        card_head(
            ui,
            roles,
            "Unpack",
            "Unpack into a project folder you can edit.",
            in_path,
        );
        egui::Grid::new("unpack-fields")
            .num_columns(2)
            .spacing([16.0, 10.0])
            .show(ui, |ui| {
                let (_, entered) = output_row(ui, &mut request.output, &browse_dir, false);
                run |= entered;
                ui.label("");
                ui.checkbox(&mut request.replace, "Replace if it exists");
                ui.end_row();
            });
        if keys_missing && !needs_keys {
            ui.add_space(8.0);
            let line = RichText::new("It is not encrypted: no keys needed.");
            ui.label(line.color(roles.on_surface_variant));
        } else if keys_missing {
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Encrypted titles need your console's keys.")
                        .color(roles.warning),
                );
                if ui.link("Keys and seeds…").clicked() {
                    open_keys = true;
                }
            });
        }
        ui.add_space(8.0);
        if main_action(
            ui,
            "Unpack",
            shortcut!("Unpack the title (", "+Enter)"),
            idle,
        ) {
            run = true;
        }
    });
    if open_keys {
        state.sheet = Some(Sheet::Keys);
    }
    if run {
        state.run_form();
    }
}

/// Building the selected project into an installable file.
fn build_card(ui: &mut Ui, roles: &Roles, state: &mut GuiState, in_path: bool) {
    let browse_dir = state.listing.dir.clone();
    let idle = state.running().is_none();
    let built = state.built.clone();
    let console_set = state.settings.console.is_some();
    let targets = state.targets.clone();
    let ask = state.drop_tail_here().cloned();
    let mut chosen_target = None;
    let mut run = false;
    let mut send = false;
    let mut answer = None;
    let mut output_changed = false;
    let Some(Form::Build(request)) = &mut state.form else {
        return;
    };
    let project = request.project.clone();
    card(ui, roles, |ui| {
        card_head(
            ui,
            roles,
            "Build",
            "Pack the project into an installable file.",
            in_path,
        );
        if !in_path {
            chosen_target = target_switch(ui, request, &targets);
        }
        if let Some(target) = guide::target_of(request) {
            ui.add(
                egui::Label::new(RichText::new(target.explain()).color(roles.on_surface_variant))
                    .wrap(),
            );
        }
        ui.add_space(10.0);
        egui::Grid::new("build-fields")
            .num_columns(2)
            .spacing([16.0, 10.0])
            .show(ui, |ui| {
                let (changed, entered) = output_row(ui, &mut request.output, &browse_dir, true);
                request.edited |= changed;
                run |= entered;
                output_changed |= changed;
                ui.label("");
                ui.checkbox(&mut request.replace, "Replace if it exists");
                ui.end_row();
                ui.label("");
                ui.checkbox(&mut request.verify, "Verify after building");
                ui.end_row();
            });
        egui::CollapsingHeader::new(RichText::new("Advanced").color(roles.on_surface_variant))
            .id_salt("build-advanced")
            .show(ui, |ui| advanced(ui, roles, request));
        if let Some(ask) = &ask {
            ui.add_space(10.0);
            Frame::new()
                .fill(roles.surface_container)
                .corner_radius(crate::look::RADIUS.card)
                .inner_margin(Margin::symmetric(16, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new("Leave the extra data out?")
                            .color(roles.warning)
                            .family(FontFamily::Name(MEDIUM.into())),
                    );
                    ui.add(egui::Label::new(ask.text()).wrap());
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(filled(&crate::look::of(ui), "Build without it"))
                            .clicked()
                        {
                            answer = Some(true);
                        }
                        if ui.add(outlined(&crate::look::of(ui), "Cancel")).clicked() {
                            answer = Some(false);
                        }
                    });
                });
        }
        ui.add_space(8.0);
        let ready = idle && ask.is_none();
        if main_action(
            ui,
            "Build",
            shortcut!("Build the project (", "+Enter)"),
            ready,
        ) {
            run = true;
        }
        // the build's result, or "Created" right after New project made this project
        let ours = |b: &crate::state::Built| {
            b.project == project && matches!(b.kind, BuiltKind::File | BuiltKind::New)
        };
        if let Some(built) = built.filter(ours) {
            ui.add_space(12.0);
            send |= result(ui, roles, &built, console_set && idle);
            if !console_set {
                no_console_hint(ui, roles);
            }
        }
    });
    if let Some(target) = chosen_target {
        state.choose_target(target);
    }
    if send {
        state.choose_action(QuickAction::Send);
    }
    if output_changed {
        // the question was about the old output
        state.drop_tail_ask = None;
    }
    match answer {
        Some(true) => state.build_without_tail(),
        Some(false) => state.cancel_drop_tail(),
        None => {}
    }
    if run && state.drop_tail_here().is_none() {
        state.run_form();
    }
}

/// Sending only the project's changes as a mod: to AzaharPlus, a folder, an SD card or the 3DS.
fn mod_card(ui: &mut Ui, roles: &Roles, state: &mut GuiState) {
    let browse_dir = state.listing.dir.clone();
    let idle = state.running().is_none();
    let built = state.built.clone();
    let blocked = state.blocked();
    let preview = state.preview().cloned();
    let confirm = state.confirm_here().cloned();
    let mut chosen_destination = None;
    let mut run = false;
    let mut answer = None;
    let mut output_changed = false;
    let Some(Form::Build(request)) = &mut state.form else {
        return;
    };
    let project = request.project.clone();
    card(ui, roles, |ui| {
        action_head(ui, roles, "As a mod", Target::Mod.explain());
        ui.label(RichText::new("Send to").color(roles.on_surface_variant));
        let choices: Vec<(ModDestination, &str)> =
            MOD_DESTINATIONS.iter().map(|d| (*d, d.label())).collect();
        chosen_destination = segmented_of(
            ui,
            &crate::look::of(ui),
            &choices,
            Some(request.destination),
        );
        match &preview {
            Some(Ok(preview)) => {
                let files = citrustool::deliver::files_text(preview.files);
                let line = match (preview.files, request.destination) {
                    (0, ModDestination::Folder) => "Nothing to send: no changes.".to_string(),
                    (0, _) => "No changes: a mod of this project that was sent there before is \
                               removed."
                        .to_string(),
                    _ => format!("{files} will be sent"),
                };
                ui.add(egui::Label::new(line).wrap());
                for line in &preview.not_exported {
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("not sent: {line}")).color(roles.warning),
                        )
                        .wrap(),
                    );
                }
            }
            Some(Err(error)) => {
                ui.add(egui::Label::new(RichText::new(error).color(roles.warning)).wrap());
            }
            None => {}
        }
        if let Some(reason) = blocked {
            ui.add(egui::Label::new(RichText::new(reason).color(roles.warning)).wrap());
        }
        ui.add_space(10.0);
        let shows_output = matches!(
            request.destination,
            ModDestination::Folder | ModDestination::SdCard
        );
        egui::Grid::new("mod-fields")
            .num_columns(2)
            .spacing([16.0, 10.0])
            .show(ui, |ui| {
                if shows_output {
                    let (changed, entered) =
                        output_row(ui, &mut request.output, &browse_dir, false);
                    request.edited |= changed;
                    output_changed |= changed;
                    run |= entered;
                }
                // a mod on a device is replaced only after the question below
                if request.destination == ModDestination::Folder {
                    ui.label("");
                    ui.checkbox(&mut request.replace, "Replace if it exists");
                    ui.end_row();
                }
            });
        if let Some(confirm) = &confirm {
            ui.add_space(10.0);
            Frame::new()
                .fill(roles.surface_container)
                .corner_radius(crate::look::RADIUS.card)
                .inner_margin(Margin::symmetric(16, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new("Replace the mod?")
                            .color(roles.warning)
                            .family(FontFamily::Name(MEDIUM.into())),
                    );
                    ui.add(egui::Label::new(&confirm.text).wrap());
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.add(filled(&crate::look::of(ui), "Replace")).clicked() {
                            answer = Some(true);
                        }
                        if ui.add(outlined(&crate::look::of(ui), "Cancel")).clicked() {
                            answer = Some(false);
                        }
                    });
                });
        }
        ui.add_space(8.0);
        let ready = idle && blocked.is_none() && confirm.is_none();
        let nothing = matches!(&preview, Some(Ok(p)) if p.files == 0);
        let (label, says) = if nothing && request.destination != ModDestination::Folder {
            (
                "Remove the mod",
                shortcut!("Take the mod sent before away (", "+Enter)"),
            )
        } else {
            ("Send mod", shortcut!("Send the changes (", "+Enter)"))
        };
        let ready = ready && !(nothing && request.destination == ModDestination::Folder);
        if main_action(ui, label, says, ready) {
            run = true;
        }
        if let Some(built) = built.filter(|b| b.project == project && b.kind == BuiltKind::Mod) {
            ui.add_space(12.0);
            result(ui, roles, &built, false);
        }
    });
    if let Some(destination) = chosen_destination {
        state.choose_destination(destination);
    }
    if output_changed {
        // the question was about the old output
        state.confirm = None;
    }
    match answer {
        Some(true) => state.confirm_replace(),
        Some(false) => state.cancel_confirm(),
        None => {}
    }
    if run {
        state.run_form();
    }
}

/// Sending the CIA to the 3DS: copied onto the SD card over FTP, or installed with FBI.
fn send_card(ui: &mut Ui, roles: &Roles, state: &mut GuiState, in_path: bool) {
    let idle = state.running().is_none();
    let cia = state.sendable();
    let ftp = state.settings.ftp_addr();
    let host = state.settings.console_host();
    let folder = state.settings.cia_folder.clone();
    let mut choice = state.send_choice;
    let mut run = false;
    let mut open_console = false;
    card(ui, roles, |ui| {
        let name = cia.as_deref().map(file_name).unwrap_or_default();
        card_head(
            ui,
            roles,
            "Send to 3DS",
            &format!("Send {name} to the 3DS."),
            in_path,
        );
        let choices: Vec<(SendChoice, &str)> =
            SEND_CHOICES.iter().map(|c| (*c, c.label())).collect();
        if let Some(chosen) = segmented_of(ui, &crate::look::of(ui), &choices, Some(choice)) {
            choice = chosen;
        }
        ui.add_space(6.0);
        match (&ftp, &host) {
            (Some(ftp), Some(host)) => {
                let to = match choice {
                    SendChoice::FtpToSd => {
                        format!("To ftpd at {ftp}, into {folder} on the SD card.")
                    }
                    SendChoice::Fbi => format!(
                        "To FBI at {host}: open Remote Install, then Receive URLs over the network."
                    ),
                };
                ui.add(egui::Label::new(RichText::new(to).color(roles.on_surface_variant)).wrap());
            }
            _ => {
                ui.label(
                    RichText::new("Set the console address in the CitrusTool menu > Console.")
                        .color(roles.warning),
                );
                if ui.link("Open Console settings").clicked() {
                    open_console = true;
                }
            }
        }
        ui.add_space(8.0);
        if main_action(
            ui,
            "Send",
            shortcut!("Send the CIA (", "+Enter)"),
            idle && ftp.is_some() && cia.is_some(),
        ) {
            run = true;
        }
    });
    state.send_choice = choice;
    if open_console {
        state.sheet = Some(Sheet::Console);
    }
    if run {
        state.send(choice);
    }
}

/// Exporting the code as an ARM ELF for Ghidra.
fn elf_card(ui: &mut Ui, roles: &Roles, state: &mut GuiState, in_path: bool) {
    let browse_dir = state.listing.dir.clone();
    let idle = state.running().is_none();
    let built = state.built.clone();
    let subject = state.form.as_ref().map(|f| f.subject().to_path_buf());
    let mut run = false;
    card(ui, roles, |ui| {
        card_head(
            ui,
            roles,
            "Code for Ghidra",
            "Write the game code as an ARM ELF that Ghidra can analyse.",
            in_path,
        );
        egui::Grid::new("elf-fields")
            .num_columns(2)
            .spacing([16.0, 10.0])
            .show(ui, |ui| {
                let (_, entered) = output_row(ui, &mut state.elf_output, &browse_dir, true);
                run |= entered;
                ui.label("");
                ui.checkbox(&mut state.elf_replace, "Replace if it exists");
                ui.end_row();
            });
        ui.add_space(8.0);
        if main_action(
            ui,
            "Export",
            shortcut!("Export the code (", "+Enter)"),
            idle,
        ) {
            run = true;
        }
        if let Some(built) =
            built.filter(|b| Some(&b.project) == subject.as_ref() && b.kind == BuiltKind::Elf)
        {
            ui.add_space(12.0);
            result(ui, roles, &built, false);
        }
    });
    if run {
        state.export_elf();
    }
}

/// Why Send to 3DS cannot run yet.
fn no_console_hint(ui: &mut Ui, roles: &Roles) {
    ui.label(
        RichText::new("Set the console address in the CitrusTool menu > Console to send it.")
            .color(roles.on_surface_variant),
    );
}

/// The end of the loop: what was made, where it is, and what to do with it. Whether the user
/// asked to send the built CIA to the 3DS.
fn result(ui: &mut Ui, roles: &Roles, built: &crate::state::Built, can_send: bool) -> bool {
    let mut send = false;
    Frame::new()
        .fill(roles.surface_container)
        .corner_radius(crate::look::RADIUS.card)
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
                    .color(roles.success)
                    .family(FontFamily::Name(MEDIUM.into())),
            );
            if !built.output.as_os_str().is_empty() {
                ui.add(
                    egui::Label::new(
                        RichText::new(built.output.display().to_string())
                            .color(roles.on_surface_variant),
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
                if built.output.exists()
                    && ui
                        .add(outlined(&crate::look::of(ui), "Show in folder"))
                        .clicked()
                {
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
                if cia
                    && ui
                        .add(outlined(&crate::look::of(ui), "Send to 3DS").enabled(can_send))
                        .on_hover_text("Copy it to the SD card or install it with FBI (T)")
                        .clicked()
                {
                    send = true;
                }
            });
        });
    send
}

/// Opens `dir` in the system's file manager.
fn open_folder(dir: &std::path::Path) {
    // best effort: without a file manager nothing happens, the path is on screen anyway
    let _ = file_manager(dir, false).spawn();
}

/// Opens the folder holding `file` in the system's file manager, with the file marked where the
/// manager can do that.
pub(super) fn show_in_folder(file: &std::path::Path) {
    let _ = file_manager(file, true).spawn();
}

/// What opens the folder `path`, or with `mark` the one holding the file `path`.
#[cfg(windows)]
fn file_manager(path: &std::path::Path, mark: bool) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    let mut command = std::process::Command::new("explorer");
    command.raw_arg(explorer_argument(path, mark));
    command
}

/// What Explorer is told. It reads its own command line: it knows no forward slashes, and the
/// quotes belong around the path alone (a Windows path holds none).
#[cfg(any(windows, test))]
fn explorer_argument(path: &std::path::Path, mark: bool) -> String {
    let path = path.to_string_lossy().replace('/', "\\");
    // the long form that the system gives of a full path is unknown to Explorer as well
    let path = match path.strip_prefix(r"\\?\UNC\") {
        Some(share) => format!(r"\\{share}"),
        None => path.strip_prefix(r"\\?\").unwrap_or(&path).to_string(),
    };
    match mark {
        true => format!("/select,\"{path}\""),
        // a closing backslash would take the quote with it, and a drive needs its own
        false if path.ends_with(":\\") => path,
        false => format!("\"{}\"", path.trim_end_matches('\\')),
    }
}

/// What opens the folder `path`, or with `mark` the one holding the file `path`.
#[cfg(not(windows))]
fn file_manager(path: &std::path::Path, mark: bool) -> std::process::Command {
    let mac = cfg!(target_os = "macos");
    let mut command = std::process::Command::new(if mac { "open" } else { "xdg-open" });
    match mark {
        true if mac => command.arg("-R").arg(path),
        true => command.arg(path.parent().unwrap_or(path)),
        false => command.arg(path),
    };
    command
}

/// The build targets as a segmented button; the one chosen this frame.
fn target_switch(ui: &mut Ui, request: &mut BuildRequest, targets: &[Target]) -> Option<Target> {
    // a mod is its own action now
    let targets: Vec<Target> = targets
        .iter()
        .copied()
        .filter(|t| *t != Target::Mod)
        .collect();
    let current = guide::target_of(request);
    let choices: Vec<(Target, &str)> = targets.iter().map(|t| (*t, t.label())).collect();
    segmented_of(ui, &crate::look::of(ui), &choices, current)
}

/// The crypto mode and the kind to build, for builds the targets do not cover.
fn advanced(ui: &mut Ui, roles: &Roles, request: &mut BuildRequest) {
    egui::Grid::new("build-advanced-fields")
        .num_columns(2)
        .spacing([16.0, 10.0])
        .show(ui, |ui| {
            let label = ui.label(field::CRYPTO);
            let t = crate::look::of(ui);
            let width = ui.available_width();
            let shown = request.mode.label();
            crate::widgets::select(ui, &t, "crypto", shown, width, |ui| {
                for mode in BUILD_MODES {
                    ui.selectable_value(&mut request.mode, mode, mode.label());
                }
            })
            .labelled_by(label.id);
            ui.end_row();
            ui.label("");
            ui.add(
                egui::Label::new(
                    RichText::new(request.mode.outcome()).color(roles.on_surface_variant),
                )
                .wrap(),
            );
            ui.end_row();
            let label = ui.label(field::BUILD_AS);
            let mut kind = request.kind;
            crate::widgets::select(ui, &t, "build-as", kind.label(), width, |ui| {
                for choice in request.kinds() {
                    ui.selectable_value(&mut kind, choice, choice.label());
                }
            })
            .labelled_by(label.id);
            if kind != request.kind {
                request.set_kind(kind);
            }
            ui.end_row();
        });
}

/// A card's output row: label, field and a folder (unpack) or file (build) picker. Whether the
/// user changed the output, and whether they pressed Enter in it.
pub(super) fn output_row(
    ui: &mut Ui,
    output: &mut String,
    browse_dir: &std::path::Path,
    file: bool,
) -> (bool, bool) {
    let label = ui.label(field::OUTPUT);
    let mut changed = false;
    let mut entered = false;
    field_row(ui, |ui| {
        let field = ui
            .add(super::text_input(
                egui::TextEdit::singleline(output)
                    .min_size(field_height())
                    .align(egui::Align2::LEFT_CENTER)
                    .desired_width(ui.available_width() - BROWSE_WIDTH),
            ))
            .labelled_by(label.id);
        changed = field.changed();
        entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let t = crate::look::of(ui);
        if ui.add(crate::widgets::outlined(&t, "Browse…")).clicked() {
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

#[cfg(test)]
mod explorer_tests {
    use super::explorer_argument;

    #[test]
    fn explorer_gets_a_path_it_knows() {
        let told = |path: &str, mark| explorer_argument(std::path::Path::new(path), mark);
        assert_eq!(
            told(r"C:\Games\Mario Kart 7\0000/romfs/Course/a.szs", true),
            r#"/select,"C:\Games\Mario Kart 7\0000\romfs\Course\a.szs""#
        );
        assert_eq!(told(r"\\?\C:\Games\my mod\", false), r#""C:\Games\my mod""#);
        assert_eq!(
            told(r"\\?\UNC\nas\games\a.cia", true),
            r#"/select,"\\nas\games\a.cia""#
        );
        assert_eq!(told(r"E:\", false), r"E:\");
    }
}
