//! Homebrew: a CXI from an ARM ELF, without RSF (makerom's `-elf` path with built-in settings).

pub mod cxi;
pub mod exheader;

use std::path::Path;

use crate::build::BuildError;
use crate::extract::{ExtractError, ExtractSummary, extract_ncch_file};
use crate::keys::KeySet;
use crate::output::Cancel;
use crate::reader::NcchReader;

pub use cxi::{CxiInput, HOMEBREW_LOGO, Logo, build_cxi};
pub use exheader::{DEFAULT_PROGRAM_ID, DEFAULT_STACK_SIZE};

/// Why [`new_project`] failed.
#[derive(Debug, thiserror::Error)]
pub enum NewError {
    #[error(transparent)]
    Build(#[from] BuildError),
    #[error(transparent)]
    Extract(#[from] ExtractError),
}

/// Builds the CXI of `input` and extracts it into the project folder `target`, as `extract` would
/// extract that CXI from a file named `source_name`. An existing `target` is replaced only with
/// `force`, and never when it holds one of `inputs` (the files and folders `input` was read from);
/// nothing is written when building fails.
pub fn new_project(
    input: &CxiInput,
    source_name: &str,
    target: &Path,
    inputs: &[&Path],
    force: bool,
    cancel: &Cancel,
) -> Result<ExtractSummary, NewError> {
    let cxi = build_cxi(input, cancel)?;
    let reader = NcchReader::open(cxi, &KeySet::new()).map_err(ExtractError::from)?;
    Ok(extract_ncch_file(
        &reader,
        source_name,
        target,
        inputs,
        force,
        cancel,
    )?)
}
