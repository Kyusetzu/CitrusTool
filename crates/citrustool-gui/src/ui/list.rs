//! The folder list: titles and projects named as titles, one row each.

use eframe::egui::{self, CornerRadius, FontFamily, RichText, Stroke, Ui};

use super::palette;
use crate::state::GuiState;
use crate::theme::MEDIUM;
use citrustool::front::listing::EntryKind;

/// The height of one folder-list row: a name line and a detail line with padding, the same for
/// every row so that `show_rows` lays rows out exactly where they are drawn.
pub fn folder_row_height(style: &egui::Style) -> f32 {
    let body = egui::TextStyle::Body.resolve(style).size;
    (body * 1.3 * 2.0 + 10.0).round()
}

/// What a row shows: the title's clean name (or the file name), and the muted line under it with
/// what is known about the title or why it cannot be read.
pub fn row_texts(entry: &citrustool::front::listing::Entry) -> (String, Option<String>) {
    let name = entry
        .title
        .as_ref()
        .map_or_else(|| entry.name.clone(), |t| t.name.clone());
    let detail = match (&entry.kind, &entry.title) {
        (EntryKind::Unreadable(reason), _) => Some(reason.clone()),
        (EntryKind::Pending, _) => Some("…".into()),
        (kind @ (EntryKind::Elf | EntryKind::ExportedCode | EntryKind::Code), _) => {
            citrustool::front::listing::kind_detail(kind).map(str::to_string)
        }
        (_, Some(title)) => Some(title.detail()).filter(|d| !d.is_empty()),
        _ => None,
    };
    (name, detail)
}

/// The tooltip of a row: the file name, and the title ID when known.
pub(super) fn row_tooltip(entry: &citrustool::front::listing::Entry) -> String {
    match entry.title.as_ref().and_then(|t| t.title_id) {
        Some(id) => format!("{}\nTitle ID {id:016X}", entry.name),
        None => entry.name.clone(),
    }
}

pub(super) fn folder_list(ui: &mut Ui, state: &mut GuiState) {
    let p = palette(ui);
    let row = folder_row_height(ui.style());
    let mut clicked = None;
    let mut activated = None;
    let reveal = std::mem::take(&mut state.reveal_selection);
    let pitch = row + ui.spacing().item_spacing.y;
    let selected = state.listing.selected;
    let area = egui::ScrollArea::vertical().auto_shrink(false);
    area.show_rows(ui, row, state.listing.entries.len(), |ui, rows| {
        if reveal {
            // only visible rows are laid out: the selected row's place follows from the first
            // row shown, and the scroll area keeps the target inside its range
            let top = ui.cursor().top() - rows.start as f32 * pitch;
            let target = egui::Rect::from_min_size(
                egui::pos2(ui.max_rect().left(), top + selected as f32 * pitch),
                egui::vec2(1.0, row),
            );
            ui.scroll_to_rect(target, Some(egui::Align::Center));
        }
        for i in rows {
            let entry = &state.listing.entries[i];
            let selected = state.listing.selected == i;
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(ui.available_width(), row), egui::Sense::click());
            // the selection shows by tone and outline; the only ink fill stays the primary action
            if selected {
                ui.painter().rect(
                    rect,
                    CornerRadius::same(12),
                    p.container_highest,
                    Stroke::new(1.0, p.on_surface),
                    egui::StrokeKind::Inside,
                );
            } else if response.hovered() {
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(12), p.container_high);
            }
            // painted, not labelled: the row itself is the one accessible node, named by its file
            let (name, detail) = row_texts(entry);
            let family = if selected || entry.kind == EntryKind::Project {
                FontFamily::Name(MEDIUM.into())
            } else {
                FontFamily::Proportional
            };
            let inner = rect.shrink2(egui::vec2(12.0, 5.0));
            let line = |text: String, family: FontFamily| {
                egui::WidgetText::from(RichText::new(text).family(family)).into_galley(
                    ui,
                    Some(egui::TextWrapMode::Truncate),
                    inner.width(),
                    egui::TextStyle::Body,
                )
            };
            let name = line(name, family);
            match detail {
                None => {
                    let top = inner.center().y - name.size().y / 2.0;
                    ui.painter()
                        .galley(egui::pos2(inner.left(), top), name, p.on_surface);
                }
                Some(detail) => {
                    let colour = if matches!(entry.kind, EntryKind::Unreadable(_)) {
                        p.error
                    } else {
                        p.on_surface_variant
                    };
                    let detail = line(detail, FontFamily::Proportional);
                    let gap = (inner.height() - name.size().y - detail.size().y).max(0.0) / 2.0;
                    let below = inner.top() + gap + name.size().y;
                    ui.painter().galley(
                        egui::pos2(inner.left(), inner.top() + gap),
                        name,
                        p.on_surface,
                    );
                    ui.painter()
                        .galley(egui::pos2(inner.left(), below), detail, colour);
                }
            }
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::ListItem, true, selected, &entry.name)
            });
            let response = response.on_hover_text(row_tooltip(entry));
            if response.double_clicked() {
                activated = Some(i);
            } else if response.clicked() {
                clicked = Some(i);
            }
        }
    });
    if let Some(i) = clicked {
        state.listing.selected = i;
        state.listing.resolve_selected();
    }
    if let Some(i) = activated {
        state.activate(i);
    }
}
