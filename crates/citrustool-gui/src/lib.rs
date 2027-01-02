//! `citrustool-gui` as a library: the GUI state model and its drawing. The binary only parses its
//! arguments and opens the window; tests drive the state and the UI headless.

#[macro_use]
pub mod keys;

pub mod archive;
pub mod audio;
pub mod course;
pub mod icon;
pub mod icons;
pub mod layout;
pub mod look;
pub mod model;
pub mod player;
pub mod scheme;
pub mod song;
pub mod sound_tree;
pub mod state;
pub mod text;
pub mod texture;
pub mod theme;
pub mod ui;
pub mod video;
pub mod widgets;

/// The eframe application: the state, advanced in `logic` (which eframe also runs while the
/// window is hidden) and drawn in `ui`.
pub struct GuiApp {
    pub state: state::GuiState,
    icon: icon::WindowIcon,
}

impl GuiApp {
    pub fn new(state: state::GuiState) -> Self {
        Self {
            state,
            icon: icon::WindowIcon::default(),
        }
    }
}

/// What one frame does about closing the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseStep {
    /// Nothing to do.
    Open,
    /// Keep the window: a running action is being cancelled first.
    Hold,
    /// Let the window close (or close it, once the cancelled action has ended).
    Close,
}

/// Advances `state` by one frame and decides about closing; `requested` is the window's close
/// request this frame. A close during an action cancels it and waits for it to end (at most
/// [`state::CLOSE_WAIT`]).
pub fn close_step(state: &mut state::GuiState, requested: bool) -> CloseStep {
    state.tick();
    let layout = state
        .unsaved_layout()
        .or_else(|| state.unsaved_shader())
        .or_else(|| state.unsaved_names());
    if state.unsaved_text().is_none() && layout.is_none() {
        state.close_anyway = false;
    }
    // unsaved text edits: the first close only says so
    if requested
        && !state.close_anyway
        && let Some((_, path)) = state.unsaved_text()
    {
        state.close_anyway = true;
        state.status = Some(state::Status::Error(format!(
            "Unsaved text edits in {path}: save them, or close again to discard them"
        )));
        return CloseStep::Hold;
    }
    if requested
        && !state.close_anyway
        && let Some(path) = layout
    {
        state.close_anyway = true;
        state.status = Some(state::Status::Error(format!(
            "Unsaved changes in {path}: save them, or close again to discard them"
        )));
        return CloseStep::Hold;
    }
    if requested && !state.can_close() {
        state.request_close();
        return CloseStep::Hold;
    }
    if requested {
        return CloseStep::Close;
    }
    match (state.is_closing(), state.can_close()) {
        (false, _) => CloseStep::Open,
        (true, false) => CloseStep::Hold,
        (true, true) => CloseStep::Close,
    }
}

impl eframe::App for GuiApp {
    fn logic(&mut self, ctx: &eframe::egui::Context, _frame: &mut eframe::Frame) {
        use eframe::egui::ViewportCommand;
        let requested = ctx.input(|i| i.viewport().close_requested());
        match close_step(&mut self.state, requested) {
            CloseStep::Hold if requested => ctx.send_viewport_cmd(ViewportCommand::CancelClose),
            CloseStep::Close if !requested => ctx.send_viewport_cmd(ViewportCommand::Close),
            _ => {}
        }
        // the logo follows the theme, also when the system theme changes while the app runs
        if let Some(icon) = self.icon.update(ctx.theme()) {
            ctx.send_viewport_cmd(ViewportCommand::Icon(Some(icon)));
        }
        if self.state.is_busy() {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    fn ui(&mut self, ui: &mut eframe::egui::Ui, _frame: &mut eframe::Frame) {
        ui::draw(ui, &mut self.state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use citrus_core::output::Cancel;

    fn waiting(cancel: &Cancel) -> anyhow::Result<citrustool::ops::Outcome> {
        while !cancel.is_cancelled() {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        Err(citrus_core::build::BuildError::Cancelled.into())
    }

    #[test]
    fn close_waits_for_a_running_action() {
        let mut state = state::GuiState::new(".".into(), None);
        assert_eq!(close_step(&mut state, true), CloseStep::Close);
        state.start("waiting", waiting);
        assert_eq!(close_step(&mut state, true), CloseStep::Hold);
        assert!(state.is_closing());
        let mut step = CloseStep::Hold;
        for _ in 0..400 {
            step = close_step(&mut state, false);
            if step != CloseStep::Hold {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(step, CloseStep::Close);
    }
}
