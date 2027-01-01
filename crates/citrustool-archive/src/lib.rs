//! CitrusTool-Archive: the containers Game Freak's 3DS games keep their files in. GARC archives
//! (versions 0x0400 and 0x0600) with their sub-files, the small two-letter packs found inside GARC
//! entries, DARC, SARC, NARC, OBT, BG4, RZPK, LCPK, GF model packs, 2D bundles, FARC, LZ chains, LZ10, LZ11, Yaz0, CX LH and BLZ (Nintendo's LZ77
//! variants), NDCF, zlib, CPK and CRILAYLA (CRI's, with their `@UTF` tables), one container model over them ([`container`]) and the addresses that
//! name a file inside them, nested up to eight levels.
//!
//! Readers bound every count and size by the length of what they read; a GARC is read table by
//! table and rewritten by streaming its untouched data, never loaded whole.

pub mod address;
pub mod bg4;
pub mod blz;
pub mod bundle2d;
pub mod camelot;
pub mod container;
pub mod cpk;
pub mod crilayla;
pub mod darc;
pub mod farc;
pub mod garc;
pub mod gfmodel;
pub mod lcpk;
pub mod lh;
pub mod lz10;
pub mod lz11;
pub mod lzchain;
pub mod members;
pub mod narc;
pub mod ndcf;
pub mod nested;
pub mod obt;
pub mod pack;
pub mod rzpk;
pub mod sarc;
#[cfg(feature = "test-support")]
pub mod testing;
pub mod utf;
pub mod verdicts;
mod walk_cache;
pub mod wrap;
pub mod writing;
pub mod yaz0;
pub mod zlib;

pub use address::{Address, format, parse};
pub use container::{Kind, MAX_DEPTH, Member};
pub use garc::{Entry, Garc, Sub, read_sub, read_tables, rewrite};
pub use pack::{Pack, pack, pack_head, rebuild_pack, rebuilt_len};

use thiserror::Error;

/// What went wrong while reading or writing an archive.
#[derive(Debug, Error)]
pub enum ArchiveError {
    /// The bytes are not the format they claim to be, or end too early.
    #[error("{what}: {why}")]
    Format { what: &'static str, why: String },
    /// An address names no member there, or a member that holds no container to go into.
    #[error("{0}")]
    Missing(String),
    /// A format feature this crate does not handle.
    #[error("{0} is not supported")]
    Unsupported(String),
    /// Reading the source or writing the result failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// The caller asked to stop.
    #[error("cancelled")]
    Cancelled,
}

impl ArchiveError {
    pub(crate) fn format(what: &'static str, why: impl Into<String>) -> ArchiveError {
        ArchiveError::Format {
            what,
            why: why.into(),
        }
    }
}
