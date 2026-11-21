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

    // the codec's own tests live in citrustool-archive; these check the mapping
    #[test]
    fn errors_are_texture_errors_and_limits_pass_through() {
        let err = decompress(b"\x10\x04\x00\x00abcd").unwrap_err();
        assert!(
            matches!(err, TextureError::Format { what: "LZ11", .. }),
            "{err}"
        );
        assert!(matches!(
            decompress_prefix(b"", 4),
            Err(TextureError::Format { what: "LZ11", .. })
        ));
        let data: Vec<u8> = (0..4000u32).map(|i| (i * 7 % 251) as u8).collect();
        let packed = compress(&data);
        assert_eq!(decompress_prefix(&packed, 100).unwrap(), data[..100]);
        assert_eq!(decompress(&packed).unwrap(), data);
    }
}
