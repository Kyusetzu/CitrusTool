//! The PICA200's texture formats. A texture is stored in 8×8 tiles, left to right and top to
//! bottom; inside a tile the pixels follow the Z (Morton) order; the first row is the picture's
//! top row. ETC1 tiles hold four 4×4 blocks in Z order. Images here are RGBA, top row first.

// pixel math reads as x and y over the block or tile, as the formats describe it
#![allow(clippy::needless_range_loop)]

use crate::TextureError;
use crate::etc1;

/// A texture format of the PICA200.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum Format {
    Rgba8,
    Rgb8,
    Rgba5551,
    Rgb565,
    Rgba4,
    La8,
    Hilo8,
    L8,
    A8,
    La4,
    L4,
    A4,
    Etc1,
    Etc1A4,
}

/// The formats in the PICA's own numbering (as CGFX stores them).
const PICA: [Format; 14] = [
    Format::Rgba8,
    Format::Rgb8,
    Format::Rgba5551,
    Format::Rgb565,
    Format::Rgba4,
    Format::La8,
    Format::Hilo8,
    Format::L8,
    Format::A8,
    Format::La4,
    Format::L4,
    Format::A4,
    Format::Etc1,
    Format::Etc1A4,
];

/// The formats in BCLIM's numbering.
const CLIM: [Format; 14] = [
    Format::L8,
    Format::A8,
    Format::La4,
    Format::La8,
    Format::Hilo8,
    Format::Rgb565,
    Format::Rgb8,
    Format::Rgba5551,
    Format::Rgba4,
    Format::Rgba8,
    Format::Etc1,
    Format::Etc1A4,
    Format::L4,
    Format::A4,
];

impl Format {
    pub fn from_pica(value: u32) -> Option<Format> {
        PICA.get(usize::try_from(value).ok()?).copied()
    }

    pub fn from_clim(value: u8) -> Option<Format> {
        CLIM.get(usize::from(value)).copied()
    }

    pub fn to_clim(self) -> u8 {
        CLIM.iter().position(|&f| f == self).unwrap_or(0) as u8
    }

    /// Bits per pixel.
    pub fn bits(self) -> usize {
        match self {
            Format::Rgba8 => 32,
            Format::Rgb8 => 24,
            Format::Rgba5551 | Format::Rgb565 | Format::Rgba4 | Format::La8 | Format::Hilo8 => 16,
            Format::L8 | Format::A8 | Format::La4 | Format::Etc1A4 => 8,
            Format::L4 | Format::A4 | Format::Etc1 => 4,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Format::Rgba8 => "RGBA8",
            Format::Rgb8 => "RGB8",
            Format::Rgba5551 => "RGBA5551",
            Format::Rgb565 => "RGB565",
            Format::Rgba4 => "RGBA4",
            Format::La8 => "LA8",
            Format::Hilo8 => "HILO8",
            Format::L8 => "L8",
            Format::A8 => "A8",
            Format::La4 => "LA4",
            Format::L4 => "L4",
            Format::A4 => "A4",
            Format::Etc1 => "ETC1",
            Format::Etc1A4 => "ETC1A4",
        }
    }

    /// Whether encoding loses detail (ETC1 compresses).
    pub fn lossy(self) -> bool {
        matches!(self, Format::Etc1 | Format::Etc1A4)
    }
}

/// An RGBA image, top row first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rgba {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<[u8; 4]>,
}

impl Rgba {
    pub fn new(width: usize, height: usize) -> Rgba {
        Rgba {
            width,
            height,
            pixels: vec![[0, 0, 0, 0]; width * height],
        }
    }

    pub fn get(&self, x: usize, y: usize) -> [u8; 4] {
        self.pixels[y * self.width + x]
    }

    fn set(&mut self, x: usize, y: usize, p: [u8; 4]) {
        let w = self.width;
        self.pixels[y * w + x] = p;
    }
}

/// The stored size of one level: at least 8 in each direction (a whole tile).
pub fn level_size(width: usize, height: usize, level: u32) -> (usize, usize) {
    let shrink = |v: usize| v.checked_shr(level).unwrap_or(0).max(8);
    (shrink(width), shrink(height))
}

/// The stored size of level `level` and the bytes of the levels before it: a BCH's by halving
/// alone (`bch`, levels under a whole tile included, ledger ruling), every other file's by
/// [`level_size`].
pub fn stored_level(
    bch: bool,
    format: Format,
    width: usize,
    height: usize,
    level: u32,
) -> ((usize, usize), usize) {
    if !bch {
        let before = if level == 0 {
            0
        } else {
            data_size(format, width, height, level)
        };
        return (level_size(width, height, level), before);
    }
    let half = |v: usize, l: u32| v.checked_shr(l).unwrap_or(0);
    let before = (0..level)
        .map(|l| half(width, l) * half(height, l) * format.bits() / 8)
        .sum();
    ((half(width, level), half(height, level)), before)
}

/// The bytes of `levels` levels of a `width`×`height` texture.
pub fn data_size(format: Format, width: usize, height: usize, levels: u32) -> usize {
    (0..levels.max(1))
        .map(|l| {
            let (w, h) = level_size(width, height, l);
            w * h * format.bits() / 8
        })
        .sum()
}

/// (x, y) inside a tile for Z order position `k`.
fn unmorton(k: usize) -> (usize, usize) {
    let mut x = 0;
    let mut y = 0;
    for b in 0..3 {
        x |= ((k >> (2 * b)) & 1) << b;
        y |= ((k >> (2 * b + 1)) & 1) << b;
    }
    (x, y)
}

/// Z order position of (x, y) inside a tile.
fn morton(x: usize, y: usize) -> usize {
    (0..3).fold(0, |k, b| {
        k | (((x >> b) & 1) << (2 * b)) | (((y >> b) & 1) << (2 * b + 1))
    })
}

/// The stored position of pixel (`x`, `y`) of a non-ETC level `width` wide.
pub(crate) fn pixel_index(width: usize, x: usize, y: usize) -> usize {
    ((y / 8) * (width / 8) + x / 8) * 64 + morton(x % 8, y % 8)
}

/// The stored position of the ETC block holding pixel (`x`, `y`) of a level `width` wide: four
/// blocks per tile, in Z order.
pub(crate) fn block_index(width: usize, x: usize, y: usize) -> usize {
    ((y / 8) * (width / 8) + x / 8) * 4 + ((y % 8) / 4) * 2 + (x % 8) / 4
}

/// The bytes of one ETC block: the colour word, after the alpha word for ETC1A4.
pub(crate) fn etc_block_bytes(format: Format) -> usize {
    if format == Format::Etc1A4 { 16 } else { 8 }
}

fn grey(l: u8, a: u8) -> [u8; 4] {
    [l, l, l, a]
}

/// The luminance of a colour (Rec. 601).
pub(crate) fn luma(p: [u8; 4]) -> u8 {
    ((u32::from(p[0]) * 299 + u32::from(p[1]) * 587 + u32::from(p[2]) * 114 + 500) / 1000) as u8
}

fn scale(v: u8, bits: u32) -> u32 {
    let max = (1u32 << bits) - 1;
    (u32::from(v) * max + 127) / 255
}

fn unscale(v: u32, bits: u32) -> u8 {
    let max = (1u32 << bits) - 1;
    ((v * 255 + max / 2) / max) as u8
}

/// Pixel `i` (in stored order) of a non-ETC format.
pub(crate) fn read_pixel(format: Format, data: &[u8], i: usize) -> [u8; 4] {
    let byte = |at: usize| data.get(at).copied().unwrap_or(0);
    let half = || u16::from_le_bytes([byte(2 * i), byte(2 * i + 1)]) as u32;
    match format {
        Format::Rgba8 => [
            byte(4 * i + 3),
            byte(4 * i + 2),
            byte(4 * i + 1),
            byte(4 * i),
        ],
        Format::Rgb8 => [byte(3 * i + 2), byte(3 * i + 1), byte(3 * i), 255],
        Format::Rgba5551 => {
            let v = half();
            [
                unscale((v >> 11) & 31, 5),
                unscale((v >> 6) & 31, 5),
                unscale((v >> 1) & 31, 5),
                if v & 1 == 1 { 255 } else { 0 },
            ]
        }
        Format::Rgb565 => {
            let v = half();
            [
                unscale((v >> 11) & 31, 5),
                unscale((v >> 5) & 63, 6),
                unscale(v & 31, 5),
                255,
            ]
        }
        Format::Rgba4 => {
            let v = half();
            [
                unscale((v >> 12) & 15, 4),
                unscale((v >> 8) & 15, 4),
                unscale((v >> 4) & 15, 4),
                unscale(v & 15, 4),
            ]
        }
        Format::La8 => grey(byte(2 * i + 1), byte(2 * i)),
        Format::Hilo8 => [byte(2 * i + 1), byte(2 * i), 0, 255],
        Format::L8 => grey(byte(i), 255),
        Format::A8 => [255, 255, 255, byte(i)],
        Format::La4 => {
            let v = u32::from(byte(i));
            grey(unscale(v >> 4, 4), unscale(v & 15, 4))
        }
        Format::L4 | Format::A4 => {
            let v = u32::from(byte(i / 2));
            let n = unscale(if i % 2 == 1 { v >> 4 } else { v & 15 }, 4);
            if format == Format::L4 {
                grey(n, 255)
            } else {
                [255, 255, 255, n]
            }
        }
        Format::Etc1 | Format::Etc1A4 => [0, 0, 0, 0],
    }
}

/// Writes pixel `i` (in stored order) of a non-ETC format into `out`.
fn write_pixel(format: Format, out: &mut [u8], i: usize, p: [u8; 4]) {
    let put16 =
        |out: &mut [u8], v: u32| out[2 * i..2 * i + 2].copy_from_slice(&(v as u16).to_le_bytes());
    match format {
        Format::Rgba8 => out[4 * i..4 * i + 4].copy_from_slice(&[p[3], p[2], p[1], p[0]]),
        Format::Rgb8 => out[3 * i..3 * i + 3].copy_from_slice(&[p[2], p[1], p[0]]),
        Format::Rgba5551 => put16(
            out,
            (scale(p[0], 5) << 11)
                | (scale(p[1], 5) << 6)
                | (scale(p[2], 5) << 1)
                | u32::from(p[3] >= 128),
        ),
        Format::Rgb565 => put16(
            out,
            (scale(p[0], 5) << 11) | (scale(p[1], 6) << 5) | scale(p[2], 5),
        ),
        Format::Rgba4 => put16(
            out,
            (scale(p[0], 4) << 12) | (scale(p[1], 4) << 8) | (scale(p[2], 4) << 4) | scale(p[3], 4),
        ),
        Format::La8 => out[2 * i..2 * i + 2].copy_from_slice(&[p[3], luma(p)]),
        Format::Hilo8 => out[2 * i..2 * i + 2].copy_from_slice(&[p[1], p[0]]),
        Format::L8 => out[i] = luma(p),
        Format::A8 => out[i] = p[3],
        Format::La4 => out[i] = ((scale(luma(p), 4) << 4) | scale(p[3], 4)) as u8,
        Format::L4 | Format::A4 => {
            let n = scale(if format == Format::L4 { luma(p) } else { p[3] }, 4) as u8;
            let at = i / 2;
            out[at] = if i % 2 == 1 {
                (out[at] & 0x0F) | (n << 4)
            } else {
                (out[at] & 0xF0) | n
            };
        }
        Format::Etc1 | Format::Etc1A4 => {}
    }
}

/// The ETC1 blocks of a tile, in Z order: their (x, y) offsets.
const BLOCKS: [(usize, usize); 4] = [(0, 0), (4, 0), (0, 4), (4, 4)];

/// One level of a texture, from its stored bytes.
pub fn decode(
    format: Format,
    data: &[u8],
    width: usize,
    height: usize,
) -> Result<Rgba, TextureError> {
    if width == 0 || height == 0 || width % 8 != 0 || height % 8 != 0 {
        return Err(TextureError::format(
            "texture",
            format!("{width}×{height} is not whole 8×8 tiles"),
        ));
    }
    let need = width * height * format.bits() / 8;
    if data.len() < need {
        return Err(TextureError::format(
            "texture",
            format!(
                "{} bytes of {need} for {width}×{height} {}",
                data.len(),
                format.name()
            ),
        ));
    }
    let mut stored = Rgba::new(width, height);
    if format.lossy() {
        let size = etc_block_bytes(format);
        let word = |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap_or_default());
        for by in (0..height).step_by(4) {
            for bx in (0..width).step_by(4) {
                let at = block_index(width, bx, by) * size;
                let alpha = (format == Format::Etc1A4).then(|| etc1::decode_alpha(word(at)));
                let colours = etc1::decode_block(word(at + size - 8));
                for y in 0..4 {
                    for x in 0..4 {
                        let [r, g, b] = colours[y][x];
                        let a = alpha.map_or(255, |a| a[y][x]);
                        stored.set(bx + x, by + y, [r, g, b, a]);
                    }
                }
            }
        }
    } else {
        for y in 0..height {
            for x in 0..width {
                stored.set(x, y, read_pixel(format, data, pixel_index(width, x, y)));
            }
        }
    }
    Ok(stored)
}

/// One level's stored bytes for `image`.
pub fn encode(format: Format, image: &Rgba) -> Result<Vec<u8>, TextureError> {
    let (width, height) = (image.width, image.height);
    if width == 0 || height == 0 || width % 8 != 0 || height % 8 != 0 {
        return Err(TextureError::format(
            "texture",
            format!("{width}×{height} is not whole 8×8 tiles"),
        ));
    }
    let stored = |x: usize, y: usize| image.get(x, y);
    let mut out = vec![0u8; width * height * format.bits() / 8];
    if format.lossy() {
        let mut at = 0;
        for ty in (0..height).step_by(8) {
            for tx in (0..width).step_by(8) {
                for (bx, by) in BLOCKS {
                    let mut colours = [[[0u8; 3]; 4]; 4];
                    let mut alpha = [[0u8; 4]; 4];
                    for y in 0..4 {
                        for x in 0..4 {
                            let p = stored(tx + bx + x, ty + by + y);
                            colours[y][x] = [p[0], p[1], p[2]];
                            alpha[y][x] = p[3];
                        }
                    }
                    if format == Format::Etc1A4 {
                        out[at..at + 8].copy_from_slice(&etc1::encode_alpha(&alpha).to_le_bytes());
                        at += 8;
                    }
                    out[at..at + 8].copy_from_slice(&etc1::encode_block(&colours).to_le_bytes());
                    at += 8;
                }
            }
        }
    } else {
        let mut i = 0;
        for ty in (0..height).step_by(8) {
            for tx in (0..width).step_by(8) {
                for k in 0..64 {
                    let (x, y) = unmorton(k);
                    write_pixel(format, &mut out, i, stored(tx + x, ty + y));
                    i += 1;
                }
            }
        }
    }
    Ok(out)
}

/// The places of a level of any size in stored order (ledger ruling for BCH levels under a
/// whole tile): 8×8 tiles in row order over the level, each clipped to it; inside a tile its
/// pixels in Z order (`blocks` false) or its four 4×4 ETC blocks in Z order (`blocks` true),
/// skipping places outside the level. For whole tiles this is the tiled layout itself.
fn clipped_order(width: usize, height: usize, blocks: bool) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for ty in (0..height).step_by(8) {
        for tx in (0..width).step_by(8) {
            if blocks {
                out.extend(
                    BLOCKS
                        .iter()
                        .map(|&(bx, by)| (tx + bx, ty + by))
                        .filter(|&(x, y)| x < width && y < height),
                );
            } else {
                out.extend(
                    (0..64)
                        .map(|k| {
                            let (x, y) = unmorton(k);
                            (tx + x, ty + y)
                        })
                        .filter(|&(x, y)| x < width && y < height),
                );
            }
        }
    }
    out
}

/// One level's stored bytes for `image` of any size (at least 1×1): `width × height × bits / 8`
/// bytes, rounded down, laid out by [`clipped_order`]. An ETC block is encoded from the level's
/// pixels, the last row and column repeated past its edge; the bytes past the level's size are
/// cut. For whole tiles this is [`encode`].
pub fn encode_small(format: Format, image: &Rgba) -> Result<Vec<u8>, TextureError> {
    let (width, height) = (image.width, image.height);
    if width == 0 || height == 0 {
        return Err(TextureError::format("texture", "a level of no pixels"));
    }
    let size = width * height * format.bits() / 8;
    let mut out = Vec::new();
    if format.lossy() {
        for (bx, by) in clipped_order(width, height, true) {
            let mut colours = [[[0u8; 3]; 4]; 4];
            let mut alpha = [[0u8; 4]; 4];
            for y in 0..4 {
                for x in 0..4 {
                    let p = image.get((bx + x).min(width - 1), (by + y).min(height - 1));
                    colours[y][x] = [p[0], p[1], p[2]];
                    alpha[y][x] = p[3];
                }
            }
            if format == Format::Etc1A4 {
                out.extend(etc1::encode_alpha(&alpha).to_le_bytes());
            }
            out.extend(etc1::encode_block(&colours).to_le_bytes());
        }
    } else {
        out = vec![0u8; (width * height * format.bits()).div_ceil(8)];
        for (i, (x, y)) in clipped_order(width, height, false).into_iter().enumerate() {
            write_pixel(format, &mut out, i, image.get(x, y));
        }
    }
    out.resize(size, 0);
    Ok(out)
}

/// One level of any size (at least 1×1) from its stored bytes, as [`encode_small`] lays them
/// out; bytes the level does not hold read as 0. For whole tiles this is [`decode`].
pub fn decode_small(
    format: Format,
    data: &[u8],
    width: usize,
    height: usize,
) -> Result<Rgba, TextureError> {
    if width == 0 || height == 0 {
        return Err(TextureError::format("texture", "a level of no pixels"));
    }
    let size = width * height * format.bits() / 8;
    let data = &data[..size.min(data.len())];
    let mut out = Rgba::new(width, height);
    if format.lossy() {
        let block = etc_block_bytes(format);
        let word = |at: usize| {
            let mut w = [0u8; 8];
            for (k, b) in w.iter_mut().enumerate() {
                *b = data.get(at + k).copied().unwrap_or(0);
            }
            u64::from_le_bytes(w)
        };
        for (n, (bx, by)) in clipped_order(width, height, true).into_iter().enumerate() {
            let at = n * block;
            let alpha = (format == Format::Etc1A4).then(|| etc1::decode_alpha(word(at)));
            let colours = etc1::decode_block(word(at + block - 8));
            for y in 0..4 {
                for x in 0..4 {
                    if bx + x < width && by + y < height {
                        let [r, g, b] = colours[y][x];
                        let a = alpha.map_or(255, |a| a[y][x]);
                        out.set(bx + x, by + y, [r, g, b, a]);
                    }
                }
            }
        }
    } else {
        for (i, (x, y)) in clipped_order(width, height, false).into_iter().enumerate() {
            out.set(x, y, read_pixel(format, data, i));
        }
    }
    Ok(out)
}

/// `image` scaled down to `width`×`height` for a mipmap: a Lanczos-3 filter in linear light on
/// premultiplied alpha, so a checkerboard turns light grey (not sRGB 128) and transparent pixels
/// do not darken the edges next to them.
pub fn shrink(image: &Rgba, width: usize, height: usize) -> Rgba {
    let to_linear: Vec<f32> = (0..256)
        .map(|v| {
            let c = v as f32 / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        })
        .collect();
    let to_srgb = |c: f32| {
        let c = c.clamp(0.0, 1.0);
        let v = if c <= 0.0031308 {
            c * 12.92
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        };
        (v * 255.0).round() as u8
    };
    let src: Vec<[f32; 4]> = image
        .pixels
        .iter()
        .map(|p| {
            let a = f32::from(p[3]) / 255.0;
            [
                to_linear[usize::from(p[0])] * a,
                to_linear[usize::from(p[1])] * a,
                to_linear[usize::from(p[2])] * a,
                a,
            ]
        })
        .collect();
    let rows = resample(&src, image.width, image.height, width, true);
    let both = resample(&rows, width, image.height, height, false);
    let mut out = Rgba::new(width, height);
    for (o, p) in out.pixels.iter_mut().zip(&both) {
        let a = p[3].clamp(0.0, 1.0);
        *o = if a <= 0.0 {
            [0, 0, 0, 0]
        } else {
            [
                to_srgb(p[0] / a),
                to_srgb(p[1] / a),
                to_srgb(p[2] / a),
                (a * 255.0).round() as u8,
            ]
        };
    }
    out
}

/// One direction of [`shrink`]: `src` (`w`×`h`) to `to` columns (`across`) or rows.
fn resample(src: &[[f32; 4]], w: usize, h: usize, to: usize, across: bool) -> Vec<[f32; 4]> {
    let from = if across { w } else { h };
    let lanczos = |x: f32| {
        let x = x.abs();
        if x < 1e-6 {
            1.0
        } else if x >= 3.0 {
            0.0
        } else {
            let px = std::f32::consts::PI * x;
            3.0 * px.sin() * (px / 3.0).sin() / (px * px)
        }
    };
    let scale = (from as f32 / to as f32).max(1.0);
    // each output position's taps: (source index, weight), the weights summing to 1
    let taps: Vec<Vec<(usize, f32)>> = (0..to)
        .map(|i| {
            let centre = (i as f32 + 0.5) * from as f32 / to as f32 - 0.5;
            let reach = (3.0 * scale).ceil() as isize;
            let mid = centre.floor() as isize;
            let mut taps: Vec<(usize, f32)> = (mid - reach..=mid + reach + 1)
                .map(|j| {
                    let at = j.clamp(0, from as isize - 1) as usize;
                    (at, lanczos((j as f32 - centre) / scale))
                })
                .filter(|&(_, wt)| wt != 0.0)
                .collect();
            let sum: f32 = taps.iter().map(|t| t.1).sum();
            taps.iter_mut().for_each(|t| t.1 /= sum);
            taps
        })
        .collect();
    let (ow, oh) = if across { (to, h) } else { (w, to) };
    let mut out = vec![[0.0; 4]; ow * oh];
    for y in 0..oh {
        for x in 0..ow {
            let (i, line) = if across { (x, y) } else { (y, x) };
            let mut sum = [0.0f32; 4];
            for &(at, wt) in &taps[i] {
                let p = if across {
                    src[line * w + at]
                } else {
                    src[at * w + line]
                };
                for k in 0..4 {
                    sum[k] += p[k] * wt;
                }
            }
            out[y * ow + x] = sum;
        }
    }
    out
}

/// All `levels` levels' bytes for `image`, each smaller level scaled down from `image` itself.
pub fn encode_levels(format: Format, image: &Rgba, levels: u32) -> Result<Vec<u8>, TextureError> {
    let mut out = encode(format, image)?;
    for level in 1..levels.max(1) {
        let (w, h) = level_size(image.width, image.height, level);
        let (w, h) = (w.min(image.width), h.min(image.height));
        out.extend(encode(format, &shrink(image, w, h))?);
    }
    Ok(out)
}

/// The file `b` (a `what`) with `image` in place of the texture `t` it holds, every level made
/// again from it. The image has the texture's size; every other byte stays.
pub(crate) fn replace_at(
    what: &'static str,
    b: &[u8],
    t: &crate::cgfx::CgfxTexture,
    image: &Rgba,
) -> Result<Vec<u8>, TextureError> {
    if (image.width, image.height) != (t.width, t.height) {
        return Err(TextureError::format(
            what,
            format!(
                "{} is {}×{}, the image {}×{}",
                t.name, t.width, t.height, image.width, image.height
            ),
        ));
    }
    let data = encode_levels(t.format, image, t.levels)?;
    let mut out = b.to_vec();
    out.get_mut(t.offset..t.offset + t.size)
        .filter(|place| place.len() == data.len())
        .ok_or_else(|| {
            TextureError::format(what, format!("{}: the new data has another size", t.name))
        })?
        .copy_from_slice(&data);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Format; 14] = PICA;

    fn gradient(width: usize, height: usize) -> Rgba {
        let mut image = Rgba::new(width, height);
        for y in 0..height {
            for x in 0..width {
                image.set(
                    x,
                    y,
                    [
                        (x * 255 / width) as u8,
                        (y * 255 / height) as u8,
                        90,
                        ((x + y) * 8 % 256) as u8,
                    ],
                );
            }
        }
        image
    }

    /// What the format keeps of a pixel, so a round trip can be compared.
    fn kept(format: Format, p: [u8; 4]) -> [u8; 4] {
        let mut one = vec![0u8; 8];
        write_pixel(format, &mut one, 0, p);
        read_pixel(format, &one, 0)
    }

    #[test]
    fn the_small_codec_is_the_tiled_one_on_whole_tiles() {
        for format in ALL {
            let image = gradient(16, 8);
            let small = encode_small(format, &image).unwrap();
            assert_eq!(small, encode(format, &image).unwrap(), "{}", format.name());
            assert_eq!(
                decode_small(format, &small, 16, 8).unwrap(),
                decode(format, &small, 16, 8).unwrap(),
                "{}",
                format.name()
            );
        }
    }

    #[test]
    fn small_levels_of_lossless_formats_round_trip_down_to_1x1() {
        for format in ALL.into_iter().filter(|f| !f.lossy()) {
            for (w, h) in [
                (4, 4),
                (2, 2),
                (1, 1),
                (8, 4),
                (4, 8),
                (4, 2),
                (2, 1),
                (1, 2),
                (16, 4),
            ] {
                let size = w * h * format.bits() / 8;
                let image = gradient(w, h);
                let bytes = encode_small(format, &image).unwrap();
                assert_eq!(bytes.len(), size, "{} {w}×{h}", format.name());
                if w * h * format.bits() % 8 != 0 {
                    // a 4-bit 1×1 level holds no whole byte: nothing is stored
                    continue;
                }
                let expected = Rgba {
                    pixels: image.pixels.iter().map(|&p| kept(format, p)).collect(),
                    ..image.clone()
                };
                let back = decode_small(format, &bytes, w, h).unwrap();
                assert_eq!(back, expected, "{} {w}×{h}", format.name());
            }
        }
    }

    #[test]
    fn small_etc_levels_keep_their_size_and_a_4x4_block_round_trips() {
        for format in [Format::Etc1, Format::Etc1A4] {
            for (w, h) in [(4, 4), (2, 2), (1, 1), (8, 4), (4, 8)] {
                let bytes = encode_small(format, &gradient(w, h)).unwrap();
                assert_eq!(bytes.len(), w * h * format.bits() / 8);
            }
            // a 4×4 level is the first block of a tile holding it at (0, 0)
            let tile = gradient(8, 8);
            let mut corner = Rgba::new(4, 4);
            for y in 0..4 {
                for x in 0..4 {
                    corner.set(x, y, tile.get(x, y));
                }
            }
            let block = etc_block_bytes(format);
            let whole = encode(format, &tile).unwrap();
            let bytes = encode_small(format, &corner).unwrap();
            assert_eq!(bytes, whole[..block], "{}", format.name());
            let back = decode_small(format, &bytes, 4, 4).unwrap();
            let full = decode(format, &whole, 8, 8).unwrap();
            for y in 0..4 {
                for x in 0..4 {
                    assert_eq!(back.get(x, y), full.get(x, y), "{}", format.name());
                }
            }
        }
    }

    #[test]
    fn stored_levels_halve_in_bch_and_floor_at_a_tile_elsewhere() {
        // 16×16 RGBA8, level 2: BCH 4×4 after 1024 + 256 bytes; CGFX 8×8 after the same
        assert_eq!(
            stored_level(true, Format::Rgba8, 16, 16, 2),
            ((4, 4), 1024 + 256)
        );
        assert_eq!(
            stored_level(false, Format::Rgba8, 16, 16, 2),
            ((8, 8), 1024 + 256)
        );
        assert_eq!(stored_level(true, Format::Rgba8, 16, 16, 0), ((16, 16), 0));
        assert_eq!(stored_level(true, Format::L4, 8, 8, 4), ((0, 0), 42));
    }

    #[test]
    fn a_small_level_lies_in_z_order_inside_its_tile() {
        // 4×4 of L8: the first 16 places of a tile, which Z order fills with x, y < 4
        let mut image = Rgba::new(4, 4);
        for y in 0..4 {
            for x in 0..4 {
                image.set(x, y, grey((y * 4 + x) as u8 * 10, 255));
            }
        }
        let bytes = encode_small(Format::L8, &image).unwrap();
        let want: Vec<u8> = (0..16)
            .map(|k| {
                let (x, y) = unmorton(k);
                (y * 4 + x) as u8 * 10
            })
            .collect();
        assert_eq!(bytes, want);
        // 4×8 skips the places right of x = 3 in each half of the tile
        let order = clipped_order(4, 8, false);
        assert_eq!(order.len(), 32);
        assert_eq!(&order[..4], &[(0, 0), (1, 0), (0, 1), (1, 1)]);
        assert!(order.iter().all(|&(x, y)| x < 4 && y < 8));
    }

    #[test]
    fn lossless_formats_round_trip_exactly() {
        for format in ALL.into_iter().filter(|f| !f.lossy()) {
            let image = gradient(16, 8);
            let expected = Rgba {
                pixels: image.pixels.iter().map(|&p| kept(format, p)).collect(),
                ..image.clone()
            };
            let back = decode(format, &encode(format, &expected).unwrap(), 16, 8).unwrap();
            assert_eq!(back, expected, "{}", format.name());
        }
    }

    #[test]
    fn etc1_formats_stay_close_and_keep_alpha() {
        let image = gradient(16, 16);
        for format in [Format::Etc1, Format::Etc1A4] {
            let back = decode(format, &encode(format, &image).unwrap(), 16, 16).unwrap();
            let mut error = 0u64;
            for (a, b) in image.pixels.iter().zip(&back.pixels) {
                for k in 0..3 {
                    error += u64::from(a[k].abs_diff(b[k]));
                }
                if format == Format::Etc1A4 {
                    assert!(a[3].abs_diff(b[3]) <= 8);
                } else {
                    assert_eq!(b[3], 255);
                }
            }
            assert!(
                error / (16 * 16 * 3) < 12,
                "{} mean error {}",
                format.name(),
                error / 768
            );
        }
    }

    #[test]
    fn tiles_follow_the_z_order_top_row_first() {
        // one 8×8 L8 tile whose bytes count up: byte k is Z-order position k, the top row first
        // (the owner saw every texture upside down when the rows were flipped)
        let data: Vec<u8> = (0..64).collect();
        let image = decode(Format::L8, &data, 8, 8).unwrap();
        // (0,0) is byte 0, (1,0) byte 1, (0,1) byte 2, (2,0) byte 4
        let stored = |x: usize, y: usize| image.get(x, y)[0];
        assert_eq!(
            [stored(0, 0), stored(1, 0), stored(0, 1), stored(2, 0)],
            [0, 1, 2, 4]
        );
        assert_eq!(stored(7, 7), 63);
    }

    #[test]
    fn tiles_run_left_to_right_then_down() {
        // 16×16 L8, byte k = k: tiles 0 1 / 2 3 of 64 bytes each, Z order inside
        let data: Vec<u8> = (0..=255).collect();
        let image = decode(Format::L8, &data, 16, 16).unwrap();
        let stored = |x: usize, y: usize| image.get(x, y)[0];
        // (8,0) opens tile 1; (0,8) tile 2; (9,8) is tile 3 + 1; (15,15) the last byte
        assert_eq!(
            [stored(8, 0), stored(0, 8), stored(9, 8), stored(15, 15)],
            [64, 128, 193, 255]
        );
        // (3,5): x bits 1,1,0 → positions 0,2; y bits 1,0,1 → 1,5: 1+4+2+32 = 39
        assert_eq!(stored(3, 5), 39);
        // (10,1): tile 1 + (2,1) → x bit 1 at position 2, y bit 0 at 1: 64 + 6
        assert_eq!(stored(10, 1), 70);
    }

    /// A differential ETC1 word of one grey (5 bits each), table 0, every index 0: v·8+v/4 + 2.
    fn flat_word(v: u64) -> u64 {
        ((v << 27 | v << 19 | v << 11 | 0b10) << 32).to_le()
    }

    #[test]
    fn etc1_blocks_follow_the_z_order_in_a_tile() {
        // greys 4, 8, 16, 31 → 35, 68, 134, 255 for blocks (0,0) (4,0) (0,4) (4,4)
        let data: Vec<u8> = [4, 8, 16, 31]
            .iter()
            .flat_map(|&v| flat_word(v).to_le_bytes())
            .collect();
        let image = decode(Format::Etc1, &data, 8, 8).unwrap();
        let at = |x: usize, y: usize| image.get(x, y);
        assert_eq!(at(0, 0), [35, 35, 35, 255]);
        assert_eq!(at(7, 3), [68, 68, 68, 255]);
        assert_eq!(at(3, 4), [134, 134, 134, 255]);
        assert_eq!(at(4, 7), [255, 255, 255, 255]);
    }

    #[test]
    fn etc1a4_puts_each_alpha_word_before_its_colour_word() {
        // alpha nibbles 1, 5, 10, 15 → 17, 85, 170, 255
        let data: Vec<u8> = [(1u64, 4), (5, 8), (10, 16), (15, 31)]
            .iter()
            .flat_map(|&(a, v)| {
                let alpha = (0..16).fold(0u64, |w, k| w | a << (4 * k));
                [alpha.to_le_bytes(), flat_word(v).to_le_bytes()].concat()
            })
            .collect();
        let image = decode(Format::Etc1A4, &data, 8, 8).unwrap();
        let at = |x: usize, y: usize| image.get(x, y);
        assert_eq!(at(1, 2), [35, 35, 35, 17]);
        assert_eq!(at(5, 0), [68, 68, 68, 85]);
        assert_eq!(at(0, 6), [134, 134, 134, 170]);
        assert_eq!(at(6, 5), [255, 255, 255, 255]);
    }

    #[test]
    fn four_bit_pixels_take_the_low_nibble_first() {
        // byte 0 = 0x21: pixel 0 (0,0) low nibble 1 → 17, pixel 1 (1,0) high nibble 2 → 34;
        // byte 1 = 0xF3: pixel 2 (0,1) → 51, pixel 3 (1,1) → 255
        let mut data = vec![0u8; 32];
        data[0] = 0x21;
        data[1] = 0xF3;
        let l4 = decode(Format::L4, &data, 8, 8).unwrap();
        assert_eq!(
            [l4.get(0, 0), l4.get(1, 0)],
            [[17, 17, 17, 255], [34, 34, 34, 255]]
        );
        assert_eq!([l4.get(0, 1)[0], l4.get(1, 1)[0]], [51, 255]);
        let a4 = decode(Format::A4, &data, 8, 8).unwrap();
        assert_eq!(
            [a4.get(0, 0), a4.get(1, 0)],
            [[255, 255, 255, 17], [255, 255, 255, 34]]
        );
    }

    #[test]
    fn levels_and_sizes() {
        assert_eq!(
            data_size(Format::Rgba8, 64, 32, 3),
            (64 * 32 + 32 * 16 + 16 * 8) * 4
        );
        // a level never goes below one tile
        assert_eq!(data_size(Format::L8, 16, 8, 3), 16 * 8 + 8 * 8 + 8 * 8);
        let bytes = encode_levels(Format::Rgb565, &gradient(32, 16), 3).unwrap();
        assert_eq!(bytes.len(), data_size(Format::Rgb565, 32, 16, 3));
    }

    #[test]
    fn mipmaps_mix_in_linear_light() {
        // a black and white checkerboard is light grey to the eye, not sRGB 128
        let mut image = Rgba::new(16, 16);
        for y in 0..16 {
            for x in 0..16 {
                let v = if (x + y) % 2 == 0 { 255 } else { 0 };
                image.set(x, y, [v, v, v, 255]);
            }
        }
        let small = shrink(&image, 8, 8);
        let p = small.get(3, 3);
        assert!((180..=195).contains(&p[0]), "{p:?}");
        assert_eq!(p[3], 255);
    }

    #[test]
    fn transparent_pixels_do_not_darken_mipmaps() {
        // white leaves on fully transparent black: the edge stays white, only less opaque
        let mut image = Rgba::new(16, 16);
        for y in 0..16 {
            for x in 0..8 {
                image.set(x, y, [255, 255, 255, 255]);
            }
        }
        let small = shrink(&image, 8, 8);
        let edge = small.get(3, 4);
        assert!(edge[3] > 0 && edge[3] < 255, "{edge:?}");
        assert!(edge[0] >= 250, "{edge:?}");
        assert_eq!(small.get(7, 4)[3], 0);
    }

    #[test]
    fn every_level_comes_from_the_full_image() {
        let image = gradient(64, 32);
        let bytes = encode_levels(Format::Rgba8, &image, 3).unwrap();
        let start = data_size(Format::Rgba8, 64, 32, 2);
        let third = decode(Format::Rgba8, &bytes[start..], 16, 8).unwrap();
        assert_eq!(third, shrink(&image, 16, 8));
    }

    #[test]
    fn bad_sizes_are_errors() {
        assert!(decode(Format::L8, &[0; 10], 8, 8).is_err());
        assert!(decode(Format::L8, &[0; 100], 10, 8).is_err());
        assert!(encode(Format::L8, &Rgba::new(12, 8)).is_err());
    }

    #[test]
    fn numbering_of_cgfx_and_bclim() {
        assert_eq!(Format::from_pica(13), Some(Format::Etc1A4));
        assert_eq!(Format::from_pica(14), None);
        assert_eq!(Format::from_clim(11), Some(Format::Etc1A4));
        assert_eq!(Format::from_clim(0), Some(Format::L8));
        for f in ALL {
            assert_eq!(Format::from_clim(f.to_clim()), Some(f));
        }
    }
}
