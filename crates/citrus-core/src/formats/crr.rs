//! CRR files (`.crr/static.crr` in a title's RomFS): the list of CRO hashes a title may load,
//! with a certificate signed by Nintendo and a body signed by that certificate's key.
//!
//! Layout as ctrtool's `ntd/n3ds/crr.h`: header 0x20 bytes ("CRR0"), certificate at 0x20
//! (mask, pattern, 0x18 reserved, public key at 0x40, signature at 0x140 over 0x20..0x140), body
//! header at 0x240 (signature 0x240..0x340, then unique ID, size, hash offset and count).

use super::{FormatError, read_u32_le};
use crate::reader::signatures::{SignatureCheck, SignatureStatus};

/// The fixed part of a CRR, up to and including the body header.
pub const CRR_HEADER_LEN: usize = 0x360;

/// The fields of a CRR that `info` shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crr {
    pub unique_id_mask: u32,
    pub unique_id_pattern: u32,
    pub unique_id: u32,
    /// The size of the CRR as its body header states it.
    pub size: u32,
    pub hash_offset: u32,
    pub num_hash: u32,
}

impl Crr {
    pub fn parse(bytes: &[u8]) -> Result<Crr, FormatError> {
        let header = super::header_bytes(bytes, CRR_HEADER_LEN, "CRR")?;
        if &header[..4] != b"CRR0" {
            return Err(FormatError::BadMagic { what: "CRR" });
        }
        let crr = Crr {
            unique_id_mask: read_u32_le(header, 0x20),
            unique_id_pattern: read_u32_le(header, 0x24),
            unique_id: read_u32_le(header, 0x340),
            size: read_u32_le(header, 0x344),
            hash_offset: read_u32_le(header, 0x350),
            num_hash: read_u32_le(header, 0x354),
        };
        let bad = FormatError::OutOfBounds {
            what: "CRR hash list",
        };
        if u64::from(crr.size) > bytes.len() as u64 {
            return Err(FormatError::OutOfBounds { what: "CRR size" });
        }
        if u64::from(crr.hash_offset) < CRR_HEADER_LEN as u64
            || crr.hashes_end() > u64::from(crr.size)
        {
            return Err(bad);
        }
        Ok(crr)
    }

    /// The end of the hash list: the end of the signed body.
    pub fn hashes_end(&self) -> u64 {
        u64::from(self.hash_offset) + 0x20 * u64::from(self.num_hash)
    }
}

/// The two signatures of a CRR, as ctrtool checks them: `"CRR certificate"` (Nintendo's CRR key
/// over 0x20..0x140) and `"CRR body"` (the certificate's key over 0x340 to the end of the hashes).
pub fn crr_signatures(bytes: &[u8]) -> Result<[SignatureCheck; 2], FormatError> {
    let crr = Crr::parse(bytes)?;
    let verify = |message: &[u8], signature: &[u8], modulus: &[u8]| {
        if crate::crypto::rsa_pkcs1_sha256_verify(
            message,
            signature,
            modulus,
            crate::pki::PUBLIC_EXPONENT,
        ) {
            SignatureStatus::Valid
        } else {
            SignatureStatus::Invalid
        }
    };
    let end = crr.hashes_end() as usize;
    Ok([
        SignatureCheck {
            object: "CRR certificate".to_string(),
            status: verify(
                &bytes[0x20..0x140],
                &bytes[0x140..0x240],
                &crate::pki::CRR_MODULUS,
            ),
        },
        SignatureCheck {
            object: "CRR body".to_string(),
            status: verify(
                &bytes[0x340..end],
                &bytes[0x240..0x340],
                &bytes[0x40..0x140],
            ),
        },
    ])
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A CRR with zero signatures and `num_hash` hashes; size 0x1000.
    pub(crate) fn build_crr(num_hash: u32) -> Vec<u8> {
        let mut crr = vec![0u8; 0x1000];
        crr[..4].copy_from_slice(b"CRR0");
        crr[0x20..0x24].copy_from_slice(&0xFFFF_FF00u32.to_le_bytes());
        crr[0x24..0x28].copy_from_slice(&0x0008_C400u32.to_le_bytes());
        crr[0x40..0x140].fill(0x77); // the body key
        crr[0x340..0x344].copy_from_slice(&0x0008_C401u32.to_le_bytes());
        crr[0x344..0x348].copy_from_slice(&0x1000u32.to_le_bytes());
        crr[0x350..0x354].copy_from_slice(&0x360u32.to_le_bytes());
        crr[0x354..0x358].copy_from_slice(&num_hash.to_le_bytes());
        for i in 0..(num_hash as usize).min((0x1000 - 0x360) / 0x20) {
            crr[0x360 + 0x20 * i..0x380 + 0x20 * i].fill(i as u8 + 1);
        }
        crr
    }

    #[test]
    fn crr_parses_and_checks_geometry() {
        let crr = Crr::parse(&build_crr(2)).unwrap();
        assert_eq!(
            (crr.unique_id, crr.num_hash, crr.hash_offset),
            (0x0008_C401, 2, 0x360)
        );
        assert_eq!(crr.hashes_end(), 0x3A0);
        let [certificate, body] = crr_signatures(&build_crr(2)).unwrap();
        assert_eq!(certificate.object, "CRR certificate");
        assert_eq!(body.object, "CRR body");
        assert_eq!(
            (certificate.status, body.status),
            (SignatureStatus::Invalid, SignatureStatus::Invalid)
        );
    }

    #[test]
    fn crr_hash_geometry_past_the_body_is_refused() {
        assert!(Crr::parse(&build_crr(0x100)).is_err());
        let mut huge = build_crr(1);
        huge[0x354..0x358].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Crr::parse(&huge).is_err());
        assert!(crr_signatures(&huge).is_err());
        let mut size = build_crr(1);
        size[0x344..0x348].copy_from_slice(&0x2000u32.to_le_bytes());
        assert!(Crr::parse(&size).is_err(), "a size past the file");
        assert!(Crr::parse(&build_crr(1)[..0x35F]).is_err());
        let mut magic = build_crr(1);
        magic[0] = b'X';
        assert!(Crr::parse(&magic).is_err());
    }
}
