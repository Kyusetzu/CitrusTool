//! BCFNT: glyph sheets, widths and the character map. `FontWidths` reads only the last two, for
//! measuring text; `Font` adds the sheets, for drawing.

use crate::TextureError;
use crate::layout::{u8_at, u16_at, u32_at};
use crate::pica::{self, Format, Rgba};
use std::collections::{HashMap, HashSet};

const WHAT: &str = "BCFNT";

fn bad(why: &str) -> TextureError {
    TextureError::format(WHAT, why)
}

/// A glyph's widths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Widths {
    pub left: i8,
    pub glyph: u8,
    pub advance: u8,
}

/// How wide each character of a font is drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontWidths {
    pub line_feed: u8,
    fallback: u16,
    default_widths: Widths,
    widths: HashMap<u16, Widths>,
    map: HashMap<u16, u16>,
}

impl FontWidths {
    pub fn parse(b: &[u8]) -> Result<FontWidths, TextureError> {
        if b.get(..4) != Some(b"CFNT".as_slice()) {
            return Err(bad("no CFNT header"));
        }
        if b.get(4..6) != Some([0xFF, 0xFE].as_slice()) {
            return Err(TextureError::Unsupported("a big-endian BCFNT".into()));
        }
        let finf = usize::from(u16_at(b, 6)?);
        if b.get(finf..finf.saturating_add(4)) != Some(b"FINF".as_slice()) {
            return Err(bad("no FINF block"));
        }
        // the block links point past their 8-byte heads, and a block seen before ends its chain
        let mut cwdh = u32_at(b, finf + 0x14)? as usize;
        let mut cmap = u32_at(b, finf + 0x18)? as usize;
        let mut seen = HashSet::new();
        let mut widths = HashMap::new();
        while cwdh != 0 && seen.insert(cwdh) {
            let (start, end) = (u16_at(b, cwdh)?, u16_at(b, cwdh + 2)?);
            for g in start..=end {
                let p = cwdh + 8 + 3 * usize::from(g - start);
                widths.insert(
                    g,
                    Widths {
                        left: u8_at(b, p)? as i8,
                        glyph: u8_at(b, p + 1)?,
                        advance: u8_at(b, p + 2)?,
                    },
                );
            }
            cwdh = u32_at(b, cwdh + 4)? as usize;
        }
        let mut map = HashMap::new();
        while cmap != 0 && seen.insert(cmap) {
            let (start, end) = (u16_at(b, cmap)?, u16_at(b, cmap + 2)?);
            let body = cmap + 0xC;
            match u16_at(b, cmap + 4)? {
                0 => {
                    let first = u16_at(b, body)?;
                    for c in start..=end {
                        map.insert(c, first.wrapping_add(c - start));
                    }
                }
                1 => {
                    for c in start..=end {
                        let g = u16_at(b, body + 2 * usize::from(c - start))?;
                        if g != 0xFFFF {
                            map.insert(c, g);
                        }
                    }
                }
                2 => {
                    let n = usize::from(u16_at(b, body)?);
                    for i in 0..n {
                        let p = body + 2 + 4 * i;
                        map.insert(u16_at(b, p)?, u16_at(b, p + 2)?);
                    }
                }
                other => {
                    return Err(TextureError::format(WHAT, format!("CMAP method {other}")));
                }
            }
            cmap = u32_at(b, cmap + 8)? as usize;
        }
        Ok(FontWidths {
            line_feed: u8_at(b, finf + 9)?,
            fallback: u16_at(b, finf + 0xA)?,
            default_widths: Widths {
                left: u8_at(b, finf + 0xC)? as i8,
                glyph: u8_at(b, finf + 0xD)?,
                advance: u8_at(b, finf + 0xE)?,
            },
            widths,
            map,
        })
    }

    /// The glyph for a character, or the font's own stand-in.
    pub fn glyph(&self, unit: u16) -> u16 {
        self.map.get(&unit).copied().unwrap_or(self.fallback)
    }

    /// A glyph's widths.
    pub fn widths(&self, glyph: u16) -> Widths {
        self.widths
            .get(&glyph)
            .copied()
            .unwrap_or(self.default_widths)
    }

    /// The advance of `c`, in pixels; a character the font lacks is drawn as its fallback glyph.
    pub fn advance(&self, c: char) -> u32 {
        let glyph = u16::try_from(u32::from(c)).map_or(self.fallback, |u| self.glyph(u));
        u32::from(self.widths(glyph).advance)
    }

    /// The widest advance of the font.
    pub fn widest(&self) -> u32 {
        u32::from(
            self.widths
                .values()
                .map(|w| w.advance)
                .max()
                .unwrap_or(self.default_widths.advance),
        )
    }

    /// How many characters the font maps.
    pub fn glyph_count(&self) -> usize {
        self.map.len()
    }
}

/// A font as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Font {
    pub metrics: FontWidths,
    pub height: u8,
    pub ascent: u8,
    pub cell_width: u8,
    pub cell_height: u8,
    pub columns: usize,
    pub rows: usize,
    sheets: Vec<Rgba>,
}

/// Reads a BCFNT with its sheets.
pub fn read(b: &[u8]) -> Result<Font, TextureError> {
    let metrics = FontWidths::parse(b)?;
    let finf = usize::from(u16_at(b, 6)?);
    let tglp = (u32_at(b, finf + 0x10)? as usize).saturating_sub(8);
    let height = u8_at(b, finf + 0x1C)?;
    let ascent = u8_at(b, finf + 0x1E)?;
    if b.get(tglp..tglp.saturating_add(4)) != Some(b"TGLP".as_slice()) {
        return Err(bad("no TGLP block"));
    }
    let cell_width = u8_at(b, tglp + 8)?;
    let cell_height = u8_at(b, tglp + 9)?;
    let sheet_size = u32_at(b, tglp + 0xC)? as usize;
    let sheet_count = usize::from(u16_at(b, tglp + 0x10)?);
    let format = Format::from_pica(u32::from(u16_at(b, tglp + 0x12)? & 0x7FFF))
        .ok_or_else(|| bad("an unknown sheet format"))?;
    let columns = usize::from(u16_at(b, tglp + 0x14)?);
    let rows = usize::from(u16_at(b, tglp + 0x16)?);
    let sheet_w = usize::from(u16_at(b, tglp + 0x18)?);
    let sheet_h = usize::from(u16_at(b, tglp + 0x1A)?);
    let data = u32_at(b, tglp + 0x1C)? as usize;
    if columns == 0 || rows == 0 || sheet_w == 0 || sheet_h == 0 || sheet_w > 4096 || sheet_h > 4096
    {
        return Err(bad("a sheet of no size"));
    }
    let mut sheets = Vec::with_capacity(sheet_count.min(256));
    for i in 0..sheet_count {
        let from = i
            .checked_mul(sheet_size)
            .and_then(|o| o.checked_add(data))
            .ok_or_else(|| bad("a sheet too far out"))?;
        let bytes = b
            .get(from..from.saturating_add(sheet_size))
            .ok_or_else(|| bad("a sheet is outside the file"))?;
        sheets.push(pica::decode(format, bytes, sheet_w, sheet_h)?);
    }
    Ok(Font {
        metrics,
        height,
        ascent,
        cell_width,
        cell_height,
        columns,
        rows,
        sheets,
    })
}

impl Font {
    /// The glyph for a character, or the font's own stand-in.
    pub fn glyph(&self, unit: u16) -> u16 {
        self.metrics.glyph(unit)
    }

    pub fn widths(&self, glyph: u16) -> Widths {
        self.metrics.widths(glyph)
    }

    /// The sheet and the top left of a glyph's cell in it.
    pub fn cell(&self, glyph: u16) -> Option<(&Rgba, usize, usize)> {
        let per_sheet = self.columns * self.rows;
        let g = usize::from(glyph);
        let sheet = self.sheets.get(g / per_sheet)?;
        let at = g % per_sheet;
        // each cell has a line of space before it
        Some((
            sheet,
            (at % self.columns) * (usize::from(self.cell_width) + 1) + 1,
            (at / self.columns) * (usize::from(self.cell_height) + 1) + 1,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::font_bytes;

    #[test]
    fn a_font_reads_with_its_glyphs() {
        let f = read(&font_bytes(0x41)).unwrap();
        assert_eq!((f.metrics.line_feed, f.height), (10, 7));
        assert_eq!((f.columns, f.rows), (2, 2));
        assert_eq!(f.glyph(0x42), 1);
        assert_eq!(f.glyph(0x7000), 0, "the stand-in");
        assert_eq!(f.widths(1).advance, 8);
        let (sheet, x, y) = f.cell(3).unwrap();
        assert_eq!((sheet.width, x, y), (16, 9, 9));
        assert!(f.cell(4).is_none());
    }

    #[test]
    fn cut_or_damaged_files_are_errors_not_panics() {
        let b = font_bytes(0x41);
        for cut in 0..b.len() {
            let _ = read(&b[..cut]);
        }
        for at in 0..0x60.min(b.len()) {
            let mut d = b.clone();
            d[at] ^= 0xFF;
            let _ = read(&d);
        }
        assert!(read(&b[..0x20]).is_err());
    }

    #[test]
    fn a_chain_of_blocks_that_returns_to_itself_ends() {
        for magic in [&b"CWDH"[..], &b"CMAP"[..]] {
            let mut b = font_bytes(0x41);
            let at = b.windows(4).position(|w| w == magic).unwrap();
            let link = if magic == b"CWDH" {
                at + 0xC
            } else {
                at + 0x10
            };
            let own = ((at + 8) as u32).to_le_bytes();
            b[link..link + 4].copy_from_slice(&own);
            let start = std::time::Instant::now();
            assert_eq!(read(&b).unwrap().glyph(0x42), 1);
            assert!(start.elapsed() < std::time::Duration::from_secs(1));
        }
    }
}
