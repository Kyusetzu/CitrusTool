//! CLI tests of `citrustool archive` on synthetic GARCs.

use std::path::Path;

use assert_cmd::Command;
use citrustool_archive::lz11;
use citrustool_archive::testing::{SubSpec, garc_bytes};
use predicates::prelude::*;

fn one(bytes: Vec<u8>) -> Vec<SubSpec> {
    vec![(0, bytes, 0)]
}

fn garc() -> Vec<u8> {
    garc_bytes(
        0x0400,
        4,
        &[
            one(b"first".to_vec()),
            one(lz11::compress(&[7u8; 300])),
            vec![(0, b"zero".to_vec(), 0), (2, b"two".to_vec(), 0)],
        ],
    )
}

fn citrustool() -> Command {
    Command::cargo_bin("citrustool").unwrap()
}

fn loose() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.garc");
    std::fs::write(&file, garc()).unwrap();
    (dir, file)
}

fn run(args: &[&Path]) -> Command {
    let mut c = citrustool();
    c.arg("archive").args(args);
    c
}

#[test]
fn list_shows_entries_and_kinds() {
    let (_d, file) = loose();
    run(&[Path::new("list"), &file])
        .assert()
        .success()
        .stdout(predicate::str::contains("0000"))
        .stdout(predicate::str::contains("0001"))
        .stdout(predicate::str::contains("LZ11"))
        .stdout(predicate::str::contains("0002.1"))
        .stdout(predicate::str::contains("4 files"));
    // listing a loose file leaves nothing beside it
    assert_eq!(
        std::fs::read_dir(file.parent().unwrap()).unwrap().count(),
        1
    );
}

#[test]
fn extract_then_build_is_identical() {
    let (d, file) = loose();
    let out = d.path().join("out");
    run(&[Path::new("extract"), &file, Path::new("-o"), &out])
        .assert()
        .success();
    assert_eq!(std::fs::read(out.join("0001")).unwrap(), vec![7u8; 300]);
    let built = d.path().join("b.garc");
    run(&[Path::new("build"), &out, &file, Path::new("-o"), &built])
        .assert()
        .success();
    assert_eq!(std::fs::read(&built).unwrap(), garc());
}

#[test]
fn replace_one_entry() {
    let (d, file) = loose();
    let new = d.path().join("new.bin");
    std::fs::write(&new, b"NEW!!").unwrap();
    // a loose file is not overwritten unless asked
    run(&[Path::new("replace"), &file, Path::new("0000"), &new])
        .assert()
        .failure()
        .stderr(predicate::str::contains("-o"));
    assert_eq!(std::fs::read(&file).unwrap(), garc());
    let out = d.path().join("o.garc");
    run(&[
        Path::new("replace"),
        &file,
        Path::new("0000"),
        &new,
        Path::new("-o"),
        &out,
    ])
    .assert()
    .success();
    assert_eq!(std::fs::read(&file).unwrap(), garc());
    let back = d.path().join("back");
    run(&[Path::new("extract"), &out, Path::new("-o"), &back])
        .assert()
        .success();
    assert_eq!(std::fs::read(back.join("0000")).unwrap(), b"NEW!!");
    assert_eq!(std::fs::read(back.join("0001")).unwrap(), vec![7u8; 300]);
}

#[test]
fn project_replace_keeps_the_original() {
    let dir = tempfile::tempdir().unwrap();
    let path = "0000/romfs/a/0/0/1";
    std::fs::create_dir_all(dir.path().join("0000/romfs/a/0/0")).unwrap();
    std::fs::write(dir.path().join(path), garc()).unwrap();
    let new = dir.path().join("new.bin");
    std::fs::write(&new, b"NEW!!").unwrap();
    run(&[
        Path::new("replace"),
        Path::new(path),
        Path::new("0000"),
        &new,
        Path::new("--project"),
        dir.path(),
    ])
    .assert()
    .success();
    let kept = dir.path().join(".citrus/archive/original");
    assert!(kept.exists());
    assert_ne!(std::fs::read(dir.path().join(path)).unwrap(), garc());
}

#[test]
fn build_dry_run_writes_nothing() {
    let (d, file) = loose();
    let out = d.path().join("out");
    run(&[Path::new("extract"), &file, Path::new("-o"), &out])
        .assert()
        .success();
    std::fs::write(out.join("0000"), b"changed").unwrap();
    run(&[Path::new("build"), &out, &file, Path::new("--dry-run")])
        .assert()
        .success()
        .stdout(predicate::str::contains("Would change 1 file"))
        .stdout(predicate::str::contains("0000"));
    assert_eq!(std::fs::read(&file).unwrap(), garc());
}

#[test]
fn refuses_a_non_garc() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("x.bin");
    std::fs::write(&file, b"not an archive at all, just text").unwrap();
    run(&[Path::new("list"), &file])
        .assert()
        .failure()
        .stderr(predicate::str::contains("error"));
}

#[test]
fn packs_extract_and_build_back() {
    use citrustool_archive::testing::pack_bytes;
    let pack = pack_bytes(b"PC", 4, &[b"aaaa", b"bbbb", b"cccc"]);
    let bytes = garc_bytes(0x0400, 4, &[one(pack.clone())]);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("p.garc");
    std::fs::write(&file, &bytes).unwrap();
    let out = dir.path().join("out");
    run(&[
        Path::new("extract"),
        &file,
        Path::new("-o"),
        &out,
        Path::new("--packs"),
    ])
    .assert()
    .success();
    let member = out.join("0000.members/1");
    assert_eq!(std::fs::read(&member).unwrap(), b"bbbb");
    std::fs::write(&member, b"BBBB").unwrap();
    let built = dir.path().join("b.garc");
    run(&[Path::new("build"), &out, &file, Path::new("-o"), &built])
        .assert()
        .success();
    let back = dir.path().join("back");
    run(&[
        Path::new("extract"),
        &built,
        Path::new("-o"),
        &back,
        Path::new("--packs"),
    ])
    .assert()
    .success();
    assert_eq!(std::fs::read(back.join("0000.members/1")).unwrap(), b"BBBB");
    assert_eq!(std::fs::read(back.join("0000.members/0")).unwrap(), b"aaaa");
}
