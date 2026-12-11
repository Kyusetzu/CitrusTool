//! LibMessageStudio message files: MSBT (one language) and UMSBT (several MSBTs behind an
//! offset table). Reading keeps every byte; writing rebuilds only what an edit changed.

use crate::TextError;

/// One piece of a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token {
    Text(String),
    Tag {
        group: u16,
        kind: u16,
        params: Vec<u8>,
    },
    End {
        group: u16,
        kind: u16,
    },
    /// A Game Freak command: its code and parameters (Game Freak text only).
    Gf {
        code: u16,
        params: Vec<u16>,
    },
    /// A private-use character, shown as `{pua:XXXX}` (Game Freak text only; an MSBT writes it as
    /// its character).
    Pua(u16),
}

/// How a file stores its characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf16,
    /// Encoding byte 0 with valid UTF-8 text.
    Utf8,
    /// Encoding byte 0 with bytes that are not UTF-8: one byte per character, as Animal Crossing:
    /// New Leaf's speech-recognition word lists are written.
    Latin1,
}

impl Encoding {
    /// Whether `text` can be stored in this encoding.
    pub fn can_encode(self, text: &str) -> bool {
        match self {
            Encoding::Utf16 | Encoding::Utf8 => true,
            Encoding::Latin1 => text.chars().all(|c| u32::from(c) <= 0xFF),
        }
    }

    /// The bytes of one character unit.
    fn unit(self) -> usize {
        match self {
            Encoding::Utf16 => 2,
            Encoding::Utf8 | Encoding::Latin1 => 1,
        }
    }
}

/// One message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    tokens: Vec<Token>,
    /// The bytes as read, until an edit changes the tokens.
    raw: Option<Vec<u8>>,
}

impl Message {
    pub fn tokens(&self) -> &[Token] {
        &self.tokens
    }

    /// Replaces the tokens; the same tokens again are no edit.
    pub fn set_tokens(&mut self, tokens: Vec<Token>) {
        if tokens != self.tokens {
            self.tokens = tokens;
            self.raw = None;
        }
    }

    /// A message read as `tokens` from the stored bytes `raw`, which it keeps until an edit.
    pub(crate) fn read_as(tokens: Vec<Token>, raw: Vec<u8>) -> Message {
        Message {
            tokens,
            raw: Some(raw),
        }
    }

    /// The stored bytes, while the message is unchanged.
    pub(crate) fn raw_bytes(&self) -> Option<&[u8]> {
        self.raw.as_deref()
    }

    /// Whether the message is written fresh rather than as it was read.
    pub fn is_edited(&self) -> bool {
        self.raw.is_none()
    }

    /// The text without tags; a known Game Freak private-use character as its glyph.
    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        for t in &self.tokens {
            match t {
                Token::Text(text) => out.push_str(text),
                Token::Pua(u) => out.extend(crate::gfcodes::glyph(*u)),
                _ => {}
            }
        }
        out
    }

    fn parse(raw: &[u8], encoding: Encoding) -> Result<Message, TextError> {
        let what = "message";
        let mut tokens = Vec::new();
        let mut units: Vec<u16> = Vec::new();
        let flush = |units: &mut Vec<u16>, tokens: &mut Vec<Token>| {
            if !units.is_empty() {
                tokens.push(Token::Text(decode(units, encoding)));
                units.clear();
            }
        };
        let step = encoding.unit();
        let mut i = 0;
        while i < raw.len() {
            let unit = if step == 2 {
                read_u16(raw, i).ok_or_else(|| TextError::format(what, "an odd byte at the end"))?
            } else {
                u16::from(raw[i])
            };
            i += step;
            match unit {
                0 => break,
                0x0E => {
                    let head = raw
                        .get(i..i + 6)
                        .ok_or_else(|| TextError::format(what, "a tag ends early"))?;
                    let group = u16::from_le_bytes([head[0], head[1]]);
                    let kind = u16::from_le_bytes([head[2], head[3]]);
                    let size = usize::from(u16::from_le_bytes([head[4], head[5]]));
                    let params = raw
                        .get(i + 6..i + 6 + size)
                        .ok_or_else(|| TextError::format(what, "tag parameters end early"))?;
                    flush(&mut units, &mut tokens);
                    tokens.push(Token::Tag {
                        group,
                        kind,
                        params: params.to_vec(),
                    });
                    i += 6 + size;
                }
                0x0F => {
                    let head = raw
                        .get(i..i + 4)
                        .ok_or_else(|| TextError::format(what, "a closing tag ends early"))?;
                    flush(&mut units, &mut tokens);
                    tokens.push(Token::End {
                        group: u16::from_le_bytes([head[0], head[1]]),
                        kind: u16::from_le_bytes([head[2], head[3]]),
                    });
                    i += 4;
                }
                unit => units.push(unit),
            }
        }
        flush(&mut units, &mut tokens);
        Ok(Message {
            tokens,
            raw: Some(raw.to_vec()),
        })
    }

    fn to_bytes(&self, encoding: Encoding) -> Vec<u8> {
        match &self.raw {
            Some(raw) => raw.clone(),
            None => encode(&self.tokens, encoding),
        }
    }
}

/// Whether the text of a message body (tags skipped) is valid UTF-8.
fn text_is_utf8(body: &[u8]) -> bool {
    match Message::parse(body, Encoding::Latin1) {
        Ok(message) => message.tokens.iter().all(|t| match t {
            Token::Text(text) => {
                let bytes: Vec<u8> = text.chars().map(|c| c as u32 as u8).collect();
                std::str::from_utf8(&bytes).is_ok()
            }
            _ => true,
        }),
        Err(_) => std::str::from_utf8(body).is_ok(),
    }
}

fn decode(units: &[u16], encoding: Encoding) -> String {
    match encoding {
        Encoding::Utf16 => String::from_utf16_lossy(units),
        Encoding::Utf8 => {
            let bytes: Vec<u8> = units.iter().map(|&u| u as u8).collect();
            String::from_utf8_lossy(&bytes).into_owned()
        }
        Encoding::Latin1 => units.iter().map(|&u| char::from(u as u8)).collect(),
    }
}

/// The TXT2 bytes of `tokens`, with the terminating NUL. A character `encoding` cannot hold is
/// written as '?' (callers check [`Encoding::can_encode`] first).
pub fn encode(tokens: &[Token], encoding: Encoding) -> Vec<u8> {
    let mut out = Vec::new();
    // control units are one character unit; the tag fields after them are always u16
    let unit = |v: u8, out: &mut Vec<u8>| match encoding {
        Encoding::Utf16 => out.extend_from_slice(&u16::from(v).to_le_bytes()),
        Encoding::Utf8 | Encoding::Latin1 => out.push(v),
    };
    let field = |v: u16, out: &mut Vec<u8>| out.extend_from_slice(&v.to_le_bytes());
    for token in tokens {
        match token {
            Token::Text(text) => match encoding {
                Encoding::Utf16 => text
                    .encode_utf16()
                    .for_each(|u| out.extend_from_slice(&u.to_le_bytes())),
                Encoding::Utf8 => out.extend_from_slice(text.as_bytes()),
                Encoding::Latin1 => out.extend(
                    text.chars()
                        .map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?')),
                ),
            },
            Token::Tag {
                group,
                kind,
                params,
            } => {
                unit(0x0E, &mut out);
                for v in [*group, *kind, params.len() as u16] {
                    field(v, &mut out);
                }
                out.extend_from_slice(params);
            }
            Token::End { group, kind } => {
                unit(0x0F, &mut out);
                field(*group, &mut out);
                field(*kind, &mut out);
            }
            Token::Pua(u) => {
                let c = char::from_u32(u32::from(*u)).unwrap_or('?');
                match encoding {
                    Encoding::Utf16 => out.extend_from_slice(&u.to_le_bytes()),
                    Encoding::Utf8 => out.extend_from_slice(c.to_string().as_bytes()),
                    Encoding::Latin1 => out.push(b'?'),
                }
            }
            // an MSBT has no place for it; a save refuses it first (`TextFile::foreign_token`)
            Token::Gf { .. } => {}
        }
    }
    unit(0, &mut out);
    out
}

fn read_u16(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2).map(|x| u16::from_le_bytes([x[0], x[1]]))
}

fn read_u32(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4)
        .map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]))
}

const HEADER: usize = 0x20;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Section {
    magic: [u8; 4],
    /// The 8 bytes after the size.
    reserved: [u8; 8],
    data: Vec<u8>,
    /// The byte the padding to 16 consists of.
    pad: u8,
    /// Whether the section was padded to 16 (a last section may not be).
    padded: bool,
}

/// An MSBT's header: magic, byte order mark, encoding byte (0 UTF-8 or one byte per
/// character, 1 UTF-16), version, section count and the file size it states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeaderInfo {
    pub magic: [u8; 8],
    pub bom: [u8; 2],
    pub encoding: u8,
    pub version: u8,
    pub section_count: u16,
    pub file_size: u32,
}

/// The slot of `label` in a label hash table of `slots` slots, as LibMessageStudio finds it:
/// `h = h * 0x492 + byte` over the label's bytes (wrapping), then `h mod slots` (0 without slots).
pub fn label_hash(label: &str, slots: u32) -> u32 {
    let h = label.bytes().fold(0u32, |h, b| {
        h.wrapping_mul(0x492).wrapping_add(u32::from(b))
    });
    h.checked_rem(slots).unwrap_or(0)
}

/// One MSBT.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Msbt {
    header: [u8; HEADER],
    sections: Vec<Section>,
    /// The index of TXT2 in `sections`.
    txt: usize,
    pub encoding: Encoding,
    /// One per message; `None` for a file without LBL1 or a message without a label.
    pub labels: Vec<Option<String>>,
    pub messages: Vec<Message>,
    /// Bytes after the last section, kept as they were.
    tail: Vec<u8>,
    /// The header's file size minus the end of the last section, as read.
    size_beyond: i64,
    /// For Game Freak text, what its lines keep besides their messages; then the LMS fields
    /// above are empty.
    gf: Option<GfKept>,
}

/// What a Game Freak text file keeps per line besides its message.
#[derive(Debug, Clone, PartialEq, Eq)]
struct GfKept {
    extras: Vec<u16>,
    stated: Vec<usize>,
}

impl Msbt {
    /// Message `index`'s attribute bytes (ATR1), if the file has them.
    pub fn attribute(&self, index: usize) -> Option<&[u8]> {
        let atr = self.sections.iter().find(|s| &s.magic == b"ATR1")?;
        let count = read_u32(&atr.data, 0)? as usize;
        let size = read_u32(&atr.data, 4)? as usize;
        if index >= count || size == 0 {
            return None;
        }
        atr.data.get(8 + index * size..8 + (index + 1) * size)
    }

    /// Where each section lies in the file as [`Msbt::to_bytes`] writes it (TXT2 with its edits).
    pub fn sections(&self) -> Vec<crate::section::SectionInfo> {
        let edited = self.messages.iter().any(Message::is_edited);
        let mut at = HEADER;
        let mut out = Vec::with_capacity(self.sections.len());
        for (i, section) in self.sections.iter().enumerate() {
            let size = if i == self.txt && edited {
                txt2(&self.messages, self.encoding).len()
            } else {
                section.data.len()
            };
            out.push(crate::section::SectionInfo {
                magic: section.magic,
                offset: at as u32,
                size: size as u32,
            });
            at += 16 + size;
            if section.padded {
                at = at.div_ceil(16) * 16;
            }
        }
        out
    }

    /// The header as [`Msbt::to_bytes`] writes it (the file size with the edits).
    pub fn header_info(&self) -> HeaderInfo {
        let mut magic = [0u8; 8];
        magic.copy_from_slice(&self.header[..8]);
        let bytes = self.to_bytes();
        HeaderInfo {
            magic,
            bom: [self.header[8], self.header[9]],
            encoding: self.header[0x0C],
            version: self.header[0x0D],
            section_count: read_u16(&self.header, 0x0E).unwrap_or(0),
            file_size: read_u32(&bytes, 0x12).unwrap_or(0),
        }
    }

    /// The data of the first section `magic`, as read.
    pub fn section_data(&self, magic: &[u8; 4]) -> Option<&[u8]> {
        self.sections
            .iter()
            .find(|s| &s.magic == magic)
            .map(|s| s.data.as_slice())
    }

    /// The number of slots of the label hash table (LBL1), if the file has one.
    pub fn label_slots(&self) -> Option<u32> {
        read_u32(self.section_data(b"LBL1")?, 0)
    }

    pub fn parse(bytes: &[u8]) -> Result<Msbt, TextError> {
        let what = "MSBT";
        if bytes.len() < HEADER || &bytes[..8] != b"MsgStdBn" {
            return Err(TextError::format(what, "no MsgStdBn header"));
        }
        if bytes[8..10] != [0xFF, 0xFE] {
            return Err(TextError::Unsupported("a big-endian MSBT".into()));
        }
        let count = usize::from(read_u16(bytes, 0x0E).unwrap_or(0));
        let mut header = [0u8; HEADER];
        header.copy_from_slice(&bytes[..HEADER]);
        let mut sections = Vec::with_capacity(count.min(64));
        let mut at = HEADER;
        for _ in 0..count {
            let head = bytes
                .get(at..at + 16)
                .ok_or_else(|| TextError::format(what, "a section header ends early"))?;
            let size = read_u32(head, 4).unwrap_or(0) as usize;
            let data = at
                .checked_add(16 + size)
                .and_then(|end| bytes.get(at + 16..end))
                .ok_or_else(|| TextError::format(what, "a section ends early"))?;
            let end = at + 16 + size;
            let padded = end.div_ceil(16) * 16;
            let pad = if padded > end {
                bytes.get(end).copied().unwrap_or(0xAB)
            } else {
                0xAB
            };
            let was_padded = padded == end || bytes.len() >= padded;
            let mut magic = [0u8; 4];
            magic.copy_from_slice(&head[..4]);
            let mut reserved = [0u8; 8];
            reserved.copy_from_slice(&head[8..16]);
            sections.push(Section {
                magic,
                reserved,
                data: data.to_vec(),
                pad,
                padded: was_padded,
            });
            at = padded.min(bytes.len());
        }
        let txt = sections
            .iter()
            .position(|s| &s.magic == b"TXT2")
            .ok_or_else(|| TextError::format(what, "no TXT2 section"))?;
        let bodies = txt2_bodies(&sections[txt].data)?;
        let encoding = match bytes[0x0C] {
            1 => Encoding::Utf16,
            0 if bodies.iter().all(|b| text_is_utf8(b)) => Encoding::Utf8,
            0 => Encoding::Latin1,
            other => return Err(TextError::Unsupported(format!("MSBT encoding {other}"))),
        };
        let messages = bodies
            .into_iter()
            .map(|b| Message::parse(b, encoding))
            .collect::<Result<Vec<_>, _>>()?;
        let labels = match sections.iter().find(|s| &s.magic == b"LBL1") {
            Some(lbl) => parse_labels(&lbl.data, messages.len())?,
            None => vec![None; messages.len()],
        };
        Ok(Msbt {
            header,
            sections,
            txt,
            encoding,
            labels,
            messages,
            tail: bytes.get(at..).unwrap_or(&[]).to_vec(),
            size_beyond: i64::from(read_u32(bytes, 0x12).unwrap_or(0)) - at as i64,
            gf: None,
        })
    }

    /// Whether this part is Game Freak text rather than an MSBT.
    pub fn is_gf(&self) -> bool {
        self.gf.is_some()
    }

    /// Game Freak text as a part: one message per line, no labels.
    fn from_gf(file: crate::gftext::GfFile) -> Msbt {
        let n = file.messages.len();
        Msbt {
            header: [0; HEADER],
            sections: Vec::new(),
            txt: 0,
            encoding: Encoding::Utf16,
            labels: vec![None; n],
            messages: file.messages,
            tail: Vec::new(),
            size_beyond: 0,
            gf: Some(GfKept {
                extras: file.extras,
                stated: file.stated,
            }),
        }
    }

    /// The Game Freak file of a Game Freak part.
    fn as_gf(&self) -> Option<crate::gftext::GfFile> {
        let kept = self.gf.as_ref()?;
        Some(crate::gftext::GfFile {
            messages: self.messages.clone(),
            extras: kept.extras.clone(),
            stated: kept.stated.clone(),
        })
    }

    /// Why this part cannot be written as it is: a token its format has no place for, or (Game
    /// Freak text) a line too long or a changed line count.
    pub fn problem(&self) -> Option<String> {
        if let Some(gf) = self.as_gf() {
            return gf.to_bytes().err().map(|e| e.to_string());
        }
        self.messages.iter().enumerate().find_map(|(i, m)| {
            m.tokens()
                .iter()
                .any(|t| matches!(t, Token::Gf { .. } | Token::Pua(_)))
                .then(|| format!("message {i}: a Game Freak mark has no place in an MSBT"))
        })
    }

    /// The part's bytes. A part with a [`Msbt::problem`] writes nothing useful; callers check
    /// that first.
    pub fn to_bytes(&self) -> Vec<u8> {
        if let Some(gf) = self.as_gf() {
            return gf.to_bytes().unwrap_or_default();
        }
        let mut out = self.header.to_vec();
        for (i, section) in self.sections.iter().enumerate() {
            let rebuilt;
            let data = if i == self.txt && self.messages.iter().any(Message::is_edited) {
                rebuilt = txt2(&self.messages, self.encoding);
                &rebuilt
            } else {
                &section.data
            };
            out.extend_from_slice(&section.magic);
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&section.reserved);
            out.extend_from_slice(data);
            while section.padded && out.len() % 16 != 0 {
                out.push(section.pad);
            }
        }
        // the header's size counts what it counted before beyond the sections
        let size = (out.len() as i64 + self.size_beyond).max(0) as u32;
        out[0x12..0x16].copy_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&self.tail);
        out
    }
}

/// The messages' raw bytes, each up to the next offset.
fn txt2_bodies(data: &[u8]) -> Result<Vec<&[u8]>, TextError> {
    let what = "TXT2";
    let count = read_u32(data, 0).ok_or_else(|| TextError::format(what, "no count"))? as usize;
    if count > data.len() / 4 {
        return Err(TextError::format(what, "more messages than bytes"));
    }
    let mut offsets = Vec::with_capacity(count + 1);
    for i in 0..count {
        let offset = read_u32(data, 4 + 4 * i)
            .ok_or_else(|| TextError::format(what, "the offsets end early"))?;
        offsets.push(offset as usize);
    }
    offsets.push(data.len());
    let mut bodies = Vec::with_capacity(count);
    for i in 0..count {
        let (start, end) = (offsets[i], offsets[i + 1]);
        if start > end || end > data.len() || start < 4 + 4 * count {
            return Err(TextError::format(
                what,
                format!("message {i} has a bad offset"),
            ));
        }
        bodies.push(&data[start..end]);
    }
    Ok(bodies)
}

fn txt2(messages: &[Message], encoding: Encoding) -> Vec<u8> {
    let bodies: Vec<Vec<u8>> = messages.iter().map(|m| m.to_bytes(encoding)).collect();
    let mut out = (messages.len() as u32).to_le_bytes().to_vec();
    let mut offset = 4 + 4 * messages.len();
    for body in &bodies {
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += body.len();
    }
    for body in &bodies {
        out.extend_from_slice(body);
    }
    out
}

pub(crate) fn parse_labels(data: &[u8], count: usize) -> Result<Vec<Option<String>>, TextError> {
    let what = "LBL1";
    let bad = || TextError::format(what, "the label table ends early");
    let slots = read_u32(data, 0).ok_or_else(bad)? as usize;
    if slots > data.len() / 8 {
        return Err(TextError::format(what, "more slots than bytes"));
    }
    let mut labels = vec![None; count];
    // an entry takes at least 5 bytes and the slots' entries do not overlap, so a table that
    // claims more is crafted; the bound keeps slots that share entries from taking slots × entries
    let mut budget = data.len() / 5;
    for slot in 0..slots {
        let n = read_u32(data, 4 + 8 * slot).ok_or_else(bad)?;
        let mut at = read_u32(data, 8 + 8 * slot).ok_or_else(bad)? as usize;
        for _ in 0..n {
            budget = budget
                .checked_sub(1)
                .ok_or_else(|| TextError::format(what, "more labels than bytes"))?;
            let len = usize::from(*data.get(at).ok_or_else(bad)?);
            let name = data.get(at + 1..at + 1 + len).ok_or_else(bad)?;
            let index = read_u32(data, at + 1 + len).ok_or_else(bad)? as usize;
            if let Some(label) = labels.get_mut(index) {
                *label = Some(String::from_utf8_lossy(name).into_owned());
            }
            at += 1 + len + 4;
        }
    }
    Ok(labels)
}

/// A text file: one MSBT, or the parts of a UMSBT.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextFile {
    pub parts: Vec<Msbt>,
    pub umsbt: bool,
    /// For a UMSBT, the length of its offset table as read.
    table: usize,
}

impl TextFile {
    /// Reads an MSBT, or (`umsbt`) the parts of a UMSBT.
    pub fn parse(bytes: &[u8], umsbt: bool) -> Result<TextFile, TextError> {
        if !umsbt {
            return Ok(TextFile {
                parts: vec![Msbt::parse(bytes)?],
                umsbt,
                table: 0,
            });
        }
        let what = "UMSBT";
        let early = || TextError::format(what, "the table ends early");
        let mut parts = Vec::new();
        let mut at = 0;
        let mut table = bytes.len();
        loop {
            let offset = read_u32(bytes, at).ok_or_else(early)? as usize;
            let size = read_u32(bytes, at + 4).ok_or_else(early)? as usize;
            at += 8;
            if offset == 0 {
                break;
            }
            table = table.min(offset);
            if at > table {
                return Err(TextError::format(what, "the table runs into a part"));
            }
            let part = offset
                .checked_add(size)
                .and_then(|end| bytes.get(offset..end))
                .ok_or_else(|| TextError::format(what, "a part lies outside the file"))?;
            parts.push(Msbt::parse(part)?);
        }
        if parts.is_empty() {
            return Err(TextError::format(what, "the file holds no parts"));
        }
        Ok(TextFile {
            parts,
            umsbt,
            table,
        })
    }

    /// Reads Game Freak text: one part, one message per line.
    pub fn parse_gf(bytes: &[u8]) -> Result<TextFile, TextError> {
        Ok(TextFile {
            parts: vec![Msbt::from_gf(crate::gftext::GfFile::parse(bytes)?)],
            umsbt: false,
            table: 0,
        })
    }

    /// Whether the file is Game Freak text.
    pub fn is_gf(&self) -> bool {
        self.parts.first().is_some_and(Msbt::is_gf)
    }

    /// Why the file cannot be written as it is (see [`Msbt::problem`]).
    pub fn problem(&self) -> Option<String> {
        self.parts.iter().find_map(Msbt::problem)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        if !self.umsbt {
            return self.parts.first().map(Msbt::to_bytes).unwrap_or_default();
        }
        let bodies: Vec<Vec<u8>> = self.parts.iter().map(Msbt::to_bytes).collect();
        let table = self.table.max((bodies.len() + 1) * 8).div_ceil(16) * 16;
        let mut out = vec![0u8; table];
        let mut offset = table;
        for (i, body) in bodies.iter().enumerate() {
            out[8 * i..8 * i + 4].copy_from_slice(&(offset as u32).to_le_bytes());
            out[8 * i + 4..8 * i + 8].copy_from_slice(&(body.len() as u32).to_le_bytes());
            offset += body.len().div_ceil(16) * 16;
        }
        for body in &bodies {
            out.extend_from_slice(body);
            while out.len() % 16 != 0 {
                out.push(0);
            }
        }
        out
    }
}

#[cfg(test)]
#[path = "lms_tests.rs"]
mod tests;
