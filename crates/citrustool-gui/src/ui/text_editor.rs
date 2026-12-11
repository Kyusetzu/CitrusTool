//! The chip editor: a message's markup in a text field where each `{tag}` is a grey mark that
//! the caret steps over. Shared by the simple view and the expert's Editor tab.

use std::ops::Range;

use eframe::egui::{
    self, Align, Color32, CornerRadius, Event, FontId, Galley, Id, Key, Margin, Rect, Response,
    Shape, Stroke, StrokeKind, TextFormat, Ui,
    text::{CCursor, CCursorRange, LayoutJob},
    text_edit::TextEditState,
};

use crate::icons::Icon;
use crate::scheme::Roles;

/// How the chip editor behaves.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ChipOptions {
    /// The field's id ([`editor_id`]), so its caret survives frames.
    pub id: Id,
    /// The label that names the field.
    pub label: Option<Id>,
    /// The rows the field shows at least.
    pub rows: usize,
    /// Expert: the first Backspace or Delete next to a tag selects the whole tag, the second
    /// removes it. Without it a tag is never selected that way (the caller's gate refuses
    /// removing one).
    pub whole_tags: bool,
    /// The text size in points; tags draw a little smaller in monospace.
    pub size: f32,
    /// The undo epoch ([`crate::text::TextPane::undo_epoch`]): in a new one the field's undo
    /// history starts again from the text it shows.
    pub epoch: u64,
}

/// What the editor did this frame.
pub(crate) struct ChipOutput {
    pub response: Response,
    /// The text changed and the gate let it.
    pub changed: bool,
    /// The text changed but the gate refused it: the text and the caret stay as they were.
    pub refused: bool,
    /// The marks painted under the tags, on screen, for tests that click them.
    #[cfg(test)]
    pub marks: Vec<Rect>,
    /// The galley as shown and where: the expert's gutter numbers its rows.
    pub galley: (std::sync::Arc<Galley>, egui::Pos2),
}

/// The id of a chip editor for `salt`; the same everywhere, so tests can reach its caret.
pub(crate) fn editor_id(salt: impl std::hash::Hash + std::fmt::Debug) -> Id {
    Id::unique(("chip-editor", salt))
}

/// The tags of `text` as byte ranges, in the order [`citrustool_text::markup::tags`] finds them.
fn tag_bytes(text: &str) -> Vec<Range<usize>> {
    let base = text.as_ptr() as usize;
    citrustool_text::markup::tags(text)
        .into_iter()
        .map(|tag| {
            // each tag is a slice of `text`
            let at = tag.as_ptr() as usize - base;
            at..at + tag.len()
        })
        .collect()
}

/// The tags of `text` as character ranges (the caret counts characters).
pub(crate) fn tag_ranges(text: &str) -> Vec<Range<usize>> {
    // one pass: count the characters between tags, not from the start each time
    let (mut byte, mut chars) = (0, 0);
    tag_bytes(text)
        .into_iter()
        .map(|r| {
            let start = chars + text[byte..r.start].chars().count();
            let end = start + text[r.clone()].chars().count();
            (byte, chars) = (r.end, end);
            start..end
        })
        .collect()
}

/// Where the caret at `caret` goes so that it is never inside a tag: a step from one edge
/// crosses the tag, anything else lands on the nearer edge.
pub(crate) fn out_of_tags(caret: usize, before: Option<usize>, tags: &[Range<usize>]) -> usize {
    let Some(tag) = tags.iter().find(|t| t.start < caret && caret < t.end) else {
        return caret;
    };
    match before {
        Some(b) if b == tag.start => tag.end,
        Some(b) if b == tag.end => tag.start,
        _ if caret - tag.start <= tag.end - caret => tag.start,
        _ => tag.end,
    }
}

/// The room between a mark and the text beside it, in points.
const GAP: f32 = 5.0;

/// The code of a Game Freak tag (`{gf:0100}`, `{gf:trainer_name:1}`).
fn gf_code(tag: &str) -> Option<u16> {
    let tokens =
        citrustool_text::markup::parse(tag, citrustool_text::profile::Profile::generic()).ok()?;
    match tokens.as_slice() {
        [citrustool_text::lms::Token::Gf { code, .. }] => Some(*code),
        _ => None,
    }
}

/// What a Game Freak tag's mark says under the pointer: its meaning, or its group, with the code.
pub(crate) fn gf_tip(tag: &str) -> Option<String> {
    use citrustool_text::gfcodes;
    if let Ok(tokens) =
        citrustool_text::markup::parse(tag, citrustool_text::profile::Profile::generic())
        && let [citrustool_text::lms::Token::Pua(u)] = tokens.as_slice()
    {
        return gfcodes::glyph(*u).map(|g| format!("{g} ({u:04X})"));
    }
    let code = gf_code(tag)?;
    Some(match gfcodes::name(code) {
        Some((_, meaning)) => format!("{meaning} ({code:04X})"),
        None => format!("{} {code:04X}", gfcodes::group(code)),
    })
}

/// The symbol of a Game Freak code whose meaning is known.
fn gf_symbol(tag: &str) -> Option<Icon> {
    Some(match gf_code(tag)? {
        0x0100 | 0x0101 | 0x0102 | 0x0134 | 0x0189 | 0x018A => Icon::Person,
        0x0108 | 0x0109 | 0x1000 | 0x1001 => Icon::Inventory2,
        0xFF00 | 0x1302 | 0x1303 => Icon::Palette,
        0xBE00 => Icon::PauseCircle,
        0xBE01 => Icon::Draft,
        0xBE02 => Icon::HourglassTop,
        _ => return None,
    })
}

/// The symbol of a tag (`{color:2}`) whose meaning is known by its name.
pub(crate) fn symbol(tag: &str) -> Option<Icon> {
    let name = crate::text::tag_name(tag).trim_start_matches('/');
    Some(match name {
        "gf" => return gf_symbol(tag),
        "page" => Icon::Draft,
        "wait_button" => Icon::PauseCircle,
        "size" => Icon::FontDownload,
        "color" if tag == "{color:65535}" || tag.starts_with("{/") => Icon::FormatColorReset,
        "color" => Icon::Palette,
        "song_note" | "song_note_hold" | "kk_song" | "kk_song_var" => Icon::MusicNote,
        "sound" | "jingle_start" | "jingle_punchline" => Icon::VolumeUp,
        "item_name_var" => Icon::Inventory2,
        "player_name"
        | "player_name_var"
        | "player_nickname"
        | "other_player_name"
        | "villager_name"
        | "villager_name_var"
        | "villager_name_var2"
        | "villager_name_slot"
        | "other_villager_name"
        | "other_villager_name_2"
        | "mayor_name"
        | "mayor_name_alt"
        | "sender_name" => Icon::Person,
        _ if name.starts_with("wait_") || name.starts_with("auto_") => Icon::HourglassTop,
        _ if name.starts_with("voice_") => Icon::RecordVoiceOver,
        _ if name.starts_with("emote_") => Icon::SentimentVerySatisfied,
        _ => return None,
    })
}

/// The room of a mark's symbol, before the tag's word.
fn symbol_room(size: f32) -> f32 {
    (size * 0.75).round()
}

/// The layout of `text`: plain text in `normal`, each tag in monospace `muted` (its mark is
/// painted under it by [`chip_editor`]). A tag with a [`symbol`] shows it in place of its braces,
/// which stay in the text.
pub(crate) fn chip_job(text: &str, size: f32, normal: Color32, muted: Color32) -> LayoutJob {
    // both on one baseline (the bottom), so the marks sit on the text's line
    let line_height = Some((size * 1.7).round());
    let plain = TextFormat {
        font_id: FontId::proportional(size),
        color: normal,
        line_height,
        valign: Align::BOTTOM,
        ..Default::default()
    };
    let tag = TextFormat {
        font_id: FontId::monospace((size * 0.75).round()),
        color: muted,
        line_height,
        valign: Align::BOTTOM,
        ..Default::default()
    };
    let mut job = LayoutJob::default();
    let mut from = 0;
    for range in tag_bytes(text) {
        if range.start > from {
            let gap = if from > 0 { GAP } else { 0.0 };
            job.append(&text[from..range.start], gap, plain.clone());
        }
        // a line that starts with a tag keeps its left edge
        let line_start = range.start == 0 || text[..range.start].ends_with('\n');
        let gap = if line_start { 0.0 } else { GAP };
        let shown = &text[range.clone()];
        match shown.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            Some(word) if symbol(shown).is_some() => {
                let brace = TextFormat {
                    color: Color32::TRANSPARENT,
                    ..tag.clone()
                };
                job.append("{", gap, brace.clone());
                job.append(word, symbol_room(size), tag.clone());
                job.append("}", 0.0, brace);
            }
            _ => job.append(shown, gap, tag.clone()),
        }
        from = range.end;
    }
    if from < text.len() || job.sections.is_empty() {
        let gap = if from > 0 { GAP } else { 0.0 };
        job.append(&text[from..], gap, plain);
    }
    job
}

/// The marks under the tags of `galley`, relative to the galley, each with its tag's number.
fn mark_rects(galley: &Galley) -> Vec<(usize, Rect)> {
    let tags = tag_ranges(galley.text());
    let mut out = Vec::new();
    let mut index = 0;
    // the tags are in order: a moving index finds the one a glyph is in
    let mut next = 0;
    for row in &galley.rows {
        let mut current: Option<(usize, Rect)> = None;
        for (i, glyph) in row.row.glyphs.iter().enumerate() {
            let at = index + i;
            while tags.get(next).is_some_and(|t| t.end <= at) {
                next += 1;
            }
            let tag = tags.get(next).filter(|t| t.contains(&at)).map(|_| next);
            // the glyph's own font height, not the line's
            let rect = Rect::from_min_size(
                glyph.pos - egui::vec2(0.0, glyph.font_ascent),
                egui::vec2(glyph.advance_width, glyph.font_height),
            )
            .translate(row.pos.to_vec2());
            current = match (current, tag) {
                (Some((t, r)), Some(n)) if t == n => Some((t, r.union(rect))),
                (done, now) => {
                    out.extend(done);
                    now.map(|n| (n, rect))
                }
            };
        }
        out.extend(current);
        index += row.char_count_including_newline().0;
    }
    out.into_iter()
        .map(|(n, r)| (n, r.expand2(egui::vec2(GAP * 0.4, 1.0))))
        .collect()
}

/// Whether a plain press of `key` (no modifiers) waits in this frame's input.
fn pressed(ui: &Ui, key: Key) -> bool {
    ui.input(|i| {
        i.events
            .iter()
            .any(|e| matches!(e, Event::Key { key: k, pressed: true, modifiers, .. } if *k == key && modifiers.is_none()))
    })
}

/// The editor for `markup`; `accept(before, after)` is the gate an edit passes.
pub(crate) fn chip_editor(
    ui: &mut Ui,
    roles: &Roles,
    markup: &mut String,
    opts: ChipOptions,
    accept: &dyn Fn(&str, &str) -> bool,
) -> ChipOutput {
    let ctx = ui.ctx().clone();
    let id = opts.id;
    let before = markup.clone();
    let epoch_key = id.with("undo-epoch");
    if ctx.data(|d| d.get_temp::<u64>(epoch_key)) != Some(opts.epoch) {
        ctx.data_mut(|d| d.insert_temp(epoch_key, opts.epoch));
        if let Some(mut state) = TextEditState::load(&ctx, id) {
            state.set_undoer(Default::default());
            state.store(&ctx, id);
        }
    }
    let before_state = TextEditState::load(&ctx, id);
    let before_range = before_state.as_ref().and_then(|s| s.cursor.char_range());
    // expert: the first Backspace or Delete beside a tag selects it, the second removes it
    if opts.whole_tags
        && ui.memory(|m| m.has_focus(id))
        && let Some(range) = before_range.filter(|r| r.primary == r.secondary)
    {
        let at = range.primary.index.0;
        let tags = tag_ranges(markup);
        let tag = if pressed(ui, Key::Backspace) {
            tags.iter().find(|t| t.end == at)
        } else if pressed(ui, Key::Delete) {
            tags.iter().find(|t| t.start == at)
        } else {
            None
        };
        if let Some(tag) = tag {
            ui.input_mut(|i| {
                i.events.retain(|e| {
                    !matches!(
                        e,
                        Event::Key {
                            key: Key::Backspace | Key::Delete,
                            pressed: true,
                            modifiers,
                            ..
                        } if modifiers.is_none()
                    )
                });
            });
            let mut state = before_state.clone().unwrap_or_default();
            state.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(tag.start),
                CCursor::new(tag.end),
            )));
            state.store(&ctx, id);
        }
    }
    // the field's own fill goes under the marks, which go under the text
    let backdrop = ui.painter().add(Shape::Noop);
    let (normal, muted, size) = (roles.on_surface, roles.on_surface_variant, opts.size);
    let mut layouter = |ui: &Ui, buffer: &dyn egui::TextBuffer, wrap: f32| {
        let mut job = chip_job(buffer.as_str(), size, normal, muted);
        job.wrap.max_width = wrap;
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let mut output = super::text_input(
        egui::TextEdit::multiline(markup)
            .id(id)
            .desired_rows(opts.rows)
            .desired_width(f32::INFINITY)
            .frame(egui::Frame::new().inner_margin(Margin::symmetric(16, 12)))
            .layouter(&mut layouter),
    )
    .show(ui);
    let mut changed = output.response.changed();
    let mut refused = false;
    if changed && !accept(&before, markup) {
        // the text and the caret as they were
        markup.clone_from(&before);
        output.state.cursor.set_char_range(before_range);
        // undo goes back from the restored text, not from the refused one
        if let Some(state) = &before_state {
            output.state.set_undoer(state.undoer());
        }
        output.state.clone().store(&ctx, id);
        changed = false;
        refused = true;
        ctx.request_repaint();
    }
    // the caret never rests inside a tag
    let caret_key = id.with("caret");
    let previous: Option<(usize, usize)> = ui.data(|d| d.get_temp(caret_key));
    if let Some(range) = output.state.cursor.char_range() {
        let tags = tag_ranges(markup);
        let secondary = out_of_tags(range.secondary.index.0, previous.map(|p| p.0), &tags);
        let primary = out_of_tags(range.primary.index.0, previous.map(|p| p.1), &tags);
        if (secondary, primary) != (range.secondary.index.0, range.primary.index.0) {
            output.state.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(secondary),
                CCursor::new(primary),
            )));
            output.state.clone().store(&ctx, id);
            ctx.request_repaint();
        }
        ui.data_mut(|d| d.insert_temp(caret_key, (secondary, primary)));
    }
    let rect = output.response.rect;
    let corner = CornerRadius::same(crate::look::RADIUS.card);
    let edge = if output.response.has_focus() {
        Stroke::new(2.0, roles.primary)
    } else {
        Stroke::new(1.0, roles.outline)
    };
    let mut shapes = vec![
        Shape::rect_filled(rect, corner, roles.surface_container_lowest),
        Shape::rect_stroke(rect, corner, edge, StrokeKind::Inside),
    ];
    let origin = output.galley_pos.to_vec2();
    let clip = output.text_clip_rect;
    let marks: Vec<(usize, Rect)> = mark_rects(&output.galley)
        .into_iter()
        .map(|(n, r)| (n, r.translate(origin)))
        .filter(|(_, r)| clip.intersects(*r))
        .collect();
    let shown = output.galley.text();
    let tags = tag_bytes(shown);
    let symbols: Vec<Option<Icon>> = tags.iter().map(|r| symbol(&shown[r.clone()])).collect();
    let icon_size = symbol_room(size) + 2.0;
    let mut before = None;
    let mut over = Vec::new();
    for (n, r) in &marks {
        let corner = CornerRadius::same(6);
        shapes.push(Shape::rect_filled(
            *r,
            corner,
            roles.surface_container_highest,
        ));
        // at the start of a tag, not where it goes on in the next line
        if before != Some(*n)
            && let Some(icon) = symbols.get(*n).copied().flatten()
        {
            let at = egui::pos2(r.left() + 3.0, r.center().y);
            over.push((*n, at, icon));
        }
        before = Some(*n);
    }
    ui.painter().set(backdrop, Shape::Vec(shapes));
    // egui draws selected text, the braces too, in the selection's ink over its fill: there the
    // fill covers the braces again, and the symbols lie over it in that ink
    let selected = ui
        .memory(|m| m.has_focus(id))
        .then(|| output.state.cursor.char_range())
        .flatten()
        .map(|range| range.as_sorted_char_range())
        .filter(|range| !range.is_empty());
    let selection = crate::theme::input_selection(&crate::look::of(ui));
    let ranges = tag_ranges(shown);
    let painter = ui.painter_at(rect);
    for (n, at, icon) in over {
        let tag = &ranges[n];
        let chosen = selected
            .as_ref()
            .is_some_and(|s| s.start.0 < tag.end && tag.start < s.end.0);
        if chosen {
            for brace in [tag.start, tag.end - 1] {
                let cell = |at: usize| {
                    output
                        .galley
                        .pos_from_cursor(CCursor::new(at))
                        .translate(origin)
                };
                let (from, to) = (cell(brace), cell(brace + 1));
                let right = if to.top() == from.top() {
                    to.left()
                } else {
                    from.left() + size
                };
                let brace = Rect::from_x_y_ranges(from.left()..=right, from.y_range());
                painter
                    .with_clip_rect(clip)
                    .rect_filled(brace, 0.0, selection.bg_fill);
            }
        }
        let ink = if chosen {
            selection.stroke.color
        } else {
            muted
        };
        let (family, ch) = crate::icons::glyph(icon, false);
        let font = FontId::new(icon_size, family);
        painter.text(at, egui::Align2::LEFT_CENTER, ch, font, ink);
    }
    // a Game Freak code names itself under the pointer
    let tip = ui
        .ctx()
        .pointer_hover_pos()
        .and_then(|p| marks.iter().find(|(_, r)| r.contains(p)))
        .and_then(|(n, _)| tags.get(*n).cloned())
        .and_then(|r| gf_tip(&shown[r]));
    let mut response = output.response.response;
    if let Some(tip) = tip {
        response = response.on_hover_text_at_pointer(tip);
    }
    if let Some(label) = opts.label {
        response = response.labelled_by(label);
    }
    ChipOutput {
        response,
        changed,
        refused,
        #[cfg(test)]
        marks: marks.into_iter().map(|(_, r)| r).collect(),
        galley: (output.galley.clone(), output.galley_pos),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::text::{CCursor, CCursorRange};
    use eframe::egui::text_edit::TextEditState;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    /// The editor's text and how many edits the gate refused.
    struct Field {
        text: String,
        refused: usize,
        whole_tags: bool,
        marks: Vec<Rect>,
        galley: Option<(std::sync::Arc<Galley>, egui::Pos2)>,
    }

    fn field(text: &str, whole_tags: bool) -> Harness<'static, Field> {
        let mut h = Harness::builder()
            .with_size(egui::vec2(600.0, 300.0))
            .with_context_setup(|ctx| crate::theme::install_fonts(ctx, false))
            .build_ui_state(
                |ui, f: &mut Field| {
                    let roles =
                        crate::look::tokens(crate::look::DEFAULT_SEED, egui::Theme::Dark).roles;
                    let label = ui.label("Message");
                    let opts = ChipOptions {
                        id: editor_id("test"),
                        label: Some(label.id),
                        rows: 3,
                        whole_tags: f.whole_tags,
                        size: 16.0,
                        epoch: 0,
                    };
                    let gate = |a: &str, b: &str| {
                        f.whole_tags || citrustool_text::markup::protected_edit(a, b)
                    };
                    let mut text = f.text.clone();
                    let out = chip_editor(ui, &roles, &mut text, opts, &gate);
                    if out.refused {
                        f.refused += 1;
                    }
                    f.text = text;
                    f.marks = out.marks;
                    f.galley = Some(out.galley);
                },
                Field {
                    text: text.into(),
                    refused: 0,
                    whole_tags,
                    marks: Vec::new(),
                    galley: None,
                },
            );
        h.get_by_role(egui::accesskit::Role::MultilineTextInput)
            .click();
        h.run();
        h
    }

    fn caret(h: &Harness<'static, Field>) -> (usize, usize) {
        let range = TextEditState::load(&h.ctx, editor_id("test"))
            .and_then(|s| s.cursor.char_range())
            .unwrap();
        (range.secondary.index.0, range.primary.index.0)
    }

    fn set_caret(h: &mut Harness<'static, Field>, at: usize) {
        let id = editor_id("test");
        let mut state = TextEditState::load(&h.ctx, id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(at))));
        state.store(&h.ctx, id);
        h.run();
    }

    #[test]
    fn tags_are_character_ranges() {
        assert_eq!(tag_ranges("ä {page} b"), vec![2..8]);
        assert_eq!(tag_ranges("{{x}} {a}{b}"), vec![6..9, 9..12]);
        assert_eq!(tag_ranges("no tags"), Vec::<Range<usize>>::new());
    }

    #[test]
    fn a_caret_inside_a_tag_goes_to_the_nearer_edge_or_across() {
        let tags: [Range<usize>; 1] = [Range { start: 3, end: 10 }];
        assert_eq!(out_of_tags(4, None, &tags), 3);
        assert_eq!(out_of_tags(8, None, &tags), 10);
        // a step from an edge crosses the tag
        assert_eq!(out_of_tags(4, Some(3), &tags), 10);
        assert_eq!(out_of_tags(9, Some(10), &tags), 3);
        assert_eq!(out_of_tags(2, Some(3), &tags), 2);
        assert_eq!(out_of_tags(10, None, &tags), 10);
    }

    #[test]
    fn tags_draw_as_muted_monospace() {
        let job = chip_job("Hi {page} you", 16.0, Color32::WHITE, Color32::GRAY);
        let tags: Vec<&str> = job
            .sections
            .iter()
            .filter(|s| s.format.color == Color32::GRAY)
            .map(|s| &job.text[s.byte_range.start.0..s.byte_range.end.0])
            .collect();
        assert_eq!(tags, vec!["page"]);
        // the braces stay in the text, the symbol is drawn in their place
        assert_eq!(job.text, "Hi {page} you");
        let job = chip_job("Hi {5.8:00} you", 16.0, Color32::WHITE, Color32::GRAY);
        assert!(job.sections.iter().any(|s| {
            &job.text[s.byte_range.start.0..s.byte_range.end.0] == "{5.8:00}"
                && s.format.color == Color32::GRAY
        }));
        assert!(
            job.sections
                .iter()
                .filter(|s| s.format.color == Color32::GRAY)
                .all(|s| s.format.font_id.family == egui::FontFamily::Monospace)
        );
    }

    #[test]
    fn gf_marks_have_symbols_and_tips() {
        assert_eq!(gf_tip("{gf:0100}").as_deref(), Some("Trainer name (0100)"));
        assert_eq!(
            gf_tip("{gf:wait_clear}").as_deref(),
            Some("Wait for a button, then clear (BE01)")
        );
        assert_eq!(gf_tip("{gf:01A3:1}").as_deref(), Some("Word 01A3"));
        assert_eq!(gf_tip("{page}"), None);
        assert_eq!(gf_tip("{pua:E08E}").as_deref(), Some("\u{2642} (E08E)"));
        assert_eq!(gf_tip("{pua:E000}"), None);
        // the pointer over a mark shows its tip
        let mut h = field("Hi {gf:0100} you", false);
        let mark = h.state().marks[0];
        h.hover_at(mark.center());
        for _ in 0..30 {
            h.run();
        }
        h.get_by_label("Trainer name (0100)");
    }

    #[test]
    fn codes_render_as_marks_with_symbol() {
        for (tag, icon) in [
            ("{page}", Some(Icon::Draft)),
            ("{wait_frames:30}", Some(Icon::HourglassTop)),
            ("{color:2}", Some(Icon::Palette)),
            ("{color:65535}", Some(Icon::FormatColorReset)),
            ("{player_name}", Some(Icon::Person)),
            ("{5.8:00}", None),
            ("{gf:0100}", Some(Icon::Person)),
            ("{gf:trainer_name}", Some(Icon::Person)),
            ("{gf:BE01}", Some(Icon::Draft)),
            ("{gf:FF00:2}", Some(Icon::Palette)),
            ("{gf:01A3}", None),
            ("{pua:E07F}", None),
        ] {
            let h = field(&format!("Hi {tag} you"), false);
            assert_eq!(h.state().marks.len(), 1, "{tag}");
            let mark = h.state().marks[0];
            let symbols: Vec<(String, Rect)> = h
                .output()
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text().chars().count() == 1 => {
                        Some((t.galley.text().to_string(), s.shape.visual_bounding_rect()))
                    }
                    _ => None,
                })
                .collect();
            match icon {
                Some(icon) => {
                    let (shown, at) = &symbols[0];
                    assert_eq!(*shown, icon.code_point().to_string(), "{tag}");
                    assert!(mark.contains(at.center()), "{tag}: {at:?} in {mark:?}");
                }
                None => assert!(symbols.is_empty(), "{tag}"),
            }
            // the caret before the code stands before the symbol
            let (galley, pos) = h.state().galley.clone().unwrap();
            let caret = galley
                .pos_from_cursor(CCursor::new(3))
                .translate(pos.to_vec2());
            let at = symbols.first().map_or(mark.right(), |(_, r)| r.left());
            assert!(caret.left() <= at + 1.0, "{tag}");
            assert!(galley.text().contains(tag), "the word stays");
        }
    }

    #[test]
    fn a_selected_code_keeps_its_symbol_and_no_braces() {
        let mut h = field("Hi {color:2} you", true);
        select(&mut h, 0, 14);
        let (galley, pos) = h.state().galley.clone().unwrap();
        let light = crate::look::tokens(crate::look::DEFAULT_SEED, egui::Theme::Dark);
        let selection = crate::theme::input_selection(&light);
        let shapes = &h.output().shapes;
        // the symbol in the selection's ink, after the field's text
        let text = shapes
            .iter()
            .position(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == galley.text()))
            .unwrap();
        let symbol = Icon::Palette.code_point().to_string();
        let at = shapes
            .iter()
            .position(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == symbol))
            .unwrap();
        assert!(at > text);
        let Shape::Text(t) = &shapes[at].shape else {
            unreachable!()
        };
        assert_eq!(
            t.galley.job.sections[0].format.color,
            selection.stroke.color
        );
        // both braces are covered, between the text and the symbol
        for brace in [3, 11] {
            let left = galley
                .pos_from_cursor(CCursor::new(brace))
                .translate(pos.to_vec2());
            assert!(
                shapes[text + 1..at].iter().any(|s| matches!(
                    &s.shape,
                    Shape::Rect(r) if r.fill == selection.bg_fill
                        && r.rect.contains(left.center() + egui::vec2(2.0, 0.0))
                )),
                "{brace}"
            );
        }
        // what is copied is the game's text
        h.event(egui::Event::Copy);
        h.step();
        let copied = h
            .output()
            .platform_output
            .commands
            .iter()
            .find_map(|c| match c {
                egui::OutputCommand::CopyText(t) => Some(t.clone()),
                _ => None,
            });
        assert_eq!(copied.as_deref(), Some("Hi {color:2} y"));
    }

    #[test]
    fn the_caret_steps_over_a_tag() {
        let mut h = field("Hi {page} you", false);
        set_caret(&mut h, 5);
        assert_eq!(caret(&h), (3, 3), "nearer edge");
        set_caret(&mut h, 3);
        h.key_press(egui::Key::ArrowRight);
        h.run();
        assert_eq!(caret(&h), (9, 9), "across the tag");
        h.key_press(egui::Key::ArrowLeft);
        h.run();
        assert_eq!(caret(&h), (3, 3), "back across");
    }

    #[test]
    fn simple_backspace_and_delete_never_remove_a_tag() {
        let mut h = field("Hi {page} you", false);
        set_caret(&mut h, 9);
        for key in [egui::Key::Backspace, egui::Key::Backspace] {
            h.key_press(key);
            h.run();
        }
        set_caret(&mut h, 3);
        h.key_press(egui::Key::Delete);
        h.run();
        assert_eq!(h.state().text, "Hi {page} you");
        assert!(h.state().refused >= 2);
        let (a, b) = caret(&h);
        assert!(!(4..9).contains(&a) && !(4..9).contains(&b), "{a} {b}");
    }

    #[test]
    fn expert_backspace_selects_a_tag_then_removes_it() {
        let mut h = field("Hi {page} you", true);
        set_caret(&mut h, 9);
        h.key_press(egui::Key::Backspace);
        h.run();
        assert_eq!(h.state().text, "Hi {page} you");
        assert_eq!(caret(&h), (3, 9), "the whole tag is selected");
        h.key_press(egui::Key::Backspace);
        h.run();
        assert_eq!(h.state().text, "Hi  you");
    }

    #[test]
    fn expert_delete_selects_a_tag_then_removes_it() {
        let mut h = field("Hi {page} you", true);
        set_caret(&mut h, 3);
        h.key_press(egui::Key::Delete);
        h.run();
        assert_eq!(h.state().text, "Hi {page} you");
        let (a, b) = caret(&h);
        assert_eq!((a.min(b), a.max(b)), (3, 9));
        h.key_press(egui::Key::Delete);
        h.run();
        assert_eq!(h.state().text, "Hi  you");
        // plain text still deletes one character at a time
        h.key_press(egui::Key::Backspace);
        h.run();
        assert_eq!(h.state().text, "Hi you");
    }

    fn select(h: &mut Harness<'static, Field>, from: usize, to: usize) {
        let id = editor_id("test");
        let mut state = TextEditState::load(&h.ctx, id).unwrap_or_default();
        state.cursor.set_char_range(Some(CCursorRange::two(
            CCursor::new(from),
            CCursor::new(to),
        )));
        state.store(&h.ctx, id);
        h.run();
    }

    #[test]
    fn modified_backspace_beside_a_tag_follows_egui() {
        let mut h = field("Hi {page} you", true);
        set_caret(&mut h, 9);
        h.key_press_modifiers(egui::Modifiers::CTRL, egui::Key::Backspace);
        h.run();
        assert_ne!(caret(&h), (3, 9), "no whole-tag selection");
        assert_ne!(h.state().text, "Hi {page} you", "egui's word delete acted");
    }

    #[test]
    fn a_line_starting_with_a_tag_is_not_indented() {
        let job = chip_job("{a} x\n{b} y", 16.0, Color32::WHITE, Color32::GRAY);
        let leading = |piece: &str| {
            job.sections
                .iter()
                .find(|s| &job.text[s.byte_range.start.0..s.byte_range.end.0] == piece)
                .unwrap()
                .leading_space
        };
        assert_eq!(leading("{a}"), 0.0);
        assert_eq!(leading("{b}"), 0.0);
        let job = chip_job("x {a}", 16.0, Color32::WHITE, Color32::GRAY);
        assert!(job.sections[1].leading_space > 0.0);
    }

    #[test]
    fn a_mark_keeps_clear_of_the_next_glyph_and_sits_on_the_line() {
        let h = field("Hi {page}! you", false);
        let (galley, pos) = h.state().galley.clone().unwrap();
        let mark = h.state().marks[0];
        let row = &galley.rows[0];
        let glyph = |c: char| {
            let g = row.row.glyphs.iter().find(|g| g.chr == c).unwrap();
            pos + row.pos.to_vec2() + g.pos.to_vec2()
        };
        let bang = glyph('!');
        assert!(mark.right() + 1.0 < bang.x, "{mark:?} {bang:?}");
        // the text's baseline: the mark reaches down to it and not much below
        let baseline = glyph('H').y;
        assert!(mark.bottom() >= baseline, "{mark:?} {baseline}");
        assert!(mark.bottom() <= baseline + 5.0, "{mark:?} {baseline}");
        let line = row.rect().translate(pos.to_vec2());
        assert!(mark.top() >= line.top() && mark.bottom() <= line.bottom());
    }

    #[test]
    fn multibyte_text_before_a_tag_counts_characters() {
        let mut h = field("äö {page} ü", false);
        set_caret(&mut h, 5);
        assert_eq!(caret(&h), (3, 3));
        h.key_press(egui::Key::ArrowRight);
        h.run();
        assert_eq!(caret(&h), (9, 9));
    }

    #[test]
    fn a_click_inside_a_tag_lands_on_an_edge() {
        let mut h = field("Hi {page} you", false);
        let mark = h.state().marks[0];
        let at = mark.center() + egui::vec2(-mark.width() * 0.2, 0.0);
        h.hover_at(at);
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            h.run();
        }
        let (a, b) = caret(&h);
        assert_eq!(a, b);
        assert!([3, 9].contains(&a), "{a}");
    }

    #[test]
    fn simple_paste_over_a_tag_is_refused_and_the_caret_stays() {
        let mut h = field("Hi {page} you", false);
        select(&mut h, 1, 10);
        h.event(egui::Event::Paste("x".into()));
        h.run();
        assert_eq!(h.state().text, "Hi {page} you");
        assert!(h.state().refused >= 1);
        assert_eq!(caret(&h), (1, 10));
    }

    #[test]
    fn undo_after_a_refusal_goes_back_to_the_last_accepted_text() {
        let mut h = field("Hi {page} you", false);
        set_caret(&mut h, 13);
        h.event(egui::Event::Text("x".into()));
        h.run();
        assert_eq!(h.state().text, "Hi {page} youx");
        set_caret(&mut h, 9);
        h.key_press(egui::Key::Backspace);
        h.run();
        assert_eq!(h.state().text, "Hi {page} youx", "refused");
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        h.run();
        assert_eq!(h.state().text, "Hi {page} you");
    }
}
