//! Standalone ES files: a TMD, a ticket or a certificate chain on their own, checked against
//! Nintendo's public retail certificate chain.

use crate::detect::FileKind;
use crate::error::ReadError;
use crate::formats::es::{Certificate, parse_cert_chain};
use crate::formats::ticket::Ticket;
use crate::formats::tmd::Tmd;
use crate::formats::{FormatError, ascii_field, read_u32_be};
use crate::io::{ReadAt, read_bounded};
use crate::pki::RETAIL_CERT_CHAIN;
use crate::reader::CheckOutcome;
use crate::reader::cia::{CERT_CHAIN_CAP, TICKET_CAP, TMD_CAP};
use crate::reader::signatures::{SignatureCheck, chain_signers};
use crate::verify::{Finding, FindingKind, VerifyReport};

/// What a standalone ES file holds.
#[derive(Debug)]
pub enum EsFile {
    Tmd(Tmd),
    Ticket(Ticket),
    Certificates(Vec<Certificate>),
}

/// Reads the TMD, ticket or certificate chain in `source` (`kind` from `detect`).
pub fn read_es_file<S: ReadAt + ?Sized>(source: &S, kind: FileKind) -> Result<EsFile, ReadError> {
    let bytes = read_whole(source, kind)?;
    Ok(match kind {
        FileKind::Tmd => EsFile::Tmd(Tmd::parse(&bytes)?),
        FileKind::Ticket => EsFile::Ticket(Ticket::parse(&bytes)?),
        _ => EsFile::Certificates(parse_cert_chain(&bytes)?),
    })
}

/// The whole file, bounded by the cap of its kind.
fn read_whole<S: ReadAt + ?Sized>(source: &S, kind: FileKind) -> Result<Vec<u8>, ReadError> {
    let (cap, what) = match kind {
        FileKind::Tmd => (TMD_CAP, "TMD"),
        FileKind::Ticket => (TICKET_CAP, "ticket"),
        FileKind::Certificate => (CERT_CHAIN_CAP, "certificate chain"),
        _ => {
            return Err(FormatError::WrongFormat {
                format: "TMD, ticket or certificate",
            }
            .into());
        }
    };
    read_bounded(source, 0, source.len(), cap, what)
}

/// Verifies the TMD, ticket or certificate chain in `source`: every signature against the file's
/// own certificates and Nintendo's retail chain, and for a TMD its content-info and record hashes.
pub fn verify_es_file<S: ReadAt + ?Sized>(
    source: &S,
    kind: FileKind,
) -> Result<VerifyReport, ReadError> {
    let bytes = read_whole(source, kind)?;
    let mut report = VerifyReport {
        signatures: Vec::new(),
        hashes: Vec::new(),
        findings: Vec::new(),
    };
    let finding = |report: &mut VerifyReport, kind, message: String| {
        report.findings.push(Finding { kind, message })
    };
    match kind {
        FileKind::Certificate => {
            let (_, checks) = chain_signers(&[&bytes, RETAIL_CERT_CHAIN])?;
            report.signatures = checks;
        }
        FileKind::Tmd | FileKind::Ticket => {
            let (object, signed_end) = if kind == FileKind::Tmd {
                ("TMD", 0x204)
            } else {
                ("ticket", bytes.len())
            };
            if bytes.len() < 0x204 {
                finding(
                    &mut report,
                    FindingKind::Structure,
                    format!("the {object} is too short"),
                );
                return Ok(report);
            }
            let (signers, _) = chain_signers(&[RETAIL_CERT_CHAIN])?;
            report.signatures.push(SignatureCheck {
                object: object.to_string(),
                status: signers.check(
                    &ascii_field(&bytes[0x140..0x180]),
                    read_u32_be(&bytes, 0),
                    &bytes[4..0x104],
                    &bytes[0x140..signed_end],
                ),
            });
            let parsed = if kind == FileKind::Tmd {
                Tmd::parse(&bytes).map(|_| ())
            } else {
                Ticket::parse(&bytes).map(|_| ())
            };
            match parsed {
                Ok(()) => report.hashes.push((object.to_string(), CheckOutcome::Good)),
                Err(err @ FormatError::HashMismatch { .. }) => {
                    report
                        .hashes
                        .push((object.to_string(), CheckOutcome::Bad { suspect: vec![] }));
                    finding(&mut report, FindingKind::Hash, format!("{object}: {err}"));
                }
                Err(err) => finding(
                    &mut report,
                    FindingKind::Structure,
                    format!("{object}: {err}"),
                ),
            }
        }
        _ => {
            return Err(FormatError::WrongFormat {
                format: "TMD, ticket or certificate",
            }
            .into());
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::signatures::SignatureStatus;
    use crate::test_support::cia::{TicketSpec, build_ticket};

    fn tmd() -> Vec<u8> {
        crate::formats::tmd::build_tmd(
            0x0004_0000_0005_5E00,
            0x10,
            0x80000,
            &[(0, 0x1000, [0x11; 32]), (1, 0x200, [0x22; 32])],
        )
    }

    #[test]
    fn generated_tmd_reads_back() {
        let EsFile::Tmd(tmd) = read_es_file(&tmd()[..], FileKind::Tmd).unwrap() else {
            panic!("not a TMD");
        };
        assert_eq!(tmd.contents.len(), 2);
        assert_eq!(tmd.title_id, 0x0004_0000_0005_5E00);
    }

    #[test]
    fn retail_chain_verifies_its_own_certificates() {
        let report = verify_es_file(RETAIL_CERT_CHAIN, FileKind::Certificate).unwrap();
        assert_eq!(report.signatures.len(), 3, "{:?}", report.signatures);
        assert!(
            report
                .signatures
                .iter()
                .all(|c| c.status == SignatureStatus::Valid),
            "{:?}",
            report.signatures
        );
    }

    #[test]
    fn tmd_with_a_broken_record_hash_is_a_finding() {
        let mut bytes = tmd();
        bytes[0xB04 + 0x10] ^= 1;
        let report = verify_es_file(&bytes[..], FileKind::Tmd).unwrap();
        assert_eq!(report.findings.len(), 1, "{:?}", report.findings);
        assert_eq!(report.findings[0].kind, FindingKind::Hash);
        // a generated TMD carries no valid signature
        assert_eq!(report.signatures[0].object, "TMD");
        assert_eq!(report.signatures[0].status, SignatureStatus::Invalid);
    }

    #[test]
    fn ticket_report_never_shows_personal_fields() {
        let bytes = build_ticket(&TicketSpec {
            title_id: 0x0004_0000_0005_5E00,
            ticket_version: 0x10,
            common_key_index: 0,
            encrypted_title_key: [0x5A; 16],
            ticket_id: 0x1122_3344_5566_7788,
            device_id: 0x99AA_BBCC,
            account_id: 0xDDEE_FF00,
        });
        let text = format!(
            "{:?} {:?}",
            read_es_file(&bytes[..], FileKind::Ticket).unwrap(),
            verify_es_file(&bytes[..], FileKind::Ticket).unwrap()
        )
        .to_lowercase();
        for marker in [
            "1122334455667788",
            "99aabbcc",
            "ddeeff00",
            "5a5a5a5a",
            "90, 90, 90",
        ] {
            assert!(!text.contains(marker), "{marker} in {text}");
        }
        let numbers = format!("{:?}", read_es_file(&bytes[..], FileKind::Ticket).unwrap());
        for value in [0x1122_3344_5566_7788u64, 0x99AA_BBCC, 0xDDEE_FF00] {
            assert!(!numbers.contains(&value.to_string()), "{value}");
        }
    }
}
