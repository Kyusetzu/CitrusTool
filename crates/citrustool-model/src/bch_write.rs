//! Changing a BCH's materials and mesh visibility in place (level A: no length or pointer
//! changes), to the layouts of survey B (`docs/research/2026-11-30-bch-struct-survey.md`).
//!
//! - **Colours** are RGBA8 words (R in the low byte) of the material parameters: emission,
//!   ambient, diffuse, specular 0 and 1 at +88…+104, the six constants at +108…+128, the blend
//!   colour at +132. Material parameters have one layout in 0x07, 0x08, 0x20, 0x21 and 0x22
//!   (table 9); 0x04's are not read yet, so its edits are refused.
//! - **Command words** that carry a colour change with it: each combiner stage constant
//!   (0x0C3, 0x0CB, 0x0D3, 0x0DB, 0x0F3, 0x0FB) whose +192 selector nibble picks the constant
//!   (nibble 11 in stages 4–5, a scene colour, is never touched), and 0x103 for the blend
//!   colour. Only a word that holds the old colour is written; one that already differs (some
//!   0x22 stage constants do) stays as it was and is reported.
//! - **Visibility** (§12.1, proven for 0x22 alone; elsewhere refused as not read yet): mesh +4
//!   picks a bit of the model's bit set; set means drawn. The bit is shared by every mesh on
//!   it: all of them change, and the meshes of another name that change along are reported. A
//!   bit set another model's range reaches is refused.
//! - **Shared lists:** a stage word that another material's command list reaches (the same
//!   list or an overlapping one, by slot 1) is left as it was and reported.
//! - **Texture transforms** (§12.2): their meaning is `raw`, so every edit of one is refused.
//! - **Meshes** from glTF go back in place through [`import`] (§12.3, §12.4).

use citrustool_h3d::{self as h3d, Bch, BchPatch, H3dError, Section, Slot};

pub mod anim;
mod mesh;
pub use mesh::import;

use crate::ModelError;
use crate::bch::mesh_name;
use crate::patch::{ColorSlot, Edits, packed};

/// A changed BCH and what the change left or touched besides what was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edited {
    pub bytes: Vec<u8>,
    /// Stale stage constants and blend-colour words left as they were, and meshes that
    /// changed along through a shared visibility bit.
    pub notes: Vec<String>,
}

fn refuse(why: impl Into<String>) -> ModelError {
    ModelError::Export(why.into())
}

fn h3d_err(e: H3dError) -> ModelError {
    ModelError::format("BCH", e.to_string())
}

/// The changed file. Nothing to change gives the same bytes back.
pub fn edit(bytes: &[u8], model: &str, edits: &Edits) -> Result<Vec<u8>, ModelError> {
    edit_noted(bytes, model, edits).map(|e| e.bytes)
}

/// The combiner stage constant registers, stage 0 to 5.
const STAGE_CONSTANTS: [u16; 6] = [0x0C3, 0x0CB, 0x0D3, 0x0DB, 0x0F3, 0x0FB];
/// The blend colour register.
const BLEND_COLOR: u16 = 0x103;

fn word_at(bytes: &[u8], at: usize) -> Result<u32, ModelError> {
    at.checked_add(4)
        .and_then(|end| bytes.get(at..end))
        .map(|w| u32::from_le_bytes(w.try_into().expect("four bytes")))
        .ok_or_else(|| refuse("the file is not as its model says"))
}

/// [`edit`], with what it left as it was or changed along.
pub fn edit_noted(bytes: &[u8], model: &str, edits: &Edits) -> Result<Edited, ModelError> {
    let bch = Bch::parse(bytes).map_err(h3d_err)?;
    let compat = bch.header().compat;
    let names = bch.entries(Slot::Models).map_err(h3d_err)?;
    let all = h3d::models(&bch).map_err(h3d_err)?;
    // by its own name, as the models read give it; one that fails says why
    let m = match all.iter().flatten().find(|m| m.name == model) {
        Some(m) => m,
        None => {
            return Err(names
                .iter()
                .zip(&all)
                .find_map(|(e, m)| (e.name == model).then(|| m.as_ref().err()).flatten())
                .map(|e| h3d_err(e.clone()))
                .unwrap_or_else(|| refuse(format!("the file holds no model {model}"))));
        }
    };
    if edits.is_empty() {
        return Ok(Edited {
            bytes: bytes.to_vec(),
            notes: Vec::new(),
        });
    }
    if h3d::support(compat, Slot::Materials) != h3d::Support::Read {
        return Err(refuse(format!(
            "BCH {compat:#04x}: materials: not read yet"
        )));
    }
    // 0x04's parameters lie elsewhere than 0x22's (survey §13.6), and its colours are not read:
    // the writer knows 0x22's places only
    if compat == 0x04 {
        return Err(refuse("BCH 0x04: material edits: not written yet"));
    }
    if !edits.maps.is_empty() {
        return Err(refuse("texture transforms: not read yet"));
    }
    let main = bch.span(Section::Main).offset as usize;
    let commands = bch.span(Section::Commands).offset as usize;
    // every material parameter item's command list (slot 1, so also those of models that fail
    // to read), as (item, file range): a word another list reaches changes that one too
    let lists: Vec<(u32, std::ops::Range<usize>)> = bch
        .entries(Slot::Materials)
        .map_err(h3d_err)?
        .iter()
        .filter_map(|e| {
            let at = main.checked_add(e.offset as usize)?;
            let start = word_at(bytes, at.checked_add(200)?).ok()? as usize;
            let words = word_at(bytes, at.checked_add(204)?).ok()? as usize;
            let from = commands.checked_add(start)?;
            Some((e.offset, from..from.checked_add(words.checked_mul(4)?)?))
        })
        .collect();
    // every model item's bit set (0x22: offset +124, n +128), as a file range
    let bit_sets: Vec<(u32, std::ops::Range<usize>)> = names
        .iter()
        .filter_map(|e| {
            let at = main.checked_add(e.offset as usize)?;
            let set = word_at(bytes, at.checked_add(124)?).ok()? as usize;
            let n = word_at(bytes, at.checked_add(128)?).ok()? as usize;
            let from = main.checked_add(set)?;
            (n > 0).then(|| (e.offset, from..from.saturating_add(4 * n.div_ceil(32))))
        })
        .collect();
    let own_item = names
        .iter()
        .zip(&all)
        .find(|(_, x)| x.as_ref().is_ok_and(|x| std::ptr::eq(x, m)))
        .map(|(e, _)| e.offset);
    let mut patch = BchPatch::new(bytes).map_err(h3d_err)?;
    let mut notes = Vec::new();
    for e in &edits.colors {
        let material = m
            .materials
            .iter()
            .find(|x| x.name == e.material)
            .ok_or_else(|| refuse(format!("{model} has no material {}", e.material)))?;
        let p = material
            .params
            .as_ref()
            .ok_or_else(|| refuse(format!("BCH {compat:#04x}: materials: not read yet")))?;
        if !e.rgba.iter().all(|v| v.is_finite()) {
            return Err(refuse("a value is not a number"));
        }
        let new = u32::from_le_bytes(packed(e.rgba));
        let base = main + p.at as usize;
        // the item's word, and the registers that carry it: (what, register)
        let (item, registers): (usize, Vec<(String, u16)>) = match e.slot {
            ColorSlot::Emission => (base + 88, Vec::new()),
            ColorSlot::Ambient => (base + 92, Vec::new()),
            ColorSlot::Diffuse => (base + 96, Vec::new()),
            ColorSlot::Specular0 => (base + 100, Vec::new()),
            ColorSlot::Specular1 => (base + 104, Vec::new()),
            ColorSlot::Constant(n) if n < 6 => (
                base + 108 + 4 * usize::from(n),
                // nibble 11 (a scene colour) never equals a constant's number
                (0..6)
                    .filter(|&s| p.selector >> (4 * s) & 0xF == u32::from(n))
                    .map(|s| (format!("stage {s} constant"), STAGE_CONSTANTS[s]))
                    .collect(),
            ),
            ColorSlot::Constant(n) => {
                return Err(refuse(format!("a material has no constant {n}")));
            }
            ColorSlot::Blend => (
                base + 132,
                vec![("blend colour (0x103)".to_string(), BLEND_COLOR)],
            ),
        };
        let old = word_at(patch.bytes(), item)?;
        patch.put(item, &new.to_le_bytes()).map_err(h3d_err)?;
        let list = commands + p.list.0 as usize;
        let shared_word = |at: usize| {
            lists
                .iter()
                .any(|(item, r)| *item != p.at && r.start < at + 4 && at < r.end)
        };
        for (what, register) in registers {
            let words = h3d::command_words(patch.bytes(), list, p.list.1 as usize, register)
                .map_err(h3d_err)?;
            for w in words {
                let now = word_at(patch.bytes(), w.at)?;
                let why = if shared_word(w.at) {
                    "its command list is shared with another material"
                } else if !w.whole() {
                    "its command writes only part of the register"
                } else if now != old {
                    "it did not hold the old colour"
                } else {
                    patch.put(w.at, &new.to_le_bytes()).map_err(h3d_err)?;
                    continue;
                };
                if now != new {
                    notes.push(format!("{}: {what} left as it was: {why}", e.material));
                }
            }
        }
    }
    for (name, shown) in &edits.shown {
        let on: Vec<usize> = (0..m.meshes.len())
            .filter(|&i| mesh_name(m, i) == *name)
            .collect();
        if on.is_empty() {
            return Err(refuse(format!("{model} has no mesh {name}")));
        }
        if compat != 0x22 {
            return Err(refuse("visibility: not read yet"));
        }
        // the meshes of other names that share a bit with these: they change too
        let mut along: Vec<String> = Vec::new();
        for i in on.iter().copied() {
            let h = &m.meshes[i];
            let (Some(set), Some(_)) = (m.bit_set, m.shown(h)) else {
                return Err(refuse(format!(
                    "mesh {name}: its visibility bit is not read"
                )));
            };
            let bit = usize::from(h.visibility);
            let at = main + set as usize + bit / 8;
            if bit_sets
                .iter()
                .any(|(item, r)| Some(*item) != own_item && r.contains(&at))
            {
                return Err(refuse(format!(
                    "mesh {name}: its visibility bit set is shared with another model"
                )));
            }
            let byte = *patch
                .bytes()
                .get(at)
                .ok_or_else(|| refuse("the file is not as its model says"))?;
            let flag = 1u8 << (bit % 8);
            let byte = if *shown { byte | flag } else { byte & !flag };
            patch.put(at, &[byte]).map_err(h3d_err)?;
            for (j, other) in m.meshes.iter().enumerate() {
                let other_name = mesh_name(m, j);
                if other.visibility == h.visibility
                    && other_name != *name
                    && !along.contains(&other_name)
                {
                    along.push(other_name);
                }
            }
        }
        if !along.is_empty() {
            let mut list = along.iter().take(4).cloned().collect::<Vec<_>>().join(", ");
            if along.len() > 4 {
                list.push_str(&format!(" and {} more", along.len() - 4));
            }
            notes.push(format!(
                "{name} shares its visibility bit: {list} {} {} too",
                if along.len() == 1 { "is" } else { "are" },
                if *shown { "shown" } else { "hidden" }
            ));
        }
    }
    let new = patch.finish().map_err(h3d_err)?;
    checked(bytes, &new)?;
    Ok(Edited { bytes: new, notes })
}

/// The model `model` as the file changed by `edits` will read: what the save leaves as it was
/// (a stale stage constant) is shown as it was, and what it refuses is refused here.
pub fn preview(
    bytes: &[u8],
    model: &str,
    edits: &Edits,
) -> Result<crate::scene::Model, ModelError> {
    let new = edit(bytes, model, edits)?;
    crate::bch::read(&new)?
        .models
        .into_iter()
        .find(|m| m.name == model)
        .ok_or_else(|| refuse(format!("the file holds no model {model}")))
}

/// Refuses new bytes whose models read worse than the old ones did.
fn checked(old: &[u8], new: &[u8]) -> Result<(), ModelError> {
    let wrong = || refuse("the changed file would not read back: its models");
    let before = crate::bch::read(old)?;
    let after = crate::bch::read(new).map_err(|_| wrong())?;
    let names = |r: &crate::bch::BchModels| -> Vec<String> {
        r.models.iter().map(|m| m.name.clone()).collect()
    };
    if names(&before) != names(&after) || after.failed.len() > before.failed.len() {
        return Err(wrong());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::patch::{ColorEdit, MapEdit};
    use citrustool_h3d::H3dModel;
    use citrustool_h3d::testing::{self, MaterialSpec, Scene, scene};

    const READ: [u8; 5] = [0x07, 0x08, 0x20, 0x21, 0x22];

    fn file(compat: u8, s: &Scene) -> Vec<u8> {
        scene(compat, 15, &[("tex", 8, 8, 0, 1)], s)
    }

    fn colour(material: &str, slot: ColorSlot, rgba: [f32; 4]) -> Edits {
        Edits {
            colors: vec![ColorEdit {
                material: material.into(),
                slot,
                rgba,
            }],
            ..Edits::default()
        }
    }

    fn model_of(b: &[u8]) -> H3dModel {
        let bch = Bch::parse(b).unwrap();
        h3d::models(&bch).unwrap().remove(0).unwrap()
    }

    fn word(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    /// The file position of the first material's parameters, and of its command list.
    fn places(b: &[u8]) -> (usize, usize, usize) {
        let bch = Bch::parse(b).unwrap();
        let m = model_of(b);
        let p = m.materials[0].params.as_ref().unwrap();
        let main = bch.span(Section::Main).offset as usize;
        let commands = bch.span(Section::Commands).offset as usize;
        (
            main + p.at as usize,
            commands + p.list.0 as usize,
            p.list.1 as usize,
        )
    }

    /// The words of the first material's list that write `register`.
    fn register_words(b: &[u8], register: u16) -> Vec<usize> {
        let (_, list, words) = places(b);
        h3d::command_words(b, list, words, register)
            .unwrap()
            .into_iter()
            .map(|w| w.at)
            .collect()
    }

    fn changed_bytes(a: &[u8], b: &[u8]) -> Vec<usize> {
        assert_eq!(a.len(), b.len(), "in place");
        (0..a.len()).filter(|&i| a[i] != b[i]).collect()
    }

    #[test]
    fn a_bch_colour_edit_writes_the_item_and_reads_back() {
        let slots = [
            ColorSlot::Emission,
            ColorSlot::Ambient,
            ColorSlot::Diffuse,
            ColorSlot::Specular0,
            ColorSlot::Specular1,
        ];
        let rgba = [0.2, 0.4, 0.6, 0.8];
        let packed = u32::from_le_bytes([51, 102, 153, 204]);
        for compat in READ {
            let b = file(compat, &testing::model_scene());
            let (params, ..) = places(&b);
            for (i, slot) in slots.into_iter().enumerate() {
                let new = edit(&b, "thing", &colour("skin", slot, rgba)).unwrap();
                let at = params + 88 + 4 * i;
                assert_eq!(word(&new, at), packed, "{compat:#x} {slot:?}");
                assert!(
                    changed_bytes(&b, &new)
                        .iter()
                        .all(|c| (at..at + 4).contains(c)),
                    "{compat:#x} {slot:?}: only the word"
                );
                let p = model_of(&new).materials[0].params.clone().unwrap();
                assert_eq!(p.colors.unwrap()[i], packed);
                let read = crate::bch::models(&new).unwrap().remove(0);
                let m = &read.materials[0];
                let got = [m.emission, m.ambient, m.diffuse, m.specular, m.specular2][i];
                assert_eq!(got, rgba.map(|v| (v * 255.0f32).round() / 255.0));
            }
        }
    }

    /// Stage s takes constant `selector[s]`; constants 2 and 5 hold the same colour, so stage 4
    /// (nibble 11, a scene colour, whose register the fixture fills from constant 5) holds the
    /// old colour of both.
    fn selector_scene() -> Scene {
        let mut s = testing::model_scene();
        let m = &mut s.models[0].materials[0];
        m.constants = [0xFF00_0001, 0xFF00_0011, 0xFF00_0022, 0, 0, 0xFF00_0022];
        let nibbles = [2u32, 2, 0, 2, 11, 5];
        m.selector = nibbles.iter().enumerate().map(|(k, n)| n << (4 * k)).sum();
        s
    }

    #[test]
    fn a_constant_colour_edit_follows_its_selector() {
        for compat in READ {
            let b = file(compat, &selector_scene());
            let (params, ..) = places(&b);
            let stage = |b: &[u8], s: usize| {
                let at = register_words(b, STAGE_CONSTANTS[s]);
                assert_eq!(at.len(), 1);
                word(b, at[0])
            };
            let red = [1.0, 0.0, 0.0, 1.0];
            let e = edit_noted(&b, "thing", &colour("skin", ColorSlot::Constant(2), red)).unwrap();
            assert!(e.notes.is_empty(), "{:?}", e.notes);
            let new = e.bytes;
            assert_eq!(word(&new, params + 108 + 8), 0xFF00_00FF, "{compat:#x}");
            for s in [0, 1, 3] {
                assert_eq!(stage(&new, s), 0xFF00_00FF, "{compat:#x} stage {s}");
            }
            assert_eq!(stage(&new, 2), 0xFF00_0001, "stage 2 takes constant 0");
            assert_eq!(stage(&new, 4), 0xFF00_0022, "nibble 11 is never touched");
            assert_eq!(stage(&new, 5), 0xFF00_0022, "stage 5 takes constant 5");
            let mut words = vec![params + 108 + 8];
            for s in [0, 1, 3] {
                words.extend(register_words(&b, STAGE_CONSTANTS[s]));
            }
            let expected = words;
            assert!(
                changed_bytes(&b, &new)
                    .iter()
                    .all(|c| expected.iter().any(|w| (*w..*w + 4).contains(c))),
                "{compat:#x}: only those words"
            );
            // constant 5: stage 5 follows it, stage 4 (a scene colour) does not
            let new = edit(&b, "thing", &colour("skin", ColorSlot::Constant(5), red)).unwrap();
            assert_eq!(word(&new, params + 108 + 20), 0xFF00_00FF);
            assert_eq!(stage(&new, 5), 0xFF00_00FF);
            assert_eq!(stage(&new, 4), 0xFF00_0022, "{compat:#x}");
            let read = crate::bch::models(&new).unwrap().remove(0);
            assert_eq!(read.materials[0].stages[5].constant, red);
        }
    }

    #[test]
    fn a_stale_stage_constant_is_left_and_reported() {
        let mut s = testing::model_scene();
        s.models[0].materials[0].selector = 0; // every stage on constant 0
        let mut b = file(0x22, &s);
        let stale = register_words(&b, 0xCB)[0];
        b[stale..stale + 4].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        let e = edit_noted(
            &b,
            "thing",
            &colour("skin", ColorSlot::Constant(0), [0.0, 0.0, 1.0, 1.0]),
        )
        .unwrap();
        assert_eq!(word(&e.bytes, stale), 0x1234_5678, "left as it was");
        let first = register_words(&b, 0xC3)[0];
        assert_eq!(word(&e.bytes, first), 0xFFFF_0000, "stage 0 follows");
        assert_eq!(e.notes.len(), 1, "{:?}", e.notes);
        assert!(
            e.notes[0].contains("skin") && e.notes[0].contains("stage 1"),
            "{:?}",
            e.notes
        );
    }

    #[test]
    fn a_blend_colour_edit_also_writes_0x103_where_set() {
        for with in [true, false] {
            let mut s = testing::model_scene();
            s.models[0].materials[0].blend_register = with;
            let b = file(0x22, &s);
            let (params, ..) = places(&b);
            let buffer = register_words(&b, 0x0FD);
            let rgba = [0.0, 1.0, 0.0, 1.0];
            let new = edit(&b, "thing", &colour("skin", ColorSlot::Blend, rgba)).unwrap();
            assert_eq!(word(&new, params + 132), 0xFF00_FF00);
            let words = register_words(&b, 0x103);
            assert_eq!(words.len(), usize::from(with));
            for at in &words {
                assert_eq!(word(&new, *at), 0xFF00_FF00);
            }
            for at in buffer {
                assert_eq!(word(&new, at), word(&b, at), "0x0FD is not touched");
            }
            let mut expected = words.clone();
            expected.push(params + 132);
            assert!(
                changed_bytes(&b, &new)
                    .iter()
                    .all(|c| expected.iter().any(|w| (*w..*w + 4).contains(c)))
            );
            let read = crate::bch::models(&new).unwrap().remove(0);
            assert_eq!(read.materials[0].blend.color, rgba);
        }
    }

    #[test]
    fn edits_on_0x04_say_not_written_yet() {
        let b = file(0x04, &testing::model_scene());
        assert_eq!(edit(&b, "thing", &Edits::default()).unwrap(), b);
        let hide = Edits {
            shown: vec![("arm".into(), false)],
            ..Edits::default()
        };
        for e in [colour("skin", ColorSlot::Diffuse, [1.0; 4]), hide] {
            let why = edit(&b, "thing", &e).unwrap_err().to_string();
            assert!(
                why.contains("0x04: material edits: not written yet"),
                "{why}"
            );
        }
    }

    #[test]
    fn map_edits_say_texture_transforms_not_read_yet() {
        let b = testing::bch_model();
        let e = Edits {
            maps: vec![MapEdit {
                material: "skin".into(),
                unit: 0,
                scale: [2.0, 2.0],
                rotation: 0.0,
                translation: [0.0, 0.0],
            }],
            ..Edits::default()
        };
        let why = edit(&b, "thing", &e).unwrap_err().to_string();
        assert!(why.contains("texture transforms: not read yet"), "{why}");
    }

    /// The model item's place in main and the place of its first mesh.
    fn model_places(b: &[u8]) -> (usize, usize) {
        let bch = Bch::parse(b).unwrap();
        let main = bch.span(Section::Main).offset as usize;
        let item = main + bch.entries(Slot::Models).unwrap()[0].offset as usize;
        (item, main + word(b, item + 64) as usize)
    }

    #[test]
    fn a_visibility_edit_writes_the_bit_and_reads_back() {
        let hide = |name: &str, shown: bool| Edits {
            shown: vec![(name.into(), shown)],
            ..Edits::default()
        };
        for compat in READ {
            let b = file(compat, &testing::model_scene());
            if compat != 0x22 {
                // the meaning of the bits is proven for 0x22 alone (survey §12.1)
                let why = edit(&b, "thing", &hide("arm", false))
                    .unwrap_err()
                    .to_string();
                assert!(
                    why.contains("visibility: not read yet"),
                    "{compat:#x}: {why}"
                );
                continue;
            }
            let set = {
                let bch = Bch::parse(&b).unwrap();
                bch.span(Section::Main).offset as usize + model_of(&b).bit_set.unwrap() as usize
            };
            assert_eq!(b[set], 0b11);
            // "arm" is bit 1, mesh 0
            let new = edit(&b, "thing", &hide("arm", false)).unwrap();
            assert_eq!(new[set], 0b01, "{compat:#x}");
            assert_eq!(changed_bytes(&b, &new), [set]);
            let read = crate::bch::models(&new).unwrap().remove(0);
            assert!(!read.meshes[0].visible && read.meshes[1].visible);
            let back = edit(&new, "thing", &hide("arm", true)).unwrap();
            assert_eq!(back, b, "{compat:#x}");
            let why = edit(&b, "thing", &hide("gone", false))
                .unwrap_err()
                .to_string();
            assert!(why.contains("no mesh gone"), "{why}");
        }
        // two meshes on one bit without a name: both change, and the other is named
        let mut b = file(0x22, &testing::model_scene());
        let (item, mesh0) = model_places(&b);
        b[item + 136..item + 140].copy_from_slice(&0u32.to_le_bytes());
        b[mesh0 + 56 + 4..mesh0 + 56 + 6].copy_from_slice(&1u16.to_le_bytes());
        let e = edit_noted(&b, "thing", &hide("mesh 0", false)).unwrap();
        let read = crate::bch::models(&e.bytes).unwrap().remove(0);
        assert!(!read.meshes[0].visible && !read.meshes[1].visible);
        assert_eq!(e.notes.len(), 1, "{:?}", e.notes);
        assert!(e.notes[0].contains("mesh 1"), "{:?}", e.notes);
    }

    #[test]
    fn nothing_to_change_gives_the_same_bytes_and_unknown_names_are_refused() {
        let b = testing::bch_model();
        assert_eq!(edit(&b, "thing", &Edits::default()).unwrap(), b);
        let message = |model: &str, e: &Edits| edit(&b, model, e).unwrap_err().to_string();
        assert!(message("nope", &Edits::default()).contains("no model nope"));
        let e = colour("gone", ColorSlot::Diffuse, [1.0; 4]);
        assert!(message("thing", &e).contains("no material gone"));
        let e = colour("skin", ColorSlot::Diffuse, [f32::NAN; 4]);
        assert!(message("thing", &e).contains("not a number"));
    }

    #[test]
    fn a_broken_file_gives_an_error_not_a_panic() {
        let good = testing::bch_model();
        let e = colour("skin", ColorSlot::Constant(0), [1.0; 4]);
        for len in (0..good.len()).step_by(7) {
            let _ = edit(&good[..len], "thing", &e);
        }
        for at in (0..good.len()).step_by(3) {
            let mut bytes = good.clone();
            bytes[at] ^= 0xFF;
            let _ = edit(&bytes, "thing", &e);
        }
    }

    #[test]
    fn what_is_shown_first_is_what_a_saved_file_reads_as() {
        let b = file(0x22, &selector_scene());
        let mut edits = colour("skin", ColorSlot::Diffuse, [0.2, 0.4, 0.6, 1.0]);
        edits.colors.push(ColorEdit {
            material: "skin".into(),
            slot: ColorSlot::Constant(2),
            rgba: [0.0, 1.0, 0.0, 1.0],
        });
        edits.shown.push(("arm".into(), false));
        let saved = crate::bch::models(&edit(&b, "thing", &edits).unwrap())
            .unwrap()
            .remove(0);
        let mut shown = crate::bch::models(&b).unwrap().remove(0);
        crate::patch::apply_to_model(&mut shown, &edits);
        assert_eq!(shown, saved);
    }

    #[test]
    fn the_preview_keeps_a_stale_stage_constant_as_the_save_does() {
        let mut s = testing::model_scene();
        s.models[0].materials[0].selector = 0; // every stage on constant 0
        let mut b = file(0x22, &s);
        let stale = register_words(&b, 0xCB)[0];
        b[stale..stale + 4].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        let edits = colour("skin", ColorSlot::Constant(0), [0.0, 0.0, 1.0, 1.0]);
        let saved = crate::bch::models(&edit(&b, "thing", &edits).unwrap())
            .unwrap()
            .remove(0);
        let shown = preview(&b, "thing", &edits).unwrap();
        assert_eq!(shown, saved);
        let stage1 = shown.materials[0].stages[1].constant;
        assert_eq!(
            stage1,
            0x1234_5678u32.to_le_bytes().map(|v| f32::from(v) / 255.0)
        );
        assert_eq!(shown.materials[0].stages[0].constant, [0.0, 0.0, 1.0, 1.0]);
        // what the save refuses, the preview refuses
        let maps = Edits {
            maps: vec![MapEdit {
                material: "skin".into(),
                unit: 0,
                scale: [2.0, 2.0],
                rotation: 0.0,
                translation: [0.0, 0.0],
            }],
            ..Edits::default()
        };
        assert!(preview(&b, "thing", &maps).is_err());
    }

    /// [`testing::model_scene`] with a second material, "other", on its own list.
    fn two_materials() -> Vec<u8> {
        let mut s = testing::model_scene();
        let mut other = s.models[0].materials[0].clone();
        other.name = "other".into();
        s.models[0].materials.push(other);
        file(0x22, &s)
    }

    /// Points material 1's command list (+200, +208, count +204) at `start`, `count`.
    fn point_list(b: &mut [u8], start: u32, count: u32) {
        let bch = Bch::parse(b).unwrap();
        let main = bch.span(Section::Main).offset as usize;
        let p1 = model_of(b).materials[1].params.clone().unwrap();
        let at = main + p1.at as usize;
        b[at + 200..at + 204].copy_from_slice(&start.to_le_bytes());
        b[at + 204..at + 208].copy_from_slice(&count.to_le_bytes());
        b[at + 208..at + 212].copy_from_slice(&start.to_le_bytes());
    }

    #[test]
    fn a_shared_command_list_keeps_its_stage_words_and_says_so() {
        let mut b = two_materials();
        let p0 = model_of(&b).materials[0].params.clone().unwrap();
        // the same list, and one that starts inside it (past its first command)
        for (start, count) in [p0.list, (p0.list.0 + 8, p0.list.1 - 2)] {
            point_list(&mut b, start, count);
            let (params, ..) = places(&b);
            let stage0 = register_words(&b, 0xC3)[0];
            let e = edit_noted(
                &b,
                "thing",
                &colour("skin", ColorSlot::Constant(0), [0.0, 0.0, 1.0, 1.0]),
            )
            .unwrap();
            assert_eq!(
                word(&e.bytes, params + 108),
                0xFFFF_0000,
                "the item changes"
            );
            assert_eq!(
                word(&e.bytes, stage0),
                word(&b, stage0),
                "the stage word stays"
            );
            assert!(
                e.notes
                    .iter()
                    .any(|n| n.contains("shared with another material")),
                "{:?}",
                e.notes
            );
        }
    }

    #[test]
    fn selector_nibbles_past_5_follow_no_constant() {
        let mut s = testing::model_scene();
        let m = &mut s.models[0].materials[0];
        m.constants = [0xFF00_0001; 6];
        // stages on 7, 13, 6, 10, 12, 15: none follows any constant
        m.selector = [7u32, 13, 6, 10, 12, 15]
            .iter()
            .enumerate()
            .map(|(k, n)| n << (4 * k))
            .sum();
        let b = file(0x22, &s);
        for n in 0..6 {
            let e = colour("skin", ColorSlot::Constant(n), [1.0; 4]);
            let new = edit(&b, "thing", &e).unwrap();
            let (params, ..) = places(&b);
            let item = params + 108 + 4 * usize::from(n);
            assert!(
                changed_bytes(&b, &new)
                    .iter()
                    .all(|c| (item..item + 4).contains(c))
            );
        }
    }

    /// The model item of model `k` in main, as a file position.
    fn model_item(b: &[u8], k: usize) -> usize {
        let bch = Bch::parse(b).unwrap();
        let main = bch.span(Section::Main).offset as usize;
        main + bch.entries(Slot::Models).unwrap()[k].offset as usize
    }

    #[test]
    fn a_mesh_with_no_bit_read_is_refused() {
        // a bit set of 0 bits: both meshes on bit 0 read, but name no bit
        let mut b = file(0x22, &testing::model_scene());
        let (item, mesh0) = model_places(&b);
        b[item + 128..item + 132].copy_from_slice(&0u32.to_le_bytes());
        b[mesh0 + 4..mesh0 + 6].copy_from_slice(&0u16.to_le_bytes());
        let m = model_of(&b);
        assert!(m.meshes.iter().all(|x| m.shown(x).is_none()));
        let e = Edits {
            shown: vec![("body".into(), false)],
            ..Edits::default()
        };
        let why = edit(&b, "thing", &e).unwrap_err().to_string();
        assert!(why.contains("its visibility bit is not read"), "{why}");
        assert_eq!(
            crate::bch::meshes_without_bit(&b).unwrap(),
            [("thing".to_string(), vec![0, 1])]
        );
        assert!(
            crate::bch::meshes_without_bit(&testing::bch_model())
                .unwrap()
                .iter()
                .all(|(_, v)| v.is_empty())
        );
    }

    #[test]
    fn a_bit_set_two_models_share_is_refused() {
        let mut s = testing::model_scene();
        let mut second = s.models[0].clone();
        second.name = "second".into();
        for m in &mut second.materials {
            m.name = format!("{}2", m.name);
        }
        s.models.push(second);
        let mut b = file(0x22, &s);
        let hide = Edits {
            shown: vec![("arm".into(), false)],
            ..Edits::default()
        };
        assert!(edit(&b, "thing", &hide).is_ok(), "apart, it is written");
        let (first, other) = (model_item(&b, 0), model_item(&b, 1));
        let set = word(&b, first + 124);
        b[other + 124..other + 128].copy_from_slice(&set.to_le_bytes());
        let why = edit(&b, "thing", &hide).unwrap_err().to_string();
        assert!(why.contains("shared with another model"), "{why}");
    }

    #[test]
    fn several_materials_keep_apart() {
        let mut s = testing::model_scene();
        let mut other = s.models[0].materials[0].clone();
        other.name = "other".into();
        s.models[0].materials.push(other);
        let _: &MaterialSpec = &s.models[0].materials[1];
        let b = file(0x21, &s);
        let new = edit(&b, "thing", &colour("other", ColorSlot::Diffuse, [1.0; 4])).unwrap();
        let read = crate::bch::models(&new).unwrap().remove(0);
        assert_eq!(read.materials[1].diffuse, [1.0; 4]);
        let was = crate::bch::models(&b).unwrap().remove(0);
        assert_eq!(read.materials[0], was.materials[0]);
    }
}
