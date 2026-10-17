//! Running an action on its own thread, so that the UI stays responsive and can cancel it.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use anyhow::{Result, anyhow};
use citrus_core::output::Cancel;
use citrustool::ops::Outcome;

/// One action in progress.
pub struct Job {
    pub what: String,
    cancel: Cancel,
    rx: Receiver<Result<Outcome>>,
}

impl Job {
    /// Starts `f` on a new thread. A panic in `f` becomes an error, never a crash of the UI.
    pub fn spawn(
        what: impl Into<String>,
        f: impl FnOnce(&Cancel) -> Result<Outcome> + Send + 'static,
    ) -> Job {
        let cancel = Cancel::default();
        let (tx, rx) = mpsc::channel();
        let job_cancel = cancel.clone();
        thread::spawn(move || {
            let result =
                catch_unwind(AssertUnwindSafe(|| f(&job_cancel))).unwrap_or_else(|panic| {
                    Err(anyhow!(
                        "the action failed unexpectedly: {}",
                        panic_text(&panic)
                    ))
                });
            let _ = tx.send(result);
        });
        Job {
            what: what.into(),
            cancel,
            rx,
        }
    }

    /// Runs `f` on this thread (for tests and headless use), as a finished job.
    pub fn now(what: impl Into<String>, f: impl FnOnce(&Cancel) -> Result<Outcome>) -> Job {
        let cancel = Cancel::default();
        let (tx, rx) = mpsc::channel();
        let result = catch_unwind(AssertUnwindSafe(|| f(&cancel))).unwrap_or_else(|panic| {
            Err(anyhow!(
                "the action failed unexpectedly: {}",
                panic_text(&panic)
            ))
        });
        let _ = tx.send(result);
        Job {
            what: what.into(),
            cancel,
            rx,
        }
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// The result once the action has ended; `None` while it runs.
    pub fn poll(&self) -> Option<Result<Outcome>> {
        match self.rx.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Err(anyhow!("the action ended without a result")))
            }
        }
    }
}

fn panic_text(panic: &Box<dyn std::any::Any + Send>) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".to_string())
}
