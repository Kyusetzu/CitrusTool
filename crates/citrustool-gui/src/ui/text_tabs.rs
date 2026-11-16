//! The text expert's Messages, Source and Languages tabs: every message in a sortable table
//! with the Editor tab's inspector, the file's sections with a message's source and bytes, and
//! every language side by side with CSV out and in. The tables come from the pane's caches,
//! built again only when the edits change.

use eframe::egui::{self, Align, Color32, FontFamily, Key, Layout, RichText, Sense, Ui};

use super::text_editor_tab::{heading, inspector, list_keys, selection};
use super::{filled, outlined};
use crate::state::Status;
use crate::text::{Column, ExpertTab, TextPane};
use crate::theme::{MEDIUM, Palette};

/// The id of the Source tab's field for (path, part, index).
pub(super) fn source_id(path: &str, part: usize, index: usize) -> egui::Id {
    egui::Id::unique(("text-expert-source", path, part, index))
}

/// One cell: its text and, for a state that must show, the warning tone (the words say it too).
pub(super) type Cell = (String, bool);

/// The id of row `index` (a message index) of the table `table`.
fn row_id(table: &str, index: usize) -> egui::Id {
    egui::Id::unique(("text-table-row", table, index))
}

/// A row of `cells` in columns `widths` wide, chosen as one (a click gives it the focus, and
/// the arrows stay with the table then); the selected row is filled and marked at its left edge
/// (shape, not only tone).
pub(super) fn table_row(
    ui: &mut Ui,
    p: &Palette,
    widths: &[f32],
    cells: &[Cell],
    selected: bool,
    id: egui::Id,
) -> egui::Response {
    let row = ui.spacing().interact_size.y;
    let total: f32 = widths.iter().sum();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(total, row), Sense::hover());
    let response = ui.interact(rect, id, Sense::click());
    if response.clicked() {
        response.request_focus();
    }
    if response.has_focus() {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                egui::EventFilter {
                    vertical_arrows: true,
                    ..Default::default()
                },
            );
        });
    }
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 6.0, p.container_highest);
        let mark = egui::Rect::from_min_size(rect.left_top(), egui::vec2(3.0, row));
        painter.rect_filled(mark, 1.5, p.on_surface);
    } else if response.hovered() {
        painter.rect_filled(rect, 6.0, p.container_high);
    }
    let mut x = rect.left();
    for (width, (text, warn)) in widths.iter().zip(cells) {
        let cell = egui::Rect::from_min_size(
            egui::pos2(x + 8.0, rect.top()),
            egui::vec2((width - 12.0).max(0.0), row),
        );
        let tone = if *warn { p.warn } else { p.on_surface };
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(cell)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.add(
                    egui::Label::new(RichText::new(text).color(tone))
                        .truncate()
                        .selectable(false),
                );
            },
        );
        x += width;
    }
    let words: Vec<&str> = cells
        .iter()
        .map(|(t, _)| t.as_str())
        .filter(|t| !t.is_empty())
        .collect();
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, true, selected, words.join(", "))
    });
    response
}

/// The header of a table: buttons with the column names (the column the rows are ordered by,
/// `sorted` (its number, going down), carries a triangle); the one clicked.
fn table_head(
    ui: &mut Ui,
    p: &Palette,
    widths: &[f32],
    names: &[String],
    sorted: Option<(usize, bool)>,
) -> Option<usize> {
    let row = ui.spacing().interact_size.y;
    let total: f32 = widths.iter().sum();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(total, row), Sense::hover());
    let mut x = rect.left();
    let mut clicked = None;
    for (n, (width, name)) in widths.iter().zip(names).enumerate() {
        let cell = egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(*width, row));
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(cell)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.spacing_mut().button_padding.x = 8.0;
                let text = RichText::new(name)
                    .color(p.on_surface_variant)
                    .family(FontFamily::Name(MEDIUM.into()));
                let mut response = ui.add(
                    egui::Button::new(text)
                        .frame_when_inactive(false)
                        .truncate(),
                );
                if let Some((_, down)) = sorted.filter(|(at, _)| *at == n) {
                    let r = response.rect;
                    let (x, y) = (r.right() + 6.0, r.center().y);
                    let points = if down {
                        vec![
                            egui::pos2(x, y - 3.0),
                            egui::pos2(x + 8.0, y - 3.0),
                            egui::pos2(x + 4.0, y + 3.0),
                        ]
                    } else {
                        vec![
                            egui::pos2(x, y + 3.0),
                            egui::pos2(x + 8.0, y + 3.0),
                            egui::pos2(x + 4.0, y - 3.0),
                        ]
                    };
                    ui.painter().add(egui::Shape::convex_polygon(
                        points,
                        p.on_surface,
                        egui::Stroke::NONE,
                    ));
                    response = response.on_hover_text(if down {
                        "Ordered by this, going down; click to turn round"
                    } else {
                        "Ordered by this, going up; click to turn round"
                    });
                }
                if response.clicked() {
                    clicked = Some(n);
                }
            },
        );
        x += width;
    }
    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        egui::Stroke::new(1.0, p.outline_variant),
    );
    clicked
}

/// The table's keys: the row the arrows reach (the focus follows it when the table had it), and
/// whether Enter was pressed on the table's selected row (not on a button or a field).
fn table_keys(ui: &mut Ui, table: &str, order: &[usize], index: usize) -> (Option<usize>, bool) {
    let focused = ui.memory(|m| m.focused()) == Some(row_id(table, index));
    let chosen = list_keys(ui, order, index);
    if focused && let Some(i) = chosen {
        ui.memory_mut(|m| m.request_focus(row_id(table, i)));
    }
    let enter = focused && ui.input(|i| i.key_pressed(Key::Enter));
    (chosen, enter)
}

/// The scroll offset that brings row `at` (reached by the keys) into a list `height` high.
fn keyed_scroll(ui: &Ui, at: usize, height: f32) -> f32 {
    let pitch = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
    (at as f32 * pitch - height / 3.0).max(0.0)
}

const COLUMNS: [(Column, &str); 6] = [
    (Column::Index, "#"),
    (Column::Label, "Label"),
    (Column::Text, "Text"),
    (Column::Lines, "Lines"),
    (Column::Size, "Size"),
    (Column::State, "State"),
];

/// The Messages tab, `height` high: the table on the left (click a column to order by it, again
/// to turn it round; Up, Down, Home, End move; Enter opens the message in Editor) and the
/// Editor tab's inspector for the selected row on the right.
pub(super) fn messages_tab(ui: &mut Ui, p: &Palette, pane: &mut TextPane, height: f32) {
    let width = ui.available_width();
    ui.allocate_ui_with_layout(
        egui::vec2(width, height),
        Layout::left_to_right(Align::Min),
        |ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(width * 0.64, height),
                Layout::top_down(Align::Min),
                |ui| messages_table(ui, p, pane, height),
            );
            super::rule(ui);
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), height),
                Layout::top_down(Align::Min),
                |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("text-expert-messages-inspector")
                        .auto_shrink([false, false])
                        .show(ui, |ui| inspector(ui, p, pane, None));
                },
            );
        },
    );
}

fn messages_table(ui: &mut Ui, p: &Palette, pane: &mut TextPane, height: f32) {
    let (column, down) = pane.view.sort;
    let rows = pane.messages_table();
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let parts = open.file.parts.len();
    let mut facts = vec![format!(
        "{} in {}",
        citrustool::front::text::count(rows.len(), "message", "messages"),
        pane.text.profile.part_name(open.part)
    )];
    if parts > 1 {
        facts.push(format!("{parts} languages"));
    }
    ui.label(RichText::new(facts.join(", ")).color(p.on_surface_variant));
    let w = ui.available_width() - 8.0;
    let widths = [48.0, w * 0.18, w * 0.62 - 160.0, 56.0, 56.0, w * 0.2];
    let names: Vec<String> = COLUMNS
        .iter()
        .map(|(_, name)| (*name).to_string())
        .collect();
    let sorted = COLUMNS.iter().position(|(c, _)| *c == column);
    if let Some(n) = table_head(ui, p, &widths, &names, sorted.map(|at| (at, down))) {
        let chosen = COLUMNS[n].0;
        pane.view.sort = (chosen, chosen == column && !down);
    }
    let order: Vec<usize> = rows.iter().map(|r| r.index).collect();
    let (mut chosen, open_in_editor) = table_keys(ui, "messages", &order, open.index);
    let row = ui.spacing().interact_size.y;
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt(("text-expert-message-table", &open.path, open.part))
        .auto_shrink([false, false])
        .max_height(ui.available_height());
    if let Some(at) = chosen.and_then(|i| order.iter().position(|&v| v == i)) {
        scroll = scroll.vertical_scroll_offset(keyed_scroll(ui, at, height));
    }
    let mut double = false;
    scroll.show_rows(ui, row, rows.len(), |ui, range| {
        for r in &rows[range] {
            let warn = r.over || r.unknown_tags || r.bytes.is_none();
            let cells: [Cell; 6] = [
                ((r.index + 1).to_string(), false),
                (r.label.clone(), false),
                (r.first.clone(), false),
                (r.lines.to_string(), false),
                (r.bytes.map_or("-".into(), |b| format!("{b} B")), false),
                (r.state(), warn),
            ];
            let id = row_id("messages", r.index);
            let response = table_row(ui, p, &widths, &cells, r.index == open.index, id);
            if response.clicked() {
                chosen = Some(r.index);
            }
            if response.double_clicked() {
                double = true;
            }
        }
    });
    if rows.is_empty() {
        ui.label(RichText::new("This language has no messages.").color(p.on_surface_variant));
    }
    if let Some(i) = chosen {
        open.index = i;
    }
    if (open_in_editor || double) && open.has_message() {
        pane.view.tab = ExpertTab::Editor;
    }
}

/// `bytes` as a dump: 16 per row, each row led by its offset (from `base`).
fn dump(bytes: &[u8], base: usize) -> String {
    bytes
        .chunks(16)
        .enumerate()
        .map(|(n, row)| {
            let hex: Vec<String> = row.iter().map(|b| format!("{b:02X}")).collect();
            format!("{:04X}  {}", base + n * 16, hex.join(" "))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The Source tab, `height` high: each language's sections with offset and size on the left;
/// the selected message's source (tags marked) and the bytes of the selection on the right.
pub(super) fn source_tab(ui: &mut Ui, p: &Palette, pane: &mut TextPane, height: f32) {
    let width = ui.available_width();
    ui.allocate_ui_with_layout(
        egui::vec2(width, height),
        Layout::left_to_right(Align::Min),
        |ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(width * 0.3, height),
                Layout::top_down(Align::Min),
                |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("text-expert-sections")
                        .auto_shrink([false, false])
                        .show(ui, |ui| section_tree(ui, p, pane));
                },
            );
            super::rule(ui);
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), height),
                Layout::top_down(Align::Min),
                |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("text-expert-source-body")
                        .auto_shrink([false, false])
                        .show(ui, |ui| source_body(ui, p, pane));
                },
            );
        },
    );
}

fn section_tree(ui: &mut Ui, p: &Palette, pane: &mut TextPane) {
    let sections = pane.sections();
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    heading(ui, "Sections");
    let what = if open.file.umsbt {
        "UMSBT: offsets from the start of each language's MSBT, as Save would write them."
    } else {
        "Offsets from the start of the file, as Save would write them."
    };
    ui.label(RichText::new(what).small().color(p.on_surface_variant));
    let mut show = None;
    for (part, list) in sections.iter().enumerate() {
        let name = pane.text.profile.part_name(part);
        let current = part == open.part;
        let title = if current {
            format!("{name}, shown")
        } else {
            name
        };
        egui::CollapsingHeader::new(title)
            .id_salt(("text-expert-sections", &open.path, part))
            .default_open(current)
            .show(ui, |ui| {
                egui::Grid::new(("text-expert-section-grid", part))
                    .num_columns(3)
                    .spacing([16.0, 4.0])
                    .show(ui, |ui| {
                        for head in ["Section", "Offset", "Size"] {
                            ui.label(RichText::new(head).small().color(p.on_surface_variant));
                        }
                        ui.end_row();
                        for s in list {
                            ui.label(RichText::new(s.name()).monospace());
                            ui.label(RichText::new(format!("0x{:04X}", s.offset)).monospace());
                            ui.label(format!("{} B", s.size));
                            ui.end_row();
                        }
                    });
                if !current
                    && ui
                        .add(outlined(p, "Show this language"))
                        .on_hover_text("Show this language's messages here and in the other tabs")
                        .clicked()
                {
                    show = Some(part);
                }
            });
    }
    if let Some(part) = show {
        open.part = part;
        open.index = 0;
    }
}

fn source_body(ui: &mut Ui, p: &Palette, pane: &mut TextPane) {
    let profile = pane.text.profile;
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let part = open.part;
    let count = open.file.parts[part].messages.len();
    if open.index >= count {
        ui.label(RichText::new("This language has no messages.").color(p.on_surface_variant));
        return;
    }
    let order: Vec<usize> = (0..count).collect();
    if let Some(i) = list_keys(ui, &order, open.index) {
        open.index = i;
    }
    let index = open.index;
    let msbt = &open.file.parts[part];
    let label = msbt.labels[index]
        .clone()
        .unwrap_or_else(|| format!("#{index}"));
    let markup = open.markup(&pane.text, part, index);
    let heading = ui.label(
        RichText::new(format!("{}, {label}, source", profile.part_name(part)))
            .family(FontFamily::Name(MEDIUM.into())),
    );
    ui.label(
        RichText::new(format!(
            "Message {} of {count}; Up and Down go through them. Tags are marked; select text to see its bytes.",
            index + 1
        ))
        .small()
        .color(p.on_surface_variant),
    );
    let id = source_id(&open.path, part, index);
    let (normal, tag, under) = (p.on_surface, p.on_surface, p.container_highest);
    let mut layouter = |ui: &Ui, buffer: &dyn egui::TextBuffer, wrap: f32| {
        let text = buffer.as_str();
        let mut job = egui::text::LayoutJob::default();
        let body = egui::TextFormat::simple(egui::FontId::proportional(14.0), normal);
        let marked = egui::TextFormat {
            font_id: egui::FontId::monospace(13.0),
            color: tag,
            background: under,
            ..Default::default()
        };
        let mut at = 0;
        let bytes = |chars: usize| {
            text.char_indices()
                .nth(chars)
                .map_or(text.len(), |(b, _)| b)
        };
        for range in super::text_editor::tag_ranges(text) {
            let (from, to) = (bytes(range.start), bytes(range.end));
            job.append(&text[at..from], 0.0, body.clone());
            job.append(&text[from..to], 0.0, marked.clone());
            at = to;
        }
        job.append(&text[at..], 0.0, body);
        job.wrap.max_width = wrap;
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let mut shown = markup.as_str();
    egui::Frame::new()
        .fill(p.container_lowest)
        .corner_radius(8.0)
        .show(ui, |ui| {
            let response = super::text_input(
                egui::TextEdit::multiline(&mut shown)
                    .id(id)
                    .desired_rows(4)
                    .desired_width(f32::INFINITY)
                    .background_color(Color32::TRANSPARENT)
                    .layouter(&mut layouter),
            )
            .show(ui)
            .response
            .response;
            response.labelled_by(heading.id);
        });
    ui.add_space(8.0);
    let tokens = |text: &str| citrustool_text::markup::parse(text, profile).ok();
    let encode = |t: &[citrustool_text::lms::Token]| citrustool_text::lms::encode(t, msbt.encoding);
    // a piece of a message: without the end mark
    let end = if msbt.encoding == citrustool_text::lms::Encoding::Utf16 {
        2
    } else {
        1
    };
    let piece = |t: &[citrustool_text::lms::Token]| {
        let mut bytes = encode(t);
        bytes.truncate(bytes.len().saturating_sub(end));
        bytes
    };
    let chars: Vec<char> = markup.chars().collect();
    let slice = |a: usize, b: usize| {
        chars[a.min(chars.len())..b.min(chars.len())]
            .iter()
            .collect::<String>()
    };
    let picked = selection(ui.ctx(), id)
        .filter(|(a, b)| a < b)
        .map(|(a, b)| (tokens(&slice(0, a)), tokens(&slice(a, b))));
    let (title, bytes, base) = match picked {
        Some((Some(before), Some(chosen))) => {
            let base = piece(&before).len();
            (
                format!("Bytes of the selection, from byte {base} of the message"),
                piece(&chosen),
                base,
            )
        }
        Some(_) => (
            "The selection cuts a tag: the bytes of the whole message".to_string(),
            tokens(&markup).map(|t| encode(&t)).unwrap_or_default(),
            0,
        ),
        None => match tokens(&markup) {
            Some(t) => ("Bytes of the message".to_string(), encode(&t), 0),
            None => (
                "The markup does not parse, so it has no bytes yet.".to_string(),
                Vec::new(),
                0,
            ),
        },
    };
    super::text_editor_tab::heading(ui, &title);
    if !bytes.is_empty() {
        ui.add(egui::Label::new(RichText::new(dump(&bytes, base)).monospace()).wrap());
        ui.label(
            RichText::new(format!(
                "{}, {}",
                citrustool::front::text::count(bytes.len(), "byte", "bytes"),
                if msbt.encoding == citrustool_text::lms::Encoding::Utf16 {
                    "UTF-16 LE"
                } else {
                    "8-bit"
                }
            ))
            .small()
            .color(p.on_surface_variant),
        );
    }
}

/// The Languages tab, `height` high: each message in every language side by side, its widest
/// line where the game profile and font allow; CSV out and in under the table.
pub(super) fn languages_tab(ui: &mut Ui, p: &Palette, pane: &mut TextPane, height: f32) {
    let rows = pane.language_rows();
    let blocked = pane.csv_blocked();
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let profile = pane.text.profile;
    let parts = open.file.parts.len();
    let widths_known = rows.iter().any(|r| r.widest.is_some());
    // the CSV box under the table: its row and the lines the last check or run left
    let csv = &pane.view.csv;
    let lines = csv.checked.as_ref().map_or(0, |(_, r)| {
        1 + r.errors.len().min(3) + usize::from(blocked.is_some() && !r.changed.is_empty())
    }) + usize::from(csv.result.is_some())
        + usize::from(!widths_known);
    let foot = 56.0 + 22.0 * lines as f32;
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), (height - foot).max(80.0)),
        Layout::top_down(Align::Min),
        |ui| {
            let w = ui.available_width() - 8.0;
            let widest = if widths_known { 160.0 } else { 0.0 };
            let label = (w * 0.16).max(80.0);
            let cell = ((w - label - widest) / parts.max(1) as f32).max(60.0);
            let mut widths = vec![label];
            widths.extend(std::iter::repeat_n(cell, parts));
            let mut names = vec!["Label".to_string()];
            names.extend((0..parts).map(|part| profile.part_name(part)));
            if widths_known {
                widths.push(widest);
                names.push("Widest line".into());
            }
            table_head(ui, p, &widths, &names, None);
            let order: Vec<usize> = rows.iter().map(|r| r.index).collect();
            let (mut chosen, open_in_editor) = table_keys(ui, "languages", &order, open.index);
            let row = ui.spacing().interact_size.y;
            let mut scroll = egui::ScrollArea::vertical()
                .id_salt(("text-expert-languages", &open.path))
                .auto_shrink([false, false]);
            if let Some(at) = chosen.and_then(|i| order.iter().position(|&v| v == i)) {
                scroll = scroll.vertical_scroll_offset(keyed_scroll(ui, at, height));
            }
            let mut double = false;
            scroll.show_rows(ui, row, rows.len(), |ui, range| {
                for r in &rows[range] {
                    let mut cells: Vec<Cell> = vec![(r.label.clone(), false)];
                    cells.extend(
                        r.cells
                            .iter()
                            .map(|c| (c.clone().unwrap_or_else(|| "none".into()), false)),
                    );
                    if widths_known {
                        cells.push(match r.widest {
                            Some((px, part, over)) => {
                                let name = profile.part_name(part);
                                if over {
                                    (format!("{px} px, {name}, too wide"), true)
                                } else {
                                    (format!("{px} px, {name}"), false)
                                }
                            }
                            None => ("-".into(), false),
                        });
                    }
                    let id = row_id("languages", r.index);
                    let response = table_row(ui, p, &widths, &cells, r.index == open.index, id);
                    if response.clicked() {
                        chosen = Some(r.index);
                    }
                    double |= response.double_clicked();
                }
            });
            if let Some(i) = chosen {
                open.index = i;
            }
            if (open_in_editor || double) && open.has_message() {
                pane.view.tab = ExpertTab::Editor;
            }
        },
    );
    if !widths_known {
        ui.label(
            RichText::new("Widths need the game profile's text box and the game font.")
                .small()
                .color(p.on_surface_variant),
        );
    }
    csv_box(ui, p, pane, blocked);
}

/// CSV out and in for the open file: Export writes the CSV; Check import is the dry run (nothing
/// written); Apply import writes what the check found.
fn csv_box(ui: &mut Ui, p: &Palette, pane: &mut TextPane, blocked: Option<&'static str>) {
    super::rule(ui);
    let (mut export, mut check, mut apply) = (false, false, false);
    let csv = &mut pane.view.csv;
    ui.horizontal(|ui| {
        let label = ui.label("CSV file");
        ui.add(super::text_input(
            egui::TextEdit::singleline(&mut csv.path)
                .id_salt("text-expert-csv")
                .hint_text("a path outside the project")
                .desired_width(360.0),
        ))
        .labelled_by(label.id);
        ui.checkbox(&mut csv.replace, "Replace a file there");
        let ready = !csv.path.trim().is_empty();
        export = ui
            .add_enabled(ready, outlined(p, "Export CSV"))
            .on_hover_text("Write every language of this file as CSV")
            .clicked();
        check = ui
            .add_enabled(ready, outlined(p, "Check import"))
            .on_hover_text("Read the CSV and show what would change; nothing is written")
            .clicked();
        apply = ui
            .add_enabled(blocked.is_none(), filled(p, "Apply import"))
            .on_hover_text(blocked.unwrap_or("Write the changes the check found"))
            .clicked();
    });
    if let Some((_, report)) = &csv.checked {
        let tone = if report.errors.is_empty() {
            p.ok
        } else {
            p.warn
        };
        let mut line = format!(
            "{} would change",
            citrustool::front::text::count(report.changed.len(), "message", "messages")
        );
        if !report.errors.is_empty() {
            line.push_str(&format!(
                ", {} with an error",
                citrustool::front::text::count(report.errors.len(), "row", "rows")
            ));
        }
        ui.label(RichText::new(line).color(tone));
        for error in report.errors.iter().take(3) {
            ui.label(
                RichText::new(format!("Line {}: {}", error.line, error.what))
                    .small()
                    .color(p.warn),
            );
        }
        if let Some(why) = blocked.filter(|_| !report.changed.is_empty()) {
            ui.label(RichText::new(why).small().color(p.on_surface_variant));
        }
    }
    if let Some(result) = &csv.result {
        let (line, tone) = match result {
            Status::Info(line) => (line, p.ok),
            Status::Error(line) => (line, p.warn),
        };
        ui.add(egui::Label::new(RichText::new(line).color(tone)).truncate());
    }
    if export {
        pane.csv_export();
    }
    if check {
        pane.csv_check();
    }
    if apply {
        pane.csv_apply();
    }
}

#[cfg(test)]
mod gui_tests {
    use eframe::egui;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::super::tests::fixture;
    use super::super::text::tests::{files_harness, open_talk, saved_text, type_into};
    use crate::state::GuiState;
    use crate::text::ExpertTab;

    const TALK: &str = "0000/romfs/Script/Talk/NPC_Test.umsbt";

    fn open_tab(harness: &mut Harness<'static, GuiState>, tab: &str) {
        open_talk(harness);
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Expert")
            .click();
        harness.run();
        harness.get_by_label(tab).click();
        harness.run();
    }

    fn order(harness: &mut Harness<'static, GuiState>) -> Vec<usize> {
        harness.state_mut().texts[0]
            .messages_table()
            .iter()
            .map(|r| r.index)
            .collect()
    }

    #[test]
    fn every_view_renders_in_light() {
        use super::super::tests::{assert_reads_in_light, to_light};
        let f = fixture();
        let mut harness = files_harness(&f);
        open_talk(&mut harness);
        to_light(&mut harness);
        assert_reads_in_light(&harness, &["NPC_Test.umsbt", "Expert"]);
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Expert")
            .click();
        harness.run();
        for tab in [
            "Editor",
            "Messages",
            "Source",
            "Languages",
            "Tags",
            "Limits",
            "Format",
        ] {
            harness
                .get_by_role_and_label(egui::accesskit::Role::Button, tab)
                .click();
            harness.run();
            assert_reads_in_light(&harness, &[tab]);
        }
    }

    #[test]
    fn messages_table_sorts_and_opens() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_talk(&mut harness);
        harness.state_mut().texts[0]
            .open
            .as_mut()
            .unwrap()
            .set_draft((0, 0), "Hello there!".into());
        open_tab(&mut harness, "Messages");
        assert_eq!(order(&mut harness), [0, 1]);
        // the state in words, the size in bytes (UTF-16, with the end mark)
        harness.get_by_label("changed");
        harness.get_by_label("8 B");
        // counted from 1, as the inspector counts
        assert!(harness.query_by_label("0").is_none(), "no message 0");
        harness.get_by_label("2");
        // Enter on a focused button is the button's, not the table's
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Label")
            .focus();
        harness.run();
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert_eq!(harness.state().texts[0].view.tab, ExpertTab::Messages);
        harness.state_mut().texts[0].view.sort = Default::default();
        harness.run();
        harness.get_by_label_contains("Size").click();
        harness.run();
        assert_eq!(order(&mut harness), [1, 0], "the shorter first");
        harness.get_by_label_contains("Size").click();
        harness.run();
        assert_eq!(order(&mut harness), [0, 1], "a second click turns it round");
        harness.get_by_label("Bye").click();
        harness.run();
        let pane = &harness.state().texts[0];
        assert_eq!(pane.open.as_ref().unwrap().index, 1);
        // the inspector of the Editor tab, for the selected row
        harness.get_by_label("Message attributes");
        harness.get_by_label("2 of 2");
        assert!(
            harness.query_by_label("Tag at the caret").is_none(),
            "no caret without an editor"
        );
        harness.key_press(egui::Key::ArrowUp);
        harness.run();
        assert_eq!(harness.state().texts[0].open.as_ref().unwrap().index, 0);
        harness.key_press(egui::Key::Enter);
        harness.run();
        let pane = &harness.state().texts[0];
        assert_eq!(pane.view.tab, ExpertTab::Editor);
        assert_eq!(pane.open.as_ref().unwrap().index, 0);
    }

    #[test]
    fn source_lists_sections_with_offsets() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_tab(&mut harness, "Source");
        let sections = harness.state_mut().texts[0].sections().to_vec();
        assert_eq!(sections.len(), 3, "one list per language");
        let english = &sections[0];
        assert_eq!(english[0].offset, 0x20);
        for s in english {
            harness.get_by_label(&s.name());
            harness.get_by_label(&format!("0x{:04X}", s.offset));
            harness.get_by_label(&format!("{} B", s.size));
        }
        // the selected message's source
        harness.get_by_label("English, 001, source");
    }

    #[test]
    fn source_shows_bytes_of_selection() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_tab(&mut harness, "Source");
        // nothing selected: the whole message, with its end mark
        harness.get_by_label("Bytes of the message");
        harness.get_by_label_contains("48 00 65 00 6C 00 6C 00 6F 00 20 00");
        let id = super::source_id(TALK, 0, 0);
        let ctx = harness.ctx.clone();
        // a selection lasts while the field has the focus, as in egui
        ctx.memory_mut(|m| m.request_focus(id));
        harness.run();
        let mut state = egui::text_edit::TextEditState::load(&ctx, id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(6),
                egui::text::CCursor::new(11),
            )));
        state.store(&ctx, id);
        harness.run();
        harness.get_by_label("Bytes of the selection, from byte 12 of the message");
        harness.get_by_label_contains("74 00 68 00 65 00 72 00 65 00");
        assert!(
            harness
                .query_by_label_contains("48 00 65 00 6C 00")
                .is_none(),
            "only the selection"
        );
    }

    #[test]
    fn languages_side_by_side() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_tab(&mut harness, "Languages");
        for cell in [
            "English",
            "Spanish",
            "French",
            "Hello there",
            "Hola",
            "Bye",
            "Adios",
        ] {
            harness.get_by_label(cell);
        }
        // a language without the message says so
        assert_eq!(harness.get_all_by_label("none").count(), 2);
        // the widest line of each message over the languages, with the profile's font
        let rows = harness.state_mut().texts[0].language_rows().to_vec();
        assert_eq!(rows.len(), 2);
        let (width, part, over) = rows[0].widest.unwrap();
        assert_eq!(part, 0, "English is the wider");
        assert!(!over);
        harness.get_by_label(&format!("{width} px, English"));
        harness.get_by_label("Widest line");
    }

    #[test]
    fn csv_out_and_in_from_languages() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_tab(&mut harness, "Languages");
        let csv = f.dir.path().join("talk.csv");
        type_into(&mut harness, Some("CSV file"), &csv.display().to_string());
        harness.get_by_label("Export CSV").click();
        harness.run();
        harness.get_by_label_contains("Exported 4 messages");
        let edited = std::fs::read_to_string(&csv)
            .unwrap()
            .replace(",Hola\r\n", ",Buenas\r\n");
        std::fs::write(&csv, edited).unwrap();
        harness.get_by_label("Check import").click();
        harness.run();
        harness.get_by_label_contains("1 message would change");
        assert_eq!(saved_text(&f, TALK, 1, 0), "Hola", "a check writes nothing");
        harness.get_by_label("Apply import").click();
        harness.run();
        assert_eq!(saved_text(&f, TALK, 1, 0), "Buenas");
        harness.get_by_label_contains("Imported");
        // the open file is read again
        let open = harness.state().texts[0].open.as_ref().unwrap();
        assert_eq!(open.file.parts[1].messages[0].plain_text(), "Buenas");
        harness.get_by_label("Buenas");
    }

    #[test]
    fn apply_checks_the_csv_again() {
        const OTHER: &str = "0000/romfs/Script/Talk/NPC_Other.umsbt";
        let f = fixture();
        let mut harness = files_harness(&f);
        open_tab(&mut harness, "Languages");
        let csv = f.dir.path().join("talk.csv");
        type_into(&mut harness, Some("CSV file"), &csv.display().to_string());
        harness.get_by_label("Export CSV").click();
        harness.run();
        let exported = std::fs::read_to_string(&csv).unwrap();
        std::fs::write(&csv, exported.replace(",Hola\r\n", ",Buenas\r\n")).unwrap();
        harness.get_by_label("Check import").click();
        harness.run();
        harness.get_by_label_contains("1 message would change");
        // the CSV changes after the check: now it reaches another file too
        let first = exported
            .lines()
            .find(|l| l.contains(",Hello there,Hello there"))
            .unwrap()
            .replace(TALK, OTHER)
            .replace(",Hello there,Hello there", ",Other,Changed");
        let changed = std::fs::read_to_string(&csv).unwrap() + &first + "\r\n";
        std::fs::write(&csv, changed).unwrap();
        harness.get_by_label("Apply import").click();
        harness.run();
        assert_eq!(saved_text(&f, TALK, 1, 0), "Hola", "nothing written");
        assert_eq!(saved_text(&f, OTHER, 0, 0), "Other", "nothing written");
        harness.get_by_label_contains("Not imported: the CSV changed since the check");
    }

    #[test]
    fn selection_bytes_with_a_tag_and_wide_characters() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_talk(&mut harness);
        harness.state_mut().texts[0]
            .open
            .as_mut()
            .unwrap()
            .set_draft((0, 0), "né{page}ü!".into());
        open_tab(&mut harness, "Source");
        let id = super::source_id(TALK, 0, 0);
        let ctx = harness.ctx.clone();
        ctx.memory_mut(|m| m.request_focus(id));
        harness.run();
        let mut state = egui::text_edit::TextEditState::load(&ctx, id).unwrap_or_default();
        // é, the page break and ü
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(1),
                egui::text::CCursor::new(9),
            )));
        state.store(&ctx, id);
        harness.run();
        harness.get_by_label("Bytes of the selection, from byte 2 of the message");
        harness.get_by_label_contains("E9 00 0E 00 00 00 04 00 00 00 FC 00");
        assert!(
            harness.query_by_label_contains("21 00").is_none(),
            "not the !"
        );
    }
}
