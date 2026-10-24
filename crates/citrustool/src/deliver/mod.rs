//! Everything that leaves the PC: mods into AzaharPlus, onto an SD card or a 3DS over FTP, and
//! CIAs to a 3DS over FTP or FBI's network install.

pub mod fbi;
pub mod ftp;
pub mod mirror;
pub mod places;
pub mod record;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;

use std::io::Write;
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

/// While the returned guard lives, writes `progress` to `out` whenever it changes (a line that
/// rewrites itself with `\r`), at most every `every`; the CLI shows long transfers this way.
pub fn watch_progress<W: std::io::Write + Send + 'static>(
    progress: &Progress,
    mut out: W,
    every: std::time::Duration,
) -> ProgressWatch {
    let progress = progress.clone();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stopped = stop.clone();
    let thread = std::thread::spawn(move || {
        let mut last = None;
        while !stopped.load(std::sync::atomic::Ordering::SeqCst) {
            let text = progress.text();
            if text.is_some() && text != last {
                let _ = write!(out, "\r{}   ", text.as_deref().unwrap_or_default());
                let _ = out.flush();
                last = text;
            }
            std::thread::sleep(every);
        }
        if last.is_some() {
            let _ = writeln!(out);
        }
    });
    ProgressWatch {
        stop,
        thread: Some(thread),
    }
}

/// [`watch_progress`] on stderr when it is a terminal (never into a pipe or a log).
pub fn watch_on_terminal(progress: &Progress) -> Option<ProgressWatch> {
    use std::io::IsTerminal;
    std::io::stderr().is_terminal().then(|| {
        watch_progress(
            progress,
            std::io::stderr(),
            std::time::Duration::from_millis(250),
        )
    })
}

/// Stops [`watch_progress`] when dropped.
pub struct ProgressWatch {
    stop: Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for ProgressWatch {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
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

    #[test]
    fn progress_is_printed_while_it_changes() {
        #[derive(Clone, Default)]
        struct Shared(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
        impl std::io::Write for Shared {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let progress = Progress::default();
        let out = Shared::default();
        let watch = watch_progress(&progress, out.clone(), std::time::Duration::from_millis(10));
        progress.set(1, 2, 2048);
        std::thread::sleep(std::time::Duration::from_millis(100));
        drop(watch);
        let text = String::from_utf8(out.0.lock().unwrap().clone()).unwrap();
        assert!(text.contains("1/2 files, 2.0 KB"), "{text:?}");
    }
}
