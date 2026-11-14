//! The Graphite citrus look: colour tokens and the CPU-generated, seamless ground tile.

use eframe::egui::{Color32, ColorImage};

/// feDiffuseLighting-style surface scale of the height field.
const SURFACE_SCALE: f32 = 1.5;
/// Contrast of the lit layer before it is overlaid, so the pores read at the 4 px base frequency.
const LIGHT_GAIN: f32 = 2.0;
/// Opacity of the whole juice-cell layer.
const JUICE_LAYER: f32 = 0.10;
/// Opacity of the cell outline (full white) and of the cell fill inside the layer.
const JUICE_STROKE: f32 = 1.0;
const JUICE_FILL: f32 = 0.025;

/// The fixed seed of the ground tile, so the ground looks the same on every start.
pub(crate) const GROUND_SEED: u32 = 0x00C1_7205;

/// Colour, radius and shadow tokens of the dark look.
pub struct Look;

impl Look {
    pub const GROUND: Color32 = Color32::from_rgb(0x1B, 0x1C, 0x1F);
    // Premultiplied forms of rgba(28,29,32,171), white at 33 and white at 26 (const needs premultiplied).
    pub const GLASS: Color32 = Color32::from_rgba_premultiplied(19, 19, 21, 171);
    /// `GLASS` composited over `GROUND`: the opaque fill of popups, menus and windows.
    pub const GLASS_ON_GROUND: Color32 = Color32::from_rgb(28, 28, 31);
    pub const EDGE: Color32 = Color32::from_rgba_premultiplied(33, 33, 33, 33);
    pub const TOP_LINE: Color32 = Color32::from_rgba_premultiplied(26, 26, 26, 26);
    pub const TEXT: Color32 = Color32::from_rgb(0xEC, 0xED, 0xEF);
    pub const MUTED: Color32 = Color32::from_rgb(0xA7, 0xAB, 0xB2);
    pub const ACTION: Color32 = Color32::from_rgb(0xE6, 0xE8, 0xEB);
    pub const ON_ACTION: Color32 = Color32::from_rgb(0x13, 0x14, 0x17);
    pub const OK: Color32 = Color32::from_rgb(0x9C, 0xD4, 0x9A);
    pub const WARN: Color32 = Color32::from_rgb(0xE9, 0xC2, 0x7A);

    pub const PANEL_RADIUS: f32 = 22.0;
    pub const BAR_RADIUS: f32 = 18.0;
    pub const ROW_RADIUS: f32 = 12.0;

    /// Shadows as (x offset, y offset, blur, alpha).
    pub const PANEL_SHADOW: (f32, f32, f32, f32) = (0.0, 18.0, 40.0, 0.40);
    pub const WINDOW_SHADOW: (f32, f32, f32, f32) = (0.0, 30.0, 70.0, 0.55);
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

/// Alpha of the juice cells at one pixel, wrapping at the tile edge. The layer is at
/// `JUICE_LAYER` (0.10), so the effective alphas are 0.10 for the stroke and 0.0025 for the fill.
fn juice_alpha(px: usize, x: f32, y: f32) -> f32 {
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
            let alpha = JUICE_LAYER * fill.max(JUICE_STROKE * stroke);
            best = best.max(alpha);
        }
    }
    best
}

/// The seamless ground texture; `px` is the physical size of a 512 logical-pixel tile.
pub fn ground_tile(px: usize, seed: u32) -> ColorImage {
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
    let ground = Look::GROUND;
    let mut pixels = Vec::with_capacity(px * px);
    for (i, d) in diffuse.iter().enumerate() {
        let (x, y) = ((i % px) as f32 + 0.5, (i / px) as f32 + 0.5);
        let top = (0.5 + (d - mean) * LIGHT_GAIN).clamp(0.0, 1.0);
        let juice = juice_alpha(px, x, y);
        let mut rgb = [0u8; 3];
        for (c, out) in rgb.iter_mut().enumerate() {
            let base = f32::from([ground.r(), ground.g(), ground.b()][c]) / 255.0;
            let lit = base + 0.80 * (overlay(base, top) - base);
            let v = lit + juice * (1.0 - lit);
            *out = (v * 255.0).round().clamp(0.0, 255.0) as u8;
        }
        pixels.push(Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
    }
    ColorImage::new([px, px], pixels)
}

/// Fine grain for a 5 % overlay: per-pixel noise, grey with a constant low alpha.
pub fn grain_tile(px: usize, seed: u32) -> ColorImage {
    let pixels = (0..px * px)
        .map(|i| {
            let r = hash(seed, 7, (i % px) as u32, (i / px) as u32);
            let v = (0.5 + (r - 0.5) * 0.85) * 255.0;
            let v = v.round() as u8;
            Color32::from_rgba_unmultiplied(v, v, v, 13)
        })
        .collect();
    ColorImage::new([px, px], pixels)
}

/// Test helpers shared with the theme tests: the worst-case surface text sits on in dark.
#[cfg(test)]
pub(crate) mod worst_case {
    use super::*;

    fn lum(c: Color32) -> f32 {
        0.2126 * f32::from(c.r()) + 0.7152 * f32::from(c.g()) + 0.0722 * f32::from(c.b())
    }

    /// `GLASS` composited over an opaque `bg`.
    pub(crate) fn glass_over(bg: Color32) -> Color32 {
        let a = f32::from(Look::GLASS.a()) / 255.0;
        let g = Look::GLASS.to_srgba_unmultiplied();
        let mix = |t: u8, b: u8| (f32::from(t) * a + f32::from(b) * (1.0 - a)).round() as u8;
        Color32::from_rgb(mix(g[0], bg.r()), mix(g[1], bg.g()), mix(g[2], bg.b()))
    }

    /// The lightest pixel of the shipped ground tile at `px`, under the glass.
    pub(crate) fn lightest_under_glass(px: usize) -> Color32 {
        let img = ground_tile(px, GROUND_SEED);
        let lightest = *img
            .pixels
            .iter()
            .max_by(|a, b| lum(**a).total_cmp(&lum(**b)))
            .unwrap();
        glass_over(lightest)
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

    #[test]
    fn ground_tile_is_the_same_for_the_same_seed() {
        assert_eq!(ground_tile(128, 1).pixels, ground_tile(128, 1).pixels);
        assert_ne!(ground_tile(128, 1).pixels, ground_tile(128, 2).pixels);
    }

    #[test]
    fn ground_tile_wraps() {
        let px = 256;
        let img = ground_tile(px, 3);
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

    #[test]
    fn ground_is_dark_with_visible_pores() {
        let img = ground_tile(256, 3);
        let l: Vec<f32> = img.pixels.iter().map(|p| lum(*p)).collect();
        let mean = l.iter().sum::<f32>() / l.len() as f32;
        let var = l.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / l.len() as f32;
        assert!(
            (mean - lum(Look::GROUND)).abs() <= 6.0,
            "mean {mean} vs {}",
            lum(Look::GROUND)
        );
        assert!(var.sqrt() >= 4.0, "std {}", var.sqrt());
    }

    #[test]
    fn text_meets_aa_on_the_lightest_ground() {
        for px in [256, 512, 1024] {
            let under = lightest_under_glass(px);
            assert!(contrast(Look::TEXT, under) >= 4.5, "px {px}");
            assert!(
                contrast(Look::MUTED, under) >= 4.5,
                "px {px}: {}",
                contrast(Look::MUTED, under)
            );
        }
    }

    #[test]
    fn juice_alphas_are_stroke_ten_percent_and_fill_a_quarter_percent() {
        let px = 512;
        let cell_centre = juice_alpha(px, 0.5 * px as f32 / 18.0, 0.5 * px as f32 / 11.0);
        assert!((cell_centre - 0.0025).abs() < 1e-6, "fill {cell_centre}");
        let peak = (0..px * px)
            .map(|i| juice_alpha(px, (i % px) as f32 + 0.5, (i / px) as f32 + 0.5))
            .fold(0.0_f32, f32::max);
        assert!((0.085..=0.10 + 1e-6).contains(&peak), "stroke {peak}");
    }

    #[test]
    fn glass_on_ground_is_the_glass_over_the_ground() {
        let a = f32::from(Look::GLASS.a()) / 255.0;
        let mix = |g: u8, b: u8| (f32::from(g) + f32::from(b) * (1.0 - a)).round() as u8;
        let (g, b) = (Look::GLASS, Look::GROUND);
        assert_eq!(
            Look::GLASS_ON_GROUND,
            Color32::from_rgb(mix(g.r(), b.r()), mix(g.g(), b.g()), mix(g.b(), b.b()))
        );
    }

    #[test]
    fn grain_tile_is_seeded_and_five_percent() {
        let g = grain_tile(64, 1);
        assert_eq!(g.pixels, grain_tile(64, 1).pixels);
        assert_ne!(g.pixels, grain_tile(64, 2).pixels);
        assert!(g.pixels.iter().all(|p| p.a() == 13));
    }

    #[test]
    #[ignore = "timing; run in release"]
    fn ground_tile_is_fast() {
        let t = std::time::Instant::now();
        let _ = ground_tile(1024, 3);
        let ms = t.elapsed().as_millis();
        eprintln!("ground_tile(1024) took {ms} ms");
        assert!(ms < 50, "{ms} ms");
    }
}
