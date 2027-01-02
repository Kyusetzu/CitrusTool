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
        .stderr(predicate::str::contains(
            "the project has no changes to export as a mod",
        ));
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

/// `citrustool layeredfs <project> --to <dest> [extra]`, with an empty config folder.
fn layeredfs_to(dir: &Path, project: &Path, dest: &str, extra: &[&std::ffi::OsStr]) -> Command {
    let empty = dir.join("empty-config");
    fs::create_dir_all(&empty).unwrap();
    let mut cmd = citrustool(&empty);
    cmd.args([
        "layeredfs".as_ref(),
        project.as_os_str(),
        "--to".as_ref(),
        dest.as_ref(),
    ]);
    cmd.args(extra);
    cmd
}

#[test]
fn layeredfs_to_azahar_writes_the_mods_folder() {
    let (dir, project) = setup();
    fs::write(project.join("0000/romfs/a.txt"), b"edited").unwrap();
    let azahar = dir.path().join("az");
    fs::create_dir_all(&azahar).unwrap();
    layeredfs_to(
        dir.path(),
        &project,
        "azahar",
        &["--azahar".as_ref(), azahar.as_os_str()],
    )
    .assert()
    .success()
    .stdout(predicate::str::contains("Start the game in AzaharPlus"));
    let title = azahar.join("load/mods/0004000000ABC000");
    assert_eq!(fs::read(title.join("romfs/a.txt")).unwrap(), b"edited");
    let record = fs::read_to_string(title.join("citrustool-mod.toml")).unwrap();
    assert!(record.contains("state = \"complete\""), "{record}");
}

#[test]
fn layeredfs_to_azahar_without_a_folder_says_how() {
    let (dir, project) = setup();
    fs::write(project.join("0000/romfs/a.txt"), b"edited").unwrap();
    layeredfs_to(dir.path(), &project, "azahar", &[])
        .env("XDG_DATA_HOME", dir.path().join("no-data"))
        .env("HOME", dir.path().join("no-home"))
        .assert()
        .code(1)
        .stderr(predicate::str::contains("AzaharPlus data folder not found"));
}

#[test]
fn layeredfs_to_sd_refuses_a_foreign_mod() {
    let (dir, project) = setup();
    fs::write(project.join("0000/romfs/a.txt"), b"edited").unwrap();
    let card = dir.path().join("card");
    let title = card.join("luma/titles/0004000000ABC000");
    fs::create_dir_all(title.join("romfs")).unwrap();
    fs::write(title.join("romfs/x.bin"), b"theirs").unwrap();
    let dest = format!("sd:{}", card.display());
    layeredfs_to(dir.path(), &project, &dest, &[])
        .assert()
        .code(1)
        .stderr(
            predicate::str::contains("did not write").and(predicate::str::contains("--replace")),
        );
    assert!(title.join("romfs/x.bin").exists());
    layeredfs_to(dir.path(), &project, &dest, &["--replace".as_ref()])
        .assert()
        .success()
        .stdout(predicate::str::contains("Restart the game on the 3DS"));
    assert!(!title.join("romfs/x.bin").exists());
    assert_eq!(fs::read(title.join("romfs/a.txt")).unwrap(), b"edited");
}

#[test]
fn layeredfs_to_ftp_uses_the_fake_console() {
    let (dir, project) = setup();
    fs::write(project.join("0000/romfs/a.txt"), b"edited").unwrap();
    let console = citrustool::deliver::testing::FakeFtpd::start();
    layeredfs_to(
        dir.path(),
        &project,
        &format!("ftp://{}", console.addr),
        &[],
    )
    .assert()
    .success()
    .stdout(predicate::str::contains("sent 1 file ("));
    let file = console
        .root
        .path()
        .join("luma/titles/0004000000ABC000/romfs/a.txt");
    assert_eq!(fs::read(file).unwrap(), b"edited");
}

#[test]
fn undoing_every_change_takes_the_mod_away() {
    let (dir, project) = setup();
    let file = project.join("0000/romfs/a.txt");
    let unpacked = fs::read(&file).unwrap();
    let card = dir.path().join("card");
    fs::create_dir_all(&card).unwrap();
    let console = citrustool::deliver::testing::FakeFtpd::start();
    let title = "luma/titles/0004000000ABC000";
    for (dest, root) in [
        (format!("sd:{}", card.display()), card.as_path()),
        (format!("ftp://{}", console.addr), console.root.path()),
    ] {
        let send = || layeredfs_to(dir.path(), &project, &dest, &[]).assert();
        send()
            .code(1)
            .stderr(predicate::str::contains("the project has no changes"));
        fs::write(&file, b"edited").unwrap();
        send().success();
        assert!(root.join(title).join("romfs/a.txt").exists(), "{dest}");
        fs::write(&file, &unpacked).unwrap();
        send().success().stdout(
            predicate::str::contains("removed the mod sent before (1 file) from")
                .and(predicate::str::contains("Restart the game")),
        );
        assert!(!root.join(title).exists(), "{dest}");
        send().code(1);
    }
    // a folder that was exported is named rather than touched
    let out = dir.path().join("out");
    fs::write(&file, b"edited").unwrap();
    layeredfs(dir.path(), &project, &out).assert().success();
    fs::write(&file, &unpacked).unwrap();
    layeredfs(dir.path(), &project, &out)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("an earlier export is still in"));
    assert!(out.join(title).join("romfs/a.txt").exists());
}

#[test]
fn a_broken_ftp_transfer_says_what_is_on_the_console() {
    let (dir, project) = setup();
    fs::write(project.join("0000/romfs/a.txt"), b"edited").unwrap();
    // the record goes up, then the connection drops
    let console = citrustool::deliver::testing::FakeFtpd::drop_after(1);
    layeredfs_to(
        dir.path(),
        &project,
        &format!("ftp://{}", console.addr),
        &[],
    )
    .assert()
    .code(1)
    .stderr(
        predicate::str::contains("0 of 1 files reached the 3DS").and(predicate::str::contains(
            "incomplete until the next send finishes it",
        )),
    );
}

#[test]
fn replace_says_it_also_replaces_foreign_mods() {
    let dir = tempfile::tempdir().unwrap();
    citrustool(dir.path())
        .args(["layeredfs", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("a mod CitrusTool did not write"));
}
