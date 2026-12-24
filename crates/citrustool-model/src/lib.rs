//! CitrusTool-Model: the 3D models of an unpacked project. It reads CGFX models (geometry, skeleton,
//! materials with their texture maps and combiners) into a neutral form, draws them with its own
//! software renderer (no GPU needed), and exports them for model editors. Front ends hold no
//! format logic; they call this crate.

pub mod anim;
pub mod bch;
pub mod bch_write;
pub mod bin;
pub mod cgfx;
pub mod div;
pub mod export;
pub mod fog;
pub mod gfanim;
pub mod gfmodel;
pub mod gfmotion;
pub mod gltf_in;
pub mod ground;
pub mod image;
pub mod import;
pub mod inspect;
pub mod kcl;
pub mod light;
pub mod patch;
pub mod pose;
pub mod project;
pub mod render;
pub mod scene;
pub mod shader;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;

use thiserror::Error;

/// What went wrong while reading or writing models.
#[derive(Debug, Error)]
pub enum ModelError {
    /// The bytes are not the format they claim to be, or end too early.
    #[error("{what}: {why}")]
    Format { what: &'static str, why: String },
    /// Reading or writing a file failed.
    #[error("{}: {source}", .path.display())]
    Io {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
    /// Writing a file failed (the target stays as it was).
    #[error(transparent)]
    Output(#[from] citrus_core::output::OutputError),
    /// Textures that cannot be read.
    #[error(transparent)]
    Texture(#[from] citrustool_texture::TextureError),
    /// The folder is not an unpacked project.
    #[error("{0}")]
    Project(String),
    /// A path that is not one of the project's model files.
    #[error("{0} is not a model file of this project")]
    NotModel(String),
    /// A choice the export cannot do.
    #[error("{0}")]
    Export(String),
    /// The action was cancelled.
    #[error("cancelled")]
    Cancelled,
}

impl ModelError {
    pub(crate) fn format(what: &'static str, why: impl Into<String>) -> ModelError {
        ModelError::Format {
            what,
            why: why.into(),
        }
    }
}

impl From<citrustool_archive::ArchiveError> for ModelError {
    fn from(e: citrustool_archive::ArchiveError) -> ModelError {
        ModelError::Project(e.to_string())
    }
}
