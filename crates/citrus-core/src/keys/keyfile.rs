use std::fmt;

use super::{AesKey, GENERATOR_CONSTANT, KeyName, KeySet};

/// A problem found while reading a key file.
///
/// Warnings never repeat a key value: they carry a line number and, at most, a
/// key name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyFileWarning {
    /// The line is not of the form `name=value`.
    MalformedLine { line: usize },
    /// The value is not 32 hex digits.
    InvalidValue { line: usize, name: String },
    /// The name is not a key CitrusTool knows. A name that looks like key
    /// material (a long run of hex digits) is shown as `<redacted>`.
    UnknownName { line: usize, name: String },
    /// The key was already defined on an earlier line.
    Duplicate { line: usize, name: KeyName },
    /// The file's `generatorConstant` is not the built-in one.
    GeneratorMismatch { line: usize },
}

impl fmt::Display for KeyFileWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeyFileWarning::MalformedLine { line } => {
                write!(f, "line {line}: expected name=value")
            }
            KeyFileWarning::InvalidValue { line, name } => write!(
                f,
                "line {line}: invalid value for {name} (expected 32 hex digits)"
            ),
            KeyFileWarning::UnknownName { line, name } => {
                write!(f, "line {line}: unknown key name `{name}` ignored")
            }
            KeyFileWarning::Duplicate { line, name } => write!(
                f,
                "line {line}: {name} appears more than once; the last value is used"
            ),
            KeyFileWarning::GeneratorMismatch { line } => write!(
                f,
                "line {line}: generatorConstant differs from the built-in value and is ignored"
            ),
        }
    }
}

/// The keys read from a key file, and what was wrong with it.
///
/// `Debug` shows key names only, never key bytes.
#[derive(Debug)]
pub struct ParsedKeyFile {
    pub keys: KeySet,
    pub warnings: Vec<KeyFileWarning>,
}

/// Parses an Azahar key file (`:AES` section) or a legacy Citra `aes_keys.txt`.
///
/// Key files are untrusted input: bad lines become warnings and never abort
/// the parse. Without any `:section` line, every line counts. With one, only
/// the lines inside `:AES` count.
pub fn parse_key_file(text: &str) -> ParsedKeyFile {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let sectioned = significant_lines(text).any(|(_, line)| line.starts_with(':'));

    let mut parsed = ParsedKeyFile {
        keys: KeySet::new(),
        warnings: Vec::new(),
    };
    let mut in_aes = !sectioned;
    for (number, line) in significant_lines(text) {
        if let Some(section) = line.strip_prefix(':') {
            in_aes = section.trim_ascii() == "AES";
        } else if in_aes {
            parse_entry(number, line, &mut parsed);
        }
    }
    parsed
}

/// The numbered, trimmed lines that are neither empty nor comments.
fn significant_lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.lines()
        .enumerate()
        // `lines` drops the `\r` of CRLF; `trim_ascii` drops the surrounding blanks.
        .map(|(index, line)| (index + 1, line.trim_ascii()))
        .filter(|(_, line)| !line.is_empty() && !line.starts_with('#'))
}

/// Handles one `name=value` line, recording a warning or storing the key.
fn parse_entry(line: usize, text: &str, parsed: &mut ParsedKeyFile) {
    let Some((name, value)) = text
        .split_once('=')
        .filter(|(_, value)| !value.contains('='))
    else {
        parsed.warnings.push(KeyFileWarning::MalformedLine { line });
        return;
    };
    let (name, value) = (name.trim_ascii(), value.trim_ascii());

    // The name is checked first, so the value of an unknown entry is never looked at.
    let Some(key_name) = KeyName::parse(name) else {
        parsed.warnings.push(unknown_name(line, name));
        return;
    };
    let Ok(key) = AesKey::from_hex(value) else {
        parsed.warnings.push(KeyFileWarning::InvalidValue {
            line,
            name: key_name.to_string(),
        });
        return;
    };

    if key_name == KeyName::GeneratorConstant {
        if key != GENERATOR_CONSTANT {
            parsed
                .warnings
                .push(KeyFileWarning::GeneratorMismatch { line });
        }
        return;
    }
    match parsed.keys.insert(key_name, key) {
        Ok(None) => {}
        Ok(Some(_)) => parsed.warnings.push(KeyFileWarning::Duplicate {
            line,
            name: key_name,
        }),
        // `KeyName::parse` only returns names a `KeySet` accepts, so this is not
        // expected; if it ever happens the entry is not a key we can use.
        Err(_) => parsed.warnings.push(unknown_name(line, name)),
    }
}

/// A run of this many hex digits in a name is treated as key material.
const KEY_MATERIAL_RUN: usize = 16;

/// An `UnknownName` warning that never echoes key material.
///
/// A file with its sides swapped (`<key>=slot0x2CKeyX`) would otherwise put the
/// key into the warning.
fn unknown_name(line: usize, name: &str) -> KeyFileWarning {
    let name = if has_hex_run(name) {
        "<redacted>"
    } else {
        name
    };
    KeyFileWarning::UnknownName {
        line,
        name: name.to_owned(),
    }
}

/// Whether `text` holds [`KEY_MATERIAL_RUN`] or more consecutive ASCII hex digits.
fn has_hex_run(text: &str) -> bool {
    let mut run = 0;
    for byte in text.bytes() {
        run = if byte.is_ascii_hexdigit() { run + 1 } else { 0 };
        if run >= KEY_MATERIAL_RUN {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::test_util::{counting, hex};
    use crate::keys::{GENERATOR_CONSTANT, KeyKind, KeyName};

    const X_2C: KeyName = KeyName::Slot {
        slot: 0x2C,
        kind: KeyKind::X,
    };
    const X_25: KeyName = KeyName::Slot {
        slot: 0x25,
        kind: KeyKind::X,
    };

    #[test]
    fn legacy_file_parses_slots_and_common_keys() {
        let text = format!("slot0x2CKeyX={}\ncommon0={}\n", hex(0x00), hex(0x10));
        let parsed = parse_key_file(&text);
        assert_eq!(parsed.warnings, vec![]);
        assert_eq!(parsed.keys.get(X_2C), Some(&counting(0x00)));
        assert_eq!(
            parsed.keys.get(KeyName::CommonY { index: 0 }),
            Some(&counting(0x10))
        );
    }

    #[test]
    fn sectioned_file_reads_only_aes_section() {
        let text = format!(
            ":AES\nslot0x2CKeyX={}\n:OTHER\nslot0x25KeyX={}\n",
            hex(0),
            hex(1)
        );
        let parsed = parse_key_file(&text);
        assert!(parsed.keys.contains(X_2C));
        assert!(!parsed.keys.contains(X_25));
        assert_eq!(parsed.warnings, vec![]);
    }

    #[test]
    fn bom_crlf_comments_and_blank_lines_are_handled() {
        let text = format!(
            "\u{FEFF}# comment\r\n\r\n:AES\r\n  slot0x2CKeyX = {}  \r\n",
            hex(0)
        );
        let parsed = parse_key_file(&text);
        assert_eq!(parsed.warnings, vec![]);
        assert_eq!(parsed.keys.get(X_2C), Some(&counting(0)));
    }

    #[test]
    fn invalid_value_warns_without_echoing_the_value() {
        let parsed = parse_key_file("slot0x2CKeyX=SECRET123\n");
        assert_eq!(
            parsed.warnings,
            vec![KeyFileWarning::InvalidValue {
                line: 1,
                name: "slot0x2CKeyX".into()
            }]
        );
        assert!(!parsed.warnings[0].to_string().contains("SECRET123"));
        assert!(parsed.keys.is_empty());
    }

    #[test]
    fn unknown_names_and_other_sections_are_ignored_with_warnings() {
        let long = "AB".repeat(40);
        let text = format!(
            ":AES\notpKey={}\nnfcSecret0Phrase={long}\nno_equals_sign\na=b=c\n:NFC\nwhatever\n",
            hex(0)
        );
        let parsed = parse_key_file(&text);
        assert_eq!(
            parsed.warnings,
            vec![
                KeyFileWarning::UnknownName {
                    line: 2,
                    name: "otpKey".into()
                },
                KeyFileWarning::UnknownName {
                    line: 3,
                    name: "nfcSecret0Phrase".into()
                },
                KeyFileWarning::MalformedLine { line: 4 },
                KeyFileWarning::MalformedLine { line: 5 },
            ]
        );
        assert!(
            parsed
                .warnings
                .iter()
                .all(|w| !w.to_string().contains(&long))
        );
    }

    #[test]
    fn duplicate_last_value_wins_with_warning() {
        let text = format!("slot0x2CKeyX={}\nslot0x2CKeyX={}\n", hex(0), hex(1));
        let parsed = parse_key_file(&text);
        assert_eq!(
            parsed.warnings,
            vec![KeyFileWarning::Duplicate {
                line: 2,
                name: X_2C
            }]
        );
        assert_eq!(parsed.keys.get(X_2C), Some(&counting(1)));
    }

    #[test]
    fn generator_constant_line_is_checked_not_stored() {
        let same = format!("generatorConstant={}\n", GENERATOR_CONSTANT.to_hex_upper());
        let parsed = parse_key_file(&same);
        assert_eq!(parsed.warnings, vec![]);
        assert!(parsed.keys.is_empty());

        let other = format!("generatorConstant={}\n", hex(0));
        assert_eq!(
            parse_key_file(&other).warnings,
            vec![KeyFileWarning::GeneratorMismatch { line: 1 }]
        );
    }

    #[test]
    fn section_names_are_trimmed_and_matched_exactly() {
        // Lines before the first header and inside `:aes` are outside `:AES`.
        let text = format!(
            "slot0x25KeyX={}\n:aes\nslot0x25KeyY={}\n:  AES \nslot0x2CKeyX={}\n",
            hex(0),
            hex(1),
            hex(2)
        );
        let parsed = parse_key_file(&text);
        assert_eq!(parsed.warnings, vec![]);
        assert_eq!(parsed.keys.len(), 1);
        assert_eq!(parsed.keys.get(X_2C), Some(&counting(2)));
    }

    #[test]
    fn invalid_repeat_keeps_the_earlier_value() {
        let text = format!("slot0x2CKeyX={}\nslot0x2cKeyX=not-hex\n", hex(0));
        let parsed = parse_key_file(&text);
        assert_eq!(
            parsed.warnings,
            vec![KeyFileWarning::InvalidValue {
                line: 2,
                name: "slot0x2CKeyX".into()
            }]
        );
        assert_eq!(parsed.keys.get(X_2C), Some(&counting(0)));
    }

    #[test]
    fn unknown_name_that_looks_like_key_material_is_redacted() {
        // A file with its sides swapped puts the key where the name belongs.
        let text = format!("{}=slot0x2CKeyX\n", hex(0));
        let parsed = parse_key_file(&text);
        assert_eq!(
            parsed.warnings,
            vec![KeyFileWarning::UnknownName {
                line: 1,
                name: "<redacted>".into()
            }]
        );
        assert!(!parsed.warnings[0].to_string().contains(&hex(0)));
        assert!(parsed.keys.is_empty());
    }

    #[test]
    fn hex_run_threshold_is_sixteen_digits() {
        assert!(has_hex_run(&"aB".repeat(8)));
        assert!(has_hex_run("name0123456789ABCDEFname"));
        assert!(!has_hex_run(&"aB".repeat(7)));
        // A non-hex character resets the run.
        assert!(!has_hex_run("0123456789ABCDE-0123456789ABCDE"));
        assert!(!has_hex_run("nfcSecret0Phrase"));
    }
}
