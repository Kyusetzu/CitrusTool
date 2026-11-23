//! Drawing the GUI state in monochrome Material 3 (see [`crate::theme`]), around the two jobs:
//! unpacking a title and building a project back. The folder list sits on the left, the workbench
//! for the selection in the middle ([`workbench`]), Setup for keys in a sheet ([`setup`]), and the
//! running action at the bottom.

mod archive;
mod audio;
mod audio_expert;
mod editor;
mod expert;
mod explain;
mod explorer;
mod filebar;
mod files;
mod hex;
pub use hex::OpenHex;
mod flow;
mod ground;
mod layout;
mod layout_expert;
pub(crate) mod list;
mod menu;
mod model;
mod model_expert;
mod path;
mod report;
mod sidebar;
mod single;
mod text;
mod text_editor;
mod text_editor_tab;
mod text_info_tabs;
mod text_tabs;
mod texture;
mod texture_expert;
mod topbar;

use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke, Ui};

use crate::state::{GuiState, Status};
use crate::theme::{self, Palette};

pub use list::{folder_row_height, row_texts};
pub use report::report_row_height;

/// The widest share of the window the folder list may take.
pub const FOLDER_SHARE: f32 = 0.34;

/// The room the Browse… button and its gap take beside the output field.
const BROWSE_WIDTH: f32 = 105.0;

/// The logo's edge length at the start of the top bar, about a button's height.
const LOGO_SIZE: f32 = 28.0;

/// A fully rounded corner, for buttons and list rows.
const PILL: CornerRadius = CornerRadius::same(255);

/// The palette of the theme `ui` is drawn in.
fn palette(ui: &Ui) -> Palette {
    theme::palette(if ui.visuals().dark_mode {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    })
}

/// The one primary action of a view: filled with the strongest neutral.
fn filled(p: &Palette, text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).color(p.on_primary))
        .fill(p.primary)
        .stroke(Stroke::NONE)
        .corner_radius(PILL)
}

/// The Material state layer over a filled control: its content colour at 8 % while hovered and
/// 12 % while pressed, so a fill that never changes still answers the pointer.
pub fn state_layer(content: Color32, hovered: bool, pressed: bool) -> Option<Color32> {
    let opacity = match (hovered, pressed) {
        (_, true) => 0.12,
        (true, false) => 0.08,
        (false, false) => return None,
    };
    Some(content.gamma_multiply(opacity))
}

/// Paints the state layer of a filled control drawn as `response`.
fn paint_state_layer(
    ui: &Ui,
    response: &egui::Response,
    content: Color32,
    corner: impl Into<CornerRadius>,
) {
    let pressed = response.is_pointer_button_down_on();
    if let Some(layer) = state_layer(content, response.hovered(), pressed) {
        ui.painter().rect_filled(response.rect, corner, layer);
    }
}

/// A "Not yet" chip: a feature that is planned but not built, in an outlined pill with words
/// (never colour alone). A long text wraps inside the pill.
fn not_yet(ui: &mut Ui, p: &Palette, text: &str) -> egui::Response {
    egui::Frame::new()
        .stroke(Stroke::new(1.0, p.outline_variant))
        .corner_radius(CornerRadius::same(255))
        .inner_margin(egui::Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(text).small().color(p.on_surface_variant)).wrap())
        })
        .inner
}

/// A secondary action next to content: an outlined pill.
fn outlined(p: &Palette, text: &str) -> egui::Button<'static> {
    egui::Button::new(text.to_string())
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::new(1.0, p.outline))
        .corner_radius(PILL)
}

/// A text input whose text selection uses the input selection colours (`theme::input_selection`):
/// the style's selection is the selected-row tone, which barely shows on a light well.
pub(crate) struct Input<'t>(egui::TextEdit<'t>);

/// Wraps `edit` so its selection reads on the well.
pub(crate) fn text_input(edit: egui::TextEdit<'_>) -> Input<'_> {
    Input(edit)
}

impl Input<'_> {
    /// Shows the input, like `TextEdit::show`.
    pub(crate) fn show(self, ui: &mut Ui) -> egui::text_edit::TextEditOutput {
        // set and restored on the same `ui`, so ids and layout stay as without the wrapper
        let theme = if ui.visuals().dark_mode {
            egui::Theme::Dark
        } else {
            egui::Theme::Light
        };
        let saved = ui.visuals().selection;
        ui.visuals_mut().selection = theme::input_selection(theme);
        let output = self.0.show(ui);
        ui.visuals_mut().selection = saved;
        output
    }
}

impl egui::Widget for Input<'_> {
    fn ui(self, ui: &mut Ui) -> egui::Response {
        self.show(ui).response.response
    }
}

/// The last part of `path`, for headings (the whole path is shown below them).
fn file_name(path: &std::path::Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// A segmented button of `choices`: joined outlined segments with pill ends. The selected one
/// shows by tone, outline and weight, never by the ink fill (that stays the primary action's).
/// The choice clicked this frame, if it is a new one.
fn segmented<T: Copy + PartialEq>(
    ui: &mut Ui,
    p: &Palette,
    choices: &[(T, &str)],
    current: Option<T>,
) -> Option<T> {
    let mut chosen = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let last = choices.len().saturating_sub(1);
        for (i, (value, label)) in choices.iter().enumerate() {
            let end = |cond: bool| if cond { 255 } else { 0 };
            let corner = CornerRadius {
                nw: end(i == 0),
                sw: end(i == 0),
                ne: end(i == last),
                se: end(i == last),
            };
            let selected = current == Some(*value);
            let mut text = RichText::new(*label).color(p.on_surface);
            if selected {
                text = text.family(egui::FontFamily::Name(theme::MEDIUM.into()));
            }
            let button = egui::Button::selectable(selected, text)
                .fill(if selected {
                    p.container_highest
                } else {
                    Color32::TRANSPARENT
                })
                .stroke(Stroke::new(
                    1.0,
                    if selected { p.on_surface } else { p.outline },
                ))
                .corner_radius(corner);
            if ui.add(button).clicked() && !selected {
                chosen = Some(*value);
            }
        }
    });
    chosen
}

/// Draws `state` into `ui` and applies what the user clicked, typed or dropped.
pub fn draw(ui: &mut Ui, state: &mut GuiState) {
    ground::paint_ground(ui.ctx());
    input(ui, state);
    state.sync_form();
    state.sync_open();
    let shown = state.open.as_ref().and_then(|o| {
        let path = o.path.as_deref()?;
        // the tool a sub-tab shows (a banner's Sound is Audio), else the file's view
        let (view, tool) = single::mode_at(state, &o.project, path);
        Some(tool.unwrap_or(view))
    });
    state.stop_sound_on_leave(shown);
    // what the text pane did, whether the explorer or its rail shows
    if let Some(project) = state.open.as_ref().map(|o| o.project.clone())
        && state.files_here().is_some()
    {
        files::sync_text(ui, state, &project);
        files::sync_writes(ui, state, &project);
    }
    state.settle_leaving();
    let theme = ui.ctx().theme();
    let glass = |kind| ground::glass(kind, theme);
    // the file view: the explorer (or its rail) in the library's place, the bar over the middle
    let file_view = state.open.clone();
    // glass frames on the ground in both themes, 20 px to the window and 16 px between panels
    // (each panel takes half of a shared gap)
    let explain = file_view.is_none() && explain::shown(ui, state);
    let top = Margin {
        left: 20,
        right: 20,
        top: 20,
        bottom: 8,
    };
    let bottom = Margin {
        left: 20,
        right: 20,
        top: 8,
        bottom: 20,
    };
    let left = Margin {
        left: 20,
        right: 8,
        top: 8,
        bottom: 8,
    };
    let central = Margin {
        left: 8,
        right: if explain { 8 } else { 20 },
        top: 8,
        bottom: 8,
    };
    egui::Panel::top("top")
        .show_separator_line(false)
        .frame(glass(ground::Glass::Bar).outer_margin(top))
        .show(ui, |ui| {
            top_grain(ui, Margin::symmetric(16, 10), crate::look::Look::BAR_RADIUS);
            topbar::top_bar(ui, state)
        });
    egui::Panel::bottom("bottom")
        .show_separator_line(false)
        .frame(glass(ground::Glass::Bar).outer_margin(bottom))
        .show(ui, |ui| {
            top_grain(ui, Margin::symmetric(16, 10), crate::look::Look::BAR_RADIUS);
            bottom_bar(ui, state)
        });
    let widest = (ui.available_width() * FOLDER_SHARE).max(200.0);
    let side = glass(ground::Glass::Panel).outer_margin(left);
    match &file_view {
        Some(open) if open.folded => {
            egui::Panel::left("rail")
                .show_separator_line(false)
                .resizable(false)
                // the rail itself is 56 px; the panel adds the gaps around its glass
                .exact_size(explorer::RAIL + left.sum().x)
                .frame(side.inner_margin(RAIL_MARGIN))
                .show(ui, |ui| {
                    top_grain(ui, RAIL_MARGIN, crate::look::Look::PANEL_RADIUS);
                    explorer::rail(ui, state)
                });
        }
        Some(_) => {
            egui::Panel::left("explorer")
                .show_separator_line(false)
                .resizable(true)
                .size_range(explorer::WIDTH_RANGE)
                .default_size(explorer::WIDTH)
                .frame(side)
                .show(ui, |ui| {
                    top_grain(ui, Margin::same(8), crate::look::Look::PANEL_RADIUS);
                    explorer::explorer(ui, state)
                });
        }
        None => {
            let folder = egui::Panel::left("folder")
                .show_separator_line(false)
                .resizable(true)
                .size_range(200.0..=widest)
                .default_size(300.0_f32.min(widest))
                .frame(side)
                .show(ui, |ui| {
                    top_grain(ui, Margin::same(8), crate::look::Look::PANEL_RADIUS);
                    sidebar::sidebar(ui, state)
                });
            explain::remember_width(ui, "folder", folder.response.rect.width());
        }
    }
    let explanation = if explain {
        let right = glass(ground::Glass::Panel).outer_margin(Margin {
            left: 8,
            right: 20,
            top: 8,
            bottom: 8,
        });
        let column = egui::Panel::right("explanation")
            .show_separator_line(false)
            .resizable(true)
            .default_size(260.0)
            .size_range(240.0..=360.0)
            .frame(right)
            .show(ui, |ui| {
                top_grain(ui, Margin::same(8), crate::look::Look::PANEL_RADIUS);
                // the frame keeps its width; the content is drawn after the path, so Tab
                // reaches the steps first
                ui.allocate_space(egui::vec2(ui.available_width(), 0.0));
                ui.max_rect()
            });
        explain::remember_width(ui, "explanation", column.response.rect.width());
        Some(column.inner)
    } else {
        None
    };
    let middle = glass(ground::Glass::Panel)
        .outer_margin(central)
        .inner_margin(Margin::symmetric(24, 16));
    egui::CentralPanel::default().frame(middle).show(ui, |ui| {
        top_grain(
            ui,
            Margin::symmetric(24, 16),
            crate::look::Look::PANEL_RADIUS,
        );
        if file_view.is_some() {
            filebar::bar(ui, state);
            ui.add_space(4.0);
            rule(ui);
            ui.add_space(8.0);
            single::view(ui, state);
        } else {
            editor::editor(ui, state)
        }
    });
    if let Some(rect) = explanation {
        let mut content = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("explanation-content")
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        explain::column(&mut content, state);
    }
    menu::sheet(ui, state);
    // egui drops a text field's focus on Esc before `input` sees the key: remember the focus
    let focused = ui.ctx().text_edit_focused();
    ui.ctx()
        .data_mut(|d| d.insert_temp(text_focus_id(), focused));
}

/// The rail's inner margin: a narrow inset, so "changed" fits on its line.
const RAIL_MARGIN: Margin = Margin::symmetric(4, 8);

/// Where `draw` keeps whether a text field had the focus at the end of the last frame.
fn text_focus_id() -> egui::Id {
    egui::Id::unique("text-field-focused-last-frame")
}

/// The grain's rectangle inside a rounded panel: inset so its corners stay within the arcs
/// (an inset of r(1 - 1/sqrt 2) = 0.293 r, plus the 1 px edge).
fn grain_rect(panel: egui::Rect, radius: f32) -> egui::Rect {
    panel.shrink(0.3 * radius + 1.0)
}

/// Grain over the whole of the panel `ui` fills, and in light the glass's inset top line right
/// under its 1 px edge (the frame's rect is the panel's plus that edge).
fn top_grain(ui: &Ui, inner: Margin, radius: f32) {
    let panel = ui.max_rect() + inner;
    ground::grain(ui, grain_rect(panel, radius));
    ground::top_line(ui.painter(), panel.expand(1.0), radius, ui.ctx().theme());
}

/// The frame of a modal sheet: the window glass, opaque, since the modal backdrop is dim, not
/// opaque, and translucent glass would let the panel text behind it ghost through.
pub(super) fn sheet_frame(ui: &Ui) -> Frame {
    let theme = ui.ctx().theme();
    ground::glass(ground::Glass::Window, theme).fill(sheet_fill(theme))
}

/// The opaque fill of a sheet: in light the window glass laid over the panel glass on the ground,
/// in dark the glass on the ground.
fn sheet_fill(theme: egui::Theme) -> Color32 {
    let t = crate::look::Look::of(theme);
    match theme {
        egui::Theme::Dark => t.glass_on_ground,
        egui::Theme::Light => crate::look::over(t.window_glass, t.glass_on_ground),
    }
}

/// Dropped files, the folder list's keys and the action letters (X unpack,
/// B build, I info, V verify, S setup, K key details). Keys only act while Setup is closed and no
/// text field has the focus.
fn input(ui: &mut Ui, state: &mut GuiState) {
    let dropped: Vec<std::path::PathBuf> = ui.ctx().input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_path_buf())
            .filter(|p| !p.as_os_str().is_empty())
            .collect()
    });
    if let Some(path) = dropped.first() {
        state.drop_path(path);
    }
    if std::mem::take(&mut state.popups_stale) {
        egui::Popup::close_all(ui.ctx());
    }
    let blocked = state.sheet.is_some()
        || state.menu_open
        || state.confirm.is_some()
        || state.drop_tail_ask.is_some();
    // Esc answers the undo question with Cancel (the mod question keeps its own buttons)
    if state.sheet.is_none()
        && !state.menu_open
        && state.undo_question().is_some()
        && ui
            .ctx()
            .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        state.cancel_undo();
        return;
    }
    // Ctrl K reaches the search from anywhere, a text field included; it is consumed even when
    // blocked, so no text field in a sheet takes it for "delete to the end"
    let ctrl_k = ui
        .ctx()
        .input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::K));
    if ctrl_k && !blocked {
        ui.ctx()
            .memory_mut(|m| m.request_focus(topbar::search_id()));
    }
    // Esc closes an open search and is spent on that
    if !blocked
        && state.search.open
        && ui
            .ctx()
            .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        state.search = Default::default();
        ui.ctx()
            .memory_mut(|m| m.surrender_focus(topbar::search_id()));
        return;
    }
    // Ctrl B folds the explorer to its rail and back, a text field's focus included (it types
    // nothing there)
    if !blocked
        && state.open.is_some()
        && ui
            .ctx()
            .input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::B))
        && let Some(open) = state.open.as_mut()
    {
        open.folded = !open.folded;
    }
    // Esc closes the expert text view's tag list or find bar before it leaves the view (egui
    // has dropped the focus of a field in them already)
    if !blocked
        && state.open.as_ref().is_some_and(|o| o.expert)
        && ui.ctx().input(|i| i.key_pressed(egui::Key::Escape))
        && state
            .texts
            .iter_mut()
            .any(|t| t.expert && t.view.close_overlay())
    {
        ui.ctx()
            .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        return;
    }
    if blocked || ui.ctx().text_edit_focused() {
        return;
    }
    let pressed = |key| ui.ctx().input(|i| i.key_pressed(key));
    // the file view has no library and no path: Esc goes back to the path (not the Esc that
    // leaves a text field), "?" lists the keys
    if state.open.is_some() {
        let was_typing = ui
            .ctx()
            .data(|d| d.get_temp::<bool>(text_focus_id()))
            .unwrap_or(false);
        // an open popup takes its Esc (egui closes it)
        let popup = ui.ctx().any_popup_open() || egui::Popup::is_any_open(ui.ctx());
        if pressed(egui::Key::Escape) && !was_typing && !popup {
            // one step back: expert to simple, simple out of the view
            if state.open.as_ref().is_some_and(|o| o.expert) {
                single::leave_expert(state);
            } else {
                state.close_files();
            }
        }
        if ui.ctx().input(|i| {
            i.events
                .iter()
                .any(|e| matches!(e, egui::Event::Text(t) if t == "?"))
        }) {
            state.sheet = Some(crate::state::Sheet::Shortcuts);
        }
        return;
    }
    let navigation = [
        egui::Key::ArrowDown,
        egui::Key::ArrowUp,
        egui::Key::PageDown,
        egui::Key::PageUp,
        egui::Key::Home,
        egui::Key::End,
    ];
    if navigation.into_iter().any(pressed) {
        state.reveal_selection = true;
    }
    if pressed(egui::Key::ArrowDown) {
        list::move_shown(&mut state.listing, 1);
    }
    let alt = ui.ctx().input(|i| i.modifiers.alt);
    if pressed(egui::Key::ArrowUp) && !alt {
        list::move_shown(&mut state.listing, -1);
    }
    if pressed(egui::Key::PageDown) {
        list::move_shown(&mut state.listing, 20);
    }
    if pressed(egui::Key::PageUp) {
        list::move_shown(&mut state.listing, -20);
    }
    if pressed(egui::Key::Home) {
        list::home_shown(&mut state.listing);
    }
    if pressed(egui::Key::End) {
        list::end_shown(&mut state.listing);
    }
    let command = ui.ctx().input(|i| i.modifiers.command);
    // Enter on a focused button clicks it; only Enter on the list opens the selection
    let focused = ui.ctx().memory(|m| m.focused()).is_some();
    if pressed(egui::Key::Enter) && !command && !focused {
        let at = state.listing.selected;
        state.activate(at);
    }
    // the letters choose a quick action of the selection (Info and Verify run at once); with
    // Ctrl or Alt they are someone else's shortcut
    let plain = ui
        .ctx()
        .input(|i| !i.modifiers.command && !i.modifiers.ctrl && !i.modifiers.alt);
    if plain {
        let keyed: Vec<(citrustool::front::actions::QuickAction, egui::Key)> = state
            .quick_actions()
            .into_iter()
            .filter_map(|a| egui::Key::from_name(&a.key().to_string()).map(|key| (a, key)))
            .collect();
        if let Some((action, _)) = keyed.into_iter().find(|(_, key)| pressed(*key)) {
            state.choose_action(action);
        }
    }
    if command && pressed(egui::Key::Enter) {
        state.run_primary();
    }
    if plain && pressed(egui::Key::S) {
        state.menu_open = true;
    }
    if ui.ctx().input(|i| {
        i.events
            .iter()
            .any(|e| matches!(e, egui::Event::Text(t) if t == "?"))
    }) {
        state.sheet = Some(crate::state::Sheet::Shortcuts);
    }
    let alt_up = ui
        .ctx()
        .input(|i| i.modifiers.alt && i.key_pressed(egui::Key::ArrowUp));
    if alt_up || pressed(egui::Key::Backspace) {
        state.up();
    }
    if pressed(egui::Key::Escape) {
        if state.action.is_some_and(citrustool::front::path::is_wide) {
            // a wide view lies over the path; Esc goes back to it
            state.back_to_the_path();
        } else {
            state.pane = crate::state::Pane::Job;
        }
    }
    if plain && state.running().is_none() && pressed(egui::Key::K) {
        state.keys_status();
    }
}

/// The running action with Cancel, the last status, or the keys that drive the workbench.
fn bottom_bar(ui: &mut Ui, state: &mut GuiState) {
    let p = palette(ui);
    ui.horizontal(|ui| {
        ui.set_min_height(ui.spacing().interact_size.y);
        if let Some((what, elapsed)) = state.running() {
            ui.spinner();
            let closing = if state.is_closing() {
                " (cancelling to close)"
            } else {
                ""
            };
            let progress = state
                .progress()
                .map(|p| format!(", {p}"))
                .unwrap_or_default();
            ui.label(format!(
                "{what} … {}s{progress}{closing}",
                elapsed.as_secs()
            ));
            if ui.add(outlined(&p, "Cancel")).clicked() {
                state.cancel();
            }
        } else if let Some(status) = &state.status {
            let (text, colour) = match status {
                Status::Info(text) => (text, p.on_surface_variant),
                Status::Error(text) => (text, p.error),
            };
            ui.add(egui::Label::new(RichText::new(text).color(colour)).truncate());
        } else {
            // the same letters the steps show beside their actions
            let mut keys: Vec<String> = state
                .quick_actions()
                .into_iter()
                .map(|action| format!("{} {}", action.key(), action.label()))
                .collect();
            keys.extend(["S menu", "K key details", "? shortcuts"].map(String::from));
            ui.label(RichText::new(keys.join(", ")).color(p.on_surface_variant));
        }
    });
}

/// The box around a chosen part of a picture: a wide contrasting line under the thin one, so
/// it shows on black and on white pictures alike.
pub(crate) fn selection_box(painter: &egui::Painter, p: &Palette, points: Vec<egui::Pos2>) {
    let m = p.mark_colours();
    painter.add(egui::Shape::closed_line(
        points.clone(),
        Stroke::new(4.0, m.selection_under),
    ));
    painter.add(egui::Shape::closed_line(
        points,
        Stroke::new(2.0, m.selection),
    ));
}

/// The stroke of an in-view separator: the glass edge in dark, the lighter rule between rows in
/// light (the edge reads too hard inside the light glass).
fn rule_stroke(visuals: &egui::Visuals) -> Stroke {
    let stroke = visuals.widgets.noninteractive.bg_stroke;
    if visuals.dark_mode {
        stroke
    } else {
        Stroke::new(stroke.width, crate::look::Look::LIGHT.rule)
    }
}

/// A separator inside a view (`ui.separator()` in the rule's stroke). The stroke is set and
/// restored on the same `ui`, so the layout is the separator's own.
pub(super) fn rule(ui: &mut Ui) -> egui::Response {
    let saved = ui.visuals().widgets.noninteractive.bg_stroke;
    ui.visuals_mut().widgets.noninteractive.bg_stroke = rule_stroke(ui.visuals());
    let response = ui.separator();
    ui.visuals_mut().widgets.noninteractive.bg_stroke = saved;
    response
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use citrus_core::output::Cancel;

    use crate::state::Hit;
    use crate::state::Sheet;
    use crate::state::{Form, ResultLine};
    use citrustool::front::guide::Target;
    use citrustool::front::listing::EntryKind;
    use citrustool::front::requests::BuildMode;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    pub(crate) use citrustool::front::testing::{Fixture, fixture};

    #[test]
    fn in_view_separators_use_the_rule() {
        let light = theme::style(egui::Theme::Light).visuals;
        assert_eq!(rule_stroke(&light).color, crate::look::Look::LIGHT.rule);
        let dark = theme::style(egui::Theme::Dark).visuals;
        assert_eq!(rule_stroke(&dark), dark.widgets.noninteractive.bg_stroke);
        // the one separator left is the rule's own
        let call = [".separ", "ator()"].concat();
        let mut bare = Vec::new();
        for path in rust_files("src/ui") {
            let source = std::fs::read_to_string(&path).unwrap();
            for (n, line) in source.lines().enumerate() {
                let code = line.trim_start();
                if !code.starts_with("//") && code.contains(&call) {
                    bare.push(format!("{}:{}", path.display(), n + 1));
                }
            }
        }
        assert_eq!(bare.len(), 1, "bare separators: {bare:?}");
        assert!(bare[0].contains("ui/mod.rs"), "{bare:?}");
    }

    /// Every `.rs` file under `dir` of this crate, recursively.
    fn rust_files(dir: &str) -> Vec<std::path::PathBuf> {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push(path);
                }
            }
        }
        let mut out = Vec::new();
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(dir),
            &mut out,
        );
        out
    }

    #[test]
    fn every_text_input_takes_the_input_selection() {
        // the text edit constructors (single line, multiline, new), with or without `egui::`
        let mut bare = Vec::new();
        for path in rust_files("src") {
            let source = std::fs::read_to_string(&path).unwrap();
            for kind in ["singleline(", "multiline(", "new("] {
                let call = format!("{}::{kind}", "TextEdit");
                for (at, _) in source.match_indices(&call) {
                    let before = source[..at].trim_end_matches("egui::").trim_end();
                    if !before.ends_with("text_input(") {
                        bare.push(format!("{}: {call} at byte {at}", path.display()));
                    }
                }
            }
        }
        assert!(bare.is_empty(), "bare text inputs: {bare:?}");
    }

    #[test]
    fn an_input_shows_its_selection_and_restores_the_style() {
        let ctx = egui::Context::default();
        ctx.set_theme(egui::Theme::Light);
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let before = ui.visuals().selection;
            let mut text = String::from("abc");
            ui.add(text_input(egui::TextEdit::singleline(&mut text)));
            assert_eq!(ui.visuals().selection, before);
        });
        output.textures_delta.clear();
    }

    #[test]
    fn windows_and_sheets_draw_the_window_glass_in_light() {
        use crate::look::{Look, over};
        use egui::Theme::{Dark, Light};
        let fill = |theme| ground::glass(ground::Glass::Window, theme).fill;
        assert_eq!(fill(Light), Look::LIGHT.window_glass);
        assert_eq!(fill(Dark), Look::DARK.glass);
        let sheet = sheet_fill(Light);
        assert_eq!(sheet.a(), 255);
        assert_eq!(
            sheet,
            over(Look::LIGHT.window_glass, Look::LIGHT.glass_on_ground)
        );
        assert_eq!(sheet_fill(Dark), Look::DARK.glass_on_ground);
    }

    pub(crate) fn harness(state: GuiState) -> Harness<'static, GuiState> {
        harness_stepping(state, 0.25)
    }

    /// The harness with `step_dt` seconds per frame (a double-click needs short frames).
    pub(crate) fn harness_stepping(state: GuiState, step_dt: f32) -> Harness<'static, GuiState> {
        harness_sized(state, step_dt, eframe::egui::vec2(1100.0, 700.0))
    }

    /// The harness at `size`.
    pub(crate) fn harness_sized(
        state: GuiState,
        step_dt: f32,
        size: eframe::egui::Vec2,
    ) -> Harness<'static, GuiState> {
        let theme = state.theme;
        let mut harness = Harness::builder()
            .with_size(size)
            .with_step_dt(step_dt)
            .with_context_setup(move |ctx| {
                crate::theme::install_fonts(ctx, false);
                crate::theme::install_style(ctx, theme);
            })
            .build_ui_state(|ui, state: &mut GuiState| draw(ui, state), state);
        // a layout may take a few frames to settle, but must settle: `run` panics when it never does
        harness.run_steps(8);
        harness.run();
        harness
    }

    /// A count of changed files no read of the project gives: the explorer shows it until it
    /// reads the files again.
    pub(crate) const STALE: usize = 999;

    /// Makes the explorer's count of changed files stale.
    pub(crate) fn make_stale(h: &mut Harness<'static, GuiState>) {
        h.state_mut().files.as_mut().unwrap().changed = STALE;
    }

    /// How many files the explorer counts as changed, once a re-read of them settled.
    pub(crate) fn changed_files(h: &mut Harness<'static, GuiState>) -> usize {
        for _ in 0..200 {
            h.run();
            if h.state().running().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        h.state().files.as_ref().map_or(0, |v| v.changed)
    }

    pub(crate) fn state_at(f: &Fixture, name: &str) -> GuiState {
        let mut state = GuiState::new(f.dir.path().into(), Some(f.keys.clone()));
        state.run_now = true;
        // the column takes room the other tests' layouts count on; its own tests open it
        state.settings.explain_steps = false;
        state.listing.selected = state
            .listing
            .entries
            .iter()
            .position(|e| e.name == name)
            .unwrap();
        state.reread_keys();
        state
    }

    fn ground_meshes(
        h: &Harness<'static, GuiState>,
        id: egui::TextureId,
    ) -> Vec<eframe::egui::Rect> {
        h.output()
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::Mesh(m) if m.texture_id == id => Some(m.calc_bounds()),
                _ => None,
            })
            .collect()
    }

    /// Every colour `shapes` paint: fills, strokes and text, nested shapes included.
    pub(crate) fn painted_colours(shapes: &[egui::epaint::ClippedShape]) -> Vec<Color32> {
        use egui::epaint::{ColorMode, Shape};
        fn walk(shape: &Shape, out: &mut Vec<Color32>) {
            match shape {
                Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                // the model picture's hint keeps one colour for the picture's own dark ground
                Shape::Text(t) if t.galley.text() == super::model::HINT_TEXT => {}
                Shape::Rect(r) => out.extend([r.fill, r.stroke.color]),
                Shape::Circle(c) => out.extend([c.fill, c.stroke.color]),
                Shape::LineSegment { stroke, .. } => out.push(stroke.color),
                Shape::Path(p) => {
                    out.push(p.fill);
                    if let ColorMode::Solid(c) = p.stroke.color {
                        out.push(c);
                    }
                }
                Shape::Text(t) => {
                    out.extend(t.override_text_color);
                    out.push(t.fallback_color);
                    out.extend(t.galley.job.sections.iter().map(|s| s.format.color));
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        shapes.iter().for_each(|s| walk(&s.shape, &mut out));
        out.retain(|c| *c != Color32::TRANSPARENT && *c != Color32::PLACEHOLDER);
        out
    }

    /// The dark look's own inks and fills, which a light view must not paint.
    fn dark_only() -> Vec<Color32> {
        let d = crate::look::Look::DARK;
        vec![
            d.glass,
            d.window_glass,
            d.glass_on_ground,
            d.edge,
            d.edge_strong,
            d.well,
            d.rule,
            d.selected,
            d.quiet,
            d.raised,
            d.text,
            d.body,
            d.muted,
            d.action,
        ]
    }

    /// Clicks the first button labelled `label` (a tab) and lets the view settle.
    pub(crate) fn click_button(h: &mut Harness<'static, GuiState>, label: &str) {
        h.query_all_by_role_and_label(egui::accesskit::Role::Button, label)
            .next()
            .unwrap_or_else(|| panic!("no button {label}"))
            .click();
        h.run();
    }

    /// Switches `h` to the light look and lets it settle.
    pub(crate) fn to_light(h: &mut Harness<'static, GuiState>) {
        h.state_mut().theme = egui::ThemePreference::Light;
        h.ctx.set_theme(egui::Theme::Light);
        h.run();
    }

    /// `h` draws in the light look: the light glass is on screen, no ink or fill of the dark
    /// look is, and each of `labels` is shown.
    pub(crate) fn assert_reads_in_light(h: &Harness<'static, GuiState>, labels: &[&str]) {
        assert_eq!(h.ctx.theme(), egui::Theme::Light);
        let colours = painted_colours(&h.output().shapes);
        let light = crate::look::Look::LIGHT;
        assert!(
            colours.iter().any(|c| {
                [
                    light.glass,
                    light.window_glass,
                    light.glass_on_ground,
                    sheet_fill(egui::Theme::Light),
                ]
                .contains(c)
            }),
            "no light glass on screen"
        );
        let dark = dark_only();
        let wrong: Vec<_> = colours.iter().filter(|c| dark.contains(c)).collect();
        assert!(wrong.is_empty(), "dark colours in light: {wrong:?}");
        for label in labels {
            assert!(
                h.query_all_by_label_contains(label).next().is_some(),
                "{label} is not shown"
            );
        }
    }

    /// The colours of the long level lines in the Files view of a project in `theme`.
    fn file_view_rules(theme: egui::Theme) -> Vec<Color32> {
        let f = fixture();
        let mut h = themed(state_at(&f, "project/"), theme);
        h.get_by_label("Files (F)").click();
        h.run();
        h.output()
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::LineSegment {
                    points: [a, b],
                    stroke,
                } if a.y == b.y && (a.x - b.x).abs() > 300.0 => Some(stroke.color),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_file_bar_rule_is_the_rule_token_in_light_and_the_edge_in_dark() {
        let light = file_view_rules(egui::Theme::Light);
        assert!(light.contains(&crate::look::Look::LIGHT.rule), "{light:?}");
        assert!(!light.contains(&crate::look::Look::LIGHT.edge), "{light:?}");
        let dark = file_view_rules(egui::Theme::Dark);
        assert!(dark.contains(&crate::look::Look::DARK.edge), "{dark:?}");
    }

    #[test]
    fn every_view_renders_in_light() {
        // explorer and file bar
        let f = fixture();
        let mut h = themed(state_at(&f, "project/"), egui::Theme::Light);
        h.get_by_label("Files (F)").click();
        h.run();
        assert_reads_in_light(
            &h,
            &["Search files", "Only changes", "Choose a file on the left."],
        );
        // settings: every sheet
        for sheet in crate::state::SHEETS {
            let mut h = themed(state_at(&f, ".."), egui::Theme::Light);
            h.state_mut().sheet = Some(sheet);
            h.run();
            assert_reads_in_light(&h, &[sheet.title()]);
        }
        // dialogs: the question before a mod replaces another
        let az = tempfile::tempdir().unwrap();
        let mut state = asked_to_replace(&f, az.path());
        state.theme = egui::ThemePreference::Light;
        let mut h = harness_sized(state, 0.25, eframe::egui::vec2(1440.0, 900.0));
        h.ctx.set_theme(egui::Theme::Light);
        h.run();
        let text = h.state().confirm.clone().unwrap().text;
        assert_reads_in_light(&h, &[&text]);
    }

    /// `state` in a 1440 x 900 GPU harness in the light look.
    fn gpu_light(mut state: GuiState) -> Harness<'static, GuiState> {
        state.theme = egui::ThemePreference::Light;
        let mut h = Harness::builder()
            .with_size(eframe::egui::vec2(1440.0, 900.0))
            .with_step_dt(0.25)
            .wgpu()
            .with_context_setup(|ctx| {
                crate::theme::install_fonts(ctx, false);
                crate::theme::install_style(ctx, egui::ThemePreference::Light);
            })
            .build_ui_state(|ui, state: &mut GuiState| draw(ui, state), state);
        h.ctx.set_theme(egui::Theme::Light);
        h.run();
        h
    }

    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_views_in_light() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let save = |h: &mut Harness<'static, GuiState>, name: &str| {
            h.render()
                .unwrap()
                .save(dir.join(format!("stage8-light-{name}.png")))
                .unwrap();
        };
        let files = |f: &Fixture| {
            let mut h = gpu_light(state_at(f, "project/"));
            h.get_by_label("Files (F)").click();
            h.run();
            h
        };
        // the path of a project
        let f = fixture();
        let mut h = gpu_light(state_at(&f, "project/"));
        save(&mut h, "path");
        // a text expert
        super::text::tests::with_text(&f);
        let mut h = files(&f);
        super::text::tests::open_talk(&mut h);
        click_button(&mut h, "Expert");
        save(&mut h, "text-expert");
        // an audio simple
        let f = fixture();
        super::audio::tests::with_audio(&f);
        let mut h = files(&f);
        h.get_by_label("town.bcstm").click();
        h.run();
        save(&mut h, "audio-simple");
        // a model scene
        let f = fixture();
        super::model::tests::with_model(&f);
        let mut h = files(&f);
        super::model::tests::open_file(&mut h);
        click_button(&mut h, "Expert");
        click_button(&mut h, "Scene");
        h.run();
        save(&mut h, "model-scene");
    }

    /// The GUI at 1440 x 900 in `theme`.
    fn themed(state: GuiState, theme: egui::Theme) -> Harness<'static, GuiState> {
        let mut state = state;
        state.theme = theme.into();
        let mut h = harness_sized(state, 0.25, eframe::egui::vec2(1440.0, 900.0));
        // the harness starts in its own theme; the style follows the context's
        h.ctx.set_theme(theme);
        h.run();
        h
    }

    /// Straight lines (the ground's walls are diagonal) that run across the window or down the
    /// list's edge would be egui's panel separators.
    fn assert_no_separator_lines(theme: egui::Theme) {
        let f = fixture();
        let h = themed(state_at(&f, ".."), theme);
        let long: Vec<_> = h
            .output()
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::LineSegment { points, .. } => Some(*points),
                _ => None,
            })
            .filter(|[a, b]| {
                (a.y == b.y && (a.x - b.x).abs() > 1000.0)
                    || (a.x == b.x && (a.y - b.y).abs() > 500.0)
            })
            .collect();
        assert!(long.is_empty(), "{theme:?}: {long:?}");
    }

    #[test]
    fn dark_panels_draw_no_separator_lines() {
        assert_no_separator_lines(egui::Theme::Dark);
    }

    #[test]
    fn no_separator_lines_in_light() {
        assert_no_separator_lines(egui::Theme::Light);
    }

    /// Every filled rectangle drawn: its rect, fill and stroke colour (a frame with a shadow
    /// paints a list of shapes).
    fn drawn_rects(h: &Harness<'static, GuiState>) -> Vec<(egui::Rect, Color32, Color32)> {
        fn rects_in(shape: &egui::epaint::Shape, out: &mut Vec<(egui::Rect, Color32, Color32)>) {
            match shape {
                egui::epaint::Shape::Rect(r) => out.push((r.rect, r.fill, r.stroke.color)),
                egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| rects_in(s, out)),
                _ => {}
            }
        }
        let mut rects = Vec::new();
        for s in &h.output().shapes {
            rects_in(&s.shape, &mut rects);
        }
        rects
    }

    /// The light glass frames of `h` (each with the light edge) and the inset top lines on them.
    fn light_frames(h: &Harness<'static, GuiState>) -> (usize, usize) {
        use crate::look::Look;
        let rects = drawn_rects(h);
        let glass = rects
            .iter()
            .filter(|(_, fill, edge)| (*fill, *edge) == (Look::LIGHT.glass, Look::LIGHT.edge))
            .count();
        assert!(!rects.iter().any(|(_, fill, _)| *fill == Look::DARK.glass));
        (glass, top_lines(&rects, Look::LIGHT.top_line))
    }

    /// The 1 px rectangles filled with `colour`.
    fn top_lines(rects: &[(egui::Rect, Color32, Color32)], colour: Color32) -> usize {
        rects
            .iter()
            .filter(|(r, fill, _)| *fill == colour && (r.height() - 1.0).abs() < 1e-3)
            .count()
    }

    #[test]
    fn light_draws_the_ground_and_glass() {
        let f = fixture();
        let h = themed(state_at(&f, ".."), egui::Theme::Light);
        let ground = ground::cached_ground(&h.ctx).expect("light made its ground");
        let bounds = ground_meshes(&h, ground.id());
        assert!(!bounds.is_empty());
        let covered = bounds.iter().fold(bounds[0], |a, b| a.union(*b));
        assert!(covered.contains_rect(h.ctx.content_rect()));
        // the four panels (top, bottom, library, middle; the column is off) are light glass with
        // the light edge and its top line, and the grain lies on them
        assert_eq!(light_frames(&h), (4, 4));
        let grain = ground::cached_tile_for_test(&h.ctx, "citrus-grain").expect("light grain");
        assert!(!ground_meshes(&h, grain.id()).is_empty());
    }

    #[test]
    fn light_glass_covers_the_column_explorer_and_rail() {
        let f = fixture();
        // the explanation column: a fifth frame
        let mut state = state_at(&f, "project/");
        state.settings.explain_steps = true;
        let h = themed(state, egui::Theme::Light);
        assert!(h.query_by_label("An unpacked project").is_some());
        assert_eq!(light_frames(&h), (5, 5));
        // the explorer, then the rail, in the library's place
        for folded in [false, true] {
            let mut state = state_at(&f, "project/");
            state.sync_form();
            state.load_files();
            state.tick();
            state.open_files(None);
            state.tick();
            state.open.as_mut().unwrap().folded = folded;
            let h = themed(state, egui::Theme::Light);
            assert_eq!(light_frames(&h), (4, 4), "folded {folded}");
        }
    }

    #[test]
    fn the_top_line_sits_right_under_the_panel_edge() {
        use crate::look::Look;
        let f = fixture();
        let h = themed(state_at(&f, ".."), egui::Theme::Light);
        let rects = drawn_rects(&h);
        let frames: Vec<_> = rects
            .iter()
            .filter(|(_, fill, edge)| (*fill, *edge) == (Look::LIGHT.glass, Look::LIGHT.edge))
            .map(|(r, _, _)| *r)
            .collect();
        assert_eq!(frames.len(), 4);
        for frame in frames {
            let under_edge = rects.iter().any(|(r, fill, _)| {
                *fill == Look::LIGHT.top_line
                    && (r.top() - frame.top() - 1.0).abs() < 1e-3
                    && r.left() > frame.left()
                    && r.right() < frame.right()
            });
            assert!(under_edge, "no top line 1 px under {frame:?}");
        }
    }

    #[test]
    fn the_grain_fills_its_glass_on_the_rail() {
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            let f = fixture();
            let mut state = state_at(&f, "project/");
            state.sync_form();
            state.load_files();
            state.tick();
            state.open_files(None);
            state.tick();
            state.open.as_mut().unwrap().folded = true;
            let h = themed(state, theme);
            let look = crate::look::Look::of(theme);
            let frames: Vec<_> = drawn_rects(&h)
                .into_iter()
                .filter(|(_, fill, edge)| (*fill, *edge) == (look.glass, look.edge))
                .map(|(r, _, _)| r)
                .collect();
            let grain = ground::cached_tile_for_test(&h.ctx, "citrus-grain").unwrap();
            let clips: Vec<_> = h
                .output()
                .shapes
                .iter()
                .filter(|s| {
                    matches!(&s.shape, egui::epaint::Shape::Mesh(m) if m.texture_id == grain.id())
                })
                .map(|s| s.clip_rect)
                .collect();
            assert!(!clips.is_empty());
            // each grain area is its frame's fill (inside the 1 px edge) shrunk past the corners
            let near = |a: egui::Rect, b: egui::Rect| {
                (a.min - b.min).length() + (a.max - b.max).length() < 0.01
            };
            for clip in clips {
                let fits = frames.iter().any(|f| {
                    [
                        crate::look::Look::PANEL_RADIUS,
                        crate::look::Look::BAR_RADIUS,
                    ]
                    .iter()
                    .any(|&r| near(clip, grain_rect(f.shrink(1.0), r)))
                });
                assert!(fits, "{theme:?}: grain {clip:?} is not its glass's");
            }
        }
    }

    #[test]
    fn a_light_sheet_has_the_top_line() {
        let f = fixture();
        let mut state = state_at(&f, "..");
        state.sheet = Some(crate::state::Sheet::About);
        let h = themed(state, egui::Theme::Light);
        let rects = drawn_rects(&h);
        let sheet = rects
            .iter()
            .find(|(_, fill, _)| *fill == sheet_fill(egui::Theme::Light))
            .expect("the sheet is drawn")
            .0;
        let on_sheet = rects.iter().any(|(r, fill, _)| {
            *fill == crate::look::Look::LIGHT.top_line
                && (r.top() - sheet.top() - 1.0).abs() < 1e-3
                && (r.height() - 1.0).abs() < 1e-3
        });
        assert!(on_sheet, "no top line on the sheet {sheet:?}");
    }

    #[test]
    fn dark_glass_has_no_top_line() {
        let f = fixture();
        let h = themed(state_at(&f, ".."), egui::Theme::Dark);
        let rects = drawn_rects(&h);
        assert!(
            rects
                .iter()
                .any(|(_, fill, _)| *fill == crate::look::Look::DARK.glass)
        );
        assert_eq!(top_lines(&rects, crate::look::Look::DARK.top_line), 0);
        assert_eq!(top_lines(&rects, crate::look::Look::LIGHT.top_line), 0);
    }

    #[test]
    fn theme_switch_swaps_the_tile() {
        let f = fixture();
        let mut h = themed(state_at(&f, ".."), egui::Theme::Light);
        let light = ground::cached_ground(&h.ctx).expect("light ground").id();
        assert!(!ground_meshes(&h, light).is_empty());
        h.ctx.set_theme(egui::Theme::Dark);
        h.run();
        let dark = ground::cached_ground(&h.ctx).expect("dark ground").id();
        assert_ne!(dark, light);
        assert!(!ground_meshes(&h, dark).is_empty());
        assert!(
            ground_meshes(&h, light).is_empty(),
            "dark draws no light tile"
        );
        h.ctx.set_theme(egui::Theme::Light);
        h.run();
        // back in light, the light tile is still cached and drawn at once
        assert_eq!(ground::cached_ground(&h.ctx).unwrap().id(), light);
        assert!(!ground_meshes(&h, light).is_empty());
        assert!(ground_meshes(&h, dark).is_empty());
    }

    #[test]
    fn sheets_are_opaque_glass_in_both_themes() {
        use crate::{look::Look, theme};
        for t in [egui::Theme::Dark, egui::Theme::Light] {
            let mut fill = None;
            let mut h = Harness::builder()
                .with_context_setup(move |ctx| theme::install_style(ctx, t.into()))
                .build_ui(|ui| fill = Some(sheet_frame(ui).fill));
            h.ctx.set_theme(t);
            h.step();
            h.step();
            drop(h);
            let fill = fill.unwrap();
            assert_eq!(fill.a(), 255, "{t:?} sheet is see-through");
            assert_eq!(fill, sheet_fill(t));
            if t == egui::Theme::Dark {
                assert_eq!(fill, Look::DARK.glass_on_ground);
            }
        }
    }

    #[test]
    fn grain_tiles_from_the_screen_origin_on_a_fractional_density() {
        let f = fixture();
        let mut h = harness(state_at(&f, ".."));
        h.set_pixels_per_point(1.25);
        h.run();
        let grain = ground::cached_tile_for_test(&h.ctx, "citrus-grain").expect("grain is made");
        let size = ground::tile_points(&h.ctx);
        let origin = h.ctx.content_rect().min;
        let mins: Vec<_> = ground_meshes(&h, grain.id())
            .iter()
            .map(|r| r.min)
            .collect();
        assert!(!mins.is_empty());
        // every grain tile sits a whole number of tiles from the screen origin, so its pixels
        // land on whole physical pixels
        for m in mins {
            for (v, o) in [(m.x, origin.x), (m.y, origin.y)] {
                let k = (v - o) / size;
                assert!((k - k.round()).abs() < 1e-3, "tile at {m:?}");
            }
        }
    }

    #[test]
    fn grain_stays_inside_the_rounded_corners() {
        for radius in [
            crate::look::Look::BAR_RADIUS,
            crate::look::Look::PANEL_RADIUS,
        ] {
            let panel = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(300.0, 200.0));
            let grain = grain_rect(panel, radius);
            // every corner of the grain lies inside the arc of the panel's rounded corner
            let centre = panel.min + egui::vec2(radius, radius);
            assert!(grain.min.distance(centre) <= radius, "radius {radius}");
            assert!(panel.contains_rect(grain));
        }
    }

    /// Renders the dark GUI at 1440 x 900 with a combo box open and a tooltip shown into
    /// `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_dark_look() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        let state = state_at(&f, "game.cia");
        let mut h = Harness::builder()
            .with_size(eframe::egui::vec2(1440.0, 900.0))
            .wgpu()
            .with_accessibility_check(false)
            .with_context_setup(|ctx| {
                crate::theme::install_fonts(ctx, false);
                crate::theme::install_style(ctx, egui::ThemePreference::Dark);
            })
            .build_ui_state(
                |ui, state: &mut GuiState| {
                    draw(ui, state);
                    egui::Area::new(egui::Id::unique("probe"))
                        .fixed_pos(egui::pos2(700.0, 300.0))
                        .show(ui.ctx(), |ui| {
                            egui::ComboBox::from_id_salt("probe-combo")
                                .selected_text("Probe choice")
                                .show_ui(ui, |ui| {
                                    let _ = ui.selectable_label(false, "First");
                                    let _ = ui.selectable_label(true, "Second");
                                });
                            let r = ui.label("hover target");
                            egui::Tooltip::always_open(
                                ui.ctx().clone(),
                                ui.layer_id(),
                                egui::Id::unique("probe-tip"),
                                egui::PopupAnchor::Position(egui::pos2(900.0, 520.0)),
                            )
                            .show(|ui| ui.label("A tooltip over the ground"));
                            let _ = r;
                        });
                },
                state,
            );
        h.run();
        h.get_by_role(egui::accesskit::Role::ComboBox).click();
        h.run();
        h.render()
            .unwrap()
            .save(dir.join("dark-1440x900.png"))
            .unwrap();
    }

    /// A clean 1440 x 900 dark screenshot (no probe popup) into `$CITRUSTOOL_PNG_DIR`.
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_clean_dark_screenshot() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        let state = state_at(&f, "game.cia");
        let mut h = Harness::builder()
            .with_size(eframe::egui::vec2(1440.0, 900.0))
            .wgpu()
            .with_accessibility_check(false)
            .with_context_setup(|ctx| {
                crate::theme::install_fonts(ctx, false);
                crate::theme::install_style(ctx, egui::ThemePreference::Dark);
            })
            .build_ui_state(|ui, state: &mut GuiState| draw(ui, state), state);
        h.run();
        h.render()
            .unwrap()
            .save(dir.join("stage1-dark-clean.png"))
            .unwrap();
    }

    #[test]
    fn dark_theme_paints_the_ground() {
        let f = fixture();
        let mut state = state_at(&f, "..");
        state.theme = egui::ThemePreference::Dark;
        let h = harness(state);
        let id = ground::ground_texture(&h.ctx).id();
        let bounds = ground_meshes(&h, id);
        assert!(!bounds.is_empty());
        let covered = bounds.iter().fold(bounds[0], |a, b| a.union(*b));
        assert!(covered.contains_rect(h.ctx.content_rect()));
    }

    #[test]
    fn ground_texture_follows_the_pixel_density() {
        let f = fixture();
        let mut state = state_at(&f, "..");
        state.theme = egui::ThemePreference::Dark;
        let mut h = harness(state);
        let one = ground::ground_texture(&h.ctx);
        assert_eq!(one.size(), [512, 512]);
        h.set_pixels_per_point(2.0);
        h.run();
        let two = ground::ground_texture(&h.ctx);
        assert_eq!(two.size(), [1024, 1024]);
        assert_ne!(one.id(), two.id());
    }

    #[test]
    fn the_ground_has_exactly_five_walls() {
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            five_walls(theme);
        }
    }

    fn five_walls(theme: egui::Theme) {
        let f = fixture();
        let mut state = state_at(&f, "..");
        state.theme = theme.into();
        let theme = state.theme;
        // the walls on the background layer, read inside the frame (the layers are drained after it)
        let on_background = std::rc::Rc::new(std::cell::RefCell::new(0usize));
        let seen = on_background.clone();
        let mut h = Harness::builder()
            .with_size(eframe::egui::vec2(1440.0, 900.0))
            .with_context_setup(move |ctx| {
                crate::theme::install_fonts(ctx, false);
                crate::theme::install_style(ctx, theme);
            })
            .build_ui_state(
                move |ui, state: &mut GuiState| {
                    draw(ui, state);
                    *seen.borrow_mut() = ui.ctx().graphics(|g| {
                        g.get(egui::LayerId::background())
                            .map_or(0, |l| l.all_entries().filter(|s| is_wall(&s.shape)).count())
                    });
                },
                state,
            );
        h.ctx.set_theme(theme);
        h.run();
        assert_eq!(*on_background.borrow(), 5);
        let walls: Vec<[eframe::egui::Pos2; 2]> = h
            .output()
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::LineSegment { points, .. } if is_wall(&s.shape) => {
                    Some(*points)
                }
                _ => None,
            })
            .collect();
        // and none anywhere else
        assert_eq!(walls.len(), 5);
        let (from, to) = (egui::pos2(-180.0, 1240.0), egui::pos2(420.0, -40.0));
        assert_eq!(walls[0], [from, to]);
        assert_eq!(walls[4][0], from);
        assert_eq!(walls[4][1], egui::pos2(1460.0, 1040.0));
    }

    fn is_wall(shape: &egui::epaint::Shape) -> bool {
        matches!(shape, egui::epaint::Shape::LineSegment { stroke, .. }
            if *stroke == ground::wall_stroke(egui::Theme::Dark)
                || *stroke == ground::wall_stroke(egui::Theme::Light))
    }

    #[test]
    fn light_walls_are_black_at_four_percent() {
        assert_eq!(
            ground::wall_stroke(egui::Theme::Light),
            egui::Stroke::new(3.0, Color32::from_black_alpha(10))
        );
        assert_eq!(
            ground::wall_stroke(egui::Theme::Dark),
            egui::Stroke::new(3.0, Color32::from_white_alpha(13))
        );
    }

    #[test]
    fn the_tile_is_drawn_at_its_pixel_size_on_a_fractional_density() {
        let f = fixture();
        let mut h = harness(state_at(&f, ".."));
        h.set_pixels_per_point(1.1);
        h.run();
        let tex = ground::ground_texture(&h.ctx);
        let id = tex.id();
        let sizes: Vec<_> = ground_meshes(&h, id).iter().map(|r| r.width()).collect();
        assert!(!sizes.is_empty());
        // each drawn tile (physical size) maps 1:1 onto the texture's pixels
        for w in sizes {
            assert!((w * 1.1 - tex.size()[0] as f32).abs() < 1e-2, "{w}");
        }
        assert!((ground::tile_points(&h.ctx) * 1.1 - tex.size()[0] as f32).abs() < 1e-3);
    }

    #[test]
    fn a_density_change_frees_the_other_themes_tiles() {
        let f = fixture();
        let mut h = themed(state_at(&f, ".."), egui::Theme::Dark);
        let dark = ground::cached_ground(&h.ctx).expect("dark ground").id();
        h.ctx.set_theme(egui::Theme::Light);
        h.run();
        h.set_pixels_per_point(2.0);
        h.run();
        // the dark tile of density 1 would never be shown again at density 2
        assert!(h.ctx.tex_manager().read().meta(dark).is_none());
    }

    #[test]
    fn only_the_current_density_stays_cached() {
        let f = fixture();
        let mut h = harness(state_at(&f, ".."));
        let old = ground::ground_texture(&h.ctx).id();
        h.set_pixels_per_point(2.0);
        h.run();
        assert!(h.ctx.tex_manager().read().meta(old).is_none());
        let kept = ground::cached_ground(&h.ctx).expect("the density-2 ground is cached");
        assert_eq!(kept.size(), [1024, 1024]);
        assert_ne!(kept.id(), old);
    }

    #[test]
    fn window_lists_the_folder() {
        let f = fixture();
        let harness = harness(state_at(&f, ".."));
        // rows are named by their file names; what they show is in folder_rows_show_titles
        for label in ["game.cia", "project/", "notes.txt", "app.cxi"] {
            harness.get_by_label(label);
        }
    }

    #[test]
    fn the_browsed_folder_is_remembered() {
        let f = fixture();
        let mut state = state_at(&f, "sub/");
        state.listing.enter().unwrap();
        state.tick();
        assert_eq!(state.settings.last_folder, Some(f.dir.path().join("sub")));
    }

    #[test]
    fn cards_follow_the_selection() {
        let f = fixture();
        let harness = harness(state_at(&f, "game.cia"));
        for label in ["Unpack (X)", "Info (I)", "Verify (V)"] {
            harness.get_by_label(label);
        }
        button(&harness, "Unpack");
        assert!(harness.query_by_label("Build (B)").is_none());
        let harness = super::tests::harness(state_at(&f, "project/"));
        for label in [
            "Build (B)",
            "Info (I)",
            "For the emulator",
            "For the console",
        ] {
            harness.get_by_label(label);
        }
        // a project opens on its path: the build card waits for Build or a target row
        assert!(
            harness
                .query_by_role_and_label(egui::accesskit::Role::Button, "Build")
                .is_none()
        );
        assert!(harness.query_by_label("Unpack (X)").is_none());
        assert!(harness.query_by_label("Verify (V)").is_none());
        let harness = super::tests::harness(state_at(&f, ".."));
        for label in ["Unpack a game or app", "Build it again", "What you need"] {
            harness.get_by_label(label);
        }
    }

    #[test]
    fn the_top_bar_shows_the_logo_in_both_themes() {
        let f = fixture();
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let mut harness = harness(state_at(&f, ".."));
            harness.ctx.set_theme(theme);
            harness.run();
            harness.get_by_label("CitrusTool menu");
            // the variant drawn is the one for the theme on screen
            let id = crate::icon::logo_id(theme);
            assert!(
                harness
                    .ctx
                    .data(|d| d.get_temp::<egui::TextureHandle>(id))
                    .is_some()
            );
        }
    }

    #[test]
    fn key_details_show_a_missing_key_file() {
        let f = fixture();
        let mut state = state_at(&f, "..");
        state.keys = Some(f.dir.path().join("nope/keys.txt"));
        state.reread_keys();
        let mut harness = harness(state);
        assert!(harness.query_by_label_contains("Keys ready").is_none());
        harness.key_press(egui::Key::K);
        harness.run();
        harness.get_by_label_contains("no key file at");
    }

    #[test]
    fn double_click_opens_and_up_returns() {
        let f = fixture();
        let mut state = state_at(&f, "keys/");
        let at = state.listing.selected;
        state.activate(at);
        assert_eq!(state.listing.dir, f.dir.path().join("keys"));
        let mut harness = harness(state);
        harness.key_press(egui::Key::Backspace);
        harness.run();
        assert_eq!(harness.state().listing.dir, f.dir.path());
        assert_eq!(harness.state().listing.selected().unwrap().name, "keys/");
    }

    #[test]
    fn double_click_on_a_project_opens_its_files() {
        let f = fixture();
        let mut state = state_at(&f, "project/");
        let at = state.listing.selected;
        state.activate(at);
        assert_eq!(state.listing.dir, f.dir.path());
        assert_eq!(
            state.action,
            Some(citrustool::front::actions::QuickAction::Files)
        );
        let mut harness = harness(state);
        harness.run();
        harness.get_by_label("Only changes");
        harness.get_by_label("0000");
    }

    #[test]
    fn keys_move_the_selection() {
        let f = fixture();
        let mut harness = harness(state_at(&f, ".."));
        harness.key_press(egui::Key::ArrowDown);
        harness.run();
        assert_eq!(harness.state().listing.selected().unwrap().name, "keys/");
        harness.key_press(egui::Key::End);
        harness.run();
        assert_eq!(
            harness.state().listing.selected().unwrap().name,
            "notes.txt"
        );
    }

    #[test]
    fn dropped_file_is_selected() {
        let f = fixture();
        let mut state = GuiState::new(f.dir.path().join("keys"), None);
        state.drop_path(&f.dir.path().join("game.cia"));
        assert_eq!(state.listing.dir, f.dir.path());
        assert_eq!(state.listing.selected().unwrap().name, "game.cia");
        state.drop_path(&f.dir.path().join("project"));
        assert_eq!(state.listing.dir, f.dir.path().join("project"));
    }

    #[test]
    fn large_and_odd_folders_stay_responsive() {
        use citrustool::front::listing::DETECT_AT_ONCE;
        let dir = tempfile::tempdir().unwrap();
        for i in 0..(DETECT_AT_ONCE + 300) {
            std::fs::write(dir.path().join(format!("f{i:04}.bin")), b"x").unwrap();
        }
        #[cfg(unix)]
        assert!(
            std::process::Command::new("mkfifo")
                .arg(dir.path().join("pipe"))
                .status()
                .unwrap()
                .success()
        );
        let started = std::time::Instant::now();
        let mut state = GuiState::new(dir.path().into(), None);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        #[cfg(unix)]
        assert!(
            state.listing.entries.iter().any(|e| e.name == "pipe"
                && e.kind == EntryKind::Unreadable("not a regular file".into()))
        );
        assert!(state.is_busy());
        while state.listing.has_pending() {
            state.tick();
        }
        assert!(!state.is_busy());
    }

    #[test]
    fn info_report_shows_the_cli_text() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Info (I)").click();
        harness.run();
        assert!(
            harness
                .query_all_by_label_contains("0004000000ABC000")
                .next()
                .is_some()
        );
        assert!(
            harness
                .query_all_by_label_contains("Title ID")
                .next()
                .is_some()
        );
    }

    #[test]
    fn verify_marks_problems() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Verify (V)").click();
        harness.run();
        // the verdict may carry a count of exceptions after it
        harness.get_by_label_contains("verified");
        let mut bytes = std::fs::read(f.dir.path().join("game.cia")).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 0xFF;
        std::fs::write(f.dir.path().join("game.cia"), bytes).unwrap();
        harness.key_press(egui::Key::V);
        harness.run();
        harness.get_by_label_contains("problems found");
    }

    fn verify_outcome(text: &str) -> GuiState {
        let mut state = GuiState::new(".".into(), None);
        state.run_now = true;
        let text = text.to_string();
        state.start("verify x.cia", move |_| {
            Ok(citrustool::ops::Outcome {
                text,
                notes: Vec::new(),
                failure: None,
                summary: None,
            })
        });
        state
    }

    #[test]
    fn verify_verdict_counts_its_exceptions() {
        let text = format!(
            "Signatures\n  {:<32}  valid\n  {:<32}  invalid (needs signature patches to install)\nresult: ok\n",
            "TMD", "ticket"
        );
        let harness = harness(verify_outcome(&text));
        // the verdict, then its count as a link to the first exception
        harness.get_by_label("verified");
        harness.get_by_label(", 1 exception");
        let clean = format!("Hashes\n  {:<32}  good\nresult: ok\n", "content 0");
        let harness = super::tests::harness(verify_outcome(&clean));
        harness.get_by_label("verified");
        assert!(harness.query_by_label_contains("exception").is_none());
    }

    #[test]
    fn letters_run_the_cards() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.key_press(egui::Key::I);
        harness.run();
        assert_eq!(
            harness.state().report.as_ref().unwrap().title,
            "info game.cia"
        );
        harness.key_press(egui::Key::V);
        harness.run();
        assert_eq!(
            harness.state().report.as_ref().unwrap().title,
            "verify game.cia"
        );
        harness.key_press(egui::Key::K);
        harness.run();
        assert_eq!(harness.state().report.as_ref().unwrap().title, "key status");
        harness.key_press(egui::Key::X);
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
        harness.run();
        assert!(f.dir.path().join("game v2.3.0/citrus.toml").exists());

        let mut harness = super::tests::harness(state_at(&f, "project/"));
        harness.key_press(egui::Key::B);
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
        harness.run();
        assert!(f.dir.path().join("project-build.cia").exists());
        harness.key_press(egui::Key::S);
        harness.run();
        assert!(harness.state().menu_open);
    }

    #[test]
    fn enter_in_the_output_runs_the_card() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Output").focus();
        harness.run();
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert!(f.dir.path().join("game v2.3.0/citrus.toml").exists());
    }

    #[test]
    fn keys_sheet_opens_from_the_menu_and_escape_closes() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("CitrusTool menu").click();
        harness.run();
        harness.get_by_label_contains("Keys and seeds").click();
        harness.run();
        assert_eq!(harness.state().sheet, Some(Sheet::Keys));
        for label in ["Keys", "Seeds", "Use console dump…", "Import key file…"] {
            harness.get_by_label(label);
        }
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert_eq!(harness.state().sheet, None);
    }

    #[test]
    fn top_bar_has_menu_path_and_open() {
        let f = fixture();
        let harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("CitrusTool menu");
        harness.get_by_label("Open folder");
        harness.get_by_label("Folder path");
        for gone in ["Up", "Setup", "Open folder…", "Keys missing"] {
            assert!(harness.query_by_label(gone).is_none(), "{gone}");
        }
    }

    #[test]
    fn folder_path_and_change_are_in_the_library() {
        let f = fixture();
        let harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Folder path");
        harness.get_by_label("Open folder");
    }

    #[test]
    fn group_headers_are_nodes_in_display_order() {
        use egui_kittest::kittest::NodeT;
        let f = fixture();
        let state = state_at(&f, "..");
        let expected: Vec<&str> = list::lines(&state.listing.entries)
            .into_iter()
            .filter_map(|l| match l {
                list::Line::Header(g) => Some(g.title()),
                list::Line::Entry(_) => None,
            })
            .collect();
        let harness = harness(state);
        let found: Vec<String> = harness
            .query_all_by_role(egui::accesskit::Role::Heading)
            .filter_map(|n| n.accesskit_node().label())
            .collect();
        assert!(found.len() >= 2, "{found:?}");
        assert_eq!(found[..], expected[..found.len()], "{found:?}");
    }

    #[test]
    fn the_long_path_is_edited_in_full() {
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        // a path far longer than the field
        let deep = f.dir.path().join("a".repeat(120));
        std::fs::create_dir(&deep).unwrap();
        state.open(deep.clone());
        let full = deep.display().to_string();
        let mut harness = harness(state);
        // unfocused, the shortened path is a label, not an edit field
        assert!(
            harness
                .query_all_by_role(egui::accesskit::Role::TextInput)
                .all(|n| egui_kittest::kittest::NodeT::accesskit_node(&n)
                    .label()
                    .as_deref()
                    != Some("Folder path"))
        );
        harness.get_by_label("Folder path").focus();
        harness.run();
        assert!(harness.get_by_label("Folder path").is_focused());
        assert_eq!(harness.state().path_input, full);
        let id = egui::Id::unique("library_folder_path");
        let range = egui::TextEdit::load_state(&harness.ctx, id)
            .and_then(|s| s.cursor.char_range())
            .expect("the cursor is set");
        assert!(range.primary.index.0 <= full.chars().count());
        assert!(range.secondary.index.0 <= full.chars().count());
    }

    #[test]
    fn enter_in_the_path_editor_opens_the_typed_folder() {
        let f = fixture();
        let other = f.dir.path().join("second");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("note.txt"), b"x").unwrap();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Folder path").focus();
        harness.run();
        let ctrl = egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        harness.key_press_modifiers(ctrl, egui::Key::A);
        harness.run();
        harness
            .get_by_label("Folder path")
            .type_text(&other.display().to_string());
        harness.run();
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert_eq!(harness.state().listing.dir, other);
        assert!(
            harness
                .state()
                .listing
                .entries
                .iter()
                .any(|e| e.name == "note.txt")
        );
    }

    #[test]
    fn arrow_keys_follow_the_shown_order() {
        let f = fixture();
        let mut state = state_at(&f, "..");
        let order: Vec<usize> = list::lines(&state.listing.entries)
            .into_iter()
            .filter_map(|l| match l {
                list::Line::Entry(i) => Some(i),
                list::Line::Header(_) => None,
            })
            .collect();
        assert!(
            order.windows(2).any(|w| w[0] > w[1]),
            "the fixture reorders"
        );
        state.listing.selected = order[0];
        let mut harness = harness(state);
        for next in &order[1..] {
            harness.key_press(egui::Key::ArrowDown);
            harness.run();
            assert_eq!(harness.state().listing.selected, *next);
        }
        harness.key_press(egui::Key::Home);
        harness.run();
        assert_eq!(harness.state().listing.selected, order[0]);
    }

    #[test]
    fn key_check_shows_when_keys_are_ready() {
        let f = fixture();
        let harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label_contains("Keys ready:");
    }

    #[test]
    fn broken_keys_need_attention() {
        let f = fixture();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("keys.txt"), "garbage\n").unwrap();
        let mut state = state_at(&f, "game.cia");
        state.keys = Some(dir.path().join("keys.txt"));
        state.reread_keys();
        let harness = harness(state);
        harness.get_by_label("Keys need attention");
        assert!(harness.query_by_label_contains("Keys ready").is_none());
    }

    #[test]
    fn missing_keys_show_nothing_in_the_bar() {
        let f = fixture();
        let dir = tempfile::tempdir().unwrap();
        let mut state = state_at(&f, "game.cia");
        state.keys = Some(dir.path().join("keys.txt"));
        state.reread_keys();
        let harness = harness(state);
        assert!(harness.query_by_label_contains("Keys ready").is_none());
        assert!(harness.query_by_label("Keys need attention").is_none());
    }

    #[test]
    fn menu_opens_each_sheet() {
        let f = fixture();
        for (entry, sheet, label) in [
            ("Keys and seeds", Sheet::Keys, "Use console dump…"),
            ("Console", Sheet::Console, "Test connection"),
            ("Emulator", Sheet::Emulator, "Choose folder…"),
            ("Appearance", Sheet::Appearance, "System"),
            (
                "Keyboard shortcuts",
                Sheet::Shortcuts,
                "Unpack the title, or decompress code",
            ),
            (
                "About CitrusTool",
                Sheet::About,
                concat!("Version ", env!("CARGO_PKG_VERSION")),
            ),
        ] {
            let mut harness = harness(state_at(&f, "game.cia"));
            harness.get_by_label("CitrusTool menu").click();
            harness.run();
            harness.get_by_label_contains(entry).click();
            harness.run();
            assert_eq!(harness.state().sheet, Some(sheet), "{entry}");
            harness.get_by_label(label);
        }
    }

    #[test]
    fn setup_imports_a_key_file() {
        let f = fixture();
        let dir = tempfile::tempdir().unwrap();
        let mut state = state_at(&f, "game.cia");
        state.keys = Some(dir.path().join("cfg/keys.txt"));
        state.reread_keys();
        assert_eq!(state.keys_count, None);
        state.setup_import(f.keys.clone());
        assert!(state.keys_count.is_some(), "{:?}", state.status);
        let harness = harness(state);
        harness.get_by_label_contains("Keys ready:");
    }

    #[test]
    fn unpack_warns_without_keys() {
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        state.keys = None;
        state.reread_keys();
        let harness = harness(state);
        harness.get_by_label("Encrypted titles need your console's keys.");
        harness.get_by_label("Keys and seeds…");
    }

    #[test]
    fn filled_controls_answer_the_pointer() {
        let content = Color32::WHITE;
        assert_eq!(state_layer(content, false, false), None);
        let hovered = state_layer(content, true, false).unwrap();
        let pressed = state_layer(content, true, true).unwrap();
        assert!(
            hovered.a() > 0 && pressed.a() > hovered.a(),
            "{hovered:?} {pressed:?}"
        );
    }

    #[test]
    fn folder_drawer_opens_at_its_default_width() {
        let f = fixture();
        let harness = harness(state_at(&f, ".."));
        let row = harness.get_by_label("game.cia").rect();
        assert!(row.max.x > 300.0 - 20.0, "drawer row ends at {}", row.max.x);
    }

    #[test]
    fn folder_rows_show_titles() {
        let f = fixture();
        let state = state_at(&f, "..");
        let texts = |name: &str| {
            row_texts(
                state
                    .listing
                    .entries
                    .iter()
                    .find(|e| e.name == name)
                    .unwrap(),
            )
        };
        assert_eq!(
            texts("game.cia"),
            ("game".into(), Some("Game · v2.3.0".into()))
        );
        assert_eq!(
            texts("project/"),
            ("game".into(), Some("Project · Game · v2.3.0".into()))
        );
        assert_eq!(texts("sub/"), ("sub/".into(), None));
        // the library rows join the parts with commas, never the middle dot
        let library = |name: &str| {
            list::library_texts(
                state
                    .listing
                    .entries
                    .iter()
                    .find(|e| e.name == name)
                    .unwrap(),
            )
            .1
        };
        assert_eq!(
            library("project/").as_deref(),
            Some("Project, Game, v2.3.0")
        );
        let detail = library("game.cia").unwrap();
        assert!(detail.contains(", ") && !detail.contains('·'), "{detail}");
        let harness = harness(state);
        assert!(harness.query_by_label("CIA").is_none());
    }

    #[test]
    fn selected_file_name_is_readable_without_hovering() {
        let f = fixture();
        let harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("game.cia, Title ID 0004000000ABC000");
    }

    #[test]
    fn info_opens_with_the_three_answers() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Info (I)").click();
        harness.run();
        for label in [
            "What",
            "Emulator",
            "Console",
            "Not for the emulator yet",
            "Installs only with signature patches",
            "game · Info",
        ] {
            harness.get_by_label(label);
        }
    }

    #[test]
    fn exception_link_jumps_to_the_first_exception() {
        let mut text = String::from("Hashes\n");
        for i in 0..1000 {
            let status = if i == 600 { "BAD" } else { "good" };
            text += &format!("  {:<32}  {status}\n", format!("line {i}"));
        }
        text += "result: ok\n";
        let mut harness = harness(verify_outcome(&text));
        assert!(harness.query_by_label_contains("line 600 ").is_none());
        harness.get_by_label(", 1 exception").click();
        harness.run_steps(3);
        assert!(harness.query_by_label_contains("line 600 ").is_some());
    }

    #[test]
    fn copy_text_is_unchanged() {
        let f = fixture();
        let game = f.dir.path().join("game.cia");
        let mut state = state_at(&f, "game.cia");
        state.info();
        let cli = citrustool::ops::info(&game, Some(&f.keys)).unwrap();
        assert_eq!(state.report.unwrap().text(), cli.text);
    }

    fn sample_summary() -> citrustool::front::summary::Summary {
        use citrustool::front::summary::{Readiness, Ready, Summary};
        use citrustool::front::title::{TitleKind, TitleLine};
        let answer = |ready, headline: &str| Readiness {
            ready,
            headline: headline.into(),
            reason: "because".into(),
        };
        Summary {
            title: TitleLine {
                name: "huge".into(),
                kind: Some(TitleKind::Game),
                title_id: Some(0x0004_0000_0000_1000),
                version: Some(0),
                region: None,
                project: false,
            },
            emulator: answer(Ready::Yes, "Runs in the emulator"),
            console: answer(Ready::No, "Not installable as is"),
        }
    }

    #[test]
    fn huge_title_report_with_headings_scrolls_to_its_end() {
        let mut state = GuiState::new(".".into(), None);
        state.run_now = true;
        let text: String = (0..70_000)
            .map(|i| {
                if i % 100 == 0 {
                    format!("Section {i}\n")
                } else {
                    format!("  line {i}\n")
                }
            })
            .collect();
        state.start("info huge", move |_| {
            Ok(citrustool::ops::Outcome {
                text,
                summary: Some(sample_summary()),
                ..Default::default()
            })
        });
        let mut harness = harness(state);
        harness.get_by_label("What");
        harness.get_by_label("Bottom").click();
        harness.run_steps(20);
        harness.get_by_label("  line 69999");
    }

    #[test]
    fn title_shows_the_unpack_card() {
        let f = fixture();
        let harness = harness(state_at(&f, "game.cia"));
        for label in ["game", "Game, v2.3.0", "Replace if it exists"] {
            harness.get_by_label(label);
        }
        button(&harness, "Unpack");
    }

    #[test]
    fn a_report_takes_the_workbench_and_esc_returns() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Info (I)").click();
        harness.run();
        harness.get_by_label("game · Info");
        assert!(
            harness
                .query_by_role_and_label(egui::accesskit::Role::Button, "Unpack")
                .is_none(),
            "the report has the room"
        );
        harness.get_by_label("Back to the path");
        harness.key_press(egui::Key::Escape);
        harness.run();
        button(&harness, "Unpack");
        assert_eq!(
            harness.state().action,
            Some(citrustool::front::actions::QuickAction::Unpack)
        );
        assert!(harness.query_by_label("game · Info").is_none());
    }

    #[test]
    fn reports_follow_the_selection() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Info (I)").click();
        harness.run();
        harness.get_by_label("game · Info");
        harness.key_press(egui::Key::ArrowUp);
        harness.run();
        assert_eq!(harness.state().listing.selected().unwrap().name, "app.cxi");
        assert!(harness.query_by_label("game · Info").is_none());
    }

    #[test]
    fn build_card_says_what_each_target_gives() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "project/"));
        harness.get_by_label("For the emulator").click_accesskit();
        harness.run();
        harness.get_by_label(Target::Emulator.explain());
        harness.get_by_label("For the console").click_accesskit();
        harness.run();
        harness.get_by_label(Target::Console.explain());
        harness.get_by_label("Advanced").click_accesskit();
        harness.run();
        harness.get_by_label(BuildMode::Auto.outcome());
    }

    #[test]
    fn setup_shows_its_refusal_and_replaces_when_asked() {
        let f = fixture();
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("keys.txt");
        std::fs::copy(&f.keys, &target).unwrap();
        let mut state = state_at(&f, "game.cia");
        state.keys = Some(target.clone());
        state.reread_keys();
        state.sheet = Some(Sheet::Keys);
        state.setup_import(f.keys.clone());
        let harness = harness(state);
        harness.get_by_label_contains("already has a key file");
        let mut state = state_at(&f, "game.cia");
        state.keys = Some(target);
        state.reread_keys();
        state.replace_keys = true;
        state.setup_import(f.keys.clone());
        assert!(!state.replace_keys, "replacing is asked for once");
        state.sheet = Some(Sheet::Keys);
        let harness = super::tests::harness(state);
        harness.get_by_label_contains("Imported");
    }

    #[test]
    fn an_unreadable_key_file_can_be_replaced() {
        let f = fixture();
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("keys.txt");
        std::fs::write(&target, "").unwrap();
        let mut state = state_at(&f, "..");
        state.keys = Some(target);
        state.reread_keys();
        assert_eq!(state.keys_count, None);
        state.sheet = Some(Sheet::Keys);
        let harness = harness(state);
        harness
            .get_by_label("Replace the existing keys")
            .scroll_to_me();
    }

    #[test]
    fn a_broken_project_says_why() {
        let f = fixture();
        std::fs::create_dir(f.dir.path().join("broken")).unwrap();
        std::fs::write(f.dir.path().join("broken/citrus.toml"), "not a manifest").unwrap();
        let harness = harness(state_at(&f, "broken/"));
        assert!(harness.query_by_label("Unpack a game or app").is_none());
        harness.get_by_label_contains("cannot be built");
    }

    #[test]
    fn unpacking_without_keys_points_at_setup() {
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        state.keys = Some(f.dir.path().join("nope/keys.txt"));
        state.reread_keys();
        state.unpack();
        let text = state.report.as_ref().unwrap().text();
        assert!(text.contains("Keys and seeds"), "{text}");
        assert!(!text.contains("citrustool keys"), "{text}");
    }

    #[test]
    fn a_failed_build_shows_no_old_result() {
        let f = fixture();
        let mut state = state_at(&f, "project/");
        state.build();
        assert!(state.built.is_some());
        // the same output again, without Replace: the build fails
        state.build();
        assert!(state.built.is_none(), "no stale Built after a failure");
    }

    #[test]
    fn theme_switch_is_remembered() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("gui-theme");
        let mut state = GuiState::new(".".into(), None);
        state.theme_file = Some(file.clone());
        let mut harness = harness(state);
        harness.state_mut().sheet = Some(Sheet::Appearance);
        harness.run();
        harness.get_by_label("Dark").click();
        harness.run();
        assert_eq!(harness.state().theme, egui::ThemePreference::Dark);
        assert_eq!(harness.ctx.theme(), egui::Theme::Dark);
        assert_eq!(
            crate::theme::load_preference(&file).theme,
            egui::ThemePreference::Dark
        );
        harness.get_by_label("Light").click();
        harness.run();
        assert_eq!(harness.ctx.theme(), egui::Theme::Light);
    }

    #[test]
    fn the_seed_is_saved_with_the_theme() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("gui-theme");
        let mut state = GuiState::new(".".into(), None);
        state.theme_file = Some(file.clone());
        assert_eq!(state.seed, 0, "Lime by default");
        state.set_seed(3);
        let saved = crate::theme::load_preference(&file);
        assert_eq!(
            (saved.theme, saved.seed),
            (egui::ThemePreference::System, 3)
        );
        // a theme change keeps the seed
        state.set_theme(egui::ThemePreference::Light);
        let saved = crate::theme::load_preference(&file);
        assert_eq!((saved.theme, saved.seed), (egui::ThemePreference::Light, 3));
    }

    #[test]
    fn long_names_leave_room_for_the_report() {
        let f = fixture();
        let long = format!(
            "{}.txt",
            "a very long No-Intro style name (Europe) (En,Fr,De) ".repeat(4)
        );
        std::fs::write(f.dir.path().join(&long), b"x").unwrap();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Info (I)").click();
        harness.run();
        let row = harness.get_by_label(&long).rect();
        assert!(
            row.max.x <= 1100.0 * 0.4 + 1.0,
            "folder row reaches {}",
            row.max.x
        );
        for button in ["Copy", "Top", "Bottom"] {
            let rect = harness.get_by_label(button).rect();
            assert!(rect.max.x <= 1100.0, "{button} at {rect:?} is off-screen");
        }
    }

    #[test]
    fn notes_come_first() {
        let mut state = GuiState::new(".".into(), None);
        state.run_now = true;
        state.start("noting", |_| {
            citrustool::notes::note("note: from the action");
            Ok(citrustool::ops::Outcome {
                text: "done".into(),
                notes: Vec::new(),
                failure: None,
                summary: None,
            })
        });
        let report = state.report.as_ref().unwrap();
        assert_eq!(report.notes, ["note: from the action"]);
        assert_eq!(report.lines, ["done"]);
        let harness = harness(state);
        harness.get_by_label("note: from the action");
    }

    #[test]
    fn worker_panic_is_an_error_report() {
        let mut state = GuiState::new(".".into(), None);
        state.start("boom", |_| panic!("kaputt"));
        for _ in 0..2000 {
            state.tick();
            if state.running().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        match &state.report.as_ref().unwrap().result {
            ResultLine::Failed(text) => assert!(text.contains("kaputt"), "{text}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn huge_report_scrolls_to_its_end() {
        let mut state = GuiState::new(".".into(), None);
        state.run_now = true;
        let text: String = (0..70_000).map(|i| format!("line {i}\n")).collect();
        state.start("huge", move |_| {
            Ok(citrustool::ops::Outcome {
                text,
                notes: Vec::new(),
                failure: None,
                summary: None,
            })
        });
        let mut harness = harness(state);
        assert!(harness.query_by_label("line 69999").is_none());
        harness.get_by_label("Bottom").click();
        // the jump scrolls with an animation over a few frames
        harness.run_steps(20);
        harness.get_by_label("line 69999");
        let started = std::time::Instant::now();
        harness.step();
        assert!(started.elapsed() < std::time::Duration::from_millis(100));
    }

    #[test]
    fn closing_cancels_the_running_action() {
        let mut state = GuiState::new(".".into(), None);
        state.start("waiting", |cancel: &Cancel| {
            while !cancel.is_cancelled() {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            Err(citrus_core::build::BuildError::Cancelled.into())
        });
        assert!(!state.can_close());
        state.request_close();
        for _ in 0..2000 {
            state.tick();
            if state.can_close() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(state.can_close());
    }

    #[test]
    fn unpack_card_extracts_the_sample() {
        let f = fixture();
        // tall enough for the card beside the other steps
        let mut harness = harness_sized(
            state_at(&f, "game.cia"),
            0.25,
            eframe::egui::vec2(1100.0, 900.0),
        );
        let default = f.dir.path().join("game v2.3.0").display().to_string();
        assert_eq!(
            harness.get_by_label("Output").value().as_deref(),
            Some(default.as_str())
        );
        button(&harness, "Unpack").click();
        harness.run();
        assert!(f.dir.path().join("game v2.3.0/citrus.toml").exists());
        assert!(
            harness
                .query_all_by_label_contains("extracted")
                .next()
                .is_some()
        );
        assert_eq!(
            harness.state().listing.selected().unwrap().name,
            "game v2.3.0/"
        );
        assert!(matches!(harness.state().form, Some(Form::Build(_))));
    }

    #[test]
    fn console_target_builds_identically() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "project/"));
        // a project opens on its path; Build opens the card in step 3
        harness.get_by_label("Build (B)").click_accesskit();
        harness.run();
        harness.get_by_label("For the console").click_accesskit();
        harness.run();
        button(&harness, "Build").click_accesskit();
        harness.run();
        assert!(
            harness
                .query_all_by_label_contains("identical to the source")
                .next()
                .is_some()
        );
        assert!(
            std::fs::read(f.dir.path().join("project-build.cia")).unwrap()
                == std::fs::read(f.dir.path().join("game.cia")).unwrap()
        );
    }

    #[test]
    fn emulator_target_builds_unencrypted_and_says_what_next() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "project/"));
        // a project opens on its path; Build opens the card in step 3
        harness.get_by_label("Build (B)").click_accesskit();
        harness.run();
        button(&harness, "Build").click_accesskit();
        harness.run();
        let built = std::fs::read(f.dir.path().join("project-build.cia")).unwrap();
        assert!(built != std::fs::read(f.dir.path().join("game.cia")).unwrap());
        // the project stays selected, and its card ends the loop: the file and what to do next
        assert_eq!(harness.state().listing.selected().unwrap().name, "project/");
        harness.get_by_label("Built project-build.cia");
        harness.get_by_label(Target::Emulator.next_step());
        harness.get_by_label("Show in folder");
        harness.get_by_label(&f.dir.path().join("project-build.cia").display().to_string());
    }

    /// The fixture's project with one RomFS file edited, so it can become a mod.
    fn edited(f: &Fixture) {
        std::fs::write(f.dir.path().join("project/0000/romfs/a.txt"), b"edited").unwrap();
    }

    #[test]
    fn mod_target_shows_destinations() {
        let f = fixture();
        edited(&f);
        let settings_dir = tempfile::tempdir().unwrap();
        let mut state = state_at(&f, "project/");
        state.settings_file = Some(settings_dir.path().join("settings.toml"));
        let mut harness = harness(state);
        harness.get_by_label("As a mod (M)").click_accesskit();
        harness.run();
        // the top bar also has a "Folder" label: the destinations are the buttons
        let button = egui::accesskit::Role::Button;
        for label in ["AzaharPlus", "Folder", "SD card", "3DS (FTP)"] {
            harness.get_by_role_and_label(button, label);
        }
        harness.get_by_label("1 file will be sent");
        // without AzaharPlus the form starts on Folder; choosing another one is remembered
        harness
            .get_by_role_and_label(button, "AzaharPlus")
            .click_accesskit();
        harness.run();
        let saved =
            citrustool::front::settings::Settings::load(&settings_dir.path().join("settings.toml"));
        assert_eq!(
            saved.mod_destination,
            Some(citrustool::front::settings::ModDestination::Azahar)
        );
    }

    #[test]
    fn mod_to_azahar_runs_and_says_what_next() {
        let f = fixture();
        edited(&f);
        let az = tempfile::tempdir().unwrap();
        let mut state = state_at(&f, "project/");
        state.settings.azahar_dir = Some(az.path().to_path_buf());
        let mut harness = harness(state);
        harness.get_by_label("As a mod (M)").click_accesskit();
        harness.run();
        harness.get_by_label("AzaharPlus").click_accesskit();
        harness.run();
        button(&harness, "Send mod").click_accesskit();
        harness.run();
        let file = az.path().join("load/mods/0004000000ABC000/romfs/a.txt");
        assert_eq!(std::fs::read(file).unwrap(), b"edited");
        harness.get_by_label("Start the game in AzaharPlus; the mod is loaded automatically.");
    }

    /// `state` with the entry `name` selected and its form in step.
    fn select(state: &mut GuiState, name: &str) {
        state.listing.selected = state
            .listing
            .entries
            .iter()
            .position(|e| e.name == name)
            .unwrap();
        state.sync_form();
    }

    #[test]
    fn selection_sets_the_default_action() {
        use citrustool::front::actions::QuickAction;
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        state.sync_form();
        assert_eq!(state.action, Some(QuickAction::Unpack));
        // a project opens on its path with no card: step 2 holds its tools
        select(&mut state, "project/");
        assert_eq!(state.action, None);
        select(&mut state, "sub/");
        assert_eq!(state.action, None);
    }

    #[test]
    fn choosing_mod_and_back_to_build_restores_the_target() {
        use citrustool::front::actions::QuickAction;
        let f = fixture();
        let mut state = state_at(&f, "project/");
        state.sync_form();
        state.choose_action(QuickAction::Mod);
        assert!(matches!(&state.form, Some(Form::Build(r)) if r.target == Target::Mod));
        assert_eq!(state.action, Some(QuickAction::Mod));
        state.choose_action(QuickAction::Build);
        assert!(matches!(&state.form, Some(Form::Build(r)) if r.target == Target::Emulator));
    }

    #[test]
    fn info_action_runs_at_once() {
        use citrustool::front::actions::QuickAction;
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        state.sync_form();
        state.choose_action(QuickAction::Info);
        state.tick();
        assert!(state.report.is_some());
        assert_eq!(state.pane, crate::state::Pane::Report);
    }

    /// A CCI with data after its last partition, extracted into `card/` with a grown partition 7;
    /// returns where the tail starts and how long it is.
    fn grown_tail_project(f: &Fixture) -> (usize, u64) {
        use citrus_core::test_support::cci::{CciSpec, build_cci};
        let mut image = build_cci(&CciSpec::sample(
            &citrus_core::test_support::ncch::dummy_keys(),
        ));
        let start = image.len() - 0x10;
        image[start..].fill(0x5A);
        let cci = f.dir.path().join("card.3ds");
        std::fs::write(&cci, &image).unwrap();
        let project = f.dir.path().join("card");
        citrustool::ops::extract(
            &cci,
            &project,
            Some(&f.keys),
            false,
            &citrus_core::output::Cancel::default(),
        )
        .unwrap();
        let romfs = project.join("0007/romfs");
        let file = std::fs::read_dir(&romfs)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        std::fs::write(&file, vec![0u8; 0x8000]).unwrap();
        let used = citrus_core::reader::CciReader::open(&image[..])
            .unwrap()
            .header()
            .used_end() as usize;
        (used, (image.len() - used) as u64)
    }

    #[test]
    fn a_build_that_would_overwrite_the_tail_asks_and_builds_without_it() {
        let f = fixture();
        let (start, tail) = grown_tail_project(&f);
        let mut state = state_at(&f, "card/");
        state.sync_form();
        state.choose_action(citrustool::front::actions::QuickAction::Build);
        state.choose_target(Target::GameCard);
        state.run_form();
        state.tick();
        let ask = state.drop_tail_ask.clone().expect("a question");
        assert_eq!(ask.bytes, tail);
        let output = match &state.form {
            Some(Form::Build(r)) => r.output_in(f.dir.path()),
            _ => panic!("a build form"),
        };
        assert!(!output.exists());
        let mut h = harness(state);
        h.get_by_label_contains(&format!(
            "The data after the last partition ({tail} bytes) would be overwritten"
        ));
        h.get_by_label("Build without it").click_accesskit();
        h.run();
        h.state_mut().tick();
        h.run();
        assert!(h.state().drop_tail_ask.is_none());
        let built = std::fs::read(&output).unwrap();
        assert!(built.len() > start);
        assert!(
            matches!(&h.state().form, Some(Form::Build(r)) if !r.drop_cci_tail),
            "the yes counts for this build only"
        );
    }

    #[test]
    fn cancelling_the_tail_question_builds_nothing() {
        let f = fixture();
        grown_tail_project(&f);
        let mut state = state_at(&f, "card/");
        state.sync_form();
        state.choose_action(citrustool::front::actions::QuickAction::Build);
        state.choose_target(Target::GameCard);
        state.run_form();
        state.tick();
        assert!(state.drop_tail_ask.is_some());
        let mut h = harness(state);
        h.get_by_label("Cancel").click_accesskit();
        h.run();
        assert!(h.state().drop_tail_ask.is_none());
        let output = match &h.state().form {
            Some(Form::Build(r)) => r.output_in(f.dir.path()),
            _ => panic!("a build form"),
        };
        assert!(!output.exists());
    }

    #[test]
    fn confirm_belongs_to_its_project() {
        let f = fixture();
        edited(&f);
        let az = tempfile::tempdir().unwrap();
        let title = az.path().join("load/mods/0004000000ABC000");
        std::fs::create_dir_all(title.join("romfs")).unwrap();
        std::fs::write(title.join("romfs/x.bin"), b"theirs").unwrap();
        let mut state = state_at(&f, "project/");
        state.settings.azahar_dir = Some(az.path().to_path_buf());
        state.settings.mod_destination = Some(citrustool::front::settings::ModDestination::Azahar);
        state.sync_form();
        state.choose_action(citrustool::front::actions::QuickAction::Mod);
        state.run_primary();
        state.tick();
        let confirm = state.confirm.clone().expect("a question");
        assert_eq!(confirm.project, f.dir.path().join("project"));
        select(&mut state, "game.cia");
        state.confirm_replace();
        state.tick();
        assert!(title.join("romfs/x.bin").exists());
        assert!(state.confirm.is_none());
    }

    #[test]
    fn key_status_three_states() {
        use crate::state::KeyStatus;
        let f = fixture();
        let state = state_at(&f, "..");
        assert!(matches!(state.key_status(), KeyStatus::Ready(n) if n > 0));
        let dir = tempfile::tempdir().unwrap();
        let mut missing = GuiState::new(dir.path().into(), Some(dir.path().join("keys.txt")));
        missing.reread_keys();
        assert_eq!(missing.key_status(), KeyStatus::Missing);
        assert!(missing.first_start());
        std::fs::write(dir.path().join("keys.txt"), "garbage\n").unwrap();
        missing.reread_keys();
        assert_eq!(missing.key_status(), KeyStatus::Broken);
        assert!(!missing.first_start());
    }

    #[test]
    fn files_load_marks_the_edit() {
        use citrustool::front::files::FileState;
        let f = fixture();
        edited(&f);
        let mut state = state_at(&f, "project/");
        state.sync_form();
        state.choose_action(citrustool::front::actions::QuickAction::Files);
        state.tick();
        let view = state.files.as_ref().expect("files");
        assert_eq!(view.project, f.dir.path().join("project"));
        let romfs = view
            .tree
            .iter()
            .find(|n| n.name == "0000")
            .and_then(|n| n.children.iter().find(|n| n.name == "romfs"))
            .unwrap();
        let a = romfs.children.iter().find(|n| n.name == "a.txt").unwrap();
        assert_eq!(a.state, FileState::Changed);
    }

    /// The button labelled `label` (a card's title often repeats its button's label).
    fn button<'a>(harness: &'a Harness<'_, GuiState>, label: &'a str) -> egui_kittest::Node<'a> {
        harness.get_by_role_and_label(egui::accesskit::Role::Button, label)
    }

    /// The sidebar's quick-action buttons, by their accessible names.
    fn quick_labels(harness: &Harness<'_, GuiState>) -> Vec<String> {
        use egui_kittest::kittest::NodeT;
        harness
            .query_all_by_role(egui::accesskit::Role::Button)
            .filter_map(|node| node.accesskit_node().label())
            .filter(|label| label.ends_with(')') && label.contains(" ("))
            .collect()
    }

    #[test]
    fn quick_actions_per_selection() {
        use citrus_core::test_support::cia::{TicketSpec, build_ticket};
        let f = fixture();
        std::fs::write(f.dir.path().join("hello.elf"), sample_elf()).unwrap();
        std::fs::write(
            f.dir.path().join("code.lz"),
            citrus_core::test_support::BLZ_VECTOR,
        )
        .unwrap();
        let ticket = build_ticket(&TicketSpec {
            title_id: 0x0004_0000_0005_5E00,
            ticket_version: 0x10,
            common_key_index: 0,
            encrypted_title_key: [0x5A; 16],
            ticket_id: 0,
            device_id: 0,
            account_id: 0,
        });
        std::fs::write(f.dir.path().join("t.tik"), ticket).unwrap();
        for (name, expected) in [
            (
                "game.cia",
                &[
                    "Unpack (X)",
                    "Info (I)",
                    "Verify (V)",
                    "Send to 3DS (T)",
                    "Code for Ghidra (E)",
                ][..],
            ),
            (
                "project/",
                &[
                    "Build (B)",
                    "As a mod (M)",
                    "Files (F)",
                    "Text (W)",
                    "Textures (G)",
                    "Audio (A)",
                    "Models (D)",
                    "Archives (R)",
                    "Code for Ghidra (E)",
                    "Info (I)",
                ][..],
            ),
            ("hello.elf", &["New project (N)"][..]),
            ("code.lz", &["Decompress (X)"][..]),
            ("t.tik", &["Info (I)", "Verify (V)"][..]),
            ("sub/", &[][..]),
        ] {
            let harness = harness(state_at(&f, name));
            // each action is a button in its step, so the order follows the steps
            let mut found = quick_labels(&harness);
            found.sort();
            let mut expected = expected.to_vec();
            expected.sort();
            assert_eq!(found, expected, "{name}");
        }
    }

    #[test]
    fn choosing_an_action_switches_the_editor() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "project/"));
        // the target rows of step 3 stay; the card below them follows the action
        harness.get_by_label("As a mod (M)").click_accesskit();
        harness.run();
        harness.get_by_label("AzaharPlus");
        harness.get_by_label("For the console");
        harness.get_by_label("Build (B)").click_accesskit();
        harness.run();
        assert!(harness.query_by_label("AzaharPlus").is_none());
        // the build card's own primary button
        harness.get_by_role_and_label(egui::accesskit::Role::Button, "Build");
    }

    #[test]
    fn letters_choose_and_ctrl_enter_runs_the_primary_action() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.key_press(egui::Key::X);
        harness.run();
        assert!(
            !f.dir.path().join("game v2.3.0").exists(),
            "a letter only chooses"
        );
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
        harness.run();
        assert!(f.dir.path().join("game v2.3.0/citrus.toml").exists());
    }

    #[test]
    fn send_without_console_points_at_the_menu() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Send to 3DS (T)").click_accesskit();
        harness.run();
        harness.get_by_label_contains("Set the console address");
        harness
            .get_by_label("Open Console settings")
            .click_accesskit();
        harness.run();
        assert_eq!(harness.state().sheet, Some(Sheet::Console));
    }

    #[test]
    fn replace_question_is_inline_and_stays_with_its_project() {
        let f = fixture();
        edited(&f);
        let az = tempfile::tempdir().unwrap();
        let title = az.path().join("load/mods/0004000000ABC000");
        std::fs::create_dir_all(title.join("romfs")).unwrap();
        std::fs::write(title.join("romfs/x.bin"), b"theirs").unwrap();
        let mut state = state_at(&f, "project/");
        state.settings.azahar_dir = Some(az.path().to_path_buf());
        state.settings.mod_destination = Some(citrustool::front::settings::ModDestination::Azahar);
        let mut harness = harness(state);
        harness.get_by_label("As a mod (M)").click_accesskit();
        harness.run();
        harness.get_by_label("Send mod").click_accesskit();
        harness.run();
        harness.get_by_label_contains("did not write");
        harness.get_by_label("Replace");
        let state = harness.state_mut();
        let at = state
            .listing
            .entries
            .iter()
            .position(|e| e.name == "game.cia")
            .unwrap();
        state.listing.selected = at;
        harness.run();
        assert!(harness.query_by_label_contains("did not write").is_none());
        assert!(harness.query_by_label("Replace").is_none());
    }

    #[test]
    fn letters_type_into_fields() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Output").focus();
        harness.run();
        harness.key_press(egui::Key::B);
        harness.key_press(egui::Key::I);
        harness.run();
        assert_eq!(
            harness.state().action,
            Some(citrustool::front::actions::QuickAction::Unpack)
        );
        assert!(harness.state().report.is_none());
    }

    #[test]
    fn first_start_view_without_keys() {
        let f = fixture();
        let dir = tempfile::tempdir().unwrap();
        let mut state = state_at(&f, "game.cia");
        state.keys = Some(dir.path().join("keys.txt"));
        state.reread_keys();
        let harness = harness(state);
        harness.get_by_label("Set up your keys");
        harness.get_by_label("Use console dump…");
        harness.get_by_label("Unpack (X)");
    }

    #[test]
    fn files_view_lists_the_edit() {
        let f = fixture();
        edited(&f);
        let mut harness = harness(state_at(&f, "project/"));
        harness.get_by_label("Files (F)").click();
        harness.run();
        harness.get_by_label("a.txt");
        harness.get_by_label("changed");
        // the header and the status line both say it
        assert!(
            harness
                .query_all_by_label_contains("1 file changed since unpacking")
                .next()
                .is_some()
        );
        harness.get_by_label("a.txt").click();
        harness.run();
        // a text file of its own opens in CitrusTool-Text
        assert!(harness.query_by_label_contains("Plain text, UTF").is_some());
    }

    #[test]
    fn show_only_changes_filters() {
        let f = fixture();
        edited(&f);
        let mut harness = harness(state_at(&f, "project/"));
        harness.get_by_label("Files (F)").click();
        harness.run();
        harness.get_by_label("Z.bin");
        harness.get_by_label("Only changes").click();
        harness.run();
        assert!(harness.query_by_label("Z.bin").is_none());
        harness.get_by_label("a.txt");
    }

    #[test]
    fn files_result_for_another_project_is_not_shown() {
        let f = fixture();
        edited(&f);
        citrustool::ops::extract(
            &f.dir.path().join("game.cia"),
            &f.dir.path().join("second"),
            Some(&f.keys),
            false,
            &Cancel::default(),
        )
        .unwrap();
        let mut state = state_at(&f, "project/");
        state.sync_form();
        state.choose_action(citrustool::front::actions::QuickAction::Files);
        state.tick();
        assert!(state.files.is_some());
        select(&mut state, "second/");
        state.choose_action(citrustool::front::actions::QuickAction::Files);
        let harness = harness(state);
        // the second project is unchanged: its folders stay closed and nothing is marked
        assert!(harness.query_by_label("changed").is_none());
        harness.get_by_label("0000");
        assert_eq!(
            harness.state().files.as_ref().unwrap().project,
            f.dir.path().join("second")
        );
    }

    /// `state` on the project with a foreign mod in AzaharPlus, after Send mod asked to replace it.
    fn asked_to_replace(f: &Fixture, az: &std::path::Path) -> GuiState {
        edited(f);
        let title = az.join("load/mods/0004000000ABC000");
        std::fs::create_dir_all(title.join("romfs")).unwrap();
        std::fs::write(title.join("romfs/x.bin"), b"theirs").unwrap();
        let mut state = state_at(f, "project/");
        state.settings.azahar_dir = Some(az.to_path_buf());
        state.settings.mod_destination = Some(citrustool::front::settings::ModDestination::Azahar);
        state.sync_form();
        state.choose_action(citrustool::front::actions::QuickAction::Mod);
        state.run_primary();
        state.tick();
        assert!(state.confirm.is_some(), "a question");
        state
    }

    #[test]
    fn a_replace_answer_never_applies_to_another_destination() {
        let f = fixture();
        let az = tempfile::tempdir().unwrap();
        let mut state = asked_to_replace(&f, az.path());
        // another folder that also holds a mod CitrusTool did not write
        let other = f.dir.path().join("mods");
        let foreign = other.join("luma/titles/0004000000ABC000/romfs");
        std::fs::create_dir_all(&foreign).unwrap();
        std::fs::write(foreign.join("y.bin"), b"theirs").unwrap();
        state.choose_destination(citrustool::front::settings::ModDestination::Folder);
        if let Some(Form::Build(request)) = &mut state.form {
            request.output = other.display().to_string();
            request.edited = true;
        }
        assert!(
            state.confirm.is_none(),
            "a new destination drops the question"
        );
        state.confirm_replace();
        state.tick();
        assert!(foreign.join("y.bin").exists());
    }

    #[test]
    fn another_selection_drops_the_question_and_keys_work() {
        let f = fixture();
        let az = tempfile::tempdir().unwrap();
        let state = asked_to_replace(&f, az.path());
        let mut harness = harness(state);
        let state = harness.state_mut();
        let at = state
            .listing
            .entries
            .iter()
            .position(|e| e.name == "game.cia")
            .unwrap();
        state.listing.selected = at;
        harness.run();
        assert!(harness.state().confirm.is_none());
        harness.key_press(egui::Key::ArrowUp);
        harness.run();
        assert_eq!(harness.state().listing.selected, at - 1);
    }

    #[test]
    fn a_failed_files_read_waits_for_refresh() {
        let f = fixture();
        let mut state = state_at(&f, "project/");
        state.sync_form();
        // the project's blobs are gone: reading its files fails
        std::fs::remove_dir_all(f.dir.path().join("project/.citrus")).unwrap();
        state.choose_action(citrustool::front::actions::QuickAction::Files);
        state.tick();
        let mut harness = harness(state);
        harness.run();
        harness.get_by_label_contains("Refresh to read again");
        assert!(
            harness
                .query_by_label_contains("Reading the project's files")
                .is_none()
        );
    }

    #[test]
    fn enter_on_a_focused_button_does_not_open_the_folder() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "project/"));
        harness.get_by_label("Files (F)").focus();
        harness.run();
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert_eq!(harness.state().listing.dir, f.dir.path());
        assert_eq!(
            harness.state().action,
            Some(citrustool::front::actions::QuickAction::Files)
        );
    }

    #[test]
    fn ctrl_enter_right_after_a_switch_acts_on_the_new_selection() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "project/"));
        let state = harness.state_mut();
        let at = state
            .listing
            .entries
            .iter()
            .position(|e| e.name == "game.cia")
            .unwrap();
        state.listing.selected = at;
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
        harness.run();
        assert!(!f.dir.path().join("project-build.cia").exists());
        assert!(f.dir.path().join("game v2.3.0/citrus.toml").exists());
    }

    #[test]
    fn a_card_job_ending_for_another_item_leaves_the_view_alone() {
        let f = fixture();
        // the build fails: its output exists and Replace is off
        std::fs::write(f.dir.path().join("project-build.cia"), b"old").unwrap();
        let mut state = state_at(&f, "project/");
        state.run_now = false;
        state.sync_form();
        state.choose_action(citrustool::front::actions::QuickAction::Build);
        state.run_primary();
        assert!(state.running().is_some());
        select(&mut state, "game.cia");
        for _ in 0..2000 {
            state.tick();
            if state.running().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(matches!(state.status, Some(Status::Error(_))));
        assert_eq!(
            state.pane,
            crate::state::Pane::Job,
            "game.cia keeps its editor"
        );
        assert_eq!(
            state.report.as_ref().and_then(|r| r.subject.clone()),
            Some(f.dir.path().join("project"))
        );
    }

    #[test]
    fn refresh_keeps_the_view_and_projects_keep_their_own() {
        let f = fixture();
        edited(&f);
        citrustool::ops::extract(
            &f.dir.path().join("game.cia"),
            &f.dir.path().join("second"),
            Some(&f.keys),
            false,
            &Cancel::default(),
        )
        .unwrap();
        let mut state = state_at(&f, "project/");
        state.sync_form();
        state.choose_action(citrustool::front::actions::QuickAction::Files);
        state.tick();
        state.files.as_mut().unwrap().only_changes = true;
        state.refresh_files();
        state.tick();
        assert!(
            state.files.as_ref().unwrap().only_changes,
            "Refresh keeps the filter"
        );
        select(&mut state, "second/");
        state.choose_action(citrustool::front::actions::QuickAction::Files);
        state.tick();
        select(&mut state, "project/");
        state.choose_action(citrustool::front::actions::QuickAction::Files);
        state.tick();
        let view = state.files.as_ref().unwrap();
        assert_eq!(view.project, f.dir.path().join("project"));
        assert!(view.only_changes, "the project's own view came back");
    }

    fn search_focused(h: &Harness<'_, GuiState>) -> bool {
        h.get_by_label("Search").is_focused()
    }

    /// Focuses the search and types `text` into it.
    fn search_for(h: &mut Harness<'static, GuiState>, text: &str) {
        h.get_by_label("Search").focus();
        h.run();
        h.get_by_label("Search").type_text(text);
        h.run();
    }

    #[test]
    fn search_finds_titles_and_actions() {
        let f = fixture();
        let state = state_at(&f, "game.cia");
        let name_at = |s: &GuiState, hit: &Hit| match hit {
            Hit::Entry(i) => s.listing.entries[*i].name.clone(),
            Hit::Action(a) => a.label().to_string(),
            Hit::File(path) => path.clone(),
        };
        for query in ["GAME.cia", "game.cia"] {
            let hits = crate::state::search_hits(&state, query);
            assert!(
                hits.iter().any(|h| name_at(&state, h) == "game.cia"),
                "{query}"
            );
        }
        let hits = crate::state::search_hits(&state, "unpa");
        assert!(hits.contains(&Hit::Action(
            citrustool::front::actions::QuickAction::Unpack
        )));
        let all = crate::state::search_hits(&state, "e");
        assert!(all.len() <= crate::state::MAX_HITS);
        let first_action = all.iter().position(|h| matches!(h, Hit::Action(_)));
        let last_entry = all.iter().rposition(|h| matches!(h, Hit::Entry(_)));
        if let (Some(a), Some(e)) = (first_action, last_entry) {
            assert!(e < a, "titles come first");
        }
        assert!(crate::state::search_hits(&state, "").is_empty());
    }

    #[test]
    fn ctrl_k_focuses_the_search() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        assert!(!search_focused(&harness));
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
        harness.run();
        assert!(search_focused(&harness));
    }

    #[test]
    fn enter_on_a_title_selects_it() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        search_for(&mut harness, "keys/");
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert_eq!(harness.state().listing.selected().unwrap().name, "keys/");
        assert!(harness.state().search.text.is_empty());
    }

    #[test]
    fn enter_on_an_action_chooses_it_without_running() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.state_mut().action = None;
        search_for(&mut harness, "unpack");
        let hits = crate::state::search_hits(harness.state(), "unpack");
        assert_eq!(
            hits.last(),
            Some(&Hit::Action(
                citrustool::front::actions::QuickAction::Unpack
            ))
        );
        for _ in 1..hits.len() {
            harness.key_press(egui::Key::ArrowDown);
        }
        harness.run();
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert_eq!(
            harness.state().action,
            Some(citrustool::front::actions::QuickAction::Unpack)
        );
        assert!(!harness.state().is_busy());
    }

    #[test]
    fn ctrl_k_leaves_the_path_text_alone_and_moves_focus() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Folder path").focus();
        harness.run();
        // egui binds Ctrl K to "delete to the end of the paragraph": put the caret at the start
        harness.key_press(egui::Key::Home);
        harness.run();
        let before = harness.state().path_input.clone();
        assert!(!before.is_empty());
        // as on Linux and Windows: Ctrl is both ctrl and command
        let ctrl = egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        harness.key_press_modifiers(ctrl, egui::Key::K);
        // read before the next frame: once the path field loses focus it resets its text anyway
        assert_eq!(harness.state().path_input, before);
        harness.run();
        assert!(search_focused(&harness));
    }

    #[test]
    fn ctrl_k_in_the_search_keeps_its_text() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        search_for(&mut harness, "abc");
        // egui binds Ctrl K to "delete to the end of the paragraph": caret at the start
        harness.key_press(egui::Key::Home);
        harness.run();
        let ctrl = egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        harness.key_press_modifiers(ctrl, egui::Key::K);
        harness.run();
        assert_eq!(harness.state().search.text, "abc");
        assert!(search_focused(&harness));
    }

    #[test]
    fn a_click_on_a_title_hit_selects_it() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        search_for(&mut harness, "keys/");
        harness.get_by_label("Search result: keys/").click();
        harness.run();
        assert_eq!(harness.state().listing.selected().unwrap().name, "keys/");
    }

    #[test]
    fn the_cursor_stays_inside_a_shrinking_hit_list() {
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        let before = crate::state::search_hits(&state, "i");
        assert!(before.len() > 1);
        state.search.text = "i".into();
        state.search.open = true;
        state.search.cursor = before.len() - 1;
        let notes = state
            .listing
            .entries
            .iter()
            .position(|e| e.name == "notes.txt")
            .unwrap();
        let mut harness = harness(state);
        // another selection offers other quick actions: the list shrinks, the text stays
        harness.state_mut().select_entry(notes);
        harness.run();
        let after = crate::state::search_hits(harness.state(), "i");
        assert!(after.len() < before.len());
        assert!(harness.state().search.cursor < after.len().max(1));
    }

    #[test]
    fn escape_closes_an_open_search_without_focus() {
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        state.search.text = "game".into();
        state.search.open = true;
        let mut harness = harness(state);
        assert!(!search_focused(&harness));
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert!(!harness.state().search.open);
    }

    #[test]
    fn another_widget_taking_focus_closes_the_search() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        search_for(&mut harness, "game");
        assert!(harness.state().search.open);
        harness.get_by_label("Folder path").focus();
        harness.run();
        assert!(!harness.state().search.open);
    }

    #[test]
    fn tab_closes_the_search() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        search_for(&mut harness, "game");
        harness.key_press(egui::Key::Tab);
        // the very frame of the press: the popup is closed and the focus has moved on
        harness.step();
        assert!(!harness.state().search.open);
        harness.run();
        // the next widget in the tab order holds the focus: the key status
        assert!(harness.get_by_label_contains("Keys ready").is_focused());
    }

    #[test]
    fn escape_closing_the_search_leaves_the_pane_alone() {
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        state.sync_form();
        state.choose_action(citrustool::front::actions::QuickAction::Info);
        state.tick();
        assert_eq!(state.pane, crate::state::Pane::Report);
        state.search.text = "game".into();
        state.search.open = true;
        let mut harness = harness(state);
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert!(!harness.state().search.open);
        assert_eq!(harness.state().pane, crate::state::Pane::Report);
    }

    #[test]
    fn ctrl_k_is_spent_while_a_sheet_is_open() {
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        state.sheet = Some(Sheet::Console);
        state.settings.console = Some("10.0.0.5".into());
        let mut harness = harness(state);
        harness.get_by_label("Address").focus();
        harness.run();
        harness.key_press(egui::Key::Home);
        harness.run();
        let ctrl = egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        harness.key_press_modifiers(ctrl, egui::Key::K);
        harness.run();
        assert_eq!(
            harness.state().settings.console.as_deref(),
            Some("10.0.0.5")
        );
        assert!(!search_focused(&harness));
    }

    #[test]
    fn escape_closes_the_search() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        search_for(&mut harness, "game");
        assert!(harness.state().search.open);
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert!(!harness.state().search.open);
        assert!(harness.state().search.text.is_empty());
        assert!(!search_focused(&harness));
    }

    #[test]
    fn letter_keys_do_nothing_while_searching() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.state_mut().action = None;
        search_for(&mut harness, "b");
        assert_eq!(harness.state().search.text, "b");
        assert_eq!(harness.state().action, None);
    }

    #[test]
    fn tab_goes_from_the_path_to_open_folder() {
        use egui_kittest::kittest::NodeT;
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Folder path").focus();
        harness.run();
        harness.key_press(egui::Key::Tab);
        harness.run();
        let focused = harness
            .query_all_by_role(egui::accesskit::Role::Button)
            .find(|node| node.is_focused())
            .and_then(|node| node.accesskit_node().label());
        assert_eq!(focused.as_deref(), Some("Open folder"));
    }

    #[test]
    fn every_quick_action_has_an_icon() {
        use citrustool::front::actions::QuickAction::*;
        for action in [
            Unpack, Info, Verify, Send, Elf, Build, Mod, Files, New, Decompress,
        ] {
            let shapes = sidebar::icon(
                action,
                egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(16.0, 16.0)),
                egui::Color32::GRAY,
            );
            assert!(!shapes.is_empty(), "{action:?}");
        }
    }

    #[test]
    fn shortcuts_and_about_are_complete() {
        assert!(menu::SHORTCUTS.iter().any(|(keys, _)| *keys == "K"));
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        state.sheet = Some(Sheet::About);
        let harness = harness(state);
        harness.get_by_label_contains("Licence");
        let harness = super::tests::harness(state_at(&f, "game.cia"));
        harness.get_by_label_contains("K key details");
    }

    #[test]
    fn letters_with_ctrl_do_nothing() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::V);
        harness.run();
        assert!(harness.state().report.is_none());
        assert_eq!(
            harness.state().action,
            Some(citrustool::front::actions::QuickAction::Unpack)
        );
    }

    #[test]
    fn a_built_cia_offers_send_in_its_step() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "project/"));
        // a project opens on its path; Build opens the card in step 3
        harness.get_by_label("Build (B)").click_accesskit();
        harness.run();
        assert!(harness.query_by_label("Send to 3DS (T)").is_none());
        button(&harness, "Build").click_accesskit();
        harness.run();
        harness.get_by_label("Send to 3DS (T)").click_accesskit();
        harness.run();
        assert_eq!(
            harness.state().action,
            Some(citrustool::front::actions::QuickAction::Send)
        );
    }

    #[test]
    fn a_send_keeps_the_build_result() {
        let f = fixture();
        let console = citrustool::deliver::testing::FakeFtpd::start();
        let (host, port) = console.addr.rsplit_once(':').unwrap();
        let mut state = state_at(&f, "project/");
        state.settings.console = Some(host.to_string());
        state.settings.ftp_port = port.parse().unwrap();
        state.sync_form();
        state.choose_action(citrustool::front::actions::QuickAction::Build);
        state.run_primary();
        state.tick();
        assert!(state.built.is_some());
        state.send(citrustool::front::guide::SendChoice::FtpToSd);
        state.tick();
        assert!(console.root.path().join("cias/project-build.cia").is_file());
        assert!(state.built.is_some(), "the result card stays after sending");
    }

    #[test]
    fn build_targets_are_read_once_per_selection() {
        let f = fixture();
        let mut state = state_at(&f, "project/");
        state.sync_form();
        assert_eq!(
            state.targets,
            [
                Target::Emulator,
                Target::Console,
                Target::GameCard,
                Target::Mod
            ]
        );
    }

    #[test]
    fn ftp_port_zero_is_not_saved() {
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        state.sheet = Some(Sheet::Console);
        let mut harness = harness(state);
        harness.get_by_label("FTP port").focus();
        harness.run();
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        harness.get_by_label("FTP port").type_text("0");
        harness.run();
        assert_eq!(harness.state().settings.ftp_port, 5000);
    }

    #[test]
    fn key_export_never_overwrites_the_key_file_it_reads() {
        let f = fixture();
        let before = std::fs::read(&f.keys).unwrap();
        let mut state = state_at(&f, "..");
        state.export_keys(f.keys.clone(), citrustool::keys_cmd::ExportFormat::Legacy);
        assert!(matches!(state.setup_result, Some(Status::Error(_))));
        assert_eq!(std::fs::read(&f.keys).unwrap(), before);
    }

    #[test]
    fn a_missing_icon_fails_with_the_cli_message() {
        let f = fixture();
        std::fs::write(f.dir.path().join("hello.elf"), sample_elf()).unwrap();
        let mut state = state_at(&f, "hello.elf");
        state.sync_form();
        if let Some(Form::New(request)) = &mut state.form {
            request.icon = "missing.smdh".into();
        }
        state.run_primary();
        state.tick();
        assert!(!f.dir.path().join("hello").exists());
        let text = state.report.as_ref().unwrap().text();
        assert!(text.contains("cannot read the icon"), "{text}");
    }

    #[test]
    fn foreign_mod_asks_before_replacing() {
        let f = fixture();
        edited(&f);
        let az = tempfile::tempdir().unwrap();
        let title = az.path().join("load/mods/0004000000ABC000");
        std::fs::create_dir_all(title.join("romfs")).unwrap();
        std::fs::write(title.join("romfs/x.bin"), b"theirs").unwrap();
        let mut state = state_at(&f, "project/");
        state.settings.azahar_dir = Some(az.path().to_path_buf());
        state.settings.mod_destination = Some(citrustool::front::settings::ModDestination::Azahar);
        let mut harness = harness(state);
        harness.get_by_label("As a mod (M)").click_accesskit();
        harness.run();
        button(&harness, "Send mod").click_accesskit();
        harness.run();
        harness.get_by_label_contains("did not write");
        assert!(title.join("romfs/x.bin").exists());
        harness.get_by_label("Replace").click_accesskit();
        harness.run();
        assert!(!title.join("romfs/x.bin").exists());
        assert!(title.join("romfs/a.txt").exists());
    }

    #[test]
    fn a_ticked_replace_still_asks_before_replacing_a_foreign_mod() {
        let f = fixture();
        edited(&f);
        let az = tempfile::tempdir().unwrap();
        let title = az.path().join("load/mods/0004000000ABC000");
        std::fs::create_dir_all(title.join("romfs")).unwrap();
        std::fs::write(title.join("romfs/x.bin"), b"theirs").unwrap();
        let mut state = state_at(&f, "project/");
        state.settings.azahar_dir = Some(az.path().to_path_buf());
        state.settings.mod_destination = Some(citrustool::front::settings::ModDestination::Azahar);
        let mut harness = harness(state);
        harness.get_by_label("As a mod (M)").click_accesskit();
        harness.run();
        if let Some(Form::Build(request)) = &mut harness.state_mut().form {
            request.replace = true;
        }
        button(&harness, "Send mod").click_accesskit();
        harness.run();
        assert!(title.join("romfs/x.bin").exists());
        harness.get_by_label_contains("did not write");
    }

    #[test]
    fn a_drop_while_asking_does_not_change_what_replace_runs() {
        let f = fixture();
        edited(&f);
        let az = tempfile::tempdir().unwrap();
        let title = az.path().join("load/mods/0004000000ABC000");
        std::fs::create_dir_all(title.join("romfs")).unwrap();
        std::fs::write(title.join("romfs/x.bin"), b"theirs").unwrap();
        let mut state = state_at(&f, "project/");
        state.settings.azahar_dir = Some(az.path().to_path_buf());
        state.settings.mod_destination = Some(citrustool::front::settings::ModDestination::Azahar);
        let mut harness = harness(state);
        harness.get_by_label("As a mod (M)").click_accesskit();
        harness.run();
        button(&harness, "Send mod").click_accesskit();
        harness.run();
        harness.get_by_label_contains("did not write");
        let game = f.dir.path().join("game.cia");
        harness.state_mut().drop_path(&game);
        harness.run();
        harness.get_by_label("Replace").click_accesskit();
        harness.run();
        assert!(title.join("romfs/a.txt").exists());
        assert!(!f.dir.path().join("project-build.cia").exists());
    }

    #[test]
    fn send_is_disabled_without_console() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "project/"));
        // a project opens on its path; Build opens the card in step 3
        harness.get_by_label("Build (B)").click_accesskit();
        harness.run();
        button(&harness, "Build").click_accesskit();
        harness.run();
        button(&harness, "Send to 3DS");
        harness.get_by_label_contains("Set the console address in the CitrusTool menu");
    }

    #[test]
    fn send_over_ftp_from_the_result() {
        let f = fixture();
        let console = citrustool::deliver::testing::FakeFtpd::start();
        let (host, port) = console.addr.rsplit_once(':').unwrap();
        let mut state = state_at(&f, "project/");
        state.settings.console = Some(host.to_string());
        state.settings.ftp_port = port.parse().unwrap();
        let mut harness = harness(state);
        // the glass frames take room; the Send card has to fit without scrolling
        harness.set_size(eframe::egui::vec2(1100.0, 900.0));
        harness.run();
        harness.get_by_label("Build (B)").click_accesskit();
        harness.run();
        button(&harness, "Build").click_accesskit();
        harness.run();
        button(&harness, "Send to 3DS").click_accesskit();
        harness.run();
        harness.get_by_label("Copy to SD card (FTP)");
        button(&harness, "Send").click_accesskit();
        harness.run();
        harness.get_by_label_contains("sent project-build.cia to");
        assert!(console.root.path().join("cias/project-build.cia").is_file());
    }

    #[test]
    fn a_cia_in_the_list_can_be_sent_too() {
        let f = fixture();
        let harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Send to 3DS (T)");
    }

    #[test]
    fn export_code_for_ghidra() {
        use citrus_core::test_support::cia::{CiaSpec, build_cia};
        use citrus_core::test_support::ncch::{NcchSpec, build_ncch_spec, dummy_keys};
        let f = fixture();
        // a title whose code fills its ExHeader code set: 0x10 text, 2 rodata and 1 data pages
        let keys = dummy_keys();
        let mut cxi = NcchSpec::sample_cxi_with_romfs(false);
        cxi.exefs_files[0].1 = (0..0x13000u32).map(|i| (i * 7) as u8).collect();
        let mut spec = CiaSpec::sample_with_romfs(&keys, false);
        spec.contents[0].data = build_ncch_spec(&cxi, &keys);
        let cia = f.dir.path().join("full.cia");
        std::fs::write(&cia, build_cia(&spec, &keys)).unwrap();
        citrustool::ops::extract(
            &cia,
            &f.dir.path().join("code"),
            Some(&f.keys),
            false,
            &citrus_core::output::Cancel::default(),
        )
        .unwrap();
        let mut harness = harness(state_at(&f, "code/"));
        harness
            .get_by_label("Code for Ghidra (E)")
            .click_accesskit();
        harness.run();
        button(&harness, "Export").click_accesskit();
        harness.run();
        assert!(f.dir.path().join("code.elf").is_file());
        harness.get_by_label_contains("Import it in Ghidra");
    }

    #[test]
    fn setup_shows_console_and_emulator() {
        let f = fixture();
        let settings_dir = tempfile::tempdir().unwrap();
        let mut state = state_at(&f, "..");
        state.settings_file = Some(settings_dir.path().join("settings.toml"));
        state.sheet = Some(Sheet::Emulator);
        let harness = harness(state);
        harness.get_by_label("Choose folder…");
        let mut state = state_at(&f, "..");
        state.settings_file = Some(settings_dir.path().join("settings.toml"));
        state.sheet = Some(Sheet::Console);
        let mut harness = super::tests::harness(state);
        harness.get_by_label("Console");
        harness.get_by_label("Test connection");
        let state = harness.state_mut();
        state.settings.console = Some("192.168.1.30".into());
        state.save_settings();
        let saved =
            citrustool::front::settings::Settings::load(&settings_dir.path().join("settings.toml"));
        assert_eq!(saved.console.as_deref(), Some("192.168.1.30"));
    }

    use citrustool::front::testing::{full_code_cia, sample_elf};

    #[test]
    fn elf_shows_the_new_project_card() {
        let f = fixture();
        std::fs::write(f.dir.path().join("hello.elf"), sample_elf()).unwrap();
        let mut harness = harness(state_at(&f, "hello.elf"));
        for label in [
            "Output",
            "Name",
            "Icon",
            "Banner",
            "RomFS folder",
            "Create project",
        ] {
            harness.get_by_label(label);
        }
        harness.get_by_label("Advanced").click_accesskit();
        harness.run();
        for label in ["Title ID", "Product code", "Stack size", "Logo"] {
            harness.get_by_label(label);
        }
    }

    #[test]
    fn create_project_makes_and_selects_it() {
        let f = fixture();
        std::fs::write(f.dir.path().join("hello.elf"), sample_elf()).unwrap();
        let mut harness = harness(state_at(&f, "hello.elf"));
        harness.get_by_label("Create project").click_accesskit();
        harness.run();
        assert!(f.dir.path().join("hello/citrus.toml").is_file());
        assert_eq!(harness.state().listing.selected().unwrap().name, "hello/");
        harness.get_by_label("Created hello");
        harness.get_by_label(citrustool::front::guide::new_next_step());
    }

    #[test]
    fn a_bad_elf_says_why_and_writes_nothing() {
        let f = fixture();
        let mut header = vec![0u8; 52];
        header[..4].copy_from_slice(b"\x7fELF");
        header[4] = 1;
        header[5] = 1;
        header[0x12] = 40;
        std::fs::write(f.dir.path().join("bad.elf"), header).unwrap();
        let mut harness = harness(state_at(&f, "bad.elf"));
        harness.get_by_label("Create project").click_accesskit();
        harness.run();
        assert!(!f.dir.path().join("bad").exists());
        assert!(matches!(harness.state().status, Some(Status::Error(_))));
    }

    #[test]
    fn compressed_code_decompresses() {
        let f = fixture();
        std::fs::write(
            f.dir.path().join("code.lz"),
            citrus_core::test_support::BLZ_VECTOR,
        )
        .unwrap();
        let mut harness = harness(state_at(&f, "code.lz"));
        harness.get_by_label("Decompress").click_accesskit();
        harness.run();
        assert!(f.dir.path().join("code-decompressed.bin").is_file());
        // the result block and the status bar both say it
        assert!(
            harness
                .query_all_by_label_contains("decompressed ")
                .next()
                .is_some()
        );
    }

    #[test]
    fn a_cia_exports_code_for_ghidra() {
        let f = fixture();
        full_code_cia(f.dir.path(), "full.cia");
        let mut harness = harness(state_at(&f, "full.cia"));
        harness
            .get_by_label("Code for Ghidra (E)")
            .click_accesskit();
        harness.run();
        button(&harness, "Export").click_accesskit();
        harness.run();
        assert!(f.dir.path().join("full.elf").is_file());
        harness.get_by_label_contains("Import it in Ghidra");
    }

    #[test]
    fn inspect_only_files_have_no_unpack() {
        use citrus_core::test_support::cia::{TicketSpec, build_ticket};
        let f = fixture();
        let ticket = build_ticket(&TicketSpec {
            title_id: 0x0004_0000_0005_5E00,
            ticket_version: 0x10,
            common_key_index: 0,
            encrypted_title_key: [0x5A; 16],
            ticket_id: 0,
            device_id: 0,
            account_id: 0,
        });
        std::fs::write(f.dir.path().join("t.tik"), ticket).unwrap();
        let harness = harness(state_at(&f, "t.tik"));
        harness.get_by_label(citrustool::front::guide::INSPECT_ONLY);
        assert!(harness.query_by_label("Unpack").is_none());
        harness.get_by_label("Info");
    }

    #[test]
    fn jobs_pass_only_a_key_file_the_user_gave() {
        // the app's default key file may not exist; like the CLI, a job then reads it only if it
        // is there, and unencrypted titles work without it
        let mut state = GuiState::new(std::env::temp_dir(), None);
        state.default_keys = true;
        assert!(
            state.key_file().is_some(),
            "Setup still shows the default key file"
        );
        assert_eq!(state.job_key_file(), None);
        let given = std::path::PathBuf::from("/given/keys.txt");
        let state = GuiState::new(std::env::temp_dir(), Some(given.clone()));
        assert_eq!(state.job_key_file(), Some(given));
    }

    #[test]
    fn a_new_card_shows_only_its_own_result() {
        let f = fixture();
        std::fs::write(f.dir.path().join("a.elf"), sample_elf()).unwrap();
        std::fs::write(f.dir.path().join("b.elf"), sample_elf()).unwrap();
        let mut harness = harness(state_at(&f, "a.elf"));
        harness.get_by_label("Create project").click_accesskit();
        harness.run();
        harness.get_by_label("Created a");
        let state = harness.state_mut();
        state.listing.selected = state
            .listing
            .entries
            .iter()
            .position(|e| e.name == "b.elf")
            .unwrap();
        harness.run();
        assert!(harness.query_by_label("Created a").is_none());
    }

    #[test]
    fn setup_exports_the_key_file() {
        let f = fixture();
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("keys.txt");
        let mut state = state_at(&f, "..");
        state.export_keys(file.clone(), citrustool::keys_cmd::ExportFormat::Azahar);
        assert!(file.is_file());
        let Some(Status::Info(text)) = &state.setup_result else {
            panic!("no result: {:?}", state.setup_result);
        };
        assert!(text.starts_with("Wrote "), "{text}");
        let hex_run = text
            .split(|c: char| !c.is_ascii_hexdigit())
            .any(|run| run.len() >= 32);
        assert!(!hex_run, "a key value reached the text");
    }

    #[test]
    fn the_hint_bar_offers_what_the_selection_allows() {
        let f = fixture();
        let harness = harness(state_at(&f, ".."));
        harness.get_by_label_contains("S menu");
        assert!(harness.query_by_label_contains("X Unpack").is_none());
        let harness = super::tests::harness(state_at(&f, "project/"));
        harness.get_by_label_contains("B Build, M As a mod");
        assert!(harness.query_by_label_contains("V Verify").is_none());
    }

    #[test]
    fn card_targets_follow_the_cli_rules() {
        let f = fixture();
        std::fs::create_dir(f.dir.path().join("game v2.3.0")).unwrap();
        let mut harness = harness_sized(
            state_at(&f, "game.cia"),
            0.25,
            eframe::egui::vec2(1100.0, 900.0),
        );
        button(&harness, "Unpack").click();
        harness.run();
        assert!(matches!(
            harness.state().report.as_ref().unwrap().result,
            ResultLine::Failed(_)
        ));
        assert!(!f.dir.path().join("game v2.3.0/citrus.toml").exists());
        // the failure opened the report; back to the card
        harness.get_by_label("Back to the path").click();
        harness.run();
        harness.get_by_label("Replace if it exists").click();
        harness.run();
        button(&harness, "Unpack").click();
        harness.run();
        assert!(f.dir.path().join("game v2.3.0/citrus.toml").exists());

        let mut state = state_at(&f, "game v2.3.0/");
        state.sync_form();
        match state.form.as_mut().unwrap() {
            Form::Build(request) => {
                assert_ne!(
                    std::path::PathBuf::from(&request.output),
                    f.dir.path().join("game.cia")
                );
                request.output = "mod.cia".into();
            }
            _ => panic!("no build form"),
        }
        state.run_form();
        assert!(f.dir.path().join("mod.cia").exists());
        // a build keeps its project selected; the card shows the result
        assert_eq!(state.listing.selected().unwrap().name, "game v2.3.0/");
    }

    #[test]
    fn folder_rows_have_the_height_show_rows_assumes() {
        let f = fixture();
        let harness = harness(state_at(&f, ".."));
        let first = harness.get_by_label("..").rect();
        let second = harness.get_by_label("keys/").rect();
        let style = harness.ctx.global_style();
        let pitch = folder_row_height(&style) + style.spacing.item_spacing.y;
        assert!(
            ((second.min.y - first.min.y) - pitch).abs() < 0.5,
            "rows are {} apart, show_rows assumes {pitch}",
            second.min.y - first.min.y
        );
    }

    #[test]
    fn keyboard_selection_scrolls_into_view() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..200 {
            std::fs::write(dir.path().join(format!("f{i:04}.bin")), b"x").unwrap();
        }
        let mut harness = harness(GuiState::new(dir.path().into(), None));
        assert!(
            harness
                .query_by_role_and_label(egui::accesskit::Role::ListItem, "f0199.bin")
                .is_none()
        );
        harness.key_press(egui::Key::End);
        harness.run_steps(20);
        assert!(
            harness
                .query_by_role_and_label(egui::accesskit::Role::ListItem, "f0199.bin")
                .is_some()
        );
        harness.key_press(egui::Key::Home);
        harness.run_steps(20);
        assert!(
            harness
                .query_by_role_and_label(egui::accesskit::Role::ListItem, "f0000.bin")
                .is_some()
        );
    }

    #[test]
    fn drop_is_ignored_while_setup_is_open() {
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        state.sheet = Some(Sheet::Keys);
        state.drop_path(&f.dir.path().join("keys"));
        assert_eq!(state.listing.dir, f.dir.path());
        assert!(matches!(state.status, Some(Status::Info(_))));
    }

    #[test]
    fn a_typed_path_opens_a_folder() {
        let f = fixture();
        let mut state = state_at(&f, "..");
        state.path_input = f.dir.path().join("keys").display().to_string();
        state.open_typed();
        assert_eq!(state.listing.dir, f.dir.path().join("keys"));
        state.path_input = f.dir.path().join("nope").display().to_string();
        state.open_typed();
        assert_eq!(state.listing.dir, f.dir.path().join("keys"));
        assert!(matches!(state.status, Some(Status::Error(_))));
        let harness = harness(state);
        harness.get_by_label("Folder path");
    }

    #[test]
    fn report_lines_have_the_height_show_rows_assumes() {
        let mut state = GuiState::new(".".into(), None);
        state.run_now = true;
        state.start("lines", |_| {
            Ok(citrustool::ops::Outcome {
                text: "first line\nsecond line\n".into(),
                notes: Vec::new(),
                failure: None,
                summary: None,
            })
        });
        let harness = harness(state);
        let first = harness.get_by_label("first line").rect();
        let second = harness.get_by_label("second line").rect();
        let style = harness.ctx.global_style();
        // report rows sit flush, like lines of text
        let pitch = report_row_height(&style);
        assert!(
            ((second.min.y - first.min.y) - pitch).abs() < 0.01,
            "lines are {} apart, show_rows assumes {pitch}",
            second.min.y - first.min.y
        );
    }
}
