//! The expert view of a text file, in its own window: every message, the markup with editable
//! tags and a toolbar for them, and tabs for the preview, the original and other languages, and
//! the file's details.

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, Layout, RichText, Ui, ViewportBuilder, ViewportClass,
    ViewportId,
};
use egui::text::{CCursor, CCursorRange};

use super::{filled, outlined, palette, segmented};
use crate::state::{GuiState, Status};
use crate::text::TextPane;
use crate::theme::{MEDIUM, Palette};

/// The expert view's right-hand tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Preview,
    Languages,
    Info,
}

/// Size presets the toolbar offers (ACNL uses these most).
const SIZES: [u16; 4] = [75, 100, 150, 200];

/// Draws the expert window of every text pane that has one open.
pub(super) fn windows(ui: &mut Ui, state: &mut GuiState) {
    let p = palette(ui);
    let ctx = ui.ctx().clone();
    for pane in state.texts.iter_mut().filter(|t| t.expert) {
        let Some(name) = pane
            .open
            .as_ref()
            .map(|o| o.path.rsplit('/').next().unwrap_or(&o.path).to_string())
        else {
            // no open file: the window closes rather than popping up with the next one
            pane.expert = false;
            continue;
        };
        let title = format!("{name} – CitrusTool Text");
        let id = ViewportId::from_hash_of(("text-expert", &pane.project));
        let builder = ViewportBuilder::default()
            .with_title(title)
            .with_inner_size([1180.0, 760.0]);
        let close = ctx.show_viewport_immediate(id, builder, |ui, class| {
            let mut close = false;
            if class == ViewportClass::EmbeddedWindow {
                expert(ui, &p, pane, &mut close);
            } else {
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::new()
                            .fill(super::window_fill(ui))
                            .inner_margin(16),
                    )
                    .show(ui, |ui| expert(ui, &p, pane, &mut close));
                close |= ui.ctx().input(|i| i.viewport().close_requested());
            }
            close
        });
        if close {
            // the edits stay in the pane; only the window closes
            pane.expert = false;
        }
    }
}

/// The expert view's content; `close` is set by its Close button.
pub(super) fn expert(ui: &mut Ui, p: &Palette, pane: &mut TextPane, close: &mut bool) {
    let text = pane.text.clone();
    let Some(open) = pane.open.as_ref() else {
        return;
    };
    let name = open
        .path
        .rsplit('/')
        .next()
        .unwrap_or(&open.path)
        .to_string();
    let parts = open.file.parts.len();
    let unsaved = open.unsaved();
    let class = open.class;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(&name)
                .family(FontFamily::Name(MEDIUM.into()))
                .size(18.0),
        );
        let mut facts = vec![class.map_or("Text file", |c| c.label.as_str()).to_string()];
        if parts > 1 {
            facts.push(format!("{parts} languages"));
        }
        if unsaved > 0 {
            facts.push(format!("{unsaved} unsaved"));
        }
        ui.label(RichText::new(facts.join(" · ")).color(p.on_surface_variant));
        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add(outlined(p, "Close")).clicked() {
                *close = true;
            }
        });
    });
    if parts > 1 {
        let names: Vec<String> = (0..parts).map(|i| text.profile.part_name(i)).collect();
        let choices: Vec<(usize, &str)> = names
            .iter()
            .enumerate()
            .map(|(i, n)| (i, n.as_str()))
            .collect();
        let current = open.part;
        if let Some(part) = segmented(ui, p, &choices, Some(current))
            && let Some(open) = pane.open.as_mut()
        {
            open.part = part;
            let count = open.file.parts[part].messages.len();
            open.index = open.index.min(count.saturating_sub(1));
        }
    }
    ui.add_space(8.0);
    let height = ui.available_height() - 64.0;
    let width = ui.available_width();
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(width * 0.24, height),
            Layout::top_down(egui::Align::Min),
            |ui| message_list(ui, p, pane, height),
        );
        ui.separator();
        ui.allocate_ui_with_layout(
            egui::vec2(width * 0.40, height),
            Layout::top_down(egui::Align::Min),
            |ui| centre(ui, p, pane),
        );
        ui.separator();
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), height),
            Layout::top_down(egui::Align::Min),
            |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("text-expert-tabs")
                    .auto_shrink([false, false])
                    .show(ui, |ui| tabs(ui, p, pane));
            },
        );
    });
    buttons(ui, p, pane);
}

/// Every message of the part, marked changed or too wide; filter by label or text.
fn message_list(ui: &mut Ui, p: &Palette, pane: &mut TextPane, height: f32) {
    let text = pane.text.clone();
    let font = pane.font().cloned();
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    ui.horizontal(|ui| {
        let label = ui.label("Filter");
        ui.add(
            egui::TextEdit::singleline(&mut open.filter)
                .id_salt("text-expert-filter")
                .hint_text("label or text")
                .desired_width(f32::INFINITY),
        )
        .labelled_by(label.id);
    });
    let visible = open.visible(&text).to_vec();
    let row = ui.spacing().interact_size.y;
    let text_box = open.class.and_then(|c| c.text_box.clone());
    let mut chosen = None;
    egui::ScrollArea::vertical()
        .id_salt(("text-expert-messages", &open.path, open.part))
        .max_height(height - row * 2.0)
        .auto_shrink([false, false])
        .show_rows(ui, row, visible.len(), |ui, range| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            for &i in &visible[range] {
                let label = open.file.parts[open.part].labels[i]
                    .clone()
                    .unwrap_or_else(|| format!("#{i}"));
                let mut marks = Vec::new();
                if open.changed(i) {
                    marks.push("changed");
                }
                // measured only for the rows on screen
                let wide = match (&text_box, &font) {
                    (Some(text_box), Some(font)) => citrustool_text::markup::parse(
                        &open.markup(&text, open.part, i),
                        text.profile,
                    )
                    .is_ok_and(|tokens| {
                        citrustool_text::measure::measure(&tokens, text.profile, text_box, font)
                            .over_count()
                            > 0
                    }),
                    _ => false,
                };
                if wide {
                    marks.push("too wide");
                }
                let mark = if marks.is_empty() {
                    String::new()
                } else {
                    format!(" · {}", marks.join(" · "))
                };
                let line = format!("{label}  {}{mark}", open.preview(&text, i));
                let mut shown = RichText::new(line);
                if wide {
                    shown = shown.color(p.warn);
                }
                if ui.selectable_label(open.index == i, shown).clicked() {
                    chosen = Some(i);
                }
            }
        });
    if visible.is_empty() {
        ui.label(RichText::new("No message matches.").color(p.on_surface_variant));
    }
    if let Some(i) = chosen {
        open.index = i;
    }
}

/// The toolbar and the markup editor (tags editable).
fn centre(ui: &mut Ui, p: &Palette, pane: &mut TextPane) {
    let text = pane.text.clone();
    let colors = pane.colors().to_vec();
    let file_tags = pane.file_tags().to_vec();
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    if !open.has_message() {
        ui.label(RichText::new("This part has no messages.").color(p.on_surface_variant));
        return;
    }
    let (part, index) = (open.part, open.index);
    let id = egui::Id::unique(("text-expert-editor", &open.path, part, index));
    let mut markup_text = open.markup(&text, part, index);
    let selection = egui::TextEdit::load_state(ui.ctx(), id)
        .and_then(|s| s.cursor.char_range())
        .map(|r| {
            let (a, b) = (r.primary.index.0, r.secondary.index.0);
            (a.min(b), a.max(b))
        })
        .unwrap_or_else(|| {
            let end = markup_text.chars().count();
            (end, end)
        });
    let mut insert: Option<(String, Option<String>)> = None;
    toolbar(ui, p, text.profile, &colors, &mut insert);
    ui.add_space(6.0);
    let label = open.file.parts[part].labels[index]
        .clone()
        .unwrap_or_else(|| format!("#{index}"));
    let heading = ui.label(
        RichText::new(format!(
            "{} · {label} · markup",
            text.profile.part_name(part)
        ))
        .family(FontFamily::Name(MEDIUM.into())),
    );
    let chip = p.container_highest;
    let (muted, normal) = (p.on_surface_variant, p.on_surface);
    let mut layouter = |ui: &Ui, buffer: &dyn egui::TextBuffer, wrap: f32| {
        let mut job = super::text::highlight(buffer.as_str(), normal, muted, chip);
        job.wrap.max_width = wrap;
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let response = ui
        .add(
            egui::TextEdit::multiline(&mut markup_text)
                .id(id)
                .desired_rows(10)
                .desired_width(f32::INFINITY)
                .layouter(&mut layouter),
        )
        .labelled_by(heading.id);
    if response.changed() {
        open.edit(&text, markup_text.clone());
    }
    tag_list(ui, p, text.profile, &file_tags, &markup_text, &mut insert);
    if let Some((before, after)) = insert {
        let (edited, cursor) = insert_at(&markup_text, selection, &before, after.as_deref());
        open.edit(&text, edited);
        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
            state
                .cursor
                .set_char_range(Some(CCursorRange::one(CCursor::new(cursor))));
            state.store(ui.ctx(), id);
        }
        ui.ctx().memory_mut(|m| m.request_focus(id));
    }
    ui.label(
        RichText::new(
            "A selection is wrapped by Colour and Size; everything else goes in at the cursor.",
        )
        .small()
        .color(p.on_surface_variant),
    );
}

/// `text` with `before` at the start of the selection `(from, to)` (in chars) and, when given
/// and the selection is not empty, `after` at its end; and the cursor after what went in.
pub(super) fn insert_at(
    text: &str,
    (from, to): (usize, usize),
    before: &str,
    after: Option<&str>,
) -> (String, usize) {
    let byte = |chars: usize| {
        text.char_indices()
            .nth(chars)
            .map_or(text.len(), |(at, _)| at)
    };
    let len = text.chars().count();
    let (mut from, mut to) = (from.min(len), to.min(len).max(from.min(len)));
    // an edge inside a tag moves out of it: a cursor or an end to the tag's end, a start to its
    // start
    for tag in citrustool_text::markup::tags(text) {
        let at = tag.as_ptr() as usize - text.as_ptr() as usize;
        let start = text[..at].chars().count();
        let end = start + tag.chars().count();
        if from == to && from > start && from < end {
            (from, to) = (end, end);
        } else {
            if from > start && from < end {
                from = start;
            }
            if to > start && to < end {
                to = end;
            }
        }
    }
    let (start, end) = (byte(from), byte(to));
    let mut out = String::with_capacity(text.len() + before.len() + 16);
    out.push_str(&text[..start]);
    out.push_str(before);
    let mut cursor = from + before.chars().count();
    match after.filter(|_| end > start) {
        Some(after) => {
            out.push_str(&text[start..end]);
            out.push_str(after);
            cursor += text[start..end].chars().count() + after.chars().count();
            out.push_str(&text[end..]);
        }
        None => out.push_str(&text[end..]),
    }
    (out, cursor)
}

/// What a tag does, for its tooltip.
pub(super) fn explain(profile: &citrustool_text::profile::Profile, name: &str) -> String {
    profile.describe(name)
}

/// The tag buttons: page, pause, size, colour, then the tags used in this file.
fn toolbar(
    ui: &mut Ui,
    p: &Palette,
    profile: &citrustool_text::profile::Profile,
    colors: &[citrustool_text::msbp::NamedColor],
    insert: &mut Option<(String, Option<String>)>,
) {
    ui.horizontal_wrapped(|ui| {
        if ui
            .add(outlined(p, "Page break"))
            .on_hover_text(explain(profile, "page"))
            .clicked()
        {
            *insert = Some(("{page}".into(), None));
        }
        let pause = egui::Id::unique("text-expert-pause");
        let mut frames = ui.data(|d| d.get_temp::<u32>(pause)).unwrap_or(30);
        if ui
            .add(outlined(p, "Pause"))
            .on_hover_text(explain(profile, "wait_frames"))
            .clicked()
        {
            *insert = Some((format!("{{wait_frames:{frames}}}"), None));
        }
        ui.add(
            egui::DragValue::new(&mut frames)
                .range(0..=6000)
                .suffix(" frames"),
        );
        ui.data_mut(|d| d.insert_temp(pause, frames));
        ui.separator();
        ui.label("Size").on_hover_text(explain(profile, "size"));
        for size in SIZES {
            if ui
                .add(outlined(p, &format!("{size} %")))
                .on_hover_text(explain(profile, "size"))
                .clicked()
            {
                *insert = Some((format!("{{size:{size}}}"), Some("{size:100}".into())));
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("Colour").on_hover_text(explain(profile, "color"));
        let numbers: Vec<(u16, Option<String>, Option<[u8; 4]>)> = if colors.is_empty() {
            (0..7).map(|i| (i, None, None)).collect()
        } else {
            colors
                .iter()
                .map(|c| (c.index, c.name.clone(), Some(c.rgba)))
                .collect()
        };
        for (index, name, rgba) in numbers {
            let label = name.clone().unwrap_or_else(|| index.to_string());
            let mut button = egui::Button::new(RichText::new(&label).small())
                .corner_radius(CornerRadius::same(8));
            if let Some([r, g, b, _]) = rgba {
                let fill = Color32::from_rgb(r, g, b);
                // readable text on the swatch
                let light = u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114 > 128_000;
                button = egui::Button::new(RichText::new(&label).small().color(if light {
                    Color32::BLACK
                } else {
                    Color32::WHITE
                }))
                .fill(fill)
                .corner_radius(CornerRadius::same(8));
            }
            if ui
                .add(button)
                .on_hover_text(format!("Colour {index}: {}", explain(profile, "color")))
                .clicked()
            {
                *insert = Some((format!("{{color:{index}}}"), Some("{color:65535}".into())));
            }
        }
        if ui
            .add(outlined(p, "Default colour"))
            .on_hover_text(explain(profile, "color"))
            .clicked()
        {
            *insert = Some(("{color:65535}".into(), None));
        }
    });
}

/// The tags of the file and of this message, once each, under the editor: the message's in the
/// ink, the others muted; each opens its forms to insert and explains itself on hover.
fn tag_list(
    ui: &mut Ui,
    p: &Palette,
    profile: &citrustool_text::profile::Profile,
    file_tags: &[crate::text::TagUses],
    markup: &str,
    insert: &mut Option<(String, Option<String>)>,
) {
    let mut names: std::collections::BTreeMap<String, Vec<String>> =
        file_tags.iter().cloned().collect();
    let mut here = std::collections::BTreeSet::new();
    for tag in citrustool_text::markup::tags(markup) {
        let name = crate::text::tag_name(tag).to_string();
        let uses = names.entry(name.clone()).or_default();
        if !uses.iter().any(|u| u == tag) {
            uses.push(tag.to_string());
        }
        here.insert(name);
    }
    if names.is_empty() {
        return;
    }
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        // a name never breaks inside: the row wraps instead
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        ui.label(RichText::new("Tags").small().color(p.on_surface_variant))
            .on_hover_text("The tags of this file; the ones in this message are in full ink");
        for (name, uses) in &names {
            let shown = RichText::new(name).small().monospace();
            let shown = if here.contains(name) {
                shown.color(p.on_surface).strong()
            } else {
                shown.color(p.on_surface_variant)
            };
            ui.menu_button(shown, |ui| {
                ui.label(
                    RichText::new(explain(profile, name))
                        .small()
                        .color(p.on_surface_variant),
                );
                for tag in uses {
                    if ui.button(tag).clicked() {
                        *insert = Some((tag.clone(), None));
                        ui.close();
                    }
                }
            })
            .response
            .on_hover_text(explain(profile, name));
        }
    });
}

/// Preview, Original & languages, Info.
fn tabs(ui: &mut Ui, p: &Palette, pane: &mut TextPane) {
    let tab_id = egui::Id::unique(("text-expert-tab", &pane.project));
    let mut tab = ui.data(|d| d.get_temp::<Tab>(tab_id)).unwrap_or_default();
    if let Some(chosen) = segmented(
        ui,
        p,
        &[
            (Tab::Preview, "Preview"),
            (Tab::Languages, "Original & languages"),
            (Tab::Info, "Info"),
        ],
        Some(tab),
    ) {
        tab = chosen;
    }
    ui.data_mut(|d| d.insert_temp(tab_id, tab));
    ui.add_space(6.0);
    match tab {
        Tab::Preview => preview(ui, p, pane),
        Tab::Languages => languages(ui, p, pane),
        Tab::Info => info(ui, p, pane),
    }
}

fn preview(ui: &mut Ui, p: &Palette, pane: &mut TextPane) {
    let class = pane.open.as_ref().and_then(|o| o.class);
    if let Some(text_box) = class.and_then(|c| c.text_box.as_ref()) {
        let lines = text_box
            .lines
            .map_or("any number of lines".to_string(), |n| format!("{n} lines"));
        ui.label(
            RichText::new(format!(
                "Box: {lines} × {} px · font {}",
                text_box.width, text_box.font
            ))
            .color(p.on_surface_variant),
        );
    }
    match pane.fit() {
        Some(Ok(fit)) => {
            let colors = pane.colors().to_vec();
            let ink = super::text::Ink {
                colors: &colors,
                text: p.on_surface,
                muted: p.on_surface_variant,
                chip: p.container_highest,
            };
            super::text::pages(ui, p, &fit, &ink);
        }
        Some(Err(err)) => {
            ui.label(RichText::new(err.to_string()).color(p.warn));
        }
        None => {
            ui.label(
                RichText::new("This kind of file has no text box to check against.")
                    .color(p.on_surface_variant),
            );
        }
    }
    ui.add_space(8.0);
    let limit = class.and_then(|c| c.heap_limit);
    match pane.size_report() {
        Some(Ok(report)) => {
            let size = citrustool::deliver::size_text(report.size);
            let original = citrustool::deliver::size_text(report.original_size);
            let mut line = format!("File: {size} (original {original})");
            if let Some(limit) = limit {
                line.push_str(&format!(
                    " · limit {}",
                    citrustool::deliver::size_text(limit)
                ));
            }
            ui.label(line);
            for warning in &report.warnings {
                ui.label(RichText::new(warning).color(p.warn));
            }
        }
        Some(Err(err)) => {
            ui.label(RichText::new(format!("Size not known: {err}")).color(p.warn));
        }
        None => {}
    }
}

fn languages(ui: &mut Ui, p: &Palette, pane: &mut TextPane) {
    let text = pane.text.clone();
    let Some(open) = pane.open.as_ref() else {
        return;
    };
    let (part, index) = (open.part, open.index);
    let label = open.file.parts[part].labels.get(index).cloned().flatten();
    ui.label(RichText::new("Original").family(FontFamily::Name(MEDIUM.into())));
    let original = open
        .original
        .as_ref()
        .unwrap_or(&open.file)
        .parts
        .get(part)
        .and_then(|m| m.messages.get(index));
    match original {
        Some(message) => {
            let shown = citrustool_text::markup::print(message.tokens(), text.profile);
            ui.add(egui::Label::new(RichText::new(shown).color(p.on_surface_variant)).wrap());
        }
        None => {
            ui.label(RichText::new("No original of this message.").color(p.on_surface_variant));
        }
    }
    let has_original = open.original.is_some();
    if ui
        .add_enabled(has_original, outlined(p, "Restore this message"))
        .on_hover_text("Put this message back as unpacked, and save")
        .clicked()
    {
        pane.restore_message();
        return;
    }
    ui.add_space(8.0);
    ui.label(RichText::new("Every language").family(FontFamily::Name(MEDIUM.into())));
    let mut go = None;
    for (n, msbt) in open.file.parts.iter().enumerate() {
        // the same label, or the same position in a file without labels
        let at = match &label {
            Some(label) => msbt
                .labels
                .iter()
                .position(|l| l.as_deref() == Some(label.as_str())),
            None => (index < msbt.messages.len()).then_some(index),
        };
        ui.horizontal_top(|ui| {
            let name = text.profile.part_name(n);
            let button = ui.selectable_label(n == part, RichText::new(&name).strong());
            if button.clicked()
                && let Some(at) = at
            {
                go = Some((n, at));
            }
            let shown = at.map_or("-".to_string(), |at| open.markup(&text, n, at));
            ui.add(egui::Label::new(shown).wrap());
        });
    }
    if let (Some((n, at)), Some(open)) = (go, pane.open.as_mut()) {
        (open.part, open.index) = (n, at);
    }
}

fn info(ui: &mut Ui, p: &Palette, pane: &mut TextPane) {
    let text = pane.text.clone();
    let Some(open) = pane.open.as_ref() else {
        return;
    };
    let (part, index) = (open.part, open.index);
    let Some(msbt) = open.file.parts.get(part) else {
        return;
    };
    let mut rows: Vec<(&str, String)> = vec![
        (
            "Label",
            msbt.labels
                .get(index)
                .cloned()
                .flatten()
                .unwrap_or_else(|| "none".into()),
        ),
        (
            "Message",
            format!("{} of {}", index + 1, msbt.messages.len()),
        ),
        (
            "Attributes",
            msbt.attribute(index).map_or("none".into(), hex),
        ),
        ("Encoding", format!("{:?}", msbt.encoding)),
        (
            "Parts",
            format!(
                "{} ({})",
                open.file.parts.len(),
                if open.file.umsbt { "UMSBT" } else { "MSBT" }
            ),
        ),
        ("File", open.path.clone()),
    ];
    if let Some(class) = open.class {
        rows.push(("Kind", class.label.clone()));
        if let Some(limit) = class.heap_limit {
            rows.push(("Size limit", citrustool::deliver::size_text(limit)));
        }
    }
    egui::Grid::new("text-expert-info")
        .num_columns(2)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            for (key, value) in rows {
                ui.label(RichText::new(key).color(p.on_surface_variant));
                ui.add(egui::Label::new(value).wrap());
                ui.end_row();
            }
        });
    ui.add_space(8.0);
    ui.label(RichText::new("Markup").family(FontFamily::Name(MEDIUM.into())));
    let markup = open.markup(&text, part, index);
    ui.add(egui::Label::new(RichText::new(&markup).monospace()).wrap());
    ui.add_space(6.0);
    ui.label(RichText::new("Bytes").family(FontFamily::Name(MEDIUM.into())));
    match open.parsed(&text) {
        Ok(tokens) => {
            let bytes = citrustool_text::lms::encode(&tokens, msbt.encoding);
            ui.add(egui::Label::new(RichText::new(hex(&bytes)).monospace().small()).wrap());
        }
        Err(err) => {
            ui.label(RichText::new(err.to_string()).color(p.warn));
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Save, Revert, Restore original file, and what the last one did.
fn buttons(ui: &mut Ui, p: &Palette, pane: &mut TextPane) {
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let (part, index) = (open.part, open.index);
    let mut save = false;
    let mut revert = false;
    let mut restore = false;
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(open.unsaved() > 0, filled(p, "Save"))
            .on_hover_text("Save the file (Ctrl+S)")
            .clicked()
        {
            save = true;
        }
        if ui
            .add_enabled(
                open.drafts.contains_key(&(part, index)),
                outlined(p, "Revert"),
            )
            .on_hover_text("Drop the unsaved edit of this message")
            .clicked()
        {
            revert = true;
        }
        if ui
            .add_enabled(
                open.original.is_some(),
                outlined(p, "Restore original file"),
            )
            .on_hover_text("Put the whole file back as unpacked; unsaved edits are dropped")
            .clicked()
        {
            restore = true;
        }
        if let Some(result) = &open.result {
            let (line, tone) = match result {
                Status::Info(line) => (line, p.ok),
                Status::Error(line) => (line, p.warn),
            };
            ui.add(egui::Label::new(RichText::new(line).color(tone)).truncate());
        }
    });
    save |= ui.input_mut(|i| {
        i.consume_shortcut(&egui::KeyboardShortcut::new(
            egui::Modifiers::COMMAND,
            egui::Key::S,
        ))
    });
    if revert {
        open.drafts.remove(&(part, index));
    }
    if save && open.unsaved() > 0 {
        pane.save();
    }
    if restore {
        pane.restore_file();
    }
}

/// The state's expert windows, for `draw`.
pub(super) fn draw(ui: &mut Ui, state: &mut GuiState) {
    if state.texts.iter().any(|t| t.expert) {
        windows(ui, state);
    }
}

#[cfg(test)]
mod tests {
    use super::insert_at;

    #[test]
    fn tooltips_come_from_the_profile() {
        let acnl = citrustool_text::profile::Profile::for_title(Some(0x0004_0000_0019_8F00));
        assert!(super::explain(acnl, "wait_frames").contains("frames"));
        // old names, numbers and closing tags find the same description
        assert_eq!(
            super::explain(acnl, "pause"),
            super::explain(acnl, "wait_frames")
        );
        assert_eq!(
            super::explain(acnl, "7.0"),
            super::explain(acnl, "wait_frames")
        );
        assert_eq!(
            super::explain(acnl, "/color"),
            super::explain(acnl, "color")
        );
        assert!(super::explain(acnl, "99.1").starts_with("Meaning unknown"));
    }

    #[test]
    fn insert_goes_in_at_the_cursor_or_wraps_the_selection() {
        assert_eq!(
            insert_at("Hello", (5, 5), "{page}", None),
            ("Hello{page}".into(), 11)
        );
        assert_eq!(
            insert_at("Hello", (0, 0), "{page}", None),
            ("{page}Hello".into(), 6)
        );
        assert_eq!(
            insert_at("say hi now", (4, 6), "{color:2}", Some("{color:65535}")),
            ("say {color:2}hi{color:65535} now".into(), 28)
        );
        // without a selection, only the opening tag goes in
        assert_eq!(
            insert_at("ab", (1, 1), "{color:2}", Some("{color:65535}")),
            ("a{color:2}b".into(), 10)
        );
        // characters, not bytes
        assert_eq!(
            insert_at("äö", (1, 1), "{page}", None),
            ("ä{page}ö".into(), 7)
        );
        // an edge inside a tag moves out of it: nothing goes into a tag
        assert_eq!(
            insert_at("a{pause:30}b", (4, 4), "{page}", None),
            ("a{pause:30}{page}b".into(), 17)
        );
        assert_eq!(
            insert_at("lo{pause:30}x", (1, 5), "{color:2}", Some("{color:65535}")),
            ("l{color:2}o{pause:30}{color:65535}x".into(), 34)
        );
        // a cursor past the end lands at the end
        assert_eq!(insert_at("a", (9, 9), "x", None), ("ax".into(), 2));
    }
}
