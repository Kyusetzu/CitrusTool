//! Opt-in check of the GUI on a real title: info, verify, extract and an identical build of the
//! smallest test CIA (the ACNL update), driven headless through `GuiState`.
//!
//! ```text
//! CITRUSTOOL_DUMP_DIR="$HOME/.config/citrustool/dumps/<dump-folder>" \
//! CITRUSTOOL_CIA_DIR="$PWD/samples" \
//! cargo test --release -p citrustool-gui --test gui_real -- --ignored --nocapture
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
use citrustool::front::guide::Target;
use citrustool::front::listing::EntryKind;
use citrustool_gui::state::{Form, GuiState, ResultLine};

fn env_path(name: &str) -> PathBuf {
    match std::env::var_os(name) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => panic!("{name} is not set; see the documentation of tests/gui_real.rs"),
    }
}

fn report_ok(state: &GuiState, what: &str) {
    let report = state
        .report
        .as_ref()
        .unwrap_or_else(|| panic!("{what}: no report"));
    assert!(
        matches!(report.result, ResultLine::None | ResultLine::Verified),
        "{what}: {:?}",
        report.result
    );
}

#[test]
#[ignore = "needs CITRUSTOOL_DUMP_DIR and CITRUSTOOL_CIA_DIR; run with --release -- --ignored"]
fn gui_handles_a_real_title() {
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

    let mut state = GuiState::new(dir.clone(), Some(key_file));
    state.run_now = true;
    state.drop_path(&dir.join("update.cia"));
    state.info();
    report_ok(&state, "info");
    state.verify();
    report_ok(&state, "verify");
    state.unpack();
    report_ok(&state, "extract");
    let project = state.listing.selected().unwrap().clone();
    assert_eq!(project.kind, EntryKind::Project, "{}", project.name);
    // an unchanged project built for the console is the source again
    state.sync_form();
    match state.form.as_mut() {
        Some(Form::Build(request)) => Target::Console.apply(request),
        _ => panic!("no build form for {}", project.name),
    }
    state.build();
    report_ok(&state, "build");
    let built = state.built.clone().expect("a finished build");
    assert!(
        fs::read(&built.output).unwrap() == fs::read(&cia).unwrap(),
        "the build differs from the source"
    );
    println!(
        "0004000E00198F00: info, verify, extract and identical build through the GUI in {:.1} s",
        started.elapsed().as_secs_f64()
    );
}
