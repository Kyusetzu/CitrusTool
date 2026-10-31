//! `citrustool-tui`: a terminal UI for CitrusTool's info, verify, extract and build.

use std::path::PathBuf;
use std::process::ExitCode;

use citrustool_tui::{app, terminal};
use clap::Parser;

#[derive(Parser)]
#[command(
    name = "citrustool-tui",
    version,
    about = "A terminal UI for CitrusTool: browse, inspect, verify, extract and build 3DS titles"
)]
struct Cli {
    /// The folder to start in [default: the folder last browsed, else the current folder]
    #[arg(value_name = "DIR")]
    dir: Option<PathBuf>,
    /// Key file to read instead of the default one in the config directory
    #[arg(long, value_name = "FILE")]
    keys: Option<PathBuf>,
}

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
            eprintln!("error: cannot determine the folder to start in: {err}");
            return ExitCode::FAILURE;
        }
    };
    let mut app = app::App::new(dir, cli.keys);
    // the app reads the default key file when none is given (tests never do)
    app.default_keys = true;
    app.settings_file = settings_file;
    app.settings = settings;
    app.places = Some(citrustool::deliver::places::PlacesEnv::current());
    app.mount_roots = citrustool::deliver::places::default_mount_roots();
    match terminal::run(&mut app) {
        // ended by SIGTERM or SIGHUP: the shell convention, as the CLI does
        Ok(()) if app.terminate.is_cancelled() => ExitCode::from(citrustool::signals::exit_code()),
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err:#}");
            ExitCode::FAILURE
        }
    }
}
