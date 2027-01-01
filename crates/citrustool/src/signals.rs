//! Ctrl+C, SIGTERM and (on Unix) SIGHUP cancel the running operation; the exit code tells which
//! one came.

use anyhow::Result;
use citrus_core::output::Cancel;

#[cfg(unix)]
mod imp {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicI32, Ordering};

    use anyhow::{Result, anyhow};
    use citrus_core::output::Cancel;

    static CANCEL: OnceLock<Cancel> = OnceLock::new();
    static SIGNAL: AtomicI32 = AtomicI32::new(0);

    extern "C" fn on_signal(signal: libc::c_int) {
        // Only atomic stores, signal() and raise(): async-signal-safe.
        if SIGNAL.swap(signal, Ordering::SeqCst) != 0 {
            // A second signal: the run did not stop on the first (say, blocked in a system
            // call), so the default action ends the process now.
            // SAFETY: both calls are async-signal-safe.
            unsafe {
                libc::signal(signal, libc::SIG_DFL);
                libc::raise(signal);
            }
            return;
        }
        if let Some(cancel) = CANCEL.get() {
            cancel.cancel();
        }
    }

    pub fn install(cancel: &Cancel) -> Result<()> {
        if CANCEL.set(cancel.clone()).is_err() {
            return Err(anyhow!("the signal handlers are already installed"));
        }
        for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            // SAFETY: `action` is fully initialised before use; the handler only does atomic
            // stores. SA_RESTART keeps file reads and writes from failing with EINTR.
            let installed = unsafe {
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as usize;
                action.sa_flags = libc::SA_RESTART;
                libc::sigemptyset(&mut action.sa_mask);
                libc::sigaction(signal, &action, std::ptr::null_mut())
            };
            if installed != 0 {
                return Err(anyhow!(
                    "cannot install the signal handler: {}",
                    std::io::Error::last_os_error()
                ));
            }
        }
        Ok(())
    }

    pub fn exit_code() -> u8 {
        match SIGNAL.load(Ordering::SeqCst) {
            libc::SIGTERM => 128 + libc::SIGTERM as u8,
            libc::SIGHUP => 128 + libc::SIGHUP as u8,
            _ => 128 + libc::SIGINT as u8,
        }
    }
}

#[cfg(not(unix))]
mod imp {
    use anyhow::{Result, anyhow};
    use citrus_core::output::Cancel;

    pub fn install(cancel: &Cancel) -> Result<()> {
        let handler = cancel.clone();
        ctrlc::set_handler(move || handler.cancel())
            .map_err(|err| anyhow!("cannot install the Ctrl+C handler: {err}"))
    }

    pub fn exit_code() -> u8 {
        130
    }
}

/// Makes Ctrl+C, SIGTERM and (on Unix) SIGHUP set `cancel`. Call once per process.
pub fn install(cancel: &Cancel) -> Result<()> {
    imp::install(cancel)
}

/// For a command that saves into a project: Ctrl+C and the like let it finish the file it writes
/// (a second one does not). What looks at the flag given back stops between two files.
pub fn after_writing() -> Cancel {
    static SHARED: std::sync::OnceLock<Cancel> = std::sync::OnceLock::new();
    SHARED
        .get_or_init(|| {
            let cancel = Cancel::default();
            // without a handler a signal ends the process at once
            let _ = install(&cancel);
            cancel
        })
        .clone()
}

/// The exit code for a cancelled run: 128 + the signal number (130 for SIGINT, 143 for SIGTERM,
/// 129 for SIGHUP).
pub fn exit_code() -> u8 {
    imp::exit_code()
}
