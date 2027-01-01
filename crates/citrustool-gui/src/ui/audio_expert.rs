//! The expert view of an audio file, in the file view's middle. A stream or a single wave has
//! three tabs (Wave and stream, Spectrum and regions, File), a sound archive or a wave archive
//! two (Sounds, File), which Ctrl Tab and Ctrl Shift Tab go through; the banner keeps its single
//! view.

use eframe::egui::{self, FontFamily, RichText, Ui};

use super::audio::{
    ITEMS, LIST_REST, Marks, apply_buttons, choose_item, decoding_line, fixed_line, item_list,
    keep_arrows, keep_in_view, others_question, status_line, toggle, up_down, used_by, waveform,
};
use super::expert::tab_bar;
use super::expert::{bytes_text, hex_lines};
use super::texture_expert::{facts, heading};
use crate::audio::{ArchiveTab, AudioPane, Listen, StreamTab, frequency_at, level_colour, listen};
use crate::icons::Icon;
use crate::player::Player;
use crate::scheme::Roles;
use crate::sound_tree::{Detail, TreeLine, grouped};
use crate::theme::MEDIUM;
use crate::widgets;
use citrustool::front::audio::{holder_word, loop_block_note, time, writing_back};
use citrustool::front::text::count;
use citrustool_audio::inspect::Levels;
use citrustool_audio::project::{AudioItem, Holder, Placement, Target};

/// Checkboxes for the tracks to listen to and draw; true when one changed.
fn track_row(ui: &mut Ui, roles: &Roles, pane: &mut AudioPane, item: &AudioItem) -> bool {
    if item.tracks.len() < 2 {
        return false;
    }
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Listen to").color(roles.on_surface_variant));
        for t in 0..item.tracks.len() {
            let mut on = pane.listens_to(t);
            let ch: Vec<String> = item.tracks[t].iter().map(u8::to_string).collect();
            let volume = item.track_volumes.get(t).copied().unwrap_or(127);
            if ui
                .checkbox(&mut on, format!("Track {}", t + 1))
                .on_hover_text(format!(
                    "Channels {} at volume {volume} of 127; the game mixes the tracks it plays",
                    ch.join(", ")
                ))
                .changed()
            {
                pane.set_listen(t, on);
                changed = true;
            }
        }
    });
    changed
}

/// Play/Stop for `how`; returns what was asked.
fn listen_button(
    ui: &mut Ui,
    player: &Player,
    key: &str,
    how: Listen,
    label: &str,
    hint: &str,
) -> Option<Option<Listen>> {
    let suffix = match how {
        Listen::Now => "",
        Listen::Original => "#original",
        Listen::Preview => "#preview",
    };
    let playing = player
        .playing()
        .is_some_and(|(k, _)| k == format!("{key}{suffix}"));
    let t = crate::look::of(ui);
    let button = if playing {
        widgets::tonal(&t, "Stop")
    } else {
        widgets::tonal(&t, label).icon(Icon::PlayArrow)
    };
    ui.add(button)
        .on_hover_text(hint)
        .clicked()
        .then_some(if playing { None } else { Some(how) })
}

/// Export and Import of the open file's own WAV folder, with Apply after a check and the last
/// result line; the pane and the expert view both show it.
fn transfer(ui: &mut Ui, roles: &Roles, pane: &mut AudioPane) {
    let folder = pane
        .file_folder()
        .map(|f| f.display().to_string())
        .unwrap_or_default();
    let path = pane.open.as_ref().map(|o| o.path.clone());
    let ready = pane
        .checked
        .as_ref()
        .is_some_and(|(checked, _)| Some(checked) == path.as_ref());
    let ask = pane
        .checked
        .as_ref()
        .is_some_and(|(_, report)| !report.ask_others.is_empty());
    let t = crate::look::of(ui);
    let mut job = None;
    ui.horizontal_wrapped(|ui| {
        if ui
            .add(widgets::tonal(&t, "Export").icon(Icon::Download))
            .on_hover_text(format!(
                "Write this file's audio as WAV files to {folder}, to edit or replace in any audio program"
            ))
            .clicked()
        {
            job = Some(0);
        }
        if ui
            .add(widgets::tonal(&t, "Import").icon(Icon::Upload))
            .on_hover_text(format!(
                "Check which changed WAVs (or FLAC, OGG, MP3 of the same name) in {folder} replace an item; Apply writes them"
            ))
            .clicked()
        {
            job = Some(1);
        }
        if ready
            && !ask
            && ui
                .add(widgets::filled(&t, "Apply"))
                .on_hover_text("Write the checked audio into the file")
                .clicked()
        {
            job = Some(2);
        }
    });
    let mut others = None;
    if ready
        && ask
        && let Some(choice) = apply_buttons(ui, roles, true, true)
    {
        job = Some(2);
        others = choice;
    }
    match job {
        Some(0) => pane.export_file(),
        Some(1) => pane.import_file(false, None),
        Some(2) => pane.import_file(true, others),
        _ => {}
    }
    status_line(ui, roles, &pane.status);
}

/// Zooming the expert waveform: in and out around the playhead (else the middle), back to all
/// of it, and which part is shown.
fn zoom_row(
    ui: &mut Ui,
    roles: &Roles,
    view: &mut (usize, usize),
    len: usize,
    around: Option<usize>,
    rate: u32,
) {
    let around = around
        .filter(|a| (view.0..=view.1).contains(a))
        .unwrap_or(view.0 + (view.1 - view.0) / 2);
    let t = crate::look::of(ui);
    ui.horizontal_wrapped(|ui| {
        if ui
            .add(widgets::chip(&t, "Zoom in").icon(Icon::Add))
            .on_hover_text(shortcut!(
                "Show a quarter as much, around the playhead (or ",
                " and the wheel)"
            ))
            .clicked()
        {
            *view = crate::audio::zoom(*view, len, around, 0.25);
        }
        if ui
            .add_enabled(
                *view != (0, len),
                widgets::chip(&t, "Zoom out").icon(Icon::Remove),
            )
            .clicked()
        {
            *view = crate::audio::zoom(*view, len, around, 4.0);
        }
        if ui
            .add_enabled(
                *view != (0, len),
                widgets::chip(&t, "Show all").icon(Icon::ArrowRange),
            )
            .clicked()
        {
            *view = (0, len);
        }
        if *view != (0, len) {
            ui.label(
                RichText::new(format!("{} – {}", time(view.0, rate), time(view.1, rate)))
                    .color(roles.on_surface_variant),
            );
        }
    });
}

/// A sample position named `name`, as a draggable number with its time beside it.
fn sample_field(ui: &mut Ui, name: &str, value: &mut usize, max: usize, rate: u32) {
    let label = ui.label(name);
    ui.add(super::number_input(
        egui::DragValue::new(value)
            .range(0..=max)
            .speed(f64::from(rate) / 200.0),
    ))
    .labelled_by(label.id);
    ui.label(RichText::new(time(*value, rate)).small());
}

/// The right column's width in the Wave and stream tab.
const SIDE: f32 = 280.0;
/// The room the view needs; a smaller window scrolls it.
const MIN: egui::Vec2 = egui::vec2(760.0, 420.0);

/// The expert view's content, drawn in the file view's middle: the tabs for a stream or a
/// single wave, the list of waves beside the chosen one for an archive. With `threads`, the
/// spectrogram is worked out off the UI thread.
pub(super) fn expert(
    ui: &mut Ui,
    roles: &Roles,
    pane: &mut AudioPane,
    player: &mut Player,
    threads: bool,
) {
    let Some((path, holder, changed)) = pane
        .open
        .as_ref()
        .map(|o| (o.path.clone(), o.holder, o.changed))
    else {
        return;
    };
    let tabbed = matches!(holder, Holder::Stream | Holder::Wave);
    let archive = pane.open.as_ref().is_some_and(|o| o.tree.is_some());
    if tabbed {
        keys(ui, pane);
    } else if archive && let Some(step) = super::expert::tab_step(ui) {
        pane.archive_tab = pane.archive_tab.step(step);
    }
    let name = path.rsplit('/').next().unwrap_or(&path).to_string();
    super::at_least(ui, "audio-expert", MIN, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(&name)
                    .family(FontFamily::Name(MEDIUM.into()))
                    .size(18.0),
            );
            ui.label(RichText::new(holder_word(holder)).color(roles.on_surface_variant));
        });
        if tabbed {
            stream_tabs(ui, roles, pane, player, changed, threads);
        } else if archive {
            archive_tabs(ui, roles, pane, player, changed, threads);
        } else {
            ui.add_space(8.0);
            archive_view(ui, roles, pane, player, changed);
        }
    });
    // a spectrogram still running is not waited for outside its tab
    if !tabbed || pane.tab != StreamTab::Spectrum {
        pane.cancel_spectrum();
    }
}

/// A stream's or a single wave's tabs: Wave and stream, Spectrum and regions, File.
fn stream_tabs(
    ui: &mut Ui,
    roles: &Roles,
    pane: &mut AudioPane,
    player: &mut Player,
    changed: bool,
    threads: bool,
) {
    let r = crate::look::of(ui).roles;
    let tabs = StreamTab::ALL.map(|t| (t, t.label()));
    if let Some(tab) = tab_bar(ui, &tabs, pane.tab) {
        pane.tab = tab;
    }
    ui.add_space(6.0);
    let height = ui.available_height();
    let width = ui.available_width();
    match pane.tab {
        StreamTab::Wave => {
            let main = width - SIDE - crate::look::SIZE.gap;
            let cards = [
                (r.surface_container_lowest, main),
                (r.surface_container, 0.0),
            ];
            super::columns(ui, height, cards, |ui, column| {
                if column == 0 {
                    scroll_card(ui, "audio-expert-detail", |ui| {
                        expert_detail(ui, roles, pane, player, changed, true)
                    });
                } else {
                    scroll_card(ui, "audio-expert-side", |ui| info_side(ui, roles, pane));
                }
            });
        }
        StreamTab::Spectrum => one_card(ui, "audio-expert-spectrum", |ui| {
            spectrum_tab(ui, roles, pane, threads)
        }),
        StreamTab::File => one_card(ui, "audio-expert-file", |ui| {
            file_tab(ui, roles, pane, threads)
        }),
    }
}

/// The content of a card, which scrolls; its scroll bar lies beside the content.
fn scroll_card(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    egui::ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(ui.available_width() - crate::theme::SCROLL_GUTTER);
            add(ui);
        });
}

/// A tab of one card, which scrolls.
fn one_card(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    let fill = crate::look::of(ui).roles.surface_container_lowest;
    let size = ui.available_size();
    super::tool_card(ui, fill, size, |ui| scroll_card(ui, id, add));
}

/// Ctrl Tab and Ctrl Shift Tab change the tab.
fn keys(ui: &mut Ui, pane: &mut AudioPane) {
    if let Some(step) = super::expert::tab_step(ui) {
        pane.tab = pane.tab.step(step);
    }
}

/// The banner, or an archive whose tree does not read (its waves on the left, the chosen one on
/// the right): the expert view of one wave.
fn archive_view(
    ui: &mut Ui,
    roles: &Roles,
    pane: &mut AudioPane,
    player: &mut Player,
    changed: bool,
) {
    let r = crate::look::of(ui).roles;
    let list = pane
        .open
        .as_ref()
        .is_some_and(|o| o.holder == Holder::Archive);
    if !list {
        one_card(ui, "audio-expert-detail", |ui| {
            expert_detail(ui, roles, pane, player, changed, true)
        });
        return;
    }
    let cards = [
        (r.surface_container_low, ui.available_width() * 0.28),
        (r.surface_container_lowest, 0.0),
    ];
    super::columns(ui, ui.available_height(), cards, |ui, column| {
        if column == 0 {
            let room = (ui.available_height() - LIST_REST).max(ITEMS);
            if let Some(i) = item_list(ui, pane, room) {
                choose_item(pane, player, i);
            }
        } else {
            scroll_card(ui, "audio-expert-detail", |ui| {
                expert_detail(ui, roles, pane, player, changed, true)
            });
        }
    });
}

/// The height of a sequence's or a bank's listing in the Sounds tab.
const LISTING: f32 = 360.0;

/// The tree column's width in the Sounds tab.
const TREE: f32 = 300.0;

/// A sound archive's or a wave archive's tabs: Sounds and File.
fn archive_tabs(
    ui: &mut Ui,
    roles: &Roles,
    pane: &mut AudioPane,
    player: &mut Player,
    changed: bool,
    threads: bool,
) {
    let r = crate::look::of(ui).roles;
    let tabs = ArchiveTab::ALL.map(|t| (t, t.label()));
    if let Some(tab) = tab_bar(ui, &tabs, pane.archive_tab) {
        pane.archive_tab = tab;
    }
    ui.add_space(6.0);
    match pane.archive_tab {
        ArchiveTab::Sounds => {
            let tree = TREE.min(ui.available_width() * 0.4);
            let cards = [
                (r.surface_container_low, tree),
                (r.surface_container_lowest, 0.0),
            ];
            super::columns(ui, ui.available_height(), cards, |ui, column| {
                if column == 0 {
                    tree_column(ui, roles, pane, player);
                } else {
                    scroll_card(ui, "audio-sound-detail", |ui| {
                        sound_detail(ui, roles, pane, player, changed, threads)
                    });
                }
            });
        }
        ArchiveTab::File => {
            pane.leave_song(player);
            one_card(ui, "audio-archive-file", |ui| {
                archive_file_tab(ui, roles, pane, threads)
            })
        }
    }
}

/// The arrow of a row that folds: to the right when `folded`, down when not.
fn fold_mark(ui: &mut Ui, roles: &Roles, folded: bool) {
    let size = crate::look::SIZE.icon_small;
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(size), egui::Sense::hover());
    let icon = if folded {
        Icon::ChevronRight
    } else {
        Icon::ExpandMore
    };
    widgets::paint_icon(
        ui.painter(),
        icon,
        false,
        rect.center(),
        size,
        roles.on_surface_variant,
    );
}

/// The filter and the tree by kind: only the lines in view are drawn, the lines are worked out
/// when the filter or a fold changes. Up and Down walk the rows, Right and Left open and close a
/// wave archive.
fn tree_column(ui: &mut Ui, roles: &Roles, pane: &mut AudioPane, player: &mut Player) {
    let t = crate::look::of(ui);
    let height = ui.available_height();
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let Some(tree) = open.tree.as_mut() else {
        return;
    };
    super::editor::field_row(ui, |ui| {
        let label = ui.label("Filter");
        ui.add(super::tall_text_input(
            egui::TextEdit::singleline(&mut tree.filter)
                .hint_text("name")
                .desired_width(f32::INFINITY),
        ))
        .labelled_by(label.id);
    });
    let filter = tree.filter.clone();
    tree.refresh(&filter);
    let row_h = t.size.tree_row;
    ui.spacing_mut().item_spacing.y = 2.0;
    let step_h = row_h + ui.spacing().item_spacing.y;
    let mut area = egui::ScrollArea::vertical()
        .id_salt(("audio-sound-tree", &open.path))
        .max_height((height - LIST_REST).max(ITEMS))
        .auto_shrink([false, true]);
    // a row chosen by key not wholly in view: scrolled just far enough, in this very frame
    // (every line is exactly `step_h` apart)
    if tree.focus_chosen
        && let Some(line) = tree.chosen.and_then(|c| tree.line_of(c))
    {
        area = keep_in_view(area, line, row_h, step_h, tree.view);
    }
    let (mut clicked, mut fold, mut focused, mut focus_given) = (None, None, false, false);
    let shown_tree = &*tree;
    let out = area.show_rows(ui, row_h, shown_tree.shown().len(), |ui, range| {
        ui.set_max_width(ui.available_width() - crate::theme::SCROLL_GUTTER);
        for line in &shown_tree.shown()[range] {
            let salt = match *line {
                TreeLine::Kind(kind, _) => ("sound-tree-kind", kind as usize),
                TreeLine::Row(i) => ("sound-tree-row", i),
            };
            let mut row_ui = fixed_line(ui, row_h, salt);
            {
                let ui = &mut row_ui;
                match *line {
                    TreeLine::Kind(kind, n) => {
                        let folded = shown_tree.folded(kind);
                        fold_mark(ui, roles, folded);
                        let text = format!("{}, {}", kind.label(), grouped(n));
                        let ink = Some(roles.on_surface_variant);
                        let r = widgets::dense_row(ui, &t, &text, ink, false)
                            .on_hover_text(if folded { "Show them" } else { "Fold them" });
                        if r.clicked() {
                            fold = Some(kind);
                        }
                    }
                    TreeLine::Row(i) => {
                        let row = &shown_tree.rows[i];
                        ui.add_space(if row.child { 44.0 } else { 26.0 });
                        if row.children > 0 {
                            fold_mark(ui, roles, !shown_tree.is_open(i));
                        }
                        let chosen = shown_tree.chosen == Some(i);
                        let r = widgets::dense_row(ui, &t, &row.name, None, chosen);
                        if shown_tree.focus_chosen && shown_tree.chosen == Some(i) {
                            r.request_focus();
                            focus_given = true;
                        }
                        if r.has_focus() {
                            focused = true;
                            keep_arrows(ui, r.id);
                        }
                        if r.clicked() {
                            clicked = Some(i);
                        }
                    }
                }
            }
        }
    });
    tree.view = (out.state.clamped_offset().y, out.inner_rect.height());
    if focus_given {
        tree.focus_chosen = false;
    }
    if let Some(kind) = fold {
        tree.fold(kind);
    }
    let mut chosen = None;
    if let Some(i) = clicked {
        if tree.chosen == Some(i) {
            let open_now = tree.is_open(i);
            tree.set_open(i, !open_now);
        } else {
            tree.set_open(i, true);
            chosen = Some(i);
        }
    }
    if focused {
        let by = up_down(ui);
        let key = |k| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k));
        if by != 0
            && let Some(next) = tree.step(by)
            && tree.chosen != Some(next)
        {
            chosen = Some(next);
            tree.focus_chosen = true;
        }
        if let Some(c) = tree.chosen {
            if key(egui::Key::ArrowRight) {
                tree.set_open(c, true);
            }
            if key(egui::Key::ArrowLeft) {
                tree.set_open(c, false);
            }
        }
    }
    let shown = tree.shown_rows();
    let total = tree.rows.len();
    ui.label(
        RichText::new(format!(
            "{} of {} {}",
            grouped(shown),
            grouped(total),
            if total == 1 { "row" } else { "rows" }
        ))
        .small(),
    );
    let Some(c) = chosen else {
        return;
    };
    tree.chosen = Some(c);
    let item = tree.detail(&open.items).and_then(|d| d.item);
    pane.leave_song(player);
    match item {
        Some(i) => choose_item(pane, player, i),
        // nothing on screen would stop what played
        None => player.stop(),
    }
}

/// The chosen row: its facts, groups and the sounds that play the same wave, with Play,
/// Replace the wave, Save as WAV and Restore original for a wave, and the wave's edits.
fn sound_detail(
    ui: &mut Ui,
    roles: &Roles,
    pane: &mut AudioPane,
    player: &mut Player,
    changed: bool,
    threads: bool,
) {
    // a sequence whose archive changed under it stops, whatever shows now
    pane.step_song(player);
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let Some(tree) = open.tree.as_mut() else {
        return;
    };
    let Some(chosen) = tree.chosen else {
        ui.label(
            RichText::new("Choose a sound, a wave or a group on the left.")
                .color(roles.on_surface_variant),
        );
        return;
    };
    let name = tree
        .rows
        .get(chosen)
        .map(|r| r.name.clone())
        .unwrap_or_default();
    let (selected, path) = (open.selected, open.path.clone());
    let Some(d) = tree.detail(&open.items).cloned() else {
        return;
    };
    ui.add(
        egui::Label::new(
            RichText::new(&name)
                .family(FontFamily::Name(MEDIUM.into()))
                .size(18.0),
        )
        .truncate(),
    );
    ui.add_space(4.0);
    if let Some((_, Ok(listing))) = &d.listing
        && !listing.bank
    {
        super::audio::song(ui, roles, pane, player, &name, threads);
        ui.add_space(10.0);
    }
    if ui.available_width() > 640.0 {
        ui.columns(2, |c| {
            sound_facts(&mut c[0], roles, &d);
            relations(&mut c[1], roles, &d);
        });
    } else {
        sound_facts(ui, roles, &d);
        ui.add_space(10.0);
        relations(ui, roles, &d);
    }
    if let Some((title, listing)) = &d.listing {
        ui.add_space(10.0);
        heading(ui, title);
        super::audio::listing(ui, roles, "audio-sound-listing", listing, LISTING);
        if let Ok(listing) = listing {
            super::audio::save_midi(ui, pane, &path, Some(&name), listing.bank);
            status_line(ui, roles, &pane.status);
        }
    }
    let wave = d.item.filter(|&i| i == selected);
    if wave.is_some() {
        ui.add_space(8.0);
        let key = pane.item().map(AudioItem::key);
        let playing = player.playing().is_some_and(|(k, _)| Some(k) == key);
        let (mut play, mut replace, mut save, mut restore) = (false, false, false, false);
        let only_read = super::audio::only_read(pane);
        let t = crate::look::of(ui);
        ui.horizontal_wrapped(|ui| {
            play = ui
                .add(if playing {
                    widgets::tonal(&t, "Pause").icon(Icon::Pause)
                } else {
                    widgets::tonal(&t, "Play").icon(Icon::PlayArrow)
                })
                .on_hover_text("Listen to the wave as the file holds it now")
                .clicked();
            replace = ui
                .add_enabled(
                    only_read.is_none(),
                    widgets::filled(&t, "Replace the wave").icon(Icon::Upload),
                )
                .on_hover_text(
                    "Choose a WAV, FLAC, OGG or MP3: it keeps the wave's slot and ID, and the groups that embed it are rebuilt",
                )
                .on_disabled_hover_text(only_read.as_deref().unwrap_or_default())
                .clicked();
            save = ui
                .add(widgets::tonal(&t, "Save as WAV").icon(Icon::Download))
                .on_hover_text("Write the wave as the file holds it now as a WAV file of your choice")
                .clicked();
            restore = ui
                .add_enabled(changed, widgets::text(&t, "Restore original").icon(Icon::History))
                .on_hover_text("Put the whole file back as unpacked")
                .on_disabled_hover_text("Nothing in this file has changed yet")
                .clicked();
        });
        if play {
            toggle(pane, player);
        }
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
            let stem = name.rsplit('/').next().unwrap_or(&name).to_string();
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
            ui.label(RichText::new(format!("Cannot play: {err}")).color(roles.warning));
        }
        status_line(ui, roles, &pane.status);
    }
    if wave.is_some() {
        ui.add_space(10.0);
        egui::CollapsingHeader::new("Edit the wave")
            .id_salt("audio-sound-edit")
            .show(ui, |ui| {
                expert_detail(ui, roles, pane, player, changed, false)
            });
    }
}

/// A chosen row's facts and its note.
fn sound_facts(ui: &mut Ui, roles: &Roles, d: &Detail) {
    egui::Grid::new("audio-sound-facts")
        .num_columns(2)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            for (key, value) in &d.facts {
                ui.label(RichText::new(*key).color(roles.on_surface_variant));
                ui.label(value);
                ui.end_row();
            }
        });
    if let Some(note) = d.note {
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(note).color(roles.on_surface_variant)).wrap());
    }
}

/// A chosen row's groups, the sounds that play the same wave, and the wave's first bytes.
fn relations(ui: &mut Ui, roles: &Roles, d: &Detail) {
    heading(ui, "In groups");
    if d.groups.is_empty() {
        let line = if d.more_groups {
            "No group here holds it; a loose group file that is not in this project may."
        } else {
            "No group holds it."
        };
        ui.label(RichText::new(line).color(roles.on_surface_variant));
    } else {
        egui::Grid::new("audio-sound-groups")
            .num_columns(2)
            .spacing([16.0, 4.0])
            .striped(true)
            .show(ui, |ui| {
                ui.label(RichText::new("Group").color(roles.on_surface_variant));
                ui.label(RichText::new("Load").color(roles.on_surface_variant));
                ui.end_row();
                for (group, load) in &d.groups {
                    ui.label(group);
                    ui.label(*load);
                    ui.end_row();
                }
            });
    }
    if !d.same_title.is_empty() {
        ui.add_space(10.0);
        heading(ui, d.same_title);
        if d.same.is_empty() {
            if let Some(none) = d.same_none {
                ui.label(RichText::new(none).color(roles.on_surface_variant));
            }
        } else {
            egui::Grid::new("audio-sound-same")
                .num_columns(2)
                .spacing([16.0, 4.0])
                .striped(true)
                .show(ui, |ui| {
                    ui.label(RichText::new("Sound").color(roles.on_surface_variant));
                    ui.label(RichText::new("Volume").color(roles.on_surface_variant));
                    ui.end_row();
                    for (sound, volume) in &d.same {
                        ui.label(sound);
                        ui.label(volume);
                        ui.end_row();
                    }
                });
            if d.same_more > 0 {
                ui.label(
                    RichText::new(format!("and {} more", grouped(d.same_more)))
                        .small()
                        .color(roles.on_surface_variant),
                );
            }
        }
    }
    if let Some((_, head)) = &d.wave {
        ui.add_space(10.0);
        heading(ui, "Bytes, start of the wave");
        hex_lines(ui, head, 8, 4);
    }
}

/// The File tab of a sound archive or a wave archive: sections and what they hold, the counts
/// per kind, what writing back keeps, and the first bytes.
fn archive_file_tab(ui: &mut Ui, roles: &Roles, pane: &mut AudioPane, threads: bool) {
    let writes_midi = pane.midi_runs();
    archive_file_facts(ui, roles, pane);
    ui.add_space(10.0);
    heading(ui, "WAV folder");
    transfer(ui, roles, pane);
    let tree = pane.open.as_ref().and_then(|o| o.tree.as_ref());
    if tree.is_some_and(|t| t.sequences() > 0)
        && let Some(folder) = pane.midi_folder()
    {
        ui.add_space(10.0);
        heading(ui, "MIDI folder");
        let t = crate::look::of(ui);
        if writes_midi {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Writing the MIDI folder…").color(roles.on_surface_variant),
                );
                if ui.add(widgets::text(&t, "Cancel")).clicked() {
                    pane.stop_midi();
                }
            });
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        } else if ui
            .add(widgets::tonal(&t, "Export MIDI").icon(Icon::Download))
            .on_hover_text(format!(
                "Write every sequence as a MIDI file, and the banks they play with as SoundFonts (SF2), to {}",
                folder.display()
            ))
            .clicked()
        {
            pane.export_midi(threads);
        }
    }
}

fn archive_file_facts(ui: &mut Ui, roles: &Roles, pane: &AudioPane) {
    let Some(open) = pane.open.as_ref() else {
        return;
    };
    let Some(file) = open.file.as_ref() else {
        ui.label(RichText::new("This file cannot be read.").color(roles.warning));
        return;
    };
    let tree = open.tree.as_ref();
    let head = &file.head;
    let header = {
        let magic = head
            .get(..4)
            .filter(|m| m.iter().all(u8::is_ascii_graphic))
            .map_or("no magic".into(), |m| {
                String::from_utf8_lossy(m).into_owned()
            });
        match head.get(8..12) {
            Some(v) => format!(
                "{magic}, v0x{:08X}",
                u32::from_le_bytes([v[0], v[1], v[2], v[3]])
            ),
            None => magic,
        }
    };
    heading(ui, "Sections");
    egui::Grid::new("audio-archive-sections")
        .num_columns(4)
        .spacing([16.0, 4.0])
        .striped(true)
        .show(ui, |ui| {
            for title in ["Section", "Offset", "Size", "Holds"] {
                ui.label(RichText::new(title).color(roles.on_surface_variant));
            }
            ui.end_row();
            for s in &file.sections {
                ui.label(RichText::new(&s.name).monospace());
                ui.label(format!("0x{:X}", s.offset));
                ui.label(format!("0x{:X}, {}", s.size, bytes_text(s.size)));
                let holds = if s.name == "Header" {
                    Some(header.clone())
                } else {
                    tree.and_then(|t| t.holds(&s.name))
                };
                ui.label(holds.unwrap_or_default());
                ui.end_row();
            }
        });
    ui.add_space(10.0);
    heading(ui, "Counts");
    let counts: Vec<(&str, String)> = tree
        .map(|t| t.file_counts())
        .unwrap_or_default()
        .into_iter()
        .map(|(what, n)| (what, grouped(n)))
        .collect();
    facts(ui, roles, "audio-archive-counts", &counts);
    ui.add_space(10.0);
    heading(ui, "Writing back");
    let outside = tree.map_or(0, |t| t.outside());
    let line = if outside > 0 {
        &super::audio::outside_note(outside, tree.is_some_and(|t| t.cut()))
    } else if open.holder == Holder::Archive {
        "IDs never change; a replaced wave keeps its slot; groups that embed it are rebuilt."
    } else {
        "IDs never change; a replaced wave keeps its slot."
    };
    ui.add(egui::Label::new(line).wrap());
    ui.add_space(10.0);
    heading(ui, "Bytes, start of file");
    hex_lines(ui, head, 16, 8);
}

fn expert_detail(
    ui: &mut Ui,
    roles: &Roles,
    pane: &mut AudioPane,
    player: &mut Player,
    changed: bool,
    whole_file: bool,
) {
    let Some(item) = pane.item().cloned() else {
        return;
    };
    ui.label(RichText::new(&item.name).family(FontFamily::Name(MEDIUM.into())));
    ui.label(RichText::new(item.facts_list()).color(roles.on_surface_variant));
    decoding_line(ui, roles, pane);
    if let Some(users) = used_by(&item) {
        ui.add(
            egui::Label::new(RichText::new(users).small().color(roles.on_surface_variant)).wrap(),
        );
    }
    let mut relisten = false;
    if track_row(ui, roles, pane, &item) {
        relisten = player
            .playing()
            .is_some_and(|(k, _)| k.starts_with(&item.key()));
    }
    if item.tracks.len() > 1
        && let Some(open) = pane.open.as_mut()
    {
        let mut targets = vec![(Target::Whole, "Whole piece".to_string())];
        targets
            .extend((0..item.tracks.len()).map(|t| (Target::Track(t), format!("Track {}", t + 1))));
        let labels: Vec<(Target, &str)> = targets.iter().map(|(t, l)| (*t, l.as_str())).collect();
        let t = crate::look::of(ui);
        super::editor::field_row(ui, |ui| {
            ui.label(RichText::new("Import into").color(roles.on_surface_variant));
            widgets::segmented(ui, &t, &labels, &mut open.import_target);
        });
    }
    ui.add_space(6.0);
    // the waveform of the audio before edits, with the edit markers
    let view = pane.open.as_ref().and_then(|o| o.view);
    let (len, peaks) = pane
        .source_peaks(view)
        .unwrap_or((item.samples as usize, Vec::new()));
    let playhead = player.playing().and_then(|(k, at)| {
        if k == format!("{}#preview", item.key()) {
            // the preview starts at the trim start
            let start = pane.open.as_ref()?.form.as_ref()?.trim.0;
            at.map(|a| a + start)
        } else if k == item.key() || k == format!("{}#original", item.key()) {
            at
        } else {
            None
        }
    });
    let cursor = pane.open.as_ref().and_then(|o| o.cursor);
    let mut shown = view.unwrap_or((0, len));
    zoom_row(ui, roles, &mut shown, len, playhead.or(cursor), item.rate);
    // one waveform per channel, each with the markers
    let names = channel_names(peaks.len());
    let height = if peaks.len() < 2 {
        180.0
    } else {
        (150.0 / peaks.len() as f32).clamp(48.0, 72.0)
    };
    let mut clicked = None;
    for (c, channel) in peaks.iter().enumerate() {
        let Some(form) = pane.form() else {
            return;
        };
        let marks = Marks {
            looping: form.looping.then_some(form.loop_range),
            trim: Some(form.trim),
            playhead: playhead.or(cursor),
            played: false,
        };
        let label = match names.len() {
            1 => "Waveform with the edits".to_string(),
            _ => format!("Waveform with the edits, {}", names[c].to_ascii_lowercase()),
        };
        if names.len() > 1 {
            ui.label(
                RichText::new(&names[c])
                    .small()
                    .color(roles.on_surface_variant),
            );
        }
        let (response, at) = waveform(
            ui,
            roles,
            channel,
            len,
            Some(&mut shown),
            height,
            marks,
            Some(form),
            &label,
        );
        response.on_hover_text(
            shortcut!("Click to move the playhead; drag the white lines to trim, the coloured ones to move the loop; ", " and the wheel zoom, a drag beside the lines moves along"),
        );
        clicked = clicked.or(at);
    }
    if let Some(open) = pane.open.as_mut() {
        open.view = (shown != (0, len)).then_some(shown);
    }
    if let Some(at) = clicked
        && let Some(at) = pane.click_at(at, player.playing().map(|(k, _)| k).as_deref())
    {
        player.seek(at);
    }
    let block = pane.loop_step().map(|b| b as usize);
    let mut snap_on = pane.open.as_ref().is_some_and(|o| o.snap);
    let snap = &mut snap_on;
    let Some(form) = pane.form() else {
        return;
    };
    ui.add_space(8.0);
    let t = crate::look::of(ui);
    let rate = item.rate;
    egui::Grid::new("audio-edits")
        .num_columns(2)
        .spacing([16.0, 8.0])
        .show(ui, |ui| {
            ui.label("Keep");
            ui.horizontal(|ui| {
                let end = form.trim.1;
                sample_field(ui, "from", &mut form.trim.0, end.saturating_sub(1), rate);
                sample_field(ui, "to", &mut form.trim.1, len, rate);
                form.trim.1 = form.trim.1.max(form.trim.0 + 1);
            });
            ui.end_row();
            widgets::switch(ui, &t, &mut form.looping, "Loop");
            ui.add_enabled_ui(form.looping, |ui| {
                ui.horizontal(|ui| {
                    let end = form.loop_range.1;
                    sample_field(
                        ui,
                        "from",
                        &mut form.loop_range.0,
                        end.saturating_sub(1),
                        rate,
                    );
                    sample_field(ui, "to", &mut form.loop_range.1, len, rate);
                    form.loop_range.1 = form.loop_range.1.max(form.loop_range.0 + 1);
                });
                ui.add_enabled(
                    form.looping && block.is_some(),
                    egui::Checkbox::new(snap, "Snap to block"),
                )
                .on_hover_text("A loop start moved by hand lands on the nearest block start")
                .on_disabled_hover_text("Only a looping stream has blocks to snap to");
            });
            ui.end_row();
            let gain = ui.label("Gain");
            ui.horizontal(|ui| {
                ui.add_enabled_ui(!form.normalise, |ui| {
                    widgets::Slider::new(&t, -24.0..=12.0, "Gain")
                        .width(160.0)
                        .dense()
                        .show(ui, &mut form.gain_db)
                        .labelled_by(gain.id);
                });
                ui.label(format!("{:+.1} dB", form.gain_db));
                ui.checkbox(&mut form.normalise, "Normalise")
                    .on_hover_text("Bring the loudest sample just below full scale");
            });
            ui.end_row();
        });
    if *snap
        && form.looping
        && let Some(b) = block
    {
        // the writer counts the loop from the trim start (`EditForm::edit`)
        let (start, end) = form.loop_range;
        let from = form.trim.0;
        let written = start.saturating_sub(from);
        let mut at = crate::audio::snap_to_block(written, b) + from;
        if at >= end {
            at = written / b * b + from;
        }
        form.loop_range.0 = at;
    }
    let aligned = form
        .looping
        .then_some(form.loop_range.0.saturating_sub(form.trim.0));
    if let Some(open) = pane.open.as_mut() {
        open.snap = snap_on;
    }
    if let Some(line) = aligned.zip(block).map(|(start, b)| aligned_line(start, b)) {
        ui.label(RichText::new(line).small());
    }
    ui.add(
        egui::Label::new(
            RichText::new(loop_block_note(pane.loop_step()))
                .small()
                .color(roles.on_surface_variant),
        )
        .wrap(),
    );
    ui.add_space(8.0);
    let key = item.key();
    let mut ask: Option<Option<Listen>> = None;
    let mut apply = false;
    let mut reset = false;
    let mut import = false;
    let mut restore = false;
    let only_read = super::audio::only_read(pane);
    ui.horizontal_wrapped(|ui| {
        if let Some(a) = listen_button(
            ui,
            player,
            &key,
            Listen::Preview,
            "Play edited",
            "Listen with the edits before writing them",
        ) {
            ask = Some(a);
        }
        if let Some(a) = listen_button(
            ui,
            player,
            &key,
            Listen::Now,
            "Play file",
            "Listen to it as the file holds it now",
        ) {
            ask = Some(a);
        }
        if changed
            && let Some(a) = listen_button(
                ui,
                player,
                &key,
                Listen::Original,
                "Play original",
                "Listen to it as unpacked",
            )
        {
            ask = Some(a);
        }
        reset = ui
            .add(widgets::text(&t, "Reset edits").icon(Icon::Undo))
            .on_hover_text("Forget the markers and gain you set here")
            .clicked();
        import = ui
            .add_enabled(
                only_read.is_none(),
                widgets::tonal(&t, "Import file…").icon(Icon::Upload),
            )
            .on_hover_text(
                "Replace the item with a WAV, FLAC, OGG or MP3: converted to its rate and channels",
            )
            .on_disabled_hover_text(only_read.as_deref().unwrap_or_default())
            .clicked();
        if changed && whole_file {
            restore = ui
                .add(widgets::text(&t, "Restore original").icon(Icon::History))
                .on_hover_text("Put the whole file back as unpacked")
                .clicked();
        }
    });
    others_question(ui, roles, pane, player, &item);
    ui.add_space(6.0);
    if ui
        .add_enabled(
            only_read.is_none(),
            widgets::filled(&t, "Apply edits").icon(Icon::Save),
        )
        .on_hover_text("Write the trim, loop and gain into the file")
        .on_disabled_hover_text(only_read.as_deref().unwrap_or_default())
        .clicked()
    {
        apply = true;
    }
    if let Some(err) = &player.error {
        ui.label(RichText::new(format!("Cannot play: {err}")).color(roles.warning));
    }
    if whole_file {
        ui.add_space(6.0);
        transfer(ui, roles, pane);
    }
    if reset && let Some(open) = pane.open.as_mut() {
        open.form = None;
    }
    if apply {
        player.stop();
        pane.apply_edits();
    }
    if import {
        let start = pane.project.parent().map(std::path::Path::to_path_buf);
        let mut dialog =
            rfd::FileDialog::new().add_filter("Audio", &citrustool_audio::decode::EXTENSIONS);
        if let Some(dir) = start {
            dialog = dialog.set_directory(dir);
        }
        if let Some(file) = dialog.pick_file() {
            let target = pane
                .open
                .as_ref()
                .map_or(Target::Whole, |o| o.import_target);
            if target == Target::Whole && item.tracks.len() > 1 {
                // the other tracks: asked below before anything is written
                if let Some(open) = pane.open.as_mut() {
                    open.pending_file = Some(file);
                }
            } else {
                player.stop();
                pane.import_source(
                    &file,
                    Placement {
                        target,
                        others: None,
                    },
                );
            }
        }
    }
    if relisten && ask.is_none() {
        let how = match player.playing().map(|(k, _)| k) {
            Some(k) if k.ends_with("#preview") => Listen::Preview,
            Some(k) if k.ends_with("#original") => Listen::Original,
            _ => Listen::Now,
        };
        ask = Some(Some(how));
    }
    if restore {
        player.stop();
        pane.restore();
    }
    match ask {
        Some(Some(how)) => listen(pane, player, how),
        Some(None) => player.stop(),
        None => {}
    }
}

/// "Left" and "Right" for two channels, "Mono" for one, else "Channel 1", "Channel 2", ….
fn channel_names(n: usize) -> Vec<String> {
    match n {
        1 => vec!["Mono".into()],
        2 => vec!["Left".into(), "Right".into()],
        n => (1..=n).map(|c| format!("Channel {c}")).collect(),
    }
}

/// For a stream of several tracks, which views show the mix listened to and which the stored
/// channels; `None` when they are the same.
fn mix_line(pane: &AudioPane) -> Option<String> {
    let item = pane.item()?;
    (item.tracks.len() > 1).then(|| {
        format!(
            "The waveforms and the levels show the mix you listen to; the spectrum and the ADPCM \
             state show the {} stored channels.",
            item.channels
        )
    })
}

/// "-10.8 dB", or "silent" for no level at all.
fn db_text(db: f32) -> String {
    if db.is_finite() {
        format!("{db:.1} dB")
    } else {
        "silent".into()
    }
}

/// "Left: peak -11.2 dB, RMS -14.2 dB".
fn level_line(name: &str, l: &Levels) -> String {
    format!(
        "{name}: peak {}, RMS {}",
        db_text(l.peak_db),
        db_text(l.rms_db)
    )
}

/// Whether a loop start written at `start` (counted from the trim start) lies on a block of
/// `block` samples, and where the writer puts it when not.
fn aligned_line(start: usize, block: usize) -> String {
    if start.is_multiple_of(block) {
        format!(
            "Aligned: yes, the loop starts on block {} ({} samples a block)",
            start / block + 1,
            grouped(block)
        )
    } else {
        format!(
            "Aligned: no, written at {} (the next block start)",
            grouped(crate::audio::written_loop_start(start, block))
        )
    }
}

/// A channel's 16 ADPCM coefficients in four rows of four (the side column's width).
fn coef_rows(c: &[i16; 16]) -> Vec<String> {
    c.chunks(4)
        .map(|r| {
            r.iter()
                .map(|&v| format!("0x{:04X}", v as u16))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect()
}

/// The Wave and stream tab's right column: the header's facts and each channel's ADPCM state.
fn info_side(ui: &mut Ui, roles: &Roles, pane: &AudioPane) {
    let Some(open) = pane.open.as_ref() else {
        return;
    };
    let stream = open.holder == Holder::Stream;
    heading(ui, if stream { "Stream info" } else { "Wave info" });
    let Some(f) = open.facts.as_ref() else {
        ui.label(RichText::new("The header cannot be read.").color(roles.warning));
        return;
    };
    let mut rows = vec![
        ("Codec", f.codec.clone()),
        ("Rate", format!("{} Hz", grouped(f.rate as usize))),
        ("Channels", f.channels.to_string()),
        ("Samples", grouped(f.samples as usize)),
        (
            "Loop",
            f.loop_range.map_or("none".into(), |(a, b)| {
                format!("{} to {}", grouped(a as usize), grouped(b as usize))
            }),
        ),
    ];
    if stream {
        let samples = citrustool::front::audio::block_samples(f).map_or(String::new(), |s| {
            format!(", {} samples", grouped(s as usize))
        });
        rows.push((
            "Block",
            format!("{}{samples}", bytes_text(f.block_size as usize)),
        ));
        rows.push(("Blocks", grouped(f.blocks as usize)));
        rows.push(("Last block", bytes_text(f.last_block as usize)));
    }
    facts(ui, roles, "audio-expert-info", &rows);
    if let Some(line) = mix_line(pane) {
        ui.add_space(6.0);
        ui.add(
            egui::Label::new(RichText::new(line).small().color(roles.on_surface_variant)).wrap(),
        );
    }
    if let Some(levels) = pane.source_levels() {
        ui.add_space(10.0);
        heading(ui, "Levels");
        let names = channel_names(levels.len());
        for (name, l) in names.iter().zip(levels) {
            ui.label(level_line(name, l));
        }
    }
    ui.add_space(10.0);
    if f.adpcm.is_empty() {
        let line = if f.codec == "DSP-ADPCM" {
            "The ADPCM state cannot be read.".to_string()
        } else {
            format!("{} holds no ADPCM state.", f.codec)
        };
        ui.label(RichText::new(line).color(roles.on_surface_variant));
        return;
    }
    for (c, a) in f.adpcm.iter().enumerate() {
        heading(ui, &format!("Channel {}, ADPCM", c + 1));
        // the coefficients take the column's whole width
        ui.label(RichText::new("Coefs").color(roles.on_surface_variant));
        for row in coef_rows(&a.coefs) {
            ui.label(RichText::new(row).monospace().size(11.0));
        }
        egui::Grid::new(("audio-expert-adpcm", c))
            .num_columns(2)
            .spacing([12.0, 4.0])
            .show(ui, |ui| {
                let key = |ui: &mut Ui, k: &str| {
                    ui.label(RichText::new(k).color(roles.on_surface_variant));
                };
                for (k, v) in [
                    ("Pred/scale", format!("0x{:02X}", a.pred_scale)),
                    ("Hist", format!("{}, {}", a.hist.0, a.hist.1)),
                    ("Loop pred/scale", format!("0x{:02X}", a.loop_pred_scale)),
                    ("Loop hist", format!("{}, {}", a.loop_hist.0, a.loop_hist.1)),
                ] {
                    key(ui, k);
                    ui.label(RichText::new(v).monospace());
                    ui.end_row();
                }
            });
        ui.add_space(8.0);
    }
}

/// The levels the legend names.
const LEGEND_DB: [i32; 5] = [-96, -72, -48, -24, 0];

/// The Spectrum and regions tab: one spectrogram per channel, worked out once per item (off the
/// UI thread with `threads`), with its legend in words, then the stream's regions.
fn spectrum_tab(ui: &mut Ui, roles: &Roles, pane: &mut AudioPane, threads: bool) {
    let Some(item) = pane.item().cloned() else {
        return;
    };
    heading(ui, "Spectrum");
    let nyquist = item.rate as f32 / 2.0;
    ui.horizontal(|ui| {
        ui.checkbox(&mut pane.log_scale, "Log scale")
            .on_hover_text("Low frequencies get more room; off, every hertz gets the same");
        let range = if pane.log_scale {
            format!(
                "{} Hz to {} Hz, log scale",
                crate::audio::LOG_FLOOR_HZ,
                grouped(nyquist as usize)
            )
        } else {
            format!("0 Hz to {} Hz, linear", grouped(nyquist as usize))
        };
        ui.label(RichText::new(range).color(roles.on_surface_variant));
    });
    if let Some(line) = mix_line(pane) {
        ui.add(
            egui::Label::new(RichText::new(line).small().color(roles.on_surface_variant)).wrap(),
        );
    }
    ui.add_space(4.0);
    pane.start_spectrum(threads);
    match pane.spectra() {
        // no run for this item: only before it starts (a failed decode comes as an error)
        None => {
            ui.label(
                RichText::new("The spectrum has not started for this item yet.")
                    .color(roles.on_surface_variant),
            );
        }
        Some(None) => {
            // words, not a spinner: nothing repaints every frame while it works
            ui.label(RichText::new("Working out the spectrum…").color(roles.on_surface_variant));
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }
        Some(Some(Err(why))) => {
            ui.label(RichText::new(format!("No spectrum: {why}")).color(roles.warning));
        }
        Some(Some(Ok(spectra))) => super::picture_well(ui, |ui, dark| {
            spectra_view(ui, dark, pane, &item, &spectra);
        }),
    }
    ui.add_space(6.0);
    let dark = crate::look::picture_tokens(ui).roles;
    legend(ui, roles, dark.spectrum_ramp());
    ui.add_space(12.0);
    regions(ui, roles, pane);
}

/// The spectrograms of `item`, their frequency range beside them, the loop as black and white
/// lines (and in words), and what the pointer is on.
fn spectra_view(
    ui: &mut Ui,
    roles: &Roles,
    pane: &mut AudioPane,
    item: &AudioItem,
    spectra: &[citrustool_audio::spectrum::Spectrogram],
) {
    let log = pane.log_scale;
    let Some(run) = pane.open.as_mut().and_then(|o| o.spectrum.as_mut()) else {
        return;
    };
    // drawn once per result, scale and colour ramp
    let ramp = roles.spectrum_ramp();
    if run
        .textures
        .as_ref()
        .is_none_or(|(l, r, _)| (*l, *r) != (log, ramp))
    {
        let textures = spectra
            .iter()
            .enumerate()
            .map(|(c, s)| {
                ui.ctx().load_texture(
                    format!("audio-spectrum-{c}"),
                    crate::audio::spectrum_image(s, log, ramp),
                    egui::TextureOptions::LINEAR,
                )
            })
            .collect();
        run.textures = Some((log, ramp, textures));
    }
    let Some((_, _, textures)) = run.textures.clone() else {
        return;
    };
    let names = channel_names(textures.len());
    let len = (item.samples as usize).max(1);
    let nyquist = item.rate as f32 / 2.0;
    let gutter = 72.0;
    let height = ((ui.available_height() - 200.0) / textures.len() as f32).clamp(90.0, 220.0);
    let mut pointed = None;
    for (c, texture) in textures.iter().enumerate() {
        ui.label(
            RichText::new(&names[c])
                .small()
                .color(roles.on_surface_variant),
        );
        let width = (ui.available_width() - gutter).max(120.0);
        let (response, rect, whole) = ui
            .horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let (left, _) =
                    ui.allocate_exact_size(egui::vec2(gutter, height), egui::Sense::hover());
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
                (response, rect, left.union(rect))
            })
            .inner;
        let painter = ui.painter_at(whole);
        let low = if log {
            format!("{} Hz", crate::audio::LOG_FLOOR_HZ)
        } else {
            "0 Hz".into()
        };
        for (text, y, align) in [
            (
                format!("{} Hz", grouped(nyquist as usize)),
                rect.top(),
                egui::Align2::RIGHT_TOP,
            ),
            (low, rect.bottom(), egui::Align2::RIGHT_BOTTOM),
        ] {
            painter.text(
                egui::pos2(rect.left() - 6.0, y),
                align,
                text,
                egui::FontId::proportional(11.0),
                roles.on_surface_variant,
            );
        }
        painter.image(
            texture.id(),
            rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
        painter.rect_stroke(
            rect,
            egui::CornerRadius::ZERO,
            egui::Stroke::new(1.0, roles.outline_variant),
            egui::StrokeKind::Outside,
        );
        let x_of = |s: u32| rect.left() + rect.width() * (s as f32 / len as f32).min(1.0);
        if let Some((a, b)) = item.looping {
            // black under white: seen on any level and in either look
            let marks = roles.mark_colours();
            for x in [x_of(a), x_of(b)] {
                let line = [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())];
                painter.line_segment(line, egui::Stroke::new(3.0, marks.pointer_under));
                painter.line_segment(line, egui::Stroke::new(1.0, marks.pointer));
            }
        }
        if let Some(pos) = response.hover_pos() {
            let at = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0) * len as f32;
            let frac = 1.0 - (pos.y - rect.top()) / rect.height();
            let f = frequency_at(frac, nyquist, log);
            pointed = Some(format!(
                "{}: {}, {} Hz",
                names[c],
                time(at as usize, item.rate),
                grouped(f.round() as usize)
            ));
            let line = [
                egui::pos2(pos.x, rect.top()),
                egui::pos2(pos.x, rect.bottom()),
            ];
            let m = roles.mark_colours();
            painter.line_segment(line, egui::Stroke::new(3.0, m.pointer_under));
            painter.line_segment(line, egui::Stroke::new(1.0, m.pointer));
        }
        let label = format!("Spectrum, {}", names[c].to_ascii_lowercase());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &label));
        ui.add_space(6.0);
    }
    let lines = [
        pointed
            .unwrap_or_else(|| "Point at the spectrum to read the time and the frequency.".into()),
        item.looping.map_or("No loop.".into(), |(a, b)| {
            format!(
                "Loop (the black and white lines): from {} to {}",
                time(a as usize, item.rate),
                time(b as usize, item.rate)
            )
        }),
    ];
    for line in lines {
        ui.label(RichText::new(line).color(roles.on_surface_variant));
    }
}

/// The spectrogram's colours named in dB.
fn legend(ui: &mut Ui, roles: &Roles, ramp: [egui::Color32; 3]) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Level").color(roles.on_surface_variant));
        for db in LEGEND_DB {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
            ui.painter().rect_filled(
                rect,
                egui::CornerRadius::same(3),
                level_colour(db as f32, ramp),
            );
            ui.painter().rect_stroke(
                rect,
                egui::CornerRadius::same(3),
                egui::Stroke::new(1.0, roles.outline),
                egui::StrokeKind::Inside,
            );
            ui.label(if db == 0 {
                "0 dB, full scale".to_string()
            } else {
                format!("{db} dB")
            });
        }
    });
}

/// The stream's regions as the format has them: 3DS streams normally have none.
fn regions(ui: &mut Ui, roles: &Roles, pane: &AudioPane) {
    let Some(open) = pane.open.as_ref() else {
        return;
    };
    heading(ui, "Regions");
    let regions = open.file.as_ref().and_then(|f| f.regions.as_ref());
    let line = match (open.holder, regions) {
        (Holder::Wave, _) => Some("A wave has no regions: only streams can have them.".to_string()),
        (_, None) => Some("This stream has no regions.".to_string()),
        (_, Some(r)) if r.is_empty() => Some("This stream's region table is empty.".to_string()),
        (_, Some(r)) => {
            ui.label(
                RichText::new(format!(
                    "{}, shown as their raw bytes",
                    count(r.len(), "region", "regions")
                ))
                .color(roles.on_surface_variant),
            );
            egui::Grid::new("audio-expert-regions")
                .num_columns(2)
                .spacing([16.0, 4.0])
                .striped(true)
                .show(ui, |ui| {
                    for (i, entry) in r.iter().enumerate() {
                        ui.label(i.to_string());
                        let hex: Vec<String> =
                            entry.iter().take(16).map(|b| format!("{b:02X}")).collect();
                        let more = if entry.len() > 16 { " …" } else { "" };
                        ui.label(RichText::new(format!("{}{more}", hex.join(" "))).monospace());
                        ui.end_row();
                    }
                });
            None
        }
    };
    if let Some(line) = line {
        ui.label(RichText::new(line).color(roles.on_surface_variant));
    }
}

/// The File tab: sections, blocks and seek table, header, what writing back keeps, what plays
/// the file, and its first bytes.
fn file_tab(ui: &mut Ui, roles: &Roles, pane: &mut AudioPane, threads: bool) {
    let played = pane
        .played_by(threads)
        .map(|r| r.map(<[String]>::to_vec).map_err(str::to_string));
    let looking = played.is_none();
    if looking {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(50));
    }
    let Some(open) = pane.open.as_ref() else {
        return;
    };
    let stream = open.holder == Holder::Stream;
    let Some(file) = open.file.as_ref() else {
        ui.label(RichText::new("This file cannot be read.").color(roles.warning));
        return;
    };
    heading(ui, "Sections");
    egui::Grid::new("audio-expert-sections")
        .num_columns(3)
        .spacing([16.0, 4.0])
        .striped(true)
        .show(ui, |ui| {
            for title in ["Section", "Offset", "Size"] {
                ui.label(RichText::new(title).color(roles.on_surface_variant));
            }
            ui.end_row();
            for s in &file.sections {
                ui.label(RichText::new(&s.name).monospace());
                ui.label(format!("0x{:X}", s.offset));
                ui.label(format!("0x{:X}, {}", s.size, bytes_text(s.size)));
                ui.end_row();
            }
        });
    ui.add_space(10.0);
    heading(ui, "Blocks");
    match open.facts.as_ref().filter(|_| stream) {
        Some(f) => {
            let block = citrustool::front::audio::block_samples(f).map_or(String::new(), |s| {
                format!("{} samples", grouped(s as usize))
            });
            facts(
                ui,
                roles,
                "audio-expert-blocks",
                &[
                    (
                        "Layout",
                        format!(
                            "{} blocks of {}",
                            f.blocks,
                            bytes_text(f.block_size as usize)
                        ),
                    ),
                    ("A block holds", block),
                    ("Last block", bytes_text(f.last_block as usize)),
                    (
                        "Seek table",
                        match f.seek_entries {
                            0 => "none".into(),
                            1 => "1 entry".into(),
                            n => format!("{n} entries"),
                        },
                    ),
                ],
            );
        }
        None => {
            let line = if stream {
                "The stream's header cannot be read."
            } else {
                "A wave is one piece: it has no blocks and no seek table."
            };
            ui.label(RichText::new(line).color(roles.on_surface_variant));
        }
    }
    ui.add_space(10.0);
    heading(ui, "Header");
    let mut head = &file.head[..];
    if citrustool_audio::golf::is(head) {
        // behind its checksum
        head = &head[4..];
    }
    let magic = head
        .get(..4)
        .filter(|m| m.iter().all(u8::is_ascii_graphic))
        .map_or("none".into(), |m| String::from_utf8_lossy(m).into_owned());
    let order = match head.get(4..6) {
        Some([0xFF, 0xFE]) => "little endian",
        Some([0xFE, 0xFF]) => "big endian",
        _ => "unknown",
    };
    let mut rows = vec![("Magic", magic), ("Byte order", order.to_string())];
    if let Some(v) = head.get(8..12) {
        rows.push((
            "Version",
            format!("0x{:08X}", u32::from_le_bytes([v[0], v[1], v[2], v[3]])),
        ));
    }
    rows.push(("Kind", holder_word(open.holder).to_string()));
    rows.push(("Size", bytes_text(file.size)));
    facts(ui, roles, "audio-expert-header", &rows);
    let facts_here = open.facts.as_ref().filter(|_| stream);
    if facts_here.is_some() || !stream {
        ui.add_space(10.0);
        heading(ui, "Writing back");
        ui.add(egui::Label::new(writing_back(facts_here)).wrap());
    }
    ui.add_space(10.0);
    heading(ui, "Played by");
    match &played {
        None => {
            ui.label(RichText::new("Looking for what plays it…").color(roles.on_surface_variant));
        }
        Some(Err(why)) => {
            ui.label(RichText::new(why).color(roles.warning));
        }
        Some(Ok(list)) if list.is_empty() => {
            let line = if stream {
                "No sound archive in this project names this stream."
            } else {
                "Nothing in this project is known to play this wave."
            };
            ui.label(RichText::new(line).color(roles.on_surface_variant));
        }
        Some(Ok(list)) => {
            for who in list {
                ui.label(who);
            }
        }
    }
    ui.add_space(10.0);
    heading(ui, "Bytes, start of file");
    hex_lines(ui, &file.head, 16, 8);
}

#[cfg(test)]
mod tests {
    use egui_kittest::kittest::Queryable;

    use eframe::egui;

    use super::super::audio::tests::{expert, files_harness, open_town, with_shop};
    use super::super::tests::{Fixture, fixture};
    use crate::audio::StreamTab;
    use citrustool_audio::testing::STREAM;

    type H = egui_kittest::Harness<'static, crate::state::GuiState>;

    #[test]
    fn every_view_renders_in_light() {
        use super::super::tests::{assert_reads_in_light, click_button, to_light};
        let f = fixture();
        // the simple view, then the stream's expert tabs
        let mut h = open_town(&f);
        to_light(&mut h);
        assert_reads_in_light(&h, &["town", "Music, loops"]);
        expert(&mut h);
        for t in StreamTab::ALL {
            click_button(&mut h, t.label());
            assert_eq!(tab(&h), t);
            assert_reads_in_light(&h, &[t.label()]);
        }
        // the sound archive's expert tabs
        let f = fixture();
        let mut h = archive_expert(&f, 0);
        to_light(&mut h);
        for t in crate::audio::ArchiveTab::ALL {
            click_button(&mut h, t.label());
            assert_reads_in_light(&h, &[t.label()]);
        }
    }

    /// town.bcstm in the expert view of a 1440 × 900 window.
    fn town_expert(f: &Fixture) -> H {
        let mut h = open_town(f);
        expert(&mut h);
        h
    }

    fn tab(h: &H) -> StreamTab {
        h.state().audio_panes[0].tab
    }

    fn ctrl_tab(h: &mut H, shift: bool) {
        let m = if shift {
            crate::keys::ALWAYS_CTRL | egui::Modifiers::SHIFT
        } else {
            crate::keys::ALWAYS_CTRL
        };
        h.key_press_modifiers(m, egui::Key::Tab);
        h.run();
    }

    #[test]
    fn tabs_cycle() {
        let f = fixture();
        let mut h = town_expert(&f);
        h.get_by_label("Wave and stream");
        h.get_by_label("Spectrum and regions");
        assert_eq!(tab(&h), StreamTab::Wave);
        ctrl_tab(&mut h, false);
        assert_eq!(tab(&h), StreamTab::Spectrum);
        ctrl_tab(&mut h, false);
        assert_eq!(tab(&h), StreamTab::File);
        ctrl_tab(&mut h, false);
        assert_eq!(tab(&h), StreamTab::Wave);
        ctrl_tab(&mut h, true);
        assert_eq!(tab(&h), StreamTab::File);
        h.get_by_label("Wave and stream").click();
        h.run();
        assert_eq!(tab(&h), StreamTab::Wave);
        // a sound archive has its own tabs
        h.get_by_label("Simple").click();
        h.run();
        h.get_by_label("game.bcsar").click();
        h.run();
        expert(&mut h);
        assert!(h.query_by_label("Spectrum and regions").is_none());
        h.get_by_label("Sounds");
        h.get_by_label("Waves, 3");
    }

    #[test]
    fn loop_snap_to_block() {
        let f = fixture();
        let mut h = town_expert(&f);
        let set = |h: &mut H, at: usize| {
            h.state_mut().audio_panes[0].form().unwrap().loop_range.0 = at;
            h.run();
            h.state_mut().audio_panes[0].form().unwrap().loop_range.0
        };
        // the sample loops from a block start
        h.get_by_label("Aligned: yes, the loop starts on block 2 (14,336 samples a block)");
        assert_eq!(set(&mut h, 20_000), 20_000);
        h.get_by_label("Aligned: no, written at 28,672 (the next block start)");
        h.get_by_label("Snap to block").click();
        h.run();
        assert!(h.state().audio_panes[0].open.as_ref().unwrap().snap);
        // the nearest block start
        assert_eq!(
            h.state_mut().audio_panes[0].form().unwrap().loop_range.0,
            14_336
        );
        assert_eq!(set(&mut h, 22_000), 28_672);
        assert_eq!(set(&mut h, 3_000), 0);
        h.get_by_label("Aligned: yes, the loop starts on block 1 (14,336 samples a block)");
        // a trim start moves the written loop: the block counts from there
        h.state_mut().audio_panes[0].form().unwrap().trim.0 = 1_000;
        assert_eq!(set(&mut h, 20_000), 15_336);
        h.get_by_label("Aligned: yes, the loop starts on block 2 (14,336 samples a block)");
        // and never before it
        assert_eq!(set(&mut h, 500), 1_000);
        h.get_by_label("Snap to block").click();
        h.run();
        assert_eq!(set(&mut h, 20_000), 20_000);
        h.get_by_label("Aligned: no, written at 28,672 (the next block start)");
    }

    #[test]
    fn levels_shown_per_channel() {
        let f = fixture();
        let h = town_expert(&f);
        let levels = h.state().audio_panes[0]
            .source_levels()
            .expect("levels of the shown channels")
            .to_vec();
        assert_eq!(levels.len(), 2);
        // a tone of 9,000 of 32,768
        assert!(
            (-12.0..-10.0).contains(&levels[0].peak_db),
            "{:?}",
            levels[0]
        );
        for (name, l) in ["Left", "Right"].iter().zip(&levels) {
            h.get_by_label(&super::level_line(name, l));
        }
        h.get_by_label("Waveform with the edits, left");
        h.get_by_label("Waveform with the edits, right");
    }

    #[test]
    fn adpcm_table_per_channel() {
        let f = fixture();
        let h = town_expert(&f);
        let bytes = std::fs::read(f.dir.path().join("project").join(STREAM)).unwrap();
        let facts = citrustool_audio::inspect::stream_facts(&bytes).unwrap();
        assert_eq!(facts.adpcm.len(), 2);
        h.get_by_label("Stream info");
        h.get_by_label("DSP-ADPCM");
        h.get_by_label("Channel 1, ADPCM");
        h.get_by_label("Channel 2, ADPCM");
        for c in &facts.adpcm {
            let rows = super::coef_rows(&c.coefs);
            for row in &rows {
                assert!(h.get_all_by_label(row).count() >= 1, "{row}");
            }
            assert!(
                h.get_all_by_label(&format!("0x{:02X}", c.pred_scale))
                    .count()
                    >= 1,
                "pred/scale"
            );
        }
        assert_eq!(h.get_all_by_label("Pred/scale").count(), 2);
        assert_eq!(h.get_all_by_label("Loop pred/scale").count(), 2);
    }

    /// Steps `h` until the spectrogram of its item is done.
    fn spectrum_done(h: &mut H) -> crate::audio::Spectra {
        for _ in 0..500 {
            if let Some(Some(done)) = h.state().audio_panes[0].spectra() {
                h.run();
                return done;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            h.step();
        }
        panic!("the spectrum never came");
    }

    /// The colours of the vertical lines over the left spectrum while the pointer is on it.
    fn pointer_lines(theme: egui::Theme) -> Vec<(f32, egui::Color32)> {
        let f = fixture();
        let mut h = town_expert(&f);
        h.state_mut().theme = theme.into();
        h.ctx.set_theme(theme);
        h.state_mut().model_threads = true;
        ctrl_tab(&mut h, false);
        spectrum_done(&mut h).expect("a spectrum");
        let spectrum = h.get_by_label("Spectrum, left").rect();
        h.hover_at(spectrum.center());
        h.run();
        h.output()
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::LineSegment {
                    points: [a, b],
                    stroke,
                } if (a.x - spectrum.center().x).abs() < 1.0 && a.x == b.x => {
                    Some((stroke.width, stroke.color))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_spectrum_pointer_is_white_over_black_in_both_themes() {
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let lines = pointer_lines(theme);
            assert_eq!(
                lines,
                [(3.0, egui::Color32::BLACK), (1.0, egui::Color32::WHITE)],
                "{theme:?}"
            );
        }
    }

    /// The spectrum's textures of the first audio pane.
    fn spectrum_textures(h: &H) -> Vec<egui::TextureId> {
        h.state().audio_panes[0]
            .open
            .as_ref()
            .and_then(|o| o.spectrum.as_ref())
            .and_then(|r| r.textures.as_ref())
            .map(|(.., t)| t.iter().map(|t| t.id()).collect())
            .unwrap_or_default()
    }

    #[test]
    fn a_new_seed_redraws_the_spectrum() {
        let f = fixture();
        let mut h = town_expert(&f);
        h.state_mut().theme = egui::ThemePreference::Light;
        h.ctx.set_theme(egui::Theme::Light);
        h.state_mut().model_threads = true;
        ctrl_tab(&mut h, false);
        spectrum_done(&mut h).expect("a spectrum");
        let before = spectrum_textures(&h);
        assert!(!before.is_empty());
        // the ramp follows the seed: its pictures are made again in the new colours
        h.state_mut().set_seed(4);
        h.run();
        let after = spectrum_textures(&h);
        assert!(!after.is_empty());
        assert!(
            before.iter().all(|id| !after.contains(id)),
            "{before:?} {after:?}"
        );
    }

    #[test]
    fn the_spectrum_lies_on_the_dark_surface_in_both_themes() {
        let f = fixture();
        let mut h = town_expert(&f);
        h.state_mut().model_threads = true;
        ctrl_tab(&mut h, false);
        spectrum_done(&mut h).expect("a spectrum");
        let mut pictures = Vec::new();
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            h.state_mut().theme = theme.into();
            h.ctx.set_theme(theme);
            h.run();
            let dark = super::super::tests::roles_in(&h.ctx, egui::Theme::Dark);
            let picture = h.get_by_label("Spectrum, left").rect();
            let drawn = super::super::tests::painted_rects(&h.output().shapes);
            let ground = drawn
                .iter()
                .filter(|(rect, c)| c.a() == 255 && rect.contains_rect(picture))
                .min_by(|a, b| a.0.area().total_cmp(&b.0.area()))
                .unwrap();
            assert_eq!(ground.1, dark.surface, "{theme:?}");
            // silence is the ground itself, and the legend's first colour
            let quiet = drawn
                .iter()
                .filter(|(rect, c)| rect.width() == 14.0 && *c == dark.surface)
                .count();
            assert_eq!(quiet, 1, "{theme:?}");
            pictures.push(spectrum_textures(&h));
        }
        assert_eq!(pictures[0], pictures[1], "the same picture in both themes");
    }

    #[test]
    fn the_tree_stands_beside_its_bar() {
        let f = fixture();
        let h = archive_expert(&f, 0);
        let filter = h.get_by_label("Filter").rect();
        let row = h.get_by_label("STRM_X").rect();
        let gutter = crate::theme::SCROLL_GUTTER;
        assert!(
            row.right() <= filter.right() - gutter + 0.5,
            "{row:?} {filter:?}"
        );
    }

    #[test]
    fn the_loop_is_a_switch_and_the_gain_the_kits_slider() {
        use egui::accesskit::Role;
        let f = fixture();
        let mut h = town_expert(&f);
        let on = |h: &H| {
            let pane = &h.state().audio_panes[0];
            pane.open.as_ref().unwrap().form.as_ref().unwrap().looping
        };
        assert!(on(&h));
        h.get_by_role_and_label(Role::Switch, "Loop").click();
        h.run();
        assert!(!on(&h));
        let gain = h.get_by_role_and_label(Role::Slider, "Gain").rect();
        assert_eq!(gain.height(), crate::look::SIZE.chip);
    }

    #[test]
    fn the_expert_view_is_reached_whole_in_a_small_window() {
        for (file, tab, labels) in [
            (STREAM, 0, &["Apply edits", "Import"][..]),
            (STREAM, 2, &["Played by"][..]),
            (citrustool_audio::testing::ARCHIVE, 1, &["Import"][..]),
        ] {
            let f = fixture();
            super::super::audio::tests::with_audio(&f);
            let mut state = super::super::tests::state_at(&f, "project/");
            state.sync_form();
            state.open_files(Some(file.into()));
            state.tick();
            let small = egui::vec2(640.0, 420.0);
            let mut h = super::super::tests::harness_sized(state, 0.25, small);
            h.run_steps(4);
            {
                let pane = &mut h.state_mut().audio_panes[0];
                pane.expert = true;
                pane.tab = StreamTab::ALL[tab];
                pane.archive_tab = crate::audio::ArchiveTab::ALL[tab.min(1)];
            }
            h.run_steps(6);
            for label in labels {
                super::super::audio::tests::wheel_to(&mut h, label);
            }
        }
    }

    #[test]
    fn the_question_about_other_tracks_renders_in_light() {
        use super::super::tests::{assert_reads_in_light, to_light};
        let f = fixture();
        with_shop(&f);
        let mut h = files_harness(&f);
        h.set_size(eframe::egui::vec2(1440.0, 1200.0));
        h.run();
        h.get_by_label("shop.bcstm").click();
        h.run();
        let file = f.dir.path().join("piece.wav");
        let c = citrustool_audio::testing::tone(20_000, 22_050, 500.0, 8000.0);
        std::fs::write(&file, citrustool_audio::wav::write(22_050, &[c], None)).unwrap();
        h.state_mut().audio_panes[0]
            .open
            .as_mut()
            .unwrap()
            .pending_file = Some(file);
        to_light(&mut h);
        assert_reads_in_light(&h, &["goes into track 1", "Keep them", "Cancel"]);
    }

    #[test]
    fn spectrogram_runs_off_thread_and_cancels_on_switch() {
        let f = fixture();
        let mut h = town_expert(&f);
        h.state_mut().model_threads = true;
        ctrl_tab(&mut h, false);
        assert_eq!(tab(&h), StreamTab::Spectrum);
        let done = spectrum_done(&mut h).expect("a spectrum");
        assert_eq!(done.len(), 2);
        h.get_by_label("Spectrum, left");
        h.get_by_label("Spectrum, right");
        h.get_by_label("-96 dB");
        h.get_by_label("0 dB, full scale");
        h.get_by_label("Log scale");
        // a run that works until it is told to stop: the frames go on meanwhile
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = {
            let pane = &mut h.state_mut().audio_panes[0];
            pane.open.as_mut().unwrap().spectrum = None;
            pane.start_spectrum_with(true, move |_, _, go_on| {
                while go_on() {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                tx.send(()).ok();
                None
            });
            pane.open
                .as_ref()
                .unwrap()
                .spectrum
                .as_ref()
                .unwrap()
                .cancel
                .clone()
        };
        h.run();
        h.get_by_label("Working out the spectrum…");
        assert!(rx.try_recv().is_err(), "it still works");
        // another tab cancels it
        ctrl_tab(&mut h, false);
        assert_eq!(tab(&h), StreamTab::File);
        assert!(cancel.load(std::sync::atomic::Ordering::Relaxed));
        rx.recv_timeout(std::time::Duration::from_secs(5))
            .expect("the run stopped");
        assert!(h.state().audio_panes[0].spectra().is_none());
        // so does another item or file
        ctrl_tab(&mut h, true);
        let cancel = h.state().audio_panes[0]
            .open
            .as_ref()
            .unwrap()
            .spectrum
            .as_ref()
            .map(|s| s.cancel.clone())
            .expect("a run for the item");
        h.state_mut().audio_panes[0].choose(citrustool_audio::testing::ARCHIVE);
        assert!(cancel.load(std::sync::atomic::Ordering::Relaxed));
    }

    #[test]
    fn leaving_for_another_file_cancels_the_spectrum() {
        let f = fixture();
        let mut h = town_expert(&f);
        h.state_mut().audio_panes[0].tab = StreamTab::Spectrum;
        h.state_mut().audio_panes[0].start_spectrum_with(true, |_, _, go_on| {
            while go_on() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            None
        });
        let cancel = h.state().audio_panes[0]
            .open
            .as_ref()
            .unwrap()
            .spectrum
            .as_ref()
            .unwrap()
            .cancel
            .clone();
        h.run();
        assert!(!cancel.load(std::sync::atomic::Ordering::Relaxed));
        // a file that is not audio
        h.state_mut().files.as_mut().unwrap().selected = Some("0000/romfs/notes.txt".into());
        h.run();
        assert!(cancel.load(std::sync::atomic::Ordering::Relaxed));
    }

    #[test]
    fn no_regions_line() {
        let f = fixture();
        let mut h = town_expert(&f);
        ctrl_tab(&mut h, false);
        h.get_by_label("Regions");
        h.get_by_label("This stream has no regions.");
    }

    /// The file's bytes begin with its checksum, as the sections say.
    #[test]
    fn a_mario_golf_file_shows_its_first_bytes() {
        let f = fixture();
        let mut h = files_harness(&f);
        h.set_size(egui::vec2(1440.0, 900.0));
        h.run();
        let path = f.dir.path().join("project").join(STREAM);
        let golf = citrustool_audio::golf::wrapped(&std::fs::read(&path).unwrap()).unwrap();
        std::fs::write(&path, &golf).unwrap();
        h.get_by_label("town.bcstm").click();
        h.run();
        expert(&mut h);
        ctrl_tab(&mut h, true);
        assert_eq!(tab(&h), StreamTab::File);
        let first: Vec<String> = golf[..8].iter().map(|b| format!("{b:02X}")).collect();
        h.get_by_label_contains(&format!("0000  {}", first.join(" ")));
        h.get_by_label("Checksum");
    }

    #[test]
    fn file_tab_sections_and_seek() {
        let f = fixture();
        let mut h = town_expert(&f);
        ctrl_tab(&mut h, true);
        assert_eq!(tab(&h), StreamTab::File);
        let facts = h.state().audio_panes[0]
            .open
            .as_ref()
            .unwrap()
            .facts
            .clone()
            .unwrap();
        for name in [
            "Sections",
            "INFO",
            "SEEK",
            "DATA",
            "Blocks",
            "Writing back",
            "Played by",
        ] {
            h.get_by_label(name);
        }
        h.get_by_label("Seek table");
        h.get_by_label(&format!("{} entries", facts.seek_entries));
        h.get_by_label(&format!("{} blocks of 8,192 B", facts.blocks));
        h.get_by_label_contains("Writing back keeps the codec, the rate, the channels");
        h.get_by_label("No sound archive in this project names this stream.");
        h.get_by_label("Bytes, start of file");
        h.get_by_label_contains("0000  43 53 54 4D");
    }

    #[test]
    fn played_by_names_the_archive_sounds() {
        let f = fixture();
        // the sample archive's stream sound STRM_X names stream/x.bcstm
        super::super::audio::tests::with_audio(&f);
        let project = f.dir.path().join("project");
        let x = project.join("0000/romfs/Sound/stream/x.bcstm");
        std::fs::copy(project.join(STREAM), &x).unwrap();
        let mut h = files_harness(&f);
        h.set_size(egui::vec2(1440.0, 900.0));
        h.run();
        h.get_by_label("x.bcstm").click();
        h.run();
        expert(&mut h);
        ctrl_tab(&mut h, true);
        h.get_by_label("game.bcsar, STRM_X");
    }

    #[test]
    fn the_pane_exports_and_imports_this_file() {
        let f = fixture();
        let mut harness = files_harness(&f);
        // tall enough for the folder transfer at the foot of the Wave and stream tab
        harness.set_size(eframe::egui::vec2(1440.0, 1200.0));
        harness.run();
        harness.get_by_label("town.bcstm").click();
        harness.run();
        // the folder transfer is in the expert view
        assert!(harness.query_by_label("Export").is_none());
        expert(&mut harness);
        harness.get_by_label("Export").click();
        harness.run();
        let wav = f
            .dir
            .path()
            .join("project audio/town.bcstm/0000/romfs/Sound/stream/town.wav");
        assert!(wav.is_file());
        let c = citrustool_audio::testing::tone(20_000, 22_050, 500.0, 8000.0);
        std::fs::write(&wav, citrustool_audio::wav::write(22_050, &[c], None)).unwrap();
        harness.get_by_label("Import").click();
        harness.run();
        harness.get_by_label_contains("1 change ready");
        super::super::tests::make_stale(&mut harness);
        harness.get_by_label("Apply").click();
        harness.run();
        let pane = &harness.state().audio_panes[0];
        assert!(pane.open.as_ref().unwrap().changed);
        harness.get_by_label("Play original");
        // the explorer reads the files again after a write, without a Refresh
        assert_ne!(
            super::super::tests::changed_files(&mut harness),
            super::super::tests::STALE
        );
        super::super::tests::make_stale(&mut harness);
        harness.get_by_label("Restore original").click();
        harness.run();
        assert_ne!(
            super::super::tests::changed_files(&mut harness),
            super::super::tests::STALE
        );
    }

    #[test]
    fn the_expert_waveform_zooms_in_and_out() {
        let f = fixture();
        let mut harness = files_harness(&f);
        harness.get_by_label("town.bcstm").click();
        harness.run();
        harness
            .get_by_role_and_label(eframe::egui::accesskit::Role::Button, "Expert")
            .click();
        harness.run();
        let view = |h: &egui_kittest::Harness<'static, crate::state::GuiState>| {
            h.state().audio_panes[0].open.as_ref().unwrap().view
        };
        assert_eq!(view(&harness), None);
        harness.get_by_label("Zoom in").click();
        harness.run();
        let (a, b) = view(&harness).expect("zoomed in");
        let len = harness.state_mut().audio_panes[0].source().unwrap().len();
        assert_eq!(b - a, (len as f32 * 0.25).round() as usize);
        assert!((a..b).contains(&(len / 2)));
        // a click in the zoomed waveform lands inside the part shown
        harness
            .get_by_label("Waveform with the edits, left")
            .click();
        harness.run();
        let cursor = harness.state().audio_panes[0]
            .open
            .as_ref()
            .unwrap()
            .cursor
            .unwrap();
        assert!(cursor.abs_diff(a + (b - a) / 2) < (b - a) / 50);
        harness.get_by_label("Show all").click();
        harness.run();
        assert_eq!(view(&harness), None);
    }

    #[test]
    fn the_expert_view_applies_edits() {
        let f = fixture();
        let mut harness = files_harness(&f);
        // the expert view in the middle of a full window, as it opened in its own
        harness.set_size(eframe::egui::vec2(1440.0, 900.0));
        harness.run();
        harness.get_by_label("town.bcstm").click();
        harness.run();
        harness
            .get_by_role_and_label(eframe::egui::accesskit::Role::Button, "Expert")
            .click();
        harness.run();
        harness.get_by_label("Play edited").click();
        harness.run();
        assert!(
            harness
                .state()
                .player
                .playing()
                .is_some_and(|(k, _)| k.ends_with("#preview"))
        );
        {
            let state = harness.state_mut();
            let pane = &mut state.audio_panes[0];
            let form = pane.form().unwrap();
            form.trim = (0, 20_000);
            form.looping = false;
        }
        harness.run();
        harness.get_by_label("Apply edits").click();
        harness.run();
        let pane = &harness.state().audio_panes[0];
        let item = &pane.open.as_ref().unwrap().items[0];
        assert_eq!((item.samples, item.looping), (20_000, None));
        harness.get_by_label("Simple").click();
        harness.run();
        assert!(!harness.state().audio_panes[0].expert);
    }

    #[test]
    fn tracks_can_be_chosen_for_listening() {
        let f = fixture();
        with_shop(&f);
        let mut harness = files_harness(&f);
        harness.set_size(eframe::egui::vec2(1440.0, 900.0));
        harness.run();
        harness.get_by_label("shop.bcstm").click();
        harness.run();
        // the tracks are in the expert view
        assert!(harness.query_by_label("Track 2").is_none());
        expert(&mut harness);
        harness
            .get_by_role_and_label(eframe::egui::accesskit::Role::CheckBox, "Track 2")
            .click();
        harness.run();
        assert!(!harness.state().audio_panes[0].listens_to(1));
        harness.get_by_label("Play file").click();
        harness.run();
        // the player gets stereo: track 1 alone
        let pane = &harness.state().audio_panes[0];
        let pcm = pane.open.as_ref().unwrap().pcm.as_ref().unwrap().1.clone();
        let mixed = pane.mixed(&pcm);
        assert_eq!(mixed.len(), 2);
        let alone: Vec<i16> = pcm[0]
            .iter()
            .map(|&v| ((f32::from(v) * 100.0 / 127.0).round()) as i16)
            .collect();
        assert_eq!(mixed[0], alone);
    }

    #[test]
    fn a_whole_piece_asks_before_apply() {
        let f = fixture();
        with_shop(&f);
        let mut harness = files_harness(&f);
        // tall enough for the expert view's folder transfer at its foot
        harness.set_size(eframe::egui::vec2(1440.0, 1400.0));
        harness.run();
        harness.get_by_label("shop.bcstm").click();
        harness.run();
        expert(&mut harness);
        harness.get_by_label("Export").click();
        harness.run();
        let dir = f
            .dir
            .path()
            .join("project audio/shop.bcstm/0000/romfs/Sound/stream");
        assert!(dir.join("shop.track2.wav").is_file());
        let c = citrustool_audio::testing::tone(20_000, 22_050, 500.0, 8000.0);
        std::fs::write(
            dir.join("shop.wav"),
            citrustool_audio::wav::write(22_050, &[c.clone(), c], None),
        )
        .unwrap();
        harness.get_by_label("Import").click();
        harness.run();
        harness.get_by_label("Apply, mute the others").click();
        harness.run();
        let pane = &harness.state().audio_panes[0];
        assert!(pane.open.as_ref().unwrap().changed, "{:?}", pane.status);
        let item = pane.item().unwrap().clone();
        let pcm = pane.audio.pcm(&item).unwrap();
        assert!(pcm[2].iter().all(|&v| v == 0));
    }

    #[test]
    fn the_expert_asks_about_the_other_tracks_for_a_picked_file() {
        let f = fixture();
        with_shop(&f);
        let mut harness = files_harness(&f);
        // tall enough for the question under the buttons of the Wave and stream tab
        harness.set_size(eframe::egui::vec2(1440.0, 1200.0));
        harness.run();
        harness.get_by_label("shop.bcstm").click();
        harness.run();
        harness
            .get_by_role_and_label(eframe::egui::accesskit::Role::Button, "Expert")
            .click();
        harness.run();
        harness.get_by_label("Whole piece");
        let file = f.dir.path().join("piece.wav");
        let c = citrustool_audio::testing::tone(20_000, 22_050, 500.0, 8000.0);
        std::fs::write(&file, citrustool_audio::wav::write(22_050, &[c], None)).unwrap();
        harness.state_mut().audio_panes[0]
            .open
            .as_mut()
            .unwrap()
            .pending_file = Some(file);
        harness.run();
        harness.get_by_label("Keep them").click();
        harness.run();
        let pane = &harness.state().audio_panes[0];
        assert!(pane.open.as_ref().unwrap().pending_file.is_none());
        assert!(pane.open.as_ref().unwrap().changed);
    }

    #[test]
    fn played_by_is_read_off_the_ui_thread() {
        let f = fixture();
        let mut h = town_expert(&f);
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        h.state_mut().audio_panes[0].scan_players_with(true, move |_| {
            rx.recv().ok();
            vec![("/stream/town.bcstm".into(), "test.bcsar, STRM_TOWN".into())]
        });
        // the tab opens while the archives are still read
        ctrl_tab(&mut h, true);
        h.get_by_label("Looking for what plays it…");
        h.get_by_label("Sections");
        tx.send(()).unwrap();
        for _ in 0..500 {
            if h.query_by_label("test.bcsar, STRM_TOWN").is_some() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            h.step();
        }
        panic!("the players never came");
    }

    #[test]
    fn several_tracks_say_which_channels_each_view_shows() {
        let f = fixture();
        with_shop(&f);
        let mut h = files_harness(&f);
        h.set_size(egui::vec2(1440.0, 900.0));
        h.run();
        h.get_by_label("shop.bcstm").click();
        h.run();
        expert(&mut h);
        let line = "The waveforms and the levels show the mix you listen to; the spectrum and the ADPCM state show the 4 stored channels.";
        h.get_by_label(line);
        ctrl_tab(&mut h, false);
        h.get_by_label(line);
        // one track: nothing to tell apart
        let f = fixture();
        let h = town_expert(&f);
        assert!(h.query_by_label_contains("stored channels").is_none());
    }

    /// game.bcsar (with `extra` more wave sounds) in the expert view of a 1440 × 900 window.
    fn archive_expert(f: &Fixture, extra: usize) -> H {
        use citrustool_audio::testing::{ArchiveSpec, csar_bytes, cwar_bytes};
        super::super::audio::tests::with_audio(f);
        let project = f.dir.path().join("project");
        // waves that loop from sample 50 to their end
        let wave = |len| {
            citrustool_audio::cwav::write(
                0x0201_0000,
                16_000,
                &[citrustool_audio::testing::tone(len, 16_000, 300.0, 9000.0)],
                Some((50, len)),
            )
            .unwrap()
        };
        let warc = |len| cwar_bytes(&[wave(len), wave(len + 100)]);
        let bytes = csar_bytes(&ArchiveSpec {
            wave_archives: vec![warc(300), warc(400), warc(500)],
            extra_sounds: extra,
        });
        std::fs::write(project.join(ARCHIVE), bytes).unwrap();
        std::fs::write(project.join(WAR), warc(200)).unwrap();
        let mut h = super::super::tests::harness(super::super::tests::state_at(f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        // tall enough for the whole small tree
        h.set_size(egui::vec2(1440.0, 1200.0));
        h.run();
        h.get_by_label("game.bcsar").click();
        h.run();
        expert(&mut h);
        h
    }

    use citrustool_audio::testing::ARCHIVE;

    const WAR: &str = "0000/romfs/Sound/menu.bcwar";

    fn chosen_item(h: &H) -> citrustool_audio::project::AudioItem {
        h.state().audio_panes[0].item().unwrap().clone()
    }

    #[test]
    fn tree_by_kind_with_counts() {
        let f = fixture();
        let mut h = archive_expert(&f, 0);
        h.get_by_label("Sounds");
        h.get_by_label("File");
        assert!(h.query_by_label("Spectrum and regions").is_none());
        for heading in [
            "Streams, 1",
            "Waves, 3",
            "Sequences, 1",
            "Banks, 1",
            "Wave archives, 3",
            "Groups, 2",
            "Players, 2",
        ] {
            h.get_by_label(heading);
        }
        for row in [
            "STRM_X",
            "SE_WAVE",
            "SE_WAVE_LOUD",
            "SE_WAVE_B",
            "SE_SEQ",
            "BANK_A",
            "BANK_A, 2 waves",
            "SE_WAVE, 2 waves",
            "WARC_2, 2 waves",
            "GROUP_A, 2 items",
            "GROUP_B, 2 items",
            "PLAYER_SE",
            "PLAYER_BGM",
        ] {
            h.get_by_label(row);
        }
        // a kind folds and unfolds
        h.get_by_label("Waves, 3").click();
        h.run();
        assert!(h.query_by_label("SE_WAVE_LOUD").is_none());
        h.get_by_label("Waves, 3").click();
        h.run();
        h.get_by_label("SE_WAVE_LOUD");
        // a wave archive opens on its waves
        assert!(h.query_by_label("SE_WAVE/001").is_none());
        h.get_by_label("SE_WAVE, 2 waves").click();
        h.run();
        h.get_by_label("SE_WAVE/001");
        // the filter shows what matches, with its count
        h.get_by_label("Filter").focus();
        h.run();
        h.get_by_label("Filter").type_text("loud");
        h.run();
        h.get_by_label("Waves, 1");
        h.get_by_label("SE_WAVE_LOUD");
        assert!(h.query_by_label("STRM_X").is_none());
        assert!(h.query_by_label("Streams, 1").is_none());
        // the simple view's list keeps its own filter
        let open = h.state().audio_panes[0].open.as_ref().unwrap();
        assert_eq!(open.filter, "");
        assert_eq!(open.tree.as_ref().unwrap().filter, "loud");
    }

    #[test]
    fn a_sequence_and_a_bank_show_their_listings() {
        let f = fixture();
        let mut h = archive_expert(&f, 0);
        h.get_by_label("SE_SEQ").click();
        h.run();
        h.get_by_label("What it plays");
        h.get_by_label("1 track, 120 BPM, 5 commands, 2 notes");
        h.get_by_label("  0008  note C4, velocity 100, 48 ticks");
        h.get_by_label("Save as MIDI");
        // the tree's row; the sequence's details name the bank too
        h.get_all_by_label("BANK_A").next().unwrap().click();
        h.run();
        h.get_by_label("Instruments");
        h.get_by_label("Program 0:");
        h.get_by_label("Save as SoundFont");
        assert!(h.query_by_label("What it plays").is_none());
    }

    #[test]
    fn sequences_are_saved_as_midi_with_their_soundfont() {
        let f = fixture();
        let mut h = archive_expert(&f, 0);
        let out = f.dir.path().join("mine.mid");
        let font = f.dir.path().join("mine.sf2");
        let pane = &mut h.state_mut().audio_panes[0];
        let path = pane.open.as_ref().unwrap().path.clone();
        pane.save_midi(&path, Some("SE_SEQ"), &out);
        assert!(std::fs::read(&out).unwrap().starts_with(b"MThd"));
        assert!(std::fs::read(&font).unwrap().starts_with(b"RIFF"));
        // a SoundFont that is there already is not written over
        std::fs::write(&font, b"mine").unwrap();
        pane.save_midi(&path, Some("SE_SEQ"), &out);
        assert_eq!(std::fs::read(&font).unwrap(), b"mine");
        assert_eq!(
            pane.status,
            Some(crate::state::Status::Info(
                "Saved mine.mid; mine.sf2 was there already and stays".into()
            ))
        );
        let folder = pane.midi_folder().unwrap();
        assert!(folder.starts_with(f.dir.path()));
        h.state_mut().audio_panes[0].archive_tab = crate::audio::ArchiveTab::File;
        h.run();
        // below the archive's facts
        h.get_by_label("Export MIDI").scroll_to_me();
        h.run();
        h.get_by_label("Export MIDI").click();
        h.run();
        assert!(folder.join("SE_SEQ.mid").is_file() && folder.join("BANK_A.sf2").is_file());
        // once more: the folder may hold what was made from them
        h.get_by_label("Export MIDI").click();
        h.run();
        h.get_by_label_contains("is not empty: move or delete it first");
        // off the UI thread the button gives way until the folder is written
        std::fs::remove_dir_all(&folder).unwrap();
        h.state_mut().model_threads = true;
        h.get_by_label("Export MIDI").click();
        h.run_steps(1);
        let start = std::time::Instant::now();
        while h.state_mut().audio_panes[0].midi_runs() {
            assert!(start.elapsed().as_secs() < 60, "the export hangs");
            h.run_steps(1);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        h.run_steps(3);
        h.get_by_label_contains("Wrote 1 sequence and 1 SoundFont to ");
        assert!(folder.join("songs.txt").is_file());
    }

    #[test]
    fn a_sequence_plays_and_is_saved_as_wav() {
        let f = fixture();
        let mut h = archive_expert(&f, 0);
        h.get_by_label("SE_SEQ").click();
        h.run();
        assert!(h.query_by_label("Waveform of the sequence").is_none());
        let playing = |h: &H| h.state().player.playing().map(|(k, _)| k);
        h.get_by_label("Play").click();
        h.run_steps(3);
        assert!(playing(&h).is_some_and(|k| k.starts_with("song ") && k.ends_with("#SE_SEQ")));
        h.get_by_label("Waveform of the sequence");
        // Pause keeps the place
        h.get_by_label("Pause").click();
        h.run_steps(3);
        assert!(playing(&h).is_none());
        assert!(
            h.state().audio_panes[0]
                .song("SE_SEQ")
                .unwrap()
                .cursor
                .is_some()
        );
        h.get_by_label("Play").click();
        h.run_steps(3);
        assert!(playing(&h).is_some());
        // another row: nothing on screen would stop it
        h.get_all_by_label("BANK_A").next().unwrap().click();
        h.run_steps(3);
        assert!(playing(&h).is_none());
        assert!(h.query_by_label("Waveform of the sequence").is_none());

        let out = f.dir.path().join("mine.wav");
        let state = h.state_mut();
        state.audio_panes[0].save_song("SE_SEQ", &out, &mut state.player, false);
        let wav = std::fs::read(&out).unwrap();
        let wav = citrustool_audio::wav::read(&wav).unwrap();
        assert_eq!(wav.channels.len(), 2);
        assert!(wav.channels[0].iter().any(|v| *v != 0.0));
        // saving does not play it
        assert!(playing(&h).is_none());
        h.get_all_by_label("SE_SEQ").next().unwrap().click();
        h.run_steps(3);
        // what it did stands under its own buttons, once
        assert!(h.state().audio_panes[0].status.is_none());
        let said = h.get_by_label("Saved SE_SEQ as mine.wav").rect();
        assert!(said.top() < h.get_by_label("Save as MIDI").rect().top());
        // the archive changes while it plays: nothing there would stop it any more
        h.get_by_label("Play").click();
        h.run_steps(3);
        assert!(playing(&h).is_some());
        let archive = f.dir.path().join("project").join(ARCHIVE);
        let file = std::fs::File::options().write(true).open(archive).unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(9);
        file.set_modified(later).unwrap();
        h.run_steps(3);
        assert!(playing(&h).is_none());
        // the File tab and the simple view have no control for it
        for leave in [0, 1] {
            let state = h.state_mut();
            state.audio_panes[0].toggle_song("SE_SEQ", &mut state.player, false);
            assert!(playing(&h).is_some());
            match leave {
                0 => h.state_mut().audio_panes[0].archive_tab = crate::audio::ArchiveTab::File,
                _ => h.state_mut().audio_panes[0].expert = false,
            }
            h.run_steps(3);
            assert!(playing(&h).is_none());
        }
        h.get_by_label("Its 1 sequence plays under Expert, Sounds.");
    }

    #[test]
    fn a_sequence_to_be_saved_is_worked_out_though_its_view_is_left() {
        let f = fixture();
        let mut h = archive_expert(&f, 0);
        let sung = || citrustool_audio::synth::Heard {
            channels: vec![vec![100; 50]; 2],
            looped: None,
            notes: Vec::new(),
            faded: false,
        };
        type Leave = fn(&mut H);
        let leaves: [Leave; 4] = [
            |h| h.get_all_by_label("BANK_A").next().unwrap().click(),
            |h| h.state_mut().audio_panes[0].archive_tab = crate::audio::ArchiveTab::File,
            |h| h.state_mut().open_files(Some(WAR.into())),
            |h| h.state_mut().back_to_the_path(),
        ];
        for (i, leave) in leaves.into_iter().enumerate() {
            h.state_mut().open_files(Some(ARCHIVE.into()));
            h.state_mut().audio_panes[0].archive_tab = crate::audio::ArchiveTab::Sounds;
            h.run_steps(3);
            h.get_all_by_label("SE_SEQ").next().unwrap().click();
            h.run_steps(3);
            let out = f.dir.path().join(format!("left{i}.wav"));
            let slot = h.state_mut().audio_panes[0].song_waiting("SE_SEQ", Some(out.clone()));
            h.run_steps(3);
            leave(&mut h);
            h.run_steps(3);
            assert!(!slot.0.is_cancelled() && h.state().is_busy(), "{i}");
            *slot.1.lock().unwrap() = Some(Ok(sung()));
            // the window goes on counting, whatever it shows
            crate::close_step(h.state_mut(), false);
            assert!(out.is_file() && !h.state().is_busy(), "{i}");
            // and says what came of it
            h.run_steps(2);
            h.get_by_label(&format!("Saved SE_SEQ as left{i}.wav"));
            // nor does it begin to play then
            assert!(h.state().player.playing().is_none());
        }
        // back at its row it shows again, and Cancel means the save too
        h.state_mut().open_files(Some(ARCHIVE.into()));
        h.state_mut().audio_panes[0].archive_tab = crate::audio::ArchiveTab::Sounds;
        h.run_steps(3);
        let out = f.dir.path().join("never.wav");
        h.get_all_by_label("SE_SEQ").next().unwrap().click();
        h.run_steps(3);
        let slot = h.state_mut().audio_panes[0].song_waiting("SE_SEQ", Some(out.clone()));
        h.get_all_by_label("BANK_A").next().unwrap().click();
        h.run_steps(3);
        h.get_all_by_label("SE_SEQ").next().unwrap().click();
        h.run_steps(3);
        h.get_by_label("Working out how it sounds…");
        h.get_by_label("Cancel").click();
        h.run_steps(3);
        assert!(slot.0.is_cancelled() && !h.state().is_busy());
        assert!(!out.exists());
        // one that cannot be saved says so, wherever one is
        for leave in leaves {
            h.state_mut().open_files(Some(ARCHIVE.into()));
            h.state_mut().audio_panes[0].archive_tab = crate::audio::ArchiveTab::Sounds;
            h.state_mut().status = None;
            h.run_steps(3);
            h.get_all_by_label("SE_SEQ").next().unwrap().click();
            h.run_steps(3);
            let slot = h.state_mut().audio_panes[0].song_waiting("SE_SEQ", Some(out.clone()));
            leave(&mut h);
            h.run_steps(3);
            *slot.1.lock().unwrap() = Some(Err("it plays no note".into()));
            crate::close_step(h.state_mut(), false);
            h.run_steps(3);
            h.get_by_label("Not saved as never.wav: it plays no note");
            // also for whoever comes back when the window has long said something else
            h.state_mut().status = None;
            h.state_mut().open_files(Some(ARCHIVE.into()));
            h.state_mut().audio_panes[0].archive_tab = crate::audio::ArchiveTab::Sounds;
            h.run_steps(3);
            h.get_all_by_label("SE_SEQ").next().unwrap().click();
            h.run_steps(3);
            h.get_by_label("Not saved as never.wav: it plays no note");
            // under no other row, and gone once it is played
            h.get_all_by_label("BANK_A").next().unwrap().click();
            h.run_steps(3);
            assert!(h.query_by_label_contains("Not saved").is_none());
            let state = h.state_mut();
            state.audio_panes[0].toggle_song("SE_SEQ", &mut state.player, false);
            state.player.stop();
            h.get_all_by_label("SE_SEQ").next().unwrap().click();
            h.run_steps(3);
            assert!(h.query_by_label_contains("Not saved").is_none());
        }
        // it takes the place of nothing else that is said there
        let slot = h.state_mut().audio_panes[0].song_waiting("SE_SEQ", Some(out.clone()));
        h.get_all_by_label("BANK_A").next().unwrap().click();
        h.run_steps(3);
        let other = crate::state::Status::Error("Not exported: no room".into());
        h.state_mut().audio_panes[0].status = Some(other.clone());
        *slot.1.lock().unwrap() = Some(Ok(sung()));
        crate::close_step(h.state_mut(), false);
        assert_eq!(h.state().audio_panes[0].status, Some(other));
        h.state_mut().audio_panes[0].status = None;
        std::fs::remove_file(&out).unwrap();
        // while an action runs it waits for its end
        h.state_mut().open_files(Some(ARCHIVE.into()));
        h.run_steps(3);
        h.get_all_by_label("SE_SEQ").next().unwrap().click();
        h.run_steps(3);
        let slot = h.state_mut().audio_panes[0].song_waiting("SE_SEQ", Some(out));
        h.state_mut().back_to_the_path();
        h.run_steps(3);
        let (go, wait) = std::sync::mpsc::channel::<()>();
        h.state_mut().run_now = false;
        h.state_mut().start("verify", move |_| {
            wait.recv().ok();
            anyhow::bail!("not now")
        });
        *slot.1.lock().unwrap() = Some(Err("it plays no note".into()));
        crate::close_step(h.state_mut(), false);
        h.run_steps(2);
        assert!(h.query_by_label_contains("Not saved").is_none());
        go.send(()).unwrap();
        for _ in 0..2000 {
            if h.state().running().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
            h.state_mut().tick();
        }
        h.run_steps(2);
        h.get_by_label("verify: failed. Not saved as never.wav: it plays no note");
    }

    #[test]
    fn a_pause_before_the_samples_are_ready_keeps_the_place() {
        let f = fixture();
        let mut h = archive_expert(&f, 0);
        let state = h.state_mut();
        let pane = &mut state.audio_panes[0];
        for _ in 0..3 {
            pane.toggle_song("SE_SEQ", &mut state.player, false);
            pane.seek_song(9_000, &mut state.player);
            pane.toggle_song("SE_SEQ", &mut state.player, false);
            assert_eq!(pane.song("SE_SEQ").unwrap().cursor, Some(9_000));
            pane.toggle_song("SE_SEQ", &mut state.player, false);
            pane.toggle_song("SE_SEQ", &mut state.player, false);
            assert_eq!(pane.song("SE_SEQ").unwrap().cursor, Some(9_000));
        }
    }

    #[test]
    fn a_sequence_being_worked_out_shows_and_stops() {
        let f = fixture();
        let mut h = archive_expert(&f, 0);
        h.get_by_label("SE_SEQ").click();
        h.run();
        let slot = h.state_mut().audio_panes[0].song_waiting("SE_SEQ", None);
        h.run_steps(3);
        h.get_by_label("Working out how it sounds…");
        assert!(h.query_by_label("Play").is_none());
        h.get_by_label("Cancel").click();
        h.run_steps(3);
        assert!(slot.0.is_cancelled());
        h.get_by_label("Play");
        // one that cannot be played says why
        let slot = h.state_mut().audio_panes[0].song_waiting("SE_SEQ", None);
        *slot.1.lock().unwrap() = Some(Err("it plays no note".into()));
        h.run_steps(3);
        h.get_by_label("Cannot play: it plays no note");
        assert!(h.state().player.playing().is_none());
        // off the UI thread
        h.state_mut().audio_panes[0].song = None;
        h.state_mut().model_threads = true;
        h.run_steps(3);
        h.get_by_label("Play").click();
        let start = std::time::Instant::now();
        while h.state().player.playing().is_none() {
            assert!(start.elapsed().as_secs() < 60, "it hangs");
            h.run_steps(1);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn a_running_midi_export_shows_and_stops() {
        let f = fixture();
        let mut h = archive_expert(&f, 0);
        h.state_mut().audio_panes[0].archive_tab = crate::audio::ArchiveTab::File;
        let slot = h.state_mut().audio_panes[0].midi_waiting();
        h.run_steps(3);
        assert!(h.query_by_label("Export MIDI").is_none());
        h.get_by_label("Writing the MIDI folder…").scroll_to_me();
        h.run_steps(3);
        h.get_by_label("Cancel").click();
        h.run_steps(2);
        assert!(slot.0.is_cancelled());
        *slot.1.lock().unwrap() = Some(crate::state::Status::Info("Stopped".into()));
        h.run_steps(3);
        h.get_by_label("Export MIDI");
        h.get_by_label("Stopped");
    }

    #[test]
    fn sound_details_and_groups() {
        let f = fixture();
        let mut h = archive_expert(&f, 0);
        h.get_by_label("SE_WAVE").click();
        h.run();
        for fact in [
            "0x01000001",
            "wave sound",
            "PLAYER_SE, 4 voices",
            "96 / 127",
            "CWAV, SE_WAVE #0",
            "In groups",
            "GROUP_A",
            "embedded",
            "GROUP_B",
            "link",
        ] {
            h.get_by_label(fact);
        }
        h.get_by_label("Priority");
        h.get_by_label("Pan");
        h.get_by_label("as a balance, the middle at -3 dB");
        // Play, Replace and Save act on the wave the sound plays
        assert_eq!(chosen_item(&h).wave, Some((1, 0)));
        h.get_by_label("Replace the wave");
        h.get_by_label("Save as WAV");
        h.get_by_label("Play").click();
        h.run();
        assert_eq!(
            h.state().player.playing().map(|(k, _)| k),
            Some(chosen_item(&h).key())
        );
        // a stream sound names its stream and plays nothing here
        h.get_by_label("STRM_X").click();
        h.run();
        assert!(h.state().player.playing().is_none());
        h.get_by_label("stream sound");
        h.get_by_label("PLAYER_BGM, 1 voice");
        h.get_by_label("stream/x.bcstm");
        h.get_by_label_contains("a file of its own");
        assert!(h.query_by_label("Replace the wave").is_none());
        // a player, a group
        h.get_by_label("PLAYER_SE").click();
        h.run();
        h.get_by_label("0x04000000");
        h.get_by_label("GROUP_B, 2 items").click();
        h.run();
        h.get_by_label("0x06000001");
        h.get_by_label("2 files");
    }

    #[test]
    fn same_wave_list() {
        let f = fixture();
        let mut h = archive_expert(&f, 0);
        h.get_by_label("SE_WAVE").click();
        h.run();
        h.get_by_label("Uses the same wave");
        h.get_by_label("110");
        // the tree's row comes first
        h.get_all_by_label("SE_WAVE_LOUD").next().unwrap().click();
        h.run();
        h.get_by_label("Uses the same wave");
        h.get_by_label("96");
        // a wave in a wave archive lists the sounds that play it
        h.get_by_label("SE_WAVE, 2 waves").click();
        h.run();
        h.get_by_label("SE_WAVE/000").click();
        h.run();
        h.get_by_label("Sounds that play it");
        h.get_by_label("96");
        h.get_by_label("110");
        assert_eq!(chosen_item(&h).wave, Some((1, 0)));
        // a wave sound of the same CWSD plays its own wave
        h.get_by_label("SE_WAVE/001").click();
        h.run();
        h.get_by_label("Sounds that play it");
        h.get_by_label("90");
        assert!(h.query_by_label("96").is_none());
        assert_eq!(chosen_item(&h).wave, Some((1, 1)));
        h.get_all_by_label("SE_WAVE_B").next().unwrap().click();
        h.run();
        // two notes: its first wave, then the other one; the sounds sharing either are listed
        h.get_by_label("CWAV, SE_WAVE #1");
        h.get_by_label("CWAV, SE_WAVE #0");
        h.get_by_label("96");
        h.get_by_label("110");
        assert_eq!(chosen_item(&h).wave, Some((1, 1)));
        // a wave nothing plays says so
        h.get_by_label("WARC_2, 2 waves").click();
        h.run();
        h.get_by_label("WARC_2/000").click();
        h.run();
        h.get_by_label("No sound plays this wave.");
    }

    #[test]
    fn replace_wave_keeps_id_and_slot() {
        use citrustool_audio::csar;
        use citrustool_audio::testing::ARCHIVE;
        let f = fixture();
        let mut h = archive_expert(&f, 0);
        let path = f.dir.path().join("project").join(ARCHIVE);
        let before = std::fs::read(&path).unwrap();
        h.get_by_label("SE_WAVE").click();
        h.run();
        h.get_by_label("Edit the wave").click();
        h.run();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before,
            "nothing written before the click"
        );
        let wav = f.dir.path().join("new.wav");
        let c = citrustool_audio::testing::tone(9000, 22_050, 500.0, 8000.0);
        std::fs::write(&wav, citrustool_audio::wav::write(22_050, &[c], None)).unwrap();
        // what the button does once the file is picked
        h.state_mut().audio_panes[0].replace_with(&wav);
        h.run();
        let after = std::fs::read(&path).unwrap();
        assert_ne!(after, before);
        let (a, b) = (csar::read(&before).unwrap(), csar::read(&after).unwrap());
        let names = |x: &csar::Archive| -> Vec<Option<String>> {
            x.sounds.iter().map(|s| s.name.clone()).collect()
        };
        // every ID (its place in the tables) and the sound's wave stay
        assert_eq!(names(&a), names(&b));
        assert_eq!(b.sound_waves(&after, &b.sounds[1]), [(1, 0)]);
        // the wave archive changed in the group that embeds it, the other files kept their bytes
        let warc = |x: &csar::Archive, bytes: &[u8]| {
            x.file(bytes, x.wave_archives[1].file).unwrap().to_vec()
        };
        assert_ne!(warc(&a, &before), warc(&b, &after));
        // 7 is GROUP_B, which only links the wave archive
        for id in [0u32, 2, 3, 6, 7] {
            assert_eq!(a.file(&before, id), b.file(&after, id), "file {id}");
        }
        // the wave keeps its slot: wave 0 of the archive, the second one untouched
        let waves_of = |bytes: &[u8]| citrustool_audio::cwar::waves(bytes).unwrap();
        let (old, new) = (warc(&a, &before), warc(&b, &after));
        assert_eq!(waves_of(&old).len(), waves_of(&new).len());
        let second = |w: &[u8]| {
            let (at, size) = waves_of(w)[1];
            w[at..at + size].to_vec()
        };
        assert_eq!(second(&old), second(&new));
        // the view stays on the sound, and the wave still loops
        assert_eq!(chosen_item(&h).wave, Some((1, 0)));
        assert!(chosen_item(&h).looping.is_some(), "the loop is kept");
        h.get_by_label("CWAV, SE_WAVE #0");
        h.get_by_label_contains("Replaced SE_WAVE/000");
    }

    #[test]
    fn tree_rows_keep_their_height_with_large_text() {
        use egui_kittest::kittest::NodeT;
        let f = fixture();
        let mut h = archive_expert(&f, 1000);
        // text taller than the controls' usual height
        h.ctx.all_styles_mut(|s| {
            s.text_styles
                .insert(egui::TextStyle::Button, egui::FontId::proportional(30.0));
        });
        h.run();
        h.get_all_by_label("SE_WAVE").next().unwrap().click();
        h.run();
        h.get_all_by_label("SE_WAVE").next().unwrap().focus();
        h.run();
        for _ in 0..60 {
            h.key_press(egui::Key::ArrowDown);
            h.run();
        }
        h.run();
        let top = h.get_by_label("Filter").rect().max.y;
        let bottom = h.get_by_label_contains(" of 1,").rect().min.y;
        // 60 rows on: SE_EXTRA_0057, in view and focused
        let row = h.get_all_by_label("SE_EXTRA_0057").next().unwrap();
        let r = row.rect();
        assert!(
            r.min.y >= top && r.max.y <= bottom,
            "row at {}..{}, tree {top}..{bottom}",
            r.min.y,
            r.max.y
        );
        assert!(row.accesskit_node().is_focused());
    }

    #[test]
    fn file_tab_sections() {
        let f = fixture();
        let mut h = archive_expert(&f, 0);
        ctrl_tab(&mut h, false);
        for label in [
            "Sections",
            "Header",
            "STRG",
            "INFO",
            "FILE",
            "names",
            "sounds, banks, players, groups",
            "3 wave archives, 1 bank",
            "Counts",
            "IDs never change; a replaced wave keeps its slot; groups that embed it are rebuilt.",
            "Bytes, start of file",
        ] {
            h.get_by_label(label);
        }
        h.get_by_label("CSAR, v0x02030000");
        // the counts per kind
        h.get_by_label("Wave sounds");
        h.get_by_label("Players");
        // Ctrl Tab goes back
        ctrl_tab(&mut h, false);
        h.get_by_label("Waves, 3");
        // a wave archive of its own
        h.get_by_label("Simple").click();
        h.run();
        h.get_by_label("menu.bcwar").click();
        h.run();
        expert(&mut h);
        h.get_by_label("Waves, 2");
        h.get_by_label("menu/001").click();
        h.run();
        h.get_by_label("CWAV, #1");
        ctrl_tab(&mut h, true);
        h.get_by_label("IDs never change; a replaced wave keeps its slot.");
        h.get_by_label("2 waves");
    }

    #[test]
    fn tree_keyboard_and_large_archive_smooth() {
        let f = fixture();
        let mut h = archive_expert(&f, 1000);
        h.get_by_label("Waves, 1,003");
        // the rows are drawn as far as they show, not all 1,002
        let drawn = h.query_all_by_label_contains("SE_EXTRA_").count();
        assert!(drawn > 5 && drawn < 80, "{drawn} rows drawn");
        // every line exactly one row high
        let tops: Vec<f32> = h
            .query_all_by_label_contains("SE_EXTRA_")
            .map(|n| n.rect().min.y)
            .collect();
        let steps: Vec<f32> = tops.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(
            steps.windows(2).all(|w| (w[0] - w[1]).abs() < 0.5),
            "{steps:?}"
        );
        let builds = |h: &H| {
            h.state().audio_panes[0]
                .open
                .as_ref()
                .unwrap()
                .tree
                .as_ref()
                .unwrap()
                .builds
        };
        let at_start = builds(&h);
        for _ in 0..5 {
            h.run();
        }
        assert_eq!(
            builds(&h),
            at_start,
            "the tree is not worked out every frame"
        );
        // the keys walk the rows, and the view follows
        h.get_by_label("SE_WAVE").click();
        h.run();
        h.get_all_by_label("SE_WAVE").next().unwrap().focus();
        h.run();
        for _ in 0..30 {
            h.key_press(egui::Key::ArrowDown);
            h.run();
        }
        h.run();
        use egui_kittest::kittest::NodeT;
        let row = h.get_all_by_label("SE_EXTRA_0027").next().unwrap();
        assert!(row.accesskit_node().is_focused(), "the row has the focus");
        // sound 32: SE_SEQ, SE_WAVE, STRM_X, SE_WAVE_LOUD and SE_WAVE_B come first
        h.get_by_label("0x01000020");
        h.key_press(egui::Key::ArrowUp);
        h.run();
        h.run();
        h.get_by_label("0x0100001F");
        assert_eq!(builds(&h), at_start, "moving does not work it out again");
    }

    /// A stream's, a single wave's and a sound archive's tabs in every look, to
    /// `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_audio_expert_tabs() {
        use super::super::audio::tests::{WAVE, gpu_file, with_audio, with_wave};
        use crate::audio::ArchiveTab;
        use citrustool_audio::testing::ARCHIVE;
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        with_audio(&f);
        with_wave(&f);
        for (look, theme, seed, size) in super::super::tests::looks() {
            let save = |h: &mut H, png: &str| {
                h.run_steps(6);
                h.render()
                    .unwrap()
                    .save(dir.join(format!("{look}audio-expert-{png}.png")))
                    .unwrap();
            };
            for (file, png) in [(STREAM, "stream"), (WAVE, "loose-wave")] {
                let mut h = gpu_file(&f, file, (theme, seed, size));
                h.state_mut().audio_panes[0].expert = true;
                for tab in StreamTab::ALL {
                    h.state_mut().audio_panes[0].tab = tab;
                    let tab = tab.label().replace(' ', "-").to_lowercase();
                    save(&mut h, &format!("{png}-{tab}"));
                }
            }
            let mut h = gpu_file(&f, ARCHIVE, (theme, seed, size));
            h.state_mut().audio_panes[0].expert = true;
            h.run_steps(4);
            let row = h.get_all_by_label("SE_WAVE").next().map(|n| n.rect());
            if let Some(row) = row {
                h.hover_at(row.center());
                h.get_all_by_label("SE_WAVE").next().unwrap().click();
            }
            for tab in ArchiveTab::ALL {
                h.state_mut().audio_panes[0].archive_tab = tab;
                save(&mut h, &format!("archive-{}", tab.label().to_lowercase()));
            }
            // what a sequence plays, and a bank's instruments
            h.state_mut().audio_panes[0].archive_tab = ArchiveTab::Sounds;
            h.run_steps(4);
            for row in ["SE_SEQ", "BANK_A"] {
                // a small window shows only the first rows
                let Some(node) = h.query_all_by_label(row).next() else {
                    continue;
                };
                node.click();
                if row == "SE_SEQ" {
                    h.run_steps(4);
                    let state = h.state_mut();
                    state.audio_panes[0].toggle_song(row, &mut state.player, false);
                }
                save(&mut h, &format!("archive-{}", row.to_lowercase()));
            }
        }
    }
}
