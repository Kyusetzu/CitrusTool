//! A conversation's flow in the Files view: its nodes, and where each goes.

use eframe::egui::{self, FontFamily, RichText, Ui};

use crate::scheme::Roles;
use crate::state::Status;
use crate::text::{OpenFlow, TextPane};
use crate::theme::MEDIUM;
use citrustool::front::text::count;
use citrustool_text::flow::{self, FlowEdit, Kind, Node};

use crate::icons::Icon;
use crate::widgets;

fn way(t: u16) -> String {
    if t == flow::NOWHERE {
        "end".to_string()
    } else {
        t.to_string()
    }
}

/// A target's field: a number, with "End" for none.
fn target_row(ui: &mut Ui, label: &str, target: u16, max: usize) -> Option<u16> {
    let mut out = None;
    ui.horizontal(|ui| {
        let name = ui.label(label);
        let mut end = target == flow::NOWHERE;
        if ui.checkbox(&mut end, "End").changed() {
            out = Some(if end { flow::NOWHERE } else { 0 });
        }
        if !end {
            let mut v = usize::from(target);
            if ui
                .add(super::number_input(
                    egui::DragValue::new(&mut v).range(0..=max.saturating_sub(1)),
                ))
                .labelled_by(name.id)
                .changed()
            {
                out = u16::try_from(v).ok();
            }
        }
    });
    out
}

fn details(ui: &mut Ui, open: &mut OpenFlow) {
    let t = crate::look::of(ui);
    let Some(node) = open.flow.nodes.get(open.node).cloned() else {
        return;
    };
    let index = open.node;
    let total = open.flow.nodes.len();
    ui.label(
        RichText::new(format!("Node {index}: {}", node.kind.word()))
            .family(FontFamily::Name(MEDIUM.into())),
    );
    match node.kind {
        Kind::Message => {
            ui.label(format!("File {}, message {}", node.a, node.b));
        }
        Kind::Branch => {
            ui.label(format!(
                "Query {} ({}, {})",
                node.a, node.params[0], node.params[1]
            ));
        }
        Kind::Event => {
            ui.label(format!(
                "Event {} ({}, {})",
                node.a, node.params[0], node.params[1]
            ));
        }
        _ => {}
    }
    if node.kind == Kind::Branch {
        let cases = open.flow.cases_of(index).to_vec();
        for (case, target) in cases.into_iter().enumerate() {
            if let Some(new) = target_row(ui, &format!("Case {case}"), target, total) {
                open.change(|b| {
                    flow::apply(
                        b,
                        &[FlowEdit::Case {
                            node: index,
                            case,
                            target: new,
                        }],
                    )
                });
            }
        }
    } else if let Some(new) = target_row(ui, "Goes on to", node.next, total) {
        open.change(|b| {
            flow::apply(
                b,
                &[FlowEdit::Next {
                    node: index,
                    target: new,
                }],
            )
        });
    }
    if ui
        .add(widgets::tonal(&t, "Add event node").icon(Icon::Add))
        .on_hover_text("A new event after the last node; point another node at it to reach it")
        .clicked()
    {
        let new = Node {
            kind: Kind::Event,
            variant: 0,
            params: [0, 0],
            next: flow::NOWHERE,
            a: 0,
            b: 0,
            c: 0,
        };
        open.change(|b| flow::add_node(b, &new, &[]));
        open.node = open.flow.nodes.len().saturating_sub(1);
    }
}

/// [`plain_pane`], scrolled in a small window.
pub(super) fn plain(ui: &mut Ui, roles: &Roles, pane: &mut TextPane, path: &str) -> bool {
    let min = egui::vec2(260.0, 260.0);
    super::at_least(ui, "plain-text", min, |ui| {
        plain_pane(ui, roles, pane, path)
    })
}

/// A plain text file in the Files view; false when it does not read as text (then its bytes show).
fn plain_pane(ui: &mut Ui, roles: &Roles, pane: &mut TextPane, path: &str) -> bool {
    let t = crate::look::of(ui);
    let name = path.rsplit('/').next().unwrap_or(path);
    if let Err(why) = pane.choose_plain(path) {
        ui.label(RichText::new(name).family(FontFamily::Name(MEDIUM.into())));
        ui.label(RichText::new(format!("This text cannot be read: {why}")).color(roles.warning));
        return false;
    }
    // what was typed beside the map of a course is in its tables
    pane.settle_course();
    let Some(open) = pane.plain.as_mut() else {
        return false;
    };
    ui.horizontal(|ui| {
        ui.label(RichText::new(name).family(FontFamily::Name(MEDIUM.into())));
        ui.label(
            RichText::new(match open.encoding {
                citrustool_text::plain::Encoding::Table => {
                    "Table as CSV: change the cells; rows, columns and names stay".into()
                }
                citrustool_text::plain::Encoding::Tree => "Parameters as YAML: a value marked &1 \
                     stands at every *1 too, and changes there with it. A number stays whole or \
                     decimal"
                    .into(),
                citrustool_text::plain::Encoding::Course => "Course layout as tables: rows can be \
                     changed, added and removed; the [sections] and the column names stay"
                    .into(),
                encoding => format!("Plain text, {}", encoding.name()),
            })
            .color(roles.on_surface_variant),
        );
    });
    let height = (ui.available_height() - 70.0).max(120.0);
    egui::ScrollArea::vertical()
        .id_salt(("plain-text", path))
        .max_height(height)
        .show(ui, |ui| {
            let label = ui.label("The text");
            ui.add(super::text_input(
                egui::TextEdit::multiline(&mut open.text)
                    .code_editor()
                    .desired_width(f32::INFINITY),
            ))
            .labelled_by(label.id);
        });
    let unsaved = open.text != open.saved;
    let mut save = false;
    let mut restore = false;
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                unsaved,
                widgets::filled(&t, "Save to project").icon(Icon::Save),
            )
            .on_hover_text("Write it in the file's own form; its original is kept")
            .clicked()
        {
            save = true;
        }
        if ui
            .add(widgets::text(&t, "Restore original").icon(Icon::History))
            .clicked()
        {
            restore = true;
        }
    });
    match &open.status {
        Some(Status::Info(line)) => {
            ui.label(RichText::new(line).color(roles.on_surface_variant));
        }
        Some(Status::Error(line)) => {
            ui.label(RichText::new(line).color(roles.warning));
        }
        None => {}
    }
    // what the map of a course refused on the way here
    if let Some(map) = pane.map.as_ref().filter(|m| m.path == open.path)
        && let Some(why) = map.refused(&open.text)
    {
        ui.label(RichText::new(format!("Not taken over: {why}")).color(roles.warning));
    }
    if save {
        pane.save_plain();
    }
    if restore {
        pane.restore_plain();
    }
    true
}

/// The flow at `path` in the Files view.
pub(super) fn pane(ui: &mut Ui, roles: &Roles, pane: &mut TextPane, path: &str) {
    let t = crate::look::of(ui);
    let name = path.rsplit('/').next().unwrap_or(path);
    if let Err(why) = pane.choose_flow(path) {
        ui.label(RichText::new(name).family(FontFamily::Name(MEDIUM.into())));
        ui.label(RichText::new(format!("This flow cannot be read: {why}")).color(roles.warning));
        return;
    }
    let Some(open) = pane.flow.as_mut() else {
        return;
    };
    ui.horizontal(|ui| {
        ui.label(RichText::new(name).family(FontFamily::Name(MEDIUM.into())));
        ui.label(
            RichText::new(format!(
                "{}, {}",
                count(open.flow.nodes.len(), "node", "nodes"),
                count(open.flow.entries.len(), "entry", "entries"),
            ))
            .color(roles.on_surface_variant),
        );
    });
    let entry_now = open
        .flow
        .entries
        .iter()
        .find(|(_, n)| usize::from(*n) == open.node)
        .map_or("Go to an entry".to_string(), |(e, _)| e.clone());
    let mut go_to = None;
    super::editor::field_row(ui, |ui| {
        let label = ui.label("Entry");
        let id = format!("flow-entry-{path}");
        widgets::select(ui, &t, &id, &entry_now, 260.0, |ui| {
            for (entry, node) in &open.flow.entries {
                if ui.selectable_label(false, entry).clicked() {
                    go_to = Some(usize::from(*node));
                }
            }
        })
        .labelled_by(label.id);
    });
    egui::ScrollArea::vertical()
        .id_salt(("flow-nodes", path))
        .max_height(170.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for (i, n) in open.flow.nodes.iter().enumerate() {
                let ways: Vec<String> = open.flow.targets(i).into_iter().map(way).collect();
                let ways = if ways.is_empty() {
                    "end".to_string()
                } else {
                    ways.join(", ")
                };
                let text = format!("{i}  {} -> {ways}", n.kind.word());
                if widgets::dense_row(ui, &t, &text, None, open.node == i).clicked() {
                    go_to = Some(i);
                }
            }
        });
    if let Some(node) = go_to {
        open.node = node;
    }
    ui.add_space(4.0);
    super::section_card(ui, t.roles.surface_container, |ui| details(ui, open));
    ui.add_space(4.0);
    let unsaved = open.unsaved();
    let mut save = false;
    let mut restore = false;
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                unsaved,
                widgets::filled(&t, "Save to project").icon(Icon::Save),
            )
            .on_hover_text("Write the changes into the file; its original is kept")
            .clicked()
        {
            save = true;
        }
        if ui
            .add_enabled(unsaved, widgets::tonal(&t, "Discard").icon(Icon::Undo))
            .on_hover_text("Forget what is not saved")
            .clicked()
        {
            let saved = open.saved.clone();
            open.change(|_| Ok(saved));
        }
        if ui
            .add(widgets::text(&t, "Restore original").icon(Icon::History))
            .on_hover_text("Put this file back as unpacked")
            .clicked()
        {
            restore = true;
        }
    });
    match &open.status {
        Some(Status::Info(line)) => {
            ui.label(RichText::new(line).color(roles.on_surface_variant));
        }
        Some(Status::Error(line)) => {
            ui.label(RichText::new(line).color(roles.warning));
        }
        None => {}
    }
    if save {
        pane.save_flow();
    }
    if restore {
        pane.restore_flow();
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::kittest::Queryable;

    use super::super::tests::{fixture, harness, state_at};
    use citrustool_text::flow::{self, FlowEdit};
    use citrustool_text::testing::flow_bytes;

    const FLOW: &str = "0000/romfs/Script/Flow/NPC_Test.msbf";

    fn sample() -> Vec<u8> {
        flow_bytes(
            &[
                ([4, 0xFF], [0, 0], 1, [0, 0, 0]),
                ([2, 5], [0, 0], flow::NOWHERE, [9, 2, 0]),
                ([1, 0xFF], [0, 0], flow::NOWHERE, [7, 8, 0]),
            ],
            &[2, flow::NOWHERE],
            &[("start", 0)],
        )
    }

    /// A flow and a plain text in both themes, to `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand
    /// with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_flow_and_plain_text() {
        use super::super::tests::{gpu_sized, looks};
        const PLAIN: &str = "0000/romfs/Script/notes.txt";
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        for (look, theme, seed, size) in looks() {
            let f = fixture();
            let project = f.dir.path().join("project");
            std::fs::create_dir_all(project.join("0000/romfs/Script/Flow")).unwrap();
            std::fs::write(project.join(FLOW), sample()).unwrap();
            std::fs::write(project.join(PLAIN), "name = one\nsize = 2\n").unwrap();
            let mut h = gpu_sized(state_at(&f, "project/"), theme, seed, size);
            for (path, view) in [(FLOW, "flow"), (PLAIN, "plain")] {
                h.state_mut().open_files(Some(path.into()));
                h.run_steps(8);
                let name = format!("{look}{view}.png");
                h.render().unwrap().save(dir.join(name)).unwrap();
            }
        }
    }

    #[test]
    fn a_small_window_reaches_a_flows_buttons() {
        use super::super::tests::harness_sized;
        let f = fixture();
        let file = f.dir.path().join("project").join(FLOW);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, sample()).unwrap();
        let size = eframe::egui::vec2(640.0, 420.0);
        let mut h = harness_sized(state_at(&f, "project/"), 0.25, size);
        h.state_mut().open_files(Some(FLOW.into()));
        h.run_steps(8);
        h.get_by_label("Restore original").scroll_to_me();
        h.run_steps(4);
        let at = h.get_by_label("Restore original").rect();
        assert!(at.bottom() <= 360.0 && at.right() <= 624.0, "{at:?}");
    }

    #[test]
    fn a_flow_shows_saves_and_restores() {
        let f = fixture();
        let file = f.dir.path().join("project").join(FLOW);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, sample()).unwrap();
        let mut h = harness(state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("NPC_Test.msbf").click();
        h.run();
        h.get_by_label("3 nodes, 1 entry");
        h.get_by_label("1  branch -> 2, end");
        h.get_by_label("Node 0: entry");
        h.get_by_label("1  branch -> 2, end").click();
        h.run();
        h.get_by_label("Case 0");
        {
            let open = h.state_mut().texts[0].flow.as_mut().unwrap();
            open.change(|b| {
                flow::apply(
                    b,
                    &[FlowEdit::Case {
                        node: 1,
                        case: 0,
                        target: 0,
                    }],
                )
            });
        }
        h.run();
        assert_eq!(std::fs::read(&file).unwrap(), sample(), "not before saving");
        h.get_by_label("1  branch -> 0, end");
        h.get_by_label("Save to project").click();
        h.run();
        assert_ne!(std::fs::read(&file).unwrap(), sample());
        h.get_by_label("Restore original").click();
        h.run();
        assert_eq!(std::fs::read(&file).unwrap(), sample());
    }

    #[test]
    fn what_is_not_saved_waits_and_closing_says_so() {
        let f = fixture();
        let file = f.dir.path().join("project").join(FLOW);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, sample()).unwrap();
        let mut h = harness(state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("NPC_Test.msbf").click();
        h.run();
        let text = &mut h.state_mut().texts[0];
        text.flow.as_mut().unwrap().change(|b| {
            flow::apply(
                b,
                &[FlowEdit::Next {
                    node: 0,
                    target: flow::NOWHERE,
                }],
            )
        });
        let open = text.flow.take().unwrap();
        text.flow_drafts.insert(open.path, open.bytes);
        assert_eq!(text.unsaved_flow(), Some(FLOW));
        text.choose_flow(FLOW).unwrap();
        assert!(text.flow.as_ref().unwrap().unsaved());
        assert_eq!(
            text.flow.as_ref().unwrap().flow.nodes[0].next,
            flow::NOWHERE
        );
        let state = h.state_mut();
        assert!(matches!(
            crate::close_step(state, true),
            crate::CloseStep::Hold
        ));
    }

    #[test]
    fn a_plain_file_shows_saves_and_restores() {
        let f = fixture();
        let file = f.dir.path().join("project/0000/romfs/face/face_a.txt");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"// x\r\nA=1\r\n").unwrap();
        let mut h = harness(state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("face_a.txt").click();
        h.run();
        h.get_by_label("Plain text, UTF-8");
        h.state_mut().texts[0].plain.as_mut().unwrap().text = "// x\r\nA=2\r\n".into();
        h.run();
        assert_eq!(std::fs::read(&file).unwrap(), b"// x\r\nA=1\r\n");
        h.get_by_label("Save to project").click();
        h.run();
        assert_eq!(std::fs::read(&file).unwrap(), b"// x\r\nA=2\r\n");
        h.get_by_label("Restore original").click();
        h.run();
        assert_eq!(std::fs::read(&file).unwrap(), b"// x\r\nA=1\r\n");
    }
}
