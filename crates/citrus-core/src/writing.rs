//! Whether a file is being written right now: a command stopped by a signal waits for that, so that no
//! half-written file is left beside the real one.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

static WRITING: AtomicUsize = AtomicUsize::new(0);

/// A write under way, until it is dropped. Several may overlap or lie in each other.
#[derive(Debug)]
pub struct Hold(());

impl Hold {
    /// From here on a write is under way.
    #[must_use = "the write is over when this is dropped"]
    pub fn start() -> Hold {
        WRITING.fetch_add(1, Ordering::SeqCst);
        Hold(())
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        WRITING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Whether a [`Hold`] is alive anywhere in the program.
pub fn busy() -> bool {
    WRITING.load(Ordering::SeqCst) > 0
}

static SCRATCH: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// A folder to work in, known until this is dropped, so that a command stopped by a signal can take
/// it along ([`clear_scratch`]). Removing it otherwise stays with whoever made it.
#[derive(Debug)]
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new(folder: &Path) -> Scratch {
        if let Ok(mut all) = SCRATCH.lock() {
            all.push(folder.to_path_buf());
        }
        Scratch(folder.to_path_buf())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Ok(mut all) = SCRATCH.lock() {
            all.retain(|folder| *folder != self.0);
        }
    }
}

/// Removes the folders known as [`Scratch`]: for a process about to end.
pub fn clear_scratch() {
    let all = SCRATCH.lock().map(|all| all.clone()).unwrap_or_default();
    for folder in all {
        let _ = std::fs::remove_dir_all(folder);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_folder_still_in_use_is_taken_along() {
        let dir = tempfile::tempdir().unwrap();
        let (used, done) = (dir.path().join("used"), dir.path().join("done"));
        for folder in [&used, &done] {
            std::fs::create_dir(folder).unwrap();
            std::fs::write(folder.join("a"), b"a").unwrap();
        }
        let _known = Scratch::new(&used);
        drop(Scratch::new(&done));
        clear_scratch();
        assert!(!used.exists() && done.exists());
    }

    #[test]
    fn a_write_in_a_write_is_one() {
        let outer = Hold::start();
        let inner = Hold::start();
        drop(inner);
        assert!(busy());
        drop(outer);
    }
}
