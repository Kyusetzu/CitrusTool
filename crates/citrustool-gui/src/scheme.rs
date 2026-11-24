//! The Material You colour scheme: Material 3 colour roles computed from one seed colour through
//! HCT tonal palettes (Material Color Utilities, via `material-colors`), with the chroma and role
//! tones chosen for CitrusTool. Every text role is checked for WCAG AA on the surfaces it is drawn
//! on; a role that misses moves by the smallest tone step that passes, and that move is listed.

use eframe::egui::Color32;
use material_colors::{blend::harmonize, color::Argb, hct::Hct, palette::TonalPalette};

/// The seed colours offered in the settings; the first is the default.
pub const SEEDS: [(&str, Color32); 7] = [
    ("Lime", Color32::from_rgb(0x9C, 0xCB, 0x3B)),
    ("Orange", Color32::from_rgb(0xF2, 0x8C, 0x28)),
    ("Lemon", Color32::from_rgb(0xE2, 0xC2, 0x30)),
    ("Teal", Color32::from_rgb(0x2B, 0xA3, 0xA0)),
    ("Blue", Color32::from_rgb(0x4A, 0x7B, 0xD8)),
    ("Violet", Color32::from_rgb(0x7E, 0x6B, 0xD6)),
    ("Rose", Color32::from_rgb(0xD9, 0x60, 0x7E)),
];

/// A tonal palette of the scheme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pal {
    Primary,
    Secondary,
    Tertiary,
    Neutral,
    NeutralVariant,
    Error,
    Success,
    Warning,
    /// The audio tag's tint: the seed's hue turned by 180 degrees.
    Audio,
    /// The model tag's tint: the seed's hue turned by 270 degrees.
    Model,
}

/// The Material 3 colour roles of one seed in one theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Roles {
    pub primary: Color32,
    pub on_primary: Color32,
    pub primary_container: Color32,
    pub on_primary_container: Color32,
    pub secondary_container: Color32,
    pub on_secondary_container: Color32,
    pub tertiary_container: Color32,
    pub on_tertiary_container: Color32,
    /// The kind tags' own containers, turned around the seed's hue so the four tags (text on the
    /// primary container, texture on the tertiary at 60 degrees) stay apart: audio at 180 degrees,
    /// model at 270.
    pub audio_container: Color32,
    pub on_audio_container: Color32,
    pub model_container: Color32,
    pub on_model_container: Color32,
    pub surface: Color32,
    pub surface_container_lowest: Color32,
    pub surface_container_low: Color32,
    pub surface_container: Color32,
    pub surface_container_high: Color32,
    pub surface_container_highest: Color32,
    pub on_surface: Color32,
    pub on_surface_variant: Color32,
    pub outline: Color32,
    pub outline_variant: Color32,
    pub error: Color32,
    pub on_error: Color32,
    pub error_container: Color32,
    pub on_error_container: Color32,
    pub success: Color32,
    pub on_success: Color32,
    pub warning: Color32,
    pub on_warning: Color32,
}

/// The fixed colours success and warning start from before they are harmonised to the seed:
/// Graphite citrus' light "ok" and "warn". Their hue is rotated towards the seed and their
/// chroma raised to at least 48, as M3 does for custom colours.
pub const SUCCESS_SOURCE: Color32 = Color32::from_rgb(0x2F, 0x6B, 0x34);
pub const WARNING_SOURCE: Color32 = Color32::from_rgb(0x7A, 0x53, 0x00);

/// HCT chroma per palette; the seed's own chroma is ignored (as in Material's tonal spot).
const PRIMARY_CHROMA: f64 = 29.0;
const SECONDARY_CHROMA: f64 = 16.0;
const TERTIARY_CHROMA: f64 = 12.0;
const TERTIARY_HUE_SHIFT: f64 = 60.0;
/// The audio and model tags' palettes: their chroma and their turn from the seed's hue. More
/// chroma no longer moves the closest two tags apart (text and texture decide it from here on).
const TAG_CHROMA: f64 = 16.0;
const AUDIO_HUE_SHIFT: f64 = 180.0;
const MODEL_HUE_SHIFT: f64 = 270.0;
const NEUTRAL_CHROMA: f64 = 6.0;
const NEUTRAL_VARIANT_CHROMA: f64 = 8.0;
/// Material 3's standard error palette.
const ERROR_HUE: f64 = 25.0;
const ERROR_CHROMA: f64 = 84.0;

/// WCAG AA for body text and the 3:1 for controls.
const AA_TEXT: f64 = 4.5;
const AA_CONTROL: f64 = 3.0;

fn argb(c: Color32) -> Argb {
    Argb::new(255, c.r(), c.g(), c.b())
}

fn palette(seed: Color32, pal: Pal) -> TonalPalette {
    let hue = Hct::new(argb(seed)).get_hue();
    // As M3 custom colours: harmonised to the seed, then `CorePalette.of`'s palette a1, which keeps
    // the hue and raises the chroma to at least 48.
    let custom = |source: Color32| {
        let harmonised = Hct::new(harmonize(argb(source), argb(seed)));
        TonalPalette::of(harmonised.get_hue(), harmonised.get_chroma().max(48.0))
    };
    match pal {
        Pal::Primary => TonalPalette::of(hue, PRIMARY_CHROMA),
        Pal::Secondary => TonalPalette::of(hue, SECONDARY_CHROMA),
        Pal::Tertiary => TonalPalette::of(
            (hue + TERTIARY_HUE_SHIFT).rem_euclid(360.0),
            TERTIARY_CHROMA,
        ),
        Pal::Neutral => TonalPalette::of(hue, NEUTRAL_CHROMA),
        Pal::NeutralVariant => TonalPalette::of(hue, NEUTRAL_VARIANT_CHROMA),
        Pal::Error => TonalPalette::of(ERROR_HUE, ERROR_CHROMA),
        Pal::Success => custom(SUCCESS_SOURCE),
        Pal::Warning => custom(WARNING_SOURCE),
        Pal::Audio => TonalPalette::of((hue + AUDIO_HUE_SHIFT).rem_euclid(360.0), TAG_CHROMA),
        Pal::Model => TonalPalette::of((hue + MODEL_HUE_SHIFT).rem_euclid(360.0), TAG_CHROMA),
    }
}

/// Tone `t` (0–100) of one of the scheme's palettes for `seed`.
pub fn tone(seed: Color32, palette: Pal, t: u8) -> Color32 {
    let c = self::palette(seed, palette).tone(i32::from(t.min(100)));
    Color32::from_rgb(c.red, c.green, c.blue)
}

fn luminance(c: Color32) -> f64 {
    let channel = |v: u8| {
        let v = f64::from(v) / 255.0;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
}

/// The WCAG 2 contrast ratio of two opaque colours (1–21).
pub fn contrast(a: Color32, b: Color32) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// A foreground role after the contrast check.
struct Fitted {
    name: &'static str,
    palette: Pal,
    planned: u8,
    used: u8,
}

/// The fixed (background) roles and the fitted foreground roles of one seed and theme.
struct Plan {
    roles: Roles,
    foregrounds: Vec<Fitted>,
}

/// What a foreground role is drawn on.
#[derive(Clone, Copy)]
enum On {
    /// The surface and all five surface containers.
    Surfaces,
    /// Only its own fill, a foreground fitted earlier in `FOREGROUNDS`.
    Fill(&'static str),
    /// Its own container, the surface and all five surface containers.
    Container(&'static str),
}

const SURFACES: [&str; 6] = [
    "surface",
    "surface_container_lowest",
    "surface_container_low",
    "surface_container",
    "surface_container_high",
    "surface_container_highest",
];

/// The background roles: (role, palette, light tone, dark tone). They never move.
const BACKGROUNDS: [(&str, Pal, u8, u8); 13] = [
    ("surface", Pal::Neutral, 98, 6),
    ("surface_container_lowest", Pal::Neutral, 100, 4),
    ("surface_container_low", Pal::Neutral, 96, 10),
    ("surface_container", Pal::Neutral, 94, 12),
    ("surface_container_high", Pal::Neutral, 92, 17),
    ("surface_container_highest", Pal::Neutral, 90, 22),
    ("primary_container", Pal::Primary, 85, 25),
    ("secondary_container", Pal::Secondary, 90, 30),
    ("tertiary_container", Pal::Tertiary, 88, 22),
    ("audio_container", Pal::Audio, 90, 30),
    ("model_container", Pal::Model, 90, 30),
    ("error_container", Pal::Error, 90, 30),
    ("outline_variant", Pal::NeutralVariant, 80, 30),
];

/// The foreground roles in fitting order, fills before what is drawn on them:
/// (role, palette, light tone, dark tone, drawn on, minimum contrast).
const FOREGROUNDS: [(&str, Pal, u8, u8, On, f64); 17] = [
    ("on_surface", Pal::Neutral, 10, 90, On::Surfaces, AA_TEXT),
    (
        "on_surface_variant",
        Pal::NeutralVariant,
        30,
        80,
        On::Surfaces,
        AA_TEXT,
    ),
    (
        "outline",
        Pal::NeutralVariant,
        50,
        60,
        On::Surfaces,
        AA_CONTROL,
    ),
    ("primary", Pal::Primary, 35, 70, On::Surfaces, AA_TEXT),
    (
        "on_primary",
        Pal::Primary,
        100,
        10,
        On::Fill("primary"),
        AA_TEXT,
    ),
    (
        "on_primary_container",
        Pal::Primary,
        10,
        90,
        On::Container("primary_container"),
        AA_TEXT,
    ),
    (
        "on_secondary_container",
        Pal::Secondary,
        10,
        90,
        On::Container("secondary_container"),
        AA_TEXT,
    ),
    (
        "on_tertiary_container",
        Pal::Tertiary,
        10,
        85,
        On::Container("tertiary_container"),
        AA_TEXT,
    ),
    (
        "on_audio_container",
        Pal::Audio,
        10,
        90,
        On::Container("audio_container"),
        AA_TEXT,
    ),
    (
        "on_model_container",
        Pal::Model,
        10,
        90,
        On::Container("model_container"),
        AA_TEXT,
    ),
    ("error", Pal::Error, 40, 80, On::Surfaces, AA_TEXT),
    ("on_error", Pal::Error, 100, 20, On::Fill("error"), AA_TEXT),
    (
        "on_error_container",
        Pal::Error,
        10,
        90,
        On::Container("error_container"),
        AA_TEXT,
    ),
    ("success", Pal::Success, 40, 80, On::Surfaces, AA_TEXT),
    (
        "on_success",
        Pal::Success,
        100,
        20,
        On::Fill("success"),
        AA_TEXT,
    ),
    ("warning", Pal::Warning, 40, 80, On::Surfaces, AA_TEXT),
    (
        "on_warning",
        Pal::Warning,
        100,
        20,
        On::Fill("warning"),
        AA_TEXT,
    ),
];

/// The roles a foreground is drawn on, by name.
fn backdrop(on: On) -> Vec<&'static str> {
    match on {
        On::Surfaces => SURFACES.to_vec(),
        On::Fill(fill) => vec![fill],
        On::Container(container) => std::iter::once(container).chain(SURFACES).collect(),
    }
}

/// The tone closest to `planned` at which `palette` meets `min` against every background, moving
/// away from the backgrounds one tone at a time (darker on light backgrounds, lighter on dark).
///
/// With the tables above every role passes for every seed (tested). If a changed table or another
/// seed ever leaves no passing tone, debug builds stop here; release builds use the extreme tone
/// (0 or 100), the closest they can get, and the contrast test names the role.
fn fit(seed: Color32, palette: Pal, planned: u8, backgrounds: &[Color32], min: f64) -> u8 {
    let passes = |t: u8| {
        let c = tone(seed, palette, t);
        backgrounds.iter().all(|&b| contrast(c, b) >= min)
    };
    let planned_lum = luminance(tone(seed, palette, planned));
    let background_lum =
        backgrounds.iter().map(|&b| luminance(b)).sum::<f64>() / backgrounds.len().max(1) as f64;
    let darker = planned_lum < background_lum;
    let mut t = planned;
    while !passes(t) {
        match (darker, t) {
            (true, 0) | (false, 100) => break,
            (true, _) => t -= 1,
            (false, _) => t += 1,
        }
    }
    debug_assert!(
        passes(t),
        "no tone of {palette:?} from {planned} meets {min}:1 on its backgrounds"
    );
    t
}

fn plan(seed: Color32, dark: bool) -> Plan {
    let pick = |light: u8, dark_tone: u8| if dark { dark_tone } else { light };
    let mut colours: Vec<(&'static str, Color32)> = BACKGROUNDS
        .iter()
        .map(|&(name, pal, light, dark_tone)| (name, tone(seed, pal, pick(light, dark_tone))))
        .collect();
    let colour_of = |colours: &[(&str, Color32)], name: &str| {
        colours
            .iter()
            .find(|(n, _)| *n == name)
            .map(|&(_, c)| c)
            .unwrap_or_else(|| panic!("role {name} is used before it is defined"))
    };
    let mut foregrounds = Vec::new();
    for &(name, palette, light, dark_tone, on, min) in &FOREGROUNDS {
        let backgrounds: Vec<Color32> = backdrop(on)
            .into_iter()
            .map(|b| colour_of(&colours, b))
            .collect();
        let planned = pick(light, dark_tone);
        let used = fit(seed, palette, planned, &backgrounds, min);
        let fitted = Fitted {
            name,
            palette,
            planned,
            used,
        };
        colours.push((name, tone(seed, fitted.palette, fitted.used)));
        foregrounds.push(fitted);
    }
    let get = |name: &str| colour_of(&colours, name);
    let roles = Roles {
        primary: get("primary"),
        on_primary: get("on_primary"),
        primary_container: get("primary_container"),
        on_primary_container: get("on_primary_container"),
        secondary_container: get("secondary_container"),
        on_secondary_container: get("on_secondary_container"),
        tertiary_container: get("tertiary_container"),
        on_tertiary_container: get("on_tertiary_container"),
        audio_container: get("audio_container"),
        on_audio_container: get("on_audio_container"),
        model_container: get("model_container"),
        on_model_container: get("on_model_container"),
        surface: get("surface"),
        surface_container_lowest: get("surface_container_lowest"),
        surface_container_low: get("surface_container_low"),
        surface_container: get("surface_container"),
        surface_container_high: get("surface_container_high"),
        surface_container_highest: get("surface_container_highest"),
        on_surface: get("on_surface"),
        on_surface_variant: get("on_surface_variant"),
        outline: get("outline"),
        outline_variant: get("outline_variant"),
        error: get("error"),
        on_error: get("on_error"),
        error_container: get("error_container"),
        on_error_container: get("on_error_container"),
        success: get("success"),
        on_success: get("on_success"),
        warning: get("warning"),
        on_warning: get("on_warning"),
    };
    Plan { roles, foregrounds }
}

/// The roles of `seed` in the light (`dark == false`) or dark theme.
pub fn roles(seed: Color32, dark: bool) -> Roles {
    plan(seed, dark).roles
}

/// The roles that had to move for contrast: (role, planned tone, used tone).
pub fn nudges(seed: Color32, dark: bool) -> Vec<(&'static str, u8, u8)> {
    plan(seed, dark)
        .foregrounds
        .into_iter()
        .filter(|f| f.used != f.planned)
        .map(|f| (f.name, f.planned, f.used))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(c: Color32) -> String {
        format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b())
    }

    fn seed(name: &str) -> Color32 {
        SEEDS.iter().find(|(n, _)| *n == name).unwrap().1
    }

    #[test]
    fn tones_match_the_reference() {
        // Computed once with an independent stdlib-Python CAM16/HCT implementation (MCU's default
        // viewing conditions), at the scheme's chroma: P 29, S 16, T 12 at hue + 60, N 6, NV 8.
        let cases = [
            ("Lime", Pal::Primary, 35, "#485829"),
            ("Lime", Pal::Tertiary, 70, "#9DAFAB"),
            ("Lime", Pal::Neutral, 90, "#E3E3D8"),
            ("Orange", Pal::Primary, 50, "#9E6C42"),
            ("Orange", Pal::NeutralVariant, 90, "#F3DFD2"),
            ("Lemon", Pal::Primary, 35, "#5F5218"),
            ("Lemon", Pal::Secondary, 50, "#807757"),
            ("Lemon", Pal::Tertiary, 70, "#A0AFA1"),
            ("Teal", Pal::Primary, 50, "#44817F"),
            ("Blue", Pal::Primary, 70, "#99ABD7"),
            ("Blue", Pal::Secondary, 35, "#4B5265"),
            ("Violet", Pal::NeutralVariant, 50, "#79757F"),
            ("Rose", Pal::Tertiary, 35, "#614F3E"),
        ];
        for (name, pal, t, want) in cases {
            assert_eq!(hex(tone(seed(name), pal, t)), want, "{name} {pal:?} {t}");
        }
        // The library itself against the blue palette of `material-colors`' own tests (MCU's example).
        use material_colors::{color::Argb, hct::Hct, palette::TonalPalette};
        let blue: Hct = Argb::from_u32(0xff00_00ff).into();
        let p = TonalPalette::of(blue.get_hue(), blue.get_chroma());
        assert_eq!(p.tone(10), Argb::from_u32(0xff00_006e));
        assert_eq!(p.tone(40), Argb::from_u32(0xff34_3dff));
        assert_eq!(p.tone(90), Argb::from_u32(0xffe0_e0ff));
    }

    /// Every role by name, written out field by field.
    fn named(r: &Roles) -> [(&'static str, Color32); 30] {
        [
            ("primary", r.primary),
            ("on_primary", r.on_primary),
            ("primary_container", r.primary_container),
            ("on_primary_container", r.on_primary_container),
            ("secondary_container", r.secondary_container),
            ("on_secondary_container", r.on_secondary_container),
            ("tertiary_container", r.tertiary_container),
            ("on_tertiary_container", r.on_tertiary_container),
            ("audio_container", r.audio_container),
            ("on_audio_container", r.on_audio_container),
            ("model_container", r.model_container),
            ("on_model_container", r.on_model_container),
            ("surface", r.surface),
            ("surface_container_lowest", r.surface_container_lowest),
            ("surface_container_low", r.surface_container_low),
            ("surface_container", r.surface_container),
            ("surface_container_high", r.surface_container_high),
            ("surface_container_highest", r.surface_container_highest),
            ("on_surface", r.on_surface),
            ("on_surface_variant", r.on_surface_variant),
            ("outline", r.outline),
            ("outline_variant", r.outline_variant),
            ("error", r.error),
            ("on_error", r.on_error),
            ("error_container", r.error_container),
            ("on_error_container", r.on_error_container),
            ("success", r.success),
            ("on_success", r.on_success),
            ("warning", r.warning),
            ("on_warning", r.on_warning),
        ]
    }

    #[test]
    fn role_tones_match_the_decisions() {
        use Pal::*;
        // The Decisions of the Material You plan, written out once: (role, palette, light, dark).
        let backgrounds = [
            ("surface", Neutral, 98, 6),
            ("surface_container_lowest", Neutral, 100, 4),
            ("surface_container_low", Neutral, 96, 10),
            ("surface_container", Neutral, 94, 12),
            ("surface_container_high", Neutral, 92, 17),
            ("surface_container_highest", Neutral, 90, 22),
            ("primary_container", Primary, 85, 25),
            ("secondary_container", Secondary, 90, 30),
            ("tertiary_container", Tertiary, 88, 22),
            ("audio_container", Audio, 90, 30),
            ("model_container", Model, 90, 30),
            ("error_container", Error, 90, 30),
            ("outline_variant", NeutralVariant, 80, 30),
        ];
        let foregrounds = [
            ("primary", Primary, 35, 70),
            ("on_primary", Primary, 100, 10),
            ("on_primary_container", Primary, 10, 90),
            ("on_secondary_container", Secondary, 10, 90),
            ("on_tertiary_container", Tertiary, 10, 85),
            ("on_audio_container", Audio, 10, 90),
            ("on_model_container", Model, 10, 90),
            ("on_surface", Neutral, 10, 90),
            ("on_surface_variant", NeutralVariant, 30, 80),
            ("outline", NeutralVariant, 50, 60),
            ("error", Error, 40, 80),
            ("on_error", Error, 100, 20),
            ("on_error_container", Error, 10, 90),
            ("success", Success, 40, 80),
            ("on_success", Success, 100, 20),
            ("warning", Warning, 40, 80),
            ("on_warning", Warning, 100, 20),
        ];
        assert_eq!(
            backgrounds.len() + foregrounds.len(),
            30,
            "every role is pinned"
        );
        for (name, s) in SEEDS {
            for dark in [false, true] {
                let p = plan(s, dark);
                let roles = named(&p.roles);
                for (role, pal, light, dark_tone) in backgrounds {
                    let t = if dark { dark_tone } else { light };
                    let got = roles.iter().find(|r| r.0 == role).unwrap().1;
                    assert_eq!(got, tone(s, pal, t), "{name} dark={dark}: {role}");
                }
                assert_eq!(p.foregrounds.len(), foregrounds.len());
                for (role, pal, light, dark_tone) in foregrounds {
                    let f = p.foregrounds.iter().find(|f| f.name == role);
                    let f = f.unwrap_or_else(|| panic!("{role} is not fitted"));
                    let t = if dark { dark_tone } else { light };
                    assert_eq!(
                        (f.palette, f.planned),
                        (pal, t),
                        "{name} dark={dark}: {role}"
                    );
                }
            }
        }
    }

    #[test]
    fn status_palettes_are_m3_custom_colours() {
        // M3 custom colours take the harmonised colour's hue with at least chroma 48
        // (`CorePalette.of`, palette a1).
        for (name, s) in SEEDS {
            for (pal, source) in [
                (Pal::Success, SUCCESS_SOURCE),
                (Pal::Warning, WARNING_SOURCE),
            ] {
                let h = Hct::new(harmonize(argb(source), argb(s)));
                let p = palette(s, pal);
                assert_eq!(p.hue(), h.get_hue(), "{name} {pal:?}");
                assert_eq!(p.chroma(), h.get_chroma().max(48.0), "{name} {pal:?}");
            }
        }
    }

    #[test]
    fn the_tag_palettes_turn_with_the_seed() {
        for (name, s) in SEEDS {
            let hue = Hct::new(argb(s)).get_hue();
            for (pal, shift) in [(Pal::Audio, 180.0), (Pal::Model, 270.0)] {
                let p = palette(s, pal);
                assert_eq!(p.hue(), (hue + shift).rem_euclid(360.0), "{name} {pal:?}");
                assert_eq!(p.chroma(), TAG_CHROMA, "{name} {pal:?}");
            }
        }
    }

    #[test]
    #[cfg(debug_assertions)] // the check is a debug assertion
    #[should_panic(expected = "no tone")]
    fn fit_complains_when_no_tone_passes() {
        // 22:1 is above the largest possible WCAG ratio (21:1).
        let s = seed("Lime");
        fit(s, Pal::Neutral, 50, &[tone(s, Pal::Neutral, 98)], 22.0);
    }

    /// Every (foreground, background, minimum ratio) pair the views draw, from the same table
    /// `fit` uses.
    fn pairs(r: &Roles) -> Vec<(&'static str, Color32, &'static str, Color32, f64)> {
        let roles = named(r);
        let get = |name: &str| roles.iter().find(|(n, _)| *n == name).unwrap().1;
        let out: Vec<_> = FOREGROUNDS
            .iter()
            .flat_map(|&(f, _, _, _, on, min)| {
                backdrop(on)
                    .into_iter()
                    .map(move |b| (f, get(f), b, get(b), min))
            })
            .collect();
        // 4 on-fill roles × 1, 6 on-container roles × 7, 7 roles over the 6 surfaces
        assert_eq!(out.len(), 4 + 6 * 7 + 7 * 6);
        out
    }

    #[test]
    fn every_text_role_meets_aa_on_its_surfaces() {
        let mut misses = Vec::new();
        for (name, s) in SEEDS {
            for dark in [false, true] {
                for (f, fc, b, bc, min) in pairs(&roles(s, dark)) {
                    let ratio = contrast(fc, bc);
                    if ratio < min {
                        misses.push(format!("{name} dark={dark}: {f} on {b} {ratio:.2} < {min}"));
                    }
                }
            }
        }
        assert!(misses.is_empty(), "{misses:#?}");
    }

    #[test]
    fn nudges_are_minimal_and_listed() {
        for (name, s) in SEEDS {
            for dark in [false, true] {
                let fitted = plan(s, dark);
                let listed = nudges(s, dark);
                let checked = pairs(&fitted.roles);
                for role in &fitted.foregrounds {
                    let own: Vec<_> = checked.iter().filter(|p| p.0 == role.name).collect();
                    assert!(
                        !own.is_empty(),
                        "{} is not in the contrast pairs",
                        role.name
                    );
                    // the role carries the fitted tone
                    assert_eq!(own[0].1, tone(s, role.palette, role.used), "{}", role.name);
                    let entry = listed.iter().find(|(n, ..)| *n == role.name);
                    if role.used == role.planned {
                        assert!(
                            entry.is_none(),
                            "{name} dark={dark}: {} listed but not moved",
                            role.name
                        );
                        continue;
                    }
                    assert_eq!(
                        entry,
                        Some(&(role.name, role.planned, role.used)),
                        "{name} dark={dark}: {} moved but not listed",
                        role.name
                    );
                    // one step back towards the planned tone must fail
                    let back = if role.used < role.planned {
                        role.used + 1
                    } else {
                        role.used - 1
                    };
                    let c = tone(s, role.palette, back);
                    assert!(
                        own.iter().any(|p| contrast(c, p.3) < p.4),
                        "{name} dark={dark}: {} moved further than needed",
                        role.name
                    );
                }
                assert_eq!(
                    listed.len(),
                    fitted
                        .foregrounds
                        .iter()
                        .filter(|r| r.used != r.planned)
                        .count()
                );
            }
        }
    }

    #[test]
    fn fit_moves_by_the_smallest_passing_step() {
        // A deliberately failing pair: neutral tone 50 as text on neutral 98 (about 4.2:1 or less).
        let s = seed("Lemon");
        let bg = tone(s, Pal::Neutral, 98);
        assert!(contrast(tone(s, Pal::Neutral, 50), bg) < 4.5);
        let used = fit(s, Pal::Neutral, 50, &[bg], 4.5);
        assert!(used < 50, "moves away from the light background");
        assert!(contrast(tone(s, Pal::Neutral, used), bg) >= 4.5);
        assert!(contrast(tone(s, Pal::Neutral, used + 1), bg) < 4.5);
        // a passing pair stays where it was planned
        assert_eq!(fit(s, Pal::Neutral, 10, &[bg], 4.5), 10);
        // on a dark background the role moves lighter
        let dark_bg = tone(s, Pal::Neutral, 6);
        let up = fit(s, Pal::Neutral, 40, &[dark_bg], 4.5);
        assert!(up > 40 && contrast(tone(s, Pal::Neutral, up - 1), dark_bg) < 4.5);
    }

    fn hue(c: Color32) -> f64 {
        use material_colors::{color::Argb, hct::Hct};
        Hct::new(Argb::new(255, c.r(), c.g(), c.b())).get_hue()
    }

    fn hue_distance(a: f64, b: f64) -> f64 {
        let d = (a - b).rem_euclid(360.0);
        d.min(360.0 - d)
    }

    #[test]
    fn harmonised_status_colours_keep_their_hue_family() {
        let success = hue(SUCCESS_SOURCE);
        let warning = hue(WARNING_SOURCE);
        for (name, s) in SEEDS {
            // Harmonising rotates at most 15° towards the seed. 15.5 allows for reading the hue
            // back from an 8-bit tone 40 (a few tenths of a degree of rounding).
            let hs = hue(tone(s, Pal::Success, 40));
            let hw = hue(tone(s, Pal::Warning, 40));
            assert!(
                hue_distance(hs, success) <= 15.5,
                "{name}: success {hs:.1} from {success:.1}"
            );
            assert!(
                hue_distance(hw, warning) <= 15.5,
                "{name}: warning {hw:.1} from {warning:.1}"
            );
            for dark in [false, true] {
                let r = roles(s, dark);
                let (hs, hw, he) = (hue(r.success), hue(r.warning), hue(r.error));
                // The roles sit at tone 40 or 80; at tone 80 the colour has fewer 8-bit steps
                // of chroma, so its hue reads back up to about a degree off.
                assert!(
                    hue_distance(hs, success) <= 16.0,
                    "{name} dark={dark}: success {hs:.1}"
                );
                assert!(
                    hue_distance(hw, warning) <= 16.0,
                    "{name} dark={dark}: warning {hw:.1}"
                );
                // the three status colours stay apart from each other
                assert!(
                    hue_distance(hs, hw) >= 30.0,
                    "{name} dark={dark}: success/warning {hs:.1}/{hw:.1}"
                );
                assert!(
                    hue_distance(hw, he) >= 20.0,
                    "{name} dark={dark}: warning/error {hw:.1}/{he:.1}"
                );
                assert!(
                    hue_distance(hs, he) >= 30.0,
                    "{name} dark={dark}: success/error {hs:.1}/{he:.1}"
                );
            }
        }
    }
}
