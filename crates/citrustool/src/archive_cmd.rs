//! `citrustool archive`: list, extract, replace and build the files inside a GARC archive.
//!
//! The archive is a path inside a project (`--project <dir>`, the path relative to it: the
//! project's rules apply, the original is kept once and the kind cache stays right) or a loose
//! file. A loose file is only ever read in place; `replace` and `build` write a new file with
//! `-o <file>`, or the file itself with `--in-place`, so nothing is overwritten by surprise.
//!
//! `list` and `extract` read a loose file in place and make nothing beside it. For `replace` and
//! `build`, a loose file is worked on as a one-file project in a hidden folder beside the file (or beside
//! the `-o` file), so a large archive is linked, not copied, and the result is published by a
//! link or a rename. No original is kept there (the user's file is the original), the system's
//! temp folder is never used, and a folder that is not writable is refused. The folder is
//! removed when the command ends.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use citrus_core::output::Cancel;
use citrustool_archive::members::{self, Keep, MAX_MEMBER};
use citrustool_archive::read_sub;
use citrustool_archive::wrap::{self, Wrap};

use crate::front::archive_folder::{
    FolderImport, entry_names, file_to_folder, from_folder_keeping, to_folder,
};
use crate::front::archives::{archive_kinds, file_kinds};
use crate::front::kinds::{Category, count_empty};
use crate::front::text::count;

/// The name a loose file has inside its stand-in project.
const STAGED: &str = "archive.garc";

/// The archive to work on: a project's file, or a loose file staged as a one-file project.
pub struct Target {
    root: PathBuf,
    path: String,
    /// The loose file (canonical), as the user named it for messages.
    loose: Option<(PathBuf, String)>,
    _stage: Option<tempfile::TempDir>,
}

/// A folder name for `path`'s parent, `.` when it has none.
fn parent_of(path: &Path) -> PathBuf {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

impl Target {
    /// `output` is the file `replace` or `build` will write, if any: the stand-in goes beside it.
    pub fn open(file: &Path, project: Option<&Path>, output: Option<&Path>) -> Result<Target> {
        if let Some(root) = project {
            let path = file
                .to_str()
                .with_context(|| format!("{} is not valid text", file.display()))?;
            if path.is_empty() {
                bail!("{path} is no path inside the project");
            }
            // the rule every write through an archive's members follows, checked before any work
            members::inside(root, path)?;
            return Ok(Target {
                root: root.to_path_buf(),
                path: path.to_string(),
                loose: None,
                _stage: None,
            });
        }
        let shown = file.display().to_string();
        let real = std::fs::canonicalize(file).with_context(|| shown.clone())?;
        let beside = parent_of(output.unwrap_or(&real));
        // never the system's temp folder (often in memory, too small for a 1 GB archive)
        let stage = tempfile::Builder::new()
            .prefix(".citrustool-")
            .tempdir_in(&beside)
            .map_err(|e| {
                let hint = if output.is_some() {
                    "choose -o in a writable folder"
                } else {
                    "copy it to a writable folder, or use -o in one"
                };
                anyhow::anyhow!(
                    "{} is not writable ({e}): a loose archive is worked on beside {}; {hint}",
                    beside.display(),
                    if output.is_some() {
                        "the -o file"
                    } else {
                        "it"
                    },
                )
            })?;
        let staged = stage.path().join(STAGED);
        // a link costs nothing; a copy where the folders are on other file systems
        std::fs::hard_link(&real, &staged)
            .or_else(|_| std::fs::copy(&real, &staged).map(drop))
            .with_context(|| shown.clone())?;
        Ok(Target {
            root: stage.path().to_path_buf(),
            path: STAGED.to_string(),
            loose: Some((real, shown)),
            _stage: Some(stage),
        })
    }

    /// The archive to read only (`list`, `extract`). A loose file is not staged: it is read where
    /// it is, its links followed as for a staged one, and nothing is made beside it, so a folder
    /// that is not writable works. A project's file is checked as [`Target::open`] checks it.
    pub fn read(file: &Path, project: Option<&Path>) -> Result<Target> {
        if project.is_some() {
            return Target::open(file, project, None);
        }
        let shown = file.display().to_string();
        let real = std::fs::canonicalize(file).with_context(|| shown.clone())?;
        if !real.is_file() {
            bail!("{shown} is no file");
        }
        Ok(Target {
            root: parent_of(&real),
            path: real
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
            loose: Some((real, shown)),
            _stage: None,
        })
    }

    /// The loose file itself when it is read in place (not staged).
    fn in_place(&self) -> Option<&Path> {
        match (&self.loose, &self._stage) {
            (Some((real, _)), None) => Some(real),
            _ => None,
        }
    }

    /// The error with the stand-in's name (or the canonical name of a file read in place)
    /// turned back into the user's file.
    fn explain(&self, err: anyhow::Error) -> anyhow::Error {
        let Some((real, shown)) = &self.loose else {
            return err;
        };
        if self.in_place().is_some() {
            let real = real.display().to_string();
            return anyhow::anyhow!("{}", format!("{err:#}").replace(&real, shown));
        }
        if crate::is_cancelled(&err) {
            return err;
        }
        let staged = self.root.join(STAGED).display().to_string();
        anyhow::anyhow!("{}", format!("{err:#}").replace(&staged, shown))
    }

    /// Where a change goes: none for a project (its file is changed), the chosen file for a
    /// loose one. Refused before any work when the choice is missing or wrong.
    fn destination(&self, output: Option<&Path>, in_place: bool) -> Result<Option<PathBuf>> {
        match (&self.loose, output, in_place) {
            (None, None, false) => Ok(None),
            (None, _, _) => bail!(
                "-o and --in-place are for a loose file; a project's file is changed in the project"
            ),
            (Some(_), Some(_), true) => bail!("-o and --in-place exclude each other"),
            (Some((file, _)), None, true) => Ok(Some(file.clone())),
            (Some(_), Some(out), false) => {
                if std::fs::symlink_metadata(out).is_ok() {
                    bail!("{} exists already: choose a new file", out.display());
                }
                Ok(Some(out.to_path_buf()))
            }
            (Some(_), None, false) => bail!(
                "a loose file is not changed unless you say where: -o <file> writes a new file, --in-place changes it"
            ),
        }
    }

    /// Puts the result where `destination` chose. `changed` false means the stand-in is still
    /// a link to the original, so a new file gets a copy of it.
    fn finish(&self, destination: Option<PathBuf>, changed: bool) -> Result<()> {
        let (Some(to), Some((file, _))) = (destination, &self.loose) else {
            return Ok(());
        };
        let from = self.root.join(&self.path);
        if &to == file {
            if !changed {
                return Ok(());
            }
            std::fs::File::open(&from)?.sync_all()?;
            if let Ok(meta) = std::fs::metadata(&to) {
                let _ = std::fs::set_permissions(&from, meta.permissions());
            }
            return std::fs::rename(&from, &to).with_context(|| to.display().to_string());
        }
        // never replaces a file that appeared meanwhile: a link cannot take an existing name
        if std::fs::symlink_metadata(&to).is_ok() {
            bail!("{} exists already: choose a new file", to.display());
        }
        if changed {
            match std::fs::hard_link(&from, &to) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    bail!("{} exists already: choose a new file", to.display())
                }
                // another file system, or one without links: a copy then
                Err(_) => {}
            }
        }
        let name = to
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let temp = to.with_file_name(format!(".{name}.citrustool-tmp"));
        match std::fs::remove_file(&temp) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        let copied = (|| -> Result<()> {
            let mut src = std::fs::File::open(&from)?;
            let mut dst = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)?;
            io::copy(&mut src, &mut dst)?;
            dst.sync_all()?;
            std::fs::hard_link(&temp, &to).with_context(|| to.display().to_string())?;
            Ok(())
        })();
        let _ = std::fs::remove_file(&temp);
        copied
    }

    /// Whether a change keeps the archive's original: a project's file does, a loose file's
    /// stand-in does not (the user's file is the original).
    fn keep(&self) -> Keep {
        if self.loose.is_some() {
            Keep::Nothing
        } else {
            Keep::Original
        }
    }

    fn address(&self, address: &str) -> Result<String> {
        let text = format!("{}::{}", self.path, address.trim_start_matches("::"));
        match citrustool_archive::parse(&text) {
            Some(_) => Ok(text),
            None => bail!("{address} is no address (use 0012, 0012.1 or 0012::3)"),
        }
    }
}

fn print(text: String) -> Result<()> {
    crate::stdout().write_all(text.as_bytes())?;
    Ok(())
}

/// One line per sub-file: its name, stored size, what it holds and whether it is LZ11-packed;
/// a pack's members follow it. Then the count.
pub fn list_archive(target: &Target) -> Result<String> {
    list_inner(target).map_err(|e| target.explain(e))
}

fn list_inner(target: &Target) -> Result<String> {
    let read = match target.in_place() {
        Some(file) => file_kinds(file, &Cancel::default())?,
        None => archive_kinds(&target.root, &target.path, &Cancel::default())?,
    };
    let full = target.root.join(&target.path);
    let mut file = std::io::BufReader::new(std::fs::File::open(&full)?);
    let mut out = String::new();
    let (mut total, mut empty) = (0, 0);
    for (name, (e, s)) in entry_names(&read.garc) {
        let size = read.garc.sub(e, s).map_or(0, |sub| sub.length);
        let kind = read.kinds.entries.get(e).and_then(|k| k.get(s));
        let empty_members = kind.map_or(0, |k| {
            k.members
                .iter()
                .filter(|m| {
                    m.kind
                        .as_ref()
                        .is_some_and(|k| k.category == Category::Empty)
                })
                .count()
        });
        let what = kind
            .and_then(|k| k.kind.clone())
            .map(|k| count_empty(k, empty_members))
            .map(|k| match &k.detail {
                Some(d) => format!("{}, {d}", k.format),
                None => k.format.to_string(),
            })
            .unwrap_or_else(|| "-".into());
        // a known kind carries the mark in its detail already; sub-files past the size every
        // tool refuses are not read just for the mark
        let packed = if what.ends_with("LZ10") || what.ends_with("LZ11") || size > MAX_MEMBER {
            String::new()
        } else {
            packing(&mut file, &read.garc, e, s)?
                .map_or_else(String::new, |w| format!(", {}", w.name()))
        };
        out.push_str(&format!("{name:<10} {size:>10} bytes  {what}{packed}\n"));
        for (m, member) in kind.iter().flat_map(|k| k.members.iter()).enumerate() {
            let what = member
                .kind
                .as_ref()
                .map_or_else(|| "-".to_string(), |k| k.format.to_string());
            out.push_str(&format!("  ::{m:<7} {:>10} bytes  {what}\n", member.size));
        }
        if kind
            .and_then(|k| k.kind.as_ref())
            .is_some_and(|k| k.category == Category::Empty)
        {
            empty += 1;
        } else {
            total += 1;
        }
    }
    out.push_str(&count(total, "file", "files"));
    if empty > 0 {
        out.push_str(&format!(", {empty} empty"));
    }
    out.push('\n');
    if let Some(problem) = read.kinds.problem(&target.path) {
        out.push_str(&format!("{problem}\n"));
    }
    Ok(out)
}

/// How the sub-file is packed, if it is: only its first byte is read, and the whole sub-file only
/// when that byte is an LZ10 or LZ11 type byte (the strict check needs the whole stream).
pub fn packing<R: io::Read + io::Seek>(
    r: &mut R,
    g: &citrustool_archive::Garc,
    e: usize,
    s: usize,
) -> Result<Option<Wrap>> {
    let Some(sub) = g.sub(e, s) else {
        return Ok(None);
    };
    if sub.length == 0 {
        return Ok(None);
    }
    r.seek(io::SeekFrom::Start(g.data_offset() + sub.start))?;
    let mut first = [0u8; 1];
    r.read_exact(&mut first)?;
    Ok(if matches!(first[0], 0x10 | 0x11) {
        wrap::detect(&read_sub(r, g, e, s)?)
    } else {
        None
    })
}

pub fn run_list(file: &Path, project: Option<&Path>) -> Result<()> {
    print(list_archive(&Target::read(file, project)?)?)
}

/// Writes every file to `out` (new or empty) as plain bytes; with `packs` a pack's members
/// also go to `<name>.members/<n>`.
pub fn extract_archive(target: &Target, out: &Path, packs: bool) -> Result<String> {
    let cancel = Cancel::default();
    let done = match target.in_place() {
        Some(file) => file_to_folder(file, out, packs, &cancel),
        None => to_folder(&target.root, &target.path, out, packs, &cancel),
    }
    .map_err(|e| target.explain(e))?;
    let mut line = format!(
        "Extracted {} to {}",
        count(done.files, "file", "files"),
        out.display()
    );
    if done.members > 0 {
        line.push_str(&format!(
            ", {}",
            count(done.members, "pack member", "pack members")
        ));
    }
    Ok(format!("{line}\n"))
}

pub fn run_extract(file: &Path, project: Option<&Path>, out: &Path, packs: bool) -> Result<()> {
    print(extract_archive(&Target::read(file, project)?, out, packs)?)
}

/// Replaces the file at `address` (`0012`, `0012.1`, `0012::3`) with the bytes of `new`.
pub fn replace_member(
    target: &Target,
    address: &str,
    new: &Path,
    output: Option<&Path>,
    in_place: bool,
) -> Result<String> {
    replace_inner(target, address, new, output, in_place).map_err(|e| target.explain(e))
}

fn replace_inner(
    target: &Target,
    address: &str,
    new: &Path,
    output: Option<&Path>,
    in_place: bool,
) -> Result<String> {
    let destination = target.destination(output, in_place)?;
    let full = target.address(address)?;
    let bytes = std::fs::read(new).with_context(|| new.display().to_string())?;
    let changed = members::write_keeping(&target.root, &full, &bytes, target.keep())?;
    target.finish(destination.clone(), changed)?;
    Ok(match (changed, destination) {
        (true, Some(to)) => format!("Replaced {address}, wrote {}\n", to.display()),
        (true, None) => format!("Replaced {address} in {}\n", target.path),
        (false, Some(_)) if in_place => {
            format!("{address} holds these bytes already, nothing changed\n")
        }
        (false, Some(to)) => format!(
            "{address} holds these bytes already, wrote an unchanged {}\n",
            to.display()
        ),
        (false, None) => format!("{address} holds these bytes already, nothing changed\n"),
    })
}

pub fn run_replace(
    file: &Path,
    project: Option<&Path>,
    address: &str,
    new: &Path,
    output: Option<&Path>,
    in_place: bool,
) -> Result<()> {
    let target = Target::open(file, project, output)?;
    print(replace_member(&target, address, new, output, in_place)?)
}

/// What the folder `dir` changes in the archive; with `apply` the changes are written (to the
/// loose file's destination, or in the project).
pub fn build_archive(
    target: &Target,
    dir: &Path,
    apply: bool,
    output: Option<&Path>,
    in_place: bool,
) -> Result<String> {
    build_inner(target, dir, apply, output, in_place).map_err(|e| target.explain(e))
}

fn build_inner(
    target: &Target,
    dir: &Path,
    apply: bool,
    output: Option<&Path>,
    in_place: bool,
) -> Result<String> {
    let destination = if apply {
        target.destination(output, in_place)?
    } else {
        None
    };
    let report = from_folder_keeping(
        &target.root,
        &target.path,
        dir,
        apply,
        &Cancel::default(),
        target.keep(),
    )?;
    let refused = !report.refused.is_empty();
    let mut out = summary(&report, apply && !refused);
    for (name, why) in &report.refused {
        out.push_str(&format!("refused: {name}, {why}\n"));
    }
    if refused {
        out.push_str("Nothing was written.\n");
    } else if !apply {
        out.push_str("Dry run: nothing was written.\n");
    } else {
        target.finish(destination.clone(), report.written > 0)?;
        if let Some(to) = destination {
            out.push_str(&format!("Wrote {}\n", to.display()));
        }
    }
    for name in &report.changes {
        out.push_str(&format!("  {name}\n"));
    }
    if report.refreshed > 0 {
        out.push_str(&format!(
            "Refreshed {} in the folder\n",
            count(report.refreshed, "entry file", "entry files")
        ));
    }
    for (name, why) in &report.refresh_failed {
        out.push_str(&format!("could not refresh {name} in the folder: {why}\n"));
    }
    Ok(out)
}

fn summary(r: &FolderImport, applied: bool) -> String {
    let verb = if applied { "Changed" } else { "Would change" };
    let members = r.changes.iter().filter(|c| c.contains("::")).count();
    let mut line = format!(
        "{verb} {}",
        count(r.changes.len() - members, "file", "files")
    );
    if members > 0 {
        line.push_str(&format!(
            ", {}",
            count(members, "pack member", "pack members")
        ));
    }
    line.push_str(&format!(
        ", {} unchanged",
        r.unchanged + r.members_unchanged
    ));
    format!("{line}\n")
}

pub fn run_build(
    dir: &Path,
    file: &Path,
    project: Option<&Path>,
    dry_run: bool,
    output: Option<&Path>,
    in_place: bool,
) -> Result<()> {
    let target = Target::open(file, project, output)?;
    print(build_archive(&target, dir, !dry_run, output, in_place)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use citrustool_archive::testing::garc_bytes;

    /// A reader that counts the bytes it hands out.
    struct Counting<R>(R, usize);
    impl<R: io::Read> io::Read for Counting<R> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.0.read(buf)?;
            self.1 += n;
            Ok(n)
        }
    }
    impl<R: io::Seek> io::Seek for Counting<R> {
        fn seek(&mut self, pos: io::SeekFrom) -> io::Result<u64> {
            self.0.seek(pos)
        }
    }

    #[test]
    fn the_lz11_mark_reads_only_the_first_byte_of_a_plain_entry() {
        let big = vec![0u8; 1 << 20];
        let packed = citrustool_archive::lz11::compress(&[7u8; 300]);
        let bytes = garc_bytes(0x0400, 4, &[vec![(0, big, 0)], vec![(0, packed, 0)]]);
        let g = citrustool_archive::read_tables(&mut io::Cursor::new(&bytes)).unwrap();
        let mut r = Counting(io::Cursor::new(bytes), 0);
        assert_eq!(packing(&mut r, &g, 0, 0).unwrap(), None);
        assert!(r.1 <= 16, "{} bytes read", r.1);
        assert_eq!(packing(&mut r, &g, 1, 0).unwrap(), Some(Wrap::Lz11));
    }

    fn loose() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.garc");
        std::fs::write(&file, garc_bytes(0x0400, 4, &[vec![(0, b"x".to_vec(), 0)]])).unwrap();
        (dir, file)
    }

    #[test]
    fn explain_replaces_only_the_stand_in_path() {
        let (_d, file) = loose();
        let target = Target::open(&file, None, None).unwrap();
        let staged = target.root.join(STAGED).display().to_string();
        let err = anyhow::anyhow!("{staged}: archive.garc is named twice");
        let text = format!("{:#}", target.explain(err));
        assert_eq!(
            text,
            format!("{}: archive.garc is named twice", file.display())
        );
    }

    #[test]
    fn a_loose_change_keeps_no_original_in_the_stand_in() {
        let (d, file) = loose();
        let out = d.path().join("o.garc");
        let target = Target::open(&file, None, Some(&out)).unwrap();
        let new = d.path().join("new.bin");
        std::fs::write(&new, b"NEW").unwrap();
        let root = target.root.clone();
        let original = std::fs::read(&file).unwrap();
        // the stand-in stays until `target` is dropped: what it holds can be looked at
        let destination = target.destination(Some(&out), false).unwrap();
        let full = target.address("0000").unwrap();
        assert!(members::write_keeping(&root, &full, b"NEW", target.keep()).unwrap());
        target.finish(destination, true).unwrap();
        assert!(!root.join(".citrus").exists(), "no copy of the original");
        assert_eq!(std::fs::read(&file).unwrap(), original);
        assert_ne!(std::fs::read(&out).unwrap(), original);
    }

    #[test]
    fn finish_refuses_an_output_that_appeared_meanwhile() {
        let (d, file) = loose();
        let out = d.path().join("o.garc");
        let target = Target::open(&file, None, Some(&out)).unwrap();
        let destination = target.destination(Some(&out), false).unwrap();
        std::fs::write(&out, b"mine").unwrap();
        for changed in [true, false] {
            let err = target.finish(destination.clone(), changed).unwrap_err();
            assert!(format!("{err}").contains("exists already"), "{err}");
            assert_eq!(std::fs::read(&out).unwrap(), b"mine");
        }
    }
}
