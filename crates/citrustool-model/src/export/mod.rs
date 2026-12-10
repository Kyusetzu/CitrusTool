//! Exports for model editors. Every format works from one prepared copy of the model: the chosen
//! up axis and scale applied, names made safe and unique, each map's UV transform baked into a UV
//! channel of its own, skin weights summing to one, and the textures as PNG files.

mod collada;
mod fbx;
mod gltf;
mod obj;
mod simple;
mod usd;

use std::collections::{HashMap, HashSet};

use std::path::{Path, PathBuf};

use crate::ModelError;
use crate::anim::{Animation, Kind};
use crate::cgfx::{determinant, multiply, rotate, transform};
use crate::image::encode_png;
use crate::pose;
use crate::render::Textures;
use crate::scene::{AlphaTest, MapRole, Mapping, Model, Wrap};

/// A file format to export to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// glTF 2.0 with its `.bin` and PNG files beside it.
    Gltf,
    /// glTF 2.0 in one binary file, textures inside.
    Glb,
    /// Autodesk FBX 7.4, binary.
    Fbx,
    /// COLLADA 1.4.1.
    Dae,
    /// Wavefront OBJ with an MTL file.
    Obj,
    /// Valve SMD, as the older mod tools read.
    Smd,
    /// Stanford PLY, binary, one merged mesh.
    Ply,
    /// STL, binary, the shape alone.
    Stl,
    /// USD, as text.
    Usda,
}

impl Format {
    pub const ALL: [Format; 9] = [
        Format::Glb,
        Format::Gltf,
        Format::Fbx,
        Format::Dae,
        Format::Obj,
        Format::Usda,
        Format::Smd,
        Format::Ply,
        Format::Stl,
    ];

    pub fn word(self) -> &'static str {
        match self {
            Format::Gltf => "glTF 2.0 (.gltf)",
            Format::Glb => "glTF 2.0 binary (.glb)",
            Format::Fbx => "FBX 7.4 (.fbx)",
            Format::Dae => "COLLADA (.dae)",
            Format::Obj => "Wavefront OBJ (.obj)",
            Format::Smd => "Valve SMD (.smd)",
            Format::Ply => "Stanford PLY (.ply)",
            Format::Stl => "STL (.stl)",
            Format::Usda => "USD (.usda)",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Format::Gltf => "gltf",
            Format::Glb => "glb",
            Format::Fbx => "fbx",
            Format::Dae => "dae",
            Format::Obj => "obj",
            Format::Smd => "smd",
            Format::Ply => "ply",
            Format::Stl => "stl",
            Format::Usda => "usda",
        }
    }

    /// The format with this extension or short name.
    pub fn parse(text: &str) -> Option<Format> {
        Format::ALL
            .into_iter()
            .find(|f| f.extension().eq_ignore_ascii_case(text))
    }

    /// Whether it can carry a skeleton's animation.
    pub fn holds_animation(self) -> bool {
        self.holds_skeleton()
    }

    /// Whether the format can hold a skeleton and skin weights.
    pub fn holds_skeleton(self) -> bool {
        matches!(
            self,
            Format::Gltf | Format::Glb | Format::Fbx | Format::Dae | Format::Smd
        )
    }

    /// Whether the format can point at textures at all.
    pub fn holds_textures(self) -> bool {
        !matches!(self, Format::Stl)
    }

    /// Whether the format can store materials with several maps.
    pub fn holds_vertex_colors(self) -> bool {
        matches!(
            self,
            Format::Gltf
                | Format::Glb
                | Format::Fbx
                | Format::Dae
                | Format::Obj
                | Format::Ply
                | Format::Usda
        )
    }
}

/// An editor to prepare the export for: sets the format and the axes it expects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Blender,
    Maya,
    Max3ds,
    Cinema4d,
    Houdini,
    Unity,
    Unreal,
    Godot,
    ZBrush,
    SketchUp,
    Noesis,
    SourceTools,
    MeshLab,
    Printing,
    Usd,
}

impl Target {
    pub const ALL: [Target; 15] = [
        Target::Blender,
        Target::Maya,
        Target::Max3ds,
        Target::Cinema4d,
        Target::Houdini,
        Target::Unity,
        Target::Unreal,
        Target::Godot,
        Target::ZBrush,
        Target::SketchUp,
        Target::Noesis,
        Target::SourceTools,
        Target::MeshLab,
        Target::Printing,
        Target::Usd,
    ];

    pub fn word(self) -> &'static str {
        match self {
            Target::Blender => "Blender",
            Target::Maya => "Maya",
            Target::Max3ds => "3ds Max",
            Target::Cinema4d => "Cinema 4D",
            Target::Houdini => "Houdini",
            Target::Unity => "Unity",
            Target::Unreal => "Unreal Engine",
            Target::Godot => "Godot",
            Target::ZBrush => "ZBrush",
            Target::SketchUp => "SketchUp",
            Target::Noesis => "Noesis, older tools",
            Target::SourceTools => "Source mod tools",
            Target::MeshLab => "MeshLab",
            Target::Printing => "3D printing",
            Target::Usd => "USD apps (Omniverse, Apple)",
        }
    }

    /// The short name the command line takes.
    pub fn key(self) -> &'static str {
        match self {
            Target::Blender => "blender",
            Target::Maya => "maya",
            Target::Max3ds => "3dsmax",
            Target::Cinema4d => "cinema4d",
            Target::Houdini => "houdini",
            Target::Unity => "unity",
            Target::Unreal => "unreal",
            Target::Godot => "godot",
            Target::ZBrush => "zbrush",
            Target::SketchUp => "sketchup",
            Target::Noesis => "noesis",
            Target::SourceTools => "source",
            Target::MeshLab => "meshlab",
            Target::Printing => "print",
            Target::Usd => "usd",
        }
    }

    pub fn parse(text: &str) -> Option<Target> {
        Target::ALL
            .into_iter()
            .find(|t| t.key().eq_ignore_ascii_case(text))
    }

    /// What the editor reads best.
    pub fn options(self) -> Options {
        let base = Options::default();
        match self {
            Target::Blender => Options {
                format: Format::Glb,
                ..base
            },
            Target::Maya | Target::Houdini => Options {
                format: Format::Fbx,
                ..base
            },
            Target::Max3ds => Options {
                format: Format::Fbx,
                up: Up::Z,
                ..base
            },
            Target::Cinema4d | Target::Noesis => Options {
                format: Format::Dae,
                ..base
            },
            Target::Unity => Options {
                format: Format::Fbx,
                ..base
            },
            Target::Unreal => Options {
                format: Format::Fbx,
                up: Up::Z,
                scale: 10.0,
                ..base
            },
            Target::Godot => Options {
                format: Format::Glb,
                ..base
            },
            Target::ZBrush => Options {
                format: Format::Obj,
                ..base
            },
            Target::SketchUp => Options {
                format: Format::Dae,
                up: Up::Z,
                ..base
            },
            Target::SourceTools => Options {
                format: Format::Smd,
                up: Up::Z,
                ..base
            },
            Target::MeshLab => Options {
                format: Format::Ply,
                ..base
            },
            Target::Printing => Options {
                format: Format::Stl,
                up: Up::Z,
                ..base
            },
            Target::Usd => Options {
                format: Format::Usda,
                ..base
            },
        }
    }
}

/// Which axis points up in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Up {
    #[default]
    Y,
    Z,
}

/// What happens to textures' alpha channels. Many game textures use it as a mask for something
/// other than transparency, so editors would otherwise show holes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AlphaOut {
    /// In the PNG, as the game has it.
    #[default]
    Keep,
    /// Solid PNGs.
    Strip,
    /// Solid PNGs and the alpha as a grey `_alpha.png` beside each.
    Split,
}

/// How to export.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    pub format: Format,
    pub up: Up,
    pub scale: f32,
    /// V runs the other way in the file.
    pub flip_v: bool,
    pub skeleton: bool,
    pub normals: bool,
    pub tangents: bool,
    pub vertex_colors: bool,
    pub textures: bool,
    pub alpha: AlphaOut,
    /// Also the meshes the game keeps hidden until it needs them.
    pub hidden_meshes: bool,
    /// Every map's PNG, not just those the format has a slot for.
    pub all_maps: bool,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            format: Format::Glb,
            up: Up::Y,
            scale: 1.0,
            flip_v: false,
            skeleton: true,
            normals: true,
            tangents: true,
            vertex_colors: true,
            textures: true,
            alpha: AlphaOut::Keep,
            hidden_meshes: false,
            all_maps: true,
        }
    }
}

/// One file of an export, by its path in the export folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub path: String,
    pub bytes: Vec<u8>,
}

/// A map of a prepared material.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Slot {
    pub role: MapRole,
    /// The PNG's path in the export folder; `None` when textures are off or it was not found.
    pub file: Option<String>,
    pub alpha_file: Option<String>,
    pub name: String,
    /// The UV channel of the mesh; `None` for a reflection or projection.
    pub channel: Option<usize>,
    pub mapping: Mapping,
    pub wrap_u: Wrap,
    pub wrap_v: Wrap,
    pub linear: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PreparedMaterial {
    pub name: String,
    pub diffuse: [f32; 4],
    pub ambient: [f32; 4],
    pub specular: [f32; 4],
    pub emission: [f32; 4],
    pub blend: bool,
    pub cutout: Option<f32>,
    pub two_sided: bool,
    pub slots: Vec<Slot>,
}

impl PreparedMaterial {
    pub fn slot(&self, role: MapRole) -> Option<&Slot> {
        self.slots
            .iter()
            .find(|s| s.role == role && s.file.is_some())
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct PreparedMesh {
    /// Its place among the model's meshes.
    pub source: usize,
    pub name: String,
    pub material: usize,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub tangents: Vec<[f32; 3]>,
    pub colors: Vec<[f32; 4]>,
    pub channels: Vec<Vec<[f32; 2]>>,
    pub joints: Vec<[u16; 4]>,
    pub weights: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PreparedBone {
    pub name: String,
    pub parent: Option<usize>,
    pub world: [[f32; 4]; 3],
    pub local: [[f32; 4]; 3],
    pub inverse: [[f32; 4]; 3],
}

/// The model as the formats get it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Prepared {
    pub name: String,
    pub up: Up,
    pub meshes: Vec<PreparedMesh>,
    pub materials: Vec<PreparedMaterial>,
    pub bones: Vec<PreparedBone>,
    pub clips: Vec<PreparedClip>,
    pub scale: f32,
    pub flip_v: bool,
}

/// What plays together under a name, to go into an export. Only a skeleton's moves can: the formats
/// have no common way to animate a material or a mesh's visibility.
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    pub name: String,
    pub frames: f32,
    pub animations: Vec<Animation>,
}

/// A clip as the formats get it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PreparedClip {
    pub name: String,
    /// For each whole frame, each bone's matrix in its parent.
    pub frames: Vec<Vec<[[f32; 4]; 3]>>,
    /// The same in the model, for a format that can only hold rigid bones.
    pub worlds: Vec<Vec<[[f32; 4]; 3]>>,
}

/// The game's frames a second.
pub(crate) const FRAMES_PER_SECOND: f32 = 30.0;

/// A matrix's parts: translation, rotation (X, Y, Z, W) and scale. A shear does not survive.
pub(crate) fn decompose(m: &[[f32; 4]; 3]) -> ([f32; 3], [f32; 4], [f32; 3]) {
    let r = rigid(m);
    let along = |c: usize| (0..3).map(|i| m[i][c] * r[i][c]).sum::<f32>();
    let (a, b, c) = (r[0], r[1], r[2]);
    let trace = a[0] + b[1] + c[2];
    let mut q = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [
            (c[1] - b[2]) / s,
            (a[2] - c[0]) / s,
            (b[0] - a[1]) / s,
            s / 4.0,
        ]
    } else if a[0] > b[1] && a[0] > c[2] {
        let s = (1.0 + a[0] - b[1] - c[2]).sqrt() * 2.0;
        [
            s / 4.0,
            (a[1] + b[0]) / s,
            (a[2] + c[0]) / s,
            (c[1] - b[2]) / s,
        ]
    } else if b[1] > c[2] {
        let s = (1.0 + b[1] - a[0] - c[2]).sqrt() * 2.0;
        [
            (a[1] + b[0]) / s,
            s / 4.0,
            (b[2] + c[1]) / s,
            (a[2] - c[0]) / s,
        ]
    } else {
        let s = (1.0 + c[2] - a[0] - b[1]).sqrt() * 2.0;
        [
            (a[2] + c[0]) / s,
            (b[2] + c[1]) / s,
            s / 4.0,
            (b[0] - a[1]) / s,
        ]
    };
    let length = q.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-9);
    q = q.map(|v| v / length);
    (
        [m[0][3], m[1][3], m[2][3]],
        q,
        [along(0), along(1), along(2)],
    )
}

/// The model with the vertices of collapsed bones where the bone's rigid form puts them.
fn brought_back(model: &Model) -> Model {
    let mut out = model.clone();
    for mesh in &mut out.meshes {
        for c in std::mem::take(&mut mesh.collapsed) {
            let v = c.vertex as usize;
            let bone = mesh
                .joints
                .get(v)
                .and_then(|j| model.bones.get(usize::from(j[0])));
            let Some(bone) = bone else { continue };
            let world = rigid(&bone.world);
            if let Some(p) = mesh.positions.get_mut(v) {
                *p = transform(&world, c.position);
            }
            if let Some(n) = mesh.normals.get_mut(v) {
                *n = rotate(&world, c.normal);
            }
        }
    }
    out
}

/// Each bone's matrix in its parent.
pub(crate) fn locals_of(bones: &[PreparedBone], worlds: &[[[f32; 4]; 3]]) -> Vec<[[f32; 4]; 3]> {
    bones
        .iter()
        .zip(worlds)
        .map(|(bone, world)| match bone.parent {
            Some(p) => multiply(&invert(&worlds[p]), world),
            None => *world,
        })
        .collect()
}

/// Frames of one exported clip, at most.
const MAX_CLIP_FRAMES: f32 = 65536.0;

/// Each frame of `clip`, with bones that end up where the game has them: a bone here stays rigid in
/// the bind pose, so its motion is what the game's bone does to the bind pose.
fn prepare_clip(
    model: &Model,
    clip: &Clip,
    options: &Options,
    rest: &[PreparedBone],
) -> Option<PreparedClip> {
    let playing: Vec<&Animation> = clip
        .animations
        .iter()
        .filter(|a| a.kind == Kind::Skeletal)
        .collect();
    if playing.is_empty() || rest.is_empty() {
        return None;
    }
    let (up, s) = (options.up, options.scale);
    let count = clip.frames.ceil().max(0.0) as usize + 1;
    let worlds: Vec<Vec<[[f32; 4]; 3]>> = (0..count)
        .map(|frame| {
            let bones = pose::bones_at(model, &playing, frame as f32);
            bones
                .iter()
                .zip(&model.bones)
                .zip(rest)
                .map(|((now, then), rest)| {
                    let now = converted_matrix(&now.world, up, s);
                    if determinant(&then.world).abs() < 1e-12 {
                        return now;
                    }
                    let then = converted_matrix(&then.world, up, s);
                    multiply(&multiply(&now, &invert(&then)), &rest.world)
                })
                .collect()
        })
        .collect();
    let frames = worlds
        .iter()
        .map(|worlds| locals_of(rest, worlds))
        .collect();
    Some(PreparedClip {
        name: safe_name(&clip.name),
        frames,
        worlds,
    })
}

/// A name as a file name: nothing that leaves the folder or that a tool stumbles over.
pub fn safe_name(name: &str) -> String {
    let out: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let out = out.trim_matches('.').to_string();
    if out.is_empty() {
        "unnamed".into()
    } else {
        out
    }
}

/// `names` made unique by a number.
pub(crate) fn unique(names: impl Iterator<Item = String>) -> Vec<String> {
    let mut taken: HashSet<String> = HashSet::new();
    names
        .map(|n| {
            let mut name = n.clone();
            let mut count = 1;
            while !taken.insert(name.to_ascii_lowercase()) {
                count += 1;
                name = format!("{n}_{count}");
            }
            name
        })
        .collect()
}

/// A name as a COLLADA id, which may not start with a digit.
fn identifier(name: String, format: Format) -> String {
    if format == Format::Dae && !name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
        format!("_{name}")
    } else {
        name
    }
}

/// A bone's transform as a rotation and a place alone. The export holds the bind pose, where the
/// vertices are already in the model's space, so a bone's scale changes nothing, and editors
/// cannot hold everything a game's can: a mirrored axis, a sheared one, or a bone scaled to nothing.
pub(crate) fn rigid(m: &[[f32; 4]; 3]) -> [[f32; 4]; 3] {
    let unit = |v: [f32; 3]| {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        (l > 1e-6).then(|| [v[0] / l, v[1] / l, v[2] / l])
    };
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let x = unit([m[0][0], m[1][0], m[2][0]]).unwrap_or([1.0, 0.0, 0.0]);
    let upright = |v: [f32; 3]| {
        let d = dot(v, x);
        unit([v[0] - x[0] * d, v[1] - x[1] * d, v[2] - x[2] * d])
    };
    let y = upright([m[0][1], m[1][1], m[2][1]])
        .or_else(|| upright([0.0, 1.0, 0.0]))
        .or_else(|| upright([0.0, 0.0, 1.0]))
        .unwrap_or([0.0, 1.0, 0.0]);
    let z = [
        x[1] * y[2] - x[2] * y[1],
        x[2] * y[0] - x[0] * y[2],
        x[0] * y[1] - x[1] * y[0],
    ];
    [
        [x[0], y[0], z[0], m[0][3]],
        [x[1], y[1], z[1], m[1][3]],
        [x[2], y[2], z[2], m[2][3]],
    ]
}

/// The inverse of a rigid or scaled transform.
pub(crate) fn invert(m: &[[f32; 4]; 3]) -> [[f32; 4]; 3] {
    let [a, b, c] = [m[0], m[1], m[2]];
    let c0 = [
        b[1] * c[2] - b[2] * c[1],
        b[2] * c[0] - b[0] * c[2],
        b[0] * c[1] - b[1] * c[0],
    ];
    let det = a[0] * c0[0] + a[1] * c0[1] + a[2] * c0[2];
    if det.abs() < 1e-12 {
        return [
            [1.0, 0.0, 0.0, -m[0][3]],
            [0.0, 1.0, 0.0, -m[1][3]],
            [0.0, 0.0, 1.0, -m[2][3]],
        ];
    }
    let i = 1.0 / det;
    let r = [
        [
            c0[0] * i,
            (a[2] * c[1] - a[1] * c[2]) * i,
            (a[1] * b[2] - a[2] * b[1]) * i,
        ],
        [
            c0[1] * i,
            (a[0] * c[2] - a[2] * c[0]) * i,
            (a[2] * b[0] - a[0] * b[2]) * i,
        ],
        [
            c0[2] * i,
            (a[1] * c[0] - a[0] * c[1]) * i,
            (a[0] * b[1] - a[1] * b[0]) * i,
        ],
    ];
    let t = [m[0][3], m[1][3], m[2][3]];
    let mut out = [[0.0; 4]; 3];
    for k in 0..3 {
        out[k] = [
            r[k][0],
            r[k][1],
            r[k][2],
            -(r[k][0] * t[0] + r[k][1] * t[1] + r[k][2] * t[2]),
        ];
    }
    out
}

/// Euler angles (X, then Y, then Z) of a rotation, in radians; scale is taken out.
pub(crate) fn euler(m: &[[f32; 4]; 3]) -> [f32; 3] {
    let length = |c: usize| {
        (m[0][c].powi(2) + m[1][c].powi(2) + m[2][c].powi(2))
            .sqrt()
            .max(1e-9)
    };
    let (sx, sy, sz) = (length(0), length(1), length(2));
    let (r00, r10, r20) = (m[0][0] / sx, m[1][0] / sx, m[2][0] / sx);
    let (r21, r22) = (m[2][1] / sy, m[2][2] / sz);
    let y = (-r20).clamp(-1.0, 1.0).asin();
    if r20.abs() < 0.9999 {
        [r21.atan2(r22), y, r10.atan2(r00)]
    } else {
        // straight up or down: X and Z turn about the same line, by Y's sign
        let (r01, r11) = (m[0][1] / sy, m[1][1] / sy);
        [(r01 * -r20.signum()).atan2(r11), y, 0.0]
    }
}

/// The scale of each axis of a transform.
pub(crate) fn scale_of(m: &[[f32; 4]; 3]) -> [f32; 3] {
    let length = |c: usize| (m[0][c].powi(2) + m[1][c].powi(2) + m[2][c].powi(2)).sqrt();
    [length(0), length(1), length(2)]
}

fn converted_point(p: [f32; 3], up: Up, scale: f32) -> [f32; 3] {
    let d = converted_direction(p, up);
    [d[0] * scale, d[1] * scale, d[2] * scale]
}

fn converted_direction(p: [f32; 3], up: Up) -> [f32; 3] {
    match up {
        Up::Y => p,
        Up::Z => [p[0], -p[2], p[1]],
    }
}

/// A bone's transform with the file's axes and scale: same motion, other coordinates.
fn converted_matrix(m: &[[f32; 4]; 3], up: Up, scale: f32) -> [[f32; 4]; 3] {
    let column = |c: usize| converted_direction([m[0][c], m[1][c], m[2][c]], up);
    // columns are images of the axes: turn them, and name them by the turned axes
    let (x, y, z) = (column(0), column(1), column(2));
    let t = converted_point([m[0][3], m[1][3], m[2][3]], up, scale);
    let (new_y, new_z) = match up {
        Up::Y => (y, z),
        Up::Z => ([-z[0], -z[1], -z[2]], y),
    };
    [
        [x[0], new_y[0], new_z[0], t[0]],
        [x[1], new_y[1], new_z[1], t[1]],
        [x[2], new_y[2], new_z[2], t[2]],
    ]
}

/// The same UV through a map's transform.
fn baked(uv: [f32; 2], matrix: &[[f32; 3]; 2]) -> [f32; 2] {
    [
        matrix[0][0] * uv[0] + matrix[0][1] * uv[1] + matrix[0][2],
        matrix[1][0] * uv[0] + matrix[1][1] * uv[1] + matrix[1][2],
    ]
}

/// The textures as PNGs under `textures/`, and what each name became.
struct TextureFiles {
    out: Vec<Output>,
    files: HashMap<String, (String, Option<String>)>,
}

fn texture_files(
    model: &Model,
    textures: &Textures,
    options: &Options,
) -> Result<TextureFiles, ModelError> {
    let mut result = TextureFiles {
        out: Vec::new(),
        files: HashMap::new(),
    };
    if !options.textures || !options.format.holds_textures() {
        return Ok(result);
    }
    let names = model.texture_names();
    let safe = unique(names.iter().map(|n| safe_name(n)));
    for (name, safe) in names.iter().zip(safe) {
        let Some(image) = textures.map.get(name).and_then(|t| t.levels.first()) else {
            continue;
        };
        let path = format!("textures/{safe}.png");
        let solid: Vec<[u8; 4]> = image
            .pixels
            .iter()
            .map(|p| [p[0], p[1], p[2], 255])
            .collect();
        let bytes = match options.alpha {
            AlphaOut::Keep => encode_png(image.width, image.height, &image.pixels)?,
            AlphaOut::Strip | AlphaOut::Split => encode_png(image.width, image.height, &solid)?,
        };
        result.out.push(Output {
            path: path.clone(),
            bytes,
        });
        let mut alpha = None;
        if options.alpha == AlphaOut::Split && image.pixels.iter().any(|p| p[3] != 255) {
            let grey: Vec<[u8; 4]> = image
                .pixels
                .iter()
                .map(|p| [p[3], p[3], p[3], 255])
                .collect();
            let alpha_path = format!("textures/{safe}_alpha.png");
            result.out.push(Output {
                path: alpha_path.clone(),
                bytes: encode_png(image.width, image.height, &grey)?,
            });
            alpha = Some(alpha_path);
        }
        result.files.insert(name.clone(), (path, alpha));
    }
    Ok(result)
}

/// Prepares `model`; returns it with the PNG files and the texture names that were not found.
pub(crate) fn prepare(
    model: &Model,
    textures: &Textures,
    options: &Options,
    hidden: &[usize],
) -> Result<(Prepared, Vec<Output>, Vec<String>), ModelError> {
    let files = texture_files(model, textures, options)?;
    let missing: Vec<String> = model
        .texture_names()
        .into_iter()
        .filter(|n| !textures.map.contains_key(n))
        .collect();
    // the UV channels each material's maps need: its UV set through its transform
    let mut channels: Vec<Vec<(usize, [[f32; 3]; 2])>> = Vec::new();
    let material_names = unique(model.materials.iter().map(|m| safe_name(&m.name)));
    let mut materials = Vec::new();
    for (m, name) in model.materials.iter().zip(material_names) {
        let mut own: Vec<(usize, [[f32; 3]; 2])> = Vec::new();
        let mut slots = Vec::new();
        for map in m.maps.iter().flatten() {
            let found = files.files.get(&map.texture);
            // the file's own stem: two names that come out alike stay apart here too
            let stem = found
                .and_then(|f| f.0.rsplit('/').next())
                .and_then(|f| f.strip_suffix(".png"))
                .map_or_else(|| safe_name(&map.texture), str::to_string);
            let channel = if map.mapping == Mapping::Uv {
                let key = (map.uv_set, map.matrix);
                Some(own.iter().position(|k| *k == key).unwrap_or_else(|| {
                    own.push(key);
                    own.len() - 1
                }))
            } else {
                None
            };
            slots.push(Slot {
                role: map.role,
                file: found.map(|f| f.0.clone()),
                alpha_file: found.and_then(|f| f.1.clone()),
                name: identifier(stem, options.format),

                channel,
                mapping: map.mapping,
                wrap_u: map.wrap_u,
                wrap_v: map.wrap_v,
                linear: map.linear_mag,
            });
        }
        channels.push(own);
        let cutout = match m.alpha_test {
            AlphaTest::Greater(r) | AlphaTest::GreaterEqual(r) => Some(f32::from(r) / 255.0),
            _ => None,
        };
        materials.push(PreparedMaterial {
            name: identifier(name, options.format),
            diffuse: m.diffuse,
            ambient: m.ambient,
            specular: m.specular,
            emission: m.emission,
            blend: m.blend.enabled,
            cutout,
            two_sided: m.cull == crate::scene::Cull::Never,
            slots,
        });
    }
    let chosen: Vec<(usize, &crate::scene::Mesh)> = model
        .meshes
        .iter()
        .enumerate()
        .filter(|(i, m)| !hidden.contains(i) && (options.hidden_meshes || m.visible))
        .filter(|(_, m)| !m.indices.is_empty())
        .collect();
    let mesh_names = unique(chosen.iter().map(|(_, m)| safe_name(&m.name)));
    let (up, s) = (options.up, options.scale);
    let skeleton = options.skeleton && options.format.holds_skeleton() && !model.bones.is_empty();
    let colors = options.vertex_colors && options.format.holds_vertex_colors();
    let mut meshes = Vec::new();
    for ((source, mesh), name) in chosen.into_iter().zip(mesh_names) {
        let mut out = PreparedMesh {
            source,
            name: identifier(name, options.format),
            material: mesh.material,
            indices: mesh.indices.clone(),
            positions: mesh
                .positions
                .iter()
                .map(|&p| converted_point(p, up, s))
                .collect(),
            ..PreparedMesh::default()
        };
        if options.normals {
            out.normals = mesh
                .normals
                .iter()
                .map(|&p| unit_or(converted_direction(p, up), [0.0, 0.0, 1.0]))
                .collect();
        }
        if options.tangents && options.normals {
            out.tangents = mesh
                .tangents
                .iter()
                .map(|&p| unit_or(converted_direction(p, up), [1.0, 0.0, 0.0]))
                .collect();
        }
        if colors {
            out.colors = mesh.colors.clone();
        }
        let wanted = channels.get(mesh.material).map_or(&[][..], Vec::as_slice);
        for (set, matrix) in wanted {
            let source = &mesh.uvs[*set];
            let mut uv: Vec<[f32; 2]> = if source.is_empty() {
                vec![[0.0, 0.0]; mesh.positions.len()]
            } else {
                source.iter().map(|&u| baked(u, matrix)).collect()
            };
            if options.flip_v {
                for u in &mut uv {
                    u[1] = 1.0 - u[1];
                }
            }
            out.channels.push(uv);
        }
        if skeleton {
            out.joints = mesh.joints.clone();
            out.weights = mesh
                .weights
                .iter()
                .map(|w| {
                    let sum: f32 = w.iter().sum();
                    if sum > 1e-6 {
                        [w[0] / sum, w[1] / sum, w[2] / sum, w[3] / sum]
                    } else {
                        [1.0, 0.0, 0.0, 0.0]
                    }
                })
                .collect();
        }
        meshes.push(out);
    }
    let mut bones = Vec::new();
    if skeleton {
        let names = unique(model.bones.iter().map(|b| safe_name(&b.name)));
        for (bone, name) in model.bones.iter().zip(names) {
            bones.push(PreparedBone {
                name: identifier(name, options.format),
                parent: bone.parent,
                world: rigid(&converted_matrix(&bone.world, up, s)),
                local: [[0.0; 4]; 3],
                inverse: [[0.0; 4]; 3],
            });
        }
        for i in 0..bones.len() {
            bones[i].inverse = invert(&bones[i].world);
            bones[i].local = match bones[i].parent {
                Some(p) => multiply(&invert(&bones[p].world), &bones[i].world),
                None => bones[i].world,
            };
        }
    }
    Ok((
        Prepared {
            name: safe_name(&model.name),
            up,
            meshes,
            materials,
            bones,
            clips: Vec::new(),
            scale: options.scale,
            flip_v: options.flip_v,
        },
        files.out,
        missing,
    ))
}

/// A unit vector, or `fallback` for one of no length.
fn unit_or(a: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    if a.iter().map(|v| v * v).sum::<f32>() > 1e-12 {
        normalized(a)
    } else {
        fallback
    }
}

pub(crate) fn normalized(a: [f32; 3]) -> [f32; 3] {
    let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    if l > 1e-9 {
        [a[0] / l, a[1] / l, a[2] / l]
    } else {
        a
    }
}

/// The files of an export, in memory: the model and its textures.
pub fn files(
    model: &Model,
    textures: &Textures,
    options: &Options,
    hidden: &[usize],
) -> Result<(Vec<Output>, Vec<String>), ModelError> {
    files_with(model, textures, options, hidden, &[])
}

/// [`files`], and clips to go with the skeleton where the format can hold them.
pub fn files_with(
    model: &Model,
    textures: &Textures,
    options: &Options,
    hidden: &[usize],
    clips: &[Clip],
) -> Result<(Vec<Output>, Vec<String>), ModelError> {
    let (mut prepared, mut pngs, mut missing) = prepare(model, textures, options, hidden)?;
    if options.format.holds_animation() {
        // every frame of a clip is posed and kept: as many as CGFX animations may have
        if let Some(c) = clips
            .iter()
            .find(|c| c.frames.is_nan() || c.frames > MAX_CLIP_FRAMES)
        {
            return Err(ModelError::Export(format!(
                "{} has {} frames; export takes 65,536 frames at most",
                c.name, c.frames
            )));
        }
        let mut ready: Vec<PreparedClip> = clips
            .iter()
            .filter_map(|c| prepare_clip(model, c, options, &prepared.bones))
            .collect();
        let names = unique(ready.iter().map(|c| c.name.clone()));
        for (clip, name) in ready.iter_mut().zip(names) {
            clip.name = name;
        }
        // a bone scaled to nothing until animated must not take its vertices with it for good
        if !ready.is_empty() && model.meshes.iter().any(|m| !m.collapsed.is_empty()) {
            (prepared, pngs, missing) = prepare(&brought_back(model), textures, options, hidden)?;
        }
        prepared.clips = ready;
    }
    if prepared.meshes.is_empty() {
        return Err(ModelError::Export(format!(
            "{} has no mesh to export",
            model.name
        )));
    }
    let mut out = match options.format {
        Format::Gltf => gltf::text(&prepared, &pngs)?,
        Format::Glb => gltf::binary(&prepared, &pngs)?,
        Format::Fbx => fbx::write(&prepared)?,
        Format::Dae => collada::with_clips(&prepared)?,
        Format::Obj => obj::write(&prepared)?,
        Format::Smd => simple::smd(&prepared)?,
        Format::Ply => simple::ply(&prepared)?,
        Format::Stl => simple::stl(&prepared)?,
        Format::Usda => usd::write(&prepared)?,
    };
    if options.format != Format::Glb {
        out.extend(pngs);
    }
    Ok((out, missing))
}

/// What an export did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Report {
    pub written: Vec<PathBuf>,
    /// Textures the model names that were found nowhere (a game fills some at runtime).
    pub missing: Vec<String>,
}

/// Exports `model` into `folder`.
pub fn export(
    model: &Model,
    textures: &Textures,
    options: &Options,
    hidden: &[usize],
    folder: &Path,
) -> Result<Report, ModelError> {
    export_with(model, textures, options, hidden, folder, &[])
}

/// [`export`], and clips to go with the skeleton where the format can hold them.
pub fn export_with(
    model: &Model,
    textures: &Textures,
    options: &Options,
    hidden: &[usize],
    folder: &Path,
    clips: &[Clip],
) -> Result<Report, ModelError> {
    let (out, missing) = files_with(model, textures, options, hidden, clips)?;
    let mut written = Vec::new();
    for file in out {
        let target = folder.join(&file.path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|source| ModelError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        citrus_core::output::write_file_atomic(
            &target,
            &[],
            citrus_core::output::WriteOptions {
                force: true,
                private: false,
            },
            |w| w.write_all(&file.bytes),
        )?;
        written.push(target);
    }
    Ok(Report { written, missing })
}

#[cfg(test)]
pub(crate) mod tests;
