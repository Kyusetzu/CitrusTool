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

fn pack_garc() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    use citrustool_archive::testing::pack_bytes;
    let pack = pack_bytes(b"PC", 4, &[b"aaaa", b"bbbb", b"cccc"]);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("p.garc");
    std::fs::write(&file, garc_bytes(0x0400, 4, &[one(pack)])).unwrap();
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
    (dir, file, out)
}

#[test]
fn build_twice_keeps_member_edit() {
    let (d, file, out) = pack_garc();
    // a project copy: the second build changes the same archive again
    let root = d.path().join("proj");
    std::fs::create_dir(&root).unwrap();
    std::fs::copy(&file, root.join("p.garc")).unwrap();
    std::fs::write(out.join("0000.members/1"), b"BBBB").unwrap();
    let build = || {
        let mut c = citrustool();
        c.args(["archive", "build"])
            .arg(&out)
            .arg("p.garc")
            .arg("--project")
            .arg(&root);
        c
    };
    build()
        .assert()
        .success()
        .stdout(predicate::str::contains("0000::1"));
    build()
        .assert()
        .success()
        .stdout(predicate::str::contains("Changed 0 files"));
    let back = d.path().join("back");
    run(&[
        Path::new("extract"),
        Path::new("p.garc"),
        Path::new("-o"),
        &back,
        Path::new("--packs"),
        Path::new("--project"),
        &root,
    ])
    .assert()
    .success();
    assert_eq!(std::fs::read(back.join("0000.members/1")).unwrap(), b"BBBB");
}

#[test]
fn an_entry_and_its_member_both_changed_is_refused() {
    let (d, file, out) = pack_garc();
    std::fs::write(out.join("0000.members/1"), b"BBBB").unwrap();
    std::fs::write(out.join("0000"), b"whole new pack").unwrap();
    let built = d.path().join("b.garc");
    run(&[Path::new("build"), &out, &file, Path::new("-o"), &built])
        .assert()
        .success()
        .stdout(predicate::str::contains("refused: 0000"))
        .stdout(predicate::str::contains("Nothing was written"));
    assert!(!built.exists());
}

#[test]
fn strays_in_a_members_folder_are_refused() {
    let (d, file, out) = pack_garc();
    std::fs::write(out.join("0000.members/notes.txt"), b"x").unwrap();
    std::fs::write(out.join("0000.members/01"), b"x").unwrap();
    std::fs::write(out.join("0000.members/9"), b"x").unwrap();
    let built = d.path().join("b.garc");
    run(&[Path::new("build"), &out, &file, Path::new("-o"), &built])
        .assert()
        .success()
        .stdout(predicate::str::contains("refused: 0000.members/notes.txt"))
        .stdout(predicate::str::contains("refused: 0000.members/01"))
        .stdout(predicate::str::contains("refused: 0000.members/9"));
    assert!(!built.exists());
}

#[cfg(unix)]
#[test]
fn a_symlinked_loose_file_works() {
    let (d, file) = loose();
    let sub = d.path().join("links");
    std::fs::create_dir(&sub).unwrap();
    let link = sub.join("l.garc");
    std::os::unix::fs::symlink("../a.garc", &link).unwrap();
    run(&[Path::new("list"), &link])
        .assert()
        .success()
        .stdout(predicate::str::contains("4 files"));
    let new = d.path().join("new.bin");
    std::fs::write(&new, b"NEW!!").unwrap();
    let out = d.path().join("o.garc");
    run(&[
        Path::new("replace"),
        &link,
        Path::new("0000"),
        &new,
        Path::new("-o"),
        &out,
    ])
    .assert()
    .success();
    assert_ne!(std::fs::read(&out).unwrap(), garc());
    assert_eq!(std::fs::read(&file).unwrap(), garc());
}

#[test]
fn replace_refusals() {
    let (d, file) = loose();
    let new = d.path().join("new.bin");
    std::fs::write(&new, b"NEW!!").unwrap();
    let exists = d.path().join("exists.garc");
    std::fs::write(&exists, b"mine").unwrap();
    run(&[
        Path::new("replace"),
        &file,
        Path::new("0000"),
        &new,
        Path::new("-o"),
        &exists,
    ])
    .assert()
    .failure()
    .stderr(predicate::str::contains("exists already"));
    assert_eq!(std::fs::read(&exists).unwrap(), b"mine");
    let out = d.path().join("o.garc");
    run(&[
        Path::new("replace"),
        &file,
        Path::new("0000"),
        &new,
        Path::new("-o"),
        &out,
        Path::new("--in-place"),
    ])
    .assert()
    .failure()
    .stderr(predicate::str::contains("exclude each other"));
    assert!(!out.exists());
    // a project's file takes neither
    run(&[
        Path::new("replace"),
        Path::new("a.garc"),
        Path::new("0000"),
        &new,
        Path::new("--project"),
        d.path(),
        Path::new("-o"),
        &out,
    ])
    .assert()
    .failure()
    .stderr(predicate::str::contains("loose file"));
    assert!(!out.exists());
}

#[test]
fn replace_in_place_changes_the_file_and_leaves_nothing() {
    let (d, file) = loose();
    let new = d.path().join("new.bin");
    std::fs::write(&new, b"NEW!!").unwrap();
    run(&[
        Path::new("replace"),
        &file,
        Path::new("0000"),
        &new,
        Path::new("--in-place"),
    ])
    .assert()
    .success();
    assert_ne!(std::fs::read(&file).unwrap(), garc());
    let names: Vec<_> = std::fs::read_dir(d.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
}

#[test]
fn replace_with_the_same_bytes_still_writes_the_new_file() {
    let (d, file) = loose();
    let new = d.path().join("new.bin");
    std::fs::write(&new, b"first").unwrap();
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
    .success()
    .stdout(predicate::str::contains("already"));
    assert_eq!(std::fs::read(&out).unwrap(), garc());
}

#[test]
fn extract_wants_an_empty_folder() {
    let (d, file) = loose();
    let out = d.path().join("out");
    std::fs::create_dir(&out).unwrap();
    std::fs::write(out.join("x"), b"x").unwrap();
    run(&[Path::new("extract"), &file, Path::new("-o"), &out])
        .assert()
        .failure()
        .stderr(predicate::str::contains("not empty"));
}

#[test]
fn a_projects_archive_is_put_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = "0000/romfs/a/0/0/1";
    std::fs::create_dir_all(dir.path().join("0000/romfs/a/0/0")).unwrap();
    std::fs::write(dir.path().join(path), garc()).unwrap();
    let new = dir.path().join("new.bin");
    std::fs::write(&new, b"NEW!!").unwrap();
    let flag = Path::new("--project");
    let replace = |member: &str| {
        let args = [Path::new("replace"), Path::new(path), Path::new(member)];
        run(&args)
            .args([new.as_path(), flag, dir.path()])
            .assert()
            .success()
            .stdout(predicate::str::contains(
                "`citrustool archive restore` brings it back",
            ));
    };
    let restore =
        |address: &str| run(&[Path::new("restore"), Path::new(address), flag, dir.path()]).assert();
    let now = || std::fs::read(dir.path().join(path)).unwrap();
    replace("0000");
    restore(path)
        .success()
        .stdout(predicate::str::contains(format!(
            "restored {path} as unpacked"
        )));
    assert!(now() == garc());
    restore(path)
        .success()
        .stdout(predicate::str::contains("is as unpacked already"));
    // one of two members changed
    replace("0000");
    let one = now();
    replace("0001");
    restore(&format!("{path}::0001")).success();
    assert!(now() == one);
    restore(&format!("{path}::0000")).success();
    assert!(now() == garc());
    for bad in ["0000/romfs/none", "../new.bin"] {
        restore(bad)
            .failure()
            .stderr(predicate::str::contains("is no file of this project"));
    }
    // a file that is no archive
    std::fs::write(dir.path().join("0000/romfs/plain.txt"), b"text").unwrap();
    restore("0000/romfs/plain.txt")
        .failure()
        .stderr(predicate::str::contains("is no archive"));
}

#[test]
fn project_paths_stay_inside_the_project() {
    let (d, file) = loose();
    for bad in [file.as_path(), Path::new("../a.garc")] {
        run(&[Path::new("list"), bad, Path::new("--project"), d.path()])
            .assert()
            .failure()
            .stderr(predicate::str::contains("no path inside the project"));
    }
}

#[test]
fn errors_name_the_users_file() {
    let (d, _) = loose();
    let bad = d.path().join("bad.bin");
    std::fs::write(&bad, b"not an archive at all, just text").unwrap();
    run(&[Path::new("list"), &bad])
        .assert()
        .failure()
        .stderr(predicate::str::contains("archive.garc").not());
}

#[test]
fn the_report_counts_pack_members_apart() {
    let (d, file, out) = pack_garc();
    std::fs::write(out.join("0000.members/1"), b"BBBB").unwrap();
    let built = d.path().join("b.garc");
    run(&[Path::new("build"), &out, &file, Path::new("--dry-run")])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Would change 0 files, 1 pack member, 2 unchanged",
        ));
    run(&[Path::new("build"), &out, &file, Path::new("-o"), &built])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Changed 0 files, 1 pack member, 2 unchanged",
        ))
        .stdout(predicate::str::contains("Refreshed 1 entry file"));
}

#[cfg(unix)]
#[test]
fn a_project_garc_behind_a_linked_folder_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("g"), garc()).unwrap();
    std::fs::create_dir_all(dir.path().join("0000/romfs")).unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("0000/romfs/a")).unwrap();
    let new = dir.path().join("new.bin");
    std::fs::write(&new, b"NEW!!").unwrap();
    let path = Path::new("0000/romfs/a/g");
    run(&[
        Path::new("replace"),
        path,
        Path::new("0000"),
        &new,
        Path::new("--project"),
        dir.path(),
    ])
    .assert()
    .failure()
    .stderr(predicate::str::contains("outside the project"));
    let folder = dir.path().join("entries");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("0000"), b"NEW!!").unwrap();
    run(&[
        Path::new("build"),
        &folder,
        path,
        Path::new("--project"),
        dir.path(),
    ])
    .assert()
    .failure()
    .stderr(predicate::str::contains("outside the project"));
    assert_eq!(std::fs::read(outside.path().join("g")).unwrap(), garc());
    assert!(!outside.path().join(".citrus").exists());
}

#[test]
fn list_marks_lz11_once() {
    use citrustool_archive::testing::pack_bytes;
    let packed = lz11::compress(&pack_bytes(b"PC", 4, &[b"aaaa", b"bbbb"]));
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("p.garc");
    std::fs::write(&file, garc_bytes(0x0400, 4, &[one(packed)])).unwrap();
    run(&[Path::new("list"), &file])
        .assert()
        .success()
        .stdout(predicate::str::contains("LZ11"))
        .stdout(predicate::str::contains("LZ11, LZ11").not());
}

#[cfg(unix)]
#[test]
fn a_loose_file_in_a_folder_not_writable_is_staged_nowhere_else() {
    use std::os::unix::fs::PermissionsExt;
    let (d, file) = loose();
    let ro = d.path().join("ro");
    std::fs::create_dir(&ro).unwrap();
    let inside = ro.join("a.garc");
    std::fs::rename(&file, &inside).unwrap();
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
    // run as root, the folder stays writable: nothing to check then
    if std::fs::write(ro.join("probe"), b"").is_ok() {
        let _ = std::fs::remove_file(ro.join("probe"));
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }
    let new = d.path().join("new.bin");
    std::fs::write(&new, b"NEW!!").unwrap();
    let refused = run(&[
        Path::new("replace"),
        &inside,
        Path::new("0000"),
        &new,
        Path::new("--in-place"),
    ])
    .assert()
    .failure()
    .stderr(predicate::str::contains("not writable"));
    drop(refused);
    // beside a writable -o it works
    let out = d.path().join("o.garc");
    run(&[
        Path::new("replace"),
        &inside,
        Path::new("0000"),
        &new,
        Path::new("-o"),
        &out,
    ])
    .assert()
    .success();
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(std::fs::read(&inside).unwrap(), garc());
    assert!(std::fs::read(&out).unwrap() != garc());
}

#[cfg(unix)]
#[test]
fn list_and_extract_read_a_loose_file_in_a_read_only_folder() {
    use std::os::unix::fs::PermissionsExt;
    let (d, file) = loose();
    let ro = d.path().join("ro");
    std::fs::create_dir(&ro).unwrap();
    let inside = ro.join("a.garc");
    std::fs::rename(&file, &inside).unwrap();
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
    let out = d.path().join("out");
    let listed = run(&[Path::new("list"), &inside]).assert();
    let extracted = run(&[Path::new("extract"), &inside, Path::new("-o"), &out]).assert();
    let left = std::fs::read_dir(&ro).unwrap().count();
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755)).unwrap();
    listed
        .success()
        .stdout(predicate::str::contains("0002.1"))
        .stdout(predicate::str::contains("4 files"));
    extracted.success();
    assert_eq!(std::fs::read(out.join("0000")).unwrap(), b"first");
    assert_eq!(std::fs::read(out.join("0001")).unwrap(), vec![7u8; 300]);
    assert_eq!(left, 1, "nothing made beside the file");
}

#[test]
fn list_marks_empty_slots() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("e.garc");
    let pack = citrustool_archive::testing::pack_bytes(b"AD", 4, &[b"abcd", b""]);
    let garc = garc_bytes(
        0x0400,
        4,
        &[one(b"first".to_vec()), one(Vec::new()), one(pack)],
    );
    std::fs::write(&file, &garc).unwrap();
    run(&[Path::new("list"), &file])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "0001                0 bytes  Empty\n",
        ))
        .stdout(predicate::str::contains("AD, 2 members, 1 empty"))
        .stdout(predicate::str::contains(
            "  ::1                0 bytes  Empty\n",
        ))
        .stdout(predicate::str::ends_with("2 files, 1 empty\n"));
    // extract writes the slots as zero-byte files, and they build back byte-identical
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
    assert_eq!(std::fs::read(out.join("0001")).unwrap(), b"");
    assert_eq!(std::fs::read(out.join("0002.members/1")).unwrap(), b"");
    let built = dir.path().join("b.garc");
    run(&[Path::new("build"), &out, &file, Path::new("-o"), &built])
        .assert()
        .success();
    assert_eq!(std::fs::read(&built).unwrap(), garc);
    // replace fills a slot, which then is no longer Empty
    let new = dir.path().join("new.bin");
    std::fs::write(&new, b"CSTM----").unwrap();
    let filled = dir.path().join("f.garc");
    run(&[
        Path::new("replace"),
        &file,
        Path::new("0001"),
        &new,
        Path::new("-o"),
        &filled,
    ])
    .assert()
    .success();
    run(&[Path::new("list"), &filled])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "0001                8 bytes  BCSTM\n",
        ));
}

/// A GARC three levels deep: entry 0 an LZ11-packed SARC holding a pack (`p.bin`) and a file in
/// a folder, entry 1 plain, entry 2 an empty slot.
fn nested_garc() -> Vec<u8> {
    use citrustool_archive::testing::{pack_bytes, sarc_bytes};
    let pack = pack_bytes(b"PC", 4, &[b"aaaa", b"bbbb"]);
    let sarc = sarc_bytes(false, 4, &[("p.bin", &pack), ("x/y.bin", b"yyyy")]);
    garc_bytes(
        0x0400,
        4,
        &[
            one(lz11::compress(&sarc)),
            one(b"plain".to_vec()),
            one(Vec::new()),
        ],
    )
}

fn member_of(root: &Path, address: &str) -> Vec<u8> {
    citrustool_archive::members::read(root, address).unwrap()
}

#[test]
fn archive_list_loose_pack() {
    use citrustool_archive::testing::pack_bytes;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("x.bin");
    let mut msbt = b"MsgStdBn".to_vec();
    msbt.extend([0u8; 24]);
    std::fs::write(&file, pack_bytes(b"PK", 4, &[&msbt, b""])).unwrap();
    let empty = format!("{:<10} {:>10} bytes  Empty\n", "1", 0);
    run(&[Path::new("list"), &file])
        .assert()
        .success()
        .stdout(predicate::str::starts_with("Container: pack\n"))
        .stdout(predicate::str::contains(format!(
            "{:<10} {:>10} bytes  MSBT\n",
            "0", 32
        )))
        .stdout(predicate::str::contains(empty))
        .stdout(predicate::str::ends_with("1 file, 1 empty\n"));
}

#[test]
fn archive_extract_nested_and_build_identical() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("n.garc");
    std::fs::write(&file, nested_garc()).unwrap();
    let out = dir.path().join("out");
    run(&[
        Path::new("extract"),
        &file,
        Path::new("-o"),
        &out,
        Path::new("--nested"),
    ])
    .assert()
    .success();
    let read = |p: &str| std::fs::read(out.join(p)).unwrap();
    assert_eq!(&read("0000")[..4], b"SARC", "unpacked");
    assert_eq!(read("0000.members/x/y.bin"), b"yyyy");
    assert_eq!(read("0000.members/p.bin.members/1"), b"bbbb");
    assert_eq!(read("0001"), b"plain");
    assert_eq!(read("0002"), b"", "an empty slot as a zero-byte file");
    let built = dir.path().join("b.garc");
    run(&[Path::new("build"), &out, &file, Path::new("-o"), &built])
        .assert()
        .success()
        .stdout(predicate::str::contains("Changed 0 files"));
    assert_eq!(std::fs::read(&built).unwrap(), nested_garc());
    // a change three levels down goes back through every level
    std::fs::write(out.join("0000.members/p.bin.members/1"), b"BBBB").unwrap();
    let changed = dir.path().join("c.garc");
    run(&[Path::new("build"), &out, &file, Path::new("-o"), &changed])
        .assert()
        .success()
        .stdout(predicate::str::contains("0000::p.bin::1"));
    let root = dir.path();
    assert_eq!(member_of(root, "c.garc::0000::p.bin::1"), b"BBBB");
    assert_eq!(member_of(root, "c.garc::0000::p.bin::0"), b"aaaa");
    assert_eq!(member_of(root, "c.garc::0000::x/y.bin"), b"yyyy");
    assert_eq!(member_of(root, "c.garc::0001"), b"plain");
    // the folder follows the archive: built again, nothing changes
    let again = dir.path().join("d.garc");
    run(&[Path::new("build"), &out, &changed, Path::new("-o"), &again])
        .assert()
        .success()
        .stdout(predicate::str::contains("Changed 0 files"));
    assert_eq!(
        std::fs::read(&again).unwrap(),
        std::fs::read(&changed).unwrap()
    );
}

#[test]
fn archive_replace_deep_member() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("n.garc");
    std::fs::write(&file, nested_garc()).unwrap();
    let new = dir.path().join("new.bin");
    std::fs::write(&new, b"NEW!").unwrap();
    let out = dir.path().join("r.garc");
    run(&[
        Path::new("replace"),
        &file,
        Path::new("0000::p.bin::1"),
        &new,
        Path::new("-o"),
        &out,
    ])
    .assert()
    .success();
    let root = dir.path();
    assert_eq!(member_of(root, "r.garc::0000::p.bin::1"), b"NEW!");
    assert_eq!(member_of(root, "r.garc::0000::p.bin::0"), b"aaaa");
    assert_eq!(member_of(root, "r.garc::0000::x/y.bin"), b"yyyy");
    // the container itself may be named as a member address, for list as for replace
    run(&[
        Path::new("list"),
        Path::new(&format!("{}::0000::p.bin", out.display())),
    ])
    .assert()
    .success()
    .stdout(predicate::str::starts_with("Container: pack\n"))
    .stdout(predicate::str::ends_with("2 files\n"));
    let other = dir.path().join("s.garc");
    run(&[
        Path::new("replace"),
        Path::new(&format!("{}::0000", out.display())),
        Path::new("x/y.bin"),
        &new,
        Path::new("-o"),
        &other,
    ])
    .assert()
    .success();
    assert_eq!(member_of(root, "s.garc::0000::x/y.bin"), b"NEW!");
    assert_eq!(member_of(root, "s.garc::0000::p.bin::1"), b"NEW!");
    assert_eq!(std::fs::read(&file).unwrap(), nested_garc(), "untouched");
}

#[test]
fn no_container_message() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("x.bin");
    std::fs::write(&file, b"not an archive at all, just text").unwrap();
    let message = "no container found (GARC, pack, SARC, NARC, DARC, OBT, BG4, RZPK, LCPK, GF model pack, 2D bundle, FARC, LZ chain or CPK)";
    run(&[Path::new("list"), &file])
        .assert()
        .failure()
        .stderr(predicate::str::contains(message));
    let garc = dir.path().join("n.garc");
    std::fs::write(&garc, nested_garc()).unwrap();
    run(&[
        Path::new("list"),
        Path::new(&format!("{}::0001", garc.display())),
    ])
    .assert()
    .failure()
    .stderr(predicate::str::contains(message));
    let out = dir.path().join("out");
    run(&[Path::new("extract"), &file, Path::new("-o"), &out])
        .assert()
        .failure()
        .stderr(predicate::str::contains(message));
    // a loose file worked on beside itself is named as the user named it
    let named = format!("{}: {message}", file.display());
    let new = dir.path().join("new.bin");
    std::fs::write(&new, b"x").unwrap();
    let to = dir.path().join("o.bin");
    run(&[
        Path::new("replace"),
        &file,
        Path::new("0"),
        &new,
        Path::new("-o"),
        &to,
    ])
    .assert()
    .failure()
    .stderr(predicate::str::contains(named.clone()));
    let folder = dir.path().join("f");
    std::fs::create_dir(&folder).unwrap();
    run(&[Path::new("build"), &folder, &file, Path::new("-o"), &to])
        .assert()
        .failure()
        .stderr(predicate::str::contains(named.clone()));
    run(&[Path::new("list"), &file])
        .assert()
        .failure()
        .stderr(predicate::str::contains(named));
    assert!(!to.exists());
}

#[test]
fn members_no_address_names_are_said_to_be_left_out() {
    use citrustool_archive::testing::sarc_bytes;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("s.sarc");
    std::fs::write(
        &file,
        sarc_bytes(false, 4, &[("a::b", b"aaaa"), ("c", b"cccc")]),
    )
    .unwrap();
    let line = "1 member not addressable (a name holding ::), left out\n";
    run(&[Path::new("list"), &file])
        .assert()
        .success()
        .stdout(predicate::str::contains("1 file\n"))
        .stdout(predicate::str::contains(line));
    let out = dir.path().join("out");
    run(&[Path::new("extract"), &file, Path::new("-o"), &out])
        .assert()
        .success()
        .stdout(predicate::str::contains(line));
}

/// Bytes BLZ cannot shrink.
fn noise(n: usize) -> Vec<u8> {
    let mut x = 0x2545_f491u32;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

#[test]
fn archive_cli_takes_obt_and_bg4() {
    use citrustool_archive::testing::{bg4_bytes, blz_bytes, obt_bytes, obt_lz11};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let text = b"some text, some more text ".repeat(20);
    let mut msbt = b"MsgStdBn".to_vec();
    msbt.extend(&text);
    let obt = obt_bytes(&[(0, b"abcd"), (1, &obt_lz11(&msbt))]);
    let bg4 = bg4_bytes(
        &[
            ("d/a.bin", false, b"plain"),
            ("b.msbt", true, &blz_bytes(&msbt)),
        ],
        1,
        &[],
    );
    for (name, bytes, container, members) in [
        ("a.obt", &obt, "OBT", ["0", "1"]),
        ("b.dat", &bg4, "BG4", ["d/a.bin", "b.msbt"]),
    ] {
        let file = root.join(name);
        std::fs::write(&file, bytes).unwrap();
        run(&[Path::new("list"), &file])
            .assert()
            .success()
            .stdout(predicate::str::starts_with(format!(
                "Container: {container}\n"
            )))
            .stdout(predicate::str::contains("MSBT"))
            .stdout(predicate::str::ends_with("2 files\n"));
        let out = root.join(format!("{name}.out"));
        run(&[Path::new("extract"), &file, Path::new("-o"), &out])
            .assert()
            .success();
        assert_eq!(std::fs::read(out.join(members[1])).unwrap(), msbt);
        // an unchanged folder builds the same bytes
        let same = root.join(format!("same-{name}"));
        run(&[Path::new("build"), &out, &file, Path::new("-o"), &same])
            .assert()
            .success()
            .stdout(predicate::str::contains("Changed 0 files"));
        assert_eq!(std::fs::read(&same).unwrap(), *bytes);
        // a replace packs the new bytes as the member was packed
        let new = root.join("new.bin");
        let mut grown = msbt.clone();
        grown.extend(&text);
        std::fs::write(&new, &grown).unwrap();
        let replaced = root.join(format!("r-{name}"));
        run(&[
            Path::new("replace"),
            &file,
            Path::new(members[1]),
            &new,
            Path::new("-o"),
            &replaced,
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("stored unpacked").not());
        let at = |m: &str| member_of(root, &format!("r-{name}::{m}"));
        assert_eq!(at(members[1]), grown);
        assert_eq!(
            at(members[0]),
            member_of(root, &format!("{name}::{}", members[0]))
        );
    }
    // into a BLZ-packed BG4 member, what BLZ cannot shrink goes in plain and is said; a BLZ
    // stream given as the new bytes is taken as plain bytes, as any new member is
    let file = root.join("b.dat");
    for (new_bytes, unpacked) in [(noise(400), true), (blz_bytes(&text), false)] {
        let new = root.join("new.bin");
        std::fs::write(&new, &new_bytes).unwrap();
        let out = root.join("u.dat");
        let _ = std::fs::remove_file(&out);
        let said = predicate::str::contains(
            "note: BLZ cannot shrink the new data, so b.msbt is stored unpacked",
        );
        let assert = run(&[
            Path::new("replace"),
            &file,
            Path::new("b.msbt"),
            &new,
            Path::new("-o"),
            &out,
        ])
        .assert()
        .success();
        if unpacked {
            assert.stdout(said);
        } else {
            assert.stdout(said.not());
        }
        assert_eq!(member_of(root, "u.dat::b.msbt"), new_bytes);
    }
}

#[test]
fn bg4_hash_note_shown() {
    use citrustool_archive::testing::bg4_bytes;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("h.dat");
    let mut bg4 = bg4_bytes(
        &[("a.bin", false, b"aaaa"), ("b.bin", false, b"bbbb")],
        0,
        &[],
    );
    run(&[Path::new("list"), &file]).assert().failure();
    std::fs::write(&file, &bg4).unwrap();
    run(&[Path::new("list"), &file])
        .assert()
        .success()
        .stdout(predicate::str::contains("hash").not());
    // the hash of the second entry no longer matches its name
    bg4[0x10 + 14 + 8] ^= 1;
    std::fs::write(&file, &bg4).unwrap();
    run(&[Path::new("list"), &file])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "note: 1 name hash does not match its name (b.bin): kept as it is\n",
        ));
    // an index lists no members and says where they are
    bg4[4..6].copy_from_slice(&0x0004u16.to_le_bytes());
    let h = u32::from_le_bytes(bg4[8..12].try_into().unwrap()) as usize;
    bg4.truncate(h);
    std::fs::write(&file, &bg4).unwrap();
    run(&[Path::new("list"), &file])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "note: a BG4 index: the data of its 2 entries is in another file\n",
        ));
}

/// A SARC that keeps only its names' hashes: the listing shows the names the project itself gives
/// them, and a member is reached by its name as by its hash.
#[test]
fn a_nameless_sarc_shows_and_takes_names() {
    use citrustool_archive::sarc;
    use citrustool_archive::testing::sarc_bytes;
    let dir = tempfile::tempdir().unwrap();
    let path = "0000/romfs/ui.sarc";
    std::fs::create_dir_all(dir.path().join("0000/romfs")).unwrap();
    let layout = b"CLYT\xFF\xFE\0\0cup.bclim\0".to_vec();
    let mut image = vec![0u8; 0x40];
    image.extend(b"CLIM");
    image.resize(0x68, 7);
    let sarc = sarc_bytes(false, 4, &[("#cup.bclim", &image), ("#x.y", &layout)]);
    std::fs::write(dir.path().join(path), sarc).unwrap();
    let hash = sarc::hash_segment(sarc::hash(b"cup.bclim", sarc::MULTIPLIER));
    run(&[
        Path::new("list"),
        Path::new(path),
        Path::new("--project"),
        dir.path(),
    ])
    .assert()
    .success()
    .stdout(predicate::str::contains(format!(
        "{hash}         104 bytes  -  (cup.bclim)"
    )));
    // the names found last until a file of the project changes
    assert!(dir.path().join(".citrus/sarc-names.bin").is_file());
    let new = dir.path().join("new.bin");
    for (segment, first) in [("cup.bclim", 1), (hash.as_str(), 2)] {
        image[0] = first;
        std::fs::write(&new, &image).unwrap();
        run(&[
            Path::new("replace"),
            Path::new(path),
            Path::new(segment),
            &new,
            Path::new("--project"),
            dir.path(),
        ])
        .assert()
        .success();
        let (_, members) = citrustool_archive::members::list(dir.path(), path).unwrap();
        assert_eq!(members.len(), 2, "replaced, not added");
        let at = format!("{path}::{hash}");
        assert_eq!(
            citrustool_archive::members::read(dir.path(), &at).unwrap(),
            image,
            "{segment}"
        );
    }
}
