//! The GUI's look: monochrome Material 3 in light and dark. Neutral tones carry every surface and
//! control; the only hues are muted status colours, and only on status text.

use std::path::Path;

use crate::look::Look;
use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, Shadow, Stroke, TextStyle, Theme,
    ThemePreference, Vec2,
};

/// The Material 3 colour roles CitrusTool uses, from the neutral tonal palette.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    /// The look this palette belongs to.
    pub theme: Theme,
    pub surface: Color32,
    pub container_lowest: Color32,
    pub container_low: Color32,
    pub container: Color32,
    pub container_high: Color32,
    pub container_highest: Color32,
    /// The two tones of the checkerboard behind transparent pixels.
    pub checker: [Color32; 2],
    pub on_surface: Color32,
    pub on_surface_variant: Color32,
    pub outline: Color32,
    pub outline_variant: Color32,
    /// The fill of the one primary action per view: the strongest neutral, not a hue.
    pub primary: Color32,
    pub on_primary: Color32,
    pub error: Color32,
    pub warn: Color32,
    pub ok: Color32,
    /// The tag of a file CitrusTool can edit as text: the one hue in the tree.
    pub text_tag: Color32,
    pub on_text_tag: Color32,
    /// The tag of a file CitrusTool can edit as textures: the tree's second hue.
    pub texture_tag: Color32,
    pub on_texture_tag: Color32,
    /// The tag of a file CitrusTool can edit as audio: the tree's third hue.
    pub audio_tag: Color32,
    pub on_audio_tag: Color32,
    pub model_tag: Color32,
    pub on_model_tag: Color32,
}

const fn grey(v: u8) -> Color32 {
    Color32::from_rgb(v, v, v)
}

/// The palette of `theme`.
pub fn palette(theme: Theme) -> Palette {
    match theme {
        Theme::Light => {
            let l = &Look::LIGHT;
            Palette {
                theme: Theme::Light,
                // as in dark: the ground and the glass frames draw the surfaces; wells sink as a
                // black veil, the steps up are white veils (quiet buttons, selected rows), since
                // black steps would take muted text below AA over the darkest ground
                surface: Color32::TRANSPARENT,
                container_lowest: l.well,
                container_low: l.glass,
                container: l.raised,
                container_high: l.quiet,
                container_highest: l.selected,
                checker: [grey(0xFF), grey(0xCC)],
                on_surface: l.text,
                on_surface_variant: l.muted,
                outline: grey(0x6A),
                outline_variant: l.edge,
                primary: l.action,
                on_primary: l.on_action,
                error: Color32::from_rgb(0xBA, 0x1A, 0x1A),
                warn: l.warn,
                ok: l.ok,
                text_tag: Color32::from_rgb(0xDC, 0xE4, 0xF2),
                on_text_tag: Color32::from_rgb(0x24, 0x40, 0x6E),
                texture_tag: Color32::from_rgb(0xF0, 0xE3, 0xD2),
                on_texture_tag: Color32::from_rgb(0x6A, 0x43, 0x18),
                audio_tag: Color32::from_rgb(0xE6, 0xDE, 0xF4),
                on_audio_tag: Color32::from_rgb(0x4A, 0x2F, 0x78),
                model_tag: Color32::from_rgb(0xD9, 0xED, 0xDE),
                on_model_tag: Color32::from_rgb(0x23, 0x52, 0x32),
            }
        }
        Theme::Dark => Palette {
            theme: Theme::Dark,
            // the ground and the glass frames draw the surfaces; the steps are white veils
            surface: Color32::TRANSPARENT,
            container_lowest: Color32::from_black_alpha(80),
            container_low: Look::DARK.glass,
            container: Look::DARK.raised,
            container_high: Color32::from_white_alpha(18),
            container_highest: Color32::from_white_alpha(28),
            checker: [Color32::from_white_alpha(18), Color32::from_white_alpha(28)],
            on_surface: Look::DARK.text,
            on_surface_variant: Look::DARK.muted,
            outline: grey(0x91),
            outline_variant: Look::DARK.edge,
            primary: Look::DARK.action,
            on_primary: Look::DARK.on_action,
            error: Color32::from_rgb(0xFF, 0xB4, 0xAB),
            warn: Look::DARK.warn,
            ok: Look::DARK.ok,
            text_tag: Color32::from_rgb(0x00, 0x45, 0x8F),
            on_text_tag: Color32::from_rgb(0xD6, 0xE3, 0xFF),
            texture_tag: Color32::from_rgb(0x6A, 0x38, 0x00),
            on_texture_tag: Color32::from_rgb(0xFF, 0xDD, 0xB8),
            audio_tag: Color32::from_rgb(0x4F, 0x37, 0x8B),
            on_audio_tag: Color32::from_rgb(0xEA, 0xDD, 0xFF),
            model_tag: Color32::from_rgb(0x0F, 0x52, 0x2E),
            on_model_tag: Color32::from_rgb(0xC4, 0xEE, 0xD0),
        },
    }
}

/// The colours views draw marks with over their glass, plot wells and pictures: lines and
/// frames, not fills. Each reads at 3:1 at least on what it is drawn over, in both looks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MarkColours {
    /// The playhead and the trim lines over a waveform.
    pub playhead: Color32,
    /// The loop's lines over a waveform.
    pub loop_edge: Color32,
    /// A focus frame, the playhead on a timeline, a plotted line.
    pub focus: Color32,
    /// The line under the pointer over a spectrum, and the wider line drawn under it: white over
    /// black, seen on the spectrum's quiet and loud ends in both looks.
    pub pointer: Color32,
    pub pointer_under: Color32,
    /// A key's mark on a timeline.
    pub keys: Color32,
    /// The box around a chosen part of a picture, and the wider line under it that keeps it
    /// seen on black and on white.
    pub selection: Color32,
    pub selection_under: Color32,
    /// The curves of an animation, in their order.
    pub curves: [Color32; 3],
    /// The frame shown on the curves.
    pub frame: Color32,
    /// The zero line of a plot.
    pub zero: Color32,
}

impl Palette {
    /// The mark colours of this palette.
    pub fn mark_colours(&self) -> MarkColours {
        let light = self.theme == Theme::Light;
        MarkColours {
            playhead: self.on_surface,
            loop_edge: self.on_audio_tag,
            focus: self.primary,
            pointer: Color32::WHITE,
            pointer_under: Color32::BLACK,
            keys: self.on_surface_variant,
            selection: self.primary,
            selection_under: if light {
                Color32::WHITE
            } else {
                Color32::BLACK
            },
            curves: [self.on_surface, self.primary, self.on_surface_variant],
            frame: self.ok,
            zero: self.outline,
        }
    }

    /// The spectrum's colours from quiet to loud.
    pub fn spectrum_ramp(&self) -> [Color32; 3] {
        // light: the tag's pale tone and white would blur the quieter half into the card, so the
        // quiet end is a grey step and the middle lies halfway to the tag's dark tone
        let light = self.theme == Theme::Light;
        if light {
            [
                self.container_high,
                crate::audio::level_colour(
                    -crate::audio::SPECTRUM_RANGE_DB / 4.0,
                    [self.audio_tag, self.audio_tag, self.on_audio_tag],
                ),
                self.on_audio_tag,
            ]
        } else {
            [self.container_lowest, self.audio_tag, self.on_audio_tag]
        }
    }
}

/// An egui shadow from a look's (x, y, blur, alpha, colour).
pub(crate) fn shadow((x, y, blur, alpha, colour): (f32, f32, f32, f32, Color32)) -> Shadow {
    Shadow {
        offset: [x as i8, y as i8],
        blur: blur as u8,
        spread: 0,
        color: Color32::from_rgba_unmultiplied(
            colour.r(),
            colour.g(),
            colour.b(),
            (alpha * 255.0).round() as u8,
        ),
    }
}

/// The text selection inside inputs. Dark keeps the style's selection; light inverts it (the
/// muted grey under near-white text), since the white row tone barely shows on a well.
pub fn input_selection(theme: Theme) -> egui::style::Selection {
    match theme {
        Theme::Dark => {
            let p = palette(theme);
            egui::style::Selection {
                bg_fill: p.container_highest,
                stroke: Stroke::new(1.0, p.on_surface),
            }
        }
        Theme::Light => egui::style::Selection {
            bg_fill: Look::LIGHT.muted,
            stroke: Stroke::new(1.0, Look::LIGHT.on_action),
        },
    }
}

/// The named font family for body text (Roboto Flex 400).
pub const REGULAR: &str = "regular";
/// The named font family for medium-weight titles and buttons (Roboto Flex 500).
pub const MEDIUM: &str = "medium";
/// The named font family for emphasis (Roboto Flex 600).
pub const SEMIBOLD: &str = "semibold";
/// The named font family for names and numbers that line up (egui's monospace).
pub const MONO: &str = "mono";
/// The named font family of the outlined Material Symbols (see [`crate::icons`]).
pub const SYMBOLS: &str = "symbols";
/// The named font family of the filled Material Symbols, for an active or selected state.
pub const SYMBOLS_FILLED: &str = "symbols-filled";

/// The egui style of `theme`: the palette, Material shapes and spacing, and the type scale.
pub fn style(theme: Theme) -> egui::Style {
    let p = palette(theme);
    let mut style = egui::Style::default();
    let v = &mut style.visuals;
    *v = match theme {
        Theme::Light => egui::Visuals::light(),
        Theme::Dark => egui::Visuals::dark(),
    };
    // the glass frames draw panels over the ground in both themes
    v.panel_fill = p.surface;
    // popups, menus and windows need an opaque fill
    let t = Look::of(theme);
    v.window_fill = t.glass_on_ground;
    v.window_corner_radius = CornerRadius::same(28);
    if theme == Theme::Dark {
        v.window_stroke = Stroke::NONE;
        v.window_shadow = Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: Color32::from_black_alpha(120),
        };
        v.popup_shadow = Shadow {
            offset: [0, 4],
            blur: 12,
            spread: 0,
            color: Color32::from_black_alpha(100),
        };
    } else {
        // light glass shows its 1 px dark edge; the shadows are the look's, popups take the
        // panel's and windows the window's
        v.window_stroke = Stroke::new(1.0, t.edge);
        v.window_shadow = shadow(t.window_shadow);
        v.popup_shadow = shadow(t.panel_shadow);
    }
    v.menu_corner_radius = CornerRadius::same(4);
    v.faint_bg_color = p.container_low;
    v.extreme_bg_color = p.container_lowest;
    v.text_edit_bg_color = Some(p.container_lowest);
    v.code_bg_color = p.container;
    v.hyperlink_color = p.on_surface;
    v.warn_fg_color = p.warn;
    v.error_fg_color = p.error;
    v.weak_text_color = Some(p.on_surface_variant);
    v.selection.bg_fill = p.container_highest;
    v.selection.stroke = Stroke::new(1.0, p.on_surface);
    v.text_cursor.stroke = Stroke::new(2.0, p.on_surface);
    v.striped = false;
    v.indent_has_left_vline = false;

    let radius = CornerRadius::same(8);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.surface;
    w.noninteractive.weak_bg_fill = p.surface;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.outline_variant);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.on_surface);
    w.noninteractive.corner_radius = radius;
    let states = [
        (&mut w.inactive, p.container_high, p.outline),
        (&mut w.hovered, p.container_highest, p.on_surface_variant),
        (&mut w.active, p.container_highest, p.on_surface),
        (&mut w.open, p.container_highest, p.on_surface),
    ];
    for (state, fill, stroke) in states {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0, stroke);
        state.fg_stroke = Stroke::new(1.0, p.on_surface);
        state.corner_radius = radius;
        state.expansion = 0.0;
    }

    let s = &mut style.spacing;
    // dark: egui's resting handle is invisible over the glass; it shows in the text tone
    if theme == Theme::Dark {
        s.scroll = egui::style::ScrollStyle {
            foreground_color: true,
            dormant_handle_opacity: 0.45,
            active_handle_opacity: 0.7,
            interact_handle_opacity: 1.0,
            ..egui::style::ScrollStyle::floating()
        };
    }
    s.item_spacing = Vec2::new(8.0, 6.0);
    s.button_padding = Vec2::new(16.0, 6.0);
    s.interact_size = Vec2::new(40.0, 28.0);
    s.window_margin = Margin::same(24);
    s.menu_margin = Margin::same(8);
    s.combo_height = 300.0;

    style.text_styles = [
        (
            TextStyle::Small,
            FontId::new(12.0, FontFamily::Proportional),
        ),
        (TextStyle::Body, FontId::new(14.0, FontFamily::Proportional)),
        (
            TextStyle::Button,
            FontId::new(14.0, FontFamily::Name(MEDIUM.into())),
        ),
        (
            TextStyle::Heading,
            FontId::new(20.0, FontFamily::Name(MEDIUM.into())),
        ),
        (
            TextStyle::Monospace,
            FontId::new(13.0, FontFamily::Monospace),
        ),
    ]
    .into();
    style
}

/// The embedded fonts: Roboto Flex at 400, 500 and 600 (SIL OFL) and Material Symbols Rounded
/// outlined and filled (Apache 2.0), cut by `assets/fonts/cut.py`.
const EMBEDDED: [(&str, &[u8]); 5] = [
    (
        "roboto-flex-400",
        include_bytes!("../assets/fonts/RobotoFlex-Regular.ttf"),
    ),
    (
        "roboto-flex-500",
        include_bytes!("../assets/fonts/RobotoFlex-Medium.ttf"),
    ),
    (
        "roboto-flex-600",
        include_bytes!("../assets/fonts/RobotoFlex-SemiBold.ttf"),
    ),
    (
        "symbols-outlined",
        include_bytes!("../assets/fonts/MaterialSymbolsRounded-Outlined.ttf"),
    ),
    (
        "symbols-filled",
        include_bytes!("../assets/fonts/MaterialSymbolsRounded-Filled.ttf"),
    ),
];

/// Font definitions without system fonts: Roboto Flex leads every text family with egui's own
/// fonts behind it for the glyphs it lacks; the symbol families hold only their symbol font.
/// [`install_fonts`] adds the platform's faces after Roboto Flex where it finds them.
pub fn fonts() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    for (name, bytes) in EMBEDDED {
        fonts
            .font_data
            .insert(name.into(), egui::FontData::from_static(bytes).into());
    }
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    let led_by = |first: &str| {
        std::iter::once(first.to_string())
            .chain(fallback.iter().cloned())
            .collect::<Vec<_>>()
    };
    let regular = led_by("roboto-flex-400");
    fonts
        .families
        .insert(FontFamily::Proportional, regular.clone());
    for (family, list) in [
        (REGULAR, regular),
        (MEDIUM, led_by("roboto-flex-500")),
        (SEMIBOLD, led_by("roboto-flex-600")),
        (MONO, fonts.families[&FontFamily::Monospace].clone()),
        (SYMBOLS, vec!["symbols-outlined".into()]),
        (SYMBOLS_FILLED, vec!["symbols-filled".into()]),
    ] {
        fonts.families.insert(FontFamily::Name(family.into()), list);
    }
    fonts
}

/// Gives `ctx` the fonts the styles need (with the platform's faces as fallbacks when
/// `system_fonts`).
/// They apply from the next pass, so [`install_style`] follows once a pass has run.
pub fn install_fonts(ctx: &egui::Context, system_fonts: bool) {
    let mut fonts = fonts();
    if system_fonts {
        add_system_fonts(&mut fonts);
    }
    ctx.set_fonts(fonts);
}

/// Applies both themes' styles to `ctx` and follows `preference`; the fonts from
/// [`install_fonts`] must be active.
pub fn install_style(ctx: &egui::Context, preference: ThemePreference) {
    ctx.set_style_of(Theme::Light, style(Theme::Light));
    ctx.set_style_of(Theme::Dark, style(Theme::Dark));
    ctx.set_theme(preference);
}

/// Puts the platform's faces right after Roboto Flex, in front of egui's own fonts, as fallbacks
/// for what Roboto Flex lacks: the UI face (regular for text, its heavier face for titles and
/// emphasis) and a Japanese face for game text, which the monospace families get too.
fn add_system_fonts(fonts: &mut egui::FontDefinitions) {
    use fontique::{
        Attributes, Collection, CollectionOptions, FontStyle, FontWeight, FontWidth, GenericFamily,
        QueryFamily, QueryStatus, Script, SourceCache,
    };
    let mut collection = Collection::new(CollectionOptions {
        shared: false,
        system_fonts: true,
    });
    let mut cache = SourceCache::default();
    // the families the platform falls back to for Japanese (kana and kanji)
    let japanese: Vec<QueryFamily<'static>> = collection
        .fallback_families((Script::from_bytes(*b"Hira"), "ja"))
        .map(QueryFamily::Id)
        .collect();
    let mut find = |families: &[QueryFamily<'_>], weight: FontWeight| {
        let mut query = collection.query(&mut cache);
        query.set_families(families.iter().copied());
        query.set_attributes(Attributes::new(
            FontWidth::NORMAL,
            FontStyle::Normal,
            weight,
        ));
        let mut found = None;
        query.matches_with(|font| {
            found = Some(font.clone());
            QueryStatus::Stop
        });
        found
    };
    // a variable font answers every weight with one face egui draws at its default weight, so
    // the faces come from the first family with a real heavier face (the UI family first)
    let families: Vec<(
        Option<fontique::QueryFont>,
        [Option<fontique::QueryFont>; 3],
    )> = [GenericFamily::SystemUi, GenericFamily::SansSerif]
        .into_iter()
        .map(|family| {
            let family = [QueryFamily::Generic(family)];
            (
                find(&family, FontWeight::NORMAL),
                [FontWeight::MEDIUM, FontWeight::SEMI_BOLD, FontWeight::BOLD]
                    .map(|weight| find(&family, weight)),
            )
        })
        .collect();
    let japanese = find(&japanese, FontWeight::NORMAL);
    // fonts are told apart by their file and index, without copying them
    let key = |font: &fontique::QueryFont| (font.blob.id(), font.index);
    let keys: Vec<_> = families
        .iter()
        .map(|(regular, heavier)| {
            (
                regular.as_ref().map(key),
                heavier.each_ref().map(|font| font.as_ref().map(key)),
            )
        })
        .collect();
    let all: Vec<&fontique::QueryFont> = families
        .iter()
        .flat_map(|(regular, heavier)| regular.iter().chain(heavier.iter().flatten()))
        .collect();
    let face = |wanted| {
        all.iter()
            .find(|font| key(font) == wanted)
            .map(|f| (*f).clone())
    };
    let (regular, heavier) = match pick_faces(&keys) {
        Some((regular, heavier)) => (face(regular), heavier.and_then(face)),
        None => (None, None),
    };
    // the Japanese face only where it adds a face the UI faces are not already
    let japanese = japanese.filter(|j| {
        [&regular, &heavier]
            .into_iter()
            .flatten()
            .all(|f| key(f) != key(j))
    });
    let named = |name: &str| FontFamily::Name(name.into());
    let text = [FontFamily::Proportional, named(REGULAR)];
    let titles = [named(MEDIUM), named(SEMIBOLD)];
    let mono = [FontFamily::Monospace, named(MONO)];
    // without a heavier face, titles fall back to the text face rather than egui's bundled one
    let regular_families: Vec<FontFamily> = if heavier.is_some() {
        text.to_vec()
    } else {
        text.iter().chain(&titles).cloned().collect()
    };
    let everything: Vec<FontFamily> = text.iter().chain(&titles).chain(&mono).cloned().collect();
    // in this order, each right after the families' lead font and the faces added before it
    let mut added: Vec<(FontFamily, usize)> = Vec::new();
    for (name, font, families) in [
        ("system-ui", regular, regular_families),
        ("system-ui-medium", heavier, titles.to_vec()),
        ("system-japanese", japanese, everything),
    ] {
        let Some(font) = font else { continue };
        let mut data = egui::FontData::from_owned(font.blob.as_ref().to_vec());
        data.index = font.index;
        fonts.font_data.insert(name.into(), data.into());
        for family in families {
            let Some(list) = fonts.families.get_mut(&family) else {
                continue;
            };
            let at = match added.iter_mut().find(|(f, _)| *f == family) {
                Some((_, n)) => {
                    *n += 1;
                    *n
                }
                None => {
                    added.push((family.clone(), 1));
                    1
                }
            };
            list.insert(at, name.into());
        }
    }
}

/// The text and title faces from `families` (each a regular face and its medium, semibold and bold
/// answers): the first family with a heavier face that differs from its regular, else the first
/// family's regular alone.
pub fn pick_faces<K: PartialEq + Clone>(
    families: &[(Option<K>, [Option<K>; 3])],
) -> Option<(K, Option<K>)> {
    for (regular, heavier) in families {
        let Some(regular) = regular else { continue };
        if let Some(heavier) = heavier_face(Some(regular), heavier.iter().cloned()) {
            return Some((regular.clone(), Some(heavier)));
        }
    }
    families
        .iter()
        .find_map(|(regular, _)| regular.clone())
        .map(|regular| (regular, None))
}

/// The face for titles and buttons: the first of `candidates` (medium, then heavier weights)
/// that is not the text face, since a family without a medium cut answers it with its regular.
/// `None` keeps the text face, which then carries titles by size alone.
pub fn heavier_face<K: PartialEq>(
    regular: Option<&K>,
    candidates: impl IntoIterator<Item = Option<K>>,
) -> Option<K> {
    candidates
        .into_iter()
        .flatten()
        .find(|candidate| Some(candidate) != regular)
}

/// The remembered appearance: the theme choice and the seed colour (an index into
/// [`crate::scheme::SEEDS`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preference {
    pub theme: ThemePreference,
    pub seed: usize,
}

/// Reads the remembered appearance from `file`: the theme on the first line, the seed's name on
/// the second. An unreadable theme means "follow the system", a missing or unknown seed Lime.
pub fn load_preference(file: &Path) -> Preference {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let mut lines = text.lines().map(str::trim);
    let theme = match lines.next() {
        Some("light") => ThemePreference::Light,
        Some("dark") => ThemePreference::Dark,
        _ => ThemePreference::System,
    };
    let seed = lines
        .next()
        .and_then(|name| {
            crate::scheme::SEEDS
                .iter()
                .position(|(n, _)| n.eq_ignore_ascii_case(name))
        })
        .unwrap_or(0);
    Preference { theme, seed }
}

/// Remembers `preference` and the seed (an index into [`crate::scheme::SEEDS`]) in `file`,
/// creating its folder.
pub fn save_preference(
    file: &Path,
    preference: ThemePreference,
    seed: usize,
) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = match preference {
        ThemePreference::Light => "light",
        ThemePreference::Dark => "dark",
        ThemePreference::System => "system",
    };
    let (name, _) = crate::scheme::SEEDS[seed.min(crate::scheme::SEEDS.len() - 1)];
    std::fs::write(file, format!("{text}\n{}\n", name.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(c: Color32) -> f64 {
        let channel = |v: u8| {
            let v = f64::from(v) / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
    }

    fn contrast(a: Color32, b: Color32) -> f64 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// The looks' tones lean at most slightly cool.
    fn grey(c: Color32) -> bool {
        c.r().abs_diff(c.b()).max(c.g().abs_diff(c.b())) <= 12
    }

    /// A translucent (premultiplied) veil composited over an opaque colour.
    fn veil_over(veil: Color32, under: Color32) -> Color32 {
        let k = 1.0 - f32::from(veil.a()) / 255.0;
        let mix = |v: u8, u: u8| (f32::from(v) + f32::from(u) * k).round().min(255.0) as u8;
        Color32::from_rgb(
            mix(veil.r(), under.r()),
            mix(veil.g(), under.g()),
            mix(veil.b(), under.b()),
        )
    }

    const THEMES: [Theme; 2] = [Theme::Light, Theme::Dark];

    #[test]
    fn palettes_report_their_theme() {
        for theme in THEMES {
            assert_eq!(palette(theme).theme, theme);
        }
    }

    /// Whether a line `over` a wider line `under` (if any) reads at 3:1 on `bg`.
    fn line_reads(over: Color32, under: Option<Color32>, bg: Color32) -> f64 {
        under.map_or(contrast(over, bg), |u| {
            contrast(over, bg).max(contrast(u, bg))
        })
    }

    #[test]
    fn overlay_colours_read_in_both_themes() {
        for theme in THEMES {
            let p = palette(theme);
            let t = Look::of(theme);
            let panel = veil_over(t.glass, t.ground);
            let window = veil_over(t.window_glass, t.ground);
            // the glasses, and the plot wells and cards laid on them
            let mut under = vec![panel, window];
            for base in [panel, window] {
                under.push(veil_over(p.container_lowest, base));
                under.push(veil_over(p.container_low, base));
            }
            let m = p.mark_colours();
            // the waveform's loop region, under the playhead, trim and loop lines
            let looped: Vec<_> = under
                .iter()
                .map(|bg| veil_over(p.audio_tag.gamma_multiply(0.55), *bg))
                .collect();
            // the spectrum, under the pointer line: its quiet and loud ends
            let spectrum: Vec<_> = p
                .spectrum_ramp()
                .iter()
                .flat_map(|c| [veil_over(*c, panel), veil_over(*c, window)])
                .collect();
            let mut marks: Vec<(&str, Color32, Option<Color32>, Vec<Color32>)> = vec![
                ("playhead", m.playhead, None, [&under[..], &looped].concat()),
                ("loop", m.loop_edge, None, [&under[..], &looped].concat()),
                ("focus", m.focus, None, under.clone()),
                (
                    "pointer",
                    m.pointer,
                    Some(m.pointer_under),
                    [&under[..], &spectrum].concat(),
                ),
                ("keys", m.keys, None, under.clone()),
                ("frame", m.frame, None, under.clone()),
                ("zero", m.zero, None, under.clone()),
                (
                    "selection",
                    m.selection,
                    Some(m.selection_under),
                    // over a layout picture: its black, white and checker backgrounds
                    [
                        &[Color32::BLACK, Color32::WHITE][..],
                        &p.checker.map(|c| veil_over(c, window)),
                    ]
                    .concat(),
                ),
            ];
            marks.extend(m.curves.iter().map(|c| ("curve", *c, None, under.clone())));
            for (name, mark, below, bgs) in marks {
                for bg in bgs {
                    let c = line_reads(mark, below, bg);
                    assert!(c >= 3.0, "{theme:?} {name} {mark:?} on {bg:?}: {c:.2}");
                }
            }
            // text chips and the labels on plots: text, so 4.5:1
            for (name, ink) in [("chip", p.on_surface), ("muted chip", p.on_surface_variant)] {
                for bg in &under {
                    let c = contrast(ink, *bg);
                    assert!(c >= 4.5, "{theme:?} {name} on {bg:?}: {c:.2}");
                }
            }
        }
    }

    #[test]
    fn mark_colours_keep_the_dark_colours() {
        let m = palette(Theme::Dark).mark_colours();
        let d = Look::DARK;
        assert_eq!(m.playhead, d.text);
        assert_eq!(m.loop_edge, Color32::from_rgb(0xEA, 0xDD, 0xFF));
        assert_eq!(m.focus, d.action);
        assert_eq!(
            (m.pointer, m.pointer_under),
            (Color32::WHITE, Color32::BLACK)
        );
        assert_eq!(m.keys, d.muted);
        assert_eq!(m.selection, d.action);
        assert_eq!(m.frame, d.ok);
        assert_eq!(m.zero, super::grey(0x91));
        assert_eq!(m.curves, [d.text, d.action, d.muted]);
    }

    #[test]
    fn the_light_pointer_is_white_over_black() {
        let m = palette(Theme::Light).mark_colours();
        assert_eq!(
            (m.pointer, m.pointer_under),
            (Color32::WHITE, Color32::BLACK)
        );
        assert_eq!(m.selection_under, Color32::WHITE);
    }

    #[test]
    fn input_selection_reads_on_the_well() {
        assert_eq!(
            input_selection(Theme::Dark),
            style(Theme::Dark).visuals.selection
        );
        let l = &Look::LIGHT;
        let s = input_selection(Theme::Light);
        assert_eq!(s.bg_fill.a(), 255);
        let worst = crate::look::worst_case::under_glass(Theme::Light);
        for under in [l.glass_on_ground, worst] {
            let well = veil_over(l.well, under);
            let ratio = contrast(s.bg_fill, well);
            assert!(ratio >= 3.0, "selection on the well {well:?} is {ratio:.2}");
        }
        let ratio = contrast(s.stroke.color, s.bg_fill);
        assert!(ratio >= 4.5, "selected text is {ratio:.2}");
    }

    #[test]
    fn text_meets_aa_on_every_surface() {
        for theme in THEMES {
            let p = palette(theme);
            let surfaces = [
                p.surface,
                p.container_lowest,
                p.container_low,
                p.container,
                p.container_high,
                p.container_highest,
            ];
            let texts = [p.on_surface, p.on_surface_variant, p.error, p.warn, p.ok];
            // a translucent veil is measured over the worst case: the ground pixel closest to
            // the text (lightest in dark, darkest in light) under the glass; a transparent
            // surface is that glass itself
            let under = crate::look::worst_case::under_glass(theme);
            let over = |surface: Color32| match surface.a() {
                255 => surface,
                0 => under,
                _ => veil_over(surface, under),
            };
            for surface in surfaces {
                let surface = over(surface);
                for text in texts {
                    let ratio = contrast(text, surface);
                    assert!(
                        ratio >= 4.5,
                        "{theme:?}: {text:?} on {surface:?} is {ratio:.2}"
                    );
                }
                let ratio = contrast(p.outline, surface);
                assert!(
                    ratio >= 3.0,
                    "{theme:?}: outline on {surface:?} is {ratio:.2}"
                );
            }
            // the selected row and segment are filled with primary: a state that must show
            for surface in [p.surface, p.container_low] {
                let ratio = contrast(p.primary, over(surface));
                assert!(
                    ratio >= 3.0,
                    "{theme:?}: selection on {surface:?} is {ratio:.2}"
                );
            }
            let ratio = contrast(p.on_primary, p.primary);
            assert!(ratio >= 4.5, "{theme:?}: on-primary is {ratio:.2}");
        }
    }

    #[test]
    fn nothing_but_status_has_a_hue() {
        for theme in THEMES {
            let p = palette(theme);
            for c in [
                p.surface,
                p.container_lowest,
                p.container_low,
                p.container,
                p.container_high,
                p.container_highest,
                p.on_surface,
                p.on_surface_variant,
                p.outline,
                p.outline_variant,
                p.primary,
                p.on_primary,
            ] {
                assert!(grey(c), "{theme:?}: {c:?} has a hue");
            }
            let v = style(theme).visuals;
            assert_eq!(v.dark_mode, theme == Theme::Dark);
            let w = &v.widgets;
            for c in [
                v.panel_fill,
                v.window_fill,
                v.extreme_bg_color,
                v.faint_bg_color,
                v.code_bg_color,
                v.hyperlink_color,
                v.selection.bg_fill,
                v.selection.stroke.color,
                w.noninteractive.fg_stroke.color,
                w.inactive.weak_bg_fill,
                w.inactive.bg_fill,
                w.hovered.weak_bg_fill,
                w.active.weak_bg_fill,
                w.open.weak_bg_fill,
            ] {
                assert!(grey(c), "{theme:?}: style colour {c:?} has a hue");
            }
            assert_eq!(v.error_fg_color, p.error);
            assert_eq!(v.warn_fg_color, p.warn);
        }
    }

    /// The palette roles that come straight from the look's tokens.
    fn assert_maps_the_tokens(theme: Theme) {
        let p = palette(theme);
        let t = Look::of(theme);
        assert_eq!(p.surface, Color32::TRANSPARENT);
        assert_eq!(p.container_low, t.glass);
        assert_eq!(p.on_surface, t.text);
        assert_eq!(p.on_surface_variant, t.muted);
        assert_eq!(p.primary, t.action);
        assert_eq!(p.on_primary, t.on_action);
        assert_eq!(p.ok, t.ok);
        assert_eq!(p.warn, t.warn);
        assert_eq!(p.outline_variant, t.edge);
        assert_eq!(p.container, t.raised);
        let v = style(theme).visuals;
        assert_eq!(v.window_fill, t.glass_on_ground);
        assert_eq!(v.override_text_color, None);
    }

    #[test]
    fn dark_palette_comes_from_the_look() {
        assert_maps_the_tokens(Theme::Dark);
        let v = style(Theme::Dark).visuals;
        assert_eq!(v.panel_fill, Color32::TRANSPARENT);
        assert_eq!(v.selection.bg_fill, Color32::from_white_alpha(28));
    }

    #[test]
    fn light_palette_maps_the_tokens() {
        assert_maps_the_tokens(Theme::Light);
        let p = palette(Theme::Light);
        let l = &Look::LIGHT;
        assert_eq!(p.container_lowest, l.well);
        assert_eq!(p.container_high, l.quiet);
        assert_eq!(p.container_highest, l.selected);
        // the steps rise as white veils, each denser than the one below
        let steps = [p.container, p.container_high, p.container_highest];
        for step in steps {
            let [r, g, b, a] = step.to_array();
            assert!(r == a && g == a && b == a, "{step:?} is not a white veil");
        }
        assert!(steps.windows(2).all(|w| w[0].a() < w[1].a()));
        let v = style(Theme::Light).visuals;
        assert_eq!(v.selection.bg_fill, l.selected);
        assert_eq!(v.text_edit_bg_color, Some(l.well));
        let tags = [
            (p.text_tag, p.on_text_tag),
            (p.texture_tag, p.on_texture_tag),
            (p.audio_tag, p.on_audio_tag),
            (p.model_tag, p.on_model_tag),
        ];
        let rgb = |c: Color32| u32::from_be_bytes([0, c.r(), c.g(), c.b()]);
        assert_eq!(
            tags.map(|(fill, text)| (rgb(fill), rgb(text))),
            [
                (0xDCE4F2, 0x24406E),
                (0xF0E3D2, 0x6A4318),
                (0xE6DEF4, 0x4A2F78),
                (0xD9EDDE, 0x235232),
            ]
        );
    }

    /// The scroll bar's handle as it rests (not hovered), in `style`.
    fn resting_handle(style: &egui::Style) -> Color32 {
        let scroll = &style.spacing.scroll;
        let w = &style.visuals.widgets.inactive;
        let colour = if scroll.foreground_color {
            w.fg_stroke.color
        } else {
            w.bg_fill
        };
        colour.gamma_multiply(if scroll.floating {
            scroll.dormant_handle_opacity
        } else {
            1.0
        })
    }

    #[test]
    fn dark_scroll_bars_show_over_the_glass() {
        let st = style(Theme::Dark);
        let under = crate::look::worst_case::under_glass(Theme::Dark);
        for glass in [
            Look::DARK.glass_on_ground,
            veil_over(Look::DARK.glass, under),
        ] {
            let handle = veil_over(resting_handle(&st), glass);
            let ratio = contrast(handle, glass);
            assert!(ratio >= 3.0, "handle on {glass:?} is {ratio:.2}");
        }
        // light keeps egui's scroll bars
        assert_eq!(
            style(Theme::Light).spacing.scroll,
            egui::style::ScrollStyle::default()
        );
    }

    #[test]
    fn dark_popups_menus_and_windows_are_opaque() {
        let st = style(Theme::Dark);
        for (name, frame) in [
            ("popup", egui::Frame::popup(&st)),
            ("menu", egui::Frame::menu(&st)),
            ("window", egui::Frame::window(&st)),
        ] {
            assert_eq!(frame.fill.a(), 255, "{name} is see-through");
        }
    }

    #[test]
    fn popups_and_menus_use_light_glass() {
        let st = style(Theme::Light);
        let l = &Look::LIGHT;
        assert_eq!(st.visuals.panel_fill, Color32::TRANSPARENT);
        for (name, frame, shadow) in [
            ("popup", egui::Frame::popup(&st), l.panel_shadow),
            ("menu", egui::Frame::menu(&st), l.panel_shadow),
            ("window", egui::Frame::window(&st), l.window_shadow),
        ] {
            assert_eq!(frame.fill, l.glass_on_ground, "{name} fill");
            assert_eq!(frame.stroke, Stroke::new(1.0, l.edge), "{name} edge");
            assert_eq!(frame.shadow, super::shadow(shadow), "{name} shadow");
        }
        let v = &st.visuals;
        assert_eq!(v.selection.bg_fill, l.selected);
        assert_eq!(v.selection.stroke.color, l.text);
        assert_eq!(v.widgets.inactive.bg_fill, l.quiet);
        assert_eq!(v.extreme_bg_color, l.well);
    }

    #[test]
    fn titles_take_the_first_face_heavier_than_the_text() {
        let regular = (1, 0);
        // a family without a medium cut answers 500 with its regular face
        assert_eq!(
            heavier_face(Some(&regular), [Some((1, 0)), Some((2, 0))]),
            Some((2, 0))
        );
        assert_eq!(
            heavier_face(Some(&regular), [Some((3, 0)), Some((2, 0))]),
            Some((3, 0))
        );
        assert_eq!(heavier_face(Some(&regular), [Some((1, 0)), None]), None);
        assert_eq!(heavier_face(None, [None, Some((2, 0))]), Some((2, 0)));
    }

    #[test]
    fn faces_come_from_a_family_with_a_real_medium() {
        // a variable family answers every weight with the same face
        let variable = (Some(1), [Some(1), Some(1), Some(1)]);
        let static_faces = (Some(2), [Some(3), Some(4), None]);
        assert_eq!(pick_faces(&[variable, static_faces]), Some((2, Some(3))));
        assert_eq!(pick_faces(&[variable]), Some((1, None)));
        assert_eq!(pick_faces::<u8>(&[(None, [None, None, None])]), None);
    }

    /// A context with the fonts from [`install_fonts`] active.
    fn fonts_context(system_fonts: bool) -> egui::Context {
        let ctx = egui::Context::default();
        install_fonts(&ctx, system_fonts);
        let mut out = ctx.run_ui(Default::default(), |_| {});
        out.textures_delta.clear();
        ctx
    }

    /// Every family text is set in.
    fn text_families() -> Vec<FontFamily> {
        let mut families = vec![FontFamily::Proportional, FontFamily::Monospace];
        families.extend([REGULAR, MEDIUM, SEMIBOLD, MONO].map(|n| FontFamily::Name(n.into())));
        families
    }

    #[test]
    fn fonts_are_embedded() {
        let fonts = fonts();
        for name in [
            "roboto-flex-400",
            "roboto-flex-500",
            "roboto-flex-600",
            "symbols-outlined",
            "symbols-filled",
        ] {
            let data = fonts
                .font_data
                .get(name)
                .unwrap_or_else(|| panic!("{name}"));
            let font: &[u8] = (*data.font).as_ref();
            // a static TrueType font: the sfnt version, and no variation axes left
            assert_eq!(font[..4], [0, 1, 0, 0], "{name}");
            let tables = u16::from_be_bytes([font[4], font[5]]) as usize;
            let tags: Vec<&[u8]> = (0..tables).map(|i| &font[12 + 16 * i..][..4]).collect();
            assert!(tags.contains(&&b"glyf"[..]), "{name}");
            assert!(!tags.contains(&&b"fvar"[..]), "{name}");
        }
        let first = |family: FontFamily| fonts.families[&family][0].clone();
        assert_eq!(first(FontFamily::Proportional), "roboto-flex-400");
        assert_eq!(first(FontFamily::Name(REGULAR.into())), "roboto-flex-400");
        assert_eq!(first(FontFamily::Name(MEDIUM.into())), "roboto-flex-500");
        assert_eq!(first(FontFamily::Name(SEMIBOLD.into())), "roboto-flex-600");
        assert_eq!(
            fonts.families[&FontFamily::Name(MONO.into())],
            fonts.families[&FontFamily::Monospace]
        );
        // the symbol families hold their own font alone, so a missing symbol shows as missing
        assert_eq!(
            fonts.families[&FontFamily::Name(SYMBOLS.into())],
            ["symbols-outlined"]
        );
        assert_eq!(
            fonts.families[&FontFamily::Name(SYMBOLS_FILLED.into())],
            ["symbols-filled"]
        );
        // the outlined and filled cuts differ
        let bytes = |name: &str| (*fonts.font_data[name].font).as_ref().to_vec();
        assert_ne!(bytes("symbols-outlined"), bytes("symbols-filled"));
    }

    /// Whether the platform has a font fontique falls back to for Japanese.
    fn has_japanese_fallback() -> bool {
        let mut collection = fontique::Collection::new(fontique::CollectionOptions {
            shared: false,
            system_fonts: true,
        });
        collection
            .fallback_families((fontique::Script::from_bytes(*b"Hira"), "ja"))
            .next()
            .is_some()
    }

    #[test]
    fn japanese_and_accented_text_render() {
        // accented Latin, Greek and Cyrillic come with the embedded fonts alone
        let ctx = fonts_context(false);
        for family in text_families() {
            let font = FontId::new(14.0, family.clone());
            for sample in ["Ünïcödé àéîõü ÄÖÜß ñç", "Ωμέγα", "Кириллица"]
            {
                assert!(
                    ctx.fonts_mut(|f| f.has_glyphs(&font, sample)),
                    "{family:?}: {sample}"
                );
            }
        }
        // Japanese game text comes through the system fallback, which needs a CJK font
        if !has_japanese_fallback() {
            eprintln!("no Japanese system font: the Japanese half is skipped");
            return;
        }
        let ctx = fonts_context(true);
        for family in text_families() {
            let font = FontId::new(14.0, family.clone());
            for sample in ["あいうえお", "カタカナ", "漢字の村", "ＡＢＣ　！？"]
            {
                assert!(
                    ctx.fonts_mut(|f| f.has_glyphs(&font, sample)),
                    "{family:?}: {sample}"
                );
            }
        }
    }

    #[test]
    fn the_theme_choice_is_remembered() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sub").join("gui-theme");
        assert_eq!(load_preference(&file).theme, ThemePreference::System);
        for choice in [
            ThemePreference::Dark,
            ThemePreference::Light,
            ThemePreference::System,
        ] {
            save_preference(&file, choice, 0).unwrap();
            assert_eq!(load_preference(&file).theme, choice);
        }
        std::fs::write(&file, "purple").unwrap();
        assert_eq!(load_preference(&file).theme, ThemePreference::System);
    }

    #[test]
    fn seed_is_remembered() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("gui-theme");
        // nothing saved: the system's theme and Lime
        assert_eq!(
            load_preference(&file),
            Preference {
                theme: ThemePreference::System,
                seed: 0
            }
        );
        for seed in 0..crate::scheme::SEEDS.len() {
            save_preference(&file, ThemePreference::Dark, seed).unwrap();
            assert_eq!(
                load_preference(&file),
                Preference {
                    theme: ThemePreference::Dark,
                    seed
                }
            );
        }
        // the seed is kept by name, on the line after the theme
        save_preference(&file, ThemePreference::Light, 2).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "light\nlemon\n");
        // a file from before the seed setting still loads, with Lime
        std::fs::write(&file, "dark\n").unwrap();
        assert_eq!(
            load_preference(&file),
            Preference {
                theme: ThemePreference::Dark,
                seed: 0
            }
        );
        // an unknown seed falls back to Lime and keeps the theme
        std::fs::write(&file, "light\nmauve\n").unwrap();
        assert_eq!(
            load_preference(&file),
            Preference {
                theme: ThemePreference::Light,
                seed: 0
            }
        );
    }
}
