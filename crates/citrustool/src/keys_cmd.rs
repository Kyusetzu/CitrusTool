use std::io::{self, ErrorKind, Write};
use std::path::Path;

use anyhow::{Result, bail};
use citrus_core::keys::{
    KeyFileError, KeyName, ParsedKeyFile, TITLE_KEYS, default_key_file, load_key_file,
};

/// `citrustool keys status`: reports which keys for 3DS titles a key file has.
///
/// Prints key names and states only, never key values. Without `keys`, the
/// default key file in the config directory is read.
pub fn run_status(keys: Option<&Path>) -> Result<()> {
    let Some(path) = keys.map(Path::to_path_buf).or_else(default_key_file) else {
        bail!("cannot determine the config directory; use --keys or set CITRUSTOOL_CONFIG_DIR");
    };
    let parsed = match load_key_file(&path) {
        Ok(parsed) => parsed,
        Err(KeyFileError::Io { source, .. }) if source.kind() == ErrorKind::NotFound => bail!(
            "no key file at {}; run `citrustool keys import <file>` first",
            path.display()
        ),
        Err(err) => return Err(err.into()),
    };
    io::stdout().write_all(render_status(&path, &parsed).as_bytes())?;
    Ok(())
}

/// The status report for the key file at `path`, which was read as `parsed`.
fn render_status(path: &Path, parsed: &ParsedKeyFile) -> String {
    let mut lines = vec![
        format!("Key file: {}", path.display()),
        "Keys for 3DS titles:".to_string(),
    ];
    lines.extend(TITLE_KEYS.iter().map(|&name| {
        let state = if parsed.keys.contains(name) {
            "present"
        } else {
            "missing"
        };
        row(name, state)
    }));
    lines.push(row(KeyName::GeneratorConstant, "built in"));

    let other = parsed
        .keys
        .iter()
        .filter(|(name, _)| !TITLE_KEYS.contains(name))
        .count();
    lines.push(format!("Other keys in file: {other}"));

    if !parsed.warnings.is_empty() {
        lines.push("Warnings:".to_string());
        lines.extend(parsed.warnings.iter().map(|warning| format!("  {warning}")));
    }

    let mut report = lines.join("\n");
    report.push('\n');
    report
}

/// One key row. The name is turned into a `String` first: `KeyName`'s `Display`
/// ignores the width, so padding has to be applied to the text.
fn row(name: KeyName, state: &str) -> String {
    format!("  {:<18} {state}", name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use citrus_core::keys::{AesKey, KeySet, parse_key_file};

    fn name(text: &str) -> KeyName {
        KeyName::parse(text).expect("valid key name")
    }

    #[test]
    fn report_has_the_documented_layout() {
        let mut keys = KeySet::new();
        keys.insert(name("slot0x3DKeyX"), AesKey::from_bytes([0; 16]))
            .unwrap();
        keys.insert(name("slot0x3DKeyY"), AesKey::from_bytes([1; 16]))
            .unwrap();
        keys.insert(name("slot0x04KeyN"), AesKey::from_bytes([2; 16]))
            .unwrap();
        let parsed = ParsedKeyFile {
            keys,
            warnings: parse_key_file("bad line\nslot0x2CKeyX=zz\n").warnings,
        };

        let report = render_status(Path::new("/cfg/keys.txt"), &parsed);

        let expected = "\
Key file: /cfg/keys.txt
Keys for 3DS titles:
  slot0x3DKeyX       present
  common0            missing
  common1            missing
  common2            missing
  common3            missing
  common4            missing
  common5            missing
  slot0x2CKeyX       missing
  slot0x25KeyX       missing
  slot0x18KeyX       missing
  slot0x1BKeyX       missing
  generatorConstant  built in
Other keys in file: 2
Warnings:
  line 1: expected name=value
  line 2: invalid value for slot0x2CKeyX (expected 32 hex digits)
";
        assert_eq!(report, expected);
    }

    #[test]
    fn report_omits_the_warnings_heading_when_there_are_none() {
        let parsed = parse_key_file("");
        let report = render_status(Path::new("keys.txt"), &parsed);
        assert!(report.ends_with("Other keys in file: 0\n"), "{report}");
        assert!(!report.contains("Warnings:"), "{report}");
    }
}
