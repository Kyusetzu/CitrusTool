//! The extended header (ExHeader) of an executable NCCH.

use super::{FormatError, ascii_field, header_bytes, read_u16_le, read_u32_le, read_u64_le};

/// Length of the ExHeader proper (system control info and access control info).
pub const EXHEADER_LEN: usize = 0x400;

/// One code segment of the code set: load address, size in 4 KiB pages and size in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodeSegment {
    pub address: u32,
    pub pages: u32,
    pub size: u32,
}

/// The ExHeader fields CitrusTool shows and needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExHeader {
    pub name: String,
    pub flags: u8,
    pub remaster_version: u16,
    pub text: CodeSegment,
    pub stack_size: u32,
    pub rodata: CodeSegment,
    pub data: CodeSegment,
    pub bss_size: u32,
    pub dependencies: Vec<u64>,
    pub save_data_size: u64,
    pub jump_id: u64,
    pub program_id: u64,
    pub core_version: u32,
}

fn segment(bytes: &[u8], at: usize) -> CodeSegment {
    CodeSegment {
        address: read_u32_le(bytes, at),
        pages: read_u32_le(bytes, at + 4),
        size: read_u32_le(bytes, at + 8),
    }
}

impl ExHeader {
    pub fn parse(bytes: &[u8]) -> Result<ExHeader, FormatError> {
        let exheader = header_bytes(bytes, EXHEADER_LEN, "ExHeader")?;
        Ok(ExHeader {
            name: ascii_field(&exheader[..8]),
            flags: exheader[0x00D],
            remaster_version: read_u16_le(exheader, 0x00E),
            text: segment(exheader, 0x010),
            stack_size: read_u32_le(exheader, 0x01C),
            rodata: segment(exheader, 0x020),
            data: segment(exheader, 0x030),
            bss_size: read_u32_le(exheader, 0x03C),
            dependencies: (0..48)
                .map(|i| read_u64_le(exheader, 0x040 + 8 * i))
                .filter(|&id| id != 0)
                .collect(),
            save_data_size: read_u64_le(exheader, 0x1C0),
            jump_id: read_u64_le(exheader, 0x1C8),
            program_id: read_u64_le(exheader, 0x200),
            core_version: read_u32_le(exheader, 0x208),
        })
    }

    /// `.code` in the ExeFS is LZ-compressed.
    pub fn is_code_compressed(&self) -> bool {
        self.flags & 0x01 != 0
    }

    pub fn is_sd_application(&self) -> bool {
        self.flags & 0x02 != 0
    }
}

/// Sets or clears the "code compressed" bit (bit 0 of the flags at 0x00D) of a raw ExHeader.
pub fn set_code_compressed(exheader: &mut [u8], compressed: bool) -> Result<(), FormatError> {
    let flags = exheader
        .get_mut(0x00D)
        .ok_or(FormatError::OutOfBounds { what: "ExHeader" })?;
    *flags = (*flags & !1) | u8::from(compressed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::ncch::build_exheader;

    #[test]
    fn code_compressed_bit_toggles() {
        let mut exheader = build_exheader("citrus", true, 1);
        set_code_compressed(&mut exheader, false).unwrap();
        assert_eq!(exheader[0x00D], 0x02);
        assert!(!ExHeader::parse(&exheader).unwrap().is_code_compressed());
        set_code_compressed(&mut exheader, true).unwrap();
        assert_eq!(exheader[0x00D], 0x03);
        assert!(set_code_compressed(&mut [0u8; 4], true).is_err());
    }

    #[test]
    fn parses_the_exheader_fields() {
        let exheader =
            ExHeader::parse(&build_exheader("citrus", true, 0x0004_0000_00AB_C000)).unwrap();
        assert_eq!(exheader.name, "citrus");
        assert!(exheader.is_code_compressed() && exheader.is_sd_application());
        assert_eq!(
            exheader.text,
            CodeSegment {
                address: 0x0010_0000,
                pages: 0x10,
                size: 0xF00C
            }
        );
        assert_eq!(
            (
                exheader.stack_size,
                exheader.bss_size,
                exheader.remaster_version
            ),
            (0x4000, 0x789, 3)
        );
        assert_eq!(
            exheader.dependencies,
            [0x0004_0130_0000_2402, 0x0004_0130_0000_1502]
        );
        assert_eq!(
            (
                exheader.save_data_size,
                exheader.jump_id,
                exheader.program_id,
                exheader.core_version
            ),
            (0x40_0000, 0x0004_0000_00AB_C000, 0x0004_0000_00AB_C000, 2)
        );
    }
}
