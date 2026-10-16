use super::AesKey;

// Documented exception to "no keys in the repository" (spec §13): the key scrambler's generator constant cannot be dumped from a console.
/// The 3DS hardware key generator's constant.
///
/// It is part of the key scrambler formula and is the same on every console.
pub static GENERATOR_CONSTANT: AesKey = AesKey::from_bytes([
    0x1F, 0xF9, 0xE9, 0xAA, 0xC5, 0xFE, 0x04, 0x08, 0x02, 0x45, 0x91, 0xDC, 0x5D, 0x52, 0x76, 0x8A,
]);

/// Derives a normal key from `key_x` and `key_y` with [`GENERATOR_CONSTANT`].
pub fn scramble(key_x: &AesKey, key_y: &AesKey) -> AesKey {
    scramble_with(key_x, key_y, &GENERATOR_CONSTANT)
}

/// The key scrambler with an explicit constant, so tests can use dummy values.
///
/// With all three keys read as big-endian 128-bit integers, the result is
/// `((x <<< 2) ^ y) + constant`, rotated left by 87 bits.
pub(crate) fn scramble_with(key_x: &AesKey, key_y: &AesKey, constant: &AesKey) -> AesKey {
    let x = u128::from_be_bytes(*key_x.as_bytes());
    let y = u128::from_be_bytes(*key_y.as_bytes());
    let c = u128::from_be_bytes(*constant.as_bytes());
    let normal = ((x.rotate_left(2) ^ y).wrapping_add(c)).rotate_left(87);
    AesKey::from_bytes(normal.to_be_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::test_util::counting;
    use sha2::{Digest, Sha256};

    fn sha256_hex(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    #[test]
    fn scramble_with_known_answer() {
        let normal = scramble_with(&counting(0x00), &counting(0x10), &counting(0x20));
        assert_eq!(normal.to_hex_upper(), "312C2B2A29181B1E2114131A1930332E");
    }

    #[test]
    fn scramble_with_all_zero_is_zero() {
        let zero = AesKey::from_bytes([0; 16]);
        assert_eq!(scramble_with(&zero, &zero, &zero), zero);
    }

    #[test]
    fn generator_constant_matches_reference() {
        assert_eq!(
            sha256_hex(GENERATOR_CONSTANT.as_bytes()),
            "05d6564396705f79890a12cd05dd914b0adc01ccaa4d5158a90bb32553025997"
        );
    }

    #[test]
    fn scramble_uses_generator_constant() {
        let normal = scramble(&counting(0x00), &counting(0x10));
        assert_eq!(
            sha256_hex(normal.as_bytes()),
            "b7e303e9b54e9ce139f2f3c4768afee7d67b82f9e899ed34b3cc0f5f80b423b9"
        );
    }
}
