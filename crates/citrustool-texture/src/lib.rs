//! CitrusTool-Texture: the textures of an unpacked project. It decodes and encodes the 3DS GPU's
//! (PICA200) texture formats, reads and writes the files that hold them (CGFX `.bcres`, BCLIM,
//! DARC archives, LZ11), and exports and imports them as a folder of PNG files. Front ends hold
//! no format logic; they call this crate.

pub mod cgfx;
pub mod clim;
pub mod darc;
pub mod etc1;
pub mod lz11;
pub mod pica;
#[doc(hidden)]
pub mod testing;

use thiserror::Error;

/// What went wrong while reading or writing textures.
#[derive(Debug, Error)]
pub enum TextureError {
    /// The bytes are not the format they claim to be, or end too early.
    #[error("{what}: {why}")]
    Format { what: &'static str, why: String },
    /// A format feature this crate does not handle.
    #[error("{0} is not supported")]
    Unsupported(String),
}

impl TextureError {
    pub(crate) fn format(what: &'static str, why: impl Into<String>) -> TextureError {
        TextureError::Format {
            what,
            why: why.into(),
        }
    }
}
