//! FBX 7.4 in its binary form, the one every Autodesk tool, Blender, Unity and Unreal read. A file
//! is a tree of named records, each with typed values; objects are joined by a list of connections.

use super::{FRAMES_PER_SECOND, Output, Prepared, Up, decompose, euler, rigid, scale_of};
use crate::ModelError;
use crate::scene::MapRole;

const VERSION: u32 = 7400;

/// A value of a record.
enum Value {
    I32(i32),
    I64(i64),
    F64(f64),
    Str(String),
    Bytes(Vec<u8>),
    I32s(Vec<i32>),
    I64s(Vec<i64>),
    F32s(Vec<f32>),
    F64s(Vec<f64>),
}

/// A record: its name, values and the records under it.
struct Node {
    name: &'static str,
    values: Vec<Value>,
    children: Vec<Node>,
}

fn node(name: &'static str, values: Vec<Value>, children: Vec<Node>) -> Node {
    Node {
        name,
        values,
        children,
    }
}

fn leaf(name: &'static str, values: Vec<Value>) -> Node {
    node(name, values, Vec::new())
}

fn text(s: &str) -> Value {
    Value::Str(s.to_string())
}

/// FBX names objects "name\0\x01class".
fn object_name(name: &str, class: &str) -> Value {
    Value::Str(format!("{name}\u{0}\u{1}{class}"))
}

fn write_value(out: &mut Vec<u8>, v: &Value) {
    match v {
        Value::I32(n) => {
            out.push(b'I');
            out.extend_from_slice(&n.to_le_bytes());
        }
        Value::I64(n) => {
            out.push(b'L');
            out.extend_from_slice(&n.to_le_bytes());
        }
        Value::F64(n) => {
            out.push(b'D');
            out.extend_from_slice(&n.to_le_bytes());
        }
        Value::Str(s) => {
            out.push(b'S');
            out.extend_from_slice(&(s.len() as u32).to_le_bytes());
            out.extend_from_slice(s.as_bytes());
        }
        Value::Bytes(b) => {
            out.push(b'R');
            out.extend_from_slice(&(b.len() as u32).to_le_bytes());
            out.extend_from_slice(b);
        }
        Value::I32s(list) => {
            out.push(b'i');
            out.extend_from_slice(&(list.len() as u32).to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&((list.len() * 4) as u32).to_le_bytes());
            for n in list {
                out.extend_from_slice(&n.to_le_bytes());
            }
        }
        Value::I64s(list) => {
            out.push(b'l');
            out.extend_from_slice(&(list.len() as u32).to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&((list.len() * 8) as u32).to_le_bytes());
            for n in list {
                out.extend_from_slice(&n.to_le_bytes());
            }
        }
        Value::F32s(list) => {
            out.push(b'f');
            out.extend_from_slice(&(list.len() as u32).to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&((list.len() * 4) as u32).to_le_bytes());
            for n in list {
                out.extend_from_slice(&n.to_le_bytes());
            }
        }
        Value::F64s(list) => {
            out.push(b'd');
            out.extend_from_slice(&(list.len() as u32).to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&((list.len() * 8) as u32).to_le_bytes());
            for n in list {
                out.extend_from_slice(&n.to_le_bytes());
            }
        }
    }
}

fn write_node(out: &mut Vec<u8>, n: &Node) {
    let header = out.len();
    out.extend_from_slice(&[0u8; 12]);
    out.push(n.name.len() as u8);
    out.extend_from_slice(n.name.as_bytes());
    let values = out.len();
    for v in &n.values {
        write_value(out, v);
    }
    let values_len = out.len() - values;
    if !n.children.is_empty() {
        for c in &n.children {
            write_node(out, c);
        }
        out.extend_from_slice(&[0u8; 13]);
    }
    let end = out.len() as u32;
    out[header..header + 4].copy_from_slice(&end.to_le_bytes());
    out[header + 4..header + 8].copy_from_slice(&(n.values.len() as u32).to_le_bytes());
    out[header + 8..header + 12].copy_from_slice(&(values_len as u32).to_le_bytes());
}

fn p_int(name: &str, value: i32) -> Node {
    leaf(
        "P",
        vec![
            text(name),
            text("int"),
            text("Integer"),
            text(""),
            Value::I32(value),
        ],
    )
}

fn p_num(name: &str, value: f64) -> Node {
    leaf(
        "P",
        vec![
            text(name),
            text("double"),
            text("Number"),
            text(""),
            Value::F64(value),
        ],
    )
}

fn p_color(name: &str, kind: &str, c: [f32; 4]) -> Node {
    leaf(
        "P",
        vec![
            text(name),
            text(kind),
            text(""),
            text("A"),
            Value::F64(f64::from(c[0])),
            Value::F64(f64::from(c[1])),
            Value::F64(f64::from(c[2])),
        ],
    )
}

fn p_vec(name: &str, kind: &str, flags: &str, v: [f32; 3]) -> Node {
    leaf(
        "P",
        vec![
            text(name),
            text(kind),
            text(""),
            text(flags),
            Value::F64(f64::from(v[0])),
            Value::F64(f64::from(v[1])),
            Value::F64(f64::from(v[2])),
        ],
    )
}

fn flat3(v: &[[f32; 3]]) -> Vec<f64> {
    v.iter().flatten().map(|&x| f64::from(x)).collect()
}

/// Row-major 3×4 as FBX's column-major 4×4 of doubles.
fn matrix16(m: &[[f32; 4]; 3]) -> Vec<f64> {
    [
        m[0][0], m[1][0], m[2][0], 0.0, m[0][1], m[1][1], m[2][1], 0.0, m[0][2], m[1][2], m[2][2],
        0.0, m[0][3], m[1][3], m[2][3], 1.0,
    ]
    .iter()
    .map(|&x| f64::from(x))
    .collect()
}

fn degrees(r: [f32; 3]) -> [f32; 3] {
    [r[0].to_degrees(), r[1].to_degrees(), r[2].to_degrees()]
}

/// A matrix's rotation, in degrees, and its scale, which can be negative.
pub(super) fn rotation_and_scale(m: &[[f32; 4]; 3]) -> ([f32; 3], [f32; 3]) {
    (degrees(euler(&rigid(m))), decompose(m).2)
}

/// FBX counts time in these, 46186158000 a second.
const KTIME_PER_FRAME: i64 = 46_186_158_000 / FRAMES_PER_SECOND as i64;

/// The same turn as `angles` nearest to `near`: a curve must not jump a full circle between keys.
fn nearest_turn(angles: [f32; 3], near: [f32; 3]) -> [f32; 3] {
    let mut out = angles;
    for (a, n) in out.iter_mut().zip(near) {
        *a += ((n - *a) / 360.0).round() * 360.0;
    }
    out
}

/// The ids of what is written, handed out in order.
#[derive(Default)]
struct Ids(i64);

impl Ids {
    fn next(&mut self) -> i64 {
        self.0 += 1;
        1_000_000 + self.0
    }
}

pub(super) fn write(p: &Prepared) -> Result<Vec<Output>, ModelError> {
    let mut ids = Ids::default();
    let mut objects: Vec<Node> = Vec::new();
    let mut connections: Vec<Node> = Vec::new();
    let oo = |child: i64, parent: i64| {
        leaf("C", vec![text("OO"), Value::I64(child), Value::I64(parent)])
    };
    let op = |child: i64, parent: i64, prop: &str| {
        leaf(
            "C",
            vec![
                text("OP"),
                Value::I64(child),
                Value::I64(parent),
                text(prop),
            ],
        )
    };
    let (
        mut models,
        mut geometries,
        mut material_count,
        mut texture_count,
        mut deformers,
        mut attributes,
    ) = (0i32, 0i32, 0i32, 0i32, 0i32, 0i32);

    // materials and their textures
    let mut material_ids = Vec::new();
    for m in &p.materials {
        let id = ids.next();
        material_ids.push(id);
        material_count += 1;
        objects.push(node(
            "Material",
            vec![Value::I64(id), object_name(&m.name, "Material"), text("")],
            vec![
                leaf("Version", vec![Value::I32(102)]),
                leaf("ShadingModel", vec![text("phong")]),
                leaf("MultiLayer", vec![Value::I32(0)]),
                node(
                    "Properties70",
                    Vec::new(),
                    vec![
                        p_color("DiffuseColor", "Color", m.diffuse),
                        p_color("AmbientColor", "Color", m.ambient),
                        p_color("SpecularColor", "Color", m.specular),
                        p_color("EmissiveColor", "Color", m.emission),
                        p_num("Shininess", 32.0),
                        p_num(
                            "TransparencyFactor",
                            if m.blend {
                                1.0 - f64::from(m.diffuse[3])
                            } else {
                                0.0
                            },
                        ),
                    ],
                ),
            ],
        ));
        for slot in &m.slots {
            let Some(file) = &slot.file else { continue };
            let property = match slot.role {
                MapRole::Base => "DiffuseColor",
                MapRole::Normal | MapRole::Tangent => "NormalMap",
                MapRole::Emission => "EmissiveColor",
                MapRole::Environment => "ReflectionColor",
                MapRole::Detail => "SpecularColor",
                MapRole::Mask => "TransparentColor",
                MapRole::Projection | MapRole::Shadow => continue,
            };
            let texture = ids.next();
            let video = ids.next();
            texture_count += 1;
            let wrap = |w: crate::scene::Wrap| {
                i32::from(!matches!(
                    w,
                    crate::scene::Wrap::Repeat | crate::scene::Wrap::Mirror
                ))
            };
            objects.push(node(
                "Video",
                vec![
                    Value::I64(video),
                    object_name(&slot.name, "Video"),
                    text("Clip"),
                ],
                vec![
                    leaf("Type", vec![text("Clip")]),
                    leaf("FileName", vec![text(file)]),
                    leaf("RelativeFilename", vec![text(file)]),
                ],
            ));
            objects.push(node(
                "Texture",
                vec![
                    Value::I64(texture),
                    object_name(&slot.name, "Texture"),
                    text(""),
                ],
                vec![
                    leaf("Type", vec![text("TextureVideoClip")]),
                    leaf("Version", vec![Value::I32(202)]),
                    leaf("TextureName", vec![object_name(&slot.name, "Texture")]),
                    node(
                        "Properties70",
                        Vec::new(),
                        vec![
                            p_int("WrapModeU", wrap(slot.wrap_u)),
                            p_int("WrapModeV", wrap(slot.wrap_v)),
                            leaf(
                                "P",
                                vec![
                                    text("UVSet"),
                                    text("KString"),
                                    text(""),
                                    text(""),
                                    Value::Str(format!("uv{}", slot.channel.unwrap_or(0))),
                                ],
                            ),
                        ],
                    ),
                    leaf("Media", vec![object_name(&slot.name, "Video")]),
                    leaf("FileName", vec![text(file)]),
                    leaf("RelativeFilename", vec![text(file)]),
                ],
            ));
            connections.push(oo(video, texture));
            connections.push(op(texture, id, property));
        }
    }

    // bones
    let mut bone_ids = Vec::new();
    for b in &p.bones {
        let id = ids.next();
        let attribute = ids.next();
        bone_ids.push(id);
        models += 1;
        attributes += 1;
        objects.push(node(
            "NodeAttribute",
            vec![
                Value::I64(attribute),
                object_name(&b.name, "NodeAttribute"),
                text("LimbNode"),
            ],
            vec![leaf("TypeFlags", vec![text("Skeleton")])],
        ));
        objects.push(node(
            "Model",
            vec![
                Value::I64(id),
                object_name(&b.name, "Model"),
                text("LimbNode"),
            ],
            vec![
                leaf("Version", vec![Value::I32(232)]),
                node(
                    "Properties70",
                    Vec::new(),
                    vec![
                        p_vec(
                            "Lcl Translation",
                            "Lcl Translation",
                            "A",
                            [b.local[0][3], b.local[1][3], b.local[2][3]],
                        ),
                        p_vec(
                            "Lcl Rotation",
                            "Lcl Rotation",
                            "A",
                            degrees(euler(&b.local)),
                        ),
                        p_vec("Lcl Scaling", "Lcl Scaling", "A", scale_of(&b.local)),
                        // a child's matrix is its parent's times its own, as written here
                        p_int("InheritType", 1),
                    ],
                ),
                leaf("Culling", vec![text("CullingOff")]),
            ],
        ));
        connections.push(oo(attribute, id));
    }
    for (i, b) in p.bones.iter().enumerate() {
        connections.push(oo(
            bone_ids[i],
            b.parent.map_or(0, |parent| bone_ids[parent]),
        ));
    }

    // meshes
    let mut pose_nodes: Vec<Node> = Vec::new();
    for mesh in &p.meshes {
        let geometry = ids.next();
        let model = ids.next();
        geometries += 1;
        models += 1;
        let indices: Vec<i32> = mesh
            .indices
            .chunks_exact(3)
            .flat_map(|t| [t[0] as i32, t[1] as i32, -(t[2] as i32) - 1])
            .collect();
        let mut children = vec![
            leaf("Vertices", vec![Value::F64s(flat3(&mesh.positions))]),
            leaf("PolygonVertexIndex", vec![Value::I32s(indices)]),
            leaf("GeometryVersion", vec![Value::I32(124)]),
        ];
        let layer_element = |name: &'static str,
                             index: i32,
                             label: &str,
                             mapping: &str,
                             reference: &str,
                             data: Vec<Node>| {
            let mut c = vec![
                leaf("Version", vec![Value::I32(101)]),
                leaf("Name", vec![text(label)]),
                leaf("MappingInformationType", vec![text(mapping)]),
                leaf("ReferenceInformationType", vec![text(reference)]),
            ];
            c.extend(data);
            node(name, vec![Value::I32(index)], c)
        };
        let mut used: Vec<(&'static str, i32)> = Vec::new();
        if mesh.normals.len() == mesh.positions.len() {
            children.push(layer_element(
                "LayerElementNormal",
                0,
                "",
                "ByVertice",
                "Direct",
                vec![leaf("Normals", vec![Value::F64s(flat3(&mesh.normals))])],
            ));
            used.push(("LayerElementNormal", 0));
        }
        if mesh.colors.len() == mesh.positions.len() {
            let colors: Vec<f64> = mesh
                .colors
                .iter()
                .flatten()
                .map(|&v| f64::from(v))
                .collect();
            let index: Vec<i32> = (0..mesh.positions.len() as i32).collect();
            children.push(layer_element(
                "LayerElementColor",
                0,
                "",
                "ByVertice",
                "IndexToDirect",
                vec![
                    leaf("Colors", vec![Value::F64s(colors)]),
                    leaf("ColorIndex", vec![Value::I32s(index)]),
                ],
            ));
            used.push(("LayerElementColor", 0));
        }
        for (i, channel) in mesh.channels.iter().enumerate() {
            let uv: Vec<f64> = channel.iter().flatten().map(|&v| f64::from(v)).collect();
            let index: Vec<i32> = (0..mesh.positions.len() as i32).collect();
            children.push(layer_element(
                "LayerElementUV",
                i as i32,
                &format!("uv{i}"),
                "ByVertice",
                "IndexToDirect",
                vec![
                    leaf("UV", vec![Value::F64s(uv)]),
                    leaf("UVIndex", vec![Value::I32s(index)]),
                ],
            ));
            if i == 0 {
                used.push(("LayerElementUV", 0));
            }
        }
        children.push(layer_element(
            "LayerElementMaterial",
            0,
            "",
            "AllSame",
            "IndexToDirect",
            vec![leaf("Materials", vec![Value::I32s(vec![0])])],
        ));
        used.push(("LayerElementMaterial", 0));
        let layer_children: Vec<Node> = std::iter::once(leaf("Version", vec![Value::I32(100)]))
            .chain(used.iter().map(|(kind, index)| {
                node(
                    "LayerElement",
                    Vec::new(),
                    vec![
                        leaf("Type", vec![text(kind)]),
                        leaf("TypedIndex", vec![Value::I32(*index)]),
                    ],
                )
            }))
            .collect();
        children.push(node("Layer", vec![Value::I32(0)], layer_children));
        // each further UV set in a layer of its own, or readers leave it out
        for i in 1..mesh.channels.len() as i32 {
            children.push(node(
                "Layer",
                vec![Value::I32(i)],
                vec![
                    leaf("Version", vec![Value::I32(100)]),
                    node(
                        "LayerElement",
                        Vec::new(),
                        vec![
                            leaf("Type", vec![text("LayerElementUV")]),
                            leaf("TypedIndex", vec![Value::I32(i)]),
                        ],
                    ),
                ],
            ));
        }

        objects.push(node(
            "Geometry",
            vec![
                Value::I64(geometry),
                object_name(&mesh.name, "Geometry"),
                text("Mesh"),
            ],
            children,
        ));
        objects.push(node(
            "Model",
            vec![
                Value::I64(model),
                object_name(&mesh.name, "Model"),
                text("Mesh"),
            ],
            vec![
                leaf("Version", vec![Value::I32(232)]),
                node(
                    "Properties70",
                    Vec::new(),
                    vec![p_vec("Lcl Scaling", "Lcl Scaling", "A", [1.0, 1.0, 1.0])],
                ),
                leaf("Shading", vec![text("Y")]),
                leaf("Culling", vec![text("CullingOff")]),
            ],
        ));
        connections.push(oo(model, 0));
        connections.push(oo(geometry, model));
        connections.push(oo(material_ids[mesh.material], model));
        if !mesh.joints.is_empty() {
            let skin = ids.next();
            deformers += 1;
            objects.push(node(
                "Deformer",
                vec![
                    Value::I64(skin),
                    object_name(&mesh.name, "Deformer"),
                    text("Skin"),
                ],
                vec![
                    leaf("Version", vec![Value::I32(101)]),
                    leaf("Link_DeformAcuracy", vec![Value::F64(50.0)]),
                ],
            ));
            connections.push(oo(skin, geometry));
            for (b, bone) in p.bones.iter().enumerate() {
                let mut list: Vec<i32> = Vec::new();
                let mut weights: Vec<f64> = Vec::new();
                for (v, (j, w)) in mesh.joints.iter().zip(&mesh.weights).enumerate() {
                    for e in 0..4 {
                        if usize::from(j[e]) == b && w[e] > 0.0 {
                            list.push(v as i32);
                            weights.push(f64::from(w[e]));
                        }
                    }
                }
                if list.is_empty() {
                    continue;
                }
                let cluster = ids.next();
                deformers += 1;
                objects.push(node(
                    "Deformer",
                    vec![
                        Value::I64(cluster),
                        object_name(&bone.name, "SubDeformer"),
                        text("Cluster"),
                    ],
                    vec![
                        leaf("Version", vec![Value::I32(100)]),
                        leaf("Indexes", vec![Value::I32s(list)]),
                        leaf("Weights", vec![Value::F64s(weights)]),
                        leaf("Transform", vec![Value::F64s(matrix16(&bone.inverse))]),
                        leaf("TransformLink", vec![Value::F64s(matrix16(&bone.world))]),
                    ],
                ));
                connections.push(oo(cluster, skin));
                connections.push(oo(bone_ids[b], cluster));
            }
            pose_nodes.push(node(
                "PoseNode",
                Vec::new(),
                vec![
                    leaf("Node", vec![Value::I64(model)]),
                    leaf(
                        "Matrix",
                        vec![Value::F64s(matrix16(&[
                            [1.0, 0.0, 0.0, 0.0],
                            [0.0, 1.0, 0.0, 0.0],
                            [0.0, 0.0, 1.0, 0.0],
                        ]))],
                    ),
                ],
            ));
        }
    }
    let mut poses = 0;
    if !p.bones.is_empty() {
        for (i, b) in p.bones.iter().enumerate() {
            pose_nodes.push(node(
                "PoseNode",
                Vec::new(),
                vec![
                    leaf("Node", vec![Value::I64(bone_ids[i])]),
                    leaf("Matrix", vec![Value::F64s(matrix16(&b.world))]),
                ],
            ));
        }
        let pose = ids.next();
        poses = 1;
        let mut children = vec![
            leaf("Type", vec![text("BindPose")]),
            leaf("Version", vec![Value::I32(100)]),
            leaf("NbPoseNodes", vec![Value::I32(pose_nodes.len() as i32)]),
        ];
        children.append(&mut pose_nodes);
        objects.push(node(
            "Pose",
            vec![
                Value::I64(pose),
                object_name(&p.name, "Pose"),
                text("BindPose"),
            ],
            children,
        ));
    }

    // animation: a stack per clip, with a layer, a curve node per moving part, a curve per axis
    let (mut stacks, mut curve_nodes, mut curves) = (0, 0, 0);
    for clip in &p.clips {
        let (stack, layer) = (ids.next(), ids.next());
        stacks += 1;
        let stop = (clip.frames.len().saturating_sub(1)) as i64 * KTIME_PER_FRAME;
        let time = |name: &str| {
            leaf(
                "P",
                vec![
                    text(name),
                    text("KTime"),
                    text("Time"),
                    text(""),
                    Value::I64(stop),
                ],
            )
        };
        objects.push(node(
            "AnimationStack",
            vec![
                Value::I64(stack),
                object_name(&clip.name, "AnimStack"),
                text(""),
            ],
            vec![node(
                "Properties70",
                Vec::new(),
                vec![time("LocalStop"), time("ReferenceStop")],
            )],
        ));
        objects.push(node(
            "AnimationLayer",
            vec![
                Value::I64(layer),
                object_name("Layer0", "AnimLayer"),
                text(""),
            ],
            vec![node(
                "Properties70",
                Vec::new(),
                vec![p_num("Weight", 100.0)],
            )],
        ));
        connections.push(oo(layer, stack));
        let times: Vec<i64> = (0..clip.frames.len() as i64)
            .map(|f| f * KTIME_PER_FRAME)
            .collect();
        for (i, bone) in p.bones.iter().enumerate() {
            let mut turn = Vec::with_capacity(clip.frames.len());
            let (rest_turn, rest_size) = rotation_and_scale(&bone.local);
            let mut previous = rest_turn;
            for frame in &clip.frames {
                previous = nearest_turn(rotation_and_scale(&frame[i]).0, previous);
                turn.push(previous);
            }
            let moved: Vec<[f32; 3]> = clip
                .frames
                .iter()
                .map(|f| [f[i][0][3], f[i][1][3], f[i][2][3]])
                .collect();
            let sized: Vec<[f32; 3]> = clip
                .frames
                .iter()
                .map(|f| rotation_and_scale(&f[i]).1)
                .collect();
            let rest = &bone.local;
            let parts = [
                (
                    "Lcl Translation",
                    "T",
                    moved,
                    [rest[0][3], rest[1][3], rest[2][3]],
                ),
                ("Lcl Rotation", "R", turn, rest_turn),
                ("Lcl Scaling", "S", sized, rest_size),
            ];
            for (property, short, values, rest) in parts {
                let still = values
                    .iter()
                    .all(|v| v.iter().zip(&rest).all(|(a, b)| (a - b).abs() < 1e-4));
                if still {
                    continue;
                }
                let curve_node = ids.next();
                curve_nodes += 1;
                let first = values[0];
                objects.push(node(
                    "AnimationCurveNode",
                    vec![
                        Value::I64(curve_node),
                        object_name(short, "AnimCurveNode"),
                        text(""),
                    ],
                    vec![node(
                        "Properties70",
                        Vec::new(),
                        vec![
                            p_num("d|X", f64::from(first[0])),
                            p_num("d|Y", f64::from(first[1])),
                            p_num("d|Z", f64::from(first[2])),
                        ],
                    )],
                ));
                connections.push(oo(curve_node, layer));
                connections.push(op(curve_node, bone_ids[i], property));
                for (axis, label) in ["d|X", "d|Y", "d|Z"].into_iter().enumerate() {
                    let curve = ids.next();
                    curves += 1;
                    let keys: Vec<f32> = values.iter().map(|v| v[axis]).collect();
                    objects.push(node(
                        "AnimationCurve",
                        vec![Value::I64(curve), object_name("", "AnimCurve"), text("")],
                        vec![
                            leaf("Default", vec![Value::F64(f64::from(keys[0]))]),
                            leaf("KeyVer", vec![Value::I32(4009)]),
                            leaf("KeyTime", vec![Value::I64s(times.clone())]),
                            leaf("KeyValueFloat", vec![Value::F32s(keys)]),
                            // linear, for all keys
                            leaf("KeyAttrFlags", vec![Value::I32s(vec![4])]),
                            leaf("KeyAttrDataFloat", vec![Value::F32s(vec![0.0; 4])]),
                            leaf(
                                "KeyAttrRefCount",
                                vec![Value::I32s(vec![times.len() as i32])],
                            ),
                        ],
                    ));
                    connections.push(op(curve, curve_node, label));
                }
            }
        }
    }

    let definition = |kind: &str, count: i32| {
        node(
            "ObjectType",
            vec![text(kind)],
            vec![leaf("Count", vec![Value::I32(count)])],
        )
    };
    let mut definitions = vec![
        leaf("Version", vec![Value::I32(100)]),
        leaf(
            "Count",
            vec![Value::I32(
                1 + models
                    + geometries
                    + material_count
                    + texture_count * 2
                    + deformers
                    + attributes
                    + poses
                    + stacks * 2
                    + curve_nodes
                    + curves,
            )],
        ),
        definition("GlobalSettings", 1),
        definition("Model", models),
        definition("Geometry", geometries),
        definition("Material", material_count),
    ];
    if texture_count > 0 {
        definitions.push(definition("Texture", texture_count));
        definitions.push(definition("Video", texture_count));
    }
    if deformers > 0 {
        definitions.push(definition("Deformer", deformers));
    }
    if attributes > 0 {
        definitions.push(definition("NodeAttribute", attributes));
    }
    if poses > 0 {
        definitions.push(definition("Pose", poses));
    }
    if stacks > 0 {
        definitions.push(definition("AnimationStack", stacks));
        definitions.push(definition("AnimationLayer", stacks));
        definitions.push(definition("AnimationCurveNode", curve_nodes));
        definitions.push(definition("AnimationCurve", curves));
    }
    let (up_axis, front_axis, coord_sign) = match p.up {
        Up::Y => (1, 2, 1),
        Up::Z => (2, 1, -1),
    };
    let top = vec![
        node(
            "FBXHeaderExtension",
            Vec::new(),
            vec![
                leaf("FBXHeaderVersion", vec![Value::I32(1003)]),
                leaf("FBXVersion", vec![Value::I32(VERSION as i32)]),
                leaf("EncryptionType", vec![Value::I32(0)]),
                leaf("Creator", vec![text("CitrusTool")]),
            ],
        ),
        leaf("FileId", vec![Value::Bytes(FILE_ID.to_vec())]),
        leaf("CreationTime", vec![text("1970-01-01 10:00:00:000")]),
        leaf("Creator", vec![text("CitrusTool")]),
        node(
            "GlobalSettings",
            Vec::new(),
            vec![
                leaf("Version", vec![Value::I32(1000)]),
                node(
                    "Properties70",
                    Vec::new(),
                    vec![
                        p_int("UpAxis", up_axis),
                        p_int("UpAxisSign", 1),
                        p_int("FrontAxis", front_axis),
                        p_int("FrontAxisSign", coord_sign),
                        p_int("CoordAxis", 0),
                        p_int("CoordAxisSign", 1),
                        p_int("OriginalUpAxis", up_axis),
                        p_int("OriginalUpAxisSign", 1),
                        p_num("UnitScaleFactor", 1.0),
                        p_num("OriginalUnitScaleFactor", 1.0),
                    ],
                ),
            ],
        ),
        node(
            "Documents",
            Vec::new(),
            vec![
                leaf("Count", vec![Value::I32(1)]),
                node(
                    "Document",
                    vec![Value::I64(ids.next()), text("Scene"), text("Scene")],
                    vec![leaf("RootNode", vec![Value::I64(0)])],
                ),
            ],
        ),
        leaf("References", Vec::new()),
        node("Definitions", Vec::new(), definitions),
        node("Objects", Vec::new(), objects),
        node("Connections", Vec::new(), connections),
    ];
    let mut out = Vec::new();
    out.extend_from_slice(b"Kaydara FBX Binary  \x00\x1a\x00");
    out.extend_from_slice(&VERSION.to_le_bytes());
    for n in &top {
        write_node(&mut out, n);
    }
    out.extend_from_slice(&[0u8; 13]);
    // the footer every Autodesk reader looks for
    out.extend_from_slice(&FOOT_ID);
    out.extend_from_slice(&[0u8; 4]);
    let padding = (16 - out.len() % 16) % 16;
    out.extend(std::iter::repeat_n(0u8, padding));
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&[0u8; 120]);
    out.extend_from_slice(&FOOT_END);
    Ok(vec![Output {
        path: format!("{}.fbx", p.name),
        bytes: out,
    }])
}

const FILE_ID: [u8; 16] = [
    0x28, 0xb3, 0x2a, 0xeb, 0xb6, 0x24, 0xcc, 0xc2, 0xbf, 0xc8, 0xb0, 0x2a, 0xa9, 0x2b, 0xfc, 0xf1,
];
const FOOT_ID: [u8; 16] = [
    0xfa, 0xbc, 0xab, 0x09, 0xd0, 0xc8, 0xd4, 0x66, 0xb1, 0x76, 0xfb, 0x83, 0x1c, 0xf7, 0x26, 0x7e,
];
const FOOT_END: [u8; 16] = [
    0xf8, 0x5a, 0x8c, 0x6a, 0xde, 0xf5, 0xd9, 0x7e, 0xec, 0xe9, 0x0c, 0xe3, 0x75, 0x8f, 0x29, 0x0b,
];
