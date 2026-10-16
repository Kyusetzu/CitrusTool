//! BLZ ("bottom LZ"), the backward LZ compression of `.code` in the ExeFS.
//!
//! Layout of a compressed file of `N` bytes: `[0, P)` is a raw prefix, `[P, N - H)` the LZ stream
//! (read backwards), `[N - H, N - 8)` 0xFF padding, then an 8-byte footer. Decoding runs from the
//! end towards `P`; every bound is checked, unlike ctrtool's decoder.

use super::{FormatError, read_u32_le};

/// Largest compressed `.code` accepted (the footer's E field is 24 bits).
pub const MAX_COMPRESSED_CODE: u64 = 0x100_0000;
/// Largest decompressed `.code` accepted.
pub const MAX_CODE: usize = 0x400_0000;

const FOOTER_LEN: usize = 8;

/// The 8-byte footer of a compressed `.code`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlzFooter {
    /// Length of the raw prefix that is stored uncompressed (P).
    pub raw_prefix_len: u32,
    /// Distance from the end of the file to the end of the LZ stream (H, 8..=11).
    pub header_len: u8,
    /// Decompressed length minus compressed length.
    pub delta: u32,
}

fn footer_error() -> FormatError {
    FormatError::BadValue { what: "BLZ footer" }
}

fn stream_error() -> FormatError {
    FormatError::BadValue { what: "BLZ stream" }
}

impl BlzFooter {
    pub fn parse(compressed: &[u8]) -> Result<BlzFooter, FormatError> {
        let n = compressed.len();
        if n < FOOTER_LEN {
            return Err(FormatError::TooShort {
                what: "compressed code",
                needed: FOOTER_LEN,
                actual: n,
            });
        }
        let w0 = read_u32_le(compressed, n - 8);
        let end_distance = (w0 & 0x00FF_FFFF) as usize;
        let header_len = (w0 >> 24) as u8;
        if !(8..=11).contains(&header_len)
            || end_distance > n
            || end_distance < usize::from(header_len)
        {
            return Err(footer_error());
        }
        Ok(BlzFooter {
            raw_prefix_len: (n - end_distance) as u32,
            header_len,
            delta: read_u32_le(compressed, n - 4),
        })
    }

    /// `compressed_len + delta`, or `None` on overflow.
    pub fn decompressed_len(&self, compressed_len: usize) -> Option<usize> {
        compressed_len.checked_add(self.delta as usize)
    }
}

/// Decompresses a BLZ-compressed `.code`; the result is at most `max_len` bytes.
pub fn blz_decompress(compressed: &[u8], max_len: usize) -> Result<Vec<u8>, FormatError> {
    let footer = BlzFooter::parse(compressed)?;
    let n = compressed.len();
    let out_len = footer
        .decompressed_len(n)
        .filter(|&len| len <= max_len)
        .ok_or(FormatError::BadValue {
            what: "BLZ decompressed size",
        })?;
    let prefix = footer.raw_prefix_len as usize;
    let mut out = vec![0u8; out_len];
    out[..n].copy_from_slice(compressed);
    let mut index = n - usize::from(footer.header_len);
    let mut o = out_len;
    while index > prefix {
        index -= 1;
        let mut flags = compressed[index];
        for _ in 0..8 {
            if index <= prefix {
                break;
            }
            if flags & 0x80 != 0 {
                if index < prefix + 2 {
                    return Err(stream_error());
                }
                index -= 2;
                let v = usize::from(compressed[index]) | usize::from(compressed[index + 1]) << 8;
                let (len, disp) = ((v >> 12) + 3, (v & 0xFFF) + 3);
                for _ in 0..len {
                    if o <= prefix || o - 1 + disp >= out_len {
                        return Err(stream_error());
                    }
                    o -= 1;
                    out[o] = out[o + disp];
                }
            } else {
                if o <= prefix {
                    return Err(stream_error());
                }
                index -= 1;
                o -= 1;
                out[o] = compressed[index];
            }
            flags <<= 1;
        }
    }
    if o != prefix {
        return Err(stream_error());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::FormatError;

    /// Raw prefix `XY`, then literals `A B C` and one back-reference (length 18, distance 3):
    /// `"XY" + "ABC" * 7`.
    pub(crate) const VECTOR: [u8; 16] = [
        b'X', b'Y', // raw prefix, P = 2
        0x00, 0xF0, b'A', b'B', b'C',
        0x10, // stream: ref (v = 0xF000), literals, flag 0b0001_0000
        0x0E, 0x00, 0x00, 0x08, // w0: E = 14 (N - P), H = 8
        0x07, 0x00, 0x00, 0x00, // delta = 23 - 16
    ];

    #[test]
    fn decodes_literals_and_overlapping_back_references() {
        assert_eq!(
            BlzFooter::parse(&VECTOR).unwrap(),
            BlzFooter {
                raw_prefix_len: 2,
                header_len: 8,
                delta: 7
            }
        );
        assert_eq!(
            blz_decompress(&VECTOR, MAX_CODE).unwrap(),
            [b"XY".as_slice(), &b"ABC".repeat(7)].concat()
        );
    }

    #[test]
    fn corrupt_streams_are_errors() {
        assert_eq!(
            blz_decompress(&VECTOR[..7], MAX_CODE).unwrap_err(),
            FormatError::TooShort {
                what: "compressed code",
                needed: 8,
                actual: 7
            }
        );
        let mut bad_h = VECTOR;
        bad_h[11] = 0x0C;
        assert_eq!(
            blz_decompress(&bad_h, MAX_CODE).unwrap_err(),
            FormatError::BadValue { what: "BLZ footer" }
        );
        let mut far = VECTOR;
        far[2] = 0x10; // displacement 0x13 reaches past the output end
        assert_eq!(
            blz_decompress(&far, MAX_CODE).unwrap_err(),
            FormatError::BadValue { what: "BLZ stream" }
        );
        let mut huge = VECTOR;
        huge[12..16].copy_from_slice(&0x7FFF_FFF0u32.to_le_bytes());
        assert_eq!(
            blz_decompress(&huge, MAX_CODE).unwrap_err(),
            FormatError::BadValue {
                what: "BLZ decompressed size"
            }
        );
        let mut short = VECTOR;
        short[12] = 0x08; // one byte more output than the stream fills: o stops above P
        assert_eq!(
            blz_decompress(&short, MAX_CODE).unwrap_err(),
            FormatError::BadValue { what: "BLZ stream" }
        );
    }
}
