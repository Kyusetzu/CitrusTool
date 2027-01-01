//! Drawing the GUI state in Material You (see [`crate::look`] and [`crate::theme`]), around the two jobs:
//! unpacking a title and building a project back. The folder list sits on the left, the workbench
//! for the selection in the middle ([`workbench`]), Setup for keys in a sheet ([`setup`]), and the
//! running action at the bottom.

mod archive;
mod audio;
mod audio_expert;
mod course;
mod editor;
mod expert;
mod explain;
mod explorer;
mod filebar;
mod files;
mod hex;
pub use hex::OpenHex;
mod flow;
mod layout;
mod layout_expert;
pub(crate) mod list;
mod menu;
mod model;
mod model_expert;
mod path;
mod report;
mod sidebar;
mod single;
mod text;
mod text_editor;
mod text_editor_tab;
mod text_info_tabs;
mod text_tabs;
mod texture;
mod texture_expert;
mod topbar;
mod video;

use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke, Ui};

use crate::scheme::Roles;
use crate::state::{GuiState, Status};
use crate::theme;

pub use list::{folder_row_height, row_texts};
pub use report::report_row_height;

/// The widest share of the window the folder list may take.
pub const FOLDER_SHARE: f32 = 0.34;

/// The room the Browse… button and its gap take beside the output field.
const BROWSE_WIDTH: f32 = 122.0;

/// The logo's edge length on its button at the start of the top bar.
const LOGO_SIZE: f32 = 32.0;

/// Paints the state layer of a filled control drawn as `response`.
fn paint_state_layer(
    ui: &Ui,
    response: &egui::Response,
    content: Color32,
    corner: impl Into<CornerRadius>,
) {
    let pressed = response.is_pointer_button_down_on();
    if let Some(layer) = crate::widgets::state_layer(content, response.hovered(), pressed) {
        ui.painter().rect_filled(response.rect, corner, layer);
    }
}

/// A "Not yet" note: a feature that is planned but not built, with the info symbol on the
/// secondary container, which stands out on every card. A long text wraps inside it.
fn not_yet(ui: &mut Ui, text: &str) -> egui::Response {
    let t = crate::look::of(ui);
    egui::Frame::new()
        .fill(t.roles.secondary_container)
        .corner_radius(t.radius.chip)
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            let font = t.type_scale.body_small.font();
            let icon = (crate::icons::Icon::Info, t.size.icon_small);
            crate::widgets::icon_text(ui, icon, t.roles.on_secondary_container, font, text)
        })
        .inner
}

/// A column of a tool: a card `size` big on `fill`, which its content never leaves.
pub(super) fn tool_card<R>(
    ui: &mut Ui,
    fill: Color32,
    size: egui::Vec2,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    let t = crate::look::of(ui);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter().rect_filled(rect, t.radius.card, fill);
    // on the pane's own container a card shows no edge, so its content keeps the pane's
    let flat = fill == t.roles.surface_container_low;
    let inner = rect.shrink(if flat { 0.0 } else { TOOL_CARD_MARGIN });
    // a child of its own: the parent goes on after the card, not after its content
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.set_clip_rect(ui.clip_rect().intersect(rect));
    child.set_width(inner.width().max(0.0));
    add(&mut child)
}

/// The room inside a [`tool_card`]'s edge.
pub(super) const TOOL_CARD_MARGIN: f32 = 12.0;

/// The columns of a tool side by side: one [`tool_card`] per `(fill, width)`, all `height` high.
/// The last one takes the width left.
pub(super) fn columns<const N: usize>(
    ui: &mut Ui,
    height: f32,
    cards: [(Color32, f32); N],
    mut add: impl FnMut(&mut Ui, usize),
) {
    let room = ui.available_width();
    ui.horizontal_top(|ui| {
        let gap = crate::look::SIZE.gap;
        ui.spacing_mut().item_spacing.x = gap;
        let before: f32 = cards[..N - 1].iter().map(|(_, w)| w + gap).sum();
        for (i, &(fill, width)) in cards.iter().enumerate() {
            let width = if i + 1 == N { room - before } else { width };
            tool_card(ui, fill, egui::vec2(width.max(0.0), height), |ui| {
                // the cards' gap is not the gap inside them
                ui.spacing_mut().item_spacing.x = 8.0;
                add(ui, i)
            });
        }
    });
}

/// A card as high as its content and as wide as the column, on `fill`.
pub(super) fn section_card<R>(ui: &mut Ui, fill: Color32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let t = crate::look::of(ui);
    Frame::new()
        .fill(fill)
        .corner_radius(t.radius.card)
        .inner_margin(Margin::same(TOOL_CARD_MARGIN as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// The ground behind a picture, neutral 6 in both themes, as wide as the column. What is drawn
/// in it takes the dark theme's colours, which `add` gets.
pub(super) fn picture_well<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui, &Roles) -> R) -> R {
    let dark = crate::look::picture_tokens(ui);
    Frame::new()
        .fill(dark.roles.surface)
        .corner_radius(dark.radius.card)
        .inner_margin(Margin::same(WELL_MARGIN as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui, &dark.roles)
        })
        .inner
}

/// The room inside a [`picture_well`]'s edge.
pub(super) const WELL_MARGIN: f32 = 6.0;

/// Draws `add` in `area` or, without one, in `ui`: what is in it keeps its ids (and the focus)
/// when the area comes and goes. An area that does not scroll is no stand-in for none: it
/// swallows what asks to be scrolled into view. `id` is drawn once a frame.
pub(super) fn scrolled<R>(
    ui: &mut Ui,
    id: egui::Id,
    area: Option<egui::ScrollArea>,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    let anchored = |ui: &mut Ui| {
        ui.scope_builder(egui::UiBuilder::new().scope_id(id), add)
            .inner
    };
    match area {
        Some(area) => area.show(ui, anchored).inner,
        None => anchored(ui),
    }
}

/// Draws `add` in the room there is or, where that is smaller than `min`, in `min` inside an
/// area that scrolls both ways: nothing is cut off in a small window. What `add` scrolls itself
/// takes the requests to scroll into view, so the area follows them on its own.
pub(super) fn at_least<R>(
    ui: &mut Ui,
    salt: &str,
    min: egui::Vec2,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    let room = ui.available_size();
    let size = room.max(min);
    let area = (size != room).then(|| {
        egui::ScrollArea::both()
            .id_salt(salt)
            .auto_shrink([false, false])
    });
    let scrolls = area.is_some();
    let id = egui::Id::unique(("at-least", salt));
    scrolled(ui, id, area, |ui| {
        // before `add`: a widget takes the request for it as it is drawn
        let mut follow = scrolls.then(|| Follow::before(ui, id));
        let layout = egui::Layout::top_down(egui::Align::Min);
        let shown = ui.allocate_ui_with_layout(size, layout, |ui| {
            ui.set_width(size.x);
            add(ui)
        });
        if let Some(follow) = &mut follow {
            follow.show(ui, id, shown.response.rect);
        }
        shown.inner
    })
}

/// What the area of [`at_least`] follows: the widget a screen reader asked into view or that
/// just got the focus without pointer input in the same frame (mostly the keyboard; a focus that
/// lands a frame after a click is followed too, which only moves a widget not wholly shown), for
/// the frames an area inside takes to bring it into its own view.
#[derive(Clone, Default)]
struct Follow {
    /// The widget, by its id's value, and how many frames it was followed.
    target: Option<(u64, u8)>,
    focused: Option<egui::Id>,
    /// How many widgets the layer had before the content.
    before: usize,
}

impl Follow {
    /// How many frames a widget is followed.
    const LASTS: u8 = 3;

    fn before(ui: &Ui, id: egui::Id) -> Self {
        let mut follow: Self = ui.data(|d| d.get_temp(id)).unwrap_or_default();
        let (asked, hand) = ui.input(|i| {
            let asked = i.events.iter().rev().find_map(|e| match e {
                egui::Event::AccessKitActionRequest(request)
                    if request.action == egui::accesskit::Action::ScrollIntoView =>
                {
                    Some(request.target_node.0)
                }
                _ => None,
            });
            let hand = i.pointer.any_down()
                || i.pointer.any_released()
                || i.smooth_scroll_delta() != egui::Vec2::ZERO;
            (asked, hand)
        });
        let focused = ui.ctx().memory(|m| m.focused());
        let newly = focused.filter(|_| focused != follow.focused);
        follow.focused = focused;
        if hand {
            // the hand decides what is in view
            follow.target = None;
        } else if let Some(target) = asked.or(newly.map(|id| id.value())) {
            follow.target = Some((target, 0));
        }
        follow.before = ui.ctx().viewport(|v| {
            let widgets = v.this_pass.widgets.get_layer(ui.layer_id());
            widgets.count()
        });
        follow
    }

    /// Brings the widget followed, if `add` drew it in `content`, into the area's view.
    fn show(&mut self, ui: &Ui, id: egui::Id, content: egui::Rect) {
        if let Some((target, frame)) = self.target {
            let drawn = ui.ctx().viewport(|v| {
                let widgets = v.this_pass.widgets.get_layer(ui.layer_id());
                widgets
                    .skip(self.before)
                    .find(|w| w.id.value() == target)
                    .map(|w| w.rect)
            });
            // gone, or somewhere else in the window
            let follow = drawn.filter(|_| frame < Self::LASTS);
            self.target = follow.map(|_| (target, frame + 1));
            if let Some(rect) = follow {
                let view = ui.clip_rect();
                // an area moves the frame after the next one: asked in between, it moves twice
                if frame % 2 == 0 {
                    // where an area inside will show it; of what is larger than the view, its start
                    let min = rect.min.clamp(content.min, content.max);
                    let max = rect.max.clamp(content.min, content.max);
                    let target = egui::Rect::from_min_max(min, max.min(min + view.size()));
                    let none = egui::style::ScrollAnimation::none();
                    ui.scroll_to_rect_animation(target, None, none);
                }
                if frame + 1 < Self::LASTS && !view.contains_rect(rect) {
                    ui.ctx().request_repaint();
                }
            }
        }
        ui.data_mut(|d| d.insert_temp(id, self.clone()));
    }
}

/// The fields of a card: a grid of labels and fields or, in a narrow card, each label over its
/// field.
pub(super) fn card_fields(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    let wide = ui.available_width() >= CARD_FIELDS;
    scrolled(ui, egui::Id::unique(("card-fields", id)), None, |ui| {
        if wide {
            egui::Grid::new(id)
                .num_columns(2)
                .min_row_height(crate::look::SIZE.button)
                .spacing([16.0, 10.0])
                .show(ui, add);
        } else {
            // a scope in a scope, as the grid has, so a field keeps its id (and the focus)
            ui.scope(|ui| ui.vertical(add));
        }
    });
}

/// The empty label before a field of [`card_fields`] that has no label of its own; it takes no
/// line where the fields stack.
pub(super) fn no_label(ui: &mut Ui) {
    if ui.layout().is_horizontal() {
        ui.label("");
    } else {
        // the label's id, so the fields after it keep theirs
        ui.skip_ahead_auto_ids(1);
    }
}

/// The width a card's labels, fields and Browse buttons need.
const CARD_FIELDS: f32 = 440.0;

/// A single-line text input as high as a button, with its text in the middle.
pub(super) fn tall_text_input(edit: egui::TextEdit<'_>) -> Input<'_> {
    text_input(
        edit.min_size(egui::vec2(0.0, crate::look::SIZE.button))
            .align(egui::Align2::LEFT_CENTER),
    )
}

/// A chip that opens a menu, with an arrow after its label.
pub(super) fn menu_chip(
    ui: &mut Ui,
    chip: crate::widgets::Button<'_>,
    menu: impl FnOnce(&mut Ui),
) -> egui::Response {
    let response = ui.add(chip.trailing_icon(crate::icons::Icon::ArrowDropDown));
    egui::Popup::menu(&response).show(menu);
    response
}

/// A text input whose text selection uses the input selection colours (`theme::input_selection`):
/// the style's selection is the selected-row tone, which barely shows on a light well.
pub(crate) struct Input<'t>(egui::TextEdit<'t>);

/// Wraps `edit` so its selection reads on the well.
pub(crate) fn text_input(edit: egui::TextEdit<'_>) -> Input<'_> {
    Input(edit)
}

impl Input<'_> {
    /// Shows the input, like `TextEdit::show`.
    pub(crate) fn show(self, ui: &mut Ui) -> egui::text_edit::TextEditOutput {
        with_input_selection(ui, |ui| self.0.show(ui))
    }
}

impl egui::Widget for Input<'_> {
    fn ui(self, ui: &mut Ui) -> egui::Response {
        self.show(ui).response.response
    }
}

/// A number field whose text selection uses the input selection colours, as [`text_input`]'s
/// does.
pub(crate) fn number_input(edit: egui::DragValue<'_>) -> impl egui::Widget + '_ {
    move |ui: &mut Ui| with_input_selection(ui, |ui| ui.add(edit))
}

/// Draws `add` with the input selection colours, set and restored on the same `ui`, so ids and
/// layout stay as without.
fn with_input_selection<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let saved = ui.visuals().selection;
    ui.visuals_mut().selection = theme::input_selection(&crate::look::of(ui));
    let out = add(ui);
    ui.visuals_mut().selection = saved;
    out
}

/// The last part of `path`, for headings (the whole path is shown below them).
fn file_name(path: &std::path::Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// Draws `state` into `ui` and applies what the user clicked, typed or dropped.
pub fn draw(ui: &mut Ui, state: &mut GuiState) {
    // a seed chosen since the last frame restyles everything before anything is drawn: this
    // pass is discarded and the next one starts from the new style
    let seed = state.seed_colour();
    if crate::look::seed(ui.ctx()) != seed {
        theme::restyle(ui.ctx(), seed);
        ui.ctx().request_discard("the seed colour changed");
    }
    paint_surface(ui);
    input(ui, state);
    state.sync_form();
    state.sync_open();
    let shown = state.open.as_ref().and_then(|o| {
        let path = o.path.as_deref()?;
        // the tool a sub-tab shows (a banner's Sound is Audio), else the file's view
        let (view, tool) = single::mode_at(state, &o.project, path);
        Some(tool.unwrap_or(view))
    });
    state.stop_sound_on_leave(shown);
    // what the text pane did, whether the explorer or its rail shows
    if let Some(project) = state.open.as_ref().map(|o| o.project.clone())
        && state.files_here().is_some()
    {
        files::sync_text(ui, state, &project);
        files::sync_writes(ui, state, &project);
    }
    state.settle_leaving();
    let t = crate::look::of(ui);
    // the file view: the explorer (or its rail) in the library's place, the bar over the middle
    let file_view = state.open.clone();
    // cards on the surface, 12 px to the window and 12 px apart (each takes half of a gap)
    let explain = file_view.is_none() && explain::shown(ui, state);
    let (edge, half) = (t.size.gap as i8, (t.size.gap / 2.0) as i8);
    let top = Margin {
        left: edge,
        right: edge,
        top: edge,
        bottom: half,
    };
    let bottom = Margin {
        left: edge,
        right: edge,
        top: half,
        bottom: edge,
    };
    let left = Margin {
        left: edge,
        right: half,
        top: half,
        bottom: half,
    };
    let central = Margin {
        left: half,
        right: if explain { half } else { edge },
        top: half,
        bottom: half,
    };
    // the bars lie on the surface itself; the panes are cards
    let bar = Frame::new().inner_margin(Margin {
        left: 0,
        right: 4,
        top: 0,
        bottom: 0,
    });
    let status = Frame::new().inner_margin(Margin::symmetric(16, 0));
    egui::Panel::top("top")
        .show_separator_line(false)
        .frame(bar.outer_margin(top))
        .show(ui, |ui| topbar::top_bar(ui, state));
    egui::Panel::bottom("bottom")
        .show_separator_line(false)
        .frame(status.outer_margin(bottom))
        .show(ui, |ui| bottom_bar(ui, state));
    let widest = (ui.available_width() * FOLDER_SHARE).max(200.0);
    let side = pane(&t).outer_margin(left);
    match &file_view {
        Some(open) if open.folded => {
            egui::Panel::left("rail")
                .show_separator_line(false)
                .resizable(false)
                // the rail itself is 56 px; the panel adds the gaps around its card
                .exact_size(explorer::RAIL + left.sum().x)
                .frame(side.inner_margin(RAIL_MARGIN))
                .show(ui, |ui| explorer::rail(ui, state));
        }
        Some(_) => {
            egui::Panel::left("explorer")
                .show_separator_line(false)
                .resizable(true)
                .size_range(explorer::WIDTH_RANGE)
                .default_size(if ui.available_width() < explorer::NARROW_WINDOW {
                    explorer::NARROW_WIDTH
                } else {
                    explorer::WIDTH
                })
                .frame(side.inner_margin(Margin {
                    right: 12 - theme::SCROLL_GUTTER as i8,
                    ..Margin::same(12)
                }))
                .show(ui, |ui| explorer::explorer(ui, state));
        }
        None => {
            let folder = egui::Panel::left("folder")
                .show_separator_line(false)
                .resizable(true)
                .size_range(200.0..=widest)
                .default_size(300.0_f32.min(widest))
                .frame(side.inner_margin(Margin {
                    right: 12 - theme::SCROLL_GUTTER as i8,
                    ..Margin::same(12)
                }))
                .show(ui, |ui| sidebar::sidebar(ui, state));
            explain::remember_width(ui, "folder", folder.response.rect.width());
        }
    }
    let explanation = if explain {
        let right = pane(&t)
            .fill(t.roles.tertiary_container)
            .inner_margin(Margin {
                left: 20,
                right: 12,
                top: 12,
                bottom: 20,
            })
            .outer_margin(Margin {
                left: half,
                right: edge,
                top: half,
                bottom: half,
            });
        let column = egui::Panel::right("explanation")
            .show_separator_line(false)
            .resizable(true)
            .default_size(260.0)
            .size_range(240.0..=360.0)
            .frame(right)
            .show(ui, |ui| {
                // the frame keeps its width; the content is drawn after the path, so Tab
                // reaches the steps first
                ui.allocate_space(egui::vec2(ui.available_width(), 0.0));
                ui.max_rect()
            });
        explain::remember_width(ui, "explanation", column.response.rect.width());
        Some(column.inner)
    } else {
        None
    };
    // the path's header and steps are cards of their own on the surface
    let middle = if file_view.is_some() || editor::shows_path(state) {
        Frame::new().outer_margin(central)
    } else {
        pane(&t)
            .outer_margin(central)
            .inner_margin(Margin::symmetric(24, 16))
    };
    egui::CentralPanel::default().frame(middle).show(ui, |ui| {
        if file_view.is_some() {
            // the bar lies on the surface, the file's view on a pane under it
            Frame::new()
                .inner_margin(Margin::symmetric(4, 0))
                .show(ui, |ui| filebar::bar(ui, state));
            ui.add_space(8.0 - ui.spacing().item_spacing.y);
            let rect = ui.available_rect_before_wrap();
            let t = crate::look::of(ui);
            ui.painter()
                .rect_filled(rect, t.radius.pane, t.roles.surface_container_low);
            let inside = rect.shrink2(egui::vec2(24.0, 16.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(inside), |ui| {
                ui.set_clip_rect(rect.intersect(ui.clip_rect()));
                single::view(ui, state);
            });
        } else {
            editor::editor(ui, state)
        }
    });
    if let Some(rect) = explanation {
        let mut content = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("explanation-content")
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        explain::column(&mut content, state);
    }
    menu::sheet(ui, state);
    // egui drops a text field's focus on Esc before `input` sees the key: remember the focus
    let focused = ui.ctx().text_edit_focused();
    ui.ctx()
        .data_mut(|d| d.insert_temp(text_focus_id(), focused));
}

/// The rail's inner margin: a narrow inset, so "changed" fits on its line.
const RAIL_MARGIN: Margin = Margin::symmetric(4, 8);

/// Where `draw` keeps whether a text field had the focus at the end of the last frame.
fn text_focus_id() -> egui::Id {
    egui::Id::unique("text-field-focused-last-frame")
}

/// Fills the whole window with the surface the cards lie on.
fn paint_surface(ui: &Ui) {
    let ctx = ui.ctx();
    let surface = crate::look::of(ui).roles.surface;
    ctx.layer_painter(egui::LayerId::background())
        .rect_filled(ctx.content_rect(), 0.0, surface);
}

/// A pane: a flat 24 px card on surface container low (no edge, no shadow).
fn pane(t: &crate::look::Tokens) -> Frame {
    Frame::new()
        .fill(t.roles.surface_container_low)
        .corner_radius(t.radius.pane)
        .inner_margin(Margin::same(8))
}

/// The frame of the settings sheet, a dialog: surface container high, with 28 px corners and the Material 3 dialog shadow. `edge` is the room inside it.
pub(super) fn sheet_frame(ui: &Ui, edge: f32) -> Frame {
    let t = crate::look::of(ui);
    Frame::new()
        .fill(t.roles.surface_container_high)
        .corner_radius(t.radius.dialog)
        .shadow(theme::DIALOG_SHADOW)
        .inner_margin(edge)
}

/// Dropped files, the folder list's keys and the action letters (X unpack,
/// B build, I info, V verify, S setup, K key details). Keys only act while Setup is closed and no
/// text field has the focus.
fn input(ui: &mut Ui, state: &mut GuiState) {
    let dropped: Vec<std::path::PathBuf> = ui.ctx().input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_path_buf())
            .filter(|p| !p.as_os_str().is_empty())
            .collect()
    });
    if let Some(path) = dropped.first() {
        state.drop_path(path);
    }
    if std::mem::take(&mut state.popups_stale) {
        egui::Popup::close_all(ui.ctx());
    }
    let blocked = state.sheet.is_some()
        || state.menu_open
        || state.confirm.is_some()
        || state.drop_tail_ask.is_some();
    // Esc answers the undo question with Cancel (the mod question keeps its own buttons)
    if state.sheet.is_none()
        && !state.menu_open
        && state.undo_question().is_some()
        && ui
            .ctx()
            .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        state.cancel_undo();
        return;
    }
    // Ctrl K reaches the search from anywhere, a text field included; it is consumed even when
    // blocked, so no text field in a sheet takes it for "delete to the end"
    let ctrl_k = ui
        .ctx()
        .input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::K));
    if ctrl_k && !blocked {
        ui.ctx()
            .memory_mut(|m| m.request_focus(topbar::search_id()));
    }
    // Esc closes an open search and is spent on that
    if !blocked
        && state.search.open
        && ui
            .ctx()
            .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        state.search = Default::default();
        ui.ctx()
            .memory_mut(|m| m.surrender_focus(topbar::search_id()));
        return;
    }
    // Ctrl B folds the explorer to its rail and back, a text field's focus included (it types
    // nothing there)
    if !blocked
        && state.open.is_some()
        && ui
            .ctx()
            .input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::B))
        && let Some(open) = state.open.as_mut()
    {
        open.folded = !open.folded;
    }
    // Esc closes the expert text view's tag list or find bar before it leaves the view (egui
    // has dropped the focus of a field in them already)
    if !blocked
        && state.open.as_ref().is_some_and(|o| o.expert)
        && ui.ctx().input(|i| i.key_pressed(egui::Key::Escape))
        && state
            .texts
            .iter_mut()
            .any(|t| t.expert && t.view.close_overlay())
    {
        ui.ctx()
            .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        return;
    }
    if blocked || ui.ctx().text_edit_focused() {
        return;
    }
    let pressed = |key| ui.ctx().input(|i| i.key_pressed(key));
    // the file view has no library and no path: Esc goes back to the path (not the Esc that
    // leaves a text field), "?" lists the keys
    if state.open.is_some() {
        let was_typing = ui
            .ctx()
            .data(|d| d.get_temp::<bool>(text_focus_id()))
            .unwrap_or(false);
        // an open popup takes its Esc (egui closes it)
        let popup = ui.ctx().any_popup_open() || egui::Popup::is_any_open(ui.ctx());
        if pressed(egui::Key::Escape) && !was_typing && !popup {
            // one step back: expert to simple, simple out of the view
            if state.open.as_ref().is_some_and(|o| o.expert) {
                single::leave_expert(state);
            } else {
                state.close_files();
            }
        }
        if ui.ctx().input(|i| {
            i.events
                .iter()
                .any(|e| matches!(e, egui::Event::Text(t) if t == "?"))
        }) {
            state.sheet = Some(crate::state::Sheet::Shortcuts);
        }
        return;
    }
    let navigation = [
        egui::Key::ArrowDown,
        egui::Key::ArrowUp,
        egui::Key::PageDown,
        egui::Key::PageUp,
        egui::Key::Home,
        egui::Key::End,
    ];
    if navigation.into_iter().any(pressed) {
        state.reveal_selection = true;
    }
    if pressed(egui::Key::ArrowDown) {
        list::move_shown(&mut state.listing, 1);
    }
    let alt = ui.ctx().input(|i| i.modifiers.alt);
    if pressed(egui::Key::ArrowUp) && !alt {
        list::move_shown(&mut state.listing, -1);
    }
    if pressed(egui::Key::PageDown) {
        list::move_shown(&mut state.listing, 20);
    }
    if pressed(egui::Key::PageUp) {
        list::move_shown(&mut state.listing, -20);
    }
    if pressed(egui::Key::Home) {
        list::home_shown(&mut state.listing);
    }
    if pressed(egui::Key::End) {
        list::end_shown(&mut state.listing);
    }
    let command = ui.ctx().input(|i| i.modifiers.command);
    // Enter on a focused button clicks it; only Enter on the list opens the selection
    let focused = ui.ctx().memory(|m| m.focused()).is_some();
    if pressed(egui::Key::Enter) && !command && !focused {
        let at = state.listing.selected;
        state.activate(at);
    }
    // the letters choose a quick action of the selection (Info and Verify run at once); with
    // Ctrl or Alt they are someone else's shortcut
    let plain = ui
        .ctx()
        .input(|i| !i.modifiers.command && !i.modifiers.ctrl && !i.modifiers.alt);
    if plain {
        let keyed: Vec<(citrustool::front::actions::QuickAction, egui::Key)> = state
            .quick_actions()
            .into_iter()
            .filter_map(|a| egui::Key::from_name(&a.key().to_string()).map(|key| (a, key)))
            .collect();
        if let Some((action, _)) = keyed.into_iter().find(|(_, key)| pressed(*key)) {
            state.choose_action(action);
        }
    }
    if command && pressed(egui::Key::Enter) {
        state.run_primary();
    }
    if plain && pressed(egui::Key::S) {
        topbar::open_menu(ui, state);
    }
    if ui.ctx().input(|i| {
        i.events
            .iter()
            .any(|e| matches!(e, egui::Event::Text(t) if t == "?"))
    }) {
        state.sheet = Some(crate::state::Sheet::Shortcuts);
    }
    let alt_up = ui
        .ctx()
        .input(|i| i.modifiers.alt && i.key_pressed(egui::Key::ArrowUp));
    if alt_up || pressed(egui::Key::Backspace) {
        state.up();
    }
    if pressed(egui::Key::Escape) {
        if state.action.is_some_and(citrustool::front::path::is_wide) {
            // a wide view lies over the path; Esc goes back to it
            state.back_to_the_path();
        } else {
            state.pane = crate::state::Pane::Job;
        }
    }
    if plain && state.running().is_none() && pressed(egui::Key::K) {
        state.keys_status();
    }
}

/// The running action with Cancel, the last status, or the keys that drive the workbench.
fn bottom_bar(ui: &mut Ui, state: &mut GuiState) {
    let t = crate::look::of(ui);
    let r = &t.roles;
    ui.horizontal(|ui| {
        // Cancel's height, so the bar keeps its own while an action starts and ends
        ui.set_min_height(t.size.button);
        if let Some((what, elapsed)) = state.running() {
            ui.spinner();
            let closing = if state.is_closing() {
                " (cancelling to close)"
            } else {
                ""
            };
            let progress = state
                .progress()
                .map(|p| format!(", {p}"))
                .unwrap_or_default();
            ui.label(format!(
                "{what} … {}s{progress}{closing}",
                elapsed.as_secs()
            ));
            if ui.add(crate::widgets::outlined(&t, "Cancel")).clicked() {
                state.cancel();
            }
        } else if let Some(status) = &state.status {
            let (text, colour) = match status {
                Status::Info(text) => (text, r.on_surface_variant),
                Status::Error(text) => (text, r.error),
            };
            ui.add(egui::Label::new(RichText::new(text).color(colour)).truncate());
        } else {
            // the same letters the steps show beside their actions
            let mut keys: Vec<String> = state
                .quick_actions()
                .into_iter()
                .map(|action| format!("{} {}", action.key(), action.label()))
                .collect();
            keys.extend(["S menu", "K key details", "? shortcuts"].map(String::from));
            let text = RichText::new(keys.join(", ")).color(r.on_surface_variant);
            // cut short in a narrow window, with the whole of it on hover
            ui.add(egui::Label::new(text).truncate());
        }
    });
}

/// The box around a chosen part of a picture: a wide contrasting line under the thin one, so
/// it shows on black and on white pictures alike.
pub(crate) fn selection_box(painter: &egui::Painter, roles: &Roles, points: Vec<egui::Pos2>) {
    let m = roles.mark_colours();
    painter.add(egui::Shape::closed_line(
        points.clone(),
        Stroke::new(4.0, m.selection_under),
    ));
    painter.add(egui::Shape::closed_line(
        points,
        Stroke::new(2.0, m.selection),
    ));
}

/// The stroke of an in-view separator: the outline variant, as the style's own separators.
fn rule_stroke(visuals: &egui::Visuals) -> Stroke {
    visuals.widgets.noninteractive.bg_stroke
}

/// A separator inside a view (`ui.separator()` in the rule's stroke). The stroke is set and
/// restored on the same `ui`, so the layout is the separator's own.
pub(super) fn rule(ui: &mut Ui) -> egui::Response {
    let saved = ui.visuals().widgets.noninteractive.bg_stroke;
    ui.visuals_mut().widgets.noninteractive.bg_stroke = rule_stroke(ui.visuals());
    let response = ui.separator();
    ui.visuals_mut().widgets.noninteractive.bg_stroke = saved;
    response
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use citrus_core::output::Cancel;

    use crate::state::Hit;
    use crate::state::Sheet;
    use crate::state::{Form, ResultLine};
    use citrustool::front::guide::Target;
    #[cfg(unix)]
    use citrustool::front::listing::EntryKind;
    use citrustool::front::requests::BuildMode;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    pub(crate) use citrustool::front::testing::{Fixture, fixture};

    #[test]
    fn in_view_separators_use_the_rule() {
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let seed = crate::look::DEFAULT_SEED;
            let visuals = theme::style(seed, theme).visuals;
            let rule = crate::look::tokens(seed, theme).roles.outline_variant;
            assert_eq!(rule_stroke(&visuals).color, rule, "{theme:?}");
        }
        // the one separator left is the rule's own
        let call = [".separ", "ator()"].concat();
        let mut bare = Vec::new();
        for path in rust_files("src/ui") {
            let source = std::fs::read_to_string(&path).unwrap();
            for (n, line) in source.lines().enumerate() {
                let code = line.trim_start();
                if !code.starts_with("//") && code.contains(&call) {
                    bare.push(format!("{}:{}", path.display(), n + 1).replace('\\', "/"));
                }
            }
        }
        assert_eq!(bare.len(), 1, "bare separators: {bare:?}");
        assert!(bare[0].contains("ui/mod.rs"), "{bare:?}");
    }

    /// Every `.rs` file under `dir` of this crate, recursively.
    fn rust_files(dir: &str) -> Vec<std::path::PathBuf> {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push(path);
                }
            }
        }
        let mut out = Vec::new();
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(dir),
            &mut out,
        );
        out
    }

    #[test]
    fn every_text_input_takes_the_input_selection() {
        // the text edit constructors (single line, multiline, new), with or without `egui::`
        let mut bare = Vec::new();
        for path in rust_files("src") {
            let source = std::fs::read_to_string(&path).unwrap();
            for kind in ["singleline(", "multiline(", "new("] {
                let call = format!("{}::{kind}", "TextEdit");
                for (at, _) in source.match_indices(&call) {
                    let before = source[..at].trim_end_matches("egui::").trim_end();
                    if !before.ends_with("text_input(") {
                        bare.push(format!("{}: {call} at byte {at}", path.display()));
                    }
                }
            }
        }
        assert!(bare.is_empty(), "bare text inputs: {bare:?}");
    }

    #[test]
    fn an_input_shows_its_selection_and_restores_the_style() {
        let ctx = egui::Context::default();
        ctx.set_theme(egui::Theme::Light);
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let before = ui.visuals().selection;
            let mut text = String::from("abc");
            ui.add(text_input(egui::TextEdit::singleline(&mut text)));
            assert_eq!(ui.visuals().selection, before);
        });
        output.textures_delta.clear();
    }

    #[test]
    fn adapter_is_gone() {
        // compile level: a token field beyond these, as the adapter had, breaks this pattern
        let t = crate::look::tokens(crate::look::DEFAULT_SEED, egui::Theme::Light);
        let crate::look::Tokens {
            theme: _,
            seed: _,
            roles: _,
            radius: _,
            size: _,
            type_scale: _,
        } = t;
        // and no type or function of it is left to call
        for file in rust_files(concat!(env!("CARGO_MANIFEST_DIR"), "/src")) {
            let text = std::fs::read_to_string(&file).unwrap();
            for old in [
                concat!("&Pal", "ette"),
                concat!("struct Pal", "ette"),
                concat!("palette_", "of("),
            ] {
                assert!(!text.contains(old), "{}: {old}", file.display());
            }
        }
    }

    /// The colour literals the sources may hold outside their tests: what is on the line, how
    /// often, and why it is not a role.
    const COLOUR_LITERALS: [(&str, &str, usize, &str); 30] = [
        (
            "ui/course.rs",
            "Color32::from_rgb(r, g, b)",
            1,
            "a layer's colour, the same as in saved maps",
        ),
        (
            "ui/audio_expert.rs",
            "Color32::WHITE,",
            1,
            "the spectrum's untinted picture",
        ),
        ("ui/layout.rs", "Color32::WHITE,", 2, "untinted pictures"),
        (
            "ui/layout.rs",
            "rect_filled(rect, 0.0, Color32::BLACK)",
            1,
            "the black background chosen",
        ),
        (
            "ui/layout.rs",
            "rect_filled(rect, 0.0, Color32::WHITE)",
            1,
            "the white background chosen",
        ),
        (
            "ui/layout_expert.rs",
            "Color32::WHITE,",
            1,
            "an untinted picture",
        ),
        (
            "ui/layout_expert.rs",
            "Color32::from_rgba_unmultiplied(r, g, b, a)",
            1,
            "a game colour",
        ),
        (
            "ui/model.rs",
            "Color32::from_rgb(r, g, b)",
            1,
            "a pixel of the picture's background",
        ),
        (
            "ui/text.rs",
            "Color32::from_rgb(c.rgba[0], c.rgba[1], c.rgba[2])",
            1,
            "a game colour",
        ),
        (
            "ui/text_editor_tab.rs",
            "let fill = Color32::from_rgb(r, g, b);",
            1,
            "a game colour",
        ),
        (
            "ui/text_editor_tab.rs",
            "Color32::BLACK",
            1,
            "reads on a light game colour",
        ),
        (
            "ui/text_editor_tab.rs",
            "Color32::WHITE",
            1,
            "reads on a dark game colour",
        ),
        (
            "ui/text_info_tabs.rs",
            "Color32::from_rgba_unmultiplied(r, g, b, a)",
            1,
            "a game colour",
        ),
        ("ui/texture.rs", "Color32::WHITE,", 2, "untinted pictures"),
        (
            "ui/texture_expert.rs",
            "Color32::WHITE,",
            1,
            "an untinted picture",
        ),
        (
            "ui/texture_expert.rs",
            "(2.0, Color32::BLACK)",
            1,
            "the pinned pixel's outer ring",
        ),
        (
            "ui/texture_expert.rs",
            "(1.0, Color32::WHITE),",
            1,
            "the pinned pixel's inner ring",
        ),
        (
            "ui/texture_expert.rs",
            "Color32::from_rgba_unmultiplied(r, g, b, a)",
            1,
            "a pixel",
        ),
        (
            "texture.rs",
            "Color32::from_rgba_unmultiplied(r, g, b, a)",
            1,
            "a picture's pixel",
        ),
        (
            "texture.rs",
            "Color32::from_rgb(r, g, b)",
            1,
            "a picture's pixel",
        ),
        (
            "texture.rs",
            "Color32::from_gray(",
            4,
            "one channel of a picture's pixel",
        ),
        (
            "audio.rs",
            "Color32::from_rgba_premultiplied(",
            1,
            "between two role colours",
        ),
        ("scheme.rs", "(\"", 7, "the seeds"),
        (
            "scheme.rs",
            "pub const SUCCESS_SOURCE",
            1,
            "what success is made from",
        ),
        (
            "scheme.rs",
            "pub const WARNING_SOURCE",
            1,
            "what warning is made from",
        ),
        (
            "scheme.rs",
            "Color32::from_rgb(c.red, c.green, c.blue)",
            1,
            "a tone",
        ),
        (
            "theme.rs",
            "pointer: Color32::WHITE",
            1,
            "seen on any spectrum, over black",
        ),
        (
            "theme.rs",
            "pointer_under: Color32::BLACK",
            1,
            "under the pointer's white",
        ),
        (
            "theme.rs",
            "Color32::from_rgba_premultiplied(0, 0, 0, 38)",
            2,
            "the M3 shadows",
        ),
        ("theme.rs", "pub const SCRIM", 1, "the M3 scrim"),
    ];

    /// Whether `line` holds a colour literal: a constant or a constructor, not what stands for
    /// no colour.
    fn has_colour_literal(line: &str) -> bool {
        line.contains("hex_color!")
            || line.split("Color32::").skip(1).any(|rest| {
                let word: String = rest
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                let constant = word.chars().all(|c| c.is_uppercase() || c == '_');
                !["TRANSPARENT", "PLACEHOLDER"].contains(&word.as_str())
                    && !word.is_empty()
                    && (constant || word.starts_with("from_") || word == "hex")
            })
    }

    /// The lines of `source` outside its test modules, whatever comes after them.
    fn outside_tests(source: &str) -> Vec<&str> {
        let mut out = Vec::new();
        let mut lines = source.lines().peekable();
        while let Some(line) = lines.next() {
            let module = |l: &&str| l.contains("mod ") && l.ends_with('{');
            if line == "#[cfg(test)]" && lines.peek().is_some_and(module) {
                // rustfmt closes the module at the line's start
                for inner in lines.by_ref() {
                    if inner == "}" {
                        break;
                    }
                }
                continue;
            }
            out.push(line);
        }
        out
    }

    #[test]
    fn the_scan_sees_code_after_a_test_module() {
        let source = "#[cfg(test)]\nmod tests {\n    Color32::RED;\n}\nColor32::WHITE;\n";
        let seen = outside_tests(source);
        assert_eq!(seen, ["Color32::WHITE;"]);
        assert!(has_colour_literal(seen[0]));
        assert!(!has_colour_literal("Color32::TRANSPARENT"));
    }

    #[test]
    fn the_views_hard_code_no_colours() {
        let mut found = Vec::new();
        for file in rust_files(concat!(env!("CARGO_MANIFEST_DIR"), "/src")) {
            let name = file
                .strip_prefix(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let text = std::fs::read_to_string(&file).unwrap();
            for line in outside_tests(&text) {
                if has_colour_literal(line) {
                    found.push((name.clone(), line.trim().to_string()));
                }
            }
        }
        for (file, what, times, why) in COLOUR_LITERALS {
            let before = found.len();
            found.retain(|(f, line)| f != file || !line.contains(what));
            assert_eq!(before - found.len(), times, "{file}: {what} ({why})");
        }
        assert!(found.is_empty(), "take a role instead: {found:#?}");
    }

    pub(crate) fn harness(state: GuiState) -> Harness<'static, GuiState> {
        harness_stepping(state, 0.25)
    }

    /// The harness with `step_dt` seconds per frame (a double-click needs short frames).
    pub(crate) fn harness_stepping(state: GuiState, step_dt: f32) -> Harness<'static, GuiState> {
        harness_sized(state, step_dt, eframe::egui::vec2(1100.0, 700.0))
    }

    /// The harness at `size`.
    pub(crate) fn harness_sized(
        state: GuiState,
        step_dt: f32,
        size: eframe::egui::Vec2,
    ) -> Harness<'static, GuiState> {
        let (theme, seed) = (state.theme, state.seed_colour());
        let mut harness = Harness::builder()
            .with_size(size)
            .with_step_dt(step_dt)
            .with_context_setup(move |ctx| {
                crate::theme::install_fonts(ctx, false);
                crate::theme::apply(ctx, seed, theme);
            })
            .build_ui_state(|ui, state: &mut GuiState| draw(ui, state), state);
        // a layout may take a few frames to settle, but must settle: `run` panics when it never does
        harness.run_steps(8);
        harness.run();
        harness
    }

    /// A count of changed files no read of the project gives: the explorer shows it until it
    /// reads the files again.
    pub(crate) const STALE: usize = 999;

    /// Makes the explorer's count of changed files stale.
    pub(crate) fn make_stale(h: &mut Harness<'static, GuiState>) {
        h.state_mut().files.as_mut().unwrap().changed = STALE;
    }

    /// How many files the explorer counts as changed, once a re-read of them settled.
    pub(crate) fn changed_files(h: &mut Harness<'static, GuiState>) -> usize {
        for _ in 0..200 {
            h.run();
            if h.state().running().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        h.state().files.as_ref().map_or(0, |v| v.changed)
    }

    pub(crate) fn state_at(f: &Fixture, name: &str) -> GuiState {
        let mut state = GuiState::new(f.dir.path().into(), Some(f.keys.clone()));
        state.run_now = true;
        // the column takes room the other tests' layouts count on; its own tests open it
        state.settings.explain_steps = false;
        state.listing.selected = state
            .listing
            .entries
            .iter()
            .position(|e| e.name == name)
            .unwrap();
        state.reread_keys();
        state
    }

    /// Every filled rectangle `shapes` paint, nested shapes included: its rect and fill.
    pub(crate) fn painted_rects(
        shapes: &[egui::epaint::ClippedShape],
    ) -> Vec<(egui::Rect, Color32)> {
        fn walk(shape: &egui::epaint::Shape, out: &mut Vec<(egui::Rect, Color32)>) {
            match shape {
                egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                egui::epaint::Shape::Rect(r) => out.push((r.rect, r.fill)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        shapes.iter().for_each(|s| walk(&s.shape, &mut out));
        out
    }

    /// The text of every galley `shapes` paint, nested shapes included.
    pub(crate) fn painted_texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
        fn walk(shape: &egui::epaint::Shape, out: &mut Vec<String>) {
            match shape {
                egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                egui::epaint::Shape::Text(t) => out.push(t.galley.text().to_string()),
                _ => {}
            }
        }
        let mut out = Vec::new();
        shapes.iter().for_each(|s| walk(&s.shape, &mut out));
        out
    }

    /// Every colour `shapes` paint: fills, strokes and text, nested shapes included.
    pub(crate) fn painted_colours(shapes: &[egui::epaint::ClippedShape]) -> Vec<Color32> {
        use egui::epaint::{ColorMode, Shape};
        fn walk(shape: &Shape, out: &mut Vec<Color32>) {
            match shape {
                Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                // the model picture's hint keeps one colour for the picture's own dark ground
                Shape::Text(t) if t.galley.text() == super::model::HINT_TEXT => {}
                // the play bar over the model picture is dark in both themes, as the picture is
                Shape::Rect(r) if super::model::is_play_bar(r) => {}
                Shape::Rect(r) => out.extend([r.fill, r.stroke.color]),
                Shape::Circle(c) => out.extend([c.fill, c.stroke.color]),
                Shape::LineSegment { stroke, .. } => out.push(stroke.color),
                Shape::Path(p) => {
                    out.push(p.fill);
                    if let ColorMode::Solid(c) = p.stroke.color {
                        out.push(c);
                    }
                }
                Shape::Text(t) => {
                    out.extend(t.override_text_color);
                    out.push(t.fallback_color);
                    out.extend(t.galley.job.sections.iter().map(|s| s.format.color));
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        shapes.iter().for_each(|s| walk(&s.shape, &mut out));
        out.retain(|c| *c != Color32::TRANSPARENT && *c != Color32::PLACEHOLDER);
        out
    }

    /// The roles of `ctx`'s seed in `theme`.
    pub(crate) fn roles_in(ctx: &egui::Context, theme: egui::Theme) -> crate::scheme::Roles {
        crate::look::tokens(crate::look::seed(ctx), theme).roles
    }

    /// The dark theme's own surfaces, which a light view must not paint: the dark surface and
    /// containers (N4 to N22), less any tone the light scheme shares.
    fn dark_only(ctx: &egui::Context) -> Vec<Color32> {
        let d = roles_in(ctx, egui::Theme::Dark);
        let l = roles_in(ctx, egui::Theme::Light);
        let light = [
            l.on_surface,
            l.on_surface_variant,
            l.on_primary_container,
            l.on_secondary_container,
            l.on_tertiary_container,
            l.primary,
            l.outline,
        ];
        // not the dark surface itself: it is the ground of pictures in both themes
        [
            d.surface_container_lowest,
            d.surface_container_low,
            d.surface_container,
            d.surface_container_high,
            d.surface_container_highest,
        ]
        .into_iter()
        .filter(|c| !light.contains(c))
        .collect()
    }

    /// Clicks the first button or tab labelled `label` and lets the view settle.
    pub(crate) fn click_button(h: &mut Harness<'static, GuiState>, label: &str) {
        use egui::accesskit::Role;
        [Role::Button, Role::Tab]
            .into_iter()
            .find_map(|role| h.query_all_by_role_and_label(role, label).next())
            .unwrap_or_else(|| panic!("no button {label}"))
            .click();
        h.run();
    }

    /// Switches `h` to the light look and lets it settle.
    pub(crate) fn to_light(h: &mut Harness<'static, GuiState>) {
        h.state_mut().theme = egui::ThemePreference::Light;
        h.ctx.set_theme(egui::Theme::Light);
        h.run();
    }

    /// `h` draws in the light theme: a light pane or dialog container is on screen, no dark
    /// surface is, and each of `labels` is shown.
    pub(crate) fn assert_reads_in_light(h: &Harness<'static, GuiState>, labels: &[&str]) {
        assert_eq!(h.ctx.theme(), egui::Theme::Light);
        let colours = painted_colours(&h.output().shapes);
        let light = roles_in(&h.ctx, egui::Theme::Light);
        assert!(
            colours.iter().any(|c| {
                [light.surface_container_low, light.surface_container_high].contains(c)
            }),
            "no light container on screen"
        );
        let dark = dark_only(&h.ctx);
        let wrong: Vec<_> = colours.iter().filter(|c| dark.contains(c)).collect();
        assert!(wrong.is_empty(), "dark colours in light: {wrong:?}");
        for label in labels {
            assert!(
                h.query_all_by_label_contains(label).next().is_some(),
                "{label} is not shown"
            );
        }
    }

    /// Switches `h` to the dark look and lets it settle.
    pub(crate) fn to_dark(h: &mut Harness<'static, GuiState>) {
        h.state_mut().theme = egui::ThemePreference::Dark;
        h.ctx.set_theme(egui::Theme::Dark);
        h.run();
    }

    /// `h` draws in the dark theme: a dark container is on screen, no light one is, and each of
    /// `labels` is shown.
    pub(crate) fn assert_reads_in_dark(h: &Harness<'static, GuiState>, labels: &[&str]) {
        assert_eq!(h.ctx.theme(), egui::Theme::Dark);
        let colours = painted_colours(&h.output().shapes);
        let dark = roles_in(&h.ctx, egui::Theme::Dark);
        assert!(
            colours
                .iter()
                .any(|c| { [dark.surface_container_low, dark.surface_container_high].contains(c) }),
            "no dark container on screen"
        );
        // the light theme's own surface and containers, less any tone the dark scheme shares;
        // not the lowest one (white): pictures and marks are white in both themes
        let l = roles_in(&h.ctx, egui::Theme::Light);
        let dark_tones = [
            dark.surface,
            dark.surface_container_lowest,
            dark.surface_container_low,
            dark.surface_container,
            dark.surface_container_high,
            dark.surface_container_highest,
            dark.on_surface,
            dark.on_surface_variant,
            dark.on_primary_container,
            dark.on_secondary_container,
            dark.on_tertiary_container,
            dark.primary,
            dark.outline,
        ];
        let light: Vec<Color32> = [
            l.surface,
            l.surface_container_low,
            l.surface_container,
            l.surface_container_high,
            l.surface_container_highest,
        ]
        .into_iter()
        .filter(|c| !dark_tones.contains(c))
        .collect();
        let wrong: Vec<_> = colours.iter().filter(|c| light.contains(c)).collect();
        assert!(wrong.is_empty(), "light colours in dark: {wrong:?}");
        for label in labels {
            assert!(
                h.query_all_by_label_contains(label).next().is_some(),
                "{label} is not shown"
            );
        }
    }

    #[test]
    fn the_file_bar_lies_on_the_surface() {
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let f = fixture();
            let mut h = themed(state_at(&f, "project/"), theme);
            h.get_by_label("Files (F)").click();
            h.run();
            let bar = h.get_by_label("Back to the path").rect();
            let cards = panes(&h);
            assert_eq!(cards.len(), 2, "{theme:?}: {cards:?}");
            // the explorer's pane is as high as the bar and the file's pane together
            assert!(!cards.iter().any(|c| c.intersects(bar)), "{theme:?}");
            assert!(cards[0].top() <= bar.top() && cards[1].top() >= bar.bottom());
            assert!((cards[0].bottom() - cards[1].bottom()).abs() < 0.5);
        }
    }

    #[test]
    fn every_view_renders_in_light() {
        // explorer and file bar
        let f = fixture();
        let mut h = themed(state_at(&f, "project/"), egui::Theme::Light);
        h.get_by_label("Files (F)").click();
        h.run();
        assert_reads_in_light(
            &h,
            &["Search files", "Only changes", "Choose a file on the left."],
        );
        // settings: every sheet
        for sheet in crate::state::SHEETS {
            let mut h = themed(state_at(&f, ".."), egui::Theme::Light);
            h.state_mut().sheet = Some(sheet);
            h.run();
            assert_reads_in_light(&h, &[sheet.title()]);
        }
        // dialogs: the question before a mod replaces another
        let az = tempfile::tempdir().unwrap();
        let mut state = asked_to_replace(&f, az.path());
        state.theme = egui::ThemePreference::Light;
        let mut h = harness_sized(state, 0.25, eframe::egui::vec2(1440.0, 900.0));
        h.ctx.set_theme(egui::Theme::Light);
        h.run();
        let text = h.state().confirm.clone().unwrap().text;
        assert_reads_in_light(&h, &[&text]);
    }

    /// `state` in a 1440 x 900 GPU harness in `theme` with the seed `seed`.
    fn gpu(state: GuiState, theme: egui::Theme, seed: usize) -> Harness<'static, GuiState> {
        gpu_sized(state, theme, seed, eframe::egui::vec2(1440.0, 900.0))
    }

    /// The looks the tools' views are rendered in: a name, the theme, the seed and the size. With
    /// `$CITRUSTOOL_PNG_SCREENSHOTS` only those of `docs/screenshots`.
    pub(crate) fn looks() -> Vec<(String, egui::Theme, usize, egui::Vec2)> {
        if std::env::var_os("CITRUSTOOL_PNG_SCREENSHOTS").is_some() {
            return [("light", egui::Theme::Light), ("dark", egui::Theme::Dark)]
                .map(|(name, theme)| (format!("{name}-"), theme, 0, egui::vec2(1440.0, 900.0)))
                .into();
        }
        let mut looks = Vec::new();
        for (theme, name) in [(egui::Theme::Light, "light"), (egui::Theme::Dark, "dark")] {
            for (seed, seed_name, size_name, size) in [
                (0, "lime", "", (1280.0, 800.0)),
                (0, "lime", "smallest-", (640.0, 420.0)),
                (0, "lime", "test-", (1100.0, 700.0)),
                (2, "lemon", "", (1280.0, 800.0)),
            ] {
                let size = egui::vec2(size.0, size.1);
                looks.push((format!("{seed_name}-{name}-{size_name}"), theme, seed, size));
            }
        }
        looks
    }

    pub(crate) fn gpu_sized(
        mut state: GuiState,
        theme: egui::Theme,
        seed: usize,
        size: egui::Vec2,
    ) -> Harness<'static, GuiState> {
        state.theme = theme.into();
        state.seed = seed;
        let colour = state.seed_colour();
        let mut h = Harness::builder()
            .with_size(size)
            .with_step_dt(0.25)
            .wgpu()
            .with_context_setup(move |ctx| {
                crate::theme::install_fonts(ctx, false);
                crate::theme::apply(ctx, colour, theme.into());
            })
            .build_ui_state(|ui, state: &mut GuiState| draw(ui, state), state);
        h.ctx.set_theme(theme);
        h.run();
        h
    }

    /// The main views (library and path, files with a texture, text, audio, model) in light and
    /// dark for Lime and Lemon, as PNGs into `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with
    /// `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_material_you_views() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        for (seed, seed_name) in [(0, "lime"), (2, "lemon")] {
            for (theme, theme_name) in [(egui::Theme::Light, "light"), (egui::Theme::Dark, "dark")]
            {
                let save = |h: &mut Harness<'static, GuiState>, view: &str| {
                    h.render()
                        .unwrap()
                        .save(dir.join(format!("{seed_name}-{theme_name}-{view}.png")))
                        .unwrap();
                };
                let files = |f: &Fixture| {
                    let mut h = gpu(state_at(f, "project/"), theme, seed);
                    h.get_by_label("Files (F)").click();
                    h.run();
                    h
                };
                // the library and the path of a project
                let f = fixture();
                let mut h = gpu(state_at(&f, "project/"), theme, seed);
                save(&mut h, "path");
                // files with a texture
                let f = fixture();
                super::texture::tests::with_textures(&f);
                let mut h = files(&f);
                super::texture::tests::open_model(&mut h);
                save(&mut h, "texture");
                // text
                let f = fixture();
                super::text::tests::with_text(&f);
                let mut h = files(&f);
                super::text::tests::open_talk(&mut h);
                save(&mut h, "text");
                // audio
                let f = fixture();
                super::audio::tests::with_audio(&f);
                let mut h = files(&f);
                h.get_by_label("town.bcstm").click();
                h.run();
                save(&mut h, "audio");
                // model
                let f = fixture();
                super::model::tests::with_model(&f);
                let mut h = files(&f);
                super::model::tests::open_file(&mut h);
                h.run();
                save(&mut h, "model");
            }
        }
    }

    /// The frame (top bar, library, path, explanation, menu) in light and dark for Lime and
    /// Lemon, and in narrow windows, as PNGs into `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand
    /// with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_frame() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        for (seed, seed_name) in [(0, "lime"), (2, "lemon")] {
            for (theme, theme_name) in [(egui::Theme::Light, "light"), (egui::Theme::Dark, "dark")]
            {
                // a project with one change, its files read
                let shot = |view: &str, name: &str, explain: bool, size: [f32; 2], act: &str| {
                    let f = fixture();
                    let project = f.dir.path().join("project");
                    let file = "0000/romfs/a.txt";
                    std::fs::write(project.join(file), b"edited").unwrap();
                    let original = project
                        .join(citrustool_texture::project::ORIGINALS)
                        .join(file);
                    std::fs::create_dir_all(original.parent().unwrap()).unwrap();
                    std::fs::write(original, b"as unpacked").unwrap();
                    std::fs::write(f.dir.path().join("hello.elf"), sample_elf()).unwrap();
                    let mut state = state_at(&f, name);
                    state.settings.explain_steps = explain;
                    if name == "project/" {
                        state.sync_form();
                        state.load_files();
                        state.tick();
                        state.status = None;
                    }
                    let mut h = gpu_sized(state, theme, seed, size.into());
                    if !act.is_empty() {
                        h.get_by_label(act).click();
                        h.run();
                    }
                    h.render()
                        .unwrap()
                        .save(dir.join(format!("{seed_name}-{theme_name}-{view}.png")))
                        .unwrap();
                };
                let wide = [1280.0, 800.0];
                shot("path", "project/", true, wide, "");
                shot("build", "project/", true, [1440.0, 900.0], "Build (B)");
                shot("game", "game.cia", false, wide, "");
                shot("menu", "notes.txt", true, wide, "Settings");
                shot("start", "..", true, wide, "");
                shot("default", "project/", false, [1100.0, 700.0], "");
                shot("narrow", "project/", true, [1024.0, 700.0], "");
                shot("smallest", "project/", true, [640.0, 700.0], "");
                shot("new", "hello.elf", false, wide, "");
            }
        }
    }

    /// The search's results, the first start and a project that cannot be built, as PNGs into
    /// `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_frames_other_states() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let save = |make: &dyn Fn() -> GuiState, view: &str, search: bool| {
            for (theme, name) in [(egui::Theme::Light, "light"), (egui::Theme::Dark, "dark")] {
                let mut h = gpu_sized(make(), theme, 0, egui::vec2(1280.0, 800.0));
                if search {
                    h.get_by_label("Search").focus();
                    h.run();
                    h.get_by_label("Search").type_text("e");
                    h.run();
                }
                h.render()
                    .unwrap()
                    .save(dir.join(format!("lime-{name}-{view}.png")))
                    .unwrap();
            }
        };
        let f = fixture();
        save(&|| state_at(&f, "game.cia"), "search", true);
        let first = || {
            let mut state = state_at(&f, "game.cia");
            state.keys = Some(f.dir.path().join("none/keys.txt"));
            state.reread_keys();
            state
        };
        save(&first, "first-start", false);
        std::fs::write(f.dir.path().join("project/citrus.toml"), "broken").unwrap();
        save(&|| state_at(&f, "project/"), "broken", false);
    }

    /// The questions asked before something is replaced or left out, the mod card and a report,
    /// as PNGs into `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_questions() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        for (look, theme, seed, size) in looks() {
            let save = |h: &mut Harness<'static, GuiState>, view: &str| {
                h.render()
                    .unwrap()
                    .save(dir.join(format!("{look}{view}.png")))
                    .unwrap();
            };
            let f = fixture();
            edited(&f);
            let az = tempfile::tempdir().unwrap();
            let title = az.path().join("load/mods/0004000000ABC000");
            std::fs::create_dir_all(title.join("romfs")).unwrap();
            std::fs::write(title.join("romfs/x.bin"), b"theirs").unwrap();
            let mut state = state_at(&f, "project/");
            state.settings.azahar_dir = Some(az.path().to_path_buf());
            state.settings.mod_destination =
                Some(citrustool::front::settings::ModDestination::Azahar);
            let mut h = gpu_sized(state, theme, seed, size);
            h.get_by_label("As a mod (M)").click_accesskit();
            h.run();
            save(&mut h, "mod");
            button(&h, "Send mod").click_accesskit();
            h.run();
            button(&h, "Replace").scroll_to_me();
            h.run();
            save(&mut h, "ask-replace");
            let f = fixture();
            grown_tail_project(&f);
            let mut state = state_at(&f, "card/");
            state.sync_form();
            state.choose_action(citrustool::front::actions::QuickAction::Build);
            state.choose_target(Target::GameCard);
            state.run_form();
            state.tick();
            let mut h = gpu_sized(state, theme, seed, size);
            button(&h, "Build without it").scroll_to_me();
            h.run();
            save(&mut h, "ask-tail");
            let f = fixture();
            let mut h = gpu_sized(state_at(&f, "game.cia"), theme, seed, size);
            h.key_press(egui::Key::I);
            h.run();
            h.state_mut().tick();
            h.run();
            save(&mut h, "report");
        }
    }

    /// The GUI at 1440 x 900 in `theme`.
    fn themed(state: GuiState, theme: egui::Theme) -> Harness<'static, GuiState> {
        let mut state = state;
        state.theme = theme.into();
        let mut h = harness_sized(state, 0.25, eframe::egui::vec2(1440.0, 900.0));
        // the harness starts in its own theme; the style follows the context's
        h.ctx.set_theme(theme);
        h.run();
        h
    }

    /// Straight lines (the ground's walls are diagonal) that run across the window or down the
    /// list's edge would be egui's panel separators.
    fn assert_no_separator_lines(theme: egui::Theme) {
        let f = fixture();
        let h = themed(state_at(&f, ".."), theme);
        let long: Vec<_> = h
            .output()
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::LineSegment { points, .. } => Some(*points),
                _ => None,
            })
            .filter(|[a, b]| {
                (a.y == b.y && (a.x - b.x).abs() > 1000.0)
                    || (a.x == b.x && (a.y - b.y).abs() > 500.0)
            })
            .collect();
        assert!(long.is_empty(), "{theme:?}: {long:?}");
    }

    #[test]
    fn dark_panels_draw_no_separator_lines() {
        assert_no_separator_lines(egui::Theme::Dark);
    }

    #[test]
    fn no_separator_lines_in_light() {
        assert_no_separator_lines(egui::Theme::Light);
    }

    /// Every filled rectangle drawn: its rect, fill and stroke colour (a frame with a shadow
    /// paints a list of shapes).
    fn drawn_rects(h: &Harness<'static, GuiState>) -> Vec<(egui::Rect, Color32, Color32)> {
        fn rects_in(shape: &egui::epaint::Shape, out: &mut Vec<(egui::Rect, Color32, Color32)>) {
            match shape {
                egui::epaint::Shape::Rect(r) => out.push((r.rect, r.fill, r.stroke.color)),
                egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| rects_in(s, out)),
                _ => {}
            }
        }
        let mut rects = Vec::new();
        for s in &h.output().shapes {
            rects_in(&s.shape, &mut rects);
        }
        rects
    }

    /// The pane cards of `h`: the tall rectangles filled with surface container low and no edge
    /// (cards inside a pane are shorter).
    fn panes(h: &Harness<'static, GuiState>) -> Vec<egui::Rect> {
        let low = roles_in(&h.ctx, h.ctx.theme()).surface_container_low;
        let tall = h.ctx.content_rect().height() * 0.6;
        drawn_rects(h)
            .into_iter()
            .filter(|(r, fill, edge)| {
                *fill == low && *edge == Color32::TRANSPARENT && r.height() > tall
            })
            .map(|(r, ..)| r)
            .collect()
    }

    #[test]
    fn panes_are_cards_on_the_surface() {
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let f = fixture();
            let h = themed(state_at(&f, ".."), theme);
            // the library and the middle; the bars lie on the surface itself
            let cards = panes(&h);
            assert_eq!(cards.len(), 2, "{theme:?}: {cards:?}");
            // 12 px to the window's edge (inside the harness' own 8 px frame) and 12 px apart
            let (library, middle) = (cards[0], cards[1]);
            let screen = h.ctx.content_rect();
            let harness_margin = 8.0;
            assert!((library.left() - screen.left() - 12.0 - harness_margin).abs() < 0.5);
            assert!((middle.left() - library.right() - 12.0).abs() < 0.5);
            assert!((screen.right() - middle.right() - 12.0 - harness_margin).abs() < 0.5);
            // the surface lies under everything
            let surface = roles_in(&h.ctx, theme).surface;
            assert!(
                drawn_rects(&h)
                    .iter()
                    .any(|(r, fill, _)| *fill == surface && r.contains_rect(screen)),
                "{theme:?}: no surface under the window"
            );
            assert_eq!(h.ctx.global_style().visuals.panel_fill, surface);
        }
    }

    #[test]
    fn the_column_explorer_and_rail_are_cards_too() {
        let f = fixture();
        let mut state = state_at(&f, "project/");
        state.settings.explain_steps = true;
        let h = themed(state, egui::Theme::Light);
        assert!(h.query_by_label("An unpacked project").is_some());
        // the library; the column is on the tertiary container, the path on the surface
        assert_eq!(panes(&h).len(), 1);
        for folded in [false, true] {
            let mut state = state_at(&f, "project/");
            state.sync_form();
            state.load_files();
            state.tick();
            state.open_files(None);
            state.tick();
            state.open.as_mut().unwrap().folded = folded;
            let h = themed(state, egui::Theme::Dark);
            assert_eq!(panes(&h).len(), 2, "folded {folded}");
        }
    }

    /// The textured meshes `h` drew, less the font atlas and the top bar's logo.
    fn textured_meshes(h: &Harness<'static, GuiState>) -> Vec<egui::TextureId> {
        let logo = crate::icon::logo_texture(&h.ctx, h.ctx.theme()).id();
        fn walk(shape: &egui::epaint::Shape, out: &mut Vec<egui::TextureId>) {
            match shape {
                egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                egui::epaint::Shape::Mesh(m) => out.push(m.texture_id),
                egui::epaint::Shape::Rect(r)
                    if r.fill_texture_id() != egui::TextureId::default() =>
                {
                    out.push(r.fill_texture_id())
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        h.output()
            .shapes
            .iter()
            .for_each(|s| walk(&s.shape, &mut out));
        out.retain(|id| *id != egui::TextureId::default() && *id != logo);
        out
    }

    #[test]
    fn no_texture_is_drawn() {
        let f = fixture();
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            // the path, a sheet and the file view: no ground, grain or glass is laid anywhere
            let h = themed(state_at(&f, "project/"), theme);
            assert_eq!(textured_meshes(&h), vec![], "{theme:?} path");
            let mut state = state_at(&f, "..");
            state.sheet = Some(crate::state::Sheet::About);
            let h = themed(state, theme);
            assert_eq!(textured_meshes(&h), vec![], "{theme:?} sheet");
            let mut h = themed(state_at(&f, "project/"), theme);
            h.get_by_label("Files (F)").click();
            h.run();
            assert_eq!(textured_meshes(&h), vec![], "{theme:?} files");
            // and no diagonal line (the old segment walls)
            let diagonal = h.output().shapes.iter().any(|s| {
                matches!(&s.shape, egui::epaint::Shape::LineSegment { points: [a, b], .. }
                    if a.x != b.x && a.y != b.y)
            });
            assert!(!diagonal, "{theme:?}: a diagonal line");
        }
    }

    #[test]
    fn sheets_are_opaque_dialogs() {
        for t in [egui::Theme::Dark, egui::Theme::Light] {
            let mut frame = None;
            let mut h = Harness::builder()
                .with_context_setup(move |ctx| theme::install_style(ctx, t.into()))
                .build_ui(|ui| frame = Some(sheet_frame(ui, 12.0)));
            h.ctx.set_theme(t);
            h.step();
            h.step();
            drop(h);
            let frame = frame.unwrap();
            let roles = crate::look::tokens(crate::look::DEFAULT_SEED, t).roles;
            assert_eq!(frame.fill, roles.surface_container_high, "{t:?}");
            assert_eq!(frame.corner_radius, CornerRadius::same(28));
            assert_eq!(frame.shadow, theme::DIALOG_SHADOW);
            assert_eq!(frame.stroke, Stroke::NONE);
        }
    }

    #[test]
    fn seed_and_theme_change_restyle_at_once() {
        let f = fixture();
        let mut h = themed(state_at(&f, "project/"), egui::Theme::Light);
        let lime = crate::look::tokens(crate::look::DEFAULT_SEED, egui::Theme::Light).roles;
        assert_eq!(panes(&h).len(), 1);
        // a new seed: the very next frame draws its roles and none of the old seed's
        h.state_mut().set_seed(2);
        h.step();
        let lemon_seed = crate::scheme::SEEDS[2].1;
        let lemon = crate::look::tokens(lemon_seed, egui::Theme::Light).roles;
        assert_eq!(crate::look::seed(&h.ctx), lemon_seed);
        assert_eq!(h.ctx.global_style().visuals.panel_fill, lemon.surface);
        let colours = painted_colours(&h.output().shapes);
        assert!(colours.contains(&lemon.surface_container_low));
        assert!(colours.contains(&lemon.surface));
        for old in [lime.surface, lime.surface_container_low, lime.primary] {
            assert!(!colours.contains(&old), "Lime's {old:?} is still drawn");
        }
        // the theme too: the next frame is dark Lemon
        h.state_mut().set_theme(egui::ThemePreference::Dark);
        h.ctx.set_theme(egui::Theme::Dark);
        h.step();
        let dark = crate::look::tokens(lemon_seed, egui::Theme::Dark).roles;
        let colours = painted_colours(&h.output().shapes);
        assert!(colours.contains(&dark.surface_container_low));
        assert!(!colours.contains(&lemon.surface_container_low));
        // both themes' styles carry the seed, so a system switch keeps it
        assert_eq!(
            h.ctx.style_of(egui::Theme::Light).visuals.panel_fill,
            lemon.surface
        );
    }

    #[test]
    fn window_lists_the_folder() {
        let f = fixture();
        let harness = harness(state_at(&f, ".."));
        // rows are named by their file names; what they show is in folder_rows_show_titles
        for label in ["game.cia", "project/", "notes.txt", "app.cxi"] {
            harness.get_by_label(label);
        }
    }

    #[test]
    fn the_browsed_folder_is_remembered() {
        let f = fixture();
        let mut state = state_at(&f, "sub/");
        state.listing.enter().unwrap();
        state.tick();
        assert_eq!(state.settings.last_folder, Some(f.dir.path().join("sub")));
    }

    #[test]
    fn cards_follow_the_selection() {
        let f = fixture();
        let harness = harness(state_at(&f, "game.cia"));
        for label in ["Unpack (X)", "Info (I)", "Verify (V)"] {
            harness.get_by_label(label);
        }
        button(&harness, "Unpack");
        assert!(harness.query_by_label("Build (B)").is_none());
        let harness = super::tests::harness(state_at(&f, "project/"));
        for label in [
            "Build (B)",
            "Info (I)",
            "For the emulator",
            "For the console",
        ] {
            harness.get_by_label(label);
        }
        // a project opens on its path: the build card waits for Build or a target row
        assert!(
            harness
                .query_by_role_and_label(egui::accesskit::Role::Button, "Build")
                .is_none()
        );
        assert!(harness.query_by_label("Unpack (X)").is_none());
        assert!(harness.query_by_label("Verify (V)").is_none());
        let harness = super::tests::harness(state_at(&f, ".."));
        for label in ["Unpack a game or app", "Build it again", "What you need"] {
            harness.get_by_label(label);
        }
    }

    #[test]
    fn the_top_bar_shows_the_logo_in_both_themes() {
        let f = fixture();
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let mut harness = harness(state_at(&f, ".."));
            harness.ctx.set_theme(theme);
            harness.run();
            harness.get_by_label("CitrusTool menu");
            // the variant drawn is the one for the theme on screen
            let id = crate::icon::logo_id(theme);
            assert!(
                harness
                    .ctx
                    .data(|d| d.get_temp::<egui::TextureHandle>(id))
                    .is_some()
            );
        }
    }

    #[test]
    fn key_details_show_a_missing_key_file() {
        let f = fixture();
        let mut state = state_at(&f, "..");
        state.keys = Some(f.dir.path().join("nope/keys.txt"));
        state.reread_keys();
        let mut harness = harness(state);
        assert!(harness.query_by_label_contains("Keys ready").is_none());
        harness.key_press(egui::Key::K);
        harness.run();
        harness.get_by_label_contains("no key file at");
    }

    #[test]
    fn double_click_opens_and_up_returns() {
        let f = fixture();
        let mut state = state_at(&f, "keys/");
        let at = state.listing.selected;
        state.activate(at);
        assert_eq!(state.listing.dir, f.dir.path().join("keys"));
        let mut harness = harness(state);
        harness.key_press(egui::Key::Backspace);
        harness.run();
        assert_eq!(harness.state().listing.dir, f.dir.path());
        assert_eq!(harness.state().listing.selected().unwrap().name, "keys/");
    }

    #[test]
    fn double_click_on_a_project_opens_its_files() {
        let f = fixture();
        let mut state = state_at(&f, "project/");
        let at = state.listing.selected;
        state.activate(at);
        assert_eq!(state.listing.dir, f.dir.path());
        assert_eq!(
            state.action,
            Some(citrustool::front::actions::QuickAction::Files)
        );
        let mut harness = harness(state);
        harness.run();
        harness.get_by_label("Only changes");
        harness.get_by_label("0000");
    }

    #[test]
    fn keys_move_the_selection() {
        let f = fixture();
        let mut harness = harness(state_at(&f, ".."));
        harness.key_press(egui::Key::ArrowDown);
        harness.run();
        assert_eq!(harness.state().listing.selected().unwrap().name, "keys/");
        harness.key_press(egui::Key::End);
        harness.run();
        assert_eq!(
            harness.state().listing.selected().unwrap().name,
            "notes.txt"
        );
    }

    #[test]
    fn dropped_file_is_selected() {
        let f = fixture();
        let mut state = GuiState::new(f.dir.path().join("keys"), None);
        state.drop_path(&f.dir.path().join("game.cia"));
        assert_eq!(state.listing.dir, f.dir.path());
        assert_eq!(state.listing.selected().unwrap().name, "game.cia");
        state.drop_path(&f.dir.path().join("project"));
        assert_eq!(state.listing.dir, f.dir.path().join("project"));
    }

    #[test]
    fn large_and_odd_folders_stay_responsive() {
        use citrustool::front::listing::DETECT_AT_ONCE;
        let dir = tempfile::tempdir().unwrap();
        for i in 0..(DETECT_AT_ONCE + 300) {
            std::fs::write(dir.path().join(format!("f{i:04}.bin")), b"x").unwrap();
        }
        #[cfg(unix)]
        assert!(
            std::process::Command::new("mkfifo")
                .arg(dir.path().join("pipe"))
                .status()
                .unwrap()
                .success()
        );
        let started = std::time::Instant::now();
        let mut state = GuiState::new(dir.path().into(), None);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        #[cfg(unix)]
        assert!(
            state.listing.entries.iter().any(|e| e.name == "pipe"
                && e.kind == EntryKind::Unreadable("not a regular file".into()))
        );
        assert!(state.is_busy());
        while state.listing.has_pending() {
            state.tick();
        }
        assert!(!state.is_busy());
    }

    #[test]
    fn info_report_shows_the_cli_text() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Info (I)").click();
        harness.run();
        assert!(
            harness
                .query_all_by_label_contains("0004000000ABC000")
                .next()
                .is_some()
        );
        assert!(
            harness
                .query_all_by_label_contains("Title ID")
                .next()
                .is_some()
        );
    }

    #[test]
    fn verify_marks_problems() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Verify (V)").click();
        harness.run();
        // the verdict may carry a count of exceptions after it
        harness.get_by_label_contains("verified");
        let mut bytes = std::fs::read(f.dir.path().join("game.cia")).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 0xFF;
        std::fs::write(f.dir.path().join("game.cia"), bytes).unwrap();
        harness.key_press(egui::Key::V);
        harness.run();
        harness.get_by_label_contains("problems found");
    }

    fn verify_outcome(text: &str) -> GuiState {
        let mut state = GuiState::new(".".into(), None);
        state.run_now = true;
        let text = text.to_string();
        state.start("verify x.cia", move |_| {
            Ok(citrustool::ops::Outcome {
                text,
                notes: Vec::new(),
                failure: None,
                summary: None,
            })
        });
        state
    }

    #[test]
    fn verify_verdict_counts_its_exceptions() {
        let text = format!(
            "Signatures\n  {:<32}  valid\n  {:<32}  invalid (needs signature patches to install)\nresult: ok\n",
            "TMD", "ticket"
        );
        let harness = harness(verify_outcome(&text));
        // the verdict, then its count as a link to the first exception
        harness.get_by_label("verified");
        harness.get_by_label(", 1 exception");
        let clean = format!("Hashes\n  {:<32}  good\nresult: ok\n", "content 0");
        let harness = super::tests::harness(verify_outcome(&clean));
        harness.get_by_label("verified");
        assert!(harness.query_by_label_contains("exception").is_none());
    }

    #[test]
    fn letters_run_the_cards() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.key_press(egui::Key::I);
        harness.run();
        assert_eq!(
            harness.state().report.as_ref().unwrap().title,
            "info game.cia"
        );
        harness.key_press(egui::Key::V);
        harness.run();
        assert_eq!(
            harness.state().report.as_ref().unwrap().title,
            "verify game.cia"
        );
        harness.key_press(egui::Key::K);
        harness.run();
        assert_eq!(harness.state().report.as_ref().unwrap().title, "key status");
        harness.key_press(egui::Key::X);
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
        harness.run();
        assert!(f.dir.path().join("game v2.3.0/citrus.toml").exists());

        let mut harness = super::tests::harness(state_at(&f, "project/"));
        harness.key_press(egui::Key::B);
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
        harness.run();
        assert!(f.dir.path().join("project-build.cia").exists());
        harness.key_press(egui::Key::S);
        harness.run();
        assert!(harness.state().menu_open);
    }

    #[test]
    fn enter_in_the_output_runs_the_card() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Output").focus();
        harness.run();
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert!(f.dir.path().join("game v2.3.0/citrus.toml").exists());
    }

    #[test]
    fn keys_sheet_opens_from_the_menu_and_escape_closes() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("CitrusTool menu").click();
        harness.run();
        harness.get_by_label_contains("Keys and seeds").click();
        harness.run();
        assert_eq!(harness.state().sheet, Some(Sheet::Keys));
        for label in ["Keys", "Seeds", "Use console dump…", "Import key file…"] {
            harness.get_by_label(label);
        }
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert_eq!(harness.state().sheet, None);
    }

    #[test]
    fn top_bar_has_menu_path_and_open() {
        let f = fixture();
        let harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("CitrusTool menu");
        harness.get_by_label("Open folder");
        harness.get_by_label("Folder path");
        for gone in ["Up", "Setup", "Open folder…", "Keys missing"] {
            assert!(harness.query_by_label(gone).is_none(), "{gone}");
        }
    }

    #[test]
    fn folder_path_and_change_are_in_the_library() {
        let f = fixture();
        let harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Folder path");
        harness.get_by_label("Open folder");
    }

    #[test]
    fn group_headers_are_nodes_in_display_order() {
        use egui_kittest::kittest::NodeT;
        let f = fixture();
        let state = state_at(&f, "..");
        let expected: Vec<&str> = list::lines(&state.listing.entries)
            .into_iter()
            .filter_map(|l| match l {
                list::Line::Header(g) => Some(g.title()),
                list::Line::Entry(_) => None,
            })
            .collect();
        let harness = harness(state);
        let found: Vec<String> = harness
            .query_all_by_role(egui::accesskit::Role::Heading)
            .filter_map(|n| n.accesskit_node().label())
            .collect();
        assert!(found.len() >= 2, "{found:?}");
        assert_eq!(found[..], expected[..found.len()], "{found:?}");
    }

    #[test]
    fn the_long_path_is_edited_in_full() {
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        // a path far longer than the field
        let deep = f.dir.path().join("a".repeat(120));
        std::fs::create_dir(&deep).unwrap();
        state.open(deep.clone());
        let full = deep.display().to_string();
        let mut harness = harness(state);
        // unfocused, the shortened path is a label, not an edit field
        assert!(
            harness
                .query_all_by_role(egui::accesskit::Role::TextInput)
                .all(|n| egui_kittest::kittest::NodeT::accesskit_node(&n)
                    .label()
                    .as_deref()
                    != Some("Folder path"))
        );
        harness.get_by_label("Folder path").focus();
        harness.run();
        assert!(harness.get_by_label("Folder path").is_focused());
        assert_eq!(harness.state().path_input, full);
        let id = egui::Id::unique("library_folder_path");
        let range = egui::TextEdit::load_state(&harness.ctx, id)
            .and_then(|s| s.cursor.char_range())
            .expect("the cursor is set");
        assert!(range.primary.index.0 <= full.chars().count());
        assert!(range.secondary.index.0 <= full.chars().count());
    }

    #[test]
    fn enter_in_the_path_editor_opens_the_typed_folder() {
        let f = fixture();
        let other = f.dir.path().join("second");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("note.txt"), b"x").unwrap();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Folder path").focus();
        harness.run();
        let ctrl = egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        harness.key_press_modifiers(ctrl, egui::Key::A);
        harness.run();
        harness
            .get_by_label("Folder path")
            .type_text(&other.display().to_string());
        harness.run();
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert_eq!(harness.state().listing.dir, other);
        assert!(
            harness
                .state()
                .listing
                .entries
                .iter()
                .any(|e| e.name == "note.txt")
        );
    }

    #[test]
    fn arrow_keys_follow_the_shown_order() {
        let f = fixture();
        let mut state = state_at(&f, "..");
        let order: Vec<usize> = list::lines(&state.listing.entries)
            .into_iter()
            .filter_map(|l| match l {
                list::Line::Entry(i) => Some(i),
                list::Line::Header(_) => None,
            })
            .collect();
        assert!(
            order.windows(2).any(|w| w[0] > w[1]),
            "the fixture reorders"
        );
        state.listing.selected = order[0];
        let mut harness = harness(state);
        for next in &order[1..] {
            harness.key_press(egui::Key::ArrowDown);
            harness.run();
            assert_eq!(harness.state().listing.selected, *next);
        }
        harness.key_press(egui::Key::Home);
        harness.run();
        assert_eq!(harness.state().listing.selected, order[0]);
    }

    #[test]
    fn key_check_shows_when_keys_are_ready() {
        let f = fixture();
        let harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label_contains("Keys ready:");
    }

    #[test]
    fn broken_keys_need_attention() {
        let f = fixture();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("keys.txt"), "garbage\n").unwrap();
        let mut state = state_at(&f, "game.cia");
        state.keys = Some(dir.path().join("keys.txt"));
        state.reread_keys();
        let harness = harness(state);
        harness.get_by_label("Keys need attention");
        assert!(harness.query_by_label_contains("Keys ready").is_none());
    }

    #[test]
    fn missing_keys_show_nothing_in_the_bar() {
        let f = fixture();
        let dir = tempfile::tempdir().unwrap();
        let mut state = state_at(&f, "game.cia");
        state.keys = Some(dir.path().join("keys.txt"));
        state.reread_keys();
        let harness = harness(state);
        assert!(harness.query_by_label_contains("Keys ready").is_none());
        assert!(harness.query_by_label("Keys need attention").is_none());
    }

    #[test]
    fn menu_opens_each_sheet() {
        let f = fixture();
        for (entry, sheet, label) in [
            ("Keys and seeds", Sheet::Keys, "Use console dump…"),
            ("Console", Sheet::Console, "Test connection"),
            ("Emulator", Sheet::Emulator, "Choose folder…"),
            ("Appearance", Sheet::Appearance, "System"),
            (
                "Keyboard shortcuts",
                Sheet::Shortcuts,
                "Unpack the title, or decompress code",
            ),
            (
                "About CitrusTool",
                Sheet::About,
                concat!("Version ", env!("CARGO_PKG_VERSION")),
            ),
        ] {
            let mut harness = harness(state_at(&f, "game.cia"));
            harness.get_by_label("CitrusTool menu").click();
            harness.run();
            harness.get_by_label_contains(entry).click();
            harness.run();
            assert_eq!(harness.state().sheet, Some(sheet), "{entry}");
            harness.get_by_label(label);
        }
    }

    #[test]
    fn setup_imports_a_key_file() {
        let f = fixture();
        let dir = tempfile::tempdir().unwrap();
        let mut state = state_at(&f, "game.cia");
        state.keys = Some(dir.path().join("cfg/keys.txt"));
        state.reread_keys();
        assert_eq!(state.keys_count, None);
        state.setup_import(f.keys.clone());
        assert!(state.keys_count.is_some(), "{:?}", state.status);
        let harness = harness(state);
        harness.get_by_label_contains("Keys ready:");
    }

    #[test]
    fn unpack_warns_without_keys() {
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        state.keys = None;
        state.reread_keys();
        let harness = harness(state);
        harness.get_by_label("Encrypted titles need your console's keys.");
        harness.get_by_label("Keys and seeds…");
    }

    #[test]
    fn filled_controls_answer_the_pointer() {
        let content = Color32::WHITE;
        assert_eq!(crate::widgets::state_layer(content, false, false), None);
        let hovered = crate::widgets::state_layer(content, true, false).unwrap();
        let pressed = crate::widgets::state_layer(content, true, true).unwrap();
        assert!(
            hovered.a() > 0 && pressed.a() > hovered.a(),
            "{hovered:?} {pressed:?}"
        );
    }

    #[test]
    fn folder_drawer_opens_at_its_default_width() {
        let f = fixture();
        let harness = harness(state_at(&f, ".."));
        let row = harness.get_by_label("game.cia").rect();
        assert!(row.max.x > 300.0 - 20.0, "drawer row ends at {}", row.max.x);
    }

    #[test]
    fn folder_rows_show_titles() {
        let f = fixture();
        let state = state_at(&f, "..");
        let texts = |name: &str| {
            row_texts(
                state
                    .listing
                    .entries
                    .iter()
                    .find(|e| e.name == name)
                    .unwrap(),
            )
        };
        assert_eq!(
            texts("game.cia"),
            ("game".into(), Some("Game · v2.3.0".into()))
        );
        assert_eq!(
            texts("project/"),
            ("game".into(), Some("Project · Game · v2.3.0".into()))
        );
        assert_eq!(texts("sub/"), ("sub/".into(), None));
        // the library rows join the parts with commas, never the middle dot
        let library = |name: &str| {
            list::library_texts(
                state
                    .listing
                    .entries
                    .iter()
                    .find(|e| e.name == name)
                    .unwrap(),
            )
            .1
        };
        assert_eq!(
            library("project/").as_deref(),
            Some("Project, Game, v2.3.0")
        );
        let detail = library("game.cia").unwrap();
        assert!(detail.contains(", ") && !detail.contains('·'), "{detail}");
        let harness = harness(state);
        assert!(harness.query_by_label("CIA").is_none());
    }

    #[test]
    fn selected_file_name_is_readable_without_hovering() {
        let f = fixture();
        let harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("game.cia, Title ID 0004000000ABC000");
    }

    #[test]
    fn info_opens_with_the_three_answers() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Info (I)").click();
        harness.run();
        for label in [
            "What",
            "Emulator",
            "Console",
            "Not for the emulator yet",
            "Installs only with signature patches",
            "game · Info",
        ] {
            harness.get_by_label(label);
        }
    }

    #[test]
    fn exception_link_jumps_to_the_first_exception() {
        let mut text = String::from("Hashes\n");
        for i in 0..1000 {
            let status = if i == 600 { "BAD" } else { "good" };
            text += &format!("  {:<32}  {status}\n", format!("line {i}"));
        }
        text += "result: ok\n";
        let mut harness = harness(verify_outcome(&text));
        assert!(harness.query_by_label_contains("line 600 ").is_none());
        harness.get_by_label(", 1 exception").click();
        harness.run_steps(3);
        assert!(harness.query_by_label_contains("line 600 ").is_some());
    }

    #[test]
    fn copy_text_is_unchanged() {
        let f = fixture();
        let game = f.dir.path().join("game.cia");
        let mut state = state_at(&f, "game.cia");
        state.info();
        let cli = citrustool::ops::info(&game, Some(&f.keys)).unwrap();
        assert_eq!(state.report.unwrap().text(), cli.text);
    }

    fn sample_summary() -> citrustool::front::summary::Summary {
        use citrustool::front::summary::{Readiness, Ready, Summary};
        use citrustool::front::title::{TitleKind, TitleLine};
        let answer = |ready, headline: &str| Readiness {
            ready,
            headline: headline.into(),
            reason: "because".into(),
        };
        Summary {
            title: TitleLine {
                name: "huge".into(),
                kind: Some(TitleKind::Game),
                title_id: Some(0x0004_0000_0000_1000),
                version: Some(0),
                region: None,
                project: false,
            },
            emulator: answer(Ready::Yes, "Runs in the emulator"),
            console: answer(Ready::No, "Not installable as is"),
        }
    }

    #[test]
    fn huge_title_report_with_headings_scrolls_to_its_end() {
        let mut state = GuiState::new(".".into(), None);
        state.run_now = true;
        let text: String = (0..70_000)
            .map(|i| {
                if i % 100 == 0 {
                    format!("Section {i}\n")
                } else {
                    format!("  line {i}\n")
                }
            })
            .collect();
        state.start("info huge", move |_| {
            Ok(citrustool::ops::Outcome {
                text,
                summary: Some(sample_summary()),
                ..Default::default()
            })
        });
        let mut harness = harness(state);
        harness.get_by_label("What");
        harness.get_by_label("Bottom").click();
        harness.run_steps(20);
        harness.get_by_label("  line 69999");
    }

    #[test]
    fn title_shows_the_unpack_card() {
        let f = fixture();
        let harness = harness(state_at(&f, "game.cia"));
        for label in ["game", "Game, v2.3.0", "Replace if it exists"] {
            harness.get_by_label(label);
        }
        button(&harness, "Unpack");
    }

    #[test]
    fn a_report_takes_the_workbench_and_esc_returns() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Info (I)").click();
        harness.run();
        harness.get_by_label("game · Info");
        assert!(
            harness
                .query_by_role_and_label(egui::accesskit::Role::Button, "Unpack")
                .is_none(),
            "the report has the room"
        );
        harness.get_by_label("Back to the path");
        harness.key_press(egui::Key::Escape);
        harness.run();
        button(&harness, "Unpack");
        assert_eq!(
            harness.state().action,
            Some(citrustool::front::actions::QuickAction::Unpack)
        );
        assert!(harness.query_by_label("game · Info").is_none());
    }

    #[test]
    fn reports_follow_the_selection() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Info (I)").click();
        harness.run();
        harness.get_by_label("game · Info");
        harness.key_press(egui::Key::ArrowUp);
        harness.run();
        assert_eq!(harness.state().listing.selected().unwrap().name, "app.cxi");
        assert!(harness.query_by_label("game · Info").is_none());
    }

    #[test]
    fn build_card_says_what_each_target_gives() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "project/"));
        harness.get_by_label("For the emulator").click_accesskit();
        harness.run();
        harness.get_by_label(Target::Emulator.explain());
        harness.get_by_label("For the console").click_accesskit();
        harness.run();
        harness.get_by_label(Target::Console.explain());
        harness.get_by_label("Advanced").click_accesskit();
        harness.run();
        harness.get_by_label(BuildMode::Auto.outcome());
    }

    #[test]
    fn setup_shows_its_refusal_and_replaces_when_asked() {
        let f = fixture();
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("keys.txt");
        std::fs::copy(&f.keys, &target).unwrap();
        let mut state = state_at(&f, "game.cia");
        state.keys = Some(target.clone());
        state.reread_keys();
        state.sheet = Some(Sheet::Keys);
        state.setup_import(f.keys.clone());
        let harness = harness(state);
        harness.get_by_label_contains("already has a key file");
        let mut state = state_at(&f, "game.cia");
        state.keys = Some(target);
        state.reread_keys();
        state.replace_keys = true;
        state.setup_import(f.keys.clone());
        assert!(!state.replace_keys, "replacing is asked for once");
        state.sheet = Some(Sheet::Keys);
        let harness = super::tests::harness(state);
        harness.get_by_label_contains("Imported");
    }

    #[test]
    fn an_unreadable_key_file_can_be_replaced() {
        let f = fixture();
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("keys.txt");
        std::fs::write(&target, "").unwrap();
        let mut state = state_at(&f, "..");
        state.keys = Some(target);
        state.reread_keys();
        assert_eq!(state.keys_count, None);
        state.sheet = Some(Sheet::Keys);
        let harness = harness(state);
        harness
            .get_by_label("Replace the existing keys")
            .scroll_to_me();
    }

    #[test]
    fn a_broken_project_says_why() {
        let f = fixture();
        std::fs::create_dir(f.dir.path().join("broken")).unwrap();
        std::fs::write(f.dir.path().join("broken/citrus.toml"), "not a manifest").unwrap();
        let harness = harness(state_at(&f, "broken/"));
        assert!(harness.query_by_label("Unpack a game or app").is_none());
        harness.get_by_label_contains("cannot be built");
    }

    #[test]
    fn unpacking_without_keys_points_at_setup() {
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        state.keys = Some(f.dir.path().join("nope/keys.txt"));
        state.reread_keys();
        state.unpack();
        let text = state.report.as_ref().unwrap().text();
        assert!(text.contains("Keys and seeds"), "{text}");
        assert!(!text.contains("citrustool keys"), "{text}");
    }

    #[test]
    fn a_failed_build_shows_no_old_result() {
        let f = fixture();
        let mut state = state_at(&f, "project/");
        state.build();
        assert!(state.built.is_some());
        // the same output again, without Replace: the build fails
        state.build();
        assert!(state.built.is_none(), "no stale Built after a failure");
    }

    #[test]
    fn theme_switch_is_remembered() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("gui-theme");
        let mut state = GuiState::new(".".into(), None);
        state.theme_file = Some(file.clone());
        let mut harness = harness(state);
        harness.state_mut().sheet = Some(Sheet::Appearance);
        harness.run();
        harness.get_by_label("Dark").click();
        harness.run();
        assert_eq!(harness.state().theme, egui::ThemePreference::Dark);
        assert_eq!(harness.ctx.theme(), egui::Theme::Dark);
        assert_eq!(
            crate::theme::load_preference(&file).theme,
            egui::ThemePreference::Dark
        );
        harness.get_by_label("Light").click();
        harness.run();
        assert_eq!(harness.ctx.theme(), egui::Theme::Light);
    }

    #[test]
    fn the_seed_is_saved_with_the_theme() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("gui-theme");
        let mut state = GuiState::new(".".into(), None);
        state.theme_file = Some(file.clone());
        assert_eq!(state.seed, 0, "Lime by default");
        state.set_seed(3);
        let saved = crate::theme::load_preference(&file);
        assert_eq!(
            (saved.theme, saved.seed),
            (egui::ThemePreference::System, 3)
        );
        // a theme change keeps the seed
        state.set_theme(egui::ThemePreference::Light);
        let saved = crate::theme::load_preference(&file);
        assert_eq!((saved.theme, saved.seed), (egui::ThemePreference::Light, 3));
    }

    #[test]
    fn long_names_leave_room_for_the_report() {
        let f = fixture();
        let long = format!(
            "{}.txt",
            "a very long No-Intro style name (Europe) (En,Fr,De) ".repeat(4)
        );
        std::fs::write(f.dir.path().join(&long), b"x").unwrap();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Info (I)").click();
        harness.run();
        let row = harness.get_by_label(&long).rect();
        assert!(
            row.max.x <= 1100.0 * 0.4 + 1.0,
            "folder row reaches {}",
            row.max.x
        );
        for button in ["Copy", "Top", "Bottom"] {
            let rect = harness.get_by_label(button).rect();
            assert!(rect.max.x <= 1100.0, "{button} at {rect:?} is off-screen");
        }
    }

    #[test]
    fn notes_come_first() {
        let mut state = GuiState::new(".".into(), None);
        state.run_now = true;
        state.start("noting", |_| {
            citrustool::notes::note("note: from the action");
            Ok(citrustool::ops::Outcome {
                text: "done".into(),
                notes: Vec::new(),
                failure: None,
                summary: None,
            })
        });
        let report = state.report.as_ref().unwrap();
        assert_eq!(report.notes, ["note: from the action"]);
        assert_eq!(report.lines, ["done"]);
        let harness = harness(state);
        harness.get_by_label("note: from the action");
    }

    #[test]
    fn worker_panic_is_an_error_report() {
        let mut state = GuiState::new(".".into(), None);
        state.start("boom", |_| panic!("kaputt"));
        for _ in 0..2000 {
            state.tick();
            if state.running().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        match &state.report.as_ref().unwrap().result {
            ResultLine::Failed(text) => assert!(text.contains("kaputt"), "{text}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn huge_report_scrolls_to_its_end() {
        let mut state = GuiState::new(".".into(), None);
        state.run_now = true;
        let text: String = (0..70_000).map(|i| format!("line {i}\n")).collect();
        state.start("huge", move |_| {
            Ok(citrustool::ops::Outcome {
                text,
                notes: Vec::new(),
                failure: None,
                summary: None,
            })
        });
        let mut harness = harness(state);
        assert!(harness.query_by_label("line 69999").is_none());
        harness.get_by_label("Bottom").click();
        // the jump scrolls with an animation over a few frames
        harness.run_steps(20);
        harness.get_by_label("line 69999");
        let started = std::time::Instant::now();
        harness.step();
        assert!(started.elapsed() < std::time::Duration::from_millis(100));
    }

    #[test]
    fn closing_cancels_the_running_action() {
        let mut state = GuiState::new(".".into(), None);
        state.start("waiting", |cancel: &Cancel| {
            while !cancel.is_cancelled() {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            Err(citrus_core::build::BuildError::Cancelled.into())
        });
        assert!(!state.can_close());
        state.request_close();
        for _ in 0..2000 {
            state.tick();
            if state.can_close() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(state.can_close());
    }

    #[test]
    fn unpack_card_extracts_the_sample() {
        let f = fixture();
        // tall enough for the card beside the other steps
        let mut harness = harness_sized(
            state_at(&f, "game.cia"),
            0.25,
            eframe::egui::vec2(1100.0, 900.0),
        );
        let default = f.dir.path().join("game v2.3.0").display().to_string();
        assert_eq!(
            harness.get_by_label("Output").value().as_deref(),
            Some(default.as_str())
        );
        button(&harness, "Unpack").click();
        harness.run();
        assert!(f.dir.path().join("game v2.3.0/citrus.toml").exists());
        assert!(
            harness
                .query_all_by_label_contains("extracted")
                .next()
                .is_some()
        );
        assert_eq!(
            harness.state().listing.selected().unwrap().name,
            "game v2.3.0/"
        );
        assert!(matches!(harness.state().form, Some(Form::Build(_))));
    }

    #[test]
    fn console_target_builds_identically() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "project/"));
        // a project opens on its path; Build opens the card in step 3
        harness.get_by_label("Build (B)").click_accesskit();
        harness.run();
        harness.get_by_label("For the console").click_accesskit();
        harness.run();
        button(&harness, "Build").click_accesskit();
        harness.run();
        assert!(
            harness
                .query_all_by_label_contains("identical to the source")
                .next()
                .is_some()
        );
        assert!(
            std::fs::read(f.dir.path().join("project-build.cia")).unwrap()
                == std::fs::read(f.dir.path().join("game.cia")).unwrap()
        );
    }

    #[test]
    fn emulator_target_builds_unencrypted_and_says_what_next() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "project/"));
        // a project opens on its path; Build opens the card in step 3
        harness.get_by_label("Build (B)").click_accesskit();
        harness.run();
        button(&harness, "Build").click_accesskit();
        harness.run();
        let built = std::fs::read(f.dir.path().join("project-build.cia")).unwrap();
        assert!(built != std::fs::read(f.dir.path().join("game.cia")).unwrap());
        // the project stays selected, and its card ends the loop: the file and what to do next
        assert_eq!(harness.state().listing.selected().unwrap().name, "project/");
        harness.get_by_label("Built project-build.cia");
        harness.get_by_label(Target::Emulator.next_step());
        harness.get_by_label("Show in folder");
        harness.get_by_label(&f.dir.path().join("project-build.cia").display().to_string());
    }

    /// The fixture's project with one RomFS file edited, so it can become a mod.
    fn edited(f: &Fixture) {
        std::fs::write(f.dir.path().join("project/0000/romfs/a.txt"), b"edited").unwrap();
    }

    #[test]
    fn mod_target_shows_destinations() {
        let f = fixture();
        edited(&f);
        let settings_dir = tempfile::tempdir().unwrap();
        let mut state = state_at(&f, "project/");
        state.settings_file = Some(settings_dir.path().join("settings.toml"));
        let mut harness = harness(state);
        harness.get_by_label("As a mod (M)").click_accesskit();
        harness.run();
        // the top bar also has a "Folder" label: the destinations are the buttons
        let button = egui::accesskit::Role::Button;
        for label in ["AzaharPlus", "Folder", "SD card", "3DS (FTP)"] {
            harness.get_by_role_and_label(button, label);
        }
        harness.get_by_label("1 file will be sent");
        // without AzaharPlus the form starts on Folder; choosing another one is remembered
        harness
            .get_by_role_and_label(button, "AzaharPlus")
            .click_accesskit();
        harness.run();
        let saved =
            citrustool::front::settings::Settings::load(&settings_dir.path().join("settings.toml"));
        assert_eq!(
            saved.mod_destination,
            Some(citrustool::front::settings::ModDestination::Azahar)
        );
    }

    #[test]
    fn mod_to_azahar_runs_and_says_what_next() {
        let f = fixture();
        edited(&f);
        let az = tempfile::tempdir().unwrap();
        let mut state = state_at(&f, "project/");
        state.settings.azahar_dir = Some(az.path().to_path_buf());
        let mut harness = harness(state);
        harness.get_by_label("As a mod (M)").click_accesskit();
        harness.run();
        harness.get_by_label("AzaharPlus").click_accesskit();
        harness.run();
        button(&harness, "Send mod").click_accesskit();
        harness.run();
        let file = az.path().join("load/mods/0004000000ABC000/romfs/a.txt");
        assert_eq!(std::fs::read(file).unwrap(), b"edited");
        harness.get_by_label("Start the game in AzaharPlus; the mod is loaded automatically.");
    }

    /// `state` with the entry `name` selected and its form in step.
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
    fn selection_sets_the_default_action() {
        use citrustool::front::actions::QuickAction;
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        state.sync_form();
        assert_eq!(state.action, Some(QuickAction::Unpack));
        // a project opens on its path with no card: step 2 holds its tools
        select(&mut state, "project/");
        assert_eq!(state.action, None);
        select(&mut state, "sub/");
        assert_eq!(state.action, None);
    }

    #[test]
    fn choosing_mod_and_back_to_build_restores_the_target() {
        use citrustool::front::actions::QuickAction;
        let f = fixture();
        let mut state = state_at(&f, "project/");
        state.sync_form();
        state.choose_action(QuickAction::Mod);
        assert!(matches!(&state.form, Some(Form::Build(r)) if r.target == Target::Mod));
        assert_eq!(state.action, Some(QuickAction::Mod));
        state.choose_action(QuickAction::Build);
        assert!(matches!(&state.form, Some(Form::Build(r)) if r.target == Target::Emulator));
    }

    #[test]
    fn info_action_runs_at_once() {
        use citrustool::front::actions::QuickAction;
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        state.sync_form();
        state.choose_action(QuickAction::Info);
        state.tick();
        assert!(state.report.is_some());
        assert_eq!(state.pane, crate::state::Pane::Report);
    }

    /// A CCI with data after its last partition, extracted into `card/` with a grown partition 7;
    /// returns where the tail starts and how long it is.
    fn grown_tail_project(f: &Fixture) -> (usize, u64) {
        use citrus_core::test_support::cci::{CciSpec, build_cci};
        let mut image = build_cci(&CciSpec::sample(
            &citrus_core::test_support::ncch::dummy_keys(),
        ));
        let start = image.len() - 0x10;
        image[start..].fill(0x5A);
        let cci = f.dir.path().join("card.3ds");
        std::fs::write(&cci, &image).unwrap();
        let project = f.dir.path().join("card");
        citrustool::ops::extract(
            &cci,
            &project,
            Some(&f.keys),
            false,
            &citrus_core::output::Cancel::default(),
        )
        .unwrap();
        let romfs = project.join("0007/romfs");
        let file = std::fs::read_dir(&romfs)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        std::fs::write(&file, vec![0u8; 0x8000]).unwrap();
        let used = citrus_core::reader::CciReader::open(&image[..])
            .unwrap()
            .header()
            .used_end() as usize;
        (used, (image.len() - used) as u64)
    }

    #[test]
    fn a_build_that_would_overwrite_the_tail_asks_and_builds_without_it() {
        let f = fixture();
        let (start, tail) = grown_tail_project(&f);
        let mut state = state_at(&f, "card/");
        state.sync_form();
        state.choose_action(citrustool::front::actions::QuickAction::Build);
        state.choose_target(Target::GameCard);
        state.run_form();
        state.tick();
        let ask = state.drop_tail_ask.clone().expect("a question");
        assert_eq!(ask.bytes, tail);
        let output = match &state.form {
            Some(Form::Build(r)) => r.output_in(f.dir.path()),
            _ => panic!("a build form"),
        };
        assert!(!output.exists());
        let mut h = harness(state);
        h.get_by_label_contains(&format!(
            "The data after the last partition ({tail} bytes) would be overwritten"
        ));
        h.get_by_label("Build without it").click_accesskit();
        h.run();
        h.state_mut().tick();
        h.run();
        assert!(h.state().drop_tail_ask.is_none());
        let built = std::fs::read(&output).unwrap();
        assert!(built.len() > start);
        assert!(
            matches!(&h.state().form, Some(Form::Build(r)) if !r.drop_cci_tail),
            "the yes counts for this build only"
        );
    }

    #[test]
    fn cancelling_the_tail_question_builds_nothing() {
        let f = fixture();
        grown_tail_project(&f);
        let mut state = state_at(&f, "card/");
        state.sync_form();
        state.choose_action(citrustool::front::actions::QuickAction::Build);
        state.choose_target(Target::GameCard);
        state.run_form();
        state.tick();
        assert!(state.drop_tail_ask.is_some());
        let mut h = harness(state);
        h.get_by_label("Cancel").click_accesskit();
        h.run();
        assert!(h.state().drop_tail_ask.is_none());
        let output = match &h.state().form {
            Some(Form::Build(r)) => r.output_in(f.dir.path()),
            _ => panic!("a build form"),
        };
        assert!(!output.exists());
    }

    #[test]
    fn confirm_belongs_to_its_project() {
        let f = fixture();
        edited(&f);
        let az = tempfile::tempdir().unwrap();
        let title = az.path().join("load/mods/0004000000ABC000");
        std::fs::create_dir_all(title.join("romfs")).unwrap();
        std::fs::write(title.join("romfs/x.bin"), b"theirs").unwrap();
        let mut state = state_at(&f, "project/");
        state.settings.azahar_dir = Some(az.path().to_path_buf());
        state.settings.mod_destination = Some(citrustool::front::settings::ModDestination::Azahar);
        state.sync_form();
        state.choose_action(citrustool::front::actions::QuickAction::Mod);
        state.run_primary();
        state.tick();
        let confirm = state.confirm.clone().expect("a question");
        assert_eq!(confirm.project, f.dir.path().join("project"));
        select(&mut state, "game.cia");
        state.confirm_replace();
        state.tick();
        assert!(title.join("romfs/x.bin").exists());
        assert!(state.confirm.is_none());
    }

    #[test]
    fn key_status_three_states() {
        use crate::state::KeyStatus;
        let f = fixture();
        let state = state_at(&f, "..");
        assert!(matches!(state.key_status(), KeyStatus::Ready(n) if n > 0));
        let dir = tempfile::tempdir().unwrap();
        let mut missing = GuiState::new(dir.path().into(), Some(dir.path().join("keys.txt")));
        missing.reread_keys();
        assert_eq!(missing.key_status(), KeyStatus::Missing);
        assert!(missing.first_start());
        std::fs::write(dir.path().join("keys.txt"), "garbage\n").unwrap();
        missing.reread_keys();
        assert_eq!(missing.key_status(), KeyStatus::Broken);
        assert!(!missing.first_start());
    }

    #[test]
    fn files_load_marks_the_edit() {
        use citrustool::front::files::FileState;
        let f = fixture();
        edited(&f);
        let mut state = state_at(&f, "project/");
        state.sync_form();
        state.choose_action(citrustool::front::actions::QuickAction::Files);
        state.tick();
        let view = state.files.as_ref().expect("files");
        assert_eq!(view.project, f.dir.path().join("project"));
        let romfs = view
            .tree
            .iter()
            .find(|n| n.name == "0000")
            .and_then(|n| n.children.iter().find(|n| n.name == "romfs"))
            .unwrap();
        let a = romfs.children.iter().find(|n| n.name == "a.txt").unwrap();
        assert_eq!(a.state, FileState::Changed);
    }

    /// The button labelled `label` (a card's title often repeats its button's label).
    fn button<'a>(harness: &'a Harness<'_, GuiState>, label: &'a str) -> egui_kittest::Node<'a> {
        harness.get_by_role_and_label(egui::accesskit::Role::Button, label)
    }

    /// The sidebar's quick-action buttons, by their accessible names.
    fn quick_labels(harness: &Harness<'_, GuiState>) -> Vec<String> {
        use egui_kittest::kittest::NodeT;
        harness
            .query_all_by_role(egui::accesskit::Role::Button)
            .filter_map(|node| node.accesskit_node().label())
            .filter(|label| label.ends_with(')') && label.contains(" ("))
            .collect()
    }

    #[test]
    fn quick_actions_per_selection() {
        use citrus_core::test_support::cia::{TicketSpec, build_ticket};
        let f = fixture();
        std::fs::write(f.dir.path().join("hello.elf"), sample_elf()).unwrap();
        std::fs::write(
            f.dir.path().join("code.lz"),
            citrus_core::test_support::BLZ_VECTOR,
        )
        .unwrap();
        let ticket = build_ticket(&TicketSpec {
            title_id: 0x0004_0000_0005_5E00,
            ticket_version: 0x10,
            common_key_index: 0,
            encrypted_title_key: [0x5A; 16],
            ticket_id: 0,
            device_id: 0,
            account_id: 0,
        });
        std::fs::write(f.dir.path().join("t.tik"), ticket).unwrap();
        for (name, expected) in [
            (
                "game.cia",
                &[
                    "Unpack (X)",
                    "Info (I)",
                    "Verify (V)",
                    "Send to 3DS (T)",
                    "Code for Ghidra (E)",
                ][..],
            ),
            (
                "project/",
                &[
                    "Build (B)",
                    "As a mod (M)",
                    "Files (F)",
                    "Text (W)",
                    "Textures (G)",
                    "Audio (A)",
                    "Models (D)",
                    "Archives (R)",
                    "Code for Ghidra (E)",
                    "Info (I)",
                ][..],
            ),
            ("hello.elf", &["New project (N)"][..]),
            ("code.lz", &["Decompress (X)"][..]),
            ("t.tik", &["Info (I)", "Verify (V)"][..]),
            ("sub/", &[][..]),
        ] {
            let harness = harness(state_at(&f, name));
            // each action is a button in its step, so the order follows the steps
            let mut found = quick_labels(&harness);
            found.sort();
            let mut expected = expected.to_vec();
            expected.sort();
            assert_eq!(found, expected, "{name}");
        }
    }

    #[test]
    fn choosing_an_action_switches_the_editor() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "project/"));
        // the target rows of step 3 stay; the card below them follows the action
        harness.get_by_label("As a mod (M)").click_accesskit();
        harness.run();
        harness.get_by_label("AzaharPlus");
        harness.get_by_label("For the console");
        harness.get_by_label("Build (B)").click_accesskit();
        harness.run();
        assert!(harness.query_by_label("AzaharPlus").is_none());
        // the build card's own primary button
        harness.get_by_role_and_label(egui::accesskit::Role::Button, "Build");
    }

    #[test]
    fn letters_choose_and_ctrl_enter_runs_the_primary_action() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.key_press(egui::Key::X);
        harness.run();
        assert!(
            !f.dir.path().join("game v2.3.0").exists(),
            "a letter only chooses"
        );
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
        harness.run();
        assert!(f.dir.path().join("game v2.3.0/citrus.toml").exists());
    }

    #[test]
    fn send_without_console_points_at_the_menu() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Send to 3DS (T)").click_accesskit();
        harness.run();
        harness.get_by_label_contains("Set the console address");
        harness
            .get_by_label("Open Console settings")
            .click_accesskit();
        harness.run();
        assert_eq!(harness.state().sheet, Some(Sheet::Console));
    }

    #[test]
    fn replace_question_is_inline_and_stays_with_its_project() {
        let f = fixture();
        edited(&f);
        let az = tempfile::tempdir().unwrap();
        let title = az.path().join("load/mods/0004000000ABC000");
        std::fs::create_dir_all(title.join("romfs")).unwrap();
        std::fs::write(title.join("romfs/x.bin"), b"theirs").unwrap();
        let mut state = state_at(&f, "project/");
        state.settings.azahar_dir = Some(az.path().to_path_buf());
        state.settings.mod_destination = Some(citrustool::front::settings::ModDestination::Azahar);
        let mut harness = harness(state);
        harness.get_by_label("As a mod (M)").click_accesskit();
        harness.run();
        harness.get_by_label("Send mod").click_accesskit();
        harness.run();
        harness.get_by_label_contains("did not write");
        harness.get_by_label("Replace");
        let state = harness.state_mut();
        let at = state
            .listing
            .entries
            .iter()
            .position(|e| e.name == "game.cia")
            .unwrap();
        state.listing.selected = at;
        harness.run();
        assert!(harness.query_by_label_contains("did not write").is_none());
        assert!(harness.query_by_label("Replace").is_none());
    }

    #[test]
    fn letters_type_into_fields() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Output").focus();
        harness.run();
        harness.key_press(egui::Key::B);
        harness.key_press(egui::Key::I);
        harness.run();
        assert_eq!(
            harness.state().action,
            Some(citrustool::front::actions::QuickAction::Unpack)
        );
        assert!(harness.state().report.is_none());
    }

    #[test]
    fn first_start_view_without_keys() {
        let f = fixture();
        let dir = tempfile::tempdir().unwrap();
        let mut state = state_at(&f, "game.cia");
        state.keys = Some(dir.path().join("keys.txt"));
        state.reread_keys();
        let harness = harness(state);
        harness.get_by_label("Set up your keys");
        harness.get_by_label("Use console dump…");
        harness.get_by_label("Unpack (X)");
    }

    /// The shared fixture with an unencrypted title, "plain.cxi".
    fn with_plain_title() -> Fixture {
        use citrus_core::test_support::dummy_keys;
        use citrus_core::test_support::ncch::{NcchSpec, build_ncch_spec};
        let f = fixture();
        let spec = NcchSpec {
            other_flags: 0x04,
            ..NcchSpec::sample_cxi_with_romfs(false)
        };
        let bytes = build_ncch_spec(&spec, &dummy_keys());
        std::fs::write(f.dir.path().join("plain.cxi"), bytes).unwrap();
        f
    }

    /// [`state_at`] before there is a key file.
    fn state_without_keys(f: &Fixture, name: &str) -> GuiState {
        let mut state = state_at(f, name);
        state.keys = Some(f.dir.path().join("none/keys.txt"));
        state.reread_keys();
        state
    }

    /// The window before there are keys, as PNGs into `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by
    /// hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_first_start() {
        let f = with_plain_title();
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        for (look, theme, seed, size) in looks() {
            for name in ["sub/", "plain.cxi", "app.cxi", "project/"] {
                let mut h = gpu_sized(state_without_keys(&f, name), theme, seed, size);
                let file = format!("first-start-{look}{}.png", name.replace(['/', '.'], ""));
                h.render().unwrap().save(dir.join(file)).unwrap();
            }
        }
    }

    #[test]
    fn a_decrypted_title_is_not_asked_for_keys() {
        let f = with_plain_title();
        let without_keys = |name: &str| harness(state_without_keys(&f, name));
        let not_encrypted = "It is not encrypted: no keys needed.";
        let mut h = without_keys("plain.cxi");
        assert!(h.query_by_label("Set up your keys").is_none());
        assert!(h.query_by_label("Use console dump…").is_none());
        h.get_by_label(not_encrypted);
        // the app gives a job no key file where there is none
        h.state_mut().keys = None;
        let Some(crate::state::Form::Unpack(request)) = &h.state().form else {
            panic!("no form to unpack it");
        };
        let project = std::path::PathBuf::from(&request.output);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
        h.run();
        h.state_mut().tick();
        assert!(
            project.join("citrus.toml").is_file(),
            "{:?}",
            h.state().status
        );
        // an encrypted one still is, and so is its project
        let h = without_keys("app.cxi");
        h.get_by_label("Set up your keys");
        h.get_by_label("This title is encrypted.");
        assert!(h.query_by_label(not_encrypted).is_none());
        let h = without_keys("project/");
        h.get_by_label("Set up your keys");
        h.get_by_label_contains("for the emulator it needs none");
        // before anything is chosen it says for whom that is
        let h = without_keys("sub/");
        h.get_by_label("Set up your keys");
        h.get_by_label_contains("A decrypted one opens without them");
        // with keys nothing is said at all
        let h = harness(state_at(&f, "plain.cxi"));
        assert!(h.query_by_label(not_encrypted).is_none());
    }

    #[test]
    fn files_view_lists_the_edit() {
        let f = fixture();
        edited(&f);
        let mut harness = harness(state_at(&f, "project/"));
        harness.get_by_label("Files (F)").click();
        harness.run();
        harness.get_by_label("a.txt");
        harness.get_by_label("changed");
        // the header and the status line both say it
        assert!(
            harness
                .query_all_by_label_contains("1 file changed since unpacking")
                .next()
                .is_some()
        );
        harness.get_by_label("a.txt").click();
        harness.run();
        // a text file of its own opens in CitrusTool-Text
        assert!(harness.query_by_label_contains("Plain text, UTF").is_some());
    }

    #[test]
    fn show_only_changes_filters() {
        let f = fixture();
        edited(&f);
        let mut harness = harness(state_at(&f, "project/"));
        harness.get_by_label("Files (F)").click();
        harness.run();
        harness.get_by_label("Z.bin");
        harness.get_by_label("Only changes").click();
        harness.run();
        assert!(harness.query_by_label("Z.bin").is_none());
        harness.get_by_label("a.txt");
    }

    #[test]
    fn files_result_for_another_project_is_not_shown() {
        let f = fixture();
        edited(&f);
        citrustool::ops::extract(
            &f.dir.path().join("game.cia"),
            &f.dir.path().join("second"),
            Some(&f.keys),
            false,
            &Cancel::default(),
        )
        .unwrap();
        let mut state = state_at(&f, "project/");
        state.sync_form();
        state.choose_action(citrustool::front::actions::QuickAction::Files);
        state.tick();
        assert!(state.files.is_some());
        select(&mut state, "second/");
        state.choose_action(citrustool::front::actions::QuickAction::Files);
        let harness = harness(state);
        // the second project is unchanged: its folders stay closed and nothing is marked
        assert!(harness.query_by_label("changed").is_none());
        harness.get_by_label("0000");
        assert_eq!(
            harness.state().files.as_ref().unwrap().project,
            f.dir.path().join("second")
        );
    }

    /// `state` on the project with a foreign mod in AzaharPlus, after Send mod asked to replace it.
    fn asked_to_replace(f: &Fixture, az: &std::path::Path) -> GuiState {
        edited(f);
        let title = az.join("load/mods/0004000000ABC000");
        std::fs::create_dir_all(title.join("romfs")).unwrap();
        std::fs::write(title.join("romfs/x.bin"), b"theirs").unwrap();
        let mut state = state_at(f, "project/");
        state.settings.azahar_dir = Some(az.to_path_buf());
        state.settings.mod_destination = Some(citrustool::front::settings::ModDestination::Azahar);
        state.sync_form();
        state.choose_action(citrustool::front::actions::QuickAction::Mod);
        state.run_primary();
        state.tick();
        assert!(state.confirm.is_some(), "a question");
        state
    }

    #[test]
    fn a_replace_answer_never_applies_to_another_destination() {
        let f = fixture();
        let az = tempfile::tempdir().unwrap();
        let mut state = asked_to_replace(&f, az.path());
        // another folder that also holds a mod CitrusTool did not write
        let other = f.dir.path().join("mods");
        let foreign = other.join("luma/titles/0004000000ABC000/romfs");
        std::fs::create_dir_all(&foreign).unwrap();
        std::fs::write(foreign.join("y.bin"), b"theirs").unwrap();
        state.choose_destination(citrustool::front::settings::ModDestination::Folder);
        if let Some(Form::Build(request)) = &mut state.form {
            request.output = other.display().to_string();
            request.edited = true;
        }
        assert!(
            state.confirm.is_none(),
            "a new destination drops the question"
        );
        state.confirm_replace();
        state.tick();
        assert!(foreign.join("y.bin").exists());
    }

    #[test]
    fn another_selection_drops_the_question_and_keys_work() {
        let f = fixture();
        let az = tempfile::tempdir().unwrap();
        let state = asked_to_replace(&f, az.path());
        let mut harness = harness(state);
        let state = harness.state_mut();
        let at = state
            .listing
            .entries
            .iter()
            .position(|e| e.name == "game.cia")
            .unwrap();
        state.listing.selected = at;
        harness.run();
        assert!(harness.state().confirm.is_none());
        harness.key_press(egui::Key::ArrowUp);
        harness.run();
        assert_eq!(harness.state().listing.selected, at - 1);
    }

    #[test]
    fn a_failed_files_read_waits_for_refresh() {
        let f = fixture();
        let mut state = state_at(&f, "project/");
        state.sync_form();
        // the project's blobs are gone: reading its files fails
        std::fs::remove_dir_all(f.dir.path().join("project/.citrus")).unwrap();
        state.choose_action(citrustool::front::actions::QuickAction::Files);
        state.tick();
        let mut harness = harness(state);
        harness.run();
        harness.get_by_label_contains("Refresh to read again");
        assert!(
            harness
                .query_by_label_contains("Reading the project's files")
                .is_none()
        );
    }

    #[test]
    fn enter_on_a_focused_button_does_not_open_the_folder() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "project/"));
        harness.get_by_label("Files (F)").focus();
        harness.run();
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert_eq!(harness.state().listing.dir, f.dir.path());
        assert_eq!(
            harness.state().action,
            Some(citrustool::front::actions::QuickAction::Files)
        );
    }

    #[test]
    fn ctrl_enter_right_after_a_switch_acts_on_the_new_selection() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "project/"));
        let state = harness.state_mut();
        let at = state
            .listing
            .entries
            .iter()
            .position(|e| e.name == "game.cia")
            .unwrap();
        state.listing.selected = at;
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
        harness.run();
        assert!(!f.dir.path().join("project-build.cia").exists());
        assert!(f.dir.path().join("game v2.3.0/citrus.toml").exists());
    }

    #[test]
    fn a_card_job_ending_for_another_item_leaves_the_view_alone() {
        let f = fixture();
        // the build fails: its output exists and Replace is off
        std::fs::write(f.dir.path().join("project-build.cia"), b"old").unwrap();
        let mut state = state_at(&f, "project/");
        state.run_now = false;
        state.sync_form();
        state.choose_action(citrustool::front::actions::QuickAction::Build);
        state.run_primary();
        assert!(state.running().is_some());
        select(&mut state, "game.cia");
        for _ in 0..2000 {
            state.tick();
            if state.running().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(matches!(state.status, Some(Status::Error(_))));
        assert_eq!(
            state.pane,
            crate::state::Pane::Job,
            "game.cia keeps its editor"
        );
        assert_eq!(
            state.report.as_ref().and_then(|r| r.subject.clone()),
            Some(f.dir.path().join("project"))
        );
    }

    #[test]
    fn refresh_keeps_the_view_and_projects_keep_their_own() {
        let f = fixture();
        edited(&f);
        citrustool::ops::extract(
            &f.dir.path().join("game.cia"),
            &f.dir.path().join("second"),
            Some(&f.keys),
            false,
            &Cancel::default(),
        )
        .unwrap();
        let mut state = state_at(&f, "project/");
        state.sync_form();
        state.choose_action(citrustool::front::actions::QuickAction::Files);
        state.tick();
        state.files.as_mut().unwrap().only_changes = true;
        state.refresh_files();
        state.tick();
        assert!(
            state.files.as_ref().unwrap().only_changes,
            "Refresh keeps the filter"
        );
        select(&mut state, "second/");
        state.choose_action(citrustool::front::actions::QuickAction::Files);
        state.tick();
        select(&mut state, "project/");
        state.choose_action(citrustool::front::actions::QuickAction::Files);
        state.tick();
        let view = state.files.as_ref().unwrap();
        assert_eq!(view.project, f.dir.path().join("project"));
        assert!(view.only_changes, "the project's own view came back");
    }

    fn search_focused(h: &Harness<'_, GuiState>) -> bool {
        h.get_by_label("Search").is_focused()
    }

    /// Focuses the search and types `text` into it.
    fn search_for(h: &mut Harness<'static, GuiState>, text: &str) {
        h.get_by_label("Search").focus();
        h.run();
        h.get_by_label("Search").type_text(text);
        h.run();
    }

    #[test]
    fn search_finds_titles_and_actions() {
        let f = fixture();
        let state = state_at(&f, "game.cia");
        let name_at = |s: &GuiState, hit: &Hit| match hit {
            Hit::Entry(i) => s.listing.entries[*i].name.clone(),
            Hit::Action(a) => a.label().to_string(),
            Hit::File(path) => path.clone(),
        };
        for query in ["GAME.cia", "game.cia"] {
            let hits = crate::state::search_hits(&state, query);
            assert!(
                hits.iter().any(|h| name_at(&state, h) == "game.cia"),
                "{query}"
            );
        }
        let hits = crate::state::search_hits(&state, "unpa");
        assert!(hits.contains(&Hit::Action(
            citrustool::front::actions::QuickAction::Unpack
        )));
        let all = crate::state::search_hits(&state, "e");
        assert!(all.len() <= crate::state::MAX_HITS);
        let first_action = all.iter().position(|h| matches!(h, Hit::Action(_)));
        let last_entry = all.iter().rposition(|h| matches!(h, Hit::Entry(_)));
        if let (Some(a), Some(e)) = (first_action, last_entry) {
            assert!(e < a, "titles come first");
        }
        assert!(crate::state::search_hits(&state, "").is_empty());
    }

    #[test]
    fn ctrl_k_focuses_the_search() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        assert!(!search_focused(&harness));
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
        harness.run();
        assert!(search_focused(&harness));
    }

    #[test]
    fn enter_on_a_title_selects_it() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        search_for(&mut harness, "keys/");
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert_eq!(harness.state().listing.selected().unwrap().name, "keys/");
        assert!(harness.state().search.text.is_empty());
    }

    #[test]
    fn enter_on_an_action_chooses_it_without_running() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.state_mut().action = None;
        search_for(&mut harness, "unpack");
        let hits = crate::state::search_hits(harness.state(), "unpack");
        assert_eq!(
            hits.last(),
            Some(&Hit::Action(
                citrustool::front::actions::QuickAction::Unpack
            ))
        );
        for _ in 1..hits.len() {
            harness.key_press(egui::Key::ArrowDown);
        }
        harness.run();
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert_eq!(
            harness.state().action,
            Some(citrustool::front::actions::QuickAction::Unpack)
        );
        assert!(!harness.state().is_busy());
    }

    #[test]
    fn ctrl_k_leaves_the_path_text_alone_and_moves_focus() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Folder path").focus();
        harness.run();
        // egui binds Ctrl K to "delete to the end of the paragraph": put the caret at the start
        harness.key_press(egui::Key::Home);
        harness.run();
        let before = harness.state().path_input.clone();
        assert!(!before.is_empty());
        // as on Linux and Windows: Ctrl is both ctrl and command
        let ctrl = egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        harness.key_press_modifiers(ctrl, egui::Key::K);
        // read before the next frame: once the path field loses focus it resets its text anyway
        assert_eq!(harness.state().path_input, before);
        harness.run();
        assert!(search_focused(&harness));
    }

    #[test]
    fn ctrl_k_in_the_search_keeps_its_text() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        search_for(&mut harness, "abc");
        // egui binds Ctrl K to "delete to the end of the paragraph": caret at the start
        harness.key_press(egui::Key::Home);
        harness.run();
        let ctrl = egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        harness.key_press_modifiers(ctrl, egui::Key::K);
        harness.run();
        assert_eq!(harness.state().search.text, "abc");
        assert!(search_focused(&harness));
    }

    #[test]
    fn a_click_on_a_title_hit_selects_it() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        search_for(&mut harness, "keys/");
        harness.get_by_label("Search result: keys/").click();
        harness.run();
        assert_eq!(harness.state().listing.selected().unwrap().name, "keys/");
    }

    #[test]
    fn the_cursor_stays_inside_a_shrinking_hit_list() {
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        let before = crate::state::search_hits(&state, "i");
        assert!(before.len() > 1);
        state.search.text = "i".into();
        state.search.open = true;
        state.search.cursor = before.len() - 1;
        let notes = state
            .listing
            .entries
            .iter()
            .position(|e| e.name == "notes.txt")
            .unwrap();
        let mut harness = harness(state);
        // another selection offers other quick actions: the list shrinks, the text stays
        harness.state_mut().select_entry(notes);
        harness.run();
        let after = crate::state::search_hits(harness.state(), "i");
        assert!(after.len() < before.len());
        assert!(harness.state().search.cursor < after.len().max(1));
    }

    #[test]
    fn escape_closes_an_open_search_without_focus() {
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        state.search.text = "game".into();
        state.search.open = true;
        let mut harness = harness(state);
        assert!(!search_focused(&harness));
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert!(!harness.state().search.open);
    }

    #[test]
    fn another_widget_taking_focus_closes_the_search() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        search_for(&mut harness, "game");
        assert!(harness.state().search.open);
        harness.get_by_label("Folder path").focus();
        harness.run();
        assert!(!harness.state().search.open);
    }

    #[test]
    fn tab_closes_the_search() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        search_for(&mut harness, "game");
        harness.key_press(egui::Key::Tab);
        // the very frame of the press: the popup is closed and the focus has moved on
        harness.step();
        assert!(!harness.state().search.open);
        harness.run();
        // the next widget in the tab order holds the focus: the key status
        assert!(harness.get_by_label_contains("Keys ready").is_focused());
    }

    #[test]
    fn escape_closing_the_search_leaves_the_pane_alone() {
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        state.sync_form();
        state.choose_action(citrustool::front::actions::QuickAction::Info);
        state.tick();
        assert_eq!(state.pane, crate::state::Pane::Report);
        state.search.text = "game".into();
        state.search.open = true;
        let mut harness = harness(state);
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert!(!harness.state().search.open);
        assert_eq!(harness.state().pane, crate::state::Pane::Report);
    }

    #[test]
    fn ctrl_k_is_spent_while_a_sheet_is_open() {
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        state.sheet = Some(Sheet::Console);
        state.settings.console = Some("10.0.0.5".into());
        let mut harness = harness(state);
        harness.get_by_label("Address").focus();
        harness.run();
        harness.key_press(egui::Key::Home);
        harness.run();
        let ctrl = egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        harness.key_press_modifiers(ctrl, egui::Key::K);
        harness.run();
        assert_eq!(
            harness.state().settings.console.as_deref(),
            Some("10.0.0.5")
        );
        assert!(!search_focused(&harness));
    }

    #[test]
    fn escape_closes_the_search() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        search_for(&mut harness, "game");
        assert!(harness.state().search.open);
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert!(!harness.state().search.open);
        assert!(harness.state().search.text.is_empty());
        assert!(!search_focused(&harness));
    }

    #[test]
    fn letter_keys_do_nothing_while_searching() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.state_mut().action = None;
        search_for(&mut harness, "b");
        assert_eq!(harness.state().search.text, "b");
        assert_eq!(harness.state().action, None);
    }

    #[test]
    fn tab_goes_from_the_path_to_open_folder() {
        use egui_kittest::kittest::NodeT;
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Folder path").focus();
        harness.run();
        harness.key_press(egui::Key::Tab);
        harness.run();
        let focused = harness
            .query_all_by_role(egui::accesskit::Role::Button)
            .find(|node| node.is_focused())
            .and_then(|node| node.accesskit_node().label());
        assert_eq!(focused.as_deref(), Some("Open folder"));
    }

    #[test]
    fn every_quick_action_has_an_icon() {
        use citrustool::front::actions::QuickAction::*;
        let mut seen = Vec::new();
        for action in [
            Unpack, Info, Verify, Send, Elf, Build, Mod, Files, New, Decompress, Text, Textures,
            Audio, Models, Archives,
        ] {
            seen.push(sidebar::icon(action));
        }
        // each its own symbol (`icons` checks that every symbol has a glyph)
        let count = seen.len();
        seen.sort_by_key(|i| i.name());
        seen.dedup();
        assert_eq!(seen.len(), count);
    }

    #[test]
    fn shortcuts_and_about_are_complete() {
        assert!(menu::SHORTCUTS.iter().any(|(keys, _)| *keys == "K"));
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        state.sheet = Some(Sheet::About);
        let harness = harness(state);
        harness.get_by_label("Licence: MIT or Apache-2.0, at your choice");
        let harness = super::tests::harness(state_at(&f, "game.cia"));
        harness.get_by_label_contains("K key details");
    }

    #[test]
    fn letters_with_ctrl_do_nothing() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::V);
        harness.run();
        assert!(harness.state().report.is_none());
        assert_eq!(
            harness.state().action,
            Some(citrustool::front::actions::QuickAction::Unpack)
        );
    }

    #[test]
    fn a_built_cia_offers_send_in_its_step() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "project/"));
        // a project opens on its path; Build opens the card in step 3
        harness.get_by_label("Build (B)").click_accesskit();
        harness.run();
        assert!(harness.query_by_label("Send to 3DS (T)").is_none());
        button(&harness, "Build").click_accesskit();
        harness.run();
        harness.get_by_label("Send to 3DS (T)").click_accesskit();
        harness.run();
        assert_eq!(
            harness.state().action,
            Some(citrustool::front::actions::QuickAction::Send)
        );
    }

    #[test]
    fn a_send_keeps_the_build_result() {
        let f = fixture();
        let console = citrustool::deliver::testing::FakeFtpd::start();
        let (host, port) = console.addr.rsplit_once(':').unwrap();
        let mut state = state_at(&f, "project/");
        state.settings.console = Some(host.to_string());
        state.settings.ftp_port = port.parse().unwrap();
        state.sync_form();
        state.choose_action(citrustool::front::actions::QuickAction::Build);
        state.run_primary();
        state.tick();
        assert!(state.built.is_some());
        state.send(citrustool::front::guide::SendChoice::FtpToSd);
        state.tick();
        assert!(console.root.path().join("cias/project-build.cia").is_file());
        assert!(state.built.is_some(), "the result card stays after sending");
    }

    #[test]
    fn build_targets_are_read_once_per_selection() {
        let f = fixture();
        let mut state = state_at(&f, "project/");
        state.sync_form();
        assert_eq!(
            state.targets,
            [
                Target::Emulator,
                Target::Console,
                Target::GameCard,
                Target::Mod
            ]
        );
    }

    #[test]
    fn ftp_port_zero_is_not_saved() {
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        state.sheet = Some(Sheet::Console);
        let mut harness = harness(state);
        harness.get_by_label("FTP port").focus();
        harness.run();
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        harness.get_by_label("FTP port").type_text("0");
        harness.run();
        assert_eq!(harness.state().settings.ftp_port, 5000);
    }

    #[test]
    fn key_export_never_overwrites_the_key_file_it_reads() {
        let f = fixture();
        let before = std::fs::read(&f.keys).unwrap();
        let mut state = state_at(&f, "..");
        state.export_keys(f.keys.clone(), citrustool::keys_cmd::ExportFormat::Legacy);
        assert!(matches!(state.setup_result, Some(Status::Error(_))));
        assert_eq!(std::fs::read(&f.keys).unwrap(), before);
    }

    #[test]
    fn a_missing_icon_fails_with_the_cli_message() {
        let f = fixture();
        std::fs::write(f.dir.path().join("hello.elf"), sample_elf()).unwrap();
        let mut state = state_at(&f, "hello.elf");
        state.sync_form();
        if let Some(Form::New(request)) = &mut state.form {
            request.icon = "missing.smdh".into();
        }
        state.run_primary();
        state.tick();
        assert!(!f.dir.path().join("hello").exists());
        let text = state.report.as_ref().unwrap().text();
        assert!(text.contains("cannot read the icon"), "{text}");
    }

    #[test]
    fn foreign_mod_asks_before_replacing() {
        let f = fixture();
        edited(&f);
        let az = tempfile::tempdir().unwrap();
        let title = az.path().join("load/mods/0004000000ABC000");
        std::fs::create_dir_all(title.join("romfs")).unwrap();
        std::fs::write(title.join("romfs/x.bin"), b"theirs").unwrap();
        let mut state = state_at(&f, "project/");
        state.settings.azahar_dir = Some(az.path().to_path_buf());
        state.settings.mod_destination = Some(citrustool::front::settings::ModDestination::Azahar);
        let mut harness = harness(state);
        harness.get_by_label("As a mod (M)").click_accesskit();
        harness.run();
        button(&harness, "Send mod").click_accesskit();
        harness.run();
        harness.get_by_label_contains("did not write");
        assert!(title.join("romfs/x.bin").exists());
        harness.get_by_label("Replace").click_accesskit();
        harness.run();
        assert!(!title.join("romfs/x.bin").exists());
        assert!(title.join("romfs/a.txt").exists());
    }

    #[test]
    fn a_mod_goes_again_once_every_change_is_undone() {
        let f = fixture();
        let file = f.dir.path().join("project/0000/romfs/a.txt");
        let unpacked = std::fs::read(&file).unwrap();
        edited(&f);
        let az = tempfile::tempdir().unwrap();
        let title = az.path().join("load/mods/0004000000ABC000");
        let mod_card = || {
            let mut state = state_at(&f, "project/");
            state.settings.azahar_dir = Some(az.path().to_path_buf());
            state.settings.mod_destination =
                Some(citrustool::front::settings::ModDestination::Azahar);
            let mut h = harness(state);
            h.get_by_label("As a mod (M)").click_accesskit();
            h.run();
            h
        };
        let mut h = mod_card();
        h.get_by_label("1 file will be sent");
        button(&h, "Send mod").click_accesskit();
        h.run();
        assert!(title.join("romfs/a.txt").exists());
        std::fs::write(&file, unpacked).unwrap();
        let mut h = mod_card();
        h.get_by_label_contains("No changes: a mod of this project");
        assert!(h.query_by_label("Send mod").is_none());
        button(&h, "Remove the mod").click_accesskit();
        h.run();
        h.state_mut().tick();
        assert!(!title.exists(), "{:?}", h.state().status);
        // a folder is not taken back: there is nothing to send to one
        h.get_by_label("Folder").click();
        h.run();
        h.get_by_label("Nothing to send: no changes.");
        let send = button(&h, "Send mod");
        assert!(egui_kittest::kittest::NodeT::accesskit_node(&send).is_disabled());
    }

    #[test]
    fn a_ticked_replace_still_asks_before_replacing_a_foreign_mod() {
        let f = fixture();
        edited(&f);
        let az = tempfile::tempdir().unwrap();
        let title = az.path().join("load/mods/0004000000ABC000");
        std::fs::create_dir_all(title.join("romfs")).unwrap();
        std::fs::write(title.join("romfs/x.bin"), b"theirs").unwrap();
        let mut state = state_at(&f, "project/");
        state.settings.azahar_dir = Some(az.path().to_path_buf());
        state.settings.mod_destination = Some(citrustool::front::settings::ModDestination::Azahar);
        let mut harness = harness(state);
        harness.get_by_label("As a mod (M)").click_accesskit();
        harness.run();
        if let Some(Form::Build(request)) = &mut harness.state_mut().form {
            request.replace = true;
        }
        button(&harness, "Send mod").click_accesskit();
        harness.run();
        assert!(title.join("romfs/x.bin").exists());
        harness.get_by_label_contains("did not write");
    }

    #[test]
    fn a_drop_while_asking_does_not_change_what_replace_runs() {
        let f = fixture();
        edited(&f);
        let az = tempfile::tempdir().unwrap();
        let title = az.path().join("load/mods/0004000000ABC000");
        std::fs::create_dir_all(title.join("romfs")).unwrap();
        std::fs::write(title.join("romfs/x.bin"), b"theirs").unwrap();
        let mut state = state_at(&f, "project/");
        state.settings.azahar_dir = Some(az.path().to_path_buf());
        state.settings.mod_destination = Some(citrustool::front::settings::ModDestination::Azahar);
        let mut harness = harness(state);
        harness.get_by_label("As a mod (M)").click_accesskit();
        harness.run();
        button(&harness, "Send mod").click_accesskit();
        harness.run();
        harness.get_by_label_contains("did not write");
        let game = f.dir.path().join("game.cia");
        harness.state_mut().drop_path(&game);
        harness.run();
        harness.get_by_label("Replace").click_accesskit();
        harness.run();
        assert!(title.join("romfs/a.txt").exists());
        assert!(!f.dir.path().join("project-build.cia").exists());
    }

    #[test]
    fn send_is_disabled_without_console() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "project/"));
        // a project opens on its path; Build opens the card in step 3
        harness.get_by_label("Build (B)").click_accesskit();
        harness.run();
        button(&harness, "Build").click_accesskit();
        harness.run();
        button(&harness, "Send to 3DS");
        harness.get_by_label_contains("Set the console address in the CitrusTool menu");
    }

    #[test]
    fn send_over_ftp_from_the_result() {
        let f = fixture();
        let console = citrustool::deliver::testing::FakeFtpd::start();
        let (host, port) = console.addr.rsplit_once(':').unwrap();
        let mut state = state_at(&f, "project/");
        state.settings.console = Some(host.to_string());
        state.settings.ftp_port = port.parse().unwrap();
        let mut harness = harness(state);
        // the glass frames take room; the Send card has to fit without scrolling
        harness.set_size(eframe::egui::vec2(1100.0, 900.0));
        harness.run();
        harness.get_by_label("Build (B)").click_accesskit();
        harness.run();
        button(&harness, "Build").click_accesskit();
        harness.run();
        button(&harness, "Send to 3DS").click_accesskit();
        harness.run();
        harness.get_by_label("Copy to SD card (FTP)");
        button(&harness, "Send").click_accesskit();
        harness.run();
        harness.get_by_label_contains("sent project-build.cia to");
        assert!(console.root.path().join("cias/project-build.cia").is_file());
    }

    #[test]
    fn a_cia_in_the_list_can_be_sent_too() {
        let f = fixture();
        let harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Send to 3DS (T)");
    }

    #[test]
    fn export_code_for_ghidra() {
        use citrus_core::test_support::cia::{CiaSpec, build_cia};
        use citrus_core::test_support::ncch::{NcchSpec, build_ncch_spec, dummy_keys};
        let f = fixture();
        // a title whose code fills its ExHeader code set: 0x10 text, 2 rodata and 1 data pages
        let keys = dummy_keys();
        let mut cxi = NcchSpec::sample_cxi_with_romfs(false);
        cxi.exefs_files[0].1 = (0..0x13000u32).map(|i| (i * 7) as u8).collect();
        let mut spec = CiaSpec::sample_with_romfs(&keys, false);
        spec.contents[0].data = build_ncch_spec(&cxi, &keys);
        let cia = f.dir.path().join("full.cia");
        std::fs::write(&cia, build_cia(&spec, &keys)).unwrap();
        citrustool::ops::extract(
            &cia,
            &f.dir.path().join("code"),
            Some(&f.keys),
            false,
            &citrus_core::output::Cancel::default(),
        )
        .unwrap();
        let mut harness = harness(state_at(&f, "code/"));
        harness
            .get_by_label("Code for Ghidra (E)")
            .click_accesskit();
        harness.run();
        button(&harness, "Export").click_accesskit();
        harness.run();
        assert!(f.dir.path().join("code.elf").is_file());
        harness.get_by_label_contains("Import it in Ghidra");
    }

    #[test]
    fn setup_shows_console_and_emulator() {
        let f = fixture();
        let settings_dir = tempfile::tempdir().unwrap();
        let mut state = state_at(&f, "..");
        state.settings_file = Some(settings_dir.path().join("settings.toml"));
        state.sheet = Some(Sheet::Emulator);
        let harness = harness(state);
        harness.get_by_label("Choose folder…");
        let mut state = state_at(&f, "..");
        state.settings_file = Some(settings_dir.path().join("settings.toml"));
        state.sheet = Some(Sheet::Console);
        let mut harness = super::tests::harness(state);
        harness.get_by_label("Console");
        harness.get_by_label("Test connection");
        let state = harness.state_mut();
        state.settings.console = Some("192.168.1.30".into());
        state.save_settings();
        let saved =
            citrustool::front::settings::Settings::load(&settings_dir.path().join("settings.toml"));
        assert_eq!(saved.console.as_deref(), Some("192.168.1.30"));
    }

    use citrustool::front::testing::{full_code_cia, sample_elf};

    #[test]
    fn elf_shows_the_new_project_card() {
        let f = fixture();
        std::fs::write(f.dir.path().join("hello.elf"), sample_elf()).unwrap();
        let mut harness = harness(state_at(&f, "hello.elf"));
        // every field is as high as the button beside the paths
        let name = harness.get_by_role_and_label(egui::accesskit::Role::TextInput, "Name");
        assert_eq!(name.rect().height(), crate::look::SIZE.button);
        for label in [
            "Output",
            "Name",
            "Icon",
            "Banner",
            "RomFS folder",
            "Create project",
        ] {
            harness.get_by_label(label);
        }
        harness.get_by_label("Advanced").click_accesskit();
        harness.run();
        for label in ["Title ID", "Product code", "Stack size", "Logo"] {
            harness.get_by_label(label);
        }
    }

    #[test]
    fn create_project_makes_and_selects_it() {
        let f = fixture();
        std::fs::write(f.dir.path().join("hello.elf"), sample_elf()).unwrap();
        let mut harness = harness(state_at(&f, "hello.elf"));
        harness.get_by_label("Create project").click_accesskit();
        harness.run();
        assert!(f.dir.path().join("hello/citrus.toml").is_file());
        assert_eq!(harness.state().listing.selected().unwrap().name, "hello/");
        harness.get_by_label("Created hello");
        harness.get_by_label(citrustool::front::guide::new_next_step());
    }

    #[test]
    fn a_bad_elf_says_why_and_writes_nothing() {
        let f = fixture();
        let mut header = vec![0u8; 52];
        header[..4].copy_from_slice(b"\x7fELF");
        header[4] = 1;
        header[5] = 1;
        header[0x12] = 40;
        std::fs::write(f.dir.path().join("bad.elf"), header).unwrap();
        let mut harness = harness(state_at(&f, "bad.elf"));
        harness.get_by_label("Create project").click_accesskit();
        harness.run();
        assert!(!f.dir.path().join("bad").exists());
        assert!(matches!(harness.state().status, Some(Status::Error(_))));
    }

    #[test]
    fn compressed_code_decompresses() {
        let f = fixture();
        std::fs::write(
            f.dir.path().join("code.lz"),
            citrus_core::test_support::BLZ_VECTOR,
        )
        .unwrap();
        let mut harness = harness(state_at(&f, "code.lz"));
        harness.get_by_label("Decompress").click_accesskit();
        harness.run();
        assert!(f.dir.path().join("code-decompressed.bin").is_file());
        // the result block and the status bar both say it
        assert!(
            harness
                .query_all_by_label_contains("decompressed ")
                .next()
                .is_some()
        );
    }

    #[test]
    fn a_cia_exports_code_for_ghidra() {
        let f = fixture();
        full_code_cia(f.dir.path(), "full.cia");
        let mut harness = harness(state_at(&f, "full.cia"));
        harness
            .get_by_label("Code for Ghidra (E)")
            .click_accesskit();
        harness.run();
        button(&harness, "Export").click_accesskit();
        harness.run();
        assert!(f.dir.path().join("full.elf").is_file());
        harness.get_by_label_contains("Import it in Ghidra");
    }

    #[test]
    fn inspect_only_files_have_no_unpack() {
        use citrus_core::test_support::cia::{TicketSpec, build_ticket};
        let f = fixture();
        let ticket = build_ticket(&TicketSpec {
            title_id: 0x0004_0000_0005_5E00,
            ticket_version: 0x10,
            common_key_index: 0,
            encrypted_title_key: [0x5A; 16],
            ticket_id: 0,
            device_id: 0,
            account_id: 0,
        });
        std::fs::write(f.dir.path().join("t.tik"), ticket).unwrap();
        let harness = harness(state_at(&f, "t.tik"));
        harness.get_by_label(citrustool::front::guide::INSPECT_ONLY);
        assert!(harness.query_by_label("Unpack").is_none());
        harness.get_by_label("Info");
    }

    #[test]
    fn jobs_pass_only_a_key_file_the_user_gave() {
        // the app's default key file may not exist; like the CLI, a job then reads it only if it
        // is there, and unencrypted titles work without it
        let mut state = GuiState::new(std::env::temp_dir(), None);
        state.default_keys = true;
        assert!(
            state.key_file().is_some(),
            "Setup still shows the default key file"
        );
        assert_eq!(state.job_key_file(), None);
        let given = std::path::PathBuf::from("/given/keys.txt");
        let state = GuiState::new(std::env::temp_dir(), Some(given.clone()));
        assert_eq!(state.job_key_file(), Some(given));
    }

    #[test]
    fn a_new_card_shows_only_its_own_result() {
        let f = fixture();
        std::fs::write(f.dir.path().join("a.elf"), sample_elf()).unwrap();
        std::fs::write(f.dir.path().join("b.elf"), sample_elf()).unwrap();
        let mut harness = harness(state_at(&f, "a.elf"));
        harness.get_by_label("Create project").click_accesskit();
        harness.run();
        harness.get_by_label("Created a");
        let state = harness.state_mut();
        state.listing.selected = state
            .listing
            .entries
            .iter()
            .position(|e| e.name == "b.elf")
            .unwrap();
        harness.run();
        assert!(harness.query_by_label("Created a").is_none());
    }

    #[test]
    fn setup_exports_the_key_file() {
        let f = fixture();
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("keys.txt");
        let mut state = state_at(&f, "..");
        state.export_keys(file.clone(), citrustool::keys_cmd::ExportFormat::Azahar);
        assert!(file.is_file());
        let Some(Status::Info(text)) = &state.setup_result else {
            panic!("no result: {:?}", state.setup_result);
        };
        assert!(text.starts_with("Wrote "), "{text}");
        let hex_run = text
            .split(|c: char| !c.is_ascii_hexdigit())
            .any(|run| run.len() >= 32);
        assert!(!hex_run, "a key value reached the text");
    }

    #[test]
    fn the_hint_bar_offers_what_the_selection_allows() {
        let f = fixture();
        let harness = harness(state_at(&f, ".."));
        harness.get_by_label_contains("S menu");
        assert!(harness.query_by_label_contains("X Unpack").is_none());
        let harness = super::tests::harness(state_at(&f, "project/"));
        harness.get_by_label_contains("B Build, M As a mod");
        assert!(harness.query_by_label_contains("V Verify").is_none());
    }

    #[test]
    fn card_targets_follow_the_cli_rules() {
        let f = fixture();
        std::fs::create_dir(f.dir.path().join("game v2.3.0")).unwrap();
        let mut harness = harness_sized(
            state_at(&f, "game.cia"),
            0.25,
            eframe::egui::vec2(1100.0, 900.0),
        );
        button(&harness, "Unpack").click();
        harness.run();
        assert!(matches!(
            harness.state().report.as_ref().unwrap().result,
            ResultLine::Failed(_)
        ));
        assert!(!f.dir.path().join("game v2.3.0/citrus.toml").exists());
        // the failure opened the report; back to the card
        harness.get_by_label("Back to the path").click();
        harness.run();
        harness.get_by_label("Replace if it exists").click();
        harness.run();
        button(&harness, "Unpack").click();
        harness.run();
        assert!(f.dir.path().join("game v2.3.0/citrus.toml").exists());

        let mut state = state_at(&f, "game v2.3.0/");
        state.sync_form();
        match state.form.as_mut().unwrap() {
            Form::Build(request) => {
                assert_ne!(
                    std::path::PathBuf::from(&request.output),
                    f.dir.path().join("game.cia")
                );
                request.output = "mod.cia".into();
            }
            _ => panic!("no build form"),
        }
        state.run_form();
        assert!(f.dir.path().join("mod.cia").exists());
        // a build keeps its project selected; the card shows the result
        assert_eq!(state.listing.selected().unwrap().name, "game v2.3.0/");
    }

    #[test]
    fn folder_rows_have_the_height_show_rows_assumes() {
        let f = fixture();
        let harness = harness(state_at(&f, ".."));
        let first = harness.get_by_label("..").rect();
        let second = harness.get_by_label("keys/").rect();
        let style = harness.ctx.global_style();
        let pitch = folder_row_height() + style.spacing.item_spacing.y;
        assert!(
            ((second.min.y - first.min.y) - pitch).abs() < 0.5,
            "rows are {} apart, show_rows assumes {pitch}",
            second.min.y - first.min.y
        );
        // a title's two-line rows, each where the list counts on it
        let first = harness.get_by_label("app.cxi").rect();
        let second = harness.get_by_label("game.cia").rect();
        assert_eq!(first.height(), crate::look::SIZE.list_row);
        let pitch = crate::look::SIZE.list_row + style.spacing.item_spacing.y;
        assert!(((second.min.y - first.min.y) - pitch).abs() < 0.5);
    }

    /// The corner radius and fill of the smallest rectangle around the label `label`.
    fn card_around(h: &Harness<'static, GuiState>, label: &str) -> (CornerRadius, Color32) {
        let at = h.get_by_label(label).rect();
        h.output()
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::Rect(r) if r.rect.contains_rect(at) => Some(r),
                _ => None,
            })
            .min_by(|a, b| a.rect.area().total_cmp(&b.rect.area()))
            .map(|r| (r.corner_radius, r.fill))
            .unwrap()
    }

    #[test]
    fn cards_on_the_path_take_the_pane_radius() {
        let f = fixture();
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let mut state = state_at(&f, "game.cia");
            state.keys = Some(f.dir.path().join("none/keys.txt"));
            state.reread_keys();
            let h = themed(state, theme);
            let low = roles_in(&h.ctx, theme).surface_container_low;
            assert_eq!(
                card_around(&h, "Set up your keys"),
                (CornerRadius::same(24), low)
            );
            for button in ["Use console dump…", "Import key file…"] {
                assert_eq!(h.get_by_label(button).rect().height(), 40.0, "{button}");
            }
            // a note is a card of its own in its step
            let h = themed(state_at(&f, "notes.txt"), theme);
            let note = citrustool::front::path::NOT_YET_PUT;
            let fill = roles_in(&h.ctx, theme).secondary_container;
            assert_eq!(card_around(&h, note), (CornerRadius::same(8), fill));
        }
    }

    #[test]
    fn keyboard_selection_scrolls_into_view() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..200 {
            std::fs::write(dir.path().join(format!("f{i:04}.bin")), b"x").unwrap();
        }
        let mut harness = harness(GuiState::new(dir.path().into(), None));
        assert!(
            harness
                .query_by_role_and_label(egui::accesskit::Role::ListItem, "f0199.bin")
                .is_none()
        );
        harness.key_press(egui::Key::End);
        harness.run_steps(20);
        assert!(
            harness
                .query_by_role_and_label(egui::accesskit::Role::ListItem, "f0199.bin")
                .is_some()
        );
        harness.key_press(egui::Key::Home);
        harness.run_steps(20);
        assert!(
            harness
                .query_by_role_and_label(egui::accesskit::Role::ListItem, "f0000.bin")
                .is_some()
        );
    }

    #[test]
    fn drop_is_ignored_while_setup_is_open() {
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        state.sheet = Some(Sheet::Keys);
        state.drop_path(&f.dir.path().join("keys"));
        assert_eq!(state.listing.dir, f.dir.path());
        assert!(matches!(state.status, Some(Status::Info(_))));
    }

    #[test]
    fn a_typed_path_opens_a_folder() {
        let f = fixture();
        let mut state = state_at(&f, "..");
        state.path_input = f.dir.path().join("keys").display().to_string();
        state.open_typed();
        assert_eq!(state.listing.dir, f.dir.path().join("keys"));
        state.path_input = f.dir.path().join("nope").display().to_string();
        state.open_typed();
        assert_eq!(state.listing.dir, f.dir.path().join("keys"));
        assert!(matches!(state.status, Some(Status::Error(_))));
        let harness = harness(state);
        harness.get_by_label("Folder path");
    }

    #[test]
    fn report_lines_have_the_height_show_rows_assumes() {
        let mut state = GuiState::new(".".into(), None);
        state.run_now = true;
        state.start("lines", |_| {
            Ok(citrustool::ops::Outcome {
                text: "first line\nsecond line\n".into(),
                notes: Vec::new(),
                failure: None,
                summary: None,
            })
        });
        let harness = harness(state);
        let first = harness.get_by_label("first line").rect();
        let second = harness.get_by_label("second line").rect();
        let style = harness.ctx.global_style();
        // report rows sit flush, like lines of text
        let pitch = report_row_height(&style);
        assert!(
            ((second.min.y - first.min.y) - pitch).abs() < 0.01,
            "lines are {} apart, show_rows assumes {pitch}",
            second.min.y - first.min.y
        );
    }

    #[test]
    fn a_report_lies_inside_its_pane_in_a_small_window() {
        let f = fixture();
        let mut h = harness_sized(
            state_at(&f, "project/"),
            0.25,
            eframe::egui::vec2(640.0, 420.0),
        );
        h.key_press(egui::Key::I);
        h.run();
        button(&h, "Copy").focus();
        h.run_steps(4);
        let names = ["Copy", "Top", "Bottom", "Back to the path"];
        let mut rows = Vec::new();
        for (w, height) in [
            (640.0, 420.0),
            (680.0, 420.0),
            (700.0, 500.0),
            (720.0, 500.0),
            (1100.0, 700.0),
            (640.0, 420.0),
        ] {
            h.set_size(eframe::egui::vec2(w, height));
            h.run_steps(6);
            assert!(button(&h, "Copy").is_focused(), "{w}");
            let pane = panes(&h).pop().unwrap();
            assert!(
                pane.left() > 225.0 && pane.right() <= w - 12.0 && pane.bottom() <= height - 71.0,
                "{pane:?}"
            );
            for name in names {
                let at = button(&h, name).rect();
                assert!(
                    pane.shrink(8.0).contains_rect(at),
                    "{w} {name} {at:?} {pane:?}"
                );
            }
            rows.push(
                button(&h, "Copy").rect().top() == button(&h, "Back to the path").rect().top(),
            );
            let line = h
                .output()
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text().contains("schema = ") => Some(t.pos.x),
                    _ => None,
                })
                .expect("a report row");
            assert!(line >= pane.left() + 16.0, "{w} {line} {pane:?}");
        }
        assert!(rows.contains(&true), "in one row where there is room");
    }

    #[test]
    fn the_mod_card_stays_in_its_step() {
        // the window, and where the step ends in it
        for (size, right) in [
            ((640.0, 420.0), 620.0),
            ((1100.0, 700.0), 1080.0),
            ((1180.0, 700.0), 1160.0),
            ((1440.0, 900.0), 1166.0),
        ] {
            let f = fixture();
            edited(&f);
            let mut state = state_at(&f, "project/");
            state.settings.explain_steps = size.0 == 1440.0;
            let mut h = harness_sized(state, 0.25, size.into());
            h.get_by_label("As a mod (M)").click_accesskit();
            h.run_steps(8);
            // the top bar also has a "Folder" label: the destinations are the buttons
            for label in ["AzaharPlus", "Folder", "SD card", "3DS (FTP)", "Send mod"] {
                let at = button(&h, label).rect();
                assert!(at.right() <= right - 12.0, "{size:?} {label} {at:?}");
                // no label is cut: what is missing comes off the padding
                let cut = h.output().shapes.iter().any(|s| match &s.shape {
                    egui::Shape::Text(t) => t.galley.text() == label && t.galley.elided,
                    _ => false,
                });
                assert!(!cut, "{size:?} {label}");
            }
        }
    }

    #[test]
    fn number_fields_select_in_the_input_selection() {
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let mut h = Harness::builder()
                .with_context_setup(move |ctx| {
                    crate::theme::install_fonts(ctx, false);
                    crate::theme::apply(ctx, crate::look::DEFAULT_SEED, theme.into());
                })
                .build_ui_state(
                    |ui, v: &mut f32| {
                        let name = ui.label("Number");
                        ui.add(number_input(egui::DragValue::new(v)))
                            .labelled_by(name.id);
                    },
                    12.0,
                );
            h.ctx.set_theme(theme);
            h.run_steps(2);
            h.key_press(egui::Key::Tab);
            h.run_steps(4);
            let primary = roles_in(&h.ctx, theme).primary;
            let selected = h.output().shapes.iter().any(|s| match &s.shape {
                egui::Shape::Text(t) => t
                    .galley
                    .rows
                    .iter()
                    .any(|r| r.visuals.mesh.vertices.iter().any(|v| v.color == primary)),
                _ => false,
            });
            assert!(selected, "{theme:?}");
        }
    }

    #[test]
    fn every_number_field_takes_the_input_selection() {
        let mut bare = Vec::new();
        for file in rust_files("src") {
            let text = std::fs::read_to_string(&file).unwrap();
            let lines = outside_tests(&text);
            for (i, line) in lines.iter().enumerate() {
                // the wrapper's call is on the line itself or right before it, or said to follow
                let before = i.checked_sub(1).map_or("", |b| lines[b]);
                if line.contains("DragValue::new(")
                    && !line.contains("number_input(")
                    && !line.ends_with("// wrapped below")
                    && !before.trim_end().ends_with("number_input(")
                {
                    bare.push(format!("{}: {}", file.display(), line.trim()));
                }
            }
        }
        assert!(bare.is_empty(), "wrap in ui::number_input: {bare:#?}");
    }
}
