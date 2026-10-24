use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use citrustool::keys_cmd::ExportFormat;
use citrustool::{
    build_cmd, decompress_cmd, export_elf_cmd, extract_cmd, info_cmd, is_cancelled, keys_cmd,
    layeredfs_cmd, new_cmd, send_cmd, signals, verify_cmd,
};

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
        /// The file to unpack: a CIA, NCCH or CCI into a project; an ExeFS, RomFS or FIRM into a
        /// plain folder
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
    /// Build an unchanged project back into its CIA file, bit for bit
    Build {
        /// The project folder made by `extract`
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        /// The file to write (a CIA, NCCH or CCI like the source, or a CIA with --as cia)
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
        /// Key file to read instead of the default one in the config directory
        #[arg(long, value_name = "FILE")]
        keys: Option<PathBuf>,
        /// Replace FILE if it already exists
        #[arg(long)]
        force: bool,
        /// Do not verify the built file
        #[arg(long)]
        no_verify: bool,
        /// Write the NCCH and CIA unencrypted, even for an unchanged project (the default for
        /// changed projects; needs no keys)
        #[arg(long, conflicts_with = "keep_crypto")]
        no_crypto: bool,
        /// Encrypt a changed project like the original (needs the keys)
        #[arg(long)]
        keep_crypto: bool,
        /// What to build: the project's own kind, or (for a CCI or NCCH project) an installable CIA
        #[arg(long = "as", value_enum, default_value = "same", value_name = "KIND")]
        as_kind: BuildAs,
    },
    /// Export a project's changes as a Luma3DS game-patching folder (luma/titles/<TitleID>/), or
    /// put them straight into AzaharPlus, onto an SD card or onto a 3DS
    Layeredfs {
        /// The project folder
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        /// The folder to create; it receives luma/titles/<TitleID>/
        #[arg(
            short,
            long,
            value_name = "DIR",
            required_unless_present = "to",
            conflicts_with = "to"
        )]
        output: Option<PathBuf>,
        /// Where the mod goes instead: azahar, sd:<card folder> or ftp://<3DS address>[:port]
        #[arg(long, value_name = "DESTINATION")]
        to: Option<String>,
        /// AzaharPlus's data folder, if it is not found on its own
        #[arg(long, value_name = "DIR")]
        azahar: Option<PathBuf>,
        /// Replace an existing mod for the title: with --to also a mod CitrusTool did not write,
        /// from another project, or left unfinished (with -o: an earlier export)
        #[arg(long, alias = "force")]
        replace: bool,
    },
    /// Send a CIA to a 3DS: over FTP into a folder on the SD card, or with FBI's network install
    Send {
        /// The CIA
        #[arg(value_name = "CIA")]
        cia: PathBuf,
        /// The 3DS's FTP server (ftpd), as address[:port]
        #[arg(
            long,
            value_name = "ADDRESS",
            required_unless_present = "fbi",
            conflicts_with = "fbi"
        )]
        ftp: Option<String>,
        /// The SD-card folder for --ftp
        #[arg(long, value_name = "FOLDER", default_value = "/cias")]
        folder: String,
        /// The 3DS with FBI open in Remote Install > Receive URLs over the network, as address[:port]
        #[arg(long, value_name = "ADDRESS")]
        fbi: Option<String>,
    },
    /// Decompress BLZ-compressed code (an ExeFS `.code`, ctrtool's "LZSS") into plain code
    Decompress {
        /// The compressed code
        #[arg(value_name = "INPUT")]
        input: PathBuf,
        /// The file to write
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
        /// Replace FILE if it already exists
        #[arg(long)]
        force: bool,
    },
    /// Export the game code as an ARM ELF for Ghidra
    ExportElf {
        /// A project folder, a CXI or a CIA
        #[arg(value_name = "INPUT")]
        input: PathBuf,
        /// The ELF file to write
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
        /// Key file to read instead of the default one in the config directory
        #[arg(long, value_name = "FILE")]
        keys: Option<PathBuf>,
        /// Replace FILE if it already exists
        #[arg(long)]
        force: bool,
    },
    /// Make a new CXI project from an ARM ELF (homebrew), without RSF
    New {
        /// The ELF, as devkitARM links it (text at 0x00100000)
        #[arg(value_name = "ELF")]
        elf: PathBuf,
        /// The project folder to create
        #[arg(short, long, value_name = "DIR")]
        output: PathBuf,
        /// Title ID, hexadecimal, starting with 00040000 [default: 000400000FF3FF00]
        #[arg(long, value_name = "HEX")]
        title_id: Option<String>,
        /// ExHeader name, 1 to 8 ASCII letters, digits, '_' or '-' [default: from the ELF's name]
        #[arg(long, value_name = "TEXT")]
        name: Option<String>,
        /// Product code, up to 16 characters [default: CTR-P-CTAP]
        #[arg(long, value_name = "TEXT")]
        product_code: Option<String>,
        /// Stack size, a multiple of 0x1000 [default: 0x40000]
        #[arg(long, value_name = "N")]
        stack_size: Option<String>,
        /// SMDH icon (0x36C0 bytes)
        #[arg(long, value_name = "FILE")]
        icon: Option<PathBuf>,
        /// Banner (a BNR file)
        #[arg(long, value_name = "FILE")]
        banner: Option<PathBuf>,
        /// Logo: homebrew, none, or a logo file (a file named "homebrew" or "none" needs a path
        /// such as ./none) [default: homebrew]
        #[arg(long, value_name = "LOGO")]
        logo: Option<String>,
        /// A folder whose files become the RomFS
        #[arg(long, value_name = "DIR")]
        romfs: Option<PathBuf>,
        /// Replace the project folder if it already exists
        #[arg(long)]
        force: bool,
    },
    /// Check the structure, every hash and every signature of a CIA file
    Verify {
        /// The CIA file to check
        #[arg(value_name = "FILE")]
        file: PathBuf,
        /// Key file to read instead of the default one in the config directory
        #[arg(long, value_name = "FILE")]
        keys: Option<PathBuf>,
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

/// What `build --as` produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum BuildAs {
    /// The kind the project was extracted from
    Same,
    /// A CIA (CCI and NCCH projects only)
    Cia,
    /// A CCI (CIA projects of games only)
    Cci,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Info { file, keys } => info_cmd::run_info(&file, keys.as_deref()),
        Command::Build {
            project,
            output,
            keys,
            force,
            no_verify,
            no_crypto,
            keep_crypto,
            as_kind,
        } => build_cmd::run_build(
            &project,
            &output,
            keys.as_deref(),
            build_cmd::BuildOptions {
                force,
                no_verify,
                no_crypto,
                keep_crypto,
                as_cia: as_kind == BuildAs::Cia,
                as_cci: as_kind == BuildAs::Cci,
            },
        ),
        Command::Verify { file, keys } => verify_cmd::run_verify(&file, keys.as_deref()),
        Command::Decompress {
            input,
            output,
            force,
        } => decompress_cmd::run_decompress(&input, &output, force),
        Command::ExportElf {
            input,
            output,
            keys,
            force,
        } => export_elf_cmd::run_export_elf(&input, &output, keys.as_deref(), force),
        Command::Layeredfs {
            project,
            output,
            to,
            azahar,
            replace,
        } => layeredfs_cmd::run_layeredfs(
            &project,
            output.as_deref(),
            to.as_deref(),
            azahar.as_deref(),
            replace,
        ),
        Command::Send {
            cia,
            ftp,
            folder,
            fbi,
        } => send_cmd::run_send(&cia, ftp.as_deref(), &folder, fbi.as_deref()),
        Command::Extract {
            file,
            output,
            keys,
            force,
        } => extract_cmd::run_extract(&file, &output, keys.as_deref(), force),
        Command::New {
            elf,
            output,
            title_id,
            name,
            product_code,
            stack_size,
            icon,
            banner,
            logo,
            romfs,
            force,
        } => new_cmd::run_new(
            &elf,
            &output,
            new_cmd::NewOptions {
                title_id,
                name,
                product_code,
                stack_size,
                icon,
                banner,
                logo,
                romfs,
                force,
            },
        ),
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
            if is_cancelled(&err) {
                // The shell convention: 128 + the signal number.
                ExitCode::from(signals::exit_code())
            } else {
                ExitCode::FAILURE
            }
        }
    }
}
