//! BFLIM (3DS): a layout image as the later layout library stores it. Like a BCLIM, the pixels
//! come first, in BCLIM's formats and stored at the next powers of two (at least 8) of the
//! image's size, and a 0x28-byte footer follows: the FLIM header and the `imag` block (width,
//! height, alignment, format, swizzle, data size). Unlike a BCLIM, the stored image may be turned:
//! the swizzle value says how (all 91,850 BFLIMs of the samples are little-endian, in formats
//! 0–13, with one of these values):
//!
//! - 0: stored as is, like a BCLIM;
//! - 4: rotated: stored at the padded height × the padded width, visible pixel (x, y) at stored
//!   (padded height − 1 − y, x);
//! - 8: transposed: stored at the padded height × the padded width, visible pixel (x, y) at stored
//!   (y, x).
//!
//! The readings of 4 and 8 are the only ones of the candidates that give images the samples also
//! ship unturned (BFLIM swizzle 0 or BCLIM). Other values are refused.
//!
//! Confirmed by those matches (format, footer version, swizzle): LA4 and L4 with 0x07020100 and
//! swizzle 4; ETC1 with 0x07020100 and swizzle 8. Assumed alike, since the padding of every
//! turned image sits where these readings put it: the other formats with swizzle 4 (RGBA8, RGB8,
//! RGBA5551, RGB565, RGBA4, LA8, L8, A8, A4), ETC1A4 with swizzle 8, and every format with
//! version 0x07010000. Swizzle 0 reads as a BCLIM.
//!
//! The samples' footers all have a header size of 0x14, one block and an `imag` block of 0x10
//! bytes; a footer that does not is refused.

use crate::TextureError;
use crate::pica::{self, Format, Rgba};

const WHAT: &str = "BFLIM";
const FOOTER: usize = 0x28;

/// How the stored image is turned against the visible one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Swizzle {
    /// 0: not turned.
    None,
    /// 4: rotated a quarter turn.
    Rotate,
    /// 8: transposed.
    Transpose,
}

impl Swizzle {
    pub fn from_value(value: u8) -> Option<Swizzle> {
        match value {
            0 => Some(Swizzle::None),
            4 => Some(Swizzle::Rotate),
            8 => Some(Swizzle::Transpose),
            _ => None,
        }
    }

    /// Where the visible pixel (x, y) lies in a stored image `stored_width` wide (for a turned
    /// one, the padded height).
    pub fn stored_at(self, stored_width: usize, x: usize, y: usize) -> (usize, usize) {
        match self {
            Swizzle::None => (x, y),
            Swizzle::Rotate => (stored_width - 1 - y, x),
            Swizzle::Transpose => (y, x),
        }
    }

    pub fn value(self) -> u8 {
        match self {
            Swizzle::None => 0,
            Swizzle::Rotate => 4,
            Swizzle::Transpose => 8,
        }
    }
}

/// A BFLIM's facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flim {
    pub width: usize,
    pub height: usize,
    pub format: Format,
    pub swizzle: Swizzle,
    /// The stored size (powers of two; width and height swapped when turned).
    pub stored_width: usize,
    pub stored_height: usize,
}

impl Flim {
    /// Where the visible pixel (x, y) lies in the stored image.
    pub fn stored_at(&self, x: usize, y: usize) -> (usize, usize) {
        self.swizzle.stored_at(self.stored_width, x, y)
    }
}

/// The BFLIM's facts from its footer.
pub fn read(b: &[u8]) -> Result<Flim, TextureError> {
    if b.len() < FOOTER {
        return Err(TextureError::format(WHAT, "shorter than its footer"));
    }
    read_footer(&b[b.len() - FOOTER..], b.len())
}

/// The facts from the footer `f` (the last 0x28 bytes) of a BFLIM of `len` bytes: everything
/// [`read`] checks needs only these, so a file's kind can tell whether Texture reads it.
pub fn read_footer(f: &[u8], len: usize) -> Result<Flim, TextureError> {
    let bad = |why: String| TextureError::format(WHAT, why);
    if f.len() != FOOTER || len < FOOTER {
        return Err(bad("shorter than its footer".into()));
    }
    let data_len = len - FOOTER;
    let u16_at = |o: usize| usize::from(u16::from_le_bytes([f[o], f[o + 1]]));
    let u32_at = |o: usize| u32::from_le_bytes([f[o], f[o + 1], f[o + 2], f[o + 3]]) as usize;
    if &f[..4] != b"FLIM" {
        return Err(bad("no FLIM footer".into()));
    }
    if f[4..6] != [0xFF, 0xFE] {
        return Err(bad(
            "a big-endian footer (a Wii U one, not a 3DS one), or no byte order mark".into(),
        ));
    }
    if u16_at(6) != 0x14 {
        return Err(bad(format!("a header size of {:#x}, not 0x14", u16_at(6))));
    }
    if u32_at(0x0C) != len {
        return Err(bad(format!(
            "a file size of {} in its footer for {len} bytes",
            u32_at(0x0C)
        )));
    }
    if u16_at(0x10) != 1 {
        return Err(bad(format!("{} blocks, not one", u16_at(0x10))));
    }
    let imag = 0x14;
    if &f[imag..imag + 4] != b"imag" {
        return Err(bad("no imag block".into()));
    }
    if u32_at(imag + 4) != 0x10 {
        return Err(bad(format!(
            "an imag size of {:#x}, not 0x10",
            u32_at(imag + 4)
        )));
    }
    let (width, height) = (u16_at(imag + 8), u16_at(imag + 10));
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return Err(bad("a size of zero or over 4096".into()));
    }
    let format = Format::from_clim(f[imag + 14])
        .ok_or_else(|| bad(format!("an unknown format {}", f[imag + 14])))?;
    let value = f[imag + 15];
    let swizzle = Swizzle::from_value(value).ok_or_else(|| {
        bad(format!(
            "swizzle value {value}, which CitrusTool does not know (it reads 0, 4 and 8)"
        ))
    })?;
    let (pw, ph) = (padded(width), padded(height));
    let (stored_width, stored_height) = match swizzle {
        Swizzle::None => (pw, ph),
        Swizzle::Rotate | Swizzle::Transpose => (ph, pw),
    };
    let need = pica::data_size(format, stored_width, stored_height, 1);
    let told = u32_at(imag + 16);
    if told != data_len || told != need {
        return Err(bad(format!(
            "image data of {told} bytes in its footer and {data_len} before it, where a \
             {width}×{height} {} image is stored in {need}",
            format.name()
        )));
    }
    Ok(Flim {
        width,
        height,
        format,
        swizzle,
        stored_width,
        stored_height,
    })
}

fn padded(v: usize) -> usize {
    v.max(8).next_power_of_two()
}

/// The visible image.
pub fn decode(b: &[u8]) -> Result<Rgba, TextureError> {
    let f = read(b)?;
    let full = pica::decode(f.format, b, f.stored_width, f.stored_height)?;
    let mut out = Rgba::new(f.width, f.height);
    for y in 0..f.height {
        for x in 0..f.width {
            let (sx, sy) = f.stored_at(x, y);
            out.pixels[y * f.width + x] = full.get(sx, sy);
        }
    }
    Ok(out)
}

/// The BFLIM with its visible image replaced by `image` (the same size). The padding keeps what
/// it showed, and every 8×8 tile whose pixels stay keeps its bytes (a lossy format's too), so
/// the same image gives the same bytes; the footer stays. A lossy format re-encodes each changed
/// tile whole, so its unchanged pixels may shift a little too.
pub fn replace(b: &[u8], image: &Rgba) -> Result<Vec<u8>, TextureError> {
    let f = read(b)?;
    if (image.width, image.height) != (f.width, f.height) {
        return Err(TextureError::format(
            WHAT,
            format!(
                "a {}×{} image for a {}×{} one",
                image.width, image.height, f.width, f.height
            ),
        ));
    }
    let before = pica::decode(f.format, b, f.stored_width, f.stored_height)?;
    let mut full = before.clone();
    for y in 0..f.height {
        for x in 0..f.width {
            let (sx, sy) = f.stored_at(x, y);
            full.pixels[sy * f.stored_width + sx] = image.get(x, y);
        }
    }
    let mut out = b.to_vec();
    if full == before {
        return Ok(out);
    }
    let data = pica::encode(f.format, &full)?;
    // tiles follow each other row by row, 64 pixels each
    let tile_bytes = 64 * f.format.bits() / 8;
    let across = f.stored_width / 8;
    for tile in 0..across * (f.stored_height / 8) {
        let (tx, ty) = (tile % across * 8, tile / across * 8);
        let same = (ty..ty + 8).all(|y| {
            let row = y * f.stored_width;
            full.pixels[row + tx..row + tx + 8] == before.pixels[row + tx..row + tx + 8]
        });
        if !same {
            let at = tile * tile_bytes;
            out[at..at + tile_bytes].copy_from_slice(&data[at..at + tile_bytes]);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{flim_bytes, flim_with};

    fn every_format() -> impl Iterator<Item = Format> {
        (0..14).map(|v| Format::from_clim(v).unwrap())
    }

    #[test]
    fn bflim_decode_every_format() {
        for format in every_format() {
            for swizzle in [0, 4, 8] {
                let b = flim_bytes(5, 20, format, swizzle);
                let f = read(&b).unwrap_or_else(|e| panic!("{format:?} {swizzle}: {e}"));
                assert_eq!((f.width, f.height, f.format), (5, 20, format));
                let stored = if swizzle == 0 { (8, 32) } else { (32, 8) };
                assert_eq!((f.stored_width, f.stored_height), stored, "{format:?}");
                let image = decode(&b).unwrap();
                assert_eq!((image.width, image.height), (5, 20));
                // the visible pixels are the stored ones where the swizzle puts them
                let full = pica::decode(format, &b, f.stored_width, f.stored_height).unwrap();
                for (x, y) in [(0, 0), (4, 0), (0, 19), (4, 19), (2, 11)] {
                    let (sx, sy) = f.stored_at(x, y);
                    assert_eq!(image.get(x, y), full.get(sx, sy), "{format:?} {swizzle}");
                }
            }
        }
    }

    /// A 5×20 L8 BFLIM of the swizzle whose stored image is black but for white stored pixels.
    fn marked(swizzle: u8, white: &[(usize, usize)]) -> Vec<u8> {
        let (sw, sh) = if swizzle == 0 { (8, 32) } else { (32, 8) };
        let mut stored = Rgba::new(sw, sh);
        stored.pixels.iter_mut().for_each(|p| *p = [0, 0, 0, 255]);
        for &(x, y) in white {
            stored.pixels[y * sw + x] = [255, 255, 255, 255];
        }
        flim_with(
            5,
            20,
            Format::L8,
            swizzle,
            &pica::encode(Format::L8, &stored).unwrap(),
        )
    }

    fn whites(image: &Rgba) -> Vec<(usize, usize)> {
        (0..image.height)
            .flat_map(|y| (0..image.width).map(move |x| (x, y)))
            .filter(|&(x, y)| image.get(x, y)[0] == 255)
            .collect()
    }

    #[test]
    fn bflim_swizzle_values() {
        // 0: as stored (8×32)
        let b = marked(0, &[(3, 19), (0, 0)]);
        assert_eq!(whites(&decode(&b).unwrap()), [(0, 0), (3, 19)]);
        // 4: stored 32×8, visible (x, y) at stored (31 − y, x)
        let b = marked(4, &[(31, 0), (12, 3), (0, 7)]);
        assert_eq!(whites(&decode(&b).unwrap()), [(0, 0), (3, 19)]);
        // 8: stored 32×8, visible (x, y) at stored (y, x)
        let b = marked(8, &[(0, 0), (19, 3), (31, 7)]);
        assert_eq!(whites(&decode(&b).unwrap()), [(0, 0), (3, 19)]);
        // the values in between and after are refused, not guessed
        for value in [1, 2, 3, 5, 6, 7, 9, 0x10, 0xFF] {
            let mut b = flim_bytes(8, 8, Format::L8, 0);
            let at = b.len() - 0x14 + 15;
            b[at] = value;
            let e = read(&b).unwrap_err().to_string();
            assert!(e.contains(&format!("swizzle value {value}")), "{e}");
        }
        assert_eq!(Swizzle::from_value(4).map(Swizzle::value), Some(4));
    }

    #[test]
    fn bflim_replace_same_size_and_format() {
        for format in every_format() {
            for swizzle in [0, 4, 8] {
                let b = flim_bytes(5, 20, format, swizzle);
                // the same image keeps every byte, a lossy format's too
                let same = decode(&b).unwrap();
                assert_eq!(replace(&b, &same).unwrap(), b, "{format:?} {swizzle}");
                let mut image = same.clone();
                // colours the format holds: two of its own pixels, swapped
                image.pixels.swap(0, 99);
                let out = replace(&b, &image).unwrap();
                assert_eq!(out.len(), b.len());
                // the footer stays
                assert_eq!(&out[out.len() - 0x28..], &b[b.len() - 0x28..]);
                if !format.lossy() {
                    assert_ne!(out, b, "{format:?} {swizzle}");
                    assert_eq!(decode(&out).unwrap(), image, "{format:?} {swizzle}");
                }
                // only the tiles of the two pixels change, a lossy format's too
                let f = read(&b).unwrap();
                let tile_bytes = 64 * format.bits() / 8;
                let tiles: Vec<usize> = [(0, 0), (4, 19)]
                    .iter()
                    .map(|&(x, y)| {
                        let (sx, sy) = f.stored_at(x, y);
                        sy / 8 * (f.stored_width / 8) + sx / 8
                    })
                    .collect();
                for (k, (a, z)) in b.iter().zip(&out).enumerate() {
                    if !tiles.contains(&(k / tile_bytes)) {
                        assert_eq!(a, z, "{format:?} {swizzle} byte {k}");
                    }
                }
                // the padding keeps its pixels
                let before = pica::decode(format, &b, f.stored_width, f.stored_height).unwrap();
                let after = pica::decode(format, &out, f.stored_width, f.stored_height).unwrap();
                let pad = if swizzle == 0 { (7, 31) } else { (0, 7) };
                assert_eq!(before.get(pad.0, pad.1), after.get(pad.0, pad.1));
                // another size is refused
                assert!(replace(&b, &Rgba::new(20, 5)).is_err());
            }
        }
    }

    #[test]
    fn bflim_every_prefix_is_refused_without_a_panic() {
        for swizzle in [0, 4, 8] {
            let b = flim_bytes(5, 20, Format::Rgba4, swizzle);
            for end in 0..b.len() {
                assert!(read(&b[..end]).is_err(), "{end}");
                assert!(decode(&b[..end]).is_err(), "{end}");
                assert!(replace(&b[..end], &Rgba::new(5, 20)).is_err(), "{end}");
            }
        }
    }

    #[test]
    fn broken_footers_are_errors() {
        let good = flim_bytes(8, 8, Format::L8, 0);
        let at = good.len() - 0x28;
        let broken = |o: usize, v: &[u8]| {
            let mut b = good.clone();
            b[at + o..at + o + v.len()].copy_from_slice(v);
            read(&b).unwrap_err().to_string()
        };
        assert!(broken(0, b"CLIM").contains("FLIM"));
        assert!(broken(4, &[0xFE, 0xFF]).contains("big-endian"));
        assert!(broken(0x0C, &1u32.to_le_bytes()).contains("size"));
        assert!(broken(0x14, b"xxxx").contains("imag"));
        assert!(broken(6, &0x10u16.to_le_bytes()).contains("header size"));
        assert!(broken(0x10, &2u16.to_le_bytes()).contains("block"));
        assert!(broken(0x14 + 4, &0x14u32.to_le_bytes()).contains("imag size"));
        assert!(broken(0x14 + 14, &[14]).contains("format"));
        assert!(broken(0x14 + 8, &0u16.to_le_bytes()).contains("size"));
        assert!(broken(0x14 + 8, &5000u16.to_le_bytes()).contains("size"));
        // a data size that is not the stored image's
        assert!(broken(0x14 + 16, &1u32.to_le_bytes()).contains("data"));
        // a wider image than its pixel bytes
        assert!(broken(0x14 + 8, &64u16.to_le_bytes()).contains("data"));
    }
}
