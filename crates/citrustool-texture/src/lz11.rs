//! LZ10, LZ11, Yaz0, CX LH, BLZ, NDCF and Camelot 0x60, shared with the other tools in `citrustool-archive`; this
//! module keeps texture's names and its error type. A file the classifiers judged packed (its
//! unpacked start holds a known magic) is unpacked with the codec [`wrap::codec_of`] gives (the
//! strict [`wrap::detect`] first: BLZ has no type byte), and packed again with it.

use citrustool_archive::{blz, lh, lz10, ndcf, wrap, yaz0};

use crate::TextureError;

pub use citrustool_archive::lz11::{Lz11Error, again, compress, is_lz11, packed_name};

/// The decompressed bytes: the codec [`wrap::codec_of`] gives, LZ11 when it gives none.
pub fn decompress(b: &[u8]) -> Result<Vec<u8>, TextureError> {
    Ok(match wrap::codec_of(b) {
        Some(wrap::Wrap::Lz10) => lz10::decompress(b)?,
        Some(wrap::Wrap::Yaz0) => yaz0::decompress(b)?,
        Some(wrap::Wrap::Lh) => lh::decompress(b)?,
        Some(wrap::Wrap::Blz) => blz::decompress(b)?,
        // `codec_of` never says zlib (it has no start of its own, only a container's table
        // tells it), so no texture file reaches this
        Some(wrap::Wrap::Zlib) => return Err(TextureError::Unsupported("zlib".into())),
        Some(wrap::Wrap::Ndcf) => ndcf::decompress(b)?,
        // like zlib, only a CPK's table says CRILAYLA: `codec_of` never does
        Some(wrap::Wrap::Crilayla) => citrustool_archive::crilayla::decompress(b)?,
        Some(wrap::Wrap::Camelot) => citrustool_archive::camelot::decompress(b)?,
        Some(wrap::Wrap::Lz11) | None => citrustool_archive::lz11::decompress(b)?,
    })
}

/// The first `limit` decompressed bytes (all of them when there are fewer); `b` may be cut off
/// after the data that makes them, except for BLZ, which is read from the end and only seen in a
/// whole file.
pub fn decompress_prefix(b: &[u8], limit: usize) -> Result<Vec<u8>, TextureError> {
    if let Some((wrap::Wrap::Blz, plain)) = wrap::head(b, b.len(), limit) {
        return Ok(plain);
    }
    Ok(match wrap::by_type(b) {
        Some(wrap::Wrap::Lz10) => lz10::decompress_prefix(b, limit)?,
        Some(wrap::Wrap::Yaz0) => yaz0::decompress_prefix(b, limit)?,
        Some(wrap::Wrap::Lh) => lh::decompress_prefix(b, limit)?,
        Some(wrap::Wrap::Ndcf) => ndcf::decompress_prefix(b, limit)?,
        Some(wrap::Wrap::Camelot) => citrustool_archive::camelot::decompress_prefix(b, limit)?,
        _ => citrustool_archive::lz11::decompress_prefix(b, limit)?,
    })
}

/// `plain` packed with the codec of `original`, a packed file ([`wrap::codec_of`], LZ11 when it
/// gives none): `original` itself when `plain` is what it unpacks to.
pub fn repack(
    original: &[u8],
    plain: Vec<u8>,
) -> Result<Vec<u8>, citrustool_archive::ArchiveError> {
    wrap::rewrap(
        Some(wrap::codec_of(original).unwrap_or(wrap::Wrap::Lz11)),
        original,
        plain,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // the codec's own tests live in citrustool-archive; these check the mapping
    #[test]
    fn errors_are_texture_errors_and_limits_pass_through() {
        let err = decompress(b"\x12\x04\x00\x00abcd").unwrap_err();
        assert!(
            matches!(err, TextureError::Format { what: "LZ11", .. }),
            "{err}"
        );
        assert!(matches!(
            decompress(b"\x10\x04\x00\x00"),
            Err(TextureError::Format { what: "LZ10", .. })
        ));
        assert!(matches!(
            decompress_prefix(b"", 4),
            Err(TextureError::Format { what: "LZ11", .. })
        ));
        let data: Vec<u8> = (0..4000u32).map(|i| (i * 7 % 251) as u8).collect();
        for packed in [compress(&data), lz10::compress(&data), lh::compress(&data)] {
            assert_eq!(decompress_prefix(&packed, 100).unwrap(), data[..100]);
            assert_eq!(decompress(&packed).unwrap(), data);
            assert_eq!(repack(&packed, data.clone()).unwrap(), packed);
            let new = repack(&packed, b"other".to_vec()).unwrap();
            assert_eq!(new[0], packed[0]);
            assert_eq!(decompress(&new).unwrap(), b"other");
        }
    }
}
