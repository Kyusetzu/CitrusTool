//! Composed readers: a CIA down to its contents, an NCCH down to its regions.

pub mod check;
pub mod cia;
pub mod ivfc;
pub mod ncch;
pub mod signatures;

pub use check::{CheckOutcome, CheckedRegion, HashCheck, check_ncch};
pub use cia::CiaReader;
pub use ncch::{ExeFsReader, NcchReader};
