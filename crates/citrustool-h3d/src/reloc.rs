//! The relocation table (survey table 3): a list of u32 entries, each naming one word of a
//! section that holds an offset into another section.
//!
//! An entry's bits 0–24 are the word's position in its source section, in 4-byte units except
//! for kind 1, whose position is in bytes; bits 25–28 are the kind and bits 29–31 the source
//! section. The flag (`entry >> 25`, source × 16 + kind) names the target, and the numbering
//! differs between versions, so the table below is per compat value.

use crate::Section;

/// One relocation entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reloc {
    /// Source section × 16 + kind (`entry >> 25`).
    pub flag: u8,
    /// The position field (bits 0–24): in words, in bytes for kind 1.
    pub word: u32,
}

impl Reloc {
    /// The entry as stored.
    pub fn from_entry(entry: u32) -> Reloc {
        Reloc {
            flag: (entry >> 25) as u8,
            word: entry & 0x1FF_FFFF,
        }
    }

    /// Bits 25–28.
    pub fn kind(self) -> u8 {
        self.flag & 0xF
    }

    /// Bits 29–31: the index of the source section (0 main, 1 strings, 2 commands, 3 data).
    pub fn source(self) -> u8 {
        self.flag >> 4
    }

    /// The byte position of the relocated word in its source section.
    pub fn position(self) -> u32 {
        if self.kind() == 1 {
            self.word
        } else {
            // 25 bits times 4 stays below 2^27
            self.word * 4
        }
    }
}

/// The (source, target) sections of a flag in a compat value, from survey table 3. None where
/// the table has no settled target: flag 46 (`raw`), the 0x20 flags 2 and 3 (GPU or data), and
/// any flag the samples do not have. A reader must not reject a file over those.
pub fn target(compat: u8, flag: u8) -> Option<(Section, Section)> {
    use Section::{Commands, Data, DataExtended, Extended, Main, Strings};
    let main = |t| Some((Main, t));
    let gpu = |t| Some((Commands, t));
    match (flag, compat) {
        (0, 0x04 | 0x07 | 0x08 | 0x20 | 0x21 | 0x22) => main(Main),
        (1, 0x04 | 0x07 | 0x08 | 0x20 | 0x21 | 0x22) => main(Strings),
        (2, 0x04 | 0x07 | 0x08 | 0x21 | 0x22) => main(Commands),
        // 0x08 by the loader's code; the samples fit main or GPU
        (3, 0x07 | 0x08 | 0x21 | 0x22) => main(Commands),
        (4, 0x22) => main(DataExtended),
        (7, 0x22) | (8, 0x08 | 0x22) | (9, 0x08) => main(Data),
        // texture addresses
        (35, 0x04) | (36, 0x07) => gpu(Data),
        (37, 0x04 | 0x07 | 0x08 | 0x20 | 0x21 | 0x22) => gpu(Data),
        // vertex attributes and index buffers
        (38, 0x04 | 0x07 | 0x21 | 0x22) => gpu(Data),
        (39, 0x04 | 0x07 | 0x08 | 0x20 | 0x21 | 0x22) => gpu(Data),
        (40, 0x07 | 0x08 | 0x20 | 0x21 | 0x22) => gpu(Data),
        (41, 0x08 | 0x20) => gpu(Data),
        (42, 0x21 | 0x22) | (43, 0x22) => gpu(Extended),
        _ => None,
    }
}

/// The flags that relocate a texture's address (register 0x085) in a compat value.
pub(crate) fn texture_address(compat: u8, flag: u8) -> bool {
    matches!(
        (flag, compat),
        (35, 0x04) | (36, 0x07) | (37, 0x08 | 0x20 | 0x21 | 0x22) | (42, 0x21 | 0x22)
    )
}

/// What a GPU address in a mesh's lists holds (survey table 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MeshAddress {
    /// The vertex buffer (register 0x203), in the data or the extended data.
    Vertices(Section),
    /// An index buffer (register 0x227) of 2- or 1-byte indices.
    Indices(u8),
}

/// What the GPU relocation `flag` holds in a mesh's lists in `compat`. The index widths are
/// proven in 0x22 by the samples (§5.2: the other reading runs every 8-bit list past the next
/// data address) and in 0x08 by the loader's code (kind 8 sets the 16-bit bit, kind 9 does
/// not); 0x20 shares 0x08's flags, and 0x21, 0x07 and 0x04 are taken in 0x22's order of their
/// two flags and measured by the real check (every list bounded, 16-bit lists past index 255).
pub(crate) fn mesh_address(compat: u8, flag: u8) -> Option<MeshAddress> {
    use MeshAddress::{Indices, Vertices};
    Some(match (compat, flag) {
        (0x07 | 0x21 | 0x22, 38) | (0x08 | 0x20, 39) | (0x04, 37) => Vertices(Section::Data),
        (0x22, 43) => Vertices(Section::Extended),
        (0x07 | 0x21 | 0x22, 39) | (0x08 | 0x20, 40) | (0x04, 38) => Indices(2),
        (0x07 | 0x21 | 0x22, 40) | (0x08 | 0x20, 41) | (0x04, 39) => Indices(1),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_split_into_position_kind_and_source() {
        // source 2 (commands), kind 5, word 0x123
        let r = Reloc::from_entry(2 << 29 | 5 << 25 | 0x123);
        assert_eq!((r.flag, r.kind(), r.source(), r.word), (37, 5, 2, 0x123));
        assert_eq!(r.position(), 0x48C);
        // kind 1 counts bytes
        let r = Reloc::from_entry(1 << 25 | 0x123);
        assert_eq!((r.flag, r.position()), (1, 0x123));
        // bit 24 belongs to the position
        assert_eq!(Reloc::from_entry(1 << 24).word, 1 << 24);
    }

    #[test]
    fn unsettled_flags_have_no_target() {
        assert_eq!(target(0x21, 46), None);
        assert_eq!(target(0x20, 2), None);
        assert_eq!(target(0x20, 3), None);
        assert_eq!(target(0x04, 36), None);
        assert_eq!(target(0x07, 36), Some((Section::Commands, Section::Data)));
        assert_eq!(
            target(0x22, 42),
            Some((Section::Commands, Section::Extended))
        );
    }
}
