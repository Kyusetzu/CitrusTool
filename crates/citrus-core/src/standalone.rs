//! Files ctrtool reads on their own that are not projects: a standalone ExeFS, RomFS or FIRM is
//! shown, checked and extracted into a plain folder with ctrtool's file names.

use std::io;
use std::path::Path;

use crate::error::ReadError;
use crate::extract::{ExtractError, Out};
use crate::formats::exefs::{EXEFS_HEADER_LEN, ExeFsHeader};
use crate::io::{ReadAt, Window, copy_range, read_bounded};
use crate::output::{Cancel, DirWriter};
use crate::project::exefs_file_name;
use crate::reader::CheckOutcome;
use crate::verify::{Finding, FindingKind, VerifyReport};

/// What a plain extract wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlainSummary {
    pub files: usize,
    pub bytes: u64,
}

/// The file table of the standalone ExeFS in `source`.
pub fn inspect_exefs<S: ReadAt + ?Sized>(source: &S) -> Result<ExeFsHeader, ReadError> {
    let header = read_bounded(
        source,
        0,
        EXEFS_HEADER_LEN,
        EXEFS_HEADER_LEN,
        "ExeFS header",
    )?;
    Ok(ExeFsHeader::parse(&header)?)
}

/// `Err(Interrupted)` reads as a cancel; everything else passes through.
fn cancelled(cancel: &Cancel, err: ReadError) -> ExtractError {
    if cancel.is_cancelled() {
        ExtractError::Cancelled
    } else {
        err.into()
    }
}

/// SHA-256 of `len` bytes at `offset`, streamed.
pub(crate) fn hash_of<S: ReadAt + ?Sized>(
    source: &S,
    offset: u64,
    len: u64,
    what: &'static str,
    cancel: &Cancel,
) -> Result<[u8; 32], ReadError> {
    copy_range(source, offset, len, &mut io::sink(), cancel)
        .map_err(|source| ReadError::Io { what, source })
}

/// Each ExeFS file with whether its hash matches.
fn exefs_checks<S: ReadAt + ?Sized>(
    source: &S,
    cancel: &Cancel,
) -> Result<Vec<(String, std::ops::Range<u64>, bool)>, ReadError> {
    let header = inspect_exefs(source)?;
    let mut checks = Vec::new();
    for entry in &header.entries {
        let range = entry.data_range();
        // the file must lie inside the source
        Window::new(source, range.start, range.end - range.start, "ExeFS file")?;
        let hash = hash_of(
            source,
            range.start,
            range.end - range.start,
            "ExeFS",
            cancel,
        )?;
        checks.push((entry.name.clone(), range, hash == entry.hash));
    }
    Ok(checks)
}

/// Checks every file of the standalone ExeFS in `source` against its hash.
pub fn verify_exefs<S: ReadAt + ?Sized>(
    source: &S,
    cancel: &Cancel,
) -> Result<VerifyReport, ReadError> {
    let mut report = VerifyReport {
        signatures: Vec::new(),
        hashes: Vec::new(),
        findings: Vec::new(),
    };
    for (name, _, good) in exefs_checks(source, cancel)? {
        let region = format!("ExeFS {name}");
        if good {
            report.hashes.push((region, CheckOutcome::Good));
        } else {
            report.findings.push(Finding {
                kind: FindingKind::Hash,
                message: format!("{region}: hash does not match"),
            });
            report
                .hashes
                .push((region, CheckOutcome::Bad { suspect: vec![] }));
        }
    }
    Ok(report)
}

/// Extracts the standalone ExeFS in `source` into the new folder `target`: every file raw under
/// ctrtool's name (`.code` → `code.bin`), after every hash checked out.
pub fn extract_exefs_file<S: ReadAt + ?Sized>(
    source: &S,
    target: &Path,
    inputs: &[&Path],
    cancel: &Cancel,
) -> Result<PlainSummary, ExtractError> {
    let checks = exefs_checks(source, cancel).map_err(|err| cancelled(cancel, err))?;
    if let Some((name, _, _)) = checks.iter().find(|(_, _, good)| !good) {
        return Err(ExtractError::CheckFailed {
            region: format!("ExeFS {name}"),
            suspect: vec![],
        });
    }
    let mut out = Out::new(DirWriter::create(target, inputs, false)?, cancel);
    for (name, range, _) in &checks {
        let file = Window::new(source, range.start, range.end - range.start, "ExeFS file")?;
        out.copy_blob(&exefs_file_name(name)?, &file)?;
    }
    out.check_cancel()?;
    let summary = PlainSummary {
        files: out.files,
        bytes: out.bytes,
    };
    out.writer.commit()?;
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::ncch::build_exefs;

    fn exefs() -> Vec<u8> {
        build_exefs(&[(".code", &[0xC0; 0x5F4][..]), ("icon", &[0x1C; 0x36C0][..])])
    }

    #[test]
    fn exefs_extracts_raw_files() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out");
        let summary = extract_exefs_file(&exefs()[..], &target, &[], &Cancel::default()).unwrap();
        assert_eq!(summary.files, 2);
        assert_eq!(
            std::fs::read(target.join("code.bin")).unwrap(),
            vec![0xC0; 0x5F4]
        );
        assert_eq!(
            std::fs::read(target.join("icon.bin")).unwrap(),
            vec![0x1C; 0x36C0]
        );
    }

    #[test]
    fn exefs_bad_hash_is_refused_and_writes_nothing() {
        let mut bytes = exefs();
        bytes[0x200] ^= 1;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out");
        let err = extract_exefs_file(&bytes[..], &target, &[], &Cancel::default()).unwrap_err();
        assert!(err.to_string().contains(".code"), "{err}");
        assert!(!target.exists());
    }

    #[test]
    fn verify_exefs_names_each_file() {
        let mut bytes = exefs();
        let report = verify_exefs(&bytes[..], &Cancel::default()).unwrap();
        let names: Vec<&str> = report.hashes.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["ExeFS .code", "ExeFS icon"]);
        assert!(report.ok());
        bytes[0x200] ^= 1;
        let report = verify_exefs(&bytes[..], &Cancel::default()).unwrap();
        assert_eq!(report.findings.len(), 1);
        assert_eq!(report.findings[0].kind, FindingKind::Hash);
    }
}
