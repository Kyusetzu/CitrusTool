//! Opt-in check of a standalone NCCH on Nintendo's own NCCHs: every content of the owner's four
//! test CIAs, without the CIA's CBC layer (still NCCH-encrypted as Nintendo made it).
//!
//! Ignored by default. It needs the dump folder (for the keys), the folder of the CIAs and a
//! ctrtool binary built from a copy of `Project_CTR` (never inside the checkout):
//!
//! ```text
//! T=$(mktemp -d); cp -a Project_CTR "$T"
//! (cd "$T/Project_CTR/ctrtool" && make -j"$(nproc)" deps && make -j"$(nproc)" program)
//! CITRUSTOOL_DUMP_DIR="$HOME/.config/citrustool/dumps/<dump-folder>" \
//! CITRUSTOOL_CIA_DIR="$PWD/samples" \
//! CITRUSTOOL_CTRTOOL="$T/Project_CTR/ctrtool/bin/ctrtool" \
//! cargo test --release -p citrustool --test ncch_real -- --ignored
//! ```
//!
//! For each content it checks that `citrustool extract` of the NCCH file equals ctrtool's output on
//! the same file, that `citrustool build` gives the file back byte for byte, and that
//! `citrustool verify` passes with the same signature states as the content inside its CIA. The
//! peak RSS of extract and build must stay at or below 64 MiB. ctrtool's output is discarded, and
//! every message names only relative paths. It needs about 4 GB of temporary space.

#![cfg(unix)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use citrus_core::io::{FileSource, ReadAt, copy_range};
use citrus_core::keys::{ConsoleDump, KeyFileFormat, derive_keys, write_key_file};
use citrus_core::output::{Cancel, WriteOptions, write_file_atomic};
use citrus_core::reader::CiaReader;

const PEAK_RSS_LIMIT_KIB: i64 = 64 * 1024;

fn env_path(name: &str) -> PathBuf {
    match std::env::var_os(name) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => panic!("{name} is not set; see the documentation of tests/ncch_real.rs"),
    }
}

/// Relative path → SHA-256 for files, and `<dir>/` for directories, below `root`.
fn tree(root: &Path) -> BTreeMap<String, String> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if path.is_dir() {
                out.insert(format!("{rel}/"), String::new());
                walk(root, &path, out);
            } else {
                out.insert(rel, sha256_file(&path));
            }
        }
    }
    let mut out = BTreeMap::new();
    if root.exists() {
        walk(root, root, &mut out);
    }
    out
}

fn sha256_file(path: &Path) -> String {
    let source = FileSource::open(path).unwrap();
    let hash = copy_range(
        &source,
        0,
        source.len(),
        &mut std::io::sink(),
        &Cancel::default(),
    )
    .unwrap();
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

/// Runs citrustool with `args`, requires success and returns its peak RSS in KiB.
// The child is reaped with `libc::wait4` (which also yields its rusage), not `Child::wait`.
#[allow(clippy::zombie_processes)]
fn citrustool(args: &[&Path], config: &Path, what: &str) -> i64 {
    let child = Command::new(assert_cmd::cargo::cargo_bin("citrustool"))
        .env("CITRUSTOOL_CONFIG_DIR", config)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let mut status = 0;
    // SAFETY: an all-zero rusage is valid; wait4 fills it for the child we spawned.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: waits for and reaps exactly that child; `child` is not waited on again.
    let pid = unsafe { libc::wait4(child.id() as libc::pid_t, &mut status, 0, &mut usage) };
    assert_eq!(pid, child.id() as libc::pid_t);
    assert!(
        libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0,
        "citrustool {what} failed"
    );
    usage.ru_maxrss
}

/// The signature lines of a `verify` report, whitespace collapsed, for objects starting with
/// `prefix` (with the prefix removed).
fn signatures(report: &str, prefix: &str) -> Vec<String> {
    report
        .lines()
        .skip_while(|line| *line != "Signatures")
        .skip(1)
        .take_while(|line| line.starts_with("  "))
        .filter_map(|line| line.trim_start().strip_prefix(prefix))
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

fn verify_output(file: &Path, keys: &Path, config: &Path) -> String {
    let output = Command::new(assert_cmd::cargo::cargo_bin("citrustool"))
        .env("CITRUSTOOL_CONFIG_DIR", config)
        .args([
            "verify".as_ref(),
            file.as_os_str(),
            "--keys".as_ref(),
            keys.as_os_str(),
        ])
        .output()
        .unwrap();
    String::from_utf8(output.stdout).unwrap()
}

#[test]
#[ignore = "needs CITRUSTOOL_DUMP_DIR, CITRUSTOOL_CIA_DIR and CITRUSTOOL_CTRTOOL; run with --release -- --ignored"]
fn standalone_ncchs_roundtrip_and_match_ctrtool() {
    let dump_dir = env_path("CITRUSTOOL_DUMP_DIR");
    let cia_dir = env_path("CITRUSTOOL_CIA_DIR");
    let ctrtool = env_path("CITRUSTOOL_CTRTOOL");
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
    let mut peak = 0;
    let started = std::time::Instant::now();
    for entry in fs::read_dir(&cia_dir).expect("CIA folder is readable") {
        let cia_path = entry.unwrap().path();
        if cia_path.extension().and_then(|ext| ext.to_str()) != Some("cia") {
            continue;
        }
        let cia_report = verify_output(&cia_path, &key_file, temp.path());
        let cia = CiaReader::open(FileSource::open(&cia_path).unwrap()).unwrap();
        for content in cia.contents() {
            let folder = format!("{:04x}", content.chunk.index);
            let reader = cia.content_reader(content, &keys).unwrap();
            let ncch = temp.path().join(format!("{folder}.ncch"));
            write_file_atomic(
                &ncch,
                &[],
                WriteOptions {
                    force: false,
                    private: true,
                },
                |out| copy_range(&reader, 0, reader.len(), out, &Cancel::default()).map(|_| ()),
            )
            .unwrap();

            // extract vs ctrtool
            let ours = temp.path().join("ours");
            let rss = citrustool(
                &[
                    "extract".as_ref(),
                    &ncch,
                    "-o".as_ref(),
                    &ours,
                    "--keys".as_ref(),
                    &key_file,
                ],
                temp.path(),
                &format!("extract of content {folder}"),
            );
            peak = peak.max(rss);
            assert!(rss <= PEAK_RSS_LIMIT_KIB, "extract peak RSS {rss} KiB");
            let theirs = temp.path().join("ctrtool");
            fs::create_dir(&theirs).unwrap();
            let arg =
                |(name, file): (&str, &str)| format!("--{name}={}", theirs.join(file).display());
            let status = Command::new(&ctrtool)
                .arg("-q")
                .args(
                    [
                        ("exheader", "exheader.bin"),
                        ("logo", "logo.bin"),
                        ("plainrgn", "plain.bin"),
                        ("exefsdir", "exefs"),
                        ("romfsdir", "romfs"),
                    ]
                    .map(arg),
                )
                .arg(&ncch)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap();
            assert!(status.success(), "ctrtool failed on content {folder}");
            for name in ["exheader.bin", "logo.bin", "plain.bin"] {
                let (a, b) = (ours.join("0000").join(name), theirs.join(name));
                assert_eq!(a.exists(), b.exists(), "{folder}/{name}: in only one tree");
                if b.exists() {
                    assert!(
                        sha256_file(&a) == sha256_file(&b),
                        "{folder}/{name} differs from ctrtool"
                    );
                }
            }
            for sub in ["exefs", "romfs"] {
                let (a, b) = (tree(&ours.join("0000").join(sub)), tree(&theirs.join(sub)));
                assert!(a == b, "{folder}/{sub} differs from ctrtool");
            }
            fs::remove_dir_all(&theirs).unwrap();

            // build gives the file back
            let rebuilt = temp.path().join("rebuilt.ncch");
            let rss = citrustool(
                &[
                    "build".as_ref(),
                    &ours,
                    "-o".as_ref(),
                    &rebuilt,
                    "--keys".as_ref(),
                    &key_file,
                ],
                temp.path(),
                &format!("build of content {folder}"),
            );
            peak = peak.max(rss);
            assert!(rss <= PEAK_RSS_LIMIT_KIB, "build peak RSS {rss} KiB");
            assert!(
                sha256_file(&rebuilt) == sha256_file(&ncch),
                "content {folder}: the rebuilt NCCH differs"
            );
            fs::remove_file(&rebuilt).unwrap();
            fs::remove_dir_all(&ours).unwrap();

            // verify passes with the CIA's signature states
            let report = verify_output(&ncch, &key_file, temp.path());
            assert!(
                report.contains("result: ok"),
                "content {folder}: verify failed"
            );
            let expected = signatures(&cia_report, &format!("content {folder} "));
            assert!(
                !expected.is_empty(),
                "content {folder}: no CIA signature lines"
            );
            assert_eq!(
                signatures(&report, ""),
                expected,
                "content {folder}: signature states differ from the CIA's"
            );
            fs::remove_file(&ncch).unwrap();
            checked += 1;
        }
    }
    eprintln!(
        "checked {checked} NCCHs in {:.0?}; peak RSS of extract/build: {peak} KiB",
        started.elapsed()
    );
    assert!(
        checked >= 7,
        "expected the 7 contents of the four test CIAs, checked {checked}"
    );
}
