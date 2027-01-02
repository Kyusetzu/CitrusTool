//! Mirroring a staged LayeredFS title folder into a destination (AzaharPlus's mods folder, an SD
//! card, a 3DS over FTP) through a [`ModSink`], guarded by the [`record`](super::record).

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use citrus_core::output::Cancel;
use sha2::{Digest, Sha256};

use super::Progress;
use super::record::{ModRecord, Ownership, RECORD, RecordFile, RecordState, VERSION, ownership};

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
    /// What lies at the path of `written` (one file, as an earlier and a later transfer wrote it),
    /// as far as can be told without much traffic.
    fn found(&mut self, written: &[&RecordFile]) -> io::Result<Found>;
    /// Removes folders left empty inside the title folder.
    fn remove_empty_dirs(&mut self) -> io::Result<()>;
    /// Removes the whole title folder.
    fn clear(&mut self) -> io::Result<()>;
    /// Where the folder is, for messages.
    fn describe(&self) -> String;
}

/// What [`ModSink::found`] sees at the path of a file this tool wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    Nothing,
    /// The file as it was written.
    Ours,
    /// Another one: somebody put it there since.
    Other,
}

impl Found {
    fn of(ours: bool) -> Found {
        if ours { Found::Ours } else { Found::Other }
    }

    /// By the size alone.
    pub fn by_size(size: u64, written: &[&RecordFile]) -> Found {
        Found::of(written.iter().any(|file| file.size == size))
    }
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
        if let Err(err) = fs::write(&part, data) {
            // a full card keeps what was written of it
            let _ = fs::remove_file(&part);
            return Err(err);
        }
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

    fn found(&mut self, written: &[&RecordFile]) -> io::Result<Found> {
        let Some(path) = written.first().map(|file| self.path(&file.path)) else {
            return Ok(Found::Nothing);
        };
        let len = match fs::metadata(&path) {
            Ok(meta) => meta.len(),
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Found::Nothing),
            Err(err) => return Err(err),
        };
        if Found::by_size(len, written) == Found::Other {
            return Ok(Found::Other);
        }
        let hash = sha256_hex(&fs::read(&path)?);
        Ok(Found::of(written.iter().any(|file| file.sha256 == hash)))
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
    let names = files_below(staged).map_err(io_err)?;
    let mut new_files = Vec::with_capacity(names.len());
    for rel in &names {
        let data = fs::read(staged.join(rel)).map_err(io_err)?;
        new_files.push(RecordFile {
            path: rel.clone(),
            size: data.len() as u64,
            sha256: sha256_hex(&data),
        });
    }
    // all that may lie there until the transfer is over: what was there and what comes, a path
    // twice where its file changes
    let coming = new_files
        .iter()
        .filter(|f| old_files.get(&f.path) != Some(f));
    let mut record = ModRecord {
        state: RecordState::Incomplete,
        files: old_files.values().chain(coming).cloned().collect(),
        ..who.clone()
    };
    // from the first write on the folder is incomplete until the last record is written. Where
    // there is no room for it, nothing was changed; a connection that broke may have taken it
    let marked = sink.put(RECORD, record.to_toml().as_bytes());
    let full = |err: &io::Error| err.kind() == io::ErrorKind::StorageFull;
    if !marked.as_ref().is_err_and(full) {
        progress.set(0, names.len(), 0);
    }
    marked.map_err(io_err)?;

    let total = names.len();
    let mut summary = MirrorSummary::default();
    for (done, file) in new_files.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(MirrorError::Cancelled);
        }
        if old_files.get(&file.path) == Some(file) {
            summary.kept += 1;
        } else {
            let data = fs::read(staged.join(&file.path)).map_err(io_err)?;
            sink.put(&file.path, &data).map_err(io_err)?;
            summary.uploaded += 1;
            summary.bytes += file.size;
        }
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

/// What [`take_back`] did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TakenBack {
    /// How many files of the mod went.
    pub removed: usize,
    /// Files that were changed there since and so stayed.
    pub left: Vec<String>,
}

/// Takes the mod that `who`'s project put into `sink` away again: the files its record names, and
/// the folder when nothing else is in it. None when there is no mod of this project, whatever
/// else is there. After a transfer of an older version that was cut off, whose record does not name
/// all it wrote, what is left goes only with `replace`.
pub fn take_back(
    sink: &mut dyn ModSink,
    who: &ModRecord,
    replace: bool,
    cancel: &Cancel,
) -> Result<Option<TakenBack>, MirrorError> {
    let io_err = |err: io::Error| MirrorError::Io(format!("{}: {err}", sink_label(who)));
    let record = sink
        .read(RECORD)
        .map_err(io_err)?
        .and_then(|data| ModRecord::parse(&String::from_utf8_lossy(&data)))
        .filter(|record| record.project == who.project);
    let Some(mut record) = record else {
        return Ok(None);
    };
    let cut_off = record.state == RecordState::Incomplete;
    // what such a record of an older version leaves out
    let unsure = cut_off && record.version < 2;
    // cut off in between, the folder must not pass for a finished transfer. A full card has no
    // room to say so before something is gone
    record.state = RecordState::Incomplete;
    if !cut_off {
        // a finished transfer's record names all there is, whatever its version
        record.version = VERSION;
    }
    let marker = record.to_toml();
    let mark = |sink: &mut dyn ModSink| sink.put(RECORD, marker.as_bytes()).is_ok();
    let mut marked = cut_off || mark(sink);
    if !marked {
        // without a record the folder is somebody else's to the next transfer, which asks: never
        // a finished one with files missing
        sink.delete(RECORD).map_err(io_err)?;
        marked = mark(sink);
    }
    let mut files: BTreeMap<&str, Vec<&RecordFile>> = BTreeMap::new();
    for file in &record.files {
        files.entry(&file.path).or_default().push(file);
    }
    let mut done = TakenBack::default();
    for (path, written) in &files {
        if cancel.is_cancelled() {
            return Err(MirrorError::Cancelled);
        }
        sink.delete(&format!("{path}{PART}")).map_err(io_err)?;
        let found = sink.found(written).map_err(io_err)?;
        if found == Found::Other {
            done.left.push(path.to_string());
            continue;
        }
        sink.delete(path).map_err(io_err)?;
        done.removed += usize::from(found == Found::Ours);
        marked = marked || mark(sink);
    }
    sink.delete(&format!("{RECORD}{PART}")).map_err(io_err)?;
    let others = sink.entries().map_err(io_err)?;
    if unsure && others > 0 && !replace {
        return Err(MirrorError::NeedsConfirmation(format!(
            "an earlier CitrusTool transfer to the mod folder for {} in {} did not finish, and {} \
             there may be of it",
            who.title_id,
            sink.describe(),
            super::files_text(others)
        )));
    }
    if unsure && others > 0 {
        sink.clear().map_err(io_err)?;
        done.removed += others;
        done.left.clear();
        return Ok(Some(done));
    }
    sink.delete(RECORD).map_err(io_err)?;
    sink.remove_empty_dirs().map_err(io_err)?;
    if others == 0 {
        sink.clear().map_err(io_err)?;
    }
    Ok(Some(done))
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
                version: crate::deliver::record::VERSION,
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
            take_back(&mut sink, &case.who(project), false, &Cancel::default())
                .unwrap()
                .map(|done| (done.removed, done.left))
        };
        let removed = |n: usize| Some((n, Vec::new()));
        assert_eq!(back("/p"), None, "nothing there yet");
        case.run("/p", false).unwrap();
        assert_eq!(back("/other"), None, "another project's mod stays");
        assert!(case.title().join("romfs/a.txt").exists());
        assert_eq!(back("/p"), removed(3));
        assert!(!case.title().exists());
        // what the user put beside it or in place of a file stays, and no record claims it
        case.run("/p", false).unwrap();
        fs::write(case.title().join("romfs/own.bin"), b"mine").unwrap();
        fs::write(case.title().join("romfs/a.txt"), b"cba").unwrap();
        assert_eq!(back("/p"), Some((2, vec!["romfs/a.txt".to_string()])));
        assert_eq!(
            files_below(&case.title()).unwrap(),
            ["romfs/a.txt", "romfs/own.bin"]
        );
        // one cut off is no finished transfer, and a second try ends it
        fs::remove_dir_all(case.title()).unwrap();
        case.run("/p", false).unwrap();
        let stop = Cancel::default();
        stop.cancel();
        let mut sink = LocalSink::new(&case.parent(), ID);
        let err = take_back(&mut sink, &case.who("/p"), false, &stop).unwrap_err();
        assert!(matches!(err, MirrorError::Cancelled));
        assert_eq!(case.record().state, RecordState::Incomplete);
        assert_eq!(back("/p"), removed(3));
        assert!(!case.title().exists());
    }

    /// A card that fills up: no more than `room` bytes of files go in.
    struct Full {
        card: LocalSink,
        room: usize,
    }

    impl ModSink for Full {
        fn read(&mut self, rel: &str) -> io::Result<Option<Vec<u8>>> {
            self.card.read(rel)
        }
        fn entries(&mut self) -> io::Result<usize> {
            self.card.entries()
        }
        fn put(&mut self, rel: &str, data: &[u8]) -> io::Result<()> {
            if rel != RECORD {
                if data.len() > self.room {
                    // as a cut connection leaves it
                    self.card.put(&format!("{rel}{PART}"), &data[..self.room])?;
                    return Err(io::ErrorKind::StorageFull.into());
                }
                self.room -= data.len();
            } else if self.room == 0 {
                return Err(io::ErrorKind::StorageFull.into());
            }
            self.card.put(rel, data)
        }
        fn delete(&mut self, rel: &str) -> io::Result<()> {
            self.room += 1;
            self.card.delete(rel)
        }
        fn found(&mut self, written: &[&RecordFile]) -> io::Result<Found> {
            self.card.found(written)
        }
        fn remove_empty_dirs(&mut self) -> io::Result<()> {
            self.card.remove_empty_dirs()
        }
        fn clear(&mut self) -> io::Result<()> {
            self.card.clear()
        }
        fn describe(&self) -> String {
            self.card.describe()
        }
    }

    #[test]
    fn a_transfer_cut_off_is_taken_back_whole() {
        let case = Case::new();
        let full = |room: usize| Full {
            card: LocalSink::new(&case.parent(), ID),
            room,
        };
        let send = |sink: &mut Full| {
            let (who, none) = (case.who("/p"), Progress::default());
            let cancel = Cancel::default();
            mirror(&case.staged(), sink, &who, false, &none, &cancel).unwrap_err();
        };
        let back = |sink: &mut Full, replace: bool| {
            take_back(sink, &case.who("/p"), replace, &Cancel::default())
        };
        // the first transfer: code.bin and half of Dir/b.bin came
        send(&mut full(6));
        assert!(case.title().join("code.bin").exists());
        let done = back(&mut full(6), false).unwrap().unwrap();
        assert_eq!((done.removed, done.left.len()), (1, 0));
        assert!(!case.title().exists());
        // a later one: some files are the old ones, some new
        case.run("/p", false).unwrap();
        case.stage("code.bin", b"new code");
        case.stage("romfs/Dir/b.bin", b"much longer now");
        send(&mut full(10));
        assert_eq!(
            fs::read(case.title().join("code.bin")).unwrap(),
            b"new code"
        );
        let done = back(&mut full(0), false).unwrap().unwrap();
        assert_eq!((done.removed, done.left.len()), (3, 0));
        assert!(!case.title().exists());
        // a file of the user's is not the mod's, and nobody has to agree to anything
        send(&mut full(10));
        fs::write(case.title().join("locale.txt"), b"EUR DE").unwrap();
        let done = back(&mut full(6), false).unwrap().unwrap();
        assert_eq!((done.removed, done.left.len()), (1, 0));
        assert_eq!(files_below(&case.title()).unwrap(), ["locale.txt"]);
        fs::remove_dir_all(case.title()).unwrap();
        // an update by 0.0.1, whose record names the files of the transfer before: asked first, and
        // never forgotten
        case.run("/p", false).unwrap();
        let mut old = case.record();
        old.files.retain(|file| file.path != "romfs/a.txt");
        (old.version, old.state) = (1, RecordState::Incomplete);
        fs::write(case.title().join("code.bin"), b"newer code").unwrap();
        fs::write(case.title().join(RECORD), old.to_toml()).unwrap();
        for _ in 0..2 {
            let err = back(&mut full(6), false).unwrap_err();
            assert!(
                matches!(&err, MirrorError::NeedsConfirmation(text) if text.contains("did not finish")),
                "{err}"
            );
        }
        assert_eq!(back(&mut full(6), true).unwrap().unwrap().removed, 2);
        assert!(!case.title().exists());
    }

    #[test]
    fn a_full_card_gives_a_mod_back() {
        let case = Case::new();
        case.run("/p", false).unwrap();
        let mut sink = Full {
            card: LocalSink::new(&case.parent(), ID),
            room: 0,
        };
        // no room for the record: nothing was changed, and no count says otherwise
        let (who, seen) = (case.who("/p"), Progress::default());
        case.stage("code.bin", b"other");
        let sent = mirror(
            &case.staged(),
            &mut sink,
            &who,
            false,
            &seen,
            &Cancel::default(),
        );
        assert!(matches!(sent, Err(MirrorError::Io(_))) && seen.files().is_none());
        assert_eq!(case.record().state, RecordState::Complete);
        // stopped at the first file, it is no finished transfer
        let stop = Cancel::default();
        stop.cancel();
        take_back(&mut sink, &case.who("/p"), false, &stop).unwrap_err();
        let err = case.run("/p", false).unwrap_err();
        assert!(matches!(err, MirrorError::NeedsConfirmation(_)), "{err}");
        // and from a full card all of it goes
        case.run("/p", true).unwrap();
        sink.room = 0;
        let done = take_back(&mut sink, &case.who("/p"), false, &Cancel::default());
        assert_eq!(done.unwrap().unwrap().removed, 3);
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
