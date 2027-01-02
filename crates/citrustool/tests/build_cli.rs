//! CLI tests of `citrustool build` on synthetic CIAs.

use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use citrus_core::keys::{KeyFileFormat, write_key_file};
use citrus_core::test_support::cia::CiaContentSpec;
use citrus_core::test_support::cia::{CiaSpec, build_cia};
use citrus_core::test_support::ncch::{NcchSpec, build_ncch_spec, dummy_keys};
use predicates::prelude::*;

struct Setup {
    dir: tempfile::TempDir,
    cia: Vec<u8>,
    project: PathBuf,
    keys: PathBuf,
}

fn citrustool(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("citrustool").unwrap();
    cmd.env("CITRUSTOOL_CONFIG_DIR", dir);
    cmd
}

/// Writes the sample CIA and a key file, and extracts the CIA into `project`.
fn setup() -> Setup {
    setup_from(CiaSpec::sample_with_romfs(&dummy_keys(), true))
}

/// [`setup`] for the CIA described by `spec`.
fn setup_from(spec: CiaSpec) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let keys = dummy_keys();
    let cia = build_cia(&spec, &keys);
    let cia_path = dir.path().join("sample.cia");
    fs::write(&cia_path, &cia).unwrap();
    let key_file = dir.path().join("keys.txt");
    fs::write(
        &key_file,
        write_key_file(&keys, KeyFileFormat::Azahar).as_bytes(),
    )
    .unwrap();
    let project = dir.path().join("project");
    citrustool(dir.path())
        .args([
            "extract".as_ref(),
            cia_path.as_os_str(),
            "-o".as_ref(),
            project.as_os_str(),
            "--keys".as_ref(),
            key_file.as_os_str(),
        ])
        .assert()
        .success();
    Setup {
        dir,
        cia,
        project,
        keys: key_file,
    }
}

fn build(setup: &Setup, out: &Path) -> Command {
    let mut cmd = citrustool(setup.dir.path());
    cmd.args([
        "build".as_ref(),
        setup.project.as_os_str(),
        "-o".as_ref(),
        out.as_os_str(),
        "--keys".as_ref(),
        setup.keys.as_os_str(),
    ]);
    cmd
}

#[test]
fn build_roundtrips_the_sample() {
    let setup = setup();
    let out = setup.dir.path().join("out.cia");
    build(&setup, &out).assert().success().stdout(
        predicate::str::contains("identical to the source")
            .and(predicate::str::contains("result: ok")),
    );
    assert!(fs::read(&out).unwrap() == setup.cia, "rebuilt CIA differs");
}

#[test]
fn modified_project_builds_without_a_key_file() {
    let setup = setup();
    fs::write(setup.project.join("0000/romfs/a.txt"), b"hellO").unwrap();
    let empty = tempfile::tempdir().unwrap();
    let out = setup.dir.path().join("out.cia");
    citrustool(empty.path())
        .args([
            "build".as_ref(),
            setup.project.as_os_str(),
            "-o".as_ref(),
            out.as_os_str(),
        ])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("modified, unencrypted")
                .and(predicate::str::contains(
                    "signatures that no longer match: TMD",
                ))
                .and(predicate::str::contains(
                    "installing on a console needs signature patches (Luma3DS)",
                ))
                .and(predicate::str::contains("result: ok\n")),
        );
    assert!(out.exists());
}

#[test]
fn modified_project_builds_past_an_unreadable_key_file() {
    let setup = setup();
    fs::write(setup.project.join("0000/romfs/a.txt"), b"hellO").unwrap();
    let config = tempfile::tempdir().unwrap();
    fs::create_dir(config.path().join("keys.txt")).unwrap();
    let out = setup.dir.path().join("out.cia");
    citrustool(config.path())
        .args([
            "build".as_ref(),
            setup.project.as_os_str(),
            "-o".as_ref(),
            out.as_os_str(),
        ])
        .assert()
        .success()
        .stderr(predicate::str::contains("cannot use the key file"))
        .stdout(predicate::str::contains("result: ok\n"));
}

#[test]
fn finder_files_are_ignored_with_a_note() {
    let setup = setup();
    fs::write(setup.project.join("patches/.DS_Store"), b"junk").unwrap();
    let out = setup.dir.path().join("out.cia");
    build(&setup, &out)
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "note: ignored 1 OS or editor file: patches/.DS_Store",
        ))
        .stdout(predicate::str::contains("identical to the source"));
}

#[test]
fn no_crypto_copy_of_an_unchanged_project() {
    let setup = setup();
    let out = setup.dir.path().join("out.cia");
    build(&setup, &out)
        .arg("--no-crypto")
        .assert()
        .success()
        .stdout(
            predicate::str::contains("modified, unencrypted")
                .and(predicate::str::contains("result: ok\n")),
        );
    assert!(fs::read(&out).unwrap() != setup.cia);
}

#[test]
fn no_crypto_and_keep_crypto_conflict() {
    let setup = setup();
    let out = setup.dir.path().join("out.cia");
    build(&setup, &out)
        .args(["--no-crypto", "--keep-crypto"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("cannot be used with"));
}

#[test]
fn keep_crypto_without_keys_names_the_missing_keys() {
    let setup = setup();
    fs::write(setup.project.join("0000/romfs/a.txt"), b"hellO").unwrap();
    let empty_keys = setup.dir.path().join("empty.txt");
    fs::write(&empty_keys, b"").unwrap();
    let out = setup.dir.path().join("out.cia");
    citrustool(setup.dir.path())
        .args([
            "build".as_ref(),
            setup.project.as_os_str(),
            "-o".as_ref(),
            out.as_os_str(),
            "--keep-crypto".as_ref(),
            "--keys".as_ref(),
            empty_keys.as_os_str(),
        ])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("missing keys: slot0x3DKeyX"));
    assert!(!out.exists());
}

#[test]
fn keep_crypto_build_is_encrypted_like_the_original() {
    let setup = setup();
    fs::write(setup.project.join("0000/romfs/a.txt"), b"hellO").unwrap();
    let out = setup.dir.path().join("out.cia");
    build(&setup, &out)
        .arg("--keep-crypto")
        .assert()
        .success()
        .stdout(
            predicate::str::contains("modified, encrypted like the original")
                .and(predicate::str::contains("result: ok\n")),
        );
}

#[test]
fn output_onto_the_project_manifest_is_refused() {
    let setup = setup();
    let manifest = setup.project.join("citrus.toml");
    let before = fs::read(&manifest).unwrap();
    build(&setup, &manifest)
        .arg("--force")
        .assert()
        .failure()
        .stderr(predicate::str::contains("inside the project"));
    assert_eq!(fs::read(&manifest).unwrap(), before);
}

#[test]
fn unencrypted_build_extracts_without_a_key_file() {
    let setup = setup();
    let out = setup.dir.path().join("plain.cia");
    build(&setup, &out).arg("--no-crypto").assert().success();
    let empty = tempfile::tempdir().unwrap();
    let again = setup.dir.path().join("again");
    citrustool(empty.path())
        .args([
            "extract".as_ref(),
            out.as_os_str(),
            "-o".as_ref(),
            again.as_os_str(),
        ])
        .assert()
        .success();
    assert_eq!(
        fs::read(again.join("0000/romfs/a.txt")).unwrap(),
        fs::read(setup.project.join("0000/romfs/a.txt")).unwrap()
    );
}

#[test]
fn encrypted_cia_without_a_key_file_names_the_missing_keys() {
    let setup = setup();
    let cia = setup.dir.path().join("sample.cia");
    let empty = tempfile::tempdir().unwrap();
    citrustool(empty.path())
        .args([
            "extract".as_ref(),
            cia.as_os_str(),
            "-o".as_ref(),
            setup.dir.path().join("x").as_os_str(),
        ])
        .assert()
        .failure()
        .stderr(
            predicate::str::contains("no key file at")
                .and(predicate::str::contains("missing keys")),
        );
}

#[cfg(unix)]
#[test]
fn many_romfs_files_build_under_a_low_open_file_limit() {
    use std::os::unix::process::CommandExt;
    let setup = setup();
    let many = setup.project.join("0000/romfs/many");
    fs::create_dir(&many).unwrap();
    for i in 0..300 {
        fs::write(many.join(format!("f{i:03}.bin")), [i as u8; 3]).unwrap();
    }
    let out = setup.dir.path().join("out.cia");
    let mut cmd = std::process::Command::new(assert_cmd::cargo::cargo_bin("citrustool"));
    cmd.env("CITRUSTOOL_CONFIG_DIR", setup.dir.path()).args([
        "build".as_ref(),
        setup.project.as_os_str(),
        "-o".as_ref(),
        out.as_os_str(),
    ]);
    // SAFETY: setrlimit is async-signal-safe and only affects the child.
    unsafe {
        cmd.pre_exec(|| {
            let limit = libc::rlimit {
                rlim_cur: 64,
                rlim_max: 64,
            };
            if libc::setrlimit(libc::RLIMIT_NOFILE, &limit) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let output = cmd.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_project_where_a_title_belongs_is_told_apart() {
    let keys = dummy_keys();
    let setup = setup_from(CiaSpec::sample_with_romfs(&keys, false));
    for command in ["verify", "info"] {
        citrustool(setup.dir.path())
            .arg(command)
            .arg(&setup.project)
            .assert()
            .code(1)
            .stderr(
                predicate::str::contains("is an unpacked project, not a title")
                    .and(predicate::str::contains("citrustool files --changed")),
            );
    }
    citrustool(setup.dir.path())
        .arg("verify")
        .arg(setup.dir.path())
        .assert()
        .code(1)
        .stderr(predicate::str::contains("is a folder, not a title"));
    // and the other way round
    let title = setup.dir.path().join("title.cia");
    std::fs::write(&title, &setup.cia).unwrap();
    citrustool(setup.dir.path())
        .arg("files")
        .arg(&title)
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "not an unpacked project: unpack a title first (`citrustool extract`)",
        ));
    citrustool(setup.dir.path())
        .arg("files")
        .arg(setup.dir.path())
        .assert()
        .code(1)
        .stderr(predicate::str::contains("it has no citrus.toml"));
}

#[test]
fn first_steps_that_fail_say_what_to_do() {
    let keys = dummy_keys();
    let setup = setup_from(CiaSpec::sample_with_romfs(&keys, false));
    let empty = tempfile::tempdir().unwrap();
    let title = empty.path().join("title.cxi");
    let cxi = build_ncch_spec(&NcchSpec::sample_cxi_with_romfs(false), &keys);
    std::fs::write(&title, cxi).unwrap();
    citrustool(empty.path())
        .arg("extract")
        .arg(&title)
        .arg("-o")
        .arg(empty.path().join("out"))
        .assert()
        .code(1)
        .stderr(
            predicate::str::contains("the title is encrypted. `citrustool keys import")
                .and(predicate::str::contains("docs/keys.md")),
        );
    citrustool(setup.dir.path())
        .arg("send")
        .arg(&title)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("--fbi").and(predicate::str::contains("--ftp")));
}

#[test]
fn dlc_cia_as_cci_is_refused() {
    let keys = dummy_keys();
    let mut spec = CiaSpec::sample(&keys);
    let dlc = 0x0004_008C_00AB_C000;
    spec.ticket.title_id = dlc;
    spec.meta = None;
    let mut cfa = NcchSpec::sample_cfa_with_romfs();
    cfa.partition_id = dlc;
    cfa.program_id = dlc;
    spec.contents = vec![CiaContentSpec {
        index: 0,
        id: 0x10,
        data: build_ncch_spec(&cfa, &keys),
        encrypted: true,
        tmd_encrypted_flag: None,
    }];
    spec.included = vec![0];
    let setup = setup_from(spec);
    let out = setup.dir.path().join("dlc.cci");
    build(&setup, &out)
        .args(["--as", "cci"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("DLC"));
    assert!(!out.exists());
}
