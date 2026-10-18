//! Opt-in check of `citrustool verify` on the owner's four test CIAs: the signature states must
//! match ctrtool's (ticket valid only for the legit Tomodachi Life base game, everything else
//! valid), every hash good, exit 0.
//!
//! ```text
//! CITRUSTOOL_DUMP_DIR="$HOME/.config/citrustool/dumps/<dump-folder>" \
//! CITRUSTOOL_CIA_DIR="$PWD/samples" \
//! cargo test --release -p citrustool --test verify_real -- --ignored
//! ```

use std::fs;
use std::path::PathBuf;

use assert_cmd::Command;
use citrus_core::keys::{ConsoleDump, KeyFileFormat, derive_keys, write_key_file};
use citrus_core::output::{WriteOptions, write_file_atomic};

fn env_path(name: &str) -> PathBuf {
    match std::env::var_os(name) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => panic!("{name} is not set; see the documentation of tests/verify_real.rs"),
    }
}

#[test]
#[ignore = "needs CITRUSTOOL_DUMP_DIR and CITRUSTOOL_CIA_DIR; run with --release -- --ignored"]
fn verify_matches_ctrtool_on_the_test_cias() {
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
        let Some(name) = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| n.ends_with(".cia"))
        else {
            continue;
        };
        let legit = name.starts_with("000400000008C400");
        let output = Command::cargo_bin("citrustool")
            .unwrap()
            .env("CITRUSTOOL_CONFIG_DIR", temp.path())
            .args([
                "verify".as_ref(),
                path.as_os_str(),
                "--keys".as_ref(),
                key_file.as_os_str(),
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "verify failed on a test CIA");
        let report = String::from_utf8(output.stdout).unwrap();
        assert!(
            report.ends_with("result: ok\n"),
            "a test CIA did not verify"
        );
        assert!(
            !report.contains("BAD")
                && !report.contains("locked")
                && !report.contains("not checked")
        );
        for line in report.lines().filter(|l| {
            l.starts_with("  certificate")
                || l.starts_with("  TMD")
                || l.contains("NCCH header")
                || l.contains("access descriptor")
        }) {
            assert!(
                line.trim_end().ends_with("valid") && !line.contains("invalid"),
                "a signature is not valid"
            );
        }
        let ticket = report
            .lines()
            .find(|l| l.starts_with("  ticket"))
            .expect("ticket line");
        assert_eq!(
            ticket.contains("invalid"),
            !legit,
            "ticket signature state differs from ctrtool"
        );
        checked += 1;
    }
    assert!(checked >= 4, "expected at least four CIAs, found {checked}");
}
