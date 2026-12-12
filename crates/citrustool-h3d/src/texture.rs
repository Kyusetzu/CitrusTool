//! Textures (survey §4.1, table 4). A texture item is 32 bytes in main: three pairs of GPU
//! command-list offset and word count (texture units 0, 1 and 2), u8 format at +24, u8 level
//! count at +25, a raw u16 at +26 and the name's offset into strings at +28. Unit 0's list sets
//! register 0x082 (dimensions: width in the high half, height in the low one, by the PICA's
//! register map), 0x084 (highest level, 0x08 and later), 0x085 (the pixels' offset, relocated
//! into the data or the extended data) and 0x08E (the format).

use crate::header::u32_at;
use crate::reloc::{self, Reloc};
use crate::sections::Names;
use crate::{Bch, H3dError, Section, Slot};
use std::collections::HashMap;

/// One texture of a BCH.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BchTexture {
    pub name: String,
    pub width: u16,
    pub height: u16,
    /// The PICA format number, 0–13.
    pub format: u8,
    pub levels: u8,
    /// Where the pixels start in the BCH's body.
    pub offset: u32,
    /// The bytes of all its levels.
    pub size: u32,
}

/// Bits per pixel of the format numbers 0–13 (proven by the size check of survey §4.1).
const BITS: [u64; 14] = [32, 24, 16, 16, 16, 16, 16, 8, 8, 8, 4, 4, 4, 8];

/// The registers of texture unit 0.
const DIMS: u16 = 0x082;
const LEVELS: u16 = 0x084;
const ADDRESS: u16 = 0x085;
const FORMAT: u16 = 0x08E;

/// The bytes of `levels` levels of a `width`×`height` texture of `format`, None for a format
/// past 13 or more than fits in a u32.
pub fn data_size(width: u16, height: u16, format: u8, levels: u8) -> Option<u32> {
    let bits = *BITS.get(usize::from(format))?;
    let mut total = 0u64;
    for level in 0..u32::from(levels) {
        let w = u64::from(width).checked_shr(level).unwrap_or(0);
        let h = u64::from(height).checked_shr(level).unwrap_or(0);
        total += w * h * bits / 8;
    }
    u32::try_from(total).ok()
}

#[cfg(test)]
thread_local! {
    /// How many commands this thread's lists have read: the tests' counting hook.
    static COMMANDS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many commands this thread has read from command lists so far.
#[cfg(test)]
pub(crate) fn commands_read() -> u64 {
    COMMANDS.with(std::cell::Cell::get)
}

/// The longest command list read, in words (real texture lists have tens).
const MAX_LIST: u32 = 0x100;

/// What unit 0's command list sets: per register its value and the byte position of that
/// value in the command section.
#[derive(Clone, Copy)]
struct Writes {
    dims: Option<(u32, u32)>,
    levels: Option<u32>,
    address: Option<(u32, u32)>,
    format: Option<u32>,
}

/// Reads the command list of `words` words at `start` in `commands`: per command its first
/// parameter, a header (bits 0–15 register, bits 20–27 extra parameters, bit 31 consecutive
/// registers), its extra parameters and a padding word when their count is odd.
fn writes(commands: &[u8], start: u32, words: u32) -> Result<Writes, H3dError> {
    let bad = |why: &str| H3dError::format("texture command list", why.to_string());
    let end = u64::from(start) + u64::from(words) * 4;
    if start % 4 != 0 || end > commands.len() as u64 {
        return Err(bad("it lies outside the command section"));
    }
    if words > MAX_LIST {
        return Err(bad("it is longer than any texture's"));
    }
    let word = |i: u32| u32_at(commands, (start + i * 4) as usize).unwrap_or(0);
    let mut out = Writes {
        dims: None,
        levels: None,
        address: None,
        format: None,
    };
    let mut i = 0u32;
    while i + 2 <= words {
        #[cfg(test)]
        COMMANDS.with(|c| c.set(c.get() + 1));
        let head = word(i + 1);
        let register = (head & 0xFFFF) as u16;
        let extra = (head >> 20) & 0xFF;
        let consecutive = head >> 31 == 1;
        if i + 2 + extra > words {
            return Err(bad("a command runs past the list"));
        }
        for k in 0..=extra {
            let at = if k == 0 { i } else { i + 1 + k };
            let reg = if consecutive {
                register.wrapping_add(k as u16)
            } else {
                register
            };
            let value = (word(at), start + at * 4);
            match reg {
                DIMS => out.dims = out.dims.or(Some(value)),
                LEVELS => out.levels = out.levels.or(Some(value.0)),
                ADDRESS => out.address = out.address.or(Some(value)),
                FORMAT => out.format = out.format.or(Some(value.0)),
                _ => {}
            }
        }
        // commands are 8-byte aligned
        i += 2 + extra + (extra & 1);
        if out.dims.is_some()
            && out.levels.is_some()
            && out.address.is_some()
            && out.format.is_some()
        {
            break;
        }
    }
    Ok(out)
}

/// One texture slot entry by its name, read or failed by itself.
pub type NamedTexture = (String, Result<BchTexture, H3dError>);

/// How many decoded (RGBA8) bytes a file's textures may add up to per byte of its extent: a
/// 4-bit format decodes to 8 bytes per stored byte, and real textures do not overlap.
pub const DECODED_PER_BYTE: u64 = 8;

/// The RGBA8 bytes all levels of `t` decode to.
pub fn decoded_size(t: &BchTexture) -> u64 {
    (0..u32::from(t.levels))
        .map(|level| {
            let w = u64::from(t.width).checked_shr(level).unwrap_or(0);
            let h = u64::from(t.height).checked_shr(level).unwrap_or(0);
            w * h * 4
        })
        .sum()
}

/// The textures of a BCH, in the order of the texture slot, each read or failed by itself. An
/// item that two entries name fails the second time, and the textures may decode to at most
/// [`DECODED_PER_BYTE`] × the BCH's extent: an item past that fails.
pub fn textures(bch: &Bch) -> Result<Vec<NamedTexture>, H3dError> {
    let entries = bch.entries(Slot::Textures)?;
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    if bch.header().relocated() {
        return Err(H3dError::format(
            "texture",
            "the file is relocated already: its addresses are no offsets",
        ));
    }
    // the command-section words that relocations name, by position: bounded by the table
    let mut gpu: Vec<(u32, u8)> = bch
        .relocs()
        .iter()
        .filter(|r| r.source() == 2)
        .map(|r: &Reloc| (r.position(), r.flag))
        .collect();
    gpu.sort_unstable();
    // one per word, however many entries name it
    let mut broken = HashMap::new();
    for &(index, r) in bch.broken().iter().filter(|(_, r)| r.source() == 2) {
        broken.entry(r.position()).or_insert((index, r));
    }
    let mut r = Items {
        bch,
        gpu,
        broken,
        names: Names::new(bch.body()),
        lists: HashMap::new(),
        taken: HashMap::new(),
        left: u64::from(bch.header().extent()).saturating_mul(DECODED_PER_BYTE),
    };
    Ok(entries
        .into_iter()
        .map(|e| {
            let t = r.item(e.offset);
            (e.name, t)
        })
        .collect())
}

/// The six face addresses of a cube texture (survey §13.8): body offsets of the faces that
/// unit 0's list names in registers 0x085–0x08A, in register order (+X, −X, +Y, −Y, +Z, −Z by
/// the GPU's register map). `item` is the texture item's offset in main and `size` the bytes of
/// one face (all its levels). None when the list writes none of 0x086–0x08A. An error unless
/// each of the six registers is written once with all its bytes, 0x085 relocated as a texture
/// address and faces 1–5 into the same section, with every face inside it and no two faces
/// overlapping.
pub fn cube_faces(bch: &Bch, item: u32, size: u32) -> Result<Option<[u32; 6]>, H3dError> {
    let bad = |why: &str| H3dError::format("cube texture", why.to_string());
    let compat = bch.header().compat;
    let body = bch.body();
    let main = bch.span(Section::Main).offset as usize;
    let commands = bch.span(Section::Commands).offset as usize;
    let at = main + item as usize;
    let (Some(start), Some(words)) = (u32_at(body, at), u32_at(body, at + 4)) else {
        return Err(bad("its item runs past main"));
    };
    let list = commands + start as usize;
    let mut found = Vec::with_capacity(6);
    for register in ADDRESS..=ADDRESS + 5 {
        found.push(crate::command_words(body, list, words as usize, register)?);
    }
    if found[1..].iter().all(Vec::is_empty) {
        return Ok(None);
    }
    let mut gpu: Vec<(u32, u8)> = bch
        .relocs()
        .iter()
        .filter(|r| r.source() == 2)
        .map(|r| (r.position(), r.flag))
        .collect();
    gpu.sort_unstable();
    let mut faces = [0u32; 6];
    let mut section = None;
    for (k, words) in found.iter().enumerate() {
        let [w] = words[..] else {
            return Err(bad("a face address is not written exactly once"));
        };
        if !w.whole() {
            return Err(bad("a face address is written in part"));
        }
        let place = (w.at - commands) as u32;
        // face 0 (0x085) by a texture address's flag; faces 1–5 by any GPU relocation into the
        // same section that is no vertex or index buffer's (0x07 relocates them by another flag
        // than 0x085's): its value is an offset in that section either way
        let flag = gpu
            .binary_search_by_key(&place, |&(p, _)| p)
            .ok()
            .map(|i| gpu[i].1)
            .filter(|&f| {
                if k == 0 {
                    reloc::texture_address(compat, f)
                } else {
                    reloc::mesh_address(compat, f).is_none()
                }
            })
            .ok_or_else(|| bad("a face address is not relocated as a texture's"))?;
        let to = reloc::target(compat, flag).map(|(_, t)| t);
        if !matches!(to, Some(Section::Data | Section::Extended)) {
            return Err(bad("a face address is not relocated into the data"));
        }
        if section.is_some_and(|s| Some(s) != to) {
            return Err(bad("its faces lie in different sections"));
        }
        section = section.or(to);
        let span = bch.span(to.ok_or_else(|| bad("a face address has no target"))?);
        let value = u32_at(body, w.at).unwrap_or(0);
        if u64::from(value) + u64::from(size) > u64::from(span.len) {
            return Err(bad("a face runs past its section"));
        }
        faces[k] = span.offset + value;
    }
    let mut sorted = faces;
    sorted.sort_unstable();
    if sorted
        .windows(2)
        .any(|p| u64::from(p[1]) < u64::from(p[0]) + u64::from(size))
    {
        return Err(bad("two faces overlap"));
    }
    Ok(Some(faces))
}

/// One read of a file's texture items.
struct Items<'b, 'a> {
    bch: &'b Bch<'a>,
    gpu: Vec<(u32, u8)>,
    /// The command-section words whose relocation is broken, with the entry.
    broken: HashMap<u32, (u32, Reloc)>,
    names: Names,
    /// Items may share their lists: each list is read once.
    lists: HashMap<(u32, u32), Result<Writes, H3dError>>,
    /// The items read so far, by offset, with the error of each that failed: a second entry
    /// naming a failed item fails with that error, one naming a good item is refused.
    taken: HashMap<u32, Option<H3dError>>,
    /// What is left of the decoded-size budget.
    left: u64,
}

impl Items<'_, '_> {
    fn item(&mut self, offset: u32) -> Result<BchTexture, H3dError> {
        if let Some(first) = self.taken.get(&offset) {
            return Err(first.clone().unwrap_or_else(|| {
                H3dError::format(
                    "texture",
                    format!("the item at {offset:#x} is named by two entries"),
                )
            }));
        }
        let t = self.parse(offset);
        self.taken.insert(offset, t.as_ref().err().cloned());
        t
    }

    fn parse(&mut self, offset: u32) -> Result<BchTexture, H3dError> {
        let bch = self.bch;
        let compat = bch.header().compat;
        let main = bch.section(Section::Main);
        let strings = bch.section(Section::Strings);
        let commands = bch.section(Section::Commands);
        let bad = |why: String| H3dError::format("texture", why);
        let at = offset as usize;
        let item = main
            .get(at..at.saturating_add(32))
            .filter(|i| i.len() == 32)
            .ok_or_else(|| bad("its item runs past main".into()))?;
        let field = |k: usize| u32_at(item, k).unwrap_or(0);
        let (format, levels) = (item[24], item[25]);
        let w = self
            .lists
            .entry((field(0), field(4)))
            .or_insert_with(|| writes(commands, field(0), field(4)))
            .clone()?;
        let (dims, _) = w.dims.ok_or_else(|| bad("no dimensions".into()))?;
        let (width, height) = ((dims >> 16) as u16, dims as u16);
        let side = |v: u16| v >= 8 && v.is_power_of_two();
        if !side(width) || !side(height) {
            return Err(bad(format!("{width}×{height} is no texture size")));
        }
        if w.format.is_some_and(|f| f != u32::from(format)) {
            return Err(bad("its format differs from its command list's".into()));
        }
        if levels == 0
            || w.levels
                .is_some_and(|l| (l >> 16 & 0xF) + 1 != u32::from(levels))
        {
            return Err(bad("its level count differs from its command list's".into()));
        }
        let size = data_size(width, height, format, levels)
            .ok_or_else(|| bad(format!("format {format} or its size is not known")))?;
        let (value, place) = w.address.ok_or_else(|| bad("no address".into()))?;
        if let Some(&(index, r)) = self.broken.get(&place) {
            return Err(crate::sections::broken_word(index, r));
        }
        let gpu = &self.gpu;
        let flag = gpu
            .binary_search_by_key(&place, |&(p, _)| p)
            .ok()
            .map(|i| gpu[i].1)
            .filter(|&f| reloc::texture_address(compat, f))
            .ok_or_else(|| bad("its address is not relocated as a texture's".into()))?;
        let section = match reloc::target(compat, flag) {
            Some((_, to)) => to,
            None => return Err(bad("its address has no target".into())),
        };
        let span = bch.span(section);
        if u64::from(value) + u64::from(size) > u64::from(span.len) {
            return Err(bad(format!(
                "{size} bytes at {value:#x} run past the {section:?} section"
            )));
        }
        let t = BchTexture {
            name: self.names.take(strings, field(28))?,
            width,
            height,
            format,
            levels,
            offset: span.offset + value,
            size,
        };
        self.left = self.left.checked_sub(decoded_size(&t)).ok_or_else(|| {
            bad("the textures decode to more than 8 bytes per byte of the file".into())
        })?;
        Ok(t)
    }
}

#[cfg(test)]
mod cube_tests {
    use super::*;
    use crate::testing::{self, Scene};

    fn cube_file(compat: u8) -> Vec<u8> {
        let scene = Scene {
            cubes: vec![1],
            ..Scene::default()
        };
        testing::scene(
            compat,
            15,
            &[("plain", 8, 8, 0, 1), ("sky", 8, 8, 0, 1)],
            &scene,
        )
    }

    fn faces_of(b: &[u8], i: usize) -> Result<Option<[u32; 6]>, H3dError> {
        let bch = Bch::parse(b).unwrap();
        let item = bch.entries(Slot::Textures).unwrap()[i].offset;
        let t = textures(&bch).unwrap()[i].1.clone().unwrap();
        cube_faces(&bch, item, t.size)
    }

    #[test]
    fn a_cube_names_six_faces_in_register_order() {
        for compat in [0x22u8, 0x21, 0x07] {
            let b = cube_file(compat);
            assert_eq!(faces_of(&b, 0).unwrap(), None, "{compat:#x}");
            let bch = Bch::parse(&b).unwrap();
            let t = textures(&bch).unwrap()[1].1.clone().unwrap();
            let faces = faces_of(&b, 1).unwrap().unwrap();
            assert_eq!(faces[0], t.offset, "{compat:#x}: face 0 is the texture's");
            for k in 1..6 {
                assert_eq!(faces[k], faces[k - 1] + t.size, "{compat:#x}");
            }
        }
    }

    /// The file position of the word of `register` in texture 1's unit-0 list.
    fn word_of(b: &[u8], register: u16) -> usize {
        let bch = Bch::parse(b).unwrap();
        let main = bch.span(Section::Main).offset as usize;
        let commands = bch.span(Section::Commands).offset as usize;
        let item = main + bch.entries(Slot::Textures).unwrap()[1].offset as usize;
        let list = commands + u32_at(b, item).unwrap() as usize;
        let words = u32_at(b, item + 4).unwrap() as usize;
        crate::command_words(b, list, words, register).unwrap()[0].at
    }

    #[test]
    fn a_cube_whose_faces_are_not_as_read_fails() {
        // a face register written as another: 0x08A missing
        let mut b = cube_file(0x22);
        let at = word_of(&b, 0x08A);
        b[at + 4..at + 6].copy_from_slice(&0x08Bu16.to_le_bytes());
        assert!(faces_of(&b, 1).is_err());
        // two faces at one address
        let mut b = cube_file(0x22);
        let (a, c) = (word_of(&b, 0x086), word_of(&b, 0x087));
        let v = u32_at(&b, a).unwrap();
        b[c..c + 4].copy_from_slice(&v.to_le_bytes());
        let e = faces_of(&b, 1).unwrap_err();
        assert!(e.to_string().contains("overlap"), "{e}");
        // a face past the data
        let mut b = cube_file(0x22);
        let at = word_of(&b, 0x089);
        b[at..at + 4].copy_from_slice(&0x0FFF_0000u32.to_le_bytes());
        assert!(faces_of(&b, 1).is_err());
    }
}
