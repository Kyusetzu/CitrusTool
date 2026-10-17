//! Drawing the GUI state in monochrome Material 3 (see [`crate::theme`]): a top bar, the folder
//! list in a capped drawer on the left, the report in the middle and the actions with the status
//! at the bottom.

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontFamily, Frame, Layout, Margin, RichText, Stroke,
    ThemePreference, Ui,
};

use crate::state::{GuiDialog, GuiState, ResultLine, ScrollTo, Status};
use crate::theme::{self, MEDIUM, Palette};
use citrustool::front::listing::EntryKind;
use citrustool::front::requests::{BUILD_MODES, field};
use citrustool::front::summary::{Ready, Summary};
use citrustool::front::tone::{Tone, exception_suffix};

/// The widest share of the window the folder list may take.
pub const FOLDER_SHARE: f32 = 0.34;

/// The room the Browse… button and its gap take beside the output field.
const BROWSE_WIDTH: f32 = 102.0;

/// A fully rounded corner, for buttons and list rows.
const PILL: CornerRadius = CornerRadius::same(255);

/// The palette of the theme `ui` is drawn in.
fn palette(ui: &Ui) -> Palette {
    theme::palette(if ui.visuals().dark_mode {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    })
}

/// The one primary action of a view: filled with the strongest neutral.
fn filled(p: &Palette, text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).color(p.on_primary))
        .fill(p.primary)
        .stroke(Stroke::NONE)
        .corner_radius(PILL)
}

/// The Material state layer over a filled control: its content colour at 8 % while hovered and
/// 12 % while pressed, so a fill that never changes still answers the pointer.
pub fn state_layer(content: Color32, hovered: bool, pressed: bool) -> Option<Color32> {
    let opacity = match (hovered, pressed) {
        (_, true) => 0.12,
        (true, false) => 0.08,
        (false, false) => return None,
    };
    Some(content.gamma_multiply(opacity))
}

/// Paints the state layer of a filled control drawn as `response`.
fn paint_state_layer(
    ui: &Ui,
    response: &egui::Response,
    content: Color32,
    corner: impl Into<CornerRadius>,
) {
    let pressed = response.is_pointer_button_down_on();
    if let Some(layer) = state_layer(content, response.hovered(), pressed) {
        ui.painter().rect_filled(response.rect, corner, layer);
    }
}

/// An ordinary action: a tonal pill.
fn tonal(text: &str) -> egui::Button<'static> {
    egui::Button::new(text.to_string())
        .stroke(Stroke::NONE)
        .corner_radius(PILL)
}

/// A secondary action next to content: an outlined pill.
fn outlined(p: &Palette, text: &str) -> egui::Button<'static> {
    egui::Button::new(text.to_string())
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::new(1.0, p.outline))
        .corner_radius(PILL)
}

/// Draws `state` into `ui` and applies what the user clicked, typed or dropped.
pub fn draw(ui: &mut Ui, state: &mut GuiState) {
    input(ui, state);
    let p = palette(ui);
    let bar = |fill| {
        Frame::new()
            .fill(fill)
            .inner_margin(Margin::symmetric(16, 10))
    };
    egui::Panel::top("top")
        .frame(bar(p.surface))
        .show(ui, |ui| top_bar(ui, state));
    egui::Panel::bottom("bottom")
        .frame(bar(p.container_low))
        .show(ui, |ui| bottom_bar(ui, state));
    let widest = (ui.available_width() * FOLDER_SHARE).max(200.0);
    egui::Panel::left("folder")
        .resizable(true)
        .default_size(widest)
        .size_range(200.0..=widest)
        .frame(
            Frame::new()
                .fill(p.container_low)
                .inner_margin(Margin::same(8)),
        )
        .show(ui, |ui| folder_list(ui, state));
    egui::CentralPanel::default()
        .frame(
            Frame::new()
                .fill(p.surface)
                .inner_margin(Margin::symmetric(24, 16)),
        )
        .show(ui, |ui| report(ui, state));
    dialog(ui, state);
}

/// What the user did in the dialog this frame.
enum DialogAction {
    None,
    Run,
    Close,
}

/// The last part of `path`, for headings (the whole path is shown below them).
fn file_name(path: &std::path::Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// The open extract or build dialog, as a modal window.
fn dialog(ui: &mut Ui, state: &mut GuiState) {
    let browse_dir = state.listing.dir.clone();
    let Some(dialog) = &mut state.dialog else {
        return;
    };
    let p = palette(ui);
    let mut action = DialogAction::None;
    let mut output_id = None;
    let frame = Frame::new()
        .fill(p.container_high)
        .corner_radius(ui.visuals().window_corner_radius)
        .shadow(ui.visuals().window_shadow)
        .inner_margin(ui.spacing().window_margin);
    egui::Modal::new(egui::Id::unique("citrustool-dialog"))
        .frame(frame)
        .show(ui.ctx(), |ui| {
            ui.set_width(600.0);
            let (verb, source) = match dialog {
                GuiDialog::Extract(request) => ("Extract", request.source.clone()),
                GuiDialog::Build(request) => ("Build", request.project.clone()),
            };
            ui.heading(format!("{verb} {}", file_name(&source)));
            ui.add(
                egui::Label::new(
                    RichText::new(source.display().to_string()).color(p.on_surface_variant),
                )
                .truncate(),
            );
            ui.add_space(16.0);
            egui::Grid::new("dialog-fields")
                .num_columns(2)
                .spacing([16.0, 10.0])
                .show(ui, |ui| match dialog {
                    GuiDialog::Extract(request) => {
                        output_id =
                            Some(output_row(ui, &p, &mut request.output, &browse_dir, false).1);
                        ui.label("");
                        ui.checkbox(&mut request.replace, "Replace if it exists");
                        ui.end_row();
                    }
                    GuiDialog::Build(request) => {
                        let (changed, id) =
                            output_row(ui, &p, &mut request.output, &browse_dir, true);
                        output_id = Some(id);
                        if changed {
                            request.edited = true;
                        }
                        let label = ui.label(field::CRYPTO);
                        egui::ComboBox::from_id_salt("crypto")
                            .width(ui.available_width())
                            .selected_text(request.mode.label())
                            .show_ui(ui, |ui| {
                                for mode in BUILD_MODES {
                                    ui.selectable_value(&mut request.mode, mode, mode.label());
                                }
                            })
                            .response
                            .labelled_by(label.id);
                        ui.end_row();
                        ui.label("");
                        ui.add(
                            egui::Label::new(
                                RichText::new(request.mode.outcome()).color(p.on_surface_variant),
                            )
                            .wrap(),
                        );
                        ui.end_row();
                        let label = ui.label(field::BUILD_AS);
                        let mut kind = request.kind;
                        egui::ComboBox::from_id_salt("build-as")
                            .width(ui.available_width())
                            .selected_text(kind.label())
                            .show_ui(ui, |ui| {
                                for choice in request.kinds() {
                                    ui.selectable_value(&mut kind, choice, choice.label());
                                }
                            })
                            .response
                            .labelled_by(label.id);
                        if kind != request.kind {
                            request.set_kind(kind);
                        }
                        ui.end_row();
                        ui.label("");
                        ui.checkbox(&mut request.replace, "Replace if it exists");
                        ui.end_row();
                        ui.label("");
                        ui.checkbox(&mut request.verify, "Verify after building");
                        ui.end_row();
                    }
                });
            ui.add_space(20.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let run = ui.add(filled(&p, verb));
                paint_state_layer(ui, &run, p.on_primary, PILL);
                if run.on_hover_text("Enter").clicked() {
                    action = DialogAction::Run;
                }
                if ui
                    .add(outlined(&p, "Cancel"))
                    .on_hover_text("Esc")
                    .clicked()
                {
                    action = DialogAction::Close;
                }
            });
            // Enter runs from the output field or with nothing focused; on a focused button,
            // checkbox or open list it does what that control does
            let focus = ui.memory(|m| m.focused());
            if matches!(action, DialogAction::None)
                && !ui.ctx().any_popup_open()
                && (focus.is_none() || focus == output_id)
                && ui.input(|i| i.key_pressed(egui::Key::Enter))
            {
                action = DialogAction::Run;
            }
        });
    // only Esc closes besides Cancel: a click beside a form must not throw its fields away
    let escaped = ui.input(|i| i.key_pressed(egui::Key::Escape));
    if escaped && !ui.ctx().any_popup_open() && matches!(action, DialogAction::None) {
        action = DialogAction::Close;
    }
    match action {
        DialogAction::None => {}
        DialogAction::Run => state.run_dialog(),
        DialogAction::Close => state.dialog = None,
    }
}

/// The dialog's output row: label, field and a folder (extract) or file (build) picker. Whether
/// the user changed the output, and the field's id.
fn output_row(
    ui: &mut Ui,
    p: &Palette,
    output: &mut String,
    browse_dir: &std::path::Path,
    file: bool,
) -> (bool, egui::Id) {
    let label = ui.label(field::OUTPUT);
    let mut changed = false;
    let mut id = label.id;
    ui.horizontal(|ui| {
        let field = ui
            .add(
                egui::TextEdit::singleline(output)
                    .desired_width(ui.available_width() - BROWSE_WIDTH),
            )
            .labelled_by(label.id);
        changed = field.changed();
        id = field.id;
        if ui.add(outlined(p, "Browse…")).clicked() {
            let picker = rfd::FileDialog::new().set_directory(browse_dir);
            let picked = if file {
                picker.save_file()
            } else {
                picker.pick_folder()
            };
            if let Some(path) = picked {
                *output = path.display().to_string();
                changed = true;
            }
        }
    });
    ui.end_row();
    (changed, id)
}

/// Dropped files, the folder list's keys and the action letters (as in the TUI: I info,
/// V verify, X extract, B build, K key status). Keys only act while no dialog is open and no
/// text field has the focus.
fn input(ui: &mut Ui, state: &mut GuiState) {
    let dropped: Vec<std::path::PathBuf> = ui.ctx().input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_path_buf())
            .filter(|p| !p.as_os_str().is_empty())
            .collect()
    });
    if let Some(path) = dropped.first() {
        state.drop_path(path);
    }
    if state.dialog.is_some() || ui.ctx().text_edit_focused() {
        return;
    }
    let pressed = |key| ui.ctx().input(|i| i.key_pressed(key));
    let navigation = [
        egui::Key::ArrowDown,
        egui::Key::ArrowUp,
        egui::Key::PageDown,
        egui::Key::PageUp,
        egui::Key::Home,
        egui::Key::End,
    ];
    if navigation.into_iter().any(pressed) {
        state.reveal_selection = true;
    }
    if pressed(egui::Key::ArrowDown) {
        state.listing.move_by(1);
    }
    if pressed(egui::Key::ArrowUp) {
        state.listing.move_by(-1);
    }
    if pressed(egui::Key::PageDown) {
        state.listing.move_by(20);
    }
    if pressed(egui::Key::PageUp) {
        state.listing.move_by(-20);
    }
    if pressed(egui::Key::Home) {
        state.listing.home();
    }
    if pressed(egui::Key::End) {
        state.listing.end();
    }
    if pressed(egui::Key::Enter) {
        let at = state.listing.selected;
        state.activate(at);
    }
    let (info, verify, extract, build) = state.enabled();
    if info && pressed(egui::Key::I) {
        state.info();
    }
    if verify && pressed(egui::Key::V) {
        state.verify();
    }
    if extract && pressed(egui::Key::X) {
        state.extract_dialog();
    }
    if build && pressed(egui::Key::B) {
        state.build_dialog();
    }
    if state.running().is_none() && pressed(egui::Key::K) {
        state.keys_status();
    }
}

fn top_bar(ui: &mut Ui, state: &mut GuiState) {
    let p = palette(ui);
    ui.horizontal(|ui| {
        if ui
            .add(tonal("Up"))
            .on_hover_text("The parent folder (Backspace)")
            .clicked()
        {
            state.up();
        }
        if ui.add(tonal("Open folder…")).clicked()
            && let Some(dir) = rfd::FileDialog::new()
                .set_directory(&state.listing.dir)
                .pick_folder()
        {
            state.open(dir);
        }
        // a typed path also works where no native folder dialog is available
        let label = ui.label("Folder");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            theme_switch(ui, &p, state);
            ui.add_space(8.0);
            let field = ui
                .add(
                    egui::TextEdit::singleline(&mut state.path_input)
                        .desired_width(ui.available_width()),
                )
                .labelled_by(label.id);
            if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                state.open_typed();
            } else if !field.has_focus() {
                state.path_input = state.listing.dir.display().to_string();
            }
        });
    });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let default = citrus_core::keys::default_key_file();
        let start = state
            .keys
            .as_ref()
            .or(default.as_ref())
            .and_then(|k| k.parent().map(std::path::Path::to_path_buf))
            .unwrap_or_else(|| state.listing.dir.clone());
        if ui.add(outlined(&p, "Key file…")).clicked()
            && let Some(file) = rfd::FileDialog::new().set_directory(start).pick_file()
        {
            state.keys = Some(file);
        }
        let keys = match (&state.keys, &default) {
            (Some(file), _) => file.display().to_string(),
            (None, Some(file)) => format!("default ({})", file.display()),
            (None, None) => "default".to_string(),
        };
        ui.add(
            egui::Label::new(RichText::new(format!("keys: {keys}")).color(p.on_surface_variant))
                .truncate(),
        );
    });
}

/// The light/dark switch: a segmented button of System, Light and Dark.
fn theme_switch(ui: &mut Ui, p: &Palette, state: &mut GuiState) {
    // laid out right to left, so the last segment comes first
    let segments = [
        (ThemePreference::Dark, "Dark"),
        (ThemePreference::Light, "Light"),
        (ThemePreference::System, "System"),
    ];
    ui.spacing_mut().item_spacing.x = 0.0;
    for (i, (choice, text)) in segments.into_iter().enumerate() {
        let corner = match i {
            0 => CornerRadius {
                ne: 255,
                se: 255,
                ..CornerRadius::ZERO
            },
            2 => CornerRadius {
                nw: 255,
                sw: 255,
                ..CornerRadius::ZERO
            },
            _ => CornerRadius::ZERO,
        };
        let selected = state.theme == choice;
        let mut button = egui::Button::selectable(selected, text)
            .stroke(Stroke::new(1.0, p.outline))
            .corner_radius(corner);
        if selected {
            button = egui::Button::selectable(selected, RichText::new(text).color(p.on_primary))
                .fill(p.primary)
                .stroke(Stroke::new(1.0, p.primary))
                .corner_radius(corner);
        }
        let response = ui.add(button);
        if selected {
            paint_state_layer(ui, &response, p.on_primary, corner);
        }
        if response.clicked() && !selected {
            state.set_theme(choice);
            ui.ctx().set_theme(choice);
        }
    }
}

/// The height of one folder-list row: a name line and a detail line with padding, the same for
/// every row so that `show_rows` lays rows out exactly where they are drawn.
pub fn folder_row_height(style: &egui::Style) -> f32 {
    let body = egui::TextStyle::Body.resolve(style).size;
    (body * 1.3 * 2.0 + 10.0).round()
}

/// What a row shows: the title's clean name (or the file name), and the muted line under it with
/// what is known about the title or why it cannot be read.
pub fn row_texts(entry: &citrustool::front::listing::Entry) -> (String, Option<String>) {
    let name = entry
        .title
        .as_ref()
        .map_or_else(|| entry.name.clone(), |t| t.name.clone());
    let detail = match (&entry.kind, &entry.title) {
        (EntryKind::Unreadable(reason), _) => Some(reason.clone()),
        (EntryKind::Pending, _) => Some("…".into()),
        (_, Some(title)) => Some(title.detail()).filter(|d| !d.is_empty()),
        _ => None,
    };
    (name, detail)
}

/// The tooltip of a row: the file name, and the title ID when known.
fn row_tooltip(entry: &citrustool::front::listing::Entry) -> String {
    match entry.title.as_ref().and_then(|t| t.title_id) {
        Some(id) => format!("{}\nTitle ID {id:016X}", entry.name),
        None => entry.name.clone(),
    }
}

fn folder_list(ui: &mut Ui, state: &mut GuiState) {
    let p = palette(ui);
    let row = folder_row_height(ui.style());
    let mut clicked = None;
    let mut activated = None;
    let mut area = egui::ScrollArea::vertical().auto_shrink(false);
    if std::mem::take(&mut state.reveal_selection) {
        // only visible rows are laid out, so the selection is scrolled to explicitly
        let pitch = row + ui.spacing().item_spacing.y;
        let middle = (ui.available_height() / 2.0).max(0.0);
        area =
            area.vertical_scroll_offset((pitch * state.listing.selected as f32 - middle).max(0.0));
    }
    area.show_rows(ui, row, state.listing.entries.len(), |ui, rows| {
        for i in rows {
            let entry = &state.listing.entries[i];
            let selected = state.listing.selected == i;
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(ui.available_width(), row), egui::Sense::click());
            // the selection shows by tone and outline; the only ink fill stays the primary action
            if selected {
                ui.painter().rect(
                    rect,
                    CornerRadius::same(12),
                    p.container_highest,
                    Stroke::new(1.0, p.on_surface),
                    egui::StrokeKind::Inside,
                );
            } else if response.hovered() {
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(12), p.container_high);
            }
            // painted, not labelled: the row itself is the one accessible node, named by its file
            let (name, detail) = row_texts(entry);
            let family = if selected || entry.kind == EntryKind::Project {
                FontFamily::Name(MEDIUM.into())
            } else {
                FontFamily::Proportional
            };
            let inner = rect.shrink2(egui::vec2(12.0, 5.0));
            let line = |text: String, family: FontFamily| {
                egui::WidgetText::from(RichText::new(text).family(family)).into_galley(
                    ui,
                    Some(egui::TextWrapMode::Truncate),
                    inner.width(),
                    egui::TextStyle::Body,
                )
            };
            let name = line(name, family);
            match detail {
                None => {
                    let top = inner.center().y - name.size().y / 2.0;
                    ui.painter()
                        .galley(egui::pos2(inner.left(), top), name, p.on_surface);
                }
                Some(detail) => {
                    let colour = if matches!(entry.kind, EntryKind::Unreadable(_)) {
                        p.error
                    } else {
                        p.on_surface_variant
                    };
                    let detail = line(detail, FontFamily::Proportional);
                    let gap = (inner.height() - name.size().y - detail.size().y).max(0.0) / 2.0;
                    let below = inner.top() + gap + name.size().y;
                    ui.painter().galley(
                        egui::pos2(inner.left(), inner.top() + gap),
                        name,
                        p.on_surface,
                    );
                    ui.painter()
                        .galley(egui::pos2(inner.left(), below), detail, colour);
                }
            }
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::ListItem, true, selected, &entry.name)
            });
            let response = response.on_hover_text(row_tooltip(entry));
            if response.double_clicked() {
                activated = Some(i);
            } else if response.clicked() {
                clicked = Some(i);
            }
        }
    });
    if let Some(i) = clicked {
        state.listing.selected = i;
        state.listing.resolve_selected();
    }
    if let Some(i) = activated {
        state.activate(i);
    }
}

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
fn tone_colour(p: &Palette, tone: Tone) -> Color32 {
    match tone {
        Tone::Plain => p.on_surface,
        Tone::Warn => p.warn,
        Tone::Error | Tone::Failed => p.error,
        Tone::Ok => p.ok,
    }
}

/// The selected entry's file name and title ID, which keyboard users never see in a tooltip.
fn selection_line(entry: &citrustool::front::listing::Entry) -> String {
    format!("Selected: {}", row_tooltip(entry))
}

/// The report pane before any report: what the selected title is, the two answers Info gives,
/// and its file name and title ID; or how to start.
fn empty_report(ui: &mut Ui, p: &Palette, state: &GuiState) {
    let selected = state.listing.selected().filter(|e| e.title.is_some());
    let Some(entry) = selected else {
        ui.label(
            RichText::new(
                "Select a title or a project, then choose an action below. \
                 You can also drop a file onto the window.",
            )
            .color(p.on_surface_variant),
        );
        return;
    };
    let (name, detail) = row_texts(entry);
    let check = "Press Info (I) to check".to_string();
    answer_card(
        ui,
        p,
        [
            ("What", name, p.on_surface, detail.unwrap_or_default()),
            (
                "Emulator",
                check.clone(),
                p.on_surface_variant,
                String::new(),
            ),
            ("Console", check, p.on_surface_variant, String::new()),
        ],
    );
    ui.add_space(8.0);
    ui.add(
        egui::Label::new(RichText::new(selection_line(entry)).color(p.on_surface_variant)).wrap(),
    );
}

fn report(ui: &mut Ui, state: &mut GuiState) {
    let p = palette(ui);
    let jump = state.scroll_to.take();
    let Some(report) = &state.report else {
        empty_report(ui, &p, state);
        return;
    };
    let mut clicked = None;
    // a keyboard user moving on from the reported entry still reads what is selected
    let elsewhere = state
        .listing
        .selected()
        .filter(|e| e.title.is_some() && report.subject.as_deref() != Some(e.path.as_path()));
    if let Some(entry) = elsewhere {
        ui.add(
            egui::Label::new(RichText::new(selection_line(entry)).color(p.on_surface_variant))
                .wrap(),
        );
        ui.add_space(4.0);
    }
    egui::Sides::new().shrink_left().truncate().show(
        ui,
        |ui| {
            ui.add(egui::Label::new(RichText::new(report.heading()).heading()).truncate());
        },
        |ui| {
            if ui.add(outlined(&p, "Bottom")).clicked() {
                clicked = Some(ScrollTo::Bottom);
            }
            if ui.add(outlined(&p, "Top")).clicked() {
                clicked = Some(ScrollTo::Top);
            }
            if ui.add(outlined(&p, "Copy")).clicked() {
                ui.ctx().copy_text(report.text());
            }
        },
    );
    ui.add_space(4.0);
    for note in &report.notes {
        ui.label(RichText::new(note).color(p.warn));
    }
    if let Some(summary) = &report.summary {
        summary_card(ui, &p, summary);
        ui.add_space(8.0);
    }
    // the verdict and its count of exceptions read as one line, as in the TUI; the count jumps
    // to the first exception
    let suffix = exception_suffix(report.exceptions());
    let verdict = match &report.result {
        ResultLine::None => None,
        ResultLine::Verified => Some(("verified".to_string(), p.ok)),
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
                let link = egui::Button::new(RichText::new(&suffix).color(p.warn).underline())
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
        .fill(p.container_low)
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            // rows sit flush, like lines of text; show_rows reads this spacing too
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut area = egui::ScrollArea::both().auto_shrink(false);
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
    // a jump clicked now is applied on the next frame
    if clicked.is_some() {
        state.scroll_to = clicked;
        ui.ctx().request_repaint();
    }
}

/// The three answers above a title's report: what it is, the emulator, the console.
fn summary_card(ui: &mut Ui, p: &Palette, summary: &Summary) {
    let tone = |ready: Ready| match ready {
        Ready::Yes => p.ok,
        Ready::No => p.warn,
        Ready::Unknown => p.on_surface_variant,
    };
    answer_card(
        ui,
        p,
        [
            (
                "What",
                summary.title.name.clone(),
                p.on_surface,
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
fn answer_card(ui: &mut Ui, p: &Palette, rows: [(&str, String, Color32, String); 3]) {
    let medium = FontFamily::Name(MEDIUM.into());
    Frame::new()
        .fill(p.container)
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::Grid::new("summary")
                .num_columns(2)
                .spacing([24.0, 10.0])
                .show(ui, |ui| {
                    for (label, headline, colour, reason) in rows {
                        ui.label(RichText::new(label).color(p.on_surface_variant));
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.label(RichText::new(headline).color(colour).family(medium.clone()));
                            if !reason.is_empty() {
                                ui.label(RichText::new(reason).color(p.on_surface_variant));
                            }
                        });
                        ui.end_row();
                    }
                });
        });
}

fn bottom_bar(ui: &mut Ui, state: &mut GuiState) {
    let p = palette(ui);
    let (info, verify, extract, build) = state.enabled();
    let idle = state.running().is_none();
    ui.horizontal(|ui| {
        let actions = [
            ("Info", info, "Show the title's or project's info (I)"),
            (
                "Verify",
                verify,
                "Check structure, hashes and signatures (V)",
            ),
            (
                "Extract…",
                extract,
                "Unpack the title into a project folder (X)",
            ),
            ("Build…", build, "Build the project into a title (B)"),
            ("Keys", idle, "Show which keys the key file has (K)"),
        ];
        // the selection's main action is the one filled button
        let primary = if verify {
            "Verify"
        } else if build {
            "Build…"
        } else {
            ""
        };
        for (text, enabled, hint) in actions {
            let button = if text == primary {
                filled(&p, text)
            } else {
                tonal(text)
            };
            let response = ui.add_enabled(enabled, button);
            if enabled && text == primary {
                paint_state_layer(ui, &response, p.on_primary, PILL);
            }
            let response = response
                .on_hover_text(hint)
                .on_disabled_hover_text(if idle {
                    "Select a title or a project first"
                } else {
                    "An action is running"
                });
            if response.clicked() {
                match text {
                    "Info" => state.info(),
                    "Verify" => state.verify(),
                    "Extract…" => state.extract_dialog(),
                    "Build…" => state.build_dialog(),
                    _ => state.keys_status(),
                }
            }
        }
        if let Some((what, elapsed)) = state.running() {
            ui.separator();
            ui.spinner();
            let closing = if state.is_closing() {
                " (cancelling to close)"
            } else {
                ""
            };
            ui.label(format!("{what} … {}s{closing}", elapsed.as_secs()));
            if ui.add(outlined(&p, "Cancel")).clicked() {
                state.cancel();
            }
        } else if let Some(status) = &state.status {
            ui.separator();
            let (text, colour) = match status {
                Status::Info(text) => (text, p.on_surface_variant),
                Status::Error(text) => (text, p.error),
            };
            ui.add(egui::Label::new(RichText::new(text).color(colour)).truncate());
        }
    });
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use citrus_core::output::Cancel;

    use citrustool::front::requests::BuildMode;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    pub(crate) use citrustool::front::testing::{Fixture, fixture};

    pub(crate) fn harness(state: GuiState) -> Harness<'static, GuiState> {
        let theme = state.theme;
        let mut harness = Harness::builder()
            .with_size(eframe::egui::vec2(1100.0, 700.0))
            .with_context_setup(move |ctx| {
                crate::theme::install_fonts(ctx, false);
                crate::theme::install_style(ctx, theme);
            })
            .build_ui_state(|ui, state: &mut GuiState| draw(ui, state), state);
        harness.run();
        harness
    }

    pub(crate) fn state_at(f: &Fixture, name: &str) -> GuiState {
        let mut state = GuiState::new(f.dir.path().into(), Some(f.keys.clone()));
        state.run_now = true;
        state.listing.selected = state
            .listing
            .entries
            .iter()
            .position(|e| e.name == name)
            .unwrap();
        state
    }

    #[test]
    fn window_lists_the_folder() {
        let f = fixture();
        let harness = harness(state_at(&f, ".."));
        // rows are named by their file names; what they show is in folder_rows_show_titles
        for label in ["game.cia", "project/", "notes.txt", "app.cxi"] {
            harness.get_by_label(label);
        }
    }

    #[test]
    fn buttons_follow_the_selection() {
        let f = fixture();
        let disabled = |h: &Harness<GuiState>, label: &str| {
            h.get_by_label(label).accesskit_node().is_disabled()
        };
        let harness = harness(state_at(&f, "game.cia"));
        assert!(!disabled(&harness, "Info") && !disabled(&harness, "Verify"));
        assert!(!disabled(&harness, "Extract…") && disabled(&harness, "Build…"));
        let harness = super::tests::harness(state_at(&f, "project/"));
        assert!(!disabled(&harness, "Build…") && disabled(&harness, "Extract…"));
    }

    #[test]
    fn keys_button_shows_a_missing_key_file() {
        let f = fixture();
        let mut state = state_at(&f, "..");
        state.keys = Some(f.dir.path().join("nope/keys.txt"));
        let mut harness = harness(state);
        harness.get_by_label("Keys").click();
        harness.run();
        harness.get_by_label_contains("no key file at");
    }

    #[test]
    fn double_click_opens_and_up_returns() {
        let f = fixture();
        let mut state = state_at(&f, "project/");
        let at = state.listing.selected;
        state.activate(at);
        assert_eq!(state.listing.dir, f.dir.path().join("project"));
        let mut harness = harness(state);
        harness.get_by_label("Up").click();
        harness.run();
        assert_eq!(harness.state().listing.dir, f.dir.path());
        assert_eq!(harness.state().listing.selected().unwrap().name, "project/");
    }

    #[test]
    fn keys_move_the_selection() {
        let f = fixture();
        let mut harness = harness(state_at(&f, ".."));
        harness.key_press(egui::Key::ArrowDown);
        harness.run();
        assert_eq!(harness.state().listing.selected().unwrap().name, "keys/");
        harness.key_press(egui::Key::End);
        harness.run();
        assert_eq!(
            harness.state().listing.selected().unwrap().name,
            "notes.txt"
        );
    }

    #[test]
    fn dropped_file_is_selected() {
        let f = fixture();
        let mut state = GuiState::new(f.dir.path().join("keys"), None);
        state.drop_path(&f.dir.path().join("game.cia"));
        assert_eq!(state.listing.dir, f.dir.path());
        assert_eq!(state.listing.selected().unwrap().name, "game.cia");
        state.drop_path(&f.dir.path().join("project"));
        assert_eq!(state.listing.dir, f.dir.path().join("project"));
    }

    #[test]
    fn large_and_odd_folders_stay_responsive() {
        use citrustool::front::listing::DETECT_AT_ONCE;
        let dir = tempfile::tempdir().unwrap();
        for i in 0..(DETECT_AT_ONCE + 300) {
            std::fs::write(dir.path().join(format!("f{i:04}.bin")), b"x").unwrap();
        }
        #[cfg(unix)]
        assert!(
            std::process::Command::new("mkfifo")
                .arg(dir.path().join("pipe"))
                .status()
                .unwrap()
                .success()
        );
        let started = std::time::Instant::now();
        let mut state = GuiState::new(dir.path().into(), None);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        #[cfg(unix)]
        assert!(
            state.listing.entries.iter().any(|e| e.name == "pipe"
                && e.kind == EntryKind::Unreadable("not a regular file".into()))
        );
        assert!(state.is_busy());
        while state.listing.has_pending() {
            state.tick();
        }
        assert!(!state.is_busy());
    }

    #[test]
    fn info_report_shows_the_cli_text() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Info").click();
        harness.run();
        assert!(
            harness
                .query_all_by_label_contains("0004000000ABC000")
                .next()
                .is_some()
        );
        assert!(
            harness
                .query_all_by_label_contains("Title ID")
                .next()
                .is_some()
        );
    }

    #[test]
    fn verify_marks_problems() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Verify").click();
        harness.run();
        // the verdict may carry a count of exceptions after it
        harness.get_by_label_contains("verified");
        let mut bytes = std::fs::read(f.dir.path().join("game.cia")).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 0xFF;
        std::fs::write(f.dir.path().join("game.cia"), bytes).unwrap();
        harness.get_by_label("Verify").click();
        harness.run();
        harness.get_by_label_contains("problems found");
    }

    fn verify_outcome(text: &str) -> GuiState {
        let mut state = GuiState::new(".".into(), None);
        state.run_now = true;
        let text = text.to_string();
        state.start("verify x.cia", move |_| {
            Ok(citrustool::ops::Outcome {
                text,
                notes: Vec::new(),
                failure: None,
                summary: None,
            })
        });
        state
    }

    #[test]
    fn verify_verdict_counts_its_exceptions() {
        let text = format!(
            "Signatures\n  {:<32}  valid\n  {:<32}  invalid (needs signature patches to install)\nresult: ok\n",
            "TMD", "ticket"
        );
        let harness = harness(verify_outcome(&text));
        // the verdict, then its count as a link to the first exception
        harness.get_by_label("verified");
        harness.get_by_label(", 1 exception");
        let clean = format!("Hashes\n  {:<32}  good\nresult: ok\n", "content 0");
        let harness = super::tests::harness(verify_outcome(&clean));
        harness.get_by_label("verified");
        assert!(harness.query_by_label_contains("exception").is_none());
    }

    #[test]
    fn letters_run_the_actions() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.key_press(egui::Key::I);
        harness.run();
        assert_eq!(
            harness.state().report.as_ref().unwrap().title,
            "info game.cia"
        );
        harness.key_press(egui::Key::V);
        harness.run();
        assert_eq!(
            harness.state().report.as_ref().unwrap().title,
            "verify game.cia"
        );
        harness.key_press(egui::Key::K);
        harness.run();
        assert_eq!(harness.state().report.as_ref().unwrap().title, "key status");
        harness.key_press(egui::Key::X);
        harness.run();
        assert!(matches!(
            harness.state().dialog,
            Some(crate::state::GuiDialog::Extract(_))
        ));

        let mut harness = super::tests::harness(state_at(&f, "project/"));
        harness.key_press(egui::Key::B);
        harness.run();
        assert!(matches!(
            harness.state().dialog,
            Some(crate::state::GuiDialog::Build(_))
        ));
    }

    #[test]
    fn enter_runs_the_dialog() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Extract…").click();
        harness.run();
        harness.get_by_label("Extract game.cia");
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert!(f.dir.path().join("game/citrus.toml").exists());
        assert!(harness.state().dialog.is_none());
    }

    #[test]
    fn enter_on_cancel_cancels() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Extract…").click();
        harness.run();
        harness.get_by_label("Cancel").focus();
        harness.run();
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert!(harness.state().dialog.is_none());
        assert!(!f.dir.path().join("game").exists());
    }

    #[test]
    fn a_click_beside_the_dialog_keeps_it() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Extract…").click();
        harness.run();
        let outside = egui::pos2(20.0, 690.0);
        for pressed in [true, false] {
            harness.event(egui::Event::PointerButton {
                pos: outside,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            harness.run();
        }
        assert!(harness.state().dialog.is_some());
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert!(harness.state().dialog.is_none());
    }

    #[test]
    fn filled_controls_answer_the_pointer() {
        let content = Color32::WHITE;
        assert_eq!(state_layer(content, false, false), None);
        let hovered = state_layer(content, true, false).unwrap();
        let pressed = state_layer(content, true, true).unwrap();
        assert!(
            hovered.a() > 0 && pressed.a() > hovered.a(),
            "{hovered:?} {pressed:?}"
        );
    }

    #[test]
    fn folder_drawer_opens_at_its_cap() {
        let f = fixture();
        let harness = harness(state_at(&f, ".."));
        let row = harness.get_by_label("game.cia").rect();
        assert!(
            row.max.x > 1100.0 * FOLDER_SHARE - 80.0,
            "drawer row ends at {}",
            row.max.x
        );
    }

    #[test]
    fn folder_rows_show_titles() {
        let f = fixture();
        let state = state_at(&f, "..");
        let texts = |name: &str| {
            row_texts(
                state
                    .listing
                    .entries
                    .iter()
                    .find(|e| e.name == name)
                    .unwrap(),
            )
        };
        assert_eq!(
            texts("game.cia"),
            ("game".into(), Some("Game · v2.3.0".into()))
        );
        assert_eq!(
            texts("project/"),
            ("game".into(), Some("Project · Game · v2.3.0".into()))
        );
        assert_eq!(texts("sub/"), ("sub/".into(), None));
        let harness = harness(state);
        assert!(harness.query_by_label("CIA").is_none());
    }

    #[test]
    fn selected_file_name_is_readable_without_hovering() {
        let f = fixture();
        let harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Selected: game.cia\nTitle ID 0004000000ABC000");
    }

    #[test]
    fn info_opens_with_the_three_answers() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Info").click();
        harness.run();
        for label in [
            "What",
            "Emulator",
            "Console",
            "Not for the emulator yet",
            "Installs only with signature patches",
            "game · Info",
        ] {
            harness.get_by_label(label);
        }
    }

    #[test]
    fn exception_link_jumps_to_the_first_exception() {
        let mut text = String::from("Hashes\n");
        for i in 0..1000 {
            let status = if i == 600 { "BAD" } else { "good" };
            text += &format!("  {:<32}  {status}\n", format!("line {i}"));
        }
        text += "result: ok\n";
        let mut harness = harness(verify_outcome(&text));
        assert!(harness.query_by_label_contains("line 600 ").is_none());
        harness.get_by_label(", 1 exception").click();
        harness.run_steps(3);
        assert!(harness.query_by_label_contains("line 600 ").is_some());
    }

    #[test]
    fn copy_text_is_unchanged() {
        let f = fixture();
        let game = f.dir.path().join("game.cia");
        let mut state = state_at(&f, "game.cia");
        state.info();
        let cli = citrustool::ops::info(&game, Some(&f.keys)).unwrap();
        assert_eq!(state.report.unwrap().text(), cli.text);
    }

    fn sample_summary() -> citrustool::front::summary::Summary {
        use citrustool::front::summary::{Readiness, Ready, Summary};
        use citrustool::front::title::{TitleKind, TitleLine};
        let answer = |ready, headline: &str| Readiness {
            ready,
            headline: headline.into(),
            reason: "because".into(),
        };
        Summary {
            title: TitleLine {
                name: "huge".into(),
                kind: Some(TitleKind::Game),
                title_id: Some(0x0004_0000_0000_1000),
                version: Some(0),
                region: None,
                project: false,
            },
            emulator: answer(Ready::Yes, "Runs in the emulator"),
            console: answer(Ready::No, "Not installable as is"),
        }
    }

    #[test]
    fn huge_title_report_with_headings_scrolls_to_its_end() {
        let mut state = GuiState::new(".".into(), None);
        state.run_now = true;
        let text: String = (0..70_000)
            .map(|i| {
                if i % 100 == 0 {
                    format!("Section {i}\n")
                } else {
                    format!("  line {i}\n")
                }
            })
            .collect();
        state.start("info huge", move |_| {
            Ok(citrustool::ops::Outcome {
                text,
                summary: Some(sample_summary()),
                ..Default::default()
            })
        });
        let mut harness = harness(state);
        harness.get_by_label("What");
        harness.get_by_label("Bottom").click();
        harness.run_steps(20);
        harness.get_by_label("  line 69999");
    }

    #[test]
    fn selection_shows_what_before_info() {
        let f = fixture();
        let harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("What");
        harness.get_by_label("Game · v2.3.0");
        assert_eq!(
            harness
                .query_all_by_label("Press Info (I) to check")
                .count(),
            2
        );
    }

    #[test]
    fn selection_is_named_after_a_report() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Info").click();
        harness.run();
        harness.key_press(egui::Key::ArrowUp);
        harness.run();
        assert_eq!(harness.state().listing.selected().unwrap().name, "app.cxi");
        harness.get_by_label_contains("Selected: app.cxi");
    }

    #[test]
    fn build_dialog_says_what_the_emulator_gets() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "project/"));
        harness.get_by_label("Build…").click();
        harness.run();
        harness.get_by_label(BuildMode::Auto.outcome());
    }

    #[test]
    fn theme_switch_is_remembered() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("gui-theme");
        let mut state = GuiState::new(".".into(), None);
        state.theme_file = Some(file.clone());
        let mut harness = harness(state);
        harness.get_by_label("Dark").click();
        harness.run();
        assert_eq!(harness.state().theme, egui::ThemePreference::Dark);
        assert_eq!(harness.ctx.theme(), egui::Theme::Dark);
        assert_eq!(
            crate::theme::load_preference(&file),
            egui::ThemePreference::Dark
        );
        harness.get_by_label("Light").click();
        harness.run();
        assert_eq!(harness.ctx.theme(), egui::Theme::Light);
    }

    #[test]
    fn long_names_leave_room_for_the_report() {
        let f = fixture();
        let long = format!(
            "{}.txt",
            "a very long No-Intro style name (Europe) (En,Fr,De) ".repeat(4)
        );
        std::fs::write(f.dir.path().join(&long), b"x").unwrap();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Info").click();
        harness.run();
        let row = harness.get_by_label(&long).rect();
        assert!(
            row.max.x <= 1100.0 * 0.4 + 1.0,
            "folder row reaches {}",
            row.max.x
        );
        for button in ["Copy", "Top", "Bottom"] {
            let rect = harness.get_by_label(button).rect();
            assert!(rect.max.x <= 1100.0, "{button} at {rect:?} is off-screen");
        }
    }

    #[test]
    fn notes_come_first() {
        let mut state = GuiState::new(".".into(), None);
        state.run_now = true;
        state.start("noting", |_| {
            citrustool::notes::note("note: from the action");
            Ok(citrustool::ops::Outcome {
                text: "done".into(),
                notes: Vec::new(),
                failure: None,
                summary: None,
            })
        });
        let report = state.report.as_ref().unwrap();
        assert_eq!(report.notes, ["note: from the action"]);
        assert_eq!(report.lines, ["done"]);
        let harness = harness(state);
        harness.get_by_label("note: from the action");
    }

    #[test]
    fn worker_panic_is_an_error_report() {
        let mut state = GuiState::new(".".into(), None);
        state.start("boom", |_| panic!("kaputt"));
        for _ in 0..400 {
            state.tick();
            if state.running().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        match &state.report.as_ref().unwrap().result {
            ResultLine::Failed(text) => assert!(text.contains("kaputt"), "{text}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn huge_report_scrolls_to_its_end() {
        let mut state = GuiState::new(".".into(), None);
        state.run_now = true;
        let text: String = (0..70_000).map(|i| format!("line {i}\n")).collect();
        state.start("huge", move |_| {
            Ok(citrustool::ops::Outcome {
                text,
                notes: Vec::new(),
                failure: None,
                summary: None,
            })
        });
        let mut harness = harness(state);
        assert!(harness.query_by_label("line 69999").is_none());
        harness.get_by_label("Bottom").click();
        // the jump scrolls with an animation over a few frames
        harness.run_steps(20);
        harness.get_by_label("line 69999");
        let started = std::time::Instant::now();
        harness.step();
        assert!(started.elapsed() < std::time::Duration::from_millis(100));
    }

    #[test]
    fn closing_cancels_the_running_action() {
        let mut state = GuiState::new(".".into(), None);
        state.start("waiting", |cancel: &Cancel| {
            while !cancel.is_cancelled() {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            Err(citrus_core::build::BuildError::Cancelled.into())
        });
        assert!(!state.can_close());
        state.request_close();
        for _ in 0..400 {
            state.tick();
            if state.can_close() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(state.can_close());
    }

    #[test]
    fn extract_dialog_extracts_the_sample() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Extract…").click();
        harness.run();
        let default = f.dir.path().join("game").display().to_string();
        assert_eq!(
            harness.get_by_label("Output").value().as_deref(),
            Some(default.as_str())
        );
        harness.get_by_label("Extract").click();
        harness.run();
        assert!(f.dir.path().join("game/citrus.toml").exists());
        assert!(
            harness
                .query_all_by_label_contains("extracted")
                .next()
                .is_some()
        );
        assert_eq!(harness.state().listing.selected().unwrap().name, "game/");
        assert!(harness.state().dialog.is_none());
    }

    #[test]
    fn build_dialog_builds_identically() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "project/"));
        harness.get_by_label("Build…").click();
        harness.run();
        harness.get_by_label("Build").click();
        harness.run();
        assert!(
            harness
                .query_all_by_label_contains("identical to the source")
                .next()
                .is_some()
        );
        assert!(
            std::fs::read(f.dir.path().join("project-build.cia")).unwrap()
                == std::fs::read(f.dir.path().join("game.cia")).unwrap()
        );
    }

    #[test]
    fn dialog_targets_follow_the_cli_rules() {
        let f = fixture();
        std::fs::create_dir(f.dir.path().join("game")).unwrap();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Extract…").click();
        harness.run();
        harness.get_by_label("Extract").click();
        harness.run();
        assert!(matches!(
            harness.state().report.as_ref().unwrap().result,
            ResultLine::Failed(_)
        ));
        assert!(!f.dir.path().join("game/citrus.toml").exists());
        harness.get_by_label("Extract…").click();
        harness.run();
        harness.get_by_label("Replace if it exists").click();
        harness.run();
        harness.get_by_label("Extract").click();
        harness.run();
        assert!(f.dir.path().join("game/citrus.toml").exists());

        let mut state = state_at(&f, "game/");
        state.build_dialog();
        match state.dialog.as_mut().unwrap() {
            crate::state::GuiDialog::Build(request) => {
                assert_ne!(
                    std::path::PathBuf::from(&request.output),
                    f.dir.path().join("game.cia")
                );
                request.output = "mod.cia".into();
            }
            _ => panic!("no build dialog"),
        }
        state.run_dialog();
        assert!(f.dir.path().join("mod.cia").exists());
        assert_eq!(state.listing.selected().unwrap().name, "mod.cia");
    }

    #[test]
    fn cancel_closes_the_dialog() {
        let f = fixture();
        let mut harness = harness(state_at(&f, "game.cia"));
        harness.get_by_label("Extract…").click();
        harness.run();
        harness.get_by_label("Cancel").click();
        harness.run();
        assert!(harness.state().dialog.is_none());
        assert!(!f.dir.path().join("game").exists());
    }

    #[test]
    fn folder_rows_have_the_height_show_rows_assumes() {
        let f = fixture();
        let harness = harness(state_at(&f, ".."));
        let first = harness.get_by_label("..").rect();
        let second = harness.get_by_label("keys/").rect();
        let style = harness.ctx.global_style();
        let pitch = folder_row_height(&style) + style.spacing.item_spacing.y;
        assert!(
            ((second.min.y - first.min.y) - pitch).abs() < 0.5,
            "rows are {} apart, show_rows assumes {pitch}",
            second.min.y - first.min.y
        );
    }

    #[test]
    fn keyboard_selection_scrolls_into_view() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..200 {
            std::fs::write(dir.path().join(format!("f{i:04}.bin")), b"x").unwrap();
        }
        let mut harness = harness(GuiState::new(dir.path().into(), None));
        assert!(harness.query_by_label("f0199.bin").is_none());
        harness.key_press(egui::Key::End);
        harness.run_steps(20);
        assert!(harness.query_by_label("f0199.bin").is_some());
        harness.key_press(egui::Key::Home);
        harness.run_steps(20);
        assert!(harness.query_by_label("f0000.bin").is_some());
    }

    #[test]
    fn drop_is_ignored_while_a_dialog_is_open() {
        let f = fixture();
        let mut state = state_at(&f, "game.cia");
        state.extract_dialog();
        state.drop_path(&f.dir.path().join("keys"));
        assert_eq!(state.listing.dir, f.dir.path());
        assert!(matches!(state.status, Some(Status::Info(_))));
    }

    #[test]
    fn a_typed_path_opens_a_folder() {
        let f = fixture();
        let mut state = state_at(&f, "..");
        state.path_input = f.dir.path().join("keys").display().to_string();
        state.open_typed();
        assert_eq!(state.listing.dir, f.dir.path().join("keys"));
        state.path_input = f.dir.path().join("nope").display().to_string();
        state.open_typed();
        assert_eq!(state.listing.dir, f.dir.path().join("keys"));
        assert!(matches!(state.status, Some(Status::Error(_))));
        let harness = harness(state);
        harness.get_by_label("Folder");
    }

    #[test]
    fn report_lines_have_the_height_show_rows_assumes() {
        let mut state = GuiState::new(".".into(), None);
        state.run_now = true;
        state.start("lines", |_| {
            Ok(citrustool::ops::Outcome {
                text: "first line\nsecond line\n".into(),
                notes: Vec::new(),
                failure: None,
                summary: None,
            })
        });
        let harness = harness(state);
        let first = harness.get_by_label("first line").rect();
        let second = harness.get_by_label("second line").rect();
        let style = harness.ctx.global_style();
        // report rows sit flush, like lines of text
        let pitch = report_row_height(&style);
        assert!(
            ((second.min.y - first.min.y) - pitch).abs() < 0.01,
            "lines are {} apart, show_rows assumes {pitch}",
            second.min.y - first.min.y
        );
    }
}
