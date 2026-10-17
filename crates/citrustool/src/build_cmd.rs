//! `citrustool build`: a project back into its CIA or NCCH.

use std::io::{self, Write};
use std::path::Path;

use anyhow::Result;
use citrus_core::build::{
    CryptoMode, build_cia, build_modified_cia, build_modified_ncch_file, build_ncch_file,
};
use citrus_core::keys::KeySet;
use citrus_core::output::Cancel;
use citrus_core::project::{Container, LoadedProject, MANIFEST};
use citrus_core::verify::VerifyReport;

use crate::keys_cmd::{OptionalKeys, optional_keys};
use crate::open_cmd::verify_path;
use crate::verify_cmd::{VerifyFailed, render_report};

/// The flags of `citrustool build`.
#[derive(Debug, Clone, Copy, Default)]
pub struct BuildOptions {
    pub force: bool,
    pub no_verify: bool,
    pub no_crypto: bool,
    pub keep_crypto: bool,
}

/// Verifies the CIA or NCCH just built at `output`. A cancel now still exits as cancelled, but
/// the message says that the output itself is complete.
fn verify_built(output: &Path, keys: &KeySet, cancel: &Cancel) -> Result<VerifyReport> {
    match verify_path(output, keys, cancel) {
        Ok(report) => Ok(report),
        Err(err) if cancel.is_cancelled() => Err(err.context(format!(
            "{} is complete, but its verification was cancelled",
            output.display()
        ))),
        Err(err) => Err(err),
    }
}

/// Names the OS and editor files `load` skipped, on stderr.
pub(crate) fn note_ignored(project: &LoadedProject) {
    let ignored = &project.ignored;
    if !ignored.is_empty() {
        let plural = if ignored.len() == 1 { "" } else { "s" };
        eprintln!(
            "note: ignored {} OS or editor file{plural}: {}",
            ignored.len(),
            ignored.join(", ")
        );
    }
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
    note_ignored(&loaded);
    let mode = if options.no_crypto || (!loaded.is_unchanged() && !options.keep_crypto) {
        Some(CryptoMode::NoCrypto)
    } else if loaded.is_unchanged() {
        None
    } else {
        Some(CryptoMode::KeepCrypto)
    };

    // An unencrypted build needs no keys: without a usable key file it is still built.
    let OptionalKeys {
        keys: key_set,
        file: key_file,
    } = optional_keys(
        keys,
        mode != Some(CryptoMode::NoCrypto),
        "an unencrypted build needs none",
    )?;
    let manifest = project.join(MANIFEST);
    let mut inputs: Vec<&Path> = vec![&manifest];
    if let Some(key_file) = &key_file {
        inputs.push(key_file);
    }

    let force = options.force;
    let summary = match (loaded.manifest.container, mode) {
        (Container::Cia, None) => build_cia(&loaded, &key_set, output, &inputs, force, &cancel)?,
        (Container::Cia, Some(mode)) => {
            build_modified_cia(&loaded, mode, &key_set, output, &inputs, force, &cancel)?
        }
        (Container::Ncch, None) => {
            build_ncch_file(&loaded, &key_set, output, &inputs, force, &cancel)?
        }
        (Container::Ncch, Some(mode)) => {
            build_modified_ncch_file(&loaded, mode, &key_set, output, &inputs, force, &cancel)?
        }
        (Container::Cci, _) => {
            return Err(anyhow::anyhow!(
                "building CCI projects is not supported yet"
            ));
        }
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
    let report = verify_built(output, &key_set, &cancel)?;
    out.write_all(render_report(&report).as_bytes())?;
    if report.ok() {
        Ok(())
    } else {
        Err(VerifyFailed(report.findings.len()).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use citrus_core::test_support::cia::{CiaSpec, build_cia};
    use citrus_core::test_support::ncch::dummy_keys;

    #[test]
    fn cancelled_verification_says_the_cia_was_built() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.cia");
        let keys = dummy_keys();
        let cia = build_cia(&CiaSpec::sample_with_romfs(&keys, false), &keys);
        std::fs::write(&path, cia).unwrap();
        let cancel = Cancel::default();
        cancel.cancel();
        let err = verify_built(&path, &keys, &cancel).unwrap_err();
        assert_eq!(
            err.to_string(),
            format!(
                "{} is complete, but its verification was cancelled",
                path.display()
            )
        );
        assert!(crate::is_cancelled(&err));
    }
}
