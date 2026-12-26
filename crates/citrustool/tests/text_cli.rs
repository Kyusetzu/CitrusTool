//! CLI tests of `citrustool text` on synthetic projects (made-up text only).

use std::path::Path;

use assert_cmd::Command;
use citrustool_text::testing::{
    bcfnt_bytes, msbt_bytes, msbt_raw, project_with, text, umsbt_bytes,
};
use predicates::prelude::*;

const TALK: &str = "0000/romfs/Script/Talk/NPC_Test.umsbt";

fn project() -> tempfile::TempDir {
    let mut widths = vec![('?', 7u8), (' ', 4)];
    widths.extend(('a'..='z').map(|c| (c, 10)));
    widths.extend(('A'..='Z').map(|c| (c, 12)));
    project_with(&[
        (
            TALK,
            umsbt_bytes(&[
                msbt_bytes(&[("001", "Hello there"), ("002", "Bye")]),
                msbt_bytes(&[("001", "Hola"), ("002", "Adios")]),
            ]),
        ),
        (
            "0000/romfs/Script/Str/STR_Test.umsbt",
            umsbt_bytes(&[msbt_raw(None, &[text("Apple")], &[])]),
        ),
        ("0000/romfs/Script/CTR_GardenPlus.msbp", vec![0]),
        (
            "0000/romfs/Font/Garden_msg_size16.bcfnt",
            bcfnt_bytes(&widths),
        ),
    ])
}

fn citrustool(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("citrustool").unwrap();
    cmd.env("CITRUSTOOL_CONFIG_DIR", dir.join("config"));
    cmd.arg("text");
    cmd
}

#[test]
fn text_list_labels_files() {
    let dir = project();
    citrustool(dir.path())
        .args(["list"])
        .arg(dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "profile: Animal Crossing: New Leaf",
        ))
        .stdout(predicate::str::contains(format!(
            "Dialogue           {TALK}  2 parts, 4 messages"
        )))
        .stdout(predicate::str::contains(
            "Message project    0000/romfs/Script/CTR_GardenPlus.msbp  shown, not edited",
        ))
        .stdout(predicate::str::contains("4 text files"));
    citrustool(dir.path())
        .args(["list", "--class", "strings"])
        .arg(dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("1 text file\n"));
}

#[test]
fn text_show_prints_markup_and_fit() {
    let dir = project();
    citrustool(dir.path())
        .arg("show")
        .arg(dir.path())
        .args(["NPC_Test.umsbt", "--part", "English", "--label", "001"])
        .assert()
        .success()
        .stdout(predicate::str::diff(format!(
            "{TALK} (Dialogue)\n[English] #0 001\n  Hello there\n  fit: page 1: 106 of 320 px\n"
        )));
}

#[test]
fn text_set_then_show() {
    let dir = project();
    citrustool(dir.path())
        .arg("set")
        .arg(dir.path())
        .args([
            "Script/Talk/NPC_Test.umsbt",
            "--part",
            "Spanish",
            "--index",
            "1",
        ])
        .args(["--text", "Hasta luego{page}amigo"])
        .assert()
        .success()
        .stdout(predicate::str::starts_with(format!(
            "saved {TALK}: 1 message changed"
        )));
    citrustool(dir.path())
        .arg("show")
        .arg(dir.path())
        .args(["NPC_Test.umsbt", "--part", "2", "--index", "1"])
        .assert()
        .success()
        .stdout(predicate::str::contains("  Hasta luego{page}amigo\n"))
        .stdout(predicate::str::contains("page 2: 50 of 320 px"));
    // a line that is too wide is saved, with a warning
    citrustool(dir.path())
        .arg("set")
        .arg(dir.path())
        .args([
            "NPC_Test.umsbt",
            "--label",
            "002",
            "--text",
            &"x".repeat(40),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "warning: page 1, line 1 is 80 px too wide",
        ));
    // bad markup changes nothing
    citrustool(dir.path())
        .arg("set")
        .arg(dir.path())
        .args(["NPC_Test.umsbt", "--label", "001", "--text", "oops{page"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("line 1, column 5"));
}

#[test]
fn text_set_reads_stdin() {
    let dir = project();
    citrustool(dir.path())
        .arg("set")
        .arg(dir.path())
        .args(["NPC_Test.umsbt", "--label", "002", "--text", "-"])
        .write_stdin("See you\nsoon\n")
        .assert()
        .success();
    citrustool(dir.path())
        .arg("show")
        .arg(dir.path())
        .args(["NPC_Test.umsbt", "--part", "English", "--label", "002"])
        .assert()
        .stdout(predicate::str::contains("  See you\n  soon\n  fit"));
}

#[test]
fn text_search_prints_hits() {
    let dir = project();
    citrustool(dir.path())
        .arg("search")
        .arg(dir.path())
        .arg("HOLA")
        .assert()
        .success()
        .stdout(predicate::str::diff(format!(
            "{TALK} [Spanish] #0 001: Hola\n1 hit in 2 files\n"
        )));
}

#[test]
fn text_export_import_roundtrip() {
    let dir = project();
    let far = tempfile::tempdir().unwrap();
    let csv = far.path().join("text.csv");
    citrustool(dir.path())
        .arg("export")
        .arg(dir.path())
        .arg("-o")
        .arg(&csv)
        .assert()
        .success()
        .stdout(predicate::str::contains("exported 5 messages"));
    let edited = std::fs::read_to_string(&csv)
        .unwrap()
        .replace(",Bye\r\n", ",Goodbye\r\n");
    std::fs::write(&csv, edited).unwrap();
    citrustool(dir.path())
        .arg("import")
        .arg(dir.path())
        .arg(&csv)
        .arg("--apply")
        .assert()
        .success()
        .stdout(predicate::str::contains(format!(
            "1 message changes\nwrote {TALK}\n"
        )));
    citrustool(dir.path())
        .arg("search")
        .arg(dir.path())
        .arg("goodbye")
        .assert()
        .stdout(predicate::str::contains("1 hit "));
}

#[test]
fn text_import_dry_run_by_default() {
    let dir = project();
    let csv = dir.path().join("in.csv");
    std::fs::write(
        &csv,
        format!("file,part,label,index,original,text\r\n{TALK},English,001,0,,Hi\r\n{TALK},English,001,0,,{{oops\r\n"),
    )
    .unwrap();
    citrustool(dir.path())
        .arg("import")
        .arg(dir.path())
        .arg(&csv)
        .assert()
        .failure()
        .stdout(predicate::str::contains(
            "error: line 3: the same message as line 2",
        ))
        .stdout(predicate::str::contains(format!("not written: {TALK}")))
        .stderr(predicate::str::contains("some rows have errors"));
    let good = dir.path().join("good.csv");
    std::fs::write(
        &good,
        format!("file,part,label,index,original,text\r\n{TALK},English,001,0,,Hi\r\n"),
    )
    .unwrap();
    citrustool(dir.path())
        .arg("import")
        .arg(dir.path())
        .arg(&good)
        .assert()
        .success()
        .stdout(predicate::str::contains("dry run: nothing was written"));
    citrustool(dir.path())
        .arg("search")
        .arg(dir.path())
        .arg("Hello")
        .assert()
        .stdout(predicate::str::contains("1 hit "));
}

#[test]
fn text_check_exits_zero_on_warnings() {
    let dir = project();
    citrustool(dir.path())
        .arg("set")
        .arg(dir.path())
        .args([
            "NPC_Test.umsbt",
            "--label",
            "002",
            "--text",
            &"x".repeat(40),
        ])
        .assert()
        .success();
    citrustool(dir.path())
        .arg("check")
        .arg(dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains(format!(
            "{TALK} [English] #1: 1 line too wide (widest 400 of 320 px)"
        )))
        .stdout(predicate::str::contains("English is "))
        .stdout(predicate::str::contains(
            "checked 2 files: 1 line too wide, 1 size warning\n",
        ));
    std::fs::write(
        dir.path().join("0000/romfs/Script/Str/Broken.umsbt"),
        [1, 2],
    )
    .unwrap();
    citrustool(dir.path())
        .arg("check")
        .arg(dir.path())
        .assert()
        .failure()
        .stdout(predicate::str::contains(
            "error: 0000/romfs/Script/Str/Broken.umsbt",
        ));
}

#[test]
fn text_restore_file() {
    let dir = project();
    let before = std::fs::read(dir.path().join(TALK)).unwrap();
    citrustool(dir.path())
        .arg("restore")
        .arg(dir.path())
        .arg("NPC_Test.umsbt")
        .assert()
        .success()
        .stdout(predicate::str::contains("is as unpacked already"));
    citrustool(dir.path())
        .arg("set")
        .arg(dir.path())
        .args(["NPC_Test.umsbt", "--label", "001", "--text", "Changed"])
        .assert()
        .success();
    citrustool(dir.path())
        .arg("restore")
        .arg(dir.path())
        .args(["NPC_Test.umsbt", "--label", "001"])
        .assert()
        .success()
        .stdout(predicate::str::contains("restored message 0"));
    citrustool(dir.path())
        .arg("restore")
        .arg(dir.path())
        .arg("NPC_Test.umsbt")
        .assert()
        .success()
        .stdout(predicate::str::contains("restored"));
    assert_eq!(std::fs::read(dir.path().join(TALK)).unwrap(), before);
}

#[test]
fn text_check_goes_on_past_a_broken_backup() {
    let dir = project();
    citrustool(dir.path())
        .arg("set")
        .arg(dir.path())
        .args(["NPC_Test.umsbt", "--label", "001", "--text", "Hi"])
        .assert()
        .success();
    std::fs::write(dir.path().join(".citrus/text/original").join(TALK), [1, 2]).unwrap();
    citrustool(dir.path())
        .arg("check")
        .arg(dir.path())
        .assert()
        .failure()
        .stdout(predicate::str::contains(format!(
            "error: {TALK}: its original"
        )))
        .stdout(predicate::str::contains("checked 2 files"));
}

#[test]
fn a_bare_output_name_inside_the_project_is_refused() {
    let dir = project();
    citrustool(dir.path())
        .current_dir(dir.path().join("0000/romfs"))
        .args(["export"])
        .arg(dir.path())
        .args(["-o", "x.csv"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("inside the project"));
    assert!(!dir.path().join("0000/romfs/x.csv").exists());
}

#[test]
fn a_flow_shows_changes_with_apply_and_grows() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("citrus.toml"),
        "[[content]]\nfolder = \"0000\"\n",
    )
    .unwrap();
    let flow = "0000/romfs/Script/Flow/a.msbf";
    let file = dir.path().join(flow);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let before = citrustool_text::testing::flow_bytes(
        &[
            ([4, 0xFF], [0, 0], 1, [0, 0, 0]),
            ([2, 5], [0, 0], 0xFFFF, [9, 1, 0]),
            ([1, 0xFF], [0, 0], 0xFFFF, [7, 8, 0]),
        ],
        &[2],
        &[("start", 0)],
    );
    std::fs::write(&file, &before).unwrap();
    let run = |args: &[&str]| {
        let mut c = assert_cmd::Command::cargo_bin("citrustool").unwrap();
        c.args(["text", "flow", args[0]])
            .arg(dir.path())
            .arg(flow)
            .args(&args[1..]);
        c
    };
    run(&["show"])
        .assert()
        .success()
        .stdout(predicates::str::contains("entry start: node 0"))
        .stdout(predicates::str::contains("branch   -> 2"))
        .stdout(predicates::str::contains("file 7 message 8"))
        .stdout(predicates::str::contains("3 nodes, 1 entry"));
    run(&["edit", "--node", "0", "--next", "end"])
        .assert()
        .success()
        .stdout(predicates::str::contains("not written"));
    assert_eq!(std::fs::read(&file).unwrap(), before);
    run(&["edit", "--node", "0", "--next", "end", "--apply"])
        .assert()
        .success();
    run(&["edit", "--node", "1", "--case", "0", "--to", "0", "--apply"])
        .assert()
        .success();
    run(&["edit", "--node", "0", "--next", "9"])
        .assert()
        .failure()
        .stderr(predicates::str::contains("does not exist"));
    run(&["edit", "--node", "1", "--next", "0"])
        .assert()
        .failure()
        .stderr(predicates::str::contains("by its cases"));
    run(&["add", "--kind", "event", "--a", "3", "--apply"])
        .assert()
        .success()
        .stdout(predicates::str::contains("node 3 added"));
    run(&["add", "--kind", "branch", "--cases", "0,end", "--apply"])
        .assert()
        .success();
    run(&["show"])
        .assert()
        .success()
        .stdout(predicates::str::contains("event 3"))
        .stdout(predicates::str::contains("5 nodes"));
    run(&["add", "--kind", "nonsense"]).assert().failure();
    assert_cmd::Command::cargo_bin("citrustool")
        .unwrap()
        .args(["text", "restore"])
        .arg(dir.path())
        .arg(flow)
        .assert()
        .success();
    assert_eq!(std::fs::read(&file).unwrap(), before);
}

#[test]
fn a_plain_file_shows_and_changes_with_apply() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("citrus.toml"),
        "[[content]]\nfolder = \"0000\"\n",
    )
    .unwrap();
    let file = "0000/romfs/face/a.txt";
    std::fs::create_dir_all(dir.path().join("0000/romfs/face")).unwrap();
    std::fs::write(dir.path().join(file), b"// x\r\nA=1\r\n").unwrap();
    let run = |args: &[&str]| {
        let mut c = assert_cmd::Command::cargo_bin("citrustool").unwrap();
        c.args(["text", "plain", args[0]])
            .arg(dir.path())
            .args(&args[1..]);
        c
    };
    run(&["list"])
        .assert()
        .success()
        .stdout(predicates::str::contains(file));
    run(&["show", file])
        .assert()
        .success()
        .stdout(predicates::str::contains("A=1"));
    let new = dir.path().join("new.txt");
    std::fs::write(&new, "// x\r\nA=2\r\n").unwrap();
    let new = new.to_str().unwrap();
    run(&["set", file, new])
        .assert()
        .success()
        .stdout(predicates::str::contains("would change (UTF-8)"));
    run(&["set", file, new, "--apply"]).assert().success();
    run(&["show", file])
        .assert()
        .success()
        .stdout(predicates::str::contains("A=2"));
}

#[test]
fn hex_shows_writes_with_apply_and_restores() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("citrus.toml"),
        "[[content]]\nfolder = \"0000\"\n",
    )
    .unwrap();
    let file = "0000/romfs/Param/a.bin";
    std::fs::create_dir_all(dir.path().join("0000/romfs/Param")).unwrap();
    std::fs::write(dir.path().join(file), b"ABCDEFGH").unwrap();
    let run = |args: &[&str]| {
        let mut c = assert_cmd::Command::cargo_bin("citrustool").unwrap();
        c.args(["hex", args[0]]).arg(dir.path()).args(&args[1..]);
        c
    };
    run(&["show", file])
        .assert()
        .success()
        .stdout(predicates::str::contains("00000000  41 42 43"));
    run(&["set", file, "--offset", "0x2", "--bytes", "7a 7a"])
        .assert()
        .success()
        .stdout(predicates::str::contains("would change"));
    assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), b"ABCDEFGH");
    run(&[
        "set", file, "--offset", "0x2", "--bytes", "7a 7a", "--apply",
    ])
    .assert()
    .success();
    assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), b"ABzzEFGH");
    run(&["set", file, "--offset", "7", "--bytes", "00 00"])
        .assert()
        .failure()
        .stderr(predicates::str::contains("past the end"));
    run(&["restore", file]).assert().success();
    assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), b"ABCDEFGH");
}

#[test]
fn a_course_layout_is_drawn_as_a_map() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("citrus.toml"),
        "[[content]]\nfolder = \"0000\"\n",
    )
    .unwrap();
    let file = "0000/romfs/a.kmp";
    std::fs::create_dir_all(dir.path().join("0000/romfs")).unwrap();
    let course = citrustool_text::testing::course_bytes(3100);
    std::fs::write(dir.path().join(file), &course).unwrap();
    let out = tempfile::tempdir().unwrap();
    let png = out.path().join("map.png");
    let run = |to: &std::path::Path, more: &[&str]| {
        let mut c = assert_cmd::Command::cargo_bin("citrustool").unwrap();
        c.args(["text", "plain", "map"])
            .arg(dir.path())
            .args([file, "--size", "64", "-o"])
            .arg(to)
            .args(more);
        c
    };
    run(&png, &[])
        .assert()
        .success()
        .stdout(predicates::str::contains("Driver route: 2"))
        .stdout(predicates::str::contains("no ground"));
    let first = std::fs::read(&png).unwrap();
    assert!(first.starts_with(b"\x89PNG"));
    run(&png, &[]).assert().failure();
    run(&png, &["--force", "--light", "--layers", "cameras,areas"])
        .assert()
        .success()
        .stdout(predicates::str::contains("Cameras: 1"));
    assert_ne!(std::fs::read(&png).unwrap(), first);
    run(&png, &["--layers", "roads"]).assert().failure();
    run(&dir.path().join("0000/romfs/map.png"), &[])
        .assert()
        .failure()
        .stderr(predicates::str::contains("lies inside the project"));
    assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), course);
}
