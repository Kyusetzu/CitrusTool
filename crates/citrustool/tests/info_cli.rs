//! CLI tests of `citrustool info` on synthetic CIAs.

use std::fs;
use std::path::Path;

use assert_cmd::Command;
use citrus_core::keys::{KeyFileFormat, write_key_file};
use citrus_core::test_support::cia::{CiaSpec, build_cia};
use citrus_core::test_support::ncch::dummy_keys;
use predicates::prelude::*;

fn write_sample_cia(dir: &Path) -> std::path::PathBuf {
    let keys = dummy_keys();
    let path = dir.join("sample.cia");
    fs::write(&path, build_cia(&CiaSpec::sample(&keys), &keys)).unwrap();
    path
}

fn citrustool(config_dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("citrustool").unwrap();
    cmd.env("CITRUSTOOL_CONFIG_DIR", config_dir);
    cmd
}

#[test]
fn info_prints_the_report_with_a_key_file() {
    let dir = tempfile::tempdir().unwrap();
    let cia = write_sample_cia(dir.path());
    let keys = dir.path().join("keys.txt");
    fs::write(
        &keys,
        write_key_file(&dummy_keys(), KeyFileFormat::Azahar).as_bytes(),
    )
    .unwrap();
    citrustool(dir.path())
        .args([
            "info".as_ref(),
            cia.as_os_str(),
            "--keys".as_ref(),
            keys.as_os_str(),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("secure, method 0x01 (7.x)"))
        .stdout(predicate::str::contains("RomFS superblock"))
        .stderr("");
}

#[test]
fn info_without_a_key_file_shows_locked_contents() {
    let dir = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let cia = write_sample_cia(dir.path());
    citrustool(config.path())
        .args(["info".as_ref(), cia.as_os_str()])
        .assert()
        .success()
        .stderr(predicate::str::contains("no key file at"))
        .stdout(predicate::str::contains(
            "missing keys: slot0x3DKeyX, common0",
        ));
}

#[test]
fn info_with_a_missing_explicit_key_file_fails() {
    let dir = tempfile::tempdir().unwrap();
    let cia = write_sample_cia(dir.path());
    let missing = dir.path().join("missing.txt");
    citrustool(dir.path())
        .args([
            "info".as_ref(),
            cia.as_os_str(),
            "--keys".as_ref(),
            missing.as_os_str(),
        ])
        .assert()
        .failure()
        .stderr(predicate::str::starts_with("error: "));
}

#[test]
fn info_rejects_a_file_that_is_not_a_cia() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("zeros.bin");
    fs::write(&file, vec![0u8; 0x3000]).unwrap();
    citrustool(dir.path())
        .args(["info".as_ref(), file.as_os_str()])
        .assert()
        .failure()
        .stderr("error: the file is not a CIA file\n");
}

#[test]
fn info_does_not_change_the_input() {
    let dir = tempfile::tempdir().unwrap();
    let cia = write_sample_cia(dir.path());
    let (before, modified) = (
        fs::read(&cia).unwrap(),
        fs::metadata(&cia).unwrap().modified().unwrap(),
    );
    citrustool(dir.path())
        .args(["info".as_ref(), cia.as_os_str()])
        .assert()
        .success();
    assert!(fs::read(&cia).unwrap() == before, "the input changed");
    assert_eq!(fs::metadata(&cia).unwrap().modified().unwrap(), modified);
}
