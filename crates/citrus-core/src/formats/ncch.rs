//! NCCH header parsing and ExeFS decryption for system titles (original crypto only).

use zeroize::Zeroizing;

use super::{
    FormatError, header_bytes, read_array16, read_u16_le, read_u32_le, read_u64_le, sub_slice,
};
use crate::crypto::aes_ctr_apply;
use crate::keys::{AesKey, scramble};

const HEADER_LEN: usize = 0x200;
const MEDIA_UNIT: u64 = 0x200;
const NO_CRYPTO_FLAG: u8 = 0x04;
const EXEFS_COUNTER_TYPE: u8 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NcchHeader {
    /// First 16 bytes of the header signature; the per-title KeyY.
    pub key_y: [u8; 16],
    pub partition_id: u64,
    pub program_id: u64,
    pub format_version: u16,
    pub crypto_method: u8,
    pub flags7: u8,
    /// ExeFS offset from the start of the NCCH, in bytes.
    pub exefs_offset: u64,
    /// ExeFS size in bytes.
    pub exefs_size: u64,
}

impl NcchHeader {
    pub fn parse(bytes: &[u8]) -> Result<NcchHeader, FormatError> {
        let header = header_bytes(bytes, HEADER_LEN, "NCCH header")?;
        if &header[0x100..0x104] != b"NCCH" {
            return Err(FormatError::BadMagic {
                what: "NCCH header",
            });
        }
        Ok(NcchHeader {
            key_y: read_array16(header, 0x000),
            partition_id: read_u64_le(header, 0x108),
            program_id: read_u64_le(header, 0x118),
            format_version: read_u16_le(header, 0x112),
            crypto_method: header[0x18B],
            flags7: header[0x18F],
            exefs_offset: u64::from(read_u32_le(header, 0x1A0)) * MEDIA_UNIT,
            exefs_size: u64::from(read_u32_le(header, 0x1A4)) * MEDIA_UNIT,
        })
    }

    pub fn is_encrypted(&self) -> bool {
        self.flags7 & NO_CRYPTO_FLAG == 0
    }

    /// AES-CTR counter for the ExeFS region (format versions 0 and 2).
    pub fn exefs_counter(&self) -> Result<[u8; 16], FormatError> {
        if !matches!(self.format_version, 0 | 2) {
            return Err(FormatError::UnsupportedNcchVersion {
                version: self.format_version,
            });
        }
        let mut counter = [0u8; 16];
        counter[..8].copy_from_slice(&self.partition_id.to_be_bytes());
        counter[8] = EXEFS_COUNTER_TYPE;
        Ok(counter)
    }
}

/// Returns the plaintext ExeFS of `ncch`. Encrypted NCCHs must use the original crypto (slot 0x2C).
pub fn decrypt_exefs(ncch: &[u8], key_x_2c: &AesKey) -> Result<Zeroizing<Vec<u8>>, FormatError> {
    let header = NcchHeader::parse(ncch)?;
    let (Ok(offset), Ok(size)) = (
        usize::try_from(header.exefs_offset),
        usize::try_from(header.exefs_size),
    ) else {
        return Err(FormatError::OutOfBounds { what: "NCCH ExeFS" });
    };
    let mut exefs = Zeroizing::new(sub_slice(ncch, offset, size, "NCCH ExeFS")?.to_vec());
    if header.is_encrypted() {
        if header.crypto_method != 0 {
            return Err(FormatError::UnsupportedCrypto {
                method: header.crypto_method,
            });
        }
        let counter = header.exefs_counter()?;
        let key = scramble(key_x_2c, &AesKey::from_bytes(header.key_y));
        aes_ctr_apply(&key, &counter, &mut exefs);
    }
    Ok(exefs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::FormatError;
    use crate::formats::exefs::exefs_file;
    use crate::keys::AesKey;
    use crate::test_support::build_ncch;

    const KEY_Y: [u8; 16] = [0x11; 16];
    const PARTITION_ID: u64 = 0x0004_0138_2000_0003;
    const FIRM: [u8; 16] = [0xAB; 16];

    fn key_x() -> AesKey {
        AesKey::from_bytes([0x5C; 16])
    }

    fn ncch(encrypted: bool) -> Vec<u8> {
        build_ncch(
            &key_x(),
            KEY_Y,
            PARTITION_ID,
            &[(".firm", &FIRM)],
            encrypted,
        )
    }

    #[test]
    fn parses_header_fields() {
        let header = NcchHeader::parse(&ncch(true)).unwrap();
        assert_eq!(header.key_y, KEY_Y);
        assert_eq!(header.partition_id, PARTITION_ID);
        assert_eq!(header.program_id, PARTITION_ID);
        assert_eq!(header.format_version, 2);
        assert_eq!(header.crypto_method, 0);
        assert_eq!(header.flags7, 0);
        assert_eq!(header.exefs_offset, 0x200);
        assert_eq!(header.exefs_size, 0x400);
        assert!(header.is_encrypted());
    }

    #[test]
    fn exefs_counter_is_partition_id_big_endian_then_type_2() {
        let header = NcchHeader::parse(&ncch(true)).unwrap();
        assert_eq!(
            header.exefs_counter().unwrap(),
            [
                0x00, 0x04, 0x01, 0x38, 0x20, 0x00, 0x00, 0x03, 2, 0, 0, 0, 0, 0, 0, 0
            ]
        );
    }

    #[test]
    fn decrypts_original_crypto_exefs() {
        let exefs = decrypt_exefs(&ncch(true), &key_x()).unwrap();
        assert!(
            exefs_file(&exefs, ".firm").unwrap() == FIRM,
            "decrypted .firm differs from the original"
        );
    }

    #[test]
    fn plaintext_ncch_is_returned_unchanged() {
        let ncch = ncch(false);
        assert!(!NcchHeader::parse(&ncch).unwrap().is_encrypted());
        let exefs = decrypt_exefs(&ncch, &key_x()).unwrap();
        assert!(*exefs == ncch[0x200..], "plaintext ExeFS was altered");
    }

    #[test]
    fn bad_magic_is_an_error() {
        let mut ncch = ncch(true);
        ncch[0x100] = b'X';
        assert_eq!(
            NcchHeader::parse(&ncch),
            Err(FormatError::BadMagic {
                what: "NCCH header"
            })
        );
    }

    #[test]
    fn truncated_ncch_is_an_error() {
        let ncch = ncch(true);
        assert_eq!(
            NcchHeader::parse(&ncch[..0x100]),
            Err(FormatError::TooShort {
                what: "NCCH header",
                needed: 0x200,
                actual: 0x100
            })
        );
        assert_eq!(
            decrypt_exefs(&ncch[..0x300], &key_x()).map(|_| ()),
            Err(FormatError::OutOfBounds { what: "NCCH ExeFS" })
        );
    }

    #[test]
    fn seven_x_crypto_is_unsupported_here() {
        let mut ncch = ncch(true);
        ncch[0x18B] = 1;
        assert_eq!(
            decrypt_exefs(&ncch, &key_x()).map(|_| ()),
            Err(FormatError::UnsupportedCrypto { method: 1 })
        );
    }
}
