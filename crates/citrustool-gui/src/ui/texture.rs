//! CitrusTool-Texture in the GUI: the Textures card (export and import a PNG folder), the basic
//! view of a texture file in the Files view (thumbnails and a larger preview), and the expert
//! view (channels, zoom, mip levels, facts, which models use a texture).

use eframe::egui::{self, Color32, FontFamily, RichText, Ui};

use super::editor::{Pick, action_head, card as card_frame, output_row, path_row, primary_button};
use super::{filled, outlined, segmented};
use crate::state::{GuiState, Status};
use crate::texture::{Channel, TexturePane, TextureTask, view};
use crate::theme::{MEDIUM, Palette};
use citrustool::front::text::count;
use citrustool::front::texture::holder_word;
use citrustool_texture::project::Holder;

/// A thumbnail's box.
const THUMB: f32 = 72.0;

/// The Textures card.
pub(super) fn card(ui: &mut Ui, p: &Palette, state: &mut GuiState) {
    let idle = state.running().is_none();
    let browse_dir = state.listing.dir.clone();
    let project = state.text_project();
    let files = state
        .files
        .as_ref()
        .filter(|f| Some(&f.project) == project.as_ref())
        .map(|f| f.texture_files.len());
    let mut run = false;
    let mut apply = false;
    let card = &mut state.texture_card;
    card_frame(ui, p, |ui| {
        let purpose = match files {
            Some(n) => format!(
                "Export the textures as PNG files, edit them in any image program, and import the changed ones: {}.",
                count(n, "texture file", "texture files")
            ),
            None => "Export the textures as PNG files, edit them in any image program, and import the changed ones.".into(),
        };
        action_head(ui, p, "Textures", &purpose);
        let tasks = [
            (TextureTask::Export, "Export"),
            (TextureTask::Import, "Import"),
        ];
        if let Some(task) = segmented(ui, p, &tasks, Some(card.task)) {
            card.task = task;
        }
        ui.add_space(10.0);
        egui::Grid::new("texture-fields")
            .num_columns(2)
            .spacing([16.0, 10.0])
            .show(ui, |ui| match card.task {
                TextureTask::Export => {
                    let (_, entered) = output_row(ui, p, &mut card.output, &browse_dir, false);
                    run |= entered;
                    let label = ui.label("Only this RomFS folder");
                    ui.add(
                        egui::TextEdit::singleline(&mut card.only_folder)
                            .hint_text("e.g. Fish; empty: every folder")
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(label.id);
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(&mut card.only_changed, "Only files changed since unpacking");
                    ui.end_row();
                }
                TextureTask::Import => {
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
            TextureTask::Export => (
                "Export",
                "Write the PNG files and textures.toml (a new or empty folder)",
            ),
            TextureTask::Import => ("Check", "Show which textures the changed PNGs replace"),
        };
        if primary_button(ui, p, label, hint, idle) {
            run = true;
        }
        ui.add_space(10.0);
        match card.task {
            TextureTask::Export => {
                if let Some((_, line)) = card
                    .exported
                    .as_ref()
                    .filter(|(p, _)| Some(p) == project.as_ref())
                {
                    ui.add(egui::Label::new(RichText::new(line).color(p.ok)).wrap());
                    ui.add(
                        egui::Label::new(
                            RichText::new("Alpha is exported as stored: many model textures use it as a mask, not as transparency.")
                                .small()
                                .color(p.on_surface_variant),
                        )
                        .wrap(),
                    );
                }
            }
            TextureTask::Import => {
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
                            count(report.changes.len(), "texture", "textures"),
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
                        .id_salt("texture-import")
                        .max_height(240.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                            for (png, texture) in &report.changes {
                                ui.label(format!("{png} → {texture}"));
                            }
                            for (png, why) in &report.refused {
                                ui.label(
                                    RichText::new(format!("Refused: {png}: {why}")).color(p.warn),
                                );
                            }
                        });
                    if !*applied && !report.changes.is_empty() && *folder == card.folder.trim() {
                        ui.add_space(6.0);
                        if ui
                            .add_enabled(idle, filled(p, "Apply"))
                            .on_hover_text("Write the changed textures into the project")
                            .clicked()
                        {
                            apply = true;
                        }
                    }
                }
            }
        }
    });
    if run {
        state.run_texture_card();
    }
    if apply {
        state.texture_import(true);
    }
}

/// Paints a checkerboard behind `rect`, so transparent pixels show as such.
pub(super) fn checkerboard(ui: &Ui, p: &Palette, rect: egui::Rect) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, p.container_high);
    let size = 8.0;
    let mut y = rect.top();
    let mut row = 0;
    while y < rect.bottom() {
        let mut x = rect.left() + if row % 2 == 0 { 0.0 } else { size };
        while x < rect.right() {
            painter.rect_filled(
                egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(size, size)),
                0.0,
                p.container_highest,
            );
            x += 2.0 * size;
        }
        y += size;
        row += 1;
    }
}

/// An image scaled to fit `max` (never up beyond `scale`), on a checkerboard.
fn picture(
    ui: &mut Ui,
    p: &Palette,
    texture: &egui::TextureHandle,
    max: egui::Vec2,
    scale: f32,
) -> egui::Response {
    let [w, h] = texture.size().map(|v| v as f32);
    let fit = (max.x / w).min(max.y / h).min(scale).max(0.01);
    let size = egui::vec2(w * fit, h * fit);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    checkerboard(ui, p, rect);
    ui.painter().image(
        texture.id(),
        rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    response
}

/// The selected texture's GPU texture for `channel` at the chosen level, made when it changes.
fn big_texture(ui: &Ui, pane: &mut TexturePane) -> Option<egui::TextureHandle> {
    let image = pane.shown()?;
    let open = pane.open.as_mut()?;
    let key = (open.selected, open.channel, open.level);
    if open.big.as_ref().is_none_or(|(k, _)| *k != key) {
        let texture = ui.ctx().load_texture(
            format!("texture-big-{}-{key:?}", open.path),
            view(&image, open.channel),
            egui::TextureOptions::NEAREST,
        );
        open.big = Some((key, texture));
    }
    open.big.as_ref().map(|(_, t)| t.clone())
}

/// The icon file in the Files view: its pictures, or its names on the HOME Menu.
pub(super) fn icon_pane(ui: &mut Ui, p: &Palette, state: &mut GuiState, path: &str) -> bool {
    let tabs = [(false, "Icon"), (true, "Names")];
    if let Some(choice) = super::segmented(ui, p, &tabs, Some(state.icon_names)) {
        state.icon_names = choice;
    }
    ui.add_space(4.0);
    if !state.icon_names {
        return self::pane(ui, p, state, path);
    }
    let Some(pane) = state.texture_pane() else {
        return false;
    };
    let Some(names) = pane.names(path) else {
        ui.label(RichText::new("These names cannot be read.").color(p.warn));
        return true;
    };
    use citrustool_texture::smdh::LANGUAGES;
    let mut language = names.language.min(LANGUAGES.len() - 1);
    egui::ComboBox::new("icon-language", "Language")
        .selected_text(LANGUAGES[language])
        .show_ui(ui, |ui| {
            for (i, name) in LANGUAGES.iter().enumerate() {
                ui.selectable_value(&mut language, i, *name);
            }
        });
    names.language = language;
    let title = &mut names.titles[language];
    for (label, text, lines) in [
        ("Short name", &mut title.short, 1),
        ("Long name", &mut title.long, 2),
        ("Publisher", &mut title.publisher, 1),
    ] {
        let name = ui.label(label);
        ui.add(
            egui::TextEdit::multiline(text)
                .desired_rows(lines)
                .desired_width(f32::INFINITY),
        )
        .labelled_by(name.id);
    }
    let unsaved = names.titles != names.saved;
    let status = names.status.clone();
    let mut save = false;
    ui.horizontal(|ui| {
        if ui
            .add_enabled(unsaved, outlined(p, "Save names"))
            .on_hover_text("Write them into the icon file; its original is kept")
            .clicked()
        {
            save = true;
        }
    });
    if save {
        pane.save_names();
    }
    match pane.names.as_ref().and(status.as_ref()) {
        Some(Status::Info(line)) => {
            ui.label(RichText::new(line).color(p.on_surface_variant));
        }
        Some(Status::Error(line)) => {
            ui.label(RichText::new(line).color(p.warn));
        }
        None => {}
    }
    true
}

/// The texture file's basic view in the Files view's right column. Returns false when the pane
/// cannot open.
pub(super) fn pane(ui: &mut Ui, p: &Palette, state: &mut GuiState, path: &str) -> bool {
    let Some(pane) = state.texture_pane() else {
        return false;
    };
    pane.choose(path);
    let name = path.rsplit('/').next().unwrap_or(path).to_string();
    if let Some((_, why)) = pane.load_error.clone().filter(|(f, _)| f == path) {
        ui.label(RichText::new(&name).family(FontFamily::Name(MEDIUM.into())));
        ui.label(RichText::new(format!("These textures cannot be read: {why}")).color(p.warn));
        return true;
    }
    let holder = pane.open.as_ref().and_then(|o| o.holder);
    let Some(open) = pane.open.as_mut() else {
        return true;
    };
    ui.horizontal(|ui| {
        ui.label(RichText::new(&name).family(FontFamily::Name(MEDIUM.into())));
        let mut facts = vec![count(open.images.len(), "texture", "textures")];
        if let Some(holder) = holder {
            facts.push(holder_word(holder).to_string());
        }
        ui.label(RichText::new(facts.join(", ")).color(p.on_surface_variant));
    });
    ui.add_space(6.0);
    // above the sheets, of which a font may have a hundred
    if holder == Some(Holder::Font) {
        font_section(ui, p, pane, path);
        ui.add_space(6.0);
    }
    let Some(open) = pane.open.as_mut() else {
        return true;
    };
    let mut chosen = None;
    egui::ScrollArea::vertical()
        .id_salt(("texture-grid", path))
        .max_height(THUMB * 2.6)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for i in 0..open.images.len() {
                    let (entry, image) = &open.images[i];
                    let thumb = open.thumbs[i]
                        .get_or_insert_with(|| {
                            ui.ctx().load_texture(
                                format!("texture-thumb-{}-{i}", open.path),
                                view(image, Channel::Rgba),
                                egui::TextureOptions::NEAREST,
                            )
                        })
                        .clone();
                    let selected = i == open.selected;
                    let response = egui::Frame::new()
                        .stroke(egui::Stroke::new(
                            if selected { 2.0 } else { 1.0 },
                            if selected {
                                p.on_surface
                            } else {
                                p.outline_variant
                            },
                        ))
                        .corner_radius(egui::CornerRadius::same(6))
                        .inner_margin(egui::Margin::same(4))
                        .show(ui, |ui| {
                            ui.set_width(THUMB);
                            ui.vertical_centered(|ui| {
                                let picture =
                                    picture(ui, p, &thumb, egui::vec2(THUMB, THUMB - 16.0), 4.0);
                                ui.add(
                                    egui::Label::new(RichText::new(&entry.name).small()).truncate(),
                                );
                                picture
                            })
                            .inner
                        })
                        .inner
                        .on_hover_text(format!("{}, {}", entry.name, entry.facts_list()));
                    if response.clicked() {
                        chosen = Some(i);
                    }
                }
            });
        });
    if let Some(i) = chosen {
        open.selected = i;
        open.level = 0;
    }
    let Some((entry, _)) = open.images.get(open.selected).cloned() else {
        ui.label(RichText::new("This file has no textures.").color(p.on_surface_variant));
        return true;
    };
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(&entry.name).family(FontFamily::Name(MEDIUM.into())));
        ui.label(RichText::new(entry.facts_list()).color(p.on_surface_variant));
    });
    // the pane's own view: alpha on or off at level 1; the expert view keeps its choices
    ui.checkbox(&mut open.pane_alpha, "Alpha")
        .on_hover_text("Show transparency on a checkerboard; off shows the colours alone");
    let key = (open.selected, open.pane_alpha);
    if open.pane_big.as_ref().is_none_or(|(k, _)| *k != key)
        && let Some((_, image)) = open.images.get(open.selected)
    {
        let channel = if open.pane_alpha {
            Channel::Rgba
        } else {
            Channel::Rgb
        };
        let texture = ui.ctx().load_texture(
            format!("texture-pane-{}-{key:?}", open.path),
            view(image, channel),
            egui::TextureOptions::NEAREST,
        );
        open.pane_big = Some((key, texture));
    }
    if let Some((_, texture)) = open.pane_big.clone() {
        // a font's characters follow, and have to stay on screen
        let height = if holder == Some(Holder::Font) {
            128.0
        } else {
            320.0
        };
        let max = egui::vec2(ui.available_width(), height);
        picture(ui, p, &texture, max, 8.0);
    }
    let changed = open.changed;
    ui.add_space(6.0);
    let mut restore = false;
    ui.horizontal(|ui| {
        if changed
            && ui
                .add(outlined(p, "Restore original"))
                .on_hover_text("Put this file back as unpacked")
                .clicked()
        {
            restore = true;
        }
    });
    if restore {
        pane.restore();
    }
    ui.add_space(4.0);
    transfer(ui, p, pane);
    true
}

/// A font's characters: finding one, its widths, adding one.
fn font_section(ui: &mut Ui, p: &Palette, pane: &mut TexturePane, path: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new("Characters").family(FontFamily::Name(MEDIUM.into())));
    ui.horizontal(|ui| {
        let name = ui.label("Character");
        let typed = ui
            .add(egui::TextEdit::singleline(&mut pane.font_char).desired_width(40.0))
            .labelled_by(name.id);
        if typed.changed() {
            pane.font_find(path);
            pane.font_status = None;
        }
    });
    let mut save = false;
    let mut add = false;
    if let Some((glyph, widths)) = pane.font_widths.as_mut() {
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Glyph {glyph}")).color(p.on_surface_variant));
            let name = ui.label("Left");
            ui.add(egui::DragValue::new(&mut widths.left))
                .labelled_by(name.id);
            let name = ui.label("Width");
            ui.add(egui::DragValue::new(&mut widths.glyph))
                .labelled_by(name.id);
            let name = ui.label("Advance");
            ui.add(egui::DragValue::new(&mut widths.advance))
                .labelled_by(name.id);
        });
        if ui
            .add(outlined(p, "Save widths"))
            .on_hover_text("Write them into the font; its original is kept")
            .clicked()
        {
            save = true;
        }
    } else if !pane.font_char.is_empty()
        && ui
            .add(outlined(p, "Add from PNG…"))
            .on_hover_text(
                "This font lacks the character: its picture goes in a free cell, or on a new sheet",
            )
            .clicked()
    {
        add = true;
    }
    if save {
        pane.font_save_widths(path);
    }
    if add
        && let Some(png) = rfd::FileDialog::new()
            .add_filter("PNG", &["png"])
            .pick_file()
    {
        pane.font_add(path, &png);
    }
    match &pane.font_status {
        Some(Status::Info(line)) => {
            ui.label(RichText::new(line).color(p.on_surface_variant));
        }
        Some(Status::Error(line)) => {
            ui.label(RichText::new(line).color(p.warn));
        }
        None => {}
    }
}

/// Export and Import of the open file's own PNG folder, with Apply after a check and the last
/// result line; the pane and the expert view both show it.
fn transfer(ui: &mut Ui, p: &Palette, pane: &mut TexturePane) {
    let folder = pane
        .file_folder()
        .map(|f| f.display().to_string())
        .unwrap_or_default();
    let path = pane.open.as_ref().map(|o| o.path.clone());
    let ready = pane
        .checked
        .as_ref()
        .is_some_and(|(checked, _)| Some(checked) == path.as_ref());
    let mut job = None;
    ui.horizontal(|ui| {
        if ui
            .add(outlined(p, "Export"))
            .on_hover_text(format!(
                "Write this file's textures as PNG files to {folder}, to edit in any image \
                 program (only the full-size images; Import rebuilds the mipmaps)"
            ))
            .clicked()
        {
            job = Some(0);
        }
        if ui
            .add(outlined(p, "Import"))
            .on_hover_text(format!(
                "Check which edited PNGs in {folder} replace a texture; Apply writes them"
            ))
            .clicked()
        {
            job = Some(1);
        }
        if ready && primary_button(ui, p, "Apply", "Write the checked PNGs into the file", true) {
            job = Some(2);
        }
    });
    match job {
        Some(0) => pane.export_file(),
        Some(1) => pane.import_file(false),
        Some(2) => pane.import_file(true),
        _ => {}
    }
    if let Some(result) = &pane.exported {
        let (line, tone) = match result {
            Status::Info(line) => (line, p.ok),
            Status::Error(line) => (line, p.warn),
        };
        ui.add(egui::Label::new(RichText::new(line).color(tone)).wrap());
    }
}

/// The expert view's content, drawn in the file view's middle.
pub(super) fn expert(ui: &mut Ui, p: &Palette, pane: &mut TexturePane) {
    let Some((path, total)) = pane.open.as_ref().map(|o| (o.path.clone(), o.images.len())) else {
        return;
    };
    let name = path.rsplit('/').next().unwrap_or(&path).to_string();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(&name)
                .family(FontFamily::Name(MEDIUM.into()))
                .size(18.0),
        );
        ui.label(RichText::new(count(total, "texture", "textures")).color(p.on_surface_variant));
    });
    ui.add_space(8.0);
    let height = ui.available_height() - 40.0;
    let width = ui.available_width();
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(width * 0.26, height),
            egui::Layout::top_down(egui::Align::Min),
            |ui| texture_list(ui, pane),
        );
        ui.separator();
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), height),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                // a short window still reaches the facts and the export
                egui::ScrollArea::vertical()
                    .id_salt("texture-expert-detail")
                    .max_height(height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| expert_detail(ui, p, pane, height));
            },
        );
    });
}

/// The expert view's list of the file's textures.
fn texture_list(ui: &mut Ui, pane: &mut TexturePane) {
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let row = ui.spacing().interact_size.y;
    let mut chosen = None;
    egui::ScrollArea::vertical()
        .id_salt(("texture-expert-list", &open.path))
        .auto_shrink([false, false])
        .show_rows(ui, row, open.images.len(), |ui, range| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            for i in range {
                let (entry, _) = &open.images[i];
                let line = format!("{}  {}", entry.name, entry.facts_list());
                if ui.selectable_label(open.selected == i, line).clicked() {
                    chosen = Some(i);
                }
            }
        });
    if let Some(i) = chosen {
        open.selected = i;
        open.level = 0;
    }
}

/// The selected texture: channels, zoom, level, the preview, its facts and its users.
fn expert_detail(ui: &mut Ui, p: &Palette, pane: &mut TexturePane, height: f32) {
    let Some(entry) = pane
        .open
        .as_ref()
        .and_then(|o| o.images.get(o.selected))
        .map(|(e, _)| e.clone())
    else {
        return;
    };
    let zoom = {
        let Some(open) = pane.open.as_mut() else {
            return;
        };
        ui.horizontal_wrapped(|ui| {
            let channels: Vec<(Channel, &str)> =
                Channel::ALL.iter().map(|&c| (c, c.label())).collect();
            if let Some(c) = segmented(ui, p, &channels, Some(open.channel)) {
                open.channel = c;
            }
            ui.add_space(12.0);
            let label = ui.label("Zoom");
            ui.add(
                egui::Slider::new(&mut open.zoom, 1.0..=8.0)
                    .step_by(1.0)
                    .suffix("×"),
            )
            .labelled_by(label.id);
            if entry.levels > 1 {
                ui.add_space(12.0);
                let label = ui.label("Level");
                let current = open.level.min(entry.levels - 1);
                egui::ComboBox::from_id_salt("texture-level")
                    .selected_text(level_name(&entry, current))
                    .show_ui(ui, |ui| {
                        for level in 0..entry.levels {
                            ui.selectable_value(&mut open.level, level, level_name(&entry, level));
                        }
                    })
                    .response
                    .labelled_by(label.id);
            }
        });
        open.zoom
    };
    ui.add_space(6.0);
    let preview_height = (height - 220.0).max(160.0);
    egui::ScrollArea::both()
        .id_salt("texture-expert-preview")
        .max_height(preview_height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            if let Some(texture) = big_texture(ui, pane) {
                let [w, h] = texture.size().map(|v| v as f32 * zoom);
                picture(ui, p, &texture, egui::vec2(w, h), zoom);
            }
        });
    ui.add_space(8.0);
    let mut facts = vec![
        ("Name", entry.name.clone()),
        ("Size", format!("{}×{}", entry.width, entry.height)),
        ("Format", entry.format.name().to_string()),
        ("Levels", entry.levels.to_string()),
        (
            "Bytes",
            citrustool::deliver::size_text(citrustool_texture::pica::data_size(
                entry.format,
                entry.width,
                entry.height,
                entry.levels,
            ) as u64),
        ),
    ];
    if let Some(inner) = &entry.inner {
        facts.push(("In the archive", inner.clone()));
    }
    egui::Grid::new("texture-expert-facts")
        .num_columns(2)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            for (key, value) in facts {
                ui.label(RichText::new(key).color(p.on_surface_variant));
                ui.label(value);
                ui.end_row();
            }
        });
    if entry.format.lossy() {
        ui.label(
            RichText::new("ETC1 compresses: an imported image comes back close, not exact.")
                .small()
                .color(p.on_surface_variant),
        );
    }
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Used by").color(p.on_surface_variant));
        match pane.used_by.as_ref() {
            Some(index) => match index.get(&entry.name) {
                Some(files) => {
                    for file in files {
                        ui.label(
                            RichText::new(file.rsplit('/').next().unwrap_or(file))
                                .small()
                                .monospace(),
                        )
                        .on_hover_text(file);
                    }
                }
                None => {
                    ui.label(
                        RichText::new("no model names it")
                            .small()
                            .color(p.on_surface_variant),
                    );
                }
            },
            None => {
                if ui
                    .add(outlined(p, "Find models"))
                    .on_hover_text(
                        "Read every model file for the textures its materials name (takes a moment)",
                    )
                    .clicked()
                {
                    pane.used_by = Some(pane.textures.references());
                }
            }
        }
    });
    ui.add_space(6.0);
    transfer(ui, p, pane);
}

/// "Level 1, 32×32".
fn level_name(entry: &citrustool_texture::project::TextureEntry, level: u32) -> String {
    let (w, h) = citrustool_texture::pica::level_size(entry.width, entry.height, level);
    format!("Level {}, {w}×{h}", level + 1)
}

#[cfg(test)]
mod tests {
    use egui_kittest::kittest::Queryable;

    use super::super::tests::{Fixture, fixture, harness, state_at};
    use citrustool_texture::pica::Format;
    use citrustool_texture::testing::{cgfx_bytes, clim_bytes, darc_bytes};

    const MODEL: &str = "0000/romfs/Model/tree.bcres";

    fn with_textures(f: &Fixture) {
        let project = f.dir.path().join("project");
        for (rel, bytes) in [
            (
                MODEL,
                cgfx_bytes(
                    &[
                        ("bark", 16, 8, Format::Rgb565, 2),
                        ("leaf", 8, 8, Format::Etc1A4, 1),
                    ],
                    &["leaf"],
                ),
            ),
            (
                "0000/romfs/Layout/menu.arc",
                darc_bytes(&[("timg/button.bclim", clim_bytes(8, 8, Format::Rgba4))]),
            ),
        ] {
            let path = project.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
    }

    fn files_harness(f: &Fixture) -> egui_kittest::Harness<'static, crate::state::GuiState> {
        with_textures(f);
        let mut harness = harness(state_at(f, "project/"));
        harness.get_by_label("Files (F)").click();
        harness.run();
        harness
    }

    #[test]
    fn texture_files_carry_the_texture_tag_and_show_their_textures() {
        let f = fixture();
        let mut harness = files_harness(&f);
        assert!(
            harness
                .state()
                .files
                .as_ref()
                .unwrap()
                .texture_files
                .contains(MODEL)
        );
        harness.get_by_label("tree.bcres").click();
        harness.run();
        harness.get_by_label("2 textures, Model textures");
        // the thumbnail's name and the selected texture's heading
        assert_eq!(harness.query_all_by_label("bark").count(), 2);
        harness.get_by_label("16×8, RGB565, 2 levels");
        harness.get_by_label("Alpha");
    }

    /// Whether the node labelled `label`, scrolled into view, lies above the bottom bar.
    fn reachable(
        h: &mut egui_kittest::Harness<'static, crate::state::GuiState>,
        label: &str,
    ) -> bool {
        h.get_by_label(label).scroll_to_me();
        h.run();
        let bar = h
            .get_by_label_contains("changed since unpacking")
            .rect()
            .top();
        h.get_by_label(label).rect().bottom() <= bar
    }

    #[test]
    fn the_expert_view_reaches_export_and_import_in_a_small_window() {
        let f = fixture();
        with_textures(&f);
        let mut harness = super::super::tests::harness_sized(
            state_at(&f, "project/"),
            0.25,
            eframe::egui::vec2(1024.0, 700.0),
        );
        harness.get_by_label("Files (F)").click();
        harness.run();
        harness.get_by_label("tree.bcres").click();
        harness.run();
        harness
            .get_by_role_and_label(eframe::egui::accesskit::Role::Button, "Expert")
            .click();
        harness.run();
        assert!(reachable(&mut harness, "Export"));
        assert!(reachable(&mut harness, "Import"));
        harness.get_by_label("Import").click();
        harness.run();
        harness.get_by_label_contains("Export this file first");
    }

    #[test]
    fn the_expert_view_shows_levels_and_facts() {
        let f = fixture();
        let mut harness = files_harness(&f);
        harness.get_by_label("tree.bcres").click();
        harness.run();
        harness
            .get_by_role_and_label(eframe::egui::accesskit::Role::Button, "Expert")
            .click();
        harness.run();
        assert!(harness.query_all_by_label("Zoom").next().is_some());
        assert!(harness.query_all_by_label("Level").next().is_some());
        harness.get_by_label("RGB565");
        harness.get_by_label("Find models").click();
        harness.run();
        // the expert view's own list names the other texture (the simple view's thumbnails
        // are gone while it shows)
        harness.get_all_by_label_contains("leaf").next().unwrap();
        harness.get_by_label("no model names it");
        harness.get_by_label("Simple").click();
        harness.run();
        assert!(harness.query_all_by_label("Zoom").next().is_none());
    }

    fn open_model(harness: &mut egui_kittest::Harness<'static, crate::state::GuiState>) {
        harness.get_by_label("tree.bcres").click();
        harness.run();
    }

    fn pane<'a>(
        harness: &'a egui_kittest::Harness<'static, crate::state::GuiState>,
    ) -> &'a crate::texture::TexturePane {
        &harness.state().texture_panes[0]
    }

    #[test]
    fn the_expert_choices_survive_the_files_pane() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_model(&mut harness);
        harness
            .get_by_role_and_label(eframe::egui::accesskit::Role::Button, "Expert")
            .click();
        harness.run();
        harness.get_by_label("Red").click();
        harness.run();
        assert_eq!(
            pane(&harness).open.as_ref().unwrap().channel,
            crate::texture::Channel::Red
        );
    }

    #[test]
    fn export_this_file_goes_to_its_own_folder_once() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_model(&mut harness);
        harness
            .get_by_role_and_label(eframe::egui::accesskit::Role::Button, "Expert")
            .click();
        harness.run();
        harness.get_all_by_label("Export").last().unwrap().click();
        harness.run();
        assert!(
            f.dir
                .path()
                .join("project textures/tree.bcres/textures.toml")
                .is_file()
        );
        harness.get_all_by_label("Export").last().unwrap().click();
        harness.run();
        assert!(
            harness
                .query_all_by_label_contains("is not empty")
                .next()
                .is_some()
        );
    }

    fn find_png(dir: &std::path::Path, stem: &str) -> std::path::PathBuf {
        for e in std::fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            if path.is_dir() {
                let found = find_png(&path, stem);
                if !found.as_os_str().is_empty() {
                    return found;
                }
            } else if path.file_name().unwrap() == format!("{stem}.png").as_str() {
                return path;
            }
        }
        std::path::PathBuf::new()
    }

    #[test]
    fn the_pane_exports_and_imports_this_file() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_model(&mut harness);
        harness.get_by_label("Export").click();
        harness.run();
        let folder = f.dir.path().join("project textures/tree.bcres");
        let png = find_png(&folder, "bark");
        let mut image = citrustool_texture::folder::read_png(&png).unwrap();
        image
            .pixels
            .iter_mut()
            .for_each(|p| *p = [255, 255, 255, 255]);
        citrustool_texture::folder::write_png(&png, &image).unwrap();
        // the first click only checks
        harness.get_by_label("Import").click();
        harness.run();
        assert!(!pane(&harness).open.as_ref().unwrap().changed);
        harness.get_by_label_contains("1 change");
        super::super::tests::make_stale(&mut harness);
        harness.get_by_label("Apply").click();
        harness.run();
        let open = pane(&harness).open.as_ref().unwrap();
        assert!(open.changed);
        assert_eq!(open.images[0].1.pixels[0], [255, 255, 255, 255]);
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
    fn import_without_an_export_says_where_it_looks() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_model(&mut harness);
        harness.get_by_label("Import").click();
        harness.run();
        harness.get_by_label_contains("Export this file first");
    }

    #[test]
    fn the_expert_view_exports_and_imports_too() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_model(&mut harness);
        assert_eq!(harness.query_all_by_label("Export").count(), 1);
        harness
            .get_by_role_and_label(eframe::egui::accesskit::Role::Button, "Expert")
            .click();
        harness.run();
        // the expert view has its own, in place of the simple view's
        assert!(harness.query_all_by_label("Zoom").next().is_some());
        assert_eq!(harness.query_all_by_label("Export").count(), 1);
        assert_eq!(harness.query_all_by_label("Import").count(), 1);
    }

    #[test]
    fn a_changed_file_offers_restore_and_new_pixels_show() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_model(&mut harness);
        let project = f.dir.path().join("project");
        let textures = citrustool_texture::project::TextureProject::open(&project).unwrap();
        let (entry, mut image) = textures.images(MODEL).unwrap().remove(0);
        image
            .pixels
            .iter_mut()
            .for_each(|p| *p = [255, 255, 255, 255]);
        textures.replace(MODEL, &[(entry, image)]).unwrap();
        harness.run();
        // changed on disk outside the pane: it reads the file again
        assert_eq!(
            pane(&harness).open.as_ref().unwrap().images[0].1.pixels[0],
            [255, 255, 255, 255]
        );
        harness.get_by_label("Restore original").click();
        harness.run();
        assert!(
            !textures
                .files()
                .iter()
                .any(|t| t.path == MODEL && t.changed)
        );
        assert_ne!(
            pane(&harness).open.as_ref().unwrap().images[0].1.pixels[0],
            [255, 255, 255, 255]
        );
    }

    #[test]
    fn a_texture_expert_view_opens_beside_unsaved_text_edits() {
        let f = fixture();
        super::super::text::tests::with_text(&f);
        with_textures(&f);
        let mut harness =
            super::super::tests::harness_stepping(state_at(&f, "project/"), 1.0 / 60.0);
        harness.get_by_label("Files (F)").click();
        harness.run();
        // the dialogue file is below the test window's fold: choose it directly
        harness.state_mut().files.as_mut().unwrap().selected =
            Some("0000/romfs/Script/Talk/NPC_Test.umsbt".into());
        harness.run();
        super::super::text::tests::type_into(&mut harness, None, "!");
        for _ in 0..30 {
            harness.step();
        }
        // the explorer's tree scrolls to the row
        harness.get_by_label("tree.bcres").scroll_to_me();
        harness.run();
        harness.get_by_label("tree.bcres").click();
        harness.get_by_label("tree.bcres").click();
        harness.run();
        // a texture file is no text file: nothing asks, the expert view opens and the edits stay
        assert!(harness.state().texture_panes.iter().any(|t| t.expert));
        assert_eq!(harness.state().texts[0].unsaved(), 1);
    }

    #[test]
    fn the_card_exports_one_romfs_folder() {
        let f = fixture();
        with_textures(&f);
        let out = f.dir.path().join("pngs");
        let mut state = state_at(&f, "project/");
        state.texture_card.output = out.display().to_string();
        state.texture_card.only_folder = "Layout".into();
        let mut harness = harness(state);
        harness.get_by_label("Textures (G)").click();
        harness.run();
        harness.get_by_label("Only this RomFS folder");
        harness.get_all_by_label("Export").last().unwrap().click();
        harness.run();
        assert!(
            harness
                .query_all_by_label_contains("Exported 1 texture of 1 file")
                .next()
                .is_some()
        );
    }

    #[test]
    fn the_card_exports_and_checks_an_import() {
        let f = fixture();
        with_textures(&f);
        let out = f.dir.path().join("pngs");
        let mut state = state_at(&f, "project/");
        state.texture_card.output = out.display().to_string();
        let mut harness = harness(state);
        harness.get_by_label("Textures (G)").click();
        harness.run();
        harness.get_all_by_label("Export").last().unwrap().click();
        harness.run();
        assert!(
            harness
                .query_all_by_label_contains("Exported 3 textures of 2 files")
                .next()
                .is_some()
        );
        assert!(out.join("textures.toml").is_file());
        harness.get_by_label("Import").click();
        harness.run();
        harness.state_mut().texture_card.folder = out.display().to_string();
        harness.get_by_label("Check").click();
        harness.run();
        harness.get_by_label("0 textures change, 0 refused, 3 unchanged");
    }

    #[test]
    fn the_icon_file_shows_its_pictures_and_its_names() {
        let f = fixture();
        let project = f.dir.path().join("project");
        let icon = project.join("0000/exefs/icon.bin");
        std::fs::create_dir_all(icon.parent().unwrap()).unwrap();
        let mut bytes = citrustool_texture::testing::smdh_bytes();
        let title = citrustool_texture::smdh::Title {
            short: "Old".into(),
            ..Default::default()
        };
        citrustool_texture::smdh::set_title(&mut bytes, 1, &title).unwrap();
        std::fs::write(&icon, &bytes).unwrap();
        let mut h = harness(state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("icon.bin").click();
        h.run();
        h.get_by_label("2 textures, Title icon");
        h.get_by_label("Names").click();
        h.run();
        h.get_by_label("Short name");
        assert_eq!(
            h.state().texture_panes[0].names.as_ref().unwrap().language,
            1
        );
        h.state_mut().texture_panes[0]
            .names
            .as_mut()
            .unwrap()
            .titles[1]
            .short = "New".into();
        h.run();
        assert_eq!(std::fs::read(&icon).unwrap(), bytes, "not before saving");
        h.get_by_label("Save names").click();
        h.run();
        let now = citrustool_texture::smdh::titles(&std::fs::read(&icon).unwrap()).unwrap();
        assert_eq!(now[1].short, "New");
    }

    #[test]
    fn a_fonts_pane_finds_a_character_and_saves_its_widths() {
        let f = fixture();
        let project = f.dir.path().join("project");
        let font = project.join("0000/romfs/font/f.bcfnt");
        std::fs::create_dir_all(font.parent().unwrap()).unwrap();
        let before = citrustool_texture::testing::font_bytes(0x41);
        std::fs::write(&font, &before).unwrap();
        let mut h = harness(state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("f.bcfnt").click();
        h.run();
        h.get_by_label("Characters");
        {
            let pane = &mut h.state_mut().texture_panes[0];
            pane.font_char = "B".into();
            pane.font_find("0000/romfs/font/f.bcfnt");
            pane.font_widths.as_mut().unwrap().1.advance = 3;
        }
        h.run();
        assert_eq!(std::fs::read(&font).unwrap(), before, "not before saving");
        h.get_by_label("Save widths").click();
        h.run();
        let bytes = std::fs::read(&font).unwrap();
        let font = citrustool_texture::bcfnt::FontWidths::parse(&bytes).unwrap();
        assert_eq!((font.advance('B'), font.advance('A')), (3, 8));
    }

    #[test]
    fn a_font_lacking_the_character_offers_to_add_it() {
        let f = fixture();
        let project = f.dir.path().join("project");
        let font = project.join("0000/romfs/font/f.bcfnt");
        std::fs::create_dir_all(font.parent().unwrap()).unwrap();
        std::fs::write(&font, citrustool_texture::testing::font_bytes(0x41)).unwrap();
        let mut h = harness(state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("f.bcfnt").click();
        h.run();
        {
            let pane = &mut h.state_mut().texture_panes[0];
            pane.font_char = "Z".into();
            pane.font_find("0000/romfs/font/f.bcfnt");
        }
        h.run();
        h.get_by_label("Add from PNG…");
        let png = f.dir.path().join("c.png");
        citrustool_texture::folder::write_png(&png, &citrustool_texture::pica::Rgba::new(7, 7))
            .unwrap();
        let pane = &mut h.state_mut().texture_panes[0];
        pane.font_add("0000/romfs/font/f.bcfnt", &png);
        assert!(pane.font_widths.is_some());
        assert!(matches!(
            pane.font_status,
            Some(crate::state::Status::Info(_))
        ));
    }
}
