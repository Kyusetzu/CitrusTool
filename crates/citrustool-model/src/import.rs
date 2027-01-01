//! A mesh from glTF back into a CGFX file. Each shape keeps its vertex layout, because a vertex
//! shader expects its attributes; the new data goes into the old buffers when it fits and at the end
//! of the file when it does not. Bones the palettes do not hold are refused: longer palettes would
//! rest on something unknown about the game.

use std::collections::{HashMap, HashSet};

use crate::ModelError;
use crate::bin::Reader;
use crate::cgfx::{self, determinant, rotate, transform};
use crate::export::{invert, normalized, safe_name, unique};
use crate::gltf_in::{GltfFile, GltfMesh};
use crate::patch::{Patch, checked, model_at};
use crate::scene::{self, Mapping, Model};

const NAME_POSITION: u32 = 0;
const NAME_NORMAL: u32 = 1;
const NAME_TANGENT: u32 = 2;
const NAME_COLOR: u32 = 3;
const NAME_UV: u32 = 4;
const NAME_BONE: u32 = 7;
const NAME_WEIGHT: u32 = 8;
const FORMAT_SHORT: u32 = 0x1402;
const FORMAT_BYTE: u32 = 0x1400;
const FORMAT_UBYTE: u32 = 0x1401;
const FORMAT_FLOAT: u32 = 0x1406;
const INDEX_UBYTE: u32 = 0x1401;
const INDEX_USHORT: u32 = 0x1403;
const INTERLEAVED: u32 = 0x4000_0002;
const CONSTANT: u32 = 0x8000_0000;
/// New buffers start on this.
const ALIGN: usize = 16;

/// How the file's numbers relate to the game's, when the file does not say.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ImportOptions {
    pub up_z: Option<bool>,
    pub scale: Option<f32>,
    pub flip_v: Option<bool>,
}

/// How a mesh fitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// In its old buffers: the file keeps its size.
    InPlace,
    /// New buffers at the end, of this many bytes.
    Appended(usize),
    /// It has no triangles any more, so it is hidden.
    Hidden,
}

/// What became of one mesh.
#[derive(Debug, Clone, PartialEq)]
pub struct MeshReport {
    pub name: String,
    pub vertices: (usize, usize),
    pub triangles: (usize, usize),
    pub level: Level,
    /// What was dropped, defaulted or reduced.
    pub notes: Vec<String>,
}

/// What an import did and did not do.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImportReport {
    pub done: Vec<MeshReport>,
    /// A mesh of the file, and why it did not go in.
    pub refused: Vec<(String, String)>,
    /// Meshes of the model the file does not hold, which stay as they are.
    pub untouched: Vec<String>,
    /// What concerns the whole file.
    pub notes: Vec<String>,
}

/// The changed file and its report.
#[derive(Debug, Clone, PartialEq)]
pub struct Imported {
    pub bytes: Vec<u8>,
    pub report: ImportReport,
}

/// An attribute of a shape's stream.
#[derive(Debug, Clone, Copy)]
struct Attr {
    at: usize,
    name: u32,
    format: u32,
    elements: usize,
    scale: f32,
    offset: usize,
}

impl Attr {
    fn size(&self) -> usize {
        match self.format {
            FORMAT_BYTE | FORMAT_UBYTE => 1,
            FORMAT_SHORT => 2,
            _ => 4,
        }
    }

    /// The largest stored number either way, or `None` for a float.
    fn range(&self) -> Option<(f32, f32)> {
        match self.format {
            FORMAT_BYTE => Some((-128.0, 127.0)),
            FORMAT_UBYTE => Some((0.0, 255.0)),
            FORMAT_SHORT => Some((-32768.0, 32767.0)),
            _ => None,
        }
    }
}

/// A shape's sub-mesh.
struct Sub {
    palette: Vec<usize>,
    smooth: bool,
    /// The descriptors of its faces.
    descriptors: Vec<usize>,
}

/// A shape as it can be written to.
struct Shape {
    at: usize,
    stream: usize,
    stride: usize,
    attrs: Vec<Attr>,
    subs: Vec<Sub>,
    /// A bone index that stands for all vertices, in place of an attribute.
    fixed_bone: Option<usize>,
}

fn read_shape(r: &Reader, at: usize) -> Option<Shape> {
    let mut stream = None;
    let mut fixed_bone = None;
    for s in r.pointers(at + 0x38)? {
        match r.u32(s)? {
            INTERLEAVED if stream.is_none() => stream = Some(s),
            CONSTANT => {
                if r.u32(s + 4)? == NAME_BONE {
                    let (_, first) = r.list(s + 0x18, 4)?;
                    fixed_bone = Some(r.f32(first)? as usize);
                }
            }
            _ => return None,
        }
    }
    let stream = stream?;
    let stride = usize::try_from(r.i32(stream + 0x24)?)
        .ok()
        .filter(|s| *s > 0)?;
    let mut attrs = Vec::new();
    for a in r.pointers(stream + 0x28)? {
        let attr = Attr {
            at: a,
            name: r.u32(a + 4)?,
            format: r.u32(a + 0x24)?,
            elements: usize::try_from(r.i32(a + 0x28)?)
                .ok()
                .filter(|e| (1..=4).contains(e))?,
            scale: r.f32(a + 0x2C)?,
            offset: usize::try_from(r.i32(a + 0x30)?).ok()?,
        };
        if !matches!(
            attr.format,
            FORMAT_BYTE | FORMAT_UBYTE | FORMAT_SHORT | FORMAT_FLOAT
        ) || attr.offset + attr.size() * attr.elements > stride
        {
            return None;
        }
        attrs.push(attr);
    }
    let mut subs = Vec::new();
    for sub in r.pointers(at + 0x2C)? {
        let (count, first) = r.list(sub, 4)?;
        let palette = (0..count)
            .map(|i| usize::try_from(r.i32(first + 4 * i)?).ok())
            .collect::<Option<Vec<usize>>>()?;
        let mut descriptors = Vec::new();
        for face in r.pointers(sub + 0xC)? {
            descriptors.extend(r.pointers(face)?);
        }
        subs.push(Sub {
            palette,
            smooth: r.u32(sub + 8)? == 2,
            descriptors,
        });
    }
    Some(Shape {
        at,
        stream,
        stride,
        attrs,
        subs,
        fixed_bone,
    })
}

/// The places of a name: the exact one if any, else what it was before an editor's suffix.
pub(crate) fn find_name(names: &[String], wanted: &str) -> Vec<usize> {
    let of = |name: &str| -> Vec<usize> {
        names
            .iter()
            .enumerate()
            .filter(|(_, n)| *n == name)
            .map(|(i, _)| i)
            .collect()
    };
    let exact = of(wanted);
    if exact.is_empty() {
        of(without_editor_suffix(wanted))
    } else {
        exact
    }
}

/// An attribute of a kind nothing here writes: its values would be lost.
fn unknown_attribute(attrs: &[Attr]) -> Option<u32> {
    attrs.iter().map(|a| a.name).find(|n| *n > NAME_WEIGHT)
}

/// Whether all but the given meshes of a model, and all other models, read as they did.
fn same_except(old: &[u8], new: &[u8], name: &str, touched: &[usize]) -> Result<(), String> {
    let read = |bytes: &[u8]| cgfx::models(bytes).map_err(|e| e.to_string());
    let (before, after) = (read(old)?, read(new)?);
    if before.len() != after.len() {
        return Err("a model is gone".to_string());
    }
    // by their text, so that a NaN in a file counts as the same
    let same =
        |a: &dyn std::fmt::Debug, b: &dyn std::fmt::Debug| format!("{a:?}") == format!("{b:?}");
    for (a, b) in before.iter().zip(&after) {
        if a.name != name {
            if !same(a, b) {
                return Err(format!("the model {} changed", a.name));
            }
            continue;
        }
        if !same(&a.bones, &b.bones) || !same(&a.materials, &b.materials) {
            return Err("its bones or materials changed".to_string());
        }
        for (i, (m, n)) in a.meshes.iter().zip(&b.meshes).enumerate() {
            if !touched.contains(&i) && !same(m, n) {
                return Err(format!("the mesh {} changed", m.name));
            }
        }
    }
    Ok(())
}

fn broken() -> ModelError {
    ModelError::Export("the file is not as its model says".to_string())
}

/// A glTF name as it was before an editor made it unique.
pub(crate) fn without_editor_suffix(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((base, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => base,
        _ => name,
    }
}

/// How the export spelled names, so that they can be found again.
pub(crate) fn exported_names<'a>(names: impl Iterator<Item = &'a str>) -> Vec<String> {
    unique(names.map(safe_name))
}

/// From the file's axes and size to the game's.
#[derive(Clone, Copy)]
pub(crate) struct Back {
    pub(crate) up_z: bool,
    pub(crate) scale: f32,
}

impl Back {
    pub(crate) fn direction(self, p: [f32; 3]) -> [f32; 3] {
        if self.up_z { [p[0], p[2], -p[1]] } else { p }
    }

    pub(crate) fn point(self, p: [f32; 3]) -> [f32; 3] {
        self.direction(p).map(|v| v / self.scale)
    }
}

/// An inverse of a texture transform.
pub(crate) fn inverted_map(m: &[[f32; 3]; 2]) -> Option<[[f32; 3]; 2]> {
    let det = m[0][0] * m[1][1] - m[0][1] * m[1][0];
    if det.abs() < 1e-9 || !det.is_finite() {
        return None;
    }
    let (a, b, c, d) = (m[1][1] / det, -m[0][1] / det, -m[1][0] / det, m[0][0] / det);
    Some([
        [a, b, -(a * m[0][2] + b * m[1][2])],
        [c, d, -(c * m[0][2] + d * m[1][2])],
    ])
}

/// The UV channels an export wrote for a material, as UV set and transform.
pub(crate) fn channels_of(material: &scene::Material) -> Vec<(usize, [[f32; 3]; 2])> {
    let mut own = Vec::new();
    for map in material.maps.iter().flatten() {
        if map.mapping == Mapping::Uv {
            let key = (map.uv_set, map.matrix);
            if !own.contains(&key) {
                own.push(key);
            }
        }
    }
    own
}

/// A vertex in the game's terms.
#[derive(Clone, Copy, Default)]
struct Vertex {
    position: [f32; 3],
    normal: [f32; 3],
    tangent: [f32; 3],
    color: [f32; 4],
    uv: [[f32; 2]; 3],
    /// Bones by the model's numbers, and their shares, strongest first; `count` of them.
    bones: [usize; 4],
    shares: [f32; 4],
    count: usize,
}

/// Tangents from the UVs, for a layout that wants them.
fn worked_out_tangents(vertices: &mut [Vertex], indices: &[u32], set: usize) {
    let mut sums = vec![[0.0f32; 3]; vertices.len()];
    for t in indices.chunks_exact(3) {
        let (a, b, c) = (t[0] as usize, t[1] as usize, t[2] as usize);
        let (pa, pb, pc) = (
            vertices[a].position,
            vertices[b].position,
            vertices[c].position,
        );
        let (ua, ub, uc) = (
            vertices[a].uv[set],
            vertices[b].uv[set],
            vertices[c].uv[set],
        );
        let (e1, e2) = (
            [pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]],
            [pc[0] - pa[0], pc[1] - pa[1], pc[2] - pa[2]],
        );
        let (du1, dv1, du2, dv2) = (ub[0] - ua[0], ub[1] - ua[1], uc[0] - ua[0], uc[1] - ua[1]);
        let det = du1 * dv2 - du2 * dv1;
        if det.abs() < 1e-12 {
            continue;
        }
        let r = 1.0 / det;
        let tangent = [
            (e1[0] * dv2 - e2[0] * dv1) * r,
            (e1[1] * dv2 - e2[1] * dv1) * r,
            (e1[2] * dv2 - e2[2] * dv1) * r,
        ];
        for v in [a, b, c] {
            for i in 0..3 {
                sums[v][i] += tangent[i];
            }
        }
    }
    for (v, s) in vertices.iter_mut().zip(sums) {
        let length = (s[0] * s[0] + s[1] * s[1] + s[2] * s[2]).sqrt();
        v.tangent = if length > 1e-9 {
            s.map(|c| c / length)
        } else {
            [1.0, 0.0, 0.0]
        };
    }
}

/// The new vertices of a mesh, or why not.
#[allow(clippy::too_many_arguments)]
fn take_vertices(
    mesh: &GltfMesh,
    file: &GltfFile,
    model: &Model,
    material: &scene::Material,
    shape: &Shape,
    bone_names: &HashMap<String, usize>,
    back: Back,
    flip_v: bool,
    notes: &mut Vec<String>,
) -> Result<Vec<Vertex>, String> {
    let mut out = vec![Vertex::default(); mesh.positions.len()];
    let has = |name: u32| shape.attrs.iter().any(|a| a.name == name);
    for (v, p) in out.iter_mut().zip(&mesh.positions) {
        v.position = back.point(*p);
        v.color = [1.0; 4];
        v.normal = [0.0, 0.0, 1.0];
    }
    for (v, n) in out.iter_mut().zip(&mesh.normals) {
        v.normal = back.direction(*n);
    }
    if has(NAME_NORMAL) && mesh.normals.is_empty() {
        notes.push("the file has no normals: they all point along Z".to_string());
    }
    if !has(NAME_NORMAL) && !mesh.normals.is_empty() {
        notes.push("this mesh has no normals in the game: those of the file stay out".to_string());
    }
    for (v, c) in out.iter_mut().zip(&mesh.colors) {
        v.color = *c;
    }
    if has(NAME_COLOR) && mesh.colors.is_empty() {
        notes.push("the file has no vertex colours: they are all white".to_string());
    }
    if !has(NAME_COLOR) && !mesh.colors.is_empty() {
        notes.push(
            "this mesh has no vertex colours in the game: those of the file stay out".to_string(),
        );
    }
    // the export's channels: each a UV set through a transform, to be undone
    for (channel, (set, matrix)) in channels_of(material).into_iter().enumerate() {
        if !has(NAME_UV + set as u32) {
            continue;
        }
        let Some(uv) = mesh.uvs.get(channel).filter(|u| !u.is_empty()) else {
            notes.push(format!("the file has no UV set {channel}: it is all zero"));
            continue;
        };
        let inverse = inverted_map(&matrix)
            .ok_or_else(|| format!("the transform of UV set {set} cannot be undone"))?;
        for (v, u) in out.iter_mut().zip(uv) {
            // glTF runs V downwards, and "flip V" turned it once more
            let flipped = if flip_v { u[1] } else { 1.0 - u[1] };
            v.uv[set] = [
                inverse[0][0] * u[0] + inverse[0][1] * flipped + inverse[0][2],
                inverse[1][0] * u[0] + inverse[1][1] * flipped + inverse[1][2],
            ];
        }
    }
    let mapped: Vec<usize> = channels_of(material).iter().map(|(set, _)| *set).collect();
    for set in 0..3usize {
        if has(NAME_UV + set as u32) && !mapped.contains(&set) {
            notes.push(format!(
                "no map uses UV set {set}, so nothing brings it back: it is zero"
            ));
        }
    }
    if has(NAME_TANGENT) {
        notes.push("tangents are worked out anew from UV set 0".to_string());
    }
    // bones: the strongest the layout holds, in the steps it has
    let skinned = shape.subs.iter().any(|s| !s.palette.is_empty()) && !model.bones.is_empty();
    if !skinned {
        return Ok(out);
    }
    if mesh.joints.is_empty() {
        return Err("it has no weights: bind it to the skeleton".to_string());
    }
    if mesh.joints.len() != mesh.positions.len() || mesh.weights.len() != mesh.positions.len() {
        return Err("only part of it has weights: bind all of it to the skeleton".to_string());
    }
    let smooth = shape.subs.iter().any(|s| s.smooth);
    let elements = |name: u32| {
        shape
            .attrs
            .iter()
            .find(|a| a.name == name)
            .map_or(1, |a| a.elements)
    };
    let room = if smooth && shape.attrs.iter().any(|a| a.name == NAME_WEIGHT) {
        elements(NAME_BONE).min(elements(NAME_WEIGHT))
    } else {
        1
    };
    let (mut more, mut lost) = (0, 0);
    for (i, v) in out.iter_mut().enumerate() {
        let mut found: Vec<(usize, f32)> = Vec::new();
        for e in 0..4 {
            if mesh.weights[i][e] <= 0.0 {
                continue;
            }
            let Some(j) = mesh.joints[i][e] else { continue };
            let name = &file.bones[j].0;
            let bone = *bone_names
                .get(name.as_str())
                .or_else(|| bone_names.get(without_editor_suffix(name)))
                .ok_or_else(|| format!("it uses the bone {name}, which the model does not have"))?;
            match found.iter_mut().find(|(b, _)| *b == bone) {
                Some((_, share)) => *share += mesh.weights[i][e],
                None => found.push((bone, mesh.weights[i][e])),
            }
        }
        if found.is_empty() {
            return Err(format!("vertex {i} has no bone"));
        }
        found.sort_by(|a, b| b.1.total_cmp(&a.1));
        if found.len() > room {
            more += 1;
            lost = lost.max(found.len());
            found.truncate(room);
        }
        let total: f32 = found.iter().map(|(_, s)| s).sum();
        v.count = found.len();
        for (e, (b, s)) in found.iter().enumerate() {
            v.bones[e] = *b;
            v.shares[e] = s / total;
        }
    }
    if more > 0 {
        notes.push(format!(
            "{more} vertices had up to {lost} bones and keep the {room} strongest"
        ));
    }
    Ok(out)
}

/// Which sub-mesh can hold a triangle.
fn sub_for(subs: &[Sub], vertices: &[Vertex], t: &[u32]) -> Option<usize> {
    subs.iter().position(|s| {
        // a part without faces could not draw it, and a rigid one holds one bone a vertex
        !s.descriptors.is_empty()
            && t.iter().all(|&i| {
                let v = &vertices[i as usize];
                (s.smooth || v.count <= 1)
                    && v.bones[..v.count].iter().all(|b| s.palette.contains(b))
            })
    })
}

/// A written shape's numbers, to put into the file.
struct Encoded {
    vertices: Vec<u8>,
    count: usize,
    /// Per sub-mesh: the triangles, by new vertex.
    triangles: Vec<Vec<u32>>,
    scales: Vec<(usize, f32)>,
}

/// The scale an attribute needs, its own if the values fit.
fn fitting_scale(attr: &Attr, values: impl Iterator<Item = f32>) -> Result<f32, String> {
    let Some((lo, hi)) = attr.range() else {
        return Ok(attr.scale);
    };
    let (mut least, mut most) = (0.0f32, 0.0f32);
    for v in values {
        least = least.min(v);
        most = most.max(v);
    }
    let scale = attr.scale;
    if scale != 0.0 && least / scale >= lo - 0.5 && most / scale <= hi + 0.5 {
        return Ok(scale);
    }
    if lo == 0.0 && least < 0.0 {
        return Err("its values go below zero, which this format cannot hold".to_string());
    }
    let needed = (most / hi).max(if lo < 0.0 { least / lo } else { 0.0 });
    if needed <= 0.0 || !needed.is_finite() {
        return Err("its values do not fit".to_string());
    }
    // a little room, so that rounding stays inside
    Ok(needed * 1.0001)
}

fn put_number(out: &mut [u8], attr: &Attr, scale: f32, e: usize, value: f32) {
    let at = attr.offset + attr.size() * e;
    match attr.range() {
        // the reader multiplies every kind by its scale, floats too
        None => {
            let stored = if scale != 0.0 { value / scale } else { value };
            out[at..at + 4].copy_from_slice(&stored.to_le_bytes());
        }
        Some((lo, hi)) => {
            let stored = if scale != 0.0 { value / scale } else { 0.0 };
            let stored = stored.round().clamp(lo, hi);
            if attr.format == FORMAT_SHORT {
                out[at..at + 2].copy_from_slice(&(stored as i16).to_le_bytes());
            } else if attr.format == FORMAT_BYTE {
                out[at] = (stored as i8) as u8;
            } else {
                out[at] = stored as u8;
            }
        }
    }
}

/// Weights in the steps of an attribute, summing to one exactly.
fn weights_in_steps(v: &Vertex, step: f32) -> [f32; 4] {
    let total_steps = (1.0 / step).round();
    let mut stored: [f32; 4] = [0.0; 4];
    let mut used = 0.0;
    for (slot, share) in stored.iter_mut().zip(&v.shares).take(v.count) {
        *slot = (share / step).round();
        used += *slot;
    }
    stored[0] += total_steps - used;
    stored.map(|s| s * step)
}

/// Encodes a mesh in its shape's layout.
fn encode(
    mesh: &GltfMesh,
    vertices: &mut [Vertex],
    shape: &Shape,
    model: &Model,
    offset: [f32; 3],
) -> Result<Encoded, String> {
    let wants_tangent = shape.attrs.iter().any(|a| a.name == NAME_TANGENT);
    if wants_tangent {
        worked_out_tangents(vertices, &mesh.indices, 0);
    }
    // triangles to sub-meshes, and vertices anew per sub-mesh
    let mut triangles = vec![Vec::new(); shape.subs.len()];
    let mut seen: HashMap<(u32, usize), u32> = HashMap::new();
    let mut order: Vec<(u32, usize)> = Vec::new();
    for t in mesh.indices.chunks_exact(3) {
        let Some(sub) = sub_for(&shape.subs, vertices, t) else {
            let mut wanted: Vec<&str> = t
                .iter()
                .flat_map(|&i| {
                    let v = &vertices[i as usize];
                    v.bones[..v.count].to_vec()
                })
                .map(|b| model.bones[b].name.as_str())
                .collect();
            wanted.sort_unstable();
            wanted.dedup();
            return Err(format!(
                "a triangle uses the bones {}, which no part of this mesh has together: it would \
                 need a longer bone list, which is not done",
                wanted.join(", ")
            ));
        };
        for &i in t {
            let new = *seen.entry((i, sub)).or_insert_with(|| {
                order.push((i, sub));
                order.len() as u32 - 1
            });
            triangles[sub].push(new);
        }
    }
    if order.len() > 65536 {
        return Err("more than 65,536 vertices do not fit a mesh's indices".to_string());
    }
    // what a rigid shape keeps in its bone's space
    let in_shape: Vec<([f32; 3], [f32; 3], [f32; 3])> = order
        .iter()
        .map(|&(i, sub)| {
            let v = &vertices[i as usize];
            let s = &shape.subs[sub];
            let (mut p, mut n, mut t) = (v.position, v.normal, v.tangent);
            if !s.smooth && !s.palette.is_empty() && !model.bones.is_empty() {
                let bone = if shape.attrs.iter().any(|a| a.name == NAME_BONE) {
                    v.bones[0]
                } else {
                    // one bone stands for all of them: a vertex on another cannot be said
                    let only = *s
                        .palette
                        .get(shape.fixed_bone.unwrap_or(0))
                        .ok_or_else(|| "its bone list is broken".to_string())?;
                    if v.count > 0 && v.bones[0] != only {
                        return Err(format!(
                            "a vertex is on the bone {}, but all of this mesh hang on {}",
                            model.bones[v.bones[0]].name, model.bones[only].name
                        ));
                    }
                    only
                };
                let world = &model.bones[bone].world;
                if determinant(world).abs() < 1e-12 {
                    return Err(format!(
                        "the bone {} is scaled to nothing, so its vertices cannot be placed",
                        model.bones[bone].name
                    ));
                }
                let back = invert(world);
                p = transform(&back, p);
                // of unit length whatever the bone's scale: the format's scale is made for that
                n = normalized(rotate(&back, n));
                t = normalized(rotate(&back, t));
            }
            Ok(([p[0] - offset[0], p[1] - offset[1], p[2] - offset[2]], n, t))
        })
        .collect::<Result<_, String>>()?;
    // scales first: all vertices must fit one
    let mut scales = Vec::new();
    let mut scale_of: HashMap<usize, f32> = HashMap::new();
    for attr in &shape.attrs {
        let scale = match attr.name {
            NAME_POSITION => fitting_scale(attr, in_shape.iter().flat_map(|v| v.0))?,
            NAME_NORMAL => fitting_scale(attr, in_shape.iter().flat_map(|v| v.1))?,
            NAME_TANGENT => fitting_scale(attr, in_shape.iter().flat_map(|v| v.2))?,
            n if (NAME_UV..NAME_UV + 3).contains(&n) => {
                let set = (n - NAME_UV) as usize;
                let values = order
                    .iter()
                    .flat_map(|&(i, _)| vertices[i as usize].uv[set]);
                fitting_scale(attr, values).map_err(|e| format!("UV set {set}: {e}"))?
            }
            _ => attr.scale,
        };
        if scale != attr.scale {
            scales.push((attr.at, scale));
        }
        scale_of.insert(attr.at, scale);
    }
    let mut bytes = vec![0u8; order.len() * shape.stride];
    for (at, &(i, sub)) in order.iter().enumerate() {
        let out = &mut bytes[at * shape.stride..(at + 1) * shape.stride];
        let v = &vertices[i as usize];
        let (p, n, t) = in_shape[at];
        for attr in &shape.attrs {
            let scale = scale_of[&attr.at];
            match attr.name {
                NAME_POSITION | NAME_NORMAL | NAME_TANGENT => {
                    let values = match attr.name {
                        NAME_POSITION => p,
                        NAME_NORMAL => n,
                        _ => t,
                    };
                    for (e, value) in values.iter().enumerate().take(attr.elements) {
                        put_number(out, attr, scale, e, *value);
                    }
                }
                NAME_COLOR => {
                    for (e, value) in v.color.iter().enumerate().take(attr.elements) {
                        put_number(out, attr, scale, e, *value);
                    }
                }
                n if (NAME_UV..NAME_UV + 3).contains(&n) => {
                    let uv = v.uv[(n - NAME_UV) as usize];
                    for (e, value) in uv.iter().enumerate().take(attr.elements) {
                        put_number(out, attr, scale, e, *value);
                    }
                }
                NAME_BONE => {
                    let palette = &shape.subs[sub].palette;
                    for e in 0..attr.elements.min(v.count) {
                        let place = palette
                            .iter()
                            .position(|b| *b == v.bones[e])
                            .unwrap_or_default();
                        put_number(out, attr, 1.0, e, place as f32);
                    }
                }
                NAME_WEIGHT => {
                    let step = if attr.scale > 0.0 { attr.scale } else { 0.01 };
                    let shares = weights_in_steps(v, step);
                    for (e, value) in shares.iter().enumerate().take(attr.elements) {
                        put_number(out, attr, step, e, *value);
                    }
                }
                _ => {}
            }
        }
    }
    // vertices alike are one: a sub-mesh's copy of a shared one is often the same bytes, and less
    // to write means more that fits in place
    let mut kept: HashMap<&[u8], u32> = HashMap::new();
    let mut remap = vec![0u32; order.len()];
    let mut packed = Vec::with_capacity(bytes.len());
    for (i, vertex) in bytes.chunks_exact(shape.stride).enumerate() {
        remap[i] = *kept.entry(vertex).or_insert_with(|| {
            packed.extend_from_slice(vertex);
            (packed.len() / shape.stride) as u32 - 1
        });
    }
    for list in &mut triangles {
        for v in list.iter_mut() {
            *v = remap[*v as usize];
        }
    }
    Ok(Encoded {
        count: packed.len() / shape.stride,
        vertices: packed,
        triangles,
        scales,
    })
}

/// Grows the file at its end, keeping track of its block.
struct Tail {
    image: usize,
}

impl Tail {
    fn new(r: &Reader) -> Result<Tail, ModelError> {
        let data = cgfx::data_block(r)?;
        let size = r.u32(data + 4).ok_or_else(broken)? as usize;
        let image = data + size;
        if r.slice(image, 4) != Some(b"IMAG".as_slice()) {
            return Err(ModelError::Export(
                "the file has no image block to grow".to_string(),
            ));
        }
        // it must be last: growing it would take in what follows
        let end = image + r.u32(image + 4).ok_or_else(broken)? as usize;
        if r.slice(end, r.len().checked_sub(end).ok_or_else(broken)?)
            .is_none_or(|rest| rest.iter().any(|b| *b != 0))
        {
            return Err(ModelError::Export(
                "something follows the image block, so it cannot grow".to_string(),
            ));
        }
        Ok(Tail { image })
    }

    /// Adds data at the end; where it went.
    fn append(&self, p: &mut Patch, data: &[u8]) -> Result<usize, ModelError> {
        while p.bytes.len() % ALIGN != 0 {
            p.bytes.push(0);
        }
        let at = p.bytes.len();
        p.bytes.extend_from_slice(data);
        let total = u32::try_from(p.bytes.len())
            .map_err(|_| ModelError::Export("the file would be too large".to_string()))?;
        p.u32(0xC, total)?;
        p.u32(self.image + 4, total - self.image as u32)?;
        Ok(at)
    }
}

fn link(p: &mut Patch, field: usize, target: usize) -> Result<(), ModelError> {
    p.u32(field, (target as i64 - field as i64) as u32)
}

/// A buffer in use, and the field that links to it.
#[derive(Clone, Copy)]
struct Buffer {
    field: usize,
    start: usize,
    end: usize,
}

/// Every vertex and index buffer of every model of the file.
fn all_buffers(r: &Reader) -> Option<Vec<Buffer>> {
    let data = cgfx::data_block(r).ok()?;
    let mut out = Vec::new();
    let mut add = |field: usize, list: usize| -> Option<()> {
        let (len, start) = r.list(list, 1)?;
        out.push(Buffer {
            field,
            start,
            end: start.checked_add(len)?,
        });
        Some(())
    };
    for (_, model) in r.dict(data + 8)? {
        // particle sets have no shapes to speak of
        let Some(shapes) = r.pointers(model + 0xC4) else {
            continue;
        };
        for shape in shapes {
            for s in r.pointers(shape + 0x38)? {
                if r.u32(s)? == INTERLEAVED {
                    add(s + 0x18, s + 0x14)?;
                }
            }
            for sub in r.pointers(shape + 0x2C)? {
                for face in r.pointers(sub + 0xC)? {
                    for d in r.pointers(face)? {
                        add(d + 0xC, d + 8)?;
                    }
                }
            }
        }
    }
    Some(out)
}

/// Whether something other than `field` reads any of these bytes.
fn shared(buffers: &[Buffer], field: usize, start: usize, end: usize) -> bool {
    buffers
        .iter()
        .any(|b| b.field != field && b.start < end && start < b.end)
}

fn no_room() -> ModelError {
    ModelError::Export("it is larger, and the file has no image block to grow".to_string())
}

/// Writes a mesh's new data in place or at the end.
fn write_shape(
    r: &Reader,
    p: &mut Patch,
    tail: Option<&Tail>,
    buffers: &[Buffer],
    shape: &Shape,
    e: &Encoded,
    positions: &[[f32; 3]],
) -> Result<(Level, usize), ModelError> {
    let (mut appended, mut freed) = (0, 0);
    // vertices
    let (old, start) = r.list(shape.stream + 0x14, 1).ok_or_else(broken)?;
    if e.vertices.len() <= old && !shared(buffers, shape.stream + 0x18, start, start + old) {
        p.bytes
            .get_mut(start..start + e.vertices.len())
            .ok_or_else(broken)?
            .copy_from_slice(&e.vertices);
    } else {
        let at = tail.ok_or_else(no_room)?.append(p, &e.vertices)?;
        link(p, shape.stream + 0x18, at)?;
        appended += e.vertices.len();
        freed += old;
    }
    p.u32(shape.stream + 0x14, e.vertices.len() as u32)?;
    // indices: all a sub-mesh's triangles in its first descriptor
    let wide = e.count > 256;
    for (sub, triangles) in shape.subs.iter().zip(&e.triangles) {
        for (i, &d) in sub.descriptors.iter().enumerate() {
            if i > 0 || triangles.is_empty() {
                p.u32(d + 8, 0)?;
                continue;
            }
            let format = if wide {
                INDEX_USHORT
            } else {
                r.u32(d).ok_or_else(broken)?
            };
            let data: Vec<u8> = if format == INDEX_USHORT {
                triangles
                    .iter()
                    .flat_map(|v| (*v as u16).to_le_bytes())
                    .collect()
            } else if format == INDEX_UBYTE {
                triangles.iter().map(|v| *v as u8).collect()
            } else {
                return Err(broken());
            };
            let (old, start) = r.list(d + 8, 1).ok_or_else(broken)?;
            if data.len() <= old
                && (format == INDEX_UBYTE || start % 2 == 0)
                && !shared(buffers, d + 0xC, start, start + old)
            {
                p.bytes
                    .get_mut(start..start + data.len())
                    .ok_or_else(broken)?
                    .copy_from_slice(&data);
            } else {
                let at = tail.ok_or_else(no_room)?.append(p, &data)?;
                link(p, d + 0xC, at)?;
                appended += data.len();
                freed += old;
            }
            p.u32(d, format)?;
            // what is written is a list, whatever it was
            p.u8(d + 4, 0)?;
            p.u32(d + 8, data.len() as u32)?;
        }
    }
    for (attr, scale) in &e.scales {
        p.f32(attr + 0x2C, *scale)?;
    }
    // the box the game culls by, in the model's space
    if let Some(boxed) = r.pointer(shape.at + 0x1C)
        && let Some(first) = positions.first()
    {
        let (mut lo, mut hi) = (*first, *first);
        for q in positions {
            for i in 0..3 {
                lo[i] = lo[i].min(q[i]);
                hi[i] = hi[i].max(q[i]);
            }
        }
        let centre = [
            (lo[0] + hi[0]) / 2.0,
            (lo[1] + hi[1]) / 2.0,
            (lo[2] + hi[2]) / 2.0,
        ];
        p.floats(boxed + 4, &centre)?;
        p.floats(boxed + 0x10, &[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0])?;
        p.floats(boxed + 0x34, &[hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]])?;
    }
    Ok((
        if appended == 0 {
            Level::InPlace
        } else {
            Level::Appended(appended)
        },
        freed,
    ))
}

/// Brings the file's meshes into the model `name` of a CGFX file. Meshes that cannot go in are in
/// the report and leave the file as it was; the others are done.
pub fn import(
    bytes: &[u8],
    name: &str,
    file: &GltfFile,
    options: &ImportOptions,
) -> Result<Imported, ModelError> {
    let model = cgfx::models(bytes)?
        .into_iter()
        .find(|m| m.name == name)
        .ok_or_else(|| ModelError::Export(format!("the file holds no model {name}")))?;
    let r = Reader::new(bytes);
    let at = model_at(&r, name)?;
    let back = Back {
        up_z: options.up_z.or(file.up_z).unwrap_or(false),
        scale: options.scale.or(file.scale).unwrap_or(1.0),
    };
    if !back.scale.is_finite() || back.scale <= 0.0 {
        return Err(ModelError::Export(
            "the scale must be above zero".to_string(),
        ));
    }
    let flip_v = options.flip_v.or(file.flip_v).unwrap_or(false);
    let shapes = r.pointers(at + 0xC4).ok_or_else(broken)?;
    let meshes = r.pointers(at + 0xB4).ok_or_else(broken)?;
    // as they are: two meshes of one name must be seen as two, and not told apart by a guess
    let mesh_names: Vec<String> = model.meshes.iter().map(|m| safe_name(&m.name)).collect();
    let bone_names: HashMap<String, usize> =
        exported_names(model.bones.iter().map(|b| b.name.as_str()))
            .into_iter()
            .enumerate()
            .map(|(i, n)| (n, i))
            .collect();
    // how many meshes use each shape: a shared one cannot change for one alone
    let mut users: HashMap<i32, usize> = HashMap::new();
    for &m in &meshes {
        *users
            .entry(r.i32(m + 0x18).ok_or_else(broken)?)
            .or_default() += 1;
    }
    let mut report = ImportReport::default();
    report.notes.push(
        "Materials and textures in the file are ignored: textures go through CitrusTool-Texture."
            .to_string(),
    );
    let mut p = Patch {
        bytes: bytes.to_vec(),
    };
    let tail = Tail::new(&r).ok();
    let buffers = all_buffers(&r).ok_or_else(broken)?;
    let mut unused = 0;
    let wanted = wanted_meshes(file, &mesh_names, &model, &mut report);
    check_skeleton(&model, file, back, &bone_names, &mut report);
    let mut done = vec![false; model.meshes.len()];
    let mut touched = Vec::new();
    let mut expected: Vec<(usize, usize, [f32; 3], [f32; 3])> = Vec::new();
    for (place, mesh) in &wanted {
        let place = *place;
        done[place] = true;
        let old = &model.meshes[place];
        let shape_number = r.i32(meshes[place] + 0x18).ok_or_else(broken)?;
        let triangles = (old.indices.len() / 3, mesh.indices.len() / 3);
        let vertices = (old.positions.len(), mesh.positions.len());
        if mesh.indices.is_empty() {
            p.u8(meshes[place] + 0x24, 0)?;
            touched.push(place);
            report.done.push(MeshReport {
                name: mesh.name.clone(),
                vertices,
                triangles,
                level: Level::Hidden,
                notes: Vec::new(),
            });
            continue;
        }
        if users.get(&shape_number).copied().unwrap_or(0) > 1 {
            report.refused.push((
                mesh.name.clone(),
                "another mesh shares its data in the file".to_string(),
            ));
            continue;
        }
        let shape_at = usize::try_from(shape_number)
            .ok()
            .and_then(|s| shapes.get(s))
            .copied()
            .ok_or_else(broken)?;
        let Some(shape) = read_shape(&r, shape_at) else {
            report.refused.push((
                mesh.name.clone(),
                "its data is laid out in a way not written here".to_string(),
            ));
            continue;
        };
        if let Some(kind) = unknown_attribute(&shape.attrs) {
            report.refused.push((
                mesh.name.clone(),
                format!("it holds an attribute of a kind not written here ({kind})"),
            ));
            continue;
        }
        let offset = r.vec3(shape_at + 0x20).ok_or_else(broken)?;
        let mut notes = Vec::new();
        let material = &model.materials[old.material];
        let taken = take_vertices(
            mesh,
            file,
            &model,
            material,
            &shape,
            &bone_names,
            back,
            flip_v,
            &mut notes,
        );
        let encoded = taken.and_then(|mut vertices| {
            let e = encode(mesh, &mut vertices, &shape, &model, offset)?;
            let positions: Vec<[f32; 3]> = vertices.iter().map(|v| v.position).collect();
            Ok((e, positions))
        });
        let (encoded, positions) = match encoded {
            Ok(e) => e,
            Err(why) => {
                report.refused.push((mesh.name.clone(), why));
                continue;
            }
        };
        // a mesh that cannot be written leaves the file as it was
        let snapshot = p.bytes.clone();
        let level = match write_shape(
            &r,
            &mut p,
            tail.as_ref(),
            &buffers,
            &shape,
            &encoded,
            &positions,
        ) {
            Ok((level, freed)) => {
                unused += freed;
                level
            }
            Err(e) => {
                p.bytes = snapshot;
                report.refused.push((mesh.name.clone(), e.to_string()));
                continue;
            }
        };
        for (attr, scale) in &encoded.scales {
            let word = shape
                .attrs
                .iter()
                .find(|a| a.at == *attr)
                .map_or(0, |a| a.name);
            notes.push(format!(
                "attribute {word} needs a new scale, {scale}: if it looks wrong in the game, the \
                 game does not read it from the file"
            ));
        }
        touched.push(place);
        let (mut lo, mut hi) = (positions[0], positions[0]);
        for q in &positions {
            for i in 0..3 {
                lo[i] = lo[i].min(q[i]);
                hi[i] = hi[i].max(q[i]);
            }
        }
        expected.push((place, mesh.indices.len(), lo, hi));
        report.done.push(MeshReport {
            name: mesh.name.clone(),
            vertices,
            triangles,
            level,
            notes,
        });
    }
    report.untouched = model
        .meshes
        .iter()
        .zip(&done)
        .filter(|(_, d)| !**d)
        .map(|(m, _)| m.name.clone())
        .collect();
    if unused > 0 {
        report.notes.push(format!(
            "{unused} bytes of the old buffers stay unused in the file; Restore original, then an \
             import, leaves them out"
        ));
    }
    let out = checked(bytes, p.bytes)?;
    // what was not asked for is as it was, and what was asked for is where it was meant to go
    same_except(bytes, &out, name, &touched)
        .map_err(|why| ModelError::Export(format!("the import would damage the file: {why}")))?;
    let back = cgfx::models(&out)?
        .into_iter()
        .find(|m| m.name == name)
        .ok_or_else(broken)?;
    for (place, indices, lo, hi) in expected {
        let mesh = back.meshes.get(place).ok_or_else(broken)?;
        let (Some(first), true) = (mesh.positions.first(), mesh.indices.len() == indices) else {
            return Err(ModelError::Export(format!(
                "the mesh {} would not read back",
                mesh.name
            )));
        };
        let (mut l, mut h) = (*first, *first);
        for q in &mesh.positions {
            for i in 0..3 {
                l[i] = l[i].min(q[i]);
                h[i] = h[i].max(q[i]);
            }
        }
        // a coarse format rounds, a little: a hundredth of the mesh's size and a little more
        let size = (0..3).map(|i| hi[i] - lo[i]).fold(0.0, f32::max);
        let room = size * 0.01 + 1e-3;
        if (0..3).any(|i| (l[i] - lo[i]).abs() > room || (h[i] - hi[i]).abs() > room) {
            return Err(ModelError::Export(format!(
                "the mesh {} would not read back where it was meant to go",
                mesh.name
            )));
        }
    }
    Ok(Imported { bytes: out, report })
}

/// Why a mesh is refused whose name several have.
const SEVERAL: &str = "several meshes of the model have this name, and the file does not say which \
                       one it is: in Blender, export with Include > Custom Properties on";

/// `name` without the number an export adds to a name used before.
fn unnumbered(name: &str) -> Option<&str> {
    name.rsplit_once('_')
        .filter(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .map(|(base, _)| base)
}

/// Which mesh each name in `file` means by the numbers the export gives meshes of one name, for a
/// file that no longer says it itself: `None` for a name that may mean two. Certain only where
/// every mesh of that name came back: with one missing, an export of fewer meshes could have
/// numbered them otherwise.
fn numbered_meshes(
    file: &GltfFile,
    mesh_names: &[String],
    model: &Model,
) -> HashMap<String, Option<usize>> {
    let export = |hidden: bool| -> Vec<(usize, String)> {
        let written = |i: &usize| {
            let mesh = &model.meshes[*i];
            !mesh.indices.is_empty() && (hidden || mesh.visible)
        };
        let chosen: Vec<usize> = (0..mesh_names.len()).filter(written).collect();
        let names = unique(chosen.iter().map(|&i| mesh_names[i].clone()));
        chosen.into_iter().zip(names).collect()
    };
    let (all, shown) = (export(true), export(false));
    let given: HashMap<&str, usize> = all.iter().map(|(i, n)| (n.as_str(), *i)).collect();
    let plain = |name: &str| match given.contains_key(name) {
        true => name.to_string(),
        false => without_editor_suffix(name).to_string(),
    };
    let there: HashSet<String> = file.meshes.iter().map(|m| plain(&m.name)).collect();
    // both exports name it alike, and it came back with all others of its name
    let certain = |i: usize| {
        let same_name = all.iter().filter(|(k, _)| mesh_names[*k] == mesh_names[i]);
        let mut same_name = same_name.map(|one| there.contains(&one.1) && shown.contains(one));
        same_name.all(|ok| ok)
    };
    let mut places = HashMap::new();
    for mesh in &file.meshes {
        let name = plain(&mesh.name);
        let Some(&i) = given.get(name.as_str()) else {
            continue;
        };
        if certain(i) {
            places.insert(mesh.name.clone(), Some(i));
        } else if find_name(mesh_names, &mesh.name) != [i] {
            places.insert(mesh.name.clone(), None);
        }
    }
    places
}

/// The file's meshes by the model's mesh they go to (the names as the export spelled them):
/// nodes of one mesh, as an editor can split it by material, come together under their target.
/// A mesh without a single target is refused in the report.
pub(crate) fn wanted_meshes(
    file: &GltfFile,
    mesh_names: &[String],
    model: &Model,
    report: &mut ImportReport,
) -> Vec<(usize, GltfMesh)> {
    let mut wanted: Vec<(usize, GltfMesh)> = Vec::new();
    let by_number = numbered_meshes(file, mesh_names, model);
    for mesh in &file.meshes {
        // what the export wrote, if the name still goes with it: an export numbers names alike
        let source = mesh.source.filter(|i| {
            let plain = without_editor_suffix(&mesh.name);
            let numbered = unnumbered(plain).unwrap_or(plain);
            mesh_names
                .get(*i)
                .is_some_and(|n| n == plain || n == numbered)
        });
        let place = match source.map(Some).or(by_number.get(&mesh.name).copied()) {
            Some(place) => place.ok_or(SEVERAL),
            None => match find_name(mesh_names, &mesh.name)[..] {
                [place] => Ok(place),
                [] => Err("the model has no mesh of this name"),
                _ => Err(SEVERAL),
            },
        };
        let place = match place {
            Ok(place) => place,
            Err(why) => {
                report.refused.push((mesh.name.clone(), why.to_string()));
                continue;
            }
        };
        match wanted.iter_mut().find(|(p, _)| *p == place) {
            Some((_, known)) => join(known, mesh),
            None => wanted.push((place, mesh.clone())),
        }
    }
    wanted
}

pub(crate) fn join(known: &mut GltfMesh, more: &GltfMesh) {
    let start = known.positions.len();
    let count = more.positions.len();
    /// Only what covers all of `more` and carries on from all before: anything else would land on
    /// other vertices. A list left short stays short, and its first vertices keep their values.
    fn carry<T: Clone>(list: &mut Vec<T>, more: &[T], start: usize, count: usize) {
        if list.len() == start && more.len() == count {
            list.extend_from_slice(more);
        }
    }
    carry(&mut known.normals, &more.normals, start, count);
    carry(&mut known.colors, &more.colors, start, count);
    if known.uvs.len() < more.uvs.len() && start == 0 {
        known.uvs.resize(more.uvs.len(), Vec::new());
    }
    for (a, b) in known.uvs.iter_mut().zip(&more.uvs) {
        carry(a, b, start, count);
    }
    carry(&mut known.joints, &more.joints, start, count);
    carry(&mut known.weights, &more.weights, start, count);
    known.positions.extend_from_slice(&more.positions);
    known
        .indices
        .extend(more.indices.iter().map(|i| i + start as u32));
}

/// Says so if the file's skeleton stands elsewhere than the game's: the game uses its own.
pub(crate) fn check_skeleton(
    model: &Model,
    file: &GltfFile,
    back: Back,
    bone_names: &HashMap<String, usize>,
    report: &mut ImportReport,
) {
    let (lo, hi) = model.bounds().unwrap_or(([0.0; 3], [1.0; 3]));
    let size = (0..3).map(|i| hi[i] - lo[i]).fold(0.0, f32::max).max(1e-3);
    let mut moved = Vec::new();
    for (name, place) in &file.bones {
        let Some(&bone) = bone_names
            .get(name.as_str())
            .or_else(|| bone_names.get(without_editor_suffix(name)))
        else {
            continue;
        };
        let world = &model.bones[bone].world;
        let there = [world[0][3], world[1][3], world[2][3]];
        let here = back.point(*place);
        let far = (0..3)
            .map(|i| (there[i] - here[i]).abs())
            .fold(0.0, f32::max);
        if far > size * 0.01 {
            moved.push(name.as_str());
        }
    }
    if !moved.is_empty() {
        report.notes.push(format!(
            "{} bones stand elsewhere in the file than in the game, such as {}: the game keeps its \
             own, so a mesh fitted to the moved ones will not line up",
            moved.len(),
            moved[0]
        ));
    }
    let (fl, fh) = file.meshes.iter().flat_map(|m| &m.positions).fold(
        ([f32::MAX; 3], [f32::MIN; 3]),
        |(mut l, mut h), p| {
            let p = back.point(*p);
            for i in 0..3 {
                l[i] = l[i].min(p[i]);
                h[i] = h[i].max(p[i]);
            }
            (l, h)
        },
    );
    let theirs = (0..3).map(|i| fh[i] - fl[i]).fold(0.0, f32::max);
    if theirs > 0.0 && (theirs > size * 10.0 || theirs * 10.0 < size) {
        report.notes.push(format!(
            "The file's meshes are {:.1} times the size of the model's: check the scale",
            theirs / size
        ));
    }
}

#[cfg(test)]
mod tests;
