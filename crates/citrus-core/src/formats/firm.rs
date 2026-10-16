//! FIRM images and the encrypted ARM9 section of New 3DS firmware.

use zeroize::Zeroizing;

use super::{FormatError, header_bytes, read_array16, read_u32_le, sub_slice};
use crate::crypto::aes_ctr_apply;
use crate::keys::{AesKey, scramble};

const FIRM_HEADER_LEN: usize = 0x200;
const SECTION_TABLE: usize = 0x40;
const SECTION_ENTRY_LEN: usize = 0x30;
const ARM9_COPY_METHOD: u32 = 0;
const ARM9_HEADER_LEN: usize = 0x800;
const ARM9_SIZE_FIELD: std::ops::Range<usize> = 0x30..0x38;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirmSection {
    pub offset: u32,
    pub load_address: u32,
    pub size: u32,
    pub copy_method: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirmHeader {
    pub arm11_entry: u32,
    pub arm9_entry: u32,
    pub sections: [FirmSection; 4],
}

impl FirmHeader {
    pub fn parse(firm: &[u8]) -> Result<FirmHeader, FormatError> {
        let header = header_bytes(firm, FIRM_HEADER_LEN, "FIRM header")?;
        if &header[..4] != b"FIRM" {
            return Err(FormatError::BadMagic {
                what: "FIRM header",
            });
        }
        let sections = std::array::from_fn(|i| {
            let at = SECTION_TABLE + i * SECTION_ENTRY_LEN;
            FirmSection {
                offset: read_u32_le(header, at),
                load_address: read_u32_le(header, at + 4),
                size: read_u32_le(header, at + 8),
                copy_method: read_u32_le(header, at + 12),
            }
        });
        Ok(FirmHeader {
            arm11_entry: read_u32_le(header, 0x08),
            arm9_entry: read_u32_le(header, 0x0C),
            sections,
        })
    }

    /// Returns the bytes of the ARM9 section (copy method 0) of `firm`.
    pub fn arm9_section<'a>(&self, firm: &'a [u8]) -> Result<&'a [u8], FormatError> {
        let section = self
            .sections
            .iter()
            .find(|s| s.copy_method == ARM9_COPY_METHOD && s.size != 0)
            .ok_or(FormatError::MissingArm9Section)?;
        sub_slice(
            firm,
            section.offset as usize,
            section.size as usize,
            "FIRM ARM9 section",
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arm9SectionHeader {
    pub enc_key_x_15: [u8; 16],
    pub key_y: [u8; 16],
    pub ctr: [u8; 16],
    pub binary_size: usize,
    pub enc_key_x_16: [u8; 16],
}

impl Arm9SectionHeader {
    pub fn parse(section: &[u8]) -> Result<Arm9SectionHeader, FormatError> {
        let header = header_bytes(section, ARM9_HEADER_LEN, "ARM9 section header")?;
        Ok(Arm9SectionHeader {
            enc_key_x_15: read_array16(header, 0x00),
            key_y: read_array16(header, 0x10),
            ctr: read_array16(header, 0x20),
            binary_size: parse_ascii_size(&header[ARM9_SIZE_FIELD])?,
            enc_key_x_16: read_array16(header, 0x60),
        })
    }
}

/// Parses ASCII decimal digits up to the first NUL.
fn parse_ascii_size(field: &[u8]) -> Result<usize, FormatError> {
    let bad = FormatError::BadSizeField {
        what: "ARM9 section header",
    };
    let digits = field.split(|&b| b == 0).next().unwrap_or_default();
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return Err(bad);
    }
    std::str::from_utf8(digits)
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or(bad)
}

/// Decrypts the ARM9 binary that follows the section header, using `scramble(key_x, key_y)`.
pub fn decrypt_arm9_binary(
    section: &[u8],
    key_x: &AesKey,
) -> Result<Zeroizing<Vec<u8>>, FormatError> {
    let header = Arm9SectionHeader::parse(section)?;
    let mut binary = Zeroizing::new(
        sub_slice(section, ARM9_HEADER_LEN, header.binary_size, "ARM9 binary")?.to_vec(),
    );
    let key = scramble(key_x, &AesKey::from_bytes(header.key_y));
    aes_ctr_apply(&key, &header.ctr, &mut binary);
    Ok(binary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::FormatError;
    use crate::keys::AesKey;
    use crate::test_support::{build_arm9_section, build_firm};

    const KEY_Y: [u8; 16] = [0x22; 16];
    const CTR: [u8; 16] = [0x33; 16];
    const BINARY: [u8; 64] = [0xCD; 64];

    fn section() -> Vec<u8> {
        build_arm9_section(
            [0x01; 16],
            KEY_Y,
            CTR,
            [0x02; 16],
            &BINARY,
            &AesKey::from_bytes([0x44; 16]),
            &[],
        )
    }

    #[test]
    fn parses_firm_header_and_finds_arm9_section() {
        let section = section();
        let firm = build_firm(&section);
        let header = FirmHeader::parse(&firm).unwrap();
        assert_eq!(header.arm9_entry, 0x0800_6000);
        assert_eq!(header.sections[2].offset, 0x200);
        assert_eq!(header.sections[2].copy_method, 0);
        assert_eq!(header.sections[0].copy_method, 1);
        assert!(
            header.arm9_section(&firm).unwrap() == section.as_slice(),
            "ARM9 section differs"
        );
    }

    #[test]
    fn parses_arm9_section_header() {
        let header = Arm9SectionHeader::parse(&section()).unwrap();
        assert_eq!(header.binary_size, 64);
        assert_eq!(header.key_y, KEY_Y);
        assert_eq!(header.ctr, CTR);
        assert_eq!(header.enc_key_x_15, [0x01; 16]);
        assert_eq!(header.enc_key_x_16, [0x02; 16]);
    }

    #[test]
    fn decrypts_arm9_binary() {
        let binary = decrypt_arm9_binary(&section(), &AesKey::from_bytes([0x44; 16])).unwrap();
        assert!(
            *binary == BINARY,
            "decrypted ARM9 binary differs from the original"
        );
    }

    #[test]
    fn bad_size_field_is_an_error() {
        let mut section = section();
        section[0x30..0x32].copy_from_slice(b"6x");
        assert_eq!(
            Arm9SectionHeader::parse(&section),
            Err(FormatError::BadSizeField {
                what: "ARM9 section header"
            })
        );
    }

    #[test]
    fn truncated_arm9_section_is_an_error() {
        let section = section();
        assert_eq!(
            decrypt_arm9_binary(&section[..0x800 + 32], &AesKey::from_bytes([0x44; 16]))
                .map(|_| ()),
            Err(FormatError::OutOfBounds {
                what: "ARM9 binary"
            })
        );
        assert_eq!(
            Arm9SectionHeader::parse(&section[..0x100]),
            Err(FormatError::TooShort {
                what: "ARM9 section header",
                needed: 0x800,
                actual: 0x100
            })
        );
    }

    #[test]
    fn firm_without_arm9_section_is_an_error() {
        let mut firm = build_firm(&section());
        firm[0x40 + 2 * 0x30 + 12] = 1;
        let header = FirmHeader::parse(&firm).unwrap();
        assert_eq!(
            header.arm9_section(&firm),
            Err(FormatError::MissingArm9Section)
        );
        firm[0] = b'X';
        assert_eq!(
            FirmHeader::parse(&firm),
            Err(FormatError::BadMagic {
                what: "FIRM header"
            })
        );
    }
}
