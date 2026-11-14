//! Layouts in the Files view and their expert window: the picture, its animations, the panes.

use eframe::egui::{
    self, Color32, FontFamily, RichText, Ui, ViewportBuilder, ViewportClass, ViewportId,
};

use crate::layout::{Background, FRAMES_PER_SECOND, LayoutPane, OpenLayout, Tab};
use crate::state::{GuiState, Status};
use crate::theme::{MEDIUM, Palette};
use citrustool::front::text::count;
use citrustool_texture::layout::PaneKind;

use super::{outlined, palette, segmented};

/// The height the animations and buttons take below the Files pane's picture.
const ROOM_BELOW: f32 = 230.0;

/// The archive's layouts in the Files view's right column. `images`: it has images to show too.
/// Returns false when the pane cannot open.
pub(super) fn pane(
    ui: &mut Ui,
    p: &Palette,
    state: &mut GuiState,
    path: &str,
    images: bool,
) -> bool {
    let Some(pane) = state.layout_pane() else {
        return false;
    };
    pane.choose(path);
    let name = path.rsplit('/').next().unwrap_or(path).to_string();
    if let Some((_, why)) = pane.load_error.clone().filter(|(f, _)| f == path) {
        ui.label(RichText::new(&name).family(FontFamily::Name(MEDIUM.into())));
        ui.label(RichText::new(format!("This layout cannot be read: {why}")).color(p.warn));
        // what else the archive holds still shows
        return if images {
            ui.add_space(6.0);
            super::texture::pane(ui, p, state, path)
        } else {
            true
        };
    }
    let Some(open) = pane.open.as_mut() else {
        return true;
    };
    if images {
        let tabs = [(false, "Layout"), (true, "Images")];
        if let Some(choice) = segmented(ui, p, &tabs, Some(open.show_images)) {
            open.show_images = choice;
        }
        ui.add_space(4.0);
        if open.show_images {
            let go_to = open.go_to_image.take();
            status(ui, p, pane);
            let shown = super::texture::pane(ui, p, state, path);
            if let Some(image) = go_to
                && let Some(open) = state.texture_pane().and_then(|t| t.open.as_mut())
                && let Some(at) = open
                    .images
                    .iter()
                    .position(|(e, _)| e.inner.as_deref().is_some_and(|i| i.ends_with(&image)))
            {
                open.selected = at;
            }
            return shown;
        }
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new(&name).family(FontFamily::Name(MEDIUM.into())));
        ui.label(
            RichText::new(format!(
                "{} · {}",
                count(open.layouts.len(), "layout", "layouts"),
                count(open.anims.len(), "animation", "animations"),
            ))
            .color(p.on_surface_variant),
        );
    });
    ui.add_space(6.0);
    layout_choice(ui, pane);
    let Some(open) = pane.open.as_mut() else {
        return true;
    };
    open.refresh(ui.ctx());
    // what follows has to stay on screen
    let height = (ui.available_height() - ROOM_BELOW).clamp(120.0, 320.0);
    picture(ui, p, open, egui::vec2(ui.available_width(), height), 8.0);
    ui.add_space(4.0);
    animations(ui, p, pane, 96.0);
    ui.add_space(6.0);
    let mut restore = false;
    ui.horizontal(|ui| {
        if ui
            .add(outlined(p, "Expert view…"))
            .on_hover_text("The panes, their outlines, changes and the facts, in its own window (or double-click the file)")
            .clicked()
        {
            pane.expert = true;
        }
        save_buttons(ui, p, pane);
        if pane.open.as_ref().is_some_and(|o| o.changed)
            && ui
                .add(outlined(p, "Restore original"))
                .on_hover_text("Put this file back as unpacked")
                .clicked()
        {
            restore = true;
        }
    });
    if restore {
        pane.restore();
    }
    status(ui, p, pane);
    true
}

fn status(ui: &mut Ui, p: &Palette, pane: &mut LayoutPane) {
    pane.poll_saving();
    if let Some(job) = &pane.saving {
        let done = job.done.load(std::sync::atomic::Ordering::Relaxed);
        ui.horizontal(|ui| {
            ui.label(format!("Saving frame {done} of {}…", job.total));
            if ui.add(outlined(p, "Stop")).clicked() {
                job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        });
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
    }
    let shown = pane.open.as_ref().and_then(|o| o.status.as_ref());
    for line in [pane.saved.as_ref(), shown].into_iter().flatten() {
        match line {
            Status::Info(line) => {
                ui.label(RichText::new(line).color(p.on_surface_variant));
            }
            Status::Error(line) => {
                ui.label(RichText::new(line).color(p.warn));
            }
        }
    }
    if pane.open.as_ref().is_some_and(OpenLayout::unsaved) {
        ui.label(RichText::new("Changes not saved: Expert view, Edit").color(p.warn));
    }
}

fn save_buttons(ui: &mut Ui, p: &Palette, pane: &mut LayoutPane) {
    let Some(open) = pane.open.as_ref() else {
        return;
    };
    let (moving, busy) = (open.anim.is_some(), pane.saving.is_some());
    let mut picture = None;
    let mut animation = None;
    if ui
        .add(outlined(p, "Save picture…"))
        .on_hover_text("Write what is shown as a PNG")
        .clicked()
    {
        picture = rfd::FileDialog::new()
            .add_filter("PNG", &["png"])
            .set_file_name("layout.png")
            .save_file();
    }
    if ui
        .add_enabled(moving && !busy, outlined(p, "Save animation…"))
        .on_hover_text("Write the chosen animation as an animated PNG")
        .on_disabled_hover_text("Choose an animation first")
        .clicked()
    {
        animation = rfd::FileDialog::new()
            .add_filter("Animated PNG", &["png"])
            .set_file_name("layout.png")
            .save_file();
    }
    if let Some(target) = picture {
        pane.save_picture(&target);
    }
    if let Some(target) = animation {
        pane.save_animation(&target);
    }
}

/// The layouts of the archive to choose from, when there are several.
fn layout_choice(ui: &mut Ui, pane: &mut LayoutPane) {
    let Some(open) = pane.open.as_ref() else {
        return;
    };
    if open.layouts.len() < 2 {
        return;
    }
    let short = |l: &str| l.rsplit('/').next().unwrap_or(l).to_string();
    let mut chosen = None;
    egui::ComboBox::new(("layout-choice", &open.path), "Which layout")
        .selected_text(short(&open.layouts[open.chosen]))
        .width((ui.available_width() - 110.0).clamp(120.0, 320.0))
        .height(320.0)
        .show_ui(ui, |ui| {
            for (i, l) in open.layouts.iter().enumerate() {
                if ui.selectable_label(i == open.chosen, short(l)).clicked() {
                    chosen = Some(i);
                }
            }
        });
    if let Some(i) = chosen {
        pane.choose_layout(i);
    }
    ui.add_space(4.0);
}

fn fill_background(ui: &Ui, p: &Palette, rect: egui::Rect, background: Background) {
    match background {
        Background::Checkers => super::texture::checkerboard(ui, p, rect),
        Background::Black => {
            ui.painter().rect_filled(rect, 0.0, Color32::BLACK);
        }
        Background::White => {
            ui.painter().rect_filled(rect, 0.0, Color32::WHITE);
        }
    }
}

/// The picture, fitted to `max`; a click chooses the pane under it.
fn picture(ui: &mut Ui, p: &Palette, open: &mut OpenLayout, max: egui::Vec2, scale: f32) {
    let Some(texture) = open.texture(ui.ctx()) else {
        return;
    };
    let [w, h] = texture.size().map(|v| v as f32);
    let fit = (max.x / w).min(max.y / h).min(scale).max(0.01);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(w * fit, h * fit), egui::Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "The layout's picture"));
    fill_background(ui, p, rect, open.background);
    ui.painter().image(
        texture.id(),
        rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    let to_screen = |c: [f32; 2]| rect.min + egui::vec2(c[0], c[1]) * fit;
    let painter = ui.painter_at(rect);
    let outline = |i: usize, color: Color32, width: f32| {
        if let Some(c) = open.corners.get(i) {
            let [a, b, c_, d] = c.map(to_screen);
            painter.add(egui::Shape::closed_line(
                vec![a, b, d, c_],
                egui::Stroke::new(width, color),
            ));
        }
    };
    for (i, pane) in open.base.panes.iter().enumerate() {
        let show = match pane.kind {
            PaneKind::Bounding => open.bounding,
            PaneKind::Null => false,
            _ => open.outlines,
        };
        if show {
            outline(i, p.outline_variant, 1.0);
        }
    }
    if let Some(i) = open.pane {
        outline(i, p.primary, 2.0);
    }
    let under = |pos: egui::Pos2, drawing: &citrustool_texture::layout_draw::Drawing| {
        let at = (pos - rect.min) / fit;
        drawing.pane_at(at.x.max(0.0) as usize, at.y.max(0.0) as usize)
    };
    if let (Some(pos), Some(drawing)) = (response.hover_pos(), open.drawing.clone())
        && let Some(i) = under(pos, &drawing)
    {
        if let Some(name) = open.base.panes.get(i).map(|n| n.name.clone()) {
            response.clone().on_hover_text_at_pointer(name);
        }
        if response.clicked() {
            open.pane = Some(i);
        }
    }
}

/// The animations, with a filter, and the controls for the chosen one.
fn animations(ui: &mut Ui, p: &Palette, pane: &mut LayoutPane, height: f32) {
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    if open.anims.is_empty() {
        ui.label(RichText::new("This layout has no animations.").color(p.on_surface_variant));
        return;
    }
    let chosen_now = open.anim.as_ref().map(|(i, _)| *i);
    let mut chosen = None;
    if open.anims.len() > 8 {
        ui.add(
            egui::TextEdit::singleline(&mut open.filter)
                .hint_text("Find an animation")
                .desired_width(180.0),
        );
    }
    let filter = open.filter.to_lowercase();
    egui::ScrollArea::vertical()
        .id_salt(("layout-anims", &open.path, open.chosen))
        .max_height(height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            if ui
                .selectable_label(chosen_now.is_none(), "As in the file")
                .clicked()
            {
                chosen = Some(None);
            }
            let others = open.anims.iter().position(|e| e.other);
            for (i, e) in open.anims.iter().enumerate() {
                if !filter.is_empty() && !e.name.to_lowercase().contains(&filter) {
                    continue;
                }
                if others == Some(i) {
                    ui.label(RichText::new("Others").small().color(p.on_surface_variant));
                }
                if ui
                    .selectable_label(chosen_now == Some(i), &e.name)
                    .clicked()
                {
                    chosen = Some(Some(i));
                }
            }
        });
    if let Some(index) = chosen {
        pane.choose_anim(index);
    }
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    if open.anim.is_none() {
        return;
    }
    let end = open.frames();
    ui.horizontal(|ui| {
        if open.playing {
            if ui.add(outlined(p, "Pause")).clicked() {
                open.play(false);
            }
        } else if ui.add(outlined(p, "Play")).clicked() {
            open.play(true);
        }
        if ui
            .add(outlined(p, "<"))
            .on_hover_text("One frame back")
            .clicked()
        {
            open.play(false);
            let frame = open.frame.floor() - 1.0;
            open.set_frame(frame);
        }
        if ui
            .add(outlined(p, ">"))
            .on_hover_text("One frame on")
            .clicked()
        {
            open.play(false);
            let frame = open.frame.floor() + 1.0;
            open.set_frame(frame);
        }
        // whole frames, or a slider that rounds would call each frame played a change
        let mut frame = open.frame.floor();
        if ui
            .add(
                egui::Slider::new(&mut frame, 0.0..=end)
                    .integer()
                    .text("frame"),
            )
            .changed()
        {
            open.play(false);
            open.set_frame(frame);
        }
        ui.checkbox(&mut open.looped, "Loop");
        ui.label(
            RichText::new(format!("{:.1} s", end / FRAMES_PER_SECOND)).color(p.on_surface_variant),
        );
    });
}

/// The expert windows of the projects that have one open.
pub(super) fn windows(ui: &mut Ui, state: &mut GuiState) {
    if !state.layout_panes.iter().any(|t| t.expert) {
        return;
    }
    let p = palette(ui);
    let ctx = ui.ctx().clone();
    for pane in state.layout_panes.iter_mut().filter(|t| t.expert) {
        let Some(name) = pane
            .open
            .as_ref()
            .map(|o| o.path.rsplit('/').next().unwrap_or(&o.path).to_string())
        else {
            pane.expert = false;
            continue;
        };
        let id = ViewportId::from_hash_of(("layout-expert", &pane.project));
        let builder = ViewportBuilder::default()
            .with_title(format!("{name} – CitrusTool Layouts"))
            .with_inner_size([1200.0, 800.0]);
        let close = ctx.show_viewport_immediate(id, builder, |ui, class| {
            let mut close = false;
            if class == ViewportClass::EmbeddedWindow {
                expert(ui, &p, pane, &mut close);
            } else {
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::new()
                            .fill(super::window_fill(&p))
                            .inner_margin(16),
                    )
                    .show(ui, |ui| expert(ui, &p, pane, &mut close));
                close |= ui.ctx().input(|i| i.viewport().close_requested());
            }
            close
        });
        if close {
            pane.expert = false;
        }
    }
}

fn expert(ui: &mut Ui, p: &Palette, pane: &mut LayoutPane, close: &mut bool) {
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let name = open
        .path
        .rsplit('/')
        .next()
        .unwrap_or(&open.path)
        .to_string();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(&name)
                .family(FontFamily::Name(MEDIUM.into()))
                .size(18.0),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add(outlined(p, "Close")).clicked() {
                *close = true;
            }
        });
    });
    ui.add_space(6.0);
    layout_choice(ui, pane);
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    open.refresh(ui.ctx());
    let height = ui.available_height() - 8.0;
    let width = ui.available_width();
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(width * 0.62, height),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                if let Some(open) = pane.open.as_mut() {
                    let max = egui::vec2(ui.available_width(), height - 220.0);
                    picture(ui, p, open, max, open.zoom);
                }
                ui.add_space(6.0);
                animations(ui, p, pane, 120.0);
                ui.add_space(6.0);
                ui.horizontal(|ui| save_buttons(ui, p, pane));
                status(ui, p, pane);
            },
        );
        ui.separator();
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), height),
            egui::Layout::top_down(egui::Align::Min),
            |ui| side(ui, p, pane),
        );
    });
}

fn side(ui: &mut Ui, p: &Palette, pane: &mut LayoutPane) {
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let tabs = [
        (Tab::View, "View"),
        (Tab::Tree, "Tree"),
        (Tab::Edit, "Edit"),
        (Tab::Info, "Info"),
    ];
    if let Some(t) = segmented(ui, p, &tabs, Some(open.tab)) {
        open.tab = t;
    }
    ui.add_space(8.0);
    match open.tab {
        Tab::View => view_tab(ui, open),
        Tab::Tree => tree_tab(ui, p, open),
        Tab::Edit => edit_tab(ui, p, pane),
        Tab::Info => info_tab(ui, p, pane),
    }
}

fn view_tab(ui: &mut Ui, open: &mut OpenLayout) {
    ui.checkbox(&mut open.outlines, "Outlines of the panes");
    ui.checkbox(&mut open.bounding, "Bounding panes")
        .on_hover_text("Panes the game uses as touch areas; they draw nothing");
    ui.add(
        egui::Slider::new(&mut open.zoom, 1.0..=8.0)
            .text("Zoom")
            .step_by(1.0),
    );
    ui.horizontal(|ui| {
        ui.label("Background");
        ui.selectable_value(&mut open.background, Background::Checkers, "Checkers");
        ui.selectable_value(&mut open.background, Background::Black, "Black");
        ui.selectable_value(&mut open.background, Background::White, "White");
    });
}

fn tree_tab(ui: &mut Ui, p: &Palette, open: &mut OpenLayout) {
    ui.label(RichText::new("Click a pane here or in the picture.").color(p.on_surface_variant));
    let mut depth = vec![0usize; open.base.panes.len()];
    let mut chosen = None;
    egui::ScrollArea::vertical()
        .id_salt("layout-tree")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (i, pane) in open.base.panes.iter().enumerate() {
                depth[i] = pane.parent.filter(|&q| q < i).map_or(0, |q| depth[q] + 1);
                ui.horizontal(|ui| {
                    ui.add_space(depth[i] as f32 * 14.0);
                    let text = format!("{}  {}", pane.name, pane.kind.word());
                    let mut text = RichText::new(text);
                    if !pane.visible {
                        text = text.color(p.on_surface_variant);
                    }
                    if ui.selectable_label(open.pane == Some(i), text).clicked() {
                        chosen = Some(i);
                    }
                });
            }
        });
    if let Some(i) = chosen {
        open.pane = Some(i);
    }
}

fn color_row(ui: &mut Ui, label: &str, color: [u8; 4]) -> Option<[u8; 4]> {
    let mut rgba = color;
    let mut out = None;
    ui.horizontal(|ui| {
        if ui.color_edit_button_srgba_unmultiplied(&mut rgba).changed() {
            out = Some(rgba);
        }
        ui.label(label);
    });
    out
}

fn number(ui: &mut Ui, label: &str, value: f32, speed: f64) -> Option<f32> {
    let mut v = value;
    let mut out = None;
    ui.horizontal(|ui| {
        let name = ui.label(label);
        if ui
            .add(egui::DragValue::new(&mut v).speed(speed))
            .labelled_by(name.id)
            .changed()
        {
            out = Some(v);
        }
    });
    out
}

fn edit_tab(ui: &mut Ui, p: &Palette, pane: &mut LayoutPane) {
    let mut save = false;
    let mut restore = false;
    if let Some(open) = pane.open.as_mut() {
        edit_fields(ui, p, open);
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(open.unsaved(), outlined(p, "Save to project"))
                .on_hover_text("Write the changes into the file; its original is kept")
                .on_disabled_hover_text("Nothing has changed")
                .clicked()
            {
                save = true;
            }
            if ui
                .add_enabled(open.unsaved(), outlined(p, "Discard"))
                .on_hover_text("Forget what is not saved")
                .clicked()
            {
                open.discard();
            }
            if open.changed
                && ui
                    .add(outlined(p, "Restore original"))
                    .on_hover_text("Put this file back as unpacked")
                    .clicked()
            {
                restore = true;
            }
        });
    }
    if save {
        pane.save();
    }
    if restore {
        pane.restore();
    }
}

fn edit_fields(ui: &mut Ui, p: &Palette, open: &mut OpenLayout) {
    let Some(pane) = open.pane.and_then(|i| open.base.panes.get(i)).cloned() else {
        ui.label(
            RichText::new("Click a pane in the picture or the Tree to change it.")
                .color(p.on_surface_variant),
        );
        return;
    };
    ui.label(RichText::new(&pane.name).family(FontFamily::Name(MEDIUM.into())));
    ui.label(RichText::new(pane.kind.word()).color(p.on_surface_variant));
    if open
        .base
        .panes
        .iter()
        .filter(|q| q.name == pane.name)
        .count()
        > 1
    {
        ui.label(
            RichText::new("Another pane has this name, so it cannot be changed by name.")
                .color(p.warn),
        );
        return;
    }
    if open.driven(&pane.name) {
        ui.label(
            RichText::new(
                "The chosen animation drives this pane: while it plays, it overrides these values.",
            )
            .color(p.warn),
        );
    }
    ui.add_space(4.0);
    egui::ScrollArea::vertical()
        .id_salt("layout-edit")
        .max_height(ui.available_height() - 40.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let name = pane.name.clone();
            if let Some(v) = number(ui, "Across", pane.translate[0], 1.0) {
                open.edit_pane(&name, |e| e.x = Some(v));
            }
            if let Some(v) = number(ui, "Up", pane.translate[1], 1.0) {
                open.edit_pane(&name, |e| e.y = Some(v));
            }
            if let Some(v) = number(ui, "Turn", pane.rotate[2], 1.0) {
                open.edit_pane(&name, |e| e.turn = Some(v));
            }
            if let Some(v) = number(ui, "Scale across", pane.scale[0], 0.01) {
                open.edit_pane(&name, |e| e.scale_x = Some(v));
            }
            if let Some(v) = number(ui, "Scale up", pane.scale[1], 0.01) {
                open.edit_pane(&name, |e| e.scale_y = Some(v));
            }
            if let Some(v) = number(ui, "Width", pane.size[0], 1.0) {
                open.edit_pane(&name, |e| e.width = Some(v));
            }
            if let Some(v) = number(ui, "Height", pane.size[1], 1.0) {
                open.edit_pane(&name, |e| e.height = Some(v));
            }
            let mut alpha = pane.alpha;
            if ui
                .add(egui::Slider::new(&mut alpha, 0..=255).text("Opacity"))
                .changed()
            {
                open.edit_pane(&name, |e| e.alpha = Some(alpha));
            }
            let mut visible = pane.visible;
            if ui.checkbox(&mut visible, "Visible").changed() {
                open.edit_pane(&name, |e| e.visible = Some(visible));
            }
            let (corners, material): ([[u8; 4]; 4], Option<usize>) = match &pane.kind {
                PaneKind::Picture(s) => (s.colors, Some(s.material)),
                PaneKind::Window(w) => (w.content.colors, Some(w.content.material)),
                PaneKind::Text(t) => ([t.top, t.top, t.bottom, t.bottom], Some(t.material)),
                _ => return,
            };
            ui.add_space(6.0);
            ui.label(RichText::new("Colours").family(FontFamily::Name(MEDIUM.into())));
            let labels: &[(&str, &[usize])] = if matches!(pane.kind, PaneKind::Text(_)) {
                &[("Upper", &[0, 1]), ("Lower", &[2, 3])]
            } else {
                &[
                    ("Top left", &[0]),
                    ("Top right", &[1]),
                    ("Bottom left", &[2]),
                    ("Bottom right", &[3]),
                ]
            };
            for (label, slots) in labels {
                if let Some(c) = color_row(ui, label, corners[slots[0]]) {
                    open.edit_pane(&name, |e| {
                        for &s in *slots {
                            e.colors[s] = Some(c);
                        }
                    });
                }
            }
            let Some(m) = material.and_then(|m| open.base.materials.get(m)).cloned() else {
                return;
            };
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!("Material {}", m.name))
                    .family(FontFamily::Name(MEDIUM.into())),
            );
            if open
                .base
                .materials
                .iter()
                .filter(|x| x.name == m.name)
                .count()
                > 1
            {
                ui.label(
                    RichText::new("Another material has this name, so it cannot be changed.")
                        .color(p.warn),
                );
                return;
            }
            if m.stages.is_empty() {
                if let Some(c) = color_row(ui, "Black", m.black) {
                    open.edit_material(&m.name, 0, c);
                }
                if let Some(c) = color_row(ui, "White", m.colors[0]) {
                    open.edit_material(&m.name, 1, c);
                }
            } else {
                for i in 0..6 {
                    if let Some(c) = color_row(ui, &format!("Constant {}", i + 1), m.colors[i]) {
                        open.edit_material(&m.name, i + 1, c);
                    }
                }
            }
        });
}

fn info_tab(ui: &mut Ui, p: &Palette, pane: &mut LayoutPane) {
    let mut again = false;
    if let Some(open) = pane.open.as_mut() {
        ui.label(format!("Canvas {}×{}", open.base.width, open.base.height));
        ui.label(count(open.base.panes.len(), "pane", "panes"));
        ui.label(count(open.base.materials.len(), "material", "materials"));
        ui.add_space(6.0);
        let mut lines = open.base.approximations(&open.assets);
        if open.drawing.as_ref().is_some_and(|d| d.cut_short) {
            lines.push("It takes too much work to draw it all".to_string());
        }
        if !lines.is_empty() {
            ui.label(RichText::new("Drawn approximately").family(FontFamily::Name(MEDIUM.into())));
            for line in lines {
                ui.label(RichText::new(line).color(p.on_surface_variant));
            }
            ui.add_space(6.0);
        }
        if !open.base.fonts.is_empty() {
            ui.label(RichText::new("Fonts").family(FontFamily::Name(MEDIUM.into())));
            for f in &open.base.fonts {
                let there = open.assets.fonts.contains_key(&f.to_ascii_lowercase());
                ui.label(if there {
                    f.clone()
                } else {
                    format!("{f} (not in the project)")
                });
            }
            ui.add_space(6.0);
        }
        ui.label(RichText::new("Images").family(FontFamily::Name(MEDIUM.into())));
        let names = open.base.images.clone();
        egui::ScrollArea::vertical()
            .id_salt("layout-images")
            .max_height(ui.available_height() - 48.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for name in names {
                    ui.horizontal(|ui| {
                        let facts = open
                            .assets
                            .images
                            .get(&name.to_ascii_lowercase())
                            .map_or("missing".to_string(), |i| {
                                format!("{}×{}", i.width, i.height)
                            });
                        ui.label(format!("{name}  {facts}"));
                        if ui
                            .small_button("Show")
                            .on_hover_text("Show this image in the Files view's Images tab")
                            .clicked()
                        {
                            open.show_images = true;
                            open.go_to_image = Some(name.clone());
                        }
                    });
                }
            });
        ui.add_space(6.0);
        if ui
            .add(outlined(p, "Read again"))
            .on_hover_text("Read the file again: changed images show on the layout")
            .clicked()
        {
            again = true;
        }
    }
    if again {
        pane.read_again();
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::kittest::Queryable;

    use super::super::tests::{Fixture, fixture, harness, state_at};
    use crate::state::{GuiState, Status};
    use citrustool_texture::pica::Format;
    use citrustool_texture::testing::{
        TestCurve, TestKind, TestMaterial, TestPane, anim_bytes, clim_bytes, darc_bytes,
        layout_bytes,
    };

    const ARCHIVE: &str = "0000/romfs/Layout/menu.arc";
    const ALONE: &str = "0000/romfs/Layout/plain.arc";

    fn screen(name: &'static str) -> Vec<u8> {
        let mut root = TestPane::new("root", TestKind::Null, [40.0, 20.0]);
        root.children.push(TestPane::picture(name, [40.0, 20.0]));
        layout_bytes([40.0, 20.0], &[], &[], &[TestMaterial::plain("mat")], &root)
    }

    fn with_layouts(f: &Fixture) {
        let project = f.dir.path().join("project");
        let fade: TestCurve = (0, 16, 2, vec![(0.0, 255.0, 0.0), (10.0, 0.0, 0.0)]);
        let anim = anim_bytes(
            10,
            false,
            &[],
            &[("back", false, vec![(b"CLVC", vec![fade])])],
        );
        for (rel, bytes) in [
            (
                ARCHIVE,
                darc_bytes(&[
                    ("anim/menu_fade.bclan", anim),
                    ("blyt/menu.bclyt", screen("back")),
                    ("blyt/second.bclyt", screen("other")),
                    ("timg/button.bclim", clim_bytes(8, 8, Format::Rgba4)),
                ]),
            ),
            (ALONE, darc_bytes(&[("blyt/plain.bclyt", screen("back"))])),
        ] {
            let path = project.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
    }

    fn opened(f: &Fixture) -> egui_kittest::Harness<'static, GuiState> {
        with_layouts(f);
        let mut harness = harness(state_at(f, "project/"));
        harness.get_by_label("Files (F)").click();
        harness.run();
        harness.get_by_label("menu.arc").click();
        harness.run();
        harness
    }

    fn pane<'a>(
        h: &'a mut egui_kittest::Harness<'static, GuiState>,
    ) -> &'a mut crate::layout::LayoutPane {
        &mut h.state_mut().layout_panes[0]
    }

    fn file(f: &Fixture, rel: &str) -> Vec<u8> {
        std::fs::read(f.dir.path().join("project").join(rel)).unwrap()
    }

    #[test]
    fn an_archive_with_layouts_carries_the_tag_and_shows_the_picture() {
        let f = fixture();
        let mut h = opened(&f);
        assert!(!h.get_all_by_label("Layout").collect::<Vec<_>>().is_empty());
        h.get_by_label("2 layouts · 1 animation");
        h.get_by_label("The layout's picture");
        let open = pane(&mut h).open.as_ref().unwrap();
        assert_eq!(open.drawing.as_ref().unwrap().image.get(5, 5), [255; 4]);
    }

    #[test]
    fn an_archive_of_layouts_alone_opens_too() {
        let f = fixture();
        let mut h = opened(&f);
        h.get_by_label("plain.arc").click();
        h.run();
        h.get_by_label("1 layout · 0 animations");
        assert!(h.query_by_label("Images").is_none(), "no images to show");
    }

    #[test]
    fn the_images_tab_shows_the_archives_textures() {
        let f = fixture();
        let mut h = opened(&f);
        h.get_by_label("Images").click();
        h.run();
        assert!(h.query_by_label("The layout's picture").is_none());
        h.get_by_label("1 texture · Layout images");
    }

    #[test]
    fn a_click_in_the_picture_chooses_the_pane() {
        let f = fixture();
        let mut h = opened(&f);
        h.get_by_label("The layout's picture").click();
        h.run();
        assert_eq!(pane(&mut h).open.as_ref().unwrap().pane, Some(1));
    }

    #[test]
    fn an_animation_can_be_stepped_and_played() {
        let f = fixture();
        let mut h = opened(&f);
        h.get_by_label("fade").click();
        h.run();
        assert_eq!(pane(&mut h).open.as_ref().unwrap().frames(), 10.0);
        h.get_by_label(">").click();
        h.run();
        let alpha = |h: &mut egui_kittest::Harness<'static, GuiState>| {
            let open = pane(h).open.as_ref().unwrap();
            open.drawing.as_ref().unwrap().image.get(5, 5)[3]
        };
        assert_eq!(pane(&mut h).open.as_ref().unwrap().frame, 1.0);
        assert!(alpha(&mut h) < 255);
        // on to the end, which it does not pass
        pane(&mut h).open.as_mut().unwrap().set_frame(99.0);
        h.run();
        assert_eq!(alpha(&mut h), 0);
        pane(&mut h).open.as_mut().unwrap().looped = true;
        h.get_by_label("Play").click();
        for _ in 0..6 {
            h.step();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(pane(&mut h).open.as_ref().unwrap().playing);
        pane(&mut h).open.as_mut().unwrap().play(false);
        h.run();
        h.get_by_label("As in the file").click();
        h.run();
        assert_eq!(alpha(&mut h), 255);
    }

    #[test]
    fn nothing_is_written_before_saving_and_restore_brings_it_back() {
        let f = fixture();
        let mut h = opened(&f);
        let before = file(&f, ARCHIVE);
        {
            let p = pane(&mut h);
            p.expert = true;
            let open = p.open.as_mut().unwrap();
            open.tab = crate::layout::Tab::Edit;
            open.pane = Some(1);
            open.edit_pane("back", |e| e.alpha = Some(0));
        }
        h.run();
        assert_eq!(file(&f, ARCHIVE), before);
        let open = pane(&mut h).open.as_ref().unwrap();
        assert_eq!(
            open.drawing.as_ref().unwrap().image.get(5, 5)[3],
            0,
            "it shows"
        );
        h.get_by_label("Save to project").click();
        h.run();
        assert_ne!(file(&f, ARCHIVE), before);
        let open = pane(&mut h).open.as_ref().unwrap();
        assert!(!open.unsaved() && open.changed);
        assert_eq!(open.base.panes[1].alpha, 0, "as saved");
        assert_eq!(open.pane, Some(1), "the pane stays chosen");
        h.get_all_by_label("Restore original")
            .last()
            .unwrap()
            .click();
        h.run();
        assert_eq!(file(&f, ARCHIVE), before);
        let open = pane(&mut h).open.as_ref().unwrap();
        assert_eq!(open.base.panes[1].alpha, 255);
        assert!(matches!(open.status, Some(Status::Info(_))));
    }

    #[test]
    fn discard_forgets_what_is_not_saved() {
        let f = fixture();
        let mut h = opened(&f);
        {
            let open = pane(&mut h).open.as_mut().unwrap();
            open.edit_pane("back", |e| e.alpha = Some(0));
            open.edit_material("mat", 1, [1, 2, 3, 4]);
            assert!(open.unsaved());
            open.discard();
        }
        h.run();
        let open = pane(&mut h).open.as_ref().unwrap();
        assert!(!open.unsaved());
        assert_eq!(open.drawing.as_ref().unwrap().image.get(5, 5), [255; 4]);
    }

    #[test]
    fn a_saved_edit_on_the_second_layout_stays_on_it() {
        let f = fixture();
        let mut h = opened(&f);
        {
            let p = pane(&mut h);
            p.choose_layout(1);
            let open = p.open.as_mut().unwrap();
            assert_eq!(open.base.panes[1].name, "other");
            open.edit_pane("other", |e| e.alpha = Some(9));
            p.save();
        }
        h.run();
        let open = pane(&mut h).open.as_ref().unwrap();
        assert_eq!(open.chosen, 1);
        assert_eq!(open.base.panes[1].alpha, 9);
        assert!(!open.unsaved());
    }

    #[test]
    fn every_expert_tab_draws() {
        let f = fixture();
        let mut h = opened(&f);
        pane(&mut h).expert = true;
        h.run();
        for (tab, shows) in [
            ("Tree", "back  picture"),
            (
                "Edit",
                "Click a pane in the picture or the Tree to change it.",
            ),
            ("Info", "Canvas 40×20"),
            ("View", "Outlines of the panes"),
        ] {
            h.get_all_by_label(tab).last().unwrap().click();
            h.run();
            h.get_by_label(shows);
        }
    }

    #[test]
    fn show_in_the_info_tab_goes_to_the_images() {
        let f = fixture();
        let mut h = opened(&f);
        {
            let open = pane(&mut h).open.as_mut().unwrap();
            open.show_images = true;
            open.go_to_image = Some("button.bclim".into());
        }
        h.run();
        h.get_by_label("1 texture · Layout images");
    }

    #[test]
    fn pictures_and_animations_are_saved_outside_the_project_only() {
        let f = fixture();
        let mut h = opened(&f);
        let out = tempfile::tempdir().unwrap();
        let inside = f.dir.path().join("project").join("out.png");
        pane(&mut h).save_picture(&inside);
        assert!(!inside.exists());
        assert!(matches!(
            pane(&mut h).open.as_ref().unwrap().status,
            Some(Status::Error(_))
        ));
        let target = out.path().join("a.png");
        pane(&mut h).save_picture(&target);
        assert!(target.is_file());
        pane(&mut h).choose_anim(Some(0));
        pane(&mut h).save_animation(&inside);
        assert!(pane(&mut h).saving.is_none());
        let moving = out.path().join("b.png");
        pane(&mut h).save_animation(&moving);
        for _ in 0..500 {
            pane(&mut h).poll_saving();
            if pane(&mut h).saving.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(
            std::fs::read(&moving)
                .unwrap()
                .windows(4)
                .any(|w| w == b"acTL")
        );
    }

    #[test]
    fn a_save_stopped_writes_nothing() {
        let f = fixture();
        let mut h = opened(&f);
        let out = tempfile::tempdir().unwrap();
        let target = out.path().join("a.png");
        pane(&mut h).choose_anim(Some(0));
        pane(&mut h).save_animation(&target);
        let p = pane(&mut h);
        p.saving
            .as_ref()
            .unwrap()
            .cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        for _ in 0..500 {
            p.poll_saving();
            if p.saving.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(p.saving.is_none());
    }

    #[test]
    fn a_save_goes_on_while_another_file_is_shown() {
        let f = fixture();
        let mut h = opened(&f);
        let out = tempfile::tempdir().unwrap();
        let target = out.path().join("a.png");
        pane(&mut h).choose_anim(Some(0));
        pane(&mut h).save_animation(&target);
        pane(&mut h).choose(ALONE);
        assert!(pane(&mut h).saving.is_some());
        for _ in 0..500 {
            pane(&mut h).poll_saving();
            if pane(&mut h).saving.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(target.is_file());
        assert!(matches!(pane(&mut h).saved, Some(Status::Info(_))));
    }

    #[test]
    fn dropping_a_save_stops_it() {
        let (send, receive) = std::sync::mpsc::channel::<Result<String, String>>();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        drop(crate::layout::SaveJob {
            done: Default::default(),
            total: 1,
            cancel: cancel.clone(),
            result: receive,
        });
        drop(send);
        assert!(cancel.load(std::sync::atomic::Ordering::Relaxed));
    }

    #[test]
    fn a_save_whose_thread_died_ends_with_a_message() {
        let f = fixture();
        let mut h = opened(&f);
        let (send, receive) = std::sync::mpsc::channel::<Result<String, String>>();
        drop(send);
        pane(&mut h).saving = Some(crate::layout::SaveJob {
            done: Default::default(),
            total: 1,
            cancel: Default::default(),
            result: receive,
        });
        pane(&mut h).poll_saving();
        assert!(pane(&mut h).saving.is_none());
        assert!(matches!(pane(&mut h).saved, Some(Status::Error(_))));
    }

    #[test]
    fn leaving_a_file_or_layout_keeps_what_is_not_saved() {
        let f = fixture();
        let mut h = opened(&f);
        let p = pane(&mut h);
        p.open
            .as_mut()
            .unwrap()
            .edit_pane("back", |e| e.alpha = Some(7));
        p.choose_layout(1);
        assert!(!p.open.as_ref().unwrap().unsaved());
        assert_eq!(p.unsaved_file(), Some(ARCHIVE));
        p.choose_layout(0);
        assert!(p.open.as_ref().unwrap().unsaved());
        assert_eq!(p.open.as_ref().unwrap().base.panes[1].alpha, 7);
        p.choose(ALONE);
        assert_eq!(p.unsaved_file(), Some(ARCHIVE));
        p.choose(ARCHIVE);
        assert_eq!(p.open.as_ref().unwrap().base.panes[1].alpha, 7);
        p.save();
        assert_eq!(p.unsaved_file(), None);
        assert_eq!(p.open.as_ref().unwrap().base.panes[1].alpha, 7);
    }

    #[test]
    fn closing_with_changes_not_saved_asks_once() {
        let f = fixture();
        let mut h = opened(&f);
        pane(&mut h)
            .open
            .as_mut()
            .unwrap()
            .edit_pane("back", |e| e.alpha = Some(7));
        let state = h.state_mut();
        assert!(matches!(
            crate::close_step(state, true),
            crate::CloseStep::Hold
        ));
        assert!(matches!(state.status, Some(Status::Error(_))));
        assert!(matches!(
            crate::close_step(state, true),
            crate::CloseStep::Close
        ));
    }

    #[test]
    fn a_pane_with_changes_is_not_dropped_for_another_project() {
        let f = fixture();
        let mut h = opened(&f);
        pane(&mut h)
            .open
            .as_mut()
            .unwrap()
            .edit_pane("back", |e| e.alpha = Some(7));
        let state = h.state_mut();
        let copy = |root: &std::path::Path| crate::layout::LayoutPane::open(root).unwrap();
        let other = tempfile::tempdir().unwrap();
        std::fs::write(other.path().join("citrus.toml"), "").unwrap();
        // two others at the limit: the one with changes stays
        state.layout_panes.push(copy(other.path()));
        assert_eq!(state.unsaved_layout().as_deref(), Some(ARCHIVE));
        state.layout_panes.remove(1);
        assert!(state.layout_pane().is_some());
        assert_eq!(state.unsaved_layout().as_deref(), Some(ARCHIVE));
    }

    #[test]
    fn an_edit_that_cannot_be_written_does_not_stick() {
        let f = fixture();
        let mut h = opened(&f);
        let open = pane(&mut h).open.as_mut().unwrap();
        open.edit_pane("back", |e| e.x = Some(f32::INFINITY));
        assert!(!open.unsaved(), "it would block every later change");
        assert!(matches!(open.status, Some(Status::Error(_))));
        open.edit_pane("back", |e| e.x = Some(2.0));
        assert_eq!(open.base.panes[1].translate[0], 2.0);
    }

    #[test]
    fn saving_what_the_file_already_says_does_not_claim_a_save() {
        let f = fixture();
        let mut h = opened(&f);
        let p = pane(&mut h);
        p.open
            .as_mut()
            .unwrap()
            .edit_pane("back", |e| e.alpha = Some(255));
        p.save();
        let Some(Status::Info(line)) = &p.open.as_ref().unwrap().status else {
            panic!("a line");
        };
        assert!(line.starts_with("Nothing changes"), "{line}");
    }

    #[test]
    fn one_bad_layout_does_not_hide_the_rest() {
        let f = fixture();
        with_layouts(&f);
        let project = f.dir.path().join("project");
        let bad_first = darc_bytes(&[
            ("blyt/bad.bclyt", vec![1; 32]),
            ("blyt/good.bclyt", screen("back")),
            ("timg/button.bclim", clim_bytes(8, 8, Format::Rgba4)),
        ]);
        std::fs::write(project.join(ARCHIVE), bad_first).unwrap();
        let all_bad = darc_bytes(&[
            ("blyt/bad.bclyt", vec![1; 32]),
            ("timg/button.bclim", clim_bytes(8, 8, Format::Rgba4)),
        ]);
        std::fs::write(project.join(ALONE), all_bad).unwrap();
        let mut h = harness(state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("menu.arc").click();
        h.run();
        h.get_by_label("The layout's picture");
        let open = pane(&mut h).open.as_ref().unwrap();
        assert_eq!(open.chosen, 1);
        assert!(matches!(open.status, Some(Status::Error(_))));
        // none of them reads: the images still show
        h.get_by_label("plain.arc").click();
        h.run();
        h.get_by_label("1 texture · Layout images");
    }

    #[test]
    fn a_chosen_animation_stays_by_name_when_the_file_is_read_again() {
        let f = fixture();
        let mut h = opened(&f);
        let p = pane(&mut h);
        p.choose_anim(Some(0));
        p.read_again();
        let open = p.open.as_ref().unwrap();
        assert_eq!(open.anim.as_ref().map(|(i, _)| *i), Some(0));
    }

    #[test]
    fn the_texture_filter_still_lists_archives_with_layouts() {
        let f = fixture();
        let mut h = opened(&f);
        h.state_mut().files.as_mut().unwrap().show =
            Some(citrustool::front::kinds::Category::Texture);
        h.run();
        assert!(h.get_all_by_label("menu.arc").next().is_some());
        assert!(h.query_by_label("plain.arc").is_none(), "no images in it");
    }
}
