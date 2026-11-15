//! The expert view of a model file, in four tabs. Scene: the file's contents as a tree, the view
//! with its switches and view settings, and the inspector of the bone, mesh or material chosen.
//! Materials: the maps with their UV layouts and the colour and texture transform edits.
//! Animation curves: the player beside the view. File: a mesh from an editor, the export for
//! each model editor, and what the model is made of.

use eframe::egui::{self, FontFamily, RichText, TextureOptions, Ui};

use super::expert::tab_bar;
use super::model::{bytes, chip, combo, fit, group, status_line, target_box, transport, view};
use super::texture_expert::{facts, heading};
use super::{filled, outlined, segmented};
use crate::model::{ALL_MODELS, AnimationExport, LISTED, ModelPane, OpenModel, Part, Tab};
use crate::theme::{MEDIUM, Palette};
use citrustool::front::model::{map_line, material_line, missing_textures, stage_line};
use citrustool::front::text::count;
use citrustool_model::export::{AlphaOut, Format, Target, Up};
use citrustool_model::patch::{ColorEdit, ColorSlot, Edits, MapEdit};
use citrustool_model::render::{
    AlphaMode, Background, Channel, Culling, Filter, Projection, Shading, Viewpoint, uv_layout,
};
use citrustool_model::scene::{AlphaTest, Combine, Model, Source};

/// The tree's width in the Scene tab.
const TREE: f32 = 250.0;
/// The inspector's width in the Scene tab.
const INSPECTOR: f32 = 300.0;

/// The expert view's content, drawn in the file view's middle. With `threads`, pictures are
/// drawn off the UI thread.
pub(super) fn expert(ui: &mut Ui, p: &Palette, pane: &mut ModelPane, threads: bool) {
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    if let Some(step) = super::expert::tab_step(ui) {
        open.tab = open.tab.step(step);
    }
    let name = open
        .path
        .rsplit('/')
        .next()
        .unwrap_or(&open.path)
        .to_string();
    let Some(model) = open.models.get(open.selected).cloned() else {
        return;
    };
    let models = open.models.iter().filter(|m| m.name != ALL_MODELS).count();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(&name)
                .family(FontFamily::Name(MEDIUM.into()))
                .size(18.0),
        );
        ui.label(RichText::new(count(models, "model", "models")).color(p.on_surface_variant));
    });
    ui.add_space(4.0);
    let tabs = Tab::ALL.map(|t| (t, t.label()));
    if let Some(tab) = tab_bar(ui, p, &tabs, open.tab) {
        open.tab = tab;
    }
    ui.add_space(6.0);
    ui.spacing_mut().slider_width = 150.0;
    // the sliders' rail shows on the columns' background
    ui.visuals_mut().widgets.inactive.bg_fill = p.outline_variant;
    let tab = open.tab;
    match tab {
        Tab::Scene => scene(ui, p, pane, &model, threads),
        Tab::Materials => materials(ui, p, pane, &model, threads),
        Tab::Curves => curves(ui, p, pane, threads),
        Tab::File => file(ui, p, pane, &model, threads),
    }
}

/// Columns side by side, each `width` wide (the last takes what is left) and `height` high,
/// each scrolling on its own.
fn columns(
    ui: &mut Ui,
    salt: &str,
    widths: &[f32],
    height: f32,
    mut draw: impl FnMut(usize, &mut Ui),
) {
    let gap = ui.spacing().item_spacing.x;
    ui.horizontal_top(|ui| {
        for (i, w) in widths.iter().enumerate() {
            let w = if i + 1 == widths.len() {
                ui.available_width()
            } else {
                w.min(ui.available_width() - gap)
            }
            .max(60.0);
            ui.allocate_ui_with_layout(
                egui::vec2(w, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(w);
                    egui::ScrollArea::vertical()
                        .id_salt((salt, i))
                        .max_height(height)
                        .auto_shrink([false, false])
                        .show(ui, |ui| draw(i, ui));
                },
            );
        }
    });
}

/// What the Scene tab asks for, done once it is drawn.
#[derive(Default)]
struct SceneAction {
    model: Option<usize>,
    part: Option<Option<Part>>,
    edits: Edits,
    save: bool,
    discard: bool,
    animation: Option<Option<usize>>,
    lights: Option<Option<usize>>,
    camera: Option<Option<usize>>,
}

fn scene(ui: &mut Ui, p: &Palette, pane: &mut ModelPane, model: &Model, threads: bool) {
    let height = ui.available_height() - 8.0;
    let total = ui.available_width();
    let gap = ui.spacing().item_spacing.x;
    let (left, right) = (TREE.min(total * 0.22), INSPECTOR.min(total * 0.3));
    let middle = (total - left - right - gap * 2.0).max(120.0);
    let mut act = SceneAction::default();
    ui.horizontal_top(|ui| {
        let column = egui::Layout::top_down(egui::Align::Min);
        ui.allocate_ui_with_layout(egui::vec2(left, height), column, |ui| {
            ui.set_width(left);
            egui::ScrollArea::vertical()
                .id_salt("model-scene-tree")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if let Some(open) = pane.open.as_mut() {
                        tree(ui, p, open, model, &mut act);
                    }
                });
        });
        ui.allocate_ui_with_layout(egui::vec2(middle, height), column, |ui| {
            ui.set_width(middle);
            ui.vertical(|ui| scene_middle(ui, p, pane, model, threads, height, middle, &mut act));
        });
        ui.allocate_ui_with_layout(egui::vec2(right, height), column, |ui| {
            ui.set_width(right);
            egui::ScrollArea::vertical()
                .id_salt("model-inspector")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if let Some(open) = pane.open.as_mut() {
                        inspector(ui, p, open, model);
                    }
                });
        });
    });
    if let Some(i) = act.model {
        pane.select(i);
        return;
    }
    if let Some(part) = act.part
        && let Some(open) = pane.open.as_mut()
    {
        open.choose_part(part);
    }
    if !act.edits.is_empty() {
        pane.change(|edits| merge_edits(edits, act.edits));
    }
    if act.save {
        pane.save_edits(threads);
    }
    if act.discard {
        pane.discard_edits(threads);
    }
    if let Some(choice) = act.animation {
        pane.choose_animation(choice);
    }
    if let Some(choice) = act.lights {
        pane.choose_lights(choice);
    }
    if let Some(choice) = act.camera {
        pane.choose_camera(choice);
    }
}

/// A heading of the tree that folds, with its count.
fn branch(ui: &mut Ui, id: &str, title: &str, n: usize, open: bool, body: impl FnOnce(&mut Ui)) {
    egui::CollapsingHeader::new(
        RichText::new(format!("{title} ({n})")).family(FontFamily::Name(MEDIUM.into())),
    )
    .id_salt(("model-tree", id))
    .default_open(open)
    .show(ui, body);
}

/// The file's contents: models, meshes (which the game shows), materials, the skeleton by
/// parent, textures, animations, shaders, lights and cameras.
fn tree(ui: &mut Ui, p: &Palette, open: &mut OpenModel, model: &Model, act: &mut SceneAction) {
    let joined = model.name == ALL_MODELS;
    branch(ui, "models", "Models", open.models.len(), true, |ui| {
        for (i, m) in open.models.iter().enumerate() {
            if ui.selectable_label(i == open.selected, &m.name).clicked() && i != open.selected {
                act.model = Some(i);
            }
        }
    });
    if joined {
        ui.add(
            egui::Label::new(
                RichText::new("All models shows every model's parts together, bones and materials one model after the other. It is only a view: choose one model to change what shows.")
                    .small()
                    .color(p.on_surface_variant),
            )
            .wrap(),
        );
    }
    branch(ui, "meshes", "Meshes", model.meshes.len(), true, |ui| {
        let waiting = open.pending.is_some();
        let editable = !joined && !waiting;
        let why = if joined {
            "All models is only a view: choose one model to change it"
        } else {
            crate::model::PENDING
        };
        for (i, mesh) in model.meshes.iter().enumerate() {
            ui.horizontal(|ui| {
                // a change is by name: the first mesh of a name carries it for all of them
                let first = model.meshes.iter().position(|m| m.name == mesh.name) == Some(i);
                if first {
                    let mut shown = mesh.visible;
                    let sharing = model
                        .meshes
                        .iter()
                        .filter(|m| m.name == mesh.name)
                        .count();
                    let hover = if sharing > 1 {
                        format!(
                            "Whether the game shows the {sharing} meshes named {}; kept with Save to project",
                            mesh.name
                        )
                    } else {
                        "Whether the game shows this mesh; kept with Save to project".to_string()
                    };
                    let response = ui
                        .add_enabled(editable, egui::Checkbox::without_text(&mut shown))
                        .on_hover_text(hover)
                        .on_disabled_hover_text(why);
                    let label = format!("Show {}", mesh.name);
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(egui::Role::CheckBox, editable, shown, &label)
                    });
                    if response.changed() {
                        act.edits.shown.push((mesh.name.clone(), shown));
                    }
                } else {
                    ui.add_space(ui.spacing().icon_width);
                }
                let material = model
                    .materials
                    .get(mesh.material)
                    .map_or("", |m| m.name.as_str());
                let mut text = format!("{}, {material} ({})", mesh.name, mesh.triangles());
                if open.settings.hidden.contains(&i) {
                    text.push_str(", hidden in the view");
                }
                let chosen = open.chosen == Some(Part::Mesh(i));
                if ui.selectable_label(chosen, text).clicked() {
                    act.part = Some((!chosen).then_some(Part::Mesh(i)));
                }
            });
        }
        if !open.edits.is_empty() {
            ui.horizontal_wrapped(|ui| {
                act.save = ui.add(filled(p, "Save to project")).clicked();
                act.discard = ui.add(outlined(p, "Discard")).clicked();
            });
        }
    });
    branch(
        ui,
        "materials",
        "Materials",
        model.materials.len(),
        true,
        |ui| {
            for (i, m) in model.materials.iter().enumerate() {
                let chosen = open.chosen == Some(Part::Material(i));
                if ui
                    .selectable_label(chosen, &m.name)
                    .on_hover_text(commas(material_line(m)))
                    .clicked()
                {
                    act.part = Some((!chosen).then_some(Part::Material(i)));
                }
            }
        },
    );
    let bones = model.bones.len();
    egui::CollapsingHeader::new(
        RichText::new(format!("Skeleton ({})", count(bones, "bone", "bones")))
            .family(FontFamily::Name(MEDIUM.into())),
    )
    .id_salt(("model-tree", "skeleton"))
    .default_open(true)
    .show(ui, |ui| skeleton(ui, open, model, act));
    let missing = missing_textures(model, &open.textures);
    let names = model.texture_names();
    branch(ui, "textures", "Textures", names.len(), false, |ui| {
        for name in &names {
            if missing.contains(name) {
                ui.label(RichText::new(format!("{name}, found nowhere")).color(p.warn))
                    .on_hover_text("The game may fill it at runtime");
            } else {
                ui.label(name);
            }
        }
    });
    let player = &open.player;
    branch(
        ui,
        "animations",
        "Animations",
        player.choices.len(),
        false,
        |ui| {
            if ui
                .selectable_label(player.chosen.is_none(), "Bind pose")
                .clicked()
            {
                act.animation = Some(None);
            }
            for (i, c) in player.choices.iter().enumerate().take(LISTED) {
                let text = if c.file == open.path {
                    c.name.clone()
                } else {
                    format!(
                        "{}, {}",
                        c.name,
                        c.file.rsplit('/').next().unwrap_or(&c.file)
                    )
                };
                if ui
                    .selectable_label(player.chosen == Some(i), text)
                    .clicked()
                {
                    act.animation = Some(Some(i));
                }
            }
            if player.choices.len() > LISTED {
                ui.label(
                    RichText::new(format!(
                        "{} more: the Animation box above the view filters them",
                        player.choices.len() - LISTED
                    ))
                    .small()
                    .color(p.on_surface_variant),
                );
            }
        },
    );
    ui.label(
        RichText::new(format!("Shaders ({})", open.shaders))
            .family(FontFamily::Name(MEDIUM.into())),
    )
    .on_hover_text("Shader programs in this file; the Files view opens them as text");
    let short = |f: &str| f.rsplit('/').next().unwrap_or(f).to_string();
    branch(ui, "lights", "Lights", open.light_sets.len(), false, |ui| {
        let current = open.file_light.as_ref().map(|(f, _)| f.as_str());
        if ui
            .selectable_label(current.is_none(), "The viewer's")
            .clicked()
        {
            act.lights = Some(None);
        }
        for (i, set) in open.light_sets.iter().enumerate().take(LISTED) {
            let on = current == Some(set.file.as_str());
            if ui.selectable_label(on, short(&set.file)).clicked() {
                act.lights = Some(Some(i));
            }
        }
    });
    branch(ui, "cameras", "Cameras", open.cameras.len(), false, |ui| {
        if ui
            .selectable_label(open.file_camera.is_none(), "Free")
            .clicked()
        {
            act.camera = Some(None);
        }
        for (i, c) in open.cameras.iter().enumerate().take(LISTED) {
            let text = format!("{}, {}", c.name, short(&c.file));
            if ui
                .selectable_label(open.file_camera == Some(i), text)
                .clicked()
            {
                act.camera = Some(Some(i));
            }
        }
    });
}

/// The bones by parent: each root with what hangs on it, folded open.
fn skeleton(ui: &mut Ui, open: &OpenModel, model: &Model, act: &mut SceneAction) {
    let n = model.bones.len();
    let mut children = vec![Vec::new(); n];
    let mut roots = Vec::new();
    for (i, b) in model.bones.iter().enumerate() {
        match b.parent.filter(|&parent| parent < n && parent != i) {
            Some(parent) => children[parent].push(i),
            None => roots.push(i),
        }
    }
    let mut reached = vec![false; n];
    for root in roots {
        bone_line(ui, open, model, &children, root, &mut reached, act);
    }
    // a parent that loops back is no root: such bones are listed after, flat
    for i in (0..n).filter(|&i| !reached[i]) {
        bone_button(ui, open, model, i, act);
    }
}

fn bone_line(
    ui: &mut Ui,
    open: &OpenModel,
    model: &Model,
    children: &[Vec<usize>],
    i: usize,
    reached: &mut [bool],
    act: &mut SceneAction,
) {
    reached[i] = true;
    if children[i].is_empty() {
        ui.horizontal(|ui| {
            // where a branch's fold icon would be
            ui.add_space(ui.spacing().icon_width);
            bone_button(ui, open, model, i, act);
        });
        return;
    }
    let id = ui.make_persistent_id(("model-bone", i));
    egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true)
        .show_header(ui, |ui| bone_button(ui, open, model, i, act))
        .body(|ui| {
            for &c in &children[i] {
                bone_line(ui, open, model, children, c, reached, act);
            }
        });
}

fn bone_button(ui: &mut Ui, open: &OpenModel, model: &Model, i: usize, act: &mut SceneAction) {
    let chosen = open.chosen == Some(Part::Bone(i));
    if ui
        .selectable_label(chosen, &model.bones[i].name)
        .on_hover_text("Show this bone's values and mark it in the view")
        .clicked()
    {
        act.part = Some((!chosen).then_some(Part::Bone(i)));
    }
}

/// A line of the shared front, written with commas for the GUI (the CLI keeps its dots).
pub(super) fn commas(line: String) -> String {
    line.replace(" · ", ", ")
}

/// Three numbers, by commas (a zero shows without its sign: adding 0.0 turns -0.0 into 0.0).
fn three(v: [f32; 3], digits: usize, unit: &str) -> String {
    v.iter()
        .map(|&x| format!("{:.digits$}{unit}", x + 0.0))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A flag word as the file holds it, in two groups of four hex digits.
pub(super) fn flags_hex(flags: u32) -> String {
    format!("0x{:04X}_{:04X}", flags >> 16, flags & 0xFFFF)
}

/// The chosen part's values.
fn inspector(ui: &mut Ui, p: &Palette, open: &mut OpenModel, model: &Model) {
    let joined = model.name == ALL_MODELS;
    match open.chosen {
        Some(Part::Bone(b)) if b < model.bones.len() => {
            let bone = &model.bones[b];
            heading(ui, &format!("Bone {}", bone.name));
            group(ui, "Transform");
            let degrees = bone.rotation.map(f32::to_degrees);
            facts(
                ui,
                p,
                "model-bone-transform",
                &[
                    ("Translate", three(bone.translation, 2, "")),
                    ("Rotate", three(degrees, 1, "°")),
                    ("Scale", three(bone.scale, 2, "")),
                ],
            );
            group(ui, "Bone");
            let parent = bone
                .parent
                .and_then(|i| model.bones.get(i))
                .map_or_else(|| "none, a root".to_string(), |b| b.name.clone());
            facts(
                ui,
                p,
                "model-bone-facts",
                &[
                    ("Index", b.to_string()),
                    ("Parent", parent),
                    ("Billboard", bone.billboard.word().to_string()),
                    ("Flags", flags_hex(bone.flags)),
                ],
            );
            if joined {
                ui.label(
                    RichText::new(
                        "The index counts every model's bones, one model after the other.",
                    )
                    .small()
                    .color(p.on_surface_variant),
                );
            }
            group(ui, "Influences");
            let found = open.influences(b).to_vec();
            if found.is_empty() {
                ui.label(
                    RichText::new("No mesh gives this bone weight.").color(p.on_surface_variant),
                );
            } else {
                egui::Grid::new("model-bone-influences")
                    .num_columns(2)
                    .spacing([12.0, 4.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("Mesh").color(p.on_surface_variant));
                        ui.label(RichText::new("Vertices").color(p.on_surface_variant));
                        ui.end_row();
                        for (mesh, vertices) in found {
                            let name = model.meshes.get(mesh).map_or("", |m| m.name.as_str());
                            ui.label(name);
                            ui.label(vertices.to_string());
                            ui.end_row();
                        }
                    });
            }
            group(ui, "Inverse bind matrix");
            for row in bone.inverse {
                let line = row
                    .iter()
                    .map(|&x| format!("{:>8.3}", x + 0.0))
                    .collect::<Vec<_>>()
                    .join(" ");
                ui.label(RichText::new(line).family(FontFamily::Monospace).small());
            }
        }
        Some(Part::Mesh(m)) if m < model.meshes.len() => {
            let mesh = &model.meshes[m];
            heading(ui, &format!("Mesh {}", mesh.name));
            let material = model
                .materials
                .get(mesh.material)
                .map_or_else(String::new, |m| m.name.clone());
            facts(
                ui,
                p,
                "model-mesh-facts",
                &[
                    ("Material", material),
                    ("Vertices", mesh.positions.len().to_string()),
                    ("Triangles", mesh.triangles().to_string()),
                    ("Priority", mesh.priority.to_string()),
                    (
                        "In the game",
                        if mesh.visible {
                            "shown".to_string()
                        } else {
                            "hidden until it needs it".to_string()
                        },
                    ),
                ],
            );
            group(ui, "In this view");
            let mut hidden = open.settings.hidden.contains(&m);
            if ui
                .checkbox(&mut hidden, "Hide in the view")
                .on_hover_text("Only here: a mesh hidden in the view also stays out of the export")
                .changed()
            {
                if hidden {
                    open.settings.hidden.insert(m);
                } else {
                    open.settings.hidden.remove(&m);
                }
            }
            ui.horizontal_wrapped(|ui| {
                if model.meshes.len() > 1
                    && ui
                        .add(outlined(p, "Only this"))
                        .on_hover_text("Show only this mesh in the view")
                        .clicked()
                {
                    open.settings.hidden = (0..model.meshes.len()).filter(|&i| i != m).collect();
                }
                if ui
                    .add(outlined(p, "Every mesh"))
                    .on_hover_text("Show every mesh in the view")
                    .clicked()
                {
                    open.settings.hidden.clear();
                }
            });
        }
        Some(Part::Material(m)) if m < model.materials.len() => {
            let material = &model.materials[m];
            heading(ui, &format!("Material {}", material.name));
            ui.add(
                egui::Label::new(
                    RichText::new(commas(material_line(material)))
                        .small()
                        .color(p.on_surface_variant),
                )
                .wrap(),
            );
            let meshes: Vec<&str> = model
                .meshes
                .iter()
                .filter(|x| x.material == m)
                .map(|x| x.name.as_str())
                .collect();
            facts(
                ui,
                p,
                "model-material-facts",
                &[("Meshes", meshes.join(", "))],
            );
            ui.add_space(6.0);
            if ui
                .add(outlined(p, "Open in Materials"))
                .on_hover_text("Its maps, colours and texture transforms")
                .clicked()
            {
                open.tab = Tab::Materials;
            }
        }
        _ => {
            ui.label(
                RichText::new(
                    "Choose a bone, mesh or material on the left to see its values here.",
                )
                .color(p.on_surface_variant),
            );
        }
    }
}

/// The toolbar, the switches, the view, its facts and the view settings folded out under it.
#[allow(clippy::too_many_arguments)]
fn scene_middle(
    ui: &mut Ui,
    p: &Palette,
    pane: &mut ModelPane,
    model: &Model,
    threads: bool,
    height: f32,
    width: f32,
    act: &mut SceneAction,
) {
    let top = ui.cursor().top();
    toolbar(ui, p, pane, width);
    if let Some(open) = pane.open.as_mut() {
        switches(ui, p, open);
    }
    let Some(open) = pane.open.as_ref() else {
        return;
    };
    let unfolded = open.view_settings;
    // the facts, the status and the fold's button under the view
    let below = 32.0 + 30.0 + if open.status.is_some() { 30.0 } else { 0.0 };
    let left = (height - (ui.cursor().top() - top) - below).max(80.0);
    let view_height = if unfolded {
        (left * 0.5).max(80.0)
    } else {
        left
    };
    view(ui, p, pane, threads, view_height);
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    ui.label(RichText::new(scene_facts(open, model)).color(p.on_surface_variant));
    status_line(ui, p, &open.status);
    let word = if unfolded {
        "Close view settings"
    } else {
        "View settings"
    };
    if ui
        .add(outlined(p, word))
        .on_hover_text(
            "Shading, overlays, light, cameras, projection, texture filter and the picture",
        )
        .clicked()
    {
        open.view_settings = !unfolded;
    }
    if unfolded {
        let room = (height - (ui.cursor().top() - top)).max(60.0);
        egui::ScrollArea::vertical()
            .id_salt("model-view-settings")
            .max_height(room)
            .auto_shrink([false, false])
            .show(ui, |ui| view_settings(ui, p, open, model, act));
    }
}

/// Triangles, vertices, meshes and what is chosen.
fn scene_facts(open: &OpenModel, model: &Model) -> String {
    let triangles: usize = model.meshes.iter().map(|m| m.triangles()).sum();
    let vertices: usize = model.meshes.iter().map(|m| m.positions.len()).sum();
    let chosen = match open.chosen {
        Some(Part::Bone(b)) => model.bones.get(b).map(|b| format!("bone {}", b.name)),
        Some(Part::Mesh(m)) => model.meshes.get(m).map(|m| format!("mesh {}", m.name)),
        Some(Part::Material(m)) => model
            .materials
            .get(m)
            .map(|m| format!("material {}", m.name)),
        None => None,
    };
    format!(
        "{}, {}, {}, selected: {}",
        count(triangles, "triangle", "triangles"),
        count(vertices, "vertex", "vertices"),
        count(model.meshes.len(), "mesh", "meshes"),
        chosen.as_deref().unwrap_or("nothing")
    )
}

/// Shaded, Wire, Bones and Normals: on by a mark, not by colour alone.
fn switches(ui: &mut Ui, p: &Palette, open: &mut OpenModel) {
    let s = &mut open.settings;
    ui.horizontal_wrapped(|ui| {
        let shaded = s.shading != Shading::Wireframe;
        if chip(ui, p, shaded, "Shaded")
            .on_hover_text("The surfaces; off leaves only the wireframe")
            .clicked()
        {
            if shaded {
                open.shaded = s.shading;
                s.shading = Shading::Wireframe;
            } else {
                s.shading = open.shaded;
            }
        }
        if chip(ui, p, s.wireframe, "Wire")
            .on_hover_text("The wireframe over the model")
            .clicked()
        {
            s.wireframe = !s.wireframe;
        }
        if chip(ui, p, s.skeleton, "Bones")
            .on_hover_text("The skeleton over the model")
            .clicked()
        {
            s.skeleton = !s.skeleton;
            open.skeleton_by_focus = false;
        }
        if chip(ui, p, s.normals, "Normals")
            .on_hover_text("Each vertex's normal as a short line")
            .clicked()
        {
            s.normals = !s.normals;
        }
    });
    ui.add_space(4.0);
}

/// Today's View and Light settings, and which meshes the view shows.
fn view_settings(
    ui: &mut Ui,
    p: &Palette,
    open: &mut OpenModel,
    model: &Model,
    act: &mut SceneAction,
) {
    group(ui, "Meshes in view");
    ui.horizontal_wrapped(|ui| {
        if ui
            .add(outlined(p, "Show every mesh"))
            .on_hover_text("Bring back the meshes hidden in the view")
            .clicked()
        {
            open.settings.hidden.clear();
        }
        ui.checkbox(&mut open.settings.show_hidden, "Game's hidden")
            .on_hover_text("Also the parts the game keeps hidden until it needs them");
    });
    if let Some(choice) = cameras_box(ui, open) {
        act.camera = Some(choice);
    }
    view_tab(ui, p, open, model);
    if let Some(choice) = light_tab(ui, p, open) {
        act.lights = Some(choice);
    }
}

/// The file's cameras, or the free one; what was chosen, `Some(None)` for the free one.
fn cameras_box(ui: &mut Ui, open: &OpenModel) -> Option<Option<usize>> {
    if open.cameras.is_empty() {
        return None;
    }
    group(ui, "Camera from a file");
    let mut choice = None;
    let shown = open
        .file_camera
        .and_then(|c| open.cameras.get(c))
        .map_or("Free", |c| c.name.as_str())
        .to_string();
    ui.horizontal(|ui| {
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
    });
    choice
}

/// What the Materials and File tabs ask for.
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

/// Does what the tabs asked for.
fn apply(pane: &mut ModelPane, out: EditAction, threads: bool) {
    if !out.edits.is_empty() {
        pane.change(|edits| merge_edits(edits, out.edits));
    }
    if out.save {
        pane.save_edits(threads);
    }
    if out.discard {
        pane.discard_edits(threads);
    }
    if out.restore {
        pane.restore_original(threads);
    }
    if let Some(file) = out.import {
        pane.start_import(&file);
    }
    if out.save_import {
        pane.save_import(threads);
    }
    if out.drop_import {
        pane.drop_import(threads);
    }
}

/// Until the Materials tab of its own: the maps with their layouts beside the colour and texture
/// transform edits.
fn materials(ui: &mut Ui, p: &Palette, pane: &mut ModelPane, model: &Model, threads: bool) {
    let height = ui.available_height() - 8.0;
    let half = ui.available_width() / 2.0;
    let mut out = EditAction::default();
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    columns(ui, "model-materials", &[half, half], height, |i, ui| {
        if i == 0 {
            maps_tab(ui, p, open, model);
        } else {
            out = material_edits(ui, p, open, model);
        }
    });
    apply(pane, out, threads);
}

/// Each material's colours and texture transforms, and saving them.
fn material_edits(ui: &mut Ui, p: &Palette, open: &mut OpenModel, model: &Model) -> EditAction {
    let mut out = EditAction::default();
    if model.name == ALL_MODELS {
        ui.label("All models is only a view: choose one model to change it.");
        return out;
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
    let waiting = open.pending.is_some();
    if waiting {
        ui.label(RichText::new(crate::model::PENDING).color(p.warn));
    }
    ui.add_enabled_ui(!waiting, |ui| material_fields(ui, model, &mut out));
    ui.add_space(8.0);
    save_row(ui, p, open, &mut out);
    out
}

/// Each material's colours and texture transforms.
fn material_fields(ui: &mut Ui, model: &Model, out: &mut EditAction) {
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
}

/// Save to project, Discard and Restore original, and what the last did.
fn save_row(ui: &mut Ui, p: &Palette, open: &OpenModel, out: &mut EditAction) {
    let unsaved = !open.edits.is_empty();
    ui.add_enabled_ui(open.pending.is_none(), |ui| {
        ui.horizontal_wrapped(|ui| {
            out.save = ui
                .add_enabled(unsaved, filled(p, "Save to project"))
                .clicked();
            out.discard = ui.add_enabled(unsaved, outlined(p, "Discard")).clicked();
            out.restore = ui
                .add(outlined(p, "Restore original"))
                .on_hover_text("Puts the file back as it was before its first change here")
                .clicked();
        })
    });
    status_line(ui, p, &open.status);
}

/// Until the Animation curves tab of its own: the player beside the view.
fn curves(ui: &mut Ui, p: &Palette, pane: &mut ModelPane, threads: bool) {
    let height = ui.available_height() - 8.0;
    let width = ui.available_width();
    let top = ui.cursor().top();
    toolbar(ui, p, pane, width);
    let room = if pane.open.as_ref().is_some_and(|o| o.status.is_some()) {
        30.0
    } else {
        0.0
    };
    view(
        ui,
        p,
        pane,
        threads,
        (height - (ui.cursor().top() - top) - room).max(80.0),
    );
    if let Some(open) = pane.open.as_ref() {
        status_line(ui, p, &open.status);
    }
}

/// Until the File tab of its own: a mesh from an editor, the export and what the model is made
/// of.
fn file(ui: &mut Ui, p: &Palette, pane: &mut ModelPane, model: &Model, threads: bool) {
    let height = ui.available_height() - 8.0;
    let third = ui.available_width() / 3.0;
    let mut out = EditAction::default();
    let (mut export, mut again) = (false, false);
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    columns(
        ui,
        "model-file",
        &[third, third, third],
        height,
        |i, ui| match i {
            0 => out = mesh_import(ui, p, open, model),
            1 => export = export_tab(ui, p, open),
            _ => again = info_tab(ui, p, open, model),
        },
    );
    if export {
        pane.export_model();
    }
    if again {
        pane.again(threads);
    }
    apply(pane, out, threads);
}

/// A mesh from an editor: its options, the import shown before it is saved.
fn mesh_import(ui: &mut Ui, p: &Palette, open: &mut OpenModel, model: &Model) -> EditAction {
    let mut out = EditAction::default();
    group(ui, "Mesh from an editor");
    if model.name == ALL_MODELS {
        ui.label("All models is only a view: choose one model to change it.");
        return out;
    }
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
    ui.add_space(8.0);
    save_row(ui, p, open, &mut out);
    out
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
        .on_hover_text("Every view setting and the light as they were at the start")
        .clicked()
    {
        let hidden = std::mem::take(&mut s.hidden);
        let focus = s.focus;
        *s = Default::default();
        s.hidden = hidden;
        s.focus = focus;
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
            RichText::new(commas(material_line(m)))
                .small()
                .color(p.on_surface_variant),
        );
        for (u, map) in m.maps.iter().enumerate() {
            let Some(map) = map else { continue };
            let selected = open.map == Some((i, u));
            let found = !missing.contains(&map.texture);
            let mut text = RichText::new(commas(map_line(map))).small();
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
                            RichText::new(commas(stage_line(n, s)))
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
    let hidden = open.settings.hidden.len();
    if hidden > 0 {
        ui.label(
            RichText::new(format!(
                "{} in the view stays out",
                count(hidden, "mesh hidden", "meshes hidden")
            ))
            .color(p.on_surface_variant),
        );
    }
    ui.add(filled(p, "Export"))
        .on_hover_text("Meshes hidden in the view (Scene tab) stay out")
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
    use eframe::egui;
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::super::model::tests::{FILE, animated_harness, files_harness, open_file};
    use super::super::tests::{fixture, state_at};
    use crate::model::{Part, Tab};
    use citrustool_model::render::Focus;
    use citrustool_model::testing::cgfx_model;

    type H = egui_kittest::Harness<'static, crate::state::GuiState>;

    fn expert(h: &mut H) {
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Expert")
            .click();
        h.run();
    }

    /// The model file open in the expert view.
    fn scene(f: &super::super::tests::Fixture) -> H {
        let mut h = files_harness(f);
        open_file(&mut h);
        expert(&mut h);
        h
    }

    fn open(h: &H) -> &crate::model::OpenModel {
        h.state().model_panes[0].open.as_ref().unwrap()
    }

    fn ctrl_tab(h: &mut H, shift: bool) {
        let m = if shift {
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT
        } else {
            egui::Modifiers::COMMAND
        };
        h.key_press_modifiers(m, egui::Key::Tab);
        h.run();
    }

    #[test]
    fn tabs_cycle() {
        let f = fixture();
        let mut h = scene(&f);
        for t in ["Scene", "Materials", "Animation curves", "File"] {
            assert!(h.query_by_label(t).is_some(), "{t}");
        }
        assert_eq!(open(&h).tab, Tab::Scene);
        ctrl_tab(&mut h, false);
        assert_eq!(open(&h).tab, Tab::Materials);
        ctrl_tab(&mut h, false);
        assert_eq!(open(&h).tab, Tab::Curves);
        ctrl_tab(&mut h, false);
        assert_eq!(open(&h).tab, Tab::File);
        ctrl_tab(&mut h, false);
        assert_eq!(open(&h).tab, Tab::Scene);
        ctrl_tab(&mut h, true);
        assert_eq!(open(&h).tab, Tab::File);
        h.get_by_label("Scene").click();
        h.run();
        assert_eq!(open(&h).tab, Tab::Scene);
    }

    #[test]
    fn skeleton_tree_by_parent() {
        let f = fixture();
        let h = scene(&f);
        assert!(h.query_by_label("Skeleton (2 bones)").is_some());
        let root = h.get_by_label("root").rect();
        let arm = h.get_by_label("arm").rect();
        assert!(arm.left() > root.left(), "arm hangs on root");
        assert!(arm.top() > root.top());
    }

    #[test]
    fn bone_inspector_values() {
        let f = fixture();
        let mut h = scene(&f);
        h.get_by_label("arm").click_accesskit();
        h.run();
        assert_eq!(open(&h).chosen, Some(Part::Bone(1)));
        let model = open(&h).models[0].clone();
        let bone = &model.bones[1];
        let found = citrustool_model::inspect::influences(&model, 1);
        assert!(!found.is_empty());
        let mut expect = vec![
            "Bone arm".to_string(),
            "0.00, 2.00, 0.00".to_string(),
            "0.0°, 0.0°, 0.0°".to_string(),
            "1.00, 1.00, 1.00".to_string(),
            "root".to_string(),
            bone.billboard.word().to_string(),
            super::flags_hex(bone.flags),
        ];
        for (mesh, vertices) in found {
            expect.push(model.meshes[mesh].name.clone());
            expect.push(vertices.to_string());
        }
        for line in &expect {
            assert!(h.query_all_by_label(line).next().is_some(), "{line}");
        }
        assert_eq!(bone.billboard.word(), "screen");
        assert!(h.query_all_by_label_contains("-2.000").next().is_some());
        assert!(h.query_all_by_label_contains("-0.000").next().is_none());
        assert!(
            h.query_all_by_label_contains("selected: bone arm")
                .next()
                .is_some()
        );
        assert_eq!(super::flags_hex(0x19), "0x0000_0019");
        assert_eq!(super::flags_hex(0x1234_ABCD), "0x1234_ABCD");
    }

    #[test]
    fn bone_focus_reaches_the_painter() {
        let f = fixture();
        let mut h = scene(&f);
        let before = open(&h).asked.clone();
        // the bone is below the test window's fold
        h.get_by_label("arm").click_accesskit();
        h.run();
        let o = open(&h);
        assert_eq!(o.settings.focus, Some(Focus::Bone(1)));
        assert!(o.settings.skeleton, "the bone's mark shows");
        let asked = o.asked.clone().unwrap();
        assert_eq!(asked.1.focus, Some(Focus::Bone(1)));
        assert_ne!(Some(asked), before, "the picture is asked again");
        // the influences are worked out once for the bone
        assert_eq!(o.influences.as_ref().map(|i| i.1), Some(1));
        // a material points at its meshes; choosing it again lets go
        h.get_by_label("skin_material").click();
        h.run();
        assert_eq!(open(&h).settings.focus, Some(Focus::Material(0)));
        h.get_by_label("skin_material").click();
        h.run();
        assert_eq!(open(&h).settings.focus, None);
        assert_eq!(open(&h).asked.as_ref().unwrap().1.focus, None);
    }

    #[test]
    fn visibility_checkbox_edits_as_before() {
        let f = fixture();
        let mut h = scene(&f);
        let path = f.dir.path().join("project").join(FILE);
        let before = std::fs::read(&path).unwrap();
        assert!(h.query_by_label("Save to project").is_none());
        h.get_by_label("Show arm").click();
        h.run();
        assert_eq!(open(&h).edits.shown, [("arm".to_string(), false)]);
        assert_eq!(std::fs::read(&path).unwrap(), before, "not yet saved");
        h.get_by_label("Show arm").click();
        h.run();
        assert_eq!(open(&h).edits.shown, [("arm".to_string(), true)]);
        h.get_by_label("Show arm").click();
        h.run();
        h.get_by_label("Save to project").click();
        h.run();
        let o = open(&h);
        assert!(o.edits.is_empty());
        assert!(!o.models[0].meshes[0].visible, "read back from the file");
        assert_ne!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn view_settings_fold_out_keeps_today_settings() {
        let f = fixture();
        let mut h = scene(&f);
        let today = [
            "Shading",
            "Alpha",
            "Faces",
            "Wireframe",
            "Grid",
            "Perspective",
            "Field of view",
            "Filter",
            "Mip bias",
            "Anti-aliasing",
            "Background",
            "Game lighting",
            "From the camera",
            "Strength",
            "Highlights",
            "Game's hidden",
            "Reset",
        ];
        assert!(h.query_by_label("Shading").is_none(), "folded away");
        h.get_by_label("View settings").click();
        h.run();
        assert!(open(&h).view_settings);
        for label in today {
            assert!(h.query_all_by_label(label).next().is_some(), "{label}");
        }
        h.get_by_label("Close view settings").click();
        h.run();
        assert!(h.query_by_label("Shading").is_none());
    }

    #[test]
    fn switches_set_the_view() {
        let f = fixture();
        let mut h = scene(&f);
        for (label, on) in [("Wire", false), ("Bones", false), ("Normals", false)] {
            let toggled = h.get_by_label(label).accesskit_node().toggled();
            assert_eq!(
                toggled == Some(egui::accesskit::Toggled::True),
                on,
                "{label}"
            );
            h.get_by_label(label).click();
            h.run();
        }
        let s = &open(&h).settings;
        assert!(s.wireframe && s.skeleton && s.normals);
        h.get_by_label("Shaded").click();
        h.run();
        assert_eq!(
            open(&h).settings.shading,
            citrustool_model::render::Shading::Wireframe
        );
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
        // the target box and Export are in the expert's File tab
        expert(&mut harness);
        harness.get_by_label("File").click();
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
        let mut harness = scene(&f);
        assert!(harness.state().model_panes[0].expert);
        // the views
        harness.get_by_label("Top").click();
        harness.run();
        assert!(open(&harness).camera.pitch > 1.5);
        // a mesh left out of the view stays out of the picture's settings
        harness.get_by_label("arm, skin_material (1)").click();
        harness.run();
        harness.get_by_label("Hide in the view").click();
        harness.run();
        assert!(open(&harness).settings.hidden.contains(&0));
        // every tab draws
        for tab in ["Materials", "Animation curves", "File", "Scene"] {
            harness.get_all_by_label(tab).last().unwrap().click();
            harness.run();
        }
        harness.get_by_label("View settings").click();
        harness.run();
        // below the test window's fold, where a pointer does not land
        harness.get_by_label("Skeleton").click_accesskit();
        harness.run();
        assert!(open(&harness).settings.skeleton);
        harness.get_by_label("Simple").click();
        harness.run();
        assert!(!harness.state().model_panes[0].expert);
    }

    #[test]
    fn the_maps_tab_shows_a_map_with_its_layout() {
        let f = fixture();
        let mut harness = scene(&f);
        // a material chosen in the tree is the map the Materials tab shows
        harness.get_by_label("skin_material").click();
        harness.run();
        harness.get_by_label("Materials").click();
        harness.run();
        let o = open(&harness);
        assert_eq!(o.map, Some((0, 0)));
        assert!(o.map_picture.is_some());
    }

    #[test]
    fn the_expert_view_alone_draws_the_model_while_it_is_open() {
        let f = fixture();
        let harness = scene(&f);
        assert_eq!(harness.query_all_by_label("Model view").count(), 1);
    }

    #[test]
    fn reading_again_keeps_the_expert_view_and_the_settings() {
        let f = fixture();
        let mut harness = scene(&f);
        {
            let open = harness.state_mut().model_panes[0].open.as_mut().unwrap();
            open.settings.wireframe = true;
            open.tab = Tab::File;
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
    fn the_expert_view_tab_offers_the_shading() {
        let f = fixture();
        let mut h = scene(&f);
        h.get_by_label("View settings").click();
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
            open(&h).settings.shading,
            citrustool_model::render::Shading::Clay
        );
    }

    #[test]
    fn the_edit_tab_shows_and_a_new_change_replaces_the_old() {
        let f = fixture();
        let mut h = animated_harness(&f);
        h.state_mut().model_panes[0].expert = true;
        h.state_mut().model_panes[0].open.as_mut().unwrap().tab = Tab::Materials;
        h.run();
        assert!(h.query_by_label("Save to project").is_some());
        h.state_mut().model_panes[0].open.as_mut().unwrap().tab = Tab::Scene;
        h.run();
        h.get_by_label("Show arm").click();
        h.run();
        assert_eq!(open(&h).edits.shown, [("arm".to_string(), false)]);
        h.get_by_label("Show arm").click();
        h.run();
        assert_eq!(open(&h).edits.shown, [("arm".to_string(), true)]);
    }

    #[test]
    fn a_new_model_lets_go_of_the_chosen_part() {
        let f = fixture();
        let mut h = scene(&f);
        h.get_by_label("arm").click_accesskit();
        h.run();
        let pane = &mut h.state_mut().model_panes[0];
        pane.select(0);
        let o = pane.open.as_ref().unwrap();
        assert_eq!(o.chosen, None);
        assert_eq!(o.settings.focus, None);
    }

    /// `thing.glb` exported from the model shown, then started as an import, not yet saved.
    fn pending_import(h: &mut H, f: &super::super::tests::Fixture) {
        use citrustool_model::export::{Format, Options, files};
        let glb = f.dir.path().join("back.glb");
        let pane = &mut h.state_mut().model_panes[0];
        let open = pane.open.as_ref().unwrap();
        let options = Options {
            format: Format::Glb,
            textures: false,
            ..Options::default()
        };
        let (out, _) = files(&open.models[0], &open.textures, &options, &[]).unwrap();
        std::fs::write(&glb, &out[0].bytes).unwrap();
        pane.start_import(&glb);
        assert!(pane.open.as_ref().unwrap().pending.is_some());
        h.run();
    }

    #[test]
    fn no_edit_while_an_import_waits() {
        let f = fixture();
        let mut h = scene(&f);
        pending_import(&mut h, &f);
        assert!(h.get_by_label("Show arm").accesskit_node().is_disabled());
        h.state_mut().model_panes[0].open.as_mut().unwrap().tab = Tab::Materials;
        h.run();
        assert!(
            h.query_all_by_label_contains("Save or let go of the mesh import first")
                .next()
                .is_some()
        );
        let pane = &mut h.state_mut().model_panes[0];
        pane.change(|e| e.shown.push(("arm".into(), false)));
        let open = pane.open.as_ref().unwrap();
        assert!(open.edits.is_empty(), "the change is refused");
        assert!(open.pending.is_some(), "the import still waits");
        assert!(matches!(open.status, Some(crate::state::Status::Error(_))));
    }

    #[test]
    fn meshes_hidden_in_the_view_say_so_in_the_tree_and_the_export() {
        let f = fixture();
        let mut h = scene(&f);
        h.state_mut().model_panes[0]
            .open
            .as_mut()
            .unwrap()
            .settings
            .hidden
            .insert(0);
        h.run();
        assert!(
            h.query_by_label("arm, skin_material (1), hidden in the view")
                .is_some()
        );
        h.get_by_label("File").click();
        h.run();
        assert!(
            h.query_all_by_label_contains("1 mesh hidden in the view stays out")
                .next()
                .is_some()
        );
    }

    #[test]
    fn material_lines_use_commas() {
        let f = fixture();
        let mut h = scene(&f);
        h.get_by_label("skin_material").click();
        h.run();
        assert!(h.query_by_label("Material skin_material").is_some());
        assert!(h.query_all_by_label_contains(" · ").next().is_none());
        h.get_by_label("Materials").click();
        h.run();
        assert!(h.query_all_by_label_contains(" · ").next().is_none());
    }

    #[test]
    fn the_status_shows_once() {
        let f = fixture();
        let mut h = scene(&f);
        h.state_mut().model_panes[0].open.as_mut().unwrap().status =
            Some(crate::state::Status::Info("Saved just now".into()));
        h.run();
        assert_eq!(h.query_all_by_label("Saved just now").count(), 1);
    }

    #[test]
    fn saved_pictures_leave_the_focus_out() {
        let f = fixture();
        let mut h = scene(&f);
        h.get_by_label("arm").click_accesskit();
        h.run();
        let open = open(&h);
        assert!(open.settings.focus.is_some());
        let still = open.still_settings();
        assert_eq!(still.focus, None);
        assert_eq!(still.skeleton, open.settings.skeleton);
    }

    #[test]
    fn the_skeleton_a_bone_turned_on_goes_off_with_it() {
        let f = fixture();
        let mut h = scene(&f);
        assert!(!open(&h).settings.skeleton);
        // the tree's bone, before the inspector's mesh of that name
        h.get_all_by_label("arm").next().unwrap().click_accesskit();
        h.run();
        assert!(open(&h).settings.skeleton);
        // the tree's bone, before the inspector's mesh of that name
        h.get_all_by_label("arm").next().unwrap().click_accesskit();
        h.run();
        assert!(!open(&h).settings.skeleton, "back as it was");
        // turned on by hand, it stays
        h.get_by_label("Bones").click();
        h.run();
        // the tree's bone, before the inspector's mesh of that name
        h.get_all_by_label("arm").next().unwrap().click_accesskit();
        h.run();
        h.get_by_label("skin_material").click();
        h.run();
        assert!(open(&h).settings.skeleton);
    }

    #[test]
    fn shaded_on_again_gives_back_the_shading() {
        use citrustool_model::render::Shading;
        let f = fixture();
        let mut h = scene(&f);
        h.state_mut().model_panes[0]
            .open
            .as_mut()
            .unwrap()
            .settings
            .shading = Shading::Normals;
        h.run();
        h.get_by_label("Shaded").click();
        h.run();
        assert_eq!(open(&h).settings.shading, Shading::Wireframe);
        h.get_by_label("Shaded").click();
        h.run();
        assert_eq!(open(&h).settings.shading, Shading::Normals);
    }

    #[test]
    fn meshes_of_one_name_share_one_checkbox() {
        let f = fixture();
        let mut h = scene(&f);
        {
            let open = h.state_mut().model_panes[0].open.as_mut().unwrap();
            std::sync::Arc::make_mut(&mut open.models[0]).meshes[1].name = "arm".into();
        }
        h.run();
        assert_eq!(h.query_all_by_label("Show arm").count(), 1);
        assert!(h.query_by_label("arm, skin_material (3)").is_some());
    }

    #[test]
    fn discard_and_another_file_let_go_of_the_edits() {
        let f = fixture();
        let other = f.dir.path().join("project/0000/romfs/Model/other.bcres");
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::write(&other, cgfx_model()).unwrap();
        let mut h = scene(&f);
        let path = f.dir.path().join("project").join(FILE);
        let before = std::fs::read(&path).unwrap();
        h.get_by_label("Show arm").click();
        h.run();
        h.get_by_label("Discard").click();
        h.run();
        let o = open(&h);
        assert!(o.edits.is_empty());
        assert!(o.models[0].meshes[0].visible, "shown again");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        // a change left when another file is chosen goes, and the file stays as it was
        h.get_by_label("Show arm").click();
        h.run();
        assert!(!open(&h).edits.is_empty());
        h.state_mut()
            .open_files(Some("0000/romfs/Model/other.bcres".into()));
        h.run();
        let o = open(&h);
        assert_eq!(o.path, "0000/romfs/Model/other.bcres");
        assert!(o.edits.is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn rotation_shows_in_degrees() {
        use std::f32::consts::{FRAC_PI_2, PI};
        let f = fixture();
        let mut h = scene(&f);
        {
            let open = h.state_mut().model_panes[0].open.as_mut().unwrap();
            std::sync::Arc::make_mut(&mut open.models[0]).bones[1].rotation = [FRAC_PI_2, 0.0, PI];
        }
        h.get_all_by_label("arm").next().unwrap().click_accesskit();
        h.run();
        assert!(h.query_by_label("90.0°, 0.0°, 180.0°").is_some());
    }

    #[test]
    fn reading_again_finds_the_chosen_part_by_name() {
        let f = fixture();
        let mut h = scene(&f);
        h.get_by_label("arm").click_accesskit();
        h.run();
        let open = h.state_mut().model_panes[0].open.as_mut().unwrap();
        let name = open.part_name();
        // the file came back with its bones the other way round
        let model = std::sync::Arc::make_mut(&mut open.models[0]);
        model.bones.reverse();
        open.find_part(name);
        assert_eq!(open.chosen, Some(Part::Bone(0)));
        assert_eq!(open.settings.focus, Some(Focus::Bone(0)));
        let name = open.part_name();
        std::sync::Arc::make_mut(&mut open.models[0]).bones[0].name = "gone".into();
        open.find_part(name);
        assert_eq!(open.chosen, None);
        assert_eq!(open.settings.focus, None);
    }

    /// The Scene tab at 1440 × 900 dark, the arm bone chosen, to `$CITRUSTOOL_PNG_DIR` (needs a
    /// GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_scene_tab() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        let path = f.dir.path().join("project").join(FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, cgfx_model()).unwrap();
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
        expert(&mut h);
        h.get_by_label("arm").click_accesskit();
        h.run();
        h.render()
            .unwrap()
            .save(dir.join("stage7-model-scene.png"))
            .unwrap();
    }
}
