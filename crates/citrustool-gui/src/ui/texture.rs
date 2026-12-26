//! CitrusTool-Texture in the GUI: the Textures card (export and import a PNG folder), the basic
//! view of a texture file in the Files view (thumbnails and a larger preview), and the expert
//! view (channels, zoom, mip levels, facts, which models use a texture).

use eframe::egui::{self, Color32, FontFamily, RichText, Ui};

use super::editor::{Pick, action_head, card as card_frame, main_action, output_row, path_row};
use crate::icons::Icon;
use crate::scheme::Roles;
use crate::state::{GuiState, Status};
use crate::texture::{Channel, TexturePane, TextureTask, view};
use crate::theme::MEDIUM;
use crate::widgets;
use citrustool::front::text::count;
use citrustool::front::texture::holder_word;
use citrustool_texture::project::Holder;

/// The room the view of a file of several images needs; a smaller window scrolls it.
const MIN: egui::Vec2 = egui::vec2(520.0, 240.0);
/// The width of the cards beside a picture, and the width from which they lie beside it.
const SIDE: f32 = 260.0;
const BESIDE: f32 = 620.0;

/// A thumbnail's box.
const THUMB: f32 = 72.0;

/// The Textures card.
pub(super) fn card(ui: &mut Ui, roles: &Roles, state: &mut GuiState) {
    let t = crate::look::of(ui);
    let idle = state.running().is_none();
    let browse_dir = state.listing.dir.clone();
    let project = state.text_project();
    let files = state
        .files
        .as_ref()
        .filter(|f| Some(&f.project) == project.as_ref())
        .map(|f| f.own_files.0);
    let mut run = false;
    let mut apply = false;
    let card = &mut state.texture_card;
    card_frame(ui, roles, |ui| {
        let purpose = match files {
            Some(n) => format!(
                "Export the textures as PNG files, edit them in any image program, and import the changed ones: {}.",
                count(n, "texture file", "texture files")
            ),
            None => "Export the textures as PNG files, edit them in any image program, and import the changed ones.".into(),
        };
        action_head(ui, roles, "Textures", &purpose);
        let tasks = [
            (TextureTask::Export, "Export"),
            (TextureTask::Import, "Import"),
        ];
        widgets::segmented(ui, &t, &tasks, &mut card.task);
        ui.add_space(10.0);
        super::card_fields(ui, "texture-fields", |ui| match card.task {
            TextureTask::Export => {
                let (_, entered) = output_row(ui, &mut card.output, &browse_dir, false);
                run |= entered;
                let label = ui.label("Only this RomFS folder");
                ui.add(super::tall_text_input(
                    egui::TextEdit::singleline(&mut card.only_folder)
                        .hint_text("e.g. Fish; empty: every folder")
                        .desired_width(f32::INFINITY),
                ))
                .labelled_by(label.id);
                ui.end_row();
                super::no_label(ui);
                ui.checkbox(&mut card.only_changed, "Only files changed since unpacking");
                ui.end_row();
            }
            TextureTask::Import => {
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
            TextureTask::Export => (
                "Export",
                "Write the PNG files and textures.toml (a new or empty folder)",
            ),
            TextureTask::Import => ("Check", "Show which textures the changed PNGs replace"),
        };
        if main_action(ui, label, hint, idle) {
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
                    ui.add(egui::Label::new(RichText::new(line).color(roles.success)).wrap());
                    ui.add(
                        egui::Label::new(
                            RichText::new("Alpha is exported as stored: many model textures use it as a mask, not as transparency.")
                                .small()
                                .color(roles.on_surface_variant),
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
                        roles.success
                    } else {
                        roles.warning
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
                                    RichText::new(format!("Refused: {png}: {why}"))
                                        .color(roles.warning),
                                );
                            }
                        });
                    if !*applied && !report.changes.is_empty() && *folder == card.folder.trim() {
                        ui.add_space(6.0);
                        if ui
                            .add_enabled(idle, widgets::filled(&t, "Apply"))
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

/// Paints a checkerboard behind `rect`, so transparent pixels show as such. Only the part inside
/// the clip rect is painted, aligned to `rect`'s corner so the pattern does not swim.
pub(super) fn checkerboard(ui: &Ui, roles: &Roles, rect: egui::Rect) {
    checkerboard_of(ui, roles, rect, 8.0);
}

/// `checkerboard` with squares of `size` points, for small boxes such as colour swatches.
pub(super) fn checkerboard_of(ui: &Ui, roles: &Roles, rect: egui::Rect, size: f32) {
    let painter = ui.painter_at(rect);
    let visible = painter.clip_rect().intersect(rect);
    if !visible.is_positive() {
        return;
    }
    painter.rect_filled(visible, 0.0, roles.checker()[0]);
    let first_row = ((visible.top() - rect.top()) / size).floor().max(0.0) as i64;
    let first_col = ((visible.left() - rect.left()) / size).floor().max(0.0) as i64;
    let mut row = first_row;
    let mut y = rect.top() + row as f32 * size;
    while y < visible.bottom() {
        // the first painted square in this row: squares where row + column is even
        let mut col = first_col + (row + first_col) % 2;
        let mut x = rect.left() + col as f32 * size;
        while x < visible.right() {
            let square =
                egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(size, size)).intersect(rect);
            painter.rect_filled(square, 0.0, roles.checker()[1]);
            col += 2;
            x = rect.left() + col as f32 * size;
        }
        row += 1;
        y = rect.top() + row as f32 * size;
    }
}

/// An image scaled to fit `max` (never up beyond `scale`), on a checkerboard.
pub(super) fn picture(
    ui: &mut Ui,
    roles: &Roles,
    texture: &egui::TextureHandle,
    max: egui::Vec2,
    scale: f32,
) -> egui::Response {
    let [w, h] = texture.size().map(|v| v as f32);
    let fit = (max.x / w).min(max.y / h).min(scale).max(0.01);
    let size = egui::vec2(w * fit, h * fit);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    checkerboard(ui, roles, rect);
    ui.painter().image(
        texture.id(),
        rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    response
}

/// The selected texture's GPU texture for `channel` at the chosen level, made when it changes.
pub(super) fn big_texture(ui: &Ui, pane: &mut TexturePane) -> Option<egui::TextureHandle> {
    let open = pane.open.as_ref()?;
    let (key, path) = ((open.selected, open.channel, open.level), open.path.clone());
    if open.big.as_ref().is_none_or(|(k, _)| *k != key) {
        let texture = ui.ctx().load_texture(
            format!("texture-big-{path}-{key:?}"),
            view(pane.level_image()?, key.1),
            egui::TextureOptions::NEAREST,
        );
        pane.open.as_mut()?.big = Some((key, texture));
    }
    let open = pane.open.as_mut()?;
    open.big.as_ref().map(|(_, t)| t.clone())
}

/// The icon file in the Files view: its pictures, its names on the HOME Menu, or its settings.
pub(super) fn icon_pane(ui: &mut Ui, roles: &Roles, state: &mut GuiState, path: &str) -> bool {
    use crate::texture::IconTab;
    let tabs = [
        (IconTab::Pictures, "Icon"),
        (IconTab::Names, "Names"),
        (IconTab::Settings, "Details"),
    ];
    let t = crate::look::of(ui);
    let before = state.icon_tab;
    widgets::segmented(ui, &t, &tabs, &mut state.icon_tab);
    ui.add_space(4.0);
    let tab = state.icon_tab;
    if tab == IconTab::Pictures {
        return self::pane(ui, roles, state, path);
    }
    let Some(pane) = state.texture_pane() else {
        return false;
    };
    // the last line belongs to the tab it was written on
    if let Some(names) = pane.names.as_mut().filter(|_| tab != before) {
        names.status = None;
    }
    if tab == IconTab::Names {
        super::at_least(ui, "icon-names", egui::vec2(260.0, 400.0), |ui| {
            names_fields(ui, roles, pane, path);
        });
    } else {
        egui::ScrollArea::vertical()
            .id_salt("icon-settings")
            .auto_shrink([false, false])
            .show(ui, |ui| settings_fields(ui, roles, pane, path));
    }
    true
}

/// The icon file's regions, age ratings and switches, and Save settings.
fn settings_fields(ui: &mut Ui, roles: &Roles, pane: &mut TexturePane, path: &str) {
    use citrustool_texture::smdh::{BOARDS, EVERY_REGION, FLAGS_KNOWN, REGIONS};
    let t = crate::look::of(ui);
    let Some(names) = pane.names(path) else {
        ui.label(RichText::new("These details cannot be read.").color(roles.warning));
        return;
    };
    let s = &mut names.settings;
    super::texture_expert::heading(ui, "Starts in");
    let mut every = s.regions == EVERY_REGION;
    ui.horizontal_wrapped(|ui| {
        if ui
            .add(widgets::filter_chip(&t, "Everywhere", every))
            .clicked()
        {
            every = !every;
            // taking "everywhere" back leaves every region marked, to take some away
            let all = REGIONS.iter().fold(0, |bits, r| bits | r.0);
            s.regions = if every { EVERY_REGION } else { all };
        }
        for (bit, name) in REGIONS {
            let on = !every && s.regions & bit != 0;
            if ui.add(widgets::filter_chip(&t, name, on)).clicked() {
                s.regions = if every { bit } else { s.regions ^ bit };
                every = false;
            }
        }
    });
    if s.regions == 0 {
        ui.label(RichText::new("No region: the title starts on no console.").color(roles.warning));
    }
    ui.add_space(8.0);
    super::texture_expert::heading(ui, "Switches");
    for f in FLAGS_KNOWN {
        let mut on = s.flags & f.bit != 0;
        if widgets::switch(ui, &t, &mut on, f.label).changed() {
            s.flags ^= f.bit;
        }
    }
    let rest = FLAGS_KNOWN.iter().fold(s.flags, |bits, f| bits & !f.bit);
    if rest != 0 {
        let line = format!("Also set, not named: {rest:#x}. It stays as it is.");
        ui.label(RichText::new(line).color(roles.on_surface_variant));
    }
    ui.add_space(8.0);
    super::texture_expert::heading(ui, "Age ratings");
    for (at, board, place) in BOARDS {
        super::editor::field_row(ui, |ui| {
            let id = format!("icon-rating-{board}");
            let now = rating_words(s.ratings[at]);
            let field = widgets::select(ui, &t, &id, &now, 140.0, |ui| {
                let ages = [3, 4, 6, 7, 10, 12, 13, 15, 16, 17, 18].map(|a| 0x80 | a);
                for v in [0, 0x80, 0xC0].into_iter().chain(ages) {
                    ui.selectable_value(&mut s.ratings[at], v, rating_words(v));
                }
            });
            let label = ui.label(format!("{board} ({place})"));
            field.labelled_by(label.id);
        });
    }
    ui.add_space(8.0);
    let (major, minor) = s.eula;
    let mut facts = format!("User agreement version {major}.{minor}");
    if s.streetpass != 0 {
        facts.push_str(&format!(", StreetPass ID {:#x}", s.streetpass));
    }
    ui.label(RichText::new(facts).color(roles.on_surface_variant));
    let unsaved = names.settings != names.settings_saved;
    let save = ui
        .add_enabled(
            unsaved,
            widgets::filled(&t, "Save details").icon(Icon::Save),
        )
        .on_hover_text("Write them into the icon file; its original is kept")
        .clicked();
    if save {
        pane.save_icon_settings();
    }
    names_status(ui, roles, pane);
}

/// A rating in words, for its field.
fn rating_words(v: u8) -> String {
    match v {
        0 => "Not rated".into(),
        0x80 => "All ages".into(),
        0xC0 => "Pending".into(),
        0x81..=0x9F => format!("From {}", v & 0x1F),
        other => format!("{other:#04x}"),
    }
}

/// What the last save of the icon file said.
fn names_status(ui: &mut Ui, roles: &Roles, pane: &TexturePane) {
    match pane.names.as_ref().and_then(|n| n.status.as_ref()) {
        Some(Status::Info(line)) => {
            ui.label(RichText::new(line).color(roles.on_surface_variant));
        }
        Some(Status::Error(line)) => {
            ui.label(RichText::new(line).color(roles.warning));
        }
        None => {}
    }
}

/// The icon's names in one language, and Save names.
fn names_fields(ui: &mut Ui, roles: &Roles, pane: &mut TexturePane, path: &str) {
    let t = crate::look::of(ui);
    let Some(names) = pane.names(path) else {
        ui.label(RichText::new("These names cannot be read.").color(roles.warning));
        return;
    };
    use citrustool_texture::smdh::LANGUAGES;
    let mut language = names.language.min(LANGUAGES.len() - 1);
    super::editor::field_row(ui, |ui| {
        let label = ui.label("Language");
        widgets::select(ui, &t, "icon-language", LANGUAGES[language], 220.0, |ui| {
            for (i, name) in LANGUAGES.iter().enumerate() {
                ui.selectable_value(&mut language, i, *name);
            }
        })
        .labelled_by(label.id);
    });
    names.language = language;
    let title = &mut names.titles[language];
    for (label, text, lines) in [
        ("Short name", &mut title.short, 1),
        ("Long name", &mut title.long, 2),
        ("Publisher", &mut title.publisher, 1),
    ] {
        let name = ui.label(label);
        ui.add(super::text_input(
            egui::TextEdit::multiline(text)
                .desired_rows(lines)
                .desired_width(f32::INFINITY),
        ))
        .labelled_by(name.id);
    }
    let unsaved = names.titles != names.saved;
    let mut save = false;
    ui.horizontal(|ui| {
        if ui
            .add_enabled(unsaved, widgets::filled(&t, "Save names").icon(Icon::Save))
            .on_hover_text("Write them into the icon file; its original is kept")
            .clicked()
        {
            save = true;
        }
    });
    if save {
        pane.save_names();
    }
    names_status(ui, roles, pane);
}

/// The texture file's basic view in the Files view's right column. Returns false when the pane
/// cannot open.
pub(super) fn pane(ui: &mut Ui, roles: &Roles, state: &mut GuiState, path: &str) -> bool {
    // an image of this archive chosen in the explorer is the one shown
    let go_to = state
        .go_to_image
        .take_if(|(d, _)| d == path)
        .map(|(_, i)| i);
    let Some(pane) = state.texture_pane() else {
        return false;
    };
    pane.choose(path);
    if let Some(inner) = go_to
        && let Some(open) = pane.open.as_mut()
        && let Some(at) = open
            .images
            .iter()
            .position(|(e, _)| e.inner.as_deref() == Some(inner.as_str()))
    {
        open.selected = at;
    }
    let name = path.rsplit('/').next().unwrap_or(path).to_string();
    if let Some((_, why)) = pane.load_error.clone().filter(|(f, _)| f == path) {
        ui.label(RichText::new(&name).family(FontFamily::Name(MEDIUM.into())));
        ui.label(
            RichText::new(format!("These textures cannot be read: {why}")).color(roles.warning),
        );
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
        ui.label(RichText::new(facts.join(", ")).color(roles.on_surface_variant));
    });
    ui.add_space(4.0);
    let t = crate::look::of(ui);
    egui::ScrollArea::vertical()
        .id_salt(("texture-pane", path))
        .auto_shrink([false, false])
        .show(ui, |ui| pane_body(ui, roles, pane, path, holder, &t));
    true
}

/// The images of a file, the chosen one large on its picture card, and the file's actions.
fn pane_body(
    ui: &mut Ui,
    roles: &Roles,
    pane: &mut TexturePane,
    path: &str,
    holder: Option<Holder>,
    t: &crate::look::Tokens,
) {
    // above the sheets, of which a font may have a hundred
    if let Some(font) = holder.filter(|h| h.is_font()) {
        super::section_card(ui, t.roles.surface_container, |ui| {
            font_section(ui, roles, pane, path, !font.is_archive_font());
        });
        ui.add_space(6.0);
    }
    let Some(open) = pane.open.as_mut() else {
        return;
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
                    let r = &t.roles;
                    // the outline says it too, not only the tone
                    let response = egui::Frame::new()
                        .fill(if selected {
                            r.secondary_container
                        } else {
                            r.surface_container
                        })
                        .stroke(egui::Stroke::new(
                            if selected { 2.0 } else { 1.0 },
                            if selected {
                                r.primary
                            } else {
                                r.outline_variant
                            },
                        ))
                        .corner_radius(t.radius.chip)
                        .inner_margin(egui::Margin::same(4))
                        .show(ui, |ui| {
                            ui.set_width(THUMB);
                            ui.vertical_centered(|ui| {
                                let picture = picture(
                                    ui,
                                    roles,
                                    &thumb,
                                    egui::vec2(THUMB, THUMB - 16.0),
                                    4.0,
                                );
                                ui.add(
                                    egui::Label::new(RichText::new(&entry.name).small().color(
                                        if selected {
                                            r.on_secondary_container
                                        } else {
                                            r.on_surface
                                        },
                                    ))
                                    .truncate(),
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
    if let Some(i) = chosen
        && i != open.selected
    {
        open.selected = i;
        open.level = 0;
        // the last line was about the other image
        pane.exported = None;
    }
    let Some((entry, _)) = open.images.get(open.selected).cloned() else {
        ui.label(RichText::new("This file has no textures.").color(roles.on_surface_variant));
        return;
    };
    ui.add_space(8.0);
    super::section_card(ui, t.roles.surface_container_lowest, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(&entry.name).family(FontFamily::Name(MEDIUM.into())));
            ui.label(RichText::new(entry.facts_list()).color(roles.on_surface_variant));
        });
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
            let height = if holder.is_some_and(Holder::is_font) {
                128.0
            } else {
                320.0
            };
            super::picture_well(ui, |ui, _| {
                let max = egui::vec2(ui.available_width(), height);
                ui.vertical_centered(|ui| picture(ui, roles, &texture, max, 8.0));
            });
        }
        // the pane's own view: alpha on or off at level 1; the expert view keeps its choices
        widgets::switch(ui, t, &mut open.pane_alpha, "Alpha")
            .on_hover_text("Show transparency on a checkerboard; off shows the colours alone");
    });
    ui.add_space(8.0);
    let changed = open.changed;
    let mut restore = false;
    super::section_card(ui, t.roles.surface_container, |ui| {
        if changed
            && ui
                .add(widgets::text(t, "Restore original").icon(Icon::History))
                .on_hover_text("Put this file back as unpacked")
                .clicked()
        {
            restore = true;
        }
        if restore {
            pane.restore();
        }
        transfer(ui, roles, pane);
    });
}

/// An image file's simple view: its stored sizes side by side, colour or alpha only, and
/// Replace, Save, Save all sizes, Restore original; a file of several images lists them on
/// the left. Icons, fonts, particle images and banners keep [`pane`]. Returns false when the
/// pane cannot open.
pub(super) fn image_pane(ui: &mut Ui, roles: &Roles, state: &mut GuiState, path: &str) -> bool {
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
        Some(
            Holder::Font
                | Holder::PackedFont
                | Holder::ArchiveFont
                | Holder::PackedArchiveFont
                | Holder::Icon
                | Holder::PackedIcon
                | Holder::Ptcl
                | Holder::Banner
        )
    ) {
        return self::pane(ui, roles, state, path);
    }
    if let Some((_, why)) = pane.load_error.clone().filter(|(f, _)| f == path) {
        let name = path.rsplit('/').next().unwrap_or(path);
        ui.label(RichText::new(name).family(FontFamily::Name(MEDIUM.into())));
        ui.label(RichText::new(format!("These images cannot be read: {why}")).color(roles.warning));
        return true;
    }
    let Some(total) = pane.open.as_ref().map(|o| o.images.len()) else {
        return true;
    };
    if total == 0 {
        ui.label(RichText::new("This file has no images.").color(roles.on_surface_variant));
        return true;
    }
    if total > 1 {
        super::at_least(ui, "texture-simple", MIN, |ui| {
            let low = crate::look::of(ui).roles.surface_container_low;
            let width = (ui.available_width() * 0.3).clamp(160.0, 260.0);
            let height = ui.available_height();
            super::columns(ui, height, [(low, width), (low, 0.0)], |ui, column| {
                if column == 0 {
                    image_list(ui, roles, pane);
                } else {
                    sizes_view(ui, roles, pane);
                }
            });
        });
    } else {
        sizes_view(ui, roles, pane);
    }
    true
}

/// The list of a file's images: name, size, format.
fn image_list(ui: &mut Ui, roles: &Roles, pane: &mut TexturePane) {
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let mut facts = vec![count(open.images.len(), "texture", "textures")];
    if let Some(holder) = open.holder {
        facts.push(holder_word(holder).to_string());
    }
    ui.label(RichText::new(facts.join(", ")).color(roles.on_surface_variant));
    ui.add_space(4.0);
    let chosen = image_rows(ui, "texture-image-list", [false, true], open, |entry| {
        format!(
            "{}, {}×{}, {}",
            entry.name,
            entry.width,
            entry.height,
            entry.format.name()
        )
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

/// An image list as last drawn: its rows in view (index, widget id), the scroll offset and the
/// height in view.
type ListView = (Vec<(usize, egui::Id)>, f32, f32);

/// The rows of `open`'s images in a scroll area that builds only the rows in view, the selected
/// one marked. Tab reaches the rows in view; Up and Down move the selection from the focused row
/// and scroll it into view, so a long list is reachable by keyboard. The row clicked or stepped
/// to, if any.
pub(super) fn image_rows(
    ui: &mut Ui,
    salt: &str,
    auto_shrink: [bool; 2],
    open: &crate::texture::OpenTextures,
    line: impl Fn(&citrustool_texture::project::TextureEntry) -> String,
) -> Option<usize> {
    let list = ui.make_persistent_id((salt, &open.path));
    let len = open.images.len();
    let t = crate::look::of(ui);
    ui.spacing_mut().item_spacing.y = 2.0;
    let row = t.size.tree_row;
    let step = row + ui.spacing().item_spacing.y;
    // last frame's rows in view and the scroll area's offset and height
    let seen: Option<ListView> = ui.data(|d| d.get_temp(list));
    let mut chosen = None;
    let mut offset = None;
    if let Some((rows, top, height)) = &seen {
        let focused = ui.memory(|m| m.focused());
        let at = rows
            .iter()
            .find(|(_, id)| Some(*id) == focused)
            .map(|(i, _)| *i);
        if let Some(at) = at {
            let down = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown));
            let up = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp));
            let to = if down {
                Some((at + 1).min(len.saturating_sub(1)))
            } else if up {
                Some(at.saturating_sub(1))
            } else {
                None
            };
            if let Some(to) = to.filter(|&to| to != at) {
                chosen = Some(to);
                let (row_top, row_bottom) = (to as f32 * step, to as f32 * step + row);
                if row_top < *top {
                    offset = Some(row_top);
                } else if row_bottom > top + height {
                    offset = Some(row_bottom - height);
                }
            }
        }
    }
    let mut area = egui::ScrollArea::vertical()
        .id_salt(list)
        .auto_shrink(auto_shrink);
    if let Some(offset) = offset {
        area = area.vertical_scroll_offset(offset);
    }
    let mut shown = Vec::new();
    let output = area.show_rows(ui, row, len, |ui, range| {
        for i in range {
            let (entry, _) = &open.images[i];
            let marked = chosen.map_or(open.selected == i, |c| c == i);
            let response = widgets::dense_row(ui, &t, &line(entry), None, marked);
            if response.clicked() {
                chosen = Some(i);
            }
            // a clicked row takes the focus, so the arrows go on from it
            if chosen == Some(i) {
                response.request_focus();
            }
            shown.push((i, response.id));
        }
    });
    let view = (
        shown,
        output.state.clamped_offset().y,
        output.inner_rect.height(),
    );
    ui.data_mut(|d| d.insert_temp(list, view));
    chosen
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

/// The chosen image: its picture card, and beside it (below it in a narrow view) its facts, the
/// actions and the note.
fn sizes_view(ui: &mut Ui, roles: &Roles, pane: &mut TexturePane) {
    let textures = size_textures(ui, pane);
    let Some(open) = pane.open.as_mut() else {
        return;
    };
    let Some((entry, _)) = open.images.get(open.selected) else {
        return;
    };
    let entry = entry.clone();
    let r = crate::look::of(ui).roles;
    let room = ui.available_size();
    if room.x >= BESIDE {
        let width = room.x - SIDE - crate::look::SIZE.gap;
        let cards = [
            (r.surface_container_lowest, width),
            (r.surface_container_low, 0.0),
        ];
        super::columns(ui, room.y, cards, |ui, column| {
            if column == 0 {
                let height = ui.available_height();
                egui::ScrollArea::vertical()
                    .id_salt("texture-picture-card")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        picture_card(ui, roles, pane, &textures, Some(height))
                    });
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("texture-side-cards")
                    .auto_shrink([false, false])
                    .show(ui, |ui| side_cards(ui, roles, pane, &entry, textures.len()));
            }
        });
    } else {
        egui::ScrollArea::vertical()
            .id_salt("texture-sizes")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                super::section_card(ui, r.surface_container_lowest, |ui| {
                    picture_card(ui, roles, pane, &textures, None);
                });
                side_cards(ui, roles, pane, &entry, textures.len());
            });
    }
}

/// The image's sizes side by side on their ground, filling `height` if given, and the switch
/// between its colours and its alpha.
fn picture_card(
    ui: &mut Ui,
    roles: &Roles,
    pane: &mut TexturePane,
    textures: &[egui::TextureHandle],
    height: Option<f32>,
) {
    let t = crate::look::of(ui);
    if textures.is_empty() {
        return;
    }
    // the well's margins, a size's label under it, the switch
    let below = t.size.button + 8.0;
    let well = height.map(|h| (h - below - 2.0 * super::WELL_MARGIN).max(80.0));
    super::picture_well(ui, |ui, dark| {
        let label_row = 34.0;
        let most = (well.map_or(300.0, |h| h - 8.0) - label_row).max(40.0);
        let gap = 20.0;
        let sizes: Vec<egui::Vec2> = textures
            .iter()
            .map(|t| egui::vec2(t.size()[0] as f32, t.size()[1] as f32))
            .collect();
        let (first, width) = (sizes[0], ui.available_width());
        // a small size's column is as wide as its label
        let label = 112.0;
        let gaps = gap * (sizes.len() - 1) as f32;
        let total: f32 = sizes.iter().map(|s| s.x).sum();
        let first_try = (width - gaps) / total;
        let extra: f32 = sizes
            .iter()
            .map(|s| (label - s.x * first_try).max(0.0))
            .sum();
        let beside = ((width - gaps - extra) / total).min(most / first.y);
        // the smaller ones under the full size, where that shows it much larger
        let below = match sizes.get(1) {
            Some(second) => (width / first.x).min((most - label_row) / (first.y + second.y)),
            None => 0.0,
        };
        let stacked = below > beside * 1.5;
        // the first row holds the full size alone or all of them
        let (above, under) = sizes.split_at(if stacked { 1 } else { sizes.len() });
        let rows = [(0, above), (above.len(), under)];
        // the height of the rows at a scale, wrapped where a row is wider than the well
        let height_at = |scale: f32| {
            let mut tall = 0.0;
            for (_, row) in rows {
                let mut x = 0.0;
                let mut lines = 1.0;
                for size in row {
                    let w = (size.x * scale).max(label);
                    if x > 0.0 && x + w > width {
                        lines += 1.0;
                        x = 0.0;
                    }
                    x += w + gap;
                }
                tall += lines * row.first().map_or(0.0, |s| s.y * scale + label_row);
            }
            tall
        };
        // the largest scale whose rows fit the height: they grow with the scale, so halving the
        // range finds it
        let mut scale = if stacked { below } else { beside }.clamp(0.01, 8.0);
        if height_at(scale) > most + label_row {
            let (mut fits, mut over) = (0.01, scale);
            for _ in 0..16 {
                let middle = (fits + over) / 2.0;
                if height_at(middle) > most + label_row {
                    over = middle;
                } else {
                    fits = middle;
                }
            }
            scale = fits;
        }
        let tall = height_at(scale);
        if let Some(well) = well {
            ui.set_min_height(well);
            ui.add_space(((well - tall) / 2.0 - 4.0).max(0.0));
        }
        for (start, row) in rows {
            let Some(tallest) = row.first().map(|s| s.y * scale) else {
                continue;
            };
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                // a row that fits stands in the middle of the well
                let taken: f32 = row.iter().map(|s| (s.x * scale).max(label) + gap).sum();
                ui.add_space(((width - taken + gap) / 2.0 - gap).max(0.0));
                for (n, size) in row.iter().enumerate() {
                    let (n, size) = (start + n, *size * scale);
                    // a sized child, so the row wraps
                    let column = egui::vec2(size.x.max(label), tallest + label_row);
                    let layout = egui::Layout::top_down(egui::Align::Min);
                    ui.allocate_ui_with_layout(column, layout, |ui| {
                        let room = egui::vec2(size.x.max(1.0), tallest);
                        let (rect, _) = ui.allocate_exact_size(room, egui::Sense::hover());
                        // the pictures stand on one line, their labels under them
                        size_picture(ui, roles, &textures[n], rect.left_bottom(), size);
                        size_label(ui, dark, n, textures[n].size());
                    });
                }
            });
        }
    });
    ui.add_space(8.0 - ui.spacing().item_spacing.y);
    if let Some(open) = pane.open.as_mut() {
        let choices = [(false, "Colour"), (true, "Alpha only")];
        widgets::segmented(ui, &t, &choices, &mut open.alpha_only);
    }
}

/// One stored size on its checkerboard, its lower left corner at `at`.
fn size_picture(
    ui: &Ui,
    roles: &Roles,
    texture: &egui::TextureHandle,
    at: egui::Pos2,
    size: egui::Vec2,
) {
    let picture = egui::Rect::from_min_size(egui::pos2(at.x, at.y - size.y), size);
    checkerboard(ui, roles, picture);
    ui.painter().image(
        texture.id(),
        picture,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    ui.painter().rect_stroke(
        picture,
        0.0,
        egui::Stroke::new(1.0, roles.outline_variant),
        egui::StrokeKind::Outside,
    );
}

/// "Level 2, 64×32" under a stored size.
fn size_label(ui: &mut Ui, roles: &Roles, level: usize, [w, h]: [usize; 2]) {
    egui::Frame::new()
        .stroke(egui::Stroke::new(1.0, roles.outline_variant))
        .corner_radius(crate::look::RADIUS.chip)
        .inner_margin(egui::Margin::symmetric(8, 4))
        .show(ui, |ui| {
            let text = RichText::new(format!("Level {}, {w}×{h}", level + 1));
            ui.add(egui::Label::new(text.small().color(roles.on_surface)).extend());
        });
}

/// The image's facts, its actions, and the note on its smaller sizes.
fn side_cards(
    ui: &mut Ui,
    roles: &Roles,
    pane: &mut TexturePane,
    entry: &citrustool_texture::project::TextureEntry,
    sizes: usize,
) {
    let t = crate::look::of(ui);
    let several = sizes > 1;
    let changed = pane.open.as_ref().is_some_and(|o| o.changed);
    super::section_card(ui, t.roles.surface_container, |ui| {
        ui.horizontal_top(|ui| {
            let (tile, _) = ui.allocate_exact_size(egui::Vec2::splat(40.0), egui::Sense::hover());
            ui.painter()
                .rect_filled(tile, 12.0, t.roles.tertiary_container);
            let ink = t.roles.on_tertiary_container;
            widgets::paint_icon(ui.painter(), Icon::Image, false, tile.center(), 24.0, ink);
            ui.vertical(|ui| {
                let name = RichText::new(&entry.name).font(t.type_scale.title_medium.font());
                ui.add(egui::Label::new(name).wrap());
                let mut facts =
                    format!("{}×{}, {}", entry.width, entry.height, entry.format.name());
                if several {
                    facts.push_str(&format!(", {}", count(sizes, "size", "sizes")));
                }
                let facts = RichText::new(facts).color(roles.on_surface_variant);
                ui.add(egui::Label::new(facts).wrap());
            });
        });
    });
    let (mut replace, mut save, mut save_all, mut restore) = (false, false, false, false);
    super::section_card(ui, t.roles.surface_container, |ui| {
        replace = ui
            .add(
                widgets::filled(&t, "Replace with a PNG")
                    .icon(Icon::Upload)
                    .full_width(),
            )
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
            .add(
                widgets::tonal(&t, "Save as PNG")
                    .icon(Icon::Download)
                    .full_width(),
            )
            .on_hover_text("Write this image, full size, as a PNG file of your choice")
            .clicked();
        if several {
            save_all = ui
                .add(widgets::tonal(&t, "Save all sizes").full_width())
                .on_hover_text("Write every size as its own PNG into a folder of your choice")
                .clicked();
        }
        restore = ui
            .add_enabled(
                changed,
                widgets::text(&t, "Restore original")
                    .icon(Icon::History)
                    .full_width(),
            )
            .on_hover_text("Put this file back as unpacked")
            .on_disabled_hover_text("Nothing in this file has changed yet")
            .clicked();
    });
    if several {
        widgets::info_card(
            ui,
            &t,
            "The game keeps smaller copies for things far away. When you replace the \
             image, the smaller copies are made again from yours.",
        );
    }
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
            Status::Info(line) => (line, roles.on_surface_variant),
            Status::Error(line) => (line, roles.warning),
        };
        ui.add(egui::Label::new(RichText::new(line).color(tone)).wrap());
    }
}

/// A width's name and its number, kept together where the row wraps.
fn width_field<N: egui::emath::Numeric>(ui: &mut Ui, label: &str, value: &mut N) {
    let size = egui::vec2(104.0, ui.spacing().interact_size.y);
    ui.allocate_ui(size, |ui| {
        ui.horizontal(|ui| {
            let name = ui.label(label);
            ui.add(super::number_input(egui::DragValue::new(value)))
                .labelled_by(name.id);
        });
    });
}

/// A font's characters: finding one, its widths, adding one.
/// `writable` is false for an archive font, which is only shown.
fn font_section(ui: &mut Ui, roles: &Roles, pane: &mut TexturePane, path: &str, writable: bool) {
    let t = crate::look::of(ui);
    ui.label(RichText::new("Characters").family(FontFamily::Name(MEDIUM.into())));
    if !writable {
        let line = "An archive font (BCFNA): it can be looked at and exported, not changed.";
        ui.label(RichText::new(line).color(roles.on_surface_variant));
    }
    super::editor::field_row(ui, |ui| {
        let name = ui.label("Character");
        let typed = ui
            .add(super::tall_text_input(
                egui::TextEdit::singleline(&mut pane.font_char).desired_width(40.0),
            ))
            .labelled_by(name.id);
        if typed.changed() {
            pane.font_find(path);
            pane.font_status = None;
        }
    });
    let mut save = false;
    let mut add = false;
    if let Some((glyph, widths)) = pane.font_widths.as_mut() {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("Glyph {glyph}")).color(roles.on_surface_variant));
            ui.add_enabled_ui(writable, |ui| {
                width_field(ui, "Left", &mut widths.left);
                width_field(ui, "Width", &mut widths.glyph);
                width_field(ui, "Advance", &mut widths.advance);
            });
        });
        if writable
            && ui
                .add(widgets::tonal(&t, "Save widths").icon(Icon::Save))
                .on_hover_text("Write them into the font; its original is kept")
                .clicked()
        {
            save = true;
        }
    } else if !writable && !pane.font_char.is_empty() {
        ui.label(RichText::new("This font lacks the character.").color(roles.on_surface_variant));
    } else if !pane.font_char.is_empty()
        && ui
            .add(widgets::tonal(&t, "Add from PNG…").icon(Icon::Add))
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
            ui.label(RichText::new(line).color(roles.on_surface_variant));
        }
        Some(Status::Error(line)) => {
            ui.label(RichText::new(line).color(roles.warning));
        }
        None => {}
    }
}

/// Export and Import of the open file's own PNG folder, with Apply after a check and the last
/// result line; the pane and the expert view both show it.
pub(super) fn transfer(ui: &mut Ui, roles: &Roles, pane: &mut TexturePane) {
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
    let t = crate::look::of(ui);
    let holder = pane.open.as_ref().and_then(|o| o.holder);
    let writable = !holder.is_some_and(Holder::is_archive_font);
    ui.horizontal_wrapped(|ui| {
        if ui
            .add(widgets::tonal(&t, "Export"))
            .on_hover_text(format!(
                "Write this file's textures as PNG files to {folder}, to edit in any image \
                 program (only the full-size images; Import rebuilds the mipmaps)"
            ))
            .clicked()
        {
            job = Some(0);
        }
        if writable
            && ui
                .add(widgets::tonal(&t, "Import"))
                .on_hover_text(format!(
                    "Check which edited PNGs in {folder} replace a texture; Apply writes them"
                ))
                .clicked()
        {
            job = Some(1);
        }
        if ready
            && ui
                .add(widgets::filled(&t, "Apply"))
                .on_hover_text("Write the checked PNGs into the file")
                .clicked()
        {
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
            Status::Info(line) => (line, roles.success),
            Status::Error(line) => (line, roles.warning),
        };
        ui.add(egui::Label::new(RichText::new(line).color(tone)).wrap());
    }
}

/// "Level 1, 32×32": a BCH's by halving alone, levels under a whole tile included.
pub(super) fn level_name(
    entry: &citrustool_texture::project::TextureEntry,
    level: u32,
    bch: bool,
) -> String {
    let ((w, h), _) =
        citrustool_texture::pica::stored_level(bch, entry.format, entry.width, entry.height, level);
    format!("Level {}, {w}×{h}", level + 1)
}

#[cfg(test)]
pub(super) mod tests {
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::super::tests::{Fixture, fixture, harness, state_at};
    use citrustool_texture::pica::Format;
    use citrustool_texture::testing::{cgfx_bytes, clim_bytes, darc_bytes};

    pub(crate) const MODEL: &str = "0000/romfs/Model/tree.bcres";

    pub(crate) fn with_textures(f: &Fixture) {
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

    pub(crate) fn files_harness(
        f: &Fixture,
    ) -> egui_kittest::Harness<'static, crate::state::GuiState> {
        with_textures(f);
        let mut harness = harness(state_at(f, "project/"));
        harness.get_by_label("Files (F)").click();
        harness.run();
        harness
    }

    /// The shapes `checkerboard` adds for a 1024² image at 16× zoom, seen through a small view.
    fn checker_shapes() -> usize {
        let ctx = eframe::egui::Context::default();
        let mut out = ctx.run_ui(eframe::egui::RawInput::default(), |ui| {
            let roles =
                crate::look::tokens(crate::look::DEFAULT_SEED, eframe::egui::Theme::Light).roles;
            let view = eframe::egui::Rect::from_min_size(
                eframe::egui::pos2(10.0, 10.0),
                eframe::egui::vec2(400.0, 300.0),
            );
            ui.set_clip_rect(view);
            let image = eframe::egui::Rect::from_min_size(
                eframe::egui::pos2(-3000.0, -5000.0),
                eframe::egui::vec2(1024.0 * 16.0, 1024.0 * 16.0),
            );
            super::checkerboard(ui, &roles, image);
        });
        out.textures_delta.clear();
        out.shapes.len()
    }

    #[test]
    fn checkerboard_paints_only_the_visible_part() {
        // a 400×300 view holds about 51×39 squares, half of them painted
        let shapes = checker_shapes();
        assert!(shapes < 2_000, "{shapes} shapes");
    }

    #[test]
    fn the_checkerboards_tones_stay_apart_for_every_seed() {
        for (name, seed) in crate::scheme::SEEDS {
            for theme in [eframe::egui::Theme::Light, eframe::egui::Theme::Dark] {
                let [a, b] = crate::look::tokens(seed, theme).roles.checker();
                let apart = crate::look::contrast(a, b);
                assert!(apart >= 1.1, "{name} {theme:?}: {apart}");
            }
        }
    }

    #[test]
    fn light_checkerboard_squares_are_clearly_apart() {
        let roles =
            crate::look::tokens(crate::look::DEFAULT_SEED, eframe::egui::Theme::Light).roles;
        let [a, b] = roles.checker();
        let luma = |c: eframe::egui::Color32| {
            0.2126 * f32::from(c.r()) + 0.7152 * f32::from(c.g()) + 0.0722 * f32::from(c.b())
        };
        assert!((luma(a) - luma(b)).abs() >= 40.0, "{a:?} vs {b:?}");
    }

    const MANY: &str = "0000/romfs/Model/many.bcres";

    /// A project with one file of 60 small images, more than the list shows at once.
    pub(crate) fn many_harness() -> (
        Fixture,
        egui_kittest::Harness<'static, crate::state::GuiState>,
    ) {
        let f = fixture();
        with_textures(&f);
        let names: Vec<String> = (0..60).map(|i| format!("t{i:02}")).collect();
        let images: Vec<_> = names
            .iter()
            .map(|n| (n.as_str(), 8, 8, Format::Rgba8, 1))
            .collect();
        let path = f.dir.path().join("project").join(MANY);
        std::fs::write(path, cgfx_bytes(&images, &[])).unwrap();
        let mut harness = harness(state_at(&f, "project/"));
        harness.get_by_label("Files (F)").click();
        harness.run();
        harness.get_by_label("many.bcres").click();
        harness.run();
        (f, harness)
    }

    /// Clicks the first row, then walks the whole list with Down and back with Up.
    pub(crate) fn walk_the_list(
        h: &mut egui_kittest::Harness<'static, crate::state::GuiState>,
        first: &str,
        last: &str,
    ) {
        h.get_by_label_contains(first).click();
        h.run();
        for _ in 0..59 {
            h.key_press(eframe::egui::Key::ArrowDown);
            h.run();
        }
        assert_eq!(pane(h).open.as_ref().unwrap().selected, 59);
        // the row is built, so it is in view, and it keeps the focus
        assert!(h.get_by_label_contains(last).is_focused());
        h.key_press(eframe::egui::Key::ArrowUp);
        h.run();
        assert_eq!(pane(h).open.as_ref().unwrap().selected, 58);
    }

    #[test]
    fn a_long_image_list_is_reachable_by_keyboard() {
        let (_f, mut h) = many_harness();
        walk_the_list(&mut h, "t00, 8×8", "t59, 8×8");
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
    pub(crate) fn reachable(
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

    pub(crate) fn open_model(harness: &mut egui_kittest::Harness<'static, crate::state::GuiState>) {
        harness.get_by_label("tree.bcres").click();
        harness.run();
    }

    pub(crate) fn open_expert(
        harness: &mut egui_kittest::Harness<'static, crate::state::GuiState>,
    ) {
        harness
            .get_by_role_and_label(eframe::egui::accesskit::Role::Button, "Expert")
            .click();
        harness.run();
    }

    pub(crate) fn pane<'a>(
        harness: &'a egui_kittest::Harness<'static, crate::state::GuiState>,
    ) -> &'a crate::texture::TexturePane {
        &harness.state().texture_panes[0]
    }

    pub(crate) fn pane_mut<'a>(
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

    pub(crate) fn textures(f: &Fixture) -> citrustool_texture::project::TextureProject {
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
    fn an_etc1a4_replace_keeps_its_format_and_leaves_the_rest_alone() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_model(&mut harness);
        harness.get_by_label("leaf, 8×8, ETC1A4").click();
        harness.run();
        assert_eq!(pane(&harness).open.as_ref().unwrap().selected, 1);
        let project = f.dir.path().join("project");
        let menu = project.join("0000/romfs/Layout/menu.arc");
        let (model_before, menu_before) = (
            std::fs::read(project.join(MODEL)).unwrap(),
            std::fs::read(&menu).unwrap(),
        );
        let leaf = textures(&f).stored(MODEL).unwrap().images[1].unwrap();
        let png = white_png(&f, 8, 8);
        pane_mut(&mut harness).replace_png(&png);
        harness.run();
        harness.get_by_label_contains("Replaced leaf as ETC1A4");
        let textures = textures(&f);
        let entry = textures
            .entries(MODEL)
            .unwrap()
            .into_iter()
            .find(|e| e.name == "leaf")
            .unwrap();
        assert_eq!(
            (entry.width, entry.height, entry.format, entry.levels),
            (8, 8, Format::Etc1A4, 1)
        );
        let after = std::fs::read(project.join(MODEL)).unwrap();
        // only the leaf's 64 bytes (8×8 at 8 bits) changed: bark and the headers kept theirs
        let end = leaf.offset + 64;
        assert_eq!(after.len(), model_before.len());
        assert_eq!(after[..leaf.offset], model_before[..leaf.offset]);
        assert_eq!(after[end..], model_before[end..]);
        assert_ne!(after[leaf.offset..end], model_before[leaf.offset..end]);
        assert_eq!(std::fs::read(&menu).unwrap(), menu_before);
        let levels = textures.levels(MODEL, "leaf").unwrap();
        assert!(levels[0].pixels.iter().all(|p| *p == [255, 255, 255, 255]));
    }

    #[test]
    fn a_replace_keeps_the_pinned_pixel() {
        let f = fixture();
        let mut harness = files_harness(&f);
        open_model(&mut harness);
        {
            let open = pane_mut(&mut harness).open.as_mut().unwrap();
            open.pinned = Some((3, 2));
            open.pinned_of = (0, 0);
        }
        let png = white_png(&f, 16, 8);
        pane_mut(&mut harness).replace_png(&png);
        harness.run();
        harness.get_by_label_contains("Replaced bark");
        let open = pane(&harness).open.as_ref().unwrap();
        assert_eq!((open.pinned, open.pinned_of), (Some((3, 2)), (0, 0)));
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
                .get_by_label("Restore original")
                .accesskit_node()
                .is_disabled()
        );
        let png = white_png(&f, 16, 8);
        pane_mut(&mut harness).replace_png(&png);
        harness.run();
        assert!(textures(&f).changed(MODEL));
        harness.get_by_label("Restore original").click();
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

    /// The fills painted around `at`, the smallest rectangle first.
    fn around(
        h: &egui_kittest::Harness<'static, crate::state::GuiState>,
        at: eframe::egui::Rect,
    ) -> Vec<eframe::egui::Color32> {
        use eframe::egui::epaint::Shape;
        let mut rects: Vec<_> = h
            .output()
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Rect(r) if r.rect.contains_rect(at) && r.fill.a() > 0 => {
                    Some((r.rect.area(), r.fill))
                }
                _ => None,
            })
            .collect();
        rects.sort_by(|a, b| a.0.total_cmp(&b.0));
        rects.into_iter().map(|(_, fill)| fill).collect()
    }

    #[test]
    fn a_small_window_shows_a_fonts_width_fields() {
        let f = fixture();
        const FONT: &str = "0000/romfs/font/f.bcfnt";
        let project = f.dir.path().join("project");
        std::fs::create_dir_all(project.join("0000/romfs/font")).unwrap();
        let font = citrustool_texture::testing::font_bytes(0x41);
        std::fs::write(project.join(FONT), font).unwrap();
        let size = eframe::egui::vec2(640.0, 420.0);
        let state = super::super::tests::state_at(&f, "project/");
        let mut h = super::super::tests::harness_sized(state, 0.25, size);
        h.state_mut().open_files(Some(FONT.into()));
        h.run_steps(8);
        let pane = h.state_mut().texture_pane().unwrap();
        pane.font_char = "B".into();
        pane.font_find(FONT);
        h.run_steps(6);
        for field in ["Left", "Width", "Advance"] {
            let node = h
                .query_all_by_role_and_label(eframe::egui::accesskit::Role::SpinButton, field)
                .next()
                .unwrap();
            assert!(node.rect().right() <= 612.0, "{field} {:?}", node.rect());
        }
    }

    #[test]
    fn alpha_switch_toggles() {
        use eframe::egui::{Theme, accesskit::Role};
        let f = fixture();
        for theme in [Theme::Light, Theme::Dark] {
            // an icon keeps the pane with one large picture
            let path = f.dir.path().join("project/0000/exefs/icon.bin");
            std::fs::write(&path, citrustool_texture::testing::smdh_bytes()).unwrap();
            let mut h = files_harness(&f);
            h.state_mut().theme = theme.into();
            h.ctx.set_theme(theme);
            h.state_mut().open_files(Some("0000/exefs/icon.bin".into()));
            h.run_steps(6);
            let on = |h: &egui_kittest::Harness<'static, crate::state::GuiState>| {
                h.state().texture_panes[0].open.as_ref().unwrap().pane_alpha
            };
            let before = on(&h);
            let switch = h.get_by_role_and_label(Role::Switch, "Alpha");
            assert_eq!(switch.rect().height(), 32.0);
            switch.click();
            h.run();
            assert_eq!(on(&h), !before, "{theme:?}");
        }
    }

    #[test]
    fn the_picture_lies_on_neutral_6_in_both_themes() {
        use super::super::tests::roles_in;
        use eframe::egui::Theme;
        let f = fixture();
        for theme in [Theme::Light, Theme::Dark] {
            let mut h = files_harness(&f);
            h.state_mut().theme = theme.into();
            h.ctx.set_theme(theme);
            h.state_mut().open_files(Some(MODEL.into()));
            h.run_steps(6);
            let n6 = roles_in(&h.ctx, Theme::Dark).surface;
            let label = h.get_by_label_contains("Level 1, ").rect();
            assert_eq!(around(&h, label)[0], n6, "{theme:?}");
            let lowest = roles_in(&h.ctx, theme).surface_container_lowest;
            assert_eq!(around(&h, label)[1], lowest, "{theme:?}");
            // the checkerboard takes the roles of the theme
            let roles = crate::look::tokens(crate::look::DEFAULT_SEED, theme).roles;
            assert_eq!(roles.checker()[0], lowest);
        }
    }

    /// The panes of an icon and a font and the Textures card, in both themes, to
    /// `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_icon_and_font_panes() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        const FONT: &str = "0000/romfs/font/f.bcfnt";
        const ICON: &str = "0000/exefs/icon.bin";
        for (look, theme, seed, size) in super::super::tests::looks() {
            let f = fixture();
            with_textures(&f);
            let project = f.dir.path().join("project");
            std::fs::create_dir_all(project.join("0000/romfs/font")).unwrap();
            let font = citrustool_texture::testing::font_bytes(0x41);
            std::fs::write(project.join(FONT), font).unwrap();
            let icon = citrustool_texture::testing::smdh_bytes();
            std::fs::write(project.join(ICON), icon).unwrap();
            let state = super::super::tests::state_at(&f, "project/");
            let mut h = super::super::tests::gpu_sized(state, theme, seed, size);
            let save = |h: &mut egui_kittest::Harness<'static, crate::state::GuiState>,
                        view: &str| {
                h.run_steps(8);
                let name = format!("{look}{view}.png");
                h.render().unwrap().save(dir.join(name)).unwrap();
            };
            h.state_mut().open_files(Some(ICON.into()));
            save(&mut h, "icon");
            h.state_mut().icon_tab = crate::texture::IconTab::Names;
            save(&mut h, "icon-names");
            h.state_mut().icon_tab = crate::texture::IconTab::Settings;
            save(&mut h, "icon-settings");
            h.state_mut().open_files(Some(FONT.into()));
            h.run_steps(8);
            let pane = h.state_mut().texture_pane().unwrap();
            pane.font_char = "B".into();
            pane.font_find(FONT);
            save(&mut h, "font");
            h.state_mut()
                .choose_action(citrustool::front::actions::QuickAction::Textures);
            save(&mut h, "textures-card");
        }
    }

    /// The simple image view in both themes, one synthetic image of four sizes, to
    /// `$CITRUSTOOL_PNG_DIR` (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_simple_image_view() {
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
        for (look, theme, seed, size) in super::super::tests::looks() {
            let mut state = super::super::tests::state_at(&f, "project/");
            state.sync_form();
            state.open_files(Some(SKY.into()));
            state.tick();
            let mut h = super::super::tests::gpu_sized(state, theme, seed, size);
            h.run_steps(8);
            h.render()
                .unwrap()
                .save(dir.join(format!("{look}image-simple.png")))
                .unwrap();
        }
    }

    pub(crate) fn find_png(dir: &std::path::Path, stem: &str) -> std::path::PathBuf {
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
    fn the_icon_files_settings_change_and_are_saved() {
        let f = fixture();
        let project = f.dir.path().join("project");
        let icon = project.join("0000/exefs/icon.bin");
        std::fs::create_dir_all(icon.parent().unwrap()).unwrap();
        let mut bytes = citrustool_texture::testing::smdh_bytes();
        bytes[0x2018] = 1;
        bytes[0x2029] = 2;
        std::fs::write(&icon, &bytes).unwrap();
        let mut h = harness(state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("icon.bin").click();
        h.run();
        h.get_by_label("Details").click();
        h.run();
        h.get_by_label("Also set, not named: 0x200. It stays as it is.");
        h.get_by_label("Europe").click();
        h.run();
        h.get_by_label("Shown on the HOME Menu").click();
        h.run();
        assert!(h.state().unsaved_names().is_some());
        assert_eq!(std::fs::read(&icon).unwrap(), bytes, "not before saving");
        h.state_mut().texture_panes[0].save_icon_settings();
        h.run();
        let now = citrustool_texture::smdh::settings(&std::fs::read(&icon).unwrap()).unwrap();
        assert_eq!((now.regions, now.flags), (5, 0x201));
        assert!(h.state().unsaved_names().is_none());
        h.get_by_label("Everywhere").click();
        h.run();
        let settings = |h: &egui_kittest::Harness<'static, crate::state::GuiState>| {
            h.state().texture_panes[0].names.as_ref().unwrap().settings
        };
        let every = citrustool_texture::smdh::EVERY_REGION;
        assert_eq!(settings(&h).regions, every);
        h.get_by_label("Korea").click();
        h.run();
        assert_eq!(settings(&h).regions, 0x20);
        h.get_by_label("Korea").click();
        h.run();
        h.get_by_label("No region: the title starts on no console.");
    }

    #[test]
    fn picking_another_thumbnail_clears_the_last_line() {
        let f = fixture();
        let project = f.dir.path().join("project");
        let icon = project.join("0000/exefs/icon.bin");
        std::fs::create_dir_all(icon.parent().unwrap()).unwrap();
        std::fs::write(&icon, citrustool_texture::testing::smdh_bytes()).unwrap();
        let mut h = harness(state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("icon.bin").click();
        h.run();
        h.state_mut().texture_panes[0].exported =
            Some(crate::state::Status::Info("Exported 2 textures".into()));
        h.run();
        // the thumbnail's picture sits above its name
        let name = h.get_by_label("icon_large").rect();
        let at = eframe::egui::pos2(name.center().x, name.top() - 12.0);
        h.input_mut()
            .events
            .push(eframe::egui::Event::PointerMoved(at));
        h.step();
        for pressed in [true, false] {
            h.input_mut()
                .events
                .push(eframe::egui::Event::PointerButton {
                    pos: at,
                    button: eframe::egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                });
            h.step();
        }
        h.run();
        let pane = &h.state().texture_panes[0];
        assert_eq!(pane.open.as_ref().unwrap().selected, 1);
        assert!(pane.exported.is_none());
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

    const ICON: &str = "0000/exefs/icon.bin";

    /// The Details tab of an icon file for Japan alone.
    fn icon_details() -> (
        Fixture,
        std::path::PathBuf,
        Vec<u8>,
        egui_kittest::Harness<'static, crate::state::GuiState>,
    ) {
        let f = fixture();
        let icon = f.dir.path().join("project").join(ICON);
        std::fs::create_dir_all(icon.parent().unwrap()).unwrap();
        let mut bytes = citrustool_texture::testing::smdh_bytes();
        bytes[0x2018] = 1;
        std::fs::write(&icon, &bytes).unwrap();
        let mut h = harness(state_at(&f, "project/"));
        for label in ["Files (F)", "icon.bin", "Details"] {
            h.get_by_label(label).click();
            h.run();
        }
        (f, icon, bytes, h)
    }

    #[test]
    fn an_undone_icon_setting_stays_undone() {
        let (f, icon, bytes, mut h) = icon_details();
        h.get_by_label("Europe").click();
        h.run();
        let project = f.dir.path().join("project");
        assert_eq!(h.state().unsaved_in_archive(&project, ICON), [ICON]);
        h.state_mut().texture_panes[0].save_icon_settings();
        h.run();
        h.state_mut().tick();
        h.run();
        assert_eq!(std::fs::read(&icon).unwrap()[0x2018], 5);
        h.state_mut().ask_undo(ICON);
        h.state_mut().confirm_undo();
        h.run();
        h.state_mut().tick();
        h.run();
        assert_eq!(std::fs::read(&icon).unwrap(), bytes, "undone");
        h.get_by_label("Shown on the HOME Menu").click();
        h.run();
        h.state_mut().texture_panes[0].save_icon_settings();
        let now = std::fs::read(&icon).unwrap();
        assert_eq!((now[0x2018], now[0x2028]), (1, 1), "regions, switches");
    }

    #[test]
    fn an_icon_setting_from_outside_is_kept() {
        let (f, icon, _, mut h) = icon_details();
        // the command line changes a rating while the window is open
        let project = f.dir.path().join("project");
        let p = citrustool_texture::project::TextureProject::open(&project).unwrap();
        let mut s = p.icon_settings(ICON).unwrap();
        s.ratings[1] = 0x8A;
        p.save_icon_settings(ICON, &s).unwrap();
        h.run();
        h.get_by_label("Shown on the HOME Menu").click();
        h.run();
        h.state_mut().texture_panes[0].save_icon_settings();
        let now = std::fs::read(&icon).unwrap();
        assert_eq!((now[0x2009], now[0x2028]), (0x8A, 1), "ESRB, switches");
        let shown = h.state().texture_panes[0].names.as_ref().unwrap();
        assert_eq!(shown.settings.ratings[1], 0x8A);
        assert!(!shown.unsaved());
    }

    #[test]
    fn an_archive_font_offers_no_writing() {
        let f = fixture();
        let font = f.dir.path().join("project/0000/romfs/font/f.bcfna");
        std::fs::create_dir_all(font.parent().unwrap()).unwrap();
        let plain = citrustool_texture::testing::font_bytes(0x41);
        let archive = citrustool_texture::testing::archive_font_bytes(&plain);
        std::fs::write(&font, archive).unwrap();
        let mut h = harness(state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run();
        h.get_by_label("f.bcfna").click();
        h.run();
        h.get_by_label_contains("An archive font (BCFNA)");
        assert_eq!(h.query_all_by_label("Import").count(), 0);
        open_expert(&mut h);
        h.get_by_label("Format and sizes").click();
        h.run();
        assert_eq!(h.query_all_by_label("Replace with a PNG").count(), 0);
        h.state_mut().texture_panes[0].tab = crate::texture::ImageTab::File;
        h.run();
        h.get_by_label_contains("the bytes of the BCFNT it unpacks to");
    }
}
