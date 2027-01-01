//! The expert view of a model file, in four tabs. Scene: the file's contents as a tree, the view
//! with its switches and view settings, and the inspector of the bone, mesh or material chosen.
//! Materials: each material's combiner, colours, maps, lighting and drawing, the colours and
//! texture transforms editable, beside the view pointed at it and the chosen map's UV layout.
//! Animation curves: the animations and their tracks by target, the chosen tracks' curves with
//! the playhead and one track's keys, the animation's facts and the view at the frame. File: the
//! file's sections and header, writing back with a mesh from an editor, the exports, the files
//! that use it and the bytes it starts with.

use eframe::egui::{self, FontFamily, RichText, TextureOptions, Ui};

use super::expert::tab_bar;
use super::expert::{bytes_text, hex_lines};
use super::model::{
    bytes, combo, fit, group, slider, slider_of, status_line, target_box, transport, view,
};
use super::texture_expert::{facts, heading};
use crate::icons::Icon;
use crate::model::{
    ALL_MODELS, AnimationExport, CURVE_POINTS, LISTED, ModelPane, OpenModel, Part, Tab,
};
use crate::scheme::Roles;
use crate::theme::MEDIUM;
use crate::widgets;
use citrustool::front::model::{map_line, material_line, missing_textures, stage_line};
use citrustool::front::text::count;
use citrustool_model::anim::Interpolation;
use citrustool_model::export::{AlphaOut, Format, Target, Up};
use citrustool_model::inspect::{self, Track, TrackCurve, TrackTarget};
use citrustool_model::patch::{ColorEdit, ColorSlot, Edits, MapEdit};
use citrustool_model::render::{
    AlphaMode, Background, Channel, Culling, Filter, Projection, Shading, Viewpoint, uv_layout,
};
use citrustool_model::scene::{AlphaTest, Combine, Cull, LightTable, Material, Model, Source};

/// The tree's width in the Scene tab.
const TREE: f32 = 260.0;
/// The inspector's width in the Scene tab.
const INSPECTOR: f32 = 300.0;
/// The room the view needs; a smaller window scrolls it.
const MIN: egui::Vec2 = egui::vec2(860.0, 480.0);

/// The expert view's content, drawn in the file view's middle. With `threads`, pictures are
/// drawn off the UI thread.
pub(super) fn expert(ui: &mut Ui, roles: &Roles, pane: &mut ModelPane, threads: bool) {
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
    let mut min = MIN;
    if open.tab == Tab::Scene {
        // what is above and under the view is measured, so the view keeps its least height
        let rest = ui.data(|d| d.get_temp::<f32>(scene_rest())).unwrap_or(0.0);
        let settings = if open.view_settings { SETTINGS } else { 0.0 };
        min.y = min.y.max(HEAD + rest + SCENE_VIEW + settings);
    }
    super::at_least(ui, "model-expert", min, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(&name)
                    .family(FontFamily::Name(MEDIUM.into()))
                    .size(18.0),
            );
            ui.label(
                RichText::new(count(models, "model", "models")).color(roles.on_surface_variant),
            );
        });
        let Some(open) = pane.open.as_mut() else {
            return;
        };
        let tabs = Tab::ALL.map(|t| (t, t.label()));
        if let Some(tab) = tab_bar(ui, &tabs, open.tab) {
            open.tab = tab;
        }
        ui.add_space(6.0);
        let tab = open.tab;
        if tab != Tab::Curves {
            // an arrow walk is read only where its list is: away from it, what plays keeps playing
            open.player.walk = None;
        }
        match tab {
            Tab::Scene => scene(ui, roles, pane, &model, threads),
            Tab::Materials => materials(ui, roles, pane, &model, threads),
            Tab::Curves => curves(ui, roles, pane, threads),
            Tab::File => file(ui, roles, pane, &model, threads),
        }
    });
}

/// The name, the tabs and the card's margins over a tab's content.
const HEAD: f32 = 110.0;
/// The least the Scene tab's view is high, and its settings folded out.
const SCENE_VIEW: f32 = 184.0;
const SETTINGS: f32 = 170.0;

/// Where the Scene tab keeps how high what is around its view was.
fn scene_rest() -> egui::Id {
    egui::Id::unique("model-scene-rest")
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

fn scene(ui: &mut Ui, roles: &Roles, pane: &mut ModelPane, model: &Model, threads: bool) {
    super::model::notes_line(ui, roles, model);
    let r = crate::look::of(ui).roles;
    let total = ui.available_width();
    let (left, right) = (TREE.min(total * 0.24), INSPECTOR.min(total * 0.28));
    let middle = total - left - right - 2.0 * crate::look::SIZE.gap;
    let cards = [
        (r.surface_container_low, left),
        (r.surface_container_lowest, middle),
        (r.surface_container, 0.0),
    ];
    let mut act = SceneAction::default();
    super::columns(
        ui,
        ui.available_height(),
        cards,
        |ui, column| match column {
            0 => scroll(ui, "model-scene-tree", |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                if let Some(open) = pane.open.as_mut() {
                    tree(ui, roles, open, model, &mut act);
                }
            }),
            1 => scene_middle(ui, roles, pane, model, threads, &mut act),
            _ => scroll(ui, "model-inspector", |ui| {
                if let Some(open) = pane.open.as_mut() {
                    inspector(ui, roles, open, model);
                }
            }),
        },
    );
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

/// A card's content, which scrolls; its scroll bar lies beside the content.
fn scroll(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    egui::ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(ui.available_width() - crate::theme::SCROLL_GUTTER);
            add(ui);
        });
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
fn tree(ui: &mut Ui, roles: &Roles, open: &mut OpenModel, model: &Model, act: &mut SceneAction) {
    let t = crate::look::of(ui);
    let joined = model.name == ALL_MODELS;
    branch(ui, "models", "Models", open.models.len(), true, |ui| {
        for (i, m) in open.models.iter().enumerate() {
            if widgets::dense_row(ui, &t, &m.name, None, i == open.selected).clicked()
                && i != open.selected
            {
                act.model = Some(i);
            }
        }
    });
    if joined {
        ui.add(
            egui::Label::new(
                RichText::new("All models shows every model's parts together, bones and materials one model after the other. It is only a view: choose one model to change what shows.")
                    .small()
                    .color(roles.on_surface_variant),
            )
            .wrap(),
        );
    }
    branch(ui, "meshes", "Meshes", model.meshes.len(), true, |ui| {
        let waiting = open.pending.is_some();
        let editable = !joined && !waiting && !open.materials_unread && !open.visibility_unread;
        let why = if open.materials_unread {
            open.fixed()
        } else if open.visibility_unread {
            crate::model::NO_VISIBILITY
        } else if joined {
            "All models is only a view: choose one model to change it"
        } else {
            crate::model::PENDING
        };
        for (i, mesh) in model.meshes.iter().enumerate() {
            ui.horizontal(|ui| {
                // a change is by name: the first mesh of a name carries it for all of them
                let first = model.meshes.iter().position(|m| m.name == mesh.name) == Some(i);
                if first {
                    // shown when any of them shows, as the Edit tab had it
                    let mut shown = model
                        .meshes
                        .iter()
                        .any(|m| m.name == mesh.name && m.visible);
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
                    // a BCH mesh whose bit is not read cannot be shown or hidden
                    let unbitted = open
                        .without_bit
                        .iter()
                        .find(|(name, _)| *name == model.name)
                        .is_some_and(|(_, v)| {
                            model
                                .meshes
                                .iter()
                                .enumerate()
                                .any(|(j, m)| m.name == mesh.name && v.contains(&j))
                        });
                    let (editable, why) = if unbitted && editable {
                        (false, "its visibility bit is not read")
                    } else {
                        (editable, why)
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
                if widgets::dense_row(ui, &t, &text, None, chosen).clicked() {
                    act.part = Some((!chosen).then_some(Part::Mesh(i)));
                }
            });
        }
        if !open.edits.is_empty() {
            ui.horizontal_wrapped(|ui| {
                act.save = ui
                    .add(widgets::filled(&t, "Save to project").icon(Icon::Save))
                    .clicked();
                act.discard = ui.add(widgets::text(&t, "Discard")).clicked();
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
                if widgets::dense_row(ui, &t, &m.name, None, chosen)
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
                ui.label(RichText::new(format!("{name}, found nowhere")).color(roles.warning))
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
            if widgets::dense_row(ui, &t, "Bind pose", None, player.chosen.is_none()).clicked() {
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
                if widgets::dense_row(ui, &t, &text, None, player.chosen == Some(i)).clicked() {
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
                    .color(roles.on_surface_variant),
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
        if widgets::dense_row(ui, &t, "The viewer's", None, current.is_none()).clicked() {
            act.lights = Some(None);
        }
        for (i, set) in open.light_sets.iter().enumerate().take(LISTED) {
            let on = current == Some(set.file.as_str());
            if widgets::dense_row(ui, &t, &short(&set.file), None, on).clicked() {
                act.lights = Some(Some(i));
            }
        }
    });
    branch(ui, "cameras", "Cameras", open.cameras.len(), false, |ui| {
        if widgets::dense_row(ui, &t, "Free", None, open.file_camera.is_none()).clicked() {
            act.camera = Some(None);
        }
        for (i, c) in open.cameras.iter().enumerate().take(LISTED) {
            let text = format!("{}, {}", c.name, short(&c.file));
            if widgets::dense_row(ui, &t, &text, None, open.file_camera == Some(i)).clicked() {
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
    // walked with a stack, not by recursion: a crafted file may chain thousands of bones
    let mut stack: Vec<(usize, usize)> = roots.into_iter().rev().map(|r| (r, 0)).collect();
    while let Some((i, depth)) = stack.pop() {
        if std::mem::replace(&mut reached[i], true) {
            continue;
        }
        if bone_line(ui, open, model, &children[i], i, depth, act) {
            stack.extend(children[i].iter().rev().map(|&c| (c, depth + 1)));
        } else {
            // folded: what hangs on it is reached, only not drawn
            let mut hidden = children[i].clone();
            while let Some(c) = hidden.pop() {
                if !std::mem::replace(&mut reached[c], true) {
                    hidden.extend_from_slice(&children[c]);
                }
            }
        }
    }
    // a parent that loops back is no root: such bones are listed after, flat
    for i in (0..n).filter(|&i| !reached[i]) {
        bone_button(ui, open, model, i, act);
    }
}

/// The room a bone's fold button and name keep beside its indent.
const BONE_ROOM: f32 = 120.0;

/// How far a bone's line is indented in `width`: a step per level, smaller the deeper it is, up
/// to half the width.
fn bone_indent(step: f32, depth: usize, width: f32) -> f32 {
    let most = (width - BONE_ROOM).clamp(0.0, width * 0.5);
    if most == 0.0 {
        return 0.0;
    }
    (most * (1.0 - (-step * depth as f32 / most).exp())).round()
}

/// One bone's line, indented by its depth, with a fold button when bones hang on it; true when
/// it is folded open.
fn bone_line(
    ui: &mut Ui,
    open: &OpenModel,
    model: &Model,
    children: &[usize],
    i: usize,
    depth: usize,
    act: &mut SceneAction,
) -> bool {
    let indent = ui.spacing().indent;
    let id = ui.make_persistent_id(("model-bone", i));
    let mut state =
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true);
    ui.horizontal(|ui| {
        ui.add_space(bone_indent(indent, depth, ui.available_width()));
        if children.is_empty() {
            // where a branch's fold button would be
            ui.add_space(indent);
        } else {
            let spacing = ui.spacing().item_spacing;
            ui.spacing_mut().item_spacing.x = 0.0;
            let toggle = state.show_toggle_button(ui, egui::collapsing_header::paint_default_icon);
            let name = format!("Fold {}", model.bones[i].name);
            toggle.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
            ui.spacing_mut().item_spacing = spacing;
        }
        bone_button(ui, open, model, i, act);
    });
    state.store(ui.ctx());
    !children.is_empty() && state.is_open()
}

fn bone_button(ui: &mut Ui, open: &OpenModel, model: &Model, i: usize, act: &mut SceneAction) {
    let t = crate::look::of(ui);
    let chosen = open.chosen == Some(Part::Bone(i));
    if widgets::dense_row(ui, &t, &model.bones[i].name, None, chosen)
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
fn inspector(ui: &mut Ui, roles: &Roles, open: &mut OpenModel, model: &Model) {
    let t = crate::look::of(ui);
    let joined = model.name == ALL_MODELS;
    match open.chosen {
        Some(Part::Bone(b)) if b < model.bones.len() => {
            let bone = &model.bones[b];
            heading(ui, &format!("Bone {}", bone.name));
            group(ui, "Transform");
            let degrees = bone.rotation.map(f32::to_degrees);
            facts(
                ui,
                roles,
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
                roles,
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
                    .color(roles.on_surface_variant),
                );
            }
            group(ui, "Influences");
            let found = open.influences(b).to_vec();
            if found.is_empty() {
                ui.label(
                    RichText::new("No mesh gives this bone weight.")
                        .color(roles.on_surface_variant),
                );
            } else {
                egui::Grid::new("model-bone-influences")
                    .num_columns(2)
                    .spacing([12.0, 4.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("Mesh").color(roles.on_surface_variant));
                        ui.label(RichText::new("Vertices").color(roles.on_surface_variant));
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
                roles,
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
                        .add(widgets::chip(&t, "Only this"))
                        .on_hover_text("Show only this mesh in the view")
                        .clicked()
                {
                    open.settings.hidden = (0..model.meshes.len()).filter(|&i| i != m).collect();
                }
                if ui
                    .add(widgets::chip(&t, "Every mesh"))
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
                        .color(roles.on_surface_variant),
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
                roles,
                "model-material-facts",
                &[("Meshes", meshes.join(", "))],
            );
            ui.add_space(6.0);
            if ui
                .add(widgets::chip(&t, "Open in Materials"))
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
                .color(roles.on_surface_variant),
            );
        }
    }
}

/// The toolbar, the switches, the view, its facts and the view settings folded out under it.
fn scene_middle(
    ui: &mut Ui,
    roles: &Roles,
    pane: &mut ModelPane,
    model: &Model,
    threads: bool,
    act: &mut SceneAction,
) {
    let t = crate::look::of(ui);
    ui.spacing_mut().item_spacing.y = 4.0;
    let top = ui.cursor().top();
    toolbar(ui, roles, pane);
    let Some(open) = pane.open.as_ref() else {
        return;
    };
    let unfolded = open.view_settings;
    // the facts, the status and the fold's button under the view
    let below = 36.0 + if open.status.is_some() { 28.0 } else { 0.0 };
    let rest = ui.cursor().top() - top + below;
    if ui.data(|d| d.get_temp::<f32>(scene_rest())) != Some(rest) {
        ui.data_mut(|d| d.insert_temp(scene_rest(), rest));
        ui.ctx().request_repaint();
    }
    let left = (ui.available_height() - below).max(80.0);
    let height = if unfolded {
        (left * 0.5).max(left - 260.0)
    } else {
        left
    };
    view(ui, pane, threads, height);
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let (word, icon) = if unfolded {
        ("Close view settings", Icon::ArrowDropUp)
    } else {
        ("View settings", Icon::ArrowDropDown)
    };
    ui.horizontal(|ui| {
        if ui
            .add(widgets::chip(&t, word).icon(icon))
            .on_hover_text(
                "Shading, overlays, light, cameras, projection, texture filter and the picture",
            )
            .clicked()
        {
            open.view_settings = !unfolded;
            if !unfolded {
                ui.data_mut(|d| d.insert_temp(unfolding(), UNFOLD));
            }
        }
        let facts = RichText::new(scene_facts(open, model)).color(roles.on_surface_variant);
        ui.add(egui::Label::new(facts).truncate());
    });
    status_line(ui, roles, &open.status);
    if unfolded {
        // just folded out: in view, once the pane has made room for them
        let frames = ui.data(|d| d.get_temp::<u8>(unfolding())).unwrap_or(0);
        if frames > 0 {
            let room = ui.available_rect_before_wrap();
            ui.scroll_to_rect_animation(room, None, egui::style::ScrollAnimation::none());
            ui.data_mut(|d| d.insert_temp(unfolding(), frames - 1));
            ui.ctx().request_repaint();
        }
        scroll(ui, "model-view-settings", |ui| {
            view_settings(ui, roles, open, model, act)
        });
    }
}

/// How many frames the view settings just folded out are still scrolled to.
fn unfolding() -> egui::Id {
    egui::Id::unique("model-view-unfolding")
}
const UNFOLD: u8 = 2;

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
fn switches(ui: &mut Ui, open: &mut OpenModel) {
    let t = crate::look::of(ui);
    let s = &mut open.settings;
    let shaded = s.shading != Shading::Wireframe;
    if ui
        .add(widgets::filter_chip(&t, "Shaded", shaded))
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
    if ui
        .add(widgets::filter_chip(&t, "Wire", s.wireframe))
        .on_hover_text("The wireframe over the model")
        .clicked()
    {
        s.wireframe = !s.wireframe;
    }
    if ui
        .add(widgets::filter_chip(&t, "Bones", s.skeleton))
        .on_hover_text("The skeleton over the model")
        .clicked()
    {
        s.skeleton = !s.skeleton;
        open.skeleton_by_focus = false;
    }
    if ui
        .add(widgets::filter_chip(&t, "Normals", s.normals))
        .on_hover_text("Each vertex's normal as a short line")
        .clicked()
    {
        s.normals = !s.normals;
    }
}

/// Today's View and Light settings, and which meshes the view shows.
fn view_settings(
    ui: &mut Ui,
    roles: &Roles,
    open: &mut OpenModel,
    model: &Model,
    act: &mut SceneAction,
) {
    let t = crate::look::of(ui);
    group(ui, "Meshes in view");
    ui.horizontal_wrapped(|ui| {
        if ui
            .add(widgets::chip(&t, "Show every mesh"))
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
    view_tab(ui, open, model);
    if let Some(choice) = light_tab(ui, roles, open) {
        act.lights = Some(choice);
    }
}

/// The file's cameras, or the free one; what was chosen, `Some(None)` for the free one.
fn cameras_box(ui: &mut Ui, open: &OpenModel) -> Option<Option<usize>> {
    let t = crate::look::of(ui);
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
    super::editor::field_row(ui, |ui| {
        let label = ui.label("Camera");
        widgets::select(ui, &t, "model-camera", &shown, 160.0, |ui| {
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

/// The Materials tab's list of materials, its width.
const LIST: f32 = 220.0;
/// The Materials tab's preview, its width.
const PREVIEW: f32 = 340.0;

/// The Materials tab's middle, the least it is given while the others shrink.
const MIDDLE: f32 = 120.0;

/// The list's, the middle's and the preview's widths in `total`: on a narrow window the preview
/// gives way first, then the list, so the three never take more than there is.
fn material_widths(total: f32, gap: f32) -> [f32; 3] {
    let room = (total - gap * 2.0).max(0.0);
    let left = LIST.min(total * 0.2);
    let right = PREVIEW
        .min(total * 0.3)
        .min((room - left - MIDDLE).max(0.0));
    let left = left.min((room - right - MIDDLE).max(0.0));
    [left, (room - left - right).max(0.0), right]
}

/// The model's materials on the left, the chosen one's combiner, colours, maps, lighting and
/// drawing in the middle, the view pointed at it and the map chosen on the right.
fn materials(ui: &mut Ui, roles: &Roles, pane: &mut ModelPane, model: &Model, threads: bool) {
    let r = crate::look::of(ui).roles;
    let height = ui.available_height();
    let [left, middle, _] = material_widths(ui.available_width(), crate::look::SIZE.gap);
    let mut out = EditAction::default();
    let mut choose = None;
    // the material shown has its map on the right; the scene's choice stays as it is
    if let Some(open) = pane.open.as_mut()
        && let Some(m) = chosen_material(open, model)
        && open.map.is_none_or(|(i, _)| i != m)
    {
        let unit = model.materials[m].maps.iter().position(Option::is_some);
        open.map = unit.map(|u| (m, u));
        if open.map_picture.is_some() {
            open.map_picture = None;
        }
    }
    let cards = [
        (r.surface_container_low, left),
        (r.surface_container_lowest, middle),
        (r.surface_container, 0.0),
    ];
    super::columns(ui, height, cards, |ui, column| match column {
        0 => scroll(ui, "model-material-list", |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            if let Some(open) = pane.open.as_ref() {
                choose = material_list(ui, roles, open, model);
            }
        }),
        1 => scroll(ui, "model-material", |ui| {
            if let Some(open) = pane.open.as_mut() {
                out = material_middle(ui, roles, open, model);
            }
        }),
        _ => {
            view(ui, pane, threads, (ui.available_height() * 0.48).max(120.0));
            scroll(ui, "model-material-map", |ui| {
                if let Some(open) = pane.open.as_mut() {
                    map_picture(ui, roles, open, model);
                }
            });
        }
    });
    if let Some(m) = choose
        && let Some(open) = pane.open.as_mut()
    {
        open.choose_part(Some(Part::Material(m)));
    }
    apply(pane, out, threads);
}

/// The material the tab shows (see [`OpenModel::shown_material`]), if `model` has it.
fn chosen_material(open: &OpenModel, model: &Model) -> Option<usize> {
    open.shown_material().filter(|&m| m < model.materials.len())
}

/// Each material with how many of its stages do something; the one clicked.
fn material_list(ui: &mut Ui, roles: &Roles, open: &OpenModel, model: &Model) -> Option<usize> {
    let t = crate::look::of(ui);
    let mut choose = None;
    heading(ui, &format!("Materials of {}", model.name));
    let chosen = chosen_material(open, model);
    for (i, m) in model.materials.iter().enumerate() {
        let used = m.stages.iter().filter(|s| stage_does_something(s)).count();
        let stages = count(used, "stage", "stages");
        if widgets::dense_row(ui, &t, &m.name, None, chosen == Some(i))
            .on_hover_text("Show this material and point the view at its meshes")
            .clicked()
        {
            choose = Some(i);
        }
        ui.indent(("model-material-stages", i), |ui| {
            ui.label(
                RichText::new(stages)
                    .small()
                    .color(roles.on_surface_variant),
            );
        });
    }
    choose
}

/// The chosen material's values, the colours and transforms editable; what was asked for.
fn material_middle(ui: &mut Ui, roles: &Roles, open: &mut OpenModel, model: &Model) -> EditAction {
    let mut out = EditAction::default();
    let joined = model.name == ALL_MODELS;
    let waiting = open.pending.is_some();
    if joined {
        ui.label(
            RichText::new("All models is only a view: choose one model to change it.")
                .color(roles.warning),
        );
    } else if waiting {
        ui.label(RichText::new(crate::model::PENDING).color(roles.warning));
    }
    let Some(i) = chosen_material(open, model) else {
        ui.label(
            RichText::new("Choose a material on the left to see and change its values here.")
                .color(roles.on_surface_variant),
        );
        if !joined {
            save_row(ui, roles, open, &mut out);
        }
        return out;
    };
    let m = &model.materials[i];
    heading(ui, &format!("Material {}", m.name));
    ui.add(
        egui::Label::new(
            RichText::new(commas(material_line(m)))
                .small()
                .color(roles.on_surface_variant),
        )
        .wrap(),
    );
    if !joined && !waiting {
        ui.add(
            egui::Label::new(
                RichText::new(
                    "Changes show at once and stay out of the project until saved. A material animation overrides them while it plays.",
                )
                .small()
                .color(roles.on_surface_variant),
            )
            .wrap(),
        );
    }
    let editable = !joined && !waiting && !open.materials_unread;
    if open.materials_unread {
        ui.label(RichText::new(open.fixed()).color(roles.on_surface_variant));
    }
    group(ui, &format!("Texture combiner, {}", m.name));
    let cache = material_cache(open, model, i);
    combiner_table(ui, roles, m, &cache.rows);
    group(ui, "Colours");
    let bch = open.bch;
    ui.add_enabled_ui(editable, |ui| colours(ui, i, m, bch, &mut out));
    group(ui, "Texture maps");
    texture_maps(ui, roles, open, model, i, editable, &mut out);
    group(ui, "Fragment lighting");
    if open.bch {
        // its tables are read, how a material uses them is not
        ui.label(RichText::new("Not read yet").color(roles.on_surface_variant));
    } else {
        lighting(ui, roles, open, m, &cache.plots);
    }
    group(ui, "Drawing");
    let blend = if m.blend.enabled {
        format!("{:?} + {:?}", m.blend.src, m.blend.dst)
    } else {
        "opaque, no blending".to_string()
    };
    facts(
        ui,
        roles,
        "model-material-drawing",
        &[
            ("Blend", blend),
            ("Alpha test", alpha_word(m.alpha_test)),
            ("Cull", cull_word(m.cull).to_string()),
            (
                "Depth",
                format!("test {}, write {}", yes(m.depth_test), yes(m.depth_write)),
            ),
            (
                "Shader",
                format!(
                    "not named in the material, {} in this file",
                    count(open.shaders, "program", "programs")
                ),
            ),
        ],
    );
    ui.add_space(8.0);
    if !joined {
        save_row(ui, roles, open, &mut out);
    }
    out
}

fn yes(on: bool) -> &'static str {
    if on { "yes" } else { "no" }
}

fn cull_word(cull: Cull) -> &'static str {
    match cull {
        Cull::Never => "none, both sides drawn",
        Cull::Front => "front faces",
        Cull::Back => "back faces",
        Cull::Always => "all faces",
    }
}

/// A combiner operation, with its scale when it is not 1.
fn combine_word(c: Combine, scale: f32) -> String {
    let word = match c {
        Combine::Replace => "Replace",
        Combine::Modulate => "Modulate",
        Combine::Add => "Add",
        Combine::AddSigned => "Add signed",
        Combine::Interpolate => "Interpolate",
        Combine::Subtract => "Subtract",
        Combine::Dot3Rgb => "Dot3 RGB",
        Combine::Dot3Rgba => "Dot3 RGBA",
        Combine::MultAdd => "Multiply add",
        Combine::AddMult => "Add multiply",
    };
    if scale == 1.0 {
        word.to_string()
    } else {
        format!("{word} ×{scale}")
    }
}

/// Where a stage takes a value from; a constant by the material's colour it is.
fn source_word(s: Source, constant: usize) -> String {
    match s {
        Source::Primary => "Primary colour".into(),
        Source::FragmentPrimary => "Fragment light".into(),
        Source::FragmentSecondary => "Fragment specular".into(),
        Source::Texture(n) => format!("Texture {n}"),
        Source::PreviousBuffer => "Buffer".into(),
        Source::Constant => match constant {
            0..=5 => format!("Constant {constant}"),
            6 => "Emission".into(),
            7 => "Ambient".into(),
            8 => "Diffuse".into(),
            9 => "Specular 0".into(),
            _ => "Specular 1".into(),
        },
        Source::Previous => "Previous".into(),
    }
}

/// The chosen material's combiner rows and light table lines, worked out again only when the
/// material, its stages or tables, or the light tables read change.
fn material_cache(open: &mut OpenModel, model: &Model, i: usize) -> crate::model::MaterialCache {
    let m = &model.materials[i];
    let fresh = |c: &&crate::model::MaterialCache| {
        let (place, stages, tables, reads) = &c.key;
        (*place, *stages, *reads) == (i, m.stages, open.reads) && *tables == m.tables
    };
    if let Some(cache) = open.material_cache.as_ref().filter(fresh) {
        return cache.clone();
    }
    // only a miss copies the tables into the key
    let key = (i, m.stages, m.tables.clone(), open.reads);
    let plots = light_tables(m)
        .into_iter()
        .map(|(_, t)| {
            let line = open.textures.luts.get(&t.key).map(|lut| {
                let last = lut.values.len().saturating_sub(1).max(1) as f32;
                lut.values
                    .iter()
                    .enumerate()
                    .map(|(x, v)| [x as f32 / last, v.clamp(0.0, 1.0)])
                    .collect()
            });
            (t.key.clone(), line)
        })
        .collect();
    let cache = crate::model::MaterialCache {
        key,
        rows: std::sync::Arc::new(combiner_rows(m)),
        plots: std::sync::Arc::new(plots),
    };
    open.material_cache = Some(cache.clone());
    cache
}

/// How many of its three sources an operation reads.
fn used(c: Combine) -> usize {
    match c {
        Combine::Replace => 1,
        Combine::Interpolate | Combine::MultAdd | Combine::AddMult => 3,
        _ => 2,
    }
}

/// The constants (0 to 5) a working stage reads, each with its colour, in order.
fn constants_read(m: &Material) -> Vec<(usize, [f32; 4])> {
    let mut out: Vec<(usize, [f32; 4])> = Vec::new();
    for s in m.stages.iter().filter(|s| stage_does_something(s)) {
        let reads = s.color_sources[..used(s.color_combine)].contains(&Source::Constant)
            || s.alpha_sources[..used(s.alpha_combine)].contains(&Source::Constant);
        if reads && s.constant_source < 6 && !out.iter().any(|(n, _)| *n == s.constant_source) {
            out.push((s.constant_source, s.constant));
        }
    }
    out.sort_by_key(|(n, _)| *n);
    out
}

/// The combiner table's rows: stage, sources A to C (of the colour), colour op and alpha op; a
/// stage that hands on what it gets is "pass".
fn combiner_rows(m: &Material) -> Vec<[String; 6]> {
    m.stages
        .iter()
        .enumerate()
        .map(|(n, s)| {
            if !stage_does_something(s) {
                let none = || "-".to_string();
                return [
                    n.to_string(),
                    none(),
                    none(),
                    none(),
                    "pass".into(),
                    "pass".into(),
                ];
            }
            let used = used(s.color_combine);
            let source = |i: usize| {
                if i < used {
                    source_word(s.color_sources[i], s.constant_source)
                } else {
                    "-".to_string()
                }
            };
            [
                n.to_string(),
                source(0),
                source(1),
                source(2),
                combine_word(s.color_combine, s.color_scale),
                combine_word(s.alpha_combine, s.alpha_scale),
            ]
        })
        .collect()
}

fn combiner_table(ui: &mut Ui, roles: &Roles, m: &Material, rows: &[[String; 6]]) {
    // a narrow card scrolls the table sideways
    egui::ScrollArea::horizontal()
        .id_salt("model-combiner-scroll")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            egui::Grid::new("model-combiner")
                .num_columns(6)
                .spacing([12.0, 4.0])
                .striped(true)
                .show(ui, |ui| {
                    for head in [
                        "Stage",
                        "Source A",
                        "Source B",
                        "Source C",
                        "Colour op",
                        "Alpha op",
                    ] {
                        ui.label(RichText::new(head).color(roles.on_surface_variant));
                    }
                    ui.end_row();
                    for (n, row) in rows.iter().enumerate() {
                        let idle = !stage_does_something(&m.stages[n]);
                        for (c, cell) in row.iter().enumerate() {
                            let text = if idle {
                                RichText::new(cell).color(roles.on_surface_variant)
                            } else {
                                RichText::new(cell)
                            };
                            let response = ui.label(text);
                            if c == 0 && !idle {
                                response.on_hover_text(commas(stage_line(n, &m.stages[n])));
                            }
                        }
                        ui.end_row();
                    }
                });
        });
}

/// A colour as hex: six digits, eight when it is not opaque.
fn hex(rgba: [f32; 4]) -> String {
    let b = rgba.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    if b[3] == 255 {
        format!("#{:02X}{:02X}{:02X}", b[0], b[1], b[2])
    } else {
        format!("#{:02X}{:02X}{:02X}{:02X}", b[0], b[1], b[2], b[3])
    }
}

/// Hex as typed, with or without "#": six digits keep `alpha`, eight bring their own.
fn parse_hex(text: &str, alpha: f32) -> Option<[f32; 4]> {
    let digits = text.trim().trim_start_matches('#');
    if !(digits.len() == 6 || digits.len() == 8) || !digits.is_ascii() {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).ok();
    let v = |i: usize| byte(i).map(|b| f32::from(b) / 255.0);
    Some([
        v(0)?,
        v(2)?,
        v(4)?,
        if digits.len() == 8 { v(6)? } else { alpha },
    ])
}

/// The width of a colour's hex field.
const HEX: f32 = 112.0;

/// The material's colours, each a swatch with its hex beside it, both editable; `place` is the
/// material's index, which keeps the hex typed apart from a material of the same name. A BCH
/// (`bch`) adds its blend colour.
fn colours(ui: &mut Ui, place: usize, m: &Material, bch: bool, out: &mut EditAction) {
    let mut slots = vec![
        ("Diffuse".to_string(), ColorSlot::Diffuse, m.diffuse),
        ("Ambient".to_string(), ColorSlot::Ambient, m.ambient),
        ("Specular 0".to_string(), ColorSlot::Specular0, m.specular),
        ("Specular 1".to_string(), ColorSlot::Specular1, m.specular2),
    ];
    for (n, rgba) in constants_read(m) {
        slots.push((format!("Constant {n}"), ColorSlot::Constant(n as u8), rgba));
    }
    slots.push(("Emission".to_string(), ColorSlot::Emission, m.emission));
    // a BCH's blend colour is written (material +132 and 0x103); a CGFX's is not yet
    if bch {
        slots.push(("Blend".to_string(), ColorSlot::Blend, m.blend.color));
    }
    let enabled = ui.is_enabled();
    egui::Grid::new("model-colours")
        .num_columns(3)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            for (label, slot, rgba) in slots {
                let mut picked = rgba;
                let mut new = None;
                if ui
                    .color_edit_button_rgba_unmultiplied(&mut picked)
                    .on_hover_text(&label)
                    .changed()
                {
                    new = Some(picked);
                }
                let id = egui::Id::unique(("model-hex", place, &label));
                let shown = hex(rgba);
                let mut text = ui
                    .data(|d| d.get_temp::<String>(id))
                    .unwrap_or_else(|| shown.clone());
                let name = format!("{label}, hex");
                let response = ui.add(super::text_input(
                    egui::TextEdit::singleline(&mut text)
                        .font(egui::TextStyle::Monospace)
                        .min_size(egui::vec2(HEX, 0.0))
                        .desired_width(HEX),
                ));
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::accesskit::Role::TextInput, enabled, &name)
                });
                let mut wrong = false;
                if response.changed() {
                    match parse_hex(&text, rgba[3]) {
                        Some(c) => new = Some(c),
                        None => wrong = true,
                    }
                    ui.data_mut(|d| d.insert_temp(id, text));
                } else if response.has_focus() {
                    wrong = parse_hex(&text, rgba[3]).is_none();
                } else {
                    ui.data_mut(|d| d.remove::<String>(id));
                }
                ui.horizontal(|ui| {
                    ui.label(label);
                    if wrong {
                        ui.label(RichText::new("Six or eight hex digits").small());
                    }
                });
                ui.end_row();
                if let Some(rgba) = new {
                    out.edits.colors.push(ColorEdit {
                        material: m.name.clone(),
                        slot,
                        rgba,
                    });
                }
            }
        });
}

/// Each texture unit's map: chosen for the picture on the right, its transform editable.
fn texture_maps(
    ui: &mut Ui,
    roles: &Roles,
    open: &mut OpenModel,
    model: &Model,
    i: usize,
    editable: bool,
    out: &mut EditAction,
) {
    let t = crate::look::of(ui);
    let m = &model.materials[i];
    let missing = missing_textures(model, &open.textures);
    if m.maps.iter().all(Option::is_none) {
        ui.label(RichText::new("No texture maps.").color(roles.on_surface_variant));
        return;
    }
    for (u, map) in m.maps.iter().enumerate() {
        let Some(map) = map else { continue };
        let selected = open.map == Some((i, u));
        let found = !missing.contains(&map.texture);
        let mut line = format!("Unit {u}: {}", commas(map_line(map)));
        if !found {
            line.push_str(", not in the project");
        }
        let ink = (!found).then_some(roles.warning);
        let response = widgets::dense_row(ui, &t, &line, ink, selected);
        let response = if found {
            response.on_hover_text("Show this map with its UV layout")
        } else {
            response.on_hover_text("Found nowhere in the project: the game may fill it at runtime")
        };
        if response.clicked() {
            open.map = Some((i, u));
            open.map_picture = None;
        }
        if !found
            && let Some((_, other, file)) = open.similar.iter().find(|(n, _, _)| *n == map.texture)
        {
            ui.label(
                RichText::new(format!(
                    "Nearest name: {other}, in {}.",
                    file.rsplit('/').next().unwrap_or(file)
                ))
                .small()
                .color(roles.warning),
            );
        }
        let (mut scale, mut rotation, mut translation) = (map.scale, map.rotation, map.translation);
        let mut changed = false;
        ui.add_enabled_ui(editable, |ui| {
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
                        .add(super::number_input(egui::DragValue::new(value).speed(0.01)))
                        .labelled_by(label.id)
                        .changed();
                }
            });
        });
        if changed {
            out.edits.maps.push(MapEdit {
                material: m.name.clone(),
                unit: u,
                scale,
                rotation,
                translation,
            });
        }
    }
}

/// The material's fragment light tables by the names the game's tools give them.
fn light_tables(m: &Material) -> Vec<(&'static str, &LightTable)> {
    let t = &m.tables;
    let named = [
        ("D0", &t.distribution0),
        ("D1", &t.distribution1),
        ("RR", &t.reflection[0]),
        ("RG", &t.reflection[1]),
        ("RB", &t.reflection[2]),
        ("FR", &t.fresnel),
    ];
    named
        .into_iter()
        .filter_map(|(n, t)| t.as_ref().map(|t| (n, t)))
        .collect()
}

fn input_word(input: u8) -> &'static str {
    match input {
        0 => "N·H",
        1 => "V·H",
        2 => "N·V",
        3 => "L·N",
        4 => "the spotlight's angle",
        _ => "phi",
    }
}

/// Whether the fragment light is on, its tables, layer and Fresnel, each table plotted.
fn lighting(
    ui: &mut Ui,
    roles: &Roles,
    open: &OpenModel,
    m: &Material,
    plots: &[crate::model::TableLine],
) {
    let tables = light_tables(m);
    let names: Vec<&str> = tables.iter().map(|(n, _)| *n).collect();
    let layer = match m.layer {
        0 => "opaque",
        1 => "translucent",
        2 => "additive",
        _ => "subtractive",
    };
    let geometric = match m.tables.geometric {
        [false, false] => "off",
        [true, false] => "first highlight",
        [false, true] => "second highlight",
        [true, true] => "both highlights",
    };
    let fresnel = match (m.tables.fresnel.is_some(), m.tables.fresnel_selector) {
        (false, _) | (_, 0) => "off",
        (_, 1) => "primary alpha",
        (_, 2) => "secondary alpha",
        _ => "both alphas",
    };
    facts(
        ui,
        roles,
        "model-material-lighting",
        &[
            ("Enabled", yes(m.fragment_lighting).to_string()),
            (
                "Tables",
                if names.is_empty() {
                    "none".to_string()
                } else {
                    names.join(", ")
                },
            ),
            ("Layer", format!("{}, {layer}", m.layer)),
            ("Fresnel", fresnel.to_string()),
            ("Geometric factor", geometric.to_string()),
        ],
    );
    for ((name, table), (_, line)) in tables.into_iter().zip(plots) {
        let caption = format!("Light table {name}, {}", table.key);
        ui.add_space(4.0);
        ui.label(RichText::new(&caption).small());
        match (open.textures.luts.get(&table.key), line) {
            (Some(lut), Some(line)) => {
                plot(ui, roles, line, &caption);
                ui.label(
                    RichText::new(format!(
                        "{}, by {}{}",
                        count(lut.values.len(), "entry", "entries"),
                        input_word(table.input),
                        if lut.absolute { ", from 0 to 1" } else { "" }
                    ))
                    .small()
                    .color(roles.on_surface_variant),
                );
            }
            _ => {
                ui.label(
                    RichText::new("Not found in this project.")
                        .small()
                        .color(roles.warning),
                );
            }
        }
    }
}

/// A table's line, its points from 0 to 1, drawn with 0 at the bottom and 1 at the top.
fn plot(ui: &mut Ui, roles: &Roles, line: &[[f32; 2]], name: &str) {
    let t = crate::look::of(ui);
    let width = ui.available_width().clamp(120.0, 360.0);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 90.0), egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Image, true, name));
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, t.radius.chip, roles.surface_container);
    let inner = rect.shrink(4.0);
    let middle = inner.center().y;
    painter.line_segment(
        [
            egui::pos2(inner.left(), middle),
            egui::pos2(inner.right(), middle),
        ],
        egui::Stroke::new(1.0, roles.outline_variant),
    );
    if line.len() < 2 {
        return;
    }
    let points: Vec<egui::Pos2> = line
        .iter()
        .map(|[x, y]| {
            egui::pos2(
                inner.left() + inner.width() * x,
                inner.bottom() - inner.height() * y,
            )
        })
        .collect();
    painter.add(egui::Shape::line(
        points,
        egui::Stroke::new(1.5, roles.mark_colours().focus),
    ));
}

/// The map chosen in the middle with its UV layout, by channel.
fn map_picture(ui: &mut Ui, roles: &Roles, open: &mut OpenModel, model: &Model) {
    let t = crate::look::of(ui);
    let Some((i, u)) = open.map else {
        return;
    };
    let Some(map) = model
        .materials
        .get(i)
        .and_then(|m| m.maps.get(u))
        .and_then(|m| m.as_ref())
    else {
        return;
    };
    ui.add_space(6.0);
    ui.label(RichText::new(&map.texture).family(FontFamily::Name(MEDIUM.into())));
    let channels = [
        (Channel::Rgb, "RGB"),
        (Channel::Red, "R"),
        (Channel::Green, "G"),
        (Channel::Blue, "B"),
        (Channel::Alpha, "A"),
    ];
    widgets::segmented(ui, &t, &channels, &mut open.channel);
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
        super::picture_well(ui, |ui, _| {
            let shown = size * (ui.available_width() / size.x).min(1.0);
            ui.add(
                egui::Image::new((handle.id(), size))
                    .fit_to_exact_size(shown)
                    .alt_text("The map with its UV layout"),
            );
        });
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
            .color(roles.on_surface_variant),
        );
    }
}

/// Save to project, Discard and Restore original, and what the last did.
fn save_row(ui: &mut Ui, roles: &Roles, open: &OpenModel, out: &mut EditAction) {
    let t = crate::look::of(ui);
    let unsaved = !open.edits.is_empty();
    ui.add_enabled_ui(open.pending.is_none(), |ui| {
        ui.horizontal_wrapped(|ui| {
            out.save = ui
                .add_enabled(
                    unsaved,
                    widgets::filled(&t, "Save to project").icon(Icon::Save),
                )
                .clicked();
            out.discard = ui
                .add_enabled(unsaved, widgets::text(&t, "Discard"))
                .clicked();
            out.restore = ui
                .add(widgets::text(&t, "Restore original").icon(Icon::History))
                .on_hover_text(super::model::RESTORE_HOVER)
                .clicked();
        })
    });
    status_line(ui, roles, &open.status);
}

/// The Animation curves tab's left column width: the animations and their tracks.
const TRACKS: f32 = 260.0;
/// The Animation curves tab's right column width: the animation's facts and the view.
const SIDE: f32 = 300.0;
/// The most tracks drawn at once.
const SHOWN: usize = 6;
/// The curves' height.
const CURVES: f32 = 220.0;

/// The animations and the tracks of the one playing on the left, the chosen tracks' curves and
/// one track's keys in the middle, the animation's facts and the view at the frame on the right.
fn curves(ui: &mut Ui, roles: &Roles, pane: &mut ModelPane, threads: bool) {
    let walked = super::model::simple_keys(ui, pane);
    if let Some(open) = pane.open.as_ref() {
        super::model::unsaved_line(ui, roles, open);
    }
    let r = crate::look::of(ui).roles;
    let total = ui.available_width();
    let left = TRACKS.min(total * 0.24);
    let right = SIDE.min(total * 0.28);
    let middle = total - left - right - 2.0 * crate::look::SIZE.gap;
    let mut choose = None;
    let mut action = None;
    if let Some(open) = pane.open.as_mut() {
        fresh_curves(open);
    }
    let cards = [
        (r.surface_container_low, left),
        (r.surface_container_lowest, middle),
        (r.surface_container, 0.0),
    ];
    super::columns(
        ui,
        ui.available_height(),
        cards,
        |ui, column| match column {
            0 => {
                let Some(open) = pane.open.as_mut() else {
                    return;
                };
                let size = egui::vec2(
                    ui.available_width(),
                    (ui.available_height() * 0.45).max(200.0),
                );
                let layout = egui::Layout::top_down(egui::Align::Min);
                ui.allocate_ui_with_layout(size, layout, |ui| {
                    choose = super::model::animation_list(ui, roles, open, walked);
                });
                ui.add_space(8.0);
                scroll(ui, "model-curve-tracks", |ui| track_tree(ui, roles, open));
            }
            // the whole column scrolls in a short window; the keys scroll on their own
            1 => scroll(ui, "model-curve-middle", |ui| {
                if let Some(open) = pane.open.as_mut() {
                    action = curve_middle(ui, roles, open);
                }
            }),
            _ => {
                let card = ui.available_height();
                scroll(ui, "model-curve-side", |ui| {
                    let top = ui.cursor().top();
                    let Some(open) = pane.open.as_ref() else {
                        return;
                    };
                    // close lines, so the view keeps its room
                    ui.spacing_mut().interact_size.y = 20.0;
                    animation_facts(ui, roles, open);
                    ui.add_space(4.0);
                    let frame = open.player.frame.floor() as usize;
                    let chosen = open.player.chosen.is_some();
                    let room = card - (ui.cursor().top() - top) - 24.0;
                    view(ui, pane, threads, room.clamp(120.0, 420.0));
                    if chosen {
                        ui.label(
                            RichText::new(format!("The view at frame {frame}"))
                                .small()
                                .color(roles.on_surface_variant),
                        );
                    }
                });
            }
        },
    );
    if let Some(choice) = choose {
        pane.choose_animation(choice);
    }
    match action {
        Some(KeyAction::Write(value, frame)) => pane.write_key(value, frame, threads),
        Some(KeyAction::Restore) => pane.restore_animation_file(threads),
        None => {}
    }
}

/// The tracks of the animation playing, made anew once another is chosen; the first shown.
fn fresh_curves(open: &mut OpenModel) {
    let animations = open.player.animations.clone();
    if open
        .curves
        .as_ref()
        .is_some_and(|c| std::sync::Arc::ptr_eq(&c.animations, &animations))
    {
        return;
    }
    let tracks: Vec<(usize, Track)> = animations
        .iter()
        .enumerate()
        .flat_map(|(i, a)| inspect::tracks(a).into_iter().map(move |t| (i, t)))
        .collect();
    let mut groups: Vec<(String, String, Vec<usize>)> = Vec::new();
    let mut at = std::collections::HashMap::new();
    for (n, (i, t)) in tracks.iter().enumerate() {
        let (name, word) = match &t.target {
            TrackTarget::Bone(b) => (b.clone(), String::new()),
            TrackTarget::Material(m) => (m.clone(), "material".to_string()),
            TrackTarget::Mesh(m) => (m.clone(), "visibility".to_string()),
            TrackTarget::Other(o) => (o.clone(), animations[*i].kind.word().to_string()),
        };
        let g = *at.entry((name.clone(), word.clone())).or_insert_with(|| {
            groups.push((name, word, Vec::new()));
            groups.len() - 1
        });
        groups[g].2.push(n);
    }
    // a bone's word is the parts it moves
    for (_, word, list) in groups.iter_mut().filter(|g| g.1.is_empty()) {
        let parts: Vec<&str> = [("translate", "T"), ("rotate", "R"), ("scale", "S")]
            .into_iter()
            .filter(|(part, _)| list.iter().any(|&n| tracks[n].1.channel.starts_with(part)))
            .map(|(_, mark)| mark)
            .collect();
        *word = parts.join(" ");
    }
    let mut shown: Vec<usize> = (!tracks.is_empty()).then_some(0).into_iter().collect();
    let mut keys = shown.first().copied();
    let mut row = None;
    // the tab as it was before a key was written, where the tracks are as they were
    if let Some(view) = open.curve_view.take()
        && view
            .shown
            .iter()
            .chain(&view.keys)
            .all(|&n| n < tracks.len())
    {
        shown = view.shown;
        keys = view.keys;
        row = view.row;
    }
    let (key_frame, key_value) = match (keys, row) {
        (Some(n), Some(r)) => key_texts(&tracks[n].1, r).unwrap_or_default(),
        _ => Default::default(),
    };
    open.curves = Some(crate::model::Curves {
        animations,
        tracks: std::sync::Arc::new(tracks),
        groups: std::sync::Arc::new(groups),
        samples: std::collections::HashMap::new(),
        tables: std::collections::HashMap::new(),
        keys,
        shown,
        span: None,
        // a row the track no longer has is let go
        row: row.filter(|_| !key_frame.is_empty()),
        key_frame,
        key_value,
    });
}

/// Key `row` of a track's keys as the editor shows it: the frame, and the value (degrees for a
/// rotation), each in full.
fn key_texts(track: &Track, row: usize) -> Option<(String, String)> {
    let TrackCurve::Keys(c) = &track.curve else {
        return None;
    };
    let k = c.segments.iter().flat_map(|s| &s.keys).nth(row)?;
    let value = if in_degrees(track) {
        k.value.to_degrees()
    } else {
        k.value
    };
    Some((k.frame.to_string(), value.to_string()))
}

/// Why a track's keys cannot be written here; None when they can.
fn not_written(track: &Track, bch: bool) -> Option<&'static str> {
    match &track.curve {
        TrackCurve::Keys(c) if c.origin.is_some() => None,
        _ if !bch => Some("Edit keys: Not yet"),
        TrackCurve::Keys(_) => Some("Edit keys: a constant has no keys"),
        TrackCurve::Baked(_) => Some("Edit keys: baked tracks are not written"),
        _ => Some("Edit keys: Not yet"),
    }
}

/// A rotation drawn from keys, in radians in the file: shown in degrees.
fn in_degrees(track: &Track) -> bool {
    track.channel.contains("rotate") && matches!(track.curve, TrackCurve::Keys(_))
}

/// A track's name: what it moves and the channel.
fn track_name(track: &Track) -> String {
    let target = match &track.target {
        TrackTarget::Bone(n)
        | TrackTarget::Material(n)
        | TrackTarget::Mesh(n)
        | TrackTarget::Other(n) => n,
    };
    format!("{target} {}", track.channel)
}

/// The track's values, one a frame up to [`CURVE_POINTS`], sampled the first time they are asked
/// for; rotations in degrees.
fn samples(open: &mut OpenModel, n: usize) -> Option<std::sync::Arc<Vec<f32>>> {
    let curves = open.curves.as_mut()?;
    if let Some(s) = curves.samples.get(&n) {
        return Some(s.clone());
    }
    let (i, track) = curves.tracks.get(n)?;
    let frames = curves.animations.get(*i).map_or(0.0, |a| a.frames);
    let points = ((frames.max(0.0).ceil() as usize) + 1).clamp(2, CURVE_POINTS);
    let mut values = inspect::sample(track, frames, points);
    if in_degrees(track) {
        values.iter_mut().for_each(|v| *v = v.to_degrees());
    }
    let values = std::sync::Arc::new(values);
    curves.samples.insert(n, values.clone());
    open.sampled += 1;
    Some(values)
}

/// How many keys a curve has.
fn keys_in(curve: &citrustool_model::anim::Curve) -> usize {
    curve.segments.iter().map(|s| s.keys.len()).sum()
}

/// Whether key `row` of a curve keeps its frame: the first and the last key of its segment.
fn frame_kept(curve: &citrustool_model::anim::Curve, row: usize) -> bool {
    let mut first = 0;
    for s in &curve.segments {
        let n = s.keys.len();
        if row < first + n {
            return row == first || row + 1 == first + n;
        }
        first += n;
    }
    true
}

/// A word on a track's data: its keys, or that it is baked.
fn track_detail(track: &Track) -> String {
    match &track.curve {
        TrackCurve::Keys(c) | TrackCurve::Texture(c, _) => count(keys_in(c), "key", "keys"),
        TrackCurve::Baked(v) => format!("baked, {}", count(v.len(), "frame", "frames")),
        TrackCurve::Flags(f) => count(f.values.len(), "frame", "frames"),
    }
}

/// The tracks by what they move; a checkbox shows a track's curve.
fn track_tree(ui: &mut Ui, roles: &Roles, open: &mut OpenModel) {
    let Some(curves) = open.curves.as_mut() else {
        return;
    };
    if open.player.chosen.is_none() {
        ui.label(
            RichText::new("Choose an animation above to see its tracks.")
                .color(roles.on_surface_variant),
        );
        return;
    }
    let name = open
        .player
        .chosen
        .and_then(|c| open.player.choices.get(c))
        .map_or(String::new(), |c| c.name.clone());
    heading(
        ui,
        &format!("{name}, {}", count(curves.tracks.len(), "track", "tracks")),
    );
    if curves.tracks.is_empty() {
        ui.label(RichText::new("It moves nothing here.").color(roles.on_surface_variant));
        return;
    }
    let (groups, tracks) = (curves.groups.clone(), curves.tracks.clone());
    for (g, (title, word, list)) in groups.iter().enumerate() {
        let header = if word.is_empty() {
            title.clone()
        } else {
            format!("{title}, {word}")
        };
        let open_now = list.iter().any(|n| curves.shown.contains(n));
        egui::CollapsingHeader::new(RichText::new(header).family(FontFamily::Name(MEDIUM.into())))
            .id_salt(("model-curve-group", title, word))
            .default_open(open_now || g == 0)
            .show(ui, |ui| {
                for &n in list {
                    let track = &tracks[n].1;
                    let mut on = curves.shown.contains(&n);
                    ui.horizontal(|ui| {
                        let full = curves.shown.len() >= SHOWN && !on;
                        if ui
                            .add_enabled(!full, egui::Checkbox::new(&mut on, &track.channel))
                            .on_disabled_hover_text(format!("At most {SHOWN} curves at once"))
                            .changed()
                        {
                            if on {
                                curves.shown.push(n);
                                curves.keys = Some(n);
                            } else {
                                curves.shown.retain(|&s| s != n);
                                if curves.keys == Some(n) {
                                    curves.keys = curves.shown.last().copied();
                                }
                            }
                        }
                        ui.label(
                            RichText::new(track_detail(track))
                                .small()
                                .color(roles.on_surface_variant),
                        );
                    });
                }
            });
    }
}

/// The player, the chosen tracks' curves with the playhead, and one track's keys with the key
/// editor; what the editor asks for.
fn curve_middle(ui: &mut Ui, roles: &Roles, open: &mut OpenModel) -> Option<KeyAction> {
    let t = crate::look::of(ui);
    if open.player.chosen.is_none() {
        heading(ui, "Animation curves");
        ui.label(
            RichText::new("Choose an animation on the left to see its curves.")
                .color(roles.on_surface_variant),
        );
        status_line(ui, roles, &open.status);
        return None;
    }
    super::model::play_controls(ui, &mut open.player, true);
    let frame_line = format!(
        "Frame {} / {}",
        open.player.frame.floor() as usize,
        open.player.frames.round() as usize
    );
    let curves = open.curves.as_mut()?;
    let shown = curves.shown.clone();
    let tracks = curves.tracks.clone();
    // the chips choose the keys listed and wrap in what the frame and Fit on the right leave
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            if ui
                .add(widgets::chip(&t, "Fit"))
                .on_hover_text("Show the whole animation; scroll on the curves to zoom")
                .clicked()
            {
                curves.span = None;
            }
            // as high as the chips beside it
            let line = egui::Label::new(RichText::new(frame_line).monospace());
            ui.add_sized([110.0, t.size.chip], line);
            let room = ui.available_width();
            ui.allocate_ui_with_layout(
                egui::vec2(room, 0.0),
                egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true),
                |ui| {
                    ui.set_max_width(room);
                    for &n in &shown {
                        let on = curves.keys == Some(n);
                        if ui
                            .add(widgets::filter_chip(&t, &track_name(&tracks[n].1), on))
                            .on_hover_text("List this track's keys")
                            .clicked()
                        {
                            curves.keys = Some(n);
                        }
                    }
                },
            );
        });
    });
    let lines: Vec<(usize, std::sync::Arc<Vec<f32>>)> = shown
        .iter()
        .filter_map(|&n| samples(open, n).map(|s| (n, s)))
        .collect();
    plot_curves(ui, roles, open, &tracks, &lines);
    status_line(ui, roles, &open.status);
    ui.add_space(8.0);
    let keys = open.curves.as_ref().and_then(|c| c.keys);
    match keys.and_then(|n| Some((n, open.curves.as_mut()?))) {
        Some((n, curves)) => {
            let table = curves
                .tables
                .entry(n)
                .or_insert_with(|| std::sync::Arc::new(key_table(&tracks[n].1)))
                .clone();
            let choosable = not_written(&tracks[n].1, true).is_none();
            let chosen = curves.row;
            if let Some(r) = keys_list(
                ui,
                roles,
                &tracks[n].1,
                &table,
                open.player.frame,
                chosen,
                choosable,
            ) && let Some(curves) = open.curves.as_mut()
            {
                curves.row = Some(r);
                (curves.key_frame, curves.key_value) =
                    key_texts(&tracks[n].1, r).unwrap_or_default();
            }
            return key_editor(ui, roles, open);
        }
        None => {
            ui.label(
                RichText::new("Tick a track on the left to draw its curve.")
                    .color(roles.on_surface_variant),
            );
        }
    }
    None
}

/// The lines' strokes in turn: tone and, past the first, a dash, so they differ by more than
/// colour; each is named at its end besides.
fn line_style(roles: &Roles, i: usize) -> (egui::Color32, bool) {
    let tones = roles.mark_colours().curves;
    (tones[i % tones.len()], i % 2 == 1)
}

/// The curves over the frames in view, keys as dots, the playhead; a click or drag moves the
/// player there, scrolling zooms.
fn plot_curves(
    ui: &mut Ui,
    roles: &Roles,
    open: &mut OpenModel,
    tracks: &[(usize, Track)],
    lines: &[(usize, std::sync::Arc<Vec<f32>>)],
) {
    let t = crate::look::of(ui);
    let frames = open.player.frames.max(1.0);
    let width = ui.available_width().max(120.0);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, CURVES), egui::Sense::click_and_drag());
    let Some(curves) = open.curves.as_mut() else {
        return;
    };
    let (from, to) = curves.span.unwrap_or((0.0, frames));
    let inner = rect.shrink2(egui::vec2(8.0, 14.0));
    let x_of = |f: f32| inner.left() + inner.width() * (f - from) / (to - from).max(1e-3);
    let frame_at = |x: f32| from + (x - inner.left()) / inner.width() * (to - from);
    if (response.dragged() || response.clicked())
        && let Some(at) = response.interact_pointer_pos()
    {
        open.player.running = false;
        let span = (from, to);
        open.player.frame = frame_at_x(at.x, inner.left(), inner.width(), span, open.player.frames);
    }
    if let Some(at) = response.hover_pos() {
        // the curves take the scroll, so nothing around them scrolls along
        let scroll = ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta.y));
        if scroll != 0.0 {
            curves.span = zoom(curves.span, frames, frame_at(at.x), (-scroll / 200.0).exp());
        }
    }
    let mixed = units_mix(lines.iter().map(|(n, _)| &tracks[*n].1));
    let names: Vec<String> = lines
        .iter()
        .map(|(n, _)| track_name(&tracks[*n].1))
        .collect();
    let ends: Vec<String> = lines
        .iter()
        .map(|(n, _)| end_label(&tracks[*n].1, mixed))
        .collect();
    let playhead = open.player.frame as f64;
    let label = format!("Curves of {}", names.join(", "));
    response.widget_info(|| egui::WidgetInfo::slider(true, playhead, &label));
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, t.radius.card, roles.surface_container);
    for tick in 0..=10 {
        let x = inner.left() + inner.width() * tick as f32 / 10.0;
        painter.vline(
            x,
            rect.y_range(),
            egui::Stroke::new(1.0, roles.outline_variant),
        );
    }
    let (mut low, mut high) = (f32::INFINITY, f32::NEG_INFINITY);
    for (_, s) in lines {
        for v in s.iter().filter(|v| v.is_finite()) {
            low = low.min(*v);
            high = high.max(*v);
        }
    }
    if !low.is_finite() {
        (low, high) = (0.0, 1.0);
    }
    if high - low < 1e-4 {
        (low, high) = (low - 1.0, high + 1.0);
    }
    let pad = (high - low) * 0.06;
    let (low, high) = (low - pad, high + pad);
    let y_of = |v: f32| inner.bottom() - inner.height() * (v - low) / (high - low);
    if low < 0.0 && high > 0.0 {
        painter.hline(
            inner.x_range(),
            y_of(0.0),
            egui::Stroke::new(1.0, roles.mark_colours().zero),
        );
    }
    let degrees = !lines.is_empty() && lines.iter().all(|(n, _)| in_degrees(&tracks[*n].1));
    let unit = if degrees { "°" } else { "" };
    let small = egui::FontId::monospace(11.0);
    let tone = roles.on_surface_variant;
    painter.text(
        rect.left_top() + egui::vec2(4.0, 2.0),
        egui::Align2::LEFT_TOP,
        format!("{high:.2}{unit}"),
        small.clone(),
        tone,
    );
    painter.text(
        rect.left_bottom() + egui::vec2(4.0, -2.0),
        egui::Align2::LEFT_BOTTOM,
        format!("{low:.2}{unit}"),
        small.clone(),
        tone,
    );
    painter.text(
        rect.right_bottom() + egui::vec2(-4.0, -2.0),
        egui::Align2::RIGHT_BOTTOM,
        format!("frames {from:.0} to {to:.0}"),
        small.clone(),
        tone,
    );
    for (i, ((n, s), name)) in lines.iter().zip(&ends).enumerate() {
        let (colour, dashed) = line_style(roles, i);
        let last = s.len().saturating_sub(1).max(1) as f32;
        // sampled over the frames of the animation it is from
        let length = curves
            .animations
            .get(tracks[*n].0)
            .map_or(frames, |a| a.frames.max(0.0));
        let points: Vec<egui::Pos2> = s
            .iter()
            .enumerate()
            .map(|(k, v)| egui::pos2(x_of(length * k as f32 / last), y_of(*v)))
            .collect();
        let stroke = egui::Stroke::new(if i == 0 { 2.0 } else { 1.5 }, colour);
        if dashed {
            painter.extend(egui::Shape::dashed_line(&points, stroke, 5.0, 4.0));
        } else {
            painter.add(egui::Shape::line(points.clone(), stroke));
        }
        let track = &tracks[*n].1;
        let scale = if in_degrees(track) {
            f32::to_degrees
        } else {
            |v| v
        };
        if let TrackCurve::Keys(c) | TrackCurve::Texture(c, _) = &track.curve {
            for key in c.segments.iter().flat_map(|s| &s.keys) {
                let at = egui::pos2(x_of(key.frame), y_of(scale(key.value)));
                painter.circle_filled(at, 3.5, colour);
            }
        }
        // the name at the line's end, stacked, so a line is known without its colour
        if let Some(end) = points.last() {
            let y = (end.y - 8.0 - 13.0 * i as f32).clamp(inner.top(), inner.bottom());
            painter.text(
                egui::pos2(inner.right() - 2.0, y),
                egui::Align2::RIGHT_BOTTOM,
                name,
                egui::FontId::proportional(11.5),
                colour,
            );
        }
    }
    let x = x_of(open.player.frame);
    if (inner.left()..=inner.right()).contains(&x) {
        painter.vline(
            x,
            rect.y_range(),
            egui::Stroke::new(2.0, roles.mark_colours().frame),
        );
    }
}

/// A frame as the table shows it: whole frames without decimals.
fn frame_text(frame: f32) -> String {
    if frame.fract() == 0.0 {
        format!("{frame:.0}")
    } else {
        format!("{frame:.2}")
    }
}

/// The frames shown at once when the curves are zoomed in all the way.
const CLOSEST: f32 = 2.0;

/// The frames in view after zooming by `k` around `pivot`: `None` for all of them. The span keeps
/// its width at an edge, shifted back inside the animation, and never narrows below [`CLOSEST`].
fn zoom(span: Option<(f32, f32)>, frames: f32, pivot: f32, k: f32) -> Option<(f32, f32)> {
    let (from, to) = span.unwrap_or((0.0, frames));
    let width = (to - from) * k;
    if width >= frames {
        return None;
    }
    if width < CLOSEST {
        return span;
    }
    let mut a = pivot - (pivot - from) * k;
    a = a.clamp(0.0, frames - width);
    Some((a, a + width))
}

/// The unit a line is drawn in, when it has one: degrees for a rotation from keys, times for a
/// scale, the model's units for a translation.
fn unit(track: &Track) -> Option<&'static str> {
    if in_degrees(track) {
        Some("°")
    } else if !matches!(track.curve, TrackCurve::Keys(_) | TrackCurve::Baked(_)) {
        None
    } else if track.channel.contains("scale") {
        Some("×")
    } else if track.channel.contains("translate") {
        Some("units")
    } else {
        None
    }
}

/// Whether the lines on one axis are in different units.
fn units_mix<'a>(tracks: impl IntoIterator<Item = &'a Track>) -> bool {
    let mut units = tracks.into_iter().map(unit);
    let first = units.next();
    units.any(|u| Some(u) != first)
}

/// A line's name at its end; with units mixed on the axis, its unit too.
fn end_label(track: &Track, mixed: bool) -> String {
    let name = track_name(track);
    match unit(track).filter(|_| mixed) {
        Some(u) => format!("{name}, {u}"),
        None => name,
    }
}

/// The frame under `x` on curves `width` wide from `left` showing `span`, a whole frame inside
/// the animation's `frames`.
fn frame_at_x(x: f32, left: f32, width: f32, span: (f32, f32), frames: f32) -> f32 {
    let (from, to) = span;
    let at = from + (x - left) / width.max(1e-3) * (to - from);
    at.round().clamp(0.0, frames.max(0.0))
}

/// One track's keys as listed: frame, value, the curve's kind and the slopes in and out
/// (degrees for a rotation); a baked track's frames; where flags change.
fn key_table(track: &Track) -> crate::model::KeyTable {
    use crate::model::KeyTable;
    let degrees = in_degrees(track);
    let value = |v: f32| {
        if degrees {
            format!("{:.1}°", v.to_degrees())
        } else {
            format!("{v:.3}")
        }
    };
    let slope = |v: f32| {
        if degrees {
            format!("{:.2}", v.to_degrees())
        } else {
            format!("{v:.2}")
        }
    };
    match &track.curve {
        TrackCurve::Baked(values) => KeyTable::Baked(values.len()),
        TrackCurve::Flags(f) => {
            let (on, off) = if track.channel == "visible" {
                ("shown", "hidden")
            } else {
                ("on", "off")
            };
            let mut rows = Vec::new();
            let mut last = None;
            for (k, &v) in f.values.iter().enumerate() {
                if last != Some(v) {
                    rows.push([
                        frame_text(f.start + k as f32),
                        (if v { on } else { off }).to_string(),
                    ]);
                    last = Some(v);
                }
            }
            KeyTable::Flags(rows)
        }
        TrackCurve::Keys(c) | TrackCurve::Texture(c, _) => {
            let keys = || {
                c.segments
                    .iter()
                    .flat_map(|s| s.keys.iter().map(move |k| (s.interpolation, k)))
            };
            let rows = keys()
                .map(|(kind, k)| {
                    let hermite = kind == Interpolation::Hermite;
                    let v = match &track.curve {
                        TrackCurve::Texture(_, names) => {
                            let i = k.value.max(0.0) as usize;
                            format!("{i}, {}", names.get(i).map_or("?", String::as_str))
                        }
                        _ => value(k.value),
                    };
                    let slope = |s: f32| if hermite { slope(s) } else { "-".into() };
                    [
                        frame_text(k.frame),
                        v,
                        interpolation_word(kind).to_string(),
                        slope(k.in_slope),
                        slope(k.out_slope),
                    ]
                })
                .collect();
            let frames = keys().map(|(_, k)| k.frame).collect();
            KeyTable::Keys { rows, frames }
        }
    }
}

/// A row of the keys table.
const ROW: f32 = 22.0;
/// The most the keys table is high before it scrolls.
const KEYS_HEIGHT: f32 = 320.0;

/// The cells of a row, each `widths[i]` wide; monospace but for the curve's kind.
fn cells<const N: usize>(
    ui: &mut Ui,
    widths: [f32; N],
    row: &[impl AsRef<str>],
    header: bool,
    strong: bool,
    roles: &Roles,
) -> egui::Response {
    cells_clicked(ui, widths, row, header, strong, false, roles).0
}

/// [`cells`] whose cells take a click with `click`: the row's response, and whether one was
/// clicked.
fn cells_clicked<const N: usize>(
    ui: &mut Ui,
    widths: [f32; N],
    row: &[impl AsRef<str>],
    header: bool,
    strong: bool,
    click: bool,
    roles: &Roles,
) -> (egui::Response, bool) {
    let mut clicked = false;
    let response = ui
        .horizontal(|ui| {
            for (c, (w, cell)) in widths.iter().zip(row).enumerate() {
                let mut text = RichText::new(cell.as_ref());
                if header {
                    text = text.color(roles.on_surface_variant);
                } else if !(N == 5 && c == 2) {
                    text = text.monospace();
                }
                if strong {
                    text = text.strong();
                }
                ui.allocate_ui_with_layout(
                    egui::vec2(*w, ROW),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_width(*w);
                        // a cell cut short gives its whole text on hover
                        let mut label = egui::Label::new(text)
                            .truncate()
                            .show_tooltip_when_elided(true);
                        if click {
                            label = label.sense(egui::Sense::click());
                        }
                        let cell = ui.add(label);
                        if click && cell.on_hover_text("Click to change this key").clicked() {
                            clicked = true;
                        }
                    },
                );
            }
        })
        .response;
    (response, clicked)
}

/// One track's keys listed, the rows built only where in view; the key the playhead last passed
/// in bold.
fn keys_list(
    ui: &mut Ui,
    roles: &Roles,
    track: &Track,
    table: &crate::model::KeyTable,
    frame: f32,
    chosen: Option<usize>,
    choosable: bool,
) -> Option<usize> {
    let mut clicked = None;
    use crate::model::KeyTable;
    heading(ui, &format!("Keys, {}", track_name(track)));
    match table {
        KeyTable::Baked(n) => {
            ui.label(format!("baked, {}", count(*n, "frame", "frames")));
        }
        KeyTable::Flags(rows) => {
            ui.label(
                RichText::new(count(rows.len().saturating_sub(1), "change", "changes"))
                    .small()
                    .color(roles.on_surface_variant),
            );
            let widths = [80.0, 120.0];
            cells(ui, widths, &["Frame", "Value"], true, false, roles);
            egui::ScrollArea::vertical()
                .id_salt("model-curve-keys")
                .max_height(KEYS_HEIGHT)
                .auto_shrink([false, true])
                .show_rows(ui, ROW, rows.len(), |ui, range| {
                    for row in &rows[range] {
                        cells(ui, widths, row, false, false, roles);
                    }
                });
        }
        KeyTable::Keys { rows, frames } => {
            let at = frames.iter().rposition(|&f| f <= frame + 1e-3);
            let unit = if in_degrees(track) {
                "°/frame"
            } else {
                "per frame"
            };
            let widths = [70.0, 110.0, 80.0, 70.0, 70.0];
            ui.horizontal(|ui| {
                cells(
                    ui,
                    widths,
                    &["Frame", "Value", "Curve", "In", "Out"],
                    true,
                    false,
                    roles,
                );
            })
            .response
            .on_hover_text(format!("In and Out are the slopes, {unit}"));
            egui::ScrollArea::vertical()
                .id_salt("model-curve-keys")
                .max_height(KEYS_HEIGHT)
                .auto_shrink([false, true])
                .show_rows(ui, ROW, rows.len(), |ui, range| {
                    for r in range {
                        let strong = at == Some(r);
                        let (row, hit) =
                            cells_clicked(ui, widths, &rows[r], false, strong, choosable, roles);
                        if chosen == Some(r) {
                            let stroke = egui::Stroke::new(1.0, roles.primary);
                            ui.painter().rect_stroke(
                                row.rect,
                                2.0,
                                stroke,
                                egui::StrokeKind::Inside,
                            );
                        }
                        if hit {
                            clicked = Some(r);
                        }
                    }
                });
        }
    }
    clicked
}

/// What the key editor asks for: a key written (value in the file's units, frame), or the
/// animation's file put back.
enum KeyAction {
    Write(Option<f32>, Option<f32>),
    Restore,
}

/// The chosen key's frame and value to change, for a track whose keys are written (BCH
/// curves); otherwise why not.
fn key_editor(ui: &mut Ui, roles: &Roles, open: &mut OpenModel) -> Option<KeyAction> {
    let t = crate::look::of(ui);
    let file = open
        .player
        .chosen
        .and_then(|c| open.player.choices.get(c))
        .map(|c| c.file.clone())?;
    let curves = open.curves.as_mut()?;
    let n = curves.keys?;
    let track = curves.tracks.get(n)?.1.clone();
    ui.add_space(8.0);
    heading(ui, "Edit key");
    // a key's file is the animation's, which need not be the model's: a BCH's curves say
    // where they are stored
    let stored = curves
        .tracks
        .iter()
        .any(|(_, t)| matches!(&t.curve, TrackCurve::Keys(c) if c.origin.is_some()));
    if let Some(why) = not_written(&track, stored) {
        super::not_yet(ui, why);
        return None;
    }
    let Some(row) = curves.row else {
        ui.label(
            RichText::new("Click a key above to change its frame or value.")
                .color(roles.on_surface_variant),
        );
        return None;
    };
    let ends = match &track.curve {
        TrackCurve::Keys(c) => frame_kept(c, row),
        _ => true,
    };
    let degrees = in_degrees(&track);
    let mut out = None;
    ui.horizontal_wrapped(|ui| {
        ui.label(format!("Key {row}"));
        let label = ui.label("Frame");
        ui.add_enabled(
            !ends,
            super::text_input(
                egui::TextEdit::singleline(&mut curves.key_frame)
                    .desired_width(70.0)
                    .id_salt("model-key-frame"),
            ),
        )
        .labelled_by(label.id)
        .on_disabled_hover_text("The first and the last key of a segment keep their frames");
        let label = ui.label(if degrees { "Value (°)" } else { "Value" });
        ui.add(super::text_input(
            egui::TextEdit::singleline(&mut curves.key_value)
                .desired_width(110.0)
                .id_salt("model-key-value"),
        ))
        .labelled_by(label.id);
        // a write reloads the file, which would let go of material changes not saved
        let staged = !open.edits.is_empty();
        let held = "Save or discard the material changes first";
        if ui
            .add_enabled(!staged, widgets::filled(&t, "Write key").icon(Icon::Save))
            .on_hover_text(format!("Write this key into {file} now"))
            .on_disabled_hover_text(held)
            .clicked()
        {
            // what is as it was filled in stays as stored
            let (frame_was, value_was) = key_texts(&track, row).unwrap_or_default();
            let number = |s: &str| s.trim().parse::<f32>().ok().filter(|v| v.is_finite());
            let value = (curves.key_value.trim() != value_was).then(|| number(&curves.key_value));
            let frame =
                (!ends && curves.key_frame.trim() != frame_was).then(|| number(&curves.key_frame));
            match (value, frame) {
                (Some(None), _) | (_, Some(None)) => {
                    open.status = Some(crate::state::Status::Error(
                        "The frame or value is not a number.".to_string(),
                    ));
                }
                (None, None) => {
                    open.status = Some(crate::state::Status::Info(
                        "Nothing to write: the key is as stored.".to_string(),
                    ));
                }
                (value, frame) => {
                    let value = value
                        .flatten()
                        .map(|v| if degrees { v.to_radians() } else { v });
                    out = Some(KeyAction::Write(value, frame.flatten()));
                }
            }
        }
        if ui
            .add_enabled(
                !staged,
                widgets::text(&t, "Restore original").icon(Icon::History),
            )
            .on_hover_text(format!("Put {file} back as it was before the first change"))
            .on_disabled_hover_text(held)
            .clicked()
        {
            out = Some(KeyAction::Restore);
        }
    });
    ui.label(
        RichText::new(
            "Same keys, format and length; a value past the curve's range re-quantises the curve.",
        )
        .small()
        .color(roles.on_surface_variant),
    );
    out
}

fn interpolation_word(i: Interpolation) -> &'static str {
    match i {
        Interpolation::Step => "Step",
        Interpolation::Linear => "Linear",
        Interpolation::Hermite => "Hermite",
    }
}

/// The animation playing: its frames, rate, loop, kinds, tracks and file.
fn animation_facts(ui: &mut Ui, roles: &Roles, open: &OpenModel) {
    heading(ui, "Animation");
    let Some(c) = open.player.chosen.and_then(|c| open.player.choices.get(c)) else {
        ui.label(RichText::new("None playing").color(roles.on_surface_variant));
        return;
    };
    let kinds: Vec<&str> = c.kinds.iter().map(|k| k.word()).collect();
    let tracks = open.curves.as_ref().map_or(0, |c| c.tracks.len());
    let file = c.file.rsplit('/').next().unwrap_or(&c.file).to_string();
    facts(
        ui,
        roles,
        "model-curve-facts",
        &[
            ("Name", c.name.clone()),
            ("Frames", (open.player.frames.round() as usize).to_string()),
            (
                "Rate",
                format!("{} / s", crate::model::FRAMES_PER_SECOND as u32),
            ),
            (
                "Loop",
                (if c.looping { "repeat" } else { "once" }).to_string(),
            ),
            ("Kind", kinds.join(", ")),
            ("Tracks", tracks.to_string()),
            ("File", file),
        ],
    );
}

/// The width the File tab needs for its parts beside each other.
const BESIDE: f32 = 1000.0;

/// The file: its sections and header, writing back (with a mesh from an editor), the exports,
/// the files that use it and the bytes it starts with.
fn file(ui: &mut Ui, roles: &Roles, pane: &mut ModelPane, model: &Model, threads: bool) {
    let mut out = EditAction::default();
    let (mut export, mut again) = (false, false);
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let fill = crate::look::of(ui).roles.surface_container_lowest;
    super::tool_card(ui, fill, ui.available_size(), |ui| {
        scroll(ui, "model-file", |ui| {
            let mut part = |ui: &mut Ui, part: usize| match part {
                0 => sections_table(ui, roles, open),
                1 => again = header_facts(ui, roles, open, model),
                2 => {
                    heading(ui, "Writing back");
                    let meshes = if open.bch {
                        "Meshes from glTF: in their own buffers; a 0x22 BCH appends what does not fit."
                    } else {
                        "Meshes from glTF: same buffers or appended at the end of the file."
                    };
                    for line in [
                        "Colour edits are patches, in the bytes they were read from.",
                        meshes,
                        "The original is kept for Restore original.",
                    ] {
                        ui.add(egui::Label::new(line).wrap());
                    }
                    out = mesh_import(ui, roles, open, model);
                }
                _ => {
                    heading(ui, "Exports");
                    export = export_tab(ui, roles, open);
                }
            };
            // the same ids beside each other and one under the other, so a field keeps the focus
            let mut draw = |ui: &mut Ui, n: usize| {
                let id = egui::Id::unique(("model-file-part", n));
                super::scrolled(ui, id, None, |ui| part(ui, n));
            };
            for pair in [0, 2] {
                if ui.available_width() >= BESIDE {
                    ui.columns(2, |c| {
                        draw(&mut c[0], pair);
                        draw(&mut c[1], pair + 1);
                    });
                } else {
                    draw(ui, pair);
                    ui.add_space(12.0);
                    draw(ui, pair + 1);
                }
                if pair == 0 {
                    ui.add_space(12.0);
                }
            }
            ui.add_space(12.0);
            used_by(ui, roles, open);
            ui.add_space(12.0);
            heading(ui, "Bytes, start of file");
            hex_lines(ui, &open.head, 16, 8);
        });
    });
    if export {
        pane.export_model();
    }
    if again {
        pane.again(threads);
    }
    apply(pane, out, threads);
}

/// The file's blocks and dictionaries: where each starts, its size and what it holds.
fn sections_table(ui: &mut Ui, roles: &Roles, open: &OpenModel) {
    heading(ui, "Sections");
    egui::Grid::new("model-file-sections")
        .num_columns(4)
        .spacing([16.0, 4.0])
        .striped(true)
        .show(ui, |ui| {
            for title in ["Block", "Offset", "Size", "Holds"] {
                ui.label(RichText::new(title).color(roles.on_surface_variant));
            }
            ui.end_row();
            for (s, holds) in open.sections.iter().zip(&open.section_holds) {
                ui.label(RichText::new(&s.name).monospace());
                ui.label(RichText::new(format!("0x{:X}", s.offset)).monospace());
                ui.label(match s.size {
                    Some(n) => format!("0x{n:X}, {}", bytes_text(n)),
                    None => "not stated".into(),
                });
                ui.label(holds);
                ui.end_row();
            }
        });
}

/// What the model is made of; whether "Read again" was pressed.
fn header_facts(ui: &mut Ui, roles: &Roles, open: &OpenModel, model: &Model) -> bool {
    let t = crate::look::of(ui);
    heading(ui, "Header");
    let vertices: usize = model.meshes.iter().map(|m| m.positions.len()).sum();
    let triangles: usize = model.meshes.iter().map(|m| m.triangles()).sum();
    let mut pixels = 0usize;
    for t in open.textures.map.values() {
        pixels += t.levels.iter().map(|l| l.pixels.len() * 4).sum::<usize>();
    }
    let mut rows = vec![
        ("Model", model.name.clone()),
        ("Meshes", model.meshes.len().to_string()),
        ("Vertices", vertices.to_string()),
        ("Triangles", triangles.to_string()),
        ("Bones", model.bones.len().to_string()),
        ("Materials", model.materials.len().to_string()),
        ("Shaders", open.shaders.to_string()),
    ];
    if let Some((lo, hi)) = model.bounds() {
        rows.push((
            "Bounds",
            format!(
                "{:.2} × {:.2} × {:.2}",
                hi[0] - lo[0],
                hi[1] - lo[1],
                hi[2] - lo[2]
            ),
        ));
    }
    rows.push((
        "Textures",
        format!(
            "{} loaded, {} KiB as RGBA",
            open.textures.map.len(),
            pixels / 1024
        ),
    ));
    facts(ui, roles, "model-file-header", &rows);
    let missing = missing_textures(model, &open.textures);
    if !missing.is_empty() {
        group(ui, "Textures found nowhere");
        for m in missing {
            ui.label(RichText::new(format!("Missing: {m}")).color(roles.warning));
        }
    }
    ui.add_space(8.0);
    ui.add(widgets::tonal(&t, "Read again").icon(Icon::Refresh))
        .on_hover_text("Read the file and its textures from disk: after editing a texture, say")
        .clicked()
}

/// The other files of the project that use this model: whose animations fit it, and which hold
/// its textures.
fn used_by(ui: &mut Ui, roles: &Roles, open: &OpenModel) {
    heading(ui, "Used by");
    let mut lines: Vec<String> = Vec::new();
    for file in open
        .animation_files
        .get(open.selected)
        .into_iter()
        .flatten()
    {
        lines.push(format!("{file}, animations"));
    }
    for file in open.texture_files.get(open.selected).into_iter().flatten() {
        lines.push(format!("{file}, textures"));
    }
    if lines.is_empty() {
        ui.label(
            RichText::new("No other file of this project is known to use this model.")
                .color(roles.on_surface_variant),
        );
    }
    for line in lines {
        ui.label(RichText::new(line).monospace());
    }
}

/// A mesh from an editor: its options, the import shown before it is saved.
fn mesh_import(ui: &mut Ui, roles: &Roles, open: &mut OpenModel, model: &Model) -> EditAction {
    let t = crate::look::of(ui);
    let mut out = EditAction::default();
    group(ui, "Mesh from an editor");
    if model.name == ALL_MODELS {
        ui.label("All models is only a view: choose one model to change it.");
        return out;
    }
    if open.materials_unread && !open.bch {
        ui.label(RichText::new(open.fixed()).color(roles.on_surface_variant));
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
            out.save_import = ui
                .add_enabled(can, widgets::filled(&t, "Save to project").icon(Icon::Save))
                .clicked();
            out.drop_import = ui.add(widgets::text(&t, "Let go")).clicked();
        });
        status_line(ui, roles, &open.status);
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
        .add(super::number_input(
            egui::DragValue::new(&mut scale)
                .speed(0.01)
                .range(0.001..=1000.0),
        ))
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
    let hover = if open.bch {
        "A glTF or GLB with this model's mesh and bone names: shown here before anything is \
         saved. A BCH takes meshes that fit their buffers; a 0x22 BCH grows for the rest. \
         From Blender, export with Include > Custom Properties on."
    } else {
        "A glTF or GLB with this model's mesh and bone names: shown here before anything is \
         saved. From Blender, export with Include > Custom Properties on."
    };
    if ui
        .add(widgets::tonal(&t, "Import mesh…").icon(Icon::Upload))
        .on_hover_text(hover)
        .clicked()
    {
        out.import = rfd::FileDialog::new()
            .add_filter("glTF", &["glb", "gltf"])
            .pick_file();
    }
    ui.add_space(8.0);
    save_row(ui, roles, open, &mut out);
    out
}

/// The views, fitting, the turntable and saving a picture.
fn toolbar(ui: &mut Ui, roles: &Roles, pane: &mut ModelPane) {
    let t = crate::look::of(ui);
    let mut save = None;
    let mut save_animation = None;
    let mut save_frames = None;
    let saving = pane.saving();
    transport(ui, roles, pane);
    if let Some(open) = pane.open.as_mut() {
        ui.horizontal_wrapped(|ui| {
            for v in Viewpoint::ALL {
                if ui.add(widgets::chip(&t, v.word())).clicked() {
                    open.camera = open.camera.from(v);
                }
            }
            if ui
                .add(widgets::chip(&t, "Fit").icon(Icon::CenterFocusStrong))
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
                slider(ui, "Speed", speed, -3.0..=3.0);
            }
            if ui
                .add(widgets::chip(&t, "Save picture…"))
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
                .add_enabled(movable, widgets::chip(&t, "Save animation…"))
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
                .add_enabled(movable, widgets::chip(&t, "Save frames…"))
                .on_hover_text("Write each frame as a PNG into a folder")
                .clicked()
            {
                save_frames = rfd::FileDialog::new().pick_folder();
            }
            switches(ui, open);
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

fn view_tab(ui: &mut Ui, open: &mut OpenModel, model: &Model) {
    let t = crate::look::of(ui);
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
    if let Some(v) = widgets::segmented(ui, &t, &choices, &mut perspective) {
        s.projection = if v {
            Projection::Perspective(35.0)
        } else {
            Projection::Orthographic
        };
    }
    if perspective && let Projection::Perspective(fov) = &mut s.projection {
        slider(ui, "Field of view", fov, 5.0..=120.0);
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
    slider(ui, "Mip bias", &mut s.mip_bias, -2.0..=4.0);
    ui.checkbox(&mut s.apply_uv_transforms, "UV transforms of the material");
    group(ui, "Picture");
    let mut samples = s.antialias as f32;
    if slider_of(ui, "Anti-aliasing", &mut samples, 1.0..=4.0, |s| {
        s.step(1.0)
    }) {
        s.antialias = samples.round() as usize;
    }
    slider(ui, "Exposure", &mut s.exposure, 0.1..=3.0);
    slider(ui, "Gamma", &mut s.gamma, 0.5..=2.5);
    let mut solid = match s.background {
        Background::Solid(c) => c,
        _ => [0.5, 0.5, 0.5],
    };
    // none: the Dark ground
    let mut background = (!open.dark).then_some(s.background);
    combo(
        ui,
        "Background",
        &mut background,
        &[
            (None, "Dark"),
            (Some(Background::Gradient), "Gradient"),
            (Some(Background::Checker), "Checker"),
            (Some(Background::Transparent), "Transparent"),
            (Some(Background::Solid(solid)), "Solid colour"),
        ],
    );
    open.dark = background.is_none();
    if let Some(background) = background {
        s.background = background;
    }
    if !open.dark && matches!(s.background, Background::Solid(_)) {
        ui.horizontal(|ui| {
            ui.label("Colour");
            if ui.color_edit_button_rgb(&mut solid).changed() {
                s.background = Background::Solid(solid);
            }
        });
    }
    ui.add_space(10.0);
    if ui
        .add(widgets::text(&t, "Reset"))
        .on_hover_text("Every view setting and the light as they were at the start")
        .clicked()
    {
        let hidden = std::mem::take(&mut s.hidden);
        let focus = s.focus;
        *s = Default::default();
        open.dark = true;
        s.hidden = hidden;
        s.focus = focus;
    }
}

/// The list of lights; what was chosen, `Some(None)` for the viewer's.
fn lights_box(ui: &mut Ui, open: &OpenModel) -> Option<Option<usize>> {
    let t = crate::look::of(ui);
    if open.light_sets.is_empty() {
        return None;
    }
    let current = open.file_light.as_ref().map(|(f, _)| f.clone());
    let short = |f: &str| f.rsplit('/').next().unwrap_or(f).to_string();
    let mut choice = None;
    super::editor::field_row(ui, |ui| {
        let label = ui.label("Lights");
        widgets::select(
            ui,
            &t,
            "model-lights",
            &current.as_deref().map_or("The viewer's".to_string(), short),
            200.0,
            |ui| {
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
            },
        )
        .labelled_by(label.id);
    });
    choice
}

/// The list of the project's fogs; the settings hold the one in use.
fn fog_box(ui: &mut Ui, open: &mut OpenModel) {
    let t = crate::look::of(ui);
    if open.fogs.is_empty() {
        return;
    }
    let current = (open.fogs.iter()).position(|f| Some(f.fog) == open.settings.fog);
    let shown = current
        .map_or("None", |c| open.fogs[c].name.as_str())
        .to_string();
    super::editor::field_row(ui, |ui| {
        let label = ui.label("Fog").on_hover_text(
            "Colours what lies far from the camera, as the game does. The distances are the \
             game's, so look through a camera of the game's to see it at its strength.",
        );
        widgets::select(ui, &t, "model-fog", &shown, 200.0, |ui| {
            if ui.selectable_label(current.is_none(), "None").clicked() {
                open.settings.fog = None;
            }
            for (i, f) in open.fogs.iter().enumerate().take(LISTED) {
                let file = f.file.rsplit('/').next().unwrap_or(&f.file);
                let text = format!("{}, {file}", f.name);
                if ui.selectable_label(current == Some(i), text).clicked() {
                    open.settings.fog = Some(f.fog);
                }
            }
        })
        .labelled_by(label.id);
    });
}

fn light_tab(ui: &mut Ui, roles: &Roles, open: &mut OpenModel) -> Option<Option<usize>> {
    group(ui, "From a file");
    let chosen = lights_box(ui, open);
    fog_box(ui, open);
    let s = &mut open.settings;
    group(ui, "Light");
    ui.checkbox(&mut s.game_lighting, "Game lighting")
        .on_hover_text("Shape the light through the material's own tables, as the game does");
    ui.checkbox(&mut s.headlight, "From the camera");
    if !s.headlight {
        slider(ui, "Direction", &mut s.light_yaw, -3.2..=3.2);
        slider(ui, "Height", &mut s.light_pitch, -1.57..=1.57);
    }
    slider(ui, "Strength", &mut s.light_strength, 0.0..=3.0);
    slider(ui, "Ambient", &mut s.ambient, 0.0..=2.0);
    ui.horizontal(|ui| {
        ui.label("Colour");
        ui.color_edit_button_rgb(&mut s.light_color);
    });
    group(ui, "What reacts to it");
    ui.checkbox(&mut s.specular, "Highlights");
    if s.specular {
        slider(ui, "Highlight strength", &mut s.highlight, 0.0..=1.5);
    }
    ui.checkbox(&mut s.normal_maps, "Normal maps");
    ui.checkbox(&mut s.environment_maps, "Reflections");
    ui.add_space(6.0);
    ui.add(
        egui::Label::new(
            RichText::new("The game picks its lights by scene in its own code; choose a file's lights to come close, or set this one by hand.")
                .small()
                .color(roles.on_surface_variant),
        )
        .wrap(),
    );
    chosen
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
fn export_tab(ui: &mut Ui, roles: &Roles, open: &mut OpenModel) -> bool {
    let t = crate::look::of(ui);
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
        widgets::segmented(ui, &t, &choices, &mut o.up);
    });
    slider_of(ui, "Scale", &mut o.scale, 0.001..=1000.0, |s| {
        s.logarithmic()
    });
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
                .color(roles.on_surface_variant),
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
                .color(roles.on_surface_variant),
        )
        .wrap(),
    );
    ui.add_space(8.0);
    let label = ui.label("Folder");
    ui.add(super::tall_text_input(
        egui::TextEdit::singleline(&mut open.folder).desired_width(f32::INFINITY),
    ))
    .labelled_by(label.id);
    ui.add_space(8.0);
    let hidden = open.settings.hidden.len();
    if hidden > 0 {
        ui.label(
            RichText::new(format!(
                "{} in the view stays out",
                count(hidden, "mesh hidden", "meshes hidden")
            ))
            .color(roles.on_surface_variant),
        );
    }
    ui.add(widgets::filled(&t, "Export").icon(Icon::Download))
        .on_hover_text("Meshes hidden in the view (Scene tab) stay out")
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

    #[test]
    fn each_segments_first_and_last_key_keep_their_frames() {
        use citrustool_model::anim::{Curve, Key, Segment};
        let segment = |n: usize| Segment {
            keys: vec![Key::default(); n],
            ..Segment::default()
        };
        // an older version's curve: 3 keys, a constant, 2 keys
        let c = Curve {
            segments: vec![segment(3), segment(1), segment(2)],
            ..Curve::default()
        };
        let kept: Vec<bool> = (0..6).map(|row| super::frame_kept(&c, row)).collect();
        assert_eq!(kept, [true, false, true, true, true, true]);
    }

    fn expert(h: &mut H) {
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Expert")
            .click();
        h.run();
    }

    #[test]
    fn every_view_renders_in_light() {
        use super::super::tests::{assert_reads_in_light, click_button, to_light};
        let f = fixture();
        let mut h = files_harness(&f);
        open_file(&mut h);
        to_light(&mut h);
        assert_reads_in_light(&h, &["Model view", "Expert"]);
        expert(&mut h);
        for t in Tab::ALL {
            click_button(&mut h, t.label());
            assert_reads_in_light(&h, &[t.label()]);
        }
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
            crate::keys::ALWAYS_CTRL | egui::Modifiers::SHIFT
        } else {
            crate::keys::ALWAYS_CTRL
        };
        h.key_press_modifiers(m, egui::Key::Tab);
        h.run();
    }

    #[test]
    fn the_expert_view_is_reached_whole_in_a_small_window() {
        use super::super::layout::tests::reachable;
        let f = fixture();
        super::super::model::tests::with_model(&f);
        let mut state = state_at(&f, "project/");
        state.sync_form();
        state.open_files(Some(FILE.into()));
        state.tick();
        let small = egui::vec2(640.0, 420.0);
        let mut h = super::super::tests::harness_sized(state, 0.25, small);
        h.run_steps(4);
        h.state_mut().model_panes[0].expert = true;
        h.run_steps(6);
        for label in ["View settings", "Save picture…"] {
            assert!(reachable(&mut h, label), "{label}");
            let at = h.get_by_label(label).rect();
            assert!(at.right() <= 640.0, "{label} {at:?}");
        }
        h.get_by_label("View settings").focus();
        h.run();
        for size in [(1280.0, 800.0), (640.0, 420.0)] {
            h.set_size(size.into());
            h.run_steps(6);
            let button = h.get_by_label("View settings");
            assert!(button.accesskit_node().is_focused(), "{size:?}");
        }
    }

    #[test]
    fn the_view_settings_use_the_kit() {
        use egui::accesskit::Role;
        let f = fixture();
        let mut h = scene(&f);
        h.get_by_label("View settings").click();
        h.run();
        let exposure = h.get_by_role_and_label(Role::Slider, "Exposure").rect();
        assert_eq!(exposure.height(), crate::look::SIZE.chip);
        let shading = h.get_by_role_and_label(Role::ComboBox, "Shading").rect();
        assert_eq!(shading.height(), crate::look::SIZE.button);
        let chip = h.get_by_role_and_label(Role::Button, "Shaded").rect();
        assert_eq!(chip.height(), crate::look::SIZE.chip);
    }

    #[test]
    fn the_tree_rows_are_dense() {
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let f = fixture();
            let mut h = scene(&f);
            h.state_mut().theme = theme.into();
            h.ctx.set_theme(theme);
            h.run();
            let name = {
                let open = open(&h);
                open.models[open.selected].materials[0].name.clone()
            };
            h.get_all_by_label(&name).next().unwrap().click();
            h.run();
            let row = h.get_all_by_label(&name).next().unwrap().rect();
            assert_eq!(row.height(), crate::look::SIZE.tree_row);
            let r = super::super::tests::roles_in(&h.ctx, theme);
            let drawn = super::super::tests::painted_rects(&h.output().shapes);
            assert!(drawn.contains(&(row, r.secondary_container)), "{theme:?}");
        }
    }

    /// How much of the model view shows, per size, tab and whether an animation is chosen.
    fn seen_views() -> Vec<(u32, Tab, bool, f32)> {
        let mut out = Vec::new();
        for size in [egui::vec2(1100.0, 700.0), egui::vec2(1280.0, 800.0)] {
            for (tab, animated) in [
                (Tab::Scene, false),
                (Tab::Scene, true),
                (Tab::Curves, true),
                (Tab::Materials, true),
            ] {
                let f = fixture();
                let path = f.dir.path().join("project").join(FILE);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, citrustool_model::testing::cgfx_animated()).unwrap();
                let mut state = state_at(&f, "project/");
                state.sync_form();
                state.open_files(Some(FILE.into()));
                state.tick();
                let mut h = super::super::tests::harness_sized(state, 0.25, size);
                h.state_mut().model_panes[0].expert = true;
                h.run_steps(4);
                if animated {
                    h.state_mut().model_panes[0].choose_animation(Some(0));
                }
                h.state_mut().model_panes[0].open.as_mut().unwrap().tab = tab;
                h.run_steps(8);
                let view = h.get_by_label("Model view").rect();
                // what is painted of it: its ground, in its clip rect
                let seen = h
                    .output()
                    .shapes
                    .iter()
                    .filter(|s| match &s.shape {
                        egui::Shape::Rect(r) => r.rect == view,
                        _ => false,
                    })
                    .map(|s| s.clip_rect.intersect(view).height())
                    .fold(0.0, f32::max);
                out.push((size.x as u32, tab, animated, seen));
            }
        }
        out
    }

    #[test]
    fn the_view_is_not_squeezed() {
        // what showed of it before the kit's larger controls
        let base = [114.0, 80.0, 85.9, 159.3, 248.0, 180.0, 137.9, 204.3];
        let seen = seen_views();
        assert_eq!(seen.len(), base.len());
        let less: Vec<_> = seen
            .iter()
            .zip(base)
            .filter(|((.., now), then)| now < then)
            .collect();
        assert!(less.is_empty(), "{less:?}");
    }

    #[test]
    fn unfolding_the_view_settings_scrolls_to_them() {
        for size in [egui::vec2(1100.0, 700.0), egui::vec2(640.0, 420.0)] {
            let f = fixture();
            super::super::model::tests::with_model(&f);
            let mut state = state_at(&f, "project/");
            state.sync_form();
            state.open_files(Some(FILE.into()));
            state.tick();
            let mut h = super::super::tests::harness_sized(state, 0.25, size);
            h.state_mut().model_panes[0].expert = true;
            h.run_steps(6);
            h.get_by_label("View settings").focus();
            h.run();
            h.key_press(egui::Key::Enter);
            h.run_steps(20);
            assert!(open(&h).view_settings);
            let bar = h
                .get_by_label_contains("changed since unpacking")
                .rect()
                .top();
            let first = h.get_by_label("Show every mesh").rect();
            assert!(first.bottom() <= bar, "{size:?} {first:?} {bar}");
        }
    }

    #[test]
    fn the_sections_do_not_run_into_the_header() {
        for size in [(900.0, 700.0), (1100.0, 700.0), (1440.0, 900.0)].map(egui::Vec2::from) {
            let f = fixture();
            let mut h = file_tab(&f);
            h.set_size(size);
            h.run_steps(6);
            let holds = h.get_by_label_contains("dictionaries in use").rect();
            let header = h.get_by_label("Header").rect();
            assert!(
                holds.right() < header.left() || holds.bottom() < header.top(),
                "{size:?} {holds:?} {header:?}"
            );
        }
    }

    #[test]
    fn frame_and_speed_are_centred_on_their_controls() {
        use egui::accesskit::Role;
        let f = fixture();
        let h = wide_curves_tab(&f);
        for (label, role) in [("Frame", Role::Slider), ("Speed", Role::ComboBox)] {
            let control = h.get_by_role_and_label(role, label).rect();
            let text = h
                .output()
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == label => {
                        Some(t.pos.y + t.galley.rect.center().y)
                    }
                    _ => None,
                })
                .expect(label);
            let off = text - control.center().y;
            assert!(off.abs() < 1.5, "{label} {off}");
        }
    }

    #[test]
    fn loop_stays_on_the_players_row_at_1280() {
        let f = fixture();
        let mut h = wide_curves_tab(&f);
        h.set_size(egui::vec2(1280.0, 800.0));
        h.run_steps(6);
        let speed = h
            .get_by_role_and_label(egui::accesskit::Role::ComboBox, "Speed")
            .rect();
        // the animation list has a Loop of its own, left of the player's
        let loops: Vec<egui::Rect> = h.query_all_by_label("Loop").map(|n| n.rect()).collect();
        assert!(
            loops
                .iter()
                .any(|l| l.left() > speed.right() && (l.center().y - speed.center().y).abs() < 2.0),
            "{speed:?} {loops:?}"
        );
    }

    #[test]
    fn the_background_starts_dark_and_the_gradient_can_be_chosen() {
        use citrustool_model::render::{Background, Settings, background_image};
        let f = fixture();
        let mut h = scene(&f);
        // the view's and a saved picture's corner
        let corners = |h: &H| {
            let open = open(h);
            let (_, shown, ..) = open.asked.as_ref().unwrap();
            [shown.clone(), open.still_settings()].map(|s| background_image(&s, 8, 8).pixels[0])
        };
        let choose = |h: &mut H, word: &str| {
            h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Background")
                .scroll_to_me();
            h.run();
            h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Background")
                .click();
            h.run();
            h.get_by_role_and_label(egui::accesskit::Role::Button, word)
                .click();
            h.run();
        };
        h.get_by_label("View settings").click();
        h.run();
        let dark = super::super::tests::roles_in(&h.ctx, egui::Theme::Dark).surface;
        let ground = dark.to_array();
        assert_eq!(corners(&h), [ground, ground]);
        // another seed: a picture saved has its ground too
        h.state_mut().set_seed(4);
        h.run();
        let other = super::super::tests::roles_in(&h.ctx, egui::Theme::Dark).surface;
        assert_eq!(corners(&h), [other.to_array(); 2]);
        choose(&mut h, "Gradient");
        let own = background_image(&Settings::default(), 8, 8).pixels[0];
        assert_eq!(corners(&h), [own, own], "the renderer's own gradient");
        h.get_by_label("Reset").scroll_to_me();
        h.run();
        h.get_by_label("Reset").click();
        h.run();
        assert_eq!(
            corners(&h),
            [other.to_array(); 2],
            "Reset goes back to Dark"
        );
        assert_eq!(Settings::default().background, Background::Gradient);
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
    fn a_fog_of_the_project_is_chosen_and_goes_with_its_file() {
        use egui::accesskit::Role;
        let f = fixture();
        super::super::model::tests::with_lights(&f);
        let mut h = scene(&f);
        h.get_by_label("View settings").click();
        h.run();
        h.get_by_role_and_label(Role::ComboBox, "Fog")
            .scroll_to_me();
        h.run();
        h.get_by_role_and_label(Role::ComboBox, "Fog").click();
        h.run();
        h.get_by_label("haze, lit.bcres").click();
        h.run();
        let fog = open(&h).settings.fog;
        assert_eq!(fog, Some(open(&h).fogs[0].fog));
        // read again without that file, it is gone from the view too
        let project = f.dir.path().join("project");
        let mut pane = crate::model::ModelPane::open(&project).unwrap();
        pane.choose(FILE, false);
        pane.open.as_mut().unwrap().settings.fog = fog;
        pane.again(false);
        assert_eq!(pane.open.as_ref().unwrap().settings.fog, fog);
        std::fs::remove_file(project.join("0000/romfs/Scene/lit.bcres")).unwrap();
        let mut late = crate::model::ModelPane::open(&project).unwrap();
        late.choose(FILE, false);
        late.open.as_mut().unwrap().settings.fog = fog;
        late.again(false);
        let left = late.open.as_ref().unwrap();
        assert!(left.fogs.is_empty() && left.settings.fog.is_none());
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
    fn export_from_file_tab() {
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
        // under Exports, beside the target, format, options, moves and folder
        for label in ["Exports", "Format", "Moves", "Folder"] {
            harness.get_by_label(label);
        }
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

    /// The model file open in the Materials tab with skin_material chosen there.
    fn material(f: &super::super::tests::Fixture) -> H {
        let mut h = scene(f);
        h.get_by_label("Materials").click();
        h.run();
        h.get_by_label("skin_material").click();
        h.run();
        assert_eq!(open(&h).chosen, Some(Part::Material(0)));
        h
    }

    #[test]
    fn combiner_table_rows() {
        let f = fixture();
        let h = material(&f);
        let rows = super::combiner_rows(&open(&h).models[0].materials[0]);
        let words = |r: &[&str; 6]| r.map(str::to_string);
        assert_eq!(
            rows[0],
            words(&[
                "0",
                "Texture 0",
                "Constant 0",
                "-",
                "Modulate ×2",
                "Replace"
            ])
        );
        for (n, row) in rows.iter().enumerate().skip(1) {
            let n = n.to_string();
            assert_eq!(*row, words(&[&n, "-", "-", "-", "pass", "pass"]));
        }
        for cell in [
            "Texture combiner, skin_material",
            "Source A",
            "Colour op",
            "Alpha op",
            "Texture 0",
            "Modulate ×2",
        ] {
            assert!(h.query_all_by_label(cell).next().is_some(), "{cell}");
        }
        assert_eq!(h.query_all_by_label("pass").count(), 10);
        assert!(h.query_by_label("1 stage").is_some(), "the list counts it");
    }

    #[test]
    fn colour_edit_and_save_to_project() {
        use citrustool_model::patch::{ColorEdit, ColorSlot, Edits, edit};
        let f = fixture();
        let mut h = material(&f);
        let path = f.dir.path().join("project").join(FILE);
        let before = std::fs::read(&path).unwrap();
        // the swatch always with its hex
        assert!(h.query_by_label("Diffuse").is_some());
        let node = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Diffuse, hex");
        assert_eq!(node.value().as_deref(), Some("#8040BF"));
        assert!(
            h.query_by_label("Blend, hex").is_none(),
            "a CGFX has no blend row"
        );
        node.set_text_value_accesskit("#FF0000");
        h.run();
        let o = open(&h);
        let name = o.models[0].name.clone();
        let expect = Edits {
            colors: vec![ColorEdit {
                material: "skin_material".into(),
                slot: ColorSlot::Diffuse,
                rgba: [1.0, 0.0, 0.0, 1.0],
            }],
            ..Edits::default()
        };
        assert_eq!(o.edits, expect);
        assert_eq!(o.models[0].materials[0].diffuse, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(std::fs::read(&path).unwrap(), before, "not yet saved");
        h.get_by_label("Save to project").click_accesskit();
        h.run();
        assert!(open(&h).edits.is_empty(), "{:?}", open(&h).status);
        assert_eq!(
            std::fs::read(&path).unwrap(),
            edit(&before, &name, &expect).unwrap(),
            "the same bytes as the patch"
        );
        h.get_by_label("Restore original").click_accesskit();
        h.run();
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(super::hex([0.5, 0.25, 0.75, 0.5]), "#8040BF80");
        assert_eq!(super::parse_hex("00ff00", 0.5), Some([0.0, 1.0, 0.0, 0.5]));
        assert_eq!(super::parse_hex("#00ff0", 1.0), None);
    }

    /// A BCH (`bytes`) open in the Materials tab in `theme`, its first material chosen; the
    /// fixture, the file's path and the harness.
    fn bch_material(
        theme: egui::Theme,
        bytes: &[u8],
    ) -> (super::super::tests::Fixture, std::path::PathBuf, H) {
        let f = fixture();
        let file = "0000/romfs/Model/thing.bch";
        let path = f.dir.path().join("project").join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        let mut h = super::super::tests::harness(state_at(&f, "project/"));
        h.state_mut().theme = match theme {
            egui::Theme::Light => egui::ThemePreference::Light,
            egui::Theme::Dark => egui::ThemePreference::Dark,
        };
        h.ctx.set_theme(theme);
        h.run();
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("thing.bch").click();
        h.run();
        expert(&mut h);
        h.get_by_label("Materials").click();
        h.run();
        // the material, and its copy for the second layer: the first
        h.get_all_by_label("skin").next().unwrap().click();
        h.run();
        (f, path, h)
    }

    #[test]
    fn a_mesh_without_a_bit_read_has_no_checkbox_to_change() {
        let bytes = crate::model::tests::no_bits();
        let f = fixture();
        let file = "0000/romfs/Model/thing.bch";
        let path = f.dir.path().join("project").join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        for (bytes, disabled) in [(bytes, true), (citrustool_h3d::testing::bch_model(), false)] {
            std::fs::write(&path, &bytes).unwrap();
            let mut h = super::super::tests::harness(state_at(&f, "project/"));
            h.get_by_label("Files (F)").click();
            h.run();
            h.get_by_label("thing.bch").click();
            h.run();
            expert(&mut h);
            let node = h.get_by_label("Show body");
            assert_eq!(node.accesskit_node().is_disabled(), disabled);
        }
    }

    #[test]
    fn bch_blend_row_changes_the_blend_colour() {
        use citrustool_model::patch::{ColorEdit, ColorSlot, Edits};
        let mut s = citrustool_h3d::testing::model_scene();
        s.models[0].materials[0].blend_register = true;
        let before = citrustool_h3d::testing::scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &s);
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let (_f, path, mut h) = bch_material(theme, &before);
            assert_eq!(h.ctx.theme(), theme);
            let node = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Blend, hex");
            // the word 0x80402010, R in the low byte
            assert_eq!(node.value().as_deref(), Some("#10204080"));
            node.set_text_value_accesskit("#00FF00FF");
            h.run();
            let expect = Edits {
                colors: vec![ColorEdit {
                    material: "skin".into(),
                    slot: ColorSlot::Blend,
                    rgba: [0.0, 1.0, 0.0, 1.0],
                }],
                ..Edits::default()
            };
            assert_eq!(open(&h).edits, expect, "{theme:?}");
            h.get_by_label("Save to project").click_accesskit();
            h.run();
            assert!(open(&h).edits.is_empty(), "{:?}", open(&h).status);
            assert_eq!(
                std::fs::read(&path).unwrap(),
                citrustool_model::bch_write::edit(&before, "thing", &expect).unwrap(),
                "{theme:?}"
            );
            assert_eq!(
                open(&h).models[0].materials[0].blend.color,
                [0.0, 1.0, 0.0, 1.0]
            );
        }
    }

    #[test]
    fn bch_import_shows_first_and_saves() {
        use citrustool_model::export::{Format, Options, files};
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let before = citrustool_h3d::testing::bch_model();
            let (f, path, mut h) = bch_material(theme, &before);
            assert_eq!(h.ctx.theme(), theme);
            h.get_by_label("File").click();
            h.run();
            let button = h.get_by_label("Import mesh…");
            assert!(!button.accesskit_node().is_disabled(), "{theme:?}");
            // the model exported at twice its size, read back as if at four times
            let glb = f.dir.path().join("back.glb");
            let o = open(&h);
            let options = Options {
                format: Format::Glb,
                textures: false,
                hidden_meshes: true,
                scale: 2.0,
                ..Options::default()
            };
            let (out, _) = files(&o.models[0], &o.textures, &options, &[]).unwrap();
            std::fs::write(&glb, &out[0].bytes).unwrap();
            let pane = &mut h.state_mut().model_panes[0];
            pane.open.as_mut().unwrap().import_options.scale = Some(4.0);
            pane.start_import(&glb);
            h.run();
            let (summary, bytes) = {
                let pending = open(&h).pending.as_ref().expect("an import waits");
                (pending.summary.clone(), pending.bytes.clone())
            };
            assert!(h.query_by_label(&summary).is_some(), "the report shows");
            assert_eq!(std::fs::read(&path).unwrap(), before, "not yet saved");
            let pane = &mut h.state_mut().model_panes[0];
            pane.open
                .as_mut()
                .unwrap()
                .pending
                .as_mut()
                .unwrap()
                .without_refused = true;
            h.run();
            h.get_by_label("Save to project").click_accesskit();
            h.run();
            assert!(open(&h).pending.is_none(), "{:?}", open(&h).status);
            assert_eq!(
                std::fs::read(&path).unwrap(),
                bytes,
                "{theme:?}: the import's bytes"
            );
            h.get_by_label("Restore original").click_accesskit();
            h.run();
            assert_eq!(std::fs::read(&path).unwrap(), before, "{theme:?}");
        }
    }

    #[test]
    fn the_gui_shows_no_read_only_note_where_bch_writes() {
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let before = citrustool_h3d::testing::bch_model();
            let (_f, _path, mut h) = bch_material(theme, &before);
            assert_eq!(h.ctx.theme(), theme);
            // writes: the colour field takes edits and the file's actions are on offer
            let node = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Diffuse, hex");
            assert!(!node.accesskit_node().is_disabled(), "{theme:?}");
            let field = h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Move U");
            assert!(!field.accesskit_node().is_disabled(), "{theme:?}");
            h.get_by_label("File").click();
            h.run();
            assert!(
                !h.get_by_label("Import mesh…")
                    .accesskit_node()
                    .is_disabled(),
                "{theme:?}"
            );
            // no screen of the model says the file is read-only
            assert!(
                h.query_by_label_contains("read-only").is_none(),
                "{theme:?}"
            );
            assert!(
                h.query_by_label_contains("read only").is_none(),
                "{theme:?}"
            );
        }
    }

    #[test]
    fn bch_edit_tab_moves_a_texture() {
        use citrustool_h3d::testing::{placed_scene, scene};
        use citrustool_model::patch::{Edits, MapEdit};
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let before = scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &placed_scene());
            let (_f, path, mut h) = bch_material(theme, &before);
            h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Move U")
                .set_value_accesskit(0.25);
            h.run();
            let expect = Edits {
                maps: vec![MapEdit {
                    material: "skin".into(),
                    unit: 0,
                    scale: [1.0, 1.0],
                    rotation: 0.0,
                    translation: [0.25, 0.0],
                }],
                ..Edits::default()
            };
            assert_eq!(open(&h).edits, expect, "{theme:?}");
            let map = open(&h).models[0].materials[0].maps[0].clone().unwrap();
            assert_eq!(map.matrix, map.computed_matrix(), "the view moves with it");
            h.get_by_label("Save to project").click_accesskit();
            h.run();
            assert!(open(&h).edits.is_empty(), "{:?}", open(&h).status);
            assert_eq!(
                std::fs::read(&path).unwrap(),
                citrustool_model::bch_write::edit(&before, "thing", &expect).unwrap()
            );
        }
    }

    #[test]
    fn bch_edit_tab_changes_a_colour() {
        use citrustool_model::patch::{ColorEdit, ColorSlot, Edits};
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let before = citrustool_h3d::testing::bch_model();
            let (_f, path, mut h) = bch_material(theme, &before);
            assert_eq!(open(&h).chosen, Some(Part::Material(0)));
            assert_eq!(h.ctx.theme(), theme);
            let node = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Diffuse, hex");
            // the word 0xFF804020, R in the low byte
            assert_eq!(node.value().as_deref(), Some("#204080"));
            node.set_text_value_accesskit("#FF0000");
            h.run();
            let expect = Edits {
                colors: vec![ColorEdit {
                    material: "skin".into(),
                    slot: ColorSlot::Diffuse,
                    rgba: [1.0, 0.0, 0.0, 1.0],
                }],
                ..Edits::default()
            };
            assert_eq!(open(&h).edits, expect, "{theme:?}");
            assert_eq!(std::fs::read(&path).unwrap(), before, "not yet saved");
            h.get_by_label("Save to project").click_accesskit();
            h.run();
            assert!(open(&h).edits.is_empty(), "{:?}", open(&h).status);
            assert_eq!(
                std::fs::read(&path).unwrap(),
                citrustool_model::bch_write::edit(&before, "thing", &expect).unwrap(),
                "{theme:?}: the same bytes as the patch"
            );
            assert_eq!(
                open(&h).models[0].materials[0].diffuse,
                [1.0, 0.0, 0.0, 1.0]
            );
            h.get_by_label("Restore original").click_accesskit();
            h.run();
            assert_eq!(std::fs::read(&path).unwrap(), before, "{theme:?}");
        }
    }

    #[test]
    fn texture_transform_edit() {
        let f = fixture();
        let mut h = material(&f);
        h.get_all_by_role_and_label(egui::accesskit::Role::SpinButton, "Scale U")
            .next()
            .unwrap()
            .set_value_accesskit(3.0);
        h.run();
        let o = open(&h);
        assert_eq!(o.edits.maps.len(), 1);
        let e = &o.edits.maps[0];
        assert_eq!((e.material.as_str(), e.unit), ("skin_material", 0));
        assert_eq!(e.scale, [3.0, 1.0]);
        assert_eq!(
            o.models[0].materials[0].maps[0].as_ref().unwrap().scale,
            [3.0, 1.0]
        );
    }

    #[test]
    fn light_table_plotted() {
        let f = fixture();
        let h = material(&f);
        let name = "Light table D0, Lut_set/glow";
        assert!(
            h.query_by_role_and_label(egui::accesskit::Role::Image, name)
                .is_some()
        );
        for line in ["D0", "256 entries, by N·V, from 0 to 1", "yes"] {
            assert!(
                h.query_all_by_label_contains(line).next().is_some(),
                "{line}"
            );
        }
    }

    #[test]
    fn material_focus_reaches_the_painter() {
        let f = fixture();
        let h = material(&f);
        let o = open(&h);
        assert_eq!(o.settings.focus, Some(Focus::Material(0)));
        assert_eq!(o.asked.as_ref().unwrap().1.focus, Some(Focus::Material(0)));
        assert_eq!(o.map, Some((0, 0)), "its first map on the right");
        assert!(o.map_picture.is_some());
        assert_eq!(o.still_settings().focus, None);
        assert_eq!(h.query_all_by_label("Model view").count(), 1);
    }

    #[test]
    fn all_models_refuses_edits() {
        use citrustool_model::scene::Model;
        let f = fixture();
        let mut h = scene(&f);
        // a file of two models gets the joined entry, as a file read does
        let o = h.state_mut().model_panes[0].open.as_mut().unwrap();
        let first = (*o.models[0]).clone();
        let mut second = first.clone();
        second.name = "second".into();
        let joined = Model::joined(crate::model::ALL_MODELS, &[first, second.clone()]);
        o.models.push(std::sync::Arc::new(second));
        o.models.push(std::sync::Arc::new(joined));
        h.run();
        h.get_by_label(crate::model::ALL_MODELS).click();
        h.run();
        assert_eq!(open(&h).selected, 2);
        h.get_by_label("Materials").click();
        h.run();
        assert!(
            h.query_all_by_label_contains("All models is only a view")
                .next()
                .is_some()
        );
        let hex = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Diffuse, hex");
        assert!(hex.accesskit_node().is_disabled());
        assert!(h.query_by_label("Save to project").is_none());
        let spin = h
            .get_all_by_role_and_label(egui::accesskit::Role::SpinButton, "Scale U")
            .next()
            .unwrap();
        assert!(spin.accesskit_node().is_disabled());
    }

    #[test]
    fn only_constants_a_working_stage_reads() {
        use citrustool_model::scene::Source;
        let f = fixture();
        let mut h = material(&f);
        assert!(h.query_by_label("Constant 0, hex").is_some());
        let o = h.state_mut().model_panes[0].open.as_mut().unwrap();
        let model = std::sync::Arc::make_mut(&mut o.models[0]);
        model.materials[0].stages[0].color_sources[1] = Source::Primary;
        h.run();
        // the idle stages hold constant 0 too, but read nothing
        assert!(h.query_by_label("Constant 0, hex").is_none());
    }

    #[test]
    fn rows_and_plots_are_worked_out_once_a_material() {
        let f = fixture();
        let mut h = material(&f);
        let cache = open(&h).material_cache.clone().unwrap();
        assert_eq!(cache.rows.len(), 6);
        assert_eq!(cache.plots.len(), 1);
        assert_eq!(cache.plots[0].1.as_ref().unwrap().len(), 256);
        h.run();
        let again = open(&h).material_cache.clone().unwrap();
        assert!(std::sync::Arc::ptr_eq(&cache.rows, &again.rows));
        assert!(std::sync::Arc::ptr_eq(&cache.plots, &again.plots));
        // the file read again: the light tables may be others at the same place in memory
        h.state_mut().model_panes[0].again(false);
        h.run();
        let read = open(&h).material_cache.clone().unwrap();
        assert_eq!(read.key.3, 1);
        assert!(!std::sync::Arc::ptr_eq(&cache.plots, &read.plots));
        let o = h.state_mut().model_panes[0].open.as_mut().unwrap();
        std::sync::Arc::make_mut(&mut o.models[0]).materials[0].stages[1].color_scale = 2.0;
        h.run();
        let changed = open(&h).material_cache.clone().unwrap();
        assert!(!std::sync::Arc::ptr_eq(&cache.rows, &changed.rows));
        assert_eq!(changed.rows[1][4], "Replace ×2");
    }

    #[test]
    fn a_hex_that_does_not_read_says_so() {
        let f = fixture();
        let mut h = material(&f);
        let node = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Diffuse, hex");
        node.focus();
        h.run();
        h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Diffuse, hex")
            .set_text_value_accesskit("#12345");
        h.run();
        assert!(open(&h).edits.is_empty());
        assert!(h.query_by_label("Six or eight hex digits").is_some());
    }

    #[test]
    fn the_columns_fit_a_narrow_window() {
        for total in [200.0, 320.0, 480.0, 700.0, 1440.0] {
            let [left, middle, right] = super::material_widths(total, 8.0);
            assert!(left + middle + right + 16.0 <= total + 0.01, "{total}");
            assert!(left >= 0.0 && middle >= 0.0 && right >= 0.0);
        }
        let [_, middle, _] = super::material_widths(480.0, 8.0);
        assert!(middle >= 120.0);
    }

    #[test]
    fn constant_edit_and_save_to_project() {
        use citrustool_model::patch::{ColorEdit, ColorSlot, Edits, edit};
        let f = fixture();
        let mut h = material(&f);
        let path = f.dir.path().join("project").join(FILE);
        let before = std::fs::read(&path).unwrap();
        let node = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Constant 0, hex");
        assert_eq!(node.value().as_deref(), Some("#00FF00"));
        node.set_text_value_accesskit("#0000FF");
        h.run();
        let o = open(&h);
        let name = o.models[0].name.clone();
        let expect = Edits {
            colors: vec![ColorEdit {
                material: "skin_material".into(),
                slot: ColorSlot::Constant(0),
                rgba: [0.0, 0.0, 1.0, 1.0],
            }],
            ..Edits::default()
        };
        assert_eq!(o.edits, expect);
        h.get_by_label("Save to project").click_accesskit();
        h.run();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            edit(&before, &name, &expect).unwrap()
        );
    }

    #[test]
    fn the_tab_opens_on_a_material_and_keeps_the_scene_choice() {
        let f = fixture();
        let mut h = scene(&f);
        h.get_by_label("arm").click_accesskit();
        h.run();
        h.get_by_label("Materials").click();
        h.run();
        assert!(h.query_by_label("Material skin_material").is_some());
        let o = open(&h);
        assert_eq!(o.chosen, Some(Part::Bone(1)), "the scene's choice stays");
        assert_eq!(o.settings.focus, Some(Focus::Bone(1)));
        let painted = |h: &H| open(h).asked.as_ref().unwrap().1.focus;
        assert_eq!(painted(&h), Some(Focus::Material(0)), "the view follows");
        assert!(o.map_picture.is_some());
        h.get_by_label("Scene").click();
        h.run();
        assert!(h.query_by_label("Bone arm").is_some());
        assert_eq!(painted(&h), Some(Focus::Bone(1)), "the scene's focus again");
        // a mesh shows its own material
        h.state_mut().model_panes[0]
            .open
            .as_mut()
            .unwrap()
            .choose_part(Some(Part::Mesh(0)));
        h.get_by_label("Materials").click();
        h.run();
        assert!(h.query_by_label("Material skin_material").is_some());
        assert_eq!(open(&h).chosen, Some(Part::Mesh(0)));
    }

    /// The animated file in the Animation curves tab with `wave` playing.
    fn curves_tab(f: &super::super::tests::Fixture) -> H {
        let mut h = animated_harness(f);
        expert(&mut h);
        h.get_by_label("Animation curves").click();
        h.run();
        super::super::model::tests::choose_wave(&mut h);
        h.run();
        h
    }

    fn curves_of(h: &H) -> &crate::model::Curves {
        open(h).curves.as_ref().unwrap()
    }

    /// Shows only the track `channel` of `target`, its keys listed.
    fn show_track(h: &mut H, target: &str, channel: &str) {
        let o = h.state_mut().model_panes[0].open.as_mut().unwrap();
        let c = o.curves.as_mut().unwrap();
        let n = c
            .tracks
            .iter()
            .position(|(_, t)| super::track_name(t) == format!("{target} {channel}"))
            .unwrap_or_else(|| panic!("no {target} {channel}"));
        c.shown = vec![n];
        c.keys = Some(n);
        h.run();
    }

    #[test]
    fn tracks_grouped_by_target() {
        let f = fixture();
        let mut h = curves_tab(&f);
        let groups = |h: &H| -> Vec<(String, String, usize)> {
            curves_of(h)
                .groups
                .iter()
                .map(|(n, w, l)| (n.clone(), w.clone(), l.len()))
                .collect()
        };
        // a bone's word is the parts it moves: arm all three, root (baked) turns and moves
        assert_eq!(
            groups(&h),
            [
                ("arm".into(), "T R S".into(), 3),
                ("root".into(), "T R".into(), 7)
            ]
        );
        h.get_by_label("arm, T R S");
        h.get_by_label("root, T R");
        assert_eq!(curves_of(&h).shown, [0], "the first track shows");
        for (line, word) in [("shine 0.1 s", "material"), ("blink 0.1 s", "visibility")] {
            h.get_by_label(line).click();
            h.run();
            let g = groups(&h);
            assert!(
                !g.is_empty() && g.iter().all(|(_, w, _)| w == word),
                "{g:?}"
            );
            let (name, _, _) = &g[0];
            h.get_by_label(&format!("{name}, {word}"));
        }
    }

    #[test]
    fn keys_table_of_a_hermite_track() {
        let f = fixture();
        let mut h = curves_tab(&f);
        show_track(&mut h, "arm", "rotate Z");
        h.get_by_label("Keys, arm rotate Z");
        // radians in the file, degrees in the table
        h.get_by_label("0.0°");
        h.get_by_label("57.3°");
        assert_eq!(h.get_all_by_label("Hermite").count(), 2);
        assert_eq!(h.get_all_by_label("0.00").count(), 4, "slopes in and out");
        assert!(
            h.get_all_by_label("10").count() >= 1,
            "the last key's frame"
        );
    }

    #[test]
    fn baked_track_line() {
        let f = fixture();
        let mut h = curves_tab(&f);
        show_track(&mut h, "root", "rotate X");
        h.get_by_label("Keys, root rotate X");
        // the tree's word and the table's line
        assert!(h.get_all_by_label("baked, 2 frames").count() >= 1);
        assert!(h.query_by_label("Hermite").is_none());
    }

    #[test]
    fn flags_list_their_changes() {
        let f = fixture();
        let mut h = curves_tab(&f);
        h.get_by_label("blink 0.1 s").click();
        h.run();
        let c = curves_of(&h);
        let super::TrackCurve::Flags(flags) = &c.tracks[0].1.curve else {
            panic!("blink holds flags");
        };
        let changes = flags.values.windows(2).filter(|w| w[0] != w[1]).count();
        h.get_by_label(&citrustool::front::text::count(
            changes, "change", "changes",
        ));
        let first = if flags.values[0] { "shown" } else { "hidden" };
        assert!(h.get_all_by_label(first).count() >= 1);
    }

    #[test]
    fn curves_sampled_once_per_choice() {
        let f = fixture();
        let mut h = curves_tab(&f);
        assert_eq!(open(&h).sampled, 1, "the first track, once");
        assert_eq!(curves_of(&h).samples[&0].len(), 11, "a point a frame");
        h.state_mut().model_panes[0]
            .open
            .as_mut()
            .unwrap()
            .player
            .running = true;
        for _ in 0..5 {
            h.step();
        }
        assert_eq!(open(&h).sampled, 1, "playing samples nothing again");
        h.state_mut().model_panes[0]
            .open
            .as_mut()
            .unwrap()
            .player
            .running = false;
        h.get_by_label("rotate Z").click();
        h.run();
        assert_eq!(curves_of(&h).shown, [0, 1]);
        assert_eq!(open(&h).sampled, 2);
        h.run();
        assert_eq!(open(&h).sampled, 2);
        h.get_by_label("shine 0.1 s").click();
        h.run();
        assert_eq!(open(&h).sampled, 3, "another animation, its first track");
    }

    #[test]
    fn playhead_follows_the_player() {
        let f = fixture();
        let mut h = curves_tab(&f);
        let at = |h: &H| {
            h.get_by_label("Curves of arm scale X")
                .accesskit_node()
                .numeric_value()
        };
        assert_eq!(at(&h), Some(0.0));
        h.state_mut().model_panes[0]
            .open
            .as_mut()
            .unwrap()
            .player
            .frame = 4.0;
        h.run();
        assert_eq!(at(&h), Some(4.0));
        // a click on the curves moves the player there: the middle of 10 frames
        h.get_by_label("Curves of arm scale X").click();
        h.run();
        let player = &open(&h).player;
        assert_eq!(player.frame, 5.0);
        assert!(!player.running);
        h.get_by_label("Frame 5 / 10");
    }

    /// The animated BCH open in the Animation curves tab, `wave` playing, the track `arm
    /// rotate Z` listed; the fixture, the file's path and the harness.
    fn bch_curves() -> (super::super::tests::Fixture, std::path::PathBuf, H) {
        let f = fixture();
        let file = "0000/romfs/Model/thing.bch";
        let path = f.dir.path().join("project").join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, citrustool_h3d::testing::bch_animated()).unwrap();
        let state = state_at(&f, "project/");
        let mut h = super::super::tests::harness_sized(state, 0.25, egui::vec2(1440.0, 1000.0));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("thing.bch").click();
        h.run();
        expert(&mut h);
        h.get_by_label("Animation curves").click();
        h.run();
        let wave = open(&h)
            .player
            .choices
            .iter()
            .position(|c| c.name == "wave")
            .unwrap();
        h.state_mut().model_panes[0].choose_animation(Some(wave));
        h.run();
        show_track(&mut h, "arm", "rotate Z");
        (f, path, h)
    }

    /// The value of key `k` of `arm rotate Z` in the file's bytes.
    fn turn_at(bytes: &[u8], k: usize) -> f32 {
        let played = citrustool_model::bch::animations(bytes).unwrap();
        let track = citrustool_model::inspect::tracks(&played[0])
            .into_iter()
            .find(|t| t.channel == "rotate Z")
            .unwrap();
        let citrustool_model::inspect::TrackCurve::Keys(c) = track.curve else {
            panic!("keys")
        };
        c.segments[0].keys[k].value
    }

    #[test]
    fn a_bch_key_is_written_from_the_curves_tab_and_put_back() {
        let (_f, path, mut h) = bch_curves();
        h.get_by_label("Click a key above to change its frame or value.");
        // the second key, a quarter turn
        h.get_by_label("90.0°").click();
        h.run();
        let c = curves_of(&h);
        assert_eq!(c.row, Some(1));
        assert_eq!((c.key_frame.as_str(), c.key_value.as_str()), ("20", "90"));
        let node = h.get_by_label("Write key");
        assert!(!node.accesskit_node().is_disabled());
        h.state_mut().model_panes[0]
            .open
            .as_mut()
            .unwrap()
            .curves
            .as_mut()
            .unwrap()
            .key_value = "45".into();
        h.run();
        h.get_by_label("Write key").click();
        h.run();
        let now = std::fs::read(&path).unwrap();
        assert_eq!(turn_at(&now, 1), 45f32.to_radians());
        let o = open(&h);
        assert!(
            matches!(&o.status, Some(crate::state::Status::Info(s)) if s.contains("Saved to")),
            "{:?}",
            o.status
        );
        // the tab as it was: the track and the key, its value as now stored
        let c = curves_of(&h);
        assert_eq!(c.row, Some(1));
        assert_eq!(c.key_value, "45");
        h.get_by_label("45.0°");
        h.get_all_by_label("Restore original")
            .last()
            .unwrap()
            .click();
        h.run();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            citrustool_h3d::testing::bch_animated()
        );
    }

    #[test]
    fn a_key_as_stored_writes_nothing_and_staged_changes_hold_the_buttons() {
        let (_f, path, mut h) = bch_curves();
        h.get_by_label("90.0°").click();
        h.run();
        h.get_by_label("Write key").click();
        h.run();
        assert!(
            matches!(&open(&h).status, Some(crate::state::Status::Info(s)) if s.contains("Nothing to write")),
            "{:?}",
            open(&h).status
        );
        assert_eq!(
            std::fs::read(&path).unwrap(),
            citrustool_h3d::testing::bch_animated()
        );
        h.state_mut().model_panes[0]
            .open
            .as_mut()
            .unwrap()
            .edits
            .shown
            .push(("body".into(), false));
        h.run();
        assert!(h.get_by_label("Write key").accesskit_node().is_disabled());
    }

    #[test]
    fn a_key_of_an_animation_in_another_file_goes_into_that_file() {
        let f = fixture();
        let dir = f.dir.path().join("project");
        let model = dir.join("0000/romfs/Model/thing.bch");
        let other = dir.join("0000/romfs/Anim/moves.bch");
        for p in [&model, &other] {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        }
        std::fs::write(&model, citrustool_h3d::testing::bch_model()).unwrap();
        std::fs::write(&other, citrustool_h3d::testing::bch_animated()).unwrap();
        let state = state_at(&f, "project/");
        let mut h = super::super::tests::harness_sized(state, 0.25, egui::vec2(1440.0, 1000.0));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("thing.bch").click();
        h.run();
        expert(&mut h);
        h.get_by_label("Animation curves").click();
        h.run();
        let wave = open(&h)
            .player
            .choices
            .iter()
            .position(|c| c.name == "wave" && c.file.ends_with("moves.bch"))
            .expect("wave from the other file");
        h.state_mut().model_panes[0].choose_animation(Some(wave));
        h.run();
        show_track(&mut h, "arm", "rotate Z");
        h.get_by_label("90.0°").click();
        h.run();
        h.state_mut().model_panes[0]
            .open
            .as_mut()
            .unwrap()
            .curves
            .as_mut()
            .unwrap()
            .key_value = "30".into();
        h.run();
        h.get_by_label("Write key").click();
        h.run();
        assert_eq!(
            turn_at(&std::fs::read(&other).unwrap(), 1),
            30f32.to_radians()
        );
        assert_eq!(
            std::fs::read(&model).unwrap(),
            citrustool_h3d::testing::bch_model()
        );
    }

    #[test]
    fn a_bch_constant_track_says_why_its_keys_are_not_written() {
        let (_f, _path, mut h) = bch_curves();
        show_track(&mut h, "arm", "translate Y");
        h.get_by_label("Edit keys: a constant has no keys");
    }

    #[test]
    fn edit_keys_is_not_yet() {
        let f = fixture();
        let h = curves_tab(&f);
        h.get_by_label("Edit keys: Not yet");
        // today's player stays here
        h.get_by_label("Play");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Loop");
        h.get_by_label("Speed");
        h.get_by_label("Fit");
    }

    /// [`curves_tab`] in a window of 1440 × 900.
    fn wide_curves_tab(f: &super::super::tests::Fixture) -> H {
        let path = f.dir.path().join("project").join(FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, citrustool_model::testing::cgfx_animated()).unwrap();
        let state = state_at(f, "project/");
        let mut h = super::super::tests::harness_sized(state, 0.25, egui::vec2(1440.0, 900.0));
        h.get_by_label("Files (F)").click();
        h.run();
        open_file(&mut h);
        expert(&mut h);
        h.get_by_label("Animation curves").click();
        h.run();
        super::super::model::tests::choose_wave(&mut h);
        h.run();
        h
    }

    /// A track of `keys` keys, one a frame, each of a value of its own.
    fn long_track(keys: usize) -> citrustool_model::inspect::Track {
        use citrustool_model::anim::{Curve, Key, Segment};
        let keys = (0..keys)
            .map(|k| Key {
                frame: k as f32,
                value: 1000.0 + k as f32,
                ..Key::default()
            })
            .collect();
        citrustool_model::inspect::Track {
            target: super::TrackTarget::Bone("arm".into()),
            channel: "translate X".into(),
            curve: super::TrackCurve::Keys(Curve {
                segments: vec![Segment {
                    interpolation: super::Interpolation::Linear,
                    keys,
                    ..Segment::default()
                }],
                ..Curve::default()
            }),
        }
    }

    #[test]
    fn a_long_keys_table_scrolls_to_its_last_row() {
        let f = fixture();
        let mut h = wide_curves_tab(&f);
        {
            let o = h.state_mut().model_panes[0].open.as_mut().unwrap();
            let c = o.curves.as_mut().unwrap();
            let mut tracks = (*c.tracks).clone();
            tracks[0].1 = long_track(200);
            c.tracks = std::sync::Arc::new(tracks);
            c.samples.clear();
            c.tables.clear();
        }
        h.run();
        h.get_by_label("1000.000").hover();
        h.run();
        for _ in 0..40 {
            h.event(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -400.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: egui::Modifiers::NONE,
            });
            h.step();
        }
        h.run();
        let bottom = h.ctx.content_rect().bottom();
        let last = h.get_by_label("1199.000").rect();
        assert!(last.bottom() <= bottom, "{last:?} below {bottom}");
    }

    #[test]
    fn fit_and_frame_sit_on_the_chips_row() {
        let f = fixture();
        let h = wide_curves_tab(&f);
        let y = |label: &str| h.get_by_label(label).rect().center().y;
        let chips = y("arm scale X");
        assert!((y("Fit") - chips).abs() < 6.0, "Fit beside the chips");
        assert!(
            (y("Frame 0 / 10") - chips).abs() < 6.0,
            "the frame beside the chips"
        );
        assert!(h.get_by_label("Fit").rect().left() > h.get_by_label("arm scale X").rect().right());
        let play = y("Play");
        let looping = h
            .get_by_role_and_label(egui::accesskit::Role::Button, "Loop")
            .rect()
            .center()
            .y;
        assert!((play - looping).abs() < 6.0, "the player on one line");
    }

    #[test]
    fn hermite_slopes_of_a_rotation_in_degrees() {
        use citrustool_model::anim::{Curve, Key, Segment};
        let track = citrustool_model::inspect::Track {
            target: super::TrackTarget::Bone("arm".into()),
            channel: "rotate Z".into(),
            curve: super::TrackCurve::Keys(Curve {
                segments: vec![Segment {
                    interpolation: super::Interpolation::Hermite,
                    keys: vec![Key {
                        frame: 0.0,
                        value: 0.5,
                        in_slope: 0.1,
                        out_slope: -0.2,
                    }],
                    ..Segment::default()
                }],
                ..Curve::default()
            }),
        };
        let crate::model::KeyTable::Keys { rows, frames } = super::key_table(&track) else {
            panic!("keys");
        };
        assert_eq!(frames, [0.0]);
        assert_eq!(rows[0], ["0", "28.6°", "Hermite", "5.73", "-11.46"]);
    }

    #[test]
    fn groups_open_by_their_own_name() {
        let f = fixture();
        let mut h = curves_tab(&f);
        h.get_by_label("arm, T R S").click();
        h.run();
        assert!(h.query_by_label("scale X").is_none(), "arm folded");
        h.get_by_label("shine 0.1 s").click();
        h.run();
        let channel = curves_of(&h).tracks[0].1.channel.clone();
        assert!(
            h.query_by_role_and_label(egui::accesskit::Role::CheckBox, &channel)
                .is_some(),
            "another animation's first group is open"
        );
    }

    #[test]
    fn zoom_keeps_its_width_at_the_edge() {
        // 5 frames widened by half around frame 9: 7.5 frames, shifted back inside 0 to 10
        assert_eq!(
            super::zoom(Some((5.0, 10.0)), 10.0, 9.0, 1.5),
            Some((2.5, 10.0))
        );
        assert_eq!(super::zoom(None, 10.0, 5.0, 0.5), Some((2.5, 7.5)));
        assert_eq!(
            super::zoom(Some((2.0, 8.0)), 10.0, 5.0, 2.0),
            None,
            "all of it"
        );
        assert_eq!(
            super::zoom(Some((4.0, 6.0)), 10.0, 5.0, 0.5),
            Some((4.0, 6.0)),
            "no closer than 2 frames"
        );
    }

    #[test]
    fn a_click_on_a_still_animation_stays_in_its_frames() {
        // frames 2 to 10 in view over 100 pixels from x 0: the middle is frame 6
        assert_eq!(super::frame_at_x(50.0, 0.0, 100.0, (2.0, 10.0), 10.0), 6.0);
        assert_eq!(super::frame_at_x(50.0, 0.0, 100.0, (2.0, 10.0), 0.0), 0.0);
        assert_eq!(super::frame_at_x(50.0, 0.0, 100.0, (2.0, 10.0), 4.0), 4.0);
        assert_eq!(super::frame_at_x(-20.0, 0.0, 100.0, (0.0, 10.0), 10.0), 0.0);
    }

    #[test]
    fn end_labels_carry_the_unit_when_units_mix() {
        let f = fixture();
        let h = curves_tab(&f);
        let c = curves_of(&h);
        let named = |name: &str| {
            c.tracks
                .iter()
                .find(|(_, t)| super::track_name(t) == name)
                .map(|(_, t)| t.clone())
                .unwrap()
        };
        let (turn, scale, shift) = (
            named("arm rotate Z"),
            named("arm scale X"),
            named("arm translate Y"),
        );
        assert_eq!(super::end_label(&turn, true), "arm rotate Z, °");
        assert_eq!(super::end_label(&scale, true), "arm scale X, ×");
        assert_eq!(super::end_label(&shift, true), "arm translate Y, units");
        assert_eq!(super::end_label(&turn, false), "arm rotate Z");
        // a baked rotation is a quaternion: no unit
        let quat = named("root rotate W");
        assert_eq!(super::end_label(&quat, true), "root rotate W");
        // units mix only when the lines differ
        assert!(super::units_mix([&turn, &scale]));
        assert!(!super::units_mix([&turn, &turn]));
        assert!(!super::units_mix([&quat, &quat]));
        assert!(super::units_mix([&quat, &shift]));
    }

    #[test]
    fn a_cut_cell_shows_its_whole_text_on_hover() {
        let f = fixture();
        let mut h = wide_curves_tab(&f);
        let long = "a_texture_with_a_name_much_longer_than_its_cell";
        {
            use citrustool_model::anim::{Curve, Key, Segment};
            let o = h.state_mut().model_panes[0].open.as_mut().unwrap();
            let c = o.curves.as_mut().unwrap();
            let mut tracks = (*c.tracks).clone();
            tracks[0].1 = citrustool_model::inspect::Track {
                target: super::TrackTarget::Material("m".into()),
                channel: "map 0 texture".into(),
                curve: super::TrackCurve::Texture(
                    Curve {
                        segments: vec![Segment {
                            interpolation: super::Interpolation::Step,
                            keys: vec![Key::default()],
                            ..Segment::default()
                        }],
                        ..Curve::default()
                    },
                    [String::from(long)].into(),
                ),
            };
            c.tracks = std::sync::Arc::new(tracks);
            c.samples.clear();
            c.tables.clear();
        }
        h.run();
        let cell = format!("0, {long}");
        assert!(h.query_by_label(&cell).is_some());
        h.get_by_label(&cell).hover();
        h.run_steps(6);
        assert!(
            h.get_all_by_label(&cell).count() >= 2,
            "the whole text shows as a tooltip too"
        );
    }

    #[test]
    fn narrow_chips_wrap_before_the_frame_and_fit() {
        let f = fixture();
        let path = f.dir.path().join("project").join(FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, citrustool_model::testing::cgfx_animated()).unwrap();
        let state = state_at(&f, "project/");
        let mut h = super::super::tests::harness_sized(state, 0.25, egui::vec2(1024.0, 768.0));
        h.get_by_label("Files (F)").click();
        h.run();
        open_file(&mut h);
        expert(&mut h);
        h.get_by_label("Animation curves").click();
        h.run();
        super::super::model::tests::choose_wave(&mut h);
        h.run();
        {
            let o = h.state_mut().model_panes[0].open.as_mut().unwrap();
            o.curves.as_mut().unwrap().shown = vec![0, 1, 2, 3, 4, 5];
        }
        h.run();
        let frame = h.get_by_label("Frame 0 / 10").rect();
        let fit = h.get_by_label("Fit").rect();
        let names: Vec<String> = curves_of(&h).tracks[..6]
            .iter()
            .map(|(_, t)| super::track_name(t))
            .collect();
        let chips: Vec<egui::Rect> = names.iter().map(|n| h.get_by_label(n).rect()).collect();
        for (name, chip) in names.iter().zip(&chips) {
            assert!(
                chip.right() <= frame.left() && !chip.intersects(fit),
                "{name} {chip:?} runs under the frame {frame:?}"
            );
        }
        assert!(
            chips.iter().any(|c| c.top() > chips[0].bottom()),
            "the chips wrap"
        );
    }

    #[test]
    fn key_rows_are_made_once_a_track() {
        let f = fixture();
        let mut h = curves_tab(&f);
        let first = curves_of(&h).tables[&0].clone();
        h.state_mut().model_panes[0]
            .open
            .as_mut()
            .unwrap()
            .player
            .frame = 5.0;
        h.run();
        assert!(std::sync::Arc::ptr_eq(&first, &curves_of(&h).tables[&0]));
    }

    #[test]
    fn space_plays_after_a_click_on_the_curves() {
        let f = fixture();
        let mut h = curves_tab(&f);
        h.get_by_label("Curves of arm scale X").click();
        h.run();
        assert!(!open(&h).player.running);
        h.key_press(egui::Key::Space);
        h.run_steps(2);
        assert!(open(&h).player.running, "Space plays");
        h.key_press(egui::Key::Space);
        h.run_steps(2);
        assert!(!open(&h).player.running, "and pauses");
        let whole = open(&h).player.frame.floor();
        h.key_press(egui::Key::ArrowRight);
        h.run_steps(2);
        let next = (whole + 1.0).min(open(&h).player.frames);
        assert_eq!(open(&h).player.frame, next, "Right steps a frame");
    }

    #[test]
    fn playback_stops_on_file_change_in_the_curves_tab() {
        use super::super::model::tests::{OTHER, choose_wave, two_files_harness};
        let f = fixture();
        let mut h = two_files_harness(&f);
        expert(&mut h);
        h.get_by_label("Animation curves").click();
        h.run();
        choose_wave(&mut h);
        h.key_press(egui::Key::Space);
        h.run_steps(2);
        assert!(open(&h).player.running);
        assert!(
            open(&h)
                .curves
                .as_ref()
                .is_some_and(|c| !c.tracks.is_empty())
        );
        h.get_by_label(shortcut!("Show files (", " B)")).click();
        h.run_steps(2);
        h.get_by_label("other.bcres").click();
        h.run();
        h.run();
        let o = open(&h);
        assert_eq!(o.path, OTHER);
        assert!(!o.player.running && o.player.chosen.is_none());
        assert!(o.curves.as_ref().is_none_or(|c| c.tracks.is_empty()));
        open_file(&mut h);
        h.run();
        assert!(!open(&h).player.running, "nor when it comes back");
    }

    /// The four tabs in every look, the Scene tab with its settings folded out too, to
    /// `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_model_expert_tabs() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        let path = f.dir.path().join("project").join(FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, citrustool_model::testing::cgfx_animated()).unwrap();
        for (look, theme, seed, size) in super::super::tests::looks() {
            let mut h = super::super::audio::tests::gpu_file(&f, FILE, (theme, seed, size));
            h.state_mut().model_panes[0].expert = true;
            h.run_steps(2);
            super::super::model::tests::show_a_figure(&mut h);
            let pane = &mut h.state_mut().model_panes[0];
            let mut choices = pane.open.as_ref().unwrap().player.choices.iter();
            let wave = choices.position(|c| c.name == "wave");
            pane.choose_animation(wave);
            for tab in Tab::ALL {
                for settings in [false, true] {
                    if settings && tab != Tab::Scene {
                        continue;
                    }
                    {
                        let open = h.state_mut().model_panes[0].open.as_mut().unwrap();
                        open.tab = tab;
                        open.view_settings = settings;
                        open.player.frame = 4.0;
                        open.choose_part((tab == Tab::Scene).then_some(Part::Bone(1)));
                    }
                    h.run_steps(5);
                    let name = tab.label().replace(' ', "-").to_lowercase();
                    let more = if settings { "-settings" } else { "" };
                    h.render()
                        .unwrap()
                        .save(dir.join(format!("{look}model-expert-{name}{more}.png")))
                        .unwrap();
                }
            }
        }
    }

    /// The model file open in the expert's File tab.
    fn file_tab(f: &super::super::tests::Fixture) -> H {
        let mut h = scene(f);
        h.get_by_label("File").click();
        h.run();
        h
    }

    #[test]
    fn file_tab_sections() {
        let f = fixture();
        let h = file_tab(&f);
        for label in [
            "Sections",
            "Block",
            "Offset",
            "Size",
            "Holds",
            "CGFX header",
            "DATA",
            "Models",
            "Lookup tables",
            "Header",
            "Vertices",
            "Triangles",
            "Bones",
            "Shaders",
            "Writing back",
            "Exports",
            "Used by",
            // what each dictionary holds, and how many of the slots are in use
            "2 (CMDL)",
            "1 (TXOB)",
            "1 (LUTS)",
            "3 of 16 dictionaries in use",
            // nothing else in this project
            "No other file of this project is known to use this model.",
        ] {
            assert!(h.query_by_label(label).is_some(), "{label}");
        }
        // the tab and the header row
        assert_eq!(h.query_all_by_label("Materials").count(), 2);
        // the dictionary, the header row and the export's group
        assert_eq!(h.query_all_by_label("Textures").count(), 3);
        // the header's magic and revision, as the file states them
        assert!(h.query_all_by_label_contains("CGFX, v0x").next().is_some());
        // the sections and their lines are worked out once a read, not each frame
        let open = open(&h);
        assert_eq!(open.section_holds.len(), open.sections.len());
        assert_eq!(open.section_holds[2], "2 (CMDL)");
        assert_eq!(
            open.sections,
            citrustool_model::inspect::sections(&cgfx_model())
        );
        // what writing back does, said in words
        for line in [
            "Colour edits are patches",
            "Meshes from glTF: same buffers or appended",
            "The original is kept for Restore original.",
        ] {
            assert!(
                h.query_all_by_label_contains(line).next().is_some(),
                "{line}"
            );
        }
    }

    #[test]
    fn info_moved_to_the_file_tab() {
        let f = fixture();
        let h = file_tab(&f);
        assert!(h.query_by_label("Read again").is_some());
        assert!(h.query_all_by_label_contains("as RGBA").next().is_some());
    }

    #[test]
    fn import_flow_moved() {
        let f = fixture();
        let mut h = file_tab(&f);
        let path = f
            .dir
            .path()
            .join("project")
            .join(super::super::model::tests::FILE);
        let before = std::fs::read(&path).unwrap();
        // the options and the button before a mesh is chosen
        for label in ["Up in the file", "Exported at scale", "Import mesh…"] {
            assert!(h.query_by_label(label).is_some(), "{label}");
        }
        pending_import(&mut h, &f);
        let (summary, bytes) = {
            let pending = open(&h).pending.as_ref().unwrap();
            (pending.summary.clone(), pending.bytes.clone())
        };
        assert!(h.query_by_label(&summary).is_some(), "the report shows");
        h.get_by_label("Let go").click_accesskit();
        h.run();
        assert!(open(&h).pending.is_none());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        pending_import(&mut h, &f);
        h.get_by_label("Save to project").click_accesskit();
        h.run();
        assert!(open(&h).pending.is_none(), "{:?}", open(&h).status);
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "the import's bytes");
    }

    #[test]
    fn used_by_lists_animation_and_texture_files() {
        use super::super::model::tests::{FILE, OTHER};
        use citrustool_model::testing::{cgfx_animated, cgfx_textures_only};
        let f = fixture();
        let project = f.dir.path().join("project");
        let skins = "0000/romfs/Model/skins.bcres";
        // first by its name, but walked after `Model/`: the list is sorted, not in the walk's order
        let first = "0000/romfs/Model-a/a.bcres";
        for (file, bytes) in [
            (FILE, cgfx_animated()),
            (OTHER, cgfx_animated()),
            (first, cgfx_animated()),
            (skins, cgfx_textures_only()),
        ] {
            let path = project.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        let mut h = super::super::tests::harness(state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        open_file(&mut h);
        expert(&mut h);
        h.get_by_label("File").click();
        h.run();
        assert!(
            h.query_by_label(&format!("{OTHER}, animations")).is_some(),
            "a file whose animations fit"
        );
        assert!(
            h.query_by_label(&format!("{skins}, textures")).is_some(),
            "a file holding its textures"
        );
        // the file itself is not listed
        // sorted by file
        let top = |label: String| h.get_by_label(&label).rect().min.y;
        assert!(top(format!("{first}, animations")) < top(format!("{OTHER}, animations")));
        for kind in ["animations", "textures"] {
            assert!(h.query_by_label(&format!("{FILE}, {kind}")).is_none());
        }
    }

    #[test]
    fn start_bytes_shown() {
        let f = fixture();
        let h = file_tab(&f);
        assert!(h.query_by_label("Bytes, start of file").is_some());
        assert!(
            h.query_all_by_label_contains("0000  43 47 46 58 FF FE 14 00")
                .next()
                .is_some()
        );
        assert!(h.query_all_by_label_contains("CGFX").next().is_some());
    }

    #[test]
    fn a_long_bone_chain_draws_without_recursion() {
        let f = fixture();
        let mut h = scene(&f);
        let o = h.state_mut().model_panes[0].open.as_mut().unwrap();
        let model = std::sync::Arc::make_mut(&mut o.models[0]);
        let bone = model.bones[0].clone();
        model.bones = (0..4096usize)
            .map(|i| {
                let mut b = bone.clone();
                b.name = format!("chain{i}");
                b.parent = i.checked_sub(1);
                b
            })
            .collect();
        h.run();
        assert!(h.query_by_label("Skeleton (4096 bones)").is_some());
        let first = h.get_by_label("chain0").rect();
        let deep = h.get_by_label("chain40").rect();
        let deeper = h.get_by_label("chain4095").rect();
        assert!(deep.left() > first.left(), "indented by depth");
        assert_eq!(deeper.left(), deep.left(), "up to the deepest indent");
    }

    #[test]
    fn a_shared_name_shows_when_any_mesh_shows() {
        let f = fixture();
        let mut h = scene(&f);
        let o = h.state_mut().model_panes[0].open.as_mut().unwrap();
        let model = std::sync::Arc::make_mut(&mut o.models[0]);
        assert_eq!(model.meshes[0].name, "arm");
        model.meshes[0].visible = false;
        let mut twin = model.meshes[0].clone();
        twin.visible = true;
        model.meshes.push(twin);
        h.run();
        h.get_by_label("Show arm").click();
        h.run();
        assert_eq!(open(&h).edits.shown, [("arm".to_string(), false)]);
    }

    #[test]
    fn a_half_typed_hex_stays_with_its_material() {
        let f = fixture();
        let mut h = material(&f);
        let o = h.state_mut().model_panes[0].open.as_mut().unwrap();
        let model = std::sync::Arc::make_mut(&mut o.models[0]);
        let mut twin = model.materials[0].clone();
        twin.diffuse = [0.0, 1.0, 0.0, 1.0];
        model.materials.push(twin);
        h.run();
        let node = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Diffuse, hex");
        node.focus();
        h.run();
        h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Diffuse, hex")
            .set_text_value_accesskit("#12");
        h.run();
        h.state_mut().model_panes[0].open.as_mut().unwrap().chosen = Some(Part::Material(1));
        h.run();
        let node = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Diffuse, hex");
        assert_eq!(
            node.value().as_deref(),
            Some(super::hex([0.0, 1.0, 0.0, 1.0]).as_str()),
            "the other material's own hex"
        );
    }

    #[test]
    fn a_folded_bone_hides_what_hangs_on_it() {
        let f = fixture();
        let mut h = scene(&f);
        assert!(h.query_by_label("arm").is_some());
        h.get_by_label("Fold root").click_accesskit();
        h.run();
        assert!(h.query_by_label("root").is_some());
        assert!(h.query_by_label("arm").is_none(), "not drawn anywhere");
        h.get_by_label("Fold root").click_accesskit();
        h.run();
        assert!(h.query_by_label("arm").is_some(), "open again");
    }

    #[test]
    fn leaving_the_curves_drops_a_pending_walk() {
        let f = fixture();
        let mut h = super::super::model::tests::animated_stepping(&f, 0.02);
        expert(&mut h);
        h.get_by_label("Animation curves").click();
        h.run();
        h.key_press(egui::Key::ArrowDown);
        h.run();
        assert!(open(&h).player.walk.is_some(), "the walk waits");
        h.get_by_label("Scene").click();
        h.run();
        h.run_steps(20);
        assert!(open(&h).player.walk.is_none(), "dropped with the tab");
        assert_eq!(open(&h).player.chosen, None, "what played keeps playing");
    }

    #[test]
    fn a_deep_bone_stays_in_the_tree_and_readable() {
        let f = fixture();
        let mut h = scene(&f);
        h.set_size(egui::vec2(1100.0, 900.0));
        let o = h.state_mut().model_panes[0].open.as_mut().unwrap();
        let model = std::sync::Arc::make_mut(&mut o.models[0]);
        let bone = model.bones[0].clone();
        model.bones = (0..12usize)
            .map(|i| {
                let mut b = bone.clone();
                b.name = format!("chain{i}");
                b.parent = i.checked_sub(1);
                b
            })
            .collect();
        h.run_steps(6);
        let at = |label: &str| h.get_by_label(label).rect();
        let first = at("chain0");
        let mut last = first.left();
        for i in 1..12 {
            let row = at(&format!("chain{i}"));
            assert!(
                (row.right() - first.right()).abs() < 0.5,
                "{i}: {row:?} {first:?}"
            );
            assert!(row.width() >= 80.0, "{i}: {row:?}");
            assert!(row.left() >= last, "{i}");
            last = row.left();
        }
    }
}
