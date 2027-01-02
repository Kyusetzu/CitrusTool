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
            // one that was to be ignored stays so: `nohup` lets a command outlive its terminal
            // SAFETY: `old` is a valid place for the action in force; nothing is changed.
            let ignored = unsafe {
                let mut old: libc::sigaction = std::mem::zeroed();
                libc::sigaction(signal, std::ptr::null(), &mut old) == 0
                    && old.sa_sigaction == libc::SIG_IGN
            };
            if ignored {
                continue;
            }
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

    /// Ends the process as the signal that came would have without a handler.
    pub fn end() -> ! {
        let signal = SIGNAL.load(Ordering::SeqCst);
        // SAFETY: both calls only concern this process; the default action ends it.
        unsafe {
            libc::signal(signal, libc::SIG_DFL);
            libc::raise(signal);
        }
        std::process::exit(i32::from(exit_code()))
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
        // as on Unix, a second Ctrl+C does not wait for the run to notice the first
        ctrlc::set_handler(move || match handler.is_cancelled() {
            false => handler.cancel(),
            true => end(),
        })
        .map_err(|err| anyhow!("cannot install the Ctrl+C handler: {err}"))
    }

    pub fn end() -> ! {
        std::process::exit(i32::from(exit_code()))
    }

    pub fn exit_code() -> u8 {
        130
    }
}

/// Makes Ctrl+C, SIGTERM and (on Unix) SIGHUP set `cancel`. Call once per process.
pub fn install(cancel: &Cancel) -> Result<()> {
    imp::install(cancel)
}

/// For an import that looks at the flag given back: Ctrl+C and the like stop it between two files
/// (a second one at once).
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

/// For any other command that saves into a project: Ctrl+C and the like end it at once, but a file
/// being written is finished first (a second one does not wait for it).
pub fn between_writes() {
    use std::time::Duration;
    let cancel = Cancel::default();
    if install(&cancel).is_err() {
        return;
    }
    let busy = || citrus_core::writing::busy() || citrustool_archive::writing::busy();
    std::thread::spawn(move || {
        let mut waited = 0;
        loop {
            if cancel.is_cancelled() {
                if !busy() {
                    citrus_core::writing::clear_scratch();
                    imp::end();
                }
                waited += 1;
                if waited == 30 {
                    eprintln!("finishing the file being written; press Ctrl+C again to stop now");
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    });
}

/// The exit code for a cancelled run: 128 + the signal number (130 for SIGINT, 143 for SIGTERM,
/// 129 for SIGHUP).
pub fn exit_code() -> u8 {
    imp::exit_code()
}
