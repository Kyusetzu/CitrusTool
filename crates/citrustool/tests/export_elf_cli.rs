//! CLI tests of `citrustool export-elf` on synthetic titles.

use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use citrus_core::keys::{KeyFileFormat, write_key_file};
use citrus_core::test_support::cia::{CiaSpec, build_cia};
use citrus_core::test_support::ncch::{NcchSpec, build_ncch_spec, dummy_keys};
use predicates::prelude::*;

struct Setup {
    dir: tempfile::TempDir,
    cia: PathBuf,
    keys: PathBuf,
    project: PathBuf,
}

fn citrustool(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("citrustool").unwrap();
    cmd.env("CITRUSTOOL_CONFIG_DIR", dir);
    cmd
}

/// The sample CXI with code that fills its ExHeader code set: 0x10 text, 2 rodata and 1 data
/// pages (the sample's own code is shorter than its code set).
fn cxi_spec() -> NcchSpec {
    let mut spec = NcchSpec::sample_cxi_with_romfs(false);
    spec.exefs_files[0].1 = (0..0x13000u32).map(|i| (i * 7) as u8).collect();
    spec
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let keys = dummy_keys();
    let cia = dir.path().join("sample.cia");
    let mut spec = CiaSpec::sample_with_romfs(&keys, false);
    spec.contents[0].data = build_ncch_spec(&cxi_spec(), &keys);
    fs::write(&cia, build_cia(&spec, &keys)).unwrap();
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
    Setup {
        dir,
        cia,
        keys: key_file,
        project,
    }
}

fn export(setup: &Setup, input: &Path, out: &Path) -> Command {
    let mut cmd = citrustool(setup.dir.path());
    cmd.args([
        "export-elf".as_ref(),
        input.as_os_str(),
        "-o".as_ref(),
        out.as_os_str(),
        "--keys".as_ref(),
        setup.keys.as_os_str(),
    ]);
    cmd
}

fn is_arm_elf(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x7fELF\x01\x01") && u16::from_le_bytes([bytes[0x12], bytes[0x13]]) == 40
}

#[test]
fn export_elf_from_a_project() {
    let setup = setup();
    let out = setup.dir.path().join("p.elf");
    export(&setup, &setup.project, &out)
        .assert()
        .success()
        .stdout(predicate::str::contains("entry 0x"));
    assert!(is_arm_elf(&fs::read(&out).unwrap()));
}

#[test]
fn export_elf_from_a_cia() {
    let setup = setup();
    let (from_cia, from_project) = (
        setup.dir.path().join("c.elf"),
        setup.dir.path().join("p.elf"),
    );
    export(&setup, &setup.cia, &from_cia).assert().success();
    export(&setup, &setup.project, &from_project)
        .assert()
        .success();
    assert!(fs::read(&from_cia).unwrap() == fs::read(&from_project).unwrap());
}

#[test]
fn export_elf_from_a_cxi() {
    let setup = setup();
    let cxi = setup.dir.path().join("x.cxi");
    let spec = NcchSpec {
        other_flags: 0x04,
        ..cxi_spec()
    };
    fs::write(&cxi, build_ncch_spec(&spec, &dummy_keys())).unwrap();
    let out = setup.dir.path().join("x.elf");
    export(&setup, &cxi, &out).assert().success();
    assert!(is_arm_elf(&fs::read(&out).unwrap()));
}

#[test]
fn elf_includes_project_patches() {
    let setup = setup();
    let mut patch = b"PATCH".to_vec();
    patch.extend_from_slice(&[0, 0, 0x10, 0, 1, 0xEE]);
    patch.extend_from_slice(b"EOF");
    fs::write(setup.project.join("patches/fix.ips"), patch).unwrap();
    let out = setup.dir.path().join("p.elf");
    export(&setup, &setup.project, &out).assert().success();
    assert_eq!(fs::read(&out).unwrap()[0x1010], 0xEE);
}

#[test]
fn elf_output_onto_the_input_is_refused() {
    let setup = setup();
    export(&setup, &setup.cia, &setup.cia)
        .assert()
        .failure()
        .stderr(predicate::str::contains("one of the input files"));
    let other = setup.dir.path().join("other.elf");
    fs::write(&other, b"old").unwrap();
    export(&setup, &setup.cia, &other)
        .assert()
        .failure()
        .stderr(predicate::str::contains("already exists"));
    export(&setup, &setup.cia, &other)
        .arg("--force")
        .assert()
        .success();
}

#[test]
fn unknown_input_is_refused() {
    let setup = setup();
    let text = setup.dir.path().join("notes.txt");
    fs::write(&text, b"just text, not a title").unwrap();
    export(&setup, &text, &setup.dir.path().join("x.elf"))
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "project folder, a CXI, a CIA or a CRO",
        ));
}

#[test]
fn elf_output_into_the_project_is_refused() {
    let setup = setup();
    let code = setup.project.join("0000/exefs/code.bin");
    let before = fs::read(&code).unwrap();
    export(&setup, &setup.project, &code)
        .arg("--force")
        .assert()
        .failure()
        .stderr(predicate::str::contains("inside the project"));
    assert!(fs::read(&code).unwrap() == before);
}

#[test]
fn a_module_goes_out_as_an_elf() {
    let setup = setup();
    let cro = setup.dir.path().join("a.cro");
    let mut bytes = vec![0u8; 0x138];
    bytes[0x80..0x84].copy_from_slice(b"CRO0");
    fs::write(&cro, &bytes).unwrap();
    let out = setup.dir.path().join("a.elf");
    export(&setup, &cro, &out)
        .assert()
        .success()
        .stdout(predicate::str::contains("exported the module"));
    assert_eq!(&fs::read(&out).unwrap()[..4], b"\x7fELF");
    // the list of names beside the modules is no module
    let list = setup.dir.path().join("static.crs");
    fs::write(&list, &bytes).unwrap();
    export(&setup, &list, &setup.dir.path().join("b.elf"))
        .assert()
        .failure()
        .stderr(predicate::str::contains("no code of its own"));
}
