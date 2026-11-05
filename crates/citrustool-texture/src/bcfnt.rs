//! BCFNT, read for drawing: glyph sheets, widths and the character map. No part of it is written.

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

/// A font as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Font {
    pub line_feed: u8,
    pub height: u8,
    pub ascent: u8,
    pub cell_width: u8,
    pub cell_height: u8,
    pub columns: usize,
    pub rows: usize,
    sheets: Vec<Rgba>,
    map: HashMap<u16, u16>,
    widths: HashMap<u16, Widths>,
    fallback: u16,
    default_widths: Widths,
}

/// Reads a BCFNT.
pub fn read(b: &[u8]) -> Result<Font, TextureError> {
    if b.get(..4) != Some(b"CFNT".as_slice()) {
        return Err(bad("no CFNT header"));
    }
    let finf = usize::from(u16_at(b, 6)?);
    if b.get(finf..finf + 4) != Some(b"FINF".as_slice()) {
        return Err(bad("no FINF block"));
    }
    let line_feed = u8_at(b, finf + 9)?;
    let fallback = u16_at(b, finf + 0xA)?;
    let default_widths = Widths {
        left: u8_at(b, finf + 0xC)? as i8,
        glyph: u8_at(b, finf + 0xD)?,
        advance: u8_at(b, finf + 0xE)?,
    };
    // these point past their blocks' 8-byte heads
    let tglp = (u32_at(b, finf + 0x10)? as usize).saturating_sub(8);
    let mut cwdh = (u32_at(b, finf + 0x14)? as usize).saturating_sub(8);
    let mut cmap = (u32_at(b, finf + 0x18)? as usize).saturating_sub(8);
    let height = u8_at(b, finf + 0x1C)?;
    let ascent = u8_at(b, finf + 0x1E)?;
    if b.get(tglp..tglp + 4) != Some(b"TGLP".as_slice()) {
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
    let mut widths = HashMap::new();
    let mut seen = HashSet::new();
    while cwdh != 0 {
        if !seen.insert(cwdh) {
            return Err(bad("a chain of blocks that returns to itself"));
        }
        if b.get(cwdh..cwdh + 4) != Some(b"CWDH".as_slice()) {
            return Err(bad("no CWDH block"));
        }
        let (start, end) = (u16_at(b, cwdh + 8)?, u16_at(b, cwdh + 0xA)?);
        for g in start..=end {
            let p = cwdh + 0x10 + 3 * usize::from(g - start);
            widths.insert(
                g,
                Widths {
                    left: u8_at(b, p)? as i8,
                    glyph: u8_at(b, p + 1)?,
                    advance: u8_at(b, p + 2)?,
                },
            );
        }
        cwdh = (u32_at(b, cwdh + 0xC)? as usize).saturating_sub(8);
    }
    let mut map = HashMap::new();
    seen.clear();
    while cmap != 0 {
        if !seen.insert(cmap) {
            return Err(bad("a chain of blocks that returns to itself"));
        }
        if b.get(cmap..cmap + 4) != Some(b"CMAP".as_slice()) {
            return Err(bad("no CMAP block"));
        }
        let (start, end) = (u16_at(b, cmap + 8)?, u16_at(b, cmap + 0xA)?);
        let body = cmap + 0x14;
        match u16_at(b, cmap + 0xC)? {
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
                    let p = body + 4 + 4 * i;
                    map.insert(u16_at(b, p)?, u16_at(b, p + 2)?);
                }
            }
            _ => return Err(bad("an unknown character map")),
        }
        cmap = (u32_at(b, cmap + 0x10)? as usize).saturating_sub(8);
    }
    Ok(Font {
        line_feed,
        height,
        ascent,
        cell_width,
        cell_height,
        columns,
        rows,
        sheets,
        map,
        widths,
        fallback,
        default_widths,
    })
}

impl Font {
    /// The glyph for a character, or the font's own stand-in.
    pub fn glyph(&self, unit: u16) -> u16 {
        self.map.get(&unit).copied().unwrap_or(self.fallback)
    }

    pub fn widths(&self, glyph: u16) -> Widths {
        self.widths
            .get(&glyph)
            .copied()
            .unwrap_or(self.default_widths)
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
        assert_eq!((f.line_feed, f.height), (10, 7));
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
    fn a_chain_of_blocks_that_returns_to_itself_is_refused_at_once() {
        let mut b = font_bytes(0x41);
        let cwdh = b.windows(4).position(|w| w == b"CWDH").unwrap();
        let link = ((cwdh + 8) as u32).to_le_bytes();
        b[cwdh + 0xC..cwdh + 0x10].copy_from_slice(&link);
        let why = read(&b).unwrap_err().to_string();
        assert!(why.contains("returns to itself"), "{why}");
        let mut b = font_bytes(0x41);
        let cmap = b.windows(4).position(|w| w == b"CMAP").unwrap();
        let link = ((cmap + 8) as u32).to_le_bytes();
        b[cmap + 0x10..cmap + 0x14].copy_from_slice(&link);
        let why = read(&b).unwrap_err().to_string();
        assert!(why.contains("returns to itself"), "{why}");
    }
}
