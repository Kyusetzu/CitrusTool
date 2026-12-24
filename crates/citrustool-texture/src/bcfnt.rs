//! BCFNT: glyph sheets, widths and the character map. `FontWidths` reads only the last two, for
//! measuring text; `Font` adds the sheets, for drawing. A BCFNA is the same font packed sheet by
//! sheet, so that a game can load a part of it: [`plain`] makes a BCFNT of it, for reading.

use crate::TextureError;
use crate::layout::{u8_at, u16_at, u32_at};
use crate::pica::{self, Format, Rgba};
use std::collections::{HashMap, HashSet};

const WHAT: &str = "BCFNT";
/// How many characters the blocks of a map may ask for in all, those asked twice counted twice: far
/// above any font's, with thousands of new characters in blocks of their own.
const MAX_MAPPED: usize = 0x40_0000;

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

/// The largest BCFNA as a BCFNT.
const MAX_PLAIN: usize = 64 * 1024 * 1024;
/// The bit of a sheet format that says the sheets are packed.
const PACKED: u16 = 0x8000;
/// Where a BCFNT's sheets start.
const SHEET_ALIGN: usize = 128;

/// Whether `b` is a BCFNA, by its magic.
pub fn is_archive(b: &[u8]) -> bool {
    b.starts_with(b"CFNA")
}

/// The BCFNA `b` as a BCFNT with the same sheets, widths and characters. What the archive says of
/// its parts (which sheets and blocks each named set of characters needs) is left out.
pub fn plain(b: &[u8]) -> Result<Vec<u8>, TextureError> {
    let bad = |why: &str| TextureError::format("BCFNA", why);
    if !is_archive(b) || b.get(4..6) != Some([0xFF, 0xFE].as_slice()) {
        return Err(bad("no CFNA header"));
    }
    let b = b
        .get(..u32_at(b, 12)? as usize)
        .ok_or_else(|| bad("it is cut off"))?;
    let magic = |at: usize, name: &[u8]| b.get(at..at.saturating_add(4)) == Some(name);
    let glgr = usize::from(u16_at(b, 6)?);
    if !magic(glgr, b"GLGR") {
        return Err(bad("no GLGR block"));
    }
    let finf = glgr.saturating_add(u32_at(b, glgr + 4)? as usize);
    let tglp = finf.saturating_add(0x20);
    if !magic(finf, b"FINF")
        || !magic(tglp, b"TGLP")
        || u32_at(b, finf + 0x10)? as usize != tglp + 8
    {
        return Err(bad("no FINF and TGLP blocks behind GLGR"));
    }
    // the sheets, and what follows their block
    let rest = tglp.saturating_add(u32_at(b, tglp + 4)? as usize);
    let tail = b
        .get(rest..)
        .ok_or_else(|| bad("TGLP is longer than the file"))?;
    let size = u32_at(b, tglp + 0xC)? as usize;
    let count = usize::from(u16_at(b, tglp + 0x10)?);
    let format = u16_at(b, tglp + 0x12)?;
    if format & PACKED == 0 {
        return Err(bad("its sheets are not packed"));
    }
    const HEAD: usize = 0x14;
    let sheets = (HEAD + 0x40).next_multiple_of(SHEET_ALIGN);
    let end = size
        .checked_mul(count)
        .and_then(|n| n.checked_add(sheets))
        .filter(|n| n.saturating_add(tail.len()) <= MAX_PLAIN)
        .ok_or_else(|| bad("its sheets take more than 64 MiB"))?;
    let mut out = b"CFNT\xff\xfe".to_vec();
    out.extend((HEAD as u16).to_le_bytes());
    out.extend_from_slice(&b[8..12]);
    out.extend(0u32.to_le_bytes());
    // GLGR goes
    out.extend(u32_at(b, 0x10)?.saturating_sub(1).to_le_bytes());
    let head = b
        .get(finf..finf.saturating_add(0x40))
        .ok_or_else(|| bad("it ends in its TGLP block"))?;
    out.extend_from_slice(head);
    out.resize(sheets, 0);
    let mut at = u32_at(b, tglp + 0x1C)? as usize;
    for _ in 0..count {
        let len = u32_at(b, at)? as usize;
        let packed = at.saturating_add(4)..at.saturating_add(4).saturating_add(len);
        at = packed.end;
        let packed = b
            .get(packed)
            .filter(|_| at <= rest)
            .ok_or_else(|| bad("a sheet is outside its block"))?;
        out.extend(huffman(packed, size)?);
    }
    debug_assert_eq!(out.len(), end);
    out.extend_from_slice(tail);
    // where the blocks lie now
    let moved = |link: usize| -> Result<usize, TextureError> {
        match link {
            0 => Ok(0),
            l if l >= rest + 8 => Ok(l - rest + end),
            _ => Err(bad("a block link points into its sheets")),
        }
    };
    let (new_finf, new_tglp) = (HEAD, HEAD + 0x20);
    put_u32(&mut out, 12, end + tail.len())?;
    put_u32(&mut out, new_finf + 0x10, new_tglp + 8)?;
    put_u32(&mut out, new_tglp + 4, end - new_tglp)?;
    out[new_tglp + 0x12..new_tglp + 0x14].copy_from_slice(&(format & !PACKED).to_le_bytes());
    put_u32(&mut out, new_tglp + 0x1C, sheets)?;
    for (head, next_at) in [(finf + 0x14, 4), (finf + 0x18, 8)] {
        let (mut from, mut to) = (head, head - finf + new_finf);
        let mut seen = HashSet::new();
        loop {
            let block = u32_at(b, from)? as usize;
            let new = moved(block)?;
            put_u32(&mut out, to, new)?;
            if block == 0 || !seen.insert(block) {
                break;
            }
            (from, to) = (block + next_at, new + next_at);
        }
    }
    Ok(out)
}

/// The `len` bytes in the Huffman stream `b` of 8-bit symbols: a word with 0x28 and the length,
/// the tree with its size in front, then the codes in words, the highest bit first.
fn huffman(b: &[u8], len: usize) -> Result<Vec<u8>, TextureError> {
    let bad = |why: &str| TextureError::format("BCFNA", why);
    let head = u32_at(b, 0)?;
    if head & 0xFF != 0x28 || head as usize >> 8 != len {
        return Err(bad("a sheet's packed data does not give a sheet"));
    }
    let tree_len = (usize::from(u8_at(b, 4)?) + 1) * 2;
    let tree = b
        .get(4..4 + tree_len)
        .ok_or_else(|| bad("a sheet's tree is cut off"))?;
    let mut words = b[4 + tree_len..].chunks_exact(4);
    // a symbol takes a bit or more
    if len > words.len() * 32 {
        return Err(bad("a sheet's packed data is cut off"));
    }
    let mut out = Vec::with_capacity(len);
    let mut node = 1;
    'words: while out.len() < len {
        let word = words
            .next()
            .ok_or_else(|| bad("a sheet's packed data is cut off"))?;
        let word = u32::from_le_bytes([word[0], word[1], word[2], word[3]]);
        for bit in (0..32).rev() {
            let right = usize::from(word >> bit & 1 == 1);
            let v = tree[node];
            // always further on in the tree, so this ends
            let next = (node & !1) + (usize::from(v & 0x3F) + 1) * 2 + right;
            let byte = *tree
                .get(next)
                .ok_or_else(|| bad("a sheet's tree points outside itself"))?;
            if v & (0x80 >> right) == 0 {
                node = next;
                continue;
            }
            out.push(byte);
            node = 1;
            if out.len() == len {
                break 'words;
            }
        }
    }
    Ok(out)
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
        // the game takes the first block whose range covers a character and asks no other, so
        // what a later block says of it does not count
        let mut covered = vec![false; 0x1_0000];
        // each block can ask for a whole range
        let mut mapped = 0;
        while cmap != 0 && seen.insert(cmap) && mapped < MAX_MAPPED {
            let (start, end) = (u16_at(b, cmap)?, u16_at(b, cmap + 2)?);
            let body = cmap + 0xC;
            let mut add = |c: u16, g: u16| {
                if (start..=end).contains(&c) && !covered[usize::from(c)] {
                    map.insert(c, g);
                }
            };
            match u16_at(b, cmap + 4)? {
                0 => {
                    let first = u16_at(b, body)?;
                    for c in start..=end {
                        add(c, first.wrapping_add(c - start));
                    }
                }
                1 => {
                    for c in start..=end {
                        let g = u16_at(b, body + 2 * usize::from(c - start))?;
                        if g != 0xFFFF {
                            add(c, g);
                        }
                    }
                }
                2 => {
                    let n = usize::from(u16_at(b, body)?);
                    mapped += n;
                    for i in 0..n {
                        let p = body + 2 + 4 * i;
                        add(u16_at(b, p)?, u16_at(b, p + 2)?);
                    }
                }
                other => {
                    return Err(TextureError::format(WHAT, format!("CMAP method {other}")));
                }
            }
            if start <= end {
                covered[usize::from(start)..=usize::from(end)].fill(true);
                mapped += usize::from(end - start) + 1;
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

    /// Whether the font has a glyph of its own for `c`.
    pub fn has(&self, c: char) -> bool {
        u16::try_from(u32::from(c)).is_ok_and(|u| self.map.contains_key(&u))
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

/// Where a font's sheets lie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sheets {
    pub format: Format,
    pub offset: usize,
    pub size: usize,
    pub count: usize,
    pub width: usize,
    pub height: usize,
    pub columns: usize,
    pub rows: usize,
    pub cell_width: usize,
    pub cell_height: usize,
    tglp: usize,
}

/// The sheets' places, without reading them.
pub fn sheets(b: &[u8]) -> Result<Sheets, TextureError> {
    FontWidths::parse(b)?;
    let finf = usize::from(u16_at(b, 6)?);
    let tglp = (u32_at(b, finf + 0x10)? as usize).saturating_sub(8);
    if b.get(tglp..tglp.saturating_add(4)) != Some(b"TGLP".as_slice()) {
        return Err(bad("no TGLP block"));
    }
    let format = Format::from_pica(u32::from(u16_at(b, tglp + 0x12)? & 0x7FFF))
        .ok_or_else(|| bad("an unknown sheet format"))?;
    let out = Sheets {
        format,
        offset: u32_at(b, tglp + 0x1C)? as usize,
        size: u32_at(b, tglp + 0xC)? as usize,
        count: usize::from(u16_at(b, tglp + 0x10)?),
        width: usize::from(u16_at(b, tglp + 0x18)?),
        height: usize::from(u16_at(b, tglp + 0x1A)?),
        columns: usize::from(u16_at(b, tglp + 0x14)?),
        rows: usize::from(u16_at(b, tglp + 0x16)?),
        cell_width: usize::from(u8_at(b, tglp + 8)?),
        cell_height: usize::from(u8_at(b, tglp + 9)?),
        tglp,
    };
    let end = out
        .size
        .checked_mul(out.count)
        .and_then(|n| n.checked_add(out.offset));
    if end.is_none_or(|e| e > b.len()) || out.columns == 0 || out.rows == 0 {
        return Err(bad("sheets outside the file"));
    }
    Ok(out)
}

/// One sheet's image.
pub fn sheet_image(b: &[u8], index: usize) -> Result<Rgba, TextureError> {
    let s = sheets(b)?;
    if index >= s.count {
        return Err(bad("no such sheet"));
    }
    let at = s.offset + index * s.size;
    pica::decode(s.format, &b[at..at + s.size], s.width, s.height)
}

/// The font with one sheet replaced; it must have the sheet's size.
pub fn set_sheet(b: &mut [u8], index: usize, image: &Rgba) -> Result<(), TextureError> {
    let s = sheets(b)?;
    if index >= s.count {
        return Err(bad("no such sheet"));
    }
    if (image.width, image.height) != (s.width, s.height) {
        return Err(TextureError::format(
            WHAT,
            format!(
                "a sheet is {}×{}, the picture {}×{}",
                s.width, s.height, image.width, image.height
            ),
        ));
    }
    let data = pica::encode(s.format, image)?;
    if data.len() != s.size {
        return Err(bad("a sheet's bytes do not fit its stated size"));
    }
    let at = s.offset + index * s.size;
    b[at..at + data.len()].copy_from_slice(&data);
    Ok(())
}

/// The characters a font maps, in order: (character, glyph, widths).
pub fn characters(b: &[u8]) -> Result<Vec<(u16, u16, Widths)>, TextureError> {
    let m = FontWidths::parse(b)?;
    let mut out: Vec<_> = m.map.iter().map(|(&c, &g)| (c, g, m.widths(g))).collect();
    out.sort_unstable_by_key(|e| e.0);
    Ok(out)
}

/// The font with a glyph's widths changed, in place. A glyph without an entry is refused.
pub fn set_widths(b: &mut [u8], glyph: u16, widths: Widths) -> Result<(), TextureError> {
    let finf = usize::from(u16_at(b, 6)?);
    let mut cwdh = u32_at(b, finf + 0x14)? as usize;
    let mut seen = HashSet::new();
    let mut found = None;
    // the last block that holds it wins, as when reading
    while cwdh != 0 && seen.insert(cwdh) {
        let (start, end) = (u16_at(b, cwdh)?, u16_at(b, cwdh + 2)?);
        if (start..=end).contains(&glyph) {
            found = Some(cwdh + 8 + 3 * usize::from(glyph - start));
        }
        cwdh = u32_at(b, cwdh + 4)? as usize;
    }
    let at = found.ok_or_else(|| bad("this glyph has no widths of its own"))?;
    b.get_mut(at..at + 3)
        .ok_or_else(|| bad("the widths are outside the file"))?
        .copy_from_slice(&[widths.left as u8, widths.glyph, widths.advance]);
    Ok(())
}

fn put_u32(b: &mut [u8], at: usize, v: usize) -> Result<(), TextureError> {
    let v = u32::try_from(v).map_err(|_| bad("a font too large"))?;
    b.get_mut(at..at + 4)
        .ok_or_else(|| bad("a link outside the file"))?
        .copy_from_slice(&v.to_le_bytes());
    Ok(())
}

/// The place of the last block's link in a chain starting at `link`.
fn last_link(b: &[u8], mut link: usize, next_at: usize) -> Result<usize, TextureError> {
    let mut seen = HashSet::new();
    loop {
        let block = u32_at(b, link)? as usize;
        if block == 0 || !seen.insert(block) {
            return Ok(link);
        }
        link = block + next_at;
    }
}

/// Moves what lies behind the sheets on by one sheet, and its links with it.
fn add_sheet(b: &[u8], s: &Sheets) -> Result<Vec<u8>, TextureError> {
    let end = s.offset + s.count * s.size;
    let count = u16::try_from(s.count + 1).map_err(|_| bad("too many sheets"))?;
    let mut out = Vec::with_capacity(b.len() + s.size);
    out.extend_from_slice(&b[..end]);
    out.resize(end + s.size, 0);
    out.extend_from_slice(&b[end..]);
    out[s.tglp + 0x10..s.tglp + 0x12].copy_from_slice(&count.to_le_bytes());
    let finf = usize::from(u16_at(b, 6)?);
    for (head, next_at) in [(finf + 0x14, 4), (finf + 0x18, 8)] {
        let mut link = head;
        let mut seen = HashSet::new();
        loop {
            let block = u32_at(&out, link)? as usize;
            if block == 0 || !seen.insert(block) {
                break;
            }
            if block > end {
                put_u32(&mut out, link, block + s.size)?;
                link = block + s.size + next_at;
            } else {
                link = block + next_at;
            }
        }
    }
    Ok(out)
}

/// The font with a new character: its picture (a cell's size) in the next free cell, on a new sheet
/// when there is none, and a block each for its widths and its code at the end of the file. The code's
/// block is linked before the others: fonts end their chain with a block that covers every code, and
/// the game asks none behind it.
pub fn add_character(
    b: &[u8],
    code: u16,
    cell: &Rgba,
    widths: Widths,
) -> Result<Vec<u8>, TextureError> {
    let metrics = FontWidths::parse(b)?;
    if metrics.map.contains_key(&code) {
        return Err(bad(
            "the font has this character: change its picture and widths instead",
        ));
    }
    let mut s = sheets(b)?;
    if (cell.width, cell.height) != (s.cell_width, s.cell_height) {
        return Err(TextureError::format(
            WHAT,
            format!(
                "a cell is {}×{}, the picture {}×{}",
                s.cell_width, s.cell_height, cell.width, cell.height
            ),
        ));
    }
    let glyphs = metrics.widths.keys().chain(metrics.map.values());
    let next = glyphs.copied().max().map_or(0, |g| usize::from(g) + 1);
    let glyph = u16::try_from(next).map_err(|_| bad("too many glyphs"))?;
    let per_sheet = s.columns * s.rows;
    let mut out = b.to_vec();
    if next > per_sheet * s.count {
        return Err(bad("glyphs numbered beyond the sheets there are"));
    }
    if next == per_sheet * s.count {
        out = add_sheet(&out, &s)?;
        s.count += 1;
    }
    let (index, place) = (next / per_sheet, next % per_sheet);
    let (x0, y0) = (
        (place % s.columns) * (s.cell_width + 1) + 1,
        (place / s.columns) * (s.cell_height + 1) + 1,
    );
    if x0 + s.cell_width > s.width || y0 + s.cell_height > s.height {
        return Err(bad("the cells do not fit their sheet"));
    }
    let mut image = sheet_image(&out, index)?;
    for y in 0..s.cell_height {
        for x in 0..s.cell_width {
            image.pixels[(y0 + y) * s.width + x0 + x] = cell.get(x, y);
        }
    }
    set_sheet(&mut out, index, &image)?;
    let finf = usize::from(u16_at(&out, 6)?);
    // the widths
    out.resize(out.len().next_multiple_of(4), 0);
    let link = last_link(&out, finf + 0x14, 4)?;
    let block = out.len();
    put_u32(&mut out, link, block + 8)?;
    out.extend_from_slice(b"CWDH");
    out.extend_from_slice(&20u32.to_le_bytes());
    out.extend_from_slice(&glyph.to_le_bytes());
    out.extend_from_slice(&glyph.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&[widths.left as u8, widths.glyph, widths.advance, 0]);
    // the code, before the blocks there are
    let first = u32_at(&out, finf + 0x18)?;
    let block = out.len();
    put_u32(&mut out, finf + 0x18, block + 8)?;
    out.extend_from_slice(b"CMAP");
    out.extend_from_slice(&24u32.to_le_bytes());
    out.extend_from_slice(&code.to_le_bytes());
    out.extend_from_slice(&code.to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&first.to_le_bytes());
    out.extend_from_slice(&glyph.to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    let total = out.len();
    put_u32(&mut out, 0xC, total)?;
    let blocks = u32_at(&out, 0x10)? as usize + 2;
    put_u32(&mut out, 0x10, blocks)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{archive_font_bytes, font_bytes, font_bytes_of, huffman_bytes};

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
    fn has_tells_mapped_characters() {
        let f = read(&font_bytes(0x41)).unwrap().metrics;
        assert!(f.has('B'));
        assert!(!f.has('\u{7000}'));
        assert!(!f.has('\u{1F600}'), "beyond 16 bits");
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

    #[test]
    fn a_sheet_goes_and_comes_back() {
        let mut b = font_bytes(0x41);
        let before = sheet_image(&b, 0).unwrap();
        let mut image = before.clone();
        image.pixels[3] = [255, 255, 255, 0];
        set_sheet(&mut b, 0, &image).unwrap();
        assert_ne!(sheet_image(&b, 0).unwrap(), before);
        assert!(sheet_image(&b, 1).is_err());
        assert!(set_sheet(&mut b, 0, &Rgba::new(8, 8)).is_err());
        assert_eq!(b.len(), font_bytes(0x41).len());
    }

    #[test]
    fn widths_change_in_place() {
        let mut b = font_bytes(0x41);
        let w = Widths {
            left: -1,
            glyph: 5,
            advance: 6,
        };
        set_widths(&mut b, 2, w).unwrap();
        assert_eq!(FontWidths::parse(&b).unwrap().widths(2), w);
        assert_eq!(FontWidths::parse(&b).unwrap().advance('C'), 6);
        assert_eq!(FontWidths::parse(&b).unwrap().advance('A'), 8);
        assert!(set_widths(&mut b, 9, w).is_err());
    }

    #[test]
    fn characters_list_in_order() {
        let list = characters(&font_bytes(0x41)).unwrap();
        assert_eq!(list.len(), 4);
        assert_eq!((list[1].0, list[1].1), (0x42, 1));
    }

    fn cell() -> Rgba {
        let mut c = Rgba::new(7, 7);
        c.pixels.fill([255, 255, 255, 0]);
        c.pixels[10] = [255, 255, 255, 255];
        c
    }

    const NEW: Widths = Widths {
        left: 1,
        glyph: 6,
        advance: 9,
    };

    #[test]
    fn a_new_character_goes_to_a_free_cell() {
        let b = font_bytes_of(0x41, 3);
        let out = add_character(&b, 0x3042, &cell(), NEW).unwrap();
        assert_eq!(sheets(&out).unwrap().count, 1, "a cell was free");
        let f = read(&out).unwrap();
        assert_eq!(f.glyph(0x3042), 3);
        assert_eq!(f.widths(3), NEW);
        let (sheet, x, y) = f.cell(3).unwrap();
        assert_eq!(sheet.get(x + 3, y + 1)[3], 255);
        assert_eq!(sheet.get(x, y)[3], 0);
        // what was there stays
        assert_eq!(f.glyph(0x41), 0);
        assert_eq!(f.widths(1).advance, 8);
        assert_eq!(u32_at(&out, 0xC).unwrap() as usize, out.len());
        assert_eq!(u32_at(&out, 0x10).unwrap(), 6);
    }

    /// `b` with one more map block behind the others, as retail fonts have it: a sorted list of
    /// (code, glyph) that covers every code.
    fn with_list(b: &[u8], pairs: &[(u16, u16)]) -> Vec<u8> {
        let mut out = b.to_vec();
        out.resize(out.len().next_multiple_of(4), 0);
        let finf = usize::from(u16_at(&out, 6).unwrap());
        let mut link = finf + 0x18;
        while u32_at(&out, link).unwrap() != 0 {
            link = u32_at(&out, link).unwrap() as usize + 8;
        }
        let block = out.len();
        put_u32(&mut out, link, block + 8).unwrap();
        out.extend(b"CMAP");
        out.extend(((0x16 + 4 * pairs.len()) as u32).to_le_bytes());
        for v in [0, 0xFFFF, 2, 0, 0, 0, pairs.len() as u16] {
            out.extend(v.to_le_bytes());
        }
        for (code, glyph) in pairs {
            out.extend(code.to_le_bytes());
            out.extend(glyph.to_le_bytes());
        }
        let total = out.len();
        put_u32(&mut out, 0xC, total).unwrap();
        out
    }

    /// The game asks the first block that covers a character and no other.
    #[test]
    fn a_character_is_looked_up_in_the_first_block_that_covers_it() {
        let b = with_list(&font_bytes_of(0x41, 3), &[(0x42, 0), (0x50, 2)]);
        let f = read(&b).unwrap();
        assert_eq!(f.glyph(0x50), 2);
        assert_eq!(f.glyph(0x42), 1, "the first block has it");
        // a block behind the list is never asked
        let dead = with_list(&b, &[(0x60, 1)]);
        assert!(!read(&dead).unwrap().metrics.has('`'));
    }

    #[test]
    fn a_new_character_comes_before_a_block_that_covers_every_code() {
        let b = with_list(&font_bytes_of(0x41, 3), &[(0x50, 2)]);
        let out = add_character(&b, 0x3042, &cell(), NEW).unwrap();
        let f = read(&out).unwrap();
        assert_eq!(f.glyph(0x3042), 3);
        assert_eq!((f.glyph(0x41), f.glyph(0x50)), (0, 2), "the others stay");
        let more = add_character(&out, 0x3044, &cell(), NEW).unwrap();
        let f = read(&more).unwrap();
        assert_eq!((f.glyph(0x3042), f.glyph(0x3044), f.glyph(0x50)), (3, 4, 2));
    }

    /// Hundreds of new characters, each with a block of its own before the font's: the font's stay.
    #[test]
    fn many_new_characters_leave_the_fonts_own_readable() {
        let mut b = font_bytes(0x41);
        let own = FontWidths::parse(&b).unwrap().map;
        let finf = usize::from(u16_at(&b, 6).unwrap());
        for code in 0x3000..0x3000 + 600u16 {
            let first = u32_at(&b, finf + 0x18).unwrap();
            let block = b.len();
            put_u32(&mut b, finf + 0x18, block + 8).unwrap();
            b.extend_from_slice(b"CMAP");
            b.extend_from_slice(&24u32.to_le_bytes());
            for v in [code, code, 0, 0] {
                b.extend_from_slice(&v.to_le_bytes());
            }
            b.extend_from_slice(&first.to_le_bytes());
            b.extend_from_slice(&[1, 0, 0, 0]);
        }
        let map = FontWidths::parse(&b).unwrap().map;
        assert_eq!(map.len(), own.len() + 600);
        assert!(own.iter().all(|(c, g)| map.get(c) == Some(g)));
    }

    #[test]
    fn a_full_font_gets_a_new_sheet_and_keeps_its_links() {
        let b = font_bytes(0x41);
        let out = add_character(&b, 0x3042, &cell(), NEW).unwrap();
        let s = sheets(&out).unwrap();
        assert_eq!(s.count, 2);
        let f = read(&out).unwrap();
        assert_eq!(f.glyph(0x3042), 4);
        assert_eq!(f.widths(4), NEW);
        let (sheet, x, y) = f.cell(4).unwrap();
        assert_eq!(sheet.get(x + 3, y + 1)[3], 255);
        assert_eq!(f.glyph(0x44), 3, "the old blocks moved with their links");
        assert_eq!(f.widths(3).advance, 8);
        // and again, on what the first made
        let more = add_character(&out, 0x3044, &cell(), NEW).unwrap();
        let f = read(&more).unwrap();
        assert_eq!((f.glyph(0x3042), f.glyph(0x3044)), (4, 5));
        assert_eq!(f.metrics.glyph_count(), 6);
    }

    #[test]
    fn what_cannot_be_added_is_refused() {
        let b = font_bytes(0x41);
        assert!(
            add_character(&b, 0x41, &cell(), NEW).is_err(),
            "it is there"
        );
        assert!(add_character(&b, 0x50, &Rgba::new(8, 8), NEW).is_err());
    }

    #[test]
    fn damaged_fonts_do_not_panic_in_any_change() {
        let b = font_bytes(0x41);
        for at in 0..b.len() {
            for flip in [0xFF, 0x80] {
                let mut d = b.clone();
                d[at] ^= flip;
                let _ = sheet_image(&d, 0);
                let _ = add_character(&d, 0x3042, &cell(), NEW);
                let _ = set_widths(&mut d, 1, NEW);
            }
        }
    }

    #[test]
    fn a_sheet_smaller_than_its_size_says_is_refused() {
        let mut b = font_bytes(0x41);
        let s = sheets(&b).unwrap();
        b[s.tglp + 0xC..s.tglp + 0x10].copy_from_slice(&16u32.to_le_bytes());
        let image = Rgba::new(s.width, s.height);
        assert!(set_sheet(&mut b, 0, &image).is_err());
    }

    #[test]
    fn a_character_that_would_need_many_sheets_is_refused() {
        let mut b = font_bytes(0x41);
        let cwdh = b.windows(4).position(|w| w == b"CWDH").unwrap();
        // a glyph far beyond the sheets there are
        b[cwdh + 8..cwdh + 10].copy_from_slice(&60000u16.to_le_bytes());
        b[cwdh + 10..cwdh + 12].copy_from_slice(&60003u16.to_le_bytes());
        let start = std::time::Instant::now();
        assert!(add_character(&b, 0x3042, &cell(), NEW).is_err());
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
    }

    /// A font of two sheets with different pixels and a second block of widths and characters.
    fn two_sheets() -> Vec<u8> {
        let mut b = add_character(&font_bytes(0x41), 0x3042, &cell(), NEW).unwrap();
        let s = sheets(&b).unwrap();
        assert_eq!(s.count, 2);
        for (i, v) in b[s.offset..s.offset + 2 * s.size].iter_mut().enumerate() {
            *v = (i * i) as u8;
        }
        b
    }

    #[test]
    fn an_archive_font_reads_as_the_font_it_packs() {
        let font = two_sheets();
        let archive = archive_font_bytes(&font);
        assert!(is_archive(&archive) && !is_archive(&font));
        assert!(FontWidths::parse(&archive).is_err() && read(&archive).is_err());
        let plain = plain(&archive).unwrap();
        assert_eq!(read(&plain).unwrap(), read(&font).unwrap());
        assert_eq!(characters(&plain).unwrap(), characters(&font).unwrap());
        let s = sheets(&plain).unwrap();
        assert_eq!((s.offset % SHEET_ALIGN, s.count), (0, 2));
        assert_eq!(u32_at(&plain, 12).unwrap() as usize, plain.len());
        assert_eq!(u32_at(&plain, 0x10).unwrap(), u32_at(&font, 0x10).unwrap());
        // it is a font like any other: a character goes in
        assert!(add_character(&plain, 0x3044, &cell(), NEW).is_ok());
    }

    #[test]
    fn huffman_data_unpacks_and_damage_is_refused() {
        for data in [vec![7u8; 5], (0..=255).cycle().take(1000).collect()] {
            let b = huffman_bytes(&data);
            assert_eq!(huffman(&b, data.len()).unwrap(), data);
            assert!(huffman(&b, data.len() + 1).is_err());
            assert!(huffman(&b[..b.len() - 4], data.len()).is_err());
            // the head and the tree, then some of the codes
            for i in (0..b.len().min(520)).chain((520..b.len()).step_by(997)) {
                let mut d = b.clone();
                d[i] ^= 0x55;
                let _ = huffman(&d, data.len());
            }
        }
    }

    #[test]
    fn a_damaged_archive_font_is_an_error_not_a_panic() {
        let archive = archive_font_bytes(&two_sheets());
        for n in 0..archive.len() {
            assert!(plain(&archive[..n]).is_err(), "{n}");
        }
        for i in 0..archive.len() {
            for v in [0, 0xFF, archive[i] ^ 0x55] {
                let mut d = archive.clone();
                d[i] = v;
                let _ = plain(&d);
            }
        }
        // sheets of 4 GiB, and more of them than fit
        let tglp = 0x34 + 0x18;
        for (at, bytes) in [(tglp + 0xC, [0xFF; 4]), (tglp + 0xC, [0, 0, 1, 0])] {
            let mut d = archive.clone();
            d[at..at + 4].copy_from_slice(&bytes);
            d[tglp + 0x10..tglp + 0x12].copy_from_slice(&[0xFF, 0xFF]);
            assert!(plain(&d).is_err());
        }
    }
}
