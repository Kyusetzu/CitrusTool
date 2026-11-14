//! The bar above the file view's middle: the way back to the path, the three steps (step 2
//! active), the open file's path, its tool with the Simple/Expert switch, and "?".

use eframe::egui::{self, Align, FontFamily, FontId, Layout, RichText, Ui};

use super::{outlined, palette, segmented};
use crate::state::GuiState;
use citrustool::front::path::{View, has_expert};

/// The bar of the open file view.
pub(super) fn bar(ui: &mut Ui, state: &mut GuiState) {
    let p = palette(ui);
    let Some(open) = state.open.clone() else {
        return;
    };
    let view = open
        .path
        .as_deref()
        .map(|path| super::single::tool_of(state, &open.project, path));
    let mut back = false;
    ui.horizontal(|ui| {
        ui.set_min_height(ui.spacing().interact_size.y);
        if ui
            .add(outlined(&p, "Back to the path").small())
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
                .add_enabled(false, outlined(&p, "?").small())
                .on_disabled_hover_text("What this view does");
            help.widget_info(|| {
                egui::WidgetInfo::labeled(egui::accesskit::Role::Button, false, "Explain this view")
            });
            if let (Some(view), Some(path)) = (view, open.path.as_deref()) {
                let can = has_expert(view);
                let expert = can && super::files::expert_open(state, &open.project, path);
                if let Some(open) = state.open.as_mut() {
                    open.expert = expert;
                }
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
                let choice = ui
                    .allocate_ui_with_layout(
                        egui::vec2(width, height),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.add_enabled_ui(can, |ui| {
                                segmented(
                                    ui,
                                    &p,
                                    &[(false, "Simple"), (true, "Expert")],
                                    Some(expert),
                                )
                            })
                            .inner
                        },
                    )
                    .inner;
                match choice {
                    Some(true) => {
                        super::files::open_expert(state, &open.project, path);
                    }
                    Some(false) => super::files::close_expert(state, &open.project, path),
                    None => {}
                }
                let mode = if expert { "expert" } else { "simple" };
                ui.label(
                    RichText::new(format!("{}, {mode}", tool_name(view)))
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

/// The tool's name in the bar.
pub(super) fn tool_name(view: View) -> &'static str {
    match view {
        View::Text => "Text",
        View::Texture => "Texture",
        View::Layout => "Layout",
        View::Audio => "Audio",
        View::Model => "Model",
        View::Plain => "Plain text",
        View::Bytes => "Bytes",
        View::Code => "Code",
    }
}
