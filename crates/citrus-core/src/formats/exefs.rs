//! ExeFS header parsing and file lookup.

use super::{FormatError, header_bytes, read_u32_le, sub_slice};

const HEADER_LEN: usize = 0x200;
const ENTRY_LEN: usize = 16;
const MAX_ENTRIES: usize = 10;
const NAME_LEN: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExeFsEntry {
    pub name: String,
    /// Offset from the end of the ExeFS header.
    pub offset: u32,
    pub size: u32,
}

/// Parses the file table of an ExeFS; unused (all-zero name) entries are skipped.
pub fn parse_exefs_header(exefs: &[u8]) -> Result<Vec<ExeFsEntry>, FormatError> {
    let header = header_bytes(exefs, HEADER_LEN, "ExeFS header")?;
    Ok(header
        .chunks_exact(ENTRY_LEN)
        .take(MAX_ENTRIES)
        .filter(|entry| entry[0] != 0)
        .map(|entry| {
            let name_bytes = &entry[..NAME_LEN];
            let name_len = name_bytes.iter().position(|&b| b == 0).unwrap_or(NAME_LEN);
            ExeFsEntry {
                name: String::from_utf8_lossy(&name_bytes[..name_len]).into_owned(),
                offset: read_u32_le(entry, 8),
                size: read_u32_le(entry, 12),
            }
        })
        .collect())
}

/// Returns the data of the ExeFS file `name`.
pub fn exefs_file<'a>(exefs: &'a [u8], name: &str) -> Result<&'a [u8], FormatError> {
    let entry = parse_exefs_header(exefs)?
        .into_iter()
        .find(|entry| entry.name == name)
        .ok_or_else(|| FormatError::MissingExeFsFile {
            name: name.to_string(),
        })?;
    let start = usize::try_from(entry.offset)
        .ok()
        .and_then(|offset| offset.checked_add(HEADER_LEN))
        .ok_or(FormatError::OutOfBounds { what: "ExeFS file" })?;
    let size =
        usize::try_from(entry.size).map_err(|_| FormatError::OutOfBounds { what: "ExeFS file" })?;
    sub_slice(exefs, start, size, "ExeFS file")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::FormatError;

    fn exefs_with_firm() -> Vec<u8> {
        let mut exefs = vec![0u8; 0x400];
        exefs[..5].copy_from_slice(b".firm");
        exefs[12..16].copy_from_slice(&4u32.to_le_bytes());
        exefs[0x200..0x204].copy_from_slice(&[1, 2, 3, 4]);
        exefs
    }

    #[test]
    fn missing_exefs_file_is_named() {
        let exefs = exefs_with_firm();
        assert_eq!(parse_exefs_header(&exefs).unwrap().len(), 1);
        assert_eq!(exefs_file(&exefs, ".firm").unwrap(), &[1, 2, 3, 4]);
        assert_eq!(
            exefs_file(&exefs, ".code"),
            Err(FormatError::MissingExeFsFile {
                name: ".code".into()
            })
        );
    }
}
