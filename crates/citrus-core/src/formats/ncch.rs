//! NCCH header parsing, the crypto mode, and ExeFS decryption for system titles.

use std::fmt;
use std::ops::Range;

use zeroize::Zeroizing;

use super::{
    FormatError, ascii_field, header_bytes, read_array16, read_u16_le, read_u32_le, read_u64_le,
    sub_slice,
};
use crate::crypto::aes_ctr_apply;
use crate::keys::{AesKey, KeyKind, KeyName, scramble};

const HEADER_LEN: usize = 0x200;
const BASE_UNIT: u64 = 0x200;
const MAX_UNIT_LOG: u8 = 7;
const NO_CRYPTO: u8 = 0x04;
const FIXED_KEY: u8 = 0x01;
const SEEDED: u8 = 0x20;
const SYSTEM_TITLE_BIT: u64 = 1 << 36;
const ACCESS_DESCRIPTOR_LEN: u64 = 0x400;

/// One region of an NCCH, in bytes. A size of 0 means the region is absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NcchRegion {
    pub offset: u64,
    pub size: u64,
    /// Length of the hashed start of the region (ExeFS and RomFS only).
    pub hash_size: u64,
}

impl NcchRegion {
    pub fn is_present(&self) -> bool {
        self.size > 0
    }
}

/// Which part of an NCCH an AES-CTR counter is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NcchSection {
    ExHeader = 1,
    ExeFs = 2,
    RomFs = 3,
}

/// The NCCH header. Of the signature only the KeyY (its first 16 bytes) is kept, as an
/// [`AesKey`] so that `Debug` never shows it.
#[derive(Debug, Clone)]
pub struct NcchHeader {
    pub key_y: AesKey,
    /// Size of the whole NCCH in bytes.
    pub content_size: u64,
    pub partition_id: u64,
    pub maker_code: String,
    pub format_version: u16,
    pub program_id: u64,
    pub logo_hash: [u8; 32],
    pub product_code: String,
    pub exheader_hash: [u8; 32],
    pub exheader_size: u32,
    pub flags: [u8; 8],
    pub plain: NcchRegion,
    pub logo: NcchRegion,
    pub exefs: NcchRegion,
    pub romfs: NcchRegion,
    pub exefs_hash: [u8; 32],
    pub romfs_hash: [u8; 32],
}

fn hash_at(header: &[u8], at: usize) -> [u8; 32] {
    header[at..at + 32].try_into().expect("32 bytes")
}

impl NcchHeader {
    pub fn parse(bytes: &[u8]) -> Result<NcchHeader, FormatError> {
        let header = header_bytes(bytes, HEADER_LEN, "NCCH header")?;
        if &header[0x100..0x104] != b"NCCH" {
            return Err(FormatError::BadMagic {
                what: "NCCH header",
            });
        }
        let format_version = read_u16_le(header, 0x112);
        if !matches!(format_version, 0 | 2) {
            return Err(FormatError::UnsupportedNcchVersion {
                version: format_version,
            });
        }
        let flags: [u8; 8] = header[0x188..0x190].try_into().expect("eight bytes");
        if flags[6] > MAX_UNIT_LOG {
            return Err(FormatError::BadValue {
                what: "NCCH media unit",
            });
        }
        let unit = BASE_UNIT << flags[6];
        let bytes_at = |at: usize| u64::from(read_u32_le(header, at)) * unit;
        let exheader_size = read_u32_le(header, 0x180);
        if !matches!(exheader_size, 0 | 0x400) {
            return Err(FormatError::BadValue {
                what: "NCCH ExHeader size",
            });
        }
        let content_size = bytes_at(0x104);
        if content_size < HEADER_LEN as u64 {
            return Err(FormatError::BadValue {
                what: "NCCH content size",
            });
        }
        let region = |at: usize, hash_at: Option<usize>| NcchRegion {
            offset: bytes_at(at),
            size: bytes_at(at + 4),
            hash_size: hash_at.map_or(0, bytes_at),
        };
        let parsed = NcchHeader {
            key_y: AesKey::from_bytes(read_array16(header, 0x000)),
            content_size,
            partition_id: read_u64_le(header, 0x108),
            maker_code: ascii_field(&header[0x110..0x112]),
            format_version,
            program_id: read_u64_le(header, 0x118),
            logo_hash: hash_at(header, 0x130),
            product_code: ascii_field(&header[0x150..0x160]),
            exheader_hash: hash_at(header, 0x160),
            exheader_size,
            flags,
            plain: region(0x190, None),
            logo: region(0x198, None),
            exefs: region(0x1A0, Some(0x1A8)),
            romfs: region(0x1B0, Some(0x1B8)),
            exefs_hash: hash_at(header, 0x1C0),
            romfs_hash: hash_at(header, 0x1E0),
        };
        for (region, what) in [
            (parsed.plain, "NCCH plain region"),
            (parsed.logo, "NCCH logo"),
            (parsed.exefs, "NCCH ExeFS"),
            (parsed.romfs, "NCCH RomFS"),
        ] {
            if region.is_present() && region.offset + region.size > content_size {
                return Err(FormatError::OutOfBounds { what });
            }
        }
        for (region, what) in [
            (parsed.exefs, "NCCH ExeFS hash region"),
            (parsed.romfs, "NCCH RomFS hash region"),
        ] {
            if region.hash_size > region.size {
                return Err(FormatError::BadValue { what });
            }
        }
        if let Some(range) = parsed.exheader_region() {
            if range.end > content_size {
                return Err(FormatError::OutOfBounds {
                    what: "NCCH ExHeader",
                });
            }
        }
        Ok(parsed)
    }

    /// Bytes per media unit: `0x200 << flags[6]`.
    pub fn media_unit(&self) -> u64 {
        BASE_UNIT << self.flags[6]
    }

    /// The ExHeader plus its access descriptor, when the NCCH has an ExHeader.
    pub fn exheader_region(&self) -> Option<Range<u64>> {
        (self.exheader_size > 0).then(|| {
            let start = HEADER_LEN as u64;
            start..start + u64::from(self.exheader_size) + ACCESS_DESCRIPTOR_LEN
        })
    }

    /// The crypto mode, with ctrtool's precedence: NoCrypto, then fixed key, then secure.
    pub fn crypto(&self) -> NcchCrypto {
        let other = self.flags[7];
        if other & NO_CRYPTO != 0 {
            NcchCrypto::None
        } else if other & FIXED_KEY != 0 {
            NcchCrypto::FixedKey {
                system: self.partition_id & SYSTEM_TITLE_BIT != 0,
            }
        } else {
            NcchCrypto::Secure {
                method: self.flags[3],
                seeded: other & SEEDED != 0,
            }
        }
    }

    /// AES-CTR counter of `section`: partition ID big-endian, the section byte, then zeros.
    pub fn counter(&self, section: NcchSection) -> [u8; 16] {
        let mut counter = [0u8; 16];
        counter[..8].copy_from_slice(&self.partition_id.to_be_bytes());
        counter[8] = section as u8;
        counter
    }

    pub fn form_type(&self) -> u8 {
        self.flags[5] & 3
    }

    pub fn content_type(&self) -> u8 {
        self.flags[5] >> 2
    }

    pub fn content_type_name(&self) -> &'static str {
        match self.content_type() {
            0 => "application",
            1 => "system update",
            2 => "manual",
            3 => "child",
            4 => "trial",
            5 => "extended system update",
            _ => "unknown",
        }
    }

    /// "CXI" for format version 2, "CFA" for 0.
    pub fn kind_name(&self) -> &'static str {
        if self.format_version == 2 {
            "CXI"
        } else {
            "CFA"
        }
    }
}

/// How an NCCH is encrypted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NcchCrypto {
    /// The NoCrypto flag is set.
    None,
    /// The fixed system or application key.
    FixedKey { system: bool },
    /// Keyslot 0 uses KeyX 0x2C, keyslot 1 the KeyX of `method`.
    Secure { method: u8, seeded: bool },
}

/// The KeyX slot of a secure crypto method.
pub fn secure_key_x_slot(method: u8) -> Option<u8> {
    match method {
        0x00 => Some(0x2C),
        0x01 => Some(0x25),
        0x0A => Some(0x18),
        0x0B => Some(0x1B),
        _ => None,
    }
}

fn method_name(method: u8) -> &'static str {
    match method {
        0x00 => "original",
        0x01 => "7.x",
        0x0A => "9.3",
        0x0B => "9.6",
        _ => "unknown",
    }
}

fn key_x(slot: u8) -> KeyName {
    KeyName::Slot {
        slot,
        kind: KeyKind::X,
    }
}

impl NcchCrypto {
    /// The keys reading this NCCH needs, or why this mode cannot be read yet.
    pub fn required_keys(&self) -> Result<Vec<KeyName>, FormatError> {
        match *self {
            NcchCrypto::None => Ok(vec![]),
            NcchCrypto::FixedKey { .. } => Err(FormatError::Unsupported {
                what: "fixed-key NCCH crypto",
            }),
            NcchCrypto::Secure { seeded: true, .. } => Err(FormatError::Unsupported {
                what: "seed crypto",
            }),
            NcchCrypto::Secure { method, .. } => {
                let slot =
                    secure_key_x_slot(method).ok_or(FormatError::UnsupportedCrypto { method })?;
                let mut keys = vec![key_x(0x2C)];
                if slot != 0x2C {
                    keys.push(key_x(slot));
                }
                Ok(keys)
            }
        }
    }
}

impl fmt::Display for NcchCrypto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            NcchCrypto::None => f.write_str("none"),
            NcchCrypto::FixedKey { system: true } => f.write_str("fixed key (system)"),
            NcchCrypto::FixedKey { system: false } => f.write_str("fixed key (application)"),
            NcchCrypto::Secure { method, seeded } => {
                write!(f, "secure, method {method:#04x} ({})", method_name(method))?;
                if seeded {
                    f.write_str(", seeded")?;
                }
                Ok(())
            }
        }
    }
}

/// Returns the plaintext ExeFS of `ncch`. Encrypted NCCHs must use the original crypto (slot 0x2C).
pub fn decrypt_exefs(ncch: &[u8], key_x_2c: &AesKey) -> Result<Zeroizing<Vec<u8>>, FormatError> {
    let header = NcchHeader::parse(ncch)?;
    let (Ok(offset), Ok(size)) = (
        usize::try_from(header.exefs.offset),
        usize::try_from(header.exefs.size),
    ) else {
        return Err(FormatError::OutOfBounds { what: "NCCH ExeFS" });
    };
    let mut exefs = Zeroizing::new(sub_slice(ncch, offset, size, "NCCH ExeFS")?.to_vec());
    match header.crypto() {
        NcchCrypto::None => {}
        NcchCrypto::Secure {
            method: 0,
            seeded: false,
        } => {
            let key = scramble(key_x_2c, &header.key_y);
            aes_ctr_apply(&key, &header.counter(NcchSection::ExeFs), &mut exefs);
        }
        _ => {
            return Err(FormatError::UnsupportedCrypto {
                method: header.flags[3],
            });
        }
    }
    Ok(exefs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::FormatError;
    use crate::formats::exefs::exefs_file;
    use crate::keys::{AesKey, KeyKind, KeyName};
    use crate::test_support::build_ncch;
    use crate::test_support::ncch::{NcchSpec, build_ncch_spec, dummy_keys};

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

    fn sample() -> NcchHeader {
        NcchHeader::parse(&build_ncch_spec(&NcchSpec::sample_cxi(), &dummy_keys())).unwrap()
    }

    fn x(slot: u8) -> KeyName {
        KeyName::Slot {
            slot,
            kind: KeyKind::X,
        }
    }

    #[test]
    fn parses_the_header_fields_in_bytes() {
        let header = sample();
        assert!(*header.key_y.as_bytes() == [0x5A; 16], "KeyY differs");
        assert_eq!(
            (
                header.partition_id,
                header.program_id,
                header.format_version
            ),
            (0x0004_0000_00AB_C000, 0x0004_0000_00AB_C000, 2)
        );
        assert_eq!(
            (
                header.product_code.as_str(),
                header.maker_code.as_str(),
                header.exheader_size
            ),
            ("CTR-P-CTST", "01", 0x400)
        );
        assert_eq!(
            header.logo,
            NcchRegion {
                offset: 0xA00,
                size: 0x2000,
                hash_size: 0
            }
        );
        assert_eq!(
            header.plain,
            NcchRegion {
                offset: 0x2A00,
                size: 0x200,
                hash_size: 0
            }
        );
        assert_eq!(
            header.exefs,
            NcchRegion {
                offset: 0x2C00,
                size: 0x4400,
                hash_size: 0x200
            }
        );
        assert_eq!(
            header.romfs,
            NcchRegion {
                offset: 0x7000,
                size: 0x400,
                hash_size: 0x200
            }
        );
        assert_eq!(
            (
                header.content_size,
                header.media_unit(),
                header.exheader_region()
            ),
            (0x7400, 0x200, Some(0x200..0xA00))
        );
    }

    #[test]
    fn media_unit_scales_every_region() {
        let mut spec = NcchSpec::sample_cfa();
        spec.media_unit_log = 1;
        let header = NcchHeader::parse(&build_ncch_spec(&spec, &dummy_keys())).unwrap();
        assert_eq!(
            (header.media_unit(), header.romfs),
            (
                0x400,
                NcchRegion {
                    offset: 0x1000,
                    size: 0x800,
                    hash_size: 0x400
                }
            )
        );
    }

    #[test]
    fn crypto_follows_ctrtool_precedence() {
        let crypto = |method, other_flags, partition_id| {
            let spec = NcchSpec {
                method,
                other_flags,
                partition_id,
                ..NcchSpec::sample_cfa()
            };
            NcchHeader::parse(&build_ncch_spec(&spec, &dummy_keys()))
                .unwrap()
                .crypto()
        };
        assert_eq!(crypto(0x01, 0x05, 0x0004_0000_0000_0000), NcchCrypto::None);
        assert_eq!(
            crypto(0x00, 0x01, 0x0004_0010_0000_0000),
            NcchCrypto::FixedKey { system: true }
        );
        assert_eq!(
            crypto(0x00, 0x01, 0x0004_0000_0000_0000),
            NcchCrypto::FixedKey { system: false }
        );
        assert_eq!(
            crypto(0x0B, 0x20, 0x0004_0000_0000_0000),
            NcchCrypto::Secure {
                method: 0x0B,
                seeded: true
            }
        );
    }

    #[test]
    fn required_keys_name_slots_and_reject_unsupported_modes() {
        let secure = |method| NcchCrypto::Secure {
            method,
            seeded: false,
        };
        assert_eq!(secure(0x01).required_keys(), Ok(vec![x(0x2C), x(0x25)]));
        assert_eq!(secure(0x00).required_keys(), Ok(vec![x(0x2C)]));
        assert_eq!(secure(0x0A).required_keys(), Ok(vec![x(0x2C), x(0x18)]));
        assert_eq!(secure(0x0B).required_keys(), Ok(vec![x(0x2C), x(0x1B)]));
        assert_eq!(
            secure(0x02).required_keys(),
            Err(FormatError::UnsupportedCrypto { method: 0x02 })
        );
        assert_eq!(
            NcchCrypto::Secure {
                method: 0x01,
                seeded: true
            }
            .required_keys(),
            Err(FormatError::Unsupported {
                what: "seed crypto"
            })
        );
        assert_eq!(
            NcchCrypto::FixedKey { system: false }.required_keys(),
            Err(FormatError::Unsupported {
                what: "fixed-key NCCH crypto"
            })
        );
        assert_eq!(NcchCrypto::None.required_keys(), Ok(vec![]));
        assert_eq!(secure(0x01).to_string(), "secure, method 0x01 (7.x)");
    }

    #[test]
    fn counters_use_the_partition_id_and_section_type() {
        let header =
            NcchHeader::parse(&build_ncch_spec(&NcchSpec::sample_cfa(), &dummy_keys())).unwrap();
        assert_eq!(
            header.counter(NcchSection::RomFs),
            [
                0x00, 0x05, 0x00, 0x00, 0x00, 0xAB, 0xC0, 0x00, 3, 0, 0, 0, 0, 0, 0, 0
            ]
        );
    }

    #[test]
    fn invalid_headers_are_typed_errors() {
        let ncch = build_ncch_spec(&NcchSpec::sample_cxi(), &dummy_keys());
        let with = |at: usize, value: &[u8]| {
            let mut bytes = ncch[..0x200].to_vec();
            bytes[at..at + value.len()].copy_from_slice(value);
            NcchHeader::parse(&bytes)
        };
        assert_eq!(
            with(0x112, &1u16.to_le_bytes()).unwrap_err(),
            FormatError::UnsupportedNcchVersion { version: 1 }
        );
        assert_eq!(
            with(0x18E, &[8]).unwrap_err(),
            FormatError::BadValue {
                what: "NCCH media unit"
            }
        );
        assert_eq!(
            with(0x180, &0x800u32.to_le_bytes()).unwrap_err(),
            FormatError::BadValue {
                what: "NCCH ExHeader size"
            }
        );
        assert_eq!(
            with(0x1B4, &0x100u32.to_le_bytes()).unwrap_err(),
            FormatError::OutOfBounds { what: "NCCH RomFS" }
        );
        assert_eq!(
            NcchHeader::parse(&ncch[..0x1FF]).unwrap_err(),
            FormatError::TooShort {
                what: "NCCH header",
                needed: 0x200,
                actual: 0x1FF
            }
        );
        let mut bad_magic = ncch[..0x200].to_vec();
        bad_magic[0x100] = b'X';
        assert_eq!(
            NcchHeader::parse(&bad_magic).unwrap_err(),
            FormatError::BadMagic {
                what: "NCCH header"
            }
        );
    }

    #[test]
    fn header_debug_hides_the_key_y() {
        let debug = format!("{:?}", sample()).to_lowercase();
        assert!(
            !debug.contains("90, 90, 90") && !debug.contains("5a5a5a"),
            "NCCH header Debug output shows the KeyY"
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
        let exefs = decrypt_exefs(&ncch, &key_x()).unwrap();
        assert!(*exefs == ncch[0x200..], "plaintext ExeFS was altered");
    }

    #[test]
    fn truncated_ncch_is_an_error() {
        assert_eq!(
            decrypt_exefs(&ncch(true)[..0x300], &key_x()).map(|_| ()),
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
