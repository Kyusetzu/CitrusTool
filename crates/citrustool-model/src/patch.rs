//! Changing a CGFX file by patching it: bytes not asked to change stay as they are, so all that
//! nothing here understands survives. The result is read back before anyone gets it.

use crate::ModelError;
use crate::anim;
use crate::bin::Reader;
use crate::cgfx;
use crate::scene::TextureMap;

/// A colour of a material.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorSlot {
    Emission,
    Ambient,
    Diffuse,
    Specular0,
    Specular1,
    Constant(u8),
    /// The blend colour of the fragment operations: BCH only (material +132 and register
    /// 0x103); a CGFX edit of it is refused.
    Blend,
}

impl ColorSlot {
    /// As the command line and the animations name it.
    pub fn parse(word: &str) -> Option<ColorSlot> {
        let word = word.to_ascii_lowercase();
        Some(match word.as_str() {
            "emission" => ColorSlot::Emission,
            "ambient" => ColorSlot::Ambient,
            "diffuse" => ColorSlot::Diffuse,
            "specular0" => ColorSlot::Specular0,
            "specular1" => ColorSlot::Specular1,
            "blend" => ColorSlot::Blend,
            _ => ColorSlot::Constant(
                word.strip_prefix("constant")?
                    .parse()
                    .ok()
                    .filter(|n| *n < 6)?,
            ),
        })
    }

    /// Its place among the material's colours (the blend colour has none in CGFX).
    fn place(self) -> usize {
        match self {
            ColorSlot::Blend => unreachable!("refused before it is placed"),
            ColorSlot::Emission => 0,
            ColorSlot::Ambient => 1,
            ColorSlot::Diffuse => 2,
            ColorSlot::Specular0 => 3,
            ColorSlot::Specular1 => 4,
            ColorSlot::Constant(n) => 5 + usize::from(n),
        }
    }

    /// The number a combiner stage knows it by.
    fn stage_number(self) -> u32 {
        match self {
            ColorSlot::Constant(n) => u32::from(n),
            // no stage follows it
            ColorSlot::Blend => u32::MAX,
            other => 6 + other.place() as u32,
        }
    }
}

/// A change of a material's colour.
#[derive(Debug, Clone, PartialEq)]
pub struct ColorEdit {
    pub material: String,
    pub slot: ColorSlot,
    pub rgba: [f32; 4],
}

/// A change of a texture unit's transform.
#[derive(Debug, Clone, PartialEq)]
pub struct MapEdit {
    pub material: String,
    pub unit: usize,
    pub scale: [f32; 2],
    pub rotation: f32,
    pub translation: [f32; 2],
}

/// What can change without anything growing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Edits {
    pub colors: Vec<ColorEdit>,
    pub maps: Vec<MapEdit>,
    /// Meshes by name, shown or not.
    pub shown: Vec<(String, bool)>,
}

impl Edits {
    pub fn is_empty(&self) -> bool {
        self.colors.is_empty() && self.maps.is_empty() && self.shown.is_empty()
    }
}

fn refuse(why: impl Into<String>) -> ModelError {
    ModelError::Export(why.into())
}

fn broken() -> ModelError {
    refuse("the file is not as its model says")
}

/// Bytes to change; a place outside them is an error.
pub(crate) struct Patch {
    pub bytes: Vec<u8>,
}

impl Patch {
    pub fn u8(&mut self, at: usize, v: u8) -> Result<(), ModelError> {
        *self.bytes.get_mut(at).ok_or_else(broken)? = v;
        Ok(())
    }

    pub fn u32(&mut self, at: usize, v: u32) -> Result<(), ModelError> {
        let end = at.checked_add(4).ok_or_else(broken)?;
        self.bytes
            .get_mut(at..end)
            .ok_or_else(broken)?
            .copy_from_slice(&v.to_le_bytes());
        Ok(())
    }

    pub fn f32(&mut self, at: usize, v: f32) -> Result<(), ModelError> {
        if !v.is_finite() {
            return Err(refuse("a value is not a number"));
        }
        self.u32(at, v.to_bits())
    }

    pub fn floats(&mut self, at: usize, values: &[f32]) -> Result<(), ModelError> {
        for (i, v) in values.iter().enumerate() {
            self.f32(at + 4 * i, *v)?;
        }
        Ok(())
    }
}

/// Where the model of this name starts.
pub(crate) fn model_at(r: &Reader, name: &str) -> Result<usize, ModelError> {
    let data = cgfx::data_block(r)?;
    r.dict(data + 8)
        .ok_or_else(broken)?
        .into_iter()
        .find(|(n, _)| n == name)
        .map(|(_, at)| at)
        .ok_or_else(|| refuse(format!("the file holds no model {name}")))
}

/// A colour as the file packs it.
pub(crate) fn packed(rgba: [f32; 4]) -> [u8; 4] {
    rgba.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// The word of a command list that holds a register's value: each entry is a value, a header with
/// the register and how many more follow, and those, padded to 8 bytes.
fn register_word(words: &[u32], wanted: u16) -> Option<usize> {
    let mut i = 0;
    while let Some(&header) = words.get(i + 1) {
        let register = (header & 0xFFFF) as u16;
        let extra = ((header >> 20) & 0x7FF) as usize;
        let consecutive = header >> 31 != 0;
        if register == wanted {
            return Some(i);
        }
        if consecutive && wanted > register && usize::from(wanted - register) <= extra {
            return Some(i + 1 + usize::from(wanted - register));
        }
        i += 2 + extra;
        if i % 2 != 0 {
            i += 1;
        }
    }
    None
}

const STAGE_REGISTERS: [u16; 6] = [0xC0, 0xC8, 0xD0, 0xD8, 0xF0, 0xF8];
/// A material's fragment shader is linked from here.
const FRAGMENT_SHADER: usize = 0x288;
/// A material's colours, as floats and as packed bytes.
const COLORS: usize = 0x24;
const PACKED: usize = 0xD4;

fn edit_color(r: &Reader, p: &mut Patch, material: usize, e: &ColorEdit) -> Result<(), ModelError> {
    if e.slot == ColorSlot::Blend {
        return Err(refuse(
            "the blend colour of a CGFX material: not written yet",
        ));
    }
    let place = material + COLORS + 16 * e.slot.place();
    let old = r.vec4(place).ok_or_else(broken)?;
    p.floats(place, &e.rgba)?;
    let mut bytes = packed(e.rgba);
    // some packed alphas stay 0 whatever the float says: what is not changed stays as it was
    if old[3] == e.rgba[3] {
        bytes[3] = r
            .u8(material + PACKED + 4 * e.slot.place() + 3)
            .ok_or_else(broken)?;
    }
    let packed_at = material + PACKED + 4 * e.slot.place();
    for (i, b) in bytes.iter().enumerate() {
        p.u8(packed_at + i, *b)?;
    }
    let shader = r.pointer(material + FRAGMENT_SHADER).ok_or_else(broken)?;
    for (s, register) in STAGE_REGISTERS.iter().enumerate() {
        let env = shader + 0x2C + 28 * s;
        if r.u32(env).ok_or_else(broken)? != e.slot.stage_number() {
            continue;
        }
        let words: Vec<u32> = (0..6)
            .map(|i| r.u32(env + 4 + 4 * i))
            .collect::<Option<_>>()
            .ok_or_else(broken)?;
        // a stage without commands has no copy to keep in step
        if let Some(word) = register_word(&words, register + 3) {
            p.u32(env + 4 + 4 * word, u32::from_le_bytes(packed(e.rgba)))?;
        }
    }
    Ok(())
}

fn edit_map(r: &Reader, p: &mut Patch, material: usize, e: &MapEdit) -> Result<(), ModelError> {
    if e.unit > 2 {
        return Err(refuse(format!("a material has no texture unit {}", e.unit)));
    }
    if r.pointer(material + 0x274 + 4 * e.unit).is_none() {
        return Err(refuse(format!(
            "{} has no map on texture unit {}",
            e.material, e.unit
        )));
    }
    let coord = material + 0x16C + 88 * e.unit;
    let map = TextureMap {
        scale: e.scale,
        rotation: e.rotation,
        translation: e.translation,
        transform_style: r.u32(coord + 0xC).ok_or_else(broken)?,
        ..TextureMap::default()
    };
    p.floats(coord + 0x10, &e.scale)?;
    p.f32(coord + 0x18, e.rotation)?;
    p.floats(coord + 0x1C, &e.translation)?;
    let m = map.computed_matrix();
    for (row, values) in m.iter().enumerate() {
        let at = coord + 0x28 + 16 * row;
        p.f32(at, values[0])?;
        p.f32(at + 4, values[1])?;
        p.f32(at + 12, values[2])?;
    }
    Ok(())
}

/// The changed file. Nothing to change gives the same bytes back.
pub fn edit(bytes: &[u8], model: &str, edits: &Edits) -> Result<Vec<u8>, ModelError> {
    let r = Reader::new(bytes);
    let at = model_at(&r, model)?;
    let mut p = Patch {
        bytes: bytes.to_vec(),
    };
    let materials = r.dict(at + 0xBC).ok_or_else(broken)?;
    let find = |name: &str| {
        materials
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, m)| *m)
            .ok_or_else(|| refuse(format!("{model} has no material {name}")))
    };
    for e in &edits.colors {
        edit_color(&r, &mut p, find(&e.material)?, e)?;
    }
    for e in &edits.maps {
        edit_map(&r, &mut p, find(&e.material)?, e)?;
    }
    let meshes = r.pointers(at + 0xB4).ok_or_else(broken)?;
    for (name, shown) in &edits.shown {
        let mut found = false;
        for (i, m) in meshes.iter().enumerate() {
            let own = r
                .name(m + 0x70)
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| format!("mesh {i}"));
            if &own == name {
                p.u8(m + 0x24, u8::from(*shown))?;
                found = true;
            }
        }
        if !found {
            return Err(refuse(format!("{model} has no mesh {name}")));
        }
    }
    checked(bytes, p.bytes)
}

/// What the changes make of a model as read: the same a saved file reads as, to show them first.
pub fn apply_to_model(model: &mut crate::scene::Model, edits: &Edits) {
    for e in &edits.colors {
        for m in model.materials.iter_mut().filter(|m| m.name == e.material) {
            match e.slot {
                ColorSlot::Emission => m.emission = e.rgba,
                ColorSlot::Ambient => m.ambient = e.rgba,
                ColorSlot::Diffuse => m.diffuse = e.rgba,
                ColorSlot::Specular0 => m.specular = e.rgba,
                ColorSlot::Specular1 => m.specular2 = e.rgba,
                ColorSlot::Constant(_) => {}
                // refused by the CGFX save, and a BCH is shown from its saved bytes
                // ([`crate::bch_write::preview`])
                ColorSlot::Blend => continue,
            }
            let number = e.slot.stage_number() as usize;
            for stage in m.stages.iter_mut().filter(|s| s.constant_source == number) {
                stage.constant = e.rgba;
            }
        }
    }
    for e in &edits.maps {
        let wanted = model.materials.iter_mut().filter(|m| m.name == e.material);
        for map in wanted.filter_map(|m| m.maps.get_mut(e.unit)?.as_mut()) {
            map.scale = e.scale;
            map.rotation = e.rotation;
            map.translation = e.translation;
            map.matrix = map.computed_matrix();
        }
    }
    for (name, shown) in &edits.shown {
        for mesh in model.meshes.iter_mut().filter(|m| &m.name == name) {
            mesh.visible = *shown;
        }
    }
}

/// The new bytes, if they read as well as the old ones did.
pub(crate) fn checked(old: &[u8], new: Vec<u8>) -> Result<Vec<u8>, ModelError> {
    let wrong = |what: &str| refuse(format!("the changed file would not read back: {what}"));
    let before = cgfx::models(old)?;
    let after = cgfx::models(&new).map_err(|_| wrong("its models"))?;
    let names = |list: &[crate::scene::Model]| -> Vec<String> {
        list.iter().map(|m| m.name.clone()).collect()
    };
    if names(&before) != names(&after) {
        return Err(wrong("its models"));
    }
    if anim::animations(old).is_ok() && anim::animations(&new).is_err() {
        return Err(wrong("its animations"));
    }
    if cgfx::luts(old).is_ok() && cgfx::luts(&new).is_err() {
        return Err(wrong("its light tables"));
    }
    let textures = citrustool_texture::cgfx::textures;
    if textures(old).is_ok() && textures(&new).is_err() {
        return Err(wrong("its textures"));
    }
    Ok(new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;

    fn diffuse(rgba: [f32; 4]) -> Edits {
        Edits {
            colors: vec![ColorEdit {
                material: "skin_material".into(),
                slot: ColorSlot::Diffuse,
                rgba,
            }],
            ..Edits::default()
        }
    }

    #[test]
    fn nothing_to_change_gives_the_same_bytes() {
        let bytes = testing::cgfx_model();
        assert_eq!(edit(&bytes, "thing", &Edits::default()).unwrap(), bytes);
    }

    #[test]
    fn a_colour_changes_in_every_copy_and_nothing_else() {
        let bytes = testing::cgfx_model();
        let rgba = [0.5, 0.25, 1.0, 1.0];
        let new = edit(&bytes, "thing", &diffuse(rgba)).unwrap();
        assert_eq!(new.len(), bytes.len());
        let model = cgfx::models(&new).unwrap().remove(0);
        assert_eq!(model.materials[0].diffuse, rgba);
        let was = cgfx::models(&bytes).unwrap().remove(0);
        assert_eq!(model.materials[0].emission, was.materials[0].emission);
        assert_eq!(model.meshes, was.meshes, "the shapes are not touched");
        let r = Reader::new(&new);
        let at = model_at(&r, "thing").unwrap();
        let m = r.dict(at + 0xBC).unwrap()[0].1;
        assert_eq!(r.u8(m + PACKED + 8).unwrap(), 128, "packed");
        let changed = bytes.iter().zip(&new).filter(|(a, b)| a != b).count();
        assert!(changed <= 8 + 8 + 4 * 6, "{changed} bytes");
    }

    #[test]
    fn a_stage_using_the_colour_gets_it_in_its_commands() {
        let bytes = testing::cgfx_stage_on_constant(2);
        let e = Edits {
            colors: vec![ColorEdit {
                material: "m".into(),
                slot: ColorSlot::Constant(2),
                rgba: [1.0, 0.0, 0.0, 1.0],
            }],
            ..Edits::default()
        };
        let new = edit(&bytes, "plain", &e).unwrap();
        let r = Reader::new(&new);
        let at = model_at(&r, "plain").unwrap();
        let m = r.dict(at + 0xBC).unwrap()[0].1;
        let shader = r.pointer(m + FRAGMENT_SHADER).unwrap();
        let env = shader + 0x2C;
        assert_eq!(r.u32(env + 4 + 16).unwrap(), 0xFF00_00FF, "stage 0");
        let other = shader + 0x2C + 28;
        assert_eq!(
            r.u32(other + 4 + 16).unwrap(),
            0x1111_1111,
            "stage 1 uses another"
        );
    }

    #[test]
    fn a_register_is_found_in_a_command_list() {
        let words = [1, 0x804F_00C0, 2, 3, 4, 5];
        assert_eq!(register_word(&words, 0xC0), Some(0));
        assert_eq!(register_word(&words, 0xC3), Some(4));
        assert_eq!(register_word(&words, 0xC5), None);
        assert_eq!(register_word(&[], 0xC0), None);
        // one value each, then the register wanted
        let words = [1, 0x000F_00C0, 2, 0x000F_00C3];
        assert_eq!(register_word(&words, 0xC3), Some(2));
    }

    #[test]
    fn a_transform_comes_back_with_its_matrix() {
        let bytes = testing::cgfx_model();
        let e = Edits {
            maps: vec![MapEdit {
                material: "skin_material".into(),
                unit: 0,
                scale: [2.0, 3.0],
                rotation: 0.5,
                translation: [0.25, 0.75],
            }],
            ..Edits::default()
        };
        let new = edit(&bytes, "thing", &e).unwrap();
        let model = cgfx::models(&new).unwrap().remove(0);
        let map = model.materials[0].maps[0].as_ref().unwrap();
        assert_eq!(map.scale, [2.0, 3.0]);
        assert_eq!(map.rotation, 0.5);
        assert_eq!(map.translation, [0.25, 0.75]);
        assert_eq!(map.matrix, map.computed_matrix());
    }

    #[test]
    fn a_mesh_can_be_shown_or_hidden() {
        let bytes = testing::cgfx_model();
        let e = Edits {
            shown: vec![("arm".into(), false), ("extra".into(), true)],
            ..Edits::default()
        };
        let model = cgfx::models(&edit(&bytes, "thing", &e).unwrap())
            .unwrap()
            .remove(0);
        assert!(!model.meshes[0].visible);
        assert!(model.meshes[2].visible);
    }

    #[test]
    fn what_does_not_exist_is_refused_by_name() {
        let bytes = testing::cgfx_model();
        let message = |model: &str, e: &Edits| edit(&bytes, model, e).unwrap_err().to_string();
        assert!(message("nope", &Edits::default()).contains("no model nope"));
        let mut e = diffuse([1.0; 4]);
        e.colors[0].material = "gone".into();
        assert!(message("thing", &e).contains("no material gone"));
        let e = Edits {
            shown: vec![("gone".into(), true)],
            ..Edits::default()
        };
        assert!(message("thing", &e).contains("no mesh gone"));
        let e = diffuse([f32::NAN; 4]);
        assert!(message("thing", &e).contains("not a number"));
    }

    #[test]
    fn colour_names_parse() {
        assert_eq!(ColorSlot::parse("Diffuse"), Some(ColorSlot::Diffuse));
        assert_eq!(ColorSlot::parse("constant5"), Some(ColorSlot::Constant(5)));
        assert_eq!(ColorSlot::parse("constant6"), None);
        assert_eq!(ColorSlot::parse("x"), None);
    }

    #[test]
    fn a_broken_file_gives_an_error_not_a_panic() {
        let good = testing::cgfx_model();
        for len in (0..good.len()).step_by(7) {
            let _ = edit(&good[..len], "thing", &diffuse([1.0; 4]));
        }
        for at in (0..good.len()).step_by(3) {
            let mut bytes = good.clone();
            bytes[at] ^= 0xFF;
            let _ = edit(&bytes, "thing", &diffuse([1.0; 4]));
        }
    }

    #[test]
    fn what_is_shown_first_is_what_a_saved_file_reads_as() {
        let bytes = testing::cgfx_model();
        let mut edits = diffuse([0.5, 0.25, 1.0, 1.0]);
        edits.maps.push(MapEdit {
            material: "skin_material".into(),
            unit: 0,
            scale: [2.0, 3.0],
            rotation: 0.5,
            translation: [0.25, 0.75],
        });
        edits.shown.push(("arm".into(), false));
        let saved = cgfx::models(&edit(&bytes, "thing", &edits).unwrap())
            .unwrap()
            .remove(0);
        let mut shown = cgfx::models(&bytes).unwrap().remove(0);
        apply_to_model(&mut shown, &edits);
        assert_eq!(shown, saved);
    }

    #[test]
    fn a_blend_change_is_not_shown_on_a_cgfx() {
        let bytes = testing::cgfx_model();
        let mut model = cgfx::models(&bytes).unwrap().remove(0);
        let was = model.materials[0].blend.color;
        let e = Edits {
            colors: vec![ColorEdit {
                material: "skin_material".into(),
                slot: ColorSlot::Blend,
                rgba: [0.0, 1.0, 0.0, 1.0],
            }],
            ..Edits::default()
        };
        apply_to_model(&mut model, &e);
        assert_eq!(model.materials[0].blend.color, was, "its save refuses it");
        assert!(edit(&bytes, "thing", &e).is_err());
    }

    #[test]
    fn a_transform_of_a_unit_without_a_map_is_refused() {
        let e = Edits {
            maps: vec![MapEdit {
                material: "skin_material".into(),
                unit: 2,
                scale: [1.0, 1.0],
                rotation: 0.0,
                translation: [0.0, 0.0],
            }],
            ..Edits::default()
        };
        let why = edit(&testing::cgfx_model(), "thing", &e)
            .unwrap_err()
            .to_string();
        assert!(why.contains("no map"), "{why}");
    }
}
