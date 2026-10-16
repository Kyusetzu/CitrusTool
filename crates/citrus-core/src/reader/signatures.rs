//! Signature checks of a CIA: certificates, ticket, TMD, NCCH headers and access descriptors.
//!
//! Signers are looked up as ctrtool does: first in the CIA's own certificate chain (by
//! "<issuer>-<subject>"), with the embedded Root key for issuer "Root". An invalid signature is
//! information (the file needs signature patches to install), not an error.

use std::collections::HashMap;
use std::fmt;

use crate::crypto::rsa_pkcs1_sha256_verify;
use crate::error::{ReadError, names};
use crate::formats::es::SignatureType;
use crate::formats::read_u32_be;
use crate::io::{ReadAt, read_bounded};
use crate::keys::KeySet;
use crate::pki::{ACCESS_DESC_MODULUS, CFA_MODULUS, PUBLIC_EXPONENT, ROOT_MODULUS};
use crate::reader::CiaReader;
use crate::reader::cia::{CERT_CHAIN_CAP, TICKET_CAP, TMD_CAP};

/// The state of one signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignatureStatus {
    Valid,
    Invalid,
    NotChecked(String),
}

impl fmt::Display for SignatureStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SignatureStatus::Valid => f.write_str("valid"),
            SignatureStatus::Invalid => f.write_str("invalid (needs signature patches to install)"),
            SignatureStatus::NotChecked(reason) => write!(f, "not checked: {reason}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureCheck {
    pub object: String,
    pub status: SignatureStatus,
}

fn status(valid: bool) -> SignatureStatus {
    if valid {
        SignatureStatus::Valid
    } else {
        SignatureStatus::Invalid
    }
}

fn not_checked(reason: impl Into<String>) -> SignatureStatus {
    SignatureStatus::NotChecked(reason.into())
}

/// Checks a signature of `signature_type` made by `issuer` over `message`.
fn check(
    signers: &HashMap<String, Vec<u8>>,
    issuer: &str,
    signature_type: u32,
    signature: &[u8],
    message: &[u8],
) -> SignatureStatus {
    let Some(kind) = SignatureType::from_u32(signature_type).filter(|k| k.is_rsa_sha256()) else {
        return not_checked("unsupported signature type");
    };
    let modulus = if issuer == "Root" {
        ROOT_MODULUS.as_slice()
    } else {
        match signers.get(issuer) {
            Some(modulus) => modulus.as_slice(),
            None => return not_checked("signer not in the certificate chain"),
        }
    };
    if modulus.len() != kind.signature_len() || signature.len() != kind.signature_len() {
        return not_checked("signer key size does not match");
    }
    status(rsa_pkcs1_sha256_verify(
        message,
        signature,
        modulus,
        PUBLIC_EXPONENT,
    ))
}

/// Checks every signature of `cia`. Contents that cannot be decrypted with `keys` get
/// `NotChecked` for their NCCH signatures.
pub fn check_signatures<S: ReadAt>(
    cia: &CiaReader<S>,
    keys: &KeySet,
) -> Result<Vec<SignatureCheck>, ReadError> {
    let (header, layout, source) = (cia.header(), cia.layout(), cia.source());
    let mut checks = Vec::new();
    let mut push = |object: String, status| checks.push(SignatureCheck { object, status });

    let chain = if header.cert_size > 0 {
        read_bounded(
            source,
            layout.cert_offset,
            header.cert_size.into(),
            CERT_CHAIN_CAP,
            "certificate chain",
        )?
    } else {
        Vec::new()
    };
    let signers: HashMap<String, Vec<u8>> = cia
        .certificates()
        .iter()
        .filter(|c| !c.modulus.is_empty())
        .map(|c| (format!("{}-{}", c.issuer, c.subject), c.modulus.clone()))
        .collect();
    for cert in cia.certificates() {
        let bytes = &chain[cert.offset..cert.offset + cert.len];
        let signature_type = read_u32_be(bytes, 0);
        let range = cert.signed_range();
        push(
            format!("certificate {}", cert.subject),
            check(
                &signers,
                &cert.issuer,
                signature_type,
                &cert.signature,
                &bytes[range],
            ),
        );
    }

    let ticket = read_bounded(
        source,
        layout.ticket_offset,
        header.ticket_size.into(),
        TICKET_CAP,
        "ticket",
    )?;
    push(
        "ticket".to_string(),
        check(
            &signers,
            &cia.ticket().issuer,
            read_u32_be(&ticket, 0),
            &ticket[4..0x104],
            &ticket[0x140..],
        ),
    );
    let tmd = read_bounded(
        source,
        layout.tmd_offset,
        header.tmd_size.into(),
        TMD_CAP,
        "TMD",
    )?;
    push(
        "TMD".to_string(),
        check(
            &signers,
            &cia.tmd().issuer,
            read_u32_be(&tmd, 0),
            &tmd[4..0x104],
            &tmd[0x140..0x204],
        ),
    );

    for content in cia.contents() {
        let name = format!("content {:04x}", content.chunk.index);
        let ncch = match cia.ncch(content, keys) {
            Ok(ncch) => ncch,
            Err(err) => {
                push(format!("{name} NCCH header"), not_checked(err.to_string()));
                continue;
            }
        };
        let raw = read_bounded(ncch.source(), 0, 0x200, 0x200, "NCCH header")?;
        let (signature, message) = (&raw[..0x100], &raw[0x100..0x200]);
        let verify = |modulus: &[u8]| {
            status(rsa_pkcs1_sha256_verify(
                message,
                signature,
                modulus,
                PUBLIC_EXPONENT,
            ))
        };
        if ncch.header().form_type() == 1 {
            push(format!("{name} NCCH header"), verify(&CFA_MODULUS));
            continue;
        }
        match ncch.exheader() {
            Ok(Some(exheader)) => {
                push(
                    format!("{name} NCCH header"),
                    verify(&exheader[0x500..0x600]),
                );
                let valid = rsa_pkcs1_sha256_verify(
                    &exheader[0x500..0x800],
                    &exheader[0x400..0x500],
                    &ACCESS_DESC_MODULUS,
                    PUBLIC_EXPONENT,
                );
                push(format!("{name} access descriptor"), status(valid));
            }
            Ok(None) => push(
                format!("{name} NCCH header"),
                not_checked("no ExHeader to take the key from"),
            ),
            Err(ReadError::MissingKeys { keys }) => {
                let reason = format!("missing keys: {}", names(&keys));
                push(format!("{name} NCCH header"), not_checked(reason.clone()));
                push(format!("{name} access descriptor"), not_checked(reason));
            }
            Err(err) => {
                push(format!("{name} NCCH header"), not_checked(err.to_string()));
                push(
                    format!("{name} access descriptor"),
                    not_checked(err.to_string()),
                );
            }
        }
    }
    Ok(checks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::CiaReader;
    use crate::test_support::cia::{CiaSpec, build_cia};
    use crate::test_support::ncch::dummy_keys;

    fn statuses(cia: &[u8]) -> Vec<(String, SignatureStatus)> {
        let reader = CiaReader::open(cia).unwrap();
        check_signatures(&reader, &dummy_keys())
            .unwrap()
            .into_iter()
            .map(|c| (c.object, c.status))
            .collect()
    }

    fn status(all: &[(String, SignatureStatus)], object: &str) -> SignatureStatus {
        all.iter()
            .find(|(name, _)| name == object)
            .unwrap_or_else(|| panic!("no {object}"))
            .1
            .clone()
    }

    fn signed_cia() -> Vec<u8> {
        let keys = dummy_keys();
        let mut spec = CiaSpec::sample(&keys);
        spec.sign = true;
        build_cia(&spec, &keys)
    }

    #[test]
    fn signed_sample_cia_has_valid_ticket_and_tmd() {
        let all = statuses(&signed_cia());
        for object in [
            "certificate XS0000000c",
            "certificate CP0000000b",
            "ticket",
            "TMD",
        ] {
            assert_eq!(status(&all, object), SignatureStatus::Valid, "{object}");
        }
        assert_ne!(
            status(&all, "certificate CA00000003"),
            SignatureStatus::Valid
        );
        assert!(
            all.iter()
                .any(|(name, _)| name == "content 0000 NCCH header")
        );
        assert!(
            all.iter()
                .any(|(name, _)| name == "content 0000 access descriptor")
        );
        assert!(
            all.iter()
                .any(|(name, _)| name == "content 0001 NCCH header")
        );
    }

    #[test]
    fn signed_regions_are_exact() {
        let ticket = 0x2A40;
        let tmd = 0x2DC0;
        for (at, object, valid) in [
            (ticket + 0x1E6, "ticket", false),
            (ticket + 0x130, "ticket", true),
            (tmd + 0x1DC, "TMD", false),
            (tmd + 0x130, "TMD", true),
        ] {
            let mut cia = signed_cia();
            cia[at] ^= 1;
            let expected = if valid {
                SignatureStatus::Valid
            } else {
                SignatureStatus::Invalid
            };
            assert_eq!(status(&statuses(&cia), object), expected, "flip at {at:#x}");
        }
    }

    #[test]
    fn unsigned_sample_reports_invalid_not_failure() {
        let keys = dummy_keys();
        let all = statuses(&build_cia(&CiaSpec::sample(&keys), &keys));
        assert_eq!(status(&all, "ticket"), SignatureStatus::Invalid);
        assert_eq!(status(&all, "TMD"), SignatureStatus::Invalid);
        assert_eq!(
            SignatureStatus::Invalid.to_string(),
            "invalid (needs signature patches to install)"
        );
    }
}
