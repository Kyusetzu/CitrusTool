//! CLI tests of a standalone NCCH (CXI) on synthetic titles: info, extract, build, verify and
//! layeredfs.

use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use citrus_core::keys::{KeyFileFormat, write_key_file};
use citrus_core::test_support::ncch::{NcchSpec, SAMPLE_SEED, build_ncch_spec, dummy_keys};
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

/// [`setup`] with a seeded CXI, and `seeddb.bin` beside the key file when `with_seeddb`.
fn seeded_setup(with_seeddb: bool) -> Setup {
    let setup = setup();
    let mut spec = NcchSpec::sample_cxi_with_romfs(true);
    spec.other_flags = 0x20;
    spec.seed = Some(SAMPLE_SEED);
    fs::write(&setup.cxi, build_ncch_spec(&spec, &dummy_keys())).unwrap();
    if with_seeddb {
        let mut db = 1u32.to_le_bytes().to_vec();
        db.resize(0x10, 0);
        db.extend_from_slice(&spec.program_id.to_le_bytes());
        db.extend_from_slice(&SAMPLE_SEED);
        db.extend_from_slice(&[0; 8]);
        fs::write(setup.keys.with_file_name("seeddb.bin"), db).unwrap();
    }
    setup
}

#[test]
fn seeded_cxi_extracts_with_seeddb_beside_the_keys() {
    let setup = seeded_setup(true);
    let project = extract(&setup);
    assert!(project.join("0000/exefs/code.bin").exists());
    run(&setup, &["info".as_ref(), &setup.cxi])
        .assert()
        .success()
        .stdout(predicate::str::contains("seeded"))
        .stdout(predicate::str::is_match(r"Seed +present").unwrap());

    let without = seeded_setup(false);
    let out = without.dir.path().join("project");
    run(
        &without,
        &["extract".as_ref(), &without.cxi, "-o".as_ref(), &out],
    )
    .assert()
    .failure()
    .stderr(predicate::str::contains("seed for 0004000000ABC000"));
    assert!(!out.exists());
    run(&without, &["info".as_ref(), &without.cxi])
        .assert()
        .success()
        .stdout(predicate::str::is_match(r"Seed +missing \(seeddb\.bin\)").unwrap());
}

#[test]
fn seed_bytes_never_appear() {
    let leaks = |output: &std::process::Output| {
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
        .to_lowercase();
        for needle in ["5e5e5e5e", "5e 5e", "94, 94", "0x5e, 0x5e"] {
            assert!(!text.contains(needle), "{needle} in:\n{text}");
        }
    };
    for with_seeddb in [true, false] {
        let setup = seeded_setup(with_seeddb);
        let out = setup.dir.path().join("project");
        for args in [
            vec!["info".as_ref(), setup.cxi.as_path()],
            vec!["verify".as_ref(), setup.cxi.as_path()],
            vec!["extract".as_ref(), setup.cxi.as_path(), "-o".as_ref(), &out],
        ] {
            leaks(&run(&setup, &args).output().unwrap());
        }
        leaks(
            &citrustool(setup.dir.path())
                .args(["keys", "status", "--keys"])
                .arg(&setup.keys)
                .output()
                .unwrap(),
        );
    }
}

#[test]
fn wrong_seed_still_shows_and_verifies_the_rest() {
    let setup = seeded_setup(true);
    let mut db = fs::read(setup.keys.with_file_name("seeddb.bin")).unwrap();
    db[0x18..0x28].copy_from_slice(&[0x11; 16]);
    fs::write(setup.keys.with_file_name("seeddb.bin"), db).unwrap();
    run(&setup, &["info".as_ref(), &setup.cxi])
        .assert()
        .success()
        .stdout(
            predicate::str::is_match(r"Seed +wrong \(the seed in seeddb\.bin does not belong")
                .unwrap(),
        );
    run(&setup, &["verify".as_ref(), &setup.cxi])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "seed for 0004000000ABC000 does not belong",
        ));
}
