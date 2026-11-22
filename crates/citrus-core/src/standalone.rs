//! Files ctrtool reads on their own that are not projects: a standalone ExeFS, RomFS or FIRM is
//! shown, checked and extracted into a plain folder with ctrtool's file names.

use std::io;
use std::path::Path;

use crate::detect::FileKind;
use crate::error::ReadError;
use crate::extract::{ExtractError, Out, write_romfs_tree};
use crate::formats::FormatError;
use crate::formats::crr::{Crr, crr_signatures};
use crate::formats::exefs::{EXEFS_HEADER_LEN, ExeFsHeader};
use crate::formats::firm::{FirmHeader, FirmSignature, firm_signature};
use crate::formats::ivfc::{IvfcHeader, IvfcLayout};
use crate::formats::romfs::{MAX_ROMFS_META, RomFsHeader, RomFsTree};
use crate::io::{ReadAt, Window, copy_range, read_bounded};
use crate::output::{Cancel, DirWriter};
use crate::project::exefs_file_name;
use crate::reader::CheckOutcome;
use crate::reader::ivfc::verify_ivfc;
use crate::reader::signatures::{SignatureCheck, SignatureStatus};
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
        notes: Vec::new(),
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
        write_romfs_tree(data, "", false, &mut out)?;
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
    Ok(romfs_tables(data)?.1)
}

/// The file data offset and the tables of the RomFS `data` (level 3).
pub(crate) fn romfs_tables<D: ReadAt + ?Sized>(data: &D) -> Result<(u64, RomFsTree), ReadError> {
    let head = read_bounded(data, 0, 0x28, 0x28, "RomFS header")?;
    let data_offset = u64::from(RomFsHeader::parse(&head)?.data_offset);
    let meta = read_bounded(data, 0, data_offset, MAX_ROMFS_META, "RomFS metadata")?;
    Ok((data_offset, RomFsTree::parse(&meta)?))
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
        notes: Vec::new(),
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
        bytes: tree
            .files
            .iter()
            .fold(0u64, |sum, f| sum.saturating_add(f.size)),
    })
}

/// Everything `info` shows of a FIRM image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirmInfo {
    pub header: FirmHeader,
    pub signature: FirmSignature,
}

/// The header and signature state of the FIRM image in `source`.
pub fn inspect_firm<S: ReadAt + ?Sized>(source: &S) -> Result<FirmInfo, ReadError> {
    let header = read_bounded(source, 0, 0x200, 0x200, "FIRM header")?;
    Ok(FirmInfo {
        header: FirmHeader::parse(&header)?,
        signature: firm_signature(&header),
    })
}

/// Added to a FIRM section hash mismatch: the FIRM type is not in the header, and the NGC, NOR and
/// SD types store their sections encrypted with keys CitrusTool does not have.
pub const FIRM_TYPE_HINT: &str =
    "; if this is an NGC, NOR or SD FIRM, its sections are encrypted, which is not supported";

/// One present FIRM section and whether its hash matches.
struct SectionCheck {
    index: usize,
    address: u32,
    range: std::ops::Range<u64>,
    good: bool,
}

/// Each present FIRM section with whether its hash matches.
fn firm_checks<S: ReadAt + ?Sized>(
    source: &S,
    cancel: &Cancel,
) -> Result<Vec<SectionCheck>, ReadError> {
    let info = inspect_firm(source)?;
    let mut checks = Vec::new();
    for (i, range) in info.header.section_ranges(source.len())? {
        let hash = hash_of(source, range.start, range.end - range.start, "FIRM", cancel)?;
        let section = &info.header.sections[i];
        checks.push(SectionCheck {
            index: i,
            address: section.load_address,
            good: hash == section.hash,
            range,
        });
    }
    Ok(checks)
}

/// Checks a NAND FIRM image: every section hash and the header signature.
pub fn verify_firm<S: ReadAt + ?Sized>(
    source: &S,
    cancel: &Cancel,
) -> Result<VerifyReport, ReadError> {
    let info = inspect_firm(source)?;
    let mut report = VerifyReport {
        signatures: vec![SignatureCheck {
            object: "FIRM header".to_string(),
            status: match info.signature {
                FirmSignature::Valid => SignatureStatus::Valid,
                FirmSignature::Sighax => SignatureStatus::Sighax,
                FirmSignature::Invalid => SignatureStatus::Invalid,
            },
        }],
        hashes: Vec::new(),
        findings: Vec::new(),
        notes: Vec::new(),
    };
    match firm_checks(source, cancel) {
        Ok(checks) => {
            for check in checks {
                let region = format!("FIRM section {}", check.index);
                if check.good {
                    report.hashes.push((region, CheckOutcome::Good));
                } else {
                    report.findings.push(Finding {
                        kind: FindingKind::Hash,
                        message: format!("{region}: hash does not match{FIRM_TYPE_HINT}"),
                    });
                    report
                        .hashes
                        .push((region, CheckOutcome::Bad { suspect: vec![] }));
                }
            }
        }
        Err(err) if cancel.is_cancelled() => return Err(err),
        Err(err) => report.findings.push(Finding {
            kind: FindingKind::Structure,
            message: err.to_string(),
        }),
    }
    Ok(report)
}

/// Extracts every section of the NAND FIRM image in `source` into the new folder `target` as
/// `firm_<i>_<address>.bin` (ctrtool's names), after every section hash checked out.
pub fn extract_firm<S: ReadAt + ?Sized>(
    source: &S,
    target: &Path,
    inputs: &[&Path],
    cancel: &Cancel,
) -> Result<PlainSummary, ExtractError> {
    let checks = firm_checks(source, cancel).map_err(|err| cancelled(cancel, err))?;
    if let Some(bad) = checks.iter().find(|check| !check.good) {
        return Err(ExtractError::FirmSectionHash { index: bad.index });
    }
    let mut out = Out::new(DirWriter::create(target, inputs, false)?, cancel);
    for check in &checks {
        let range = &check.range;
        let section = Window::new(source, range.start, range.end - range.start, "FIRM section")?;
        out.copy_blob(
            &format!("firm_{}_{:08x}.bin", check.index, check.address),
            &section,
        )?;
    }
    out.check_cancel()?;
    let summary = PlainSummary {
        files: out.files,
        bytes: out.bytes,
    };
    out.writer.commit()?;
    Ok(summary)
}

/// The fields of the standalone CRR in `source`.
pub fn inspect_crr<S: ReadAt + ?Sized>(source: &S) -> Result<Crr, ReadError> {
    let bytes = read_bounded(source, 0, source.len(), CRR_CAP, "CRR")?;
    Ok(Crr::parse(&bytes)?)
}

/// Largest CRR read: retail CRRs are 0x1000 bytes per 0x80 hashes.
pub const CRR_CAP: u64 = 0x10_0000;

/// Checks the standalone CRR in `source`: its geometry and both signatures.
pub fn verify_crr<S: ReadAt + ?Sized>(source: &S) -> Result<VerifyReport, ReadError> {
    let bytes = read_bounded(source, 0, source.len(), CRR_CAP, "CRR")?;
    let mut report = VerifyReport {
        signatures: Vec::new(),
        hashes: Vec::new(),
        findings: Vec::new(),
        notes: Vec::new(),
    };
    match crr_signatures(&bytes) {
        Ok(checks) => report.signatures.extend(checks),
        Err(err) => report.findings.push(Finding {
            kind: FindingKind::Structure,
            message: format!("CRR: {err}"),
        }),
    }
    Ok(report)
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

    /// A FIRM with section 0 (ARM9, NDMA) at 0x200 and section 1 (ARM11, XDMA) at 0x300.
    fn firm() -> Vec<u8> {
        use sha2::{Digest, Sha256};
        let mut image = vec![0u8; 0x380];
        image[..4].copy_from_slice(b"FIRM");
        image[0x08..0x0C].copy_from_slice(&0x1FF8_0000u32.to_le_bytes());
        image[0x0C..0x10].copy_from_slice(&0x0800_6000u32.to_le_bytes());
        image[0x200..0x300].fill(0xA9);
        image[0x300..0x380].fill(0xB1);
        for (i, (offset, address, size, method)) in [
            (0x200u32, 0x0800_6000u32, 0x100u32, 0u32),
            (0x300, 0x1FF0_0000, 0x80, 1),
        ]
        .into_iter()
        .enumerate()
        {
            let at = 0x40 + 0x30 * i;
            image[at..at + 4].copy_from_slice(&offset.to_le_bytes());
            image[at + 4..at + 8].copy_from_slice(&address.to_le_bytes());
            image[at + 8..at + 12].copy_from_slice(&size.to_le_bytes());
            image[at + 12..at + 16].copy_from_slice(&method.to_le_bytes());
            let range = offset as usize..(offset + size) as usize;
            let hash = Sha256::digest(&image[range]);
            image[at + 16..at + 48].copy_from_slice(&hash);
        }
        image
    }

    #[test]
    fn firm_sections_extract_with_ctrtool_names() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out");
        let summary = extract_firm(&firm()[..], &target, &[], &Cancel::default()).unwrap();
        assert_eq!(summary.files, 2);
        assert_eq!(
            std::fs::read(target.join("firm_0_08006000.bin")).unwrap(),
            vec![0xA9; 0x100]
        );
        assert_eq!(
            std::fs::read(target.join("firm_1_1ff00000.bin")).unwrap(),
            vec![0xB1; 0x80]
        );
        let report = verify_firm(&firm()[..], &Cancel::default()).unwrap();
        assert!(report.ok(), "{:?}", report.findings);
        assert_eq!(report.signatures[0].object, "FIRM header");
        assert_eq!(report.signatures[0].status, SignatureStatus::Invalid);
    }

    #[test]
    fn section_past_the_end_is_refused() {
        let mut image = firm();
        image[0x40 + 0x30 + 8..0x40 + 0x30 + 12].copy_from_slice(&0x1000u32.to_le_bytes());
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out");
        let err = extract_firm(&image[..], &target, &[], &Cancel::default()).unwrap_err();
        assert!(err.to_string().contains("section 1"), "{err}");
        assert!(!target.exists());
        assert!(verify_firm(&image[..], &Cancel::default()).is_ok_and(|r| !r.ok()));
    }

    #[test]
    fn section_hash_mismatch_is_a_finding() {
        let mut image = firm();
        image[0x210] ^= 1;
        let report = verify_firm(&image[..], &Cancel::default()).unwrap();
        assert_eq!(report.findings.len(), 1, "{:?}", report.findings);
        assert_eq!(report.findings[0].kind, FindingKind::Hash);
        // the type is not in the header: an encrypted NGC/NOR/SD FIRM looks exactly like this
        assert!(
            report.findings[0].message.contains("NGC, NOR or SD"),
            "{:?}",
            report.findings
        );
        let dir = tempfile::tempdir().unwrap();
        let err =
            extract_firm(&image[..], &dir.path().join("out"), &[], &Cancel::default()).unwrap_err();
        assert!(err.to_string().contains("NGC, NOR or SD"), "{err}");
    }

    #[test]
    fn section_inside_the_header_is_refused() {
        let mut image = firm();
        image[0x40..0x44].copy_from_slice(&0x100u32.to_le_bytes());
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out");
        let err = extract_firm(&image[..], &target, &[], &Cancel::default()).unwrap_err();
        assert!(err.to_string().contains("section 0"), "{err}");
        assert!(!target.exists());
        let report = verify_firm(&image[..], &Cancel::default()).unwrap();
        assert_eq!(report.findings[0].kind, FindingKind::Structure);
    }

    #[test]
    fn sighax_signature_is_named() {
        let mut image = firm();
        image[0x100..0x200].copy_from_slice(&crate::pki::FIRM_NAND_SIGHAX_SIGNATURE);
        let report = verify_firm(&image[..], &Cancel::default()).unwrap();
        assert_eq!(report.signatures[0].status, SignatureStatus::Sighax);
        assert!(report.signatures[0].status.to_string().contains("sighax"));
        assert_eq!(
            inspect_firm(&image[..]).unwrap().signature,
            FirmSignature::Sighax
        );
    }

    #[test]
    fn embedded_firm_key_is_full_size() {
        assert_eq!(crate::pki::FIRM_NAND_MODULUS.len(), 256);
        assert!(crate::pki::FIRM_NAND_MODULUS[0] & 0x80 != 0);
    }

    #[test]
    fn standalone_crr_verifies_its_geometry_and_signatures() {
        let crr = crate::formats::crr::tests::build_crr(2);
        let report = verify_crr(&crr[..]).unwrap();
        assert!(report.ok(), "{:?}", report.findings);
        assert_eq!(report.signatures.len(), 2);
        assert_eq!(inspect_crr(&crr[..]).unwrap().num_hash, 2);
        let mut bad = crr.clone();
        bad[0x354..0x358].copy_from_slice(&0x100u32.to_le_bytes());
        let report = verify_crr(&bad[..]).unwrap();
        assert_eq!(report.findings.len(), 1);
        assert_eq!(report.findings[0].kind, FindingKind::Structure);
    }

    #[test]
    fn huge_romfs_file_sizes_do_not_overflow_info() {
        let mut image = build_romfs(&[("a", &b"x"[..]), ("b", &b"y"[..])]);
        let (_, tree) = romfs_tables(&image[..]).unwrap();
        assert_eq!(tree.files.len(), 2);
        // the file table holds (parent, sibling, data offset u64, size u64, ...); find both sizes
        let head = &image[..0x28];
        // file metadata table: offset at 0x1C, length at 0x20
        let table = u32::from_le_bytes(head[0x1C..0x20].try_into().unwrap()) as usize;
        let table_len = u32::from_le_bytes(head[0x20..0x24].try_into().unwrap()) as usize;
        let mut at = table;
        while at < table + table_len {
            image[at + 0x10..at + 0x18].copy_from_slice(&0x8000_0000_0000_0000u64.to_le_bytes());
            let name_len =
                u32::from_le_bytes(image[at + 0x1C..at + 0x20].try_into().unwrap()) as usize;
            at += (0x20 + name_len).next_multiple_of(4);
        }
        let summary = inspect_romfs_file(&image[..], FileKind::RomFs).unwrap();
        assert_eq!(summary.bytes, u64::MAX);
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
    fn raw_romfs_with_non_zero_padding_extracts_like_ctrtool() {
        let mut image = level3();
        image.extend_from_slice(&[0xCC; 0x30]);
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out");
        extract_romfs_file(
            &image[..],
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
