//! CLI tests of the standalone file kinds (TMD, ticket, certificates, ExeFS, RomFS, FIRM, CRR) and
//! of `decompress`, on synthetic files.

use std::fs;
use std::path::Path;

use assert_cmd::Command;
use citrus_core::test_support::cia::{TicketSpec, build_ticket};
use citrus_core::test_support::ncch::build_exefs;
use citrus_core::test_support::romfs::{build_ivfc, build_romfs, sample_romfs_files};
use predicates::prelude::*;
use sha2::{Digest, Sha256};

fn citrustool(config: &Path) -> Command {
    let mut cmd = Command::cargo_bin("citrustool").unwrap();
    cmd.env("CITRUSTOOL_CONFIG_DIR", config);
    cmd
}

fn write(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let path = dir.join(name);
    fs::write(&path, bytes).unwrap();
    path
}

/// A TMD of two contents, generated (its signature does not verify).
fn tmd() -> Vec<u8> {
    citrus_core::formats::tmd::build_tmd(
        0x0004_0000_0005_5E00,
        0x10,
        0x80000,
        &[(0, 0x1000, [0x11; 32]), (1, 0x200, [0x22; 32])],
    )
}

/// A FIRM with two sections whose hashes match.
fn firm() -> Vec<u8> {
    let mut image = vec![0u8; 0x380];
    image[..4].copy_from_slice(b"FIRM");
    image[0x200..0x300].fill(0xA9);
    image[0x300..0x380].fill(0xB1);
    for (i, (offset, address, size)) in [
        (0x200u32, 0x0800_6000u32, 0x100u32),
        (0x300, 0x1FF0_0000, 0x80),
    ]
    .into_iter()
    .enumerate()
    {
        let at = 0x40 + 0x30 * i;
        image[at..at + 4].copy_from_slice(&offset.to_le_bytes());
        image[at + 4..at + 8].copy_from_slice(&address.to_le_bytes());
        image[at + 8..at + 12].copy_from_slice(&size.to_le_bytes());
        let hash = Sha256::digest(&image[offset as usize..(offset + size) as usize]);
        image[at + 16..at + 48].copy_from_slice(&hash);
    }
    image
}

#[test]
fn info_and_verify_a_tmd() {
    let dir = tempfile::tempdir().unwrap();
    let file = write(dir.path(), "title.tmd", &tmd());
    citrustool(dir.path())
        .arg("info")
        .arg(&file)
        .assert()
        .success()
        .stdout(
            predicate::str::contains("0004000000055E00").and(predicate::str::contains("0x1000")),
        );
    citrustool(dir.path())
        .arg("verify")
        .arg(&file)
        .assert()
        .success()
        .stdout(predicate::str::contains("TMD").and(predicate::str::contains("result: ok")));
}

#[test]
fn info_never_shows_ticket_personal_fields() {
    let dir = tempfile::tempdir().unwrap();
    let file = write(
        dir.path(),
        "title.tik",
        &build_ticket(&TicketSpec {
            title_id: 0x0004_0000_0005_5E00,
            ticket_version: 0x10,
            common_key_index: 0,
            encrypted_title_key: [0x5A; 16],
            ticket_id: 0x1122_3344_5566_7788,
            device_id: 0x99AA_BBCC,
            account_id: 0xDDEE_FF00,
        }),
    );
    for command in ["info", "verify"] {
        let output = citrustool(dir.path())
            .arg(command)
            .arg(&file)
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
        .to_lowercase();
        if command == "info" {
            assert!(text.contains("0004000000055e00"), "{command}: {text}");
        }
        for marker in ["1122334455667788", "99aabbcc", "ddeeff00", "5a5a5a5a"] {
            assert!(!text.contains(marker), "{command}: {marker} in {text}");
        }
    }
}

#[test]
fn extract_an_exefs() {
    let dir = tempfile::tempdir().unwrap();
    let file = write(
        dir.path(),
        "exefs.bin",
        &build_exefs(&[(".code", &[0xC0; 0x100][..]), ("icon", &[0x1C; 0x36C0][..])]),
    );
    let out = dir.path().join("out");
    citrustool(dir.path())
        .arg("extract")
        .arg(&file)
        .arg("-o")
        .arg(&out)
        .assert()
        .success()
        .stdout(predicate::str::contains("extracted 2 files"));
    assert_eq!(fs::read(out.join("code.bin")).unwrap(), vec![0xC0; 0x100]);
}

#[test]
fn extract_an_ivfc_romfs() {
    let dir = tempfile::tempdir().unwrap();
    let files = sample_romfs_files();
    let refs: Vec<(&str, &[u8])> = files.iter().map(|(p, d)| (*p, d.as_slice())).collect();
    let file = write(dir.path(), "romfs.bin", &build_ivfc(&build_romfs(&refs)));
    let out = dir.path().join("out");
    citrustool(dir.path())
        .arg("extract")
        .arg(&file)
        .arg("-o")
        .arg(&out)
        .assert()
        .success();
    for (path, data) in files {
        assert_eq!(fs::read(out.join(path)).unwrap(), data, "{path}");
    }
}

#[test]
fn extract_a_firm() {
    let dir = tempfile::tempdir().unwrap();
    let file = write(dir.path(), "native.firm", &firm());
    let out = dir.path().join("out");
    citrustool(dir.path())
        .arg("extract")
        .arg(&file)
        .arg("-o")
        .arg(&out)
        .assert()
        .success();
    assert_eq!(
        fs::read(out.join("firm_1_1ff00000.bin")).unwrap(),
        vec![0xB1; 0x80]
    );
    citrustool(dir.path())
        .arg("info")
        .arg(&file)
        .assert()
        .success()
        .stdout(
            predicate::str::contains("1FF00000")
                .and(predicate::str::contains("XDMA").or(predicate::str::contains("NDMA"))),
        );
}

#[test]
fn extract_of_a_tmd_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let file = write(dir.path(), "title.tmd", &tmd());
    let out = dir.path().join("out");
    citrustool(dir.path())
        .arg("extract")
        .arg(&file)
        .arg("-o")
        .arg(&out)
        .assert()
        .failure()
        .stderr(predicate::str::contains("nothing to extract from a TMD"));
    assert!(!out.exists());
}

#[test]
fn force_is_refused_for_plain_extracts() {
    let dir = tempfile::tempdir().unwrap();
    let file = write(dir.path(), "native.firm", &firm());
    let out = dir.path().join("out");
    fs::create_dir(&out).unwrap();
    citrustool(dir.path())
        .arg("extract")
        .arg(&file)
        .arg("-o")
        .arg(&out)
        .arg("--force")
        .assert()
        .failure()
        .stderr(predicate::str::contains("--force is not supported"));
}

#[test]
fn decompress_matches_the_blz_vector() {
    let dir = tempfile::tempdir().unwrap();
    let file = write(
        dir.path(),
        "code.lz",
        &citrus_core::test_support::BLZ_VECTOR,
    );
    let out = dir.path().join("code.bin");
    citrustool(dir.path())
        .arg("decompress")
        .arg(&file)
        .arg("-o")
        .arg(&out)
        .assert()
        .success()
        .stdout(predicate::str::contains("decompressed"));
    let mut expected = b"XY".to_vec();
    for _ in 0..7 {
        expected.extend_from_slice(b"ABC");
    }
    assert_eq!(fs::read(&out).unwrap(), expected);
}

#[test]
fn unused_keys_option_is_noted() {
    let dir = tempfile::tempdir().unwrap();
    let file = write(dir.path(), "title.tmd", &tmd());
    let keys = write(dir.path(), "keys.txt", b"");
    for command in ["info", "verify"] {
        citrustool(dir.path())
            .arg(command)
            .arg(&file)
            .arg("--keys")
            .arg(&keys)
            .assert()
            .success()
            .stderr(predicate::str::contains(
                "note: --keys is not used for TMD files",
            ));
    }
}
