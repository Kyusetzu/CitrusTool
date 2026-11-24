//! The top bar: the CitrusTool menu behind the logo, the search, the state of the keys, the
//! theme and the settings.

use eframe::egui::{self, Ui};

use super::LOGO_SIZE;
use crate::icons::Icon;
use crate::look::Tokens;
use crate::state::{GuiState, Hit, KeyStatus, SHEETS, Sheet, search_hits};
use crate::widgets;

/// The widest the search pill gets.
const SEARCH_WIDTH: f32 = 520.0;
/// The search pill's width below which the program's name makes room for it.
const NAME_FROM: f32 = 280.0;
/// The logo button: a disc this wide.
const MENU_SIZE: f32 = 48.0;
/// The room between two parts of the bar.
const GAP: f32 = 8.0;

/// The search field's id (Ctrl K focuses it).
pub(super) fn search_id() -> egui::Id {
    egui::Id::unique("top_bar_search")
}

/// The CitrusTool menu's accessible name.
pub const MENU_NAME: &str = "CitrusTool menu";

/// Where the bar keeps whether the menu was opened by the settings button (it then hangs from
/// that button), not by the logo.
fn at_settings_id() -> egui::Id {
    egui::Id::unique("menu-at-settings")
}

/// Opens the menu by its key, always at the logo.
pub(super) fn open_menu(ui: &Ui, state: &mut GuiState) {
    ui.data_mut(|d| d.insert_temp(at_settings_id(), false));
    state.menu_open = true;
}

/// The logo with its menu, the program's name, the search, the key status, the theme and the
/// settings.
pub(super) fn top_bar(ui: &mut Ui, state: &mut GuiState) {
    let t = crate::look::of(ui);
    let at_settings = state.menu_open
        && ui
            .data(|d| d.get_temp::<bool>(at_settings_id()))
            .unwrap_or(false);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        ui.set_min_height(MENU_SIZE);
        let logo = logo_button(ui, &t);
        if logo.clicked() {
            ui.data_mut(|d| d.insert_temp(at_settings_id(), false));
            state.menu_open = !state.menu_open;
        }
        if !at_settings {
            menu(&logo, &t, state);
        }
        // the parts at the right take their room first, the search what is left
        let keys = key_chip(&t, state);
        let keys_width = keys.as_ref().map_or(0.0, |(_, chip)| chip.width(ui) + GAP);
        let right = keys_width + 2.0 * t.size.button + GAP;
        let name = ui.painter().layout_no_wrap(
            "CitrusTool".to_string(),
            t.type_scale.title_large.font(),
            t.roles.on_surface,
        );
        let room = ui.available_width() - right - 2.0 * GAP;
        let named = room - name.size().x - 3.0 * GAP;
        let room = if named >= NAME_FROM {
            ui.add(egui::Label::new(name).selectable(false));
            ui.add_space(2.0 * GAP);
            named
        } else {
            room
        };
        search(ui, &t, state, room.clamp(100.0, SEARCH_WIDTH));
        ui.add_space((ui.available_width() - right - GAP).max(0.0));
        if let Some((says, chip)) = keys
            && ui.add(chip).on_hover_text(says).clicked()
        {
            state.sheet = Some(Sheet::Keys);
        }
        theme_button(ui, &t, state);
        let settings = ui
            .add(widgets::icon_button(&t, Icon::Settings, "Settings"))
            .on_hover_text("Settings (S)");
        if settings.clicked() {
            ui.data_mut(|d| d.insert_temp(at_settings_id(), true));
            state.menu_open = !state.menu_open;
        }
        if at_settings {
            menu(&settings, &t, state);
        }
    });
}

/// The logo on a disc of the primary container: the menu's button.
fn logo_button(ui: &mut Ui, t: &Tokens) -> egui::Response {
    let r = &t.roles;
    let logo = crate::icon::logo_texture(ui.ctx(), t.theme);
    let (rect, response) =
        ui.allocate_exact_size(egui::Vec2::splat(MENU_SIZE), egui::Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, MENU_NAME));
    let painter = ui.painter();
    let round = egui::CornerRadius::same(t.radius.full);
    painter.rect_filled(rect, round, r.primary_container);
    super::paint_state_layer(ui, &response, r.on_primary_container, round);
    egui::Image::from_texture(egui::load::SizedTexture::new(
        logo.id(),
        egui::Vec2::splat(LOGO_SIZE),
    ))
    .paint_at(
        ui,
        egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(LOGO_SIZE)),
    );
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(t.size.focus_gap),
            round,
            egui::Stroke::new(t.size.focus_ring, r.primary),
            egui::StrokeKind::Outside,
        );
    }
    response.on_hover_text("CitrusTool menu (S)")
}

/// Switches between light and dark, as Appearance does.
fn theme_button(ui: &mut Ui, t: &Tokens, state: &mut GuiState) {
    use egui::ThemePreference::{Dark, Light};
    let (other, icon, hint) = match t.theme {
        egui::Theme::Light => (Dark, Icon::DarkMode, "Switch to the dark theme"),
        egui::Theme::Dark => (Light, Icon::LightMode, "Switch to the light theme"),
    };
    if ui
        .add(widgets::icon_button(t, icon, "Switch theme"))
        .on_hover_text(hint)
        .clicked()
    {
        state.set_theme(other);
        ui.ctx().set_theme(other);
    }
}

/// The symbol of a settings sheet in the menu.
fn sheet_icon(sheet: Sheet) -> Icon {
    match sheet {
        Sheet::Keys => Icon::Key,
        Sheet::Console => Icon::Wifi,
        Sheet::Emulator => Icon::SportsEsports,
        Sheet::Appearance => Icon::Palette,
        Sheet::Shortcuts => Icon::Keyboard,
        Sheet::About => Icon::Info,
    }
}

/// The menu below its button: one entry per settings sheet, each with its current value.
fn menu(button: &egui::Response, t: &Tokens, state: &mut GuiState) {
    let mut open = state.menu_open;
    let mut chosen = None;
    egui::Popup::menu(button)
        .open_bool(&mut open)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_width(300.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            for sheet in SHEETS {
                if sheet == Sheet::Shortcuts {
                    super::rule(ui);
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
                let name = format!("{} {value}", sheet.title());
                let entry = widgets::list_row(t, sheet.title())
                    .icon(sheet_icon(sheet))
                    .trailing(&value)
                    .name(name.trim());
                if ui.add(entry).clicked() {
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

/// The key status as a chip with what it says in full: on the tertiary container when the keys
/// are ready, on the error container with a warning sign when the key file needs attention,
/// nothing before there is one (the editor asks for the keys then).
fn key_chip<'t>(t: &'t Tokens, state: &GuiState) -> Option<(String, widgets::Button<'t>)> {
    let r = &t.roles;
    let (label, says, icon, container, content) = match state.key_status() {
        KeyStatus::Ready(n) => (
            "Keys ready",
            format!("Keys ready: {n} keys"),
            Icon::Key,
            r.tertiary_container,
            r.on_tertiary_container,
        ),
        KeyStatus::Broken => (
            "Keys need attention",
            "Keys need attention".to_string(),
            Icon::Warning,
            r.error_container,
            r.on_error_container,
        ),
        KeyStatus::Missing => return None,
    };
    let chip = widgets::chip(t, label)
        .icon(icon)
        .on_container(container, content)
        .name(&says);
    Some((says, chip))
}

/// The search pill, `width` wide, with its result list under it.
fn search(ui: &mut Ui, t: &Tokens, state: &mut GuiState, width: f32) {
    let pill = ui.allocate_ui(egui::vec2(width, t.size.search), |ui| {
        widgets::named_search_pill(
            ui,
            t,
            &mut state.search.text,
            "Search titles, files and actions",
            Some("Ctrl K"),
            Some(search_id()),
            "Search",
        )
    });
    let (field, pill) = (pill.inner.inner, pill.inner.response.rect);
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
    // Esc with the field focused (an open search was closed by `input` already)
    if field.has_focus() && pressed(egui::Key::Escape) {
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
        chosen = hits.get(cursor).cloned();
    }
    let mut list_rect = None;
    let mut hit_ids = Vec::new();
    if !hits.is_empty() {
        let area = egui::Area::new(egui::Id::unique("top_bar_search_hits"))
            .order(egui::Order::Foreground)
            .fixed_pos(pill.left_bottom() + egui::vec2(0.0, 4.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width((pill.width() - 16.0).max(260.0));
                    for (at, hit) in hits.iter().enumerate() {
                        let (name, note) = match hit {
                            Hit::Entry(i) => {
                                let i = *i;
                                let (name, detail) =
                                    super::list::library_texts(&state.listing.entries[i]);
                                (name, detail.unwrap_or_default())
                            }
                            Hit::Action(a) => (a.label().to_string(), "Action".to_string()),
                            Hit::File(path) => (
                                path.rsplit('/').next().unwrap_or(path).to_string(),
                                "File".to_string(),
                            ),
                        };
                        let row = ui.add(
                            widgets::list_row(t, &name)
                                .selected(at == cursor)
                                .trailing(&note)
                                .name(&format!("Search result: {name}")),
                        );
                        hit_ids.push(row.id);
                        if row.clicked() {
                            chosen = Some(hit.clone());
                        }
                    }
                });
            });
        list_rect = Some(area.response.rect);
    }
    // a click outside the field and the list closes it
    let outside = ui.input(|i| {
        i.pointer.primary_pressed()
            && i.pointer
                .interact_pos()
                .is_some_and(|at| !pill.contains(at) && !list_rect.is_some_and(|r| r.contains(at)))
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

#[cfg(test)]
mod tests {
    use super::super::tests::{Fixture, fixture, harness_sized, painted_rects, roles_in, state_at};
    use crate::state::{GuiState, Sheet};
    use eframe::egui;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    const THEMES: [egui::Theme; 2] = [egui::Theme::Light, egui::Theme::Dark];

    fn at(f: &Fixture, theme: egui::Theme, width: f32) -> Harness<'static, GuiState> {
        let mut state = state_at(f, "game.cia");
        state.theme = theme.into();
        let mut h = harness_sized(state, 0.25, egui::vec2(width, 800.0));
        h.ctx.set_theme(theme);
        h.run();
        h
    }

    /// Whether a rectangle filled with `fill` lies on `rect`.
    fn filled(h: &Harness<'_, GuiState>, rect: egui::Rect, fill: egui::Color32) -> bool {
        painted_rects(&h.output().shapes)
            .iter()
            .any(|(r, f)| *f == fill && (r.center() - rect.center()).length() < 1.0)
    }

    #[test]
    fn topbar_parts_in_order() {
        let f = fixture();
        for theme in THEMES {
            let h = at(&f, theme, 1280.0);
            let r = roles_in(&h.ctx, theme);
            let parts = [
                h.get_by_label(super::MENU_NAME).rect(),
                h.get_by_label("CitrusTool").rect(),
                h.get_by_label("Search").rect(),
                h.get_by_label("Ctrl K").rect(),
                h.get_by_label_contains("Keys ready:").rect(),
                h.get_by_label("Switch theme").rect(),
                h.get_by_label("Settings").rect(),
            ];
            for pair in parts.windows(2) {
                assert!(pair[0].right() <= pair[1].left(), "{theme:?} {parts:?}");
                let off = (pair[0].center().y - pair[1].center().y).abs();
                assert!(off < 2.0, "{theme:?} {parts:?}");
            }
            assert!(filled(&h, parts[0], r.primary_container), "{theme:?} logo");
            assert!(filled(&h, parts[4], r.tertiary_container), "{theme:?} keys");
        }
    }

    /// `at` with a key file that cannot be read.
    fn broken(f: &Fixture, width: f32) -> Harness<'static, GuiState> {
        let keys = f.dir.path().join("broken-keys.txt");
        std::fs::write(&keys, "garbage\n").unwrap();
        let mut state = state_at(f, "game.cia");
        state.keys = Some(keys);
        state.reread_keys();
        harness_sized(state, 0.25, egui::vec2(width, 800.0))
    }

    #[test]
    fn the_bar_fits_the_smallest_window() {
        let f = fixture();
        for (h, keys) in [
            (at(&f, egui::Theme::Dark, 640.0), "Keys ready:"),
            (broken(&f, 640.0), "Keys need attention"),
        ] {
            let parts = [
                h.get_by_label(super::MENU_NAME).rect(),
                h.get_by_label("Search").rect(),
                h.get_by_label_contains(keys).rect(),
                h.get_by_label("Switch theme").rect(),
                h.get_by_label("Settings").rect(),
            ];
            for pair in parts.windows(2) {
                assert!(pair[0].right() <= pair[1].left(), "{keys} {parts:?}");
            }
            assert!(parts[1].width() >= 80.0, "{keys} {parts:?}");
            assert!(parts[4].right() <= 640.0, "{keys} {parts:?}");
        }
    }

    #[test]
    fn the_key_chip_says_the_whole_on_hover() {
        let f = fixture();
        for (mut h, text) in [
            (at(&f, egui::Theme::Light, 1280.0), "Keys ready: "),
            (broken(&f, 1280.0), "Keys need attention"),
        ] {
            let tips = |h: &Harness<'_, GuiState>| {
                h.query_all_by_role(egui::accesskit::Role::Label)
                    .filter(|n| {
                        use egui_kittest::kittest::NodeT;
                        let node = n.accesskit_node();
                        node.value()
                            .or(node.label())
                            .is_some_and(|l| l.starts_with(text))
                    })
                    .count()
            };
            assert_eq!(tips(&h), 0);
            let chip = h.get_by_label_contains(text).rect().center();
            h.hover_at(chip);
            h.run_steps(8);
            assert_eq!(tips(&h), 1, "{text}");
        }
    }

    #[test]
    fn the_theme_button_shows_the_theme_it_goes_to() {
        use crate::icons::Icon;
        let f = fixture();
        for (theme, icon) in [
            (egui::Theme::Light, Icon::DarkMode),
            (egui::Theme::Dark, Icon::LightMode),
        ] {
            let h = at(&f, theme, 1280.0);
            let texts = super::super::tests::painted_texts(&h.output().shapes);
            assert!(texts.contains(&icon.code_point().to_string()), "{theme:?}");
        }
    }

    #[test]
    fn the_theme_button_switches_and_settings_opens_the_menu() {
        let f = fixture();
        for theme in THEMES {
            let mut h = at(&f, theme, 1280.0);
            h.get_by_label("Switch theme").click();
            h.run();
            assert_ne!(h.ctx.theme(), theme);
            assert_eq!(h.state().theme, h.ctx.theme().into());
            // open, close and open again: the toggle and the popup's own closing agree
            for open in [true, false, true] {
                h.get_by_label("Settings").click();
                h.run();
                assert_eq!(h.state().menu_open, open);
            }
            let entry = h.get_by_label_contains("Keys and seeds");
            assert!(entry.rect().left() > 640.0, "at the settings button");
            entry.click();
            h.run();
            assert_eq!(h.state().sheet, Some(Sheet::Keys));
            // S opens it at the logo, whichever button opened it last
            h.key_press(egui::Key::Escape);
            h.run();
            h.key_press(egui::Key::S);
            h.run();
            let entry = h.get_by_label_contains("Keys and seeds").rect();
            assert!(entry.right() < 640.0, "{entry:?}");
        }
    }
}
