//! ES signature blocks and certificates.

use std::fmt;

use super::{FormatError, ascii_field, read_u32_be};

const ISSUER_LEN: usize = 0x40;
/// Key type (4), subject (0x40) and date (4) between the signature block and the key.
const CERT_HEADER_LEN: usize = 0x48;

/// The signature type at the start of every signed ES object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureType {
    Rsa4096Sha1,
    Rsa2048Sha1,
    EccSha1,
    Rsa4096Sha256,
    Rsa2048Sha256,
    EccSha256,
}

impl SignatureType {
    pub fn from_u32(value: u32) -> Option<SignatureType> {
        Some(match value {
            0x10000 => SignatureType::Rsa4096Sha1,
            0x10001 => SignatureType::Rsa2048Sha1,
            0x10002 => SignatureType::EccSha1,
            0x10003 => SignatureType::Rsa4096Sha256,
            0x10004 => SignatureType::Rsa2048Sha256,
            0x10005 => SignatureType::EccSha256,
            _ => return None,
        })
    }

    /// Length of the signature itself (after the 4-byte type).
    pub fn signature_len(self) -> usize {
        match self {
            SignatureType::Rsa4096Sha1 | SignatureType::Rsa4096Sha256 => 0x200,
            SignatureType::Rsa2048Sha1 | SignatureType::Rsa2048Sha256 => 0x100,
            SignatureType::EccSha1 | SignatureType::EccSha256 => 0x3C,
        }
    }

    /// RSA with SHA-256: the only kinds CitrusTool (like ctrtool) can check.
    pub fn is_rsa_sha256(self) -> bool {
        matches!(
            self,
            SignatureType::Rsa4096Sha256 | SignatureType::Rsa2048Sha256
        )
    }

    /// Length of the signature block: type, signature, padding and the 0x40-byte issuer.
    pub fn block_len(self) -> usize {
        match self {
            SignatureType::Rsa4096Sha1 | SignatureType::Rsa4096Sha256 => 0x280,
            SignatureType::Rsa2048Sha1 | SignatureType::Rsa2048Sha256 => 0x180,
            SignatureType::EccSha1 | SignatureType::EccSha256 => 0xC0,
        }
    }
}

impl fmt::Display for SignatureType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            SignatureType::Rsa4096Sha1 => "RSA-4096 SHA-1",
            SignatureType::Rsa2048Sha1 => "RSA-2048 SHA-1",
            SignatureType::EccSha1 => "ECC SHA-1",
            SignatureType::Rsa4096Sha256 => "RSA-4096 SHA-256",
            SignatureType::Rsa2048Sha256 => "RSA-2048 SHA-256",
            SignatureType::EccSha256 => "ECC SHA-256",
        })
    }
}

/// The kind of public key a certificate carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublicKeyType {
    Rsa4096,
    Rsa2048,
    Ecc,
}

impl PublicKeyType {
    pub fn from_u32(value: u32) -> Option<PublicKeyType> {
        Some(match value {
            0 => PublicKeyType::Rsa4096,
            1 => PublicKeyType::Rsa2048,
            2 => PublicKeyType::Ecc,
            _ => return None,
        })
    }

    /// Length of the key block, padding included.
    pub fn block_len(self) -> usize {
        match self {
            PublicKeyType::Rsa4096 => 0x238,
            PublicKeyType::Rsa2048 => 0x138,
            PublicKeyType::Ecc => 0x78,
        }
    }
}

impl fmt::Display for PublicKeyType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PublicKeyType::Rsa4096 => "RSA-4096",
            PublicKeyType::Rsa2048 => "RSA-2048",
            PublicKeyType::Ecc => "ECC",
        })
    }
}

/// The parts of a certificate CitrusTool shows; the raw bytes stay in the chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Certificate {
    pub signature_type: SignatureType,
    pub issuer: String,
    pub subject: String,
    pub key_type: PublicKeyType,
    /// Length of the whole certificate in bytes.
    pub len: usize,
    /// Position of the certificate in its chain (0 for a lone certificate).
    pub offset: usize,
    /// The public RSA modulus (big-endian); empty for an ECC key.
    pub modulus: Vec<u8>,
    /// The public RSA exponent (0 for an ECC key).
    pub exponent: u32,
    /// The signature over [`Certificate::signed_range`].
    pub signature: Vec<u8>,
}

impl Certificate {
    /// The signed bytes, relative to the start of the certificate: issuer to end.
    pub fn signed_range(&self) -> std::ops::Range<usize> {
        self.signature_type.block_len() - ISSUER_LEN..self.len
    }
}

fn too_short(needed: usize, actual: usize) -> FormatError {
    FormatError::TooShort {
        what: "certificate",
        needed,
        actual,
    }
}

/// Parses the certificate at the start of `bytes`.
pub fn parse_certificate(bytes: &[u8]) -> Result<Certificate, FormatError> {
    if bytes.len() < 4 {
        return Err(too_short(4, bytes.len()));
    }
    let signature_type =
        SignatureType::from_u32(read_u32_be(bytes, 0)).ok_or(FormatError::BadValue {
            what: "certificate signature type",
        })?;
    let block = signature_type.block_len();
    let header_end = block + CERT_HEADER_LEN;
    if bytes.len() < block + 4 {
        return Err(too_short(header_end, bytes.len()));
    }
    let key_type =
        PublicKeyType::from_u32(read_u32_be(bytes, block)).ok_or(FormatError::BadValue {
            what: "certificate key type",
        })?;
    let len = header_end + key_type.block_len();
    if bytes.len() < len {
        return Err(too_short(len, bytes.len()));
    }
    let modulus_len = match key_type {
        PublicKeyType::Rsa4096 => 0x200,
        PublicKeyType::Rsa2048 => 0x100,
        PublicKeyType::Ecc => 0,
    };
    Ok(Certificate {
        signature_type,
        issuer: ascii_field(&bytes[block - ISSUER_LEN..block]),
        subject: ascii_field(&bytes[block + 4..block + 4 + 0x40]),
        key_type,
        len,
        offset: 0,
        modulus: bytes[header_end..header_end + modulus_len].to_vec(),
        exponent: if modulus_len > 0 {
            read_u32_be(bytes, header_end + modulus_len)
        } else {
            0
        },
        signature: bytes[4..4 + signature_type.signature_len()].to_vec(),
    })
}

/// Parses certificates back to back until the end of `bytes`.
pub fn parse_cert_chain(bytes: &[u8]) -> Result<Vec<Certificate>, FormatError> {
    let mut chain = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let mut cert = parse_certificate(&bytes[at..])?;
        cert.offset = at;
        at += cert.len;
        chain.push(cert);
    }
    Ok(chain)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::FormatError;
    use crate::test_support::cia::build_cert_chain;

    #[test]
    fn parses_the_retail_shaped_chain() {
        let chain = parse_cert_chain(&build_cert_chain()).unwrap();
        let names: Vec<_> = chain
            .iter()
            .map(|c| (c.issuer.as_str(), c.subject.as_str(), c.len))
            .collect();
        assert_eq!(
            names,
            [
                ("Root", "CA00000003", 0x400),
                ("Root-CA00000003", "XS0000000c", 0x300),
                ("Root-CA00000003", "CP0000000b", 0x300)
            ]
        );
        assert_eq!(
            (chain[0].signature_type, chain[1].key_type),
            (SignatureType::Rsa4096Sha256, PublicKeyType::Rsa2048)
        );
    }

    #[test]
    fn certificates_carry_their_public_exponent() {
        let chain = parse_cert_chain(&build_cert_chain()).unwrap();
        assert!(
            chain
                .iter()
                .all(|c| c.exponent == 65537 && c.modulus.len() == 0x100)
        );
    }

    #[test]
    fn truncated_chain_and_unknown_types_are_errors() {
        let chain = build_cert_chain();
        assert_eq!(
            parse_cert_chain(&chain[..0x9FF]).unwrap_err(),
            FormatError::TooShort {
                what: "certificate",
                needed: 0x300,
                actual: 0x2FF
            }
        );
        let mut bad = chain.clone();
        bad[3] = 0x07;
        assert_eq!(
            parse_cert_chain(&bad).unwrap_err(),
            FormatError::BadValue {
                what: "certificate signature type"
            }
        );
    }
}
