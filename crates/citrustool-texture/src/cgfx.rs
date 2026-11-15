//! CGFX (`.bcres`): NintendoWare's graphics container. Its DATA block opens with 16
//! (count, offset) pairs, one per kind of content; the second is the textures' dictionary. A
//! dictionary entry points (self-relative) at a name and at the content. An image texture (TXOB,
//! type 0x20000011) holds its height, width, mip count and PICA format, and points at an image
//! descriptor (size at +8, self-relative data offset at +0xC). Materials name the textures they use
//! in reference textures (type 0x20000004).

use crate::TextureError;
use crate::pica::Format;

const WHAT: &str = "CGFX";

/// One image texture of a CGFX file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CgfxTexture {
    pub name: String,
    pub width: usize,
    pub height: usize,
    pub format: Format,
    pub levels: u32,
    /// Where the pixel data starts in the file, and how many bytes it has (all levels).
    pub offset: usize,
    pub size: usize,
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The position a self-relative pointer at `at` points to.
pub(crate) fn relative(b: &[u8], at: usize) -> Option<usize> {
    let offset = i64::from(i32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?));
    usize::try_from(at as i64 + offset)
        .ok()
        .filter(|&p| p < b.len())
}

fn c_string(b: &[u8], at: usize) -> Option<String> {
    let rest = b.get(at..)?;
    let end = rest.iter().position(|&c| c == 0)?;
    Some(String::from_utf8_lossy(&rest[..end]).into_owned())
}

/// The textures' dictionary: (name, content offset) per entry.
pub(crate) fn texture_dictionary(b: &[u8]) -> Result<Vec<(String, usize)>, TextureError> {
    let bad = |why: &str| TextureError::format(WHAT, why);
    if b.get(..4) != Some(b"CGFX".as_slice()) {
        return Err(bad("no CGFX header"));
    }
    let data = usize::from(u16_at(b, 6).ok_or_else(|| bad("the header ends early"))?);
    if b.get(data..data + 4) != Some(b"DATA".as_slice()) {
        return Err(TextureError::Unsupported(
            "a CGFX file without a DATA block".into(),
        ));
    }
    let count = u32_at(b, data + 16).ok_or_else(|| bad("the DATA block ends early"))?;
    if count == 0 {
        return Ok(Vec::new());
    }
    let dict = relative(b, data + 20)
        .ok_or_else(|| bad("the textures' dictionary is outside the file"))?;
    if b.get(dict..dict + 4) != Some(b"DICT".as_slice()) {
        return Err(bad("no DICT where the textures' dictionary should be"));
    }
    let entries = u32_at(b, dict + 8).ok_or_else(|| bad("the dictionary ends early"))? as usize;
    if entries > b.len() / 16 {
        return Err(bad("more dictionary entries than bytes"));
    }
    (0..entries)
        .map(|i| {
            let node = dict + 0x1C + 16 * i;
            let name = relative(b, node + 8)
                .and_then(|at| c_string(b, at))
                .ok_or_else(|| bad("a texture name is outside the file"))?;
            let content =
                relative(b, node + 12).ok_or_else(|| bad("a texture is outside the file"))?;
            Ok((name, content))
        })
        .collect()
}

/// The image textures of a CGFX file (other kinds, such as cube maps, are left out).
pub fn textures(b: &[u8]) -> Result<Vec<CgfxTexture>, TextureError> {
    let bad = |why: String| TextureError::format(WHAT, why);
    let mut out = Vec::new();
    for (name, at) in texture_dictionary(b)? {
        if u32_at(b, at) != Some(0x2000_0011) || b.get(at + 4..at + 8) != Some(b"TXOB".as_slice()) {
            continue;
        }
        let field = |off: usize| {
            u32_at(b, at + off).ok_or_else(|| bad(format!("texture {name} ends early")))
        };
        let height = field(0x18)? as usize;
        let width = field(0x1C)? as usize;
        let levels = field(0x28)?;
        let format = Format::from_pica(field(0x34)?)
            .ok_or_else(|| bad(format!("texture {name} has an unknown format")))?;
        let image = relative(b, at + 0x38)
            .ok_or_else(|| bad(format!("texture {name}'s image is outside the file")))?;
        let size = u32_at(b, image + 8)
            .ok_or_else(|| bad(format!("texture {name}'s image ends early")))?
            as usize;
        let offset = relative(b, image + 12)
            .ok_or_else(|| bad(format!("texture {name}'s pixels are outside the file")))?;
        if offset.checked_add(size).is_none_or(|end| end > b.len()) {
            return Err(bad(format!("texture {name}'s pixels run past the end")));
        }
        if width == 0
            || height == 0
            || width % 8 != 0
            || height % 8 != 0
            || width > 4096
            || height > 4096
        {
            return Err(bad(format!("texture {name} is {width}×{height}")));
        }
        // a 4096 texture has 13 levels down to 1; more is a broken file
        if levels > 13 {
            return Err(bad(format!("texture {name} claims {levels} mip levels")));
        }
        if crate::pica::data_size(format, width, height, levels) > size {
            return Err(bad(format!(
                "texture {name} has fewer bytes than its size needs"
            )));
        }
        out.push(CgfxTexture {
            name,
            width,
            height,
            format,
            levels: levels.max(1),
            offset,
            size,
        });
    }
    Ok(out)
}

/// The file with `texture`'s pixel data replaced by `data` (the same number of bytes).
pub fn replace(b: &[u8], texture: &CgfxTexture, data: &[u8]) -> Result<Vec<u8>, TextureError> {
    let need = crate::pica::data_size(
        texture.format,
        texture.width,
        texture.height,
        texture.levels,
    );
    if data.len() != need || texture.offset + need > b.len() {
        return Err(TextureError::format(
            WHAT,
            format!(
                "{} bytes for texture {} where {need} fit",
                data.len(),
                texture.name
            ),
        ));
    }
    let mut out = b.to_vec();
    out[texture.offset..texture.offset + need].copy_from_slice(data);
    Ok(out)
}

/// The texture names the file's materials use (reference textures), in file order, once each.
pub fn references(b: &[u8]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let marker = [0x04, 0x00, 0x00, 0x20, b'T', b'X', b'O', b'B'];
    let mut at = 0;
    while let Some(found) = b
        .get(at..)
        .and_then(|rest| rest.windows(8).position(|w| w == marker))
    {
        let start = at + found;
        if let Some(name) = relative(b, start + 0x18).and_then(|p| c_string(b, p))
            && !out.contains(&name)
        {
            out.push(name);
        }
        at = start + 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::cgfx_bytes;

    #[test]
    fn textures_are_listed_with_their_facts() {
        let bytes = cgfx_bytes(
            &[
                ("wood", 16, 8, Format::Rgb565, 1),
                ("sign", 8, 8, Format::Etc1A4, 1),
            ],
            &["leaf"],
        );
        let list = textures(&bytes).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(
            (list[0].name.as_str(), list[0].width, list[0].height),
            ("wood", 16, 8)
        );
        assert_eq!(list[0].format, Format::Rgb565);
        assert_eq!(list[0].size, 16 * 8 * 2);
        assert_eq!(list[1].format, Format::Etc1A4);
        assert_eq!(references(&bytes), vec!["leaf".to_string()]);
    }

    #[test]
    fn replacing_changes_only_the_pixels() {
        let bytes = cgfx_bytes(&[("wood", 8, 8, Format::L8, 1)], &[]);
        let t = &textures(&bytes).unwrap()[0];
        let out = replace(&bytes, t, &[7u8; 64]).unwrap();
        assert_eq!(out.len(), bytes.len());
        assert_eq!(&out[t.offset..t.offset + 64], &[7u8; 64]);
        assert_eq!(&out[..t.offset], &bytes[..t.offset]);
        assert!(replace(&bytes, t, &[0u8; 63]).is_err());
    }

    #[test]
    fn a_huge_mip_count_is_an_error() {
        let mut bytes = cgfx_bytes(&[("wood", 8, 8, Format::L8, 1)], &[]);
        let t = textures(&bytes).unwrap().remove(0);
        // the TXOB's level count sits 0x28 after its type word; find it by its value
        let txob = bytes.windows(4).position(|w| w == b"TXOB").unwrap() - 4;
        bytes[txob + 0x28..txob + 0x2C].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(textures(&bytes).is_err());
        assert_eq!(crate::pica::level_size(8, 8, 200), (8, 8));
        let _ = t;
    }

    #[test]
    fn broken_files_are_errors_not_panics() {
        let bytes = cgfx_bytes(&[("wood", 8, 8, Format::L8, 1)], &[]);
        for cut in [0, 4, 0x18, 0x30, 0x60, bytes.len() - 10] {
            let _ = textures(&bytes[..cut]);
            let _ = references(&bytes[..cut]);
        }
        assert!(textures(b"CGFX").is_err());
        let mut bad = bytes.clone();
        // a dictionary count far too large
        let data = 0x14;
        let dict =
            data + 20 + u32::from_le_bytes(bad[data + 20..data + 24].try_into().unwrap()) as usize;
        bad[dict + 8..dict + 12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(textures(&bad).is_err());
    }
}
