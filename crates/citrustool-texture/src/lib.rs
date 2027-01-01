//! CitrusTool-Texture: the textures of an unpacked project. It decodes and encodes the 3DS GPU's
//! (PICA200) texture formats, reads and writes the files that hold them (CGFX `.bcres`, BCLIM,
//! DARC archives, LZ11), and exports and imports them as a folder of PNG files. It also reads,
//! draws, animates and patches layouts (BCLYT, BCLAN, with BCFNT for their text). Front ends hold
//! no format logic; they call this crate.

pub mod apng;
pub mod bcfnt;
pub mod bch;
pub mod cbmd;
pub mod cgfx;
pub mod clim;
pub mod combine;
pub mod ctpk;
pub mod darc;
pub mod etc1;
pub mod flim;
pub mod folder;
pub mod gftex;
pub mod inspect;
pub mod layout;
pub mod layout_anim;
pub mod layout_draw;
pub mod layout_patch;
pub mod layout_project;
pub mod lz11;
pub mod pattern;
pub mod pica;
pub mod project;
pub mod ptcl;
pub mod smdh;
#[cfg(any(test, feature = "test-support"))]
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
    /// A path that is not one of the project's texture files.
    #[error("{0} is not a texture file of this project")]
    NotTexture(String),
    /// A PNG that cannot be read or written.
    #[error("{0}")]
    Png(String),
    /// An import that failed after it had changed some files.
    #[error(
        "{source}. Files changed before that: {written}; `citrustool files --changed` lists them"
    )]
    Partly {
        written: usize,
        source: Box<TextureError>,
    },
    /// The action was cancelled.
    #[error("cancelled")]
    Cancelled,
}

impl From<citrustool_h3d::H3dError> for TextureError {
    fn from(e: citrustool_h3d::H3dError) -> TextureError {
        TextureError::format("BCH", e.to_string())
    }
}

impl From<citrustool_archive::lz10::LzError> for TextureError {
    fn from(e: citrustool_archive::lz10::LzError) -> TextureError {
        TextureError::format("LZ10", e.0)
    }
}

impl From<citrustool_archive::yaz0::Yaz0Error> for TextureError {
    fn from(e: citrustool_archive::yaz0::Yaz0Error) -> TextureError {
        TextureError::format("Yaz0", e.0)
    }
}

impl From<citrustool_archive::lh::LhError> for TextureError {
    fn from(e: citrustool_archive::lh::LhError) -> TextureError {
        TextureError::format("CX LH", e.0)
    }
}

impl From<citrustool_archive::blz::BlzError> for TextureError {
    fn from(e: citrustool_archive::blz::BlzError) -> TextureError {
        TextureError::format("BLZ", e.0)
    }
}

impl From<citrustool_archive::lz11::Lz11Error> for TextureError {
    fn from(e: citrustool_archive::lz11::Lz11Error) -> TextureError {
        TextureError::format("LZ11", e.0)
    }
}

impl TextureError {
    /// Whether the user stopped it, also after some files were changed.
    pub fn is_cancelled(&self) -> bool {
        match self {
            TextureError::Cancelled => true,
            TextureError::Partly { source, .. } => source.is_cancelled(),
            _ => false,
        }
    }

    pub(crate) fn format(what: &'static str, why: impl Into<String>) -> TextureError {
        TextureError::Format {
            what,
            why: why.into(),
        }
    }
}

impl From<citrustool_archive::ArchiveError> for TextureError {
    fn from(e: citrustool_archive::ArchiveError) -> TextureError {
        TextureError::Project(e.to_string())
    }
}
