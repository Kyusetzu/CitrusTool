//! Game Freak text (Pokémon Gen 6/7): one section of lines, each line XOR-encrypted with a rolling
//! key (survey `docs/research/2026-11-29-bch-gftext-p2-survey.md`, §3).
//!
//! Layout: u16 section count (1), u16 line count, u32 section length, u32 initial key (0), u32
//! section offset (0x10); at 0x10 the section: u32 length, then per line {u32 offset from the
//! section start, u16 length in UTF-16 units, u16 extra field}, then the line data in table order,
//! each line padded to 4 bytes. The file ends exactly at 0x10 + section length.
//!
//! The key starts at 0x7C89 for line 0, gains 0x2983 per line, and rotates left by 3 after each
//! word. A command is 0x0010, n (the words that follow, the code included), the code, then n−1
//! parameters; a line ends at 0x0000 or, in a few files, at the end of its last command.
//!
//! An unchanged line keeps its stored bytes (its stated length with the zero words after the
//! terminator, and its pad bytes, which some files leave non-zero); a changed line is written as
//! its tokens, a terminator and zero pad. Every line keeps its extra field.

use crate::TextError;
use crate::lms::{Message, Token};

/// The private-use characters, which show as `{pua:XXXX}`.
pub const PUA: std::ops::RangeInclusive<u16> = 0xE000..=0xF8FF;

const WHAT: &str = "Game Freak text";
const HEADER: usize = 0x10;
const KEY: u16 = 0x7C89;
const KEY_STEP: u16 = 0x2983;
const COMMAND: u16 = 0x0010;

/// A Game Freak text file: its lines as messages, and each line's extra field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GfFile {
    pub messages: Vec<Message>,
    pub extras: Vec<u16>,
    /// Each line's stated length in words, as read (kept while the line is unchanged).
    pub(crate) stated: Vec<usize>,
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at.checked_add(2)?)
        .map(|x| u16::from_le_bytes([x[0], x[1]]))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at.checked_add(4)?)
        .map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]))
}

/// The key of line `index`'s first word.
fn line_key(index: usize) -> u16 {
    KEY.wrapping_add(KEY_STEP.wrapping_mul(index as u16))
}

/// XORs `words` (in place) with line `index`'s key stream.
pub(crate) fn crypt(words: &mut [u16], index: usize) {
    let mut key = line_key(index);
    for w in words {
        *w ^= key;
        key = key.rotate_left(3);
    }
}

/// The header fields every Game Freak text file has: (line count, section length), when the
/// first 0x14 bytes and the size agree with them.
fn header(head: &[u8], size: u64) -> Option<(usize, usize)> {
    let sections = u16_at(head, 0)?;
    let lines = usize::from(u16_at(head, 2)?);
    let length = u32_at(head, 4)?;
    let ok = sections == 1
        && u32_at(head, 8)? == 0
        && u32_at(head, 0x0C)? == HEADER as u32
        && u32_at(head, 0x10)? == length
        && size == HEADER as u64 + u64::from(length)
        && u64::from(length) >= 4 + 8 * lines as u64;
    ok.then_some((lines, length as usize))
}

/// Whether a file of `size` bytes starting with `head` (at least its first 0x14 bytes) looks like
/// Game Freak text by its header and size: the cheap check for listing.
pub fn head_says_gf(head: &[u8], size: u64) -> bool {
    header(head, size).is_some()
}

/// Whether `bytes` is Game Freak text by the full strict check.
pub fn is_gf_text(bytes: &[u8]) -> bool {
    GfFile::parse(bytes).is_ok()
}

/// One table entry: (offset in the section, length in words, extra field).
fn entry(section: &[u8], i: usize) -> Option<(usize, usize, u16)> {
    let at = 4 + 8 * i;
    Some((
        u32_at(section, at)? as usize,
        usize::from(u16_at(section, at + 4)?),
        u16_at(section, at + 6)?,
    ))
}

/// The tokens of one decrypted line.
fn tokens_of(words: &[u16]) -> Result<Vec<Token>, TextError> {
    let mut tokens = Vec::new();
    let mut text: Vec<u16> = Vec::new();
    let flush = |text: &mut Vec<u16>, tokens: &mut Vec<Token>| -> Result<(), TextError> {
        if !text.is_empty() {
            let s = String::from_utf16(text)
                .map_err(|_| TextError::format(WHAT, "a line holds a lone surrogate"))?;
            tokens.push(Token::Text(s));
            text.clear();
        }
        Ok(())
    };
    let mut i = 0;
    while i < words.len() {
        let w = words[i];
        match w {
            0 => break,
            COMMAND => {
                let n = usize::from(
                    *words
                        .get(i + 1)
                        .ok_or_else(|| TextError::format(WHAT, "a command ends early"))?,
                );
                let body = words
                    .get(i + 2..i + 2 + n)
                    .filter(|b| !b.is_empty())
                    .ok_or_else(|| TextError::format(WHAT, "a command runs past its line"))?;
                flush(&mut text, &mut tokens)?;
                tokens.push(Token::Gf {
                    code: body[0],
                    params: body[1..].to_vec(),
                });
                i += 2 + n;
            }
            w if PUA.contains(&w) => {
                flush(&mut text, &mut tokens)?;
                tokens.push(Token::Pua(w));
                i += 1;
            }
            w => {
                text.push(w);
                i += 1;
            }
        }
    }
    flush(&mut text, &mut tokens)?;
    Ok(tokens)
}

/// The words of `tokens` with a terminator. Text in the private-use range is written as is.
pub fn words_of(tokens: &[Token]) -> Result<Vec<u16>, TextError> {
    let mut out = Vec::new();
    for t in tokens {
        match t {
            Token::Text(s) => {
                // NUL ends a line and U+0010 starts a command: neither reads back as text
                if let Some(c) = s.chars().find(|c| matches!(c, '\u{0}' | '\u{10}')) {
                    return Err(TextError::format(
                        WHAT,
                        format!("U+{:04X} has no place in the text of a line", c as u32),
                    ));
                }
                out.extend(s.encode_utf16())
            }
            Token::Pua(u) => out.push(*u),
            Token::Gf { code, params } => {
                let n = u16::try_from(params.len() + 1)
                    .map_err(|_| TextError::format(WHAT, "a command has too many parameters"))?;
                out.extend([COMMAND, n, *code]);
                out.extend_from_slice(params);
            }
            Token::Tag { .. } | Token::End { .. } => {
                return Err(TextError::format(
                    WHAT,
                    "an MSBT tag has no place in Game Freak text",
                ));
            }
        }
    }
    out.push(0);
    Ok(out)
}

impl GfFile {
    /// Reads a Game Freak text file; the full strict check.
    pub fn parse(bytes: &[u8]) -> Result<GfFile, TextError> {
        let (lines, length) = header(bytes, bytes.len() as u64)
            .ok_or_else(|| TextError::format(WHAT, "the header or the size does not match"))?;
        let section = &bytes[HEADER..];
        let table_end = 4 + 8 * lines;
        let mut messages = Vec::with_capacity(lines);
        let mut extras = Vec::with_capacity(lines);
        let mut stated = Vec::with_capacity(lines);
        // each line starts where the one before it ends, so no byte is read twice or skipped
        let mut next = table_end;
        for i in 0..lines {
            let outside = || TextError::format(WHAT, format!("line {i} lies outside the section"));
            let (offset, words, extra) = entry(section, i).ok_or_else(outside)?;
            let end = offset
                .checked_add(2 * words)
                .filter(|&e| offset == next && e <= length)
                .ok_or_else(outside)?;
            // the pad up to the next 4 bytes belongs to the line
            let stored = (end.next_multiple_of(4)).min(length);
            next = stored;
            let raw = &section[offset..stored];
            let mut plain: Vec<u16> = section[offset..end]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            crypt(&mut plain, i);
            let tokens = tokens_of(&plain).map_err(|e| match e {
                TextError::Format { why, .. } => {
                    TextError::format(WHAT, format!("line {i}: {why}"))
                }
                e => e,
            })?;
            messages.push(Message::read_as(tokens, raw.to_vec()));
            extras.push(extra);
            stated.push(words);
        }
        if next != length {
            return Err(TextError::format(WHAT, "the lines do not end the section"));
        }
        Ok(GfFile {
            messages,
            extras,
            stated,
        })
    }

    /// Line `i`'s stated length in words, as read.
    pub fn stated_len(&self, i: usize) -> usize {
        self.stated[i]
    }

    /// The file's bytes: lines in table order, an unchanged line as it was stored.
    pub fn to_bytes(&self) -> Result<Vec<u8>, TextError> {
        let lines = self.messages.len();
        if lines != self.extras.len() || lines != self.stated.len() || lines > usize::from(u16::MAX)
        {
            return Err(TextError::format(WHAT, "the line count is fixed"));
        }
        let mut table = Vec::with_capacity(8 * lines);
        let mut data = Vec::new();
        let start = 4 + 8 * lines;
        for (i, (message, extra)) in self.messages.iter().zip(&self.extras).enumerate() {
            let offset = start + data.len();
            let (stored, words) = match message.raw_bytes() {
                Some(raw) => (raw.to_vec(), None),
                None => {
                    let mut words = words_of(message.tokens())?;
                    let count = words.len();
                    crypt(&mut words, i);
                    let mut b: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
                    b.resize(b.len().next_multiple_of(4), 0);
                    (b, Some(count))
                }
            };
            // an unchanged line keeps its stated length: its stored bytes less the pad
            let words = match words {
                Some(w) => w,
                None => self.stated[i],
            };
            let words = u16::try_from(words)
                .map_err(|_| TextError::format(WHAT, format!("line {i} is too long")))?;
            let offset = u32::try_from(offset)
                .map_err(|_| TextError::format(WHAT, "the file is too large"))?;
            table.extend_from_slice(&offset.to_le_bytes());
            table.extend_from_slice(&words.to_le_bytes());
            table.extend_from_slice(&extra.to_le_bytes());
            data.extend_from_slice(&stored);
        }
        let length = u32::try_from(start + data.len())
            .map_err(|_| TextError::format(WHAT, "the file is too large"))?;
        let mut out = Vec::with_capacity(HEADER + length as usize);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&(lines as u16).to_le_bytes());
        out.extend_from_slice(&length.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(HEADER as u32).to_le_bytes());
        out.extend_from_slice(&length.to_le_bytes());
        out.extend_from_slice(&table);
        out.extend_from_slice(&data);
        Ok(out)
    }
}

#[cfg(test)]
#[path = "gftext_tests.rs"]
pub(crate) mod tests;
