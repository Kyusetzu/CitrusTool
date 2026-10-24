//! The widths of a BCFNT font: only FINF, CWDH and CMAP are read (no glyph images).

use std::collections::HashMap;

use crate::TextError;

/// How wide each character of a font is drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontWidths {
    pub line_feed: u8,
    fallback: u16,
    default_advance: u8,
    advances: HashMap<u16, u8>,
    glyphs: HashMap<u32, u16>,
}

impl FontWidths {
    pub fn parse(bytes: &[u8]) -> Result<FontWidths, TextError> {
        let what = "BCFNT";
        let early = || TextError::format(what, "the font ends early");
        if bytes.get(..4) != Some(b"CFNT".as_slice()) {
            return Err(TextError::format(what, "no CFNT header"));
        }
        if bytes.get(4..6) != Some([0xFF, 0xFE].as_slice()) {
            return Err(TextError::Unsupported("a big-endian BCFNT".into()));
        }
        let finf = usize::from(u16_at(bytes, 6).ok_or_else(early)?);
        if bytes.get(finf..finf + 4) != Some(b"FINF".as_slice()) {
            return Err(TextError::format(what, "no FINF block"));
        }
        let line_feed = *bytes.get(finf + 9).ok_or_else(early)?;
        let fallback = u16_at(bytes, finf + 10).ok_or_else(early)?;
        let default_advance = *bytes.get(finf + 14).ok_or_else(early)?;
        let mut cwdh = u32_at(bytes, finf + 20).ok_or_else(early)? as usize;
        let mut cmap = u32_at(bytes, finf + 24).ok_or_else(early)? as usize;
        let mut advances = HashMap::new();
        // the blocks form chains; a block seen before ends its chain
        let mut seen = std::collections::HashSet::new();
        while cwdh != 0 && seen.insert(cwdh) {
            let first = u16_at(bytes, cwdh).ok_or_else(early)?;
            let last = u16_at(bytes, cwdh + 2).ok_or_else(early)?;
            for index in first..=last {
                let at = cwdh + 8 + 3 * usize::from(index - first) + 2;
                advances.insert(index, *bytes.get(at).ok_or_else(early)?);
            }
            cwdh = u32_at(bytes, cwdh + 4).ok_or_else(early)? as usize;
        }
        let mut glyphs = HashMap::new();
        while cmap != 0 && seen.insert(cmap) {
            let first = u32::from(u16_at(bytes, cmap).ok_or_else(early)?);
            let last = u32::from(u16_at(bytes, cmap + 2).ok_or_else(early)?);
            let method = u16_at(bytes, cmap + 4).ok_or_else(early)?;
            let data = cmap + 12;
            match method {
                0 => {
                    let offset = u32::from(u16_at(bytes, data).ok_or_else(early)?);
                    for code in first..=last {
                        glyphs.insert(code, (code - first + offset) as u16);
                    }
                }
                1 => {
                    for code in first..=last {
                        let index =
                            u16_at(bytes, data + 2 * (code - first) as usize).ok_or_else(early)?;
                        if index != 0xFFFF {
                            glyphs.insert(code, index);
                        }
                    }
                }
                2 => {
                    let count = usize::from(u16_at(bytes, data).ok_or_else(early)?);
                    for k in 0..count {
                        let code = u16_at(bytes, data + 2 + 4 * k).ok_or_else(early)?;
                        let index = u16_at(bytes, data + 4 + 4 * k).ok_or_else(early)?;
                        glyphs.insert(u32::from(code), index);
                    }
                }
                other => {
                    return Err(TextError::format(what, format!("CMAP method {other}")));
                }
            }
            cmap = u32_at(bytes, cmap + 8).ok_or_else(early)? as usize;
        }
        Ok(FontWidths {
            line_feed,
            fallback,
            default_advance,
            advances,
            glyphs,
        })
    }

    /// The advance of `c`, in pixels; a character the font lacks is drawn as its fallback glyph.
    pub fn advance(&self, c: char) -> u32 {
        let index = self
            .glyphs
            .get(&u32::from(c))
            .copied()
            .unwrap_or(self.fallback);
        u32::from(
            self.advances
                .get(&index)
                .copied()
                .unwrap_or(self.default_advance),
        )
    }

    /// The widest advance of the font.
    pub fn widest(&self) -> u32 {
        u32::from(
            self.advances
                .values()
                .copied()
                .max()
                .unwrap_or(self.default_advance),
        )
    }

    /// How many characters the font maps.
    pub fn glyph_count(&self) -> usize {
        self.glyphs.len()
    }
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at.checked_add(2)?)
        .map(|x| u16::from_le_bytes([x[0], x[1]]))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at.checked_add(4)?)
        .map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::bcfnt_bytes;

    #[test]
    fn widths_come_from_cwdh_through_cmap() {
        let font = FontWidths::parse(&bcfnt_bytes(&[('?', 9), ('A', 13), ('i', 5)])).unwrap();
        assert_eq!(font.advance('A'), 13);
        assert_eq!(font.advance('i'), 5);
        assert_eq!(font.widest(), 13);
        assert_eq!(font.glyph_count(), 3);
        assert_eq!(font.line_feed, 24);
    }

    #[test]
    fn unknown_char_uses_the_fallback() {
        let font = FontWidths::parse(&bcfnt_bytes(&[('?', 9), ('A', 13)])).unwrap();
        assert_eq!(font.advance('Ж'), 9);
    }

    #[test]
    fn a_looping_block_chain_ends() {
        let mut bytes = bcfnt_bytes(&[('?', 9), ('A', 13)]);
        // point the CWDH block's next link at itself
        let cwdh = u32::from_le_bytes(bytes[0x14 + 20..0x14 + 24].try_into().unwrap()) as usize;
        let own = (cwdh as u32).to_le_bytes();
        bytes[cwdh + 4..cwdh + 8].copy_from_slice(&own);
        let start = std::time::Instant::now();
        let font = FontWidths::parse(&bytes).unwrap();
        assert_eq!(font.advance('A'), 13);
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
    }

    #[test]
    fn broken_fonts_are_errors() {
        let bytes = bcfnt_bytes(&[('?', 9), ('A', 13)]);
        assert!(FontWidths::parse(b"CFNX").is_err());
        for len in 0..bytes.len() {
            let _ = FontWidths::parse(&bytes[..len]);
        }
    }
}
