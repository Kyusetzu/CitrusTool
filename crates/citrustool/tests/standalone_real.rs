//! Opt-in check of the standalone file kinds on real files: the owner's NATIVE_FIRM title, its
//! TMD, ACNL's CRR, the ExeFS/RomFS images and code of the four test CIAs, and their tickets and
//! certificate chains.
//!
//! Ignored by default. It needs the dump folder (for the keys), the folder of the CIAs, the folder
//! of the NATIVE_FIRM title (its `.app` and `.tmd`) and a ctrtool binary built from a copy of
//! `Project_CTR` (never inside the checkout):
//!
//! ```text
//! T=$(mktemp -d); cp -a Project_CTR "$T"
//! (cd "$T/Project_CTR/ctrtool" && make -j"$(nproc)" deps && make -j"$(nproc)" program)
//! CITRUSTOOL_DUMP_DIR="$HOME/.config/citrustool/dumps/<dump-folder>" \
//! CITRUSTOOL_CIA_DIR="$PWD/samples" \
//! CITRUSTOOL_FIRM_DIR="$HOME/CitrusSamples/firm" \
//! CITRUSTOOL_CTRTOOL="$T/Project_CTR/ctrtool/bin/ctrtool" \
//! cargo test --release -p citrustool --test standalone_real -- --ignored --nocapture
//! ```
//!
//! ctrtool's output is discarded (it prints keys); every message names only relative paths. Peak
//! RSS of every citrustool run must stay at or below 64 MiB. It needs about 4 GB of temporary space.

#![cfg(unix)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use citrus_core::io::{FileSource, ReadAt, copy_range};
use citrus_core::keys::{ConsoleDump, KeyFileFormat, derive_keys, write_key_file};
use citrus_core::output::{Cancel, WriteOptions, write_file_atomic};

const PEAK_RSS_LIMIT_KIB: i64 = 64 * 1024;

fn env_path(name: &str) -> PathBuf {
    match std::env::var_os(name) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => panic!("{name} is not set; see the documentation of tests/standalone_real.rs"),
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

/// Runs citrustool `args` and returns its stdout (exit status ignored).
fn output(args: &[&Path], config: &Path) -> String {
    let output = Command::new(assert_cmd::cargo::cargo_bin("citrustool"))
        .env("CITRUSTOOL_CONFIG_DIR", config)
        .args(args)
        .output()
        .unwrap();
    String::from_utf8(output.stdout).unwrap()
}

/// The status text of signature `object` in a verify report, whitespace collapsed.
fn signature(report: &str, object: &str) -> Option<String> {
    report
        .lines()
        .skip_while(|line| *line != "Signatures")
        .skip(1)
        .take_while(|line| line.starts_with("  "))
        .find_map(|line| line.trim_start().strip_prefix(object))
        .filter(|rest| rest.starts_with(' '))
        .map(|rest| rest.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Runs ctrtool with `args`, output discarded, and requires success.
fn ctrtool(ctrtool: &Path, args: &[String], what: &str) {
    let status = Command::new(ctrtool)
        .arg("-q")
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "ctrtool failed on {what}");
}

fn arg(name: &str, path: &Path) -> String {
    format!("--{name}={}", path.display())
}

#[test]
#[ignore = "needs CITRUSTOOL_DUMP_DIR, CITRUSTOOL_CIA_DIR, CITRUSTOOL_FIRM_DIR and CITRUSTOOL_CTRTOOL; run with --release -- --ignored"]
fn standalone_files_match_ctrtool() {
    let dump_dir = env_path("CITRUSTOOL_DUMP_DIR");
    let cia_dir = env_path("CITRUSTOOL_CIA_DIR");
    let firm_dir = env_path("CITRUSTOOL_FIRM_DIR");
    let ctr = env_path("CITRUSTOOL_CTRTOOL");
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

    // 1. FIRM: the NATIVE_FIRM title's .app is an NCCH whose ExeFS holds the FIRM
    let app = fs::read_dir(&firm_dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().and_then(|e| e.to_str()) == Some("app"))
        .expect("an .app in CITRUSTOOL_FIRM_DIR");
    let firm_project = t.join("firm-project");
    run(
        &[
            "extract".as_ref(),
            &app,
            "-o".as_ref(),
            &firm_project,
            "--keys".as_ref(),
            &key_file,
        ],
        "extract of the FIRM title",
    );
    let firm = firm_project.join("0000/exefs/firm.bin");
    let (ours, theirs) = (t.join("firm-ours"), t.join("firm-theirs"));
    run(
        &["extract".as_ref(), &firm, "-o".as_ref(), &ours],
        "extract of the FIRM",
    );
    ctrtool(
        &ctr,
        &[
            "-t".into(),
            "firm".into(),
            arg("firmdir", &theirs),
            firm.display().to_string(),
        ],
        "the FIRM",
    );
    assert!(
        tree(&ours) == tree(&theirs),
        "FIRM sections differ from ctrtool"
    );
    let report = output(&["verify".as_ref(), &firm], t);
    assert!(report.contains("result: ok"), "FIRM verify failed");
    eprintln!(
        "FIRM header signature: {:?}",
        signature(&report, "FIRM header")
    );

    // 2. the title's TMD against the embedded retail chain
    let tmd = fs::read_dir(&firm_dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().and_then(|e| e.to_str()) == Some("tmd"))
        .expect("a .tmd in CITRUSTOOL_FIRM_DIR");
    let report = output(&["verify".as_ref(), &tmd], t);
    assert!(report.contains("result: ok"), "TMD verify failed");
    assert_eq!(
        signature(&report, "TMD").as_deref(),
        Some("valid"),
        "TMD signature"
    );

    // 3.-6. per test CIA
    let mut cias: Vec<PathBuf> = fs::read_dir(&cia_dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("cia"))
        .collect();
    cias.sort();
    let (mut images, mut crrs, mut codes) = (0, 0, 0);
    for (n, cia) in cias.iter().enumerate() {
        let label = format!("CIA {n}");
        let project = t.join("project");
        run(
            &[
                "extract".as_ref(),
                cia,
                "-o".as_ref(),
                &project,
                "--keys".as_ref(),
                &key_file,
            ],
            &format!("extract of {label}"),
        );
        let cia_report = output(&["verify".as_ref(), cia, "--keys".as_ref(), &key_file], t);

        // tickets and certificates alone give the CIA's signature states
        let ticket = project.join(".citrus/cia/ticket.bin");
        let report = output(&["verify".as_ref(), &ticket], t);
        assert_eq!(
            signature(&report, "ticket"),
            signature(&cia_report, "ticket"),
            "{label}: ticket"
        );
        let certs = project.join(".citrus/cia/certs.bin");
        let report = output(&["verify".as_ref(), &certs], t);
        for name in [
            "certificate CA00000003",
            "certificate XS0000000c",
            "certificate CP0000000b",
        ] {
            assert_eq!(
                signature(&report, name),
                signature(&cia_report, name),
                "{label}: {name}"
            );
        }

        // a CRR in the RomFS: valid alone and listed in the CIA's report
        let crr = project.join("0000/romfs/.crr/static.crr");
        if crr.exists() {
            let report = output(&["verify".as_ref(), &crr], t);
            assert_eq!(
                signature(&report, "CRR certificate").as_deref(),
                Some("valid"),
                "{label}: CRR"
            );
            assert_eq!(
                signature(&report, "CRR body").as_deref(),
                Some("valid"),
                "{label}: CRR"
            );
            assert_eq!(
                signature(&cia_report, "content 0000 CRR certificate").as_deref(),
                Some("valid"),
                "{label}: CRR in the CIA report"
            );
            crrs += 1;
        }

        // the compressed code decompresses to the extracted code.bin and to ctrtool's
        let lz = project.join(".citrus/0000/code.lz");
        if lz.exists() {
            let ours = t.join("code-ours.bin");
            let theirs = t.join("code-theirs.bin");
            run(
                &["decompress".as_ref(), &lz, "-o".as_ref(), &ours],
                &format!("decompress of {label}"),
            );
            ctrtool(
                &ctr,
                &[
                    "-t".into(),
                    "lzss".into(),
                    arg("lzssout", &theirs),
                    lz.display().to_string(),
                ],
                "the code",
            );
            let extracted = project.join("0000/exefs/code.bin");
            assert!(
                sha256_file(&ours) == sha256_file(&extracted),
                "{label}: decompress differs from extract"
            );
            assert!(
                sha256_file(&ours) == sha256_file(&theirs),
                "{label}: decompress differs from ctrtool"
            );
            fs::remove_file(&ours).unwrap();
            fs::remove_file(&theirs).unwrap();
            codes += 1;
        }
        fs::remove_dir_all(&project).unwrap();

        // ExeFS and RomFS images written by ctrtool, read back by both tools
        let contents = citrus_core::reader::CiaReader::open(FileSource::open(cia).unwrap())
            .unwrap()
            .contents()
            .len();
        for i in 0..contents {
            let (exefs, romfs) = (t.join("e.bin"), t.join("r.bin"));
            ctrtool(
                &ctr,
                &[
                    "-n".into(),
                    i.to_string(),
                    arg("exefs", &exefs),
                    arg("romfs", &romfs),
                    cia.display().to_string(),
                ],
                "a CIA content",
            );
            for (image, option) in [(&exefs, "exefsdir"), (&romfs, "romfsdir")] {
                if !image.exists() {
                    continue;
                }
                let (ours, theirs) = (t.join("img-ours"), t.join("img-theirs"));
                run(
                    &["extract".as_ref(), image, "-o".as_ref(), &ours],
                    &format!("extract of {label} content {i} {option}"),
                );
                ctrtool(
                    &ctr,
                    &[arg(option, &theirs), image.display().to_string()],
                    "an image",
                );
                assert!(
                    tree(&ours) == tree(&theirs),
                    "{label} content {i}: {option} differs from ctrtool"
                );
                let report = output(&["verify".as_ref(), image], t);
                assert!(
                    report.contains("result: ok"),
                    "{label} content {i}: verify of the {option} image"
                );
                if option == "romfsdir" {
                    // level 3 alone is a raw RomFS with the same tree
                    let level3 = t.join("level3.bin");
                    cut_level3(image, &level3);
                    let raw = t.join("img-raw");
                    run(
                        &["extract".as_ref(), &level3, "-o".as_ref(), &raw],
                        "extract of a raw RomFS",
                    );
                    assert!(
                        tree(&raw) == tree(&ours),
                        "{label} content {i}: raw RomFS tree differs"
                    );
                    fs::remove_dir_all(&raw).unwrap();
                    fs::remove_file(&level3).unwrap();
                }
                fs::remove_dir_all(&ours).unwrap();
                fs::remove_dir_all(&theirs).unwrap();
                fs::remove_file(image).unwrap();
                images += 1;
            }
        }
    }
    eprintln!(
        "checked FIRM, TMD, {images} ExeFS/RomFS images, {crrs} CRRs, {codes} compressed codes in {:.0?}; peak RSS {peak} KiB",
        started.elapsed()
    );
    assert!(crrs >= 1, "expected ACNL's CRR");
    assert!(
        images >= 7,
        "expected the ExeFS/RomFS images of the test CIAs, checked {images}"
    );
}

/// Writes level 3 of the IVFC image `ivfc` (where its header puts it) to `out`.
fn cut_level3(ivfc: &Path, out: &Path) {
    let source = FileSource::open(ivfc).unwrap();
    let mut head = vec![0u8; 0x60];
    source.read_exact_at(0, &mut head).unwrap();
    let header = citrus_core::formats::ivfc::IvfcHeader::parse(&head).unwrap();
    let layout = citrus_core::formats::ivfc::IvfcLayout::compute(&header).unwrap();
    let size = header.levels[2].size;
    write_file_atomic(
        out,
        &[],
        WriteOptions {
            force: false,
            private: false,
        },
        |w| copy_range(&source, layout.data_offset, size, w, &Cancel::default()).map(|_| ()),
    )
    .unwrap();
}
