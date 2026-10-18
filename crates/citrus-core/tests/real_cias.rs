//! Opt-in check of the read path against the owner's four test CIAs.
//!
//! Ignored by default. Run it with the dump folder (for the keys) and the folder of the CIAs;
//! a missing variable fails the test and names it:
//!
//! ```text
//! CITRUSTOOL_DUMP_DIR="$HOME/.config/citrustool/dumps/<dump-folder>" \
//! CITRUSTOOL_CIA_DIR="$PWD/samples" \
//! cargo test --release -p citrus-core --test real_cias -- --ignored
//! ```
//!
//! Every content is hashed in full (about 1.5 GB), hence `--release`. Nothing key-bearing is
//! printed: hash comparisons use fixed failure messages.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use citrus_core::formats::exheader::ExHeader;
use citrus_core::io::FileSource;
use citrus_core::keys::{ConsoleDump, KeySet, derive_keys};
use citrus_core::reader::{CheckOutcome, CiaReader, check_ncch};

struct ContentFact {
    index: u16,
    id: u32,
    size: u64,
    format_version: u16,
    method: u8,
    partition_id: u64,
    exefs: &'static [&'static str],
    compressed: Option<bool>,
}

struct TitleFact {
    title_id: u64,
    meta: bool,
    contents: &'static [ContentFact],
}

const CXI: [&str; 3] = [".code", "banner", "icon"];
const UPDATE_CXI: [&str; 2] = [".code", "icon"];

const fn cfa(index: u16, id: u32, size: u64, partition_id: u64) -> ContentFact {
    ContentFact {
        index,
        id,
        size,
        format_version: 0,
        method: 0x00,
        partition_id,
        exefs: &[],
        compressed: None,
    }
}

const fn cxi(
    id: u32,
    size: u64,
    partition_id: u64,
    exefs: &'static [&'static str],
    compressed: bool,
) -> ContentFact {
    ContentFact {
        index: 0,
        id,
        size,
        format_version: 2,
        method: 0x01,
        partition_id,
        exefs,
        compressed: Some(compressed),
    }
}

/// Observed with ctrtool during the M2 research (2026-10-16).
const EXPECTED: [TitleFact; 4] = [
    TitleFact {
        title_id: 0x0004_0000_0008_C400,
        meta: false,
        contents: &[
            cxi(2, 0x1A10_B000, 0x0004_0000_0008_C400, &CXI, true),
            cfa(1, 1, 0x24_1000, 0x0005_0000_0008_C400),
        ],
    },
    TitleFact {
        title_id: 0x0004_0000_0019_8F00,
        meta: false,
        contents: &[
            cxi(0, 0x3A2F_3000, 0x0004_0000_0019_8F00, &CXI, false),
            cfa(1, 1, 0x44_C000, 0x0005_0000_0019_8F00),
        ],
    },
    TitleFact {
        title_id: 0x0004_000E_0008_C400,
        meta: true,
        contents: &[
            cxi(2, 0x29A_0000, 0x0004_000E_0008_C400, &UPDATE_CXI, true),
            cfa(1, 3, 0x23_B000, 0x0004_0000_0FF3_FF00),
        ],
    },
    TitleFact {
        title_id: 0x0004_000E_0019_8F00,
        meta: true,
        contents: &[cxi(0, 0xEB_4000, 0x0004_000E_0019_8F00, &UPDATE_CXI, false)],
    },
];

fn env_path(name: &str) -> PathBuf {
    match std::env::var_os(name) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => panic!("{name} is not set; see the documentation of tests/real_cias.rs"),
    }
}

fn check_cia(cia: &CiaReader<FileSource>, keys: &KeySet) {
    let title_id = cia.tmd().title_id;
    let expected = EXPECTED
        .iter()
        .find(|fact| fact.title_id == title_id)
        .unwrap_or_else(|| panic!("{title_id:016X} is not one of the four test titles"));
    assert_eq!(cia.meta().is_some(), expected.meta, "{title_id:016X}: meta");
    assert_eq!(
        cia.contents().len(),
        expected.contents.len(),
        "{title_id:016X}: content count"
    );
    for (content, fact) in cia.contents().iter().zip(expected.contents) {
        let at = format!("{title_id:016X} content {}", content.chunk.index);
        assert_eq!(
            (content.chunk.index, content.chunk.id, content.chunk.size),
            (fact.index, fact.id, fact.size),
            "{at}: TMD record"
        );
        assert!(
            cia.content_hash(content, keys).expect("content reads") == content.chunk.hash,
            "{at}: TMD hash"
        );
        let ncch = cia
            .ncch(content, keys)
            .unwrap_or_else(|err| panic!("{at}: {err}"));
        let header = ncch.header();
        assert_eq!(
            (header.format_version, header.flags[3], header.partition_id),
            (fact.format_version, fact.method, fact.partition_id),
            "{at}: NCCH header"
        );
        for check in check_ncch(&ncch).unwrap_or_else(|err| panic!("{at}: {err}")) {
            assert_eq!(check.outcome, CheckOutcome::Good, "{at}: {}", check.region);
        }
        let names: Vec<String> = match ncch.exefs().unwrap_or_else(|err| panic!("{at}: {err}")) {
            Some(exefs) => exefs
                .header()
                .entries
                .iter()
                .map(|e| e.name.clone())
                .collect(),
            None => vec![],
        };
        assert_eq!(names, fact.exefs, "{at}: ExeFS files");
        let compressed = ncch
            .exheader()
            .unwrap_or_else(|err| panic!("{at}: {err}"))
            .map(|bytes| {
                ExHeader::parse(&bytes)
                    .expect("ExHeader parses")
                    .is_code_compressed()
            });
        assert_eq!(compressed, fact.compressed, "{at}: code compression");
    }
}

#[test]
#[ignore = "needs CITRUSTOOL_DUMP_DIR and CITRUSTOOL_CIA_DIR; run with --release -- --ignored"]
fn the_four_test_cias_read_with_every_hash_good() {
    let (dump_dir, cia_dir) = (
        env_path("CITRUSTOOL_DUMP_DIR"),
        env_path("CITRUSTOOL_CIA_DIR"),
    );
    let keys = derive_keys(&ConsoleDump::load(&dump_dir).expect("the dump folder loads"))
        .expect("keys derive from the dump");
    let mut seen = BTreeSet::new();
    for entry in fs::read_dir(&cia_dir).expect("CIA folder is readable") {
        let path = entry.unwrap().path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("cia") {
            continue;
        }
        let cia = CiaReader::open(FileSource::open(&path).expect("CIA opens"))
            .unwrap_or_else(|err| panic!("{}: {err}", path.display()));
        check_cia(&cia, &keys);
        seen.insert(cia.tmd().title_id);
    }
    for fact in &EXPECTED {
        assert!(
            seen.contains(&fact.title_id),
            "{:016X} is missing from the folder",
            fact.title_id
        );
    }
}
