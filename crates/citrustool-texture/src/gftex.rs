//! GF texture (Game Freak, Pokémon Sun and Moon on): one texture by name, in a GARC, in a pack or
//! in a GF model pack.
//!
//! A magic, the number of sections (1), the section's name `texture` at 0x08 and its length at
//! 0x10; then the pixels' length, the name (64 bytes), the size, the format and the number of
//! levels, and from 0x80 on the pixels, largest level first. What follows them is the padding
//! of the container and stays. A shader has the same magic, so the section's name tells.
//!
//! An image goes back at its size and format, so the header stays as it is.

use crate::TextureError;
use crate::cgfx::CgfxTexture;
use crate::layout::{u16_at, u32_at};
use crate::pica::{self, Format, Rgba};

const WHAT: &str = "GF texture";
/// The two magics the games have (little-endian, they read as dates).
const MAGICS: [u32; 2] = [0x1504_1213, 0x1411_0400];
/// How many first bytes [`is_texture`] needs to see.
pub const TELLS: usize = 0x1C;
/// Where the pixels start.
const PIXELS: usize = 0x80;
/// The section's length counts from here on.
const SECTION: usize = 0x18;
const NAME: usize = 0x28;
const NAME_LEN: usize = 64;

fn bad(why: impl Into<String>) -> TextureError {
    TextureError::format(WHAT, why)
}

fn format_of(code: u16) -> Option<Format> {
    Some(match code {
        0x02 => Format::Rgb565,
        0x03 => Format::Rgb8,
        0x04 => Format::Rgba8,
        0x16 => Format::Rgba4,
        0x17 => Format::Rgba5551,
        0x23 => Format::La8,
        0x24 => Format::Hilo8,
        0x25 => Format::L8,
        0x26 => Format::A8,
        0x27 => Format::La4,
        0x28 => Format::L4,
        0x29 => Format::A4,
        0x2A => Format::Etc1,
        0x2B => Format::Etc1A4,
        _ => return None,
    })
}

/// Whether a file that starts as `head` is a GF texture, or None when `head` is too short to
/// say ([`TELLS`]).
pub fn is_texture(head: &[u8]) -> Option<bool> {
    let word = |at: usize| Some(u32::from_le_bytes(head.get(at..at + 4)?.try_into().ok()?));
    if !MAGICS.contains(&word(0)?) || word(4)? != 1 || head.get(8..16)? != b"texture\0" {
        return Some(false);
    }
    let pixels = word(0x18)?;
    Some(word(0x10)?.checked_sub(pixels) == Some((PIXELS - SECTION) as u32))
}

/// The name of the GF texture that starts as `head` (0x68 bytes tell), as [`textures`] gives it.
pub fn name(head: &[u8]) -> Option<String> {
    if is_texture(head) != Some(true) {
        return None;
    }
    let name = head.get(NAME..NAME + NAME_LEN)?;
    let end = name.iter().position(|&c| c == 0).unwrap_or(NAME_LEN);
    let name = String::from_utf8_lossy(&name[..end]).into_owned();
    Some(match name.strip_suffix(".tga") {
        Some(stem) if !stem.is_empty() => stem.to_string(),
        _ => name,
    })
}

/// The one texture of the GF texture `b`, named as the game names it without `.tga`.
pub fn textures(b: &[u8]) -> Result<Vec<CgfxTexture>, TextureError> {
    if is_texture(b) != Some(true) {
        return Err(bad("no GF texture header"));
    }
    let name = name(b).ok_or_else(|| bad("the header is cut short"))?;
    let code = u16_at(b, 0x6C)?;
    let format =
        format_of(code).ok_or_else(|| bad(format!("{name}: no texture format {code:#x}")))?;
    let (width, height) = (usize::from(u16_at(b, 0x68)?), usize::from(u16_at(b, 0x6A)?));
    let levels = u32::from(u16_at(b, 0x6E)?);
    let tiles = |v: usize| v > 0 && v % 8 == 0 && v <= 1024;
    if !tiles(width) || !tiles(height) || !(1..=8).contains(&levels) {
        return Err(bad(format!(
            "{name}: {width}×{height} with {levels} levels is no texture"
        )));
    }
    let size = u32_at(b, 0x18)? as usize;
    if size != pica::data_size(format, width, height, levels) {
        return Err(bad(format!("{name}: its data has not the size it says")));
    }
    if b.len() < PIXELS + size {
        return Err(bad(format!("{name}: its data lies outside the file")));
    }
    Ok(vec![CgfxTexture {
        name,
        width,
        height,
        format,
        levels,
        offset: PIXELS,
        size,
    }])
}

/// The file `b` with `image` in place of its texture `t` ([`crate::ctpk::replace`]: the same
/// size and format, every level made again).
pub fn replace(b: &[u8], t: &CgfxTexture, image: &Rgba) -> Result<Vec<u8>, TextureError> {
    pica::replace_at(WHAT, b, t, image)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Holder, TextureProject};
    use crate::testing::{gftex_bytes, project_with};

    #[test]
    fn a_texture_is_read_with_its_place() {
        let b = gftex_bytes("cup.tga", 32, 16, Format::Rgba8, 2);
        let all = textures(&b).unwrap();
        assert_eq!(all.len(), 1);
        let t = &all[0];
        assert_eq!(
            (t.name.as_str(), t.width, t.height, t.format, t.levels),
            ("cup", 32, 16, Format::Rgba8, 2)
        );
        assert_eq!((t.offset, t.offset + t.size), (0x80, b.len()));
        // a container's padding after it changes nothing
        let mut padded = b.clone();
        padded.resize(b.len() + 0x40, 0);
        assert_eq!(textures(&padded).unwrap(), all);
        assert_eq!(is_texture(&b[..TELLS]), Some(true));
        assert_eq!(is_texture(&b[..TELLS - 1]), None);
        for code in 0..0x40 {
            if let Some(f) = format_of(code) {
                let b = gftex_bytes("x", 16, 8, f, 1);
                assert_eq!(textures(&b).unwrap()[0].format, f);
            }
        }
    }

    #[test]
    fn a_shader_or_a_damaged_texture_is_refused() {
        let b = gftex_bytes("cup.tga", 32, 16, Format::Etc1, 1);
        let with = |at: usize, v: &[u8]| {
            let mut c = b.clone();
            c[at..at + v.len()].copy_from_slice(v);
            textures(&c)
        };
        let mut shader = b.clone();
        shader[8..24].copy_from_slice(b"\0\0\0\0\0\0\0\0shader\0\0");
        assert_eq!(is_texture(&shader), Some(false));
        for (at, v) in [
            (0x00, &[0x14][..]),
            (0x04, &[2]),
            (0x08, b"T"),
            (0x10, &[0xFF]),
            (0x18, &[0xFF]),
            (0x68, &[0]),
            (0x68, &[33]),
            (0x6A, &[0, 8]),
            (0x6C, &[1]),
            (0x6E, &[0]),
            (0x6E, &[2]),
        ] {
            assert!(with(at, v).is_err(), "{at:#x}");
        }
        for len in 0..b.len() {
            assert!(textures(&b[..len]).is_err(), "cut at {len}");
        }
    }

    /// Loose, packed, in a GF model pack: listed, read, changed and brought back.
    #[test]
    fn a_project_lists_changes_and_restores_them() {
        use citrustool_archive::{lz11, testing::gf_model_bytes};
        let cup = gftex_bytes("cup.tga", 32, 16, Format::Rgba8, 2);
        let ball = gftex_bytes("ball.tga", 8, 8, Format::Etc1, 1);
        let mut shader = ball.clone();
        shader[8..24].copy_from_slice(b"\0\0\0\0\0\0\0\0shader\0\0");
        let pack = gf_model_bytes([
            &[("m", &[7; 90])],
            &[("ball", &ball), ("cup", &cup)],
            &[("s", &shader)],
            &[],
            &[],
        ]);
        let dir = project_with(&[
            ("0000/romfs/a.bin", cup.clone()),
            ("0000/romfs/b.bin", lz11::compress(&cup)),
            ("0000/romfs/c.bin", pack.clone()),
            ("0000/romfs/d.bin", lz11::compress(&pack)),
            ("0000/romfs/s.bin", shader),
        ]);
        let p = TextureProject::open(dir.path()).unwrap();
        let listed: Vec<_> = p.files().into_iter().map(|f| (f.path, f.holder)).collect();
        let want = [
            ("0000/romfs/a.bin", Holder::GfTexture),
            ("0000/romfs/b.bin", Holder::PackedGfTexture),
            ("0000/romfs/c.bin::textures/ball", Holder::GfTexture),
            ("0000/romfs/c.bin::textures/cup", Holder::GfTexture),
            ("0000/romfs/d.bin::textures/ball", Holder::GfTexture),
            ("0000/romfs/d.bin::textures/cup", Holder::GfTexture),
        ]
        .map(|(path, holder)| (path.to_string(), holder));
        assert_eq!(listed, want);
        for (path, _) in listed {
            let images = p.images(&path).unwrap();
            assert_eq!(images.len(), 1, "{path}");
            let (entry, old) = &images[0];
            assert_eq!(p.stored(&path).unwrap().images[0].unwrap().offset, 0x80);
            assert_eq!(
                p.levels(&path, &entry.name).unwrap().len(),
                entry.levels as usize
            );
            let top = dir.path().join(path.split("::").next().unwrap());
            let before = std::fs::read(&top).unwrap();
            let mut red = Rgba::new(old.width, old.height);
            red.pixels.fill([255, 0, 0, 255]);
            p.replace(&path, &[(entry.clone(), red.clone())]).unwrap();
            let new = &p.images(&path).unwrap()[0].1;
            assert!(new.pixels.iter().all(|p| p[0] > 200 && p[1] < 20), "{path}");
            assert!(p.restore(&path).unwrap());
            assert_eq!(std::fs::read(&top).unwrap(), before, "{path}");
        }
    }
}
