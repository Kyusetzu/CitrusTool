//! The hex editor in the Files view: for a file of the RomFS that no sub-tool understands.

use eframe::egui::{self, FontFamily, RichText, Ui};

use crate::state::{GuiState, Status};
use crate::theme::{MEDIUM, Palette};
use citrustool::front::hex;

use super::outlined;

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

/// The file at `path` byte by byte, with a field to write bytes at an offset.
pub(super) fn pane(
    ui: &mut Ui,
    p: &Palette,
    state: &mut GuiState,
    project: &std::path::Path,
    path: &str,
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
    ui.add_space(6.0);
    ui.label(RichText::new("Bytes").family(FontFamily::Name(MEDIUM.into())));
    ui.label(
        RichText::new(
            "No tool reads this file. Changes keep its length; a wrong byte can break the game.",
        )
        .color(p.on_surface_variant),
    );
    let rows = open.bytes.len().div_ceil(16);
    let height = (ui.available_height() - 110.0).max(100.0);
    egui::ScrollArea::vertical()
        .id_salt(("hex", path))
        .max_height(height)
        .auto_shrink([false, true])
        .show_rows(ui, 16.0, rows, |ui, range| {
            let text = hex::dump(&open.bytes, range.start * 16, range.len() * 16);
            ui.label(RichText::new(text).monospace());
        });
    let mut write = false;
    let mut restore = false;
    ui.horizontal(|ui| {
        let name = ui.label("At");
        ui.add(
            egui::DragValue::new(&mut open.offset)
                .hexadecimal(8, false, false)
                .range(0..=open.bytes.len().saturating_sub(1)),
        )
        .labelled_by(name.id);
        let name = ui.label("Bytes");
        ui.add(super::text_input(
            egui::TextEdit::singleline(&mut open.input).desired_width(140.0),
        ))
        .labelled_by(name.id);
    });
    // on a line of their own: the column can be narrow
    ui.horizontal(|ui| {
        if ui
            .add(outlined(p, "Write"))
            .on_hover_text("Write these bytes at this place; the file's original is kept")
            .clicked()
        {
            write = true;
        }
        if ui.add(outlined(p, "Restore original")).clicked() {
            restore = true;
        }
    });
    if write {
        let result = hex::parse_bytes(&open.input)
            .and_then(|new| hex::save(&open.project, &open.path, open.offset, &new));
        open.status = Some(match result {
            Ok(true) => Status::Info("Written; Restore original brings the file back".into()),
            Ok(false) => Status::Info("Nothing changes: the file holds these bytes".into()),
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
            ui.label(RichText::new(line).color(p.on_surface_variant));
        }
        Some(Status::Error(line)) => {
            ui.label(RichText::new(line).color(p.warn));
        }
        None => {}
    }
    if let Some(path) = wrote_path {
        state.files_wrote = true;
        state.wrote_member(&path);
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
            h.query_by_label("Model cannot read BCH yet; it opens in hex.")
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
}
