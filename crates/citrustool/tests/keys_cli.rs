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
        .stderr(predicate::str::contains("no key file at"));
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
