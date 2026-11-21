//! `citrustool archive`: list, extract, replace and build the files inside a GARC archive.
//!
//! The archive is a path inside a project (`--project <dir>`, the path relative to it: the
//! project's rules apply, the original is kept once and the kind cache stays right) or a loose
//! file. A loose file is only ever read in place; `replace` and `build` write a new file with
//! `-o <file>`, or the file itself with `--in-place`, so nothing is overwritten by surprise.
//!
//! A loose file is worked on as a one-file project in a hidden folder beside the file (or beside
//! the `-o` file), so a large archive is linked, not copied, and the result is published by a
//! link or a rename. The folder is removed when the command ends.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use citrus_core::output::Cancel;
use citrustool_archive::members::{self, MAX_MEMBER};
use citrustool_archive::{lz11, read_sub};

use crate::front::archive_folder::{FolderImport, entry_names, from_folder, to_folder};
use crate::front::archives::archive_kinds;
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
            if path.is_empty()
                || path.contains('\\')
                || path.starts_with('/')
                || path
                    .split('/')
                    .any(|c| c.is_empty() || c == "." || c == "..")
            {
                bail!("{path} is no path inside the project");
            }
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
        let stage = tempfile::Builder::new()
            .prefix(".citrustool-")
            .tempdir_in(&beside)
            .or_else(|_| tempfile::tempdir())?;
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

    /// The error with the stand-in's name turned back into the user's file.
    fn explain(&self, err: anyhow::Error) -> anyhow::Error {
        let Some((_, shown)) = &self.loose else {
            return err;
        };
        if crate::is_cancelled(&err) {
            return err;
        }
        let staged = self.root.join(STAGED).display().to_string();
        anyhow::anyhow!(
            "{}",
            format!("{err:#}")
                .replace(&staged, shown)
                .replace(STAGED, shown)
        )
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
        if changed && std::fs::hard_link(&from, &to).is_ok() {
            return Ok(());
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

    fn address(&self, address: &str) -> Result<String> {
        let text = format!("{}::{}", self.path, address.trim_start_matches("::"));
        match citrustool_archive::parse(&text) {
            Some(_) => Ok(text),
            None => bail!("{address} is no address (use 0012, 0012.1 or 0012::3)"),
        }
    }
}

fn print(text: String) -> Result<()> {
    io::stdout().write_all(text.as_bytes())?;
    Ok(())
}

/// One line per sub-file: its name, stored size, what it holds and whether it is LZ11-packed;
/// a pack's members follow it. Then the count.
pub fn list_archive(target: &Target) -> Result<String> {
    list_inner(target).map_err(|e| target.explain(e))
}

fn list_inner(target: &Target) -> Result<String> {
    let read = archive_kinds(&target.root, &target.path, &Cancel::default())?;
    let full = target.root.join(&target.path);
    let mut file = std::io::BufReader::new(std::fs::File::open(&full)?);
    let mut out = String::new();
    let mut total = 0;
    for (name, (e, s)) in entry_names(&read.garc) {
        let size = read.garc.sub(e, s).map_or(0, |sub| sub.length);
        let kind = read.kinds.entries.get(e).and_then(|k| k.get(s));
        let what = kind
            .and_then(|k| k.kind.as_ref())
            .map(|k| match &k.detail {
                Some(d) => format!("{}, {d}", k.format),
                None => k.format.to_string(),
            })
            .unwrap_or_else(|| "-".into());
        // sub-files past the size every tool refuses are not read just for the mark
        let packed = size <= MAX_MEMBER
            && lz11::is_lz11(&read_sub(&mut file, &read.garc, e, s)?)
            && !what.starts_with("LZ11");
        let packed = if packed { ", LZ11" } else { "" };
        out.push_str(&format!("{name:<10} {size:>10} bytes  {what}{packed}\n"));
        for (m, member) in kind.iter().flat_map(|k| k.members.iter()).enumerate() {
            let what = member
                .kind
                .as_ref()
                .map_or_else(|| "-".to_string(), |k| k.format.to_string());
            out.push_str(&format!("  ::{m:<7} {:>10} bytes  {what}\n", member.size));
        }
        total += 1;
    }
    out.push_str(&format!("{}\n", count(total, "file", "files")));
    if let Some(problem) = read.kinds.problem(&target.path) {
        out.push_str(&format!("{problem}\n"));
    }
    Ok(out)
}

pub fn run_list(file: &Path, project: Option<&Path>) -> Result<()> {
    print(list_archive(&Target::open(file, project, None)?)?)
}

/// Writes every file to `out` (new or empty) as plain bytes; with `packs` a pack's members
/// also go to `<name>.members/<n>`.
pub fn extract_archive(target: &Target, out: &Path, packs: bool) -> Result<String> {
    let done = to_folder(&target.root, &target.path, out, packs, &Cancel::default())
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
    print(extract_archive(
        &Target::open(file, project, None)?,
        out,
        packs,
    )?)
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
    let changed = members::write(&target.root, &full, &bytes)?;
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
    let report = from_folder(&target.root, &target.path, dir, apply, &Cancel::default())?;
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
    Ok(out)
}

fn summary(r: &FolderImport, applied: bool) -> String {
    let verb = if applied { "Changed" } else { "Would change" };
    format!(
        "{verb} {}, {} unchanged\n",
        count(r.changes.len(), "file", "files"),
        r.unchanged
    )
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
