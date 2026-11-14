//! The sidebar: the folder path, the library, and below it the quick actions of the selection.

use eframe::egui::{self, RichText, Ui};

use super::{list, palette};
use crate::state::GuiState;
use citrustool::front::actions::QuickAction;

/// The height of one quick-action row.
const ACTION_ROW: f32 = 30.0;

/// The width of the "Change…" button.
const CHANGE_WIDTH: f32 = 76.0;

/// The folder path (muted, mono, shortened at the start when not being edited) and "Change…".
fn header(ui: &mut Ui, state: &mut GuiState) {
    let p = palette(ui);
    ui.horizontal(|ui| {
        let spacing = ui.spacing().item_spacing.x;
        let width = (ui.available_width() - CHANGE_WIDTH - spacing).max(60.0);
        let font = egui::TextStyle::Monospace.resolve(ui.style());
        let id = egui::Id::unique("library_folder_path");
        let editing_key = id.with("editing");
        let editing = ui
            .data(|d| d.get_temp::<bool>(editing_key))
            .unwrap_or(false);
        if editing {
            let field = ui.add(
                egui::TextEdit::singleline(&mut state.path_input)
                    .id(id)
                    .font(font)
                    .text_color(p.on_surface_variant)
                    .desired_width(width),
            );
            field.widget_info(|| {
                egui::WidgetInfo::labeled(egui::accesskit::Role::TextInput, true, "Folder path")
            });
            if field.lost_focus() {
                if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    state.open_typed();
                }
                ui.data_mut(|d| d.insert_temp(editing_key, false));
            }
        } else {
            // the shortened path is only painted; the edit field always holds the full path
            let full = state.listing.dir.display().to_string();
            let shown = shorten_start(ui, &full, &font, width - 16.0);
            let (rect, label) =
                ui.allocate_exact_size(egui::vec2(width, 24.0), egui::Sense::click());
            label.widget_info(|| {
                egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, "Folder path")
            });
            ui.painter().rect_filled(rect, 6, p.container_high);
            ui.painter().text(
                egui::pos2(rect.left() + 8.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                shown,
                font,
                p.on_surface_variant,
            );
            let reached = ui.memory(|m| m.has_focus(label.id));
            if label.clicked() || reached {
                state.path_input = full;
                ui.data_mut(|d| d.insert_temp(editing_key, true));
                ui.memory_mut(|m| m.request_focus(id));
                ui.request_repaint();
            }
            label.on_hover_text(state.listing.dir.display().to_string());
        }
        let change = ui
            .add(egui::Button::new("Change…").min_size(egui::vec2(CHANGE_WIDTH, 0.0)))
            .on_hover_text("Open folder");
        change.widget_info(|| {
            egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, "Open folder")
        });
        if change.clicked()
            && let Some(dir) = rfd::FileDialog::new()
                .set_directory(&state.listing.dir)
                .pick_folder()
        {
            state.open(dir);
        }
    });
}

/// `text` with its start cut to "…" so that it fits `width` in `font`.
fn shorten_start(ui: &Ui, text: &str, font: &egui::FontId, width: f32) -> String {
    let fits = |s: &str| {
        ui.painter()
            .layout_no_wrap(s.to_string(), font.clone(), egui::Color32::WHITE)
            .size()
            .x
            <= width
    };
    if fits(text) {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut lo, mut hi) = (0, chars.len());
    // the fewest characters cut so that "…" and the rest fit
    while lo < hi {
        let mid = (lo + hi) / 2;
        let candidate: String = std::iter::once('…')
            .chain(chars[mid..].iter().copied())
            .collect();
        if fits(&candidate) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    std::iter::once('…')
        .chain(chars[lo..].iter().copied())
        .collect()
}

/// The list, with the selection's quick actions underneath.
pub(super) fn sidebar(ui: &mut Ui, state: &mut GuiState) {
    let p = palette(ui);
    let actions = state.quick_actions();
    let spacing = ui.spacing().item_spacing.y;
    let panel = if actions.is_empty() {
        0.0
    } else {
        actions.len() as f32 * (ACTION_ROW + spacing) + 16.0
    };
    header(ui, state);
    let list_height = (ui.available_height() - panel).max(80.0);
    ui.allocate_ui(egui::vec2(ui.available_width(), list_height), |ui| {
        list::folder_list(ui, state);
    });
    if actions.is_empty() {
        return;
    }
    ui.separator();
    for action in actions {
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
        ui.painter().extend(icon(action, at, p.on_surface_variant));
        let name = format!("{} ({})", action.label(), action.key());
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, &name));
        if response.clicked() {
            state.choose_action(action);
        }
    }
}

/// The outline icon of `action` in `rect`, drawn in `colour`: simple strokes in the spirit of
/// Material's outlined icons, so no icon font is needed.
pub(super) fn icon(
    action: QuickAction,
    rect: egui::Rect,
    colour: egui::Color32,
) -> Vec<egui::Shape> {
    let stroke = egui::Stroke::new(1.5, colour);
    let c = rect.center();
    let at = |x: f32, y: f32| c + egui::vec2(x, y) * (rect.width() / 16.0);
    let line = |points: Vec<egui::Pos2>| egui::Shape::line(points, stroke);
    let closed = |points: Vec<egui::Pos2>| egui::Shape::closed_line(points, stroke);
    let r = rect.width() / 16.0;
    match action {
        // a box with an arrow leaving it
        QuickAction::Unpack => vec![
            closed(vec![
                at(-6.0, -1.0),
                at(6.0, -1.0),
                at(6.0, 6.0),
                at(-6.0, 6.0),
            ]),
            line(vec![at(0.0, 3.0), at(0.0, -7.0)]),
            line(vec![at(-3.0, -4.0), at(0.0, -7.0), at(3.0, -4.0)]),
        ],
        // arrows apart: the code grows back to its size
        QuickAction::Decompress => vec![
            line(vec![at(-7.0, 0.0), at(7.0, 0.0)]),
            line(vec![at(-4.0, -3.0), at(-7.0, 0.0), at(-4.0, 3.0)]),
            line(vec![at(4.0, -3.0), at(7.0, 0.0), at(4.0, 3.0)]),
        ],
        // an i in a circle
        QuickAction::Info => vec![
            egui::Shape::circle_stroke(c, 7.0 * r, stroke),
            line(vec![at(0.0, -1.0), at(0.0, 4.0)]),
            egui::Shape::circle_filled(at(0.0, -3.8), 1.0 * r, colour),
        ],
        // a shield with a check
        QuickAction::Verify => vec![
            closed(vec![
                at(0.0, -7.0),
                at(6.0, -4.5),
                at(5.0, 2.5),
                at(0.0, 7.0),
                at(-5.0, 2.5),
                at(-6.0, -4.5),
            ]),
            line(vec![at(-2.8, 0.0), at(-0.6, 2.4), at(3.0, -2.0)]),
        ],
        // a paper plane
        QuickAction::Send => vec![
            closed(vec![
                at(-7.0, -1.0),
                at(7.0, -6.0),
                at(2.0, 7.0),
                at(-1.0, 1.5),
            ]),
            line(vec![at(-1.0, 1.5), at(7.0, -6.0)]),
        ],
        // </>
        QuickAction::Elf => vec![
            line(vec![at(-3.5, -5.0), at(-7.0, 0.0), at(-3.5, 5.0)]),
            line(vec![at(3.5, -5.0), at(7.0, 0.0), at(3.5, 5.0)]),
            line(vec![at(1.5, -6.0), at(-1.5, 6.0)]),
        ],
        // a hammer
        QuickAction::Build => vec![
            closed(vec![
                at(-6.0, -6.0),
                at(2.0, -6.0),
                at(2.0, -2.0),
                at(-6.0, -2.0),
            ]),
            line(vec![at(-2.0, -2.0), at(-2.0, 7.0)]),
            line(vec![at(2.0, -4.0), at(5.0, -4.0)]),
        ],
        // stacked layers
        QuickAction::Mod => vec![
            closed(vec![
                at(0.0, -7.0),
                at(7.0, -3.5),
                at(0.0, 0.0),
                at(-7.0, -3.5),
            ]),
            line(vec![at(-7.0, 0.5), at(0.0, 4.0), at(7.0, 0.5)]),
            line(vec![at(-7.0, 4.0), at(0.0, 7.5), at(7.0, 4.0)]),
        ],
        // a folder
        QuickAction::Files => vec![closed(vec![
            at(-7.0, -5.0),
            at(-2.0, -5.0),
            at(0.0, -3.0),
            at(7.0, -3.0),
            at(7.0, 6.0),
            at(-7.0, 6.0),
        ])],
        // lines of text in a speech bubble
        QuickAction::Text => vec![
            closed(vec![
                at(-7.0, -6.0),
                at(7.0, -6.0),
                at(7.0, 3.0),
                at(-1.0, 3.0),
                at(-5.0, 7.0),
                at(-5.0, 3.0),
                at(-7.0, 3.0),
            ]),
            line(vec![at(-4.0, -3.0), at(4.0, -3.0)]),
            line(vec![at(-4.0, 0.0), at(2.0, 0.0)]),
        ],
        // a picture: a frame, a hill and the sun
        QuickAction::Textures => vec![
            closed(vec![
                at(-7.0, -6.0),
                at(7.0, -6.0),
                at(7.0, 6.0),
                at(-7.0, 6.0),
            ]),
            line(vec![
                at(-7.0, 4.0),
                at(-2.0, -1.0),
                at(2.0, 3.0),
                at(4.0, 1.0),
                at(7.0, 4.0),
            ]),
            closed(vec![
                at(2.0, -4.0),
                at(4.0, -4.0),
                at(4.0, -2.0),
                at(2.0, -2.0),
            ]),
        ],
        // a cube
        QuickAction::Models => vec![
            closed(vec![
                at(-5.0, -3.0),
                at(0.0, -6.0),
                at(5.0, -3.0),
                at(5.0, 3.0),
                at(0.0, 6.0),
                at(-5.0, 3.0),
            ]),
            line(vec![at(-5.0, -3.0), at(0.0, 0.0), at(5.0, -3.0)]),
            line(vec![at(0.0, 0.0), at(0.0, 6.0)]),
        ],
        // a speaker and a sound wave
        QuickAction::Audio => vec![
            closed(vec![
                at(-7.0, -2.0),
                at(-4.0, -2.0),
                at(0.0, -6.0),
                at(0.0, 6.0),
                at(-4.0, 2.0),
                at(-7.0, 2.0),
            ]),
            line(vec![
                at(3.0, -3.0),
                at(4.0, -1.0),
                at(4.0, 1.0),
                at(3.0, 3.0),
            ]),
            line(vec![
                at(5.5, -5.5),
                at(7.0, -2.0),
                at(7.0, 2.0),
                at(5.5, 5.5),
            ]),
        ],
        // a plus
        QuickAction::New => vec![
            line(vec![at(0.0, -6.0), at(0.0, 6.0)]),
            line(vec![at(-6.0, 0.0), at(6.0, 0.0)]),
        ],
    }
}
