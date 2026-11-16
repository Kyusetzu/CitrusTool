//! The folder list: titles and projects named as titles, one row each.

use citrustool::front::listing::{Entry, Listing};
use eframe::egui::{self, CornerRadius, FontFamily, RichText, Stroke, Ui};

use super::palette;
use crate::state::GuiState;
use crate::theme::MEDIUM;
use citrustool::front::listing::EntryKind;

/// The library's groups, in the order they are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Folders,
    Projects,
    GamesAndUpdates,
    Other,
}

impl Group {
    /// The header over the group's rows.
    pub fn title(self) -> &'static str {
        match self {
            Group::Folders => "Folders",
            Group::Projects => "Your projects",
            Group::GamesAndUpdates => "Games and updates",
            Group::Other => "Other files",
        }
    }
}

/// The group an entry is shown in.
pub fn group_of(kind: &EntryKind) -> Group {
    match kind {
        EntryKind::Parent | EntryKind::Folder => Group::Folders,
        EntryKind::Project => Group::Projects,
        EntryKind::Title(_) => Group::GamesAndUpdates,
        EntryKind::Elf
        | EntryKind::Code
        | EntryKind::ExportedCode
        | EntryKind::Other
        | EntryKind::Unreadable(_)
        | EntryKind::Pending => Group::Other,
    }
}

/// One line of the library: a group header or the entry at that index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    Header(Group),
    Entry(usize),
}

/// The lines in display order: each group that has entries, a header and then its entries in
/// the listing's own order. Entries keep their index in `entries`.
pub fn lines(entries: &[Entry]) -> Vec<Line> {
    let mut out = Vec::with_capacity(entries.len() + 4);
    for group in [
        Group::Folders,
        Group::Projects,
        Group::GamesAndUpdates,
        Group::Other,
    ] {
        let start = out.len();
        out.push(Line::Header(group));
        out.extend(
            entries
                .iter()
                .enumerate()
                .filter(|(_, e)| group_of(&e.kind) == group)
                .map(|(i, _)| Line::Entry(i)),
        );
        if out.len() == start + 1 {
            out.pop();
        }
    }
    out
}

/// The entry indices in display order.
fn shown_order(entries: &[Entry]) -> Vec<usize> {
    lines(entries)
        .into_iter()
        .filter_map(|l| match l {
            Line::Entry(i) => Some(i),
            Line::Header(_) => None,
        })
        .collect()
}

/// Moves the selection `delta` entries along the shown order.
pub fn move_shown(listing: &mut Listing, delta: isize) {
    let order = shown_order(&listing.entries);
    let at = order
        .iter()
        .position(|&i| i == listing.selected)
        .unwrap_or(0);
    if let Some(&i) = order.get(
        at.saturating_add_signed(delta)
            .min(order.len().saturating_sub(1)),
    ) {
        listing.selected = i;
    }
}

/// Selects the first shown entry.
pub fn home_shown(listing: &mut Listing) {
    if let Some(i) = shown_order(&listing.entries).first() {
        listing.selected = *i;
    }
}

/// Selects the last shown entry.
pub fn end_shown(listing: &mut Listing) {
    if let Some(i) = shown_order(&listing.entries).last() {
        listing.selected = *i;
    }
}

/// The height of one folder-list row: a name line and a detail line with padding, the same for
/// every row so that `show_rows` lays rows out exactly where they are drawn.
pub fn folder_row_height(style: &egui::Style) -> f32 {
    let body = egui::TextStyle::Body.resolve(style).size;
    (body * 1.3 * 2.0 + 10.0).round()
}

/// The height of a group header.
const HEADER_HEIGHT: f32 = 26.0;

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

/// What a library row and the editor's head show: `row_texts` with the parts of the detail line
/// joined by commas.
pub(super) fn library_texts(entry: &citrustool::front::listing::Entry) -> (String, Option<String>) {
    let (name, detail) = row_texts(entry);
    (name, detail.map(|d| d.replace(" · ", ", ")))
}

/// A library row's texts: `library_texts` with where the item stands on its path appended to the
/// detail line (alone and capitalised when there is no detail).
pub(super) fn library_row_texts(
    entry: &citrustool::front::listing::Entry,
) -> (String, Option<String>) {
    let (name, detail) = library_texts(entry);
    let detail = match (detail, citrustool::front::path::stand(&entry.kind)) {
        (Some(d), Some(s)) => Some(format!("{d}, {s}")),
        (None, Some(s)) => {
            let mut c = s.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect())
        }
        (d, None) => d,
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
    let lines = lines(&state.listing.entries);
    // a header is shorter than a row: each line's top is its place in the whole list, so that
    // only the visible lines are laid out
    let mut tops = Vec::with_capacity(lines.len() + 1);
    let mut y = 0.0;
    for line in &lines {
        tops.push(y);
        y += match line {
            Line::Header(_) => HEADER_HEIGHT,
            Line::Entry(_) => pitch,
        };
    }
    tops.push(y);
    let total = y;
    area.show_viewport(ui, |ui, view| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let origin = ui.cursor().top();
        if reveal && let Some(at) = lines.iter().position(|l| *l == Line::Entry(selected)) {
            let target = egui::Rect::from_min_size(
                egui::pos2(ui.max_rect().left(), origin + tops[at]),
                egui::vec2(1.0, row),
            );
            ui.scroll_to_rect(target, Some(egui::Align::Center));
        }
        let first = tops.partition_point(|&t| t <= view.top()).saturating_sub(1);
        let end = tops
            .partition_point(|&t| t < view.bottom())
            .min(lines.len());
        ui.set_height(total);
        ui.add_space(tops[first]);
        for line in &lines[first..end.max(first)] {
            let i = match *line {
                Line::Header(group) => {
                    let (rect, response) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), HEADER_HEIGHT),
                        egui::Sense::hover(),
                    );
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::accesskit::Role::Heading,
                            true,
                            group.title(),
                        )
                    });
                    ui.painter().text(
                        egui::pos2(rect.left() + 12.0, rect.bottom() - 4.0),
                        egui::Align2::LEFT_BOTTOM,
                        group.title(),
                        egui::TextStyle::Small.resolve(ui.style()),
                        p.on_surface_variant,
                    );
                    continue;
                }
                Line::Entry(i) => i,
            };
            let entry = &state.listing.entries[i];
            let selected = state.listing.selected == i;
            // the click rect is the row; the gap below it is spaced, not clickable
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(ui.available_width(), row), egui::Sense::click());
            ui.add_space(pitch - row);
            // the selection shows by tone and outline; the only ink fill stays the primary action.
            // Light: the white row carries the strong glass edge, an ink outline would be too hard
            if selected {
                let edge = if ui.visuals().dark_mode {
                    p.on_surface
                } else {
                    crate::look::Look::LIGHT.edge_strong
                };
                ui.painter().rect(
                    rect,
                    CornerRadius::same(12),
                    p.container_highest,
                    Stroke::new(1.0, edge),
                    egui::StrokeKind::Inside,
                );
            } else if response.hovered() {
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(12), p.container_high);
            }
            // painted, not labelled: the row itself is the one accessible node, named by its file
            let (name, detail) = library_row_texts(entry);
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

#[cfg(test)]
mod tests {
    use super::*;
    use citrustool::front::listing::{Entry, EntryKind};

    /// The outline of the selected library row in `theme`.
    fn selected_row_edge(theme: egui::Theme) -> Vec<egui::Color32> {
        let f = super::super::tests::fixture();
        let mut state = super::super::tests::state_at(&f, "project/");
        state.theme = theme.into();
        let mut h = super::super::tests::harness(state);
        h.ctx.set_theme(theme);
        h.run();
        let fill = crate::theme::palette(theme).container_highest;
        h.output()
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::Rect(r)
                    if r.fill == fill && r.corner_radius == CornerRadius::same(12) =>
                {
                    Some(r.stroke.color)
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_selected_row_has_the_glass_edge_in_light_and_ink_in_dark() {
        let light = selected_row_edge(egui::Theme::Light);
        assert_eq!(light, vec![crate::look::Look::LIGHT.edge_strong]);
        let dark = selected_row_edge(egui::Theme::Dark);
        assert_eq!(dark, vec![crate::look::Look::DARK.text]);
    }

    #[test]
    fn every_view_renders_in_light() {
        let f = super::super::tests::fixture();
        let mut h = super::super::tests::harness(super::super::tests::state_at(&f, "project/"));
        super::super::tests::to_light(&mut h);
        super::super::tests::assert_reads_in_light(&h, &["project", "Files (F)"]);
    }

    fn entry(kind: EntryKind) -> Entry {
        Entry {
            name: format!("{kind:?}"),
            path: "x".into(),
            kind,
            title: None,
        }
    }

    #[test]
    fn group_of_maps_every_kind() {
        use EntryKind::*;
        for (kind, group) in [
            (Parent, Group::Folders),
            (Folder, Group::Folders),
            (Project, Group::Projects),
            (
                Title(citrus_core::detect::FileKind::Cia),
                Group::GamesAndUpdates,
            ),
            (Elf, Group::Other),
            (Code, Group::Other),
            (ExportedCode, Group::Other),
            (Other, Group::Other),
            (Unreadable("x".into()), Group::Other),
            (Pending, Group::Other),
        ] {
            assert_eq!(group_of(&kind), group, "{kind:?}");
        }
    }

    #[test]
    fn groups_show_only_when_they_have_rows() {
        let entries = vec![
            entry(EntryKind::Other),
            entry(EntryKind::Folder),
            entry(EntryKind::Other),
            entry(EntryKind::Title(citrus_core::detect::FileKind::Cia)),
            entry(EntryKind::Project),
        ];
        assert_eq!(
            lines(&entries),
            vec![
                Line::Header(Group::Folders),
                Line::Entry(1),
                Line::Header(Group::Projects),
                Line::Entry(4),
                Line::Header(Group::GamesAndUpdates),
                Line::Entry(3),
                Line::Header(Group::Other),
                Line::Entry(0),
                Line::Entry(2),
            ]
        );
        assert!(lines(&[]).is_empty());
    }
}
