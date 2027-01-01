//! `verify`: structure, hashes, consistency and signatures of a CIA in one report.
//!
//! A hash mismatch or an inconsistency is a finding (the CIA fails verification). An invalid
//! signature is not: it only means the CIA needs signature patches to install (spec §9).

use std::collections::HashSet;
use std::fmt;
use std::io;

use crate::error::ReadError;
use crate::formats::FormatError;
use crate::formats::ncch::NcchCrypto;
use crate::formats::ncsd::CCI_HEADER_LEN;
use crate::io::{ReadAt, copy_range, read_bounded};
use crate::keys::KeySet;
use crate::output::Cancel;
pub use crate::reader::CheckOutcome;
use crate::reader::ivfc::verify_ivfc;
use crate::reader::signatures::{
    SignatureCheck, check_ncch_signatures, check_ncsd_signature, check_signatures,
};
use crate::reader::{CciReader, CiaReader, NcchReader, check_ncch};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindingKind {
    Structure,
    Hash,
    Consistency,
}

impl fmt::Display for FindingKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            FindingKind::Structure => "structure",
            FindingKind::Hash => "hash",
            FindingKind::Consistency => "consistency",
        })
    }
}

/// A problem that makes the CIA fail verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub kind: FindingKind,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyReport {
    pub signatures: Vec<SignatureCheck>,
    /// Every hash checked, with its outcome; `Locked` ones could not be checked for lack of keys.
    pub hashes: Vec<(String, CheckOutcome)>,
    pub findings: Vec<Finding>,
    /// What the file holds beyond its known parts, for information: notes never fail it.
    pub notes: Vec<String>,
}

impl VerifyReport {
    /// No hash failed and nothing is inconsistent; invalid signatures do not count.
    pub fn ok(&self) -> bool {
        self.findings.is_empty()
    }

    /// How many hashes could not be checked for lack of keys.
    pub fn skipped(&self) -> usize {
        self.hashes
            .iter()
            .filter(|(_, outcome)| {
                matches!(
                    outcome,
                    CheckOutcome::Locked { .. } | CheckOutcome::WrongSeed { .. }
                )
            })
            .count()
    }
}

fn cancelled(err: &ReadError) -> bool {
    matches!(err, ReadError::Io { source, .. } if source.kind() == io::ErrorKind::Interrupted)
}

/// Verifies `cia` as far as `keys` allow. Errors are only I/O failures and cancellation; problems
/// with the file itself become findings.
pub fn verify_cia<S: ReadAt>(
    cia: &CiaReader<S>,
    keys: &KeySet,
    cancel: &Cancel,
) -> Result<VerifyReport, ReadError> {
    let mut report = VerifyReport {
        signatures: Vec::new(),
        hashes: Vec::new(),
        findings: Vec::new(),
        notes: Vec::new(),
    };
    let finding = |report: &mut VerifyReport, kind, message: String| {
        report.findings.push(Finding { kind, message })
    };
    let mut indices = HashSet::new();
    for chunk in &cia.tmd().contents {
        if !indices.insert(chunk.index) {
            finding(
                &mut report,
                FindingKind::Consistency,
                format!("the TMD lists content {:04x} twice", chunk.index),
            );
        }
    }
    for content in cia.contents() {
        let name = format!("content {:04x}", content.chunk.index);
        match cia.content_reader(content, keys) {
            Err(ReadError::MissingKeys { keys }) => {
                report
                    .hashes
                    .push((name.clone(), CheckOutcome::Locked { missing: keys }));
                continue;
            }
            Err(err) if cancelled(&err) => return Err(err),
            Err(err) => {
                finding(
                    &mut report,
                    FindingKind::Structure,
                    format!("{name}: {err}"),
                );
                continue;
            }
            Ok(reader) => {
                let hash = copy_range(&reader, 0, reader.len(), &mut io::sink(), cancel).map_err(
                    |source| ReadError::Io {
                        what: "CIA content",
                        source,
                    },
                )?;
                let good = hash == content.chunk.hash;
                report.hashes.push((
                    name.clone(),
                    if good {
                        CheckOutcome::Good
                    } else {
                        CheckOutcome::Bad { suspect: vec![] }
                    },
                ));
                if !good {
                    finding(
                        &mut report,
                        FindingKind::Hash,
                        format!("{name}: TMD hash does not match"),
                    );
                }
            }
        }
        let ncch = match cia.ncch(content, keys) {
            Ok(ncch) => ncch,
            Err(ReadError::MissingKeys { .. }) => continue,
            Err(err) => {
                finding(
                    &mut report,
                    FindingKind::Structure,
                    format!("{name}: {err}"),
                );
                continue;
            }
        };
        if ncch.header().program_id != cia.tmd().title_id {
            finding(
                &mut report,
                FindingKind::Consistency,
                format!("{name}: NCCH program ID does not match the TMD title ID"),
            );
        }
        verify_ncch_into(&mut report, &name, &format!("{name} "), &ncch, cancel)?;
    }
    let mut signatures = check_signatures(cia, keys)?;
    signatures.append(&mut report.signatures);
    report.signatures = signatures;
    Ok(report)
}

/// The hash checks of one NCCH (every `check_ncch` region and the IVFC tree), named `name`.
/// `name` prefixes hash regions and findings ("content 0000", "NCCH"); `signature_prefix`
/// prefixes signature objects the way the container names its other NCCH signatures
/// ("content 0000 ", "partition 1 ", "" for a standalone NCCH).
fn verify_ncch_into<S: ReadAt>(
    report: &mut VerifyReport,
    name: &str,
    signature_prefix: &str,
    ncch: &NcchReader<S>,
    cancel: &Cancel,
) -> Result<(), ReadError> {
    let finding = |report: &mut VerifyReport, kind, message: String| {
        report.findings.push(Finding { kind, message })
    };
    match check_ncch(ncch) {
        Ok(checks) => {
            for check in checks {
                let region = format!("{name} {}", check.region);
                if matches!(check.outcome, CheckOutcome::Bad { .. }) {
                    finding(
                        report,
                        FindingKind::Hash,
                        format!("{region}: {}", check.outcome),
                    );
                }
                report.hashes.push((region, check.outcome));
            }
        }
        Err(err) => finding(report, FindingKind::Structure, format!("{name}: {err}")),
    }
    let region = format!("{name} IVFC");
    match ncch.romfs() {
        Ok(None) => {}
        Err(ReadError::MissingKeys { keys }) => report
            .hashes
            .push((region, CheckOutcome::Locked { missing: keys })),
        Err(ReadError::WrongSeed { title_id }) => report
            .hashes
            .push((region, CheckOutcome::WrongSeed { title_id })),
        Err(err) => finding(report, FindingKind::Structure, format!("{name}: {err}")),
        Ok(Some(romfs)) => match verify_ivfc(&romfs, cancel) {
            Ok(ivfc) => {
                report.hashes.push((region, CheckOutcome::Good));
                title_crr(report, name, signature_prefix, ivfc.data())?;
            }
            Err(err) if cancelled(&err) => return Err(err),
            Err(ReadError::Format(err @ FormatError::HashMismatch { .. })) => {
                finding(report, FindingKind::Hash, format!("{name}: {err}"));
                report
                    .hashes
                    .push((region, CheckOutcome::Bad { suspect: vec![] }));
            }
            Err(err) => finding(report, FindingKind::Structure, format!("{name}: {err}")),
        },
    }
    Ok(())
}

/// The CRR signatures of a title whose verified RomFS level 3 is `data`, when its RomFS holds
/// `.crr/static.crr`: `"<signature_prefix>CRR certificate"` and `"<signature_prefix>CRR body"`. A CRR that cannot be read
/// is a structure finding; a RomFS whose tables cannot be read gets no CRR lines here (the
/// extract and the RomFS checks report it).
fn title_crr<D: ReadAt + ?Sized>(
    report: &mut VerifyReport,
    name: &str,
    signature_prefix: &str,
    data: &D,
) -> Result<(), ReadError> {
    let Ok((data_offset, tree)) = crate::standalone::romfs_tables(data) else {
        return Ok(());
    };
    let Some(file) = tree.files.iter().find(|file| {
        file.path.len() == 2 && file.path[0] == ".crr" && file.path[1] == "static.crr"
    }) else {
        return Ok(());
    };
    let structure = |report: &mut VerifyReport, message: String| {
        report.findings.push(Finding {
            kind: FindingKind::Structure,
            message,
        })
    };
    if file.size > crate::standalone::CRR_CAP {
        structure(
            report,
            format!("{name} CRR: too large ({} bytes)", file.size),
        );
        return Ok(());
    }
    let Some(start) = data_offset.checked_add(file.data_offset) else {
        structure(report, format!("{name} CRR: outside the RomFS"));
        return Ok(());
    };
    let bytes = match read_bounded(data, start, file.size, crate::standalone::CRR_CAP, "CRR") {
        Ok(bytes) => bytes,
        Err(err) if cancelled(&err) => return Err(err),
        Err(err) => {
            structure(report, format!("{name} CRR: {err}"));
            return Ok(());
        }
    };
    match crate::formats::crr::crr_signatures(&bytes) {
        Ok(checks) => {
            for check in checks {
                report.signatures.push(SignatureCheck {
                    object: format!("{signature_prefix}{}", check.object),
                    status: check.status,
                });
            }
        }
        Err(err) => structure(report, format!("{name} CRR: {err}")),
    }
    Ok(())
}

/// Verifies the standalone NCCH `ncch` as far as the keys it was opened with allow: its hashes,
/// its IVFC tree and its signatures. Errors are only I/O failures and cancellation.
pub fn verify_ncch<S: ReadAt>(
    ncch: &NcchReader<S>,
    cancel: &Cancel,
) -> Result<VerifyReport, ReadError> {
    let mut report = VerifyReport {
        signatures: Vec::new(),
        hashes: Vec::new(),
        findings: Vec::new(),
        notes: Vec::new(),
    };
    verify_ncch_into(&mut report, "NCCH", "", ncch, cancel)?;
    let mut signatures = check_ncch_signatures("", Ok(ncch))?;
    signatures.append(&mut report.signatures);
    report.signatures = signatures;
    Ok(report)
}

/// Verifies the game card image `cci` as far as `keys` allow: the NCSD header signature, every
/// partition's hashes and signatures, and the header's agreement with its partitions.
pub fn verify_cci<S: ReadAt>(
    cci: &CciReader<S>,
    keys: &KeySet,
    cancel: &Cancel,
) -> Result<VerifyReport, ReadError> {
    let mut report = VerifyReport {
        signatures: Vec::new(),
        hashes: Vec::new(),
        findings: Vec::new(),
        notes: Vec::new(),
    };
    let consistency = |report: &mut VerifyReport, message: String| {
        report.findings.push(Finding {
            kind: FindingKind::Consistency,
            message,
        })
    };
    let raw = read_bounded(
        cci.source(),
        0,
        CCI_HEADER_LEN,
        CCI_HEADER_LEN,
        "CCI header",
    )?;
    let header = cci.header();
    report.signatures.push(check_ncsd_signature(&raw));
    // A card of crypto type 3 (fixed zero key) carries initial data CitrusTool can check.
    match crate::formats::ncsd::initial_data_ok(&raw) {
        Some(true) => report
            .hashes
            .push(("initial data".to_string(), CheckOutcome::Good)),
        Some(false) => {
            report.hashes.push((
                "initial data".to_string(),
                CheckOutcome::Bad { suspect: vec![] },
            ));
            report.findings.push(Finding {
                kind: FindingKind::Hash,
                message: "the CCI's initial data (fixed key) does not match its MAC".to_string(),
            });
        }
        None => {}
    }
    if header.media_size_used != header.used_end() {
        consistency(
            &mut report,
            "the CCI header's used size (0x300) does not match its partitions".to_string(),
        );
    }
    let fill = cci.fill_byte()?;
    if let Some((region, bytes)) = cci.bad_fill(fill, cancel)? {
        report.findings.push(Finding {
            kind: FindingKind::Structure,
            message: format!("the CCI's {region} ({bytes} bytes) is not all {fill:#04x}"),
        });
    }
    if let Some(tail) = cci.tail(fill, cancel)? {
        report.notes.push(format!(
            "data after the last partition ({} bytes)",
            tail.end - tail.start
        ));
    }
    for partition in cci.partitions() {
        let name = format!("partition {}", partition.index);
        let ncch = match cci.ncch(&partition, keys) {
            Ok(ncch) => ncch,
            Err(err) if cancelled(&err) => return Err(err),
            Err(err) => {
                report.findings.push(Finding {
                    kind: FindingKind::Structure,
                    message: format!("{name}: {err}"),
                });
                continue;
            }
        };
        let ncch_header = ncch.header();
        if header.partition_ids[usize::from(partition.index)] != ncch_header.partition_id {
            consistency(
                &mut report,
                format!("{name}: the CCI header lists a different partition ID"),
            );
        }
        if partition.index == 0 {
            if header.media_id != ncch_header.program_id {
                consistency(
                    &mut report,
                    "the CCI media ID does not match partition 0's program ID".to_string(),
                );
            }
            let copy = read_bounded(ncch.source(), 0x100, 0x100, 0x100, "NCCH header")?;
            // flags[3] and three bits of flags[7] say how it is encrypted (a fixed key, not at all,
            // a seed): a tool that decrypts the image sets them in the partition and leaves the
            // copy as it was
            const NOT_AT_ALL: u8 = 0x04;
            const CRYPTO_BITS: u8 = 0x01 | NOT_AT_ALL | 0x20;
            let old = &raw[0x1100..0x1200];
            let but_for_crypto = |b: &[u8]| {
                let mut b = b.to_vec();
                b[0x88 + 3] = 0;
                b[0x88 + 7] &= !CRYPTO_BITS;
                b
            };
            let decrypted =
                ncch_header.crypto() == NcchCrypto::None && old[0x88 + 7] & NOT_AT_ALL == 0;
            let same = old == &copy[..];
            if !same && decrypted && but_for_crypto(old) == but_for_crypto(&copy) {
                report.notes.push(
                    "the image was decrypted after it was dumped: the copy of partition 0's \
                     header at 0x1100 still says encrypted, which is harmless"
                        .to_string(),
                );
            } else if !same {
                consistency(
                    &mut report,
                    "the copy of partition 0's NCCH header at 0x1100 is stale".to_string(),
                );
            }
        }
        // The partition's own signatures first, then what verify_ncch_into adds (its CRR), as
        // the CIA and NCCH reports order them.
        report
            .signatures
            .extend(check_ncch_signatures(&format!("{name} "), Ok(&ncch))?);
        verify_ncch_into(&mut report, &name, &format!("{name} "), &ncch, cancel)?;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::CiaReader;
    use crate::test_support::cci::{CciSpec, build_cci};
    use crate::test_support::cia::{CiaSpec, build_cia};
    use crate::test_support::ncch::{NcchSpec, build_ncch_spec, dummy_keys};

    fn report(cia: &[u8]) -> VerifyReport {
        verify_cia(
            &CiaReader::open(cia).unwrap(),
            &dummy_keys(),
            &Cancel::default(),
        )
        .unwrap()
    }

    fn ncch_report(ncch: &[u8], keys: &crate::keys::KeySet) -> VerifyReport {
        let reader = crate::reader::NcchReader::open(ncch, keys).unwrap();
        verify_ncch(&reader, &Cancel::default()).unwrap()
    }

    fn plain_cxi() -> NcchSpec {
        let mut spec = NcchSpec::sample_cxi_with_romfs(false);
        spec.other_flags |= 0x04;
        spec
    }

    #[test]
    fn ncch_report_is_ok_for_the_sample() {
        let report = ncch_report(&build_ncch_spec(&plain_cxi(), &dummy_keys()), &dummy_keys());
        assert!(
            report.ok() && report.skipped() == 0,
            "{:?}",
            report.findings
        );
        assert!(report.hashes.iter().any(|(name, _)| name == "NCCH IVFC"));
        assert!(
            report
                .hashes
                .iter()
                .any(|(name, _)| name.starts_with("NCCH ExeFS"))
        );
        let objects: Vec<&str> = report
            .signatures
            .iter()
            .map(|c| c.object.as_str())
            .collect();
        assert_eq!(objects, ["NCCH header", "access descriptor"]);
    }

    #[test]
    fn a_decrypted_image_is_no_problem() {
        let keys = dummy_keys();
        let mut spec = CciSpec::sample(&keys);
        spec.partitions[0].1 = build_ncch_spec(&plain_cxi(), &keys);
        let mut image = build_cci(&spec);
        assert!(cci_report(&image).ok());
        // as dumped: flags[3] named a KeyX, flags[7] no "not encrypted"
        image[0x1100 + 0x88 + 3] = 1;
        image[0x1100 + 0x88 + 7] = 0;
        let report = cci_report(&image);
        assert!(report.ok(), "{:?}", report.findings);
        let note = |r: &VerifyReport| r.notes.iter().any(|n| n.contains("was decrypted after"));
        assert!(note(&report), "{:?}", report.notes);
        // any other difference is one: the title, or a bit beside those of the encryption
        for (at, bit) in [(0x18, 1), (0x88 + 7, 0x02)] {
            let mut image = image.clone();
            image[0x1100 + at] ^= bit;
            let report = cci_report(&image);
            assert!(!report.ok() && !note(&report), "{at:#x}");
        }
        // and a copy that does not say encrypted is not explained by a decryption
        image[0x1100 + 0x88 + 7] = 0x04;
        image[0x1100 + 0x88 + 3] = 0x0B;
        let report = cci_report(&image);
        assert!(!report.ok() && !note(&report));
    }

    #[test]
    fn title_with_a_crr_reports_its_signatures() {
        let mut spec = plain_cxi();
        let mut files = crate::test_support::romfs::sample_romfs_files();
        files.push((".crr/static.crr", crate::formats::crr::tests::build_crr(2)));
        let refs: Vec<(&str, &[u8])> = files.iter().map(|(p, d)| (*p, d.as_slice())).collect();
        spec.romfs =
            crate::test_support::romfs::build_ivfc(&crate::test_support::romfs::build_romfs(&refs));
        let report = ncch_report(&build_ncch_spec(&spec, &dummy_keys()), &dummy_keys());
        assert!(report.ok(), "{:?}", report.findings);
        let objects: Vec<&str> = report
            .signatures
            .iter()
            .map(|c| c.object.as_str())
            .collect();
        // named like the NCCH's other signatures ("NCCH header", "access descriptor")
        assert!(objects.contains(&"CRR certificate"), "{objects:?}");
        assert!(objects.contains(&"CRR body"), "{objects:?}");
    }

    #[test]
    fn cci_partition_lists_crr_after_its_ncch_signatures() {
        let mut cxi = plain_cxi();
        let mut files = crate::test_support::romfs::sample_romfs_files();
        files.push((".crr/static.crr", crate::formats::crr::tests::build_crr(2)));
        let refs: Vec<(&str, &[u8])> = files.iter().map(|(p, d)| (*p, d.as_slice())).collect();
        cxi.romfs =
            crate::test_support::romfs::build_ivfc(&crate::test_support::romfs::build_romfs(&refs));
        let mut spec = CciSpec::sample(&dummy_keys());
        spec.partitions[0].1 = build_ncch_spec(&cxi, &dummy_keys());
        let report = cci_report(&build_cci(&spec));
        let objects: Vec<&str> = report
            .signatures
            .iter()
            .map(|c| c.object.as_str())
            .collect();
        let at = |name: &str| {
            objects
                .iter()
                .position(|o| *o == name)
                .unwrap_or_else(|| panic!("{name}: {objects:?}"))
        };
        assert!(
            at("partition 0 NCCH header") < at("partition 0 CRR certificate"),
            "{objects:?}"
        );
        assert!(
            at("partition 0 access descriptor") < at("partition 0 CRR body"),
            "{objects:?}"
        );
    }

    #[test]
    fn title_without_crr_has_no_crr_lines() {
        let report = ncch_report(&build_ncch_spec(&plain_cxi(), &dummy_keys()), &dummy_keys());
        assert!(!report.signatures.iter().any(|c| c.object.contains("CRR")));
    }

    #[test]
    fn flipped_romfs_byte_is_a_hash_finding() {
        let mut spec = plain_cxi();
        spec.romfs[0x1010] ^= 1;
        let report = ncch_report(&build_ncch_spec(&spec, &dummy_keys()), &dummy_keys());
        assert_eq!(report.findings.len(), 1, "{:?}", report.findings);
        assert_eq!(report.findings[0].kind, FindingKind::Hash);
        assert!(report.findings[0].message.contains("IVFC level 2"));
    }

    #[test]
    fn encrypted_ncch_without_keys_is_skipped_not_failed() {
        let ncch = build_ncch_spec(&NcchSpec::sample_cxi_with_romfs(false), &dummy_keys());
        let report = ncch_report(&ncch, &crate::keys::KeySet::new());
        assert!(report.ok(), "{:?}", report.findings);
        assert!(report.skipped() > 0);
    }

    fn cci_report(image: &[u8]) -> VerifyReport {
        let cci = crate::reader::CciReader::open(image).unwrap();
        verify_cci(&cci, &dummy_keys(), &Cancel::default()).unwrap()
    }

    #[test]
    fn cci_sample_verifies() {
        let image = build_cci(&CciSpec::sample(&dummy_keys()));
        let report = cci_report(&image);
        assert!(
            report.ok() && report.skipped() == 0,
            "{:?}",
            report.findings
        );
        for name in ["partition 0 IVFC", "partition 1 IVFC", "partition 7 IVFC"] {
            assert!(report.hashes.iter().any(|(n, _)| n == name), "{name}");
        }
        assert_eq!(report.signatures[0].object, "NCSD header");
        assert!(
            report
                .signatures
                .iter()
                .any(|c| c.object == "partition 0 NCCH header")
        );
    }

    #[test]
    fn mixed_fill_is_a_structure_finding() {
        let mut spec = CciSpec::sample(&dummy_keys());
        spec.gap_blocks = 1;
        let mut image = build_cci(&spec);
        image[0x4000] = 0x00;
        let report = cci_report(&image);
        assert_eq!(report.findings.len(), 1, "{:?}", report.findings);
        assert_eq!(report.findings[0].kind, FindingKind::Structure);
        assert!(
            report.findings[0]
                .message
                .contains("gap before partition 0"),
            "{:?}",
            report.findings
        );
    }

    #[test]
    fn verify_reports_the_tail() {
        let mut image = build_cci(&CciSpec::sample(&dummy_keys()));
        let used = crate::reader::CciReader::open(&image[..])
            .unwrap()
            .header()
            .used_end();
        let tail = image.len() as u64 - used;
        let at = image.len() - 0x10;
        image[at] = 0x00;
        let report = cci_report(&image);
        assert!(report.ok(), "{:?}", report.findings);
        assert_eq!(
            report.notes,
            [format!("data after the last partition ({tail} bytes)")]
        );
        assert!(
            cci_report(&build_cci(&CciSpec::sample(&dummy_keys())))
                .notes
                .is_empty()
        );
    }

    #[test]
    fn stale_partition0_copy_is_a_finding() {
        let mut image = build_cci(&CciSpec::sample(&dummy_keys()));
        image[0x1150] ^= 1;
        let report = cci_report(&image);
        assert_eq!(report.findings.len(), 1, "{:?}", report.findings);
        assert_eq!(report.findings[0].kind, FindingKind::Consistency);
    }

    #[test]
    fn good_sample_verifies() {
        let keys = dummy_keys();
        let report = report(&build_cia(&CiaSpec::sample_with_romfs(&keys, false), &keys));
        assert!(report.ok(), "{:?}", report.findings);
        assert!(
            report
                .hashes
                .iter()
                .all(|(_, outcome)| *outcome == CheckOutcome::Good)
        );
        assert!(
            report
                .hashes
                .iter()
                .any(|(name, _)| name == "content 0000 IVFC")
        );
        assert!(report.hashes.iter().any(|(name, _)| name == "content 0001"));
    }

    #[test]
    fn tampered_romfs_is_a_hash_finding() {
        let keys = dummy_keys();
        let mut spec = CiaSpec::sample_with_romfs(&keys, false);
        let mut cxi = NcchSpec::sample_cxi_with_romfs(false);
        cxi.romfs[0x1010] ^= 1;
        spec.contents[0].data = build_ncch_spec(&cxi, &keys);
        let report = report(&build_cia(&spec, &keys));
        assert_eq!(report.findings.len(), 1, "{:?}", report.findings);
        assert_eq!(report.findings[0].kind, FindingKind::Hash);
        assert!(report.findings[0].message.contains("IVFC level 2"));
    }

    #[test]
    fn missing_keys_are_counted_as_skipped() {
        let keys = dummy_keys();
        let cia = build_cia(&CiaSpec::sample_with_romfs(&keys, false), &keys);
        let report = verify_cia(
            &CiaReader::open(&cia[..]).unwrap(),
            &crate::keys::KeySet::new(),
            &Cancel::default(),
        )
        .unwrap();
        assert!(report.ok());
        assert_eq!(report.skipped(), 2);
    }

    #[test]
    fn unreadable_content_is_a_finding_not_an_abort() {
        let keys = dummy_keys();
        let mut spec = CiaSpec::sample_with_romfs(&keys, false);
        spec.contents[1].data = vec![0x11; 0x1F1];
        spec.contents[1].encrypted = false;
        spec.contents[1].tmd_encrypted_flag = Some(true);
        let report = report(&build_cia(&spec, &keys));
        assert_eq!(report.findings.len(), 1, "{:?}", report.findings);
        assert_eq!(report.findings[0].kind, FindingKind::Structure);
        assert!(report.findings[0].message.starts_with("content 0001"));
    }

    #[test]
    fn program_id_mismatch_is_a_consistency_finding() {
        let keys = dummy_keys();
        let mut spec = CiaSpec::sample_with_romfs(&keys, false);
        let cxi = NcchSpec {
            program_id: 0x0004_0000_00AB_C001,
            ..NcchSpec::sample_cxi_with_romfs(false)
        };
        spec.contents[0].data = build_ncch_spec(&cxi, &keys);
        let report = report(&build_cia(&spec, &keys));
        assert_eq!(report.findings.len(), 1, "{:?}", report.findings);
        assert_eq!(report.findings[0].kind, FindingKind::Consistency);
    }
}
