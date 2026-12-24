//! Models (survey §5, tables 5, 6 and 9). A model item holds a dict of model materials (+52), the
//! mesh array (+64, +68; 56-byte meshes), the layer pairs (+72–+100), a dict of bones (+112;
//! 100-byte bones), a bit set with its names (+124–+140) and its name (+132). 0x04's model has one
//! 8-byte pair less from +104: bones at +104, the bit set at +116, the name at +124 and the bit
//! names at +128; its layer pairs are `raw` there. A mesh holds its model-material index (+0), its
//! visibility bit and layer (+4), the vertex-setup list (+8), its submeshes (+16, +20; 52 bytes
//! each), the box centre (+32) and a pointer back to its model (+44). A submesh holds its skinning
//! kind and bone count (+0), 20 bone indices (+4) and the index list (+44).
//!
//! Vertex and index buffers are read by the GPU's register meaning: 0x201/0x202 give each
//! attribute's type and size and the fixed-attribute mask, 0x2BB/0x2BC map attributes to input
//! registers, 0x203–0x205 place buffer 0 (offset, component order, stride), 0x232–0x235 set fixed
//! attributes, 0x2C0–0x2C8 upload the float uniforms c6–c8, and 0x227/0x228/0x25E/0x22F give the
//! index buffer, its count, the primitive mode and the draw. Which relocation flag places the
//! vertex buffer, and which ones 16-bit and 8-bit index buffers, depends on the compat value
//! (survey table 3, [`crate::reloc`]).

use crate::items::{self, Ctx, Write, gate};
use crate::material::{self, H3dMaterial};
use crate::reloc::{MeshAddress, mesh_address};
use crate::skeleton::{self, H3dBone};
use crate::{Bch, H3dError, Section, Slot};

/// A mesh visibility word that names no bit of the set (meaning `raw`).
pub const NO_BIT: u16 = 0xFFFF;

/// The indices one read of a file may unpack in all (no real file comes near).
pub const MAX_INDICES: u64 = 1 << 24;

/// A model of a BCH.
#[derive(Debug, Clone, PartialEq)]
pub struct H3dModel {
    pub name: String,
    pub materials: Vec<H3dMaterial>,
    pub meshes: Vec<H3dMesh>,
    pub bones: Vec<H3dBone>,
    /// The names of the visibility bits, by bit (what a mesh's `visibility` indexes).
    pub visibility: Vec<String>,
    /// The stored visibility bits (survey §12.1: a set bit means the meshes on it are drawn);
    /// read in 0x22 alone, whose meaning the code proves, and empty elsewhere or where the set
    /// lies past main.
    pub bits: Vec<bool>,
    /// Where the bit set lies in main (bit k is bit `k & 7` of byte `k >> 3`).
    pub bit_set: Option<u32>,
    /// Fields the survey leaves `raw` or `bounds-only`: the flags (+0), the matrix (+4–+48),
    /// +104, +108, +144 and +148 (0x04: the flags, the matrix and the layer pairs +72–+100), as
    /// (offset, word).
    pub raw: Vec<(u32, u32)>,
}

/// A mesh: one model material, one vertex buffer and its submeshes.
#[derive(Debug, Clone, PartialEq)]
pub struct H3dMesh {
    /// Index into the model's materials.
    pub material: u16,
    /// Index into the model's visibility bits; in 0x07, [`NO_BIT`] (0xFFFF) is kept as stored
    /// and indexes nothing.
    pub visibility: u16,
    /// 0–3.
    pub layer: u8,
    /// The box centre (+32).
    pub center: [f32; 3],
    pub layout: H3dVertexLayout,
    pub submeshes: Vec<H3dSubmesh>,
    /// How many vertices the submeshes use: the highest index + 1 (no count is stored).
    pub vertices: u32,
    /// The box of the metadata's type-4 entry, if it has one.
    pub bounds: Option<H3dBox>,
    /// +0 high half, +4 byte 2, the reset list and its word count (+24, +28), +48 and the
    /// metadata dict's offset (+52), as (offset, word).
    pub raw: Vec<(u32, u32)>,
    /// Where a writer finds the mesh's parts in the file.
    pub places: H3dMeshPlaces,
}

/// Where a mesh's parts lie: main offsets, command-section offsets of command lists and of
/// their parameter words, and section-relative buffer offsets.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct H3dMeshPlaces {
    /// The 56-byte mesh item, in main.
    pub at: u32,
    /// The vertex-setup list (mesh +8, +12): its start in the command section and its words.
    pub list: (u32, u32),
    /// The command-section offset of the 0x203 word (the vertex buffer's offset); 0 without one.
    pub vertex_word: u32,
    /// The vertex buffer: its section (data or extended data) and its offset there.
    pub buffer: Option<(Section, u32)>,
    /// The 15 floats of the type-4 box (centre, axes, size), in main.
    pub box_at: Option<u32>,
    pub submeshes: Vec<H3dSubmeshPlaces>,
}

/// Where a submesh's parts lie.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct H3dSubmeshPlaces {
    /// The 52-byte submesh item, in main.
    pub at: u32,
    /// The index list (submesh +44, +48): its start in the command section and its words.
    pub list: Option<(u32, u32)>,
    /// One per draw, in the order of [`H3dSubmesh::draws`].
    pub draws: Vec<H3dDrawPlace>,
}

/// Where a draw's index buffer lies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct H3dDrawPlace {
    /// The command-section offset of the 0x227 word.
    pub address: u32,
    /// The index buffer's offset in the data.
    pub offset: u32,
    /// Bytes per index: 2 or 1.
    pub width: u8,
}

/// A mesh's box (survey §5.2, type-4 metadata): its centre, a 3×3 matrix whose columns are its
/// axes, and its size along them. 0x08 stores the matrix transposed (survey §13.7); `axes` is
/// always in 0x22's order, so a writer of 0x08 boxes must transpose it back.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct H3dBox {
    pub center: [f32; 3],
    /// Row-major, as 0x22 stores it (0x08's transposed back).
    pub axes: [f32; 9],
    pub size: [f32; 3],
}

impl H3dBox {
    /// How far `p` lies outside the box, relative to its largest size: 0 inside (the survey's
    /// measure: per axis |axis · (p − centre)| − size / 2).
    pub fn excess(&self, p: [f32; 3]) -> f32 {
        let q = [
            p[0] - self.center[0],
            p[1] - self.center[1],
            p[2] - self.center[2],
        ];
        let largest = self.size.iter().fold(0.0f32, |a, v| a.max(*v)) + 1e-9;
        (0..3)
            .map(|ax| {
                let a = [self.axes[ax], self.axes[ax + 3], self.axes[ax + 6]];
                let d = (a[0] * q[0] + a[1] * q[1] + a[2] * q[2]).abs() - self.size[ax] / 2.0;
                (d / largest).max(0.0)
            })
            .fold(0.0, f32::max)
    }
}

/// A submesh: a bone palette and the draws that use it.
#[derive(Debug, Clone, PartialEq)]
pub struct H3dSubmesh {
    /// 0: the whole submesh follows the first palette bone; 1: smooth skinning (positions in
    /// model space, weights); 2: rigid (positions in the space of their one bone).
    pub skinning: u16,
    /// Indices into the model's bones.
    pub bones: Vec<u16>,
    pub draws: Vec<H3dDraw>,
}

/// One draw: indices into the mesh's vertex buffer.
#[derive(Debug, Clone, PartialEq)]
pub struct H3dDraw {
    /// Register 0x25E bits 8–9: 0 triangles, 1 strip, 2 fan, 3 geometry-shader primitives.
    pub mode: u8,
    /// 16-bit indices (by the relocation flag of the buffer's address); 8-bit otherwise.
    pub wide: bool,
    pub indices: Vec<u32>,
}

/// How a mesh's vertices are stored.
#[derive(Debug, Clone, PartialEq)]
pub struct H3dVertexLayout {
    pub attributes: Vec<H3dAttribute>,
    /// Bytes per vertex (register 0x205 bits 16–23).
    pub stride: u32,
    /// Where vertex 0 starts in the BCH's body; None without a buffer.
    pub start: Option<u32>,
    /// The float uniforms c6, c7 and c8 in written order (w, z, y, x each): W0–W11.
    pub uniforms: [f32; 12],
}

/// One vertex attribute.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct H3dAttribute {
    /// The input register it feeds (v0–v15).
    pub input: u8,
    /// 0 byte, 1 unsigned byte, 2 short, 3 float.
    pub kind: u8,
    pub components: u8,
    pub source: Source,
}

/// Where an attribute's values come from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Source {
    /// At this byte offset in each vertex.
    Buffer(u32),
    /// One value for every vertex.
    Fixed([f32; 4]),
}

impl H3dVertexLayout {
    /// The attribute that feeds input register `input`.
    pub fn attribute(&self, input: u8) -> Option<&H3dAttribute> {
        self.attributes.iter().find(|a| a.input == input)
    }

    /// The raw (unscaled) value of `attribute` for vertex `vertex`, read from `body`; missing
    /// components are 0.
    pub fn get(&self, body: &[u8], attribute: &H3dAttribute, vertex: u32) -> Option<[f32; 4]> {
        let offset = match attribute.source {
            Source::Fixed(v) => return Some(v),
            Source::Buffer(offset) => offset,
        };
        let at = u64::from(self.start?) + u64::from(vertex) * u64::from(self.stride);
        let at = usize::try_from(at + u64::from(offset)).ok()?;
        let size = size_of(attribute.kind);
        let mut out = [0.0; 4];
        for (c, v) in out
            .iter_mut()
            .enumerate()
            .take(usize::from(attribute.components))
        {
            let p = at.checked_add(c * size)?;
            let b = body.get(p..p.checked_add(size)?)?;
            *v = match attribute.kind {
                0 => f32::from(b[0] as i8),
                1 => f32::from(b[0]),
                2 => f32::from(i16::from_le_bytes([b[0], b[1]])),
                _ => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            };
        }
        Some(out)
    }
}

fn size_of(kind: u8) -> usize {
    [1, 1, 2, 4][usize::from(kind & 3)]
}

/// A GPU 24-bit float (1 sign, 7 exponent, 16 mantissa bits) as an f32.
pub(crate) fn f24(v: u32) -> f32 {
    let v = v & 0xFF_FFFF;
    // exponent 0 (zero and what would be subnormal) is 0 on the GPU
    if v & 0x7F_0000 == 0 {
        return 0.0;
    }
    let sign = v >> 23;
    let exp = (v >> 16) & 0x7F;
    let mantissa = v & 0xFFFF;
    let bits = if exp == 0x7F {
        sign << 31 | 0xFF << 23 | mantissa << 7
    } else {
        sign << 31 | (exp + 127 - 63) << 23 | mantissa << 7
    };
    f32::from_bits(bits)
}

/// Four 24-bit floats packed into three words, w first (as the GPU takes fixed attributes and
/// 24-bit uniforms): (x, y, z, w).
fn unpack24(w: [u32; 3]) -> [f32; 4] {
    [
        f24(w[2]),
        f24((w[1] & 0xFFFF) << 8 | w[2] >> 24),
        f24((w[0] & 0xFF) << 16 | w[1] >> 16),
        f24(w[0] >> 8),
    ]
}

/// The models of a BCH, in the order of its model slot. The outer error says the slot cannot be
/// read at all; an inner one fails only that model.
pub fn models(bch: &Bch) -> Result<Vec<Result<H3dModel, H3dError>>, H3dError> {
    gate(bch, Slot::Models)?;
    let entries = bch.entries(Slot::Models)?;
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    let compat = bch.header().compat;
    let mut r = Reader {
        ctx: Ctx::new(bch),
        compat,
        layout: if compat == 0x04 { &OLD } else { &MODEL },
        params: crate::support(compat, Slot::Materials) == crate::Support::Read,
        budget: MAX_INDICES,
    };
    Ok(entries.iter().map(|e| r.model(e.offset)).collect())
}

/// Where a model item's fields lie from +104 on, and its `raw` ranges.
struct Layout {
    size: u32,
    bones: u32,
    bits: u32,
    name: u32,
    names: u32,
    raw: &'static [(u32, u32)],
}

const MODEL: Layout = Layout {
    size: 152,
    bones: 112,
    bits: 124,
    name: 132,
    names: 136,
    raw: &[(0, 52), (104, 112), (144, 152)],
};

/// 0x04: one 8-byte pair less from +104 (survey table 9); what lies past +136 is not known.
const OLD: Layout = Layout {
    size: 136,
    bones: 104,
    bits: 116,
    name: 124,
    names: 128,
    raw: &[(0, 52), (72, 104)],
};

/// One read of a file's models.
struct Reader<'a> {
    ctx: Ctx<'a>,
    compat: u8,
    layout: &'static Layout,
    /// Whether the model materials' parameters are read.
    params: bool,
    /// The indices left to unpack ([`MAX_INDICES`]).
    budget: u64,
}

fn bad(what: &'static str, why: impl Into<String>) -> H3dError {
    H3dError::format(what, why)
}

impl Reader<'_> {
    fn model(&mut self, at: u32) -> Result<H3dModel, H3dError> {
        let l = self.layout;
        let (compat, params) = (self.compat, self.params);
        let budget = &mut self.budget;
        let ctx = &mut self.ctx;
        ctx.item(at, l.size, "model")?;
        let name = ctx
            .name(at + l.name)?
            .ok_or_else(|| bad("model", "it has no name"))?;
        let raw = items::raw(ctx, at, l.raw)?;
        // model materials
        let count = ctx.word(at + 56)?;
        let mut materials = Vec::new();
        if count > 0 {
            let base = ctx
                .offset(at + 52)?
                .ok_or_else(|| bad("model", "its materials have no offset"))?;
            let size = material::size(compat);
            ctx.array(base, count, size, "model materials")?;
            for i in 0..count {
                materials.push(material::read(ctx, compat, base + size * i, params)?);
            }
        }
        // the visibility bits and their names
        let bits = ctx.word(at + l.bits + 4)?;
        let mut visibility = Vec::new();
        if let Some(tree) = ctx.offset(at + l.names + 4)? {
            let names = ctx.word(at + l.names)?;
            ctx.array(tree, names.saturating_add(1), 12, "visibility names")?;
            for i in 1..=names {
                let name = ctx
                    .name(tree + 12 * i + 8)?
                    .ok_or_else(|| bad("visibility names", "a name is missing"))?;
                visibility.push(name);
            }
        }
        // bones (100 bytes each)
        let count = ctx.word(at + l.bones + 4)?;
        let mut bones = Vec::new();
        if count > 0 {
            let base = ctx
                .offset(at + l.bones)?
                .ok_or_else(|| bad("model", "its bones have no offset"))?;
            ctx.array(base, count, 100, "bones")?;
            for i in 0..count {
                bones.push(skeleton::bone(ctx, base + 100 * i, i)?);
            }
        }
        // meshes (56 bytes each)
        let count = ctx.word(at + 68)?;
        let mut meshes = Vec::new();
        if count > 0 {
            let base = ctx
                .offset(at + 64)?
                .ok_or_else(|| bad("model", "its meshes have no offset"))?;
            ctx.array(base, count, 56, "meshes")?;
            for i in 0..count {
                let m = mesh(ctx, compat, base + 56 * i, at, budget)?;
                if usize::from(m.material) >= materials.len() {
                    return Err(bad("mesh", "its material index is past the materials"));
                }
                // 0xFFFF is kept as stored in 0x07: its meaning is `raw` (60 0x07 meshes hold
                // it); no other version was seen with it
                let raw = compat == 0x07 && m.visibility == NO_BIT;
                if !raw && u32::from(m.visibility) >= bits.max(1) {
                    return Err(bad(
                        "mesh",
                        format!(
                            "its visibility bit {} is past the bit set of {bits}",
                            m.visibility
                        ),
                    ));
                }
                for sub in &m.submeshes {
                    if sub.bones.iter().any(|&b| usize::from(b) >= bones.len()) {
                        return Err(bad("submesh", "a bone index is past the bones"));
                    }
                }
                meshes.push(m);
            }
        }
        // what a set bit means is proven for 0x22 alone (survey §12.1)
        let (bit_set, bits) = if compat != 0x22 {
            (None, Vec::new())
        } else {
            bit_set(ctx, at + l.bits, bits)?
        };
        Ok(H3dModel {
            name,
            materials,
            meshes,
            bones,
            visibility,
            bits,
            bit_set,
            raw,
        })
    }
}

/// The bit set whose offset is at `at` and whose count is `n`: its place and bits, or none
/// where it has no offset or does not lie in main.
fn bit_set(ctx: &Ctx, at: u32, n: u32) -> Result<(Option<u32>, Vec<bool>), H3dError> {
    let Some(set) = ctx.offset(at)? else {
        return Ok((None, Vec::new()));
    };
    if n == 0 || ctx.item(set, 4 * n.div_ceil(32), "bit set").is_err() {
        return Ok((None, Vec::new()));
    }
    let mut bits = Vec::with_capacity(n as usize);
    for k in 0..n {
        bits.push(ctx.word(set + 4 * (k / 32))? >> (k % 32) & 1 == 1);
    }
    Ok((Some(set), bits))
}

impl H3dModel {
    /// Whether `mesh` is drawn at load by its visibility bit; None where it names no bit read.
    pub fn shown(&self, mesh: &H3dMesh) -> Option<bool> {
        self.bits.get(usize::from(mesh.visibility)).copied()
    }
}

fn mesh(
    ctx: &mut Ctx,
    compat: u8,
    at: u32,
    model: u32,
    budget: &mut u64,
) -> Result<H3dMesh, H3dError> {
    ctx.take(at, "mesh")?;
    if ctx.offset(at + 44)? != Some(model) {
        return Err(bad("mesh", "it does not point back to its model"));
    }
    let layer = ctx.byte(at + 7)?;
    if layer > 3 {
        return Err(bad("mesh", format!("layer {layer}")));
    }
    let list = ctx
        .list(at + 8)?
        .ok_or_else(|| bad("mesh", "it has no vertex list"))?;
    let layout = layout(ctx, compat, &list)?;
    let mut places = H3dMeshPlaces {
        at,
        list: (ctx.word(at + 8)?, ctx.word(at + 12)?),
        ..H3dMeshPlaces::default()
    };
    if let Some(w) = list.iter().find(|w| w.register == 0x203) {
        places.vertex_word = w.at;
        places.buffer = buffer_of(ctx, compat, &list).ok();
    }
    // submeshes (52 bytes each)
    let count = ctx.word(at + 20)?;
    let mut submeshes = Vec::new();
    if count > 0 {
        let base = ctx
            .offset(at + 16)?
            .ok_or_else(|| bad("mesh", "its submeshes have no offset"))?;
        ctx.array(base, count, 52, "submeshes")?;
        for i in 0..count {
            let (sub, place) = submesh(ctx, compat, base + 52 * i, budget)?;
            submeshes.push(sub);
            places.submeshes.push(place);
        }
    }
    let highest = submeshes
        .iter()
        .flat_map(|s| &s.draws)
        .flat_map(|d| d.indices.iter().copied())
        .max();
    let vertices = highest.map_or(0, |h| h + 1);
    let buffered = layout
        .attributes
        .iter()
        .any(|a| matches!(a.source, Source::Buffer(_)));
    if vertices > 0 && buffered {
        let (section, offset) = buffer_of(ctx, compat, &list)?;
        let end = u64::from(offset) + u64::from(vertices) * u64::from(layout.stride);
        if layout.stride == 0 || end > u64::from(ctx.limit(section, offset)) {
            return Err(bad(
                "vertex buffer",
                format!("{vertices} vertices run past the next data address"),
            ));
        }
    }
    if vertices > 0 && layout.uniforms.iter().any(|w| w.is_nan()) {
        return Err(bad("vertex list", "it uploads no uniforms c6–c8"));
    }
    Ok(H3dMesh {
        material: ctx.half(at)?,
        visibility: ctx.half(at + 4)?,
        layer,
        center: ctx.floats(at + 32)?,
        layout,
        submeshes,
        vertices,
        bounds: match ctx.offset(at + 52)? {
            Some(dict) => bounds(ctx, compat, dict)?.map(|(b, values)| {
                places.box_at = Some(values);
                b
            }),
            None => None,
        },
        raw: vec![
            (2, u32::from(ctx.half(at + 2)?)),
            (6, u32::from(ctx.byte(at + 6)?)),
            (24, ctx.word(at + 24)?),
            (28, ctx.word(at + 28)?),
            (48, ctx.word(at + 48)?),
            (52, ctx.word(at + 52)?),
        ],
        places,
    })
}

/// The type-4 entry of a mesh's metadata dict (survey §5.2): an offset to 12-byte entries, their
/// count and a name tree; each entry a name, a u16 type, a u16 count and an offset to its values.
/// 0x08 stores the axis matrix transposed (survey §13.7): it is read back into 0x22's order.
fn bounds(ctx: &Ctx, compat: u8, dict: u32) -> Result<Option<(H3dBox, u32)>, H3dError> {
    ctx.item(dict, 12, "mesh metadata")?;
    let count = ctx.word(dict + 4)?;
    if count == 0 {
        return Ok(None);
    }
    let entries = ctx
        .offset(dict)?
        .ok_or_else(|| bad("mesh metadata", "its entries have no offset"))?;
    ctx.array(entries, count, 12, "mesh metadata")?;
    for i in 0..count {
        let e = entries + 12 * i;
        if ctx.half(e + 4)? != 4 {
            continue;
        }
        let values = ctx
            .offset(e + 8)?
            .ok_or_else(|| bad("mesh box", "its values have no offset"))?;
        ctx.item(values, 60, "mesh box")?;
        let stored: [f32; 9] = ctx.floats(values + 12)?;
        let axes = if compat == 0x08 {
            std::array::from_fn(|i| stored[(i % 3) * 3 + i / 3])
        } else {
            stored
        };
        return Ok(Some((
            H3dBox {
                center: ctx.floats(values)?,
                axes,
                size: ctx.floats(values + 48)?,
            },
            values,
        )));
    }
    Ok(None)
}

/// The section and offset of the vertex buffer the list's 0x203 sets.
fn buffer_of(ctx: &Ctx, compat: u8, list: &[Write]) -> Result<(Section, u32), H3dError> {
    let w = list
        .iter()
        .find(|w| w.register == 0x203)
        .ok_or_else(|| bad("vertex list", "it sets no buffer"))?;
    let section = match ctx.gpu_flag(w.at).and_then(|f| mesh_address(compat, f)) {
        Some(MeshAddress::Vertices(section)) => section,
        _ => {
            return Err(bad(
                "vertex list",
                "its buffer is not relocated as vertices",
            ));
        }
    };
    Ok((section, w.value))
}

/// The attributes, buffer and uniforms a vertex-setup list sets.
fn layout(ctx: &Ctx, compat: u8, list: &[Write]) -> Result<H3dVertexLayout, H3dError> {
    let mut out = vertex_layout(list.iter().map(|w| (w.register, w.value)))?;
    out.start = match buffer_of(ctx, compat, list) {
        Ok((section, offset)) => Some(ctx.base(section).saturating_add(offset)),
        Err(_) => None,
    };
    Ok(out)
}

/// The attributes and uniforms that these register writes, in their order, set; where the
/// buffer starts is the caller's to say. Other formats of the same GPU share it.
pub fn vertex_layout(
    writes: impl IntoIterator<Item = (u16, u32)>,
) -> Result<H3dVertexLayout, H3dError> {
    let mut regs = [0u32; 0x300];
    let mut fixed: [Option<[f32; 4]>; 12] = [None; 12];
    let mut uniforms = [f32::NAN; 12];
    let (mut fixed_at, mut fixed_words) = (0usize, Vec::new());
    let (mut uniform_at, mut uniform_f32, mut uniform_words) = (0u32, true, Vec::new());
    for (register, value) in writes {
        if let Some(slot) = regs.get_mut(usize::from(register)) {
            *slot = value;
        }
        match register {
            0x232 => {
                fixed_at = (value & 0xF) as usize;
                fixed_words.clear();
            }
            0x233..=0x235 => {
                fixed_words.push(value);
                if fixed_words.len() == 3 {
                    if let Some(slot) = fixed.get_mut(fixed_at) {
                        *slot = Some(unpack24([fixed_words[0], fixed_words[1], fixed_words[2]]));
                    }
                    fixed_words.clear();
                }
            }
            0x2C0 => {
                uniform_at = value & 0xFF;
                uniform_f32 = value >> 31 == 1;
                uniform_words.clear();
            }
            0x2C1..=0x2C8 => {
                uniform_words.push(value);
                let full = if uniform_f32 { 4 } else { 3 };
                if uniform_words.len() == full {
                    // written w, z, y, x
                    let v = if uniform_f32 {
                        let f = |i: usize| f32::from_bits(uniform_words[i]);
                        [f(3), f(2), f(1), f(0)]
                    } else {
                        unpack24([uniform_words[0], uniform_words[1], uniform_words[2]])
                    };
                    if (6..=8).contains(&uniform_at) {
                        let base = 4 * (uniform_at - 6) as usize;
                        uniforms[base..base + 4].copy_from_slice(&[v[3], v[2], v[1], v[0]]);
                    }
                    uniform_words.clear();
                    uniform_at += 1;
                }
            }
            _ => {}
        }
    }
    let formats = u64::from(regs[0x201]) | u64::from(regs[0x202] & 0xFFFF) << 32;
    let count = (regs[0x202] >> 28) as usize + 1;
    let mask = (regs[0x202] >> 16) & 0xFFF;
    let permutation = u64::from(regs[0x2BB]) | u64::from(regs[0x2BC]) << 32;
    let order = u64::from(regs[0x204]) | u64::from(regs[0x205] & 0xFFFF) << 32;
    let stride = (regs[0x205] >> 16) & 0xFF;
    let components = (regs[0x205] >> 28) as usize;
    // each component of buffer 0: an attribute, aligned to its element size, or padding
    let mut offsets: [Option<u32>; 12] = [None; 12];
    let mut at = 0u32;
    for k in 0..components {
        let c = ((order >> (4 * k)) & 0xF) as usize;
        if c >= 12 {
            at += 4 * (c as u32 - 11);
            continue;
        }
        let format = ((formats >> (4 * c)) & 0xF) as u8;
        let size = size_of(format) as u32;
        at = at.next_multiple_of(size);
        offsets[c] = Some(at);
        at += size * (u32::from(format >> 2) + 1);
    }
    if at > stride {
        return Err(bad(
            "vertex list",
            format!("its components take {at} bytes of a {stride}-byte vertex"),
        ));
    }
    let mut attributes = Vec::with_capacity(count);
    for (i, &offset) in offsets.iter().enumerate().take(count) {
        let format = ((formats >> (4 * i)) & 0xF) as u8;
        let source = if mask >> i & 1 == 1 {
            Source::Fixed(fixed[i].unwrap_or([0.0; 4]))
        } else {
            match offset {
                Some(o) => Source::Buffer(o),
                None => continue,
            }
        };
        attributes.push(H3dAttribute {
            input: ((permutation >> (4 * i)) & 0xF) as u8,
            kind: format & 3,
            components: (format >> 2) + 1,
            source,
        });
    }
    Ok(H3dVertexLayout {
        attributes,
        stride,
        start: None,
        uniforms,
    })
}

fn submesh(
    ctx: &mut Ctx,
    compat: u8,
    at: u32,
    budget: &mut u64,
) -> Result<(H3dSubmesh, H3dSubmeshPlaces), H3dError> {
    ctx.take(at, "submesh")?;
    let skinning = ctx.half(at)?;
    let n = ctx.half(at + 2)?;
    if n > 20 {
        return Err(bad("submesh", format!("{n} bones")));
    }
    let bones = (0..u32::from(n))
        .map(|i| ctx.half(at + 4 + 2 * i))
        .collect::<Result<Vec<_>, _>>()?;
    let mut draws = Vec::new();
    let mut places = H3dSubmeshPlaces {
        at,
        ..H3dSubmeshPlaces::default()
    };
    if let Some(list) = ctx.list(at + 44)? {
        places.list = Some((ctx.word(at + 44)?, ctx.word(at + 48)?));
        let (mut address, mut count, mut mode) = (None, 0u32, 0u8);
        let mut drawn = false;
        for w in list.iter() {
            match w.register {
                0x227 => address = Some(*w),
                0x228 => count = w.value,
                0x25E => mode = ((w.value >> 8) & 3) as u8,
                0x22F => {
                    if let Some(a) = address {
                        let (d, place) = draw(ctx, compat, a, count, mode, budget)?;
                        draws.push(d);
                        places.draws.push(place);
                        drawn = true;
                    }
                }
                _ => {}
            }
        }
        if !drawn && let Some(a) = address {
            let (d, place) = draw(ctx, compat, a, count, mode, budget)?;
            draws.push(d);
            places.draws.push(place);
        }
    }
    Ok((
        H3dSubmesh {
            skinning,
            bones,
            draws,
        },
        places,
    ))
}

fn draw(
    ctx: &Ctx,
    compat: u8,
    address: Write,
    count: u32,
    mode: u8,
    budget: &mut u64,
) -> Result<(H3dDraw, H3dDrawPlace), H3dError> {
    let width = match ctx
        .gpu_flag(address.at)
        .and_then(|f| mesh_address(compat, f))
    {
        Some(MeshAddress::Indices(width)) => u64::from(width),
        _ => return Err(bad("index list", "its buffer is not relocated as indices")),
    };
    let offset = address.value;
    let end = u64::from(offset) + u64::from(count) * width;
    if end > u64::from(ctx.limit(Section::Data, offset)) {
        return Err(bad(
            "index buffer",
            format!("{count} indices run past the next data address"),
        ));
    }
    *budget = budget
        .checked_sub(u64::from(count))
        .ok_or_else(|| bad("index buffer", "the file's indices add up to too many"))?;
    let start = (ctx.base(Section::Data) as usize).saturating_add(offset as usize);
    let bytes = ctx
        .body
        .get(start..start.saturating_add((end - u64::from(offset)) as usize))
        .ok_or_else(|| bad("index buffer", "it runs past the file"))?;
    let indices = if width == 2 {
        bytes
            .chunks_exact(2)
            .map(|c| u32::from(u16::from_le_bytes([c[0], c[1]])))
            .collect()
    } else {
        bytes.iter().map(|&b| u32::from(b)).collect()
    };
    Ok((
        H3dDraw {
            mode,
            wide: width == 2,
            indices,
        },
        H3dDrawPlace {
            address: address.at,
            offset,
            width: width as u8,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f24_round_trips_through_the_fixture_encoder() {
        for v in [0.0f32, 1.0, -2.5, 0.25, 1.0 / 256.0, 1000.0] {
            assert_eq!(f24(crate::testing::f24(v)), v);
        }
    }

    #[test]
    fn a_24_bit_float_with_exponent_0_is_0() {
        assert_eq!(f24(0x00_0001), 0.0);
        assert_eq!(f24(0x80_FFFF), 0.0);
        // the smallest normal one is not
        assert_eq!(f24(0x01_0000), f32::from_bits((1 + 127 - 63) << 23));
    }

    #[test]
    fn the_bit_set_and_the_writer_places_read() {
        use crate::testing::{self, scene};
        for compat in [0x07u8, 0x08, 0x20, 0x21, 0x22, 0x04] {
            let mut s = testing::model_scene();
            s.models[0].hidden = vec![1];
            let b = scene(compat, 15, &[("tex", 8, 8, 0, 1)], &s);
            let bch = Bch::parse(&b).unwrap();
            let m = models(&bch).unwrap().remove(0).unwrap();
            let main = bch.span(Section::Main).offset as usize;
            if compat == 0x22 {
                assert_eq!(m.bits, [true, false], "{compat:#x}");
                assert_eq!(m.shown(&m.meshes[0]), Some(false), "mesh 0 is on bit 1");
                assert_eq!(m.shown(&m.meshes[1]), Some(true));
                let set = main + m.bit_set.unwrap() as usize;
                assert_eq!(b[set], 0b01);
            } else {
                // the meaning of the bits is proven for 0x22 alone (survey §12.1)
                assert!(m.bits.is_empty() && m.bit_set.is_none(), "{compat:#x}");
                assert_eq!(m.shown(&m.meshes[0]), None);
            }
            if compat == 0x04 {
                continue;
            }
            let p = m.materials[0].params.as_ref().unwrap();
            let at = main + p.at as usize;
            assert_eq!(
                crate::header::u32_at(&b, at + 96),
                p.colors.map(|c| c[2]),
                "the diffuse word"
            );
            let (list, words) = p.list;
            let commands = bch.span(Section::Commands).offset as usize;
            let found =
                crate::command_words(&b, commands + list as usize, words as usize, 0xC3).unwrap();
            assert_eq!(found.len(), 1, "{compat:#x}");
            assert_eq!(
                crate::header::u32_at(&b, found[0].at),
                Some(p.stages[0].constant)
            );
        }
    }
}
