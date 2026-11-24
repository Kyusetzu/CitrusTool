//! The GUI's look: Material You (Material 3 with a scheme from a seed colour) in light and dark.
//! [`crate::look`] holds the tokens; this module builds egui's style from them, installs the
//! fonts and remembers the theme and seed.

use std::path::Path;

use crate::look::{self, Tokens};
use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, Shadow, Stroke, TextStyle, Theme,
    ThemePreference, Vec2,
};

/// The colour roles the views read, by their old names. An adapter, removed in Task 8: every
/// field is a Material 3 role of the seed and theme (see [`palette`]).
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
    /// The fill of the one primary action per view.
    pub primary: Color32,
    pub on_primary: Color32,
    pub error: Color32,
    pub warn: Color32,
    pub ok: Color32,
    /// The tag of a file CitrusTool can edit as text: the primary container.
    pub text_tag: Color32,
    pub on_text_tag: Color32,
    /// The tag of a file CitrusTool can edit as textures: the tertiary container.
    pub texture_tag: Color32,
    pub on_texture_tag: Color32,
    /// The tag of a file CitrusTool can edit as audio: the audio container (seed hue + 180).
    pub audio_tag: Color32,
    pub on_audio_tag: Color32,
    /// The tag of a model: the model container (seed hue + 270).
    pub model_tag: Color32,
    pub on_model_tag: Color32,
}

const fn grey(v: u8) -> Color32 {
    Color32::from_rgb(v, v, v)
}

/// The palette of `tokens`.
pub fn palette_of(t: &Tokens) -> Palette {
    let r = &t.roles;
    Palette {
        theme: t.theme,
        surface: r.surface,
        container_lowest: r.surface_container_lowest,
        container_low: r.surface_container_low,
        container: r.surface_container,
        container_high: r.surface_container_high,
        container_highest: r.surface_container_highest,
        // Task 6: the checkerboard greys move onto the roles (picture backgrounds on N6)
        checker: match t.theme {
            Theme::Light => [grey(0xFF), grey(0xCC)],
            Theme::Dark => [grey(0x3A), grey(0x4A)],
        },
        on_surface: r.on_surface,
        on_surface_variant: r.on_surface_variant,
        outline: r.outline,
        outline_variant: r.outline_variant,
        primary: r.primary,
        on_primary: r.on_primary,
        error: r.error,
        warn: r.warning,
        ok: r.success,
        text_tag: r.primary_container,
        on_text_tag: r.on_primary_container,
        texture_tag: r.tertiary_container,
        on_texture_tag: r.on_tertiary_container,
        audio_tag: r.audio_container,
        on_audio_tag: r.on_audio_container,
        model_tag: r.model_container,
        on_model_tag: r.on_model_container,
    }
}

/// The palette of `seed` in `theme`.
pub fn palette(seed: Color32, theme: Theme) -> Palette {
    palette_of(&look::tokens(seed, theme))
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

/// The Material 3 shadow of menus and popups (elevation 2).
pub const MENU_SHADOW: Shadow = Shadow {
    offset: [0, 2],
    blur: 6,
    spread: 2,
    color: Color32::from_rgba_premultiplied(0, 0, 0, 38),
};

/// The Material 3 shadow of dialogs and sheets (elevation 3).
pub const DIALOG_SHADOW: Shadow = Shadow {
    offset: [0, 4],
    blur: 8,
    spread: 3,
    color: Color32::from_rgba_premultiplied(0, 0, 0, 38),
};

/// The text selection inside inputs: primary under on-primary text. The style's selection (the
/// secondary container) is too close in tone to the input's surface container highest to show.
pub fn input_selection(t: &Tokens) -> egui::style::Selection {
    egui::style::Selection {
        bg_fill: t.roles.primary,
        stroke: Stroke::new(1.0, t.roles.on_primary),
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

/// The room a scroll bar takes at its widest; a list leaves it free beside its rows.
pub const SCROLL_GUTTER: f32 = 10.0;

/// The egui style of `seed` in `theme`: the roles, Material 3 shapes and the type scale.
pub fn style(seed: Color32, theme: Theme) -> egui::Style {
    let t = look::tokens(seed, theme);
    let r = &t.roles;
    let p = palette_of(&t);
    let mut style = egui::Style::default();
    let v = &mut style.visuals;
    *v = match theme {
        Theme::Light => egui::Visuals::light(),
        Theme::Dark => egui::Visuals::dark(),
    };
    v.panel_fill = r.surface;
    v.window_fill = r.surface_container_high;
    v.window_corner_radius = CornerRadius::same(t.radius.dialog);
    v.window_stroke = Stroke::NONE;
    v.window_shadow = DIALOG_SHADOW;
    v.popup_shadow = MENU_SHADOW;
    v.menu_corner_radius = CornerRadius::same(t.radius.menu);
    v.faint_bg_color = r.surface_container_low;
    v.extreme_bg_color = r.surface_container_highest;
    v.text_edit_bg_color = Some(r.surface_container_highest);
    v.code_bg_color = r.surface_container;
    v.hyperlink_color = r.primary;
    v.warn_fg_color = r.warning;
    v.error_fg_color = r.error;
    v.weak_text_color = Some(r.on_surface_variant);
    v.selection.bg_fill = r.secondary_container;
    v.selection.stroke = Stroke::new(1.0, r.on_secondary_container);
    v.text_cursor.stroke = Stroke::new(2.0, r.primary);
    v.striped = false;
    v.indent_has_left_vline = false;

    let radius = CornerRadius::same(t.radius.chip);
    let w = &mut v.widgets;
    // static parts draw no fill of their own: they sit on their pane's container
    w.noninteractive.bg_fill = Color32::TRANSPARENT;
    w.noninteractive.weak_bg_fill = Color32::TRANSPARENT;
    w.noninteractive.bg_stroke = Stroke::new(1.0, r.outline_variant);
    w.noninteractive.fg_stroke = Stroke::new(1.0, r.on_surface);
    w.noninteractive.corner_radius = radius;
    let states = [
        (&mut w.inactive, p.container_high, r.outline),
        (&mut w.hovered, p.container_highest, r.on_surface_variant),
        (&mut w.active, p.container_highest, r.on_surface),
        (&mut w.open, p.container_highest, r.on_surface),
    ];
    for (state, fill, stroke) in states {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0, stroke);
        state.fg_stroke = Stroke::new(1.0, r.on_surface);
        state.corner_radius = radius;
        state.expansion = 0.0;
    }

    let s = &mut style.spacing;
    // the resting scroll handle shows in the text tone, over any container
    s.scroll = egui::style::ScrollStyle {
        foreground_color: true,
        bar_width: SCROLL_GUTTER,
        dormant_handle_opacity: 0.5,
        active_handle_opacity: 0.7,
        interact_handle_opacity: 1.0,
        ..egui::style::ScrollStyle::floating()
    };
    s.item_spacing = Vec2::new(8.0, 6.0);
    s.button_padding = Vec2::new(16.0, 6.0);
    s.interact_size = Vec2::new(40.0, 28.0);
    s.window_margin = Margin::same(24);
    s.menu_margin = Margin::same(8);
    s.combo_height = 300.0;

    let ts = &t.type_scale;
    style.text_styles = [
        (TextStyle::Small, ts.body_small.font()),
        (TextStyle::Body, ts.body_medium.font()),
        (TextStyle::Button, ts.label_large.font()),
        (TextStyle::Heading, ts.title_large.font()),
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
/// They apply from the next pass, so [`apply`] follows once a pass has run.
pub fn install_fonts(ctx: &egui::Context, system_fonts: bool) {
    let mut fonts = fonts();
    if system_fonts {
        add_system_fonts(&mut fonts);
    }
    ctx.set_fonts(fonts);
}

/// Restyles `ctx` for `seed`: both themes' styles at once, so a system theme change keeps it,
/// and the seed kept for the views ([`look::seed`]). The theme choice stays as it is.
pub fn restyle(ctx: &egui::Context, seed: Color32) {
    look::remember_seed(ctx, seed);
    ctx.set_style_of(Theme::Light, style(seed, Theme::Light));
    ctx.set_style_of(Theme::Dark, style(seed, Theme::Dark));
}

/// Applies `seed` and follows `preference`; the fonts from [`install_fonts`] must be active.
pub fn apply(ctx: &egui::Context, seed: Color32, preference: ThemePreference) {
    restyle(ctx, seed);
    ctx.set_theme(preference);
}

/// [`apply`] with the default seed, for the tests' harnesses.
#[cfg(test)]
pub fn install_style(ctx: &egui::Context, preference: ThemePreference) {
    apply(ctx, look::DEFAULT_SEED, preference);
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

    /// Every seed in both themes, with its name.
    fn every_scheme() -> impl Iterator<Item = (&'static str, Color32, Theme)> {
        crate::scheme::SEEDS
            .into_iter()
            .flat_map(|(name, seed)| THEMES.map(|theme| (name, seed, theme)))
    }

    /// The surface and its five containers in `p`: what text and marks are drawn on.
    fn surfaces(p: &Palette) -> [Color32; 6] {
        [
            p.surface,
            p.container_lowest,
            p.container_low,
            p.container,
            p.container_high,
            p.container_highest,
        ]
    }

    #[test]
    fn palettes_report_their_theme() {
        for (_, seed, theme) in every_scheme() {
            assert_eq!(palette(seed, theme).theme, theme);
        }
    }

    /// Whether a line `over` a wider line `under` (if any) reads at 3:1 on `bg`.
    fn line_reads(over: Color32, under: Option<Color32>, bg: Color32) -> f64 {
        under.map_or(contrast(over, bg), |u| {
            contrast(over, bg).max(contrast(u, bg))
        })
    }

    #[test]
    fn overlay_colours_read_for_every_seed() {
        for (name, seed, theme) in every_scheme() {
            let p = palette(seed, theme);
            // the panes, windows and the plot wells and cards laid on them
            let under = surfaces(&p).to_vec();
            let m = p.mark_colours();
            // the waveform's loop region, under the playhead, trim and loop lines
            let looped: Vec<_> = under
                .iter()
                .map(|bg| veil_over(p.audio_tag.gamma_multiply(0.55), *bg))
                .collect();
            // the spectrum, under the pointer line: its quiet and loud ends
            let spectrum = p.spectrum_ramp().to_vec();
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
                    [&[Color32::BLACK, Color32::WHITE][..], &p.checker].concat(),
                ),
            ];
            marks.extend(m.curves.iter().map(|c| ("curve", *c, None, under.clone())));
            for (mark_name, mark, below, bgs) in marks {
                for bg in bgs {
                    let c = line_reads(mark, below, bg);
                    assert!(
                        c >= 3.0,
                        "{name} {theme:?} {mark_name} {mark:?} on {bg:?}: {c:.2}"
                    );
                }
            }
            // text chips and the labels on plots: text, so 4.5:1
            for (chip, ink) in [("chip", p.on_surface), ("muted chip", p.on_surface_variant)] {
                for bg in &under {
                    let c = contrast(ink, *bg);
                    assert!(c >= 4.5, "{name} {theme:?} {chip} on {bg:?}: {c:.2}");
                }
            }
        }
    }

    #[test]
    fn mark_colours_come_from_the_roles() {
        for (_, seed, theme) in every_scheme() {
            let r = crate::look::tokens(seed, theme).roles;
            let m = palette(seed, theme).mark_colours();
            assert_eq!(m.playhead, r.on_surface);
            assert_eq!(m.loop_edge, r.on_audio_container);
            assert_eq!((m.focus, m.selection), (r.primary, r.primary));
            assert_eq!(m.keys, r.on_surface_variant);
            assert_eq!(m.frame, r.success);
            assert_eq!(m.zero, r.outline);
            assert_eq!(m.curves, [r.on_surface, r.primary, r.on_surface_variant]);
        }
    }

    #[test]
    fn the_pointer_is_white_over_black() {
        for theme in THEMES {
            let m = palette(crate::look::DEFAULT_SEED, theme).mark_colours();
            assert_eq!(
                (m.pointer, m.pointer_under),
                (Color32::WHITE, Color32::BLACK)
            );
        }
        let m = palette(crate::look::DEFAULT_SEED, Theme::Light).mark_colours();
        assert_eq!(m.selection_under, Color32::WHITE);
    }

    #[test]
    fn input_selection_reads_in_the_input() {
        for (name, seed, theme) in every_scheme() {
            let t = crate::look::tokens(seed, theme);
            let s = input_selection(&t);
            assert_eq!(s.bg_fill.a(), 255);
            let input = t.roles.surface_container_highest;
            let ratio = contrast(s.bg_fill, input);
            assert!(
                ratio >= 3.0,
                "{name} {theme:?}: selection on the input is {ratio:.2}"
            );
            let ratio = contrast(s.stroke.color, s.bg_fill);
            assert!(
                ratio >= 4.5,
                "{name} {theme:?}: selected text is {ratio:.2}"
            );
        }
    }

    #[test]
    fn text_meets_aa_on_every_surface() {
        for (name, seed, theme) in every_scheme() {
            let p = palette(seed, theme);
            let texts = [p.on_surface, p.on_surface_variant, p.error, p.warn, p.ok];
            for surface in surfaces(&p) {
                for text in texts {
                    let ratio = contrast(text, surface);
                    assert!(
                        ratio >= 4.5,
                        "{name} {theme:?}: {text:?} on {surface:?} is {ratio:.2}"
                    );
                }
                for control in [p.outline, p.primary] {
                    let ratio = contrast(control, surface);
                    assert!(
                        ratio >= 3.0,
                        "{name} {theme:?}: {control:?} on {surface:?} is {ratio:.2}"
                    );
                }
            }
            let ratio = contrast(p.on_primary, p.primary);
            assert!(ratio >= 4.5, "{name} {theme:?}: on-primary is {ratio:.2}");
            // the kind tags, and the text the views lay on a tinted fill (a chosen target
            // row on the secondary container, a tag's own word)
            let t = crate::look::tokens(seed, theme);
            for (fill, on) in [
                (p.text_tag, p.on_text_tag),
                (p.texture_tag, p.on_texture_tag),
                (p.audio_tag, p.on_audio_tag),
                (p.model_tag, p.on_model_tag),
                (t.selected, p.on_surface),
                (t.selected, p.on_surface_variant),
            ] {
                let ratio = contrast(on, fill);
                assert!(
                    ratio >= 4.5,
                    "{name} {theme:?}: {on:?} on {fill:?} is {ratio:.2}"
                );
            }
        }
    }

    #[test]
    fn the_palette_maps_the_roles() {
        for (_, seed, theme) in every_scheme() {
            let r = crate::look::tokens(seed, theme).roles;
            let p = palette(seed, theme);
            assert_eq!(surfaces(&p)[0], r.surface);
            assert_eq!(
                [p.container_lowest, p.container_low, p.container],
                [
                    r.surface_container_lowest,
                    r.surface_container_low,
                    r.surface_container
                ]
            );
            assert_eq!(
                [p.container_high, p.container_highest],
                [r.surface_container_high, r.surface_container_highest]
            );
            assert_eq!(
                [
                    p.on_surface,
                    p.on_surface_variant,
                    p.outline,
                    p.outline_variant
                ],
                [
                    r.on_surface,
                    r.on_surface_variant,
                    r.outline,
                    r.outline_variant
                ]
            );
            assert_eq!([p.primary, p.on_primary], [r.primary, r.on_primary]);
            assert_eq!([p.error, p.warn, p.ok], [r.error, r.warning, r.success]);
            // the tags are tinted containers around the seed's hue: text the primary container,
            // texture the tertiary (+60), audio +180 and model +270
            assert_eq!(
                [p.text_tag, p.on_text_tag],
                [r.primary_container, r.on_primary_container]
            );
            assert_eq!(
                [p.texture_tag, p.on_texture_tag],
                [r.tertiary_container, r.on_tertiary_container]
            );
            assert_eq!(
                [p.model_tag, p.on_model_tag],
                [r.model_container, r.on_model_container]
            );
            assert_eq!(
                [p.audio_tag, p.on_audio_tag],
                [r.audio_container, r.on_audio_container]
            );
        }
    }

    /// CIELAB (D65) of an sRGB colour.
    fn lab(c: Color32) -> [f64; 3] {
        let lin = |v: u8| {
            let v = f64::from(v) / 255.0;
            if v <= 0.040_45 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        let (r, g, b) = (lin(c.r()), lin(c.g()), lin(c.b()));
        let x = (0.412_456_4 * r + 0.357_576_1 * g + 0.180_437_5 * b) / 0.950_47;
        let y = 0.212_672_9 * r + 0.715_152_2 * g + 0.072_175 * b;
        let z = (0.019_333_9 * r + 0.119_192 * g + 0.950_304_1 * b) / 1.088_83;
        let f = |t: f64| {
            if t > 216.0 / 24389.0 {
                t.cbrt()
            } else {
                (24389.0 / 27.0 * t + 16.0) / 116.0
            }
        };
        let (fx, fy, fz) = (f(x), f(y), f(z));
        [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
    }

    /// The CIEDE2000 colour difference of two colours.
    fn delta_e2000(c1: Color32, c2: Color32) -> f64 {
        delta_e2000_lab(lab(c1), lab(c2))
    }

    /// The CIEDE2000 difference of two Lab colours.
    fn delta_e2000_lab([l1, a1, b1]: [f64; 3], [l2, a2, b2]: [f64; 3]) -> f64 {
        use std::f64::consts::PI;
        let deg = |r: f64| r * 180.0 / PI;
        let rad = |d: f64| d * PI / 180.0;
        let c_bar = (a1.hypot(b1) + a2.hypot(b2)) / 2.0;
        let g = 0.5 * (1.0 - (c_bar.powi(7) / (c_bar.powi(7) + 25f64.powi(7))).sqrt());
        let (a1p, a2p) = ((1.0 + g) * a1, (1.0 + g) * a2);
        let (c1p, c2p) = (a1p.hypot(b1), a2p.hypot(b2));
        let hue = |b: f64, a: f64| {
            if a == 0.0 && b == 0.0 {
                0.0
            } else {
                deg(b.atan2(a)).rem_euclid(360.0)
            }
        };
        let (h1p, h2p) = (hue(b1, a1p), hue(b2, a2p));
        let dl = l2 - l1;
        let dc = c2p - c1p;
        let dh = if c1p * c2p == 0.0 {
            0.0
        } else if (h2p - h1p).abs() <= 180.0 {
            h2p - h1p
        } else if h2p - h1p > 180.0 {
            h2p - h1p - 360.0
        } else {
            h2p - h1p + 360.0
        };
        let dh_big = 2.0 * (c1p * c2p).sqrt() * rad(dh / 2.0).sin();
        let l_bar = (l1 + l2) / 2.0;
        let c_bar_p = (c1p + c2p) / 2.0;
        let h_bar = if c1p * c2p == 0.0 {
            h1p + h2p
        } else if (h1p - h2p).abs() <= 180.0 {
            (h1p + h2p) / 2.0
        } else if h1p + h2p < 360.0 {
            (h1p + h2p + 360.0) / 2.0
        } else {
            (h1p + h2p - 360.0) / 2.0
        };
        let t = 1.0 - 0.17 * rad(h_bar - 30.0).cos()
            + 0.24 * rad(2.0 * h_bar).cos()
            + 0.32 * rad(3.0 * h_bar + 6.0).cos()
            - 0.20 * rad(4.0 * h_bar - 63.0).cos();
        let d_theta = 30.0 * (-((h_bar - 275.0) / 25.0).powi(2)).exp();
        let rc = 2.0 * (c_bar_p.powi(7) / (c_bar_p.powi(7) + 25f64.powi(7))).sqrt();
        let sl = 1.0 + 0.015 * (l_bar - 50.0).powi(2) / (20.0 + (l_bar - 50.0).powi(2)).sqrt();
        let sc = 1.0 + 0.045 * c_bar_p;
        let sh = 1.0 + 0.015 * c_bar_p * t;
        let rt = -rad(2.0 * d_theta).sin() * rc;
        ((dl / sl).powi(2)
            + (dc / sc).powi(2)
            + (dh_big / sh).powi(2)
            + rt * (dc / sc) * (dh_big / sh))
            .sqrt()
    }

    #[test]
    fn delta_e2000_matches_sharma() {
        // pairs from Sharma, Wu and Dalal's CIEDE2000 test data, given in Lab
        let cases = [
            ([50.0, 2.6772, -79.7751], [50.0, 0.0, -82.7485], 2.0425),
            ([50.0, -1.3802, -84.2814], [50.0, 0.0, -82.7485], 1.0),
            ([50.0, 2.5, 0.0], [73.0, 25.0, -18.0], 27.1492),
            (
                [60.2574, -34.0099, 36.2677],
                [60.4626, -34.1751, 39.4387],
                1.2644,
            ),
            (
                [22.7233, 20.0904, -46.6940],
                [23.0331, 14.9730, -42.5619],
                2.0373,
            ),
        ];
        for (a, b, want) in cases {
            let got = delta_e2000_lab(a, b);
            assert!((got - want).abs() < 1e-3, "{a:?} {b:?}: {got} not {want}");
        }
        assert!(delta_e2000(Color32::WHITE, Color32::WHITE).abs() < 1e-9);
    }

    /// The four kind tags' fills of `p`, named.
    fn tags(p: &Palette) -> [(&'static str, Color32); 4] {
        [
            ("text", p.text_tag),
            ("texture", p.texture_tag),
            ("audio", p.audio_tag),
            ("model", p.model_tag),
        ]
    }

    #[test]
    fn the_four_kind_tags_differ() {
        // the tags sit at the seed's hue, +60, +180 and +270: every two at least 30 degrees
        // apart in HCT hue and 10 apart in CIEDE2000, each visibly coloured (chroma 8 or more)
        let hct = |c: Color32| {
            material_colors::hct::Hct::new(material_colors::color::Argb::new(
                255,
                c.r(),
                c.g(),
                c.b(),
            ))
        };
        let mut close = Vec::new();
        for (name, seed, theme) in every_scheme() {
            let tags = tags(&palette(seed, theme));
            for (a, ca) in tags {
                let chroma = hct(ca).get_chroma();
                if chroma < 8.0 {
                    close.push(format!("{name} {theme:?}: {a} chroma {chroma:.1}"));
                }
            }
            for (i, (a, ca)) in tags.iter().enumerate() {
                for (b, cb) in &tags[i + 1..] {
                    let d = (hct(*ca).get_hue() - hct(*cb).get_hue()).rem_euclid(360.0);
                    let d = d.min(360.0 - d);
                    if d < 30.0 {
                        close.push(format!("{name} {theme:?}: {a}/{b} hue {d:.1}"));
                    }
                    let e = delta_e2000(*ca, *cb);
                    if e < 10.0 {
                        close.push(format!("{name} {theme:?}: {a}/{b} CIEDE2000 {e:.1}"));
                    }
                }
            }
        }
        assert!(close.is_empty(), "{close:#?}");
    }

    #[test]
    fn the_style_comes_from_the_roles() {
        for (_, seed, theme) in every_scheme() {
            let r = crate::look::tokens(seed, theme).roles;
            let v = style(seed, theme).visuals;
            assert_eq!(v.dark_mode, theme == Theme::Dark);
            assert_eq!(v.panel_fill, r.surface);
            assert_eq!(v.window_fill, r.surface_container_high);
            assert_eq!(v.extreme_bg_color, r.surface_container_highest);
            assert_eq!(v.text_edit_bg_color, Some(r.surface_container_highest));
            assert_eq!(v.selection.bg_fill, r.secondary_container);
            assert_eq!(v.selection.stroke.color, r.on_secondary_container);
            assert_eq!(v.hyperlink_color, r.primary);
            assert_eq!((v.error_fg_color, v.warn_fg_color), (r.error, r.warning));
            assert_eq!(v.override_text_color, None);
            assert_eq!(v.widgets.noninteractive.bg_stroke.color, r.outline_variant);
            assert_eq!(v.window_corner_radius, CornerRadius::same(28));
        }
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
    fn scroll_bars_show_on_every_container() {
        for (name, seed, theme) in every_scheme() {
            let st = style(seed, theme);
            for container in surfaces(&palette(seed, theme)) {
                let handle = veil_over(resting_handle(&st), container);
                let ratio = contrast(handle, container);
                assert!(
                    ratio >= 3.0,
                    "{name} {theme:?}: handle on {container:?} is {ratio:.2}"
                );
            }
        }
    }

    #[test]
    fn popups_menus_and_windows_are_opaque_with_m3_shadows() {
        for theme in THEMES {
            let st = style(crate::look::DEFAULT_SEED, theme);
            let high = crate::look::tokens(crate::look::DEFAULT_SEED, theme)
                .roles
                .surface_container_high;
            for (name, frame, shadow) in [
                ("popup", egui::Frame::popup(&st), MENU_SHADOW),
                ("menu", egui::Frame::menu(&st), MENU_SHADOW),
                ("window", egui::Frame::window(&st), DIALOG_SHADOW),
            ] {
                assert_eq!(frame.fill, high, "{theme:?} {name} fill");
                assert_eq!(frame.stroke, Stroke::NONE, "{theme:?} {name} edge");
                assert_eq!(frame.shadow, shadow, "{theme:?} {name} shadow");
            }
        }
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
