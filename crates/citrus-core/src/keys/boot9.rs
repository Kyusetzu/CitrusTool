//! Keys and RSA slot 0 as set up by the ARM9 bootrom (`boot9.bin`).

use super::{AesKey, KeyKind, KeyName, KeySet};
use crate::crypto::RsaBytes;

pub const BOOT9_SIZE: usize = 0x10000;
pub const BOOT9_KEY_SECTION: usize = 0xD9D0;
pub const BOOT9_RSA_MODULUS: usize = 0xB3E0;
pub const BOOT9_RSA_EXPONENT: usize = 0xB4E0;

const KEY_LEN: usize = 16;
const RSA_LEN: usize = 256;

/// The bootrom key table in read order, as runs of (kind, first slot, slot count): the first
/// slot of a run reads the next 16 bytes, the remaining slots of the run reuse that key.
const KEY_TABLE: [(KeyKind, u8, u8); 36] = [
    (KeyKind::X, 0x2C, 4),
    (KeyKind::X, 0x30, 4),
    (KeyKind::X, 0x34, 4),
    (KeyKind::X, 0x38, 4),
    (KeyKind::X, 0x3C, 1),
    (KeyKind::X, 0x3D, 1),
    (KeyKind::X, 0x3E, 1),
    (KeyKind::X, 0x3F, 1),
    (KeyKind::Y, 0x04, 1),
    (KeyKind::Y, 0x05, 1),
    (KeyKind::Y, 0x06, 1),
    (KeyKind::Y, 0x07, 1),
    (KeyKind::Y, 0x08, 1),
    (KeyKind::Y, 0x09, 1),
    (KeyKind::Y, 0x0A, 1),
    (KeyKind::Y, 0x0B, 1),
    (KeyKind::Normal, 0x0C, 4),
    (KeyKind::Normal, 0x10, 4),
    (KeyKind::Normal, 0x14, 1),
    (KeyKind::Normal, 0x15, 1),
    (KeyKind::Normal, 0x16, 1),
    (KeyKind::Normal, 0x17, 1),
    (KeyKind::Normal, 0x18, 4),
    (KeyKind::Normal, 0x1C, 4),
    (KeyKind::Normal, 0x20, 4),
    (KeyKind::Normal, 0x24, 5),
    (KeyKind::Normal, 0x29, 1),
    (KeyKind::Normal, 0x2A, 1),
    (KeyKind::Normal, 0x2B, 1),
    (KeyKind::Normal, 0x2C, 4),
    (KeyKind::Normal, 0x30, 4),
    (KeyKind::Normal, 0x34, 4),
    (KeyKind::Normal, 0x38, 5),
    (KeyKind::Normal, 0x3D, 1),
    (KeyKind::Normal, 0x3E, 1),
    (KeyKind::Normal, 0x3F, 1),
];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Boot9Error {
    #[error("boot9.bin must be 65536 bytes, found {actual}")]
    WrongSize { actual: usize },
}

fn check_size(boot9: &[u8]) -> Result<(), Boot9Error> {
    if boot9.len() == BOOT9_SIZE {
        Ok(())
    } else {
        Err(Boot9Error::WrongSize {
            actual: boot9.len(),
        })
    }
}

/// Reads all 80 keys of the bootrom key table.
pub fn boot9_keys(boot9: &[u8]) -> Result<KeySet, Boot9Error> {
    check_size(boot9)?;
    let mut keys = KeySet::new();
    for (index, (kind, first_slot, count)) in KEY_TABLE.into_iter().enumerate() {
        let at = BOOT9_KEY_SECTION + index * KEY_LEN;
        let bytes: [u8; KEY_LEN] = boot9[at..at + KEY_LEN].try_into().expect("16 bytes");
        let key = AesKey::from_bytes(bytes);
        for slot in first_slot..first_slot + count {
            keys.insert(KeyName::Slot { slot, kind }, key.clone())
                .expect("bootrom slots are below 0x40");
        }
    }
    Ok(keys)
}

/// Returns RSA slot 0 as (modulus, exponent), both big-endian.
pub fn boot9_rsa_slot0(boot9: &[u8]) -> Result<(RsaBytes, RsaBytes), Boot9Error> {
    check_size(boot9)?;
    let read = |at: usize| {
        let mut out = RsaBytes::zeroed();
        out.as_mut_bytes().copy_from_slice(&boot9[at..at + RSA_LEN]);
        out
    };
    Ok((read(BOOT9_RSA_MODULUS), read(BOOT9_RSA_EXPONENT)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::{AesKey, KeyKind, KeyName, KeySet};

    fn synthetic_boot9() -> Vec<u8> {
        let mut boot9 = vec![0u8; BOOT9_SIZE];
        for i in 0..36 {
            let at = BOOT9_KEY_SECTION + 16 * i;
            boot9[at..at + 16].fill(i as u8 + 1);
        }
        boot9[BOOT9_RSA_MODULUS..BOOT9_RSA_MODULUS + 256].fill(0xA1);
        boot9[BOOT9_RSA_EXPONENT..BOOT9_RSA_EXPONENT + 256].fill(0xB2);
        boot9
    }

    fn read(i: u8) -> AesKey {
        AesKey::from_bytes([i + 1; 16])
    }

    fn key(keys: &KeySet, kind: KeyKind, slot: u8) -> AesKey {
        keys.get(KeyName::Slot { slot, kind })
            .expect("slot present")
            .clone()
    }

    #[test]
    fn table_reads_keys_in_order() {
        let keys = boot9_keys(&synthetic_boot9()).unwrap();
        let checks: [(KeyKind, u8, u8); 14] = [
            (KeyKind::X, 0x2C, 0),
            (KeyKind::X, 0x2F, 0),
            (KeyKind::X, 0x3C, 4),
            (KeyKind::X, 0x3D, 5),
            (KeyKind::X, 0x3F, 7),
            (KeyKind::Y, 0x04, 8),
            (KeyKind::Y, 0x0B, 15),
            (KeyKind::Normal, 0x0C, 16),
            (KeyKind::Normal, 0x11, 17),
            (KeyKind::Normal, 0x15, 19),
            (KeyKind::Normal, 0x28, 25),
            (KeyKind::Normal, 0x29, 26),
            (KeyKind::Normal, 0x3C, 32),
            (KeyKind::Normal, 0x3F, 35),
        ];
        for (kind, slot, expected_read) in checks {
            assert!(
                key(&keys, kind, slot) == read(expected_read),
                "boot9 key {:?} slot {:#04X} is not read {}",
                kind,
                slot,
                expected_read
            );
        }
        assert_eq!(keys.len(), 80);
    }

    #[test]
    fn rsa_slot0_reads_modulus_and_exponent() {
        let (modulus, exponent) = boot9_rsa_slot0(&synthetic_boot9()).unwrap();
        assert!(*modulus.as_bytes() == [0xA1; 256], "modulus differs");
        assert!(*exponent.as_bytes() == [0xB2; 256], "exponent differs");
    }

    #[test]
    fn rsa_slot0_debug_output_is_redacted() {
        let (modulus, exponent) = boot9_rsa_slot0(&synthetic_boot9()).unwrap();
        assert!(
            format!("{modulus:?}") == "RsaBytes(<redacted>)",
            "modulus Debug output is not redacted"
        );
        assert!(
            format!("{exponent:?}") == "RsaBytes(<redacted>)",
            "exponent Debug output is not redacted"
        );
    }

    #[test]
    fn wrong_boot9_size_is_an_error() {
        assert_eq!(
            boot9_keys(&[0u8; 0x8000]).map(|_| ()),
            Err(Boot9Error::WrongSize { actual: 0x8000 })
        );
        assert_eq!(
            boot9_rsa_slot0(&[0u8; 0x8000]).map(|_| ()),
            Err(Boot9Error::WrongSize { actual: 0x8000 })
        );
    }
}
