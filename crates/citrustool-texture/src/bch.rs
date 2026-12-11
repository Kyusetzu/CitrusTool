//! BCH textures: the textures of a BCH as CGFX textures, through `citrustool-h3d`. Only the
//! compat values whose texture slot `citrustool-h3d` reads ([`h3d::support`]) give textures.
//! They are written back in place at their size ([`replace`]), as CGFX textures are.

use citrustool_h3d::{self as h3d, Bch, BchPatch, Slot, Support};

use crate::TextureError;
use crate::cgfx::CgfxTexture;
use crate::pica::Format;

const WHAT: &str = "BCH";

/// The bytes of a BCH's start that tell whether it has textures: the longest header (0x44) and
/// the content header up to the texture slot's count.
pub const HEAD: usize = 0x80;

/// The textures of the BCH that `bytes` start with, in the order of its texture slot; their
/// offsets count from the start of `bytes`. A texture item that does not read is left out (one
/// bad item fails only itself), and so is any past a decoded size of
/// [`h3d::texture::DECODED_PER_BYTE`] bytes per byte of `bytes`: items naming one image over
/// and over decode no more than the file could hold.
/// The textures of a BCH file that read, and those that do not (by name, with why): one
/// broken texture fails only itself.
#[derive(Debug, Clone, Default)]
pub struct BchTextures {
    pub textures: Vec<CgfxTexture>,
    pub failed: Vec<(String, String)>,
}

/// The textures of a BCH file that read ([`read`] says which do not).
pub fn textures(bytes: &[u8]) -> Result<Vec<CgfxTexture>, TextureError> {
    Ok(read(bytes)?.textures)
}

/// The textures of a BCH file. An error means its texture slot cannot be read at all.
pub fn read(bytes: &[u8]) -> Result<BchTextures, TextureError> {
    let bch = Bch::parse(bytes)?;
    let compat = bch.header().compat;
    if h3d::support(compat, Slot::Textures) != Support::Read {
        return Err(TextureError::Unsupported(format!(
            "textures of BCH compat {compat:#04x}"
        )));
    }
    let mut left = (bytes.len() as u64).saturating_mul(h3d::texture::DECODED_PER_BYTE);
    let mut out = BchTextures::default();
    for (name, t) in h3d::textures(&bch)? {
        let t = match t {
            Ok(t) => t,
            Err(e) => {
                out.failed.push((name, e.to_string()));
                continue;
            }
        };
        let Some(format) = Format::from_pica(u32::from(t.format)) else {
            let why = format!("its format {:#x} is not known", t.format);
            out.failed.push((t.name, why));
            continue;
        };
        let Some(rest) = left.checked_sub(h3d::texture::decoded_size(&t)) else {
            let why = "the textures decode to more than 8 bytes per byte of the file";
            out.failed.push((t.name, why.to_string()));
            continue;
        };
        left = rest;
        out.textures.push(CgfxTexture {
            name: t.name,
            width: usize::from(t.width),
            height: usize::from(t.height),
            format,
            levels: u32::from(t.levels),
            offset: t.offset as usize,
            size: t.size as usize,
        });
    }
    Ok(out)
}

/// Whether a BCH has textures this crate reads, from its first bytes (at least [`HEAD`] of
/// them tell): None when `head` is too short to tell.
pub fn has_textures(head: &[u8]) -> Option<bool> {
    if !h3d::is_bch(head) {
        return Some(false);
    }
    let compat = *head.get(4)?;
    let Some(len) = h3d::header_len(compat) else {
        return Some(false);
    };
    if h3d::support(compat, Slot::Textures) != Support::Read {
        return Some(false);
    }
    // the texture slot's count, at 3 × 12 + 4 into main
    if head.len() < len as usize + 3 * 12 + 8 {
        return None;
    }
    // header flag bit 1: relocated by a loader, its items cannot be read
    if len >= 0x3C && head[len as usize - 4] & 2 != 0 {
        return Some(false);
    }
    Some(h3d::head_count(head, Slot::Textures).is_some_and(|n| n > 0))
}

/// Whether `bytes` are a whole plain BCH by its own header: no BLZ, whatever its last bytes
/// look like. When they also end in a BLZ footer, the BCH must lie within its raw prefix:
/// a BCH reaching into the packed stream is packed.
pub fn plain_sound(bytes: &[u8]) -> bool {
    h3d::header(bytes).is_ok_and(|h| {
        citrustool_archive::blz::footer_of(bytes).is_none_or(|f| h.extent() as usize <= f.prefix)
    })
}

/// The bytes [`read_plain`] read of a file.
#[derive(Debug, PartialEq, Eq)]
pub enum Plain {
    /// A plain BCH: the bytes up to its extent, and how many were read in all (its head and
    /// the last bytes of the file, which tell a BLZ stream, included).
    Bch(Vec<u8>, u64),
    /// A plain BCH whose extent is larger than the limit.
    TooLarge(u32),
    /// No plain BCH by its head: read the file as any other.
    Other,
}

/// Reads the plain BCH at the start of the file at `path` by the extent its header states: its
/// head, the file's last bytes (a BLZ footer whose raw prefix the BCH reaches past makes it a
/// packed file), then the rest of the extent. Whatever follows the extent is never read or
/// held, so `max` bounds the BCH, not the file. A file that is no BCH, or whose extent runs past
/// its end, is [`Plain::Other`].
pub fn read_plain(path: &std::path::Path, max: u64) -> std::io::Result<Plain> {
    use citrustool_archive::blz;
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    let mut head = Vec::with_capacity(0x44);
    (&mut f).take(0x44).read_to_end(&mut head)?;
    let Some(extent) = h3d::is_bch(&head)
        .then(|| h3d::stated_extent(&head))
        .flatten()
    else {
        return Ok(Plain::Other);
    };
    if u64::from(extent) > len {
        return Ok(Plain::Other);
    }
    let mut tail = vec![0u8; blz::TAIL.min(len as usize)];
    f.seek(SeekFrom::Start(len - tail.len() as u64))?;
    f.read_exact(&mut tail)?;
    if blz::footer(&tail, len).is_some_and(|b| extent as usize > b.prefix) {
        return Ok(Plain::Other);
    }
    if u64::from(extent) > max {
        return Ok(Plain::TooLarge(extent));
    }
    let mut bytes = Vec::with_capacity(extent as usize);
    f.seek(SeekFrom::Start(0))?;
    f.take(u64::from(extent)).read_to_end(&mut bytes)?;
    if bytes.len() != extent as usize {
        return Err(std::io::ErrorKind::UnexpectedEof.into());
    }
    let read = (head.len() + tail.len() + bytes.len()) as u64;
    Ok(Plain::Bch(bytes, read))
}

/// The BCH that `bytes` start with, `texture`'s pixel data replaced by `data` (as many bytes as
/// the texture has, all its levels), as [`crate::cgfx::replace`] does for CGFX. Format,
/// dimensions and levels stay, so no command word changes; every other byte stays, a tail after
/// the extent included. Refused when another texture's pixels overlap these (a file may share
/// them): the change would alter both. A texture item that does not read has no known pixels
/// and is not checked.
pub fn replace(bytes: &[u8], texture: &CgfxTexture, data: &[u8]) -> Result<Vec<u8>, TextureError> {
    let need = texture.size;
    let end = texture.offset.checked_add(need);
    if data.len() != need || end.is_none_or(|e| e > bytes.len()) {
        return Err(TextureError::format(
            WHAT,
            format!(
                "{} bytes for texture {} where {need} fit",
                data.len(),
                texture.name
            ),
        ));
    }
    let bch = Bch::parse(bytes)?;
    let mut found = false;
    for (_, t) in h3d::textures(&bch)? {
        let Ok(t) = t else { continue };
        let (at, size) = (t.offset as usize, t.size as usize);
        if t.name == texture.name && at == texture.offset && size == texture.size {
            found = true;
        } else if at < texture.offset + need && texture.offset < at + size {
            return Err(TextureError::format(
                WHAT,
                format!(
                    "texture {} shares its pixels with texture {}: not changed, it would change both",
                    texture.name, t.name
                ),
            ));
        }
    }
    if !found {
        return Err(TextureError::NotTexture(texture.name.clone()));
    }
    small_levels(texture)?;
    // only face 0 would be written: the other five stay old
    if cube(bytes, texture)? {
        return Err(TextureError::format(
            WHAT,
            format!("texture {}: cube textures: not written yet", texture.name),
        ));
    }
    let mut patch = BchPatch::new(bytes)?;
    patch.put(texture.offset, data)?;
    Ok(patch.finish()?)
}

/// Whether `texture` of the BCH `bytes` is a cube texture: its unit-0 command list sets a face
/// address (registers 0x086–0x08A) besides 0x085.
pub fn cube(bytes: &[u8], texture: &CgfxTexture) -> Result<bool, TextureError> {
    let bch = Bch::parse(bytes)?;
    let entries = bch.entries(Slot::Textures)?;
    let item = h3d::textures(&bch)?
        .into_iter()
        .zip(&entries)
        .find_map(|((_, t), e)| {
            t.ok()
                .filter(|t| t.name == texture.name && t.offset as usize == texture.offset)
                .map(|_| e.offset)
        })
        .ok_or_else(|| TextureError::NotTexture(texture.name.clone()))?;
    let main = bch.section(h3d::Section::Main);
    let word = |k: usize| {
        main.get(item as usize + k..item as usize + k + 4)
            .map(|w| u32::from_le_bytes(w.try_into().unwrap()) as usize)
    };
    let (Some(list), Some(words)) = (word(0), word(4)) else {
        return Err(TextureError::format(
            WHAT,
            format!("texture {}'s item ends early", texture.name),
        ));
    };
    let list = bch.span(h3d::Section::Commands).offset as usize + list;
    for register in 0x086..=0x08A {
        if !h3d::command_words(bytes, list, words, register)?.is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The pixel data for `texture` of `bytes` from `image`: every level encoded from it, as for
/// CGFX. Refused for a texture with a level under a whole tile (8 × 8), whose layout is not
/// known (none of the samples has one, survey §12): such a texture is not written at all.
pub fn pixels(
    bytes: &[u8],
    texture: &CgfxTexture,
    image: &crate::pica::Rgba,
) -> Result<Vec<u8>, TextureError> {
    if whole_levels(texture) == 0 {
        return Err(TextureError::format(
            WHAT,
            format!(
                "texture {} is {}×{}, under 8×8: not written",
                texture.name, texture.width, texture.height
            ),
        ));
    }
    small_levels(texture)?;
    let data = crate::pica::encode_levels(texture.format, image, texture.levels)?;
    let fits = texture
        .offset
        .checked_add(data.len())
        .is_some_and(|end| end <= bytes.len());
    if data.len() != texture.size || !fits {
        return Err(TextureError::format(
            WHAT,
            format!(
                "texture {} has fewer bytes than its size needs",
                texture.name
            ),
        ));
    }
    Ok(data)
}

/// Refuses a texture with a level under a whole tile.
fn small_levels(texture: &CgfxTexture) -> Result<(), TextureError> {
    if whole_levels(texture) < texture.levels {
        return Err(TextureError::format(
            WHAT,
            format!(
                "texture {}: small mip levels: not written yet",
                texture.name
            ),
        ));
    }
    Ok(())
}

/// How many of a BCH texture's levels are whole tiles (8 × 8 or more): its levels count by
/// halving alone, and the smaller ones are not shown.
pub fn whole_levels(texture: &CgfxTexture) -> u32 {
    (0..texture.levels)
        .take_while(|&l| texture.width >> l >= 8 && texture.height >> l >= 8)
        .count() as u32
}

/// Drops whatever follows the extent of the BCH that `bytes` start with: a tail is not held.
pub fn trim(bytes: &mut Vec<u8>) {
    if h3d::is_bch(bytes)
        && let Some(extent) = h3d::stated_extent(bytes)
        && (extent as usize) < bytes.len()
    {
        bytes.truncate(extent as usize);
        bytes.shrink_to_fit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::{self, Filter};
    use crate::pica::{self, Format};
    use crate::project::{Holder, TextureProject};
    use crate::testing::project_with;
    use citrus_core::output::Cancel;
    use citrustool_h3d::testing::bch;

    fn fixture(compat: u8) -> Vec<u8> {
        bch(
            compat,
            &[
                ("grass", 32, 16, 12, 2),
                ("sky", 8, 64, 0, 1),
                ("dirt", 16, 16, 4, 1),
            ],
        )
    }

    #[test]
    fn bch_textures_decode_like_cgfx() {
        for compat in [0x07, 0x21, 0x22] {
            let b = fixture(compat);
            let list = textures(&b).unwrap();
            let names: Vec<_> = list.iter().map(|t| t.name.as_str()).collect();
            assert_eq!(names, ["grass", "sky", "dirt"]);
            let t = &list[0];
            assert_eq!(
                (t.width, t.height, t.format, t.levels),
                (32, 16, Format::Etc1, 2)
            );
            assert_eq!(t.size, pica::data_size(Format::Etc1, 32, 16, 2));
            let dir = project_with(&[("0000/romfs/m.bch", b.clone())]);
            let p = TextureProject::open(dir.path()).unwrap();
            let images = p.images("0000/romfs/m.bch").unwrap();
            for ((entry, image), t) in images.iter().zip(&list) {
                let level0 = t.width * t.height * t.format.bits() / 8;
                let want =
                    pica::decode(t.format, &b[t.offset..t.offset + level0], t.width, t.height)
                        .unwrap();
                assert_eq!((entry.name.as_str(), image), (t.name.as_str(), &want));
            }
            let levels = p.levels("0000/romfs/m.bch", "grass").unwrap();
            assert_eq!(levels.len(), 2);
            assert_eq!((levels[1].width, levels[1].height), (16, 8));
        }
    }

    fn word(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    /// Texture item `i`'s unit-0 command list: its file position and word count.
    fn list_of(b: &[u8], i: usize) -> (usize, usize) {
        let h = h3d::header(b).unwrap();
        let main = h.main.offset as usize;
        let table = main + word(b, main + 3 * 12) as usize;
        let item = main + word(b, table + 4 * i) as usize;
        (
            h.commands.offset as usize + word(b, item) as usize,
            word(b, item + 4) as usize,
        )
    }

    /// Per texture item, the values its list writes to 0x082, 0x084, 0x085 and 0x08E.
    fn texture_words(b: &[u8]) -> Vec<Vec<(u16, Vec<u32>)>> {
        let h = h3d::header(b).unwrap();
        let main = h.main.offset as usize;
        let count = word(b, main + 3 * 12 + 4) as usize;
        (0..count)
            .map(|i| {
                let (list, words) = list_of(b, i);
                [0x082u16, 0x084, 0x085, 0x08E]
                    .into_iter()
                    .map(|r| {
                        let found = h3d::command_words(b, list, words, r).unwrap();
                        (r, found.iter().map(|c| word(b, c.at)).collect())
                    })
                    .collect()
            })
            .collect()
    }

    fn gradient(w: usize, h: usize) -> pica::Rgba {
        let mut image = pica::Rgba::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let v = (x * 255 / w) as u8;
                image.pixels[y * w + x] = [v, (y * 255 / h) as u8, 255 - v, 200];
            }
        }
        image
    }

    #[test]
    fn a_bch_texture_writes_in_place_and_reads_back() {
        const PATH: &str = "0000/romfs/m.bch";
        for compat in [0x07, 0x21, 0x22] {
            for (number, format) in [(13u8, Format::Etc1A4), (0, Format::Rgba8)] {
                let plain = bch(
                    compat,
                    &[
                        ("keep", 8, 8, number, 1),
                        ("new", 16, 16, number, 2),
                        ("last", 8, 8, number, 1),
                    ],
                );
                let mut file = plain.clone();
                file.extend([0xA5u8; 300]);
                let before = textures(&plain).unwrap();
                let t = before[1].clone();
                assert_eq!((t.name.as_str(), t.format), ("new", format));
                // the pure write: only the texture's own bytes
                let data = vec![7u8; t.size];
                let out = replace(&plain, &t, &data).unwrap();
                assert_eq!(out.len(), plain.len());
                assert_eq!(&out[t.offset..t.offset + t.size], &data[..]);
                assert_eq!(out[..t.offset], plain[..t.offset]);
                assert_eq!(out[t.offset + t.size..], plain[t.offset + t.size..]);
                // through the project, from an image
                let dir = project_with(&[(PATH, file.clone())]);
                let p = TextureProject::open(dir.path()).unwrap();
                let (entry, _) = p.images(PATH).unwrap().remove(1);
                let image = gradient(16, 16);
                p.replace(PATH, &[(entry, image.clone())]).unwrap();
                let now = std::fs::read(dir.path().join(PATH)).unwrap();
                assert_eq!(now.len(), file.len(), "{compat:#x} {format:?}");
                assert_eq!(&now[plain.len()..], &file[plain.len()..], "the tail stays");
                let whole = pica::encode_levels(format, &image, 2).unwrap();
                assert_eq!(whole.len(), t.size, "every level, as for CGFX");
                assert_eq!(&now[t.offset..t.offset + t.size], &whole[..]);
                assert_eq!(now[..t.offset], plain[..t.offset]);
                assert_eq!(
                    now[t.offset + t.size..plain.len()],
                    plain[t.offset + t.size..]
                );
                assert_eq!(textures(&now[..plain.len()]).unwrap(), before);
                assert_eq!(texture_words(&now), texture_words(&plain));
                let level0 = 16 * 16 * format.bits() / 8;
                let (_, shown) = p.images(PATH).unwrap().remove(1);
                assert_eq!(
                    shown,
                    pica::decode(format, &whole[..level0], 16, 16).unwrap()
                );
                // restore gives the whole original file
                assert!(p.restore(PATH).unwrap());
                assert_eq!(std::fs::read(dir.path().join(PATH)).unwrap(), file);
            }
        }
    }

    #[test]
    fn a_packed_bch_keeps_its_tail() {
        const PATH: &str = "0000/romfs/m.bin";
        let plain = fixture(0x22);
        let mut whole = plain.clone();
        whole.extend([0x5Au8; 64]);
        let packed = citrustool_archive::lz11::compress(&whole);
        let dir = project_with(&[(PATH, packed.clone())]);
        let p = TextureProject::open(dir.path()).unwrap();
        let (entry, _) = p.images(PATH).unwrap().remove(1);
        p.replace(PATH, &[(entry, gradient(8, 64))]).unwrap();
        let now = std::fs::read(dir.path().join(PATH)).unwrap();
        let unpacked = crate::lz11::decompress(&now).unwrap();
        assert_eq!(unpacked.len(), whole.len());
        assert_eq!(&unpacked[plain.len()..], &whole[plain.len()..]);
        assert!(p.restore(PATH).unwrap());
        assert_eq!(std::fs::read(dir.path().join(PATH)).unwrap(), packed);
    }

    #[test]
    fn the_second_of_two_textures_of_one_name_is_targeted() {
        const PATH: &str = "0000/romfs/m.bch";
        let b = bch(0x22, &[("same", 16, 16, 0, 1), ("same", 16, 16, 0, 1)]);
        let list = textures(&b).unwrap();
        assert_eq!(list.len(), 2);
        assert_ne!(list[0].offset, list[1].offset);
        let dir = project_with(&[(PATH, b.clone())]);
        let p = TextureProject::open(dir.path()).unwrap();
        let entries = p.entries(PATH).unwrap();
        assert_eq!((entries[0].index, entries[1].index), (0, 1));
        let (second, _) = p.images(PATH).unwrap().remove(1);
        assert_eq!(second.index, 1);
        p.replace(PATH, &[(second, gradient(16, 16))]).unwrap();
        let now = std::fs::read(dir.path().join(PATH)).unwrap();
        let (a, c) = (&list[0], &list[1]);
        assert_eq!(
            now[a.offset..a.offset + a.size],
            b[a.offset..a.offset + a.size],
            "the first one stays"
        );
        assert_ne!(
            now[c.offset..c.offset + c.size],
            b[c.offset..c.offset + c.size],
            "the second one changed"
        );
    }

    #[test]
    fn a_shared_texture_is_refused() {
        const PATH: &str = "0000/romfs/m.bch";
        // the same address, and one 128 bytes into the other's pixels
        for shift in [0u32, 128] {
            let mut b = bch(0x22, &[("one", 16, 16, 0, 1), ("two", 16, 16, 0, 1)]);
            let address = |b: &[u8], i: usize| {
                let (list, words) = list_of(b, i);
                h3d::command_words(b, list, words, 0x085).unwrap()[0].at
            };
            let value = word(&b, address(&b, 0)) + shift;
            let at = address(&b, 1);
            b[at..at + 4].copy_from_slice(&value.to_le_bytes());
            let list = textures(&b).unwrap();
            assert_eq!(list.len(), 2);
            assert_eq!(list[1].offset, list[0].offset + shift as usize);
            let err = replace(&b, &list[0], &vec![0u8; list[0].size]).unwrap_err();
            assert!(err.to_string().contains("two"), "{err}");
            let err = replace(&b, &list[1], &vec![0u8; list[1].size]).unwrap_err();
            assert!(err.to_string().contains("one"), "{err}");
            let dir = project_with(&[(PATH, b.clone())]);
            let p = TextureProject::open(dir.path()).unwrap();
            let (entry, _) = p.images(PATH).unwrap().remove(0);
            let err = p.replace(PATH, &[(entry, gradient(16, 16))]).unwrap_err();
            assert!(err.to_string().contains("two"), "{err}");
            assert_eq!(std::fs::read(dir.path().join(PATH)).unwrap(), b);
        }
    }

    #[test]
    fn small_mip_levels_are_refused() {
        const PATH: &str = "0000/romfs/m.bch";
        // 16×16 in three levels: the last is 4×4, under a whole tile
        let b = bch(0x22, &[("small", 16, 16, 0, 3), ("fine", 16, 16, 0, 2)]);
        let list = textures(&b).unwrap();
        let err = pixels(&b, &list[0], &gradient(16, 16)).unwrap_err();
        assert!(
            err.to_string()
                .contains("small mip levels: not written yet"),
            "{err}"
        );
        let err = replace(&b, &list[0], &vec![0u8; list[0].size]).unwrap_err();
        assert!(
            err.to_string()
                .contains("small mip levels: not written yet"),
            "{err}"
        );
        let data = pixels(&b, &list[1], &gradient(16, 16)).unwrap();
        assert_eq!(
            data,
            pica::encode_levels(Format::Rgba8, &gradient(16, 16), 2).unwrap()
        );
        let dir = project_with(&[(PATH, b.clone())]);
        let p = TextureProject::open(dir.path()).unwrap();
        let (entry, _) = p.images(PATH).unwrap().remove(0);
        assert!(p.replace(PATH, &[(entry, gradient(16, 16))]).is_err());
        assert_eq!(
            std::fs::read(dir.path().join(PATH)).unwrap(),
            b,
            "nothing half updated"
        );
    }

    #[test]
    fn a_cube_texture_is_refused() {
        const PATH: &str = "0000/romfs/m.bch";
        let mut b = bch(0x22, &[("plain", 16, 16, 0, 1), ("cube", 16, 16, 0, 1)]);
        // texture 1's format command made a face-address write: a cube texture's list
        let (list, words) = list_of(&b, 1);
        let at = h3d::command_words(&b, list, words, 0x08E).unwrap()[0].at;
        b[at + 4..at + 6].copy_from_slice(&0x086u16.to_le_bytes());
        let list = textures(&b).unwrap();
        assert_eq!(list.len(), 2);
        assert!(!cube(&b, &list[0]).unwrap());
        assert!(cube(&b, &list[1]).unwrap());
        let err = replace(&b, &list[1], &vec![0u8; list[1].size]).unwrap_err();
        assert!(
            err.to_string().contains("cube textures: not written yet"),
            "{err}"
        );
        assert!(replace(&b, &list[0], &vec![0u8; list[0].size]).is_ok());
        let dir = project_with(&[(PATH, b.clone())]);
        let p = TextureProject::open(dir.path()).unwrap();
        let (entry, _) = p.images(PATH).unwrap().remove(1);
        let err = p.replace(PATH, &[(entry, gradient(16, 16))]).unwrap_err();
        assert!(
            err.to_string().contains("cube textures: not written yet"),
            "{err}"
        );
        assert_eq!(std::fs::read(dir.path().join(PATH)).unwrap(), b);
    }

    #[test]
    fn a_texture_under_a_whole_tile_is_refused_early() {
        let b = fixture(0x22);
        let mut t = textures(&b).unwrap().remove(0);
        t.width = 4;
        let err = pixels(&b, &t, &gradient(4, 16)).unwrap_err();
        assert!(err.to_string().contains("under 8×8: not written"), "{err}");
    }

    #[test]
    fn a_file_changed_since_it_was_read_is_not_mixed() {
        const PATH: &str = "0000/romfs/m.bch";
        let first = fixture(0x22);
        let dir = project_with(&[(PATH, first.clone())]);
        let p = TextureProject::open(dir.path()).unwrap();
        let (_, bytes) = p.read(PATH).unwrap();
        let t = textures(&bytes).unwrap().remove(1);
        let out = replace(&bytes, &t, &vec![9u8; t.size]).unwrap();
        // another BCH with a tail is put there after the read
        let mut other = bch(0x22, &[("x", 64, 64, 0, 1)]);
        other.extend([1u8; 64]);
        std::fs::write(dir.path().join(PATH), &other).unwrap();
        let err = p.store(PATH, &bytes, &out).unwrap_err();
        assert!(
            err.to_string().contains("changed since it was read"),
            "{err}"
        );
        assert_eq!(std::fs::read(dir.path().join(PATH)).unwrap(), other);
    }

    #[test]
    fn a_tail_past_the_read_limit_stays_and_is_not_read() {
        const PATH: &str = "0000/romfs/big.bch";
        let plain = fixture(0x22);
        let dir = project_with(&[(PATH, plain.clone())]);
        let full = dir.path().join(PATH);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&full)
            .unwrap()
            .set_len(65 << 20)
            .unwrap();
        let p = TextureProject::open(dir.path()).unwrap();
        let (entry, _) = p.images(PATH).unwrap().remove(1);
        let (before, _) = crate::project::read_so_far();
        p.replace(PATH, &[(entry, gradient(8, 64))]).unwrap();
        let (after, _) = crate::project::read_so_far();
        assert!(after - before < 1 << 20, "{} bytes read", after - before);
        assert_eq!(std::fs::metadata(&full).unwrap().len(), 65 << 20);
        assert!(p.restore(PATH).unwrap());
        let back = std::fs::read(&full).unwrap();
        assert_eq!(&back[..plain.len()], &plain[..]);
        assert!(back[plain.len()..].iter().all(|&x| x == 0));
    }

    #[test]
    fn a_wrong_size_is_refused() {
        let b = fixture(0x22);
        let c = crate::testing::cgfx_bytes(&[("grass", 32, 16, Format::Etc1, 2)], &[]);
        let dir = project_with(&[
            ("0000/romfs/m.bch", b.clone()),
            ("0000/romfs/m.bcres", c.clone()),
        ]);
        let p = TextureProject::open(dir.path()).unwrap();
        let said = |path: &str| {
            let (entry, _) = p.images(path).unwrap().remove(0);
            let mut entry = entry;
            entry.file = path.to_string();
            p.replace(path, &[(entry, gradient(8, 8))])
                .unwrap_err()
                .to_string()
        };
        assert_eq!(said("0000/romfs/m.bch"), said("0000/romfs/m.bcres"));
        let t = &textures(&b).unwrap()[0];
        let ct = &crate::cgfx::textures(&c).unwrap()[0];
        assert_eq!(t.size, ct.size);
        let bch_err = replace(&b, t, &[0u8; 10]).unwrap_err().to_string();
        let cgfx_err = crate::cgfx::replace(&c, ct, &[0u8; 10])
            .unwrap_err()
            .to_string();
        assert_eq!(bch_err.replacen("BCH", "CGFX", 1), cgfx_err);
        assert_eq!(
            std::fs::read(dir.path().join("0000/romfs/m.bch")).unwrap(),
            b
        );
    }

    #[test]
    fn folder_import_takes_bch_as_it_takes_cgfx() {
        let b = fixture(0x22);
        let c = crate::testing::cgfx_bytes(&[("wood", 16, 8, Format::Rgb565, 1)], &[]);
        let dir = project_with(&[
            ("0000/romfs/m.bch", b.clone()),
            ("0000/romfs/t.bcres", c.clone()),
        ]);
        let p = TextureProject::open(dir.path()).unwrap();
        let out = tempfile::tempdir().unwrap();
        let report =
            folder::export(&p, &Filter::default(), out.path(), &Cancel::default()).unwrap();
        assert_eq!((report.files, report.textures), (2, 4));
        let red = |png: &std::path::Path| {
            let mut image = folder::read_png(png).unwrap();
            image
                .pixels
                .iter_mut()
                .for_each(|px| *px = [255, 0, 0, 255]);
            folder::write_png(png, &image).unwrap();
        };
        red(&out.path().join("0000/romfs/m.bch/sky.png"));
        red(&out.path().join("0000/romfs/t.bcres/wood.png"));
        let dry = folder::import(&p, out.path(), false, &Cancel::default()).unwrap();
        assert_eq!(dry.changes.len(), 2, "{dry:?}");
        assert!(dry.refused.is_empty(), "{dry:?}");
        assert!(dry.written.is_empty());
        assert_eq!(
            std::fs::read(dir.path().join("0000/romfs/m.bch")).unwrap(),
            b
        );
        assert!(
            !dir.path().join(crate::project::ORIGINALS).exists(),
            "a dry run writes nothing"
        );
        let done = folder::import(&p, out.path(), true, &Cancel::default()).unwrap();
        assert_eq!(done.written.len(), 2, "{done:?}");
        for (path, name) in [("0000/romfs/m.bch", "sky"), ("0000/romfs/t.bcres", "wood")] {
            let (_, image) = p
                .images(path)
                .unwrap()
                .into_iter()
                .find(|(e, _)| e.name == name)
                .unwrap();
            assert_eq!(image.get(0, 0), [255, 0, 0, 255], "{path}");
        }
        let again = folder::import(&p, out.path(), false, &Cancel::default()).unwrap();
        assert!(again.changes.is_empty());
    }

    #[test]
    fn a_camelot_bch_in_a_narc_saves_and_restores() {
        use citrustool_archive::members;
        use citrustool_archive::testing::narc_bytes;
        let plain = fixture(0x21);
        let mut tailed = plain.clone();
        tailed.extend([0x3Cu8; 40]);
        let camelot = citrustool_archive::camelot::compress(&tailed).unwrap();
        let inner = narc_bytes(false, false, 4, &[("a", &plain), ("b", &camelot)]);
        // one level, and the same NARC as a member of another
        let outer = narc_bytes(false, false, 4, &[("x", b"sibling data"), ("y", &inner)]);
        for (file, narc) in [
            ("0000/romfs/one.narc", &inner),
            ("0000/romfs/two.narc", &outer),
        ] {
            let dir = project_with(&[(file, narc.clone())]);
            let root = dir.path();
            let p = TextureProject::open(root).unwrap();
            let paths: Vec<String> = p.files().into_iter().map(|f| f.path).collect();
            assert_eq!(paths.len(), 2, "{paths:?}");
            let (sibling, path) = (&paths[0], &paths[1]);
            let parent = path.rsplit_once("::").unwrap().0.to_string();
            let read = |at: &str| members::read(root, at).unwrap();
            let sibling_before = read(sibling);
            let (entry, _) = p.images(path).unwrap().remove(1);
            p.replace(path, &[(entry, gradient(8, 64))]).unwrap();
            let again = TextureProject::open(root).unwrap();
            assert_eq!(again.images(path).unwrap()[1].1, {
                let t = &textures(&plain).unwrap()[1];
                let data = pica::encode(t.format, &gradient(8, 64)).unwrap();
                pica::decode(t.format, &data, 8, 64).unwrap()
            });
            let now = read(path);
            assert_eq!(now.len(), tailed.len(), "{file}");
            assert_eq!(
                &now[plain.len()..],
                &tailed[plain.len()..],
                "the tail stays"
            );
            assert_eq!(read(sibling), sibling_before, "{file}: the sibling");
            assert!(again.changed(path), "{file}");
            assert!(members::changed(root, path).unwrap());
            if parent != file {
                assert!(
                    members::changed(root, &parent).unwrap(),
                    "{file}: the parent"
                );
                assert_eq!(read(&format!("{file}::0")), b"sibling data");
            }
            assert!(again.changed(file), "{file}: the archive as a whole");
            assert!(again.restore(path).unwrap());
            assert_eq!(std::fs::read(root.join(file)).unwrap(), *narc, "{file}");
            assert!(!again.changed(path));
        }
    }

    #[test]
    fn aliased_bch_textures_decode_within_the_budget() {
        for shared_item in [true, false] {
            let b = citrustool_h3d::testing::aliased_textures(512, shared_item);
            let budget = h3d::texture::DECODED_PER_BYTE * b.len() as u64;
            let listed = textures(&b).unwrap();
            let decoded: u64 = listed
                .iter()
                .map(|t| {
                    (0..t.levels)
                        .map(|l| ((t.width * t.height) >> (2 * l)) as u64 * 4)
                        .sum::<u64>()
                })
                .sum();
            assert!(decoded <= budget, "{shared_item}: {decoded} of {budget}");
            assert!(listed.len() < 64, "{shared_item}: {} listed", listed.len());
            let dir = project_with(&[("0000/romfs/m.bch", b.clone())]);
            let p = TextureProject::open(dir.path()).unwrap();
            let images = p.images("0000/romfs/m.bch").unwrap();
            let pixels: u64 = images
                .iter()
                .map(|(_, i)| (i.width * i.height) as u64 * 4)
                .sum();
            assert!(pixels <= budget, "{shared_item}: {pixels} of {budget}");
        }
    }

    #[test]
    fn a_bch_is_read_by_its_extent_not_its_tail() {
        let plain = fixture(0x22);
        let mut short = plain.clone();
        short.extend([0u8; 1000]);
        let dir = project_with(&[
            ("0000/romfs/s.bch", short),
            ("0000/romfs/big.bch", plain.clone()),
        ]);
        // a tail past 64 MiB, sparse: the BCH itself is small
        let big = dir.path().join("0000/romfs/big.bch");
        std::fs::OpenOptions::new()
            .write(true)
            .open(&big)
            .unwrap()
            .set_len(65 << 20)
            .unwrap();
        let p = TextureProject::open(dir.path()).unwrap();
        let (before, _) = crate::project::read_so_far();
        assert_eq!(p.entries("0000/romfs/big.bch").unwrap().len(), 3);
        assert_eq!(p.images("0000/romfs/big.bch").unwrap().len(), 3);
        let stored = p.stored("0000/romfs/big.bch").unwrap();
        assert_eq!(stored.bytes, plain, "the extent only");
        let (after, _) = crate::project::read_so_far();
        assert!(after - before < 1 << 20, "{} bytes read", after - before);
        // a short tail is not held either
        assert_eq!(p.stored("0000/romfs/s.bch").unwrap().bytes, plain);
    }

    #[test]
    fn a_bch_texture_lists_and_exports_as_png() {
        let plain = fixture(0x21);
        let packed = citrustool_archive::lz11::compress(&plain);
        let camelot = citrustool_archive::camelot::compress(&plain).unwrap();
        let empty = bch(0x22, &[]);
        let dir = project_with(&[
            ("0000/romfs/a/m.bch", plain.clone()),
            ("0000/romfs/a/p.bin", packed),
            ("0000/romfs/a/c.bin", camelot),
            ("0000/romfs/a/none.bch", empty),
        ]);
        let p = TextureProject::open(dir.path()).unwrap();
        let files: Vec<_> = p.files().into_iter().map(|f| (f.path, f.holder)).collect();
        assert_eq!(
            files,
            [
                ("0000/romfs/a/c.bin".to_string(), Holder::PackedBch),
                ("0000/romfs/a/m.bch".to_string(), Holder::Bch),
                ("0000/romfs/a/p.bin".to_string(), Holder::PackedBch),
            ]
        );
        for (path, _) in &files {
            assert_eq!(p.entries(path).unwrap().len(), 3, "{path}");
            let stored = p.stored(path).unwrap();
            assert_eq!(stored.bytes, plain);
            assert_eq!(
                stored.images[1].unwrap().offset,
                textures(&plain).unwrap()[1].offset
            );
        }
        let out = tempfile::tempdir().unwrap();
        let report =
            folder::export(&p, &Filter::default(), out.path(), &Cancel::default()).unwrap();
        assert_eq!((report.files, report.textures), (3, 9));
        let mut pngs = Vec::new();
        crate::project::walk(out.path(), "", &mut pngs);
        assert_eq!(pngs.iter().filter(|p| p.ends_with(".png")).count(), 9);
    }

    #[test]
    fn bch_members_of_a_container_list_and_decode() {
        let plain = fixture(0x21);
        let camelot = citrustool_archive::camelot::compress(&plain).unwrap();
        let narc = citrustool_archive::testing::narc_bytes(
            false,
            false,
            4,
            &[("a", &plain), ("b", &camelot)],
        );
        let dir = project_with(&[("0000/romfs/m.narc", narc)]);
        let p = TextureProject::open(dir.path()).unwrap();
        let files = p.files();
        // a container unpacks its members' codecs as it reads them: both are plain BCH here
        let holders: Vec<_> = files.iter().map(|f| f.holder).collect();
        assert_eq!(holders, [Holder::Bch, Holder::Bch]);
        for f in &files {
            assert!(f.path.starts_with("0000/romfs/m.narc::"), "{}", f.path);
            let images = p.images(&f.path).unwrap();
            assert_eq!(images.len(), 3);
            let t = &textures(&plain).unwrap()[2];
            let level0 = t.width * t.height * t.format.bits() / 8;
            let direct = pica::decode(
                t.format,
                &plain[t.offset..t.offset + level0],
                t.width,
                t.height,
            )
            .unwrap();
            assert_eq!(images[2].1, direct);
        }
    }

    #[test]
    fn a_bch_reaching_into_a_blz_stream_is_no_plain_bch() {
        // a BLZ footer after the BCH whose raw prefix ends 16 bytes before the BCH's extent
        let b = fixture(0x22);
        let n = b.len() + 8;
        let prefix = b.len() - 16;
        let mut packed = b.clone();
        packed.extend((8u32 << 24 | (n - prefix) as u32).to_le_bytes());
        packed.extend(4u32.to_le_bytes());
        assert!(citrustool_archive::blz::footer_of(&packed).is_some());
        assert!(!plain_sound(&packed));
        // a footer whose raw prefix holds the whole BCH leaves it plain
        let mut b = fixture(0x22);
        b.extend(citrustool_archive::blz::compress(&[0; 0x400]).unwrap());
        assert!(plain_sound(&b));
    }

    #[test]
    fn a_relocated_bch_is_not_listed() {
        let mut b = fixture(0x22);
        b[0x40] |= 2;
        assert_eq!(has_textures(&b[..HEAD]), Some(false));
        let dir = project_with(&[("0000/romfs/m.bch", b)]);
        assert!(TextureProject::open(dir.path()).unwrap().files().is_empty());
    }

    #[test]
    fn restoring_reads_only_a_head() {
        let big = crate::testing::cgfx_bytes(&[("big", 512, 512, Format::Rgba8, 1)], &[]);
        assert!(big.len() > 1 << 20);
        let dir = project_with(&[("0000/romfs/m.bcres", big)]);
        let p = TextureProject::open(dir.path()).unwrap();
        let (before, _) = crate::project::read_so_far();
        assert!(!p.restore("0000/romfs/m.bcres").unwrap());
        let (after, _) = crate::project::read_so_far();
        assert!(after - before < 64 << 10, "{} bytes read", after - before);
    }

    #[test]
    fn a_plain_bch_with_a_blz_looking_end_stays_a_bch() {
        // a BCH in front of packed zeros: BLZ of the BCH and the zeros, the BCH its raw prefix
        let plain = fixture(0x22);
        let mut b = plain.clone();
        b.extend(citrustool_archive::blz::compress(&[0; 0x400]).unwrap());
        assert!(citrustool_archive::blz::is_blz(&b));
        // the probe takes it for BLZ, the BCH's own header for a plain BCH: its bytes are the
        // same either way
        let probe = citrustool_archive::wrap::head(&b, b.len(), 16);
        assert!(matches!(
            probe,
            Some((citrustool_archive::wrap::Wrap::Blz, _))
        ));
        assert_eq!(Holder::of("m.bch", &b), Some(Holder::Bch));
        assert_eq!(textures(&b).unwrap(), textures(&plain).unwrap());
    }
}
