//! The models of Pokémon Sun, Moon, Ultra Sun and Ultra Moon: one model a file, its fragment
//! shaders and textures in files of their own beside it.
//!
//! A version (u32), how many sections (u32), then the sections: a name (8 bytes), its length and
//! a filler (u32 each), its bytes. The first, `gfmodel`, names the shaders, textures and light
//! tables, materials and meshes (a hash and 64 bytes each), then holds the box, a matrix, a block
//! some map pieces have, the bones and the light tables. One `material` section a material and
//! one `mesh` section a mesh follow, in the order of the names.
//!
//! What the GPU is set to lies in there as its own command lists: the vertex layout of each part
//! of a mesh, and of a material the depth, blend and texture settings. The combiner stages are not
//! among them: those are the `shader` file's the material names, with the material's own six
//! constants in place of the stages'. Bones name their parents; vertices stand in the model's
//! space, also those of a part that hangs on one bone.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use citrustool_h3d as h3d;

use crate::ModelError;
use crate::bch::{display_stages, rgba, stage};
use crate::cgfx::{self, Lut};
use crate::export::invert;
use crate::scene::{
    Billboard, Blend, Bone, Cull, Factor, LightTable, LightTables, MapRole, Material, Mesh, Model,
    Source, Stage, TextureMap,
};

const WHAT: &str = "GF model";
/// The versions that read, as the files state them (they look like dates).
const VERSIONS: [u32; 3] = [0x1512_2117, 0x1511_1314, 0x1511_2017];
/// Where the first section's bytes start.
const START: usize = 0x20;
/// What a write of one says.
pub const ONLY_READ: &str = "the models of Pokémon Sun to Ultra Moon are only read";
/// How many first bytes [`is_model`] needs.
pub const TELLS: usize = 0x18;
/// More sections than this are no model's (the games have some hundred).
const MAX_SECTIONS: u32 = 0x4000;
/// A name in a table of names.
const NAME: usize = 64;
/// What a vertex names instead of a bone when it hangs on none.
const NO_BONE: f32 = 255.0;
/// The words of one light table.
const TABLE: usize = 256;
/// What the hash of a name starts from, and what it multiplies by.
const HASH: u32 = 0x0100_0193;
/// Where a shader says how long its command list is, which kind of shader it is (1 a fragment
/// shader), and where the list lies.
const SHADER_LEN: usize = 0x70;
const SHADER_KIND: usize = 0x74;
const SHADER_LIST: usize = 0xC0;

fn bad(why: impl Into<String>) -> ModelError {
    ModelError::format(WHAT, why)
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// Whether something that starts as `head` is a GF model, of whatever version.
pub fn is_model(head: &[u8]) -> bool {
    head.get(0x10..TELLS) == Some(b"gfmodel\0")
        && u32_at(head, 4).is_some_and(|n| (1..=MAX_SECTIONS).contains(&n))
}

/// Whether the GF model that starts as `head` is of a version that reads.
pub fn reads(head: &[u8]) -> bool {
    is_model(head) && u32_at(head, 0).is_some_and(|v| VERSIONS.contains(&v))
}

/// Whether something that starts as `head` is a GF shader (a fragment shader or a vertex one).
pub fn is_shader(head: &[u8]) -> bool {
    head.get(0x10..TELLS) == Some(b"shader\0\0")
}

/// The name of the fragment shader that starts as `head` (0x78 bytes tell); `None` for a vertex
/// shader and anything else.
pub fn fragment_shader(head: &[u8]) -> Option<String> {
    if !is_shader(head) || u32_at(head, SHADER_KIND)? != 1 {
        return None;
    }
    head.get(START..START + NAME).map(text)
}

/// A name in a field that zeros fill up.
fn text(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

/// Reads on from a place in some bytes.
struct Cut<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Cut<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], ModelError> {
        let end = self.at.checked_add(n);
        let out = end.and_then(|end| self.b.get(self.at..end));
        self.at = end.unwrap_or(self.at);
        out.ok_or_else(|| bad("it ends early"))
    }

    fn u8(&mut self) -> Result<u8, ModelError> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, ModelError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().expect("four")))
    }

    fn len(&mut self) -> Result<usize, ModelError> {
        Ok(self.u32()? as usize)
    }

    fn floats<const N: usize>(&mut self) -> Result<[f32; N], ModelError> {
        let b = self.take(4 * N)?;
        let out = std::array::from_fn(|i| {
            f32::from_le_bytes(b[4 * i..4 * i + 4].try_into().expect("four"))
        });
        if out.iter().any(|v: &f32| !v.is_finite()) {
            return Err(bad("a number that is none"));
        }
        Ok(out)
    }

    /// A length (u8) and a name.
    fn name(&mut self) -> Result<String, ModelError> {
        let n = usize::from(self.u8()?);
        Ok(text(self.take(n)?))
    }

    /// A name after its hash.
    fn hashed(&mut self) -> Result<String, ModelError> {
        self.u32()?;
        self.name()
    }

    /// `n` bytes of a command list as the registers they set.
    fn commands(&mut self, n: usize) -> Result<Vec<(u16, u32)>, ModelError> {
        let b = self.take(n)?;
        let words: Vec<u32> = (b.chunks_exact(4))
            .map(|w| u32::from_le_bytes(w.try_into().expect("four")))
            .collect();
        Ok(cgfx::registers(&words))
    }

    fn align(&mut self, step: usize) {
        self.at = self.at.next_multiple_of(step);
    }
}

/// A section: its name and its bytes.
type Section<'a> = (&'a [u8], &'a [u8]);

/// The sections of a model.
fn sections(b: &[u8]) -> Result<Vec<Section<'_>>, ModelError> {
    if !is_model(b) {
        return Err(bad("no GF model header"));
    }
    let version = u32_at(b, 0).unwrap_or(0);
    if !VERSIONS.contains(&version) {
        return Err(bad(format!("version {version:08x} is not read yet")));
    }
    let mut cut = Cut { b, at: 0x10 };
    let mut out = Vec::new();
    for _ in 0..u32_at(b, 4).unwrap_or(0) {
        let name = cut.take(8)?;
        let len = cut.len()?;
        cut.u32()?;
        out.push((name, cut.take(len)?));
    }
    Ok(out)
}

/// Each section of the model `b` by its kind and its own name, with its place and length.
pub fn places(b: &[u8]) -> Option<Vec<(String, usize, usize)>> {
    let mut at = START;
    let sections = sections(b).ok()?.into_iter().map(|(kind, bytes)| {
        let mut name = text(kind);
        let mut cut = Cut { b: bytes, at: 4 };
        let own = match name.as_str() {
            "material" => cut.name().ok(),
            "mesh" => cut.take(NAME).ok().map(text),
            _ => None,
        };
        if let Some(own) = own {
            name = format!("{name} {own}");
        }
        let place = (name, at, bytes.len());
        at += bytes.len() + 0x10;
        place
    });
    Some(sections.collect())
}

/// The first section of a model.
struct Head {
    /// What the light tables are called ([`stem`]), by the hash of the name the file has.
    tables: HashMap<u32, String>,
    materials: Vec<String>,
    meshes: Vec<String>,
    bones: Vec<Bone>,
    /// The hash of each light table's name, and its words.
    luts: Vec<(u32, Vec<u32>)>,
}

fn head(b: &[u8]) -> Result<Head, ModelError> {
    let mut cut = Cut { b, at: 0 };
    let mut names = || -> Result<Vec<String>, ModelError> {
        let n = cut.len()?;
        // each takes 68 bytes, so the bytes bound how many there are
        let mut out = Vec::new();
        for _ in 0..n {
            cut.u32()?;
            out.push(text(cut.take(NAME)?));
        }
        Ok(out)
    };
    let (_, textures, materials, meshes) = (names()?, names()?, names()?, names()?);
    let mut tables = HashMap::new();
    for name in &textures {
        let known = tables.entry(hash(name));
        known.or_insert_with(|| stem(name).to_string());
    }
    // the box and a matrix: the vertices already stand where the model does
    cut.take(4 * (8 + 16))?;
    let (block, tail) = (cut.len()?, cut.len()?);
    cut.take(8)?;
    cut.take(block)?;
    cut.take(tail)?;
    let n = cut.len()?;
    cut.take(12)?;
    if n > cgfx::MAX_BONES {
        return Err(bad("too many bones"));
    }
    let mut bones: Vec<Bone> = Vec::new();
    for _ in 0..n {
        let (name, parent) = (cut.name()?, cut.name()?);
        let flags = u32::from(cut.u8()?);
        let [sx, sy, sz, rx, ry, rz, tx, ty, tz] = cut.floats()?;
        bones.push(Bone {
            parent: bones.iter().position(|b| b.name == parent),
            name,
            scale: [sx, sy, sz],
            rotation: [rx, ry, rz],
            translation: [tx, ty, tz],
            world: [[0.0; 4]; 3],
            inverse: [[0.0; 4]; 3],
            // no field says so; rest poses that stretch one limb after another read this way
            compensate: true,
            flags,
            billboard: Billboard::Off,
        });
    }
    let worlds = cgfx::world_matrices(&bones).ok_or_else(|| bad("its bones form a loop"))?;
    for (bone, world) in bones.iter_mut().zip(worlds) {
        bone.inverse = invert(&world);
        bone.world = world;
    }
    cut.align(16);
    let (n, len) = (cut.len()?, cut.len()?);
    cut.take(8)?;
    let mut luts = Vec::new();
    for _ in 0..n {
        let hash = cut.u32()?;
        cut.take(12)?;
        let list = cut.commands(len)?;
        let words = (list.into_iter())
            .filter(|(register, _)| register & 0xFFF8 == 0x1C8)
            .map(|(_, word)| word);
        luts.push((hash, words.take(TABLE).collect()));
    }
    Ok(Head {
        tables,
        materials,
        meshes,
        bones,
        luts,
    })
}

/// The hash the materials name a light table by.
pub fn hash(name: &str) -> u32 {
    name.bytes()
        .fold(HASH, |h, c| h.wrapping_mul(HASH) ^ u32::from(c))
}

/// A name as textures go by it: without the `.tga` of the picture it was made from.
fn stem(name: &str) -> &str {
    match name.strip_suffix(".tga") {
        Some(stem) if !stem.is_empty() => stem,
        _ => name,
    }
}

/// What the light table with this hash is called: its name where the model lists it.
fn table_name(tables: &HashMap<u32, String>, wanted: u32) -> String {
    (tables.get(&wanted)).map_or_else(|| format!("{wanted:08x}"), String::clone)
}

/// The light tables of a model.
pub fn luts(b: &[u8]) -> Result<Vec<(String, Lut)>, ModelError> {
    let sections = sections(b)?;
    let head = head(sections[0].1)?;
    Ok((head.luts.iter())
        .filter(|(_, words)| words.len() == TABLE)
        // the materials take every table two-sided (register 0x1D0)
        .map(|(hash, words)| (table_name(&head.tables, *hash), Lut::of_words(false, words)))
        .collect())
}

/// The combiner stages a GF shader sets.
#[derive(Debug, Clone, PartialEq)]
pub struct Shader {
    pub name: String,
    pub stages: [Stage; 6],
    pub buffer_color: [f32; 4],
}

/// The fragment shader in the file `b`; `None` for a vertex shader and anything else.
pub fn shader(b: &[u8]) -> Option<Shader> {
    let name = fragment_shader(b)?;
    let len = u32_at(b, SHADER_LEN)? as usize;
    let mut cut = Cut { b, at: SHADER_LIST };
    let list = cut.commands(len).ok()?;
    let value = |register: u16| last(&list, register).unwrap_or(0);
    Some(Shader {
        name,
        stages: std::array::from_fn(|s| {
            let first = [0xC0, 0xC8, 0xD0, 0xD8, 0xF0, 0xF8][s];
            let words = std::array::from_fn(|k| value(first + k as u16));
            stage(words, s, value(0xE0))
        }),
        buffer_color: rgba(value(0xFD)),
    })
}

fn last(list: &[(u16, u32)], register: u16) -> Option<u32> {
    (list.iter().rev())
        .find(|(r, _)| *r == register)
        .map(|(_, v)| *v)
}

/// The vertex program's numbers a command list sets, 32 bits each: (x, y, z, w) by place.
fn numbers(list: &[(u16, u32)]) -> BTreeMap<u32, [f32; 4]> {
    let mut out = BTreeMap::new();
    let (mut place, mut row) = (None, Vec::with_capacity(4));
    for &(register, value) in list {
        match register {
            0x2C0 => {
                place = (value >> 31 == 1).then_some(value & 0xFF);
                row.clear();
            }
            0x2C1..=0x2C8 => {
                let Some(at) = place else { continue };
                row.push(f32::from_bits(value));
                if let [w, z, y, x] = row[..] {
                    out.insert(at, [x, y, z, w]);
                    row.clear();
                    place = Some(at + 1);
                }
            }
            _ => {}
        }
    }
    out
}

/// A material as its section has it, and which fragment shader it wants.
struct Read {
    material: Material,
    shader: String,
    /// Which constant each stage takes, and the constants.
    choice: [u8; 6],
    constants: [[f32; 4]; 6],
    priority: u32,
}

fn material(b: &[u8], tables: &HashMap<u32, String>) -> Result<Read, ModelError> {
    let mut cut = Cut { b, at: 0 };
    let name = cut.hashed()?;
    cut.hashed()?;
    cut.hashed()?;
    let shader = cut.hashed()?;
    let reflection = [cut.u32()?, cut.u32()?, cut.u32()?];
    cut.u32()?;
    let bump = cut.u8()?;
    let choice: [u8; 6] = cut.take(6)?.try_into().expect("six");
    cut.u8()?;
    let mut colors = [[0.0; 4]; 12];
    for c in &mut colors {
        *c = rgba(cut.u32()?);
    }
    // how the game draws edges and rims: its own vertex programs' business
    cut.take(24 * 4)?;
    let count = cut.len()?;
    if count > 3 {
        return Err(bad(format!("{name}: {count} textures")));
    }
    let mut maps = Vec::new();
    for _ in 0..count {
        let texture = stem(&cut.hashed()?).to_string();
        let (unit, mapping) = (cut.u8()?, cut.u8()?);
        let [su, sv, rotation, tu, tv] = cut.floats()?;
        let [wrap_u, wrap_v, mag, min] = [cut.u32()?, cut.u32()?, cut.u32()?, cut.u32()?];
        // how much larger a level it takes than the size on screen asks for
        cut.take(4)?;
        maps.push((
            usize::from(unit),
            TextureMap {
                texture,
                role: MapRole::Base,
                mapping: cgfx::mapping(u32::from(mapping)),
                uv_set: usize::from(unit).min(2),
                coordinate: usize::from(unit).min(2),
                scale: [su, sv],
                rotation,
                translation: [tu, tv],
                transform_style: TextureMap::GAME_FREAK,
                matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                wrap_u: cgfx::wrap(wrap_u),
                wrap_v: cgfx::wrap(wrap_v),
                linear_mag: mag == 1,
                linear_min: min >= 3,
                linear_mip: matches!(min, 2 | 5),
            },
        ));
    }
    cut.align(16);
    let len = cut.len()?;
    let priority = cut.u32()?;
    cut.u32()?;
    let layer = cut.u32()?;
    cut.take(16)?;
    let list = cut.commands(len)?;
    let reg = |r: u16| last(&list, r);
    let numbers = numbers(&list);
    let units = reg(0x080).unwrap_or(0);
    let sources = numbers.get(&0).copied().unwrap_or([0.0, 1.0, 2.0, 0.0]);
    let mut out = Material {
        name,
        emission: colors[9],
        ambient: colors[10],
        diffuse: colors[11],
        specular: colors[6],
        specular2: colors[7],
        ..Material::default()
    };
    // the games leave these at 0 and draw the models whole
    out.diffuse[3] = 1.0;
    for (unit, mut map) in maps {
        if unit > 2 {
            return Err(bad(format!("{}: texture unit {unit}", out.name)));
        }
        // unit 2 takes coordinate 1 when register 0x080 bit 13 says so
        let c = if unit == 2 && units & (1 << 13) != 0 {
            1
        } else {
            unit
        };
        map.coordinate = c;
        if let Some(set) = [0.0, 1.0, 2.0].iter().position(|n| *n == sources[c]) {
            map.uv_set = set;
        }
        let row = |k: u32| numbers.get(&(1 + 3 * c as u32 + k)).copied();
        map.matrix = match (row(0), row(1)) {
            (Some(u), Some(v)) => [[u[0], u[1], u[3]], [v[0], v[1], v[3]]],
            _ => map.computed_matrix(),
        };
        out.maps[unit] = Some(map);
    }
    let inputs = reg(0x1D1).unwrap_or(0);
    let scales = reg(0x1D2).unwrap_or(0);
    out.tables = LightTables {
        reflection: std::array::from_fn(|i| {
            // red, green and blue lie at the top, downwards
            let shift = 24 - 4 * i;
            (reflection[i] != 0).then(|| LightTable {
                key: table_name(tables, reflection[i]),
                input: (inputs >> shift & 7) as u8,
                scale: cgfx::table_scale(scales >> shift),
            })
        }),
        ..LightTables::default()
    };
    out.blend = Blend {
        enabled: reg(0x100).is_some_and(|v| v >> 8 & 1 == 1),
        src: Factor::One,
        dst: Factor::Zero,
        src_alpha: Factor::One,
        dst_alpha: Factor::Zero,
        equation: 0,
        alpha_equation: 0,
        color: colors[8],
    };
    if let Some(v) = reg(0x101) {
        cgfx::blend_function(&mut out.blend, v);
    }
    out.alpha_test = cgfx::alpha_test(reg(0x104).unwrap_or(0));
    let depth = reg(0x107).unwrap_or(0);
    out.depth_test = depth & 1 != 0;
    out.depth_write = depth & (1 << 12) != 0;
    out.cull = match reg(0x040).unwrap_or(0) & 3 {
        0 => Cull::Never,
        1 => Cull::Front,
        _ => Cull::Back,
    };
    out.layer = u8::try_from(layer).unwrap_or(u8::MAX);
    cgfx::assign_roles(&mut out, (bump < 3).then_some((usize::from(bump), 1)));
    Ok(Read {
        material: out,
        shader,
        choice,
        constants: std::array::from_fn(|i| colors[i]),
        priority,
    })
}

/// Puts the stages of the material's shader into it, with its own constants in their places.
fn shade(read: &mut Read, shader: Option<&Shader>) {
    let m = &mut read.material;
    match shader {
        Some(s) => {
            m.stages = s.stages;
            m.buffer_color = s.buffer_color;
            for (stage, &c) in m.stages.iter_mut().zip(&read.choice) {
                let c = usize::from(c);
                if let Some(color) = read.constants.get(c) {
                    stage.constant = *color;
                    stage.constant_source = c;
                }
            }
        }
        None => m.stages = display_stages(m.maps[0].is_some()),
    }
    let lit = |s: &Stage| {
        (s.color_sources.iter().chain(&s.alpha_sources))
            .any(|s| matches!(s, Source::FragmentPrimary | Source::FragmentSecondary))
    };
    m.fragment_lighting = m.stages.iter().any(lit);
    // the bump map stays one; what the others are for shows only with the stages
    let bump = (m.maps.iter()).position(|t| t.as_ref().is_some_and(|t| t.role == MapRole::Normal));
    cgfx::assign_roles(m, bump.map(|u| (u, 1)));
}

/// A part of a mesh: which material, and its bytes' sizes.
struct Part {
    material: String,
    palette: Vec<usize>,
    vertices: u32,
    indices: usize,
    vertex_bytes: usize,
    index_bytes: usize,
}

/// How much the meshes of a model hold together.
#[derive(Default)]
struct Total {
    vertices: usize,
    indices: usize,
}

/// The parts of the mesh in the section `b`, each as a mesh of the scene; `places` tells where
/// the materials of a name are.
fn mesh(
    b: &[u8],
    head: &Head,
    materials: &[Read],
    places: &HashMap<&str, usize>,
    total: &mut Total,
) -> Result<Vec<Mesh>, ModelError> {
    let mut cut = Cut { b, at: 4 };
    let name = text(cut.take(NAME)?);
    // 0, and the box
    cut.take(4 + 32)?;
    let (count, influences) = (cut.len()?, cut.len()?);
    cut.take(16)?;
    let mut layouts = Vec::new();
    for _ in 0..count {
        // the first of three lists sets the layout, the others clear it and draw
        for k in 0..3 {
            let len = cut.len()?;
            cut.take(12)?;
            let list = cut.commands(len)?;
            if k == 0 {
                layouts.push(h3d::vertex_layout(list).map_err(|e| bad(e.to_string()))?);
            }
        }
    }
    let mut parts = Vec::new();
    for _ in 0..count {
        cut.u32()?;
        let len = cut.len()?;
        let material = text(cut.take(len)?);
        let bones = usize::from(cut.u8()?);
        let slots = cut.take(31)?;
        // without an influence a vertex names no bone, whatever the slots hold
        let used = if influences == 0 { 0 } else { bones };
        let palette = slots.iter().take(used).map(|&b| usize::from(b)).collect();
        parts.push(Part {
            material,
            palette,
            vertices: cut.u32()?,
            indices: cut.len()?,
            vertex_bytes: cut.len()?,
            index_bytes: cut.len()?,
        });
    }
    let mut out = Vec::new();
    for (part, mut layout) in parts.into_iter().zip(layouts) {
        layout.start = Some(cut.at as u32);
        cut.take(part.vertex_bytes)?;
        let end = cut.at;
        // its length counts what fills it up
        let indices = cut.take(part.index_bytes)?;
        let material = *(places.get(part.material.as_str()))
            .ok_or_else(|| bad(format!("{name}: no material {}", part.material)))?;
        // the bytes bound neither: a vertex may take one, and becomes many more here
        total.indices = total.indices.saturating_add(part.indices);
        total.vertices = total.vertices.saturating_add(part.vertices as usize);
        if total.indices > cgfx::MAX_INDICES || total.vertices > cgfx::MAX_VERTICES {
            return Err(bad("too many triangles or vertices"));
        }
        let indices: Vec<u32> = (indices.chunks_exact(2))
            .take(part.indices - part.indices % 3)
            .map(|i| u32::from(u16::from_le_bytes([i[0], i[1]])))
            .collect();
        if indices.iter().any(|&i| i >= part.vertices) {
            return Err(bad(format!("{name}: an index past the vertices")));
        }
        if part.palette.iter().any(|&p| p >= head.bones.len()) {
            return Err(bad(format!("{name}: a bone past the skeleton")));
        }
        let mut one = vertices(&b[..end], &layout, &part, influences, &name)?;
        one.name = name.clone();
        one.material = material;
        one.indices = indices;
        one.visible = true;
        one.priority = u8::try_from(materials[material].priority).unwrap_or(u8::MAX);
        out.push(one);
    }
    Ok(out)
}

/// The inputs of the vertex programs.
mod input {
    pub const POSITION: u8 = 0;
    pub const NORMAL: u8 = 1;
    pub const TANGENT: u8 = 2;
    pub const COLOR: u8 = 3;
    pub const UV: u8 = 4;
    pub const BONES: u8 = 7;
    pub const WEIGHTS: u8 = 8;
}

/// The vertices of a part, whose buffer ends `b`.
fn vertices(
    b: &[u8],
    layout: &h3d::H3dVertexLayout,
    part: &Part,
    influences: usize,
    name: &str,
) -> Result<Mesh, ModelError> {
    let mut out = Mesh::default();
    if part.vertices == 0 {
        return Ok(out);
    }
    // the last vertex lies in the buffer, so the bytes bound how many there are
    let start = layout.start.unwrap_or(0) as usize;
    let needs = u64::from(part.vertices) * u64::from(layout.stride);
    if layout.stride == 0 || needs > (b.len() - start) as u64 {
        return Err(bad(format!("{name}: its vertices end early")));
    }
    let of = |input: u8| layout.attribute(input);
    // one value for all of them: of a normal or a texture coordinate it says nothing
    let stored =
        |input: u8| of(input).filter(|a| matches!(a.source, h3d::model::Source::Buffer(_)));
    let get = |a: Option<&h3d::H3dAttribute>, v: u32| -> Result<Option<[f32; 4]>, ModelError> {
        match a {
            Some(a) => (layout.get(b, a, v).map(Some))
                .ok_or_else(|| bad(format!("{name}: its vertices end early"))),
            None => Ok(None),
        }
    };
    let position =
        stored(input::POSITION).ok_or_else(|| bad(format!("{name}: it has no positions")))?;
    let color = of(input::COLOR);
    let white = |c: [f32; 4]| c == [255.0; 4];
    for v in 0..part.vertices {
        let p = get(Some(position), v)?.unwrap_or_default();
        if p.iter().any(|v| !v.is_finite()) {
            return Err(bad(format!("{name}: a vertex at an impossible place")));
        }
        out.positions.push([p[0], p[1], p[2]]);
        if let Some(n) = get(stored(input::NORMAL), v)? {
            out.normals.push([n[0], n[1], n[2]]);
        }
        if let Some(t) = get(stored(input::TANGENT), v)? {
            out.tangents.push([t[0], t[1], t[2]]);
        }
        if let Some(c) = get(color, v)?
            && (stored(input::COLOR).is_some() || !white(c))
        {
            out.colors.push(c.map(|c| c / 255.0));
        }
        for (set, uvs) in out.uvs.iter_mut().enumerate() {
            if let Some(c) = get(stored(input::UV + set as u8), v)? {
                uvs.push([c[0], c[1]]);
            }
        }
        if part.palette.is_empty() {
            continue;
        }
        let ids = get(of(input::BONES), v)?.unwrap_or_default();
        let weights = get(of(input::WEIGHTS), v)?.unwrap_or([255.0, 0.0, 0.0, 0.0]);
        let (mut joints, mut shares) = ([0u16; 4], [0.0f32; 4]);
        for e in 0..influences.clamp(1, 4) {
            // a part on one bone has no weights of its own
            let share = if influences < 2 { 255.0 } else { weights[e] };
            if share <= 0.0 {
                continue;
            }
            // the number of a slot no bone is in: a vertex that hangs on none stays with the first
            let bone = match ids[e] {
                NO_BONE => 0,
                id => *(part.palette.get(id.max(0.0) as usize))
                    .ok_or_else(|| bad(format!("{name}: a bone past its part's")))?,
            };
            joints[e] = bone as u16;
            shares[e] = share / 255.0;
        }
        out.joints.push(joints);
        out.weights.push(shares);
    }
    Ok(out)
}

/// The name the model `b` goes by where nothing around it names it: its first bone's.
pub fn name(b: &[u8]) -> Result<String, ModelError> {
    Ok(called(&head(sections(b)?[0].1)?))
}

fn called(head: &Head) -> String {
    head.bones.first().map_or("model", |b| &b.name).to_string()
}

/// What a model takes from files beside it: names, once each.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wants {
    /// Its materials' fragment shaders.
    pub shaders: BTreeSet<String>,
    /// Its materials' textures, without `.tga`.
    pub textures: BTreeSet<String>,
}

pub fn wants(b: &[u8]) -> Result<Wants, ModelError> {
    let mut out = Wants::default();
    for (name, bytes) in sections(b)? {
        if name == b"material" {
            let read = material(bytes, &HashMap::new())?;
            out.shaders.insert(read.shader);
            (out.textures).extend(read.material.maps.into_iter().flatten().map(|m| m.texture));
        }
    }
    Ok(out)
}

/// The model of the file `b`, drawn with those of its `shaders` that are known. It has no name
/// of its own: it goes by its first bone's.
pub fn model(b: &[u8], shaders: &BTreeMap<String, Shader>) -> Result<Model, ModelError> {
    let sections = sections(b)?;
    let head = head(sections[0].1)?;
    let of = |wanted: &'static [u8; 8]| {
        (sections.iter().skip(1)).filter(move |(name, _)| *name == wanted)
    };
    let mut materials = Vec::new();
    let mut missing = Vec::new();
    for (_, bytes) in of(b"material") {
        let mut read = material(bytes, &head.tables)?;
        let shader = shaders.get(&read.shader);
        if shader.is_none() && !missing.contains(&read.shader) {
            missing.push(read.shader.clone());
        }
        shade(&mut read, shader);
        materials.push(read);
    }
    let mut meshes = Vec::new();
    let mut total = Total::default();
    let mut places = HashMap::new();
    for (i, read) in materials.iter().enumerate() {
        places.entry(read.material.name.as_str()).or_insert(i);
    }
    for (_, bytes) in of(b"mesh\0\0\0\0") {
        meshes.extend(mesh(bytes, &head, &materials, &places, &mut total)?);
    }
    if materials.len() != head.materials.len() || of(b"mesh\0\0\0\0").count() != head.meshes.len() {
        return Err(bad("its names and its sections do not agree"));
    }
    let notes = match missing.len() {
        0 => Vec::new(),
        _ => vec![format!(
            "drawn with its first textures alone: the shader {} is not beside it",
            missing.join(", ")
        )],
    };
    Ok(Model {
        name: called(&head),
        meshes,
        materials: materials.into_iter().map(|m| m.material).collect(),
        bones: head.bones,
        parts: Vec::new(),
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cgfx::world_matrices;
    use crate::testing::{gf_model, gf_shader};

    fn shaders(factor: u32) -> BTreeMap<String, Shader> {
        let read = shader(&gf_shader("Fs", true, factor)).unwrap();
        BTreeMap::from([(read.name.clone(), read)])
    }

    #[test]
    fn a_model_reads_with_its_skeleton_and_mesh() {
        let m = model(&gf_model("Fs", "skin"), &shaders(0)).unwrap();
        assert_eq!(m.name, "Root");
        assert!(m.notes.is_empty());
        assert_eq!(m.bones.len(), 2);
        assert_eq!(m.bones[1].parent, Some(0));
        assert_eq!(m.bones[1].world, world_matrices(&m.bones).unwrap()[1]);
        let mesh = &m.meshes[0];
        assert_eq!((mesh.name.as_str(), mesh.material), ("Body", 0));
        assert_eq!((mesh.priority, m.materials[0].layer), (3, 1));
        assert_eq!(mesh.positions[2], [0.0, 2.0, 0.0]);
        assert_eq!(mesh.uvs[0][1], [1.0, 0.0]);
        assert_eq!(mesh.indices, [0, 1, 2]);
        // the numbers of the part's own bones, turned into the skeleton's
        assert_eq!(mesh.joints[0], [0, 0, 0, 0]);
        assert_eq!(mesh.joints[2], [1, 0, 0, 0]);
        assert_eq!(mesh.weights[2], [0.8, 0.2, 0.0, 0.0]);
        // a white constant is no colour of its own
        assert!(mesh.colors.is_empty() && mesh.normals.is_empty());
    }

    #[test]
    fn a_mesh_of_too_many_vertices_is_refused() {
        let whole = gf_model("Fs", "skin");
        let find = |b: &[u8], what: &[u8]| b.windows(what.len()).position(|w| w == what).unwrap();
        let at = find(&whole, b"mesh\0\0\0\0") + 0x10;
        let mut body = whole[at..].to_vec();
        let put = |b: &mut [u8], at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        // one byte a vertex for the position, the other inputs fixed
        for (register, v) in [
            (0x201, 0),
            (0x202, 0x401E_0000),
            (0x204, 0),
            (0x205, 0x1001_0000),
        ] {
            let value = find(&body, &(0xF_0000u32 | register).to_le_bytes()) - 4;
            put(&mut body, value, v);
        }
        let sizes = find(&body, &[3, 0, 0, 0, 3, 0, 0, 0]);
        let with = |n: usize| {
            let mut body = body[..sizes + 16].to_vec();
            for (k, v) in [n as u32, 0, n as u32, 0].into_iter().enumerate() {
                put(&mut body, sizes + 4 * k, v);
            }
            body.resize(sizes + 16 + n, 0);
            let mut b = whole[..at].to_vec();
            put(&mut b, at - 8, body.len() as u32);
            b.extend(body);
            model(&b, &BTreeMap::new())
        };
        assert_eq!(with(16).unwrap().meshes[0].positions.len(), 16);
        let why = with(cgfx::MAX_VERTICES + 1).unwrap_err().to_string();
        assert!(why.contains("too many"), "{why}");
    }

    #[test]
    fn a_material_takes_its_shaders_stages_and_its_own_constants() {
        let m = model(&gf_model("Fs", "skin"), &shaders(0xFFFF_FFFF)).unwrap();
        let skin = &m.materials[0];
        assert_eq!(skin.name, "Skin");
        assert_eq!(skin.stages[0].color_sources[0], Source::Texture(0));
        // its first stage takes constant 2, not the shader's
        assert_eq!(skin.stages[0].constant_source, 2);
        assert!((skin.stages[0].constant[0] - 0x30 as f32 / 255.0).abs() < 1e-6);
        assert!((skin.diffuse[0] - 0x80 as f32 / 255.0).abs() < 1e-6);
        assert_eq!(skin.diffuse[3], 1.0);
        assert_eq!(skin.cull, Cull::Back);
        assert!(skin.depth_test && skin.depth_write && !skin.blend.enabled);
        let map = skin.maps[0].as_ref().unwrap();
        assert_eq!(map.texture, "skin");
        assert_eq!(map.matrix, [[2.0, 0.0, 0.25], [0.0, 1.0, 0.0]]);
        assert!(map.linear_mag && map.linear_min && map.linear_mip);
        let table = skin.tables.reflection[0].as_ref().unwrap();
        assert_eq!((table.key.as_str(), table.input), ("Lit", 2));
        let tables = luts(&gf_model("Fs", "skin")).unwrap();
        assert_eq!(tables[0].0, "Lit");
        assert!(!tables[0].1.absolute);
    }

    #[test]
    fn a_model_without_its_shader_shows_its_texture_and_says_so() {
        let m = model(&gf_model("Fs", "skin"), &BTreeMap::new()).unwrap();
        assert_eq!(m.materials[0].stages, display_stages(true));
        assert!(m.notes[0].contains("Fs"), "{:?}", m.notes);
        let wants = wants(&gf_model("Fs", "skin")).unwrap();
        assert!(wants.shaders.contains("Fs") && wants.textures.contains("skin"));
    }

    #[test]
    fn a_vertex_shader_is_no_fragment_shader() {
        assert!(shader(&gf_shader("Vs", false, 0)).is_none());
        assert!(is_shader(&gf_shader("Vs", false, 0)));
        assert!(shader(&gf_model("Fs", "skin")).is_none());
    }

    #[test]
    fn a_version_that_does_not_read_says_so() {
        let mut b = gf_model("Fs", "skin");
        b[..4].copy_from_slice(&0x1504_1213u32.to_le_bytes());
        assert!(is_model(&b) && !reads(&b));
        let why = model(&b, &BTreeMap::new()).unwrap_err().to_string();
        assert!(why.contains("15041213 is not read yet"), "{why}");
    }

    #[test]
    fn the_sections_have_the_names_of_what_they_hold() {
        let b = gf_model("Fs", "skin");
        let list = places(&b).unwrap();
        let names: Vec<&str> = list.iter().map(|(n, ..)| n.as_str()).collect();
        assert_eq!(names, ["gfmodel", "material Skin", "mesh Body"]);
        let (_, at, len) = list[2];
        assert_eq!(at + len, b.len());
    }

    #[test]
    fn damaged_files_are_refused_and_never_panic() {
        let whole = gf_model("Fs", "skin");
        let light = gf_shader("Fs", true, 0);
        for n in 0..whole.len() {
            assert!(model(&whole[..n], &BTreeMap::new()).is_err(), "{n}");
        }
        for n in 0..light.len() {
            let _ = shader(&light[..n]);
        }
        // every byte once as large as it gets, and once in the top of a word
        for at in 0..whole.len() {
            for with in [0xFF, 0x7F] {
                let mut b = whole.clone();
                b[at] = with;
                let _ = (model(&b, &BTreeMap::new()), luts(&b), wants(&b), places(&b));
            }
        }
        for at in 0..light.len() {
            let mut b = light.clone();
            b[at] = 0xFF;
            let _ = shader(&b);
        }
    }

    #[test]
    fn counts_past_the_end_take_no_memory() {
        // names, bones, tables, indices: each count as large as it gets
        let whole = gf_model("Fs", "skin");
        for at in (START..whole.len() - 4).step_by(4) {
            let mut b = whole.clone();
            b[at..at + 4].copy_from_slice(&0xFFFF_FFF0u32.to_le_bytes());
            let _ = model(&b, &BTreeMap::new());
        }
    }
}
