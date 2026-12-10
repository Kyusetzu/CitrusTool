//! A parsed BCH: its sections, its checked relocation table and its content header (survey
//! table 2). The content header opens the main section with 15 entries of 12 bytes (14 in one
//! family of 0x04 files): u32 pointer-table offset, u32 count and u32 name-tree offset, all
//! relative to main. A pointer table holds `count` item offsets into main; a name tree holds
//! `count + 1` nodes of 12 bytes (u32, u16 left, u16 right, u32 name offset into strings).

use crate::H3dError;
use crate::header::{self, Header, Span, u32_at};
use crate::reloc::{self, Reloc};

/// A section of a BCH, as a relocation names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Section {
    Main,
    Strings,
    /// The GPU command lists.
    Commands,
    /// The data the file stores ([`Header::stored_data`]).
    Data,
    /// The extended data (0x21 and 0x22).
    Extended,
    /// Offsets from the start of the data that may reach on into the extended data, up to its
    /// end (0x22 flag 4).
    DataExtended,
}

/// An entry of the content header. Slots 0–4 are proven, in this order; the others are
/// addressed by their place in the table, and their meaning is `raw`. In the 14-entry files the
/// missing slot is one of 5–7 or 10–14, so `Raw` counts places, not meanings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Slot {
    Models,
    Materials,
    Shaders,
    Textures,
    /// Lighting lookup tables.
    Luts,
    /// The entry at this place of the table (5 and up).
    Raw(u8),
}

impl Slot {
    /// The slot's place in the content header.
    pub fn index(self) -> usize {
        match self {
            Slot::Models => 0,
            Slot::Materials => 1,
            Slot::Shaders => 2,
            Slot::Textures => 3,
            Slot::Luts => 4,
            Slot::Raw(n) => usize::from(n),
        }
    }
}

/// What this crate reads of a slot in a compat value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Support {
    Read,
    NotReadYet,
}

/// The gate table: textures are read in every compat value whose texture slot the survey
/// proved; models (with their meshes, model materials and skeleton), material parameters and
/// lookup tables, shaders, lights, fog and the skeletal and material animations in 0x22
/// (survey B, table 9); everything else is not read yet.
pub fn support(compat: u8, slot: Slot) -> Support {
    match (slot, compat) {
        (Slot::Textures, 0x04 | 0x07 | 0x08 | 0x20 | 0x21 | 0x22) => Support::Read,
        (Slot::Models | Slot::Materials | Slot::Luts | Slot::Shaders, 0x22) => Support::Read,
        // lights (5) and fog (7); the cameras (6) and the scene (14) stay raw
        (Slot::Raw(5 | 7), 0x22) => Support::Read,
        // skeletal (8) and material (9) animations; slot 10's payloads and slots 11–13 stay
        // raw, and so do the curves of the other compat values; 0x21 reads as 0x22 in the survey
        // (table 9) but is left to Task 7
        (Slot::Raw(8 | 9), 0x22) => Support::Read,
        _ => Support::NotReadYet,
    }
}

/// One item of a slot: its name (from the slot's name tree) and where it lies in main.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub offset: u32,
}

/// The longest content header (entries of 12 bytes).
const SLOTS: u32 = 15;

/// A BCH, bounded by its header, with its relocation table read and checked.
#[derive(Debug, Clone)]
pub struct Bch<'a> {
    bytes: &'a [u8],
    header: Header,
    relocs: Vec<Reloc>,
    slots: u32,
}

impl<'a> Bch<'a> {
    /// Reads the BCH that `bytes` start with. Every relocation entry whose flag has a settled
    /// target must name a word inside its source section whose value lies inside the target;
    /// a file already relocated (header flag bit 1) is not checked, since its words are
    /// addresses.
    pub fn parse(bytes: &'a [u8]) -> Result<Bch<'a>, H3dError> {
        let header = header::header(bytes)?;
        let body = &bytes[..header.extent() as usize];
        let main = slice(body, header.main);
        // the content header ends where slot 0's name tree starts
        let slots = match u32_at(main, 8) {
            Some(0xA8) => 14,
            Some(0xB4) => SLOTS,
            _ => {
                return Err(H3dError::format(
                    "content header",
                    "slot 0's name tree does not follow 14 or 15 entries",
                ));
            }
        };
        if main.len() < (slots * 12) as usize {
            return Err(H3dError::format(
                "content header",
                "the main section ends inside it",
            ));
        }
        let table = slice(body, header.reloc);
        // bounded by the table's bytes
        let relocs: Vec<Reloc> = table
            .chunks_exact(4)
            .map(|c| Reloc::from_entry(u32::from_le_bytes([c[0], c[1], c[2], c[3]])))
            .collect();
        let bch = Bch {
            bytes,
            header,
            relocs,
            slots,
        };
        if !bch.header.relocated() {
            bch.check_relocs()?;
        }
        Ok(bch)
    }

    fn check_relocs(&self) -> Result<(), H3dError> {
        let compat = self.header.compat;
        for (index, r) in self.relocs.iter().enumerate() {
            let Some((from, to)) = reloc::target(compat, r.flag) else {
                continue;
            };
            let bad = |why: String| H3dError::Relocation {
                index,
                flag: r.flag,
                why,
            };
            let source = self.section(from);
            let at = r.position() as usize;
            let value = u32_at(source, at)
                .ok_or_else(|| bad(format!("its word at {at:#x} lies outside {from:?}")))?;
            let room = self.section(to).len() as u64;
            let inside = match to {
                // end pointers may equal the main length
                Section::Main => u64::from(value) <= room,
                Section::Strings => {
                    let strings = self.section(to);
                    u64::from(value) < room && (value == 0 || strings[value as usize - 1] == 0)
                }
                _ => u64::from(value) < room,
            };
            if !inside {
                return Err(bad(format!("{value:#x} lies outside {to:?}")));
            }
        }
        Ok(())
    }

    pub fn header(&self) -> &Header {
        &self.header
    }

    /// The BCH's own bytes: up to its extent.
    pub fn body(&self) -> &'a [u8] {
        &self.bytes[..self.header.extent() as usize]
    }

    /// How many bytes follow the BCH's extent.
    pub fn tail_len(&self) -> u64 {
        (self.bytes.len() - self.body().len()) as u64
    }

    pub fn relocs(&self) -> &[Reloc] {
        &self.relocs
    }

    /// How many entries the content header has (15, or 14).
    pub fn slot_count(&self) -> u32 {
        self.slots
    }

    /// The bytes of a section.
    pub fn section(&self, section: Section) -> &'a [u8] {
        slice(self.body(), self.span(section))
    }

    /// Where a section lies in the body.
    pub fn span(&self, section: Section) -> Span {
        let h = &self.header;
        match section {
            Section::Main => h.main,
            Section::Strings => h.strings,
            Section::Commands => h.commands,
            Section::Data => h.stored_data(),
            Section::Extended => h.extended.unwrap_or_default(),
            Section::DataExtended => match h.extended.filter(|e| e.len > 0) {
                Some(e) => Span {
                    offset: h.data.offset,
                    // nothing when an empty data section lies past the extended data's end
                    len: e
                        .end()
                        .and_then(|end| end.checked_sub(h.data.offset))
                        .unwrap_or(0),
                },
                None => h.stored_data(),
            },
        }
    }

    /// The items of a slot, in the order of its pointer table; empty for a slot past the end
    /// of the content header. A file relocated already has addresses for offsets: an error.
    pub fn entries(&self, slot: Slot) -> Result<Vec<Entry>, H3dError> {
        if self.header.relocated() {
            return Err(H3dError::format(
                "content header",
                "the file is relocated already: its pointers are addresses, not offsets",
            ));
        }
        let index = slot.index();
        if index >= self.slots as usize {
            return Ok(Vec::new());
        }
        let main = self.section(Section::Main);
        let at = index * 12;
        let word = |at: usize| u32_at(main, at).unwrap_or(0);
        let (table, count, tree) = (word(at), word(at + 4), word(at + 8));
        if count == 0 {
            return Ok(Vec::new());
        }
        let bad = |why: &str| H3dError::format("content header", format!("slot {index}: {why}"));
        // the table and the tree must fit in main before anything is allocated for them
        let fits = |start: u32, n: u64, size: u64| {
            n.checked_mul(size)
                .and_then(|b| b.checked_add(u64::from(start)))
                .is_some_and(|end| end <= main.len() as u64)
        };
        if !fits(table, u64::from(count), 4) {
            return Err(bad("its pointer table lies outside main"));
        }
        if !fits(tree, u64::from(count) + 1, 12) {
            return Err(bad("its name tree lies outside main"));
        }
        let strings = self.section(Section::Strings);
        let mut names = Names::new(self.body());
        // bounded by main as well as by the count
        let mut out = Vec::with_capacity((count as usize).min(main.len() / 32));
        for i in 0..count as usize {
            let offset = word(table as usize + i * 4);
            if offset as usize >= main.len() {
                return Err(bad("an item lies outside main"));
            }
            let name = word(tree as usize + (i + 1) * 12 + 8);
            out.push(Entry {
                name: names.take(strings, name)?,
                offset,
            });
        }
        Ok(out)
    }
}

fn slice(body: &[u8], span: Span) -> &[u8] {
    let start = (span.offset as usize).min(body.len());
    let end = (span.offset as usize)
        .saturating_add(span.len as usize)
        .min(body.len());
    &body[start..end.max(start)]
}

/// The longest name read (real names are short).
pub const MAX_NAME: usize = 1024;

/// The names one read of a file decodes, charged against a budget of the file's size: names
/// may share one string, and are not copied more often than the file has bytes.
pub(crate) struct Names {
    budget: usize,
}

impl Names {
    pub(crate) fn new(body: &[u8]) -> Names {
        Names { budget: body.len() }
    }

    /// The NUL-terminated string at `at` in the strings section, at most [`MAX_NAME`] bytes.
    pub(crate) fn take(&mut self, strings: &[u8], at: u32) -> Result<String, H3dError> {
        let rest = strings
            .get(at as usize..)
            .ok_or_else(|| H3dError::format("name", "it lies outside the strings"))?;
        let end = rest[..rest.len().min(MAX_NAME + 1)]
            .iter()
            .position(|&c| c == 0)
            .ok_or_else(|| {
                H3dError::format("name", "it runs past the strings or is longer than 1 KiB")
            })?;
        self.budget = self
            .budget
            .checked_sub(end + 1)
            .ok_or_else(|| H3dError::format("name", "the names add up to more than the file"))?;
        Ok(String::from_utf8_lossy(&rest[..end]).into_owned())
    }
}
