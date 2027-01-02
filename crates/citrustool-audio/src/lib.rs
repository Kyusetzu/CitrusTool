//! CitrusTool-Audio: the music streams (BCSTM) and the sound archive's waves (BCSAR → CWAR →
//! CWAV) of an unpacked project. It decodes and encodes DSP-ADPCM with its own encoder, reads and
//! writes the files that hold the audio, converts WAV, FLAC, OGG and MP3 for import, and exports
//! and imports a folder of WAV files. Front ends hold no format logic; they call this crate.

pub mod acb;
pub mod adx;
pub mod awb;
pub mod bank;
mod bin;
pub mod cri;
pub mod csar;
pub mod cstm;
pub mod cwar;
pub mod cwav;
pub mod decode;
pub mod dsp;
pub mod edit;
pub mod fast;
pub mod folder;
pub mod golf;
pub mod hca;
pub mod ima;
pub mod inspect;
pub mod loose;
pub mod midi;
pub mod moflex;
pub mod project;
pub mod resample;
pub mod score;
pub mod seq;
pub mod sf2;
pub mod spectrum;
pub mod synth;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;
pub mod wav;

use thiserror::Error;

/// What went wrong while reading or writing audio.
#[derive(Debug, Error)]
pub enum AudioError {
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
    /// A path or name that is not one of the project's audio items.
    #[error("{0} is not an audio item of this project")]
    NotAudio(String),
    /// Audio that cannot be used as it is (channels, length, a file that cannot be decoded).
    #[error("{0}")]
    Audio(String),
    /// An import that stopped after it had changed some files.
    #[error(
        "{source}. Files changed before that: {written}; `citrustool files --changed` lists them"
    )]
    Partly {
        written: usize,
        source: Box<AudioError>,
    },
    /// The action was cancelled.
    #[error("cancelled")]
    Cancelled,
}

impl AudioError {
    /// Whether the user stopped it, also after some files were changed.
    pub fn is_cancelled(&self) -> bool {
        match self {
            AudioError::Cancelled => true,
            AudioError::Partly { source, .. } => source.is_cancelled(),
            _ => false,
        }
    }

    /// Whether the sound at hand cannot go in, while others may: not so for a full disk.
    pub(crate) fn of_the_sound(&self) -> bool {
        !matches!(
            self,
            AudioError::Io { .. }
                | AudioError::Output(_)
                | AudioError::Partly { .. }
                | AudioError::Cancelled
        )
    }

    pub(crate) fn format(what: &'static str, why: impl Into<String>) -> AudioError {
        AudioError::Format {
            what,
            why: why.into(),
        }
    }
}

impl From<citrustool_archive::ArchiveError> for AudioError {
    fn from(e: citrustool_archive::ArchiveError) -> AudioError {
        match e {
            citrustool_archive::ArchiveError::Io(source) => AudioError::Io {
                path: "the archive".into(),
                source,
            },
            e => AudioError::Project(e.to_string()),
        }
    }
}
