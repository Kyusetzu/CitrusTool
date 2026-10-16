//! `build`: an unchanged project back into its CIA, bit for bit.

use crate::error::ReadError;
use crate::formats::FormatError;
use crate::output::OutputError;

/// Why `build` stopped. Nothing was written when it returns one.
#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    #[error(transparent)]
    Read(#[from] ReadError),
    #[error(transparent)]
    Output(#[from] OutputError),
    #[error("citrus.toml cannot be read: {0}")]
    Manifest(String),
    #[error("{path} was changed; building changed projects comes in M4")]
    Modified { path: String },
    #[error("the rebuilt CIA differs from the source; this is a bug, please report it")]
    NotIdentical,
    #[error("cancelled")]
    Cancelled,
}

impl From<FormatError> for BuildError {
    fn from(err: FormatError) -> BuildError {
        BuildError::Read(err.into())
    }
}
