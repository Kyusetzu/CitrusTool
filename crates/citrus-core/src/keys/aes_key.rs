use std::fmt;

use zeroize::{Zeroize, ZeroizeOnDrop};

use super::KeyError;

const KEY_LEN: usize = 16;
const HEX_LEN: usize = KEY_LEN * 2;
const HEX_UPPER: &[u8; 16] = b"0123456789ABCDEF";

/// A 128-bit AES key.
///
/// The bytes are wiped on drop and never appear in `Debug` output.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct AesKey([u8; KEY_LEN]);

impl AesKey {
    pub const fn from_bytes(bytes: [u8; KEY_LEN]) -> AesKey {
        AesKey(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; KEY_LEN] {
        &self.0
    }

    /// Parses exactly 32 hex digits, upper or lower case.
    pub fn from_hex(s: &str) -> Result<AesKey, KeyError> {
        let len = s.chars().count();
        if len != HEX_LEN {
            return Err(KeyError::InvalidHexLength { len });
        }
        // Fill the key in place so a failure part-way still wipes the bytes parsed so far.
        let mut key = AesKey([0; KEY_LEN]);
        let mut digits = s.chars().map(|c| c.to_digit(16));
        for byte in &mut key.0 {
            let (Some(Some(high)), Some(Some(low))) = (digits.next(), digits.next()) else {
                return Err(KeyError::InvalidHexDigit);
            };
            // Both digits are below 16, so the cast cannot truncate.
            *byte = (high << 4 | low) as u8;
        }
        Ok(key)
    }

    pub fn to_hex_upper(&self) -> String {
        let mut out = String::with_capacity(HEX_LEN);
        for byte in self.0 {
            out.push(char::from(HEX_UPPER[usize::from(byte >> 4)]));
            out.push(char::from(HEX_UPPER[usize::from(byte & 0x0F)]));
        }
        out
    }
}

impl fmt::Debug for AesKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AesKey(<redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_hex_parses_32_hex_digits_case_insensitive() {
        let key = AesKey::from_hex("000102030405060708090a0B0C0d0E0F").unwrap();
        assert_eq!(
            key.as_bytes(),
            &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]
        );
    }

    #[test]
    fn from_hex_rejects_wrong_length() {
        assert_eq!(
            AesKey::from_hex("00"),
            Err(KeyError::InvalidHexLength { len: 2 })
        );
    }

    #[test]
    fn from_hex_rejects_non_hex() {
        assert_eq!(
            AesKey::from_hex(&"zz".repeat(16)),
            Err(KeyError::InvalidHexDigit)
        );
    }

    #[test]
    fn to_hex_upper_round_trips() {
        let key = AesKey::from_bytes([0xAB; 16]);
        assert_eq!(key.to_hex_upper(), "AB".repeat(16));
        assert_eq!(AesKey::from_hex(&key.to_hex_upper()).unwrap(), key);
    }

    #[test]
    fn debug_is_redacted() {
        let key = AesKey::from_bytes([0xAB; 16]);
        assert_eq!(format!("{key:?}"), "AesKey(<redacted>)");
    }
}
