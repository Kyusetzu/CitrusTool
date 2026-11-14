//! The top bar: the CitrusTool menu behind the logo, the search, the folder path with "…" to pick
//! another, and the state of the keys.

use eframe::egui::{self, RichText, Ui};

use super::{LOGO_SIZE, palette};
use crate::state::{GuiState, Hit, KeyStatus, SHEETS, Sheet, search_hits};
use crate::theme::Palette;

/// The width of the "…" button.
const OPEN_WIDTH: f32 = 28.0;
/// The width of the key status icon.
const KEY_WIDTH: f32 = 28.0;
/// The width of the search field.
const SEARCH_WIDTH: f32 = 320.0;

/// The search field's id (Ctrl K focuses it).
pub(super) fn search_id() -> egui::Id {
    egui::Id::unique("top_bar_search")
}

/// The words beside the key status icon; none before there is a key file.
fn key_label(state: &GuiState) -> Option<&'static str> {
    match state.key_status() {
        KeyStatus::Ready(_) => Some("Keys ready"),
        KeyStatus::Broken => Some("Keys need attention"),
        KeyStatus::Missing => None,
    }
}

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
        search(ui, state);
        // left to right, so Tab goes search, path, "…", key status; the path takes what is left
        let spacing = ui.spacing().item_spacing.x;
        let key_width = key_label(state).map_or(0.0, |text| key_pill_width(ui, text) + spacing);
        let reserve = OPEN_WIDTH + spacing + key_width;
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
    let label = key_label(state).unwrap_or_default();
    let size = egui::vec2(key_pill_width(ui, label), 28.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let icon = egui::Rect::from_min_size(rect.min, egui::vec2(KEY_WIDTH, rect.height()));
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
    let c = icon.center();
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
    // painted beside the icon; the pill stays one accessible button with its own name
    ui.painter().text(
        egui::pos2(icon.right() + 2.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::TextStyle::Small.resolve(ui.style()),
        colour,
    );
    if response.clicked() {
        state.sheet = Some(Sheet::Keys);
    }
}

/// The key status pill's width: the icon and its words.
fn key_pill_width(ui: &Ui, label: &str) -> f32 {
    let text = ui.painter().layout_no_wrap(
        label.to_string(),
        egui::TextStyle::Small.resolve(ui.style()),
        egui::Color32::WHITE,
    );
    KEY_WIDTH + 2.0 + text.size().x + 6.0
}

/// The search field with its result list under it.
fn search(ui: &mut Ui, state: &mut GuiState) {
    let field = ui.add(
        egui::TextEdit::singleline(&mut state.search.text)
            .id(search_id())
            .hint_text("Search (Ctrl K)")
            .desired_width(SEARCH_WIDTH),
    );
    field.widget_info(|| {
        egui::WidgetInfo::labeled(egui::accesskit::Role::TextInput, true, "Search")
    });
    let pressed = |key| ui.input(|i| i.key_pressed(key));
    if field.gained_focus() || field.changed() {
        state.search.open = true;
    }
    if field.changed() {
        state.search.cursor = 0;
    }
    if field.has_focus() && state.search.open {
        let last = search_hits(state, &state.search.text)
            .len()
            .saturating_sub(1);
        if pressed(egui::Key::ArrowDown) {
            state.search.cursor = (state.search.cursor + 1).min(last);
        }
        if pressed(egui::Key::ArrowUp) {
            state.search.cursor = state.search.cursor.saturating_sub(1);
        }
    }
    // Esc closes it wherever the focus is
    if (state.search.open || field.has_focus()) && pressed(egui::Key::Escape) {
        state.search = Default::default();
        field.surrender_focus();
        return;
    }
    // Tab away closes it; a press on a result also takes the focus, so only Tab counts here
    let enter = field.lost_focus() && pressed(egui::Key::Enter);
    if field.lost_focus() && pressed(egui::Key::Tab) {
        state.search.open = false;
    }
    if !state.search.open {
        return;
    }
    let hits = search_hits(state, &state.search.text);
    let cursor = state.search.cursor.min(hits.len().saturating_sub(1));
    let mut chosen = None;
    if enter {
        chosen = hits.get(cursor).copied();
    }
    let mut list_rect = None;
    let mut hit_ids = Vec::new();
    if !hits.is_empty() {
        let p = palette(ui);
        let area = egui::Area::new(egui::Id::unique("top_bar_search_hits"))
            .order(egui::Order::Foreground)
            .fixed_pos(field.rect.left_bottom() + egui::vec2(0.0, 4.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width(SEARCH_WIDTH - 16.0);
                    for (at, hit) in hits.iter().enumerate() {
                        let (name, note) = match *hit {
                            Hit::Entry(i) => {
                                let (name, detail) =
                                    super::list::row_texts(&state.listing.entries[i]);
                                (name, detail.unwrap_or_default())
                            }
                            Hit::Action(a) => (a.label().to_string(), "Action".to_string()),
                        };
                        let row = egui::Button::selectable(at == cursor, name)
                            .right_text(RichText::new(note).color(p.on_surface_variant))
                            .truncate();
                        let row = ui.add_sized([ui.available_width(), 28.0], row);
                        hit_ids.push(row.id);
                        if row.clicked() {
                            chosen = Some(*hit);
                        }
                    }
                });
            });
        list_rect = Some(area.response.rect);
    }
    // a click outside the field and the list closes it
    let outside = ui.input(|i| {
        i.pointer.primary_pressed()
            && i.pointer.interact_pos().is_some_and(|at| {
                !field.rect.contains(at) && !list_rect.is_some_and(|r| r.contains(at))
            })
    });
    // another widget holding the keyboard focus (not the field, not a hit) closes it too
    let elsewhere = ui
        .memory(|m| m.focused())
        .is_some_and(|id| id != search_id() && !hit_ids.contains(&id));
    if outside || elsewhere {
        state.search.open = false;
    }
    state.search.cursor = cursor;
    if let Some(hit) = chosen {
        state.choose_hit(hit);
    }
}
