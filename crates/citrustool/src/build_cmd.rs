//! `citrustool build`: a project back into its CIA or NCCH.

use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Result, bail};
use citrus_core::build::{
    CciBuildOptions, CryptoMode, build_cci_file, build_cci_from_cia_project, build_cia,
    build_cia_from_project, build_modified_cci_file, build_modified_cia, build_modified_ncch_file,
    build_ncch_file,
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
    /// Build a CCI project as an installable CIA instead of a CCI.
    pub as_cia: bool,
    /// Build a CIA project of a game as a CCI instead of a CIA.
    pub as_cci: bool,
    /// Nobody said what to build: the output's name may.
    pub by_name: bool,
    /// Write a CCI project's kept tail as the fill byte instead.
    pub drop_cci_tail: bool,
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

/// Moves the problems of `report` to its notes, as ones the source already had.
fn inherit(report: &mut VerifyReport) {
    let found = std::mem::take(&mut report.findings);
    report.notes.extend(
        found
            .into_iter()
            .map(|f| format!("the source has this too: {}: {}", f.kind, f.message)),
    );
}

/// What the name of the output says a `container` project is to become, where that is not its own
/// kind: a CIA is built, anything else is refused, since a file named for another kind than it is
/// fails wherever it goes next.
fn kind_by_name(container: Container, output: &Path) -> Result<bool> {
    let ending = output
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase());
    let (own, other) = match (container, ending.as_deref()) {
        (Container::Cci | Container::Ncch, Some("cia")) => return Ok(true),
        (Container::Cia, Some("3ds" | "cci")) => (".cia", "--as cci for a game card image"),
        (Container::Cia, Some("cxi" | "cfa")) => (".cia", "`citrustool info` to look inside"),
        (Container::Cci, Some("cxi" | "cfa")) => (".3ds", "--as cia for a CIA"),
        (Container::Ncch, Some("3ds" | "cci")) => (".cxi", "--as cia for a CIA"),
        _ => return Ok(false),
    };
    bail!(
        "this project builds a {} and {} names another kind: call it {own}, or use {other}",
        container.name().to_uppercase(),
        output.display()
    )
}

/// Names the OS and editor files `load` skipped, on stderr.
pub(crate) fn note_ignored(project: &LoadedProject) {
    let ignored = &project.ignored;
    if !ignored.is_empty() {
        let plural = if ignored.len() == 1 { "" } else { "s" };
        crate::notes::note(format!(
            "note: ignored {} OS or editor file{plural}: {}",
            ignored.len(),
            ignored.join(", ")
        ));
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
    crate::ops::print(crate::ops::build(project, output, keys, options, &cancel)?)
}

/// What `citrustool build` does and prints, and the failure it then exits with.
pub(crate) fn build_outcome(
    project: &Path,
    output: &Path,
    keys: Option<&Path>,
    mut options: BuildOptions,
    cancel: &Cancel,
) -> Result<(String, Option<anyhow::Error>)> {
    let loaded = LoadedProject::load(project, cancel)?;
    note_ignored(&loaded);
    if options.by_name {
        options.as_cia = kind_by_name(loaded.manifest.container, output)?;
    }
    if options.drop_cci_tail && loaded.manifest.container != Container::Cci {
        bail!("--drop-cci-tail needs a CCI project");
    }
    // a CIA holds partitions only, so --as cia leaves the tail out anyway
    let drops_tail = options.drop_cci_tail
        && !options.as_cia
        && loaded
            .manifest
            .cci
            .as_ref()
            .is_some_and(|cci| cci.tail.is_some());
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
        match mode {
            Some(CryptoMode::NoCrypto) => false,
            // as the original was: one that is not encrypted takes none
            Some(CryptoMode::KeepCrypto) | None => loaded.needs_keys(),
        },
        if mode == Some(CryptoMode::NoCrypto) {
            "an unencrypted build needs none"
        } else {
            "the project is not encrypted, so the build needs none"
        },
    )?;
    let manifest = project.join(MANIFEST);
    let mut inputs: Vec<&Path> = vec![&manifest];
    if let Some(key_file) = &key_file {
        inputs.push(key_file);
    }

    let force = options.force;
    if options.as_cia && !matches!(loaded.manifest.container, Container::Cci | Container::Ncch) {
        bail!("--as cia needs a CCI or NCCH project");
    }
    if options.as_cci && loaded.manifest.container != Container::Cia {
        bail!("--as cci needs a CIA project");
    }
    let summary = match (loaded.manifest.container, mode) {
        (Container::Cia, mode) if options.as_cci => {
            build_cci_from_cia_project(&loaded, mode, &key_set, output, &inputs, force, cancel)?
        }
        (Container::Cci | Container::Ncch, mode) if options.as_cia => {
            build_cia_from_project(&loaded, mode, &key_set, output, &inputs, force, cancel)?
        }
        (Container::Cia, None) => build_cia(&loaded, &key_set, output, &inputs, force, cancel)?,
        (Container::Cia, Some(mode)) => {
            build_modified_cia(&loaded, mode, &key_set, output, &inputs, force, cancel)?
        }
        (Container::Ncch, None) => {
            build_ncch_file(&loaded, &key_set, output, &inputs, force, cancel)?
        }
        (Container::Ncch, Some(mode)) => {
            build_modified_ncch_file(&loaded, mode, &key_set, output, &inputs, force, cancel)?
        }
        (Container::Cci, None) => build_cci_file(
            &loaded, drops_tail, &key_set, output, &inputs, force, cancel,
        )?,
        (Container::Cci, Some(mode)) => build_modified_cci_file(
            &loaded,
            CciBuildOptions {
                mode,
                drop_tail: options.drop_cci_tail,
            },
            &key_set,
            output,
            &inputs,
            force,
            cancel,
        )?,
    };
    let mut out = String::new();
    let crypto = |mode: CryptoMode| match mode {
        CryptoMode::NoCrypto => "unencrypted",
        CryptoMode::KeepCrypto if !loaded.needs_keys() => "unencrypted like the original",
        CryptoMode::KeepCrypto => "encrypted like the original",
    };
    let converted = if options.as_cia && loaded.manifest.container == Container::Ncch {
        Some("a CIA from the NCCH")
    } else if options.as_cia {
        Some("a CIA from the CCI")
    } else if options.as_cci {
        Some("a CCI from the CIA")
    } else {
        None
    };
    match (mode, converted) {
        (None, None) if drops_tail => writeln!(
            out,
            "built {} ({} bytes), rebuilt without the data after the last partition",
            output.display(),
            summary.bytes
        )?,
        (None, None) => writeln!(
            out,
            "built {} ({} bytes), identical to the source",
            output.display(),
            summary.bytes
        )?,
        (mode, converted) => {
            if let Some(converted) = converted {
                writeln!(
                    out,
                    "built {} ({} bytes) as {converted}, {}",
                    output.display(),
                    summary.bytes,
                    mode.map_or("NCCHs unchanged from the source", crypto)
                )?;
            } else {
                writeln!(
                    out,
                    "built {} ({} bytes), modified, {}",
                    output.display(),
                    summary.bytes,
                    crypto(mode.expect("only identical builds have no mode"))
                )?;
            }
            if drops_tail {
                writeln!(
                    out,
                    "the data after the last partition is left out (--drop-cci-tail)"
                )?;
            }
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
        return Ok((out, None));
    }
    let mut report = match verify_built(output, &key_set, cancel) {
        Ok(report) => report,
        // the file is built; its report text stays, the failure follows it
        Err(err) => return Ok((out, Some(err))),
    };
    // An unchanged build writes the source's bytes again (its blobs are checked against the
    // manifest's hashes; a dropped tail is only noted by verify), so every problem it finds the
    // source had as well: noted, not failed.
    if mode.is_none() && converted.is_none() {
        inherit(&mut report);
    }
    out.push_str(&render_report(&report));
    let failure = (!report.ok()).then(|| VerifyFailed(report.findings.len()).into());
    Ok((out, failure))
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
