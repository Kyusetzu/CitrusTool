//! BCH models (compat 0x22) in the neutral form, read through `citrustool-h3d` to the layouts
//! of `docs/research/2026-11-30-bch-struct-survey.md` (survey B). The functions mirror their
//! [`crate::cgfx`] namesakes, so the renderer, the exports, the project and the front ends take
//! BCH as they take CGFX.
//!
//! - **Vertices** are scaled by the float uniforms the vertex list uploads (W0–W11, written
//!   w, z, y, x): positions × W7 + (W3, W2, W1), normals × W6, colours × W4, texture
//!   coordinates × W11 and W10, bone weights × W8; bone indices are taken as stored.
//! - **Skinning** by the submesh's kind: 0, the whole submesh follows its first palette bone
//!   (positions in that bone's space); 1, smooth (positions in model space, weighted bones);
//!   2, rigid (positions in the space of their one bone).
//! - **Materials** render from the combiner and fragment registers their command list stores.
//!   The constant-colour selector only says which colour a stage's constant follows when a
//!   material animation changes it. What the survey leaves `raw` or `bounds-only` stays at the
//!   neutral default: no light tables (which hardware table each LUT name feeds is `raw`), no
//!   lighting switches, texture coordinates untransformed, every mesh shown, no billboard.

use citrustool_h3d::{
    self as h3d, Bch, H3dError, H3dMaterial, H3dMesh, H3dModel, Slot, Support, skeleton::UNIT_SCALE,
};

use crate::ModelError;
use crate::cgfx::{self, Lut};
use crate::scene::{
    Billboard, Blend, Bone, Collapsed, Cull, Factor, MapRole, Mapping, Material, Mesh, Model,
    Stage, TextureMap, Wrap,
};

const WHAT: &str = "BCH";

fn err(e: H3dError) -> ModelError {
    ModelError::format(WHAT, e.to_string())
}

fn bad(why: impl Into<String>) -> ModelError {
    ModelError::format(WHAT, why)
}

/// Whether the file's compat value has its models read; a file without models has none to read
/// in any compat value.
fn gate(bch: &Bch) -> Result<bool, ModelError> {
    let compat = bch.header().compat;
    if h3d::support(compat, Slot::Models) == Support::Read {
        return Ok(true);
    }
    if h3d::head_count(bch.body(), Slot::Models).unwrap_or(0) == 0 {
        return Ok(false);
    }
    Err(err(H3dError::NotReadYet {
        compat,
        slot: Slot::Models,
    }))
}

/// The names of the models in a BCH file.
pub fn model_names(bytes: &[u8]) -> Result<Vec<String>, ModelError> {
    let bch = Bch::parse(bytes).map_err(err)?;
    if !gate(&bch)? {
        return Ok(Vec::new());
    }
    Ok(bch
        .entries(Slot::Models)
        .map_err(err)?
        .into_iter()
        .map(|e| e.name)
        .collect())
}

/// Every model in a BCH file.
pub fn models(bytes: &[u8]) -> Result<Vec<Model>, ModelError> {
    let bch = Bch::parse(bytes).map_err(err)?;
    if !gate(&bch)? {
        return Ok(Vec::new());
    }
    h3d::models(&bch)
        .map_err(err)?
        .into_iter()
        .map(|m| model(bch.body(), m.map_err(err)?))
        .collect()
}

/// The light tables of a BCH file, by "item/sampler". Whether a table's input is taken without
/// its sign is the material's (register 0x1D0), not the table's: `absolute` stays false.
pub fn luts(bytes: &[u8]) -> Result<Vec<(String, Lut)>, ModelError> {
    let bch = Bch::parse(bytes).map_err(err)?;
    let compat = bch.header().compat;
    if h3d::support(compat, Slot::Luts) != Support::Read {
        return Ok(Vec::new());
    }
    Ok(h3d::luts(&bch)
        .map_err(err)?
        .into_iter()
        .map(|(key, t)| {
            let values = t
                .words
                .iter()
                .map(|w| (w & 0xFFF) as f32 / 4095.0)
                .collect();
            (
                key,
                Lut {
                    absolute: false,
                    values,
                },
            )
        })
        .collect())
}

/// How many models the first bytes `head` of a BCH say it holds that this crate reads: 0 for
/// no BCH, a compat value whose models are not read yet, or a file relocated already; `None`
/// when `head` is too short to tell.
pub fn models_known(head: &[u8]) -> Option<usize> {
    if !h3d::is_bch(head) {
        return Some(0);
    }
    let compat = *head.get(4)?;
    let Some(len) = h3d::header_len(compat) else {
        return Some(0);
    };
    if h3d::support(compat, Slot::Models) != Support::Read {
        return Some(0);
    }
    // the model slot's count, at 4 into main
    let len = len as usize;
    if head.len() < len + 8 {
        return None;
    }
    // header flag bit 1: relocated by a loader, its items cannot be read
    if len >= 0x3C && head[len - 4] & 2 != 0 {
        return Some(0);
    }
    Some(h3d::head_count(head, Slot::Models).map_or(0, |n| n as usize))
}

/// Whether the first bytes of a BCH say it holds models this crate reads. When they are too
/// short to tell the answer is yes, and reading the whole file settles it.
pub fn may_hold_models(head: &[u8]) -> bool {
    h3d::is_bch(head) && models_known(head) != Some(0)
}

/// A colour word (R in the low byte) as RGBA.
fn rgba(c: u32) -> [f32; 4] {
    c.to_le_bytes().map(|b| f32::from(b) / 255.0)
}

fn model(body: &[u8], m: H3dModel) -> Result<Model, ModelError> {
    if m.bones.len() > cgfx::MAX_BONES {
        return Err(bad(format!("model {} has too many bones", m.name)));
    }
    let mut bones: Vec<Bone> = m
        .bones
        .iter()
        .map(|b| Bone {
            name: b.name.clone(),
            parent: b.parent.map(usize::from),
            scale: if b.flags & UNIT_SCALE != 0 {
                [1.0; 3]
            } else {
                b.scale
            },
            rotation: b.rotation,
            translation: b.translation,
            world: [[0.0; 4]; 3],
            inverse: b.inverse,
            compensate: false,
            flags: b.flags,
            billboard: Billboard::Off,
        })
        .collect();
    if bones.iter().any(|b| {
        [b.scale, b.rotation, b.translation]
            .iter()
            .flatten()
            .any(|v| !v.is_finite())
    }) {
        return Err(bad(format!(
            "model {}: a bone at an impossible place",
            m.name
        )));
    }
    let worlds = cgfx::world_matrices(&bones)
        .ok_or_else(|| bad(format!("model {}: the bones' parents form a loop", m.name)))?;
    for (bone, world) in bones.iter_mut().zip(worlds) {
        bone.world = world;
    }
    // the model materials in their order, each in the layer of the first mesh that draws it;
    // a copy for each other layer a mesh draws it in
    let mut materials: Vec<Material> = m.materials.iter().map(material).collect();
    let mut layers: Vec<Option<u8>> = vec![None; materials.len()];
    let mut copies: Vec<(usize, u8, usize)> = Vec::new();
    let mut meshes = Vec::with_capacity(m.meshes.len());
    let mut total = 0usize;
    for (i, h) in m.meshes.iter().enumerate() {
        let name = m
            .visibility
            .get(usize::from(h.visibility))
            .cloned()
            .unwrap_or_else(|| format!("mesh {i}"));
        let mut mesh = mesh(body, h, &bones, name)?;
        total += mesh.indices.len();
        if total > cgfx::MAX_INDICES {
            return Err(bad(format!("model {} has too many triangles", m.name)));
        }
        let wanted = usize::from(h.material);
        let first = layers
            .get_mut(wanted)
            .ok_or_else(|| bad("a mesh's material is past the materials"))?;
        mesh.material = match *first {
            None => {
                *first = Some(h.layer);
                materials[wanted].layer = h.layer;
                wanted
            }
            Some(layer) if layer == h.layer => wanted,
            Some(_) => match copies
                .iter()
                .find(|&&(mm, layer, _)| mm == wanted && layer == h.layer)
            {
                Some(&(.., at)) => at,
                None => {
                    let mut copy = materials[wanted].clone();
                    copy.layer = h.layer;
                    materials.push(copy);
                    copies.push((wanted, h.layer, materials.len() - 1));
                    materials.len() - 1
                }
            },
        };
        meshes.push(mesh);
    }
    Ok(Model {
        name: m.name,
        meshes,
        materials,
        bones,
        parts: Vec::new(),
    })
}

fn mesh(body: &[u8], h: &H3dMesh, bones: &[Bone], name: String) -> Result<Mesh, ModelError> {
    let l = &h.layout;
    let w = l.uniforms;
    let read = |input: u8, v: u32| -> Result<Option<[f32; 4]>, ModelError> {
        match l.attribute(input) {
            Some(a) => l
                .get(body, a, v)
                .map(Some)
                .ok_or_else(|| bad("a vertex lies past the file")),
            None => Ok(None),
        }
    };
    let components = |input: u8| l.attribute(input).map_or(0, |a| usize::from(a.components));
    let mut mesh = Mesh {
        name,
        visible: true,
        ..Mesh::default()
    };
    if h.vertices > 0 && l.attribute(0).is_none() {
        return Err(bad("a mesh has no positions"));
    }
    for sub in &h.submeshes {
        let mut indices = Vec::new();
        for d in &sub.draws {
            cgfx::assemble(d.mode, &d.indices, &mut indices)
                .ok_or_else(|| bad("a fan without its centre"))?;
        }
        if mesh.indices.len().saturating_add(indices.len()) > cgfx::MAX_INDICES {
            return Err(bad("a mesh has too many triangles"));
        }
        let palette: Vec<usize> = sub.bones.iter().map(|&b| usize::from(b)).collect();
        if palette.iter().any(|&b| b >= bones.len()) {
            return Err(bad("a submesh names a bone past the skeleton"));
        }
        if !matches!(sub.skinning, 0..=2) {
            return Err(bad(format!("skinning kind {}", sub.skinning)));
        }
        let skinned = !palette.is_empty();
        let mut seen = std::collections::HashMap::new();
        for index in indices {
            if index >= h.vertices {
                return Err(bad("an index past the vertices"));
            }
            if let Some(&known) = seen.get(&index) {
                mesh.indices.push(known);
                continue;
            }
            let new = u32::try_from(mesh.positions.len()).map_err(|_| bad("too many vertices"))?;
            seen.insert(index, new);
            mesh.indices.push(new);
            let raw = read(0, index)?.unwrap_or_default();
            let mut p = [
                raw[0] * w[7] + w[3],
                raw[1] * w[7] + w[2],
                raw[2] * w[7] + w[1],
            ];
            let mut n = read(1, index)?.map(|a| [a[0] * w[6], a[1] * w[6], a[2] * w[6]]);
            let mut joints = [0u16; 4];
            let mut weights = [0.0f32; 4];
            if skinned {
                let ids = read(7, index)?.unwrap_or_default();
                let bone = |e: usize| {
                    let id = ids[e] as usize;
                    palette.get(id).copied().unwrap_or(palette[0])
                };
                match sub.skinning {
                    1 => {
                        let wt = read(8, index)?;
                        for e in 0..components(7).clamp(1, 4) {
                            joints[e] = bone(e) as u16;
                            weights[e] = match wt {
                                Some(wt) => wt[e] * w[8],
                                None if e == 0 => 1.0,
                                None => 0.0,
                            };
                        }
                    }
                    kind => {
                        // kind 0: the first palette bone; kind 2: the vertex's own one
                        joints[0] = if kind == 0 { palette[0] } else { bone(0) } as u16;
                        weights[0] = 1.0;
                        let world = &bones[usize::from(joints[0])].world;
                        if cgfx::determinant(world).abs() < 1e-12 {
                            mesh.collapsed.push(Collapsed {
                                vertex: new,
                                position: p,
                                normal: n.unwrap_or([0.0; 3]),
                            });
                        }
                        p = cgfx::transform(world, p);
                        n = n.map(|a| cgfx::rotate(world, a));
                    }
                }
            }
            if p.iter().any(|v| !v.is_finite()) {
                return Err(bad("a vertex at an impossible place"));
            }
            mesh.positions.push(p);
            if let Some(n) = n {
                mesh.normals.push(n);
            }
            if let Some(c) = read(3, index)? {
                let alpha = if components(3) >= 4 { c[3] * w[4] } else { 1.0 };
                mesh.colors
                    .push([c[0] * w[4], c[1] * w[4], c[2] * w[4], alpha]);
            }
            for (set, (input, scale)) in [(4u8, w[11]), (5, w[10])].into_iter().enumerate() {
                if let Some(c) = read(input, index)? {
                    mesh.uvs[set].push([c[0] * scale, c[1] * scale]);
                }
            }
            if skinned {
                // vertices of a submesh before this one, without bones, hang on the root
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
    Ok(mesh)
}

fn material(h: &H3dMaterial) -> Material {
    let reg = |r: u16| h.register(r);
    let update = reg(0x0E0).unwrap_or(0);
    let mut stages = [Stage::default(); 6];
    for (s, stage) in stages.iter_mut().enumerate() {
        let st = &h.stages[s];
        let nibble = (h.selector >> (4 * s) & 0xF) as usize;
        let mut out = Stage {
            color_scale: cgfx::scale(st.scale),
            alpha_scale: cgfx::scale(st.scale >> 16),
            color_combine: cgfx::combine(st.combine),
            alpha_combine: cgfx::combine(st.combine >> 16),
            constant: rgba(st.constant),
            // the selector's number of a constant; nothing that follows another colour
            constant_source: if nibble <= 5 { nibble } else { usize::MAX },
            buffer_color: s < 4 && update & (1 << (8 + s)) != 0,
            buffer_alpha: s < 4 && update & (1 << (12 + s)) != 0,
            ..Stage::default()
        };
        for i in 0..3 {
            out.color_sources[i] = cgfx::source(st.sources >> (4 * i));
            out.alpha_sources[i] = cgfx::source(st.sources >> (16 + 4 * i));
            out.color_operands[i] = cgfx::color_operand(st.operands >> (4 * i));
            out.alpha_operands[i] = cgfx::alpha_operand(st.operands >> (12 + 4 * i));
        }
        *stage = out;
    }
    let mut blend = Blend {
        enabled: reg(0x100).is_some_and(|v| v >> 8 & 1 == 1),
        src: Factor::One,
        dst: Factor::Zero,
        src_alpha: Factor::One,
        dst_alpha: Factor::Zero,
        equation: 0,
        alpha_equation: 0,
        color: rgba(h.blend_color),
    };
    if let Some(v) = reg(0x101) {
        cgfx::blend_function(&mut blend, v);
    }
    let depth = reg(0x107).unwrap_or(0);
    let units = h.unit_register(0x080).unwrap_or(0);
    let mut out = Material {
        name: h.name.clone(),
        emission: rgba(h.colors[0]),
        ambient: rgba(h.colors[1]),
        diffuse: rgba(h.colors[2]),
        specular: rgba(h.colors[3]),
        specular2: rgba(h.colors[4]),
        stages,
        buffer_color: rgba(reg(0x0FD).unwrap_or(0)),
        alpha_test: cgfx::alpha_test(reg(0x104).unwrap_or(0)),
        blend,
        depth_test: depth & 1 != 0,
        depth_write: depth & (1 << 12) != 0,
        cull: match reg(0x040).unwrap_or(0) & 3 {
            0 => Cull::Never,
            1 => Cull::Front,
            _ => Cull::Back,
        },
        ..Material::default()
    };
    for (unit, texture) in h.textures.iter().enumerate() {
        let Some(texture) = texture else { continue };
        let mut map = TextureMap {
            texture: texture.clone(),
            role: MapRole::Base,
            mapping: Mapping::Uv,
            // unit 2 takes coordinate 1 when register 0x080 bit 13 says so
            uv_set: match unit {
                2 if units & (1 << 13) != 0 => 1,
                u => u,
            },
            scale: [1.0, 1.0],
            rotation: 0.0,
            translation: [0.0, 0.0],
            transform_style: 0,
            matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            wrap_u: Wrap::Repeat,
            wrap_v: Wrap::Repeat,
            linear_mag: true,
            linear_min: true,
            linear_mip: false,
        };
        if let Some(value) = h.unit_register([0x083, 0x093, 0x09B][unit]) {
            map.linear_mag = value & 2 != 0;
            map.linear_min = value & 4 != 0;
            map.wrap_v = cgfx::wrap(value >> 8);
            map.wrap_u = cgfx::wrap(value >> 12);
            map.linear_mip = value & (1 << 24) != 0;
        }
        out.maps[unit] = Some(map);
    }
    cgfx::assign_roles(&mut out, None);
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::export::{self, Format, Options};
    use crate::project::ModelProject;
    use crate::render::{self, Camera, Settings};
    use crate::scene::Model;
    use crate::testing::{cgfx_triangle, project};
    use citrustool_h3d::testing::{bch_model, bch_triangle};
    use citrustool_h3d::{Bch, textures};

    #[test]
    fn a_bch_model_renders_like_its_cgfx_twin() {
        let bch = bch_triangle();
        let t = textures(&Bch::parse(&bch).unwrap()).unwrap().remove(0);
        let pixels = bch[t.offset as usize..(t.offset + t.size) as usize].to_vec();
        let dir = project(&BTreeMap::from([
            ("0000/romfs/a.bch", bch.clone()),
            ("0000/romfs/b.bcres", cgfx_triangle(&pixels)),
        ]));
        let p = ModelProject::open(dir.path()).unwrap();
        let ours = p.models("0000/romfs/a.bch").unwrap();
        let theirs = p.models("0000/romfs/b.bcres").unwrap();
        assert_eq!(ours, theirs);
        assert_eq!(p.model_names("0000/romfs/a.bch").unwrap(), ["tri"]);
        let found = |path: &str, models: &[Model]| {
            let refs: Vec<&Model> = models.iter().collect();
            p.textures(path, &refs, None).unwrap()
        };
        let (a, b) = (
            found("0000/romfs/a.bch", &ours),
            found("0000/romfs/b.bcres", &theirs),
        );
        assert!(a.map.contains_key("tex"));
        assert_eq!(a, b);
        let camera = Camera::framing(&ours[0]);
        let settings = Settings::default();
        let image = render::render(&ours[0], &a, &camera, &settings, 64, 64);
        assert_eq!(
            image,
            render::render(&theirs[0], &b, &camera, &settings, 64, 64)
        );
        // the triangle is drawn: not every pixel is the background
        let empty = render::background_image(&settings, 64, 64);
        assert_ne!(image, empty);
    }

    #[test]
    fn bch_skinning_follows_the_survey() {
        let list = models(&bch_model()).unwrap();
        assert_eq!(list.len(), 1);
        let m = &list[0];
        assert_eq!(m.name, "thing");
        let names: Vec<_> = m.bones.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["root", "arm"]);
        assert_eq!(m.bones[1].parent, Some(0));
        assert_eq!(m.bones[1].world[1][3], 2.0);
        // kind 2 (rigid): positions in the arm's space, moved by its world matrix
        let rigid = &m.meshes[0];
        assert_eq!(rigid.name, "arm");
        assert_eq!(
            rigid.positions,
            [[0.0, 2.0, 0.0], [1.0, 2.0, 0.0], [0.0, 3.0, 0.0]]
        );
        assert_eq!(rigid.joints, [[1, 0, 0, 0]; 3]);
        assert_eq!(rigid.weights, [[1.0, 0.0, 0.0, 0.0]; 3]);
        assert_eq!(rigid.uvs[0][1], [1.0, 0.0]);
        // kind 1 (smooth): positions in model space (× 0.5, + (0, 0, 1)), two weighted bones
        let smooth = &m.meshes[1];
        assert_eq!(smooth.name, "body");
        // vertices in the order the triangles first use them: 0 1 3 2
        assert_eq!(smooth.positions[3], [2.0, 2.0, 1.0]);
        assert_eq!(smooth.joints[0], [0, 1, 0, 0]);
        assert_eq!(smooth.weights[0], [0.5, 0.5, 0.0, 0.0]);
        assert_eq!(smooth.colors[0], [0.25, 0.5, 0.75, 1.0]);
        // a strip 0 1 3 2: (0 1 3) and (3 1 2)
        assert_eq!(smooth.indices.len(), 6);
        // the material: colours, stage 0, the fragment operations
        let mat = &m.materials[smooth.material];
        assert_eq!(mat.name, "skin");
        assert_eq!(
            mat.diffuse,
            [32.0 / 255.0, 64.0 / 255.0, 128.0 / 255.0, 1.0]
        );
        assert_eq!(
            mat.stages[0].color_sources[0],
            crate::scene::Source::Texture(0)
        );
        assert_eq!(mat.stages[0].color_combine, crate::scene::Combine::Modulate);
        assert_eq!(mat.stages[0].constant, [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(mat.alpha_test, crate::scene::AlphaTest::Greater(0x20));
        assert_eq!(mat.cull, crate::scene::Cull::Back);
        assert!(mat.depth_test && mat.depth_write);
        let map = mat.maps[0].as_ref().unwrap();
        assert_eq!(map.texture, "tex");
        assert_eq!(map.wrap_u, crate::scene::Wrap::Mirror);
        assert_eq!(map.wrap_v, crate::scene::Wrap::ClampToEdge);
        // meshes of layer 1 draw with a material of layer 1
        assert_eq!(m.materials[rigid.material].layer, 0);
        assert_eq!(mat.layer, 1);
        // the lookup table
        let tables = luts(&bch_model()).unwrap();
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].0, "LutSet/glow");
        assert_eq!(tables[0].1.values[255], 1.0);
        assert!(!tables[0].1.absolute);
    }

    #[test]
    fn a_bch_model_exports_to_gltf() {
        let list = models(&bch_model()).unwrap();
        let options = Options {
            format: Format::Glb,
            ..Options::default()
        };
        let (out, missing) =
            export::files(&list[0], &crate::render::Textures::default(), &options, &[]).unwrap();
        assert_eq!(missing, ["tex"]);
        let glb = out.iter().find(|o| o.path.ends_with(".glb")).unwrap();
        assert!(glb.bytes.starts_with(b"glTF"));
        let text = String::from_utf8_lossy(&glb.bytes);
        assert!(text.contains("\"joints\""), "the skeleton goes with it");
    }

    #[test]
    fn a_bch_lists_in_the_project() {
        use citrustool_archive::testing::sarc_bytes;
        let textures_only = citrustool_h3d::testing::bch(0x22, &[("t", 8, 8, 0, 1)]);
        let older =
            citrustool_h3d::testing::scene(0x21, 15, &[], &citrustool_h3d::testing::model_scene());
        let sarc = sarc_bytes(
            false,
            0x80,
            &[("m.bch", &bch_model()), ("t.bch", &textures_only)],
        );
        let dir = project(&BTreeMap::from([
            ("0000/romfs/a.bch", bch_model()),
            ("0000/romfs/b.bin", bch_model()),
            ("0000/romfs/old.bch", older),
            ("0000/romfs/t.bch", textures_only.clone()),
            ("0000/romfs/s.sarc", sarc),
            (
                "0000/romfs/p_LZ.bin",
                citrustool_texture::lz11::compress(&bch_model()),
            ),
        ]));
        let p = ModelProject::open(dir.path()).unwrap();
        let want = [
            "0000/romfs/a.bch",
            "0000/romfs/b.bin",
            "0000/romfs/p_LZ.bin",
            "0000/romfs/s.sarc::m.bch",
        ];
        assert_eq!(p.files(), want);
        // a second listing judges from the kept verdicts
        let again = ModelProject::open(dir.path()).unwrap();
        assert_eq!(again.files(), want);
        assert_eq!(p.loose_files(), want[..3]);
        for path in want {
            assert_eq!(p.model_names(path).unwrap(), ["thing"], "{path}");
            assert_eq!(p.models(path).unwrap().len(), 1, "{path}");
        }
        // what lists no models
        assert!(p.model_names("0000/romfs/t.bch").unwrap().is_empty());
        assert!(matches!(
            p.models("0000/romfs/old.bch"),
            Err(crate::ModelError::Format { .. })
        ));
        // the head tells
        let head = &bch_model()[..0x100];
        assert!(may_hold_models(head));
        assert_eq!(models_known(head), Some(1));
        assert!(!may_hold_models(&textures_only));
        assert_eq!(models_known(&textures_only), Some(0));
        assert_eq!(models_known(&bch_model()[..0x40]), None);
        // a BCH of light tables alone is a support file
        let tables = citrustool_h3d::testing::Scene {
            models: Vec::new(),
            luts: citrustool_h3d::testing::model_scene().luts,
        };
        let only = citrustool_h3d::testing::scene(0x22, 15, &[], &tables);
        std::fs::write(dir.path().join("0000/romfs/l.bch"), only).unwrap();
        let p = ModelProject::open(dir.path()).unwrap();
        assert_eq!(p.support_files(), ["0000/romfs/l.bch"]);
        let support = p.support("0000/romfs/l.bch").unwrap();
        assert_eq!(support.light_tables, ["LutSet/glow"]);
        // a BCH is not changed through this crate yet
        assert!(p.save("0000/romfs/a.bch", &bch_model()).is_ok());
        assert!(p.save("0000/romfs/a.bch", b"BCH\0other").is_err());
    }
}
