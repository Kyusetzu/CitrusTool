//! The image expert view, in the file view's middle: the file's images on the left, four tabs
//! (Channels, Format and sizes, Pixels, File) in the middle and the image's facts, its users and
//! the file's export and import on the right. Ctrl Tab and Ctrl Shift Tab go through the tabs.

use eframe::egui::{self, Color32, FontFamily, RichText, Ui};

use super::expert::{bytes_text, hex_lines, tab_bar};
use super::texture::{big_texture, checkerboard, level_name, picture, transfer};
use crate::icons::Icon;
use crate::scheme::Roles;
use crate::texture::{Channel, GPU_FORMATS, ImageTab, PIXEL_ZOOMS, TexturePane, view};
use crate::theme::MEDIUM;
use crate::widgets;
use citrustool::front::text::count;
use citrustool::front::texture::holder_word;
use citrustool_texture::pica::{self, Format};
use citrustool_texture::project::TextureEntry;

/// The right column's width.
const SIDE: f32 = 254.0;
/// The room the view needs; a smaller window scrolls it.
const MIN: egui::Vec2 = egui::vec2(760.0, 360.0);

/// The expert view's content, drawn in the file view's middle.
pub(super) fn expert(ui: &mut Ui, roles: &Roles, pane: &mut TexturePane, threads: bool) {
    let Some((path, total)) = pane.open.as_ref().map(|o| (o.path.clone(), o.images.len())) else {
        return;
    };
    keys(ui, pane);
    let name = path.rsplit('/').next().unwrap_or(&path).to_string();
    super::at_least(ui, "texture-expert", MIN, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(&name)
                    .family(FontFamily::Name(MEDIUM.into()))
                    .size(18.0),
            );
            let total = count(total, "texture", "textures");
            ui.label(RichText::new(total).color(roles.on_surface_variant));
        });
        let tabs = ImageTab::ALL.map(|t| (t, t.label()));
        if let Some(tab) = tab_bar(ui, &tabs, pane.tab) {
            pane.tab = tab;
        }
        ui.add_space(6.0);
        let r = crate::look::of(ui).roles;
        let height = ui.available_height();
        let width = ui.available_width();
        let list = width * 0.2;
        let middle = (width - list - SIDE - 2.0 * crate::look::SIZE.gap).max(160.0);
        let cards = [
            (r.surface_container_low, list),
            (r.surface_container_lowest, middle),
            (r.surface_container, 0.0),
        ];
        super::columns(ui, height, cards, |ui, column| match column {
            0 => texture_list(ui, pane),
            1 if pane.tab == ImageTab::Pixels => {
                let height = ui.available_height();
                pixels_tab(ui, roles, pane, height);
            }
            1 => {
                let height = ui.available_height();
                egui::ScrollArea::vertical()
                    .id_salt(("texture-expert-tab", pane.tab.label()))
                    .auto_shrink([false, true])
                    .show(ui, |ui| match pane.tab {
                        ImageTab::Channels => channels_tab(ui, roles, pane, height),
                        ImageTab::Format => format_tab(ui, roles, pane, threads),
                        ImageTab::File => file_tab(ui, roles, pane),
                        ImageTab::Pixels => {}
                    });
            }
            // a short window still reaches the facts and the export
            _ => {
                egui::ScrollArea::vertical()
                    .id_salt("texture-expert-side")
                    .auto_shrink([false, true])
                    .show(ui, |ui| side(ui, roles, pane));
            }
        });
    });
    if pane.comparing() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(80));
    }
}

/// Ctrl Tab and Ctrl Shift Tab change the tab; in the Pixels tab the arrows move the pinned
/// pixel and + and - zoom.
fn keys(ui: &mut Ui, pane: &mut TexturePane) {
    let shortcut = |ui: &mut Ui, modifiers, key| {
        ui.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(modifiers, key)))
    };
    if let Some(step) = super::expert::tab_step(ui) {
        pane.tab = pane.tab.step(step);
    }
    // the keys belong to the grid only while it has the focus or the pointer: a focused
    // slider or combo box keeps its own
    let grid = ui
        .ctx()
        .read_response(grid_id())
        .is_some_and(|r| r.hovered() || r.has_focus());
    if pane.tab != ImageTab::Pixels || !grid {
        return;
    }
    let size = pane.level_image().map(|i| (i.width, i.height));
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let none = egui::Modifiers::NONE;
    let zoom_in = shortcut(ui, none, egui::Key::Plus) || shortcut(ui, none, egui::Key::Equals);
    let zoom_out = shortcut(ui, none, egui::Key::Minus);
    let at = PIXEL_ZOOMS
        .iter()
        .position(|&z| z >= open.pixel_zoom)
        .unwrap_or(PIXEL_ZOOMS.len() - 1);
    if zoom_in {
        open.pixel_zoom = PIXEL_ZOOMS[(at + 1).min(PIXEL_ZOOMS.len() - 1)];
    } else if zoom_out {
        open.pixel_zoom = PIXEL_ZOOMS[at.saturating_sub(1)];
    }
    let (Some((x, y)), Some((w, h))) = (open.pinned, size) else {
        return;
    };
    if w == 0 || h == 0 {
        return;
    }
    for (key, dx, dy) in [
        (egui::Key::ArrowLeft, -1, 0),
        (egui::Key::ArrowRight, 1, 0),
        (egui::Key::ArrowUp, 0, -1),
        (egui::Key::ArrowDown, 0, 1),
    ] {
        if shortcut(ui, none, key) {
            let x = x.saturating_add_signed(dx).min(w - 1);
            let y = y.saturating_add_signed(dy).min(h - 1);
            open.pinned = Some((x, y));
        }
    }
}

/// The Pixels tab's grid, whose focus or hover the keys need.
fn grid_id() -> egui::Id {
    egui::Id::unique("texture-expert-pixel-grid")
}

/// The expert view's list of the file's textures.
fn texture_list(ui: &mut Ui, pane: &mut TexturePane) {
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let chosen = super::texture::image_rows(ui, "texture-expert-list", [false, false], open, |e| {
        format!("{}  {}", e.name, e.facts_list())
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

fn selected_entry(pane: &TexturePane) -> Option<TextureEntry> {
    pane.open
        .as_ref()
        .and_then(|o| o.images.get(o.selected))
        .map(|(e, _)| e.clone())
}

/// The level choice, for an image with several.
fn level_choice(ui: &mut Ui, pane: &mut TexturePane, entry: &TextureEntry, id: &str) {
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    if entry.levels <= 1 {
        return;
    }
    // a sized child, so a wrapping row moves it whole
    ui.allocate_ui(egui::vec2(220.0, crate::look::SIZE.button), |ui| {
        super::editor::field_row(ui, |ui| level_combo(ui, open, entry, id));
    });
}

fn level_combo(
    ui: &mut Ui,
    open: &mut crate::texture::OpenTextures,
    entry: &TextureEntry,
    id: &str,
) {
    let t = crate::look::of(ui);
    let label = ui.label("Level");
    let current = open.level.min(entry.levels - 1);
    let bch = open.holder.is_some_and(|h| h.is_bch());
    let shown = level_name(entry, current, bch);
    widgets::select(ui, &t, id, &shown, 150.0, |ui| {
        for level in 0..entry.levels {
            ui.selectable_value(&mut open.level, level, level_name(entry, level, bch));
        }
    })
    .labelled_by(label.id);
}

/// A two-column grid of facts.
pub(super) fn facts(ui: &mut Ui, roles: &Roles, id: &str, rows: &[(&str, String)]) {
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            for (key, value) in rows {
                ui.label(RichText::new(*key).color(roles.on_surface_variant));
                ui.label(value);
                ui.end_row();
            }
        });
}

pub(super) fn heading(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).family(FontFamily::Name(MEDIUM.into())));
}

/// The right column: the image's facts, the models that use it, and the file's export and
/// import.
fn side(ui: &mut Ui, roles: &Roles, pane: &mut TexturePane) {
    let Some(entry) = selected_entry(pane) else {
        return;
    };
    let mut rows = vec![
        ("Name", entry.name.clone()),
        ("Size", format!("{}×{}", entry.width, entry.height)),
        ("Format", entry.format.name().to_string()),
        ("Levels", entry.levels.to_string()),
        (
            "Bytes",
            citrustool::deliver::size_text(pica::data_size(
                entry.format,
                entry.width,
                entry.height,
                entry.levels,
            ) as u64),
        ),
    ];
    if let Some(inner) = &entry.inner {
        rows.push(("In the archive", inner.clone()));
    }
    facts(ui, roles, "texture-expert-facts", &rows);
    if entry.format.lossy() {
        ui.add(
            egui::Label::new(
                RichText::new("ETC1 compresses: an imported image comes back close, not exact.")
                    .small()
                    .color(roles.on_surface_variant),
            )
            .wrap(),
        );
    }
    ui.add_space(8.0);
    used_by(ui, roles, pane, &entry.name);
    ui.add_space(8.0);
    transfer(ui, roles, pane);
}

/// The red, green, blue and alpha thumbnails of the chosen level, made once per image and
/// level.
fn channel_thumbs(ui: &Ui, pane: &mut TexturePane) -> Vec<egui::TextureHandle> {
    let Some((key, path)) = pane
        .open
        .as_ref()
        .map(|o| ((o.selected, o.level), o.path.clone()))
    else {
        return Vec::new();
    };
    let stale = pane
        .open
        .as_ref()
        .is_some_and(|o| o.channel_thumbs.as_ref().is_none_or(|(k, _)| *k != key));
    if stale {
        use citrustool_texture::inspect::{Channel as Part, channel};
        let Some(image) = pane.level_image() else {
            return Vec::new();
        };
        let made: Vec<egui::TextureHandle> = [Part::Red, Part::Green, Part::Blue, Part::Alpha]
            .iter()
            .enumerate()
            .map(|(n, &part)| {
                ui.ctx().load_texture(
                    format!("texture-channel-{path}-{key:?}-{n}"),
                    view(&channel(image, part), Channel::Rgb),
                    egui::TextureOptions::NEAREST,
                )
            })
            .collect();
        if let Some(open) = pane.open.as_mut() {
            open.channel_thumbs = Some((key, made));
        }
    }
    pane.open
        .as_ref()
        .and_then(|o| o.channel_thumbs.as_ref())
        .map(|(_, t)| t.clone())
        .unwrap_or_default()
}

/// Channels: the channel choice, zoom and level; the four channels small; the chosen one
/// large; a histogram per channel and of the luminance; counts.
fn channels_tab(ui: &mut Ui, roles: &Roles, pane: &mut TexturePane, height: f32) {
    let Some(entry) = selected_entry(pane) else {
        return;
    };
    let mut zoom = pane.open.as_ref().map_or(1.0, |o| o.zoom);
    if let Some(open) = pane.open.as_mut() {
        let channels: Vec<(Channel, &str)> = Channel::ALL.iter().map(|&c| (c, c.label())).collect();
        // chips wrap where a segmented button would be cut
        let t = crate::look::of(ui);
        ui.horizontal_wrapped(|ui| {
            for (channel, name) in channels {
                let chip = widgets::filter_chip(&t, name, open.channel == channel);
                if ui.add(chip).clicked() {
                    open.channel = channel;
                }
            }
        });
    }
    // child rows do not wrap: every row stays narrower than the column
    let t = crate::look::of(ui);
    let row = std::mem::replace(&mut ui.spacing_mut().interact_size.y, t.size.button);
    ui.horizontal_wrapped(|ui| {
        if let Some(open) = pane.open.as_mut() {
            let label = ui.label("Zoom");
            widgets::Slider::new(&t, 1.0..=8.0, "Zoom")
                .step(1.0)
                .suffix("×")
                .width(100.0)
                .dense()
                .show_with_value(ui, &mut zoom)
                .labelled_by(label.id);
            open.zoom = zoom;
        }
        ui.add_space(12.0);
        level_choice(ui, pane, &entry, "texture-level");
    });
    ui.spacing_mut().interact_size.y = row;
    ui.add_space(6.0);
    let thumbs = channel_thumbs(ui, pane);
    let current = pane.open.as_ref().map(|o| o.channel);
    let mut chosen = None;
    ui.horizontal_wrapped(|ui| {
        for (texture, (part, name)) in thumbs.iter().zip([
            (Channel::Red, "Red channel"),
            (Channel::Green, "Green channel"),
            (Channel::Blue, "Blue channel"),
            (Channel::Alpha, "Alpha channel"),
        ]) {
            let [w, h] = texture.size().map(|v| v as f32);
            let fit = (64.0 / w).min(64.0 / h).min(4.0);
            let image = egui::Image::new(egui::load::SizedTexture::new(
                texture.id(),
                egui::vec2(w * fit, h * fit),
            ));
            let selected = current == Some(part);
            let mut text = RichText::new(name).small();
            if selected {
                text = text.family(FontFamily::Name(MEDIUM.into()));
            }
            if ui
                .add(egui::Button::image_and_text(image, text).selected(selected))
                .on_hover_text(format!("Show the {} large", name.to_lowercase()))
                .clicked()
            {
                chosen = Some(part);
            }
        }
    });
    if let (Some(part), Some(open)) = (chosen, pane.open.as_mut()) {
        open.channel = part;
    }
    ui.add_space(6.0);
    let preview_height = (height - 360.0).max(160.0);
    egui::ScrollArea::both()
        .id_salt("texture-expert-preview")
        .max_height(preview_height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            if let Some(texture) = big_texture(ui, pane) {
                let [w, h] = texture.size().map(|v| v as f32 * zoom);
                super::picture_well(ui, |ui, _| {
                    picture(ui, roles, &texture, egui::vec2(w, h), zoom);
                });
            }
        });
    ui.add_space(8.0);
    let Some(stats) = pane.stats() else {
        return;
    };
    let h = &stats.histogram;
    ui.horizontal_wrapped(|ui| {
        for (name, counts) in [
            ("Histogram, red", &h.red),
            ("Histogram, green", &h.green),
            ("Histogram, blue", &h.blue),
            ("Histogram, alpha", &h.alpha),
            ("Histogram, luminance", &h.luminance),
        ] {
            // a sized child, so the row wraps
            ui.allocate_ui(egui::vec2(160.0, 72.0), |ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(name).small().color(roles.on_surface_variant));
                    histogram(ui, roles, counts);
                });
            });
        }
    });
    ui.add_space(6.0);
    let [r, g, b, a] = stats.mean;
    let rows = [
        ("Colours", stats.colours.to_string()),
        ("Fully clear", format!("{} px", stats.clear)),
        ("Half clear", format!("{} px", stats.half_clear)),
        ("Mean", format!("#{r:02X}{g:02X}{b:02X}, alpha {a}")),
    ];
    facts(ui, roles, "texture-expert-stats", &rows);
}

/// One histogram: 256 bars, scaled to the tallest.
fn histogram(ui: &mut Ui, roles: &Roles, counts: &[u32; 256]) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(160.0, 48.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, roles.surface_container_high);
    let top = counts.iter().copied().max().unwrap_or(0).max(1) as f32;
    let step = rect.width() / 256.0;
    for (i, &n) in counts.iter().enumerate() {
        if n == 0 {
            continue;
        }
        let x = rect.left() + i as f32 * step;
        let height = (n as f32 / top * (rect.height() - 4.0)).max(1.0);
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(x, rect.bottom() - height),
                egui::pos2(x + step.max(1.0), rect.bottom()),
            ),
            0.0,
            roles.on_surface_variant,
        );
    }
}

/// What a format is good for, for the GPU formats table.
fn quality(format: Format) -> &'static str {
    match format {
        Format::Rgba8 => "exact",
        Format::Rgb8 => "no alpha",
        Format::Rgba5551 => "1-bit alpha",
        Format::Rgb565 => "no alpha, banding",
        Format::Rgba4 => "banding",
        Format::La8 => "grey only",
        Format::Hilo8 => "normal maps",
        Format::L8 => "grey, no alpha",
        Format::A8 => "alpha only",
        Format::La4 => "grey, banding",
        Format::L4 => "grey, 16 steps",
        Format::A4 => "alpha, 16 steps",
        Format::Etc1 => "blocks, no alpha",
        Format::Etc1A4 => "blocks and alpha",
    }
}

/// Whether a format keeps alpha.
fn keeps_alpha(format: Format) -> bool {
    !matches!(
        format,
        Format::Rgb8 | Format::Rgb565 | Format::Hilo8 | Format::L8 | Format::L4 | Format::Etc1
    )
}

/// Format and sizes: the format, the stored sizes, the formats the GPU reads (with Compare
/// encodings) and what a replacement keeps.
fn format_tab(ui: &mut Ui, roles: &Roles, pane: &mut TexturePane, threads: bool) {
    let Some(entry) = selected_entry(pane) else {
        return;
    };
    let selected = pane.open.as_ref().map_or(0, |o| o.selected);
    let bch = pane
        .open
        .as_ref()
        .and_then(|o| o.holder)
        .is_some_and(|h| h.is_bch());
    heading(
        ui,
        &format!(
            "{}, {} bits per pixel",
            entry.format.name(),
            entry.format.bits()
        ),
    );
    ui.add_space(6.0);
    heading(ui, "Stored sizes");
    let (image, packed) = pane.stored().map_or((None, false), |(s, _)| {
        (s.images.get(selected).copied().flatten(), s.packed)
    });
    let (sw, sh) = image.map_or((entry.width, entry.height), |i| (i.width, i.height));
    // a narrow card scrolls the table sideways
    egui::ScrollArea::horizontal()
        .id_salt("texture-expert-sizes-scroll")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            egui::Grid::new("texture-expert-sizes")
                .num_columns(4)
                .spacing([16.0, 4.0])
                .striped(true)
                .show(ui, |ui| {
                    for title in ["Level", "Pixels", "Bytes", "Offset"] {
                        ui.label(RichText::new(title).color(roles.on_surface_variant));
                    }
                    ui.end_row();
                    let mut at = image.map(|i| i.offset);
                    for level in 0..entry.levels.max(1) {
                        let ((w, h), _) = pica::stored_level(bch, entry.format, sw, sh, level);
                        let bytes = if bch {
                            w * h * entry.format.bits() / 8
                        } else {
                            pica::data_size(entry.format, w, h, 1)
                        };
                        ui.label((level + 1).to_string());
                        ui.label(format!("{w} × {h}"));
                        ui.label(bytes_text(bytes));
                        ui.label(
                            at.map_or("not stored as one stretch".into(), |a| format!("0x{a:06X}")),
                        );
                        ui.end_row();
                        at = at.map(|a| a + bytes);
                    }
                });
        });
    let note = if image.is_none() {
        None
    } else if packed {
        Some("Offsets are into the unpacked bytes of this packed file.".to_string())
    } else {
        entry
            .inner
            .as_ref()
            .filter(|_| image.is_some_and(|i| i.offset > 0))
            .map(|inner| {
                format!("Offsets are into the archive file, which holds this image as {inner}.")
            })
    };
    if let Some(note) = note {
        ui.label(RichText::new(note).small().color(roles.on_surface_variant));
    }
    if (sw, sh) != (entry.width, entry.height) {
        ui.label(
            RichText::new(format!(
                "Stored padded to {sw} × {sh}; the game shows {} × {}.",
                entry.width, entry.height
            ))
            .small()
            .color(roles.on_surface_variant),
        );
    }
    ui.add_space(10.0);
    heading(ui, "Formats the GPU can read");
    ui.label(
        RichText::new("What each would cost and lose for this image (level 1).")
            .small()
            .color(roles.on_surface_variant),
    );
    let comparison = pane.comparison();
    let running = comparison.as_ref().is_some_and(Option::is_none);
    let (candidates, failed) = match comparison.flatten() {
        Some(Ok(c)) => (Some(c), None),
        Some(Err(why)) => (None, Some(why)),
        None => (None, None),
    };
    // a narrow card scrolls the table sideways
    egui::ScrollArea::horizontal()
        .id_salt("texture-expert-formats-scroll")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            egui::Grid::new("texture-expert-formats")
                .num_columns(6)
                .spacing([16.0, 4.0])
                .striped(true)
                .show(ui, |ui| {
                    for title in [
                        "Format",
                        "Bits per pixel",
                        "Compressed",
                        "Size here",
                        "Quality",
                        "Error",
                    ] {
                        ui.label(RichText::new(title).color(roles.on_surface_variant));
                    }
                    ui.end_row();
                    for format in GPU_FORMATS {
                        let name = if format == entry.format {
                            format!("{}, current", format.name())
                        } else {
                            format.name().to_string()
                        };
                        let mut text = RichText::new(name);
                        if format == entry.format {
                            text = text.family(FontFamily::Name(MEDIUM.into()));
                        }
                        ui.label(text);
                        ui.label(format.bits().to_string());
                        ui.label(if format.lossy() { "yes" } else { "no" });
                        ui.label(bytes_text(pica::data_size(format, sw, sh, entry.levels)));
                        ui.label(quality(format));
                        let error = candidates
                            .as_ref()
                            .and_then(|c| c.iter().find(|c| c.format == format))
                            .map_or("–".to_string(), |c| {
                                if c.mean_error == 0.0 {
                                    "none".into()
                                } else {
                                    format!("{:.1}", c.mean_error)
                                }
                            });
                        ui.label(error);
                        ui.end_row();
                    }
                });
        });
    if let Some(c) = candidates.as_ref().and_then(|c| c.first())
        && c.compared != [entry.width, entry.height]
    {
        ui.label(
            RichText::new(format!(
                "Errors measured on the image shrunk to {} × {}.",
                c.compared[0], c.compared[1]
            ))
            .small()
            .color(roles.on_surface_variant),
        );
    }
    let t = crate::look::of(ui);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(!running, widgets::tonal(&t, "Compare encodings"))
            .on_hover_text(
                "Encode this image in each format and read it back: the mean error per channel \
                 (0 to 255). Only reads; takes a moment",
            )
            .clicked()
        {
            pane.compare(threads);
        }
        if running {
            ui.spinner();
            ui.label(RichText::new("Comparing…").color(roles.on_surface_variant));
        }
    });
    if let Some(why) = failed {
        ui.label(RichText::new(format!("Compare encodings failed: {why}.")).color(roles.warning));
    }
    // an archive font is only read
    let holder = pane.open.as_ref().and_then(|o| o.holder);
    if holder.is_some_and(citrustool_texture::project::Holder::is_archive_font) {
        return;
    }
    ui.add_space(10.0);
    heading(ui, "When replacing");
    let alpha = if keeps_alpha(entry.format) {
        "kept"
    } else {
        "dropped"
    };
    let sizes = if entry.levels > 1 {
        format!("{}, made again from the PNG", entry.levels)
    } else {
        "1".into()
    };
    let rows = [
        (
            "Format",
            format!("{}, as the original", entry.format.name()),
        ),
        ("Sizes", sizes),
        ("Alpha", alpha.to_string()),
        (
            "PNG",
            format!("{} × {}, the image's own size", entry.width, entry.height),
        ),
    ];
    facts(ui, roles, "texture-expert-replace", &rows);
    ui.add_space(4.0);
    super::not_yet(ui, "Choose another format: Not yet")
        .on_hover_text("Writing another format has not been tried in the emulator yet");
    ui.add_space(6.0);
    let t = crate::look::of(ui);
    if ui
        .add(widgets::filled(&t, "Replace with a PNG").icon(Icon::Upload))
        .on_hover_text(format!(
            "Choose a PNG of {}×{}: it is stored as {}; the original is kept",
            entry.width,
            entry.height,
            entry.format.name()
        ))
        .clicked()
        && let Some(png) = rfd::FileDialog::new()
            .add_filter("PNG", &["png"])
            .pick_file()
    {
        pane.replace_png(&png);
    }
}

/// The Pixels tab's grid texture of the chosen level, made once per image and level.
fn pixels_texture(ui: &Ui, pane: &mut TexturePane) -> Option<egui::TextureHandle> {
    let open = pane.open.as_ref()?;
    let (key, path) = ((open.selected, open.level), open.path.clone());
    if open.pixels.as_ref().is_none_or(|(k, _)| *k != key) {
        let texture = ui.ctx().load_texture(
            format!("texture-pixels-{path}-{key:?}"),
            view(pane.level_image()?, Channel::Rgba),
            egui::TextureOptions::NEAREST,
        );
        pane.open.as_mut()?.pixels = Some((key, texture));
    }
    pane.open.as_ref()?.pixels.as_ref().map(|(_, t)| t.clone())
}

fn hex_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn hex_colour([r, g, b, a]: [u8; 4]) -> String {
    format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
}

/// Pixels: the chosen level zoomed with pixel, block and tile lines; hover shows a pixel,
/// a click pins it: its value, offset and bytes, and for ETC1 its block.
fn pixels_tab(ui: &mut Ui, roles: &Roles, pane: &mut TexturePane, height: f32) {
    let Some(entry) = selected_entry(pane) else {
        return;
    };
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let key = (open.selected, open.level);
    if open.pinned_of != key {
        open.pinned = None;
        open.pinned_of = key;
    }
    let mut zoom = open.pixel_zoom;
    let t = crate::look::of(ui);
    let row = std::mem::replace(&mut ui.spacing_mut().interact_size.y, t.size.button);
    ui.horizontal_wrapped(|ui| {
        let Some(open) = pane.open.as_mut() else {
            return;
        };
        let label = ui.label("Zoom");
        let range = PIXEL_ZOOMS[0]..=PIXEL_ZOOMS[PIXEL_ZOOMS.len() - 1];
        widgets::Slider::new(&t, range, "Zoom")
            .logarithmic()
            .suffix("×")
            .width(100.0)
            .dense()
            .show_with_value(ui, &mut zoom)
            .labelled_by(label.id)
            .on_hover_text("+ and - zoom too; arrows move the pinned pixel");
        open.pixel_zoom = zoom;
        ui.add_space(12.0);
        level_choice(ui, pane, &entry, "texture-pixels-level");
    });
    ui.spacing_mut().interact_size.y = row;
    ui.add_space(4.0);
    let Some(texture) = pixels_texture(ui, pane) else {
        return;
    };
    let [w, h] = texture.size();
    let block = if entry.format.lossy() { 4 } else { 8 };
    let mut hovered = None;
    let mut clicked = None;
    let pinned = pane.open.as_ref().and_then(|o| o.pinned);
    super::picture_well(ui, |ui, _| {
        egui::ScrollArea::both()
            .id_salt("texture-expert-pixels")
            .max_height((height * 0.5).max(160.0))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let size = egui::vec2(w as f32 * zoom, h as f32 * zoom);
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                let response = ui.interact(rect, grid_id(), egui::Sense::click());
                if response.clicked() {
                    response.request_focus();
                }
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::accesskit::Role::Image, true, "Pixel grid")
                });
                checkerboard(ui, roles, rect);
                let painter = ui.painter_at(rect);
                painter.image(
                    texture.id(),
                    rect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
                // lines only where they show
                let clip = ui.clip_rect().intersect(rect);
                let first = |from: f32, to: f32| ((to - from) / zoom).floor().max(0.0) as usize;
                let (x0, x1) = (
                    first(rect.left(), clip.left()),
                    (first(rect.left(), clip.right()) + 1).min(w),
                );
                let (y0, y1) = (
                    first(rect.top(), clip.top()),
                    (first(rect.top(), clip.bottom()) + 1).min(h),
                );
                for x in x0..=x1 {
                    let line = if x.is_multiple_of(8) {
                        Some(egui::Stroke::new(1.5, roles.on_surface))
                    } else if x.is_multiple_of(block) {
                        Some(egui::Stroke::new(1.0, roles.outline))
                    } else if zoom >= 8.0 {
                        Some(egui::Stroke::new(0.5, roles.outline_variant))
                    } else {
                        None
                    };
                    if let Some(stroke) = line {
                        let px = rect.left() + x as f32 * zoom;
                        painter.vline(px, clip.y_range(), stroke);
                    }
                }
                for y in y0..=y1 {
                    let line = if y.is_multiple_of(8) {
                        Some(egui::Stroke::new(1.5, roles.on_surface))
                    } else if y.is_multiple_of(block) {
                        Some(egui::Stroke::new(1.0, roles.outline))
                    } else if zoom >= 8.0 {
                        Some(egui::Stroke::new(0.5, roles.outline_variant))
                    } else {
                        None
                    };
                    if let Some(stroke) = line {
                        let py = rect.top() + y as f32 * zoom;
                        painter.hline(clip.x_range(), py, stroke);
                    }
                }
                let cell = |x: usize, y: usize| {
                    egui::Rect::from_min_size(
                        rect.min + egui::vec2(x as f32 * zoom, y as f32 * zoom),
                        egui::vec2(zoom, zoom),
                    )
                };
                let at = |pos: egui::Pos2| {
                    let v = (pos - rect.min) / zoom;
                    (v.x >= 0.0 && v.y >= 0.0 && (v.x as usize) < w && (v.y as usize) < h)
                        .then_some((v.x as usize, v.y as usize))
                };
                hovered = response.hover_pos().and_then(at);
                if response.clicked() {
                    // Enter or Space on the focused grid has no pointer: pin the centre of what shows
                    clicked = match response.interact_pointer_pos() {
                        Some(pos) => at(pos),
                        None => at(clip.center()),
                    };
                }
                if let Some((x, y)) = clicked.or(pinned) {
                    // two rings: one shows on light pixels, the other on dark
                    let r = cell(x, y);
                    painter.rect_stroke(r, 0.0, (2.0, Color32::BLACK), egui::StrokeKind::Inside);
                    painter.rect_stroke(
                        r.shrink(2.0),
                        0.0,
                        (1.0, Color32::WHITE),
                        egui::StrokeKind::Inside,
                    );
                }
                if let Some(target) = clicked
                    && pinned != Some(target)
                {
                    response.scroll_to_me(None);
                }
            });
    });
    if let (Some(at), Some(open)) = (clicked, pane.open.as_mut()) {
        open.pinned = Some(at);
    }
    let lines = if entry.format.lossy() {
        "Lines: thick every 8 × 8 tile, thin every 4 × 4 ETC1 block"
    } else {
        "Lines: thick every 8 × 8 tile"
    };
    let hover = match hovered {
        Some((x, y)) => {
            let value = pane
                .level_image()
                .filter(|i| x < i.width && y < i.height)
                .map(|i| i.get(x, y));
            let value = value.map_or(String::new(), |[r, g, b, a]| {
                format!(", RGBA {r}, {g}, {b}, {a}")
            });
            format!("Hover x {x}, y {y}{value}")
        }
        None => format!("{lines}. Hover a pixel, click to pin it, or press Enter on the grid."),
    };
    ui.label(RichText::new(hover).color(roles.on_surface_variant));
    ui.add_space(6.0);
    let Some((x, y)) = pane.open.as_ref().and_then(|o| o.pinned) else {
        return;
    };
    // the block's pixels may run below the window
    egui::ScrollArea::vertical()
        .id_salt("texture-expert-pinned")
        .auto_shrink([false, true])
        .show(ui, |ui| pinned_pixel(ui, roles, pane, x, y));
}

/// The pinned pixel: its value, where it is stored, its bytes, and for ETC1 its block.
fn pinned_pixel(ui: &mut Ui, roles: &Roles, pane: &mut TexturePane, x: usize, y: usize) {
    heading(ui, &format!("Pixel {x}, {y}"));
    let value = pane
        .level_image()
        .filter(|i| x < i.width && y < i.height)
        .map(|i| i.get(x, y));
    let source = pane.pixel(x, y);
    let mut rows = Vec::new();
    if let Some(rgba @ [r, g, b, a]) = value {
        rows.push(("RGBA", format!("{r}, {g}, {b}, {a}")));
        rows.push(("Hex", hex_colour(rgba)));
    }
    match &source {
        Some(s) => {
            rows.push(("Offset", format!("0x{:X}", s.file_offset)));
            if s.source.block.is_none() {
                rows.push(("Bytes", hex_bytes(&s.source.bytes)));
            }
        }
        None => rows.push(("Stored", "not traced for this kind of file".to_string())),
    }
    facts(ui, roles, "texture-expert-pixel", &rows);
    if let Some(packed) = pane.stored().map(|(s, _)| s.packed)
        && packed
        && source.is_some()
    {
        ui.label(
            RichText::new("The file is packed: offsets are into its unpacked bytes.")
                .small()
                .color(roles.on_surface_variant),
        );
    }
    let Some(s) = source else {
        return;
    };
    let Some((word, block)) = s.source.block else {
        return;
    };
    ui.add_space(8.0);
    heading(ui, &format!("ETC1 block {} × {}", x / 4, y / 4));
    let rows = [
        ("Word", format!("0x{word:016X}")),
        ("Bytes of the block", hex_bytes(&s.source.bytes)),
    ];
    facts(ui, roles, "texture-expert-block", &rows);
    ui.add_space(4.0);
    ui.label(
        RichText::new("Its 16 pixels as decoded; the pinned one ringed")
            .small()
            .color(roles.on_surface_variant),
    );
    egui::Grid::new("texture-expert-texels")
        .spacing([4.0, 4.0])
        .show(ui, |ui| {
            for (row, texels) in block.iter().enumerate() {
                for (column, &rgba) in texels.iter().enumerate() {
                    let name = format!("Texel {column}, {row}: {}", hex_colour(rgba));
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::hover());
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::accesskit::Role::Image, true, &name)
                    });
                    checkerboard(ui, roles, rect);
                    let [r, g, b, a] = rgba;
                    ui.painter().rect_filled(
                        rect,
                        0.0,
                        Color32::from_rgba_unmultiplied(r, g, b, a),
                    );
                    let this = (column, row) == (x % 4, y % 4);
                    ui.painter().rect_stroke(
                        rect,
                        0.0,
                        egui::Stroke::new(if this { 2.0 } else { 1.0 }, roles.outline),
                        egui::StrokeKind::Inside,
                    );
                    if this {
                        ui.painter().rect_stroke(
                            rect.shrink(3.0),
                            0.0,
                            egui::Stroke::new(1.0, roles.on_surface),
                            egui::StrokeKind::Inside,
                        );
                    }
                    response.on_hover_text(name);
                }
                ui.end_row();
            }
        });
}

/// File: the file's sections, its header facts and the bytes of its start.
/// "Used by" and the model files whose materials name `name`, once "Find models" read them.
fn used_by(ui: &mut Ui, roles: &Roles, pane: &mut TexturePane, name: &str) {
    let t = crate::look::of(ui);
    let found = pane.used_by.is_some();
    let row = ui.spacing().interact_size.y;
    ui.spacing_mut().interact_size.y = if found { row } else { t.size.button };
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Used by").color(roles.on_surface_variant));
        match pane.used_by.as_ref() {
            Some(index) => match index.get(name) {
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
                            .color(roles.on_surface_variant),
                    );
                }
            },
            None => {
                if ui
                    .add(widgets::tonal(&t, "Find models"))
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
    ui.spacing_mut().interact_size.y = row;
}

fn file_tab(ui: &mut Ui, roles: &Roles, pane: &mut TexturePane) {
    let selected = pane.open.as_ref().map_or(0, |o| o.selected);
    let holder = pane.open.as_ref().and_then(|o| o.holder);
    heading(ui, "Writing back");
    ui.add(
        egui::Label::new(
            RichText::new(
                "A replaced image keeps its format, size and number of sizes; only its own \
                 bytes change, the rest of the file stays as it is.",
            )
            .color(roles.on_surface_variant),
        )
        .wrap(),
    );
    ui.add_space(8.0);
    heading(ui, "Where used");
    match (selected_entry(pane), pane.used_by.as_ref()) {
        // the facts beside hold the one "Find models" button
        (Some(_), None) => {
            ui.label(
                RichText::new("Not looked up yet: Find models, beside, reads every model file.")
                    .color(roles.on_surface_variant),
            );
        }
        (Some(entry), Some(_)) => used_by(ui, roles, pane, &entry.name),
        (None, _) => {}
    }
    ui.add_space(10.0);
    if pane.sections().is_none() {
        let why = pane.stored_error().unwrap_or("unknown").to_string();
        ui.label(RichText::new(format!("This file cannot be read: {why}")).color(roles.warning));
        return;
    }
    // both read once: borrowed together, not copied
    let Some(open) = pane.open.as_ref() else {
        return;
    };
    let (Some(Ok((stored, disk))), Some(sections)) = (open.stored.as_ref(), open.sections.as_ref())
    else {
        return;
    };
    let bytes = &stored.bytes;
    let image = stored.images.get(selected).copied().flatten();
    heading(ui, "Sections");
    if stored.packed {
        let archive_font = open
            .holder
            .is_some_and(citrustool_texture::project::Holder::is_archive_font);
        let line = if archive_font {
            "An archive font: these are the bytes of the BCFNT it unpacks to."
        } else {
            "The file is packed: these are its unpacked bytes."
        };
        ui.label(RichText::new(line).small().color(roles.on_surface_variant));
    }
    // a narrow card scrolls the table sideways
    egui::ScrollArea::horizontal()
        .id_salt("texture-expert-sections-scroll")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            egui::Grid::new("texture-expert-sections")
                .num_columns(4)
                .spacing([16.0, 4.0])
                .striped(true)
                .show(ui, |ui| {
                    for title in ["Section", "Offset", "Size", ""] {
                        ui.label(RichText::new(title).color(roles.on_surface_variant));
                    }
                    ui.end_row();
                    for s in sections {
                        ui.label(RichText::new(&s.name).monospace());
                        ui.label(format!("0x{:X}", s.offset));
                        ui.label(format!("0x{:X}, {}", s.size, bytes_text(s.size)));
                        let holds = image.is_some_and(|i| {
                            (s.offset..s.offset + s.size.max(1)).contains(&i.offset)
                                && s.name != "header"
                        });
                        ui.label(if holds { "holds this image" } else { "" });
                        ui.end_row();
                    }
                });
        });
    ui.add_space(10.0);
    heading(ui, "Header");
    let magic_at = |at: usize| {
        bytes
            .get(at..at + 4)
            .filter(|m| m.iter().all(u8::is_ascii_graphic))
            .map(|m| String::from_utf8_lossy(m).into_owned())
    };
    let clim_footer = bytes.len().checked_sub(0x28);
    let (magic, bom_at) = match magic_at(0) {
        Some(m) if m == "CGFX" || m == "darc" => (m, Some(4)),
        _ => match clim_footer.and_then(|f| magic_at(f).map(|m| (m, f))) {
            Some((m, f)) if m == "CLIM" => ("CLIM at the end".to_string(), Some(f + 4)),
            _ => (magic_at(0).unwrap_or_else(|| "none".into()), None),
        },
    };
    let order = bom_at
        .and_then(|at| bytes.get(at..at + 2))
        .map(|b| match b {
            [0xFF, 0xFE] => "little endian",
            [0xFE, 0xFF] => "big endian",
            _ => "unknown",
        });
    let mut rows = vec![("Magic", magic)];
    if let Some(order) = order {
        rows.push(("Byte order", order.to_string()));
    }
    if let Some(holder) = holder {
        rows.push(("Kind", holder_word(holder).to_string()));
    }
    rows.push(("On disk", bytes_text(*disk as usize)));
    if stored.packed {
        rows.push(("Unpacked", bytes_text(bytes.len())));
    }
    if let Some(i) = image {
        rows.push((
            "This image",
            format!(
                "pixels at 0x{:X}, stored {} × {}",
                i.offset, i.width, i.height
            ),
        ));
    }
    facts(ui, roles, "texture-expert-header", &rows);
    ui.add_space(10.0);
    heading(ui, "Bytes, start of file");
    hex_lines(ui, bytes, 16, 8);
}

#[cfg(test)]
mod tests {
    use eframe::egui;
    use egui_kittest::kittest::Queryable;

    use super::super::tests::{Fixture, fixture, state_at};
    use super::super::texture::tests::{
        MODEL, files_harness, find_png, open_expert, open_model, pane, reachable, textures,
        with_textures,
    };
    use super::GPU_FORMATS;
    use crate::texture::ImageTab;
    use citrustool_texture::pica::Format;

    #[test]
    fn every_view_renders_in_light() {
        use super::super::tests::{assert_reads_in_light, click_button, to_light};
        let f = fixture();
        let mut h = files_harness(&f);
        open_model(&mut h);
        to_light(&mut h);
        assert_reads_in_light(&h, &["tree.bcres", "Expert"]);
        open_expert(&mut h);
        for tab in ImageTab::ALL {
            click_button(&mut h, tab.label());
            assert_eq!(pane(&h).tab, tab);
            assert_reads_in_light(&h, &[tab.label()]);
        }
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

    fn tab(h: &egui_kittest::Harness<'static, crate::state::GuiState>) -> ImageTab {
        pane(h).tab
    }

    fn expert_on_model() -> (
        Fixture,
        egui_kittest::Harness<'static, crate::state::GuiState>,
    ) {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_model(&mut harness);
        open_expert(&mut harness);
        (f, harness)
    }

    fn click_at(h: &mut egui_kittest::Harness<'static, crate::state::GuiState>, pos: egui::Pos2) {
        h.input_mut().events.push(egui::Event::PointerMoved(pos));
        h.step();
        for pressed in [true, false] {
            h.input_mut().events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            });
            h.step();
        }
        h.run();
    }

    /// The middle of pixel (`x`, `y`) of the Pixels tab's grid.
    fn pixel_at(
        h: &egui_kittest::Harness<'static, crate::state::GuiState>,
        x: usize,
        y: usize,
    ) -> egui::Pos2 {
        let grid = h.get_by_label("Pixel grid").rect();
        let zoom = pane(h).open.as_ref().unwrap().pixel_zoom;
        egui::pos2(
            grid.left() + (x as f32 + 0.5) * zoom,
            grid.top() + (y as f32 + 0.5) * zoom,
        )
    }

    #[test]
    fn tabs_cycle() {
        let (_f, mut h) = expert_on_model();
        for label in ["Channels", "Format and sizes", "Pixels", "File"] {
            h.get_by_label(label);
        }
        assert_eq!(tab(&h), ImageTab::Channels);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Tab);
        h.run();
        assert_eq!(tab(&h), ImageTab::Format);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Tab);
        h.run();
        assert_eq!(tab(&h), ImageTab::Pixels);
        h.key_press_modifiers(
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
            egui::Key::Tab,
        );
        h.run();
        assert_eq!(tab(&h), ImageTab::Format);
        h.get_by_label("File").click();
        h.run();
        assert_eq!(tab(&h), ImageTab::File);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Tab);
        h.run();
        assert_eq!(tab(&h), ImageTab::Channels);
    }

    #[test]
    fn channels_show_histograms() {
        let (_f, mut h) = expert_on_model();
        for label in [
            "Histogram, red",
            "Histogram, green",
            "Histogram, blue",
            "Histogram, alpha",
            "Histogram, luminance",
            "Red channel",
            "Green channel",
            "Blue channel",
            "Alpha channel",
        ] {
            h.get_by_label(label);
        }
        h.get_by_label("Colours");
        h.get_by_label("Fully clear");
        // made once per image and level, not per frame
        let made = |h: &egui_kittest::Harness<'static, crate::state::GuiState>| {
            let open = pane(h).open.as_ref().unwrap();
            let (key, stats) = open.histogram.as_ref().unwrap();
            (*key, std::ptr::from_ref(stats.as_ref()) as usize)
        };
        let first = made(&h);
        h.run_steps(3);
        assert_eq!(made(&h), first);
        let image = &pane(&h).open.as_ref().unwrap().images[0].1;
        let expected = citrustool_texture::inspect::histogram(image);
        assert_eq!(
            pane(&h)
                .open
                .as_ref()
                .unwrap()
                .histogram
                .as_ref()
                .unwrap()
                .1
                .histogram
                .luminance,
            expected.luminance
        );
        // a channel's thumbnail chooses the large view
        h.get_by_label("Alpha channel").click();
        h.run();
        assert_eq!(
            pane(&h).open.as_ref().unwrap().channel,
            crate::texture::Channel::Alpha
        );
    }

    #[test]
    fn format_tab_lists_levels_and_candidates() {
        let (f, mut h) = expert_on_model();
        h.get_by_label("Format and sizes").click();
        h.run();
        h.get_by_label("RGB565, 16 bits per pixel");
        h.get_by_label("Stored sizes");
        // bark: 16×8 and 8×8, 256 and 128 bytes, the second right after the first
        let textures = textures(&f);
        let stored = textures.stored(MODEL).unwrap().images[0].unwrap();
        h.get_by_label("16 × 8");
        h.get_by_label("256 B");
        h.get_by_label("128 B");
        h.get_by_label(&format!("0x{:06X}", stored.offset));
        h.get_by_label(&format!("0x{:06X}", stored.offset + 256));
        h.get_by_label("Formats the GPU can read");
        assert!(pane(&h).open.as_ref().unwrap().compare.is_empty());
        // below the fold of the test window
        h.get_by_label("Compare encodings").scroll_to_me();
        h.run();
        h.get_by_label("Compare encodings").click();
        h.run();
        assert_eq!(
            pane(&h)
                .open
                .as_ref()
                .unwrap()
                .compare
                .keys()
                .collect::<Vec<_>>(),
            [&0]
        );
        let candidates = pane(&h).comparison().unwrap().unwrap().unwrap();
        assert_eq!(candidates.len(), GPU_FORMATS.len());
        // lossless with every channel: no error
        let rgba8 = candidates
            .iter()
            .find(|c| c.format == Format::Rgba8)
            .unwrap();
        assert_eq!(rgba8.mean_error, 0.0);
        h.get_by_label("RGB565, current");
        assert!(h.query_all_by_label("exact").count() >= 1);
    }

    #[test]
    fn choose_format_is_not_yet() {
        let (f, mut h) = expert_on_model();
        let before = std::fs::read(f.dir.path().join("project").join(MODEL)).unwrap();
        h.get_by_label("Format and sizes").click();
        h.run();
        h.get_by_label("Choose another format: Not yet");
        h.get_by_label("When replacing");
        h.get_by_label("RGB565, as the original");
        // below the fold of the test window
        h.get_by_label("Compare encodings").scroll_to_me();
        h.run();
        h.get_by_label("Compare encodings").click();
        h.run();
        // comparing only reads
        assert_eq!(
            std::fs::read(f.dir.path().join("project").join(MODEL)).unwrap(),
            before
        );
        assert!(!pane(&h).open.as_ref().unwrap().changed);
    }

    #[test]
    fn pixels_hover_and_pin_show_bytes() {
        let (f, mut h) = expert_on_model();
        h.get_by_label("Pixels").click();
        h.run();
        let at = pixel_at(&h, 3, 2);
        h.input_mut().events.push(egui::Event::PointerMoved(at));
        h.run();
        h.get_by_label_contains("Hover x 3, y 2");
        click_at(&mut h, at);
        assert_eq!(pane(&h).open.as_ref().unwrap().pinned, Some((3, 2)));
        let stored = textures(&f).stored(MODEL).unwrap();
        let image = stored.images[0].unwrap();
        let source = citrustool_texture::inspect::pixel_source(
            Format::Rgb565,
            &stored.bytes[image.offset..],
            16,
            8,
            3,
            2,
        )
        .unwrap();
        h.get_by_label("Pixel 3, 2");
        h.get_by_label(&format!("0x{:X}", image.offset + source.offset));
        let bytes: Vec<String> = source.bytes.iter().map(|b| format!("{b:02X}")).collect();
        h.get_by_label(&bytes.join(" "));
        let [r, g, b, a] = source.rgba;
        h.get_by_label(&format!("{r}, {g}, {b}, {a}"));
        // keyboard: arrows move the pinned pixel, + and - zoom
        h.key_press(egui::Key::ArrowRight);
        h.run();
        assert_eq!(pane(&h).open.as_ref().unwrap().pinned, Some((4, 2)));
        h.key_press(egui::Key::ArrowDown);
        h.run();
        assert_eq!(pane(&h).open.as_ref().unwrap().pinned, Some((4, 3)));
        let zoom = pane(&h).open.as_ref().unwrap().pixel_zoom;
        h.key_press(egui::Key::Plus);
        h.run();
        assert!(pane(&h).open.as_ref().unwrap().pixel_zoom > zoom);
        h.key_press(egui::Key::Minus);
        h.run();
        assert_eq!(pane(&h).open.as_ref().unwrap().pixel_zoom, zoom);
    }

    #[test]
    fn etc1_pin_shows_block() {
        let (f, mut h) = expert_on_model();
        h.get_by_label_contains("leaf  8×8").click();
        h.run();
        h.get_by_label("Pixels").click();
        h.run();
        let at = pixel_at(&h, 5, 6);
        click_at(&mut h, at);
        assert_eq!(pane(&h).open.as_ref().unwrap().pinned, Some((5, 6)));
        let stored = textures(&f).stored(MODEL).unwrap();
        let image = stored.images[1].unwrap();
        let source = citrustool_texture::inspect::pixel_source(
            Format::Etc1A4,
            &stored.bytes[image.offset..],
            8,
            8,
            5,
            6,
        )
        .unwrap();
        let (word, block) = source.block.unwrap();
        h.get_by_label("ETC1 block 1 × 1");
        h.get_by_label(&format!("0x{word:016X}"));
        for (row, texels) in block.iter().enumerate() {
            for (column, [r, g, b, a]) in texels.iter().enumerate() {
                h.get_by_label(&format!(
                    "Texel {column}, {row}: #{r:02X}{g:02X}{b:02X}{a:02X}"
                ));
            }
        }
    }

    #[test]
    fn file_tab_says_how_writing_back_works_and_where_used() {
        let (_f, mut h) = expert_on_model();
        h.state_mut().texture_panes[0]
            .open
            .as_mut()
            .unwrap()
            .selected = 1;
        h.get_by_label("File").click();
        h.run();
        h.get_by_label("Writing back");
        h.get_by_label_contains("keeps its format, size and number of sizes");
        h.get_by_label("Where used");
        h.get_by_label_contains("Not looked up yet");
        let before = h.query_all_by_label("tree.bcres").count();
        h.get_by_label("Find models").click();
        h.run();
        // the leaf texture is named by the model file's materials: here and in the facts beside
        assert_eq!(h.query_all_by_label("tree.bcres").count(), before + 2);
    }

    #[test]
    fn file_tab_sections() {
        let (f, mut h) = expert_on_model();
        h.get_by_label("File").click();
        h.run();
        let stored = textures(&f).stored(MODEL).unwrap();
        let sections = citrustool_texture::inspect::sections(&stored.bytes);
        assert!(sections.len() > 2);
        for s in &sections {
            assert!(h.query_all_by_label(&s.name).next().is_some(), "{}", s.name);
            assert!(
                h.query_all_by_label(&format!("0x{:X}", s.offset))
                    .next()
                    .is_some()
            );
        }
        h.get_by_label("Bytes, start of file");
        h.get_by_label_contains("0000  43 47 46 58");
        h.get_by_label("CGFX");
    }

    /// The four tabs in both themes, a synthetic ETC1 image of four sizes, to
    /// `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_image_expert_tabs() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        with_textures(&f);
        const SKY: &str = "0000/romfs/Texture/sky.bcres";
        let file = f.dir.path().join("project").join(SKY);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(
            &file,
            citrustool_texture::testing::cgfx_bytes(&[("sky", 128, 64, Format::Etc1, 4)], &[]),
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
                [60 + y as u8, 120 + y as u8, 200, 255]
            };
        }
        textures.replace(SKY, &[(entry, image)]).unwrap();
        for (look, theme, seed, size) in super::super::tests::looks() {
            for (tab, png) in [
                (ImageTab::Channels, "channels"),
                (ImageTab::Format, "format"),
                (ImageTab::Pixels, "pixels"),
                (ImageTab::File, "file"),
            ] {
                let mut state = state_at(&f, "project/");
                state.sync_form();
                state.open_files(Some(SKY.into()));
                state.tick();
                state
                    .expert_views
                    .insert(citrustool::front::path::View::Texture);
                let mut h = super::super::tests::gpu_sized(state, theme, seed, size);
                h.run_steps(8);
                h.state_mut().texture_panes[0].tab = tab;
                if tab == ImageTab::Format {
                    h.state_mut().texture_panes[0].compare(false);
                }
                if tab == ImageTab::Pixels {
                    h.state_mut().texture_panes[0].open.as_mut().unwrap().pinned = Some((9, 6));
                }
                h.run_steps(8);
                if tab == ImageTab::Pixels {
                    h.state_mut().texture_panes[0].open.as_mut().unwrap().pinned = Some((9, 6));
                    h.run_steps(8);
                }
                h.render()
                    .unwrap()
                    .save(dir.join(format!("{look}image-{png}.png")))
                    .unwrap();
            }
        }
    }

    #[test]
    fn format_offsets_say_where_they_count_from() {
        let f = fixture();
        with_textures(&f);
        let packed = f.dir.path().join("project/0000/romfs/Icon/face_LZ.bin");
        std::fs::create_dir_all(packed.parent().unwrap()).unwrap();
        std::fs::write(
            &packed,
            citrustool_texture::lz11::compress(&citrustool_texture::testing::darc_bytes(&[(
                "face.bclim",
                citrustool_texture::testing::clim_bytes(8, 8, Format::La4),
            )])),
        )
        .unwrap();
        let mut h = files_harness(&f);
        // an archive: offsets into the archive file
        h.get_by_label("menu.arc").click();
        h.run();
        open_expert(&mut h);
        h.get_by_label("Format and sizes").click();
        h.run();
        h.get_by_label_contains("Offsets are into the archive");
        // a packed file: offsets into its unpacked bytes
        h.state_mut().files.as_mut().unwrap().selected = Some("0000/romfs/Icon/face_LZ.bin".into());
        h.run();
        h.get_by_label_contains("Offsets are into the unpacked");
        // a plain file needs no note
        h.state_mut().files.as_mut().unwrap().selected = Some(MODEL.into());
        h.run();
        assert!(h.query_by_label_contains("Offsets are into").is_none());
    }

    #[test]
    fn a_failed_compare_ends_with_an_error_line() {
        let (_f, mut h) = expert_on_model();
        h.get_by_label("Format and sizes").click();
        h.run();
        h.state_mut().texture_panes[0].compare_with(false, |_, _| panic!("no encoder"));
        h.run();
        assert!(!h.state().texture_panes[0].comparing());
        h.get_by_label_contains("Compare encodings failed");
        // the button works again
        h.get_by_label("Compare encodings").scroll_to_me();
        h.run();
        h.get_by_label("Compare encodings").click();
        h.run();
        assert!(matches!(
            h.state().texture_panes[0].comparison(),
            Some(Some(Ok(_)))
        ));
    }

    #[test]
    fn pixel_keys_act_only_on_the_grid() {
        let (_f, mut h) = expert_on_model();
        h.get_by_label("Pixels").click();
        h.run();
        let at = pixel_at(&h, 3, 2);
        click_at(&mut h, at);
        assert_eq!(pane(&h).open.as_ref().unwrap().pinned, Some((3, 2)));
        // another control has the keys, the pointer is elsewhere
        h.input_mut()
            .events
            .push(egui::Event::PointerMoved(egui::pos2(5.0, 5.0)));
        h.get_by_label("Pixels").focus();
        h.run();
        let zoom = pane(&h).open.as_ref().unwrap().pixel_zoom;
        h.key_press(egui::Key::ArrowRight);
        h.key_press(egui::Key::Plus);
        h.run();
        assert_eq!(pane(&h).open.as_ref().unwrap().pinned, Some((3, 2)));
        assert_eq!(pane(&h).open.as_ref().unwrap().pixel_zoom, zoom);
        // hovering the grid gives them back
        h.input_mut().events.push(egui::Event::PointerMoved(at));
        h.run();
        h.key_press(egui::Key::ArrowRight);
        h.run();
        assert_eq!(pane(&h).open.as_ref().unwrap().pinned, Some((4, 2)));
    }

    #[test]
    fn enter_on_the_focused_grid_pins_the_centre_then_arrows_move_it() {
        let (_f, mut h) = expert_on_model();
        h.get_by_label("Pixels").click();
        h.run();
        // the pointer is away from the grid, only the keyboard is used
        h.input_mut()
            .events
            .push(egui::Event::PointerMoved(egui::pos2(5.0, 5.0)));
        h.get_by_label("Pixel grid").focus();
        h.run();
        assert_eq!(pane(&h).open.as_ref().unwrap().pinned, None);
        h.key_press(egui::Key::Enter);
        h.run();
        // the 16×8 image shows whole, so the centre of the visible area is its centre
        assert_eq!(pane(&h).open.as_ref().unwrap().pinned, Some((8, 4)));
        h.key_press(egui::Key::ArrowLeft);
        h.run();
        assert_eq!(pane(&h).open.as_ref().unwrap().pinned, Some((7, 4)));
    }

    #[test]
    fn the_bar_names_the_image_tool_like_the_rail_and_restore_is_worded_once() {
        let (_f, mut h) = expert_on_model();
        h.get_by_label("Image, expert");
        h.get_by_label("Simple").click();
        h.run();
        h.get_by_label("Image, simple");
        h.get_by_label("Restore original");
        assert!(h.query_by_label("Put the original back").is_none());
    }

    #[test]
    fn the_expert_image_list_is_reachable_by_keyboard() {
        let (_f, mut h) = super::super::texture::tests::many_harness();
        open_expert(&mut h);
        super::super::texture::tests::walk_the_list(&mut h, "t00  ", "t59  ");
    }

    #[test]
    fn comparisons_are_kept_per_image() {
        let (_f, mut h) = expert_on_model();
        let pane = &mut h.state_mut().texture_panes[0];
        pane.compare(false);
        pane.open.as_mut().unwrap().selected = 1;
        assert!(pane.comparison().is_none());
        pane.compare(false);
        assert!(matches!(pane.comparison(), Some(Some(Ok(_)))));
        pane.open.as_mut().unwrap().selected = 0;
        assert!(
            matches!(pane.comparison(), Some(Some(Ok(_)))),
            "the first image's result stays"
        );
    }

    #[test]
    fn a_running_comparison_stops_when_the_file_goes() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let (_f, mut h) = expert_on_model();
        let stopped = Arc::new(AtomicBool::new(false));
        let seen = stopped.clone();
        let pane = &mut h.state_mut().texture_panes[0];
        pane.compare_with(true, move |_, go_on| {
            for _ in 0..1000 {
                if !go_on() {
                    seen.store(true, Ordering::SeqCst);
                    return None;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Some(Vec::new())
        });
        assert!(pane.comparing());
        pane.open = None;
        for _ in 0..1000 {
            if stopped.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(stopped.load(Ordering::SeqCst), "the worker saw the cancel");
    }

    #[test]
    fn file_tab_sections_are_read_once() {
        let (_f, mut h) = expert_on_model();
        h.get_by_label("File").click();
        h.run();
        let at = |h: &egui_kittest::Harness<'static, crate::state::GuiState>| {
            pane(h)
                .open
                .as_ref()
                .unwrap()
                .sections
                .as_ref()
                .unwrap()
                .as_ptr() as usize
        };
        let first = at(&h);
        h.run_steps(3);
        assert_eq!(at(&h), first);
    }
}
