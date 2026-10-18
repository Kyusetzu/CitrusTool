//! Opt-in check of modified builds on the owner's four test CIAs.
//!
//! ```text
//! CITRUSTOOL_DUMP_DIR="$HOME/.config/citrustool/dumps/<dump-folder>" \
//! CITRUSTOOL_CIA_DIR="$PWD/samples" \
//! cargo test --release -p citrustool --test modified_real -- --ignored
//! ```
//!
//! For each CIA: extract (with keys), then `build --no-crypto` of the unchanged project, and a
//! build of the project with one RomFS file edited. Both outputs must verify without any key
//! file, and the edited build must extract again (without keys) to the edited tree. Every
//! `citrustool build` must stay at or below 200 MiB peak RSS. Needs about 4 GB of temporary space.

#![cfg(unix)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use citrus_core::keys::{ConsoleDump, KeyFileFormat, derive_keys, write_key_file};
use citrus_core::output::{WriteOptions, write_file_atomic};
use citrus_core::project::{LoadedProject, MANIFEST, Manifest};
use sha2::{Digest, Sha256};

const PEAK_RSS_LIMIT_KIB: i64 = 200 * 1024;

fn env_path(name: &str) -> PathBuf {
    match std::env::var_os(name) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => panic!("{name} is not set; see the documentation of tests/modified_real.rs"),
    }
}

/// Runs citrustool with `args` and returns its stdout and peak RSS in KiB. Fails on a non-zero
/// exit. The child is reaped with `libc::wait4` (which also yields its rusage).
#[allow(clippy::zombie_processes)]
fn run(config: &Path, args: &[&std::ffi::OsStr]) -> (String, i64) {
    let out_file = config.join("stdout.txt");
    let child = Command::new(assert_cmd::cargo::cargo_bin("citrustool"))
        .env("CITRUSTOOL_CONFIG_DIR", config)
        .args(args)
        .stdout(Stdio::from(fs::File::create(&out_file).unwrap()))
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
        "citrustool {:?} failed",
        args.first()
    );
    (fs::read_to_string(&out_file).unwrap(), usage.ru_maxrss)
}

/// Relative path → SHA-256 of every file below `root`.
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
    walk(root, root, &mut out);
    out
}

/// Every user file of a project (content folders only, no `.citrus/`, no manifest).
fn user_tree(project: &Path) -> BTreeMap<String, String> {
    let manifest =
        Manifest::from_toml(&fs::read_to_string(project.join(MANIFEST)).unwrap()).unwrap();
    manifest
        .content
        .iter()
        .flat_map(|content| {
            tree(&project.join(&content.folder))
                .into_iter()
                .map(move |(rel, hash)| (format!("{}/{rel}", content.folder), hash))
        })
        .collect()
}

#[test]
#[ignore = "needs CITRUSTOOL_DUMP_DIR and CITRUSTOOL_CIA_DIR; run with --release -- --ignored"]
fn modified_builds_verify_without_keys() {
    let dump_dir = env_path("CITRUSTOOL_DUMP_DIR");
    let cia_dir = env_path("CITRUSTOOL_CIA_DIR");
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
    // Builds and verifies run with a config folder that holds no key file.
    let keyless = temp.path().join("keyless");
    fs::create_dir(&keyless).unwrap();

    let mut checked = 0;
    let mut peak = 0;
    for entry in fs::read_dir(&cia_dir).expect("CIA folder is readable") {
        let cia = entry.unwrap().path();
        if cia.extension().and_then(|ext| ext.to_str()) != Some("cia") {
            continue;
        }
        let project = temp.path().join("project");
        let out = temp.path().join("out.cia");
        let again = temp.path().join("again");
        run(
            temp.path(),
            &[
                "extract".as_ref(),
                cia.as_os_str(),
                "-o".as_ref(),
                project.as_os_str(),
                "--keys".as_ref(),
                key_file.as_os_str(),
            ],
        );
        let title = LoadedProject::load(&project, &Default::default())
            .unwrap()
            .manifest
            .source
            .size;

        // The unchanged project as an unencrypted copy.
        let (stdout, rss) = run(
            &keyless,
            &[
                "build".as_ref(),
                project.as_os_str(),
                "-o".as_ref(),
                out.as_os_str(),
                "--no-crypto".as_ref(),
            ],
        );
        peak = peak.max(rss);
        assert!(
            stdout.ends_with("result: ok\n"),
            "no-crypto copy of a {title}-byte CIA: {stdout}"
        );
        fs::remove_file(&out).unwrap();

        // One RomFS file edited: the first file of the first content with a RomFS.
        let loaded = LoadedProject::load(&project, &Default::default()).unwrap();
        let (content, index) = loaded
            .manifest
            .content
            .iter()
            .zip(&loaded.romfs)
            .find_map(|(content, index)| index.as_ref().map(|index| (content, index)))
            .expect("every test CIA has a RomFS");
        let edited = project
            .join(&content.folder)
            .join("romfs")
            .join(&index.files[0].path);
        let mut bytes = fs::read(&edited).unwrap();
        bytes.extend_from_slice(b"citrustool");
        fs::write(&edited, &bytes).unwrap();
        let (stdout, rss) = run(
            &keyless,
            &[
                "build".as_ref(),
                project.as_os_str(),
                "-o".as_ref(),
                out.as_os_str(),
            ],
        );
        peak = peak.max(rss);
        assert!(stdout.contains("modified, unencrypted"), "{stdout}");
        assert!(
            stdout.ends_with("result: ok\n"),
            "edited build of a {title}-byte CIA: {stdout}"
        );
        run(
            &keyless,
            &[
                "extract".as_ref(),
                out.as_os_str(),
                "-o".as_ref(),
                again.as_os_str(),
            ],
        );
        assert!(
            user_tree(&project) == user_tree(&again),
            "the edited build of a {title}-byte CIA does not extract to the edited project"
        );
        assert_eq!(
            fs::read(again.join(edited.strip_prefix(&project).unwrap())).unwrap(),
            bytes
        );
        assert!(rss <= PEAK_RSS_LIMIT_KIB, "peak RSS {rss} KiB");
        for path in [&project, &again] {
            fs::remove_dir_all(path).unwrap();
        }
        fs::remove_file(&out).unwrap();
        checked += 1;
    }
    eprintln!("peak RSS of citrustool build: {peak} KiB");
    assert!(checked >= 4, "expected at least four CIAs, found {checked}");
}
