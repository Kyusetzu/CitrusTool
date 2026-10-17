//! Running an action on its own thread, so that a UI stays responsive and can cancel it.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use crate::ops::Outcome;
use anyhow::{Result, anyhow};
use citrus_core::output::Cancel;

/// One action in progress.
pub struct Job {
    pub what: String,
    cancel: Cancel,
    rx: Receiver<(Result<Outcome>, Vec<String>)>,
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
            let _ = tx.send(run(f, &job_cancel));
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
        let _ = tx.send(run(f, &cancel));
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

    /// The result and the notes the action made, once it has ended; `None` while it runs.
    pub fn poll(&self) -> Option<(Result<Outcome>, Vec<String>)> {
        match self.rx.try_recv() {
            Ok(done) => Some(done),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some((
                Err(anyhow!("the action ended without a result")),
                Vec::new(),
            )),
        }
    }
}

/// Runs `f` with its notes collected (they must never reach the terminal behind the UI) and its
/// panic turned into an error.
fn run<F: FnOnce(&Cancel) -> Result<Outcome>>(
    f: F,
    cancel: &Cancel,
) -> (Result<Outcome>, Vec<String>) {
    crate::notes::capture(|| {
        catch_unwind(AssertUnwindSafe(|| f(cancel))).unwrap_or_else(|panic| {
            Err(anyhow!(
                "the action failed unexpectedly: {}",
                panic_text(&panic)
            ))
        })
    })
}

fn panic_text(panic: &Box<dyn std::any::Any + Send>) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn finish(job: &Job) -> (Result<Outcome>, Vec<String>) {
        for _ in 0..400 {
            if let Some(done) = job.poll() {
                return done;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the job did not end");
    }

    #[test]
    fn a_panic_becomes_an_error() {
        let job = Job::spawn("boom", |_| panic!("kaputt"));
        let (result, _) = finish(&job);
        assert!(result.unwrap_err().to_string().contains("kaputt"));
    }

    #[test]
    fn notes_are_collected_not_printed() {
        let job = Job::now("noting", |_| {
            crate::notes::note("note: x");
            Ok(Outcome {
                text: "done".into(),
                notes: Vec::new(),
                failure: None,
            })
        });
        let (result, notes) = finish(&job);
        assert_eq!(result.unwrap().text, "done");
        assert_eq!(notes, ["note: x"]);
    }

    #[test]
    fn cancel_reaches_the_action() {
        let job = Job::spawn("waiting", |cancel: &Cancel| {
            while !cancel.is_cancelled() {
                std::thread::sleep(Duration::from_millis(2));
            }
            anyhow::bail!("stopped")
        });
        job.cancel();
        assert!(job.is_cancelled());
        assert!(finish(&job).0.is_err());
    }
}
