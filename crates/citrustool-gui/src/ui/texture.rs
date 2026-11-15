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

/// An image file's simple view: its stored sizes side by side, colour or alpha only, and
/// Replace, Save, Save all sizes, Put the original back; a file of several images lists them on
/// the left. Icons, fonts, particle images and banners keep [`pane`]. Returns false when the
/// pane cannot open.
pub(super) fn image_pane(ui: &mut Ui, p: &Palette, state: &mut GuiState, path: &str) -> bool {
    let Some(pane) = state.texture_pane() else {
        return false;
    };
    pane.choose(path);
    let holder = pane
        .open
        .as_ref()
        .filter(|o| o.path == path)
        .and_then(|o| o.holder);
    if matches!(
        holder,
        Some(Holder::Font | Holder::Icon | Holder::PackedIcon | Holder::Ptcl | Holder::Banner)
    ) {
        return self::pane(ui, p, state, path);
    }
    if let Some((_, why)) = pane.load_error.clone().filter(|(f, _)| f == path) {
        let name = path.rsplit('/').next().unwrap_or(path);
        ui.label(RichText::new(name).family(FontFamily::Name(MEDIUM.into())));
        ui.label(RichText::new(format!("These images cannot be read: {why}")).color(p.warn));
        return true;
    }
    let Some(total) = pane.open.as_ref().map(|o| o.images.len()) else {
        return true;
    };
    if total == 0 {
        ui.label(RichText::new("This file has no images.").color(p.on_surface_variant));
        return true;
    }
    if total > 1 {
        let width = (ui.available_width() * 0.3).clamp(160.0, 260.0);
        let height = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(width, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| image_list(ui, p, pane),
            );
            ui.separator();
            ui.vertical(|ui| sizes_view(ui, p, pane));
        });
    } else {
        sizes_view(ui, p, pane);
    }
    true
}

/// The list of a file's images: name, size, format.
fn image_list(ui: &mut Ui, p: &Palette, pane: &mut TexturePane) {
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let mut facts = vec![count(open.images.len(), "texture", "textures")];
    if let Some(holder) = open.holder {
        facts.push(holder_word(holder).to_string());
    }
    ui.label(RichText::new(facts.join(", ")).color(p.on_surface_variant));
    ui.add_space(4.0);
    let row = ui.spacing().interact_size.y;
    let mut chosen = None;
    egui::ScrollArea::vertical()
        .id_salt(("texture-image-list", &open.path))
        .auto_shrink([false, true])
        .show_rows(ui, row, open.images.len(), |ui, range| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            for i in range {
                let (entry, _) = &open.images[i];
                let line = format!(
                    "{}, {}×{}, {}",
                    entry.name,
                    entry.width,
                    entry.height,
                    entry.format.name()
                );
                if ui.selectable_label(open.selected == i, line).clicked() {
                    chosen = Some(i);
                }
            }
        });
    if let Some(i) = chosen
        && i != open.selected
    {
        open.selected = i;
        open.level = 0;
        // the last line was about the other image
        pane.exported = None;
    }
}

/// The selected image's GPU textures, one per stored size, made when the image or the switch
/// changes.
fn size_textures(ui: &Ui, pane: &mut TexturePane) -> Vec<egui::TextureHandle> {
    let Some(key) = pane.open.as_ref().map(|o| (o.selected, o.alpha_only)) else {
        return Vec::new();
    };
    let stale = pane
        .open
        .as_ref()
        .is_some_and(|o| o.sizes.as_ref().is_none_or(|(k, _)| *k != key));
    if stale {
        let levels = pane.selected_levels();
        let Some(open) = pane.open.as_mut() else {
            return Vec::new();
        };
        let made = levels
            .iter()
            .enumerate()
            .map(|(n, image)| {
                ui.ctx().load_texture(
                    format!("texture-size-{}-{key:?}-{n}", open.path),
                    crate::texture::simple_view(image, key.1),
                    egui::TextureOptions::NEAREST,
                )
            })
            .collect();
        open.sizes = Some((key, made));
    }
    pane.open
        .as_ref()
        .and_then(|o| o.sizes.as_ref())
        .map(|(_, t)| t.clone())
        .unwrap_or_default()
}

/// The chosen image: its sizes side by side, the switch, the note and the actions.
fn sizes_view(ui: &mut Ui, p: &Palette, pane: &mut TexturePane) {
    let textures = size_textures(ui, pane);
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let Some((entry, _)) = open.images.get(open.selected) else {
        return;
    };
    let entry = entry.clone();
    let changed = open.changed;
    let several = textures.len() > 1;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(&entry.name)
                .family(FontFamily::Name(MEDIUM.into()))
                .size(16.0),
        );
        let mut facts = format!("{}×{}, {}", entry.width, entry.height, entry.format.name());
        if several {
            facts.push_str(&format!(", {}", count(textures.len(), "size", "sizes")));
        }
        ui.label(RichText::new(facts).color(p.on_surface_variant));
    });
    ui.add_space(6.0);
    let choices = [(false, "Colour"), (true, "Alpha only")];
    if let Some(choice) = segmented(ui, p, &choices, Some(open.alpha_only)) {
        open.alpha_only = choice;
    }
    ui.add_space(10.0);
    if let Some(first) = textures.first() {
        let gap = 20.0;
        let h0 = first.size()[1] as f32;
        let total: f32 = textures.iter().map(|t| t.size()[0] as f32).sum();
        let room = ui.available_width() - gap * (textures.len() - 1) as f32;
        // a small size's column is as wide as its label
        let label = 96.0;
        let first_try = room / total;
        let extra: f32 = textures
            .iter()
            .map(|t| (label - t.size()[0] as f32 * first_try).max(0.0))
            .sum();
        let scale = ((room - extra) / total).min(300.0 / h0).clamp(0.01, 8.0);
        let tallest = h0 * scale;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (n, texture) in textures.iter().enumerate() {
                let [w, h] = texture.size().map(|v| v as f32 * scale);
                ui.vertical(|ui| {
                    // the pictures stand on one line, their labels under them
                    let (rect, _) = ui
                        .allocate_exact_size(egui::vec2(w.max(1.0), tallest), egui::Sense::hover());
                    let picture = egui::Rect::from_min_size(
                        egui::pos2(rect.left(), rect.bottom() - h),
                        egui::vec2(w, h),
                    );
                    checkerboard(ui, p, picture);
                    ui.painter().image(
                        texture.id(),
                        picture,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    ui.painter().rect_stroke(
                        picture,
                        0.0,
                        egui::Stroke::new(1.0, p.outline_variant),
                        egui::StrokeKind::Outside,
                    );
                    let [tw, th] = texture.size();
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("Level {}, {tw}×{th}", n + 1))
                                .small()
                                .color(p.on_surface_variant),
                        )
                        .extend(),
                    );
                });
            }
        });
    }
    if several {
        ui.add_space(8.0);
        ui.add(
            egui::Label::new(
                RichText::new(
                    "The game keeps smaller copies for things far away. When you replace the \
                     image, the smaller copies are made again from yours.",
                )
                .color(p.on_surface_variant),
            )
            .wrap(),
        );
    }
    ui.add_space(10.0);
    let (mut replace, mut save, mut save_all, mut restore) = (false, false, false, false);
    ui.horizontal_wrapped(|ui| {
        replace = ui
            .add(filled(p, "Replace with a PNG"))
            .on_hover_text(format!(
                "Choose a PNG of {}×{}: it is stored as {}{}; the original is kept",
                entry.width,
                entry.height,
                entry.format.name(),
                if several {
                    ", the smaller sizes made again from it"
                } else {
                    ""
                }
            ))
            .clicked();
        save = ui
            .add(outlined(p, "Save as PNG"))
            .on_hover_text("Write this image, full size, as a PNG file of your choice")
            .clicked();
        if several {
            save_all = ui
                .add(outlined(p, "Save all sizes"))
                .on_hover_text("Write every size as its own PNG into a folder of your choice")
                .clicked();
        }
        restore = ui
            .add_enabled(changed, outlined(p, "Put the original back"))
            .on_hover_text("Put this file back as unpacked")
            .on_disabled_hover_text("Nothing in this file has changed yet")
            .clicked();
    });
    let stem = crate::texture::file_stem(&entry.name);
    if replace
        && let Some(png) = rfd::FileDialog::new()
            .add_filter("PNG", &["png"])
            .pick_file()
    {
        pane.replace_png(&png);
    }
    if save
        && let Some(out) = rfd::FileDialog::new()
            .add_filter("PNG", &["png"])
            .set_file_name(format!("{stem}.png"))
            .save_file()
    {
        pane.save_png(&out);
    }
    if save_all && let Some(out) = rfd::FileDialog::new().pick_folder() {
        pane.save_sizes(&out);
    }
    if restore {
        pane.restore();
    }
    if let Some(result) = &pane.exported {
        let (line, tone) = match result {
            Status::Info(line) => (line, p.on_surface_variant),
            Status::Error(line) => (line, p.warn),
        };
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(line).color(tone)).wrap());
    }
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
    if let Some(i) = chosen
        && i != open.selected
    {
        open.selected = i;
        open.level = 0;
        // the last line was about the other image
        pane.exported = None;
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
    use egui_kittest::kittest::{NodeT, Queryable};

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
        // the list's row and the chosen image's heading
        harness.get_by_label("bark, 16×8, RGB565");
        harness.get_by_label("bark");
        harness.get_by_label("16×8, RGB565, 2 sizes");
        harness.get_by_label("Alpha only");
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

    fn open_expert(harness: &mut egui_kittest::Harness<'static, crate::state::GuiState>) {
        harness
            .get_by_role_and_label(eframe::egui::accesskit::Role::Button, "Expert")
            .click();
        harness.run();
    }

    fn pane<'a>(
        harness: &'a egui_kittest::Harness<'static, crate::state::GuiState>,
    ) -> &'a crate::texture::TexturePane {
        &harness.state().texture_panes[0]
    }

    fn pane_mut<'a>(
        harness: &'a mut egui_kittest::Harness<'static, crate::state::GuiState>,
    ) -> &'a mut crate::texture::TexturePane {
        &mut harness.state_mut().texture_panes[0]
    }

    /// A white PNG of `w`×`h` in the fixture's folder.
    fn white_png(f: &Fixture, w: usize, h: usize) -> std::path::PathBuf {
        let png = f.dir.path().join(format!("white-{w}x{h}.png"));
        let image = citrustool_texture::pica::Rgba {
            width: w,
            height: h,
            pixels: vec![[255, 255, 255, 255]; w * h],
        };
        citrustool_texture::folder::write_png(&png, &image).unwrap();
        png
    }

    fn textures(f: &Fixture) -> citrustool_texture::project::TextureProject {
        citrustool_texture::project::TextureProject::open(&f.dir.path().join("project")).unwrap()
    }

    fn size_ids(
        harness: &egui_kittest::Harness<'static, crate::state::GuiState>,
    ) -> Vec<eframe::egui::TextureId> {
        let open = pane(harness).open.as_ref().unwrap();
        open.sizes
            .as_ref()
            .unwrap()
            .1
            .iter()
            .map(|t| t.id())
            .collect()
    }

    #[test]
    fn sizes_side_by_side_with_labels() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_model(&mut harness);
        let one = harness.get_by_label("Level 1, 16×8").rect();
        let two = harness.get_by_label("Level 2, 8×8").rect();
        // side by side, the largest first, their labels on one line under the pictures
        assert!(two.left() >= one.right());
        assert!((two.bottom() - one.bottom()).abs() < 2.0);
        harness.get_by_label("16×8, RGB565, 2 sizes");
        harness.get_by_label_contains("made again from yours");
        // uploaded once, not per frame
        let ids = size_ids(&harness);
        assert_eq!(ids.len(), 2);
        harness.run();
        harness.run();
        assert_eq!(size_ids(&harness), ids);
    }

    #[test]
    fn alpha_only_shows_alpha() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_model(&mut harness);
        let before = size_ids(&harness);
        harness.get_by_label("Alpha only").click();
        harness.run();
        assert!(pane(&harness).open.as_ref().unwrap().alpha_only);
        assert_ne!(size_ids(&harness), before);
        let image = citrustool_texture::pica::Rgba {
            width: 2,
            height: 1,
            pixels: vec![[10, 20, 30, 40], [50, 60, 70, 200]],
        };
        let alpha = crate::texture::simple_view(&image, true);
        assert_eq!(alpha.pixels[0], eframe::egui::Color32::from_gray(40));
        assert_eq!(alpha.pixels[1], eframe::egui::Color32::from_gray(200));
        let colour = crate::texture::simple_view(&image, false);
        assert_eq!(
            colour.pixels[1],
            eframe::egui::Color32::from_rgba_unmultiplied(50, 60, 70, 200)
        );
        harness.get_by_label("Colour").click();
        harness.run();
        assert!(!pane(&harness).open.as_ref().unwrap().alpha_only);
    }

    #[test]
    fn replace_keeps_format_size_and_levels() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_model(&mut harness);
        // nothing is written before a click
        assert!(!textures(&f).changed(MODEL));
        let before = std::fs::read(f.dir.path().join("project").join(MODEL)).unwrap();
        // a PNG of another size is refused, and says why
        let wrong = white_png(&f, 8, 8);
        pane_mut(&mut harness).replace_png(&wrong);
        harness.run();
        harness.get_by_label_contains("Not replaced");
        harness.get_by_label_contains("scale it to 16×8");
        assert_eq!(
            std::fs::read(f.dir.path().join("project").join(MODEL)).unwrap(),
            before
        );
        let png = white_png(&f, 16, 8);
        pane_mut(&mut harness).replace_png(&png);
        harness.run();
        harness.get_by_label_contains("Replaced bark");
        let textures = textures(&f);
        let bark = textures
            .entries(MODEL)
            .unwrap()
            .into_iter()
            .find(|e| e.name == "bark")
            .unwrap();
        assert_eq!(
            (bark.width, bark.height, bark.format, bark.levels),
            (16, 8, Format::Rgb565, 2)
        );
        let levels = textures.levels(MODEL, "bark").unwrap();
        assert_eq!(levels.len(), 2);
        assert!(levels[1].pixels.iter().all(|p| *p == [255, 255, 255, 255]));
        assert!(pane(&harness).open.as_ref().unwrap().changed);
    }

    #[test]
    fn save_all_sizes_writes_one_png_per_level() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_model(&mut harness);
        let out = f.dir.path().join("sizes");
        pane_mut(&mut harness).save_sizes(&out);
        harness.run();
        let sizes: Vec<(usize, usize)> = ["bark_level1.png", "bark_level2.png"]
            .iter()
            .map(|n| {
                let image = citrustool_texture::folder::read_png(&out.join(n)).unwrap();
                (image.width, image.height)
            })
            .collect();
        assert_eq!(sizes, [(16, 8), (8, 8)]);
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 2);
        harness.get_by_label_contains("Saved 2 sizes");
        // a second save leaves the PNGs there alone
        pane_mut(&mut harness).save_sizes(&out);
        harness.run();
        harness.get_by_label_contains("already there");
        let one = f.dir.path().join("bark.png");
        pane_mut(&mut harness).save_png(&one);
        let image = citrustool_texture::folder::read_png(&one).unwrap();
        assert_eq!((image.width, image.height), (16, 8));
        // saving writes nothing into the project
        assert!(!textures(&f).changed(MODEL));
    }

    #[test]
    fn choosing_another_image_or_file_clears_the_last_line() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_model(&mut harness);
        let wrong = white_png(&f, 8, 8);
        pane_mut(&mut harness).replace_png(&wrong);
        harness.run();
        harness.get_by_label_contains("Not replaced");
        harness.get_by_label("leaf, 8×8, ETC1A4").click();
        harness.run();
        assert!(pane(&harness).exported.is_none());
        assert!(harness.query_by_label_contains("Not replaced").is_none());
        let wrong = white_png(&f, 4, 4);
        pane_mut(&mut harness).replace_png(&wrong);
        harness.run();
        harness.get_by_label_contains("Not replaced");
        harness.get_by_label("menu.arc").click();
        harness.run();
        assert!(pane(&harness).exported.is_none());
        assert!(harness.query_by_label_contains("Not replaced").is_none());
    }

    #[test]
    fn a_failed_save_of_all_sizes_leaves_nothing_behind() {
        let f = fixture();
        let out = f.dir.path().join("sizes");
        let good = citrustool_texture::pica::Rgba {
            width: 2,
            height: 2,
            pixels: vec![[1, 2, 3, 4]; 4],
        };
        // pixels that do not fill the size: the PNG cannot be written
        let bad = citrustool_texture::pica::Rgba {
            width: 2,
            height: 2,
            pixels: Vec::new(),
        };
        let set = [
            ("a_level1.png".to_string(), good.clone()),
            ("a_level2.png".to_string(), bad),
        ];
        assert!(crate::texture::save_set(&out, &set).is_err());
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0);
        let set = [
            ("a_level1.png".to_string(), good.clone()),
            ("a_level2.png".to_string(), good),
        ];
        crate::texture::save_set(&out, &set).unwrap();
        let mut names: Vec<_> = std::fs::read_dir(&out)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["a_level1.png", "a_level2.png"]);
        assert_eq!(crate::texture::file_stem("timg/a\\b"), "timg_a_b");
    }

    #[test]
    fn put_the_original_back() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_model(&mut harness);
        // offered, but not before there is something to put back
        assert!(
            harness
                .get_by_label("Put the original back")
                .accesskit_node()
                .is_disabled()
        );
        let png = white_png(&f, 16, 8);
        pane_mut(&mut harness).replace_png(&png);
        harness.run();
        assert!(textures(&f).changed(MODEL));
        harness.get_by_label("Put the original back").click();
        harness.run();
        assert!(!textures(&f).changed(MODEL));
        assert!(!pane(&harness).open.as_ref().unwrap().changed);
    }

    #[test]
    fn several_images_list_and_choose() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_model(&mut harness);
        harness.get_by_label("bark, 16×8, RGB565");
        harness.get_by_label("leaf, 8×8, ETC1A4").click();
        harness.run();
        assert_eq!(pane(&harness).open.as_ref().unwrap().selected, 1);
        harness.get_by_label("leaf");
        harness.get_by_label("8×8, ETC1A4");
        // a file of one image has no list
        harness.get_by_label("menu.arc").click();
        harness.run();
        harness.get_by_label("button");
        assert!(harness.query_by_label_contains("button,").is_none());
        harness.get_by_label("Level 1, 8×8");
    }

    /// The simple image view at 1440 × 900 dark, one synthetic image of four sizes, to
    /// `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_simple_image_view() {
        use eframe::egui;
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        with_textures(&f);
        const SKY: &str = "0000/romfs/Texture/sky.bcres";
        let file = f.dir.path().join("project").join(SKY);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(
            &file,
            cgfx_bytes(&[("sky", 128, 64, Format::Rgba8, 4)], &[]),
        )
        .unwrap();
        let textures = textures(&f);
        let (entry, mut image) = textures.images(SKY).unwrap().remove(0);
        for (i, px) in image.pixels.iter_mut().enumerate() {
            let (x, y) = (i % 128, i / 128);
            let sun = (x as i32 - 92).pow(2) + (y as i32 - 20).pow(2) < 150;
            *px = if sun {
                [250, 214, 120, 255]
            } else {
                [60 + y as u8, 120 + y as u8, 200, 255 - (x as u8)]
            };
        }
        textures.replace(SKY, &[(entry, image)]).unwrap();
        let mut state = super::super::tests::state_at(&f, "project/");
        state.theme = egui::ThemePreference::Dark;
        state.sync_form();
        state.open_files(Some(SKY.into()));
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
        h.render()
            .unwrap()
            .save(dir.join("stage5-image-simple.png"))
            .unwrap();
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
    fn the_expert_exports_and_imports_this_file() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_model(&mut harness);
        open_expert(&mut harness);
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
        harness.get_by_label("Simple").click();
        harness.run();
        harness.get_by_label("Put the original back").click();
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
        open_expert(&mut harness);
        harness.get_by_label("Import").click();
        harness.run();
        harness.get_by_label_contains("Export this file first");
    }

    #[test]
    fn the_file_export_and_import_live_in_the_expert_view() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_model(&mut harness);
        // the simple image view has Save as PNG and Save all sizes instead
        assert_eq!(harness.query_all_by_label("Export").count(), 0);
        assert_eq!(harness.query_all_by_label("Import").count(), 0);
        open_expert(&mut harness);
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
        harness.get_by_label("Put the original back").click();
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
