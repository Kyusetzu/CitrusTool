//! Safe, atomic output writing.
//!
//! Every file CitrusTool writes goes through [`write_file_atomic`]. It never
//! touches an input file and never leaves a partial output behind: the content
//! is written to a temporary file in the target's directory and moved into place
//! only once it is complete and flushed to disk.

use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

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
    /// Creating, writing or moving the file failed.
    #[error("cannot write {}: {source}", .target.display())]
    Io { target: PathBuf, source: io::Error },
}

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
    let io_error = |source: io::Error| OutputError::Io {
        target: target.to_path_buf(),
        source,
    };

    check_target(target, inputs, options.force)?;

    let parent = match target.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    create_parent_dirs(parent, options.private).map_err(io_error)?;

    // Dropping `temp` on any error path below deletes the temporary file.
    let mut temp = tempfile::Builder::new()
        .prefix(".citrustool-")
        .tempfile_in(parent)
        .map_err(io_error)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if options.private { 0o600 } else { 0o644 };
        temp.as_file()
            .set_permissions(fs::Permissions::from_mode(mode))
            .map_err(io_error)?;
    }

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
