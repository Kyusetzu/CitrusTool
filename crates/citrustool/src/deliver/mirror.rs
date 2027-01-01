//! Mirroring a staged LayeredFS title folder into a destination (AzaharPlus's mods folder, an SD
//! card, a 3DS over FTP) through a [`ModSink`], guarded by the [`record`](super::record).

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use citrus_core::output::Cancel;
use sha2::{Digest, Sha256};

use super::Progress;
use super::record::{ModRecord, Ownership, RECORD, RecordFile, RecordState, ownership};

/// The suffix of a file being written; renamed to its real name once complete.
pub const PART: &str = ".citrustool-part";

/// A destination title folder. Every `rel` is '/'-joined and relative to that folder.
pub trait ModSink {
    /// The file's bytes, none if it does not exist.
    fn read(&mut self, rel: &str) -> io::Result<Option<Vec<u8>>>;
    /// How many files the folder holds, not counting the record.
    fn entries(&mut self) -> io::Result<usize>;
    /// Writes a file under a temporary name and renames it into place.
    fn put(&mut self, rel: &str, data: &[u8]) -> io::Result<()>;
    fn delete(&mut self, rel: &str) -> io::Result<()>;
    /// Removes folders left empty inside the title folder.
    fn remove_empty_dirs(&mut self) -> io::Result<()>;
    /// Removes the whole title folder.
    fn clear(&mut self) -> io::Result<()>;
    /// Where the folder is, for messages.
    fn describe(&self) -> String;
}

/// A title folder on this machine: AzaharPlus's mods folder or an SD card's `luma/titles`.
pub struct LocalSink {
    parent: PathBuf,
    name: String,
    /// An existing folder whose name differs only in case from `name`.
    existing: Option<PathBuf>,
}

impl LocalSink {
    /// The title folder `<parent>/<ID>` (16 uppercase hex), or an existing one whose name matches
    /// in any case.
    pub fn new(parent: &Path, title_id: u64) -> LocalSink {
        let name = format!("{title_id:016X}");
        // folders only, the exact name before one in another case
        let folders: Vec<PathBuf> = fs::read_dir(parent)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.path())
            .collect();
        let named = |path: &&PathBuf, exact: bool| {
            let file = path.file_name().map(|n| n.to_string_lossy().into_owned());
            file.is_some_and(|file| {
                if exact {
                    file == name
                } else {
                    file.eq_ignore_ascii_case(&name)
                }
            })
        };
        let existing = folders
            .iter()
            .find(|path| named(path, true))
            .or_else(|| folders.iter().find(|path| named(path, false)))
            .cloned();
        LocalSink {
            parent: parent.to_path_buf(),
            name,
            existing,
        }
    }

    /// The folder files go to.
    pub fn title_dir(&self) -> PathBuf {
        self.existing
            .clone()
            .unwrap_or_else(|| self.parent.join(&self.name))
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.title_dir().join(rel)
    }
}

impl ModSink for LocalSink {
    fn read(&mut self, rel: &str) -> io::Result<Option<Vec<u8>>> {
        match fs::read(self.path(rel)) {
            Ok(data) => Ok(Some(data)),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err),
        }
    }

    fn entries(&mut self) -> io::Result<usize> {
        let dir = self.title_dir();
        if !dir.is_dir() {
            return Ok(0);
        }
        Ok(files_below(&dir)?
            .into_iter()
            .filter(|rel| rel != RECORD)
            .count())
    }

    fn put(&mut self, rel: &str, data: &[u8]) -> io::Result<()> {
        let target = self.path(rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let part = PathBuf::from(format!("{}{PART}", target.display()));
        fs::write(&part, data)?;
        if cfg!(windows) && target.exists() {
            fs::remove_file(&target)?;
        }
        fs::rename(&part, &target)
    }

    fn delete(&mut self, rel: &str) -> io::Result<()> {
        match fs::remove_file(self.path(rel)) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
            _ => Ok(()),
        }
    }

    fn remove_empty_dirs(&mut self) -> io::Result<()> {
        fn prune(dir: &Path) -> io::Result<bool> {
            let mut empty = true;
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let path = entry.path();
                // a link to a folder is an entry like a file: what is behind it is not ours
                if entry.file_type()?.is_dir() && prune(&path)? {
                    fs::remove_dir(&path)?;
                } else {
                    empty = false;
                }
            }
            Ok(empty)
        }
        let dir = self.title_dir();
        if dir.is_dir() {
            prune(&dir)?;
        }
        Ok(())
    }

    fn clear(&mut self) -> io::Result<()> {
        let dir = self.title_dir();
        if dir.exists() {
            fs::remove_dir_all(&dir)?;
        }
        self.existing = None;
        Ok(())
    }

    fn describe(&self) -> String {
        self.parent.display().to_string()
    }
}

/// Every file below `dir`, '/'-joined and sorted.
pub(crate) fn files_below(dir: &Path) -> io::Result<Vec<String>> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) -> io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            if entry.file_type()?.is_dir() {
                walk(&entry.path(), &rel, out)?;
            } else {
                out.push(rel);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, "", &mut out)?;
    out.sort();
    Ok(out)
}

/// What a mirror did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MirrorSummary {
    pub uploaded: usize,
    pub kept: usize,
    pub deleted: usize,
    /// Bytes uploaded.
    pub bytes: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum MirrorError {
    /// The destination holds something CitrusTool may only replace after the user agreed.
    #[error("{0}")]
    NeedsConfirmation(String),
    #[error("cancelled")]
    Cancelled,
    #[error("{0}")]
    Io(String),
}

fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Mirrors the staged title folder `staged` into `sink`: uploads new and changed files, deletes
/// files no longer part of the mod, and keeps the record up to date. A folder that is not this
/// project's finished transfer is replaced only with `replace`.
pub fn mirror(
    staged: &Path,
    sink: &mut dyn ModSink,
    who: &ModRecord,
    replace: bool,
    progress: &Progress,
    cancel: &Cancel,
) -> Result<MirrorSummary, MirrorError> {
    let io_err = |err: io::Error| MirrorError::Io(format!("{}: {err}", sink_label(who)));
    let mut old = sink
        .read(RECORD)
        .map_err(io_err)?
        .and_then(|data| ModRecord::parse(&String::from_utf8_lossy(&data)));
    let entries = sink.entries().map_err(io_err)?;
    let place = sink.describe();
    let owner = ownership(old.as_ref(), entries, &who.project);
    let blocked = match &owner {
        Ownership::Empty | Ownership::Ours => None,
        Ownership::Foreign { entries } => Some(format!(
            "the mod folder for {} in {place} holds {} that CitrusTool did not write",
            who.title_id,
            super::files_text(*entries)
        )),
        Ownership::OtherProject { title } => Some(format!(
            "the mod folder for {} in {place} was written for {title} from another project",
            who.title_id
        )),
        Ownership::Incomplete => Some(format!(
            "an earlier CitrusTool transfer to the mod folder for {} in {place} did not finish",
            who.title_id
        )),
    };
    if let Some(text) = blocked {
        if !replace {
            return Err(MirrorError::NeedsConfirmation(text));
        }
        sink.clear().map_err(io_err)?;
        old = None;
    }
    let old_files: BTreeMap<String, RecordFile> = old
        .map(|record| {
            record
                .files
                .into_iter()
                .map(|file| (file.path.clone(), file))
                .collect()
        })
        .unwrap_or_default();
    let mut record = ModRecord {
        state: RecordState::Incomplete,
        files: old_files.values().cloned().collect(),
        ..who.clone()
    };
    let names = files_below(staged).map_err(io_err)?;
    // from the first write on the folder is incomplete until the last record is written
    progress.set(0, names.len(), 0);
    sink.put(RECORD, record.to_toml().as_bytes())
        .map_err(io_err)?;

    let total = names.len();
    let mut summary = MirrorSummary::default();
    let mut new_files = Vec::with_capacity(total);
    for (done, rel) in names.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(MirrorError::Cancelled);
        }
        let data = fs::read(staged.join(rel)).map_err(io_err)?;
        let file = RecordFile {
            path: rel.clone(),
            size: data.len() as u64,
            sha256: sha256_hex(&data),
        };
        if old_files.get(rel) == Some(&file) {
            summary.kept += 1;
        } else {
            sink.put(rel, &data).map_err(io_err)?;
            summary.uploaded += 1;
            summary.bytes += file.size;
        }
        new_files.push(file);
        progress.set(done + 1, total, summary.bytes);
    }
    for rel in old_files.keys() {
        if !names.contains(rel) {
            if cancel.is_cancelled() {
                return Err(MirrorError::Cancelled);
            }
            sink.delete(rel).map_err(io_err)?;
            summary.deleted += 1;
        }
    }
    sink.remove_empty_dirs().map_err(io_err)?;
    record.state = RecordState::Complete;
    record.files = new_files;
    sink.put(RECORD, record.to_toml().as_bytes())
        .map_err(io_err)?;
    Ok(summary)
}

/// Takes the mod that `who`'s project put into `sink` away again: the files its record names, and
/// the folder when nothing else is in it. How many files went; none when there is no mod of this
/// project, whatever else is there.
pub fn take_back(
    sink: &mut dyn ModSink,
    who: &ModRecord,
    cancel: &Cancel,
) -> Result<usize, MirrorError> {
    let io_err = |err: io::Error| MirrorError::Io(format!("{}: {err}", sink_label(who)));
    let record = sink
        .read(RECORD)
        .map_err(io_err)?
        .and_then(|data| ModRecord::parse(&String::from_utf8_lossy(&data)))
        .filter(|record| record.project == who.project);
    let Some(mut record) = record else {
        return Ok(0);
    };
    // cut off in between, the folder must not pass for a finished transfer
    record.state = RecordState::Incomplete;
    sink.put(RECORD, record.to_toml().as_bytes())
        .map_err(io_err)?;
    for file in &record.files {
        if cancel.is_cancelled() {
            return Err(MirrorError::Cancelled);
        }
        sink.delete(&file.path).map_err(io_err)?;
    }
    sink.delete(RECORD).map_err(io_err)?;
    sink.remove_empty_dirs().map_err(io_err)?;
    if sink.entries().map_err(io_err)? == 0 {
        sink.clear().map_err(io_err)?;
    }
    Ok(record.files.len())
}

/// The title a transfer is for, as messages name it.
fn sink_label(who: &ModRecord) -> String {
    format!("the mod for {}", who.title_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deliver::record::{ModRecord, RECORD, RecordState};
    use std::fs;

    const ID: u64 = 0x0004_0000_00AB_C000;

    struct Case {
        dir: tempfile::TempDir,
    }

    impl Case {
        fn new() -> Case {
            let case = Case {
                dir: tempfile::tempdir().unwrap(),
            };
            case.stage("romfs/a.txt", b"abc");
            case.stage("romfs/Dir/b.bin", b"bbbb");
            case.stage("code.bin", b"code");
            fs::create_dir_all(case.parent()).unwrap();
            case
        }
        fn staged(&self) -> PathBuf {
            self.dir.path().join("staged")
        }
        fn stage(&self, rel: &str, data: &[u8]) {
            let path = self.staged().join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, data).unwrap();
        }
        fn parent(&self) -> PathBuf {
            self.dir.path().join("mods")
        }
        fn title(&self) -> PathBuf {
            self.parent().join("0004000000ABC000")
        }
        fn who(&self, project: &str) -> ModRecord {
            ModRecord {
                version: 1,
                project: project.into(),
                title: "Game v1.0.0".into(),
                title_id: "0004000000ABC000".into(),
                state: RecordState::Complete,
                files: Vec::new(),
            }
        }
        fn run(&self, project: &str, replace: bool) -> Result<MirrorSummary, MirrorError> {
            self.run_with(project, replace, &Cancel::default())
        }
        fn run_with(
            &self,
            project: &str,
            replace: bool,
            cancel: &Cancel,
        ) -> Result<MirrorSummary, MirrorError> {
            let mut sink = LocalSink::new(&self.parent(), ID);
            mirror(
                &self.staged(),
                &mut sink,
                &self.who(project),
                replace,
                &Progress::default(),
                cancel,
            )
        }
        fn record(&self) -> ModRecord {
            ModRecord::parse(&fs::read_to_string(self.title().join(RECORD)).unwrap()).unwrap()
        }
    }

    #[test]
    fn first_mirror_writes_everything_and_a_complete_record() {
        let case = Case::new();
        let summary = case.run("/p", false).unwrap();
        assert_eq!((summary.uploaded, summary.kept, summary.deleted), (3, 0, 0));
        assert_eq!(fs::read(case.title().join("romfs/a.txt")).unwrap(), b"abc");
        let record = case.record();
        assert_eq!(record.state, RecordState::Complete);
        assert_eq!(record.files.len(), 3);
        let a = record
            .files
            .iter()
            .find(|f| f.path == "romfs/a.txt")
            .unwrap();
        assert_eq!(
            a.sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(a.size, 3);
    }

    #[test]
    fn a_mod_is_taken_back_and_nothing_else() {
        let case = Case::new();
        let back = |project: &str| {
            let mut sink = LocalSink::new(&case.parent(), ID);
            take_back(&mut sink, &case.who(project), &Cancel::default()).unwrap()
        };
        assert_eq!(back("/p"), 0, "nothing there yet");
        case.run("/p", false).unwrap();
        assert_eq!(back("/other"), 0, "another project's mod stays");
        assert!(case.title().join("romfs/a.txt").exists());
        assert_eq!(back("/p"), 3);
        assert!(!case.title().exists());
        // what the user put beside it stays, and no record claims it
        case.run("/p", false).unwrap();
        fs::write(case.title().join("romfs/own.bin"), b"mine").unwrap();
        assert_eq!(back("/p"), 3);
        assert_eq!(files_below(&case.title()).unwrap(), ["romfs/own.bin"]);
        // one cut off is no finished transfer, and a second try ends it
        fs::remove_dir_all(case.title()).unwrap();
        case.run("/p", false).unwrap();
        let stop = Cancel::default();
        stop.cancel();
        let mut sink = LocalSink::new(&case.parent(), ID);
        let err = take_back(&mut sink, &case.who("/p"), &stop).unwrap_err();
        assert!(matches!(err, MirrorError::Cancelled));
        assert_eq!(case.record().state, RecordState::Incomplete);
        assert_eq!(back("/p"), 3);
        assert!(!case.title().exists());
    }

    #[test]
    fn second_mirror_uploads_only_changes() {
        let case = Case::new();
        case.run("/p", false).unwrap();
        case.stage("romfs/a.txt", b"xyz");
        fs::remove_file(case.staged().join("code.bin")).unwrap();
        let summary = case.run("/p", false).unwrap();
        assert_eq!((summary.uploaded, summary.kept, summary.deleted), (1, 1, 1));
        assert!(!case.title().join("code.bin").exists());
        assert_eq!(fs::read(case.title().join("romfs/a.txt")).unwrap(), b"xyz");
    }

    #[test]
    fn foreign_folder_needs_confirmation() {
        let case = Case::new();
        fs::create_dir_all(case.title().join("romfs")).unwrap();
        fs::write(case.title().join("romfs/x.bin"), b"x").unwrap();
        let err = case.run("/p", false).unwrap_err();
        assert!(
            matches!(&err, MirrorError::NeedsConfirmation(text) if text.contains("did not write")),
            "{err}"
        );
        assert!(case.title().join("romfs/x.bin").exists());
        assert!(!case.title().join(RECORD).exists());
        case.run("/p", true).unwrap();
        assert!(!case.title().join("romfs/x.bin").exists());
        assert!(case.title().join("romfs/a.txt").exists());
    }

    #[test]
    fn other_project_needs_confirmation() {
        let case = Case::new();
        case.run("/other", false).unwrap();
        let err = case.run("/p", false).unwrap_err();
        assert!(
            matches!(&err, MirrorError::NeedsConfirmation(text) if text.contains("Game v1.0.0") && text.contains("another project")),
            "{err}"
        );
        case.run("/p", true).unwrap();
        assert_eq!(case.record().project, "/p");
    }

    #[test]
    fn cancel_leaves_an_incomplete_record() {
        let case = Case::new();
        let cancel = Cancel::default();
        cancel.cancel();
        assert!(matches!(
            case.run_with("/p", false, &cancel),
            Err(MirrorError::Cancelled)
        ));
        assert_eq!(case.record().state, RecordState::Incomplete);
        let err = case.run("/p", false).unwrap_err();
        assert!(
            matches!(&err, MirrorError::NeedsConfirmation(text) if text.contains("did not finish")),
            "{err}"
        );
    }

    #[test]
    fn differently_cased_folder_is_foreign() {
        let case = Case::new();
        let lower = case.parent().join("0004000000abc000");
        fs::create_dir_all(lower.join("romfs")).unwrap();
        fs::write(lower.join("romfs/old.bin"), b"old").unwrap();
        let mut sink = LocalSink::new(&case.parent(), ID);
        assert_eq!(sink.entries().unwrap(), 1);
        assert!(matches!(
            case.run("/p", false),
            Err(MirrorError::NeedsConfirmation(_))
        ));
        case.run("/p", true).unwrap();
        let names: Vec<String> = fs::read_dir(case.parent())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["0004000000ABC000".to_string()]);
    }

    #[test]
    fn put_never_leaves_a_truncated_file() {
        let case = Case::new();
        let mut sink = LocalSink::new(&case.parent(), ID);
        sink.put("romfs/Dir/c.bin", b"data").unwrap();
        assert_eq!(
            fs::read(case.title().join("romfs/Dir/c.bin")).unwrap(),
            b"data"
        );
        assert!(
            !case
                .title()
                .join("romfs/Dir/c.bin.citrustool-part")
                .exists()
        );
    }

    #[test]
    fn record_is_never_inside_romfs() {
        let case = Case::new();
        case.run("/p", false).unwrap();
        assert!(case.title().join(RECORD).is_file());
        assert!(!case.title().join("romfs").join(RECORD).exists());
    }

    #[test]
    fn the_exact_title_folder_wins_and_files_do_not_count() {
        let parent = tempfile::tempdir().unwrap();
        fs::create_dir(parent.path().join("0004000000abc000")).unwrap();
        // a filesystem that ignores case (Windows, macOS) holds only one of the two
        if fs::create_dir(parent.path().join("0004000000ABC000")).is_ok() {
            let sink = LocalSink::new(parent.path(), 0x0004000000ABC000);
            assert_eq!(sink.title_dir(), parent.path().join("0004000000ABC000"));
        }
        let parent = tempfile::tempdir().unwrap();
        fs::write(parent.path().join("0004000000abc000"), b"a file").unwrap();
        let sink = LocalSink::new(parent.path(), 0x0004000000ABC000);
        assert_eq!(sink.title_dir(), parent.path().join("0004000000ABC000"));
    }

    #[cfg(unix)]
    #[test]
    fn empty_folders_behind_a_link_are_left_alone() {
        let parent = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir(outside.path().join("empty")).unwrap();
        let mut sink = LocalSink::new(parent.path(), 0x0004000000ABC000);
        sink.put("romfs/a.txt", b"a").unwrap();
        std::os::unix::fs::symlink(outside.path(), sink.title_dir().join("romfs/link")).unwrap();
        sink.remove_empty_dirs().unwrap();
        assert!(outside.path().join("empty").is_dir());
    }
}
