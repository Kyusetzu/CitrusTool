//! The error type of the read path.

use std::io;

use crate::crypto::CryptoError;
use crate::formats::FormatError;
use crate::keys::KeyName;

/// Why reading a container failed.
///
/// No variant carries key bytes or personal ticket fields, so every message is safe to show.
#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    #[error(transparent)]
    Format(#[from] FormatError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error("cannot read {what}: {source}")]
    Io {
        what: &'static str,
        source: io::Error,
    },
    #[error("{what} is {size:#X} bytes, more than the limit of {cap:#X}")]
    TooLarge {
        what: &'static str,
        size: u64,
        cap: u64,
    },
    #[error("missing keys: {}", names(keys))]
    MissingKeys { keys: Vec<KeyName> },
    /// The key set has a seed for the title, but it fails the NCCH's seed check.
    #[error(
        "the seed for {title_id:016X} does not belong to this title; seeddb.bin holds a different one"
    )]
    WrongSeed { title_id: u64 },
    #[error(
        "{what} did not decrypt correctly; check {} or the file is damaged",
        names(keys)
    )]
    WrongKey {
        what: &'static str,
        keys: Vec<KeyName>,
    },
}

/// Key names joined with ", ".
pub(crate) fn names(keys: &[KeyName]) -> String {
    keys.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}
