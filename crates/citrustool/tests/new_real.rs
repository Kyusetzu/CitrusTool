//! Opt-in check of `citrustool new` on the owner's four test CIAs: the code `export-elf` writes
//! comes back through `new` with the same `code.bin` and code set, and the result builds and
//! verifies.
//!
//! ```text
//! CITRUSTOOL_DUMP_DIR="$HOME/.config/citrustool/dumps/<dump-folder>" \
//! CITRUSTOOL_CIA_DIR="$PWD/samples" \
//! cargo test --release -p citrustool --test new_real -- --ignored --nocapture
//! ```
//!
//! It prints only title IDs and times.

#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use citrus_core::formats::blz::{MAX_CODE, blz_decompress};
use citrus_core::formats::exheader::ExHeader;
use citrus_core::io::FileSource;
use citrus_core::keys::{ConsoleDump, KeyFileFormat, derive_keys, write_key_file};
use citrus_core::output::{WriteOptions, write_file_atomic};
use citrus_core::reader::CiaReader;

fn env_path(name: &str) -> PathBuf {
    match std::env::var_os(name) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => panic!("{name} is not set; see the documentation of tests/new_real.rs"),
    }
}

fn citrustool(config: &Path, args: &[&std::ffi::OsStr]) -> bool {
    std::process::Command::new(assert_cmd::cargo::cargo_bin("citrustool"))
        .env("CITRUSTOOL_CONFIG_DIR", config)
        .args(args)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

#[test]
#[ignore = "needs CITRUSTOOL_DUMP_DIR and CITRUSTOOL_CIA_DIR; run with --release -- --ignored"]
fn new_takes_back_the_exported_code_of_the_test_cias() {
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
        let started = Instant::now();
        let cia = CiaReader::open(FileSource::open(&path).unwrap()).unwrap();
        let title = format!("{:016X}", cia.tmd().title_id);
        let ncch = cia.ncch(&cia.contents()[0], &keys).unwrap();
        let original = ExHeader::parse(&ncch.exheader().unwrap().unwrap()).unwrap();
        let exefs = ncch.exefs().unwrap().unwrap();
        let range = exefs.header().find(".code").unwrap().data_range();
        let stored = exefs.read_range(range, MAX_CODE as u64).unwrap();
        let code = if original.is_code_compressed() {
            blz_decompress(&stored, MAX_CODE).unwrap()
        } else {
            stored
        };

        let work = temp.path().join(&title);
        fs::create_dir(&work).unwrap();
        let (elf, project, cxi) = (
            work.join("code.elf"),
            work.join("project"),
            work.join("new.cxi"),
        );
        assert!(
            citrustool(
                temp.path(),
                &[
                    "export-elf".as_ref(),
                    path.as_os_str(),
                    "-o".as_ref(),
                    elf.as_os_str()
                ]
            ),
            "{title}: export-elf"
        );
        assert!(
            citrustool(
                temp.path(),
                &[
                    "new".as_ref(),
                    elf.as_os_str(),
                    "-o".as_ref(),
                    project.as_os_str()
                ]
            ),
            "{title}: new"
        );
        let new_code = fs::read(project.join("0000/exefs/code.bin")).unwrap();
        let new_exheader =
            ExHeader::parse(&fs::read(project.join("0000/exheader.bin")).unwrap()).unwrap();
        assert_eq!(
            (
                new_exheader.text,
                new_exheader.rodata,
                new_exheader.data,
                new_exheader.bss_size
            ),
            (
                original.text,
                original.rodata,
                original.data,
                original.bss_size
            ),
            "{title}: code set"
        );
        assert_eq!(new_code.len(), code.len(), "{title}: code.bin length");
        assert!(new_code == code, "{title}: code.bin differs");
        assert!(
            citrustool(
                temp.path(),
                &[
                    "build".as_ref(),
                    project.as_os_str(),
                    "-o".as_ref(),
                    cxi.as_os_str()
                ]
            ),
            "{title}: build"
        );
        assert!(
            citrustool(temp.path(), &["verify".as_ref(), cxi.as_os_str()]),
            "{title}: verify"
        );
        println!(
            "{title}: code.bin {:#x} bytes back unchanged, built and verified in {:.1} s",
            code.len(),
            started.elapsed().as_secs_f64()
        );
        fs::remove_dir_all(&work).unwrap();
        checked += 1;
    }
    assert!(checked >= 4, "expected at least four CIAs, found {checked}");
}
