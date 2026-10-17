//! Title metadata: the contents of a title and their hashes.

use sha2::{Digest, Sha256};

use super::{
    FormatError, ascii_field, header_bytes, read_u16_be, read_u32_be, read_u32_le, read_u64_be,
};

const RSA2048_SHA256: u32 = 0x10004;
const INFO_RECORDS: usize = 0x204;
const INFO_RECORD_LEN: usize = 0x24;
const INFO_RECORD_COUNT: usize = 64;
const CHUNK_RECORDS: usize = 0xB04;
const CHUNK_RECORD_LEN: usize = 0x30;

/// One content of a title, as the TMD lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentChunk {
    pub id: u32,
    pub index: u16,
    pub content_type: u16,
    pub size: u64,
    /// SHA-256 of the content after the CIA's AES-CBC layer is removed.
    pub hash: [u8; 32],
}

impl ContentChunk {
    /// The content is AES-CBC-encrypted with the title key in a CIA.
    pub fn is_encrypted(&self) -> bool {
        self.content_type & 0x0001 != 0
    }

    pub fn is_optional(&self) -> bool {
        self.content_type & 0x4000 != 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tmd {
    pub issuer: String,
    pub title_id: u64,
    pub title_version: u16,
    pub save_data_size: u32,
    pub contents: Vec<ContentChunk>,
}

impl Tmd {
    /// Parses a TMD and checks its content info and chunk record hashes.
    pub fn parse(bytes: &[u8]) -> Result<Tmd, FormatError> {
        let header = header_bytes(bytes, CHUNK_RECORDS, "TMD")?;
        if read_u32_be(header, 0x000) != RSA2048_SHA256 {
            return Err(FormatError::Unsupported {
                what: "TMD signature type",
            });
        }
        if header[0x180] != 1 {
            return Err(FormatError::BadValue {
                what: "TMD format version",
            });
        }
        let info_hash: [u8; 32] = Sha256::digest(&header[INFO_RECORDS..CHUNK_RECORDS]).into();
        if info_hash[..] != header[0x1E4..0x204] {
            return Err(FormatError::HashMismatch {
                what: "TMD content info records",
            });
        }
        let records: Vec<(usize, usize, &[u8])> = (0..INFO_RECORD_COUNT)
            .map(|i| {
                let at = INFO_RECORDS + INFO_RECORD_LEN * i;
                (
                    usize::from(read_u16_be(header, at)),
                    usize::from(read_u16_be(header, at + 2)),
                    &header[at + 4..at + INFO_RECORD_LEN],
                )
            })
            .filter(|&(_, count, _)| count > 0)
            .collect();
        let count: usize = records.iter().map(|&(_, count, _)| count).sum();
        if usize::from(read_u16_be(header, 0x1DE)) != count {
            return Err(FormatError::Mismatch {
                what: "TMD content count and content info records",
            });
        }
        let tmd = header_bytes(bytes, CHUNK_RECORDS + CHUNK_RECORD_LEN * count, "TMD")?;
        for (first, records_count, hash) in records {
            if first + records_count > count {
                return Err(FormatError::BadValue {
                    what: "TMD content info record",
                });
            }
            let start = CHUNK_RECORDS + CHUNK_RECORD_LEN * first;
            let digest = Sha256::digest(&tmd[start..start + CHUNK_RECORD_LEN * records_count]);
            if digest[..] != *hash {
                return Err(FormatError::HashMismatch {
                    what: "TMD content chunk records",
                });
            }
        }
        let contents = (0..count)
            .map(|i| {
                let at = CHUNK_RECORDS + CHUNK_RECORD_LEN * i;
                ContentChunk {
                    id: read_u32_be(tmd, at),
                    index: read_u16_be(tmd, at + 4),
                    content_type: read_u16_be(tmd, at + 6),
                    size: read_u64_be(tmd, at + 8),
                    hash: tmd[at + 0x10..at + 0x30].try_into().expect("32 bytes"),
                }
            })
            .collect();
        Ok(Tmd {
            issuer: ascii_field(&header[0x140..0x180]),
            title_id: read_u64_be(header, 0x18C),
            title_version: read_u16_be(header, 0x1DC),
            save_data_size: read_u32_le(header, 0x19A),
            contents,
        })
    }
}

/// Sets size, hash and encrypted bit of the listed contents (by content index) in a raw TMD,
/// then recomputes the content info record hashes and their hash. The signature is untouched.
pub fn patch_tmd(
    tmd: &mut [u8],
    contents: &[(u16, u64, [u8; 32], bool)],
) -> Result<(), FormatError> {
    let count = usize::from(read_u16_be(header_bytes(tmd, CHUNK_RECORDS, "TMD")?, 0x1DE));
    header_bytes(tmd, CHUNK_RECORDS + CHUNK_RECORD_LEN * count, "TMD")?;
    for &(index, size, hash, encrypted) in contents {
        let at = (0..count)
            .map(|i| CHUNK_RECORDS + CHUNK_RECORD_LEN * i)
            .find(|&at| read_u16_be(tmd, at + 4) == index)
            .ok_or(FormatError::Mismatch {
                what: "content index and TMD",
            })?;
        let content_type = (read_u16_be(tmd, at + 6) & !1) | u16::from(encrypted);
        tmd[at + 6..at + 8].copy_from_slice(&content_type.to_be_bytes());
        tmd[at + 8..at + 0x10].copy_from_slice(&size.to_be_bytes());
        tmd[at + 0x10..at + 0x30].copy_from_slice(&hash);
    }
    for i in 0..INFO_RECORD_COUNT {
        let at = INFO_RECORDS + INFO_RECORD_LEN * i;
        let first = usize::from(read_u16_be(tmd, at));
        let records = usize::from(read_u16_be(tmd, at + 2));
        if records == 0 {
            continue;
        }
        if first + records > count {
            return Err(FormatError::BadValue {
                what: "TMD content info record",
            });
        }
        let start = CHUNK_RECORDS + CHUNK_RECORD_LEN * first;
        let digest = Sha256::digest(&tmd[start..start + CHUNK_RECORD_LEN * records]);
        tmd[at + 4..at + INFO_RECORD_LEN].copy_from_slice(&digest);
    }
    let digest = Sha256::digest(&tmd[INFO_RECORDS..CHUNK_RECORDS]);
    tmd[0x1E4..0x204].copy_from_slice(&digest);
    Ok(())
}

/// A TMD for `title_id` whose contents (`(index, size, SHA-256)`, content ID = index) are not
/// encrypted: RSA-2048 signature type with a zero signature, issuer `Root-CA00000003-CP0000000b`,
/// title type 0x40, one content info record covering every chunk, and both hashes computed.
pub fn build_tmd(
    title_id: u64,
    title_version: u16,
    save_size: u32,
    contents: &[(u16, u64, [u8; 32])],
) -> Vec<u8> {
    let mut tmd = vec![0u8; 0xB04 + 0x30 * contents.len()];
    let put = |tmd: &mut Vec<u8>, at: usize, bytes: &[u8]| {
        tmd[at..at + bytes.len()].copy_from_slice(bytes)
    };
    put(&mut tmd, 0x000, &0x0001_0004u32.to_be_bytes());
    put(&mut tmd, 0x140, b"Root-CA00000003-CP0000000b");
    tmd[0x180] = 1;
    put(&mut tmd, 0x18C, &title_id.to_be_bytes());
    put(&mut tmd, 0x194, &0x40u32.to_be_bytes());
    put(&mut tmd, 0x19A, &save_size.to_le_bytes());
    put(&mut tmd, 0x1DC, &title_version.to_be_bytes());
    put(&mut tmd, 0x1DE, &(contents.len() as u16).to_be_bytes());
    for (i, (index, size, hash)) in contents.iter().enumerate() {
        let at = 0xB04 + 0x30 * i;
        put(&mut tmd, at, &u32::from(*index).to_be_bytes());
        put(&mut tmd, at + 4, &index.to_be_bytes());
        put(&mut tmd, at + 8, &size.to_be_bytes());
        put(&mut tmd, at + 0x10, hash);
    }
    put(&mut tmd, 0x206, &(contents.len() as u16).to_be_bytes());
    let records = Sha256::digest(&tmd[0xB04..]);
    put(&mut tmd, 0x208, &records);
    let infos = Sha256::digest(&tmd[0x204..0xB04]);
    put(&mut tmd, 0x1E4, &infos);
    tmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_tmd_parses_back() {
        let contents = [(0u16, 0x1000u64, [0x11u8; 32]), (1, 0x200, [0x22; 32])];
        let bytes = super::build_tmd(0x0004_0000_0005_5E00, 0x0010, 0x80000, &contents);
        assert_eq!(bytes.len(), 0xB04 + 0x30 * 2);
        let tmd = Tmd::parse(&bytes).unwrap();
        assert_eq!(tmd.issuer, "Root-CA00000003-CP0000000b");
        assert_eq!(
            (tmd.title_id, tmd.title_version, tmd.save_data_size),
            (0x0004_0000_0005_5E00, 0x10, 0x80000)
        );
        let chunks: Vec<(u32, u16, u16, u64, [u8; 32])> = tmd
            .contents
            .iter()
            .map(|c| (c.id, c.index, c.content_type, c.size, c.hash))
            .collect();
        assert_eq!(
            chunks,
            [(0, 0, 0, 0x1000, [0x11; 32]), (1, 1, 0, 0x200, [0x22; 32])]
        );
    }
    use crate::formats::FormatError;
    use crate::test_support::cia::build_tmd;

    #[test]
    fn patched_tmd_parses_with_new_values() {
        let mut tmd = build_tmd(0x0004_0000_00AB_C000, 0, 0, &chunks());
        patch_tmd(&mut tmd, &[(1, 0x3000, [0xEE; 32], false)]).unwrap();
        let parsed = Tmd::parse(&tmd).unwrap();
        assert_eq!(parsed.contents[0], chunks()[0]);
        let changed = &parsed.contents[1];
        assert_eq!((changed.size, changed.hash), (0x3000, [0xEE; 32]));
        assert_eq!(changed.content_type, 0x4000);
        assert!(!changed.is_encrypted() && changed.is_optional());
    }

    #[test]
    fn patched_tmd_with_unknown_index_is_refused() {
        let mut tmd = build_tmd(0x0004_0000_00AB_C000, 0, 0, &chunks());
        assert!(patch_tmd(&mut tmd, &[(7, 1, [0; 32], false)]).is_err());
    }

    fn chunks() -> Vec<ContentChunk> {
        vec![
            ContentChunk {
                id: 2,
                index: 0,
                content_type: 0x0001,
                size: 0x1000,
                hash: [0xA0; 32],
            },
            ContentChunk {
                id: 1,
                index: 1,
                content_type: 0x4001,
                size: 0x2000,
                hash: [0xB0; 32],
            },
        ]
    }

    #[test]
    fn parses_the_tmd_and_its_content_chunks() {
        let tmd = Tmd::parse(&build_tmd(
            0x0004_0000_00AB_C000,
            0x0830,
            0x40_0000,
            &chunks(),
        ))
        .unwrap();
        assert_eq!(tmd.issuer, "Root-CA00000003-CP0000000b");
        assert_eq!(
            (tmd.title_id, tmd.title_version, tmd.save_data_size),
            (0x0004_0000_00AB_C000, 0x0830, 0x40_0000)
        );
        assert_eq!(tmd.contents, chunks());
        assert!(tmd.contents[1].is_optional() && tmd.contents[1].is_encrypted());
    }

    #[test]
    fn tampered_tmd_records_fail_their_hashes() {
        let tmd = build_tmd(0x0004_0000_00AB_C000, 0, 0, &chunks());
        let mut chunk = tmd.clone();
        chunk[0xB04 + 8] ^= 1;
        assert_eq!(
            Tmd::parse(&chunk).unwrap_err(),
            FormatError::HashMismatch {
                what: "TMD content chunk records"
            }
        );
        let mut info = tmd.clone();
        info[0x204 + 3] ^= 1;
        assert_eq!(
            Tmd::parse(&info).unwrap_err(),
            FormatError::HashMismatch {
                what: "TMD content info records"
            }
        );
    }

    #[test]
    fn content_count_must_match_the_info_records() {
        let mut tmd = build_tmd(0x0004_0000_00AB_C000, 0, 0, &chunks());
        tmd[0x1DF] = 3;
        assert_eq!(
            Tmd::parse(&tmd).unwrap_err(),
            FormatError::Mismatch {
                what: "TMD content count and content info records"
            }
        );
    }

    #[test]
    fn tmd_needs_room_for_every_counted_chunk() {
        let tmd = build_tmd(0x0004_0000_00AB_C000, 0, 0, &chunks());
        assert_eq!(
            Tmd::parse(&tmd[..0xB34]).unwrap_err(),
            FormatError::TooShort {
                what: "TMD",
                needed: 0xB64,
                actual: 0xB34
            }
        );
    }
}
