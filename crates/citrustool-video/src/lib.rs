//! CitrusTool-Video: the pictures of a game's videos (MOFLEX with the Mobiclip codec), one by one
//! and as files other programs play. The container and the sound are read by CitrusTool-Audio.

mod avi;
pub mod film;
mod jpeg;
pub mod mobiclip;
pub mod picture;
pub mod save;
mod tables;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;

use thiserror::Error;

/// What went wrong while reading or writing a video.
#[derive(Debug, Error)]
pub enum VideoError {
    /// The pictures' data make no sense.
    #[error("video: {0}")]
    Damaged(String),
    /// Something this crate does not handle.
    #[error("{0} are not supported")]
    Unsupported(String),
    #[error(transparent)]
    Sound(#[from] citrustool_audio::AudioError),
    #[error("the video has no sound")]
    NoSound,
    #[error(transparent)]
    Output(#[from] citrus_core::output::OutputError),
    /// Reading or writing a file failed.
    #[error("{}: {source}", .path.display())]
    Io {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
    /// The action was cancelled.
    #[error("cancelled")]
    Cancelled,
}
