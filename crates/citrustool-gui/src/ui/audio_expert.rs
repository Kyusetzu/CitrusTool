//! The expert view of an audio file, in the file view's middle. A stream or a single wave has
//! three tabs (Wave and stream, Spectrum and regions, File), which Ctrl Tab and Ctrl Shift Tab go
//! through; a sound archive keeps its list of waves beside the chosen one.

use eframe::egui::{self, FontFamily, RichText, Ui};

use super::audio::{
    Marks, apply_buttons, choose_item, item_list, others_question, status_line, used_by, waveform,
};
use super::editor::primary_button;
use super::expert::tab_bar;
use super::texture_expert::{bytes_text, facts, heading};
use super::{outlined, segmented};
use crate::audio::{AudioPane, Listen, StreamTab, frequency_at, level_colour, listen};
use crate::player::Player;
use crate::theme::{MEDIUM, Palette};
use citrustool::front::audio::{holder_word, loop_block_note, time};
use citrustool::front::text::count;
use citrustool_audio::inspect::Levels;
use citrustool_audio::project::{AudioItem, Holder, Placement, Target};

/// Checkboxes for the tracks to listen to and draw; true when one changed.
fn track_row(ui: &mut Ui, p: &Palette, pane: &mut AudioPane, item: &AudioItem) -> bool {
    if item.tracks.len() < 2 {
        return false;
    }
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Listen to").color(p.on_surface_variant));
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
    p: &Palette,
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
    let text = if playing { "Stop" } else { label };
    ui.add(outlined(p, text))
        .on_hover_text(hint)
        .clicked()
        .then_some(if playing { None } else { Some(how) })
}

/// Export and Import of the open file's own WAV folder, with Apply after a check and the last
/// result line; the pane and the expert view both show it.
fn transfer(ui: &mut Ui, p: &Palette, pane: &mut AudioPane) {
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
    let mut job = None;
    ui.horizontal(|ui| {
        if ui
            .add(outlined(p, "Export"))
            .on_hover_text(format!(
                "Write this file's audio as WAV files to {folder}, to edit or replace in any audio program"
            ))
            .clicked()
        {
            job = Some(0);
        }
        if ui
            .add(outlined(p, "Import"))
            .on_hover_text(format!(
                "Check which changed WAVs (or FLAC, OGG, MP3 of the same name) in {folder} replace an item; Apply writes them"
            ))
            .clicked()
        {
            job = Some(1);
        }
        if ready && !ask && primary_button(ui, p, "Apply", "Write the checked audio into the file", true) {
            job = Some(2);
        }
    });
    let mut others = None;
    if ready
        && ask
        && let Some(choice) = apply_buttons(ui, p, true, true)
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
    status_line(ui, p, &pane.status);
}

/// Zooming the expert waveform: in and out around the playhead (else the middle), back to all
/// of it, and which part is shown.
fn zoom_row(
    ui: &mut Ui,
    p: &Palette,
    view: &mut (usize, usize),
    len: usize,
    around: Option<usize>,
    rate: u32,
) {
    let around = around
        .filter(|a| (view.0..=view.1).contains(a))
        .unwrap_or(view.0 + (view.1 - view.0) / 2);
    ui.horizontal(|ui| {
        if ui
            .add(outlined(p, "Zoom in"))
            .on_hover_text("Show a quarter as much, around the playhead (or Ctrl and the wheel)")
            .clicked()
        {
            *view = crate::audio::zoom(*view, len, around, 0.25);
        }
        if ui
            .add_enabled(*view != (0, len), outlined(p, "Zoom out"))
            .clicked()
        {
            *view = crate::audio::zoom(*view, len, around, 4.0);
        }
        if ui
            .add_enabled(*view != (0, len), outlined(p, "Show all"))
            .clicked()
        {
            *view = (0, len);
        }
        if *view != (0, len) {
            ui.label(
                RichText::new(format!("{} – {}", time(view.0, rate), time(view.1, rate)))
                    .color(p.on_surface_variant),
            );
        }
    });
}

/// A sample position named `name`, as a draggable number with its time beside it.
fn sample_field(ui: &mut Ui, name: &str, value: &mut usize, max: usize, rate: u32) {
    let label = ui.label(name);
    ui.add(
        egui::DragValue::new(value)
            .range(0..=max)
            .speed(f64::from(rate) / 200.0),
    )
    .labelled_by(label.id);
    ui.label(RichText::new(time(*value, rate)).small());
}

/// The right column's width in the Wave and stream tab.
const SIDE: f32 = 260.0;

/// The expert view's content, drawn in the file view's middle: the tabs for a stream or a
/// single wave, the list of waves beside the chosen one for an archive. With `threads`, the
/// spectrogram is worked out off the UI thread.
pub(super) fn expert(
    ui: &mut Ui,
    p: &Palette,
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
    if tabbed {
        keys(ui, pane);
    }
    let name = path.rsplit('/').next().unwrap_or(&path).to_string();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(&name)
                .family(FontFamily::Name(MEDIUM.into()))
                .size(18.0),
        );
        ui.label(RichText::new(holder_word(holder)).color(p.on_surface_variant));
    });
    if !tabbed {
        pane.cancel_spectrum();
        ui.add_space(8.0);
        archive_view(ui, p, pane, player, changed);
        return;
    }
    ui.add_space(4.0);
    let tabs = StreamTab::ALL.map(|t| (t, t.label()));
    if let Some(tab) = tab_bar(ui, p, &tabs, pane.tab) {
        pane.tab = tab;
    }
    ui.add_space(6.0);
    let height = ui.available_height() - 8.0;
    match pane.tab {
        StreamTab::Wave => {
            let width = ui.available_width();
            ui.horizontal_top(|ui| {
                let main = (width - SIDE - 3.0 * ui.spacing().item_spacing.x).max(240.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(main, height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(main);
                        egui::ScrollArea::vertical()
                            .id_salt("audio-expert-detail")
                            .max_height(height)
                            .auto_shrink([false, true])
                            .show(ui, |ui| expert_detail(ui, p, pane, player, changed));
                    },
                );
                ui.separator();
                ui.allocate_ui_with_layout(
                    egui::vec2(SIDE.min(ui.available_width()), height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("audio-expert-side")
                            .max_height(height)
                            .auto_shrink([false, true])
                            .show(ui, |ui| info_side(ui, p, pane));
                    },
                );
            });
        }
        StreamTab::Spectrum => {
            egui::ScrollArea::vertical()
                .id_salt("audio-expert-spectrum")
                .max_height(height)
                .auto_shrink([false, true])
                .show(ui, |ui| spectrum_tab(ui, p, pane, threads));
        }
        StreamTab::File => {
            egui::ScrollArea::vertical()
                .id_salt("audio-expert-file")
                .max_height(height)
                .auto_shrink([false, true])
                .show(ui, |ui| file_tab(ui, p, pane, threads));
        }
    }
    // a spectrogram still running is not waited for outside its tab
    if pane.tab != StreamTab::Spectrum {
        pane.cancel_spectrum();
    }
}

/// Ctrl Tab and Ctrl Shift Tab change the tab.
fn keys(ui: &mut Ui, pane: &mut AudioPane) {
    if let Some(step) = super::expert::tab_step(ui) {
        pane.tab = pane.tab.step(step);
    }
}

/// A sound archive (its waves on the left, the chosen one on the right), a wave archive or the
/// banner: today's expert view, until their own tabs come.
fn archive_view(
    ui: &mut Ui,
    p: &Palette,
    pane: &mut AudioPane,
    player: &mut Player,
    changed: bool,
) {
    let list = pane
        .open
        .as_ref()
        .is_some_and(|o| o.holder == Holder::Archive);
    let height = ui.available_height() - 8.0;
    let width = ui.available_width();
    ui.horizontal_top(|ui| {
        if list {
            ui.allocate_ui_with_layout(
                egui::vec2(width * 0.28, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    if let Some(i) = item_list(ui, pane, height - 60.0) {
                        choose_item(pane, player, i);
                    }
                },
            );
            ui.separator();
        }
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), height),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                // the middle of the window may be lower than the markers and the import
                egui::ScrollArea::vertical()
                    .id_salt("audio-expert-detail")
                    .max_height(height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| expert_detail(ui, p, pane, player, changed));
            },
        );
    });
}

fn expert_detail(
    ui: &mut Ui,
    p: &Palette,
    pane: &mut AudioPane,
    player: &mut Player,
    changed: bool,
) {
    let Some(item) = pane.item().cloned() else {
        return;
    };
    ui.label(RichText::new(&item.name).family(FontFamily::Name(MEDIUM.into())));
    ui.label(RichText::new(item.facts_list()).color(p.on_surface_variant));
    if let Some(users) = used_by(&item) {
        ui.add(egui::Label::new(RichText::new(users).small().color(p.on_surface_variant)).wrap());
    }
    let mut relisten = false;
    if track_row(ui, p, pane, &item) {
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
        ui.horizontal(|ui| {
            ui.label(RichText::new("Import into").color(p.on_surface_variant));
            if let Some(t) = segmented(ui, p, &labels, Some(open.import_target)) {
                open.import_target = t;
            }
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
    zoom_row(ui, p, &mut shown, len, playhead.or(cursor), item.rate);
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
            ui.label(RichText::new(&names[c]).small().color(p.on_surface_variant));
        }
        let (response, at) = waveform(
            ui,
            p,
            channel,
            len,
            Some(&mut shown),
            height,
            marks,
            Some(form),
            &label,
        );
        response.on_hover_text(
            "Click to move the playhead; drag the white lines to trim, the coloured ones to move the loop; Ctrl and the wheel zoom, a drag beside the lines moves along",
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
    let block = pane.block_samples().map(|b| b as usize);
    let mut snap_on = pane.open.as_ref().is_some_and(|o| o.snap);
    let snap = &mut snap_on;
    let Some(form) = pane.form() else {
        return;
    };
    ui.add_space(8.0);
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
            ui.checkbox(&mut form.looping, "Loop");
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
                ui.add_enabled(
                    !form.normalise,
                    egui::Slider::new(&mut form.gain_db, -24.0..=12.0).show_value(false),
                )
                .labelled_by(gain.id);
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
            RichText::new(loop_block_note(pane.block_samples()))
                .small()
                .color(p.on_surface_variant),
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
    ui.horizontal(|ui| {
        if let Some(a) = listen_button(
            ui,
            p,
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
            p,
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
                p,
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
            .add(outlined(p, "Reset edits"))
            .on_hover_text("Forget the markers and gain you set here")
            .clicked();
        import = ui
            .add(outlined(p, "Import file…"))
            .on_hover_text(
                "Replace the item with a WAV, FLAC, OGG or MP3: converted to its rate and channels",
            )
            .clicked();
        if changed {
            restore = ui
                .add(outlined(p, "Restore original"))
                .on_hover_text("Put the whole file back as unpacked")
                .clicked();
        }
    });
    others_question(ui, p, pane, player, &item);
    ui.add_space(6.0);
    if primary_button(
        ui,
        p,
        "Apply edits",
        "Write the trim, loop and gain into the file",
        true,
    ) {
        apply = true;
    }
    if let Some(err) = &player.error {
        ui.label(RichText::new(format!("Cannot play: {err}")).color(p.warn));
    }
    ui.add_space(6.0);
    transfer(ui, p, pane);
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

/// "14,336".
fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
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
fn info_side(ui: &mut Ui, p: &Palette, pane: &AudioPane) {
    let Some(open) = pane.open.as_ref() else {
        return;
    };
    let stream = open.holder == Holder::Stream;
    heading(ui, if stream { "Stream info" } else { "Wave info" });
    let Some(f) = open.facts.as_ref() else {
        ui.label(RichText::new("The header cannot be read.").color(p.warn));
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
    facts(ui, p, "audio-expert-info", &rows);
    if let Some(line) = mix_line(pane) {
        ui.add_space(6.0);
        ui.add(egui::Label::new(RichText::new(line).small().color(p.on_surface_variant)).wrap());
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
        ui.label(RichText::new(line).color(p.on_surface_variant));
        return;
    }
    for (c, a) in f.adpcm.iter().enumerate() {
        heading(ui, &format!("Channel {}, ADPCM", c + 1));
        // the coefficients take the column's whole width
        ui.label(RichText::new("Coefs").color(p.on_surface_variant));
        for row in coef_rows(&a.coefs) {
            ui.label(RichText::new(row).monospace().size(11.0));
        }
        egui::Grid::new(("audio-expert-adpcm", c))
            .num_columns(2)
            .spacing([12.0, 4.0])
            .show(ui, |ui| {
                let key = |ui: &mut Ui, k: &str| {
                    ui.label(RichText::new(k).color(p.on_surface_variant));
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

/// The colours of the spectrogram, from quiet to loud: readable in the dark look and in the
/// light Material alike.
fn ramp(p: &Palette) -> [egui::Color32; 3] {
    // light: the tag's pale tone and white would blur the quieter half into the card, so the
    // quiet end is a grey step and the middle lies halfway to the tag's dark tone
    let light = p.on_surface.r() < 128;
    if light {
        [
            p.container_high,
            level_colour(
                -crate::audio::SPECTRUM_RANGE_DB / 4.0,
                [p.audio_tag, p.audio_tag, p.on_audio_tag],
            ),
            p.on_audio_tag,
        ]
    } else {
        [p.container_lowest, p.audio_tag, p.on_audio_tag]
    }
}

/// The levels the legend names.
const LEGEND_DB: [i32; 5] = [-96, -72, -48, -24, 0];

/// The Spectrum and regions tab: one spectrogram per channel, worked out once per item (off the
/// UI thread with `threads`), with its legend in words, then the stream's regions.
fn spectrum_tab(ui: &mut Ui, p: &Palette, pane: &mut AudioPane, threads: bool) {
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
        ui.label(RichText::new(range).color(p.on_surface_variant));
    });
    if let Some(line) = mix_line(pane) {
        ui.add(egui::Label::new(RichText::new(line).small().color(p.on_surface_variant)).wrap());
    }
    ui.add_space(4.0);
    pane.start_spectrum(threads);
    match pane.spectra() {
        None => {
            ui.label(
                RichText::new("The spectrum cannot be worked out: the audio does not decode.")
                    .color(p.warn),
            );
        }
        Some(None) => {
            // words, not a spinner: nothing repaints every frame while it works
            ui.label(RichText::new("Working out the spectrum…").color(p.on_surface_variant));
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }
        Some(Some(Err(why))) => {
            ui.label(RichText::new(format!("No spectrum: {why}")).color(p.warn));
        }
        Some(Some(Ok(spectra))) => spectra_view(ui, p, pane, &item, &spectra),
    }
    ui.add_space(6.0);
    legend(ui, p);
    ui.add_space(12.0);
    regions(ui, p, pane);
}

/// The spectrograms of `item`, their frequency range beside them, the loop as black and white
/// lines (and in words), and what the pointer is on.
fn spectra_view(
    ui: &mut Ui,
    p: &Palette,
    pane: &mut AudioPane,
    item: &AudioItem,
    spectra: &[citrustool_audio::spectrum::Spectrogram],
) {
    let log = pane.log_scale;
    let Some(run) = pane.open.as_mut().and_then(|o| o.spectrum.as_mut()) else {
        return;
    };
    // drawn once per result, scale and look
    if run
        .textures
        .as_ref()
        .is_none_or(|(l, bg, _)| (*l, *bg) != (log, p.container_lowest))
    {
        let textures = spectra
            .iter()
            .enumerate()
            .map(|(c, s)| {
                ui.ctx().load_texture(
                    format!("audio-spectrum-{c}"),
                    crate::audio::spectrum_image(s, log, ramp(p)),
                    egui::TextureOptions::LINEAR,
                )
            })
            .collect();
        run.textures = Some((log, p.container_lowest, textures));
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
        ui.label(RichText::new(&names[c]).small().color(p.on_surface_variant));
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
                p.on_surface_variant,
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
            egui::Stroke::new(1.0, p.outline_variant),
            egui::StrokeKind::Outside,
        );
        let x_of = |s: u32| rect.left() + rect.width() * (s as f32 / len as f32).min(1.0);
        if let Some((a, b)) = item.looping {
            // black under white: seen on any level and in either look
            for x in [x_of(a), x_of(b)] {
                let line = [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())];
                painter.line_segment(line, egui::Stroke::new(3.0, egui::Color32::BLACK));
                painter.line_segment(line, egui::Stroke::new(1.0, egui::Color32::WHITE));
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
            painter.line_segment(
                [
                    egui::pos2(pos.x, rect.top()),
                    egui::pos2(pos.x, rect.bottom()),
                ],
                egui::Stroke::new(1.0, p.on_surface_variant),
            );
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
        ui.label(RichText::new(line).color(p.on_surface_variant));
    }
}

/// The spectrogram's colours named in dB.
fn legend(ui: &mut Ui, p: &Palette) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Level").color(p.on_surface_variant));
        for db in LEGEND_DB {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
            ui.painter().rect_filled(
                rect,
                egui::CornerRadius::same(3),
                level_colour(db as f32, ramp(p)),
            );
            ui.painter().rect_stroke(
                rect,
                egui::CornerRadius::same(3),
                egui::Stroke::new(1.0, p.outline),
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
fn regions(ui: &mut Ui, p: &Palette, pane: &AudioPane) {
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
                .color(p.on_surface_variant),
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
        ui.label(RichText::new(line).color(p.on_surface_variant));
    }
}

/// What writing back keeps of a stream (`stream`) or a wave.
fn writing_back(stream: bool) -> &'static str {
    if stream {
        "Writing back keeps the codec, the rate, the channels, the tracks and the block size. A \
         loop start between blocks moves to the next block start, and the seek table and each \
         channel's ADPCM state are worked out anew."
    } else {
        "Writing back keeps the rate and the channels; each channel's ADPCM state is worked out \
         anew."
    }
}

/// The File tab: sections, blocks and seek table, header, what writing back keeps, what plays
/// the file, and its first bytes.
fn file_tab(ui: &mut Ui, p: &Palette, pane: &mut AudioPane, threads: bool) {
    let looking = pane.played_by(threads).is_none();
    if looking {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(50));
    }
    let Some(open) = pane.open.as_ref() else {
        return;
    };
    let stream = open.holder == Holder::Stream;
    let Some(file) = open.file.as_ref() else {
        ui.label(RichText::new("This file cannot be read.").color(p.warn));
        return;
    };
    heading(ui, "Sections");
    egui::Grid::new("audio-expert-sections")
        .num_columns(3)
        .spacing([16.0, 4.0])
        .striped(true)
        .show(ui, |ui| {
            for title in ["Section", "Offset", "Size"] {
                ui.label(RichText::new(title).color(p.on_surface_variant));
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
                p,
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
            ui.label(RichText::new(line).color(p.on_surface_variant));
        }
    }
    ui.add_space(10.0);
    heading(ui, "Header");
    let head = &file.head;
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
    facts(ui, p, "audio-expert-header", &rows);
    ui.add_space(10.0);
    heading(ui, "Writing back");
    ui.add(egui::Label::new(writing_back(stream)).wrap());
    ui.add_space(10.0);
    heading(ui, "Played by");
    let played = open.played.as_deref().unwrap_or_default();
    if looking {
        ui.label(RichText::new("Looking for what plays it…").color(p.on_surface_variant));
    } else if played.is_empty() {
        let line = if stream {
            "No sound archive in this project names this stream."
        } else {
            "Nothing in this project is known to play this wave."
        };
        ui.label(RichText::new(line).color(p.on_surface_variant));
    } else {
        for who in played {
            ui.label(who);
        }
    }
    ui.add_space(10.0);
    heading(ui, "Bytes, start of file");
    for (n, line) in head.chunks(16).take(8).enumerate() {
        let hex: Vec<String> = line.iter().map(|b| format!("{b:02X}")).collect();
        let text: String = line
            .iter()
            .map(|&b| {
                if b.is_ascii_graphic() || b == b' ' {
                    b as char
                } else {
                    '.'
                }
            })
            .collect();
        ui.label(
            RichText::new(format!("{:04X}  {:<47}  {text}", n * 16, hex.join(" ")))
                .monospace()
                .size(11.0),
        );
    }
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
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT
        } else {
            egui::Modifiers::COMMAND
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
        // a sound archive keeps its list and has no stream tabs
        h.get_by_label("Simple").click();
        h.run();
        h.get_by_label("game.bcsar").click();
        h.run();
        expert(&mut h);
        assert!(h.query_by_label("Spectrum and regions").is_none());
        h.get_by_label("6 of 6 items");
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

    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_stream_expert_tabs() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        let mut h = render_harness(&f, egui::ThemePreference::Dark);
        h.run();
        expert(&mut h);
        for (tab, name) in [
            (StreamTab::Wave, "wave"),
            (StreamTab::Spectrum, "spectrum"),
            (StreamTab::File, "file"),
        ] {
            h.state_mut().audio_panes[0].tab = tab;
            h.run();
            h.run();
            h.render()
                .unwrap()
                .save(dir.join(format!("stage6-audio-expert-{name}.png")))
                .unwrap();
        }
    }

    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_spectrum_in_the_light_theme() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        let mut h = render_harness(&f, egui::ThemePreference::Light);
        // the harness starts in its own theme
        h.ctx.set_theme(egui::ThemePreference::Light);
        h.run();
        expert(&mut h);
        h.state_mut().audio_panes[0].tab = StreamTab::Spectrum;
        h.run();
        h.run();
        h.render()
            .unwrap()
            .save(dir.join("stage6-audio-expert-spectrum-light.png"))
            .unwrap();
    }

    /// town.bcstm in the Files view of a 1440 × 900 GPU harness in `theme`.
    fn render_harness(f: &Fixture, theme: egui::ThemePreference) -> H {
        super::super::audio::tests::with_audio(f);
        let mut state = super::super::tests::state_at(f, "project/");
        state.theme = theme;
        state.sync_form();
        state.open_files(Some(STREAM.into()));
        state.tick();
        egui_kittest::Harness::builder()
            .with_size(egui::vec2(1440.0, 900.0))
            .wgpu()
            .with_accessibility_check(false)
            .with_context_setup(move |ctx| {
                crate::theme::install_fonts(ctx, false);
                crate::theme::install_style(ctx, theme);
            })
            .build_ui_state(
                |ui, state: &mut crate::state::GuiState| super::super::draw(ui, state),
                state,
            )
    }
}
