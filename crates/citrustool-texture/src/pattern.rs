//! ACNL's patterns (`MyDesign/tex/myD_*.bin`): 32 × 128 pixels of 4 bits, row by row, the first in the
//! low bits (four parts of 32 × 32 one below the other), each naming one of 15 colours;
//! the 15 bytes behind them pick those colours from the game's table of 256, `MyDesign/plt/picker.bin`
//! (the code loads it: research note 2026-11-13). Five bytes more stay as they are.

use crate::TextureError;
use crate::pica::Rgba;

const WHAT: &str = "pattern";
const WIDTH: usize = 32;
const HEIGHT: usize = 128;
const PIXELS: usize = WIDTH * HEIGHT / 2;
/// The size of a pattern file.
pub const LEN: usize = PIXELS + 15 + 5;
/// The table of colours.
pub const PICKER: &str = "MyDesign/plt/picker.bin";

/// The game's 256 colours, as RGBA; an entry with its low 4 bits set is not used.
pub fn picker(b: &[u8]) -> Result<[[u8; 4]; 256], TextureError> {
    if b.len() != 512 {
        return Err(TextureError::format(WHAT, "a colour table is 512 bytes"));
    }
    let mut out = [[0u8; 4]; 256];
    for (i, c) in out.iter_mut().enumerate() {
        let v = u16::from_le_bytes([b[2 * i], b[2 * i + 1]]);
        let n = |s: u16| ((v >> s) & 0xF) as u8 * 17;
        *c = [n(12), n(8), n(4), 255];
    }
    Ok(out)
}

fn check(b: &[u8]) -> Result<(), TextureError> {
    if b.len() != LEN {
        return Err(TextureError::format(
            WHAT,
            format!("a pattern is {LEN} bytes"),
        ));
    }
    Ok(())
}

/// The 15 colours a pattern uses.
fn colors(b: &[u8], table: &[[u8; 4]; 256]) -> Vec<[u8; 4]> {
    b[PIXELS..PIXELS + 15]
        .iter()
        .map(|&i| table[usize::from(i)])
        .collect()
}

/// The pattern's picture.
pub fn decode(b: &[u8], table: &[[u8; 4]; 256]) -> Result<Rgba, TextureError> {
    check(b)?;
    let colors = colors(b, table);
    let mut image = Rgba::new(WIDTH, HEIGHT);
    for (i, p) in image.pixels.iter_mut().enumerate() {
        let byte = b[i / 2];
        let index = usize::from(if i % 2 == 0 { byte & 0xF } else { byte >> 4 });
        // 15 names no colour: shown clear
        *p = colors.get(index).copied().unwrap_or([0, 0, 0, 0]);
    }
    Ok(image)
}

/// The pattern with a new picture: each pixel takes the nearest of its 15 colours, which stay; a
/// clear pixel takes 15, which is clear.
pub fn encode(b: &[u8], table: &[[u8; 4]; 256], image: &Rgba) -> Result<Vec<u8>, TextureError> {
    check(b)?;
    if (image.width, image.height) != (WIDTH, HEIGHT) {
        return Err(TextureError::format(
            WHAT,
            format!(
                "a pattern is {WIDTH}×{HEIGHT}, the picture {}×{}",
                image.width, image.height
            ),
        ));
    }
    let colors = colors(b, table);
    let nearest = |p: [u8; 4]| -> u8 {
        let d = |c: &[u8; 4]| -> i32 {
            (0..3)
                .map(|k| (i32::from(c[k]) - i32::from(p[k])).pow(2))
                .sum()
        };
        // a colour used twice keeps the number the pixel had
        (0..colors.len())
            .min_by_key(|&i| d(&colors[i]))
            .unwrap_or(0) as u8
    };
    let before = decode(b, table)?;
    let mut out = b.to_vec();
    for i in 0..WIDTH * HEIGHT {
        // a pixel that did not change keeps its number, even where two numbers share a colour
        let index = if image.pixels[i] == before.pixels[i] {
            let byte = b[i / 2];
            if i % 2 == 0 { byte & 0xF } else { byte >> 4 }
        } else if image.pixels[i][3] < 128 {
            // clear, as 15 is
            15
        } else {
            nearest(image.pixels[i])
        };
        if i % 2 == 0 {
            out[i / 2] = (out[i / 2] & 0xF0) | index;
        } else {
            out[i / 2] = (out[i / 2] & 0x0F) | (index << 4);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> [[u8; 4]; 256] {
        let mut b = vec![0u8; 512];
        for i in 0..256 {
            // a grey of the index's low 4 bits
            let g = (i & 0xF) as u16;
            let v = g << 12 | g << 8 | g << 4;
            b[2 * i..2 * i + 2].copy_from_slice(&v.to_le_bytes());
        }
        picker(&b).unwrap()
    }

    fn pattern() -> Vec<u8> {
        let mut b = vec![0u8; LEN];
        // pixels alternate colours 1 and 2
        b[..PIXELS].fill(0x21);
        for k in 0..15 {
            b[PIXELS + k] = k as u8;
        }
        b[PIXELS + 15..].copy_from_slice(&[1, 2, 3, 4, 5]);
        b
    }

    #[test]
    fn a_pattern_reads_through_its_colours() {
        let image = decode(&pattern(), &table()).unwrap();
        assert_eq!(image.get(0, 0), [17, 17, 17, 255]);
        assert_eq!(image.get(1, 0), [34, 34, 34, 255]);
    }

    #[test]
    fn a_picture_goes_back_and_the_rest_stays() {
        let b = pattern();
        let t = table();
        let image = decode(&b, &t).unwrap();
        assert_eq!(encode(&b, &t, &image).unwrap(), b, "unchanged");
        let mut changed = image.clone();
        changed.pixels[0] = [200, 200, 200, 255];
        let out = encode(&b, &t, &changed).unwrap();
        assert_eq!(
            decode(&out, &t).unwrap().get(0, 0),
            [204, 204, 204, 255],
            "the nearest colour"
        );
        assert_eq!(out[PIXELS..], b[PIXELS..]);
        assert!(encode(&b, &t, &Rgba::new(32, 32)).is_err());
        assert!(decode(&b[..100], &t).is_err());
        assert!(picker(&[0; 10]).is_err());
    }

    #[test]
    fn a_clear_pixel_stays_clear() {
        let mut b = pattern();
        b[0] = 0x2F;
        let t = table();
        let mut image = decode(&b, &t).unwrap();
        assert_eq!(image.get(0, 0)[3], 0);
        // an editor that writes white into clear pixels, and a pixel erased
        image.pixels[0] = [255, 255, 255, 0];
        image.pixels[2] = [0, 0, 0, 0];
        let out = encode(&b, &t, &image).unwrap();
        assert_eq!(out[0] & 0xF, 0xF);
        assert_eq!(out[1] & 0xF, 0xF);
    }
}
