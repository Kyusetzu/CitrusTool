use std::fmt;

/// Number of key slots the AES engine has (0x00-0x3F).
pub const SLOT_COUNT: u8 = 0x40;
/// Number of common Y keys (`common0`-`common5`).
pub const COMMON_KEY_COUNT: u8 = 6;

/// Which half of a slot's key a [`KeyName::Slot`] refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum KeyKind {
    X,
    Y,
    Normal,
}

/// The name of a key in a key file.
///
/// The derived order is the order keys are written to a file: by slot, then
/// X, Y, Normal; then the common keys; then the generator constant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum KeyName {
    Slot {
        slot: u8,
        kind: KeyKind,
    },
    CommonY {
        index: u8,
    },
    GeneratorConstant,
    /// The NCCH fixed key of system titles (key file name `ncchFixedSystemKey`).
    FixedSystem,
    /// The seed of a seed-crypted title, from `seeddb.bin`; never in a key file.
    Seed {
        title_id: u64,
    },
}

/// The keys needed to decrypt and install titles, in the order they are reported.
pub const TITLE_KEYS: [KeyName; 11] = [
    slot_x(0x3D),
    KeyName::CommonY { index: 0 },
    KeyName::CommonY { index: 1 },
    KeyName::CommonY { index: 2 },
    KeyName::CommonY { index: 3 },
    KeyName::CommonY { index: 4 },
    KeyName::CommonY { index: 5 },
    slot_x(0x2C),
    slot_x(0x25),
    slot_x(0x18),
    slot_x(0x1B),
];

const fn slot_x(slot: u8) -> KeyName {
    KeyName::Slot {
        slot,
        kind: KeyKind::X,
    }
}

impl KeyName {
    /// A slot key name; fails for slots above 0x3F.
    pub fn slot(slot: u8, kind: KeyKind) -> Result<KeyName, super::KeyError> {
        if slot >= SLOT_COUNT {
            return Err(super::KeyError::SlotOutOfRange { slot });
        }
        Ok(KeyName::Slot { slot, kind })
    }

    /// A common KeyY name; fails for indices above 5.
    pub fn common(index: u8) -> Result<KeyName, super::KeyError> {
        if index >= COMMON_KEY_COUNT {
            return Err(super::KeyError::CommonIndexOutOfRange { index });
        }
        Ok(KeyName::CommonY { index })
    }

    /// Parses a key file name such as `slot0x2CKeyX` or `common0`.
    ///
    /// The slot number is hex and case-insensitive; the rest is case-sensitive.
    /// Returns `None` for anything that is not a key CitrusTool knows.
    pub fn parse(name: &str) -> Option<KeyName> {
        if name == "generatorConstant" {
            return Some(KeyName::GeneratorConstant);
        }
        if name == "ncchFixedSystemKey" {
            return Some(KeyName::FixedSystem);
        }
        if let Some(rest) = name.strip_prefix("common") {
            let mut chars = rest.chars();
            let index = chars.next()?.to_digit(10)?;
            if chars.next().is_some() || index >= u32::from(COMMON_KEY_COUNT) {
                return None;
            }
            return Some(KeyName::CommonY {
                index: u8::try_from(index).ok()?,
            });
        }
        let rest = name.strip_prefix("slot0x")?;
        let digits = rest.bytes().take_while(u8::is_ascii_hexdigit).count();
        if !(1..=2).contains(&digits) {
            return None;
        }
        // Hex digits are ASCII, so `digits` is a character boundary.
        let (hex, suffix) = rest.split_at(digits);
        let slot = u8::from_str_radix(hex, 16).ok()?;
        if slot >= SLOT_COUNT {
            return None;
        }
        let kind = match suffix {
            "KeyX" => KeyKind::X,
            "KeyY" => KeyKind::Y,
            "KeyN" => KeyKind::Normal,
            _ => return None,
        };
        Some(KeyName::Slot { slot, kind })
    }
}

impl fmt::Display for KeyName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeyName::Slot { slot, kind } => {
                let kind = match kind {
                    KeyKind::X => 'X',
                    KeyKind::Y => 'Y',
                    KeyKind::Normal => 'N',
                };
                write!(f, "slot0x{slot:02X}Key{kind}")
            }
            KeyName::CommonY { index } => write!(f, "common{index}"),
            KeyName::GeneratorConstant => f.write_str("generatorConstant"),
            KeyName::FixedSystem => f.write_str("ncchFixedSystemKey"),
            KeyName::Seed { title_id } => write!(f, "seed for {title_id:016X}"),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn key_name_constructors_validate() {
        use crate::keys::KeyError;
        assert_eq!(
            KeyName::slot(0x40, KeyKind::X),
            Err(KeyError::SlotOutOfRange { slot: 0x40 })
        );
        assert_eq!(
            KeyName::common(6),
            Err(KeyError::CommonIndexOutOfRange { index: 6 })
        );
        assert_eq!(KeyName::common(5), Ok(KeyName::CommonY { index: 5 }));
    }

    use super::*;

    #[test]
    fn seed_name_displays_its_title() {
        let name = KeyName::Seed {
            title_id: 0x0004_0000_0012_BE00,
        };
        assert_eq!(name.to_string(), "seed for 000400000012BE00");
        assert_eq!(KeyName::parse("seed for 000400000012BE00"), None);
        assert_eq!(KeyName::FixedSystem.to_string(), "ncchFixedSystemKey");
        assert_eq!(
            KeyName::parse("ncchFixedSystemKey"),
            Some(KeyName::FixedSystem)
        );
    }

    #[test]
    fn parse_and_display_round_trip() {
        let cases = [
            (
                "slot0x2CKeyX",
                KeyName::Slot {
                    slot: 0x2C,
                    kind: KeyKind::X,
                },
                "slot0x2CKeyX",
            ),
            (
                "slot0x2cKeyX",
                KeyName::Slot {
                    slot: 0x2C,
                    kind: KeyKind::X,
                },
                "slot0x2CKeyX",
            ),
            (
                "slot0x4KeyY",
                KeyName::Slot {
                    slot: 0x04,
                    kind: KeyKind::Y,
                },
                "slot0x04KeyY",
            ),
            (
                "slot0x0CKeyN",
                KeyName::Slot {
                    slot: 0x0C,
                    kind: KeyKind::Normal,
                },
                "slot0x0CKeyN",
            ),
            ("common0", KeyName::CommonY { index: 0 }, "common0"),
            ("common5", KeyName::CommonY { index: 5 }, "common5"),
            (
                "generatorConstant",
                KeyName::GeneratorConstant,
                "generatorConstant",
            ),
        ];
        for (input, name, shown) in cases {
            assert_eq!(KeyName::parse(input), Some(name), "{input}");
            assert_eq!(name.to_string(), shown);
        }
    }

    #[test]
    fn parse_rejects_invalid_names() {
        for input in [
            "slot0x40KeyX",
            "slot0x2CKeyZ",
            "slot0x2Ckeyx",
            "slot0x123KeyX",
            "common6",
            "common",
            "common01",
            "otpKey",
            "nfcSecret0Phrase",
            "",
        ] {
            assert_eq!(KeyName::parse(input), None, "{input}");
        }
    }

    #[test]
    fn parse_rejects_malformed_and_non_ascii_input() {
        // Key files are untrusted input: none of these may panic.
        for input in [
            "slot0x",
            "slot0xKeyX",
            "Slot0x2CKeyX",
            "slot2CKeyX",
            "slot0x2C KeyX",
            "slot0x2CKeyXX",
            "slot0x\u{e9}KeyX",
            "slot0x2\u{e9}KeyX",
            "common\u{663}",
            "common5\u{663}",
            "Common0",
            "generatorconstant",
        ] {
            assert_eq!(KeyName::parse(input), None, "{input}");
        }
    }

    #[test]
    fn names_sort_in_file_order() {
        let x = |slot| KeyName::Slot {
            slot,
            kind: KeyKind::X,
        };
        let y = |slot| KeyName::Slot {
            slot,
            kind: KeyKind::Y,
        };
        let n = |slot| KeyName::Slot {
            slot,
            kind: KeyKind::Normal,
        };
        let mut names = [
            KeyName::GeneratorConstant,
            KeyName::CommonY { index: 1 },
            n(0x02),
            KeyName::CommonY { index: 0 },
            y(0x02),
            x(0x03),
            x(0x02),
        ];
        names.sort();
        assert_eq!(
            names,
            [
                x(0x02),
                y(0x02),
                n(0x02),
                x(0x03),
                KeyName::CommonY { index: 0 },
                KeyName::CommonY { index: 1 },
                KeyName::GeneratorConstant,
            ]
        );
    }

    #[test]
    fn title_keys_are_valid_and_in_order() {
        let shown: Vec<String> = TITLE_KEYS.iter().map(ToString::to_string).collect();
        assert_eq!(
            shown,
            [
                "slot0x3DKeyX",
                "common0",
                "common1",
                "common2",
                "common3",
                "common4",
                "common5",
                "slot0x2CKeyX",
                "slot0x25KeyX",
                "slot0x18KeyX",
                "slot0x1BKeyX",
            ]
        );
        for name in TITLE_KEYS {
            assert_eq!(KeyName::parse(&name.to_string()), Some(name));
        }
    }
}
