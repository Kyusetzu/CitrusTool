//! The app settings behind the CitrusTool menu: a sheet over the window with a list of pages,
//! the appearance, the keys and seeds, the console, the emulator, the keyboard shortcuts and the
//! version.

use eframe::egui::{self, Color32, FontFamily, RichText, ThemePreference, Ui};

use crate::icons::Icon;
use crate::look::Tokens;
use crate::scheme::Pal;
use crate::scheme::SEEDS;
use crate::state::{GuiState, SHEETS, Sheet, Status};
use crate::theme::MEDIUM;
use crate::widgets;
use crate::widgets::{filled, outlined, segmented_of};
use citrustool::front::guide;
use citrustool::front::setup::seeddb_ready;
use citrustool::keys_cmd::ExportFormat;

/// The keys the GUI answers to, for the Keyboard shortcuts sheet.
pub const SHORTCUTS: &[(&str, &str)] = &[
    ("X", "Unpack the title, or decompress code"),
    ("B", "Build the project"),
    ("M", "Send the project's changes as a mod"),
    ("F", "The project's files"),
    ("W", "The project's text"),
    ("G", "The project's textures"),
    ("A", "The project's audio"),
    ("D", "The project's models"),
    ("R", "The project's archives"),
    ("N", "New project from a homebrew ELF"),
    ("E", "Export the code for Ghidra"),
    ("T", "Send the CIA to the 3DS"),
    ("I", "Info"),
    ("V", "Verify"),
    (shortcut!("", "+Enter"), "Run the editor's action"),
    ("Up/Down, PgUp/PgDn", "Move in the list"),
    ("Home/End", "The list's start or end"),
    ("Enter", "Open the selected folder"),
    ("Backspace, Alt+Up", "The parent folder"),
    ("Left/Right", "Fold or unfold in a tree, step a frame"),
    (shortcut!("", "+K"), "Search titles, files and actions"),
    (shortcut!("", "+B"), "Fold the explorer, or bring it back"),
    ("Ctrl+Tab", "The next expert tab, with Shift the one before"),
    (shortcut!("", "+S"), "Save the text"),
    (shortcut!("", "+F"), "Find in the text (expert)"),
    ("Ctrl+H", "Replace in the text (expert)"),
    ("Space", "Play or pause"),
    (
        shortcut!("", "+Z"),
        "Take the last change of the course map back, with Shift make it again",
    ),
    ("Delete", "Take the chosen point of the course map away"),
    ("+/-", "Zoom the pixel grid (expert)"),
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

    /// Its symbol in the menu and in the list of pages.
    pub(super) fn icon(self) -> Icon {
        match self {
            Sheet::Keys => Icon::Key,
            Sheet::Console => Icon::Wifi,
            Sheet::Emulator => Icon::SportsEsports,
            Sheet::Appearance => Icon::Palette,
            Sheet::Shortcuts => Icon::Keyboard,
            Sheet::About => Icon::Info,
        }
    }
}

/// The palettes the Appearance page shows, by their names.
const PALETTES: [(&str, Pal); 5] = [
    ("Primary", Pal::Primary),
    ("Secondary", Pal::Secondary),
    ("Tertiary", Pal::Tertiary),
    ("Neutral", Pal::Neutral),
    ("Neutral variant", Pal::NeutralVariant),
];

/// The tones shown of each.
const TONES: [u8; 11] = [0, 10, 20, 30, 40, 50, 60, 70, 80, 90, 100];

/// The colour of a tone's number on it: its palette's lightest or darkest.
fn tone_ink(seed: Color32, pal: Pal, tone: u8) -> Color32 {
    crate::scheme::tone(seed, pal, if tone < 50 { 100 } else { 0 })
}

/// The widest and the highest the settings get.
const SHEET: egui::Vec2 = egui::vec2(1180.0, 780.0);
/// The width of the navigation list, and in a narrow window.
const NAV: f32 = 260.0;
const NARROW_NAV: f32 = 196.0;
/// The room inside the list's edge, which holds the focus rings.
const NAV_MARGIN: i8 = 8;
/// The window's width the narrow list is for.
const NARROW: f32 = 900.0;
/// The room inside the sheet's edge: a card in it has corners around the same centre.
const EDGE: f32 = 12.0;
/// The width of a page from which the palettes have the preview beside them.
const BESIDE: f32 = 720.0;
const PREVIEW: f32 = 280.0;
/// A seed's swatch, and the gap between two, which leaves room for their rings.
const SWATCH: f32 = 64.0;
const SWATCH_CORNER: u8 = 20;
const SWATCH_GAP: f32 = 12.0;
/// A row of tones, and the width of its name.
const TONE_HEIGHT: f32 = 36.0;
const TONE_NAME: f32 = 104.0;

/// The open settings: the pages' list at the left, the page beside it.
pub(super) fn sheet(ui: &mut Ui, state: &mut GuiState) {
    let Some(sheet) = state.sheet else {
        return;
    };
    let t = crate::look::of(ui);
    let window = ui.ctx().content_rect().size();
    let outside = 2.0 * (t.size.gap + EDGE);
    let size = (window - egui::Vec2::splat(outside)).min(SHEET);
    let mut close = false;
    let mut chosen = None;
    let modal = egui::Modal::new(egui::Id::unique("citrustool-sheet"))
        .frame(super::sheet_frame(ui, EDGE))
        .backdrop_color(crate::theme::SCRIM)
        .show(ui.ctx(), |ui| {
            ui.set_min_size(size);
            ui.set_max_size(size);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = t.size.gap;
                let nav = if window.x < NARROW { NARROW_NAV } else { NAV };
                let nav = egui::vec2(nav, size.y);
                super::tool_card(ui, t.roles.surface_container_low, nav, |ui| {
                    // the list lies on the sheet, not on a pane of its own tone, so its edge shows
                    egui::Frame::new()
                        .inner_margin(egui::Margin::same(NAV_MARGIN))
                        .show(ui, |ui| {
                            close = navigation(ui, &t, sheet, &mut chosen);
                        });
                });
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    egui::ScrollArea::vertical()
                        .id_salt(("settings-page", sheet.title()))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            page(ui, &t, state, sheet);
                            show_focused(ui);
                        });
                });
            });
        });
    if let Some(page) = chosen
        && state.sheet.is_some()
    {
        state.sheet = Some(page);
    }
    if close || modal.should_close() {
        state.sheet = None;
    }
}

/// The way back and the list of pages; whether the way back was taken.
fn navigation(ui: &mut Ui, t: &Tokens, sheet: Sheet, chosen: &mut Option<Sheet>) -> bool {
    ui.spacing_mut().item_spacing.y = 2.0;
    let close = ui
        .horizontal(|ui| {
            let close = widgets::icon_button(t, Icon::ArrowBack, "Close");
            let close = ui.add(close).on_hover_text("Back (Esc)").clicked();
            ui.label(RichText::new("Settings").font(t.type_scale.title_large.font()));
            close
        })
        .inner;
    ui.add_space(6.0);
    for page in SHEETS {
        let row = widgets::list_row(t, page.title())
            .icon(page.icon())
            .selected(page == sheet)
            .name(&format!("Settings page: {}", page.title()));
        if ui.add(row).clicked() {
            *chosen = Some(page);
        }
    }
    close
}

/// Scrolls to the control of the page that just got the focus, if it is out of view.
fn show_focused(ui: &Ui) {
    let Some(id) = ui.ctx().memory(|m| m.focused()) else {
        return;
    };
    if let Some(response) = ui.ctx().read_response(id)
        && response.gained_focus()
        && ui.min_rect().contains_rect(response.rect)
    {
        ui.scroll_to_rect(response.rect.expand(8.0), None);
    }
}

/// A page of the settings.
fn page(ui: &mut Ui, t: &Tokens, state: &mut GuiState, sheet: Sheet) {
    ui.spacing_mut().item_spacing.y = 6.0;
    if sheet == Sheet::Appearance {
        appearance(ui, t, state);
        return;
    }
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
    page_card(ui, t.roles.surface_container_lowest, |ui| {
        page_title(ui, t, sheet.title());
        for section in sections.iter().filter(|s| shows.contains(&s.title)) {
            // a page of one section has its title as the heading already
            let title = (section.title != sheet.title()).then_some(section.title);
            section_head(ui, t, title, section.status.as_deref());
            for line in &section.lines {
                let line = RichText::new(line).color(t.roles.on_surface_variant);
                ui.add(egui::Label::new(line).wrap());
            }
            ui.add_space(6.0);
            match section.title {
                "Keys" => key_actions(ui, t, state, idle),
                "Console" => console_fields(ui, t, state, idle),
                "Emulator" => emulator_folder(ui, t, state),
                _ => {}
            }
            ui.add_space(12.0);
        }
        match sheet {
            Sheet::Shortcuts => shortcuts(ui, t),
            Sheet::About => about(ui, t),
            _ => {}
        }
    });
}

/// A card of a page, as wide as the page.
fn page_card<R>(ui: &mut Ui, fill: Color32, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(fill)
        .corner_radius(crate::look::RADIUS.card)
        .inner_margin(egui::Margin::symmetric(20, 16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// The page's heading.
fn page_title(ui: &mut Ui, t: &Tokens, title: &str) {
    ui.label(RichText::new(title).font(t.type_scale.headline_small.font()));
    ui.add_space(6.0);
}

/// The theme, the colour the scheme is made from, its palettes and what they look like.
fn appearance(ui: &mut Ui, t: &Tokens, state: &mut GuiState) {
    let r = &t.roles;
    page_card(ui, r.surface_container_lowest, |ui| {
        page_title(ui, t, Sheet::Appearance.title());
        let intro = "One colour makes the whole scheme, for light and dark.";
        ui.add(egui::Label::new(RichText::new(intro).color(r.on_surface_variant)).wrap());
        ui.add_space(8.0);
        ui.label(RichText::new("Theme").font(t.type_scale.title_small.font()));
        theme_switch(ui, t, state);
        ui.add_space(8.0);
        ui.label(RichText::new("Colour").font(t.type_scale.title_small.font()));
        swatches(ui, t, state);
    });
    ui.add_space(t.size.gap - ui.spacing().item_spacing.y);
    let room = ui.available_width();
    let beside = room >= BESIDE;
    let palettes_width = if beside {
        room - PREVIEW - t.size.gap
    } else {
        room
    };
    let layout = if beside {
        egui::Layout::left_to_right(egui::Align::Min)
    } else {
        egui::Layout::top_down(egui::Align::Min)
    };
    let gap = egui::Vec2::splat(t.size.gap);
    ui.allocate_ui_with_layout(egui::vec2(room, 0.0), layout, |ui| {
        ui.spacing_mut().item_spacing = gap;
        ui.allocate_ui(egui::vec2(palettes_width, 0.0), |ui| {
            ui.vertical(|ui| page_card(ui, r.surface_container, |ui| palettes(ui, t)));
        });
        ui.allocate_ui(egui::vec2(ui.available_width(), 0.0), |ui| {
            ui.vertical(|ui| page_card(ui, r.surface_container, |ui| preview(ui, t)));
        });
    });
}

/// The seven seed colours as swatches of what they make, the chosen one with a check.
fn swatches(ui: &mut Ui, t: &Tokens, state: &mut GuiState) {
    let current = state.seed.min(SEEDS.len() - 1);
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::splat(SWATCH_GAP);
        for (i, (name, seed)) in SEEDS.into_iter().enumerate() {
            if swatch(ui, t, name, seed, i == current).clicked() {
                state.set_seed(i);
                ui.ctx().request_repaint();
            }
        }
    });
    ui.add_space(4.0);
    let (name, seed) = SEEDS[current];
    let says = format!(
        "{name}, seed #{:02X}{:02X}{:02X}",
        seed.r(),
        seed.g(),
        seed.b()
    );
    ui.label(
        RichText::new(says)
            .small()
            .color(t.roles.on_surface_variant),
    );
}

/// One seed: its primary over its tertiary and secondary containers, in the theme shown.
fn swatch(ui: &mut Ui, t: &Tokens, name: &str, seed: Color32, chosen: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(SWATCH), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::accesskit::Role::RadioButton, true, chosen, name)
    });
    if ui.is_rect_visible(rect) {
        let own = crate::look::tokens(seed, t.theme).roles;
        let painter = ui.painter();
        let round = egui::CornerRadius::same(SWATCH_CORNER);
        painter.rect_filled(rect, round, own.primary);
        let (sw, se) = (
            egui::CornerRadius {
                sw: SWATCH_CORNER,
                ..egui::CornerRadius::ZERO
            },
            egui::CornerRadius {
                se: SWATCH_CORNER,
                ..egui::CornerRadius::ZERO
            },
        );
        let middle = rect.center();
        let left = egui::Rect::from_min_max(
            egui::pos2(rect.left(), middle.y),
            egui::pos2(middle.x, rect.bottom()),
        );
        let right = egui::Rect::from_min_max(middle, rect.max);
        painter.rect_filled(left, sw, own.tertiary_container);
        painter.rect_filled(right, se, own.secondary_container);
        super::paint_state_layer(ui, &response, own.on_primary, round);
        let painter = ui.painter();
        let ring = |out: f32, colour| {
            painter.rect_stroke(
                rect.expand(out),
                SWATCH_CORNER + out as u8,
                egui::Stroke::new(2.0, colour),
                egui::StrokeKind::Outside,
            );
        };
        if chosen {
            painter.circle_filled(middle, 14.0, own.on_primary);
            let size = t.size.icon_small;
            widgets::paint_icon(painter, Icon::Check, false, middle, size, own.primary);
            ring(2.0, t.roles.on_surface);
        }
        if response.has_focus() {
            ring(5.0, t.roles.primary);
        }
    }
    response.on_hover_text(name)
}

/// The scheme's palettes, each tone with its number.
fn palettes(ui: &mut Ui, t: &Tokens) {
    ui.label(RichText::new("Tonal palettes").font(t.type_scale.title_small.font()));
    ui.add_space(4.0);
    // beside its row a name takes room the numbers need in a narrow page
    let named = ui.available_width() - TONE_NAME >= 11.0 * 26.0;
    for (name, pal) in PALETTES {
        let quiet = t.roles.on_surface_variant;
        if !named {
            ui.label(RichText::new(name).small().color(quiet));
        }
        let size = egui::vec2(ui.available_width(), TONE_HEIGHT);
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::accesskit::Role::Image,
                true,
                format!("{name} palette, tones 0 to 100"),
            )
        });
        let painter = ui.painter();
        let mut x = rect.left();
        if named {
            let at = rect.left_center();
            let font = t.type_scale.body_small.font();
            painter.text(at, egui::Align2::LEFT_CENTER, name, font, quiet);
            x += TONE_NAME;
        }
        let width = (rect.right() - x) / TONES.len() as f32;
        let last = TONES.len() - 1;
        for (i, tone) in TONES.into_iter().enumerate() {
            let cell = egui::Rect::from_min_max(
                egui::pos2(x + width * i as f32, rect.top()),
                egui::pos2(x + width * (i + 1) as f32, rect.bottom()),
            );
            let end = |is: bool| if is { 12 } else { 0 };
            let corner = egui::CornerRadius {
                nw: end(i == 0),
                sw: end(i == 0),
                ne: end(i == last),
                se: end(i == last),
            };
            painter.rect_filled(cell, corner, crate::scheme::tone(t.seed, pal, tone));
            painter.text(
                cell.center(),
                egui::Align2::CENTER_CENTER,
                tone,
                t.type_scale.label_small.font(),
                tone_ink(t.seed, pal, tone),
            );
        }
    }
}

/// The kit as it looks in this scheme: a picture, which takes no click and no focus and has one
/// name.
fn preview(ui: &mut Ui, t: &Tokens) {
    let r = &t.roles;
    ui.spacing_mut().item_spacing.y = 10.0;
    ui.label(RichText::new("Preview").font(t.type_scale.title_small.font()));
    let shown = ui.scope(|ui| {
        for button in [
            widgets::filled(t, "Build for emulator").icon(Icon::RocketLaunch),
            widgets::tonal(t, "Open files").icon(Icon::Edit),
            widgets::outlined(t, "Send to AzaharPlus").icon(Icon::Send),
        ] {
            ui.add(button.full_width().picture());
        }
        ui.horizontal_wrapped(|ui| {
            let keys = widgets::chip(t, "Keys ready")
                .icon(Icon::Key)
                .on_container(r.tertiary_container, r.on_tertiary_container);
            ui.add(keys.picture());
            ui.add(widgets::filter_chip(t, "Texture", true).picture());
        });
        super::section_card(ui, r.surface_container_highest, |ui| {
            let galley = ui.painter().layout(
                "Text on a raised surface stays readable in both themes.".into(),
                t.type_scale.body_medium.font(),
                r.on_surface_variant,
                ui.available_width(),
            );
            let (rect, _) = ui.allocate_exact_size(galley.size(), egui::Sense::empty());
            ui.painter().galley(rect.min, galley, r.on_surface_variant);
        });
    });
    shown.response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::accesskit::Role::Image,
            true,
            "Preview: buttons, chips and text in these colours",
        )
    });
}

/// A section's title with its status in the ok or warn tone.
fn section_head(ui: &mut Ui, t: &Tokens, title: Option<&str>, status: Option<&str>) {
    ui.horizontal_wrapped(|ui| {
        if let Some(title) = title {
            ui.label(RichText::new(title).family(FontFamily::Name(MEDIUM.into())));
        }
        if let Some(status) = status {
            let colour = if ["Ready", "Set", "Found"]
                .iter()
                .any(|word| status.starts_with(word))
            {
                t.roles.success
            } else {
                t.roles.warning
            };
            ui.label(RichText::new(status).color(colour));
        }
    });
}

/// The keys and what they do.
fn shortcuts(ui: &mut Ui, t: &Tokens) {
    ui.spacing_mut().item_spacing = egui::vec2(16.0, 8.0);
    for (keys, what) in SHORTCUTS {
        ui.horizontal_top(|ui| {
            // the keys in a column of their own, what they do wraps beside it
            let size = egui::vec2(SHORTCUT_KEYS, 0.0);
            ui.allocate_ui(size, |ui| {
                ui.set_width(SHORTCUT_KEYS);
                let quiet = t.roles.on_surface_variant;
                ui.label(RichText::new(*keys).monospace().color(quiet));
            });
            ui.add(egui::Label::new(*what).wrap());
        });
    }
}

/// The width of the shortcuts' keys.
const SHORTCUT_KEYS: f32 = 150.0;

/// The version, and where the keys come from.
fn about(ui: &mut Ui, t: &Tokens) {
    ui.label(RichText::new("CitrusTool").family(FontFamily::Name(MEDIUM.into())));
    ui.label(concat!("Version ", env!("CARGO_PKG_VERSION")));
    ui.label("Licence: MIT or Apache-2.0, at your choice");
    ui.add_space(6.0);
    ui.add(
        egui::Label::new(
            RichText::new(
                "Unpacks and rebuilds Nintendo 3DS titles. It ships no keys: encrypted titles need those of your own console.",
            )
            .color(t.roles.on_surface_variant),
        )
        .wrap(),
    );
}

/// Asks for the folder of a console dump.
pub(super) fn pick_dump(start: &std::path::Path) -> Option<std::path::PathBuf> {
    rfd::FileDialog::new()
        .set_title("The console dump: citrustool-<date>-<time>")
        .set_directory(start)
        .pick_folder()
}

/// Putting the keys in place: from a console dump or an existing key file.
pub(super) fn key_actions(ui: &mut Ui, t: &Tokens, state: &mut GuiState, idle: bool) {
    let start = state.listing.dir.clone();
    ui.horizontal_wrapped(|ui| {
        // the buttons and the formats on one line
        ui.spacing_mut().interact_size.y = t.size.button;
        let dump = ui.add(filled(t, "Use console dump…").enabled(idle));
        if dump.clicked()
            && let Some(dir) = pick_dump(&start)
        {
            state.setup_from_dump(dir);
        }
        if ui
            .add(outlined(t, "Import key file…").enabled(idle))
            .clicked()
            && let Some(file) = rfd::FileDialog::new().set_directory(&start).pick_file()
        {
            state.setup_import(file);
        }
        let has_keys = state.keys_count.is_some();
        if ui
            .add(outlined(t, "Export key file…").enabled(idle && has_keys))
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
        if let Some(format) = segmented_of(ui, t, &formats, Some(state.keys_format)) {
            state.keys_format = format;
        }
        if ui
            .add(outlined(t, "Show key details").enabled(idle))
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
            Status::Info(text) => (text, t.roles.on_surface_variant),
            Status::Error(text) => (text, t.roles.error),
        };
        ui.add(egui::Label::new(RichText::new(text).color(colour)).wrap());
    }
}

/// The 3DS on the network: its address, ftpd's port and the folder CIAs are copied to.
fn console_fields(ui: &mut Ui, t: &Tokens, state: &mut GuiState, idle: bool) {
    let mut changed = false;
    super::card_fields(ui, "console-fields", |ui| {
        let label = ui.label("Address");
        let mut address = state.settings.console.clone().unwrap_or_default();
        let field = ui
            .add(super::tall_text_input(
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
            .add(super::tall_text_input(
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
            .add(super::tall_text_input(egui::TextEdit::singleline(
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
        .add(outlined(t, "Test connection").enabled(ready))
        .on_hover_text("Logs in to ftpd on the 3DS and out again")
        .clicked()
    {
        state.test_connection();
    }
    if let Some(result) = &state.console_result {
        let (text, colour) = match result {
            Status::Info(text) => (text, t.roles.on_surface_variant),
            Status::Error(text) => (text, t.roles.error),
        };
        ui.add(egui::Label::new(RichText::new(text).color(colour)).wrap());
    }
}

/// AzaharPlus's data folder, when it is not where CitrusTool looks.
fn emulator_folder(ui: &mut Ui, t: &Tokens, state: &mut GuiState) {
    ui.horizontal_wrapped(|ui| {
        if ui.add(outlined(t, "Choose folder…")).clicked()
            && let Some(dir) = rfd::FileDialog::new().pick_folder()
        {
            state.settings.azahar_dir = Some(dir);
            state.save_settings();
        }
        if state.settings.azahar_dir.is_some() && ui.add(outlined(t, "Find it again")).clicked() {
            state.settings.azahar_dir = None;
            state.save_settings();
        }
    });
}

/// The light/dark switch: a segmented button of System, Light and Dark.
fn theme_switch(ui: &mut Ui, t: &Tokens, state: &mut GuiState) {
    let choices = [
        (ThemePreference::System, "System"),
        (ThemePreference::Light, "Light"),
        (ThemePreference::Dark, "Dark"),
    ];
    if let Some(choice) = segmented_of(ui, t, &choices, Some(state.theme)) {
        state.set_theme(choice);
        ui.ctx().set_theme(choice);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{
        Fixture, fixture, gpu_sized, harness, harness_sized, looks, painted_colours, state_at,
    };
    use super::*;
    use crate::scheme::SEEDS;
    use crate::state::SHEETS;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    type H = Harness<'static, GuiState>;

    fn on(f: &Fixture, sheet: Sheet) -> GuiState {
        let mut state = state_at(f, "game.cia");
        state.sheet = Some(sheet);
        state
    }

    fn nav(h: &H, sheet: Sheet) -> egui_kittest::Node<'_> {
        let name = format!("Settings page: {}", sheet.title());
        h.get_by(move |n| n.label().as_deref() == Some(name.as_str()))
    }

    fn chosen(node: &egui_kittest::Node<'_>) -> bool {
        node.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True)
    }

    /// Every shape drawn, those in groups among them.
    fn rects(h: &H) -> Vec<egui::epaint::RectShape> {
        fn walk(shape: &egui::Shape, out: &mut Vec<egui::epaint::RectShape>) {
            match shape {
                egui::Shape::Rect(r) => out.push(r.clone()),
                egui::Shape::Vec(list) => list.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for s in &h.output().shapes {
            walk(&s.shape, &mut out);
        }
        out
    }

    /// What the settings remember, and the page each is on. Not settings but where a view was
    /// left (they are chosen in that view): none.
    fn page_of() -> Vec<(&'static str, Option<Sheet>)> {
        // a field added to either breaks these patterns until it has a page
        let citrustool::front::settings::Settings {
            console: _,
            ftp_port: _,
            cia_folder: _,
            azahar_dir: _,
            mod_destination: _,
            last_folder: _,
            model_view: _,
            explain_steps: _,
        } = citrustool::front::settings::Settings::default();
        let crate::theme::Preference { theme: _, seed: _ } =
            crate::theme::load_preference(std::path::Path::new("/nonexistent"));
        vec![
            ("Theme", Some(Sheet::Appearance)),
            ("Colour", Some(Sheet::Appearance)),
            ("Use console dump…", Some(Sheet::Keys)),
            ("Import key file…", Some(Sheet::Keys)),
            ("Export key file…", Some(Sheet::Keys)),
            ("Azahar", Some(Sheet::Keys)),
            ("Seeds", Some(Sheet::Keys)),
            ("Show key details", Some(Sheet::Keys)),
            ("Address", Some(Sheet::Console)),
            ("FTP port", Some(Sheet::Console)),
            ("CIA folder", Some(Sheet::Console)),
            ("Choose folder…", Some(Sheet::Emulator)),
            ("The last mod destination", None),
            ("The last folder", None),
            ("The last model view", None),
            ("The explanation column", None),
        ]
    }

    #[test]
    fn every_setting_has_a_page() {
        let f = fixture();
        let mut h = harness(on(&f, Sheet::Keys));
        for sheet in SHEETS {
            nav(&h, sheet).click();
            h.run();
            assert_eq!(h.state().sheet, Some(sheet));
            let at: Vec<Sheet> = SHEETS
                .into_iter()
                .filter(|s| chosen(&nav(&h, *s)))
                .collect();
            assert_eq!(at, [sheet]);
            for (setting, page) in page_of() {
                if page == Some(sheet) {
                    assert!(h.query_all_by_label(setting).next().is_some(), "{setting}");
                }
            }
        }
    }

    #[test]
    fn no_page_without_a_setting_or_help() {
        let pages: Vec<Sheet> = page_of().into_iter().filter_map(|(_, p)| p).collect();
        for sheet in SHEETS {
            assert!(
                pages.contains(&sheet) || [Sheet::Shortcuts, Sheet::About].contains(&sheet),
                "{sheet:?}"
            );
        }
    }

    #[test]
    fn seed_swatch_click_restyles_and_is_saved() {
        let f = fixture();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("theme");
        let mut state = on(&f, Sheet::Appearance);
        state.theme_file = Some(file.clone());
        state.theme = ThemePreference::Light;
        let mut h = harness(state);
        h.ctx.set_theme(egui::Theme::Light);
        h.run();
        for (i, (name, seed)) in SEEDS.into_iter().enumerate().rev() {
            h.get_by_label(name).click();
            h.run();
            assert_eq!(h.state().seed, i);
            assert_eq!(crate::theme::load_preference(&file).seed, i);
            let r = crate::look::tokens(seed, egui::Theme::Light).roles;
            assert!(
                painted_colours(&h.output().shapes).contains(&r.primary),
                "{name}"
            );
            // the chosen one says so, and is named with its colour
            for (other, _) in SEEDS {
                assert_eq!(chosen(&h.get_by_label(other)), other == name, "{other}");
            }
            h.get_by_label(&format!(
                "{name}, seed #{:02X}{:02X}{:02X}",
                seed.r(),
                seed.g(),
                seed.b()
            ));
        }
    }

    #[test]
    fn swatches_show_their_scheme_and_a_check() {
        let f = fixture();
        let mut state = on(&f, Sheet::Appearance);
        state.theme = ThemePreference::Dark;
        let mut h = harness(state);
        h.ctx.set_theme(egui::Theme::Dark);
        h.run();
        let drawn = painted_colours(&h.output().shapes);
        for (name, seed) in SEEDS {
            let r = crate::look::tokens(seed, egui::Theme::Dark).roles;
            for c in [r.primary, r.secondary_container, r.tertiary_container] {
                assert!(drawn.contains(&c), "{name} {c:?}");
            }
        }
        // a check stands on the chosen swatch
        let rect = h.get_by_label("Lime").rect();
        let check = crate::icons::Icon::Check.code_point().to_string();
        assert!(h.output().shapes.iter().any(|s| matches!(
            &s.shape,
            egui::Shape::Text(t) if t.galley.text() == check && rect.contains(t.pos)
        )));
    }

    #[test]
    fn theme_segmented_system_light_dark() {
        let f = fixture();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("theme");
        let mut state = on(&f, Sheet::Appearance);
        state.theme_file = Some(file.clone());
        let mut h = harness(state);
        for (word, theme, dark) in [
            ("Dark", ThemePreference::Dark, Some(true)),
            ("Light", ThemePreference::Light, Some(false)),
            ("System", ThemePreference::System, None),
        ] {
            h.get_by_label(word).click();
            h.run();
            assert_eq!(h.state().theme, theme);
            assert_eq!(crate::theme::load_preference(&file).theme, theme);
            if let Some(dark) = dark {
                assert_eq!(h.ctx.theme() == egui::Theme::Dark, dark, "at once");
            }
            for other in ["System", "Light", "Dark"] {
                assert_eq!(chosen(&h.get_by_label(other)), other == word, "{other}");
            }
        }
    }

    #[test]
    fn the_palettes_show_readable_tones() {
        let f = fixture();
        for (name, seed) in SEEDS {
            for (_, pal) in PALETTES {
                for tone in TONES {
                    let fill = crate::scheme::tone(seed, pal, tone);
                    let ratio = crate::look::contrast(tone_ink(seed, pal, tone), fill);
                    assert!(ratio >= 4.5, "{name} {pal:?} {tone}: {ratio:.2}");
                }
            }
        }
        let h = harness(on(&f, Sheet::Appearance));
        for (name, _) in PALETTES {
            h.get_by_label(&format!("{name} palette, tones 0 to 100"));
        }
    }

    #[test]
    fn dialogs_have_m3_corners_and_focus() {
        let f = fixture();
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let mut h = harness(on(&f, Sheet::Appearance));
            h.ctx.set_theme(theme);
            h.run();
            let shapes = rects(&h);
            let window = h.ctx.content_rect();
            let dialog = crate::look::tokens(crate::look::DEFAULT_SEED, theme)
                .roles
                .surface_container_high;
            let sheet = shapes
                .iter()
                .rev()
                .find(|r| r.corner_radius == egui::CornerRadius::same(28) && r.fill == dialog)
                .expect("a sheet with 28 px corners")
                .rect;
            assert!(window.shrink(8.0).contains_rect(sheet));
            assert!(
                shapes
                    .iter()
                    .any(|r| r.fill == crate::theme::SCRIM && r.rect.contains_rect(window)),
                "a scrim under it"
            );
            // Tab stays inside, whatever lies behind
            let mut seen = std::collections::HashSet::new();
            for _ in 0..40 {
                h.key_press(egui::Key::Tab);
                h.run();
                let id = h.ctx.memory(|m| m.focused());
                let Some(node) = h.root().children_recursive().find(|n| n.is_focused()) else {
                    continue;
                };
                assert!(
                    sheet.contains_rect(node.rect()),
                    "{:?}",
                    node.accesskit_node().label()
                );
                seen.insert(id);
            }
            assert!(seen.len() > 15, "{theme:?} {}", seen.len());
        }
    }

    #[test]
    fn the_preview_takes_no_focus() {
        let f = fixture();
        let mut h = harness(on(&f, Sheet::Appearance));
        for _ in 0..40 {
            h.key_press(egui::Key::Tab);
            h.run();
            if let Some(node) = h.root().children_recursive().find(|n| n.is_focused()) {
                let label = node.accesskit_node().label().unwrap_or_default();
                assert!(!label.contains("Preview"), "{label}");
            }
        }
        // one node that says what is shown, and none of what is drawn in it
        h.get_by_label("Preview: buttons, chips and text in these colours");
        for part in ["Build for emulator", "Open files", "Keys ready", "Texture"] {
            assert!(h.query_by_label(part).is_none(), "{part}");
        }
        // it draws as the kit does
        let r = crate::look::tokens(crate::look::DEFAULT_SEED, h.ctx.theme()).roles;
        assert!(painted_colours(&h.output().shapes).contains(&r.primary));
    }

    #[test]
    fn the_shortcuts_list_every_key() {
        use citrustool::front::actions::QuickAction::*;
        let actions = [
            Unpack, Info, Verify, Send, Elf, Build, Mod, Files, Text, Textures, Audio, Models,
            Archives, New, Decompress,
        ];
        for action in actions {
            // an action added to the front breaks this match until it is listed above
            match action {
                Unpack | Info | Verify | Send | Elf | Build | Mod | Files | Text | Textures
                | Audio | Models | Archives | New | Decompress => {}
            }
            let key = action.key().to_string();
            assert!(SHORTCUTS.iter().any(|(k, _)| *k == key), "{action:?} {key}");
        }
        for key in [
            shortcut!("", "+Enter"),
            "Enter",
            "S",
            "K",
            "?",
            "Esc",
            shortcut!("", "+K"),
            shortcut!("", "+B"),
            shortcut!("", "+S"),
            shortcut!("", "+F"),
            "Ctrl+H",
            "Ctrl+Tab",
            "Space",
            "Backspace",
            "Alt+Up",
            "Home",
            "End",
            "Left",
            "Right",
            "PgUp",
            "PgDn",
            "+",
            "-",
        ] {
            let listed = SHORTCUTS
                .iter()
                .any(|(k, _)| k.split(", ").flat_map(|k| k.split('/')).any(|k| k == key));
            assert!(listed, "{key}");
        }
    }

    #[test]
    fn close_and_escape_return() {
        let f = fixture();
        for esc in [false, true] {
            let mut h = harness(on(&f, Sheet::Emulator));
            if esc {
                h.key_press(egui::Key::Escape);
            } else {
                h.get_by_label("Close").click();
            }
            h.run();
            assert_eq!(h.state().sheet, None);
        }
    }

    #[test]
    fn the_settings_fit_the_smallest_window() {
        let f = fixture();
        for sheet in SHEETS {
            let mut h = harness_sized(on(&f, sheet), 0.25, egui::vec2(640.0, 420.0));
            let window = h.ctx.content_rect();
            for page in SHEETS {
                let row = nav(&h, page);
                assert!(
                    window.contains_rect(row.rect()),
                    "{page:?} {:?}",
                    row.rect()
                );
            }
            assert!(window.contains_rect(h.get_by_label("Close").rect()));
            // every control comes into view as the keyboard reaches it
            for _ in 0..24 {
                h.key_press(egui::Key::Tab);
                h.run_steps(12);
                let Some(node) = h.root().children_recursive().find(|n| n.is_focused()) else {
                    continue;
                };
                let at = node.rect();
                let label = node.accesskit_node().label();
                assert!(window.contains_rect(at), "{sheet:?} {label:?} {at:?}");
            }
        }
    }

    #[test]
    fn the_settings_keep_focus_when_the_window_changes() {
        let f = fixture();
        let mut h = harness_sized(on(&f, Sheet::Appearance), 0.25, egui::vec2(1280.0, 800.0));
        for label in ["Teal", "Dark", "Settings page: Console"] {
            h.get_by_label(label).focus();
            h.run();
            for size in [(640.0, 420.0), (900.0, 700.0), (1280.0, 800.0)] {
                h.set_size(size.into());
                h.run_steps(4);
                assert!(h.get_by_label(label).is_focused(), "{label} {size:?}");
            }
        }
    }

    #[test]
    fn the_menu_lists_the_pages_in_the_settings_order() {
        let f = fixture();
        let h = harness(on(&f, Sheet::Keys));
        let tops: Vec<f32> = SHEETS.map(|s| nav(&h, s).rect().top()).to_vec();
        assert!(tops.is_sorted());
        assert_eq!(SHEETS[0], Sheet::Appearance);
    }

    /// Every page in both themes and sizes, and Appearance for every seed in light, as PNGs into
    /// `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_settings() {
        let f = fixture();
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let save = |h: &mut H, name: String| {
            h.render().unwrap().save(dir.join(name)).unwrap();
        };
        for (look, theme, seed, size) in looks() {
            for sheet in SHEETS {
                let mut h = gpu_sized(on(&f, sheet), theme, seed, size);
                save(&mut h, format!("settings-{look}{sheet:?}.png"));
            }
        }
        for (seed, (name, _)) in SEEDS.into_iter().enumerate() {
            let size = egui::vec2(1280.0, 800.0);
            let mut h = gpu_sized(on(&f, Sheet::Appearance), egui::Theme::Light, seed, size);
            save(&mut h, format!("appearance-light-{name}.png"));
        }
    }

    #[test]
    fn the_back_buttons_ring_and_the_rows_lie_inside_the_list() {
        let f = fixture();
        for size in [egui::vec2(640.0, 420.0), egui::vec2(1280.0, 800.0)] {
            let h = harness_sized(on(&f, Sheet::Appearance), 0.25, size);
            let t = crate::look::tokens(crate::look::DEFAULT_SEED, h.ctx.theme());
            let close = h.get_by_label("Close").rect();
            let card = crate::ui::tests::painted_rects(&h.output().shapes)
                .into_iter()
                .filter(|(r, c)| *c == t.roles.surface_container_low && r.contains(close.center()))
                .map(|(r, _)| r)
                .next_back()
                .unwrap();
            let ring = close.expand(t.size.focus_gap + t.size.focus_ring);
            assert!(card.contains_rect(ring), "{size:?} {ring:?} {card:?}");
            for page in SHEETS {
                let row = nav(&h, page).rect();
                assert!(
                    card.shrink(4.0).contains_rect(row),
                    "{size:?} {row:?} {card:?}"
                );
            }
        }
    }
}
