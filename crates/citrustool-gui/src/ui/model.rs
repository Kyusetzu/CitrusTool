//! The screens of CitrusTool-Model: the Models card, the pane beside a model file in the Files view
//! (the model turning under the mouse, a quick export), and the expert view with everything a
//! viewer can set: shading, overlays, projection, light, the maps with their UV layouts, and the
//! export for each model editor.

use eframe::egui::{self, Color32, FontFamily, RichText, Sense, TextureOptions, Ui};

use super::editor::{action_head, card as card_frame, output_row, primary_button};
use super::{filled, outlined, segmented};
use crate::model::{AnimationExport, LISTED, ListLine, ModelPane, OpenModel, Tab};
use crate::state::{GuiState, Status};
use crate::theme::{MEDIUM, Palette};
use citrustool::front::model::{facts, map_line, material_line, missing_textures, stage_line};
use citrustool::front::text::count;
use citrustool_model::export::{AlphaOut, Format, Target, Up};
use citrustool_model::patch::{ColorEdit, ColorSlot, Edits, MapEdit};
use citrustool_model::render::{
    AlphaMode, Background, Camera, Channel, Culling, Filter, Projection, Shading, Viewpoint,
    uv_layout,
};
use citrustool_model::scene::{AlphaTest, Combine, Model, Source};

/// The Models card.
pub(super) fn card(ui: &mut Ui, p: &Palette, state: &mut GuiState) {
    let idle = state.running().is_none();
    let browse_dir = state.listing.dir.clone();
    let project = state.text_project();
    let files = state
        .files
        .as_ref()
        .filter(|f| Some(&f.project) == project.as_ref())
        .map(|f| f.model_files.len());
    let mut run = false;
    let card = &mut state.model_card;
    card_frame(ui, p, |ui| {
        let mut purpose = "Export the project's 3D models with their textures for a model editor, each in its own folder.".to_string();
        if let Some(n) = files {
            purpose.push_str(&format!(" {}.", count(n, "file holds", "files hold")));
            purpose.push_str(" models");
        }
        action_head(ui, p, "Models", &purpose);
        egui::Grid::new("model-fields")
            .num_columns(2)
            .spacing([16.0, 10.0])
            .show(ui, |ui| {
                let (_, entered) = output_row(ui, p, &mut card.output, &browse_dir, false);
                run |= entered;
                let label = ui.label("Only under");
                ui.add(
                    egui::TextEdit::singleline(&mut card.only).hint_text("Npc/ - empty for all"),
                )
                .labelled_by(label.id);
                ui.end_row();
                ui.label("");
                target_box(ui, "model-card-target", &mut card.target);
                ui.end_row();
            });
        ui.add_space(10.0);
        run |= primary_button(
            ui,
            p,
            "Export",
            "Write every model into the folder",
            idle && !card.output.trim().is_empty(),
        );
        if let Some((_, line)) = card
            .exported
            .as_ref()
            .filter(|(p, _)| Some(p) == project.as_ref())
        {
            ui.add_space(6.0);
            ui.add(egui::Label::new(RichText::new(line).color(p.ok)).wrap());
        }
    });
    if run {
        state.run_model_card();
    }
}

fn target_box(ui: &mut Ui, id: &str, target: &mut Target) -> bool {
    let mut changed = false;
    egui::ComboBox::new(id, "For")
        .selected_text(target.word())
        .show_ui(ui, |ui| {
            for t in Target::ALL {
                changed |= ui.selectable_value(target, t, t.word()).changed();
            }
        });
    changed
}

fn status_line(ui: &mut Ui, p: &Palette, status: &Option<Status>) {
    if let Some(result) = status {
        let (line, tone) = match result {
            Status::Info(line) => (line, p.ok),
            Status::Error(line) => (line, p.warn),
        };
        ui.add(egui::Label::new(RichText::new(line).color(tone)).wrap());
    }
}

/// The model turning under the mouse: a left drag turns it, a middle drag or Shift moves it, the
/// wheel zooms, a double-click or F fits it back into view.
fn view(ui: &mut Ui, p: &Palette, pane: &mut ModelPane, threads: bool, height: f32) -> egui::Rect {
    let width = ui.available_width().max(64.0);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, height.max(64.0)), Sense::click_and_drag());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "Model view"));
    let ppp = ui.ctx().pixels_per_point();
    let size = (
        (rect.width() * ppp).round() as usize,
        (rect.height() * ppp).round() as usize,
    );
    let mut moving = false;
    if let Some(open) = pane.open.as_mut() {
        open.view_size = size;
        let delta = response.drag_delta();
        if response.dragged() {
            moving = true;
            let shift = ui.input(|i| i.modifiers.shift);
            if response.dragged_by(egui::PointerButton::Middle) || shift {
                open.camera.pan(
                    delta.x / rect.height() * 0.65,
                    delta.y / rect.height() * 0.65,
                );
            } else {
                open.camera.orbit(delta.x * 0.01, delta.y * 0.01);
            }
        }
        if response.hovered() {
            let (wheel, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            if wheel != 0.0 {
                open.camera.zoom((-wheel * 0.002).exp());
                ui.input_mut(|i| i.smooth_scroll_delta.y = 0.0);
                moving = true;
            }
            if pinch != 1.0 {
                open.camera.zoom(1.0 / pinch);
                moving = true;
            }
            if ui.input(|i| i.key_pressed(egui::Key::F)) {
                fit(open);
            }
        }
        if response.double_clicked() {
            fit(open);
        }
        let dt = ui.input(|i| i.stable_dt).min(0.1);
        if let Some(speed) = open.turntable {
            open.camera.yaw += speed * dt;
            moving = true;
            ui.ctx().request_repaint();
        }
        if open.player.running {
            open.player.advance(dt);
            moving = true;
            ui.ctx().request_repaint();
        }
    }
    pane.finish_saving();
    if pane.saving() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
    }
    let wake = threads.then(|| ui.ctx().clone());
    pane.ask_picture(size, moving, threads, wake);
    let finished = pane.painter.take();
    let Some(open) = pane.open.as_mut() else {
        return rect;
    };
    if pane.painter.take_failed() {
        open.status = Some(Status::Error(
            "This picture could not be drawn: something in the file could not be handled."
                .to_string(),
        ));
    }
    if let Some(image) = finished {
        let picture = egui::ColorImage::from_rgba_unmultiplied(
            [image.width, image.height],
            bytes(&image.pixels),
        );
        match open.picture.as_mut() {
            Some(handle) => handle.set(picture, TextureOptions::LINEAR),
            None => {
                open.picture = Some(ui.ctx().load_texture(
                    "model-view",
                    picture,
                    TextureOptions::LINEAR,
                ));
            }
        }
    }
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, egui::CornerRadius::same(8), p.container_lowest);
    if let Some(handle) = &open.picture {
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        painter.image(handle.id(), rect, uv, Color32::WHITE);
    }
    response.on_hover_text(
        "Drag to turn, Shift or middle drag to move, wheel to zoom, double-click or F to fit",
    );
    rect
}

/// What plays on the model: the list, then how it runs. A model nothing fits shows nothing.
fn transport(ui: &mut Ui, p: &Palette, pane: &mut ModelPane) {
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    if open.player.choices.is_empty() {
        return;
    }
    let mut chosen = None;
    let path = open.path.clone();
    let player = &mut open.player;
    ui.horizontal_wrapped(|ui| {
        let label = ui.label("Animation");
        let shown = player
            .chosen
            .and_then(|c| player.choices.get(c))
            .map_or("Bind pose", |c| c.name.as_str())
            .to_string();
        egui::ComboBox::from_id_salt("model-animation")
            .selected_text(shown)
            .width(220.0)
            .show_ui(ui, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut player.filter)
                        .hint_text("Filter")
                        .desired_width(f32::INFINITY),
                );
                if ui
                    .selectable_label(player.chosen.is_none(), "Bind pose")
                    .clicked()
                {
                    chosen = Some(None);
                }
                let filter = player.filter.to_lowercase();
                let found = player
                    .choices
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c.name.to_lowercase().contains(&filter));
                for (i, c) in found.take(LISTED) {
                    let from = c.file.rsplit('/').next().unwrap_or(&c.file);
                    let text = if c.file == path {
                        c.name.clone()
                    } else {
                        format!("{}, {from}", c.name)
                    };
                    if ui
                        .selectable_label(player.chosen == Some(i), text)
                        .clicked()
                    {
                        chosen = Some(Some(i));
                    }
                }
            })
            .response
            .labelled_by(label.id);
        ui.label(
            RichText::new(count(player.choices.len(), "fits", "fit"))
                .small()
                .color(p.on_surface_variant),
        );
    });
    if player.chosen.is_some() {
        ui.horizontal_wrapped(|ui| {
            if ui
                .add(outlined(p, if player.running { "Pause" } else { "Play" }))
                .clicked()
            {
                if !player.running && player.frame >= player.frames {
                    player.frame = 0.0;
                }
                player.running = !player.running;
            }
            let whole = player.frame.floor();
            if ui
                .add(outlined(p, "<"))
                .on_hover_text("One frame back")
                .clicked()
            {
                player.running = false;
                player.frame = (whole - 1.0).max(0.0);
            }
            if ui
                .add(outlined(p, ">"))
                .on_hover_text("One frame on")
                .clicked()
            {
                player.running = false;
                player.frame = (whole + 1.0).min(player.frames);
            }
            let frames = player.frames;
            if ui
                .add(egui::Slider::new(&mut player.frame, 0.0..=frames).text("Frame"))
                .changed()
            {
                player.running = false;
            }
            combo(
                ui,
                "Speed",
                &mut player.speed,
                &[(0.25, "0.25x"), (0.5, "0.5x"), (1.0, "1x"), (2.0, "2x")],
            );
            ui.checkbox(&mut player.looping, "Loop");
        });
    }
    if let Some(choice) = chosen {
        pane.choose_animation(choice);
    }
}

fn bytes(pixels: &[[u8; 4]]) -> &[u8] {
    pixels.as_flattened()
}

fn fit(open: &mut OpenModel) {
    if let Some(model) = open.models.get(open.selected) {
        let view = Camera::framing(model);
        open.camera = Camera {
            yaw: open.camera.yaw,
            pitch: open.camera.pitch,
            ..view
        };
    }
}

/// A CGFX file without a model: what it holds for the models that use it.
pub(super) fn support_pane(ui: &mut Ui, p: &Palette, state: &mut GuiState, path: &str) -> bool {
    let Some(models) = state.model_pane().map(|m| m.models.clone()) else {
        return false;
    };
    let support = match models.support(path) {
        Ok(s) => s,
        Err(why) => {
            ui.label(RichText::new(format!("This file cannot be read: {why}")).color(p.warn));
            return true;
        }
    };
    if support.shaders > 0 {
        let tabs = [(false, "Contents"), (true, "Shader")];
        if let Some(choice) = segmented(ui, p, &tabs, Some(state.shader_tab)) {
            state.shader_tab = choice;
        }
        ui.add_space(4.0);
        if state.shader_tab {
            return shader_pane(ui, p, state, path);
        }
    }
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(path.rsplit('/').next().unwrap_or(path))
                .family(FontFamily::Name(MEDIUM.into())),
        );
        ui.label(RichText::new(support.summary()).color(p.on_surface_variant));
    });
    ui.label(
        RichText::new(
            "No model of its own: the models that use these show them in their views, and export \
             them with their animations.",
        )
        .color(p.on_surface_variant),
    );
    egui::ScrollArea::vertical()
        .id_salt(("support", path))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (title, names) in [
                ("Animations", &support.animations),
                ("Light tables", &support.light_tables),
                ("Lights", &support.lights),
                ("Cameras", &support.cameras),
            ] {
                if names.is_empty() {
                    continue;
                }
                ui.add_space(4.0);
                ui.label(RichText::new(title).family(FontFamily::Name(MEDIUM.into())));
                for name in names {
                    ui.label(name);
                }
            }
        });
    true
}

/// The shader in the Files view: its text to read and change.
pub(super) fn shader_pane(ui: &mut Ui, p: &Palette, state: &mut GuiState, path: &str) -> bool {
    let Some(models) = state.model_pane().map(|m| m.models.clone()) else {
        return false;
    };
    let project = models.root().to_path_buf();
    if state
        .shader
        .as_ref()
        .is_none_or(|s| s.path != path || s.project != project)
    {
        match crate::model::OpenShader::open(&models, path, 0) {
            Ok(mut open) => {
                stash_shader(state);
                if let Some(text) =
                    state
                        .shader_drafts
                        .remove(&(project.clone(), path.to_string(), 0))
                {
                    open.text = text;
                }
                state.shader = Some(open);
            }
            Err(why) => {
                ui.label(RichText::new(format!("This shader cannot be read: {why}")).color(p.warn));
                return true;
            }
        }
    }
    let mut program_choice = None;
    let Some(open) = state.shader.as_mut() else {
        return true;
    };
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(path.rsplit('/').next().unwrap_or(path))
                .family(FontFamily::Name(MEDIUM.into())),
        );
        ui.label(
            RichText::new(format!("Shader {} of {}", open.program + 1, open.programs))
                .color(p.on_surface_variant),
        );
    });
    if open.programs > 1 {
        let mut program = open.program;
        egui::ComboBox::new(("shader-program", path), "Which shader")
            .selected_text(format!("{}", program + 1))
            .show_ui(ui, |ui| {
                for i in 0..open.programs {
                    ui.selectable_value(&mut program, i, format!("{}", i + 1));
                }
            });
        if program != open.program {
            program_choice = Some(program);
        }
    }
    ui.label(
        RichText::new("It keeps its length. A wrong value can crash the game: only a run shows.")
            .color(p.on_surface_variant),
    );
    let height = (ui.available_height() - 90.0).max(120.0);
    egui::ScrollArea::vertical()
        .id_salt(("shader-text", path))
        .max_height(height)
        .show(ui, |ui| {
            let name = ui.label("The program");
            ui.add(
                egui::TextEdit::multiline(&mut open.text)
                    .code_editor()
                    .desired_width(f32::INFINITY),
            )
            .labelled_by(name.id);
        });
    let unsaved = open.unsaved();
    let mut save = false;
    let mut restore = false;
    ui.horizontal(|ui| {
        if ui
            .add_enabled(unsaved, outlined(p, "Save to project"))
            .on_hover_text("Assemble it and write it into the file; its original is kept")
            .clicked()
        {
            save = true;
        }
        if ui.add(outlined(p, "Restore original")).clicked() {
            restore = true;
        }
    });
    if save {
        open.save(&models);
    }
    if save || restore {
        state.files_wrote = true;
    }
    if restore {
        let status = match models.restore(path) {
            Ok(_) => Status::Info("Restored as unpacked".into()),
            Err(err) => Status::Error(format!("Not restored: {err}")),
        };
        state
            .shader_drafts
            .retain(|k, _| k.0 != project || k.1 != path);
        if let Ok(mut new) = crate::model::OpenShader::open(&models, path, 0) {
            new.status = Some(status);
            *open = new;
        }
    }
    match &open.status {
        Some(Status::Info(line)) => {
            ui.label(RichText::new(line).color(p.on_surface_variant));
        }
        Some(Status::Error(line)) => {
            ui.label(RichText::new(line).color(p.warn));
        }
        None => {}
    }
    if let Some(program) = program_choice
        && let Ok(mut new) = crate::model::OpenShader::open(&models, path, program)
    {
        stash_shader(state);
        if let Some(text) = state
            .shader_drafts
            .remove(&(project, path.to_string(), program))
        {
            new.text = text;
        }
        state.shader = Some(new);
    }
    true
}

/// Keeps what is not saved of the open shader.
fn stash_shader(state: &mut GuiState) {
    if let Some(old) = state.shader.take().filter(|s| s.unsaved()) {
        state
            .shader_drafts
            .insert((old.project, old.path, old.program), old.text);
    }
}

/// A particle file's emitters in the Files view: what they are, and their words.
pub(super) fn emitters_pane(ui: &mut Ui, p: &Palette, state: &mut GuiState, path: &str) -> bool {
    let Some(textures) = state.texture_pane().map(|t| t.textures.clone()) else {
        return false;
    };
    let stamp = std::fs::metadata(textures.root.join(path))
        .and_then(|m| m.modified())
        .ok();
    // read again when another tool or a restore changed the file
    if state
        .emitters
        .as_ref()
        .is_none_or(|e| e.path != path || e.project != textures.root || e.stamp != stamp)
    {
        match textures.emitters(path) {
            Ok(list) => {
                let chosen = state
                    .emitters
                    .as_ref()
                    .filter(|e| e.path == path && e.project == textures.root)
                    .map_or(0, |e| e.chosen);
                state.emitters = Some(crate::model::OpenEmitters {
                    project: textures.root.clone(),
                    path: path.to_string(),
                    stamp,
                    list,
                    chosen,
                    pending: None,
                    status: None,
                });
            }
            Err(why) => {
                ui.label(
                    RichText::new(format!("These emitters cannot be read: {why}")).color(p.warn),
                );
                return true;
            }
        }
    }
    let Some(open) = state.emitters.as_mut() else {
        return true;
    };
    ui.label(
        RichText::new(format!("{} emitters", open.list.len()))
            .family(FontFamily::Name(MEDIUM.into())),
    );
    let mut chosen = open.chosen;
    egui::ScrollArea::vertical()
        .id_salt(("emitter-list", path))
        .max_height(140.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (i, (e, _)) in open.list.iter().enumerate() {
                let text = format!("{}/{}", e.set, e.name);
                if ui.selectable_label(chosen == i, text).clicked() {
                    chosen = i;
                }
            }
        });
    open.chosen = chosen;
    let Some((e, words)) = open.list.get(open.chosen).cloned() else {
        return true;
    };
    if let Some(im) = e.image {
        ui.label(format!(
            "Image {}×{} {}",
            im.width,
            im.height,
            im.format.name()
        ));
    }
    ui.label(
        RichText::new("What the words mean is not known. A wrong value can crash the game.")
            .color(p.warn),
    );
    let mut change = None;
    let mut pending = open.pending;
    egui::ScrollArea::vertical()
        .id_salt(("emitter-words", path, open.chosen))
        .max_height((ui.available_height() - 40.0).max(100.0))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (i, w) in words.iter().enumerate() {
                ui.horizontal(|ui| {
                    let name = ui.label(format!("Word {i}"));
                    if citrustool_texture::ptcl::IMAGE_WORDS.contains(&i) {
                        ui.label(format!("0x{w:08x} (places the image)"));
                        return;
                    }
                    let mut bits = match pending {
                        Some((word, bits)) if word == i => bits,
                        _ => *w,
                    };
                    let edit = egui::DragValue::new(&mut bits).hexadecimal(8, false, false);
                    let response = ui.add(edit).labelled_by(name.id);
                    if response.changed() {
                        pending = Some((i, bits));
                    }
                    // written when the hand lets go: each step of a drag is no change of its own
                    if (response.drag_stopped() || response.lost_focus())
                        && pending.is_some_and(|(word, _)| word == i)
                    {
                        change = pending.take();
                    }
                    ui.label(
                        RichText::new(format!("{}", f32::from_bits(*w)))
                            .color(p.on_surface_variant),
                    );
                });
            }
        });
    open.pending = pending;
    if let Some((word, value)) = change {
        open.status = Some(
            match textures.set_emitter_word(path, open.chosen, word, value) {
                Ok(_) => Status::Info("Saved; Restore original brings the file back".into()),
                Err(err) => Status::Error(format!("Not saved: {err}")),
            },
        );
        if let Ok(list) = textures.emitters(path) {
            open.list = list;
        }
        open.stamp = std::fs::metadata(textures.root.join(path))
            .and_then(|m| m.modified())
            .ok();
    }
    match &open.status {
        Some(Status::Info(line)) => {
            ui.label(RichText::new(line).color(p.on_surface_variant));
        }
        Some(Status::Error(line)) => {
            ui.label(RichText::new(line).color(p.warn));
        }
        None => {}
    }
    true
}

/// The simple view beside a model file: its animations on the left, in this file's and other
/// files'; the model playing the chosen one, how it plays, Save as video and Save for Blender.
/// False when the project cannot be read.
pub(super) fn pane(ui: &mut Ui, p: &Palette, state: &mut GuiState, path: &str) -> bool {
    let threads = state.model_threads;
    let has_textures = state
        .files
        .as_ref()
        .is_some_and(|v| v.texture_files.contains(path));
    let Some(pane) = state.model_pane() else {
        return false;
    };
    pane.choose(path, threads);
    if let Some((_, why)) = pane.load_error.clone().filter(|(f, _)| f == path) {
        ui.label(RichText::new(format!("This model cannot be read: {why}")).color(p.warn));
        return true;
    }
    if pane.busy() || pane.open.as_ref().is_none_or(|o| o.path != path) {
        ui.label(RichText::new("Loading…").color(p.on_surface_variant));
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(60));
        return true;
    }
    if has_textures {
        let open = pane.open.as_mut();
        if let Some(open) = open {
            let choices = [(false, "3D"), (true, "Textures")];
            if let Some(show) = segmented(ui, p, &choices, Some(open.show_textures)) {
                open.show_textures = show;
            }
            ui.add_space(4.0);
            if open.show_textures {
                return super::texture::pane(ui, p, state, path);
            }
        }
    }
    let Some(model) = pane
        .open
        .as_ref()
        .and_then(|o| o.models.get(o.selected).cloned())
    else {
        return true;
    };
    let scroll = simple_keys(ui, pane);
    let height = ui.available_height();
    let width = 220.0f32.min(ui.available_width() * 0.3);
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(width, height),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(width);
                model_box(ui, pane);
                if let Some(open) = pane.open.as_mut()
                    && let Some(choice) = animation_list(ui, p, open, scroll)
                {
                    // the click plays its animation in this very frame
                    pane.choose_animation(choice);
                }
            },
        );
        ui.separator();
        ui.vertical(|ui| stage(ui, p, pane, &model, threads));
    });
    state.remember_model_view();
    true
}

/// The simple view's keys while no control has the focus (a focused one takes its own): Space
/// plays and pauses, Left and Right step a frame, Up and Down walk the list's lines, Still
/// first. True when the list moved, so its line is scrolled into view.
fn simple_keys(ui: &mut Ui, pane: &mut ModelPane) -> bool {
    if ui.memory(|m| m.focused()).is_some() {
        return false;
    }
    let key = |ui: &mut Ui, k| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k));
    let mut next = None;
    if let Some(open) = pane.open.as_mut() {
        let path = open.path.clone();
        let player = &mut open.player;
        if player.chosen.is_some() {
            if key(ui, egui::Key::Space) {
                toggle_play(player);
            }
            let whole = player.frame.floor();
            if key(ui, egui::Key::ArrowRight) {
                player.running = false;
                player.frame = (whole + 1.0).min(player.frames);
            }
            if key(ui, egui::Key::ArrowLeft) {
                player.running = false;
                player.frame = (whole - 1.0).max(0.0);
            }
        }
        let by = super::audio::up_down(ui);
        if by != 0 && !player.choices.is_empty() {
            // the lines drawn, without the headings: what can be chosen
            let walk: Vec<Option<usize>> = player
                .lines(&path)
                .iter()
                .filter_map(|l| match l {
                    ListLine::Still => Some(None),
                    ListLine::Animation(i) => Some(Some(*i)),
                    ListLine::Heading(_) => None,
                })
                .collect();
            let at = walk.iter().position(|&c| c == player.chosen);
            let line = match at {
                Some(at) => (at as isize + by).clamp(0, walk.len() as isize - 1) as usize,
                // a choice not listed (filtered out, past the cap): Down starts at the first
                // animation, Up at the still pose
                None if by > 0 => 1.min(walk.len() - 1),
                None => 0,
            };
            next = walk.get(line).copied().filter(|&c| c != player.chosen);
        }
    }
    if let Some(choice) = next {
        pane.choose_animation(choice);
    }
    next.is_some()
}

/// Plays, from the start again when it stood at the end, or pauses.
fn toggle_play(player: &mut crate::model::Player) {
    if !player.running && player.frame >= player.frames {
        player.frame = 0.0;
    }
    player.running = !player.running;
}

/// The most animations before the list gets a filter.
const UNFILTERED: usize = 12;

/// The height of each line of the simple list, headings included.
const LINE: f32 = 30.0;

/// The list of animations, Still above its two groups, or why there is none; the line clicked
/// (`Some(None)` for Still). Only the lines in view are built.
fn animation_list(
    ui: &mut Ui,
    p: &Palette,
    open: &mut OpenModel,
    scroll: bool,
) -> Option<Option<usize>> {
    let path = open.path.clone();
    let player = &mut open.player;
    if player.choices.is_empty() {
        ui.add(
            egui::Label::new(
                RichText::new("No animation fits this model.").color(p.on_surface_variant),
            )
            .wrap(),
        );
        return None;
    }
    ui.label(RichText::new("Animations").family(FontFamily::Name(MEDIUM.into())));
    if player.choices.len() > UNFILTERED {
        ui.add(
            egui::TextEdit::singleline(&mut player.filter)
                .hint_text("Filter")
                .desired_width(f32::INFINITY),
        );
    }
    let lines = player.lines(&path);
    let mut clicked = None;
    let step = LINE + ui.spacing().item_spacing.y;
    let mut area = egui::ScrollArea::vertical()
        .id_salt(("model-animations", &path))
        .auto_shrink([false, true]);
    if scroll {
        let chosen = player.chosen;
        let at = lines.iter().position(|l| match l {
            ListLine::Still => chosen.is_none(),
            ListLine::Animation(i) => chosen == Some(*i),
            ListLine::Heading(_) => false,
        });
        if let Some(at) = at {
            area = super::audio::keep_in_view(area, at, LINE, step, player.list_view);
        }
    }
    let out = area.show_rows(ui, LINE, lines.len(), |ui, range| {
        for (n, line) in lines[range.clone()].iter().enumerate() {
            let mut row =
                super::audio::fixed_line(ui, LINE, ("model-animation-line", range.start + n));
            match *line {
                ListLine::Heading(own) => {
                    let title = if own {
                        "In this file"
                    } else {
                        "From other files"
                    };
                    row.label(RichText::new(title).small().color(p.on_surface_variant));
                }
                ListLine::Still => {
                    let selected = player.chosen.is_none();
                    let width = row.available_width();
                    let still = "Still (no animation)";
                    let r = row.add(
                        egui::Button::selectable(selected, still)
                            // the empty right part keeps the words to the left, as below
                            .right_text("")
                            .truncate()
                            .min_size(egui::vec2(width, LINE)),
                    );
                    // named by its words alone, without the empty right part
                    r.widget_info(|| {
                        egui::WidgetInfo::selected(egui::Role::Button, true, selected, still)
                    });
                    if r.on_hover_text("The model without an animation").clicked() && !selected {
                        clicked = Some(None);
                    }
                }
                ListLine::Animation(i) => {
                    let c = &player.choices[i];
                    let seconds = c.frames / crate::model::FRAMES_PER_SECOND;
                    let length = RichText::new(format!("{seconds:.1} s"))
                        .monospace()
                        .small()
                        .color(p.on_surface_variant);
                    let selected = player.chosen == Some(i);
                    let width = row.available_width();
                    let mut r = row.add(
                        egui::Button::selectable(selected, &c.name)
                            .right_text(length)
                            .truncate()
                            .min_size(egui::vec2(width, LINE)),
                    );
                    if c.file != path {
                        r = r.on_hover_text(format!("From {}", c.file));
                    }
                    if r.clicked() && !selected {
                        clicked = Some(Some(i));
                    }
                }
            }
        }
    });
    let view = (out.state.clamped_offset().y, out.inner_rect.height());
    player.list_view = view;
    if lines.len() == 1 {
        ui.label(RichText::new("Nothing matches the filter.").color(p.on_surface_variant));
    }
    clicked
}

/// The right side of the simple view: the title line, the model, how it plays and the saves.
fn stage(ui: &mut Ui, p: &Palette, pane: &mut ModelPane, model: &Model, threads: bool) {
    let Some(open) = pane.open.as_ref() else {
        return;
    };
    let info = open
        .player
        .chosen
        .and_then(|c| open.player.choices.get(c))
        .cloned();
    let frames = open.player.frames.round() as usize;
    let (title, line) = match &info {
        Some(c) => (
            c.name.clone(),
            format!(
                "{}, {} at {} per second",
                model.name,
                count(frames, "frame", "frames"),
                crate::model::FRAMES_PER_SECOND as u32
            ),
        ),
        None => (model.name.clone(), facts(model)),
    };
    let (changed, has_status) = (open.changed, open.status.is_some());
    let has_choices = !open.player.choices.is_empty();
    ui.horizontal(|ui| {
        ui.add(
            egui::Label::new(
                RichText::new(title)
                    .family(FontFamily::Name(MEDIUM.into()))
                    .size(26.0),
            )
            .truncate(),
        );
        ui.add(egui::Label::new(RichText::new(line).color(p.on_surface_variant)).truncate());
    });
    ui.add_space(6.0);
    let below = 46.0
        + 40.0
        + 3.0 * 14.0
        + if changed { 40.0 } else { 0.0 }
        + if has_status { 28.0 } else { 0.0 };
    let height = (ui.available_height() - below).clamp(180.0, 900.0);
    let rect = view(ui, p, pane, threads, height);
    ui.painter().text(
        rect.left_bottom() + egui::vec2(16.0, -12.0),
        egui::Align2::LEFT_BOTTOM,
        "Drag to turn, scroll to zoom",
        egui::FontId::proportional(13.0),
        p.on_surface_variant,
    );
    ui.add_space(8.0);
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    if info.is_some() {
        playback(ui, p, &mut open.player);
    } else if has_choices {
        ui.label(
            RichText::new("Choose an animation on the left to play it.")
                .color(p.on_surface_variant),
        );
    }
    ui.add_space(8.0);
    let saving = pane.saving();
    let movable = info.is_some() && !saving;
    let (mut video, mut blender, mut restore) = (false, false, false);
    ui.horizontal(|ui| {
        video = ui
            .add_enabled(
                movable,
                outlined(p, "Save as video (PNG)").min_size(egui::vec2(0.0, 40.0)),
            )
            .on_hover_text("Write the animation as an animated PNG at the view's size")
            .on_disabled_hover_text(if saving {
                "One is being written"
            } else {
                "Choose an animation first"
            })
            .clicked();
        let folder = pane
            .open
            .as_ref()
            .map_or_else(String::new, |o| o.folder.clone());
        let animation = info.as_ref().map(|c| c.name.as_str());
        blender = ui
            .add(filled(p, "Save for Blender (glTF)").min_size(egui::vec2(0.0, 40.0)))
            .on_hover_text(blender_hover(animation, &folder))
            .clicked();
    });
    if changed {
        ui.add_space(8.0);
        restore = ui
            .add(outlined(p, "Restore original"))
            .on_hover_text("Put this file back as it was before its first change here")
            .clicked();
    }
    if let Some(open) = pane.open.as_ref() {
        ui.add_space(4.0);
        status_line(ui, p, &open.status);
    }
    if video {
        let stem = info.as_ref().map_or("animation", |c| c.name.as_str());
        if let Some(target) = rfd::FileDialog::new()
            .add_filter("Animated PNG", &["png"])
            .set_file_name(format!("{}.png", citrustool_model::export::safe_name(stem)))
            .save_file()
        {
            pane.save_video(&target, threads);
        }
    }
    if blender {
        pane.save_for_blender();
    }
    if restore {
        pane.restore_original(threads);
    }
}

/// Play or pause, the frames as a bar to click or drag, "n / N", Loop and Slow.
fn playback(ui: &mut Ui, p: &Palette, player: &mut crate::model::Player) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        if super::audio::round_play(ui, p, player.running, 46.0)
            .on_hover_text(if player.running {
                "Pause (Space)"
            } else {
                "Play (Space); Left and Right step a frame"
            })
            .clicked()
        {
            toggle_play(player);
        }
        let counter = format!(
            "{} / {}",
            player.frame.floor() as usize,
            player.frames.round() as usize
        );
        let room = 230.0;
        let width = (ui.available_width() - room).max(80.0);
        frame_bar(ui, p, player, width);
        ui.label(RichText::new(counter).monospace());
        if chip(ui, p, player.looping, "Loop").clicked() {
            player.looping = !player.looping;
        }
        let slow = player.speed == crate::model::SLOW;
        if chip(ui, p, slow, "Slow")
            .on_hover_text("A quarter of the speed")
            .clicked()
        {
            player.speed = if slow { 1.0 } else { crate::model::SLOW };
        }
    });
}

/// A switch drawn as a pill: on shows by a check mark in front, tone and outline (not by
/// colour alone); its name stays `text` either way.
fn chip(ui: &mut Ui, p: &Palette, on: bool, text: &str) -> egui::Response {
    let (fill, stroke) = if on {
        (p.container_highest, p.outline)
    } else {
        (Color32::TRANSPARENT, p.outline_variant)
    };
    let font = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), font, p.on_surface);
    let mark = if on { MARK } else { 0.0 };
    let size = egui::vec2(galley.size().x + mark + 24.0, galley.size().y + 8.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, text));
    let painter = ui.painter();
    painter.rect(
        rect,
        egui::CornerRadius::same(255),
        fill,
        egui::Stroke::new(1.0, stroke),
        egui::StrokeKind::Inside,
    );
    if let Some(layer) = super::state_layer(
        p.on_surface,
        response.hovered(),
        response.is_pointer_button_down_on(),
    ) {
        painter.rect_filled(rect, egui::CornerRadius::same(255), layer);
    }
    let left = rect.left() + 12.0;
    if on {
        let c = egui::pos2(left + 5.0, rect.center().y);
        painter.line(
            vec![
                c + egui::vec2(-4.0, 0.0),
                c + egui::vec2(-1.0, 3.0),
                c + egui::vec2(5.0, -4.0),
            ],
            egui::Stroke::new(1.6, p.on_surface),
        );
    }
    painter.galley(
        egui::pos2(left + mark, rect.center().y - galley.size().y / 2.0),
        galley,
        p.on_surface,
    );
    if response.has_focus() {
        painter.rect_stroke(
            rect.expand(2.0),
            egui::CornerRadius::same(255),
            egui::Stroke::new(2.0, p.on_surface),
            egui::StrokeKind::Outside,
        );
    }
    response
}

/// The room the check mark of a switch that is on takes before its words.
const MARK: f32 = 16.0;

/// What Save for Blender writes, with the animation chosen if there is one.
fn blender_hover(animation: Option<&str>, folder: &str) -> String {
    match animation {
        Some(name) => {
            format!("Write the model with its textures and the animation {name} as GLB to {folder}")
        }
        None => format!("Write the model with its textures as GLB to {folder}"),
    }
}

/// The frame bar's steps: a tick at each tenth, both ends included.
const TICKS: usize = 10;

/// The frames as a bar: what has played filled, the playhead a line; a click or drag goes there.
fn frame_bar(ui: &mut Ui, p: &Palette, player: &mut crate::model::Player, width: f32) {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 36.0), Sense::click_and_drag());
    let frames = player.frames.max(1.0);
    if (response.dragged() || response.clicked())
        && let Some(at) = response.interact_pointer_pos()
    {
        let t = ((at.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        player.running = false;
        player.frame = (t * frames).round();
    }
    let value = player.frame as f64;
    response.widget_info(|| egui::WidgetInfo::slider(true, value, "Frame"));
    let painter = ui.painter_at(rect.expand(4.0));
    let corner = egui::CornerRadius::same(10);
    painter.rect_filled(rect, corner, p.container_lowest);
    for tick in 0..=TICKS {
        let x = rect.left() + rect.width() * tick as f32 / TICKS as f32;
        let tone = if tick % 5 == 0 {
            p.outline
        } else {
            p.outline_variant
        };
        painter.vline(x, rect.y_range(), egui::Stroke::new(1.0, tone));
    }
    let t = (player.frame / frames).clamp(0.0, 1.0);
    let x = rect.left() + rect.width() * t;
    let played = egui::Rect::from_min_max(rect.min, egui::pos2(x, rect.bottom()));
    painter.rect_filled(
        played,
        egui::CornerRadius {
            nw: 10,
            sw: 10,
            ne: 0,
            se: 0,
        },
        p.on_surface.gamma_multiply(0.10),
    );
    painter.rect_filled(
        egui::Rect::from_center_size(
            egui::pos2(x, rect.center().y),
            egui::vec2(3.0, rect.height() + 8.0),
        ),
        egui::CornerRadius::same(2),
        p.on_surface,
    );
}

/// The choice of model, when the file has several.
fn model_box(ui: &mut Ui, pane: &mut ModelPane) {
    let Some(open) = pane.open.as_ref() else {
        return;
    };
    if open.models.len() < 2 {
        return;
    }
    let names: Vec<String> = open.models.iter().map(|m| m.name.clone()).collect();
    let mut selected = open.selected;
    ui.horizontal(|ui| {
        egui::ComboBox::new("model-choice", "Model")
            .selected_text(names.get(selected).cloned().unwrap_or_default())
            .show_ui(ui, |ui| {
                for (i, name) in names.iter().enumerate() {
                    ui.selectable_value(&mut selected, i, name);
                }
            });
    });
    if selected != open.selected {
        pane.select(selected);
    }
}

/// The expert view: what the model is made of, the model, and every setting.
pub(super) fn expert(ui: &mut Ui, p: &Palette, pane: &mut ModelPane, threads: bool) {
    let Some(open) = pane.open.as_ref() else {
        return;
    };
    let name = open
        .path
        .rsplit('/')
        .next()
        .unwrap_or(&open.path)
        .to_string();
    let Some(model) = open.models.get(open.selected).cloned() else {
        return;
    };
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(&name)
                .family(FontFamily::Name(MEDIUM.into()))
                .size(18.0),
        );
        ui.label(RichText::new(facts(&model)).color(p.on_surface_variant));
    });
    ui.add_space(8.0);
    let height = ui.available_height() - 8.0;
    let total = ui.available_width();
    let (left, right) = (250.0f32.min(total * 0.22), 350.0f32.min(total * 0.32));
    let gap = ui.spacing().item_spacing.x;
    let middle = (total - left - right - gap * 2.0).max(120.0);
    ui.horizontal_top(|ui| {
        let column = egui::Layout::top_down(egui::Align::Min);
        ui.allocate_ui_with_layout(egui::vec2(left, height), column, |ui| {
            ui.set_width(left);
            egui::ScrollArea::vertical()
                .id_salt("model-parts")
                .auto_shrink([false, false])
                .show(ui, |ui| parts(ui, p, pane, &model));
        });
        ui.allocate_ui_with_layout(egui::vec2(middle, height), column, |ui| {
            ui.set_width(middle);
            ui.vertical(|ui| {
                let size = toolbar(ui, p, pane, middle);
                let status_room = if pane.open.as_ref().is_some_and(|o| o.status.is_some()) {
                    30.0
                } else {
                    0.0
                };
                let used = view(ui, p, pane, threads, height - size - status_room);
                if let Some(open) = pane.open.as_ref() {
                    status_line(ui, p, &open.status);
                }
                let _ = used;
            });
        });
        ui.allocate_ui_with_layout(egui::vec2(right, height), column, |ui| {
            ui.set_width(right);
            settings(ui, p, pane, &model, height, threads);
        });
    });
}

/// The models, meshes and materials, and which meshes show.
fn parts(ui: &mut Ui, p: &Palette, pane: &mut ModelPane, model: &Model) {
    model_box(ui, pane);
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    ui.label(RichText::new("Meshes").family(FontFamily::Name(MEDIUM.into())));
    ui.horizontal(|ui| {
        if ui
            .add(outlined(p, "All"))
            .on_hover_text("Show every mesh")
            .clicked()
        {
            open.settings.hidden.clear();
        }
        ui.checkbox(&mut open.settings.show_hidden, "Game's hidden")
            .on_hover_text("Also the parts the game keeps hidden until it needs them");
    });
    for (i, mesh) in model.meshes.iter().enumerate() {
        let mut shown = !open.settings.hidden.contains(&i);
        // several meshes often hang on one node: their materials tell them apart
        let material = model
            .materials
            .get(mesh.material)
            .map_or("", |m| m.name.as_str());
        let label = format!("{}, {material} ({})", mesh.name, mesh.triangles());
        ui.horizontal(|ui| {
            if ui
                .checkbox(&mut shown, label)
                .on_hover_text(if mesh.visible {
                    "Show this mesh; meshes hidden here also stay out of the export"
                } else {
                    "The game keeps this part hidden until it needs it"
                })
                .changed()
            {
                if shown {
                    open.settings.hidden.remove(&i);
                } else {
                    open.settings.hidden.insert(i);
                }
            }
            if model.meshes.len() > 1
                && ui
                    .add(outlined(p, "Only"))
                    .on_hover_text("Show only this mesh")
                    .clicked()
            {
                open.settings.hidden = (0..model.meshes.len()).filter(|&m| m != i).collect();
            }
        });
    }
    ui.add_space(8.0);
    ui.label(RichText::new("Materials").family(FontFamily::Name(MEDIUM.into())));
    for (i, m) in model.materials.iter().enumerate() {
        let selected = open.map.is_some_and(|(mat, _)| mat == i);
        if ui
            .selectable_label(selected, &m.name)
            .on_hover_text(material_line(m))
            .clicked()
        {
            let unit = m.maps.iter().position(Option::is_some).unwrap_or(0);
            open.map = Some((i, unit));
            open.tab = Tab::Maps;
        }
    }
}

/// The views, fitting, the turntable and saving a picture; the height it took.
fn toolbar(ui: &mut Ui, p: &Palette, pane: &mut ModelPane, width: f32) -> f32 {
    let top = ui.cursor().top();
    let mut save = None;
    let mut save_animation = None;
    let mut save_frames = None;
    let saving = pane.saving();
    ui.set_max_width(width);
    transport(ui, p, pane);
    ui.horizontal_wrapped(|ui| cameras_box(ui, pane));
    if let Some(open) = pane.open.as_mut() {
        ui.horizontal_wrapped(|ui| {
            for v in Viewpoint::ALL {
                if ui.add(outlined(p, v.word())).clicked() {
                    open.camera = open.camera.from(v);
                }
            }
            if ui
                .add(outlined(p, "Fit"))
                .on_hover_text("Bring the whole model into view (double-click or F)")
                .clicked()
            {
                fit(open);
            }
            let mut spinning = open.turntable.is_some();
            if ui
                .checkbox(&mut spinning, "Turntable")
                .on_hover_text("Turn the model by itself")
                .changed()
            {
                open.turntable = spinning.then_some(0.6);
            }
            if let Some(speed) = open.turntable.as_mut() {
                ui.add(egui::Slider::new(speed, -3.0..=3.0).text("Speed"));
            }
            if ui
                .add(outlined(p, "Save picture…"))
                .on_hover_text("Write what is shown as a PNG, twice as large; with a transparent background when it is set")
                .clicked()
            {
                save = rfd::FileDialog::new()
                    .add_filter("PNG", &["png"])
                    .set_file_name("model.png")
                    .save_file();
            }
            let movable =
                (!open.player.animations.is_empty() || open.turntable.is_some()) && !saving;
            if ui
                .add_enabled(movable, outlined(p, "Save animation…"))
                .on_hover_text("Write the animation, or a turn of the turntable, as an animated PNG")
                .on_disabled_hover_text(if saving {
                    "One is being written"
                } else {
                    "Choose an animation or start the turntable first"
                })
                .clicked()
            {
                save_animation = rfd::FileDialog::new()
                    .add_filter("Animated PNG", &["png"])
                    .set_file_name("model-animation.png")
                    .save_file();
            }
            if ui
                .add_enabled(movable, outlined(p, "Save frames…"))
                .on_hover_text("Write each frame as a PNG into a folder")
                .clicked()
            {
                save_frames = rfd::FileDialog::new().pick_folder();
            }
        });
    }
    if let Some(target) = save {
        pane.save_picture(&target, (960, 720));
    }
    if let Some(target) = save_animation {
        pane.save_animation(&target, (640, 480), true);
    }
    if let Some(folder) = save_frames {
        pane.save_frames(&folder, (640, 480), true);
    }
    ui.add_space(4.0);
    ui.cursor().top() - top
}

/// The right side: the tabs and what they hold.
fn settings(
    ui: &mut Ui,
    p: &Palette,
    pane: &mut ModelPane,
    model: &Model,
    height: f32,
    threads: bool,
) {
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let tabs = [
        (Tab::View, "View"),
        (Tab::Light, "Light"),
        (Tab::Maps, "Maps"),
        (Tab::Edit, "Edit"),
        (Tab::Export, "Export"),
        (Tab::Info, "Info"),
    ];
    if let Some(t) = segmented(ui, p, &tabs, Some(open.tab)) {
        open.tab = t;
    }
    ui.add_space(6.0);
    ui.spacing_mut().slider_width = 150.0;
    // the sliders' rail shows on this column's background
    ui.visuals_mut().widgets.inactive.bg_fill = p.outline_variant;
    let mut export = false;
    let mut again = false;
    let mut lights = None;
    let mut edit_action = EditAction::default();
    egui::ScrollArea::vertical()
        .id_salt(("model-settings", open.tab == Tab::View))
        .max_height(height - 44.0)
        .auto_shrink([false, false])
        .show(ui, |ui| match open.tab {
            Tab::View => view_tab(ui, p, open, model),
            Tab::Light => lights = light_tab(ui, p, open),
            Tab::Maps => maps_tab(ui, p, open, model),
            Tab::Edit => edit_action = edit_tab(ui, p, open, model),
            Tab::Export => export |= export_tab(ui, p, open),
            Tab::Info => again = info_tab(ui, p, open, model),
        });
    if export {
        pane.export_model();
    }
    if again {
        pane.again(threads);
    }
    if let Some(choice) = lights {
        pane.choose_lights(choice);
    }
    if !edit_action.edits.is_empty() {
        pane.change(|edits| merge_edits(edits, edit_action.edits));
    }
    if edit_action.save {
        pane.save_edits(threads);
    }
    if edit_action.discard {
        pane.discard_edits(threads);
    }
    if edit_action.restore {
        pane.restore_original(threads);
    }
    if let Some(file) = edit_action.import {
        pane.start_import(&file);
    }
    if edit_action.save_import {
        pane.save_import(threads);
    }
    if edit_action.drop_import {
        pane.drop_import(threads);
    }
}

/// What the Edit tab asks for.
#[derive(Default)]
struct EditAction {
    edits: Edits,
    save: bool,
    discard: bool,
    restore: bool,
    import: Option<std::path::PathBuf>,
    save_import: bool,
    drop_import: bool,
}

/// `new` on top of `edits`: one entry stays per thing changed.
fn merge_edits(edits: &mut Edits, new: Edits) {
    for e in new.colors {
        edits
            .colors
            .retain(|c| c.material != e.material || c.slot != e.slot);
        edits.colors.push(e);
    }
    for e in new.maps {
        edits
            .maps
            .retain(|m| m.material != e.material || m.unit != e.unit);
        edits.maps.push(e);
    }
    for e in new.shown {
        edits.shown.retain(|(name, _)| *name != e.0);
        edits.shown.push(e);
    }
}

fn edit_tab(ui: &mut Ui, p: &Palette, open: &mut OpenModel, model: &Model) -> EditAction {
    let mut out = EditAction::default();
    if model.name == crate::model::ALL_MODELS {
        ui.label("All models is only a view: choose one model to change it.");
        return out;
    }
    group(ui, "Mesh from an editor");
    if let Some(pending) = open.pending.as_mut() {
        ui.add(egui::Label::new(RichText::new(&pending.summary).small()).wrap());
        if !pending.report.refused.is_empty() {
            ui.checkbox(
                &mut pending.without_refused,
                "Go on without the refused meshes",
            );
        }
        let can = !pending.report.done.is_empty()
            && (pending.report.refused.is_empty() || pending.without_refused);
        ui.horizontal_wrapped(|ui| {
            out.save_import = ui.add_enabled(can, filled(p, "Save to project")).clicked();
            out.drop_import = ui.add(outlined(p, "Let go")).clicked();
        });
        status_line(ui, p, &open.status);
        return out;
    }
    // what the file says wins over nothing: these are for a file an editor has emptied of that
    let o = &mut open.import_options;
    combo(
        ui,
        "Up in the file",
        &mut o.up_z,
        &[
            (None, "As it says, else Y"),
            (Some(false), "Y up"),
            (Some(true), "Z up"),
        ],
    );
    let mut scale = o.scale.unwrap_or(1.0);
    let label = ui.label("Exported at scale");
    if ui
        .add(
            egui::DragValue::new(&mut scale)
                .speed(0.01)
                .range(0.001..=1000.0),
        )
        .labelled_by(label.id)
        .changed()
    {
        o.scale = Some(scale);
    }
    let mut flipped = o.flip_v.unwrap_or(false);
    if ui
        .checkbox(&mut flipped, "Exported with V flipped")
        .changed()
    {
        o.flip_v = Some(flipped);
    }
    if ui
        .add(outlined(p, "Import mesh…"))
        .on_hover_text("A glTF or GLB with this model's mesh and bone names: shown here before anything is saved")
        .clicked()
    {
        out.import = rfd::FileDialog::new()
            .add_filter("glTF", &["glb", "gltf"])
            .pick_file();
    }
    ui.add(
        egui::Label::new(
            RichText::new(
                "Changes show at once and stay out of the project until saved. A material animation overrides them while it plays.",
            )
            .small()
            .color(p.on_surface_variant),
        )
        .wrap(),
    );
    group(ui, "Meshes shown");
    let mut names: Vec<&str> = model.meshes.iter().map(|m| m.name.as_str()).collect();
    names.dedup();
    for name in names {
        let mut shown = model.meshes.iter().any(|m| m.name == name && m.visible);
        if ui.checkbox(&mut shown, name).changed() {
            out.edits.shown.push((name.to_string(), shown));
        }
    }
    for m in &model.materials {
        group(ui, &m.name);
        let slots = [
            ("Emission", ColorSlot::Emission, m.emission),
            ("Ambient", ColorSlot::Ambient, m.ambient),
            ("Diffuse", ColorSlot::Diffuse, m.diffuse),
            ("Specular", ColorSlot::Specular0, m.specular),
        ];
        for (label, slot, mut rgba) in slots {
            ui.horizontal(|ui| {
                if ui
                    .color_edit_button_rgba_unmultiplied(&mut rgba)
                    .on_hover_text(label)
                    .changed()
                {
                    out.edits.colors.push(ColorEdit {
                        material: m.name.clone(),
                        slot,
                        rgba,
                    });
                }
                ui.label(label);
            });
        }
        for (unit, map) in m.maps.iter().enumerate() {
            let Some(map) = map else { continue };
            let (mut scale, mut rotation, mut translation) =
                (map.scale, map.rotation, map.translation);
            ui.label(RichText::new(format!("Map {}: {}", unit + 1, map.texture)).small());
            let mut changed = false;
            ui.horizontal_wrapped(|ui| {
                let [scale_u, scale_v] = &mut scale;
                let [move_u, move_v] = &mut translation;
                let fields = [
                    ("Scale U", scale_u),
                    ("Scale V", scale_v),
                    ("Turn", &mut rotation),
                    ("Move U", move_u),
                    ("Move V", move_v),
                ];
                for (word, value) in fields {
                    let label = ui.label(RichText::new(word).small());
                    changed |= ui
                        .add(egui::DragValue::new(value).speed(0.01))
                        .labelled_by(label.id)
                        .changed();
                }
            });
            if changed {
                out.edits.maps.push(MapEdit {
                    material: m.name.clone(),
                    unit,
                    scale,
                    rotation,
                    translation,
                });
            }
        }
    }
    ui.add_space(8.0);
    let unsaved = !open.edits.is_empty();
    ui.horizontal_wrapped(|ui| {
        out.save = ui
            .add_enabled(unsaved, filled(p, "Save to project"))
            .clicked();
        out.discard = ui.add_enabled(unsaved, outlined(p, "Discard")).clicked();
        out.restore = ui
            .add(outlined(p, "Restore original"))
            .on_hover_text("Puts the file back as it was before its first change here")
            .clicked();
    });
    status_line(ui, p, &open.status);
    out
}

/// A heading in the settings.
fn group(ui: &mut Ui, title: &str) {
    ui.add_space(8.0);
    ui.label(RichText::new(title).family(FontFamily::Name(MEDIUM.into())));
}

fn combo<T: Copy + PartialEq>(ui: &mut Ui, label: &str, value: &mut T, choices: &[(T, &str)]) {
    let shown = choices
        .iter()
        .find(|(c, _)| c == value)
        .map_or("", |(_, w)| w);
    egui::ComboBox::from_label(label)
        .selected_text(shown)
        .show_ui(ui, |ui| {
            for (c, w) in choices {
                ui.selectable_value(value, *c, *w);
            }
        });
}

fn view_tab(ui: &mut Ui, p: &Palette, open: &mut OpenModel, model: &Model) {
    let s = &mut open.settings;
    let mut shadings: Vec<(Shading, String)> = Shading::ALL
        .iter()
        .map(|&v| (v, v.word().to_string()))
        .collect();
    let mut units: Vec<(usize, String)> = Vec::new();
    for m in &model.materials {
        for (u, map) in m.maps.iter().enumerate() {
            if map.is_some() && !units.iter().any(|(x, _)| *x == u) {
                units.push((u, format!("Map {} only", u + 1)));
            }
        }
    }
    for (u, word) in units {
        shadings.push((Shading::Map(u as u8), word));
    }
    let list: Vec<(Shading, &str)> = shadings.iter().map(|(a, b)| (*a, b.as_str())).collect();
    group(ui, "Surface");
    combo(ui, "Shading", &mut s.shading, &list);
    if matches!(
        s.shading,
        Shading::Textured | Shading::Unlit | Shading::Map(_)
    ) {
        combo(
            ui,
            "Channel",
            &mut s.channel,
            &[
                (Channel::Rgb, "RGB"),
                (Channel::Red, "Red"),
                (Channel::Green, "Green"),
                (Channel::Blue, "Blue"),
                (Channel::Alpha, "Alpha"),
            ],
        );
    }
    if matches!(s.shading, Shading::UvChecker | Shading::UvColors) {
        combo(ui, "UV set", &mut s.uv_set, &[(0, "0"), (1, "1"), (2, "2")]);
    }
    combo(
        ui,
        "Alpha",
        &mut s.alpha,
        &[
            (AlphaMode::Material, "As the material"),
            (AlphaMode::Opaque, "Solid"),
            (AlphaMode::Cutout(0.5), "Cut out"),
            (AlphaMode::Blend, "Blend"),
        ],
    );
    combo(
        ui,
        "Faces",
        &mut s.culling,
        &[
            (Culling::Material, "As the material"),
            (Culling::TwoSided, "Both sides"),
            (Culling::Back, "Hide back faces"),
            (Culling::Front, "Hide front faces"),
        ],
    );
    group(ui, "Over the model");
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut s.wireframe, "Wireframe");
        ui.checkbox(&mut s.skeleton, "Skeleton");
        ui.checkbox(&mut s.normals, "Normals");
        ui.checkbox(&mut s.grid, "Grid");
        ui.checkbox(&mut s.axes, "Axes");
        ui.checkbox(&mut s.bounds, "Bounds");
    });
    group(ui, "Camera");
    let mut perspective = matches!(s.projection, Projection::Perspective(_));
    let choices = [(true, "Perspective"), (false, "Orthographic")];
    if let Some(v) = segmented(ui, p, &choices, Some(perspective)) {
        perspective = v;
        s.projection = if v {
            Projection::Perspective(35.0)
        } else {
            Projection::Orthographic
        };
    }
    if perspective && let Projection::Perspective(fov) = &mut s.projection {
        ui.add(egui::Slider::new(fov, 5.0..=120.0).text("Field of view"));
    }
    group(ui, "Textures");
    combo(
        ui,
        "Filter",
        &mut s.filter,
        &[
            (Filter::Material, "As the material"),
            (Filter::Nearest, "Nearest (pixels)"),
            (Filter::Bilinear, "Bilinear"),
            (Filter::Trilinear, "Trilinear"),
        ],
    );
    ui.add(egui::Slider::new(&mut s.mip_bias, -2.0..=4.0).text("Mip bias"));
    ui.checkbox(&mut s.apply_uv_transforms, "UV transforms of the material");
    group(ui, "Picture");
    ui.add(egui::Slider::new(&mut s.antialias, 1..=4).text("Anti-aliasing"));
    ui.add(egui::Slider::new(&mut s.exposure, 0.1..=3.0).text("Exposure"));
    ui.add(egui::Slider::new(&mut s.gamma, 0.5..=2.5).text("Gamma"));
    let mut solid = match s.background {
        Background::Solid(c) => c,
        _ => [0.5, 0.5, 0.5],
    };
    combo(
        ui,
        "Background",
        &mut s.background,
        &[
            (Background::Gradient, "Gradient"),
            (Background::Checker, "Checker"),
            (Background::Transparent, "Transparent"),
            (Background::Solid(solid), "Solid colour"),
        ],
    );
    if matches!(s.background, Background::Solid(_)) {
        ui.horizontal(|ui| {
            ui.label("Colour");
            if ui.color_edit_button_rgb(&mut solid).changed() {
                s.background = Background::Solid(solid);
            }
        });
    }
    ui.add_space(10.0);
    if ui
        .add(outlined(p, "Reset"))
        .on_hover_text("Everything on this tab and Light as it was at the start")
        .clicked()
    {
        let hidden = std::mem::take(&mut s.hidden);
        *s = Default::default();
        s.hidden = hidden;
    }
}

/// The list of lights; what was chosen, `Some(None)` for the viewer's.
fn lights_box(ui: &mut Ui, open: &OpenModel) -> Option<Option<usize>> {
    if open.light_sets.is_empty() {
        return None;
    }
    let current = open.file_light.as_ref().map(|(f, _)| f.clone());
    let short = |f: &str| f.rsplit('/').next().unwrap_or(f).to_string();
    let mut choice = None;
    ui.horizontal(|ui| {
        let label = ui.label("Lights");
        egui::ComboBox::from_id_salt("model-lights")
            .selected_text(current.as_deref().map_or("The viewer's".to_string(), short))
            .width(200.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(current.is_none(), "The viewer's")
                    .clicked()
                {
                    choice = Some(None);
                }
                for (i, set) in open.light_sets.iter().enumerate().take(LISTED) {
                    let on = current.as_deref() == Some(set.file.as_str());
                    if ui.selectable_label(on, short(&set.file)).clicked() {
                        choice = Some(Some(i));
                    }
                }
            })
            .response
            .labelled_by(label.id);
    });
    choice
}

fn cameras_box(ui: &mut Ui, pane: &mut ModelPane) {
    let Some(open) = pane.open.as_ref() else {
        return;
    };
    if open.cameras.is_empty() {
        return;
    }
    let mut choice = None;
    let shown = open
        .file_camera
        .and_then(|c| open.cameras.get(c))
        .map_or("Free", |c| c.name.as_str())
        .to_string();
    let label = ui.label("Camera");
    egui::ComboBox::from_id_salt("model-camera")
        .selected_text(shown)
        .width(160.0)
        .show_ui(ui, |ui| {
            if ui
                .selectable_label(open.file_camera.is_none(), "Free")
                .clicked()
            {
                choice = Some(None);
            }
            for (i, c) in open.cameras.iter().enumerate().take(LISTED) {
                let text = format!(
                    "{}, {}",
                    c.name,
                    c.file.rsplit('/').next().unwrap_or(&c.file)
                );
                if ui
                    .selectable_label(open.file_camera == Some(i), text)
                    .clicked()
                {
                    choice = Some(Some(i));
                }
            }
        })
        .response
        .labelled_by(label.id);
    if let Some(choice) = choice {
        pane.choose_camera(choice);
    }
}

fn light_tab(ui: &mut Ui, p: &Palette, open: &mut OpenModel) -> Option<Option<usize>> {
    group(ui, "From a file");
    let chosen = lights_box(ui, open);
    let s = &mut open.settings;
    group(ui, "Light");
    ui.checkbox(&mut s.game_lighting, "Game lighting")
        .on_hover_text("Shape the light through the material's own tables, as the game does");
    ui.checkbox(&mut s.headlight, "From the camera");
    if !s.headlight {
        ui.add(egui::Slider::new(&mut s.light_yaw, -3.2..=3.2).text("Direction"));
        ui.add(egui::Slider::new(&mut s.light_pitch, -1.57..=1.57).text("Height"));
    }
    ui.add(egui::Slider::new(&mut s.light_strength, 0.0..=3.0).text("Strength"));
    ui.add(egui::Slider::new(&mut s.ambient, 0.0..=2.0).text("Ambient"));
    ui.horizontal(|ui| {
        ui.label("Colour");
        ui.color_edit_button_rgb(&mut s.light_color);
    });
    group(ui, "What reacts to it");
    ui.checkbox(&mut s.specular, "Highlights");
    if s.specular {
        ui.add(egui::Slider::new(&mut s.highlight, 0.0..=1.5).text("Highlight strength"));
    }
    ui.checkbox(&mut s.normal_maps, "Normal maps");
    ui.checkbox(&mut s.environment_maps, "Reflections");
    ui.add_space(6.0);
    ui.add(
        egui::Label::new(
            RichText::new("The game picks its lights by scene in its own code; choose a file's lights to come close, or set this one by hand.")
                .small()
                .color(p.on_surface_variant),
        )
        .wrap(),
    );
    chosen
}

fn maps_tab(ui: &mut Ui, p: &Palette, open: &mut OpenModel, model: &Model) {
    let missing = missing_textures(model, &open.textures);
    for name in &missing {
        if let Some((_, other, file)) = open.similar.iter().find(|(n, _, _)| n == name) {
            ui.label(
                RichText::new(format!(
                    "{name} is nowhere in this project. Nearest name: {other}, in {}.",
                    file.rsplit('/').next().unwrap_or(file)
                ))
                .small()
                .color(p.warn),
            );
        }
    }
    for (i, m) in model.materials.iter().enumerate() {
        group(ui, &m.name);
        ui.label(
            RichText::new(material_line(m))
                .small()
                .color(p.on_surface_variant),
        );
        for (u, map) in m.maps.iter().enumerate() {
            let Some(map) = map else { continue };
            let selected = open.map == Some((i, u));
            let found = !missing.contains(&map.texture);
            let mut text = RichText::new(map_line(map)).small();
            if !found {
                text = text.color(p.warn);
            }
            let response = ui.selectable_label(selected, text);
            let response = if found {
                response.on_hover_text("Show this map with its UV layout")
            } else {
                response
                    .on_hover_text("Found nowhere in the project: the game may fill it at runtime")
            };
            if response.clicked() {
                open.map = Some((i, u));
                open.map_picture = None;
            }
        }
        let used = m.stages.iter().filter(|s| stage_does_something(s)).count();
        egui::CollapsingHeader::new(format!("Combiner stages ({used})"))
            .id_salt(("model-stages", i))
            .show(ui, |ui| {
                for (n, s) in m.stages.iter().enumerate() {
                    if stage_does_something(s) {
                        ui.label(
                            RichText::new(stage_line(n, s))
                                .small()
                                .family(egui::FontFamily::Monospace),
                        );
                    }
                }
                ui.label(RichText::new(alpha_word(m.alpha_test)).small());
                let blend = if m.blend.enabled {
                    format!("Blend {:?} + {:?}", m.blend.src, m.blend.dst)
                } else {
                    "No blending".to_string()
                };
                ui.label(RichText::new(blend).small());
            });
    }
    let Some((i, u)) = open.map else { return };
    let Some(map) = model
        .materials
        .get(i)
        .and_then(|m| m.maps.get(u))
        .and_then(|m| m.as_ref())
    else {
        return;
    };
    ui.add_space(10.0);
    ui.label(RichText::new(&map.texture).family(FontFamily::Name(MEDIUM.into())));
    let channels = [
        (Channel::Rgb, "RGB"),
        (Channel::Red, "R"),
        (Channel::Green, "G"),
        (Channel::Blue, "B"),
        (Channel::Alpha, "A"),
    ];
    if let Some(c) = segmented(ui, p, &channels, Some(open.channel)) {
        open.channel = c;
    }
    let key = (i, u, open.channel);
    if open.map_picture.as_ref().is_none_or(|(_, k)| *k != key) {
        let image = open
            .textures
            .map
            .get(&map.texture)
            .and_then(|t| t.levels.first());
        let layout = uv_layout(model, &map.texture, image, 320, open.channel);
        let picture = egui::ColorImage::from_rgba_unmultiplied(
            [layout.width, layout.height],
            bytes(&layout.pixels),
        );
        let handle = ui
            .ctx()
            .load_texture("model-map", picture, TextureOptions::NEAREST);
        open.map_picture = Some((handle, key));
    }
    if let Some((handle, _)) = &open.map_picture {
        let size = handle.size_vec2();
        ui.add(
            egui::Image::new((handle.id(), size))
                .fit_to_exact_size(size)
                .alt_text("The map with its UV layout"),
        );
    }
    if let Some(t) = open.textures.map.get(&map.texture) {
        let first = &t.levels[0];
        ui.label(
            RichText::new(format!(
                "{} × {}, {}",
                first.width,
                first.height,
                count(t.levels.len(), "mip level", "mip levels")
            ))
            .small()
            .color(p.on_surface_variant),
        );
    }
}

fn stage_does_something(s: &citrustool_model::scene::Stage) -> bool {
    !(s.color_combine == Combine::Replace
        && s.color_sources[0] == Source::Previous
        && s.alpha_combine == Combine::Replace
        && s.alpha_sources[0] == Source::Previous
        && s.color_scale == 1.0
        && s.alpha_scale == 1.0)
}

fn alpha_word(test: AlphaTest) -> String {
    match test {
        AlphaTest::Off => "No alpha test".into(),
        AlphaTest::Never => "Alpha test: never".into(),
        AlphaTest::Always => "Alpha test: always".into(),
        AlphaTest::Equal(v) => format!("Alpha test: = {v}"),
        AlphaTest::NotEqual(v) => format!("Alpha test: not {v}"),
        AlphaTest::Less(v) => format!("Alpha test: < {v}"),
        AlphaTest::LessEqual(v) => format!("Alpha test: at most {v}"),
        AlphaTest::Greater(v) => format!("Alpha test: > {v}"),
        AlphaTest::GreaterEqual(v) => format!("Alpha test: at least {v}"),
    }
}

/// The export's settings; whether Export was pressed.
fn export_tab(ui: &mut Ui, p: &Palette, open: &mut OpenModel) -> bool {
    let mut target = open.target.unwrap_or(Target::Blender);
    if target_box(ui, "model-expert-target", &mut target) {
        open.options = target.options();
    }
    open.target = Some(target);
    let o = &mut open.options;
    group(ui, "File");
    let formats: Vec<(Format, &str)> = Format::ALL.iter().map(|f| (*f, f.word())).collect();
    combo(ui, "Format", &mut o.format, &formats);
    let choices = [(Up::Y, "Y up"), (Up::Z, "Z up")];
    if o.format == Format::Glb || o.format == Format::Gltf {
        // glTF is Y up by its definition
        o.up = Up::Y;
    }
    ui.add_enabled_ui(!matches!(o.format, Format::Glb | Format::Gltf), |ui| {
        if let Some(u) = segmented(ui, p, &choices, Some(o.up)) {
            o.up = u;
        }
    });
    ui.add(
        egui::Slider::new(&mut o.scale, 0.001..=1000.0)
            .logarithmic(true)
            .text("Scale"),
    );
    ui.checkbox(&mut o.flip_v, "Flip V")
        .on_hover_text("For a tool that shows the textures upside down");
    group(ui, "What goes in");
    let skeleton = o.format.holds_skeleton();
    ui.add_enabled(
        skeleton,
        egui::Checkbox::new(&mut o.skeleton, "Skeleton and weights"),
    )
    .on_disabled_hover_text("This format holds no skeleton: the model goes in its bind pose");
    ui.checkbox(&mut o.normals, "Normals");
    ui.add_enabled(o.normals, egui::Checkbox::new(&mut o.tangents, "Tangents"));
    ui.add_enabled(
        o.format.holds_vertex_colors(),
        egui::Checkbox::new(&mut o.vertex_colors, "Vertex colours"),
    )
    .on_disabled_hover_text("This format holds no vertex colours");
    ui.checkbox(&mut o.hidden_meshes, "The game's hidden meshes");
    group(ui, "Animation");
    let moving = o.format.holds_animation() && o.skeleton;
    let player_has = open.player.chosen.is_some();
    let mut choices = vec![(AnimationExport::None, "None")];
    if moving && player_has {
        choices.push((AnimationExport::Chosen, "The one chosen, moving"));
    }
    if moving && !open.player.choices.is_empty() {
        choices.push((AnimationExport::All, "All that fit, moving"));
    }
    if player_has {
        choices.push((AnimationExport::Held, "Held at this frame"));
    }
    if !choices.iter().any(|(c, _)| *c == open.animation_export) {
        open.animation_export = AnimationExport::None;
    }
    combo(ui, "Moves", &mut open.animation_export, &choices);
    ui.add(
        egui::Label::new(
            RichText::new("glTF, FBX, COLLADA and SMD hold a skeleton's moves, SMD without its scale. A material's and what shows when stay behind; hold a frame to keep them.")
                .small()
                .color(p.on_surface_variant),
        )
        .wrap(),
    );
    let o = &mut open.options;
    group(ui, "Textures");
    ui.add_enabled(
        o.format.holds_textures(),
        egui::Checkbox::new(&mut o.textures, "With its textures as PNG"),
    )
    .on_disabled_hover_text("STL holds the shape alone");
    combo(
        ui,
        "Alpha",
        &mut o.alpha,
        &[
            (AlphaOut::Keep, "In the PNG"),
            (AlphaOut::Strip, "Solid PNG"),
            (AlphaOut::Split, "Grey PNG beside it"),
        ],
    );
    ui.add(
        egui::Label::new(
            RichText::new("Many game textures use alpha as a mask, not as transparency: an editor may show holes when it stays in the PNG.")
                .small()
                .color(p.on_surface_variant),
        )
        .wrap(),
    );
    ui.add_space(8.0);
    let label = ui.label("Folder");
    ui.add(egui::TextEdit::singleline(&mut open.folder).desired_width(f32::INFINITY))
        .labelled_by(label.id);
    ui.add_space(8.0);
    ui.add(filled(p, "Export"))
        .on_hover_text("Meshes hidden on the left stay out")
        .clicked()
}

/// What the model is made of; whether "Read again" was pressed.
fn info_tab(ui: &mut Ui, p: &Palette, open: &mut OpenModel, model: &Model) -> bool {
    group(ui, &model.name);
    let vertices: usize = model.meshes.iter().map(|m| m.positions.len()).sum();
    let triangles: usize = model.meshes.iter().map(|m| m.triangles()).sum();
    let mut lines = vec![
        count(model.meshes.len(), "mesh", "meshes"),
        count(vertices, "vertex", "vertices"),
        count(triangles, "triangle", "triangles"),
        count(model.bones.len(), "bone", "bones"),
        count(model.materials.len(), "material", "materials"),
    ];
    if let Some((lo, hi)) = model.bounds() {
        lines.push(format!(
            "Size {:.2} × {:.2} × {:.2}",
            hi[0] - lo[0],
            hi[1] - lo[1],
            hi[2] - lo[2]
        ));
    }
    let mut pixels = 0usize;
    for t in open.textures.map.values() {
        pixels += t.levels.iter().map(|l| l.pixels.len() * 4).sum::<usize>();
    }
    lines.push(format!(
        "{} loaded, {} KiB as RGBA",
        count(open.textures.map.len(), "texture", "textures"),
        pixels / 1024
    ));
    for line in lines {
        ui.label(line);
    }
    let missing = missing_textures(model, &open.textures);
    if !missing.is_empty() {
        group(ui, "Textures found nowhere");
        for m in missing {
            ui.label(RichText::new(m).color(p.warn));
        }
    }
    if !model.bones.is_empty() {
        group(ui, "Bones");
        for b in &model.bones {
            let parent = b.parent.and_then(|p| model.bones.get(p));
            let line = match parent {
                Some(parent) => format!("{}, on {}", b.name, parent.name),
                None => b.name.clone(),
            };
            ui.label(RichText::new(line).small());
        }
    }
    ui.add_space(8.0);
    ui.add(outlined(p, "Read again"))
        .on_hover_text("Read the file and its textures from disk: after editing a texture, say")
        .clicked()
}

#[cfg(test)]
mod tests {
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::super::tests::{Fixture, fixture, harness, harness_sized, state_at};
    use citrustool_model::testing::{cgfx_animated, cgfx_model};

    const FILE: &str = "0000/romfs/Model/thing.bcres";

    fn with_model(f: &Fixture) {
        let path = f.dir.path().join("project").join(FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, cgfx_model()).unwrap();
    }

    fn files_harness(f: &Fixture) -> egui_kittest::Harness<'static, crate::state::GuiState> {
        with_model(f);
        let mut harness = harness(state_at(f, "project/"));
        harness.get_by_label("Files (F)").click();
        harness.run();
        harness
    }

    fn open_file(h: &mut egui_kittest::Harness<'static, crate::state::GuiState>) {
        h.get_by_label("thing.bcres").click();
        h.run();
    }

    #[test]
    fn a_model_file_carries_its_tag_and_shows_the_model() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_file(&mut harness);
        assert!(harness.query_by_label("Model view").is_some());
        let state = harness.state();
        let open = state.model_panes[0].open.as_ref().unwrap();
        assert_eq!(open.models[0].name, "thing");
        assert!(open.picture.is_some(), "the picture is on screen");
    }

    #[test]
    fn a_drag_turns_the_model() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_file(&mut harness);
        let before = harness.state().model_panes[0].open.as_ref().unwrap().camera;
        let rect = harness.get_by_label("Model view").rect();
        let center = rect.center();
        harness.drag_at(center);
        harness.run();
        harness.hover_at(center + eframe::egui::vec2(40.0, 10.0));
        harness.run();
        harness.drop_at(center + eframe::egui::vec2(40.0, 10.0));
        harness.run();
        let after = harness.state().model_panes[0].open.as_ref().unwrap().camera;
        assert!(after.yaw < before.yaw, "{} {}", before.yaw, after.yaw);
    }

    #[test]
    fn pictures_do_not_go_into_the_project() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_file(&mut harness);
        let romfs = f.dir.path().join("project/0000/romfs");
        let pane = &mut harness.state_mut().model_panes[0];
        pane.save_frames(&romfs.join("frames"), (8, 8), false);
        assert!(!romfs.join("frames").exists());
        pane.save_picture(&romfs.join("a.png"), (8, 8));
        assert!(!romfs.join("a.png").exists());
        assert!(matches!(
            pane.open.as_ref().unwrap().status,
            Some(crate::state::Status::Error(_))
        ));
    }

    #[test]
    fn the_expert_exports_for_the_chosen_editor() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_file(&mut harness);
        let out = tempfile::tempdir().unwrap();
        {
            let pane = &mut harness.state_mut().model_panes[0];
            pane.open.as_mut().unwrap().folder = out.path().display().to_string();
        }
        // the target box and Export moved from the simple view to the expert's Export tab
        harness
            .get_by_role_and_label(eframe::egui::accesskit::Role::Button, "Expert")
            .click();
        harness.run();
        harness.get_by_label("Export").click();
        harness.run();
        harness
            .get_all_by_label("Export")
            .last()
            .unwrap()
            .click_accesskit();
        harness.run();
        assert!(out.path().join("thing.glb").is_file());
    }

    #[test]
    fn the_expert_view_sets_view_and_export() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_file(&mut harness);
        harness
            .get_by_role_and_label(eframe::egui::accesskit::Role::Button, "Expert")
            .click();
        harness.run();
        assert!(harness.state().model_panes[0].expert);
        // the views
        harness.get_by_label("Top").click();
        harness.run();
        let pitch = harness.state().model_panes[0]
            .open
            .as_ref()
            .unwrap()
            .camera
            .pitch;
        assert!(pitch > 1.5);
        // a mesh left out stays out of the picture's settings
        harness.get_by_label("arm, skin_material (1)").click();
        harness.run();
        assert!(
            harness.state().model_panes[0]
                .open
                .as_ref()
                .unwrap()
                .settings
                .hidden
                .contains(&0)
        );
        // every tab draws
        for tab in ["Light", "Maps", "Export", "Info", "View"] {
            harness.get_all_by_label(tab).last().unwrap().click();
            harness.run();
        }
        // below the test window's fold, where a pointer does not land
        harness.get_by_label("Skeleton").click_accesskit();
        harness.run();
        assert!(
            harness.state().model_panes[0]
                .open
                .as_ref()
                .unwrap()
                .settings
                .skeleton
        );
        harness.get_by_label("Simple").click();
        harness.run();
        assert!(!harness.state().model_panes[0].expert);
    }

    #[test]
    fn the_maps_tab_shows_a_map_with_its_layout() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_file(&mut harness);
        harness
            .get_by_role_and_label(eframe::egui::accesskit::Role::Button, "Expert")
            .click();
        harness.run();
        harness.get_by_label("Maps").click();
        harness.run();
        // the left column's name and the heading on the Maps tab share it
        harness
            .get_all_by_label("skin_material")
            .next()
            .unwrap()
            .click();
        harness.run();
        let open = harness.state_mut();
        let open = open.model_panes[0].open.as_ref().unwrap();
        assert_eq!(open.map, Some((0, 0)));
        assert!(open.map_picture.is_some());
    }

    #[test]
    fn the_card_exports_every_model() {
        let f = fixture();
        with_model(&f);
        let out = f.dir.path().join("exported");
        let mut state = state_at(&f, "project/");
        state.model_card.output = out.display().to_string();
        // step 2 lists what changed above the tools: the card needs the room
        let mut harness = harness_sized(state, 0.25, eframe::egui::vec2(1100.0, 1000.0));
        harness.get_by_label("Models (D)").click();
        harness.run();
        harness.get_all_by_label("Export").last().unwrap().click();
        harness.run();
        assert!(out.join("thing/thing.glb").is_file());
        assert!(
            harness
                .query_all_by_label_contains("Exported 1 model (1 file)")
                .next()
                .is_some()
        );
    }

    #[test]
    fn a_file_that_cannot_be_read_says_so_and_is_not_read_again() {
        let f = fixture();
        let path = f.dir.path().join("project").join(FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut broken = cgfx_model();
        // its meshes' list points nowhere
        let at = broken.len() - 4;
        broken.truncate(at);
        std::fs::write(&path, &broken).unwrap();
        let mut pane = crate::model::ModelPane::open(&f.dir.path().join("project")).unwrap();
        pane.choose("0000/romfs/absent.bcres", true);
        for _ in 0..200 {
            pane.choose("0000/romfs/absent.bcres", true);
            if pane.load_error.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(pane.load_error.is_some());
        pane.choose("0000/romfs/absent.bcres", true);
        assert!(!pane.busy(), "a failed file is not read again each frame");
        assert!(pane.load_error.is_some());
    }

    #[test]
    fn the_expert_view_alone_draws_the_model_while_it_is_open() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_file(&mut harness);
        harness
            .get_by_role_and_label(eframe::egui::accesskit::Role::Button, "Expert")
            .click();
        harness.run();
        assert_eq!(harness.query_all_by_label("Model view").count(), 1);
    }

    #[test]
    fn reading_again_keeps_the_expert_view_and_the_settings() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_file(&mut harness);
        harness
            .get_by_role_and_label(eframe::egui::accesskit::Role::Button, "Expert")
            .click();
        harness.run();
        {
            let open = harness.state_mut().model_panes[0].open.as_mut().unwrap();
            open.settings.wireframe = true;
            open.tab = crate::model::Tab::Info;
            open.camera.yaw = 1.25;
        }
        harness.run();
        harness.get_by_label("Read again").click_accesskit();
        harness.run();
        harness.run();
        let pane = &harness.state().model_panes[0];
        assert!(pane.expert);
        let open = pane.open.as_ref().unwrap();
        assert!(open.settings.wireframe);
        assert_eq!(open.camera.yaw, 1.25);
    }

    #[test]
    fn a_picture_from_before_a_change_of_model_is_dropped() {
        let painter = crate::model::Painter::default();
        let model = std::sync::Arc::new(citrustool_model::scene::Model::default());
        let textures = std::sync::Arc::new(citrustool_model::render::Textures::default());
        // a picture large enough to still be on its way
        painter.ask(
            crate::model::Job {
                camera: citrustool_model::render::Camera::framing(&model),
                settings: citrustool_model::render::Settings::default(),
                size: (2048, 2048),
                model,
                textures,
            },
            true,
            None,
        );
        painter.restart();
        std::thread::sleep(std::time::Duration::from_millis(1500));
        assert!(painter.take().is_none());
    }

    fn animated_harness(f: &Fixture) -> egui_kittest::Harness<'static, crate::state::GuiState> {
        let path = f.dir.path().join("project").join(FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, cgfx_animated()).unwrap();
        let mut h = harness(state_at(f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        open_file(&mut h);
        h
    }

    const OTHER: &str = "0000/romfs/Model/other.bcres";

    /// `thing.bcres` with its own animations, and `other.bcres` with the same ones, which fit it.
    fn two_files_harness(f: &Fixture) -> egui_kittest::Harness<'static, crate::state::GuiState> {
        for file in [FILE, OTHER] {
            let path = f.dir.path().join("project").join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, cgfx_animated()).unwrap();
        }
        let mut h = harness(state_at(f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        open_file(&mut h);
        h
    }

    fn player<'a>(
        h: &'a egui_kittest::Harness<'static, crate::state::GuiState>,
    ) -> &'a crate::model::Player {
        &h.state().model_panes[0].open.as_ref().unwrap().player
    }

    /// Chooses `wave` by its line in the list.
    fn choose_wave(h: &mut egui_kittest::Harness<'static, crate::state::GuiState>) {
        h.get_all_by_label("wave 0.3 s").next().unwrap().click();
        h.run();
    }

    #[test]
    fn simple_lists_animations_in_two_groups() {
        let f = fixture();
        let mut h = two_files_harness(&f);
        assert!(h.query_by_label("In this file").is_some());
        assert!(h.query_by_label("From other files").is_some());
        let choices = player(&h).choices.clone();
        let own = choices.iter().filter(|c| c.file == FILE).count();
        assert!(own > 0 && own < choices.len(), "both groups hold some");
        // its name and length in seconds
        assert_eq!(
            h.query_all_by_label("wave 0.3 s").count(),
            2,
            "one in each group"
        );
        // the expert's controls are not here
        for gone in ["Export", "Material", "Clay", "Wireframe", "For"] {
            assert!(h.query_by_label(gone).is_none(), "{gone}");
        }
        choose_wave(&mut h);
        let p = player(&h);
        assert_eq!(
            p.choices[p.chosen.unwrap()].file,
            FILE,
            "the file's own first"
        );
        assert!(
            h.query_by_label("thing, 10 frames at 30 per second")
                .is_some(),
            "the title line"
        );
        assert!(h.query_by_label("0 / 10").is_some());
        // Down goes to the next line of the list
        let before = player(&h).chosen;
        h.key_press(eframe::egui::Key::ArrowDown);
        h.run();
        assert_eq!(player(&h).chosen, before.map(|c| c + 1));
    }

    /// Whether the control named `label` shows as on.
    fn on(h: &egui_kittest::Harness<'static, crate::state::GuiState>, label: &str) -> bool {
        h.get_by_label(label).accesskit_node().toggled()
            == Some(eframe::egui::accesskit::Toggled::True)
    }

    #[test]
    fn still_goes_back_to_the_bind_pose() {
        let f = fixture();
        let mut h = animated_harness(&f);
        assert!(on(&h, "Still (no animation)"), "still until a choice");
        choose_wave(&mut h);
        h.get_by_label("Still (no animation)").click();
        h.run();
        assert_eq!(player(&h).chosen, None);
        assert!(player(&h).animations.is_empty());
        // the walk starts at Still: Down to the first line, Up back to Still
        h.key_press(eframe::egui::Key::ArrowDown);
        h.run();
        assert_eq!(player(&h).chosen, Some(0));
        h.key_press(eframe::egui::Key::ArrowUp);
        h.run();
        assert_eq!(player(&h).chosen, None);
    }

    /// `n` animations of this file named `a000`…, put in the list of the open model.
    fn many(h: &mut egui_kittest::Harness<'static, crate::state::GuiState>, n: usize) {
        let open = h.state_mut().model_panes[0].open.as_mut().unwrap();
        let path = open.path.clone();
        open.player.choices = (0..n)
            .map(|i| {
                let mut a = citrustool_model::project::AnimationInfo::default();
                a.file = path.clone();
                a.name = format!("a{i:03}");
                a.frames = 30.0;
                a
            })
            .collect();
        h.run();
    }

    #[test]
    fn a_long_list_builds_only_the_lines_in_view() {
        let f = fixture();
        let mut h = animated_harness(&f);
        many(&mut h, 150);
        let built = h.query_all_by_label_contains("1.0 s").count();
        assert!(built > 5 && built < 60, "{built} lines built");
        // the filter narrows it, and the list follows it
        h.state_mut().model_panes[0]
            .open
            .as_mut()
            .unwrap()
            .player
            .filter = "a149".into();
        h.run();
        assert_eq!(h.query_all_by_label_contains("1.0 s").count(), 1);
    }

    #[test]
    fn the_keys_walk_only_the_lines_listed() {
        let f = fixture();
        let mut h = animated_harness(&f);
        many(&mut h, 205);
        h.state_mut().model_panes[0].choose_animation(Some(super::LISTED - 1));
        h.run();
        h.key_press(eframe::egui::Key::ArrowDown);
        h.run();
        assert_eq!(
            player(&h).chosen,
            Some(super::LISTED - 1),
            "the last line listed"
        );
    }

    #[test]
    fn down_from_a_choice_not_listed_starts_at_the_first_animation() {
        let f = fixture();
        let mut h = animated_harness(&f);
        many(&mut h, 205);
        h.state_mut().model_panes[0].choose_animation(Some(204));
        h.run();
        h.key_press(eframe::egui::Key::ArrowDown);
        h.run();
        assert!(
            player(&h).chosen.is_some(),
            "an animation, not the still pose"
        );
    }

    #[test]
    fn the_blender_hover_names_what_goes_along() {
        assert_eq!(
            super::blender_hover(None, "/out"),
            "Write the model with its textures as GLB to /out"
        );
        assert_eq!(
            super::blender_hover(Some("wave"), "/out"),
            "Write the model with its textures and the animation wave as GLB to /out"
        );
    }

    #[test]
    fn switches_show_on_by_a_mark_not_colour_alone() {
        let f = fixture();
        let mut h = animated_harness(&f);
        choose_wave(&mut h);
        // the name stays the same either way; on, a check mark goes in front
        let looping = player(&h).looping;
        assert_eq!(on(&h, "Loop"), looping);
        let off = h.get_by_label("Slow").rect().width();
        assert!(!on(&h, "Slow"));
        h.get_by_label("Slow").click();
        h.run();
        assert!(on(&h, "Slow"));
        let width = h.get_by_label("Slow").rect().width();
        assert!((width - off - super::MARK).abs() < 0.5, "room for the mark");
    }

    #[test]
    fn the_frame_bar_has_a_tick_at_each_end() {
        assert_eq!(super::TICKS, 10);
        assert_eq!((0..=super::TICKS).filter(|t| t % 5 == 0).count(), 3);
    }

    #[test]
    fn the_expert_view_tab_offers_the_shading() {
        let f = fixture();
        let mut h = files_harness(&f);
        open_file(&mut h);
        h.get_by_role_and_label(eframe::egui::accesskit::Role::Button, "Expert")
            .click();
        h.run();
        h.get_all_by_label("View").last().unwrap().click();
        h.run();
        // a box "Shading" whose list holds the simple view's former three, and more
        h.get_by_label("Shading").click_accesskit();
        h.run();
        for s in ["Material", "Clay", "Wireframe"] {
            assert!(h.query_all_by_label(s).next().is_some(), "{s}");
        }
        h.get_all_by_label("Clay").last().unwrap().click_accesskit();
        h.run();
        assert_eq!(
            h.state().model_panes[0]
                .open
                .as_ref()
                .unwrap()
                .settings
                .shading,
            citrustool_model::render::Shading::Clay
        );
    }

    #[test]
    fn space_plays_and_pauses() {
        let f = fixture();
        let mut h = animated_harness(&f);
        choose_wave(&mut h);
        // playing, it keeps asking for frames: stepped, not run until still
        h.key_press(eframe::egui::Key::Space);
        h.run_steps(2);
        assert!(player(&h).running);
        h.get_by_label("Pause");
        h.key_press(eframe::egui::Key::Space);
        h.run();
        assert!(!player(&h).running);
        h.get_by_label("Play");
        // a text field keeps its Space
        h.get_by_label("Search files").focus();
        h.run();
        h.key_press(eframe::egui::Key::Space);
        h.run();
        assert!(!player(&h).running);
    }

    #[test]
    fn arrows_step_frames() {
        let f = fixture();
        let mut h = animated_harness(&f);
        choose_wave(&mut h);
        let before = h.state().model_panes[0]
            .open
            .as_ref()
            .unwrap()
            .asked
            .clone();
        h.key_press(eframe::egui::Key::ArrowRight);
        h.run();
        assert_eq!(player(&h).frame, 1.0);
        assert!(h.query_by_label("1 / 10").is_some());
        assert_ne!(
            h.state().model_panes[0].open.as_ref().unwrap().asked,
            before,
            "a new picture was asked for"
        );
        h.key_press(eframe::egui::Key::ArrowRight);
        h.key_press(eframe::egui::Key::ArrowLeft);
        h.run();
        assert_eq!(player(&h).frame, 1.0);
        h.key_press(eframe::egui::Key::ArrowLeft);
        h.key_press(eframe::egui::Key::ArrowLeft);
        h.run();
        assert_eq!(player(&h).frame, 0.0, "not before the first");
    }

    #[test]
    fn slow_is_quarter_speed() {
        let f = fixture();
        let mut h = animated_harness(&f);
        choose_wave(&mut h);
        assert_eq!(player(&h).speed, 1.0);
        h.get_by_label("Slow").click();
        h.run();
        assert_eq!(player(&h).speed, crate::model::SLOW);
        assert_eq!(crate::model::SLOW, 0.25);
        h.get_by_label("Slow").click();
        h.run();
        assert_eq!(player(&h).speed, 1.0);
        // Loop is a switch beside it
        let looping = player(&h).looping;
        h.get_by_label("Loop").click();
        h.run();
        assert_eq!(player(&h).looping, !looping);
    }

    #[test]
    fn save_as_video_writes_an_apng() {
        let f = fixture();
        let mut h = animated_harness(&f);
        assert!(
            h.get_by_label("Save as video (PNG)")
                .accesskit_node()
                .is_disabled(),
            "there before a choice, not yet usable"
        );
        choose_wave(&mut h);
        assert!(
            !h.get_by_label("Save as video (PNG)")
                .accesskit_node()
                .is_disabled()
        );
        let target = f.dir.path().join("video.png");
        let pane = &mut h.state_mut().model_panes[0];
        let size = pane.open.as_ref().unwrap().view_size;
        assert!(size.0 > 64 && size.1 > 64, "the view's size: {size:?}");
        pane.save_video(&target, false);
        let png = std::fs::read(&target).unwrap();
        assert!(png.windows(4).any(|w| w == b"acTL"));
        // IHDR: the width and height follow the chunk's type
        let at = png.windows(4).position(|w| w == b"IHDR").unwrap() + 4;
        let width = u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
        let height = u32::from_be_bytes(png[at + 4..at + 8].try_into().unwrap());
        assert_eq!((width as usize, height as usize), size);
    }

    #[test]
    fn save_for_blender_exports_gltf_with_the_animation() {
        let f = fixture();
        let mut h = animated_harness(&f);
        choose_wave(&mut h);
        let out = tempfile::tempdir().unwrap();
        {
            let open = h.state_mut().model_panes[0].open.as_mut().unwrap();
            open.folder = out.path().display().to_string();
            // the expert's choice, which the simple button leaves alone
            open.target = Some(citrustool_model::export::Target::Maya);
            open.options = citrustool_model::export::Target::Maya.options();
        }
        h.get_by_label("Save for Blender (glTF)").click();
        h.run();
        let glb = std::fs::read(out.path().join("thing.glb")).unwrap();
        assert!(glb.windows(12).any(|w| w == b"\"animations\""));
        let open = h.state().model_panes[0].open.as_ref().unwrap();
        assert_eq!(open.target, Some(citrustool_model::export::Target::Maya));
        assert_eq!(
            open.options,
            citrustool_model::export::Target::Maya.options()
        );
        assert_eq!(open.animation_export, crate::model::AnimationExport::None);
        assert!(matches!(open.status, Some(crate::state::Status::Info(_))));
    }

    #[test]
    fn no_animations_line() {
        let f = fixture();
        let mut h = files_harness(&f);
        open_file(&mut h);
        assert!(h.query_by_label("No animation fits this model.").is_some());
        assert!(h.query_by_label("Model view").is_some(), "the model still");
        assert!(h.query_by_label("Play").is_none());
        assert!(h.query_by_label("In this file").is_none());
    }

    #[test]
    fn playback_stops_on_file_change() {
        let f = fixture();
        let mut h = two_files_harness(&f);
        choose_wave(&mut h);
        h.key_press(eframe::egui::Key::Space);
        h.run_steps(2);
        assert!(player(&h).running);
        h.get_by_label("other.bcres").click();
        h.run();
        h.run();
        let open = h.state().model_panes[0].open.as_ref().unwrap();
        assert_eq!(open.path, OTHER);
        assert!(!open.player.running && open.player.chosen.is_none());
        open_file(&mut h);
        h.run();
        assert!(!player(&h).running, "nor when it comes back");
    }

    #[test]
    fn restore_original_shows_when_the_file_changed() {
        let f = fixture();
        let mut h = animated_harness(&f);
        assert!(h.query_by_label("Restore original").is_none());
        {
            let pane = &mut h.state_mut().model_panes[0];
            pane.change(|e| e.shown.push(("arm".into(), false)));
            pane.save_edits(false);
        }
        h.run();
        h.run();
        h.get_by_label("Restore original").click();
        h.run();
        h.run();
        assert!(h.query_by_label("Restore original").is_none());
    }

    /// The simple model view at 1440 × 900 dark, `wave` chosen and four frames in, to
    /// `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_simple_model_view() {
        use eframe::egui;
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        for file in [FILE, OTHER] {
            let path = f.dir.path().join("project").join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, cgfx_animated()).unwrap();
        }
        let mut state = state_at(&f, "project/");
        state.theme = egui::ThemePreference::Dark;
        state.sync_form();
        state.open_files(Some(FILE.into()));
        state.tick();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1440.0, 900.0))
            .wgpu()
            .with_accessibility_check(false)
            .with_context_setup(|ctx| {
                crate::theme::install_fonts(ctx, false);
                crate::theme::install_style(ctx, egui::ThemePreference::Dark);
            })
            .build_ui_state(
                |ui, state: &mut crate::state::GuiState| super::super::draw(ui, state),
                state,
            );
        h.run();
        choose_wave(&mut h);
        h.state_mut().model_panes[0]
            .open
            .as_mut()
            .unwrap()
            .player
            .frame = 4.0;
        h.run();
        h.render()
            .unwrap()
            .save(dir.join("stage7-model-simple.png"))
            .unwrap();
    }

    #[test]
    fn an_animation_plays_and_changes_the_picture() {
        let f = fixture();
        let mut h = animated_harness(&f);
        // the expert's toolbar keeps the list as a box, its steps as buttons
        h.get_by_role_and_label(eframe::egui::accesskit::Role::Button, "Expert")
            .click();
        h.run();
        assert!(h.query_by_label("Animation").is_some(), "the list is there");
        let wave = {
            let pane = &mut h.state_mut().model_panes[0];
            let open = pane.open.as_ref().unwrap();
            assert_eq!(open.player.choices.len(), 3);
            assert!(open.player.chosen.is_none(), "it starts in the bind pose");
            let wave = open.player.choices.iter().position(|c| c.name == "wave");
            pane.choose_animation(wave);
            wave
        };
        h.run();
        let before = {
            let open = h.state().model_panes[0].open.as_ref().unwrap();
            assert_eq!(open.player.chosen, wave);
            assert_eq!(open.player.frames, 10.0);
            assert!(open.player.looping);
            open.asked.clone()
        };
        h.get_by_label(">").click();
        h.run();
        let open = h.state().model_panes[0].open.as_ref().unwrap();
        assert_eq!(open.player.frame, 1.0);
        assert_ne!(open.asked, before, "a new picture was asked for");
    }

    #[test]
    fn the_player_runs_goes_round_and_stops_at_the_end() {
        let f = fixture();
        let mut h = animated_harness(&f);
        let pane = &mut h.state_mut().model_panes[0];
        let wave = pane
            .open
            .as_ref()
            .unwrap()
            .player
            .choices
            .iter()
            .position(|c| c.name == "wave");
        pane.choose_animation(wave);
        let player = &mut pane.open.as_mut().unwrap().player;
        player.running = true;
        player.advance(0.1);
        assert!((player.frame - 3.0).abs() < 1e-4, "thirty frames a second");
        player.speed = 2.0;
        player.advance(0.1);
        assert!((player.frame - 9.0).abs() < 1e-4);
        player.advance(0.1);
        assert!((player.frame - 5.0).abs() < 1e-4, "round again");
        player.looping = false;
        player.advance(1.0);
        assert_eq!(player.frame, 10.0);
        assert!(!player.running, "it stays at the end");
    }

    #[test]
    fn choosing_the_bind_pose_again_lets_go_of_the_animation() {
        let f = fixture();
        let mut h = animated_harness(&f);
        let pane = &mut h.state_mut().model_panes[0];
        pane.choose_animation(Some(0));
        assert!(!pane.open.as_ref().unwrap().player.animations.is_empty());
        pane.choose_animation(None);
        let player = &pane.open.as_ref().unwrap().player;
        assert!(player.animations.is_empty());
        assert_eq!(player.chosen, None);
    }

    #[test]
    fn an_animation_goes_into_the_export_or_holds_it_still() {
        use crate::model::AnimationExport;
        let f = fixture();
        let mut h = animated_harness(&f);
        let folder = f.dir.path().join("out");
        let pane = &mut h.state_mut().model_panes[0];
        let wave = pane
            .open
            .as_ref()
            .unwrap()
            .player
            .choices
            .iter()
            .position(|c| c.name == "wave");
        pane.choose_animation(wave);
        {
            let open = pane.open.as_mut().unwrap();
            open.folder = folder.display().to_string();
            open.options.format = citrustool_model::export::Format::Gltf;
            open.options.textures = false;
            open.animation_export = AnimationExport::Chosen;
        }
        pane.export_model();
        let text = std::fs::read_to_string(folder.join("thing.gltf")).unwrap();
        assert!(text.contains("\"animations\""));
        pane.open.as_mut().unwrap().animation_export = AnimationExport::Held;
        pane.export_model();
        let text = std::fs::read_to_string(folder.join("thing.gltf")).unwrap();
        assert!(!text.contains("\"animations\""));
    }

    #[test]
    fn an_animated_picture_is_written_or_the_reason_given() {
        use crate::state::Status;
        let f = fixture();
        let mut h = animated_harness(&f);
        let target = f.dir.path().join("moving.png");
        let pane = &mut h.state_mut().model_panes[0];
        pane.save_animation(&target, (16, 12), false);
        assert!(matches!(
            pane.open.as_ref().unwrap().status,
            Some(Status::Error(_))
        ));
        assert!(!target.exists());
        let wave = pane
            .open
            .as_ref()
            .unwrap()
            .player
            .choices
            .iter()
            .position(|c| c.name == "wave");
        pane.choose_animation(wave);
        pane.save_animation(&target, (16, 12), false);
        assert!(matches!(
            pane.open.as_ref().unwrap().status,
            Some(Status::Info(_))
        ));
        assert!(
            std::fs::read(&target)
                .unwrap()
                .windows(4)
                .any(|w| w == b"acTL")
        );
    }

    #[test]
    fn a_files_lights_and_camera_can_be_chosen_and_let_go() {
        let f = fixture();
        let dir = f.dir.path().join("project/0000/romfs/Scene");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("lit.bcres"), citrustool_model::testing::cgfx_lit()).unwrap();
        let mut h = animated_harness(&f);
        let pane = &mut h.state_mut().model_panes[0];
        let own = pane.open.as_ref().unwrap().settings.clone();
        assert_eq!(pane.open.as_ref().unwrap().light_sets.len(), 1);
        pane.choose_lights(Some(0));
        let open = pane.open.as_ref().unwrap();
        assert!((open.settings.light_pitch - std::f32::consts::FRAC_PI_2).abs() < 1e-4);
        assert!(open.settings.hemisphere.is_some());
        assert_eq!(
            open.file_light.as_ref().unwrap().0,
            "0000/romfs/Scene/lit.bcres"
        );
        pane.choose_lights(None);
        let open = pane.open.as_ref().unwrap();
        assert_eq!(open.settings, own, "back to the viewer's own");
        pane.choose_camera(Some(0));
        let open = pane.open.as_ref().unwrap();
        assert_eq!(open.camera.target, [0.0, 1.0, 0.0]);
        assert!(matches!(
            open.settings.projection,
            citrustool_model::render::Projection::Perspective(_)
        ));
    }

    #[test]
    fn how_the_viewer_looks_is_remembered() {
        let f = fixture();
        let mut h = animated_harness(&f);
        {
            let state = h.state_mut();
            let open = state.model_panes[0].open.as_mut().unwrap();
            open.settings.shading = citrustool_model::render::Shading::Clay;
            open.settings.grid = false;
            open.target = Some(citrustool_model::export::Target::Maya);
        }
        h.run();
        let view = h.state().settings.model_view.clone().unwrap();
        assert_eq!(view.shading, citrustool_model::render::Shading::Clay.word());
        assert!(!view.grid);
        assert_eq!(view.target, "maya");
        let mut pane = crate::model::ModelPane::open(&f.dir.path().join("project")).unwrap();
        pane.view = Some(view);
        pane.choose(FILE, false);
        let open = pane.open.as_ref().unwrap();
        assert_eq!(
            open.settings.shading,
            citrustool_model::render::Shading::Clay
        );
        assert_eq!(open.target, Some(citrustool_model::export::Target::Maya));
    }

    fn with_lights(f: &Fixture) {
        let dir = f.dir.path().join("project/0000/romfs/Scene");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("lit.bcres"), citrustool_model::testing::cgfx_lit()).unwrap();
    }

    #[test]
    fn another_set_of_lights_starts_from_the_viewers_own() {
        use citrustool_model::light::Light;
        use citrustool_model::project::LightSet;
        let f = fixture();
        let mut h = animated_harness(&f);
        let pane = &mut h.state_mut().model_panes[0];
        let own = pane.open.as_ref().unwrap().settings.clone();
        {
            let open = pane.open.as_mut().unwrap();
            open.light_sets = vec![
                LightSet {
                    file: "sun".into(),
                    lights: vec![Light::Fragment {
                        direction: [0.0, -1.0, 0.0],
                        diffuse: [1.0, 0.0, 0.0],
                        specular: [0.0; 3],
                    }],
                },
                LightSet {
                    file: "fill".into(),
                    lights: vec![Light::Ambient([0.25; 3])],
                },
            ];
        }
        pane.choose_lights(Some(0));
        pane.choose_lights(Some(1));
        let s = &pane.open.as_ref().unwrap().settings;
        assert_eq!(s.light_color, own.light_color, "the sun's colour is gone");
        assert_eq!(s.light_pitch, own.light_pitch);
        assert!((s.ambient - 0.25).abs() < 1e-5);
    }

    #[test]
    fn reading_again_keeps_the_animation_by_name_or_lets_it_go() {
        let f = fixture();
        let mut h = animated_harness(&f);
        let pane = &mut h.state_mut().model_panes[0];
        let wave = pane
            .open
            .as_ref()
            .unwrap()
            .player
            .choices
            .iter()
            .position(|c| c.name == "wave");
        pane.choose_animation(wave);
        pane.open.as_mut().unwrap().player.frame = 4.0;
        pane.again(false);
        let player = &pane.open.as_ref().unwrap().player;
        assert_eq!(
            player.chosen.map(|c| player.choices[c].name.as_str()),
            Some("wave")
        );
        assert_eq!(player.frame, 4.0);
        assert!(!player.animations.is_empty());
        // the file changes on disk: nothing of the animation may stay
        std::fs::write(f.dir.path().join("project").join(FILE), cgfx_model()).unwrap();
        pane.again(false);
        let player = &pane.open.as_ref().unwrap().player;
        assert_eq!(player.chosen, None);
        assert!(player.animations.is_empty());
        assert_eq!(player.frames, 0.0);
    }

    #[test]
    fn a_files_camera_gives_the_view_back_when_let_go() {
        use citrustool_model::render::Projection;
        let f = fixture();
        with_lights(&f);
        let mut h = animated_harness(&f);
        let pane = &mut h.state_mut().model_panes[0];
        pane.open.as_mut().unwrap().settings.projection = Projection::Orthographic;
        pane.choose_camera(Some(0));
        assert!(matches!(
            pane.open.as_ref().unwrap().settings.projection,
            Projection::Perspective(_)
        ));
        pane.choose_camera(None);
        let open = pane.open.as_ref().unwrap();
        assert_eq!(open.settings.projection, Projection::Orthographic);
        assert_eq!(open.file_camera, None);
        pane.choose_camera(Some(0));
        pane.select(0);
        let open = pane.open.as_ref().unwrap();
        assert_eq!(open.file_camera, None, "the label says what is in use");
        assert_eq!(open.settings.projection, Projection::Orthographic);
        pane.choose_camera(Some(0));
        pane.again(false);
        assert_eq!(
            pane.open.as_ref().unwrap().file_camera,
            Some(0),
            "still found"
        );
    }

    #[test]
    fn a_slow_turntable_does_not_ask_for_a_flood_of_frames() {
        assert_eq!(crate::model::turn_frames(0.6), 315);
        assert_eq!(
            crate::model::turn_frames(0.002),
            crate::model::MAX_TURN_FRAMES
        );
        assert_eq!(crate::model::turn_frames(-3.0), 63);
    }

    #[test]
    fn a_second_animated_picture_waits_for_the_first() {
        let f = fixture();
        let mut h = animated_harness(&f);
        let target = f.dir.path().join("second.png");
        let pane = &mut h.state_mut().model_panes[0];
        pane.choose_animation(Some(0));
        pane.set_saving_for_test();
        pane.save_animation(&target, (16, 12), false);
        assert!(!target.exists());
    }

    #[test]
    fn the_viewer_remembered_is_the_one_in_view() {
        let f = fixture();
        let mut h = animated_harness(&f);
        let other = f.dir.path().join("elsewhere");
        let path = other.join(FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, cgfx_model()).unwrap();
        std::fs::copy(
            f.dir.path().join("project/citrus.toml"),
            other.join("citrus.toml"),
        )
        .unwrap();
        let mut pane = crate::model::ModelPane::open(&other).unwrap();
        pane.choose(FILE, false);
        let state = h.state_mut();
        state.model_panes.push(pane);
        state.model_panes[0].open.as_mut().unwrap().settings.grid = false;
        state.remember_model_view();
        assert!(!state.settings.model_view.as_ref().unwrap().grid);
    }

    #[test]
    fn a_change_shows_saves_and_restores() {
        use citrustool_model::patch::{ColorEdit, ColorSlot};
        let f = fixture();
        let mut h = animated_harness(&f);
        let path = f.dir.path().join("project").join(FILE);
        let before = std::fs::read(&path).unwrap();
        let pane = &mut h.state_mut().model_panes[0];
        pane.change(|e| {
            e.colors.push(ColorEdit {
                material: "skin_material".into(),
                slot: ColorSlot::Diffuse,
                rgba: [1.0, 0.0, 0.0, 1.0],
            })
        });
        let open = pane.open.as_ref().unwrap();
        assert_eq!(open.models[0].materials[0].diffuse[0], 1.0, "shown at once");
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before,
            "not yet in the project"
        );
        pane.discard_edits(false);
        let open = pane.open.as_ref().unwrap();
        assert_ne!(open.models[0].materials[0].diffuse[1], 0.0, "let go");
        pane.change(|e| e.shown.push(("arm".into(), false)));
        pane.save_edits(false);
        let open = pane.open.as_ref().unwrap();
        assert!(open.edits.is_empty());
        assert!(!open.models[0].meshes[0].visible, "read back from the file");
        assert_ne!(std::fs::read(&path).unwrap(), before);
        pane.restore_original(false);
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn the_edit_tab_shows_and_a_new_change_replaces_the_old() {
        use crate::model::Tab;
        let f = fixture();
        let mut h = animated_harness(&f);
        h.state_mut().model_panes[0].expert = true;
        h.state_mut().model_panes[0].open.as_mut().unwrap().tab = Tab::Edit;
        h.run();
        assert!(h.query_by_label("Save to project").is_some());
        h.get_by_label("arm").click();
        h.run();
        let open = h.state().model_panes[0].open.as_ref().unwrap();
        assert_eq!(open.edits.shown, [("arm".to_string(), false)]);
        h.get_by_label("arm").click();
        h.run();
        let open = h.state().model_panes[0].open.as_ref().unwrap();
        assert_eq!(open.edits.shown, [("arm".to_string(), true)]);
    }

    #[test]
    fn an_import_shows_first_and_saves_when_asked() {
        use citrustool_model::export::{Format, Options, files};
        let f = fixture();
        let mut h = animated_harness(&f);
        let path = f.dir.path().join("project").join(FILE);
        let before = std::fs::read(&path).unwrap();
        let glb = f.dir.path().join("back.glb");
        let pane = &mut h.state_mut().model_panes[0];
        let model = pane.open.as_ref().unwrap().models[0].clone();
        let options = Options {
            format: Format::Glb,
            textures: false,
            scale: 2.0,
            ..Options::default()
        };
        let textures = pane.open.as_ref().unwrap().textures.clone();
        let (out, _) = files(&model, &textures, &options, &[]).unwrap();
        std::fs::write(&glb, &out[0].bytes).unwrap();
        pane.start_import(&glb);
        let open = pane.open.as_ref().unwrap();
        let pending = open.pending.as_ref().unwrap();
        assert!(pending.summary.contains("arm"), "{}", pending.summary);
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before,
            "not yet in the project"
        );
        pane.drop_import(false);
        assert!(pane.open.as_ref().unwrap().pending.is_none());
        pane.start_import(&glb);
        pane.save_import(false);
        assert!(pane.open.as_ref().unwrap().pending.is_none());
        assert!(pane.models.is_changed(FILE));
        pane.restore_original(false);
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn an_import_with_refused_meshes_waits_for_a_yes() {
        let f = fixture();
        let mut h = animated_harness(&f);
        let path = f.dir.path().join("project").join(FILE);
        let before = std::fs::read(&path).unwrap();
        let pane = &mut h.state_mut().model_panes[0];
        let model = pane.open.as_ref().unwrap().models[0].clone();
        let options = citrustool_model::export::Options {
            format: citrustool_model::export::Format::Gltf,
            textures: false,
            ..citrustool_model::export::Options::default()
        };
        let textures = pane.open.as_ref().unwrap().textures.clone();
        let (out, _) = citrustool_model::export::files(&model, &textures, &options, &[]).unwrap();
        let dir = f.dir.path().join("gltf");
        std::fs::create_dir_all(&dir).unwrap();
        let text = String::from_utf8(out[0].bytes.clone())
            .unwrap()
            .replace("\"arm\"", "\"ghost\"");
        std::fs::write(dir.join("t.gltf"), text).unwrap();
        std::fs::write(dir.join(&out[1].path), &out[1].bytes).unwrap();
        pane.start_import(&dir.join("t.gltf"));
        let open = pane.open.as_ref().unwrap();
        assert!(!open.pending.as_ref().unwrap().report.refused.is_empty());
        pane.save_import(false);
        assert_eq!(std::fs::read(&path).unwrap(), before, "no yes yet");
        pane.open
            .as_mut()
            .unwrap()
            .pending
            .as_mut()
            .unwrap()
            .without_refused = true;
        pane.save_import(false);
        assert!(
            pane.open.as_ref().unwrap().pending.is_none(),
            "it went through"
        );
    }

    #[test]
    fn going_to_another_model_and_back_lets_go_of_what_was_not_saved() {
        let f = fixture();
        let mut h = animated_harness(&f);
        let pane = &mut h.state_mut().model_panes[0];
        let was = pane.open.as_ref().unwrap().models[0].clone();
        pane.change(|e| e.shown.push(("arm".into(), false)));
        assert!(!pane.open.as_ref().unwrap().models[0].meshes[0].visible);
        pane.select(0);
        let open = pane.open.as_ref().unwrap();
        assert!(open.edits.is_empty());
        assert_eq!(open.models[0], was, "what shows is what is in the file");
    }

    #[test]
    fn an_import_over_a_file_that_changed_meanwhile_is_not_saved() {
        use citrustool_model::export::{Format, Options, files};
        let f = fixture();
        let mut h = animated_harness(&f);
        let path = f.dir.path().join("project").join(FILE);
        let glb = f.dir.path().join("back.glb");
        let pane = &mut h.state_mut().model_panes[0];
        let model = pane.open.as_ref().unwrap().models[0].clone();
        let textures = pane.open.as_ref().unwrap().textures.clone();
        let options = Options {
            format: Format::Glb,
            textures: false,
            ..Options::default()
        };
        let (out, _) = files(&model, &textures, &options, &[]).unwrap();
        std::fs::write(&glb, &out[0].bytes).unwrap();
        pane.start_import(&glb);
        // a texture tool saves in between
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[0x30] ^= 1;
        std::fs::write(&path, &bytes).unwrap();
        pane.save_import(false);
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "not overwritten");
        let open = pane.open.as_ref().unwrap();
        assert!(matches!(open.status, Some(crate::state::Status::Error(_))));
    }

    #[test]
    fn unsaved_changes_are_not_dropped_by_an_import() {
        let f = fixture();
        let mut h = animated_harness(&f);
        let pane = &mut h.state_mut().model_panes[0];
        pane.change(|e| e.shown.push(("arm".into(), false)));
        pane.start_import(&f.dir.path().join("anything.glb"));
        let open = pane.open.as_ref().unwrap();
        assert!(!open.edits.is_empty());
        assert!(matches!(open.status, Some(crate::state::Status::Error(_))));
    }

    #[test]
    fn the_import_options_reach_the_import() {
        use citrustool_model::export::{Format, Options, files};
        let f = fixture();
        let mut h = animated_harness(&f);
        let glb = f.dir.path().join("big.glb");
        let pane = &mut h.state_mut().model_panes[0];
        let model = pane.open.as_ref().unwrap().models[0].clone();
        let textures = pane.open.as_ref().unwrap().textures.clone();
        let options = Options {
            format: Format::Glb,
            textures: false,
            ..Options::default()
        };
        let (out, _) = files(&model, &textures, &options, &[]).unwrap();
        std::fs::write(&glb, &out[0].bytes).unwrap();
        let open = pane.open.as_mut().unwrap();
        open.import_options.scale = Some(2.0);
        let before = open.models[0].meshes[0].positions[1];
        pane.start_import(&glb);
        let after = pane.open.as_ref().unwrap().models[0].meshes[0].positions[1];
        assert!((after[0] - before[0] / 2.0).abs() < 1e-3);
    }

    #[test]
    fn frames_go_into_a_folder_one_png_each() {
        let f = fixture();
        let mut h = animated_harness(&f);
        let folder = f.dir.path().join("frames");
        let pane = &mut h.state_mut().model_panes[0];
        let shine = pane
            .open
            .as_ref()
            .unwrap()
            .player
            .choices
            .iter()
            .position(|c| c.name == "shine");
        pane.choose_animation(shine);
        pane.save_frames(&folder, (16, 12), false);
        assert!(folder.join("frame_0003.png").exists());
        assert!(matches!(
            pane.open.as_ref().unwrap().status,
            Some(crate::state::Status::Info(_))
        ));
    }

    #[test]
    fn a_packed_model_says_model_in_the_tree_not_compressed() {
        let f = fixture();
        let path = f.dir.path().join("project/0000/romfs/Model/packed_LZ.bin");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, citrustool_texture::lz11::compress(&cgfx_model())).unwrap();
        let mut h = harness(state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        assert!(h.query_by_label("packed_LZ.bin").is_some());
        assert!(h.query_by_label("Compressed").is_none());
    }

    #[test]
    fn a_shader_file_shows_as_text_and_saves() {
        let f = super::super::tests::fixture();
        let path = "0000/romfs/shader/a.shbin";
        let file = f.dir.path().join("project").join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let mut bytes = b"DVLB".to_vec();
        for v in [1u32, 0] {
            bytes.extend(v.to_le_bytes());
        }
        bytes.extend(b"DVLP");
        for v in [0u32, 0x18, 1, 0x1C, 0, 0x22 << 26] {
            bytes.extend(v.to_le_bytes());
        }
        std::fs::write(&file, &bytes).unwrap();
        let mut h = super::super::tests::harness(super::super::tests::state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("a.shbin").click();
        h.run();
        h.get_by_label("Shader 1 of 1");
        assert!(
            h.state()
                .shader
                .as_ref()
                .unwrap()
                .text
                .contains("0000: end")
        );
        h.state_mut().shader.as_mut().unwrap().text = "code:\n0000: frob\ndesc:\n".into();
        h.run();
        h.get_by_label("Save to project").click();
        h.run();
        assert_eq!(
            std::fs::read(&file).unwrap(),
            bytes,
            "what does not assemble"
        );
        assert!(matches!(
            h.state().shader.as_ref().unwrap().status,
            Some(crate::state::Status::Error(_))
        ));
        h.state_mut().shader.as_mut().unwrap().text = "code:\n0000: nop\ndesc:\n".into();
        h.run();
        h.get_by_label("Save to project").click();
        h.run();
        assert_ne!(std::fs::read(&file).unwrap(), bytes);
        h.get_by_label("Restore original").click();
        h.run();
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
    }

    #[test]
    fn a_particle_file_shows_its_images_and_its_emitters() {
        let f = super::super::tests::fixture();
        let path = "0000/romfs/Particle/a.ptcl";
        let file = f.dir.path().join("project").join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, citrustool_texture::testing::ptcl_bytes()).unwrap();
        let mut h = super::super::tests::harness(super::super::tests::state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("a.ptcl").click();
        h.run();
        h.get_by_label("2 textures, Particle images");
        h.get_by_label("Emitters").click();
        h.run();
        h.get_by_label("3 emitters");
        h.get_by_label("Image 8×8 LA8");
        assert_eq!(h.state().emitters.as_ref().unwrap().list.len(), 3);
    }

    #[test]
    fn a_shader_saved_keeps_what_another_tool_changed_since() {
        let f = super::super::tests::fixture();
        let path = "0000/romfs/shader/a.shbin";
        let file = f.dir.path().join("project").join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let mut bytes = b"DVLB".to_vec();
        for v in [1u32, 0] {
            bytes.extend(v.to_le_bytes());
        }
        bytes.extend(b"DVLP");
        for v in [0u32, 0x18, 1, 0x1C, 0, 0x22 << 26] {
            bytes.extend(v.to_le_bytes());
        }
        bytes.extend([0; 8]);
        std::fs::write(&file, &bytes).unwrap();
        let models =
            citrustool_model::project::ModelProject::open(&f.dir.path().join("project")).unwrap();
        let mut open = crate::model::OpenShader::open(&models, path, 0).unwrap();
        // something else in the file changes after it was opened
        let mut other = bytes.clone();
        let last = other.len() - 1;
        other[last] = 9;
        std::fs::write(&file, &other).unwrap();
        open.text = open.text.replace("end", "nop");
        open.save(&models);
        let now = std::fs::read(&file).unwrap();
        assert_eq!(now[last], 9, "kept");
        assert_ne!(now, other);
    }

    #[test]
    fn a_shader_left_keeps_its_text_and_closing_says_so() {
        let f = super::super::tests::fixture();
        let path = "0000/romfs/shader/a.shbin";
        let file = f.dir.path().join("project").join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file.with_file_name("b.txt"), b"x").unwrap();
        let mut bytes = b"DVLB".to_vec();
        for v in [1u32, 0] {
            bytes.extend(v.to_le_bytes());
        }
        bytes.extend(b"DVLP");
        for v in [0u32, 0x18, 1, 0x1C, 0, 0x22 << 26] {
            bytes.extend(v.to_le_bytes());
        }
        std::fs::write(&file, &bytes).unwrap();
        std::fs::write(file.with_file_name("c.shbin"), &bytes).unwrap();
        let mut h = super::super::tests::harness(super::super::tests::state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("a.shbin").click();
        h.run();
        h.state_mut().shader.as_mut().unwrap().text = "code:\n0000: nop\ndesc:\n".into();
        h.run();
        h.get_by_label("c.shbin").click();
        h.run();
        assert_eq!(
            h.state().shader.as_ref().unwrap().path,
            "0000/romfs/shader/c.shbin"
        );
        assert_eq!(h.state().unsaved_shader().as_deref(), Some(path));
        assert!(matches!(
            crate::close_step(h.state_mut(), true),
            crate::CloseStep::Hold
        ));
        h.get_by_label("a.shbin").click();
        h.run();
        assert!(h.state().shader.as_ref().unwrap().text.contains("nop"));
    }

    #[test]
    fn shaders_and_emitters_of_another_project_are_not_taken_for_this_ones() {
        let f = super::super::tests::fixture();
        let path = "0000/romfs/shader/a.shbin";
        let file = f.dir.path().join("project").join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let mut bytes = b"DVLB".to_vec();
        for v in [1u32, 0] {
            bytes.extend(v.to_le_bytes());
        }
        bytes.extend(b"DVLP");
        for v in [0u32, 0x18, 1, 0x1C, 0, 0x22 << 26] {
            bytes.extend(v.to_le_bytes());
        }
        std::fs::write(&file, &bytes).unwrap();
        let mut h = super::super::tests::harness(super::super::tests::state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("a.shbin").click();
        h.run();
        // the state of a same-named file from elsewhere
        {
            let open = h.state_mut().shader.as_mut().unwrap();
            open.project = "/somewhere/else".into();
            open.saved_text = "from elsewhere".into();
            open.text = "from elsewhere".into();
        }
        h.run();
        assert!(h.state().shader.as_ref().unwrap().text.contains("end"));
    }

    #[test]
    fn a_file_of_no_model_shows_what_it_holds_for_models() {
        let f = super::super::tests::fixture();
        let file = f.dir.path().join("project/0000/romfs/shaders/a.bcsdr");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let mut bare = b"CGFX\xff\xfe\x14\x00".to_vec();
        bare.extend(0x0500_0000u32.to_le_bytes());
        bare.extend(0u32.to_le_bytes());
        bare.extend(1u32.to_le_bytes());
        bare.extend(b"DATA");
        bare.extend(0x88u32.to_le_bytes());
        bare.resize(0x14 + 0x88, 0);
        let len = bare.len() as u32;
        bare[0xC..0x10].copy_from_slice(&len.to_le_bytes());
        std::fs::write(&file, &bare).unwrap();
        let mut h = super::super::tests::harness(super::super::tests::state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("a.bcsdr").click();
        h.run();
        h.get_by_label("nothing read");
    }
}
