use assert_cmd::Command;
use predicates::prelude::*;

fn hex(start: u8) -> String {
    (0..16u8).map(|i| format!("{:02X}", start + i)).collect()
}

fn citrustool(config: &std::path::Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_citrustool"));
    cmd.env("CITRUSTOOL_CONFIG_DIR", config);
    cmd
}

#[test]
fn status_lists_present_and_missing_keys() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("keys.txt");
    std::fs::write(
        &file,
        format!(":AES\nslot0x2CKeyX={}\ncommon0={}\n", hex(0), hex(0x10)),
    )
    .unwrap();
    citrustool(dir.path())
        .args(["keys", "status", "--keys"])
        .arg(&file)
        .assert()
        .success()
        .stdout(predicate::str::contains("  slot0x2CKeyX       present"))
        .stdout(predicate::str::contains("  slot0x25KeyX       missing"))
        .stdout(predicate::str::contains("  generatorConstant  built in"))
        .stdout(predicate::str::contains("Other keys in file: 0"))
        .stdout(predicate::str::contains(hex(0)).not())
        .stdout(predicate::str::contains(hex(0x10)).not());
}

#[test]
fn status_uses_config_dir_and_fails_without_key_file() {
    let dir = tempfile::tempdir().unwrap();
    citrustool(dir.path())
        .args(["keys", "status"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains(no_key_file(
            &dir.path().join("keys.txt"),
        )));
}

#[test]
fn status_reports_warnings_without_values() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("keys.txt");
    std::fs::write(&file, "slot0x2CKeyX=NOTAKEY123\n").unwrap();
    citrustool(dir.path())
        .args(["keys", "status", "--keys"])
        .arg(&file)
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "line 1: invalid value for slot0x2CKeyX",
        ))
        .stdout(predicate::str::contains("NOTAKEY123").not());
}

/// The error for a missing key file at `path`.
fn no_key_file(path: &std::path::Path) -> String {
    format!(
        "error: no key file at {}; run `citrustool keys derive <dump-dir>` or `citrustool keys import <file>` first",
        path.display()
    )
}

fn key_text() -> String {
    format!("slot0x2CKeyX={}\ncommon0={}\n", hex(0), hex(0x10))
}

#[test]
fn import_writes_normalized_private_key_file() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    let source = dir.path().join("aes_keys.txt");
    std::fs::write(&source, key_text()).unwrap();
    citrustool(&config)
        .args(["keys", "import"])
        .arg(&source)
        .assert()
        .success()
        .stdout(predicate::str::contains("Imported 2 keys into"));
    let written = std::fs::read_to_string(config.join("keys.txt")).unwrap();
    assert!(written.starts_with("# CitrusTool key file. Keep it private.\n:AES\n"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(config.join("keys.txt"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn import_creates_missing_config_dir() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("does/not/exist");
    let source = dir.path().join("aes_keys.txt");
    std::fs::write(&source, key_text()).unwrap();
    citrustool(&config)
        .args(["keys", "import"])
        .arg(&source)
        .assert()
        .success();
    assert!(config.join("keys.txt").is_file());
}

#[test]
fn import_refuses_overwrite_without_force() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("aes_keys.txt");
    std::fs::write(&source, key_text()).unwrap();
    citrustool(dir.path())
        .args(["keys", "import"])
        .arg(&source)
        .assert()
        .success();
    citrustool(dir.path())
        .args(["keys", "import"])
        .arg(&source)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("use --force"));
    citrustool(dir.path())
        .args(["keys", "import", "--force"])
        .arg(&source)
        .assert()
        .success();
}

#[test]
fn import_of_binary_file_fails_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("boot9.bin");
    std::fs::write(&source, vec![0xFFu8; 65536]).unwrap();
    citrustool(dir.path())
        .args(["keys", "import"])
        .arg(&source)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("is not UTF-8 text"));
    assert!(!dir.path().join("keys.txt").exists());
}

#[test]
fn import_without_keys_fails() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("empty.txt");
    std::fs::write(&source, "# nothing\n").unwrap();
    citrustool(dir.path())
        .args(["keys", "import"])
        .arg(&source)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("no keys found in"));
}

#[test]
fn export_writes_both_formats() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("keys.txt");
    std::fs::write(&file, key_text()).unwrap();
    let azahar = dir.path().join("out/keys.txt");
    let legacy = dir.path().join("out/aes_keys.txt");
    citrustool(dir.path())
        .args(["keys", "export", "--keys"])
        .arg(&file)
        .arg(&azahar)
        .assert()
        .success();
    citrustool(dir.path())
        .args(["keys", "export", "--format", "legacy", "--keys"])
        .arg(&file)
        .arg(&legacy)
        .assert()
        .success()
        .stdout(predicate::str::contains("(legacy format)"));
    let azahar_text = std::fs::read_to_string(&azahar).unwrap();
    assert!(azahar_text.contains("\n:AES\n") && azahar_text.contains("generatorConstant="));
    let legacy_text = std::fs::read_to_string(&legacy).unwrap();
    assert!(!legacy_text.contains(":AES") && legacy_text.contains("generatorConstant="));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for output in [&azahar, &legacy] {
            let mode = std::fs::metadata(output).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{}", output.display());
        }
    }
}

#[test]
fn export_refuses_to_overwrite_its_own_key_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("keys.txt");
    std::fs::write(&file, key_text()).unwrap();
    citrustool(dir.path())
        .args(["keys", "export", "--force", "--keys"])
        .arg(&file)
        .arg(&file)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("is one of the input files"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), key_text());
}

#[test]
fn export_refuses_key_file_without_keys() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("keys.txt");
    std::fs::write(&file, "# nothing here\nbad line\n").unwrap();
    let output = dir.path().join("out/keys.txt");
    citrustool(dir.path())
        .args(["keys", "export", "--keys"])
        .arg(&file)
        .arg(&output)
        .assert()
        .code(1)
        .stdout(predicate::str::contains("Warnings:"))
        .stdout(predicate::str::contains("  line 2: expected name=value"))
        .stderr(predicate::str::contains(format!(
            "no keys found in {}",
            file.display()
        )));
    assert!(!output.exists());
}

#[test]
fn export_reports_warnings_and_still_exports_valid_keys() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("keys.txt");
    std::fs::write(
        &file,
        format!("{}slot0x25KeyX=NOTAKEY123\nbad line\n", key_text()),
    )
    .unwrap();
    let output = dir.path().join("out.txt");
    citrustool(dir.path())
        .args(["keys", "export", "--keys"])
        .arg(&file)
        .arg(&output)
        .assert()
        .success()
        .stdout(predicate::str::starts_with("Warnings:\n"))
        .stdout(predicate::str::contains(
            "  line 3: invalid value for slot0x25KeyX",
        ))
        .stdout(predicate::str::contains("  line 4: expected name=value"))
        .stdout(predicate::str::contains("Wrote 2 keys to"))
        .stdout(predicate::str::contains("NOTAKEY123").not())
        .stdout(predicate::str::contains(hex(0)).not())
        .stdout(predicate::str::contains(hex(0x10)).not())
        .stderr(predicate::str::is_empty());
    let written = std::fs::read_to_string(&output).unwrap();
    assert!(written.contains(&format!("slot0x2CKeyX={}\n", hex(0))));
    assert!(written.contains(&format!("common0={}\n", hex(0x10))));
}

#[test]
fn import_reports_warnings_and_prints_no_key_values() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("aes_keys.txt");
    std::fs::write(
        &source,
        format!("{}slot0x25KeyX=NOTAKEY123\nbad line\n", key_text()),
    )
    .unwrap();
    citrustool(dir.path())
        .args(["keys", "import"])
        .arg(&source)
        .assert()
        .success()
        .stdout(predicate::str::contains("Imported 2 keys into"))
        .stdout(predicate::str::contains("Warnings:"))
        .stdout(predicate::str::contains(
            "  line 3: invalid value for slot0x25KeyX",
        ))
        .stdout(predicate::str::contains("  line 4: expected name=value"))
        .stdout(predicate::str::contains("NOTAKEY123").not())
        .stdout(predicate::str::contains(hex(0)).not())
        .stdout(predicate::str::contains(hex(0x10)).not())
        .stderr(predicate::str::contains(hex(0)).not());
}

#[test]
fn import_refuses_its_own_key_file_as_source() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("keys.txt");
    std::fs::write(&file, key_text()).unwrap();
    citrustool(dir.path())
        .args(["keys", "import", "--force"])
        .arg(&file)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("is one of the input files"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), key_text());
}

#[test]
fn export_refuses_overwrite_without_force_and_prints_no_key_values() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("keys.txt");
    std::fs::write(&file, key_text()).unwrap();
    let output = dir.path().join("out.txt");
    citrustool(dir.path())
        .args(["keys", "export", "--keys"])
        .arg(&file)
        .arg(&output)
        .assert()
        .success()
        .stdout(predicate::str::contains("Wrote 2 keys to"))
        .stdout(predicate::str::contains("(azahar format)\n"))
        .stdout(predicate::str::contains(hex(0)).not());
    citrustool(dir.path())
        .args(["keys", "export", "--keys"])
        .arg(&file)
        .arg(&output)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("use --force"));
    citrustool(dir.path())
        .args(["keys", "export", "--force", "--keys"])
        .arg(&file)
        .arg(&output)
        .assert()
        .success();
}

#[test]
fn export_uses_the_default_key_file_and_fails_without_one() {
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("out.txt");
    citrustool(dir.path())
        .args(["keys", "export"])
        .arg(&output)
        .assert()
        .code(1)
        .stderr(predicate::str::contains(no_key_file(
            &dir.path().join("keys.txt"),
        )));
    assert!(!output.exists());

    std::fs::write(dir.path().join("keys.txt"), key_text()).unwrap();
    citrustool(dir.path())
        .args(["keys", "export"])
        .arg(&output)
        .assert()
        .success()
        .stdout(predicate::str::contains("Wrote 2 keys to"));
    assert!(output.is_file());
}

/// A dump folder whose files have valid sizes but whose contents are not a retail New 3DS dump.
fn dump_with_invalid_firm_titles(dir: &std::path::Path) {
    std::fs::write(dir.join("boot9.bin"), vec![0u8; 0x10000]).unwrap();
    std::fs::write(dir.join("sector0x96.bin"), vec![0u8; 0x200]).unwrap();
    std::fs::write(dir.join("firm_20000002_0.app"), vec![0u8; 0x400]).unwrap();
    std::fs::write(dir.join("firm_20000003_0.app"), vec![0u8; 0x400]).unwrap();
}

#[test]
fn derive_reports_missing_dump_files() {
    let config = tempfile::tempdir().unwrap();
    let dump = tempfile::tempdir().unwrap();
    let derive_says = |text: &'static str| {
        citrustool(config.path())
            .args(["keys", "derive"])
            .arg(dump.path())
            .assert()
            .code(1)
            .stderr(predicate::str::contains(text));
        assert!(!config.path().join("keys.txt").exists());
    };
    // the folder of a game rather than a dump
    std::fs::write(dump.path().join("Some Game.3ds"), b"NCSD").unwrap();
    derive_says("this folder is not a console dump");
    std::fs::write(dump.path().join("boot9.bin"), vec![0u8; 0x10000]).unwrap();
    derive_says("the dump folder has no firm_20000002_*.app");
}

#[test]
fn derive_rejects_a_dump_that_is_not_a_retail_new_3ds_dump() {
    let config = tempfile::tempdir().unwrap();
    let dump = tempfile::tempdir().unwrap();
    dump_with_invalid_firm_titles(dump.path());
    citrustool(config.path())
        .args(["keys", "derive"])
        .arg(dump.path())
        .assert()
        .code(1)
        .stderr(predicate::str::contains("boot9.bin (SHA-256 "))
        .stderr(predicate::str::contains(
            "is not the expected retail New 3DS file",
        ));
    assert!(!config.path().join("keys.txt").exists());
}

#[test]
fn failed_derive_leaves_existing_key_file_untouched() {
    let config = tempfile::tempdir().unwrap();
    let dump = tempfile::tempdir().unwrap();
    dump_with_invalid_firm_titles(dump.path());
    let key_file = config.path().join("keys.txt");
    std::fs::write(&key_file, key_text()).unwrap();
    citrustool(config.path())
        .args(["keys", "derive", "--force"])
        .arg(dump.path())
        .assert()
        .code(1);
    assert_eq!(std::fs::read_to_string(&key_file).unwrap(), key_text());
}

#[test]
fn export_azahar_prints_built_in_keys_notice() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("keys.txt");
    std::fs::write(&file, key_text()).unwrap();
    let notice = "note: AzaharPlus replaces all of its built-in keys with this file; leave its sysdata alone unless you need these keys";
    citrustool(dir.path())
        .args(["keys", "export", "--keys"])
        .arg(&file)
        .arg(dir.path().join("out/keys.txt"))
        .assert()
        .success()
        .stdout(predicate::str::contains(notice));
    citrustool(dir.path())
        .args(["keys", "export", "--format", "legacy", "--keys"])
        .arg(&file)
        .arg(dir.path().join("out/aes_keys.txt"))
        .assert()
        .success()
        .stdout(predicate::str::contains(notice).not());
}

/// A `seeddb.bin` with `count` entries (title IDs 1.., seed bytes 0xA0 + n).
fn seeddb(count: u32) -> Vec<u8> {
    let mut db = count.to_le_bytes().to_vec();
    db.resize(0x10, 0);
    for n in 0..count {
        db.extend_from_slice(&u64::from(n + 1).to_le_bytes());
        db.extend_from_slice(&[0xA0 + n as u8; 16]);
        db.extend_from_slice(&[0; 8]);
    }
    db
}

#[test]
fn keys_status_counts_seeds() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("keys.txt");
    std::fs::write(&file, format!(":AES\nslot0x2CKeyX={}\n", hex(0))).unwrap();
    std::fs::write(dir.path().join("seeddb.bin"), seeddb(2)).unwrap();
    citrustool(dir.path())
        .args(["keys", "status", "--keys"])
        .arg(&file)
        .assert()
        .success()
        .stdout(predicate::str::contains("Seeds: 2 (from seeddb.bin)"))
        .stdout(predicate::str::contains("Other keys in file: 0"))
        .stdout(predicate::str::contains("A0A0A0A0").not())
        .stdout(predicate::str::contains("a0a0a0a0").not());
}

#[test]
fn malformed_seeddb_is_a_note() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("keys.txt");
    std::fs::write(&file, format!(":AES\nslot0x2CKeyX={}\n", hex(0))).unwrap();
    std::fs::write(dir.path().join("seeddb.bin"), [5u8, 0, 0]).unwrap();
    citrustool(dir.path())
        .args(["keys", "status", "--keys"])
        .arg(&file)
        .assert()
        .success()
        .stderr(predicate::str::contains("note: seeddb.bin cannot be used:"))
        .stdout(predicate::str::contains("Seeds:").not());
}

#[test]
fn export_neither_counts_nor_needs_seeds() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("keys.txt");
    std::fs::write(&file, format!(":AES\nslot0x2CKeyX={}\n", hex(0))).unwrap();
    std::fs::write(dir.path().join("seeddb.bin"), seeddb(2)).unwrap();
    let out = dir.path().join("out.txt");
    citrustool(dir.path())
        .args(["keys", "export", "--keys"])
        .arg(&file)
        .arg(&out)
        .assert()
        .success()
        .stdout(predicate::str::contains("Wrote 1 keys"));
    let empty = dir.path().join("empty.txt");
    std::fs::write(&empty, ":AES\n").unwrap();
    citrustool(dir.path())
        .args(["keys", "export", "--keys"])
        .arg(&empty)
        .arg(dir.path().join("out2.txt"))
        .assert()
        .failure()
        .stderr(predicate::str::contains("no keys found"));
}

#[test]
fn oversized_seeddb_is_a_note() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("keys.txt");
    std::fs::write(&file, format!(":AES\nslot0x2CKeyX={}\n", hex(0))).unwrap();
    let mut db = seeddb(1);
    db.resize(2 * 1024 * 1024, 0);
    std::fs::write(dir.path().join("seeddb.bin"), db).unwrap();
    citrustool(dir.path())
        .args(["keys", "status", "--keys"])
        .arg(&file)
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "note: seeddb.bin cannot be used: larger than",
        ))
        .stdout(predicate::str::contains("Seeds:").not());
}

#[cfg(unix)]
#[test]
fn seeddb_that_is_no_file_is_a_note_not_a_hang() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("keys.txt");
    std::fs::write(&file, format!(":AES\nslot0x2CKeyX={}\n", hex(0))).unwrap();
    let fifo = dir.path().join("seeddb.bin");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    citrustool(dir.path())
        .args(["keys", "status", "--keys"])
        .arg(&file)
        .timeout(std::time::Duration::from_secs(10))
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "note: seeddb.bin cannot be used: not a regular file",
        ));
}

#[test]
fn status_has_a_row_for_the_system_fixed_key() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("keys.txt");
    std::fs::write(&file, format!(":AES\nslot0x2CKeyX={}\n", hex(0))).unwrap();
    citrustool(dir.path())
        .args(["keys", "status", "--keys"])
        .arg(&file)
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "  ncchFixedSystemKey missing (system titles only)",
        ));
    std::fs::write(
        &file,
        format!(
            ":AES\nslot0x2CKeyX={}\nncchFixedSystemKey={}\n",
            hex(0),
            hex(0x30)
        ),
    )
    .unwrap();
    citrustool(dir.path())
        .args(["keys", "status", "--keys"])
        .arg(&file)
        .assert()
        .success()
        .stdout(predicate::str::contains("  ncchFixedSystemKey present"))
        .stdout(predicate::str::contains("Other keys in file: 0"))
        .stdout(predicate::str::contains(hex(0x30)).not());
}
