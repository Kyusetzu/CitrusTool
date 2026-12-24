//! CGFX models. The DATA block opens with 16 dictionaries; the first holds the models. A model
//! (CMDL, type 0x40000012, with a skeleton 0x40000092) lists its meshes, materials and shapes:
//! a mesh joins one shape and one material; a shape holds vertex buffers and sub-meshes; each
//! sub-mesh names the bones its vertices use and holds the triangles. Offsets are from each
//! record's start; pointers are relative to where they are stored. Registers are the PICA200's:
//! materials store them as ready-made command lists.

use std::collections::HashMap;

use crate::ModelError;
use crate::bin::Reader;
use crate::scene::{
    AlphaTest, Billboard, Blend, Bone, Collapsed, Combine, Cull, Factor, LightTable, MapRole,
    Mapping, Material, Mesh, Model, Operand, Source, Stage, TextureMap, Wrap,
};

const WHAT: &str = "CGFX";
const SKELETAL: u32 = 0x4000_0092;
const PLAIN: u32 = 0x4000_0012;
/// A particle set in the models' dictionary: it has no meshes.
const PARTICLES: u32 = 0x4000_0112;
/// Limits no real file comes near; a broken file must not ask for more.
pub(crate) const MAX_BONES: usize = 4096;
/// A bone's flag: it does not inherit its parent's scale (Maya's segment scale compensation).
const SEGMENT_SCALE: u32 = 1 << 5;
/// Where a bone holds its billboard mode: after its three matrices (local, world, inverse).
const BILLBOARD: usize = 0xD4;
pub(crate) const MAX_VERTICES: usize = 1 << 22;
/// Indices of one model. The largest real model has far fewer; lists that point at one big part
/// many times must not unpack to more than this.
pub(crate) const MAX_INDICES: usize = 1 << 24;
/// The most index lists of one shape: small lists may be named many times over. The games' shapes
/// have a few dozen, and a course's `.div` counts them in 16 bits.
const MAX_LISTS: usize = u16::MAX as usize;
/// The most indices, lists and bones read for the meshes of one file, whatever they draw: more
/// than the largest file holds, so only one that names the same ones over and over has them.
const MAX_READ: usize = 1 << 26;

/// What is left of [`MAX_READ`].
struct Budget(usize);

impl Budget {
    fn take(&mut self, n: usize) -> Option<()> {
        self.0 = self.0.checked_sub(n)?;
        Some(())
    }
}

pub(crate) fn bad(why: impl Into<String>) -> ModelError {
    ModelError::format(WHAT, why)
}

/// Where the model dictionary sits, after the header checks.
pub(crate) fn data_block(r: &Reader) -> Result<usize, ModelError> {
    if r.slice(0, 4) != Some(b"CGFX".as_slice()) {
        return Err(bad("no CGFX header"));
    }
    let data = usize::from(r.u16(6).ok_or_else(|| bad("the header ends early"))?);
    if r.slice(data, 4) != Some(b"DATA".as_slice()) {
        // three shadow files in ACNL use an older layout nothing here reads
        return Err(bad("an older CGFX revision without a DATA block"));
    }
    Ok(data)
}

/// The names of the models in a CGFX file (a file of textures has none).
pub fn model_names(bytes: &[u8]) -> Result<Vec<String>, ModelError> {
    let r = Reader::new(bytes);
    let data = data_block(&r)?;
    let dict = r
        .dict(data + 8)
        .ok_or_else(|| bad("the models' dictionary cannot be read"))?;
    Ok(dict
        .into_iter()
        .filter(|(_, at)| holds_meshes(&r, *at))
        .map(|(name, _)| name)
        .collect())
}

/// One light table of a CGFX file.
#[derive(Debug, Clone, PartialEq)]
pub struct Lut {
    /// The entries go from 0 to 1, an input below 0 counts as 0 (the light here is one-sided).
    pub absolute: bool,
    pub values: Vec<f32>,
    /// From each value to the next, for the inputs between them.
    pub steps: Vec<f32>,
}

impl Lut {
    /// The table of these words: a value in the low 12 bits, the size of the step to the next in
    /// the 11 above, and its sign.
    pub fn of_words(absolute: bool, words: &[u32]) -> Lut {
        let step = |w: &u32| {
            let size = (w >> 12 & 0x7FF) as f32 / 2048.0;
            if w >> 23 & 1 == 1 { -size } else { size }
        };
        Lut {
            absolute,
            values: words.iter().map(|w| (w & 0xFFF) as f32 / 4095.0).collect(),
            steps: words.iter().map(step).collect(),
        }
    }

    /// The value for a cosine: 256 entries, from 0 to 1 or with a half for each sign,
    /// and in between by the entry's step.
    pub fn at(&self, cosine: f32) -> f32 {
        // a damaged normal may give no number at all
        let cosine = if cosine.is_nan() { 0.0 } else { cosine };
        let (index, part) = if self.absolute {
            let x = cosine.clamp(0.0, 1.0) * 256.0;
            let index = x.floor().min(255.0);
            (index as usize, x - index)
        } else {
            let x = cosine.clamp(-1.0, 1.0) * 128.0;
            let index = x.floor().min(127.0);
            // two's complement: 0..128 for positive, 128..256 for negative
            ((index as i32).rem_euclid(256) as usize, x - index)
        };
        let value = self.values.get(index).copied().unwrap_or(1.0);
        value + part * self.steps.get(index).copied().unwrap_or(0.0)
    }
}

/// The light tables of a CGFX file, by "sampler/table". A table is stored as a PICA command that
/// loads 256 words, each with its value in the low 12 bits.
pub fn luts(bytes: &[u8]) -> Result<Vec<(String, Lut)>, ModelError> {
    let r = Reader::new(bytes);
    let data = data_block(&r)?;
    let mut out = Vec::new();
    let sets = r
        .dict(data + 8 + 16)
        .ok_or_else(|| bad("the tables' dictionary cannot be read"))?;
    for (set, at) in sets {
        let tables = r
            .dict(at + 0x18)
            .ok_or_else(|| bad(format!("table set {set} cannot be read")))?;
        for (name, t) in tables {
            let table = lut(&r, t).ok_or_else(|| bad(format!("table {name} cannot be read")))?;
            out.push((format!("{set}/{name}"), table));
        }
    }
    Ok(out)
}

fn lut(r: &Reader, t: usize) -> Option<Lut> {
    let absolute = r.u32(t + 8)? != 0;
    let (size, start) = (r.u32(t + 0xC)? as usize, r.pointer(t + 0x10)?);
    r.slice(start, size)?;
    let list = words(r, start, size / 4)?;
    let table: Vec<u32> = registers(&list)
        .into_iter()
        .filter(|(reg, _)| reg & 0xFFF8 == 0x1C8)
        .map(|(_, value)| value)
        .take(256)
        .collect();
    (table.len() == 256).then(|| Lut::of_words(absolute, &table))
}

/// The scale a light table's result is taken with.
pub(crate) fn table_scale(bits: u32) -> f32 {
    match bits & 7 {
        1 => 2.0,
        2 => 4.0,
        3 => 8.0,
        6 => 0.25,
        7 => 0.5,
        _ => 1.0,
    }
}

/// The table at `at` in a material's list of light tables.
fn light_table(r: &Reader, list: usize, index: usize) -> Option<LightTable> {
    let l = r.pointer(list + 4 * index)?;
    let reference = r.pointer(l + 8)?;
    let sampler = r.name(reference + 4)?;
    let table = r.name(reference + 8)?;
    Some(LightTable {
        key: format!("{sampler}/{table}"),
        input: (r.u32(l)? & 7) as u8,
        scale: table_scale(r.u32(l + 4)?),
    })
}

/// The particle sets and emitters a CGFX names; what they hold is read by no one here.
pub fn particle_names(bytes: &[u8]) -> Result<Vec<String>, ModelError> {
    let r = Reader::new(bytes);
    let data = data_block(&r)?;
    let mut out = Vec::new();
    for (name, at) in r.dict(data + 8).unwrap_or_default() {
        if r.u32(at) == Some(0x4000_0112) {
            out.push(name);
        }
    }
    // the sixteenth dictionary
    out.extend(
        r.dict(data + 8 + 8 * 15)
            .unwrap_or_default()
            .into_iter()
            .map(|(n, _)| n),
    );
    Ok(out)
}

/// Whether the dictionary entry is a model with meshes: particle sets (0x40000112) are not.
fn holds_meshes(r: &Reader, at: usize) -> bool {
    matches!(r.u32(at), Some(SKELETAL | PLAIN))
}

/// Whether a CGFX file of `len` plain bytes holds what models use but no model, as
/// [`model_names`] counts them (it reads and names no model with meshes), told from its first
/// bytes `head`: `Err(n)` when its first `n` bytes would tell (its dictionary or a model's record
/// lies past `head`). Only the dictionary's entries and each model record's type are read, not
/// the names, so a file whose names are broken may count here where [`model_names`] refuses it.
pub fn support_within(head: &[u8], len: usize) -> Result<bool, usize> {
    let r = Reader::new(head);
    let need = |at: usize, n: usize| -> Result<(), usize> {
        let end = at.saturating_add(n);
        if end > head.len() { Err(end) } else { Ok(()) }
    };
    need(0, 8)?;
    if r.slice(0, 4) != Some(b"CGFX".as_slice()) {
        return Ok(false);
    }
    let data = usize::from(r.u16(6).unwrap_or(0));
    need(data, 16)?;
    if r.slice(data, 4) != Some(b"DATA".as_slice()) {
        return Ok(false);
    }
    // a pointer as [`Reader::pointer`] takes it, against the whole file's length
    let pointer = |at: usize| -> Option<usize> {
        let offset = r.i32(at)?;
        if offset == 0 {
            return None;
        }
        usize::try_from(at as i64 + i64::from(offset))
            .ok()
            .filter(|&p| p < len)
    };
    let count = r.u32(data + 8).unwrap_or(0) as usize;
    if count == 0 {
        return Ok(true);
    }
    let Some(dict) = pointer(data + 12) else {
        return Ok(false);
    };
    need(dict, 12)?;
    if r.slice(dict, 4) != Some(b"DICT".as_slice()) {
        return Ok(false);
    }
    let entries = r.u32(dict + 8).unwrap_or(0) as usize;
    if entries > len / 16 {
        return Ok(false);
    }
    need(dict + 0x1C, 16 * entries)?;
    let mut further = 0;
    for i in 0..entries {
        let node = dict + 0x1C + 16 * i;
        let (Some(_), Some(at)) = (pointer(node + 8), pointer(node + 12)) else {
            return Ok(false);
        };
        match r.u32(at) {
            Some(SKELETAL | PLAIN) => return Ok(false),
            Some(_) => {}
            None => further = further.max(at + 4),
        }
    }
    if further > 0 { Err(further) } else { Ok(true) }
}

/// What the first bytes `head` of a CGFX file say of its models as [`model_names`] counts them
/// (models with meshes): `Some(true)` when its models' dictionary, read in full from `head`, names
/// one, `Some(false)` when it names none, `None` when `head` cannot tell (no CGFX header in it,
/// or the dictionary or a model's record lies beyond it): then the whole file settles it.
pub fn names_models(head: &[u8]) -> Option<bool> {
    let r = Reader::new(head);
    let data = data_block(&r).ok()?;
    let mut unsure = false;
    for (_, at) in r.dict(data + 8)? {
        match r.u32(at) {
            Some(SKELETAL | PLAIN) => return Some(true),
            Some(_) => {}
            None => unsure = true,
        }
    }
    (!unsure).then_some(false)
}

/// [`may_hold_models`] where `head` settles it: `None` when the dictionary, or a record it
/// names, lies beyond `head`.
pub fn models_known(head: &[u8]) -> Option<bool> {
    let r = Reader::new(head);
    // a head too short for the header and the DATA block's counts tells nothing
    let data = usize::from(r.u16(6)?);
    if head.len() < data + 16 {
        return None;
    }
    let Ok(data) = data_block(&r) else {
        return Some(false);
    };
    if r.u32(data + 8).unwrap_or(0) == 0 || r.i32(data + 12).unwrap_or(0) == 0 {
        return Some(false);
    }
    let mut unsure = false;
    for (_, at) in r.dict(data + 8)? {
        match r.u32(at) {
            Some(PARTICLES) => {}
            Some(_) => return Some(true),
            None => unsure = true,
        }
    }
    (!unsure).then_some(false)
}

/// How many entries of a CGFX file's models' dictionary are models and how many particle sets
/// (0x40000112, no meshes), as [`may_hold_models`] tells them apart, from its first bytes `head`:
/// `None` when the dictionary, or a record it names, lies beyond `head`, and for a count without
/// a dictionary.
pub fn model_counts(head: &[u8]) -> Option<(u32, u32)> {
    let r = Reader::new(head);
    let data = data_block(&r).ok()?;
    if r.u32(data + 8)? == 0 || r.i32(data + 12)? == 0 {
        return None;
    }
    let (mut models, mut particles) = (0, 0);
    for (_, at) in r.dict(data + 8)? {
        match r.u32(at)? {
            PARTICLES => particles += 1,
            _ => models += 1,
        }
    }
    Some((models, particles))
}

/// Whether the first bytes of a CGFX file say it holds models. When the dictionary lies beyond
/// them the answer is yes, and reading the whole file settles it.
pub fn may_hold_models(head: &[u8]) -> bool {
    let r = Reader::new(head);
    let Ok(data) = data_block(&r) else {
        return false;
    };
    // a count without a dictionary is a stub
    if r.u32(data + 8).unwrap_or(0) == 0 || r.i32(data + 12).unwrap_or(0) == 0 {
        return false;
    }
    match r.dict(data + 8) {
        Some(list) => list
            .iter()
            .any(|(_, at)| !matches!(r.u32(*at), Some(PARTICLES))),
        None => true,
    }
}

/// Every model in a CGFX file.
pub fn models(bytes: &[u8]) -> Result<Vec<Model>, ModelError> {
    let r = Reader::new(bytes);
    let data = data_block(&r)?;
    let dict = r
        .dict(data + 8)
        .ok_or_else(|| bad("the models' dictionary cannot be read"))?;
    let mut budget = Budget(MAX_READ);
    dict.into_iter()
        .filter(|(_, at)| holds_meshes(&r, *at))
        .map(|(name, at)| {
            model(&r, at, &name, &mut budget)
                .ok_or_else(|| bad(format!("model {name} cannot be read")))
        })
        .collect()
}

fn model(r: &Reader, at: usize, name: &str, budget: &mut Budget) -> Option<Model> {
    let kind = r.u32(at)?;
    if (kind != SKELETAL && kind != PLAIN) || r.slice(at + 4, 4)? != b"CMDL" {
        return None;
    }
    let bones = if kind == SKELETAL {
        match r.pointer(at + 0xE0) {
            Some(skeleton) => bones(r, skeleton)?,
            None => Vec::new(),
        }
    } else {
        Vec::new()
    };
    let mut materials = Vec::new();
    for (material_name, m) in r.dict(at + 0xBC)? {
        materials.push(material(r, m, material_name)?);
    }
    let shapes = r.pointers(at + 0xC4)?;
    let mut meshes = Vec::new();
    let mut total = 0;
    for (i, m) in r.pointers(at + 0xB4)?.into_iter().enumerate() {
        let shape = *shapes.get(usize::try_from(r.i32(m + 0x18)?).ok()?)?;
        let mut mesh = shape_pieces(r, shape, &bones, budget, &mut Vec::new())?;
        total += mesh.indices.len();
        if total > MAX_INDICES {
            return None;
        }
        mesh.material = usize::try_from(r.i32(m + 0x1C)?).ok()?;
        if mesh.material >= materials.len() {
            return None;
        }
        mesh.visible = r.u8(m + 0x24)? != 0;
        mesh.priority = r.u8(m + 0x25)?;
        mesh.name = r
            .name(m + 0x70)
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("mesh {i}"));
        meshes.push(mesh);
    }
    Some(Model {
        name: name.to_string(),
        meshes,
        materials,
        bones,
        parts: Vec::new(),
        notes: Vec::new(),
    })
}

fn bones(r: &Reader, skeleton: usize) -> Option<Vec<Bone>> {
    let dict = r.dict(skeleton + 0x18)?;
    if dict.len() > MAX_BONES {
        return None;
    }
    let mut bones = vec![Bone::default(); dict.len()];
    for (name, at) in dict {
        let index = usize::try_from(r.i32(at + 8)?).ok()?;
        let parts = [r.vec3(at + 0x20)?, r.vec3(at + 0x2C)?, r.vec3(at + 0x38)?];
        if parts.iter().flatten().any(|v| !v.is_finite()) {
            return None;
        }
        let parent = r.i32(at + 0xC)?;
        let flags = r.u32(at + 4)?;
        *bones.get_mut(index)? = Bone {
            name,
            parent: usize::try_from(parent).ok(),
            scale: r.vec3(at + 0x20)?,
            rotation: r.vec3(at + 0x2C)?,
            translation: r.vec3(at + 0x38)?,
            world: [[0.0; 4]; 3],
            inverse: r.mat3x4(at + 0xA4)?,
            compensate: flags & SEGMENT_SCALE != 0,
            flags,
            billboard: Billboard::from_code(r.u32(at + BILLBOARD)?),
        };
    }
    let count = bones.len();
    // the files leave the world matrices empty: they follow from each bone's own transform
    if !bones.iter().all(|b| b.parent.is_none_or(|p| p < count)) {
        return None;
    }
    let worlds = world_matrices(&bones)?;
    for (bone, world) in bones.iter_mut().zip(worlds) {
        bone.world = world;
    }
    Some(bones)
}

/// Each bone's matrix in the model, from its own transform. `None` if the parents form a loop.
pub fn world_matrices(bones: &[Bone]) -> Option<Vec<[[f32; 4]; 3]>> {
    let count = bones.len();
    let mut worlds = vec![[[0.0; 4]; 3]; count];
    let mut done = vec![false; count];
    for _ in 0..count {
        let mut progress = false;
        for i in 0..count {
            if done[i] {
                continue;
            }
            let parent = match bones[i].parent {
                Some(p) if !done[p] => continue,
                Some(p) => Some(worlds[p]),
                None => None,
            };
            let mut own = local_matrix(&bones[i]);
            // such a bone does not take on its parent's scale, only its parent's place
            if bones[i].compensate
                && let Some(p) = bones[i].parent
            {
                let s = bones[p].scale;
                for (row, inverse) in own.iter_mut().zip(s) {
                    let inverse = if inverse.abs() > 1e-6 {
                        1.0 / inverse
                    } else {
                        1.0
                    };
                    for v in row.iter_mut().take(3) {
                        *v *= inverse;
                    }
                }
            }
            worlds[i] = parent.map_or(own, |w| multiply(&w, &own));
            done[i] = true;
            progress = true;
        }
        if !progress {
            break;
        }
    }
    done.iter().all(|&d| d).then_some(worlds)
}

/// A bone's own transform: scale, then rotation X, Y, Z, then its translation.
pub fn local_matrix(bone: &Bone) -> [[f32; 4]; 3] {
    let (sx, cx) = bone.rotation[0].sin_cos();
    let (sy, cy) = bone.rotation[1].sin_cos();
    let (sz, cz) = bone.rotation[2].sin_cos();
    let [a, b, c] = bone.scale;
    let [x, y, z] = bone.translation;
    [
        [
            cy * cz * a,
            (sx * sy * cz - cx * sz) * b,
            (cx * sy * cz + sx * sz) * c,
            x,
        ],
        [
            cy * sz * a,
            (sx * sy * sz + cx * cz) * b,
            (cx * sy * sz - sx * cz) * c,
            y,
        ],
        [-sy * a, sx * cy * b, cx * cy * c, z],
    ]
}

/// Two transforms joined: `b` first, then `a`.
pub fn multiply(a: &[[f32; 4]; 3], b: &[[f32; 4]; 3]) -> [[f32; 4]; 3] {
    let mut out = [[0.0; 4]; 3];
    for (r, row) in out.iter_mut().enumerate() {
        for (c, v) in row.iter_mut().enumerate() {
            *v = a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c];
        }
        row[3] += a[r][3];
    }
    out
}

/// One attribute of a shape.
#[derive(Clone, Copy)]
struct Attribute<'a> {
    name: u32,
    /// Interleaved or own data; `None` for a constant.
    data: Option<&'a [u8]>,
    stride: usize,
    offset: usize,
    format: u32,
    elements: usize,
    scale: f32,
    fixed: [f32; 4],
}

impl Attribute<'_> {
    /// The vertex `i`'s value, scaled.
    fn get(&self, i: usize) -> Option<[f32; 4]> {
        let Some(data) = self.data else {
            return Some(self.fixed);
        };
        let r = Reader::new(data);
        let at = i.checked_mul(self.stride)?.checked_add(self.offset)?;
        let mut out = [0.0; 4];
        for (e, v) in out.iter_mut().enumerate().take(self.elements.min(4)) {
            *v = match self.format {
                0x1400 => f32::from(r.u8(at + e)? as i8),
                0x1401 => f32::from(r.u8(at + e)?),
                0x1402 => f32::from(r.u16(at + e * 2)? as i16),
                0x1406 => r.f32(at + e * 4)?,
                _ => return None,
            } * self.scale;
        }
        Some(out)
    }
}

fn component_size(format: u32) -> Option<usize> {
    match format {
        0x1400 | 0x1401 => Some(1),
        0x1402 => Some(2),
        0x1406 => Some(4),
        _ => None,
    }
}

/// The shape's attributes and how many vertices it holds.
fn attributes<'a>(r: &Reader<'a>, shape: usize) -> Option<(Vec<Attribute<'a>>, usize)> {
    let mut out = Vec::new();
    let mut vertices = 0;
    for at in r.pointers(shape + 0x38)? {
        match r.u32(at)? {
            0x4000_0002 => {
                let stride = usize::try_from(r.i32(at + 0x24)?).ok()?.max(1);
                let (len, start) = r.list(at + 0x14, 1)?;
                let data = r.slice(start, len)?;
                vertices = vertices.max(len / stride);
                for a in r.pointers(at + 0x28)? {
                    out.push(Attribute {
                        name: r.u32(a + 4)?,
                        data: Some(data),
                        stride,
                        offset: usize::try_from(r.i32(a + 0x30)?).ok()?,
                        format: r.u32(a + 0x24)?,
                        elements: usize::try_from(r.i32(a + 0x28)?).ok()?,
                        scale: r.f32(a + 0x2C)?,
                        fixed: [0.0; 4],
                    });
                }
            }
            0x4000_0001 => {
                let (len, start) = r.list(at + 0x14, 1)?;
                let format = r.u32(at + 0x24)?;
                let elements = usize::try_from(r.i32(at + 0x28)?).ok()?;
                let stride = component_size(format)?.checked_mul(elements)?.max(1);
                vertices = vertices.max(len / stride);
                out.push(Attribute {
                    name: r.u32(at + 4)?,
                    data: Some(r.slice(start, len)?),
                    stride,
                    offset: 0,
                    format,
                    elements,
                    scale: r.f32(at + 0x2C)?,
                    fixed: [0.0; 4],
                });
            }
            0x8000_0000 => {
                let (count, start) = r.list(at + 0x18, 4)?;
                let mut fixed = [0.0; 4];
                for (i, v) in fixed.iter_mut().enumerate().take(count) {
                    *v = r.f32(start + 4 * i)?;
                }
                out.push(Attribute {
                    name: r.u32(at + 4)?,
                    data: None,
                    stride: 0,
                    offset: 0,
                    format: 0x1406,
                    elements: count,
                    scale: 1.0,
                    fixed,
                });
            }
            _ => return None,
        }
    }
    if vertices > MAX_VERTICES {
        return None;
    }
    Some((out, vertices))
}

/// How much a matrix scales a volume: nothing, for a bone scaled to nothing.
pub fn determinant(m: &[[f32; 4]; 3]) -> f32 {
    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
}

/// A point through a bone's matrix.
pub fn transform(m: &[[f32; 4]; 3], p: [f32; 3]) -> [f32; 3] {
    let row = |r: &[f32; 4]| r[0] * p[0] + r[1] * p[1] + r[2] * p[2] + r[3];
    [row(&m[0]), row(&m[1]), row(&m[2])]
}

/// A direction through a bone's matrix.
pub fn rotate(m: &[[f32; 4]; 3], p: [f32; 3]) -> [f32; 3] {
    let row = |r: &[f32; 4]| r[0] * p[0] + r[1] * p[1] + r[2] * p[2];
    [row(&m[0]), row(&m[1]), row(&m[2])]
}

/// The triangles of a face: indices of the shape's vertices. `end` hears how many `out` holds
/// after each list of them.
fn triangles(
    r: &Reader,
    face: usize,
    budget: &mut Budget,
    out: &mut Vec<u32>,
    mut end: impl FnMut(usize),
) -> Option<()> {
    for d in r.pointers(face)? {
        let format = r.u32(d)?;
        let mode = r.u8(d + 4)?;
        let (len, start) = r.list(d + 8, 1)?;
        budget.take(1 + len)?;
        let raw = r.slice(start, len)?;
        let list: Vec<u32> = if format == 0x1403 {
            raw.chunks_exact(2)
                .map(|c| u32::from(u16::from_le_bytes([c[0], c[1]])))
                .collect()
        } else {
            raw.iter().map(|&b| u32::from(b)).collect()
        };
        if out.len().saturating_add(list.len().saturating_mul(3)) > MAX_INDICES {
            return None;
        }
        assemble(mode, &list, out)?;
        end(out.len());
    }
    Some(())
}

/// The triangles of one list of indices drawn in `mode` (the GPU's primitive modes: 0 triangles,
/// 1 strip, 2 fan; others draw nothing). `None` for a fan without its centre.
pub(crate) fn assemble(mode: u8, list: &[u32], out: &mut Vec<u32>) -> Option<()> {
    match mode {
        0 => out.extend(list.chunks_exact(3).flatten()),
        1 => {
            for (i, w) in list.windows(3).enumerate() {
                if w[0] != w[1] && w[1] != w[2] && w[0] != w[2] {
                    if i % 2 == 0 {
                        out.extend([w[0], w[1], w[2]]);
                    } else {
                        out.extend([w[1], w[0], w[2]]);
                    }
                }
            }
        }
        2 => {
            for w in list.get(1..)?.windows(2) {
                out.extend([list[0], w[0], w[1]]);
            }
        }
        _ => {}
    }
    Some(())
}

/// The shapes of the first model of `bytes`, seen from above: how many vertices each stores, and
/// per piece (one list of indices) the smallest x and z and the largest x and z it draws, in the
/// model's space.
pub(crate) fn ground(bytes: &[u8]) -> Option<Vec<(usize, Vec<[f32; 4]>)>> {
    let r = Reader::new(bytes);
    let models = r.dict(data_block(&r).ok()? + 8)?;
    let (_, at) = models.into_iter().next()?;
    let bones = match r.pointer(at + 0xE0) {
        Some(skeleton) if r.u32(at)? == SKELETAL => bones(&r, skeleton)?,
        _ => Vec::new(),
    };
    let mut out = Vec::new();
    // a small file can name one large shape many times over: all of them together are bounded
    let mut total = 0usize;
    let mut budget = Budget(MAX_READ);
    for shape in r.pointers(at + 0xC4)? {
        let mut ends = Vec::new();
        let mesh = shape_pieces(&r, shape, &bones, &mut budget, &mut ends)?;
        total = total.saturating_add(mesh.indices.len() + mesh.positions.len() + ends.len());
        if total > MAX_INDICES {
            return None;
        }
        let mut from = 0;
        let mut boxes = Vec::with_capacity(ends.len());
        for end in ends {
            let mut around: Option<[f32; 4]> = None;
            for &i in mesh.indices.get(from..end)? {
                let [x, _, z] = *mesh.positions.get(i as usize)?;
                let b = around.unwrap_or([x, z, x, z]);
                around = Some([b[0].min(x), b[1].min(z), b[2].max(x), b[3].max(z)]);
            }
            from = end;
            boxes.push(around.unwrap_or_default());
        }
        out.push((attributes(&r, shape)?.1, boxes));
    }
    Some(out)
}

/// A shape as a mesh in the model's space: each sub-mesh names its own bones, so a vertex used by
/// two sub-meshes becomes two vertices. `ends` gets how many indices the mesh has after each list
/// of them.
fn shape_pieces(
    r: &Reader,
    shape: usize,
    bones: &[Bone],
    budget: &mut Budget,
    ends: &mut Vec<usize>,
) -> Option<Mesh> {
    let offset = r.vec3(shape + 0x20)?;
    let (attributes, count) = attributes(r, shape)?;
    let find = |name: u32| attributes.iter().find(|a| a.name == name);
    let position = find(0)?;
    let normal = find(1);
    let tangent = find(2);
    let color = find(3);
    let uv = [find(4), find(5), find(6)];
    let bone_index = find(7);
    let bone_weight = find(8);
    let mut mesh = Mesh::default();
    for sub in r.pointers(shape + 0x2C)? {
        let (palette_len, palette_at) = r.list(sub, 4)?;
        budget.take(1 + palette_len)?;
        let palette: Vec<usize> = (0..palette_len)
            .map(|i| usize::try_from(r.i32(palette_at + 4 * i)?).ok())
            .collect::<Option<_>>()?;
        if palette.iter().any(|&b| b >= bones.len()) {
            return None;
        }
        let skinning = r.u32(sub + 8)?;
        let mut indices = Vec::new();
        for face in r.pointers(sub + 0xC)? {
            budget.take(1)?;
            triangles(r, face, budget, &mut indices, |n| {
                ends.push(mesh.indices.len() + n)
            })?;
            if ends.len() > MAX_LISTS {
                return None;
            }
        }
        if mesh.indices.len().saturating_add(indices.len()) > MAX_INDICES {
            return None;
        }
        let mut seen: HashMap<u32, u32> = HashMap::new();
        for index in indices {
            if index as usize >= count {
                return None;
            }
            if let Some(&known) = seen.get(&index) {
                mesh.indices.push(known);
                continue;
            }
            let v = index as usize;
            let new = u32::try_from(mesh.positions.len()).ok()?;
            seen.insert(index, new);
            mesh.indices.push(new);
            let p = position.get(v)?;
            let mut p = [p[0] + offset[0], p[1] + offset[1], p[2] + offset[2]];
            let read = |a: Option<&Attribute>| match a {
                Some(a) => a.get(v).map(Some),
                None => Some(None),
            };
            let mut n = read(normal)?;
            let mut t = read(tangent)?;
            let mut joints = [0u16; 4];
            let mut weights = [0.0f32; 4];
            let skinned = !palette.is_empty() && !bones.is_empty();
            if skinned {
                let ids = read(bone_index)?.unwrap_or_default();
                let elements = bone_index.map_or(1, |a| a.elements.clamp(1, 4));
                let w = read(bone_weight)?;
                for e in 0..elements {
                    let at = *palette.get(ids[e] as usize).unwrap_or(&palette[0]);
                    joints[e] = u16::try_from(at).ok()?;
                    weights[e] = match w {
                        Some(w) if skinning == 2 => w[e],
                        _ => {
                            if e == 0 {
                                1.0
                            } else {
                                0.0
                            }
                        }
                    };
                }
                if skinning != 2 {
                    // rigid vertices are stored in their bone's space
                    let world = &bones[usize::from(joints[0])].world;
                    if determinant(world).abs() < 1e-12 {
                        mesh.collapsed.push(Collapsed {
                            vertex: new,
                            position: p,
                            normal: n.map_or([0.0; 3], |a| [a[0], a[1], a[2]]),
                        });
                    }
                    p = transform(world, p);
                    n = n.map(|a| {
                        let b = rotate(world, [a[0], a[1], a[2]]);
                        [b[0], b[1], b[2], 0.0]
                    });
                    t = t.map(|a| {
                        let b = rotate(world, [a[0], a[1], a[2]]);
                        [b[0], b[1], b[2], 0.0]
                    });
                }
            }
            if p.iter().any(|v| !v.is_finite()) {
                return None;
            }
            mesh.positions.push(p);
            if let Some(n) = n {
                mesh.normals.push([n[0], n[1], n[2]]);
            }
            if let Some(t) = t {
                mesh.tangents.push([t[0], t[1], t[2]]);
            }
            if let Some(c) = color {
                let c = c.get(v)?;
                // a colour with three elements has no alpha to read
                let alpha = if color.is_some_and(|a| a.elements >= 4) {
                    c[3]
                } else {
                    1.0
                };
                mesh.colors.push([c[0], c[1], c[2], alpha]);
            }
            for (set, a) in uv.iter().enumerate() {
                if let Some(a) = a {
                    let c = a.get(v)?;
                    mesh.uvs[set].push([c[0], c[1]]);
                }
            }
            if skinned {
                // vertices of a sub-mesh before this one, without bones, hang on the root
                mesh.joints.resize(mesh.positions.len() - 1, [0; 4]);
                mesh.weights
                    .resize(mesh.positions.len() - 1, [1.0, 0.0, 0.0, 0.0]);
                mesh.joints.push(joints);
                mesh.weights.push(weights);
            }
        }
    }
    if !mesh.joints.is_empty() {
        mesh.joints.resize(mesh.positions.len(), [0; 4]);
        mesh.weights
            .resize(mesh.positions.len(), [1.0, 0.0, 0.0, 0.0]);
    }
    Some(mesh)
}

/// The (register, value) pairs of a PICA command list: a value, then a header with the register
/// and how many more values follow, padded to 8 bytes.
pub(crate) fn registers(words: &[u32]) -> Vec<(u16, u32)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < words.len() {
        let (first, header) = (words[i], words[i + 1]);
        if header == 0 {
            break;
        }
        let id = (header & 0xFFFF) as u16;
        let extra = ((header >> 20) & 0xFF) as usize;
        let consecutive = header >> 31 == 1;
        out.push((id, first));
        for k in 0..extra {
            let Some(&v) = words.get(i + 2 + k) else {
                return out;
            };
            let reg = if consecutive {
                id.wrapping_add(1).wrapping_add(k as u16)
            } else {
                id
            };
            out.push((reg, v));
        }
        i += 2 + extra + (extra & 1);
    }
    out
}

fn words(r: &Reader, at: usize, n: usize) -> Option<Vec<u32>> {
    (0..n).map(|i| r.u32(at + 4 * i)).collect()
}

pub(crate) fn source(v: u32) -> Source {
    match v & 0xF {
        0 => Source::Primary,
        1 => Source::FragmentPrimary,
        2 => Source::FragmentSecondary,
        3 => Source::Texture(0),
        4 => Source::Texture(1),
        5 => Source::Texture(2),
        13 => Source::PreviousBuffer,
        14 => Source::Constant,
        15 => Source::Previous,
        _ => Source::Primary,
    }
}

pub(crate) fn color_operand(v: u32) -> Operand {
    let v = v & 0xF;
    Operand {
        channel: match v & !1 {
            2 => 1,
            4 => 2,
            8 => 3,
            12 => 4,
            _ => 0,
        },
        invert: v & 1 == 1,
    }
}

pub(crate) fn alpha_operand(v: u32) -> Operand {
    let v = v & 7;
    Operand {
        channel: match v & !1 {
            2 => 2,
            4 => 3,
            6 => 4,
            _ => 0,
        },
        invert: v & 1 == 1,
    }
}

pub(crate) fn combine(v: u32) -> Combine {
    match v & 0xF {
        1 => Combine::Modulate,
        2 => Combine::Add,
        3 => Combine::AddSigned,
        4 => Combine::Interpolate,
        5 => Combine::Subtract,
        6 => Combine::Dot3Rgb,
        7 => Combine::Dot3Rgba,
        8 => Combine::MultAdd,
        9 => Combine::AddMult,
        _ => Combine::Replace,
    }
}

pub(crate) fn scale(v: u32) -> f32 {
    match v & 3 {
        1 => 2.0,
        2 => 4.0,
        _ => 1.0,
    }
}

fn factor(v: u32) -> Factor {
    match v & 0xF {
        0 => Factor::Zero,
        2 => Factor::SrcColor,
        3 => Factor::OneMinusSrcColor,
        4 => Factor::DstColor,
        5 => Factor::OneMinusDstColor,
        6 => Factor::SrcAlpha,
        7 => Factor::OneMinusSrcAlpha,
        8 => Factor::DstAlpha,
        9 => Factor::OneMinusDstAlpha,
        10 => Factor::ConstantColor,
        11 => Factor::OneMinusConstantColor,
        12 => Factor::ConstantAlpha,
        13 => Factor::OneMinusConstantAlpha,
        14 => Factor::SrcAlphaSaturate,
        _ => Factor::One,
    }
}

pub(crate) fn wrap(v: u32) -> Wrap {
    match v & 3 {
        0 => Wrap::ClampToEdge,
        1 => Wrap::ClampToBorder,
        3 => Wrap::Mirror,
        _ => Wrap::Repeat,
    }
}

fn material(r: &Reader, at: usize, name: String) -> Option<Material> {
    if r.u32(at)? != 0x0800_0000 || r.slice(at + 4, 4)? != b"MTOB" {
        return None;
    }
    let flags = r.u32(at + 0x18)?;
    let colors: Vec<[f32; 4]> = (0..11)
        .map(|i| r.vec4(at + 0x24 + 16 * i))
        .collect::<Option<_>>()?;
    let cull = match r.u32(at + 0x108)? {
        0 => Cull::Front,
        1 => Cull::Back,
        2 => Cull::Always,
        _ => Cull::Never,
    };
    let depth_flags = r.u32(at + 0x118)?;
    let blend_mode = r.u32(at + 0x12C)?;
    let blend_color = r.vec4(at + 0x130)?;
    let mut blend = Blend {
        enabled: matches!(blend_mode, 1 | 2),
        src: Factor::One,
        dst: Factor::Zero,
        src_alpha: Factor::One,
        dst_alpha: Factor::Zero,
        equation: 0,
        alpha_equation: 0,
        color: blend_color,
    };
    for (reg, value) in registers(&words(r, at + 0x140, 6)?) {
        if reg == 0x101 {
            blend_function(&mut blend, value);
        }
    }
    let mut out = Material {
        name,
        emission: colors[0],
        ambient: colors[1],
        diffuse: colors[2],
        specular: colors[3],
        specular2: colors[4],
        fragment_lighting: flags & 1 != 0,
        vertex_lighting: flags & 2 != 0,
        hemisphere_lighting: flags & 4 != 0,
        fog: flags & 16 != 0,
        blend,
        depth_test: depth_flags & 1 != 0,
        depth_write: depth_flags & 2 != 0,
        cull,
        layer: (r.u32(at + 0x20)? & 3) as u8,
        ..Material::default()
    };
    for unit in 0..3 {
        let coord = at + 0x16C + 88 * unit;
        let Some(mapper) = r.pointer(at + 0x274 + 4 * unit) else {
            continue;
        };
        let Some(texture) = r.pointer(mapper + 8).and_then(|t| r.name(t + 0x18)) else {
            continue;
        };
        let m = r.mat3x4(coord + 0x28)?;
        let mapping = mapping(r.u32(coord + 4)?);
        let mut map = TextureMap {
            texture,
            role: MapRole::Base,
            mapping,
            transform_style: r.u32(coord + 0xC)?,
            uv_set: usize::try_from(r.i32(coord)?).unwrap_or(0).min(2),
            coordinate: unit,
            scale: [r.f32(coord + 0x10)?, r.f32(coord + 0x14)?],
            rotation: r.f32(coord + 0x18)?,
            translation: [r.f32(coord + 0x1C)?, r.f32(coord + 0x20)?],
            matrix: [[m[0][0], m[0][1], m[0][3]], [m[1][0], m[1][1], m[1][3]]],
            wrap_u: Wrap::Repeat,
            wrap_v: Wrap::Repeat,
            linear_mag: true,
            linear_min: true,
            linear_mip: false,
        };
        for (reg, value) in registers(&words(r, mapper + 0x10, 14)?) {
            if matches!(reg, 0x83 | 0x93 | 0x9B) {
                map.linear_mag = value & 2 != 0;
                map.linear_min = value & 4 != 0;
                map.wrap_v = wrap(value >> 8);
                map.wrap_u = wrap(value >> 12);
                map.linear_mip = value & (1 << 24) != 0;
            }
        }
        if map.matrix == [[0.0; 3]; 2] {
            map.matrix = [[map.scale[0], 0.0, 0.0], [0.0, map.scale[1], 0.0]];
        }
        out.maps[unit] = Some(map);
    }
    let mut bump = None;
    if let Some(shader) = r.pointer(at + 0x288) {
        let light_flags = r.u32(shader + 0x10)?;
        out.tables.clamp_highlight = light_flags & 1 != 0;
        out.tables.geometric = [light_flags & 8 != 0, light_flags & 16 != 0];
        out.tables.fresnel_selector = (r.u32(shader + 0x18)? & 3) as u8;
        if let Some(list) = r.pointer(shader + 0x28) {
            if light_flags & 32 != 0 {
                for c in 0..3 {
                    out.tables.reflection[c] = light_table(r, list, c);
                }
            }
            if light_flags & 2 != 0 {
                out.tables.distribution0 = light_table(r, list, 3);
            }
            if light_flags & 4 != 0 {
                out.tables.distribution1 = light_table(r, list, 4);
            }
            if out.tables.fresnel_selector != 0 {
                out.tables.fresnel = light_table(r, list, 5);
            }
        }
        let (bump_unit, bump_mode) = (r.i32(shader + 0x1C)?, r.u32(shader + 0x20)?);
        bump = usize::try_from(bump_unit)
            .ok()
            .filter(|_| bump_mode != 0)
            .map(|u| (u, bump_mode));
        let mut update = 0;
        for (reg, value) in registers(&words(r, shader + 0xD4, 8)?) {
            match reg {
                0x104 => out.alpha_test = alpha_test(value),
                0xE0 => update = value,
                0xFD => {
                    let byte = |shift: u32| ((value >> shift) & 0xFF) as f32 / 255.0;
                    out.buffer_color = [byte(0), byte(8), byte(16), byte(24)];
                }
                _ => {}
            }
        }
        for s in 0..6 {
            let env = shader + 0x2C + 28 * s;
            let constant = r.u32(env)? as usize;
            // a stage without commands hands on what it gets
            let mut stage = Stage {
                color_sources: [Source::Previous; 3],
                alpha_sources: [Source::Previous; 3],
                color_scale: 1.0,
                alpha_scale: 1.0,
                constant: colors
                    .get(constant_slot(constant))
                    .copied()
                    .unwrap_or([0.0; 4]),
                constant_source: constant,
                buffer_color: s < 4 && update & (1 << (8 + s)) != 0,
                buffer_alpha: s < 4 && update & (1 << (12 + s)) != 0,
                ..Stage::default()
            };
            let list = words(r, env + 4, 6)?;
            for (reg, value) in registers(&list) {
                match reg.checked_sub(env_register(s)) {
                    Some(0) => {
                        for i in 0..3 {
                            stage.color_sources[i] = source(value >> (4 * i));
                            stage.alpha_sources[i] = source(value >> (16 + 4 * i));
                        }
                    }
                    Some(1) => {
                        for i in 0..3 {
                            stage.color_operands[i] = color_operand(value >> (4 * i));
                            stage.alpha_operands[i] = alpha_operand(value >> (12 + 4 * i));
                        }
                    }
                    Some(2) => {
                        stage.color_combine = combine(value);
                        stage.alpha_combine = combine(value >> 16);
                    }
                    Some(4) => {
                        stage.color_scale = scale(value);
                        stage.alpha_scale = scale(value >> 16);
                    }
                    _ => {}
                }
            }
            out.stages[s] = stage;
        }
    }
    assign_roles(&mut out, bump);
    Some(out)
}

/// The alpha test register (0x104): bit 0 on, bits 4–6 the comparison, bits 8–15 the reference.
pub(crate) fn alpha_test(value: u32) -> AlphaTest {
    let compare = ((value >> 8) & 0xFF) as u8;
    if value & 1 == 0 {
        return AlphaTest::Off;
    }
    match (value >> 4) & 7 {
        0 => AlphaTest::Never,
        1 => AlphaTest::Always,
        2 => AlphaTest::Equal(compare),
        3 => AlphaTest::NotEqual(compare),
        4 => AlphaTest::Less(compare),
        5 => AlphaTest::LessEqual(compare),
        6 => AlphaTest::Greater(compare),
        _ => AlphaTest::GreaterEqual(compare),
    }
}

/// The blend function register (0x101): equations and the four factors.
pub(crate) fn blend_function(blend: &mut Blend, value: u32) {
    blend.equation = (value & 7) as u8;
    blend.alpha_equation = ((value >> 8) & 7) as u8;
    blend.src = factor(value >> 16);
    blend.dst = factor(value >> 20);
    blend.src_alpha = factor(value >> 24);
    blend.dst_alpha = factor(value >> 28);
}

/// The material's colours by the number a stage uses for its constant: 0–5 the constants (after
/// the five named colours), 6–10 the named colours.
fn constant_slot(constant: usize) -> usize {
    match constant {
        0..=5 => constant + 5,
        6..=10 => constant - 6,
        _ => usize::MAX,
    }
}

/// The first register of a stage's five.
fn env_register(stage: usize) -> u16 {
    [0xC0, 0xC8, 0xD0, 0xD8, 0xF0, 0xF8][stage]
}

/// How a coordinate is made, by its number in a file.
pub(crate) fn mapping(kind: u32) -> Mapping {
    match kind {
        1 => Mapping::CubeEnvironment,
        2 => Mapping::SphereEnvironment,
        3 => Mapping::Projection,
        4 => Mapping::Shadow,
        5 => Mapping::ShadowBox,
        _ => Mapping::Uv,
    }
}

/// Says what each map is for, from its mapping, the bump setting and how the stages use it.
pub(crate) fn assign_roles(material: &mut Material, bump: Option<(usize, u32)>) {
    let stages = material.stages;
    let mut base_taken = false;
    for unit in 0..3 {
        let Some(map) = material.maps[unit].as_mut() else {
            continue;
        };
        let source = Source::Texture(unit as u8);
        let in_color = stages
            .iter()
            .enumerate()
            .find(|(_, s)| s.color_sources.contains(&source) && uses_input(s, source));
        let in_alpha = stages.iter().any(|s| s.alpha_sources.contains(&source));
        map.role = match (bump, map.mapping) {
            (Some((u, 1)), _) if u == unit => MapRole::Normal,
            (Some((u, _)), _) if u == unit => MapRole::Tangent,
            (_, Mapping::CubeEnvironment | Mapping::SphereEnvironment) => MapRole::Environment,
            (_, Mapping::Projection) => MapRole::Projection,
            (_, Mapping::Shadow | Mapping::ShadowBox) => MapRole::Shadow,
            _ => match in_color {
                None if in_alpha => MapRole::Mask,
                None if base_taken => MapRole::Detail,
                Some((_, stage)) if base_taken && stage.color_combine == Combine::Add => {
                    MapRole::Emission
                }
                _ if base_taken => MapRole::Detail,
                _ => {
                    base_taken = true;
                    MapRole::Base
                }
            },
        };
    }
}

/// Whether a stage's combine reads the source among the inputs it actually uses.
fn uses_input(stage: &Stage, source: Source) -> bool {
    let used = match stage.color_combine {
        Combine::Replace => 1,
        Combine::Modulate
        | Combine::Add
        | Combine::AddSigned
        | Combine::Subtract
        | Combine::Dot3Rgb
        | Combine::Dot3Rgba => 2,
        Combine::Interpolate | Combine::MultAdd | Combine::AddMult => 3,
    };
    stage.color_sources[..used].contains(&source)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Billboard;
    use crate::testing::cgfx_model;

    #[test]
    fn a_head_too_short_for_the_data_block_does_not_settle_models() {
        let cgfx = cgfx_model();
        assert_eq!(models_known(&cgfx), Some(true));
        for cut in [0x18, 0x20, 0x24] {
            assert_eq!(models_known(&cgfx[..cut]), None, "{cut}");
        }
    }

    fn thing() -> Model {
        let list = models(&cgfx_model()).unwrap();
        assert_eq!(list.len(), 1, "the particle set is left out");
        list.into_iter().next().unwrap()
    }

    #[test]
    fn the_file_lists_only_models_with_meshes() {
        let bytes = cgfx_model();
        assert_eq!(model_names(&bytes).unwrap(), ["thing"]);
        assert!(may_hold_models(&bytes));
        assert!(!may_hold_models(&crate::testing::cgfx_textures_only()));
        assert!(!may_hold_models(b"CGFX"));
    }

    #[test]
    fn a_rigid_mesh_comes_out_in_the_models_space() {
        let m = thing();
        let arm = &m.meshes[0];
        assert_eq!(arm.name, "arm");
        assert_eq!(arm.positions[0], [0.0, 2.0, 0.0], "moved by the arm bone");
        assert_eq!(arm.positions[1], [1.0, 2.0, 0.0]);
        assert_eq!(arm.indices, [0, 1, 2]);
        assert_eq!(arm.joints[0][0], 1);
        assert_eq!(arm.weights[0][0], 1.0);
        assert_eq!(arm.uvs[0][2], [0.0, 1.0]);
        assert_eq!(arm.normals[0], [0.0, 0.0, 1.0]);
    }

    #[test]
    fn two_sub_meshes_keep_their_own_bones_for_a_shared_vertex() {
        let m = thing();
        let body = &m.meshes[1];
        // the strip's four vertices, then the second sub-mesh's three again
        assert_eq!(body.positions.len(), 7);
        assert_eq!(
            body.positions[0],
            [0.0, 0.0, 1.0],
            "scaled, with the shape's offset"
        );
        assert_eq!(body.positions[2], [1.0, 1.0, 1.0]);
        // indices 0 and 1 of the palettes [0, 1] and [1, 0]
        assert_eq!(body.joints[0], [0, 1, 0, 0]);
        assert_eq!(body.joints[4], [1, 0, 0, 0]);
        assert_eq!(body.weights[0], [0.5, 0.5, 0.0, 0.0]);
        // a constant colour reaches every vertex
        assert_eq!(body.colors[3], [0.25, 0.5, 0.75, 1.0]);
    }

    #[test]
    fn strips_and_fans_become_triangles() {
        let m = thing();
        assert_eq!(
            &m.meshes[1].indices[..6],
            [0, 1, 2, 2, 1, 3],
            "a strip's second turns round"
        );
        assert_eq!(m.meshes[2].indices, [0, 1, 2, 0, 2, 3]);
        assert!(!m.meshes[2].skinned());
        assert_eq!(m.meshes[2].positions[2], [1.0, 1.0, 0.0]);
    }

    #[test]
    fn visibility_and_priority_are_read() {
        let m = thing();
        assert!(m.meshes[0].visible);
        assert!(!m.meshes[2].visible);
        assert_eq!(m.meshes[0].priority, 2);
    }

    #[test]
    fn bone_flags_and_billboard_read() {
        let m = thing();
        assert_eq!(m.bones[0].flags, 0);
        assert_eq!(m.bones[0].billboard, Billboard::Off);
        assert_eq!(m.bones[1].flags, 0x50);
        assert_eq!(m.bones[1].billboard, Billboard::Screen);
        assert!(!m.bones[1].compensate);
    }

    #[test]
    fn the_skeleton_has_its_world_matrices() {
        let m = thing();
        assert_eq!(m.bones[1].name, "arm");
        assert_eq!(m.bones[1].parent, Some(0));
        assert_eq!(m.bones[1].world[1][3], 2.0);
    }

    #[test]
    fn the_material_is_read_with_map_stages_and_tables() {
        let m = thing();
        let mat = &m.materials[0];
        assert_eq!(mat.name, "skin_material");
        assert_eq!(mat.diffuse, [0.5, 0.25, 0.75, 1.0]);
        assert_eq!(mat.cull, Cull::Never);
        assert!(mat.fragment_lighting && mat.hemisphere_lighting && !mat.vertex_lighting);
        assert_eq!(mat.layer, 1);
        assert!(mat.depth_test && mat.depth_write);
        assert!(mat.blend.enabled);
        assert_eq!(
            (mat.blend.src, mat.blend.dst),
            (Factor::SrcAlpha, Factor::OneMinusSrcAlpha)
        );
        assert_eq!(mat.alpha_test, AlphaTest::Greater(0x20));
        let map = mat.maps[0].as_ref().unwrap();
        assert_eq!(map.texture, "skin");
        assert_eq!(map.role, MapRole::Base);
        assert_eq!((map.wrap_u, map.wrap_v), (Wrap::Mirror, Wrap::ClampToEdge));
        assert!(map.linear_mag && !map.linear_min);
        assert_eq!(map.matrix, [[2.0, 0.0, 0.25], [0.0, 1.0, 0.5]]);
        assert_eq!(mat.stages[0].color_combine, Combine::Modulate);
        assert_eq!(mat.stages[0].color_sources[0], Source::Texture(0));
        assert_eq!(mat.stages[0].color_sources[1], Source::Constant);
        assert_eq!(mat.stages[0].constant, [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(mat.stages[1].color_sources[0], Source::Previous);
        let table = mat.tables.distribution0.as_ref().unwrap();
        assert_eq!(table.key, "Lut_set/glow");
        assert_eq!((table.input, table.scale), (2, 2.0));
    }

    /// Bit 5 of the light flags switches the reflection tables on; bits 3 and 4 are something else
    /// (1,973 materials of the samples set bit 4, none of them with a reflection table).
    #[test]
    fn a_reflection_table_counts_with_its_own_flag() {
        let bytes = cgfx_model();
        let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        // the light flags, then (after two words) the bump map's unit and mode
        let flags = (0..bytes.len() - 24)
            .step_by(4)
            .filter(|&at| [0, 1, 2, 3, 4].map(|i| word(at + 4 * i)) == [2, 0, 0, 1, 1])
            .collect::<Vec<_>>();
        let [flags] = flags[..] else {
            panic!("the light flags are not found: {flags:?}");
        };
        // the red reflection table is the one of distribution 0, three places on in the list
        let list = word(flags + 0x18).wrapping_add(flags as u32 + 0x18) as usize;
        let reflection = |value: u32| {
            let mut b = bytes.clone();
            b[flags..flags + 4].copy_from_slice(&value.to_le_bytes());
            b[list..list + 4].copy_from_slice(&word(list + 12).wrapping_add(12).to_le_bytes());
            let tables = models(&b).unwrap().remove(0).materials.remove(0).tables;
            tables.reflection[0].clone().map(|t| t.key)
        };
        assert_eq!(reflection(32).as_deref(), Some("Lut_set/glow"));
        assert_eq!(reflection(2 | 8 | 16), None);
    }

    #[test]
    fn light_tables_load_all_their_values() {
        let list = luts(&cgfx_model()).unwrap();
        assert_eq!(list.len(), 1);
        let (key, lut) = &list[0];
        assert_eq!(key, "Lut_set/glow");
        assert!(lut.absolute);
        assert_eq!(lut.values.len(), 256);
        assert_eq!(lut.values[0], 1.0);
        assert!((lut.values[128] - 128.0 / 255.0).abs() < 1e-3);
    }

    #[test]
    fn a_file_that_unpacks_to_too_much_is_refused() {
        let bytes = crate::testing::cgfx_aliased(600, 60_000);
        let started = std::time::Instant::now();
        assert!(models(&bytes).is_err());
        assert!(started.elapsed().as_secs() < 20);
    }

    /// Lists in a mode that draws nothing leave no triangles to count: what is read is bounded.
    #[test]
    fn lists_that_draw_nothing_are_bounded_too() {
        let silent = |lists, indices| {
            let mut bytes = crate::testing::cgfx_aliased(lists, indices);
            let at = bytes
                .windows(5)
                .position(|w| w == [0x03, 0x14, 0, 0, 0])
                .unwrap();
            bytes[at + 4] = 5;
            bytes
        };
        let few = models(&silent(10, 60)).unwrap();
        assert!(few[0].meshes[0].indices.is_empty());
        let many = silent(20_000, 60_000);
        assert!(models(&many).is_err() && ground(&many).is_none());
    }

    #[test]
    fn a_long_name_is_refused() {
        let mut bytes = b"\x04\0\0\0".to_vec();
        bytes.extend(vec![b'a'; 8192]);
        bytes.push(0);
        assert!(Reader::new(&bytes).name(0).is_none());
    }

    #[test]
    fn every_vertex_has_its_bones_when_only_some_sub_meshes_do() {
        let m = models(&crate::testing::cgfx_half_skinned())
            .unwrap()
            .remove(0);
        let mesh = &m.meshes[0];
        assert_eq!(mesh.positions.len(), 6);
        assert_eq!(mesh.joints.len(), 6);
        assert_eq!(mesh.weights.len(), 6);
        assert_eq!(mesh.weights[0], [1.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn a_place_that_is_not_a_number_is_refused() {
        assert!(models(&crate::testing::cgfx_not_finite()).is_err());
    }

    #[test]
    fn broken_files_never_panic() {
        let bytes = cgfx_model();
        let mut panics = Vec::new();
        for at in (0..bytes.len().saturating_sub(4)).step_by(2) {
            for v in [0xFFFF_FFFFu32, 0x8000_0001, 0x7FFF_FFF0, 0x40, 0] {
                let mut b = bytes.clone();
                b[at..at + 4].copy_from_slice(&v.to_le_bytes());
                if std::panic::catch_unwind(|| {
                    let _ = models(&b);
                    let _ = luts(&b);
                    let _ = may_hold_models(&b);
                })
                .is_err()
                {
                    panics.push(format!("{at:#x}={v:#x}"));
                }
            }
        }
        assert!(
            panics.is_empty(),
            "{}: {:?}",
            panics.len(),
            &panics[..panics.len().min(8)]
        );
    }

    #[test]
    fn command_lists_give_their_registers() {
        // a block of three values into consecutive registers, padded, then one value
        let list = [1, 0x8020_00C0, 2, 3, 9, 0x000F_0104];
        assert_eq!(
            registers(&list),
            vec![(0xC0, 1), (0xC1, 2), (0xC2, 3), (0x104, 9)]
        );
    }

    #[test]
    fn a_child_bone_follows_its_parent() {
        let parent = Bone {
            scale: [1.0; 3],
            rotation: [0.0, 0.0, std::f32::consts::FRAC_PI_2],
            translation: [1.0, 0.0, 0.0],
            ..Bone::default()
        };
        let child = Bone {
            scale: [1.0; 3],
            translation: [2.0, 0.0, 0.0],
            ..Bone::default()
        };
        let world = multiply(&local_matrix(&parent), &local_matrix(&child));
        // two along the parent's X, which now points up, from where the parent stands
        let p = transform(&world, [0.0; 3]);
        assert!((p[0] - 1.0).abs() < 1e-5 && (p[1] - 2.0).abs() < 1e-5);
    }

    #[test]
    fn constants_map_to_the_material_colours() {
        assert_eq!(constant_slot(0), 5);
        assert_eq!(constant_slot(6), 0);
        assert_eq!(constant_slot(8), 2);
        assert_eq!(constant_slot(11), usize::MAX);
    }
}
