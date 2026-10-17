//! `citrustool-gui`: a desktop UI for CitrusTool's info, verify, extract and build.

// no console window next to the GUI on Windows; startup errors are shown in a dialog instead
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::process::ExitCode;

use citrustool_gui::GuiApp;
use citrustool_gui::state::GuiState;
use clap::Parser;

#[derive(Parser)]
#[command(
    name = "citrustool-gui",
    version,
    about = "A desktop UI for CitrusTool: browse, inspect, verify, extract and build 3DS titles"
)]
struct Cli {
    /// The folder to start in [default: the current folder]
    #[arg(value_name = "DIR")]
    dir: Option<PathBuf>,
    /// Key file to read instead of the default one in the config directory
    #[arg(long, value_name = "FILE")]
    keys: Option<PathBuf>,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let dir = match cli.dir.map_or_else(std::env::current_dir, Ok) {
        Ok(dir) => dir,
        Err(err) => {
            startup_error(&format!("cannot determine the folder to start in: {err}"));
            return ExitCode::FAILURE;
        }
    };
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("CitrusTool")
            .with_inner_size([1100.0, 700.0]),
        ..Default::default()
    };
    let state = GuiState::new(dir, cli.keys);
    match eframe::run_native(
        "CitrusTool",
        options,
        Box::new(|_| Ok(Box::new(GuiApp { state }))),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            startup_error(&format!("cannot open the window: {err}"));
            ExitCode::FAILURE
        }
    }
}

/// Reports an error before or instead of the window: on stderr, and on Windows (where release
/// builds have no console) in a message box.
fn startup_error(message: &str) {
    eprintln!("error: {message}");
    #[cfg(windows)]
    {
        let _ = rfd::MessageDialog::new()
            .set_title("CitrusTool")
            .set_description(message)
            .set_level(rfd::MessageLevel::Error)
            .show();
    }
}
