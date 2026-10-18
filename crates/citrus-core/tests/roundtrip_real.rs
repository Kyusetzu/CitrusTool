//! Opt-in check of the central M3 guarantee on the owner's four test CIAs: extract, then build,
//! gives the source back byte for byte.
//!
//! ```text
//! CITRUSTOOL_DUMP_DIR="$HOME/.config/citrustool/dumps/<dump-folder>" \
//! CITRUSTOOL_CIA_DIR="$PWD/samples" \
//! cargo test --release -p citrus-core --test roundtrip_real -- --ignored
//! ```
//!
//! Needs about 2 GB of temporary space; every project and rebuilt file is deleted after its CIA.

use std::fs;
use std::path::PathBuf;

use citrus_core::build::build_cia;
use citrus_core::extract::extract_cia;
use citrus_core::io::{FileSource, ReadAt, sha256_range};
use citrus_core::keys::{ConsoleDump, derive_keys};
use citrus_core::output::Cancel;
use citrus_core::project::LoadedProject;
use citrus_core::reader::CiaReader;

fn env_path(name: &str) -> PathBuf {
    match std::env::var_os(name) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => panic!("{name} is not set; see the documentation of tests/roundtrip_real.rs"),
    }
}

#[test]
#[ignore = "needs CITRUSTOOL_DUMP_DIR and CITRUSTOOL_CIA_DIR; run with --release -- --ignored"]
fn extract_then_build_gives_the_source_back() {
    let (dump_dir, cia_dir) = (
        env_path("CITRUSTOOL_DUMP_DIR"),
        env_path("CITRUSTOOL_CIA_DIR"),
    );
    let keys = derive_keys(&ConsoleDump::load(&dump_dir).expect("the dump folder loads"))
        .expect("keys derive from the dump");
    let cancel = Cancel::default();
    let temp = tempfile::tempdir().unwrap();
    let mut checked = 0;
    for entry in fs::read_dir(&cia_dir).expect("CIA folder is readable") {
        let path = entry.unwrap().path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("cia") {
            continue;
        }
        let (project, rebuilt) = (temp.path().join("project"), temp.path().join("rebuilt.cia"));
        let cia = CiaReader::open(FileSource::open(&path).unwrap()).unwrap();
        let title = format!("{:016X}", cia.tmd().title_id);
        extract_cia(
            &cia,
            &keys,
            "source.cia",
            &project,
            &[&path],
            false,
            &cancel,
        )
        .unwrap_or_else(|err| panic!("{title}: extract: {err}"));
        let loaded = LoadedProject::load(&project, &cancel)
            .unwrap_or_else(|err| panic!("{title}: load: {err}"));
        let summary = build_cia(&loaded, &keys, &rebuilt, &[&path], false, &cancel)
            .unwrap_or_else(|err| panic!("{title}: build: {err}"));
        assert!(summary.identical, "{title}: not identical");
        let (source, output) = (
            FileSource::open(&path).unwrap(),
            FileSource::open(&rebuilt).unwrap(),
        );
        assert!(
            sha256_range(&source, 0, source.len(), "source").unwrap()
                == sha256_range(&output, 0, output.len(), "rebuilt").unwrap(),
            "{title}: SHA-256 differs"
        );
        fs::remove_dir_all(&project).unwrap();
        fs::remove_file(&rebuilt).unwrap();
        checked += 1;
    }
    assert!(checked >= 4, "expected at least four CIAs, found {checked}");
}

#[test]
#[ignore = "needs CITRUSTOOL_DUMP_DIR and CITRUSTOOL_CIA_DIR; run with --release -- --ignored"]
fn rebuilt_romfs_meta_equals_the_original() {
    use citrus_core::formats::romfs_write::{RomFsInput, build_romfs_meta};
    let (dump_dir, cia_dir) = (
        env_path("CITRUSTOOL_DUMP_DIR"),
        env_path("CITRUSTOOL_CIA_DIR"),
    );
    let keys = derive_keys(&ConsoleDump::load(&dump_dir).expect("the dump folder loads"))
        .expect("keys derive from the dump");
    let cancel = Cancel::default();
    let temp = tempfile::tempdir().unwrap();
    let mut checked = 0;
    for entry in fs::read_dir(&cia_dir).expect("CIA folder is readable") {
        let path = entry.unwrap().path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("cia") {
            continue;
        }
        let project = temp.path().join("project");
        let cia = CiaReader::open(FileSource::open(&path).unwrap()).unwrap();
        let title = format!("{:016X}", cia.tmd().title_id);
        extract_cia(
            &cia,
            &keys,
            "source.cia",
            &project,
            &[&path],
            false,
            &cancel,
        )
        .unwrap_or_else(|err| panic!("{title}: extract: {err}"));
        let loaded = LoadedProject::load(&project, &cancel).unwrap();
        for (content, index) in loaded.manifest.content.iter().zip(&loaded.romfs) {
            let (Some(index), Some(part)) = (index, &content.ncch.romfs) else {
                continue;
            };
            let input = RomFsInput {
                dirs: index
                    .dirs
                    .iter()
                    .filter(|d| !d.is_empty())
                    .cloned()
                    .collect(),
                files: index
                    .files
                    .iter()
                    .map(|f| (f.path.clone(), f.size))
                    .collect(),
            };
            let meta = build_romfs_meta(&input)
                .unwrap_or_else(|err| panic!("{title} {}: build: {err}", content.folder));
            let original = fs::read(project.join(&part.meta.file)).unwrap();
            assert!(
                meta.bytes == original,
                "{title} {}: metadata differs ({} vs {} bytes)",
                content.folder,
                meta.bytes.len(),
                original.len()
            );
            let offsets: Vec<(&str, u64)> = meta
                .files
                .iter()
                .map(|f| (f.path.as_str(), f.data_offset))
                .collect();
            let expected: Vec<(&str, u64)> = index
                .files
                .iter()
                .map(|f| (f.path.as_str(), f.data_offset))
                .collect();
            assert!(
                offsets == expected,
                "{title} {}: data offsets differ",
                content.folder
            );
            checked += 1;
        }
        fs::remove_dir_all(&project).unwrap();
    }
    assert!(
        checked >= 4,
        "expected RomFS in at least four contents, found {checked}"
    );
}
