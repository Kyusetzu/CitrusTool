//! The expert view's Editor tab: the message list with its filters, the message in the chip
//! editor or its raw form (with line numbers, page marks and a width bar per line), the tag
//! toolbar and the tag list after `{` or `[`, find and replace, the diff against the original,
//! the text box preview, and the inspector (tag at the caret, attributes, label, original).

use std::ops::Range;

use eframe::egui::{
    self, Align, Color32, CornerRadius, Event, FontFamily, FontId, Key, Layout, RichText,
    TextFormat, Ui,
    text::{CCursor, CCursorRange, LayoutJob},
    text_edit::TextEditState,
};

use crate::scheme::Roles;
use crate::state::Status;
use crate::text::{Complete, FindScope, ListFilter, TextPane};
use crate::theme::MEDIUM;
use crate::widgets;
use citrustool_text::lms::Token;
use citrustool_text::msbp::{Catalogue, ParamKind};
use citrustool_text::profile::Profile;

/// Size presets the toolbar offers (ACNL uses these most).
const SIZES: [u16; 4] = [75, 100, 150, 200];
/// The gutter's width (line numbers, page marks) and the width bars' column.
const GUTTER: f32 = 56.0;
const BARS: f32 = 148.0;
/// The rows of tag chips shown under the editor at once.
const TAG_ROWS: f32 = 3.0;
/// The room the editor keeps under the toolbar and the find bar; with less the column scrolls.
const EDITOR_ROOM: f32 = 140.0;
/// The most entries the tag list shows.
const SHOWN: usize = 60;

/// The note when a chip edit would leave the markup broken.
pub(super) const REFUSED: &str =
    "That edit would break the markup, so it was not taken. Type { for the tag list.";

/// Where the height of the toolbar and the find bar, as last drawn, is kept.
fn head_id() -> egui::Id {
    egui::Id::unique("text-expert-head")
}

/// The least the inspector is wide: its longest button's label, whole.
const INSPECTOR_MIN: f32 = 192.0;

/// The Editor tab, `height` high.
pub(super) fn editor_tab(ui: &mut Ui, roles: &Roles, pane: &mut TextPane, height: f32) {
    let r = crate::look::of(ui).roles;
    let width = ui.available_width();
    let list = width * 0.17;
    let side = INSPECTOR_MIN + 2.0 * crate::look::SIZE.gap;
    let cards = [
        (r.surface_container_low, list),
        (
            r.surface_container_lowest,
            (width * 0.615).min(width - list - side),
        ),
        (r.surface_container, 0.0),
    ];
    let mut caret = None;
    super::columns(ui, height, cards, |ui, column| match column {
        0 => message_list(ui, roles, pane),
        // the toolbar stays; the body under it scrolls on its own. Only a low window, with no
        // room left for the editor, scrolls the whole column
        1 => {
            let head: f32 = ui.data(|d| d.get_temp(head_id())).unwrap_or(0.0);
            let room = ui.available_height();
            let roomy = room - head >= EDITOR_ROOM;
            let area = (!roomy).then(|| {
                egui::ScrollArea::vertical()
                    .id_salt("text-expert-centre")
                    .auto_shrink([false, false])
            });
            let id = egui::Id::unique("text-expert-centre");
            caret = super::scrolled(ui, id, area, |ui| centre(ui, roles, pane, roomy));
        }
        _ => {
            egui::ScrollArea::vertical()
                .id_salt("text-expert-inspector")
                .auto_shrink([false, false])
                .show(ui, |ui| inspector(ui, roles, pane, caret.take()));
        }
    });
}

/// Every message of the part, marked changed, too wide or with problems; filtered by label or
/// text, and by All, Changed, Problems or a tag.
fn message_list(ui: &mut Ui, roles: &Roles, pane: &mut TextPane) {
    let t = crate::look::of(ui);
    let text = pane.text.clone();
    let font = pane.font();
    let problems: std::collections::BTreeMap<usize, usize> = {
        let part = pane.open.as_ref().map_or(0, |o| o.part);
        let mut counts = std::collections::BTreeMap::new();
        for v in pane.violations() {
            if v.part == Some(part)
                && let Some(i) = v.message
            {
                // a line too wide shows as "too wide" already
                let other = usize::from(v.rule != citrustool_text::checks::Rule::BoxWidth);
                *counts.entry(i).or_insert(0) += other;
            }
        }
        counts
    };
    let tag_names: Vec<String> = pane.file_tags().iter().map(|(n, _)| n.clone()).collect();
    let mut list = pane.view.list.clone();
    let tagged: Vec<usize> = match &list {
        ListFilter::Tag(name) => pane.tag_messages(name).to_vec(),
        _ => Vec::new(),
    };
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let label = ui.label("Filter");
    ui.add(super::tall_text_input(
        egui::TextEdit::singleline(&mut open.filter)
            .id_salt("text-expert-filter")
            .hint_text("label or text")
            .desired_width(f32::INFINITY),
    ))
    .labelled_by(label.id);
    ui.horizontal_wrapped(|ui| {
        for (filter, name) in [
            (ListFilter::All, "All"),
            (ListFilter::Changed, "Changed"),
            (ListFilter::Problems, "Problems"),
        ] {
            if ui
                .add(widgets::filter_chip(&t, name, list == filter))
                .clicked()
            {
                list = filter;
            }
        }
        let shown = match &list {
            ListFilter::Tag(name) => format!("Tag: {name}"),
            _ => "By tag".to_string(),
        };
        super::menu_chip(
            ui,
            widgets::chip(&t, &shown).enabled(!tag_names.is_empty()),
            |ui| {
                for name in &tag_names {
                    if ui.button(RichText::new(name).monospace()).clicked() {
                        list = ListFilter::Tag(name.clone());
                        ui.close();
                    }
                }
            },
        )
        .on_hover_text("Only the messages with this tag");
    });
    let visible: Vec<usize> = open
        .visible(&text)
        .to_vec()
        .into_iter()
        .filter(|&i| match &list {
            ListFilter::All => true,
            ListFilter::Changed => open.changed(i),
            ListFilter::Problems => problems.contains_key(&i),
            ListFilter::Tag(_) => tagged.binary_search(&i).is_ok(),
        })
        .collect();
    let row = t.size.tree_row;
    ui.spacing_mut().item_spacing.y = 2.0;
    let height = ui.available_height();
    let text_box = open.class.and_then(|c| c.text_box.clone());
    let mut chosen = list_keys(ui, &visible, open.index);
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt(("text-expert-messages", &open.path, open.part))
        .max_height(height)
        .auto_shrink([false, false]);
    // a row reached by the keys comes into view
    if let Some(at) = chosen.and_then(|i| visible.iter().position(|&v| v == i)) {
        let pitch = row + ui.spacing().item_spacing.y;
        scroll = scroll.vertical_scroll_offset((at as f32 * pitch - height / 3.0).max(0.0));
    }
    scroll.show_rows(ui, row, visible.len(), |ui, range| {
        for &i in &visible[range] {
            let label = open.file.parts[open.part].labels[i]
                .clone()
                .unwrap_or_else(|| format!("#{i}"));
            let mut marks = Vec::new();
            if open.changed(i) {
                marks.push("changed".to_string());
            }
            // measured only for the rows on screen
            let wide = match (&text_box, &font) {
                (Some(text_box), Some(font)) => {
                    citrustool_text::markup::parse(&open.markup(&text, open.part, i), text.profile)
                        .is_ok_and(|tokens| {
                            citrustool_text::measure::measure(&tokens, text.profile, text_box, font)
                                .over_count()
                                > 0
                        })
                }
                _ => false,
            };
            if wide {
                marks.push("too wide".into());
            }
            if let Some(&n) = problems.get(&i).filter(|&&n| n > 0) {
                marks.push(if n == 1 {
                    "1 problem".into()
                } else {
                    format!("{n} problems")
                });
            }
            // the state first, so a cut-short row still says it in words
            let mark = match marks.join(", ") {
                m if m.is_empty() => m,
                m => {
                    let mut chars = m.chars();
                    let first = chars.next().map(|c| c.to_uppercase().to_string());
                    format!("{}{}: ", first.unwrap_or_default(), chars.as_str())
                }
            };
            let line = format!("{mark}{label}  {}", open.preview(&text, i));
            let warn = (wide || problems.contains_key(&i)).then_some(roles.warning);
            if widgets::dense_row(ui, &t, &line, warn, open.index == i).clicked() {
                chosen = Some(i);
            }
        }
    });
    if visible.is_empty() {
        ui.label(RichText::new("No message matches.").color(roles.on_surface_variant));
    }
    if let Some(i) = chosen {
        open.index = i;
    }
    pane.view.list = list;
}

/// The list's keys while no text field has the focus: Up and Down move to the row before or
/// after, Home and End to the first and the last. The message they reach, if another.
pub(super) fn list_keys(ui: &mut Ui, visible: &[usize], index: usize) -> Option<usize> {
    if ui.ctx().text_edit_focused() || visible.is_empty() {
        return None;
    }
    let at = visible.iter().position(|&i| i == index);
    let last = visible.len() - 1;
    let mut to = None;
    ui.input_mut(|i| {
        if i.consume_key(egui::Modifiers::NONE, Key::ArrowDown) {
            to = Some(at.map_or(0, |a| (a + 1).min(last)));
        }
        if i.consume_key(egui::Modifiers::NONE, Key::ArrowUp) {
            to = Some(at.map_or(0, |a| a.saturating_sub(1)));
        }
        if i.consume_key(egui::Modifiers::NONE, Key::Home) {
            to = Some(0);
        }
        if i.consume_key(egui::Modifiers::NONE, Key::End) {
            to = Some(last);
        }
    });
    to.map(|t| visible[t]).filter(|&i| i != index)
}

/// A tag the toolbar and the tag list offer: its markup and raw forms (zero parameters), and
/// what it takes.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Offer {
    pub id: String,
    pub name: String,
    pub params: String,
    pub markup: String,
    pub raw: String,
}

/// The bytes a parameter of `kind` takes when it is empty.
fn param_size(kind: ParamKind) -> usize {
    match kind {
        ParamKind::U8 | ParamKind::S8 | ParamKind::List => 1,
        // an empty string is its u16 length
        ParamKind::U16 | ParamKind::S16 | ParamKind::String => 2,
        ParamKind::U32 | ParamKind::S32 | ParamKind::F32 => 4,
        ParamKind::Unknown(_) => 0,
    }
}

pub(super) fn kind_name(kind: ParamKind) -> String {
    match kind {
        ParamKind::U8 => "u8".into(),
        ParamKind::U16 => "u16".into(),
        ParamKind::U32 => "u32".into(),
        ParamKind::S8 => "s8".into(),
        ParamKind::S16 => "s16".into(),
        ParamKind::S32 => "s32".into(),
        ParamKind::F32 => "f32".into(),
        ParamKind::String => "text".into(),
        ParamKind::List => "list".into(),
        ParamKind::Unknown(id) => format!("type {id}"),
    }
}

/// The tags to offer: the catalogue's when it names any, else the profile's.
pub(super) fn offers(profile: &Profile, catalogue: Option<&Catalogue>) -> (bool, Vec<Offer>) {
    let make = |group: u16, kind: u16, params: Vec<u8>, name: String, takes: String| {
        let token = Token::Tag {
            group,
            kind,
            params,
        };
        Offer {
            id: format!("{group}.{kind}"),
            name,
            params: takes,
            markup: citrustool_text::markup::print(std::slice::from_ref(&token), profile),
            raw: citrustool_text::markup::print_raw(std::slice::from_ref(&token)),
        }
    };
    if let Some(catalogue) = catalogue.filter(|c| c.groups.iter().any(|g| !g.tags.is_empty())) {
        let all = catalogue
            .groups
            .iter()
            .flat_map(|g| {
                g.tags.iter().map(move |t| {
                    let size = t.params.iter().map(|p| param_size(p.kind)).sum();
                    let takes = if t.params.is_empty() {
                        "no parameters".to_string()
                    } else {
                        t.params
                            .iter()
                            .map(|p| format!("{} {}", kind_name(p.kind), p.name))
                            .collect::<Vec<_>>()
                            .join(", ")
                    };
                    make(g.index, t.index, vec![0; size], t.name.clone(), takes)
                })
            })
            .collect();
        return (true, all);
    }
    let all = profile
        .tags
        .iter()
        .map(|t| {
            let (size, takes) = match t.value {
                citrustool_text::profile::Value::U16 => (2, "u16 value"),
                citrustool_text::profile::Value::U32 => (4, "u32 value"),
                citrustool_text::profile::Value::Hex => (0, "bytes"),
            };
            make(t.group, t.kind, vec![0; size], t.name.clone(), takes.into())
        })
        .collect();
    (false, all)
}

/// The Game Freak codes a GF text file takes, each with as many zero parameters as it needs
/// at least.
pub(super) fn gf_offers() -> Vec<Offer> {
    citrustool_text::gfcodes::KNOWN
        .iter()
        .map(|&(code, counts)| {
            let n = counts.first().copied().unwrap_or(0) as usize;
            let token = Token::Gf {
                code,
                params: vec![0; n],
            };
            let takes = counts
                .iter()
                .map(u8::to_string)
                .collect::<Vec<_>>()
                .join(" or ");
            Offer {
                id: format!("{code:04x}"),
                // found by its meaning and its name
                name: match citrustool_text::gfcodes::name(code) {
                    Some((name, meaning)) => format!("{meaning} · {name}"),
                    None => format!("{} {code:04X}", citrustool_text::gfcodes::group(code)),
                },
                params: format!("{takes} parameters"),
                markup: citrustool_text::markup::print(
                    std::slice::from_ref(&token),
                    Profile::generic(),
                ),
                raw: citrustool_text::markup::print_raw(std::slice::from_ref(&token)),
            }
        })
        .collect()
}

/// The offers whose name or id contain `filter` (any case).
pub(super) fn filtered<'a>(offers: &'a [Offer], filter: &str) -> Vec<&'a Offer> {
    let needle = filter.to_lowercase();
    offers
        .iter()
        .filter(|o| {
            needle.is_empty() || o.name.to_lowercase().contains(&needle) || o.id.contains(&needle)
        })
        .collect()
}

/// The ids of the Editor tab's fields for (path, part, index).
pub(super) fn chips_id(path: &str, part: usize, index: usize) -> egui::Id {
    super::text_editor::editor_id(("text-expert", path, part, index))
}

pub(super) fn raw_id(path: &str, part: usize, index: usize) -> egui::Id {
    egui::Id::unique(("text-expert-raw", path, part, index))
}

/// The caret of the field `id` as a char range (from, to), if it has one.
pub(super) fn selection(ctx: &egui::Context, id: egui::Id) -> Option<(usize, usize)> {
    TextEditState::load(ctx, id)
        .and_then(|s| s.cursor.char_range())
        .map(|r| {
            let (a, b) = (r.primary.index.0, r.secondary.index.0);
            (a.min(b), a.max(b))
        })
}

fn set_caret(ctx: &egui::Context, id: egui::Id, at: usize) {
    let mut state = TextEditState::load(ctx, id).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(CCursorRange::one(CCursor::new(at))));
    state.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
}

/// `text` with `insert` in place of the char range `(from, to)`, and the caret after it.
fn splice(text: &str, (from, to): (usize, usize), insert: &str) -> (String, usize) {
    let byte = |chars: usize| {
        text.char_indices()
            .nth(chars)
            .map_or(text.len(), |(at, _)| at)
    };
    let (a, b) = (byte(from), byte(to.max(from)));
    (
        format!("{}{insert}{}", &text[..a], &text[b..]),
        from + insert.chars().count(),
    )
}

/// What the centre gives the inspector: the selected message's text as the editor shows it,
/// whether that is the raw form, and the caret in it.
pub(super) struct Caret {
    text: String,
    raw: bool,
    at: Option<(usize, usize)>,
}

/// The part chooser, the toolbar, the mode row, find and replace, the editor with its gutter
/// and width bars, the diff, the tags of the file and the text box preview.
fn centre(ui: &mut Ui, roles: &Roles, pane: &mut TextPane, scrolls: bool) -> Option<Caret> {
    let top = ui.cursor().top();
    let text = pane.text.clone();
    let colors = pane.colors().to_vec();
    let file_tags = pane.file_tags().to_vec();
    let (from_msbp, offers) = if pane.is_gf() {
        (false, gf_offers())
    } else {
        offers(text.profile, pane.catalogue().as_deref())
    };
    let fit = pane.fit();
    let font_ok = pane.font().is_some();
    let lines_per_page = pane.box_lines();
    let size = pane.size_report();
    let find_count = pane.find_count();
    let can_undo_replace = pane.can_undo_replace();
    let epoch = pane.undo_epoch(true);
    let t = crate::look::of(ui);
    let open = pane.open.as_mut()?;
    if !open.has_message() {
        ui.label(RichText::new("This part has no messages.").color(roles.on_surface_variant));
        return None;
    }
    let (part, index) = (open.part, open.index);
    let path = open.path.clone();
    let view = &mut pane.view;
    // raw text that does not parse is shown as typed, in Raw, until it is fixed or reverted
    let broken = open.broken((part, index)).cloned();
    let raw = view.raw || broken.is_some();
    // "English, greeting_morning, markup", then the languages
    let label = open.file.parts[part].labels[index]
        .clone()
        .unwrap_or_else(|| format!("#{index}"));
    let parts = open.file.parts.len();
    let row = ui.spacing().interact_size.y;
    ui.spacing_mut().interact_size.y = t.size.chip;
    let heading = ui
        .horizontal_wrapped(|ui| {
            let heading = ui.label(
                RichText::new(format!(
                    "{}, {label}, {}",
                    text.profile.part_name(part),
                    if raw { "raw" } else { "markup" }
                ))
                .family(FontFamily::Name(MEDIUM.into())),
            );
            if parts > 1 {
                ui.add_space(12.0);
                for i in 0..parts {
                    let name = text.profile.part_name(i);
                    let selected = open.part == i;
                    if ui.add(widgets::filter_chip(&t, &name, selected)).clicked() && !selected {
                        open.part = i;
                        let count = open.file.parts[i].messages.len();
                        open.index = open.index.min(count.saturating_sub(1));
                    }
                }
            }
            heading
        })
        .inner;
    ui.spacing_mut().interact_size.y = row;
    if (open.part, open.index) != (part, index) {
        // another language: drawn from the next frame
        ui.ctx().request_repaint();
        return None;
    }
    let markup_now = open.markup(&text, part, index);
    // the raw text of this message: kept while it does not parse, else made from the markup
    let raw_text = match (&broken, &view.raw_text) {
        (Some((raw_text, _)), _) => Some(raw_text.clone()),
        (None, Some((key, raw_text))) if *key == (part, index) => Some(raw_text.clone()),
        _ => citrustool_text::markup::parse(&markup_now, text.profile)
            .ok()
            .map(|tokens| citrustool_text::markup::print_raw(&tokens)),
    };
    let id = if raw {
        raw_id(&path, part, index)
    } else {
        chips_id(&path, part, index)
    };
    let mut insert: Option<(String, Option<String>)> = None;
    ui.add_space(4.0);
    toolbar(ui, roles, text.profile, &colors, &offers, raw, &mut insert);
    // Chips or Raw, Diff, Find
    ui.horizontal_wrapped(|ui| {
        let mut form = raw;
        let forms = [(false, "Chips"), (true, "Raw")];
        if let Some(chosen) = widgets::segmented(ui, &t, &forms, &mut form) {
            if chosen && raw_text.is_none() {
                open.result = Some(Status::Error(
                    "The markup does not parse, so it has no raw form yet.".into(),
                ));
            } else if !chosen && broken.is_some() {
                open.result = Some(Status::Error(
                    "The raw text does not parse: fix it or revert the message first.".into(),
                ));
            } else {
                view.raw = chosen;
                view.raw_text = None;
                view.complete = None;
            }
        }
        if ui
            .add(widgets::filter_chip(&t, "Diff", view.diff))
            .on_hover_text("The message against its original")
            .clicked()
        {
            view.diff = !view.diff;
        }
        let open_find = view.find.is_some();
        if ui
            .add(widgets::filter_chip(&t, "Find and replace", open_find))
            .on_hover_text(shortcut!("", " F, Ctrl H"))
            .clicked()
        {
            view.find = if open_find {
                None
            } else {
                Some(crate::text::FindBar {
                    focus: Some(false),
                    ..Default::default()
                })
            };
        }
    });
    // Some(Some(all)): Replace or Replace all; Some(None): Undo replace all
    let mut replace: Option<Option<bool>> = None;
    if let Some(find) = view.find.as_mut() {
        find_bar(
            ui,
            roles,
            find,
            find_count.as_ref(),
            can_undo_replace,
            &mut replace,
        );
    }
    ui.add_space(4.0);
    // the tag list takes `{` (chips) or `[` (raw), then the keys it needs, before the editor
    let opener = if raw { "[" } else { "{" };
    let focused = ui.memory(|m| m.has_focus(id));
    let mut chosen: Option<Offer> = None;
    let mut literal_bracket = false;
    if focused {
        complete_keys(
            ui,
            view,
            opener,
            &filtered(&offers, view.complete.as_ref().map_or("", |c| &c.filter)),
            &mut chosen,
            &mut literal_bracket,
        );
    }
    let tokens = citrustool_text::markup::parse(&markup_now, text.profile);
    let line_fits = match (&fit, &tokens) {
        (Some(Ok(fit)), Ok(tokens)) => line_fits(tokens, text.profile, fit),
        _ => Vec::new(),
    };
    let mut shown_text = if raw {
        raw_text.clone().unwrap_or_default()
    } else {
        markup_now.clone()
    };
    let mut raw_error = broken.map(|(_, why)| why);
    // under the toolbar: the editor, the diff and the preview scroll, with a bar that shows
    // there is more
    let head = ui.cursor().top() - top;
    if ui.data(|d| d.get_temp::<f32>(head_id())) != Some(head) {
        ui.data_mut(|d| d.insert_temp(head_id(), head));
        ui.ctx().request_repaint();
    }
    let body = |ui: &mut Ui| {
        let row_start = ui.cursor().left();
        let (galley, galley_pos, editor_rect) = ui
            .horizontal_top(|ui| {
                ui.add_space(GUTTER);
                let editor_width = (ui.available_width() - BARS).max(120.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(editor_width, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        if raw {
                            let output = super::text_input(
                                egui::TextEdit::multiline(&mut shown_text)
                                    .id(id)
                                    .font(egui::TextStyle::Monospace)
                                    .desired_rows(8)
                                    .desired_width(f32::INFINITY),
                            )
                            .show(ui);
                            let response = output.response.response.labelled_by(heading.id);
                            if response.changed() {
                                match citrustool_text::markup::parse_raw(&shown_text) {
                                    Ok(tokens) => {
                                        open.edit(
                                            &text,
                                            citrustool_text::markup::print(&tokens, text.profile),
                                        );
                                        view.raw_text = Some(((part, index), shown_text.clone()));
                                        raw_error = None;
                                    }
                                    Err(err) => {
                                        // an unsaved edit of its own, which Save refuses
                                        // until it is fixed
                                        open.set_broken(
                                            (part, index),
                                            shown_text.clone(),
                                            err.to_string(),
                                        );
                                        raw_error = Some(err.to_string());
                                    }
                                }
                            }
                            (output.galley, output.galley_pos, response.rect)
                        } else {
                            let parses =
                                |m: &str| citrustool_text::markup::parse(m, text.profile).is_ok();
                            // tags may go, but the markup stays valid
                            let gate = |before: &str, after: &str| parses(after) || !parses(before);
                            let options = super::text_editor::ChipOptions {
                                id,
                                label: Some(heading.id),
                                rows: 8,
                                whole_tags: true,
                                size: 15.0,
                                epoch,
                            };
                            let out = super::text_editor::chip_editor(
                                ui,
                                roles,
                                &mut shown_text,
                                options,
                                &gate,
                            );
                            if out.changed {
                                open.edit(&text, shown_text.clone());
                            } else if out.refused {
                                open.result = Some(Status::Error(REFUSED.into()));
                            }
                            (out.galley.0, out.galley.1, out.response.rect)
                        }
                    },
                )
                .inner
            })
            .inner;
        gutter(
            ui,
            roles,
            &galley,
            galley_pos,
            row_start,
            editor_rect.right() + 8.0,
            if font_ok { &line_fits } else { &[] },
        );
        // the tag list under the caret
        if view.complete.is_some() {
            let caret = selection(ui.ctx(), id).map_or(0, |s| s.0);
            let at = galley
                .pos_from_cursor(CCursor::new(caret))
                .translate(galley_pos.to_vec2());
            let list = filtered(&offers, view.complete.as_ref().map_or("", |c| &c.filter));
            if let Some(complete) = view.complete.as_mut() {
                complete_popup(
                    ui,
                    roles,
                    at.left_bottom(),
                    complete,
                    from_msbp,
                    opener,
                    &list,
                    &mut chosen,
                );
            }
        }
        if let Some(error) = &raw_error {
            ui.label(
                RichText::new(format!("Does not parse yet, so Save waits: {error}"))
                    .color(roles.warning),
            );
        } else if let Err(err) = &tokens {
            ui.label(RichText::new(err.to_string()).color(roles.warning));
        }
        // what goes in: a tag from the list, a literal bracket, a toolbar button
        let sel = selection(ui.ctx(), id).unwrap_or_else(|| {
            let end = shown_text.chars().count();
            (end, end)
        });
        let mut put: Option<(String, usize)> = None;
        if let Some(offer) = chosen {
            view.complete = None;
            let what = if raw { &offer.raw } else { &offer.markup };
            put = Some(if raw {
                splice(&shown_text, sel, what)
            } else {
                insert_at(&shown_text, sel, what, None)
            });
        } else if literal_bracket {
            // `{{` and `[[` are a literal brace and bracket
            view.complete = None;
            let twice = opener.repeat(2);
            put = Some(if raw {
                splice(&shown_text, sel, &twice)
            } else {
                insert_at(&shown_text, sel, &twice, None)
            });
        } else if let Some((before, after)) = insert.take() {
            put = Some(if raw {
                splice(&shown_text, sel, &before)
            } else {
                insert_at(&shown_text, sel, &before, after.as_deref())
            });
        }
        if let Some((edited, caret)) = put {
            if raw {
                match citrustool_text::markup::parse_raw(&edited) {
                    Ok(tokens) => {
                        open.edit(&text, citrustool_text::markup::print(&tokens, text.profile));
                        view.raw_text = Some(((part, index), edited.clone()));
                    }
                    Err(err) => {
                        open.set_broken((part, index), edited.clone(), err.to_string());
                    }
                }
            } else {
                open.edit(&text, edited.clone());
            }
            set_caret(ui.ctx(), id, caret);
            shown_text = edited;
        }
        if view.diff {
            let original = open
                .original
                .as_ref()
                .unwrap_or(&open.file)
                .parts
                .get(part)
                .and_then(|m| m.messages.get(index))
                .map(|m| citrustool_text::markup::print(m.tokens(), text.profile))
                .unwrap_or_default();
            diff(ui, roles, &original, &open.markup(&text, part, index));
        }
        tag_list(
            ui,
            roles,
            text.profile,
            &file_tags,
            &open.markup(&text, part, index),
            &mut insert,
        );
        if let Some((before, _)) = insert.take() {
            if raw {
                // the list shows markup: the raw form of the same tag goes in
                if let Ok(tokens) = citrustool_text::markup::parse(&before, text.profile) {
                    let (edited, caret) = splice(
                        &shown_text,
                        sel,
                        &citrustool_text::markup::print_raw(&tokens),
                    );
                    match citrustool_text::markup::parse_raw(&edited) {
                        Ok(tokens) => {
                            open.edit(&text, citrustool_text::markup::print(&tokens, text.profile));
                            view.raw_text = Some(((part, index), edited));
                        }
                        Err(err) => {
                            open.set_broken((part, index), edited, err.to_string());
                        }
                    }
                    set_caret(ui.ctx(), id, caret);
                }
            } else {
                let (edited, caret) = insert_at(&shown_text, sel, &before, None);
                open.edit(&text, edited);
                set_caret(ui.ctx(), id, caret);
            }
        }
        ui.add_space(8.0);
        preview(
            ui,
            roles,
            open.class,
            fit,
            lines_per_page,
            &colors,
            size,
            text.profile,
        );
        let caret = selection(ui.ctx(), id);
        let shown = if raw {
            match (open.broken((part, index)), &view.raw_text) {
                (Some((t, _)), _) => t.clone(),
                (None, Some((k, t))) if *k == (part, index) => t.clone(),
                _ => raw_text.unwrap_or_default(),
            }
        } else {
            open.markup(&text, part, index)
        };
        (caret, shown)
    };
    // in a scrolled column the body takes its own height
    let area = scrolls.then(|| {
        egui::ScrollArea::vertical()
            .id_salt(("text-expert-body", &path, part, index))
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
            // what is left under the toolbar, never more: the Save row stays where it is
            .max_height(ui.available_height())
            .min_scrolled_height(ui.available_height().min(64.0))
    });
    let body_id = egui::Id::unique(("text-expert-body", &path, part, index));
    let (caret, shown) = super::scrolled(ui, body_id, area, body);
    if replace == Some(None) {
        pane.undo_replace();
    } else if let Some(Some(all)) = replace {
        let result = pane.replace(all);
        if let Some(open) = pane.open.as_mut() {
            open.result = Some(match result {
                Ok((0, _)) => Status::Info("Nothing to replace".into()),
                Ok((n, m)) => Status::Info(format!(
                    "Replaced {n} {} in {m} {}, not saved yet{}",
                    if n == 1 { "match" } else { "matches" },
                    if m == 1 { "message" } else { "messages" },
                    if all {
                        "; Undo replace all takes it back"
                    } else {
                        ""
                    }
                )),
                Err(err) => Status::Error(format!("Not replaced: {err}")),
            });
        }
    }
    Some(Caret {
        text: shown,
        raw,
        at: caret,
    })
}

/// The tag list's keys while the field has the focus: `opener` opens it; then typing filters,
/// the arrows move, Enter takes the highlighted tag, Backspace on an empty filter closes it.
/// They are taken out of the input, so the field never sees them.
fn complete_keys(
    ui: &mut Ui,
    view: &mut crate::text::ExpertView,
    opener: &str,
    list: &[&Offer],
    chosen: &mut Option<Offer>,
    literal_bracket: &mut bool,
) {
    ui.input_mut(|i| {
        let mut keep = Vec::with_capacity(i.events.len());
        for event in std::mem::take(&mut i.events) {
            let Some(complete) = view.complete.as_mut() else {
                if matches!(&event, Event::Text(t) if t == opener) {
                    view.complete = Some(Complete::default());
                } else {
                    keep.push(event);
                }
                continue;
            };
            match &event {
                // the opener again at once: `[[` or `{{`, a literal bracket or brace
                Event::Text(t) if t == opener && complete.filter.is_empty() => {
                    *literal_bracket = true;
                }
                Event::Text(t) => {
                    complete.filter.push_str(t);
                    complete.selected = 0;
                }
                Event::Key {
                    key, pressed: true, ..
                } => match key {
                    Key::ArrowDown => {
                        // only what the list shows
                        complete.selected =
                            (complete.selected + 1).min(list.len().min(SHOWN).saturating_sub(1));
                    }
                    Key::ArrowUp => complete.selected = complete.selected.saturating_sub(1),
                    Key::Enter | Key::Tab => {
                        *chosen = list.get(complete.selected).map(|o| (*o).clone());
                        if chosen.is_none() {
                            view.complete = None;
                        }
                    }
                    Key::Backspace => {
                        if complete.filter.pop().is_none() {
                            view.complete = None;
                        }
                    }
                    _ => keep.push(event),
                },
                // their releases go with the presses
                Event::Key {
                    key: Key::ArrowDown | Key::ArrowUp | Key::Enter | Key::Tab | Key::Backspace,
                    ..
                } => {}
                _ => keep.push(event),
            }
        }
        i.events = keep;
    });
}

/// The frame of the tag list: opaque (surface container high), so the editor text under the
/// popup cannot show through it.
fn complete_frame(roles: &Roles) -> egui::Frame {
    egui::Frame::new()
        .fill(roles.surface_container_high)
        .shadow(crate::theme::MENU_SHADOW)
        .corner_radius(crate::look::RADIUS.menu)
        .inner_margin(egui::Margin::same(8))
}

/// The tag list under the caret.
#[expect(
    clippy::too_many_arguments,
    reason = "one popup, drawn from the centre's parts"
)]
fn complete_popup(
    ui: &mut Ui,
    roles: &Roles,
    at: egui::Pos2,
    complete: &mut Complete,
    from_msbp: bool,
    opener: &str,
    list: &[&Offer],
    chosen: &mut Option<Offer>,
) {
    egui::Area::new(egui::Id::unique("text-expert-complete"))
        .order(egui::Order::Foreground)
        .fixed_pos(at + egui::vec2(0.0, 4.0))
        .show(ui.ctx(), |ui| {
            complete_frame(roles).show(ui, |ui| {
                ui.set_width(320.0);
                let source = if from_msbp { "MSBP" } else { "game profile" };
                ui.label(
                    RichText::new(format!("Tags from the {source}, type to filter"))
                        .small()
                        .color(roles.on_surface_variant),
                );
                ui.label(RichText::new(format!("{opener}{}", complete.filter)).monospace());
                if list.is_empty() {
                    ui.label(RichText::new("No tag matches.").color(roles.on_surface_variant));
                }
                egui::ScrollArea::vertical()
                    .max_height(240.0)
                    .show(ui, |ui| {
                        for (n, offer) in list.iter().enumerate().take(SHOWN) {
                            let selected = n == complete.selected;
                            let mut job = LayoutJob::default();
                            let muted = roles.on_surface_variant;
                            job.append(
                                &format!("{}  ", offer.id),
                                0.0,
                                TextFormat::simple(FontId::monospace(11.0), muted),
                            );
                            job.append(
                                &offer.name,
                                0.0,
                                TextFormat::simple(FontId::proportional(13.0), roles.on_surface),
                            );
                            job.append(
                                &format!(", {}", offer.params),
                                0.0,
                                TextFormat::simple(FontId::proportional(12.0), muted),
                            );
                            let response = ui.selectable_label(selected, job);
                            if selected {
                                response.scroll_to_me(None);
                            }
                            if response.clicked() {
                                *chosen = Some((*offer).clone());
                            }
                        }
                    });
                ui.label(
                    RichText::new("Arrows choose, Enter puts it in, Esc closes")
                        .small()
                        .color(roles.on_surface_variant),
                );
            });
        });
}

/// One fit line per markup line: its width and the box's limit, and the page it starts (when
/// the message has several).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct LineMark {
    pub width: u32,
    pub limit: u32,
    pub page: Option<usize>,
}

/// The fit lines of `fit` laid on the markup lines of `tokens`: a newline ends a markup line
/// and a fit line, a page break only a fit line. A markup line holding a page break shows its
/// widest piece.
pub(super) fn line_fits(
    tokens: &[Token],
    profile: &Profile,
    fit: &citrustool_text::measure::Fit,
) -> Vec<Option<LineMark>> {
    let flat: Vec<&citrustool_text::measure::LineFit> = fit.pages.iter().flatten().collect();
    let mut starts = std::collections::BTreeMap::new();
    let mut at = 0;
    for (n, page) in fit.pages.iter().enumerate() {
        starts.insert(at, n + 1);
        at += page.len();
    }
    let several = fit.pages.len() > 1;
    let mut lines: Vec<Vec<usize>> = vec![Vec::new()];
    let mut next = 0;
    // a page break with nothing after it on its line: the new page's first fit line is empty
    // and the page shows from the next markup line on
    let mut page_ends_line = false;
    for token in tokens {
        match token {
            Token::Text(text) => {
                for c in text.chars() {
                    if c == '\n' {
                        if page_ends_line {
                            lines.push(vec![next]);
                        } else {
                            lines.last_mut().expect("one line at least").push(next);
                            lines.push(Vec::new());
                        }
                        next += 1;
                    }
                    page_ends_line = false;
                }
            }
            Token::Tag { group, kind, .. } if profile.is_page(*group, *kind) => {
                lines.last_mut().expect("one line at least").push(next);
                next += 1;
                page_ends_line = true;
            }
            _ => page_ends_line = false,
        }
    }
    if next < flat.len() {
        lines.last_mut().expect("one line at least").push(next);
    }
    lines
        .into_iter()
        .map(|pieces| {
            let pieces: Vec<usize> = pieces.into_iter().filter(|&i| i < flat.len()).collect();
            let widest = pieces.iter().max_by_key(|&&i| flat[i].width)?;
            Some(LineMark {
                width: flat[*widest].width,
                limit: flat[*widest].limit,
                page: several
                    .then(|| pieces.iter().find_map(|i| starts.get(i).copied()))
                    .flatten(),
            })
        })
        .collect()
}

/// Line numbers and page marks left of the editor, a width bar per line right of it.
fn gutter(
    ui: &mut Ui,
    roles: &Roles,
    galley: &egui::Galley,
    galley_pos: egui::Pos2,
    left: f32,
    bars: f32,
    marks: &[Option<LineMark>],
) {
    let mut line = 0;
    let mut starts = true;
    let painter = ui.painter().clone();
    for row in &galley.rows {
        if starts {
            let rect = row.rect().translate(galley_pos.to_vec2());
            painter.text(
                egui::pos2(left + 4.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                (line + 1).to_string(),
                FontId::monospace(11.0),
                roles.on_surface_variant,
            );
            if let Some(Some(mark)) = marks.get(line) {
                if let Some(page) = mark.page {
                    painter.text(
                        egui::pos2(left + 22.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        format!("page {page}"),
                        FontId::proportional(9.0),
                        roles.on_surface_variant,
                    );
                }
                let bar = egui::Rect::from_min_size(
                    egui::pos2(bars, rect.center().y - 9.0),
                    egui::vec2(BARS - 8.0, 18.0),
                );
                // beside the editor, not in its row: nothing is allocated in the parent
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(bar)
                        .layout(Layout::left_to_right(Align::Center)),
                );
                super::text::width_bar(&mut child, roles, mark.width, mark.limit);
            }
            line += 1;
        }
        starts = row.ends_with_newline;
    }
}

/// The message against its original, word by word: added words underlined, removed ones
/// struck through (the shape says it, not only the tone).
fn diff(ui: &mut Ui, roles: &Roles, original: &str, now: &str) {
    use citrustool_text::diff::Span;
    let spans = citrustool_text::diff::message_diff(original, now);
    let (mut added, mut removed) = (0, 0);
    let mut job = LayoutJob::default();
    let font = FontId::proportional(14.0);
    for span in &spans {
        let format = match span {
            Span::Same(_) => TextFormat::simple(font.clone(), roles.on_surface),
            Span::Added(_) => {
                added += 1;
                TextFormat {
                    font_id: font.clone(),
                    color: roles.success,
                    underline: egui::Stroke::new(1.5, roles.success),
                    ..Default::default()
                }
            }
            Span::Removed(_) => {
                removed += 1;
                TextFormat {
                    font_id: font.clone(),
                    color: roles.on_surface_variant,
                    strikethrough: egui::Stroke::new(1.5, roles.warning),
                    ..Default::default()
                }
            }
        };
        let (Span::Same(t) | Span::Added(t) | Span::Removed(t)) = span;
        job.append(t, 0.0, format);
    }
    ui.add_space(6.0);
    egui::Frame::new()
        .stroke(egui::Stroke::new(1.0, roles.outline_variant))
        .corner_radius(crate::look::RADIUS.chip)
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let summary = if added + removed == 0 {
                "Diff: same as the original".to_string()
            } else {
                format!("Diff: {added} added, {removed} removed")
            };
            ui.label(
                RichText::new(summary)
                    .small()
                    .color(roles.on_surface_variant),
            );
            ui.add(egui::Label::new(job).wrap());
        });
}

/// Pattern, replacement, regex, case, scope, the count, Replace and Replace all.
fn find_bar(
    ui: &mut Ui,
    roles: &Roles,
    find: &mut crate::text::FindBar,
    count: Option<&Result<(usize, usize), String>>,
    can_undo: bool,
    replace: &mut Option<Option<bool>>,
) {
    let t = crate::look::of(ui);
    let hint = "Tags are never changed; only the text between them.";
    let frame = egui::Frame::new()
        .fill(t.roles.surface_container)
        .corner_radius(t.radius.card)
        .inner_margin(egui::Margin::same(8));
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        // dense: the bar's two rows of chips and fields leave the editor its room
        ui.spacing_mut().interact_size.y = t.size.chip;
        ui.horizontal_wrapped(|ui| {
            let focus = find.focus.take();
            // both fields, the two switches and the count on one row where they fit
            let field = ((ui.available_width() - 450.0) / 2.0).clamp(64.0, 200.0);
            let label = ui.label("Find");
            let input = ui
                .add(super::text_input(
                    egui::TextEdit::singleline(&mut find.replace.pattern)
                        .min_size(egui::vec2(0.0, t.size.chip))
                        .align(egui::Align2::LEFT_CENTER)
                        .id_salt("text-expert-find")
                        .desired_width(field),
                ))
                .labelled_by(label.id)
                .on_hover_text(hint);
            if focus == Some(false) {
                input.request_focus();
            }
            let label = ui.label("Replace with");
            let input = ui
                .add(super::text_input(
                    egui::TextEdit::singleline(&mut find.replace.with)
                        .min_size(egui::vec2(0.0, t.size.chip))
                        .align(egui::Align2::LEFT_CENTER)
                        .id_salt("text-expert-replace")
                        .desired_width(field),
                ))
                .labelled_by(label.id);
            if focus == Some(true) {
                input.request_focus();
            }
            for (on, name, hint) in [
                (&mut find.replace.regex, ".*", "Regular expression"),
                (&mut find.replace.case, "Aa", "Match case"),
            ] {
                let chip = widgets::filter_chip(&t, name, *on);
                if ui.add(chip).on_hover_text(hint).clicked() {
                    *on = !*on;
                }
            }
            match count {
                Some(Ok((n, m))) if !find.replace.pattern.is_empty() => {
                    ui.label(format!(
                        "{n} {} in {m} {}",
                        if *n == 1 { "match" } else { "matches" },
                        if *m == 1 { "message" } else { "messages" }
                    ));
                }
                Some(Err(err)) => {
                    ui.label(RichText::new(err).color(roles.warning));
                }
                _ => {}
            }
        });
        ui.horizontal_wrapped(|ui| {
            // the scopes and the actions on one row: the chosen scope shows by its container
            ui.spacing_mut().item_spacing.x = 4.0;
            let scopes = [
                (FindScope::Message, "This message"),
                (FindScope::Language, "This language"),
                (FindScope::All, "All languages"),
            ];
            for (scope, name) in scopes {
                if ui
                    .add(widgets::filter_chip(&t, name, find.scope == scope).without_check())
                    .clicked()
                {
                    find.scope = scope;
                }
            }
            let can = !find.replace.pattern.is_empty();
            if ui
                .add_enabled(can, widgets::chip(&t, "Replace"))
                .on_hover_text(format!("In this message, not saved yet. {hint}"))
                .on_disabled_hover_text(hint)
                .clicked()
            {
                *replace = Some(Some(false));
            }
            if ui
                .add_enabled(can, widgets::chip(&t, "Replace all"))
                .on_hover_text(format!("Everywhere in the scope, not saved yet. {hint}"))
                .on_disabled_hover_text(hint)
                .clicked()
            {
                *replace = Some(Some(true));
            }
            if ui
                .add_enabled(can_undo, widgets::chip(&t, "Undo replace all"))
                .on_hover_text("Put back what the last Replace all changed")
                .clicked()
            {
                *replace = Some(None);
            }
        });
    });
}

/// The text box: its size, the pages as the game shows them, and the file's size.
#[expect(
    clippy::too_many_arguments,
    reason = "the preview's inputs, read before the editor"
)]
fn preview(
    ui: &mut Ui,
    roles: &Roles,
    class: Option<&citrustool_text::profile::FileClass>,
    fit: Option<Result<citrustool_text::measure::Fit, citrustool_text::markup::MarkupError>>,
    lines: Option<u32>,
    colors: &[citrustool_text::msbp::NamedColor],
    size: Option<Result<citrustool_text::project::SaveReport, String>>,
    profile: &Profile,
) {
    ui.label(RichText::new("Text box").family(FontFamily::Name(MEDIUM.into())));
    if let Some(text_box) = class.and_then(|c| c.text_box.as_ref()) {
        let shown = text_box
            .lines
            .map_or("any number of lines".to_string(), |n| format!("{n} lines"));
        ui.label(
            RichText::new(format!(
                "Box: {shown} × {} px, font {}",
                text_box.width, text_box.font
            ))
            .color(roles.on_surface_variant),
        );
    }
    match fit {
        Some(Ok(fit)) => {
            super::text::text_box(ui, &fit, lines, colors);
            for problem in crate::text::problems(&fit) {
                ui.label(RichText::new(problem).color(roles.warning));
            }
            for note in &fit.notes {
                ui.label(RichText::new(note).small().color(roles.on_surface_variant));
            }
        }
        Some(Err(err)) => {
            ui.label(RichText::new(err.to_string()).color(roles.warning));
        }
        None if profile.is_generic() => {
            ui.add(
                egui::Label::new(
                    RichText::new(citrustool_text::profile::NO_PROFILE)
                        .color(roles.on_surface_variant),
                )
                .wrap(),
            );
        }
        None => {
            ui.label(
                RichText::new("This kind of file has no text box to check against.")
                    .color(roles.on_surface_variant),
            );
        }
    }
    ui.add_space(6.0);
    let limit = class.and_then(|c| c.heap_limit);
    match size {
        Some(Ok(report)) => {
            let now = citrustool::deliver::size_text(report.size);
            let original = citrustool::deliver::size_text(report.original_size);
            let mut line = format!("File: {now} (original {original})");
            if let Some(limit) = limit {
                line.push_str(&format!(
                    ", limit {}",
                    citrustool::deliver::size_text(limit)
                ));
            }
            ui.label(line);
            for warning in &report.warnings {
                ui.label(RichText::new(warning).color(roles.warning));
            }
        }
        Some(Err(err)) => {
            ui.label(RichText::new(format!("Size not known: {err}")).color(roles.warning));
        }
        None => {}
    }
}

/// The char ranges of the raw form's tags (`[…]`, not `[[` or `]]`).
fn raw_tags(text: &str) -> Vec<Range<usize>> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '[' if chars.get(i + 1) == Some(&'[') => i += 2,
            ']' if chars.get(i + 1) == Some(&']') => i += 2,
            '[' => match chars[i + 1..].iter().position(|&c| c == ']' || c == '\n') {
                Some(len) if chars[i + 1 + len] == ']' => {
                    out.push(i..i + len + 2);
                    i += len + 2;
                }
                _ => i += 1,
            },
            _ => i += 1,
        }
    }
    out
}

/// The tag at the caret `(from, to)` of `caret.text`: the one selected, else the one ending or
/// starting at the caret; and its token.
fn tag_at(caret: &Caret, profile: &Profile) -> Option<(String, Token)> {
    let (from, to) = caret.at?;
    let ranges = if caret.raw {
        raw_tags(&caret.text)
    } else {
        super::text_editor::tag_ranges(&caret.text)
    };
    let range = ranges
        .iter()
        .find(|r| from < to && r.start >= from && r.end <= to)
        .or_else(|| ranges.iter().find(|r| r.end == from))
        .or_else(|| ranges.iter().find(|r| r.start == from))
        .or_else(|| ranges.iter().find(|r| r.start < from && from < r.end))?;
    let tag: String = caret
        .text
        .chars()
        .skip(range.start)
        .take(range.len())
        .collect();
    let tokens = if caret.raw {
        citrustool_text::markup::parse_raw(&tag).ok()?
    } else {
        citrustool_text::markup::parse(&tag, profile).ok()?
    };
    let token = tokens.into_iter().next()?;
    Some((tag, token))
}

/// `bytes` as upper-case hex pairs.
fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The value of a parameter of `kind` at the start of `bytes`, and the bytes it took.
fn decode(kind: ParamKind, list: Option<&[String]>, bytes: &[u8]) -> Option<(String, usize)> {
    let take = |n: usize| bytes.get(..n);
    Some(match kind {
        ParamKind::U8 => (take(1)?[0].to_string(), 1),
        ParamKind::S8 => ((take(1)?[0] as i8).to_string(), 1),
        ParamKind::U16 => (u16::from_le_bytes(take(2)?.try_into().ok()?).to_string(), 2),
        ParamKind::S16 => (i16::from_le_bytes(take(2)?.try_into().ok()?).to_string(), 2),
        ParamKind::U32 => (u32::from_le_bytes(take(4)?.try_into().ok()?).to_string(), 4),
        ParamKind::S32 => (i32::from_le_bytes(take(4)?.try_into().ok()?).to_string(), 4),
        ParamKind::F32 => (f32::from_le_bytes(take(4)?.try_into().ok()?).to_string(), 4),
        ParamKind::List => {
            let at = take(1)?[0];
            let name = list
                .and_then(|l| l.get(usize::from(at)))
                .map_or(String::new(), |n| format!(", {n}"));
            (format!("{at}{name}"), 1)
        }
        ParamKind::String => {
            let len = usize::from(u16::from_le_bytes(take(2)?.try_into().ok()?));
            let units: Vec<u16> = bytes
                .get(2..2 + len)?
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect();
            (format!("“{}”", String::from_utf16_lossy(&units)), 2 + len)
        }
        ParamKind::Unknown(_) => (hex(bytes), bytes.len()),
    })
}

/// Rows of the inspector's grids: a name in the muted tone, a value.
fn rows(ui: &mut Ui, roles: &Roles, id: &str, rows: &[(String, String)]) {
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            for (key, value) in rows {
                ui.label(RichText::new(key).color(roles.on_surface_variant));
                ui.add(egui::Label::new(value).wrap());
                ui.end_row();
            }
        });
}

pub(super) fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(8.0);
    ui.label(RichText::new(text).family(FontFamily::Name(MEDIUM.into())));
}

/// The tag at the caret (given an editor's caret) with its parameters and bytes, the message's
/// attributes, its label, the original and Restore this message.
pub(super) fn inspector(ui: &mut Ui, roles: &Roles, pane: &mut TextPane, caret: Option<Caret>) {
    let text = pane.text.clone();
    let catalogue = pane.catalogue();
    let Some(open) = pane.open.as_ref().filter(|o| o.has_message()) else {
        return;
    };
    let (part, index) = (open.part, open.index);
    let msbt = &open.file.parts[part];
    // without an editor (the Messages tab) there is no caret to follow
    if caret.is_some() {
        heading(ui, "Tag at the caret");
        match caret.as_ref().and_then(|c| tag_at(c, text.profile)) {
            Some((shown, token)) => {
                let (group, kind, params, closing) = match &token {
                    Token::Tag {
                        group,
                        kind,
                        params,
                    } => (*group, *kind, params.clone(), false),
                    Token::End { group, kind } => (*group, *kind, Vec::new(), true),
                    Token::Text(_) | Token::Gf { .. } | Token::Pua(_) => return,
                };
                let info = catalogue.as_deref().and_then(|c| {
                    c.groups
                        .iter()
                        .find(|g| g.index == group)
                        .and_then(|g| g.tags.iter().find(|t| t.index == kind))
                });
                let name = info
                    .map(|t| t.name.clone())
                    .or_else(|| text.profile.tag(group, kind).map(|t| t.name.clone()))
                    .unwrap_or_else(|| "unnamed".into());
                let closes = if closing { "closes " } else { "" };
                ui.label(RichText::new(format!("{closes}{name}, {group}.{kind}")).strong());
                ui.label(
                    RichText::new(shown)
                        .monospace()
                        .small()
                        .color(roles.on_surface_variant),
                );
                if !closing {
                    let mut list = Vec::new();
                    let mut at = 0;
                    for param in info.map_or(&[][..], |t| t.params.as_slice()) {
                        let Some((value, used)) = decode(
                            param.kind,
                            param.list.as_deref(),
                            &params[at.min(params.len())..],
                        ) else {
                            break;
                        };
                        list.push((
                            String::new(),
                            format!("{} ({}): {value}", param.name, kind_name(param.kind)),
                        ));
                        at += used;
                    }
                    // without the MSBP's tables (as the games ship it) the profile says the value
                    if info.is_none() {
                        let kind = text.profile.tag(group, kind).and_then(|t| match t.value {
                            citrustool_text::profile::Value::U16 if params.len() == 2 => {
                                Some(ParamKind::U16)
                            }
                            citrustool_text::profile::Value::U32 if params.len() == 4 => {
                                Some(ParamKind::U32)
                            }
                            _ => None,
                        });
                        if let Some((kind, (value, used))) =
                            kind.and_then(|k| decode(k, None, &params).map(|d| (k, d)))
                        {
                            list.push((
                                String::new(),
                                format!("value ({}): {value}", kind_name(kind)),
                            ));
                            at = used;
                        }
                    }
                    if at < params.len() {
                        list.push((String::new(), format!("bytes: {}", hex(&params[at..]))));
                    }
                    if list.is_empty() {
                        ui.label(RichText::new("No parameters").color(roles.on_surface_variant));
                    } else {
                        ui.label(
                            RichText::new("Parameters")
                                .small()
                                .color(roles.on_surface_variant),
                        );
                        for (_, line) in list {
                            ui.label(line);
                        }
                    }
                }
                let bytes =
                    citrustool_text::lms::encode(std::slice::from_ref(&token), msbt.encoding);
                ui.label(
                    RichText::new("Bytes of the tag")
                        .small()
                        .color(roles.on_surface_variant),
                );
                ui.add(egui::Label::new(RichText::new(hex(&bytes)).monospace().small()).wrap());
            }
            None => {
                ui.label(
                    RichText::new("Put the caret next to a tag to see it here.")
                        .color(roles.on_surface_variant),
                );
            }
        }
    }
    heading(ui, "Message attributes");
    match msbt.attribute(index).filter(|a| !a.is_empty()) {
        Some(bytes) => {
            let named = catalogue
                .as_ref()
                .map(|c| c.attributes.as_slice())
                .unwrap_or_default();
            if named.is_empty() {
                rows(
                    ui,
                    roles,
                    "text-expert-attributes",
                    &[("Bytes".into(), hex(bytes))],
                );
            } else {
                let list: Vec<(String, String)> = named
                    .iter()
                    .map(|a| {
                        let value = bytes
                            .get(a.offset as usize..)
                            .and_then(|b| decode(a.kind, a.list.as_deref(), b))
                            .map_or("-".to_string(), |(v, _)| v);
                        (a.name.clone(), value)
                    })
                    .collect();
                rows(ui, roles, "text-expert-attributes", &list);
            }
        }
        None => {
            ui.label(RichText::new("None").color(roles.on_surface_variant));
        }
    }
    heading(ui, "Label");
    rows(
        ui,
        roles,
        "text-expert-label",
        &[
            (
                "Name".into(),
                msbt.labels
                    .get(index)
                    .cloned()
                    .flatten()
                    .unwrap_or_else(|| "none".into()),
            ),
            (
                "Message".into(),
                format!("{} of {}", index + 1, msbt.messages.len()),
            ),
            ("Encoding".into(), encoding_name(msbt.encoding).into()),
            (
                "Parts".into(),
                format!(
                    "{} ({})",
                    open.file.parts.len(),
                    if open.file.umsbt { "UMSBT" } else { "MSBT" }
                ),
            ),
        ],
    );
    heading(ui, "Original");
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
            ui.add(egui::Label::new(RichText::new(shown).color(roles.on_surface_variant)).wrap());
        }
        None => {
            ui.label(RichText::new("No original of this message.").color(roles.on_surface_variant));
        }
    }
    let t = crate::look::of(ui);
    let has_original = open.original.is_some();
    if ui
        .add_enabled(
            has_original,
            widgets::tonal(&t, "Restore this message").full_width(),
        )
        .on_hover_text("Put this message back as unpacked, and save")
        .clicked()
    {
        pane.restore_message();
        pane.view.raw_text = None;
    }
    ui.add_space(4.0);
    super::not_yet(ui, "Longer history: Not yet");
}

fn encoding_name(encoding: citrustool_text::lms::Encoding) -> &'static str {
    use citrustool_text::lms::Encoding;
    match encoding {
        Encoding::Utf8 => "UTF-8",
        Encoding::Utf16 => "UTF-16 LE",
        Encoding::Latin1 => "Latin-1",
    }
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
pub(super) fn explain(profile: &Profile, name: &str) -> String {
    profile.describe(name)
}

/// The tag buttons: Tag… (every tag the MSBP or the profile names), page, pause, size, colour.
fn toolbar(
    ui: &mut Ui,
    roles: &Roles,
    profile: &Profile,
    colors: &[citrustool_text::msbp::NamedColor],
    offers: &[Offer],
    raw: bool,
    insert: &mut Option<(String, Option<String>)>,
) {
    let t = crate::look::of(ui);
    ui.horizontal_wrapped(|ui| {
        super::menu_chip(ui, widgets::chip(&t, "Tag…"), |ui| {
            egui::ScrollArea::vertical()
                .max_height(320.0)
                .show(ui, |ui| {
                    for offer in offers {
                        if ui
                            .button(format!("{}  {}, {}", offer.id, offer.name, offer.params))
                            .clicked()
                        {
                            let what = if raw { &offer.raw } else { &offer.markup };
                            *insert = Some((what.clone(), None));
                            ui.close();
                        }
                    }
                });
        })
        .on_hover_text("Every tag the project's MSBP or the game profile names");
        // the raw form has no names: the named buttons go in as markup only
        if ui
            .add_enabled(!raw, widgets::chip(&t, "Page break"))
            .on_hover_text(explain(profile, "page"))
            .clicked()
        {
            *insert = Some(("{page}".into(), None));
        }
        let pause = egui::Id::unique("text-expert-pause");
        let mut frames = ui.data(|d| d.get_temp::<u32>(pause)).unwrap_or(30);
        if ui
            .add_enabled(!raw, widgets::chip(&t, "Pause"))
            .on_hover_text(explain(profile, "wait_frames"))
            .clicked()
        {
            *insert = Some((format!("{{wait_frames:{frames}}}"), None));
        }
        ui.add_enabled(
            !raw,
            super::number_input(
                egui::DragValue::new(&mut frames)
                    .range(0..=6000)
                    .suffix(" frames"),
            ),
        );
        ui.data_mut(|d| d.insert_temp(pause, frames));
        super::menu_chip(ui, widgets::chip(&t, "Size").enabled(!raw), |ui| {
            ui.label(
                RichText::new(explain(profile, "size"))
                    .small()
                    .color(roles.on_surface_variant),
            );
            for size in SIZES {
                if ui.button(format!("{size} %")).clicked() {
                    *insert = Some((format!("{{size:{size}}}"), Some("{size:100}".into())));
                    ui.close();
                }
            }
        })
        .on_hover_text(explain(profile, "size"));
        let menu = |ui: &mut Ui| colours(ui, roles, profile, colors, insert);
        super::menu_chip(ui, widgets::chip(&t, "Colour").enabled(!raw), menu)
            .on_hover_text(explain(profile, "color"));
    });
}

/// The colour menu: a swatch (or number, without an MSBP) per colour, then the default.
fn colours(
    ui: &mut Ui,
    roles: &Roles,
    profile: &Profile,
    colors: &[citrustool_text::msbp::NamedColor],
    insert: &mut Option<(String, Option<String>)>,
) {
    ui.label(
        RichText::new("A selection is wrapped in the colour.")
            .small()
            .color(roles.on_surface_variant),
    );
    let numbers: Vec<(u16, Option<String>, Option<[u8; 4]>)> = if colors.is_empty() {
        (0..7).map(|i| (i, None, None)).collect()
    } else {
        colors
            .iter()
            .map(|c| (c.index, c.name.clone(), Some(c.rgba)))
            .collect()
    };
    ui.horizontal_wrapped(|ui| {
        ui.set_max_width(260.0);
        for (index, name, rgba) in numbers {
            let label = name.clone().unwrap_or_else(|| index.to_string());
            let mut button = egui::Button::new(RichText::new(&label).small())
                .corner_radius(CornerRadius::same(crate::look::RADIUS.chip));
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
                .corner_radius(CornerRadius::same(crate::look::RADIUS.chip));
            }
            if ui
                .add(button)
                .on_hover_text(format!("Colour {index}: {}", explain(profile, "color")))
                .clicked()
            {
                *insert = Some((format!("{{color:{index}}}"), Some("{color:65535}".into())));
                ui.close();
            }
        }
    });
    let t = crate::look::of(ui);
    if ui
        .add(widgets::text(&t, "Default colour"))
        .on_hover_text(explain(profile, "color"))
        .clicked()
    {
        *insert = Some(("{color:65535}".into(), None));
        ui.close();
    }
}

/// The tags of the file and of this message, once each, under the editor: the message's in the
/// ink, the others muted; each opens its forms to insert and explains itself on hover.
fn tag_list(
    ui: &mut Ui,
    roles: &Roles,
    profile: &Profile,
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
    let t = crate::look::of(ui);
    let legend = "The tags of this file; the ones in this message carry a check";
    ui.label(
        RichText::new("Tags")
            .small()
            .color(roles.on_surface_variant),
    )
    .on_hover_text(legend);
    // a file may use dozens: three rows show, the rest scrolls
    egui::ScrollArea::vertical()
        .id_salt("text-expert-tag-list")
        .max_height(TAG_ROWS * (t.size.chip + ui.spacing().item_spacing.y))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (name, uses) in &names {
                    let chip = widgets::filter_chip(&t, name, here.contains(name));
                    super::menu_chip(ui, chip, |ui| {
                        ui.label(
                            RichText::new(explain(profile, name))
                                .small()
                                .color(roles.on_surface_variant),
                        );
                        for tag in uses {
                            if ui.button(tag).clicked() {
                                *insert = Some((tag.clone(), None));
                                ui.close();
                            }
                        }
                    })
                    .on_hover_text(explain(profile, name));
                }
            });
        });
}

#[cfg(test)]
mod tests {
    use super::insert_at;

    #[test]
    fn the_completion_popup_is_opaque() {
        for theme in [eframe::egui::Theme::Dark, eframe::egui::Theme::Light] {
            let frame =
                super::complete_frame(&crate::look::tokens(crate::look::DEFAULT_SEED, theme).roles);
            assert_eq!(frame.fill.a(), 255, "{theme:?}");
        }
    }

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

    #[test]
    fn raw_tags_skip_escaped_brackets() {
        assert_eq!(
            super::raw_tags("a[[b]] [0.3:0200]x[/0.3]"),
            vec![7..17, 18..24]
        );
    }

    /// The ACNL profile and a font where every letter is 10 px.
    fn fits_of(markup: &str) -> Vec<Option<(u32, Option<usize>)>> {
        let profile = citrustool_text::profile::Profile::for_title(Some(0x0004_0000_0019_8F00));
        let tokens = citrustool_text::markup::parse(markup, profile).unwrap();
        let mut widths = vec![(' ', 4u8)];
        widths.extend(('a'..='z').map(|c| (c, 10)));
        let font = citrustool_text::bcfnt::FontWidths::parse(
            &citrustool_text::testing::bcfnt_bytes(&widths),
        )
        .unwrap();
        let text_box = citrustool_text::profile::TextBox {
            lines: None,
            width: 320,
            font: String::new(),
            choice_width: None,
            choice_tags: Vec::new(),
        };
        let fit = citrustool_text::measure::measure(&tokens, profile, &text_box, &font);
        super::line_fits(&tokens, profile, &fit)
            .iter()
            .map(|m| m.map(|m| (m.width, m.page)))
            .collect()
    }

    #[test]
    fn a_page_break_ending_a_line_marks_the_next_line() {
        // page 2 starts with "ef", on line 3
        assert_eq!(
            fits_of("ab\ncd{page}\nef"),
            vec![Some((20, Some(1))), Some((20, None)), Some((20, Some(2)))]
        );
    }

    #[test]
    fn line_fits_follow_newlines_and_page_breaks() {
        let profile = citrustool_text::profile::Profile::for_title(Some(0x0004_0000_0019_8F00));
        let tokens = citrustool_text::markup::parse("ab\ncd{page}efg\nh", profile).unwrap();
        let mut widths = vec![(' ', 4u8)];
        widths.extend(('a'..='z').map(|c| (c, 10)));
        let font = citrustool_text::bcfnt::FontWidths::parse(
            &citrustool_text::testing::bcfnt_bytes(&widths),
        )
        .unwrap();
        let text_box = citrustool_text::profile::TextBox {
            lines: None,
            width: 320,
            font: String::new(),
            choice_width: None,
            choice_tags: Vec::new(),
        };
        let fit = citrustool_text::measure::measure(&tokens, profile, &text_box, &font);
        let marks = super::line_fits(&tokens, profile, &fit);
        let shown: Vec<_> = marks.iter().map(|m| m.map(|m| (m.width, m.page))).collect();
        // line 2 holds the page break: its widest piece, and page 2 starts in it
        assert_eq!(
            shown,
            vec![Some((20, Some(1))), Some((30, Some(2))), Some((10, None))]
        );
    }
}

/// The expert view in the GUI: the tab shell and the Editor tab (moved here from the text
/// view's tests, and the Editor tab's own).
#[cfg(test)]
mod gui_tests {
    use eframe::egui;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::super::tests::{fixture, state_at};
    use super::super::text::tests::{
        draft, editor_node, files_harness, open_talk, saved_text, type_into, with_text,
    };
    use crate::state::GuiState;
    use crate::text::ExpertTab;

    const TALK: &str = "0000/romfs/Script/Talk/NPC_Test.umsbt";
    const EXPERT_EDITOR: &str = "English, 001, markup";
    const RAW_EDITOR: &str = "English, 001, raw";

    fn open_expert(harness: &mut Harness<'static, GuiState>) {
        open_talk(harness);
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Expert")
            .click();
        harness.run();
    }

    /// The Files view at 1440 × 900, where what is under the editor is in sight.
    fn screen_harness(f: &super::super::tests::Fixture) -> Harness<'static, GuiState> {
        with_text(f);
        let mut harness = super::super::tests::harness_sized(
            state_at(f, "project/"),
            0.25,
            egui::vec2(1440.0, 900.0),
        );
        harness.get_by_label("Files (F)").click();
        harness.run();
        harness
    }

    fn tab(harness: &Harness<'static, GuiState>) -> ExpertTab {
        harness.state().texts[0].view.tab
    }

    /// Clicks the expert editor (chips or raw, by its label), so its caret is at the end.
    fn focus(harness: &mut Harness<'static, GuiState>, label: &str) {
        harness.get_by_label(label).click();
        harness.run();
    }

    fn value(harness: &Harness<'static, GuiState>, label: &str) -> String {
        harness
            .get_by_label(label)
            .accesskit_node()
            .value()
            .unwrap_or_default()
            .to_string()
    }

    #[test]
    fn double_click_opens_the_expert_view() {
        let f = fixture();
        with_text(&f);
        // short frames, so the two clicks count as a double-click
        let mut harness =
            super::super::tests::harness_stepping(state_at(&f, "project/"), 1.0 / 60.0);
        harness.get_by_label("Files (F)").click();
        harness.run();
        // half a second, so the Files click does not make the two below a triple-click
        for _ in 0..30 {
            harness.step();
        }
        harness.get_by_label("NPC_Test.umsbt").click();
        harness.get_by_label("NPC_Test.umsbt").click();
        harness.run();
        harness.get_by_label("Page break");
        harness.get_by_label(EXPERT_EDITOR);
        harness.get_by_label("Simple").click();
        harness.run();
        assert!(harness.query_by_label("Page break").is_none());
    }

    #[test]
    fn the_toolbar_inserts_tags_at_the_cursor() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        harness.get_by_label("Page break").click();
        harness.run();
        assert_eq!(draft(&harness).as_deref(), Some("Hello there{page}"));
        // the MSBP's colours by name (in the Colour menu); without a selection only the colour
        // goes in
        harness.get_by_label("Colour").click();
        harness.run();
        harness.get_by_label("Blue").click();
        harness.run();
        assert!(
            draft(&harness).unwrap().contains("{color:2}"),
            "{:?}",
            draft(&harness)
        );
        // the basic view shares the edit
        assert!(
            harness
                .query_all_by_label_contains("1 unsaved")
                .next()
                .is_some()
        );
    }

    #[test]
    fn the_tags_are_listed_once_under_the_editor() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        harness.get_by_label("Page break").click();
        harness.run();
        // one list: the file's tags and this message's, each once
        assert!(harness.query_by_label("Tags here").is_none());
        // the list's caption (the tab has that name too)
        let caption = || {
            harness
                .get_all_by_label("Tags")
                .filter(|n| n.accesskit_node().role() != egui::accesskit::Role::Tab)
                .collect::<Vec<_>>()
        };
        assert_eq!(caption().len(), 1);
        assert_eq!(harness.query_all_by_label("page").count(), 1);
        let editor = harness.get_by_label(EXPERT_EDITOR).rect();
        let list = caption()[0].rect();
        assert!(list.top() > editor.bottom(), "the list is under the editor");
    }

    #[test]
    fn the_editor_shows_languages_and_file_facts() {
        let f = fixture();
        let mut harness = files_harness(&f);
        // the fit shows in the simple view, which the expert view replaces
        open_talk(&mut harness);
        harness.get_by_label("Fits: 1 of 3 lines");
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Expert")
            .click();
        harness.run();
        // the inspector: encoding and parts
        harness.get_by_label("UTF-16 LE");
        harness.get_by_label("3 (UMSBT)");
        // the languages above the editor
        harness.get_by_label("Spanish").click();
        harness.run();
        harness.get_by_label("Spanish, 001, markup");
        // the inspector's original line
        assert!(harness.query_all_by_label("Hola").next().is_some());
    }

    #[test]
    #[cfg(unix)]
    fn a_failed_file_restore_keeps_the_edits() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        type_into(&mut harness, Some(EXPERT_EDITOR), "!");
        harness.get_all_by_label("Save").last().unwrap().click();
        harness.run();
        type_into(&mut harness, Some(EXPERT_EDITOR), "?");
        // the file's folder cannot be written: the restore fails
        let folder = f.dir.path().join("project/0000/romfs/Script/Talk");
        let mut perms = std::fs::metadata(&folder).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o555);
        std::fs::set_permissions(&folder, perms.clone()).unwrap();
        harness.get_by_label("Restore original file").click();
        harness.run();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
        std::fs::set_permissions(&folder, perms).unwrap();
        assert_eq!(draft(&harness).as_deref(), Some("Hello there!?"));
    }

    #[test]
    fn caches_follow_a_save() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        assert!(
            !harness.state_mut().texts[0]
                .file_tags()
                .iter()
                .any(|(n, _)| n == "page")
        );
        let before = harness.state_mut().texts[0]
            .size_report()
            .unwrap()
            .unwrap()
            .size;
        harness.get_by_label("Page break").click();
        harness.run();
        harness.get_all_by_label("Save").last().unwrap().click();
        harness.run();
        let pane = &mut harness.state_mut().texts[0];
        assert!(pane.file_tags().iter().any(|(n, _)| n == "page"));
        assert!(pane.size_report().unwrap().unwrap().size > before);
    }

    #[test]
    fn the_expert_view_closes_without_an_open_file() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        // the Files view moves to a plain file and the text file closes (as a load error does)
        let state = harness.state_mut();
        state.files.as_mut().unwrap().selected = Some("0000/romfs/a.txt".into());
        state.texts[0].open = None;
        harness.run();
        assert!(!harness.state().texts[0].expert);
    }

    #[test]
    fn a_double_click_waiting_on_the_leave_question_opens_no_expert() {
        let f = fixture();
        with_text(&f);
        let mut harness =
            super::super::tests::harness_stepping(state_at(&f, "project/"), 1.0 / 60.0);
        harness.get_by_label("Files (F)").click();
        harness.run();
        open_talk(&mut harness);
        type_into(&mut harness, None, "!");
        for _ in 0..30 {
            harness.step();
        }
        harness.get_by_label("NPC_Other.umsbt").click();
        harness.get_by_label("NPC_Other.umsbt").click();
        harness.run();
        harness.get_by_label("NPC_Test.umsbt has unsaved edits");
        assert!(!harness.state().texts[0].expert);
    }

    #[test]
    fn bad_markup_blocks_saving() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        // the chip editor's gate keeps the markup valid: a broken tag is not taken
        type_into(&mut harness, Some(EXPERT_EDITOR), "{page");
        assert_eq!(draft(&harness), None);
        harness.get_by_label_contains("would break the markup");
        // a draft that does not parse (from before the gate) still blocks saving
        let open = harness.state_mut().texts[0].open.as_mut().unwrap();
        open.set_draft((0, 0), "Hello there{page".into());
        harness.run();
        assert!(
            harness
                .query_all_by_label_contains("is not closed")
                .next()
                .is_some()
        );
        harness.get_all_by_label("Save").last().unwrap().click();
        harness.run();
        assert!(
            harness
                .query_all_by_label_contains("Nothing was saved")
                .next()
                .is_some()
        );
        assert_eq!(saved_text(&f, TALK, 0, 0), "Hello there");
    }

    #[test]
    fn tabs_cycle_with_ctrl_tab() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        for name in [
            "Editor",
            "Messages",
            "Source",
            "Languages",
            "Tags",
            "Limits",
            "Format",
        ] {
            harness.get_by_role_and_label(egui::accesskit::Role::Tab, name);
        }
        assert_eq!(tab(&harness), ExpertTab::Editor);
        // from the editor too: the key changes the tab and types no tab character
        focus(&mut harness, EXPERT_EDITOR);
        harness.key_press_modifiers(crate::keys::ALWAYS_CTRL, egui::Key::Tab);
        harness.run();
        assert_eq!(tab(&harness), ExpertTab::Messages);
        assert_eq!(draft(&harness), None);
        // the Messages table, with its order by column
        harness.get_by_role_and_label(egui::accesskit::Role::Button, "Size");
        assert!(harness.query_by_label(EXPERT_EDITOR).is_none());
        // backwards, round past the first
        for _ in 0..2 {
            harness.key_press_modifiers(
                crate::keys::ALWAYS_CTRL | egui::Modifiers::SHIFT,
                egui::Key::Tab,
            );
            harness.run();
        }
        assert_eq!(tab(&harness), ExpertTab::Format);
        harness.get_by_label("Writing back");
        // a click goes back
        harness
            .get_by_role_and_label(egui::accesskit::Role::Tab, "Editor")
            .click();
        harness.run();
        harness.get_by_label(EXPERT_EDITOR);
    }

    #[test]
    fn raw_switch_round_trips() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        harness.get_by_label("Page break").click();
        harness.run();
        harness.get_by_label("Raw").click();
        harness.run();
        assert_eq!(value(&harness, RAW_EDITOR), "Hello there[0.4]");
        type_into(&mut harness, Some(RAW_EDITOR), "!");
        assert_eq!(draft(&harness).as_deref(), Some("Hello there{page}!"));
        harness.get_by_label("Chips").click();
        harness.run();
        assert_eq!(value(&harness, EXPERT_EDITOR), "Hello there{page}!");
        assert_eq!(draft(&harness).as_deref(), Some("Hello there{page}!"));
    }

    #[test]
    fn raw_parse_error_keeps_draft() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        harness.get_by_label("Page break").click();
        harness.run();
        harness.get_by_label("Raw").click();
        harness.run();
        type_into(&mut harness, Some(RAW_EDITOR), "[0.3");
        // the raw text keeps what was typed, the draft stays as it was, the error shows
        assert_eq!(value(&harness, RAW_EDITOR), "Hello there[0.4][0.3");
        assert_eq!(draft(&harness).as_deref(), Some("Hello there{page}"));
        harness.get_by_label_contains("Save waits");
        harness.get_by_label_contains("not closed with ]");
        // fixing it takes it
        type_into(&mut harness, Some(RAW_EDITOR), ":0200]");
        assert_eq!(
            draft(&harness).as_deref(),
            Some("Hello there{page}{color:2}")
        );
        assert!(harness.query_by_label_contains("Save waits").is_none());
    }

    #[test]
    fn autocomplete_inserts_a_tag() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        focus(&mut harness, EXPERT_EDITOR);
        harness.event(egui::Event::Text("{".into()));
        harness.run();
        // the shipped MSBPs name no tags: the profile's are offered
        harness.get_by_label("Tags from the game profile, type to filter");
        assert_eq!(draft(&harness), None, "the brace alone goes in nowhere");
        harness.event(egui::Event::Text("player_n".into()));
        harness.run();
        harness.get_by_label("{player_n");
        // the second match, taken with Enter
        harness.key_press(egui::Key::ArrowDown);
        harness.run();
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert_eq!(
            draft(&harness).as_deref(),
            Some("Hello there{player_nickname}")
        );
        assert!(
            harness
                .query_by_label("Tags from the game profile, type to filter")
                .is_none()
        );
        // Esc closes the list and stays in the expert view
        harness.event(egui::Event::Text("{".into()));
        harness.run();
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert!(harness.state().texts[0].view.complete.is_none());
        assert!(harness.state().texts[0].expert);
    }

    #[test]
    fn find_and_replace_across_languages() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::F);
        harness.run();
        type_into(&mut harness, Some("Find"), "o");
        type_into(&mut harness, Some("Replace with"), "0");
        // this language: "Hello there" and "Bye"
        harness.get_by_label("1 match in 1 message");
        harness.get_by_label("All languages").click();
        harness.run();
        harness.get_by_label("3 matches in 3 messages");
        harness.get_by_label("Replace all").click();
        harness.run();
        let open = harness.state().texts[0].open.as_ref().unwrap();
        assert_eq!(
            open.drafts().values().cloned().collect::<Vec<_>>(),
            vec!["Hell0 there", "H0la", "Adi0s"]
        );
        // drafts only: nothing is written before Save
        assert_eq!(saved_text(&f, TALK, 1, 0), "Hola");
        harness.get_by_label_contains("Replaced 3 matches in 3 messages, not saved yet");
        // Esc closes the bar first, then leaves the view
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert!(harness.state().texts[0].view.find.is_none());
        assert!(harness.state().texts[0].expert);
    }

    #[test]
    fn replace_never_touches_tags() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        harness.get_by_label("Page break").click();
        harness.run();
        harness.key_press_modifiers(crate::keys::ALWAYS_CTRL, egui::Key::H);
        harness.run();
        type_into(&mut harness, Some("Find"), "page");
        type_into(&mut harness, Some("Replace with"), "x");
        harness.get_by_label("This message").click();
        harness.run();
        harness.get_by_label("0 matches in 0 messages");
        harness.get_by_label("Replace").click();
        harness.run();
        assert_eq!(draft(&harness).as_deref(), Some("Hello there{page}"));
        harness.get_by_label("Nothing to replace");
        // text around the tag is replaced, the tag stays
        let find = harness.state_mut().texts[0].view.find.as_mut().unwrap();
        find.replace.pattern = "e".into();
        harness.run();
        harness.get_by_label("Replace").click();
        harness.run();
        assert_eq!(draft(&harness).as_deref(), Some("Hxllo thxrx{page}"));
    }

    #[test]
    fn width_bars_only_with_profile() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        // "Hello there": H 12, the other letters 10, the space 4
        harness.get_by_label("106 / 320 px");
        // without a profile: no box, no widths
        let f = fixture();
        with_text(&f);
        std::fs::remove_file(
            f.dir
                .path()
                .join("project/0000/romfs/Script/CTR_GardenPlus.msbp"),
        )
        .unwrap();
        let mut harness = super::super::tests::harness(state_at(&f, "project/"));
        harness.get_by_label("Files (F)").click();
        harness.run();
        open_expert(&mut harness);
        harness.get_by_label_contains(", 001, markup");
        assert!(harness.query_by_label_contains(" px").is_none());
        harness.get_by_label(citrustool_text::profile::NO_PROFILE);
    }

    #[test]
    fn diff_toggle_shows_changes() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        harness.get_by_label("Diff").click();
        harness.run();
        harness.get_by_label("Diff: same as the original");
        type_into(&mut harness, Some(EXPERT_EDITOR), " friend");
        harness.get_by_label("Diff: 1 added, 0 removed");
        harness.get_by_label("Diff").click();
        harness.run();
        assert!(harness.query_by_label_contains("Diff: ").is_none());
    }

    /// A message with `{color:2}` at the caret's end, the editor focused.
    fn colour_at_the_caret(harness: &mut Harness<'static, GuiState>) {
        open_expert(harness);
        type_into(harness, Some(EXPERT_EDITOR), "{color:2}");
        assert_eq!(draft(harness).as_deref(), Some("Hello there{color:2}"));
    }

    #[test]
    fn inspector_names_tag_params() {
        // an MSBP with the tag tables (the shipped ones have none)
        let f = fixture();
        with_text(&f);
        let system: &[citrustool_text::testing::TestTag] = &[
            ("Ruby", &[]),
            ("Font", &[]),
            ("Size", &[("percent", 1, None)]),
            ("Colour", &[("index", 1, None)]),
            ("Page break", &[]),
        ];
        std::fs::write(
            f.dir
                .path()
                .join("project/0000/romfs/Script/CTR_GardenPlus.msbp"),
            citrustool_text::testing::msbp_catalogue_bytes(&citrustool_text::testing::MsbpSpec {
                groups: &[("System", system)],
                ..Default::default()
            }),
        )
        .unwrap();
        let mut harness = super::super::tests::harness(state_at(&f, "project/"));
        harness.get_by_label("Files (F)").click();
        harness.run();
        colour_at_the_caret(&mut harness);
        harness.get_by_label("Colour, 0.3");
        harness.get_by_label("index (u16): 2");
        harness.get_by_label_contains("0E 00 00 00 03 00 02 00 02 00");
        // the list after `{` names the MSBP's tags
        harness.event(egui::Event::Text("{".into()));
        harness.run();
        harness.get_by_label("Tags from the MSBP, type to filter");
    }

    #[test]
    fn inspector_falls_back_to_the_profile() {
        let f = fixture();
        let mut harness = files_harness(&f);
        colour_at_the_caret(&mut harness);
        harness.get_by_label("color, 0.3");
        harness.get_by_label("value (u16): 2");
        harness.get_by_label_contains("0E 00 00 00 03 00 02 00 02 00");
        // the attributes as bytes: no ATI2 names them (the normal case)
        harness.get_by_label("Bytes");
        harness.get_by_label("00 00 00 00");
        harness.get_by_label("Longer history: Not yet");
    }

    #[test]
    fn restore_this_message() {
        let f = fixture();
        // the inspector's foot needs the room of a real screen
        let mut harness = screen_harness(&f);
        open_expert(&mut harness);
        type_into(&mut harness, Some(EXPERT_EDITOR), "!");
        harness.get_all_by_label("Save").last().unwrap().click();
        harness.run();
        assert_eq!(saved_text(&f, TALK, 0, 0), "Hello there!");
        harness.get_by_label("Restore this message").click();
        harness.run();
        assert_eq!(saved_text(&f, TALK, 0, 0), "Hello there");
        harness.get_by_label_contains("Restored: ");
    }

    #[test]
    fn the_by_tag_filter_is_found_once_per_edit() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        harness.get_by_label("Page break").click();
        harness.run();
        harness.state_mut().texts[0].view.list = crate::text::ListFilter::Tag("page".into());
        harness.run();
        let scans = harness.state().texts[0].tag_scans;
        assert!(scans > 0, "the list asks the pane");
        for _ in 0..3 {
            harness.run();
        }
        assert_eq!(
            harness.state().texts[0].tag_scans,
            scans,
            "no scan per frame"
        );
        assert_eq!(harness.state_mut().texts[0].tag_messages("page"), &[0]);
        // an edit is a new scan
        harness.state_mut().texts[0]
            .open
            .as_mut()
            .unwrap()
            .set_draft((0, 1), "Bye{page}".into());
        assert_eq!(harness.state_mut().texts[0].tag_messages("page"), &[0, 1]);
        assert!(harness.state().texts[0].tag_scans > scans);
    }

    fn index(harness: &Harness<'static, GuiState>) -> usize {
        harness.state().texts[0].open.as_ref().unwrap().index
    }

    #[test]
    fn arrows_move_through_the_message_list() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        type_into(&mut harness, Some(EXPERT_EDITOR), "!");
        // out of the field (Esc leaves the field, not the view)
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert!(harness.state().texts[0].expert);
        harness.key_press(egui::Key::ArrowDown);
        harness.run();
        assert_eq!(index(&harness), 1);
        // the edit stays, nothing is asked
        assert_eq!(harness.state().texts[0].unsaved(), 1);
        assert!(harness.query_by_label_contains("unsaved edits").is_none());
        harness.key_press(egui::Key::ArrowDown);
        harness.run();
        assert_eq!(index(&harness), 1, "the last stays the last");
        harness.key_press(egui::Key::Home);
        harness.run();
        assert_eq!(index(&harness), 0);
        harness.key_press(egui::Key::End);
        harness.run();
        assert_eq!(index(&harness), 1);
        harness.key_press(egui::Key::ArrowUp);
        harness.run();
        assert_eq!(index(&harness), 0);
        // in a text field the arrows move the caret, not the list
        focus(&mut harness, EXPERT_EDITOR);
        harness.key_press(egui::Key::ArrowDown);
        harness.run();
        assert_eq!(index(&harness), 0);
    }

    #[test]
    fn row_marks_come_before_the_text() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        type_into(
            &mut harness,
            Some(EXPERT_EDITOR),
            " and a long line of text to cut short",
        );
        harness.get_by_label_contains("Changed, too wide: 001  Hello there and");
    }

    #[test]
    fn the_toolbar_stays_while_the_editor_scrolls() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        harness.get_by_label("Diff").click();
        harness.run();
        let toolbar = harness.get_by_label("Page break").rect();
        let editor = harness.get_by_label(EXPERT_EDITOR).rect();
        harness.event(egui::Event::PointerMoved(editor.center()));
        harness.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -200.0),
            modifiers: egui::Modifiers::NONE,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
        });
        harness.run();
        assert_eq!(harness.get_by_label("Page break").rect(), toolbar);
        assert!(harness.get_by_label(EXPERT_EDITOR).rect().top() < editor.top());
    }

    #[test]
    fn the_find_count_ignores_the_selection_outside_this_message() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        let pane = &mut harness.state_mut().texts[0];
        pane.view.find = Some(crate::text::FindBar {
            replace: citrustool_text::search::Replace {
                pattern: "o".into(),
                ..Default::default()
            },
            scope: crate::text::FindScope::All,
            ..Default::default()
        });
        assert_eq!(pane.find_count(), Some(Ok((3, 3))));
        let counted = pane.counted_messages;
        pane.open.as_mut().unwrap().index = 1;
        assert_eq!(pane.find_count(), Some(Ok((3, 3))));
        assert_eq!(pane.counted_messages, counted, "counted once");
        // this message's scope follows the selection
        pane.view.find.as_mut().unwrap().scope = crate::text::FindScope::Message;
        assert_eq!(pane.find_count(), Some(Ok((0, 0))));
    }

    #[test]
    fn two_braces_type_a_brace() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        focus(&mut harness, EXPERT_EDITOR);
        harness.event(egui::Event::Text("{".into()));
        harness.run();
        harness.event(egui::Event::Text("{".into()));
        harness.run();
        assert_eq!(draft(&harness).as_deref(), Some("Hello there{{"));
        assert!(harness.state().texts[0].view.complete.is_none());
    }

    #[test]
    fn the_tag_list_takes_only_what_it_shows() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        let profile = harness.state().texts[0].text.profile;
        let (_, offers) = super::offers(profile, None);
        assert!(offers.len() > super::SHOWN, "more tags than the list shows");
        focus(&mut harness, EXPERT_EDITOR);
        harness.event(egui::Event::Text("{".into()));
        harness.run();
        for _ in 0..super::SHOWN + 10 {
            harness.key_press(egui::Key::ArrowDown);
        }
        harness.run();
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert_eq!(
            draft(&harness),
            Some(format!("Hello there{}", offers[super::SHOWN - 1].markup))
        );
    }

    #[test]
    fn the_tags_list_inserts_the_raw_form_in_raw() {
        let f = fixture();
        let mut harness = screen_harness(&f);
        open_expert(&mut harness);
        harness.get_by_label("Page break").click();
        harness.run();
        harness.get_by_label("Raw").click();
        harness.run();
        focus(&mut harness, RAW_EDITOR);
        harness.get_by_label("page").click();
        harness.run();
        harness.get_by_label("{page}").click();
        harness.run();
        assert_eq!(value(&harness, RAW_EDITOR), "Hello there[0.4][0.4]");
        assert_eq!(draft(&harness).as_deref(), Some("Hello there{page}{page}"));
    }

    #[test]
    fn a_raw_edit_and_a_replace_keep_the_rest_byte_for_byte() {
        let f = fixture();
        let mut harness = files_harness(&f);
        let project = f.dir.path().join("project");
        let before = citrustool::front::text::open(&project)
            .unwrap()
            .load(TALK)
            .unwrap();
        open_expert(&mut harness);
        harness.get_by_label("Raw").click();
        harness.run();
        type_into(&mut harness, Some(RAW_EDITOR), "[0.4]");
        // the Spanish second message only
        let pane = &mut harness.state_mut().texts[0];
        pane.view.find = Some(crate::text::FindBar {
            replace: citrustool_text::search::Replace {
                pattern: "Adios".into(),
                with: "Hasta luego".into(),
                ..Default::default()
            },
            scope: crate::text::FindScope::All,
            ..Default::default()
        });
        assert_eq!(pane.replace(true), Ok((1, 1)));
        harness.run();
        harness.get_all_by_label("Save").last().unwrap().click();
        harness.run();
        let after = citrustool::front::text::open(&project)
            .unwrap()
            .load(TALK)
            .unwrap();
        for (n, (old, new)) in before.parts.iter().zip(&after.parts).enumerate() {
            assert_eq!(old.labels, new.labels);
            for (i, (a, b)) in old.messages.iter().zip(&new.messages).enumerate() {
                assert_eq!(old.attribute(i), new.attribute(i));
                if (n, i) == (0, 0) || (n, i) == (1, 1) {
                    continue;
                }
                let bytes = |m: &citrustool_text::lms::Message| {
                    citrustool_text::lms::encode(m.tokens(), old.encoding)
                };
                assert_eq!(bytes(a), bytes(b), "part {n}, message {i}");
            }
        }
        // the third part has no messages: its bytes are the same
        assert_eq!(before.parts[2].to_bytes(), after.parts[2].to_bytes());
        assert_eq!(saved_text(&f, TALK, 1, 1), "Hasta luego");
    }

    #[test]
    fn undo_takes_back_a_toolbar_insert() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        type_into(&mut harness, Some(EXPERT_EDITOR), "!");
        harness.get_by_label("Page break").click();
        harness.run();
        assert_eq!(draft(&harness).as_deref(), Some("Hello there!{page}"));
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        harness.run();
        assert_eq!(draft(&harness).as_deref(), Some("Hello there!"));
    }

    /// Letters for `n`, so the synthetic text has no character the test font lacks.
    fn letters(mut n: usize) -> String {
        let mut out = String::new();
        loop {
            out.push(char::from(b'a' + (n % 26) as u8));
            n /= 26;
            if n == 0 {
                return out;
            }
        }
    }

    /// The talk file replaced by `count` messages in each of three languages, open in expert.
    fn large_file(count: usize) -> (super::super::tests::Fixture, Harness<'static, GuiState>) {
        let f = fixture();
        let mut harness = files_harness(&f);
        let labels: Vec<String> = (0..count).map(|i| format!("m{}", letters(i))).collect();
        let parts: Vec<Vec<u8>> = ["first", "second", "third"]
            .iter()
            .map(|lang| {
                let texts: Vec<String> = (0..count)
                    .map(|i| format!("Sample {lang} text {}", letters(i)))
                    .collect();
                let messages: Vec<(&str, &str)> = labels
                    .iter()
                    .zip(&texts)
                    .map(|(l, t)| (l.as_str(), t.as_str()))
                    .collect();
                citrustool_text::testing::msbt_bytes(&messages)
            })
            .collect();
        std::fs::write(
            f.dir.path().join("project").join(TALK),
            citrustool_text::testing::umsbt_bytes(&parts),
        )
        .unwrap();
        open_expert(&mut harness);
        (f, harness)
    }

    #[test]
    fn a_keystroke_in_a_large_file_checks_only_the_edited_message() {
        let (_f, mut harness) = large_file(3000);
        let pane = &mut harness.state_mut().texts[0];
        assert_eq!(pane.open.as_ref().unwrap().file.parts.len(), 3);
        pane.violations();
        let before = pane.checked_messages;
        assert!(before >= 9000, "the saved file is checked once: {before}");
        // typing as a user does: the file size waits for a pause
        pane.idle = std::time::Duration::from_secs(3600);
        let text = pane.text.clone();
        pane.open
            .as_mut()
            .unwrap()
            .edit(&text, "Sample first text aa!".into());
        pane.violations();
        assert_eq!(pane.checked_messages, before + 1, "only the edited message");
        // the next keystroke's frame stays quick
        let node = editor_node(&harness);
        node.click();
        harness.run();
        let start = std::time::Instant::now();
        editor_node(&harness).type_text("x");
        harness.step();
        let took = start.elapsed();
        assert!(
            took < std::time::Duration::from_millis(250),
            "a keystroke took {took:?}"
        );
        let pane = &mut harness.state_mut().texts[0];
        assert!(pane.checked_messages <= before + 3);
    }

    #[test]
    fn incremental_checks_agree_with_the_whole_file_check() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        let pane = &mut harness.state_mut().texts[0];
        pane.violations();
        let text = pane.text.clone();
        let open = pane.open.as_mut().unwrap();
        // a glyph the font lacks, a line too wide, then one back as saved
        open.edit_at(&text, 0, 0, "Hello \u{e9}".into());
        open.edit_at(&text, 1, 1, "w".repeat(60));
        open.edit_at(&text, 1, 0, "Hola".into());
        let incremental = pane.violations().to_vec();
        let open = pane.open.as_ref().unwrap();
        let mut file = open.file.clone();
        for (&(part, i), draft) in open.drafts() {
            file.parts[part].messages[i]
                .set_tokens(citrustool_text::markup::parse(draft, text.profile).unwrap());
        }
        let font = pane.font();
        let catalogue = pane.catalogue();
        let open = pane.open.as_ref().unwrap();
        let whole = citrustool_text::checks::check(
            &file,
            &open.path,
            text.profile,
            font.as_deref(),
            catalogue.as_deref(),
            open.class.and_then(|c| c.heap_limit),
        );
        assert!(!whole.is_empty());
        assert_eq!(incremental, whole);
    }

    #[test]
    fn the_file_size_waits_until_the_edits_rest() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        let pane = &mut harness.state_mut().texts[0];
        let before = pane.size_report().unwrap().unwrap().size;
        pane.idle = std::time::Duration::from_secs(3600);
        let text = pane.text.clone();
        pane.open
            .as_mut()
            .unwrap()
            .edit(&text, "Hello there, a longer line".into());
        assert_eq!(pane.size_report().unwrap().unwrap().size, before, "lags");
        assert!(pane.settling());
        pane.idle = std::time::Duration::ZERO;
        assert!(pane.size_report().unwrap().unwrap().size > before);
        pane.violations();
        assert!(!pane.settling());
    }

    #[test]
    fn the_find_count_counts_only_changed_messages_again() {
        let (_f, mut harness) = large_file(3000);
        let pane = &mut harness.state_mut().texts[0];
        pane.view.find = Some(crate::text::FindBar {
            replace: citrustool_text::search::Replace {
                pattern: "sample".into(),
                ..Default::default()
            },
            scope: crate::text::FindScope::All,
            ..Default::default()
        });
        assert_eq!(pane.find_count(), Some(Ok((9000, 9000))));
        let counted = pane.counted_messages;
        assert_eq!(counted, 9000);
        let text = pane.text.clone();
        pane.open.as_mut().unwrap().edit(&text, "No match".into());
        assert_eq!(pane.find_count(), Some(Ok((8999, 8999))));
        assert_eq!(
            pane.counted_messages,
            counted + 1,
            "only the edited message"
        );
        // a new pattern counts everything again, once
        pane.view.find.as_mut().unwrap().replace.pattern = "text".into();
        assert_eq!(pane.find_count(), Some(Ok((8999, 8999))));
        assert_eq!(pane.find_count(), Some(Ok((8999, 8999))));
        assert_eq!(pane.counted_messages, counted + 1 + 9000);
        // a pattern that is no regex says why
        let find = pane.view.find.as_mut().unwrap();
        find.replace.regex = true;
        find.replace.pattern = "(".into();
        assert!(matches!(pane.find_count(), Some(Err(_))));
    }

    #[test]
    fn revert_all_asks_then_drops_every_edit() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        let pane = &mut harness.state_mut().texts[0];
        let text = pane.text.clone();
        let open = pane.open.as_mut().unwrap();
        open.edit_at(&text, 0, 0, "One".into());
        open.edit_at(&text, 1, 1, "Two".into());
        harness.run();
        harness.get_by_label("Revert all").click();
        harness.run();
        // nothing goes before the answer
        assert_eq!(harness.state().texts[0].unsaved(), 2);
        harness.get_by_label("Drop all 2 unsaved edits of this file?");
        harness.get_by_label("Keep them").click();
        harness.run();
        assert_eq!(harness.state().texts[0].unsaved(), 2);
        assert!(
            harness
                .query_by_label("Drop all 2 unsaved edits of this file?")
                .is_none()
        );
        harness.get_by_label("Revert all").click();
        harness.run();
        harness.get_by_label("Drop all edits").click();
        harness.run();
        assert_eq!(harness.state().texts[0].unsaved(), 0);
        assert_eq!(saved_text(&f, TALK, 0, 0), "Hello there");
    }

    #[test]
    fn undo_replace_all_takes_back_one_step_and_keeps_later_edits() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        let pane = &mut harness.state_mut().texts[0];
        pane.view.find = Some(crate::text::FindBar {
            replace: citrustool_text::search::Replace {
                pattern: "o".into(),
                with: "0".into(),
                ..Default::default()
            },
            scope: crate::text::FindScope::All,
            ..Default::default()
        });
        assert!(!pane.can_undo_replace());
        assert_eq!(pane.replace(true), Ok((3, 3)));
        assert!(pane.can_undo_replace());
        // an edit after the replace stays
        let text = pane.text.clone();
        pane.open
            .as_mut()
            .unwrap()
            .edit_at(&text, 1, 0, "Mine".into());
        harness.run();
        harness.get_by_label("Undo replace all").click();
        harness.run();
        let pane = &harness.state().texts[0];
        assert_eq!(
            pane.open
                .as_ref()
                .unwrap()
                .drafts()
                .values()
                .collect::<Vec<_>>(),
            vec!["Mine"]
        );
        assert!(!pane.can_undo_replace());
        harness.get_by_label_contains("Took the replace back in 2 messages");
    }

    #[test]
    fn broken_raw_text_stays_a_draft_and_blocks_save() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        harness.get_by_label("Raw").click();
        harness.run();
        type_into(&mut harness, Some(RAW_EDITOR), "[0.3");
        harness.get_by_label_contains("Save waits");
        assert_eq!(harness.state().texts[0].unsaved(), 1, "an unsaved edit");
        // another message and back: the broken text is still there
        harness.state_mut().texts[0].open.as_mut().unwrap().index = 1;
        harness.run();
        harness.state_mut().texts[0].open.as_mut().unwrap().index = 0;
        harness.run();
        assert_eq!(value(&harness, RAW_EDITOR), "Hello there[0.3");
        // Save is refused, nothing is written
        assert!(!harness.state_mut().texts[0].save());
        assert_eq!(saved_text(&f, TALK, 0, 0), "Hello there");
        harness.run();
        harness.get_by_label_contains("the raw text does not parse");
        // leaving asks
        assert!(!harness.state_mut().may_leave(crate::state::Exit::Path));
    }

    #[test]
    fn limits_say_how_many_messages_do_not_parse() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        harness.state_mut().texts[0]
            .open
            .as_mut()
            .unwrap()
            .set_draft((0, 1), "Bye{page".into());
        harness.state_mut().texts[0].view.tab = ExpertTab::Limits;
        harness.run();
        harness.get_by_label("1 message does not parse, so the checks skip it.");
        assert!(harness.query_by_label("No rule is broken.").is_none());
    }

    #[test]
    fn show_in_editor_opens_a_language_that_uses_the_tag() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        let pane = &mut harness.state_mut().texts[0];
        let text = pane.text.clone();
        pane.open
            .as_mut()
            .unwrap()
            .edit_at(&text, 1, 1, "Adios{page}".into());
        pane.show_tag("page");
        let open = pane.open.as_ref().unwrap();
        assert_eq!((open.part, open.index), (1, 1));
        assert_eq!(pane.view.tab, ExpertTab::Editor);
        harness.run();
        assert!(harness.query_by_label("No message matches.").is_none());
    }

    #[test]
    fn esc_leaves_a_find_bar_alone_on_another_tab() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::F);
        harness.run();
        harness.key_press_modifiers(crate::keys::ALWAYS_CTRL, egui::Key::Tab);
        harness.run();
        assert_eq!(harness.state().texts[0].view.tab, ExpertTab::Messages);
        harness.key_press(egui::Key::Escape);
        harness.run();
        // the Esc left the expert view instead of closing a bar not on screen
        assert!(!harness.state().texts[0].expert);
    }

    #[test]
    fn a_mode_switch_starts_the_undo_history_again() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        // an edit in expert, then simple, an edit there, back to expert
        type_into(&mut harness, None, "!");
        assert_eq!(draft(&harness).as_deref(), Some("Hello there!"));
        harness.key_press(egui::Key::Escape);
        harness.run();
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert!(!harness.state().texts[0].expert);
        type_into(&mut harness, None, "?");
        assert_eq!(draft(&harness).as_deref(), Some("Hello there!?"));
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Expert")
            .click();
        harness.run();
        editor_node(&harness).click();
        harness.run();
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        harness.run();
        // Undo in expert does not jump back over the simple edit
        assert_eq!(draft(&harness).as_deref(), Some("Hello there!?"));
    }

    #[test]
    fn a_pending_size_check_draws_again_on_the_limits_tab() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        let pane = &mut harness.state_mut().texts[0];
        pane.view.tab = ExpertTab::Limits;
        harness.run();
        let pane = &mut harness.state_mut().texts[0];
        pane.idle = std::time::Duration::from_secs(3600);
        let text = pane.text.clone();
        pane.open
            .as_mut()
            .unwrap()
            .edit(&text, "Hello again".into());
        harness.step();
        assert!(harness.state().texts[0].settling());
        assert!(
            harness.ctx.has_requested_repaint(),
            "the pending size check draws again without new input"
        );
    }

    #[test]
    fn opening_a_file_drops_the_revert_all_question() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_expert(&mut harness);
        let pane = &mut harness.state_mut().texts[0];
        pane.view.revert_all = true;
        pane.load(TALK);
        assert!(!pane.view.revert_all);
    }
}
