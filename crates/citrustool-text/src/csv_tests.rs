use super::*;
use crate::lms::Token;
use crate::testing::{msbt_bytes, msbt_raw, project_with, text, umsbt_bytes};

const TALK: &str = "0000/romfs/Script/Talk/A.umsbt";
const STR: &str = "0000/romfs/Script/Str/B.umsbt";

fn project() -> (tempfile::TempDir, TextProject) {
    let talk = umsbt_bytes(&[
        msbt_bytes(&[("001", "Hello, \"you\"\nthere"), ("002", "Bye")]),
        msbt_bytes(&[("001", "Hola"), ("002", "Adios")]),
    ]);
    let strings = umsbt_bytes(&[msbt_raw(None, &[text("Apple"), text("Pear")], &[])]);
    let dir = project_with(&[(TALK, talk), (STR, strings)]);
    let project = TextProject::open(dir.path(), Some(0x0004_0000_0019_8F00)).unwrap();
    (dir, project)
}

fn csv(dir: &tempfile::TempDir, rows: &[[&str; 6]]) -> std::path::PathBuf {
    let path = dir.path().join("in.csv");
    let mut text = write_record(&COLUMNS);
    for row in rows {
        text.push_str(&write_record(row));
    }
    std::fs::write(&path, text).unwrap();
    path
}

#[test]
fn records_quote_and_unquote() {
    let line = write_record(&["a", "b,c", "say \"hi\"", "two\nlines", ""]);
    assert_eq!(line, "a,\"b,c\",\"say \"\"hi\"\"\",\"two\nlines\",\r\n");
    let parsed = read_records(&format!("\u{feff}x,y\r\n{line}last,row")).unwrap();
    assert_eq!(parsed[0], (1, vec!["x".to_string(), "y".to_string()]));
    assert_eq!(parsed[1].0, 2);
    assert_eq!(
        parsed[1].1,
        vec!["a", "b,c", "say \"hi\"", "two\nlines", ""]
    );
    assert_eq!(parsed[2], (4, vec!["last".to_string(), "row".to_string()]));
    assert!(read_records("\"open").is_err());
}

#[test]
fn export_then_import_unchanged_changes_nothing() {
    let (_dir, project) = project();
    let far = tempfile::tempdir().unwrap();
    let out = far.path().join("all.csv");
    let exported = export(&project, &Scope::default(), &out, false).unwrap();
    assert_eq!(exported.rows, 6);
    assert!(exported.unreadable.is_empty());
    let report = import(&project, &out, true).unwrap();
    assert_eq!(report, ImportReport::default());
    // the file exists now: only with replace
    assert!(export(&project, &Scope::default(), &out, false).is_err());
    assert_eq!(
        export(
            &project,
            &Scope {
                class: Some("strings".into()),
                file: None
            },
            &out,
            true
        )
        .unwrap()
        .rows,
        2
    );
    assert_eq!(
        export(
            &project,
            &Scope {
                class: None,
                file: Some(TALK.into())
            },
            &out,
            true
        )
        .unwrap()
        .rows,
        4
    );
}

#[test]
fn import_dry_run_writes_nothing() {
    let (dir, project) = project();
    let before = std::fs::read(dir.path().join(TALK)).unwrap();
    let path = csv(&dir, &[[TALK, "English", "002", "1", "Bye", "Goodbye"]]);
    let report = import(&project, &path, false).unwrap();
    assert_eq!(
        report.changed,
        vec![RowRef {
            line: 2,
            file: TALK.into(),
            part: 0,
            index: 1
        }]
    );
    assert!(report.written.is_empty());
    assert_eq!(std::fs::read(dir.path().join(TALK)).unwrap(), before);
}

#[test]
fn import_applies_only_files_without_errors() {
    let (dir, project) = project();
    let path = csv(
        &dir,
        &[
            [TALK, "Spanish", "002", "1", "", "Chao"],
            [STR, "English", "", "0", "", "Apfel{"],
            [STR, "English", "", "1", "", "Birne"],
        ],
    );
    let report = import(&project, &path, true).unwrap();
    assert_eq!(report.written, vec![TALK.to_string()]);
    assert_eq!(report.skipped_files, vec![STR.to_string()]);
    assert_eq!(
        project.load(TALK).unwrap().parts[1].messages[1].plain_text(),
        "Chao"
    );
    assert_eq!(
        project.load(STR).unwrap().parts[0].messages[1].plain_text(),
        "Pear"
    );
    assert_eq!(report.errors.len(), 1);
    assert_eq!(report.errors[0].line, 3);
    assert!(
        report.errors[0].what.contains("line 1, column 6"),
        "{}",
        report.errors[0].what
    );
}

#[test]
fn import_reports_missing_file_changed_label_duplicate_and_bad_markup() {
    let (dir, project) = project();
    let path = csv(
        &dir,
        &[
            [
                "0000/romfs/Script/Talk/None.umsbt",
                "English",
                "001",
                "0",
                "",
                "x",
            ],
            [TALK, "English", "009", "0", "", "x"],
            [TALK, "Klingon", "001", "0", "", "x"],
            [TALK, "English", "001", "7", "", "x"],
            [TALK, "English", "001", "zero", "", "x"],
            [TALK, "English", "002", "1", "", "one"],
            [TALK, "English", "002", "1", "", "two"],
        ],
    );
    let report = import(&project, &path, true).unwrap();
    let lines: Vec<usize> = report.errors.iter().map(|e| e.line).collect();
    assert_eq!(lines, vec![2, 3, 4, 5, 6, 8], "{:?}", report.errors);
    assert!(report.errors[1].what.contains("label"));
    assert!(
        report.errors[5].what.contains("line 7"),
        "names the first row: {}",
        report.errors[5].what
    );
    assert!(report.written.is_empty());
    let bad_header = dir.path().join("bad.csv");
    std::fs::write(&bad_header, "file,text\r\n").unwrap();
    assert!(import(&project, &bad_header, false).is_err());
}

#[test]
fn original_column_comes_from_the_backup() {
    let (_dir, project) = project();
    let mut file = project.load(TALK).unwrap();
    file.parts[0].messages[1].set_tokens(vec![Token::Text("Later".into())]);
    project.save(TALK, &file).unwrap();
    let far = tempfile::tempdir().unwrap();
    let out = far.path().join("t.csv");
    export(
        &project,
        &Scope {
            class: None,
            file: Some(TALK.into()),
        },
        &out,
        false,
    )
    .unwrap();
    let rows = read_records(&std::fs::read_to_string(&out).unwrap()).unwrap();
    let row = &rows[2].1;
    assert_eq!(
        row,
        &vec![
            TALK.to_string(),
            "English".into(),
            "002".into(),
            "1".into(),
            "Bye".into(),
            "Later".into()
        ]
    );
}

#[test]
fn export_names_the_files_it_could_not_read() {
    let (dir, project) = project();
    std::fs::write(
        dir.path().join("0000/romfs/Script/Str/Broken.umsbt"),
        [1, 2, 3],
    )
    .unwrap();
    let far = tempfile::tempdir().unwrap();
    let out = far.path().join("all.csv");
    let report = export(&project, &Scope::default(), &out, false).unwrap();
    assert_eq!(report.rows, 6);
    assert_eq!(report.unreadable.len(), 1);
    assert!(report.unreadable[0].0.ends_with("Broken.umsbt"));
}

#[test]
fn crlf_inside_a_field_becomes_a_line_break() {
    let records = read_records("a,\"one\r\ntwo\rthree\"\r\n").unwrap();
    assert_eq!(records[0].1[1], "one\ntwo\nthree");
}

#[test]
fn rows_missing_columns_and_blank_lines() {
    let (dir, project) = project();
    let path = dir.path().join("in.csv");
    std::fs::write(
        &path,
        format!("file,part,label,index,original,text\r\n{TALK},English,002,1\r\n\r\n"),
    )
    .unwrap();
    let report = import(&project, &path, true).unwrap();
    assert_eq!(report.errors.len(), 1, "{:?}", report.errors);
    assert_eq!(report.errors[0].line, 2);
    assert!(
        report.errors[0].what.contains("column"),
        "{}",
        report.errors[0].what
    );
    assert_eq!(
        project.load(TALK).unwrap().parts[0].messages[1].plain_text(),
        "Bye"
    );
}

#[test]
fn import_takes_the_romfs_path_too() {
    let (dir, project) = project();
    let path = csv(
        &dir,
        &[["Script/Talk/A.umsbt", "English", "002", "1", "", "Later"]],
    );
    let report = import(&project, &path, true).unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(
        project.load(TALK).unwrap().parts[0].messages[1].plain_text(),
        "Later"
    );
}

#[test]
fn export_starts_with_a_bom_for_spreadsheets() {
    let (_dir, project) = project();
    let far = tempfile::tempdir().unwrap();
    let out = far.path().join("all.csv");
    export(&project, &Scope::default(), &out, false).unwrap();
    assert!(
        std::fs::read(&out)
            .unwrap()
            .starts_with(&[0xEF, 0xBB, 0xBF])
    );
}

#[test]
fn a_broken_backup_is_left_out_of_an_export() {
    let (dir, project) = project();
    let mut file = project.load(TALK).unwrap();
    file.parts[0].messages[1].set_tokens(vec![Token::Text("Later".into())]);
    project.save(TALK, &file).unwrap();
    std::fs::write(
        dir.path().join(crate::project::ORIGINALS).join(TALK),
        [1, 2],
    )
    .unwrap();
    let far = tempfile::tempdir().unwrap();
    let out = far.path().join("all.csv");
    let report = export(&project, &Scope::default(), &out, false).unwrap();
    assert_eq!(report.rows, 2, "the other file is still exported");
    assert_eq!(report.unreadable.len(), 1);
}

#[test]
fn an_export_into_the_project_is_refused() {
    let dir = crate::testing::project_with(&[(
        "0000/romfs/Script/a.msbt",
        crate::testing::msbt_bytes(&[("one", "Hello")]),
    )]);
    let p = crate::project::TextProject::open(dir.path(), None).unwrap();
    let inside = dir.path().join("0000/out.csv");
    let scope = Scope::default();
    assert!(export(&p, &scope, &inside, false).is_err());
}

#[test]
fn a_giant_csv_is_not_read_whole() {
    let dir = crate::testing::project_with(&[]);
    let p = crate::project::TextProject::open(dir.path(), None).unwrap();
    let csv = dir.path().join("big.csv");
    let file = std::fs::File::create(&csv).unwrap();
    file.set_len(MAX_CSV + 1).unwrap();
    let err = import(&p, &csv, false).unwrap_err().to_string();
    assert!(err.contains("larger than 512 MiB"), "{err}");
}

#[test]
fn quotes_that_are_text_never_swallow_what_follows() {
    let file = "0000/romfs/Script/a.msbt";
    let bytes = crate::testing::msbt_bytes(&[("one", "first"), ("two", "second"), ("three", "x")]);
    let dir = crate::testing::project_with(&[(file, bytes)]);
    let p = crate::project::TextProject::open(dir.path(), None).unwrap();
    let out = tempfile::tempdir().unwrap();
    let csv = out.path().join("t.csv");
    export(&p, &Scope::default(), &csv, false).unwrap();
    let rows = read_records(&std::fs::read_to_string(&csv).unwrap()).unwrap();
    // a program that joins cells without quoting any
    let plain = |sep: &str, texts: [&str; 3]| -> String {
        let mut rows = rows.clone();
        for (row, text) in rows.iter_mut().skip(1).zip(texts) {
            row.1[5] = text.to_string();
        }
        rows.iter().map(|(_, f)| f.join(sep) + "\n").collect()
    };
    let refused = |text: &str| {
        std::fs::write(&csv, text).unwrap();
        import(&p, &csv, true).unwrap_err().to_string()
    };
    for sep in ["\t", ";", ","] {
        let quoted_word = plain(sep, ["\"One\" done", "second", "x"]);
        assert!(refused(&quoted_word).contains("line 2"), "{sep:?}");
        // the quote that closes stands two rows on
        let over_rows = plain(sep, ["\"One", "second", "x\""]);
        let why = refused(&over_rows);
        assert!(
            why.contains("line 2") || why.contains("is not closed"),
            "{sep:?}: {why}"
        );
    }
    assert!(!p.files()[0].changed, "nothing was written");
    // text with quotes inside is fine either way
    std::fs::write(&csv, plain("\t", ["say \"hi\"", "second", "x"])).unwrap();
    let report = import(&p, &csv, false).unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(report.changed.len(), 1);
}

#[test]
fn a_csv_saved_with_semicolons_or_tabs_comes_back() {
    let file = "0000/romfs/Script/a.msbt";
    let bytes = crate::testing::msbt_bytes(&[("one", "Hello; you, \"there\"\nand")]);
    let dir = crate::testing::project_with(&[(file, bytes)]);
    let p = crate::project::TextProject::open(dir.path(), None).unwrap();
    let out = tempfile::tempdir().unwrap();
    let csv = out.path().join("t.csv");
    export(&p, &Scope::default(), &csv, false).unwrap();
    let rows = read_records(&std::fs::read_to_string(&csv).unwrap()).unwrap();
    for sep in [";", "\t", ","] {
        // as a spreadsheet writes it, with one message changed
        let line = |fields: &[String]| {
            let quoted = |f: &String| format!("\"{}\"", f.replace('"', "\"\""));
            fields.iter().map(quoted).collect::<Vec<_>>().join(sep) + "\r\n"
        };
        let mut changed = rows.clone();
        changed[1].1[5] = format!("Bye; you{sep}");
        let text: String = changed.iter().map(|(_, f)| line(f)).collect();
        std::fs::write(&csv, text).unwrap();
        let report = import(&p, &csv, false).unwrap();
        assert!(report.errors.is_empty(), "{sep:?}: {:?}", report.errors);
        assert_eq!(report.changed.len(), 1, "{sep:?}");
    }
}
