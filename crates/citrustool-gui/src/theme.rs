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
        Theme::Light => Palette {
            surface: grey(0xF9),
            container_lowest: grey(0xFF),
            container_low: grey(0xF3),
            container: grey(0xEE),
            container_high: grey(0xE8),
            container_highest: grey(0xE2),
            checker: [grey(0xFF), grey(0xCC)],
            on_surface: grey(0x1B),
            on_surface_variant: grey(0x47),
            outline: grey(0x77),
            outline_variant: grey(0xC6),
            primary: grey(0x1B),
            on_primary: grey(0xFF),
            error: Color32::from_rgb(0xBA, 0x1A, 0x1A),
            warn: Color32::from_rgb(0x7A, 0x54, 0x00),
            ok: Color32::from_rgb(0x2B, 0x67, 0x2D),
            text_tag: Color32::from_rgb(0xD6, 0xE3, 0xFF),
            on_text_tag: Color32::from_rgb(0x00, 0x45, 0x8F),
            texture_tag: Color32::from_rgb(0xFF, 0xDD, 0xB8),
            on_texture_tag: Color32::from_rgb(0x6A, 0x38, 0x00),
            audio_tag: Color32::from_rgb(0xEA, 0xDD, 0xFF),
            on_audio_tag: Color32::from_rgb(0x4F, 0x37, 0x8B),
            model_tag: Color32::from_rgb(0xC4, 0xEE, 0xD0),
            on_model_tag: Color32::from_rgb(0x0F, 0x52, 0x2E),
        },
        Theme::Dark => Palette {
            // the ground and the glass frames draw the surfaces; the steps are white veils
            surface: Color32::TRANSPARENT,
            container_lowest: Color32::from_black_alpha(80),
            container_low: Look::GLASS,
            container: Color32::from_white_alpha(10),
            container_high: Color32::from_white_alpha(18),
            container_highest: Color32::from_white_alpha(28),
            checker: [Color32::from_white_alpha(18), Color32::from_white_alpha(28)],
            on_surface: Look::TEXT,
            on_surface_variant: Look::MUTED,
            outline: grey(0x91),
            outline_variant: Look::EDGE,
            primary: Look::ACTION,
            on_primary: Look::ON_ACTION,
            error: Color32::from_rgb(0xFF, 0xB4, 0xAB),
            warn: Look::WARN,
            ok: Look::OK,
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

/// The named font family for medium-weight titles and buttons.
pub const MEDIUM: &str = "medium";

/// The egui style of `theme`: the palette, Material shapes and spacing, and the type scale.
pub fn style(theme: Theme) -> egui::Style {
    let p = palette(theme);
    let mut style = egui::Style::default();
    let v = &mut style.visuals;
    *v = match theme {
        Theme::Light => egui::Visuals::light(),
        Theme::Dark => egui::Visuals::dark(),
    };
    v.panel_fill = p.surface;
    // dark: the glass frames draw panels; popups, menus and windows need an opaque fill
    v.window_fill = if theme == Theme::Dark {
        Look::GLASS_ON_GROUND
    } else {
        p.container_high
    };
    v.window_stroke = Stroke::NONE;
    v.window_corner_radius = CornerRadius::same(28);
    v.window_shadow = Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(if theme == Theme::Dark { 120 } else { 48 }),
    };
    v.popup_shadow = Shadow {
        offset: [0, 4],
        blur: 12,
        spread: 0,
        color: Color32::from_black_alpha(if theme == Theme::Dark { 100 } else { 36 }),
    };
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

/// Font definitions with the [`MEDIUM`] family (egui's proportional fonts, so the style works
/// without system fonts); [`install`] puts the platform's UI face in front where it finds one.
pub fn fonts() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    let proportional = fonts.families[&FontFamily::Proportional].clone();
    fonts
        .families
        .insert(FontFamily::Name(MEDIUM.into()), proportional);
    fonts
}

/// Gives `ctx` the fonts the styles need (with the platform's UI face when `system_fonts`).
/// They apply from the next pass, so [`install_style`] follows once a pass has run.
pub fn install_fonts(ctx: &egui::Context, system_fonts: bool) {
    let mut fonts = fonts();
    if system_fonts {
        add_system_ui_font(&mut fonts);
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

/// Puts the platform's UI face (regular for text, medium for titles and buttons) in front of
/// egui's own fonts, which stay as the fallback for glyphs it lacks.
fn add_system_ui_font(fonts: &mut egui::FontDefinitions) {
    use fontique::{
        Attributes, Collection, CollectionOptions, FontStyle, FontWeight, FontWidth, GenericFamily,
        QueryFamily, QueryStatus, SourceCache,
    };
    let mut collection = Collection::new(CollectionOptions {
        shared: false,
        system_fonts: true,
    });
    let mut cache = SourceCache::default();
    let mut find = |family: GenericFamily, weight: FontWeight| {
        let mut query = collection.query(&mut cache);
        query.set_families([QueryFamily::Generic(family)]);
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
            (
                find(family, FontWeight::NORMAL),
                [FontWeight::MEDIUM, FontWeight::SEMI_BOLD, FontWeight::BOLD]
                    .map(|weight| find(family, weight)),
            )
        })
        .collect();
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
    let Some((regular_key, heavier_key)) = pick_faces(&keys) else {
        return;
    };
    let all: Vec<&fontique::QueryFont> = families
        .iter()
        .flat_map(|(regular, heavier)| regular.iter().chain(heavier.iter().flatten()))
        .collect();
    let face = |wanted| {
        all.iter()
            .find(|font| key(font) == wanted)
            .map(|f| (*f).clone())
    };
    let regular = face(regular_key);
    let heavier = heavier_key.and_then(face);
    let medium = FontFamily::Name(MEDIUM.into());
    // without a heavier face, titles stay in the text face rather than egui's bundled one
    let regular_families = if heavier.is_some() {
        vec![FontFamily::Proportional]
    } else {
        vec![FontFamily::Proportional, medium.clone()]
    };
    for (name, font, families) in [
        ("system-ui", regular, regular_families),
        ("system-ui-medium", heavier, vec![medium]),
    ] {
        let Some(font) = font else { continue };
        let mut data = egui::FontData::from_owned(font.blob.as_ref().to_vec());
        data.index = font.index;
        fonts.font_data.insert(name.into(), data.into());
        for family in families {
            if let Some(list) = fonts.families.get_mut(&family) {
                list.insert(0, name.into());
            }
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

/// Reads the remembered theme choice from `file`; anything unreadable means "follow the system".
pub fn load_preference(file: &Path) -> ThemePreference {
    match std::fs::read_to_string(file).as_deref().map(str::trim) {
        Ok("light") => ThemePreference::Light,
        Ok("dark") => ThemePreference::Dark,
        _ => ThemePreference::System,
    }
}

/// Remembers `preference` in `file`, creating its folder.
pub fn save_preference(file: &Path, preference: ThemePreference) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = match preference {
        ThemePreference::Light => "light",
        ThemePreference::Dark => "dark",
        ThemePreference::System => "system",
    };
    std::fs::write(file, format!("{text}\n"))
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

    /// Light is strictly grey; the dark look's tones lean at most slightly cool.
    fn grey(c: Color32) -> bool {
        c.r().abs_diff(c.b()).max(c.g().abs_diff(c.b())) <= 12
    }

    fn strictly_grey(c: Color32) -> bool {
        c.r() == c.g() && c.g() == c.b()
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
    fn text_meets_aa_on_every_surface() {
        for theme in THEMES {
            let p = palette(theme);
            let surfaces = [
                p.surface,
                p.container_low,
                p.container,
                p.container_high,
                p.container_highest,
            ];
            let texts = [p.on_surface, p.on_surface_variant, p.error, p.warn, p.ok];
            // a translucent veil is measured over the worst case: the lightest ground pixel
            // under the glass
            let under = crate::look::worst_case::lightest_under_glass(1024);
            for surface in surfaces {
                let surface = if surface.a() == 255 || surface.a() == 0 {
                    surface
                } else {
                    veil_over(surface, under)
                };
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
                let ratio = contrast(p.primary, surface);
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
                let ok = if theme == Theme::Light {
                    strictly_grey(c)
                } else {
                    grey(c)
                };
                assert!(ok, "{theme:?}: {c:?} has a hue");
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
                let ok = if theme == Theme::Light {
                    strictly_grey(c)
                } else {
                    grey(c)
                };
                assert!(ok, "{theme:?}: style colour {c:?} has a hue");
            }
            assert_eq!(v.error_fg_color, p.error);
            assert_eq!(v.warn_fg_color, p.warn);
        }
    }

    #[test]
    fn dark_palette_comes_from_the_look() {
        let p = palette(Theme::Dark);
        assert_eq!(p.surface, Color32::TRANSPARENT);
        assert_eq!(p.container_low, Look::GLASS);
        assert_eq!(p.on_surface, Look::TEXT);
        assert_eq!(p.on_surface_variant, Look::MUTED);
        assert_eq!(p.primary, Look::ACTION);
        assert_eq!(p.on_primary, Look::ON_ACTION);
        assert_eq!(p.ok, Look::OK);
        assert_eq!(p.warn, Look::WARN);
        assert_eq!(p.outline_variant, Look::EDGE);
        let v = style(Theme::Dark).visuals;
        assert_eq!(v.panel_fill, Color32::TRANSPARENT);
        assert_eq!(v.window_fill, Look::GLASS_ON_GROUND);
        assert_eq!(v.override_text_color, None);
        assert_eq!(v.selection.bg_fill, Color32::from_white_alpha(28));
    }

    #[test]
    fn light_style_is_unchanged() {
        let p = palette(Theme::Light);
        let g = |v: u8| Color32::from_rgb(v, v, v);
        assert_eq!(
            [
                p.surface,
                p.container_low,
                p.container_high,
                p.on_surface,
                p.on_surface_variant
            ],
            [g(0xF9), g(0xF3), g(0xE8), g(0x1B), g(0x47)]
        );
        let v = style(Theme::Light).visuals;
        assert_eq!(v.panel_fill, g(0xF9));
        assert_eq!(v.window_fill, g(0xE8));
        assert_eq!(v.selection.bg_fill, g(0xE2));
        assert_eq!(v.widgets.inactive.weak_bg_fill, g(0xE8));
        assert_eq!(v.widgets.hovered.weak_bg_fill, g(0xE2));
        assert_eq!(v.widgets.noninteractive.fg_stroke.color, g(0x1B));
        assert_eq!(v.weak_text_color, Some(g(0x47)));
        assert_eq!(v.extreme_bg_color, g(0xFF));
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
        let under = crate::look::worst_case::lightest_under_glass(1024);
        for glass in [Look::GLASS_ON_GROUND, veil_over(Look::GLASS, under)] {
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

    #[test]
    fn the_theme_choice_is_remembered() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sub").join("gui-theme");
        assert_eq!(load_preference(&file), ThemePreference::System);
        for choice in [
            ThemePreference::Dark,
            ThemePreference::Light,
            ThemePreference::System,
        ] {
            save_preference(&file, choice).unwrap();
            assert_eq!(load_preference(&file), choice);
        }
        std::fs::write(&file, "purple").unwrap();
        assert_eq!(load_preference(&file), ThemePreference::System);
    }
}
