//! The report of Info, Verify and the other actions: the summary card, the verdict, and the
//! report text with its tones and headings.

use eframe::egui::{self, Color32, FontFamily, Frame, Margin, RichText, Ui};

use crate::scheme::Roles;
use crate::state::{GuiState, Pane, ResultLine, ScrollTo};
use crate::theme::MEDIUM;
use crate::widgets::{chip, outlined};
use citrustool::front::summary::{Ready, Summary};
use citrustool::front::tone::{Tone, exception_suffix};

/// The height of one report line, the same in drawing and in `show_rows` (as for the folder
/// list), so long reports scroll exactly: one and a half monospace sizes.
pub fn report_row_height(style: &egui::Style) -> f32 {
    let size = style
        .text_styles
        .get(&egui::TextStyle::Monospace)
        .map_or(13.0, |font| font.size);
    (size * 1.5).round()
}

/// The colour of a report row of `tone`.
fn tone_colour(roles: &Roles, tone: Tone) -> Color32 {
    match tone {
        Tone::Plain => roles.on_surface,
        Tone::Warn => roles.warning,
        Tone::Error | Tone::Failed => roles.error,
        Tone::Ok => roles.success,
    }
}

/// The least a report's heading has beside its buttons.
const HEADING_MIN: f32 = 120.0;

/// The report pane; `back` names the job card it returns to (Esc), if any.
pub(super) fn report(ui: &mut Ui, state: &mut GuiState, back: Option<&str>) {
    let t = crate::look::of(ui);
    let p = t.roles;
    let jump = state.scroll_to.take();
    let Some(report) = &state.report else {
        return;
    };
    // a report about one entry shows only while that entry is selected
    let selected = state.listing.selected().map(|e| e.path.as_path());
    if report.subject.is_some() && report.subject.as_deref() != selected {
        return;
    }
    let mut clicked = None;
    let mut go_back = false;
    let heading =
        egui::Label::new(RichText::new(report.heading()).family(FontFamily::Name(MEDIUM.into())))
            .truncate();
    let button = |label: &str, narrow: bool| match narrow {
        true => chip(&t, label),
        false => outlined(&t, label),
    };
    let gap = ui.spacing().item_spacing.x;
    let mut labels = vec!["Copy".to_string(), "Top".into(), "Bottom".into()];
    labels.extend(back.map(|job| format!("Back to {job}")));
    let buttons: f32 = labels
        .iter()
        .map(|label| button(label, false).width(ui) + gap)
        .sum();
    let room = ui.available_width() - buttons;
    // under the heading they are chips, which leave the report more room
    let narrow = room < HEADING_MIN;
    // the same ids beside the heading and under it, so a resize keeps the focus
    let id = egui::Id::unique("report-buttons");
    let row = |ui: &mut Ui| {
        if ui.add(button("Copy", narrow)).clicked() {
            ui.ctx().copy_text(report.text());
        }
        if ui.add(button("Top", narrow)).clicked() {
            clicked = Some(ScrollTo::Top);
        }
        if ui.add(button("Bottom", narrow)).clicked() {
            clicked = Some(ScrollTo::Bottom);
        }
        if let Some(leave) = labels.get(3)
            && ui.add(button(leave, narrow)).on_hover_text("Esc").clicked()
        {
            go_back = true;
        }
    };
    if !narrow {
        ui.horizontal(|ui| {
            let size = egui::vec2(room, t.size.button);
            let layout = egui::Layout::left_to_right(egui::Align::Center);
            ui.allocate_ui_with_layout(size, layout, |ui| {
                ui.set_min_size(size);
                ui.add(heading);
            });
            super::scrolled(ui, id, None, |ui| ui.horizontal(row));
        });
    } else {
        ui.add(heading);
        super::scrolled(ui, id, None, |ui| ui.horizontal_wrapped(row));
    }
    ui.add_space(4.0);
    for note in &report.notes {
        ui.label(RichText::new(note).color(p.warning));
    }
    if let Some(summary) = &report.summary {
        summary_card(ui, &p, summary);
        ui.add_space(8.0);
    }
    // the verdict and its count of exceptions read as one line; the count jumps
    // to the first exception
    let suffix = exception_suffix(report.exceptions());
    let verdict = match &report.result {
        ResultLine::None => None,
        ResultLine::Verified => Some(("verified".to_string(), p.success)),
        ResultLine::Problems(problem) => Some((format!("problems found: {problem}"), p.error)),
        ResultLine::Failed(error) => Some((error.clone(), p.error)),
    };
    if let Some((verdict, colour)) = verdict {
        let size = egui::TextStyle::Body.resolve(ui.style()).size;
        let format = |family: FontFamily, color| egui::TextFormat {
            font_id: egui::FontId::new(size, family),
            color,
            ..Default::default()
        };
        let mut job = egui::text::LayoutJob::default();
        let family = if report.result == ResultLine::Verified
            || matches!(report.result, ResultLine::Problems(_))
        {
            FontFamily::Name(MEDIUM.into())
        } else {
            FontFamily::Proportional
        };
        job.append(&verdict, 0.0, format(family, colour));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.label(job);
            if !suffix.is_empty() {
                let link = egui::Button::new(RichText::new(&suffix).color(p.warning).underline())
                    .frame(false);
                if ui
                    .add(link)
                    .on_hover_text("Show the first exception")
                    .clicked()
                {
                    clicked = report.first_exception().map(ScrollTo::Line);
                }
            }
        });
    }
    ui.add_space(8.0);
    // only the visible rows are laid out, so a report of any length draws quickly
    let row = report_row_height(ui.style());
    Frame::new()
        .fill(p.surface_container_low)
        .corner_radius(crate::look::RADIUS.card)
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            // rows sit flush, like lines of text; show_rows reads this spacing too
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut area = egui::ScrollArea::both()
                // in a low window the rows give way, not the pane
                .min_scrolled_height(2.0 * row)
                .auto_shrink(false);
            match jump {
                Some(ScrollTo::Top) => area = area.vertical_scroll_offset(0.0),
                Some(ScrollTo::Bottom) => {
                    area = area.vertical_scroll_offset(row * report.lines.len() as f32);
                }
                Some(ScrollTo::Line(line)) => {
                    area = area.vertical_scroll_offset(row * line as f32);
                }
                None => {}
            }
            area.show_rows(ui, row, report.lines.len(), |ui, rows| {
                // rows are lower than controls, so horizontal rows must not grow to a control
                ui.spacing_mut().interact_size.y = row;
                for i in rows {
                    let tone = report.tones.get(i).copied().unwrap_or(Tone::Plain);
                    let text = if report.is_heading(i) {
                        // section headings in the UI face, at the same row height
                        RichText::new(&report.lines[i])
                            .family(FontFamily::Name(MEDIUM.into()))
                            .color(p.on_surface)
                    } else {
                        RichText::new(&report.lines[i])
                            .monospace()
                            .color(tone_colour(&p, tone))
                    };
                    ui.horizontal(|ui| {
                        ui.set_height(row);
                        ui.label(text);
                    });
                }
            });
        });
    if go_back {
        state.pane = Pane::Job;
    }
    // a jump clicked now is applied on the next frame
    if clicked.is_some() {
        state.scroll_to = clicked;
        ui.ctx().request_repaint();
    }
}

/// The three answers above a title's report: what it is, the emulator, the console.
fn summary_card(ui: &mut Ui, roles: &Roles, summary: &Summary) {
    let tone = |ready: Ready| match ready {
        Ready::Yes => roles.success,
        Ready::No => roles.warning,
        Ready::Unknown => roles.on_surface_variant,
    };
    answer_card(
        ui,
        roles,
        [
            (
                "What",
                summary.title.name.clone(),
                roles.on_surface,
                summary.title.detail(),
            ),
            (
                "Emulator",
                summary.emulator.headline.clone(),
                tone(summary.emulator.ready),
                summary.emulator.reason.clone(),
            ),
            (
                "Console",
                summary.console.headline.clone(),
                tone(summary.console.ready),
                summary.console.reason.clone(),
            ),
        ],
    );
}

/// A card of three answers: label, headline in its tone, and the reason below it.
pub(super) fn answer_card(ui: &mut Ui, roles: &Roles, rows: [(&str, String, Color32, String); 3]) {
    let medium = FontFamily::Name(MEDIUM.into());
    Frame::new()
        .fill(roles.surface_container)
        .corner_radius(crate::look::RADIUS.card)
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::Grid::new("summary")
                .num_columns(2)
                .spacing([24.0, 10.0])
                .show(ui, |ui| {
                    for (label, headline, colour, reason) in rows {
                        ui.label(RichText::new(label).color(roles.on_surface_variant));
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.label(RichText::new(headline).color(colour).family(medium.clone()));
                            if !reason.is_empty() {
                                ui.label(RichText::new(reason).color(roles.on_surface_variant));
                            }
                        });
                        ui.end_row();
                    }
                });
        });
}
