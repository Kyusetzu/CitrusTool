//! The NCSD header of a game card image (CCI): partition table, media geometry and card info.
//!
//! Layout as in ctrtool's `ntd/n3ds/cci.h`. Only structural fields are parsed: the initial data
//! (0x1000..0x1100) and the card device info (0x1200..0x1500) are key material and stay raw.

use super::{FormatError, read_u16_le, read_u32_le, read_u64_le};

/// Size of the CCI header in front of the first partition.
pub const CCI_HEADER_LEN: u64 = 0x4000;

/// One NCCH partition, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Partition {
    pub index: u8,
    pub offset: u64,
    pub size: u64,
}

/// The structural fields of a CCI header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NcsdHeader {
    pub media_id: u64,
    pub media_blocks: u32,
    pub block_size: u64,
    pub media_type: u8,
    pub fs_types: [u8; 8],
    pub crypto_types: [u8; 8],
    pub partitions: [Option<Partition>; 8],
    pub partition_ids: [u64; 8],
    /// Card2 save area, in blocks.
    pub writable_region: u32,
    pub media_size_used: u64,
    pub title_version: u16,
}

impl NcsdHeader {
    /// Parses the first [`CCI_HEADER_LEN`] bytes of a CCI. Like ctrtool, only Card1/Card2 media
    /// are accepted, partitions must not go backwards and must end inside the media.
    pub fn parse(header: &[u8]) -> Result<NcsdHeader, FormatError> {
        let header = super::header_bytes(header, CCI_HEADER_LEN as usize, "CCI header")?;
        if &header[0x100..0x104] != b"NCSD" {
            return Err(FormatError::BadMagic { what: "CCI header" });
        }
        let flags = &header[0x188..0x190];
        let media_type = flags[5];
        if !matches!(media_type, 1 | 2) {
            return Err(FormatError::Unsupported {
                what: "NCSD media type other than Card1 or Card2",
            });
        }
        if flags[6] > 23 {
            return Err(FormatError::BadValue {
                what: "NCSD block size",
            });
        }
        let block_size = 1u64 << (flags[6] + 9);
        let mut partitions = [None; 8];
        let mut partition_ids = [0u64; 8];
        let mut end = 0u64;
        for i in 0..8 {
            partition_ids[i] = read_u64_le(header, 0x190 + 8 * i);
            let offset = u64::from(read_u32_le(header, 0x120 + 8 * i)) * block_size;
            let size = u64::from(read_u32_le(header, 0x124 + 8 * i)) * block_size;
            if size == 0 {
                continue;
            }
            if offset < end.max(CCI_HEADER_LEN) {
                return Err(FormatError::BadValue {
                    what: "NCSD partition offsets",
                });
            }
            end = offset.checked_add(size).ok_or(FormatError::OutOfBounds {
                what: "NCSD partitions",
            })?;
            partitions[i] = Some(Partition {
                index: i as u8,
                offset,
                size,
            });
        }
        let parsed = NcsdHeader {
            media_id: read_u64_le(header, 0x108),
            media_blocks: read_u32_le(header, 0x104),
            block_size,
            media_type,
            fs_types: header[0x110..0x118].try_into().expect("8 bytes"),
            crypto_types: header[0x118..0x120].try_into().expect("8 bytes"),
            partitions,
            partition_ids,
            writable_region: read_u32_le(header, 0x200),
            media_size_used: read_u64_le(header, 0x300),
            title_version: read_u16_le(header, 0x310),
        };
        if parsed.used_end() > parsed.media_size() {
            return Err(FormatError::OutOfBounds {
                what: "NCSD partitions (past the media size)",
            });
        }
        Ok(parsed)
    }

    /// The end of the last partition.
    pub fn used_end(&self) -> u64 {
        self.partitions
            .iter()
            .flatten()
            .map(|p| p.offset + p.size)
            .max()
            .unwrap_or(CCI_HEADER_LEN)
    }

    pub fn media_size(&self) -> u64 {
        u64::from(self.media_blocks) * self.block_size
    }
}

/// Writes the partition table (`(index, offset, size)` in bytes; absent entries zero), the used
/// size at 0x300 and the copy of partition 0's NCCH header bytes 0x100..0x200 at 0x1100.
pub fn patch_ncsd_layout(
    header: &mut [u8],
    partitions: &[(u8, u64, u64)],
    used: u64,
    partition0_header: &[u8; 0x100],
) -> Result<(), FormatError> {
    if header.len() < CCI_HEADER_LEN as usize {
        return Err(FormatError::TooShort {
            what: "CCI header",
            needed: CCI_HEADER_LEN as usize,
            actual: header.len(),
        });
    }
    let block = 1u64 << (header[0x188 + 6] + 9);
    let blocks = |bytes: u64| {
        if bytes % block != 0 {
            return Err(FormatError::BadValue {
                what: "NCSD partition alignment",
            });
        }
        u32::try_from(bytes / block).map_err(|_| FormatError::BadValue {
            what: "NCSD partition size",
        })
    };
    header[0x120..0x160].fill(0);
    for &(index, offset, size) in partitions {
        let i = usize::from(index);
        if i >= 8 {
            return Err(FormatError::BadValue {
                what: "NCSD partition index",
            });
        }
        header[0x120 + 8 * i..0x124 + 8 * i].copy_from_slice(&blocks(offset)?.to_le_bytes());
        header[0x124 + 8 * i..0x128 + 8 * i].copy_from_slice(&blocks(size)?.to_le_bytes());
    }
    header[0x300..0x308].copy_from_slice(&used.to_le_bytes());
    header[0x1100..0x1200].copy_from_slice(partition0_header);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::cci::{CciSpec, build_cci};
    use crate::test_support::ncch::dummy_keys;

    fn sample() -> (CciSpec, Vec<u8>) {
        let spec = CciSpec::sample(&dummy_keys());
        let image = build_cci(&spec);
        (spec, image)
    }

    #[test]
    fn sample_header_parses() {
        let (spec, image) = sample();
        let header = NcsdHeader::parse(&image[..0x4000]).unwrap();
        assert_eq!((header.media_type, header.block_size), (2, 0x200));
        assert_eq!(header.media_size(), 0x1000 * 0x200);
        let present: Vec<Partition> = header.partitions.iter().flatten().copied().collect();
        let mut at = 0x4000u64;
        for (partition, (index, ncch)) in present.iter().zip(&spec.partitions) {
            let size = (ncch.len() as u64).next_multiple_of(0x200);
            assert_eq!(
                *partition,
                Partition {
                    index: *index,
                    offset: at,
                    size
                }
            );
            at += size;
        }
        assert_eq!(present.len(), 3);
        assert_eq!(header.used_end(), at);
        assert_eq!(header.media_size_used, at);
        assert_eq!(header.partition_ids[7], 0x1810_0000_00AB_C000);
        assert_eq!(header.writable_region, 0x0C00);
        assert_eq!(header.title_version, 0x10);
    }

    #[test]
    fn backwards_offsets_are_refused() {
        let (_, mut image) = sample();
        let (a, b) = (image[0x120..0x128].to_vec(), image[0x128..0x130].to_vec());
        image[0x120..0x128].copy_from_slice(&b);
        image[0x128..0x130].copy_from_slice(&a);
        assert!(NcsdHeader::parse(&image[..0x4000]).is_err());
    }

    #[test]
    fn used_end_past_media_is_refused() {
        let (_, mut image) = sample();
        image[0x104..0x108].copy_from_slice(&0x20u32.to_le_bytes());
        assert!(NcsdHeader::parse(&image[..0x4000]).is_err());
    }

    #[test]
    fn unsupported_media_type_is_refused() {
        for media_type in [0u8, 3] {
            let (_, mut image) = sample();
            image[0x188 + 5] = media_type;
            assert!(NcsdHeader::parse(&image[..0x4000]).is_err(), "{media_type}");
        }
    }

    #[test]
    fn short_header_and_bad_magic_are_refused() {
        let (_, image) = sample();
        assert!(NcsdHeader::parse(&image[..0x3FFF]).is_err());
        let mut bad = image[..0x4000].to_vec();
        bad[0x100] = b'X';
        assert!(NcsdHeader::parse(&bad).is_err());
    }

    #[test]
    fn overflowing_partition_table_is_refused_not_panicking() {
        let (_, mut image) = sample();
        image[0x188 + 6] = 23; // 2^32-byte blocks
        image[0x104..0x108].copy_from_slice(&u32::MAX.to_le_bytes());
        for i in 0..8 {
            image[0x120 + 8 * i..0x124 + 8 * i].copy_from_slice(&(u32::MAX - 1).to_le_bytes());
            image[0x124 + 8 * i..0x128 + 8 * i].copy_from_slice(&u32::MAX.to_le_bytes());
        }
        assert!(NcsdHeader::parse(&image[..0x4000]).is_err());
    }

    #[test]
    fn patch_writes_table_used_size_and_copy() {
        let (_, image) = sample();
        let mut header = image[..0x4000].to_vec();
        let copy = [0x77u8; 0x100];
        patch_ncsd_layout(
            &mut header,
            &[(0, 0x4000, 0x8000), (7, 0xC000, 0x400)],
            0xC400,
            &copy,
        )
        .unwrap();
        let parsed = NcsdHeader::parse(&header).unwrap();
        let present: Vec<Partition> = parsed.partitions.iter().flatten().copied().collect();
        assert_eq!(
            present,
            [
                Partition {
                    index: 0,
                    offset: 0x4000,
                    size: 0x8000
                },
                Partition {
                    index: 7,
                    offset: 0xC000,
                    size: 0x400
                },
            ]
        );
        assert_eq!(parsed.media_size_used, 0xC400);
        assert_eq!(&header[0x1100..0x1200], &copy[..]);
    }
}
