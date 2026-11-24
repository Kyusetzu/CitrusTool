//! The bar above the file view's middle: the way back to the path, the three steps (step 2
//! active), the open file's path, its tool with the Simple/Expert switch, and "?".

use eframe::egui::{self, Align, FontId, Layout, RichText, Sense, Ui, WidgetInfo, accesskit::Role};

use crate::icons::Icon;
use crate::look::Tokens;
use crate::state::GuiState;
use crate::widgets;
use citrustool::front::path::View;

/// The bar of the open file view.
pub(super) fn bar(ui: &mut Ui, state: &mut GuiState) {
    let Some(open) = state.open.clone() else {
        return;
    };
    let mode = open
        .path
        .as_deref()
        .map(|path| super::single::mode_at(state, &open.project, path));
    // expert names the tool it shows (a banner's sound is Audio)
    let shown = mode.map(|(kind, tool)| {
        if open.expert {
            super::single::flagged(state, &open.project)
                .or(tool)
                .unwrap_or(kind)
        } else {
            kind
        }
    });
    let t = crate::look::of(ui);
    let switch = mode.map(|(kind, tool)| Switch {
        tool,
        expert: open.expert,
        shown: shown.unwrap_or(kind),
    });
    let mut back = false;
    let mut to = None;
    // in a narrow middle the title and the switch go below
    let gap = ui.spacing().item_spacing.x;
    let switch_width = switch.as_ref().map_or(0.0, |s| s.width(ui, &t) + gap);
    let wide = START + TITLE_LEAST + switch_width + t.size.button <= ui.available_width();
    let path = open.path.as_deref();
    let row = egui::vec2(ui.available_width(), HEIGHT);
    let line = Layout::left_to_right(Align::Center);
    ui.allocate_ui_with_layout(row, line, |ui| {
        ui.set_min_height(HEIGHT);
        back = start(ui, &t);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let help = ui
                .add(
                    widgets::icon_button(&t, Icon::Help, "Explain this view")
                        .enabled(shown.is_some()),
                )
                .on_hover_text("What this view does");
            if let Some(view) = shown {
                explain(&help, &t, view, open.expert);
            }
            if wide && let Some(switch) = &switch {
                to = switch.show(ui, &t);
            }
            if let Some(switch) = &switch {
                switch.tool_label(ui, &t);
            }
            if wide && let Some(path) = path {
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    title(ui, &t, path);
                });
            }
        });
    });
    if !wide && path.is_some() {
        ui.allocate_ui_with_layout(row, line, |ui| {
            ui.set_min_height(HEIGHT);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(switch) = &switch {
                    to = switch.show(ui, &t);
                }
                if let Some(path) = path {
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        title(ui, &t, path);
                    });
                }
            });
        });
    }
    match (to, switch.and_then(|s| s.tool)) {
        (Some(true), Some(tool)) if !open.expert => super::single::enter_expert(state, tool),
        (Some(false), _) if open.expert => super::single::leave_expert(state),
        _ => {}
    }
    if back {
        state.close_files();
    }
}

/// The bar's height, the room of the way back with the steps, and the least the title gets
/// beside the rest.
const HEIGHT: f32 = 48.0;
const START: f32 = 190.0;
const TITLE_LEAST: f32 = 260.0;

/// The way back to the path and the path's three steps; whether to go back.
fn start(ui: &mut Ui, t: &Tokens) -> bool {
    let mut back = ui
        .add(widgets::icon_button(t, Icon::ArrowBack, "Back to the path"))
        .on_hover_text("Back to the path (Esc)")
        .clicked();
    // the path's steps; the file view belongs to step 2
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for n in 1..=3 {
            let step = widgets::filter_chip(t, &n.to_string(), n == 2)
                .without_check()
                .name(&format!("Step {n}"));
            back |= ui.add(step).on_hover_text("Back to the path").clicked();
        }
    });
    ui.add_space(8.0);
    back
}

/// The open file: where it lies over its name, named by its whole path.
fn title(ui: &mut Ui, t: &Tokens, path: &str) {
    let (r, ts) = (&t.roles, &t.type_scale);
    let (parent, name) = match path.rfind(['/', ':']) {
        Some(at) => (path[..at].trim_end_matches(':'), &path[at + 1..]),
        None => ("", path),
    };
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, HEIGHT), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, path));
    let mono = FontId::monospace(ts.body_small.size);
    let glyph = ui.fonts_mut(|f| f.glyph_width(&mono, 'm')).max(1.0);
    // the folders are cut at their start: the last ones tell more
    let crumbs = parent.replace("::", "/").replace('/', " / ");
    let crumbs = super::path::ellipsised(&crumbs, (width / glyph) as usize);
    let crumbs = widgets::one_line(ui.painter(), &crumbs, mono, width);
    let head = widgets::one_line(ui.painter(), name, ts.headline_small.font(), width);
    let top = rect.center().y - (crumbs.size().y + head.size().y) / 2.0;
    let below = top + crumbs.size().y;
    ui.painter()
        .galley(egui::pos2(rect.left(), top), crumbs, r.on_surface_variant);
    ui.painter()
        .galley(egui::pos2(rect.left(), below), head, r.on_surface);
    response.on_hover_text(path);
}

/// The Simple/Expert switch of the open file.
struct Switch {
    /// The tool whose expert view shows the file, if any.
    tool: Option<View>,
    expert: bool,
    shown: View,
}

impl Switch {
    /// The tool and the mode it is in.
    fn words(&self) -> String {
        let mode = if self.expert { "expert" } else { "simple" };
        format!("{}, {mode}", tool_name(self.shown))
    }

    fn tool_label(&self, ui: &mut Ui, t: &Tokens) {
        let text = RichText::new(self.words())
            .font(t.type_scale.body_small.font())
            .color(t.roles.on_surface_variant);
        ui.add(egui::Label::new(text).truncate());
    }

    /// The room of the switch and the tool's label.
    fn width(&self, ui: &Ui, t: &Tokens) -> f32 {
        let font = t.type_scale.body_small.font();
        let label = widgets::one_line(ui.painter(), &self.words(), font, f32::INFINITY);
        let gap = ui.spacing().item_spacing.x;
        widgets::segmented_width(ui, t, &["Simple", "Expert"]) + gap + label.size().x
    }

    /// The segmented button; the mode chosen, if a new one.
    fn show(&self, ui: &mut Ui, t: &Tokens) -> Option<bool> {
        let can = self.expert || self.tool.is_some();
        // the switch keeps its own left-to-right order inside the right-to-left row
        let choices = [(false, "Simple"), (true, "Expert")];
        let size = egui::vec2(
            widgets::segmented_width(ui, t, &["Simple", "Expert"]),
            t.size.button,
        );
        let mut current = self.expert;
        let switch = ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
            // the segments' own height, so the row of them is centred
            ui.spacing_mut().interact_size.y = t.size.button;
            ui.add_enabled_ui(can, |ui| widgets::segmented(ui, t, &choices, &mut current))
                .inner
        });
        if !can {
            switch
                .response
                .on_hover_text("This file has no expert view yet.");
        }
        switch.inner
    }
}

/// The popup under "?": what the shown view does. Esc or a click outside closes it.
fn explain(help: &egui::Response, t: &Tokens, view: View, expert: bool) {
    let text = citrustool::front::path::explain_view(view, expert);
    let popup = egui::Popup::from_toggle_button_response(help)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    // the popup spends its Esc, so the view stays
    if popup.is_open()
        && help
            .ctx
            .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        egui::Popup::close_all(&help.ctx);
        return;
    }
    popup.show(|ui| {
        ui.set_max_width(320.0);
        let (r, ts) = (&t.roles, &t.type_scale);
        ui.label(
            RichText::new(text.title)
                .font(ts.title_small.font())
                .color(r.on_surface),
        );
        ui.label(
            RichText::new(text.body)
                .font(ts.body_medium.font())
                .color(r.on_surface_variant),
        );
    });
}

/// The tool's name in the bar.
pub(super) fn tool_name(view: View) -> &'static str {
    match view {
        View::Text => "Text",
        View::Texture => "Image",
        View::Layout => "Layout",
        View::Audio => "Audio",
        View::Model => "Model",
        View::Plain => "Plain text",
        View::Bytes => "Bytes",
        View::Code => "Code",
    }
}
