//! `verify`: structure, hashes, consistency and signatures of a CIA in one report.
//!
//! A hash mismatch or an inconsistency is a finding (the CIA fails verification). An invalid
//! signature is not: it only means the CIA needs signature patches to install (spec §9).

use std::collections::HashSet;
use std::fmt;
use std::io;

use crate::error::ReadError;
use crate::formats::FormatError;
use crate::io::{ReadAt, copy_range};
use crate::keys::KeySet;
use crate::output::Cancel;
pub use crate::reader::CheckOutcome;
use crate::reader::ivfc::verify_ivfc;
use crate::reader::signatures::{SignatureCheck, check_signatures};
use crate::reader::{CiaReader, check_ncch};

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
            .filter(|(_, outcome)| matches!(outcome, CheckOutcome::Locked { .. }))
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
        match check_ncch(&ncch) {
            Ok(checks) => {
                for check in checks {
                    let region = format!("{name} {}", check.region);
                    if matches!(check.outcome, CheckOutcome::Bad { .. }) {
                        finding(
                            &mut report,
                            FindingKind::Hash,
                            format!("{region}: {}", check.outcome),
                        );
                    }
                    report.hashes.push((region, check.outcome));
                }
            }
            Err(err) => finding(
                &mut report,
                FindingKind::Structure,
                format!("{name}: {err}"),
            ),
        }
        let region = format!("{name} IVFC");
        match ncch.romfs() {
            Ok(None) => {}
            Err(ReadError::MissingKeys { keys }) => report
                .hashes
                .push((region, CheckOutcome::Locked { missing: keys })),
            Err(err) => finding(
                &mut report,
                FindingKind::Structure,
                format!("{name}: {err}"),
            ),
            Ok(Some(romfs)) => match verify_ivfc(&romfs, cancel) {
                Ok(_) => report.hashes.push((region, CheckOutcome::Good)),
                Err(err) if cancelled(&err) => return Err(err),
                Err(ReadError::Format(err @ FormatError::HashMismatch { .. })) => {
                    finding(&mut report, FindingKind::Hash, format!("{name}: {err}"));
                    report
                        .hashes
                        .push((region, CheckOutcome::Bad { suspect: vec![] }));
                }
                Err(err) => finding(
                    &mut report,
                    FindingKind::Structure,
                    format!("{name}: {err}"),
                ),
            },
        }
    }
    report.signatures = check_signatures(cia, keys)?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::CiaReader;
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
