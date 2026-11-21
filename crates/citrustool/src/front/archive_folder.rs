//! A GARC of a project to a folder of numbered files and back: each sub-file is written as its
//! plain bytes (LZ11 unpacked) under the name the explorer gives it (`0012`, `0012.1`), and a
//! folder made that way goes back with a dry run first. Only what differs is written, packed
//! again where the archive packs it, in one rewrite of the archive that keeps its original once.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use anyhow::{Context, Result, bail};
use citrus_core::output::Cancel;
use citrustool_archive::members::MAX_MEMBER;
use citrustool_archive::{Address, Garc, lz11, read_sub};

/// What a folder would change in its archive, or changed once applied.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderImport {
    /// The entries (file names) whose content differs, in name order.
    pub changes: Vec<String>,
    /// Files that cannot go in, with why.
    pub refused: Vec<(String, String)>,
    /// Files that hold what the archive holds already.
    pub unchanged: usize,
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
/// plain path inside the project or no GARC.
fn open(root: &Path, path: &str) -> Result<(BufReader<File>, Garc)> {
    if path
        .split('/')
        .any(|c| c.is_empty() || c == "." || c == "..")
        || path.contains('\\')
    {
        bail!("{path} is no path inside the project");
    }
    let full = root.join(path);
    if std::fs::symlink_metadata(&full).is_ok_and(|m| m.file_type().is_symlink()) {
        bail!("{path} is a link");
    }
    let mut r = BufReader::new(File::open(&full).with_context(|| path.to_string())?);
    let g = citrustool_archive::read_tables(&mut r).with_context(|| path.to_string())?;
    Ok((r, g))
}

/// Plain bytes of stored ones: LZ11 unpacked (strictly judged), else as they are; and whether
/// they were packed.
fn plain(stored: Vec<u8>) -> Result<(Vec<u8>, bool)> {
    if lz11::is_lz11(&stored) {
        Ok((lz11::decompress(&stored)?, true))
    } else {
        Ok((stored, false))
    }
}

/// Writes every sub-file of the GARC `path` into `out` (new or empty, outside the project) as
/// its plain bytes. Returns how many files were written.
pub fn to_folder(root: &Path, path: &str, out: &Path, cancel: &Cancel) -> Result<usize> {
    let (mut r, g) = open(root, path)?;
    let names = entry_names(&g);
    // refused before anything is written: no half folder
    if let Some((name, _)) = names
        .iter()
        .find(|(_, (e, s))| g.sub(*e, *s).is_some_and(|sub| sub.length > MAX_MEMBER))
    {
        bail!("entry {name} is larger than 64 MiB");
    }
    // checked before anything is made: a folder that does not exist yet is judged by the
    // folders above it
    if citrus_core::output::lies_inside(root, out)? {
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
    let mut written = 0;
    for (name, (e, s)) in names {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let (bytes, _) = plain(read_sub(&mut r, &g, e, s)?)?;
        std::fs::write(out.join(&name), bytes).with_context(|| name.clone())?;
        written += 1;
    }
    Ok(written)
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
        if new == now {
            report.unchanged += 1;
        } else if !packed && lz11::is_lz11(&new) {
            report.refused.push((
                name,
                "it would read as LZ11-packed; this entry is stored plain".into(),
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
    if apply && report.refused.is_empty() && !replace.is_empty() {
        report.written = citrustool_archive::members::write_many(root, path, &replace)?;
    }
    Ok(report)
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
                one(lz11::compress(&[7u8; 300])),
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
        assert_eq!(to_folder(root, GARC, &folder, &cancel).unwrap(), 4);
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
    fn to_folder_wants_an_empty_folder_outside_the_project() {
        let (dir, _) = project();
        let root = dir.path();
        let cancel = Cancel::default();
        assert!(to_folder(root, GARC, &root.join("out"), &cancel).is_err());
        assert!(!root.join("out").exists());
        // nothing is made on the way to a refused place
        assert!(to_folder(root, GARC, &root.join("a/b/out"), &cancel).is_err());
        assert!(!root.join("a").exists());
        let out = tempfile::tempdir().unwrap();
        std::fs::write(out.path().join("x"), b"x").unwrap();
        assert!(to_folder(root, GARC, out.path(), &cancel).is_err());
        assert!(to_folder(root, "0000/romfs/../x", out.path(), &cancel).is_err());
        let stopped = Cancel::default();
        stopped.cancel();
        let err = to_folder(root, GARC, &out.path().join("new"), &stopped).unwrap_err();
        assert!(crate::is_cancelled(&err));
    }
}
