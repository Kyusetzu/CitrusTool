//! A model at a frame of its animations: bones moved, vertices skinned, materials and visibility as
//! the curves say. The result is a plain [`Model`], so drawing and exports need nothing new.

use std::collections::HashMap;

use crate::anim::{Animation, Kind, Value};
use crate::cgfx::{determinant, multiply, rotate, transform, world_matrices};
use crate::export::euler;
use crate::scene::{Bone, Material, Mesh, Model};

type Matrix = [[f32; 4]; 3];

/// A matrix's inverse, when it has one.
fn inverted(m: &Matrix) -> Option<Matrix> {
    let d = determinant(m);
    if d.abs() < 1e-12 || !d.is_finite() {
        return None;
    }
    let i = 1.0 / d;
    let r = [
        [
            (m[1][1] * m[2][2] - m[1][2] * m[2][1]) * i,
            (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * i,
            (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * i,
        ],
        [
            (m[1][2] * m[2][0] - m[1][0] * m[2][2]) * i,
            (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * i,
            (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * i,
        ],
        [
            (m[1][0] * m[2][1] - m[1][1] * m[2][0]) * i,
            (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * i,
            (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * i,
        ],
    ];
    let t = [m[0][3], m[1][3], m[2][3]];
    let moved = |row: [f32; 3]| -(row[0] * t[0] + row[1] * t[1] + row[2] * t[2]);
    Some([
        [r[0][0], r[0][1], r[0][2], moved(r[0])],
        [r[1][0], r[1][1], r[1][2], moved(r[1])],
        [r[2][0], r[2][1], r[2][2], moved(r[2])],
    ])
}

fn quaternion_matrix([x, y, z, w]: [f32; 4]) -> Matrix {
    [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - z * w),
            2.0 * (x * z + y * w),
            0.0,
        ],
        [
            2.0 * (x * y + z * w),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - x * w),
            0.0,
        ],
        [
            2.0 * (x * z - y * w),
            2.0 * (y * z + x * w),
            1.0 - 2.0 * (x * x + y * y),
            0.0,
        ],
    ]
}

/// The model at `frame` of these animations. What they do not name stays as it is.
pub fn apply(model: &Model, animations: &[&Animation], frame: f32) -> Model {
    let mut out = model.clone();
    let moved = move_bones(&mut out.bones, animations, frame);
    if moved {
        skin(&mut out, model);
    }
    for animation in animations {
        match animation.kind {
            Kind::Material => animate_materials(&mut out, animation, frame),
            Kind::Visibility => animate_visibility(&mut out, animation, frame),
            _ => {}
        }
    }
    out
}

/// Where the bones are at `frame`, without touching the meshes.
pub fn bones_at(model: &Model, animations: &[&Animation], frame: f32) -> Vec<Bone> {
    let mut bones = model.bones.clone();
    move_bones(&mut bones, animations, frame);
    bones
}

fn move_bones(bones: &mut [Bone], animations: &[&Animation], frame: f32) -> bool {
    // a joined model has each name once per model
    let mut index: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, b) in bones.iter().enumerate() {
        index.entry(b.name.clone()).or_default().push(i);
    }
    let mut moved = false;
    for animation in animations.iter().filter(|a| a.kind == Kind::Skeletal) {
        for element in &animation.elements {
            let Some(found) = index.get(&element.name) else {
                continue;
            };
            for &i in found {
                let bone = &mut bones[i];
                match &element.value {
                    Value::Transform(t) => {
                        if let Some(q) = t.axis_at(frame) {
                            bone.rotation = euler(&quaternion_matrix(q));
                            moved = true;
                        }
                        let parts = [
                            (&t.scale, &mut bone.scale),
                            (&t.rotation, &mut bone.rotation),
                            (&t.translation, &mut bone.translation),
                        ];
                        for (axes, target) in parts {
                            if t.half_axis && std::ptr::eq(axes, &t.rotation) {
                                continue;
                            }
                            for (curve, slot) in axes.iter().zip(target.iter_mut()) {
                                if let Some(curve) = curve {
                                    *slot = curve.at(frame);
                                    moved = true;
                                }
                            }
                        }
                    }
                    Value::Baked(baked) => {
                        if let Some(v) = baked.scale_at(frame) {
                            bone.scale = v;
                            moved = true;
                        }
                        if let Some(q) = baked.rotation_at(frame) {
                            bone.rotation = euler(&quaternion_matrix(q));
                            moved = true;
                        }
                        if let Some(v) = baked.translation_at(frame) {
                            bone.translation = v;
                            moved = true;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    if !moved {
        return false;
    }
    let Some(worlds) = world_matrices(bones) else {
        return false;
    };
    for (bone, world) in bones.iter_mut().zip(worlds) {
        bone.world = world;
    }
    true
}

/// Vertices from the bind pose (in `rest`) to where the bones are now.
fn skin(out: &mut Model, rest: &Model) {
    let skins: Vec<Matrix> = out
        .bones
        .iter()
        .zip(&rest.bones)
        .map(|(now, then)| {
            // the file's inverse serves a bone scaled to nothing, which has none of its own
            let back = inverted(&then.world).unwrap_or(then.inverse);
            multiply(&now.world, &back)
        })
        .collect();
    let worlds: Vec<Matrix> = out.bones.iter().map(|b| b.world).collect();
    for mesh in &mut out.meshes {
        skin_mesh(mesh, &skins, &worlds);
    }
}

fn unit(v: [f32; 3]) -> [f32; 3] {
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if length > 1e-6 {
        v.map(|c| c / length)
    } else {
        v
    }
}

fn skin_mesh(mesh: &mut Mesh, skins: &[Matrix], worlds: &[Matrix]) {
    if mesh.joints.len() != mesh.positions.len() {
        return;
    }
    for v in 0..mesh.positions.len() {
        let (joints, weights) = (mesh.joints[v], mesh.weights[v]);
        let mut blended = [[0.0; 4]; 3];
        let mut total = 0.0;
        for (joint, weight) in joints.iter().zip(weights) {
            if weight <= 0.0 {
                continue;
            }
            let Some(skin) = skins.get(usize::from(*joint)) else {
                continue;
            };
            total += weight;
            for (row, from) in blended.iter_mut().zip(skin) {
                for (c, f) in row.iter_mut().zip(from) {
                    *c += f * weight;
                }
            }
        }
        if total <= 0.0 {
            continue;
        }
        // weights in the files can fall a little short of one
        for v in blended.iter_mut().flatten() {
            *v /= total;
        }
        mesh.positions[v] = transform(&blended, mesh.positions[v]);
        if let Some(n) = mesh.normals.get_mut(v) {
            *n = unit(rotate(&blended, *n));
        }
        if let Some(t) = mesh.tangents.get_mut(v) {
            *t = unit(rotate(&blended, *t));
        }
    }
    for c in &mesh.collapsed {
        let v = c.vertex as usize;
        let world = mesh
            .joints
            .get(v)
            .and_then(|j| worlds.get(usize::from(j[0])));
        let Some(world) = world else { continue };
        if let Some(p) = mesh.positions.get_mut(v) {
            *p = transform(world, c.position);
        }
        if let Some(n) = mesh.normals.get_mut(v) {
            *n = unit(rotate(world, c.normal));
        }
    }
}

/// `Materials["name"].rest` into its parts.
pub(crate) fn material_path(path: &str) -> Option<(&str, &str)> {
    let rest = path.strip_prefix("Materials[\"")?;
    let (name, rest) = rest.split_once("\"]")?;
    Some((name, rest.strip_prefix('.')?))
}

/// The name in `MeshNodeVisibilities["name"].rest`.
pub(crate) fn mesh_node(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("MeshNodeVisibilities[\"")?;
    rest.split_once("\"]").map(|(name, _)| name)
}

/// `Prefix[i].rest` into its parts.
fn indexed<'a>(path: &'a str, prefix: &str) -> Option<(usize, &'a str)> {
    let rest = path.strip_prefix(prefix)?.strip_prefix('[')?;
    let (index, rest) = rest.split_once(']')?;
    Some((index.parse().ok()?, rest.strip_prefix('.').unwrap_or(rest)))
}

/// The number stages know a colour by: see [`crate::scene::Stage::constant_source`].
fn colour_number(name: &str) -> Option<usize> {
    Some(match name {
        "Emission" => 6,
        "Ambient" => 7,
        "Diffuse" => 8,
        "Specular0" => 9,
        "Specular1" => 10,
        _ => name
            .strip_prefix("Constant")?
            .parse()
            .ok()
            .filter(|n| *n < 6)?,
    })
}

fn animate_colour(material: &mut Material, name: &str, value: &Value, frame: f32) {
    let (Some(number), Value::Numbers(curves)) = (colour_number(name), value) else {
        return;
    };
    let write = |target: &mut [f32; 4]| {
        for (curve, slot) in curves.iter().zip(target.iter_mut()) {
            if let Some(curve) = curve {
                *slot = curve.at(frame);
            }
        }
    };
    match number {
        6 => write(&mut material.emission),
        7 => write(&mut material.ambient),
        8 => write(&mut material.diffuse),
        9 => write(&mut material.specular),
        10 => write(&mut material.specular2),
        _ => {}
    }
    for stage in material.stages.iter_mut() {
        if stage.constant_source == number {
            write(&mut stage.constant);
        }
    }
}

fn animate_materials(out: &mut Model, animation: &Animation, frame: f32) {
    for element in &animation.elements {
        let Some((name, rest)) = material_path(&element.name) else {
            continue;
        };
        for material in out.materials.iter_mut().filter(|m| m.name == name) {
            if let Some(colour) = rest.strip_prefix("MaterialColor.") {
                animate_colour(material, colour, &element.value, frame);
            } else if let Some((coordinate, what)) = indexed(rest, "TextureCoordinators") {
                let Value::Numbers(curves) = &element.value else {
                    continue;
                };
                let maps = material.maps.iter_mut().flatten();
                for map in maps.filter(|m| m.coordinate == coordinate) {
                    let target: &mut [f32] = match what {
                        "Scale" => &mut map.scale,
                        "Translate" => &mut map.translation,
                        "Rotate" => std::slice::from_mut(&mut map.rotation),
                        _ => continue,
                    };
                    for (curve, slot) in curves.iter().zip(target.iter_mut()) {
                        if let Some(curve) = curve {
                            *slot = curve.at(frame);
                        }
                    }
                    map.matrix = map.computed_matrix();
                }
            } else if let Some((unit, "Texture")) = indexed(rest, "TextureMappers")
                && let Value::Texture { index, names } = &element.value
                && let Some(map) = material.maps.get_mut(unit).and_then(Option::as_mut)
                && let Some(texture) = names.get(index.at(frame).round().max(0.0) as usize)
            {
                map.texture.clone_from(texture);
            }
        }
    }
}

fn animate_visibility(out: &mut Model, animation: &Animation, frame: f32) {
    for element in &animation.elements {
        let Value::Flags(flags) = &element.value else {
            continue;
        };
        let visible = flags.at(frame);
        let name = &element.name;
        if let Some((i, _)) = indexed(name, "Meshes") {
            let first = out.parts.clone();
            let first = if first.is_empty() { vec![0] } else { first };
            for start in first {
                if let Some(mesh) = out.meshes.get_mut(start + i) {
                    mesh.visible = visible;
                }
            }
        } else if let Some(node) = mesh_node(name) {
            for mesh in out.meshes.iter_mut().filter(|m| m.name == node) {
                mesh.visible = visible;
            }
        }
    }
}

/// The textures these animations can switch to, for loading them ahead.
pub fn texture_names(animations: &[&Animation]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for animation in animations {
        for element in &animation.elements {
            if let Value::Texture { names, .. } = &element.value {
                for name in names.iter() {
                    if !out.contains(name) {
                        out.push(name.clone());
                    }
                }
            }
        }
    }
    out
}

/// How much of an animation finds its target in this model, from 0 to 1.
pub fn fit(model: &Model, animation: &Animation) -> f32 {
    let total = animation.elements.len();
    if total == 0 {
        return 0.0;
    }
    let found = animation
        .elements
        .iter()
        .filter(|e| match animation.kind {
            Kind::Skeletal => model.bones.iter().any(|b| b.name == e.name),
            Kind::Material => material_path(&e.name)
                .is_some_and(|(name, _)| model.materials.iter().any(|m| m.name == name)),
            Kind::Visibility => {
                if let Some((i, _)) = indexed(&e.name, "Meshes") {
                    i < model.meshes.len()
                } else {
                    mesh_node(&e.name).is_some_and(|n| model.meshes.iter().any(|m| m.name == n))
                }
            }
            Kind::Camera | Kind::Light => false,
        })
        .count();
    found as f32 / total as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::{Baked, Curve, Element, Interpolation, Key, Segment, Transform, animations};
    use crate::cgfx;
    use crate::scene::Collapsed;
    use crate::testing;

    const STILL: Matrix = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ];

    fn model_and_animations() -> (Model, Vec<Animation>) {
        let bytes = testing::cgfx_animated();
        (
            cgfx::models(&bytes).unwrap().remove(0),
            animations(&bytes).unwrap(),
        )
    }

    fn near(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-4)
    }

    fn line(from: f32, to: f32) -> Option<Curve> {
        Some(Curve {
            end: 10.0,
            segments: vec![Segment {
                interpolation: Interpolation::Linear,
                keys: vec![
                    Key {
                        value: from,
                        ..Key::default()
                    },
                    Key {
                        frame: 10.0,
                        value: to,
                        ..Key::default()
                    },
                ],
                ..Segment::default()
            }],
            ..Curve::default()
        })
    }

    fn moving(name: &str, scale: [Option<Curve>; 3], turn: [Option<Curve>; 3]) -> Animation {
        Animation {
            name: "a".into(),
            kind: Kind::Skeletal,
            frames: 10.0,
            looping: false,
            elements: vec![Element {
                name: name.into(),
                value: Value::Transform(Box::new(Transform {
                    scale,
                    rotation: turn,
                    ..Transform::default()
                })),
            }],
        }
    }

    #[test]
    fn nothing_to_play_changes_nothing() {
        let (model, _) = model_and_animations();
        assert_eq!(apply(&model, &[], 3.0), model);
    }

    #[test]
    fn a_turned_bone_carries_its_rigid_vertices() {
        let (model, _) = model_and_animations();
        let turn = moving(
            "arm",
            Default::default(),
            [None, None, line(0.0, std::f32::consts::FRAC_PI_2)],
        );
        let posed = apply(&model, &[&turn], 10.0);
        let at = model.meshes[0]
            .positions
            .iter()
            .position(|p| p[0] == 1.0)
            .unwrap();
        // one along X from the arm, turned a quarter, is one along Y from where the arm is
        assert!(near(posed.meshes[0].positions[at], [0.0, 3.0, 0.0]));
        assert!(near(
            apply(&model, &[&turn], 0.0).meshes[0].positions[at],
            model.meshes[0].positions[at]
        ));
        // the bone itself has moved with it
        assert!((posed.bones[1].world[1][0] - 1.0).abs() < 1e-4);
    }

    #[test]
    fn weights_share_a_vertex_between_bones() {
        let bone = |name: &str, parent| Bone {
            name: name.into(),
            parent,
            scale: [1.0; 3],
            world: STILL,
            inverse: STILL,
            ..Bone::default()
        };
        let model = Model {
            bones: vec![bone("root", None), bone("arm", None)],
            meshes: vec![Mesh {
                positions: vec![[1.0, 0.0, 0.0]],
                normals: vec![[1.0, 0.0, 0.0]],
                joints: vec![[0, 1, 0, 0]],
                weights: vec![[0.5, 0.5, 0.0, 0.0]],
                ..Mesh::default()
            }],
            ..Model::default()
        };
        let turn = moving(
            "arm",
            Default::default(),
            [None, None, line(0.0, std::f32::consts::PI)],
        );
        let posed = apply(&model, &[&turn], 10.0);
        assert!(
            near(posed.meshes[0].positions[0], [0.0, 0.0, 0.0]),
            "half at +1, half at -1"
        );
        let quarter = apply(&model, &[&turn], 5.0);
        let n = quarter.meshes[0].normals[0];
        assert!(
            ((n[0] * n[0] + n[1] * n[1]).sqrt() - 1.0).abs() < 1e-4,
            "stays a unit"
        );
    }

    #[test]
    fn baked_frames_move_a_bone() {
        let (model, list) = model_and_animations();
        let wave = list.iter().find(|a| a.name == "wave").unwrap();
        let posed = apply(&model, &[wave], 0.0);
        assert!(near(
            [
                posed.bones[0].world[0][3],
                posed.bones[0].world[1][3],
                posed.bones[0].world[2][3]
            ],
            [0.0, 5.0, 0.0]
        ));
        let half = Baked {
            rotation: vec![[0.0, 0.0, 1.0, 0.0]],
            ..Baked::default()
        };
        let turned = Animation {
            elements: vec![Element {
                name: "root".into(),
                value: Value::Baked(half),
            }],
            ..wave.clone()
        };
        let posed = apply(&model, &[&turned], 0.0);
        assert!(
            (posed.bones[0].world[0][0] + 1.0).abs() < 1e-4,
            "half a turn"
        );
    }

    #[test]
    fn a_compensated_bone_ignores_its_parents_animated_scale() {
        let bone = |name: &str, parent, compensate| Bone {
            name: name.into(),
            parent,
            scale: [1.0; 3],
            translation: [0.0, 1.0, 0.0],
            world: STILL,
            compensate,
            ..Bone::default()
        };
        let model = Model {
            bones: vec![bone("root", None, false), bone("child", Some(0), true)],
            ..Model::default()
        };
        let grow = moving(
            "root",
            [line(1.0, 2.0), line(1.0, 2.0), line(1.0, 2.0)],
            Default::default(),
        );
        let posed = apply(&model, &[&grow], 10.0);
        let w = posed.bones[1].world;
        assert!((w[0][0] - 1.0).abs() < 1e-4, "its size stays");
        // the parent's scale still reaches its place: one up from the root's own one, doubled
        assert!((w[1][3] - 3.0).abs() < 1e-4);
    }

    #[test]
    fn a_bone_scaled_to_nothing_brings_its_vertices_back() {
        let model = Model {
            bones: vec![Bone {
                name: "hidden".into(),
                world: [[0.0; 4]; 3],
                ..Bone::default()
            }],
            meshes: vec![Mesh {
                positions: vec![[0.0; 3]],
                normals: vec![[0.0; 3]],
                joints: vec![[0; 4]],
                weights: vec![[1.0, 0.0, 0.0, 0.0]],
                collapsed: vec![Collapsed {
                    vertex: 0,
                    position: [2.0, 0.0, 0.0],
                    normal: [0.0, 1.0, 0.0],
                }],
                ..Mesh::default()
            }],
            ..Model::default()
        };
        let grow = moving(
            "hidden",
            [line(0.0, 1.0), line(0.0, 1.0), line(0.0, 1.0)],
            Default::default(),
        );
        let posed = apply(&model, &[&grow], 10.0);
        assert!(near(posed.meshes[0].positions[0], [2.0, 0.0, 0.0]));
        assert!(near(posed.meshes[0].normals[0], [0.0, 1.0, 0.0]));
        assert!(posed.meshes[0].positions[0][0].is_finite());
    }

    #[test]
    fn the_reader_keeps_what_a_collapsed_bone_hides() {
        assert!(cgfx::determinant(&[[0.0; 4]; 3]).abs() < 1e-12);
        assert_eq!(cgfx::determinant(&STILL), 1.0);
    }

    #[test]
    fn material_curves_reach_the_map_and_the_colours() {
        let (model, list) = model_and_animations();
        let shine = list.iter().find(|a| a.name == "shine").unwrap();
        let posed = apply(&model, &[shine], 2.0);
        let material = &posed.materials[0];
        let before = model.materials[0].maps[0].as_ref().unwrap();
        let map = material.maps[0].as_ref().unwrap();
        assert_eq!(map.translation[0], 1.0, "halfway from 0 to 2");
        assert_eq!(map.translation[1], before.translation[1], "no curve on V");
        assert_eq!(map.matrix, map.computed_matrix());
        assert_eq!(map.texture, "other");
        assert_eq!(
            apply(&model, &[shine], 0.0).materials[0].maps[0]
                .as_ref()
                .unwrap()
                .texture,
            "skin"
        );
        assert!((material.diffuse[3] - 0.5).abs() < 1e-5);
        assert_eq!(material.diffuse[0], model.materials[0].diffuse[0]);
    }

    #[test]
    fn a_stage_takes_on_the_animated_colour_it_uses() {
        let mut model = Model {
            materials: vec![Material {
                name: "m".into(),
                ..Material::default()
            }],
            ..Model::default()
        };
        model.materials[0].stages[2].constant_source = 3;
        model.materials[0].stages[3].constant_source = 8;
        let colour = |name: &str| Element {
            name: format!("Materials[\"m\"].MaterialColor.{name}"),
            value: Value::Numbers(vec![line(0.0, 1.0), None, None, None]),
        };
        let animation = Animation {
            name: "a".into(),
            kind: Kind::Material,
            frames: 10.0,
            looping: false,
            elements: vec![colour("Constant3"), colour("Diffuse")],
        };
        let posed = apply(&model, &[&animation], 10.0);
        assert_eq!(posed.materials[0].stages[2].constant[0], 1.0);
        assert_eq!(posed.materials[0].stages[3].constant[0], 1.0);
        assert_eq!(posed.materials[0].stages[0].constant[0], 0.0);
        assert_eq!(posed.materials[0].diffuse[0], 1.0);
    }

    #[test]
    fn visibility_shows_and_hides_by_index_and_by_name() {
        let (mut model, list) = model_and_animations();
        let blink = list.iter().find(|a| a.name == "blink").unwrap();
        model.meshes[0].name = "first".into();
        model.meshes[1].name = "arm".into();
        model.meshes[1].visible = true;
        let posed = apply(&model, &[blink], 0.0);
        assert!(!posed.meshes[0].visible, "Meshes[0] is off for good");
        assert!(posed.meshes[1].visible);
        assert!(!apply(&model, &[blink], 1.0).meshes[1].visible);
    }

    #[test]
    fn the_textures_to_load_and_the_fit_are_known() {
        let (model, list) = model_and_animations();
        let all: Vec<&Animation> = list.iter().collect();
        assert_eq!(texture_names(&all), ["skin", "other", "held"]);
        let wave = list.iter().find(|a| a.name == "wave").unwrap();
        assert_eq!(fit(&model, wave), 1.0);
        assert_eq!(fit(&Model::default(), wave), 0.0);
        let shine = list.iter().find(|a| a.name == "shine").unwrap();
        assert_eq!(fit(&model, shine), 1.0);
    }

    #[test]
    fn a_map_matrix_follows_the_tools_formula() {
        let mut map = crate::scene::TextureMap {
            scale: [2.0, 1.0],
            translation: [0.25, 0.5],
            ..crate::scene::TextureMap::default()
        };
        // no rotation: Maya's translation lands negated and scaled
        assert_eq!(map.computed_matrix(), [[2.0, 0.0, -0.5], [0.0, 1.0, -0.5]]);
        map.transform_style = 1;
        assert_eq!(map.computed_matrix(), [[2.0, 0.0, -0.5], [0.0, 1.0, -0.5]]);
        map.transform_style = 2;
        assert_eq!(map.computed_matrix(), [[2.0, 0.0, -1.0], [0.0, 1.0, 0.5]]);
        map.transform_style = crate::scene::TextureMap::GAME_FREAK;
        assert_eq!(map.computed_matrix(), [[2.0, 0.0, -0.5], [0.0, 1.0, -0.5]]);
        // a quarter turn, as the games' files hold it
        map.rotation = std::f32::consts::FRAC_PI_2;
        map.translation = [0.0, 0.25];
        let want = [[0.0, -1.0, -0.75], [2.0, 0.0, 0.0]];
        for (row, want) in map.computed_matrix().iter().zip(want) {
            assert!(near(*row, want), "{row:?}");
        }
    }

    #[test]
    fn a_matrix_and_its_inverse_cancel() {
        let m = [
            [0.0, -2.0, 0.0, 1.0],
            [1.0, 0.0, 0.0, 2.0],
            [0.0, 0.0, 3.0, 3.0],
        ];
        let i = inverted(&m).unwrap();
        assert!(near(
            transform(&i, transform(&m, [4.0, 5.0, 6.0])),
            [4.0, 5.0, 6.0]
        ));
        assert!(inverted(&[[0.0; 4]; 3]).is_none());
    }

    #[test]
    fn in_a_joined_model_an_animation_reaches_every_bone_material_and_part_of_its_name() {
        let (one, _) = model_and_animations();
        let joined = Model::joined("all", &[one.clone(), one.clone()]);
        let grow = moving("arm", [line(1.0, 2.0), None, None], Default::default());
        let posed = apply(&joined, &[&grow], 10.0);
        let arms: Vec<&Bone> = posed.bones.iter().filter(|b| b.name == "arm").collect();
        assert_eq!(arms.len(), 2);
        assert!(arms.iter().all(|b| b.scale[0] == 2.0), "both arms");
        let colour = Animation {
            name: "a".into(),
            kind: Kind::Material,
            frames: 10.0,
            looping: false,
            elements: vec![Element {
                name: format!(
                    "Materials[\"{}\"].MaterialColor.Diffuse",
                    one.materials[0].name
                ),
                value: Value::Numbers(vec![line(0.0, 0.25), None, None, None]),
            }],
        };
        let posed = apply(&joined, &[&colour], 10.0);
        let count = one.materials.len();
        assert_eq!(posed.materials[0].diffuse[0], 0.25);
        assert_eq!(posed.materials[count].diffuse[0], 0.25);
        let hide = Animation {
            kind: Kind::Visibility,
            elements: vec![Element {
                name: "Meshes[0].IsVisible".into(),
                value: Value::Flags(crate::anim::Flags {
                    values: vec![false],
                    ..Default::default()
                }),
            }],
            ..colour.clone()
        };
        let posed = apply(&joined, &[&hide], 0.0);
        assert!(!posed.meshes[0].visible);
        assert!(
            !posed.meshes[one.meshes.len()].visible,
            "the second model's first part"
        );
    }

    #[test]
    fn weights_short_of_one_do_not_shift_a_vertex_at_rest() {
        let bone = Bone {
            name: "root".into(),
            scale: [1.0; 3],
            world: STILL,
            inverse: STILL,
            ..Bone::default()
        };
        let model = Model {
            bones: vec![bone],
            meshes: vec![Mesh {
                positions: vec![[0.0, 100.0, 0.0]],
                joints: vec![[0; 4]],
                weights: vec![[0.99, 0.0, 0.0, 0.0]],
                ..Mesh::default()
            }],
            ..Model::default()
        };
        let still = moving("root", Default::default(), [None, None, line(0.0, 0.0)]);
        let posed = apply(&model, &[&still], 5.0);
        assert!(near(posed.meshes[0].positions[0], [0.0, 100.0, 0.0]));
    }
}
