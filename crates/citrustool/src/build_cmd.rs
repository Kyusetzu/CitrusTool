//! `citrustool build`: a project back into its CIA.

use std::io::{self, Write};
use std::path::Path;

use anyhow::{Result, anyhow};
use citrus_core::build::{CryptoMode, build_cia, build_modified_cia};
use citrus_core::io::FileSource;
use citrus_core::keys::KeySet;
use citrus_core::output::Cancel;
use citrus_core::project::{LoadedProject, MANIFEST};
use citrus_core::reader::CiaReader;
use citrus_core::verify::verify_cia;

use crate::keys_cmd::{load_own_key_file, render_warnings, resolve_key_file};
use crate::verify_cmd::{VerifyFailed, render_report};

/// The flags of `citrustool build`.
#[derive(Debug, Clone, Copy, Default)]
pub struct BuildOptions {
    pub force: bool,
    pub no_verify: bool,
    pub no_crypto: bool,
    pub keep_crypto: bool,
}

/// `citrustool build`: builds the project at `project` into `output` and, unless
/// `options.no_verify`, verifies the result.
///
/// | project   | no flag            | `--no-crypto` | `--keep-crypto`   |
/// |-----------|--------------------|---------------|-------------------|
/// | unchanged | identical (M3)     | unencrypted   | identical (M3)    |
/// | changed   | unencrypted        | unencrypted   | original crypto   |
pub fn run_build(
    project: &Path,
    output: &Path,
    keys: Option<&Path>,
    options: BuildOptions,
) -> Result<()> {
    let cancel = Cancel::default();
    crate::signals::install(&cancel)?;
    let loaded = LoadedProject::load(project, &cancel)?;
    let mode = if options.no_crypto || (!loaded.is_unchanged() && !options.keep_crypto) {
        Some(CryptoMode::NoCrypto)
    } else if loaded.is_unchanged() {
        None
    } else {
        Some(CryptoMode::KeepCrypto)
    };

    // An unencrypted build needs no keys: a missing key file is fine then.
    let key_file = resolve_key_file(keys)?;
    let needs_keys = mode != Some(CryptoMode::NoCrypto);
    let key_set = if needs_keys || keys.is_some() || key_file.exists() {
        let parsed = load_own_key_file(&key_file)?;
        io::stderr().write_all(render_warnings(&parsed.warnings).as_bytes())?;
        parsed.keys
    } else {
        KeySet::new()
    };
    let manifest = project.join(MANIFEST);
    let mut inputs: Vec<&Path> = vec![&manifest];
    if key_file.exists() {
        inputs.push(&key_file);
    }

    let summary = match mode {
        None => build_cia(&loaded, &key_set, output, &inputs, options.force, &cancel)?,
        Some(mode) => build_modified_cia(
            &loaded,
            mode,
            &key_set,
            output,
            &inputs,
            options.force,
            &cancel,
        )?,
    };
    let mut out = io::stdout();
    match mode {
        None => writeln!(
            out,
            "built {} ({} bytes), identical to the source",
            output.display(),
            summary.bytes
        )?,
        Some(mode) => {
            let crypto = match mode {
                CryptoMode::NoCrypto => "unencrypted",
                CryptoMode::KeepCrypto => "encrypted like the original",
            };
            writeln!(
                out,
                "built {} ({} bytes), modified, {crypto}",
                output.display(),
                summary.bytes
            )?;
            if !summary.broken_signatures.is_empty() {
                writeln!(
                    out,
                    "signatures that no longer match: {}",
                    summary.broken_signatures.join(", ")
                )?;
                writeln!(
                    out,
                    "installing on a console needs signature patches (Luma3DS)"
                )?;
            }
        }
    }
    if options.no_verify {
        return Ok(());
    }
    let source = FileSource::open(output)
        .map_err(|err| anyhow!("cannot open {}: {err}", output.display()))?;
    let report = verify_cia(&CiaReader::open(source)?, &key_set, &cancel)?;
    out.write_all(render_report(&report).as_bytes())?;
    if report.ok() {
        Ok(())
    } else {
        Err(VerifyFailed(report.findings.len()).into())
    }
}
