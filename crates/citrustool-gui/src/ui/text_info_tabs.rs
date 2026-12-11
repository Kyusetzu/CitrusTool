//! The text expert's Tags, Limits and Format tabs: every tag of the MSBP (or, without a tag
//! list, of the game profile) with its uses and the colour table; the rules the file breaks,
//! by rule and message, beside the limits the profile states; the file's header, sections,
//! attributes, styles, label table and the MSBP's sections. Everything comes from the pane's
//! caches, built again only when the edits change.

use std::sync::Arc;

use eframe::egui::{self, Align, Color32, Layout, RichText, Ui};

use super::text_editor_tab::{heading, kind_name};
use super::text_tabs::{Cell, table_row};
use crate::scheme::Roles;
use crate::text::{
    ExpertTab, FormatInfo, ListFilter, TagFilter, TagKnown, TagRow, TagSource, TagTable, TextPane,
};
use citrustool::front::text::count;
use citrustool_text::checks::Rule;
use citrustool_text::msbp::{Catalogue, ParamInfo, ParamKind};

/// Two panes `height` high: `left` on a card `share` of the width, `right` on one over the rest; each
/// scrolls on its own (the Tags tab's list scrolls its rows itself).
fn split(
    ui: &mut Ui,
    height: f32,
    share: f32,
    id: &str,
    pane: &mut TextPane,
    left: impl FnOnce(&mut Ui, &mut TextPane),
    right: impl FnOnce(&mut Ui, &mut TextPane),
) {
    let r = crate::look::of(ui).roles;
    let width = ui.available_width();
    let cards = [
        (r.surface_container_low, width * share),
        (r.surface_container, 0.0),
    ];
    let (mut left, mut right) = (Some(left), Some(right));
    super::columns(ui, height, cards, |ui, column| {
        if column > 0 {
            egui::ScrollArea::vertical()
                .id_salt((id, "right"))
                .auto_shrink([false, false])
                .show(ui, |ui| right.take().map(|right| right(ui, pane)));
        } else if id == "text-expert-tags" {
            // the tag list scrolls its rows itself (a profile names hundreds)
            if let Some(left) = left.take() {
                left(ui, pane);
            }
        } else {
            egui::ScrollArea::vertical()
                .id_salt((id, "left"))
                .auto_shrink([false, false])
                .show(ui, |ui| left.take().map(|left| left(ui, pane)));
        }
    });
}

fn muted(ui: &mut Ui, roles: &Roles, text: impl Into<String>) {
    ui.add(egui::Label::new(RichText::new(text.into()).color(roles.on_surface_variant)).wrap());
}

/// A parameter as the table shows it: name and kind, a list with its items.
fn param_text(param: &ParamInfo) -> String {
    match (&param.list, param.kind) {
        (Some(items), ParamKind::List) => format!("{} (list: {})", param.name, items.join(", ")),
        _ => format!("{} ({})", param.name, kind_name(param.kind)),
    }
}

/// The cells of a Tags row: id, name, group, parameters, uses; unknown tags in the warning
/// tone, with the words saying so.
fn tag_cells(row: &TagRow) -> [Cell; 5] {
    let id = format!("{}.{}", row.group, row.kind);
    let (group, params, warn) = match row.known {
        TagKnown::Catalogue => (
            row.group_name.clone().unwrap_or_default(),
            if row.params.is_empty() {
                "none".to_string()
            } else {
                row.params
                    .iter()
                    .map(param_text)
                    .collect::<Vec<_>>()
                    .join(", ")
            },
            false,
        ),
        // the summary says once that the names are the profile's
        TagKnown::Profile => (row.group.to_string(), "not listed".into(), false),
        TagKnown::Unknown => ("-".into(), "unknown, kept as bytes".into(), true),
    };
    [
        (id, false),
        (row.name.clone(), false),
        (group, false),
        (params, warn),
        (row.used.to_string(), false),
    ]
}

/// Where the names come from, in one line.
fn tag_summary(table: &TagTable, catalogue: Option<&Catalogue>) -> String {
    let unknown = table.unknown();
    let tags = table.rows.len() - unknown;
    let profile = |what: String| {
        format!(
            "{what}, so the names come from the game profile: {}",
            count(tags, "tag", "tags")
        )
    };
    let mut line = match &table.source {
        TagSource::Catalogue => format!(
            "From the project MSBP: {}, {}",
            count(table.groups, "group", "groups"),
            count(tags, "tag", "tags")
        ),
        TagSource::NoTagList => {
            let held: Vec<String> = catalogue
                .map(|c| c.sections.iter().map(|s| s.name()).collect())
                .unwrap_or_default();
            if held.is_empty() {
                profile("The MSBP has no tag list".into())
            } else {
                profile(format!(
                    "The MSBP has no tag list (it holds {})",
                    held.join(", ")
                ))
            }
        }
        TagSource::TagsUnreadable(magic, why) => profile(format!(
            "The MSBP's tag sections cannot be read ({magic}: {why})"
        )),
        TagSource::Unreadable(why) => profile(format!("The MSBP cannot be read: {why}")),
        TagSource::NoMsbp => profile("This project has no MSBP".into()),
    };
    if unknown > 0 {
        line.push_str(&format!(", {unknown} unknown"));
    }
    line
}

/// What a tab says when it has nothing for Game Freak text.
pub(super) fn not_for_gf(ui: &mut Ui, roles: &Roles) {
    muted(ui, roles, "Not for Game Freak text.");
}

/// The Tags tab of Game Freak text: the known codes with their parameter counts and how often
/// the file uses each, then the codes it uses that are not known.
pub(super) fn gf_codes_tab(ui: &mut Ui, roles: &Roles, pane: &mut TextPane) {
    use citrustool_text::lms::Token;
    use std::collections::BTreeMap;
    let mut uses: BTreeMap<u16, usize> = BTreeMap::new();
    if let Some(open) = pane.open.as_ref() {
        for m in open.file.parts.iter().flat_map(|p| &p.messages) {
            for t in m.tokens() {
                if let Token::Gf { code, .. } = t {
                    *uses.entry(*code).or_default() += 1;
                }
            }
        }
    }
    let known = citrustool_text::gfcodes::KNOWN;
    let unknown: Vec<(u16, usize)> = uses
        .iter()
        .filter(|(c, _)| citrustool_text::gfcodes::arity(**c).is_none())
        .map(|(c, n)| (*c, *n))
        .collect();
    muted(
        ui,
        roles,
        format!(
            "{} known Game Freak codes, {} used in this file, {} unknown",
            known.len(),
            uses.len(),
            unknown.len()
        ),
    );
    ui.add_space(4.0);
    let w = ui.available_width() - 8.0;
    let widths = [
        56.0,
        w * 0.22,
        w * 0.42,
        w * 0.2,
        (w * 0.16 - 56.0).max(24.0),
    ];
    column_names(
        ui,
        roles,
        &widths,
        &["Code", "Name", "Meaning", "Parameters", "Used"],
    );
    let named = |c: u16| {
        citrustool_text::gfcodes::name(c).map_or_else(
            || {
                (
                    "-".to_string(),
                    citrustool_text::gfcodes::group(c).to_string(),
                )
            },
            |(n, m)| (n.to_string(), m.to_string()),
        )
    };
    let rows: Vec<(String, String, usize, bool)> = known
        .iter()
        .map(|(c, counts)| {
            let takes = counts
                .iter()
                .map(u8::to_string)
                .collect::<Vec<_>>()
                .join(" or ");
            (
                format!("{c:04X}"),
                takes,
                uses.get(c).copied().unwrap_or(0),
                false,
            )
        })
        .chain(unknown.iter().map(|(c, n)| {
            (
                format!("{c:04X}"),
                "unknown, kept as it is".into(),
                *n,
                true,
            )
        }))
        .collect();
    let height = ui.spacing().interact_size.y;
    egui::ScrollArea::vertical()
        .id_salt("text-expert-gf-codes")
        .auto_shrink([false, false])
        .show_rows(ui, height, rows.len(), |ui, range| {
            for (i, (code, takes, used, warn)) in rows[range.clone()].iter().enumerate() {
                let (name, meaning) = u16::from_str_radix(code, 16).map(named).unwrap_or_default();
                let cells = [
                    (code.clone(), false),
                    (name, false),
                    (meaning, false),
                    (takes.clone(), *warn),
                    (used.to_string(), false),
                ];
                let id = egui::Id::unique(("text-gf-code", range.start + i));
                table_row(ui, roles, &widths, &cells, false, id);
            }
        });
}

/// The Format tab of Game Freak text: its lines and commands.
pub(super) fn gf_format_tab(ui: &mut Ui, roles: &Roles, pane: &mut TextPane) {
    use citrustool_text::lms::Token;
    let Some(open) = pane.open.as_ref() else {
        return;
    };
    let messages: Vec<_> = open.file.parts.iter().flat_map(|p| &p.messages).collect();
    let commands = messages
        .iter()
        .flat_map(|m| m.tokens())
        .filter(|t| matches!(t, Token::Gf { .. }))
        .count();
    muted(
        ui,
        roles,
        format!(
            "Game Freak text, {} lines, {commands} commands",
            messages.len()
        ),
    );
}

/// The Tags tab, `height` high: every tag with its uses on the left (All, Used, Unknown; a
/// click shows the tag's details), the chosen tag and the MSBP's colour table on the right.
pub(super) fn tags_tab(ui: &mut Ui, roles: &Roles, pane: &mut TextPane, height: f32) {
    let table = pane.tag_table();
    let catalogue = pane.catalogue();
    split(
        ui,
        height,
        0.62,
        "text-expert-tags",
        pane,
        |ui, pane| tag_list(ui, roles, pane, &table, catalogue.as_deref()),
        |ui, pane| {
            tag_details(ui, roles, pane, &table);
            colour_table(ui, roles, catalogue.as_deref(), &table.source);
        },
    );
}

fn tag_list(
    ui: &mut Ui,
    roles: &Roles,
    pane: &mut TextPane,
    table: &Arc<TagTable>,
    catalogue: Option<&Catalogue>,
) {
    muted(ui, roles, tag_summary(table, catalogue));
    ui.add_space(4.0);
    let filter = pane.view.tag_filter.unwrap_or(match table.source {
        TagSource::Catalogue => TagFilter::All,
        _ => TagFilter::Used,
    });
    let t = crate::look::of(ui);
    let mut shown = filter;
    let choices = [
        (TagFilter::All, "All"),
        (TagFilter::Used, "Used"),
        (TagFilter::Unknown, "Unknown"),
    ];
    if let Some(chosen) = crate::widgets::segmented(ui, &t, &choices, &mut shown) {
        pane.view.tag_filter = Some(chosen);
    }
    ui.add_space(4.0);
    let rows: Vec<&TagRow> = table
        .rows
        .iter()
        .filter(|r| match filter {
            TagFilter::All => true,
            TagFilter::Used => r.used > 0,
            TagFilter::Unknown => r.known == TagKnown::Unknown,
        })
        .collect();
    let w = ui.available_width() - 8.0;
    let widths = [56.0, w * 0.24, w * 0.18, w * 0.58 - 120.0, 64.0];
    column_names(
        ui,
        roles,
        &widths,
        &["ID", "Tag", "Group", "Parameters", "Used"],
    );
    if rows.is_empty() {
        muted(ui, roles, "No tag matches.");
    }
    let selected = pane.view.tag_selected;
    let height = ui.spacing().interact_size.y;
    egui::ScrollArea::vertical()
        .id_salt("text-expert-tag-rows")
        .auto_shrink([false, false])
        .show_rows(ui, height, rows.len(), |ui, range| {
            for row in &rows[range] {
                let id = egui::Id::unique(("text-tags-row", row.group, row.kind));
                let at = Some((row.group, row.kind));
                if table_row(ui, roles, &widths, &tag_cells(row), selected == at, id).clicked() {
                    pane.view.tag_selected = at;
                }
            }
        });
}

/// A plain header line of column names.
fn column_names(ui: &mut Ui, roles: &Roles, widths: &[f32], names: &[&str]) {
    let row = ui.spacing().interact_size.y;
    let total: f32 = widths.iter().sum();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(total, row), egui::Sense::hover());
    let mut x = rect.left();
    for (width, name) in widths.iter().zip(names) {
        let cell =
            egui::Rect::from_min_size(egui::pos2(x + 8.0, rect.top()), egui::vec2(*width, row));
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(cell)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.label(
                    RichText::new(*name)
                        .color(roles.on_surface_variant)
                        .family(egui::FontFamily::Name(crate::theme::MEDIUM.into())),
                );
            },
        );
        x += width;
    }
    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        egui::Stroke::new(1.0, roles.outline_variant),
    );
}

fn tag_details(ui: &mut Ui, roles: &Roles, pane: &mut TextPane, table: &TagTable) {
    let Some(row) = pane
        .view
        .tag_selected
        .and_then(|(g, k)| table.rows.iter().find(|r| (r.group, r.kind) == (g, k)))
    else {
        muted(ui, roles, "Choose a tag to see its parameters and uses.");
        return;
    };
    heading(ui, &format!("{}, {}.{}", row.name, row.group, row.kind));
    match row.known {
        TagKnown::Catalogue if row.params.is_empty() => muted(ui, roles, "No parameters"),
        TagKnown::Catalogue => {
            for param in &row.params {
                ui.label(param_text(param));
            }
        }
        TagKnown::Profile => muted(ui, roles, "The MSBP does not list its parameters."),
        TagKnown::Unknown => muted(
            ui,
            roles,
            "Neither the MSBP nor the profile knows this tag; its bytes are kept as they are.",
        ),
    }
    let description = pane
        .text
        .profile
        .describe(&format!("{}.{}", row.group, row.kind));
    muted(ui, roles, description);
    ui.label(format!(
        "Used {} in this file",
        count(row.used, "time", "times")
    ));
    let t = crate::look::of(ui);
    let show = crate::widgets::tonal(&t, "Show in Editor");
    if row.used > 0 && ui.add(show).clicked() {
        // the name the markup writes: the profile's, else the numbers
        let name = pane
            .text
            .profile
            .tag(row.group, row.kind)
            .map_or_else(|| format!("{}.{}", row.group, row.kind), |t| t.name.clone());
        // in a language that uses it
        pane.show_tag(&name);
    }
}

/// The MSBP's colours: a swatch, always with the index, name and value in words.
fn colour_table(ui: &mut Ui, roles: &Roles, catalogue: Option<&Catalogue>, source: &TagSource) {
    let Some(catalogue) = catalogue else {
        heading(ui, "Colours");
        muted(
            ui,
            roles,
            if matches!(source, TagSource::Unreadable(_)) {
                "No colour table: the MSBP cannot be read."
            } else {
                "No colour table: there is no MSBP."
            },
        );
        return;
    };
    heading(ui, &format!("Colours, CLR1: {}", catalogue.colors.len()));
    if catalogue.colors.is_empty() {
        muted(ui, roles, "The MSBP has no colours.");
    }
    for c in &catalogue.colors {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
            let [r, g, b, a] = c.rgba;
            ui.painter()
                .rect_filled(rect, 4.0, Color32::from_rgba_unmultiplied(r, g, b, a));
            ui.painter().rect_stroke(
                rect,
                4.0,
                egui::Stroke::new(1.0, roles.outline),
                egui::StrokeKind::Inside,
            );
            ui.label(format!(
                "{}, {}, #{r:02X}{g:02X}{b:02X}",
                c.index,
                c.name.as_deref().unwrap_or("unnamed")
            ));
        });
    }
}

/// What a rule is called in the Limits tab.
fn rule_name(rule: Rule) -> &'static str {
    match rule {
        Rule::BoxWidth => "Line too wide",
        Rule::BoxLines => "Too many lines on a page",
        Rule::ChoiceWidth => "Choice answer too wide",
        Rule::MissingGlyph => "Character missing from the font",
        Rule::LabelEmpty => "Message without a label",
        Rule::LabelDuplicate => "Label used twice",
        Rule::LabelChars => "Label with characters LBL1 cannot hold",
        Rule::UnknownTag => "Tag not in the MSBP",
        Rule::FileSize => "File too large",
    }
}

/// The Limits tab, `height` high: the rules the file breaks, by rule and message (a click
/// opens the message in Editor), beside the limits the profile states.
pub(super) fn limits_tab(ui: &mut Ui, roles: &Roles, pane: &mut TextPane, height: f32) {
    let groups = pane.limit_groups();
    let unparsed = pane.unparsed();
    split(
        ui,
        height,
        0.62,
        "text-expert-limits",
        pane,
        |ui, pane| {
            if unparsed > 0 {
                ui.label(
                    RichText::new(format!(
                        "{} not parse, so the checks skip {}.",
                        if unparsed == 1 {
                            "1 message does".to_string()
                        } else {
                            format!("{unparsed} messages do")
                        },
                        if unparsed == 1 { "it" } else { "them" }
                    ))
                    .color(roles.warning),
                );
            } else if groups.is_empty() {
                muted(ui, roles, "No rule is broken.");
            }
            let w = ui.available_width() - 8.0;
            let widths = [w * 0.22, w * 0.16, w * 0.62];
            let mut open_at = None;
            for group in groups.iter() {
                heading(
                    ui,
                    &format!(
                        "{}: {}",
                        rule_name(group.rule),
                        if group.rows.iter().all(|r| r.message.is_none()) {
                            "the file".to_string()
                        } else {
                            count(group.rows.len(), "message", "messages")
                        }
                    ),
                );
                for row in &group.rows {
                    let language = row
                        .part
                        .map_or_else(String::new, |part| pane.text.profile.part_name(part));
                    let cells: [Cell; 3] = [
                        (row.label.clone(), false),
                        (language, false),
                        (row.details.join("; "), true),
                    ];
                    let id =
                        egui::Id::unique(("text-limits-row", group.rule, row.part, row.message));
                    let current = pane
                        .open
                        .as_ref()
                        .is_some_and(|o| Some(o.part) == row.part && Some(o.index) == row.message);
                    if table_row(ui, roles, &widths, &cells, current, id)
                        .on_hover_text(row.details.join("\n"))
                        .clicked()
                        && let (Some(part), Some(index)) = (row.part, row.message)
                    {
                        open_at = Some((part, index));
                    }
                }
            }
            if let (Some((part, index)), Some(open)) = (open_at, pane.open.as_mut()) {
                open.part = part;
                open.index = index;
                pane.view.tab = ExpertTab::Editor;
                // a list filter could hide it; Problems lists it
                if pane.view.list != ListFilter::Problems {
                    pane.view.list = ListFilter::All;
                }
            }
        },
        |ui, pane| limits_stated(ui, roles, pane),
    );
}

/// The limits the profile states for the open file, and what is checked without one.
/// What Game Freak text is measured against: the file's own originals.
fn gf_limits_stated(ui: &mut Ui, roles: &Roles, pane: &mut TextPane) {
    heading(ui, "Measured against this file's originals");
    muted(
        ui,
        roles,
        "No box size can be read from the game: a changed line should be no wider than the \
         widest original line and a page no fuller than the fullest original page.",
    );
    match pane.gf_yardstick() {
        Some(Ok(b)) => {
            let unit = if b.pixels { "px" } else { "characters" };
            ui.label(format!("Widest original line: {} {unit}", b.width));
            ui.label(format!(
                "Fullest original page: {}",
                count(b.lines as usize, "line", "lines")
            ));
            ui.label(match pane.text.gf_font_ready() {
                Some(f) => format!("Font: the game's ({} glyphs)", f.glyph_count()),
                None => "Font: none in the project, so characters are counted".into(),
            });
        }
        Some(Err(why)) => {
            ui.label(RichText::new(why).color(roles.warning));
        }
        None => {}
    }
}

fn limits_stated(ui: &mut Ui, roles: &Roles, pane: &mut TextPane) {
    if pane.is_gf() {
        gf_limits_stated(ui, roles, pane);
        return;
    }
    let profile = pane.text.profile;
    let class = pane.open.as_ref().and_then(|o| o.class);
    let heap = class.and_then(|c| c.heap_limit);
    let font_known = pane.font().is_some();
    let size_now = pane.size_report().and_then(Result::ok).map(|r| r.size);
    let tag_list = pane.catalogue().is_some_and(|c| !c.groups.is_empty());
    if profile.is_generic() {
        muted(ui, roles, citrustool_text::profile::NO_PROFILE);
        heading(ui, "Checked without a profile");
    } else {
        muted(ui, roles, format!("Game profile: {}", profile.name));
        match class.and_then(|c| c.text_box.as_ref()) {
            Some(text_box) => {
                heading(ui, "Text box");
                ui.label(format!("Line width: {} px", text_box.width));
                ui.label(match text_box.lines {
                    Some(lines) => format!("Lines per page: {lines}"),
                    None => "Lines per page: not counted".into(),
                });
                ui.label(format!("Font: {}", text_box.font));
                if let Some(width) = text_box.choice_width {
                    heading(ui, "Choice menu");
                    ui.label(format!("Choice width: {width} px per answer"));
                }
            }
            None => muted(
                ui,
                roles,
                "The profile states no text box for this kind of file, so its lines are not measured.",
            ),
        }
        if !profile.variables.is_empty() {
            heading(ui, "Name and item tags");
            muted(ui, roles, "Counted at the room the game keeps for them:");
            for v in &profile.variables {
                let name = profile
                    .tag(v.group, v.kind)
                    .map_or_else(|| format!("{}.{}", v.group, v.kind), |t| t.name.clone());
                ui.label(format!("{name}: {} px", v.width));
            }
        }
        heading(ui, "Also checked");
    }
    ui.label(if font_known {
        "Font: characters the file's font has no glyph for"
    } else {
        "Font: not checked, the file's font is not known"
    });
    ui.label("Labels: every message labelled, each label once, ASCII only");
    if tag_list {
        ui.label("Tags: against the MSBP's tag list");
    }
    match heap {
        Some(limit) => {
            ui.label("Size: the file within what the game keeps for it");
            ui.label(format!("Size limit: {limit} B"));
        }
        None => {
            ui.label("Size: no limit is known for this file");
        }
    }
    if let Some(size) = size_now {
        ui.label(format!("Size now: {size} B"));
    }
}

/// The Format tab, `height` high: the open language's header, sections and how saving writes
/// the file on the left; its label table, attributes, styles and the MSBP's sections on the
/// right.
pub(super) fn format_tab(ui: &mut Ui, roles: &Roles, pane: &mut TextPane, height: f32) {
    let Some(info) = pane.format_info() else {
        return;
    };
    let catalogue = pane.catalogue();
    let problem = pane.msbp_problem().map(str::to_string);
    let heap = pane
        .open
        .as_ref()
        .and_then(|o| o.class)
        .and_then(|c| c.heap_limit);
    let size_now = pane.size_report().and_then(Result::ok).map(|r| r.size);
    let parts = pane.open.as_ref().map_or(0, |o| o.file.parts.len());
    let height = if parts > 1 {
        let names: Vec<String> = (0..parts).map(|i| pane.text.profile.part_name(i)).collect();
        let top = ui.cursor().top();
        super::text::language_chips(ui, pane, &names);
        ui.add_space(4.0);
        height - (ui.cursor().top() - top)
    } else {
        height
    };
    split(
        ui,
        height,
        0.5,
        "text-expert-format",
        pane,
        |ui, _| {
            header(ui, &info);
            sections(ui, roles, &info);
            writing_back(ui, roles, heap, size_now);
        },
        |ui, _| {
            label_table(ui, roles, &info);
            attributes(ui, roles, &info, catalogue.as_deref());
            styles(ui, roles, &info, catalogue.as_deref());
            msbp_contents(ui, roles, catalogue.as_deref(), problem.as_deref());
        },
    );
}

fn header(ui: &mut Ui, info: &FormatInfo) {
    let h = &info.header;
    heading(ui, "Header");
    ui.label(format!("Magic: {}", String::from_utf8_lossy(&h.magic)));
    let order = match h.bom {
        [0xFF, 0xFE] => "little-endian",
        [0xFE, 0xFF] => "big-endian",
        _ => "not a byte order mark",
    };
    ui.label(format!(
        "Byte order: {:02X} {:02X}, {order}",
        h.bom[0], h.bom[1]
    ));
    let encoding = match h.encoding {
        1 => "UTF-16",
        0 => "UTF-8 or one byte per character",
        _ => "unknown",
    };
    ui.label(format!("Encoding: {}, {encoding}", h.encoding));
    ui.label(format!("Version: {}", h.version));
    ui.label(format!("Sections: {}", h.section_count));
    ui.label(format!(
        "File size: {} B (0x{:X})",
        h.file_size, h.file_size
    ));
}

fn sections(ui: &mut Ui, roles: &Roles, info: &FormatInfo) {
    heading(ui, "Sections");
    let w = ui.available_width() - 8.0;
    let widths = [64.0, 80.0, 96.0, (w - 240.0).max(80.0)];
    column_names(ui, roles, &widths, &["Block", "Offset", "Size", "Notes"]);
    for (n, s) in info.sections.iter().enumerate() {
        let note = match &s.magic {
            b"LBL1" => info.label_slots.map_or(String::new(), |slots| {
                format!("{slots} slots, {}", count(info.labels, "label", "labels"))
            }),
            b"ATR1" => info
                .attributes
                .map_or(String::new(), |(n, size)| format!("{n} × {size} B")),
            b"TSY1" => info.styles.as_ref().map_or(String::new(), |(n, _)| {
                format!("{n} × u32, a style per message")
            }),
            b"TXT2" => count(info.messages, "message", "messages"),
            _ => String::new(),
        };
        let cells: [Cell; 4] = [
            (s.name(), false),
            (format!("0x{:04X}", s.offset), false),
            (format!("{} B", s.size), false),
            (note, false),
        ];
        table_row(
            ui,
            roles,
            &widths,
            &cells,
            false,
            egui::Id::unique(("text-format-section", n)),
        );
    }
}

fn label_table(ui: &mut Ui, roles: &Roles, info: &FormatInfo) {
    heading(ui, "Label table, LBL1");
    match info.label_slots {
        Some(slots) => {
            ui.label(format!("Slots: {slots}"));
            muted(
                ui,
                roles,
                "Hash: h = h × 0x492 + byte over the label's bytes, slot = h mod slots, as LibMessageStudio finds a label.",
            );
        }
        None => muted(ui, roles, "The file has no label table."),
    }
}

fn writing_back(ui: &mut Ui, roles: &Roles, heap: Option<u64>, size_now: Option<u64>) {
    heading(ui, "Writing back");
    muted(
        ui,
        roles,
        "Sections CitrusTool does not change stay byte for byte. Edited messages are encoded again into TXT2, whose size, the offsets after it and the file size are written anew.",
    );
    let now = size_now.map_or_else(String::new, |s| {
        format!(" Saving now writes {s} B, every language.")
    });
    muted(
        ui,
        roles,
        match heap {
            Some(limit) => format!("The game keeps {limit} B for this file.{now}"),
            None => format!("No size limit is known for this file.{now}"),
        },
    );
}

fn attributes(ui: &mut Ui, roles: &Roles, info: &FormatInfo, catalogue: Option<&Catalogue>) {
    let Some((n, size)) = info.attributes else {
        heading(ui, "Attributes");
        muted(ui, roles, "The file has no ATR1.");
        return;
    };
    let named = catalogue.filter(|c| !c.attributes.is_empty());
    let what = format!(
        "Attributes, ATR1: {} × {size} B",
        count(n as usize, "message", "messages")
    );
    match named {
        Some(c) => {
            heading(ui, &format!("{what}, named by ATI2"));
            for a in &c.attributes {
                let mut line = format!("+{}, {}, {}", a.offset, kind_name(a.kind), a.name);
                if let Some(items) = &a.list {
                    line.push_str(&format!(", {}", items.join(", ")));
                }
                ui.label(line);
            }
        }
        None => heading(ui, &format!("{what}, unnamed: the MSBP has no ATI2")),
    }
    if let Some(bytes) = &info.attribute {
        let hex: Vec<String> = bytes.iter().map(|b| format!("{b:02X}")).collect();
        ui.label(format!("This message: {}", hex.join(" ")));
    }
}

fn styles(ui: &mut Ui, roles: &Roles, info: &FormatInfo, catalogue: Option<&Catalogue>) {
    let Some((n, uses)) = &info.styles else {
        heading(ui, "Styles");
        muted(ui, roles, "The file has no TSY1.");
        return;
    };
    let used = |i: u32| uses.iter().find(|(s, _)| *s == i).map_or(0, |(_, u)| *u);
    let what = format!("Styles, TSY1: {}", count(*n, "message", "messages"));
    match catalogue.filter(|c| !c.styles.is_empty()) {
        Some(c) => {
            heading(ui, &format!("{what}, named by SYL3"));
            for (i, s) in c.styles.iter().enumerate() {
                ui.label(format!(
                    "{i}, {}, {} px, {} lines, font {}, colour {}, used {}",
                    s.name,
                    s.region_width,
                    s.line_count,
                    s.font,
                    s.color,
                    used(i as u32)
                ));
            }
            for (i, u) in uses.iter().filter(|(i, _)| *i as usize >= c.styles.len()) {
                ui.label(format!("{i}, not in SYL3, used {u}"));
            }
        }
        None => {
            heading(ui, &format!("{what}, unnamed: the MSBP has no SYL3"));
            for (i, u) in uses {
                ui.label(format!("{i}, used {u}"));
            }
        }
    }
}

fn msbp_contents(ui: &mut Ui, roles: &Roles, catalogue: Option<&Catalogue>, problem: Option<&str>) {
    heading(ui, "Project file, MSBP");
    let Some(c) = catalogue else {
        muted(
            ui,
            roles,
            problem.map_or_else(
                || "This project has no MSBP.".to_string(),
                |why| format!("The MSBP cannot be read: {why}"),
            ),
        );
        return;
    };
    let w = ui.available_width() - 8.0;
    let widths = [64.0, 120.0, (w - 184.0).max(80.0)];
    column_names(ui, roles, &widths, &["Block", "Entries", "Size"]);
    for (n, s) in c.sections.iter().enumerate() {
        let entries = c
            .counts
            .get(n)
            .copied()
            .flatten()
            .map_or("no count".into(), |e| count(e as usize, "entry", "entries"));
        let cells: [Cell; 3] = [
            (s.name(), false),
            (entries, false),
            (format!("{} B", s.size), false),
        ];
        table_row(
            ui,
            roles,
            &widths,
            &cells,
            false,
            egui::Id::unique(("text-format-msbp", n)),
        );
    }
    for problem in &c.problems {
        let magic = String::from_utf8_lossy(&problem.magic).into_owned();
        ui.label(
            RichText::new(format!("Could not read {magic}: {}", problem.why)).color(roles.warning),
        );
    }
}

#[cfg(test)]
mod gui_tests {
    use eframe::egui;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::super::tests::{Fixture, fixture, harness, state_at};
    use super::super::text::tests::{files_harness, open_talk, with_text};
    use crate::state::GuiState;
    use crate::text::ExpertTab;
    use citrustool_text::testing::{
        MsbpSpec, TestTag, msbp_bytes, msbp_catalogue_bytes, msbt_bytes, msbt_raw, text,
        umsbt_bytes,
    };

    const TALK: &str = "0000/romfs/Script/Talk/NPC_Test.umsbt";
    const MSBP: &str = "project/0000/romfs/Script/CTR_GardenPlus.msbp";

    /// The fixture's project with `msbp` as its MSBP, the Files view shown.
    fn with_msbp(f: &Fixture, msbp: Vec<u8>) -> Harness<'static, GuiState> {
        with_text(f);
        std::fs::write(f.dir.path().join(MSBP), msbp).unwrap();
        let mut harness = harness(state_at(f, "project/"));
        harness.get_by_label("Files (F)").click();
        harness.run();
        harness
    }

    /// Opens the talk file with `drafts` (part, index, markup) and the expert tab `tab`.
    fn open_tab(
        harness: &mut Harness<'static, GuiState>,
        drafts: &[(usize, usize, &str)],
        tab: &str,
    ) {
        open_talk(harness);
        let open = harness.state_mut().texts[0].open.as_mut().unwrap();
        for (part, index, markup) in drafts {
            open.set_draft((*part, *index), (*markup).into());
        }
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Expert")
            .click();
        harness.run();
        // the Editor's toolbar has a Tags button too
        let tab = ExpertTab::ALL
            .into_iter()
            .find(|t| t.label() == tab)
            .unwrap();
        harness.state_mut().texts[0].view.tab = tab;
        harness.run();
    }

    const SYSTEM: &[TestTag] = &[
        ("Ruby", &[]),
        ("Font", &[]),
        ("Size", &[("percent", 1, None)]),
        ("Colour", &[("index", 1, None)]),
        ("Page break", &[]),
    ];

    #[test]
    fn tags_tab_lists_catalogue_with_counts() {
        let f = fixture();
        let mut harness = with_msbp(
            &f,
            msbp_catalogue_bytes(&MsbpSpec {
                groups: &[("System", SYSTEM)],
                ..Default::default()
            }),
        );
        open_tab(
            &mut harness,
            &[
                (0, 0, "Hello {color:2}there{color:65535}"),
                (1, 0, "{color:1}Hola"),
            ],
            "Tags",
        );
        harness.get_by_label("From the project MSBP: 1 group, 5 tags");
        // id, name, group, parameters with kinds, uses over every language
        harness.get_by_label("0.3, Colour, System, index (u16), 3");
        harness.get_by_label("0.2, Size, System, percent (u16), 0");
        harness.get_by_label("0.4, Page break, System, none, 0");
        // a row shows its tag's parameters and where it is used
        harness.get_by_label_contains("0.3, Colour").click();
        harness.run();
        harness.get_by_label("Colour, 0.3");
        harness.get_by_label("Used 3 times in this file");
        // the counts follow the edits
        harness.state_mut().texts[0]
            .open
            .as_mut()
            .unwrap()
            .remove_draft((1, 0));
        harness.run();
        harness.get_by_label("0.3, Colour, System, index (u16), 2");
    }

    #[test]
    fn unknown_tags_marked() {
        let f = fixture();
        let mut harness = with_msbp(
            &f,
            msbp_catalogue_bytes(&MsbpSpec {
                groups: &[("System", &SYSTEM[..2])],
                ..Default::default()
            }),
        );
        open_tab(&mut harness, &[(0, 0, "Hi {color:2}x")], "Tags");
        harness.get_by_label_contains("0.3, color, -, unknown, kept as bytes, 1");
        harness.get_by_label("From the project MSBP: 1 group, 2 tags, 1 unknown");
        // Unknown shows only those
        harness.get_by_label("Unknown").click();
        harness.run();
        assert!(harness.query_by_label_contains("0.0, Ruby").is_none());
        harness.get_by_label_contains("0.3, color");
    }

    #[test]
    fn colour_table_swatches_named() {
        // a shipped MSBP: colours, no tag list
        let f = fixture();
        let mut harness = with_msbp(
            &f,
            msbp_bytes(
                &[("Red", [210, 60, 60, 255]), ("Blue", [46, 100, 200, 255])],
                true,
            ),
        );
        open_tab(&mut harness, &[(0, 0, "Hi {color:1}x")], "Tags");
        harness.get_by_label("Colours, CLR1: 2");
        // the swatch always with its index and name in words
        harness.get_by_label("0, Red, #D23C3C");
        harness.get_by_label("1, Blue, #2E64C8");
        harness.get_by_label_contains("The MSBP has no tag list");
        // the profile's names with their counts and group numbers; only the used ones at first
        harness.get_by_label("0.3, color, 0, not listed, 1");
        assert!(
            harness.query_by_label_contains("0.0, ruby").is_none(),
            "Used first"
        );
        harness.get_by_label("All").click();
        harness.run();
        harness.get_by_label("0.0, ruby, 0, not listed, 0");
        assert!(
            harness
                .query_by_label_contains("from the profile, not listed")
                .is_none()
        );
        // colours without names say so
        let f = fixture();
        let mut harness = with_msbp(&f, msbp_bytes(&[("Red", [210, 60, 60, 255])], false));
        open_tab(&mut harness, &[], "Tags");
        harness.get_by_label("0, unnamed, #D23C3C");
        // an MSBP that cannot be read says so, and why
        let f = fixture();
        let mut harness = with_msbp(&f, vec![0]);
        open_tab(&mut harness, &[], "Tags");
        harness.get_by_label_contains("The MSBP cannot be read: ");
        harness.get_by_label_contains("No colour table: the MSBP cannot be read.");
        // tag sections that cannot be read are not "no tag list"
        let f = fixture();
        let mut broken = msbp_catalogue_bytes(&MsbpSpec {
            groups: &[("System", SYSTEM)],
            ..Default::default()
        });
        let tag2 = broken.windows(4).position(|w| w == b"TGG2").unwrap();
        // a group count far past the section's end
        broken[tag2 + 16] = 0xFF;
        broken[tag2 + 17] = 0x7F;
        let mut harness = with_msbp(&f, broken);
        open_tab(&mut harness, &[], "Tags");
        harness.get_by_label_contains("The MSBP's tag sections cannot be read (TGG2");
        assert!(harness.query_by_label_contains("no tag list").is_none());
        // no MSBP at all
        let f = fixture();
        with_text(&f);
        std::fs::remove_file(f.dir.path().join(MSBP)).unwrap();
        let mut harness = harness_without_msbp(&f);
        open_tab(&mut harness, &[], "Tags");
        harness.get_by_label_contains("This project has no MSBP");
        harness.get_by_label("No colour table: there is no MSBP.");
    }

    fn harness_without_msbp(f: &Fixture) -> Harness<'static, GuiState> {
        let mut harness = harness(state_at(f, "project/"));
        harness.get_by_label("Files (F)").click();
        harness.run();
        harness
    }

    #[test]
    fn limits_group_by_rule_and_open_message() {
        let f = fixture();
        let mut harness = files_harness(&f);
        let wide = "a".repeat(40);
        open_tab(
            &mut harness,
            &[(0, 0, &wide), (1, 1, &wide), (0, 1, "a\nb\nc\nd")],
            "Limits",
        );
        // grouped by rule, then by message
        harness.get_by_label("Line too wide: 2 messages");
        harness.get_by_label("Too many lines on a page: 1 message");
        harness.get_by_label_contains("001, English, ");
        harness.get_by_label_contains("002, English, ");
        // the limits the profile states
        harness.get_by_label("Line width: 320 px");
        harness.get_by_label("Lines per page: 3");
        harness.get_by_label("Font: Font/Garden_msg_size16.bcfnt");
        harness.get_by_label("Name and item tags");
        assert!(
            harness.query_by_label_contains("Choice width").is_none(),
            "no profile states a choice width"
        );
        harness.get_by_label("Size limit: 440320 B");
        // a row opens its message in Editor, past a list filter that would hide it
        harness.state_mut().texts[0].view.list = crate::text::ListFilter::Changed;
        harness.get_by_label_contains("002, Spanish, ").click();
        harness.run();
        let pane = &harness.state().texts[0];
        assert_eq!(pane.view.tab, ExpertTab::Editor);
        let open = pane.open.as_ref().unwrap();
        assert_eq!((open.part, open.index), (1, 1));
        assert_eq!(pane.view.list, crate::text::ListFilter::All);
    }

    #[test]
    fn tables_are_built_on_change_not_per_frame() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_tab(&mut harness, &[(0, 0, "Hi {color:2}")], "Tags");
        let pane = &mut harness.state_mut().texts[0];
        let (tags, limits, format) = (
            pane.tag_table(),
            pane.limit_groups(),
            pane.format_info().unwrap(),
        );
        harness.run();
        let pane = &mut harness.state_mut().texts[0];
        assert!(std::sync::Arc::ptr_eq(&tags, &pane.tag_table()));
        assert!(std::sync::Arc::ptr_eq(&limits, &pane.limit_groups()));
        assert!(std::sync::Arc::ptr_eq(
            &format,
            &pane.format_info().unwrap()
        ));
        pane.open.as_mut().unwrap().set_draft((0, 0), "Hi".into());
        assert!(
            !std::sync::Arc::ptr_eq(&tags, &pane.tag_table()),
            "an edit builds it again"
        );
    }

    #[test]
    fn limits_without_profile() {
        let f = fixture();
        with_text(&f);
        std::fs::remove_file(f.dir.path().join(MSBP)).unwrap();
        let mut harness = harness(state_at(&f, "project/"));
        harness.get_by_label("Files (F)").click();
        harness.run();
        open_tab(&mut harness, &[(0, 0, &"a".repeat(40))], "Limits");
        harness.get_by_label(citrustool_text::profile::NO_PROFILE);
        harness.get_by_label("No rule is broken.");
        for rule in ["Font:", "Labels:", "Size:"] {
            harness.get_by_label_contains(rule);
        }
        assert!(harness.query_by_label_contains("Line width").is_none());
        assert!(harness.query_by_label_contains("Lines per page").is_none());
        assert!(harness.query_by_label("Name and item tags").is_none());
    }

    #[test]
    fn format_shows_header_and_sections() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_tab(&mut harness, &[], "Format");
        let msbt = &harness.state().texts[0].open.as_ref().unwrap().file.parts[0];
        let head = msbt.header_info();
        let sections = msbt.sections();
        harness.get_by_label("Magic: MsgStdBn");
        harness.get_by_label("Byte order: FF FE, little-endian");
        harness.get_by_label("Encoding: 1, UTF-16");
        harness.get_by_label("Version: 3");
        harness.get_by_label(&format!("Sections: {}", sections.len()));
        harness.get_by_label(&format!(
            "File size: {} B (0x{:X})",
            head.file_size, head.file_size
        ));
        for s in &sections {
            harness.get_by_label_contains(&format!(
                "{}, 0x{:04X}, {} B",
                s.name(),
                s.offset,
                s.size
            ));
        }
        // the label table and its hash
        harness.get_by_label("Slots: 7");
        harness.get_by_label_contains("h = h × 0x492 + byte");
        // writing back, with the class's size limit
        harness.get_by_label_contains("stay byte for byte");
        harness.get_by_label_contains("440320 B");
        // the language chips choose the part
        harness.get_by_label("Spanish").click();
        harness.run();
        assert_eq!(harness.state().texts[0].open.as_ref().unwrap().part, 1);
    }

    #[test]
    fn format_names_attributes_and_styles() {
        // an MSBP with attribute and style tables, a file with ATR1 and TSY1
        let f = fixture();
        let msbp = msbp_catalogue_bytes(&MsbpSpec {
            groups: &[("System", SYSTEM)],
            attributes: &[
                ("speaker", 9, 0, Some(&["Ann", "Bob"])),
                ("window", 0, 1, None),
            ],
            styles: &[("Box", [320, 3, 0, 0]), ("Sign", [200, 2, 1, 5])],
            ..Default::default()
        });
        let mut harness = with_msbp(&f, msbp);
        let tsy: Vec<u8> = [1u32, 0].iter().flat_map(|v| v.to_le_bytes()).collect();
        std::fs::write(
            f.dir.path().join("project").join(TALK),
            umsbt_bytes(&[msbt_raw(
                Some(&["001", "002"]),
                &[text("Hello"), text("Bye")],
                &[(*b"TSY1", tsy)],
            )]),
        )
        .unwrap();
        open_tab(&mut harness, &[], "Format");
        harness.get_by_label("Attributes, ATR1: 2 messages × 4 B, named by ATI2");
        harness.get_by_label("+0, list, speaker, Ann, Bob");
        harness.get_by_label("+1, u8, window");
        harness.get_by_label("Styles, TSY1: 2 messages, named by SYL3");
        harness.get_by_label("0, Box, 320 px, 3 lines, font 0, colour 0, used 1");
        harness.get_by_label("1, Sign, 200 px, 2 lines, font 1, colour 5, used 1");
        harness.get_by_label_contains("ATI2, 2 entries");
        harness.get_by_label_contains("SYL3, 2 entries");

        // a shipped MSBP: colours and CTI1 only, so ATR1 and TSY1 stay unnamed
        let f = fixture();
        let msbp = msbp_catalogue_bytes(&MsbpSpec {
            colors: &[("Red", [255, 0, 0, 255])],
            extra: &[(
                *b"CTI1",
                [3u32, 16, 18, 20, 0x61, 0x62, 0x63]
                    .iter()
                    .flat_map(|v| v.to_le_bytes())
                    .collect(),
            )],
            ..Default::default()
        });
        let mut harness = with_msbp(&f, msbp);
        let tsy: Vec<u8> = [2u32, 2].iter().flat_map(|v| v.to_le_bytes()).collect();
        std::fs::write(
            f.dir.path().join("project").join(TALK),
            umsbt_bytes(&[
                msbt_raw(
                    Some(&["001", "002"]),
                    &[text("Hello"), text("Bye")],
                    &[(*b"TSY1", tsy)],
                ),
                msbt_bytes(&[("001", "Hola")]),
            ]),
        )
        .unwrap();
        open_tab(&mut harness, &[], "Format");
        harness.get_by_label("Attributes, ATR1: 2 messages × 4 B, unnamed: the MSBP has no ATI2");
        harness.get_by_label("This message: 00 00 00 00");
        harness.get_by_label("Styles, TSY1: 2 messages, unnamed: the MSBP has no SYL3");
        harness.get_by_label("2, used 2");
        harness.get_by_label_contains("CTI1, 3 entries");
        harness.get_by_label_contains("CLR1, 1 entry");
    }
}
