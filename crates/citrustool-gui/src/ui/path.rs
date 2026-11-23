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
use citrustool::front::listing::{Entry, EntryKind};
use citrustool::front::path::{self as steps, PathStep, StepState};

/// The least width a side step beside an open card keeps: what its header needs.
const SIDE_MIN: f32 = 190.0;

/// Below this width of the middle the steps stack in one column.
pub(super) const STACK_BELOW: f32 = 600.0;
/// The widest a step gets in a very wide middle.
const STEP_MAX: f32 = 520.0;
/// The room between two steps.
const GAP: f32 = 12.0;
/// How many characters of a changed file's path stay visible beside its note.
const PATH_KEEPS: f32 = 12.0;
/// The room an Undo button takes beside a changed file.
const UNDO_ROOM: f32 = 80.0;
/// A step's inner margin.
const INSET: i8 = 20;
/// A step's corner.
const RADIUS: u8 = 16;
/// The height of one action row.
const ACTION_ROW: f32 = 30.0;

/// The step whose card is open and the card's action; a wide action opens over the path instead.
fn open_card(state: &GuiState, entry: &Entry) -> Option<(usize, QuickAction)> {
    state
        .action
        .filter(|a| !steps::is_wide(*a))
        .and_then(|a| steps::step_of(&entry.kind, state.facts(), a).map(|at| (at, a)))
}

/// The width of the middle below which the steps stack: with a card open the side steps take a
/// quarter each and must keep room for their headers.
fn stack_below(card_open: bool) -> f32 {
    if card_open {
        4.0 * SIDE_MIN + 2.0 * GAP
    } else {
        STACK_BELOW
    }
}

/// The width the path of the selection needs to keep its steps side by side.
pub(super) fn needed_width(state: &GuiState) -> f32 {
    stack_below(
        state
            .listing
            .selected()
            .is_some_and(|e| open_card(state, e).is_some()),
    )
}

/// The three steps of the selected entry, with the open card inside its step.
pub(super) fn path(ui: &mut Ui, state: &mut GuiState) {
    let Some(entry) = state.listing.selected().cloned() else {
        return;
    };
    let facts = state.facts();
    let Some(path) = steps::steps(&entry.kind, facts) else {
        return;
    };
    let open = open_card(state, &entry);
    let width = ui.available_width();
    let stack_below = stack_below(open.is_some());
    let again = super::explain::closed(state);
    let below = super::explain::below(ui, state);
    if width < stack_below {
        egui::ScrollArea::vertical()
            .id_salt(("path", &entry.path))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (at, step) in path.iter().enumerate() {
                    if at > 0 {
                        ui.add_space(GAP);
                    }
                    let width = ui.available_width();
                    column(ui, state, &entry, at, step, open, width, None);
                }
                if again {
                    ui.add_space(GAP);
                    super::explain::show_again(ui, state);
                }
                if let Some(text) = below {
                    ui.add_space(GAP);
                    let (label, _) = super::explain::paragraph(ui, text, ui.available_width());
                    ui.add(label);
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
    // at most STEP_MAX each, centred in a very wide middle
    let unit = (width - 2.0 * GAP) / shares.iter().sum::<f32>();
    let widths: Vec<f32> = shares.iter().map(|s| (unit * s).min(STEP_MAX)).collect();
    let total = widths.iter().sum::<f32>() + 2.0 * GAP;
    let offset = ((width - total) / 2.0).max(0.0).floor();
    let paragraph = below.map(|text| super::explain::paragraph(ui, text, total));
    let height = ui.available_height()
        - if again {
            super::explain::AGAIN_HEIGHT
        } else {
            0.0
        }
        - paragraph.as_ref().map_or(0.0, |(_, h)| *h);
    ui.horizontal_top(|ui| {
        ui.add_space(offset);
        ui.vertical(|ui| {
            ui.set_width(total);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                for (at, step) in path.iter().enumerate() {
                    column(ui, state, &entry, at, step, open, widths[at], Some(height));
                }
            });
            if again {
                ui.add_space(4.0);
                super::explain::show_again(ui, state);
            }
            if let Some((label, _)) = paragraph {
                ui.add_space(GAP);
                ui.add(label);
            }
        });
    });
}

/// One step: its number, title and state, what it says, its actions and the open card. With a
/// `height` the column has that height and scrolls on its own.
#[allow(clippy::too_many_arguments)]
fn column(
    ui: &mut Ui,
    state: &mut GuiState,
    entry: &Entry,
    at: usize,
    step: &PathStep,
    open: Option<(usize, QuickAction)>,
    width: f32,
    height: Option<f32>,
) {
    let p = palette(ui);
    let look = PathLook::of(ui.ctx().theme());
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
                                    .id_salt(("path-step", &entry.path, at))
                                    .auto_shrink([false, false])
                                    .max_height(height - 2.0 * f32::from(INSET))
                                    .show(ui, |ui| {
                                        contents(ui, &p, &look, state, &entry.kind, at, step, open)
                                    });
                            }
                            None => contents(ui, &p, &look, state, &entry.kind, at, step, open),
                        }
                    });
            },
        )
        .response;
    let rect = response.rect;
    ui.painter().set(behind, frame(rect, step.state, &look));
    let name = format!("Step {}: {}", at + 1, step.title);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Group, true, &name));
}

/// The path's own colours in one look: the steps' frames, the "You are here" chip and the
/// target rows. Dark keeps its white veils; light takes the Fog tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct PathLook {
    /// The current step's fill and edge: raised glass.
    pub current: (Color32, Color32),
    /// A done step's edge.
    pub done: Color32,
    /// A later step's dashed edge.
    pub later: Color32,
    /// The "You are here" chip.
    pub chip: Color32,
    /// A chosen and an unchosen target row's fill and edge.
    pub target_on: (Color32, Color32),
    pub target_off: (Color32, Color32),
    /// Whether an open card takes the next container tone, to stand out from its step.
    pub card_lifts: bool,
}

impl PathLook {
    pub(super) fn of(theme: egui::Theme) -> Self {
        match theme {
            egui::Theme::Dark => Self {
                current: (Look::DARK.glass_on_ground, Color32::from_white_alpha(56)),
                done: Look::DARK.edge,
                later: Color32::from_white_alpha(46),
                chip: Color32::from_white_alpha(26),
                target_on: (
                    Color32::from_white_alpha(26),
                    Color32::from_white_alpha(102),
                ),
                target_off: (Color32::TRANSPARENT, Color32::from_white_alpha(31)),
                card_lifts: false,
            },
            egui::Theme::Light => {
                let l = &Look::LIGHT;
                Self {
                    current: (l.glass_on_ground, l.edge_strong),
                    done: l.edge,
                    later: l.edge_strong,
                    // a white chip would vanish on the raised glass; the well sinks it
                    chip: l.well,
                    target_on: (l.selected, l.edge_strong),
                    target_off: (Color32::TRANSPARENT, l.edge),
                    card_lifts: true,
                }
            }
        }
    }
}

/// A step's frame: the current step is raised (opaque, stronger edge), a done one has the quiet
/// edge of the glass, a later one a dashed edge.
fn frame(rect: egui::Rect, state: StepState, look: &PathLook) -> Shape {
    let corner = CornerRadius::same(RADIUS);
    match state {
        StepState::Current => egui::epaint::RectShape::new(
            rect,
            corner,
            look.current.0,
            Stroke::new(1.0, look.current.1),
            egui::StrokeKind::Inside,
        )
        .into(),
        StepState::Done => Shape::rect_stroke(
            rect,
            corner,
            Stroke::new(1.0, look.done),
            egui::StrokeKind::Inside,
        ),
        StepState::Later => Shape::Vec(Shape::dashed_line(
            &rounded_outline(rect.shrink(0.5), f32::from(RADIUS)),
            Stroke::new(1.0, look.later),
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
    look: &PathLook,
    state: &mut GuiState,
    kind: &EntryKind,
    at: usize,
    step: &PathStep,
    open: Option<(usize, QuickAction)>,
) {
    let muted = p.on_surface_variant;
    header(ui, p, look, at + 1, step);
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
        super::not_yet(ui, p, text);
    }
    ui.add_space(12.0);
    let open = open.filter(|(open_at, _)| *open_at == at).map(|(_, a)| a);
    // light: the card takes the next container tone, so it stands out from its step
    let card_palette = if !look.card_lifts {
        *p
    } else {
        Palette {
            container_low: p.container,
            container: p.container_high,
            ..*p
        }
    };
    // a project's build step chooses its target in rows; the mod is one of them. With the build
    // or mod card open the rows are short and the card follows them, so it fits the window
    let targets = *kind == EntryKind::Project && step.actions.contains(&QuickAction::Build);
    let building = open.filter(|a| targets && matches!(a, QuickAction::Build | QuickAction::Mod));
    if targets {
        let with_mod = step.actions.contains(&QuickAction::Mod);
        target_rows(ui, p, look, state, with_mod, building.is_some());
        ui.add_space(8.0);
    }
    if let Some(action) = building {
        card(ui, &card_palette, state, action);
        ui.add_space(12.0);
    }
    // a project's tool step: what changed since unpacking comes first
    let tools = *kind == EntryKind::Project && step.actions.contains(&QuickAction::Files);
    if tools {
        changes(ui, p, state);
        ui.add_space(8.0);
    }
    for action in &step.actions {
        if targets && *action == QuickAction::Mod {
            continue;
        }
        let text = if targets && *action == QuickAction::Build {
            Some(build_text(state))
        } else if tools {
            tool_text(state, *action)
        } else {
            None
        };
        action_row(ui, p, state, *action, text);
    }
    if let Some(action) = open.filter(|_| building.is_none()) {
        ui.add_space(12.0);
        card(ui, &card_palette, state, action);
    }
}

/// How many changed files the step lists before "and N more".
const LISTED: usize = crate::state::UNDO_LISTED;

/// The text of a tool button of a project's step: Files is the way to the whole tree, the tools
/// show how many of the project's files they handle once the files are read.
fn tool_text(state: &GuiState, action: QuickAction) -> Option<String> {
    use citrustool::front::kinds::Category;
    if action == QuickAction::Files {
        return Some("Browse the game's files".to_string());
    }
    let category = match action {
        QuickAction::Text => Category::Text,
        QuickAction::Textures => Category::Texture,
        QuickAction::Audio => Category::Sound,
        QuickAction::Models => Category::Model,
        QuickAction::Elf => Category::Code,
        QuickAction::Archives => {
            let n = state.files_here()?.containers.len();
            return Some(format!("{}, {n}", action.label()));
        }
        _ => return None,
    };
    let view = state.files_here()?;
    let count = view.counts.get(&category).copied().unwrap_or(0);
    Some(format!("{}, {count}", action.label()))
}

/// `path` cut at its start to at most `max` characters, with an ellipsis.
pub(super) fn ellipsised(path: &str, max: usize) -> String {
    let chars: Vec<char> = path.chars().collect();
    if chars.len() <= max {
        return path.to_string();
    }
    let keep = max.saturating_sub(1).max(1);
    format!(
        "…{}",
        chars[chars.len() - keep..].iter().collect::<String>()
    )
}

/// What changed since unpacking: a button to read it, or the changed files with Undo.
fn changes(ui: &mut Ui, p: &Palette, state: &mut GuiState) {
    let muted = p.on_surface_variant;
    let Some(view) = state.files_here() else {
        let idle = state.running().is_none();
        if ui
            .add_enabled(idle, super::outlined(p, "Show what changed"))
            .clicked()
        {
            state.files_failed = None;
            state.load_files();
        }
        return;
    };
    let view_undoable = view.undoable.clone();
    let idle = state.running().is_none();
    let changed = view.changed;
    let files: Vec<String> = citrustool::front::files::flatten(&view.changes)
        .into_iter()
        .map(|node| node.path.clone())
        .collect();
    if changed == 0 {
        ui.label(RichText::new("Nothing changed yet.").color(muted));
        return;
    }
    ui.add(
        egui::Label::new(format!(
            "{} changed since unpacking",
            citrustool::deliver::files_text(changed)
        ))
        .wrap(),
    );
    ui.add_space(4.0);
    let mono = FontId::new(12.0, FontFamily::Monospace);
    let glyph = ui.fonts_mut(|f| f.glyph_width(&mono, 'm')).max(1.0);
    let mut undo = None;
    let mut open_file = None;
    const NOTE: &str = "Changed outside CitrusTool";
    let note = |text: &str| RichText::new(text).small().color(muted);
    let note_width = {
        let small = egui::TextStyle::Small.resolve(ui.style());
        ui.painter()
            .layout_no_wrap(NOTE.into(), small, muted)
            .size()
            .x
            + ui.spacing().item_spacing.x
    };
    // the note stands beside the path while that leaves the path some room, else on a line
    // of its own under it: beside it, it would run over the path in a narrow step
    let note_beside = ui.available_width() - note_width >= PATH_KEEPS * glyph;
    for file in files.iter().take(LISTED) {
        let owner = view_undoable.contains(file);
        ui.horizontal(|ui| {
            let reserve = match (owner, note_beside) {
                (true, _) => UNDO_ROOM,
                (false, true) => note_width,
                (false, false) => 0.0,
            };
            let room = (ui.available_width() - reserve).max(glyph);
            let shown = ellipsised(file, (room / glyph) as usize);
            // the path opens the file view on the file
            if ui
                .add(
                    egui::Label::new(RichText::new(shown).font(mono.clone()))
                        .truncate()
                        .sense(egui::Sense::click()),
                )
                .on_hover_text(format!("{file}\nOpen it in the file view"))
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                open_file = Some(file.clone());
            }
            if owner || note_beside {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if owner {
                        let response = ui.add_enabled(idle, super::outlined(p, "Undo"));
                        let name = format!("Undo {file}");
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::accesskit::Role::Button, idle, &name)
                        });
                        if response.clicked() {
                            undo = Some(file.clone());
                        }
                    } else {
                        ui.label(note(NOTE));
                    }
                });
            }
        });
        if !owner && !note_beside {
            ui.add(egui::Label::new(note(NOTE)).wrap());
        }
    }
    if files.len() > LISTED {
        let more = format!("and {} more", files.len() - LISTED);
        if ui
            .add(egui::Button::new(RichText::new(more).color(p.primary)).frame(false))
            .clicked()
        {
            if let Some(view) = state.files.as_mut() {
                view.only_changes = true;
            }
            state.choose_action(QuickAction::Files);
        }
    }
    if let Some(file) = undo {
        state.ask_undo(&file);
    }
    if let Some(file) = open_file {
        state.open_files(Some(file));
    }
    if let Some(question) = state.undo_question().cloned() {
        ui.add_space(8.0);
        let mut answer = None;
        Frame::new()
            .fill(p.container)
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(&question.text).wrap());
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(idle, super::filled(p, "Yes, undo"))
                        .clicked()
                    {
                        answer = Some(true);
                    }
                    if ui.add(super::outlined(p, "Cancel")).clicked() {
                        answer = Some(false);
                    }
                });
            });
        match answer {
            Some(true) => state.confirm_undo(),
            Some(false) => state.cancel_undo(),
            None => {}
        }
    }
}

/// The card of `action` in its step; a result that just arrived (at the card's end) is scrolled
/// into view once.
fn card(ui: &mut Ui, p: &Palette, state: &mut GuiState, action: QuickAction) {
    let top = ui.cursor().top();
    editor::action_card(ui, p, state, action, true);
    let subject = state.listing.selected().map(|e| e.path.clone());
    let ours = state
        .reveal_result
        .as_ref()
        .is_some_and(|(path, a)| Some(path) == subject.as_ref() && *a == action);
    if ours {
        state.reveal_result = None;
        let rect =
            egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), top..=ui.min_rect().bottom());
        ui.scroll_to_rect(rect, Some(Align::Max));
    }
}

/// The Build row's text: Build with the target it builds for (a mod is its own row).
fn build_text(state: &GuiState) -> String {
    let target = match &state.form {
        Some(Form::Build(request)) => guide::target_of(request),
        _ => None,
    };
    let goal = match target {
        Some(Target::Console) => "for the console",
        Some(Target::GameCard) => "as a game card image",
        _ => "for the emulator",
    };
    format!("Build, {goal}")
}

/// The number, the title and where the user stands on it (in words, never by colour alone).
fn header(ui: &mut Ui, p: &Palette, look: &PathLook, n: usize, step: &PathStep) {
    let current = step.state == StepState::Current;
    let medium = |size| FontId::new(size, FontFamily::Name(MEDIUM.into()));
    let below = ui
        .horizontal(|ui| {
            let (disc, _) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), Sense::hover());
            let ink = if current {
                ui.painter().circle_filled(disc.center(), 13.0, p.primary);
                p.on_primary
            } else {
                ui.painter().circle_stroke(
                    disc.center(),
                    12.5,
                    Stroke::new(1.0, p.on_surface_variant),
                );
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
            title.widget_info(|| {
                egui::WidgetInfo::labeled(egui::accesskit::Role::Heading, true, &name)
            });
            // the state beside the title, or under it when the column is narrow
            let room = ui.available_width();
            if status_width(ui, step.state) <= room {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    status(ui, p, look, step.state)
                });
                false
            } else {
                true
            }
        })
        .inner;
    if below {
        ui.horizontal(|ui| {
            ui.add_space(34.0);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                status(ui, p, look, step.state)
            });
        });
    }
}

const CHIP: &str = "You are here";
const DONE: &str = "Done";

/// The width the state of a step takes, with the room before it.
fn status_width(ui: &Ui, state: StepState) -> f32 {
    let measure = |text: &str, style: egui::TextStyle| {
        ui.painter()
            .layout_no_wrap(text.into(), style.resolve(ui.style()), Color32::WHITE)
            .size()
            .x
    };
    let gap = ui.spacing().item_spacing.x;
    match state {
        StepState::Current => measure(CHIP, egui::TextStyle::Small) + 20.0 + gap,
        StepState::Done => measure(DONE, egui::TextStyle::Body) + 14.0 + 2.0 * gap,
        StepState::Later => 0.0,
    }
}

/// Where the user stands on a step, in words.
fn status(ui: &mut Ui, p: &Palette, look: &PathLook, state: StepState) {
    match state {
        StepState::Current => {
            Frame::new()
                .fill(look.chip)
                .corner_radius(CornerRadius::same(255))
                .inner_margin(Margin::symmetric(10, 3))
                .show(ui, |ui| {
                    ui.label(RichText::new(CHIP).small().color(p.on_surface));
                });
        }
        StepState::Done => {
            // a check, then "Done"; the check is painted: the fonts have no glyph for it
            let check = |ui: &mut Ui| {
                let (check, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), Sense::hover());
                let at = |x: f32, y: f32| check.center() + egui::vec2(x, y);
                ui.painter().line(
                    vec![at(-5.0, 0.5), at(-1.5, 4.0), at(5.0, -3.5)],
                    Stroke::new(1.6, p.on_surface_variant),
                );
            };
            let done = |ui: &mut Ui| {
                ui.label(RichText::new(DONE).color(p.on_surface_variant));
            };
            if ui.layout().prefer_right_to_left() {
                done(ui);
                check(ui);
            } else {
                check(ui);
                done(ui);
            }
        }
        StepState::Later => {}
    }
}

/// One action of a step: its icon, label and key, as the library's rows were.
fn action_row(
    ui: &mut Ui,
    p: &Palette,
    state: &mut GuiState,
    action: QuickAction,
    text: Option<String>,
) {
    let selected = state.action == Some(action);
    let text = text.unwrap_or_else(|| action.label().to_string());
    // room on the left for the icon, painted over the button below; the label stays on one
    // line beside it, cut short in a narrow step with the whole of it on hover
    let button = egui::Button::selectable(selected, format!("      {text}"))
        .right_text(
            RichText::new(action.key().to_string())
                .monospace()
                .color(p.on_surface_variant),
        )
        .truncate()
        .min_size(egui::vec2(ui.available_width(), ACTION_ROW));
    let response = ui.add(button).on_hover_text(&text);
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
fn target_rows(
    ui: &mut Ui,
    p: &Palette,
    look: &PathLook,
    state: &mut GuiState,
    with_mod: bool,
    short: bool,
) {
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
        if target_row(ui, p, look, target, current == Some(target), short) {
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

/// One target row (`short`: without what it gives, which the open card says); whether it was
/// clicked.
fn target_row(
    ui: &mut Ui,
    p: &Palette,
    look: &PathLook,
    target: Target,
    selected: bool,
    short: bool,
) -> bool {
    let width = ui.available_width();
    let mono = egui::TextStyle::Monospace.resolve(ui.style());
    // the mod row is the As a mod action and shows its key as the other actions do
    let key = (target == Target::Mod).then(|| {
        ui.painter().layout_no_wrap(
            QuickAction::Mod.key().to_string(),
            mono,
            p.on_surface_variant,
        )
    });
    let mut job = LayoutJob::default();
    job.wrap.max_width = width - 24.0 - key.as_ref().map_or(0.0, |k| k.size().x + 12.0);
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
    if !short {
        job.append(
            &format!("\n{}", target.explain()),
            0.0,
            egui::TextFormat::simple(small, p.on_surface_variant),
        );
    }
    let galley = ui.painter().layout_job(job);
    let pad = if short { 6.0 } else { 10.0 };
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(width, galley.size().y + 2.0 * pad),
        Sense::click(),
    );
    let corner = CornerRadius::same(12);
    let (fill, edge) = if selected {
        look.target_on
    } else {
        look.target_off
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
        .galley(rect.min + egui::vec2(12.0, pad), galley, p.on_surface);
    if let Some(key) = key {
        let at = egui::pos2(
            rect.right() - 12.0 - key.size().x,
            rect.center().y - key.size().y / 2.0,
        );
        ui.painter().galley(at, key, p.on_surface_variant);
    }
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

    const A: &str = "0000/romfs/a.txt";

    /// The fixture's project with `A` edited, and an original of it kept by CitrusTool-Texture.
    fn changed_with_original(f: &Fixture) {
        let project = f.dir.path().join("project");
        std::fs::write(project.join(A), b"edited").unwrap();
        let original = project.join(citrustool_texture::project::ORIGINALS).join(A);
        std::fs::create_dir_all(original.parent().unwrap()).unwrap();
        std::fs::write(original, b"as unpacked").unwrap();
    }

    /// A project of the fixture, selected, with its files read.
    fn read(f: &Fixture) -> Harness<'static, GuiState> {
        let mut state = state_at(f, "project/");
        state.sync_form();
        state.load_files();
        state.tick();
        assert!(state.files_here().is_some());
        wide(state, egui::ThemePreference::Dark)
    }

    fn button(h: &Harness<'_, GuiState>, label: &str) -> bool {
        h.query_by_role_and_label(egui::accesskit::Role::Button, label)
            .is_some()
    }

    #[test]
    fn unread_project_offers_show_what_changed_and_starts_no_job() {
        let f = fixture();
        let mut state = state_at(&f, "project/");
        state.sync_form();
        let mut h = wide(state, egui::ThemePreference::Dark);
        assert!(h.state().running().is_none());
        assert!(h.state().files_here().is_none());
        // no counts while the view is unread
        assert!(!painted(&h, "      Textures, 0", None));
        assert!(painted(&h, "      Browse the game's files", None));
        assert!(
            step(&h, 2).contains_rect(
                h.get_by_role_and_label(egui::accesskit::Role::Button, "Show what changed")
                    .rect()
            )
        );
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Show what changed")
            .click();
        h.run();
        h.state_mut().tick();
        h.run();
        assert!(h.state().files_here().is_some());
        h.get_by_label("Nothing changed yet.");
        assert!(!button(&h, "Show what changed"));
        // the tools show their counts now
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Text (W)");
        assert!(painted(&h, "      Textures, 0", None));
    }

    #[test]
    fn nothing_changed_says_so() {
        let f = fixture();
        let h = read(&f);
        h.get_by_label("Nothing changed yet.");
        assert!(!button(&h, &undo_name()));
    }

    #[test]
    fn changes_list_with_undo() {
        let f = fixture();
        changed_with_original(&f);
        let mut h = read(&f);
        h.get_by_label("1 file changed since unpacking");
        h.get_by_label(A);
        h.get_by_role_and_label(egui::accesskit::Role::Button, &undo_name())
            .click();
        h.run();
        h.get_by_label("Undo the change to 0000/romfs/a.txt? Your edit is lost.");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Yes, undo")
            .click();
        h.run();
        h.state_mut().tick();
        h.run();
        let project = f.dir.path().join("project");
        assert_eq!(std::fs::read(project.join(A)).unwrap(), b"as unpacked");
        assert!(h.state().confirm.is_none());
        assert!(matches!(&h.state().status,
            Some(crate::state::Status::Info(t)) if t.contains("restored")));
    }

    #[test]
    fn the_undo_question_renders_in_light() {
        let f = fixture();
        changed_with_original(&f);
        let mut h = read(&f);
        h.get_by_role_and_label(egui::accesskit::Role::Button, &undo_name())
            .click();
        h.run();
        assert!(h.state().confirm.is_some(), "a question");
        super::super::tests::to_light(&mut h);
        super::super::tests::assert_reads_in_light(&h, &["Cancel"]);
    }

    #[test]
    fn the_light_card_lifts_and_the_dark_one_does_not() {
        assert!(super::PathLook::of(egui::Theme::Light).card_lifts);
        assert!(!super::PathLook::of(egui::Theme::Dark).card_lifts);
    }

    #[test]
    fn undo_asks_first() {
        let f = fixture();
        changed_with_original(&f);
        let mut h = read(&f);
        let project = f.dir.path().join("project");
        h.get_by_role_and_label(egui::accesskit::Role::Button, &undo_name())
            .click();
        h.run();
        assert_eq!(std::fs::read(project.join(A)).unwrap(), b"edited");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel")
            .click();
        h.run();
        assert_eq!(std::fs::read(project.join(A)).unwrap(), b"edited");
        assert!(h.state().confirm.is_none());
    }

    #[test]
    fn a_change_without_original_has_no_undo() {
        let f = fixture();
        std::fs::write(f.dir.path().join("project").join(A), b"edited").unwrap();
        let h = read(&f);
        h.get_by_label("1 file changed since unpacking");
        h.get_by_label("Changed outside CitrusTool");
        assert!(!button(&h, &undo_name()));
    }

    #[test]
    fn more_than_eight_changes_open_files_with_only_changes() {
        let f = fixture();
        let dir = f.dir.path().join("project/0000/romfs");
        for n in 0..10 {
            std::fs::write(dir.join(format!("extra{n}.bin")), b"new").unwrap();
        }
        let mut h = read(&f);
        let changed = h.state().files_here().unwrap().changed;
        assert!(changed > 8, "{changed}");
        h.get_by_label(&format!("and {} more", changed - 8)).click();
        h.run();
        h.state_mut().tick();
        h.run();
        assert_eq!(h.state().pane, Pane::Job);
        assert_eq!(h.state().action, Some(QuickAction::Files));
        assert!(h.state().files_here().unwrap().only_changes);
    }

    fn undo_name() -> String {
        format!("Undo {A}")
    }

    #[test]
    fn counts_and_undo_owners_are_read_with_the_view() {
        let f = fixture();
        changed_with_original(&f);
        let h = read(&f);
        let view = h.state().files_here().unwrap();
        assert!(view.counts.values().sum::<usize>() > 0);
        assert!(view.undoable.contains(A));
    }

    #[test]
    fn undo_waits_for_a_running_job() {
        let f = fixture();
        changed_with_original(&f);
        let mut h = read(&f);
        h.state_mut().run_now = false;
        h.state_mut().start("busy", |_| {
            std::thread::sleep(std::time::Duration::from_millis(600));
            Ok(citrustool::ops::Outcome::default())
        });
        assert!(h.state().running().is_some());
        h.run_steps(3);
        h.get_by_role_and_label(egui::accesskit::Role::Button, &undo_name())
            .click();
        h.run_steps(3);
        assert!(h.state().confirm.is_none(), "no question during a job");
        // asked some other way, it still writes nothing
        h.state_mut().ask_undo(A);
        assert!(h.state().confirm.is_none());
        let project = f.dir.path().join("project");
        assert_eq!(std::fs::read(project.join(A)).unwrap(), b"edited");
        h.state_mut().cancel();
    }

    #[test]
    fn confirm_undo_writes_nothing_during_a_job() {
        let f = fixture();
        changed_with_original(&f);
        let mut state = state_at(&f, "project/");
        state.sync_form();
        state.load_files();
        state.tick();
        state.ask_undo(A);
        assert!(state.confirm.is_some());
        state.run_now = false;
        state.start("busy", |_| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            Ok(citrustool::ops::Outcome::default())
        });
        state.confirm_undo();
        let project = f.dir.path().join("project");
        assert_eq!(std::fs::read(project.join(A)).unwrap(), b"edited");
    }

    #[test]
    fn a_cancelled_or_failed_re_read_drops_the_undo_line() {
        let f = fixture();
        let mut state = state_at(&f, "project/");
        state.sync_form();
        state.undo_status = Some(crate::state::Status::Info("restored".into()));
        state.files_job = true;
        state.start("read the files of project", |_| anyhow::bail!("broken"));
        state.tick();
        assert!(state.undo_status.is_none());
        assert!(!matches!(&state.status,
            Some(crate::state::Status::Info(t)) if t == "restored"));
    }

    #[test]
    fn asking_to_undo_keeps_another_open_question() {
        let f = fixture();
        changed_with_original(&f);
        let mut state = state_at(&f, "project/");
        state.sync_form();
        let other = crate::state::Confirm {
            text: "Replace the mod?".into(),
            project: f.dir.path().join("project"),
            destination: Some(citrustool::front::settings::ModDestination::Folder),
            output: "out".into(),
        };
        state.confirm = Some(other.clone());
        state.ask_undo(A);
        assert_eq!(state.confirm, Some(other));
    }

    #[test]
    fn eight_changes_list_without_more_and_nine_say_one_more() {
        for (n, more) in [(8usize, false), (9, true)] {
            let f = fixture();
            let dir = f.dir.path().join("project/0000/romfs");
            for i in 0..n {
                std::fs::write(dir.join(format!("extra{i}.bin")), b"new").unwrap();
            }
            let h = read(&f);
            assert_eq!(h.state().files_here().unwrap().changed, n);
            assert_eq!(h.query_by_label("and 1 more").is_some(), more, "{n}");
            assert!(h.query_by_label_contains("more").is_some() == more);
        }
    }

    #[test]
    fn a_failed_undo_shows_the_error_and_changes_nothing() {
        let f = fixture();
        let project = f.dir.path().join("project");
        std::fs::write(project.join(A), b"edited").unwrap();
        let mut state = state_at(&f, "project/");
        state.sync_form();
        state.load_files();
        state.tick();
        state.ask_undo(A);
        state.confirm_undo();
        assert!(matches!(
            &state.status,
            Some(crate::state::Status::Error(_))
        ));
        assert_eq!(std::fs::read(project.join(A)).unwrap(), b"edited");
        assert!(state.confirm.is_none());
    }

    #[test]
    fn a_game_raises_step_one() {
        let f = fixture();
        let h = dark(&f, "game.cia");
        assert_eq!(step_holding(&h, "You are here"), 1);
        assert!(h.query_by_label("Done").is_none());
        // the unpack card opens in the first step
        assert_eq!(step_holding(&h, "Replace if it exists"), 1);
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
        assert_eq!(step_holding(&h, citrustool::front::path::NOT_YET_PUT), 3);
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
        let emulator = Target::Emulator.explain();
        assert!(h.query_by_label(emulator).is_none());
        h.key_press(egui::Key::B);
        h.run();
        assert_eq!(h.state().action, Some(QuickAction::Build));
        // the card says what its target gives; the short rows above it do not
        assert_eq!(step_holding(&h, emulator), 3);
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
        // the middle is about 500 px wide here
        let h = harness_sized(state, 0.25, egui::vec2(900.0, 800.0));
        let steps = [step(&h, 1), step(&h, 2), step(&h, 3)];
        assert!(steps[0].width() < 600.0, "{steps:?}");
        for pair in steps.windows(2) {
            assert!(pair[1].top() >= pair[0].bottom(), "{steps:?}");
            assert_eq!(pair[1].left(), pair[0].left(), "{steps:?}");
        }
        // and side by side when there is room
        let h = dark(&f, "game.cia");
        let steps = [step(&h, 1), step(&h, 2), step(&h, 3)];
        for pair in steps.windows(2) {
            assert!(pair[1].left() >= pair[0].right(), "{steps:?}");
            assert_eq!(pair[1].top(), pair[0].top(), "{steps:?}");
        }
    }

    /// Whether some painted text in `rect` (anywhere when None) reads `text`.
    fn painted(h: &Harness<'_, GuiState>, text: &str, rect: Option<egui::Rect>) -> bool {
        h.output().shapes.iter().any(|s| match &s.shape {
            egui::epaint::Shape::Text(t) => {
                t.galley.text() == text
                    && rect.is_none_or(|r| r.contains(t.visual_bounding_rect().center()))
            }
            _ => false,
        })
    }

    #[test]
    fn a_project_shows_its_result_when_selected_again() {
        let f = fixture();
        // a build
        let mut state = state_at(&f, "project/");
        state.sync_form();
        state.choose_action(QuickAction::Build);
        state.run_primary();
        state.tick();
        assert!(state.built.is_some());
        select(&mut state, "game.cia");
        select(&mut state, "project/");
        assert_eq!(state.action, Some(QuickAction::Build));
        let h = wide(state, egui::ThemePreference::Dark);
        assert_eq!(step_holding(&h, "Built project-build.cia"), 3);
        // a mod
        std::fs::write(f.dir.path().join("project/0000/romfs/a.txt"), b"edited").unwrap();
        let az = tempfile::tempdir().unwrap();
        let mut state = state_at(&f, "project/");
        state.settings.azahar_dir = Some(az.path().to_path_buf());
        state.settings.mod_destination = Some(citrustool::front::settings::ModDestination::Azahar);
        state.sync_form();
        state.choose_action(QuickAction::Mod);
        state.run_primary();
        state.tick();
        assert!(state.built.is_some());
        select(&mut state, "game.cia");
        select(&mut state, "project/");
        assert_eq!(state.action, Some(QuickAction::Mod));
        assert!(matches!(&state.form, Some(Form::Build(r)) if r.target == Target::Mod));
    }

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
    fn a_result_scroll_waits_for_its_own_card() {
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        let project = f.dir.path().join("project");
        state.reveal_result = Some((project.clone(), QuickAction::Build));
        // another entry's card (Unpack on game.cia) leaves it alone
        let mut h = wide(state, egui::ThemePreference::Dark);
        assert_eq!(
            h.state().reveal_result,
            Some((project.clone(), QuickAction::Build))
        );
        // so does another card of the same project
        select(h.state_mut(), "project/");
        h.state_mut().choose_action(QuickAction::Elf);
        h.state_mut().reveal_result = Some((project.clone(), QuickAction::Build));
        h.run();
        assert_eq!(h.state().action, Some(QuickAction::Elf));
        assert!(h.state().reveal_result.is_some());
        // its own card takes it
        h.state_mut().choose_action(QuickAction::Build);
        h.run();
        assert_eq!(h.state().reveal_result, None);
    }

    #[test]
    fn step_headers_fit_beside_an_open_card() {
        let f = fixture();
        let mut h = dark(&f, "project/");
        h.key_press(egui::Key::B);
        h.run();
        let chip = h.get_by_label("You are here").rect();
        assert!(
            step(&h, 2).contains_rect(chip),
            "{chip:?} in {:?}",
            step(&h, 2)
        );
        let done = h.get_by_label("Done").rect();
        assert!(
            step(&h, 1).contains_rect(done),
            "{done:?} in {:?}",
            step(&h, 1)
        );
    }

    /// Whether the three steps of `h` stand side by side.
    fn side_by_side(h: &Harness<'_, GuiState>) -> bool {
        let steps = [step(h, 1), step(h, 2), step(h, 3)];
        steps
            .windows(2)
            .all(|p| p[1].left() >= p[0].right() && p[1].top() == p[0].top())
    }

    fn with_column(f: &Fixture, size: egui::Vec2) -> Harness<'static, GuiState> {
        let mut state = state_at(f, "project/");
        state.settings.explain_steps = true;
        state.theme = egui::ThemePreference::Dark;
        let mut h = harness_sized(state, 0.25, size);
        h.ctx.set_theme(egui::ThemePreference::Dark);
        h.run();
        h
    }

    #[test]
    fn the_path_keeps_three_columns_beside_the_explanation() {
        let f = fixture();
        // 1440 and 1280: the column shows and the three steps stand beside it; 1180: no room for
        // both, so the column is hidden and the steps still stand side by side
        for (size, column) in [
            (egui::vec2(1440.0, 900.0), true),
            (egui::vec2(1280.0, 800.0), true),
            (egui::vec2(1180.0, 800.0), false),
        ] {
            let mut h = with_column(&f, size);
            assert_eq!(
                h.query_by_label("An unpacked project").is_some(),
                column,
                "{size:?}"
            );
            let widths: Vec<f32> = (1..=3).map(|n| step(&h, n).width()).collect();
            assert!(side_by_side(&h), "{size:?} {widths:?}");
            h.key_press(egui::Key::B);
            h.run();
            assert!(side_by_side(&h), "{size:?} with the card");
            let chip = h.get_by_label("You are here").rect();
            assert!(step(&h, 2).contains_rect(chip), "{size:?}");
            let done = h.get_by_label("Done").rect();
            assert!(step(&h, 1).contains_rect(done), "{size:?}");
        }
    }

    #[test]
    fn the_mod_row_shows_its_key() {
        let f = fixture();
        let h = dark(&f, "project/");
        let row = h
            .get_by_role_and_label(egui::accesskit::Role::Button, &named(QuickAction::Mod))
            .rect();
        assert!(painted(&h, "M", Some(row)));
    }

    #[test]
    fn the_build_row_names_its_target() {
        let f = fixture();
        let mut h = dark(&f, "project/");
        let row = h
            .get_by_role_and_label(egui::accesskit::Role::Button, &named(QuickAction::Build))
            .rect();
        assert!(painted(&h, "      Build, for the emulator", Some(row)));
        h.get_by_role_and_label(egui::accesskit::Role::Button, Target::Console.label())
            .click();
        h.run();
        // the row now sits under the open card, below the fold
        assert_eq!(super::build_text(h.state()), "Build, for the console");
    }

    #[test]
    fn light_cards_stand_out_from_their_step() {
        let f = fixture();
        let mut h = wide(state_at(&f, "project/"), egui::ThemePreference::Light);
        h.key_press(egui::Key::B);
        h.run();
        let purpose = h.get_by_label(Target::Emulator.explain()).rect();
        let step_fill = crate::theme::palette(egui::Theme::Light).container_low;
        let column = step(&h, 3);
        let card = h.output().shapes.iter().any(|s| match &s.shape {
            egui::epaint::Shape::Rect(r) => {
                column.contains_rect(r.rect)
                    && r.rect.contains_rect(purpose)
                    && r.fill != step_fill
                    && r.fill.a() > 0
            }
            _ => false,
        });
        assert!(card, "the card has its own tone");
    }

    /// Every card opens with a real pointer click on its row, and its primary button is inside
    /// its step at 1440 x 900 (a pointer click there lands).
    #[test]
    fn every_card_opens_and_runs_by_pointer() {
        use citrustool::front::testing::sample_elf;
        let f = fixture();
        std::fs::write(f.dir.path().join("hello.elf"), sample_elf()).unwrap();
        std::fs::write(
            f.dir.path().join("code.lz"),
            citrus_core::test_support::BLZ_VECTOR,
        )
        .unwrap();
        for (name, action, primary) in [
            ("game.cia", QuickAction::Unpack, "Unpack"),
            ("project/", QuickAction::Build, "Build"),
            ("project/", QuickAction::Mod, "Send mod"),
            ("game.cia", QuickAction::Send, "Send"),
            ("game.cia", QuickAction::Elf, "Export"),
            ("hello.elf", QuickAction::New, "Create project"),
            ("code.lz", QuickAction::Decompress, "Decompress"),
        ] {
            let mut h = dark(&f, name);
            h.get_by_role_and_label(egui::accesskit::Role::Button, &named(action))
                .click();
            h.run();
            assert_eq!(h.state().action, Some(action), "{name}");
            let button = h
                .get_by_role_and_label(egui::accesskit::Role::Button, primary)
                .rect();
            let entry = h.state().listing.selected().unwrap().kind.clone();
            let at = citrustool::front::path::step_of(&entry, h.state().facts(), action).unwrap();
            assert!(
                step(&h, at + 1).contains_rect(button),
                "{name} {primary}: {button:?}"
            );
        }
        // the pointer runs them too
        let mut h = dark(&f, "project/");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Build (B)")
            .click();
        h.run();
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Build")
            .click();
        h.run();
        assert!(f.dir.path().join("project-build.cia").is_file());
        let mut h = dark(&f, "game.cia");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Unpack")
            .click();
        h.run();
        assert!(f.dir.path().join("game v2.3.0/citrus.toml").is_file());
        let mut h = dark(&f, "hello.elf");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Create project")
            .click();
        h.run();
        assert!(f.dir.path().join("hello/citrus.toml").is_file());
        let mut h = dark(&f, "code.lz");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Decompress")
            .click();
        h.run();
        assert!(f.dir.path().join("code-decompressed.bin").is_file());
        let mut h = dark(&f, "game.cia");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Info (I)")
            .click();
        h.run();
        assert_eq!(h.state().pane, Pane::Report);
    }

    #[test]
    fn light_theme_raises_the_current_step_on_glass() {
        let f = fixture();
        let h = wide(state_at(&f, "project/"), egui::ThemePreference::Light);
        assert_eq!(step_holding(&h, "You are here"), 2);
        assert_eq!(step_holding(&h, "Done"), 1);
        let l = crate::look::Look::LIGHT;
        let rects: Vec<_> = h
            .output()
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::Rect(r) => Some(r),
                _ => None,
            })
            .collect();
        let near = |a: egui::Rect, b: egui::Rect| (a.min - b.min).length() < 1.0;
        assert!(
            rects.iter().any(|r| near(r.rect, step(&h, 2))
                && r.fill == l.glass_on_ground
                && r.stroke.color == l.edge_strong),
            "the current step is raised glass with the strong edge"
        );
        assert!(
            rects.iter().any(|r| near(r.rect, step(&h, 1))
                && r.fill == egui::Color32::TRANSPARENT
                && r.stroke.color == l.edge),
            "a done step has the glass edge"
        );
        let dashed = super::super::tests::painted_colours(&h.output().shapes)
            .contains(&super::PathLook::of(egui::Theme::Light).later);
        assert!(dashed, "a later step has its dashed edge");
    }

    #[test]
    fn the_path_keeps_its_dark_colours() {
        let d = super::PathLook::of(egui::Theme::Dark);
        assert_eq!(d.done, crate::look::Look::DARK.edge);
        assert_eq!(d.later, egui::Color32::from_white_alpha(46));
        assert_eq!(
            d.current,
            (
                crate::look::Look::DARK.glass_on_ground,
                egui::Color32::from_white_alpha(56)
            )
        );
        assert_eq!(d.chip, egui::Color32::from_white_alpha(26));
        assert_eq!(
            d.target_on,
            (
                egui::Color32::from_white_alpha(26),
                egui::Color32::from_white_alpha(102)
            )
        );
        assert_eq!(
            d.target_off,
            (
                egui::Color32::TRANSPARENT,
                egui::Color32::from_white_alpha(31)
            )
        );
    }

    #[test]
    fn every_view_renders_in_light() {
        let f = fixture();
        for (name, labels) in [
            ("game.cia", &["Step 1", "You are here"][..]),
            ("project/", &["Step 2", "Done", "You are here"][..]),
            ("notes.txt", &["Step 1"][..]),
        ] {
            let h = wide(state_at(&f, name), egui::ThemePreference::Light);
            super::super::tests::assert_reads_in_light(&h, labels);
        }
    }

    #[test]
    fn a_chosen_target_row_in_light_has_the_strong_edge_not_ink() {
        let f = fixture();
        let mut h = wide(state_at(&f, "project/"), egui::ThemePreference::Light);
        h.get_by_role_and_label(egui::accesskit::Role::Button, Target::Console.label())
            .click();
        h.run();
        let l = crate::look::Look::LIGHT;
        let p = crate::theme::palette(egui::Theme::Light);
        let build = step(&h, 3);
        let rows: Vec<_> = h
            .output()
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::Rect(r)
                    if build.contains_rect(r.rect)
                        && r.corner_radius == egui::CornerRadius::same(12) =>
                {
                    Some((r.fill, r.stroke.color))
                }
                _ => None,
            })
            .collect();
        assert!(rows.contains(&(l.selected, l.edge_strong)), "{rows:?}");
        assert!(
            rows.contains(&(egui::Color32::TRANSPARENT, l.edge)),
            "{rows:?}"
        );
        assert!(!rows.iter().any(|(_, e)| *e == p.outline), "{rows:?}");
    }

    #[test]
    fn a_long_path_and_its_note_do_not_overlap() {
        let f = fixture();
        let long = "0000/romfs/some/deeply/nested/folder/with/a/long/name/file.bin";
        let file = f.dir.path().join("project").join(long);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"edited").unwrap();
        let mut state = state_at(&f, "project/");
        state.settings.explain_steps = true;
        state.sync_form();
        state.load_files();
        state.tick();
        let h = wide(state, egui::ThemePreference::Dark);
        let note = h.get_by_label("Changed outside CitrusTool").rect();
        let shown = h.get_by_label_contains("file.bin").rect();
        assert!(!note.intersects(shown), "{note:?} {shown:?}");
        assert!(step(&h, 2).contains_rect(note), "{note:?}");
        assert!(step(&h, 2).contains_rect(shown), "{shown:?}");
    }

    /// The painted text of the action row `action`: its rectangle and its number of lines.
    fn action_text(h: &Harness<'_, GuiState>, action: QuickAction) -> (egui::Rect, usize) {
        let row = h
            .get_by_role_and_label(egui::accesskit::Role::Button, &named(action))
            .rect();
        h.output()
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::epaint::Shape::Text(t)
                    if t.galley.text().trim() == action.label()
                        && row.contains(t.visual_bounding_rect().center()) =>
                {
                    Some((t.visual_bounding_rect(), t.galley.rows.len()))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("{action:?} has no text"))
    }

    #[test]
    fn action_labels_stay_on_one_line_beside_their_icon() {
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        state.settings.explain_steps = true;
        let h = wide(state, egui::ThemePreference::Dark);
        assert!(h.query_by_label("Close the explanation").is_some());
        for action in h.state().quick_actions() {
            let row = h
                .get_by_role_and_label(egui::accesskit::Role::Button, &named(action))
                .rect();
            let (text, lines) = action_text(&h, action);
            assert_eq!(lines, 1, "{action:?} {text:?}");
            // the icon is painted 10 to 26 px from the row's left
            assert!(
                text.left() >= row.left() + 26.0,
                "{action:?} {text:?} {row:?}"
            );
            assert!(row.contains_rect(text), "{action:?} {text:?} {row:?}");
        }
    }

    #[test]
    fn a_card_in_the_path_leaves_its_purpose_to_the_step() {
        let f = fixture();
        let h = dark(&f, "game.cia");
        assert_eq!(h.state().action, Some(QuickAction::Unpack));
        assert!(
            h.query_by_label("Unpack into a project folder you can edit.")
                .is_none()
        );
        let mut h = dark(&f, "project/");
        h.key_press(egui::Key::B);
        h.run();
        assert!(
            h.query_by_label("Pack the project into an installable file.")
                .is_none()
        );
    }

    #[test]
    fn the_head_names_a_file_without_title_once() {
        let f = fixture();
        let h = dark(&f, "notes.txt");
        let library = h
            .get_by_role_and_label(egui::accesskit::Role::Button, "Folder path")
            .rect();
        let middle = h
            .query_all_by_label("notes.txt")
            .filter(|n| n.rect().left() > library.right())
            .count();
        assert_eq!(middle, 1);
    }

    #[test]
    fn undo_beside_another_question_says_to_answer_it() {
        let f = fixture();
        changed_with_original(&f);
        let mut state = state_at(&f, "project/");
        state.sync_form();
        state.confirm = Some(crate::state::Confirm {
            text: "Replace the mod?".into(),
            project: f.dir.path().join("project"),
            destination: Some(citrustool::front::settings::ModDestination::Folder),
            output: "out".into(),
        });
        state.ask_undo(A);
        assert!(
            matches!(&state.status,
                Some(crate::state::Status::Info(t)) if t == "Answer the open question first."),
            "{:?}",
            state.status
        );
    }

    #[test]
    fn esc_cancels_the_undo_question() {
        let f = fixture();
        changed_with_original(&f);
        let mut h = read(&f);
        h.get_by_role_and_label(egui::accesskit::Role::Button, &undo_name())
            .click();
        h.run();
        assert!(h.state().undo_question().is_some());
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(h.state().confirm.is_none());
        let project = f.dir.path().join("project");
        assert_eq!(std::fs::read(project.join(A)).unwrap(), b"edited");
    }

    #[test]
    fn very_wide_windows_keep_the_steps_narrow_and_centred() {
        let f = fixture();
        for card in [false, true] {
            let mut state = state_at(&f, "project/");
            state.theme = egui::ThemePreference::Dark;
            let mut h = harness_sized(state, 0.25, egui::vec2(3840.0, 2160.0));
            h.ctx.set_theme(egui::ThemePreference::Dark);
            // the middle's right edge: where a wide view puts its way back (the file view has
            // its own bar; the text card is still a wide view)
            h.key_press(egui::Key::W);
            h.run();
            let right = h.get_by_label("Back to the path").rect().right();
            h.key_press(egui::Key::Escape);
            h.run();
            if card {
                h.key_press(egui::Key::B);
            }
            h.run();
            let steps = [step(&h, 1), step(&h, 2), step(&h, 3)];
            for s in steps {
                assert!(s.width() <= 520.0 + 0.5, "{card} {steps:?}");
            }
            assert!(side_by_side(&h), "{card}");
            // the middle: from the heading's left to the way back's right
            let library = h
                .get_by_role_and_label(egui::accesskit::Role::Button, "Folder path")
                .rect();
            let heading = crate::ui::list::library_texts(h.state().listing.selected().unwrap()).0;
            let left = h
                .query_all_by_label(&heading)
                .map(|n| n.rect().left())
                .filter(|x| *x > library.right())
                .fold(f32::INFINITY, f32::min);
            let (before, after) = (steps[0].left() - left, right - steps[2].right());
            assert!((before - after).abs() <= 4.0, "{card} {before} {after}");
        }
    }

    /// The three scenarios at 1440 x 900 in dark, explanation column open, into
    /// `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_three_paths() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        changed_with_original(&f);
        for (name, png) in [
            ("game.cia", "gui-21-stage2-game.png"),
            ("project/", "gui-21-stage2-project.png"),
            ("notes.txt", "gui-21-stage2-file.png"),
        ] {
            let mut state = state_at(&f, name);
            state.settings.explain_steps = true;
            if name == "project/" {
                state.sync_form();
                state.load_files();
                state.tick();
            }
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
                    state,
                );
            h.run();
            h.render().unwrap().save(dir.join(png)).unwrap();
        }
    }

    /// The project's path at 1440 x 900 in light, explanation column open, into
    /// `$CITRUSTOOL_PNG_DIR` as `light-path.png` (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_path_in_light() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        changed_with_original(&f);
        let mut state = state_at(&f, "project/");
        state.settings.explain_steps = true;
        state.sync_form();
        state.load_files();
        state.tick();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1440.0, 900.0))
            .wgpu()
            .with_accessibility_check(false)
            .with_context_setup(|ctx| {
                crate::theme::install_fonts(ctx, false);
                crate::theme::install_style(ctx, egui::ThemePreference::Light);
            })
            .build_ui_state(
                |ui, state: &mut GuiState| super::super::draw(ui, state),
                state,
            );
        h.ctx.set_theme(egui::Theme::Light);
        h.run();
        h.render()
            .unwrap()
            .save(dir.join("light-path.png"))
            .unwrap();
    }
}
