//! The terminal: raw mode and the alternate screen for the UI's lifetime, restored on every exit,
//! including a panic (`ratatui::init` installs a hook that restores it first).

use std::time::Duration;

use anyhow::Result;
use ratatui::crossterm::event;

use crate::app::App;

/// Restores the terminal when dropped, whatever ends the loop.
struct Restore;

impl Drop for Restore {
    fn drop(&mut self) {
        ratatui::restore();
    }
}

/// Lets only panics on the thread `ui` reach the current panic hook (ratatui's, which restores the
/// terminal). A worker's panic is caught by its `catch_unwind` and shown as an error, so it must
/// not restore the terminal under the running UI.
pub fn filter_panic_hook(ui: std::thread::ThreadId) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().id() == ui {
            previous(info);
        }
    }));
}

/// Runs `app` until it quits.
pub fn run(app: &mut App) -> Result<()> {
    let mut terminal = ratatui::init();
    filter_panic_hook(std::thread::current().id());
    let _restore = Restore;
    while !app.should_quit() {
        terminal.draw(|frame| app.draw(frame))?;
        // a running action redraws its timer more often
        let wait = if app.is_running() { 50 } else { 250 };
        if event::poll(Duration::from_millis(wait))? {
            app.handle(event::read()?);
        }
        app.tick();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn only_ui_thread_panics_reach_the_restoring_hook() {
        let reached = Arc::new(AtomicBool::new(false));
        let flag = reached.clone();
        let original = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |_| flag.store(true, Ordering::SeqCst)));
        filter_panic_hook(std::thread::current().id());
        let job = crate::worker::Job::spawn("boom", |_| panic!("in a worker"));
        let result = loop {
            if let Some(result) = job.poll() {
                break result;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        let worker_reached = reached.load(Ordering::SeqCst);
        let ui = std::panic::catch_unwind(|| panic!("on the UI thread"));
        let ui_reached = reached.load(Ordering::SeqCst);
        std::panic::set_hook(original);
        assert!(result.is_err());
        assert!(!worker_reached, "a worker panic reached the restoring hook");
        assert!(ui.is_err() && ui_reached, "a UI-thread panic must reach it");
    }
}
