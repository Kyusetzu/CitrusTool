use std::fmt;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use citrus_core::keys::{
    ConsoleDump, DERIVED_KEYS, KeyFileError, KeyFileFormat, KeyFileWarning, KeyName, KeySet,
    MAX_SEEDDB_SIZE, ParsedKeyFile, SEEDDB_FILE_NAME, TITLE_KEYS, default_key_file, derive_keys,
    load_key_file, parse_seeddb, write_key_file,
};
use citrus_core::output::{WriteOptions, write_file_atomic};
use clap::ValueEnum;

/// The key file format `citrustool keys export` writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ExportFormat {
    /// Azahar's `keys.txt`, with the `:AES` section
    Azahar,
    /// Citra's `aes_keys.txt`, without sections
    Legacy,
}

impl ExportFormat {
    /// The name the format has on the command line.
    fn name(self) -> &'static str {
        match self {
            ExportFormat::Azahar => "azahar",
            ExportFormat::Legacy => "legacy",
        }
    }
}

impl fmt::Display for ExportFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl From<ExportFormat> for KeyFileFormat {
    fn from(format: ExportFormat) -> KeyFileFormat {
        match format {
            ExportFormat::Azahar => KeyFileFormat::Azahar,
            ExportFormat::Legacy => KeyFileFormat::Legacy,
        }
    }
}

/// `citrustool keys status`: reports which keys for 3DS titles a key file has.
///
/// Prints key names and states only, never key values. Without `keys`, the
/// default key file in the config directory is read.
pub fn run_status(keys: Option<&Path>) -> Result<()> {
    crate::ops::print(crate::ops::keys_status(keys)?)
}

/// The report `citrustool keys status` prints.
pub(crate) fn status_text(keys: Option<&Path>) -> Result<String> {
    let path = resolve_key_file(keys)?;
    let parsed = load_keys_with_seeds(&path)?;
    Ok(render_status(&path, &parsed))
}

/// `citrustool keys import`: copies the keys of `file` (an Azahar `keys.txt` or
/// a legacy Citra `aes_keys.txt`) into the default key file, in Azahar format.
///
/// `file` is only read. Its warnings are shown, but never any key value.
pub fn run_import(file: &Path, force: bool) -> Result<()> {
    // `keys import` has no `--keys` flag: it always writes the default key file.
    let target = default_key_file().ok_or_else(|| no_config_dir(false))?;
    let (warnings, count) = import_into(file, &target, force)?;
    let mut stdout = crate::stdout();
    stdout.write_all(warnings.as_bytes())?;
    writeln!(stdout, "Imported {count} keys into {}", target.display())?;
    Ok(())
}

/// Imports the keys of `file` into the key file `target`: the warnings about `file` and how many
/// keys were written. An existing `target` is replaced only with `force`.
pub(crate) fn import_into(file: &Path, target: &Path, force: bool) -> Result<(String, usize)> {
    let parsed = load_key_file(file)?;
    let mut warnings = Vec::new();
    show_warnings_and_require_keys(&mut warnings, file, &parsed)?;
    let text = write_key_file(&parsed.keys, KeyFileFormat::Azahar);
    write_file_atomic(
        target,
        &[file],
        WriteOptions {
            force,
            private: true,
        },
        |w| w.write_all(text.as_bytes()),
    )?;
    Ok((
        String::from_utf8_lossy(&warnings).into_owned(),
        parsed.keys.len(),
    ))
}

/// `citrustool keys export`: writes the keys of `keys` (default: the key file in
/// the config directory) to `output` in the chosen format.
///
/// The key file is only read, and `output` is never allowed to be that file. Its
/// warnings are shown, but never any key value.
pub fn run_export(
    output: &Path,
    format: ExportFormat,
    keys: Option<&Path>,
    force: bool,
) -> Result<()> {
    export_into(&mut crate::stdout(), output, format, keys, force)
}

/// Exports like [`run_export`], writing the key file's warnings, the count and the format (never
/// a key) to `stdout`; the warnings come first, also when the export then fails.
pub(crate) fn export_into(
    stdout: &mut impl Write,
    output: &Path,
    format: ExportFormat,
    keys: Option<&Path>,
    force: bool,
) -> Result<()> {
    let key_file = resolve_key_file(keys)?;
    let parsed = load_own_key_file(&key_file)?;
    show_warnings_and_require_keys(stdout, &key_file, &parsed)?;
    let text = write_key_file(&parsed.keys, format.into());
    write_file_atomic(
        output,
        &[&key_file],
        WriteOptions {
            force,
            private: true,
        },
        |w| w.write_all(text.as_bytes()),
    )?;
    writeln!(
        stdout,
        "Wrote {} keys to {} ({format} format)",
        parsed.keys.len(),
        output.display()
    )?;
    if format == ExportFormat::Azahar {
        writeln!(stdout, "{AZAHAR_EXPORT_NOTICE}")?;
    }
    Ok(())
}

/// Shown after an Azahar export: such a file replaces AzaharPlus's built-in keys completely.
const AZAHAR_EXPORT_NOTICE: &str = "note: AzaharPlus replaces all of its built-in keys with this file; leave its sysdata alone unless you need these keys";

/// `citrustool keys derive`: derives the keys from the console dump in `dump_dir` and writes
/// them to the default key file, in Azahar format, and copies the dump's `seeddb.bin` next to it.
///
/// The dump files are only read and are protected as inputs. Prints key names, never values.
pub fn run_derive(dump_dir: &Path, force: bool) -> Result<()> {
    // `keys derive` has no `--keys` flag: it always writes the default key file.
    let target = default_key_file().ok_or_else(|| no_config_dir(false))?;
    let count = derive_into(dump_dir, &target, force)?;
    let mut stdout = crate::stdout();
    writeln!(stdout, "Derived {count} keys into {}:", target.display())?;
    for name in DERIVED_KEYS {
        writeln!(stdout, "  {name}")?;
    }
    // as the GUI does: the dump's seeds go next to the key file
    use crate::front::setup::{SeedDb, install_seeddb};
    match install_seeddb(dump_dir, &target, force) {
        Ok(SeedDb::Copied) => writeln!(stdout, "Copied seeddb.bin next to it.")?,
        Ok(SeedDb::Kept) => writeln!(stdout, "Kept the seeddb.bin that was already there.")?,
        Ok(SeedDb::NotInDump) => writeln!(
            stdout,
            "The dump has no seeddb.bin (only needed for seed-encrypted titles)."
        )?,
        Err(err) => crate::notes::note(format!("note: could not copy seeddb.bin: {err:#}")),
    }
    Ok(())
}

/// Derives the keys of the console dump in `dump_dir` into the key file `target`; how many keys
/// were written. An existing `target` is replaced only with `force`.
pub(crate) fn derive_into(dump_dir: &Path, target: &Path, force: bool) -> Result<usize> {
    let dump = ConsoleDump::load(dump_dir)?;
    let keys = derive_keys(&dump)?;
    let text = write_key_file(&keys, KeyFileFormat::Azahar);
    let inputs: Vec<&Path> = dump.input_paths().iter().map(PathBuf::as_path).collect();
    write_file_atomic(
        target,
        &inputs,
        WriteOptions {
            force,
            private: true,
        },
        |w| w.write_all(text.as_bytes()),
    )?;
    Ok(keys.len())
}

/// The key file to use: `keys` if given, otherwise the default one.
pub(crate) fn resolve_key_file(keys: Option<&Path>) -> Result<PathBuf> {
    match keys {
        Some(path) => Ok(path.to_path_buf()),
        None => default_key_file().ok_or_else(|| no_config_dir(true)),
    }
}

/// The keys of a command that can also work without them, and the key file they came from.
#[derive(Debug)]
pub struct OptionalKeys {
    pub keys: KeySet,
    pub file: Option<PathBuf>,
}

/// Loads the keys for a command that needs them only for some inputs (`needed` false) or always.
/// `--keys` must load. Without it, when no keys are needed, a missing config directory and a
/// missing or unusable default key file give an empty set and a note on stderr ending in
/// `without`, which says what that means for the command.
pub(crate) fn optional_keys(
    explicit: Option<&Path>,
    needed: bool,
    without: &str,
) -> Result<OptionalKeys> {
    optional_keys_with_default(explicit, default_key_file(), needed, without)
}

/// [`optional_keys`] with the default key file given; its notes go to [`crate::notes`].
pub(crate) fn optional_keys_with_default(
    explicit: Option<&Path>,
    default: Option<PathBuf>,
    needed: bool,
    without: &str,
) -> Result<OptionalKeys> {
    let mut written = Vec::new();
    let result = optional_keys_from(explicit, default, needed, without, &mut written);
    for line in String::from_utf8_lossy(&written).lines() {
        crate::notes::note(line);
    }
    result
}

fn optional_keys_from(
    explicit: Option<&Path>,
    default: Option<PathBuf>,
    needed: bool,
    without: &str,
    err: &mut impl Write,
) -> Result<OptionalKeys> {
    let none = || OptionalKeys {
        keys: KeySet::new(),
        file: None,
    };
    let path = match (explicit, default) {
        (Some(path), _) => path.to_path_buf(),
        (None, Some(path)) => path,
        (None, None) if needed => return Err(no_config_dir(true)),
        (None, None) => {
            writeln!(
                err,
                "note: cannot determine the config directory; {without}"
            )?;
            return Ok(none());
        }
    };
    match load_keys_with_seeds(&path) {
        Ok(parsed) => {
            err.write_all(render_warnings(&parsed.warnings).as_bytes())?;
            Ok(OptionalKeys {
                keys: parsed.keys,
                file: Some(path),
            })
        }
        Err(_) if explicit.is_none() && !needed && !path.exists() => {
            writeln!(err, "note: no key file at {}; {without}", path.display())?;
            Ok(none())
        }
        Err(error) if explicit.is_none() && !needed => {
            writeln!(
                err,
                "note: cannot use the key file at {}: {error}; {without}",
                path.display()
            )?;
            Ok(none())
        }
        Err(error) => Err(error),
    }
}

/// The error for a platform without a config directory. `offer_keys_flag` says
/// whether the command has a `--keys` flag to point at.
fn no_config_dir(offer_keys_flag: bool) -> anyhow::Error {
    let advice = if offer_keys_flag {
        "use --keys or set CITRUSTOOL_CONFIG_DIR"
    } else {
        "set CITRUSTOOL_CONFIG_DIR"
    };
    anyhow!("cannot determine the config directory; {advice}")
}

/// Shows the warnings from reading the key file `source` and fails if it holds
/// no usable key, so that nothing is written from it.
fn show_warnings_and_require_keys(
    out: &mut impl Write,
    source: &Path,
    parsed: &ParsedKeyFile,
) -> Result<()> {
    out.write_all(render_warnings(&parsed.warnings).as_bytes())?;
    if parsed.keys.is_empty() {
        bail!("no keys found in {}", source.display());
    }
    Ok(())
}

/// Loads CitrusTool's own key file, pointing at `keys derive` and `keys import` when it is
/// missing.
pub(crate) fn load_own_key_file(path: &Path) -> Result<ParsedKeyFile> {
    match load_key_file(path) {
        Ok(parsed) => Ok(parsed),
        Err(KeyFileError::Io { source, .. }) if source.kind() == ErrorKind::NotFound => bail!(
            "no key file at {}; run `citrustool keys derive <dump-dir>` or `citrustool keys import <file>` first",
            path.display()
        ),
        Err(err) => Err(err.into()),
    }
}

/// [`load_own_key_file`] plus the seeds of `seeddb.bin` beside the key file, for the commands that
/// read titles. A missing `seeddb.bin` is fine, an unusable one is a note on stderr. `keys export`
/// does not use this: seeds never go into a written key file.
pub(crate) fn load_keys_with_seeds(path: &Path) -> Result<ParsedKeyFile> {
    let mut parsed = load_own_key_file(path)?;
    if let Err(reason) = add_seeds(&mut parsed.keys, &path.with_file_name(SEEDDB_FILE_NAME)) {
        crate::notes::note(format!("note: {SEEDDB_FILE_NAME} cannot be used: {reason}"));
    }
    Ok(parsed)
}

/// Adds the seeds of the `seeddb.bin` at `path`, if there is one. On an error nothing is added.
/// Errors never contain seed values.
fn add_seeds(keys: &mut KeySet, path: &Path) -> std::result::Result<(), String> {
    // checked before opening: opening a FIFO would already block
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err.to_string()),
    };
    if !metadata.is_file() {
        return Err("not a regular file".to_string());
    }
    let too_large = || format!("larger than {MAX_SEEDDB_SIZE} bytes");
    if metadata.len() > MAX_SEEDDB_SIZE {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_SEEDDB_SIZE + 1).read_to_end(&mut bytes))
        .map_err(|err| err.to_string())?;
    if bytes.len() as u64 > MAX_SEEDDB_SIZE {
        return Err(too_large());
    }
    let seeds = parse_seeddb(&bytes).map_err(|err| err.to_string())?;
    let mut with_seeds = keys.clone();
    for (title_id, seed) in seeds {
        with_seeds
            .insert(KeyName::Seed { title_id }, seed)
            .map_err(|err| err.to_string())?;
    }
    *keys = with_seeds;
    Ok(())
}

/// The warnings block of a report: a heading and one indented line per warning,
/// or nothing when there are no warnings. Warnings never contain key values.
pub(crate) fn render_warnings(warnings: &[KeyFileWarning]) -> String {
    if warnings.is_empty() {
        return String::new();
    }
    let lines: String = warnings
        .iter()
        .map(|warning| format!("  {warning}\n"))
        .collect();
    format!("Warnings:\n{lines}")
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
    // never built in; only system titles with fixed-key crypto need it
    lines.push(row(
        KeyName::FixedSystem,
        if parsed.keys.contains(KeyName::FixedSystem) {
            "present"
        } else {
            "missing (system titles only)"
        },
    ));

    let other = parsed
        .keys
        .iter()
        .filter(|(name, _)| {
            !TITLE_KEYS.contains(name)
                && !matches!(name, KeyName::Seed { .. } | KeyName::FixedSystem)
        })
        .count();
    lines.push(format!("Other keys in file: {other}"));
    let seeds = parsed.keys.seed_count();
    if seeds > 0 {
        lines.push(format!("Seeds: {seeds} (from {SEEDDB_FILE_NAME})"));
    }

    let mut report = lines.join("\n");
    report.push('\n');
    report.push_str(&render_warnings(&parsed.warnings));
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

    fn optional(
        explicit: Option<&Path>,
        default: Option<PathBuf>,
        needed: bool,
    ) -> (Result<OptionalKeys>, String) {
        let mut err = Vec::new();
        let result =
            optional_keys_from(explicit, default, needed, "going on without keys", &mut err);
        (result, String::from_utf8(err).unwrap())
    }

    #[test]
    fn no_config_dir_gives_no_keys_when_none_are_needed() {
        let (result, note) = optional(None, None, false);
        let keys = result.unwrap();
        assert!(keys.keys.is_empty() && keys.file.is_none());
        assert!(note.contains("going on without keys"), "{note}");
        let (result, _) = optional(None, None, true);
        assert!(result.unwrap_err().to_string().contains("config directory"));
    }

    #[test]
    fn unreadable_default_key_file_is_a_note_when_no_keys_are_needed() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("keys.txt");
        std::fs::create_dir(&file).unwrap();
        let (result, note) = optional(None, Some(file.clone()), false);
        assert!(result.unwrap().file.is_none());
        assert!(note.contains("cannot use the key file"), "{note}");
        assert!(optional(None, Some(file.clone()), true).0.is_err());
        assert!(optional(Some(&file), None, false).0.is_err());
    }

    #[test]
    fn missing_default_key_file_is_a_note() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("keys.txt");
        let (result, note) = optional(None, Some(file.clone()), false);
        assert!(result.unwrap().file.is_none());
        assert!(note.contains("no key file at"), "{note}");
        let (result, _) = optional(None, Some(file), true);
        assert!(result.unwrap_err().to_string().contains("no key file at"));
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
  ncchFixedSystemKey missing (system titles only)
Other keys in file: 2
Warnings:
  line 1: expected name=value
  line 2: invalid value for slot0x2CKeyX (expected 32 hex digits)
";
        assert_eq!(report, expected);
    }

    #[test]
    fn export_format_names_match_the_command_line_values() {
        for format in ExportFormat::value_variants() {
            let value = format.to_possible_value().expect("variant is not skipped");
            assert_eq!(format.to_string(), value.get_name());
        }
    }

    #[test]
    fn export_formats_map_to_the_matching_key_file_formats() {
        assert_eq!(
            KeyFileFormat::from(ExportFormat::Azahar),
            KeyFileFormat::Azahar
        );
        assert_eq!(
            KeyFileFormat::from(ExportFormat::Legacy),
            KeyFileFormat::Legacy
        );
    }

    #[test]
    fn missing_config_dir_error_only_offers_flags_the_command_has() {
        assert_eq!(
            no_config_dir(true).to_string(),
            "cannot determine the config directory; use --keys or set CITRUSTOOL_CONFIG_DIR"
        );
        // `keys import` has no `--keys` flag.
        assert_eq!(
            no_config_dir(false).to_string(),
            "cannot determine the config directory; set CITRUSTOOL_CONFIG_DIR"
        );
    }

    #[test]
    fn warnings_block_is_empty_without_warnings() {
        assert_eq!(render_warnings(&[]), "");
    }

    #[test]
    fn report_omits_the_warnings_heading_when_there_are_none() {
        let parsed = parse_key_file("");
        let report = render_status(Path::new("keys.txt"), &parsed);
        assert!(report.ends_with("Other keys in file: 0\n"), "{report}");
        assert!(!report.contains("Warnings:"), "{report}");
    }
}
