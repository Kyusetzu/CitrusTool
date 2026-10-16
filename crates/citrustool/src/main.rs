mod keys_cmd;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "citrustool",
    version,
    about = "Unpack and rebuild Nintendo 3DS titles"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Work with the key file
    #[command(subcommand)]
    Keys(KeysCommand),
}

#[derive(Subcommand)]
enum KeysCommand {
    /// Show which keys for 3DS titles the key file has
    Status {
        /// Key file to read instead of the default one in the config directory
        #[arg(long, value_name = "FILE")]
        keys: Option<PathBuf>,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Keys(KeysCommand::Status { keys }) => keys_cmd::run_status(keys.as_deref()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            // Top-level message only: core errors already include their cause.
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}
