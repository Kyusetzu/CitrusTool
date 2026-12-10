//! The hex editor in the Files view: for a file of the RomFS that no sub-tool understands.

use eframe::egui::{self, RichText, Ui};

use crate::scheme::Roles;
use crate::state::{GuiState, Status};
use citrustool::front::hex;

use crate::icons::Icon;
use crate::widgets;

/// A file open in the hex editor.
pub struct OpenHex {
    pub project: std::path::PathBuf,
    pub path: String,
    pub bytes: Vec<u8>,
    /// Where the next bytes go.
    pub offset: usize,
    /// The bytes as typed.
    pub input: String,
    pub status: Option<Status>,
}

/// What the pane draws around its grid, and the rows the grid shows at least.
const REST: f32 = 250.0;
const ROWS: f32 = 4.0;

/// The file at `path` byte by byte, with a field to write bytes at an offset, in `room` points
/// of height.
pub(super) fn pane(
    ui: &mut Ui,
    roles: &Roles,
    state: &mut GuiState,
    project: &std::path::Path,
    path: &str,
    room: f32,
) {
    if state
        .hex
        .as_ref()
        .is_none_or(|h| h.path != path || h.project != project)
    {
        match hex::read(project, path) {
            Ok(bytes) => {
                state.hex = Some(OpenHex {
                    project: project.to_path_buf(),
                    path: path.to_string(),
                    bytes,
                    offset: 0,
                    input: String::new(),
                    status: None,
                });
            }
            Err(_) => return,
        }
    }
    let Some(open) = state.hex.as_mut() else {
        return;
    };
    let t = crate::look::of(ui);
    ui.add_space(6.0);
    super::texture_expert::heading(ui, "Bytes");
    ui.add_space(4.0);
    widgets::warning_card(
        ui,
        &t,
        "No tool reads this file. Changes keep its length; a wrong byte can break the game.",
    );
    ui.add_space(8.0);
    let rows = open.bytes.len().div_ceil(16);
    let line = ui.text_style_height(&egui::TextStyle::Monospace);
    let height = (room - REST).max(ROWS * line);
    super::section_card(ui, t.roles.surface_container_lowest, |ui| {
        // the lines of one label lie without gaps
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::both()
            .id_salt(("hex", path))
            .max_height(height)
            .auto_shrink([false, true])
            .show_rows(ui, line, rows, |ui, range| {
                let text = hex::dump(&open.bytes, range.start * 16, range.len() * 16);
                let text = RichText::new(text).monospace();
                ui.add(egui::Label::new(text).extend());
            });
    });
    let mut write = false;
    let mut restore = false;
    let idle = state.job_idle();
    let job = state.hex_job.then(|| state.progress_share());
    let Some(open) = state.hex.as_mut() else {
        return;
    };
    ui.add_space(8.0);
    super::editor::field_row(ui, |ui| {
        let name = ui.label("At");
        ui.add(super::number_input(
            egui::DragValue::new(&mut open.offset)
                .hexadecimal(8, false, false)
                .range(0..=open.bytes.len().saturating_sub(1)),
        ))
        .labelled_by(name.id);
        let name = ui.label("Bytes");
        ui.add(super::tall_text_input(
            egui::TextEdit::singleline(&mut open.input).desired_width(140.0),
        ))
        .labelled_by(name.id);
    });
    ui.add_space(4.0);
    // on a line of their own: the column can be narrow
    ui.horizontal_wrapped(|ui| {
        let hint = if idle {
            "Write these bytes at this place; the file's original is kept"
        } else {
            "An action is running"
        };
        if ui
            .add_enabled(idle, widgets::filled(&t, "Write").icon(Icon::Save))
            .on_hover_text(hint)
            .on_disabled_hover_text(hint)
            .clicked()
        {
            write = true;
        }
        if ui
            .add_enabled(
                idle,
                widgets::text(&t, "Restore original").icon(Icon::History),
            )
            .on_disabled_hover_text("An action is running")
            .clicked()
        {
            restore = true;
        }
    });
    if let Some(share) = job {
        ui.add_space(6.0);
        widgets::progress_bar(ui, &t, share.unwrap_or(0.0));
    }
    if write && packs_with_yaz0(&open.project, &open.path) {
        // packing Yaz0 again can take a while: a job with progress and Cancel
        match hex::parse_bytes(&open.input) {
            Ok(new) => {
                let (project, at, offset) = (open.project.clone(), open.path.clone(), open.offset);
                open.status = None;
                state.start_hex_save(project, at, offset, new);
            }
            Err(err) => open.status = Some(Status::Error(format!("Not written: {err}"))),
        }
        return;
    }
    if write {
        let result = hex::parse_bytes(&open.input).and_then(|new| {
            let none = &citrustool_archive::wrap::no_progress;
            hex::save_noting(&open.project, &open.path, open.offset, &new, none)
        });
        open.status = Some(match result {
            Ok(saved) => saved_status(saved),
            Err(err) => Status::Error(format!("Not written: {err}")),
        });
    }
    if restore {
        open.status = Some(match hex::restore_said(&open.project, &open.path) {
            Ok(line) => Status::Info(line.trim().to_string()),
            Err(err) => Status::Error(format!("Not restored: {err}")),
        });
    }
    if (write || restore)
        && let Ok(bytes) = hex::read(&open.project, &open.path)
    {
        open.bytes = bytes;
    }
    let wrote_path = (write || restore).then(|| open.path.clone());
    match &open.status {
        Some(Status::Info(line)) => {
            ui.label(RichText::new(line).color(roles.on_surface_variant));
        }
        Some(Status::Error(line)) => {
            ui.label(RichText::new(line).color(roles.warning));
        }
        None => {}
    }
    if let Some(path) = wrote_path {
        state.files_wrote = true;
        state.wrote_member(&path);
    }
}

/// Whether writing the member at `path` of `project` packs Yaz0 again: it or a container
/// holding it is stored Yaz0-packed, as the levels on its way are stored (read once per write).
fn packs_with_yaz0(project: &std::path::Path, path: &str) -> bool {
    path.contains(citrustool_archive::address::JOIN)
        && citrustool_archive::members::wraps(project, path)
            .is_ok_and(|w| w.contains(&Some(citrustool_archive::wrap::Wrap::Yaz0)))
}

impl GuiState {
    /// Whether no action runs, so a save may start one.
    pub(crate) fn job_idle(&self) -> bool {
        self.running().is_none()
    }

    /// Whether the running action rewrites a file of the project whole (a hex save, Archives
    /// Apply or another archive job): no tool may write while it runs.
    pub(crate) fn rewriting(&self) -> bool {
        self.running().is_some() && (self.hex_job || self.archive_job)
    }

    /// Writes `new` at `offset` of the member `path` of `project` as a job, its packing shown
    /// as progress; a Cancel leaves the file as it was.
    pub(crate) fn start_hex_save(
        &mut self,
        project: std::path::PathBuf,
        path: String,
        offset: usize,
        new: Vec<u8>,
    ) {
        if !self.job_idle() {
            return;
        }
        let progress = citrustool::deliver::Progress::default();
        let shown = progress.clone();
        // the member the line of the save goes to, whatever the pane shows by then
        if let Ok(mut slot) = self.hex_slot.lock() {
            *slot = Some((project.clone(), path.clone(), hex::Saved::default()));
        }
        let slot = self.hex_slot.clone();
        #[cfg(test)]
        let pause = self.save_pause.clone();
        self.hex_job = true;
        let file = citrustool_archive::address::top(&path).to_string();
        self.start_with(
            format!("write the bytes into {file}"),
            Some(shown),
            move |cancel| {
                let report = |done: u64, total: u64| {
                    progress.set_share(done, total);
                    #[cfg(test)]
                    while pause.load(std::sync::atomic::Ordering::SeqCst) && !cancel.is_cancelled()
                    {
                        std::thread::sleep(std::time::Duration::from_millis(2));
                    }
                    !cancel.is_cancelled()
                };
                let saved = hex::save_noting(&project, &path, offset, &new, &report)?;
                if let Ok(mut slot) = slot.lock()
                    && let Some(done) = slot.as_mut()
                {
                    done.2 = saved;
                }
                Ok(citrustool::ops::Outcome {
                    text: if saved.changed {
                        format!("{file} written")
                    } else {
                        format!("{file} holds these bytes")
                    },
                    ..Default::default()
                })
            },
        );
    }

    /// Takes a finished hex save (from [`GuiState::tick`]): `None` when it ended, `Some(None)`
    /// when it was cancelled, else why it failed.
    pub(crate) fn hex_done(&mut self, failed: Option<Option<String>>) {
        let done = self.hex_slot.lock().ok().and_then(|mut s| s.take());
        let saved = done
            .as_ref()
            .map(|(_, _, saved)| *saved)
            .unwrap_or_default();
        let wrote = saved.changed;
        // the line goes to the pane while it still shows that member
        if let Some(open) = self.hex.as_mut().filter(|o| {
            done.as_ref()
                .is_some_and(|(project, path, _)| o.project == *project && o.path == *path)
        }) {
            open.status = Some(match &failed {
                None => saved_status(saved),
                Some(None) => {
                    Status::Info("Cancelled: nothing was written, the file is as it was".into())
                }
                Some(Some(why)) => Status::Error(format!("Not written: {why}")),
            });
            if wrote && let Ok(bytes) = hex::read(&open.project, &open.path) {
                open.bytes = bytes;
            }
        }
        // the files are read again whichever file the pane shows now
        if let Some((_, path, hex::Saved { changed: true, .. })) = done {
            self.files_wrote = true;
            self.wrote_member(&path);
        }
    }
}

/// The line of a hex save that ended: written (and stored unpacked, when BLZ could not shrink
/// the bytes) or nothing changed.
fn saved_status(saved: hex::Saved) -> Status {
    match saved {
        hex::Saved {
            changed: true,
            stored_unpacked: true,
        } => Status::Info(format!(
            "Written; {}; Restore original brings the file back",
            hex::STORED_UNPACKED
        )),
        hex::Saved { changed: true, .. } => {
            Status::Info("Written; Restore original brings the file back".into())
        }
        _ => Status::Info("Nothing changes: the file holds these bytes".into()),
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::kittest::Queryable;

    use super::super::tests::{fixture, harness, state_at};

    #[test]
    fn every_view_renders_in_light() {
        let f = fixture();
        let file = f.dir.path().join("project/0000/romfs/Param/a.bin");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"ABCDEFGH").unwrap();
        let mut h = harness(state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("a.bin").click();
        h.run();
        super::super::tests::to_light(&mut h);
        super::super::tests::assert_reads_in_light(&h, &["00000000  41 42 43", "Write"]);
    }

    #[test]
    fn a_bch_opens_in_hex_with_a_note() {
        let f = fixture();
        let file = f.dir.path().join("project/0000/romfs/Model/a.bch");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"BCH\0ABCD").unwrap();
        let mut h = harness(state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("a.bch").click();
        h.run();
        assert!(
            h.query_by_label("Model cannot read this BCH yet; it opens in hex.")
                .is_some()
        );
        assert!(h.query_by_label_contains("00000000  42 43 48").is_some());
    }

    #[test]
    fn a_bflim_texture_cannot_read_opens_in_hex_with_a_note() {
        use citrustool_texture::pica::Format;
        let f = fixture();
        let file = f.dir.path().join("project/0000/romfs/ui/a.bflim");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let mut bad = citrustool_texture::testing::flim_bytes(8, 8, Format::L8, 0);
        let at = bad.len() - 0x14 + 15;
        bad[at] = 1;
        std::fs::write(&file, &bad).unwrap();
        let mut h = harness(state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("a.bflim").click();
        h.run();
        assert!(
            h.query_by_label("Texture cannot read this BFLIM; it opens in hex.")
                .is_some()
        );
        assert!(h.state().hex.is_some(), "it is in the hex editor");
    }

    #[test]
    fn a_file_no_tool_reads_opens_in_the_hex_editor() {
        let f = fixture();
        let file = f.dir.path().join("project/0000/romfs/Param/a.bin");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"ABCDEFGH").unwrap();
        let mut h = harness(state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("a.bin").click();
        h.run();
        assert!(h.query_by_label_contains("00000000  41 42 43").is_some());
        {
            let open = h.state_mut().hex.as_mut().unwrap();
            open.offset = 2;
            open.input = "7a 7a".into();
        }
        h.run();
        h.get_by_label("Write").click();
        h.run();
        assert_eq!(std::fs::read(&file).unwrap(), b"ABzzEFGH");
        h.get_by_label("Restore original").click();
        h.run();
        assert_eq!(std::fs::read(&file).unwrap(), b"ABCDEFGH");
    }

    const NOTE: &str =
        "No tool reads this file. Changes keep its length; a wrong byte can break the game.";

    /// `name` (a file of `bytes`) open in the hex editor in a window of `size`.
    fn opened(
        f: &super::super::tests::Fixture,
        name: &str,
        bytes: &[u8],
        size: eframe::egui::Vec2,
    ) -> egui_kittest::Harness<'static, crate::state::GuiState> {
        let file = f.dir.path().join("project/0000/romfs").join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, bytes).unwrap();
        let mut state = state_at(f, "project/");
        state.sync_form();
        state.open_files(Some(format!("0000/romfs/{name}")));
        state.tick();
        let mut h = super::super::tests::harness_sized(state, 0.25, size);
        h.run_steps(6);
        h
    }

    #[test]
    fn hex_note_is_an_info_card() {
        use super::super::tests::{painted_rects, roles_in};
        use eframe::egui::Theme;
        for theme in [Theme::Light, Theme::Dark] {
            let f = fixture();
            let size = eframe::egui::vec2(1280.0, 800.0);
            let mut h = opened(&f, "Param/a.bin", b"ABCDEFGH", size);
            h.state_mut().theme = theme.into();
            h.ctx.set_theme(theme);
            h.run();
            let r = roles_in(&h.ctx, theme);
            let drawn = painted_rects(&h.output().shapes);
            let under = |label: &str, fill| {
                let text = h.get_by_label_contains(label).rect();
                drawn
                    .iter()
                    .any(|(rect, c)| *c == fill && rect.contains_rect(text))
            };
            // a risk, in words and with the warning symbol and tone
            let note = h.get_by_label_contains(NOTE).rect();
            h.get_by_label("Warning");
            let edged = h.output().shapes.iter().any(|s| match &s.shape {
                eframe::egui::Shape::Rect(b) => {
                    b.stroke.color == r.warning && b.rect.contains_rect(note)
                }
                _ => false,
            });
            assert!(edged, "{theme:?}");
            let grid = r.surface_container_lowest;
            assert!(under("00000000  41 42 43", grid), "{theme:?}");
            // what no tool reads is an info card
            let mut h = opened(&f, "Model/a.bch", b"BCH\0ABCD", size);
            h.state_mut().theme = theme.into();
            h.ctx.set_theme(theme);
            h.run();
            let note = h
                .get_by_label("Model cannot read this BCH yet; it opens in hex.")
                .rect();
            let drawn = painted_rects(&h.output().shapes);
            assert!(
                drawn
                    .iter()
                    .any(|(rect, c)| *c == r.secondary_container && rect.contains_rect(note)),
                "{theme:?}"
            );
        }
    }

    #[test]
    fn the_hex_editor_is_reached_whole_in_a_small_window() {
        use super::super::audio::tests::wheel_to;
        let f = fixture();
        let size = eframe::egui::vec2(640.0, 420.0);
        let bytes: Vec<u8> = (0..=255).cycle().take(4096).collect();
        let mut h = opened(&f, "Param/a.bin", &bytes, size);
        for label in ["Write", "Restore original"] {
            wheel_to(&mut h, label);
        }
        // a lower window keeps the focus where it was
        h.get_by_role_and_label(eframe::egui::accesskit::Role::TextInput, "Bytes")
            .focus();
        h.run();
        for size in [(1280.0, 800.0), (640.0, 420.0)] {
            h.set_size(size.into());
            h.run_steps(6);
            use egui_kittest::kittest::NodeT;
            let field = h.get_by_role_and_label(eframe::egui::accesskit::Role::TextInput, "Bytes");
            assert!(field.accesskit_node().is_focused(), "{size:?}");
        }
    }

    #[test]
    fn another_file_starts_at_its_top() {
        use super::super::audio::tests::wheel_to;
        let f = fixture();
        let other = f.dir.path().join("project/0000/romfs/Param/b.bin");
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::write(&other, b"12345678").unwrap();
        let size = eframe::egui::vec2(640.0, 420.0);
        let mut h = opened(&f, "Param/a.bin", b"ABCDEFGH", size);
        wheel_to(&mut h, "Restore original");
        h.state_mut()
            .open_files(Some("0000/romfs/Param/b.bin".into()));
        h.run_steps(6);
        let bar = h.get_by_label("Simple").rect().bottom();
        let seen = h
            .query_all_by_label("0000/romfs/Param/b.bin")
            .any(|n| n.rect().top() > bar);
        assert!(seen, "its path is in view");
    }

    #[test]
    fn the_last_row_is_reached_by_scrolling() {
        let f = fixture();
        let size = eframe::egui::vec2(1280.0, 800.0);
        let bytes: Vec<u8> = (0..=255).cycle().take(65_536).collect();
        let mut h = opened(&f, "Param/a.bin", &bytes, size);
        let at = h.get_by_label_contains("00000000  00 01").rect();
        h.hover_at(eframe::egui::pos2(at.left() + 60.0, at.top() + 20.0));
        h.event(eframe::egui::Event::MouseWheel {
            unit: eframe::egui::MouseWheelUnit::Point,
            delta: eframe::egui::vec2(0.0, -1_000_000.0),
            phase: eframe::egui::TouchPhase::Move,
            source: eframe::egui::MouseWheelSource::Wheel,
            modifiers: eframe::egui::Modifiers::NONE,
        });
        h.run_steps(8);
        let last = h.get_by_label_contains("0000fff0  f0 f1").rect();
        let write = h.get_by_label("Write").rect();
        assert!(last.bottom() <= write.top(), "{last:?} {write:?}");
    }
}
