//! A container of a project (any of them: a GARC, a pack, a SARC, a NARC, a DARC, as a top
//! file or as a member at any depth) to a folder and back: each member is written as its plain
//! bytes (LZ10, LZ11 and Yaz0 unpacked) under its segment (`0012`, `0012.1`, `3`,
//! `message/b.msbt`), and a folder made that way goes back with a dry run first. Only what
//! differs is written, packed again where the container packs it, in one rewrite of the top file
//! that keeps its original once.
//!
//! With nested containers, a member that holds a container also gets a folder
//! `<name>.members/` with its members, at every level. Such a member file is derived: the
//! members are what a change goes through, and the file must still hold the container as it was
//! (or as the members rebuild it) or it is refused.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use citrus_core::output::Cancel;
use citrustool_archive::container::{self, Kind, MAX_DEPTH, Member};
use citrustool_archive::members::{self, Keep, MAX_MEMBER};
use citrustool_archive::wrap::{self, Wrap};
use citrustool_archive::{Address, Garc, address, pack, rebuild_pack, rebuilt_len};

/// The folder of a container member's members is named after it with this suffix.
pub const MEMBERS: &str = ".members";

/// What [`to_folder`] wrote.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Exported {
    pub files: usize,
    /// Members of nested containers written (to `<name>.members/`), beside their containers.
    pub members: usize,
    /// How many of those are pack members.
    pub in_packs: usize,
}

/// What a folder would change in its container, or changed once applied.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderImport {
    /// The members (by address below the container) whose content differs, in name order; a
    /// nested member is `<member>::<member>`.
    pub changes: Vec<String>,
    /// How many of the nested ones are pack members.
    pub in_packs: usize,
    /// Files that cannot go in, with why.
    pub refused: Vec<(String, String)>,
    /// Member files of the container itself that hold what it holds already.
    pub unchanged: usize,
    /// Member files of nested containers that hold what they hold already.
    pub members_unchanged: usize,
    /// Member files of the folder written again after the container changed (a container
    /// changed through its members), so the folder keeps matching it.
    pub refreshed: usize,
    /// Member files that could not be refreshed, with why.
    pub refresh_failed: Vec<(String, String)>,
    /// How many of the container's own members were written (0 for a dry run).
    pub written: usize,
}

fn cancelled() -> anyhow::Error {
    citrus_core::extract::ExtractError::Cancelled.into()
}

/// The name of every sub-file of `g` with its entry and sub-file, as the explorer names them.
pub fn entry_names(g: &Garc) -> Vec<(String, (usize, usize))> {
    let mut out = Vec::new();
    for (e, entry) in g.entries.iter().enumerate() {
        for s in 0..entry.subs.len() {
            let at = citrustool_archive::format(&Address {
                file: String::new(),
                entry: e,
                sub: s,
                member: None,
            });
            out.push((at.trim_start_matches("::").to_string(), (e, s)));
        }
    }
    out
}

/// How a member's stored bytes are read.
type ReadMember<'a> = Box<dyn FnMut(&Member) -> Result<Vec<u8>> + 'a>;

/// A container being read: its kind, members, padding and how a member's stored bytes are read.
struct Level<'a> {
    kind: Kind,
    members: Vec<Member>,
    padding: usize,
    read: ReadMember<'a>,
}

impl Level<'_> {
    /// The container at `address` under `root` ([`members::open_container`]).
    fn open(root: &Path, address: &str) -> Result<Level<'static>> {
        // the archive crate's errors name the address already
        let mut c = members::open_container(root, address)?;
        let (kind, padding) = (c.kind, c.padding);
        let members = std::mem::take(&mut c.members);
        Ok(Level {
            kind,
            members,
            padding,
            read: Box::new(move |m| Ok(c.stored(m)?)),
        })
    }

    /// The `kind` container held in `plain`.
    fn of(kind: Kind, plain: &[u8]) -> Result<Level<'_>> {
        let members = container::list(kind, &mut std::io::Cursor::new(plain), plain.len() as u64)?;
        let padding = container::padding(kind, &members);
        Ok(Level {
            kind,
            members,
            padding,
            read: Box::new(move |m: &Member| {
                Ok(plain[m.range.start as usize..m.range.end as usize].to_vec())
            }),
        })
    }

    /// The plain bytes of `m` and how it is packed (no more than 64 MiB unpacked).
    fn plain(&mut self, m: &Member) -> Result<(Option<Wrap>, Vec<u8>)> {
        if m.len() > MAX_MEMBER {
            bail!("{} is larger than 64 MiB", m.segment);
        }
        let stored = (self.read)(m)?;
        let Some(w) = container::member_wrap(self.padding, &stored) else {
            return Ok((None, stored));
        };
        if wrap::plain_len(&stored).unwrap_or(0) > MAX_MEMBER {
            bail!("{} unpacks to more than 64 MiB", m.segment);
        }
        Ok((Some(w), wrap::unpack(w, &stored)?))
    }

    /// The members an address can name (a name with `::` cannot be told from two levels).
    fn shown(&self) -> Vec<Member> {
        self.members
            .iter()
            .filter(|m| m.is_addressable())
            .cloned()
            .collect()
    }
}

/// Refuses member names that cannot be files of a folder made here and read back the same: a
/// path that leaves the folder or is not plain (`..`, `.`, an empty part, a backslash, a part
/// starting with `.`, which a build skips), one that ends like a members folder, one named
/// twice, or a file that another member's path needs as a folder. `at` names the container.
fn check_names(members: &[Member], at: &str) -> Result<()> {
    let mut files = BTreeSet::new();
    for m in members {
        let name = &m.segment;
        let bad = name.contains('\\')
            || name.contains(address::JOIN)
            || name.starts_with('/')
            || name
                .split('/')
                .any(|c| c.is_empty() || c.starts_with('.') || c.ends_with(MEMBERS));
        if bad {
            bail!("{at}: the member {name:?} cannot be written to a folder");
        }
        if !files.insert(name.as_str()) {
            bail!("{at}: the member {name:?} is named twice");
        }
    }
    for name in &files {
        let mut up = *name;
        while let Some((parent, _)) = up.rsplit_once('/') {
            if files.contains(parent) {
                bail!("{at}: the member {parent:?} is also a folder of {name:?}");
            }
            up = parent;
        }
    }
    Ok(())
}

/// Writes every member of the container `address` (a top file or a member, project-relative)
/// into `out` (new or empty, outside the project) as its plain bytes; with `nested`, a member
/// holding a container also gets its members in `<name>.members/`, at every level.
pub fn to_folder(
    root: &Path,
    address: &str,
    out: &Path,
    nested: bool,
    cancel: &Cancel,
) -> Result<Exported> {
    write_folder(root, address, out, nested, cancel, Some(root))
}

/// [`to_folder`] for a loose container at `file` (outside any project), only read.
pub fn file_to_folder(file: &Path, out: &Path, nested: bool, cancel: &Cancel) -> Result<Exported> {
    let root = file.parent().context("no folder")?;
    let name = file
        .file_name()
        .and_then(|n| n.to_str())
        .context("no file name")?;
    write_folder(root, name, out, nested, cancel, None)
}

/// [`to_folder`] for the container `address` of a loose file under `root` (not a project).
pub fn loose_to_folder(
    root: &Path,
    address: &str,
    out: &Path,
    nested: bool,
    cancel: &Cancel,
) -> Result<Exported> {
    write_folder(root, address, out, nested, cancel, None)
}

/// Writes the members of the container `address` into `out`, refused inside the project at
/// `project` when there is one.
fn write_folder(
    root: &Path,
    address: &str,
    out: &Path,
    nested: bool,
    cancel: &Cancel,
    project: Option<&Path>,
) -> Result<Exported> {
    let mut level = Level::open(root, address)?;
    let shown = level.shown();
    // refused before anything is written: no half folder
    if let Some(m) = shown.iter().find(|m| m.len() > MAX_MEMBER) {
        bail!("entry {} is larger than 64 MiB", m.segment);
    }
    check_names(&shown, address)?;
    // checked before anything is made: a folder that does not exist yet is judged by the
    // folders above it
    if let Some(root) = project
        && citrus_core::output::lies_inside(root, out)?
    {
        bail!(
            "{} lies inside the project: choose a folder elsewhere",
            out.display()
        );
    }
    if out.exists() {
        if std::fs::read_dir(out)?.next().is_some() {
            bail!(
                "{} is not empty: choose a new or empty folder",
                out.display()
            );
        }
    } else {
        std::fs::create_dir_all(out).with_context(|| out.display().to_string())?;
    }
    let mut done = Exported::default();
    let depth = address::split(address).map_or(0, |p| p.segments.len());
    write_level(
        &mut level, &shown, out, address, nested, depth, cancel, &mut done, true,
    )?;
    Ok(done)
}

/// Writes `shown` (members of `level`, the container `at` that many levels deep) into `dir`.
#[allow(clippy::too_many_arguments)]
fn write_level(
    level: &mut Level,
    shown: &[Member],
    dir: &Path,
    at: &str,
    nested: bool,
    depth: usize,
    cancel: &Cancel,
    done: &mut Exported,
    top: bool,
) -> Result<()> {
    for m in shown {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let here = format!("{at}{}{}", address::JOIN, m.segment);
        let (_, bytes) = level.plain(m).with_context(|| here.clone())?;
        let file = dir.join(&m.segment);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).with_context(|| m.segment.clone())?;
        }
        std::fs::write(&file, &bytes).with_context(|| m.segment.clone())?;
        if top {
            done.files += 1;
        } else {
            done.members += 1;
            done.in_packs += usize::from(level.kind == Kind::Pack);
        }
        let inner = container::detect(&bytes, bytes.len() as u64);
        if let Some(kind) = inner.filter(|_| nested && depth + 1 < MAX_DEPTH) {
            let mut below = Level::of(kind, &bytes).with_context(|| here.clone())?;
            let inner_shown = below.shown();
            check_names(&inner_shown, &here)?;
            let sub = dir.join(format!("{}{MEMBERS}", m.segment));
            std::fs::create_dir(&sub).with_context(|| m.segment.clone())?;
            write_level(
                &mut below,
                &inner_shown,
                &sub,
                &here,
                nested,
                depth + 1,
                cancel,
                done,
                false,
            )?;
        }
    }
    Ok(())
}

/// What the folder `dir` (made by [`to_folder`]) changes in the container `address`; with
/// `apply` the changes are written. A file named after no member, larger than 64 MiB, or holding
/// bytes that would read as packed in a member stored plain is refused; nothing is written then.
pub fn from_folder(
    root: &Path,
    address: &str,
    dir: &Path,
    apply: bool,
    cancel: &Cancel,
) -> Result<FolderImport> {
    from_folder_keeping(root, address, dir, apply, cancel, Keep::Original)
}

/// The files and members folders of a folder level, by member segment: plain files (not
/// starting with `.`), and for a named container its subfolders' files too.
struct Found {
    files: Vec<(String, PathBuf)>,
    folders: BTreeMap<String, PathBuf>,
}

fn found(dir: &Path, named: bool) -> Result<Found> {
    fn walk(dir: &Path, prefix: &str, named: bool, out: &mut Found) -> Result<()> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .with_context(|| dir.display().to_string())?
            .flatten()
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let rel = format!("{prefix}{name}");
            // links are not followed: a refresh never writes through one
            let Ok(t) = e.file_type() else {
                continue;
            };
            if t.is_file() {
                out.files.push((rel, e.path()));
            } else if t.is_dir() {
                if let Some(member) = rel.strip_suffix(MEMBERS) {
                    out.folders.insert(member.to_string(), e.path());
                } else if named {
                    walk(&e.path(), &format!("{rel}/"), named, out)?;
                }
            }
        }
        Ok(())
    }
    let mut out = Found {
        files: Vec::new(),
        folders: BTreeMap::new(),
    };
    walk(dir, "", named, &mut out)?;
    out.files.sort();
    Ok(out)
}

/// What [`import`] gathers over every level.
struct Gather {
    report: FolderImport,
    /// The member files to write, by full address (read again when they are written).
    writes: BTreeMap<String, PathBuf>,
    /// The member files of containers changed through their members, by full address.
    refresh: Vec<(String, PathBuf, String)>,
    apply: bool,
}

/// [`from_folder`], keeping the top file's original as `keep` says.
pub fn from_folder_keeping(
    root: &Path,
    address: &str,
    dir: &Path,
    apply: bool,
    cancel: &Cancel,
    keep: Keep,
) -> Result<FolderImport> {
    let mut level = Level::open(root, address)?;
    let mut g = Gather {
        report: FolderImport::default(),
        writes: BTreeMap::new(),
        refresh: Vec::new(),
        apply,
    };
    let depth = address::split(address).map_or(0, |p| p.segments.len());
    import(&mut level, address, "", "", dir, depth, cancel, &mut g)?;
    drop(level);
    let Gather {
        mut report,
        writes,
        refresh,
        ..
    } = g;
    report.changes.sort();
    if apply && report.refused.is_empty() && !writes.is_empty() {
        let mut bytes = BTreeMap::new();
        for (at, file) in &writes {
            bytes.insert(
                at.clone(),
                std::fs::read(file).with_context(|| file.display().to_string())?,
            );
        }
        report.written = members::write_all(root, &bytes, keep, &wrap::no_progress)?;
        // the container is written: the member files whose containers changed through their
        // members follow it, so the folder still matches (never through a link)
        for (name, file, at) in refresh {
            let done = (|| -> Result<()> {
                if !std::fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file()) {
                    bail!("it is not a plain file in the folder");
                }
                std::fs::write(&file, members::read(root, &at)?)?;
                Ok(())
            })();
            match done {
                Ok(()) => report.refreshed += 1,
                Err(err) => report.refresh_failed.push((name, format!("{err:#}"))),
            }
        }
    }
    Ok(report)
}

/// The numbered members of the pack `at` that `writes` write directly, with their files.
fn direct<'a>(writes: &'a BTreeMap<String, PathBuf>, at: &str) -> Vec<(usize, &'a PathBuf)> {
    let below = format!("{at}{}", address::JOIN);
    writes
        .range(below.clone()..)
        .take_while(|(n, _)| n.starts_with(&below))
        .filter_map(|(n, f)| Some((address::number(&n[below.len()..])?, f)))
        .collect()
}

/// Compares the folder `dir` (shown as `shown`, `""` at the top) with the members of `level`,
/// the container `at` (`depth` levels deep, named `rel` below the container worked on), into
/// `g`. True when something below changes.
#[allow(clippy::too_many_arguments)]
fn import(
    level: &mut Level,
    at: &str,
    rel: &str,
    shown: &str,
    dir: &Path,
    depth: usize,
    cancel: &Cancel,
    g: &mut Gather,
) -> Result<bool> {
    let top = rel.is_empty();
    let named = matches!(level.kind, Kind::Sarc | Kind::Narc | Kind::Darc);
    let here = found(dir, named)?;
    let members: BTreeMap<String, Member> = level
        .shown()
        .into_iter()
        .map(|m| (m.segment.clone(), m))
        .collect();
    let mut changed_below: BTreeSet<String> = BTreeSet::new();
    let mut any = false;
    for (name, folder) in &here.folders {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let label = format!("{shown}{name}{MEMBERS}");
        let Some(m) = members.get(name) else {
            g.report
                .refused
                .push((label, "no entry of the archive has this name".into()));
            continue;
        };
        if m.len() > MAX_MEMBER {
            g.report.refused.push((label, "larger than 64 MiB".into()));
            continue;
        }
        let (_, now) = level.plain(m)?;
        let inner = container::detect(&now, now.len() as u64).filter(|_| depth + 1 < MAX_DEPTH);
        let Some(kind) = inner else {
            let what = if top { "this entry" } else { "this member" };
            g.report
                .refused
                .push((label, format!("{what} holds no container")));
            continue;
        };
        let member_at = format!("{at}{}{name}", address::JOIN);
        let member_rel = format!("{rel}{name}{}", address::JOIN);
        let mut below = Level::of(kind, &now)?;
        let changed = import(
            &mut below,
            &member_at,
            &member_rel,
            &format!("{label}/"),
            folder,
            depth + 1,
            cancel,
            g,
        )?;
        drop(below);
        if !changed {
            continue;
        }
        // sized before anything is built: each member is bounded, a pack's sum is not
        if kind == Kind::Pack
            && let Some(p) = pack(&now)
        {
            let mut lens = BTreeMap::new();
            for (m, file) in direct(&g.writes, &member_at) {
                lens.insert(m, std::fs::metadata(file)?.len());
            }
            if rebuilt_len(&p, &lens) > MAX_MEMBER {
                g.report.refused.push((
                    label,
                    "the pack these members make would be larger than 64 MiB".into(),
                ));
                g.writes.retain(|a, _| !a.starts_with(&member_at));
                continue;
            }
        }
        // the member file beside the folder must still be the container, or what the members
        // make of it
        let file = dir.join(name);
        let file_name = format!("{shown}{name}");
        if let Ok(held) = std::fs::read(&file)
            && held != now
        {
            let rebuilt = || -> Result<Option<Vec<u8>>> {
                let Some(p) = pack(&now).filter(|_| kind == Kind::Pack) else {
                    return Ok(None);
                };
                let mut bytes = BTreeMap::new();
                for (m, f) in direct(&g.writes, &member_at) {
                    bytes.insert(m, std::fs::read(f)?);
                }
                Ok(Some(rebuild_pack(&now, &p, &bytes)))
            };
            if rebuilt()?.is_none_or(|r| r != held) {
                g.report.refused.push((
                    file_name,
                    format!(
                        "differs from the pack although {name}{MEMBERS} is present: change the members, or remove the folder to replace the whole pack"
                    ),
                ));
                continue;
            }
        }
        changed_below.insert(name.clone());
        g.refresh.push((file_name, file, member_at));
        any = true;
    }
    for (name, file) in &here.files {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let file_name = format!("{shown}{name}");
        let Some(m) = members.get(name) else {
            g.report
                .refused
                .push((file_name, "no entry of the archive has this name".into()));
            continue;
        };
        if std::fs::metadata(file)?.len() > MAX_MEMBER || m.len() > MAX_MEMBER {
            g.report
                .refused
                .push((file_name, "larger than 64 MiB".into()));
            continue;
        }
        let new = std::fs::read(file).with_context(|| file_name.clone())?;
        let (packed, now) = level.plain(m)?;
        let count_unchanged = |r: &mut FolderImport| {
            if top {
                r.unchanged += 1;
            } else {
                r.members_unchanged += 1;
            }
        };
        if here.folders.contains_key(name) {
            // derived from its members: judged above when they changed
            if new == now {
                // a member whose members change is not unchanged
                if !changed_below.contains(name) {
                    count_unchanged(&mut g.report);
                }
            } else if !changed_below.contains(name)
                && !g.report.refused.iter().any(|(n, _)| *n == file_name)
            {
                let why = format!(
                    "differs from the pack although {name}{MEMBERS} is present: change the members, or remove the folder to replace the whole pack"
                );
                g.report.refused.push((file_name, why));
            }
        } else if new == now {
            count_unchanged(&mut g.report);
        } else if let Some(w) =
            container::member_wrap(level.padding, &new).filter(|_| packed.is_none())
        {
            g.report.refused.push((
                file_name,
                format!(
                    "it would read as {}-packed; this entry is stored plain",
                    w.name()
                ),
            ));
        } else {
            g.report.changes.push(format!("{rel}{name}"));
            g.report.in_packs += usize::from(!top && level.kind == Kind::Pack);
            // a dry run keeps no bytes: the file is read again when it is written
            if g.apply {
                g.writes
                    .insert(format!("{at}{}{name}", address::JOIN), file.clone());
            }
            any = true;
        }
    }
    Ok(any)
}

#[cfg(test)]
mod tests {
    use super::*;
    use citrustool_archive::testing::{SubSpec, garc_bytes};

    const GARC: &str = "0000/romfs/a/0/0/1";

    fn one(bytes: Vec<u8>) -> Vec<SubSpec> {
        vec![(0, bytes, 0)]
    }

    fn project() -> (tempfile::TempDir, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        let garc = garc_bytes(
            0x0400,
            4,
            &[
                one(b"first".to_vec()),
                one(citrustool_archive::lz11::compress(&[7u8; 300])),
                vec![(0, b"zero".to_vec(), 0), (2, b"two".to_vec(), 0)],
            ],
        );
        let full = dir.path().join(GARC);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, &garc).unwrap();
        (dir, garc)
    }

    #[test]
    fn a_folder_goes_out_and_back_with_a_dry_run() {
        let (dir, garc) = project();
        let root = dir.path();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("entries");
        let cancel = Cancel::default();
        assert_eq!(
            to_folder(root, GARC, &folder, false, &cancel)
                .unwrap()
                .files,
            4
        );
        assert_eq!(std::fs::read(folder.join("0001")).unwrap(), [7u8; 300]);
        assert_eq!(std::fs::read(folder.join("0002.1")).unwrap(), b"two");
        // unchanged: nothing would change
        let dry = from_folder(root, GARC, &folder, false, &cancel).unwrap();
        assert_eq!((dry.changes.len(), dry.unchanged), (0, 4));
        std::fs::write(folder.join("0000"), b"FIRST, longer").unwrap();
        std::fs::write(folder.join("0001"), [8u8; 300]).unwrap();
        std::fs::write(folder.join("0002.1"), b"TWO").unwrap();
        std::fs::write(folder.join("9999"), b"stray").unwrap();
        let dry = from_folder(root, GARC, &folder, false, &cancel).unwrap();
        assert_eq!(dry.changes, ["0000", "0001", "0002.1"]);
        assert_eq!(dry.refused.len(), 1);
        assert_eq!(
            std::fs::read(root.join(GARC)).unwrap(),
            garc,
            "a dry run writes nothing"
        );
        // a refused file stops the write
        let held = from_folder(root, GARC, &folder, true, &cancel).unwrap();
        assert_eq!(held.written, 0);
        assert_eq!(std::fs::read(root.join(GARC)).unwrap(), garc);
        std::fs::remove_file(folder.join("9999")).unwrap();
        let done = from_folder(root, GARC, &folder, true, &cancel).unwrap();
        assert_eq!(done.written, 3);
        let addr = |n: &str| format!("{GARC}::{n}");
        let read = |n: &str| citrustool_archive::members::read(root, &addr(n)).unwrap();
        assert_eq!(read("0000"), b"FIRST, longer");
        assert_eq!(read("0001"), [8u8; 300]);
        assert_eq!(read("0002.1"), b"TWO");
        assert_eq!(read("0002"), b"zero");
        let again = from_folder(root, GARC, &folder, false, &cancel).unwrap();
        assert!(again.changes.is_empty());
    }

    #[test]
    fn pack_members_go_out_and_back_through_their_folder() {
        use citrustool_archive::testing::pack_bytes;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pack = pack_bytes(b"PC", 4, &[b"aaaa", b"bbbb"]);
        let full = root.join(GARC);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, garc_bytes(0x0400, 4, &[one(pack)])).unwrap();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("f");
        let cancel = Cancel::default();
        let done = to_folder(root, GARC, &folder, true, &cancel).unwrap();
        assert_eq!((done.files, done.members), (1, 2));
        std::fs::write(folder.join("0000.members/1"), b"BBBB").unwrap();
        let dry = from_folder(root, GARC, &folder, false, &cancel).unwrap();
        assert_eq!(dry.changes, ["0000::1"]);
        let done = from_folder(root, GARC, &folder, true, &cancel).unwrap();
        assert_eq!(done.written, 1);
        // the folder follows the archive, so a second import changes nothing
        let again = from_folder(root, GARC, &folder, true, &cancel).unwrap();
        assert!(again.changes.is_empty() && again.refused.is_empty());
        let read = |n: &str| citrustool_archive::members::read(root, &format!("{GARC}::{n}"));
        assert_eq!(read("0000::1").unwrap(), b"BBBB");
        assert_eq!(read("0000::0").unwrap(), b"aaaa");
        // a differing entry file beside a changed members folder is refused
        std::fs::write(folder.join("0000.members/0"), b"AAAA").unwrap();
        std::fs::write(folder.join("0000"), b"other").unwrap();
        let held = from_folder(root, GARC, &folder, true, &cancel).unwrap();
        assert_eq!((held.refused.len(), held.written), (1, 0));
    }

    #[cfg(unix)]
    #[test]
    fn the_entry_file_is_refreshed_only_after_a_write_and_never_through_a_link() {
        use citrustool_archive::testing::pack_bytes;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let full = root.join(GARC);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(
            &full,
            garc_bytes(0x0400, 4, &[one(pack_bytes(b"PC", 4, &[b"aaaa", b"bbbb"]))]),
        )
        .unwrap();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("f");
        let cancel = Cancel::default();
        to_folder(root, GARC, &folder, true, &cancel).unwrap();
        // a dry run refreshes nothing
        std::fs::write(folder.join("0000.members/1"), b"BBBB").unwrap();
        let dry = from_folder(root, GARC, &folder, false, &cancel).unwrap();
        assert_eq!(
            (dry.refreshed, dry.members_unchanged, dry.unchanged),
            (0, 1, 0)
        );
        // the entry file is a link: it is left alone and the failure is said
        let kept = out.path().join("kept");
        std::fs::rename(folder.join("0000"), &kept).unwrap();
        std::os::unix::fs::symlink(&kept, folder.join("0000")).unwrap();
        let before = std::fs::read(&kept).unwrap();
        let done = from_folder(root, GARC, &folder, true, &cancel).unwrap();
        assert_eq!(
            (done.written, done.refreshed, done.refresh_failed.len()),
            (1, 0, 1)
        );
        assert_eq!(std::fs::read(&kept).unwrap(), before);
    }

    #[test]
    fn a_dry_run_holds_no_member_bytes_and_an_apply_reads_the_folder_then() {
        use citrustool_archive::testing::pack_bytes;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let full = root.join(GARC);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(
            &full,
            garc_bytes(0x0400, 4, &[one(pack_bytes(b"PC", 4, &[b"aaaa", b"bbbb"]))]),
        )
        .unwrap();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("f");
        let cancel = Cancel::default();
        to_folder(root, GARC, &folder, true, &cancel).unwrap();
        std::fs::write(folder.join("0000.members/1"), b"BBBB").unwrap();
        let dry = from_folder(root, GARC, &folder, false, &cancel).unwrap();
        assert_eq!(
            (dry.changes.as_slice(), dry.written),
            (&["0000::1".to_string()][..], 0)
        );
        // what the dry run saw is not what is written: the folder is read again at the apply
        std::fs::write(folder.join("0000.members/1"), b"CCCC").unwrap();
        from_folder(root, GARC, &folder, true, &cancel).unwrap();
        let read = citrustool_archive::members::read(root, &format!("{GARC}::0000::1"));
        assert_eq!(read.unwrap(), b"CCCC");
    }

    #[cfg(unix)]
    #[test]
    fn a_garc_behind_a_linked_folder_out_of_the_project_is_refused() {
        let (dir, garc) = project();
        let root = dir.path();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("entries");
        to_folder(root, GARC, &folder, false, &Cancel::default()).unwrap();
        std::fs::write(folder.join("0000"), b"changed").unwrap();
        // the archive's folder moved out of the project, a link left in its place
        let elsewhere = tempfile::tempdir().unwrap();
        let moved = elsewhere.path().join("0");
        std::fs::rename(root.join("0000/romfs/a/0/0"), &moved).unwrap();
        std::os::unix::fs::symlink(&moved, root.join("0000/romfs/a/0/0")).unwrap();
        let err = from_folder(root, GARC, &folder, true, &Cancel::default()).unwrap_err();
        assert!(
            format!("{err:#}").contains("outside the project"),
            "{err:#}"
        );
        assert!(
            to_folder(
                root,
                GARC,
                &out.path().join("again"),
                false,
                &Cancel::default()
            )
            .is_err()
        );
        assert_eq!(std::fs::read(moved.join("1")).unwrap(), garc);
    }

    #[test]
    fn a_members_folder_beside_a_large_entry_is_refused_unread() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let big = vec![0u8; (MAX_MEMBER + 1) as usize];
        let full = root.join(GARC);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, garc_bytes(0x0400, 4, &[one(big)])).unwrap();
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(folder.path().join("0000.members")).unwrap();
        std::fs::write(folder.path().join("0000.members/0"), b"x").unwrap();
        let dry = from_folder(root, GARC, folder.path(), false, &Cancel::default()).unwrap();
        assert_eq!(
            dry.refused,
            [("0000.members".to_string(), "larger than 64 MiB".to_string())]
        );
    }

    #[test]
    fn members_that_would_make_the_pack_too_large_are_refused() {
        use citrustool_archive::testing::pack_bytes;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let full = root.join(GARC);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(
            &full,
            garc_bytes(0x0400, 4, &[one(pack_bytes(b"PC", 4, &[b"aaaa", b"bbbb"]))]),
        )
        .unwrap();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("f");
        to_folder(root, GARC, &folder, true, &Cancel::default()).unwrap();
        let big = vec![1u8; 40 << 20];
        std::fs::write(folder.join("0000.members/0"), &big).unwrap();
        std::fs::write(folder.join("0000.members/1"), &big).unwrap();
        let before = std::fs::read(&full).unwrap();
        let done = from_folder(root, GARC, &folder, true, &Cancel::default()).unwrap();
        assert_eq!(done.written, 0);
        assert!(
            done.refused
                .iter()
                .any(|(n, why)| n == "0000.members" && why.contains("64 MiB")),
            "{:?}",
            done.refused
        );
        assert_eq!(std::fs::read(&full).unwrap(), before);
    }

    #[test]
    fn to_folder_wants_an_empty_folder_outside_the_project() {
        let (dir, _) = project();
        let root = dir.path();
        let cancel = Cancel::default();
        assert!(to_folder(root, GARC, &root.join("out"), false, &cancel).is_err());
        assert!(!root.join("out").exists());
        // nothing is made on the way to a refused place
        assert!(to_folder(root, GARC, &root.join("a/b/out"), false, &cancel).is_err());
        assert!(!root.join("a").exists());
        let out = tempfile::tempdir().unwrap();
        std::fs::write(out.path().join("x"), b"x").unwrap();
        assert!(to_folder(root, GARC, out.path(), false, &cancel).is_err());
        assert!(to_folder(root, "0000/romfs/../x", out.path(), false, &cancel).is_err());
        let stopped = Cancel::default();
        stopped.cancel();
        let err = to_folder(root, GARC, &out.path().join("new"), false, &stopped).unwrap_err();
        assert!(crate::is_cancelled(&err));
    }

    #[test]
    fn member_names_that_leave_the_folder_are_refused_before_anything_is_written() {
        use citrustool_archive::testing::sarc_bytes;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let out = tempfile::tempdir().unwrap();
        let cancel = Cancel::default();
        for (i, names) in [
            &["../evil", "ok"][..],
            &["a/./b"],
            &["a", "a/b"],
            &["x.members"],
            &[".hidden"],
        ]
        .iter()
        .enumerate()
        {
            let files: Vec<(&str, &[u8])> = names.iter().map(|n| (*n, &b"data"[..])).collect();
            let file = format!("s{i}.sarc");
            std::fs::write(root.join(&file), sarc_bytes(false, 4, &files)).unwrap();
            let to = out.path().join(format!("o{i}"));
            let err = to_folder(root, &file, &to, true, &cancel).unwrap_err();
            assert!(format!("{err:#}").contains("member"), "{names:?}: {err:#}");
            assert!(!to.exists(), "{names:?}: nothing made");
        }
        assert!(!out.path().join("evil").exists());
        // a nested container's names are checked as well, before its folder is written
        let inner = sarc_bytes(false, 4, &[("../up", b"x")]);
        let outer = sarc_bytes(false, 4, &[("in.sarc", &inner)]);
        std::fs::write(root.join("n.sarc"), outer).unwrap();
        let to = out.path().join("n");
        assert!(to_folder(root, "n.sarc", &to, true, &cancel).is_err());
        assert!(!out.path().join("up").exists());
        assert!(!to.join("in.sarc.members").exists());
    }
}
