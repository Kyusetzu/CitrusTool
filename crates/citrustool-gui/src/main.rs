//! `citrustool-gui`: a desktop UI for CitrusTool's info, verify, extract and build.

// no console window next to the GUI on Windows; startup errors are shown in a dialog instead
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::process::ExitCode;

use citrustool_gui::GuiApp;
use citrustool_gui::state::GuiState;
use clap::Parser;
use eframe::egui::{Theme, ThemePreference};

#[derive(Parser)]
#[command(
    name = "citrustool-gui",
    version,
    about = "A desktop UI for CitrusTool: browse, inspect, verify, extract and build 3DS titles"
)]
struct Cli {
    /// The folder to start in [default: the folder last browsed, else the current folder]
    #[arg(value_name = "DIR")]
    dir: Option<PathBuf>,
    /// Key file to read instead of the default one in the config directory
    #[arg(long, value_name = "FILE")]
    keys: Option<PathBuf>,
}

/// Where the GUI remembers the theme and seed choice, in CitrusTool's config folder.
const THEME_FILE: &str = "gui-theme";

fn main() -> ExitCode {
    let cli = Cli::parse();
    let settings_file = citrus_core::keys::default_config_dir()
        .map(|d| d.join(citrustool::front::settings::SETTINGS_FILE));
    let settings = settings_file
        .as_deref()
        .map(citrustool::front::settings::Settings::load)
        .unwrap_or_default();
    let dir = match citrustool::front::settings::start_folder(cli.dir, &settings) {
        Ok(dir) => dir,
        Err(err) => {
            startup_error(&format!("cannot determine the folder to start in: {err}"));
            return ExitCode::FAILURE;
        }
    };
    let mut state = GuiState::new(dir, cli.keys);
    // the app reads the default key file when none is given (tests never do)
    state.default_keys = true;
    state.reread_keys();
    state.theme_file = citrus_core::keys::default_config_dir().map(|d| d.join(THEME_FILE));
    state.settings_file = settings_file;
    state.settings = settings;
    // the app plays through the system's output (tests use a silent player)
    state.player = citrustool_gui::player::Player::system();
    state.model_threads = true;
    state.archive_threads = true;
    state.places = Some(citrustool::deliver::places::PlacesEnv::current());
    state.mount_roots = citrustool::deliver::places::default_mount_roots();
    state.refresh_sd_cards();
    if let Some(file) = &state.theme_file {
        let remembered = citrustool_gui::theme::load_preference(file);
        state.theme = remembered.theme;
        state.seed = remembered.seed;
    }
    // the first frame swaps in the icon for the theme egui settles on; until then the saved
    // choice decides, and "System" starts dark
    let start_theme = match state.theme {
        ThemePreference::Light => Theme::Light,
        ThemePreference::Dark | ThemePreference::System => Theme::Dark,
    };
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("CitrusTool")
            // matches the desktop entry (packaging/linux), so launchers group the window with it
            .with_app_id("citrustool-gui")
            .with_inner_size([1100.0, 700.0])
            .with_min_inner_size([640.0, 420.0])
            .with_icon(citrustool_gui::icon::window_icon(start_theme)),
        ..Default::default()
    };
    match eframe::run_native(
        "CitrusTool",
        options,
        Box::new(|cc| {
            // the fonts apply from the first pass on, before anything is laid out
            citrustool_gui::theme::install_fonts(&cc.egui_ctx, true);
            citrustool_gui::theme::apply(&cc.egui_ctx, state.seed_colour(), state.theme);
            Ok(Box::new(GuiApp::new(state)))
        }),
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
