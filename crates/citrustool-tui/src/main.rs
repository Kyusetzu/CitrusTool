//! `citrustool-tui`: a terminal UI for CitrusTool's info, verify, extract and build.

mod app;
mod browser;
mod dialog;
mod report;
mod terminal;
mod worker;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;

#[derive(Parser)]
#[command(
    name = "citrustool-tui",
    version,
    about = "A terminal UI for CitrusTool: browse, inspect, verify, extract and build 3DS titles"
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
            eprintln!("error: cannot determine the folder to start in: {err}");
            return ExitCode::FAILURE;
        }
    };
    let mut app = app::App::new(dir, cli.keys);
    match terminal::run(&mut app) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err:#}");
            ExitCode::FAILURE
        }
    }
}
