//! Whether a file is being written right now: a command stopped by a signal waits for that, so that no
//! half-written file is left beside the real one.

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_in_a_write_is_one() {
        let outer = Hold::start();
        let inner = Hold::start();
        drop(inner);
        assert!(busy());
        drop(outer);
    }
}
