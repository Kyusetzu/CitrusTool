//! Opt-in check of `citrustool extract` against ctrtool on the owner's four test CIAs.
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
//! cargo test --release -p citrustool --test extract_real -- --ignored
//! ```
//!
//! ctrtool prints the title key, so its stdout and stderr are discarded. Every comparison names
//! only a relative path. On Linux the peak RSS of each `citrustool extract` run must stay at or
//! below 64 MiB. The extracted trees need about 2 GB of temporary space.

#![cfg(unix)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use citrus_core::io::FileSource;
use citrus_core::keys::{ConsoleDump, KeyFileFormat, derive_keys, write_key_file};
use citrus_core::output::{WriteOptions, write_file_atomic};
use citrus_core::reader::CiaReader;
use sha2::{Digest, Sha256};

const PEAK_RSS_LIMIT_KIB: i64 = 64 * 1024;

fn env_path(name: &str) -> PathBuf {
    match std::env::var_os(name) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => panic!("{name} is not set; see the documentation of tests/extract_real.rs"),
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
                let hash = Sha256::digest(fs::read(&path).unwrap());
                out.insert(rel, hash.iter().map(|b| format!("{b:02x}")).collect());
            }
        }
    }
    let mut out = BTreeMap::new();
    if root.exists() {
        walk(root, root, &mut out);
    }
    out
}

fn same_file(ours: &Path, theirs: &Path, what: &str) {
    assert_eq!(
        ours.exists(),
        theirs.exists(),
        "{what}: present in only one tree"
    );
    if theirs.exists() {
        assert!(
            fs::read(ours).unwrap() == fs::read(theirs).unwrap(),
            "{what} differs from ctrtool"
        );
    }
}

/// Runs `citrustool extract` and returns its peak RSS in KiB.
// The child is reaped with `libc::wait4` (which also yields its rusage), not `Child::wait`.
#[allow(clippy::zombie_processes)]
fn extract(cia: &Path, out: &Path, keys: &Path, config: &Path) -> i64 {
    let child = Command::new(assert_cmd::cargo::cargo_bin("citrustool"))
        .env("CITRUSTOOL_CONFIG_DIR", config)
        .args([
            "extract".as_ref(),
            cia.as_os_str(),
            "-o".as_ref(),
            out.as_os_str(),
            "--keys".as_ref(),
            keys.as_os_str(),
        ])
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
        "citrustool extract failed on a test CIA"
    );
    usage.ru_maxrss
}

#[test]
#[ignore = "needs CITRUSTOOL_DUMP_DIR, CITRUSTOOL_CIA_DIR and CITRUSTOOL_CTRTOOL; run with --release -- --ignored"]
fn extract_matches_ctrtool_on_the_test_cias() {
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
    for entry in fs::read_dir(&cia_dir).expect("CIA folder is readable") {
        let cia = entry.unwrap().path();
        if cia.extension().and_then(|ext| ext.to_str()) != Some("cia") {
            continue;
        }
        let ours = temp.path().join("ours");
        let rss = extract(&cia, &ours, &key_file, temp.path());
        peak = peak.max(rss);
        assert!(
            rss <= PEAK_RSS_LIMIT_KIB,
            "peak RSS {rss} KiB is above the limit"
        );

        let reader = CiaReader::open(FileSource::open(&cia).unwrap()).unwrap();
        for content in reader.contents() {
            let index = content.chunk.index;
            let folder = format!("{index:04x}");
            let theirs = temp.path().join(format!("ctrtool-{folder}"));
            fs::create_dir(&theirs).unwrap();
            let arg = |name: &str| {
                format!(
                    "--{name}={}",
                    theirs
                        .join(match name {
                            "tik" => "tik.bin",
                            "certs" => "certs.bin",
                            "tmd" => "tmd.bin",
                            "meta" => "meta.bin",
                            "exheader" => "exheader.bin",
                            "logo" => "logo.bin",
                            "plainrgn" => "plain.bin",
                            "exefsdir" => "exefs",
                            _ => "romfs",
                        })
                        .display()
                )
            };
            let status = Command::new(&ctrtool)
                .arg("-q")
                .arg("-n")
                .arg(index.to_string())
                .args(
                    [
                        "certs", "tik", "tmd", "meta", "exheader", "logo", "plainrgn", "exefsdir",
                        "romfsdir",
                    ]
                    .map(arg),
                )
                .arg(&cia)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap();
            assert!(status.success(), "ctrtool failed on content {folder}");
            same_file(
                &ours.join(".citrus/cia/certs.bin"),
                &theirs.join("certs.bin"),
                "certs.bin",
            );
            same_file(
                &ours.join(".citrus/cia/ticket.bin"),
                &theirs.join("tik.bin"),
                "ticket.bin",
            );
            same_file(
                &ours.join(".citrus/cia/tmd.bin"),
                &theirs.join("tmd.bin"),
                "tmd.bin",
            );
            same_file(
                &ours.join(".citrus/cia/meta.bin"),
                &theirs.join("meta.bin"),
                "meta.bin",
            );
            for name in ["exheader.bin", "logo.bin", "plain.bin"] {
                same_file(
                    &ours.join(&folder).join(name),
                    &theirs.join(name),
                    &format!("{folder}/{name}"),
                );
            }
            for sub in ["exefs", "romfs"] {
                let (a, b) = (tree(&ours.join(&folder).join(sub)), tree(&theirs.join(sub)));
                assert_eq!(
                    a.keys().collect::<Vec<_>>(),
                    b.keys().collect::<Vec<_>>(),
                    "{folder}/{sub}: file lists differ"
                );
                for (path, hash) in &a {
                    assert!(
                        *hash == b[path],
                        "{folder}/{sub}/{path} differs from ctrtool"
                    );
                }
            }
            fs::remove_dir_all(&theirs).unwrap();
            checked += 1;
        }
        fs::remove_dir_all(&ours).unwrap();
    }
    eprintln!("compared {checked} contents; peak RSS of citrustool extract: {peak} KiB");
    assert!(
        checked >= 7,
        "expected the 7 contents of the four test CIAs, compared {checked}"
    );
}
