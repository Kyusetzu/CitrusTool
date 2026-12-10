//! What goes wrong while reading a BCH.

use thiserror::Error;

use crate::Slot;

/// A BCH that cannot be read as the survey's layout says.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum H3dError {
    /// The bytes do not start with `BCH\0`.
    #[error("not a BCH file")]
    NotBch,
    /// A compat value whose header layout the samples do not show.
    #[error("BCH compat {0:#04x} is not known")]
    Compat(u8),
    /// A field, section or item that lies outside the file or breaks the layout.
    #[error("BCH {what}: {why}")]
    Format { what: &'static str, why: String },
    /// A relocation entry whose position or value lies outside its section.
    #[error("BCH relocation {index} (flag {flag}): {why}")]
    Relocation { index: usize, flag: u8, why: String },
    /// A slot whose layout the survey has not proven for this compat value
    /// ([`crate::support`]).
    #[error("BCH compat {compat:#04x}: {slot:?} not read yet")]
    NotReadYet { compat: u8, slot: Slot },
    /// A patch that would write outside the BCH's extent.
    #[error("BCH patch of {len} bytes at {at:#x} lies outside the extent ({extent:#x} bytes)")]
    Outside {
        at: usize,
        len: usize,
        extent: usize,
    },
    /// Data growth in a compat value whose growth model the survey has not proven (§12.6 holds
    /// for 0x22 only).
    #[error("compat 0x{compat:02x} cannot grow yet")]
    NoGrowth { compat: u8 },
    /// A 0x22 file with flag-4 values equal to the old data length: whether they mean the
    /// extended data's start (and grow) or the data's end (and stay) is not settled (§12.6).
    #[error(
        "BCH growth refused: {count} flag-4 value(s) equal the data length, and whether such a \
         value means the start of the extended data or the end of the data is not settled"
    )]
    DataEndPointer { count: usize },
    /// Growth that the survey's growth model does not cover for this file or request.
    #[error("BCH growth refused: {why}")]
    GrowthRefused { why: String },
}

impl H3dError {
    pub(crate) fn format(what: &'static str, why: impl Into<String>) -> H3dError {
        H3dError::Format {
            what,
            why: why.into(),
        }
    }
}
