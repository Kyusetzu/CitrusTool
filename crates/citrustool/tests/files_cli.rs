//! CLI tests of `citrustool files`.

/// A pipe whose reading end is closed before the command starts: every write to it fails with
/// EPIPE.
#[cfg(unix)]
#[test]
fn epipe_exits_zero() {
    use std::os::fd::{FromRawFd, OwnedFd};
    let f = citrustool::front::testing::fixture();
    let project = f.dir.path().join("project");
    let mut fds = [0; 2];
    // SAFETY: `fds` has room for the two descriptors `pipe` writes.
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    // SAFETY: both descriptors were just made by `pipe` and are owned here alone.
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    drop(read);
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_citrustool"))
        .arg("files")
        .arg(&project)
        .stdout(write)
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    assert!(out.status.success(), "{:?}", out.status);
}
