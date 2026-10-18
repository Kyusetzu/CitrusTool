//! Opt-in check of `citrustool info` on the owner's four test CIAs.
//!
//! Ignored by default; run it like `real_cias` in citrus-core:
//!
//! ```text
//! CITRUSTOOL_DUMP_DIR="$HOME/.config/citrustool/dumps/<dump-folder>" \
//! CITRUSTOOL_CIA_DIR="$PWD/samples" \
//! cargo test --release -p citrustool --test info_real -- --ignored
//! ```
//!
//! The keys go to a private key file in a temporary folder. The test checks that the report
//! shows no locked or bad region and none of the title keys, NCCH KeyYs or personal ticket
//! fields of the files; every comparison uses a fixed failure message.

use std::fs;
use std::path::PathBuf;

use assert_cmd::Command;
use citrus_core::io::{FileSource, ReadAt};
use citrus_core::keys::{ConsoleDump, KeyFileFormat, derive_keys, write_key_file};
use citrus_core::output::{WriteOptions, write_file_atomic};
use citrus_core::reader::CiaReader;

fn env_path(name: &str) -> PathBuf {
    match std::env::var_os(name) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => panic!("{name} is not set; see the documentation of tests/info_real.rs"),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

#[test]
#[ignore = "needs CITRUSTOOL_DUMP_DIR and CITRUSTOOL_CIA_DIR; run with --release -- --ignored"]
fn info_reads_the_test_cias_without_showing_secrets() {
    let (dump_dir, cia_dir) = (
        env_path("CITRUSTOOL_DUMP_DIR"),
        env_path("CITRUSTOOL_CIA_DIR"),
    );
    let keys = derive_keys(&ConsoleDump::load(&dump_dir).expect("the dump folder loads"))
        .expect("keys derive from the dump");
    let temp = tempfile::tempdir().unwrap();
    let key_file = temp.path().join("keys.txt");
    let text = write_key_file(&keys, KeyFileFormat::Azahar);
    write_file_atomic(
        &key_file,
        &[],
        WriteOptions {
            force: false,
            private: true,
        },
        |out| out.write_all(text.as_bytes()),
    )
    .unwrap();

    let mut checked = 0;
    for entry in fs::read_dir(&cia_dir).expect("CIA folder is readable") {
        let path = entry.unwrap().path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("cia") {
            continue;
        }
        let output = Command::cargo_bin("citrustool")
            .unwrap()
            .env("CITRUSTOOL_CONFIG_DIR", temp.path())
            .args([
                "info".as_ref(),
                path.as_os_str(),
                "--keys".as_ref(),
                key_file.as_os_str(),
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "info failed on a test CIA");
        let report = String::from_utf8(output.stdout).unwrap().to_uppercase();
        for marker in ["LOCKED", "BAD", "UNAVAILABLE"] {
            assert!(
                !report.contains(marker),
                "the report of a test CIA contains {marker}"
            );
        }

        let source = FileSource::open(&path).unwrap();
        let cia = CiaReader::open(FileSource::open(&path).unwrap()).unwrap();
        let mut secrets = vec![
            cia.ticket().encrypted_title_key.to_hex_upper(),
            cia.title_key(&keys).unwrap().to_hex_upper(),
        ];
        for content in cia.contents() {
            secrets.push(
                cia.ncch(content, &keys)
                    .unwrap()
                    .header()
                    .key_y
                    .to_hex_upper(),
            );
        }
        let ticket = cia.layout().ticket_offset;
        for (offset, len) in [(0x1D0, 8), (0x1D8, 4), (0x21C, 4)] {
            let mut field = vec![0u8; len];
            source.read_exact_at(ticket + offset, &mut field).unwrap();
            if field.iter().any(|&b| b != 0) {
                secrets.push(hex(&field));
                field.reverse();
                secrets.push(hex(&field));
            }
        }
        for secret in &secrets {
            assert!(
                !report.contains(secret.as_str()),
                "the report shows a secret value"
            );
        }
        checked += 1;
    }
    assert!(checked >= 4, "expected at least four CIAs, found {checked}");
}
