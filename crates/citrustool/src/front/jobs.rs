//! Running an action on its own thread, so that a UI stays responsive and can cancel it.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use crate::ops::Outcome;
use anyhow::{Result, anyhow};
use citrus_core::output::Cancel;

/// The name of the threads jobs run on.
pub const JOB_THREAD: &str = "citrustool-job";

/// Whether the panic hook prints a panic of the thread named `name`: a job's panic is caught and
/// shown as an error report, so its message must not also reach the terminal behind a UI.
pub fn prints_panic_of(name: Option<&str>) -> bool {
    name != Some(JOB_THREAD)
}

/// Installs, once per process, a panic hook in front of the current one that stays quiet for job
/// threads (see [`prints_panic_of`]).
fn quiet_job_panics() {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if prints_panic_of(thread::current().name()) {
                previous(info);
            }
        }));
    });
}

/// One action in progress.
pub struct Job {
    pub what: String,
    cancel: Cancel,
    rx: Receiver<(Result<Outcome>, Vec<String>)>,
    progress: Option<crate::deliver::Progress>,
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
        quiet_job_panics();
        let spawned = thread::Builder::new()
            .name(JOB_THREAD.to_string())
            .spawn(move || {
                let _ = tx.send(run(f, &job_cancel));
            });
        // a failed spawn drops the sender: poll then reports "ended without a result"
        drop(spawned);
        Job {
            what: what.into(),
            cancel,
            rx,
            progress: None,
        }
    }

    /// Starts `f` like [`Job::spawn`]; `progress` is what `f` reports its progress to.
    pub fn spawn_with_progress(
        what: impl Into<String>,
        progress: crate::deliver::Progress,
        f: impl FnOnce(&Cancel) -> Result<Outcome> + Send + 'static,
    ) -> Job {
        Self::spawn(what, f).with_progress(progress)
    }

    /// The job, showing `progress`.
    pub fn with_progress(mut self, progress: crate::deliver::Progress) -> Job {
        self.progress = Some(progress);
        self
    }

    /// How far the job has got, if it reports progress and has started reporting.
    pub fn progress(&self) -> Option<String> {
        self.progress.as_ref().and_then(|progress| progress.text())
    }

    /// The share done (0 to 1), if the job packs and has started reporting.
    pub fn share(&self) -> Option<f32> {
        self.progress.as_ref().and_then(|progress| progress.share())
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
            progress: None,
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

    #[test]
    fn job_progress_is_visible() {
        let progress = crate::deliver::Progress::default();
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let job = Job::spawn_with_progress("send", progress.clone(), move |_: &Cancel| {
            progress.set(3, 12, 1_200_000);
            rx.recv().ok();
            Ok(Outcome::default())
        });
        let started = std::time::Instant::now();
        while job.progress().is_none() && started.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(job.progress().as_deref(), Some("3/12 files, 1.2 MB"));
        tx.send(()).unwrap();
    }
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
                summary: None,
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

    #[test]
    fn jobs_run_on_named_threads_whose_panics_stay_quiet() {
        let job = Job::spawn("naming", |_| {
            Ok(Outcome {
                text: std::thread::current().name().unwrap_or("").to_string(),
                notes: Vec::new(),
                failure: None,
                summary: None,
            })
        });
        assert_eq!(finish(&job).0.unwrap().text, JOB_THREAD);
        assert!(!prints_panic_of(Some(JOB_THREAD)));
        assert!(prints_panic_of(Some("main")));
        assert!(prints_panic_of(None));
    }
}
