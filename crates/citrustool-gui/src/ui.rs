//! Drawing the GUI state: a top bar, the folder list on the left, the report in the middle and
//! the actions with the status at the bottom.

use eframe::egui::{self, Color32, RichText, Ui};

use crate::state::{GuiDialog, GuiState, ResultLine, ScrollTo, Status};
use citrus_core::detect::FileKind;
use citrustool::front::listing::EntryKind;
use citrustool::front::requests::{BUILD_MODES, BuildKind, BuildMode};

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
    dialog(ui, state);
}

/// What the user did in the dialog this frame.
enum DialogAction {
    None,
    Run,
    Close,
}

/// The open extract or build dialog, as a modal window.
fn dialog(ui: &mut Ui, state: &mut GuiState) {
    let browse_dir = state.listing.dir.clone();
    let Some(dialog) = &mut state.dialog else {
        return;
    };
    let mut action = DialogAction::None;
    let modal = egui::Modal::new(egui::Id::unique("citrustool-dialog")).show(ui.ctx(), |ui| {
        ui.set_width(640.0);
        match dialog {
            GuiDialog::Extract(request) => {
                ui.heading(format!("Extract {}", request.source.display()));
                ui.horizontal(|ui| {
                    let label = ui.label("Output");
                    ui.add(egui::TextEdit::singleline(&mut request.output).desired_width(460.0))
                        .labelled_by(label.id);
                    if ui.button("Browse…").clicked()
                        && let Some(dir) = rfd::FileDialog::new()
                            .set_directory(&browse_dir)
                            .pick_folder()
                    {
                        request.output = dir.display().to_string();
                    }
                });
                ui.checkbox(&mut request.replace, "Replace if it exists");
            }
            GuiDialog::Build(request) => {
                ui.heading(format!("Build {}", request.project.display()));
                ui.horizontal(|ui| {
                    let label = ui.label("Output");
                    if ui
                        .add(egui::TextEdit::singleline(&mut request.output).desired_width(460.0))
                        .labelled_by(label.id)
                        .changed()
                    {
                        request.edited = true;
                    }
                    if ui.button("Browse…").clicked()
                        && let Some(file) = rfd::FileDialog::new()
                            .set_directory(&browse_dir)
                            .save_file()
                    {
                        request.output = file.display().to_string();
                        request.edited = true;
                    }
                });
                egui::ComboBox::from_label("Crypto")
                    .selected_text(mode_label(request.mode))
                    .show_ui(ui, |ui| {
                        for mode in BUILD_MODES {
                            ui.selectable_value(&mut request.mode, mode, mode_label(mode));
                        }
                    });
                let mut kind = request.kind;
                egui::ComboBox::from_label("Build as")
                    .selected_text(kind_choice(kind))
                    .show_ui(ui, |ui| {
                        for choice in request.kinds() {
                            ui.selectable_value(&mut kind, choice, kind_choice(choice));
                        }
                    });
                if kind != request.kind {
                    request.set_kind(kind);
                }
                ui.checkbox(&mut request.replace, "Replace if it exists");
                ui.checkbox(&mut request.verify, "Verify after building");
            }
        }
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("Run").clicked() {
                action = DialogAction::Run;
            }
            if ui.button("Cancel").clicked() {
                action = DialogAction::Close;
            }
        });
    });
    if modal.should_close() && matches!(action, DialogAction::None) {
        action = DialogAction::Close;
    }
    match action {
        DialogAction::None => {}
        DialogAction::Run => state.run_dialog(),
        DialogAction::Close => state.dialog = None,
    }
}

fn mode_label(mode: BuildMode) -> &'static str {
    match mode {
        BuildMode::Auto => "as build decides (unchanged: like the source)",
        BuildMode::NoCrypto => "unencrypted (--no-crypto)",
        BuildMode::KeepCrypto => "like the source (--keep-crypto)",
    }
}

fn kind_choice(kind: BuildKind) -> &'static str {
    match kind {
        BuildKind::Same => "the project's own kind",
        BuildKind::Cia => "CIA (--as cia)",
        BuildKind::Cci => "CCI (--as cci)",
    }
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
    let navigation = [
        egui::Key::ArrowDown,
        egui::Key::ArrowUp,
        egui::Key::PageDown,
        egui::Key::PageUp,
        egui::Key::Home,
        egui::Key::End,
    ];
    if navigation.into_iter().any(pressed) {
        state.reveal_selection = true;
    }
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
        // a typed path also works where no native folder dialog is available
        let label = ui.label("Folder");
        let field = ui
            .add(egui::TextEdit::singleline(&mut state.path_input).desired_width(f32::INFINITY))
            .labelled_by(label.id);
        if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            state.open_typed();
        } else if !field.has_focus() {
            state.path_input = state.listing.dir.display().to_string();
        }
    });
    ui.horizontal(|ui| {
        let start = state
            .keys
            .as_ref()
            .and_then(|k| k.parent().map(std::path::Path::to_path_buf))
            .or_else(|| {
                citrus_core::keys::default_key_file()
                    .and_then(|f| f.parent().map(std::path::Path::to_path_buf))
            })
            .unwrap_or_else(|| state.listing.dir.clone());
        if ui.button("Key file…").clicked()
            && let Some(file) = rfd::FileDialog::new().set_directory(start).pick_file()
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

/// The height of one folder-list row: what a selectable label takes, so `show_rows` lays rows
/// out exactly where they are drawn.
pub fn folder_row_height(spacing: &egui::style::Spacing) -> f32 {
    spacing.interact_size.y
}

fn folder_list(ui: &mut Ui, state: &mut GuiState) {
    let row = folder_row_height(ui.spacing());
    let mut clicked = None;
    let mut activated = None;
    let mut area = egui::ScrollArea::vertical().auto_shrink(false);
    if std::mem::take(&mut state.reveal_selection) {
        // only visible rows are laid out, so the selection is scrolled to explicitly
        let pitch = row + ui.spacing().item_spacing.y;
        let middle = (ui.available_height() / 2.0).max(0.0);
        area =
            area.vertical_scroll_offset((pitch * state.listing.selected as f32 - middle).max(0.0));
    }
    area.show_rows(ui, row, state.listing.entries.len(), |ui, rows| {
        for i in rows {
            let entry = &state.listing.entries[i];
            ui.horizontal(|ui| {
                ui.set_height(row);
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
    });
    if let Some(i) = clicked {
        state.listing.selected = i;
        state.listing.resolve_selected();
    }
    if let Some(i) = activated {
        state.activate(i);
    }
}

/// The height of one report line, the same in drawing and in `show_rows` (as for the folder
/// list), so long reports scroll exactly.
pub fn report_row_height(style: &egui::Style) -> f32 {
    style.spacing.interact_size.y
}

fn report(ui: &mut Ui, state: &mut GuiState) {
    let jump = state.scroll_to.take();
    let Some(report) = &state.report else {
        ui.label("Select a title or a project, then choose an action below.");
        return;
    };
    let mut clicked = None;
    ui.horizontal(|ui| {
        ui.heading(&report.title);
        if ui.button("Copy").clicked() {
            ui.ctx().copy_text(report.text());
        }
        if ui.button("Top").clicked() {
            clicked = Some(ScrollTo::Top);
        }
        if ui.button("Bottom").clicked() {
            clicked = Some(ScrollTo::Bottom);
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
    // only the visible rows are laid out, so a report of any length draws quickly
    let row = report_row_height(ui.style());
    let mut area = egui::ScrollArea::both().auto_shrink(false);
    match jump {
        Some(ScrollTo::Top) => area = area.vertical_scroll_offset(0.0),
        Some(ScrollTo::Bottom) => {
            let pitch = row + ui.spacing().item_spacing.y;
            area = area.vertical_scroll_offset(pitch * report.lines.len() as f32);
        }
        None => {}
    }
    area.show_rows(ui, row, report.lines.len(), |ui, rows| {
        for line in &report.lines[rows] {
            ui.horizontal(|ui| {
                ui.set_height(row);
                ui.label(RichText::new(line).monospace());
            });
        }
    });
    // a jump clicked now is applied on the next frame
    if clicked.is_some() {
        state.scroll_to = clicked;
        ui.ctx().request_repaint();
    }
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
            let closing = if state.is_closing() {
                " (cancelling to close)"
            } else {
                ""
            };
            ui.label(format!("{what} … {}s{closing}", elapsed.as_secs()));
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

    use citrus_core::output::Cancel;

    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    pub(crate) use citrustool::front::testing::{Fixture, fixture};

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

    #[test]
    fn info_report_shows_the_cli_text() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Info").click();
        harness.run();
        assert!(
            harness
                .query_all_by_label_contains("0004000000ABC000")
                .next()
                .is_some()
        );
        assert!(
            harness
                .query_all_by_label_contains("Title ID")
                .next()
                .is_some()
        );
    }

    #[test]
    fn verify_marks_problems() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Verify").click();
        harness.run();
        harness.get_by_label("verified");
        let mut bytes = std::fs::read(f.dir.path().join("game.cia")).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 0xFF;
        std::fs::write(f.dir.path().join("game.cia"), bytes).unwrap();
        harness.get_by_label("Verify").click();
        harness.run();
        harness.get_by_label_contains("problems found");
    }

    #[test]
    fn notes_come_first() {
        let mut state = GuiState::new(".".into(), None);
        state.run_now = true;
        state.start("noting", |_| {
            citrustool::notes::note("note: from the action");
            Ok(citrustool::ops::Outcome {
                text: "done".into(),
                notes: Vec::new(),
                failure: None,
            })
        });
        let report = state.report.as_ref().unwrap();
        assert_eq!(report.notes, ["note: from the action"]);
        assert_eq!(report.lines, ["done"]);
        let harness = harness(state);
        harness.get_by_label("note: from the action");
    }

    #[test]
    fn worker_panic_is_an_error_report() {
        let mut state = GuiState::new(".".into(), None);
        state.start("boom", |_| panic!("kaputt"));
        for _ in 0..400 {
            state.tick();
            if state.running().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        match &state.report.as_ref().unwrap().result {
            ResultLine::Failed(text) => assert!(text.contains("kaputt"), "{text}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn huge_report_scrolls_to_its_end() {
        let mut state = GuiState::new(".".into(), None);
        state.run_now = true;
        let text: String = (0..70_000).map(|i| format!("line {i}\n")).collect();
        state.start("huge", move |_| {
            Ok(citrustool::ops::Outcome {
                text,
                notes: Vec::new(),
                failure: None,
            })
        });
        let mut harness = harness(state);
        assert!(harness.query_by_label("line 69999").is_none());
        harness.get_by_label("Bottom").click();
        // the jump scrolls with an animation over a few frames
        harness.run_steps(20);
        harness.get_by_label("line 69999");
        let started = std::time::Instant::now();
        harness.step();
        assert!(started.elapsed() < std::time::Duration::from_millis(100));
    }

    #[test]
    fn closing_cancels_the_running_action() {
        let mut state = GuiState::new(".".into(), None);
        state.start("waiting", |cancel: &Cancel| {
            while !cancel.is_cancelled() {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            Err(citrus_core::build::BuildError::Cancelled.into())
        });
        assert!(!state.can_close());
        state.request_close();
        for _ in 0..400 {
            state.tick();
            if state.can_close() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(state.can_close());
    }

    #[test]
    fn extract_dialog_extracts_the_sample() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Extract…").click();
        harness.run();
        let default = f.dir.path().join("game").display().to_string();
        assert_eq!(
            harness.get_by_label("Output").value().as_deref(),
            Some(default.as_str())
        );
        harness.get_by_label("Run").click();
        harness.run();
        assert!(f.dir.path().join("game/citrus.toml").exists());
        assert!(
            harness
                .query_all_by_label_contains("extracted")
                .next()
                .is_some()
        );
        assert_eq!(harness.state().listing.selected().unwrap().name, "game/");
        assert!(harness.state().dialog.is_none());
    }

    #[test]
    fn build_dialog_builds_identically() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "project/"));
        harness.get_by_label("Build…").click();
        harness.run();
        harness.get_by_label("Run").click();
        harness.run();
        assert!(
            harness
                .query_all_by_label_contains("identical to the source")
                .next()
                .is_some()
        );
        assert!(
            std::fs::read(f.dir.path().join("project-build.cia")).unwrap()
                == std::fs::read(f.dir.path().join("game.cia")).unwrap()
        );
    }

    #[test]
    fn dialog_targets_follow_the_cli_rules() {
        let f = fixture();
        std::fs::create_dir(f.dir.path().join("game")).unwrap();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Extract…").click();
        harness.run();
        harness.get_by_label("Run").click();
        harness.run();
        assert!(matches!(
            harness.state().report.as_ref().unwrap().result,
            ResultLine::Failed(_)
        ));
        assert!(!f.dir.path().join("game/citrus.toml").exists());
        harness.get_by_label("Extract…").click();
        harness.run();
        harness.get_by_label("Replace if it exists").click();
        harness.run();
        harness.get_by_label("Run").click();
        harness.run();
        assert!(f.dir.path().join("game/citrus.toml").exists());

        let mut state = state_at(&f, "game/");
        state.build_dialog();
        match state.dialog.as_mut().unwrap() {
            crate::state::GuiDialog::Build(request) => {
                assert_ne!(
                    std::path::PathBuf::from(&request.output),
                    f.dir.path().join("game.cia")
                );
                request.output = "mod.cia".into();
            }
            _ => panic!("no build dialog"),
        }
        state.run_dialog();
        assert!(f.dir.path().join("mod.cia").exists());
        assert_eq!(state.listing.selected().unwrap().name, "mod.cia");
    }

    #[test]
    fn cancel_closes_the_dialog() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Extract…").click();
        harness.run();
        harness.get_by_label("Cancel").click();
        harness.run();
        assert!(harness.state().dialog.is_none());
        assert!(!f.dir.path().join("game").exists());
    }

    #[test]
    fn folder_rows_have_the_height_show_rows_assumes() {
        let f = fixture();
        let harness = harness(state_at(&f, ".."));
        let first = harness.get_by_label("..").rect();
        let second = harness.get_by_label("keys/").rect();
        let style = egui::Style::default();
        let pitch = folder_row_height(&style.spacing) + style.spacing.item_spacing.y;
        assert!(
            ((second.min.y - first.min.y) - pitch).abs() < 0.5,
            "rows are {} apart, show_rows assumes {pitch}",
            second.min.y - first.min.y
        );
    }

    #[test]
    fn keyboard_selection_scrolls_into_view() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..200 {
            std::fs::write(dir.path().join(format!("f{i:04}.bin")), b"x").unwrap();
        }
        let mut harness = harness(GuiState::new(dir.path().into(), None));
        assert!(harness.query_by_label("f0199.bin").is_none());
        harness.key_press(egui::Key::End);
        harness.run_steps(20);
        assert!(harness.query_by_label("f0199.bin").is_some());
        harness.key_press(egui::Key::Home);
        harness.run_steps(20);
        assert!(harness.query_by_label("f0000.bin").is_some());
    }

    #[test]
    fn drop_is_ignored_while_a_dialog_is_open() {
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        state.extract_dialog();
        state.drop_path(&f.dir.path().join("keys"));
        assert_eq!(state.listing.dir, f.dir.path());
        assert!(matches!(state.status, Some(Status::Info(_))));
    }

    #[test]
    fn a_typed_path_opens_a_folder() {
        let f = fixture();
        let mut state = state_at(&f, "..");
        state.path_input = f.dir.path().join("keys").display().to_string();
        state.open_typed();
        assert_eq!(state.listing.dir, f.dir.path().join("keys"));
        state.path_input = f.dir.path().join("nope").display().to_string();
        state.open_typed();
        assert_eq!(state.listing.dir, f.dir.path().join("keys"));
        assert!(matches!(state.status, Some(Status::Error(_))));
        let harness = harness(state);
        harness.get_by_label("Folder");
    }

    #[test]
    fn report_lines_have_the_height_show_rows_assumes() {
        let mut state = GuiState::new(".".into(), None);
        state.run_now = true;
        state.start("lines", |_| {
            Ok(citrustool::ops::Outcome {
                text: "first line\nsecond line\n".into(),
                notes: Vec::new(),
                failure: None,
            })
        });
        let harness = harness(state);
        let first = harness.get_by_label("first line").rect();
        let second = harness.get_by_label("second line").rect();
        let style = egui::Style::default();
        let row = report_row_height(&style);
        let pitch = row + style.spacing.item_spacing.y;
        assert!(
            ((second.min.y - first.min.y) - pitch).abs() < 0.01,
            "lines are {} apart, show_rows assumes {pitch}",
            second.min.y - first.min.y
        );
    }
}
