//! The explanation column at the right of the path.

use eframe::egui::{self, RichText, Ui};

use crate::icons::Icon;
use crate::state::{GuiState, Pane};
use crate::widgets;
use citrustool::front::path;

/// The outer width of the column (margins included) when the user has not dragged it.
pub(super) const DEFAULT_WIDTH: f32 = 260.0;

/// What the middle takes besides the two side panels: the gaps beside it, the same in both
/// themes (the path's cards stand on the surface, with no pane around them).
const AROUND: f32 = 16.0;

/// How much more room the column needs to come back than to stay, so that a window right at the
/// threshold does not flip it with every resize step.
const HYSTERESIS: f32 = 16.0;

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

/// Whether the middle keeps its stacking width with the column beside it. The widths are those
/// the panels were last drawn at (the column's too while it is hidden).
fn fits(ui: &Ui, needed: f32) -> bool {
    let left = width_of(ui, "folder", 300.0);
    let right = width_of(ui, "explanation", DEFAULT_WIDTH);
    let room = ui.ctx().content_rect().width() - left - right - AROUND;
    let id = egui::Id::unique("explanation-fits");
    let was = ui.ctx().data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let ok = room >= if was { needed } else { needed + HYSTERESIS };
    ui.ctx().data_mut(|d| d.insert_temp(id, ok));
    ok
}

/// Whether a wide view or a report has the middle: the column then steps aside for it.
pub(super) fn work_view(state: &GuiState) -> bool {
    match state.pane {
        Pane::Report => state.report.is_some(),
        Pane::Job => state.action.is_some_and(path::is_wide),
    }
}

fn below_id() -> egui::Id {
    egui::Id::unique("explanation-below")
}

/// Whether the column is drawn: the selection is on a path, the user keeps it open, no wide
/// view or report has the middle and it fits. When it does not fit, its text goes under the
/// steps instead ([`below`]).
pub(super) fn shown(ui: &Ui, state: &GuiState) -> bool {
    let wanted = state.settings.explain_steps
        && !work_view(state)
        && state
            .listing
            .selected()
            .is_some_and(|e| path::explain(&e.kind).is_some());
    let fits = wanted && fits(ui, super::path::needed_width(state));
    ui.ctx()
        .data_mut(|d| d.insert_temp(below_id(), wanted && !fits));
    fits
}

/// The explanation's text when the column is hidden for room (not closed by the user): what
/// the path shows as a muted paragraph under its steps.
pub(super) fn below(ui: &Ui, state: &GuiState) -> Option<&'static str> {
    if !ui
        .ctx()
        .data(|d| d.get_temp::<bool>(below_id()))
        .unwrap_or(false)
    {
        return None;
    }
    state
        .listing
        .selected()
        .and_then(|e| path::explain(&e.kind))
        .map(|e| e.body)
}

/// The paragraph under the steps, and the height it takes at `width` with the gap above it.
pub(super) fn paragraph(ui: &Ui, text: &str, width: f32) -> (egui::Label, f32) {
    let r = crate::look::of(ui).roles;
    let rich = RichText::new(text).color(r.on_surface_variant);
    let font = egui::TextStyle::Body.resolve(ui.style());
    let height = ui
        .painter()
        .layout(text.to_string(), font, r.on_surface_variant, width)
        .size()
        .y;
    (egui::Label::new(rich).wrap(), height + super::path::GAP)
}

/// The column at the right of the path: the scenario's title and text, with a close button.
pub(super) fn column(ui: &mut Ui, state: &mut GuiState) {
    let t = crate::look::of(ui);
    let on = t.roles.on_tertiary_container;
    let Some(explanation) = state
        .listing
        .selected()
        .and_then(|e| path::explain(&e.kind))
    else {
        return;
    };
    let row = egui::vec2(ui.available_width(), t.size.button);
    let middle = egui::Layout::left_to_right(egui::Align::Center);
    ui.allocate_ui_with_layout(row, middle, |ui| {
        let (symbol, _) =
            ui.allocate_exact_size(egui::Vec2::splat(t.size.icon), egui::Sense::hover());
        let bulb = Icon::Lightbulb;
        widgets::paint_icon(ui.painter(), bulb, true, symbol.center(), t.size.icon, on);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let close = ui
                .add(widgets::icon_button(&t, Icon::Close, "Close the explanation").content(on))
                .on_hover_text("Close the explanation");
            if close.clicked() {
                state.settings.explain_steps = false;
                state.save_settings();
            }
        });
    });
    ui.add_space(4.0);
    ui.add(
        egui::Label::new(
            RichText::new(explanation.title)
                .font(t.type_scale.title_medium.font())
                .color(on),
        )
        .wrap(),
    );
    ui.add_space(8.0);
    egui::ScrollArea::vertical()
        .id_salt("explanation")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(explanation.body).color(on)).wrap());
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

/// The chip under the path's columns that brings the column back.
pub(super) fn show_again(ui: &mut Ui, state: &mut GuiState) {
    let t = crate::look::of(ui);
    if ui
        .add(widgets::chip(&t, "Show this for every step").icon(Icon::Lightbulb))
        .clicked()
    {
        state.settings.explain_steps = true;
        state.save_settings();
    }
}

/// The room the "show again" row takes under the columns: its button and the gap above it.
pub(super) const AGAIN_HEIGHT: f32 = crate::look::SIZE.chip + super::path::GAP;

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
    fn explanation_closes_and_is_remembered() {
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let f = fixture();
            let file = f.dir.path().join("settings.toml");
            let mut state = open(&f, "project/");
            state.settings_file = Some(file.clone());
            state.theme = theme.into();
            let mut h = at(1440.0, state);
            h.ctx.set_theme(theme);
            h.run();
            let r = super::super::tests::roles_in(&h.ctx, theme);
            let close = h.get_by_label("Close the explanation").rect();
            let column = super::super::tests::painted_rects(&h.output().shapes)
                .iter()
                .any(|(rect, fill)| *fill == r.tertiary_container && rect.contains_rect(close));
            assert!(column, "{theme:?}: the column is on the tertiary container");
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
    }

    #[test]
    fn show_this_for_every_step_is_whole() {
        let f = fixture();
        for height in [700.0, 900.0] {
            let h = harness_sized(state_at(&f, "project/"), 0.25, egui::vec2(1440.0, height));
            let button = h.get_by_label("Show this for every step").rect();
            assert_eq!(button.height(), 32.0);
            for s in &h.output().shapes {
                if let egui::epaint::Shape::Text(t) = &s.shape
                    && t.galley.text() == "Show this for every step"
                {
                    assert!(s.clip_rect.contains_rect(t.visual_bounding_rect()));
                    assert!(button.contains_rect(t.visual_bounding_rect()));
                }
            }
            assert!(button.top() >= step(&h, 1).bottom(), "{height}");
        }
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

    /// Drags the library's right edge (at its 300 px start) by `by` px.
    fn drag_library(h: &mut egui_kittest::Harness<'_, GuiState>, by: f32) {
        let edge = egui::pos2(300.0 + 4.0, 400.0);
        h.input_mut().events.push(egui::Event::PointerMoved(edge));
        h.input_mut().events.push(egui::Event::PointerButton {
            pos: edge,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        h.step();
        let to = edge + egui::vec2(by, 0.0);
        h.input_mut().events.push(egui::Event::PointerMoved(to));
        h.step();
        h.input_mut().events.push(egui::Event::PointerButton {
            pos: to,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        h.run_steps(4);
    }

    #[test]
    fn the_library_is_stable_at_its_minimum() {
        let f = fixture();
        let mut h = at(1440.0, state_at(&f, "project/"));
        drag_library(&mut h, -400.0);
        let first = library_right(&h);
        assert!((190.0..=210.0).contains(&first), "{first}");
        for _ in 0..6 {
            h.step();
            assert_eq!(library_right(&h), first);
        }
    }

    #[test]
    fn the_library_starts_at_300_and_can_be_widened() {
        let f = fixture();
        let mut h = at(1440.0, state_at(&f, "project/"));
        // the panel is 300 px outer; its content ends 8 + 8 px of margin before that
        let start = library_right(&h);
        assert!((start - (300.0 - 8.0)).abs() <= 3.0, "{start}");
        drag_library(&mut h, 120.0);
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

    /// The rectangle of the step column labelled "Step <n>: ...".
    fn step(h: &egui_kittest::Harness<'_, GuiState>, n: usize) -> egui::Rect {
        let prefix = format!("Step {n}: ");
        h.query_all_by_role(egui::accesskit::Role::Group)
            .filter(|node| {
                use egui_kittest::kittest::NodeT;
                node.accesskit_node()
                    .label()
                    .is_some_and(|l| l.starts_with(&prefix))
            })
            .map(|node| node.rect())
            .next()
            .unwrap_or_else(|| panic!("step {n}"))
    }

    fn themed(
        f: &super::super::tests::Fixture,
        name: &str,
        theme: egui::ThemePreference,
        size: egui::Vec2,
    ) -> egui_kittest::Harness<'static, GuiState> {
        let mut state = open(f, name);
        state.theme = theme;
        let mut h = harness_sized(state, 0.25, size);
        h.ctx.set_theme(theme);
        h.run();
        h
    }

    #[test]
    fn the_column_and_three_steps_fit_for_every_kind_and_theme() {
        let f = fixture();
        let size = egui::vec2(1440.0, 900.0);
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        for name in ["game.cia", "app.cxi", "project/"] {
            for theme in [egui::ThemePreference::Dark, egui::ThemePreference::Light] {
                let h = themed(&f, name, theme, size);
                let title = h.get_by_label("Close the explanation").rect();
                assert!(window.contains_rect(title), "{name} {theme:?}");
                let steps = [step(&h, 1), step(&h, 2), step(&h, 3)];
                for pair in steps.windows(2) {
                    assert!(
                        pair[1].left() >= pair[0].right(),
                        "{name} {theme:?} {steps:?}"
                    );
                    assert_eq!(pair[1].top(), pair[0].top(), "{name} {theme:?}");
                }
                // nothing runs under the column
                assert!(
                    steps[2].right() <= title.left(),
                    "{name} {theme:?} {steps:?}"
                );
            }
        }
    }

    #[test]
    fn a_wide_view_has_a_full_height_back_button() {
        let f = fixture();
        for (theme, t) in [
            (egui::ThemePreference::Dark, egui::Theme::Dark),
            (egui::ThemePreference::Light, egui::Theme::Light),
        ] {
            let mut h = themed(&f, "project/", theme, egui::vec2(1440.0, 900.0));
            h.key_press(egui::Key::W);
            h.run();
            assert!(
                h.state().open.is_none(),
                "the editor's wide view, not the file view"
            );
            let normal = crate::theme::style(crate::look::DEFAULT_SEED, t)
                .spacing
                .interact_size
                .y;
            let height = h
                .get_by_role_and_label(egui::accesskit::Role::Button, "Back to the path")
                .rect()
                .height();
            assert!(height >= normal, "{theme:?}: {height} high");
        }
    }

    #[test]
    fn wide_views_and_reports_hide_the_explanation() {
        let f = fixture();
        for theme in [egui::ThemePreference::Dark, egui::ThemePreference::Light] {
            let mut h = themed(&f, "project/", theme, egui::vec2(1440.0, 900.0));
            h.key_press(egui::Key::F);
            h.run();
            h.get_by_label("Back to the path");
            assert!(
                h.query_by_label("Close the explanation").is_none(),
                "{theme:?}"
            );
            h.key_press(egui::Key::Escape);
            h.run();
            assert!(
                h.query_by_label("Close the explanation").is_some(),
                "{theme:?}"
            );
        }
        let mut h = themed(
            &f,
            "game.cia",
            egui::ThemePreference::Dark,
            egui::vec2(1440.0, 900.0),
        );
        h.key_press(egui::Key::I);
        h.run();
        assert_eq!(h.state().pane, crate::state::Pane::Report);
        assert!(h.query_by_label("Close the explanation").is_none());
    }

    #[test]
    fn tab_reaches_step_one_before_the_explanation() {
        let f = fixture();
        let mut h = at(1440.0, open(&f, "game.cia"));
        assert!(h.query_by_label("Close the explanation").is_some());
        let first = step(&h, 1);
        let close = h.get_by_label("Close the explanation").rect();
        let mut order = Vec::new();
        for _ in 0..200 {
            h.key_press(egui::Key::Tab);
            h.run();
            let focused = h.query_by(|n| n.is_focused()).map(|n| n.rect());
            match focused {
                Some(r) if r == close => {
                    order.push("close");
                    break;
                }
                Some(r) if first.contains(r.center()) && !order.contains(&"step 1") => {
                    order.push("step 1")
                }
                _ => {}
            }
        }
        assert_eq!(order, ["step 1", "close"]);
    }

    #[test]
    fn no_room_puts_the_explanation_under_the_steps() {
        let f = fixture();
        for name in ["project/", "game.cia"] {
            let h = harness_sized(open(&f, name), 0.25, egui::vec2(1024.0, 700.0));
            assert!(
                h.query_by_label("Close the explanation").is_none(),
                "{name}"
            );
            let kind = h.state().listing.selected().unwrap().kind.clone();
            let body = citrustool::front::path::explain(&kind).unwrap().body;
            let text = h.get_by_label(body).rect();
            let bottom = (1..=3).map(|n| step(&h, n).bottom()).fold(0.0, f32::max);
            assert!(text.top() >= bottom, "{name} {text:?} {bottom}");
        }
        // closed by the user: no text, the button instead
        let mut state = open(&f, "project/");
        state.settings.explain_steps = false;
        let h = harness_sized(state, 0.25, egui::vec2(1024.0, 700.0));
        let body =
            citrustool::front::path::explain(&citrustool::front::listing::EntryKind::Project)
                .unwrap()
                .body;
        assert!(h.query_by_label(body).is_none());
        assert!(h.query_by_label("Show this for every step").is_some());
    }

    #[test]
    fn the_side_steps_beside_an_open_card_keep_their_headers() {
        let f = fixture();
        // no column, dark: the middle is the window minus 382 px; the card needs 784 px
        for (width, side_by_side) in [(1164.0, false), (1167.0, true)] {
            let mut state = state_at(&f, "project/");
            state.theme = egui::ThemePreference::Dark;
            let mut h = harness_sized(state, 0.25, egui::vec2(width, 900.0));
            h.ctx.set_theme(egui::ThemePreference::Dark);
            h.key_press(egui::Key::B);
            h.run();
            let (one, two) = (step(&h, 1), step(&h, 2));
            assert_eq!(
                one.top() == two.top(),
                side_by_side,
                "{width} {one:?} {two:?}"
            );
            if side_by_side {
                assert!(one.width() >= 190.0, "{width} {one:?}");
            }
        }
    }

    #[test]
    fn the_column_does_not_flip_at_the_threshold() {
        let f = fixture();
        // dark, 300 + 260 + 64 around: the column needs 600 to stay, 616 to come back
        let mut h = at(1250.0, open(&f, "project/"));
        assert!(h.query_by_label(TITLE).is_some());
        let shown = |h: &mut egui_kittest::Harness<'_, GuiState>, width: f32| {
            h.set_size(egui::vec2(width, 900.0));
            h.run();
            h.query_by_label(TITLE).is_some()
        };
        assert!(shown(&mut h, 1230.0), "still room");
        assert!(!shown(&mut h, 1220.0), "no room");
        assert!(!shown(&mut h, 1230.0), "not back within the margin");
        assert!(shown(&mut h, 1240.0), "back with room to spare");
        assert!(shown(&mut h, 1230.0), "and stays");
    }

    #[test]
    fn a_failed_save_keeps_the_choice_and_says_it_is_not_remembered() {
        let f = fixture();
        let mut state = open(&f, "project/");
        // a file where the settings folder should be: the save cannot work
        std::fs::write(f.dir.path().join("blocker"), b"x").unwrap();
        state.settings_file = Some(f.dir.path().join("blocker/settings.toml"));
        let mut h = at(1440.0, state);
        h.get_by_label("Close the explanation").click();
        h.run();
        assert!(!h.state().settings.explain_steps);
        assert!(h.query_by_label(TITLE).is_none());
        match &h.state().status {
            Some(crate::state::Status::Error(m)) => {
                assert!(m.contains("cannot remember"), "{m}");
            }
            other => panic!("{other:?}"),
        }
    }
}
