//! CLI tests of `citrustool verify` on synthetic CIAs.

use std::fs;
use std::path::PathBuf;

use assert_cmd::Command;
use citrus_core::keys::{KeyFileFormat, write_key_file};
use citrus_core::test_support::cia::{CiaSpec, build_cia};
use citrus_core::test_support::ncch::{NcchSpec, build_ncch_spec, dummy_keys};
use predicates::prelude::*;

fn verify(
    spec: impl FnOnce(&citrus_core::keys::KeySet) -> CiaSpec,
) -> (tempfile::TempDir, assert_cmd::assert::Assert) {
    let dir = tempfile::tempdir().unwrap();
    let keys = dummy_keys();
    let cia: PathBuf = dir.path().join("sample.cia");
    fs::write(&cia, build_cia(&spec(&keys), &keys)).unwrap();
    let key_file = dir.path().join("keys.txt");
    fs::write(
        &key_file,
        write_key_file(&keys, KeyFileFormat::Azahar).as_bytes(),
    )
    .unwrap();
    let assert = Command::cargo_bin("citrustool")
        .unwrap()
        .env("CITRUSTOOL_CONFIG_DIR", dir.path())
        .args([
            "verify".as_ref(),
            cia.as_os_str(),
            "--keys".as_ref(),
            key_file.as_os_str(),
        ])
        .assert();
    (dir, assert)
}

#[test]
fn verify_ok_sample() {
    let (_dir, assert) = verify(|keys| CiaSpec::sample_with_romfs(keys, false));
    assert
        .success()
        .stdout(predicate::str::ends_with("result: ok\n"));
}

#[test]
fn verify_tampered_sample() {
    let (_dir, assert) = verify(|keys| {
        let mut spec = CiaSpec::sample_with_romfs(keys, false);
        let mut cxi = NcchSpec::sample_cxi_with_romfs(false);
        cxi.romfs[0x1010] ^= 1;
        spec.contents[0].data = build_ncch_spec(&cxi, keys);
        spec
    });
    assert.failure().code(1).stdout(
        predicate::str::contains("IVFC level 2")
            .and(predicate::str::contains("result: 1 problem(s)")),
    );
}

#[test]
fn invalid_signatures_do_not_fail() {
    let (_dir, assert) = verify(|keys| CiaSpec::sample_with_romfs(keys, false));
    assert.success().stdout(predicate::str::contains(
        "invalid (needs signature patches to install)",
    ));
}

#[test]
fn verify_never_prints_secrets() {
    let (_dir, assert) = verify(|keys| CiaSpec::sample_with_romfs(keys, false));
    let output = String::from_utf8(assert.get_output().stdout.clone())
        .unwrap()
        .to_lowercase();
    for secret in [
        "1122334455667788",
        "a1b2c3d4",
        "badf00d",
        "7e7e7e7e",
        "5a5a5a5a",
        "6b6b6b6b",
    ] {
        assert!(!output.contains(secret), "verify shows a secret value");
    }
}

#[test]
fn verify_without_keys_says_what_was_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let keys = dummy_keys();
    let cia = dir.path().join("sample.cia");
    fs::write(
        &cia,
        build_cia(&CiaSpec::sample_with_romfs(&keys, false), &keys),
    )
    .unwrap();
    Command::cargo_bin("citrustool")
        .unwrap()
        .env("CITRUSTOOL_CONFIG_DIR", dir.path())
        .args(["verify".as_ref(), cia.as_os_str()])
        .assert()
        .success()
        .stdout(predicate::str::ends_with(
            "result: ok (2 checks skipped: missing keys)\n",
        ));
}
