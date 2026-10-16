//! `citrustool build`: an unchanged project back into its CIA.

use std::io::{self, Write};
use std::path::Path;

use anyhow::{Result, anyhow};
use citrus_core::build::build_cia;
use citrus_core::io::FileSource;
use citrus_core::output::Cancel;
use citrus_core::project::{LoadedProject, MANIFEST};
use citrus_core::reader::CiaReader;
use citrus_core::verify::verify_cia;

use crate::keys_cmd::{load_own_key_file, render_warnings, resolve_key_file};
use crate::verify_cmd::{VerifyFailed, render_report};

/// `citrustool build`: builds the project at `project` into `output` and, unless `no_verify`,
/// verifies the result.
pub fn run_build(
    project: &Path,
    output: &Path,
    keys: Option<&Path>,
    force: bool,
    no_verify: bool,
) -> Result<()> {
    let key_file = resolve_key_file(keys)?;
    let parsed = load_own_key_file(&key_file)?;
    io::stderr().write_all(render_warnings(&parsed.warnings).as_bytes())?;
    let cancel = Cancel::default();
    let handler = cancel.clone();
    ctrlc::set_handler(move || handler.cancel())
        .map_err(|err| anyhow!("cannot install the Ctrl+C handler: {err}"))?;

    let loaded = LoadedProject::load(project, &cancel)?;
    let manifest = project.join(MANIFEST);
    let summary = build_cia(
        &loaded,
        &parsed.keys,
        output,
        &[&manifest, &key_file],
        force,
        &cancel,
    )?;
    writeln!(
        io::stdout(),
        "built {} ({} bytes), identical to the source",
        output.display(),
        summary.bytes
    )?;
    if no_verify {
        return Ok(());
    }
    let source = FileSource::open(output)
        .map_err(|err| anyhow!("cannot open {}: {err}", output.display()))?;
    let report = verify_cia(&CiaReader::open(source)?, &parsed.keys, &cancel)?;
    io::stdout().write_all(render_report(&report).as_bytes())?;
    if report.ok() {
        Ok(())
    } else {
        Err(VerifyFailed(report.findings.len()).into())
    }
}
