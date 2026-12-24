//! The screens of CitrusTool-Model: the Models card and the simple view of a model file in the
//! Files view (the model turning under the mouse, its animations, a quick export), and the parts
//! the expert view shares with it: the view, the player and the switches. The expert view is in
//! `model_expert`.

use eframe::egui::{self, Color32, FontFamily, RichText, Sense, TextureOptions, Ui};

use super::editor::{action_head, card as card_frame, field_row, main_action, output_row};
use crate::icons::Icon;
use crate::model::{LISTED, ListLine, ModelPane, OpenModel, WALK_REST};
use crate::scheme::Roles;
use crate::state::{GuiState, Status};
use crate::theme::MEDIUM;
use crate::widgets;
use citrustool::front::model::facts;
use citrustool::front::text::count;
use citrustool_model::export::Target;
use citrustool_model::render::Camera;
use citrustool_model::scene::Model;

/// The hover text of Restore original, in the simple and the expert view.
pub(super) const RESTORE_HOVER: &str = "Put this file back as the game has it";

/// While the model has edits not saved: one line saying where they are kept or dropped, so
/// another model or file chosen does not lose them unseen. True when it showed.
pub(super) fn unsaved_line(ui: &mut Ui, roles: &Roles, open: &OpenModel) -> bool {
    if open.edits.is_empty() {
        return false;
    }
    ui.add(egui::Label::new(RichText::new(UNSAVED).color(roles.warning)).wrap());
    true
}

/// What of the model is not read or not checked, as one quiet line.
pub(super) fn notes_line(ui: &mut Ui, roles: &Roles, model: &Model) {
    if let Some(line) = citrustool::front::model::notes_line(model) {
        ui.add(egui::Label::new(RichText::new(line).color(roles.on_surface_variant)).truncate());
    }
}

/// The line [`unsaved_line`] shows.
pub(super) const UNSAVED: &str =
    "Unsaved changes, Save to project or Discard in Scene or Materials";

/// The Models card.
pub(super) fn card(ui: &mut Ui, roles: &Roles, state: &mut GuiState) {
    let idle = state.running().is_none();
    let browse_dir = state.listing.dir.clone();
    let project = state.text_project();
    let files = state
        .files
        .as_ref()
        .filter(|f| Some(&f.project) == project.as_ref())
        .map(|f| f.own_files.2);
    let mut run = false;
    let card = &mut state.model_card;
    card_frame(ui, roles, |ui| {
        let mut purpose = "Export the project's 3D models with their textures for a model editor, each in its own folder.".to_string();
        if let Some(n) = files {
            purpose.push_str(&format!(" {}.", count(n, "file holds", "files hold")));
            purpose.push_str(" models");
        }
        action_head(ui, roles, "Models", &purpose);
        super::card_fields(ui, "model-fields", |ui| {
            let (_, entered) = output_row(ui, &mut card.output, &browse_dir, false);
            run |= entered;
            let label = ui.label("Only under");
            ui.add(super::tall_text_input(
                egui::TextEdit::singleline(&mut card.only)
                    .hint_text("Npc/ - empty for all")
                    .desired_width(f32::INFINITY),
            ))
            .labelled_by(label.id);
            ui.end_row();
            let label = ui.label("For");
            target_select(ui, "model-card-target", &mut card.target)
                .1
                .labelled_by(label.id);
            ui.end_row();
        });
        ui.add_space(10.0);
        run |= main_action(
            ui,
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
            ui.add(egui::Label::new(RichText::new(line).color(roles.success)).wrap());
        }
    });
    if run {
        state.run_model_card();
    }
}

/// The target program of an export, and its label before it; whether it changed.
pub(super) fn target_box(ui: &mut Ui, id: &str, target: &mut Target) -> bool {
    field_row(ui, |ui| {
        let label = ui.label("For");
        let (changed, response) = target_select(ui, id, target);
        response.labelled_by(label.id);
        changed
    })
}

fn target_select(ui: &mut Ui, id: &str, target: &mut Target) -> (bool, egui::Response) {
    let t = crate::look::of(ui);
    let mut changed = false;
    let response = widgets::select(ui, &t, id, target.word(), 180.0, |ui| {
        for t in Target::ALL {
            changed |= ui.selectable_value(target, t, t.word()).changed();
        }
    });
    (changed, response)
}

pub(super) fn status_line(ui: &mut Ui, roles: &Roles, status: &Option<Status>) {
    if let Some(result) = status {
        let (line, tone) = match result {
            Status::Info(line) => (line, roles.success),
            Status::Error(line) => (line, roles.warning),
        };
        ui.add(egui::Label::new(RichText::new(line).color(tone)).wrap());
    }
}

/// The model turning under the mouse: a left drag turns it, a middle drag or Shift moves it, the
/// wheel zooms, a double-click or F fits it back into view.
pub(super) fn view(ui: &mut Ui, pane: &mut ModelPane, threads: bool, height: f32) -> egui::Rect {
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
    let dark = crate::look::picture_tokens(ui);
    pane.ask_picture(size, dark.roles.surface, moving, threads, wake);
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
    // the ground of pictures in both themes
    painter.rect_filled(rect, dark.radius.card, dark.roles.surface);
    if let Some(handle) = &open.picture {
        egui::Image::new((handle.id(), rect.size()))
            .corner_radius(dark.radius.card)
            .paint_at(ui, rect);
    }
    if response.has_focus() {
        widgets::inner_focus_ring(ui, &dark, rect, dark.radius.card);
    }
    response.on_hover_text(
        "Drag to turn, Shift or middle drag to move, wheel to zoom, double-click or F to fit",
    );
    rect
}

/// What plays on the model: the list, then how it runs. A model nothing fits shows nothing.
pub(super) fn transport(ui: &mut Ui, roles: &Roles, pane: &mut ModelPane) {
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    if open.player.choices.is_empty() {
        return;
    }
    let mut chosen = None;
    let path = open.path.clone();
    let player = &mut open.player;
    let t = crate::look::of(ui);
    field_row(ui, |ui| {
        let label = ui.label("Animation");
        let shown = player
            .chosen
            .and_then(|c| player.choices.get(c))
            .map_or("Bind pose", |c| c.name.as_str())
            .to_string();
        let width = 220.0f32.min(ui.available_width() - 190.0).max(80.0);
        widgets::select(ui, &t, "model-animation", &shown, width, |ui| {
            ui.add(super::text_input(
                egui::TextEdit::singleline(&mut player.filter)
                    .hint_text("Filter")
                    .desired_width(f32::INFINITY),
            ));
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
        .labelled_by(label.id);
        ui.label(
            RichText::new(count(player.choices.len(), "fits", "fit"))
                .small()
                .color(roles.on_surface_variant),
        );
        if player.chosen.is_some() {
            speed_select(ui, player);
        }
    });
    if player.chosen.is_some() {
        play_controls(ui, player, false);
    }
    if let Some(choice) = chosen {
        pane.choose_animation(choice);
    }
}

/// The speed an animation plays at, in a row.
fn speed_select(ui: &mut Ui, player: &mut crate::model::Player) {
    let size = egui::vec2(106.0, crate::look::SIZE.button);
    // a sized child, so a row that wraps may
    ui.allocate_ui(size, |ui| {
        combo(
            ui,
            "Speed",
            &mut player.speed,
            &[(0.25, "0.25x"), (0.5, "0.5x"), (1.0, "1x"), (2.0, "2x")],
        );
    });
}

/// Play or pause, a frame back or on, the frame slider, the speed (with `speed`) and Loop.
pub(super) fn play_controls(ui: &mut Ui, player: &mut crate::model::Player, speed: bool) {
    let t = crate::look::of(ui);
    ui.horizontal_wrapped(|ui| {
        // one row high and centred, whatever of it is a chip or a button
        ui.spacing_mut().interact_size.y = t.size.button;
        ui.spacing_mut().item_spacing.x = 4.0;
        let (icon, word) = if player.running {
            (Icon::Pause, "Pause")
        } else {
            (Icon::PlayArrow, "Play")
        };
        let play = widgets::icon_button(&t, icon, word)
            .on_container(t.roles.secondary_container, t.roles.on_secondary_container);
        if ui.add(play).on_hover_text(word).clicked() {
            toggle_play(player);
        }
        let whole = player.frame.floor();
        if ui
            .add(widgets::icon_button(&t, Icon::ChevronLeft, "<"))
            .on_hover_text("One frame back")
            .clicked()
        {
            player.running = false;
            player.frame = (whole - 1.0).max(0.0);
        }
        if ui
            .add(widgets::icon_button(&t, Icon::ChevronRight, ">"))
            .on_hover_text("One frame on")
            .clicked()
        {
            player.running = false;
            player.frame = (whole + 1.0).min(player.frames);
        }
        let frames = player.frames;
        if slider_of(ui, "Frame", &mut player.frame, 0.0..=frames, |s| {
            s.width(FRAMES)
        }) {
            player.running = false;
        }
        if speed {
            speed_select(ui, player);
        }
        if ui
            .add(widgets::filter_chip(&t, "Loop", player.looping))
            .clicked()
        {
            player.looping = !player.looping;
        }
    });
}

/// A slider with its name before it and its number after it, in a row that may wrap; whether it
/// moved.
pub(super) fn slider(
    ui: &mut Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
) -> bool {
    slider_of(ui, label, value, range, |s| s)
}

/// [`slider`] with the options `with` gives it.
pub(super) fn slider_of(
    ui: &mut Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    with: impl for<'t> FnOnce(widgets::Slider<'t>) -> widgets::Slider<'t>,
) -> bool {
    let t = crate::look::of(ui);
    let name = widgets::one_line(
        ui.painter(),
        label,
        egui::TextStyle::Body.resolve(ui.style()),
        f32::INFINITY,
    );
    let slider = with(widgets::Slider::new(&t, range, label).width(RAIL).dense());
    let size = egui::vec2(
        name.size().x + slider.track() + NUMBER + 2.0 * ui.spacing().item_spacing.x,
        ui.spacing().interact_size.y.max(t.size.chip),
    );
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    ui.allocate_ui_with_layout(size, layout, |ui| {
        ui.set_min_height(size.y);
        let name = ui.label(label);
        slider
            .show_with_value(ui, value)
            .labelled_by(name.id)
            .changed()
    })
    .inner
}

/// The room of the number after a [`slider`].
const NUMBER: f32 = 52.0;

/// A [`slider`]'s track, and the one of the expert's frames.
const RAIL: f32 = 100.0;
const FRAMES: f32 = 72.0;

pub(super) fn bytes(pixels: &[[u8; 4]]) -> &[u8] {
    pixels.as_flattened()
}

pub(super) fn fit(open: &mut OpenModel) {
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
pub(super) fn support_pane(ui: &mut Ui, roles: &Roles, state: &mut GuiState, path: &str) -> bool {
    let Some(models) = state.model_pane().map(|m| m.models.clone()) else {
        return false;
    };
    let support = match models.support(path) {
        Ok(s) => s,
        Err(why) => {
            ui.label(
                RichText::new(format!("This file cannot be read: {why}")).color(roles.warning),
            );
            return true;
        }
    };
    if support.shaders > 0 {
        let tabs = [(false, "Contents"), (true, "Shader")];
        widgets::segmented(ui, &crate::look::of(ui), &tabs, &mut state.shader_tab);
        ui.add_space(4.0);
        if state.shader_tab {
            return shader_pane(ui, roles, state, path);
        }
    }
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(path.rsplit('/').next().unwrap_or(path))
                .family(FontFamily::Name(MEDIUM.into())),
        );
        ui.label(RichText::new(support.summary()).color(roles.on_surface_variant));
    });
    ui.label(
        RichText::new(
            "No model of its own: the models that use these show them in their views, and export \
             them with their animations.",
        )
        .color(roles.on_surface_variant),
    );
    egui::ScrollArea::vertical()
        .id_salt(("support", path))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let fill = crate::look::of(ui).roles.surface_container_lowest;
            for (title, names) in [
                ("Animations", &support.animations),
                ("Light tables", &support.light_tables),
                ("Lights", &support.lights),
                ("Cameras", &support.cameras),
                ("Fog", &support.fogs),
            ] {
                if names.is_empty() {
                    continue;
                }
                super::section_card(ui, fill, |ui| {
                    ui.label(RichText::new(title).family(FontFamily::Name(MEDIUM.into())));
                    for name in names {
                        ui.label(name);
                    }
                });
                ui.add_space(6.0);
            }
        });
    true
}

/// The room the shader needs; a smaller window scrolls it.
const SHADER: egui::Vec2 = egui::vec2(300.0, 320.0);
/// The room the emitters need.
const EMITTERS: egui::Vec2 = egui::vec2(300.0, 420.0);

/// The shader in the Files view: its text to read and change.
pub(super) fn shader_pane(ui: &mut Ui, roles: &Roles, state: &mut GuiState, path: &str) -> bool {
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
                ui.label(
                    RichText::new(format!("This shader cannot be read: {why}"))
                        .color(roles.warning),
                );
                return true;
            }
        }
    }
    let mut program_choice = None;
    let Some(open) = state.shader.as_mut() else {
        return true;
    };
    let t = crate::look::of(ui);
    let mut save = false;
    let mut restore = false;
    super::at_least(ui, "shader-pane", SHADER, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(path.rsplit('/').next().unwrap_or(path))
                    .family(FontFamily::Name(MEDIUM.into())),
            );
            ui.label(
                RichText::new(format!("Shader {} of {}", open.program + 1, open.programs))
                    .color(roles.on_surface_variant),
            );
        });
        if open.programs > 1 {
            let mut program = open.program;
            field_row(ui, |ui| {
                let label = ui.label("Which shader");
                let shown = format!("{}", program + 1);
                widgets::select(ui, &t, "shader-program", &shown, 80.0, |ui| {
                    for i in 0..open.programs {
                        ui.selectable_value(&mut program, i, format!("{}", i + 1));
                    }
                })
                .labelled_by(label.id);
            });
            if program != open.program {
                program_choice = Some(program);
            }
        }
        widgets::warning_card(
            ui,
            &t,
            "It keeps its length. A wrong value can crash the game: only a run shows.",
        );
        ui.add_space(4.0);
        // the buttons, and the line of what they did
        let height = (ui.available_height() - 104.0).max(80.0);
        super::section_card(ui, t.roles.surface_container_lowest, |ui| {
            egui::ScrollArea::vertical()
                .id_salt(("shader-text", path))
                .max_height(height)
                .show(ui, |ui| {
                    let name = ui.label("The program");
                    ui.add(super::text_input(
                        egui::TextEdit::multiline(&mut open.text)
                            .code_editor()
                            .desired_width(f32::INFINITY),
                    ))
                    .labelled_by(name.id);
                });
        });
        let unsaved = open.unsaved();
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    unsaved,
                    widgets::filled(&t, "Save to project").icon(Icon::Save),
                )
                .on_hover_text("Assemble it and write it into the file; its original is kept")
                .clicked()
            {
                save = true;
            }
            if ui
                .add(widgets::text(&t, "Restore original").icon(Icon::History))
                .clicked()
            {
                restore = true;
            }
        });
        if let Some(status) = &open.status {
            let (line, tone) = match status {
                Status::Info(line) => (line, roles.on_surface_variant),
                Status::Error(line) => (line, roles.warning),
            };
            ui.add(egui::Label::new(RichText::new(line).color(tone)).wrap());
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
pub(super) fn emitters_pane(ui: &mut Ui, roles: &Roles, state: &mut GuiState, path: &str) -> bool {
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
                    RichText::new(format!("These emitters cannot be read: {why}"))
                        .color(roles.warning),
                );
                return true;
            }
        }
    }
    let Some(open) = state.emitters.as_mut() else {
        return true;
    };
    let t = crate::look::of(ui);
    super::at_least(ui, "emitters-pane", EMITTERS, |ui| {
        emitters_of(ui, roles, &t, open, &textures, path);
    });
    true
}

/// The list of emitters, and the chosen one's image and words.
fn emitters_of(
    ui: &mut Ui,
    roles: &Roles,
    t: &crate::look::Tokens,
    open: &mut crate::model::OpenEmitters,
    textures: &citrustool_texture::project::TextureProject,
    path: &str,
) {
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
            ui.spacing_mut().item_spacing.y = 2.0;
            for (i, (e, _)) in open.list.iter().enumerate() {
                let text = format!("{}/{}", e.set, e.name);
                if widgets::dense_row(ui, t, &text, None, chosen == i).clicked() {
                    chosen = i;
                }
            }
        });
    open.chosen = chosen;
    let Some((e, words)) = open.list.get(open.chosen).cloned() else {
        return;
    };
    if let Some(im) = e.image {
        ui.label(format!(
            "Image {}×{} {}",
            im.width,
            im.height,
            im.format.name()
        ));
    }
    widgets::warning_card(
        ui,
        t,
        "What the words mean is not known. A wrong value can crash the game.",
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
                    let edit = super::number_input(
                        egui::DragValue::new(&mut bits).hexadecimal(8, false, false),
                    );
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
                            .color(roles.on_surface_variant),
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
            ui.label(RichText::new(line).color(roles.on_surface_variant));
        }
        Some(Status::Error(line)) => {
            ui.label(RichText::new(line).color(roles.warning));
        }
        None => {}
    }
}

/// The simple view beside a model file: its animations on the left, in this file's and other
/// files'; the model playing the chosen one, how it plays, Save as video and Save for Blender.
/// False when the project cannot be read.
pub(super) fn pane(ui: &mut Ui, roles: &Roles, state: &mut GuiState, path: &str) -> bool {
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
        ui.label(RichText::new(format!("This model cannot be read: {why}")).color(roles.warning));
        return true;
    }
    if pane.busy() || pane.open.as_ref().is_none_or(|o| o.path != path) {
        ui.label(RichText::new("Loading…").color(roles.on_surface_variant));
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(60));
        return true;
    }
    let textures = has_textures && pane.open.as_ref().is_some_and(|o| o.show_textures);
    // what is above the view scrolls along, or it would leave a small window no room
    let min = if textures { TEXTURES } else { MIN };
    super::at_least(ui, "model-pane", min, |ui| {
        let Some(pane) = state.model_pane() else {
            return;
        };
        if has_textures && let Some(open) = pane.open.as_mut() {
            let choices = [(false, "3D"), (true, "Textures")];
            widgets::segmented(ui, &crate::look::of(ui), &choices, &mut open.show_textures);
            ui.add_space(4.0);
            if open.show_textures {
                super::texture::pane(ui, roles, state, path);
                return;
            }
        }
        model_columns(ui, roles, pane, threads);
    });
    if !textures {
        state.remember_model_view();
    }
    true
}

/// The animations, and the model with how it plays and its saves.
fn model_columns(ui: &mut Ui, roles: &Roles, pane: &mut ModelPane, threads: bool) {
    let Some(model) = pane
        .open
        .as_ref()
        .and_then(|o| o.models.get(o.selected).cloned())
    else {
        return;
    };
    let scroll = simple_keys(ui, pane);
    let r = crate::look::of(ui).roles;
    let width = (ui.available_width() * 0.26).clamp(180.0, 260.0);
    let cards = [
        (r.surface_container_low, width),
        (r.surface_container_lowest, 0.0),
    ];
    super::columns(ui, ui.available_height(), cards, |ui, column| {
        if column == 1 {
            stage(ui, roles, pane, &model, threads);
            return;
        }
        model_box(ui, pane);
        if let Some(open) = pane.open.as_mut()
            && let Some(choice) = animation_list(ui, roles, open, scroll)
        {
            // the click plays its animation in this very frame
            pane.choose_animation(choice);
        }
    });
}

/// The simple view's keys while no control has the focus (a focused one takes its own): Space
/// plays and pauses, Left and Right step a frame, Up and Down walk the list's lines, Still
/// first. The list's mark moves at once; the animation is read once the walk rests
/// [`WALK_REST`]. True when the list moved, so its line is scrolled into view.
pub(super) fn simple_keys(ui: &mut Ui, pane: &mut ModelPane) -> bool {
    let now = ui.input(|i| i.time);
    // the walk rested: its line is read now, once, and not every line passed on the way
    let mut rested = None;
    if let Some(open) = pane.open.as_mut()
        && let Some((line, at)) = open.player.walk
    {
        let left = at + WALK_REST - now;
        if left <= 0.0 {
            open.player.walk = None;
            rested = Some(line);
        } else {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(left));
        }
    }
    if let Some(choice) = rested {
        pane.choose_animation(choice);
    }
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
                    ListLine::Heading(_) | ListLine::More(_) => None,
                })
                .collect();
            let marked = player.marked();
            let at = walk.iter().position(|&c| c == marked);
            let line = match at {
                Some(at) => (at as isize + by).clamp(0, walk.len() as isize - 1) as usize,
                // a choice not listed (filtered out, past the cap): Down starts at the first
                // animation, Up at the still pose
                None if by > 0 => 1.min(walk.len() - 1),
                None => 0,
            };
            next = walk.get(line).copied().filter(|&c| c != marked);
            if let Some(line) = next {
                // back on what plays there is nothing to read
                player.walk = (line != player.chosen).then_some((line, now));
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f64(WALK_REST));
            }
        }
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

/// The room the simple view needs; a smaller window scrolls it.
const MIN: egui::Vec2 = egui::vec2(660.0, 400.0);
/// The room its textures need.
const TEXTURES: egui::Vec2 = egui::vec2(300.0, 300.0);

/// The most animations before the list gets a filter.
const UNFILTERED: usize = 12;

/// The height of each line of the simple list, headings included.
const LINE: f32 = crate::look::SIZE.tree_row;

/// The list of animations, Still above its two groups, or why there is none; the line clicked
/// (`Some(None)` for Still). Only the lines in view are built.
pub(super) fn animation_list(
    ui: &mut Ui,
    roles: &Roles,
    open: &mut OpenModel,
    scroll: bool,
) -> Option<Option<usize>> {
    let path = open.path.clone();
    let player = &mut open.player;
    if player.choices.is_empty() {
        ui.add(
            egui::Label::new(
                RichText::new("No animation fits this model.").color(roles.on_surface_variant),
            )
            .wrap(),
        );
        return None;
    }
    ui.label(RichText::new("Animations").family(FontFamily::Name(MEDIUM.into())));
    if player.choices.len() > UNFILTERED {
        ui.add(super::tall_text_input(
            egui::TextEdit::singleline(&mut player.filter)
                .hint_text("Filter")
                .desired_width(f32::INFINITY),
        ));
    }
    let t = crate::look::of(ui);
    ui.spacing_mut().item_spacing.y = 2.0;
    let lines = player.lines(&path);
    let mut clicked = None;
    let step = LINE + ui.spacing().item_spacing.y;
    let mut area = egui::ScrollArea::vertical()
        .id_salt(("model-animations", &path))
        .auto_shrink([false, true]);
    if scroll {
        let chosen = player.marked();
        let at = lines.iter().position(|l| match l {
            ListLine::Still => chosen.is_none(),
            ListLine::Animation(i) => chosen == Some(*i),
            ListLine::Heading(_) | ListLine::More(_) => false,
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
                    row.label(RichText::new(title).small().color(roles.on_surface_variant));
                }
                ListLine::More(more) => {
                    row.label(
                        RichText::new(format!("{more} more, narrow with the filter"))
                            .small()
                            .color(roles.on_surface_variant),
                    );
                }
                ListLine::Still => {
                    let selected = player.marked().is_none();
                    let still = "Still (no animation)";
                    let r = widgets::dense_row(&mut row, &t, still, None, selected);
                    // a click chooses at once, also the line a walk rests on
                    let other = player.walk.is_some() || player.chosen.is_some();
                    if r.on_hover_text("The model without an animation").clicked() && other {
                        clicked = Some(None);
                    }
                }
                ListLine::Animation(i) => {
                    let c = &player.choices[i];
                    let seconds = c.frames / crate::model::FRAMES_PER_SECOND;
                    let length = format!("{seconds:.1} s");
                    let selected = player.marked() == Some(i);
                    let mut r = widgets::dense_row_with(
                        &mut row,
                        &t,
                        &c.name,
                        Some(&length),
                        None,
                        selected,
                    );
                    if c.file != path {
                        r = r.on_hover_text(format!("From {}", c.file));
                    }
                    if r.clicked() && (player.walk.is_some() || player.chosen != Some(i)) {
                        clicked = Some(Some(i));
                    }
                }
            }
        }
    });
    let view = (out.state.clamped_offset().y, out.inner_rect.height());
    player.list_view = view;
    if lines.len() == 1 {
        ui.label(RichText::new("Nothing matches the filter.").color(roles.on_surface_variant));
    }
    clicked
}

/// The right side of the simple view: the title line, the model, how it plays and the saves.
fn stage(ui: &mut Ui, roles: &Roles, pane: &mut ModelPane, model: &Model, threads: bool) {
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
        None => (
            model.name.clone(),
            super::model_expert::commas(facts(model)),
        ),
    };
    let changed = open.changed;
    let has_choices = !open.player.choices.is_empty();
    let t = crate::look::of(ui);
    ui.horizontal(|ui| {
        ui.add(
            egui::Label::new(RichText::new(title).font(t.type_scale.headline_small.font()))
                .truncate(),
        );
        ui.add(egui::Label::new(RichText::new(line).color(roles.on_surface_variant)).truncate());
    });
    notes_line(ui, roles, model);
    unsaved_line(ui, roles, open);
    // what is drawn under the view keeps the room it took last time, measured
    let room = egui::Id::unique("model-stage-below");
    let below = ui.data(|d| d.get_temp::<f32>(room)).unwrap_or(BELOW);
    let height = (ui.available_height() - below).max(VIEW);
    let rect = view(ui, pane, threads, height);
    let top = ui.cursor().top();
    let dark = crate::look::picture_tokens(ui);
    if let Some(open) = pane.open.as_mut() {
        hint(ui, &dark, rect, &open.still_settings());
        if info.is_some() {
            playback(ui, &dark, rect, &mut open.player);
        }
    }
    if info.is_none() && has_choices {
        ui.label(
            RichText::new("Choose an animation on the left to play it.")
                .color(roles.on_surface_variant),
        );
    }
    ui.add_space(4.0);
    let saving = pane.saving();
    let movable = info.is_some() && !saving;
    let (mut video, mut blender, mut restore) = (false, false, false);
    ui.horizontal_wrapped(|ui| {
        video = ui
            .add_enabled(
                movable,
                widgets::tonal(&t, "Save as video (PNG)").icon(Icon::Movie),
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
            .add(widgets::filled(&t, "Save for Blender (glTF)").icon(Icon::Download))
            .on_hover_text(blender_hover(animation, &folder))
            .clicked();
        if changed {
            restore = ui
                .add(widgets::text(&t, "Restore original").icon(Icon::History))
                .on_hover_text(RESTORE_HOVER)
                .clicked();
        }
    });
    if let Some(open) = pane.open.as_ref() {
        status_line(ui, roles, &open.status);
    }
    let used = ui.cursor().top() - top;
    if (used - below).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(room, used));
        ui.ctx().request_repaint();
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

/// The least the view is high, and what is kept under it before that was measured.
const VIEW: f32 = 180.0;
const BELOW: f32 = 56.0;

/// The play bar's height, its gap to the view's edges and its corners.
const BAR: f32 = 64.0;
const BAR_GAP: f32 = 12.0;
const BAR_CORNER: u8 = crate::look::RADIUS.play;

/// Whether `shape` is the play bar, which is dark in both themes.
#[cfg(test)]
pub(super) fn is_play_bar(shape: &egui::epaint::RectShape) -> bool {
    shape.rect.height() == BAR
        && shape.rect.width() > 2.0 * BAR
        && shape.corner_radius == egui::CornerRadius::same(BAR_CORNER)
}

/// The dark bar over the foot of the `view`: play or pause, the frames as a slider, "n / N", Loop
/// and Slow.
fn playback(
    ui: &mut Ui,
    dark: &crate::look::Tokens,
    view: egui::Rect,
    player: &mut crate::model::Player,
) {
    let foot = view.bottom() - BAR_GAP;
    let bar = egui::Rect::from_x_y_ranges(view.x_range().shrink(BAR_GAP), foot - BAR..=foot);
    // a drag beside the bar's controls is not the view's; it takes no focus
    ui.interact(
        bar,
        ui.scope_id().with("model-play-bar"),
        Sense::CLICK | Sense::DRAG,
    );
    ui.painter()
        .rect_filled(bar, BAR_CORNER, dark.roles.surface_container_high);
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("model-play-bar")
            .max_rect(bar.shrink(8.0))
            .layout(layout),
    );
    let ui = &mut child;
    ui.spacing_mut().item_spacing.x = 12.0;
    if widgets::play_button(ui, dark, player.running, 48.0)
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
    let longest = format!("{n} / {n}", n = player.frames.round() as usize);
    let slow = player.speed == crate::model::SLOW;
    let loop_chip = widgets::filter_chip(dark, "Loop", player.looping);
    let slow_chip = widgets::filter_chip(dark, "Slow", slow);
    let font = egui::FontId::monospace(dark.type_scale.body_medium.size);
    // what is beside the slider counts at its widest, so the slider stays still while the frames
    // run, the pointer drags or a chip turns on
    let count = widgets::one_line(ui.painter(), &longest, font.clone(), f32::INFINITY).size();
    let chips: f32 = ["Loop", "Slow"]
        .map(|word| widgets::filter_chip(dark, word, true).width(ui))
        .into_iter()
        .sum();
    // the handle's end stays inside the bar
    let room = ui.available_width() - chips - count.x - 4.0;
    let mut gap = 12.0;
    if room - 3.0 * gap < 60.0 {
        gap = 6.0;
        ui.spacing_mut().item_spacing.x = gap;
    }
    frame_bar(ui, dark, player, (room - 3.0 * gap).max(24.0));
    let right = egui::Layout::right_to_left(egui::Align::Center);
    ui.allocate_ui_with_layout(count, right, |ui| {
        ui.set_min_size(count);
        ui.label(
            RichText::new(counter)
                .font(font)
                .color(dark.roles.on_surface),
        );
    });
    if ui.add(loop_chip).clicked() {
        player.looping = !player.looping;
    }
    if ui
        .add(slow_chip)
        .on_hover_text("A quarter of the speed")
        .clicked()
    {
        player.speed = if slow { 1.0 } else { crate::model::SLOW };
    }
}

/// What Save for Blender writes, with the animation chosen if there is one.
fn blender_hover(animation: Option<&str>, folder: &str) -> String {
    match animation {
        Some(name) => {
            format!("Write the model with its textures and the animation {name} as GLB to {folder}")
        }
        None => format!("Write the model with its textures as GLB to {folder}"),
    }
}

/// The frame slider's steps: a tick at each tenth, both ends included.
const TICKS: usize = 10;

/// The frames as a slider, a dot at each tick; moving it goes there and pauses.
fn frame_bar(ui: &mut Ui, t: &crate::look::Tokens, player: &mut crate::model::Player, width: f32) {
    let frames = player.frames.max(1.0);
    let slider = widgets::Slider::new(t, 0.0..=frames, "Frame")
        .step(1.0)
        .width(width)
        .dense();
    let mut frame = player.frame;
    let response = slider.show(ui, &mut frame);
    if response.changed() {
        player.running = false;
        player.frame = frame;
    }
    let rect = response.rect;
    let at = rect.left() + rect.width() * (player.frame / frames).clamp(0.0, 1.0);
    for tick in 0..=TICKS {
        let x = rect.left() + 4.0 + (rect.width() - 8.0) * tick as f32 / TICKS as f32;
        // not on the handle and the gaps beside it
        if (x - at).abs() > 9.0 {
            let ink = if x < at {
                t.roles.on_primary
            } else {
                t.roles.on_secondary_container
            };
            ui.painter()
                .circle_filled(egui::pos2(x, rect.center().y), 2.0, ink);
        }
    }
}

/// The choice of model, when the file has several.
pub(super) fn model_box(ui: &mut Ui, pane: &mut ModelPane) {
    let Some(open) = pane.open.as_ref() else {
        return;
    };
    if open.models.len() < 2 {
        return;
    }
    let names: Vec<String> = open.models.iter().map(|m| m.name.clone()).collect();
    let mut selected = open.selected;
    let t = crate::look::of(ui);
    field_row(ui, |ui| {
        let label = ui.label("Model");
        let shown = names.get(selected).cloned().unwrap_or_default();
        let width = ui.available_width().min(220.0);
        widgets::select(ui, &t, "model-choice", &shown, width, |ui| {
            for (i, name) in names.iter().enumerate() {
                ui.selectable_value(&mut selected, i, name);
            }
        })
        .labelled_by(label.id);
    });
    if selected != open.selected {
        pane.select(selected);
    }
}
/// A heading in the settings.
pub(super) fn group(ui: &mut Ui, title: &str) {
    ui.add_space(8.0);
    ui.label(RichText::new(title).family(FontFamily::Name(MEDIUM.into())));
}

pub(super) fn combo<T: Copy + PartialEq>(
    ui: &mut Ui,
    label: &str,
    value: &mut T,
    choices: &[(T, &str)],
) {
    let shown = choices
        .iter()
        .find(|(c, _)| c == value)
        .map_or("", |(_, w)| w);
    let t = crate::look::of(ui);
    field_row(ui, |ui| {
        let name = ui.label(label);
        let width = ui.available_width().clamp(56.0, 180.0);
        widgets::select(ui, &t, label, shown, width, |ui| {
            for (c, w) in choices {
                ui.selectable_value(value, *c, *w);
            }
        })
        .labelled_by(name.id);
    });
}

/// The hint over the model picture.
pub(super) const HINT_TEXT: &str = "Drag to turn, scroll to zoom";

/// The side of the background probe `hint_plate` draws: wide enough for both checker shades.
const HINT_PROBE: usize = 48;

/// The hint at the top of the `view`, on a plate where the background drawn needs one.
fn hint(
    ui: &Ui,
    dark: &crate::look::Tokens,
    view: egui::Rect,
    settings: &citrustool_model::render::Settings,
) {
    let ink = dark.roles.on_surface_variant;
    let painter = ui.painter_at(view);
    let size = dark.size.icon_small;
    let galley = painter.layout_no_wrap(HINT_TEXT.into(), dark.type_scale.label_medium.font(), ink);
    let icon = view.left_top() + egui::vec2(16.0 + size / 2.0, 16.0 + size / 2.0);
    let text = icon + egui::vec2(size / 2.0 + 8.0, -galley.size().y / 2.0);
    if let Some(plate) = hint_plate(settings, dark) {
        let icon_rect = egui::Rect::from_center_size(icon, egui::Vec2::splat(size));
        let all = icon_rect.union(egui::Rect::from_min_size(text, galley.size()));
        painter.rect_filled(all.expand2(egui::vec2(8.0, 4.0)), dark.radius.chip, plate);
    }
    widgets::paint_icon(&painter, Icon::Rotation3d, false, icon, size, ink);
    painter.galley(text, galley, ink);
}

/// The plate under the hint, if the picture's background needs one: none where the hint reads on
/// every pixel of the background drawn (the Dark one among them), else an opaque plate
/// in that ground. What is transparent shows the ground.
fn hint_plate(
    settings: &citrustool_model::render::Settings,
    dark: &crate::look::Tokens,
) -> Option<Color32> {
    let ground = dark.roles.surface;
    let image = citrustool_model::render::background_image(settings, HINT_PROBE, HINT_PROBE);
    let reads = image.pixels.iter().all(|&[r, g, b, a]| {
        let under = if a == 0 {
            ground
        } else {
            Color32::from_rgb(r, g, b)
        };
        crate::look::contrast(dark.roles.on_surface_variant, under) >= 4.5
    });
    (!reads).then_some(ground)
}

#[cfg(test)]
pub(super) mod tests {
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::super::tests::{Fixture, fixture, harness, harness_sized, state_at};
    use citrustool_model::testing::{cgfx_animated, cgfx_model};

    #[test]
    fn the_hint_reads_on_every_background() {
        use citrustool_model::render::{Background, Settings, background_image};
        let backgrounds = [
            Background::Gradient,
            Background::Solid([1.0, 1.0, 1.0]),
            Background::Solid([0.5, 0.5, 0.5]),
            Background::Solid([0.12, 0.13, 0.16]),
            Background::Solid([0.0, 0.0, 0.0]),
            Background::Checker,
            Background::Transparent,
        ];
        for (_, seed) in crate::scheme::SEEDS {
            let dark = crate::look::tokens(seed, eframe::egui::Theme::Dark);
            let (ink, ground) = (dark.roles.on_surface_variant, dark.roles.surface);
            let default = Settings {
                background: Background::Solid(
                    [ground.r(), ground.g(), ground.b()].map(|v| f32::from(v) / 255.0),
                ),
                ..Settings::default()
            };
            assert_eq!(
                super::hint_plate(&default, &dark),
                None,
                "the default stays"
            );
            for background in backgrounds {
                for (exposure, gamma) in
                    [(1.0, 1.0), (3.0, 1.0), (0.5, 1.0), (1.0, 2.5), (1.0, 0.5)]
                {
                    let settings = Settings {
                        background,
                        exposure,
                        gamma,
                        ..Settings::default()
                    };
                    let image = background_image(&settings, super::HINT_PROBE, super::HINT_PROBE);
                    let reads = image.pixels.iter().all(|[r, g, b, a]| {
                        let under = match a {
                            0 => ground,
                            _ => eframe::egui::Color32::from_rgb(*r, *g, *b),
                        };
                        crate::look::contrast(ink, under) >= 4.5
                    });
                    let plate = super::hint_plate(&settings, &dark);
                    let what = (background, exposure, gamma);
                    assert_eq!(plate.is_none(), reads, "{what:?}");
                    if let Some(plate) = plate {
                        assert_eq!(plate.a(), 255);
                        let ratio = crate::look::contrast(ink, plate);
                        assert!(ratio >= 4.5, "hint on its plate is {ratio:.2}");
                    }
                }
            }
        }
    }

    pub(in crate::ui) const FILE: &str = "0000/romfs/Model/thing.bcres";

    pub(in crate::ui) fn with_model(f: &Fixture) {
        let path = f.dir.path().join("project").join(FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, cgfx_model()).unwrap();
    }

    pub(in crate::ui) fn files_harness(
        f: &Fixture,
    ) -> egui_kittest::Harness<'static, crate::state::GuiState> {
        with_model(f);
        let mut harness = harness(state_at(f, "project/"));
        harness.get_by_label("Files (F)").click();
        harness.run();
        harness
    }

    pub(in crate::ui) fn open_file(h: &mut egui_kittest::Harness<'static, crate::state::GuiState>) {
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
    fn the_simple_header_uses_commas() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_file(&mut harness);
        assert!(
            harness
                .query_all_by_label_contains("3 meshes, ")
                .next()
                .is_some()
        );
        assert!(harness.query_all_by_label_contains(" · ").next().is_none());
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

    pub(in crate::ui) fn animated_harness(
        f: &Fixture,
    ) -> egui_kittest::Harness<'static, crate::state::GuiState> {
        animated_stepping(f, 0.25)
    }

    /// The animated model open, with `step_dt` seconds per frame.
    pub(in crate::ui) fn animated_stepping(
        f: &Fixture,
        step_dt: f32,
    ) -> egui_kittest::Harness<'static, crate::state::GuiState> {
        let path = f.dir.path().join("project").join(FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, cgfx_animated()).unwrap();
        let mut h = super::super::tests::harness_stepping(state_at(f, "project/"), step_dt);
        h.get_by_label("Files (F)").click();
        h.run();
        open_file(&mut h);
        h
    }

    pub(in crate::ui) const OTHER: &str = "0000/romfs/Model/other.bcres";

    /// `thing.bcres` with its own animations, and `other.bcres` with the same ones, which fit it.
    pub(in crate::ui) fn two_files_harness(
        f: &Fixture,
    ) -> egui_kittest::Harness<'static, crate::state::GuiState> {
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

    /// Waits out the arrow walk's rest (a frame of a quarter second), so its line is read.
    pub(in crate::ui) fn rest(h: &mut egui_kittest::Harness<'static, crate::state::GuiState>) {
        h.run_steps(1);
        h.run();
    }

    /// Chooses `wave` by its line in the list.
    pub(in crate::ui) fn choose_wave(
        h: &mut egui_kittest::Harness<'static, crate::state::GuiState>,
    ) {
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
        rest(&mut h);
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
        rest(&mut h);
        assert_eq!(player(&h).chosen, Some(0));
        h.key_press(eframe::egui::Key::ArrowUp);
        rest(&mut h);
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
        rest(&mut h);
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
        rest(&mut h);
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
        let mark = crate::look::SIZE.icon_small + 8.0;
        assert!((width - off - mark).abs() < 0.5, "room for the mark");
    }

    #[test]
    fn the_frame_slider_has_a_dot_at_each_tick_but_under_the_handle() {
        let f = fixture();
        let mut h = animated_harness(&f);
        choose_wave(&mut h);
        let pane = &mut h.state_mut().model_panes[0];
        pane.open.as_mut().unwrap().player.frame = 5.0;
        h.run();
        let slider = h.get_by_role_and_label(Role::Slider, "Frame").rect();
        let dots: Vec<f32> = h
            .output()
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                eframe::egui::Shape::Circle(c) if c.radius == 2.0 => Some(c.center.x),
                _ => None,
            })
            .collect();
        assert_eq!(dots.len(), super::TICKS, "eleven but the middle one");
        assert!((dots[0] - slider.left()).abs() < 6.0);
        assert!((dots[dots.len() - 1] - slider.right()).abs() < 6.0);
        assert!(dots.iter().all(|x| (x - slider.center().x).abs() > 9.0));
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
    fn pictures_of_more_than_65536_frames_are_refused() {
        let f = fixture();
        let mut h = animated_harness(&f);
        choose_wave(&mut h);
        let folder = f.dir.path().join("frames");
        let video = f.dir.path().join("video.png");
        let pane = &mut h.state_mut().model_panes[0];
        pane.open.as_mut().unwrap().player.frames = 65537.0;
        pane.save_frames(&folder, (1, 1), false);
        assert!(!folder.exists(), "no frame is written");
        pane.save_video(&video, false);
        assert!(!video.exists());
        assert!(matches!(
            pane.open.as_ref().unwrap().status,
            Some(crate::state::Status::Error(_))
        ));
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

    type H = egui_kittest::Harness<'static, crate::state::GuiState>;
    use crate::scheme::Roles;
    use eframe::egui::{Theme, accesskit::Role, vec2};

    fn in_theme(h: &mut H, theme: Theme) {
        h.state_mut().theme = theme.into();
        h.ctx.set_theme(theme);
        h.run();
    }

    fn dark(h: &H) -> Roles {
        super::super::tests::roles_in(&h.ctx, Theme::Dark)
    }

    #[test]
    fn loop_and_slow_chips() {
        for theme in [Theme::Light, Theme::Dark] {
            let f = fixture();
            let mut h = animated_harness(&f);
            in_theme(&mut h, theme);
            choose_wave(&mut h);
            let view = h.get_by_label("Model view").rect();
            let ground = dark(&h).secondary_container;
            for label in ["Loop", "Slow"] {
                let before = on(&h, label);
                h.get_by_role_and_label(Role::Button, label).click();
                h.run();
                assert_eq!(on(&h, label), !before, "{theme:?} {label}");
                if before {
                    h.get_by_role_and_label(Role::Button, label).click();
                    h.run();
                }
                let chip = h.get_by_label(label).rect();
                assert_eq!(chip.height(), crate::look::SIZE.chip);
                assert!(view.contains_rect(chip), "on the bar over the view");
                let drawn = super::super::tests::painted_rects(&h.output().shapes);
                assert!(drawn.contains(&(chip, ground)), "{theme:?} {label}");
            }
        }
    }

    #[test]
    fn the_model_lies_on_the_dark_surface_in_both_themes() {
        use citrustool_model::render::Background;
        let f = fixture();
        let mut h = animated_harness(&f);
        // the picture's corner as it was drawn for the screen
        let corner = |h: &H| {
            let open = h.state().model_panes[0].open.as_ref().unwrap();
            let (_, settings, ..) = open.asked.as_ref().unwrap();
            let [r, g, b, _] = citrustool_model::render::background_image(settings, 8, 8).pixels[0];
            eframe::egui::Color32::from_rgb(r, g, b)
        };
        for theme in [Theme::Light, Theme::Dark] {
            in_theme(&mut h, theme);
            for seed in 0..crate::scheme::SEEDS.len() {
                h.state_mut().set_seed(seed);
                h.run();
                assert_eq!(corner(&h), dark(&h).surface, "{theme:?} {seed}");
            }
        }
        // an exposed picture keeps its ground
        let open = h.state_mut().model_panes[0].open.as_mut().unwrap();
        open.settings.exposure = 2.0;
        open.settings.gamma = 1.5;
        h.run();
        let (a, b) = (corner(&h), dark(&h).surface);
        assert!(a.r().abs_diff(b.r()) <= 1 && a.g().abs_diff(b.g()) <= 1);
        // a saved picture has the same ground; the renderer's default stays
        let open = h.state().model_panes[0].open.as_ref().unwrap();
        let still = open.still_settings();
        let shown = &open.asked.as_ref().unwrap().1;
        assert_eq!(still.background, shown.background);
        assert_eq!(
            citrustool_model::render::Settings::default().background,
            Background::Gradient
        );
    }

    #[test]
    fn the_play_bar_lies_over_the_view_and_takes_its_own_drags() {
        let f = fixture();
        let mut h = animated_harness(&f);
        choose_wave(&mut h);
        let view = h.get_by_label("Model view").rect();
        let play = h.get_by_role_and_label(Role::Button, "Play").rect();
        assert_eq!(play.size(), vec2(48.0, 48.0));
        assert!(view.contains_rect(play));
        let bar = h.get_by_role_and_label(Role::Slider, "Frame").rect();
        assert!(view.contains_rect(bar));
        // opaque, so it reads over any model
        let ground = dark(&h).surface_container_high;
        let drawn = super::super::tests::painted_rects(&h.output().shapes);
        assert!(
            drawn
                .iter()
                .any(|(r, c)| *c == ground && r.contains_rect(play) && r.contains_rect(bar))
        );
        let camera = |h: &H| h.state().model_panes[0].open.as_ref().unwrap().camera;
        let before = camera(&h);
        for (from, to) in [
            (bar.left_center(), bar.right_center()),
            // beside the slider, on the bar itself
            (
                play.right_top() + vec2(4.0, 2.0),
                play.right_top() + vec2(60.0, 2.0),
            ),
        ] {
            h.drag_at(from + vec2(1.0, 0.0));
            h.run_steps(2);
            h.hover_at(to);
            h.run_steps(2);
            h.drop_at(to);
            h.run();
        }
        assert_eq!(camera(&h), before);
        assert!(player(&h).frame > 5.0, "{}", player(&h).frame);
    }

    #[test]
    fn the_animations_are_dense_rows() {
        let f = fixture();
        let mut h = two_files_harness(&f);
        in_theme(&mut h, Theme::Light);
        choose_wave(&mut h);
        let row = h.get_all_by_label("wave 0.3 s").next().unwrap().rect();
        assert_eq!(row.height(), crate::look::SIZE.tree_row);
        let r = super::super::tests::roles_in(&h.ctx, Theme::Light);
        let drawn = super::super::tests::painted_rects(&h.output().shapes);
        assert!(drawn.contains(&(row, r.secondary_container)));
    }

    #[test]
    fn the_simple_view_is_reached_whole_in_a_small_window() {
        use super::super::layout::tests::reachable;
        let f = fixture();
        with_model(&f);
        let mut state = state_at(&f, "project/");
        state.sync_form();
        state.open_files(Some(FILE.into()));
        state.tick();
        let mut h = harness_sized(state, 0.25, vec2(640.0, 420.0));
        h.run_steps(6);
        for label in ["Save as video (PNG)", "Save for Blender (glTF)"] {
            assert!(
                reachable(&mut h, label),
                "{label} {:?}",
                h.get_by_label(label).rect()
            );
            let at = h.get_by_label(label).rect();
            assert!(at.right() <= 640.0, "{label} {at:?}");
        }
        h.get_by_label("Save for Blender (glTF)").focus();
        h.run();
        for size in [(1280.0, 800.0), (640.0, 420.0)] {
            h.set_size(size.into());
            h.run_steps(6);
            let button = h.get_by_label("Save for Blender (glTF)");
            assert!(button.accesskit_node().is_focused(), "{size:?}");
        }
    }

    #[test]
    fn the_models_card_stays_in_a_small_window() {
        let f = fixture();
        with_model(&f);
        let size = vec2(640.0, 420.0);
        let mut h = harness_sized(state_at(&f, "project/"), 0.25, size);
        h.state_mut()
            .choose_action(citrustool::front::actions::QuickAction::Models);
        h.run_steps(8);
        for label in ["Only under", "For"] {
            h.get_by_label(label).scroll_to_me();
            h.run_steps(8);
            let at = h.get_by_label(label).rect();
            assert!(
                at.right() <= size.x - 24.0 && at.bottom() <= 344.0,
                "{label} {at:?}"
            );
            // as high as a button
            assert!(at.height() >= crate::look::SIZE.button, "{label} {at:?}");
        }
    }

    /// Puts an opaque, coloured figure in the place of the open model, so that a picture of the
    /// view shows one: the fixture's own meshes are see-through.
    pub(in crate::ui) fn show_a_figure(h: &mut H) {
        use citrustool_model::scene::{Cull, Material, Stage};
        let open = h.state_mut().model_panes[0].open.as_mut().unwrap();
        let mut model = (*open.models[0]).clone();
        for m in &mut model.materials {
            *m = Material {
                name: m.name.clone(),
                diffuse: [1.0; 4],
                ambient: [1.0; 4],
                depth_test: true,
                depth_write: true,
                cull: Cull::Never,
                // each stage passes the vertex colour on
                stages: [Stage {
                    color_scale: 1.0,
                    alpha_scale: 1.0,
                    ..Stage::default()
                }; 6],
                ..Material::default()
            };
        }
        // a body, a head and a hat: boxes of a centre, half sizes and a colour
        let boxes = [
            (
                [0.0f32, 1.0, 0.0f32],
                [0.8f32, 1.0, 0.6],
                [0.35, 0.6, 0.85, 1.0],
            ),
            ([0.0, 2.6, 0.0], [0.6, 0.6, 0.6], [0.95, 0.8, 0.6, 1.0]),
            ([0.0, 3.4, 0.0], [0.7, 0.2, 0.7], [0.85, 0.35, 0.3, 1.0]),
        ];
        for (mesh, (at, half, colour)) in model.meshes.iter_mut().zip(boxes) {
            mesh.visible = true;
            mesh.positions.clear();
            mesh.normals.clear();
            mesh.indices.clear();
            mesh.colors.clear();
            for axis in 0..3 {
                for side in [-1.0f32, 1.0] {
                    let first = mesh.positions.len() as u32;
                    for (u, v) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                        let mut corner = [0.0; 3];
                        corner[axis] = side;
                        corner[(axis + 1) % 3] = u;
                        corner[(axis + 2) % 3] = v;
                        mesh.positions
                            .push(std::array::from_fn(|i| at[i] + half[i] * corner[i]));
                        let mut normal = [0.0; 3];
                        normal[axis] = side;
                        mesh.normals.push(normal);
                        // the sides of an axis in a shade of their own, so the box has edges
                        let shade = [0.8f32, 1.0, 0.65][axis];
                        mesh.colors.push(std::array::from_fn(|i| {
                            colour[i] * if i < 3 { shade } else { 1.0 }
                        }));
                    }
                    for corner in [0, 1, 2, 0, 2, 3] {
                        mesh.indices.push(first + corner);
                    }
                }
            }
            mesh.tangents.clear();
            mesh.uvs = Default::default();
            mesh.joints.clear();
            mesh.weights.clear();
            mesh.collapsed.clear();
        }
        open.camera = citrustool_model::render::Camera::framing(&model);
        open.models[0] = model.into();
    }

    /// The simple view still and playing, and the Models card, in every look, to
    /// `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_simple_model_views() {
        use super::super::audio::tests::gpu_file;
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        for file in [FILE, OTHER] {
            let path = f.dir.path().join("project").join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, cgfx_animated()).unwrap();
        }
        for (look, theme, seed, size) in super::super::tests::looks() {
            let save = |h: &mut H, png: &str| {
                h.run_steps(4);
                h.render()
                    .unwrap()
                    .save(dir.join(format!("{look}model-{png}.png")))
                    .unwrap();
            };
            let mut h = gpu_file(&f, FILE, (theme, seed, size));
            show_a_figure(&mut h);
            save(&mut h, "still");
            let pane = &mut h.state_mut().model_panes[0];
            // one that moves bones, so the figure stays whole
            let wave = pane.open.as_ref().unwrap().player.choices.iter();
            let wave = wave.clone().position(|c| c.name == "wave");
            pane.choose_animation(wave);
            pane.open.as_mut().unwrap().player.frame = 4.0;
            save(&mut h, "animated");
            let mut h = super::super::tests::gpu_sized(state_at(&f, "project/"), theme, seed, size);
            h.state_mut()
                .choose_action(citrustool::front::actions::QuickAction::Models);
            save(&mut h, "card");
        }
    }

    /// A shader's text and a particle file's emitters in every look, to `$CITRUSTOOL_PNG_DIR`
    /// (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_shader_and_the_emitters() {
        use super::super::audio::tests::gpu_file;
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        let shader = "0000/romfs/shader/a.shbin";
        let mut bytes = b"DVLB".to_vec();
        for v in [1u32, 0] {
            bytes.extend(v.to_le_bytes());
        }
        bytes.extend(b"DVLP");
        for v in [0u32, 0x18, 1, 0x1C, 0, 0x22 << 26] {
            bytes.extend(v.to_le_bytes());
        }
        let particles = "0000/romfs/Particle/a.ptcl";
        for (path, bytes) in [
            (shader, bytes),
            (particles, citrustool_texture::testing::ptcl_bytes()),
        ] {
            let file = f.dir.path().join("project").join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, bytes).unwrap();
        }
        for (look, theme, seed, size) in super::super::tests::looks() {
            for (path, png) in [(shader, "shader"), (particles, "emitters")] {
                let mut h = gpu_file(&f, path, (theme, seed, size));
                if path == particles {
                    h.get_by_label("Emitters").click();
                    h.run_steps(4);
                }
                h.render()
                    .unwrap()
                    .save(dir.join(format!("{look}model-{png}.png")))
                    .unwrap();
            }
        }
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
    fn lights_of_another_archive_do_not_stay_on() {
        use citrustool_archive::testing::narc_bytes;
        let f = fixture();
        let dir = f.dir.path().join("project/0000/romfs");
        let model = citrustool_model::testing::cgfx_model();
        let lit = citrustool_model::testing::cgfx_lit();
        let both: [(&str, &[u8]); 2] = [("lit.bcres", &lit), ("m.bcres", &model)];
        std::fs::write(dir.join("a.narc"), narc_bytes(false, true, 0x80, &both)).unwrap();
        std::fs::write(
            dir.join("b.narc"),
            narc_bytes(false, true, 0x80, &both[1..]),
        )
        .unwrap();
        let mut pane = crate::model::ModelPane::open(&f.dir.path().join("project")).unwrap();
        pane.choose("0000/romfs/a.narc::m.bcres", false);
        let own = pane.open.as_ref().unwrap().settings.clone();
        pane.choose_lights(Some(0));
        assert!(pane.open.as_ref().unwrap().file_light.is_some());
        pane.choose("0000/romfs/b.narc::m.bcres", false);
        let open = pane.open.as_ref().unwrap();
        assert!(open.light_sets.is_empty() && open.file_light.is_none());
        assert_eq!(open.settings, own);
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

    pub(in crate::ui) fn with_lights(f: &Fixture) {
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
    fn a_particle_file_under_another_name_shows_its_emitters() {
        let f = super::super::tests::fixture();
        let path = "0000/romfs/Particle/a.ptc";
        let file = f.dir.path().join("project").join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, citrustool_texture::testing::ptcl_bytes()).unwrap();
        let mut h = super::super::tests::harness(super::super::tests::state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("a.ptc").click();
        h.run();
        h.get_by_label("2 textures, Particle images");
        h.get_by_label("Emitters").click();
        h.run();
        h.get_by_label("3 emitters");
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

    #[test]
    fn quick_arrows_read_only_the_line_they_rest_on() {
        let f = fixture();
        let mut h = animated_stepping(&f, 0.02);
        assert!(player(&h).choices.len() >= 2);
        assert_eq!(player(&h).chosen, None);
        let first = player(&h).choices[0].name.clone();
        h.key_press(eframe::egui::Key::ArrowDown);
        h.run();
        assert_eq!(player(&h).chosen, None, "not read while the walk goes on");
        assert_eq!(player(&h).marked(), Some(0), "the mark moves at once");
        assert!(player(&h).animations.is_empty());
        h.key_press(eframe::egui::Key::ArrowDown);
        h.run();
        assert_eq!(
            player(&h).chosen,
            None,
            "the first line passed is never read"
        );
        assert_eq!(player(&h).marked(), Some(1));
        // the rest is waited out by a repaint asked for, then the line is read
        h.run_steps(10);
        assert_eq!(player(&h).chosen, Some(1));
        assert!(player(&h).walk.is_none());
        assert!(!player(&h).animations.is_empty());
        assert!(!first.is_empty());
    }

    #[test]
    fn a_click_chooses_at_once() {
        let f = fixture();
        let mut h = animated_stepping(&f, 0.02);
        h.key_press(eframe::egui::Key::ArrowDown);
        h.run();
        assert_eq!(player(&h).chosen, None);
        h.get_all_by_label("wave 0.3 s").next().unwrap().click();
        h.run();
        let p = player(&h);
        assert_eq!(p.choices[p.chosen.unwrap()].name, "wave");
        assert!(p.walk.is_none());
    }

    #[test]
    fn a_group_cut_says_how_many_more() {
        let f = fixture();
        let mut h = animated_harness(&f);
        many(&mut h, 205);
        let open = h.state_mut().model_panes[0].open.as_mut().unwrap();
        let path = open.path.clone();
        let lines = open.player.lines(&path);
        assert_eq!(lines.last(), Some(&super::ListLine::More(5)));
        assert_eq!(lines.len(), 1 + 1 + super::LISTED + 1);
        // scrolled to the end of the group, the line shows under it
        use eframe::egui;
        let at = h
            .get_all_by_label_contains("1.0 s")
            .next()
            .unwrap()
            .rect()
            .center();
        h.event(egui::Event::PointerMoved(at));
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -100_000.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(8);
        assert!(h.query_by_label("5 more, narrow with the filter").is_some());
    }

    #[test]
    fn unsaved_edits_show_in_the_simple_view() {
        let f = fixture();
        let mut h = files_harness(&f);
        open_file(&mut h);
        let line = "Unsaved changes, Save to project or Discard in Scene or Materials";
        assert!(h.query_by_label(line).is_none());
        h.get_by_role_and_label(eframe::egui::accesskit::Role::Button, "Expert")
            .click();
        h.run();
        h.get_by_label("Show arm").click();
        h.run();
        assert!(
            h.query_by_label(line).is_none(),
            "the Scene tab has its save row"
        );
        h.get_by_label("Animation curves").click();
        h.run();
        assert!(h.query_by_label(line).is_some(), "the Curves tab says so");
        h.get_by_label("Simple").click();
        h.run();
        assert!(h.query_by_label(line).is_some(), "the simple view says so");
        assert_eq!(super::UNSAVED, line);
    }

    #[test]
    fn one_hover_for_restore_original() {
        assert_eq!(
            super::RESTORE_HOVER,
            "Put this file back as the game has it"
        );
    }

    #[test]
    fn the_frame_slider_keeps_its_place_while_playing() {
        let f = fixture();
        let mut h = animated_harness(&f);
        choose_wave(&mut h);
        let set = |h: &mut H, frame: f32, looping: bool, speed: f32| {
            let player = &mut h.state_mut().model_panes[0].open.as_mut().unwrap().player;
            player.running = false;
            player.frames = 120.0;
            player.frame = frame;
            player.looping = looping;
            player.speed = speed;
            h.run_steps(3);
            h.get_by_role_and_label(Role::Slider, "Frame").rect()
        };
        let first = set(&mut h, 5.0, false, 1.0);
        for (frame, looping, speed) in [
            (50.0, false, 1.0),
            (110.0, false, 1.0),
            (5.0, true, 1.0),
            (5.0, true, crate::model::SLOW),
        ] {
            let now = set(&mut h, frame, looping, speed);
            assert_eq!(now, first, "{frame} {looping} {speed}");
        }
    }

    #[test]
    fn the_play_bar_holds_long_counters_in_a_narrow_pane() {
        let f = fixture();
        let mut h = animated_harness(&f);
        choose_wave(&mut h);
        h.set_size(vec2(640.0, 420.0));
        let player = &mut h.state_mut().model_panes[0].open.as_mut().unwrap().player;
        player.running = false;
        player.frames = 2400.0;
        player.frame = 1800.0;
        player.looping = true;
        player.speed = crate::model::SLOW;
        h.run_steps(6);
        let view = h.get_by_label("Model view").rect();
        for node in h.query_all_by_label("Slow") {
            let at = node.rect();
            if view.y_range().contains(at.center().y) {
                assert!(at.right() <= view.right() - 20.0, "{at:?} {view:?}");
            }
        }
    }
}
