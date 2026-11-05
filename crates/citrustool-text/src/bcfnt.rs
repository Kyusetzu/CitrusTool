//! Font widths for measuring text: the reader lives with the fonts, in CitrusTool-Texture.

pub use citrustool_texture::bcfnt::FontWidths;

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
