//! The commands as functions that return their report instead of printing it, shared by the CLI
//! (which prints the report) and the TUI (which shows it).

use std::io::Write;
use std::path::Path;

use anyhow::Result;
use citrus_core::detect::{FileKind, detect};
use citrus_core::io::FileSource;
use citrus_core::output::Cancel;
use citrus_core::project::MANIFEST;

pub use crate::build_cmd::BuildOptions;

/// What a command reports: the text the CLI prints on stdout, the notes it prints on stderr, and
/// the failure it then exits with, if any (problems found by a verification, or a verification
/// cancelled after the file was built).
#[derive(Debug, Default)]
pub struct Outcome {
    pub text: String,
    pub notes: Vec<String>,
    pub failure: Option<anyhow::Error>,
    /// What the title is and where it runs, for front ends (info and verify of a CIA, CCI or NCCH).
    pub summary: Option<crate::front::summary::Summary>,
}

impl Outcome {
    pub fn ok(&self) -> bool {
        self.failure.is_none()
    }
}

/// Runs `f`. Outside a [`crate::notes::capture`] (the CLI) its notes go to stderr as they come;
/// inside one (the TUI) they are collected into the outcome. When `f` fails, collected notes are
/// passed on to the outer capture before the error, so that none is lost.
fn with_notes(f: impl FnOnce() -> Result<(String, Option<anyhow::Error>)>) -> Result<Outcome> {
    if !crate::notes::is_capturing() {
        let (text, failure) = f()?;
        return Ok(Outcome {
            text,
            failure,
            ..Outcome::default()
        });
    }
    let (result, notes) = crate::notes::capture(f);
    match result {
        Ok((text, failure)) => Ok(Outcome {
            text,
            notes,
            failure,
            summary: None,
        }),
        Err(err) => {
            for line in notes {
                crate::notes::note(line);
            }
            Err(err)
        }
    }
}

/// Prints `outcome` as the CLI does (notes to stderr, text to stdout) and returns its failure.
pub fn print(outcome: Outcome) -> Result<()> {
    for line in &outcome.notes {
        eprintln!("{line}");
    }
    std::io::stdout().write_all(outcome.text.as_bytes())?;
    match outcome.failure {
        Some(failure) => Err(failure),
        None => Ok(()),
    }
}

/// `citrustool info <file>`.
pub fn info(file: &Path, keys: Option<&Path>) -> Result<Outcome> {
    let mut summary = None;
    let mut outcome = with_notes(|| {
        let (text, found) = crate::info_cmd::info_parts(file, keys, true)?;
        summary = found;
        Ok((text, None))
    })?;
    outcome.summary = summary;
    Ok(outcome)
}

/// `citrustool verify <file>`.
pub fn verify(file: &Path, keys: Option<&Path>, cancel: &Cancel) -> Result<Outcome> {
    let mut summary = None;
    let mut outcome = with_notes(|| {
        let (text, failure, found) = crate::verify_cmd::verify_parts(file, keys, cancel)?;
        summary = found;
        Ok((text, failure))
    })?;
    outcome.summary = summary;
    Ok(outcome)
}

/// `citrustool extract <file> -o <output>`.
pub fn extract(
    file: &Path,
    output: &Path,
    keys: Option<&Path>,
    force: bool,
    cancel: &Cancel,
) -> Result<Outcome> {
    with_notes(|| {
        Ok((
            crate::extract_cmd::extract_text(file, output, keys, force, cancel)?,
            None,
        ))
    })
}

/// `citrustool build <project> -o <output>`.
pub fn build(
    project: &Path,
    output: &Path,
    keys: Option<&Path>,
    options: BuildOptions,
    cancel: &Cancel,
) -> Result<Outcome> {
    with_notes(|| crate::build_cmd::build_outcome(project, output, keys, options, cancel))
}

/// `citrustool keys status`.
pub fn keys_status(keys: Option<&Path>) -> Result<Outcome> {
    with_notes(|| Ok((crate::keys_cmd::status_text(keys)?, None)))
}

/// What a path is to the front ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// A file CitrusTool recognises.
    File(FileKind),
    /// A folder with a `citrus.toml`.
    Project,
    /// Any other folder.
    Folder,
    /// A file CitrusTool does not recognise.
    Other,
}

/// What `path` is: a project, a folder, a recognised file or another file.
pub fn kind_of(path: &Path) -> Result<Target> {
    if path.is_dir() {
        return Ok(if path.join(MANIFEST).is_file() {
            Target::Project
        } else {
            Target::Folder
        });
    }
    // a FIFO or device is not opened: that can block or have side effects
    let is_file = std::fs::metadata(path)
        .map_err(|err| anyhow::anyhow!("cannot read {}: {err}", path.display()))?
        .is_file();
    if !is_file {
        return Ok(Target::Other);
    }
    let source = FileSource::open(path)
        .map_err(|err| anyhow::anyhow!("cannot open {}: {err}", path.display()))?;
    Ok(detect(&source)?.map_or(Target::Other, Target::File))
}

#[cfg(test)]
mod tests {
    use super::*;
    use citrus_core::keys::{KeyFileFormat, write_key_file};
    use citrus_core::test_support::cia::{CiaSpec, build_cia};
    use citrus_core::test_support::ncch::dummy_keys;

    struct Fixture {
        dir: tempfile::TempDir,
        cia: std::path::PathBuf,
        keys: std::path::PathBuf,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let keys = dummy_keys();
        let cia = dir.path().join("sample.cia");
        std::fs::write(
            &cia,
            build_cia(&CiaSpec::sample_with_romfs(&keys, false), &keys),
        )
        .unwrap();
        let key_file = dir.path().join("keys.txt");
        std::fs::write(&key_file, write_key_file(&keys, KeyFileFormat::Azahar)).unwrap();
        Fixture {
            dir,
            cia,
            keys: key_file,
        }
    }

    #[test]
    fn info_text_is_what_the_cli_prints() {
        let f = fixture();
        let outcome = info(&f.cia, Some(&f.keys)).unwrap();
        assert!(outcome.ok());
        assert!(outcome.text.contains("Title ID"), "{}", outcome.text);
        assert!(
            outcome.text.contains("0004000000ABC000"),
            "{}",
            outcome.text
        );
    }

    #[test]
    fn verify_outcome_reports_findings() {
        let f = fixture();
        let clean = verify(&f.cia, Some(&f.keys), &Cancel::default()).unwrap();
        assert!(clean.ok(), "{}", clean.text);
        let mut bytes = std::fs::read(&f.cia).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 0xFF;
        let broken = f.dir.path().join("broken.cia");
        std::fs::write(&broken, bytes).unwrap();
        let outcome = verify(&broken, Some(&f.keys), &Cancel::default()).unwrap();
        assert!(!outcome.ok());
        assert!(
            outcome
                .failure
                .as_ref()
                .unwrap()
                .to_string()
                .contains("problem")
        );
        assert!(outcome.text.contains("BAD"), "{}", outcome.text);
    }

    #[test]
    fn extract_then_build_round_trip() {
        let f = fixture();
        let project = f.dir.path().join("project");
        let extracted =
            extract(&f.cia, &project, Some(&f.keys), false, &Cancel::default()).unwrap();
        assert!(
            extracted.ok() && extracted.text.contains("extracted"),
            "{}",
            extracted.text
        );
        let out = f.dir.path().join("rebuilt.cia");
        let built = build(
            &project,
            &out,
            Some(&f.keys),
            BuildOptions::default(),
            &Cancel::default(),
        )
        .unwrap();
        assert!(built.ok(), "{}", built.text);
        assert!(
            built.text.contains("identical to the source"),
            "{}",
            built.text
        );
        assert!(std::fs::read(&out).unwrap() == std::fs::read(&f.cia).unwrap());
    }

    #[test]
    fn missing_key_file_is_a_note() {
        let dir = tempfile::tempdir().unwrap();
        let (result, notes) = crate::notes::capture(|| {
            crate::keys_cmd::optional_keys_with_default(
                None,
                Some(dir.path().join("keys.txt")),
                false,
                "fine",
            )
        });
        assert!(result.unwrap().keys.is_empty());
        assert!(
            notes.iter().any(|n| n.contains("no key file at")),
            "{notes:?}"
        );
    }

    #[test]
    fn targets_are_told_apart() {
        let f = fixture();
        assert!(matches!(
            kind_of(&f.cia).unwrap(),
            Target::File(FileKind::Cia)
        ));
        assert!(matches!(kind_of(&f.keys).unwrap(), Target::Other));
        assert!(matches!(kind_of(f.dir.path()).unwrap(), Target::Folder));
        let project = f.dir.path().join("project");
        extract(&f.cia, &project, Some(&f.keys), false, &Cancel::default()).unwrap();
        assert!(matches!(kind_of(&project).unwrap(), Target::Project));
    }

    #[test]
    fn notes_go_live_unless_captured() {
        let note = || {
            crate::notes::note("note: hello");
            Ok((String::new(), None))
        };
        let live = with_notes(note).unwrap();
        assert!(
            live.notes.is_empty(),
            "outside a capture a note goes to stderr at once"
        );
        let (captured, outer) = crate::notes::capture(|| with_notes(note).unwrap());
        assert_eq!(captured.notes, ["note: hello"]);
        assert!(outer.is_empty());
    }
}
