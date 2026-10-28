//! The PICA200's texture formats. A texture is stored in 8×8 tiles, left to right and top to
//! bottom over the stored image; inside a tile the pixels follow the Z (Morton) order; the stored
//! image is upside down (its first row is the picture's bottom row). ETC1 tiles hold four 4×4
//! blocks in Z order. Images here are RGBA with the top row first.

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

    /// Whether the format stores alpha.
    pub fn has_alpha(self) -> bool {
        matches!(
            self,
            Format::Rgba8
                | Format::Rgba5551
                | Format::Rgba4
                | Format::La8
                | Format::A8
                | Format::La4
                | Format::A4
                | Format::Etc1A4
        )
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

fn grey(l: u8, a: u8) -> [u8; 4] {
    [l, l, l, a]
}

/// The luminance of a colour (Rec. 601).
fn luma(p: [u8; 4]) -> u8 {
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
fn read_pixel(format: Format, data: &[u8], i: usize) -> [u8; 4] {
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
    // the stored image, bottom row first; flipped at the end
    let mut stored = Rgba::new(width, height);
    if format.lossy() {
        let mut at = 0;
        for ty in (0..height).step_by(8) {
            for tx in (0..width).step_by(8) {
                for (bx, by) in BLOCKS {
                    let alpha = if format == Format::Etc1A4 {
                        let a = u64::from_le_bytes(data[at..at + 8].try_into().unwrap_or_default());
                        at += 8;
                        Some(etc1::decode_alpha(a))
                    } else {
                        None
                    };
                    let word = u64::from_le_bytes(data[at..at + 8].try_into().unwrap_or_default());
                    at += 8;
                    let colours = etc1::decode_block(word);
                    for y in 0..4 {
                        for x in 0..4 {
                            let [r, g, b] = colours[y][x];
                            let a = alpha.map_or(255, |a| a[y][x]);
                            stored.set(tx + bx + x, ty + by + y, [r, g, b, a]);
                        }
                    }
                }
            }
        }
    } else {
        let mut i = 0;
        for ty in (0..height).step_by(8) {
            for tx in (0..width).step_by(8) {
                for k in 0..64 {
                    let (x, y) = unmorton(k);
                    stored.set(tx + x, ty + y, read_pixel(format, data, i));
                    i += 1;
                }
            }
        }
    }
    let mut image = Rgba::new(width, height);
    for y in 0..height {
        for x in 0..width {
            image.set(x, y, stored.get(x, height - 1 - y));
        }
    }
    Ok(image)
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
    let stored = |x: usize, y: usize| image.get(x, height - 1 - y);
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

/// `image` halved (each 2×2 averaged), but never below 8 in a direction.
pub fn halve(image: &Rgba) -> Rgba {
    let w = (image.width / 2).max(8).min(image.width);
    let h = (image.height / 2).max(8).min(image.height);
    let (sx, sy) = (image.width / w, image.height / h);
    let mut out = Rgba::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0u32; 4];
            for dy in 0..sy {
                for dx in 0..sx {
                    let p = image.get(x * sx + dx, y * sy + dy);
                    for k in 0..4 {
                        sum[k] += u32::from(p[k]);
                    }
                }
            }
            let n = (sx * sy) as u32;
            out.set(x, y, sum.map(|s| ((s + n / 2) / n) as u8));
        }
    }
    out
}

/// All `levels` levels' bytes for `image`, the smaller levels made by halving.
pub fn encode_levels(format: Format, image: &Rgba, levels: u32) -> Result<Vec<u8>, TextureError> {
    let mut out = encode(format, image)?;
    let mut level = image.clone();
    for _ in 1..levels.max(1) {
        level = halve(&level);
        out.extend(encode(format, &level)?);
    }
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
    fn tiles_follow_the_z_order_and_the_image_is_upside_down() {
        // one 8×8 L8 tile whose bytes count up: byte k is Z-order position k of the stored image
        let data: Vec<u8> = (0..64).collect();
        let image = decode(Format::L8, &data, 8, 8).unwrap();
        // stored (0,0) is byte 0, stored (1,0) byte 1, stored (0,1) byte 2, stored (2,0) byte 4
        let stored = |x: usize, y: usize| image.get(x, 7 - y)[0];
        assert_eq!(
            [stored(0, 0), stored(1, 0), stored(0, 1), stored(2, 0)],
            [0, 1, 2, 4]
        );
        assert_eq!(stored(7, 7), 63);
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
