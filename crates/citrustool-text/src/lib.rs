//! CitrusTool-Text: the game text of an unpacked project. It reads and writes LibMessageStudio
//! files (MSBT, UMSBT), shows their messages as markup, checks that a line fits the game's text
//! box, and searches, exports and imports the text. Front ends hold no format logic; they call
//! this crate.

pub mod bcfnt;
pub mod byml;
pub mod checks;
pub mod course;
pub mod csv_io;
pub mod diff;
pub mod flow;
pub mod gfcodes;
pub mod gftext;
pub mod lms;
pub mod markup;
pub mod measure;
pub mod msbp;
pub mod plain;
pub mod profile;
pub mod project;
pub mod search;
pub mod section;
pub mod table;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;

use thiserror::Error;

/// What went wrong while reading or writing game text.
#[derive(Debug, Error)]
pub enum TextError {
    /// The bytes are not the format they claim to be, or end too early.
    #[error("{what}: {why}")]
    Format { what: &'static str, why: String },
    /// A format feature this crate does not handle (for example a big-endian MSBT).
    #[error("{0} is not supported")]
    Unsupported(String),
    /// Reading or writing a file failed.
    #[error("{}: {source}", .path.display())]
    Io {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
    /// Writing a file failed (the target stays as it was).
    #[error(transparent)]
    Output(#[from] citrus_core::output::OutputError),
    /// The folder is not an unpacked project.
    #[error("{0}")]
    Project(String),
    /// A path that is not one of the project's text files.
    #[error("{0} is not a text file of the project")]
    NotText(String),
    /// A message holds characters its file's encoding cannot store.
    #[error("{part}, message {index}: the file stores only Latin-1 characters")]
    Encoding { part: String, index: usize },
    /// Restoring needs the original, and there is none.
    #[error("{0} was never saved by CitrusTool-Text; there is no original to restore")]
    NoOriginal(String),
}

impl TextError {
    pub(crate) fn format(what: &'static str, why: impl Into<String>) -> TextError {
        TextError::Format {
            what,
            why: why.into(),
        }
    }
}

impl From<citrustool_archive::ArchiveError> for TextError {
    fn from(e: citrustool_archive::ArchiveError) -> TextError {
        TextError::Project(e.to_string())
    }
}
