//! CLI tests of a standalone NCCH (CXI) on synthetic titles: info, extract, build, verify and
//! layeredfs.

use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use citrus_core::keys::{KeyFileFormat, write_key_file};
use citrus_core::test_support::ncch::{NcchSpec, build_ncch_spec, dummy_keys};
use predicates::prelude::*;

struct Setup {
    dir: tempfile::TempDir,
    cxi: PathBuf,
    keys: PathBuf,
}

fn citrustool(config: &Path) -> Command {
    let mut cmd = Command::cargo_bin("citrustool").unwrap();
    cmd.env("CITRUSTOOL_CONFIG_DIR", config);
    cmd
}

/// The encrypted sample CXI and a key file for it.
fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let keys = dummy_keys();
    let cxi = dir.path().join("sample.cxi");
    fs::write(
        &cxi,
        build_ncch_spec(&NcchSpec::sample_cxi_with_romfs(true), &keys),
    )
    .unwrap();
    let key_file = dir.path().join("keys.txt");
    fs::write(
        &key_file,
        write_key_file(&keys, KeyFileFormat::Azahar).as_bytes(),
    )
    .unwrap();
    Setup {
        dir,
        cxi,
        keys: key_file,
    }
}

fn run(setup: &Setup, args: &[&Path]) -> Command {
    let mut cmd = citrustool(setup.dir.path());
    cmd.args(args).arg("--keys").arg(&setup.keys);
    cmd
}

fn extract(setup: &Setup) -> PathBuf {
    let project = setup.dir.path().join("project");
    run(
        setup,
        &["extract".as_ref(), &setup.cxi, "-o".as_ref(), &project],
    )
    .assert()
    .success();
    project
}

#[test]
fn info_shows_an_ncch() {
    let setup = setup();
    run(&setup, &["info".as_ref(), &setup.cxi])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("NCCH")
                .and(predicate::str::contains("0004000000ABC000"))
                .and(predicate::str::contains("ExeFS")),
        );
}

#[test]
fn extract_build_verify_roundtrip() {
    let setup = setup();
    let project = extract(&setup);
    let out = setup.dir.path().join("rebuilt.cxi");
    run(&setup, &["build".as_ref(), &project, "-o".as_ref(), &out])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("identical to the source")
                .and(predicate::str::contains("result: ok")),
        );
    assert!(fs::read(&out).unwrap() == fs::read(&setup.cxi).unwrap());
    run(&setup, &["verify".as_ref(), &out])
        .assert()
        .success()
        .stdout(predicate::str::contains("result: ok"));
}

#[test]
fn modified_ncch_builds_unencrypted_without_keys() {
    let setup = setup();
    let project = extract(&setup);
    fs::write(project.join("0000/romfs/a.txt"), b"hellO").unwrap();
    let empty = tempfile::tempdir().unwrap();
    let out = setup.dir.path().join("modified.cxi");
    citrustool(empty.path())
        .args([
            "build".as_ref(),
            project.as_os_str(),
            "-o".as_ref(),
            out.as_os_str(),
        ])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("modified, unencrypted")
                .and(predicate::str::contains("result: ok\n")),
        );
}

#[test]
fn layeredfs_of_an_ncch_project() {
    let setup = setup();
    let project = extract(&setup);
    fs::write(project.join("0000/romfs/a.txt"), b"hellO").unwrap();
    let out = setup.dir.path().join("lfs");
    citrustool(setup.dir.path())
        .args([
            "layeredfs".as_ref(),
            project.as_os_str(),
            "-o".as_ref(),
            out.as_os_str(),
        ])
        .assert()
        .success();
    assert_eq!(
        fs::read(out.join("luma/titles/0004000000ABC000/romfs/a.txt")).unwrap(),
        b"hellO"
    );
}

#[test]
fn encrypted_ncch_without_keys_names_them_and_writes_nothing() {
    let setup = setup();
    let empty = tempfile::tempdir().unwrap();
    let out = setup.dir.path().join("project");
    citrustool(empty.path())
        .args([
            "extract".as_ref(),
            setup.cxi.as_os_str(),
            "-o".as_ref(),
            out.as_os_str(),
        ])
        .assert()
        .failure()
        .stderr(
            predicate::str::contains("no key file at")
                .and(predicate::str::contains("missing keys"))
                .and(predicate::str::contains("slot0x2CKeyX")),
        );
    assert!(!out.exists());
}
