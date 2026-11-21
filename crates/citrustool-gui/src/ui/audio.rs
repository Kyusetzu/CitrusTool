//! CitrusTool-Audio in the GUI: the Audio card (export and import a WAV folder), the simple view
//! of an audio file in the Files view (its items, play, a waveform, replace, save as WAV,
//! restore), and the waveform and list both views share. The expert view is in `audio_expert`.

use eframe::egui::{self, Color32, FontFamily, RichText, Sense, Stroke, Ui};

use super::editor::{Pick, action_head, card as card_frame, output_row, path_row, primary_button};
use super::{filled, outlined, segmented};
use crate::audio::{AudioPane, AudioTask, EditForm, Listen, listen};
use crate::player::Player;
use crate::state::{GuiState, Status};
use crate::theme::{MEDIUM, Palette};
use citrustool::front::audio::{holder_word, kind_word, length, replace_line, time};
use citrustool::front::text::count;
use citrustool_audio::project::{AudioItem, Holder};
use citrustool_audio::project::{Others, Placement, Target};

/// The Audio card.
pub(super) fn card(ui: &mut Ui, p: &Palette, state: &mut GuiState) {
    let idle = state.running().is_none();
    let browse_dir = state.listing.dir.clone();
    let project = state.text_project();
    let files = state
        .files
        .as_ref()
        .filter(|f| Some(&f.project) == project.as_ref())
        .map(|f| f.own_files(&f.audio_files));
    let mut run = false;
    let mut apply: Option<Option<Others>> = None;
    let card = &mut state.audio_card;
    card_frame(ui, p, |ui| {
        let purpose = match files {
            Some(n) => format!(
                "Export music and sound effects as WAV files, edit or replace them in any audio program, and import the changed ones: {}.",
                count(n, "audio file", "audio files")
            ),
            None => "Export music and sound effects as WAV files, edit or replace them in any audio program, and import the changed ones.".into(),
        };
        action_head(ui, p, "Audio", &purpose);
        let tasks = [(AudioTask::Export, "Export"), (AudioTask::Import, "Import")];
        if let Some(task) = segmented(ui, p, &tasks, Some(card.task)) {
            card.task = task;
        }
        ui.add_space(10.0);
        egui::Grid::new("audio-fields")
            .num_columns(2)
            .spacing([16.0, 10.0])
            .show(ui, |ui| match card.task {
                AudioTask::Export => {
                    let (_, entered) = output_row(ui, p, &mut card.output, &browse_dir, false);
                    run |= entered;
                    ui.label("Take");
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut card.streams, "Music streams");
                        ui.checkbox(&mut card.effects, "Sound effects");
                    });
                    ui.end_row();
                    let label = ui.label("Only this RomFS folder");
                    ui.add(super::text_input(
                        egui::TextEdit::singleline(&mut card.only_folder)
                            .hint_text("e.g. sound/stream; empty: every folder")
                            .desired_width(f32::INFINITY),
                    ))
                    .labelled_by(label.id);
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(&mut card.only_changed, "Only files changed since unpacking");
                    ui.end_row();
                }
                AudioTask::Import => {
                    path_row(
                        ui,
                        p,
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
        if primary_button(ui, p, label, hint, idle && ready) {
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
                    ui.add(egui::Label::new(RichText::new(line).color(p.ok)).wrap());
                    ui.add(
                        egui::Label::new(
                            RichText::new("Edit a WAV (its loop is in the file), or put a .flac, .ogg or .mp3 of the same name beside it. Import converts the rate and the channels.")
                                .small()
                                .color(p.on_surface_variant),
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
                        p.ok
                    } else {
                        p.warn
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
                                    RichText::new(format!("Refused: {file}: {why}")).color(p.warn),
                                );
                            }
                        });
                    if !*applied && !report.changes.is_empty() && *folder == card.folder.trim() {
                        ui.add_space(6.0);
                        if let Some(choice) =
                            apply_buttons(ui, p, idle, !report.ask_others.is_empty())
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
    p: &Palette,
    enabled: bool,
    ask: bool,
) -> Option<Option<Others>> {
    if !ask {
        return ui
            .add_enabled(enabled, filled(p, "Apply"))
            .on_hover_text("Write the changed audio into the project")
            .clicked()
            .then_some(None);
    }
    ui.add(
        egui::Label::new(
            RichText::new("A whole piece goes into a stream of several tracks: it replaces track 1. The other tracks:")
                .color(p.on_surface_variant),
        )
        .wrap(),
    );
    let mut out = None;
    ui.horizontal(|ui| {
        if ui
            .add_enabled(enabled, filled(p, "Apply, mute the others"))
            .on_hover_text("The game then plays just the new piece, however it mixes the tracks")
            .clicked()
        {
            out = Some(Some(Others::Mute));
        }
        if ui
            .add_enabled(enabled, outlined(p, "Apply, keep the others"))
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
    /// Draw what is left of the playhead brighter than the rest.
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

/// The veil over what a trim cuts away: it darkens in dark and fades toward the ground in
/// light, where a black veil would sink the waveform's ink into a mid grey.
fn trim_shade(theme: egui::Theme) -> Color32 {
    match theme {
        egui::Theme::Dark => Color32::from_black_alpha(110),
        egui::Theme::Light => {
            let g = crate::look::Look::LIGHT.ground;
            Color32::from_rgba_unmultiplied(g.r(), g.g(), g.b(), 170)
        }
    }
}

/// A waveform of `len` samples drawn from `peaks` (of the part `view` shows, else of all); a
/// click returns the sample clicked. With `view`, Ctrl and the wheel zoom, the sideways wheel
/// and a drag beside the markers move it; with `form`, its trim and loop markers can be dragged.
/// `label` names it for a screen reader.
#[allow(clippy::too_many_arguments)]
pub(super) fn waveform(
    ui: &mut Ui,
    p: &Palette,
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
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, egui::CornerRadius::same(8), p.container_lowest);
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
        let r = egui::Rect::from_x_y_ranges(x_of(a)..=x_of(b), rect.y_range());
        painter.rect_filled(r, 0.0, p.audio_tag.gamma_multiply(0.55));
    }
    let mid = rect.center().y;
    let half = rect.height() / 2.0 - 4.0;
    painter.line_segment(
        [egui::pos2(rect.left(), mid), egui::pos2(rect.right(), mid)],
        Stroke::new(1.0, p.outline_variant),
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
            p.on_surface
        } else {
            p.on_surface_variant
        };
        painter.line_segment(
            [
                egui::pos2(x, mid - hi * half),
                egui::pos2(x, mid - lo * half - 0.5),
            ],
            Stroke::new((rect.width() / n as f32).max(1.0), tone),
        );
    }
    if let Some((a, b)) = marks.trim {
        let shade = trim_shade(ui.ctx().theme());
        painter.rect_filled(
            egui::Rect::from_x_y_ranges(rect.left()..=x_of(a), rect.y_range()),
            0.0,
            shade,
        );
        painter.rect_filled(
            egui::Rect::from_x_y_ranges(x_of(b)..=rect.right(), rect.y_range()),
            0.0,
            shade,
        );
        for s in [a, b] {
            painter.line_segment(
                [
                    egui::pos2(x_of(s), rect.top()),
                    egui::pos2(x_of(s), rect.bottom()),
                ],
                Stroke::new(2.0, p.mark_colours().playhead),
            );
        }
    }
    if let Some((a, b)) = marks.looping {
        for s in [a, b] {
            painter.line_segment(
                [
                    egui::pos2(x_of(s), rect.top()),
                    egui::pos2(x_of(s), rect.bottom()),
                ],
                Stroke::new(2.0, p.mark_colours().loop_edge),
            );
        }
    }
    if let Some(at) = marks.playhead {
        painter.line_segment(
            [
                egui::pos2(x_of(at), rect.top()),
                egui::pos2(x_of(at), rect.bottom()),
            ],
            Stroke::new(1.5, p.mark_colours().playhead),
        );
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
    ui.horizontal(|ui| {
        let label = ui.label("Filter");
        ui.add(super::text_input(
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
    let row_h = line_height(ui);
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
        for &i in &shown[range] {
            let it = &o.items[i];
            let label = format!(
                "{}, {}, {}",
                it.name,
                kind_word(stream, it.looping.is_some()),
                length(it.samples, it.rate)
            );
            let mut line = fixed_line(ui, row_h, ("audio-item", i));
            let r = line.add(egui::Button::selectable(i == o.selected, label).truncate());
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
pub(super) fn decoding_line(ui: &mut Ui, p: &Palette, pane: &AudioPane) {
    if pane.decoding() {
        ui.label(
            RichText::new("Decoding…")
                .small()
                .color(p.on_surface_variant),
        );
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(50));
    }
}

/// The height of every line of a virtualised list: the controls' height or the button text's,
/// whichever is taller, so the drawn range and the scroll offsets stay true.
pub(super) fn line_height(ui: &Ui) -> f32 {
    ui.spacing()
        .interact_size
        .y
        .max(ui.text_style_height(&egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.y)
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
pub(super) fn status_line(ui: &mut Ui, p: &Palette, status: &Option<Status>) {
    if let Some(result) = status {
        let (line, tone) = match result {
            Status::Info(line) => (line, p.ok),
            Status::Error(line) => (line, p.warn),
        };
        ui.add(egui::Label::new(RichText::new(line).color(tone)).wrap());
    }
}

/// The simple view of an audio file in the Files view: for a file of several items their list
/// on the left; the chosen item with a large play button, its waveform and time, Replace with
/// my sound, Save as WAV and Restore original. False when it shows nothing.
pub(super) fn pane(ui: &mut Ui, p: &Palette, state: &mut GuiState, path: &str) -> bool {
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
    let name = path.rsplit('/').next().unwrap_or(path).to_string();
    if let Some((_, why)) = pane.load_error.clone().filter(|(f, _)| f == path) {
        ui.label(RichText::new(&name).family(FontFamily::Name(MEDIUM.into())));
        ui.label(RichText::new(format!("This audio cannot be read: {why}")).color(p.warn));
        return true;
    }
    let Some((holder, total)) = pane.open.as_ref().map(|o| (o.holder, o.items.len())) else {
        return true;
    };
    if total == 0 {
        ui.label(RichText::new("This file has no audio.").color(p.on_surface_variant));
        return true;
    }
    if total > 1 {
        let width = (ui.available_width() * 0.3).clamp(200.0, 300.0);
        let height = ui.available_height();
        let mut chosen = None;
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(width, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.label(
                        RichText::new(format!(
                            "{}, {}",
                            holder_word(holder),
                            count(total, "wave", "waves")
                        ))
                        .color(p.on_surface_variant),
                    );
                    ui.add_space(4.0);
                    chosen = item_list(ui, pane, (height - 80.0).max(120.0));
                },
            );
            // the click shows its item in this very frame
            if let Some(i) = chosen {
                choose_item(pane, player, i);
            }
            super::rule(ui);
            ui.vertical(|ui| simple(ui, p, pane, player));
        });
    } else {
        simple(ui, p, pane, player);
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

/// The large round play and pause button.
fn play_button(ui: &mut Ui, p: &Palette, playing: bool) -> egui::Response {
    round_play(ui, p, playing, 72.0).on_hover_text(if playing {
        "Pause (Space); Play goes on from here"
    } else {
        "Listen to it as the file holds it now, looping when it loops (Space)"
    })
}

/// A round play and pause button `size` points across, named Play or Pause.
pub(super) fn round_play(ui: &mut Ui, p: &Palette, playing: bool, size: f32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(size, size), Sense::click());
    let label = if playing { "Pause" } else { "Play" };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    let painter = ui.painter();
    let c = rect.center();
    // drawn for 72 points, scaled
    let k = size / 72.0;
    painter.circle_filled(c, size / 2.0, p.primary);
    let pressed = response.is_pointer_button_down_on();
    if let Some(layer) = super::state_layer(p.on_primary, response.hovered(), pressed) {
        painter.circle_filled(c, size / 2.0, layer);
    }
    if response.has_focus() {
        painter.circle_stroke(c, size / 2.0 + 3.0, Stroke::new(2.0, p.on_surface));
    }
    if playing {
        for dx in [-5.0, 5.0] {
            painter.rect_filled(
                egui::Rect::from_center_size(
                    c + egui::vec2(dx * k, 0.0),
                    egui::vec2(6.0 * k, 22.0 * k),
                ),
                egui::CornerRadius::same(1),
                p.on_primary,
            );
        }
    } else {
        painter.add(egui::Shape::convex_polygon(
            vec![
                c + egui::vec2(-7.0, -12.0) * k,
                c + egui::vec2(12.0, 0.0) * k,
                c + egui::vec2(-7.0, 12.0) * k,
            ],
            p.on_primary,
            Stroke::NONE,
        ));
    }
    response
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

/// The chosen item of the simple view.
fn simple(ui: &mut Ui, p: &Palette, pane: &mut AudioPane, player: &mut Player) {
    let Some((holder, changed)) = pane.open.as_ref().map(|o| (o.holder, o.changed)) else {
        return;
    };
    let Some(item) = pane.item().cloned() else {
        return;
    };
    let stream = holder == Holder::Stream;
    // a column as wide as the mockup's, however wide the window
    let width = ui.available_width().min(760.0);
    ui.allocate_ui_with_layout(
        egui::vec2(width, 0.0),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.set_max_width(width);
            simple_column(ui, p, pane, player, &item, stream, changed);
        },
    );
}

/// [`simple`]'s column.
fn simple_column(
    ui: &mut Ui,
    p: &Palette,
    pane: &mut AudioPane,
    player: &mut Player,
    item: &AudioItem,
    stream: bool,
    changed: bool,
) {
    ui.add_space(8.0);
    ui.label(
        // one loop for the kind, the markers and the words: the item's
        RichText::new(kind_word(stream, item.looping.is_some()))
            .small()
            .color(p.on_surface_variant),
    );
    ui.add(
        egui::Label::new(
            RichText::new(&item.name)
                .family(FontFamily::Name(MEDIUM.into()))
                .size(30.0),
        )
        .truncate(),
    );
    ui.label(RichText::new(item.facts_list()).color(p.on_surface_variant));
    if let Some(users) = used_by(item) {
        ui.add(
            egui::Label::new(RichText::new(users).small().color(p.on_surface_variant)).truncate(),
        )
        .on_hover_text(item.used_by.join(", "));
    }
    ui.add_space(16.0);
    let key = item.key();
    let at = player
        .playing()
        .filter(|(k, _)| *k == key)
        .map(|(_, at)| at);
    let playing = at.is_some();
    let playhead = at.flatten();
    let cursor = pane.open.as_ref().and_then(|o| o.cursor);
    let peaks = pane.peaks().unwrap_or_default();
    decoding_line(ui, p, pane);
    let len = pane
        .pcm()
        .map_or(item.samples as usize, |c| c.first().map_or(0, Vec::len));
    let mut toggled = false;
    let mut clicked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 18.0;
        toggled = play_button(ui, p, playing).clicked();
        ui.vertical(|ui| {
            let (_, c) = waveform(
                ui,
                p,
                &peaks,
                len,
                None,
                64.0,
                Marks {
                    looping: item.looping.map(|(s, e)| (s as usize, e as usize)),
                    playhead: playhead.or(cursor),
                    played: true,
                    ..Marks::default()
                },
                None,
                "Waveform",
            );
            clicked = c;
            let now = playhead.or(cursor).unwrap_or(0);
            ui.horizontal(|ui| {
                let mono = |t: String| RichText::new(t).monospace().color(p.on_surface_variant);
                ui.label(mono(time(now, item.rate)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(mono(time(len, item.rate)));
                    if let Some((s, e)) = item.looping {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!(
                                    "Loops from {} to {}",
                                    time(s as usize, item.rate),
                                    time(e as usize, item.rate)
                                ))
                                .small()
                                .color(p.on_surface_variant),
                            )
                            .truncate(),
                        );
                    }
                });
            });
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
    ui.add_space(20.0);
    let (mut replace, mut save) = (false, false);
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width().min(420.0), 0.0),
        egui::Layout::top_down_justified(egui::Align::Min),
        |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            replace = ui
                .add(filled(p, "Replace with my sound").min_size(egui::vec2(0.0, 44.0)))
                .on_hover_text("Choose a WAV, FLAC, OGG or MP3 to put in its place; the original is kept")
                .clicked();
            save = ui
                .add(outlined(p, "Save as WAV").min_size(egui::vec2(0.0, 40.0)))
                .on_hover_text("Write it as the file holds it now, its loop included, as a WAV file of your choice")
                .clicked();
        },
    );
    ui.add_space(4.0);
    others_question(ui, p, pane, player, item);
    ui.add_space(8.0);
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width().min(560.0), 0.0),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(replace_line(item, stream, pane.block_samples()))
                        .color(p.on_surface_variant),
                )
                .wrap(),
            );
        },
    );
    ui.add_space(8.0);
    let restore = ui
        .add_enabled(changed, outlined(p, "Restore original"))
        .on_hover_text("Put this file back as unpacked")
        .on_disabled_hover_text("Nothing in this file has changed yet")
        .clicked();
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
    if let Some(err) = &player.error {
        ui.label(RichText::new(format!("Cannot play: {err}")).color(p.warn));
    }
    ui.add_space(4.0);
    status_line(ui, p, &pane.status);
}

/// A file picked for the whole piece of a stream with several tracks waits here for the choice
/// of what happens to the other tracks; the simple and the expert view both ask it.
pub(super) fn others_question(
    ui: &mut Ui,
    p: &Palette,
    pane: &mut AudioPane,
    player: &mut Player,
    item: &AudioItem,
) {
    let Some(file) = pane.open.as_ref().and_then(|o| o.pending_file.clone()) else {
        return;
    };
    let mut choice: Option<Option<Others>> = None;
    egui::Frame::new()
        .fill(p.container)
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(format!(
                    "{} goes into track 1 of {} tracks. The other tracks:",
                    file.file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
                    item.tracks.len()
                ))
                .wrap(),
            );
            ui.horizontal(|ui| {
                if ui
                    .add(filled(p, "Mute them"))
                    .on_hover_text("The game then plays just this piece")
                    .clicked()
                {
                    choice = Some(Some(Others::Mute));
                }
                if ui
                    .add(outlined(p, "Keep them"))
                    .on_hover_text("They stay, cut or filled with silence to the new length")
                    .clicked()
                {
                    choice = Some(Some(Others::Keep));
                }
                if ui.add(outlined(p, "Cancel")).clicked() {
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
    fn the_trim_shade_darkens_in_dark_and_fades_in_light() {
        use eframe::egui::{Color32, Theme};
        assert_eq!(
            super::trim_shade(Theme::Dark),
            Color32::from_black_alpha(110)
        );
        assert!(
            super::trim_shade(Theme::Light).r() > 128,
            "light fades, not darkens"
        );
        // a premultiplied veil over an opaque colour
        let over = |v: Color32, u: Color32| {
            let k = 1.0 - f32::from(v.a()) / 255.0;
            let m = |a: u8, b: u8| (f32::from(a) + f32::from(b) * k).round() as u8;
            Color32::from_rgb(m(v.r(), u.r()), m(v.g(), u.g()), m(v.b(), u.b()))
        };
        // the trim lines still read over what they cut away, on either glass
        for theme in [Theme::Dark, Theme::Light] {
            let t = crate::look::Look::of(theme);
            let line = crate::theme::palette(theme).mark_colours().playhead;
            for glass in [t.glass, t.window_glass] {
                let bg = over(super::trim_shade(theme), over(glass, t.ground));
                let c = crate::look::contrast(line, bg);
                assert!(c >= 3.0, "{theme:?}: {c:.2}");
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

    /// The simple audio view at 1440 × 900 dark, the synthetic stream paused a third in, to
    /// `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_simple_audio_view() {
        use eframe::egui;
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        with_audio(&f);
        let mut state = super::super::tests::state_at(&f, "project/");
        state.theme = egui::ThemePreference::Dark;
        state.sync_form();
        state.open_files(Some(STREAM.into()));
        state.tick();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1440.0, 900.0))
            .wgpu()
            .with_accessibility_check(false)
            .with_context_setup(|ctx| {
                crate::theme::install_fonts(ctx, false);
                crate::theme::install_style(ctx, egui::ThemePreference::Dark);
            })
            .build_ui_state(
                |ui, state: &mut crate::state::GuiState| super::super::draw(ui, state),
                state,
            );
        h.run();
        h.state_mut().audio_panes[0].open.as_mut().unwrap().cursor = Some(10_000);
        h.run();
        h.render()
            .unwrap()
            .save(dir.join("stage6-audio-simple.png"))
            .unwrap();
    }
}
