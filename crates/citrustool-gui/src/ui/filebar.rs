//! The bar above the file view's middle: the way back to the path, the three steps (step 2
//! active), the open file's path, its tool with the Simple/Expert switch, and "?".

use eframe::egui::{self, Align, FontFamily, FontId, Layout, RichText, Ui};

use super::{outlined, palette, segmented};
use crate::state::GuiState;
use citrustool::front::path::View;

/// The bar of the open file view.
pub(super) fn bar(ui: &mut Ui, state: &mut GuiState) {
    let p = palette(ui);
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
    let mut back = false;
    ui.horizontal(|ui| {
        ui.set_min_height(ui.spacing().interact_size.y);
        // small text at a button's normal height (small alone drops the vertical padding)
        let tall = egui::vec2(0.0, ui.spacing().interact_size.y);
        if ui
            .add(outlined(&p, "Back to the path").small().min_size(tall))
            .on_hover_text("Esc")
            .clicked()
        {
            back = true;
        }
        ui.add_space(8.0);
        // the path's steps; the file view belongs to step 2
        for n in 1..=3 {
            let on = n == 2;
            let chip = ui.add(egui::Button::selectable(
                on,
                RichText::new(n.to_string()).small(),
            ));
            let name = format!("Step {n}");
            chip.widget_info(|| {
                egui::WidgetInfo::selected(egui::accesskit::Role::Button, true, on, &name)
            });
            if chip.on_hover_text("Back to the path").clicked() {
                back = true;
            }
        }
        ui.add_space(8.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let help = ui
                .add_enabled(shown.is_some(), outlined(&p, "?").small().min_size(tall))
                .on_hover_text("What this view does");
            help.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::accesskit::Role::Button,
                    shown.is_some(),
                    "Explain this view",
                )
            });
            if let Some(view) = shown {
                explain(&help, &p, view, open.expert);
            }
            if let Some((kind, tool)) = mode {
                let expert = open.expert;
                let can = expert || tool.is_some();
                // the switch keeps its own left-to-right order inside the right-to-left row
                let font = egui::TextStyle::Button.resolve(ui.style());
                let pad = 2.0 * ui.spacing().button_padding.x;
                let width: f32 = ["Simple", "Expert"]
                    .iter()
                    .map(|t| {
                        ui.painter()
                            .layout_no_wrap((*t).to_string(), font.clone(), p.on_surface)
                            .size()
                            .x
                            + pad
                    })
                    .sum::<f32>()
                    + 8.0;
                let height = ui.spacing().interact_size.y;
                let switch = ui.allocate_ui_with_layout(
                    egui::vec2(width, height),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add_enabled_ui(can, |ui| {
                            segmented(ui, &p, &[(false, "Simple"), (true, "Expert")], Some(expert))
                        })
                        .inner
                    },
                );
                if !can {
                    switch
                        .response
                        .on_hover_text("This file has no expert view yet.");
                }
                match (switch.inner, tool) {
                    (Some(true), Some(tool)) if !expert => super::single::enter_expert(state, tool),
                    (Some(false), _) if expert => super::single::leave_expert(state),
                    _ => {}
                }
                let shown = shown.unwrap_or(kind);
                let mode = if expert { "expert" } else { "simple" };
                ui.label(
                    RichText::new(format!("{}, {mode}", tool_name(shown)))
                        .color(p.on_surface_variant),
                );
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                if let Some(path) = open.path.as_deref() {
                    // cut at the start: the file's name matters most
                    let mono = FontId::new(12.0, FontFamily::Monospace);
                    let glyph = ui.fonts_mut(|f| f.glyph_width(&mono, 'm')).max(1.0);
                    let shown =
                        super::path::ellipsised(path, (ui.available_width() / glyph) as usize);
                    ui.add(egui::Label::new(RichText::new(shown).font(mono)).truncate())
                        .on_hover_text(path);
                }
            });
        });
    });
    if back {
        state.close_files();
    }
}

/// The popup under "?": what the shown view does. Esc or a click outside closes it.
fn explain(help: &egui::Response, p: &super::Palette, view: View, expert: bool) {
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
        ui.label(RichText::new(text.title).strong());
        ui.label(RichText::new(text.body).color(p.on_surface_variant));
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
