//! The ExeFS header: up to 8 files with their SHA-256 hashes.

use std::ops::Range;

use super::{FormatError, ascii_field, header_bytes, read_u32_le, sub_slice};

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

/// Returns the data of the ExeFS file `name` from a plaintext ExeFS.
pub fn exefs_file<'a>(exefs: &'a [u8], name: &str) -> Result<&'a [u8], FormatError> {
    let header = ExeFsHeader::parse(exefs)?;
    let entry = header
        .find(name)
        .ok_or_else(|| FormatError::MissingExeFsFile {
            name: name.to_string(),
        })?;
    let range = entry.data_range();
    sub_slice(
        exefs,
        range.start as usize,
        entry.size as usize,
        "ExeFS file",
    )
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

    #[test]
    fn exefs_file_finds_firm() {
        let exefs = build_exefs(&[(".firm", &[1, 2, 3, 4])]);
        assert_eq!(exefs_file(&exefs, ".firm").unwrap(), &[1, 2, 3, 4]);
        assert_eq!(
            exefs_file(&exefs, ".code"),
            Err(FormatError::MissingExeFsFile {
                name: ".code".into()
            })
        );
    }
}
