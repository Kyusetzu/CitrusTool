//! The BCH header (survey table 1): its magic, its versions and where its sections lie.
//!
//! The header's length depends on the compat value: 0x38 for 0x04 and 0x07, 0x3C for 0x08 and
//! 0x20 (with flags and an address count), 0x44 for 0x21 and 0x22 (with an extended-data section
//! as well). The main section starts right after it.

use crate::H3dError;

/// The magic every BCH starts with.
pub const MAGIC: &[u8; 4] = b"BCH\0";

/// One section: where it starts in the BCH and how many bytes it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub offset: u32,
    pub len: u32,
}

impl Span {
    /// The end of the section, None when it lies past 4 GiB.
    pub fn end(&self) -> Option<u32> {
        self.offset.checked_add(self.len)
    }
}

/// A BCH header. The spans are as stored, except that [`Header::stored_data`] bounds the data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub compat: u8,
    pub forward: u8,
    pub version: u16,
    /// The header's length: also where the main section starts.
    pub len: u32,
    pub main: Span,
    pub strings: Span,
    /// The GPU command lists.
    pub commands: Span,
    /// The data as the header states it; it may run into the relocation table
    /// ([`Header::stored_data`] is what the file stores).
    pub data: Span,
    /// The extended data (0x21 and 0x22 only).
    pub extended: Option<Span>,
    pub reloc: Span,
    /// The first length the file does not store (`raw`: A in the survey).
    pub uninit_data: u32,
    /// The second length the file does not store (`raw`: B in the survey).
    pub uninit_desc: u32,
    /// The header flags (0x08 and later). Bit 1 says the file is relocated already.
    pub flags: Option<u16>,
    /// The number of GPU addresses the relocation table holds (0x08 and later).
    pub addresses: Option<u16>,
}

impl Header {
    /// Where the BCH ends: the end of its last section that is not empty.
    pub fn extent(&self) -> u32 {
        // empty sections take no place, whatever their offset
        [
            Some(self.main),
            Some(self.strings),
            Some(self.commands),
            Some(self.stored_data()),
            self.extended,
            Some(self.reloc),
        ]
        .into_iter()
        .flatten()
        .filter(|s| s.len > 0)
        .filter_map(|s| s.end())
        .fold(self.len, u32::max)
    }

    /// The data the file stores: from the data offset to the stated end or the relocation
    /// offset, whichever comes first. Many 0x20, 0x08 and Camelot 0x07 files state a data length
    /// that runs into the relocation table; the rest of it is memory the loader reserves.
    pub fn stored_data(&self) -> Span {
        let end = self
            .data
            .end()
            .unwrap_or(u32::MAX)
            .min(self.reloc.offset.max(self.data.offset));
        Span {
            offset: self.data.offset,
            len: end - self.data.offset,
        }
    }

    /// Whether the loader has relocated the file already (header flag bit 1): its pointers are
    /// then addresses, not offsets.
    pub fn relocated(&self) -> bool {
        self.flags.is_some_and(|f| f & 2 != 0)
    }
}

/// The header's length for a compat value, None for one the samples do not have.
pub fn header_len(compat: u8) -> Option<u32> {
    match compat {
        0x04 | 0x07 => Some(0x38),
        0x08 | 0x20 => Some(0x3C),
        0x21 | 0x22 => Some(0x44),
        _ => None,
    }
}

/// Whether `head` starts like a BCH.
pub fn is_bch(head: &[u8]) -> bool {
    head.starts_with(MAGIC)
}

pub(crate) fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        b.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

pub(crate) fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        b.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

/// The header of the BCH that `bytes` start with. Every section that is not empty must lie
/// inside `bytes` and start after the one before it ends (the data by [`Header::stored_data`]);
/// the main section must start right after the header.
pub fn header(bytes: &[u8]) -> Result<Header, H3dError> {
    laid_out(bytes, bytes.len() as u64)
}

/// The extent the header at the start of `head` states ([`Header::extent`]), from its bytes
/// alone (0x44 of them are enough): the sections in their order, whatever follows the head.
/// None when `head` is no BCH header. A reader of a file reads this many bytes and no tail.
pub fn stated_extent(head: &[u8]) -> Option<u32> {
    laid_out(head, u64::MAX).ok().map(|h| h.extent())
}

/// [`header`] for a file of `available` bytes that starts with `bytes`.
fn laid_out(bytes: &[u8], available: u64) -> Result<Header, H3dError> {
    if !is_bch(bytes) {
        return Err(H3dError::NotBch);
    }
    let short = || H3dError::format("header", "the file ends inside the header");
    let compat = *bytes.get(4).ok_or_else(short)?;
    let len = header_len(compat).ok_or(H3dError::Compat(compat))?;
    if bytes.len() < len as usize {
        return Err(short());
    }
    let word = |at: usize| u32_at(bytes, at).unwrap_or(0);
    let span = |offset: usize, len: usize| Span {
        offset: word(offset),
        len: word(len),
    };
    let wide = len == 0x44;
    let (extended, reloc, lengths) = if wide {
        (Some(span(0x18, 0x30)), span(0x1C, 0x34), 0x20)
    } else {
        (None, span(0x18, 0x2C), 0x1C)
    };
    let tail = if wide { 0x38 } else { 0x30 };
    let flagged = len >= 0x3C;
    let h = Header {
        compat,
        forward: bytes[5],
        version: u16_at(bytes, 6).unwrap_or(0),
        len,
        main: span(0x08, lengths),
        strings: span(0x0C, lengths + 4),
        commands: span(0x10, lengths + 8),
        data: span(0x14, lengths + 12),
        extended,
        reloc,
        uninit_data: word(tail),
        uninit_desc: word(tail + 4),
        flags: flagged.then(|| u16_at(bytes, len as usize - 4).unwrap_or(0)),
        addresses: flagged.then(|| u16_at(bytes, len as usize - 2).unwrap_or(0)),
    };
    if h.main.offset != len {
        return Err(H3dError::format(
            "header",
            format!(
                "the main section starts at {:#x}, not after the header",
                h.main.offset
            ),
        ));
    }
    if h.data.offset > h.reloc.offset {
        return Err(H3dError::format(
            "header",
            "the data starts after the relocation table",
        ));
    }
    let mut sections = vec![
        ("main", h.main),
        ("strings", h.strings),
        ("commands", h.commands),
        ("data", h.stored_data()),
    ];
    sections.extend(h.extended.map(|e| ("extended data", e)));
    sections.push(("relocation", h.reloc));
    let mut at = len;
    // an empty section may have offset 0: it takes no place
    for (what, s) in sections.into_iter().filter(|(_, s)| s.len > 0) {
        let end = s
            .end()
            .ok_or_else(|| H3dError::format("header", format!("the {what} end past 4 GiB")))?;
        if s.offset < at || u64::from(end) > available {
            return Err(H3dError::format(
                "header",
                format!("the {what} section lies outside its place"),
            ));
        }
        at = end;
    }
    Ok(h)
}

/// How many slots the content header at the start of a BCH's first bytes `head` has, 14 or 15: it
/// ends where slot 0's name tree starts. None where it says neither, or `head` ends before it.
pub fn head_slots(head: &[u8]) -> Option<u32> {
    let main = header_len(*head.get(4)?)? as usize;
    match u32_at(head, main.checked_add(8)?)? {
        0xA8 => Some(14),
        0xB4 => Some(15),
        _ => None,
    }
}

/// The item count of `slot` read from the first bytes of a BCH (its header and content
/// header), None when `head` is no BCH of a known compat or too short to tell.
pub fn head_count(head: &[u8], slot: crate::Slot) -> Option<u32> {
    if !is_bch(head) {
        return None;
    }
    let main = u32_at(head, 8)?;
    if main != header_len(*head.get(4)?)? {
        return None;
    }
    u32_at(
        head,
        (main as usize).checked_add(slot.index().checked_mul(12)?.checked_add(4)?)?,
    )
}
