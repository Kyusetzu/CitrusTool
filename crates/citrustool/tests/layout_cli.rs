//! `citrustool texture layout` on a synthetic project.

use assert_cmd::Command;
use citrustool_texture::folder::read_png;
use citrustool_texture::pica::Format;
use citrustool_texture::testing::{
    TestCurve, TestKind, TestMaterial, TestPane, anim_bytes, clim_bytes, darc_bytes, layout_bytes,
};
use predicates::prelude::PredicateBooleanExt;
use predicates::str::contains;

const ARCHIVE: &str = "0000/romfs/Layout/menu.arc";
const LAYOUT: &str = "0000/romfs/Layout/menu.arc::blyt/menu.bclyt";

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("citrus.toml"),
        "[[content]]\nfolder = \"0000\"\n",
    )
    .unwrap();
    let mut root = TestPane::new("root", TestKind::Null, [20.0, 20.0]);
    root.children.push(TestPane::picture("pic", [20.0, 20.0]));
    let layout = layout_bytes([20.0, 10.0], &[], &[], &[TestMaterial::plain("mat")], &root);
    let fade: TestCurve = (0, 16, 2, vec![(0.0, 255.0, 0.0), (10.0, 0.0, 0.0)]);
    let anim = anim_bytes(
        10,
        true,
        &[],
        &[("pic", false, vec![(b"CLVC", vec![fade])])],
    );
    let path = dir.path().join(ARCHIVE);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        path,
        darc_bytes(&[
            ("anim/menu_fade.bclan", anim),
            ("blyt/menu.bclyt", layout),
            ("timg/a.bclim", clim_bytes(8, 8, Format::Rgba8)),
        ]),
    )
    .unwrap();
    dir
}

fn citrustool(args: &[&str]) -> Command {
    let mut c = Command::cargo_bin("citrustool").unwrap();
    c.args(["texture", "layout"]).args(args);
    c
}

#[test]
fn list_names_archives_and_layouts() {
    let p = project();
    citrustool(&["list"])
        .arg(p.path())
        .assert()
        .success()
        .stdout(contains("1 layout"))
        .stdout(contains(ARCHIVE))
        .stdout(contains("1 archive"));
    citrustool(&["list"])
        .arg(p.path())
        .arg(ARCHIVE)
        .assert()
        .success()
        .stdout(contains(LAYOUT));
}

#[test]
fn panes_and_anims_show_what_there_is() {
    let p = project();
    citrustool(&["panes"])
        .arg(p.path())
        .arg(LAYOUT)
        .assert()
        .success()
        .stdout(contains("canvas 20×10"))
        .stdout(contains("  pic (picture, 20×20 at 0,0)"))
        .stdout(contains("2 panes"));
    citrustool(&["anims"])
        .arg(p.path())
        .arg(LAYOUT)
        .assert()
        .success()
        .stdout(contains("fade (10 frames, loops)"));
}

#[test]
fn render_draws_a_picture_a_frame_and_all_frames() {
    let p = project();
    let out = tempfile::tempdir().unwrap();
    let png = out.path().join("a.png");
    citrustool(&["render"])
        .arg(p.path())
        .arg(LAYOUT)
        .arg("-o")
        .arg(&png)
        .assert()
        .success()
        .stdout(contains("20×10"));
    let image = read_png(&png).unwrap();
    assert_eq!((image.width, image.height), (20, 10));
    assert_eq!(image.get(5, 5)[3], 255);
    citrustool(&["render"])
        .arg(p.path())
        .arg(LAYOUT)
        .arg("-o")
        .arg(&png)
        .args(["--anim", "fade", "--frame", "10"])
        .assert()
        .success();
    assert_eq!(read_png(&png).unwrap().get(5, 5)[3], 0, "faded out");
    citrustool(&["render"])
        .arg(p.path())
        .arg(LAYOUT)
        .arg("-o")
        .arg(&png)
        .args(["--anim", "fade", "--all-frames"])
        .assert()
        .success()
        .stdout(contains("10 frames"));
    assert!(
        std::fs::read(&png)
            .unwrap()
            .windows(4)
            .any(|w| w == b"acTL")
    );
}

#[test]
fn render_refuses_what_does_not_make_sense() {
    let p = project();
    let out = tempfile::tempdir().unwrap();
    let png = out.path().join("a.png");
    citrustool(&["render"])
        .arg(p.path())
        .arg(LAYOUT)
        .arg("-o")
        .arg(p.path().join("inside.png"))
        .assert()
        .failure()
        .stderr(contains("inside the project"));
    assert!(!p.path().join("inside.png").exists());
    citrustool(&["render"])
        .arg(p.path())
        .arg(ARCHIVE)
        .arg("-o")
        .arg(&png)
        .assert()
        .failure()
        .stderr(contains("names no layout"));
    citrustool(&["render"])
        .arg(p.path())
        .arg(LAYOUT)
        .arg("-o")
        .arg(&png)
        .args(["--frame", "1"])
        .assert()
        .failure()
        .stderr(contains("--frame needs --anim"));
    citrustool(&["render"])
        .arg(p.path())
        .arg(LAYOUT)
        .arg("-o")
        .arg(&png)
        .args(["--anim", "nothing"])
        .assert()
        .failure()
        .stderr(contains("no animation nothing"));
}

#[test]
fn edit_shows_first_writes_with_apply_and_restore_brings_it_back() {
    let p = project();
    let file = p.path().join(ARCHIVE);
    let before = std::fs::read(&file).unwrap();
    citrustool(&["edit"])
        .arg(p.path())
        .arg(LAYOUT)
        .args(["--pane", "pic", "--x=-4", "--color", "11223344"])
        .assert()
        .success()
        .stdout(contains("would change"));
    assert_eq!(std::fs::read(&file).unwrap(), before);
    citrustool(&["edit"])
        .arg(p.path())
        .arg(LAYOUT)
        .args(["--pane", "pic", "--x=-4", "--color", "11223344", "--apply"])
        .assert()
        .success()
        .stdout(contains("changed"));
    assert_ne!(std::fs::read(&file).unwrap(), before);
    citrustool(&["panes"])
        .arg(p.path())
        .arg(LAYOUT)
        .assert()
        .success()
        .stdout(contains("at -4,0"));
    citrustool(&["edit"])
        .arg(p.path())
        .arg(LAYOUT)
        .args(["--pane", "pic", "--x=-4", "--color", "11223344", "--apply"])
        .assert()
        .success()
        .stdout(contains("nothing changes"));
    Command::cargo_bin("citrustool")
        .unwrap()
        .args(["texture", "restore"])
        .arg(p.path())
        .arg(ARCHIVE)
        .assert()
        .success();
    assert_eq!(std::fs::read(&file).unwrap(), before);
}

#[test]
fn edit_takes_material_colours_by_their_names() {
    let p = project();
    citrustool(&["edit"])
        .arg(p.path())
        .arg(LAYOUT)
        .args([
            "--material",
            "mat",
            "--slot",
            "white",
            "--color",
            "11223344",
            "--apply",
        ])
        .assert()
        .success();
    let out = tempfile::tempdir().unwrap();
    let png = out.path().join("a.png");
    citrustool(&["render"])
        .arg(p.path())
        .arg(LAYOUT)
        .arg("-o")
        .arg(&png)
        .assert()
        .success();
    assert_eq!(read_png(&png).unwrap().get(5, 5)[0], 0x11);
    citrustool(&["edit"])
        .arg(p.path())
        .arg(LAYOUT)
        .args(["--material", "mat", "--slot", "9", "--color", "11223344"])
        .assert()
        .failure();
    citrustool(&["edit"])
        .arg(p.path())
        .arg(LAYOUT)
        .args(["--pane", "pic", "--color", "nope"])
        .assert()
        .failure()
        .stderr(contains("no colour"));
}

#[test]
fn flags_that_do_not_go_together_are_refused() {
    let p = project();
    let before = std::fs::read(p.path().join(ARCHIVE)).unwrap();
    for args in [
        vec![
            "--material",
            "mat",
            "--slot",
            "white",
            "--color",
            "11223344",
            "--x=1",
            "--apply",
        ],
        vec![
            "--pane", "pic", "--slot", "white", "--color", "11223344", "--apply",
        ],
    ] {
        citrustool(&["edit"])
            .arg(p.path())
            .arg(LAYOUT)
            .args(&args)
            .assert()
            .failure();
    }
    assert_eq!(std::fs::read(p.path().join(ARCHIVE)).unwrap(), before);
    let out = tempfile::tempdir().unwrap();
    citrustool(&["render"])
        .arg(p.path())
        .arg(LAYOUT)
        .arg("-o")
        .arg(out.path().join("a.png"))
        .arg("--all-frames")
        .assert()
        .failure();
}

/// A layout in a Yaz0-packed NARC, as Super Mario 3D Land keeps them: listed, drawn, edited and
/// put back like one in a DARC.
#[test]
fn layouts_in_a_packed_narc_work_like_those_in_a_darc() {
    use citrustool_archive::{testing::narc_bytes, yaz0};
    let p = project();
    let mut root = TestPane::new("root", TestKind::Null, [20.0, 20.0]);
    root.children.push(TestPane::picture("pic", [20.0, 20.0]));
    let mat = [TestMaterial::with_image("mat", 0)];
    let layout = layout_bytes([20.0, 10.0], &["a.bclim"], &[], &mat, &root);
    let image = clim_bytes(8, 8, Format::Rgba8);
    let narc = narc_bytes(
        false,
        true,
        4,
        &[("blyt/wipe.bclyt", &layout), ("timg/a.bclim", &image)],
    );
    let file = "0000/romfs/LayoutData/wipe.szs";
    let full = p.path().join(file);
    std::fs::create_dir_all(full.parent().unwrap()).unwrap();
    std::fs::write(&full, yaz0::compress(&narc)).unwrap();
    let before = std::fs::read(&full).unwrap();
    let at = format!("{file}::blyt/wipe.bclyt");
    citrustool(&["list"])
        .arg(p.path())
        .assert()
        .success()
        .stdout(contains(file))
        .stdout(contains("2 archives"));
    let out = tempfile::tempdir().unwrap();
    let png = out.path().join("wipe.png");
    citrustool(&["render"])
        .arg(p.path())
        .arg(&at)
        .arg("-o")
        .arg(&png)
        .assert()
        .success()
        .stdout(contains("20×10"))
        .stdout(contains("drawn approximately").not());
    let edit = |more: &[&str]| {
        citrustool(&["edit"])
            .arg(p.path())
            .arg(&at)
            .args(["--pane", "pic", "--x", "3"])
            .args(more)
            .assert()
            .success()
    };
    edit(&[]).stdout(contains("Nothing written"));
    assert_eq!(std::fs::read(&full).unwrap(), before);
    edit(&["--apply"]);
    assert_ne!(std::fs::read(&full).unwrap(), before);
    citrustool(&["panes"])
        .arg(p.path())
        .arg(&at)
        .assert()
        .success()
        .stdout(contains("at 3,0"));
    Command::cargo_bin("citrustool")
        .unwrap()
        .args(["texture", "restore"])
        .arg(p.path())
        .arg(file)
        .assert()
        .success();
    assert_eq!(std::fs::read(&full).unwrap(), before);
}
