//! CitrusTool-Text: the game text of an unpacked project. It reads and writes LibMessageStudio
//! files (MSBT, UMSBT), shows their messages as markup, checks that a line fits the game's text
//! box, and searches, exports and imports the text. Front ends hold no format logic; they call
//! this crate.

pub mod bcfnt;
pub mod lms;
pub mod markup;
pub mod measure;
pub mod profile;
#[doc(hidden)]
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
}

impl TextError {
    pub(crate) fn format(what: &'static str, why: impl Into<String>) -> TextError {
        TextError::Format {
            what,
            why: why.into(),
        }
    }
}
