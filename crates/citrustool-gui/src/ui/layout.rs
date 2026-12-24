//! Layouts in the Files view and their expert view: the picture, its animations, the panes.

use eframe::egui::{self, Color32, FontFamily, RichText, Ui};

use crate::icons::Icon;
use crate::layout::{Background, FRAMES_PER_SECOND, LayoutPane, OpenLayout, Screen, panes_showing};
use crate::scheme::Roles;
use crate::state::{GuiState, Status};
use crate::theme::MEDIUM;
use crate::widgets;
use citrustool::front::text::count;

/// The room the simple view needs; a smaller window scrolls it.
const MIN: egui::Vec2 = egui::vec2(560.0, 380.0);

/// What the animations, buttons and status below the screens are guessed to take before they
/// were first drawn; after that their measured height counts.
const FIRST_GUESS_BELOW: f32 = 120.0;

/// The archive's layouts in the Files view's right column. `images`: it has images to show too.
/// Returns false when the pane cannot open.
pub(super) fn pane(
    ui: &mut Ui,
    roles: &Roles,
    state: &mut GuiState,
    path: &str,
    images: bool,
) -> bool {
    // an image of this archive chosen in the explorer shows among its images
    let go_to_image = images && state.go_to_image.as_ref().is_some_and(|(d, _)| d == path);
    let t = crate::look::of(ui);
    let mut go_to_layout = state.go_to_layout.take();
    let Some(pane) = state.layout_pane() else {
        return false;
    };
    pane.choose_entry(path, &mut go_to_layout);
    if go_to_image && let Some(open) = pane.open.as_mut() {
        open.show_images = true;
    }
    let name = path.rsplit('/').next().unwrap_or(path).to_string();
    if let Some((_, why)) = pane.load_error.clone().filter(|(f, _)| f == path) {
        ui.label(RichText::new(&name).family(FontFamily::Name(MEDIUM.into())));
        ui.label(RichText::new(format!("This layout cannot be read: {why}")).color(roles.warning));
        // what else the archive holds still shows
        return if images {
            ui.add_space(6.0);
            super::texture::pane(ui, roles, state, path)
        } else {
            true
        };
    }
    let Some(open) = pane.open.as_mut() else {
        return true;
    };
    // back from the expert view: what played there stops
    if open.in_expert {
        open.in_expert = false;
        open.play(false);
    }
    if images {
        let tabs = [(false, "Layout"), (true, "All images")];
        widgets::segmented(ui, &t, &tabs, &mut open.show_images);
        ui.add_space(4.0);
        if open.show_images {
            let go_to = open.go_to_image.take();
            status(ui, roles, pane);
            let shown = super::texture::pane(ui, roles, state, path);
            if let Some(image) = go_to
                && let Some(open) = state.texture_pane().and_then(|t| t.open.as_mut())
                && let Some(at) = open.images.iter().position(|(e, _)| {
                    // the file name whole, in any case, as `entry_of` matches it
                    e.inner
                        .as_deref()
                        .and_then(|i| i.rsplit('/').next())
                        .is_some_and(|name| name.eq_ignore_ascii_case(&image))
                })
            {
                open.selected = at;
            }
            return shown;
        }
    }
    super::at_least(ui, "layout-simple", MIN, |ui| {
        let Some(open) = pane.open.as_mut() else {
            return;
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(&name).family(FontFamily::Name(MEDIUM.into())));
            ui.label(
                RichText::new(format!(
                    "{}, {}",
                    count(open.layouts.len(), "layout", "layouts"),
                    count(open.anims.len(), "animation", "animations"),
                ))
                .color(roles.on_surface_variant),
            );
        });
        ui.add_space(6.0);
        layout_choice(ui, pane);
        let Some(open) = pane.open.as_mut() else {
            return;
        };
        open.refresh(ui.ctx());
        let width = ui.available_width();
        let height = ui.available_height();
        let side = (width * 0.2).clamp(214.0, 260.0);
        let r = &t.roles;
        let cards = [
            (
                r.surface_container_low,
                width - side - crate::look::SIZE.gap,
            ),
            (r.surface_container, 0.0),
        ];
        super::columns(ui, height, cards, |ui, column| {
            if column == 0 {
                screens_card(ui, roles, pane);
            } else {
                screen_images(ui, roles, pane);
            }
        });
    });
    true
}

/// The screens on their ground, and under them the animations and the buttons.
fn screens_card(ui: &mut Ui, roles: &Roles, pane: &mut LayoutPane) {
    let t = crate::look::of(ui);
    let bottom = ui.max_rect().bottom();
    // the screens take what the controls below them, as last drawn, leave
    let below_id = ui.scope_id().with("layout-below");
    let below = ui
        .data(|d| d.get_temp::<f32>(below_id))
        .unwrap_or(FIRST_GUESS_BELOW);
    egui::ScrollArea::vertical()
        .id_salt("layout-screens-card")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let room = bottom - ui.max_rect().top() - below - 8.0;
            super::picture_well(ui, |ui, dark| {
                let room = (room - 2.0 * super::WELL_MARGIN).max(120.0);
                screens(
                    ui,
                    (roles, dark),
                    pane,
                    egui::vec2(ui.available_width(), room),
                );
            });
            let drawn = ui
                .scope(|ui| {
                    animations(ui, roles, pane, 96.0);
                    ui.add_space(6.0);
                    let mut restore = false;
                    ui.horizontal_wrapped(|ui| {
                        save_buttons(ui, pane);
                        if pane.open.as_ref().is_some_and(|o| o.changed)
                            && ui
                                .add(widgets::text(&t, "Restore original").icon(Icon::History))
                                .on_hover_text("Put this file back as unpacked")
                                .clicked()
                        {
                            restore = true;
                        }
                    });
                    if restore {
                        pane.restore();
                    }
                    status(ui, roles, pane);
                })
                .response
                .rect
                .height();
            if (drawn - below).abs() > 0.5 {
                ui.data_mut(|d| d.insert_temp(below_id, drawn));
                ui.ctx().request_repaint();
            }
        });
}

/// Draws a layout's picture `texture` fitted into a screen frame of `frame` points, labelled
/// `label`; returns the response, where the picture lies and its scale.
fn screen_frame(
    ui: &mut Ui,
    roles: &Roles,
    label: &str,
    frame: egui::Vec2,
    (texture, size): (&egui::TextureHandle, [usize; 2]),
    background: Background,
) -> (egui::Response, egui::Rect, f32) {
    let (rect, response) = ui.allocate_exact_size(frame, egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, label));
    fill_background(ui, roles, rect, background);
    let [w, h] = size.map(|v| v.max(1) as f32);
    let fit = (frame.x / w).min(frame.y / h);
    let image = egui::Rect::from_center_size(rect.center(), egui::vec2(w, h) * fit);
    ui.painter().image(
        texture.id(),
        image,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    ui.painter().rect_stroke(
        rect,
        0.0,
        egui::Stroke::new(1.0, roles.outline_variant),
        egui::StrokeKind::Outside,
    );
    (response, image, fit)
}

/// Outlines `panes` of a picture at `image`, scaled by `fit`.
fn outline_panes(
    ui: &Ui,
    roles: &Roles,
    clip: egui::Rect,
    image: egui::Rect,
    fit: f32,
    corners: &[[[f32; 2]; 4]],
    panes: &[usize],
) {
    let painter = ui.painter_at(clip);
    for c in panes.iter().filter_map(|&i| corners.get(i)) {
        let [a, b, c_, d] = c.map(|c| image.min + egui::vec2(c[0], c[1]) * fit);
        super::selection_box(&painter, roles, vec![a, b, d, c_]);
    }
}

/// The pixel of a picture at `image`, scaled by `fit`, under `pos`; None outside it.
fn pixel_at(pos: egui::Pos2, image: egui::Rect, fit: f32) -> Option<(usize, usize)> {
    image.contains(pos).then(|| {
        let at = (pos - image.min) / fit;
        (at.x.max(0.0) as usize, at.y.max(0.0) as usize)
    })
}

/// Both screens at one scale, side by side when that draws them larger, else top above bottom
/// as on the console; or the one screen the archive has layouts for; or a part, alone in a
/// plain frame at its own size (up to twice). A click chooses the image under it; on the other
/// screen it also shows that layout. `ground` colours the words on the picture's ground.
fn screens(ui: &mut Ui, (roles, ground): (&Roles, &Roles), pane: &mut LayoutPane, max: egui::Vec2) {
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let ctx = ui.ctx().clone();
    let Some(texture) = open.texture(&ctx) else {
        return;
    };
    let size = open.picture_size();
    let here = open.screen();
    let path = open.path.clone();
    let other = open
        .other
        .as_mut()
        .map(|o| (o.index, o.texture(&ctx, &path)));
    let (caption, gap) = (22.0, 16.0);
    let room = egui::vec2(max.x, max.y - 20.0);
    let (scale, side_by_side) = match here {
        Some(_) if other.is_some() => {
            let beside = ((room.x - gap) / 720.0).min((room.y - caption) / 240.0);
            let stacked = (room.x / 400.0).min((room.y - 2.0 * caption) / 480.0);
            (beside.max(stacked), beside >= stacked)
        }
        Some(screen) => {
            let [w, h] = screen.size();
            ((room.x / w).min((room.y - caption) / h), false)
        }
        None => {
            let [w, h] = [open.base.width.max(1.0), open.base.height.max(1.0)];
            ((room.x / w).min((room.y - caption) / h).min(2.0), false)
        }
    };
    let scale = scale.max(0.05);
    let short = |l: &str| l.rsplit('/').next().unwrap_or(l).to_string();
    ui.label(RichText::new("Click an image to choose it").color(ground.on_surface_variant));
    let mut switch = None;
    let mut draw_one = |ui: &mut Ui, slot: Option<Screen>| {
        if slot == here {
            let layout = short(&open.layouts[open.chosen]);
            let (frame, label, caption) = match slot {
                Some(screen) => {
                    let [w, h] = screen.size();
                    (
                        egui::vec2(w, h) * scale,
                        screen.name().to_string(),
                        format!("{}, {layout}, shown", screen.name()),
                    )
                }
                None => {
                    let (w, h) = (open.base.width, open.base.height);
                    (
                        egui::vec2(w.max(1.0), h.max(1.0)) * scale,
                        "Layout part".to_string(),
                        format!("Layout part, {w} × {h}, {layout}, not a whole screen"),
                    )
                }
            };
            ui.vertical(|ui| {
                let (response, image, fit) =
                    screen_frame(ui, roles, &label, frame, (&texture, size), open.background);
                if let Some(chosen) = &open.image {
                    // as the click picks: on the posed layout, hidden panes left out
                    let panes = panes_showing(&open.posed(), chosen);
                    outline_panes(ui, roles, response.rect, image, fit, &open.corners, &panes);
                }
                if response.clicked()
                    && let Some(drawing) = open.drawing.clone()
                {
                    let at = response
                        .interact_pointer_pos()
                        .and_then(|pos| pixel_at(pos, image, fit));
                    open.pane = at.and_then(|(x, y)| drawing.pane_at(x, y));
                    open.image = at
                        .and_then(|(x, y)| drawing.image_at(&open.posed(), x, y))
                        .map(|n| n.to_ascii_lowercase());
                }
                ui.label(
                    RichText::new(caption)
                        .small()
                        .color(ground.on_surface_variant),
                );
            });
        } else if let (Some(screen), Some((index, texture)), Some(o)) =
            (slot, &other, open.other.as_ref())
        {
            let layout = short(&open.layouts[*index]);
            let [w, h] = screen.size();
            ui.vertical(|ui| {
                let (response, image, fit) = screen_frame(
                    ui,
                    roles,
                    screen.name(),
                    egui::vec2(w, h) * scale,
                    (texture, [o.drawing.image.width, o.drawing.image.height]),
                    open.background,
                );
                if let Some(chosen) = &open.image {
                    let panes = panes_showing(&o.layout, chosen);
                    outline_panes(ui, roles, response.rect, image, fit, &o.corners, &panes);
                }
                let response = response.on_hover_text("Click to show this layout");
                if response.clicked() {
                    let at = response
                        .interact_pointer_pos()
                        .and_then(|pos| pixel_at(pos, image, fit));
                    let image = at
                        .and_then(|(x, y)| o.drawing.image_at(&o.layout, x, y))
                        .map(|n| n.to_ascii_lowercase());
                    switch = Some((*index, image));
                }
                ui.label(
                    RichText::new(format!("{}, {layout}", screen.name()))
                        .small()
                        .color(ground.on_surface_variant),
                );
            });
        }
    };
    let slots: &[Option<Screen>] = if here.is_none() {
        &[None]
    } else {
        &[Some(Screen::Top), Some(Screen::Bottom)]
    };
    if side_by_side {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for &slot in slots {
                draw_one(ui, slot);
            }
        });
    } else {
        for &slot in slots {
            draw_one(ui, slot);
        }
    }
    if let Some((index, image)) = switch {
        pane.choose_layout(index);
        if let Some(open) = pane.open.as_mut()
            && open.chosen == index
        {
            open.image = image;
        }
    }
}

/// The images of the screens shown, with thumbnails; the chosen one can be replaced or saved.
fn screen_images(ui: &mut Ui, roles: &Roles, pane: &mut LayoutPane) {
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let t = crate::look::of(ui);
    // the list leaves what the chosen image below it, as last drawn, takes
    let below_id = ui.scope_id().with("layout-image-below");
    let below: f32 = ui.data(|d| d.get_temp(below_id)).unwrap_or(190.0);
    ui.label(RichText::new("Images on this screen").family(FontFamily::Name(MEDIUM.into())));
    ui.add_space(4.0);
    let listed = open.screen_images().to_vec();
    if listed.is_empty() {
        ui.label(RichText::new("These layouts show no images.").color(roles.on_surface_variant));
    }
    let ctx = ui.ctx().clone();
    let mut chosen = None;
    egui::ScrollArea::vertical()
        .id_salt(("layout-images", &open.path))
        .max_height((ui.available_height() - below).max(60.0))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (name, on) in &listed {
                let stem = stem_of(name);
                let is = open.image.as_deref() == Some(name.as_str());
                ui.horizontal(|ui| {
                    let size = egui::vec2(40.0, 40.0);
                    // the thumbnail shows the image as the drawing has it, decoded once
                    let lower = name.to_ascii_lowercase();
                    match open.assets.images.get(&lower) {
                        Some(image) => {
                            let key = format!("layout-thumb-{}-{lower}", open.path);
                            let thumb = open.thumbs.entry(lower).or_insert_with(|| {
                                ctx.load_texture(
                                    key,
                                    crate::texture::view(image, crate::texture::Channel::Rgba),
                                    egui::TextureOptions::LINEAR,
                                )
                            });
                            let [w, h] = thumb.size().map(|v| v.max(1) as f32);
                            let fit = (size.x / w).min(size.y / h);
                            let (rect, response) =
                                ui.allocate_exact_size(size, egui::Sense::click());
                            response.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::Role::Image,
                                    true,
                                    is,
                                    format!("Thumbnail of {stem}"),
                                )
                            });
                            super::texture::checkerboard(ui, roles, rect);
                            ui.painter().image(
                                thumb.id(),
                                egui::Rect::from_center_size(rect.center(), egui::vec2(w, h) * fit),
                                egui::Rect::from_min_max(
                                    egui::pos2(0.0, 0.0),
                                    egui::pos2(1.0, 1.0),
                                ),
                                Color32::WHITE,
                            );
                            if is {
                                ui.painter().rect_stroke(
                                    rect,
                                    0.0,
                                    egui::Stroke::new(2.0, roles.primary),
                                    egui::StrokeKind::Outside,
                                );
                            }
                            if response.clicked() {
                                chosen = Some(name.clone());
                            }
                        }
                        None => {
                            ui.allocate_exact_size(size, egui::Sense::hover());
                        }
                    }
                    ui.vertical(|ui| {
                        if widgets::dense_row(ui, &t, &stem, None, is).clicked() {
                            chosen = Some(name.clone());
                        }
                        let tags = on.iter().map(|s| s.tag()).collect::<Vec<_>>().join(", ");
                        // under the name, not under the row's pill
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.add_space(12.0);
                            ui.label(RichText::new(tags).small().color(roles.on_surface_variant));
                        });
                    });
                });
            }
        });
    if let Some(name) = chosen {
        open.image = Some(name);
    }
    let drawn = ui
        .scope(|ui| chosen_image(ui, roles, pane))
        .response
        .rect
        .height()
        + ui.spacing().item_spacing.y;
    if (drawn - below).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(below_id, drawn));
        ui.ctx().request_repaint();
    }
}

/// The chosen image: its facts, replacing and saving it.
fn chosen_image(ui: &mut Ui, roles: &Roles, pane: &mut LayoutPane) {
    let t = crate::look::of(ui);
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    super::rule(ui);
    let Some(name) = open.image.clone() else {
        ui.label(
            RichText::new("Click an image on a screen or in this list to choose it")
                .color(roles.on_surface_variant),
        );
        return;
    };
    let stem = stem_of(&name);
    ui.label(
        RichText::new(format!("Chosen image: {stem}")).family(FontFamily::Name(MEDIUM.into())),
    );
    let path = open.path.clone();
    let Some(entry) = pane.chosen_entry() else {
        ui.label(RichText::new("This image was not found.").color(roles.on_surface_variant));
        return;
    };
    ui.label(RichText::new(entry.facts_list()).color(roles.on_surface_variant));
    if !entry.file.starts_with(&path) {
        let file = entry.file.rsplit("::").next().unwrap_or(&entry.file);
        ui.label(
            RichText::new(format!("In {file}, which other layouts use too"))
                .color(roles.on_surface_variant),
        );
    }
    let mut replace = None;
    let mut save = None;
    ui.vertical(|ui| {
        if ui
            .add(widgets::filled(&t, "Replace with a PNG…").full_width())
            .on_hover_text("A PNG of the same size; the file keeps the image's format")
            .clicked()
        {
            replace = rfd::FileDialog::new()
                .add_filter("PNG", &["png"])
                .pick_file();
        }
        if ui
            .add(widgets::tonal(&t, "Save as PNG…").full_width())
            .on_hover_text("Write this image, full size, outside the project")
            .clicked()
        {
            save = rfd::FileDialog::new()
                .add_filter("PNG", &["png"])
                .set_file_name(format!("{stem}.png"))
                .save_file();
        }
    });
    if let Some(png) = replace {
        pane.replace_image(&png);
    }
    if let Some(target) = save {
        pane.save_image(&target);
    }
}

/// An image file's name without its extension (".bclim", ".bflim", …).
fn stem_of(name: &str) -> String {
    name.rsplit_once('.')
        .map_or(name, |(stem, _)| stem)
        .to_string()
}

pub(super) fn status(ui: &mut Ui, roles: &Roles, pane: &mut LayoutPane) {
    let t = crate::look::of(ui);
    pane.poll_saving();
    if let Some(job) = &pane.saving {
        let done = job.done.load(std::sync::atomic::Ordering::Relaxed);
        ui.horizontal(|ui| {
            ui.label(format!("Saving frame {done} of {}…", job.total));
            if ui.add(widgets::tonal(&t, "Stop")).clicked() {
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
                ui.label(RichText::new(line).color(roles.on_surface_variant));
            }
            Status::Error(line) => {
                ui.label(RichText::new(line).color(roles.warning));
            }
        }
    }
    if pane.open.as_ref().is_some_and(OpenLayout::unsaved) {
        ui.label(RichText::new("Changes not saved: Expert view, Layout").color(roles.warning));
    }
}

pub(super) fn save_buttons(ui: &mut Ui, pane: &mut LayoutPane) {
    let t = crate::look::of(ui);
    let Some(open) = pane.open.as_ref() else {
        return;
    };
    let (moving, busy) = (open.anim.is_some(), pane.saving.is_some());
    let mut picture = None;
    let mut animation = None;
    if ui
        .add(widgets::tonal(&t, "Save picture…").icon(Icon::Download))
        .on_hover_text("Write what is shown as a PNG")
        .clicked()
    {
        picture = rfd::FileDialog::new()
            .add_filter("PNG", &["png"])
            .set_file_name("layout.png")
            .save_file();
    }
    if ui
        .add_enabled(
            moving && !busy,
            widgets::tonal(&t, "Save animation…").icon(Icon::Movie),
        )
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
pub(super) fn layout_choice(ui: &mut Ui, pane: &mut LayoutPane) {
    let Some(open) = pane.open.as_ref() else {
        return;
    };
    if open.layouts.len() < 2 {
        return;
    }
    let t = crate::look::of(ui);
    let short = |l: &str| l.rsplit('/').next().unwrap_or(l).to_string();
    let mut chosen = None;
    super::editor::field_row(ui, |ui| {
        let label = ui.label("Which layout");
        let width = (ui.available_width() - 16.0).clamp(120.0, 320.0);
        let id = format!("layout-choice-{}", open.path);
        let shown = short(&open.layouts[open.chosen]);
        widgets::select(ui, &t, &id, &shown, width, |ui| {
            for (i, l) in open.layouts.iter().enumerate() {
                let label = match open.screens.get(i).copied().flatten() {
                    Some(screen) => format!("{}, {}", short(l), screen.tag()),
                    None => short(l),
                };
                if ui.selectable_label(i == open.chosen, label).clicked() {
                    chosen = Some(i);
                }
            }
        })
        .labelled_by(label.id);
    });
    if let Some(i) = chosen {
        pane.choose_layout(i);
    }
    ui.add_space(4.0);
}

pub(super) fn fill_background(ui: &Ui, roles: &Roles, rect: egui::Rect, background: Background) {
    match background {
        Background::Checkers => super::texture::checkerboard(ui, roles, rect),
        Background::Black => {
            ui.painter().rect_filled(rect, 0.0, Color32::BLACK);
        }
        Background::White => {
            ui.painter().rect_filled(rect, 0.0, Color32::WHITE);
        }
    }
}

/// The animations, with a filter, and the controls for the chosen one.
fn animations(ui: &mut Ui, roles: &Roles, pane: &mut LayoutPane, height: f32) {
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    if open.anims.is_empty() {
        ui.label(RichText::new("This layout has no animations.").color(roles.on_surface_variant));
        return;
    }
    let t = crate::look::of(ui);
    let chosen_now = open.anim.as_ref().map(|(i, _)| *i);
    let mut chosen = None;
    if open.anims.len() > 8 {
        ui.add(super::tall_text_input(
            egui::TextEdit::singleline(&mut open.filter)
                .hint_text("Find an animation")
                .desired_width(180.0),
        ));
    }
    let filter = open.filter.to_lowercase();
    egui::ScrollArea::vertical()
        .id_salt(("layout-anims", &open.path, open.chosen))
        .max_height(height)
        .auto_shrink([false, true])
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
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    if open.anim.is_none() {
        return;
    }
    let end = open.frames();
    ui.horizontal_wrapped(|ui| {
        if open.playing {
            let pause = widgets::tonal(&t, "Pause").icon(Icon::Pause);
            if ui.add(pause).clicked() {
                open.play(false);
            }
        } else if ui
            .add(widgets::filled(&t, "Play").icon(Icon::PlayArrow))
            .clicked()
        {
            open.play(true);
        }
        if ui
            .add(widgets::icon_button(&t, Icon::ChevronLeft, "<"))
            .on_hover_text("One frame back")
            .clicked()
        {
            open.play(false);
            let frame = open.frame.floor() - 1.0;
            open.set_frame(frame);
        }
        if ui
            .add(widgets::icon_button(&t, Icon::ChevronRight, ">"))
            .on_hover_text("One frame on")
            .clicked()
        {
            open.play(false);
            let frame = open.frame.floor() + 1.0;
            open.set_frame(frame);
        }
        // whole frames, or a slider that rounds would call each frame played a change
        let mut frame = open.frame.floor();
        let changed = ui
            .allocate_ui(egui::vec2(190.0, t.size.chip), |ui| {
                ui.horizontal(|ui| {
                    ui.label("frame");
                    widgets::Slider::new(&t, 0.0..=end, "frame")
                        .step(1.0)
                        .width(100.0)
                        .dense()
                        .show_with_value(ui, &mut frame)
                        .changed()
                })
                .inner
            })
            .inner;
        if changed {
            open.play(false);
            open.set_frame(frame);
        }
        widgets::switch(ui, &t, &mut open.looped, "Loop");
        ui.label(
            RichText::new(format!("{:.1} s", end / FRAMES_PER_SECOND))
                .color(roles.on_surface_variant),
        );
    });
}

#[cfg(test)]
pub(crate) mod tests {
    use egui_kittest::kittest::Queryable;

    use super::super::tests::{Fixture, fixture, harness, state_at};
    use crate::state::{GuiState, Status};
    use citrustool_texture::pica::Format;
    use citrustool_texture::testing::{
        TestCurve, TestKind, TestMaterial, TestPane, anim_bytes, clim_bytes, darc_bytes,
        layout_bytes,
    };

    pub(crate) const ARCHIVE: &str = "0000/romfs/Layout/menu.arc";
    const ALONE: &str = "0000/romfs/Layout/plain.arc";

    fn screen(name: &'static str) -> Vec<u8> {
        let mut root = TestPane::new("root", TestKind::Null, [40.0, 20.0]);
        root.children.push(TestPane::picture(name, [40.0, 20.0]));
        layout_bytes([40.0, 20.0], &[], &[], &[TestMaterial::plain("mat")], &root)
    }

    pub(crate) fn with_layouts(f: &Fixture) {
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

    pub(crate) fn opened(f: &Fixture) -> egui_kittest::Harness<'static, GuiState> {
        with_layouts(f);
        let mut harness = harness(state_at(f, "project/"));
        harness.get_by_label("Files (F)").click();
        harness.run();
        harness.get_by_label("menu.arc").click();
        harness.run();
        harness
    }

    /// Whether the node labelled `label`, scrolled into view, lies above the bottom bar.
    pub(crate) fn reachable(h: &mut egui_kittest::Harness<'static, GuiState>, label: &str) -> bool {
        h.get_by_label(label).scroll_to_me();
        h.run();
        let bar = h
            .get_by_label_contains("changed since unpacking")
            .rect()
            .top();
        h.get_by_label(label).rect().bottom() <= bar
    }

    pub(crate) fn pane<'a>(
        h: &'a mut egui_kittest::Harness<'static, GuiState>,
    ) -> &'a mut crate::layout::LayoutPane {
        &mut h.state_mut().layout_panes[0]
    }

    pub(crate) fn file(f: &Fixture, rel: &str) -> Vec<u8> {
        std::fs::read(f.dir.path().join("project").join(rel)).unwrap()
    }

    #[test]
    fn an_archive_with_layouts_carries_the_tag_and_shows_the_picture() {
        let f = fixture();
        let mut h = opened(&f);
        assert!(!h.get_all_by_label("Layout").collect::<Vec<_>>().is_empty());
        h.get_by_label("2 layouts, 1 animation");
        h.get_by_label("Layout part");
        let open = pane(&mut h).open.as_ref().unwrap();
        assert_eq!(open.drawing.as_ref().unwrap().image.get(5, 5), [255; 4]);
    }

    /// An e-manual's page is taller than a graphics card may take: the picture is thinned out for
    /// it, a click still finds the pane at its place.
    #[test]
    fn a_page_taller_than_the_graphics_card_takes_shows() {
        let f = fixture();
        with_layouts(&f);
        let mut root = TestPane::new("root", TestKind::Null, [320.0, 5000.0]);
        root.children
            .push(TestPane::picture("back", [320.0, 5000.0]));
        let mat = [TestMaterial::plain("mat")];
        let page = layout_bytes([320.0, 5000.0], &[], &[], &mat, &root);
        let project = f.dir.path().join("project");
        std::fs::write(
            project.join(ARCHIVE),
            darc_bytes(&[("blyt/page.bclyt", page)]),
        )
        .unwrap();
        let mut h = harness(state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("menu.arc").click();
        h.run();
        let ctx = h.ctx.clone();
        let side = ctx.input(|i| i.max_texture_side);
        let open = pane(&mut h).open.as_mut().unwrap();
        let shown = open.texture(&ctx).unwrap().size();
        assert!(shown[1] <= side && shown[0] <= shown[1], "{shown:?}");
        assert_eq!(open.drawing.as_ref().unwrap().image.height, 5000);
        h.get_by_label("Layout part").click();
        h.run();
        assert!(pane(&mut h).open.as_ref().unwrap().pane.is_some());
        h.state_mut().layout_panes[0].expert = true;
        h.run();
    }

    /// An image of a SARC is a member of its own: the layout still shows, replaces and saves it.
    #[test]
    fn an_image_beside_the_layouts_in_a_sarc_is_replaced_from_the_layout() {
        let f = fixture();
        let project = f.dir.path().join("project");
        let mut root = TestPane::new("root", TestKind::Null, [40.0, 20.0]);
        root.children.push(TestPane::picture("back", [40.0, 20.0]));
        let mat = [TestMaterial::with_image("mat", 0)];
        let layout = layout_bytes([40.0, 20.0], &["Aa.bclim"], &[], &mat, &root);
        let image = clim_bytes(8, 8, Format::Rgba8);
        let ui = citrustool_archive::testing::sarc_bytes(
            false,
            0x80,
            &[("#Aa.bclim", &image), ("#one.bclyt", &layout)],
        );
        let rel = "0000/romfs/ui.sarc";
        std::fs::write(project.join(rel), &ui).unwrap();
        let mut p = crate::layout::LayoutPane::open(&project).unwrap();
        p.choose(rel);
        assert!(p.chosen_entry().is_none(), "none chosen yet");
        p.open.as_mut().unwrap().image = Some("Aa.bclim".into());
        let entry = p.chosen_entry().unwrap();
        assert!(entry.file.starts_with(&format!("{rel}::")), "{entry:?}");
        let hash = citrustool_archive::sarc::hash_segment(citrustool_archive::sarc::hash(
            b"one.bclyt",
            citrustool_archive::sarc::MULTIPLIER,
        ));
        let uses = p.file_facts().unwrap().uses.clone();
        assert_eq!(uses, [("Aa.bclim".to_string(), vec![hash])]);
        let why = p.open.as_ref().unwrap().why_not_listed("Aa.bclim");
        assert!(why.contains("a member of its own"), "{why}");
        let red = citrustool_texture::pica::Rgba {
            width: 8,
            height: 8,
            pixels: vec![[255, 0, 0, 255]; 64],
        };
        let png = f.dir.path().join("red.png");
        citrustool_texture::folder::write_png(&png, &red).unwrap();
        p.replace_image(&png);
        let open = p.open.as_ref().unwrap();
        assert!(
            matches!(&open.status, Some(Status::Info(l)) if l.starts_with("Replaced")
            && l.ends_with("Restore original brings the file back"))
        );
        assert_eq!(open.assets.images["aa.bclim"].pixels, red.pixels);
        assert!(open.changed, "Restore original is offered");
        let saved = f.dir.path().join("saved.png");
        p.save_image(&saved);
        assert_eq!(
            citrustool_texture::folder::read_png(&saved).unwrap().pixels,
            red.pixels
        );
        p.restore();
        let open = p.open.as_ref().unwrap();
        assert!(!open.changed);
        assert_ne!(open.assets.images["aa.bclim"].pixels, red.pixels);
        assert_eq!(std::fs::read(project.join(rel)).unwrap(), ui);
    }

    /// An e-manual's page takes its images from an archive beside it: the change is there, and
    /// so is its original.
    #[test]
    fn an_image_in_the_archive_beside_says_where_it_was_replaced() {
        let f = fixture();
        let project = f.dir.path().join("project");
        let mut root = TestPane::new("root", TestKind::Null, [40.0, 20.0]);
        root.children.push(TestPane::picture("back", [40.0, 20.0]));
        let mat = [TestMaterial::with_image("mat", 0)];
        let page = layout_bytes([40.0, 20.0], &["a.bclim", "b.bclim"], &[], &mat, &root);
        let image = clim_bytes(8, 8, Format::Rgba8);
        let manual = darc_bytes(&[
            ("EUR_en_large.arc", darc_bytes(&[("blyt/p.bclyt", page)])),
            ("EUR_en_texture.arc", darc_bytes(&[("timg/a.bclim", image)])),
        ]);
        std::fs::write(project.join("0000/romfs/Manual.bcma"), manual).unwrap();
        let (own, other) = (
            "0000/romfs/Manual.bcma::EUR_en_large.arc",
            "0000/romfs/Manual.bcma::EUR_en_texture.arc",
        );
        let mut p = crate::layout::LayoutPane::open(&project).unwrap();
        p.choose(own);
        let open = p.open.as_mut().unwrap();
        assert!(open.why_not_listed("a.bclim").contains("beside this one"));
        assert!(open.why_not_listed("b.bclim").contains("neither"));
        open.image = Some("a.bclim".into());
        assert_eq!(p.chosen_entry().unwrap().file, other);
        let png = f.dir.path().join("red.png");
        let red = citrustool_texture::pica::Rgba {
            width: 8,
            height: 8,
            pixels: vec![[255, 0, 0, 255]; 64],
        };
        citrustool_texture::folder::write_png(&png, &red).unwrap();
        p.replace_image(&png);
        let Some(Status::Info(line)) = &p.open.as_ref().unwrap().status else {
            panic!("not replaced");
        };
        assert!(
            line.ends_with(
                "in EUR_en_texture.arc, beside this archive; to undo it, restore the original there"
            ),
            "{line}"
        );
        assert!(!p.textures.changed(own) && p.textures.changed(other));
        assert!(p.textures.restore(other).unwrap());
    }

    /// An archive inside another one is read again when the file around it changed.
    #[test]
    fn a_change_around_an_inner_archive_is_seen() {
        let f = fixture();
        with_layouts(&f);
        let full = f.dir.path().join("project/0000/romfs/Layout/all.sarc");
        let inner = |name| darc_bytes(&[("blyt/a.bclyt", screen(name))]);
        let outer = |name| {
            citrustool_archive::testing::sarc_bytes(false, 0x80, &[("in.arc", &inner(name))])
        };
        std::fs::write(&full, outer("before")).unwrap();
        let mut p = crate::layout::LayoutPane::open(&f.dir.path().join("project")).unwrap();
        let at = "0000/romfs/Layout/all.sarc::in.arc";
        p.choose(at);
        assert_eq!(p.open.as_ref().unwrap().base.panes[1].name, "before");
        std::fs::write(&full, outer("after")).unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        let file = std::fs::File::options().write(true).open(&full).unwrap();
        file.set_modified(later).unwrap();
        drop(file);
        p.choose(at);
        assert_eq!(p.open.as_ref().unwrap().base.panes[1].name, "after");
    }

    #[test]
    fn an_archive_of_layouts_alone_opens_too() {
        let f = fixture();
        let mut h = opened(&f);
        h.get_by_label("plain.arc").click();
        h.run();
        h.get_by_label("1 layout, 0 animations");
        assert!(h.query_by_label("Images").is_none(), "no images to show");
    }

    #[test]
    fn the_images_tab_shows_the_archives_textures() {
        let f = fixture();
        let mut h = opened(&f);
        h.get_by_label("All images").click();
        h.run();
        assert!(h.query_by_label("Layout part").is_none());
        h.get_by_label("1 texture, Layout images");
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
        h.get_by_label("Layout part");
        let open = pane(&mut h).open.as_ref().unwrap();
        assert_eq!(open.chosen, 1);
        assert!(matches!(open.status, Some(Status::Error(_))));
        // none of them reads: the images still show
        h.get_by_label("plain.arc").click();
        h.run();
        h.get_by_label("1 texture, Layout images");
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

    pub(crate) const SCREENS: &str = "0000/romfs/Layout/screens.arc";

    /// A layout of `size` with one picture pane `pane` in the middle showing `image`.
    fn one_picture(size: [f32; 2], pane: &'static str, image: &str, half: [f32; 2]) -> Vec<u8> {
        let mut root = TestPane::new("root", TestKind::Null, size);
        root.children.push(TestPane::new(
            pane,
            TestKind::Picture {
                material: 0,
                colors: [[255; 4]; 4],
            },
            [half[0] * 2.0, half[1] * 2.0],
        ));
        layout_bytes(
            size,
            &[image],
            &[],
            &[TestMaterial::with_image("mat", 0)],
            &root,
        )
    }

    /// An archive with a top screen layout (logo in the middle) and a bottom one (button).
    fn with_screens(f: &Fixture) {
        with_layouts(f);
        let path = f.dir.path().join("project").join(SCREENS);
        let bytes = darc_bytes(&[
            (
                "blyt/bottom.bclyt",
                one_picture([320.0, 240.0], "btn_pane", "button.bclim", [40.0, 20.0]),
            ),
            (
                "blyt/top.bclyt",
                one_picture([400.0, 240.0], "logo_pane", "logo.bclim", [50.0, 30.0]),
            ),
            (
                "blyt/part.bclyt",
                one_picture([128.0, 64.0], "part_pane", "logo.bclim", [10.0, 10.0]),
            ),
            ("timg/button.bclim", clim_bytes(8, 8, Format::Rgba8)),
            ("timg/logo.bclim", clim_bytes(8, 8, Format::Rgba8)),
        ]);
        std::fs::write(path, bytes).unwrap();
    }

    pub(crate) fn screens(f: &Fixture) -> egui_kittest::Harness<'static, GuiState> {
        with_screens(f);
        let mut h = super::super::tests::harness_sized(
            state_at(f, "project/"),
            0.25,
            eframe::egui::vec2(1440.0, 900.0),
        );
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("screens.arc").click();
        h.run();
        h
    }

    pub(crate) fn click_at(
        h: &mut egui_kittest::Harness<'static, GuiState>,
        pos: eframe::egui::Pos2,
    ) {
        h.hover_at(pos);
        for pressed in [true, false] {
            h.event(eframe::egui::Event::PointerButton {
                pos,
                button: eframe::egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            });
        }
        h.run();
    }

    fn chosen_image(h: &mut egui_kittest::Harness<'static, GuiState>) -> Option<String> {
        pane(h).open.as_ref().unwrap().image.clone()
    }

    #[test]
    fn both_screens_drawn() {
        let f = fixture();
        let mut h = screens(&f);
        let top = h.get_by_label("Top screen").rect();
        let bottom = h.get_by_label("Bottom screen").rect();
        // the top screen comes first, above or left of the bottom one, wider by 400 to 320
        assert!(top.bottom() <= bottom.top() || top.right() <= bottom.left());
        let ratio = top.width() / bottom.width();
        assert!((ratio - 400.0 / 320.0).abs() < 0.05, "{ratio}");
        let open = pane(&mut h).open.as_ref().unwrap();
        assert_eq!(open.layouts[open.chosen], "blyt/bottom.bclyt");
        let other = open.other.as_ref().expect("the other screen is drawn");
        assert_eq!(open.layouts[other.index], "blyt/top.bclyt");
        assert_eq!(
            (other.drawing.image.width, other.drawing.image.height),
            (400, 240)
        );
    }

    #[test]
    fn the_screen_rule_takes_exact_sizes() {
        use crate::layout::Screen;
        assert_eq!(Screen::of(400.0, 240.0), Some(Screen::Top));
        assert_eq!(Screen::of(320.0, 240.0), Some(Screen::Bottom));
        for part in [[40.0, 20.0], [400.0, 200.0], [128.0, 64.0], [320.0, 480.0]] {
            assert_eq!(Screen::of(part[0], part[1]), None, "{part:?}");
        }
    }

    #[test]
    fn a_part_is_drawn_alone_at_its_own_size() {
        let f = fixture();
        let mut h = opened(&f);
        let part = h.get_by_label("Layout part").rect();
        assert!(h.query_by_label("Top screen").is_none());
        assert!(h.query_by_label("Bottom screen").is_none());
        assert!((part.width() / part.height() - 2.0).abs() < 0.05, "40 × 20");
        let open = pane(&mut h).open.as_ref().unwrap();
        assert!(open.other.is_none(), "a part has no other screen");
        assert_eq!(open.screens, vec![None, None]);
    }

    #[test]
    fn a_part_is_never_paired_with_a_screen() {
        let f = fixture();
        let mut h = screens(&f);
        let at = |h: &mut egui_kittest::Harness<'static, GuiState>, name: &str| {
            let open = pane(h).open.as_ref().unwrap();
            open.layouts.iter().position(|l| l == name).unwrap()
        };
        let part = at(&mut h, "blyt/part.bclyt");
        pane(&mut h).choose_layout(part);
        h.run();
        assert!(pane(&mut h).open.as_ref().unwrap().other.is_none());
        h.get_by_label("Layout part");
        let top = at(&mut h, "blyt/top.bclyt");
        pane(&mut h).choose_layout(top);
        h.run();
        let open = pane(&mut h).open.as_ref().unwrap();
        let other = open.other.as_ref().unwrap();
        assert_eq!(open.layouts[other.index], "blyt/bottom.bclyt");
    }

    #[test]
    fn the_screens_use_the_room() {
        let f = fixture();
        let h = screens(&f);
        let top = h.get_by_label("Top screen").rect();
        let bottom = h.get_by_label("Bottom screen").rect();
        if (top.top() - bottom.top()).abs() < 1.0 {
            assert!(
                bottom.right() - top.left() >= 800.0,
                "side by side: {top:?} {bottom:?}"
            );
        } else {
            assert!(top.width() >= 800.0, "stacked: {top:?}");
        }
        assert!((top.height() - bottom.height()).abs() < 0.5, "one scale");
        // what follows the screens stays in the window
        assert!(h.get_by_label("Save picture…").rect().bottom() <= 900.0);
    }

    #[test]
    fn a_small_window_scrolls_the_layout_to_its_right_edge() {
        use super::super::tests::harness_sized;
        let f = fixture();
        with_screens(&f);
        let size = eframe::egui::vec2(640.0, 420.0);
        let mut h = harness_sized(state_at(&f, "project/"), 0.25, size);
        h.state_mut().open_files(Some(SCREENS.into()));
        h.run_steps(8);
        for expert in [false, true] {
            pane(&mut h).expert = expert;
            h.run_steps(4);
            let label = if expert {
                "File"
            } else {
                "Images on this screen"
            };
            h.get_by_label(label).scroll_to_me();
            h.run_steps(4);
            let at = h.get_by_label(label).rect();
            assert!(at.right() <= 624.0, "{label} {at:?}");
        }
    }

    #[test]
    fn the_chosen_image_shows_its_facts_with_commas_and_its_thumbnail_marked() {
        use egui_kittest::kittest::NodeT;
        let f = fixture();
        let mut h = screens(&f);
        h.get_by_label("logo").click();
        h.run();
        h.get_by_label("8×8, RGBA8");
        let selected = |h: &egui_kittest::Harness<'static, GuiState>, name: &str| {
            h.get_by_label(&format!("Thumbnail of {name}"))
                .accesskit_node()
                .toggled()
        };
        // egui gives a selected widget's state as toggled
        use eframe::egui::accesskit::Toggled;
        assert_eq!(selected(&h, "logo"), Some(Toggled::True));
        assert_eq!(selected(&h, "button"), Some(Toggled::False));
    }

    #[test]
    fn click_chooses_the_image_under_the_pointer() {
        let f = fixture();
        let mut h = screens(&f);
        let bottom = h.get_by_label("Bottom screen").rect().center();
        click_at(&mut h, bottom);
        assert_eq!(chosen_image(&mut h).as_deref(), Some("button.bclim"));
        h.get_by_label("Chosen image: button");
        // the other screen's image: that layout is shown, its image chosen
        let top = h.get_by_label("Top screen").rect().center();
        click_at(&mut h, top);
        let open = pane(&mut h).open.as_ref().unwrap();
        assert_eq!(open.layouts[open.chosen], "blyt/top.bclyt");
        assert_eq!(open.image.as_deref(), Some("logo.bclim"));
        assert_eq!(
            open.layouts[open.other.as_ref().unwrap().index],
            "blyt/bottom.bclyt",
            "the screen left stays drawn"
        );
    }

    #[test]
    fn click_on_empty_area_chooses_nothing() {
        let f = fixture();
        let mut h = screens(&f);
        let bottom = h.get_by_label("Bottom screen").rect();
        click_at(&mut h, bottom.center());
        assert!(chosen_image(&mut h).is_some());
        click_at(&mut h, bottom.min + eframe::egui::vec2(4.0, 4.0));
        assert_eq!(chosen_image(&mut h), None);
        h.get_by_label("Click an image on a screen or in this list to choose it");
    }

    #[test]
    fn images_on_this_screen_listed() {
        let f = fixture();
        let mut h = screens(&f);
        h.get_by_label("Images on this screen");
        let logo = h.get_by_label("logo").rect();
        let button = h.get_by_label("button").rect();
        assert!(logo.top() != button.top(), "one row each");
        h.get_by_label("Thumbnail of logo");
        h.get_by_label("top");
        h.get_by_label("bottom");
        // a click in the list chooses too
        h.get_by_label("logo").click();
        h.run();
        assert_eq!(chosen_image(&mut h).as_deref(), Some("logo.bclim"));
    }

    #[test]
    fn replace_from_the_list() {
        let f = fixture();
        let mut h = screens(&f);
        let before = file(&f, SCREENS);
        h.get_by_label("button").click();
        h.run();
        h.get_by_label("Replace with a PNG…");
        h.get_by_label("Save as PNG…");
        assert_eq!(
            file(&f, SCREENS),
            before,
            "nothing written before the click"
        );
        let out = tempfile::tempdir().unwrap();
        let red = out.path().join("red.png");
        let mut image = citrustool_texture::pica::Rgba::new(8, 8);
        image.pixels.fill([255, 0, 0, 255]);
        citrustool_texture::folder::write_png(&red, &image).unwrap();
        let wrong = out.path().join("wrong.png");
        citrustool_texture::folder::write_png(&wrong, &citrustool_texture::pica::Rgba::new(4, 4))
            .unwrap();
        pane(&mut h).replace_image(&wrong);
        h.run();
        assert_eq!(file(&f, SCREENS), before, "a wrong size writes nothing");
        assert!(matches!(
            pane(&mut h).open.as_ref().unwrap().status,
            Some(Status::Error(_))
        ));
        pane(&mut h).replace_image(&red);
        h.run();
        assert_ne!(file(&f, SCREENS), before);
        let open = pane(&mut h).open.as_ref().unwrap();
        assert_eq!(open.image.as_deref(), Some("button.bclim"), "still chosen");
        assert_eq!(
            open.drawing.as_ref().unwrap().image.get(160, 120),
            [255, 0, 0, 255]
        );
        assert!(matches!(&open.status, Some(Status::Info(l)) if l.starts_with("Replaced button")));
        h.get_by_label("Restore original");
        // Save as PNG writes outside the project only
        let inside = f.dir.path().join("project").join("button.png");
        pane(&mut h).save_image(&inside);
        assert!(!inside.exists());
        let saved = out.path().join("button.png");
        pane(&mut h).save_image(&saved);
        let back = citrustool_texture::folder::read_png(&saved).unwrap();
        assert_eq!(back.get(0, 0), [255, 0, 0, 255]);
    }

    #[test]
    fn show_in_all_images_matches_the_file_name_whole_and_in_any_case() {
        let f = fixture();
        with_layouts(&f);
        let rel = "0000/romfs/Layout/case.arc";
        let bytes = darc_bytes(&[
            (
                "blyt/bottom.bclyt",
                one_picture([320.0, 240.0], "btn_pane", "Button.bclim", [40.0, 20.0]),
            ),
            ("timg/xbutton.bclim", clim_bytes(8, 8, Format::Rgba8)),
            ("timg/Button.bclim", clim_bytes(8, 8, Format::Rgba8)),
        ]);
        std::fs::write(f.dir.path().join("project").join(rel), bytes).unwrap();
        let mut h = super::super::tests::harness_sized(
            state_at(&f, "project/"),
            0.25,
            eframe::egui::vec2(1440.0, 900.0),
        );
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("case.arc").click();
        h.run();
        {
            let open = pane(&mut h).open.as_mut().unwrap();
            open.go_to_image = Some("button.bclim".into());
            open.show_images = true;
        }
        h.run();
        let images = &h.state().texture_panes[0].open.as_ref().unwrap();
        let chosen = &images.images[images.selected].0;
        assert_eq!(chosen.inner.as_deref(), Some("timg/Button.bclim"));
    }

    #[test]
    fn outlines_leave_out_hidden_panes() {
        use citrustool_texture::testing::{TestKind, TestMaterial, TestPane, layout_bytes};
        let picture = TestKind::Picture {
            material: 0,
            colors: [[255; 4]; 4],
        };
        let mut root = TestPane::new("root", TestKind::Null, [400.0, 240.0]);
        let shown = TestPane::new("shown", picture.clone(), [10.0, 10.0]);
        let mut hidden = TestPane::new("hidden", picture.clone(), [10.0, 10.0]);
        hidden.flags = 0;
        let mut clear = TestPane::new("clear", picture.clone(), [10.0, 10.0]);
        clear.alpha = 0;
        let mut box_ = TestPane::new("box", TestKind::Null, [10.0, 10.0]);
        box_.flags = 0;
        box_.children = vec![TestPane::new("inside", picture, [10.0, 10.0])];
        root.children = vec![shown, hidden, clear, box_];
        let bytes = layout_bytes(
            [400.0, 240.0],
            &["button.bclim"],
            &[],
            &[TestMaterial::with_image("m", 0)],
            &root,
        );
        let layout = citrustool_texture::layout::read(&bytes).unwrap();
        let names: Vec<&str> = crate::layout::panes_showing(&layout, "Button.bclim")
            .into_iter()
            .map(|i| layout.panes[i].name.as_str())
            .collect();
        assert_eq!(names, ["shown"]);
    }

    #[test]
    fn opening_and_reading_again_decode_no_images() {
        let f = fixture();
        let mut h = screens(&f);
        // the list of images on the screen and the chosen image's facts show
        h.get_by_label("button").click();
        h.run();
        h.get_by_label("Replace with a PNG…");
        pane(&mut h).read_again();
        h.run();
        pane(&mut h).read_again();
        h.run();
        assert_eq!(pane(&mut h).decoded, 0);
        // Save as PNG decodes the one image it writes
        let out = tempfile::tempdir().unwrap();
        let saved = out.path().join("button.png");
        pane(&mut h).save_image(&saved);
        assert!(saved.exists());
        assert_eq!(pane(&mut h).decoded, 1);
    }

    #[test]
    #[ignore = "writes a screenshot; set CITRUSTOOL_PNG_DIR"]
    fn renders_the_simple_layout_view() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        with_screens(&f);
        for (look, theme, seed, size) in super::super::tests::looks() {
            let mut state = state_at(&f, "project/");
            state.sync_form();
            state.open_files(Some(SCREENS.into()));
            state.tick();
            let mut h = super::super::tests::gpu_sized(state, theme, seed, size);
            h.run_steps(8);
            h.state_mut().layout_panes[0].open.as_mut().unwrap().image =
                Some("button.bclim".into());
            h.run_steps(8);
            h.render()
                .unwrap()
                .save(dir.join(format!("{look}layout-simple.png")))
                .unwrap();
        }
    }

    #[test]
    fn the_layout_views_show_what_is_asked_into_view() {
        use super::super::tests::harness_sized;
        let f = fixture();
        with_screens(&f);
        let size = eframe::egui::vec2(640.0, 420.0);
        for (expert, label) in [
            (false, "Save picture…"),
            (false, "Save animation…"),
            (true, "Opacity"),
        ] {
            let mut h = harness_sized(state_at(&f, "project/"), 0.25, size);
            h.state_mut().open_files(Some(SCREENS.into()));
            h.run_steps(8);
            pane(&mut h).expert = expert;
            pane(&mut h).open.as_mut().unwrap().pane = expert.then_some(1);
            h.run_steps(4);
            h.query_all_by_label(label)
                .last()
                .expect(label)
                .scroll_to_me();
            h.run_steps(12);
            let at = h.query_all_by_label(label).last().unwrap().rect();
            let bar = h
                .get_by_label_contains("changed since unpacking")
                .rect()
                .top();
            assert!(
                at.right() <= 632.0 && at.bottom() <= bar,
                "{label} {at:?} {bar}"
            );
        }
    }
}
