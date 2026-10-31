use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use citrustool::keys_cmd::ExportFormat;
use citrustool::{
    audio_cmd, build_cmd, decompress_cmd, export_elf_cmd, extract_cmd, files_cmd, info_cmd,
    is_cancelled, keys_cmd, layeredfs_cmd, new_cmd, send_cmd, signals, text_cmd, texture_cmd,
    verify_cmd,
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
    /// List a project's files with what each one is (text, model, texture, sound, …)
    Files {
        /// The project folder
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        /// Only files of this kind (text, model, texture, animation, layout, archive, font, sound, shader, effect, code, system, compressed)
        #[arg(long, value_name = "KIND")]
        kind: Option<String>,
        /// Only files changed since unpacking
        #[arg(long)]
        changed: bool,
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
    /// Game text (CitrusTool-Text): list, show, search, edit, export and import messages
    #[command(subcommand)]
    Text(TextCommand),
    /// Game textures (CitrusTool-Texture): list, export as PNG, import changed PNGs, restore
    #[command(subcommand)]
    Texture(TextureCommand),
    /// Music and sound effects (CitrusTool-Audio): list, export as WAV, import, replace, restore
    #[command(subcommand)]
    Audio(AudioCommand),
    /// Work with the key file
    #[command(subcommand)]
    Keys(KeysCommand),
}

/// Which message: by label or by index (one of the two).
#[derive(clap::Args)]
#[group(multiple = false)]
struct MessageArgs {
    /// The message's label
    #[arg(long, value_name = "LABEL")]
    label: Option<String>,
    /// The message's index (for files without labels)
    #[arg(long, value_name = "N")]
    index: Option<usize>,
}

impl MessageArgs {
    fn which(&self) -> Option<text_cmd::Which> {
        match (&self.label, self.index) {
            (Some(label), _) => Some(text_cmd::Which::Label(label.clone())),
            (None, Some(index)) => Some(text_cmd::Which::Index(index)),
            (None, None) => None,
        }
    }
}

#[derive(Subcommand)]
enum TextureCommand {
    /// List the project's texture files, or with FILE that file's textures
    List {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        /// A texture file (project-relative path)
        #[arg(value_name = "FILE")]
        file: Option<String>,
    },
    /// Export textures as PNG files with a textures.toml for importing them back
    Export {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        /// The folder to write (new or empty)
        #[arg(short, long, value_name = "FOLDER")]
        output: PathBuf,
        /// Only files whose project-relative path starts with this
        #[arg(long, value_name = "PATH")]
        only: Option<String>,
        /// Only files changed since unpacking
        #[arg(long)]
        changed: bool,
        /// Export into a folder that is not empty
        #[arg(long)]
        force: bool,
    },
    /// Import the PNGs of an export folder that changed: shows what changes, writes with --apply
    Import {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        /// The export folder
        #[arg(value_name = "FOLDER")]
        folder: PathBuf,
        /// Write the changes
        #[arg(long)]
        apply: bool,
    },
    /// Put a texture file back as unpacked
    Restore {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "FILE")]
        file: String,
    },
}

#[derive(Subcommand)]
enum AudioCommand {
    /// List the project's music streams and sound archives, or with FILE its items
    List {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        /// An audio file (project-relative path)
        #[arg(value_name = "FILE")]
        file: Option<String>,
    },
    /// Export music and effects as WAV files with an audio.toml for importing them back
    Export {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        /// The folder to write (new or empty)
        #[arg(short, long, value_name = "FOLDER")]
        output: PathBuf,
        /// Only files whose project-relative path starts with this
        #[arg(long, value_name = "PATH")]
        only: Option<String>,
        /// Only files changed since unpacking
        #[arg(long)]
        changed: bool,
        /// Only the music streams
        #[arg(long)]
        streams: bool,
        /// Only the sound effects (the sound archive's waves)
        #[arg(long)]
        effects: bool,
        /// Export into a folder that is not empty
        #[arg(long)]
        force: bool,
    },
    /// Import the changed files of an export folder (WAV, or FLAC/OGG/MP3 of the same name): shows what changes, writes with --apply
    Import {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        /// The export folder
        #[arg(value_name = "FOLDER")]
        folder: PathBuf,
        /// Write the changes
        #[arg(long)]
        apply: bool,
        /// For a whole piece replacing a stream of several tracks: mute or keep its other tracks
        #[arg(long, value_name = "mute|keep", value_parser = parse_others)]
        others: Option<citrustool_audio::project::Others>,
    },
    /// Replace one item with an audio file (WAV, FLAC, OGG, MP3), or without SOURCE edit it as it is
    Replace {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        /// A stream's path, or an archive wave as PATH#NAME/003 (see `audio list`)
        #[arg(value_name = "ITEM")]
        item: String,
        /// The new audio; converted to the item's rate and channels
        #[arg(value_name = "SOURCE")]
        source: Option<PathBuf>,
        /// Loop from..to in the source's time (as --trim): samples (14336), seconds (12.5) or m:ss.mmm
        #[arg(long = "loop", value_name = "FROM..TO")]
        looping: Option<String>,
        /// Do not loop
        #[arg(long, conflicts_with = "looping")]
        no_loop: bool,
        /// Keep only from..to (in the source's time)
        #[arg(long, value_name = "FROM..TO")]
        trim: Option<String>,
        /// Change the level in dB (negative is quieter)
        #[arg(long, value_name = "DB", allow_hyphen_values = true)]
        gain: Option<f32>,
        /// Bring the loudest sample just below full scale
        #[arg(long, conflicts_with = "gain")]
        normalise: bool,
        /// Replace only this track of a stream of several (from 1); it is fitted to the stream
        #[arg(long, value_name = "N")]
        track: Option<usize>,
        /// For a whole piece replacing a stream of several tracks: mute or keep its other tracks
        #[arg(long, value_name = "mute|keep", value_parser = parse_others, conflicts_with = "track")]
        others: Option<citrustool_audio::project::Others>,
    },
    /// Put an audio file back as unpacked
    Restore {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "FILE")]
        file: String,
    },
}

#[derive(Subcommand)]
enum TextCommand {
    /// List the project's text files with their kind, parts and message counts
    List {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        /// Only files of this class (dialogue, strings, letter, …)
        #[arg(long, value_name = "CLASS")]
        class: Option<String>,
    },
    /// Show messages as markup, with the check whether each line fits the text box
    Show {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        /// The text file: its path, its RomFS path, or its name
        #[arg(value_name = "FILE")]
        file: String,
        /// Only this part (a language name, or its number)
        #[arg(long, value_name = "PART")]
        part: Option<String>,
        #[command(flatten)]
        message: MessageArgs,
    },
    /// Search the text of all files
    Search {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "QUERY")]
        query: String,
        #[arg(long, value_name = "CLASS")]
        class: Option<String>,
        #[arg(long, value_name = "PART")]
        part: Option<String>,
        /// Search the markup (tags included) instead of the plain text
        #[arg(long)]
        markup: bool,
    },
    /// Export the text as CSV for translating
    Export {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(short, long, value_name = "CSV")]
        output: PathBuf,
        #[arg(long, value_name = "CLASS")]
        class: Option<String>,
        /// Only this text file
        #[arg(long, value_name = "FILE")]
        file: Option<String>,
        /// Replace CSV if it already exists
        #[arg(long)]
        force: bool,
    },
    /// Import a CSV made by export: shows what changes, and writes with --apply
    Import {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "CSV")]
        csv: PathBuf,
        /// Write the files whose rows have no errors
        #[arg(long)]
        apply: bool,
    },
    /// Set one message from markup and save the file
    Set {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "FILE")]
        file: String,
        /// The part to change (the first one when left out)
        #[arg(long, value_name = "PART")]
        part: Option<String>,
        #[command(flatten)]
        message: MessageArgs,
        /// The new text as markup, or - to read it from standard input
        #[arg(long, value_name = "MARKUP", allow_hyphen_values = true)]
        text: String,
    },
    /// Check every message against its text box and every saved file against its size
    Check {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(long, value_name = "CLASS")]
        class: Option<String>,
    },
    /// Put the original of a file (or with --label/--index, of one message) back
    Restore {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "FILE")]
        file: String,
        #[arg(long, value_name = "PART")]
        part: Option<String>,
        #[command(flatten)]
        message: MessageArgs,
    },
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

fn parse_others(text: &str) -> Result<citrustool_audio::project::Others, String> {
    citrustool::front::audio::parse_others(text).ok_or_else(|| "mute or keep".to_string())
}

fn run_audio(command: AudioCommand) -> anyhow::Result<()> {
    match command {
        AudioCommand::List { project, file } => audio_cmd::run_list(&project, file.as_deref()),
        AudioCommand::Export {
            project,
            output,
            only,
            changed,
            streams,
            effects,
            force,
        } => audio_cmd::run_export(
            &project,
            &output,
            &audio_cmd::ExportChoice {
                prefix: only.as_deref(),
                changed,
                streams,
                effects,
                force,
            },
        ),
        AudioCommand::Import {
            project,
            folder,
            apply,
            others,
        } => audio_cmd::run_import(&project, &folder, apply, others),
        AudioCommand::Replace {
            project,
            item,
            source,
            looping,
            no_loop,
            trim,
            gain,
            normalise,
            track,
            others,
        } => audio_cmd::run_replace(
            &project,
            &item,
            source.as_deref(),
            &audio_cmd::EditFlags {
                looping: looping.as_deref(),
                no_loop,
                trim: trim.as_deref(),
                gain,
                normalise,
                track,
                others,
            },
        ),
        AudioCommand::Restore { project, file } => audio_cmd::run_restore(&project, &file),
    }
}

fn run_texture(command: TextureCommand) -> anyhow::Result<()> {
    match command {
        TextureCommand::List { project, file } => texture_cmd::run_list(&project, file.as_deref()),
        TextureCommand::Export {
            project,
            output,
            only,
            changed,
            force,
        } => texture_cmd::run_export(&project, &output, only.as_deref(), changed, force),
        TextureCommand::Import {
            project,
            folder,
            apply,
        } => texture_cmd::run_import(&project, &folder, apply),
        TextureCommand::Restore { project, file } => texture_cmd::run_restore(&project, &file),
    }
}

fn run_text(command: TextCommand) -> anyhow::Result<()> {
    match command {
        TextCommand::List { project, class } => text_cmd::run_list(&project, class.as_deref()),
        TextCommand::Show {
            project,
            file,
            part,
            message,
        } => text_cmd::run_show(&project, &file, part.as_deref(), message.which().as_ref()),
        TextCommand::Search {
            project,
            query,
            class,
            part,
            markup,
        } => text_cmd::run_search(&project, &query, class.as_deref(), part.as_deref(), markup),
        TextCommand::Export {
            project,
            output,
            class,
            file,
            force,
        } => text_cmd::run_export(&project, &output, class.as_deref(), file.as_deref(), force),
        TextCommand::Import {
            project,
            csv,
            apply,
        } => text_cmd::run_import(&project, &csv, apply),
        TextCommand::Set {
            project,
            file,
            part,
            message,
            text,
        } => {
            let which = message
                .which()
                .ok_or_else(|| anyhow::anyhow!("say which message: --label or --index"))?;
            text_cmd::run_set(&project, &file, part.as_deref(), &which, &text)
        }
        TextCommand::Check { project, class } => text_cmd::run_check(&project, class.as_deref()),
        TextCommand::Restore {
            project,
            file,
            part,
            message,
        } => text_cmd::run_restore(&project, &file, part.as_deref(), message.which().as_ref()),
    }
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
        Command::Files {
            project,
            kind,
            changed,
        } => files_cmd::run_files(&project, kind.as_deref(), changed),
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
        Command::Text(command) => run_text(command),
        Command::Texture(command) => run_texture(command),
        Command::Audio(command) => run_audio(command),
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
