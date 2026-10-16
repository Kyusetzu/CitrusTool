//! Parsers for Nintendo 3DS container formats.

pub mod exefs;
pub mod firm;
pub mod ncch;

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
