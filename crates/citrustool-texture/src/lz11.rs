//! LZ11, now shared with the other tools in `citrustool-archive`; this module keeps texture's
//! names and its error type.

use crate::TextureError;

pub use citrustool_archive::lz11::{Lz11Error, again, compress, is_lz11, packed_name};

/// The decompressed bytes.
pub fn decompress(b: &[u8]) -> Result<Vec<u8>, TextureError> {
    Ok(citrustool_archive::lz11::decompress(b)?)
}

/// The first `limit` decompressed bytes (all of them when there are fewer); `b` may be cut off
/// after the data that makes them.
pub fn decompress_prefix(b: &[u8], limit: usize) -> Result<Vec<u8>, TextureError> {
    Ok(citrustool_archive::lz11::decompress_prefix(b, limit)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(data: &[u8]) {
        let packed = compress(data);
        assert_eq!(decompress(&packed).unwrap(), data, "{} bytes", data.len());
    }

    #[test]
    fn a_prefix_stops_early_and_needs_only_its_part() {
        let data: Vec<u8> = (0..4000u32).map(|i| (i * 7 % 251) as u8).collect();
        let packed = compress(&data);
        assert_eq!(decompress_prefix(&packed, 100).unwrap(), data[..100]);
        assert_eq!(
            decompress_prefix(&packed[..packed.len() / 2], 100).unwrap(),
            data[..100]
        );
        assert_eq!(decompress_prefix(&packed, 1 << 20).unwrap(), data);
    }

    #[test]
    fn data_comes_back_unchanged() {
        round_trip(b"");
        round_trip(b"a");
        round_trip(b"abcabcabcabcabcabcabcabc");
        round_trip(&[7u8; 100]);
        // a run long enough for the 4-byte form
        round_trip(&vec![9u8; 0x2000]);
        // longer than the longest reference (0x10110): several references
        round_trip(&vec![3u8; 0x30000]);
        let mixed: Vec<u8> = (0..20_000u32)
            .map(|i| (i * 7 % 251) as u8 ^ (i / 300) as u8)
            .collect();
        round_trip(&mixed);
    }

    #[test]
    fn repeats_shrink() {
        assert!(compress(&[1u8; 4096]).len() < 64);
    }

    #[test]
    fn broken_data_is_an_error() {
        assert!(decompress(b"\x10\x04\x00\x00abcd").is_err());
        assert!(decompress(b"\x11\x10\x00\x00").is_err());
        // a reference before the first byte
        assert!(decompress(&[0x11, 4, 0, 0, 0x80, 0x20, 0x05]).is_err());
    }

    #[test]
    fn a_packed_name_is_known_whatever_its_case() {
        for yes in [
            "a_LZ.bin",
            "a_lz.bin",
            "layout_x_LZ.bin.en",
            "a.lz",
            "a_LZ",
            "a_LZ_01.bin",
        ] {
            assert!(packed_name(yes), "{yes}");
        }
        for no in ["a.bin", "lzma.bin", "a_lzx.bin", "dazzle.bin"] {
            assert!(!packed_name(no), "{no}");
        }
    }
}
