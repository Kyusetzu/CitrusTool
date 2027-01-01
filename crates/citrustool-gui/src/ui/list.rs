//! The folder list: titles and projects named as titles, one row each.

use citrustool::front::listing::{Entry, Listing};
use eframe::egui::{self, Color32, Ui};

use crate::icons::Icon;
use crate::scheme::Roles;
use crate::state::GuiState;
use crate::widgets;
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

/// The symbol of an entry and its tile: games on the primary container, projects on the
/// secondary, everything else on the tertiary.
pub(super) fn tile(kind: &EntryKind, r: &Roles) -> (Icon, Color32, Color32) {
    use citrus_core::detect::FileKind;
    let icon = match kind {
        EntryKind::Parent => Icon::ArrowUpward,
        EntryKind::Folder => Icon::Folder,
        EntryKind::Project => Icon::FolderOpen,
        EntryKind::Title(FileKind::Ncsd) => Icon::SdCard,
        EntryKind::Title(_) => Icon::SportsEsports,
        EntryKind::Elf | EntryKind::Code | EntryKind::ExportedCode => Icon::Code,
        EntryKind::Other => Icon::Draft,
        EntryKind::Unreadable(_) => Icon::Error,
        EntryKind::Pending => Icon::HourglassTop,
    };
    let (fill, on) = match group_of(kind) {
        Group::GamesAndUpdates => (r.primary_container, r.on_primary_container),
        Group::Projects => (r.secondary_container, r.on_secondary_container),
        Group::Folders | Group::Other => (r.tertiary_container, r.on_tertiary_container),
    };
    (icon, fill, on)
}

/// The height of a folder's row: M3's one-line row.
pub fn folder_row_height() -> f32 {
    crate::look::SIZE.list_row_one_line
}

/// The height of an entry's row: folders take one line, titles, projects and files two. The
/// list lays rows out by it, so it is exactly what is drawn.
fn row_height(entry: &Entry) -> f32 {
    match group_of(&entry.kind) {
        Group::Folders => folder_row_height(),
        _ => crate::look::SIZE.list_row,
    }
}

/// The height of a group header.
const HEADER_HEIGHT: f32 = 28.0;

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
    let t = crate::look::of(ui);
    let r = &t.roles;
    let mut clicked = None;
    let mut activated = None;
    let reveal = std::mem::take(&mut state.reveal_selection);
    let gap = ui.spacing().item_spacing.y;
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
            Line::Entry(i) => row_height(&state.listing.entries[*i]) + gap,
        };
    }
    tops.push(y);
    let total = y;
    area.show_viewport(ui, |ui, view| {
        ui.spacing_mut().item_spacing.y = 0.0;
        // the scroll bar stands beside the rows
        ui.set_max_width(ui.available_width() - crate::theme::SCROLL_GUTTER);
        let origin = ui.cursor().top();
        if reveal && let Some(at) = lines.iter().position(|l| *l == Line::Entry(selected)) {
            let target = egui::Rect::from_min_size(
                egui::pos2(ui.max_rect().left(), origin + tops[at]),
                egui::vec2(1.0, tops[at + 1] - tops[at] - gap),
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
                        egui::pos2(rect.left() + 12.0, rect.bottom() - 6.0),
                        egui::Align2::LEFT_BOTTOM,
                        group.title(),
                        t.type_scale.label_medium.font(),
                        r.on_surface_variant,
                    );
                    continue;
                }
                Line::Entry(i) => i,
            };
            let entry = &state.listing.entries[i];
            let selected = state.listing.selected == i;
            let (name, detail) = library_row_texts(entry);
            let (icon, fill, on) = tile(&entry.kind, r);
            // the row itself is the one accessible node, named by its file
            let mut line = widgets::list_row(&t, &name)
                .icon(icon)
                .name(&entry.name)
                .role(egui::Role::ListItem)
                .selected(selected);
            if group_of(&entry.kind) != Group::Folders {
                line = line.tile(fill, on);
            }
            if let Some(detail) = detail {
                line = line.supporting(&detail);
            }
            if matches!(entry.kind, EntryKind::Unreadable(_)) {
                line = line.supporting_colour(r.error);
            }
            // the click rect is the row; the gap below it is spaced, not clickable
            let response = ui.add(line);
            ui.add_space(gap);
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

    use super::super::tests::{fixture, harness, painted_rects, roles_in, state_at};
    use egui_kittest::kittest::Queryable;

    #[test]
    fn library_selection_uses_secondary_container() {
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let f = fixture();
            let mut state = state_at(&f, "project/");
            state.theme = theme.into();
            let mut h = harness(state);
            h.ctx.set_theme(theme);
            h.run();
            let r = roles_in(&h.ctx, theme);
            let row = |name: &str| {
                h.get_by_role_and_label(egui::accesskit::Role::ListItem, name)
                    .rect()
            };
            let selected: Vec<_> = h
                .output()
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::epaint::Shape::Rect(s) if s.fill == r.secondary_container => Some(s),
                    _ => None,
                })
                .filter(|s| s.rect.width() > 100.0 && s.rect.height() > 40.0)
                .collect();
            assert_eq!(selected.len(), 1, "{theme:?}");
            assert_eq!(selected[0].rect, row("project/"));
            assert_eq!(selected[0].corner_radius, egui::CornerRadius::same(255));
            // the tiles are tinted by kind
            for (name, tint) in [
                ("game.cia", r.primary_container),
                // on the selection's own container a tinted tile would vanish
                ("project/", r.surface_container_lowest),
                ("notes.txt", r.tertiary_container),
            ] {
                let at = row(name);
                assert!(
                    painted_rects(&h.output().shapes).iter().any(|(t, fill)| {
                        *fill == tint && t.size() == egui::vec2(40.0, 40.0) && at.contains_rect(*t)
                    }),
                    "{theme:?} {name}"
                );
            }
            assert_eq!(
                super::tile(&EntryKind::Project, &r).1,
                r.secondary_container
            );
        }
    }

    #[test]
    fn a_focused_row_shows_the_ring_inside_the_list() {
        let f = fixture();
        let mut h = harness(state_at(&f, "project/"));
        let row = h.get_by_role_and_label(egui::accesskit::Role::ListItem, "game.cia");
        row.focus();
        let rect = row.rect();
        h.run();
        let primary = roles_in(&h.ctx, h.ctx.theme()).primary;
        assert!(h.output().shapes.iter().any(|s| match &s.shape {
            egui::epaint::Shape::Rect(r) =>
                r.stroke.color == primary
                    && r.stroke.width == 2.0
                    && rect.contains_rect(r.visual_bounding_rect())
                    && s.clip_rect.contains_rect(r.visual_bounding_rect()),
            _ => false,
        }));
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
            needs_keys: false,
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
