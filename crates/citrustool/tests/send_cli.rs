//! CLI tests of `citrustool send` against stand-ins for a 3DS.

use std::fs;
use std::time::Duration;

use assert_cmd::Command;
use citrus_core::test_support::cia::{CiaSpec, build_cia};
use citrus_core::test_support::ncch::dummy_keys;
use citrustool::deliver::testing::{FakeFbi, FakeFtpd};
use predicates::prelude::*;

fn setup() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let keys = dummy_keys();
    let cia = dir.path().join("game.cia");
    fs::write(
        &cia,
        build_cia(&CiaSpec::sample_with_romfs(&keys, false), &keys),
    )
    .unwrap();
    (dir, cia)
}

fn citrustool(dir: &std::path::Path) -> Command {
    let mut cmd = Command::cargo_bin("citrustool").unwrap();
    cmd.env("CITRUSTOOL_CONFIG_DIR", dir.join("config"));
    cmd
}

#[test]
fn send_over_ftp_puts_the_cia_into_the_folder() {
    let (dir, cia) = setup();
    let console = FakeFtpd::start();
    citrustool(dir.path())
        .args([
            "send".as_ref(),
            cia.as_os_str(),
            "--ftp".as_ref(),
            console.addr.as_ref(),
        ])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("sent game.cia")
                .and(predicate::str::contains("Install it with FBI")),
        );
    assert_eq!(
        fs::read(console.root.path().join("cias/game.cia")).unwrap(),
        fs::read(&cia).unwrap()
    );
}

#[test]
fn send_with_fbi_delivers_the_bytes() {
    let (dir, cia) = setup();
    let (fbi, received) = FakeFbi::start();
    citrustool(dir.path())
        .args([
            "send".as_ref(),
            cia.as_os_str(),
            "--fbi".as_ref(),
            fbi.addr.as_ref(),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("installed game.cia with FBI"));
    let (_, bytes) = received.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(bytes, fs::read(&cia).unwrap());
}

#[test]
fn send_refuses_what_is_not_a_cia() {
    let (dir, _) = setup();
    let notes = dir.path().join("notes.txt");
    fs::write(&notes, b"hello").unwrap();
    citrustool(dir.path())
        .args([
            "send".as_ref(),
            notes.as_os_str(),
            "--fbi".as_ref(),
            "127.0.0.1:1".as_ref(),
        ])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("is not a CIA"));
}
