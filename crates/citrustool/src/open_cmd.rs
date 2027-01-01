//! Opening an input file by the kind `detect` finds, for every command that reads one.

use std::path::Path;

use anyhow::{Result, anyhow, bail};
use citrus_core::detect::{FileKind, detect};
use citrus_core::io::FileSource;
use citrus_core::keys::KeySet;
use citrus_core::output::Cancel;
use citrus_core::reader::{CciReader, CiaReader, NcchReader};
use citrus_core::verify::{VerifyReport, verify_cci, verify_cia, verify_ncch};

/// An input file CitrusTool can work on.
pub(crate) enum Opened {
    Cia(CiaReader<FileSource>),
    Ncch(NcchReader<FileSource>),
    Cci(CciReader<FileSource>),
}

fn open_source(path: &Path) -> Result<FileSource> {
    FileSource::open(path).map_err(|err| anyhow!("cannot open {}: {err}", path.display()))
}

/// The kind of the file at `path` when CitrusTool supports it; otherwise an error naming what
/// the file is. Called before the keys are loaded, so a wrong file gets no key notes.
pub(crate) fn supported_kind(path: &Path) -> Result<FileKind> {
    if path.join(citrus_core::project::MANIFEST).is_file() {
        bail!(
            "{} is an unpacked project, not a title: `citrustool files --changed` lists what is \
             changed in it, and `citrustool build` checks what it builds",
            path.display()
        );
    }
    if path.is_dir() {
        bail!("{} is a folder, not a title", path.display());
    }
    match detect(&open_source(path)?)? {
        Some(kind @ (FileKind::Cro | FileKind::Smdh)) => {
            bail!("{}: {kind} files are not supported yet", path.display())
        }
        Some(kind) => Ok(kind),
        None => bail!("{}: not a file type CitrusTool knows", path.display()),
    }
}

/// Whether `kind` is extracted into a project (CIA, NCCH, CCI) rather than a plain folder.
pub(crate) fn is_container(kind: FileKind) -> bool {
    matches!(kind, FileKind::Cia | FileKind::Ncch | FileKind::Ncsd)
}

/// Opens the file at `path`, which [`supported_kind`] found to be `kind`.
pub(crate) fn open_as(path: &Path, kind: FileKind, keys: &KeySet) -> Result<Opened> {
    let source = open_source(path)?;
    Ok(match kind {
        FileKind::Cia => Opened::Cia(CiaReader::open(source)?),
        FileKind::Ncch => Opened::Ncch(NcchReader::open(source, keys)?),
        FileKind::Ncsd => Opened::Cci(CciReader::open(source)?),
        other => bail!("{}: {other} files are not supported yet", path.display()),
    })
}

/// Opens the input at `path` for a command, loading its keys with `load` in between: a CIA is read
/// before the keys (so a broken file gets its error without key notes), an NCCH needs them to open.
pub(crate) fn open_input<K>(
    path: &Path,
    load: impl FnOnce() -> Result<K>,
    key_set: impl Fn(&K) -> &KeySet,
) -> Result<(Opened, K)> {
    match supported_kind(path)? {
        FileKind::Cia => {
            let cia = CiaReader::open(open_source(path)?)?;
            Ok((Opened::Cia(cia), load()?))
        }
        FileKind::Ncsd => {
            let cci = CciReader::open(open_source(path)?)?;
            Ok((Opened::Cci(cci), load()?))
        }
        kind => {
            let keys = load()?;
            let opened = open_as(path, kind, key_set(&keys))?;
            Ok((opened, keys))
        }
    }
}

/// Verifies an opened CIA or NCCH; `keys` are the ones it was opened with.
pub(crate) fn verify_opened(
    opened: &Opened,
    keys: &KeySet,
    cancel: &Cancel,
) -> Result<VerifyReport> {
    Ok(match opened {
        Opened::Cia(cia) => verify_cia(cia, keys, cancel)?,
        Opened::Ncch(ncch) => verify_ncch(ncch, cancel)?,
        Opened::Cci(cci) => verify_cci(cci, keys, cancel)?,
    })
}

/// Verifies the CIA or NCCH at `path`.
pub(crate) fn verify_path(path: &Path, keys: &KeySet, cancel: &Cancel) -> Result<VerifyReport> {
    let kind = supported_kind(path)?;
    verify_opened(&open_as(path, kind, keys)?, keys, cancel)
}
