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
    let switch_width = widgets::segmented_width(ui, &t, &MODES) + gap;
    let wide = START + TITLE_LEAST + switch_width + t.size.button + gap <= ui.available_width();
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
                // the title comes first, then the tool's label
                let title = match path {
                    Some(path) if wide => title_width(ui, &t, path).max(TITLE_LEAST) + gap,
                    _ => 0.0,
                };
                switch.tool_label(ui, &t, ui.available_width() - title);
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
const TITLE_LEAST: f32 = 140.0;
/// Below this room the tool's label is not drawn.
const LABEL_LEAST: f32 = 60.0;
/// The modes' names on the switch.
const MODES: [&str; 2] = ["Simple", "Expert"];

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

/// The folders a path lies in, as breadcrumbs, and its file's name.
fn crumbs(path: &str) -> (String, &str) {
    let (parent, name) = match path.rfind(['/', ':']) {
        Some(at) => (path[..at].trim_end_matches(':'), &path[at + 1..]),
        None => ("", path),
    };
    (parent.replace("::", "/").replace('/', " / "), name)
}

/// The fonts of the breadcrumbs and of the title.
fn title_fonts(t: &Tokens) -> (FontId, FontId) {
    let ts = &t.type_scale;
    (
        FontId::monospace(ts.body_small.size),
        ts.headline_small.font(),
    )
}

/// The width the title of `path` takes whole.
fn title_width(ui: &Ui, t: &Tokens, path: &str) -> f32 {
    let (crumbs, name) = crumbs(path);
    let (mono, head) = title_fonts(t);
    let width = |text: &str, font| {
        let galley = widgets::one_line(ui.painter(), text, font, f32::INFINITY);
        galley.size().x
    };
    width(&crumbs, mono).max(width(name, head)).ceil()
}

/// The open file: where it lies over its name, which is named by its whole path; both can be
/// selected and copied.
fn title(ui: &mut Ui, t: &Tokens, path: &str) {
    let r = &t.roles;
    let (crumbs, name) = crumbs(path);
    let (mono, head) = title_fonts(t);
    let width = ui.available_width();
    let glyph = ui.fonts_mut(|f| f.glyph_width(&mono, 'm')).max(1.0);
    // the folders are cut at their start: the last ones tell more
    let crumbs = super::path::ellipsised(&crumbs, (width / glyph) as usize);
    let label = |text: RichText| {
        egui::Label::new(text)
            .truncate()
            .show_tooltip_when_elided(false)
    };
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let lines = ui.fonts_mut(|f| f.row_height(&mono) + f.row_height(&head));
        ui.add_space(((HEIGHT - lines) / 2.0).max(0.0));
        let crumbs = RichText::new(crumbs).font(mono).color(r.on_surface_variant);
        ui.add(label(crumbs)).on_hover_text(path);
        let name = RichText::new(name).font(head).color(r.on_surface);
        let name = ui.add(label(name));
        name.widget_info(|| WidgetInfo::labeled(Role::Label, true, path));
        name.on_hover_text(path);
    });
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

    /// The tool's label in at most `room`, cut short there; without enough room only a screen
    /// reader is told.
    fn tool_label(&self, ui: &mut Ui, t: &Tokens, room: f32) {
        let words = self.words();
        let font = t.type_scale.body_small.font();
        let whole = widgets::one_line(ui.painter(), &words, font.clone(), f32::INFINITY);
        let width = whole.size().x.ceil().min(room);
        if width < LABEL_LEAST.min(whole.size().x) {
            let (_, hidden) = ui.allocate_exact_size(egui::vec2(0.0, 1.0), Sense::hover());
            hidden.widget_info(|| WidgetInfo::labeled(Role::Label, true, words.as_str()));
            return;
        }
        let galley = widgets::one_line(ui.painter(), &words, font, width);
        let size = egui::vec2(width, galley.size().y);
        let (rect, label) = ui.allocate_exact_size(size, Sense::hover());
        label.widget_info(|| WidgetInfo::labeled(Role::Label, true, words.as_str()));
        let cut = galley.elided;
        ui.painter()
            .galley(rect.min, galley, t.roles.on_surface_variant);
        if cut {
            label.on_hover_text(words);
        }
    }

    /// The segmented button; the mode chosen, if a new one.
    fn show(&self, ui: &mut Ui, t: &Tokens) -> Option<bool> {
        let can = self.expert || self.tool.is_some();
        // the switch keeps its own left-to-right order inside the right-to-left row
        let choices = [(false, MODES[0]), (true, MODES[1])];
        let size = egui::vec2(widgets::segmented_width(ui, t, &MODES), t.size.button);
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
        View::Score => "Listing",
        View::Video => "Video",
        View::Model => "Model",
        View::Plain => "Plain text",
        View::Course => "Map",
        View::Bytes => "Bytes",
        View::Code => "Code",
    }
}
