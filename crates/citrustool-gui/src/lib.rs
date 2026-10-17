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
        ui::draw(ui, &mut self.state);
        if self.state.is_busy() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }
    }
}
