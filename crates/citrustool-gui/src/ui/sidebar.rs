//! The sidebar: the folder path and the library.

use eframe::egui::{self, Ui};

use super::list;
use crate::icons::Icon;
use crate::state::GuiState;
use crate::widgets;
use citrustool::front::actions::QuickAction;

/// The library's title, the folder path (mono, shortened at the start when not being edited)
/// and the button that opens another folder.
fn header(ui: &mut Ui, state: &mut GuiState) {
    let t = crate::look::of(ui);
    let r = &t.roles;
    ui.horizontal(|ui| {
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new("Library")
                .font(t.type_scale.title_medium.font())
                .color(r.on_surface),
        );
    });
    ui.horizontal(|ui| {
        let height = t.size.button;
        let spacing = ui.spacing().item_spacing.x;
        let width = (ui.available_width() - t.size.button - spacing).max(60.0);
        let font = egui::TextStyle::Monospace.resolve(ui.style());
        let id = egui::Id::unique("library_folder_path");
        let editing_key = id.with("editing");
        let editing = ui
            .data(|d| d.get_temp::<bool>(editing_key))
            .unwrap_or(false);
        if editing {
            let field = ui.add(super::text_input(
                egui::TextEdit::singleline(&mut state.path_input)
                    .id(id)
                    .font(font)
                    .text_color(r.on_surface)
                    .min_size(egui::vec2(0.0, height))
                    .align(egui::Align2::LEFT_CENTER)
                    .desired_width(width),
            ));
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
            let shown = shorten_start(ui, &full, &font, width - 24.0);
            let (rect, label) =
                ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
            label.widget_info(|| {
                egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, "Folder path")
            });
            let round = egui::CornerRadius::same(t.radius.full);
            ui.painter()
                .rect_filled(rect, round, r.surface_container_high);
            super::paint_state_layer(ui, &label, r.on_surface, round);
            ui.painter().text(
                egui::pos2(rect.left() + 12.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                shown,
                font,
                r.on_surface_variant,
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
            .add(widgets::icon_button(
                &t,
                Icon::CreateNewFolder,
                "Open folder",
            ))
            .on_hover_text("Open folder");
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
            .layout_no_wrap(s.to_string(), font.clone(), egui::Color32::PLACEHOLDER)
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

/// The folder path and the library, over the whole height of the sidebar.
pub(super) fn sidebar(ui: &mut Ui, state: &mut GuiState) {
    // the list's scroll bar has the room at the right of the rows
    egui::Frame::new()
        .inner_margin(egui::Margin {
            right: crate::theme::SCROLL_GUTTER as i8,
            ..egui::Margin::ZERO
        })
        .show(ui, |ui| header(ui, state));
    list::folder_list(ui, state);
}

/// The symbol of `action`.
pub(super) fn icon(action: QuickAction) -> Icon {
    match action {
        QuickAction::Unpack => Icon::Unarchive,
        QuickAction::Decompress => Icon::ArrowRange,
        QuickAction::Info => Icon::Info,
        QuickAction::Verify => Icon::VerifiedUser,
        QuickAction::Send => Icon::Send,
        QuickAction::Elf => Icon::Code,
        QuickAction::Build => Icon::Hardware,
        QuickAction::Mod => Icon::Layers,
        QuickAction::Files => Icon::Folder,
        QuickAction::Text => Icon::Chat,
        QuickAction::Textures => Icon::Image,
        QuickAction::Archives => Icon::Inventory2,
        QuickAction::Models => Icon::DeployedCode,
        QuickAction::Audio => Icon::VolumeUp,
        QuickAction::New => Icon::Add,
    }
}
