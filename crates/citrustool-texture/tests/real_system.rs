//! Opt-in: the icon and banner of the base projects in `CITRUSTOOL_CIA_DIR` read, and write back as
//! they were. Skipped without the projects.

use std::path::Path;

use citrustool_texture::pica::Rgba;
use citrustool_texture::project::TextureProject;
use citrustool_texture::{bcfnt, cbmd, cgfx, lz11, ptcl, smdh};

const PROJECTS: [&str; 2] = [
    "Animal Crossing - New Leaf - Welcome Amiibo v5.0.0",
    "Tomodachi Life v2.3.0",
];

#[test]
fn icons_and_banners_read_and_write_back() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        eprintln!("no CITRUSTOOL_CIA_DIR; skipped");
        return;
    };
    for name in PROJECTS {
        let root = Path::new(&dir).join(name);
        if !root.is_dir() {
            continue;
        }
        let icon = std::fs::read(root.join("0000/exefs/icon.bin")).unwrap();
        let mut same = icon.clone();
        for (i, t) in smdh::titles(&icon).unwrap().iter().enumerate() {
            smdh::set_title(&mut same, i, t).unwrap();
        }
        assert_eq!(same, icon, "{name}");
        let images = smdh::read_icons(&icon).unwrap();
        smdh::set_icon(&mut same, "icon_small", &images[0].1).unwrap();
        smdh::set_icon(&mut same, "icon_large", &images[1].1).unwrap();
        assert_eq!(same, icon, "{name}: RGB565 is lossless");

        let bytes = std::fs::read(root.join("0000/exefs/banner.bin")).unwrap();
        let banner = cbmd::read(&bytes).unwrap();
        assert_eq!(banner.write().unwrap(), bytes, "{name}");
        assert!(banner.sound.starts_with(b"CWAV"), "{name}");
        for part in &banner.parts {
            let unpacked = lz11::decompress(&part.bytes).unwrap();
            assert!(unpacked.starts_with(b"CGFX"), "{name}");
            cgfx::textures(&unpacked).unwrap();
        }
        let project = TextureProject::open(&root).unwrap();
        let textures = project.images("0000/exefs/banner.bin").unwrap();
        eprintln!(
            "{name}: {} banner parts, {} textures",
            banner.parts.len(),
            textures.len()
        );
        assert_eq!(project.images("0000/exefs/icon.bin").unwrap().len(), 2);
    }
}

#[test]
fn fonts_read_write_back_and_take_a_new_character() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        eprintln!("no CITRUSTOOL_CIA_DIR; skipped");
        return;
    };
    let root = Path::new(&dir).join(PROJECTS[0]);
    if !root.is_dir() {
        eprintln!("no {}; skipped", PROJECTS[0]);
        return;
    }
    let project = TextureProject::open(&root).unwrap();
    let mut fonts = 0;
    for file in project.files() {
        if file.holder != citrustool_texture::project::Holder::Font {
            continue;
        }
        fonts += 1;
        let bytes = std::fs::read(root.join(&file.path)).unwrap();
        let s = bcfnt::sheets(&bytes).unwrap();
        let mut same = bytes.clone();
        for i in 0..s.count {
            let image = bcfnt::sheet_image(&bytes, i).unwrap();
            bcfnt::set_sheet(&mut same, i, &image).unwrap();
        }
        assert_eq!(same, bytes, "{}: sheets are lossless", file.path);
        let before = bcfnt::characters(&bytes).unwrap();
        let w = bcfnt::Widths {
            left: 0,
            glyph: 1,
            advance: 2,
        };
        let cell = Rgba::new(s.cell_width, s.cell_height);
        // a character no font of the game holds: from the private area
        let added = bcfnt::add_character(&bytes, 0xF8FF, &cell, w).unwrap();
        let now = bcfnt::characters(&added).unwrap();
        assert_eq!(now.len(), before.len() + 1, "{}", file.path);
        assert!(before.iter().all(|c| now.contains(c)), "{}", file.path);
        assert!(bcfnt::read(&added).is_ok(), "{}", file.path);
    }
    assert_eq!(fonts, 5);
}

#[test]
fn particle_files_read_and_their_images_cover_their_section() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        eprintln!("no CITRUSTOOL_CIA_DIR; skipped");
        return;
    };
    let root = Path::new(&dir).join(PROJECTS[0]);
    if !root.is_dir() {
        eprintln!("no {}; skipped", PROJECTS[0]);
        return;
    }
    let project = TextureProject::open(&root).unwrap();
    let mut files = 0;
    for file in project.files() {
        if file.holder != citrustool_texture::project::Holder::Ptcl {
            continue;
        }
        files += 1;
        let bytes = std::fs::read(root.join(&file.path)).unwrap();
        let list = ptcl::emitters(&bytes).unwrap();
        let with_image = list.iter().filter(|e| e.image.is_some()).count();
        let images = ptcl::images(&bytes).unwrap();
        let mut same = bytes.clone();
        for (_, i) in &images {
            let p = ptcl::picture(&bytes, i).unwrap();
            if !i.format.lossy() {
                ptcl::set_picture(&mut same, i, &p).unwrap();
            }
        }
        assert_eq!(same, bytes, "{}", file.path);
        let start = u32::from_le_bytes(bytes[0x14..0x18].try_into().unwrap()) as usize;
        let size = u32::from_le_bytes(bytes[0x18..0x1C].try_into().unwrap()) as usize;
        let covered: usize = images.iter().map(|(_, i)| i.size).sum();
        let in_range = images
            .iter()
            .all(|(_, i)| i.offset >= start && i.offset + i.size <= start + size);
        eprintln!(
            "{}: {} emitters, {with_image} with an image, {} images, {covered} of {size} bytes",
            file.path,
            list.len(),
            images.len()
        );
        assert!(in_range, "{}", file.path);
        assert!(with_image > list.len() * 9 / 10, "{}", file.path);
    }
    assert_eq!(files, 2);
}

/// Damaged copies of `bytes`, the same ones each run.
fn damaged(bytes: &[u8], rounds: usize, mut check: impl FnMut(&[u8])) {
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    for _ in 0..rounds {
        let mut hurt = bytes.to_vec();
        for _ in 0..1 + next() % 8 {
            let at = next() % hurt.len();
            hurt[at] = next() as u8;
        }
        if next() % 8 == 0 {
            hurt.truncate(next() % hurt.len());
        }
        check(&hurt);
    }
}

#[test]
fn damaged_icons_banners_fonts_and_particles_do_not_panic() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        eprintln!("no CITRUSTOOL_CIA_DIR; skipped");
        return;
    };
    for name in PROJECTS {
        let root = Path::new(&dir).join(name);
        if !root.is_dir() {
            continue;
        }
        let icon = std::fs::read(root.join("0000/exefs/icon.bin")).unwrap();
        damaged(&icon, 100, |d| {
            let _ = smdh::titles(d);
            let _ = smdh::read_icons(d);
        });
        let banner = std::fs::read(root.join("0000/exefs/banner.bin")).unwrap();
        damaged(&banner, 100, |d| {
            if let Ok(b) = cbmd::read(d) {
                let _ = b.write();
            }
        });
        let project = TextureProject::open(&root).unwrap();
        for file in project.files() {
            use citrustool_texture::project::Holder;
            let bytes = std::fs::read(root.join(&file.path)).unwrap();
            match file.holder {
                Holder::Font if bytes.len() < 64 * 1024 => damaged(&bytes, 100, |d| {
                    let _ = bcfnt::read(d);
                    let cell = Rgba::new(7, 7);
                    let w = bcfnt::Widths {
                        left: 0,
                        glyph: 1,
                        advance: 1,
                    };
                    let _ = bcfnt::add_character(d, 0xF8FF, &cell, w);
                }),
                Holder::Ptcl => damaged(&bytes[..bytes.len().min(1 << 20)], 100, |d| {
                    if let Ok(images) = ptcl::images(d) {
                        for (_, i) in images.iter().take(4) {
                            let _ = ptcl::picture(d, i);
                        }
                    }
                }),
                _ => {}
            }
        }
    }
}

#[test]
fn patterns_are_listed_and_go_back_unchanged() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        eprintln!("no CITRUSTOOL_CIA_DIR; skipped");
        return;
    };
    let root = Path::new(&dir).join(PROJECTS[0]);
    if !root.is_dir() {
        return;
    }
    let project = TextureProject::open(&root).unwrap();
    let patterns: Vec<String> = project
        .files()
        .into_iter()
        .filter(|f| f.holder == citrustool_texture::project::Holder::Pattern)
        .map(|f| f.path)
        .collect();
    assert_eq!(patterns.len(), 22, "{patterns:?}");
    let table = citrustool_texture::pattern::picker(
        &std::fs::read(root.join("0000/romfs/MyDesign/plt/picker.bin")).unwrap(),
    )
    .unwrap();
    for path in patterns {
        let bytes = std::fs::read(root.join(&path)).unwrap();
        let image = citrustool_texture::pattern::decode(&bytes, &table).unwrap();
        assert_eq!(
            citrustool_texture::pattern::encode(&bytes, &table, &image).unwrap(),
            bytes,
            "{path}"
        );
    }
}
