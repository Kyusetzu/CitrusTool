//! Everything that leaves the PC: mods into AzaharPlus, onto an SD card or a 3DS over FTP, and
//! CIAs to a 3DS over FTP or FBI's network install.

pub mod fbi;
pub mod ftp;
pub mod mirror;
pub mod places;
pub mod record;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;

use std::sync::{Arc, Mutex};

/// How far a transfer has got, shared between the job and the front end that shows it.
#[derive(Debug, Clone, Default)]
pub struct Progress(Arc<Mutex<Option<(usize, usize, u64)>>>);

impl Progress {
    /// Records that `done` of `total` files and `bytes` bytes are through.
    pub fn set(&self, done: usize, total: usize, bytes: u64) {
        if let Ok(mut state) = self.0.lock() {
            *state = Some((done, total, bytes));
        }
    }

    /// Forgets an earlier transfer's progress, before a new one starts.
    pub fn clear(&self) {
        if let Ok(mut state) = self.0.lock() {
            *state = None;
        }
    }

    /// How many of how many files are through, once the transfer has started.
    pub fn files(&self) -> Option<(usize, usize)> {
        let (done, total, _) = (*self.0.lock().ok()?)?;
        Some((done, total))
    }

    /// The progress as a short text, for example `3/12 files, 1.2 MB`; none before the first update.
    pub fn text(&self) -> Option<String> {
        let (done, total, bytes) = (*self.0.lock().ok()?)?;
        Some(format!("{done}/{total} files, {}", size_text(bytes)))
    }
}

/// `n` files, as "1 file" or "12 files".
pub fn files_text(n: usize) -> String {
    if n == 1 {
        "1 file".into()
    } else {
        format!("{n} files")
    }
}

/// `bytes` in B, KB or MB (decimal units), one decimal place above bytes.
pub fn size_text(bytes: u64) -> String {
    match bytes {
        0..1_000 => format!("{bytes} B"),
        1_000..1_000_000 => format!("{:.1} KB", bytes as f64 / 1e3),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_counts_read_as_english() {
        assert_eq!(files_text(0), "0 files");
        assert_eq!(files_text(1), "1 file");
        assert_eq!(files_text(12), "12 files");
    }
}
