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

/// Where a title goes on a card: makerom's defaults for a title without an RSF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardLayout {
    /// 1 = Card1, 2 = Card2.
    pub media_type: u8,
    pub media_size: u64,
    /// 1 = NOR flash, 2 = none.
    pub card_device: u8,
    /// Start of the Card2 save area in bytes; `0xFFFF_FFFF` blocks for Card1.
    pub writable_region: u64,
}

/// makerom's card choice for `used` bytes of partitions and a save of `save_size` bytes (rounded
/// first as makerom does: up to 128K, 512K or a whole MiB).
pub fn card_layout(used: u64, save_size: u64) -> Result<CardLayout, FormatError> {
    const MIB: u64 = 1024 * 1024;
    const SIZES: [u64; 7] = [
        128 * MIB,
        256 * MIB,
        512 * MIB,
        1024 * MIB,
        2048 * MIB,
        4096 * MIB,
        8192 * MIB,
    ];
    // makerom's GetTitleSaveSize: a save takes 128K, 512K or whole MiB on a card
    const KIB: u64 = 1024;
    let save_size = match save_size {
        0 => 0,
        size if size < 128 * KIB => 128 * KIB,
        size if size > 128 * KIB && size < 512 * KIB => 512 * KIB,
        size if size > 512 * KIB => size.next_multiple_of(MIB),
        size => size,
    };
    if save_size > 2047 * MIB {
        return Err(FormatError::BadValue {
            what: "save data size (more than 2047 MiB)",
        });
    }
    let card2 = save_size >= MIB;
    let card_device = if save_size == 0 || card2 { 2 } else { 1 };
    // makerom's GetCciUnusedSize for Card2: space the card keeps for itself at its end
    let unused = |size: u64| match size / MIB {
        512 => Some(37_224_448u64),
        1024 => Some(73_924_608),
        2048 => Some(147_324_928),
        4096 => Some(294_649_856),
        8192 => Some(587_202_560),
        _ => None,
    };
    for size in SIZES {
        // makerom picks the first size strictly larger than the data
        if used > size || (!card2 && used == size) {
            continue;
        }
        if !card2 {
            return Ok(CardLayout {
                media_type: 1,
                media_size: size,
                card_device,
                writable_region: 0xFFFF_FFFF * 0x200,
            });
        }
        let Some(unused) = unused(size) else {
            continue;
        };
        let Some(writable) = size.checked_sub(unused + save_size) else {
            continue;
        };
        if used > writable {
            continue;
        }
        if save_size > size / 2 {
            return Err(FormatError::BadValue {
                what: "save data size (more than half the card)",
            });
        }
        return Ok(CardLayout {
            media_type: 2,
            media_size: size,
            card_device,
            writable_region: writable,
        });
    }
    Err(FormatError::BadValue {
        what: if card2 {
            "title size and save data size (no card of up to 8 GiB holds both)"
        } else {
            "title size (no card of up to 8 GiB holds it)"
        },
    })
}

/// Everything [`build_cci_header`] writes. `partitions` are `(index, offset, size, partition ID)`.
#[derive(Debug, Clone)]
pub struct CciHeaderSpec<'a> {
    pub media_id: u64,
    pub partitions: &'a [(u8, u64, u64, u64)],
    pub layout: CardLayout,
    pub used: u64,
    pub title_version: u16,
    pub partition0_header: &'a [u8; 0x100],
    /// Partition 0's partition ID: the initial data's key Y.
    pub card_id: u64,
}

/// A CCI header for `spec` as makerom writes one without signing keys.
pub fn build_cci_header(spec: &CciHeaderSpec) -> Result<Vec<u8>, FormatError> {
    const BLOCK: u64 = 0x200;
    let mut header = vec![0u8; CCI_HEADER_LEN as usize];
    // no signing key: makerom fills the signature with 0xFF
    header[..0x100].fill(0xFF);
    header[0x100..0x104].copy_from_slice(b"NCSD");
    let blocks = |bytes: u64, what| {
        if bytes % BLOCK != 0 {
            return Err(FormatError::BadValue { what });
        }
        u32::try_from(bytes / BLOCK).map_err(|_| FormatError::BadValue { what })
    };
    header[0x104..0x108]
        .copy_from_slice(&blocks(spec.layout.media_size, "media size")?.to_le_bytes());
    header[0x108..0x110].copy_from_slice(&spec.media_id.to_le_bytes());
    for &(index, offset, size, id) in spec.partitions {
        let i = usize::from(index);
        if i >= 8 {
            return Err(FormatError::BadValue {
                what: "NCSD partition index",
            });
        }
        header[0x120 + 8 * i..0x124 + 8 * i]
            .copy_from_slice(&blocks(offset, "NCSD partition offset")?.to_le_bytes());
        header[0x124 + 8 * i..0x128 + 8 * i]
            .copy_from_slice(&blocks(size, "NCSD partition size")?.to_le_bytes());
        header[0x190 + 8 * i..0x198 + 8 * i].copy_from_slice(&id.to_le_bytes());
    }
    // flags: card device, platform CTR, media type, block size 0x200
    header[0x188 + 3] = spec.layout.card_device;
    header[0x188 + 4] = 1;
    header[0x188 + 5] = spec.layout.media_type;
    let writable = if spec.layout.media_type == 2 {
        blocks(spec.layout.writable_region, "writable region")?
    } else {
        u32::MAX
    };
    header[0x200..0x204].copy_from_slice(&writable.to_le_bytes());
    // card info bitmask (BE): crypto type 3 (fixed zero key), card type S1
    header[0x204..0x208].copy_from_slice(&(3u32 << 6).to_be_bytes());
    header[0x300..0x308].copy_from_slice(&spec.used.to_le_bytes());
    header[0x310..0x312].copy_from_slice(&spec.title_version.to_le_bytes());
    // initial data: key Y = partition 0's partition ID; a zero title key, CCM-encrypted under the
    // zero key
    header[0x1000..0x1008].copy_from_slice(&spec.card_id.to_le_bytes());
    let (ciphertext, mac) = crate::crypto::aes_ccm_encrypt(
        &crate::keys::AesKey::from_bytes([0; 16]),
        &[0; 12],
        &[],
        &[0; 16],
        16,
    )
    .expect("fixed CCM parameters are valid");
    header[0x1010..0x1020].copy_from_slice(&ciphertext);
    header[0x1020..0x1030].copy_from_slice(&mac);
    header[0x1100..0x1200].copy_from_slice(spec.partition0_header);
    header[0x1200..].fill(0xFF);
    Ok(header)
}

/// For a card of crypto type 3 (fixed zero key): whether the initial data's MAC checks out.
/// `None` for crypto types 0–2, whose key is not available.
pub fn initial_data_ok(header: &[u8]) -> Option<bool> {
    if header.len() < 0x1040 || (header[0x207] >> 6) & 3 != 3 {
        return None;
    }
    let key = crate::keys::AesKey::from_bytes([0; 16]);
    let nonce = &header[0x1030..0x103C];
    let ccm = |data: &[u8]| crate::crypto::aes_ccm_encrypt(&key, nonce, &[], data, 16).ok();
    // CTR is its own inverse: "encrypting" the ciphertext gives the title key back
    let (title_key, _) = ccm(&header[0x1010..0x1020])?;
    let (_, mac) = ccm(&title_key)?;
    Some(mac == header[0x1020..0x1030])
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
    fn owner_cartridge_rule_reproduces_its_save_area() {
        let layout = card_layout(0x6BB9_4000, 0x10_0000).unwrap();
        assert_eq!(
            layout,
            CardLayout {
                media_type: 2,
                media_size: 0x8000_0000,
                card_device: 2,
                writable_region: 0x7728_0000,
            }
        );
    }

    #[test]
    fn small_save_is_card1_with_nor_flash() {
        let layout = card_layout(0x0700_0000, 0x8_0000).unwrap();
        assert_eq!(
            layout,
            CardLayout {
                media_type: 1,
                media_size: 0x0800_0000,
                card_device: 1,
                writable_region: 0xFFFF_FFFF * 0x200,
            }
        );
    }

    #[test]
    fn save_sizes_are_rounded_like_makerom() {
        // 64K → 128K: Card1 with NOR flash
        let small = card_layout(0x0100_0000, 0x1_0000).unwrap();
        assert_eq!((small.media_type, small.card_device), (1, 1));
        // 768K → 1 MiB: Card2
        let between = card_layout(0x0100_0000, 0xC_0000).unwrap();
        assert_eq!((between.media_type, between.card_device), (2, 2));
        // 1.5 MiB → 2 MiB: the save area moves down by 2 MiB, not 1.5
        let odd = card_layout(0x6BB9_4000, 0x18_0000).unwrap();
        assert_eq!(odd.writable_region, 0x8000_0000 - 147_324_928 - 0x20_0000);
    }

    #[test]
    fn save_over_2047_mib_is_refused() {
        let err = card_layout(0x100_0000, 2048 * 1024 * 1024).unwrap_err();
        assert!(err.to_string().contains("save"), "{err}");
        assert!(card_layout(0x100_0000, 0x10_0000).is_ok());
    }

    #[test]
    fn card1_size_is_strictly_larger_than_the_title() {
        let layout = card_layout(0x0800_0000, 0x8_0000).unwrap();
        assert_eq!((layout.media_type, layout.media_size), (1, 0x1000_0000));
    }

    #[test]
    fn a_title_no_card_holds_names_the_save_too() {
        let err = card_layout(0x1_FC00_0000, 0x10_0000).unwrap_err();
        assert!(err.to_string().contains("save"), "{err}");
    }

    #[test]
    fn media_size_grows_for_the_save_area() {
        let layout = card_layout(0x7730_0000, 0x10_0000).unwrap();
        assert_eq!((layout.media_type, layout.media_size), (2, 0x1_0000_0000));
    }

    #[test]
    fn too_large_save_is_refused() {
        assert!(card_layout(0x100_0000, 0x5000_0000).is_err());
        assert!(card_layout(0x2_0000_0001, 0).is_err(), "past 8 GiB");
    }

    #[test]
    fn built_header_parses_and_its_initial_data_checks_out() {
        let copy = [0x5Au8; 0x100];
        let table = [
            (0u8, 0x4000u64, 0x10_0000u64, 0x0004_0000_00AB_C000u64),
            (1, 0x10_4000, 0x2000, 0x0005_0000_00AB_C000),
        ];
        let layout = card_layout(0x10_6000, 0x10_0000).unwrap();
        let header = build_cci_header(&CciHeaderSpec {
            media_id: 0x0004_0000_00AB_C000,
            partitions: &table,
            layout,
            used: 0x10_6000,
            title_version: 0x0410,
            partition0_header: &copy,
            card_id: 0x0004_0000_00AB_C000,
        })
        .unwrap();
        assert_eq!(header.len(), 0x4000);
        let parsed = NcsdHeader::parse(&header).unwrap();
        assert_eq!(parsed.media_id, 0x0004_0000_00AB_C000);
        assert_eq!(
            parsed.partitions[1],
            Some(Partition {
                index: 1,
                offset: 0x10_4000,
                size: 0x2000
            })
        );
        assert_eq!(parsed.partition_ids[1], 0x0005_0000_00AB_C000);
        assert_eq!(parsed.media_size(), layout.media_size);
        assert_eq!(
            u64::from(parsed.writable_region) * 0x200,
            layout.writable_region
        );
        assert_eq!(
            (parsed.media_size_used, parsed.title_version),
            (0x10_6000, 0x0410)
        );
        assert_eq!(&header[0x1100..0x1200], &copy[..]);
        assert!(header[..0x100].iter().all(|&b| b == 0xFF));
        assert!(header[0x1200..].iter().all(|&b| b == 0xFF));
        assert_eq!(initial_data_ok(&header), Some(true));
        let mut broken = header.clone();
        broken[0x1015] ^= 1;
        assert_eq!(initial_data_ok(&broken), Some(false));
        let mut retail = header;
        retail[0x207] = 0;
        assert_eq!(initial_data_ok(&retail), None);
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
