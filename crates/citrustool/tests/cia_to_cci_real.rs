//! Opt-in check of CIA → CCI (`build --as cci`) on the owner's cartridge dump and the test CIAs.
//!
//! Ignored by default:
//!
//! ```text
//! T=$(mktemp -d); cp -a Project_CTR "$T"
//! (cd "$T/Project_CTR/ctrtool" && make -j"$(nproc)" deps && make -j"$(nproc)" program)
//! CITRUSTOOL_DUMP_DIR="$HOME/.config/citrustool/dumps/<dump-folder>" \
//! CITRUSTOOL_CIA_DIR="$PWD/samples" \
//! CITRUSTOOL_CCI_DIR="$HOME/CitrusSamples/cci" \
//! CITRUSTOOL_CTRTOOL="$T/Project_CTR/ctrtool/bin/ctrtool" \
//! cargo test --release -p citrustool --test cia_to_cci_real -- --ignored --nocapture
//! ```
//!
//! The cartridge's trimmed dump goes CCI → CIA → CCI. The header fields makerom's card rules
//! derive and the partitions 0 and 1 must come back as on the card. Only header offsets that
//! differ are printed, never their bytes. Each base-game test CIA is built as an unencrypted CCI
//! that `verify` passes and ctrtool reads; the update CIAs are refused. Needs about 8 GB of
//! temporary space.

#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use citrus_core::formats::ncsd::NcsdHeader;
use citrus_core::io::{FileSource, ReadAt, copy_range};
use citrus_core::keys::{ConsoleDump, KeyFileFormat, derive_keys, write_key_file};
use citrus_core::output::{Cancel, WriteOptions, write_file_atomic};

const PEAK_RSS_LIMIT_KIB: i64 = 64 * 1024;

fn env_path(name: &str) -> PathBuf {
    match std::env::var_os(name) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => panic!("{name} is not set; see the documentation of tests/cia_to_cci_real.rs"),
    }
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

/// SHA-256 of `len` bytes at `offset` of the file at `path`.
fn sha256_range(path: &Path, offset: u64, len: u64) -> String {
    let source = FileSource::open(path).unwrap();
    let hash = copy_range(
        &source,
        offset,
        len,
        &mut std::io::sink(),
        &Cancel::default(),
    )
    .unwrap();
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

fn header(path: &Path) -> Vec<u8> {
    let source = FileSource::open(path).unwrap();
    let mut header = vec![0u8; 0x4000];
    source.read_exact_at(0, &mut header).unwrap();
    header
}

fn verify(file: &Path, keys: &Path, config: &Path) -> (bool, String) {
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
#[ignore = "needs CITRUSTOOL_DUMP_DIR, CITRUSTOOL_CIA_DIR, CITRUSTOOL_CCI_DIR and CITRUSTOOL_CTRTOOL; run with --release -- --ignored"]
fn cia_to_cci_matches_the_cartridge_and_ctrtool() {
    let dump_dir = env_path("CITRUSTOOL_DUMP_DIR");
    let cia_dir = env_path("CITRUSTOOL_CIA_DIR");
    let cci_dir = env_path("CITRUSTOOL_CCI_DIR");
    let ctrtool = env_path("CITRUSTOOL_CTRTOOL");
    let keys = derive_keys(&ConsoleDump::load(&dump_dir).expect("the dump folder loads"))
        .expect("keys derive from the dump");
    let temp = tempfile::tempdir().unwrap();
    let t = temp.path();
    let key_file = t.join("keys.txt");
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
    let mut peak = 0;
    let mut run = |args: &[&Path], what: &str| {
        let rss = citrustool(args, t, what);
        assert!(rss <= PEAK_RSS_LIMIT_KIB, "{what}: peak RSS {rss} KiB");
        peak = peak.max(rss);
    };
    let started = std::time::Instant::now();
    let k = key_file.as_path();

    // 1. the cartridge: CCI -> CIA -> CCI
    let dump = fs::read_dir(&cci_dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.to_string_lossy().ends_with(".trim.3ds"))
        .expect("a .trim.3ds in CITRUSTOOL_CCI_DIR");
    let (p1, cia, p2, back) = (
        t.join("p1"),
        t.join("card.cia"),
        t.join("p2"),
        t.join("back.cci"),
    );
    run(
        &[
            "extract".as_ref(),
            &dump,
            "-o".as_ref(),
            &p1,
            "--keys".as_ref(),
            k,
        ],
        "extract of the dump",
    );
    run(
        &[
            "build".as_ref(),
            &p1,
            "-o".as_ref(),
            &cia,
            "--as".as_ref(),
            "cia".as_ref(),
            "--keys".as_ref(),
            k,
        ],
        "build --as cia",
    );
    fs::remove_dir_all(&p1).unwrap();
    run(
        &[
            "extract".as_ref(),
            &cia,
            "-o".as_ref(),
            &p2,
            "--keys".as_ref(),
            k,
        ],
        "extract of the CIA",
    );
    fs::remove_file(&cia).unwrap();
    run(
        &[
            "build".as_ref(),
            &p2,
            "-o".as_ref(),
            &back,
            "--as".as_ref(),
            "cci".as_ref(),
            "--keys".as_ref(),
            k,
        ],
        "build --as cci",
    );
    fs::remove_dir_all(&p2).unwrap();
    let (original, rebuilt) = (header(&dump), header(&back));
    let (a, b) = (
        NcsdHeader::parse(&original).unwrap(),
        NcsdHeader::parse(&rebuilt).unwrap(),
    );
    assert_eq!(b.media_id, a.media_id, "media ID");
    assert_eq!(b.media_type, a.media_type, "media type");
    assert_eq!(b.media_size(), a.media_size(), "media size");
    assert_eq!(b.writable_region, a.writable_region, "writable region");
    for i in 0..2 {
        assert_eq!(b.partitions[i], a.partitions[i], "partition {i}");
        assert_eq!(b.partition_ids[i], a.partition_ids[i], "partition ID {i}");
        let p = a.partitions[i].unwrap();
        assert!(
            sha256_range(&back, p.offset, p.size) == sha256_range(&dump, p.offset, p.size),
            "partition {i} bytes"
        );
    }
    assert!(b.partitions[7].is_none(), "partition 7 must be gone");
    assert_eq!(
        b.used_end(),
        a.partitions[1].map(|p| p.offset + p.size).unwrap()
    );
    let (ok, report) = verify(&back, k, t);
    assert!(
        ok && report.contains("result: ok"),
        "verify of the rebuilt CCI"
    );
    assert!(
        report
            .lines()
            .any(|l| l.contains("initial data") && l.contains("good")),
        "initial data"
    );
    // header offsets that differ, outside the signature, initial data, partition 7 and the used size
    let skip = |at: usize| {
        at < 0x100
            || (0x1000..0x1100).contains(&at)
            || (0x158..0x160).contains(&at)
            || (0x1C8..0x1D0).contains(&at)
            || (0x300..0x308).contains(&at)
    };
    let differing: Vec<String> = (0..0x4000)
        .filter(|&at| !skip(at) && original[at] != rebuilt[at])
        .map(|at| format!("{at:#x}"))
        .collect();
    eprintln!("cartridge round trip: header bytes differing elsewhere: {differing:?}");
    fs::remove_file(&back).unwrap();

    // 2. the test CIAs
    let mut cias: Vec<PathBuf> = fs::read_dir(&cia_dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("cia"))
        .collect();
    cias.sort();
    let (mut built, mut refused) = (0, 0);
    for (n, cia) in cias.iter().enumerate() {
        let name = cia.file_name().unwrap().to_string_lossy().into_owned();
        let project = t.join("project");
        run(
            &[
                "extract".as_ref(),
                cia,
                "-o".as_ref(),
                &project,
                "--keys".as_ref(),
                k,
            ],
            &format!("extract of CIA {n}"),
        );
        let out = t.join("x.cci");
        if name.starts_with("0004000E") {
            let output = Command::new(assert_cmd::cargo::cargo_bin("citrustool"))
                .env("CITRUSTOOL_CONFIG_DIR", t)
                .args([
                    "build".as_ref(),
                    project.as_os_str(),
                    "-o".as_ref(),
                    out.as_os_str(),
                    "--as".as_ref(),
                    "cci".as_ref(),
                    "--keys".as_ref(),
                    k.as_os_str(),
                ])
                .output()
                .unwrap();
            assert!(
                !output.status.success()
                    && String::from_utf8_lossy(&output.stderr).contains("update"),
                "CIA {n}: an update must be refused"
            );
            assert!(!out.exists());
            refused += 1;
        } else {
            run(
                &[
                    "build".as_ref(),
                    &project,
                    "-o".as_ref(),
                    &out,
                    "--as".as_ref(),
                    "cci".as_ref(),
                    "--no-crypto".as_ref(),
                    "--keys".as_ref(),
                    k,
                ],
                &format!("build --as cci of CIA {n}"),
            );
            let (ok, report) = verify(&out, k, t);
            assert!(
                ok && report.contains("result: ok"),
                "CIA {n}: verify of the CCI"
            );
            let status = Command::new(&ctrtool)
                .args(["-q", "-n", "0"])
                .arg(format!("--exheader={}", t.join("exheader.bin").display()))
                .arg(&out)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap();
            assert!(status.success(), "CIA {n}: ctrtool cannot read the CCI");
            fs::remove_file(&out).unwrap();
            built += 1;
        }
        fs::remove_dir_all(&project).unwrap();
    }
    eprintln!(
        "built {built} CCIs, refused {refused} updates, cartridge round trip ok in {:.0?}; peak RSS {peak} KiB",
        started.elapsed()
    );
    assert_eq!((built, refused), (2, 2));
}
