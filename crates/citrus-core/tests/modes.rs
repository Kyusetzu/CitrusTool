//! File modes follow the umask. One test in its own process, because the umask is process-wide.

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use citrus_core::output::{DirWriter, WriteOptions, write_file_atomic};

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn modes_follow_the_umask() {
    // SAFETY: umask only changes this process's file creation mask; this binary runs one test.
    let old = unsafe { libc::umask(0o027) };
    let dir = tempfile::tempdir().unwrap();
    let plain = dir.path().join("plain.bin");
    let private = dir.path().join("private.bin");
    let options = |private| WriteOptions {
        force: false,
        private,
    };
    write_file_atomic(&plain, &[], options(false), |w| w.write_all(b"x")).unwrap();
    write_file_atomic(&private, &[], options(true), |w| w.write_all(b"x")).unwrap();
    let project = dir.path().join("project");
    let writer = DirWriter::create(&project, &[], false).unwrap();
    writer
        .write_file(Path::new("f.bin"), |w| w.write_all(b"x"))
        .unwrap();
    writer.commit().unwrap();
    // SAFETY: as above.
    unsafe { libc::umask(old) };
    assert_eq!(
        (
            mode(&plain),
            mode(&private),
            mode(&project.join("f.bin")),
            mode(&project)
        ),
        (0o640, 0o600, 0o640, 0o700)
    );
}
