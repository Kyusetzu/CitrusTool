//! Files ctrtool reads on their own that are not projects: a standalone ExeFS, RomFS or FIRM is
//! shown, checked and extracted into a plain folder with ctrtool's file names.

use std::io;
use std::path::Path;

use crate::detect::FileKind;
use crate::error::ReadError;
use crate::extract::{ExtractError, Out, write_romfs_tree};
use crate::formats::FormatError;
use crate::formats::exefs::{EXEFS_HEADER_LEN, ExeFsHeader};
use crate::formats::ivfc::{IvfcHeader, IvfcLayout};
use crate::formats::romfs::{MAX_ROMFS_META, RomFsHeader, RomFsTree};
use crate::io::{ReadAt, Window, copy_range, read_bounded};
use crate::output::{Cancel, DirWriter};
use crate::project::exefs_file_name;
use crate::reader::CheckOutcome;
use crate::reader::ivfc::verify_ivfc;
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

/// What `info` shows of a standalone RomFS or IVFC image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RomFsSummary {
    /// (logical offset, size) of the three IVFC levels; `None` for a raw RomFS.
    pub ivfc_levels: Option<Vec<(u64, u64)>>,
    pub dirs: usize,
    pub files: usize,
    pub bytes: u64,
}

/// Extracts the standalone RomFS (`kind` `RomFs`) or IVFC-wrapped RomFS (`Ivfc`, every level hash
/// checked first) in `source` into the new folder `target`: the tree at the folder's root, as
/// ctrtool's `--romfsdir` writes it.
pub fn extract_romfs_file<S: ReadAt + ?Sized>(
    source: &S,
    kind: FileKind,
    target: &Path,
    inputs: &[&Path],
    cancel: &Cancel,
) -> Result<PlainSummary, ExtractError> {
    let write = |data: &dyn ReadAt| -> Result<PlainSummary, ExtractError> {
        let mut out = Out::new(DirWriter::create(target, inputs, false)?, cancel);
        write_romfs_tree(data, "", &mut out)?;
        out.check_cancel()?;
        let summary = PlainSummary {
            files: out.files,
            bytes: out.bytes,
        };
        out.writer.commit()?;
        Ok(summary)
    };
    match kind {
        FileKind::Ivfc => {
            let ivfc = verify_ivfc(source, cancel).map_err(|err| cancelled(cancel, err))?;
            write(ivfc.data())
        }
        FileKind::RomFs => write(&source),
        _ => Err(FormatError::WrongFormat { format: "RomFS" }.into()),
    }
}

/// The RomFS tables of `data` (level 3).
fn romfs_tree<D: ReadAt + ?Sized>(data: &D) -> Result<RomFsTree, ReadError> {
    let head = read_bounded(data, 0, 0x28, 0x28, "RomFS header")?;
    let data_offset = u64::from(RomFsHeader::parse(&head)?.data_offset);
    let meta = read_bounded(data, 0, data_offset, MAX_ROMFS_META, "RomFS metadata")?;
    Ok(RomFsTree::parse(&meta)?)
}

/// Checks a standalone RomFS or IVFC image: every IVFC level hash, then the RomFS tables.
pub fn verify_romfs_file<S: ReadAt + ?Sized>(
    source: &S,
    kind: FileKind,
    cancel: &Cancel,
) -> Result<VerifyReport, ReadError> {
    let mut report = VerifyReport {
        signatures: Vec::new(),
        hashes: Vec::new(),
        findings: Vec::new(),
    };
    let tree = match kind {
        FileKind::Ivfc => match verify_ivfc(source, cancel) {
            Ok(ivfc) => {
                report.hashes.push(("IVFC".to_string(), CheckOutcome::Good));
                romfs_tree(ivfc.data())
            }
            Err(err @ ReadError::Format(FormatError::HashMismatch { .. })) => {
                report
                    .hashes
                    .push(("IVFC".to_string(), CheckOutcome::Bad { suspect: vec![] }));
                report.findings.push(Finding {
                    kind: FindingKind::Hash,
                    message: err.to_string(),
                });
                return Ok(report);
            }
            Err(err) if cancel.is_cancelled() => return Err(err),
            Err(err) => Err(err),
        },
        FileKind::RomFs => romfs_tree(source),
        _ => return Err(FormatError::WrongFormat { format: "RomFS" }.into()),
    };
    if let Err(err) = tree {
        report.findings.push(Finding {
            kind: FindingKind::Structure,
            message: format!("RomFS: {err}"),
        });
    }
    Ok(report)
}

/// The levels and tree size of a standalone RomFS or IVFC image (no hashes checked).
pub fn inspect_romfs_file<S: ReadAt + ?Sized>(
    source: &S,
    kind: FileKind,
) -> Result<RomFsSummary, ReadError> {
    let (levels, tree) = match kind {
        FileKind::Ivfc => {
            let head = read_bounded(source, 0, 0x60, 0x60, "IVFC header")?;
            let header = IvfcHeader::parse(&head)?;
            let layout = IvfcLayout::compute(&header)?;
            let level3 = Window::new(
                source,
                layout.data_offset,
                header.levels[2].size,
                "IVFC level 3",
            )?;
            let levels = header
                .levels
                .iter()
                .map(|level| (level.logical_offset, level.size))
                .collect();
            (Some(levels), romfs_tree(&level3)?)
        }
        FileKind::RomFs => (None, romfs_tree(source)?),
        _ => return Err(FormatError::WrongFormat { format: "RomFS" }.into()),
    };
    Ok(RomFsSummary {
        ivfc_levels: levels,
        dirs: tree.dirs.len().saturating_sub(1),
        files: tree.files.len(),
        bytes: tree.files.iter().map(|f| f.size).sum(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::ncch::build_exefs;
    use crate::test_support::romfs::{build_ivfc, build_romfs, sample_romfs_files};

    fn sample_files() -> Vec<(&'static str, Vec<u8>)> {
        sample_romfs_files()
    }

    fn level3() -> Vec<u8> {
        let files = sample_files();
        let refs: Vec<(&str, &[u8])> = files.iter().map(|(p, d)| (*p, d.as_slice())).collect();
        build_romfs(&refs)
    }

    fn assert_tree(target: &Path) {
        for (path, data) in sample_files() {
            assert_eq!(std::fs::read(target.join(path)).unwrap(), data, "{path}");
        }
        assert!(!target.join("romfs.toml").exists() && !target.join(".citrus").exists());
    }

    #[test]
    fn ivfc_extracts_the_tree() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out");
        let image = build_ivfc(&level3());
        extract_romfs_file(&image[..], FileKind::Ivfc, &target, &[], &Cancel::default()).unwrap();
        assert_tree(&target);
        let summary = inspect_romfs_file(&image[..], FileKind::Ivfc).unwrap();
        assert_eq!(summary.ivfc_levels.as_ref().map(Vec::len), Some(3));
        assert_eq!(summary.files, sample_files().len());
    }

    #[test]
    fn raw_romfs_extracts_the_tree() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out");
        extract_romfs_file(
            &level3()[..],
            FileKind::RomFs,
            &target,
            &[],
            &Cancel::default(),
        )
        .unwrap();
        assert_tree(&target);
    }

    #[test]
    fn unsafe_romfs_name_is_refused() {
        let image = build_romfs(&[("..", &b"x"[..])]);
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out");
        let result = extract_romfs_file(
            &image[..],
            FileKind::RomFs,
            &target,
            &[],
            &Cancel::default(),
        );
        assert!(result.is_err());
        assert!(!target.exists());
        assert!(!dir.path().join("x").exists());
    }

    #[test]
    fn flipped_level3_byte_is_an_ivfc_finding() {
        let mut image = build_ivfc(&level3());
        let at = image.len() - 0x10;
        image[at] ^= 1;
        let report = verify_romfs_file(&image[..], FileKind::Ivfc, &Cancel::default()).unwrap();
        assert!(!report.ok(), "{:?}", report);
        assert_eq!(report.findings[0].kind, FindingKind::Hash);
    }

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
