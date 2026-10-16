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
    let parsed = load_own_key_file(&key_file)?;
    io::stderr().write_all(render_warnings(&parsed.warnings).as_bytes())?;

    let cancel = Cancel::default();
    let handler = cancel.clone();
    ctrlc::set_handler(move || handler.cancel())
        .map_err(|err| anyhow!("cannot install the Ctrl+C handler: {err}"))?;

    let name = file
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let summary = extract_cia(
        &cia,
        &parsed.keys,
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
