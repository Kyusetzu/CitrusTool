//! Signature checks of a CIA: certificates, ticket, TMD, NCCH headers and access descriptors.
//!
//! Signers are looked up as ctrtool does: first in the CIA's own certificate chain (by
//! "<issuer>-<subject>"), with the embedded Root key for issuer "Root". An invalid signature is
//! information (the file needs signature patches to install), not an error.
//!
//! Unlike ctrtool, a signature only counts as valid when its signer is trusted: the signer's
//! certificate must itself be valid, up to the embedded Root key. A chain with two certificates
//! of the same name is ambiguous and not checked.

use std::collections::{HashMap, HashSet};
use std::fmt;

use crate::crypto::rsa_pkcs1_sha256_verify;
use crate::error::{ReadError, names};
use crate::formats::es::{Certificate, SignatureType, parse_cert_chain};
use crate::formats::read_u32_be;
use crate::io::{ReadAt, read_bounded};
use crate::keys::KeySet;
use crate::pki::{ACCESS_DESC_MODULUS, CFA_MODULUS, PUBLIC_EXPONENT, ROOT_MODULUS};
use crate::reader::cia::{CERT_CHAIN_CAP, TICKET_CAP, TMD_CAP};
use crate::reader::{CiaReader, NcchReader};

/// The state of one signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignatureStatus {
    Valid,
    /// The signature is correct, but its signer's certificate is not trusted up to Root.
    ValidUntrusted,
    Invalid,
    /// Not valid, but boot9strap's public "sighax" signature, which the boot ROM accepts.
    Sighax,
    NotChecked(String),
}

impl fmt::Display for SignatureStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SignatureStatus::Valid => f.write_str("valid"),
            SignatureStatus::ValidUntrusted => {
                f.write_str("valid, but its signer is not trusted (certificate chain broken)")
            }
            SignatureStatus::Invalid => f.write_str("invalid (needs signature patches to install)"),
            SignatureStatus::Sighax => f.write_str("invalid, but boot9strap's sighax signature"),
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

/// The certificate chain as signers: modulus by "<issuer>-<subject>", names that occur twice, and
/// the names whose certificate is trusted up to Root.
pub(crate) struct ChainSigners {
    /// Modulus and public exponent by "<issuer>-<subject>".
    keys: HashMap<String, (Vec<u8>, u32)>,
    ambiguous: HashSet<String>,
    /// Names whose certificate was found trusted up to Root, with the modulus that certificate
    /// carried: a name only counts as trusted when the key in `keys` is that same modulus.
    trusted: HashMap<String, Vec<u8>>,
}

impl ChainSigners {
    /// Whether `issuer`'s key `modulus` belongs to a certificate trusted up to Root.
    fn is_trusted(&self, issuer: &str, modulus: &[u8]) -> bool {
        self.trusted
            .get(issuer)
            .is_some_and(|trusted| trusted.as_slice() == modulus)
    }

    /// Checks a signature of `signature_type` made by `issuer` over `message`.
    pub(crate) fn check(
        &self,
        issuer: &str,
        signature_type: u32,
        signature: &[u8],
        message: &[u8],
    ) -> SignatureStatus {
        let Some(kind) = SignatureType::from_u32(signature_type).filter(|k| k.is_rsa_sha256())
        else {
            return not_checked("unsupported signature type");
        };
        if self.ambiguous.contains(issuer) {
            return not_checked("ambiguous signer");
        }
        let (modulus, exponent) = if issuer == "Root" {
            (ROOT_MODULUS.as_slice(), PUBLIC_EXPONENT)
        } else {
            match self.keys.get(issuer) {
                Some((modulus, exponent)) => (modulus.as_slice(), *exponent),
                None => return not_checked("signer not in the certificate chain"),
            }
        };
        if modulus.len() != kind.signature_len() || signature.len() != kind.signature_len() {
            return not_checked("signer key size does not match");
        }
        match status(rsa_pkcs1_sha256_verify(
            message, signature, modulus, exponent,
        )) {
            SignatureStatus::Valid if issuer != "Root" && !self.is_trusted(issuer, modulus) => {
                SignatureStatus::ValidUntrusted
            }
            other => other,
        }
    }
}

/// Signers from the certificate chains `chains` (raw bytes, each a sequence of certificates): trust
/// grows from Root down until no certificate is added. Two certificates of the same name inside one
/// chain make that name ambiguous; a later chain only adds names the earlier ones lack (so a file's
/// own chain can be checked next to the embedded retail one). Returns the signers and one check per
/// certificate of the first chain, named `"certificate <subject>"`.
pub(crate) fn chain_signers(
    chains: &[&[u8]],
) -> Result<(ChainSigners, Vec<SignatureCheck>), ReadError> {
    let name = |c: &Certificate| format!("{}-{}", c.issuer, c.subject);
    let mut signers = ChainSigners {
        keys: HashMap::new(),
        ambiguous: HashSet::new(),
        trusted: HashMap::new(),
    };
    // (chain index, certificate)
    let mut all: Vec<(usize, Certificate)> = Vec::new();
    for (n, chain) in chains.iter().enumerate() {
        let certificates = parse_cert_chain(chain)?;
        let mut seen_here = HashSet::new();
        for cert in certificates {
            if !cert.modulus.is_empty() {
                let key = name(&cert);
                if !seen_here.insert(key.clone()) {
                    signers.ambiguous.insert(key);
                } else if n == 0 || !signers.keys.contains_key(&key) {
                    signers
                        .keys
                        .insert(key, (cert.modulus.clone(), cert.exponent));
                }
            }
            all.push((n, cert));
        }
    }
    let mut statuses = vec![SignatureStatus::Invalid; all.len()];
    loop {
        let mut added = false;
        for (i, (n, cert)) in all.iter().enumerate() {
            let bytes = &chains[*n][cert.offset..cert.offset + cert.len];
            statuses[i] = signers.check(
                &cert.issuer,
                read_u32_be(bytes, 0),
                &cert.signature,
                &bytes[cert.signed_range()],
            );
            if statuses[i] == SignatureStatus::Valid
                && !cert.modulus.is_empty()
                && signers.trusted.get(&name(cert)) != Some(&cert.modulus)
                && signers
                    .trusted
                    .insert(name(cert), cert.modulus.clone())
                    .is_none()
            {
                added = true;
            }
        }
        if !added {
            break;
        }
    }
    let checks = all
        .iter()
        .zip(statuses)
        .filter(|((n, _), _)| *n == 0)
        .map(|((_, cert), status)| SignatureCheck {
            object: format!("certificate {}", cert.subject),
            status,
        })
        .collect();
    Ok((signers, checks))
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
    let (signers, certificate_checks) = chain_signers(&[&chain])?;
    for check in certificate_checks {
        push(check.object, check.status);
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
        signers.check(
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
        signers.check(
            &cia.tmd().issuer,
            read_u32_be(&tmd, 0),
            &tmd[4..0x104],
            &tmd[0x140..0x204],
        ),
    );

    for content in cia.contents() {
        let prefix = format!("content {:04x} ", content.chunk.index);
        let ncch = cia.ncch(content, keys);
        checks.extend(check_ncch_signatures(&prefix, ncch.as_ref())?);
    }
    Ok(checks)
}

/// The signature of a CCI's NCSD header (`raw` = the first 0x200 bytes or more): RSA-2048 over
/// bytes 0x100..0x200 with Nintendo's CFA/CCI key, as ctrtool checks it.
pub fn check_ncsd_signature(raw: &[u8]) -> SignatureCheck {
    SignatureCheck {
        object: "NCSD header".to_string(),
        status: status(rsa_pkcs1_sha256_verify(
            &raw[0x100..0x200],
            &raw[..0x100],
            &CFA_MODULUS,
            PUBLIC_EXPONENT,
        )),
    }
}

/// The signatures of one NCCH: its header (CFA: Nintendo's CFA key; CXI: the key in its access
/// descriptor) and, for a CXI, the access descriptor. The objects are named `"<prefix>NCCH header"`
/// and `"<prefix>access descriptor"`. An NCCH that could not be opened gets `NotChecked`.
pub fn check_ncch_signatures<S: ReadAt>(
    prefix: &str,
    ncch: Result<&NcchReader<S>, &ReadError>,
) -> Result<Vec<SignatureCheck>, ReadError> {
    let mut checks = Vec::new();
    let mut push = |object: String, status| checks.push(SignatureCheck { object, status });
    let header_name = format!("{prefix}NCCH header");
    let access_name = format!("{prefix}access descriptor");
    let ncch = match ncch {
        Ok(ncch) => ncch,
        Err(err) => {
            push(header_name, not_checked(err.to_string()));
            return Ok(checks);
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
        push(header_name, verify(&CFA_MODULUS));
        return Ok(checks);
    }
    match ncch.exheader() {
        Ok(Some(exheader)) => {
            push(header_name, verify(&exheader[0x500..0x600]));
            let valid = rsa_pkcs1_sha256_verify(
                &exheader[0x500..0x800],
                &exheader[0x400..0x500],
                &ACCESS_DESC_MODULUS,
                PUBLIC_EXPONENT,
            );
            push(access_name, status(valid));
        }
        Ok(None) => push(header_name, not_checked("no ExHeader to take the key from")),
        Err(ReadError::MissingKeys { keys }) => {
            let reason = format!("missing keys: {}", names(&keys));
            push(header_name, not_checked(reason.clone()));
            push(access_name, not_checked(reason));
        }
        Err(err) => {
            push(header_name, not_checked(err.to_string()));
            push(access_name, not_checked(err.to_string()));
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
            // the test "CA" is not signed by the real Root, so everything below it is untrusted
            assert_eq!(
                status(&all, object),
                SignatureStatus::ValidUntrusted,
                "{object}"
            );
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
                SignatureStatus::ValidUntrusted
            } else {
                SignatureStatus::Invalid
            };
            assert_eq!(status(&statuses(&cia), object), expected, "flip at {at:#x}");
        }
    }

    #[test]
    fn duplicate_signer_is_ambiguous() {
        let keys = dummy_keys();
        let mut spec = CiaSpec::sample(&keys);
        spec.sign = true;
        spec.extra_certs =
            crate::test_support::cia::build_cert(0x10004, "Root-CA00000003", 1, "XS0000000c");
        let all = statuses(&build_cia(&spec, &keys));
        assert_eq!(
            status(&all, "ticket"),
            SignatureStatus::NotChecked("ambiguous signer".into())
        );
    }

    #[test]
    fn the_signer_exponent_comes_from_its_certificate() {
        let mut cia = signed_cia();
        // XS0000000c is the second certificate: chain 0x2040 + 0x400, exponent after the
        // 0x180 signature block, 0x48 header and 0x100 modulus
        let exponent = 0x2040 + 0x400 + 0x180 + 0x48 + 0x100;
        cia[exponent..exponent + 4].copy_from_slice(&3u32.to_be_bytes());
        assert_eq!(status(&statuses(&cia), "ticket"), SignatureStatus::Invalid);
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
