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

/// Runs `app` until it quits.
pub fn run(app: &mut App) -> Result<()> {
    let mut terminal = ratatui::init();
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
