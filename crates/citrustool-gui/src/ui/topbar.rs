//! The top bar: the CitrusTool menu behind the logo, the folder path with "…" to pick another,
//! and the state of the keys.

use eframe::egui::{self, RichText, Ui};

use super::{LOGO_SIZE, palette};
use crate::state::{GuiState, KeyStatus, SHEETS, Sheet};
use crate::theme::Palette;

/// The width of the "…" button.
const OPEN_WIDTH: f32 = 28.0;
/// The width of the key status.
const KEY_WIDTH: f32 = 28.0;

/// The CitrusTool menu's accessible name.
pub const MENU_NAME: &str = "CitrusTool menu";

/// The logo with its menu, the path, "…" and the key status.
pub(super) fn top_bar(ui: &mut Ui, state: &mut GuiState) {
    let p = palette(ui);
    let theme = if ui.visuals().dark_mode {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    };
    let logo = crate::icon::logo_texture(ui.ctx(), theme);
    ui.horizontal(|ui| {
        let image = egui::Image::from_texture(egui::load::SizedTexture::new(
            logo.id(),
            egui::vec2(LOGO_SIZE, LOGO_SIZE),
        ));
        let button = ui
            .add(egui::Button::image(image).frame(false))
            .on_hover_text("CitrusTool menu (S)");
        button.widget_info(|| {
            egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, MENU_NAME)
        });
        if button.clicked() {
            state.menu_open = !state.menu_open;
        }
        menu(&button, &p, state);
        // left to right, so Tab goes path, "…", key status; the path takes what is left
        let key_shown = state.key_status() != KeyStatus::Missing;
        let spacing = ui.spacing().item_spacing.x;
        let reserve = OPEN_WIDTH + spacing + if key_shown { KEY_WIDTH + spacing } else { 0.0 };
        let field = ui.add(
            egui::TextEdit::singleline(&mut state.path_input)
                .desired_width((ui.available_width() - reserve).max(80.0)),
        );
        field.widget_info(|| {
            egui::WidgetInfo::labeled(egui::accesskit::Role::TextInput, true, "Folder path")
        });
        if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            state.open_typed();
        } else if !field.has_focus() {
            state.path_input = state.listing.dir.display().to_string();
        }
        let open = ui
            .add(egui::Button::new("…").min_size(egui::vec2(OPEN_WIDTH, 0.0)))
            .on_hover_text("Open folder");
        open.widget_info(|| {
            egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, "Open folder")
        });
        if open.clicked()
            && let Some(dir) = rfd::FileDialog::new()
                .set_directory(&state.listing.dir)
                .pick_folder()
        {
            state.open(dir);
        }
        key_status(ui, &p, state);
    });
}

/// The menu below the logo: one entry per settings sheet, each with its current value.
fn menu(button: &egui::Response, p: &Palette, state: &mut GuiState) {
    let mut open = state.menu_open;
    let mut chosen = None;
    egui::Popup::menu(button)
        .open_bool(&mut open)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_min_width(260.0);
            for sheet in SHEETS {
                if sheet == Sheet::Shortcuts {
                    ui.separator();
                }
                let value = match sheet {
                    Sheet::Keys => match state.key_status() {
                        KeyStatus::Ready(n) => format!("{n} keys"),
                        KeyStatus::Missing => "Not set up".into(),
                        KeyStatus::Broken => "Needs attention".into(),
                    },
                    Sheet::Console => state
                        .settings
                        .console
                        .clone()
                        .unwrap_or_else(|| "Not set".into()),
                    Sheet::Emulator => match state.azahar() {
                        Some(_) => "AzaharPlus".into(),
                        None => "Not found".into(),
                    },
                    Sheet::Appearance => match state.theme {
                        egui::ThemePreference::System => "System".into(),
                        egui::ThemePreference::Light => "Light".into(),
                        egui::ThemePreference::Dark => "Dark".into(),
                    },
                    Sheet::Shortcuts => "?".into(),
                    Sheet::About => String::new(),
                };
                let entry = egui::Button::new(sheet.title())
                    .right_text(RichText::new(value).color(p.on_surface_variant))
                    .frame(false);
                if ui.add_sized([ui.available_width(), 28.0], entry).clicked() {
                    chosen = Some(sheet);
                }
            }
        });
    if let Some(sheet) = chosen {
        state.sheet = Some(sheet);
        open = false;
    }
    state.menu_open = open;
}

/// The key status: a check when the keys are ready, an alert when the key file needs attention,
/// nothing before there is one (the editor asks for the keys then).
fn key_status(ui: &mut Ui, p: &Palette, state: &mut GuiState) {
    let (alert, colour, name) = match state.key_status() {
        KeyStatus::Ready(n) => (false, p.on_surface_variant, format!("Keys ready: {n} keys")),
        KeyStatus::Broken => (true, p.warn, "Keys need attention".to_string()),
        KeyStatus::Missing => return,
    };
    let size = egui::vec2(KEY_WIDTH, 28.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let response = response.on_hover_text(&name);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, &name));
    if response.hovered() {
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(8),
            colour.gamma_multiply(0.08),
        );
    }
    let stroke = egui::Stroke::new(2.0, colour);
    let c = rect.center();
    let at = |x: f32, y: f32| c + egui::vec2(x, y);
    let painter = ui.painter();
    if alert {
        // a triangle with an exclamation mark
        painter.add(egui::Shape::closed_line(
            vec![at(0.0, -8.0), at(8.5, 7.0), at(-8.5, 7.0)],
            stroke,
        ));
        painter.line_segment([at(0.0, -3.0), at(0.0, 2.0)], stroke);
        painter.circle_filled(at(0.0, 4.6), 1.1, colour);
    } else {
        // a check mark in a circle
        painter.circle_stroke(c, 8.5, egui::Stroke::new(1.5, colour));
        painter.add(egui::Shape::line(
            vec![at(-4.0, 0.2), at(-1.2, 3.0), at(4.2, -2.8)],
            stroke,
        ));
    }
    if response.clicked() {
        state.sheet = Some(Sheet::Keys);
    }
}
