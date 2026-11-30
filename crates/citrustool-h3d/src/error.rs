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
}

impl H3dError {
    pub(crate) fn format(what: &'static str, why: impl Into<String>) -> H3dError {
        H3dError::Format {
            what,
            why: why.into(),
        }
    }
}
