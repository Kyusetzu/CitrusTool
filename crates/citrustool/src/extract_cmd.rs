//! `citrustool extract`: a CIA into a project folder.

use std::io::{self, Write};
use std::path::Path;

use anyhow::{Result, anyhow};
use citrus_core::extract::extract_cia;
use citrus_core::io::FileSource;
use citrus_core::output::Cancel;
use citrus_core::reader::CiaReader;

use crate::keys_cmd::{load_own_key_file, render_warnings, resolve_key_file};

/// `citrustool extract`: unpacks the CIA at `file` into the new folder `output`.
///
/// Ctrl+C or SIGTERM cancels the extraction; nothing is left behind then.
pub fn run_extract(file: &Path, output: &Path, keys: Option<&Path>, force: bool) -> Result<()> {
    let source =
        FileSource::open(file).map_err(|err| anyhow!("cannot open {}: {err}", file.display()))?;
    let cia = CiaReader::open(source)?;
    let key_file = resolve_key_file(keys)?;
    // Without --keys a missing key file is fine: an unencrypted CIA needs none, and an encrypted
    // one fails before anything is written, naming the keys it needs.
    let key_set = if keys.is_none() && !key_file.exists() {
        eprintln!(
            "note: no key file at {}; only unencrypted CIAs can be extracted",
            key_file.display()
        );
        citrus_core::keys::KeySet::new()
    } else {
        let parsed = load_own_key_file(&key_file)?;
        io::stderr().write_all(render_warnings(&parsed.warnings).as_bytes())?;
        parsed.keys
    };

    let cancel = Cancel::default();
    crate::signals::install(&cancel)?;

    let name = file
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let summary = extract_cia(
        &cia,
        &key_set,
        &name,
        output,
        &[file, &key_file],
        force,
        &cancel,
    )?;
    writeln!(
        io::stdout(),
        "extracted {} contents ({} files, {} bytes) to {}",
        summary.contents,
        summary.files,
        summary.bytes,
        output.display()
    )?;
    Ok(())
}
