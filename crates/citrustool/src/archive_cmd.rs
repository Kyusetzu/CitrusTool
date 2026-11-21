//! `citrustool archive`: list, extract, replace and build the files inside a GARC archive.
//!
//! The archive is a path inside a project (`--project <dir>`, the path relative to it: the
//! project's rules apply, the original is kept once and the kind cache stays right) or a loose
//! file. A loose file is only ever read in place; `replace` and `build` write a copy with
//! `-o <file>`, or the file itself with `--in-place`, so nothing is overwritten by surprise.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use citrus_core::output::Cancel;
use citrustool_archive::{lz11, members, read_sub};

use crate::front::archive_folder::{FolderImport, entry_names, from_folder, to_folder};
use crate::front::archives::archive_kinds;
use crate::front::text::count;

/// The name a loose file has inside its stand-in project.
const STAGED: &str = "archive.garc";
/// A pack's members go to a subfolder of this suffix (`0012.members/3`).
const MEMBERS: &str = ".members";

/// The archive to work on: a project's file, or a loose file staged as a one-file project.
pub struct Target {
    root: PathBuf,
    path: String,
    loose: Option<PathBuf>,
    _stage: Option<tempfile::TempDir>,
}

impl Target {
    pub fn open(file: &Path, project: Option<&Path>) -> Result<Target> {
        if let Some(root) = project {
            let path = file
                .to_str()
                .with_context(|| format!("{} is not valid text", file.display()))?;
            return Ok(Target {
                root: root.to_path_buf(),
                path: path.to_string(),
                loose: None,
                _stage: None,
            });
        }
        let stage = tempfile::tempdir()?;
        let staged = stage.path().join(STAGED);
        // a link costs nothing; a copy where the folders are on other file systems
        std::fs::hard_link(file, &staged)
            .or_else(|_| std::fs::copy(file, &staged).map(drop))
            .with_context(|| file.display().to_string())?;
        Ok(Target {
            root: stage.path().to_path_buf(),
            path: STAGED.to_string(),
            loose: Some(file.to_path_buf()),
            _stage: Some(stage),
        })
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
            (Some(file), None, true) => Ok(Some(file.clone())),
            (Some(_), Some(out), false) => {
                if out.exists() {
                    bail!("{} exists already: choose a new file", out.display());
                }
                Ok(Some(out.to_path_buf()))
            }
            (Some(_), None, false) => bail!(
                "a loose file is not changed unless you say where: -o <file> writes a copy, --in-place changes it"
            ),
        }
    }

    /// Puts the changed stand-in where `destination` chose.
    fn finish(&self, destination: Option<PathBuf>) -> Result<()> {
        let Some(to) = destination else {
            return Ok(());
        };
        let from = self.root.join(&self.path);
        let name = to
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let temp = to.with_file_name(format!(".{name}.citrustool-tmp"));
        std::fs::copy(&from, &temp).with_context(|| temp.display().to_string())?;
        std::fs::rename(&temp, &to).with_context(|| to.display().to_string())?;
        Ok(())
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
    let read = archive_kinds(&target.root, &target.path, &Cancel::default())?;
    let full = target.root.join(&target.path);
    let mut file = std::io::BufReader::new(std::fs::File::open(&full)?);
    let mut out = String::new();
    let mut total = 0;
    for (name, (e, s)) in entry_names(&read.garc) {
        let size = read.garc.sub(e, s).map_or(0, |sub| sub.length);
        let stored = read_sub(&mut file, &read.garc, e, s)?;
        let kind = read.kinds.entries.get(e).and_then(|k| k.get(s));
        let what = kind
            .and_then(|k| k.kind.as_ref())
            .map(|k| match &k.detail {
                Some(d) => format!("{}, {d}", k.format),
                None => k.format.to_string(),
            })
            .unwrap_or_else(|| "-".into());
        let packed = if lz11::is_lz11(&stored) && !what.starts_with("LZ11") {
            ", LZ11"
        } else {
            ""
        };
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
    print(list_archive(&Target::open(file, project)?)?)
}

/// Writes every file to `out` (new or empty) as plain bytes; with `packs` a pack's members
/// also go to `<name>.members/<n>`.
pub fn extract_archive(target: &Target, out: &Path, packs: bool) -> Result<String> {
    let written = to_folder(&target.root, &target.path, out, &Cancel::default())?;
    let mut members_written = 0;
    if packs {
        let read = archive_kinds(&target.root, &target.path, &Cancel::default())?;
        for (name, (e, s)) in entry_names(&read.garc) {
            let Some(kind) = read.kinds.entries.get(e).and_then(|k| k.get(s)) else {
                continue;
            };
            if kind.members.is_empty() {
                continue;
            }
            let dir = out.join(format!("{name}{MEMBERS}"));
            std::fs::create_dir(&dir)?;
            for m in 0..kind.members.len() {
                let bytes = members::read(&target.root, &target.address(&format!("{name}::{m}"))?)?;
                std::fs::write(dir.join(m.to_string()), bytes)?;
                members_written += 1;
            }
        }
    }
    let mut line = format!(
        "Extracted {} to {}",
        count(written, "file", "files"),
        out.display()
    );
    if members_written > 0 {
        line.push_str(&format!(
            ", {}",
            count(members_written, "pack member", "pack members")
        ));
    }
    Ok(format!("{line}\n"))
}

pub fn run_extract(file: &Path, project: Option<&Path>, out: &Path, packs: bool) -> Result<()> {
    print(extract_archive(&Target::open(file, project)?, out, packs)?)
}

/// Replaces the file at `address` (`0012`, `0012.1`, `0012::3`) with the bytes of `new`.
pub fn replace_member(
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
    if !changed {
        return Ok(format!(
            "{address} holds these bytes already, nothing changed\n"
        ));
    }
    target.finish(destination.clone())?;
    Ok(match destination {
        Some(to) => format!("Replaced {address}, wrote {}\n", to.display()),
        None => format!("Replaced {address} in {}\n", target.path),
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
    print(replace_member(
        &Target::open(file, project)?,
        address,
        new,
        output,
        in_place,
    )?)
}

/// A pack member file of a folder: its entry's name, the member and the file.
fn member_files(dir: &Path) -> Result<Vec<(String, usize, PathBuf)>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(entry) = name.strip_suffix(MEMBERS) else {
            continue;
        };
        if !e.file_type()?.is_dir() {
            continue;
        }
        for m in std::fs::read_dir(e.path())?.flatten() {
            let n = m.file_name().to_string_lossy().into_owned();
            if let Ok(n) = n.parse::<usize>() {
                out.push((entry.to_string(), n, m.path()));
            }
        }
    }
    out.sort();
    Ok(out)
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
    let destination = if apply {
        target.destination(output, in_place)?
    } else {
        None
    };
    let cancel = Cancel::default();
    // pack members that differ, judged before anything is written
    let mut member_changes = Vec::new();
    for (entry, m, file) in member_files(dir)? {
        let address = target.address(&format!("{entry}::{m}"))?;
        let now = members::read(&target.root, &address)
            .with_context(|| format!("{entry}{MEMBERS}/{m}: no such pack member"))?;
        if std::fs::read(&file)? != now {
            member_changes.push((entry, m, address, file));
        }
    }
    let report = from_folder(&target.root, &target.path, dir, false, &cancel)?;
    for (entry, m, ..) in &member_changes {
        if report.changes.contains(entry) {
            bail!("{entry} and its member {m} both changed: change one of them");
        }
    }
    let mut out = String::new();
    if report.refused.is_empty() && apply {
        let done = from_folder(&target.root, &target.path, dir, true, &cancel)?;
        for (.., address, file) in &member_changes {
            members::write(&target.root, address, &std::fs::read(file)?)?;
        }
        target.finish(destination.clone())?;
        out.push_str(&summary(&done, member_changes.len(), true));
    } else {
        out.push_str(&summary(&report, member_changes.len(), false));
    }
    for (name, why) in &report.refused {
        out.push_str(&format!("refused: {name}, {why}\n"));
    }
    if !report.refused.is_empty() {
        out.push_str("Nothing was written.\n");
    } else if !apply {
        out.push_str("Dry run: nothing was written.\n");
    } else if let Some(to) = destination {
        out.push_str(&format!("Wrote {}\n", to.display()));
    }
    for name in &report.changes {
        out.push_str(&format!("  {name}\n"));
    }
    Ok(out)
}

fn summary(r: &FolderImport, members: usize, applied: bool) -> String {
    let verb = if applied { "Changed" } else { "Would change" };
    let mut line = format!(
        "{verb} {}, {} unchanged",
        count(r.changes.len(), "file", "files"),
        r.unchanged
    );
    if members > 0 {
        line.push_str(&format!(
            ", {}",
            count(members, "pack member", "pack members")
        ));
    }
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
    print(build_archive(
        &Target::open(file, project)?,
        dir,
        !dry_run,
        output,
        in_place,
    )?)
}
