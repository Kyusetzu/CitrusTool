//! "The path" in the middle of the window: the three steps of the selection side by side, each
//! with its actions, and the chosen action's card inside its step.

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontFamily, FontId, Frame, Layout, Margin, RichText, Sense,
    Shape, Stroke, Ui, text::LayoutJob,
};

use super::{editor, paint_state_layer, palette, sidebar};
use crate::look::Look;
use crate::state::{Form, GuiState};
use crate::theme::{MEDIUM, Palette};
use citrustool::front::actions::QuickAction;
use citrustool::front::guide::{self, Target};
use citrustool::front::listing::EntryKind;
use citrustool::front::path::{self as steps, PathStep, StepState};

/// Below this width of the middle the steps stack in one column.
const STACK_BELOW: f32 = 720.0;
/// The room between two steps.
const GAP: f32 = 12.0;
/// A step's inner margin.
const INSET: i8 = 20;
/// A step's corner.
const RADIUS: u8 = 16;
/// The height of one action row.
const ACTION_ROW: f32 = 30.0;

/// The three steps of the selected entry, with the open card inside its step.
pub(super) fn path(ui: &mut Ui, state: &mut GuiState) {
    let Some(entry) = state.listing.selected().cloned() else {
        return;
    };
    let facts = state.facts();
    let Some(path) = steps::steps(&entry.kind, facts) else {
        return;
    };
    // the step whose card is open; a wide action opens over the path instead
    let open = state
        .action
        .filter(|a| !steps::is_wide(*a))
        .and_then(|a| steps::step_of(&entry.kind, facts, a).map(|at| (at, a)));
    let width = ui.available_width();
    if width < STACK_BELOW {
        egui::ScrollArea::vertical()
            .id_salt(("path", &entry.path))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (at, step) in path.iter().enumerate() {
                    if at > 0 {
                        ui.add_space(GAP);
                    }
                    let width = ui.available_width();
                    column(ui, state, &entry.kind, at, step, open, width, None);
                }
            });
        return;
    }
    // the column with an open card takes two shares: the build and mod cards need the room
    let shares: Vec<f32> = (0..3)
        .map(|at| {
            if open.is_some_and(|(o, _)| o == at) {
                2.0
            } else {
                1.0
            }
        })
        .collect();
    let unit = (width - 2.0 * GAP) / shares.iter().sum::<f32>();
    let height = ui.available_height();
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        for (at, step) in path.iter().enumerate() {
            column(
                ui,
                state,
                &entry.kind,
                at,
                step,
                open,
                unit * shares[at],
                Some(height),
            );
        }
    });
}

/// One step: its number, title and state, what it says, its actions and the open card. With a
/// `height` the column has that height and scrolls on its own.
#[allow(clippy::too_many_arguments)]
fn column(
    ui: &mut Ui,
    state: &mut GuiState,
    kind: &EntryKind,
    at: usize,
    step: &PathStep,
    open: Option<(usize, QuickAction)>,
    width: f32,
    height: Option<f32>,
) {
    let p = palette(ui);
    let dark = ui.visuals().dark_mode;
    // the frame is painted behind the content once its size is known
    let behind = ui.painter().add(Shape::Noop);
    let inner = width - 2.0 * f32::from(INSET);
    let response = ui
        .allocate_ui_with_layout(
            egui::vec2(width, height.unwrap_or(0.0)),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_width(width);
                if let Some(height) = height {
                    ui.set_height(height);
                }
                Frame::new()
                    .inner_margin(Margin::same(INSET))
                    .show(ui, |ui| {
                        ui.set_width(inner);
                        match height {
                            Some(height) => {
                                egui::ScrollArea::vertical()
                                    .id_salt(("path-step", at))
                                    .auto_shrink([false, false])
                                    .max_height(height - 2.0 * f32::from(INSET))
                                    .show(ui, |ui| {
                                        contents(ui, &p, dark, state, kind, at, step, open)
                                    });
                            }
                            None => contents(ui, &p, dark, state, kind, at, step, open),
                        }
                    });
            },
        )
        .response;
    let rect = response.rect;
    ui.painter().set(behind, frame(rect, step.state, dark, &p));
    let name = format!("Step {}: {}", at + 1, step.title);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Group, true, &name));
}

/// A step's frame. Dark: the current step is raised (opaque, brighter edge), a done one has the
/// quiet edge of the glass, a later one a dashed edge. Light: a card for every step.
fn frame(rect: egui::Rect, state: StepState, dark: bool, p: &Palette) -> Shape {
    let corner = CornerRadius::same(RADIUS);
    if !dark {
        return Shape::rect_filled(rect, corner, p.container_low);
    }
    match state {
        StepState::Current => egui::epaint::RectShape::new(
            rect,
            corner,
            Look::GLASS_ON_GROUND,
            Stroke::new(1.0, Color32::from_white_alpha(56)),
            egui::StrokeKind::Inside,
        )
        .into(),
        StepState::Done => Shape::rect_stroke(
            rect,
            corner,
            Stroke::new(1.0, Look::EDGE),
            egui::StrokeKind::Inside,
        ),
        StepState::Later => Shape::Vec(Shape::dashed_line(
            &rounded_outline(rect.shrink(0.5), f32::from(RADIUS)),
            Stroke::new(1.0, Color32::from_white_alpha(46)),
            6.0,
            5.0,
        )),
    }
}

/// The outline of a rounded rectangle as a closed line, for a dashed edge.
fn rounded_outline(rect: egui::Rect, radius: f32) -> Vec<egui::Pos2> {
    use std::f32::consts::FRAC_PI_2;
    let r = radius.min(rect.width() / 2.0).min(rect.height() / 2.0);
    // corner centres clockwise from the top right, each with the angle its arc starts at
    let corners = [
        (egui::pos2(rect.right() - r, rect.top() + r), -FRAC_PI_2),
        (egui::pos2(rect.right() - r, rect.bottom() - r), 0.0),
        (egui::pos2(rect.left() + r, rect.bottom() - r), FRAC_PI_2),
        (egui::pos2(rect.left() + r, rect.top() + r), 2.0 * FRAC_PI_2),
    ];
    let mut points = Vec::with_capacity(4 * 7 + 1);
    for (centre, start) in corners {
        for i in 0..=6 {
            let angle = start + FRAC_PI_2 * i as f32 / 6.0;
            points.push(centre + r * egui::vec2(angle.cos(), angle.sin()));
        }
    }
    points.push(points[0]);
    points
}

/// What a step holds, top to bottom.
#[allow(clippy::too_many_arguments)]
fn contents(
    ui: &mut Ui,
    p: &Palette,
    dark: bool,
    state: &mut GuiState,
    kind: &EntryKind,
    at: usize,
    step: &PathStep,
    open: Option<(usize, QuickAction)>,
) {
    let muted = p.on_surface_variant;
    header(ui, p, dark, at + 1, step);
    ui.add_space(8.0);
    if !step.body.is_empty() {
        let colour = if step.state == StepState::Current {
            p.on_surface
        } else {
            muted
        };
        ui.add(egui::Label::new(RichText::new(&step.body).color(colour)).wrap());
    }
    if let Some(text) = step.not_yet {
        ui.add_space(6.0);
        Frame::new()
            .fill(if dark {
                Color32::from_black_alpha(61)
            } else {
                p.container
            })
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(text).small().color(muted)).wrap());
            });
    }
    ui.add_space(12.0);
    // a project's build step chooses its target in rows; the mod is one of them
    let targets = *kind == EntryKind::Project && step.actions.contains(&QuickAction::Build);
    if targets {
        target_rows(ui, p, dark, state, step.actions.contains(&QuickAction::Mod));
        ui.add_space(8.0);
    }
    for action in &step.actions {
        if targets && *action == QuickAction::Mod {
            continue;
        }
        action_row(ui, p, state, *action);
    }
    if let Some((open_at, action)) = open
        && open_at == at
    {
        ui.add_space(12.0);
        editor::action_card(ui, p, state, action, true);
    }
}

/// The number, the title and where the user stands on it (in words, never by colour alone).
fn header(ui: &mut Ui, p: &Palette, dark: bool, n: usize, step: &PathStep) {
    let current = step.state == StepState::Current;
    let medium = |size| FontId::new(size, FontFamily::Name(MEDIUM.into()));
    ui.horizontal(|ui| {
        let (disc, _) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), Sense::hover());
        let ink = if current {
            let (fill, ink) = if dark {
                (Look::ACTION, Look::ON_ACTION)
            } else {
                (p.primary, p.on_primary)
            };
            ui.painter().circle_filled(disc.center(), 13.0, fill);
            ink
        } else {
            ui.painter()
                .circle_stroke(disc.center(), 12.5, Stroke::new(1.0, p.on_surface_variant));
            p.on_surface_variant
        };
        ui.painter().text(
            disc.center(),
            egui::Align2::CENTER_CENTER,
            n.to_string(),
            medium(13.0),
            ink,
        );
        let colour = if step.state == StepState::Later {
            p.on_surface_variant
        } else {
            p.on_surface
        };
        // painted, so the title is no second node beside the button of the same name
        let galley = ui
            .painter()
            .layout_no_wrap(step.title.to_string(), medium(17.0), colour);
        let (rect, title) = ui.allocate_exact_size(galley.size(), Sense::hover());
        ui.painter().galley(rect.min, galley, colour);
        let name = format!("{n} {}", step.title);
        title
            .widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Heading, true, &name));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            match step.state {
                StepState::Current => {
                    Frame::new()
                        .fill(if dark {
                            Color32::from_white_alpha(26)
                        } else {
                            p.container_high
                        })
                        .corner_radius(CornerRadius::same(255))
                        .inner_margin(Margin::symmetric(10, 3))
                        .show(ui, |ui| {
                            ui.label(RichText::new("You are here").small().color(p.on_surface));
                        });
                }
                StepState::Done => {
                    // the check is painted: the fonts have no glyph for it
                    ui.label(RichText::new("Done").color(p.on_surface_variant));
                    let (check, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), Sense::hover());
                    let at = |x: f32, y: f32| check.center() + egui::vec2(x, y);
                    ui.painter().line(
                        vec![at(-5.0, 0.5), at(-1.5, 4.0), at(5.0, -3.5)],
                        Stroke::new(1.6, p.on_surface_variant),
                    );
                }
                StepState::Later => {}
            }
        });
    });
}

/// One action of a step: its icon, label and key, as the library's rows were.
fn action_row(ui: &mut Ui, p: &Palette, state: &mut GuiState, action: QuickAction) {
    let selected = state.action == Some(action);
    // room on the left for the icon, painted over the button below
    let button = egui::Button::selectable(selected, format!("      {}", action.label()))
        .right_text(
            RichText::new(action.key().to_string())
                .monospace()
                .color(p.on_surface_variant),
        )
        .min_size(egui::vec2(ui.available_width(), ACTION_ROW));
    let response = ui.add(button);
    let at = egui::Rect::from_center_size(
        egui::pos2(response.rect.left() + 18.0, response.rect.center().y),
        egui::vec2(16.0, 16.0),
    );
    ui.painter()
        .extend(sidebar::icon(action, at, p.on_surface_variant));
    let name = format!("{} ({})", action.label(), action.key());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::accesskit::Role::Button, true, selected, &name)
    });
    if response.clicked() {
        state.choose_action(action);
    }
}

/// The project's build targets, one row each with what it gives; a row opens Build with that
/// target, or As a mod.
fn target_rows(ui: &mut Ui, p: &Palette, dark: bool, state: &mut GuiState, with_mod: bool) {
    let mut rows: Vec<Target> = state
        .targets
        .iter()
        .copied()
        .filter(|t| *t != Target::Mod)
        .collect();
    if with_mod {
        rows.push(Target::Mod);
    }
    let current = match (&state.form, state.action) {
        (Some(Form::Build(request)), Some(QuickAction::Build | QuickAction::Mod)) => {
            guide::target_of(request)
        }
        _ => None,
    };
    let mut chosen = None;
    for target in rows {
        if target_row(ui, p, dark, target, current == Some(target)) {
            chosen = Some(target);
        }
        ui.add_space(6.0);
    }
    match chosen {
        Some(Target::Mod) => state.choose_action(QuickAction::Mod),
        Some(target) => {
            state.choose_action(QuickAction::Build);
            state.choose_target(target);
        }
        None => {}
    }
}

/// One target row; whether it was clicked.
fn target_row(ui: &mut Ui, p: &Palette, dark: bool, target: Target, selected: bool) -> bool {
    let width = ui.available_width();
    let mut job = LayoutJob::default();
    job.wrap.max_width = width - 24.0;
    let body = egui::TextStyle::Body.resolve(ui.style());
    let small = egui::TextStyle::Small.resolve(ui.style());
    job.append(
        target.label(),
        0.0,
        egui::TextFormat::simple(
            FontId::new(body.size, FontFamily::Name(MEDIUM.into())),
            p.on_surface,
        ),
    );
    job.append(
        &format!("\n{}", target.explain()),
        0.0,
        egui::TextFormat::simple(small, p.on_surface_variant),
    );
    let galley = ui.painter().layout_job(job);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, galley.size().y + 20.0), Sense::click());
    let corner = CornerRadius::same(12);
    let (fill, edge) = match (dark, selected) {
        (true, true) => (
            Color32::from_white_alpha(26),
            Color32::from_white_alpha(102),
        ),
        (true, false) => (Color32::TRANSPARENT, Color32::from_white_alpha(31)),
        (false, true) => (p.container_high, p.outline),
        (false, false) => (Color32::TRANSPARENT, p.outline_variant),
    };
    ui.painter().rect(
        rect,
        corner,
        fill,
        Stroke::new(1.0, edge),
        egui::StrokeKind::Inside,
    );
    paint_state_layer(ui, &response, p.on_surface, corner);
    ui.painter()
        .galley(rect.min + egui::vec2(12.0, 10.0), galley, p.on_surface);
    // the mod row is the As a mod action, by its name and key
    let name = match target {
        Target::Mod => format!("{} ({})", QuickAction::Mod.label(), QuickAction::Mod.key()),
        _ => target.label().to_string(),
    };
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::accesskit::Role::Button, true, selected, &name)
    });
    response.on_hover_text(target.explain()).clicked()
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Fixture, fixture, harness_sized, state_at};
    use crate::state::{Form, GuiState, Pane};
    use citrustool::front::actions::QuickAction;
    use citrustool::front::guide::Target;
    use eframe::egui;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    /// The harness at the size of the mockups, in `theme`.
    fn wide(mut state: GuiState, theme: egui::ThemePreference) -> Harness<'static, GuiState> {
        state.theme = theme;
        let mut h = harness_sized(state, 0.25, egui::vec2(1440.0, 900.0));
        // the harness starts in its own theme
        h.ctx.set_theme(theme);
        h.run();
        h
    }

    fn dark(f: &Fixture, name: &str) -> Harness<'static, GuiState> {
        wide(state_at(f, name), egui::ThemePreference::Dark)
    }

    /// The rectangle of the step column labelled "Step <n>: <title>".
    fn step(h: &Harness<'_, GuiState>, n: usize) -> egui::Rect {
        let prefix = format!("Step {n}: ");
        let found: Vec<egui::Rect> = h
            .query_all_by_role(egui::accesskit::Role::Group)
            .filter(|node| {
                node.accesskit_node()
                    .label()
                    .is_some_and(|l| l.starts_with(&prefix))
            })
            .map(|node| node.rect())
            .collect();
        assert_eq!(found.len(), 1, "step {n}");
        found[0]
    }

    /// The step (1, 2, 3) whose column holds the node labelled `label`.
    fn step_holding(h: &Harness<'_, GuiState>, label: &str) -> usize {
        let at = h.get_by_label(label).rect().center();
        (1..=3)
            .find(|n| step(h, *n).contains(at))
            .unwrap_or_else(|| panic!("{label} is in no step"))
    }

    fn named(action: QuickAction) -> String {
        format!("{} ({})", action.label(), action.key())
    }

    #[test]
    fn a_game_raises_step_one() {
        let f = fixture();
        let h = dark(&f, "game.cia");
        assert_eq!(step_holding(&h, "You are here"), 1);
        assert!(h.query_by_label("Done").is_none());
        // the unpack card opens in the first step
        assert_eq!(
            step_holding(&h, "Unpack into a project folder you can edit."),
            1
        );
    }

    #[test]
    fn a_project_raises_step_two_with_unpack_done() {
        let f = fixture();
        let h = dark(&f, "project/");
        assert_eq!(step_holding(&h, "You are here"), 2);
        assert_eq!(step_holding(&h, "Done"), 1);
        assert_eq!(h.state().action, None, "a project opens with no card");
    }

    #[test]
    fn a_file_from_elsewhere_raises_change_with_recognise_done() {
        let f = fixture();
        let h = dark(&f, "notes.txt");
        assert!(step(&h, 1).is_positive());
        assert_eq!(step_holding(&h, "You are here"), 2);
        assert_eq!(step_holding(&h, "Done"), 1);
        assert_eq!(step_holding(&h, "No tool reads this file yet."), 1);
    }

    #[test]
    fn later_steps_say_what_comes() {
        let f = fixture();
        let h = dark(&f, "game.cia");
        assert_eq!(
            step_holding(
                &h,
                "Once it is unpacked: texts, textures, sounds and models, each in its tool."
            ),
            2
        );
        let h = dark(&f, "notes.txt");
        // a step with only a placeholder shows it as a chip
        assert_eq!(
            step_holding(
                &h,
                "Putting a file into a project, as a new file or onto the 3DS comes later."
            ),
            3
        );
        assert_eq!(
            step_holding(
                &h,
                "Files from elsewhere will open in their tool or the hex editor."
            ),
            2
        );
    }

    #[test]
    fn every_action_is_a_button_in_its_step() {
        use citrustool::front::testing::{full_code_cia, sample_elf};
        let f = fixture();
        std::fs::write(f.dir.path().join("hello.elf"), sample_elf()).unwrap();
        std::fs::write(
            f.dir.path().join("code.lz"),
            citrus_core::test_support::BLZ_VECTOR,
        )
        .unwrap();
        let cia = full_code_cia(f.dir.path(), "full.cia");
        citrustool::ops::extract(
            &cia,
            &f.dir.path().join("code"),
            Some(&f.keys),
            false,
            &citrus_core::output::Cancel::default(),
        )
        .unwrap();
        for name in ["full.cia", "app.cxi", "code/", "hello.elf", "code.lz"] {
            let h = dark(&f, name);
            let state = h.state();
            let entry = state.listing.selected().unwrap().kind.clone();
            let actions = state.quick_actions();
            assert!(!actions.is_empty(), "{name}");
            for action in actions {
                let label = named(action);
                let node = h.get_by_role_and_label(egui::accesskit::Role::Button, &label);
                let want = citrustool::front::path::step_of(&entry, state.facts(), action)
                    .unwrap_or_else(|| panic!("{name}: {label} has no step"));
                assert!(
                    step(&h, want + 1).contains(node.rect().center()),
                    "{name}: {label} not in step {}",
                    want + 1
                );
            }
        }
    }

    #[test]
    fn letter_keys_open_the_card_in_its_column() {
        let f = fixture();
        let mut h = dark(&f, "project/");
        assert!(
            h.query_by_label("Pack the project into an installable file.")
                .is_none()
        );
        h.key_press(egui::Key::B);
        h.run();
        assert_eq!(h.state().action, Some(QuickAction::Build));
        assert_eq!(
            step_holding(&h, "Pack the project into an installable file."),
            3
        );
    }

    #[test]
    fn a_target_row_chooses_its_target() {
        let f = fixture();
        let mut h = dark(&f, "project/");
        h.get_by_role_and_label(egui::accesskit::Role::Button, Target::Console.label())
            .click();
        h.run();
        assert_eq!(h.state().action, Some(QuickAction::Build));
        assert!(
            matches!(&h.state().form, Some(Form::Build(r)) if r.target == Target::Console),
            "the console target"
        );
        // the card in the path has no target switch of its own: the rows are the switch
        assert_eq!(
            h.query_all_by_label(Target::Console.label()).count(),
            1,
            "one row per target"
        );
        h.get_by_role_and_label(egui::accesskit::Role::Button, &named(QuickAction::Mod))
            .click();
        h.run();
        assert_eq!(h.state().action, Some(QuickAction::Mod));
        assert!(matches!(&h.state().form, Some(Form::Build(r)) if r.target == Target::Mod));
        assert_eq!(step_holding(&h, Target::Mod.explain()), 3);
    }

    #[test]
    fn wide_views_open_over_the_path_and_esc_returns() {
        let f = fixture();
        for (key, action) in [
            (egui::Key::F, QuickAction::Files),
            (egui::Key::W, QuickAction::Text),
        ] {
            let mut h = dark(&f, "project/");
            h.key_press(key);
            h.run();
            assert_eq!(h.state().action, Some(action));
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Back to the path");
            assert!(
                h.query_all_by_role(egui::accesskit::Role::Group).all(|n| !n
                    .accesskit_node()
                    .label()
                    .unwrap_or_default()
                    .starts_with("Step ")),
                "{action:?} takes the whole middle"
            );
            h.key_press(egui::Key::Escape);
            h.run();
            assert_eq!(h.state().action, None);
            assert!(step(&h, 2).is_positive());
            // and the button does the same
            h.key_press(key);
            h.run();
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Back to the path")
                .click();
            h.run();
            assert_eq!(h.state().action, None);
            assert!(step(&h, 2).is_positive());
        }
    }

    #[test]
    fn report_has_back_to_the_path() {
        let f = fixture();
        let mut h = dark(&f, "game.cia");
        h.key_press(egui::Key::I);
        h.run();
        assert_eq!(h.state().pane, Pane::Report);
        h.get_by_label("game · Info");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Back to the path")
            .click();
        h.run();
        assert_eq!(h.state().pane, Pane::Job);
        assert_eq!(h.state().action, Some(QuickAction::Unpack));
        assert!(step(&h, 1).is_positive());
    }

    #[test]
    fn no_quick_action_rows_under_the_library() {
        let f = fixture();
        let h = dark(&f, "game.cia");
        let library = h
            .get_by_role_and_label(egui::accesskit::Role::Button, "Folder path")
            .rect();
        let state = h.state();
        for action in state.quick_actions() {
            let label = named(action);
            let found: Vec<egui::Rect> = h.query_all_by_label(&label).map(|n| n.rect()).collect();
            assert_eq!(found.len(), 1, "{label} once");
            assert!(found[0].left() > library.right(), "{label} in the middle");
        }
    }

    #[test]
    fn columns_stack_when_narrow() {
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        state.theme = egui::ThemePreference::Dark;
        // the middle is about 600 px wide here
        let h = harness_sized(state, 0.25, egui::vec2(1000.0, 800.0));
        let (one, two) = (step(&h, 1), step(&h, 2));
        assert!(one.width() < 720.0, "{one:?}");
        assert!(two.top() >= one.bottom(), "{one:?} {two:?}");
        // and side by side when there is room
        let h = dark(&f, "game.cia");
        let (one, two) = (step(&h, 1), step(&h, 2));
        assert!(two.left() >= one.right(), "{one:?} {two:?}");
        assert_eq!(one.top(), two.top());
    }

    #[test]
    fn light_theme_draws_the_path_without_glass() {
        let f = fixture();
        let h = wide(state_at(&f, "project/"), egui::ThemePreference::Light);
        assert_eq!(step_holding(&h, "You are here"), 2);
        assert_eq!(step_holding(&h, "Done"), 1);
        let glass = h.output().shapes.iter().any(|s| match &s.shape {
            egui::epaint::Shape::Rect(r) => r.fill == crate::look::Look::GLASS_ON_GROUND,
            _ => false,
        });
        assert!(!glass, "no raised glass in light");
    }

    /// The three scenarios at 1440 x 900 in dark into `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by
    /// hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_three_paths() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        for (name, png) in [
            ("game.cia", "path-game.png"),
            ("project/", "path-project.png"),
            ("notes.txt", "path-file.png"),
        ] {
            let mut h = egui_kittest::Harness::builder()
                .with_size(egui::vec2(1440.0, 900.0))
                .wgpu()
                .with_accessibility_check(false)
                .with_context_setup(|ctx| {
                    crate::theme::install_fonts(ctx, false);
                    crate::theme::install_style(ctx, egui::ThemePreference::Dark);
                })
                .build_ui_state(
                    |ui, state: &mut GuiState| super::super::draw(ui, state),
                    state_at(&f, name),
                );
            h.run();
            h.render().unwrap().save(dir.join(png)).unwrap();
        }
    }
}
