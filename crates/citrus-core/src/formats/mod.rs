//! Parsers for Nintendo 3DS container formats.

pub mod blz;
pub mod cia;
pub mod cro;
pub mod crr;
pub mod elf;
pub mod es;
pub mod exefs;
pub mod exheader;
pub mod firm;
pub mod ivfc;
pub mod ncch;
pub mod ncsd;
pub mod patch;
pub mod romfs;
pub mod romfs_write;
pub mod ticket;
pub mod tmd;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FormatError {
    #[error("{what} needs {needed} bytes but only {actual} are available")]
    TooShort {
        what: &'static str,
        needed: usize,
        actual: usize,
    },
    #[error("{what} has no valid magic")]
    BadMagic { what: &'static str },
    #[error("NCCH format version {version} is not supported")]
    UnsupportedNcchVersion { version: u16 },
    #[error("NCCH crypto method {method:#04x} is not supported here")]
    UnsupportedCrypto { method: u8 },
    #[error("{what} points outside the file")]
    OutOfBounds { what: &'static str },
    #[error("ExeFS has no file named {name}")]
    MissingExeFsFile { name: String },
    #[error("{what} has an invalid size field")]
    BadSizeField { what: &'static str },
    #[error("FIRM has no ARM9 section")]
    MissingArm9Section,
    #[error("{what} has an invalid value")]
    BadValue { what: &'static str },
    #[error("{what} do not match")]
    Mismatch { what: &'static str },
    #[error("{what} hash does not match")]
    HashMismatch { what: &'static str },
    #[error("{what} is not supported yet")]
    Unsupported { what: &'static str },
    #[error("the file is not a {format} file")]
    WrongFormat { format: &'static str },
    #[error("the name {path:?} cannot be written safely")]
    UnsafeName { path: String },
    #[error("{path:?} differs from a sibling only in letter case")]
    CaseCollision { path: String },
}

/// Returns `data[start..start + len]`, or `OutOfBounds` when the range leaves `data`.
pub(crate) fn sub_slice<'a>(
    data: &'a [u8],
    start: usize,
    len: usize,
    what: &'static str,
) -> Result<&'a [u8], FormatError> {
    start
        .checked_add(len)
        .and_then(|end| data.get(start..end))
        .ok_or(FormatError::OutOfBounds { what })
}

/// Returns the first `needed` bytes of `data`, or `TooShort`.
pub(crate) fn header_bytes<'a>(
    data: &'a [u8],
    needed: usize,
    what: &'static str,
) -> Result<&'a [u8], FormatError> {
    data.get(..needed).ok_or(FormatError::TooShort {
        what,
        needed,
        actual: data.len(),
    })
}

pub(crate) fn read_u16_be(bytes: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes(bytes[offset..offset + 2].try_into().expect("two bytes"))
}

pub(crate) fn read_u32_be(bytes: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes(bytes[offset..offset + 4].try_into().expect("four bytes"))
}

pub(crate) fn read_u64_be(bytes: &[u8], offset: usize) -> u64 {
    u64::from_be_bytes(bytes[offset..offset + 8].try_into().expect("eight bytes"))
}

/// A fixed-size text field from a file, safe to display: it ends at the first NUL, and every
/// byte outside printable ASCII (0x20-0x7E) becomes `?`, so no control sequence reaches a terminal.
pub fn ascii_field(bytes: &[u8]) -> String {
    bytes
        .iter()
        .take_while(|&&b| b != 0)
        .map(|&b| {
            if (0x20..=0x7E).contains(&b) {
                b as char
            } else {
                '?'
            }
        })
        .collect()
}

pub(crate) fn read_u16_le(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().expect("two bytes"))
}

pub(crate) fn read_u32_le(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("four bytes"))
}

pub(crate) fn read_u64_le(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().expect("eight bytes"))
}

pub(crate) fn read_array16(bytes: &[u8], offset: usize) -> [u8; 16] {
    bytes[offset..offset + 16]
        .try_into()
        .expect("sixteen bytes")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_field_stops_at_nul_and_hides_control_characters() {
        assert_eq!(ascii_field(b"CTR-P-EC6P\0\0\0\0\0\0"), "CTR-P-EC6P");
        assert_eq!(ascii_field(b"a\x1b[2Jb\x7f\xff"), "a?[2Jb??");
    }
}
