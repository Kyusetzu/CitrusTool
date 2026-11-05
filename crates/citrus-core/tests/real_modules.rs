//! Opt-in: every code module of the ACNL project in `CITRUSTOOL_CIA_DIR` makes an ELF. Skipped without it.

use std::path::{Path, PathBuf};

use citrus_core::formats::cro;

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

#[test]
fn every_module_makes_an_elf() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        eprintln!("no CITRUSTOOL_CIA_DIR; skipped");
        return;
    };
    let romfs =
        Path::new(&dir).join("Animal Crossing - New Leaf - Welcome Amiibo v5.0.0/0000/romfs");
    if !romfs.is_dir() {
        eprintln!("no ACNL project; skipped");
        return;
    }
    let mut files = Vec::new();
    walk(&romfs, &mut files);
    let mut modules = 0;
    for path in files {
        let lower = path.to_string_lossy().to_ascii_lowercase();
        if !lower.ends_with(".cro") {
            continue;
        }
        modules += 1;
        let bytes = std::fs::read(&path).unwrap();
        let c = cro::read(&bytes).unwrap();
        assert!(!c.segments.is_empty());
        assert!(!c.relocations.is_empty());
        assert_eq!(&cro::elf_of(&bytes).unwrap()[..4], b"\x7fELF");
    }
    assert_eq!(modules, 38);
}
