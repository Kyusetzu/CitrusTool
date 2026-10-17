//! Drawing the GUI state: a top bar, the folder list on the left, the report in the middle and
//! the actions with the status at the bottom.

use eframe::egui::{self, Color32, RichText, Ui};

use crate::state::{GuiState, ResultLine, Status};
use citrus_core::detect::FileKind;
use citrustool::front::listing::EntryKind;

/// Draws `state` into `ui` and applies what the user clicked, typed or dropped.
pub fn draw(ui: &mut Ui, state: &mut GuiState) {
    input(ui, state);
    egui::Panel::top("top").show(ui, |ui| top_bar(ui, state));
    egui::Panel::bottom("bottom").show(ui, |ui| bottom_bar(ui, state));
    egui::Panel::left("folder")
        .resizable(true)
        .default_size(380.0)
        .show(ui, |ui| folder_list(ui, state));
    egui::CentralPanel::default().show(ui, |ui| report(ui, state));
}

/// Dropped files and the folder list's keys. Keys only move the selection while no dialog is
/// open and no text field has the focus.
fn input(ui: &mut Ui, state: &mut GuiState) {
    let dropped: Vec<std::path::PathBuf> = ui.ctx().input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_path_buf())
            .filter(|p| !p.as_os_str().is_empty())
            .collect()
    });
    if let Some(path) = dropped.first() {
        state.drop_path(path);
    }
    if state.dialog.is_some() || ui.ctx().text_edit_focused() {
        return;
    }
    let pressed = |key| ui.ctx().input(|i| i.key_pressed(key));
    if pressed(egui::Key::ArrowDown) {
        state.listing.move_by(1);
    }
    if pressed(egui::Key::ArrowUp) {
        state.listing.move_by(-1);
    }
    if pressed(egui::Key::PageDown) {
        state.listing.move_by(20);
    }
    if pressed(egui::Key::PageUp) {
        state.listing.move_by(-20);
    }
    if pressed(egui::Key::Home) {
        state.listing.home();
    }
    if pressed(egui::Key::End) {
        state.listing.end();
    }
    if pressed(egui::Key::Enter) {
        let at = state.listing.selected;
        state.activate(at);
    }
}

fn top_bar(ui: &mut Ui, state: &mut GuiState) {
    ui.horizontal(|ui| {
        if ui.button("Up").clicked() {
            state.up();
        }
        if ui.button("Open folder…").clicked()
            && let Some(dir) = rfd::FileDialog::new()
                .set_directory(&state.listing.dir)
                .pick_folder()
        {
            state.open(dir);
        }
        ui.label(RichText::new(state.listing.dir.display().to_string()).monospace());
    });
    ui.horizontal(|ui| {
        if ui.button("Key file…").clicked()
            && let Some(file) = rfd::FileDialog::new().pick_file()
        {
            state.keys = Some(file);
        }
        let keys = state
            .keys
            .as_ref()
            .map_or_else(|| "default".to_string(), |p| p.display().to_string());
        ui.label(format!("keys: {keys}"));
    });
}

/// The kind column of the folder list.
pub fn kind_label(kind: &EntryKind) -> String {
    match kind {
        EntryKind::Parent | EntryKind::Folder | EntryKind::Other => String::new(),
        EntryKind::Project => "project".into(),
        EntryKind::Title(FileKind::Ncsd) => "CCI".into(),
        EntryKind::Title(FileKind::Ncch) => "NCCH".into(),
        EntryKind::Title(kind) => kind.to_string(),
        EntryKind::Unreadable(_) => "error".into(),
        EntryKind::Pending => "…".into(),
    }
}

fn folder_list(ui: &mut Ui, state: &mut GuiState) {
    let mut clicked = None;
    let mut activated = None;
    egui::ScrollArea::vertical().auto_shrink(false).show_rows(
        ui,
        18.0,
        state.listing.entries.len(),
        |ui, rows| {
            for i in rows {
                let entry = &state.listing.entries[i];
                ui.horizontal(|ui| {
                    let kind = kind_label(&entry.kind);
                    let colour = match entry.kind {
                        EntryKind::Title(_) => Color32::LIGHT_BLUE,
                        EntryKind::Unreadable(_) => Color32::LIGHT_RED,
                        _ => ui.visuals().weak_text_color(),
                    };
                    ui.add_sized(
                        [64.0, 16.0],
                        egui::Label::new(RichText::new(kind).color(colour)),
                    );
                    let mut name = RichText::new(&entry.name);
                    if entry.kind == EntryKind::Project {
                        name = name.strong();
                    }
                    let response = ui.selectable_label(state.listing.selected == i, name);
                    if let EntryKind::Unreadable(reason) = &entry.kind {
                        response.clone().on_hover_text(reason);
                    }
                    if response.double_clicked() {
                        activated = Some(i);
                    } else if response.clicked() {
                        clicked = Some(i);
                    }
                });
            }
        },
    );
    if let Some(i) = clicked {
        state.listing.selected = i;
        state.listing.resolve_selected();
    }
    if let Some(i) = activated {
        state.activate(i);
    }
}

fn report(ui: &mut Ui, state: &mut GuiState) {
    let Some(report) = &state.report else {
        ui.label("Select a title or a project, then choose an action below.");
        return;
    };
    ui.horizontal(|ui| {
        ui.heading(&report.title);
        if ui.button("Copy").clicked() {
            ui.ctx().copy_text(report.text());
        }
    });
    for note in &report.notes {
        ui.label(RichText::new(note).color(Color32::YELLOW));
    }
    match &report.result {
        ResultLine::None => {}
        ResultLine::Verified => {
            ui.label(RichText::new("verified").color(Color32::GREEN).strong());
        }
        ResultLine::Problems(problem) => {
            ui.label(RichText::new(format!("problems found: {problem}")).color(Color32::RED));
        }
        ResultLine::Failed(error) => {
            ui.label(RichText::new(error).color(Color32::RED));
        }
    }
    ui.separator();
    let row = ui.text_style_height(&egui::TextStyle::Monospace);
    egui::ScrollArea::both().auto_shrink(false).show_rows(
        ui,
        row,
        report.lines.len(),
        |ui, rows| {
            for line in &report.lines[rows] {
                ui.label(RichText::new(line).monospace());
            }
        },
    );
}

fn bottom_bar(ui: &mut Ui, state: &mut GuiState) {
    let (info, verify, extract, build) = state.enabled();
    ui.horizontal(|ui| {
        if ui.add_enabled(info, egui::Button::new("Info")).clicked() {
            state.info();
        }
        if ui
            .add_enabled(verify, egui::Button::new("Verify"))
            .clicked()
        {
            state.verify();
        }
        if ui
            .add_enabled(extract, egui::Button::new("Extract…"))
            .clicked()
        {
            state.extract_dialog();
        }
        if ui.add_enabled(build, egui::Button::new("Build…")).clicked() {
            state.build_dialog();
        }
        let idle = state.running().is_none();
        if ui.add_enabled(idle, egui::Button::new("Keys")).clicked() {
            state.keys_status();
        }
        ui.separator();
        if let Some((what, elapsed)) = state.running() {
            ui.spinner();
            ui.label(format!("{what} … {}s", elapsed.as_secs()));
            if ui.button("Cancel").clicked() {
                state.cancel();
            }
        } else {
            match &state.status {
                Some(Status::Info(text)) => {
                    ui.label(RichText::new(text).color(Color32::YELLOW));
                }
                Some(Status::Error(text)) => {
                    ui.label(RichText::new(text).color(Color32::RED));
                }
                None => {}
            }
        }
    });
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use citrus_core::keys::{KeyFileFormat, write_key_file};
    use citrus_core::output::Cancel;
    use citrus_core::test_support::cia::{CiaSpec, build_cia};
    use citrus_core::test_support::ncch::{NcchSpec, build_ncch_spec, dummy_keys};
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};
    use std::path::PathBuf;

    pub(crate) struct Fixture {
        pub dir: tempfile::TempDir,
        pub keys: PathBuf,
    }

    /// A folder with a sample CIA, a CXI, a project extracted from the CIA, a text file and a key
    /// file in `keys/`.
    pub(crate) fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let keys = dummy_keys();
        let root = dir.path();
        std::fs::write(
            root.join("game.cia"),
            build_cia(&CiaSpec::sample_with_romfs(&keys, false), &keys),
        )
        .unwrap();
        std::fs::write(
            root.join("app.cxi"),
            build_ncch_spec(&NcchSpec::sample_cxi_with_romfs(false), &keys),
        )
        .unwrap();
        std::fs::write(root.join("notes.txt"), b"hello").unwrap();
        std::fs::create_dir(root.join("keys")).unwrap();
        let key_file = root.join("keys/keys.txt");
        std::fs::write(&key_file, write_key_file(&keys, KeyFileFormat::Azahar)).unwrap();
        citrustool::ops::extract(
            &root.join("game.cia"),
            &root.join("project"),
            Some(&key_file),
            false,
            &Cancel::default(),
        )
        .unwrap();
        Fixture {
            dir,
            keys: key_file,
        }
    }

    pub(crate) fn harness(state: GuiState) -> Harness<'static, GuiState> {
        let mut harness = Harness::builder()
            .with_size(eframe::egui::vec2(1100.0, 700.0))
            .build_ui_state(|ui, state: &mut GuiState| draw(ui, state), state);
        harness.run();
        harness
    }

    pub(crate) fn state_at(f: &Fixture, name: &str) -> GuiState {
        let mut state = GuiState::new(f.dir.path().into(), Some(f.keys.clone()));
        state.run_now = true;
        state.listing.selected = state
            .listing
            .entries
            .iter()
            .position(|e| e.name == name)
            .unwrap();
        state
    }

    #[test]
    fn window_lists_the_folder() {
        let f = fixture();
        let harness = harness(state_at(&f, ".."));
        for label in [
            "game.cia",
            "project/",
            "notes.txt",
            "CIA",
            "project",
            "NCCH",
        ] {
            harness.get_by_label(label);
        }
    }

    #[test]
    fn buttons_follow_the_selection() {
        let f = fixture();
        let disabled = |h: &Harness<GuiState>, label: &str| {
            h.get_by_label(label).accesskit_node().is_disabled()
        };
        let harness = harness(state_at(&f, "game.cia"));
        assert!(!disabled(&harness, "Info") && !disabled(&harness, "Verify"));
        assert!(!disabled(&harness, "Extract…") && disabled(&harness, "Build…"));
        let harness = super::tests::harness(state_at(&f, "project/"));
        assert!(!disabled(&harness, "Build…") && disabled(&harness, "Extract…"));
    }

    #[test]
    fn keys_button_shows_a_missing_key_file() {
        let f = fixture();
        let mut state = state_at(&f, "..");
        state.keys = Some(f.dir.path().join("nope/keys.txt"));
        let mut harness = harness(state);
        harness.get_by_label("Keys").click();
        harness.run();
        harness.get_by_label_contains("no key file at");
    }

    #[test]
    fn double_click_opens_and_up_returns() {
        let f = fixture();
        let mut state = state_at(&f, "project/");
        let at = state.listing.selected;
        state.activate(at);
        assert_eq!(state.listing.dir, f.dir.path().join("project"));
        let mut harness = harness(state);
        harness.get_by_label("Up").click();
        harness.run();
        assert_eq!(harness.state().listing.dir, f.dir.path());
        assert_eq!(harness.state().listing.selected().unwrap().name, "project/");
    }

    #[test]
    fn keys_move_the_selection() {
        let f = fixture();
        let mut harness = harness(state_at(&f, ".."));
        harness.key_press(egui::Key::ArrowDown);
        harness.run();
        assert_eq!(harness.state().listing.selected().unwrap().name, "keys/");
        harness.key_press(egui::Key::End);
        harness.run();
        assert_eq!(
            harness.state().listing.selected().unwrap().name,
            "notes.txt"
        );
    }

    #[test]
    fn dropped_file_is_selected() {
        let f = fixture();
        let mut state = GuiState::new(f.dir.path().join("keys"), None);
        state.drop_path(&f.dir.path().join("game.cia"));
        assert_eq!(state.listing.dir, f.dir.path());
        assert_eq!(state.listing.selected().unwrap().name, "game.cia");
        state.drop_path(&f.dir.path().join("project"));
        assert_eq!(state.listing.dir, f.dir.path().join("project"));
    }

    #[test]
    fn large_and_odd_folders_stay_responsive() {
        use citrustool::front::listing::DETECT_AT_ONCE;
        let dir = tempfile::tempdir().unwrap();
        for i in 0..(DETECT_AT_ONCE + 300) {
            std::fs::write(dir.path().join(format!("f{i:04}.bin")), b"x").unwrap();
        }
        #[cfg(unix)]
        assert!(
            std::process::Command::new("mkfifo")
                .arg(dir.path().join("pipe"))
                .status()
                .unwrap()
                .success()
        );
        let started = std::time::Instant::now();
        let mut state = GuiState::new(dir.path().into(), None);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        #[cfg(unix)]
        assert!(
            state.listing.entries.iter().any(|e| e.name == "pipe"
                && e.kind == EntryKind::Unreadable("not a regular file".into()))
        );
        assert!(state.is_busy());
        while state.listing.has_pending() {
            state.tick();
        }
        assert!(!state.is_busy());
    }
}
