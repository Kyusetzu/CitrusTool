//! Opt-in check of `citrustool export-elf` on the owner's four test CIAs.
//!
//! ```text
//! CITRUSTOOL_DUMP_DIR="$HOME/.config/citrustool/dumps/<dump-folder>" \
//! CITRUSTOOL_CIA_DIR="$PWD/samples" \
//! cargo test --release -p citrustool --test elf_real -- --ignored
//! ```

#![cfg(unix)]

use std::fs;
use std::path::PathBuf;

use citrus_core::formats::exheader::ExHeader;
use citrus_core::io::FileSource;
use citrus_core::keys::{ConsoleDump, KeyFileFormat, derive_keys, write_key_file};
use citrus_core::output::{WriteOptions, write_file_atomic};
use citrus_core::reader::CiaReader;

fn env_path(name: &str) -> PathBuf {
    match std::env::var_os(name) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => panic!("{name} is not set; see the documentation of tests/elf_real.rs"),
    }
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

#[test]
#[ignore = "needs CITRUSTOOL_DUMP_DIR and CITRUSTOOL_CIA_DIR; run with --release -- --ignored"]
fn elf_matches_the_code_set_on_the_test_cias() {
    let keys = derive_keys(
        &ConsoleDump::load(&env_path("CITRUSTOOL_DUMP_DIR")).expect("the dump folder loads"),
    )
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
    for entry in fs::read_dir(env_path("CITRUSTOOL_CIA_DIR")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("cia") {
            continue;
        }
        let cia = CiaReader::open(FileSource::open(&path).unwrap()).unwrap();
        let ncch = cia.ncch(&cia.contents()[0], &keys).unwrap();
        let exheader = ExHeader::parse(&ncch.exheader().unwrap().unwrap()).unwrap();
        let title = format!("{:016X}", cia.tmd().title_id);
        let out = temp.path().join("code.elf");
        let status = std::process::Command::new(assert_cmd::cargo::cargo_bin("citrustool"))
            .env("CITRUSTOOL_CONFIG_DIR", temp.path())
            .args([
                "export-elf".as_ref(),
                path.as_os_str(),
                "-o".as_ref(),
                out.as_os_str(),
                "--force".as_ref(),
            ])
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "{title}: export-elf failed");
        let elf = fs::read(&out).unwrap();
        assert_eq!(u16::from_le_bytes([elf[0x12], elf[0x13]]), 40, "{title}");
        assert_eq!(u32_at(&elf, 0x18), 0x100000, "{title}: entry");
        let phoff = u32_at(&elf, 0x1C) as usize;
        let vaddrs: Vec<u32> = (0..3).map(|i| u32_at(&elf, phoff + 32 * i + 8)).collect();
        assert_eq!(
            vaddrs,
            [
                exheader.text.address,
                exheader.rodata.address,
                exheader.data.address
            ],
            "{title}: segment addresses"
        );
        let code_pages =
            u64::from(exheader.text.pages + exheader.rodata.pages + exheader.data.pages);
        assert!(
            elf.len() as u64 >= 0x1000 + code_pages * 0x1000,
            "{title}: size"
        );
        println!(
            "{title}: text {:#x} rodata {:#x} data {:#x}, {} bytes",
            vaddrs[0],
            vaddrs[1],
            vaddrs[2],
            elf.len()
        );
        checked += 1;
    }
    assert!(checked >= 4, "expected at least four CIAs, found {checked}");
}
