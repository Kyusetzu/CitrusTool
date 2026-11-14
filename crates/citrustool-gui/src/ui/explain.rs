//! The explanation column at the right of the path.

use eframe::egui::{self, RichText, Ui};

use super::{outlined, palette};
use crate::state::GuiState;
use crate::theme::MEDIUM;
use citrustool::front::path;

/// The narrowest the path's middle content may get: below it the steps stack, so the column
/// gives way instead.
pub(super) const PATH_MIN: f32 = super::path::STACK_BELOW;

/// The outer width of the column (margins included) when the user has not dragged it.
pub(super) const DEFAULT_WIDTH: f32 = 260.0;

/// What the panels around the path's middle take besides the two side panels: the middle's own
/// outer margins (8 + 8) and inner margins (24 + 24).
const AROUND: f32 = 16.0 + 48.0;

fn width_id(name: &'static str) -> egui::Id {
    egui::Id::unique(("panel-width", name))
}

/// Remembers the outer width of a side panel as drawn this frame.
pub(super) fn remember_width(ui: &Ui, name: &'static str, width: f32) {
    ui.ctx().data_mut(|d| d.insert_temp(width_id(name), width));
}

fn width_of(ui: &Ui, name: &'static str, default: f32) -> f32 {
    ui.ctx()
        .data(|d| d.get_temp::<f32>(width_id(name)))
        .unwrap_or(default)
}

/// Whether the middle keeps its stacking width with the column beside it.
pub(super) fn fits(ui: &Ui) -> bool {
    let left = width_of(ui, "folder", 300.0);
    let right = width_of(ui, "explanation", DEFAULT_WIDTH);
    ui.ctx().content_rect().width() - left - right - AROUND >= PATH_MIN
}

/// Whether the column is drawn: the selection is on a path, the user keeps it open and it fits.
pub(super) fn shown(ui: &Ui, state: &GuiState) -> bool {
    state.settings.explain_steps
        && fits(ui)
        && state
            .listing
            .selected()
            .is_some_and(|e| path::explain(&e.kind).is_some())
}

/// The column at the right of the path: the scenario's title and text, with a close button.
pub(super) fn column(ui: &mut Ui, state: &mut GuiState) {
    let p = palette(ui);
    let Some(explanation) = state
        .listing
        .selected()
        .and_then(|e| path::explain(&e.kind))
    else {
        return;
    };
    ui.horizontal_top(|ui| {
        ui.add(
            egui::Label::new(
                RichText::new(explanation.title)
                    .heading()
                    .family(egui::FontFamily::Name(MEDIUM.into())),
            )
            .wrap(),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            let close = ui
                .add(
                    egui::Button::new(RichText::new("\u{d7}").size(20.0))
                        .frame(false)
                        .min_size(egui::vec2(24.0, 24.0)),
                )
                .on_hover_text("Close the explanation");
            close.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, true, "Close the explanation")
            });
            if close.clicked() {
                state.settings.explain_steps = false;
                state.save_settings();
            }
        });
    });
    ui.add_space(8.0);
    egui::ScrollArea::vertical()
        .id_salt("explanation")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(RichText::new(explanation.body).color(p.on_surface_variant))
                    .wrap(),
            );
        });
}

/// Whether the user closed the column on a path that has an explanation: then, and only then,
/// the path offers it back.
pub(super) fn closed(state: &GuiState) -> bool {
    !state.settings.explain_steps
        && state
            .listing
            .selected()
            .is_some_and(|e| path::explain(&e.kind).is_some())
}

/// The quiet button under the path's columns that brings the column back.
pub(super) fn show_again(ui: &mut Ui, state: &mut GuiState) {
    let p = palette(ui);
    if ui
        .add(outlined(&p, "Show this for every step").small())
        .clicked()
    {
        state.settings.explain_steps = true;
        state.save_settings();
    }
}

/// The room the "show again" row takes under the columns.
pub(super) const AGAIN_HEIGHT: f32 = 22.0;

#[cfg(test)]
mod tests {
    use super::super::tests::{fixture, harness_sized, state_at};
    use crate::state::GuiState;
    use eframe::egui;
    use egui_kittest::kittest::Queryable;

    fn at(width: f32, state: GuiState) -> egui_kittest::Harness<'static, GuiState> {
        harness_sized(state, 0.25, egui::vec2(width, 900.0))
    }

    fn open(f: &super::super::tests::Fixture, name: &str) -> GuiState {
        let mut state = state_at(f, name);
        state.settings.explain_steps = true;
        state
    }

    const TITLE: &str = "An unpacked project";

    #[test]
    fn explanation_shows_for_the_current_step() {
        let f = fixture();
        let h = at(1440.0, open(&f, "project/"));
        assert!(h.query_by_label(TITLE).is_some());
        let h = at(1440.0, open(&f, "game.cia"));
        assert!(h.query_by_label("A game or title").is_some());
    }

    #[test]
    fn closing_the_explanation_is_remembered() {
        let f = fixture();
        let file = f.dir.path().join("settings.toml");
        let mut state = open(&f, "project/");
        state.settings_file = Some(file.clone());
        let mut h = at(1440.0, state);
        h.get_by_label("Close the explanation").click();
        h.run();
        assert!(h.query_by_label(TITLE).is_none());
        assert!(!citrustool::front::settings::Settings::load(&file).explain_steps);
        let mut again = open(&f, "project/");
        again.settings = citrustool::front::settings::Settings::load(&file);
        let h = at(1440.0, again);
        assert!(h.query_by_label(TITLE).is_none());
        assert!(h.query_by_label("Show this for every step").is_some());
    }

    #[test]
    fn show_this_for_every_step_brings_it_back() {
        let f = fixture();
        let file = f.dir.path().join("settings.toml");
        let mut state = open(&f, "project/");
        state.settings_file = Some(file.clone());
        state.settings.explain_steps = false;
        let mut h = at(1440.0, state);
        h.get_by_label("Show this for every step").click();
        h.run();
        assert!(h.query_by_label(TITLE).is_some());
        assert!(h.query_by_label("Show this for every step").is_none());
        assert!(citrustool::front::settings::Settings::load(&file).explain_steps);
    }

    #[test]
    fn no_room_hides_the_column_without_a_button() {
        let f = fixture();
        let h = at(1180.0, open(&f, "project/"));
        assert!(h.query_by_label(TITLE).is_none());
        // hidden for room, not closed by the user: nothing extra to click
        assert!(h.query_by_label("Show this for every step").is_none());
        let h = at(1000.0, open(&f, "project/"));
        assert!(h.query_by_label(TITLE).is_none());
        assert!(h.query_by_label("Show this for every step").is_none());
    }

    /// The right edge of the "Change…" button: the folder panel's width, give or take its margins.
    fn library_right(h: &egui_kittest::Harness<'_, GuiState>) -> f32 {
        h.get_by_label("Open folder").rect().right()
    }

    #[test]
    fn the_library_starts_at_300_and_can_be_widened() {
        let f = fixture();
        let mut h = at(1440.0, state_at(&f, "project/"));
        // the panel is 300 px outer; its content ends 8 + 8 px of margin before that
        let start = library_right(&h);
        assert!((start - (300.0 - 8.0)).abs() <= 3.0, "{start}");
        let edge = egui::pos2(300.0 + 4.0, 400.0);
        h.input_mut().events.push(egui::Event::PointerMoved(edge));
        h.input_mut().events.push(egui::Event::PointerButton {
            pos: edge,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        h.step();
        let to = edge + egui::vec2(120.0, 0.0);
        h.input_mut().events.push(egui::Event::PointerMoved(to));
        h.step();
        h.input_mut().events.push(egui::Event::PointerButton {
            pos: to,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        h.run_steps(4);
        assert!(library_right(&h) > start + 60.0, "{}", library_right(&h));
    }

    #[test]
    fn library_rows_say_where_they_stand() {
        let f = fixture();
        let state = state_at(&f, "project/");
        let row = |name: &str| {
            crate::ui::list::library_row_texts(
                state
                    .listing
                    .entries
                    .iter()
                    .find(|e| e.name == name)
                    .unwrap(),
            )
            .1
            .unwrap()
        };
        assert!(
            row("game.cia").ends_with(", step 1 of 3"),
            "{}",
            row("game.cia")
        );
        assert!(row("project/").ends_with(", step 2 of 3"));
        assert_eq!(row("notes.txt"), "From elsewhere");
    }
}
