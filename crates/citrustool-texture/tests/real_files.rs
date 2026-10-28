//! Opt-in: every texture of the ACNL project in `CITRUSTOOL_CIA_DIR` decodes, and lossless ones
//! encode back to their exact bytes. Skipped without the project.

use std::path::{Path, PathBuf};

use citrustool_texture::{cgfx, clim, darc, lz11, pica};

fn romfs() -> Option<PathBuf> {
    let dir = std::env::var_os("CITRUSTOOL_CIA_DIR")?;
    let romfs =
        Path::new(&dir).join("Animal Crossing - New Leaf - Welcome Amiibo v5.0.0/0000/romfs");
    romfs.is_dir().then_some(romfs)
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// Decodes a BCLIM; for lossless formats, the stored bytes encode back exactly.
fn check_clim(bytes: &[u8], where_: &str) -> usize {
    let c = clim::read(bytes).unwrap_or_else(|e| panic!("{where_}: {e}"));
    let full = pica::decode(c.format, bytes, c.stored_width, c.stored_height).unwrap();
    if !c.format.lossy() {
        let size = pica::data_size(c.format, c.stored_width, c.stored_height, 1);
        assert_eq!(
            pica::encode(c.format, &full).unwrap(),
            &bytes[..size],
            "{where_}"
        );
    }
    clim::decode(bytes).unwrap();
    1
}

#[test]
fn every_texture_decodes_and_lossless_ones_round_trip() {
    let Some(romfs) = romfs() else {
        eprintln!("no ACNL project in CITRUSTOOL_CIA_DIR; skipped");
        return;
    };
    let mut files = Vec::new();
    walk(&romfs, &mut files);
    let (mut textures, mut images, mut skipped) = (0, 0, 0);
    for path in files {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let bytes = std::fs::read(&path).unwrap();
        if name.ends_with(".bcres") {
            let list = match cgfx::textures(&bytes) {
                Ok(list) => list,
                Err(citrustool_texture::TextureError::Unsupported(_)) => {
                    skipped += 1;
                    continue;
                }
                Err(e) => panic!("{}: {e}", path.display()),
            };
            for t in list {
                let data = &bytes[t.offset..t.offset + t.size];
                let image = pica::decode(t.format, data, t.width, t.height).unwrap();
                if !t.format.lossy() && t.levels == 1 {
                    assert_eq!(
                        &pica::encode(t.format, &image).unwrap()[..],
                        &data[..image.width * image.height * t.format.bits() / 8]
                    );
                }
                textures += 1;
            }
        } else if name.ends_with(".arc") {
            for f in darc::files(&bytes).unwrap() {
                if f.path.ends_with(".bclim") {
                    images += check_clim(&bytes[f.offset..f.offset + f.size], &f.path);
                }
            }
        } else if name == "face_icon_LZ.bin" {
            let inner = lz11::decompress(&bytes).unwrap();
            assert_eq!(lz11::decompress(&lz11::compress(&inner)).unwrap(), inner);
            for f in darc::files(&inner).unwrap() {
                if f.path.ends_with(".bclim") {
                    images += check_clim(&inner[f.offset..f.offset + f.size], &f.path);
                }
            }
        }
    }
    eprintln!("{textures} CGFX textures, {images} BCLIM images, {skipped} files not supported");
    assert_eq!(skipped, 3, "the three revision-4 shadow files");
    assert!(textures > 23_000 && images > 5_000, "{textures} {images}");
}
