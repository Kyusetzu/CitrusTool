use std::fmt;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use zeroize::Zeroizing;

use super::{AesKey, GENERATOR_CONSTANT, KeyName, KeySet};

/// A problem found while reading a key file.
///
/// Warnings never repeat a key value. They carry a line number and, at most, a
/// key name: a known one, or an unknown one only when it is short and plain
/// (see [`KeyFileWarning::UnknownName`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyFileWarning {
    /// The line is not of the form `name=value`.
    MalformedLine { line: usize },
    /// The value is not 32 hex digits.
    InvalidValue { line: usize, name: String },
    /// The name is not a key CitrusTool knows. The name comes from the file, so
    /// it is only echoed when it is 1 to 48 characters of `A-Z`, `a-z`, `0-9`
    /// and `_` with no run of 16 or more hex digits. Anything else (empty,
    /// longer, other characters such as spaces or escape sequences, or key-like
    /// hex) is shown as `<redacted>`.
    UnknownName { line: usize, name: String },
    /// The key was already defined on an earlier line.
    Duplicate { line: usize, name: KeyName },
    /// The file's `generatorConstant` is not the built-in one.
    GeneratorMismatch { line: usize },
    /// The file has `:sections`, and `count` entries come before the first one (the first on
    /// `first_line`): they are ignored. Typical of an old key file with a stray `:` line.
    OutsideAes { first_line: usize, count: usize },
    /// The file has `:sections` but no `:AES` section, so it gives no keys.
    NoAesSection,
}

impl fmt::Display for KeyFileWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeyFileWarning::OutsideAes { first_line, count } => write!(
                f,
                "{count} line{} before the first :section ignored (first on line {first_line}); keys belong in the :AES section",
                if *count == 1 { "" } else { "s" }
            ),
            KeyFileWarning::NoAesSection => {
                f.write_str("the file has :sections but no :AES section, so it gives no keys")
            }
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
    let mut before_sections: Option<(usize, usize)> = None;
    let (mut any_section, mut has_aes) = (false, false);
    for (number, line) in significant_lines(text) {
        if let Some(section) = line.strip_prefix(':') {
            any_section = true;
            in_aes = section.trim_ascii() == "AES";
            has_aes |= in_aes;
        } else if in_aes {
            parse_entry(number, line, &mut parsed);
        } else if !any_section {
            // other sections (`:NFC`, …) are Azahar's and ignored quietly; lines before any
            // section are not where keys go in a sectioned file
            before_sections.get_or_insert((number, 0)).1 += 1;
        }
    }
    if let Some((first_line, count)) = before_sections {
        parsed
            .warnings
            .insert(0, KeyFileWarning::OutsideAes { first_line, count });
    }
    if sectioned && !has_aes {
        parsed.warnings.push(KeyFileWarning::NoAesSection);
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

/// The longest unknown name a warning echoes.
const MAX_ECHOED_NAME_LEN: usize = 48;

/// An `UnknownName` warning that echoes the name only when it is safe to.
///
/// The name is arbitrary file text, which a warning must not pass on to the
/// terminal as is: a file with its sides swapped (`<key>=slot0x2CKeyX`), or a
/// key written as `00 01 02 …`, would put the key into the warning, and control
/// characters could drive the terminal. The name is echoed only if it is
/// 1 to [`MAX_ECHOED_NAME_LEN`] characters of `A-Z`, `a-z`, `0-9` and `_` and has
/// no run of [`KEY_MATERIAL_RUN`] or more hex digits; otherwise it is
/// `<redacted>`.
fn unknown_name(line: usize, name: &str) -> KeyFileWarning {
    let name = if is_echoable_name(name) {
        name
    } else {
        "<redacted>"
    };
    KeyFileWarning::UnknownName {
        line,
        name: name.to_owned(),
    }
}

/// Whether `name` may be shown in a warning, see [`unknown_name`].
fn is_echoable_name(name: &str) -> bool {
    (1..=MAX_ECHOED_NAME_LEN).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !has_hex_run(name)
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

/// The dialect [`write_key_file`] produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyFileFormat {
    /// Azahar's `keys.txt`: a comment, the `:AES` section header, then the entries.
    Azahar,
    /// Citra's `aes_keys.txt`: the entries alone, with no comment or section line.
    Legacy,
}

/// Renders `keys` as key file text, followed by the built-in `generatorConstant`.
///
/// Every line ends in `\n` and the keys come in [`KeyName`] order. This text
/// holds the key bytes, so it must only go to the key file itself; it is wiped
/// when dropped.
pub fn write_key_file(keys: &KeySet, format: KeyFileFormat) -> Zeroizing<String> {
    let header = match format {
        KeyFileFormat::Azahar => "# CitrusTool key file. Keep it private.\n:AES\n",
        KeyFileFormat::Legacy => "",
    };
    // Seeds come from seeddb.bin and are never written into a key file.
    let entries = || {
        keys.iter()
            .filter(|(name, _)| !matches!(name, KeyName::Seed { .. }))
            .chain([(KeyName::GeneratorConstant, &GENERATOR_CONSTANT)])
    };
    // Sized up front: growing the buffer would leave copies of the keys behind
    // that nothing wipes.
    let len = header.len() + entries().map(|(name, _)| entry_len(name)).sum::<usize>();
    let mut out = Zeroizing::new(String::with_capacity(len));
    out.push_str(header);
    for (name, key) in entries() {
        push_entry(&mut out, name, key);
    }
    debug_assert_eq!(out.len(), len, "entry_len disagrees with push_entry");
    out
}

/// The length of the line [`push_entry`] writes for `name`: the name, `=`, 32
/// hex digits and `\n`.
fn entry_len(name: KeyName) -> usize {
    name.to_string().len() + 34
}

/// Appends one `name=HEX` line.
fn push_entry(out: &mut String, name: KeyName, key: &AesKey) {
    out.push_str(&name.to_string());
    out.push('=');
    out.push_str(&Zeroizing::new(key.to_hex_upper()));
    out.push('\n');
}

/// The largest file [`load_key_file`] accepts. Real key files are a few KiB.
pub const MAX_KEY_FILE_SIZE: u64 = 1024 * 1024;

/// Why a key file could not be read.
///
/// No variant carries file content: only the path and, for `Io`, the operating
/// system's error.
#[derive(Debug, thiserror::Error)]
pub enum KeyFileError {
    #[error("cannot read key file {}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error("{} is larger than 1 MiB; this is not a key file", path.display())]
    TooLarge { path: PathBuf },
    #[error("{} is not UTF-8 text; this is not a key file", path.display())]
    NotText { path: PathBuf },
}

/// Reads and parses the key file at `path`.
///
/// The file is opened read-only and its size is checked before anything is
/// read, so pointing this at a large file (a ROM, a `boot9.bin` dump) costs
/// nothing. Only a regular file of at most [`MAX_KEY_FILE_SIZE`] bytes holding
/// UTF-8 text is parsed; bad lines inside it become warnings, see
/// [`parse_key_file`].
pub fn load_key_file(path: &Path) -> Result<ParsedKeyFile, KeyFileError> {
    let io_error = |source| KeyFileError::Io {
        path: path.to_path_buf(),
        source,
    };
    let too_large = || KeyFileError::TooLarge {
        path: path.to_path_buf(),
    };

    let file = crate::io::open_regular(path).map_err(io_error)?;
    let metadata = file.metadata().map_err(io_error)?;
    // Opening a FIFO can already block, before this check. What the check does
    // is give directories and devices the same `Io` error on every platform
    // (a directory opens on Unix and fails only when read, but fails to open
    // on Windows), instead of a size that means nothing.
    if !metadata.is_file() {
        return Err(io_error(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        )));
    }
    if metadata.len() > MAX_KEY_FILE_SIZE {
        return Err(too_large());
    }

    // The size check can be outdated or wrong (the file may grow, or report a
    // size that is not its length). The read itself is bounded, so no stream
    // can make it allocate more than the limit.
    let mut bytes = Vec::new();
    file.take(MAX_KEY_FILE_SIZE + 1)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    if bytes.len() as u64 > MAX_KEY_FILE_SIZE {
        return Err(too_large());
    }

    // The conversion error would hand the bytes back; it is dropped on purpose.
    let text = String::from_utf8(bytes).map_err(|_| KeyFileError::NotText {
        path: path.to_path_buf(),
    })?;
    Ok(parse_key_file(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_are_never_exported() {
        let mut keys = KeySet::new();
        keys.insert(
            KeyName::Slot {
                slot: 0x2C,
                kind: crate::keys::KeyKind::X,
            },
            AesKey::from_bytes([1; 16]),
        )
        .unwrap();
        keys.insert(
            KeyName::Seed {
                title_id: 0x0004_0000_00AB_C000,
            },
            AesKey::from_bytes([0x5E; 16]),
        )
        .unwrap();
        for format in [KeyFileFormat::Azahar, KeyFileFormat::Legacy] {
            let text = write_key_file(&keys, format);
            assert!(text.contains("slot0x2CKeyX"));
            assert!(
                !text.contains("seed") && !text.to_lowercase().contains("5e5e5e5e"),
                "{}",
                &*text
            );
        }
    }

    #[test]
    fn fixed_system_key_round_trips_through_the_key_file() {
        let parsed = parse_key_file(&format!("ncchFixedSystemKey={}\n", "f5".repeat(16)));
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        assert!(parsed.keys.contains(KeyName::FixedSystem));
        let text = write_key_file(&parsed.keys, KeyFileFormat::Azahar);
        assert!(text.contains("ncchFixedSystemKey="));
    }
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
        // the line before the first header is reported; `:aes` is just another section
        assert_eq!(
            parsed.warnings,
            vec![KeyFileWarning::OutsideAes {
                first_line: 1,
                count: 1
            }]
        );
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

    /// The text of the only warning `text` produces, which must be an
    /// `UnknownName` one.
    fn unknown_name_warning(text: &str) -> String {
        let parsed = parse_key_file(text);
        assert_eq!(parsed.warnings.len(), 1, "{:?}", parsed.warnings);
        assert!(
            matches!(parsed.warnings[0], KeyFileWarning::UnknownName { .. }),
            "{:?}",
            parsed.warnings
        );
        assert!(parsed.keys.is_empty());
        parsed.warnings[0].to_string()
    }

    #[test]
    fn unknown_name_with_separated_hex_is_redacted() {
        // `00 01 02 … 0F` has no run of 16 digits, but it is still a key.
        let spaced: Vec<String> = (0..16u8).map(|i| format!("{i:02X}")).collect();
        let name = spaced.join(" ");
        let message = unknown_name_warning(&format!("{name}=slot0x2CKeyX\n"));
        assert_eq!(message, "line 1: unknown key name `<redacted>` ignored");
        assert!(!message.contains("00 01"));
    }

    #[test]
    fn unknown_name_with_control_characters_is_redacted() {
        let message = unknown_name_warning("\u{1b}[31m=whatever\n");
        assert_eq!(message, "line 1: unknown key name `<redacted>` ignored");
        assert!(!message.contains('\u{1b}'));
    }

    #[test]
    fn unknown_name_length_limit_is_forty_eight_characters() {
        // `z` is not a hex digit, so only the length decides.
        let at_limit = unknown_name_warning(&format!("{}=x\n", "z".repeat(48)));
        assert_eq!(
            at_limit,
            format!("line 1: unknown key name `{}` ignored", "z".repeat(48))
        );
        let over_limit = unknown_name_warning(&format!("{}=x\n", "z".repeat(49)));
        assert_eq!(over_limit, "line 1: unknown key name `<redacted>` ignored");
    }

    #[test]
    fn unknown_name_outside_the_plain_identifier_alphabet_is_redacted() {
        for name in ["", "two words", "caf\u{e9}", "dash-ed", "dot.ted", "q?"] {
            let message = unknown_name_warning(&format!("{name}=x\n"));
            assert_eq!(
                message, "line 1: unknown key name `<redacted>` ignored",
                "name {name:?}"
            );
        }
    }

    #[test]
    fn plain_unknown_names_are_shown() {
        for name in ["otpKey", "nfcSecret0Phrase", "slot0x2CKeyZ", "_x_9"] {
            let message = unknown_name_warning(&format!("{name}=x\n"));
            assert_eq!(
                message,
                format!("line 1: unknown key name `{name}` ignored")
            );
        }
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

    fn sample() -> KeySet {
        let mut keys = KeySet::new();
        keys.insert(KeyName::CommonY { index: 0 }, counting(0x10))
            .unwrap();
        keys.insert(X_2C, counting(0x00)).unwrap();
        keys
    }

    #[test]
    fn azahar_output_is_exact() {
        let expected = format!(
            "# CitrusTool key file. Keep it private.\n:AES\nslot0x2CKeyX={}\ncommon0={}\ngeneratorConstant={}\n",
            hex(0x00),
            hex(0x10),
            GENERATOR_CONSTANT.to_hex_upper()
        );
        // Not `assert_eq!`: a failure would print the generator constant.
        assert!(
            *write_key_file(&sample(), KeyFileFormat::Azahar) == expected,
            "key file text differs from the expected Azahar layout"
        );
    }

    #[test]
    fn legacy_output_has_no_header() {
        let expected = format!(
            "slot0x2CKeyX={}\ncommon0={}\ngeneratorConstant={}\n",
            hex(0x00),
            hex(0x10),
            GENERATOR_CONSTANT.to_hex_upper()
        );
        // Not `assert_eq!`: a failure would print the generator constant.
        assert!(
            *write_key_file(&sample(), KeyFileFormat::Legacy) == expected,
            "key file text differs from the expected legacy layout"
        );
    }

    #[test]
    fn key_file_text_is_wiped_on_drop() {
        let text: Zeroizing<String> = write_key_file(&sample(), KeyFileFormat::Azahar);
        assert!(text.starts_with("# CitrusTool key file."));
    }

    #[test]
    fn key_file_text_is_built_in_one_allocation() {
        // Growing the buffer would leave copies of the keys behind that nothing wipes.
        for format in [KeyFileFormat::Azahar, KeyFileFormat::Legacy] {
            let text = write_key_file(&sample(), format);
            assert_eq!(
                text.capacity(),
                text.len(),
                "{format:?} text was reallocated"
            );
        }
    }

    #[test]
    fn written_files_parse_back_identically() {
        for format in [KeyFileFormat::Azahar, KeyFileFormat::Legacy] {
            let parsed = parse_key_file(&write_key_file(&sample(), format));
            assert_eq!(parsed.warnings, vec![]);
            assert_eq!(parsed.keys, sample());
        }
    }

    #[test]
    fn load_key_file_reports_unusable_files() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            load_key_file(&dir.path().join("missing.txt")),
            Err(KeyFileError::Io { .. })
        ));
        assert!(matches!(
            load_key_file(dir.path()),
            Err(KeyFileError::Io { .. })
        ));

        let big = dir.path().join("big.txt");
        std::fs::write(&big, vec![b'#'; (MAX_KEY_FILE_SIZE + 1) as usize]).unwrap();
        assert!(matches!(
            load_key_file(&big),
            Err(KeyFileError::TooLarge { .. })
        ));

        let binary = dir.path().join("boot9.bin");
        std::fs::write(&binary, [0xFF, 0xFE, 0x00, 0x80]).unwrap();
        assert!(matches!(
            load_key_file(&binary),
            Err(KeyFileError::NotText { .. })
        ));
    }

    #[test]
    fn error_messages_show_the_path_and_never_the_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keys.txt");

        let missing = load_key_file(&path).unwrap_err();
        let message = missing.to_string();
        assert!(message.starts_with(&format!("cannot read key file {}: ", path.display())));

        // Text that looks like key material, followed by bytes that are not UTF-8.
        let mut content = hex(0).into_bytes();
        content.extend([0xFF, 0xFE]);
        std::fs::write(&path, content).unwrap();
        let message = load_key_file(&path).unwrap_err().to_string();
        assert_eq!(
            message,
            format!(
                "{} is not UTF-8 text; this is not a key file",
                path.display()
            )
        );
        assert!(!message.contains(&hex(0)));

        std::fs::write(&path, vec![b'#'; (MAX_KEY_FILE_SIZE + 1) as usize]).unwrap();
        assert_eq!(
            load_key_file(&path).unwrap_err().to_string(),
            format!(
                "{} is larger than 1 MiB; this is not a key file",
                path.display()
            )
        );
    }

    #[test]
    fn a_file_of_exactly_the_limit_is_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keys.txt");
        std::fs::write(&path, vec![b'#'; MAX_KEY_FILE_SIZE as usize]).unwrap();
        let parsed = load_key_file(&path).unwrap();
        assert!(parsed.keys.is_empty());
        assert_eq!(parsed.warnings, vec![]);
    }

    #[test]
    fn load_key_file_parses_a_valid_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keys.txt");
        std::fs::write(
            &path,
            write_key_file(&sample(), KeyFileFormat::Azahar).as_bytes(),
        )
        .unwrap();
        assert_eq!(load_key_file(&path).unwrap().keys, sample());
    }

    #[test]
    fn lines_outside_the_aes_section_are_reported() {
        let hex = "00112233445566778899AABBCCDDEEFF";
        let parsed = parse_key_file(&format!("slot0x2CKeyX={hex}\n:other\nslot0x25KeyX={hex}\n"));
        assert!(parsed.keys.is_empty());
        assert_eq!(
            parsed.warnings,
            [
                KeyFileWarning::OutsideAes {
                    first_line: 1,
                    count: 1
                },
                KeyFileWarning::NoAesSection
            ]
        );
        let text = parsed.warnings[0].to_string();
        assert!(
            text.contains("1 line") && text.contains(":AES") && !text.contains(hex),
            "{text}"
        );
        let clean = parse_key_file(&format!(":AES\nslot0x2CKeyX={hex}\n"));
        assert!(clean.warnings.is_empty());
    }
}
