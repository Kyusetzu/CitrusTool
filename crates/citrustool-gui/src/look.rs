//! The Graphite citrus look: colour tokens and the CPU-generated, seamless ground tile.

use eframe::egui::{Color32, ColorImage, Theme};

/// feDiffuseLighting-style surface scale of the height field.
const SURFACE_SCALE: f32 = 1.5;
/// Contrast of the lit layer before it is overlaid, so the pores read at the 4 px base frequency.
const LIGHT_GAIN: f32 = 2.0;
/// Opacity of the whole juice-cell layer (white in dark, black in light).
const JUICE_LAYER: f32 = 0.10;
const JUICE_LAYER_LIGHT: f32 = 0.08;
/// Opacity of the lit pore layer: overlay in dark, multiply in light.
const PORES: f32 = 0.80;
const PORES_LIGHT: f32 = 0.45;
/// The lowest factor of the light pore layer, so the deepest pore stays light enough for text
/// even under a segment wall and a neighbouring panel's shadow.
const LIGHT_PORE_FLOOR: f32 = 0.62;
/// The highest factor of the light pore layer: just above 1, so the pores read as dark pits
/// (the mockup's multiply) and the ground shows no white specks.
const LIGHT_PORE_CEILING: f32 = 1.15;
/// Opacity of the cell outline (full white) and of the cell fill inside the layer.
const JUICE_STROKE: f32 = 1.0;
const JUICE_FILL: f32 = 0.025;

/// The full range of the light grain's grey: 201 to 255, centred on 228, 13 below the glass.
const LIGHT_GRAIN_SPAN: f32 = 54.0;

/// The fixed seed of the ground tile, so the ground looks the same on every start.
pub(crate) const GROUND_SEED: u32 = 0x00C1_7205;

/// `GLASS` composited over `GROUND` in each look (checked by a test); the status chips sit on it.
const DARK_GLASS_ON_GROUND: Color32 = Color32::from_rgb(28, 28, 31);
const LIGHT_GLASS_ON_GROUND: Color32 = Color32::from_rgb(241, 241, 243);

/// A colour at `a` alpha in premultiplied form (rounded), usable in constants.
const fn veil(r: u8, g: u8, b: u8, a: u8) -> Color32 {
    const fn m(c: u8, a: u8) -> u8 {
        ((c as u32 * a as u32 + 127) / 255) as u8
    }
    Color32::from_rgba_premultiplied(m(r, a), m(g, a), m(b, a), a)
}

/// `c` at `a` alpha composited over the opaque `base`, usable in constants.
const fn chip(c: (u8, u8, u8), a: u8, base: Color32) -> Color32 {
    const fn m(c: u8, b: u8, a: u8) -> u8 {
        ((c as u32 * a as u32 + b as u32 * (255 - a as u32) + 127) / 255) as u8
    }
    Color32::from_rgb(
        m(c.0, base.r(), a),
        m(c.1, base.g(), a),
        m(c.2, base.b(), a),
    )
}

/// The colour and shadow tokens of one look. Translucent colours are premultiplied.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tokens {
    pub ground: Color32,
    /// The translucent glass of panels and bars.
    pub glass: Color32,
    /// The denser glass of windows and expert views.
    pub window_glass: Color32,
    /// `glass` composited over `ground`: the opaque fill of popups, menus and windows.
    pub glass_on_ground: Color32,
    pub edge: Color32,
    pub edge_strong: Color32,
    /// The inset line along the top edge of the glass.
    pub top_line: Color32,
    /// The line between rows.
    pub rule: Color32,
    /// Inputs and insets.
    pub well: Color32,
    pub selected: Color32,
    /// The first step up from the glass (code blocks, the palette's `container`); not in the
    /// mockups, set between the glass and `quiet`.
    pub raised: Color32,
    /// The fill of a quiet button.
    pub quiet: Color32,
    pub text: Color32,
    pub body: Color32,
    pub muted: Color32,
    pub action: Color32,
    pub on_action: Color32,
    pub ok: Color32,
    /// The status chips' fills: their tint composited over `glass_on_ground`, so the status
    /// text keeps its contrast whatever ground lies under the glass.
    pub ok_fill: Color32,
    pub warn: Color32,
    pub warn_fill: Color32,
    /// Shadows as (x offset, y offset, blur, alpha, colour).
    pub panel_shadow: (f32, f32, f32, f32, Color32),
    pub window_shadow: (f32, f32, f32, f32, Color32),
}

/// The two looks (Graphite citrus in dark, Fog in light) and the radii they share.
pub struct Look;

impl Look {
    pub const DARK: Tokens = Tokens {
        ground: Color32::from_rgb(0x1B, 0x1C, 0x1F),
        // rgba(28,29,32,0.67); windows 0.12 denser
        glass: Color32::from_rgba_premultiplied(19, 19, 21, 171),
        window_glass: veil(28, 29, 32, 201),
        glass_on_ground: DARK_GLASS_ON_GROUND,
        edge: Color32::from_rgba_premultiplied(33, 33, 33, 33),
        edge_strong: veil(255, 255, 255, 41),
        top_line: Color32::from_rgba_premultiplied(26, 26, 26, 26),
        rule: veil(255, 255, 255, 20),
        well: Color32::from_rgba_premultiplied(0, 0, 0, 80),
        selected: veil(255, 255, 255, 28),
        raised: veil(255, 255, 255, 10),
        quiet: veil(255, 255, 255, 18),
        text: Color32::from_rgb(0xEC, 0xED, 0xEF),
        body: Color32::from_rgb(0xCD, 0xD0, 0xD5),
        muted: Color32::from_rgb(0xA7, 0xAB, 0xB2),
        action: Color32::from_rgb(0xE6, 0xE8, 0xEB),
        on_action: Color32::from_rgb(0x13, 0x14, 0x17),
        ok: Color32::from_rgb(0x9C, 0xD4, 0x9A),
        ok_fill: chip((0x9C, 0xD4, 0x9A), 33, DARK_GLASS_ON_GROUND),
        warn: Color32::from_rgb(0xE9, 0xC2, 0x7A),
        warn_fill: chip((0xE9, 0xC2, 0x7A), 33, DARK_GLASS_ON_GROUND),
        panel_shadow: (0.0, 18.0, 40.0, 0.40, Color32::BLACK),
        window_shadow: (0.0, 30.0, 70.0, 0.55, Color32::BLACK),
    };

    pub const LIGHT: Tokens = Tokens {
        ground: Color32::from_rgb(0xE4, 0xE5, 0xE8),
        // rgba(246,246,248,0.70); windows and expert views 0.82
        glass: veil(246, 246, 248, 179),
        window_glass: veil(246, 246, 248, 209),
        glass_on_ground: LIGHT_GLASS_ON_GROUND,
        edge: veil(0, 0, 0, 26),
        edge_strong: veil(0, 0, 0, 41),
        top_line: veil(255, 255, 255, 191),
        rule: veil(0, 0, 0, 20),
        // the mockup's rgba(0,0,0,0.045) over `glass_on_ground`, laid on at 80 % so the ground
        // under it cannot take muted text below AA
        well: veil(230, 230, 232, 204),
        selected: veil(255, 255, 255, 217),
        // white 30 %, below the quiet button's 55 %
        raised: veil(255, 255, 255, 77),
        quiet: veil(255, 255, 255, 140),
        text: Color32::from_rgb(0x1C, 0x1D, 0x20),
        body: Color32::from_rgb(0x3A, 0x3D, 0x42),
        muted: Color32::from_rgb(0x5C, 0x60, 0x68),
        action: Color32::from_rgb(0x1E, 0x20, 0x24),
        on_action: Color32::from_rgb(0xF3, 0xF4, 0xF5),
        ok: Color32::from_rgb(0x2F, 0x6B, 0x34),
        // ok at 11 % and rgba(160,110,0,0.13), over the glass on the ground
        ok_fill: chip((0x2F, 0x6B, 0x34), 28, LIGHT_GLASS_ON_GROUND),
        warn: Color32::from_rgb(0x7A, 0x53, 0x00),
        warn_fill: chip((160, 110, 0), 33, LIGHT_GLASS_ON_GROUND),
        panel_shadow: (0.0, 14.0, 34.0, 0.10, Color32::from_rgb(30, 32, 36)),
        window_shadow: (0.0, 26.0, 60.0, 0.18, Color32::from_rgb(30, 32, 36)),
    };

    pub const PANEL_RADIUS: f32 = 22.0;
    pub const BAR_RADIUS: f32 = 18.0;
    pub const ROW_RADIUS: f32 = 12.0;

    /// The tokens of `theme`.
    pub fn of(theme: Theme) -> &'static Tokens {
        match theme {
            Theme::Dark => &Self::DARK,
            Theme::Light => &Self::LIGHT,
        }
    }
}

/// The colour of the 3 px segment walls: white at 5 % in dark, black at 4 % in light.
pub fn wall(theme: Theme) -> Color32 {
    match theme {
        Theme::Dark => Color32::from_white_alpha(13),
        Theme::Light => Color32::from_black_alpha(10),
    }
}

/// The premultiplied `veil` composited over the opaque `under`.
pub fn over(veil: Color32, under: Color32) -> Color32 {
    let k = 1.0 - f32::from(veil.a()) / 255.0;
    let mix = |v: u8, u: u8| (f32::from(v) + f32::from(u) * k).round().min(255.0) as u8;
    Color32::from_rgb(
        mix(veil.r(), under.r()),
        mix(veil.g(), under.g()),
        mix(veil.b(), under.b()),
    )
}

/// WCAG contrast ratio of two colours (alpha ignored).
pub fn contrast(fg: Color32, bg: Color32) -> f32 {
    fn lin(c: u8) -> f32 {
        let c = f32::from(c) / 255.0;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }
    fn lum(c: Color32) -> f32 {
        0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
    }
    let (a, b) = (lum(fg), lum(bg));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// A hash of lattice coordinates to [0, 1).
fn hash(seed: u32, a: u32, b: u32, c: u32) -> f32 {
    let mut h = seed
        .wrapping_mul(0x9E37_79B1)
        .wrapping_add(a.wrapping_mul(0x85EB_CA6B))
        ^ b.wrapping_mul(0xC2B2_AE35).rotate_left(13)
        ^ c.wrapping_mul(0x27D4_EB2F).rotate_left(7);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7FEB_352D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846C_A68B);
    h ^= h >> 16;
    (h >> 8) as f32 / (1u32 << 24) as f32
}

/// A periodic value-noise octave: random values on a `cells` x `cells` lattice that wraps.
struct Octave {
    cells: usize,
    lattice: Vec<f32>,
}

impl Octave {
    fn new(seed: u32, octave: u32, cells: usize) -> Self {
        let lattice = (0..cells * cells)
            .map(|i| hash(seed, octave, (i % cells) as u32, (i / cells) as u32))
            .collect();
        Self { cells, lattice }
    }

    /// Smooth-interpolated noise at a lattice position (`fx`, `fy` in lattice cells).
    fn at(&self, fx: f32, fy: f32) -> f32 {
        let (ix, iy) = (fx.floor(), fy.floor());
        let (tx, ty) = (fx - ix, fy - iy);
        let smooth = |t: f32| t * t * (3.0 - 2.0 * t);
        let (sx, sy) = (smooth(tx), smooth(ty));
        let n = self.cells;
        let (x0, y0) = (ix as usize % n, iy as usize % n);
        let (x1, y1) = ((x0 + 1) % n, (y0 + 1) % n);
        let v = |x: usize, y: usize| self.lattice[y * n + x];
        let top = v(x0, y0) + (v(x1, y0) - v(x0, y0)) * sx;
        let bottom = v(x0, y1) + (v(x1, y1) - v(x0, y1)) * sx;
        top + (bottom - top) * sy
    }
}

/// Two-octave fractal height of the whole tile; periodic with `px`.
fn height_field(seed: u32, px: usize, base_cells: usize) -> Vec<f32> {
    let (a, b) = (
        Octave::new(seed, 0, base_cells),
        Octave::new(seed, 1, base_cells * 2),
    );
    let per_px = base_cells as f32 / px as f32;
    let mut out = Vec::with_capacity(px * px);
    for y in 0..px {
        for x in 0..px {
            let (fx, fy) = (x as f32 * per_px, y as f32 * per_px);
            out.push((a.at(fx, fy) + 0.5 * b.at(fx * 2.0, fy * 2.0)) / 1.5);
        }
    }
    out
}

fn overlay(base: f32, top: f32) -> f32 {
    if base < 0.5 {
        2.0 * base * top
    } else {
        1.0 - 2.0 * (1.0 - base) * (1.0 - top)
    }
}

/// Alpha of the juice cells at one pixel, wrapping at the tile edge. With the layer at
/// `JUICE_LAYER` (0.10) the effective alphas are 0.10 for the stroke and 0.0025 for the fill.
fn juice_alpha(px: usize, x: f32, y: f32, layer: f32) -> f32 {
    let s = px as f32 / 512.0;
    // The 28 x 46 logical px grid is fitted to 18 x 11 cells (28.4 x 46.5) so the tile wraps.
    let (cols, rows) = (18_i64, 11_i64);
    let (cw, ch) = (px as f32 / cols as f32, px as f32 / rows as f32);
    let (a, b) = (5.6 * s, 18.0 * s);
    let half_stroke = 0.4 * s;
    let (sin, cos) = (-24.0_f32).to_radians().sin_cos();
    let (cx0, cy0) = ((x / cw).floor() as i64, (y / ch).floor() as i64);
    // A rotated ellipse reaches about 8.9 logical px in x and 16.6 in y from its centre, both
    // inside half a cell (14.2 and 23.3), so only the own cell and the neighbours on the nearer side can cover this pixel.
    let near = |frac: f32| if frac < 0.5 { -1 } else { 1 };
    let (nx, ny) = (near(x / cw - cx0 as f32), near(y / ch - cy0 as f32));
    let reach2 = (b + half_stroke + 1.0).powi(2);
    let mut best = 0.0_f32;
    for gy in [0, ny] {
        for gx in [0, nx] {
            let (cx, cy) = (cx0 + gx, cy0 + gy);
            let (centre_x, centre_y) = ((cx as f32 + 0.5) * cw, (cy as f32 + 0.5) * ch);
            let (dx, dy) = (x - centre_x, y - centre_y);
            if dx * dx + dy * dy > reach2 {
                continue;
            }
            let (u, v) = (dx * cos + dy * sin, -dx * sin + dy * cos);
            let r = ((u / a).powi(2) + (v / b).powi(2)).sqrt();
            // Distance to the outline from the gradient of r, so the stroke has one width all round.
            let grad = ((u / (a * a)).powi(2) + (v / (b * b)).powi(2)).sqrt() / r.max(1e-6);
            let dist = (r - 1.0) / grad.max(1e-6);
            let stroke = (half_stroke - dist.abs() + 0.5).clamp(0.0, 1.0);
            let fill = if r < 1.0 { JUICE_FILL } else { 0.0 };
            let alpha = layer * fill.max(JUICE_STROKE * stroke);
            best = best.max(alpha);
        }
    }
    best
}

/// The seamless ground texture of `theme`; `px` is the physical size of a 512 logical-pixel tile.
pub fn ground_tile(px: usize, seed: u32, theme: Theme) -> ColorImage {
    let s = px as f32 / 512.0;
    let base_cells = ((px as f32 / (4.0 * s)).round() as usize).max(1);
    let heights = height_field(seed, px, base_cells);
    let h = |x: i64, y: i64| {
        let n = px as i64;
        heights[(y.rem_euclid(n) as usize) * px + x.rem_euclid(n) as usize]
    };
    let (az, el) = (235.0_f32.to_radians(), 52.0_f32.to_radians());
    let light = [az.cos() * el.cos(), az.sin() * el.cos(), el.sin()];
    // Diffuse light per pixel; the layer is centred on its own mean so it adds texture, not
    // brightness.
    let mut diffuse = Vec::with_capacity(px * px);
    for y in 0..px as i64 {
        for x in 0..px as i64 {
            let dx = (h(x + 1, y) - h(x - 1, y)) * 0.5;
            let dy = (h(x, y + 1) - h(x, y - 1)) * 0.5;
            let (nx, ny) = (-SURFACE_SCALE * dx, -SURFACE_SCALE * dy);
            let len = (nx * nx + ny * ny + 1.0).sqrt();
            diffuse.push((nx * light[0] + ny * light[1] + light[2]) / len);
        }
    }
    let mean = diffuse.iter().sum::<f32>() / diffuse.len() as f32;
    let ground = Look::of(theme).ground;
    let dark = theme == Theme::Dark;
    let layer = if dark { JUICE_LAYER } else { JUICE_LAYER_LIGHT };
    let mut pixels = Vec::with_capacity(px * px);
    for (i, d) in diffuse.iter().enumerate() {
        let (x, y) = ((i % px) as f32 + 0.5, (i / px) as f32 + 0.5);
        let juice = juice_alpha(px, x, y, layer);
        let mut rgb = [0u8; 3];
        for (c, out) in rgb.iter_mut().enumerate() {
            let base = f32::from([ground.r(), ground.g(), ground.b()][c]) / 255.0;
            let v = if dark {
                // white cells over the overlaid pores
                let top = (0.5 + (d - mean) * LIGHT_GAIN).clamp(0.0, 1.0);
                let lit = base + PORES * (overlay(base, top) - base);
                lit + juice * (1.0 - lit)
            } else {
                // multiplied pores, centred on 1 so they shade the pores and not the whole
                // ground, held to a floor so text on the glass keeps AA and to a ceiling just
                // above 1 so they do not brighten to white; black cells over them
                let top =
                    (1.0 + (d - mean) * LIGHT_GAIN).clamp(LIGHT_PORE_FLOOR, LIGHT_PORE_CEILING);
                let lit = base + PORES_LIGHT * (base * top - base);
                lit * (1.0 - juice)
            };
            *out = (v * 255.0).round().clamp(0.0, 255.0) as u8;
        }
        pixels.push(Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
    }
    ColorImage::new([px, px], pixels)
}

/// The light grain's grey for a noise value `r` in [0, 1): centred half its span below white, so
/// the noise is symmetric and never clips.
fn light_grain_grey(r: f32) -> f32 {
    255.0 - LIGHT_GRAIN_SPAN / 2.0 + (r - 0.5) * LIGHT_GRAIN_SPAN
}

/// Fine grain for the panes (5 % in dark, 4 % in light): per-pixel noise, grey with a constant
/// low alpha. Dark's is mid-grey; light's sits just under the light glass and reaches up to white
/// without clipping, so like the mockup's overlay it adds texture without darkening the panes.
pub fn grain_tile(px: usize, seed: u32, theme: Theme) -> ColorImage {
    let dark = theme == Theme::Dark;
    let alpha = if dark { 13 } else { 10 };
    let pixels = (0..px * px)
        .map(|i| {
            let r = hash(seed, 7, (i % px) as u32, (i / px) as u32);
            let v = if dark {
                (0.5 + (r - 0.5) * 0.85) * 255.0
            } else {
                light_grain_grey(r)
            };
            let v = v.round().clamp(0.0, 255.0) as u8;
            Color32::from_rgba_unmultiplied(v, v, v, alpha)
        })
        .collect();
    ColorImage::new([px, px], pixels)
}

/// Test helpers shared with the theme tests: the worst-case surface text sits on.
#[cfg(test)]
pub(crate) mod worst_case {
    use super::*;

    fn lum(c: Color32) -> f32 {
        0.2126 * f32::from(c.r()) + 0.7152 * f32::from(c.g()) + 0.0722 * f32::from(c.b())
    }

    /// The glass of `theme` composited over an opaque `bg`.
    pub(crate) fn glass_over(theme: Theme, bg: Color32) -> Color32 {
        let glass = Look::of(theme).glass;
        let a = f32::from(glass.a()) / 255.0;
        let g = glass.to_srgba_unmultiplied();
        let mix = |t: u8, b: u8| (f32::from(t) * a + f32::from(b) * (1.0 - a)).round() as u8;
        Color32::from_rgb(mix(g[0], bg.r()), mix(g[1], bg.g()), mix(g[2], bg.b()))
    }

    /// A premultiplied veil composited over an opaque colour.
    pub(crate) fn veil_over(veil: Color32, under: Color32) -> Color32 {
        over(veil, under)
    }

    /// The tile sizes of densities 0.5, 1 and 2.
    const SIZES: [usize; 3] = [256, 512, 1024];

    fn extreme(theme: Theme, pixels: impl Iterator<Item = Color32>) -> Color32 {
        let by_lum = |a: &Color32, b: &Color32| lum(*a).total_cmp(&lum(*b));
        if theme == Theme::Dark {
            pixels.max_by(by_lum)
        } else {
            pixels.min_by(by_lum)
        }
        .unwrap()
    }

    /// The pane grain pixel closest to the text of `theme`, over `under`.
    fn grain_over(theme: Theme, px: usize, under: Color32) -> Color32 {
        let grain = grain_tile(px, GROUND_SEED, theme);
        extreme(theme, grain.pixels.iter().map(|g| veil_over(*g, under)))
    }

    /// The lightest pixel of the shipped dark ground tile at `px`, under the glass.
    pub(crate) fn lightest_under_glass(px: usize) -> Color32 {
        let img = ground_tile(px, GROUND_SEED, Theme::Dark);
        glass_over(
            Theme::Dark,
            extreme(Theme::Dark, img.pixels.iter().copied()),
        )
    }

    /// The darkest pixel of the shipped light ground tile at `px`, under a segment wall, a
    /// neighbouring panel's shadow, the glass and the darkest pane grain.
    pub(crate) fn darkest_under_glass(px: usize) -> Color32 {
        let img = ground_tile(px, GROUND_SEED, Theme::Light);
        let ground = extreme(Theme::Light, img.pixels.iter().copied());
        let wall = veil_over(wall(Theme::Light), ground);
        // a blurred shadow never exceeds its colour's alpha, so the full panel shadow is the
        // most a neighbour's shadow can add where it falls under this glass
        let (.., alpha, colour) = Look::LIGHT.panel_shadow;
        let shadow = Color32::from_rgba_unmultiplied(
            colour.r(),
            colour.g(),
            colour.b(),
            (alpha * 255.0).round() as u8,
        );
        let glass = glass_over(Theme::Light, veil_over(shadow, wall));
        grain_over(Theme::Light, px, glass)
    }

    /// The worst case text of `theme` sits on over every tile size: the lightest glass in dark,
    /// the darkest in light.
    pub(crate) fn under_glass(theme: Theme) -> Color32 {
        let each = SIZES.map(|px| match theme {
            Theme::Dark => lightest_under_glass(px),
            Theme::Light => darkest_under_glass(px),
        });
        extreme(theme, each.into_iter())
    }
}

#[cfg(test)]
mod tests {
    use super::worst_case::*;
    use super::*;

    fn lum(c: Color32) -> f32 {
        0.2126 * f32::from(c.r()) + 0.7152 * f32::from(c.g()) + 0.0722 * f32::from(c.b())
    }

    fn column_diff(img: &ColorImage, a: usize, b: usize) -> f32 {
        let w = img.size[0];
        let sum: f32 = (0..img.size[1])
            .map(|y| (lum(img.pixels[y * w + a]) - lum(img.pixels[y * w + b])).abs())
            .sum();
        sum / img.size[1] as f32
    }

    fn row_diff(img: &ColorImage, a: usize, b: usize) -> f32 {
        let w = img.size[0];
        let sum: f32 = (0..w)
            .map(|x| (lum(img.pixels[a * w + x]) - lum(img.pixels[b * w + x])).abs())
            .sum();
        sum / w as f32
    }

    /// FNV-1a over the RGBA bytes of an image.
    fn checksum(img: &ColorImage) -> u64 {
        img.pixels
            .iter()
            .flat_map(|p| p.to_array())
            .fold(0xCBF2_9CE4_8422_2325, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01B3)
            })
    }

    const DARK: Theme = Theme::Dark;
    const LIGHT: Theme = Theme::Light;

    #[test]
    fn dark_tile_is_unchanged() {
        // checksums of the dark tiles taken before the light look was added
        assert_eq!(
            checksum(&ground_tile(64, GROUND_SEED, DARK)),
            0x29C9_D31C_D140_9D76
        );
        assert_eq!(checksum(&grain_tile(64, 1, DARK)), 0x1B5A_AB8D_E782_1CAD);
    }

    fn assert_seeded(theme: Theme) {
        assert_eq!(
            ground_tile(128, 1, theme).pixels,
            ground_tile(128, 1, theme).pixels
        );
        assert_ne!(
            ground_tile(128, 1, theme).pixels,
            ground_tile(128, 2, theme).pixels
        );
    }

    fn assert_wraps(theme: Theme) {
        let px = 256;
        let img = ground_tile(px, 3, theme);
        // The seam must look like any other pair of neighbours (average over all of them, since
        // one pair alone is statistical noise).
        let cols = (0..px - 1)
            .map(|c| column_diff(&img, c, c + 1))
            .sum::<f32>()
            / (px - 1) as f32;
        let rows = (0..px - 1).map(|r| row_diff(&img, r, r + 1)).sum::<f32>() / (px - 1) as f32;
        assert!(column_diff(&img, 0, px - 1) <= cols * 1.1);
        assert!(row_diff(&img, 0, px - 1) <= rows * 1.1);
    }

    /// Mean and standard deviation of the luminance of `theme`'s tile.
    fn mean_and_std(theme: Theme) -> (f32, f32) {
        let img = ground_tile(256, 3, theme);
        let l: Vec<f32> = img.pixels.iter().map(|p| lum(*p)).collect();
        let mean = l.iter().sum::<f32>() / l.len() as f32;
        let var = l.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / l.len() as f32;
        (mean, var.sqrt())
    }

    fn assert_fast(theme: Theme) {
        let t = std::time::Instant::now();
        let _ = ground_tile(1024, 3, theme);
        let ms = t.elapsed().as_millis();
        eprintln!("ground_tile(1024, {theme:?}) took {ms} ms");
        assert!(ms < 50, "{ms} ms");
    }

    #[test]
    fn ground_tile_is_the_same_for_the_same_seed() {
        assert_seeded(DARK);
    }

    #[test]
    fn light_tile_is_the_same_for_the_same_seed() {
        assert_seeded(LIGHT);
    }

    #[test]
    fn ground_tile_wraps() {
        assert_wraps(DARK);
    }

    #[test]
    fn light_tile_wraps() {
        assert_wraps(LIGHT);
    }

    #[test]
    fn ground_is_dark_with_visible_pores() {
        let (mean, std) = mean_and_std(DARK);
        let ground = lum(Look::DARK.ground);
        assert!((mean - ground).abs() <= 6.0, "mean {mean} vs {ground}");
        assert!(std >= 4.0, "std {std}");
    }

    #[test]
    fn light_pores_are_pits_without_white_specks() {
        // the pores darken like the mockup's multiply; the brightest pixel stays near the ground
        let ground = lum(Look::LIGHT.ground);
        for px in [256, 512, 1024] {
            let img = ground_tile(px, GROUND_SEED, LIGHT);
            let brightest = img.pixels.iter().map(|c| lum(*c)).fold(0.0, f32::max);
            assert!(
                brightest <= ground + 16.0,
                "px {px}: {brightest} vs {ground}"
            );
        }
    }

    #[test]
    fn light_ground_is_light_with_visible_pores() {
        let (mean, std) = mean_and_std(LIGHT);
        let ground = lum(Look::LIGHT.ground);
        assert!(mean >= 200.0, "mean {mean}");
        assert!((mean - ground).abs() <= 8.0, "mean {mean} vs {ground}");
        assert!(std >= 4.0, "std {std}");
    }

    #[test]
    fn text_meets_aa_on_the_lightest_ground() {
        for px in [256, 512, 1024] {
            let under = lightest_under_glass(px);
            assert!(contrast(Look::DARK.text, under) >= 4.5, "px {px}");
            assert!(
                contrast(Look::DARK.muted, under) >= 4.5,
                "px {px}: {}",
                contrast(Look::DARK.muted, under)
            );
        }
    }

    #[test]
    fn light_text_reaches_aa_over_the_darkest_ground() {
        let l = &Look::LIGHT;
        let p = crate::theme::palette(LIGHT);
        for px in [256, 512, 1024] {
            let glass = darkest_under_glass(px);
            for (surface, under) in [("glass", glass), ("well", veil_over(l.well, glass))] {
                for (name, c) in [
                    ("text", l.text),
                    ("body", l.body),
                    ("muted", l.muted),
                    ("ok", l.ok),
                    ("warn", l.warn),
                    ("error", p.error),
                ] {
                    let ratio = contrast(c, under);
                    assert!(ratio >= 4.5, "px {px}: {name} on {surface} is {ratio:.2}");
                }
            }
        }
        for t in [Look::DARK, Look::LIGHT] {
            for (name, c, fill) in [("ok", t.ok, t.ok_fill), ("warn", t.warn, t.warn_fill)] {
                let ratio = contrast(c, fill);
                assert!(ratio >= 4.5, "{name} on its fill is {ratio:.2}");
            }
        }
        for (fill, text) in [
            (p.text_tag, p.on_text_tag),
            (p.texture_tag, p.on_texture_tag),
            (p.audio_tag, p.on_audio_tag),
            (p.model_tag, p.on_model_tag),
        ] {
            let ratio = contrast(text, fill);
            assert!(ratio >= 4.5, "tag {text:?} on {fill:?} is {ratio:.2}");
        }
        assert!(contrast(l.on_action, l.action) >= 4.5);
    }

    #[test]
    fn juice_alphas_are_stroke_ten_percent_and_fill_a_quarter_percent() {
        let px = 512;
        let cell_centre = juice_alpha(
            px,
            0.5 * px as f32 / 18.0,
            0.5 * px as f32 / 11.0,
            JUICE_LAYER,
        );
        assert!((cell_centre - 0.0025).abs() < 1e-6, "fill {cell_centre}");
        let peak = (0..px * px)
            .map(|i| {
                juice_alpha(
                    px,
                    (i % px) as f32 + 0.5,
                    (i / px) as f32 + 0.5,
                    JUICE_LAYER,
                )
            })
            .fold(0.0_f32, f32::max);
        assert!((0.085..=0.10 + 1e-6).contains(&peak), "stroke {peak}");
    }

    #[test]
    fn glass_on_ground_is_the_glass_over_the_ground() {
        for t in [Look::DARK, Look::LIGHT] {
            let a = f32::from(t.glass.a()) / 255.0;
            let mix = |g: u8, b: u8| (f32::from(g) + f32::from(b) * (1.0 - a)).round() as u8;
            let (g, b) = (t.glass, t.ground);
            assert_eq!(
                t.glass_on_ground,
                Color32::from_rgb(mix(g.r(), b.r()), mix(g.g(), b.g()), mix(g.b(), b.b()))
            );
        }
    }

    #[test]
    fn light_tokens_are_the_mockup_values() {
        let l = Look::LIGHT;
        // `want` is unmultiplied; the token is premultiplied
        let close = |c: Color32, want: [u8; 4]| {
            let a = f32::from(want[3]) / 255.0;
            let pre = want.map(|v| f32::from(v) * a);
            let got = c.to_array();
            assert_eq!(got[3], want[3], "{got:?} vs {want:?}");
            assert!(
                got.iter()
                    .zip(pre)
                    .take(3)
                    .all(|(g, w)| (f32::from(*g) - w).abs() <= 0.5),
                "{got:?} vs {want:?}"
            );
        };
        close(l.glass, [246, 246, 248, 179]);
        close(l.window_glass, [246, 246, 248, 209]);
        close(l.edge, [0, 0, 0, 26]);
        close(l.edge_strong, [0, 0, 0, 41]);
        close(l.top_line, [255, 255, 255, 191]);
        close(l.rule, [0, 0, 0, 20]);
        // the well is the mockup's rgba(0,0,0,0.045) over the glass on the ground, laid on
        // denser so the ground under it cannot take muted text below AA
        let well = l.well.to_srgba_unmultiplied();
        let g = l.glass_on_ground.to_array();
        for c in 0..3 {
            let want = f32::from(g[c]) * (1.0 - 0.045);
            assert!((f32::from(well[c]) - want).abs() <= 1.0, "{well:?}");
        }
        assert!(well[3] >= 128, "{well:?}");
        close(l.selected, [255, 255, 255, 217]);
        close(l.quiet, [255, 255, 255, 140]);
        // the chips' fills are their tints over the glass on the ground
        for (fill, tint) in [
            (l.ok_fill, [0x2F_u8, 0x6B, 0x34, 28]),
            (l.warn_fill, [160, 110, 0, 33]),
        ] {
            let a = f32::from(tint[3]) / 255.0;
            let base = l.glass_on_ground.to_array();
            for c in 0..3 {
                let want = f32::from(tint[c]) * a + f32::from(base[c]) * (1.0 - a);
                assert!(
                    (f32::from(fill.to_array()[c]) - want).abs() <= 0.5,
                    "{fill:?}"
                );
            }
            assert_eq!(fill.a(), 255);
        }
        assert_eq!(Look::of(LIGHT), &Look::LIGHT);
        assert_eq!(Look::of(DARK), &Look::DARK);
    }

    #[test]
    fn grain_tile_is_seeded_and_five_percent_in_dark_four_in_light() {
        for (theme, alpha) in [(DARK, 13), (LIGHT, 10)] {
            let g = grain_tile(64, 1, theme);
            assert_eq!(g.pixels, grain_tile(64, 1, theme).pixels);
            assert_ne!(g.pixels, grain_tile(64, 2, theme).pixels);
            assert!(g.pixels.iter().all(|p| p.a() == alpha));
        }
    }

    #[test]
    fn light_grain_does_not_darken_the_glass() {
        let glass = Look::LIGHT.glass_on_ground;
        let grain = grain_tile(512, GROUND_SEED, LIGHT);
        let over: Vec<f32> = grain
            .pixels
            .iter()
            .map(|g| lum(veil_over(*g, glass)))
            .collect();
        let mean = over.iter().sum::<f32>() / over.len() as f32;
        let darkest = over.iter().copied().fold(f32::MAX, f32::min);
        assert!((mean - lum(glass)).abs() <= 1.0, "mean {mean}");
        assert!(lum(glass) - darkest <= 3.0, "darkest {darkest}");
        assert!(
            over.iter().any(|v| (v - lum(glass)).abs() >= 1.0),
            "no grain"
        );
    }

    #[test]
    fn light_grain_is_symmetric_and_does_not_clip() {
        let (lo, mid, hi) = (
            light_grain_grey(0.0),
            light_grain_grey(0.5),
            light_grain_grey(1.0),
        );
        // as far below its centre as above it, the top at white and not past it, the centre
        // under the glass
        assert!(((mid - lo) - (hi - mid)).abs() < 1e-3, "{lo} {mid} {hi}");
        assert!(hi <= 255.0, "{hi}");
        assert!(mid < f32::from(Look::LIGHT.glass_on_ground.g()));
    }

    #[test]
    #[ignore = "timing; run in release"]
    fn ground_tile_is_fast() {
        assert_fast(DARK);
    }

    #[test]
    #[ignore = "timing; run in release"]
    fn light_tile_is_fast() {
        assert_fast(LIGHT);
    }
}
