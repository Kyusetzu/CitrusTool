//! `citrustool texture` on a synthetic project.

use assert_cmd::Command;
use citrustool_texture::folder::{read_png, write_png};
use citrustool_texture::pica::Format;
use citrustool_texture::testing::{cgfx_bytes, clim_bytes, darc_bytes};
use predicates::str::contains;

const MODEL: &str = "0000/romfs/Model/tree.bcres";
const LAYOUT: &str = "0000/romfs/Layout/menu.arc";

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("citrus.toml"),
        "[[content]]\nfolder = \"0000\"\n",
    )
    .unwrap();
    for (rel, bytes) in [
        (
            MODEL,
            cgfx_bytes(&[("bark", 16, 8, Format::Rgb565, 1)], &[]),
        ),
        (
            LAYOUT,
            darc_bytes(&[("timg/button.bclim", clim_bytes(8, 8, Format::Rgba4))]),
        ),
    ] {
        let path = dir.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    dir
}

fn citrustool() -> Command {
    Command::cargo_bin("citrustool").unwrap()
}

#[test]
fn list_names_files_and_textures() {
    let p = project();
    citrustool()
        .args(["texture", "list"])
        .arg(p.path())
        .assert()
        .success()
        .stdout(contains("Layout images   0000/romfs/Layout/menu.arc"))
        .stdout(contains("Model textures  0000/romfs/Model/tree.bcres"))
        .stdout(contains("2 texture files"));
    citrustool()
        .args(["texture", "list"])
        .arg(p.path())
        .arg(MODEL)
        .assert()
        .success()
        .stdout(contains("bark"))
        .stdout(contains("16×8 · RGB565"));
}

#[test]
fn export_edit_import_and_restore() {
    let p = project();
    let out = tempfile::tempdir().unwrap();
    let folder = out.path().join("png");
    citrustool()
        .args(["texture", "export"])
        .arg(p.path())
        .arg("-o")
        .arg(&folder)
        .assert()
        .success()
        .stdout(contains("exported 2 textures of 2 files"));
    // a second export into the same folder needs --force
    citrustool()
        .args(["texture", "export"])
        .arg(p.path())
        .arg("-o")
        .arg(&folder)
        .assert()
        .failure()
        .stderr(contains("--force"));
    let png = folder.join("0000/romfs/Layout/menu.arc/timg/button.png");
    let mut image = read_png(&png).unwrap();
    image
        .pixels
        .iter_mut()
        .for_each(|px| *px = [0, 0, 255, 255]);
    write_png(&png, &image).unwrap();
    let before = std::fs::read(p.path().join(LAYOUT)).unwrap();
    citrustool()
        .args(["texture", "import"])
        .arg(p.path())
        .arg(&folder)
        .assert()
        .success()
        .stdout(contains("1 texture change"))
        .stdout(contains("dry run"));
    assert_eq!(std::fs::read(p.path().join(LAYOUT)).unwrap(), before);
    citrustool()
        .args(["texture", "import", "--apply"])
        .arg(p.path())
        .arg(&folder)
        .assert()
        .success()
        .stdout(contains("wrote 1 file"));
    assert_ne!(std::fs::read(p.path().join(LAYOUT)).unwrap(), before);
    citrustool()
        .args(["texture", "list"])
        .arg(p.path())
        .assert()
        .stdout(contains("menu.arc, changed"));
    citrustool()
        .args(["texture", "restore"])
        .arg(p.path())
        .arg(LAYOUT)
        .assert()
        .success()
        .stdout(contains("restored"));
    assert_eq!(std::fs::read(p.path().join(LAYOUT)).unwrap(), before);
}
