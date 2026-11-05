//! Opt-in: the icon and banner of the base projects in `CITRUSTOOL_CIA_DIR` read, and write back as
//! they were. Skipped without the projects.

use std::path::Path;

use citrustool_texture::project::TextureProject;
use citrustool_texture::{cbmd, cgfx, lz11, smdh};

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
