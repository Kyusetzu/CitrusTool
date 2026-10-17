//! `seeddb.bin`: the per-title seeds of seed-crypted titles, as GodMode9 exports them.
//!
//! Layout (ctrtool `KeyBag.cpp` `importSeedDb`): a u32 LE entry count, 12 reserved bytes, then per
//! entry a u64 LE title ID, the 16-byte seed and 8 reserved bytes.

use super::AesKey;
use crate::formats::FormatError;

/// The file name next to `keys.txt`.
pub const SEEDDB_FILE_NAME: &str = "seeddb.bin";

/// The largest `seeddb.bin` CitrusTool reads: room for about 32,000 seeds.
pub const MAX_SEEDDB_SIZE: u64 = 1024 * 1024;

/// The entries of a `seeddb.bin`; a title listed twice keeps its later seed.
pub fn parse_seeddb(bytes: &[u8]) -> Result<Vec<(u64, AesKey)>, FormatError> {
    let header = crate::formats::header_bytes(bytes, 16, "seeddb.bin")?;
    let count = u32::from_le_bytes(header[..4].try_into().expect("4 bytes")) as usize;
    let needed = count
        .checked_mul(32)
        .and_then(|len| len.checked_add(16))
        .ok_or(FormatError::BadValue {
            what: "seeddb.bin entry count",
        })?;
    let entries = crate::formats::header_bytes(bytes, needed, "seeddb.bin")?;
    Ok(entries[16..]
        .chunks_exact(32)
        .map(|entry| {
            let title_id = u64::from_le_bytes(entry[..8].try_into().expect("8 bytes"));
            let seed: [u8; 16] = entry[8..24].try_into().expect("16 bytes");
            (title_id, AesKey::from_bytes(seed))
        })
        .collect())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A seeddb.bin of `entries`.
    pub(crate) fn build_seeddb(entries: &[(u64, [u8; 16])]) -> Vec<u8> {
        let mut out = vec![0u8; 16];
        out[..4].copy_from_slice(&(entries.len() as u32).to_le_bytes());
        for (title_id, seed) in entries {
            out.extend_from_slice(&title_id.to_le_bytes());
            out.extend_from_slice(seed);
            out.extend_from_slice(&[0; 8]);
        }
        out
    }

    #[test]
    fn seeddb_parses_entries() {
        let bytes = build_seeddb(&[
            (0x0004_0000_00AB_C000, [0x5E; 16]),
            (0x0004_0000_00AB_D000, [0x6F; 16]),
        ]);
        let entries = parse_seeddb(&bytes).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].0, 0x0004_0000_00AB_C000);
        assert_eq!(entries[1].1.as_bytes(), &[0x6F; 16]);
        assert!(parse_seeddb(&bytes[..bytes.len() - 1]).is_err());
        assert!(parse_seeddb(&[0u8; 8]).is_err());
    }
}
