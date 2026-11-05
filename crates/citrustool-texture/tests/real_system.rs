//! Opt-in: the icon and banner of the base projects in `CITRUSTOOL_CIA_DIR` read, and write back as
//! they were. Skipped without the projects.

use std::path::Path;

use citrustool_texture::pica::Rgba;
use citrustool_texture::project::TextureProject;
use citrustool_texture::{bcfnt, cbmd, cgfx, lz11, smdh};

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
