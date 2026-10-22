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

/// Where a mod (a LayeredFS export) goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModTarget {
    /// An empty folder that receives `luma/titles/<TitleID>/`.
    Folder(std::path::PathBuf),
    /// AzaharPlus's user folder; the mod goes to `load/mods/<TitleID>/` inside it.
    Azahar(std::path::PathBuf),
    /// A mounted SD card's root; the mod goes to `luma/titles/<TitleID>/`.
    SdCard(std::path::PathBuf),
    /// A 3DS running an FTP server, as "host:port".
    Ftp(String),
}

/// A destination holds a mod CitrusTool may replace only after the user agreed.
#[derive(Debug, thiserror::Error)]
#[error("{0} (confirm to replace)")]
pub struct NeedsConfirmation(pub String);

/// How long network calls wait for the console.
pub const NET_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// How long to wait for FBI to start downloading a CIA.
pub const FBI_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// What to do after a mod went to `target`.
pub fn mod_next_step(target: &ModTarget) -> &'static str {
    use crate::front::settings::ModDestination;
    crate::front::guide::destination_next_step(match target {
        ModTarget::Azahar(_) => ModDestination::Azahar,
        ModTarget::Folder(_) => ModDestination::Folder,
        ModTarget::SdCard(_) => ModDestination::SdCard,
        ModTarget::Ftp(_) => ModDestination::Ftp,
    })
}

/// `citrustool layeredfs`: puts the changes of `project` where `target` says. A destination that
/// holds a mod this project did not write is replaced only with `replace`; otherwise the error is
/// a [`NeedsConfirmation`].
pub fn layeredfs(
    project: &Path,
    target: &ModTarget,
    replace: bool,
    progress: &crate::deliver::Progress,
    cancel: &Cancel,
) -> Result<Outcome> {
    with_notes(|| {
        Ok((
            layeredfs_text(project, target, replace, progress, cancel)?,
            None,
        ))
    })
}

fn layeredfs_text(
    project: &Path,
    target: &ModTarget,
    replace: bool,
    progress: &crate::deliver::Progress,
    cancel: &Cancel,
) -> Result<String> {
    // a request's progress is reused when the user retries
    progress.clear();
    use crate::deliver::ftp::{Ftp, FtpSink};
    use crate::deliver::mirror::{LocalSink, MirrorError, ModSink, mirror};
    use crate::deliver::record::{ModRecord, RecordState};
    use crate::deliver::size_text;
    use citrus_core::layeredfs::{export_layeredfs, plan_layeredfs};
    use citrus_core::project::LoadedProject;

    let loaded = LoadedProject::load(project, cancel)?;
    crate::build_cmd::note_ignored(&loaded);
    let plan = plan_layeredfs(&loaded)?;
    for line in &plan.not_exported {
        crate::notes::note(format!("not exported: {line}"));
    }
    let manifest = project.join(MANIFEST);
    let next = mod_next_step(target);
    if let ModTarget::Folder(output) = target {
        let summary = export_layeredfs(&loaded, &plan, output, &[&manifest], replace, cancel)?;
        return Ok(format!(
            "exported {} files ({} bytes) to {}\n{next}\n",
            summary.files,
            summary.bytes,
            output.join(&summary.title_dir).display()
        ));
    }
    let staging = tempfile::tempdir()?;
    let out = staging.path().join("out");
    let summary = export_layeredfs(&loaded, &plan, &out, &[&manifest], false, cancel)?;
    let staged = out.join(&summary.title_dir);
    let absolute = std::path::absolute(project).unwrap_or_else(|_| project.to_path_buf());
    let who = ModRecord {
        version: 1,
        project: absolute.display().to_string(),
        title: crate::front::requests::project_folder_name(&crate::front::listing::project_title(
            project,
        )),
        title_id: format!("{:016X}", plan.title_id),
        state: RecordState::Complete,
        files: Vec::new(),
    };
    let (mut sink, place): (Box<dyn ModSink>, String) = match target {
        ModTarget::Azahar(user) => (
            Box::new(LocalSink::new(&user.join("load/mods"), plan.title_id)),
            format!("AzaharPlus ({})", user.display()),
        ),
        ModTarget::SdCard(card) => (
            Box::new(LocalSink::new(&card.join("luma/titles"), plan.title_id)),
            format!("the SD card at {}", card.display()),
        ),
        ModTarget::Ftp(addr) => {
            let ftp = Ftp::connect(addr, NET_TIMEOUT)?;
            (
                Box::new(FtpSink::new(ftp, "/luma/titles", plan.title_id)),
                format!("the 3DS at {addr}"),
            )
        }
        ModTarget::Folder(_) => unreachable!("handled above"),
    };
    let done = match mirror(&staged, sink.as_mut(), &who, replace, progress, cancel) {
        Ok(done) => done,
        Err(MirrorError::NeedsConfirmation(text)) => return Err(NeedsConfirmation(text).into()),
        Err(err @ (MirrorError::Cancelled | MirrorError::Io(_))) => {
            let Some((done, total)) = progress.files() else {
                return Err(match err {
                    MirrorError::Io(text) => anyhow::anyhow!("{text}"),
                    _ => citrus_core::build::BuildError::Cancelled.into(),
                });
            };
            // the folder on the device is half old, half new: say so rather than "cancelled"
            anyhow::bail!(
                "{err}: {done} of {total} files reached {place}; the mod folder there is \
                 incomplete until the next send finishes it"
            );
        }
    };
    Ok(format!(
        "sent {} ({}) to {place}, {} unchanged, {} removed\n{next}\n",
        crate::deliver::files_text(done.uploaded),
        size_text(done.bytes),
        done.kept,
        done.deleted
    ))
}

/// How a CIA goes to the console.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendHow {
    /// Copy it into `folder` on the SD card over FTP ("host:port").
    Ftp { addr: String, folder: String },
    /// Install it with FBI's network install on `console` ("host" or "host:port").
    Fbi { console: String },
}

/// `citrustool send`: sends the CIA `cia` to the console.
pub fn send_cia(
    cia: &Path,
    how: &SendHow,
    progress: &crate::deliver::Progress,
    cancel: &Cancel,
) -> Result<Outcome> {
    with_notes(|| Ok((send_text(cia, how, progress, cancel)?, None)))
}

fn send_text(
    cia: &Path,
    how: &SendHow,
    progress: &crate::deliver::Progress,
    cancel: &Cancel,
) -> Result<String> {
    use crate::deliver::fbi::{FbiError, fbi_install};
    use crate::deliver::ftp::Ftp;
    use crate::deliver::mirror::PART;

    if kind_of(cia)? != Target::File(FileKind::Cia) {
        anyhow::bail!("{} is not a CIA", cia.display());
    }
    let name = cia
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "title.cia".to_string());
    match how {
        SendHow::Ftp { addr, folder } => {
            let folder = format!("/{}", folder.trim_matches('/'));
            let mut ftp = Ftp::connect(addr, NET_TIMEOUT)?;
            ftp.mkdir_all(&folder)?;
            let target = format!("{}/{name}", folder.trim_end_matches('/'));
            let part = format!("{target}{PART}");
            let mut file = std::fs::File::open(cia)
                .map_err(|err| anyhow::anyhow!("cannot open {}: {err}", cia.display()))?;
            match ftp.put_from(&part, &mut file, progress, cancel) {
                Ok(_) if !cancel.is_cancelled() => {}
                Ok(_) | Err(crate::deliver::ftp::FtpError::Cancelled) => {
                    // the data connection is gone mid-file; a fresh session removes the rest
                    drop(ftp);
                    if let Ok(mut again) = Ftp::connect(addr, NET_TIMEOUT) {
                        let _ = again.delete(&part);
                    }
                    return Err(citrus_core::build::BuildError::Cancelled.into());
                }
                Err(err) => return Err(err.into()),
            }
            ftp.delete(&target)?;
            ftp.rename(&part, &target)?;
            let _ = ftp.quit();
            let shown = folder.trim_matches('/');
            Ok(format!(
                "sent {name} to {addr}{target}\nInstall it with FBI: SD > {shown} > {name}.\n"
            ))
        }
        SendHow::Fbi { console } => {
            match fbi_install(cia, console, FBI_TIMEOUT, progress, cancel) {
                Ok(()) => Ok(format!(
                    "installed {name} with FBI\nStart it from the HOME Menu.\n"
                )),
                Err(FbiError::Cancelled) => Err(citrus_core::build::BuildError::Cancelled.into()),
                Err(err) => Err(err.into()),
            }
        }
    }
}

/// The step after an ELF export.
pub const GHIDRA_NEXT_STEP: &str =
    "Import it in Ghidra: File > Import File…, then let it analyse the program.";

/// `citrustool export-elf <input> -o <output>`: the code of a project, a CXI or a CIA as an ARM
/// ELF for Ghidra; `keys` is the key file for encrypted titles.
pub fn export_elf(
    input: &Path,
    output: &Path,
    keys: Option<&Path>,
    replace: bool,
    cancel: &Cancel,
) -> Result<Outcome> {
    with_notes(|| {
        let text = crate::export_elf_cmd::export_elf_text(input, output, keys, replace, cancel)?;
        Ok((format!("{text}{GHIDRA_NEXT_STEP}\n"), None))
    })
}

/// `citrustool new <elf> -o <output>`: a CXI project from a homebrew ELF.
pub fn new_project(
    elf: &Path,
    output: &Path,
    options: crate::new_cmd::NewOptions,
    cancel: &Cancel,
) -> Result<Outcome> {
    with_notes(|| {
        Ok((
            crate::new_cmd::new_text(elf, output, &options, cancel)?,
            None,
        ))
    })
}

/// `citrustool decompress <input> -o <output>`.
pub fn decompress(input: &Path, output: &Path, replace: bool) -> Result<Outcome> {
    with_notes(|| {
        Ok((
            crate::decompress_cmd::decompress_text(input, output, replace)?,
            None,
        ))
    })
}

/// `citrustool keys export <output>`: never a key value, only the count and the format.
pub fn keys_export(
    output: &Path,
    format: crate::keys_cmd::ExportFormat,
    keys: Option<&Path>,
    replace: bool,
) -> Result<Outcome> {
    with_notes(|| {
        let mut text = Vec::new();
        let result = crate::keys_cmd::export_into(&mut text, output, format, keys, replace);
        let text = String::from_utf8_lossy(&text).into_owned();
        match result {
            Ok(()) => Ok((text, None)),
            // the key file's warnings belong in front of the reason it was not exported
            Err(err) if !text.is_empty() => Err(anyhow::anyhow!("{text}{err:#}")),
            Err(err) => Err(err),
        }
    })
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

    /// The ELF the `new` CLI tests use: text 0x100000, rodata 0x102000, data 0x103000.
    fn sample_elf() -> Vec<u8> {
        use citrus_core::formats::elf::build_arm_elf;
        use citrus_core::formats::exheader::ExHeader;
        use citrus_core::test_support::ncch::build_exheader;
        let mut bytes = build_exheader("citrus", false, 1);
        for (at, value) in [
            (0x10, 0x100000u32),
            (0x14, 2),
            (0x18, 0x1800),
            (0x20, 0x102000),
            (0x24, 1),
            (0x28, 0x800),
            (0x30, 0x103000),
            (0x34, 1),
            (0x38, 0x10),
            (0x3C, 0x20),
        ] {
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        let code: Vec<u8> = (0..0x4000u32).map(|i| (i % 251) as u8).collect();
        build_arm_elf(&code, &ExHeader::parse(&bytes).unwrap()).unwrap()
    }

    #[test]
    fn new_project_writes_a_project() {
        let dir = tempfile::tempdir().unwrap();
        let elf = dir.path().join("hello.elf");
        std::fs::write(&elf, sample_elf()).unwrap();
        let out = dir.path().join("hello");
        let outcome = new_project(
            &elf,
            &out,
            crate::new_cmd::NewOptions::default(),
            &Cancel::default(),
        )
        .unwrap();
        assert!(outcome.text.starts_with("Created "), "{}", outcome.text);
        assert!(out.join(citrus_core::project::MANIFEST).is_file());
    }

    #[test]
    fn decompress_writes_plain_code() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("code.lz");
        std::fs::write(&input, citrus_core::test_support::BLZ_VECTOR).unwrap();
        let out = dir.path().join("code.bin");
        let outcome = decompress(&input, &out, false).unwrap();
        assert!(outcome.text.starts_with("decompressed"), "{}", outcome.text);
        assert_eq!(
            std::fs::read(&out).unwrap(),
            [b"XY".as_slice(), &b"ABC".repeat(7)].concat()
        );
        assert!(decompress(&input, &out, false).is_err());
    }

    /// A CIA whose code fills its ExHeader code set (0x10 text, 2 rodata and 1 data pages), so
    /// its code exports.
    fn full_code_cia(dir: &Path) -> std::path::PathBuf {
        use citrus_core::test_support::ncch::{NcchSpec, build_ncch_spec};
        let keys = dummy_keys();
        let mut cxi = NcchSpec::sample_cxi_with_romfs(false);
        cxi.exefs_files[0].1 = (0..0x13000u32).map(|i| (i * 7) as u8).collect();
        let mut spec = CiaSpec::sample_with_romfs(&keys, false);
        spec.contents[0].data = build_ncch_spec(&cxi, &keys);
        let cia = dir.join("full.cia");
        std::fs::write(&cia, build_cia(&spec, &keys)).unwrap();
        cia
    }

    #[test]
    fn export_elf_takes_a_cia() {
        let f = fixture();
        let cia = full_code_cia(f.dir.path());
        let out = f.dir.path().join("sample.elf");
        let outcome = export_elf(&cia, &out, Some(&f.keys), false, &Cancel::default()).unwrap();
        assert!(
            outcome.text.contains("Import it in Ghidra"),
            "{}",
            outcome.text
        );
        assert!(std::fs::read(&out).unwrap().starts_with(b"\x7fELF"));
    }

    #[test]
    fn export_elf_of_an_encrypted_cia_without_keys_fails_and_leaves_nothing() {
        let f = fixture();
        let empty = f.dir.path().join("empty-keys.txt");
        std::fs::write(&empty, "").unwrap();
        let cia = full_code_cia(f.dir.path());
        let out = f.dir.path().join("sample.elf");
        let err = export_elf(&cia, &out, Some(&empty), false, &Cancel::default()).unwrap_err();
        assert!(format!("{err:#}").contains("key"), "{err:#}");
        assert!(!out.exists());
    }

    #[test]
    fn keys_export_never_prints_a_key_and_refuses_its_source() {
        let f = fixture();
        let out = f.dir.path().join("exported.txt");
        let outcome = keys_export(
            &out,
            crate::keys_cmd::ExportFormat::Legacy,
            Some(&f.keys),
            false,
        )
        .unwrap();
        assert!(outcome.text.starts_with("Wrote "), "{}", outcome.text);
        let hex_run = outcome
            .text
            .split(|c: char| !c.is_ascii_hexdigit())
            .any(|run| run.len() >= 32);
        assert!(!hex_run, "a key value reached the text");
        let before = std::fs::read(&f.keys).unwrap();
        assert!(
            keys_export(
                &f.keys,
                crate::keys_cmd::ExportFormat::Azahar,
                Some(&f.keys),
                true
            )
            .is_err()
        );
        assert_eq!(std::fs::read(&f.keys).unwrap(), before);
    }
}
