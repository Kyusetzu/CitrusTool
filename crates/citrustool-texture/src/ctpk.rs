//! CTPK (`.ctpk`, `.cptk`): a package of textures by name. After the header come one entry per
//! texture, the bytes of each level, the names, a table of the names' CRC-32 to find them by, one
//! word of the packing tool's options per texture and, from a multiple of 0x80 on, the pixels.
//!
//! An image goes back at its size and format, so every table stays as it is.

use crate::TextureError;
use crate::cgfx::CgfxTexture;
use crate::layout::{u8_at, u16_at, u32_at};
use crate::pica::{self, Format, Rgba};
use std::collections::{HashMap, HashSet};

const WHAT: &str = "CTPK";
const VERSION: u16 = 1;
/// The header's size, and one entry's.
const HEAD: usize = 0x20;
/// The longest name taken: a path on the machine that packed the file.
const LONGEST: usize = 0x400;
/// An entry's kind for a flat texture; the others (cube, one-dimensional) were never seen.
const FLAT: u8 = 2;

fn bad(why: impl Into<String>) -> TextureError {
    TextureError::format(WHAT, why)
}

/// Whether the package `head` starts holds a texture, or None when `head` is too short to say.
pub fn has_textures(head: &[u8]) -> Option<bool> {
    let word = |at: usize| Some(u16::from_le_bytes([*head.get(at)?, *head.get(at + 1)?]));
    Some(head.starts_with(b"CTPK") && word(4)? == VERSION && word(6)? > 0)
}

/// The name of the texture whose source image was `path`: its file name without the extension.
fn short(path: &str) -> &str {
    let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
    file.rsplit_once('.').map_or(file, |(stem, _)| stem)
}

/// `path` whole, without the extension.
fn whole(path: &str) -> String {
    let short = short(path);
    let folders = path.rfind(['/', '\\']).map_or("", |at| &path[..=at]);
    format!("{folders}{short}").replace('\\', "/")
}

/// The textures of a CTPK, in its order. Their names are the source images' file names without
/// the extension; where two would be the same, their folders come with them.
pub fn textures(b: &[u8]) -> Result<Vec<CgfxTexture>, TextureError> {
    if b.get(..4) != Some(b"CTPK".as_slice()) {
        return Err(bad("no CTPK header"));
    }
    let version = u16_at(b, 4)?;
    if version != VERSION {
        return Err(TextureError::Unsupported(format!("CTPK version {version}")));
    }
    let count = usize::from(u16_at(b, 6)?);
    let (start, len) = (u32_at(b, 8)? as usize, u32_at(b, 0xC)? as usize);
    let end = start
        .checked_add(len)
        .filter(|&e| e <= b.len() && start >= HEAD * (count + 1))
        .ok_or_else(|| bad("the image data lies outside the file"))?;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let e = HEAD * (i + 1);
        let from = u32_at(b, e)? as usize;
        let name = b
            .get(from..start)
            .and_then(|n| {
                let end = n.iter().take(LONGEST + 1).position(|&c| c == 0)?;
                Some(&n[..end])
            })
            .ok_or_else(|| bad(format!("texture {i} has no name")))?;
        // the names are the paths on the machine that packed them
        let name = String::from_utf8_lossy(name).into_owned();
        let kind = u8_at(b, e + 0x15)?;
        if kind != FLAT {
            return Err(TextureError::Unsupported(format!(
                "CTPK texture {name} of kind {kind}"
            )));
        }
        let format = u32_at(b, e + 0xC)?;
        let format = Format::from_pica(format)
            .ok_or_else(|| bad(format!("{name}: texture format {format} does not exist")))?;
        let (width, height) = (
            usize::from(u16_at(b, e + 0x10)?),
            usize::from(u16_at(b, e + 0x12)?),
        );
        let levels = u32::from(u8_at(b, e + 0x14)?);
        let tiles = |v: usize| v > 0 && v % 8 == 0 && v <= 1024;
        if !tiles(width) || !tiles(height) || !(1..=8).contains(&levels) {
            return Err(bad(format!(
                "{name}: {width}×{height} with {levels} levels is no texture"
            )));
        }
        let size = u32_at(b, e + 4)? as usize;
        if size != pica::data_size(format, width, height, levels) {
            return Err(bad(format!("{name}: its data has not the size it says")));
        }
        let offset = (u32_at(b, e + 8)? as usize)
            .checked_add(start)
            .filter(|&o| o.checked_add(size).is_some_and(|stop| stop <= end))
            .ok_or_else(|| bad(format!("{name}: its data lies outside the file")))?;
        out.push(CgfxTexture {
            name,
            width,
            height,
            format,
            levels,
            offset,
            size,
        });
    }
    let paths: Vec<String> = out.iter().map(|t| t.name.clone()).collect();
    let mut shorts: HashMap<&str, usize> = HashMap::new();
    let mut wholes: HashMap<String, usize> = HashMap::new();
    for p in &paths {
        *shorts.entry(short(p)).or_default() += 1;
        *wholes.entry(whole(p)).or_default() += 1;
    }
    // a whole name is never another's short one: it has folders, or its short name is taken twice
    let names = paths.iter().map(|p| {
        let whole = || Some(whole(p)).filter(|w| wholes[w] == 1);
        (shorts[short(p)] == 1)
            .then(|| short(p).to_string())
            .or_else(whole)
    });
    let names: Vec<Option<String>> = names.collect();
    // the rest are numbered, past the names there are: images come back by their name
    let mut used: HashSet<String> = names.iter().flatten().cloned().collect();
    let mut number = 0;
    for (i, (t, name)) in out.iter_mut().zip(names).enumerate() {
        t.name = name.unwrap_or_else(|| {
            number = number.max(i) + 1;
            loop {
                let name = format!("{} {number}", short(&paths[i]));
                if used.insert(name.clone()) {
                    return name;
                }
                number += 1;
            }
        });
    }
    Ok(out)
}

/// The package `b` with `image` in place of texture `t`, every level made again from it. The image
/// has the texture's size; every other byte stays.
pub fn replace(b: &[u8], t: &CgfxTexture, image: &Rgba) -> Result<Vec<u8>, TextureError> {
    pica::replace_at(WHAT, b, t, image)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Holder, TextureProject};
    use crate::testing::{ctpk_bytes, project_with};

    fn package() -> Vec<u8> {
        ctpk_bytes(&[
            ("C:/art/ui/cup.tga", 32, 16, Format::Rgba8, 2),
            ("ball.tga", 8, 8, Format::Etc1, 1),
        ])
    }

    #[test]
    fn the_textures_of_a_package_are_read_with_their_place() {
        let b = package();
        let all = textures(&b).unwrap();
        let facts: Vec<_> = all
            .iter()
            .map(|t| {
                (
                    t.name.as_str(),
                    t.width,
                    t.height,
                    t.format,
                    t.levels,
                    t.size,
                )
            })
            .collect();
        assert_eq!(
            facts,
            [
                ("cup", 32, 16, Format::Rgba8, 2, 32 * 16 * 4 + 16 * 8 * 4),
                ("ball", 8, 8, Format::Etc1, 1, 32)
            ]
        );
        assert_eq!(all[0].offset % 0x80, 0);
        assert_eq!(all[1].offset + all[1].size, b.len());
        assert_eq!(has_textures(&b[..8]), Some(true));
        assert_eq!(has_textures(&b[..6]), None);
        assert_eq!(has_textures(&ctpk_bytes(&[])), Some(false));
    }

    #[test]
    fn two_textures_of_one_file_name_are_told_apart() {
        let one = |n| (n, 8, 8, Format::L8, 1);
        let names = |list: &[(&str, usize, usize, Format, u32)]| {
            textures(&ctpk_bytes(list))
                .unwrap()
                .into_iter()
                .map(|t| t.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(&[one("a\\x.tga"), one("b/x.tga"), one("y.tga")]),
            ["a/x", "b/x", "y"]
        );
        assert_eq!(names(&[one("x.tga"), one("x.tga")]), ["x 1", "x 2"]);
    }

    #[test]
    fn a_damaged_or_unknown_package_is_refused() {
        let b = package();
        let with = |at: usize, v: &[u8]| {
            let mut c = b.clone();
            c[at..at + v.len()].copy_from_slice(v);
            textures(&c)
        };
        assert!(matches!(
            with(4, &[2, 0]),
            Err(TextureError::Unsupported(_))
        ));
        assert!(matches!(
            with(0x20 + 0x15, &[0]),
            Err(TextureError::Unsupported(_))
        ));
        for (at, v) in [
            (0x00, &b"CTPX"[..]),
            (0x06, &[0xFF, 0xFF]),
            (0x08, &[0xFF; 4]),
            (0x0C, &[0xFF; 4]),
            (0x20, &[0xFF; 4]),
            (0x24, &[1, 0, 0, 0]),
            (0x28, &[0xFF; 4]),
            (0x2C, &[14, 0, 0, 0]),
            (0x30, &[0, 0]),
            (0x30, &[33, 0]),
            (0x34, &[0]),
            (0x34, &[40]),
        ] {
            assert!(with(at, v).is_err(), "{at:#x}");
        }
        for len in 0..b.len() {
            assert!(textures(&b[..len]).is_err(), "cut at {len}");
        }
    }

    #[test]
    fn a_new_image_changes_its_own_bytes_alone() {
        let b = package();
        let all = textures(&b).unwrap();
        let mut image = Rgba::new(32, 16);
        image.pixels.fill([10, 200, 30, 255]);
        let out = replace(&b, &all[0], &image).unwrap();
        assert_eq!(textures(&out).unwrap(), all);
        let (from, to) = (all[0].offset, all[0].offset + all[0].size);
        assert_eq!((&out[..from], &out[to..]), (&b[..from], &b[to..]));
        let small = pica::decode(Format::Rgba8, &out[from + 32 * 16 * 4..to], 16, 8).unwrap();
        assert!(small.pixels.iter().all(|p| *p == [10, 200, 30, 255]));
        assert!(replace(&b, &all[1], &image).is_err(), "another size");
    }

    /// Two textures of one path, and a third that has the name a number would give the second.
    #[test]
    fn no_two_textures_share_a_name() {
        let one = |path| (path, 8, 8, Format::Rgba8, 1);
        let b = ctpk_bytes(&[one("x.tga"), one("x.tga"), one("x 2.tga"), one("x 3.tga")]);
        let names: Vec<_> = textures(&b).unwrap().into_iter().map(|t| t.name).collect();
        assert_eq!(names, ["x 1", "x 4", "x 2", "x 3"]);
        // a dot in a folder is no extension
        let b = ctpk_bytes(&[one("a.b/x"), one("c/x"), one("q/a.tga")]);
        let names: Vec<_> = textures(&b).unwrap().into_iter().map(|t| t.name).collect();
        assert_eq!(names, ["a.b/x", "c/x", "a"]);
    }

    /// Every entry may point at the same name: a long one is refused before it is copied, and
    /// many are told apart without comparing each with each.
    #[test]
    fn many_or_long_names_do_not_hold_a_package_up() {
        let long = "n".repeat(LONGEST + 1);
        let err = textures(&ctpk_bytes(&[(&long, 8, 8, Format::Rgba8, 1)])).unwrap_err();
        assert!(err.to_string().contains("has no name"), "{err}");
        let paths: Vec<String> = (0..20_000).map(|i| format!("{}/{i}.tga", i / 2)).collect();
        let list: Vec<_> = paths
            .iter()
            .map(|p| (p.as_str(), 8, 8, Format::L4, 1))
            .collect();
        let started = std::time::Instant::now();
        assert_eq!(textures(&ctpk_bytes(&list)).unwrap().len(), 20_000);
        assert!(started.elapsed().as_secs() < 20);
    }

    /// Loose, packed, in an archive: listed, read, changed and brought back.
    #[test]
    fn a_project_lists_changes_and_restores_packages() {
        use citrustool_archive::{testing::narc_bytes, yaz0};
        let narc = narc_bytes(false, true, 4, &[("tex/a.ctpk", &package())]);
        let files = [
            ("0000/romfs/a.ctpk", package()),
            ("0000/romfs/b.bin", yaz0::compress(&package())),
            ("0000/romfs/c.szs", yaz0::compress(&narc)),
            ("0000/romfs/none.ctpk", ctpk_bytes(&[])),
            ("0000/romfs/packed.ctpk", yaz0::compress(&package())),
        ];
        let dir = project_with(&files);
        let p = TextureProject::open(dir.path()).unwrap();
        let listed: Vec<_> = p.files().into_iter().map(|f| (f.path, f.holder)).collect();
        assert_eq!(
            listed,
            [
                ("0000/romfs/a.ctpk".to_string(), Holder::Ctpk),
                ("0000/romfs/b.bin".to_string(), Holder::PackedCtpk),
                ("0000/romfs/c.szs::tex/a.ctpk".to_string(), Holder::Ctpk),
                ("0000/romfs/packed.ctpk".to_string(), Holder::PackedCtpk),
            ]
        );
        for (path, _) in listed {
            let images = p.images(&path).unwrap();
            assert_eq!(images.len(), 2, "{path}");
            assert_eq!(p.levels(&path, "cup").unwrap().len(), 2);
            let stored = p.stored(&path).unwrap();
            let place = stored.images[1].unwrap();
            assert_eq!((place.width, place.height), (8, 8));
            let top = dir.path().join(path.split("::").next().unwrap());
            let before = std::fs::read(&top).unwrap();
            let mut red = Rgba::new(32, 16);
            red.pixels.fill([255, 0, 0, 255]);
            p.replace(&path, &[(images[0].0.clone(), red.clone())])
                .unwrap();
            assert_eq!(p.images(&path).unwrap()[0].1.pixels, red.pixels, "{path}");
            assert_eq!(p.images(&path).unwrap()[1].1, images[1].1, "{path}");
            assert!(p.restore(&path).unwrap());
            assert_eq!(std::fs::read(&top).unwrap(), before, "{path}");
        }
    }
}
