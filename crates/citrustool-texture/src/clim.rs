//! BCLIM: a layout image. The pixels come first, stored at the next powers of two (at least 8)
//! of the image's size; a 0x28-byte footer follows: the CLIM header and the `imag` block
//! (width, height, format in BCLIM's own numbering). The visible image is the padded image's
//! top-left part.

use crate::TextureError;
use crate::pica::{self, Format, Rgba};

const WHAT: &str = "BCLIM";
const FOOTER: usize = 0x28;

/// A BCLIM's facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clim {
    pub width: usize,
    pub height: usize,
    pub format: Format,
    /// The stored size (powers of two).
    pub stored_width: usize,
    pub stored_height: usize,
}

fn padded(v: usize) -> usize {
    v.max(8).next_power_of_two()
}

/// The BCLIM's facts from its footer.
pub fn read(b: &[u8]) -> Result<Clim, TextureError> {
    if b.len() < FOOTER {
        return Err(TextureError::format(WHAT, "shorter than its footer"));
    }
    read_footer(&b[b.len() - FOOTER..], b.len())
}

/// The facts from the footer `f` (the last 0x28 bytes) of a BCLIM of `len` bytes: everything
/// [`read`] checks needs only these.
pub fn read_footer(f: &[u8], len: usize) -> Result<Clim, TextureError> {
    let bad = |why: &str| TextureError::format(WHAT, why);
    if f.len() != FOOTER || len < FOOTER {
        return Err(bad("shorter than its footer"));
    }
    if &f[..4] != b"CLIM" || &f[0x14..0x18] != b"imag" {
        return Err(bad("no CLIM footer"));
    }
    let imag = 0x14;
    let width = usize::from(u16::from_le_bytes([f[imag + 8], f[imag + 9]]));
    let height = usize::from(u16::from_le_bytes([f[imag + 10], f[imag + 11]]));
    let format = Format::from_clim(f[imag + 12]).ok_or_else(|| bad("an unknown format"))?;
    let clim = Clim {
        width,
        height,
        format,
        stored_width: padded(width),
        stored_height: padded(height),
    };
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return Err(bad("a size of zero or over 4096"));
    }
    if pica::data_size(format, clim.stored_width, clim.stored_height, 1) > len - FOOTER {
        return Err(bad("fewer pixel bytes than its size needs"));
    }
    Ok(clim)
}

/// The visible image.
pub fn decode(b: &[u8]) -> Result<Rgba, TextureError> {
    let c = read(b)?;
    let full = pica::decode(c.format, b, c.stored_width, c.stored_height)?;
    let mut out = Rgba::new(c.width, c.height);
    for y in 0..c.height {
        for x in 0..c.width {
            out.pixels[y * c.width + x] = full.get(x, y);
        }
    }
    Ok(out)
}

/// The BCLIM with its visible image replaced by `image` (the same size); the padding keeps
/// what it showed.
pub fn replace(b: &[u8], image: &Rgba) -> Result<Vec<u8>, TextureError> {
    let c = read(b)?;
    if (image.width, image.height) != (c.width, c.height) {
        return Err(TextureError::format(
            WHAT,
            format!(
                "a {}×{} image for a {}×{} one",
                image.width, image.height, c.width, c.height
            ),
        ));
    }
    let mut full = pica::decode(c.format, b, c.stored_width, c.stored_height)?;
    for y in 0..c.height {
        for x in 0..c.width {
            full.pixels[y * c.stored_width + x] = image.get(x, y);
        }
    }
    let data = pica::encode(c.format, &full)?;
    let mut out = b.to_vec();
    out[..data.len()].copy_from_slice(&data);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::clim_bytes;

    #[test]
    fn facts_and_padding() {
        let b = clim_bytes(95, 95, Format::Etc1A4);
        let c = read(&b).unwrap();
        assert_eq!(
            (c.width, c.height, c.stored_width, c.stored_height),
            (95, 95, 128, 128)
        );
        assert_eq!(c.format, Format::Etc1A4);
        assert_eq!(decode(&b).unwrap().width, 95);
    }

    #[test]
    fn the_visible_part_is_the_top_left_of_the_stored_image() {
        let b = clim_bytes(8, 4, Format::L8);
        let full = pica::decode(Format::L8, &b, 8, 8).unwrap();
        let visible = decode(&b).unwrap();
        assert_eq!(visible.get(0, 0), full.get(0, 0));
        assert_eq!(visible.get(7, 3), full.get(7, 3));
    }

    #[test]
    fn replace_writes_the_visible_part_only() {
        let b = clim_bytes(8, 4, Format::L8);
        let mut image = Rgba::new(8, 4);
        image
            .pixels
            .iter_mut()
            .for_each(|p| *p = [200, 200, 200, 255]);
        let out = replace(&b, &image).unwrap();
        assert_eq!(out.len(), b.len());
        assert_eq!(decode(&out).unwrap(), image);
        // the padding rows keep their pixels
        let before = pica::decode(Format::L8, &b, 8, 8).unwrap();
        let after = pica::decode(Format::L8, &out, 8, 8).unwrap();
        assert_eq!(before.get(3, 6), after.get(3, 6));
        assert!(replace(&b, &Rgba::new(8, 8)).is_err());
    }

    #[test]
    fn broken_files_are_errors() {
        assert!(read(b"short").is_err());
        let mut b = clim_bytes(8, 8, Format::L8);
        let at = b.len() - 0x14 + 12;
        b[at] = 99;
        assert!(read(&b).is_err());
        // a size whose pixels do not fit
        let mut b = clim_bytes(8, 8, Format::L8);
        let at = b.len() - 0x14 + 8;
        b[at..at + 2].copy_from_slice(&512u16.to_le_bytes());
        assert!(read(&b).is_err());
    }
}
