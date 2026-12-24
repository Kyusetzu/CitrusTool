//! CitrusTool-Audio in the GUI: the Audio card (export and import a WAV folder), the simple view
//! of an audio file in the Files view (its items, play, a waveform, replace, save as WAV,
//! restore), and the waveform and list both views share. The expert view is in `audio_expert`.

use eframe::egui::{self, Color32, FontFamily, RichText, Sense, Stroke, Ui};

use super::editor::{Pick, action_head, card as card_frame, main_action, output_row, path_row};
use crate::audio::{AudioPane, AudioTask, EditForm, Listen, listen};
use crate::icons::Icon;
use crate::player::Player;
use crate::scheme::Roles;
use crate::state::{GuiState, Status};
use crate::theme::MEDIUM;
use crate::widgets;
use citrustool::front::audio::{
    holder_word, kind_word, length, read_only_line, replace_line, time,
};
use citrustool::front::text::count;
use citrustool_audio::project::{AudioItem, Holder, VIDEO_ONLY_READ};
use citrustool_audio::project::{Others, Placement, Target};
use citrustool_audio::score::Listing;

/// The Audio card.
pub(super) fn card(ui: &mut Ui, roles: &Roles, state: &mut GuiState) {
    let t = crate::look::of(ui);
    let idle = state.running().is_none();
    let browse_dir = state.listing.dir.clone();
    let project = state.text_project();
    let files = state
        .files
        .as_ref()
        .filter(|f| Some(&f.project) == project.as_ref())
        .map(|f| f.own_files.1);
    let mut run = false;
    let mut apply: Option<Option<Others>> = None;
    let card = &mut state.audio_card;
    card_frame(ui, roles, |ui| {
        let purpose = match files {
            Some(n) => format!(
                "Export music and sound effects as WAV files, edit or replace them in any audio program, and import the changed ones: {}.",
                count(n, "audio file", "audio files")
            ),
            None => "Export music and sound effects as WAV files, edit or replace them in any audio program, and import the changed ones.".into(),
        };
        action_head(ui, roles, "Audio", &purpose);
        let tasks = [(AudioTask::Export, "Export"), (AudioTask::Import, "Import")];
        widgets::segmented(ui, &t, &tasks, &mut card.task);
        ui.add_space(10.0);
        super::card_fields(ui, "audio-fields", |ui| match card.task {
            AudioTask::Export => {
                let (_, entered) = output_row(ui, &mut card.output, &browse_dir, false);
                run |= entered;
                ui.label("Take");
                super::editor::field_row(ui, |ui| {
                    ui.checkbox(&mut card.streams, "Music streams");
                    ui.checkbox(&mut card.effects, "Sound effects");
                });
                ui.end_row();
                let label = ui.label("Only this RomFS folder");
                ui.add(super::tall_text_input(
                    egui::TextEdit::singleline(&mut card.only_folder)
                        .hint_text("e.g. sound/stream; empty: every folder")
                        .desired_width(f32::INFINITY),
                ))
                .labelled_by(label.id);
                ui.end_row();
                super::no_label(ui);
                ui.checkbox(&mut card.only_changed, "Only files changed since unpacking");
                ui.end_row();
            }
            AudioTask::Import => {
                path_row(
                    ui,
                    "Folder",
                    &mut card.folder,
                    &browse_dir,
                    Pick::Folder,
                    "a folder made by Export",
                );
            }
        });
        ui.add_space(8.0);
        let (label, hint) = match card.task {
            AudioTask::Export => (
                "Export",
                "Write the WAV files and audio.toml (a new or empty folder)",
            ),
            AudioTask::Import => ("Check", "Show which items the changed files replace"),
        };
        let ready = card.task == AudioTask::Import || card.streams || card.effects;
        if main_action(ui, label, hint, idle && ready) {
            run = true;
        }
        ui.add_space(10.0);
        match card.task {
            AudioTask::Export => {
                if let Some((_, line)) = card
                    .exported
                    .as_ref()
                    .filter(|(p, _)| Some(p) == project.as_ref())
                {
                    ui.add(egui::Label::new(RichText::new(line).color(roles.success)).wrap());
                    ui.add(
                        egui::Label::new(
                            RichText::new("Edit a WAV (its loop is in the file), or put a .flac, .ogg or .mp3 of the same name beside it. Import converts the rate and the channels.")
                                .small()
                                .color(roles.on_surface_variant),
                        )
                        .wrap(),
                    );
                }
            }
            AudioTask::Import => {
                if let Some((_, folder, report, applied)) = card
                    .import
                    .as_ref()
                    .filter(|(p, ..)| Some(p) == project.as_ref())
                {
                    let head = if *applied {
                        format!("{} written", count(report.written.len(), "file", "files"))
                    } else {
                        format!(
                            "{} change, {} refused, {} unchanged",
                            count(report.changes.len(), "item", "items"),
                            report.refused.len(),
                            report.unchanged
                        )
                    };
                    let tone = if report.refused.is_empty() {
                        roles.success
                    } else {
                        roles.warning
                    };
                    ui.label(RichText::new(head).color(tone));
                    egui::ScrollArea::vertical()
                        .id_salt("audio-import")
                        .max_height(240.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                            for (file, item) in &report.changes {
                                ui.label(format!("{file} → {item}"));
                            }
                            for (file, why) in &report.refused {
                                ui.label(
                                    RichText::new(format!("Refused: {file}: {why}"))
                                        .color(roles.warning),
                                );
                            }
                        });
                    if !*applied && !report.changes.is_empty() && *folder == card.folder.trim() {
                        ui.add_space(6.0);
                        if let Some(choice) =
                            apply_buttons(ui, roles, idle, !report.ask_others.is_empty())
                        {
                            apply = Some(choice);
                        }
                    }
                }
            }
        }
    });
    if run {
        state.run_audio_card();
    }
    if let Some(others) = apply {
        state.audio_import(true, others);
    }
}

/// Apply, or for whole pieces of streams with several tracks one Apply per choice of what happens
/// to the other tracks; returns the choice clicked.
pub(super) fn apply_buttons(
    ui: &mut Ui,
    roles: &Roles,
    enabled: bool,
    ask: bool,
) -> Option<Option<Others>> {
    let t = crate::look::of(ui);
    if !ask {
        return ui
            .add_enabled(enabled, widgets::filled(&t, "Apply"))
            .on_hover_text("Write the changed audio into the project")
            .clicked()
            .then_some(None);
    }
    ui.add(
        egui::Label::new(
            RichText::new("A whole piece goes into a stream of several tracks: it replaces track 1. The other tracks:")
                .color(roles.on_surface_variant),
        )
        .wrap(),
    );
    let mut out = None;
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(enabled, widgets::filled(&t, "Apply, mute the others"))
            .on_hover_text("The game then plays just the new piece, however it mixes the tracks")
            .clicked()
        {
            out = Some(Some(Others::Mute));
        }
        if ui
            .add_enabled(enabled, widgets::tonal(&t, "Apply, keep the others"))
            .on_hover_text("The other tracks stay, cut or filled with silence to the new length")
            .clicked()
        {
            out = Some(Some(Others::Keep));
        }
    });
    out
}

/// Markers drawn on a waveform, in samples.
#[derive(Clone, Copy, Default)]
pub(super) struct Marks {
    pub(super) looping: Option<(usize, usize)>,
    pub(super) trim: Option<(usize, usize)>,
    pub(super) playhead: Option<usize>,
    /// Draw what is left of the playhead in primary.
    pub(super) played: bool,
}

/// Which marker a drag moves.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Marker {
    TrimStart,
    TrimEnd,
    LoopStart,
    LoopEnd,
}

/// How far the edge of a `rect` with round corners of `radius` lies inside it at `x`.
fn corner_inset(rect: egui::Rect, radius: f32, x: f32) -> f32 {
    let into = (x - rect.left()).min(rect.right() - x).clamp(0.0, radius);
    radius - (radius * radius - (radius - into).powi(2)).max(0.0).sqrt()
}

/// The part of a rounded `rect` between two x, as the points of a convex polygon.
fn slab(rect: egui::Rect, radius: f32, x: std::ops::RangeInclusive<f32>) -> Vec<egui::Pos2> {
    let (from, to) = (x.start().max(rect.left()), x.end().min(rect.right()));
    let mut xs: Vec<f32> = vec![from, to];
    for step in 0..=8 {
        let into = radius * (1.0 - (step as f32 / 8.0 * std::f32::consts::FRAC_PI_2).cos());
        xs.extend([rect.left() + into, rect.right() - into]);
    }
    xs.retain(|x| (from..=to).contains(x));
    xs.sort_by(f32::total_cmp);
    xs.dedup();
    let inset = |x: f32| corner_inset(rect, radius, x);
    let top = xs.iter().map(|&x| egui::pos2(x, rect.top() + inset(x)));
    let bottom = xs
        .iter()
        .rev()
        .map(|&x| egui::pos2(x, rect.bottom() - inset(x)));
    top.chain(bottom).collect()
}

/// Fills the part of a rounded `rect` between two x.
fn fill_slab(
    painter: &egui::Painter,
    rect: egui::Rect,
    radius: f32,
    x: std::ops::RangeInclusive<f32>,
    fill: Color32,
) {
    if x.end() - x.start() > 0.1 {
        let points = slab(rect, radius, x);
        painter.add(egui::Shape::convex_polygon(points, fill, Stroke::NONE));
    }
}

/// The loop region's tint on a waveform.
fn loop_tint(t: &crate::look::Tokens) -> Color32 {
    t.roles.audio_container.gamma_multiply(0.55)
}

/// The veil over what a trim cuts away: the surface at two thirds, so the cut part fades toward
/// the surface in both themes.
fn trim_shade(t: &crate::look::Tokens) -> Color32 {
    t.roles.surface.gamma_multiply(2.0 / 3.0)
}

/// A waveform of `len` samples drawn from `peaks` (of the part `view` shows, else of all); a
/// click returns the sample clicked. With `view`, Ctrl and the wheel zoom, the sideways wheel
/// and a drag beside the markers move it; with `form`, its trim and loop markers can be dragged.
/// `label` names it for a screen reader.
#[allow(clippy::too_many_arguments)]
pub(super) fn waveform(
    ui: &mut Ui,
    roles: &Roles,
    peaks: &[(f32, f32)],
    len: usize,
    mut view: Option<&mut (usize, usize)>,
    height: f32,
    marks: Marks,
    form: Option<&mut EditForm>,
    label: &str,
) -> (egui::Response, Option<usize>) {
    let width = ui.available_width().max(100.0);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, height), Sense::click_and_drag());
    let t = crate::look::of(ui);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, t.radius.card, t.roles.surface_container);
    // what lies on it keeps to its round corners
    let radius = f32::from(t.radius.card);
    let len = len.max(1);
    let (va, vb) = view.as_deref().copied().unwrap_or((0, len));
    let span = vb.saturating_sub(va).max(1) as f32;
    let x_of = |s: usize| rect.left() + rect.width() * ((s.min(len) as f32 - va as f32) / span);
    let s_of = |x: f32| {
        (va as f32 + ((x - rect.left()) / rect.width()).clamp(0.0, 1.0) * span).round() as usize
    };
    let clicked = response
        .clicked()
        .then(|| response.interact_pointer_pos())
        .flatten()
        .map(|pos| s_of(pos.x).min(len));
    if let Some(v) = view.as_deref_mut()
        && response.hovered()
    {
        let (zoom, sideways) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta.x));
        let pointer = response
            .hover_pos()
            .map_or(va + (vb - va) / 2, |pos| s_of(pos.x));
        if zoom != 1.0 {
            *v = crate::audio::zoom(*v, len, pointer, 1.0 / zoom);
        }
        if sideways != 0.0 {
            let by = -(sideways / rect.width() * span) as isize;
            *v = crate::audio::pan(*v, len, by);
            ui.input_mut(|i| i.smooth_scroll_delta.x = 0.0);
        }
    }
    if let Some((a, b)) = marks.looping {
        fill_slab(&painter, rect, radius, x_of(a)..=x_of(b), loop_tint(&t));
    }
    let mid = rect.center().y;
    let half = rect.height() / 2.0 - 4.0;
    painter.line_segment(
        [egui::pos2(rect.left(), mid), egui::pos2(rect.right(), mid)],
        Stroke::new(1.0, roles.outline_variant),
    );
    let n = peaks.len().max(1);
    let played_to = marks
        .played
        .then_some(marks.playhead)
        .flatten()
        .map_or(rect.left(), x_of);
    for (i, (lo, hi)) in peaks.iter().enumerate() {
        let x = rect.left() + rect.width() * (i as f32 + 0.5) / n as f32;
        let tone = if x < played_to {
            t.roles.primary
        } else {
            t.roles.outline
        };
        painter.line_segment(
            [
                egui::pos2(x, mid - hi * half),
                egui::pos2(x, mid - lo * half - 0.5),
            ],
            Stroke::new((rect.width() / n as f32).max(1.0), tone),
        );
    }
    let line = |sample: usize, width: f32, colour: Color32| {
        let x = x_of(sample);
        if rect.x_range().expand(1.0).contains(x) {
            let inset = corner_inset(rect, radius, x);
            let y = rect.top() + inset..=rect.bottom() - inset;
            painter.vline(x, y, Stroke::new(width, colour));
        }
    };
    if let Some((a, b)) = marks.trim {
        let shade = trim_shade(&t);
        fill_slab(&painter, rect, radius, rect.left()..=x_of(a), shade);
        fill_slab(&painter, rect, radius, x_of(b)..=rect.right(), shade);
        for s in [a, b] {
            line(s, 2.0, roles.mark_colours().playhead);
        }
    }
    if let Some((a, b)) = marks.looping {
        for s in [a, b] {
            line(s, 2.0, roles.mark_colours().loop_edge);
        }
    }
    if let Some(at) = marks.playhead {
        line(at, 1.5, roles.mark_colours().playhead);
    }
    if let Some(form) = form {
        let id = response.id.with("marker");
        if response.drag_started()
            && let Some(pos) = response.interact_pointer_pos()
        {
            let mut candidates = vec![
                (Marker::TrimStart, form.trim.0),
                (Marker::TrimEnd, form.trim.1),
            ];
            if form.looping {
                candidates.push((Marker::LoopStart, form.loop_range.0));
                candidates.push((Marker::LoopEnd, form.loop_range.1));
            }
            let near = candidates
                .into_iter()
                .map(|(m, s)| (m, (x_of(s) - pos.x).abs()))
                .filter(|(_, d)| *d <= 10.0)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(m, _)| m);
            ui.data_mut(|d| d.insert_temp(id, near));
        }
        let dragged: Option<Marker> = ui.data(|d| d.get_temp(id)).flatten();
        if dragged.is_none()
            && response.dragged()
            && let Some(v) = view
        {
            // beside the markers, a drag moves what is shown
            let by = -(response.drag_delta().x / rect.width() * span) as isize;
            *v = crate::audio::pan(*v, len, by);
        }
        if response.dragged()
            && let (Some(m), Some(pos)) = (dragged, response.interact_pointer_pos())
        {
            let s = s_of(pos.x);
            match m {
                Marker::TrimStart => form.trim.0 = s.min(form.trim.1.saturating_sub(1)),
                Marker::TrimEnd => form.trim.1 = s.max(form.trim.0 + 1).min(len),
                Marker::LoopStart => form.loop_range.0 = s.min(form.loop_range.1.saturating_sub(1)),
                Marker::LoopEnd => form.loop_range.1 = s.max(form.loop_range.0 + 1).min(len),
            }
        }
        if response.drag_stopped() {
            ui.data_mut(|d| d.remove::<Option<Marker>>(id));
        }
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, label));
    (response, clicked)
}

/// The archive's items, filtered; returns the item clicked.
pub(super) fn item_list(ui: &mut Ui, pane: &mut AudioPane, height: f32) -> Option<usize> {
    let open = pane.open.as_mut()?;
    let stream = open.holder == Holder::Stream;
    super::editor::field_row(ui, |ui| {
        let label = ui.label("Filter");
        ui.add(super::tall_text_input(
            egui::TextEdit::singleline(&mut open.filter)
                .hint_text("name or user")
                .desired_width(f32::INFINITY),
        ))
        .labelled_by(label.id);
    });
    let needle = open.filter.to_ascii_lowercase();
    let shown: Vec<usize> = (0..open.items.len())
        .filter(|&i| {
            needle.is_empty() || {
                let it = &open.items[i];
                it.name.to_ascii_lowercase().contains(&needle)
                    || it
                        .used_by
                        .iter()
                        .any(|u| u.to_ascii_lowercase().contains(&needle))
            }
        })
        .collect();
    let mut chosen = None;
    let t = crate::look::of(ui);
    let row_h = t.size.tree_row;
    ui.spacing_mut().item_spacing.y = 2.0;
    let step_h = row_h + ui.spacing().item_spacing.y;
    let mut area = egui::ScrollArea::vertical()
        .id_salt(("audio-items", &open.path))
        .max_height(height)
        .auto_shrink([false, true]);
    // an item chosen by key: scrolled just into view
    if open.list_focus
        && let Some(line) = shown.iter().position(|&i| i == open.selected)
    {
        area = keep_in_view(area, line, row_h, step_h, open.list_view);
    }
    let (mut focused, mut focus_given) = (false, false);
    let o = &*open;
    let out = area.show_rows(ui, row_h, shown.len(), |ui, range| {
        ui.set_max_width(ui.available_width() - crate::theme::SCROLL_GUTTER);
        for &i in &shown[range] {
            let it = &o.items[i];
            let label = format!(
                "{}, {}, {}",
                it.name,
                kind_word(stream, it.looping.is_some()),
                length(it.samples, it.rate)
            );
            let mut line = fixed_line(ui, row_h, ("audio-item", i));
            let r = widgets::dense_row(&mut line, &t, &label, None, i == o.selected);
            if o.list_focus && i == o.selected {
                r.request_focus();
                focus_given = true;
            }
            if r.has_focus() {
                focused = true;
                keep_arrows(&line, r.id);
            }
            if r.clicked() {
                chosen = Some(i);
            }
        }
    });
    open.list_view = (out.state.clamped_offset().y, out.inner_rect.height());
    if focus_given {
        open.list_focus = false;
    }
    if focused {
        let by = up_down(ui);
        let at = shown.iter().position(|&i| i == open.selected);
        if by != 0
            && let Some(at) = at
        {
            let next = (at as isize + by).clamp(0, shown.len() as isize - 1) as usize;
            if shown[next] != open.selected {
                chosen = Some(shown[next]);
                open.list_focus = true;
            }
        }
    }
    ui.label(
        RichText::new(format!(
            "{} of {}",
            shown.len(),
            count(open.items.len(), "item", "items")
        ))
        .small(),
    );
    chosen
}

/// "Decoding…" while the spectrum's worker decodes the item (the view waits for its samples
/// rather than decoding them twice), repainting until they come.
pub(super) fn decoding_line(ui: &mut Ui, roles: &Roles, pane: &AudioPane) {
    if pane.decoding() {
        ui.label(
            RichText::new("Decoding…")
                .small()
                .color(roles.on_surface_variant),
        );
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(50));
    }
}

/// `area` scrolled just far enough that line `line` (lines `step_h` apart, each `row_h` high)
/// is wholly in view, given the offset and height last drawn (`view`), in this very frame.
pub(super) fn keep_in_view(
    area: egui::ScrollArea,
    line: usize,
    row_h: f32,
    step_h: f32,
    view: (f32, f32),
) -> egui::ScrollArea {
    let top = line as f32 * step_h;
    let (offset, seen) = view;
    if top < offset {
        area.vertical_scroll_offset(top)
    } else if top + row_h > offset + seen {
        area.vertical_scroll_offset((top + row_h - seen).max(0.0))
    } else {
        area
    }
}

/// A line of a virtualised list: exactly `row_h` high, left to right, clipped to itself, its ids
/// from `salt` so they stay with the line however far the view scrolled (the focus keeps them).
pub(super) fn fixed_line(
    ui: &mut Ui,
    row_h: f32,
    salt: impl std::hash::Hash + std::fmt::Debug,
) -> Ui {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), row_h), Sense::hover());
    let mut line = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(salt)
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    line.set_clip_rect(rect.intersect(ui.clip_rect()));
    line
}

/// While `id` has the focus, the arrows walk the list instead of moving the focus.
pub(super) fn keep_arrows(ui: &Ui, id: egui::Id) {
    ui.memory_mut(|m| {
        m.set_focus_lock_filter(
            id,
            egui::EventFilter {
                horizontal_arrows: true,
                vertical_arrows: true,
                ..Default::default()
            },
        );
    });
}

/// Down (1) or Up (-1) pressed this frame, consumed; 0 for neither.
pub(super) fn up_down(ui: &mut Ui) -> isize {
    let key = |k| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k));
    if key(egui::Key::ArrowDown) {
        1
    } else if key(egui::Key::ArrowUp) {
        -1
    } else {
        0
    }
}

/// "Used by SE_A, SE_B and 3 more".
pub(super) fn used_by(item: &AudioItem) -> Option<String> {
    if item.used_by.is_empty() {
        return None;
    }
    let shown: Vec<&str> = item.used_by.iter().take(3).map(String::as_str).collect();
    let more = item.used_by.len().saturating_sub(3);
    Some(if more > 0 {
        format!("Used by {} and {more} more", shown.join(", "))
    } else {
        format!("Used by {}", shown.join(", "))
    })
}

/// The status line of a pane.
pub(super) fn status_line(ui: &mut Ui, roles: &Roles, status: &Option<Status>) {
    if let Some(result) = status {
        let (line, tone) = match result {
            Status::Info(line) => (line, roles.success),
            Status::Error(line) => (line, roles.warning),
        };
        ui.add(egui::Label::new(RichText::new(line).color(tone)).wrap());
    }
}

/// What an archive with files in loose groups that are not there can do; `cut`: none of the
/// groups is there.
pub(super) fn outside_note(files: usize, cut: bool) -> String {
    let lie = if files == 1 {
        "1 file of this archive lies"
    } else {
        &format!("{files} files of this archive lie")
    };
    let can = if cut {
        "The waves here can be played and exported, not replaced."
    } else {
        "All that is here plays and can be replaced."
    };
    format!("{lie} in loose group files that are not in this project. {can}")
}

/// What a sequence plays or a bank's instruments, line by line, in a list `height` high.
pub(super) fn listing(
    ui: &mut Ui,
    roles: &Roles,
    id: &str,
    listing: &Result<Listing, String>,
    height: f32,
) {
    let listing = match listing {
        Ok(listing) => listing,
        Err(why) => {
            ui.label(RichText::new(format!("It cannot be read: {why}")).color(roles.warning));
            return;
        }
    };
    ui.label(RichText::new(&listing.facts).color(roles.on_surface_variant));
    ui.add_space(4.0);
    let row = ui.text_style_height(&egui::TextStyle::Monospace);
    egui::ScrollArea::both()
        .id_salt(id)
        .max_height(height)
        // as high as said also where the pane around it scrolls and has little room left
        .min_scrolled_height(height)
        .auto_shrink([false, true])
        // the last row is empty: the bar for long lines lies there
        .show_rows(ui, row, listing.lines.len() + 1, |ui, rows| {
            for i in rows {
                let line = listing.lines.get(i).map_or("", String::as_str);
                ui.add(egui::Label::new(RichText::new(line).monospace()).extend());
            }
        });
}

/// A sequence or a bank in a file of its own.
pub(super) fn score_pane(ui: &mut Ui, roles: &Roles, state: &mut GuiState, path: &str) -> bool {
    let Some(pane) = state.audio_pane() else {
        return false;
    };
    let score = pane.score(path).clone();
    let height = ui.available_height() - 110.0;
    let name = path.rsplit('/').next().unwrap_or(path);
    ui.label(RichText::new(name).family(FontFamily::Name(MEDIUM.into())));
    listing(ui, roles, "audio-score", &score, height.max(120.0));
    // a bank of its own does not hold its waves
    if matches!(score, Ok(l) if !l.bank) {
        save_midi(ui, pane, path, None, false);
        status_line(ui, roles, &pane.status);
    }
    true
}

/// Save as MIDI for a sequence (with the SoundFont it plays with, where its banks are known),
/// Save as SoundFont for a bank; [`AudioPane::save_midi`] takes `path` and `name`.
pub(super) fn save_midi(
    ui: &mut Ui,
    pane: &mut AudioPane,
    path: &str,
    name: Option<&str>,
    bank: bool,
) {
    let t = crate::look::of(ui);
    let (label, hint, end) = match (bank, name) {
        (true, _) => (
            "Save as SoundFont",
            "Write its instruments and their waves as an SF2 file, for any sampler or MIDI player",
            "sf2",
        ),
        (false, Some(_)) => (
            "Save as MIDI",
            "Write its notes as a MIDI file, and the instruments it plays with as a SoundFont (SF2) beside it",
            "mid",
        ),
        (false, None) => (
            "Save as MIDI",
            "Write its notes as a MIDI file; which instruments it plays with is not in this file",
            "mid",
        ),
    };
    ui.add_space(6.0);
    let button = widgets::tonal(&t, label).icon(Icon::Download);
    if !ui.add(button).on_hover_text(hint).clicked() {
        return;
    }
    let shown = name.unwrap_or(path);
    let file = shown.rsplit(['/', ':']).next().unwrap_or(shown);
    let stem = match name {
        Some(_) => file,
        None => file.rsplit_once('.').map_or(file, |(stem, _)| stem),
    };
    if let Some(out) = rfd::FileDialog::new()
        .add_filter(end.to_uppercase(), &[end])
        .set_file_name(format!("{stem}.{end}"))
        .save_file()
    {
        pane.save_midi(path, name, &out);
    }
}

/// The height of a sequence's waveform.
const SONG: f32 = 72.0;

/// Play and Save as WAV for the sequence `name` of the open archive, and once it is worked out
/// its waveform and where it is.
pub(super) fn song(
    ui: &mut Ui,
    roles: &Roles,
    pane: &mut AudioPane,
    player: &mut Player,
    name: &str,
    threads: bool,
) {
    let t = crate::look::of(ui);
    pane.show_song(name);
    let runs = pane.step_song(player) && pane.song(name).is_some();
    let quiet = |text: String| RichText::new(text).small().color(roles.on_surface_variant);
    let song = pane.song(name);
    let at = song.and_then(|s| {
        player.playing().filter(|(key, _)| *key == s.key())?;
        player.place()
    });
    let playing = at.is_some();
    let mut seek = None;
    if let Some((song, Ok(sung))) = song.and_then(|s| Some((s, s.done()?))) {
        let now = at.or(song.cursor);
        let marks = Marks {
            looping: sung.looped,
            playhead: now,
            played: true,
            ..Marks::default()
        };
        let label = "Waveform of the sequence";
        (_, seek) = waveform(
            ui,
            roles,
            &sung.peaks,
            sung.len(),
            None,
            SONG,
            marks,
            None,
            label,
        );
        ui.add_space(4.0);
        let rate = citrustool_audio::synth::RATE;
        let mut text = format!(
            "{} of {}",
            time(now.unwrap_or(0), rate),
            time(sung.len(), rate)
        );
        if sung.looped.is_some() {
            text.push_str("; it goes round: played twice, then the second round again");
        }
        ui.add(egui::Label::new(quiet(text)).wrap());
        for note in &sung.notes {
            ui.add(egui::Label::new(quiet(note.clone())).wrap());
        }
        ui.add_space(6.0);
    }
    if let Some(Err(why)) = song.and_then(|s| s.done()) {
        ui.label(RichText::new(format!("Cannot play: {why}")).color(roles.warning));
        return;
    }
    let (mut play, mut save, mut cancel) = (false, false, false);
    ui.horizontal_wrapped(|ui| {
        if runs {
            ui.label(RichText::new("Working out how it sounds…").color(roles.on_surface_variant));
            cancel = ui.add(widgets::text(&t, "Cancel")).clicked();
            return;
        }
        play = ui
            .add(if playing {
                widgets::tonal(&t, "Pause").icon(Icon::Pause)
            } else {
                widgets::tonal(&t, "Play").icon(Icon::PlayArrow)
            })
            .on_hover_text(
                "Hear it with its instruments, close to how the console plays it; the echo a game adds is not there",
            )
            .clicked();
        save = ui
            .add(widgets::tonal(&t, "Save as WAV").icon(Icon::Download))
            .on_hover_text("Write it as it sounds as a WAV file of your choice")
            .clicked();
    });
    if let Some(at) = seek {
        pane.seek_song(at, player);
    }
    if play {
        pane.toggle_song(name, player, threads);
    }
    if cancel {
        pane.cancel_song();
    }
    if save {
        let stem = name.rsplit(['/', ':']).next().unwrap_or(name);
        if let Some(out) = rfd::FileDialog::new()
            .add_filter("WAV", &["wav"])
            .set_file_name(format!("{stem}.wav"))
            .save_file()
        {
            pane.save_song(name, &out, player, threads);
        }
    }
    if let Some(err) = &player.error {
        ui.label(RichText::new(format!("Cannot play: {err}")).color(roles.warning));
    }
    status_line(ui, roles, &pane.song(name).and_then(|s| s.status.clone()));
    if runs || playing {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(40));
    }
}

/// The simple view of an audio file in the Files view: for a file of several items their list
/// on the left; the chosen item with a large play button, its waveform and time, Replace with
/// my sound, Save as WAV and Restore original. False when it shows nothing.
pub(super) fn pane(ui: &mut Ui, roles: &Roles, state: &mut GuiState, path: &str) -> bool {
    let threads = state.model_threads;
    let Some(pane) = state.audio_pane() else {
        return false;
    };
    pane.choose(path);
    let project = pane.project.clone();
    let Some(i) = state.audio_panes.iter().position(|a| a.project == project) else {
        return false;
    };
    let pane = &mut state.audio_panes[i];
    // the simple view shows no spectrum: one still running is dropped
    pane.cancel_spectrum();
    let player = &mut state.player;
    // nor sequences
    pane.leave_song(player);
    let name = path.rsplit('/').next().unwrap_or(path).to_string();
    if let Some((_, why)) = pane.load_error.clone().filter(|(f, _)| f == path) {
        ui.label(RichText::new(&name).family(FontFamily::Name(MEDIUM.into())));
        ui.label(RichText::new(format!("This audio cannot be read: {why}")).color(roles.warning));
        return true;
    }
    let Some((holder, total)) = pane.open.as_ref().map(|o| (o.holder, o.items.len())) else {
        return true;
    };
    if holder == Holder::Video {
        let room = ui.available_height() - 2.0 * super::TOOL_CARD_MARGIN;
        let r = crate::look::of(ui).roles;
        item_area(ui, |ui| {
            super::section_card(ui, r.surface_container_lowest, |ui| {
                super::video::simple(ui, roles, pane, player, room, threads);
            });
        });
        return true;
    }
    let sequences = pane
        .open
        .as_ref()
        .and_then(|o| o.tree.as_ref())
        .map_or(0, |t| t.sequences());
    // a line that says where they are
    let sequences = (sequences > 0).then(|| {
        let what = count(sequences, "sequence plays", "sequences play");
        format!("Its {what} under Expert, Sounds.")
    });
    if total == 0 {
        let text = sequences.as_deref().unwrap_or("This file has no audio.");
        ui.label(RichText::new(text).color(roles.on_surface_variant));
        return true;
    }
    let (outside, cut) = pane
        .open
        .as_ref()
        .and_then(|o| o.tree.as_ref())
        .map_or((0, false), |t| (t.outside(), t.cut()));
    if outside > 0 {
        let t = crate::look::of(ui);
        widgets::info_card(ui, &t, &outside_note(outside, cut));
        ui.add_space(4.0);
    }
    // one wave has no list to say it above
    if let Some(text) = sequences.as_ref().filter(|_| total == 1) {
        let text = RichText::new(text).small().color(roles.on_surface_variant);
        ui.add(egui::Label::new(text).wrap());
        ui.add_space(4.0);
    }
    let r = crate::look::of(ui).roles;
    let list = |ui: &mut Ui, pane: &mut AudioPane, player: &mut Player, rows: f32| {
        ui.label(
            RichText::new(format!(
                "{}, {}",
                holder_word(holder),
                count(total, "wave", "waves")
            ))
            .color(roles.on_surface_variant),
        );
        if let Some(text) = &sequences {
            let text = RichText::new(text).small().color(roles.on_surface_variant);
            ui.add(egui::Label::new(text).wrap());
        }
        // the click shows its item in this very frame
        if let Some(i) = item_list(ui, pane, rows) {
            choose_item(pane, player, i);
        }
    };
    // the same ids (the focus, the offsets) however wide the pane is
    let [list_id, area_id, item_id] =
        ["audio-list", "audio-item-area", "audio-item"].map(egui::Id::unique);
    if total > 1 && ui.available_width() >= SIDE_BY_SIDE {
        let height = ui.available_height();
        let width = (ui.available_width() * 0.3).clamp(220.0, 320.0);
        let cards = [
            (r.surface_container_low, width),
            (r.surface_container_lowest, 0.0),
        ];
        super::columns(ui, height, cards, |ui, column| {
            if column == 0 {
                // a low window scrolls the column, so its filter and its rows are reached
                let area = (ui.available_height() < LIST_REST + 20.0 + ITEMS)
                    .then(|| egui::ScrollArea::vertical().id_salt("audio-list-column"));
                let rows = (ui.available_height() - LIST_REST - 20.0).max(ITEMS);
                super::scrolled(ui, list_id, area, |ui| list(ui, pane, player, rows));
                return;
            }
            let room = ui.available_height();
            super::scrolled(ui, area_id, None, |ui| {
                item_area(ui, |ui| {
                    super::scrolled(ui, item_id, None, |ui| {
                        simple(ui, roles, pane, player, room)
                    });
                });
            });
        });
    } else {
        let room = ui.available_height() - 2.0 * super::TOOL_CARD_MARGIN;
        super::scrolled(ui, area_id, None, |ui| {
            item_area(ui, |ui| {
                // a narrow pane has the list above the item
                if total > 1 {
                    super::scrolled(ui, list_id, None, |ui| list(ui, pane, player, 2.0 * ITEMS));
                    ui.add_space(8.0);
                }
                super::section_card(ui, r.surface_container_lowest, |ui| {
                    super::scrolled(ui, item_id, None, |ui| {
                        simple(ui, roles, pane, player, room)
                    });
                });
            });
        });
    }
    if player.playing().is_some() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(40));
    }
    true
}

/// Shows item `i`; what played of another item stops (nothing on screen would stop it).
pub(super) fn choose_item(pane: &mut AudioPane, player: &mut Player, i: usize) {
    if pane.open.as_ref().is_some_and(|o| o.selected != i) {
        player.stop();
        pane.select(i);
    }
}

/// Plays the selected item, or pauses it where it is: the next play goes on from there.
pub(super) fn toggle(pane: &mut AudioPane, player: &mut Player) {
    let Some(key) = pane.item().map(AudioItem::key) else {
        return;
    };
    match player.playing() {
        Some((k, at)) if k == key => {
            if let (Some(open), Some(at)) = (pane.open.as_mut(), at) {
                open.cursor = Some(at);
            }
            player.stop();
        }
        _ => listen(pane, player, Listen::Now),
    }
}

/// The area the item scrolls in, its scroll bar beside the content.
fn item_area(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::ScrollArea::vertical()
        .id_salt("audio-simple")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width() - crate::theme::SCROLL_GUTTER);
            add(ui);
        });
}

/// The width an item list and the simple view side by side need.
const SIDE_BY_SIDE: f32 = 560.0;
/// What a column of items keeps for its filter and its count, and the least its rows get.
pub(super) const LIST_REST: f32 = 76.0;
pub(super) const ITEMS: f32 = 2.0 * crate::look::SIZE.tree_row;

/// The edge length of the simple view's play button.
const PLAY: f32 = crate::look::SIZE.play;
/// The simple view's waveform, its least and its most height, and what is drawn around it.
const WAVE: std::ops::RangeInclusive<f32> = 96.0..=260.0;
const WAVE_REST: f32 = 300.0;

/// The chosen item of the simple view, in `room` points of height.
fn simple(ui: &mut Ui, roles: &Roles, pane: &mut AudioPane, player: &mut Player, room: f32) {
    let Some((holder, changed)) = pane.open.as_ref().map(|o| (o.holder, o.changed)) else {
        return;
    };
    let Some(item) = pane.item().cloned() else {
        return;
    };
    let stream = holder == Holder::Stream;
    ui.label(
        // one loop for the kind, the markers and the words: the item's
        RichText::new(kind_word(stream, item.looping.is_some()))
            .small()
            .color(roles.on_surface_variant),
    );
    let t = crate::look::of(ui);
    ui.add(
        egui::Label::new(RichText::new(&item.name).font(t.type_scale.headline_small.font()))
            .truncate(),
    );
    ui.add(
        egui::Label::new(RichText::new(item.facts_list()).color(roles.on_surface_variant)).wrap(),
    );
    if let Some(users) = used_by(&item) {
        ui.add(
            egui::Label::new(RichText::new(users).small().color(roles.on_surface_variant))
                .truncate(),
        )
        .on_hover_text(item.used_by.join(", "));
    }
    ui.add_space(8.0);
    let height = (room - WAVE_REST).clamp(*WAVE.start(), *WAVE.end());
    transport(ui, roles, pane, player, &item, height);
    ui.add_space(12.0);
    let read_only = only_read(pane);
    actions(ui, pane, player, &item, changed, read_only.as_deref());
    others_question(ui, roles, pane, player, &item);
    ui.add_space(8.0);
    let fits = read_only.unwrap_or_else(|| replace_line(&item, stream, pane.loop_step()));
    ui.add(egui::Label::new(RichText::new(fits).color(roles.on_surface_variant)).wrap());
    if let Some(err) = &player.error {
        ui.label(RichText::new(format!("Cannot play: {err}")).color(roles.warning));
    }
    ui.add_space(4.0);
    status_line(ui, roles, &pane.status);
}

/// The waveform on its card, and under it the play button, where it is, how long it is and its
/// loop.
fn transport(
    ui: &mut Ui,
    roles: &Roles,
    pane: &mut AudioPane,
    player: &mut Player,
    item: &AudioItem,
    height: f32,
) {
    let t = crate::look::of(ui);
    let key = item.key();
    let at = player
        .playing()
        .filter(|(k, _)| *k == key)
        .map(|(_, at)| at);
    let playing = at.is_some();
    let playhead = at.flatten();
    let cursor = pane.open.as_ref().and_then(|o| o.cursor);
    let peaks = pane.peaks().unwrap_or_default();
    decoding_line(ui, roles, pane);
    let len = pane
        .pcm()
        .map_or(item.samples as usize, |c| c.first().map_or(0, Vec::len));
    let (_, clicked) = waveform(
        ui,
        roles,
        &peaks,
        len,
        None,
        height,
        Marks {
            looping: item.looping.map(|(s, e)| (s as usize, e as usize)),
            playhead: playhead.or(cursor),
            played: true,
            ..Marks::default()
        },
        None,
        "Waveform",
    );
    ui.add_space(8.0);
    let mut toggled = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 16.0;
        toggled = widgets::play_button(ui, &t, playing, PLAY)
            .on_hover_text(if playing {
                "Pause (Space); Play goes on from here"
            } else {
                "Listen to it as the file holds it now, looping when it loops (Space)"
            })
            .clicked();
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            let now = playhead.or(cursor).unwrap_or(0);
            let large = t.type_scale.title_large.font();
            ui.label(RichText::new(time(now, item.rate)).font(large));
            let quiet = |text: String| RichText::new(text).small().color(roles.on_surface_variant);
            ui.label(quiet(time(len, item.rate)));
            if let Some((s, e)) = item.looping {
                let (s, e) = (time(s as usize, item.rate), time(e as usize, item.rate));
                ui.add(egui::Label::new(quiet(format!("Loops from {s} to {e}"))).wrap());
            }
        });
    });
    // Space plays and pauses while no control has the focus (a focused one takes its own Space)
    let free = ui.memory(|m| m.focused()).is_none();
    if free && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Space)) {
        toggled = true;
    }
    if toggled {
        toggle(pane, player);
    }
    if let Some(at) = clicked
        && let Some(at) = pane.click_at(at, player.playing().map(|(k, _)| k).as_deref())
    {
        player.seek(at);
    }
}

/// Why the open file can only be played and saved, not changed; None when it can.
pub(super) fn only_read(pane: &AudioPane) -> Option<String> {
    let open = pane.open.as_ref()?;
    if open.holder == Holder::Video {
        return Some(format!(
            "It plays and goes out for other programs; {VIDEO_ONLY_READ}."
        ));
    }
    if let Some(tree) = open.tree.as_ref().filter(|t| t.cut()) {
        return Some(outside_note(tree.outside(), true));
    }
    open.facts.as_ref().and_then(read_only_line)
}

/// Replace with my sound (off for a file that is only read: `read_only` says why), Save as WAV
/// and Restore original.
fn actions(
    ui: &mut Ui,
    pane: &mut AudioPane,
    player: &mut Player,
    item: &AudioItem,
    changed: bool,
    read_only: Option<&str>,
) {
    let t = crate::look::of(ui);
    let (mut replace, mut save, mut restore) = (false, false, false);
    ui.horizontal_wrapped(|ui| {
        replace = ui
            .add_enabled(
                read_only.is_none(),
                widgets::filled(&t, "Replace with my sound").icon(Icon::Upload),
            )
            .on_hover_text(
                "Choose a WAV, FLAC, OGG or MP3 to put in its place; the original is kept",
            )
            .on_disabled_hover_text(read_only.unwrap_or_default())
            .clicked();
        save = ui
            .add(widgets::tonal(&t, "Save as WAV").icon(Icon::Download))
            .on_hover_text(
                "Write it as the file holds it now, its loop included, as a WAV file of your choice",
            )
            .clicked();
        restore = ui
            .add_enabled(
                changed,
                widgets::text(&t, "Restore original").icon(Icon::History),
            )
            .on_hover_text("Put this file back as unpacked")
            .on_disabled_hover_text("Nothing in this file has changed yet")
            .clicked();
    });
    if replace {
        let mut dialog =
            rfd::FileDialog::new().add_filter("Audio", &citrustool_audio::decode::EXTENSIONS);
        if let Some(dir) = pane.project.parent() {
            dialog = dialog.set_directory(dir);
        }
        if let Some(file) = dialog.pick_file() {
            player.stop();
            pane.replace_with(&file);
        }
    }
    if save {
        let stem = item
            .name
            .rsplit('/')
            .next()
            .unwrap_or(&item.name)
            .to_string();
        if let Some(out) = rfd::FileDialog::new()
            .add_filter("WAV", &["wav"])
            .set_file_name(format!("{stem}.wav"))
            .save_file()
        {
            pane.save_wav(&out);
        }
    }
    if restore {
        player.stop();
        pane.restore();
    }
}

/// A file picked for the whole piece of a stream with several tracks waits here for the choice
/// of what happens to the other tracks; the simple and the expert view both ask it.
pub(super) fn others_question(
    ui: &mut Ui,
    roles: &Roles,
    pane: &mut AudioPane,
    player: &mut Player,
    item: &AudioItem,
) {
    let Some(file) = pane.open.as_ref().and_then(|o| o.pending_file.clone()) else {
        return;
    };
    let t = crate::look::of(ui);
    let mut choice: Option<Option<Others>> = None;
    ui.add_space(4.0);
    super::section_card(ui, roles.surface_container_high, |ui| {
        ui.add(
            egui::Label::new(format!(
                "{} goes into track 1 of {} tracks. The other tracks:",
                file.file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
                item.tracks.len()
            ))
            .wrap(),
        );
        ui.horizontal_wrapped(|ui| {
            if ui
                .add(widgets::filled(&t, "Mute them"))
                .on_hover_text("The game then plays just this piece")
                .clicked()
            {
                choice = Some(Some(Others::Mute));
            }
            if ui
                .add(widgets::tonal(&t, "Keep them"))
                .on_hover_text("They stay, cut or filled with silence to the new length")
                .clicked()
            {
                choice = Some(Some(Others::Keep));
            }
            if ui.add(widgets::text(&t, "Cancel")).clicked() {
                choice = Some(None);
            }
        });
    });
    if let Some(others) = choice {
        if let Some(open) = pane.open.as_mut() {
            open.pending_file = None;
        }
        if others.is_some() {
            player.stop();
            pane.import_source(
                &file,
                Placement {
                    target: Target::Whole,
                    others,
                },
            );
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::super::tests::{Fixture, fixture, harness, state_at};
    use citrustool_audio::testing::{ARCHIVE, STREAM, sample_project};

    #[test]
    fn the_trim_shade_fades_toward_the_surface() {
        use eframe::egui::{Color32, Theme};
        // a premultiplied veil over an opaque colour
        let over = |v: Color32, u: Color32| {
            let k = 1.0 - f32::from(v.a()) / 255.0;
            let m = |a: u8, b: u8| (f32::from(a) + f32::from(b) * k).round() as u8;
            Color32::from_rgb(m(v.r(), u.r()), m(v.g(), u.g()), m(v.b(), u.b()))
        };
        // the trim lines still read over what they cut away, on panes and windows, for every
        // seed
        for (name, seed) in crate::scheme::SEEDS {
            for theme in [Theme::Dark, Theme::Light] {
                let t = crate::look::tokens(seed, theme);
                let shade = super::trim_shade(&t);
                assert_eq!(shade.a(), 170);
                let line = crate::look::tokens(seed, theme)
                    .roles
                    .mark_colours()
                    .playhead;
                for pane in [
                    t.roles.surface_container_low,
                    t.roles.surface_container_high,
                ] {
                    let bg = over(shade, pane);
                    let c = crate::look::contrast(line, bg);
                    assert!(c >= 3.0, "{name} {theme:?}: {c:.2}");
                }
            }
        }
    }

    /// The fixture's project with the audio sample's files in it.
    pub(in crate::ui) fn with_audio(f: &Fixture) {
        let sample = sample_project();
        for rel in [STREAM, ARCHIVE] {
            let to = f.dir.path().join("project").join(rel);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::copy(sample.path().join(rel), to).unwrap();
        }
    }

    pub(in crate::ui) fn files_harness(
        f: &Fixture,
    ) -> egui_kittest::Harness<'static, crate::state::GuiState> {
        with_audio(f);
        let mut harness = harness(state_at(f, "project/"));
        harness.get_by_label("Files (F)").click();
        harness.run();
        harness
    }

    /// Mario Kart 7's archive: it goes on in loose files beside it, so nothing offers to change it.
    #[test]
    fn an_archive_with_loose_groups_offers_no_replacing() {
        let f = fixture();
        with_audio(&f);
        let at = f.dir.path().join("project").join(ARCHIVE);
        let mut b = std::fs::read(&at).unwrap();
        let cut = b.windows(4).rposition(|w| w == b"CSEQ").unwrap();
        b.truncate(cut);
        std::fs::write(&at, &b).unwrap();
        let mut h = harness(state_at(&f, "project/"));
        h.set_size(eframe::egui::vec2(1100.0, 1600.0));
        h.get_by_label("Files (F)").click();
        h.run();
        h.state_mut().open_files(Some(ARCHIVE.into()));
        h.run_steps(4);
        let off = |h: &egui_kittest::Harness<crate::state::GuiState>, label: &str| {
            assert!(
                h.get_by_label(label).accesskit_node().is_disabled(),
                "{label}"
            );
        };
        off(&h, "Replace with my sound");
        assert!(h.query_by_label_contains("Any WAV, FLAC, OGG").is_none());
        h.get_by_label("Expert").click();
        h.run_steps(4);
        h.get_by_label("SE_WAVE").click();
        h.run_steps(4);
        off(&h, "Replace the wave");
        h.get_by_label("Edit the wave").click();
        h.run_steps(8);
        off(&h, "Apply edits");
        off(&h, "Import file…");
    }

    #[test]
    fn a_sequence_of_its_own_shows_its_listing_and_its_bytes() {
        let f = fixture();
        let own = "0000/romfs/Sound/own.bcseq";
        with_audio(&f);
        let at = f.dir.path().join("project").join(own);
        std::fs::write(&at, citrustool_audio::testing::sample_sequence()).unwrap();
        let mut h = harness(state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("own.bcseq").click();
        h.run();
        h.get_by_label("1 track, 120 BPM, 8 commands, 2 notes");
        h.get_by_label("SE_OTHER:");
        h.get_by_label("Save as MIDI");
        // it has no expert view
        assert_eq!(
            super::super::single::mode_at(h.state(), &f.dir.path().join("project"), own),
            (citrustool::front::path::View::Score, None)
        );
        h.get_by_label("Bytes").click();
        h.run();
        assert!(h.query_by_label("SE_OTHER:").is_none());
        h.get_by_label("Listing").click();
        h.run();
        // a packed one shows as well
        let sequence = citrustool_audio::testing::sample_sequence();
        let packed = citrustool_archive::lz11::compress(&sequence);
        std::fs::write(&at, packed).unwrap();
        let project = citrustool_audio::project::AudioProject::open(&f.dir.path().join("project"));
        assert_eq!(project.unwrap().bytes(own).unwrap(), sequence);
        // a damaged one says so
        std::fs::write(&at, b"CSEQ broken").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(&at)
            .and_then(|f| f.set_modified(later))
            .unwrap();
        h.run();
        h.get_by_label_contains("It cannot be read:");
    }

    #[test]
    fn audio_files_carry_the_audio_tag_and_show_their_items() {
        let f = fixture();
        let mut harness = files_harness(&f);
        assert!(
            harness
                .state()
                .files
                .as_ref()
                .unwrap()
                .audio_files
                .contains(STREAM)
        );
        harness.get_by_label("town.bcstm").click();
        harness.run();
        harness.get_by_label("Music, loops");
        harness.get_by_label_contains("2 channels, 1 track, 32728 Hz");
        harness.get_by_label("Play").click();
        harness.run();
        assert_eq!(
            harness.state().player.playing().map(|(k, _)| k),
            Some(STREAM.to_string())
        );
        harness.get_by_label("Pause").click();
        harness.run();
        assert!(harness.state().player.playing().is_none());
    }

    #[test]
    fn the_archive_lists_its_waves_and_filters_them() {
        let f = fixture();
        let mut harness = files_harness(&f);
        harness.get_by_label("game.bcsar").click();
        harness.run();
        harness.get_by_label_contains("Sound archive, 6 waves");
        harness.get_by_label("6 of 6 items");
        harness.get_by_label_contains("SE_WAVE/000").click();
        harness.run();
        harness.get_by_label_contains("Used by SE_WAVE");
        harness.get_by_label("Filter").focus();
        harness.run();
        harness.get_by_label("Filter").type_text("bank");
        harness.run();
        harness.get_by_label("2 of 6 items");
    }

    /// Waits for the player to start and says where it plays.
    fn played_at(harness: &egui_kittest::Harness<'static, crate::state::GuiState>) -> usize {
        for _ in 0..200 {
            if let Some((_, Some(at))) = harness.state().player.playing() {
                return at;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("nothing plays");
    }

    #[test]
    fn playing_stops_when_the_file_changes_or_the_view_closes() {
        let f = fixture();
        let mut harness = files_harness(&f);
        harness.get_by_label("town.bcstm").click();
        harness.run();
        harness.get_by_label("Play").click();
        harness.run();
        played_at(&harness);
        // another file: nothing on screen could stop it
        harness.get_by_label("game.bcsar").click();
        harness.run();
        assert!(harness.state().player.playing().is_none());
        // the view closes
        harness.get_by_label("town.bcstm").click();
        harness.run();
        harness.get_by_label("Play").click();
        harness.run();
        played_at(&harness);
        harness.key_press(eframe::egui::Key::Escape);
        harness.run();
        assert!(harness.state().open.is_none());
        assert!(harness.state().player.playing().is_none());
    }

    #[test]
    fn a_click_on_the_waveform_moves_the_playhead() {
        let f = fixture();
        let mut harness = files_harness(&f);
        harness.get_by_label("town.bcstm").click();
        harness.run();
        let len = harness.state_mut().audio_panes[0].pcm().unwrap()[0].len();
        // stopped: the click says where the next play starts
        harness.get_by_label("Waveform").click();
        harness.run();
        let cursor = harness.state().audio_panes[0]
            .open
            .as_ref()
            .unwrap()
            .cursor
            .unwrap();
        assert!(cursor.abs_diff(len / 2) < len / 50, "{cursor} of {len}");
        harness.get_by_label("Play").click();
        harness.run();
        assert_eq!(played_at(&harness), cursor);
        // playing: it goes on from where the click was
        harness.state_mut().player.seek(0);
        assert_eq!(played_at(&harness), 0);
        harness.get_by_label("Waveform").click();
        harness.run();
        assert_eq!(played_at(&harness), cursor);
    }

    #[test]
    fn the_card_exports_the_music_and_checks_an_import() {
        let f = fixture();
        with_audio(&f);
        let out = f.dir.path().join("wavs");
        let mut state = state_at(&f, "project/");
        state.audio_card.output = out.display().to_string();
        state.audio_card.effects = false;
        let mut harness = harness(state);
        harness.get_by_label("Audio (A)").click();
        harness.run();
        harness.get_by_label("Sound effects");
        harness.get_all_by_label("Export").last().unwrap().click();
        harness.run();
        assert!(
            harness
                .query_all_by_label_contains("Exported 1 item of 1 file")
                .next()
                .is_some()
        );
        harness.state_mut().audio_card.folder = out.display().to_string();
        harness.get_by_label("Import").click();
        harness.run();
        harness.get_by_label("Check").click();
        harness.run();
        harness.get_by_label_contains("0 items change, 0 refused, 1 unchanged");
    }

    pub(in crate::ui) const SHOP: &str = "0000/romfs/Sound/stream/shop.bcstm";

    pub(in crate::ui) fn with_shop(f: &Fixture) {
        use citrustool_audio::testing::{cstm_bytes, tone};
        let (a, b) = (
            tone(40_000, 32_728, 300.0, 9000.0),
            tone(40_000, 32_728, 800.0, 3000.0),
        );
        let bytes = cstm_bytes(
            &[a.clone(), a, b.clone(), b],
            32_728,
            Some(&[&[0, 1], &[2, 3]]),
            Some(14_336),
        );
        let to = f.dir.path().join("project").join(SHOP);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, bytes).unwrap();
    }

    /// Switches the file view to Expert.
    pub(in crate::ui) fn expert(
        harness: &mut egui_kittest::Harness<'static, crate::state::GuiState>,
    ) {
        harness
            .get_by_role_and_label(eframe::egui::accesskit::Role::Button, "Expert")
            .click();
        harness.run();
    }

    pub(in crate::ui) fn open_town(
        f: &Fixture,
    ) -> egui_kittest::Harness<'static, crate::state::GuiState> {
        let mut harness = files_harness(f);
        harness.set_size(eframe::egui::vec2(1440.0, 900.0));
        harness.run();
        harness.get_by_label("town.bcstm").click();
        harness.run();
        harness
    }

    fn open_item(
        harness: &egui_kittest::Harness<'static, crate::state::GuiState>,
    ) -> citrustool_audio::project::AudioItem {
        harness.state().audio_panes[0].item().unwrap().clone()
    }

    /// A mono tone of 22,050 Hz without a loop, as a WAV next to the project.
    fn my_sound(f: &Fixture) -> std::path::PathBuf {
        let file = f.dir.path().join("mine.wav");
        let c = citrustool_audio::testing::tone(20_000, 22_050, 500.0, 8000.0);
        std::fs::write(&file, citrustool_audio::wav::write(22_050, &[c], None)).unwrap();
        file
    }

    #[test]
    fn simple_shows_play_waveform_and_buttons() {
        let f = fixture();
        let harness = open_town(&f);
        harness.get_by_label("Music, loops");
        harness.get_by_label("town");
        harness.get_by_role_and_label(eframe::egui::accesskit::Role::Button, "Play");
        harness.get_by_label("Waveform");
        harness.get_by_label("Replace with my sound");
        harness.get_by_label("Save as WAV");
        // nothing changed yet: there is nothing to restore
        assert!(
            harness
                .get_by_label("Restore original")
                .accesskit_node()
                .is_disabled()
        );
        harness.get_by_label_contains("made to fit the game: 32728 Hz, 2 channels");
        harness.get_by_label_contains("loop start moved onto a block of 14,336 samples");
        // the time: where it is and how long it is
        harness.get_by_label("0:00.000");
        harness.get_by_label("0:00.917");
        harness.get_by_label_contains("Loops from 0:00.438 to 0:00.917");
        // the old pane's other controls are the expert's
        for gone in ["Export", "Import", "Gain", "Track 1", "Original"] {
            assert!(harness.query_by_label(gone).is_none(), "{gone}");
        }
    }

    #[test]
    fn space_plays_and_pauses() {
        let f = fixture();
        let mut harness = open_town(&f);
        harness.key_press(eframe::egui::Key::Space);
        harness.run();
        assert_eq!(
            harness.state().player.playing().map(|(k, _)| k),
            Some(STREAM.to_string())
        );
        harness.get_by_label("Pause");
        let at = played_at(&harness);
        // playing: the playhead moves, so the view asks to be drawn again
        harness.run();
        assert!(harness.ctx.has_requested_repaint());
        harness.state_mut().player.seek(at + 5000);
        harness.key_press(eframe::egui::Key::Space);
        harness.run();
        assert!(harness.state().player.playing().is_none());
        // paused, not stopped: the position is kept, and nothing repaints meanwhile
        let cursor = harness.state().audio_panes[0].open.as_ref().unwrap().cursor;
        assert_eq!(cursor, Some(at + 5000));
        harness.run();
        assert!(!harness.ctx.has_requested_repaint());
        harness.get_by_label("Play");
        // a text field keeps its Space
        harness.get_by_label("Search files").focus();
        harness.run();
        harness.key_press(eframe::egui::Key::Space);
        harness.run();
        assert!(harness.state().player.playing().is_none());
        // Play goes on from the paused position
        harness
            .get_by_role_and_label(eframe::egui::accesskit::Role::Button, "Play")
            .click();
        harness.run();
        assert_eq!(played_at(&harness), at + 5000);
    }

    #[test]
    fn a_stream_without_a_loop_says_so_everywhere() {
        let f = fixture();
        let ch = citrustool_audio::testing::tone(30_000, 32_728, 440.0, 9000.0);
        let to = f.dir.path().join("project").join(SHOP);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(
            &to,
            citrustool_audio::testing::cstm_bytes(
                &[ch.clone(), ch],
                32_728,
                Some(&[&[0, 1]]),
                None,
            ),
        )
        .unwrap();
        let mut harness = files_harness(&f);
        harness.set_size(eframe::egui::vec2(1440.0, 900.0));
        harness.run();
        harness.get_by_label("shop.bcstm").click();
        harness.run();
        // the kind, the markers and the words read the same loop
        harness.get_by_label("Music");
        assert!(harness.query_by_label_contains("Loops from").is_none());
        harness.get_by_label_contains("It plays once");
        // and the looping one agrees as well
        harness.get_by_label("town.bcstm").click();
        harness.run();
        harness.get_by_label("Music, loops");
        harness.get_by_label_contains("Loops from");
        harness.get_by_label_contains("It loops like the original");
    }

    #[test]
    fn replace_keeps_loop_and_layout() {
        let f = fixture();
        let mut harness = open_town(&f);
        let before = open_item(&harness);
        let path = f.dir.path().join("project").join(STREAM);
        let facts =
            || citrustool_audio::inspect::stream_facts(&std::fs::read(&path).unwrap()).unwrap();
        let old = facts();
        let file = my_sound(&f);
        harness.state_mut().audio_panes[0].replace_with(&file);
        harness.run();
        harness.get_by_label_contains("Replaced town with mine.wav");
        let after = open_item(&harness);
        // the layout stays, and the loop starts on a block
        let new = facts();
        assert_eq!(new.block_size, old.block_size);
        let block = citrustool::front::audio::block_samples(&new).unwrap();
        let (start, _) = new.loop_range.expect("still looping");
        assert_eq!(start % block, 0, "loop start {start} on a block of {block}");
        assert_eq!(
            (after.rate, after.channels, &after.tracks),
            (before.rate, before.channels, &before.tracks)
        );
        assert!(after.looping.is_some(), "the loop is kept");
        assert!(
            harness.state().audio_panes[0]
                .open
                .as_ref()
                .unwrap()
                .changed
        );
        assert!(
            !harness
                .get_by_label("Restore original")
                .accesskit_node()
                .is_disabled()
        );
    }

    #[test]
    fn save_as_wav_writes_the_decoded_item() {
        let f = fixture();
        let mut harness = open_town(&f);
        let out = f.dir.path().join("saved.wav");
        let pane = &mut harness.state_mut().audio_panes[0];
        pane.save_wav(&out);
        let pcm = pane.pcm().unwrap();
        let item = pane.item().unwrap().clone();
        harness.run();
        harness.get_by_label_contains("Saved town as saved.wav");
        let saved = citrustool_audio::wav::read(&std::fs::read(&out).unwrap()).unwrap();
        assert_eq!(saved.rate, item.rate);
        let samples: Vec<Vec<i16>> = saved
            .channels
            .iter()
            .map(|c| c.iter().map(|&v| (v * 32768.0).round() as i16).collect())
            .collect();
        assert_eq!(samples, *pcm);
        assert_eq!(
            saved.looping,
            item.looping.map(|(a, b)| (a as usize, b as usize))
        );
    }

    #[test]
    fn restore_original() {
        let f = fixture();
        let mut harness = open_town(&f);
        let before = open_item(&harness);
        let file = my_sound(&f);
        harness.state_mut().audio_panes[0].replace_with(&file);
        harness.run();
        assert_ne!(open_item(&harness).samples, before.samples);
        harness.get_by_label("Restore original").click();
        harness.run();
        assert!(
            !harness.state().audio_panes[0]
                .open
                .as_ref()
                .unwrap()
                .changed
        );
        assert_eq!(open_item(&harness), before);
        assert!(
            harness
                .get_by_label("Restore original")
                .accesskit_node()
                .is_disabled()
        );
    }

    #[test]
    fn the_arrows_walk_a_long_list_and_keep_the_item_in_view() {
        use citrustool_audio::testing::{ArchiveSpec, csar_bytes, cwar_bytes, tone};
        let f = fixture();
        with_audio(&f);
        let wave = citrustool_audio::cwav::write(
            0x0201_0000,
            16_000,
            &[tone(64, 16_000, 300.0, 9000.0)],
            None,
        )
        .unwrap();
        let small = cwar_bytes(&[wave.clone(), wave.clone()]);
        let big = cwar_bytes(&vec![wave; 1000]);
        let bytes = csar_bytes(&ArchiveSpec {
            wave_archives: vec![small.clone(), small, big],
            extra_sounds: 0,
        });
        std::fs::write(f.dir.path().join("project").join(ARCHIVE), bytes).unwrap();
        let mut harness = harness(state_at(&f, "project/"));
        harness.get_by_label("Files (F)").click();
        harness.run();
        harness.set_size(eframe::egui::vec2(1440.0, 900.0));
        harness.run();
        harness.get_by_label("game.bcsar").click();
        harness.run();
        harness.get_by_label("1004 of 1004 items");
        let drawn = harness.query_all_by_label_contains("WARC_2/").count();
        assert!(drawn < 60, "{drawn} rows drawn");
        let first = harness.get_by_label_contains("BANK_A/000, ");
        first.click();
        harness.run();
        harness.get_by_label_contains("BANK_A/000, ").focus();
        harness.run();
        for _ in 0..40 {
            harness.key_press(eframe::egui::Key::ArrowDown);
            harness.run();
        }
        harness.run();
        assert_eq!(
            harness.state().audio_panes[0]
                .open
                .as_ref()
                .unwrap()
                .selected,
            40
        );
        let top = harness.get_by_label("Filter").rect().max.y;
        let bottom = harness.get_by_label("1004 of 1004 items").rect().min.y;
        let row = harness.get_by_label_contains("WARC_2/036, ");
        let r = row.rect();
        assert!(
            r.min.y >= top && r.max.y <= bottom,
            "row {r:?}, list {top}..{bottom}"
        );
        assert!(row.accesskit_node().is_focused());
        harness.key_press(eframe::egui::Key::ArrowUp);
        harness.run();
        assert_eq!(
            harness.state().audio_panes[0]
                .open
                .as_ref()
                .unwrap()
                .selected,
            39
        );
    }

    #[test]
    fn archive_lists_items_and_plays_the_chosen() {
        let f = fixture();
        let mut harness = files_harness(&f);
        harness.set_size(eframe::egui::vec2(1440.0, 900.0));
        harness.run();
        harness.get_by_label("game.bcsar").click();
        harness.run();
        // each row: name, kind, length
        let rows: Vec<String> = harness
            .query_all_by_label_contains(", Sound effect, ")
            .map(|n| n.accesskit_node().label().unwrap_or_default())
            .collect();
        assert_eq!(rows.len(), 6, "{rows:?}");
        // lengths as m:ss
        assert!(rows.iter().all(|r| r.ends_with(", 0:00")), "{rows:?}");
        harness.get_by_label(&rows[3]).click();
        harness.run();
        let chosen = open_item(&harness);
        assert!(
            rows[3].starts_with(&chosen.name),
            "{} {}",
            rows[3],
            chosen.name
        );
        harness.get_by_label("Sound effect");
        harness.get_by_label("Play").click();
        harness.run();
        assert_eq!(
            harness.state().player.playing().map(|(k, _)| k),
            Some(chosen.key())
        );
    }

    #[test]
    fn playback_stops_on_item_change() {
        let f = fixture();
        let mut harness = files_harness(&f);
        harness.set_size(eframe::egui::vec2(1440.0, 900.0));
        harness.run();
        harness.get_by_label("game.bcsar").click();
        harness.run();
        harness.get_by_label("Play").click();
        harness.run();
        assert!(harness.state().player.playing().is_some());
        let rows: Vec<String> = harness
            .query_all_by_label_contains(", Sound effect, ")
            .map(|n| n.accesskit_node().label().unwrap_or_default())
            .collect();
        harness.get_by_label(&rows[1]).click();
        harness.run();
        assert!(harness.state().player.playing().is_none());
        assert_eq!(
            harness.state().audio_panes[0]
                .open
                .as_ref()
                .unwrap()
                .selected,
            1
        );
    }

    /// Switches `h` to `theme`.
    fn in_theme(
        h: &mut egui_kittest::Harness<'static, crate::state::GuiState>,
        theme: eframe::egui::Theme,
    ) -> crate::scheme::Roles {
        h.state_mut().theme = theme.into();
        h.ctx.set_theme(theme);
        h.run();
        super::super::tests::roles_in(&h.ctx, theme)
    }

    const THEMES: [eframe::egui::Theme; 2] =
        [eframe::egui::Theme::Light, eframe::egui::Theme::Dark];

    #[test]
    fn play_button_toggles() {
        use eframe::egui::accesskit::Role;
        for theme in THEMES {
            let f = fixture();
            let mut h = open_town(&f);
            let r = in_theme(&mut h, theme);
            let play = h.get_by_role_and_label(Role::Button, "Play").rect();
            assert_eq!(play.size(), eframe::egui::vec2(64.0, 64.0), "{theme:?}");
            let drawn = super::super::tests::painted_rects(&h.output().shapes);
            assert!(drawn.contains(&(play, r.primary_container)), "{theme:?}");
            h.get_by_role_and_label(Role::Button, "Play").click();
            h.run();
            assert!(h.state().player.playing().is_some());
            h.get_by_role_and_label(Role::Button, "Pause").click();
            h.run();
            assert!(h.state().player.playing().is_none());
            h.get_by_role_and_label(Role::Button, "Play");
        }
    }

    #[test]
    fn the_played_part_is_primary_and_the_rest_outline() {
        use eframe::egui::{Shape, epaint::ClippedShape};
        for theme in THEMES {
            let f = fixture();
            let mut h = open_town(&f);
            let r = in_theme(&mut h, theme);
            h.state_mut().audio_panes[0].open.as_mut().unwrap().cursor = Some(10_000);
            h.run();
            let wave = h.get_by_label("Waveform").rect();
            let drawn = super::super::tests::painted_rects(&h.output().shapes);
            assert!(drawn.contains(&(wave, r.surface_container)), "{theme:?}");
            let lines = |shapes: &[ClippedShape], colour| {
                shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        Shape::LineSegment { points, stroke } if stroke.color == colour => {
                            Some(points[0].x)
                        }
                        _ => None,
                    })
                    .filter(|x| wave.x_range().contains(*x))
                    .collect::<Vec<_>>()
            };
            let played = lines(&h.output().shapes, r.primary);
            let rest = lines(&h.output().shapes, r.outline);
            assert!(played.len() > 20 && rest.len() > 20, "{theme:?}");
            let last = played.iter().copied().fold(f32::MIN, f32::max);
            let first = rest.iter().copied().fold(f32::MAX, f32::min);
            assert!(last < first, "{theme:?}: {last} {first}");
        }
    }

    #[test]
    fn the_waveform_reads_for_every_seed() {
        use eframe::egui::Color32;
        let over = |v: Color32, u: Color32| {
            let k = 1.0 - f32::from(v.a()) / 255.0;
            let m = |a: u8, b: u8| (f32::from(a) + f32::from(b) * k).round() as u8;
            Color32::from_rgb(m(v.r(), u.r()), m(v.g(), u.g()), m(v.b(), u.b()))
        };
        for (name, seed) in crate::scheme::SEEDS {
            for theme in THEMES {
                let t = crate::look::tokens(seed, theme);
                let ground = t.roles.surface_container;
                for bg in [ground, over(super::loop_tint(&t), ground)] {
                    for ink in [t.roles.primary, t.roles.outline] {
                        let c = crate::look::contrast(ink, bg);
                        assert!(c >= 3.0, "{name} {theme:?} {ink:?} on {bg:?}: {c:.2}");
                    }
                }
            }
        }
    }

    /// The fixture with town.bcstm or game.bcsar open in a window of `size`.
    fn in_window(
        f: &Fixture,
        file: &str,
        size: eframe::egui::Vec2,
    ) -> egui_kittest::Harness<'static, crate::state::GuiState> {
        with_audio(f);
        let mut state = state_at(f, "project/");
        state.sync_form();
        state.open_files(Some(file.into()));
        state.tick();
        let mut h = super::super::tests::harness_sized(state, 0.25, size);
        h.run_steps(6);
        h
    }

    /// Turns the wheel over the tool until `label` lies in the window, above the bottom bar.
    pub(in crate::ui) fn wheel_to(
        h: &mut egui_kittest::Harness<'static, crate::state::GuiState>,
        label: &str,
    ) {
        use eframe::egui::{Event, Modifiers, MouseWheelUnit, TouchPhase, vec2};
        let window = h.ctx.content_rect();
        for _ in 0..80 {
            let bar = h
                .get_by_label_contains("changed since unpacking")
                .rect()
                .top();
            let at = h.get_by_label(label).rect();
            let right = (at.right() - window.right()).max(0.0);
            let down = (at.bottom() - bar).max(0.0);
            if right == 0.0 && down == 0.0 {
                return;
            }
            h.hover_at(eframe::egui::pos2(window.right() - 60.0, bar - 60.0));
            h.event(Event::MouseWheel {
                unit: MouseWheelUnit::Point,
                delta: vec2(-right.min(120.0), -down.min(120.0)),
                phase: TouchPhase::Move,
                source: eframe::egui::MouseWheelSource::Wheel,
                modifiers: Modifiers::NONE,
            });
            h.run_steps(6);
        }
        panic!("{label} at {:?}", h.get_by_label(label).rect());
    }

    #[test]
    fn the_simple_view_is_reached_whole_in_a_small_window() {
        let small = eframe::egui::vec2(640.0, 420.0);
        for file in [STREAM, ARCHIVE] {
            let f = fixture();
            let mut h = in_window(&f, file, small);
            for label in ["Play", "Replace with my sound", "Restore original"] {
                wheel_to(&mut h, label);
            }
        }
    }

    #[test]
    fn the_list_filter_keeps_the_focus_when_the_window_shrinks() {
        let f = fixture();
        let mut h = in_window(&f, ARCHIVE, eframe::egui::vec2(1280.0, 800.0));
        h.get_by_label("Filter").focus();
        h.run();
        for size in [(640.0, 420.0), (1000.0, 600.0), (1280.0, 800.0)] {
            h.set_size(size.into());
            h.run_steps(6);
            let field = h.get_by_label("Filter");
            assert!(field.accesskit_node().is_focused(), "{size:?}");
        }
    }

    #[test]
    fn the_simple_audio_keeps_focus_and_offset_past_the_stacking_width() {
        use citrustool_audio::testing::{ArchiveSpec, csar_bytes, cwar_bytes, tone};
        let f = fixture();
        with_audio(&f);
        let wave = citrustool_audio::cwav::write(
            0x0201_0000,
            16_000,
            &[tone(64, 16_000, 300.0, 9000.0)],
            None,
        )
        .unwrap();
        let small = cwar_bytes(&[wave.clone(), wave.clone()]);
        let big = cwar_bytes(&vec![wave; 200]);
        let bytes = csar_bytes(&ArchiveSpec {
            wave_archives: vec![small.clone(), small, big],
            extra_sounds: 0,
        });
        std::fs::write(f.dir.path().join("project").join(ARCHIVE), bytes).unwrap();
        let mut state = state_at(&f, "project/");
        state.sync_form();
        state.open_files(Some(ARCHIVE.into()));
        state.tick();
        let mut h = super::super::tests::harness_sized(state, 0.25, (1280.0, 800.0).into());
        h.run_steps(6);
        let at = h.get_by_label_contains("BANK_A/000, ").rect().center();
        h.hover_at(at);
        h.event(eframe::egui::Event::MouseWheel {
            unit: eframe::egui::MouseWheelUnit::Point,
            delta: eframe::egui::vec2(0.0, -1500.0),
            phase: eframe::egui::TouchPhase::Move,
            source: eframe::egui::MouseWheelSource::Wheel,
            modifiers: eframe::egui::Modifiers::NONE,
        });
        h.run_steps(8);
        let offset = |h: &egui_kittest::Harness<'static, crate::state::GuiState>| {
            h.state().audio_panes[0].open.as_ref().unwrap().list_view.0
        };
        let scrolled = offset(&h);
        assert!(scrolled > 1000.0, "{scrolled}");
        h.get_by_label("Save as WAV").focus();
        h.run();
        for size in [(640.0, 420.0), (1280.0, 800.0)] {
            h.set_size(size.into());
            h.run_steps(6);
            let button = h.get_by_label("Save as WAV");
            assert!(button.accesskit_node().is_focused(), "{size:?}");
            assert_eq!(offset(&h), scrolled, "{size:?}");
        }
    }

    #[test]
    fn the_scroll_bars_lie_beside_the_content() {
        let f = fixture();
        let h = in_window(&f, STREAM, eframe::egui::vec2(640.0, 420.0));
        let wave = h.get_by_label("Waveform").rect();
        let card = super::super::tests::painted_rects(&h.output().shapes)
            .into_iter()
            .filter(|(r, c)| c.a() == 255 && r.contains_rect(wave) && *r != wave)
            .min_by(|a, b| a.0.area().total_cmp(&b.0.area()))
            .unwrap()
            .0;
        let pane = super::super::tests::painted_rects(&h.output().shapes)
            .into_iter()
            .filter(|(r, c)| {
                c.a() == 255 && r.contains(wave.center_top()) && r.width() > card.width()
            })
            .min_by(|a, b| a.0.area().total_cmp(&b.0.area()))
            .unwrap()
            .0;
        let (left, right) = (card.left() - pane.left(), pane.right() - card.right());
        assert!(
            right >= left + crate::theme::SCROLL_GUTTER - 0.5,
            "{left} {right}"
        );
    }

    #[test]
    fn what_lies_on_a_waveform_keeps_to_its_corners() {
        use eframe::egui::{Rect, pos2, vec2};
        let rect = Rect::from_min_size(pos2(10.0, 20.0), vec2(200.0, 100.0));
        let inside = |p: eframe::egui::Pos2| {
            let c = pos2(
                p.x.clamp(rect.left() + 16.0, rect.right() - 16.0),
                p.y.clamp(rect.top() + 16.0, rect.bottom() - 16.0),
            );
            (p - c).length() <= 16.1
        };
        for (a, b) in [(10.0, 60.0), (14.0, 206.0), (100.0, 210.0), (10.0, 210.0)] {
            let points = super::slab(rect, 16.0, a..=b);
            assert!(points.len() >= 4);
            for p in points {
                assert!(inside(p), "{a} {b} {p:?}");
            }
        }
        let f = fixture();
        let mut h = open_town(&f);
        expert(&mut h);
        let wave = h.get_by_label("Waveform with the edits, left").rect();
        let ends: Vec<_> = h
            .output()
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                eframe::egui::Shape::LineSegment { points, .. }
                    if wave.y_range().contains(points[0].y)
                        && points[0].x == points[1].x
                        && (points[0].x - wave.left()).abs() < 1.0 =>
                {
                    Some(points[0].y)
                }
                _ => None,
            })
            .filter(|y| *y < wave.center().y)
            .collect();
        assert!(!ends.is_empty(), "the trim start");
        assert!(
            ends.iter().all(|y| *y >= wave.top() + 12.0),
            "{ends:?} {wave:?}"
        );
    }

    #[test]
    fn the_items_are_dense_rows() {
        let f = fixture();
        let mut h = in_window(&f, ARCHIVE, eframe::egui::vec2(1280.0, 800.0));
        let r = in_theme(&mut h, eframe::egui::Theme::Light);
        let row = h.get_by_label_contains("BANK_A/000, ").rect();
        assert_eq!(row.height(), crate::look::SIZE.tree_row);
        let drawn = super::super::tests::painted_rects(&h.output().shapes);
        assert!(drawn.contains(&(row, r.secondary_container)));
    }

    #[test]
    fn the_audio_card_stays_in_a_small_window() {
        let f = fixture();
        with_audio(&f);
        let size = eframe::egui::vec2(640.0, 420.0);
        let mut h = super::super::tests::harness_sized(state_at(&f, "project/"), 0.25, size);
        h.state_mut()
            .choose_action(citrustool::front::actions::QuickAction::Audio);
        h.run_steps(8);
        for label in ["Sound effects", "Only files changed since unpacking"] {
            h.get_by_label(label).scroll_to_me();
            h.run_steps(8);
            let at = h.get_by_label(label).rect();
            assert!(
                at.right() <= size.x - 24.0 && at.bottom() <= 344.0,
                "{label} {at:?}"
            );
        }
    }

    pub(in crate::ui) const WAVE: &str = "0000/romfs/Sound/click.bcwav";

    /// A single wave, without an archive around it.
    pub(in crate::ui) fn with_wave(f: &Fixture) {
        let wave = citrustool_audio::cwav::write(
            0x0201_0000,
            16_000,
            &[citrustool_audio::testing::tone(
                9_000, 16_000, 300.0, 9000.0,
            )],
            None,
        )
        .unwrap();
        let to = f.dir.path().join("project").join(WAVE);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, wave).unwrap();
    }

    /// `file` open in the Files view of a GPU harness.
    pub(in crate::ui) fn gpu_file(
        f: &Fixture,
        file: &str,
        (theme, seed, size): (eframe::egui::Theme, usize, eframe::egui::Vec2),
    ) -> egui_kittest::Harness<'static, crate::state::GuiState> {
        let mut state = state_at(f, "project/");
        state.sync_form();
        state.open_files(Some(file.into()));
        state.tick();
        let mut h = super::super::tests::gpu_sized(state, theme, seed, size);
        h.run_steps(6);
        h
    }

    /// The simple view of a stream, a single wave and a sound archive, and the Audio card, in
    /// every look, to `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_simple_audio_views() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        with_audio(&f);
        with_wave(&f);
        citrustool_audio::testing::add_videos(&f.dir.path().join("project"));
        for (look, theme, seed, size) in super::super::tests::looks() {
            for (file, png) in [
                (STREAM, "stream"),
                (WAVE, "loose-wave"),
                (ARCHIVE, "archive"),
                (citrustool_audio::testing::VIDEO, "video"),
            ] {
                let mut h = gpu_file(&f, file, (theme, seed, size));
                h.state_mut().audio_panes[0].open.as_mut().unwrap().cursor = Some(5_000);
                h.run_steps(3);
                h.render()
                    .unwrap()
                    .save(dir.join(format!("{look}audio-{png}.png")))
                    .unwrap();
            }
            let mut h = super::super::tests::gpu_sized(state_at(&f, "project/"), theme, seed, size);
            h.state_mut()
                .choose_action(citrustool::front::actions::QuickAction::Audio);
            h.run_steps(4);
            h.render()
                .unwrap()
                .save(dir.join(format!("{look}audio-card.png")))
                .unwrap();
        }
    }
}
