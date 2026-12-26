//! The layout expert view, in the file view's middle: four tabs (Layout, Animations, Tables,
//! File) over the open archive. Ctrl Tab and Ctrl Shift Tab go through the tabs.

use eframe::egui::{self, Color32, FontFamily, RichText, Ui};

use super::expert::tab_bar;
use super::expert::{bytes_text, hex_lines};
use super::layout::{fill_background, layout_choice, save_buttons, status};
use super::not_yet;
use super::texture_expert::{facts, heading};
use crate::icons::Icon;
use crate::layout::{
    Background, FRAMES_PER_SECOND, LayoutPane, MATERIAL_COLUMNS, OpenLayout, PANE_COLUMNS, Sort,
    Tab, blend_word, number_text,
};
use crate::scheme::Roles;
use crate::theme::MEDIUM;
use crate::widgets;
use citrustool::front::text::count;
use citrustool_texture::layout::PaneKind;

/// The inspector's and the animation side's width.
const SIDE: f32 = 280.0;
/// A table row's height.
const ROW: f32 = 20.0;
/// What the Animations tab keeps under its picture: transport, timeline, buttons and the
/// heading, header and four rows of the tracks.
const UNDER_PICTURE: f32 = 320.0;
/// What the status lines under the tabs are given at least (and before they were measured).
const BELOW: f32 = 26.0;
/// The room the view needs; a smaller window scrolls it.
const MIN: egui::Vec2 = egui::vec2(760.0, 480.0);

/// The expert view's content, drawn in the file view's middle.
pub(super) fn expert(ui: &mut Ui, roles: &Roles, pane: &mut LayoutPane) {
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    keys(ui, open);
    let name = open
        .path
        .rsplit('/')
        .next()
        .unwrap_or(&open.path)
        .to_string();
    let mut facts_line = vec![
        count(open.layouts.len(), "layout", "layouts"),
        count(open.base.panes.len(), "pane", "panes"),
        count(open.anims.len(), "animation", "animations"),
    ];
    if open.unsaved() {
        facts_line.push("changes not saved".to_string());
    }
    super::at_least(ui, "layout-expert", MIN, |ui| {
        super::editor::field_row(ui, |ui| {
            ui.label(
                RichText::new(&name)
                    .family(FontFamily::Name(MEDIUM.into()))
                    .size(18.0),
            );
            ui.label(RichText::new(facts_line.join(", ")).color(roles.on_surface_variant));
            ui.add_space(12.0);
            layout_choice(ui, pane);
        });
        let Some(open) = pane.open.as_mut() else {
            return;
        };
        let tabs = Tab::ALL.map(|t| (t, t.label()));
        if let Some(tab) = tab_bar(ui, &tabs, open.tab) {
            open.tab = tab;
        }
        open.in_expert = true;
        // only the Animations tab plays: elsewhere nothing moves and nothing repaints
        if open.tab != Tab::Animations && open.playing {
            open.play(false);
        }
        open.refresh(ui.ctx());
        ui.add_space(6.0);
        let room = egui::Id::unique("layout-expert-below");
        let below = ui.data(|d| d.get_temp::<f32>(room)).unwrap_or(BELOW);
        let height = (ui.available_height() - below).max(120.0);
        match open.tab {
            Tab::Layout => layout_tab(ui, roles, pane, height),
            Tab::Animations => animations_tab(ui, roles, pane, height),
            Tab::Tables => tables_tab(ui, roles, pane, height),
            Tab::File => file_tab(ui, roles, pane, height),
        }
        let top = ui.cursor().top();
        status(ui, roles, pane);
        // the status lines take what they took last time, measured
        let used = (ui.cursor().top() - top + 8.0).max(BELOW);
        if (used - below).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(room, used));
            ui.ctx().request_repaint();
        }
    });
}

/// Ctrl Tab and Ctrl Shift Tab change the tab; in the Animations tab Space plays and pauses
/// while nothing or the timeline has the focus.
fn keys(ui: &mut Ui, open: &mut OpenLayout) {
    let shortcut = |ui: &mut Ui, modifiers, key| {
        ui.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(modifiers, key)))
    };
    if let Some(step) = super::expert::tab_step(ui) {
        open.tab = open.tab.step(step);
    }
    // Space is the focused control's own (a button, the Loop box, a track row, a text field),
    // except on the timeline
    let focus = ui.memory(|m| m.focused());
    let timeline = ui.data(|d| d.get_temp::<egui::Id>(timeline_key()));
    let free = focus.is_none() || focus == timeline;
    if open.tab == Tab::Animations
        && open.anim.is_some()
        && free
        && shortcut(ui, egui::Modifiers::NONE, egui::Key::Space)
    {
        let on = !open.playing;
        open.play(on);
    }
}

// ---------------------------------------------------------------- Layout

/// The pane tree on the left, the view in the middle, the inspector on the right.
fn layout_tab(ui: &mut Ui, roles: &Roles, pane: &mut LayoutPane, height: f32) {
    let r = crate::look::of(ui).roles;
    let width = ui.available_width();
    let tree = (width * 0.2).clamp(160.0, 280.0);
    let side = SIDE.min(width * 0.3);
    let middle = (width - tree - side - 2.0 * crate::look::SIZE.gap).max(160.0);
    let cards = [
        (r.surface_container_low, tree),
        (r.surface_container_lowest, middle),
        (r.surface_container, 0.0),
    ];
    super::columns(ui, height, cards, |ui, column| {
        let height = ui.available_height();
        match column {
            0 => {
                if let Some(open) = pane.open.as_mut() {
                    tree_list(ui, roles, open);
                }
            }
            1 => {
                if let Some(open) = pane.open.as_mut() {
                    let top = ui.cursor().top();
                    view_controls(ui, open);
                    ui.add_space(4.0);
                    let used = ui.cursor().top() - top;
                    // the well's margins and the buttons under it
                    let room = height - used - 78.0;
                    super::picture_well(ui, |ui, _| {
                        let max = egui::vec2(ui.available_width(), room.max(60.0));
                        let zoom = open.zoom;
                        ui.vertical_centered(|ui| picture(ui, roles, open, max, zoom));
                    });
                }
                ui.horizontal_wrapped(|ui| save_buttons(ui, pane));
            }
            _ => inspector(ui, roles, pane, height),
        }
    });
}

/// Outlines, bounding panes, zoom and background (today's View tab).
fn view_controls(ui: &mut Ui, open: &mut OpenLayout) {
    let t = crate::look::of(ui);
    ui.spacing_mut().interact_size.y = t.size.chip;
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut open.outlines, "Outlines of the panes");
        ui.checkbox(&mut open.bounding, "Bounding panes")
            .on_hover_text("Panes the game uses as touch areas; they draw nothing");
        // a sized child, so the row wraps
        ui.allocate_ui(egui::vec2(220.0, t.size.chip), |ui| {
            ui.horizontal(|ui| {
                ui.label("Zoom");
                widgets::Slider::new(&t, 1.0..=8.0, "Zoom")
                    .step(1.0)
                    .width(100.0)
                    .dense()
                    .show_with_value(ui, &mut open.zoom);
            });
        });
    });
    ui.horizontal(|ui| {
        ui.label("Background");
        for (background, name) in [
            (Background::Checkers, "Checkers"),
            (Background::Black, "Black"),
            (Background::White, "White"),
        ] {
            let chip = widgets::filter_chip(&t, name, open.background == background);
            if ui.add(chip).clicked() {
                open.background = background;
            }
        }
    });
}

/// The panes as a tree: name and kind, hidden ones in the quieter tone and marked "hidden".
fn tree_list(ui: &mut Ui, roles: &Roles, open: &mut OpenLayout) {
    let t = crate::look::of(ui);
    heading(ui, &format!("Panes, {}", open.base.panes.len()));
    ui.label(
        RichText::new("Click a pane here or in the picture.")
            .small()
            .color(roles.on_surface_variant),
    );
    let mut depth = vec![0usize; open.base.panes.len()];
    let mut chosen = None;
    egui::ScrollArea::vertical()
        .id_salt(("layout-tree", &open.path, open.chosen))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for (i, pane) in open.base.panes.iter().enumerate() {
                depth[i] = pane.parent.filter(|&q| q < i).map_or(0, |q| depth[q] + 1);
                ui.horizontal(|ui| {
                    ui.add_space(depth[i] as f32 * 12.0);
                    let mut text = format!("{}  {}", pane.name, pane.kind.word());
                    if !pane.visible {
                        text.push_str(", hidden");
                    }
                    let ink = (!pane.visible).then_some(roles.on_surface_variant);
                    if widgets::dense_row(ui, &t, &text, ink, open.pane == Some(i)).clicked() {
                        chosen = Some(i);
                    }
                });
            }
        });
    if let Some(i) = chosen {
        open.pane = Some(i);
    }
}

/// The picture, fitted to `max`; the pane under the pointer is named, a click chooses it.
fn picture(ui: &mut Ui, roles: &Roles, open: &mut OpenLayout, max: egui::Vec2, scale: f32) {
    let Some(texture) = open.texture(ui.ctx()) else {
        return;
    };
    // the picture's own size: the texture may be thinned out
    let [w, h] = open.picture_size().map(|v| v.max(1) as f32);
    let fit = (max.x / w).min(max.y / h).min(scale).max(0.01);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(w * fit, h * fit), egui::Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "The layout's picture"));
    fill_background(ui, roles, rect, open.background);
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
            outline(i, roles.outline_variant, 1.0);
        }
    }
    if let Some(c) = open.pane.and_then(|i| open.corners.get(i)) {
        let [a, b, c_, d] = c.map(to_screen);
        super::selection_box(&painter, roles, vec![a, b, d, c_]);
    }
    if let (Some(pos), Some(drawing)) = (response.hover_pos(), open.drawing.clone()) {
        let at = (pos - rect.min) / fit;
        if let Some(i) = drawing.pane_at(at.x.max(0.0) as usize, at.y.max(0.0) as usize) {
            if let Some(name) = open.base.panes.get(i).map(|n| n.name.clone()) {
                response.clone().on_hover_text_at_pointer(name);
            }
            if response.clicked() {
                open.pane = Some(i);
            }
        }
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
        ui.label(RichText::new(hex_colour(color)).monospace().small());
    });
    out
}

fn hex_colour([r, g, b, a]: [u8; 4]) -> String {
    format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
}

fn number(ui: &mut Ui, label: &str, value: f32, speed: f64) -> Option<f32> {
    let mut v = value;
    let mut out = None;
    ui.horizontal(|ui| {
        let name = ui.label(label);
        if ui
            .add(super::number_input(
                egui::DragValue::new(&mut v).speed(speed),
            ))
            .labelled_by(name.id)
            .changed()
        {
            out = Some(v);
        }
    });
    out
}

/// The chosen pane's values to change (today's Edit tab), and Save to project, Discard and
/// Restore original under them.
fn inspector(ui: &mut Ui, roles: &Roles, pane: &mut LayoutPane, height: f32) {
    let t = crate::look::of(ui);
    let mut save = false;
    let mut restore = false;
    if let Some(open) = pane.open.as_mut() {
        // the buttons keep the room they took last time, measured (they wrap when narrow)
        let room = egui::Id::unique("layout-inspector-buttons");
        let buttons = ui.data(|d| d.get_temp::<f32>(room)).unwrap_or(92.0);
        egui::ScrollArea::vertical()
            .id_salt("layout-inspector")
            .max_height((height - buttons).max(40.0))
            .auto_shrink([false, true])
            .show(ui, |ui| edit_fields(ui, roles, open));
        let top = ui.cursor().top();
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    open.unsaved(),
                    widgets::filled(&t, "Save to project").icon(Icon::Save),
                )
                .on_hover_text("Write the changes into the file; its original is kept")
                .on_disabled_hover_text("Nothing has changed")
                .clicked()
            {
                save = true;
            }
            if ui
                .add_enabled(open.unsaved(), widgets::tonal(&t, "Discard"))
                .on_hover_text("Forget what is not saved")
                .clicked()
            {
                open.discard();
            }
            if open.changed
                && ui
                    .add(widgets::text(&t, "Restore original").icon(Icon::History))
                    .on_hover_text("Put this file back as unpacked")
                    .clicked()
            {
                restore = true;
            }
        });
        let used = ui.cursor().top() - top + 8.0;
        if (used - buttons).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(room, used));
            ui.ctx().request_repaint();
        }
    }
    if save {
        pane.save();
    }
    if restore {
        pane.restore();
    }
}

fn edit_fields(ui: &mut Ui, roles: &Roles, open: &mut OpenLayout) {
    let Some(pane) = open.pane.and_then(|i| open.base.panes.get(i)).cloned() else {
        ui.label(
            RichText::new("Click a pane in the picture or the tree to change it.")
                .color(roles.on_surface_variant),
        );
        return;
    };
    ui.label(RichText::new(&pane.name).family(FontFamily::Name(MEDIUM.into())));
    let parent = pane
        .parent
        .and_then(|q| open.base.panes.get(q))
        .map_or("none".to_string(), |q| q.name.clone());
    facts(
        ui,
        roles,
        "layout-inspector-facts",
        &[
            ("Kind", pane.kind.word().to_string()),
            ("Parent", parent),
            (
                "Visible",
                if pane.visible { "yes" } else { "no" }.to_string(),
            ),
        ],
    );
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
                .color(roles.warning),
        );
        return;
    }
    if open.driven(&pane.name) {
        ui.label(
            RichText::new(
                "The chosen animation drives this pane: while it plays, it overrides these values.",
            )
            .color(roles.warning),
        );
    }
    ui.add_space(4.0);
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
    let t = crate::look::of(ui);
    let mut alpha = f32::from(pane.alpha);
    ui.horizontal(|ui| {
        ui.label("Opacity");
        let changed = widgets::Slider::new(&t, 0.0..=255.0, "Opacity")
            .step(1.0)
            .width(100.0)
            .dense()
            .show_with_value(ui, &mut alpha)
            .changed();
        if changed {
            open.edit_pane(&name, |e| e.alpha = Some(alpha as u8));
        }
    });
    let mut visible = pane.visible;
    if widgets::switch(ui, &t, &mut visible, "Visible").changed() {
        open.edit_pane(&name, |e| e.visible = Some(visible));
    }
    let (corners, material): ([[u8; 4]; 4], Option<usize>) = match &pane.kind {
        PaneKind::Picture(s) => (s.colors, Some(s.material)),
        PaneKind::Window(w) => (w.content.colors, Some(w.content.material)),
        PaneKind::Text(t) => ([t.top, t.top, t.bottom, t.bottom], Some(t.material)),
        _ => return,
    };
    ui.add_space(6.0);
    heading(ui, "Colours");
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
    heading(ui, &format!("Material {}", m.name));
    if let Some(image) = m.maps.first() {
        ui.label(RichText::new(format!("Image {}", image.image)).color(roles.on_surface_variant));
    }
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
                .color(roles.warning),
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
}

// ---------------------------------------------------------------- Animations

/// The animations on the left; the picture, the timeline and the tracks in the middle; the
/// chosen track's keys on the right.
fn animations_tab(ui: &mut Ui, roles: &Roles, pane: &mut LayoutPane, height: f32) {
    let Some(open) = pane.open.as_ref() else {
        return;
    };
    if open.anims.is_empty() {
        ui.label(RichText::new("This layout has no animations.").color(roles.on_surface_variant));
        return;
    }
    let r = crate::look::of(ui).roles;
    let width = ui.available_width();
    let list = (width * 0.18).clamp(150.0, 260.0);
    let side = SIDE.min(width * 0.25);
    let middle = (width - list - side - 2.0 * crate::look::SIZE.gap).max(200.0);
    let cards = [
        (r.surface_container_low, list),
        (r.surface_container_lowest, middle),
        (r.surface_container, 0.0),
    ];
    super::columns(ui, height, cards, |ui, column| {
        let height = ui.available_height();
        match column {
            0 => anim_list(ui, roles, pane),
            1 => {
                // a low window scrolls to the tracks
                egui::ScrollArea::vertical()
                    .id_salt("layout-animation-card")
                    .auto_shrink([false, false])
                    .show(ui, |ui| animation_card(ui, roles, pane, height));
            }
            _ => {
                if let Some(open) = pane.open.as_mut() {
                    key_side(ui, roles, open, height);
                }
            }
        }
    });
}

/// The picture at the frame shown, the transport, the timeline and the tracks.
fn animation_card(ui: &mut Ui, roles: &Roles, pane: &mut LayoutPane, height: f32) {
    // the scroll bar lies beside the timeline's end, not on it
    ui.set_width(ui.available_width() - crate::theme::SCROLL_GUTTER);
    let top = ui.cursor().top();
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    // the picture takes the width it can at one scale, leaving the transport, the timeline and
    // a few tracks their room
    super::picture_well(ui, |ui, _| {
        let max = egui::vec2(ui.available_width(), (height - UNDER_PICTURE).max(60.0));
        ui.vertical_centered(|ui| picture(ui, roles, open, max, f32::INFINITY));
    });
    if open.anim.is_none() {
        ui.label(
            RichText::new("Choose an animation to see its keys.").color(roles.on_surface_variant),
        );
        return;
    }
    transport(ui, roles, open);
    let width = ui.available_width();
    timeline(ui, roles, open, width);
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| save_buttons(ui, pane));
    ui.add_space(4.0);
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let left = (height - (ui.cursor().top() - top)).max(5.0 * ROW);
    track_list(ui, roles, open, left);
}

/// The animations of the layout, with a filter when there are many.
fn anim_list(ui: &mut Ui, roles: &Roles, pane: &mut LayoutPane) {
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    heading(ui, &format!("Animations, {}", open.anims.len()));
    let t = crate::look::of(ui);
    let chosen_now = open.anim.as_ref().map(|(i, _)| *i);
    let mut chosen = None;
    if open.anims.len() > 8 {
        ui.add(super::tall_text_input(
            egui::TextEdit::singleline(&mut open.filter)
                .hint_text("Find an animation")
                .desired_width(f32::INFINITY),
        ));
    }
    let filter = open.filter.to_lowercase();
    egui::ScrollArea::vertical()
        .id_salt(("layout-expert-anims", &open.path, open.chosen))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            if widgets::dense_row(ui, &t, "As in the file", None, chosen_now.is_none()).clicked() {
                chosen = Some(None);
            }
            let others = open.anims.iter().position(|e| e.other);
            for (i, e) in open.anims.iter().enumerate() {
                if !filter.is_empty() && !e.name.to_lowercase().contains(&filter) {
                    continue;
                }
                if others == Some(i) {
                    ui.label(
                        RichText::new("Others")
                            .small()
                            .color(roles.on_surface_variant),
                    );
                }
                if widgets::dense_row(ui, &t, &e.name, None, chosen_now == Some(i)).clicked() {
                    chosen = Some(Some(i));
                }
            }
        });
    if let Some(index) = chosen {
        pane.choose_anim(index);
    }
}

/// Play or pause, a frame back and on, where it is, Loop.
fn transport(ui: &mut Ui, roles: &Roles, open: &mut OpenLayout) {
    let t = crate::look::of(ui);
    let end = open.frames();
    ui.horizontal_wrapped(|ui| {
        let (label, hover) = if open.playing {
            ("Pause", "Pause (Space)")
        } else {
            ("Play", "Play (Space)")
        };
        let play = if open.playing {
            widgets::tonal(&t, label).icon(Icon::Pause)
        } else {
            widgets::filled(&t, label).icon(Icon::PlayArrow)
        };
        if ui.add(play).on_hover_text(hover).clicked() {
            let on = !open.playing;
            open.play(on);
        }
        if ui
            .add(widgets::icon_button(&t, Icon::ChevronLeft, "<"))
            .on_hover_text("One frame back (Left, on the timeline)")
            .clicked()
        {
            open.step_frame(-1.0);
        }
        if ui
            .add(widgets::icon_button(&t, Icon::ChevronRight, ">"))
            .on_hover_text("One frame on (Right, on the timeline)")
            .clicked()
        {
            open.step_frame(1.0);
        }
        ui.label(format!("Frame {} of {}", open.frame.floor(), end));
        widgets::switch(ui, &t, &mut open.looped, "Loop");
        ui.label(
            RichText::new(format!("{:.1} s", end / FRAMES_PER_SECOND))
                .color(roles.on_surface_variant),
        );
    });
}

/// The frames as a line with ticks, the keys on it and where it is; a click or a drag moves
/// there, and while it has the focus Left and Right step a frame.
/// Where the timeline leaves its id, so the keys know when it has the focus.
fn timeline_key() -> egui::Id {
    egui::Id::unique("layout-expert-timeline")
}

fn timeline(ui: &mut Ui, roles: &Roles, open: &mut OpenLayout, width: f32) {
    let end = open.frames();
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, 40.0), egui::Sense::click_and_drag());
    response
        .widget_info(|| egui::WidgetInfo::slider(true, f64::from(open.frame.floor()), "Timeline"));
    let id = response.id;
    ui.data_mut(|d| d.insert_temp(timeline_key(), id));
    if response.clicked() || response.drag_started() {
        response.request_focus();
    }
    let line = rect.shrink2(egui::vec2(6.0, 0.0));
    let x_of = |frame: f32| line.left() + line.width() * (frame / end.max(1.0));
    if let Some(pos) = response.interact_pointer_pos()
        && (response.clicked() || response.dragged())
    {
        let frame = ((pos.x - line.left()) / line.width() * end).round();
        open.play(false);
        open.set_frame(frame);
    }
    let focused = response.has_focus();
    if focused {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    ..Default::default()
                },
            );
        });
        let none = egui::Modifiers::NONE;
        let back = ui.input_mut(|i| i.consume_key(none, egui::Key::ArrowLeft));
        let on = ui.input_mut(|i| i.consume_key(none, egui::Key::ArrowRight));
        if back {
            open.step_frame(-1.0);
        }
        if on {
            open.step_frame(1.0);
        }
    }
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, roles.surface_container);
    // the focus shows as a frame, not only a tone
    painter.rect_stroke(
        rect,
        4.0,
        egui::Stroke::new(
            if focused { 2.0 } else { 1.0 },
            if focused {
                roles.mark_colours().focus
            } else {
                roles.outline_variant
            },
        ),
        egui::StrokeKind::Inside,
    );
    let mid = rect.center().y + 4.0;
    painter.line_segment(
        [egui::pos2(line.left(), mid), egui::pos2(line.right(), mid)],
        egui::Stroke::new(1.0, roles.outline_variant),
    );
    let step = (end / 10.0).ceil().max(1.0);
    let mut t = 0.0;
    while t <= end {
        let x = x_of(t);
        painter.line_segment(
            [egui::pos2(x, mid - 3.0), egui::pos2(x, mid + 3.0)],
            egui::Stroke::new(1.0, roles.outline_variant),
        );
        painter.text(
            egui::pos2(x, rect.top() + 2.0),
            egui::Align2::CENTER_TOP,
            number_text(t),
            egui::FontId::proportional(10.0),
            roles.on_surface_variant,
        );
        t += step;
    }
    // the chosen track's keys, else every track's (found when chosen)
    for &frame in &open.key_frames {
        let c = egui::pos2(x_of(frame.clamp(0.0, end)), mid);
        painter.add(egui::Shape::convex_polygon(
            vec![
                c + egui::vec2(0.0, -4.0),
                c + egui::vec2(4.0, 0.0),
                c + egui::vec2(0.0, 4.0),
                c + egui::vec2(-4.0, 0.0),
            ],
            roles.mark_colours().keys,
            egui::Stroke::NONE,
        ));
    }
    let x = x_of(open.frame);
    painter.line_segment(
        [
            egui::pos2(x, rect.top() + 12.0),
            egui::pos2(x, rect.bottom() - 2.0),
        ],
        egui::Stroke::new(2.0, roles.mark_colours().focus),
    );
}

/// Each curve of the chosen animation: what it moves, its curve and keys, its value now.
fn track_list(ui: &mut Ui, roles: &Roles, open: &mut OpenLayout, height: f32) {
    // the animation itself is shared, not its image names copied
    let Some(anim) = open.anim.as_ref().map(|(_, a)| a.clone()) else {
        return;
    };
    let images = &anim.images;
    heading(ui, &count(open.tracks.len(), "track", "tracks"));
    // narrower columns in a narrow card, so the last one shows
    let share = ((ui.available_width() - 40.0) / 550.0).clamp(0.5, 1.0);
    let widths = [170.0, 170.0, 120.0, 90.0].map(|w| w * share);
    let header = ["Pane or material", "Track", "Curve", "Now"];
    ui.horizontal(|ui| {
        for (w, title) in widths.iter().zip(header) {
            cell(ui, *w, RichText::new(title).color(roles.on_surface_variant));
        }
    });
    let mut chosen = None;
    let frame = open.frame;
    egui::ScrollArea::vertical()
        .id_salt(("layout-tracks", &open.path, open.chosen))
        .max_height((height - 40.0).max(ROW * 2.0))
        .auto_shrink([false, true])
        .show_rows(ui, ROW, open.tracks.len(), |ui, range| {
            for i in range {
                let t = &open.tracks[i];
                ui.horizontal(|ui| {
                    let owner = if t.is_material {
                        format!("{}, material", t.owner)
                    } else {
                        t.owner.clone()
                    };
                    cell(ui, widths[0], RichText::new(owner));
                    ui.allocate_ui_with_layout(
                        egui::vec2(widths[1], ROW),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.set_width(widths[1]);
                            let label = format!("{} {}", t.code(), t.target());
                            let chosen_now = open.track == Some(i);
                            if ui
                                .add(egui::Button::selectable(chosen_now, label).truncate())
                                .clicked()
                            {
                                chosen = Some(i);
                            }
                        },
                    );
                    cell(ui, widths[2], RichText::new(t.kind_and_keys()));
                    let now = t
                        .curve
                        .sample(frame)
                        .map_or("none".to_string(), |v| t.value_text(v, images));
                    cell(ui, widths[3], RichText::new(now).monospace());
                });
            }
        });
    if let Some(i) = chosen {
        open.choose_track(Some(i));
    }
}

/// The chosen track's keys (frame, value, slope), the animation's facts and the note that
/// keys cannot be changed yet.
fn key_side(ui: &mut Ui, roles: &Roles, open: &mut OpenLayout, height: f32) {
    not_yet(ui, "Edit keys: Not yet");
    ui.add_space(6.0);
    if let Some((i, anim)) = &open.anim {
        let name = open.anims.get(*i).map_or("", |e| e.name.as_str());
        heading(ui, name);
        facts(
            ui,
            roles,
            "layout-anim-facts",
            &[
                ("Frames", anim.frames.to_string()),
                ("Loops", if anim.looped { "yes" } else { "no" }.to_string()),
                ("Tracks", open.tracks.len().to_string()),
                ("Keys", open.anim_keys.to_string()),
            ],
        );
        // any number of tags, wrapped in the column
        ui.add(egui::Label::new(format!("Tags: {}", open.anim_tags)).wrap());
    }
    ui.add_space(8.0);
    let Some(track) = open.track.and_then(|t| open.tracks.get(t)) else {
        ui.label(RichText::new("Click a track to see its keys.").color(roles.on_surface_variant));
        return;
    };
    let images: &[String] = open.anim.as_ref().map_or(&[], |(_, a)| &a.images);
    ui.add(
        egui::Label::new(
            RichText::new(format!(
                "{}, {} {}",
                track.owner,
                track.code(),
                track.target()
            ))
            .family(FontFamily::Name(MEDIUM.into())),
        )
        .wrap(),
    );
    ui.label(RichText::new(track.kind_and_keys()).color(roles.on_surface_variant));
    let hermite = track.curve.kind == citrustool_texture::layout_anim::CurveKind::Hermite;
    egui::ScrollArea::vertical()
        .id_salt("layout-keys")
        .max_height((ui.available_height()).min(height))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            egui::Grid::new("layout-keys-grid")
                .num_columns(if hermite { 3 } else { 2 })
                .spacing([16.0, 4.0])
                .striped(true)
                .show(ui, |ui| {
                    ui.label(RichText::new("Frame").color(roles.on_surface_variant));
                    ui.label(RichText::new("Value").color(roles.on_surface_variant));
                    if hermite {
                        ui.label(RichText::new("Slope").color(roles.on_surface_variant));
                    }
                    ui.end_row();
                    for k in &track.curve.keys {
                        ui.label(number_text(k.frame));
                        ui.label(RichText::new(track.value_text(k.value, images)).monospace());
                        if hermite {
                            ui.label(RichText::new(number_text(k.slope)).monospace());
                        }
                        ui.end_row();
                    }
                });
        });
}

// ---------------------------------------------------------------- Tables

/// A table cell of `width`, its text cut short when too long.
fn cell(ui: &mut Ui, width: f32, text: RichText) {
    ui.allocate_ui_with_layout(
        egui::vec2(width, ROW),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_width(width);
            ui.add(egui::Label::new(text).truncate());
        },
    );
}

/// The header cells of a table: a click sorts by the column; the sorted one says how, in
/// words and with an arrow.
fn header(
    ui: &mut Ui,
    roles: &Roles,
    table: &str,
    columns: &[&str],
    widths: &[f32],
    sort: Sort,
) -> Option<usize> {
    let mut clicked = None;
    ui.horizontal(|ui| {
        for (i, (title, w)) in columns.iter().zip(widths).enumerate() {
            let how = match sort {
                Some((c, up)) if c == i => Some(up),
                _ => None,
            };
            let label = match how {
                Some(true) => format!("{title}, {table}, ascending"),
                Some(false) => format!("{title}, {table}, descending"),
                None => format!("{title}, {table}"),
            };
            let hover = match how {
                Some(true) => "Sorted ascending; click to sort descending".to_string(),
                Some(false) => "Sorted descending; click to sort ascending".to_string(),
                None => format!("Sort the {table}s by {}", title.to_lowercase()),
            };
            let mut text = RichText::new(*title);
            text = if how.is_some() {
                text.color(roles.on_surface)
                    .family(FontFamily::Name(MEDIUM.into()))
            } else {
                text.color(roles.on_surface_variant)
            };
            ui.allocate_ui_with_layout(
                egui::vec2(*w, ROW),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_width(*w);
                    // flush with the cells under it
                    ui.spacing_mut().button_padding.x = 0.0;
                    let response = ui.add(egui::Button::new(text).frame_when_inactive(false));
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Button, true, &label)
                    });
                    // the direction as a shape beside the words
                    if let Some(up) = how {
                        let at = egui::pos2(response.rect.right() + 9.0, response.rect.center().y);
                        let icon = if up {
                            Icon::ArrowDropUp
                        } else {
                            Icon::ArrowDropDown
                        };
                        widgets::paint_icon(ui.painter(), icon, false, at, 20.0, roles.on_surface);
                    }
                    if response.on_hover_text(hover).clicked() {
                        clicked = Some(i);
                    }
                },
            );
        }
    });
    clicked
}

fn xy(v: [f32; 2]) -> String {
    format!("{}, {}", number_text(v[0]), number_text(v[1]))
}

/// All panes and all materials, each table sortable by its columns.
fn tables_tab(ui: &mut Ui, roles: &Roles, pane: &mut LayoutPane, height: f32) {
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let (pane_sort, material_sort) = (open.pane_sort, open.material_sort);
    let chosen_pane = open.pane;
    let mut choose = None;
    let mut sort = None;
    let pane_widths = [180.0, 70.0, 150.0, 110.0, 100.0, 50.0, 60.0, 150.0];
    let material_widths = [180.0, 240.0, 150.0, 120.0, 60.0, 60.0];
    let (panes, materials) = open.tables();
    let pane_room = (height * 0.6 - 48.0).max(ROW * 3.0);
    let low = crate::look::of(ui).roles.surface_container_low;
    let size = egui::vec2(ui.available_width(), height);
    super::tool_card(ui, low, size, |ui| {
        egui::ScrollArea::horizontal()
            .id_salt("layout-tables")
            .auto_shrink([false, true])
            .show(ui, |ui| {
                heading(ui, &format!("Panes, {}", panes.len()));
                if let Some(c) = header(ui, roles, "pane", &PANE_COLUMNS, &pane_widths, pane_sort) {
                    sort = Some((false, c));
                }
                egui::ScrollArea::vertical()
                    .id_salt("layout-table-panes")
                    .max_height(pane_room)
                    .auto_shrink([false, true])
                    .show_rows(ui, ROW, panes.len(), |ui, range| {
                        for (index, row) in &panes[range] {
                            ui.horizontal(|ui| {
                                let w = pane_widths;
                                ui.allocate_ui_with_layout(
                                    egui::vec2(w[0], ROW),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        ui.set_width(w[0]);
                                        ui.spacing_mut().button_padding.x = 0.0;
                                        if pane_sort.is_none() {
                                            ui.add_space(row.depth.min(12) as f32 * 8.0);
                                        }
                                        let chosen = chosen_pane == Some(*index);
                                        if ui
                                            .add(
                                                egui::Button::selectable(chosen, &row.name)
                                                    .frame_when_inactive(false)
                                                    .truncate(),
                                            )
                                            .on_hover_text("Open this pane in the Layout tab")
                                            .clicked()
                                        {
                                            choose = Some(*index);
                                        }
                                    },
                                );
                                cell(ui, w[1], RichText::new(row.kind));
                                cell(
                                    ui,
                                    w[2],
                                    RichText::new(row.parent.as_deref().unwrap_or("none")),
                                );
                                cell(
                                    ui,
                                    w[3],
                                    RichText::new(xy([row.position[0], row.position[1]])),
                                );
                                cell(
                                    ui,
                                    w[4],
                                    RichText::new(format!(
                                        "{} × {}",
                                        number_text(row.size[0]),
                                        number_text(row.size[1])
                                    )),
                                );
                                cell(ui, w[5], RichText::new(row.alpha.to_string()));
                                cell(
                                    ui,
                                    w[6],
                                    RichText::new(if row.visible { "yes" } else { "no" }),
                                );
                                cell(
                                    ui,
                                    w[7],
                                    RichText::new(row.material.as_deref().unwrap_or("none")),
                                );
                            });
                        }
                    });
                ui.add_space(8.0);
                heading(ui, "Materials");
                if let Some(c) = header(
                    ui,
                    roles,
                    "material",
                    &MATERIAL_COLUMNS,
                    &material_widths,
                    material_sort,
                ) {
                    sort = Some((true, c));
                }
                egui::ScrollArea::vertical()
                    .id_salt("layout-table-materials")
                    .max_height(ui.available_height().max(ROW * 3.0))
                    .auto_shrink([false, true])
                    .show_rows(ui, ROW, materials.len(), |ui, range| {
                        for row in &materials[range] {
                            ui.horizontal(|ui| {
                                let w = material_widths;
                                cell(ui, w[0], RichText::new(&row.name));
                                let images = if row.textures.is_empty() {
                                    "none".to_string()
                                } else {
                                    row.textures.join(", ")
                                };
                                cell(ui, w[1], RichText::new(images));
                                swatches(ui, w[2], row.black, &row.colors);
                                cell(ui, w[3], RichText::new(blend_word(row.blend)));
                                cell(ui, w[4], RichText::new(row.stages.to_string()));
                                cell(ui, w[5], RichText::new(row.panes.to_string()));
                            });
                        }
                    });
            });
    });
    if let Some(index) = choose {
        open.pane = Some(index);
        open.tab = Tab::Layout;
    }
    if let Some((materials, column)) = sort {
        open.sort_by(materials, column);
    }
}

/// A material's black and six constants as small squares, each named with its value on hover.
fn swatches(ui: &mut Ui, width: f32, black: [u8; 4], colors: &[[u8; 4]; 6]) {
    ui.allocate_ui_with_layout(
        egui::vec2(width, ROW),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.x = 3.0;
            let all =
                std::iter::once(("Black", black)).chain(colors.iter().map(|c| ("Constant", *c)));
            for (n, (name, [r, g, b, a])) in all.enumerate() {
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                // a translucent colour shows on squares, so a clear one is not an empty box
                if a < 255 {
                    super::texture::checkerboard_of(ui, &crate::look::of(ui).roles, rect, 3.5);
                }
                ui.painter()
                    .rect_filled(rect, 2.0, Color32::from_rgba_unmultiplied(r, g, b, a));
                ui.painter().rect_stroke(
                    rect,
                    2.0,
                    egui::Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color),
                    egui::StrokeKind::Inside,
                );
                let what = if n == 0 {
                    name.to_string()
                } else {
                    format!("{name} {n}")
                };
                response.on_hover_text(format!("{what} {}", hex_colour([r, g, b, a])));
            }
        },
    );
}

// ---------------------------------------------------------------- File

/// The archive's members, the layout's sections and header, its facts (canvas, fonts, images)
/// and the bytes it starts with.
fn file_tab(ui: &mut Ui, roles: &Roles, pane: &mut LayoutPane, height: f32) {
    let (mut again, mut show) = (false, false);
    pane.file_facts();
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let Some(file) = open.file.take() else {
        return;
    };
    let r = crate::look::of(ui).roles;
    let width = ui.available_width();
    let cards = [
        (r.surface_container_low, (width * 0.45).max(260.0)),
        (r.surface_container, 0.0),
    ];
    super::columns(ui, height, cards, |ui, column| {
        if column == 0 {
            heading(ui, "Archive members");
            match &file.members {
                Ok(members) => {
                    offsets_table(
                        ui,
                        roles,
                        "layout-members",
                        "Member",
                        height * 0.45,
                        members.len(),
                        |i| {
                            let m = &members[i];
                            (m.path.as_str(), m.offset, m.size)
                        },
                    );
                }
                Err(err) => {
                    ui.label(
                        RichText::new(format!("They cannot be listed: {err}")).color(roles.warning),
                    );
                }
            }
            ui.add_space(8.0);
            heading(
                ui,
                &format!(
                    "Sections of {}",
                    open.layouts[open.chosen].rsplit('/').next().unwrap_or("")
                ),
            );
            let room = ui.available_height();
            offsets_table(
                ui,
                roles,
                "layout-sections",
                "Section",
                room,
                file.sections.len(),
                |i| {
                    let s = &file.sections[i];
                    (s.name.as_str(), s.offset, s.size)
                },
            );
        } else {
            egui::ScrollArea::vertical()
                .id_salt("layout-file-side")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    heading(ui, "Writing back");
                    ui.add(
                        egui::Label::new(
                            RichText::new(
                                "Layout changes are written as patches in place: the layout, \
                                 its members and the archive keep their sizes. A replaced image \
                                 keeps its format, size and number of sizes.",
                            )
                            .color(roles.on_surface_variant),
                        )
                        .wrap(),
                    );
                    ui.add_space(8.0);
                    heading(ui, "Where used");
                    if file.uses.is_empty() {
                        ui.label(
                            RichText::new("No image of this archive is known.")
                                .color(roles.on_surface_variant),
                        );
                    }
                    for (image, layouts) in &file.uses {
                        let line = if layouts.is_empty() {
                            format!("{image}: no layout of this archive shows it")
                        } else {
                            format!("{image}: {}", layouts.join(", "))
                        };
                        ui.add(egui::Label::new(RichText::new(line).small()).wrap());
                    }
                    ui.add_space(8.0);
                    header_facts(ui, roles, &open.bytes);
                    ui.add_space(8.0);
                    (again, show) = layout_facts(ui, roles, open);
                    ui.add_space(8.0);
                    heading(ui, "Bytes, start of the layout");
                    hex_lines(ui, &open.bytes, 16, 8);
                });
        }
    });
    open.file = Some(file);
    if show {
        pane.expert = false;
    }
    if again {
        pane.read_again();
    }
}

/// Named offsets and sizes, a header and then only the rows in view (an archive may hold
/// thousands of members).
fn offsets_table<'a>(
    ui: &mut Ui,
    roles: &Roles,
    id: &str,
    what: &str,
    max_height: f32,
    len: usize,
    row: impl Fn(usize) -> (&'a str, usize, usize),
) {
    let widths = [
        (ui.available_width() - 260.0).clamp(120.0, 320.0),
        90.0,
        150.0,
    ];
    ui.horizontal(|ui| {
        for (w, title) in widths.iter().zip([what, "Offset", "Size"]) {
            cell(ui, *w, RichText::new(title).color(roles.on_surface_variant));
        }
    });
    egui::ScrollArea::vertical()
        .id_salt(id)
        .max_height((max_height - ROW).max(ROW * 2.0))
        .auto_shrink([false, true])
        .show_rows(ui, ROW, len, |ui, range| {
            for i in range {
                let (name, offset, size) = row(i);
                ui.horizontal(|ui| {
                    cell(ui, widths[0], RichText::new(name).monospace());
                    cell(ui, widths[1], RichText::new(format!("0x{offset:X}")));
                    cell(
                        ui,
                        widths[2],
                        RichText::new(format!("0x{size:X}, {}", bytes_text(size))),
                    );
                });
            }
        });
}

/// The layout's header: magic, byte order, version, header size, sections, size.
fn header_facts(ui: &mut Ui, roles: &Roles, bytes: &[u8]) {
    let u16_at = |at: usize| {
        bytes
            .get(at..at + 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
    };
    let u32_at = |at: usize| {
        bytes
            .get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    heading(ui, "Header");
    let magic = bytes
        .get(..4)
        .filter(|m| m.iter().all(u8::is_ascii_graphic))
        .map_or("none".to_string(), |m| {
            String::from_utf8_lossy(m).into_owned()
        });
    let order = match bytes.get(4..6) {
        Some([0xFF, 0xFE]) => "little endian",
        Some([0xFE, 0xFF]) => "big endian",
        _ => "unknown",
    };
    let mut rows = vec![("Magic", magic), ("Byte order", order.to_string())];
    if let Some(v) = u32_at(8) {
        rows.push(("Version", format!("0x{v:08X}")));
    }
    if let Some(h) = u16_at(6) {
        rows.push(("Header size", bytes_text(usize::from(h))));
    }
    if let Some(n) = u32_at(0x10) {
        rows.push(("Sections", n.to_string()));
    }
    rows.push(("Size", bytes_text(bytes.len())));
    facts(ui, roles, "layout-header", &rows);
}

/// Today's Info tab: canvas, counts, what is drawn approximately, fonts, images (each with
/// Show) and Read again. Whether Read again and whether a Show was clicked.
fn layout_facts(ui: &mut Ui, roles: &Roles, open: &mut OpenLayout) -> (bool, bool) {
    let mut show = false;
    heading(ui, "Layout");
    ui.label(format!(
        "Canvas {} × {}",
        number_text(open.base.width),
        number_text(open.base.height)
    ));
    ui.label(format!(
        "{}, {}",
        count(open.base.panes.len(), "pane", "panes"),
        count(open.base.materials.len(), "material", "materials")
    ));
    let lines = open.approximations();
    if !lines.is_empty() {
        ui.add_space(6.0);
        heading(ui, "Drawn approximately");
        for line in lines {
            ui.label(RichText::new(line).color(roles.on_surface_variant));
        }
    }
    if !open.base.fonts.is_empty() {
        ui.add_space(6.0);
        heading(ui, "Fonts");
        for f in &open.base.fonts {
            let there = open.assets.fonts.contains_key(&f.to_ascii_lowercase());
            ui.label(if there {
                f.clone()
            } else {
                format!("{f} (not in the project)")
            });
        }
    }
    ui.add_space(6.0);
    heading(ui, "Images");
    let names = open.base.images.clone();
    if names.is_empty() {
        ui.label(RichText::new("none").color(roles.on_surface_variant));
    }
    for name in names {
        ui.horizontal(|ui| {
            let facts = open
                .assets
                .images
                .get(&name.to_ascii_lowercase())
                .map_or("missing".to_string(), |i| {
                    format!("{} × {}", i.width, i.height)
                });
            ui.label(format!("{name}, {facts}"));
            if ui
                .add_enabled(
                    open.entry_of(&name).is_some(),
                    egui::Button::new("Show").small(),
                )
                .on_hover_text("Show this image in the simple view's All images")
                .on_disabled_hover_text(open.why_not_listed(&name))
                .clicked()
            {
                open.show_images = true;
                open.go_to_image = Some(name.clone());
                show = true;
            }
        });
    }
    ui.add_space(6.0);
    let t = crate::look::of(ui);
    let again = ui
        .add(widgets::tonal(&t, "Read again").icon(Icon::Refresh))
        .on_hover_text("Read the file again: changed images show on the layout")
        .clicked();
    (again, show)
}

#[cfg(test)]
mod tests {
    use eframe::egui;
    use egui_kittest::kittest::Queryable;

    use super::super::layout::tests::{
        ARCHIVE, click_at, file, opened, pane, reachable, with_layouts,
    };
    use super::super::tests::{fixture, state_at};
    use crate::layout::Tab;
    use crate::state::{GuiState, Status};

    type H = egui_kittest::Harness<'static, GuiState>;

    fn expert(f: &super::super::tests::Fixture) -> H {
        let mut h = opened(f);
        pane(&mut h).expert = true;
        h.run();
        h
    }

    #[test]
    fn every_view_renders_in_light() {
        use super::super::tests::{assert_reads_in_light, to_light};
        let f = fixture();
        let mut h = opened(&f);
        to_light(&mut h);
        assert_reads_in_light(&h, &["menu.arc", "Expert"]);
        pane(&mut h).expert = true;
        h.run();
        for t in Tab::ALL {
            tab_button(&mut h, t.label()).click();
            h.run();
            assert_eq!(tab(&mut h), t);
            assert_reads_in_light(&h, &[t.label()]);
        }
    }

    /// The widths and colours of the closed lines `h` draws.
    fn closed_lines(h: &H) -> Vec<(f32, egui::Color32)> {
        h.output()
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::Path(path) if path.closed => match path.stroke.color {
                    egui::epaint::ColorMode::Solid(c) => Some((path.stroke.width, c)),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_chosen_pane_box_has_an_under_line_on_black_and_white_in_both_themes() {
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            for background in [
                crate::layout::Background::Black,
                crate::layout::Background::White,
            ] {
                let f = fixture();
                let mut h = expert(&f);
                h.state_mut().theme = theme.into();
                h.ctx.set_theme(theme);
                {
                    let open = pane(&mut h).open.as_mut().unwrap();
                    open.pane = Some(0);
                    open.background = background;
                }
                h.run();
                let m = crate::look::tokens(crate::look::DEFAULT_SEED, theme)
                    .roles
                    .mark_colours();
                let lines = closed_lines(&h);
                assert!(
                    lines.contains(&(4.0, m.selection_under)),
                    "{theme:?} {background:?} {lines:?}"
                );
                assert!(
                    lines.contains(&(2.0, m.selection)),
                    "{theme:?} {background:?} {lines:?}"
                );
            }
        }
    }

    /// The tab bar's button `label` (other buttons may carry the same words).
    fn tab_button<'a>(h: &'a mut H, label: &'a str) -> egui_kittest::Node<'a> {
        let row = h.get_by_label("Animations").rect().center().y;
        h.get_all_by_label(label)
            .find(|n| (n.rect().center().y - row).abs() < 2.0)
            .unwrap()
    }

    fn tab(h: &mut H) -> Tab {
        pane(h).open.as_ref().unwrap().tab
    }

    #[test]
    fn tabs_cycle() {
        let f = fixture();
        let mut h = expert(&f);
        for label in ["Layout", "Animations", "Tables", "File"] {
            assert!(h.query_all_by_label(label).next().is_some(), "{label}");
        }
        assert_eq!(tab(&mut h), Tab::Layout);
        for want in [Tab::Animations, Tab::Tables, Tab::File, Tab::Layout] {
            h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Tab);
            h.run();
            assert_eq!(tab(&mut h), want);
        }
        h.key_press_modifiers(
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
            egui::Key::Tab,
        );
        h.run();
        assert_eq!(tab(&mut h), Tab::File);
        tab_button(&mut h, "Tables").click();
        h.run();
        assert_eq!(tab(&mut h), Tab::Tables);
    }

    #[test]
    fn the_expert_view_reaches_save_in_a_small_window() {
        let f = fixture();
        with_layouts(&f);
        let mut h = super::super::tests::harness_sized(
            state_at(&f, "project/"),
            0.25,
            egui::vec2(1024.0, 700.0),
        );
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("menu.arc").click();
        h.run();
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Expert")
            .click();
        h.run();
        assert!(h.state().open.as_ref().unwrap().expert);
        assert!(reachable(&mut h, "Save to project"));
    }

    #[test]
    fn a_click_in_the_expert_picture_chooses_the_pane() {
        let f = fixture();
        let mut h = expert(&f);
        h.get_by_label("The layout's picture").click();
        h.run();
        assert_eq!(pane(&mut h).open.as_ref().unwrap().pane, Some(1));
        h.get_by_label("Kind");
    }

    #[test]
    fn inspector_edit_and_save_to_project() {
        let f = fixture();
        let mut h = expert(&f);
        let before = file(&f, ARCHIVE);
        h.get_by_label("back  picture").click();
        h.run();
        assert_eq!(pane(&mut h).open.as_ref().unwrap().pane, Some(1));
        assert!(h.query_all_by_label("Opacity").next().is_some());
        pane(&mut h)
            .open
            .as_mut()
            .unwrap()
            .edit_pane("back", |e| e.alpha = Some(0));
        h.run();
        assert_eq!(file(&f, ARCHIVE), before, "nothing written before Save");
        let open = pane(&mut h).open.as_ref().unwrap();
        assert_eq!(open.drawing.as_ref().unwrap().image.get(5, 5)[3], 0);
        h.get_by_label("Save to project").click();
        h.run();
        assert_ne!(file(&f, ARCHIVE), before);
        let open = pane(&mut h).open.as_ref().unwrap();
        assert!(!open.unsaved() && open.changed);
        assert_eq!(open.base.panes[1].alpha, 0, "as saved");
        assert_eq!(open.pane, Some(1), "the pane stays chosen");
        assert_eq!(open.tab, Tab::Layout, "the tab stays");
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
    fn every_expert_tab_draws() {
        let f = fixture();
        let mut h = expert(&f);
        for (tab, shows) in [
            ("Animations", "Edit keys: Not yet"),
            ("Tables", "Materials"),
            ("File", "Archive members"),
            ("Layout", "Outlines of the panes"),
        ] {
            tab_button(&mut h, tab).click();
            h.run();
            h.get_by_label(shows);
        }
        h.get_by_label("back  picture");
        h.get_by_label("Click a pane in the picture or the tree to change it.");
    }

    fn animations(f: &super::super::tests::Fixture) -> H {
        let mut h = expert(f);
        tab_button(&mut h, "Animations").click();
        h.run();
        h.get_by_label("fade").click();
        h.run();
        h
    }

    #[test]
    fn animation_keys_listed_and_value_at_frame() {
        let f = fixture();
        let mut h = animations(&f);
        {
            let open = pane(&mut h).open.as_ref().unwrap();
            assert_eq!(open.tracks.len(), 1);
            assert_eq!(open.tracks[0].owner, "back");
            assert_eq!(open.tracks[0].target(), "alpha");
        }
        h.get_by_label("CLVC alpha");
        h.get_by_label("Hermite, 2 keys");
        pane(&mut h).open.as_mut().unwrap().set_frame(5.0);
        h.run();
        h.get_by_label("Frame 5 of 10");
        // the track's value now, halfway down a flat-ended curve
        h.get_by_label("127.5");
        h.get_by_label_contains("CLVC alpha").click();
        h.run();
        assert_eq!(pane(&mut h).open.as_ref().unwrap().track, Some(0));
        h.get_by_label("255");
        // the frame of the last key, beside the animation's 10 frames
        assert_eq!(h.query_all_by_label("10").count(), 2);
        h.get_by_label("Edit keys: Not yet");
    }

    /// The shapes `swatches` paints for these colours.
    fn swatch_shapes(colors: [[u8; 4]; 6]) -> usize {
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            super::swatches(ui, 200.0, [0, 0, 0, 255], &colors);
        });
        out.textures_delta.clear();
        out.shapes.len()
    }

    #[test]
    fn translucent_swatches_sit_on_a_checkerboard() {
        let opaque = swatch_shapes([[255, 0, 0, 255]; 6]);
        let mut colors = [[255, 0, 0, 255]; 6];
        colors[2] = [255, 0, 0, 64];
        assert!(
            swatch_shapes(colors) > opaque,
            "the translucent swatch has squares under it"
        );
    }

    #[test]
    fn space_plays_and_arrows_step() {
        let f = fixture();
        let mut h = animations(&f);
        let playing = |h: &mut H| pane(h).open.as_ref().unwrap().playing;
        let frame = |h: &mut H| pane(h).open.as_ref().unwrap().frame;
        h.key_press(egui::Key::Space);
        h.step();
        assert!(playing(&mut h));
        h.key_press(egui::Key::Space);
        h.step();
        h.run();
        assert!(!playing(&mut h));
        let line = h.get_by_label("Timeline").rect();
        click_at(&mut h, line.left_center() + egui::vec2(2.0, 0.0));
        assert_eq!(frame(&mut h), 0.0);
        h.key_press(egui::Key::ArrowRight);
        h.run();
        h.key_press(egui::Key::ArrowRight);
        h.run();
        assert_eq!(frame(&mut h), 2.0);
        h.key_press(egui::Key::ArrowLeft);
        h.run();
        assert_eq!(frame(&mut h), 1.0);
        assert!(!playing(&mut h));
        // a click further along moves there
        click_at(&mut h, line.right_center() - egui::vec2(1.0, 0.0));
        assert!(frame(&mut h) >= 9.0);
    }

    #[test]
    fn space_plays_after_the_timeline_took_focus() {
        let f = fixture();
        let mut h = animations(&f);
        let line = h.get_by_label("Timeline").rect();
        click_at(&mut h, line.center());
        assert!(!pane(&mut h).open.as_ref().unwrap().playing);
        h.key_press(egui::Key::Space);
        h.step();
        assert!(
            pane(&mut h).open.as_ref().unwrap().playing,
            "Space plays after scrubbing"
        );
        h.key_press(egui::Key::Space);
        h.step();
        assert!(!pane(&mut h).open.as_ref().unwrap().playing);
    }

    #[test]
    fn space_on_a_focused_control_is_the_control_s() {
        let f = fixture();
        let mut h = animations(&f);
        let playing = |h: &mut H| pane(h).open.as_ref().unwrap().playing;
        let looped = pane(&mut h).open.as_ref().unwrap().looped;
        h.get_by_label("Loop").focus();
        h.run();
        h.key_press(egui::Key::Space);
        h.step();
        h.step();
        assert!(
            !playing(&mut h),
            "Space toggles the focused Loop, not playback"
        );
        assert_ne!(pane(&mut h).open.as_ref().unwrap().looped, looped);
        // with the focus on the timeline Space plays again
        h.get_by_label("Timeline").focus();
        h.run();
        h.key_press(egui::Key::Space);
        h.step();
        assert!(playing(&mut h));
    }

    #[test]
    fn leaving_the_animations_tab_or_expert_pauses() {
        let f = fixture();
        let mut h = animations(&f);
        let playing = |h: &mut H| pane(h).open.as_ref().unwrap().playing;
        h.key_press(egui::Key::Space);
        h.step();
        assert!(playing(&mut h));
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Tab);
        h.step();
        h.step();
        assert!(!playing(&mut h), "the Tables tab pauses it");
        h.run();
        pane(&mut h).open.as_mut().unwrap().tab = Tab::Animations;
        h.run();
        h.key_press(egui::Key::Space);
        h.step();
        assert!(playing(&mut h));
        pane(&mut h).expert = false;
        h.step();
        h.step();
        assert!(!playing(&mut h), "the simple view pauses it");
        h.run();
    }

    #[test]
    fn a_table_row_opens_its_pane_in_the_layout_tab_by_index() {
        use citrustool_texture::testing::{
            TestKind, TestMaterial, TestPane, darc_bytes, layout_bytes,
        };
        let f = fixture();
        with_layouts(&f);
        let mut root = TestPane::new("root", TestKind::Null, [40.0, 20.0]);
        root.children.push(TestPane::picture("twin", [10.0, 10.0]));
        root.children.push(TestPane::picture("twin", [20.0, 20.0]));
        let bytes = darc_bytes(&[(
            "blyt/twins.bclyt",
            layout_bytes([40.0, 20.0], &[], &[], &[TestMaterial::plain("mat")], &root),
        )]);
        let path = f.dir.path().join("project/0000/romfs/Layout/twins.arc");
        std::fs::write(path, bytes).unwrap();
        let mut h = super::super::tests::harness(state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("twins.arc").click();
        h.run();
        pane(&mut h).expert = true;
        h.run();
        tab_button(&mut h, "Tables").click();
        h.run();
        let twins: Vec<_> = h.get_all_by_label("twin").map(|n| n.rect()).collect();
        assert_eq!(twins.len(), 2);
        click_at(&mut h, twins[1].center());
        let open = pane(&mut h).open.as_ref().unwrap();
        assert_eq!(open.tab, Tab::Layout, "it opens in the Layout tab");
        assert_eq!(open.pane, Some(2), "the second twin, not the first");
    }

    #[test]
    fn tables_sort() {
        let f = fixture();
        let mut h = expert(&f);
        tab_button(&mut h, "Tables").click();
        h.run();
        let names = |h: &mut H| {
            let open = pane(h).open.as_mut().unwrap();
            open.tables()
                .0
                .iter()
                .map(|r| r.1.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&mut h), ["root", "back"], "file order first");
        assert!(h.query_all_by_label("mat").next().is_some());
        h.get_by_label("Name, pane").click();
        h.run();
        assert_eq!(names(&mut h), ["back", "root"]);
        h.get_by_label("Name, pane, ascending").click();
        h.run();
        assert_eq!(names(&mut h), ["root", "back"]);
        h.get_by_label("Name, pane, descending");
        h.get_by_label("Kind, pane").click();
        h.run();
        assert_eq!(names(&mut h), ["root", "back"], "null before picture");
        h.get_by_label("Name, material").click();
        h.run();
        h.get_by_label("Name, material, ascending");
        h.get_by_label("Name, pane");
    }

    #[test]
    fn file_tab_says_how_writing_back_works_and_where_used() {
        let f = fixture();
        let mut h = expert(&f);
        tab_button(&mut h, "File").click();
        h.run();
        h.get_by_label("Writing back");
        h.get_by_label_contains("patches in place");
        h.get_by_label("Where used");
        h.get_by_label("button.bclim: no layout of this archive shows it");
    }

    #[test]
    fn file_tab_lists_members() {
        let f = fixture();
        let mut h = expert(&f);
        tab_button(&mut h, "File").click();
        h.run();
        let p = pane(&mut h);
        let members = p.textures.layout_members(ARCHIVE).unwrap();
        assert_eq!(members.len(), 4);
        for m in &members {
            assert!(h.query_all_by_label(&m.path).next().is_some(), "{}", m.path);
            assert!(
                h.query_all_by_label(&format!("0x{:X}", m.offset))
                    .next()
                    .is_some(),
                "{}",
                m.path
            );
        }
        // the sections list draws the rows in view only
        assert!(h.query_all_by_label("Sections").next().is_some());
        for name in [
            "header",
            "lyt1",
            "mat1",
            "CLYT",
            "Bytes, start of the layout",
        ] {
            assert!(h.query_all_by_label(name).next().is_some(), "{name}");
        }
        h.get_by_label_contains("0000  43 4C 59 54");
        h.get_by_label("Canvas 40 × 20");
    }

    #[test]
    fn show_in_the_file_tab_goes_to_the_images() {
        let f = fixture();
        let mut h = super::super::layout::tests::screens(&f);
        pane(&mut h).expert = true;
        h.run();
        tab_button(&mut h, "File").click();
        h.run();
        // below "Writing back" and "Where used"
        h.get_by_label("Show").scroll_to_me();
        h.run();
        h.get_by_label("Show").click();
        h.run();
        let p = pane(&mut h);
        assert!(!p.expert, "the simple view shows it");
        let open = p.open.as_ref().unwrap();
        assert!(open.show_images);
        h.get_by_label_contains("Layout images");
    }

    /// A top-screen layout with a few panes and an animation of several tracks.
    fn with_demo(f: &super::super::tests::Fixture) {
        use citrustool_texture::pica::Format;
        use citrustool_texture::testing::{
            TestCurve, TestKind, TestMaterial, TestPane, anim_bytes, clim_bytes, darc_bytes,
            layout_bytes,
        };
        let picture = |name, material, colors, size: [f32; 2], at: [f32; 2]| {
            let mut pane = TestPane::new(name, TestKind::Picture { material, colors }, size);
            pane.translate = [at[0], at[1], 0.0];
            pane
        };
        let mut root = TestPane::new("RootPane", TestKind::Null, [400.0, 240.0]);
        root.children.push(picture(
            "P_Sky",
            0,
            [
                [90, 140, 220, 255],
                [90, 140, 220, 255],
                [230, 200, 140, 255],
                [230, 200, 140, 255],
            ],
            [400.0, 240.0],
            [0.0, 0.0],
        ));
        root.children.push(picture(
            "P_Logo",
            1,
            [[255; 4]; 4],
            [160.0, 60.0],
            [0.0, 60.0],
        ));
        let mut menu = TestPane::new("N_Menu", TestKind::Null, [200.0, 100.0]);
        menu.translate = [0.0, -50.0, 0.0];
        menu.children.push(picture(
            "P_BtnStart",
            2,
            [[240, 170, 60, 255]; 4],
            [120.0, 28.0],
            [0.0, 18.0],
        ));
        menu.children.push(picture(
            "P_BtnOptions",
            2,
            [[200, 200, 200, 255]; 4],
            [120.0, 28.0],
            [0.0, -18.0],
        ));
        root.children.push(menu);
        let layout = layout_bytes(
            [400.0, 240.0],
            &["logo.bclim", "button.bclim"],
            &[],
            &[
                TestMaterial::plain("M_Sky"),
                TestMaterial::with_image("M_Logo", 0),
                TestMaterial::with_image("M_Button", 1),
            ],
            &root,
        );
        let slide: TestCurve = (
            0,
            1,
            2,
            vec![(0.0, 120.0, 0.0), (20.0, 60.0, 0.0), (40.0, 60.0, 0.0)],
        );
        let fade: TestCurve = (0, 16, 2, vec![(0.0, 0.0, 0.0), (20.0, 255.0, 0.0)]);
        let grow: TestCurve = (
            0,
            6,
            2,
            vec![(20.0, 1.0, 0.0), (30.0, 1.2, 0.0), (40.0, 1.0, 0.0)],
        );
        let blink: TestCurve = (
            0,
            0,
            1,
            vec![(0.0, 1.0, 0.0), (30.0, 0.0, 0.0), (36.0, 1.0, 0.0)],
        );
        let anim = anim_bytes(
            60,
            true,
            &[],
            &[
                (
                    "P_Logo",
                    false,
                    vec![(b"CLPA", vec![slide]), (b"CLVC", vec![fade])],
                ),
                ("P_BtnStart", false, vec![(b"CLPA", vec![grow])]),
                ("P_BtnOptions", false, vec![(b"CLVI", vec![blink])]),
            ],
        );
        let path = f.dir.path().join("project").join(DEMO);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            path,
            darc_bytes(&[
                ("anim/title_in.bclan", anim),
                ("blyt/title.bclyt", layout),
                ("timg/button.bclim", clim_bytes(16, 16, Format::Rgba8)),
                ("timg/logo.bclim", clim_bytes(32, 16, Format::Rgba8)),
            ]),
        )
        .unwrap();
    }

    const DEMO: &str = "0000/romfs/Layout/title.arc";

    /// The four tabs in both themes, a synthetic layout, to `$CITRUSTOOL_PNG_DIR` (needs a
    /// GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_layout_expert_tabs() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        with_layouts(&f);
        with_demo(&f);
        for (look, theme, seed, size) in super::super::tests::looks() {
            for (tab, png) in [
                (Tab::Layout, "layout"),
                (Tab::Animations, "animations"),
                (Tab::Tables, "tables"),
                (Tab::File, "file"),
            ] {
                let mut state = state_at(&f, "project/");
                state.sync_form();
                state.open_files(Some(DEMO.into()));
                state.tick();
                state
                    .expert_views
                    .insert(citrustool::front::path::View::Layout);
                let mut h = super::super::tests::gpu_sized(state, theme, seed, size);
                h.run_steps(8);
                {
                    let p = pane(&mut h);
                    p.choose_anim(Some(0));
                    let open = p.open.as_mut().unwrap();
                    open.tab = tab;
                    open.pane = Some(3);
                    open.outlines = true;
                    open.track = Some(0);
                    open.set_frame(24.0);
                    if tab == Tab::Tables {
                        open.sort_by(false, 0);
                    }
                }
                h.run_steps(8);
                h.render()
                    .unwrap()
                    .save(dir.join(format!("{look}layout-{png}.png")))
                    .unwrap();
            }
        }
    }
}
