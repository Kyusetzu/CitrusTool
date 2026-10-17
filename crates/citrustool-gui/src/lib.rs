//! `citrustool-gui` as a library: the GUI state model and its drawing. The binary only parses its
//! arguments and opens the window; tests drive the state and the UI headless.

pub mod state;
pub mod ui;

/// The eframe application: the state, drawn each frame.
pub struct GuiApp {
    pub state: state::GuiState,
}

impl eframe::App for GuiApp {
    fn ui(&mut self, ui: &mut eframe::egui::Ui, _frame: &mut eframe::Frame) {
        self.state.tick();
        let close = ui.ctx().input(|i| i.viewport().close_requested());
        if close && !self.state.can_close() {
            // cancel the running action first; the window closes once it has ended
            ui.ctx()
                .send_viewport_cmd(eframe::egui::ViewportCommand::CancelClose);
            self.state.request_close();
        }
        if self.state.is_closing() && self.state.can_close() {
            ui.ctx()
                .send_viewport_cmd(eframe::egui::ViewportCommand::Close);
        }
        ui::draw(ui, &mut self.state);
        if self.state.is_busy() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }
    }
}
