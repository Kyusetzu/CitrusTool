//! Opt-in check of game card images on the owner's cartridge dumps (`.3ds`, full and trimmed).
//!
//! Ignored by default. It needs the dump folder (for the keys), the folder holding the cartridge
//! dumps and a ctrtool binary built from a copy of `Project_CTR` (never inside the checkout):
//!
//! ```text
//! T=$(mktemp -d); cp -a Project_CTR "$T"
//! (cd "$T/Project_CTR/ctrtool" && make -j"$(nproc)" deps && make -j"$(nproc)" program)
//! CITRUSTOOL_DUMP_DIR="$HOME/.config/citrustool/dumps/<dump-folder>" \
//! CITRUSTOOL_CCI_DIR="$HOME/CitrusSamples/cci" \
//! CITRUSTOOL_CTRTOOL="$T/Project_CTR/ctrtool/bin/ctrtool" \
//! cargo test --release -p citrustool --test cci_real -- --ignored --nocapture
//! ```
//!
//! For every `*.3ds` it checks that each partition's `citrustool extract` output equals ctrtool's
//! (`-n <partition>`), that `citrustool build` gives the dump back byte for byte, that `verify`
//! passes, and that `build --as cia --no-crypto` gives a CIA that `verify` passes and ctrtool
//! reads. Only the `.3ds` files are read; the `-priv.bin`, `.sav` and `.txt` beside them are not.
//! ctrtool's output is discarded (it prints card key fields). Peak RSS of extract and build must
//! stay at or below 64 MiB. It needs about 6 GB of temporary space.

#![cfg(unix)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use citrus_core::io::{FileSource, ReadAt, copy_range};
use citrus_core::keys::{ConsoleDump, KeyFileFormat, derive_keys, write_key_file};
use citrus_core::output::{Cancel, WriteOptions, write_file_atomic};
use citrus_core::reader::CciReader;

const PEAK_RSS_LIMIT_KIB: i64 = 64 * 1024;

fn env_path(name: &str) -> PathBuf {
    match std::env::var_os(name) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => panic!("{name} is not set; see the documentation of tests/cci_real.rs"),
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

fn verify_output(file: &Path, keys: &Path, config: &Path) -> (bool, String) {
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
    (
        output.status.success(),
        String::from_utf8(output.stdout).unwrap(),
    )
}

#[test]
#[ignore = "needs CITRUSTOOL_DUMP_DIR, CITRUSTOOL_CCI_DIR and CITRUSTOOL_CTRTOOL; run with --release -- --ignored"]
fn cci_dumps_roundtrip_and_match_ctrtool() {
    let dump_dir = env_path("CITRUSTOOL_DUMP_DIR");
    let cci_dir = env_path("CITRUSTOOL_CCI_DIR");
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
    let mut dumps: Vec<PathBuf> = fs::read_dir(&cci_dir)
        .expect("CCI folder is readable")
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("3ds"))
        .collect();
    dumps.sort();
    for (n, dump) in dumps.iter().enumerate() {
        let label = format!("dump {n}");
        let ours = temp.path().join("ours");
        let rss = citrustool(
            &[
                "extract".as_ref(),
                dump,
                "-o".as_ref(),
                &ours,
                "--keys".as_ref(),
                &key_file,
            ],
            temp.path(),
            &format!("extract of {label}"),
        );
        peak = peak.max(rss);
        assert!(
            rss <= PEAK_RSS_LIMIT_KIB,
            "{label}: extract peak RSS {rss} KiB"
        );

        // every partition against ctrtool -n <index>
        let cci = CciReader::open(FileSource::open(dump).unwrap()).unwrap();
        for partition in cci.partitions() {
            let folder = format!("{:04x}", partition.index);
            let theirs = temp.path().join("ctrtool");
            fs::create_dir(&theirs).unwrap();
            let arg =
                |(name, file): (&str, &str)| format!("--{name}={}", theirs.join(file).display());
            let status = Command::new(&ctrtool)
                .arg("-q")
                .arg("-n")
                .arg(partition.index.to_string())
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
                .arg(dump)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap();
            assert!(
                status.success(),
                "{label}: ctrtool failed on partition {folder}"
            );
            for name in ["exheader.bin", "logo.bin", "plain.bin"] {
                let (a, b) = (ours.join(&folder).join(name), theirs.join(name));
                assert_eq!(
                    a.exists(),
                    b.exists(),
                    "{label} {folder}/{name}: in only one tree"
                );
                if b.exists() {
                    assert!(
                        sha256_file(&a) == sha256_file(&b),
                        "{label} {folder}/{name} differs from ctrtool"
                    );
                }
            }
            for sub in ["exefs", "romfs"] {
                let (a, b) = (tree(&ours.join(&folder).join(sub)), tree(&theirs.join(sub)));
                assert!(a == b, "{label} {folder}/{sub} differs from ctrtool");
            }
            fs::remove_dir_all(&theirs).unwrap();
        }

        // build gives the dump back
        let rebuilt = temp.path().join("rebuilt.3ds");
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
            &format!("build of {label}"),
        );
        peak = peak.max(rss);
        assert!(
            rss <= PEAK_RSS_LIMIT_KIB,
            "{label}: build peak RSS {rss} KiB"
        );
        assert!(
            sha256_file(&rebuilt) == sha256_file(dump),
            "{label}: the rebuilt CCI differs"
        );
        fs::remove_file(&rebuilt).unwrap();

        // verify the dump
        let (ok, report) = verify_output(dump, &key_file, temp.path());
        assert!(
            ok && report.contains("result: ok"),
            "{label}: verify failed"
        );
        let ncsd = report
            .lines()
            .find(|line| line.trim_start().starts_with("NCSD header"))
            .map(|line| {
                line.split_whitespace()
                    .skip(2)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        eprintln!("{label}: NCSD header signature {ncsd}");

        // the project as an installable CIA
        let cia = temp.path().join("converted.cia");
        let rss = citrustool(
            &[
                "build".as_ref(),
                &ours,
                "-o".as_ref(),
                &cia,
                "--as".as_ref(),
                "cia".as_ref(),
                "--no-crypto".as_ref(),
                "--keys".as_ref(),
                &key_file,
            ],
            temp.path(),
            &format!("build --as cia of {label}"),
        );
        peak = peak.max(rss);
        assert!(
            rss <= PEAK_RSS_LIMIT_KIB,
            "{label}: build --as cia peak RSS {rss} KiB"
        );
        let (ok, report) = verify_output(&cia, &key_file, temp.path());
        assert!(
            ok && report.contains("result: ok"),
            "{label}: verify of the CIA failed"
        );
        let status = Command::new(&ctrtool)
            .arg("-q")
            .arg(&cia)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(
            status.success(),
            "{label}: ctrtool cannot read the converted CIA"
        );
        fs::remove_file(&cia).unwrap();
        fs::remove_dir_all(&ours).unwrap();
        checked += 1;
    }
    eprintln!(
        "checked {checked} CCI dumps in {:.0?}; peak RSS of extract/build: {peak} KiB",
        started.elapsed()
    );
    assert!(checked >= 1, "no .3ds file in CITRUSTOOL_CCI_DIR");
}
