//! CLI tests of `citrustool new`: an ARM ELF becomes a CXI project that builds, verifies and
//! exports like any other.

use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use citrus_core::formats::elf::{build_arm_elf, parse_arm_elf};
use citrus_core::formats::exheader::ExHeader;
use citrus_core::test_support::ncch::build_exheader;
use predicates::prelude::*;

fn citrustool(config: &Path) -> Command {
    let mut cmd = Command::cargo_bin("citrustool").unwrap();
    cmd.env("CITRUSTOOL_CONFIG_DIR", config);
    cmd
}

/// An ELF with text 0x100000 (0x1800 bytes), rodata 0x102000 (0x800), data 0x103000 (0x10) and
/// 0x20 bytes of BSS.
fn sample_elf() -> Vec<u8> {
    let mut bytes = build_exheader("citrus", false, 1);
    for (at, value) in [
        (0x10, 0x100000u32),
        (0x14, 2),
        (0x18, 0x1800),
        (0x20, 0x102000),
        (0x24, 1),
        (0x28, 0x800),
        (0x30, 0x103000),
        (0x34, 1),
        (0x38, 0x10),
        (0x3C, 0x20),
    ] {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    let code: Vec<u8> = (0..0x4000u32).map(|i| (i % 251) as u8).collect();
    build_arm_elf(&code, &ExHeader::parse(&bytes).unwrap()).unwrap()
}

struct Setup {
    dir: tempfile::TempDir,
    elf: PathBuf,
    project: PathBuf,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let elf = dir.path().join("hello.elf");
    fs::write(&elf, sample_elf()).unwrap();
    let project = dir.path().join("p");
    Setup { dir, elf, project }
}

fn new(setup: &Setup, extra: &[&str]) -> Command {
    let mut cmd = citrustool(setup.dir.path());
    cmd.arg("new")
        .arg(&setup.elf)
        .arg("-o")
        .arg(&setup.project)
        .args(extra);
    cmd
}

fn smdh() -> Vec<u8> {
    let mut icon = vec![0x1C; 0x36C0];
    icon[..4].copy_from_slice(b"SMDH");
    icon
}

#[test]
fn new_then_build_gives_a_cxi_that_verifies() {
    let setup = setup();
    new(&setup, &[])
        .assert()
        .success()
        .stdout(predicate::str::contains("program ID 000400000FF3FF00"))
        .stdout(predicate::str::contains("citrustool build"));
    let cxi = setup.dir.path().join("x.cxi");
    citrustool(setup.dir.path())
        .arg("build")
        .arg(&setup.project)
        .arg("-o")
        .arg(&cxi)
        .assert()
        .success()
        .stdout(predicate::str::contains("identical"))
        .stderr(predicate::str::contains("the project is not encrypted"));
    citrustool(setup.dir.path())
        .arg("verify")
        .arg(&cxi)
        .assert()
        .success();
    citrustool(setup.dir.path())
        .arg("info")
        .arg(&cxi)
        .assert()
        .success()
        .stdout(predicate::str::contains("000400000FF3FF00"))
        .stdout(predicate::str::contains("CTR-P-CTAP"));
    let exheader = fs::read(setup.project.join("0000/exheader.bin")).unwrap();
    assert_eq!(&exheader[..8], b"hello\0\0\0");
}

#[test]
fn new_options_reach_the_title() {
    let setup = setup();
    let icon = setup.dir.path().join("icon.smdh");
    fs::write(&icon, smdh()).unwrap();
    new(
        &setup,
        &[
            "--title-id",
            "0x0004000000ABC100",
            "--name",
            "demo",
            "--product-code",
            "CTR-P-DEMO",
            "--icon",
            icon.to_str().unwrap(),
            "--stack-size",
            "0x8000",
        ],
    )
    .assert()
    .success();
    let cxi = setup.dir.path().join("x.cxi");
    citrustool(setup.dir.path())
        .arg("build")
        .arg(&setup.project)
        .arg("-o")
        .arg(&cxi)
        .assert()
        .success();
    citrustool(setup.dir.path())
        .arg("info")
        .arg(&cxi)
        .assert()
        .success()
        .stdout(predicate::str::contains("0004000000ABC100"))
        .stdout(predicate::str::contains("CTR-P-DEMO"));
    assert_eq!(
        fs::read(setup.project.join("0000/exefs/icon.bin")).unwrap(),
        smdh()
    );
    let exheader =
        ExHeader::parse(&fs::read(setup.project.join("0000/exheader.bin")).unwrap()).unwrap();
    assert_eq!(
        (exheader.name.as_str(), exheader.stack_size),
        ("demo", 0x8000)
    );
}

#[test]
fn new_project_exports_the_same_code() {
    let setup = setup();
    new(&setup, &[]).assert().success();
    let out = setup.dir.path().join("y.elf");
    citrustool(setup.dir.path())
        .arg("export-elf")
        .arg(&setup.project)
        .arg("-o")
        .arg(&out)
        .assert()
        .success();
    assert_eq!(
        parse_arm_elf(&fs::read(&out).unwrap()).unwrap(),
        parse_arm_elf(&sample_elf()).unwrap()
    );
}

#[test]
fn new_refuses_bad_input_and_writes_nothing() {
    let setup = setup();
    let small_icon = setup.dir.path().join("small.smdh");
    fs::write(&small_icon, vec![0u8; 0x100]).unwrap();
    let not_elf = setup.dir.path().join("x.bin");
    fs::write(&not_elf, b"hello").unwrap();
    let elf = setup.elf.to_str().unwrap().to_string();
    for (args, message) in [
        (vec![not_elf.to_str().unwrap().to_string()], "not an ELF"),
        (
            vec![
                elf.clone(),
                "--title-id".into(),
                "0x0004000E00ABC100".into(),
            ],
            "00040000",
        ),
        (
            vec![
                elf.clone(),
                "--icon".into(),
                small_icon.to_str().unwrap().into(),
            ],
            "SMDH",
        ),
        (
            vec![elf.clone(), "--romfs".into(), elf.clone()],
            "not a folder",
        ),
        (
            vec![elf.clone(), "--name".into(), "toolongname".into()],
            "--name",
        ),
        (
            vec![elf.clone(), "--stack-size".into(), "0x123".into()],
            "--stack-size",
        ),
    ] {
        citrustool(setup.dir.path())
            .arg("new")
            .args(&args)
            .arg("-o")
            .arg(&setup.project)
            .assert()
            .failure()
            .stderr(predicate::str::contains(message));
        assert!(!setup.project.exists(), "{args:?}");
    }
    fs::create_dir(&setup.project).unwrap();
    fs::write(setup.project.join("keep.txt"), b"mine").unwrap();
    new(&setup, &[]).assert().failure();
    assert_eq!(fs::read(setup.project.join("keep.txt")).unwrap(), b"mine");
}

#[test]
fn new_with_romfs_builds_and_edits() {
    let setup = setup();
    let romfs = setup.dir.path().join("romfs");
    fs::create_dir(&romfs).unwrap();
    fs::write(romfs.join("a.txt"), b"hello").unwrap();
    new(&setup, &["--romfs", romfs.to_str().unwrap()])
        .assert()
        .success();
    fs::write(setup.project.join("0000/romfs/added.txt"), b"new").unwrap();
    let cxi = setup.dir.path().join("y.cxi");
    citrustool(setup.dir.path())
        .arg("build")
        .arg(&setup.project)
        .arg("-o")
        .arg(&cxi)
        .assert()
        .success()
        .stdout(predicate::str::contains("unencrypted"));
    citrustool(setup.dir.path())
        .arg("verify")
        .arg(&cxi)
        .assert()
        .success();
    let again = setup.dir.path().join("again");
    citrustool(setup.dir.path())
        .arg("extract")
        .arg(&cxi)
        .arg("-o")
        .arg(&again)
        .assert()
        .success();
    assert_eq!(
        fs::read(again.join("0000/romfs/added.txt")).unwrap(),
        b"new"
    );
    assert_eq!(fs::read(again.join("0000/romfs/a.txt")).unwrap(), b"hello");
}

#[test]
fn homebrew_project_installs_as_cia() {
    let setup = setup();
    let icon = setup.dir.path().join("icon.smdh");
    fs::write(&icon, smdh()).unwrap();
    new(&setup, &["--icon", icon.to_str().unwrap()])
        .assert()
        .success();
    let cia = setup.dir.path().join("x.cia");
    citrustool(setup.dir.path())
        .arg("build")
        .arg(&setup.project)
        .arg("-o")
        .arg(&cia)
        .args(["--as", "cia"])
        .assert()
        .success();
    citrustool(setup.dir.path())
        .arg("verify")
        .arg(&cia)
        .assert()
        .success();
    citrustool(setup.dir.path())
        .arg("info")
        .arg(&cia)
        .assert()
        .success()
        .stdout(predicate::str::contains("000400000FF3FF00"));
}

#[test]
fn new_never_replaces_its_own_input() {
    let setup = setup();
    new(&setup, &[]).assert().success();
    let inside = setup.project.join("app.elf");
    fs::copy(&setup.elf, &inside).unwrap();
    citrustool(setup.dir.path())
        .arg("new")
        .arg(&inside)
        .arg("-o")
        .arg(&setup.project)
        .arg("--force")
        .assert()
        .failure();
    assert!(inside.exists());
    let romfs = setup.project.join("0000/romfs");
    citrustool(setup.dir.path())
        .arg("new")
        .arg(&setup.elf)
        .arg("-o")
        .arg(&setup.project)
        .args(["--force", "--romfs"])
        .arg(&romfs)
        .assert()
        .failure();
    assert!(setup.project.join("app.elf").exists());
}

#[test]
fn title_id_takes_0x_in_either_case_once() {
    let setup = setup();
    new(&setup, &["--title-id", "0X0004000000ABC100"])
        .assert()
        .success();
    let other = setup.dir.path().join("q");
    citrustool(setup.dir.path())
        .arg("new")
        .arg(&setup.elf)
        .arg("-o")
        .arg(&other)
        .args(["--title-id", "0x0x0004000000ABC100"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--title-id"));
    assert!(!other.exists());
}
