//! `citrustool archive`: list, extract, replace and build the files inside a container: a GARC,
//! a pack, a SARC, a NARC or a DARC, a top file or a member of one at any depth
//! (`file.garc::0012`).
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
use citrus_core::writing::Scratch;
use citrustool_archive::container::{Kind, MAX_DEPTH};
use citrustool_archive::members::{self, Keep, MAX_MEMBER};
use citrustool_archive::wrap::{self, Wrap};
use citrustool_archive::{address, read_sub};

use crate::front::archive_folder::{FolderImport, from_folder_keeping, loose_to_folder, to_folder};
use crate::front::archives::{archive_kinds, kinds_uncached, nodes_of};
use crate::front::files::FileNode;
use crate::front::text::count;

/// The name a loose file has inside its stand-in project.
const STAGED: &str = "archive.garc";

/// The archive to work on: a project's file, or a loose file staged as a one-file project; the
/// container in it a member address names, if it names one.
pub struct Target {
    root: PathBuf,
    path: String,
    /// The members down to the container worked on (none for the top file itself).
    segments: Vec<String>,
    /// The loose file (canonical), as the user named it for messages.
    loose: Option<(PathBuf, String)>,
    _stage: Option<(Scratch, tempfile::TempDir)>,
}

/// The file a FILE argument names and the member address in it: `file.garc::0012::3` is the
/// file and two segments. A file whose own name holds `::` stays whole.
fn split_arg(file: &Path) -> (PathBuf, Vec<String>) {
    if std::fs::symlink_metadata(file).is_ok() {
        return (file.to_path_buf(), Vec::new());
    }
    match file.to_str().and_then(address::split) {
        Some(p) if !p.segments.is_empty() => (PathBuf::from(p.file), p.segments),
        _ => (file.to_path_buf(), Vec::new()),
    }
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
            let text = file
                .to_str()
                .with_context(|| format!("{} is not valid text", file.display()))?;
            let Some(p) = address::split(text) else {
                bail!("{text} is no path inside the project");
            };
            if p.segments.len() >= MAX_DEPTH {
                bail!("{text} is nested deeper than {MAX_DEPTH} levels");
            }
            // the rule every write through an archive's members follows, checked before any work
            members::inside(root, &p.file)?;
            return Ok(Target {
                root: root.to_path_buf(),
                path: p.file,
                segments: p.segments,
                loose: None,
                _stage: None,
            });
        }
        let (file, segments) = split_arg(file);
        let file = file.as_path();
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
        let scratch = Scratch::new(stage.path());
        let staged = stage.path().join(STAGED);
        // a link costs nothing; a copy where the folders are on other file systems
        std::fs::hard_link(&real, &staged)
            .or_else(|_| std::fs::copy(&real, &staged).map(drop))
            .with_context(|| shown.clone())?;
        Ok(Target {
            root: stage.path().to_path_buf(),
            path: STAGED.to_string(),
            segments,
            loose: Some((real, shown)),
            _stage: Some((scratch, stage)),
        })
    }

    /// The archive to read only (`list`, `extract`). A loose file is not staged: it is read where
    /// it is, its links followed as for a staged one, and nothing is made beside it, so a folder
    /// that is not writable works. A project's file is checked as [`Target::open`] checks it.
    pub fn read(file: &Path, project: Option<&Path>) -> Result<Target> {
        if project.is_some() {
            return Target::open(file, project, None);
        }
        let (file, segments) = split_arg(file);
        let file = file.as_path();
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
            segments,
            loose: Some((real, shown)),
            _stage: None,
        })
    }

    /// The address of the container worked on.
    fn container(&self) -> String {
        address::join(&address::Path {
            file: self.path.clone(),
            segments: self.segments.clone(),
        })
    }

    /// The loose file itself when it is read in place (not staged).
    fn in_place(&self) -> Option<&Path> {
        match (&self.loose, &self._stage) {
            (Some((real, _)), None) => Some(real),
            _ => None,
        }
    }

    /// `name`, a name a report gives (a member's, or an address in the archive worked on), with
    /// the stand-in's name (or the in-place file's own) as the user's file: the top file itself
    /// and every address in it.
    fn shown(&self, name: &str) -> String {
        let Some((_, shown)) = &self.loose else {
            return name.to_string();
        };
        match name.strip_prefix(self.path.as_str()) {
            Some("") => shown.clone(),
            Some(rest) if rest.starts_with(address::JOIN) => format!("{shown}{rest}"),
            _ => name.to_string(),
        }
    }

    /// The error with the stand-in's name (or the canonical name of a file read in place)
    /// turned back into the user's file.
    fn explain(&self, err: anyhow::Error) -> anyhow::Error {
        let Some((real, shown)) = &self.loose else {
            return err;
        };
        // a message that starts with the file's own name in the folder (an address in it) names
        // the user's file instead
        let named = |text: String| match text.strip_prefix(self.path.as_str()) {
            Some(rest) if rest.starts_with(':') => format!("{shown}{rest}"),
            _ => text,
        };
        if self.in_place().is_some() {
            let real = real.display().to_string();
            return anyhow::anyhow!("{}", named(format!("{err:#}").replace(&real, shown)));
        }
        if crate::is_cancelled(&err) {
            return err;
        }
        let staged = self.root.join(STAGED).display().to_string();
        anyhow::anyhow!("{}", named(format!("{err:#}").replace(&staged, shown)))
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
        let _writing = citrus_core::writing::Hold::start();
        let from = self.root.join(&self.path);
        if &to == file {
            if !changed {
                return Ok(());
            }
            // written through: Windows flushes only a handle opened for writing
            std::fs::OpenOptions::new()
                .write(true)
                .open(&from)?
                .sync_all()?;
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
        let text = format!(
            "{}{}{}",
            self.container(),
            address::JOIN,
            address.trim_start_matches(address::JOIN)
        );
        match address::split(&text) {
            Some(p) if p.segments.len() > self.segments.len() => Ok(text),
            _ => bail!("{address} is no address (use 0012, 0012.1, 0012::3 or a member's name)"),
        }
    }
}

fn print(text: String) -> Result<()> {
    crate::stdout().write_all(text.as_bytes())?;
    Ok(())
}

/// The container found, then one line per member: its name, stored size, what it holds and
/// whether it is packed; a nested container's members follow it, indented. Then the count.
pub fn list_archive(target: &Target) -> Result<String> {
    list_inner(target).map_err(|e| target.explain(e))
}

fn list_inner(target: &Target) -> Result<String> {
    let at = target.container();
    let read = if target.in_place().is_some() || !target.segments.is_empty() {
        kinds_uncached(&target.root, &at, &Cancel::default())?
    } else {
        archive_kinds(&target.root, &target.path, &Cancel::default())?
    };
    let kind = match (&read.garc, read.nested.get(&at)) {
        (Some(_), _) => Kind::Garc,
        (None, Some(c)) => c.kind,
        (None, None) => return Err(citrustool_archive::container::none_found(&at).into()),
    };
    let mut out = format!("Container: {}\n", kind.name());
    let mut nodes = nodes_of(&at, &read);
    // a project's name set only: a loose file's folder is the user's, nothing is collected there
    if target.loose.is_none() {
        crate::front::farc_names::show_in(&target.root, &mut nodes);
        crate::front::sarc_names::show_in(&target.root, &mut nodes, &Cancel::default());
    }
    // the plain-or-packed mark of a top GARC's sub-files whose kind is not known
    let garc = read.garc.as_ref().filter(|_| target.segments.is_empty());
    let mut file = std::io::BufReader::new(std::fs::File::open(target.root.join(&target.path))?);
    let (mut total, mut empty) = (0, 0);
    for node in &nodes {
        let size = node.size.unwrap_or(0);
        let what = node
            .kind
            .as_ref()
            .map_or_else(|| "-".into(), |k| k.describe());
        // a known kind carries the mark in its detail already; sub-files past the size every
        // tool refuses are not read just for the mark
        let packed = match garc.zip(citrustool_archive::parse(&node.path)) {
            Some((g, a))
                if !(what.ends_with("LZ10") || what.ends_with("LZ11") || size > MAX_MEMBER) =>
            {
                packing(&mut file, g, a.entry, a.sub)?
                    .map_or_else(String::new, |w| format!(", {}", w.name()))
            }
            _ => String::new(),
        };
        let name = node
            .path
            .strip_prefix(&format!("{at}{}", address::JOIN))
            .unwrap_or(&node.name);
        out.push_str(&format!(
            "{name:<10} {size:>10} bytes  {what}{packed}{}\n",
            shown_as(node, name)
        ));
        member_lines(&node.path, &node.children, 1, &mut out);
        if crate::front::archives::is_empty(node) {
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
    let below = format!("{at}{}", address::JOIN);
    let hidden: usize = read
        .nested
        .iter()
        .filter(|(a, _)| **a == at || a.starts_with(&below))
        .map(|(_, c)| c.hidden)
        .sum();
    out.push_str(&left_out(hidden));
    if kind == Kind::Bg4 {
        out.push_str(&bg4_note(target, &at));
    }
    if let Some(note) = crate::front::archives::container_note(kind) {
        out.push_str(&format!("note: {note}\n"));
    }
    if let Some(problem) = read.problem(&at) {
        out.push_str(&format!("{problem}\n"));
    }
    Ok(out)
}

/// The note on a BG4's name hashes (the container `at` of `target`) that do not match their
/// names: they are kept as they are, as every rebuild keeps names and hashes; for a BG4 index,
/// that its data is in another file. Only the header is
/// read of a plain top file; a member or a packed top file is read whole (at most 64 MiB).
fn bg4_note(target: &Target, at: &str) -> String {
    use citrustool_archive::bg4;
    let header = if target.segments.is_empty() {
        let file = target.root.join(&target.path);
        std::fs::File::open(&file)
            .ok()
            .and_then(|mut f| bg4::read(&mut f).ok())
            .or_else(|| {
                let bytes = std::fs::read(&file).ok()?;
                let plain = members::top_plain(&target.path, bytes).ok()?;
                bg4::read(&mut io::Cursor::new(plain)).ok()
            })
    } else {
        members::read(&target.root, at)
            .ok()
            .and_then(|b| bg4::read(&mut io::Cursor::new(b)).ok())
    };
    let Some(b) = header else {
        return String::new();
    };
    if b.index_only {
        return format!(
            "note: a BG4 index: the data of its {} is in another file\n",
            count(b.entries.len(), "entry", "entries")
        );
    }
    let names: Vec<&str> = b
        .members()
        .filter(|(_, e, n)| e.hash != bg4::name_hash(n.as_bytes()))
        .map(|(_, _, n)| n)
        .collect();
    match names.len() {
        0 => String::new(),
        1 => format!(
            "note: 1 name hash does not match its name ({}): kept as it is\n",
            names[0]
        ),
        n => format!(
            "note: {n} name hashes do not match their names ({}): kept as they are\n",
            names.join(", ")
        ),
    }
}

/// What a member line says of `node` (whose segment is `segment`) beyond its segment: its name
/// where the segment is its number, its hash where a hashed table keys it ("  (x.bcres, hash
/// 1a2b3c4d)"), the name found for a nameless SARC member, whose segment is its hash; nothing for
/// any other member.
pub(crate) fn shown_as(node: &FileNode, segment: &str) -> String {
    if segment.starts_with('#')
        && let Some(name) = node.name.strip_suffix(segment)
        && let Some(name) = name.strip_suffix(' ')
    {
        return format!("  ({name})");
    }
    let hash = node.hash.map(|h| format!("{h:08x}"));
    let name = node
        .name
        .strip_prefix(segment)
        .and_then(|rest| rest.strip_prefix(' '))
        .map(|rest| match &hash {
            Some(h) => rest.strip_suffix(h.as_str()).unwrap_or(rest).trim_end(),
            None => rest,
        })
        .filter(|n| !n.is_empty());
    match (name, hash) {
        (Some(n), Some(h)) => format!("  ({n}, hash {h})"),
        (None, Some(h)) => format!("  (hash {h})"),
        (Some(n), None) => format!("  ({n})"),
        (None, None) => String::new(),
    }
}

/// The lines of a nested container's members (below the node `up`), `depth` levels in: the
/// segment, the stored size and the format.
fn member_lines(up: &str, nodes: &[FileNode], depth: usize, out: &mut String) {
    for node in nodes {
        let segment = node
            .path
            .strip_prefix(&format!("{up}{}", address::JOIN))
            .unwrap_or(&node.name);
        let what = node
            .kind
            .as_ref()
            .map_or_else(|| "-".to_string(), |k| k.format.to_string());
        let indent = "  ".repeat(depth);
        out.push_str(&format!(
            "{indent}::{segment:<7} {:>10} bytes  {what}{}\n",
            node.size.unwrap_or(0),
            shown_as(node, segment)
        ));
        member_lines(&node.path, &node.children, depth + 1, out);
    }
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

/// Writes every file to `out` (new or empty) as plain bytes; with `nested` a member that holds
/// a container also gets its members in `<name>.members/`, at every level.
pub fn extract_archive(target: &Target, out: &Path, nested: bool) -> Result<String> {
    let cancel = Cancel::default();
    let at = target.container();
    let done = match target.in_place() {
        Some(_) => loose_to_folder(&target.root, &at, out, nested, &cancel),
        None => to_folder(&target.root, &at, out, nested, &cancel),
    }
    .map_err(|e| target.explain(e))?;
    let mut line = format!(
        "Extracted {} to {}",
        count(done.files, "file", "files"),
        out.display()
    );
    if done.members > 0 {
        let (one, many) = members_word(done.members == done.in_packs);
        line.push_str(&format!(", {}", count(done.members, one, many)));
    }
    Ok(format!("{line}\n{}", left_out(done.hidden)))
}

/// The line on members no address can name, which are left out; none when there are none.
fn left_out(hidden: usize) -> String {
    if hidden == 0 {
        return String::new();
    }
    format!(
        "{} not addressable (a name holding ::), left out\n",
        count(hidden, "member", "members")
    )
}

pub fn run_extract(file: &Path, project: Option<&Path>, out: &Path, nested: bool) -> Result<()> {
    print(extract_archive(&Target::read(file, project)?, out, nested)?)
}

/// What nested members are called: pack members when they all are.
fn members_word(packs: bool) -> (&'static str, &'static str) {
    if packs {
        ("pack member", "pack members")
    } else {
        ("member", "members")
    }
}

/// Replaces the file at `address` (`0012`, `0012.1`, `0012::3`, `0012::a/b.bin`, below the
/// container worked on) with the bytes of `new`.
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
    let done = members::write_noting(
        &target.root,
        &full,
        &bytes,
        target.keep(),
        &citrustool_archive::wrap::no_progress,
    )?;
    let changed = done.changed > 0;
    // BLZ has no form for data it cannot shrink: such a level is stored plain now
    let unpacked = done.stored_raw_at(&full);
    target.finish(destination.clone(), changed)?;
    let note = if unpacked {
        format!("note: BLZ cannot shrink the new data, so {address} is stored unpacked\n")
    } else {
        String::new()
    };
    let text = match (changed, destination) {
        (true, Some(to)) => format!("Replaced {address}, wrote {}\n", to.display()),
        (true, None) if target.loose.is_none() => format!(
            "Replaced {address} in {}. `citrustool archive restore` brings it back\n",
            target.path
        ),
        (true, None) => format!("Replaced {address} in {}\n", target.path),
        (false, Some(_)) if in_place => {
            format!("{address} holds these bytes already, nothing changed\n")
        }
        (false, Some(to)) => format!(
            "{address} holds these bytes already, wrote an unchanged {}\n",
            to.display()
        ),
        (false, None) => format!("{address} holds these bytes already, nothing changed\n"),
    };
    Ok(text + &note)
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
        &target.container(),
        dir,
        apply,
        &Cancel::default(),
        target.keep(),
    )?;
    let refused = !report.refused.is_empty();
    let mut out = summary(&report, apply && !refused);
    for (name, why) in &report.refused {
        out.push_str(&format!("refused: {}, {why}\n", target.shown(name)));
    }
    if refused {
        out.push_str("Nothing was written.\n");
    } else if !apply {
        out.push_str("Dry run: nothing was written.\n");
    } else {
        target.finish(destination.clone(), report.written > 0)?;
        if let Some(to) = destination {
            out.push_str(&format!("Wrote {}\n", to.display()));
        } else if target.loose.is_none() && report.written > 0 {
            out.push_str("`citrustool archive restore` brings the archive back.\n");
        }
    }
    for name in &report.changes {
        out.push_str(&format!("  {name}\n"));
    }
    for name in &report.stored_unpacked {
        out.push_str(&format!(
            "note: BLZ cannot shrink the new data, so {name} is stored unpacked\n"
        ));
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
        let (one, many) = members_word(members == r.in_packs);
        line.push_str(&format!(", {}", count(members, one, many)));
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

/// Puts a container of a project, or a member of one, back as unpacked.
pub fn run_restore(project: &Path, file: &str) -> Result<()> {
    let file = file.trim_start_matches("./");
    print(crate::front::undo::restore_archive_said(project, file)?)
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

    #[test]
    fn a_blz_member_that_cannot_shrink_is_reported_stored_unpacked() {
        use citrustool_archive::{blz, testing::sarc_bytes};
        let dir = tempfile::tempdir().unwrap();
        let member = blz::compress(&b"a member, a member, a member ".repeat(20)).unwrap();
        let file = dir.path().join("a.sarc");
        std::fs::write(&file, sarc_bytes(false, 4, &[("a.bin", &member)])).unwrap();
        let new = dir.path().join("new.bin");
        let mut x = 7u32;
        let noise: Vec<u8> = (0..4096)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        std::fs::write(&new, &noise).unwrap();
        let target = Target::open(&file, None, None).unwrap();
        let text = replace_member(&target, "a.bin", &new, None, true).unwrap();
        assert!(text.contains("stored unpacked"), "{text}");
        // a member that shrinks is no news
        std::fs::write(&new, b"again again again again again again again").unwrap();
        let target = Target::open(&file, None, None).unwrap();
        let text = replace_member(&target, "a.bin", &new, None, true).unwrap();
        assert!(!text.contains("unpacked"), "{text}");
    }

    /// A loose `file` of `bytes` in a fresh folder, and its target.
    fn loose_new(name: &str, bytes: &[u8]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(name);
        std::fs::write(&file, bytes).unwrap();
        (dir, file)
    }

    #[test]
    fn archive_cli_takes_new_kinds() {
        use citrustool_archive::testing::{
            bundle2d_bytes, cpk_bytes, crilayla_literals, farc_bytes, gf_model_bytes, lcpk_bytes,
            rzpk_bytes,
        };
        use citrustool_archive::{lz11, members};
        let mut text = b"MsgStdBn and some text, some more text, the end".repeat(8);
        // a GF model pack puts zeros up to a multiple of 0x80 after a member
        text.resize(0x180, b'.');
        let mut chain = lz11::compress(&text);
        chain.resize(chain.len().div_ceil(4) * 4, 0);
        chain.extend(lz11::compress(b"a second stream, a second stream"));
        chain.resize(chain.len().div_ceil(4) * 4, 0);
        let cri = crilayla_literals(&text);
        let cases: [(&str, Vec<u8>, &str, &str); 7] = [
            (
                "a.rzpk",
                rzpk_bytes(false, (7, 9), &[("t.msbt", &text), ("u.bin", b"blob")]),
                "RZPK",
                "t.msbt",
            ),
            (
                "a_US_English.lcdt",
                lcpk_bytes(&[("t.msbt", &text), ("u.bin", b"blob")]),
                "LCPK",
                "t.msbt",
            ),
            (
                "gf.bin",
                gf_model_bytes([&[("t", &text)], &[("u", b"blob")], &[], &[], &[]]),
                "GF model pack",
                "models/t",
            ),
            (
                "actors.bin",
                bundle2d_bytes(&[("t", &text, b"blob")]),
                "2D bundle",
                "t.anim",
            ),
            (
                "b.farc",
                farc_bytes(4, false, &[("t.msbt", &text), ("u.bin", b"blob")]),
                "FARC",
                "t.msbt",
            ),
            (
                "c.cpk",
                cpk_bytes(0x20, &[(&cri, text.len() as u64), (b"blob", 4)]),
                "CPK",
                "0",
            ),
            ("d.bin", chain, "LZ chain", "0"),
        ];
        for (name, bytes, kind, first) in cases {
            let (dir, file) = loose_new(name, &bytes);
            let target = Target::open(&file, None, None).unwrap();
            let list = list_archive(&target).unwrap();
            assert!(list.starts_with(&format!("Container: {kind}\n")), "{list}");
            assert!(
                list.contains(&format!("{first:<10}")) && list.contains("MSBT"),
                "{list}"
            );
            assert!(list.contains("2 files\n"), "{list}");
            // extract, change the first member, build back
            let out = dir.path().join("out");
            let target = Target::open(&file, None, None).unwrap();
            let done = extract_archive(&target, &out, false).unwrap();
            assert!(done.starts_with("Extracted 2 files"), "{done}");
            assert_eq!(std::fs::read(out.join(first)).unwrap(), text, "{name}");
            let mut changed = text.clone();
            changed[20] = b'X';
            std::fs::write(out.join(first), &changed).unwrap();
            let target = Target::open(&file, None, None).unwrap();
            let built = build_archive(&target, &out, true, None, true).unwrap();
            assert!(built.contains('1'), "{name}: {built}");
            let at = format!("{name}::{first}");
            assert_eq!(members::read(dir.path(), &at).unwrap(), changed, "{name}");
            // and replace it back
            let new = dir.path().join("new.bin");
            std::fs::write(&new, &text).unwrap();
            let target = Target::open(&file, None, None).unwrap();
            replace_member(&target, first, &new, None, true).unwrap();
            assert_eq!(members::read(dir.path(), &at).unwrap(), text, "{name}");
        }
    }

    #[test]
    fn rzpk_note_shown() {
        use citrustool_archive::testing::rzpk_bytes;
        let (_dir, file) = loose_new("a.rzpk", &rzpk_bytes(true, (7, 9), &[("a.bin", b"ab")]));
        let list = list_archive(&Target::open(&file, None, None).unwrap()).unwrap();
        assert!(
            list.contains(&format!("note: {}\n", citrustool_archive::rzpk::NOTE)),
            "{list}"
        );
        assert_eq!(
            crate::front::archives::container_note(citrustool_archive::container::Kind::Rzpk),
            Some(citrustool_archive::rzpk::NOTE)
        );
        // no other container has it
        let (_dir, file) = loose();
        let list = list_archive(&Target::open(&file, None, None).unwrap()).unwrap();
        assert!(!list.contains("note:"), "{list}");
    }

    #[test]
    fn a_loose_hashed_farc_lists_without_writing_beside_it() {
        use citrustool_archive::testing::farc_bytes;
        let farc = farc_bytes(5, true, &[("x.bcres", b"model one"), ("y.bin", b"blob")]);
        let (dir, file) = loose_new("e.farc", &farc);
        std::fs::write(dir.path().join("x.bcres"), b"a neighbour").unwrap();
        // as `archive list` reads it: in place
        let list = list_archive(&Target::read(&file, None).unwrap()).unwrap();
        // hashes only: the folder is not the user's project, nothing is collected or written
        assert!(list.contains("(hash "), "{list}");
        assert!(!list.contains("x.bcres"), "{list}");
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert!(!left.iter().any(|n| n == ".citrus"), "{left:?}");
    }

    #[test]
    fn farc_hash_and_name_in_list() {
        use citrustool_archive::farc::{farc_hash, utf16le};
        use citrustool_archive::testing::farc_bytes;
        let f = crate::front::testing::fixture();
        let project = f.dir.path().join("project");
        let farc = farc_bytes(5, true, &[("x.bcres", b"model one"), ("y.bin", b"blob")]);
        let file = project.join("0000/romfs/e.farc");
        std::fs::write(&file, farc).unwrap();
        // the project holds a file named as one of the hashed members
        std::fs::write(project.join("0000/romfs/x.bcres"), b"loose").unwrap();
        let target = Target::open(Path::new("0000/romfs/e.farc"), Some(&project), None).unwrap();
        let list = list_archive(&target).unwrap();
        let (x, y) = (farc_hash(&utf16le("x.bcres")), farc_hash(&utf16le("y.bin")));
        // the table is sorted by hash: which number each has
        let (nx, ny) = if x < y { (0, 1) } else { (1, 0) };
        let line = |n: usize| {
            list.lines()
                .find(|l| l.starts_with(&format!("{n:<10}")))
                .unwrap()
        };
        assert!(
            line(nx).ends_with(&format!("(x.bcres, hash {x:08x})")),
            "{list}"
        );
        assert!(line(ny).ends_with(&format!("(hash {y:08x})")), "{list}");
    }

    fn loose() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.garc");
        std::fs::write(&file, garc_bytes(0x0400, 4, &[vec![(0, b"x".to_vec(), 0)]])).unwrap();
        (dir, file)
    }

    #[test]
    fn a_refusal_of_a_loose_top_names_the_users_file() {
        use citrustool_archive::testing::sarc_bytes;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("big.sarc");
        std::fs::write(
            &file,
            sarc_bytes(false, 4, &[("a", b"aaaa"), ("b", b"bbbb")]),
        )
        .unwrap();
        let folder = dir.path().join("ex");
        let read = Target::read(&file, None).unwrap();
        extract_archive(&read, &folder, false).unwrap();
        let big = vec![1u8; 40 << 20];
        std::fs::write(folder.join("a"), &big).unwrap();
        std::fs::write(folder.join("b"), &big).unwrap();
        let out = dir.path().join("big2.sarc");
        let target = Target::open(&file, None, Some(&out)).unwrap();
        let text = build_archive(&target, &folder, true, Some(&out), false).unwrap();
        let shown = file.display().to_string();
        assert!(
            text.contains(&format!("refused: {shown}, the SARC")),
            "{text}"
        );
        assert!(!text.contains(STAGED), "{text}");
        assert!(!out.exists());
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
