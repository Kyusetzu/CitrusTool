//! A GARC of a project to a folder of numbered files and back: each sub-file is written as its
//! plain bytes (LZ10 and LZ11 unpacked) under the name the explorer gives it (`0012`, `0012.1`), and a
//! folder made that way goes back with a dry run first. Only what differs is written, packed
//! again where the archive packs it, in one rewrite of the archive that keeps its original once.
//!
//! With packs, an entry that holds a pack also gets a folder `<name>.members/<n>` with the pack's
//! members. Such an entry file is derived: the members are what a change goes through, and the
//! entry file must still hold the pack as it was (or as the members rebuild it) or it is refused.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use citrus_core::output::Cancel;
use citrustool_archive::members::{self, Keep, MAX_MEMBER, write_many_keeping};
use citrustool_archive::wrap;
use citrustool_archive::{Address, Garc, pack, read_sub, rebuild_pack, rebuilt_len};

/// The folder of a pack entry's members is named after it with this suffix.
pub const MEMBERS: &str = ".members";

/// What [`to_folder`] wrote.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Exported {
    pub files: usize,
    /// Pack members written (to `<name>.members/`), beside their entries.
    pub members: usize,
}

/// What a folder would change in its archive, or changed once applied.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderImport {
    /// The entries (file names) whose content differs, in name order; a pack member is
    /// `<entry>::<n>`.
    pub changes: Vec<String>,
    /// Files that cannot go in, with why.
    pub refused: Vec<(String, String)>,
    /// Entry files that hold what the archive holds already.
    pub unchanged: usize,
    /// Pack member files that hold what the pack holds already.
    pub members_unchanged: usize,
    /// Entry files of the folder written again after the archive changed (their pack changed
    /// through its members), so the folder keeps matching the archive.
    pub refreshed: usize,
    /// Entry files that could not be refreshed, with why.
    pub refresh_failed: Vec<(String, String)>,
    /// How many entries were written (0 for a dry run).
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

/// The GARC `path` of the project at `root`, opened with its tables; refused when it is no
/// path inside the project ([`members::inside`]) or no GARC.
fn open(root: &Path, path: &str) -> Result<(BufReader<File>, Garc)> {
    let full = members::inside(root, path)?;
    let mut r = BufReader::new(File::open(&full).with_context(|| path.to_string())?);
    let g = citrustool_archive::read_tables(&mut r).with_context(|| path.to_string())?;
    Ok((r, g))
}

/// Plain bytes of stored ones: LZ10 or LZ11 unpacked (strictly judged), else as they are; and
/// whether they were packed.
fn plain(stored: Vec<u8>) -> Result<(Vec<u8>, bool)> {
    if wrap::detect(&stored).is_none() {
        return Ok((stored, false));
    }
    let (wrap, plain) = wrap::unwrap(&stored)?;
    Ok((plain, wrap.is_some()))
}

/// Writes every sub-file of the GARC `path` into `out` (new or empty, outside the project) as
/// its plain bytes; with `packs`, a pack's members go to `<name>.members/<n>` too.
pub fn to_folder(
    root: &Path,
    path: &str,
    out: &Path,
    packs: bool,
    cancel: &Cancel,
) -> Result<Exported> {
    let (r, g) = open(root, path)?;
    write_folder(r, &g, out, packs, cancel, Some(root))
}

/// [`to_folder`] for a loose GARC at `file` (outside any project), only read.
pub fn file_to_folder(file: &Path, out: &Path, packs: bool, cancel: &Cancel) -> Result<Exported> {
    let mut r = BufReader::new(File::open(file).with_context(|| file.display().to_string())?);
    let g = citrustool_archive::read_tables(&mut r).with_context(|| file.display().to_string())?;
    write_folder(r, &g, out, packs, cancel, None)
}

/// Writes the sub-files of `g` (read from `r`) into `out`, refused inside the project at
/// `project` when there is one.
fn write_folder(
    mut r: BufReader<File>,
    g: &Garc,
    out: &Path,
    packs: bool,
    cancel: &Cancel,
    project: Option<&Path>,
) -> Result<Exported> {
    let names = entry_names(g);
    // refused before anything is written: no half folder
    if let Some((name, _)) = names
        .iter()
        .find(|(_, (e, s))| g.sub(*e, *s).is_some_and(|sub| sub.length > MAX_MEMBER))
    {
        bail!("entry {name} is larger than 64 MiB");
    }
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
    for (name, (e, s)) in names {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let (bytes, _) = plain(read_sub(&mut r, g, e, s)?)?;
        std::fs::write(out.join(&name), &bytes).with_context(|| name.clone())?;
        done.files += 1;
        if let Some(p) = pack(&bytes).filter(|_| packs) {
            let dir = out.join(format!("{name}{MEMBERS}"));
            std::fs::create_dir(&dir).with_context(|| name.clone())?;
            for (m, range) in p.members.iter().enumerate() {
                std::fs::write(dir.join(m.to_string()), &bytes[range.clone()])
                    .with_context(|| format!("{name}{MEMBERS}/{m}"))?;
                done.members += 1;
            }
        }
    }
    Ok(done)
}

/// What the folder `dir` (made by [`to_folder`]) changes in the GARC `path`; with `apply` the
/// changes are written. A file named after no entry, larger than 64 MiB, or holding bytes that
/// would read as LZ11 in an entry stored plain is refused; nothing is written then.
pub fn from_folder(
    root: &Path,
    path: &str,
    dir: &Path,
    apply: bool,
    cancel: &Cancel,
) -> Result<FolderImport> {
    from_folder_keeping(root, path, dir, apply, cancel, Keep::Original)
}

/// [`from_folder`], keeping the archive's original as `keep` says.
pub fn from_folder_keeping(
    root: &Path,
    path: &str,
    dir: &Path,
    apply: bool,
    cancel: &Cancel,
    keep: Keep,
) -> Result<FolderImport> {
    let (mut r, g) = open(root, path)?;
    let names: BTreeMap<String, (usize, usize)> = entry_names(&g).into_iter().collect();
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .with_context(|| dir.display().to_string())?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with('.'))
        .collect();
    files.sort();
    let mut report = FolderImport::default();
    let mut replace = BTreeMap::new();
    // member folders: entry name -> (sub-file, member files)
    let mut folders: BTreeMap<String, PathBuf> = BTreeMap::new();
    for e in std::fs::read_dir(dir)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if e.file_type().is_ok_and(|t| t.is_dir())
            && !name.starts_with('.')
            && let Some(entry) = name.strip_suffix(MEMBERS)
        {
            folders.insert(entry.to_string(), e.path());
        }
    }
    // the member files that differ: bytes are read only when they are used
    let mut member_files: BTreeMap<(usize, usize), BTreeMap<usize, PathBuf>> = BTreeMap::new();
    // entry files rewritten after a write, so the folder keeps matching the archive
    let mut refresh: Vec<(String, (usize, usize))> = Vec::new();
    for (entry, folder) in &folders {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let label = format!("{entry}{MEMBERS}");
        let Some(&(e, s)) = names.get(entry) else {
            report
                .refused
                .push((label, "no entry of the archive has this name".into()));
            continue;
        };
        if g.sub(e, s).is_some_and(|sub| sub.length > MAX_MEMBER) {
            report.refused.push((label, "larger than 64 MiB".into()));
            continue;
        }
        let (now, _) = plain(read_sub(&mut r, &g, e, s)?)?;
        let Some(p) = pack(&now) else {
            report
                .refused
                .push((label, "this entry holds no pack".into()));
            continue;
        };
        let mut files: Vec<_> = std::fs::read_dir(folder)?
            .flatten()
            .map(|f| (f.file_name().to_string_lossy().into_owned(), f))
            .filter(|(n, _)| !n.starts_with('.'))
            .collect();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        let mut changed = BTreeMap::new();
        for (n, f) in files {
            let at = format!("{label}/{n}");
            let member = n
                .parse::<usize>()
                .ok()
                .filter(|m| m.to_string() == n && f.file_type().is_ok_and(|t| t.is_file()));
            let Some(m) = member else {
                report
                    .refused
                    .push((at, "no member of the pack has this name".into()));
                continue;
            };
            let Some(range) = p.members.get(m) else {
                report
                    .refused
                    .push((at, "no member of the pack has this number".into()));
                continue;
            };
            if f.metadata()?.len() > MAX_MEMBER {
                report.refused.push((at, "larger than 64 MiB".into()));
                continue;
            }
            let new = std::fs::read(f.path()).with_context(|| at.clone())?;
            if new == now[range.clone()] {
                report.members_unchanged += 1;
            } else {
                report.changes.push(format!("{entry}::{m}"));
                changed.insert(m, f.path());
            }
        }
        if !changed.is_empty() {
            // sized before anything is read or built: each member is bounded, their sum is not
            let mut lens = BTreeMap::new();
            for (m, f) in &changed {
                lens.insert(*m, std::fs::metadata(f)?.len());
            }
            if rebuilt_len(&p, &lens) > MAX_MEMBER {
                report.refused.push((
                    label,
                    "the pack these members make would be larger than 64 MiB".into(),
                ));
                continue;
            }
            // the entry file beside the folder must still be the pack, or what the members make
            let file = dir.join(entry);
            if let Ok(held) = std::fs::read(&file) {
                let rebuilt = || -> Result<Vec<u8>> {
                    let mut bytes = BTreeMap::new();
                    for (m, f) in &changed {
                        bytes.insert(*m, std::fs::read(f)?);
                    }
                    Ok(rebuild_pack(&now, &p, &bytes))
                };
                if held != now && held != rebuilt()? {
                    report.refused.push((
                        entry.clone(),
                        format!(
                            "differs from the pack although {label} is present: change the members, or remove the folder to replace the whole pack"
                        ),
                    ));
                    continue;
                }
            }
            refresh.push((entry.clone(), (e, s)));
            member_files.insert((e, s), changed);
        }
    }
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .with_context(|| dir.display().to_string())?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with('.'))
        .collect();
    files.sort();
    for name in files {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let Some(&(e, s)) = names.get(&name) else {
            report
                .refused
                .push((name, "no entry of the archive has this name".into()));
            continue;
        };
        let file = dir.join(&name);
        if std::fs::metadata(&file)?.len() > MAX_MEMBER
            || g.sub(e, s).is_some_and(|sub| sub.length > MAX_MEMBER)
        {
            report.refused.push((name, "larger than 64 MiB".into()));
            continue;
        }
        let new = std::fs::read(&file).with_context(|| name.clone())?;
        let (now, packed) = plain(read_sub(&mut r, &g, e, s)?)?;
        if folders.contains_key(&name) {
            // derived from its members: judged above when they changed
            if new == now {
                // an entry whose members change is not unchanged
                if !member_files.contains_key(&(e, s)) {
                    report.unchanged += 1;
                }
            } else if !member_files.contains_key(&(e, s))
                && !report.refused.iter().any(|(n, _)| *n == name)
            {
                let why = format!(
                    "differs from the pack although {name}{MEMBERS} is present: change the members, or remove the folder to replace the whole pack"
                );
                report.refused.push((name, why));
            }
        } else if new == now {
            report.unchanged += 1;
        } else if let Some(w) = wrap::detect(&new).filter(|_| !packed) {
            report.refused.push((
                name,
                format!(
                    "it would read as {}-packed; this entry is stored plain",
                    w.name()
                ),
            ));
        } else {
            report.changes.push(name);
            // a dry run keeps no bytes
            if apply {
                replace.insert((e, s), new);
            }
        }
    }
    drop(r);
    report.changes.sort();
    if apply && report.refused.is_empty() && !(replace.is_empty() && member_files.is_empty()) {
        let mut member_replace: BTreeMap<(usize, usize), BTreeMap<usize, Vec<u8>>> =
            BTreeMap::new();
        for (at, files) in &member_files {
            let mut bytes = BTreeMap::new();
            for (m, f) in files {
                bytes.insert(
                    *m,
                    std::fs::read(f).with_context(|| f.display().to_string())?,
                );
            }
            member_replace.insert(*at, bytes);
        }
        report.written = write_many_keeping(root, path, &replace, &member_replace, keep)?;
        // the archive is written: the entry files whose packs changed through their members
        // follow it, so the folder still matches (never through a link)
        for (name, (e, s)) in refresh {
            let file = dir.join(&name);
            let done = (|| -> Result<()> {
                if !std::fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file()) {
                    bail!("it is not a plain file in the folder");
                }
                let (r2, g2) = open(root, path)?;
                std::fs::write(&file, read_all(r2, &g2, e, s)?)?;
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

fn read_all(mut r: BufReader<File>, g: &Garc, e: usize, s: usize) -> Result<Vec<u8>> {
    Ok(plain(read_sub(&mut r, g, e, s)?)?.0)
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
}
