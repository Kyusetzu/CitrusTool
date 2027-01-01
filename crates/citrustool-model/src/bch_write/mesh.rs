//! Meshes from glTF back into a BCH, in place (level A: no length or pointer changes) or, in
//! 0x22, in new buffers at the data's end (level B, survey §12.6), to the layouts of survey B
//! (the BCH structure survey, §5.2 and §12).
//!
//! - **Layout:** each mesh keeps its vertex layout as its vertex-setup list states it: the
//!   attribute types and counts (0x201/0x202), their order, padding and stride (0x204/0x205),
//!   and the float uniforms W0–W11 that scale them. Vertices are encoded as the exact inverse of
//!   the reader: positions (x − W3, y − W2, z − W1) / W7, normals / W6, colours / W4, texture
//!   coordinates / W11 and / W10, bone weights in steps of W8, bone indices as palette places.
//!   No uniform changes: values the stored type cannot hold at the stored scale are refused.
//! - **Skinning:** each submesh keeps its kind. Kinds 0 and 1 store model-space positions; kind
//!   2 stores each vertex in the space of its one bone, so it goes back through the inverse of
//!   that bone's world matrix.
//! - **Draws** (§12.3): one triangle-list draw per submesh; 0x228, the index count, follows the
//!   change. A draw of another primitive mode is refused (its mode word is not written), and so
//!   is every index-width change (16 ↔ 8 bits, a relocation-kind edit).
//! - **Room** (§12.4): a buffer holds what fits in the gap to the next relocated data address
//!   (GPU addresses and main words into the data). A buffer a main word reaches is refused,
//!   except an index buffer named by a 0x22 flag-7/8 pair, whose count word follows along. A
//!   buffer or command list another item uses too is refused, in 0x22 as well.
//! - **Growth** (0x22 only, §12.5–§12.7): a vertex or index buffer that does not fit goes to the
//!   data's end, at 4 (vertices), 2 (16-bit) or 1 (8-bit indices), in one growth per mesh; its
//!   0x203 or 0x227 word (and a flag-7/8 main word naming the index buffer) follows, the old
//!   bytes stay where they were, and the patch's own check re-reads the relocation table. A
//!   vertex buffer in the extended data does not move (its relocation kind would change), nor
//!   does the BCH grow past 64 MiB. Other compat values do not grow.
//! - **Box:** the type-4 box keeps its axes and takes the new positions' extent along them; the
//!   mesh's centre (+32) follows. A rigid (kind 2) mesh's box stays as it was. 0x08 stores the
//!   axes transposed (survey §13.7): they go back transposed.
//! - **Versions:** 0x22, 0x21, 0x07, 0x08, 0x04 and 0x20 (survey §13.7: extents, draw words and
//!   scales proven). In 0x08 the count pairs are flags 8 (16-bit) and 9 (8-bit); in 0x20 main
//!   flags 2 and 3 are command offsets, as in 0x22. Skinned parts (kinds 1 and 2) of 0x08 and
//!   0x04 are refused (0x08: their positions' space is not proven; 0x04: they did not come back
//!   unchanged in the samples); 0x20's take 0x22's spaces.

use std::collections::HashMap;
use std::ops::Range;

use citrustool_h3d::model::Source;
use citrustool_h3d::{self as h3d, Bch, BchPatch, H3dAttribute, H3dMesh, H3dModel, Section};

use crate::ModelError;
use crate::cgfx::{determinant, rotate, transform};
use crate::export::{invert, safe_name};
use crate::gltf_in::{GltfFile, GltfMesh};
use crate::import::{
    Back, ImportOptions, ImportReport, Imported, Level, MeshReport, channels_of, check_skeleton,
    exported_names, inverted_map, wanted_meshes, without_editor_suffix,
};
use crate::scene::Model;

use super::{h3d_err, refuse};

/// The 0x22 header word that holds the data's length (survey §12.6).
const DATA_LEN: usize = 0x2C;

/// The largest BCH an import grows to: the size the project reads a BCH whole up to.
const MAX_BCH: u64 = 64 << 20;

/// "larger than" the limit, in MiB where it is whole MiB.
fn too_large(limit: u64) -> String {
    if limit % (1 << 20) == 0 {
        format!("larger than {} MiB", limit >> 20)
    } else {
        format!("larger than {limit} bytes")
    }
}

/// Inputs whose meaning the survey reads (§5.2): position, normal, colour, two texture
/// coordinates, bone index and bone weight.
const READ_INPUTS: [u8; 7] = [0, 1, 3, 4, 5, 7, 8];

fn broken() -> ModelError {
    refuse(broken_text())
}

fn broken_text() -> &'static str {
    "the file is not as its model says"
}

/// Why the whole file takes no mesh, by its compat value.
fn file_refusal(compat: u8) -> Option<String> {
    match compat {
        0x22 | 0x21 | 0x07 | 0x08 | 0x04 | 0x20 => None,
        _ => Some(format!("BCH {compat:#04x}: meshes not read yet")),
    }
}

/// Why a mesh with skinned parts takes nothing in its compat value: 0x08's kind 2 positions are
/// `raw` and kind 1 `bounds-only` (survey §13.7); in 0x04 the three skinned meshes of the samples
/// did not come back byte for byte unchanged (survey §13.12). 0x20 takes them in 0x22's spaces,
/// as the reader reads them: all 103 of the samples came back byte for byte (ledger ruling).
fn skin_refusal(compat: u8, h: &H3dMesh) -> Option<String> {
    let mut kinds: Vec<u16> = h
        .submeshes
        .iter()
        .map(|s| s.skinning)
        .filter(|k| matches!(k, 1 | 2))
        .collect();
    kinds.sort_unstable();
    kinds.dedup();
    let kinds = match kinds.as_slice() {
        [] => return None,
        [k] => format!("kind {k}"),
        _ => "kinds 1 and 2".to_string(),
    };
    match compat {
        0x08 => Some(format!(
            "BCH 0x08: skinned parts ({kinds}): their positions' space is not proven"
        )),
        0x04 => Some(format!(
            "BCH 0x04: skinned parts ({kinds}): they do not come back unchanged yet"
        )),
        _ => None,
    }
}

/// Whether a main word of `flag` names a command list in `compat`: as the reader's table says,
/// and 0x20's flags 2 and 3, which are GPU offsets as in 0x22 (survey §13.7).
fn names_commands(compat: u8, flag: u8) -> bool {
    matches!((compat, flag), (0x20, 2 | 3))
        || h3d::target(compat, flag).map(|(_, t)| t) == Some(Section::Commands)
}

/// Whether a main word of `flag` holds an index buffer's address with its count in the next
/// word: 0x22's flags 7 and 8 (§12.3), 0x08's 8 and 9 (§13.7).
fn count_pair(compat: u8, flag: u8) -> bool {
    matches!((compat, flag), (0x22, 7 | 8) | (0x08, 8 | 9))
}

/// What does not fit, or what another item shares, in the file's compat value: 0x22 grows
/// but never moves a buffer another reader shares.
fn cannot_grow(compat: u8, why: &str) -> String {
    if compat == 0x22 {
        format!("{why}: it is not written")
    } else {
        format!("{why}, and {}", h3d::H3dError::NoGrowth { compat })
    }
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// What a file's relocation table says about who reads the data: the bounds of each buffer, the
/// main words into the data, how many GPU words name each address, and the command lists.
struct Room {
    compat: u8,
    /// Data, then extended data: base in the body and length.
    spans: [(u32, u32); 2],
    /// Sorted GPU-relocated data addresses, per section.
    gpu: [Vec<u32>; 2],
    /// How many GPU words name each (section, address).
    users: HashMap<(usize, u32), usize>,
    /// Main words that may read the data: flag, file position, section and address.
    readers: Vec<(u8, usize, usize, u32)>,
    /// Every command list main names (flag 2): the naming word's file position and the list's
    /// file range; and the flag-3 targets, whose lists' lengths are not known.
    lists: Vec<(usize, Range<usize>)>,
    flag3: Vec<usize>,
    /// The meshes of the models that read, with what they name.
    owners: Vec<Owner>,
    /// The file's length as read (the BCH and its tail): what growth added is the difference.
    whole: usize,
    /// The largest extent growth may give the BCH.
    limit: u64,
}

/// A mesh that reads, and the buffers, lists and box it names.
struct Owner {
    /// Its item, in main.
    at: u32,
    name: String,
    vertices: Option<(usize, u32)>,
    vertex_list: Range<usize>,
    /// Each draw's index buffer (a data offset) and its list's file range.
    draws: Vec<(u32, Range<usize>)>,
    box_at: Option<u32>,
}

fn section_index(s: Section) -> Option<usize> {
    match s {
        Section::Data => Some(0),
        Section::Extended => Some(1),
        _ => None,
    }
}

impl Room {
    fn new(bch: &Bch) -> Room {
        let compat = bch.header().compat;
        let body = bch.body();
        let main = bch.span(Section::Main).offset as usize;
        let commands = bch.span(Section::Commands).offset as usize;
        let data = bch.span(Section::Data);
        let ext = bch.span(Section::Extended);
        let mut room = Room {
            compat,
            spans: [(data.offset, data.len), (ext.offset, ext.len)],
            gpu: [Vec::new(), Vec::new()],
            users: HashMap::new(),
            readers: Vec::new(),
            lists: Vec::new(),
            flag3: Vec::new(),
            owners: Vec::new(),
            whole: bch.body().len() + bch.tail_len() as usize,
            limit: MAX_BCH,
        };
        // the extended data's start, as a data-relative offset (flag 4 reaches on into it)
        let ext_rel = (ext.len > 0).then(|| ext.offset.wrapping_sub(data.offset));
        for r in bch.relocs() {
            let pos = r.position() as usize;
            match r.source() {
                0 => {
                    let at = main + pos;
                    let Some(value) = word(body, at) else {
                        continue;
                    };
                    let target = if names_commands(compat, r.flag) {
                        Some(Section::Commands)
                    } else {
                        h3d::target(compat, r.flag).map(|(_, t)| t)
                    };
                    match target {
                        Some(Section::Main | Section::Strings) => {}
                        Some(Section::Commands) => {
                            if r.flag == 2 {
                                let words = word(body, at + 4)
                                    .map_or(0, |w| (w as usize).min(h3d::command::MAX_WORDS));
                                let from = commands + value as usize;
                                room.lists.push((at, from..from + 4 * words));
                            } else {
                                room.flag3.push(commands + value as usize);
                            }
                        }
                        // into the data (or, past its end, the extended data), or a target the
                        // survey does not settle: a reader of the data either way
                        _ => {
                            let (k, v) = match ext_rel {
                                Some(e) if value >= e && value >= data.len => (1, value - e),
                                _ => (0, value),
                            };
                            room.readers.push((r.flag, at, k, v));
                        }
                    }
                }
                2 => {
                    let Some(k) = h3d::target(compat, r.flag).and_then(|(_, t)| section_index(t))
                    else {
                        continue;
                    };
                    let Some(value) = word(body, commands + pos) else {
                        continue;
                    };
                    room.gpu[k].push(value);
                    *room.users.entry((k, value)).or_default() += 1;
                }
                _ => {}
            }
        }
        for g in &mut room.gpu {
            g.sort_unstable();
            g.dedup();
        }
        let range = |(start, words): (u32, u32)| {
            let from = commands + start as usize;
            from..from + 4 * words as usize
        };
        for m in h3d::models(bch).into_iter().flatten().flatten() {
            for (i, x) in m.meshes.iter().enumerate() {
                let p = &x.places;
                room.owners.push(Owner {
                    at: p.at,
                    name: crate::bch::mesh_name(&m, i),
                    vertices: p.buffer.and_then(|(s, o)| section_index(s).map(|k| (k, o))),
                    vertex_list: range(p.list),
                    draws: p
                        .submeshes
                        .iter()
                        .flat_map(|s| {
                            let list = s.list.map(range).unwrap_or(0..0);
                            s.draws.iter().map(move |d| (d.offset, list.clone()))
                        })
                        .collect(),
                    box_at: p.box_at,
                });
            }
        }
        room
    }

    /// Who else reads mesh `at`'s vertex buffer (by its address or its list): a mesh by name,
    /// or another item; None when nothing else does.
    fn vertices_shared(
        &self,
        at: u32,
        own: usize,
        key: (usize, u32),
        list: &Range<usize>,
    ) -> Option<String> {
        let named = self.owners.iter().find(|o| {
            o.at != at
                && (o.vertices == Some(key)
                    || (o.vertex_list.start < list.end && list.start < o.vertex_list.end))
        });
        if let Some(o) = named {
            return Some(format!("another mesh ({})", o.name));
        }
        (self.users.get(&key).copied().unwrap_or(0) > 1 || self.list_shared(own, list))
            .then(|| "another item".to_string())
    }

    /// Who else reads the index buffer at data offset `offset` (named by the list `list` of the
    /// submesh whose +44 word lies at file position `own`).
    fn indices_shared(
        &self,
        at: u32,
        own: usize,
        offset: u32,
        list: &Range<usize>,
    ) -> Option<String> {
        let mut drawn = 0;
        for o in &self.owners {
            for (d, l) in &o.draws {
                let overlaps = l.start < list.end && list.start < l.end;
                if *d == offset || overlaps {
                    if o.at != at {
                        return Some(format!("another mesh ({})", o.name));
                    }
                    drawn += 1;
                }
            }
        }
        (drawn > 1
            || self.users.get(&(0, offset)).copied().unwrap_or(0) > 1
            || self.list_shared(own, list))
        .then(|| "another item".to_string())
    }

    /// How many meshes that read name the box at `values`.
    fn box_users(&self, values: u32) -> usize {
        self.owners
            .iter()
            .filter(|o| o.box_at == Some(values))
            .count()
    }

    /// The gap from `offset` to the next GPU data address or the section's end.
    fn gap(&self, k: usize, offset: u32) -> u32 {
        let g = &self.gpu[k];
        let next = g.partition_point(|&s| s <= offset);
        let end = g
            .get(next)
            .copied()
            .unwrap_or(u32::MAX)
            .min(self.spans[k].1);
        end.saturating_sub(offset)
    }

    /// The main words that land in `[offset, offset + len)` of section `k`.
    fn reached(&self, k: usize, offset: u32, len: u32) -> Vec<(u8, usize, u32)> {
        let end = u64::from(offset) + u64::from(len);
        self.readers
            .iter()
            .filter(|r| r.2 == k && r.3 >= offset && u64::from(r.3) < end)
            .map(|r| (r.0, r.1, r.3))
            .collect()
    }

    /// Whether a list another main word names than `own` (a file position) overlaps `range`, or
    /// a flag-3 list starts in it.
    fn list_shared(&self, own: usize, range: &Range<usize>) -> bool {
        self.lists
            .iter()
            .any(|(at, r)| *at != own && r.start < range.end && range.start < r.end)
            || self.flag3.iter().any(|s| range.contains(s))
    }
}

/// A vertex in the game's terms: the model-space values and its bones, strongest first.
#[derive(Clone, Copy, Default)]
struct Vertex {
    position: [f32; 3],
    normal: [f32; 3],
    color: [f32; 4],
    uv: [[f32; 2]; 2],
    bones: [usize; 4],
    shares: [f32; 4],
    count: usize,
    /// Bound in the file, every weight zero: the bone its first joint names, if the model has it.
    zero: Option<Option<usize>>,
}

/// A submesh as it can be written to.
struct Sub {
    kind: u16,
    palette: Vec<usize>,
    /// The palette place every vertex is on, where the layout has no per-vertex bone index.
    fixed: Option<usize>,
    /// How many bones a vertex keeps.
    room: usize,
    width: u8,
    /// How many indices its buffer holds.
    capacity: usize,
    /// Whether its vertices store their own weights (v8 in the buffer).
    weighted: bool,
}

impl Sub {
    /// The bones (palette places) and shares vertex `v` takes in this submesh, or None if it
    /// cannot be drawn by it.
    fn take(&self, v: &Vertex) -> Option<(Vec<usize>, Vec<f32>)> {
        if self.palette.is_empty() {
            return Some((Vec::new(), Vec::new()));
        }
        let place = |bone: usize| self.palette.iter().position(|&b| b == bone);
        if self.fixed.is_some_and(|f| f >= self.palette.len()) {
            return None;
        }
        // zero weights stay zero where the vertex stores its weights
        if let Some(bone) = v.zero
            && v.count == 0
            && self.kind == 1
            && self.weighted
        {
            let at = self.fixed.or_else(|| bone.and_then(place)).unwrap_or(0);
            return Some((vec![at], vec![0.0]));
        }
        // a kind-0 submesh follows its first bone; a fixed index puts all on one place
        let one = match (self.kind, self.fixed) {
            (0, _) => Some(0),
            (_, Some(f)) => Some(f),
            _ => None,
        };
        if let Some(only) = one {
            let ok = v.count == 0 || place(v.bones[0]) == Some(only);
            return ok.then(|| (vec![only], vec![1.0]));
        }
        if v.count == 0 {
            return (self.palette.len() == 1).then(|| (vec![0], vec![1.0]));
        }
        let n = v.count.min(self.room);
        let places = v.bones[..n]
            .iter()
            .map(|&b| place(b))
            .collect::<Option<Vec<_>>>()?;
        let total: f32 = v.shares[..n].iter().sum();
        let shares = v.shares[..n].iter().map(|s| s / total).collect();
        Some((places, shares))
    }
}

/// Stores `value` as attribute component `e` of a vertex in `out`: a float as it is, an integer
/// rounded, refused where the stored type cannot hold it.
fn put(out: &mut [u8], a: &H3dAttribute, e: usize, value: f32) -> Result<(), ()> {
    let Source::Buffer(offset) = a.source else {
        return Ok(());
    };
    let size = [1, 1, 2, 4][usize::from(a.kind & 3)];
    let at = offset as usize + size * e;
    let slot = out.get_mut(at..at + size).ok_or(())?;
    if !value.is_finite() {
        return Err(());
    }
    let (lo, hi) = match a.kind {
        0 => (-128.0, 127.0),
        1 => (0.0, 255.0),
        2 => (-32768.0, 32767.0),
        _ => {
            slot.copy_from_slice(&value.to_le_bytes());
            return Ok(());
        }
    };
    if value < lo - 0.5 || value > hi + 0.5 {
        return Err(());
    }
    let v = value.round().clamp(lo, hi);
    match a.kind {
        0 => slot[0] = (v as i8) as u8,
        1 => slot[0] = v as u8,
        _ => slot.copy_from_slice(&(v as i16).to_le_bytes()),
    }
    Ok(())
}

/// Component `e` of attribute `a` as stored in the vertex `out` (unscaled), as the reader takes
/// it.
fn stored_value(out: &[u8], a: &H3dAttribute, e: usize) -> f32 {
    let Source::Buffer(offset) = a.source else {
        return 0.0;
    };
    let size = [1, 1, 2, 4][usize::from(a.kind & 3)];
    let at = offset as usize + size * e;
    match (a.kind, out.get(at..at + size)) {
        (0, Some(b)) => f32::from(b[0] as i8),
        (1, Some(b)) => f32::from(b[0]),
        (2, Some(b)) => f32::from(i16::from_le_bytes([b[0], b[1]])),
        (_, Some(b)) => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        _ => 0.0,
    }
}

/// `value / scale`, where a zero scale stores only zero.
fn unscaled(value: f32, scale: f32) -> f32 {
    if scale != 0.0 {
        value / scale
    } else if value.abs() < 1e-6 {
        0.0
    } else {
        f32::NAN
    }
}

/// A mesh's new data, ready to go into its buffers.
struct Encoded {
    vertices: Vec<u8>,
    /// Per submesh: its indices.
    indices: Vec<Vec<u32>>,
    /// The positions as the reader will compute them (model space, kinds 0 and 1).
    positions: Vec<[f32; 3]>,
    /// Whether the positions are the file's, vertex by vertex as stored: the box stays.
    stored_positions: bool,
}

/// The new vertices of a mesh from the file, in the game's terms.
#[allow(clippy::too_many_arguments)]
fn take_vertices(
    mesh: &GltfMesh,
    file: &GltfFile,
    material: &crate::scene::Material,
    h: &H3dMesh,
    bone_names: &HashMap<String, usize>,
    back: Back,
    flip_v: bool,
    notes: &mut Vec<String>,
) -> Result<Vec<Vertex>, String> {
    let l = &h.layout;
    let buffered = |input: u8| {
        l.attribute(input)
            .is_some_and(|a| matches!(a.source, Source::Buffer(_)))
    };
    let mut out = vec![Vertex::default(); mesh.positions.len()];
    for (v, p) in out.iter_mut().zip(&mesh.positions) {
        v.position = back.point(*p);
        v.color = [1.0; 4];
        v.normal = [0.0, 0.0, 1.0];
    }
    for (v, n) in out.iter_mut().zip(&mesh.normals) {
        v.normal = back.direction(*n);
    }
    if buffered(1) && mesh.normals.is_empty() {
        notes.push("the file has no normals: they all point along Z".to_string());
    }
    if !buffered(1) && !mesh.normals.is_empty() {
        notes.push("this mesh has no normals in the game: those of the file stay out".to_string());
    }
    for (v, c) in out.iter_mut().zip(&mesh.colors) {
        v.color = *c;
    }
    if buffered(3) && mesh.colors.is_empty() {
        notes.push("the file has no vertex colours: they are all white".to_string());
    }
    if !buffered(3) && !mesh.colors.is_empty() {
        notes.push(
            "this mesh has no vertex colours in the game: those of the file stay out".to_string(),
        );
    }
    for (channel, (set, matrix)) in channels_of(material).into_iter().enumerate() {
        if set > 1 || !buffered(4 + set as u8) {
            continue;
        }
        let Some(uv) = mesh.uvs.get(channel).filter(|u| !u.is_empty()) else {
            notes.push(format!("the file has no UV set {channel}: it is all zero"));
            continue;
        };
        let inverse = inverted_map(&matrix)
            .ok_or_else(|| format!("the transform of UV set {set} cannot be undone"))?;
        for (v, u) in out.iter_mut().zip(uv) {
            let flipped = if flip_v { u[1] } else { 1.0 - u[1] };
            v.uv[set] = [
                inverse[0][0] * u[0] + inverse[0][1] * flipped + inverse[0][2],
                inverse[1][0] * u[0] + inverse[1][1] * flipped + inverse[1][2],
            ];
        }
    }
    let mapped: Vec<usize> = channels_of(material).iter().map(|(set, _)| *set).collect();
    for set in 0..2usize {
        if buffered(4 + set as u8) && !mapped.contains(&set) {
            notes.push(format!(
                "no map uses UV set {set}, so nothing brings it back: it is zero"
            ));
        }
    }
    if mesh.joints.is_empty() {
        return Ok(out);
    }
    if mesh.joints.len() != mesh.positions.len() || mesh.weights.len() != mesh.positions.len() {
        return Err("only part of it has weights: bind all of it to the skeleton".to_string());
    }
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
            // bound, with every weight zero: the bone of its first joint
            if let Some(&j) = mesh.joints[i].iter().flatten().next() {
                let name = &file.bones[j].0;
                v.zero = Some(
                    bone_names
                        .get(name.as_str())
                        .or_else(|| bone_names.get(without_editor_suffix(name)))
                        .copied(),
                );
            }
        }
        found.sort_by(|a, b| b.1.total_cmp(&a.1));
        found.truncate(4);
        let total: f32 = found.iter().map(|(_, s)| s).sum();
        v.count = found.len();
        for (e, (b, s)) in found.iter().enumerate() {
            v.bones[e] = *b;
            v.shares[e] = s / total;
        }
    }
    Ok(out)
}

/// The buffer place of each (vertex, part) of `order`, where every vertex of the file is the
/// reader's: the reader numbers a mesh's vertices part by part in the order its indices first
/// use them, so vertex i of an unedited export is buffer vertex `first[i]`. None unless the file
/// has as many vertices as the reader gave, every pair is its part's own, and the places are
/// each buffer vertex once.
fn buffer_places(h: &H3dMesh, order: &[(u32, usize)], vertices: usize) -> Option<Vec<u32>> {
    let mut first: Vec<(u32, usize)> = Vec::new();
    for (sub, s) in h.submeshes.iter().enumerate() {
        let mut seen = std::collections::HashSet::new();
        for d in &s.draws {
            for &i in &d.indices {
                if seen.insert(i) {
                    first.push((i, sub));
                }
            }
        }
    }
    if first.len() != vertices || order.len() != h.vertices as usize {
        return None;
    }
    let mut used = vec![false; order.len()];
    order
        .iter()
        .map(|&(i, sub)| {
            let &(place, own) = first.get(i as usize)?;
            let slot = used.get_mut(place as usize)?;
            (own == sub && !*slot).then(|| {
                *slot = true;
                place
            })
        })
        .collect()
}

/// Encodes a mesh's vertices and triangles in its layout.
fn encode(
    mesh: &GltfMesh,
    vertices: &[Vertex],
    h: &H3dMesh,
    subs: &[Sub],
    model: &Model,
    notes: &mut Vec<String>,
) -> Result<Encoded, String> {
    let l = &h.layout;
    let w = l.uniforms;
    // without weights a vertex follows whatever bone its part names: only one bone keeps the
    // mesh moving as it did
    if mesh.joints.is_empty() {
        let mut bones: Vec<usize> = subs
            .iter()
            .filter(|s| !s.palette.is_empty())
            .filter_map(|s| match (s.kind, s.fixed) {
                (0, _) => Some(s.palette[0]),
                (_, Some(f)) => s.palette.get(f).copied(),
                _ => (s.palette.len() == 1).then(|| s.palette[0]),
            })
            .collect();
        bones.sort_unstable();
        bones.dedup();
        if bones.len() > 1 {
            return Err(
                "it has no weights and its parts hang on different bones: bind it to the skeleton"
                    .to_string(),
            );
        }
    }
    // triangles to submeshes: on in the one before while it can draw it and has room
    let mut triangles: Vec<Vec<u32>> = vec![Vec::new(); subs.len()];
    let mut taken: HashMap<(u32, usize), (Vec<usize>, Vec<f32>)> = HashMap::new();
    let mut current = 0usize;
    for t in mesh.indices.chunks_exact(3) {
        let holds = |s: usize| {
            t.iter()
                .all(|&i| subs[s].take(&vertices[i as usize]).is_some())
        };
        let room = |s: usize, have: &[Vec<u32>]| have[s].len() + 3 <= subs[s].capacity;
        let order = (current..subs.len()).chain(0..current);
        let order: Vec<usize> = order.collect();
        let Some(sub) = order
            .iter()
            .copied()
            .find(|&s| holds(s) && room(s, &triangles))
            .or_else(|| order.iter().copied().find(|&s| holds(s)))
        else {
            if mesh.joints.is_empty() && subs.iter().any(|s| !s.palette.is_empty()) {
                return Err("it has no weights: bind it to the skeleton".to_string());
            }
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
                "a triangle uses the bones {}, which no part of this mesh has together: a \
                 longer bone list is not written",
                wanted.join(", ")
            ));
        };
        current = sub;
        for &i in t {
            taken
                .entry((i, sub))
                .or_insert_with(|| subs[sub].take(&vertices[i as usize]).unwrap_or_default());
            triangles[sub].push(i);
        }
    }
    if let Some(empty) = triangles.iter().position(Vec::is_empty) {
        return Err(format!(
            "its part {empty} would draw nothing: a draw of no indices is not written"
        ));
    }
    let (mut more, mut lost, mut whole) = (0, 0, 0);
    for ((i, sub), (places, _)) in &taken {
        let v = &vertices[*i as usize];
        if !subs[*sub].palette.is_empty() && v.count > places.len() {
            more += 1;
            lost = lost.max(v.count);
        }
        let kept_zero = v.zero.is_some() && subs[*sub].weighted;
        if subs[*sub].kind == 1 && v.count == 0 && !mesh.joints.is_empty() && !kept_zero {
            whole += 1;
        }
    }
    if whole > 0 {
        notes.push(format!(
            "{whole} vertices have no weights: they follow their part's one bone whole"
        ));
    }
    if more > 0 {
        notes.push(format!(
            "{more} vertices had up to {lost} bones and keep the strongest the layout holds"
        ));
    }
    // each (vertex, submesh) once, in the order the triangles use them
    let stride = l.stride as usize;
    let mut order: Vec<(u32, usize)> = Vec::new();
    let mut seen: HashMap<(u32, usize), u32> = HashMap::new();
    let mut lists: Vec<Vec<u32>> = vec![Vec::new(); subs.len()];
    for (sub, list) in triangles.iter().enumerate() {
        for &i in list {
            let new = *seen.entry((i, sub)).or_insert_with(|| {
                order.push((i, sub));
                order.len() as u32 - 1
            });
            lists[sub].push(new);
        }
    }
    // where the file's vertex i (as the reader numbers them) is each part's own, it goes back
    // to its place in the buffer: an unedited mesh keeps its buffer's order
    if let Some(places) = buffer_places(h, &order, mesh.positions.len()) {
        let mut sorted = vec![(0u32, 0usize); order.len()];
        for (k, &pair) in order.iter().enumerate() {
            sorted[places[k] as usize] = pair;
        }
        for list in &mut lists {
            for v in list.iter_mut() {
                *v = places[*v as usize];
            }
        }
        order = sorted;
    }
    let attr = |input: u8| {
        l.attribute(input)
            .filter(|a| matches!(a.source, Source::Buffer(_)))
    };
    let mut bytes = vec![0u8; order.len() * stride];
    let mut positions = Vec::with_capacity(order.len());
    for (k, &(i, sub)) in order.iter().enumerate() {
        let out = &mut bytes[k * stride..(k + 1) * stride];
        let v = &vertices[i as usize];
        let s = &subs[sub];
        let (places, shares) = &taken[&(i, sub)];
        let (mut p, mut n) = (v.position, v.normal);
        if s.kind == 2 && !s.palette.is_empty() {
            // in the space of its one bone
            let bone = s.palette[places[0]];
            let world = &model.bones[bone].world;
            if determinant(world).abs() < 1e-12 {
                return Err(format!(
                    "the bone {} is scaled to nothing, so its vertices cannot be placed",
                    model.bones[bone].name
                ));
            }
            let back = invert(world);
            p = transform(&back, p);
            n = rotate(&back, n);
        }
        let model_space = s.kind != 2 || s.palette.is_empty();
        let fits = |what: &str, input: u8| {
            format!(
                "its {what} do not fit the scale the game uploads for v{input}: a new scale is \
                 not written yet"
            )
        };
        if let Some(a) = attr(0) {
            let stored = [
                unscaled(p[0] - w[3], w[7]),
                unscaled(p[1] - w[2], w[7]),
                unscaled(p[2] - w[1], w[7]),
            ];
            for (e, value) in stored.iter().enumerate() {
                put(out, a, e, *value).map_err(|()| fits("positions", 0))?;
            }
            if model_space {
                // as the reader will compute it from what was stored
                let r = |e: usize| stored_value(out, a, e) * w[7];
                positions.push([r(0) + w[3], r(1) + w[2], r(2) + w[1]]);
            }
        }
        if let Some(a) = attr(1) {
            for (e, value) in n.iter().enumerate() {
                put(out, a, e, unscaled(*value, w[6])).map_err(|()| fits("normals", 1))?;
            }
        }
        if let Some(a) = attr(3) {
            for (e, c) in v.color.iter().enumerate().take(usize::from(a.components)) {
                put(out, a, e, unscaled(*c, w[4])).map_err(|()| fits("colours", 3))?;
            }
        }
        for (set, (input, scale)) in [(4u8, w[11]), (5, w[10])].into_iter().enumerate() {
            if let Some(a) = attr(input) {
                for (e, t) in v.uv[set].iter().enumerate().take(2) {
                    put(out, a, e, unscaled(*t, scale))
                        .map_err(|()| fits("texture coordinates", input))?;
                }
            }
        }
        if let Some(a) = attr(7) {
            for (e, place) in places.iter().enumerate().take(usize::from(a.components)) {
                put(out, a, e, *place as f32).map_err(|()| fits("bone indices", 7))?;
            }
        }
        if let Some(a) = attr(8) {
            let stored = weights_in_steps(shares, w[8], a.kind == 3);
            for (e, value) in stored.iter().enumerate().take(usize::from(a.components)) {
                put(out, a, e, *value).map_err(|()| fits("bone weights", 8))?;
            }
        }
    }
    // a vertex two submeshes share is one, as the file stored it; alike vertices of one
    // submesh stay apart, as the file had them
    let mut kept: HashMap<&[u8], Vec<(u32, Vec<usize>)>> = HashMap::new();
    let mut remap = vec![0u32; order.len()];
    let mut packed = Vec::with_capacity(bytes.len());
    for (i, vertex) in bytes.chunks_exact(stride.max(1)).enumerate() {
        let sub = order[i].1;
        let alike = kept.entry(vertex).or_default();
        remap[i] = match alike.iter_mut().find(|(_, subs)| !subs.contains(&sub)) {
            Some((at, subs)) => {
                subs.push(sub);
                *at
            }
            None => {
                packed.extend_from_slice(vertex);
                let at = (packed.len() / stride) as u32 - 1;
                alike.push((at, vec![sub]));
                at
            }
        };
    }
    for list in &mut lists {
        for v in list.iter_mut() {
            *v = remap[*v as usize];
        }
    }
    Ok(Encoded {
        vertices: packed,
        indices: lists,
        positions,
        stored_positions: false,
    })
}

/// The bytes of mesh `hm`'s vertex buffer as the file has them.
fn stored_vertices<'a>(bytes: &'a [u8], room: &Room, hm: &H3dMesh) -> Option<&'a [u8]> {
    let (section, offset) = hm.places.buffer?;
    let k = section_index(section)?;
    let start = u64::from(room.spans[k].0) + u64::from(offset);
    let len = u64::from(hm.vertices) * u64::from(hm.layout.stride);
    let start = usize::try_from(start).ok()?;
    bytes.get(start..start.checked_add(usize::try_from(len).ok()?)?)
}

/// Where the new vertices are the file's vertex by vertex (as many, the positions as stored),
/// each value within one stored step of the file's keeps the file's bytes: normals, colours,
/// UVs, and bone indices with weights. A UV set no map uses keeps the file's bytes whole, and a
/// vertex whose weights were all zero keeps them where the glTF has it whole on the same bone
/// (as an export writes zero weights).
fn keep_stored(
    e: &mut Encoded,
    old: &[u8],
    hm: &H3dMesh,
    unmapped: [bool; 2],
    notes: &mut Vec<String>,
) {
    let l = &hm.layout;
    let stride = l.stride as usize;
    if stride == 0 || e.vertices.len() != old.len() {
        return;
    }
    let attr = |input: u8| {
        l.attribute(input)
            .filter(|a| matches!(a.source, Source::Buffer(_)))
    };
    let span = |a: &H3dAttribute| {
        let Source::Buffer(offset) = a.source else {
            return 0..0;
        };
        let size = [1, 1, 2, 4][usize::from(a.kind & 3)];
        offset as usize..offset as usize + size * usize::from(a.components)
    };
    let Some(position) = attr(0) else {
        return;
    };
    let vertices = || {
        e.vertices
            .chunks_exact(stride)
            .zip(old.chunks_exact(stride))
    };
    if vertices().any(|(new, was)| new[span(position)] != was[span(position)]) {
        return;
    }
    e.stored_positions = true;
    // within one step: an integer by one, a float by a rounding
    let near = |a: &H3dAttribute, new: &[u8], was: &[u8]| {
        (0..usize::from(a.components)).all(|c| {
            let (x, y) = (stored_value(new, a, c), stored_value(was, a, c));
            let step = if a.kind & 3 == 3 {
                1e-5 * y.abs().max(1.0)
            } else {
                1.0
            };
            (x - y).abs() <= step
        })
    };
    let mut keep: Vec<(usize, std::ops::Range<usize>)> = Vec::new();
    for input in [1u8, 3, 4, 5] {
        let Some(a) = attr(input) else { continue };
        let whole = matches!(input, 4 | 5) && unmapped[usize::from(input - 4)];
        for (k, (new, was)) in vertices().enumerate() {
            if whole || near(a, new, was) {
                keep.push((k, span(a)));
            }
        }
        if whole {
            let set = input - 4;
            notes.retain(|n| !n.starts_with(&format!("no map uses UV set {set},")));
        }
    }
    if let (Some(index), Some(weight)) = (attr(7), attr(8)) {
        let sums = |b: &[u8]| -> Vec<f32> {
            (0..usize::from(weight.components))
                .map(|c| stored_value(b, weight, c))
                .collect()
        };
        for (k, (new, was)) in vertices().enumerate() {
            let same_bones = new[span(index)] == was[span(index)];
            let (now, then) = (sums(new), sums(was));
            let zero = then.iter().all(|w| *w == 0.0)
                && stored_value(new, index, 0) == stored_value(was, index, 0)
                && now.iter().skip(1).all(|w| *w == 0.0)
                && now.first().is_some_and(|w| *w > 0.0);
            if zero || (same_bones && near(weight, new, was)) {
                keep.push((k, span(index)));
                keep.push((k, span(weight)));
            }
        }
    }
    for (k, r) in keep {
        let at = k * stride;
        e.vertices[at + r.start..at + r.end].copy_from_slice(&old[at + r.start..at + r.end]);
    }
}

/// Shares as stored weights: in whole steps of `step` summing to one exactly, or as they are
/// for a float attribute.
fn weights_in_steps(shares: &[f32], step: f32, float: bool) -> Vec<f32> {
    if float || step <= 0.0 {
        return shares.iter().map(|s| unscaled(*s, step)).collect();
    }
    if shares.iter().all(|s| *s == 0.0) {
        return vec![0.0; shares.len()];
    }
    let total = (1.0 / step).round();
    let mut stored: Vec<f32> = shares.iter().map(|s| (s / step).round()).collect();
    let used: f32 = stored.iter().sum();
    if let Some(first) = stored.first_mut() {
        *first += total - used;
    }
    stored
}

/// Why a mesh's layout cannot be written, if it cannot.
fn layout_refusal(h: &H3dMesh) -> Option<String> {
    let l = &h.layout;
    if h.places.buffer.is_none() || l.start.is_none() || l.stride == 0 {
        return Some("it has no vertex buffer to write".into());
    }
    for a in &l.attributes {
        if !matches!(a.source, Source::Buffer(_)) {
            continue;
        }
        if !READ_INPUTS.contains(&a.input) {
            return Some(format!(
                "it holds an attribute on v{}, whose meaning is not read yet",
                a.input
            ));
        }
        let ok = match a.input {
            0 | 1 => a.components == 3,
            3 => a.components >= 3,
            4 | 5 => a.components == 2,
            _ => true,
        };
        if !ok {
            return Some(format!(
                "its attribute on v{} has {} components: not written yet",
                a.input, a.components
            ));
        }
    }
    if l.attribute(0)
        .is_none_or(|a| !matches!(a.source, Source::Buffer(_)))
    {
        return Some("its positions are not in its buffer".into());
    }
    for (k, (s, p)) in h.submeshes.iter().zip(&h.places.submeshes).enumerate() {
        if s.draws.len() != 1 || p.list.is_none() {
            return Some(format!(
                "its part {k} has {} draws: only one is written",
                s.draws.len()
            ));
        }
        if s.draws[0].mode != 0 {
            return Some("its draws are strips or fans: the primitive mode is not written".into());
        }
    }
    if h.submeshes.is_empty() {
        return Some("it has no parts to draw".into());
    }
    None
}

/// The extent of `positions` along the box's axes (kept where they are orthonormal, the
/// identity otherwise): centre, axes and size.
fn new_box(axes: [f32; 9], positions: &[[f32; 3]]) -> ([f32; 3], [f32; 9], [f32; 3]) {
    let column = |a: &[f32; 9], k: usize| [a[k], a[k + 3], a[k + 6]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let orthonormal = (0..3).all(|i| {
        (0..3).all(|j| {
            let want = if i == j { 1.0 } else { 0.0 };
            (dot(column(&axes, i), column(&axes, j)) - want).abs() < 1e-3
        })
    });
    let axes = if orthonormal {
        axes
    } else {
        [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]
    };
    let mut centre = [0.0f32; 3];
    let mut size = [0.0f32; 3];
    for (k, size) in size.iter_mut().enumerate() {
        let a = column(&axes, k);
        let (lo, hi) = positions
            .iter()
            .map(|p| dot(a, *p))
            .fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(v), h.max(v)));
        *size = hi - lo;
        let mid = (lo + hi) / 2.0;
        for (c, x) in centre.iter_mut().zip(a) {
            *c += mid * x;
        }
    }
    (centre, axes, size)
}

fn floats(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// A buffer that does not fit where it is: its new bytes, the alignment of its kind (§12.5) and
/// the file positions of the words that name it (0x203 or 0x227, and a flag-7/8 main word).
struct Moved {
    bytes: Vec<u8>,
    align: u32,
    words: Vec<usize>,
}

/// Writes one mesh into its buffers, or says why not (the patch is then as it was). What does
/// not fit goes to new buffers at the data's end in 0x22 (survey §12.6): the bytes the file
/// grew by for it (padding included), 0 when it went in place.
#[allow(clippy::too_many_arguments)]
fn write_mesh(
    patch: &mut BchPatch,
    bch: &Bch,
    room: &Room,
    h: &H3dMesh,
    subs: &[Sub],
    e: &Encoded,
    notes: &mut Vec<String>,
) -> Result<usize, String> {
    let compat = room.compat;
    let grows = compat == 0x22;
    let main = bch.span(Section::Main).offset as usize;
    let commands = bch.span(Section::Commands).offset as usize;
    let at = main + h.places.at as usize;
    if e.indices.iter().flatten().any(|&i| i > 0xFFFF) {
        return Err(
            "its 16-bit indices cannot reach past vertex 65535: more vertices are not written"
                .to_string(),
        );
    }
    let narrow = subs
        .iter()
        .zip(&e.indices)
        .any(|(s, list)| s.width == 1 && list.iter().any(|&i| i > 255));
    if narrow {
        return Err(
            "its 8-bit indices cannot reach past vertex 255: a width change (8 to 16 bits) is \
             not written"
                .to_string(),
        );
    }
    // in place: (section, offset, bytes); moved: what goes to the data's end; then the words
    let mut in_place: Vec<(usize, u32, &[u8])> = Vec::new();
    let mut moved: Vec<Moved> = Vec::new();
    let mut counts: Vec<(usize, u32)> = Vec::new();
    // vertices
    let (section, offset) = h.places.buffer.ok_or("it has no vertex buffer to write")?;
    let k = section_index(section).ok_or("its vertex buffer is not in the data")?;
    let gap = room.gap(k, offset);
    if !room.reached(k, offset, gap).is_empty() {
        return Err(
            "a main word reads its vertex buffer (survey §12.4): it is not written".to_string(),
        );
    }
    let vertex_list = commands + h.places.list.0 as usize;
    let vertex_range = vertex_list..vertex_list + 4 * h.places.list.1 as usize;
    if let Some(who) = room.vertices_shared(h.places.at, at + 8, (k, offset), &vertex_range) {
        return Err(cannot_grow(
            compat,
            &format!("{who} reads its vertex buffer too"),
        ));
    }
    if e.vertices.len() <= gap as usize {
        in_place.push((k, offset, &e.vertices));
    } else if !grows {
        return Err(cannot_grow(compat, "it is larger than its vertex buffer"));
    } else if k == 1 {
        return Err(
            "it is larger than its vertex buffer, which lies in the extended data: a new buffer \
             in the data changes its relocation kind (flag 43 to 38), which is not written"
                .to_string(),
        );
    } else {
        moved.push(Moved {
            bytes: e.vertices.clone(),
            align: 4,
            words: vec![commands + h.places.vertex_word as usize],
        });
    }
    // indices, and the words that say how many
    let mut index_bytes: Vec<Vec<u8>> = Vec::new();
    for (sub, (s, list)) in h.places.submeshes.iter().zip(&e.indices).enumerate() {
        let d = s.draws[0];
        let old = h.submeshes[sub].draws[0].indices.len() as u32;
        let width = subs[sub].width;
        let gap = room.gap(0, d.offset);
        let mut pair = None;
        for (flag, word_at, value) in room.reached(0, d.offset, gap) {
            if count_pair(compat, flag) && value == d.offset && pair.is_none() {
                pair = Some(word_at);
            } else {
                return Err(
                    "a main word reads its index buffer (survey §12.4): it is not written"
                        .to_string(),
                );
            }
        }
        let (start, words) = s.list.ok_or("a part without an index list")?;
        let index_list = commands + start as usize;
        let range = index_list..index_list + 4 * words as usize;
        if let Some(who) =
            room.indices_shared(h.places.at, main + s.at as usize + 44, d.offset, &range)
        {
            return Err(cannot_grow(
                compat,
                &format!("{who} reads its index buffer too"),
            ));
        }
        let data: Vec<u8> = if width == 2 {
            list.iter()
                .flat_map(|v| (*v as u16).to_le_bytes())
                .collect()
        } else {
            list.iter().map(|v| *v as u8).collect()
        };
        let fits = data.len() <= gap as usize;
        if !fits && !grows {
            return Err(cannot_grow(compat, "it is larger than its index buffer"));
        }
        let found = h3d::command_words(patch.bytes(), index_list, words as usize, 0x228)
            .map_err(|err| err.to_string())?;
        let [count] = found[..] else {
            return Err(format!(
                "its part {sub} sets its index count {} times: not written",
                found.len()
            ));
        };
        if !count.whole() || word(patch.bytes(), count.at) != Some(old) {
            return Err(format!(
                "its part {sub}'s index count word (0x228) is not as its draw says"
            ));
        }
        if let Some(main_word) = pair
            && word(patch.bytes(), main_word + 4) != Some(old)
        {
            return Err(format!(
                "its part {sub}'s main copy of the index count is not as its draw says"
            ));
        }
        let new = list.len() as u32;
        counts.push((count.at, new));
        if let Some(main_word) = pair {
            counts.push((main_word + 4, new));
        }
        if fits {
            index_bytes.push(data);
            continue;
        }
        index_bytes.push(Vec::new());
        // the 0x227 word, and the flag-7/8 word that names the same buffer (§12.4)
        let mut words = vec![commands + d.address as usize];
        words.extend(pair);
        moved.push(Moved {
            bytes: data,
            align: u32::from(width),
            words,
        });
    }
    for (s, data) in h.places.submeshes.iter().zip(&index_bytes) {
        if !data.is_empty() {
            in_place.push((0, s.draws[0].offset, data));
        }
    }
    // the new buffers, at the data's end (§12.5, §12.6)
    let mut appended = 0;
    if !moved.is_empty() {
        let mut places = Vec::with_capacity(moved.len());
        let mut total = 0u64;
        for m in &moved {
            let local = total.next_multiple_of(u64::from(m.align));
            places.push(local);
            total = local + m.bytes.len() as u64;
        }
        let bytes = patch.bytes();
        let old_len = word(bytes, DATA_LEN).ok_or(broken_text())?;
        let extent = h3d::stated_extent(bytes).ok_or(broken_text())?;
        let n = (u64::from(old_len).next_multiple_of(4) - u64::from(old_len) + total)
            .next_multiple_of(0x80);
        if u64::from(extent) + n > room.limit {
            return Err(format!(
                "it would make the BCH {}: it is not written",
                too_large(room.limit)
            ));
        }
        let total = usize::try_from(total).map_err(|_| "it is too large to append")?;
        let before = patch.bytes().len();
        let start = patch.grow_data(total, 4).map_err(|err| err.to_string())?;
        appended = patch.bytes().len() - before;
        let data = room.spans[0].0 as usize;
        for (m, local) in moved.iter().zip(places) {
            let offset = u32::try_from(u64::from(start) + local)
                .map_err(|_| "its new buffer lies past what the file can address")?;
            patch
                .put(data + offset as usize, &m.bytes)
                .map_err(|err| err.to_string())?;
            for &w in &m.words {
                patch
                    .put(w, &offset.to_le_bytes())
                    .map_err(|err| err.to_string())?;
            }
        }
    }
    // what stays in place: past the data's end the bytes moved with each growth so far
    let shift = patch.bytes().len() - room.whole;
    for (k, offset, data) in in_place {
        let base = u64::from(room.spans[k].0) + if k == 1 { shift as u64 } else { 0 };
        let start = usize::try_from(base + u64::from(offset))
            .ok()
            .filter(|&s| s <= u32::MAX as usize)
            .ok_or("its buffer lies past what the file can address")?;
        patch.put(start, data).map_err(|err| err.to_string())?;
    }
    for (count_at, new) in counts {
        patch
            .put(count_at, &new.to_le_bytes())
            .map_err(|err| err.to_string())?;
    }
    // the box the game culls by, as it was where the positions are
    if e.stored_positions {
        return Ok(appended);
    }
    match (h.bounds, h.places.box_at) {
        (Some(old), Some(values)) => {
            if subs.iter().any(|s| s.kind == 2 && !s.palette.is_empty()) {
                notes.push(
                    "its box stays as it was: the space of a rigid (kind 2) mesh's box is not \
                     proven"
                        .to_string(),
                );
            } else if room.box_users(values) > 1 {
                if e.positions.iter().any(|p| old.excess(*p) > 1e-4) {
                    return Err("its box is shared with another mesh and too small".to_string());
                }
            } else if !e.positions.is_empty() {
                let (centre, axes, size) = new_box(old.axes, &e.positions);
                // the reader's axes are 0x22's order; 0x08 stores them transposed (§13.7)
                let axes = if compat == 0x08 {
                    std::array::from_fn::<f32, 9, _>(|k| axes[(k % 3) * 3 + k / 3])
                } else {
                    axes
                };
                let b = main + values as usize;
                let mut all = centre.to_vec();
                all.extend(axes);
                all.extend(size);
                patch.put(b, &floats(&all)).map_err(|err| err.to_string())?;
                patch
                    .put(at + 32, &floats(&centre))
                    .map_err(|err| err.to_string())?;
            }
        }
        _ => notes.push("it has no box: its centre stays as it was".to_string()),
    }
    Ok(appended)
}

/// The model `name` of a BCH and its place among the file's models.
fn find_model(bch: &Bch, name: &str) -> Result<H3dModel, ModelError> {
    let names = bch.entries(h3d::Slot::Models).map_err(h3d_err)?;
    let all = h3d::models(bch).map_err(h3d_err)?;
    if let Some(m) = all.iter().flatten().find(|m| m.name == name) {
        return Ok(m.clone());
    }
    Err(names
        .iter()
        .zip(&all)
        .find_map(|(e, m)| (e.name == name).then(|| m.as_ref().err()).flatten())
        .map(|e| h3d_err(e.clone()))
        .unwrap_or_else(|| refuse(format!("the file holds no model {name}"))))
}

/// The parts of mesh `hm` as they can be written to.
fn subs_of(hm: &H3dMesh, room: &Room) -> Vec<Sub> {
    let l = &hm.layout;
    let comps = |input: u8| l.attribute(input).map(|a| a.components);
    let per_vertex = |input: u8| {
        l.attribute(input)
            .is_some_and(|a| matches!(a.source, Source::Buffer(_)))
    };
    let fixed = (!per_vertex(7)).then(|| match l.attribute(7).map(|a| a.source) {
        Some(Source::Fixed(v)) => v[0].round().max(0.0) as usize,
        _ => 0,
    });
    let smooth_room = if per_vertex(8) {
        usize::from(comps(7).unwrap_or(1).min(comps(8).unwrap_or(1)))
    } else {
        1
    };
    hm.submeshes
        .iter()
        .zip(&hm.places.submeshes)
        .map(|(s, p)| {
            let d = p.draws[0];
            Sub {
                kind: s.skinning,
                palette: s.bones.iter().map(|&b| usize::from(b)).collect(),
                fixed,
                room: if s.skinning == 1 { smooth_room } else { 1 },
                width: d.width,
                capacity: room.gap(0, d.offset) as usize / usize::from(d.width.max(1)),
                weighted: per_vertex(8),
            }
        })
        .collect()
}

/// Why the parts cannot be written, if they cannot.
fn sub_refusal(subs: &[Sub]) -> Option<String> {
    subs.iter().find_map(|s| {
        let f = s.fixed?;
        (s.kind != 0 && !s.palette.is_empty() && f >= s.palette.len()).then(|| {
            format!("its fixed bone index {f} is past its part's palette: it is not written")
        })
    })
}

/// Brings the file's meshes into the model `name` of a BCH: in place, or in 0x22 in new
/// buffers at the data's end. Meshes that cannot go in are in the report and leave the file as
/// it was; the others are done.
pub fn import(
    bytes: &[u8],
    name: &str,
    file: &GltfFile,
    options: &ImportOptions,
) -> Result<Imported, ModelError> {
    import_within(bytes, name, file, options, MAX_BCH)
}

/// [`import`], growing the BCH to an extent of at most `limit` bytes.
fn import_within(
    bytes: &[u8],
    name: &str,
    file: &GltfFile,
    options: &ImportOptions,
    limit: u64,
) -> Result<Imported, ModelError> {
    let bch = Bch::parse(bytes).map_err(h3d_err)?;
    let compat = bch.header().compat;
    let h = find_model(&bch, name)?;
    let model = crate::bch::read(bytes)?
        .models
        .into_iter()
        .find(|m| m.name == name)
        .ok_or_else(broken)?;
    if model.meshes.len() != h.meshes.len() {
        return Err(broken());
    }
    let back = Back {
        up_z: options.up_z.or(file.up_z).unwrap_or(false),
        scale: options.scale.or(file.scale).unwrap_or(1.0),
    };
    if !back.scale.is_finite() || back.scale <= 0.0 {
        return Err(refuse("the scale must be above zero"));
    }
    let flip_v = options.flip_v.or(file.flip_v).unwrap_or(false);
    let mesh_names: Vec<String> = model.meshes.iter().map(|m| safe_name(&m.name)).collect();
    let bone_names: HashMap<String, usize> =
        exported_names(model.bones.iter().map(|b| b.name.as_str()))
            .into_iter()
            .enumerate()
            .map(|(i, n)| (n, i))
            .collect();
    let mut report = ImportReport::default();
    report.notes.push(
        "Materials and textures in the file are ignored: textures go through CitrusTool-Texture."
            .to_string(),
    );
    let wanted = wanted_meshes(file, &mesh_names, &model, &mut report);
    let mut done = vec![false; model.meshes.len()];
    for (place, _) in &wanted {
        done[*place] = true;
    }
    report.untouched = model
        .meshes
        .iter()
        .zip(&done)
        .filter(|(_, d)| !**d)
        .map(|(m, _)| m.name.clone())
        .collect();
    if let Some(why) = file_refusal(compat) {
        for (_, mesh) in &wanted {
            report.refused.push((mesh.name.clone(), why.clone()));
        }
        return Ok(Imported {
            bytes: bytes.to_vec(),
            report,
        });
    }
    check_skeleton(&model, file, back, &bone_names, &mut report);
    let mut room = Room::new(&bch);
    room.limit = limit;
    let mut patch = BchPatch::new(bytes).map_err(h3d_err)?;
    let mut touched = Vec::new();
    let mut expected: Vec<(usize, usize)> = Vec::new();
    for (place, mesh) in &wanted {
        let place = *place;
        let old = &model.meshes[place];
        let hm = &h.meshes[place];
        let triangles = (old.indices.len() / 3, mesh.indices.len() / 3);
        let vertices = (old.positions.len(), mesh.positions.len());
        let refused = |report: &mut ImportReport, why: String| {
            report.refused.push((mesh.name.clone(), why));
        };
        if mesh.indices.is_empty() {
            refused(
                &mut report,
                "it has no triangles: hide it with its visibility instead".into(),
            );
            continue;
        }
        if let Some(why) = skin_refusal(compat, hm).or_else(|| layout_refusal(hm)) {
            refused(&mut report, why);
            continue;
        }
        let subs = subs_of(hm, &room);
        if let Some(why) = sub_refusal(&subs) {
            refused(&mut report, why);
            continue;
        }
        let mut notes = Vec::new();
        let material = model.materials.get(old.material).ok_or_else(broken)?;
        let encoded = take_vertices(
            mesh,
            file,
            material,
            hm,
            &bone_names,
            back,
            flip_v,
            &mut notes,
        )
        .and_then(|vertices| encode(mesh, &vertices, hm, &subs, &model, &mut notes));
        let encoded = match encoded {
            Ok(e) => e,
            Err(why) => {
                refused(&mut report, why);
                continue;
            }
        };
        let mut encoded = encoded;
        let unmapped = {
            let mapped: Vec<usize> = channels_of(material).iter().map(|(set, _)| *set).collect();
            [!mapped.contains(&0), !mapped.contains(&1)]
        };
        if let Some(old) = stored_vertices(bytes, &room, hm) {
            keep_stored(&mut encoded, old, hm, unmapped, &mut notes);
        }
        let written = encoded.vertices.len() / (hm.layout.stride as usize).max(1);
        // a mesh that cannot be written leaves the file as it was
        let snapshot = patch.clone();
        let appended = match write_mesh(&mut patch, &bch, &room, hm, &subs, &encoded, &mut notes) {
            Ok(n) => n,
            Err(why) => {
                patch = snapshot;
                refused(&mut report, why);
                continue;
            }
        };
        touched.push(place);
        expected.push((place, mesh.indices.len()));
        report.done.push(MeshReport {
            name: mesh.name.clone(),
            vertices: (vertices.0, written),
            triangles,
            level: if appended == 0 {
                Level::InPlace
            } else {
                Level::Appended(appended)
            },
            notes,
        });
    }
    if report
        .done
        .iter()
        .any(|m| matches!(m.level, Level::Appended(_)))
    {
        report
            .notes
            .push("Whether the game takes a grown BCH is not tested yet.".to_string());
    }
    let out = patch.finish().map_err(h3d_err)?;
    super::checked(bytes, &out)?;
    same_except(bytes, &out, name, &touched)
        .map_err(|why| refuse(format!("the import would damage the file: {why}")))?;
    let after = crate::bch::read(&out)?
        .models
        .into_iter()
        .find(|m| m.name == name)
        .ok_or_else(broken)?;
    for (place, indices) in expected {
        let m = after.meshes.get(place).ok_or_else(broken)?;
        if m.indices.len() != indices {
            return Err(refuse(format!("the mesh {} would not read back", m.name)));
        }
    }
    Ok(Imported { bytes: out, report })
}

/// Whether every model, and every mesh of the model `name` but the `touched` ones, reads as it
/// did, by their text (so that a NaN counts as the same).
fn same_except(old: &[u8], new: &[u8], name: &str, touched: &[usize]) -> Result<(), String> {
    let read = |bytes: &[u8]| -> Result<Vec<String>, String> {
        let r = crate::bch::read(bytes).map_err(|e| e.to_string())?;
        let mut out = vec![format!("{:?}", r.failed)];
        for m in r.models {
            if m.name != name {
                out.push(format!("{m:?}"));
                continue;
            }
            out.push(format!("{:?} {:?}", m.materials, m.bones));
            out.extend(m.meshes.iter().enumerate().map(|(i, x)| {
                if touched.contains(&i) {
                    String::new()
                } else {
                    format!("{x:?}")
                }
            }));
        }
        Ok(out)
    };
    if read(old)? != read(new)? {
        return Err("something it did not ask for changed".to_string());
    }
    Ok(())
}

#[cfg(test)]
#[path = "mesh_tests.rs"]
mod tests;
