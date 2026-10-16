mod extract_cmd;
mod info_cmd;
mod keys_cmd;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use crate::keys_cmd::ExportFormat;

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
    /// Show the structure, crypto and hash status of a CIA file
    Info {
        /// The CIA file to inspect
        #[arg(value_name = "FILE")]
        file: PathBuf,
        /// Key file to read instead of the default one in the config directory
        #[arg(long, value_name = "FILE")]
        keys: Option<PathBuf>,
    },
    /// Unpack a CIA file into a new project folder
    Extract {
        /// The CIA file to unpack
        #[arg(value_name = "FILE")]
        file: PathBuf,
        /// The project folder to create
        #[arg(short, long, value_name = "DIR")]
        output: PathBuf,
        /// Key file to read instead of the default one in the config directory
        #[arg(long, value_name = "FILE")]
        keys: Option<PathBuf>,
        /// Replace the project folder if it already exists
        #[arg(long)]
        force: bool,
    },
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
    /// Import the keys of an Azahar or legacy Citra key file into the config directory
    Import {
        /// The key file to import
        #[arg(value_name = "FILE")]
        file: PathBuf,
        /// Replace the key file in the config directory if it already exists
        #[arg(long)]
        force: bool,
    },
    /// Write the keys of the key file to a file other emulators can use
    Export {
        /// Where to write the exported key file
        #[arg(value_name = "OUTPUT")]
        output: PathBuf,
        /// The format to write
        #[arg(long, value_enum, default_value_t = ExportFormat::Azahar)]
        format: ExportFormat,
        /// Key file to read instead of the default one in the config directory
        #[arg(long, value_name = "FILE")]
        keys: Option<PathBuf>,
        /// Replace OUTPUT if it already exists
        #[arg(long)]
        force: bool,
    },
    /// Derive the keys from a GodMode9 console dump (New 3DS) into the config directory
    Derive {
        /// The dump folder written by tools/gm9/CitrusToolDump.lua
        #[arg(value_name = "DUMP_DIR")]
        dump: PathBuf,
        /// Replace the key file in the config directory if it already exists
        #[arg(long)]
        force: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Info { file, keys } => info_cmd::run_info(&file, keys.as_deref()),
        Command::Extract {
            file,
            output,
            keys,
            force,
        } => extract_cmd::run_extract(&file, &output, keys.as_deref(), force),
        Command::Keys(KeysCommand::Status { keys }) => keys_cmd::run_status(keys.as_deref()),
        Command::Keys(KeysCommand::Import { file, force }) => keys_cmd::run_import(&file, force),
        Command::Keys(KeysCommand::Export {
            output,
            format,
            keys,
            force,
        }) => keys_cmd::run_export(&output, format, keys.as_deref(), force),
        Command::Keys(KeysCommand::Derive { dump, force }) => keys_cmd::run_derive(&dump, force),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            // Top-level message only: core errors already include their cause.
            eprintln!("error: {err}");
            if matches!(
                err.downcast_ref::<citrus_core::extract::ExtractError>(),
                Some(citrus_core::extract::ExtractError::Cancelled)
            ) {
                // The shell convention for a process stopped by SIGINT.
                ExitCode::from(130)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}
