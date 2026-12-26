//! A whole picture: brightness and two colours in half size, as videos keep them, and what other
//! programs take instead.

use crate::VideoError;
use crate::mobiclip::Planes;

/// Black and white, and the range of the colours, in a video's numbers. All videos seen keep to
/// them; whether the console mixes red, green and blue by BT.601, as here, is not proven.
const BLACK: i32 = 16;
const WHITE: i32 = 235;
const GREY: u8 = 128;

/// A picture with even sides, its rows without gaps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    /// Brightness, and the two colours in half size (blue, then red).
    pub planes: [Vec<u8>; 3],
}

impl Picture {
    pub fn black(width: usize, height: usize) -> Picture {
        let (width, height) = (width.next_multiple_of(2), height.next_multiple_of(2));
        let half = vec![GREY; width * height / 4];
        Picture {
            width,
            height,
            planes: [vec![BLACK as u8; width * height], half.clone(), half],
        }
    }

    /// Draws decoded planes with their upper left corner at `x` and `y`, both even.
    pub(crate) fn draw(&mut self, from: &Planes, x: usize, y: usize) {
        for (i, plane) in self.planes.iter_mut().enumerate() {
            let (width, x, y) = match i {
                0 => (self.width, x, y),
                _ => (self.width / 2, x / 2, y / 2),
            };
            let rows = plane.chunks_exact_mut(width).skip(y);
            for (to, row) in rows.zip(from.rows(i)) {
                to[x..x + row.len()].copy_from_slice(row);
            }
        }
    }

    /// Red, green and blue of every pixel, row by row from the top.
    pub fn rgb(&self) -> Vec<u8> {
        // in 1/65536: 255/219 for the brightness, the factors of BT.601 for the colours
        const LIGHT: i32 = 76_309;
        const HALF: i32 = 1 << 15;
        let [light, blue, red] = &self.planes;
        let mut out = Vec::with_capacity(light.len() * 3);
        for (y, row) in light.chunks_exact(self.width).enumerate() {
            let at = y / 2 * (self.width / 2);
            for (x, v) in row.iter().enumerate() {
                let v = (i32::from(*v) - BLACK) * LIGHT + HALF;
                let b = i32::from(blue[at + x / 2]) - i32::from(GREY);
                let r = i32::from(red[at + x / 2]) - i32::from(GREY);
                let mixed = [
                    v + 104_597 * r,
                    v - 53_279 * r - 25_675 * b,
                    v + 132_201 * b,
                ];
                out.extend(mixed.map(|c| (c >> 16).clamp(0, 255) as u8));
            }
        }
        out
    }

    /// The picture as a PNG file.
    pub fn png(&self) -> Result<Vec<u8>, VideoError> {
        let fail = |e: png::EncodingError| VideoError::Damaged(format!("PNG: {e}"));
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, self.width as u32, self.height as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(fail)?;
        writer.write_image_data(&self.rgb()).map_err(fail)?;
        writer.finish().map_err(fail)?;
        Ok(out)
    }

    /// The planes in the numbers of a JPEG file, which use the whole byte.
    pub(crate) fn full_range(&self) -> [Vec<u8>; 3] {
        let light: [u8; 256] = std::array::from_fn(|v| {
            let v = (v as i32 - BLACK) * 255;
            let span = WHITE - BLACK;
            (v + span / 2).div_euclid(span).clamp(0, 255) as u8
        });
        let colour: [u8; 256] = std::array::from_fn(|v| {
            let v = (v as i32 - 128) * 255;
            (128 + (v + 112).div_euclid(224)).clamp(0, 255) as u8
        });
        let [y, b, r] = &self.planes;
        let with = |plane: &[u8], table: &[u8; 256]| {
            plane.iter().map(|v| table[usize::from(*v)]).collect()
        };
        [with(y, &light), with(b, &colour), with(r, &colour)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(y: u8, b: u8, r: u8) -> Picture {
        let mut p = Picture::black(4, 2);
        p.planes = [vec![y; 8], vec![b; 2], vec![r; 2]];
        p
    }

    #[test]
    fn the_ends_of_the_range_are_black_and_white_and_colours_are_theirs() {
        for ((y, b, r), rgb) in [
            ((16, 128, 128), [0, 0, 0]),
            ((235, 128, 128), [255, 255, 255]),
            // BT.601's red, green and blue
            ((81, 90, 240), [254, 0, 0]),
            ((145, 54, 34), [0, 255, 1]),
            ((41, 240, 110), [0, 0, 255]),
        ] {
            let got = filled(y, b, r).rgb();
            assert_eq!(got.len(), 24);
            for (got, want) in got[..3].iter().zip(rgb) {
                assert!(got.abs_diff(want) <= 1, "{got} {rgb:?}");
            }
        }
        let full = filled(235, 240, 16).full_range();
        assert_eq!((full[0][0], full[1][0], full[2][0]), (255, 255, 1));
        assert_eq!(filled(16, 128, 128).full_range()[0][0], 0);
        assert_eq!(filled(16, 128, 128).full_range()[1][0], 128);
    }
}
