//! CLI tests of `citrustool extract` on synthetic CIAs.

use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use citrus_core::keys::{KeyFileFormat, KeyKind, KeyName, write_key_file};
use citrus_core::test_support::cia::{CiaSpec, build_cia};
use citrus_core::test_support::ncch::{dummy_keys, dummy_keys_without};
use predicates::prelude::*;

struct Setup {
    dir: tempfile::TempDir,
    cia: PathBuf,
    keys: PathBuf,
}

fn setup(spec: impl FnOnce(&citrus_core::keys::KeySet) -> CiaSpec) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let keys = dummy_keys();
    let cia = dir.path().join("sample.cia");
    fs::write(&cia, build_cia(&spec(&keys), &keys)).unwrap();
    let key_file = dir.path().join("keys.txt");
    fs::write(
        &key_file,
        write_key_file(&keys, KeyFileFormat::Azahar).as_bytes(),
    )
    .unwrap();
    Setup {
        dir,
        cia,
        keys: key_file,
    }
}

fn sample() -> Setup {
    setup(|keys| CiaSpec::sample_with_romfs(keys, false))
}

fn extract(setup: &Setup, out: &Path) -> Command {
    let mut cmd = Command::cargo_bin("citrustool").unwrap();
    cmd.env("CITRUSTOOL_CONFIG_DIR", setup.dir.path());
    cmd.args([
        "extract".as_ref(),
        setup.cia.as_os_str(),
        "-o".as_ref(),
        out.as_os_str(),
        "--keys".as_ref(),
        setup.keys.as_os_str(),
    ]);
    cmd
}

fn leftovers(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".citrustool-"))
        .collect()
}

#[test]
fn extract_writes_the_project() {
    let setup = sample();
    let out = setup.dir.path().join("out");
    extract(&setup, &out)
        .assert()
        .success()
        .stdout(predicate::str::starts_with("extracted 2 contents"));
    assert!(out.join("citrus.toml").is_file());
}

#[test]
fn existing_output_needs_force() {
    let setup = sample();
    let out = setup.dir.path().join("out");
    extract(&setup, &out).assert().success();
    extract(&setup, &out)
        .assert()
        .failure()
        .stderr(predicate::str::starts_with("error: ").and(predicate::str::contains("--force")));
    extract(&setup, &out).arg("--force").assert().success();
    assert!(leftovers(setup.dir.path()).is_empty());
}

#[test]
fn output_containing_the_input_is_refused() {
    let setup = sample();
    let before = fs::read(&setup.cia).unwrap();
    extract(&setup, setup.dir.path())
        .arg("--force")
        .assert()
        .failure()
        .stderr(predicate::str::contains("contains one of the input files"));
    assert!(fs::read(&setup.cia).unwrap() == before, "the input changed");
}

#[test]
fn output_containing_the_key_file_is_refused() {
    let setup = sample();
    let project = setup.dir.path().join("project");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("citrus.toml"), b"").unwrap();
    let keys = project.join("keys.txt");
    fs::copy(&setup.keys, &keys).unwrap();
    let mut cmd = Command::cargo_bin("citrustool").unwrap();
    cmd.env("CITRUSTOOL_CONFIG_DIR", setup.dir.path())
        .args([
            "extract".as_ref(),
            setup.cia.as_os_str(),
            "-o".as_ref(),
            project.as_os_str(),
            "--keys".as_ref(),
            keys.as_os_str(),
            "--force".as_ref(),
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("contains one of the input files"));
    assert!(keys.is_file());
}

#[test]
fn missing_keys_are_named() {
    let setup = sample();
    let x25 = KeyName::Slot {
        slot: 0x25,
        kind: KeyKind::X,
    };
    fs::write(
        &setup.keys,
        write_key_file(&dummy_keys_without(&[x25]), KeyFileFormat::Azahar).as_bytes(),
    )
    .unwrap();
    let out = setup.dir.path().join("out");
    extract(&setup, &out)
        .assert()
        .failure()
        .stderr(predicate::str::contains("slot0x25KeyX"));
    assert!(!out.exists() && leftovers(setup.dir.path()).is_empty());
}

#[cfg(unix)]
#[test]
fn sigint_leaves_nothing_behind() {
    stopped_by(libc::SIGINT, 130);
}

#[cfg(unix)]
#[test]
fn sigterm_leaves_nothing_behind_and_exits_143() {
    stopped_by(libc::SIGTERM, 143);
}

/// Stops an extraction with `signal` and checks the exit code and that nothing is left behind.
#[cfg(unix)]
fn stopped_by(signal: libc::c_int, code: i32) {
    use std::os::unix::process::ExitStatusExt;
    use std::time::{Duration, Instant};
    // a large manual RomFS keeps the extraction busy long enough to interrupt it
    let setup = setup(|keys| {
        let mut spec = CiaSpec::sample_with_romfs(keys, false);
        let mut cfa = citrus_core::test_support::ncch::NcchSpec::sample_cfa();
        let big = vec![0x42u8; 32 << 20];
        cfa.romfs = citrus_core::test_support::romfs::build_ivfc(
            &citrus_core::test_support::romfs::build_romfs(&[("big.bin", &big)]),
        );
        spec.contents[1].data = citrus_core::test_support::ncch::build_ncch_spec(&cfa, keys);
        spec
    });
    let out = setup.dir.path().join("out");
    let mut child = std::process::Command::new(assert_cmd::cargo::cargo_bin("citrustool"))
        .env("CITRUSTOOL_CONFIG_DIR", setup.dir.path())
        .args([
            "extract".as_ref(),
            setup.cia.as_os_str(),
            "-o".as_ref(),
            out.as_os_str(),
            "--keys".as_ref(),
            setup.keys.as_os_str(),
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while leftovers(setup.dir.path()).is_empty() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "no temporary folder appeared"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    // SAFETY: sends a signal to the child we spawned.
    unsafe { libc::kill(child.id() as libc::pid_t, signal) };
    let status = child.wait().unwrap();
    assert_eq!((status.code(), status.signal()), (Some(code), None));
    assert!(!out.exists() && leftovers(setup.dir.path()).is_empty());
}
