//! CLI tests of `citrustool layeredfs` on synthetic CIAs.

use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use citrus_core::keys::{KeyFileFormat, write_key_file};
use citrus_core::test_support::cia::{CiaSpec, build_cia};
use citrus_core::test_support::ncch::dummy_keys;
use predicates::prelude::*;

fn citrustool(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("citrustool").unwrap();
    cmd.env("CITRUSTOOL_CONFIG_DIR", dir);
    cmd
}

/// Extracts the sample CIA into `<dir>/project`.
fn setup() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let keys = dummy_keys();
    let cia = dir.path().join("sample.cia");
    fs::write(
        &cia,
        build_cia(&CiaSpec::sample_with_romfs(&keys, false), &keys),
    )
    .unwrap();
    let key_file = dir.path().join("keys.txt");
    fs::write(&key_file, write_key_file(&keys, KeyFileFormat::Azahar)).unwrap();
    let project = dir.path().join("project");
    citrustool(dir.path())
        .args([
            "extract".as_ref(),
            cia.as_os_str(),
            "-o".as_ref(),
            project.as_os_str(),
        ])
        .assert()
        .success();
    (dir, project)
}

fn layeredfs(dir: &Path, project: &Path, out: &Path) -> Command {
    let empty = dir.join("empty-config");
    fs::create_dir_all(&empty).unwrap();
    let mut cmd = citrustool(&empty);
    cmd.args([
        "layeredfs".as_ref(),
        project.as_os_str(),
        "-o".as_ref(),
        out.as_os_str(),
    ]);
    cmd
}

#[test]
fn layeredfs_exports_a_romfs_edit() {
    let (dir, project) = setup();
    fs::write(project.join("0000/romfs/a.txt"), b"edited").unwrap();
    let out = dir.path().join("sd");
    layeredfs(dir.path(), &project, &out)
        .assert()
        .success()
        .stdout(
            predicate::str::contains("luma/titles/0004000000ABC000")
                .and(predicate::str::contains("Enable game patching")),
        );
    assert_eq!(
        fs::read(out.join("luma/titles/0004000000ABC000/romfs/a.txt")).unwrap(),
        b"edited"
    );
}

#[test]
fn layeredfs_of_an_unchanged_project_fails() {
    let (dir, project) = setup();
    layeredfs(dir.path(), &project, &dir.path().join("sd"))
        .assert()
        .code(1)
        .stderr(predicate::str::contains("nothing in the project"));
}

#[test]
fn layeredfs_warns_about_removed_files() {
    let (dir, project) = setup();
    fs::write(project.join("0000/romfs/a.txt"), b"edited").unwrap();
    fs::remove_file(project.join("0000/romfs/Z.bin")).unwrap();
    layeredfs(dir.path(), &project, &dir.path().join("sd"))
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "not exported: 0000/romfs/Z.bin (removed)",
        ));
}

#[test]
fn layeredfs_target_needs_force() {
    let (dir, project) = setup();
    fs::write(project.join("0000/romfs/a.txt"), b"edited").unwrap();
    let out = dir.path().join("sd");
    layeredfs(dir.path(), &project, &out).assert().success();
    layeredfs(dir.path(), &project, &out)
        .assert()
        .failure()
        .stderr(predicate::str::contains("already exists"));
    layeredfs(dir.path(), &project, &out)
        .arg("--force")
        .assert()
        .success();
}

#[test]
fn force_does_not_replace_a_real_luma_folder() {
    let (dir, project) = setup();
    fs::write(project.join("0000/romfs/a.txt"), b"edited").unwrap();
    let sd = dir.path().join("sd");
    fs::create_dir_all(sd.join("luma/titles/0004000000055D00/romfs")).unwrap();
    fs::write(sd.join("luma/config.ini"), b"keep me").unwrap();
    layeredfs(dir.path(), &project, &sd)
        .arg("--force")
        .assert()
        .failure()
        .stderr(predicate::str::contains("earlier LayeredFS export"));
    assert_eq!(fs::read(sd.join("luma/config.ini")).unwrap(), b"keep me");
}

#[test]
fn layeredfs_into_the_project_is_refused() {
    let (dir, project) = setup();
    fs::write(project.join("0000/romfs/a.txt"), b"edited").unwrap();
    layeredfs(dir.path(), &project, &project.join("0000/romfs/sd"))
        .assert()
        .failure()
        .stderr(predicate::str::contains("inside the project"));
    assert!(!project.join("0000/romfs/sd").exists());
}

#[test]
fn invalid_single_patch_is_refused() {
    let (dir, project) = setup();
    fs::write(project.join("patches/x.ips"), b"garbage").unwrap();
    layeredfs(dir.path(), &project, &dir.path().join("sd"))
        .assert()
        .failure()
        .stderr(predicate::str::contains("patch x.ips"));
    assert!(!dir.path().join("sd").exists());
}
