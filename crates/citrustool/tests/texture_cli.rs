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

#[test]
fn a_titles_names_show_and_change_with_apply() {
    let p = project();
    let icon = p.path().join("0000/exefs/icon.bin");
    std::fs::create_dir_all(icon.parent().unwrap()).unwrap();
    let before = citrustool_texture::testing::smdh_bytes();
    std::fs::write(&icon, &before).unwrap();
    let title = |args: &[&str]| {
        let mut c = citrustool();
        c.args(["text", "title"]).arg(p.path()).args(args);
        c
    };
    title(&["--language", "English", "--short", "Mine"])
        .assert()
        .success()
        .stdout(contains("would change"));
    assert_eq!(std::fs::read(&icon).unwrap(), before);
    title(&["--language", "English", "--short", "Mine", "--apply"])
        .assert()
        .success();
    title(&[])
        .assert()
        .success()
        .stdout(contains("English: Mine"));
    let long = "x".repeat(64);
    title(&["--language", "English", "--short", &long])
        .assert()
        .failure()
        .stderr(contains("63 fit"));
    title(&["--language", "Klingon", "--short", "a"])
        .assert()
        .failure()
        .stderr(contains("none of"));
    citrustool()
        .args(["texture", "restore"])
        .arg(p.path())
        .arg("0000/exefs/icon.bin")
        .assert()
        .success();
    assert_eq!(std::fs::read(&icon).unwrap(), before);
}

#[test]
fn a_fonts_characters_list_and_change_with_apply() {
    let p = project();
    let font = "0000/romfs/font/f.bcfnt";
    let file = p.path().join(font);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let before = citrustool_texture::testing::font_bytes(0x41);
    std::fs::write(&file, &before).unwrap();
    let run = |args: &[&str]| {
        let mut c = citrustool();
        c.args(["texture", "font", args[0]])
            .arg(p.path())
            .arg(font)
            .args(&args[1..]);
        c
    };
    run(&["list"])
        .assert()
        .success()
        .stdout(contains("U+0041 A"))
        .stdout(contains("4 characters"));
    run(&["width", "--char", "A", "--advance", "3"])
        .assert()
        .success()
        .stdout(contains("not written"));
    assert_eq!(std::fs::read(&file).unwrap(), before);
    run(&["width", "--char", "A", "--advance", "3", "--apply"])
        .assert()
        .success();
    run(&["list"])
        .assert()
        .success()
        .stdout(contains("advance 3"));
    run(&["width", "--char", "Z", "--advance", "3"])
        .assert()
        .failure()
        .stderr(contains("does not have"));
    let out = tempfile::tempdir().unwrap();
    let png = out.path().join("c.png");
    write_png(&png, &citrustool_texture::pica::Rgba::new(7, 7)).unwrap();
    let png = png.to_str().unwrap();
    run(&["add", "--char", "あ", "--png", png, "--advance", "9"])
        .assert()
        .success()
        .stdout(contains("not written"));
    run(&[
        "add",
        "--char",
        "あ",
        "--png",
        png,
        "--advance",
        "9",
        "--apply",
    ])
    .assert()
    .success();
    run(&["list"])
        .assert()
        .success()
        .stdout(contains("5 characters"));
    run(&["add", "--char", "あ", "--png", png, "--advance", "9"])
        .assert()
        .failure()
        .stderr(contains("has this character"));
    citrustool()
        .args(["texture", "restore"])
        .arg(p.path())
        .arg(font)
        .assert()
        .success();
    assert_eq!(std::fs::read(&file).unwrap(), before);
}

#[test]
fn a_shader_goes_out_as_text_and_back_with_apply() {
    let p = project();
    let path = "0000/romfs/shader/a.shbin";
    let file = p.path().join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let mut bytes = b"DVLB".to_vec();
    for v in [1u32, 0] {
        bytes.extend(v.to_le_bytes());
    }
    bytes.extend(b"DVLP");
    for v in [0u32, 0x18, 1, 0x1C, 0, 0x22 << 26] {
        bytes.extend(v.to_le_bytes());
    }
    std::fs::write(&file, &bytes).unwrap();
    let run = |args: &[&str]| {
        let mut c = citrustool();
        c.args(["model", "shader", args[0]])
            .arg(p.path())
            .args(&args[1..]);
        c
    };
    run(&["list"])
        .assert()
        .success()
        .stdout(contains(path))
        .stdout(contains("1 shader files"));
    run(&["list", path])
        .assert()
        .success()
        .stdout(contains("0: 1 instructions"));
    run(&["show", path])
        .assert()
        .success()
        .stdout(contains("0000: end"));
    let out = tempfile::tempdir().unwrap();
    let text = out.path().join("a.txt");
    std::fs::write(&text, "code:\n0000: nop\ndesc:\n").unwrap();
    let text = text.to_str().unwrap();
    run(&["import", path, text])
        .assert()
        .success()
        .stdout(contains("would change"));
    assert_eq!(std::fs::read(&file).unwrap(), bytes);
    run(&["import", path, text, "--apply"]).assert().success();
    run(&["show", path])
        .assert()
        .success()
        .stdout(contains("0000: nop"));
    let long = out.path().join("b.txt");
    std::fs::write(&long, "code:\n0000: nop\n0001: nop\ndesc:\n").unwrap();
    run(&["import", path, long.to_str().unwrap()])
        .assert()
        .failure()
        .stderr(contains("keeps its length"));
    citrustool()
        .args(["model", "restore"])
        .arg(p.path())
        .arg(path)
        .assert()
        .success();
    assert_eq!(std::fs::read(&file).unwrap(), bytes);
}

#[test]
fn emitters_list_and_a_word_changes_with_apply() {
    let p = project();
    let path = "0000/romfs/Particle/a.ptcl";
    let file = p.path().join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let bytes = citrustool_texture::testing::ptcl_bytes();
    std::fs::write(&file, &bytes).unwrap();
    let run = |args: &[&str]| {
        let mut c = citrustool();
        c.args(["model", "emitter", args[0]])
            .arg(p.path())
            .arg(path)
            .args(&args[1..]);
        c
    };
    run(&["list"])
        .assert()
        .success()
        .stdout(contains("smoke/a: 8×8 LA8"))
        .stdout(contains("3 emitters"));
    run(&["list", "--emitter", "0"])
        .assert()
        .success()
        .stdout(contains("is not known"));
    run(&["set", "--emitter", "0", "--word", "14", "--value", "1.5"])
        .assert()
        .success()
        .stdout(contains("would change"));
    assert_eq!(std::fs::read(&file).unwrap(), bytes);
    run(&[
        "set",
        "--emitter",
        "0",
        "--word",
        "14",
        "--value",
        "1.5",
        "--apply",
    ])
    .assert()
    .success();
    run(&["list", "--emitter", "0"])
        .assert()
        .success()
        .stdout(contains("14 0x3fc00000 1.5"));
    run(&["set", "--emitter", "0", "--word", "8", "--value", "0x1"])
        .assert()
        .failure()
        .stderr(contains("places the emitter's image"));
    run(&["set", "--emitter", "0", "--word", "14", "--value", "nope"])
        .assert()
        .failure();
    citrustool()
        .args(["texture", "restore"])
        .arg(p.path())
        .arg(path)
        .assert()
        .success();
    assert_eq!(std::fs::read(&file).unwrap(), bytes);
}

#[test]
fn restoring_says_when_another_tool_changed_the_file_too() {
    let p = project();
    citrustool()
        .args(["texture", "restore"])
        .arg(p.path())
        .arg(LAYOUT)
        .assert()
        .success();
    let path = LAYOUT;
    // what the other tools leave behind when they first change a file
    for (tool, originals) in [
        ("CitrusTool-Audio", citrustool_audio::project::ORIGINALS),
        ("CitrusTool-Model", citrustool_model::project::ORIGINALS),
    ] {
        let kept = p.path().join(originals).join(path);
        std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
        std::fs::write(&kept, b"x").unwrap();
        let mine = p
            .path()
            .join(citrustool_texture::project::ORIGINALS)
            .join(path);
        std::fs::create_dir_all(mine.parent().unwrap()).unwrap();
        std::fs::write(&mine, std::fs::read(p.path().join(path)).unwrap()).unwrap();
        citrustool()
            .args(["texture", "restore"])
            .arg(p.path())
            .arg(path)
            .assert()
            .success()
            .stdout(contains(tool));
        std::fs::remove_file(&kept).unwrap();
    }
}

/// `citrustool texture` takes a BFLIM of its own and one in a SARC as it takes a BCLIM.
#[test]
fn bflim_lists_exports_imports_and_restores() {
    use citrustool_texture::testing::flim_bytes;
    let p = project();
    let lone = "0000/romfs/ui/logo.bflim";
    let sarc = citrustool_archive::testing::sarc_bytes(
        false,
        0x10,
        &[("timg/i.bflim", &flim_bytes(5, 20, Format::Rgba4, 4))],
    );
    for (rel, bytes) in [
        (lone, flim_bytes(20, 12, Format::Etc1, 8)),
        ("0000/romfs/ui/menu.sarc", sarc),
    ] {
        let path = p.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    citrustool()
        .args(["texture", "list"])
        .arg(p.path())
        .assert()
        .success()
        .stdout(contains("Image           0000/romfs/ui/logo.bflim"))
        .stdout(contains(
            "Image           0000/romfs/ui/menu.sarc::timg/i.bflim",
        ))
        .stdout(contains("4 texture files"));
    citrustool()
        .args(["texture", "list"])
        .arg(p.path())
        .arg(lone)
        .assert()
        .success()
        .stdout(contains("20×12 · ETC1"));
    let out = tempfile::tempdir().unwrap();
    let folder = out.path().join("png");
    citrustool()
        .args(["texture", "export"])
        .arg(p.path())
        .arg("-o")
        .arg(&folder)
        .assert()
        .success()
        .stdout(contains("exported 4 textures of 4 files"));
    let png = folder.join("0000/romfs/ui/logo.bflim/logo.png");
    let mut image = read_png(&png).unwrap();
    let other = image
        .pixels
        .iter()
        .position(|px| *px != image.pixels[0])
        .unwrap();
    image.pixels.swap(0, other);
    write_png(&png, &image).unwrap();
    let before = std::fs::read(p.path().join(lone)).unwrap();
    citrustool()
        .args(["texture", "import", "--apply"])
        .arg(p.path())
        .arg(&folder)
        .assert()
        .success()
        .stdout(contains("wrote 1 file"));
    assert_ne!(std::fs::read(p.path().join(lone)).unwrap(), before);
    citrustool()
        .args(["texture", "restore"])
        .arg(p.path())
        .arg(lone)
        .assert()
        .success()
        .stdout(contains("restored"));
    assert_eq!(std::fs::read(p.path().join(lone)).unwrap(), before);
}

#[test]
fn an_archive_font_is_refused_before_anything_is_promised() {
    let p = project();
    let font = "0000/romfs/font/f.bcfna";
    let file = p.path().join(font);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let plain = citrustool_texture::testing::font_bytes(0x41);
    let archive = citrustool_texture::testing::archive_font_bytes(&plain);
    std::fs::write(&file, archive).unwrap();
    let out = tempfile::tempdir().unwrap();
    let png = out.path().join("c.png");
    write_png(&png, &citrustool_texture::pica::Rgba::new(7, 7)).unwrap();
    let png = png.to_str().unwrap();
    for args in [
        vec!["width", "--char", "A", "--advance", "3"],
        vec!["add", "--char", "B", "--png", png, "--advance", "9"],
    ] {
        citrustool()
            .args(["texture", "font", args[0]])
            .arg(p.path())
            .arg(font)
            .args(&args[1..])
            .assert()
            .failure()
            .stderr(predicates::str::contains("writing the archive font"));
    }
}
