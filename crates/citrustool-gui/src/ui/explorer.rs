//! The file view's left side: the explorer (the project's name, a search, the category chips,
//! Only changes, Refresh and the tree) or the rail it folds to with Ctrl B.

use eframe::egui::{self, Align, Layout, RichText, Ui};

use super::list::library_texts;
use crate::icons::Icon;
use crate::state::GuiState;
use crate::widgets;

/// The explorer's width when it opens (the narrow one in a window that would leave the file too
/// little), and the range it is resized in.
pub(super) const WIDTH: f32 = 320.0;
pub(super) const NARROW_WIDTH: f32 = 270.0;
pub(super) const NARROW_WINDOW: f32 = 1000.0;
pub(super) const WIDTH_RANGE: std::ops::RangeInclusive<f32> = 220.0..=420.0;
/// The rail's width.
pub(super) const RAIL: f32 = 56.0;

/// The name of the button that folds the explorer, and of the one that unfolds it.
const HIDE: &str = shortcut!("Hide files (", " B)");
const SHOW: &str = shortcut!("Show files (", " B)");

/// The explorer of the open project.
pub(super) fn explorer(ui: &mut Ui, state: &mut GuiState) {
    let Some(project) = state.open.as_ref().map(|o| o.project.clone()) else {
        return;
    };
    let name = state
        .listing
        .selected()
        .map(|e| library_texts(e).0)
        .unwrap_or_default();
    let t = crate::look::of(ui);
    let pane_height = ui.available_height();
    head(ui, state, &name);
    ui.add_space(2.0);
    // the scroll bar's gutter lies beside the rows; the head keeps clear of it
    let gutter = crate::theme::SCROLL_GUTTER;
    let width = ui.available_width() - gutter;
    ui.allocate_ui(egui::vec2(width, t.size.search), |ui| {
        widgets::search_pill(ui, &t, &mut state.explorer_query, "Search files", None);
    });
    if !super::files::reading(ui, state, &project) {
        return;
    }
    // the kinds of unfolded archives arrive in the background
    if state.poll_archives() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
    }
    let idle = state.running().is_none();
    let mut refresh = false;
    if let Some(view) = state.files.as_mut() {
        refresh = filters(ui, view, idle, pane_height, width);
    }
    // the tree for the query and the chip, filtered again only when they or the files change
    let query = state.explorer_query.trim().to_lowercase();
    let Some(view) = state.files.as_ref() else {
        return;
    };
    // the text files inside archives arrive later, and a chip counts them
    let texts = state
        .texts
        .iter()
        .find(|t| t.project == project)
        .map(|t| (t.entries.len(), t.text.index_ready()));
    let key = crate::state::ExplorerKey {
        project: project.clone(),
        stamp: view.stamp,
        changed: view.changed,
        only_changes: view.only_changes,
        query: query.clone(),
        show: view.show,
        texts,
        archives: state.archives_generation,
    };
    let tree = match state.explorer_tree.take() {
        Some((was, tree)) if was == key => tree,
        _ => {
            let base = if view.only_changes {
                &view.changes
            } else {
                &view.tree
            };
            state.explorer_filters += 1;
            let found = citrustool::front::files::filter_tree(base, &query, None);
            // empty archive slots stay out of sight: their archive's details count them
            let found = citrustool::front::files::hide_empty(found);
            // the chip in the GUI's rows, which know what an archive holds besides its kind
            super::files::chip_filter(state, &project, found)
        }
    };
    egui::ScrollArea::vertical()
        .id_salt("explorer-tree")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width() - gutter);
            super::files::tree(ui, state, &project, &tree, !query.is_empty());
        });
    state.explorer_tree = Some((key, tree));
    if refresh {
        state.refresh_files();
    }
}

/// The height the tree keeps under the chips, and the pane's height below which they always take
/// one row.
const TREE_LEFT: f32 = 120.0;
const LOW_PANE: f32 = 400.0;
/// The room around the chips for their focus rings.
const CHIP_RING: f32 = 4.0;
const CHIP_GAP: egui::Vec2 = egui::vec2(6.0, 4.0);
/// What Refresh does.
const REFRESH_HINT: &str = "Read the project's files again";

/// The category chips, Only changes and Refresh: the chips wrapped over a row of the other two,
/// or in a low pane all in one row that scrolls sideways. Returns whether to refresh.
fn filters(
    ui: &mut Ui,
    view: &mut crate::state::FilesView,
    idle: bool,
    pane_height: f32,
    width: f32,
) -> bool {
    let t = crate::look::of(ui);
    let room = ui.available_height() - t.size.button - TREE_LEFT;
    if pane_height < LOW_PANE || chips_height(ui, view, width - 2.0 * CHIP_RING) > room {
        return one_row(ui, view, idle, width);
    }
    egui::Frame::new()
        .inner_margin(egui::Margin::same(CHIP_RING as i8))
        .show(ui, |ui| {
            ui.set_max_width(width - 2.0 * CHIP_RING);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = CHIP_GAP;
                part(ui, "chips", |ui| chips(ui, view));
            });
        });
    ui.add_space(-ui.spacing().item_spacing.y);
    let mut refresh = false;
    // beside each other, or below each other in a narrow explorer
    let changes = changes_chip(&t, view);
    let again = widgets::text(&t, "Refresh").enabled(idle);
    let gap = ui.spacing().item_spacing.x;
    let fits = CHIP_RING + changes.width(ui) + gap + again.width(ui) <= width;
    let row = |ui: &mut Ui| {
        ui.add_space(CHIP_RING);
        if part(ui, "changes", |ui| ui.add(changes)).clicked() {
            view.only_changes = !view.only_changes;
        }
    };
    let again = |ui: &mut Ui| {
        let button = part(ui, "refresh", |ui| ui.add(again));
        button.on_hover_text(REFRESH_HINT).clicked()
    };
    if fits {
        ui.allocate_ui_with_layout(
            egui::vec2(width, t.size.button),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_width(width);
                row(ui);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    refresh = again(ui);
                });
            },
        );
    } else {
        ui.horizontal(row);
        refresh = again(ui);
    }
    refresh
}

/// A part of the filters, with the same ids in both layouts, so a resize keeps the focus.
fn part<R>(ui: &mut Ui, name: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    super::scrolled(ui, egui::Id::unique(("explorer-filters", name)), None, add)
}

/// Only changes, the chips and Refresh in one row; the chips scroll sideways, and the focused
/// and the chosen one come into view.
fn one_row(ui: &mut Ui, view: &mut crate::state::FilesView, idle: bool, width: f32) -> bool {
    let t = crate::look::of(ui);
    let row = egui::vec2(width, t.size.button);
    ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = CHIP_GAP.x;
        ui.style_mut().always_scroll_the_only_direction = true;
        // the bar lies in the ring's room under the chips
        ui.spacing_mut().scroll.floating_width = 2.0;
        ui.spacing_mut().scroll.bar_width = CHIP_RING;
        ui.spacing_mut().scroll.bar_inner_margin = 0.0;
        let chips_width = width - t.size.button - CHIP_GAP.x;
        egui::ScrollArea::horizontal()
            .id_salt("explorer-chips")
            .max_width(chips_width)
            .min_scrolled_width(0.0)
            .auto_shrink([false, false])
            .max_height(t.size.button)
            .min_scrolled_height(0.0)
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.add_space(CHIP_RING);
                    let changes = part(ui, "changes", |ui| ui.add(changes_chip(&t, view)));
                    if changes.gained_focus() {
                        changes.scroll_to_me(None);
                    }
                    if changes.clicked() {
                        view.only_changes = !view.only_changes;
                    }
                    let chosen = part(ui, "chips", |ui| chips(ui, view));
                    // the chosen chip once it is another one
                    let key = egui::Id::NULL.with("explorer-chip-shown");
                    let shown = ui.data(|d| d.get_temp::<u64>(key));
                    let now = egui::Id::NULL.with(view.show.map(|c| c.label())).value();
                    if shown != Some(now) {
                        ui.data_mut(|d| d.insert_temp(key, now));
                        // All, the start's choice, leaves the row at its start
                        if let Some(chosen) = chosen
                            && view.show.is_some()
                        {
                            chosen.scroll_to_me(None);
                        }
                    }
                    ui.add_space(CHIP_RING);
                });
            });
        let again = widgets::icon_button(&t, Icon::Refresh, "Refresh").enabled(idle);
        part(ui, "refresh", |ui| ui.add(again))
            .on_hover_text(REFRESH_HINT)
            .clicked()
    })
    .inner
}

/// The chip that keeps only what changed.
fn changes_chip<'t>(
    t: &'t crate::look::Tokens,
    view: &crate::state::FilesView,
) -> widgets::Button<'t> {
    widgets::filter_chip(t, "Only changes", view.only_changes)
}

/// The categories a chip stands for: all files, then each the project has (empty slots are
/// hidden in the tree, so they get no chip).
fn choices(view: &crate::state::FilesView) -> Vec<Option<citrustool::front::kinds::Category>> {
    std::iter::once(None)
        .chain(
            view.categories
                .iter()
                .copied()
                .filter(|c| *c != citrustool::front::kinds::Category::Empty)
                .map(Some),
        )
        .collect()
}

/// The chip of `choice`.
fn category_chip<'t>(
    t: &'t crate::look::Tokens,
    view: &crate::state::FilesView,
    choice: Option<citrustool::front::kinds::Category>,
) -> widgets::Button<'t> {
    let (shown, name) = match choice {
        None => ("All".to_string(), "All files".to_string()),
        Some(c) => (c.label().to_string(), super::files::files_of(c)),
    };
    widgets::filter_chip(t, &shown, view.show == choice).name(&name)
}

/// The height of the chips wrapped at `width`, their rings' room included.
fn chips_height(ui: &Ui, view: &crate::state::FilesView, width: f32) -> f32 {
    let t = crate::look::of(ui);
    let (mut rows, mut x) = (1.0, 0.0);
    for choice in choices(view) {
        let chip = category_chip(&t, view, choice).width(ui);
        if x > 0.0 && x + chip > width {
            rows += 1.0;
            x = 0.0;
        }
        x += chip + CHIP_GAP.x;
    }
    rows * (t.size.chip + CHIP_GAP.y) - CHIP_GAP.y + 2.0 * CHIP_RING
}

/// The project's name with how many files changed, and the button that folds the explorer.
fn head(ui: &mut Ui, state: &mut GuiState, name: &str) {
    let t = crate::look::of(ui);
    let (r, ts) = (&t.roles, &t.type_scale);
    let changed = state
        .files_here()
        .map(|view| format!("{} changed", citrustool::deliver::files_text(view.changed)));
    let row = egui::vec2(ui.available_width(), t.size.button);
    ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
        ui.add_space(8.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(crate::theme::SCROLL_GUTTER);
            let fold = ui
                .add(widgets::icon_button(&t, Icon::LeftPanelClose, HIDE))
                .on_hover_text(HIDE);
            if fold.clicked()
                && let Some(open) = state.open.as_mut()
            {
                open.folded = true;
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let lines = if changed.is_some() { 36.0 } else { 20.0 };
                    ui.add_space((t.size.button - lines) / 2.0);
                    let title = RichText::new(name)
                        .font(ts.title_medium.font())
                        .color(r.on_surface);
                    ui.add(egui::Label::new(title).truncate());
                    if let Some(changed) = changed {
                        let line = RichText::new(changed)
                            .font(ts.body_small.font())
                            .color(r.on_surface_variant);
                        ui.add(egui::Label::new(line).truncate());
                    }
                });
            });
        });
    });
}

/// The category chips; returns the chosen one's response.
fn chips(ui: &mut Ui, view: &mut crate::state::FilesView) -> Option<egui::Response> {
    let t = crate::look::of(ui);
    let mut chosen = None;
    for choice in choices(view) {
        let on = view.show == choice;
        let chip = ui.add(category_chip(&t, view, choice));
        if chip.clicked() {
            view.show = choice;
        }
        if chip.gained_focus() {
            chip.scroll_to_me(None);
        }
        if on {
            chosen = Some(chip);
        }
    }
    chosen
}

/// The folded explorer: the way back to it, how many files changed and the open file's tag.
pub(super) fn rail(ui: &mut Ui, state: &mut GuiState) {
    let t = crate::look::of(ui);
    let r = &t.roles;
    let Some(open) = state.open.clone() else {
        return;
    };
    ui.vertical_centered(|ui| {
        let show = ui
            .add(widgets::icon_button(&t, Icon::LeftPanelOpen, SHOW))
            .on_hover_text(SHOW);
        if show.clicked()
            && let Some(open) = state.open.as_mut()
        {
            open.folded = false;
        }
        ui.add_space(8.0);
        if let Some(view) = state.files_here() {
            // the count over its word: "changed" does not fit beside it
            let n = view.changed;
            let count = ui.label(
                RichText::new(format!("{n}\nchanged"))
                    .font(t.type_scale.label_small.font())
                    .color(r.on_surface_variant),
            );
            count.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::accesskit::Role::Label,
                    true,
                    format!("{n} changed"),
                )
            });
        }
        if let Some(word) = open
            .path
            .as_deref()
            .map(|path| tag_of(state, &open.project, path))
        {
            ui.add_space(8.0);
            let width = widgets::mark_width(ui, &t, &word);
            let (at, slot) = ui.allocate_exact_size(egui::vec2(width, 20.0), egui::Sense::hover());
            // short names that fit whole: nothing is cut
            let fill = widgets::MarkGround::Filled(r.secondary_container);
            widgets::mark(
                ui,
                &t,
                slot.id.with("tag"),
                at.right_center(),
                &word,
                fill,
                r.on_secondary_container,
            );
        }
    });
}

/// The open file's tag in the rail: the tool that shows it, which fits the rail's 56 px where
/// the tree's tag ("Dialogue") would not.
fn tag_of(state: &GuiState, project: &std::path::Path, path: &str) -> String {
    rail_name(super::single::mode_at(state, project, path).0).to_string()
}

/// The tool's short name for the rail, never wider than it: plain text is Text too.
fn rail_name(view: citrustool::front::path::View) -> &'static str {
    use citrustool::front::path::View;
    match view {
        View::Text | View::Plain => "Text",
        View::Texture => "Image",
        View::Layout => "Layout",
        View::Audio | View::Score => "Audio",
        View::Video => "Video",
        View::Model => "Model",
        View::Course => "Map",
        View::Bytes => "Bytes",
        View::Code => "Code",
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Fixture, fixture, harness_sized, state_at};
    use crate::state::{GuiState, Hit};
    use citrustool::front::actions::QuickAction;
    use eframe::egui;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    const A: &str = "0000/romfs/a.txt";

    fn big(state: GuiState) -> Harness<'static, GuiState> {
        harness_sized(state, 0.25, egui::vec2(1440.0, 900.0))
    }

    /// The project with a.txt edited, its file view opened by "Browse the game's files".
    fn browse(f: &Fixture) -> Harness<'static, GuiState> {
        std::fs::write(f.dir.path().join("project").join(A), b"edited").unwrap();
        let mut h = big(state_at(f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h
    }

    fn button<'a>(h: &'a Harness<'static, GuiState>, name: &'a str) -> egui_kittest::Node<'a> {
        h.get_by_role_and_label(egui::accesskit::Role::Button, name)
    }

    #[test]
    fn browse_opens_the_file_view_with_explorer() {
        let f = fixture();
        let h = browse(&f);
        let open = h.state().open.clone().expect("the file view is open");
        assert_eq!(open.path, None);
        assert!(!open.folded);
        assert!(
            h.query_by_label("Open folder").is_none(),
            "the explorer takes the library's place"
        );
        h.get_by_label("Search files");
        h.get_by_label("Only changes");
        button(&h, "All files");
        button(&h, "Refresh");
        h.get_by_label("a.txt");
        h.get_by_label("Choose a file on the left.");
        button(&h, "Back to the path");
        assert!(
            h.query_by_label("Show only changes").is_none(),
            "the wide view is gone"
        );
        // the explorer starts at its width
        let search = h.get_by_label("Search files").rect();
        assert!(search.right() < 20.0 + super::WIDTH, "{search:?}");
    }

    #[test]
    fn the_file_bar_buttons_have_their_normal_height() {
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            let f = fixture();
            let mut h = browse(&f);
            h.ctx.set_theme(theme);
            h.get_by_label("a.txt").click();
            h.run();
            let normal = crate::theme::style(crate::look::DEFAULT_SEED, theme)
                .spacing
                .interact_size
                .y;
            for name in ["Back to the path", "Explain this view"] {
                let height = button(&h, name).rect().height();
                assert!(height >= normal, "{theme:?}: {name} is {height} high");
            }
        }
    }

    #[test]
    fn ctrl_b_folds_and_unfolds() {
        let f = fixture();
        let mut h = browse(&f);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::B);
        h.run();
        assert!(h.state().open.as_ref().unwrap().folded);
        assert!(h.query_by_label("Search files").is_none());
        button(&h, shortcut!("Show files (", " B)"));
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::B);
        h.run();
        assert!(!h.state().open.as_ref().unwrap().folded);
        // also from a text field, which types nothing
        h.get_by_label("Search files").focus();
        h.run();
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::B);
        h.run();
        assert!(h.state().open.as_ref().unwrap().folded);
        assert!(h.state().explorer_query.is_empty());
        // and the buttons do the same
        button(&h, shortcut!("Show files (", " B)")).click();
        h.run();
        assert!(!h.state().open.as_ref().unwrap().folded);
        button(&h, shortcut!("Hide files (", " B)")).click();
        h.run();
        assert!(h.state().open.as_ref().unwrap().folded);
    }

    #[test]
    fn rail_shows_changed_count_and_tag() {
        let f = fixture();
        let mut h = browse(&f);
        h.get_by_label("a.txt").click();
        h.run();
        assert_eq!(h.state().open.as_ref().unwrap().path.as_deref(), Some(A));
        let project = f.dir.path().join("project");
        let word = super::tag_of(h.state(), &project, A);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::B);
        h.run();
        // within the rail: centred under its button, no wider than its inset
        let show = button(&h, shortcut!("Show files (", " B)")).rect();
        let middle = button(&h, "Back to the path").rect().left();
        let count = h.get_by_label("1 changed").rect();
        assert!(
            (count.center().x - show.center().x).abs() < 1.0,
            "{count:?}"
        );
        assert!(count.width() <= super::RAIL - 8.0, "{count:?}");
        let tag = h
            .get_all_by_label(&word)
            .map(|n| n.rect())
            .find(|r| r.right() < middle && r.width() <= super::RAIL - 8.0);
        assert!(tag.is_some(), "the open file's tag {word} sits in the rail");
    }

    #[test]
    fn rail_names_the_tool_not_the_tag() {
        let f = fixture();
        super::super::text::tests::with_text(&f);
        let mut h = browse(&f);
        h.get_by_label("NPC_Test.umsbt").click();
        h.run();
        let project = f.dir.path().join("project");
        let path = h.state().open.as_ref().unwrap().path.clone().unwrap();
        // the tree says "Dialogue", which the rail's 56 px cut to "Dial…"
        assert_eq!(super::tag_of(h.state(), &project, &path), "Text");
    }

    /// The rectangles drawn with `fill`.
    fn filled(h: &Harness<'static, GuiState>, fill: egui::Color32) -> Vec<egui::Rect> {
        super::super::tests::painted_rects(&h.output().shapes)
            .into_iter()
            .filter(|(_, f)| *f == fill)
            .map(|(r, _)| r)
            .collect()
    }

    /// The text project's file view in `theme`.
    fn themed(f: &Fixture, theme: egui::Theme) -> Harness<'static, GuiState> {
        super::super::text::tests::with_text(f);
        let mut h = browse(f);
        h.ctx.set_theme(theme);
        h.run();
        h
    }

    #[test]
    fn filter_chips_filter() {
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let f = fixture();
            let mut h = themed(&f, theme);
            let on = super::super::tests::roles_in(&h.ctx, theme).secondary_container;
            let chip = |h: &Harness<'static, GuiState>, name: &str| button(h, name).rect();
            assert_eq!(chip(&h, "All files").height(), 32.0, "{theme:?}");
            assert!(filled(&h, on).contains(&chip(&h, "All files")));
            assert!(!filled(&h, on).contains(&chip(&h, "Text files")));
            button(&h, "Text files").click();
            h.run();
            assert!(filled(&h, on).contains(&chip(&h, "Text files")));
            assert!(!filled(&h, on).contains(&chip(&h, "All files")));
            assert!(h.query_by_label("Z.bin").is_none());
            h.get_by_label("NPC_Test.umsbt");
            // Only changes is a chip too
            assert_eq!(h.get_by_label("Only changes").rect().height(), 32.0);
        }
    }

    #[test]
    fn the_open_file_and_its_marks_take_their_containers() {
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let f = fixture();
            let mut h = themed(&f, theme);
            h.get_by_label("a.txt").click();
            h.run();
            let r = super::super::tests::roles_in(&h.ctx, theme);
            // the row's pill is as wide as the tree, whatever the row's indent
            let row = h
                .get_all_by_label("a.txt")
                .map(|n| n.rect())
                .find(|r| r.left() < 300.0)
                .unwrap();
            let pill = filled(&h, r.secondary_container)
                .into_iter()
                .find(|p| p.contains_rect(row))
                .unwrap_or_else(|| panic!("{theme:?}: no pill under {row:?}"));
            assert!(pill.left() < row.left());
            // a press on the pill before the name opens the file too
            h.state_mut().files.as_mut().unwrap().selected = None;
            h.run();
            h.event(egui::Event::PointerMoved(
                pill.left_center() + egui::vec2(8.0, 0.0),
            ));
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton {
                    pos: pill.left_center() + egui::vec2(8.0, 0.0),
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            h.run();
            let selected = h.state().files.as_ref().unwrap().selected.clone();
            assert_eq!(selected.as_deref(), Some(A), "{theme:?}");
            // the change mark on the tertiary container
            let mark = h
                .get_all_by_label("changed")
                .map(|n| n.rect())
                .find(|m| pill.contains_rect(*m))
                .expect("the row's change mark");
            assert!(
                filled(&h, r.tertiary_container).contains(&mark),
                "{theme:?}"
            );
        }
    }

    #[test]
    fn tight_rows_keep_changed_whole() {
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let f = fixture();
            super::super::text::tests::with_text(&f);
            let name = "a_dialogue_with_a_very_long_name.umsbt";
            let dir = f.dir.path().join("project/0000/romfs/Script/Talk");
            std::fs::copy(dir.join("NPC_Test.umsbt"), dir.join(name)).unwrap();
            let mut h = browse(&f);
            h.ctx.set_theme(theme);
            h.run();
            let row = h.get_by_label(name).rect();
            // the state whole inside the row, the kind tag given way but still named
            let on_row = |h: &Harness<'static, GuiState>, word: &str| {
                h.get_all_by_label(word)
                    .map(|n| n.rect())
                    .find(|r| (r.center().y - row.center().y).abs() < 4.0)
            };
            let state = on_row(&h, "new").expect("its state");
            assert!(row.contains_rect(state), "{theme:?}: {state:?} in {row:?}");
            assert_eq!(on_row(&h, "Dialogue").expect("named").width(), 0.0);
            assert!(
                row.right() <= 20.0 + super::WIDTH,
                "the explorer keeps its width"
            );
        }
    }

    #[test]
    fn a_low_window_keeps_some_of_the_tree() {
        let f = fixture();
        super::super::text::tests::with_text(&f);
        super::super::texture::tests::with_textures(&f);
        let mut state = state_at(&f, "project/");
        state.sync_form();
        state.load_files();
        state.tick();
        state.open_files(None);
        // the smallest window
        let mut h = harness_sized(state, 0.25, egui::vec2(640.0, 420.0));
        // one row: Only changes, the chips, Refresh; none cut above or below
        let again = button(&h, "Refresh").rect();
        let chips = ["Only changes", "All files", "Text files", "System files"];
        for name in chips {
            let chip = button(&h, name).rect();
            assert_eq!(chip.center().y, again.center().y, "{name}");
        }
        let cut = h.output().shapes.iter().filter(|s| match &s.shape {
            egui::epaint::Shape::Rect(r) => {
                r.rect.height() == 32.0
                    && (r.rect.center().y - again.center().y).abs() < 1.0
                    && s.clip_rect.y_range().intersection(r.rect.y_range()) != r.rect.y_range()
            }
            _ => false,
        });
        assert_eq!(cut.count(), 0, "a chip is cut above or below");
        let only = button(&h, "Only changes").rect();
        assert!(again.left() >= only.right());
        // the row starts at its start
        let search = h.get_by_label("Search files").rect();
        assert!(
            only.left() >= 20.0 + 12.0 && only.left() < search.left(),
            "{only:?}"
        );
        // two whole rows of the tree over the pane's end
        let low = super::super::tests::roles_in(&h.ctx, h.ctx.theme()).surface_container_low;
        let pane = filled(&h, low)
            .into_iter()
            .find(|r| r.contains_rect(again))
            .expect("the explorer's pane");
        assert!(
            pane.bottom() - again.bottom() >= 64.0 + 8.0,
            "{again:?} in {pane:?}"
        );
        for name in ["0000", "romfs"] {
            let row = h.get_by_label(name).rect();
            let left = pane.bottom() - 8.0;
            assert!(
                row.top() >= again.bottom() && row.bottom() <= left,
                "{name}: {row:?} below {again:?}, above {left}"
            );
        }
        // a chip that gets the focus scrolls into the row
        assert!(
            button(&h, "System files").rect().right() > again.left(),
            "out of view"
        );
        button(&h, "System files").focus();
        h.run_steps(8);
        let chip = button(&h, "System files").rect();
        assert!(
            chip.right() <= again.left() + 1.0,
            "{chip:?} left of {again:?}"
        );
        // and so does the chosen one
        button(&h, "All files").focus();
        h.run_steps(8);
        h.state_mut().files.as_mut().unwrap().show =
            Some(citrustool::front::kinds::Category::System);
        h.run_steps(8);
        let chip = button(&h, "System files").rect();
        assert!(
            chip.right() <= again.left() + 1.0,
            "{chip:?} left of {again:?}"
        );
        // and the file bar fits its middle
        let help = button(&h, "Explain this view").rect();
        assert!(help.right() <= h.ctx.content_rect().right(), "{help:?}");
    }

    #[test]
    fn the_file_bar_is_one_line_at_the_default_window() {
        // a short tool name and the longest
        for (file, expert) in [("NPC_Test.umsbt", true), ("a.txt", false), ("Z.bin", false)] {
            let f = fixture();
            super::super::text::tests::with_text(&f);
            let mut state = state_at(&f, "project/");
            state.sync_form();
            state.load_files();
            state.tick();
            let path = match file {
                "NPC_Test.umsbt" => "0000/romfs/Script/Talk/NPC_Test.umsbt".to_string(),
                name => format!("0000/romfs/{name}"),
            };
            state.open_files(Some(path));
            let mut h = harness_sized(state, 0.25, egui::vec2(1100.0, 700.0));
            let one_line = |h: &Harness<'static, GuiState>| {
                let y = button(h, "Explain this view").rect().center().y;
                for name in ["Back to the path", "Simple", "Expert"] {
                    let at = button(h, name).rect().center().y;
                    assert!((at - y).abs() < 2.0, "{file}: {name} at {at}, not {y}");
                }
            };
            one_line(&h);
            if expert {
                button(&h, "Expert").click();
                h.run();
                one_line(&h);
            }
        }
    }

    #[test]
    fn the_open_files_name_can_be_copied() {
        let f = fixture();
        let mut h = browse(&f);
        h.get_by_label("a.txt").click();
        h.run();
        let title = h
            .get_all_by_label(A)
            .map(|n| n.rect())
            .find(|r| r.top() < 130.0 && r.left() > super::WIDTH)
            .expect("the title");
        let press = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let (from, to) = (
            title.left_center() + egui::vec2(1.0, 0.0),
            title.right_center() - egui::vec2(1.0, 0.0),
        );
        h.event(egui::Event::PointerMoved(from));
        h.step();
        h.event(press(from, true));
        h.step();
        h.event(egui::Event::PointerMoved(to));
        h.step();
        h.event(press(to, false));
        h.step();
        h.event(egui::Event::Copy);
        h.step();
        let copied = h
            .output()
            .platform_output
            .commands
            .iter()
            .any(|c| matches!(c, egui::OutputCommand::CopyText(t) if t.contains("a.tx")));
        assert!(copied, "{:?}", h.output().platform_output.commands);
    }

    #[test]
    fn simple_expert_segmented() {
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let f = fixture();
            let mut h = themed(&f, theme);
            h.get_by_label("NPC_Test.umsbt").click();
            h.run();
            let on = super::super::tests::roles_in(&h.ctx, theme).secondary_container;
            let (simple, expert) = (button(&h, "Simple").rect(), button(&h, "Expert").rect());
            assert_eq!(
                (simple.height(), expert.height()),
                (40.0, 40.0),
                "{theme:?}"
            );
            assert_eq!(simple.right(), expert.left());
            assert!(filled(&h, on).contains(&simple) && !filled(&h, on).contains(&expert));
            // on one line with the help button
            let help = button(&h, "Explain this view").rect();
            assert!(
                (help.center().y - simple.center().y).abs() < 1.5,
                "{help:?} {simple:?}"
            );
            button(&h, "Expert").click();
            h.run();
            assert!(h.state().open.as_ref().unwrap().expert);
            assert!(filled(&h, on).contains(&button(&h, "Expert").rect()));
            button(&h, "Simple").click();
            h.run();
            assert!(!h.state().open.as_ref().unwrap().expert);
            // in a narrow middle the switch stays whole and inside the window
            h.set_size(egui::vec2(640.0, 700.0));
            h.run();
            let expert = button(&h, "Expert").rect();
            assert!(expert.right() <= 640.0 - 12.0, "{theme:?}: {expert:?}");
        }
    }

    #[test]
    fn explorer_search_and_chips_filter_the_tree() {
        let f = fixture();
        // text files, so there is a Text chip
        super::super::text::tests::with_text(&f);
        let mut h = browse(&f);
        h.get_by_label("Z.bin");
        h.get_by_label("Search files").focus();
        h.run();
        h.get_by_label("Search files").type_text("a.t");
        h.run();
        h.get_by_label("a.txt");
        assert!(h.query_by_label("Z.bin").is_none());
        // the search's tree is kept while nothing changes: no filtering frame by frame
        let filtered = h.state().explorer_filters;
        for _ in 0..5 {
            h.run();
        }
        assert_eq!(h.state().explorer_filters, filtered);
        h.state_mut().explorer_query.clear();
        h.run();
        h.get_by_label("Z.bin");
        // a chip per category, filtering the rows
        let categories = h.state().files.as_ref().unwrap().categories.clone();
        assert!(!categories.is_empty());
        for c in &categories {
            button(&h, &super::super::files::files_of(*c));
        }
        let text = citrustool::front::kinds::Category::Text;
        assert!(categories.contains(&text));
        button(&h, "Text files").click();
        h.run();
        assert_eq!(h.state().files.as_ref().unwrap().show, Some(text));
        assert!(h.query_by_label("Z.bin").is_none());
        // the chip filters once (after the cleared query), then its tree is kept frame by frame
        assert_eq!(h.state().explorer_filters, filtered + 2);
        for _ in 0..5 {
            h.run();
        }
        assert_eq!(h.state().explorer_filters, filtered + 2);
        button(&h, "All files").click();
        h.run();
        assert_eq!(h.state().files.as_ref().unwrap().show, None);
        h.get_by_label("Z.bin");
        // and Only changes keeps the changed file
        h.get_by_label("Only changes").click();
        h.run();
        assert!(h.query_by_label("Z.bin").is_none());
        h.get_by_label("a.txt");
    }

    #[test]
    fn question_mark_explains_the_view() {
        let f = fixture();
        let mut h = browse(&f);
        h.get_by_label("a.txt").click();
        h.run();
        let want =
            citrustool::front::path::explain_view(citrustool::front::path::View::Plain, false);
        assert!(h.query_by_label(want.body).is_none());
        button(&h, "Explain this view").click();
        h.run();
        h.get_by_label(want.title);
        h.get_by_label(want.body);
        // Esc closes the popup and keeps the view
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(h.query_by_label(want.body).is_none());
        assert!(h.state().open.is_some(), "the popup took the Esc");
        // a click outside closes it too
        button(&h, "Explain this view").click();
        h.run();
        h.get_by_label(want.body);
        h.get_by_label("Search files").click();
        h.run();
        assert!(h.query_by_label(want.body).is_none());
    }

    /// The explorer's row of that name (the middle may show the same name).
    fn row(h: &Harness<'static, GuiState>, name: &str) -> Option<egui::Rect> {
        h.get_all_by_label(name)
            .map(|n| n.rect())
            .find(|r| r.left() < 300.0)
    }

    #[test]
    fn explorer_by_keyboard() {
        let f = fixture();
        let mut h = browse(&f);
        let selected =
            |h: &Harness<'static, GuiState>| h.state().files.as_ref().unwrap().selected.clone();
        h.get_by_label("a.txt").focus();
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(selected(&h).as_deref(), Some(A), "Enter opens the file");
        // Down moves to another row, Enter opens that one; Up and Enter come back
        h.key_press(egui::Key::ArrowDown);
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        let next = selected(&h);
        assert!(next.is_some() && next.as_deref() != Some(A), "{next:?}");
        h.key_press(egui::Key::ArrowUp);
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(selected(&h).as_deref(), Some(A));
        // Left closes the focused folder, Right opens it again
        h.get_by_label("romfs").focus();
        h.run();
        h.key_press(egui::Key::ArrowLeft);
        h.run();
        assert!(
            row(&h, "a.txt").is_none(),
            "Left closes the folder {:?}",
            row(&h, "a.txt")
        );
        h.key_press(egui::Key::ArrowRight);
        h.run();
        assert!(row(&h, "a.txt").is_some());
    }

    #[test]
    fn open_file_is_scrolled_into_view() {
        let f = fixture();
        std::fs::write(f.dir.path().join("project").join(A), b"edited").unwrap();
        // a short window: the tree needs scrolling
        let mut h = harness_sized(state_at(&f, "project/"), 0.25, egui::vec2(1440.0, 430.0));
        h.state_mut().open_files(None);
        h.run();
        h.state_mut().files.as_mut().unwrap().selected = Some("0000/romfs/Z.bin".into());
        h.run();
        let r = row(&h, "Z.bin").expect("the row is drawn");
        let (top, bottom) = (r.top(), r.bottom());
        assert!(top >= 0.0 && bottom <= 430.0, "{top} {bottom}");
    }

    /// Whether the node of that label (in the explorer) has the keyboard focus.
    fn focused(h: &Harness<'static, GuiState>, name: &str) -> bool {
        h.get_all_by_label(name)
            .find(|n| n.rect().left() < 300.0)
            .is_some_and(|n| n.accesskit_node().is_focused())
    }

    #[test]
    fn reopening_the_file_view_scrolls_again() {
        let f = fixture();
        std::fs::write(f.dir.path().join("project").join(A), b"edited").unwrap();
        let mut h = harness_sized(state_at(&f, "project/"), 0.25, egui::vec2(1440.0, 430.0));
        h.state_mut().open_files(Some("0000/romfs/Z.bin".into()));
        h.run();
        let r = row(&h, "Z.bin").expect("drawn");
        assert!(r.bottom() <= 430.0, "first open: {r:?}");
        // scroll the tree away, leave, come back to the same file
        h.event(egui::Event::PointerMoved(egui::pos2(100.0, 300.0)));
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, 500.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
        h.run();
        h.state_mut().close_files();
        h.run();
        h.state_mut().open_files(Some("0000/romfs/Z.bin".into()));
        h.run();
        let r = row(&h, "Z.bin").expect("drawn again");
        assert!(r.top() >= 0.0 && r.bottom() <= 430.0, "second open: {r:?}");
    }

    #[test]
    fn arrows_stay_in_the_tree() {
        let f = fixture();
        let mut h = browse(&f);
        // Up from the first row does not jump to the bar, the chips or the search
        h.get_by_label("0000").focus();
        h.run();
        h.key_press(egui::Key::ArrowUp);
        h.run();
        assert!(focused(&h, "0000"), "Up from the first row stays");
        // Left and Right on a file row move nothing
        h.get_all_by_label("a.txt")
            .find(|n| n.rect().left() < 300.0)
            .unwrap()
            .focus();
        h.run();
        h.key_press(egui::Key::ArrowRight);
        h.run();
        h.key_press(egui::Key::ArrowLeft);
        h.run();
        assert!(
            focused(&h, "a.txt"),
            "Left and Right leave a file row alone"
        );
        // Down walks the rows and stops at the last
        for _ in 0..20 {
            h.key_press(egui::Key::ArrowDown);
            h.run();
        }
        let focus = |h: &Harness<'static, GuiState>| h.ctx.memory(|m| m.focused());
        let before = focus(&h);
        assert!(before.is_some());
        h.key_press(egui::Key::ArrowDown);
        h.run();
        let (bottom, after) = (before, focus(&h));
        assert_eq!(bottom, after, "Down from the last row stays");
    }

    #[test]
    fn the_search_field_keeps_its_arrows() {
        let f = fixture();
        let mut h = browse(&f);
        h.get_by_label("Search files").focus();
        h.run();
        h.get_by_label("Search files").type_text("ab");
        h.run();
        for key in [
            egui::Key::ArrowLeft,
            egui::Key::ArrowDown,
            egui::Key::ArrowUp,
        ] {
            h.key_press(key);
            h.run();
        }
        assert!(
            h.get_by_label("Search files").accesskit_node().is_focused(),
            "the caret moved, the focus did not"
        );
    }

    #[test]
    fn leaving_with_the_popup_open_does_not_block_esc() {
        let f = fixture();
        let mut h = browse(&f);
        h.get_by_label("a.txt").click();
        h.run();
        button(&h, "Explain this view").click();
        h.run();
        h.state_mut().close_files();
        h.run();
        h.state_mut().open_files(None);
        h.run();
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(h.state().open.is_none(), "Esc in Simple leaves the view");
    }

    #[test]
    fn question_mark_is_disabled_without_a_file() {
        let f = fixture();
        let h = browse(&f);
        assert!(
            button(&h, "Explain this view")
                .accesskit_node()
                .is_disabled()
        );
    }

    #[test]
    fn filter_is_not_recomputed_every_frame() {
        let f = fixture();
        let mut h = browse(&f);
        h.run();
        let n = h.state().explorer_filters;
        for _ in 0..5 {
            h.run();
        }
        assert_eq!(h.state().explorer_filters, n);
    }

    #[test]
    fn the_tree_after_a_search_is_as_before() {
        let f = fixture();
        let mut h = browse(&f);
        // dir2 is closed: nothing in it changed
        assert!(h.query_by_label("empty.bin").is_none());
        h.state_mut().explorer_query = "empty".into();
        h.run();
        h.get_by_label("empty.bin");
        h.state_mut().explorer_query.clear();
        h.run();
        assert!(
            h.query_by_label("empty.bin").is_none(),
            "the search left dir2 as it was"
        );
        h.get_by_label("a.txt");
    }

    #[test]
    fn file_hits_come_first_in_the_file_view() {
        let f = fixture();
        let mut state = state_at(&f, "project/");
        state.sync_form();
        state.load_files();
        state.tick();
        // "a" is in titles, actions and files: outside the file view titles lead
        let hits = crate::state::search_hits(&state, "a");
        assert!(matches!(hits.first(), Some(Hit::Entry(_))), "{hits:?}");
        state.open_files(None);
        state.tick();
        let hits = crate::state::search_hits(&state, "a");
        assert!(matches!(hits.first(), Some(Hit::File(_))), "{hits:?}");
        let first_other = hits.iter().position(|h| !matches!(h, Hit::File(_)));
        let last_file = hits.iter().rposition(|h| matches!(h, Hit::File(_)));
        assert!(first_other.is_none_or(|o| last_file.is_some_and(|l| l < o)));
        // the names are read once per read of the files
        let view = state.files_here().unwrap();
        assert!(
            view.file_names
                .iter()
                .any(|(name, path)| name == "a.txt" && path == A)
        );
        assert_eq!(view.file_names.len(), view.file_count);
    }

    #[test]
    fn esc_closes_the_search_list_before_the_view() {
        let f = fixture();
        let mut h = browse(&f);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
        h.run();
        h.get_by_label("Search").type_text("a");
        h.run();
        assert!(h.state().search.open);
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(!h.state().search.open);
        assert!(
            h.state().open.is_some(),
            "the first Esc closes the list only"
        );
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(h.state().open.is_none());
    }

    #[test]
    fn back_to_the_path_and_esc_return() {
        let f = fixture();
        let mut h = browse(&f);
        button(&h, "Back to the path").click();
        h.run();
        assert!(h.state().open.is_none());
        assert_ne!(h.state().action, Some(QuickAction::Files));
        assert_eq!(h.state().listing.selected().unwrap().name, "project/");
        h.get_by_label("Open folder");
        h.get_by_label("Files (F)").click();
        h.run();
        assert!(h.state().open.is_some());
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(h.state().open.is_none());
        // each step chip returns too, step 2 the active one
        for n in 1..=3 {
            h.get_by_label("Files (F)").click();
            h.run();
            let name = format!("Step {n}");
            let chip = button(&h, &name);
            let toggled = egui_kittest::kittest::NodeT::accesskit_node(&chip).toggled();
            assert_eq!(
                toggled,
                Some(if n == 2 {
                    egui::accesskit::Toggled::True
                } else {
                    egui::accesskit::Toggled::False
                })
            );
            chip.click();
            h.run();
            assert!(h.state().open.is_none(), "step {n}");
        }
    }

    #[test]
    fn esc_in_a_text_field_does_not_leave() {
        let f = fixture();
        let mut h = browse(&f);
        h.get_by_label("Search files").focus();
        h.run();
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(h.state().open.is_some());
    }

    #[test]
    fn step_two_change_opens_its_file() {
        let f = fixture();
        std::fs::write(f.dir.path().join("project").join(A), b"edited").unwrap();
        let mut state = state_at(&f, "project/");
        state.sync_form();
        state.load_files();
        state.tick();
        let mut h = big(state);
        assert!(h.state().open.is_none());
        h.get_by_label(A).click();
        h.run();
        assert_eq!(h.state().open.as_ref().unwrap().path.as_deref(), Some(A));
        assert_eq!(
            h.state().files.as_ref().unwrap().selected.as_deref(),
            Some(A)
        );
    }

    #[test]
    fn search_finds_files_of_the_project() {
        let f = fixture();
        let mut state = state_at(&f, "project/");
        state.sync_form();
        state.load_files();
        state.tick();
        assert!(crate::state::search_hits(&state, "a.tx").contains(&Hit::File(A.into())));
        let mut h = big(state);
        h.get_by_label("Search").focus();
        h.run();
        h.get_by_label("Search").type_text("a.txt");
        h.run();
        h.get_by_label("Search result: a.txt");
        let hits = crate::state::search_hits(h.state(), "a.txt");
        let at = hits
            .iter()
            .position(|hit| *hit == Hit::File(A.into()))
            .unwrap();
        for _ in 0..at {
            h.key_press(egui::Key::ArrowDown);
        }
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(h.state().open.as_ref().unwrap().path.as_deref(), Some(A));
    }

    #[test]
    fn letter_keys_of_the_path_do_nothing_in_the_file_view() {
        let f = fixture();
        let mut h = browse(&f);
        for key in [egui::Key::B, egui::Key::I, egui::Key::M, egui::Key::W] {
            h.key_press(key);
            h.run();
            assert_eq!(h.state().action, Some(QuickAction::Files), "{key:?}");
            assert!(h.state().open.is_some(), "{key:?}");
        }
        assert!(h.state().report.is_none());
    }

    #[test]
    fn no_explanation_column_in_the_file_view() {
        let f = fixture();
        let mut state = state_at(&f, "project/");
        state.settings.explain_steps = true;
        let mut h = big(state);
        h.get_by_label("Close the explanation");
        h.get_by_label("Files (F)").click();
        h.run();
        assert!(h.state().open.is_some());
        assert!(h.query_by_label("Close the explanation").is_none());
    }

    /// The file view at 1440 x 900 in dark, with the explorer and with the rail, into
    /// `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_file_view() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        std::fs::write(f.dir.path().join("project").join(A), b"edited").unwrap();
        for (folded, png) in [
            (false, "gui-31-stage3-file-view.png"),
            (true, "gui-31-stage3-file-view-rail.png"),
        ] {
            let mut state = state_at(&f, "project/");
            state.theme = egui::ThemePreference::Dark;
            state.sync_form();
            state.open_files(Some(A.into()));
            state.tick();
            if let Some(open) = state.open.as_mut() {
                open.folded = folded;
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

    /// The rail's tag for `view` fits its 56 px whole, in the small font with the tag's margins.
    fn rail_label_fits(view: citrustool::front::path::View, word: &str) {
        assert_eq!(super::rail_name(view), word);
        let width = std::rc::Rc::new(std::cell::Cell::new(0.0));
        let out = width.clone();
        let word_owned = word.to_string();
        let mut h = egui_kittest::Harness::builder()
            .with_context_setup(|ctx| {
                crate::theme::install_fonts(ctx, false);
                crate::theme::install_style(ctx, egui::ThemePreference::Dark);
            })
            .build_ui(move |ui| {
                let font = egui::TextStyle::Small.resolve(ui.style());
                let galley =
                    ui.painter()
                        .layout_no_wrap(word_owned.clone(), font, egui::Color32::WHITE);
                out.set(galley.size().x);
            });
        h.run();
        let width = width.get();
        // the tag's frame: 4 px each side, in the rail's 8 px inset
        assert!(width <= super::RAIL - 8.0 - 8.0, "{word}: {width}");
    }

    #[test]
    fn rail_label_text() {
        rail_label_fits(citrustool::front::path::View::Text, "Text");
    }
    #[test]
    fn rail_label_texture() {
        rail_label_fits(citrustool::front::path::View::Texture, "Image");
    }
    #[test]
    fn rail_label_layout() {
        rail_label_fits(citrustool::front::path::View::Layout, "Layout");
    }
    #[test]
    fn rail_label_audio() {
        rail_label_fits(citrustool::front::path::View::Audio, "Audio");
    }
    #[test]
    fn rail_label_video() {
        rail_label_fits(citrustool::front::path::View::Video, "Video");
    }
    #[test]
    fn rail_label_model() {
        rail_label_fits(citrustool::front::path::View::Model, "Model");
    }
    #[test]
    fn rail_label_plain() {
        rail_label_fits(citrustool::front::path::View::Plain, "Text");
    }
    #[test]
    fn rail_label_bytes() {
        rail_label_fits(citrustool::front::path::View::Bytes, "Bytes");
    }
    #[test]
    fn rail_label_code() {
        rail_label_fits(citrustool::front::path::View::Code, "Code");
    }

    #[test]
    fn the_filters_keep_the_focus_when_the_window_changes() {
        for label in ["All files", "Only changes", "Refresh"] {
            let f = fixture();
            std::fs::write(f.dir.path().join("project").join(A), b"edited").unwrap();
            let mut h = harness_sized(state_at(&f, "project/"), 0.25, egui::vec2(1100.0, 700.0));
            h.get_by_label("Files (F)").click();
            h.run();
            button(&h, label).focus();
            h.run_steps(4);
            let mut tops = Vec::new();
            for size in [
                (1100.0, 480.0),
                (640.0, 420.0),
                (1100.0, 700.0),
                (1100.0, 480.0),
            ] {
                h.set_size(size.into());
                h.run_steps(6);
                assert!(button(&h, label).is_focused(), "{label} {size:?}");
                let chip = button(&h, "All files").rect();
                tops.push((chip.center().y - button(&h, "Refresh").rect().center().y).abs() < 2.0);
            }
            assert!(
                tops.contains(&true) && tops.contains(&false),
                "both layouts"
            );
        }
    }
}
