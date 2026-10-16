//! The ExeFS header: up to 8 files with their SHA-256 hashes.

use std::ops::Range;

use super::{FormatError, ascii_field, header_bytes, read_u32_le};

pub const EXEFS_HEADER_LEN: u64 = 0x200;
const ENTRY_LEN: usize = 16;
const MAX_ENTRIES: usize = 8;
const NAME_LEN: usize = 8;
const FILE_ALIGN: u64 = 0x200;

/// One file of the ExeFS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExeFsEntry {
    /// The name, safe to display (see [`ascii_field`]).
    pub name: String,
    /// Offset from the end of the ExeFS header.
    pub offset: u32,
    pub size: u32,
    /// SHA-256 over the file's exact size.
    pub hash: [u8; 32],
    raw_name: [u8; NAME_LEN],
}

impl ExeFsEntry {
    /// The raw name up to the first NUL.
    pub fn name_bytes(&self) -> &[u8] {
        let len = self
            .raw_name
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(NAME_LEN);
        &self.raw_name[..len]
    }

    /// Where the file's bytes lie inside the ExeFS, header included.
    pub fn data_range(&self) -> Range<u64> {
        let start = EXEFS_HEADER_LEN + u64::from(self.offset);
        start..start + u64::from(self.size)
    }

    /// `icon` and `banner` are decrypted with the original NCCH key (keyslot 0); every other
    /// file with the key of the NCCH's crypto method.
    pub fn uses_original_key(&self) -> bool {
        matches!(self.name_bytes(), b"icon" | b"banner")
    }
}

/// The file table of an ExeFS (8-entry model; 0x80-0xFF is reserved and never read).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExeFsHeader {
    pub entries: Vec<ExeFsEntry>,
}

impl ExeFsHeader {
    pub fn parse(header: &[u8]) -> Result<ExeFsHeader, FormatError> {
        let header = header_bytes(header, EXEFS_HEADER_LEN as usize, "ExeFS header")?;
        let mut entries: Vec<ExeFsEntry> = Vec::new();
        for slot in 0..MAX_ENTRIES {
            let entry = &header[slot * ENTRY_LEN..(slot + 1) * ENTRY_LEN];
            let raw_name: [u8; NAME_LEN] = entry[..NAME_LEN].try_into().expect("eight bytes");
            let size = read_u32_le(entry, 12);
            if raw_name[0] == 0 || size == 0 {
                continue;
            }
            let offset = read_u32_le(entry, 8);
            match entries.last() {
                None if slot != 0 || offset != 0 => {
                    return Err(FormatError::BadValue {
                        what: "ExeFS first entry",
                    });
                }
                Some(previous) => {
                    let expected = (u64::from(previous.offset) + u64::from(previous.size))
                        .next_multiple_of(FILE_ALIGN);
                    if u64::from(offset) != expected {
                        return Err(FormatError::BadValue {
                            what: "ExeFS file offsets",
                        });
                    }
                }
                None => {}
            }
            let hash_at = 0x1E0 - 0x20 * slot;
            entries.push(ExeFsEntry {
                name: ascii_field(&raw_name),
                offset,
                size,
                hash: header[hash_at..hash_at + 32].try_into().expect("32 bytes"),
                raw_name,
            });
        }
        if entries.is_empty() {
            return Err(FormatError::BadValue {
                what: "ExeFS first entry",
            });
        }
        Ok(ExeFsHeader { entries })
    }

    /// Lays out `files` (ASCII name of at most 8 bytes, size) one after another from offset 0,
    /// each 0x200-aligned, in the given order. Hashes are zero until [`ExeFsHeader::to_bytes`].
    pub fn layout(files: &[(String, u32)]) -> Result<ExeFsHeader, FormatError> {
        if files.is_empty() || files.len() > MAX_ENTRIES {
            return Err(FormatError::BadValue {
                what: "ExeFS file count",
            });
        }
        let mut entries = Vec::new();
        let mut offset = 0u64;
        for (name, size) in files {
            if name.is_empty() || name.len() > NAME_LEN || !name.is_ascii() || *size == 0 {
                return Err(FormatError::BadValue {
                    what: "ExeFS file name or size",
                });
            }
            let mut raw_name = [0u8; NAME_LEN];
            raw_name[..name.len()].copy_from_slice(name.as_bytes());
            entries.push(ExeFsEntry {
                name: ascii_field(&raw_name),
                offset: u32::try_from(offset).map_err(|_| FormatError::OutOfBounds {
                    what: "ExeFS file offsets",
                })?,
                size: *size,
                hash: [0; 32],
                raw_name,
            });
            offset = (offset + u64::from(*size)).next_multiple_of(FILE_ALIGN);
        }
        Ok(ExeFsHeader { entries })
    }

    /// The 0x200-byte header with `hashes[i]` as the hash of entry `i`.
    pub fn to_bytes(&self, hashes: &[[u8; 32]]) -> [u8; EXEFS_HEADER_LEN as usize] {
        let mut bytes = [0u8; EXEFS_HEADER_LEN as usize];
        for (slot, entry) in self.entries.iter().enumerate() {
            let at = slot * ENTRY_LEN;
            bytes[at..at + NAME_LEN].copy_from_slice(&entry.raw_name);
            bytes[at + 8..at + 12].copy_from_slice(&entry.offset.to_le_bytes());
            bytes[at + 12..at + 16].copy_from_slice(&entry.size.to_le_bytes());
            let hash_at = 0x1E0 - 0x20 * slot;
            bytes[hash_at..hash_at + 32].copy_from_slice(hashes.get(slot).unwrap_or(&entry.hash));
        }
        bytes
    }

    /// The entry whose raw name is exactly `name`.
    pub fn find(&self, name: &str) -> Option<&ExeFsEntry> {
        self.entries
            .iter()
            .find(|e| e.name_bytes() == name.as_bytes())
    }

    /// End of the last file's data inside the ExeFS, header included.
    pub fn data_end(&self) -> u64 {
        self.entries
            .iter()
            .map(|e| e.data_range().end)
            .max()
            .unwrap_or(EXEFS_HEADER_LEN)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::FormatError;
    use crate::test_support::ncch::build_exefs;
    use sha2::{Digest, Sha256};

    #[test]
    fn exefs_uses_eight_entries_and_reversed_hashes() {
        let exefs = build_exefs(&[
            (".code", &[1u8; 0x2F4]),
            ("banner", &[2; 0x10]),
            ("icon", &[3; 0x36C0]),
        ]);
        let header = ExeFsHeader::parse(&exefs).unwrap();
        let got: Vec<_> = header
            .entries
            .iter()
            .map(|e| (e.name.as_str(), e.offset, e.size))
            .collect();
        assert_eq!(
            got,
            [
                (".code", 0, 0x2F4),
                ("banner", 0x400, 0x10),
                ("icon", 0x600, 0x36C0)
            ]
        );
        assert_eq!(
            header.entries[2].hash,
            <[u8; 32]>::from(Sha256::digest([3u8; 0x36C0]))
        );
        assert_eq!(&exefs[0x1A0..0x1C0], &header.entries[2].hash[..]);
        assert!(
            header.find("icon").unwrap().uses_original_key()
                && !header.find(".code").unwrap().uses_original_key()
        );
    }

    #[test]
    fn exefs_layout_aligns_and_round_trips() {
        let files = [
            (".code".to_string(), 0x201),
            ("icon".to_string(), 0x36C0),
            ("banner".to_string(), 0x10),
        ];
        let header = ExeFsHeader::layout(&files).unwrap();
        let offsets: Vec<u32> = header.entries.iter().map(|e| e.offset).collect();
        assert_eq!(offsets, [0, 0x400, 0x3C00]);
        let hashes = [[1u8; 32], [2u8; 32], [3u8; 32]];
        let parsed = ExeFsHeader::parse(&header.to_bytes(&hashes)).unwrap();
        let names: Vec<&[u8]> = parsed.entries.iter().map(|e| e.name_bytes()).collect();
        assert_eq!(names, [b".code".as_slice(), b"icon", b"banner"]);
        assert_eq!(parsed.entries[2].hash, [3u8; 32]);
        assert_eq!(parsed.entries[1].size, 0x36C0);
    }

    #[test]
    fn exefs_layout_refuses_nine_files_and_empty_files() {
        let nine: Vec<(String, u32)> = (0..9).map(|i| (format!("f{i}"), 1)).collect();
        assert!(ExeFsHeader::layout(&nine).is_err());
        assert!(ExeFsHeader::layout(&[("icon".to_string(), 0)]).is_err());
        assert!(ExeFsHeader::layout(&[("toolongname".to_string(), 1)]).is_err());
    }

    #[test]
    fn reserved_bytes_are_not_entries() {
        let mut exefs = build_exefs(&[(".firm", &[9u8; 4])]);
        exefs[0x80..0x88].copy_from_slice(b"ghost\0\0\0");
        exefs[0x8C] = 0x10; // what a 10-entry parser would read as the size of entry 8
        assert_eq!(ExeFsHeader::parse(&exefs).unwrap().entries.len(), 1);
    }

    #[test]
    fn misplaced_entries_are_errors() {
        let mut exefs = build_exefs(&[(".code", &[1u8; 0x10]), ("icon", &[3u8; 0x10])]);
        exefs[0x18] = 0x10; // icon at 0x210 instead of 0x200
        assert_eq!(
            ExeFsHeader::parse(&exefs).unwrap_err(),
            FormatError::BadValue {
                what: "ExeFS file offsets"
            }
        );
        let mut first = build_exefs(&[(".code", &[1u8; 0x10])]);
        first[9] = 0x02; // first entry at 0x200 instead of 0
        assert_eq!(
            ExeFsHeader::parse(&first).unwrap_err(),
            FormatError::BadValue {
                what: "ExeFS first entry"
            }
        );
    }

    #[test]
    fn entry_names_are_display_safe() {
        let header = ExeFsHeader::parse(&build_exefs(&[(".co\x1bde", &[1u8; 4])])).unwrap();
        assert_eq!(
            (
                header.entries[0].name.as_str(),
                header.entries[0].name_bytes()
            ),
            (".co?de", &b".co\x1bde"[..])
        );
    }
}
