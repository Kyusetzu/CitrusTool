//! `citrustool extract`: a CIA or NCCH into a project folder.

use std::path::Path;

use anyhow::Result;
use citrus_core::extract::{extract_cci, extract_cia, extract_ncch_file};
use citrus_core::output::Cancel;

use crate::keys_cmd::{OptionalKeys, optional_keys};
use crate::open_cmd::{Opened, is_container, open_input, supported_kind};

/// `citrustool extract`: unpacks the CIA or NCCH at `file` into the new folder `output`.
///
/// Ctrl+C or SIGTERM cancels the extraction; nothing is left behind then.
pub fn run_extract(file: &Path, output: &Path, keys: Option<&Path>, force: bool) -> Result<()> {
    let cancel = Cancel::default();
    crate::signals::install(&cancel)?;
    crate::ops::print(crate::ops::extract(file, output, keys, force, &cancel)?)
}

/// What `citrustool extract` does and prints.
pub(crate) fn extract_text(
    file: &Path,
    output: &Path,
    keys: Option<&Path>,
    force: bool,
    cancel: &Cancel,
) -> Result<String> {
    let kind = supported_kind(file)?;
    if !is_container(kind) {
        crate::plain_cmd::note_unused_keys(keys, kind);
        return crate::plain_cmd::extract(file, kind, output, force, cancel);
    }
    // Without --keys a missing key file is fine: an unencrypted title needs none, and an encrypted
    // one fails before anything is written, naming the keys it needs.
    let (
        opened,
        OptionalKeys {
            keys: key_set,
            file: key_file,
        },
    ) = open_input(
        file,
        || optional_keys(keys, false, "only unencrypted titles can be extracted"),
        |keys| &keys.keys,
    )?;
    let mut inputs: Vec<&Path> = vec![file];
    if let Some(key_file) = &key_file {
        inputs.push(key_file);
    }

    let name = file
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let summary = match opened {
        Opened::Cia(cia) => extract_cia(&cia, &key_set, &name, output, &inputs, force, cancel)?,
        Opened::Ncch(ncch) => extract_ncch_file(&ncch, &name, output, &inputs, force, cancel)?,
        Opened::Cci(cci) => extract_cci(&cci, &key_set, &name, output, &inputs, force, cancel)?,
    };
    Ok(format!(
        "extracted {} contents ({} files, {} bytes) to {}\n",
        summary.contents,
        summary.files,
        summary.bytes,
        output.display()
    ))
}
