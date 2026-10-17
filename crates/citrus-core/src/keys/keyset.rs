use std::collections::BTreeMap;
use std::fmt;

use super::scrambler::scramble;
use super::{AesKey, COMMON_KEY_COUNT, KeyError, KeyKind, KeyName, SLOT_COUNT};

/// A collection of named keys, kept in key file order.
///
/// `Debug` lists the key names only, never the key bytes.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct KeySet {
    keys: BTreeMap<KeyName, AesKey>,
}

impl KeySet {
    pub fn new() -> KeySet {
        KeySet::default()
    }

    /// Stores `key` under `name` and returns the key it replaced, if any.
    ///
    /// Rejects names the 3DS does not have (slot >= 0x40, common index >= 6)
    /// and `generatorConstant`, which is built in and never stored.
    pub fn insert(&mut self, name: KeyName, key: AesKey) -> Result<Option<AesKey>, KeyError> {
        match name {
            KeyName::Slot { slot, .. } if slot >= SLOT_COUNT => {
                Err(KeyError::SlotOutOfRange { slot })
            }
            KeyName::CommonY { index } if index >= COMMON_KEY_COUNT => {
                Err(KeyError::CommonIndexOutOfRange { index })
            }
            KeyName::GeneratorConstant => Err(KeyError::BuiltInKey),
            _ => Ok(self.keys.insert(name, key)),
        }
    }

    pub fn get(&self, name: KeyName) -> Option<&AesKey> {
        self.keys.get(&name)
    }

    pub fn contains(&self, name: KeyName) -> bool {
        self.keys.contains_key(&name)
    }

    /// All keys in key file order.
    pub fn iter(&self) -> impl Iterator<Item = (KeyName, &AesKey)> + '_ {
        self.keys.iter().map(|(name, key)| (*name, key))
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// How many title seeds the set holds.
    pub fn seed_count(&self) -> usize {
        self.keys
            .keys()
            .filter(|name| matches!(name, KeyName::Seed { .. }))
            .count()
    }

    /// The normal key of `slot`: the explicit `Normal` key if present,
    /// otherwise the scrambled `X` and `Y` keys, otherwise `None`.
    pub fn normal_key(&self, slot: u8) -> Option<AesKey> {
        let key = |kind| self.get(KeyName::Slot { slot, kind });
        if let Some(normal) = key(KeyKind::Normal) {
            return Some(normal.clone());
        }
        Some(scramble(key(KeyKind::X)?, key(KeyKind::Y)?))
    }
}

/// Formats a key name with its `Display` text, so `Debug` output reads like a key file.
struct NameOnly(KeyName);

impl fmt::Debug for NameOnly {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl fmt::Debug for KeySet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeySet")
            .field(
                "names",
                &self.keys.keys().copied().map(NameOnly).collect::<Vec<_>>(),
            )
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::test_util::counting;

    const X_2C: KeyName = KeyName::Slot {
        slot: 0x2C,
        kind: KeyKind::X,
    };
    const Y_2C: KeyName = KeyName::Slot {
        slot: 0x2C,
        kind: KeyKind::Y,
    };
    const N_2C: KeyName = KeyName::Slot {
        slot: 0x2C,
        kind: KeyKind::Normal,
    };

    #[test]
    fn insert_and_get() {
        let mut keys = KeySet::new();
        assert_eq!(keys.insert(X_2C, counting(0)), Ok(None));
        assert_eq!(keys.get(X_2C), Some(&counting(0)));
        assert_eq!(keys.insert(X_2C, counting(1)), Ok(Some(counting(0))));
    }

    #[test]
    fn insert_rejects_out_of_range_and_builtin() {
        let mut keys = KeySet::new();
        assert_eq!(
            keys.insert(
                KeyName::Slot {
                    slot: 0x40,
                    kind: KeyKind::X
                },
                counting(0)
            ),
            Err(KeyError::SlotOutOfRange { slot: 0x40 })
        );
        assert_eq!(
            keys.insert(KeyName::CommonY { index: 6 }, counting(0)),
            Err(KeyError::CommonIndexOutOfRange { index: 6 })
        );
        assert_eq!(
            keys.insert(KeyName::GeneratorConstant, counting(0)),
            Err(KeyError::BuiltInKey)
        );
        assert!(keys.is_empty());
    }

    #[test]
    fn normal_key_prefers_explicit_then_scrambles() {
        let mut keys = KeySet::new();
        keys.insert(X_2C, counting(0x00)).unwrap();
        assert_eq!(keys.normal_key(0x2C), None);
        keys.insert(Y_2C, counting(0x10)).unwrap();
        assert_eq!(
            keys.normal_key(0x2C),
            Some(scramble(&counting(0x00), &counting(0x10)))
        );
        keys.insert(N_2C, counting(0x20)).unwrap();
        assert_eq!(keys.normal_key(0x2C), Some(counting(0x20)));
    }

    #[test]
    fn debug_shows_names_not_values() {
        let mut keys = KeySet::new();
        keys.insert(X_2C, AesKey::from_bytes([0xAB; 16])).unwrap();
        let shown = format!("{keys:?}");
        assert_eq!(shown, "KeySet { names: [slot0x2CKeyX] }");
    }

    #[test]
    fn iter_is_sorted_and_len_counts() {
        let mut keys = KeySet::new();
        let common = KeyName::CommonY { index: 0 };
        keys.insert(common, counting(0)).unwrap();
        keys.insert(Y_2C, counting(1)).unwrap();
        keys.insert(X_2C, counting(2)).unwrap();
        assert_eq!(keys.len(), 3);
        assert!(keys.contains(common));
        assert!(!keys.contains(N_2C));
        let names: Vec<KeyName> = keys.iter().map(|(name, _)| name).collect();
        assert_eq!(names, [X_2C, Y_2C, common]);
    }

    #[test]
    fn debug_lists_names_in_order() {
        let mut keys = KeySet::new();
        keys.insert(KeyName::CommonY { index: 0 }, counting(0))
            .unwrap();
        keys.insert(X_2C, counting(1)).unwrap();
        assert_eq!(
            format!("{keys:?}"),
            "KeySet { names: [slot0x2CKeyX, common0] }"
        );
    }
}
