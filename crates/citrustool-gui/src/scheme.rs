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
/// the hues of Graphite citrus' "ok" and "warn".
pub const SUCCESS_SOURCE: Color32 = Color32::from_rgb(0x2F, 0x6B, 0x34);
pub const WARNING_SOURCE: Color32 = Color32::from_rgb(0x7A, 0x53, 0x00);

/// HCT chroma per palette; the seed's own chroma is ignored (as in Material's tonal spot).
const PRIMARY_CHROMA: f64 = 29.0;
const SECONDARY_CHROMA: f64 = 16.0;
const TERTIARY_CHROMA: f64 = 12.0;
const TERTIARY_HUE_SHIFT: f64 = 60.0;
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
    let custom = |source: Color32| {
        let harmonised = Hct::new(harmonize(argb(source), argb(seed)));
        TonalPalette::of(harmonised.get_hue(), harmonised.get_chroma())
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

/// The tone closest to `planned` at which `palette` meets `min` against every background, moving
/// away from the backgrounds one tone at a time (darker on light backgrounds, lighter on dark).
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
    t
}

fn plan(seed: Color32, dark: bool) -> Plan {
    use Pal::*;
    let pick = |light: u8, dark_tone: u8| if dark { dark_tone } else { light };
    let at = |pal: Pal, light: u8, dark_tone: u8| tone(seed, pal, pick(light, dark_tone));
    let surfaces = [
        at(Neutral, 98, 6),
        at(Neutral, 100, 4),
        at(Neutral, 96, 10),
        at(Neutral, 94, 12),
        at(Neutral, 92, 17),
        at(Neutral, 90, 22),
    ];
    let primary_container = at(Primary, 85, 25);
    let secondary_container = at(Secondary, 90, 30);
    let tertiary_container = at(Tertiary, 88, 22);
    let error_container = at(Error, 90, 30);

    let mut foregrounds = Vec::new();
    let mut fg = |name: &'static str,
                  palette: Pal,
                  light: u8,
                  dark_tone: u8,
                  backgrounds: Vec<Color32>,
                  min: f64| {
        let planned = pick(light, dark_tone);
        let used = fit(seed, palette, planned, &backgrounds, min);
        let fitted = Fitted {
            name,
            palette,
            planned,
            used,
        };
        let colour = tone(seed, fitted.palette, fitted.used);
        foregrounds.push(fitted);
        colour
    };
    let with = |own: Color32| [own].into_iter().chain(surfaces).collect::<Vec<_>>();
    let on_surface = fg("on_surface", Neutral, 10, 90, surfaces.to_vec(), AA_TEXT);
    let on_surface_variant = fg(
        "on_surface_variant",
        NeutralVariant,
        30,
        80,
        surfaces.to_vec(),
        AA_TEXT,
    );
    let outline = fg(
        "outline",
        NeutralVariant,
        50,
        60,
        surfaces.to_vec(),
        AA_CONTROL,
    );
    let primary = fg("primary", Primary, 35, 70, surfaces.to_vec(), AA_TEXT);
    let on_primary = fg("on_primary", Primary, 100, 10, vec![primary], AA_TEXT);
    let on_primary_container = fg(
        "on_primary_container",
        Primary,
        10,
        90,
        with(primary_container),
        AA_TEXT,
    );
    let on_secondary_container = fg(
        "on_secondary_container",
        Secondary,
        10,
        90,
        with(secondary_container),
        AA_TEXT,
    );
    let on_tertiary_container = fg(
        "on_tertiary_container",
        Tertiary,
        10,
        85,
        with(tertiary_container),
        AA_TEXT,
    );
    let error = fg("error", Error, 40, 80, surfaces.to_vec(), AA_TEXT);
    let on_error = fg("on_error", Error, 100, 20, vec![error], AA_TEXT);
    let on_error_container = fg(
        "on_error_container",
        Error,
        10,
        90,
        with(error_container),
        AA_TEXT,
    );
    let success = fg("success", Success, 40, 80, surfaces.to_vec(), AA_TEXT);
    let on_success = fg("on_success", Success, 100, 20, vec![success], AA_TEXT);
    let warning = fg("warning", Warning, 40, 80, surfaces.to_vec(), AA_TEXT);
    let on_warning = fg("on_warning", Warning, 100, 20, vec![warning], AA_TEXT);

    let [surface, lowest, low, container, high, highest] = surfaces;
    let roles = Roles {
        primary,
        on_primary,
        primary_container,
        on_primary_container,
        secondary_container,
        on_secondary_container,
        tertiary_container,
        on_tertiary_container,
        surface,
        surface_container_lowest: lowest,
        surface_container_low: low,
        surface_container: container,
        surface_container_high: high,
        surface_container_highest: highest,
        on_surface,
        on_surface_variant,
        outline,
        outline_variant: at(NeutralVariant, 80, 30),
        error,
        on_error,
        error_container,
        on_error_container,
        success,
        on_success,
        warning,
        on_warning,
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

    /// Every (foreground, background, minimum ratio) pair the views draw.
    fn pairs(r: &Roles) -> Vec<(&'static str, Color32, &'static str, Color32, f64)> {
        let surfaces = [
            ("surface", r.surface),
            ("surface_container_lowest", r.surface_container_lowest),
            ("surface_container_low", r.surface_container_low),
            ("surface_container", r.surface_container),
            ("surface_container_high", r.surface_container_high),
            ("surface_container_highest", r.surface_container_highest),
        ];
        let mut out = Vec::new();
        let on_fill = [
            ("on_primary", r.on_primary, "primary", r.primary),
            ("on_error", r.on_error, "error", r.error),
            ("on_success", r.on_success, "success", r.success),
            ("on_warning", r.on_warning, "warning", r.warning),
        ];
        for (f, fc, b, bc) in on_fill {
            out.push((f, fc, b, bc, 4.5));
        }
        let on_container = [
            (
                "on_primary_container",
                r.on_primary_container,
                "primary_container",
                r.primary_container,
            ),
            (
                "on_secondary_container",
                r.on_secondary_container,
                "secondary_container",
                r.secondary_container,
            ),
            (
                "on_tertiary_container",
                r.on_tertiary_container,
                "tertiary_container",
                r.tertiary_container,
            ),
            (
                "on_error_container",
                r.on_error_container,
                "error_container",
                r.error_container,
            ),
        ];
        for (f, fc, b, bc) in on_container {
            out.push((f, fc, b, bc, 4.5));
            for (s, sc) in surfaces {
                out.push((f, fc, s, sc, 4.5));
            }
        }
        let on_surfaces = [
            ("on_surface", r.on_surface, 4.5),
            ("on_surface_variant", r.on_surface_variant, 4.5),
            ("primary", r.primary, 4.5),
            ("error", r.error, 4.5),
            ("success", r.success, 4.5),
            ("warning", r.warning, 4.5),
            ("outline", r.outline, 3.0),
        ];
        for (f, fc, min) in on_surfaces {
            for (s, sc) in surfaces {
                out.push((f, fc, s, sc, min));
            }
        }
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
            // harmonising rotates at most 15° towards the seed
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

    #[test]
    fn roles_use_the_planned_tones() {
        let s = seed("Lime");
        let light = roles(s, false);
        assert_eq!(light.surface, tone(s, Pal::Neutral, 98));
        assert_eq!(light.surface_container_highest, tone(s, Pal::Neutral, 90));
        assert_eq!(light.primary_container, tone(s, Pal::Primary, 85));
        assert_eq!(light.tertiary_container, tone(s, Pal::Tertiary, 88));
        assert_eq!(light.outline_variant, tone(s, Pal::NeutralVariant, 80));
        assert_eq!(light.error, tone(s, Pal::Error, 40));
        let dark = roles(s, true);
        assert_eq!(dark.surface, tone(s, Pal::Neutral, 6));
        assert_eq!(dark.surface_container_lowest, tone(s, Pal::Neutral, 4));
        assert_eq!(dark.secondary_container, tone(s, Pal::Secondary, 30));
        assert_eq!(dark.on_tertiary_container, tone(s, Pal::Tertiary, 85));
        assert_eq!(dark.outline, tone(s, Pal::NeutralVariant, 60));
        assert_eq!(dark.error_container, tone(s, Pal::Error, 30));
    }
}
