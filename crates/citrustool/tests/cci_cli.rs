//! CLI tests of game card images (CCI) on synthetic titles.

use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use citrus_core::keys::{KeyFileFormat, write_key_file};
use citrus_core::test_support::cci::{CciSpec, build_cci};
use citrus_core::test_support::ncch::dummy_keys;
use predicates::prelude::*;

struct Setup {
    dir: tempfile::TempDir,
    cci: PathBuf,
    keys: PathBuf,
}

fn citrustool(config: &Path) -> Command {
    let mut cmd = Command::cargo_bin("citrustool").unwrap();
    cmd.env("CITRUSTOOL_CONFIG_DIR", config);
    cmd
}

/// The sample CCI (initial data and card device info marked with 0xA5) and a key file.
fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let keys = dummy_keys();
    let mut image = build_cci(&CciSpec::sample(&keys));
    image[0x1000..0x1100].fill(0xA5);
    image[0x1200..0x1300].fill(0xA5);
    let cci = dir.path().join("sample.3ds");
    fs::write(&cci, image).unwrap();
    let key_file = dir.path().join("keys.txt");
    fs::write(
        &key_file,
        write_key_file(&keys, KeyFileFormat::Azahar).as_bytes(),
    )
    .unwrap();
    Setup {
        dir,
        cci,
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
        &["extract".as_ref(), &setup.cci, "-o".as_ref(), &project],
    )
    .assert()
    .success();
    project
}

#[test]
fn info_shows_partitions() {
    let setup = setup();
    let output = run(&setup, &["info".as_ref(), &setup.cci])
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    for text in ["Card2", "Partition 0", "Partition 7", "0004000000ABC000"] {
        assert!(stdout.contains(text), "{text}:\n{stdout}");
    }
    assert!(!stdout.to_lowercase().contains("a5a5"), "{stdout}");
}

#[test]
fn verify_never_shows_initial_data() {
    let setup = setup();
    let output = run(&setup, &["verify".as_ref(), &setup.cci])
        .output()
        .unwrap();
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(all.contains("NCSD header"), "{all}");
    assert!(!all.to_lowercase().contains("a5a5"), "{all}");
}

#[test]
fn extract_build_verify_roundtrip() {
    let setup = setup();
    let project = extract(&setup);
    let out = setup.dir.path().join("rebuilt.3ds");
    run(&setup, &["build".as_ref(), &project, "-o".as_ref(), &out])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("identical to the source")
                .and(predicate::str::contains("result: ok")),
        );
    assert!(fs::read(&out).unwrap() == fs::read(&setup.cci).unwrap());
}

#[test]
fn modified_cci_builds_unencrypted_without_keys() {
    let setup = setup();
    let project = extract(&setup);
    fs::write(project.join("0000/romfs/a.txt"), b"hellO").unwrap();
    let empty = tempfile::tempdir().unwrap();
    let out = setup.dir.path().join("modified.3ds");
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
fn build_as_cia_installs_offline() {
    let setup = setup();
    let project = extract(&setup);
    let empty = tempfile::tempdir().unwrap();
    let out = setup.dir.path().join("x.cia");
    citrustool(empty.path())
        .args([
            "build".as_ref(),
            project.as_os_str(),
            "-o".as_ref(),
            out.as_os_str(),
            "--as".as_ref(),
            "cia".as_ref(),
            "--no-crypto".as_ref(),
        ])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("signatures that no longer match: ticket, TMD")
                .and(predicate::str::contains("result: ok")),
        );
}

/// A project of a decrypted image, with one file changed, in a folder without a key file.
fn changed_decrypted_project(setup: &Setup) -> (tempfile::TempDir, std::path::PathBuf) {
    let project = extract(setup);
    fs::write(project.join("0000/romfs/a.txt"), b"hellO").unwrap();
    let empty = tempfile::tempdir().unwrap();
    let image = empty.path().join("decrypted.3ds");
    let run = |args: &[&std::ffi::OsStr]| citrustool(empty.path()).args(args).assert().success();
    run(&[
        "build".as_ref(),
        project.as_os_str(),
        "-o".as_ref(),
        image.as_os_str(),
    ]);
    let own = empty.path().join("decrypted");
    run(&[
        "extract".as_ref(),
        image.as_os_str(),
        "-o".as_ref(),
        own.as_os_str(),
    ]);
    fs::write(own.join("0000/romfs/a.txt"), b"HELLO").unwrap();
    (empty, own)
}

#[test]
fn a_file_named_cia_becomes_one() {
    let setup = setup();
    let (empty, project) = changed_decrypted_project(&setup);
    let build = |name: &str, more: &[&str]| {
        let mut c = citrustool(empty.path());
        c.arg("build").arg(&project).arg("-o");
        c.arg(empty.path().join(name)).args(more);
        c.assert()
    };
    build("game.cia", &[])
        .success()
        .stdout(predicate::str::contains(
            "as a CIA from the CCI, unencrypted",
        ));
    let bytes = fs::read(empty.path().join("game.cia")).unwrap();
    assert_eq!(bytes[..4], [0x20, 0x20, 0, 0], "a CIA's header");
    // who says what it is gets that, whatever it is called
    build("image.cia", &["--as", "same"]).success();
    let bytes = fs::read(empty.path().join("image.cia")).unwrap();
    assert_eq!(&bytes[0x100..0x104], b"NCSD");
    build("game.cxi", &[])
        .code(1)
        .stderr(predicate::str::contains("call it .3ds, or use --as cia"));
    assert!(!empty.path().join("game.cxi").exists());
}

#[test]
fn keeping_the_crypto_of_a_decrypted_title_takes_no_keys() {
    let setup = setup();
    let (empty, project) = changed_decrypted_project(&setup);
    for name in ["same.3ds", "same.cia"] {
        citrustool(empty.path())
            .arg("build")
            .arg(&project)
            .arg("-o")
            .arg(empty.path().join(name))
            .arg("--keep-crypto")
            .assert()
            .success()
            .stdout(
                predicate::str::contains("unencrypted like the original")
                    .and(predicate::str::contains("result: ok")),
            );
    }
    // an encrypted one still takes them
    citrustool(empty.path())
        .arg("build")
        .arg(setup.dir.path().join("project"))
        .arg("-o")
        .arg(empty.path().join("locked.3ds"))
        .arg("--keep-crypto")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("no key file at"));
}

#[test]
fn as_cia_on_a_cia_project_is_refused() {
    let setup = setup();
    let keys = dummy_keys();
    let cia = setup.dir.path().join("sample.cia");
    fs::write(
        &cia,
        citrus_core::test_support::cia::build_cia(
            &citrus_core::test_support::cia::CiaSpec::sample_with_romfs(&keys, false),
            &keys,
        ),
    )
    .unwrap();
    let project = setup.dir.path().join("cia-project");
    run(&setup, &["extract".as_ref(), &cia, "-o".as_ref(), &project])
        .assert()
        .success();
    let out = setup.dir.path().join("x.cia");
    run(
        &setup,
        &[
            "build".as_ref(),
            &project,
            "-o".as_ref(),
            &out,
            "--as".as_ref(),
            "cia".as_ref(),
        ],
    )
    .assert()
    .failure()
    .stderr(predicate::str::contains(
        "--as cia needs a CCI or NCCH project",
    ));
}

#[test]
fn build_as_cci_from_a_cia_project() {
    let setup = setup();
    let keys = dummy_keys();
    let cia = setup.dir.path().join("sample.cia");
    fs::write(
        &cia,
        citrus_core::test_support::cia::build_cia(
            &citrus_core::test_support::cia::CiaSpec::sample_with_romfs(&keys, true),
            &keys,
        ),
    )
    .unwrap();
    let project = setup.dir.path().join("cia-project");
    run(&setup, &["extract".as_ref(), &cia, "-o".as_ref(), &project])
        .assert()
        .success();
    let empty = tempfile::tempdir().unwrap();
    let out = setup.dir.path().join("x.cci");
    citrustool(empty.path())
        .args([
            "build".as_ref(),
            project.as_os_str(),
            "-o".as_ref(),
            out.as_os_str(),
            "--as".as_ref(),
            "cci".as_ref(),
            "--no-crypto".as_ref(),
        ])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("as a CCI from the CIA")
                .and(predicate::str::contains(
                    "signatures that no longer match: NCSD header",
                ))
                .and(predicate::str::contains("result: ok")),
        );
}

#[test]
fn as_cci_on_a_cci_project_is_refused() {
    let setup = setup();
    let project = extract(&setup);
    let out = setup.dir.path().join("x.cci");
    run(
        &setup,
        &[
            "build".as_ref(),
            &project,
            "-o".as_ref(),
            &out,
            "--as".as_ref(),
            "cci".as_ref(),
        ],
    )
    .assert()
    .failure()
    .stderr(predicate::str::contains("--as cci needs a CIA project"));
}

#[test]
fn unchanged_build_passes_on_problems_the_source_already_has() {
    let setup = setup();
    let mut image = fs::read(&setup.cci).unwrap();
    // the card info's used size (0x300) no longer matches the partitions
    let used = u32::from_le_bytes(image[0x300..0x304].try_into().unwrap());
    image[0x300..0x304].copy_from_slice(&(used + 1).to_le_bytes());
    fs::write(&setup.cci, &image).unwrap();
    run(&setup, &["verify".as_ref(), &setup.cci])
        .assert()
        .failure()
        .stdout(predicate::str::contains("used size (0x300)"));
    let project = extract(&setup);
    let out = setup.dir.path().join("rebuilt.3ds");
    run(&setup, &["build".as_ref(), &project, "-o".as_ref(), &out])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("identical to the source")
                .and(predicate::str::contains(
                    "the source has this too: consistency: the CCI header's used size (0x300)",
                ))
                .and(predicate::str::contains("Problems").not())
                .and(predicate::str::contains("result: ok")),
        );
    assert!(fs::read(&out).unwrap() == image);
}

#[test]
fn drop_cci_tail_writes_blank_fill() {
    let setup = setup();
    let mut image = fs::read(&setup.cci).unwrap();
    let tail_start = image.len() - 0x10;
    image[tail_start..].fill(0x5A);
    fs::write(&setup.cci, &image).unwrap();
    let project = extract(&setup);
    assert!(project.join("cci-tail.bin").is_file());
    let kept = setup.dir.path().join("kept.3ds");
    run(&setup, &["build".as_ref(), &project, "-o".as_ref(), &kept])
        .assert()
        .success()
        .stdout(predicate::str::contains("identical to the source"))
        .stdout(predicate::str::contains("data after the last partition"));
    assert!(fs::read(&kept).unwrap() == image);
    let dropped = setup.dir.path().join("dropped.3ds");
    run(
        &setup,
        &[
            "build".as_ref(),
            &project,
            "-o".as_ref(),
            &dropped,
            "--drop-cci-tail".as_ref(),
        ],
    )
    .assert()
    .success()
    .stdout(predicate::str::contains(
        "rebuilt without the data after the last partition",
    ))
    .stdout(predicate::str::contains("modified").not())
    .stdout(predicate::str::contains("Notes").not());
    let built = fs::read(&dropped).unwrap();
    assert_eq!(built.len(), image.len());
    assert!(built[tail_start..].iter().all(|&b| b == 0xFF));
}

#[test]
fn growing_into_the_tail_names_the_flag() {
    let setup = setup();
    let mut image = fs::read(&setup.cci).unwrap();
    let tail_start = image.len() - 0x10;
    image[tail_start..].fill(0x5A);
    fs::write(&setup.cci, &image).unwrap();
    let project = extract(&setup);
    let romfs = project.join("0007/romfs");
    let file = fs::read_dir(&romfs)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::write(&file, vec![0u8; 0x8000]).unwrap();
    let out = setup.dir.path().join("grown.3ds");
    run(&setup, &["build".as_ref(), &project, "-o".as_ref(), &out])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--drop-cci-tail"));
    run(
        &setup,
        &[
            "build".as_ref(),
            &project,
            "-o".as_ref(),
            &out,
            "--drop-cci-tail".as_ref(),
        ],
    )
    .assert()
    .success()
    .stdout(predicate::str::contains("left out (--drop-cci-tail)"));
}
