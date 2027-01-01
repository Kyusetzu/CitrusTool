//! The Material 3 components the views draw with, each taking the [`Tokens`] of its seed and
//! theme: buttons, chips, the segmented button, switch, slider, search pill, list row, card and
//! tabs. Each answers the pointer with M3 state layers and shows a ring on keyboard focus.

use std::ops::RangeInclusive;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Frame, Margin, Painter, Rect, Response, Sense,
    Stroke, StrokeKind, Ui, Vec2, Widget, WidgetInfo, accesskit::Role, pos2, vec2,
};

use crate::icons::{self, Icon};
use crate::look::{DISABLED_CONTAINER, DISABLED_CONTENT, HOVER, PRESSED, Tokens, TypeRole};

/// The Material state layer over a control: its content colour at 8 % while hovered and 12 %
/// while pressed, so a fill that never changes still answers the pointer.
pub fn state_layer(content: Color32, hovered: bool, pressed: bool) -> Option<Color32> {
    let opacity = match (hovered, pressed) {
        (_, true) => PRESSED,
        (true, false) => HOVER,
        (false, false) => return None,
    };
    Some(content.gamma_multiply(opacity))
}

/// The colours of a control: its container (if filled), content and outline (if any).
#[derive(Debug, Clone, Copy)]
struct Paint {
    container: Option<Color32>,
    content: Color32,
    outline: Option<Color32>,
}

impl Paint {
    fn new(container: Option<Color32>, content: Color32, outline: Option<Color32>) -> Self {
        Self {
            container,
            content,
            outline,
        }
    }

    /// The same control disabled: on-surface at 38 % for the content, 12 % for the container
    /// and the outline.
    fn disabled(self, t: &Tokens) -> Self {
        let on = t.roles.on_surface;
        Self {
            container: self
                .container
                .map(|_| on.gamma_multiply(DISABLED_CONTAINER)),
            content: on.gamma_multiply(DISABLED_CONTENT),
            outline: self.outline.map(|_| on.gamma_multiply(DISABLED_CONTAINER)),
        }
    }
}

/// The painter of `ui` with the opacity a disabled `ui` took away given back: a disabled
/// control draws at M3's own 38 % and 12 %, not at those times egui's fade.
fn painter_for(ui: &Ui) -> Painter {
    let mut painter = ui.painter().clone();
    let fade = ui.visuals().disabled_alpha();
    if !ui.is_enabled() && fade > 0.0 {
        painter.set_opacity((painter.opacity() / fade).min(1.0));
    }
    painter
}

/// `corner` grown by `by` points, so a ring outside keeps the control's shape.
fn grown(corner: CornerRadius, by: f32) -> CornerRadius {
    let g = |c: u8| {
        if c == 255 {
            255
        } else {
            c.saturating_add(by.round() as u8)
        }
    };
    CornerRadius {
        nw: g(corner.nw),
        ne: g(corner.ne),
        sw: g(corner.sw),
        se: g(corner.se),
    }
}

/// The keyboard focus ring: 2 px in primary, 2 px outside `rect`.
fn focus_ring(painter: &Painter, t: &Tokens, rect: Rect, corner: CornerRadius) {
    let gap = t.size.focus_gap;
    painter.rect_stroke(
        rect.expand(gap),
        grown(corner, gap),
        Stroke::new(t.size.focus_ring, t.roles.primary),
        StrokeKind::Outside,
    );
}

/// Paints a control's container, state layer, outline and focus ring; returns the colour its
/// content takes.
fn paint_control(
    painter: &Painter,
    t: &Tokens,
    response: &Response,
    rect: Rect,
    corner: CornerRadius,
    paint: Paint,
    enabled: bool,
) -> Color32 {
    let content = paint_body(painter, t, response, rect, corner, paint, enabled);
    if enabled && response.has_focus() {
        focus_ring(painter, t, rect, corner);
    }
    content
}

/// [`paint_control`] with the focus ring just inside `rect`, for a full-width row of a scrolled
/// list, whose edge would cut a ring outside.
fn paint_row(
    painter: &Painter,
    t: &Tokens,
    response: &Response,
    rect: Rect,
    corner: CornerRadius,
    paint: Paint,
    enabled: bool,
) -> Color32 {
    let content = paint_body(painter, t, response, rect, corner, paint, enabled);
    if enabled && response.has_focus() {
        let inner = rect.shrink(t.size.focus_ring + t.size.focus_gap);
        focus_ring(painter, t, inner, corner);
    }
    content
}

/// A control's container, state layer and outline; returns the colour its content takes.
fn paint_body(
    painter: &Painter,
    t: &Tokens,
    response: &Response,
    rect: Rect,
    corner: CornerRadius,
    paint: Paint,
    enabled: bool,
) -> Color32 {
    let paint = if enabled { paint } else { paint.disabled(t) };
    if let Some(container) = paint.container {
        painter.rect_filled(rect, corner, container);
    }
    if enabled
        && let Some(layer) = state_layer(
            paint.content,
            response.hovered(),
            response.is_pointer_button_down_on(),
        )
    {
        painter.rect_filled(rect, corner, layer);
    }
    if let Some(outline) = paint.outline {
        painter.rect_stroke(rect, corner, Stroke::new(1.0, outline), StrokeKind::Inside);
    }
    paint.content
}

/// Draws `icon` centred at `at`.
pub(crate) fn paint_icon(
    painter: &Painter,
    icon: Icon,
    filled: bool,
    at: egui::Pos2,
    size: f32,
    c: Color32,
) {
    let (family, ch) = icons::glyph(icon, filled);
    painter.text(
        at,
        Align2::CENTER_CENTER,
        ch.to_string(),
        FontId::new(size, family),
        c,
    );
}

/// `text` on one line, cut with an ellipsis at `width`.
pub(crate) fn one_line(
    painter: &Painter,
    text: &str,
    font: FontId,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    lines(painter, text, font, width, 1)
}

/// `text` on at most `rows` lines `width` wide, cut with an ellipsis.
fn lines(
    painter: &Painter,
    text: &str,
    font: FontId,
    width: f32,
    rows: usize,
) -> std::sync::Arc<egui::Galley> {
    let mut job =
        egui::text::LayoutJob::simple(text.to_string(), font, Color32::PLACEHOLDER, width.max(0.0));
    job.break_on_newline = rows > 1;
    job.wrap.max_rows = rows;
    job.wrap.break_anywhere = rows == 1;
    painter.layout_job(job)
}

/// The font of a shortcut letter at the end of a row or button.
fn key_font(t: &Tokens) -> FontId {
    FontId::monospace(t.type_scale.body_small.size)
}

/// A click sense for an enabled control, a hover sense for a disabled one.
fn sense(enabled: bool, sense: Sense) -> Sense {
    if enabled { sense } else { Sense::hover() }
}

/// The kinds of [`Button`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Filled,
    Tonal,
    Outlined,
    Text,
    Large,
    Icon,
    Chip,
    FilterChip,
}

/// A button, icon button or chip; add it with `ui.add`.
#[must_use = "add it with `ui.add`"]
pub struct Button<'t> {
    t: &'t Tokens,
    kind: Kind,
    label: String,
    icon: Option<Icon>,
    enabled: bool,
    selected: bool,
    name: Option<String>,
    trailing: Option<String>,
    trailing_icon: Option<Icon>,
    check: bool,
    full_width: bool,
    container: Option<Color32>,
    content: Option<Color32>,
    picture: bool,
}

impl<'t> Button<'t> {
    fn new(t: &'t Tokens, kind: Kind, label: &str) -> Self {
        Self {
            t,
            kind,
            label: label.to_string(),
            icon: None,
            enabled: true,
            selected: false,
            name: None,
            trailing: None,
            trailing_icon: None,
            check: true,
            full_width: false,
            container: None,
            content: None,
            picture: false,
        }
    }

    /// Only drawn: it takes no click and no focus and has no name, for a picture of the kit.
    pub fn picture(mut self) -> Self {
        self.picture = true;
        self
    }

    /// What a screen reader says instead of the label.
    pub fn name(mut self, name: &str) -> Self {
        self.name = Some(name.to_string());
        self
    }

    /// A shortcut letter at the end.
    pub fn trailing(mut self, text: &str) -> Self {
        self.trailing = Some(text.to_string());
        self
    }

    /// A symbol after the label, as the arrow of a chip that opens a menu.
    pub fn trailing_icon(mut self, icon: Icon) -> Self {
        self.trailing_icon = Some(icon);
        self
    }

    /// A filter chip without the check while it is on, for a place in a sequence.
    pub fn without_check(mut self) -> Self {
        self.check = false;
        self
    }

    /// As wide as the room, the label centred and cut short if it must be.
    pub fn full_width(mut self) -> Self {
        self.full_width = true;
        self
    }

    /// On the container role `container`, with `content` drawn on it: a status chip, whose
    /// symbol is filled.
    pub fn on_container(mut self, container: Color32, content: Color32) -> Self {
        self.container = Some(container);
        self.content = Some(content);
        self
    }

    /// Its content in `content`, for a button on a container other than a surface.
    pub fn content(mut self, content: Color32) -> Self {
        self.content = Some(content);
        self
    }

    /// A symbol before the label (the icon button's own symbol).
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Whether it can be used; disabled it draws at M3's 38 % and 12 %.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Whether a filter chip or an icon button is on.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }
}

/// The filled button: the one main action of a view.
pub fn filled<'t>(t: &'t Tokens, label: &str) -> Button<'t> {
    Button::new(t, Kind::Filled, label)
}

/// The tonal button, on the secondary container.
pub fn tonal<'t>(t: &'t Tokens, label: &str) -> Button<'t> {
    Button::new(t, Kind::Tonal, label)
}

/// The outlined button.
pub fn outlined<'t>(t: &'t Tokens, label: &str) -> Button<'t> {
    Button::new(t, Kind::Outlined, label)
}

/// The text button.
pub fn text<'t>(t: &'t Tokens, label: &str) -> Button<'t> {
    Button::new(t, Kind::Text, label)
}

/// The large action of a step: 56 px, 16 px corners.
pub fn large_action<'t>(t: &'t Tokens, label: &str) -> Button<'t> {
    Button::new(t, Kind::Large, label)
}

/// An icon button; `label` is what a screen reader says.
pub fn icon_button<'t>(t: &'t Tokens, icon: Icon, label: &str) -> Button<'t> {
    Button::new(t, Kind::Icon, label).icon(icon)
}

/// An assist chip.
pub fn chip<'t>(t: &'t Tokens, label: &str) -> Button<'t> {
    Button::new(t, Kind::Chip, label)
}

/// A filter chip, on or off.
pub fn filter_chip<'t>(t: &'t Tokens, label: &str, selected: bool) -> Button<'t> {
    Button::new(t, Kind::FilterChip, label).selected(selected)
}

/// The play and pause button of a player, named Play or Pause: a square `size` across with
/// round corners on the primary container.
pub fn play_button(ui: &mut Ui, t: &Tokens, playing: bool, size: f32) -> Response {
    let (r, corner) = (
        &t.roles,
        CornerRadius::same(if size < t.size.play {
            t.radius.large_action
        } else {
            t.radius.play
        }),
    );
    let enabled = ui.is_enabled();
    let (rect, response) =
        ui.allocate_exact_size(Vec2::splat(size), sense(enabled, Sense::click()));
    let (label, icon) = if playing {
        ("Pause", Icon::Pause)
    } else {
        ("Play", Icon::PlayArrow)
    };
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    if ui.is_rect_visible(rect) {
        let painter = painter_for(ui);
        let paint = Paint::new(Some(r.primary_container), r.on_primary_container, None);
        let content = paint_control(&painter, t, &response, rect, corner, paint, enabled);
        paint_icon(&painter, icon, true, rect.center(), size / 2.0, content);
    }
    response
}

/// The measures of a kind of button.
struct Measures {
    height: f32,
    corner: CornerRadius,
    font: TypeRole,
    pad: f32,
    icon: f32,
}

impl Button<'_> {
    fn measures(&self) -> Measures {
        let (t, ts) = (self.t, &self.t.type_scale);
        let full = CornerRadius::same(t.radius.full);
        let (height, corner, font, pad, icon) = match self.kind {
            Kind::Filled | Kind::Tonal | Kind::Outlined => {
                (t.size.button, full, ts.label_large, 24.0, t.size.icon_small)
            }
            Kind::Text => (t.size.button, full, ts.label_large, 12.0, t.size.icon_small),
            Kind::Large => (
                t.size.large_action,
                CornerRadius::same(t.radius.large_action),
                ts.title_medium,
                24.0,
                t.size.icon,
            ),
            Kind::Icon => (t.size.button, full, ts.label_large, 0.0, t.size.icon),
            Kind::Chip | Kind::FilterChip => (
                t.size.chip,
                CornerRadius::same(t.radius.chip),
                ts.label_large,
                12.0,
                t.size.icon_small,
            ),
        };
        Measures {
            height,
            corner,
            font,
            // a full-width button's label has its own room to be cut to
            pad: if self.full_width { 16.0 } else { pad },
            icon,
        }
    }

    /// The symbol drawn: a chosen filter chip leads with a check.
    fn symbol(&self) -> Option<Icon> {
        match self.kind {
            Kind::FilterChip if self.selected && self.check => Some(Icon::Check),
            _ => self.icon,
        }
    }

    /// The room of the symbol with its gap, and of the shortcut letter with its gap.
    fn sides(&self, ui: &Ui, m: &Measures) -> (f32, f32) {
        let key = self.trailing.as_ref().map_or(0.0, |k| {
            let galley = one_line(ui.painter(), k, key_font(self.t), f32::INFINITY);
            galley.size().x + 8.0
        });
        let key = key + self.trailing_icon.map_or(0.0, |_| m.icon + 4.0);
        (self.symbol().map_or(0.0, |_| m.icon + 8.0), key)
    }

    /// The width it takes in `ui`, for a layout that must know before it is added.
    pub fn width(&self, ui: &Ui) -> f32 {
        if self.kind == Kind::Icon {
            return self.t.size.button;
        }
        if self.full_width {
            return ui.available_width();
        }
        let m = self.measures();
        let (symbol, key) = self.sides(ui, &m);
        let label = one_line(ui.painter(), &self.label, m.font.font(), f32::INFINITY);
        2.0 * m.pad + symbol + label.size().x + key
    }
}

impl Widget for Button<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let (t, r) = (self.t, &self.t.roles);
        let m = self.measures();
        let (pad, icon_size, corner, font) = (m.pad, m.icon, m.corner, m.font);
        let paint = match self.kind {
            Kind::Filled | Kind::Large => Paint::new(Some(r.primary), r.on_primary, None),
            Kind::Tonal => Paint::new(Some(r.secondary_container), r.on_secondary_container, None),
            Kind::Outlined => Paint::new(None, r.primary, Some(r.outline)),
            Kind::Text => Paint::new(None, r.primary, None),
            Kind::Icon if self.selected => {
                Paint::new(Some(r.secondary_container), r.on_secondary_container, None)
            }
            Kind::Icon => Paint::new(None, r.on_surface_variant, None),
            Kind::Chip => Paint::new(None, r.on_surface, Some(r.outline_variant)),
            Kind::FilterChip if self.selected => {
                Paint::new(Some(r.secondary_container), r.on_secondary_container, None)
            }
            Kind::FilterChip => Paint::new(None, r.on_surface_variant, Some(r.outline_variant)),
        };
        let paint = Paint {
            container: self.container.or(paint.container),
            content: self.content.unwrap_or(paint.content),
            outline: paint.outline.filter(|_| self.container.is_none()),
        };
        let icon = self.symbol();
        let enabled = self.enabled && ui.is_enabled();
        let width = self.width(ui);
        let (icon_w, key_w) = self.sides(ui, &m);
        let key = self
            .trailing
            .as_ref()
            .map(|k| one_line(ui.painter(), k, key_font(t), f32::INFINITY));
        let room = if self.full_width {
            width - 2.0 * pad - icon_w - key_w
        } else {
            f32::INFINITY
        };
        let galley = (self.kind != Kind::Icon).then(|| {
            let line = |font: FontId| one_line(ui.painter(), &self.label, font, room);
            let galley = line(font.font());
            // a large action that does not fit takes the other buttons' size, then a second line
            if galley.elided && self.kind == Kind::Large {
                let small = line(t.type_scale.label_large.font());
                if small.elided {
                    lines(
                        ui.painter(),
                        &self.label,
                        t.type_scale.label_large.font(),
                        room,
                        2,
                    )
                } else {
                    small
                }
            } else {
                galley
            }
        });
        let text_w = galley.as_ref().map_or(0.0, |g| g.size().x);
        let (rect, response) = ui.allocate_exact_size(
            vec2(width, m.height),
            if self.picture {
                Sense::empty()
            } else {
                sense(enabled, Sense::click())
            },
        );
        let selectable = matches!(self.kind, Kind::FilterChip) || self.selected;
        let name = self.name.as_ref().unwrap_or(&self.label);
        if !self.picture {
            response.widget_info(|| {
                if selectable {
                    WidgetInfo::selected(Role::Button, enabled, self.selected, name)
                } else {
                    WidgetInfo::labeled(Role::Button, enabled, name)
                }
            });
        }
        if ui.is_rect_visible(rect) {
            let painter = painter_for(ui);
            let content = paint_control(&painter, t, &response, rect, corner, paint, enabled);
            let mut x = rect.left() + pad;
            if self.full_width {
                // symbol and label in the middle of the button, as far as the key leaves it free
                let group = icon_w + text_w;
                let last = rect.right() - pad - key_w - group;
                x = (rect.center().x - group / 2.0).min(last).max(x);
            }
            if let Some(icon) = icon {
                let at = match self.kind {
                    Kind::Icon => rect.center(),
                    _ => pos2(x + icon_size / 2.0, rect.center().y),
                };
                let filled = self.selected || self.container.is_some();
                paint_icon(&painter, icon, filled, at, icon_size, content);
                x += icon_size + 8.0;
            }
            if let Some(galley) = galley {
                let y = rect.center().y - galley.size().y / 2.0;
                painter.galley(pos2(x, y), galley, content);
            }
            if let Some(icon) = self.trailing_icon {
                let at = pos2(rect.right() - pad - icon_size / 2.0, rect.center().y);
                paint_icon(&painter, icon, false, at, icon_size, content);
            }
            if let Some(key) = key {
                let y = rect.center().y - key.size().y / 2.0;
                painter.galley(pos2(rect.right() - pad - key.size().x, y), key, content);
            }
        }
        response
    }
}

/// A segmented button of `choices` with a check on the chosen one; returns a new choice.
pub fn segmented<T: Copy + PartialEq>(
    ui: &mut Ui,
    t: &Tokens,
    choices: &[(T, &str)],
    current: &mut T,
) -> Option<T> {
    let chosen = segmented_of(ui, t, choices, Some(*current));
    if let Some(value) = chosen {
        *current = value;
    }
    chosen
}

/// [`segmented`] with perhaps none of `choices` chosen.
pub fn segmented_of<T: Copy + PartialEq>(
    ui: &mut Ui,
    t: &Tokens,
    choices: &[(T, &str)],
    current: Option<T>,
) -> Option<T> {
    let r = &t.roles;
    let enabled = ui.is_enabled();
    let font = t.type_scale.label_large.font();
    let mut chosen = None;
    // where the segments do not fit, their padding gives way, then their labels
    let labels: Vec<&str> = choices.iter().map(|(_, label)| *label).collect();
    let mut natural = segmented_width(ui, t, &labels);
    if !choices.iter().any(|(value, _)| current == Some(*value)) {
        natural -= t.size.icon_small + 8.0;
    }
    let count = choices.len().max(1) as f32;
    let short = ((natural - ui.available_width()) / count).max(0.0);
    let pad = (SEGMENT_PAD - short / 2.0).max(SEGMENT_PAD_MIN);
    let cut = (short - 2.0 * (SEGMENT_PAD - pad)).max(0.0);
    let widest = segment_share(ui, &font, &labels, cut * count);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let last = choices.len().saturating_sub(1);
        for (i, &(value, label)) in choices.iter().enumerate() {
            let selected = current == Some(value);
            let end = |cond: bool| if cond { t.radius.full } else { 0 };
            let corner = CornerRadius {
                nw: end(i == 0),
                sw: end(i == 0),
                ne: end(i == last),
                se: end(i == last),
            };
            let galley = one_line(ui.painter(), label, font.clone(), widest);
            let check = if selected {
                t.size.icon_small + 8.0
            } else {
                0.0
            };
            let width = 2.0 * pad + check + galley.size().x;
            let (rect, mut response) =
                ui.allocate_exact_size(vec2(width, t.size.button), sense(enabled, Sense::click()));
            response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, selected, label));
            let paint = if selected {
                Paint::new(
                    Some(r.secondary_container),
                    r.on_secondary_container,
                    Some(r.outline),
                )
            } else {
                Paint::new(None, r.on_surface, Some(r.outline))
            };
            if ui.is_rect_visible(rect) {
                let painter = painter_for(ui);
                let content = paint_control(&painter, t, &response, rect, corner, paint, enabled);
                let mut x = rect.left() + pad;
                if selected {
                    let at = pos2(x + t.size.icon_small / 2.0, rect.center().y);
                    paint_icon(&painter, Icon::Check, false, at, t.size.icon_small, content);
                    x += check;
                }
                let y = rect.center().y - galley.size().y / 2.0;
                let elided = galley.elided;
                painter.galley(pos2(x, y), galley, content);
                if elided {
                    response = response.on_hover_text(label);
                }
            }
            if response.clicked() && !selected {
                chosen = Some(value);
            }
        }
    });
    chosen
}

/// The room beside a segment's label, and the least of it.
const SEGMENT_PAD: f32 = 12.0;
const SEGMENT_PAD_MIN: f32 = 6.0;

/// The widest a label may be so that `labels` together lose `cut`: the longest give way first.
fn segment_share(ui: &Ui, font: &FontId, labels: &[&str], cut: f32) -> f32 {
    if cut <= 0.0 {
        return f32::INFINITY;
    }
    let mut widths: Vec<f32> = labels
        .iter()
        .map(|l| {
            one_line(ui.painter(), l, font.clone(), f32::INFINITY)
                .size()
                .x
        })
        .collect();
    widths.sort_by(f32::total_cmp);
    let mut room = widths.iter().sum::<f32>() - cut;
    for (i, width) in widths.iter().enumerate() {
        let share = room / (widths.len() - i) as f32;
        if *width > share {
            return share.max(0.0);
        }
        room -= width;
    }
    f32::INFINITY
}

/// The width [`segmented`] takes for `labels`, one of them chosen.
pub fn segmented_width(ui: &Ui, t: &Tokens, labels: &[&str]) -> f32 {
    let font = t.type_scale.label_large.font();
    let segments: f32 = labels
        .iter()
        .map(|l| {
            2.0 * SEGMENT_PAD
                + one_line(ui.painter(), l, font.clone(), f32::INFINITY)
                    .size()
                    .x
        })
        .sum();
    segments + t.size.icon_small + 8.0
}

/// A switch with its label before it; a click anywhere on it flips `on`.
pub fn switch(ui: &mut Ui, t: &Tokens, on: &mut bool, label: &str) -> Response {
    let r = &t.roles;
    let enabled = ui.is_enabled();
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        t.type_scale.body_medium.font(),
        Color32::PLACEHOLDER,
    );
    let [w, h] = t.size.switch;
    let size = vec2(galley.size().x + 16.0 + w, h.max(galley.size().y));
    let (rect, mut response) = ui.allocate_exact_size(size, sense(enabled, Sense::click()));
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(Role::Switch, enabled, *on, label));
    if ui.is_rect_visible(rect) {
        let painter = painter_for(ui);
        let track = Rect::from_min_size(
            pos2(rect.right() - w, rect.center().y - h / 2.0),
            vec2(w, h),
        );
        let full = CornerRadius::same(t.radius.full);
        let (paint, handle, handle_colour) = if *on {
            (
                Paint::new(Some(r.primary), r.on_primary, None),
                24.0,
                r.on_primary,
            )
        } else {
            (
                Paint::new(
                    Some(r.surface_container_highest),
                    r.outline,
                    Some(r.outline),
                ),
                16.0,
                r.outline,
            )
        };
        let label_colour = if enabled {
            r.on_surface
        } else {
            r.on_surface.gamma_multiply(DISABLED_CONTENT)
        };
        // the track's own state layer sits on the handle, so draw the track without it
        let paint = if enabled { paint } else { paint.disabled(t) };
        if let Some(fill) = paint.container {
            painter.rect_filled(track, full, fill);
        }
        if let Some(outline) = paint.outline {
            painter.rect_stroke(track, full, Stroke::new(2.0, outline), StrokeKind::Inside);
        }
        let x = if *on {
            track.right() - h / 2.0
        } else {
            track.left() + h / 2.0
        };
        let centre = pos2(x, track.center().y);
        if enabled
            && let Some(layer) = state_layer(
                handle_colour,
                response.hovered(),
                response.is_pointer_button_down_on(),
            )
        {
            painter.circle_filled(centre, 20.0, layer);
        }
        let handle_colour = if enabled {
            handle_colour
        } else {
            paint.content
        };
        painter.circle_filled(centre, handle / 2.0, handle_colour);
        if enabled && response.has_focus() {
            focus_ring(&painter, t, track, full);
        }
        let y = rect.center().y - galley.size().y / 2.0;
        painter.galley(pos2(rect.left(), y), galley, label_colour);
    }
    response
}

/// A slider over `range`; the arrow keys move it by a hundredth.
pub fn slider(
    ui: &mut Ui,
    t: &Tokens,
    value: &mut f32,
    range: RangeInclusive<f32>,
    label: &str,
) -> Response {
    Slider::new(t, range, label).show(ui, value)
}

/// What a key moves a slider by that has neither a step nor a linear range: a point of a rail
/// this long, as egui's own slider does.
const KEY_RAIL: f32 = 78.0;

/// A slider with its options; [`Slider::show`] draws it alone, [`Slider::show_with_value`] with
/// the number beside it, which can be dragged and typed into.
#[must_use = "draw it with `show` or `show_with_value`"]
pub struct Slider<'t> {
    t: &'t Tokens,
    range: RangeInclusive<f32>,
    label: String,
    step: Option<f32>,
    logarithmic: bool,
    suffix: String,
    width: Option<f32>,
    dense: bool,
}

impl<'t> Slider<'t> {
    /// Over `range`; a screen reader says `label`.
    pub fn new(t: &'t Tokens, range: RangeInclusive<f32>, label: &str) -> Self {
        Self {
            t,
            range,
            label: label.to_string(),
            step: None,
            logarithmic: false,
            suffix: String::new(),
            width: None,
            dense: false,
        }
    }

    /// Only values `step` apart, from the start of the range; a key moves by one.
    pub fn step(mut self, step: f32) -> Self {
        self.step = Some(step);
        self
    }

    /// Even ratios along the track instead of even differences; the range lies above 0.
    pub fn logarithmic(mut self) -> Self {
        self.logarithmic = true;
        self
    }

    /// Written after the number beside the slider.
    pub fn suffix(mut self, suffix: &str) -> Self {
        self.suffix = suffix.to_string();
        self
    }

    /// The track's width, instead of what there is up to 320 px.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// The track's width, where it is set.
    pub fn track(&self) -> f32 {
        self.width.unwrap_or_default()
    }

    /// As high as a chip, for a row of chips or an inspector.
    pub fn dense(mut self) -> Self {
        self.dense = true;
        self
    }

    /// The share of the track `value` is at.
    fn share(&self, value: f32) -> f32 {
        let (lo, hi) = (*self.range.start(), *self.range.end());
        if self.logarithmic {
            (value / lo).ln() / (hi / lo).ln().max(f32::EPSILON)
        } else {
            (value - lo) / (hi - lo).max(f32::EPSILON)
        }
    }

    /// The value at `share` of the track.
    fn at(&self, share: f32) -> f32 {
        let (lo, hi) = (*self.range.start(), *self.range.end());
        let share = share.clamp(0.0, 1.0);
        if self.logarithmic {
            lo * (hi / lo).powf(share)
        } else {
            lo + share * (hi - lo).max(f32::EPSILON)
        }
    }

    /// The nearest value the slider takes.
    fn on_step(&self, value: f32) -> f32 {
        let (lo, hi) = (*self.range.start(), *self.range.end());
        let value = match self.step {
            Some(step) => lo + ((value - lo) / step).round() * step,
            None => value,
        };
        value.clamp(lo, hi)
    }

    /// `value` after `keys` presses to the right (to the left if negative).
    fn after_keys(&self, value: f32, keys: f32) -> f32 {
        let (lo, hi) = (*self.range.start(), *self.range.end());
        match self.step {
            Some(step) => self.on_step(value + keys * step),
            None if self.logarithmic => {
                let (to, radius) = (self.share(value) + keys / KEY_RAIL, 0.49 / KEY_RAIL);
                let near = |share| f64::from(self.at(share));
                egui::emath::smart_aim::best_in_range_f64(near(to - radius), near(to + radius))
                    as f32
            }
            None => value + keys * (hi - lo).max(f32::EPSILON) / 100.0,
        }
        .clamp(lo, hi)
    }

    /// The slider alone.
    pub fn show(&self, ui: &mut Ui, value: &mut f32) -> Response {
        let t = self.t;
        let r = &t.roles;
        let label = self.label.as_str();
        let enabled = ui.is_enabled();
        let [handle_w, handle_h] = t.size.slider_handle;
        let handle_h = if self.dense { t.size.chip } else { handle_h };
        let width = self
            .width
            .unwrap_or_else(|| ui.available_width().clamp(120.0, 320.0));
        let (rect, mut response) = ui.allocate_exact_size(
            vec2(width, handle_h),
            sense(enabled, Sense::click_and_drag()),
        );
        let (lo, hi) = (*self.range.start(), *self.range.end());
        let before = *value;
        if let Some(pointer) = response.interact_pointer_pos() {
            *value = self.on_step(self.at((pointer.x - rect.left()) / rect.width()));
        }
        let mut keys = 0.0;
        if response.has_focus() {
            // the arrow keys move the slider, not the focus
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    response.id,
                    egui::EventFilter {
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        ..Default::default()
                    },
                );
            });
            keys += ui.input(|i| {
                let n = |key| i.num_presses(key) as f32;
                n(egui::Key::ArrowRight) + n(egui::Key::ArrowUp)
                    - n(egui::Key::ArrowLeft)
                    - n(egui::Key::ArrowDown)
            });
        }
        if enabled {
            use egui::accesskit::{Action, ActionData};
            let set = ui.input(|i| {
                let n = |a| i.num_accesskit_action_requests(response.id, a) as f32;
                keys += n(Action::Increment) - n(Action::Decrement);
                i.accesskit_action_requests(response.id, Action::SetValue)
                    .filter_map(|request| match request.data {
                        Some(ActionData::NumericValue(v)) => Some(v as f32),
                        _ => None,
                    })
                    .last()
            });
            if let Some(v) = set {
                *value = self.on_step(v);
            }
        }
        if keys != 0.0 {
            *value = self.after_keys(*value, keys);
        }
        *value = value.clamp(lo, hi.max(lo));
        if *value != before {
            response.mark_changed();
        }
        response.widget_info(|| WidgetInfo::slider(enabled, f64::from(*value), label));
        ui.ctx().accesskit_node_builder(response.id, |node| {
            use egui::accesskit::Action;
            node.set_min_numeric_value(f64::from(lo));
            node.set_max_numeric_value(f64::from(hi));
            if let Some(step) = self.step {
                node.set_numeric_value_step(f64::from(step));
            }
            if enabled {
                for action in [Action::SetValue, Action::Increment, Action::Decrement] {
                    node.add_action(action);
                }
            }
        });
        if ui.is_rect_visible(rect) {
            let painter = painter_for(ui);
            let f = self.share(*value).clamp(0.0, 1.0);
            let x = rect.left() + f * rect.width();
            let track_h = t.size.slider_track;
            let y = rect.center().y;
            let corner = CornerRadius::same((track_h / 2.0) as u8);
            let gap = 6.0;
            let on = r.on_surface;
            let (active, inactive, handle) = if enabled {
                (r.primary, r.secondary_container, r.primary)
            } else {
                (
                    on.gamma_multiply(DISABLED_CONTENT),
                    on.gamma_multiply(DISABLED_CONTAINER),
                    on.gamma_multiply(DISABLED_CONTENT),
                )
            };
            let track = |from: f32, to: f32| {
                Rect::from_min_max(pos2(from, y - track_h / 2.0), pos2(to, y + track_h / 2.0))
            };
            if x - gap > rect.left() {
                painter.rect_filled(track(rect.left(), x - gap), corner, active);
            }
            if x + gap < rect.right() {
                painter.rect_filled(track(x + gap, rect.right()), corner, inactive);
            }
            let bar = Rect::from_center_size(pos2(x, y), vec2(handle_w, handle_h));
            let bar_corner = CornerRadius::same((handle_w / 2.0) as u8);
            if enabled
                && let Some(layer) = state_layer(
                    handle,
                    response.hovered(),
                    response.is_pointer_button_down_on(),
                )
            {
                painter.rect_filled(bar.expand2(vec2(6.0, 0.0)), bar_corner, layer);
            }
            painter.rect_filled(bar, bar_corner, handle);
            if enabled && response.has_focus() {
                focus_ring(&painter, t, bar, bar_corner);
            }
        }
        response
    }

    /// The slider and its number; the response is of both.
    pub fn show_with_value(&self, ui: &mut Ui, value: &mut f32) -> Response {
        let slider = self.show(ui, value);
        let (lo, hi) = (*self.range.start(), *self.range.end());
        let keys = ui.input(|i| {
            [
                egui::Key::ArrowUp,
                egui::Key::ArrowDown,
                egui::Key::ArrowLeft,
                egui::Key::ArrowRight,
            ]
            .into_iter()
            .any(|key| i.key_pressed(key))
        });
        // a drag moves the number as fast as the handle
        let speed = match self.step {
            Some(step) if keys => step,
            _ if self.logarithmic => *value * (hi / lo).ln() / KEY_RAIL,
            _ => (hi - lo) / KEY_RAIL,
        };
        let mut number = *value;
        let mut edit = egui::DragValue::new(&mut number) // wrapped below
            .range(self.range.clone())
            .speed(speed)
            .suffix(&self.suffix);
        if self.step == Some(1.0) {
            edit = edit.fixed_decimals(0);
        }
        let shown = ui.add(crate::ui::number_input(edit)).labelled_by(slider.id);
        if number != *value {
            *value = self.on_step(number);
        }
        slider.union(shown)
    }
}

/// The search pill: a 48 px field on surface container high with a symbol and, if given, its
/// shortcut. Returns the text field's response.
pub fn search_pill(
    ui: &mut Ui,
    t: &Tokens,
    text: &mut String,
    hint: &str,
    shortcut: Option<&str>,
) -> Response {
    named_search_pill(ui, t, text, hint, shortcut, None, hint).inner
}

/// [`search_pill`] with the text field's `id` and the `name` a screen reader says. Returns the
/// field inside the pill's own response.
pub fn named_search_pill(
    ui: &mut Ui,
    t: &Tokens,
    text: &mut String,
    hint: &str,
    shortcut: Option<&str>,
    id: Option<egui::Id>,
    name: &str,
) -> egui::InnerResponse<Response> {
    let r = &t.roles;
    let enabled = ui.is_enabled();
    let full = CornerRadius::same(t.radius.full);
    let paint = Paint::new(Some(r.surface_container_high), r.on_surface_variant, None);
    let paint = if enabled { paint } else { paint.disabled(t) };
    let text_colour = if enabled { r.on_surface } else { paint.content };
    let painter = painter_for(ui);
    let behind = painter.add(egui::Shape::Noop);
    let height = t.size.search;
    // a press anywhere on the pill goes to its field; it takes no place in the Tab order itself
    let whole = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), height));
    let press = ui.interact(
        whole,
        ui.scope_id().with(("search-pill", name)),
        Sense::CLICK,
    );
    let inner = ui.allocate_ui_with_layout(
        vec2(ui.available_width(), height),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_height(height);
            ui.add_space(16.0);
            let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(t.size.icon), Sense::hover());
            paint_icon(
                &painter,
                Icon::Search,
                false,
                icon_rect.center(),
                t.size.icon,
                paint.content,
            );
            ui.add_space(12.0);
            let badge = shortcut.map(|keys| {
                ui.painter().layout_no_wrap(
                    keys.to_string(),
                    t.type_scale.label_medium.font(),
                    Color32::PLACEHOLDER,
                )
            });
            let badge_w = badge.as_ref().map_or(0.0, |g| g.size().x + 16.0 + 8.0);
            let field_w = (ui.available_width() - badge_w - 8.0).max(40.0);
            let font = t.type_scale.body_large.font();
            let id = id.unwrap_or_else(|| ui.scope_id().with(("search-field", name)));
            let response = ui.add(crate::ui::text_input(
                egui::TextEdit::singleline(text)
                    .id(id)
                    .frame(egui::Frame::NONE)
                    .font(font)
                    .align(Align2::LEFT_CENTER)
                    .text_color(text_colour)
                    .hint_text(egui::RichText::new(hint).color(paint.content))
                    .desired_width(field_w),
            ));
            let response = response.on_hover_cursor(egui::CursorIcon::Text);
            ui.ctx()
                .accesskit_node_builder(response.id, |node| node.set_label(name));
            if let Some(galley) = badge {
                let size = galley.size() + vec2(16.0, 8.0);
                let (rect, badge_response) = ui.allocate_exact_size(size, Sense::hover());
                badge_response
                    .widget_info(|| WidgetInfo::labeled(Role::Label, enabled, galley.text()));
                let fill = if enabled {
                    r.surface_container_highest
                } else {
                    Color32::TRANSPARENT
                };
                painter.rect_filled(rect, CornerRadius::same(t.radius.chip), fill);
                painter.galley(rect.min + vec2(8.0, 4.0), galley, paint.content);
            }
            response
        },
    );
    let pill = inner.response.rect;
    let response = inner.inner;
    if press.clicked() && enabled {
        response.request_focus();
    }
    let mut shapes = vec![egui::Shape::rect_filled(
        pill,
        full,
        paint.container.unwrap_or(Color32::TRANSPARENT),
    )];
    if enabled && (response.hovered() || press.hovered()) {
        shapes.push(egui::Shape::rect_filled(
            pill,
            full,
            r.on_surface.gamma_multiply(HOVER),
        ));
    }
    painter.set(behind, egui::Shape::Vec(shapes));
    if enabled && response.has_focus() && !focused_by_pointer(ui, &response) {
        focus_ring(&painter, t, pill, full);
    }
    egui::InnerResponse::new(response, inner.response)
}

/// Whether `response` (a text field, which takes the focus on a click) got its focus from a
/// pointer press rather than the keyboard; the focus ring is for keyboard focus only.
fn focused_by_pointer(ui: &Ui, response: &Response) -> bool {
    let id = response.id.with("focused-by-pointer");
    if response.gained_focus() {
        // a press on the pill gives its field the focus only as the button is released
        let pointer = ui
            .input(|i| i.pointer.any_pressed() || i.pointer.any_down() || i.pointer.any_released());
        ui.data_mut(|d| d.insert_temp(id, pointer));
    }
    ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false)
}

/// A list row; add it with `ui.add`.
#[must_use = "add it with `ui.add`"]
pub struct ListRow<'t> {
    t: &'t Tokens,
    headline: String,
    supporting: Option<String>,
    supporting_colour: Option<Color32>,
    icon: Option<Icon>,
    tile: Option<(Color32, Color32)>,
    trailing: Option<String>,
    name: Option<String>,
    role: Role,
    selected: bool,
    enabled: bool,
}

/// A list row with `headline`, full width, fully rounded; selected in the secondary container.
pub fn list_row<'t>(t: &'t Tokens, headline: &str) -> ListRow<'t> {
    ListRow {
        t,
        headline: headline.to_string(),
        supporting: None,
        supporting_colour: None,
        icon: None,
        tile: None,
        trailing: None,
        name: None,
        role: Role::Button,
        selected: false,
        enabled: true,
    }
}

impl ListRow<'_> {
    /// A second line under the headline.
    pub fn supporting(mut self, text: &str) -> Self {
        self.supporting = Some(text.to_string());
        self
    }

    /// The second line's colour while the row is not selected.
    pub fn supporting_colour(mut self, colour: Color32) -> Self {
        self.supporting_colour = Some(colour);
        self
    }

    /// A leading symbol.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// The leading symbol on a 40 px tile of `fill`, drawn in `on`. A row with a tile is always
    /// as high as one with a second line.
    pub fn tile(mut self, fill: Color32, on: Color32) -> Self {
        self.tile = Some((fill, on));
        self
    }

    /// A value or shortcut letter at the end.
    pub fn trailing(mut self, text: &str) -> Self {
        self.trailing = Some(text.to_string());
        self
    }

    /// What a screen reader says instead of the headline.
    pub fn name(mut self, name: &str) -> Self {
        self.name = Some(name.to_string());
        self
    }

    /// What the row is to a screen reader (a button unless said otherwise).
    pub fn role(mut self, role: Role) -> Self {
        self.role = role;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

impl Widget for ListRow<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let (t, r) = (self.t, &self.t.roles);
        let enabled = self.enabled && ui.is_enabled();
        let ts = &t.type_scale;
        let tall = self.supporting.is_some() || self.tile.is_some();
        let height = if tall {
            t.size.list_row
        } else {
            t.size.list_row_one_line
        };
        let (rect, response) = ui.allocate_exact_size(
            vec2(ui.available_width(), height),
            sense(enabled, Sense::click()),
        );
        let name = self.name.as_ref().unwrap_or(&self.headline);
        response.widget_info(|| WidgetInfo::selected(self.role, enabled, self.selected, name));
        if ui.is_rect_visible(rect) {
            let painter = painter_for(ui);
            let paint = if self.selected {
                Paint::new(Some(r.secondary_container), r.on_secondary_container, None)
            } else {
                Paint::new(None, r.on_surface, None)
            };
            let full = CornerRadius::same(t.radius.full);
            let content = paint_row(&painter, t, &response, rect, full, paint, enabled);
            let quiet = match (enabled, self.selected) {
                (false, _) => content,
                (true, true) => r.on_secondary_container,
                (true, false) => r.on_surface_variant,
            };
            // a tile or a symbol leaves the round end less room than bare text does
            let mut x = rect.left()
                + match (self.icon, self.tile) {
                    (Some(_), Some(_)) => 12.0,
                    (Some(_), None) => 10.0,
                    (None, _) => 16.0,
                };
            if let Some(icon) = self.icon {
                let filled = self.selected;
                let slot = match self.tile {
                    Some((fill, on)) => {
                        let tile = Rect::from_min_size(
                            pos2(x, rect.center().y - TILE / 2.0),
                            Vec2::splat(TILE),
                        );
                        // on the selection's own container a tinted tile would vanish
                        let (fill, on) = if self.selected {
                            (r.surface_container_lowest, r.on_surface)
                        } else {
                            (fill, on)
                        };
                        painter.rect_filled(tile, TILE_CORNER, fill);
                        let ink = if enabled { on } else { content };
                        paint_icon(&painter, icon, filled, tile.center(), ROW_ICON, ink);
                        TILE
                    }
                    None => {
                        let at = pos2(x + ROW_ICON / 2.0, rect.center().y);
                        let ink = if self.selected { content } else { quiet };
                        paint_icon(&painter, icon, filled, at, ROW_ICON, ink);
                        ROW_ICON
                    }
                };
                x += slot + if self.tile.is_some() { 12.0 } else { 8.0 };
            }
            let mut right = rect.right() - 12.0;
            if let Some(trailing) = &self.trailing {
                // one letter is a key and takes the monospace face
                let font = if trailing.chars().count() == 1 {
                    key_font(t)
                } else {
                    ts.body_medium.font()
                };
                let galley = one_line(&painter, trailing, font, (right - x) / 2.0);
                right -= galley.size().x;
                let y = rect.center().y - galley.size().y / 2.0;
                painter.galley(pos2(right, y), galley, quiet);
                right -= 8.0;
            }
            let room = right - x;
            let head_font = if self.tile.is_some() {
                ts.title_small.font()
            } else {
                ts.body_medium.font()
            };
            let head = one_line(&painter, &self.headline, head_font, room);
            match &self.supporting {
                Some(supporting) => {
                    let sub = one_line(&painter, supporting, ts.body_small.font(), room);
                    let total = head.size().y + sub.size().y;
                    let top = rect.center().y - total / 2.0;
                    let below = top + head.size().y;
                    let colour = self
                        .supporting_colour
                        .filter(|_| enabled && !self.selected)
                        .unwrap_or(quiet);
                    painter.galley(pos2(x, top), head, content);
                    painter.galley(pos2(x, below), sub, colour);
                }
                None => {
                    let y = rect.center().y - head.size().y / 2.0;
                    painter.galley(pos2(x, y), head, content);
                }
            }
        }
        response
    }
}

/// The tile of a list row, its corner and the symbol of a row.
const TILE: f32 = 40.0;
const TILE_CORNER: u8 = 12;
const ROW_ICON: f32 = 20.0;

/// One of several exclusive choices as an outlined card with a headline, `explain` under it
/// (both wrapped, never cut) and a shortcut letter; the chosen one is on the secondary container with
/// a check, as a segmented button's segment. `name` is what a screen reader says.
pub fn choice_card(
    ui: &mut Ui,
    t: &Tokens,
    headline: &str,
    explain: Option<&str>,
    key: Option<&str>,
    selected: bool,
    name: &str,
) -> Response {
    let r = &t.roles;
    let ts = &t.type_scale;
    let enabled = ui.is_enabled();
    let width = ui.available_width();
    let pad = 16.0;
    let key = key.map(|k| one_line(ui.painter(), k, key_font(t), f32::INFINITY));
    let key_w = key.as_ref().map_or(0.0, |k| k.size().x + 8.0);
    let check_w = if selected {
        t.size.icon_small + 8.0
    } else {
        0.0
    };
    let room = width - 2.0 * pad - key_w - check_w;
    let head = ui.painter().layout(
        headline.to_string(),
        ts.title_small.font(),
        Color32::PLACEHOLDER,
        room,
    );
    let body = explain.map(|text| {
        ui.painter().layout(
            text.to_string(),
            ts.body_small.font(),
            Color32::PLACEHOLDER,
            room,
        )
    });
    let text_h = head.size().y + body.as_ref().map_or(0.0, |b| b.size().y + 2.0);
    let height = (text_h + 2.0 * 10.0).max(t.size.button);
    let (rect, response) =
        ui.allocate_exact_size(vec2(width, height), sense(enabled, Sense::click()));
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, selected, name));
    if ui.is_rect_visible(rect) {
        let painter = painter_for(ui);
        let paint = if selected {
            Paint::new(
                Some(r.secondary_container),
                r.on_secondary_container,
                Some(r.outline),
            )
        } else {
            Paint::new(None, r.on_surface, Some(r.outline))
        };
        let corner = CornerRadius::same(t.radius.card);
        let content = paint_row(&painter, t, &response, rect, corner, paint, enabled);
        let quiet = match (enabled, selected) {
            (true, false) => r.on_surface_variant,
            _ => content,
        };
        let mut x = rect.left() + pad;
        if selected {
            let at = pos2(x + t.size.icon_small / 2.0, rect.center().y);
            paint_icon(&painter, Icon::Check, false, at, t.size.icon_small, content);
            x += check_w;
        }
        let top = rect.center().y - text_h / 2.0;
        let below = top + head.size().y + 2.0;
        painter.galley(pos2(x, top), head, content);
        if let Some(body) = body {
            painter.galley(pos2(x, below), body, quiet);
        }
        if let Some(key) = key {
            let y = rect.center().y - key.size().y / 2.0;
            painter.galley(pos2(rect.right() - pad - key.size().x, y), key, quiet);
        }
    }
    response
}

/// A card inside a pane: surface container, 16 px corners, 16 px inside.
pub fn card(t: &Tokens) -> Frame {
    Frame::new()
        .fill(t.roles.surface_container)
        .corner_radius(t.radius.card)
        .inner_margin(Margin::same(16))
}

/// A note on the secondary container with the info symbol; a long text wraps inside it.
pub fn info_card(ui: &mut Ui, t: &Tokens, text: &str) -> Response {
    let r = &t.roles;
    Frame::new()
        .fill(r.secondary_container)
        .corner_radius(t.radius.card)
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            let font = t.type_scale.body_medium.font();
            icon_text(
                ui,
                (Icon::Info, ROW_ICON),
                r.on_secondary_container,
                font,
                text,
            )
        })
        .inner
}

/// A note on a risk: the warning symbol and the word in the warning tone over `text`, in an
/// outline of that tone.
pub fn warning_card(ui: &mut Ui, t: &Tokens, text: &str) -> Response {
    let r = &t.roles;
    Frame::new()
        .fill(r.surface_container_high)
        .stroke(Stroke::new(1.0, r.warning))
        .corner_radius(t.radius.card)
        .inner_margin(Margin::symmetric(16, 8))
        .show(ui, |ui| {
            let title = t.type_scale.title_small.font();
            // one line high, so the word and the text share it
            let line = ui.fonts_mut(|f| f.row_height(&title));
            ui.spacing_mut().interact_size.y = line;
            ui.horizontal_wrapped(|ui| {
                icon_text(ui, (Icon::Warning, ROW_ICON), r.warning, title, "Warning");
                let font = t.type_scale.body_medium.font();
                let text = egui::RichText::new(text).font(font).color(r.on_surface);
                ui.add(egui::Label::new(text).wrap())
            })
            .inner
        })
        .inner
}

/// A symbol and `text` beside it, wrapped, the symbol in the middle of the first line.
pub fn icon_text(
    ui: &mut Ui,
    (icon, size): (Icon, f32),
    ink: Color32,
    font: FontId,
    text: &str,
) -> Response {
    let line = ui.fonts_mut(|f| f.row_height(&font));
    // the row is as high as its lines, not as a control
    let height = std::mem::replace(&mut ui.spacing_mut().interact_size.y, line);
    let response = ui
        .horizontal_top(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(size, line), Sense::hover());
            paint_icon(ui.painter(), icon, false, rect.center(), size, ink);
            let text = egui::RichText::new(text).font(font).color(ink);
            ui.add(egui::Label::new(text).wrap())
        })
        .inner;
    ui.spacing_mut().interact_size.y = height;
    response
}

/// A field that opens a menu of choices, `selected` on it: as high as a button, with the corner
/// of the text fields. `menu` draws the choices.
pub fn select(
    ui: &mut Ui,
    t: &Tokens,
    id: &str,
    selected: &str,
    width: f32,
    menu: impl FnOnce(&mut Ui),
) -> Response {
    let ink = t.roles.on_surface_variant;
    let height = std::mem::replace(&mut ui.spacing_mut().interact_size.y, t.size.button);
    let response = egui::ComboBox::from_id_salt(id)
        .selected_text(selected)
        .width(width)
        .icon(move |ui, rect, _, _| {
            let at = rect.center();
            paint_icon(ui.painter(), Icon::ArrowDropDown, false, at, 24.0, ink);
        })
        .show_ui(ui, |ui| {
            ui.spacing_mut().interact_size.y = height;
            menu(ui);
        })
        .response;
    ui.spacing_mut().interact_size.y = height;
    response
}

/// The height of a [`progress_bar`].
pub const PROGRESS_HEIGHT: f32 = 4.0;

/// A linear progress bar at `fraction` (0 to 1).
pub fn progress_bar(ui: &mut Ui, t: &Tokens, fraction: f32) -> Response {
    let height = PROGRESS_HEIGHT;
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let fraction = fraction.clamp(0.0, 1.0);
    response.widget_info(|| WidgetInfo::labeled(Role::ProgressIndicator, true, "Progress"));
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_numeric_value(f64::from(fraction) * 100.0);
    });
    if ui.is_rect_visible(rect) {
        let corner = CornerRadius::same(t.radius.full);
        // how far a job got stays plain where the job disables the view
        let painter = painter_for(ui);
        painter.rect_filled(rect, corner, t.roles.secondary_container);
        let done = Rect::from_min_size(rect.min, vec2(rect.width() * fraction, height));
        painter.rect_filled(done, corner, t.roles.primary);
    }
    response
}

/// The height of a [`mark`], and the room beside its text.
const MARK_HEIGHT: f32 = 20.0;
const MARK_PAD: f32 = 6.0;

/// The width a [`mark`] of `text` takes.
pub fn mark_width(ui: &Ui, t: &Tokens, text: &str) -> f32 {
    let font = t.type_scale.label_small.font();
    one_line(ui.painter(), text, font, f32::INFINITY).size().x + 2.0 * MARK_PAD
}

/// A [`mark`]'s ground: a container, or an outline of that colour.
#[derive(Debug, Clone, Copy)]
pub enum MarkGround {
    Filled(Color32),
    Outlined(Color32),
}

/// A small status mark or kind tag with its right end at `right`: `text` in `on` on `ground`.
pub fn mark(
    ui: &Ui,
    t: &Tokens,
    id: egui::Id,
    right: egui::Pos2,
    text: &str,
    ground: MarkGround,
    on: Color32,
) -> Response {
    let font = t.type_scale.label_small.font();
    let galley = one_line(ui.painter(), text, font, f32::INFINITY);
    let size = vec2(galley.size().x + 2.0 * MARK_PAD, MARK_HEIGHT);
    let rect = Rect::from_min_size(pos2(right.x - size.x, right.y - size.y / 2.0), size);
    let response = ui.interact(rect, id, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, ui.is_enabled(), text));
    if ui.is_rect_visible(rect) {
        let corner = CornerRadius::same(t.radius.chip);
        match ground {
            MarkGround::Filled(fill) => ui.painter().rect_filled(rect, corner, fill),
            MarkGround::Outlined(edge) => {
                let edge = Stroke::new(1.0, edge);
                ui.painter()
                    .rect_stroke(rect, corner, edge, StrokeKind::Inside)
            }
        };
        ui.painter()
            .galley(rect.center() - galley.size() / 2.0, galley, on);
    }
    response
}

/// Paints the pill of a tree's row, fully rounded, selected on the secondary container, with its
/// state layer and the focus ring inside; returns the colour its content takes.
pub(crate) fn paint_tree_row(
    ui: &Ui,
    t: &Tokens,
    response: &Response,
    rect: Rect,
    selected: bool,
) -> Color32 {
    paint_dense_row(ui, t, response, rect, selected, t.radius.full)
}

/// [`paint_tree_row`] with corners of `radius`.
pub(crate) fn paint_dense_row(
    ui: &Ui,
    t: &Tokens,
    response: &Response,
    rect: Rect,
    selected: bool,
    radius: u8,
) -> Color32 {
    let r = &t.roles;
    let paint = if selected {
        Paint::new(Some(r.secondary_container), r.on_secondary_container, None)
    } else {
        Paint::new(None, r.on_surface, None)
    };
    let corner = CornerRadius::same(radius);
    paint_row(
        &painter_for(ui),
        t,
        response,
        rect,
        corner,
        paint,
        ui.is_enabled(),
    )
}

/// A row of a dense list: one line of `text`, cut with an ellipsis (whole on hover), in `ink`
/// unless it is selected.
pub fn dense_row(
    ui: &mut Ui,
    t: &Tokens,
    text: &str,
    ink: Option<Color32>,
    selected: bool,
) -> Response {
    dense_row_with(ui, t, text, None, ink, selected)
}

/// [`dense_row`] with a quiet `trailing` text at its end, which its name ends with too.
pub fn dense_row_with(
    ui: &mut Ui,
    t: &Tokens,
    text: &str,
    trailing: Option<&str>,
    ink: Option<Color32>,
    selected: bool,
) -> Response {
    let enabled = ui.is_enabled();
    let size = vec2(ui.available_width().max(64.0), t.size.tree_row);
    let (rect, response) = ui.allocate_exact_size(size, sense(enabled, Sense::click()));
    response.widget_info(|| match trailing {
        Some(end) => WidgetInfo::selected(Role::Button, enabled, selected, format!("{text} {end}")),
        None => WidgetInfo::selected(Role::Button, enabled, selected, text),
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let content = paint_tree_row(ui, t, &response, rect, selected);
    let ink = match ink {
        Some(ink) if enabled && !selected => ink,
        _ => content,
    };
    let painter = painter_for(ui);
    let mut room = rect.width() - 24.0;
    if let Some(end) = trailing {
        let galley = one_line(&painter, end, key_font(t), f32::INFINITY);
        let quiet = if enabled && !selected {
            t.roles.on_surface_variant
        } else {
            content
        };
        let size = galley.size();
        let at = pos2(rect.right() - 12.0 - size.x, rect.center().y - size.y / 2.0);
        painter.galley(at, galley, quiet);
        room -= size.x + 8.0;
    }
    let font = t.type_scale.body_medium.font();
    let galley = one_line(&painter, text, font, room);
    let at = pos2(rect.left() + 12.0, rect.center().y - galley.size().y / 2.0);
    let elided = galley.elided;
    painter.galley(at, galley, ink);
    if elided {
        response.on_hover_text(text)
    } else {
        response
    }
}

/// The focus ring of a control drawn by a view itself, inside `rect`.
pub(crate) fn inner_focus_ring(ui: &Ui, t: &Tokens, rect: Rect, corner: u8) {
    let inner = rect.shrink(t.size.focus_ring + t.size.focus_gap);
    focus_ring(ui.painter(), t, inner, CornerRadius::same(corner));
}

/// A row of tabs over a divider; returns a newly chosen tab.
pub fn tabs(ui: &mut Ui, t: &Tokens, labels: &[&str], current: &mut usize) -> Option<usize> {
    let r = &t.roles;
    let enabled = ui.is_enabled();
    let width = ui.available_width();
    let each = width / labels.len().max(1) as f32;
    let mut chosen = None;
    let (row, _) = ui.allocate_exact_size(vec2(width, t.size.tab), Sense::hover());
    let painter = painter_for(ui);
    for (i, label) in labels.iter().enumerate() {
        let rect = Rect::from_min_size(
            pos2(row.left() + i as f32 * each, row.top()),
            vec2(each, t.size.tab),
        );
        let response = ui.interact(
            rect,
            ui.scope_id().with(("tab", i)),
            sense(enabled, Sense::click()),
        );
        let selected = *current == i;
        response.widget_info(|| WidgetInfo::selected(Role::Tab, enabled, selected, *label));
        let content = match (enabled, selected) {
            (false, _) => r.on_surface.gamma_multiply(DISABLED_CONTENT),
            (true, true) => r.primary,
            (true, false) => r.on_surface_variant,
        };
        if enabled
            && let Some(layer) = state_layer(
                content,
                response.hovered(),
                response.is_pointer_button_down_on(),
            )
        {
            painter.rect_filled(rect, 0, layer);
        }
        let galley = painter.layout_no_wrap(
            label.to_string(),
            t.type_scale.title_small.font(),
            Color32::PLACEHOLDER,
        );
        let text_w = galley.size().x;
        painter.galley(rect.center() - galley.size() / 2.0, galley, content);
        if selected {
            let indicator = Rect::from_center_size(
                pos2(rect.center().x, rect.bottom() - 1.5),
                vec2(text_w.max(24.0), 3.0),
            );
            let top = CornerRadius {
                nw: 3,
                ne: 3,
                sw: 0,
                se: 0,
            };
            painter.rect_filled(indicator, top, content);
        }
        if enabled && response.has_focus() {
            let inner = rect.shrink(t.size.focus_ring + t.size.focus_gap);
            focus_ring(&painter, t, inner, CornerRadius::same(8));
        }
        if response.clicked() && !selected {
            *current = i;
            chosen = Some(i);
        }
    }
    painter.hline(
        row.x_range(),
        row.bottom(),
        Stroke::new(1.0, r.outline_variant),
    );
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::{DISABLED_CONTAINER, DISABLED_CONTENT};
    use egui::Theme;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    const THEMES: [Theme; 2] = [Theme::Light, Theme::Dark];

    /// What a test widget changed: activations counted, and the values the stateful ones hold.
    #[derive(Default)]
    struct Probe {
        activated: usize,
        on: bool,
        value: f32,
        choice: usize,
        text: String,
    }

    type Draw = fn(&mut Ui, &Tokens, bool, &mut Probe);

    /// The widget drawn by `draw` (enabled or not) in `theme`; the first Tab goes to it.
    fn harness(theme: Theme, enabled: bool, draw: Draw) -> Harness<'static, Probe> {
        let mut h = Harness::builder()
            .with_size(egui::vec2(500.0, 300.0))
            .with_context_setup(move |ctx| {
                crate::theme::install_fonts(ctx, false);
                crate::theme::apply(ctx, crate::look::DEFAULT_SEED, theme.into());
            })
            .build_ui_state(
                move |ui, probe: &mut Probe| {
                    let t = crate::look::of(ui);
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        ui.add_space(16.0);
                        ui.vertical(|ui| draw(ui, &t, enabled, probe));
                    });
                },
                Probe {
                    choice: 1,
                    ..Probe::default()
                },
            );
        // the harness starts in its own theme
        h.ctx.set_theme(theme);
        h.run_steps(2);
        h.run();
        h
    }

    fn tokens(theme: Theme) -> Tokens {
        crate::look::tokens(crate::look::DEFAULT_SEED, theme)
    }

    /// Whether a 2 px ring in primary is drawn on `rect`.
    fn ring_around(h: &Harness<'static, Probe>, rect: egui::Rect, theme: Theme) -> bool {
        let primary = tokens(theme).roles.primary;
        fn walk(s: &egui::epaint::Shape, out: &mut Vec<egui::epaint::RectShape>) {
            match s {
                egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                egui::epaint::Shape::Rect(r) => out.push(r.clone()),
                _ => {}
            }
        }
        let mut rects = Vec::new();
        h.output()
            .shapes
            .iter()
            .for_each(|s| walk(&s.shape, &mut rects));
        // around the control, or around its handle or track (slider, switch)
        rects
            .iter()
            .any(|r| r.stroke.width == 2.0 && r.stroke.color == primary && r.rect.intersects(rect))
    }

    /// Checks one widget in both themes: a click and the keyboard activate it, keyboard focus
    /// shows the ring, and disabled it draws at 38 % and does nothing.
    fn check(label: &str, draw: Draw, keyboard: egui::Key) {
        for theme in THEMES {
            // a click
            let mut h = harness(theme, true, draw);
            h.get_by_label(label).click();
            h.run();
            assert_eq!(h.state().activated, 1, "{label} {theme:?}: click");
            let rect = h.get_by_label(label).rect();
            assert!(
                !ring_around(&h, rect, theme),
                "{label} {theme:?}: a ring after a pointer click"
            );
            // the keyboard: Tab to it, then its key
            let mut h = harness(theme, true, draw);
            h.key_press(egui::Key::Tab);
            h.run();
            let rect = h.get_by_label(label).rect();
            assert!(
                ring_around(&h, rect, theme),
                "{label} {theme:?}: no focus ring"
            );
            h.key_press(keyboard);
            h.run();
            assert_eq!(h.state().activated, 1, "{label} {theme:?}: keyboard");
            // no ring without keyboard focus
            let h = harness(theme, true, draw);
            let rect = h.get_by_label(label).rect();
            assert!(!ring_around(&h, rect, theme), "{label} {theme:?}: ring");
            // disabled
            let mut h = harness(theme, false, draw);
            let colours = crate::ui::tests::painted_colours(&h.output().shapes);
            let on = tokens(theme).roles.on_surface;
            assert!(
                colours.contains(&on.gamma_multiply(DISABLED_CONTENT)),
                "{label} {theme:?}: no 38 % content in {colours:?}"
            );
            h.get_by_label(label).click();
            h.run();
            assert_eq!(h.state().activated, 0, "{label} {theme:?}: disabled click");
        }
    }

    fn counted(probe: &mut Probe, response: Response) {
        if response.clicked() {
            probe.activated += 1;
        }
    }

    #[test]
    fn filled_button() {
        check(
            "Build",
            |ui, t, on, p| counted(p, ui.add(filled(t, "Build").enabled(on))),
            egui::Key::Enter,
        );
    }

    #[test]
    fn tonal_button() {
        check(
            "Unpack",
            |ui, t, on, p| counted(p, ui.add(tonal(t, "Unpack").enabled(on))),
            egui::Key::Space,
        );
    }

    #[test]
    fn outlined_button() {
        check(
            "Send",
            |ui, t, on, p| counted(p, ui.add(outlined(t, "Send").icon(Icon::Send).enabled(on))),
            egui::Key::Enter,
        );
    }

    #[test]
    fn text_button() {
        check(
            "Cancel",
            |ui, t, on, p| counted(p, ui.add(text(t, "Cancel").enabled(on))),
            egui::Key::Enter,
        );
    }

    #[test]
    fn large_action_button() {
        check(
            "Build for the emulator",
            |ui, t, on, p| {
                counted(
                    p,
                    ui.add(large_action(t, "Build for the emulator").enabled(on)),
                )
            },
            egui::Key::Enter,
        );
    }

    #[test]
    fn icon_button_() {
        check(
            "Settings",
            |ui, t, on, p| {
                counted(
                    p,
                    ui.add(icon_button(t, Icon::Settings, "Settings").enabled(on)),
                )
            },
            egui::Key::Enter,
        );
    }

    #[test]
    fn assist_chip() {
        check(
            "Open in Ghidra",
            |ui, t, on, p| counted(p, ui.add(chip(t, "Open in Ghidra").enabled(on))),
            egui::Key::Enter,
        );
    }

    #[test]
    fn filter_chip_toggles() {
        check(
            "Only changes",
            |ui, t, on, p| {
                let r = ui.add(filter_chip(t, "Only changes", p.on).enabled(on));
                if r.clicked() {
                    p.on = !p.on;
                    p.activated += 1;
                }
            },
            egui::Key::Enter,
        );
    }

    #[test]
    fn segmented_button() {
        check(
            "Console",
            |ui, t, on, p| {
                ui.add_enabled_ui(on, |ui| {
                    let choices = [(0, "Console"), (1, "Emulator"), (2, "Game card")];
                    if segmented(ui, t, &choices, &mut p.choice).is_some() {
                        p.activated += 1;
                    }
                });
            },
            egui::Key::Enter,
        );
    }

    #[test]
    fn switch_flips() {
        check(
            "Loop",
            |ui, t, on, p| {
                ui.add_enabled_ui(on, |ui| {
                    if switch(ui, t, &mut p.on, "Loop").changed() {
                        p.activated += 1;
                    }
                });
            },
            egui::Key::Space,
        );
    }

    #[test]
    fn the_slider_keeps_focus_on_its_arrow_keys() {
        for theme in THEMES {
            // a button beside the slider: an arrow key that left the slider would move there
            let mut h = harness(theme, true, |ui, t, _, p| {
                ui.horizontal(|ui| {
                    slider(ui, t, &mut p.value, 0.0..=1.0, "Volume");
                    ui.add(filled(t, "Next"));
                });
            });
            h.key_press(egui::Key::Tab);
            h.run();
            for _ in 0..2 {
                h.key_press(egui::Key::ArrowRight);
                h.run();
            }
            assert!(
                (h.state().value - 0.02).abs() < 1e-4,
                "{theme:?}: {}",
                h.state().value
            );
            let slider = h.get_by_label("Volume");
            assert!(slider.is_focused(), "{theme:?}: the slider lost focus");
        }
    }

    #[test]
    fn slider_keys_steps_and_mapping() {
        fn after_a_key(f: fn(&mut Ui, &Tokens, bool, &mut Probe), from: f32) -> f32 {
            let mut h = harness(THEMES[0], true, f);
            h.state_mut().value = from;
            h.key_press(egui::Key::Tab);
            h.run();
            assert_eq!(h.state().value, from, "drawing alone changes nothing");
            h.key_press(egui::Key::ArrowRight);
            h.run();
            h.state().value
        }
        let zoom = |ui: &mut Ui, t: &Tokens, _: bool, p: &mut Probe| {
            let slider = Slider::new(t, 1.0..=8.0, "S").step(1.0);
            slider.show_with_value(ui, &mut p.value);
        };
        assert_eq!(after_a_key(zoom, 2.0), 3.0);
        // a fractional end is reached, not passed
        let frame = |ui: &mut Ui, t: &Tokens, _: bool, p: &mut Probe| {
            let slider = Slider::new(t, 0.0..=10.4, "S").step(1.0);
            slider.show_with_value(ui, &mut p.value);
        };
        assert_eq!(after_a_key(frame, 9.0), 10.0);
        assert_eq!(after_a_key(frame, 10.0), 10.4);
        // a logarithmic one moves by a share of the value
        let log = |ui: &mut Ui, t: &Tokens, _: bool, p: &mut Probe| {
            let slider = Slider::new(t, 2.0..=64.0, "S").logarithmic();
            slider.show_with_value(ui, &mut p.value);
        };
        let moved = after_a_key(log, 16.0);
        assert!(moved > 16.5 && moved < 17.1, "{moved}");
    }

    #[test]
    fn a_logarithmic_slider_has_its_geometric_middle_in_the_middle() {
        let mut h = harness(THEMES[0], true, |ui, t, _, p| {
            Slider::new(t, 2.0..=32.0, "S")
                .logarithmic()
                .show(ui, &mut p.value);
        });
        let at = h.get_by_label("S").rect().center();
        h.hover_at(at);
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            h.run();
        }
        assert!((h.state().value - 8.0).abs() < 0.2, "{}", h.state().value);
    }

    #[test]
    fn a_chips_trailing_symbol_lies_after_its_label() {
        let h = harness(THEMES[0], true, |ui, t, _, _| {
            ui.add(chip(t, "Size").trailing_icon(Icon::ArrowDropDown));
        });
        let arrow = Icon::ArrowDropDown.code_point().to_string();
        let x = |text: &str| {
            h.output()
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(g) if g.galley.text() == text => Some(g.pos.x),
                    _ => None,
                })
                .unwrap()
        };
        assert!(x(&arrow) > x("Size"));
        assert!(x(&arrow) < h.get_by_label("Size").rect().right());
    }

    #[test]
    fn slider_moves() {
        check(
            "Volume",
            |ui, t, on, p| {
                ui.add_enabled_ui(on, |ui| {
                    if slider(ui, t, &mut p.value, 0.0..=1.0, "Volume").changed() {
                        p.activated += 1;
                    }
                });
            },
            egui::Key::ArrowRight,
        );
    }

    #[test]
    fn list_row_() {
        check(
            "Tomodachi Life",
            |ui, t, on, p| {
                let row = list_row(t, "Tomodachi Life")
                    .supporting("Game, v2.3.0")
                    .icon(Icon::SportsEsports)
                    .selected(p.on)
                    .enabled(on);
                counted(p, ui.add(row));
            },
            egui::Key::Enter,
        );
    }

    #[test]
    fn tabs_() {
        check(
            "Editor",
            |ui, t, on, p| {
                ui.add_enabled_ui(on, |ui| {
                    if tabs(ui, t, &["Editor", "Messages", "Source"], &mut p.choice).is_some() {
                        p.activated += 1;
                    }
                });
            },
            egui::Key::Enter,
        );
    }

    #[test]
    fn search_pill_takes_text() {
        for theme in THEMES {
            let draw: Draw = |ui, t, on, p| {
                ui.add_enabled_ui(on, |ui| {
                    search_pill(
                        ui,
                        t,
                        &mut p.text,
                        "Search titles",
                        Some(shortcut!("", " K")),
                    );
                });
            };
            // a pointer click focuses the field but shows no ring
            let mut h = harness(theme, true, draw);
            h.get_by_label("Search titles").click();
            h.run();
            assert!(h.get_by_label("Search titles").is_focused());
            let field = h.get_by_label("Search titles").rect();
            assert!(
                !ring_around(&h, field, theme),
                "{theme:?}: ring after a click"
            );
            let mut h = harness(theme, true, draw);
            h.key_press(egui::Key::Tab);
            h.run();
            let field = h.get_by_label("Search titles").rect();
            assert!(field.height() <= 48.0);
            assert!(ring_around(&h, field, theme), "{theme:?}: no ring");
            h.get_by_label("Search titles").type_text("acnl");
            h.run();
            assert_eq!(h.state().text, "acnl");
            assert!(h.query_by_label(shortcut!("", " K")).is_some());
            let h = harness(theme, false, draw);
            let colours = crate::ui::tests::painted_colours(&h.output().shapes);
            let on = tokens(theme).roles.on_surface;
            assert!(colours.contains(&on.gamma_multiply(DISABLED_CONTAINER)));
        }
    }

    #[test]
    fn the_pill_is_48_high_on_surface_container_high() {
        for theme in THEMES {
            let draw: Draw = |ui, t, _, p| {
                search_pill(ui, t, &mut p.text, "Search titles", None);
            };
            let h = harness(theme, true, draw);
            let high = tokens(theme).roles.surface_container_high;
            let pill = crate::ui::tests::painted_rects(&h.output().shapes)
                .into_iter()
                .find(|(_, fill)| *fill == high)
                .expect("the pill")
                .0;
            assert_eq!(pill.height(), 48.0, "{theme:?}");
        }
    }

    #[test]
    fn sizes_and_fills_are_material_3() {
        for theme in THEMES {
            let t = tokens(theme);
            let r = t.roles;
            for (draw, height, fill) in [
                (
                    (|ui, t, _, _| {
                        ui.add(filled(t, "A"));
                    }) as Draw,
                    40.0,
                    r.primary,
                ),
                (
                    |ui, t, _, _| {
                        ui.add(tonal(t, "A"));
                    },
                    40.0,
                    r.secondary_container,
                ),
                (
                    |ui, t, _, _| {
                        ui.add(large_action(t, "A"));
                    },
                    56.0,
                    r.primary,
                ),
                (
                    |ui, t, _, _| {
                        ui.add(filter_chip(t, "A", true));
                    },
                    32.0,
                    r.secondary_container,
                ),
                (
                    |ui, t, _, _| {
                        ui.add(list_row(t, "A").selected(true));
                    },
                    40.0,
                    r.secondary_container,
                ),
            ] {
                let h = harness(theme, true, draw);
                let rects = crate::ui::tests::painted_rects(&h.output().shapes);
                let found = rects
                    .iter()
                    .any(|(rect, f)| *f == fill && (rect.height() - height).abs() < 0.01);
                assert!(
                    found,
                    "{theme:?}: no {height} px control in {fill:?}: {rects:?}"
                );
            }
            // a disabled filled button: its container at 12 %
            let h = harness(theme, false, |ui, t, on, _| {
                ui.add(filled(t, "A").enabled(on));
            });
            let disabled = r.on_surface.gamma_multiply(DISABLED_CONTAINER);
            let rects = crate::ui::tests::painted_rects(&h.output().shapes);
            assert!(rects.iter().any(|(_, f)| *f == disabled), "{theme:?}");
            // a card
            let c = card(&t);
            assert_eq!(c.fill, r.surface_container);
            assert_eq!(c.corner_radius, egui::CornerRadius::same(16));
        }
    }

    #[test]
    fn choice_card_() {
        check(
            "Console",
            |ui, t, enabled, probe| {
                ui.add_enabled_ui(enabled, |ui| {
                    ui.set_width(200.0);
                    let on = probe.choice == 0;
                    let r = choice_card(ui, t, "Console", Some("A CIA"), None, on, "Console");
                    counted(probe, r);
                });
            },
            egui::Key::Space,
        );
    }

    #[test]
    fn a_choice_wraps_and_a_full_width_action_keeps_its_whole_label() {
        for theme in THEMES {
            let h = harness(theme, true, |ui, t, _, _| {
                ui.set_width(160.0);
                let name = "As a mod (LayeredFS)";
                choice_card(ui, t, name, Some("Only the files"), Some("M"), false, name);
                let build = large_action(t, "Build, for the emulator").icon(Icon::Send);
                ui.add(build.full_width().trailing("B").name("Build (B)"));
            });
            let mut seen = 0;
            for s in &h.output().shapes {
                if let egui::epaint::Shape::Text(text) = &s.shape {
                    assert!(!text.galley.elided, "{theme:?} {}", text.galley.text());
                    seen += 1;
                }
            }
            // headline, explanation, key; symbol, label, key
            assert_eq!(seen, 6);
            let mod_card = h.get_by_label("As a mod (LayeredFS)").rect();
            assert!(mod_card.height() > 56.0 && mod_card.width() <= 160.5);
            let action = h.get_by_label("Build (B)").rect();
            assert_eq!((action.width(), action.height()), (160.0, 56.0));
        }
    }

    #[test]
    fn a_full_width_button_centres_its_symbol_and_label() {
        let h = harness(Theme::Light, true, |ui, t, _, _| {
            ui.set_width(300.0);
            let send = outlined(t, "Send to 3DS").icon(Icon::Send);
            ui.add(send.full_width().trailing("T"));
        });
        let button = h.get_by_label("Send to 3DS").rect();
        let texts: Vec<egui::Rect> = h
            .output()
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::Text(t) if t.galley.text() != "T" => {
                    Some(t.galley.rect.translate(t.pos.to_vec2()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(texts.len(), 2);
        let group = texts[0].union(texts[1]);
        assert!(
            (group.center().x - button.center().x).abs() < 1.5,
            "{group:?}"
        );
    }

    #[test]
    fn a_button_knows_its_width() {
        for draw in [
            (|ui, t, _, _| {
                let b = || chip(t, "Keys ready").icon(Icon::Key);
                let width = b().width(ui);
                assert_eq!(ui.add(b()).rect.width(), width);
            }) as Draw,
            |ui, t, _, _| {
                let b = || filled(t, "Build");
                let width = b().width(ui);
                assert_eq!(ui.add(b()).rect.width(), width);
            },
        ] {
            harness(Theme::Light, true, draw);
        }
    }

    #[test]
    fn a_press_on_the_search_symbol_goes_to_the_field() {
        let mut h = harness(Theme::Light, true, |ui, t, _, probe| {
            ui.set_width(400.0);
            search_pill(ui, t, &mut probe.text, "Search titles", None);
        });
        let field = h.get_by_label("Search titles").rect();
        let at = pos2(field.left() - 24.0, field.center().y);
        for pressed in [true, false] {
            h.input_mut().events.push(egui::Event::PointerMoved(at));
            h.input_mut().events.push(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            });
            h.step();
        }
        h.run();
        assert!(h.get_by_label("Search titles").is_focused());
        // the press focused it, so no keyboard ring shows
        let pill = h.get_by_label("Search titles").rect();
        assert!(!ring_around(&h, pill, Theme::Light));
    }

    #[test]
    fn the_focus_ring_shows_on_the_containers_it_lies_on() {
        for (name, seed) in crate::scheme::SEEDS {
            for theme in THEMES {
                let r = crate::look::tokens(seed, theme).roles;
                // and on the explanation's close button, on the tertiary container
                for under in [r.secondary_container, r.tertiary_container] {
                    let ratio = crate::look::contrast(r.primary, under);
                    assert!(ratio >= 3.0, "{name} {theme:?}: {ratio}");
                }
            }
        }
    }

    #[test]
    fn the_chosen_segment_shows_a_check_and_its_container() {
        for theme in THEMES {
            let h = harness(theme, true, |ui, t, _, p| {
                let choices = [(0, "Console"), (1, "Emulator")];
                segmented(ui, t, &choices, &mut p.choice);
            });
            let r = tokens(theme).roles;
            let colours = crate::ui::tests::painted_colours(&h.output().shapes);
            assert!(colours.contains(&r.secondary_container));
            assert!(colours.contains(&r.on_secondary_container));
            let check = Icon::Check.code_point().to_string();
            let texts = crate::ui::tests::painted_texts(&h.output().shapes);
            assert_eq!(
                texts.iter().filter(|t| **t == check).count(),
                1,
                "{texts:?}"
            );
        }
    }

    #[test]
    fn the_progress_bar_fills_its_share() {
        for theme in THEMES {
            let h = harness(theme, true, |ui, t, _, _| {
                progress_bar(ui, t, 0.25);
            });
            let t = tokens(theme);
            let bar = h
                .get_by_role_and_label(egui::accesskit::Role::ProgressIndicator, "Progress")
                .rect();
            let width = |fill| {
                h.output()
                    .shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        egui::epaint::Shape::Rect(r) if r.fill == fill => Some(r.rect.width()),
                        _ => None,
                    })
                    .expect("drawn")
            };
            assert_eq!(width(t.roles.secondary_container), bar.width());
            assert!((width(t.roles.primary) - bar.width() / 4.0).abs() < 0.5);
        }
    }

    #[test]
    fn an_info_card_wraps_on_the_secondary_container() {
        for theme in THEMES {
            let h = harness(theme, true, |ui, t, _, _| {
                ui.set_max_width(200.0);
                info_card(
                    ui,
                    t,
                    "A long note that does not fit on one line of its card",
                );
            });
            let note = h.get_by_label_contains("A long note").rect();
            assert!(note.height() > 25.0, "wrapped: {note:?}");
            // one line lies in the middle of its card
            let one = harness(theme, true, |ui, t, _, _| {
                info_card(ui, t, "Short");
            });
            let line = one.get_by_label("Short").rect();
            let fill = tokens(theme).roles.secondary_container;
            let card = one
                .output()
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::epaint::Shape::Rect(r) if r.fill == fill => Some(r.rect),
                    _ => None,
                })
                .expect("its card");
            assert!(
                (line.center().y - card.center().y).abs() < 1.0,
                "{line:?} {card:?}"
            );
            let container = tokens(theme).roles.secondary_container;
            assert!(h.output().shapes.iter().any(|s| match &s.shape {
                egui::epaint::Shape::Rect(r) => r.fill == container && r.rect.contains_rect(note),
                _ => false,
            }));
        }
    }
}
