//! Opt-in check of the TUI on a real title: info, verify, extract and an identical build of the
//! smallest test CIA (the ACNL update), driven headless through `App`.
//!
//! ```text
//! CITRUSTOOL_DUMP_DIR="$HOME/.config/citrustool/dumps/<dump-folder>" \
//! CITRUSTOOL_CIA_DIR="$PWD/samples" \
//! cargo test --release -p citrustool-tui --test tui_real -- --ignored --nocapture
//! ```
//!
//! The CIA is linked into a temporary folder, so nothing is written beside it. It prints only the
//! title ID and the time.

#![cfg(unix)]

use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use citrus_core::keys::{ConsoleDump, KeyFileFormat, derive_keys, write_key_file};
use citrus_core::output::{WriteOptions, write_file_atomic};
use citrustool_tui::app::{App, Screen};
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

fn env_path(name: &str) -> PathBuf {
    match std::env::var_os(name) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => panic!("{name} is not set; see the documentation of tests/tui_real.rs"),
    }
}

fn key(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn report_ok(app: &App, what: &str) {
    match &app.screen {
        Screen::Report {
            outcome: Ok(outcome),
            ..
        } => assert!(outcome.ok(), "{what}: {:?}", outcome.failure),
        Screen::Report {
            outcome: Err(err), ..
        } => panic!("{what}: {err}"),
        _ => panic!("{what}: no report"),
    }
}

#[test]
#[ignore = "needs CITRUSTOOL_DUMP_DIR and CITRUSTOOL_CIA_DIR; run with --release -- --ignored"]
fn tui_handles_a_real_title() {
    let started = Instant::now();
    let keys = derive_keys(
        &ConsoleDump::load(&env_path("CITRUSTOOL_DUMP_DIR")).expect("the dump folder loads"),
    )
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
    let cia = fs::read_dir(env_path("CITRUSTOOL_CIA_DIR"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.extension().is_some_and(|e| e == "cia")
                && p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("0004000E00198F00"))
        })
        .expect("the ACNL update CIA is in CITRUSTOOL_CIA_DIR");
    let dir = temp.path().join("titles");
    fs::create_dir(&dir).unwrap();
    std::os::unix::fs::symlink(&cia, dir.join("update.cia")).unwrap();

    let mut app = App::new(dir.clone(), Some(key_file));
    app.run_now = true;
    while app.browser.selected().unwrap().name != "update.cia" {
        app.handle(key(KeyCode::Down));
    }
    app.handle(key(KeyCode::Char('i')));
    report_ok(&app, "info");
    app.handle(key(KeyCode::Esc));
    app.handle(key(KeyCode::Char('v')));
    report_ok(&app, "verify");
    app.handle(key(KeyCode::Esc));
    app.handle(key(KeyCode::Char('x')));
    app.handle(key(KeyCode::Enter));
    report_ok(&app, "extract");
    app.handle(key(KeyCode::Esc));
    // the project is named after the title: the update's name, kind and version
    let project = app.browser.selected().unwrap().name.clone();
    assert!(project.ends_with("Update v6.1.0/"), "{project}");
    app.handle(key(KeyCode::Char('b')));
    // an unchanged project built for the console is the source again
    app.handle(key(KeyCode::Up));
    app.handle(key(KeyCode::Right));
    app.handle(key(KeyCode::Enter));
    report_ok(&app, "build");
    let built = dir.join(format!("{}-build.cia", project.trim_end_matches('/')));
    assert!(
        fs::read(&built).unwrap() == fs::read(&cia).unwrap(),
        "the build differs from the source"
    );
    println!(
        "0004000E00198F00: info, verify, extract and identical build through the TUI in {:.1} s",
        started.elapsed().as_secs_f64()
    );
}
