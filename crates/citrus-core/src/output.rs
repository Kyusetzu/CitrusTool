//! Safe, atomic output writing.
//!
//! Every file CitrusTool writes goes through [`write_file_atomic`]. It never
//! touches an input file and never leaves a partial output behind: the content
//! is written to a temporary file in the target's directory and moved into place
//! only once it is complete and flushed to disk.

use std::fs;
use std::io::{self, BufWriter, Seek, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Prefix of every temporary file or folder CitrusTool creates next to a target.
pub(crate) const TEMP_PREFIX: &str = ".citrustool-";
/// A temporary file this old belongs to no running save any more.
const LEFT_BEHIND: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// Removes the temporary files that saves cut off midway left in `dir`, once per run and folder:
/// only files named as [`write_file_atomic`] names them, and none that may still be written.
fn clear_left_behind(dir: &Path) {
    use std::collections::HashSet;
    use std::sync::Mutex;
    static SEEN: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);
    if let Ok(mut seen) = SEEN.lock()
        && !seen
            .get_or_insert_with(HashSet::new)
            .insert(dir.to_path_buf())
    {
        return;
    }
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let ours = name.to_str().and_then(|n| n.strip_prefix(TEMP_PREFIX));
        // six random letters and digits. A word of six letters that somebody chose has no capital
        // in it; the few random names without one stay
        let ours = ours.is_some_and(|n| {
            n.len() == 6
                && n.bytes().all(|b| b.is_ascii_alphanumeric())
                && n[1..].bytes().any(|b| b.is_ascii_uppercase())
        });
        let old = |m: fs::Metadata| {
            let age = m.modified().ok().and_then(|t| t.elapsed().ok());
            m.is_file() && age.is_some_and(|age| age > LEFT_BEHIND)
        };
        if ours && entry.metadata().is_ok_and(old) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// How [`write_file_atomic`] treats an existing target and the new file's mode.
#[derive(Debug, Clone, Copy, Default)]
pub struct WriteOptions {
    /// Replace the target if it already exists. This never overrides the
    /// protection of input files.
    pub force: bool,
    /// Make the file readable by its owner only (mode `0o600` on Unix instead
    /// of `0o644`). Ignored on other platforms.
    pub private: bool,
}

/// Why [`write_file_atomic`] did not write the target.
#[derive(Debug, thiserror::Error)]
pub enum OutputError {
    /// The target is one of the inputs: the same path, a symlink to it or a
    /// hard link to it.
    #[error("{} is one of the input files; refusing to overwrite an input", .target.display())]
    OverlapsInput { target: PathBuf },
    /// The target exists and `force` was not set.
    #[error("{} already exists; use --force to replace it", .target.display())]
    Exists { target: PathBuf },
    /// The target is a directory.
    #[error("{} is a directory", .target.display())]
    IsDirectory { target: PathBuf },
    /// An input lies inside the target folder, which `--force` would delete.
    #[error("{} contains one of the input files; refusing to replace it", .target.display())]
    ContainsInput { target: PathBuf },
    /// `--force` would replace a folder that is neither empty nor an earlier output of the
    /// same kind (`what`, e.g. "a CitrusTool project (no citrus.toml)").
    #[error("{} is not empty and not {what}; refusing to replace it", .target.display())]
    NotAProject { target: PathBuf, what: &'static str },
    /// The target of a folder output is an existing file.
    #[error("{} exists and is not a folder", .target.display())]
    NotADirectory { target: PathBuf },
    /// A path inside a project is empty, absolute or leaves the project.
    #[error("{} is not a valid path inside the project", .path.display())]
    BadPath { path: PathBuf },
    /// Replacing a folder failed, and so did putting the old one back.
    #[error(
        "cannot replace {}: {source}; the previous folder could not be put back and is now at {}",
        .target.display(),
        .old.display()
    )]
    RestoreFailed {
        target: PathBuf,
        old: PathBuf,
        source: io::Error,
    },
    /// Creating, writing or moving the file failed.
    #[error("cannot write {}: {source}", .target.display())]
    Io { target: PathBuf, source: io::Error },
}

/// The path an output really goes to: the existing part of `target`'s folder canonicalized (its
/// symlinks and `..` resolved on disk), a `..` after a missing folder applied lexically (the
/// missing folder would be created and left again), and the final name kept as given, so that a
/// symlink there is replaced, not followed. Every check of an output runs on this path; `nope/..`
/// can then neither hide a target from them nor leave a stray `nope` folder.
pub fn resolve_target(target: &Path) -> io::Result<PathBuf> {
    use std::path::Component;
    let name = match target.components().next_back() {
        Some(Component::Normal(name)) => name.to_os_string(),
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the output must end in a file or folder name (not '.', '..' or a root)",
            ));
        }
    };
    let absolute = std::path::absolute(target)?;
    let parent = absolute.parent().unwrap_or(Path::new("/"));
    let mut resolved = PathBuf::new();
    let mut exists = true;
    for component in parent.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => resolved.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                // `resolved` is canonical while it exists (no symlinks), so its parent is lexical
                resolved.pop();
                if !exists {
                    exists = fs::symlink_metadata(&resolved).is_ok();
                }
            }
            Component::Normal(part) => {
                resolved.push(part);
                if exists {
                    match fs::canonicalize(&resolved) {
                        Ok(canonical) => resolved = canonical,
                        Err(err) if err.kind() == io::ErrorKind::NotFound => exists = false,
                        Err(err) => return Err(err),
                    }
                }
            }
        }
    }
    Ok(resolved.join(name))
}

/// What [`write_file_atomic_seek`] writes to: a file whose start can be filled in at the end.
pub trait WriteSeek: Write + Seek {}

impl<W: Write + Seek + ?Sized> WriteSeek for W {}

/// Writes `target` atomically with the content produced by `write`.
///
/// `inputs` are the files the operation reads. If `target` is any of them (also
/// through a symlink or hard link) the call fails with
/// [`OutputError::OverlapsInput`], even with [`WriteOptions::force`]. Missing
/// parent directories of `target` are created.
///
/// The content goes to a temporary file next to `target` and is renamed into
/// place at the end. If anything fails, the temporary file is removed and the
/// existing `target`, if any, stays as it was.
pub fn write_file_atomic<F>(
    target: &Path,
    inputs: &[&Path],
    options: WriteOptions,
    write: F,
) -> Result<(), OutputError>
where
    F: FnOnce(&mut dyn Write) -> io::Result<()>,
{
    write_file_atomic_seek(target, inputs, options, |mut out| write(&mut out))
}

/// [`write_file_atomic`] for formats that say at their start what comes later.
pub fn write_file_atomic_seek<F>(
    target: &Path,
    inputs: &[&Path],
    options: WriteOptions,
    write: F,
) -> Result<(), OutputError>
where
    F: FnOnce(&mut dyn WriteSeek) -> io::Result<()>,
{
    let io_error = |source: io::Error| OutputError::Io {
        target: target.to_path_buf(),
        source,
    };
    let resolved = resolve_target(target).map_err(io_error)?;
    let target = resolved.as_path();

    check_target(target, inputs, options.force)?;

    let parent = match target.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    create_parent_dirs(parent, options.private).map_err(io_error)?;
    clear_left_behind(parent);

    // Dropping `temp` on any error path below deletes the temporary file. The mode is set at
    // creation, so the umask applies (0o666 & !umask, or 0o600 for private files).
    let mut builder = tempfile::Builder::new();
    builder.prefix(TEMP_PREFIX);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if options.private { 0o600 } else { 0o666 };
        builder.permissions(fs::Permissions::from_mode(mode));
    }
    let _writing = crate::writing::Hold::start();
    let mut temp = builder.tempfile_in(parent).map_err(io_error)?;

    if options.private {
        // Private outputs (key files) are small. Writing them unbuffered keeps a plaintext copy
        // out of a heap buffer that would be freed without being wiped.
        let file = temp.as_file_mut();
        write(file).map_err(io_error)?;
        file.flush().map_err(io_error)?;
    } else {
        let mut writer = BufWriter::new(temp.as_file_mut());
        write(&mut writer).map_err(io_error)?;
        writer.flush().map_err(io_error)?;
    }
    temp.as_file().sync_all().map_err(io_error)?;

    let persisted = if options.force {
        temp.persist(target)
    } else {
        temp.persist_noclobber(target)
    };
    match persisted {
        Ok(_) => Ok(()),
        // The `PersistError` owns the temporary file and deletes it when
        // dropped at the end of this arm.
        Err(err) if err.error.kind() == io::ErrorKind::AlreadyExists => Err(OutputError::Exists {
            target: target.to_path_buf(),
        }),
        Err(err) => Err(io_error(err.error)),
    }
}

/// Creates `parent` and any missing ancestors. With `private`, directories created here get mode
/// 0o700 on Unix; directories that already exist keep their mode.
fn create_parent_dirs(parent: &Path, private: bool) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    #[cfg(not(unix))]
    let _ = private;
    builder.create(parent)
}

/// Checks an existing `target` in this order: directory, input, `force`.
///
/// The input check comes before the `force` check so that `force` can never
/// override it.
fn check_target(target: &Path, inputs: &[&Path], force: bool) -> Result<(), OutputError> {
    match fs::metadata(target) {
        Ok(metadata) if metadata.is_dir() => {
            return Err(OutputError::IsDirectory {
                target: target.to_path_buf(),
            });
        }
        Ok(_) => {}
        // A missing target (or a dangling symlink) is fine: nothing to protect.
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(OutputError::Io {
                target: target.to_path_buf(),
                source,
            });
        }
    }

    for input in inputs {
        match same_file::is_same_file(target, input) {
            Ok(true) => {
                return Err(OutputError::OverlapsInput {
                    target: target.to_path_buf(),
                });
            }
            Ok(false) => {}
            // An input that does not exist cannot be the target.
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            // Cannot tell, so do not risk overwriting an input.
            Err(source) => {
                return Err(OutputError::Io {
                    target: target.to_path_buf(),
                    source,
                });
            }
        }
    }

    if force {
        Ok(())
    } else {
        Err(OutputError::Exists {
            target: target.to_path_buf(),
        })
    }
}

/// A flag that asks a long-running operation to stop; cheap to clone and share with a signal
/// handler.
#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Builds a folder atomically: everything goes into `<parent>/.citrustool-XXXXXX` (mode 0o700),
/// which [`DirWriter::commit`] renames to the target. Dropping the writer without a commit removes
/// the temporary folder, so a failed or cancelled operation leaves nothing behind.
#[derive(Debug)]
pub struct DirWriter {
    target: PathBuf,
    parent: PathBuf,
    temp: tempfile::TempDir,
    force: bool,
}

impl DirWriter {
    /// Prepares a folder output at `target`. It is never an input and never contains one, not even
    /// with `force`; an existing target needs `force`.
    pub fn create(target: &Path, inputs: &[&Path], force: bool) -> Result<DirWriter, OutputError> {
        DirWriter::create_replacing(target, inputs, force, &PROJECT)
    }

    /// [`DirWriter::create`] for another kind of folder output: with `force`, an existing
    /// folder is replaced only when it is empty or `replaceable` recognises it.
    pub fn create_replacing(
        target: &Path,
        inputs: &[&Path],
        force: bool,
        replaceable: &Replaceable,
    ) -> Result<DirWriter, OutputError> {
        let resolved = resolve_target(target).map_err(|source| OutputError::Io {
            target: target.to_path_buf(),
            source,
        })?;
        let target = resolved.as_path();
        check_dir_target(target, inputs, force, replaceable)?;
        let parent = match target.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
            _ => PathBuf::from("."),
        };
        let io_error = |source| OutputError::Io {
            target: target.to_path_buf(),
            source,
        };
        create_parent_dirs(&parent, false).map_err(io_error)?;
        let mut builder = tempfile::Builder::new();
        builder.prefix(TEMP_PREFIX);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let temp = builder.tempdir_in(&parent).map_err(io_error)?;
        Ok(DirWriter {
            target: target.to_path_buf(),
            parent,
            temp,
            force,
        })
    }

    /// The temporary location of `rel`, which must consist of normal components only.
    fn path(&self, rel: &Path) -> Result<PathBuf, OutputError> {
        let valid = rel.components().next().is_some()
            && rel.components().all(|c| matches!(c, Component::Normal(_)));
        if !valid {
            return Err(OutputError::BadPath {
                path: rel.to_path_buf(),
            });
        }
        Ok(self.temp.path().join(rel))
    }

    fn io_error(&self, source: io::Error) -> OutputError {
        OutputError::Io {
            target: self.target.clone(),
            source,
        }
    }

    /// Creates the folder `rel` and its parents.
    pub fn create_dir(&self, rel: &Path) -> Result<(), OutputError> {
        let path = self.path(rel)?;
        fs::create_dir_all(path).map_err(|err| self.io_error(err))
    }

    /// Writes the new file `rel` (mode 0o666 & !umask) with the content `write` produces.
    pub fn write_file<F>(&self, rel: &Path, write: F) -> Result<(), OutputError>
    where
        F: FnOnce(&mut dyn Write) -> io::Result<()>,
    {
        let path = self.path(rel)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|err| self.io_error(err))?;
        }
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o666);
        }
        let file = options.open(&path).map_err(|err| self.io_error(err))?;
        let mut writer = BufWriter::new(file);
        write(&mut writer).map_err(|err| self.io_error(err))?;
        writer.flush().map_err(|err| self.io_error(err))
    }

    /// Moves the finished folder to the target. With `force`, an existing target is moved aside
    /// first and restored if the final rename fails.
    pub fn commit(self) -> Result<(), OutputError> {
        self.commit_with(&mut |from, to| fs::rename(from, to))
    }

    /// [`DirWriter::commit`] with the renames of the `force` path done by `rename`.
    fn commit_with(
        self,
        rename: &mut dyn FnMut(&Path, &Path) -> io::Result<()>,
    ) -> Result<(), OutputError> {
        let exists = fs::symlink_metadata(&self.target).is_ok();
        if !exists {
            rename_noreplace(self.temp.path(), &self.target).map_err(|err| {
                if err.kind() == io::ErrorKind::AlreadyExists {
                    OutputError::Exists {
                        target: self.target.clone(),
                    }
                } else {
                    self.io_error(err)
                }
            })?;
            // The folder now lives at the target; there is nothing left to remove.
            let _ = self.temp.keep();
            return Ok(());
        }
        if !self.force {
            return Err(OutputError::Exists {
                target: self.target.clone(),
            });
        }
        // Reserve a unique name for the old target next to it.
        let old = tempfile::Builder::new()
            .prefix(".citrustool-old-")
            .tempdir_in(&self.parent)
            .map_err(|err| self.io_error(err))?
            .keep();
        fs::remove_dir(&old).map_err(|err| self.io_error(err))?;
        rename(&self.target, &old).map_err(|err| self.io_error(err))?;
        if let Err(err) = rename(self.temp.path(), &self.target) {
            // Put the old target back; the temporary folder is removed on drop.
            if rename(&old, &self.target).is_err() {
                return Err(OutputError::RestoreFailed {
                    target: self.target.clone(),
                    old,
                    source: err,
                });
            }
            return Err(self.io_error(err));
        }
        let _ = self.temp.keep();
        // Best effort: the new folder is in place even if the old one cannot be fully removed.
        let _ = fs::remove_dir_all(&old);
        Ok(())
    }
}

/// Renames `from` to `to`, failing with [`io::ErrorKind::AlreadyExists`] instead of replacing an
/// existing `to` (a plain rename would replace an empty folder created in the meantime).
pub(crate) fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let c = |path: &Path| {
            CString::new(path.as_os_str().as_bytes())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL"))
        };
        let (c_from, c_to) = (c(from)?, c(to)?);
        // SAFETY: both arguments are valid NUL-terminated paths that outlive the call.
        let result = unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                c_from.as_ptr(),
                libc::AT_FDCWD,
                c_to.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if result == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        // Filesystems without RENAME_NOREPLACE fall back to check-then-rename below.
        if !matches!(err.raw_os_error(), Some(libc::EINVAL) | Some(libc::ENOSYS)) {
            return Err(err);
        }
    }
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let c = |path: &Path| {
            CString::new(path.as_os_str().as_bytes())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL"))
        };
        let (c_from, c_to) = (c(from)?, c(to)?);
        // SAFETY: both arguments are valid NUL-terminated paths that outlive the call.
        let result = unsafe { libc::renamex_np(c_from.as_ptr(), c_to.as_ptr(), libc::RENAME_EXCL) };
        if result == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        // Volumes without RENAME_EXCL (some network shares) fall back to check-then-rename below.
        if !matches!(err.raw_os_error(), Some(libc::EINVAL) | Some(libc::ENOTSUP)) {
            return Err(err);
        }
    }
    if fs::symlink_metadata(to).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "the target appeared during the run",
        ));
    }
    fs::rename(from, to)
}

/// Checks a folder target: never an input, never containing one, existing only with `force`.
/// Which existing folders `--force` may replace: a description for messages and a check.
pub struct Replaceable {
    pub what: &'static str,
    pub is: fn(&Path) -> bool,
}

/// An earlier CitrusTool project.
pub const PROJECT: Replaceable = Replaceable {
    what: "a CitrusTool project (no citrus.toml)",
    is: |target| target.join(crate::project::MANIFEST).is_file(),
};

fn check_dir_target(
    target: &Path,
    inputs: &[&Path],
    force: bool,
    replaceable: &Replaceable,
) -> Result<(), OutputError> {
    let metadata = match fs::metadata(target) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(OutputError::Io {
                target: target.to_path_buf(),
                source,
            });
        }
    };
    let canonical_target = fs::canonicalize(target).map_err(|source| OutputError::Io {
        target: target.to_path_buf(),
        source,
    })?;
    for input in inputs {
        if let Ok(true) = same_file::is_same_file(target, input) {
            return Err(OutputError::OverlapsInput {
                target: target.to_path_buf(),
            });
        }
        if let Ok(canonical_input) = fs::canonicalize(input) {
            if metadata.is_dir() && canonical_input.starts_with(&canonical_target) {
                return Err(OutputError::ContainsInput {
                    target: target.to_path_buf(),
                });
            }
        }
    }
    if !metadata.is_dir() {
        return Err(OutputError::NotADirectory {
            target: target.to_path_buf(),
        });
    }
    if !force {
        return Err(OutputError::Exists {
            target: target.to_path_buf(),
        });
    }
    // `--force` replaces only an empty folder or an earlier output, never an arbitrary folder.
    let io_error = |source| OutputError::Io {
        target: target.to_path_buf(),
        source,
    };
    let empty = fs::read_dir(target).map_err(io_error)?.next().is_none();
    if empty || (replaceable.is)(target) {
        Ok(())
    } else {
        Err(OutputError::NotAProject {
            what: replaceable.what,
            target: target.to_path_buf(),
        })
    }
}

/// Whether `out` lies inside the folder `root`, links followed: a file there would end up in a
/// build. A relative `out` counts from the current folder.
pub fn lies_inside(root: &Path, out: &Path) -> io::Result<bool> {
    lies_inside_from(&std::env::current_dir()?, root, out)
}

fn lies_inside_from(cwd: &Path, root: &Path, out: &Path) -> io::Result<bool> {
    let root = fs::canonicalize(root)?;
    // a bare name has no parent that exists, so it counts from where it is written
    let out = cwd.join(out);
    let existing = out.ancestors().find(|a| a.exists()).unwrap_or(&out);
    let real = fs::canonicalize(existing).unwrap_or_else(|_| existing.to_path_buf());
    Ok(real.starts_with(root))
}

/// A project's `citrus.toml` as text; `None` when it cannot be read or is far larger than any
/// real one.
pub fn read_manifest(root: &Path) -> Option<String> {
    use std::io::Read;
    const MAX: u64 = 1 << 20;
    let file = std::fs::File::open(root.join("citrus.toml")).ok()?;
    let mut text = String::new();
    file.take(MAX + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 <= MAX).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_relative_path_counts_from_the_current_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        let romfs = root.join("0000/romfs");
        std::fs::create_dir_all(&romfs).unwrap();
        let other = dir.path().join("other");
        std::fs::create_dir_all(&other).unwrap();
        let inside = |cwd: &Path, out: &str| lies_inside_from(cwd, &root, Path::new(out)).unwrap();
        assert!(inside(&romfs, "x.csv"));
        assert!(inside(&romfs, "new/folder/x.csv"));
        assert!(inside(&other, "../project/x.csv"));
        assert!(!inside(&other, "x.csv"));
        assert!(!inside(&romfs, "../../../other/x.csv"));
        assert!(inside(&other, root.join("a.png").to_str().unwrap()));
    }

    #[test]
    fn what_a_cut_off_save_left_goes_with_a_later_one() {
        let dir = tempfile::tempdir().unwrap();
        let old = std::time::SystemTime::now() - 2 * LEFT_BEHIND;
        let file = |name: &str, aged: bool| {
            let path = dir.path().join(name);
            let f = fs::File::create(&path).unwrap();
            if aged {
                f.set_modified(old).unwrap();
            }
            path
        };
        let left = file(".citrustool-gaQoIF", true);
        // one that may still be written, and what only looks alike
        let others = [
            file(".citrustool-gaQoIG", false),
            file(".citrustool-notes.txt", true),
            file(".citrustool-backup", true),
            file(".citrustool-Notes1", true),
            file("citrustool-gaQoIF", true),
        ];
        let folder = dir.path().join(".citrustool-gaQoIH");
        fs::create_dir(&folder).unwrap();
        write_text(&dir.path().join("out.txt"), &[], false).unwrap();
        assert!(!left.exists());
        assert!(others.iter().all(|p| p.exists()) && folder.is_dir());
    }

    fn write_text(target: &Path, inputs: &[&Path], force: bool) -> Result<(), OutputError> {
        write_file_atomic(
            target,
            inputs,
            WriteOptions {
                force,
                private: false,
            },
            |w| w.write_all(b"new"),
        )
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn leftovers(dir: &Path) -> Vec<String> {
        entries(dir)
            .into_iter()
            .filter(|name| name.starts_with(".citrustool-"))
            .collect()
    }

    #[test]
    fn dir_writer_commits_a_complete_folder() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("project");
        let writer = DirWriter::create(&target, &[], false).unwrap();
        writer
            .write_file(Path::new("a/b.bin"), |w| w.write_all(b"abc"))
            .unwrap();
        writer.create_dir(Path::new("empty")).unwrap();
        writer.commit().unwrap();
        assert_eq!(entries(&target), ["a", "empty"]);
        assert_eq!(std::fs::read(target.join("a/b.bin")).unwrap(), b"abc");
        assert!(leftovers(dir.path()).is_empty());
    }

    #[test]
    fn dropped_writer_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("project");
        let writer = DirWriter::create(&target, &[], false).unwrap();
        writer
            .write_file(Path::new("x.bin"), |w| w.write_all(b"x"))
            .unwrap();
        drop(writer);
        assert!(entries(dir.path()).is_empty());
    }

    #[test]
    fn existing_target_needs_force() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("project");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("citrus.toml"), b"old").unwrap();
        assert!(matches!(
            DirWriter::create(&target, &[], false),
            Err(OutputError::Exists { .. })
        ));
        assert_eq!(entries(&target), ["citrus.toml"]);
        let writer = DirWriter::create(&target, &[], true).unwrap();
        writer
            .write_file(Path::new("new.bin"), |w| w.write_all(b"new"))
            .unwrap();
        writer.commit().unwrap();
        assert_eq!(entries(&target), ["new.bin"]);
        assert!(leftovers(dir.path()).is_empty());
    }

    #[test]
    fn force_replaces_only_empty_folders_and_projects() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("documents");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("letter.txt"), b"mine").unwrap();
        assert!(matches!(
            DirWriter::create(&target, &[], true),
            Err(OutputError::NotAProject { .. })
        ));
        assert_eq!(std::fs::read(target.join("letter.txt")).unwrap(), b"mine");
        let empty = dir.path().join("empty");
        std::fs::create_dir(&empty).unwrap();
        DirWriter::create(&empty, &[], true)
            .unwrap()
            .commit()
            .unwrap();
    }

    #[test]
    fn target_containing_an_input_is_refused_even_with_force() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("project");
        std::fs::create_dir(&target).unwrap();
        let input = target.join("x.cia");
        std::fs::write(&input, b"cia").unwrap();
        assert!(matches!(
            DirWriter::create(&target, &[&input], true),
            Err(OutputError::ContainsInput { .. })
        ));
        assert!(matches!(
            DirWriter::create(&input, &[&input], true),
            Err(OutputError::OverlapsInput { .. })
        ));
        assert_eq!(std::fs::read(&input).unwrap(), b"cia");
    }

    #[test]
    fn existing_file_target_is_not_a_directory() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("file");
        std::fs::write(&target, b"x").unwrap();
        assert!(matches!(
            DirWriter::create(&target, &[], true),
            Err(OutputError::NotADirectory { .. })
        ));
    }

    #[test]
    fn bad_relative_paths_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let writer = DirWriter::create(&dir.path().join("p"), &[], false).unwrap();
        for bad in ["../x", "/abs", "a/../b", ""] {
            assert!(
                matches!(
                    writer.write_file(Path::new(bad), |_| Ok(())),
                    Err(OutputError::BadPath { .. })
                ),
                "{bad:?} was accepted"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn failed_commit_keeps_the_old_target() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("parent");
        let target = parent.join("project");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("old.bin"), b"old").unwrap();
        std::fs::write(target.join("citrus.toml"), b"old").unwrap();
        let writer = DirWriter::create(&target, &[], true).unwrap();
        writer
            .write_file(Path::new("new.bin"), |w| w.write_all(b"new"))
            .unwrap();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o500)).unwrap();
        let result = writer.commit();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(result.is_err());
        assert_eq!(std::fs::read(target.join("old.bin")).unwrap(), b"old");
        assert!(!target.join("new.bin").exists());
    }

    #[test]
    fn writes_new_file_without_leftovers() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out.bin");
        write_text(&target, &[], false).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        assert_eq!(entries(dir.path()), vec!["out.bin"]);
    }

    #[test]
    fn creates_missing_parent_directories() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("a/b/out.bin");
        write_text(&target, &[], false).unwrap();
        assert!(target.is_file());
    }

    #[test]
    fn refuses_existing_target_without_force_and_replaces_with_force() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out.bin");
        std::fs::write(&target, b"old").unwrap();
        assert!(matches!(
            write_text(&target, &[], false),
            Err(OutputError::Exists { .. })
        ));
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
        write_text(&target, &[], true).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
    }

    #[test]
    fn refuses_input_as_target_even_with_force() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("in.cia");
        std::fs::write(&input, b"original").unwrap();
        assert!(matches!(
            write_text(&input, &[&input], true),
            Err(OutputError::OverlapsInput { .. })
        ));
        assert_eq!(std::fs::read(&input).unwrap(), b"original");
    }

    #[test]
    fn refuses_hard_link_to_input() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("in.cia");
        let link = dir.path().join("link.cia");
        std::fs::write(&input, b"original").unwrap();
        std::fs::hard_link(&input, &link).unwrap();
        assert!(matches!(
            write_text(&link, &[&input], true),
            Err(OutputError::OverlapsInput { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlink_to_input() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("in.cia");
        let link = dir.path().join("link.cia");
        std::fs::write(&input, b"original").unwrap();
        std::os::unix::fs::symlink(&input, &link).unwrap();
        assert!(matches!(
            write_text(&link, &[&input], true),
            Err(OutputError::OverlapsInput { .. })
        ));
        assert_eq!(std::fs::read(&input).unwrap(), b"original");
    }

    #[test]
    fn refuses_directory_target() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            write_text(dir.path(), &[], true),
            Err(OutputError::IsDirectory { .. })
        ));
    }

    #[test]
    fn failed_writer_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out.bin");
        let result = write_file_atomic(&target, &[], WriteOptions::default(), |_| {
            Err(std::io::Error::other("boom"))
        });
        assert!(matches!(result, Err(OutputError::Io { .. })));
        assert_eq!(entries(dir.path()), Vec::<String>::new());
    }

    #[test]
    fn failed_writer_keeps_existing_target_with_force() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out.bin");
        std::fs::write(&target, b"old").unwrap();
        let options = WriteOptions {
            force: true,
            private: false,
        };
        let result = write_file_atomic(&target, &[], options, |w| {
            w.write_all(b"partial")?;
            Err(std::io::Error::other("boom"))
        });
        assert!(matches!(result, Err(OutputError::Io { .. })));
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
        assert_eq!(entries(dir.path()), vec!["out.bin"]);
    }

    #[test]
    fn target_created_during_write_is_not_clobbered() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out.bin");
        let result = write_file_atomic(&target, &[], WriteOptions::default(), |w| {
            std::fs::write(&target, b"racer")?;
            w.write_all(b"new")
        });
        assert!(matches!(result, Err(OutputError::Exists { .. })));
        assert_eq!(std::fs::read(&target).unwrap(), b"racer");
        assert_eq!(entries(dir.path()), vec!["out.bin"]);
    }

    #[test]
    fn error_messages_name_the_target() {
        let target = PathBuf::from("some/out.bin");
        let shown = |error: OutputError| error.to_string();
        assert_eq!(
            shown(OutputError::OverlapsInput {
                target: target.clone()
            }),
            "some/out.bin is one of the input files; refusing to overwrite an input"
        );
        assert_eq!(
            shown(OutputError::Exists {
                target: target.clone()
            }),
            "some/out.bin already exists; use --force to replace it"
        );
        assert_eq!(
            shown(OutputError::IsDirectory {
                target: target.clone()
            }),
            "some/out.bin is a directory"
        );
        assert_eq!(
            shown(OutputError::Io {
                target,
                source: std::io::Error::other("boom")
            }),
            "cannot write some/out.bin: boom"
        );
    }

    #[cfg(unix)]
    #[test]
    fn private_files_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("keys.txt");
        write_file_atomic(
            &target,
            &[],
            WriteOptions {
                force: false,
                private: true,
            },
            |w| w.write_all(b"k"),
        )
        .unwrap();
        assert_eq!(
            std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[cfg(unix)]
    #[test]
    fn private_parent_directories_are_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("a/b/keys.txt");
        let private = WriteOptions {
            force: false,
            private: true,
        };
        write_file_atomic(&target, &[], private, |w| w.write_all(b"k")).unwrap();
        assert_eq!(mode(&dir.path().join("a")), 0o700);
        assert_eq!(mode(&dir.path().join("a/b")), 0o700);
    }

    #[cfg(unix)]
    #[test]
    fn existing_parent_directory_mode_is_unchanged() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("cfg");
        std::fs::create_dir(&parent).unwrap();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();
        let private = WriteOptions {
            force: false,
            private: true,
        };
        write_file_atomic(&parent.join("keys.txt"), &[], private, |w| {
            w.write_all(b"k")
        })
        .unwrap();
        assert_eq!(mode(&parent), 0o755);
    }

    #[test]
    fn rename_noreplace_keeps_an_existing_empty_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("from"), dir.path().join("to"));
        fs::create_dir(&from).unwrap();
        fs::write(from.join("f"), b"x").unwrap();
        fs::create_dir(&to).unwrap();
        let err = rename_noreplace(&from, &to).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert!(from.join("f").exists());
        assert!(fs::read_dir(&to).unwrap().next().is_none());
        fs::remove_dir(&to).unwrap();
        rename_noreplace(&from, &to).unwrap();
        assert!(to.join("f").exists());
    }

    #[test]
    fn failed_restore_names_where_the_old_folder_is() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("p");
        fs::create_dir(&target).unwrap();
        fs::write(target.join(crate::project::MANIFEST), b"old").unwrap();
        let writer = DirWriter::create(&target, &[], true).unwrap();
        let mut calls = 0;
        let err = writer
            .commit_with(&mut |from, to| {
                calls += 1;
                if calls == 1 {
                    fs::rename(from, to)
                } else {
                    Err(io::Error::other("no space left"))
                }
            })
            .unwrap_err();
        let OutputError::RestoreFailed { old, .. } = &err else {
            panic!("unexpected {err:?}");
        };
        assert_eq!(
            fs::read(old.join(crate::project::MANIFEST)).unwrap(),
            b"old"
        );
        assert!(err.to_string().contains(&old.display().to_string()));
    }

    #[test]
    fn dotdot_through_a_missing_folder_cannot_replace_a_non_project() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("docs")).unwrap();
        std::fs::write(dir.path().join("docs/letter.txt"), b"precious").unwrap();
        let sneaky = dir.path().join("nope/../docs");
        assert!(DirWriter::create(&sneaky, &[], true).is_err());
        assert_eq!(
            std::fs::read(dir.path().join("docs/letter.txt")).unwrap(),
            b"precious"
        );
        assert!(!dir.path().join("nope").exists());
    }

    #[test]
    fn dotdot_through_a_missing_folder_cannot_reach_an_input() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("games")).unwrap();
        let input = dir.path().join("games/upd.cia");
        std::fs::write(&input, b"input").unwrap();
        assert!(matches!(
            DirWriter::create(&dir.path().join("nope/../games"), &[&input], true),
            Err(OutputError::ContainsInput { .. })
        ));
        let result = write_file_atomic(
            &dir.path().join("nope/../games/upd.cia"),
            &[&input],
            WriteOptions {
                force: true,
                private: false,
            },
            |w| w.write_all(b"clobbered"),
        );
        assert!(
            matches!(result, Err(OutputError::OverlapsInput { .. })),
            "{result:?}"
        );
        assert_eq!(std::fs::read(&input).unwrap(), b"input");
        assert!(!dir.path().join("nope").exists());
    }

    #[test]
    fn a_dotdot_path_writes_where_it_points_without_extra_folders() {
        let dir = tempfile::tempdir().unwrap();
        write_text(&dir.path().join("nope/../out.txt"), &[], false).unwrap();
        assert!(dir.path().join("out.txt").exists());
        assert!(!dir.path().join("nope").exists());
        assert!(write_text(&dir.path().join("x/.."), &[], false).is_err());
    }
}
