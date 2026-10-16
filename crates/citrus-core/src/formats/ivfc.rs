//! The IVFC hash tree around a RomFS.
//!
//! Level 2 is the RomFS image (3DSBrew's "level 3"), level 1 holds the hashes of its blocks,
//! level 0 those of level 1, and the master hash those of level 0. Physically the region is
//! header + master hash, level 2, level 0, level 1; the header's logical offsets are not used to
//! read.

use super::{FormatError, header_bytes, read_u32_le, read_u64_le};

pub const IVFC_HEADER_LEN: usize = 0x5C;
/// The master hash starts at the header length aligned to 0x10.
pub const MASTER_HASH_OFFSET: u64 = 0x60;
const TYPE_ROMFS: u32 = 0x0001_0000;
const HASH_LEN: u64 = 32;
const REGION_ALIGN: u64 = 0x1000;

/// One level entry of the IVFC header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IvfcLevel {
    pub logical_offset: u64,
    pub size: u64,
    pub block_log: u32,
}

impl IvfcLevel {
    pub fn block_size(&self) -> u64 {
        1 << self.block_log
    }

    /// Number of blocks of this level, the last one partly filled.
    pub fn blocks(&self) -> u64 {
        self.size.div_ceil(self.block_size())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IvfcHeader {
    pub master_hash_size: u32,
    pub levels: [IvfcLevel; 3],
}

impl IvfcHeader {
    pub fn parse(bytes: &[u8]) -> Result<IvfcHeader, FormatError> {
        let header = header_bytes(bytes, IVFC_HEADER_LEN, "IVFC header")?;
        if &header[..4] != b"IVFC" {
            return Err(FormatError::BadMagic {
                what: "IVFC header",
            });
        }
        if read_u32_le(header, 0x04) != TYPE_ROMFS {
            return Err(FormatError::Unsupported { what: "IVFC type" });
        }
        if read_u32_le(header, 0x54) as usize != IVFC_HEADER_LEN {
            return Err(FormatError::BadValue {
                what: "IVFC header size",
            });
        }
        let level = |at: usize| IvfcLevel {
            logical_offset: read_u64_le(header, at),
            size: read_u64_le(header, at + 8),
            block_log: read_u32_le(header, at + 16),
        };
        let parsed = IvfcHeader {
            master_hash_size: read_u32_le(header, 0x08),
            levels: [level(0x0C), level(0x24), level(0x3C)],
        };
        if parsed
            .levels
            .iter()
            .any(|l| !(9..=20).contains(&l.block_log))
        {
            return Err(FormatError::BadValue {
                what: "IVFC block size",
            });
        }
        let [l0, l1, l2] = parsed.levels;
        let chain = l1.size == l2.blocks() * HASH_LEN
            && l0.size == l1.blocks() * HASH_LEN
            && u64::from(parsed.master_hash_size) == l0.blocks() * HASH_LEN;
        if !chain {
            return Err(FormatError::BadValue {
                what: "IVFC level sizes",
            });
        }
        Ok(parsed)
    }
}

/// Physical positions of the IVFC parts inside the RomFS region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IvfcLayout {
    pub master_offset: u64,
    /// Start of level 2, the RomFS image.
    pub data_offset: u64,
    pub level0_offset: u64,
    pub level1_offset: u64,
    /// End of the region, 0x1000-aligned.
    pub end: u64,
}

impl IvfcLayout {
    pub fn compute(header: &IvfcHeader) -> Result<IvfcLayout, FormatError> {
        let [l0, l1, l2] = header.levels;
        let after = |start: u64, size: u64, align: u64| {
            start
                .checked_add(size)
                .and_then(|end| end.checked_next_multiple_of(align))
        };
        let compute = || -> Option<IvfcLayout> {
            let data_offset = after(
                MASTER_HASH_OFFSET,
                u64::from(header.master_hash_size),
                l2.block_size(),
            )?;
            let level0_offset = after(data_offset, l2.size, l0.block_size())?;
            let level1_offset = after(level0_offset, l0.size, l1.block_size())?;
            let end = after(level1_offset, l1.size, REGION_ALIGN)?;
            Some(IvfcLayout {
                master_offset: MASTER_HASH_OFFSET,
                data_offset,
                level0_offset,
                level1_offset,
                end,
            })
        };
        compute().ok_or(FormatError::OutOfBounds {
            what: "IVFC levels",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::FormatError;
    use crate::test_support::romfs::build_ivfc;

    #[test]
    fn parses_and_lays_out_a_built_image() {
        let image = build_ivfc(&[0x5A; 0x2345]);
        let header = IvfcHeader::parse(&image).unwrap();
        assert_eq!(
            (header.levels[2].size, header.master_hash_size),
            (0x2345, 0x20)
        );
        assert!(header.levels.iter().all(|level| level.block_log == 12));
        assert_eq!(
            IvfcLayout::compute(&header).unwrap(),
            IvfcLayout {
                master_offset: 0x60,
                data_offset: 0x1000,
                level0_offset: 0x4000,
                level1_offset: 0x5000,
                end: 0x6000
            }
        );
        assert_eq!(image.len(), 0x6000);
    }

    #[test]
    fn bad_headers_are_typed_errors() {
        let image = build_ivfc(&[0x5A; 0x2345]);
        let with = |at: usize, value: &[u8]| {
            let mut bytes = image[..0x60].to_vec();
            bytes[at..at + value.len()].copy_from_slice(value);
            IvfcHeader::parse(&bytes)
        };
        assert_eq!(
            with(0, b"IVFD").unwrap_err(),
            FormatError::BadMagic {
                what: "IVFC header"
            }
        );
        assert_eq!(
            with(4, &0x2_0000u32.to_le_bytes()).unwrap_err(),
            FormatError::Unsupported { what: "IVFC type" }
        );
        assert_eq!(
            with(0x54, &0x60u32.to_le_bytes()).unwrap_err(),
            FormatError::BadValue {
                what: "IVFC header size"
            }
        );
        assert_eq!(
            with(0x4C, &21u32.to_le_bytes()).unwrap_err(),
            FormatError::BadValue {
                what: "IVFC block size"
            }
        );
        assert_eq!(
            with(0x2C, &0x80u64.to_le_bytes()).unwrap_err(),
            FormatError::BadValue {
                what: "IVFC level sizes"
            }
        );
    }
}
