use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use citrustool::keys_cmd::ExportFormat;
use citrustool::{
    audio_cmd, build_cmd, decompress_cmd, export_elf_cmd, extract_cmd, files_cmd, hex_cmd,
    info_cmd, is_cancelled, is_stdout_closed, keys_cmd, layeredfs_cmd, layout_cmd, model_cmd,
    new_cmd, send_cmd, signals, text_cmd, texture_cmd, verify_cmd, video_cmd,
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
    /// Show the structure, crypto and hash status of a title or file: CIA, CCI, NCCH and more
    Info {
        /// The file to inspect
        #[arg(value_name = "FILE")]
        file: PathBuf,
        /// Key file to read instead of the default one in the config directory
        #[arg(long, value_name = "FILE")]
        keys: Option<PathBuf>,
    },
    /// Unpack a title into a new project folder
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
    /// Build a project into a CIA, a game card image (.3ds) or an NCCH; an unchanged one bit for bit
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
        /// What to build. Without it: a CIA when FILE ends in .cia, else the project's own kind
        #[arg(long = "as", value_enum, value_name = "KIND")]
        as_kind: Option<BuildAs>,
        /// Write a CCI's data after the last partition (cci-tail.bin) as blank fill instead
        #[arg(long)]
        drop_cci_tail: bool,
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
        #[arg(long, value_name = "ADDRESS", conflicts_with = "fbi")]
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
        /// Only files of this kind (text, model, texture, animation, layout, archive, font, sound, video, shader, effect, code, system, compressed, empty)
        #[arg(long, value_name = "KIND")]
        kind: Option<String>,
        /// Only files changed since unpacking
        #[arg(long)]
        changed: bool,
        /// Leave out the members of containers (their kinds are read and cached otherwise)
        #[arg(long)]
        no_archives: bool,
    },
    /// Decompress BLZ-compressed code (an ExeFS `.code`, ctrtool's "LZSS") into plain code, or a
    /// loose LZ10-, LZ11-, Yaz0-, CX LH-, BLZ-, NDCF-, CRILAYLA- or Camelot-0x60-packed file
    /// into its plain bytes
    Decompress {
        /// The compressed code or packed file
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
        /// A project folder, a CXI, a CIA or a code module (.cro)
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
    /// Check the structure, every hash and every signature of a title
    Verify {
        /// The title, or another file `info` knows
        #[arg(value_name = "FILE")]
        file: PathBuf,
        /// Key file to read instead of the default one in the config directory
        #[arg(long, value_name = "FILE")]
        keys: Option<PathBuf>,
    },
    /// Game text (CitrusTool-Text): list, show, search, edit, export and import messages
    #[command(subcommand)]
    Text(TextCommand),
    /// Any file of the RomFS, byte by byte: what no sub-tool understands
    #[command(subcommand)]
    Hex(HexCommand),
    /// Game textures (CitrusTool-Texture): list, export as PNG, import changed PNGs, restore
    #[command(subcommand)]
    Texture(TextureCommand),
    /// Files inside a container (GARC, SARC, NARC, DARC, CPK, BG4, OBT, FARC, RZPK, LCPK, model and
    /// 2D packs, LZ chains): list, extract, replace, build back, restore
    #[command(subcommand)]
    Archive(ArchiveCommand),
    /// Music and sound effects (CitrusTool-Audio): list, export as WAV, import, replace, restore
    #[command(subcommand)]
    Audio(AudioCommand),
    /// Videos (CitrusTool-Video): list, save as AVI, as pictures or as sound
    #[command(subcommand)]
    Video(VideoCommand),
    /// 3D models (CitrusTool-Model): list, look into, change, bring meshes back, draw, export for model editors
    #[command(subcommand)]
    Model(ModelCommand),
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
enum ArchiveCommand {
    /// List the files of a container: size, kind and packing; nested containers' members below them
    List {
        /// The container: a loose file, or with --project a path inside the project; a member as FILE::0012
        #[arg(value_name = "FILE")]
        file: PathBuf,
        /// The project FILE lies in
        #[arg(long, value_name = "DIR")]
        project: Option<PathBuf>,
    },
    /// Write every file of a container to a new folder as plain bytes (LZ10, LZ11, Yaz0, CX LH and
    /// BLZ unpacked)
    Extract {
        /// The container: a loose file, or with --project a path inside the project; a member as FILE::0012
        #[arg(value_name = "FILE")]
        file: PathBuf,
        /// The new or empty folder to write to
        #[arg(short, long, value_name = "DIR")]
        output: PathBuf,
        /// Also write the members of every container inside to `<name>.members/`, at every level
        #[arg(long, alias = "packs")]
        nested: bool,
        /// The project FILE lies in
        #[arg(long, value_name = "DIR")]
        project: Option<PathBuf>,
    },
    /// Replace one file (0012, 0012.1, 0012::3 or a member's name) with the bytes of NEW
    Replace {
        /// The container: a loose file, or with --project a path inside the project; a member as FILE::0012
        #[arg(value_name = "FILE")]
        file: PathBuf,
        /// The member below FILE, one segment per level: 0012, 0012.1, 0012::3, 0012::a/b.bin
        #[arg(value_name = "ADDRESS")]
        address: String,
        /// The file with the new bytes
        #[arg(value_name = "NEW")]
        new: PathBuf,
        /// A loose file: write the result to this new file
        #[arg(short, long, value_name = "OUT")]
        output: Option<PathBuf>,
        /// A loose file: change the file itself (no copy of the original is kept)
        #[arg(long)]
        in_place: bool,
        /// The project FILE lies in
        #[arg(long, value_name = "DIR")]
        project: Option<PathBuf>,
    },
    /// Write the changes of a folder made by `extract` back into the container
    Build {
        /// A folder made by extract
        #[arg(value_name = "DIR")]
        folder: PathBuf,
        /// The container: a loose file, or with --project a path inside the project; a member as FILE::0012
        #[arg(value_name = "FILE")]
        file: PathBuf,
        /// Show what would change, write nothing
        #[arg(long)]
        dry_run: bool,
        /// A loose file: write the result to this new file
        #[arg(short, long, value_name = "OUT")]
        output: Option<PathBuf>,
        /// A loose file: change the file itself (no copy of the original is kept)
        #[arg(long)]
        in_place: bool,
        /// The project FILE lies in
        #[arg(long, value_name = "DIR")]
        project: Option<PathBuf>,
    },
    /// Put a project's container back as unpacked, or one member of it
    Restore {
        /// The container's path inside the project; a member as FILE::0012
        #[arg(value_name = "FILE")]
        file: String,
        /// The project FILE lies in
        #[arg(long, value_name = "DIR")]
        project: PathBuf,
    },
}

#[derive(Subcommand)]
enum TextureCommand {
    /// The icon file's settings (regions, age ratings, switches): shows them, changes them with --apply
    Icon {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        /// Where the title starts, instead of where it does now: names as listed, or all
        #[arg(long, value_name = "REGION", value_delimiter = ',')]
        region: Vec<String>,
        /// An age rating: an age, all, pending or none (may be given more than once)
        #[arg(long, value_name = "BOARD=AGE")]
        rating: Vec<String>,
        /// A switch, as listed (may be given more than once)
        #[arg(long, value_name = "SWITCH=on|off")]
        switch: Vec<String>,
        /// Write the change
        #[arg(long)]
        apply: bool,
    },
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
        /// Only this file, folder or container (project-relative; GARC archives only when named here)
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
    /// Layouts: the screens of a game's menus
    #[command(subcommand)]
    Layout(LayoutCommand),
    /// Fonts: their characters and widths (the sheets go through export and import)
    #[command(subcommand)]
    Font(FontCommand),
}

#[derive(Subcommand)]
enum FontCommand {
    /// A font's characters with their widths
    List {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "FILE")]
        file: String,
    },
    /// Change a character's widths: shows what changes, writes with --apply
    Width {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "FILE")]
        file: String,
        /// The character
        #[arg(long, value_name = "C")]
        char: char,
        #[arg(long, allow_negative_numbers = true)]
        left: Option<i8>,
        #[arg(long)]
        glyph: Option<u8>,
        #[arg(long)]
        advance: Option<u8>,
        /// Write the change
        #[arg(long)]
        apply: bool,
    },
    /// Add a character from a PNG of a cell's size: shows what changes, writes with --apply
    Add {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "FILE")]
        file: String,
        /// The character
        #[arg(long, value_name = "C")]
        char: char,
        /// Its picture
        #[arg(long, value_name = "PNG")]
        png: PathBuf,
        #[arg(long, default_value_t = 0, allow_negative_numbers = true)]
        left: i8,
        /// How wide the picture is drawn; the cell's width if left out
        #[arg(long)]
        glyph: Option<u8>,
        #[arg(long)]
        advance: u8,
        /// Write the change
        #[arg(long)]
        apply: bool,
    },
}

#[derive(Subcommand)]
enum LayoutCommand {
    /// The archives with layouts (`citrustool files` tells what lies in a GARC), or with ARCHIVE the
    /// layouts in it
    List {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        /// An archive (project-relative path), or one inside it: file::inner
        #[arg(value_name = "ARCHIVE")]
        archive: Option<String>,
    },
    /// A layout's panes as a tree
    Panes {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        /// A layout: archive::path/in/it.bclyt, as `list` shows it
        #[arg(value_name = "LAYOUT")]
        layout: String,
    },
    /// A layout's animations
    Anims {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "LAYOUT")]
        layout: String,
    },
    /// Draw a layout to a PNG, with --all-frames an animated one
    Render {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "LAYOUT")]
        layout: String,
        /// The PNG to write
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
        /// An animation, by the name `anims` lists
        #[arg(long, value_name = "NAME")]
        anim: Option<String>,
        /// The animation's frame to draw
        #[arg(long, value_name = "N", conflicts_with = "all_frames")]
        frame: Option<f32>,
        /// All of the animation's frames, as an animated PNG
        #[arg(long, requires = "anim")]
        all_frames: bool,
    },
    /// Change a pane or a material's colour: shows what changes, writes with --apply
    Edit {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "LAYOUT")]
        layout: String,
        /// The pane to change
        #[arg(long, value_name = "NAME", required_unless_present = "material")]
        pane: Option<String>,
        #[arg(long, allow_negative_numbers = true)]
        x: Option<f32>,
        #[arg(long, allow_negative_numbers = true)]
        y: Option<f32>,
        /// Around the screen's axis, in degrees
        #[arg(long, allow_negative_numbers = true)]
        turn: Option<f32>,
        #[arg(long, allow_negative_numbers = true)]
        scale_x: Option<f32>,
        #[arg(long, allow_negative_numbers = true)]
        scale_y: Option<f32>,
        #[arg(long)]
        width: Option<f32>,
        #[arg(long)]
        height: Option<f32>,
        /// Opacity, 0 to 255
        #[arg(long)]
        alpha: Option<u8>,
        #[arg(long)]
        visible: Option<bool>,
        /// The pane's colours at all corners, as RRGGBBAA
        #[arg(long, value_name = "RRGGBBAA")]
        color: Option<String>,
        /// The material whose colour to change
        #[arg(
            long,
            value_name = "NAME",
            conflicts_with_all = ["pane", "x", "y", "turn", "scale_x", "scale_y", "width", "height", "alpha", "visible"],
            requires = "slot"
        )]
        material: Option<String>,
        /// Which of its colours: black, white or 2 to 6
        #[arg(long, value_name = "WHICH", requires = "color")]
        slot: Option<String>,
        /// Write the change
        #[arg(long)]
        apply: bool,
    },
}

#[derive(Subcommand)]
enum HexCommand {
    /// A file's bytes as lines of 16
    Show {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "FILE")]
        file: String,
        /// Where to start, as a number or 0x…
        #[arg(long, default_value = "0")]
        offset: String,
        /// How many bytes
        #[arg(long, default_value = "256")]
        length: String,
    },
    /// Write bytes at an offset, the length staying: says what changes, writes with --apply
    Set {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "FILE")]
        file: String,
        #[arg(long)]
        offset: String,
        /// Pairs of hex digits, such as "0a ff"
        #[arg(long)]
        bytes: String,
        #[arg(long)]
        apply: bool,
    },
    /// Put a file back as it was before the hex editor's first change
    Restore {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "FILE")]
        file: String,
    },
}

#[derive(Subcommand)]
enum PlainCommand {
    /// The plain text files, the tables (shown and set as CSV), the parameter trees (BYML, shown and
    /// set as YAML) and the course layouts (KMP, shown and set as a table per section)
    List {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
    },
    /// A file's text
    Show {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "FILE")]
        file: String,
    },
    /// Put a text in, in the file's own encoding: says what changes, writes with --apply
    Set {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "FILE")]
        file: String,
        /// The text, as UTF-8
        #[arg(value_name = "TEXT")]
        text: PathBuf,
        #[arg(long)]
        apply: bool,
    },
    /// Draw a course layout (KMP) as a map from above, over the ground of its course, as a PNG
    Map {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "FILE")]
        file: String,
        /// The PNG to write
        #[arg(short, long, value_name = "PNG")]
        output: PathBuf,
        /// What to draw, with commas between: starts, drivers, items, gliders, checkpoints,
        /// respawns, objects, routes, areas, cameras
        #[arg(long, value_delimiter = ',', value_parser = parse_layer)]
        layers: Vec<citrustool_text::course::edit::Layer>,
        /// How many pixels wide and high
        #[arg(long, default_value_t = 1600, value_parser = clap::value_parser!(u32).range(64..=4096))]
        size: u32,
        /// On light ground instead of dark
        #[arg(long)]
        light: bool,
        /// Overwrite the PNG if it is there
        #[arg(long)]
        force: bool,
    },
}

fn parse_layer(text: &str) -> Result<citrustool_text::course::edit::Layer, String> {
    use citrustool::front::course;
    course::parse_layer(text).ok_or_else(|| {
        let all = citrustool_text::course::edit::Layer::ALL.map(course::key);
        format!("one of {}", all.join(", "))
    })
}

#[derive(Subcommand)]
enum FlowCommand {
    /// A flow's entries and nodes
    Show {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        /// A flow file, or archive::file.msbf
        #[arg(value_name = "FILE")]
        file: String,
    },
    /// Change where a node goes: shows what changes, writes with --apply
    Edit {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "FILE")]
        file: String,
        #[arg(long, value_name = "N")]
        node: usize,
        /// The node it goes on to, or "end"
        #[arg(long, value_name = "TARGET", conflicts_with = "case")]
        next: Option<String>,
        /// Which of a branch's cases, from 0
        #[arg(long, value_name = "I", requires = "to")]
        case: Option<usize>,
        /// The node that case goes to, or "end"
        #[arg(long, value_name = "TARGET", requires = "case")]
        to: Option<String>,
        /// Write the change
        #[arg(long)]
        apply: bool,
    },
    /// Add a node at the end: shows what changes, writes with --apply
    Add {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "FILE")]
        file: String,
        /// Its kind: message, event, join or branch
        #[arg(long, value_name = "KIND")]
        kind: String,
        /// The kind's second byte, as other nodes of the kind have it
        #[arg(long, default_value_t = 0)]
        variant: u8,
        /// The node it goes on to, or "end"
        #[arg(long, value_name = "TARGET", default_value = "end")]
        next: String,
        /// A branch's cases, each a node or "end"
        #[arg(long, value_name = "TARGET", value_delimiter = ',')]
        cases: Vec<String>,
        /// The value at +0xA: a message's file, a query, an event
        #[arg(long, default_value_t = 0)]
        a: u16,
        /// The value at +0xC: a message's number
        #[arg(long, default_value_t = 0)]
        b: u16,
        /// Write the change
        #[arg(long)]
        apply: bool,
    },
}

#[derive(Subcommand)]
enum ShaderCommand {
    /// The loose shader files, or with FILE the programs in a file
    List {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "FILE")]
        file: Option<String>,
    },
    /// A program as text, which `import` takes back
    Show {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "FILE")]
        file: String,
        /// Which program of the file, from 0
        #[arg(long, default_value_t = 0)]
        program: usize,
    },
    /// Write a program back from its text, of the same length: says what changes, writes with --apply
    Import {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "FILE")]
        file: String,
        /// The text
        #[arg(value_name = "TEXT")]
        text: PathBuf,
        #[arg(long, default_value_t = 0)]
        program: usize,
        /// Write the change
        #[arg(long)]
        apply: bool,
    },
}

#[derive(Subcommand)]
enum EmitterCommand {
    /// A particle file's emitters; with --emitter that one's words
    List {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "FILE")]
        file: String,
        #[arg(long, value_name = "N")]
        emitter: Option<usize>,
    },
    /// Set a word of an emitter whose meaning is unknown: says what changes, writes with --apply
    Set {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        #[arg(value_name = "FILE")]
        file: String,
        #[arg(long, value_name = "N")]
        emitter: usize,
        #[arg(long, value_name = "N")]
        word: usize,
        /// As 0x… for bits, or a number with a point for a float
        #[arg(long, value_name = "VALUE", allow_negative_numbers = true)]
        value: String,
        /// Write the change
        #[arg(long)]
        apply: bool,
    },
}

#[derive(Subcommand)]
enum ModelCommand {
    /// Shaders: loose and inside model files
    #[command(subcommand)]
    Shader(ShaderCommand),
    /// Particle emitters
    #[command(subcommand)]
    Emitter(EmitterCommand),
    /// The files with models, and the models in them
    List {
        project: PathBuf,
        /// Only files under this path (as `model list` shows it)
        #[arg(long)]
        only: Option<String>,
    },
    /// A model's meshes, bones, materials and maps
    Info {
        project: PathBuf,
        /// A model file (project-relative path)
        file: String,
        /// Only this model of the file
        #[arg(long)]
        model: Option<String>,
    },
    /// Export models for a model editor: one file, or with --all all of them
    Export {
        project: PathBuf,
        /// A model file (project-relative path)
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        file: Option<String>,
        /// Where to write; the folder is created
        #[arg(short, long)]
        output: PathBuf,
        /// Every model of the project, each in its own folder
        #[arg(long)]
        all: bool,
        /// An animation to go with the skeleton (`model anims` shows the names), or `all` for all
        /// that fit; can be given more than once, as NAME@FILE where several files have one of
        /// that name. glTF, FBX, COLLADA and SMD hold them
        #[arg(long, conflicts_with = "all")]
        animation: Vec<String>,
        /// Hold the model still at this frame of the first --animation, for any format
        #[arg(long, requires = "animation", conflicts_with = "all")]
        still: Option<f32>,
        /// With --all: only files under this path
        #[arg(long, requires = "all")]
        only: Option<String>,
        /// Only this model of the file
        #[arg(long, conflicts_with = "all")]
        model: Option<String>,
        /// What the export is for: blender, maya, 3dsmax, cinema4d, houdini, unity, unreal, godot,
        /// zbrush, sketchup, noesis, source, meshlab, print or usd
        #[arg(long, value_parser = parse_model_target)]
        target: Option<citrustool_model::export::Target>,
        /// The format: glb, gltf, fbx, dae, obj, usda, smd, ply or stl
        #[arg(long, value_parser = parse_model_format)]
        format: Option<citrustool_model::export::Format>,
        /// Which axis points up in the file: y or z
        #[arg(long, value_parser = parse_model_up)]
        up: Option<citrustool_model::export::Up>,
        /// Multiply every position by this
        #[arg(long)]
        scale: Option<f32>,
        /// Let V run the other way
        #[arg(long)]
        flip_v: bool,
        /// Without skeleton and skin weights
        #[arg(long)]
        no_skeleton: bool,
        /// Without normals and tangents
        #[arg(long)]
        no_normals: bool,
        /// Without vertex colours
        #[arg(long)]
        no_colors: bool,
        /// Without texture files
        #[arg(long)]
        no_textures: bool,
        /// Textures' alpha channels: keep, strip or split (a grey PNG beside each)
        #[arg(long, value_parser = parse_model_alpha)]
        alpha: Option<citrustool_model::export::AlphaOut>,
        /// Also the meshes the game keeps hidden until it needs them
        #[arg(long)]
        hidden: bool,
    },
    /// Draw a model as a PNG picture
    Render {
        project: PathBuf,
        /// A model file (project-relative path)
        file: String,
        /// The picture to write
        #[arg(short, long)]
        output: PathBuf,
        /// This model of the file, or `all` for all as one (the first without it)
        #[arg(long)]
        model: Option<String>,
        /// Width and height, as 1280x720
        #[arg(long, default_value = "1280x720", value_parser = parse_model_size)]
        size: (usize, usize),
        /// material, textured, unlit, clay, wireframe, normals, uv-checker, uv-colors,
        /// vertex-colors, bone-weights, depth, map1, map2 or map3
        #[arg(long, value_parser = parse_model_shading)]
        shading: Option<citrustool_model::render::Shading>,
        /// front, back, left, right, top, bottom or three-quarter
        #[arg(long, value_parser = parse_model_view)]
        view: Option<citrustool_model::render::Viewpoint>,
        /// Lines of the triangles over the picture
        #[arg(long)]
        wireframe: bool,
        /// The bones over the picture
        #[arg(long)]
        skeleton: bool,
        /// Without the grid under the model
        #[arg(long)]
        no_grid: bool,
        /// gradient, checker or transparent
        #[arg(long, value_parser = parse_model_background)]
        background: Option<citrustool_model::render::Background>,
        /// Pixels drawn per pixel shown, across: 1 to 4
        #[arg(long, default_value_t = 2)]
        antialias: usize,
        /// An animation, by the name `model anims` shows, as NAME@FILE where several files have
        /// one of that name
        #[arg(long)]
        animation: Option<String>,
        /// The frame of the animation to draw
        #[arg(long, default_value_t = 0.0)]
        frame: f32,
        /// Every frame of the animation, into the folder given as the output
        #[arg(long)]
        sequence: bool,
        /// All frames of the animation in one animated PNG
        #[arg(long, conflicts_with = "sequence")]
        animated_png: bool,
        /// Light it with the lights of this file (project-relative path)
        #[arg(long)]
        light_from: Option<String>,
        /// Draw it in this fog of the project, by name
        #[arg(long)]
        fog: Option<String>,
        /// Look through this camera of the project, by name
        #[arg(long)]
        camera: Option<String>,
    },
    /// Changes a model's colours, texture transforms or which meshes show, in the project
    Edit {
        project: PathBuf,
        /// A model file (project-relative path)
        file: String,
        /// This model of the file (the first without it)
        #[arg(long)]
        model: Option<String>,
        /// A colour, as MATERIAL.SLOT=RRGGBBAA (SLOT: emission, ambient, diffuse, specular0,
        /// specular1, constant0 to 5, or blend in a BCH); can be given more than once
        #[arg(long, value_parser = model_cmd::parse_color_edit)]
        color: Vec<citrustool_model::patch::ColorEdit>,
        /// A texture transform, as MATERIAL.UNIT=SX,SY,R,TX,TY (not in a BCH of version 0x04); can be
        /// given more than once
        #[arg(long, value_parser = model_cmd::parse_map_edit)]
        uv: Vec<citrustool_model::patch::MapEdit>,
        /// Show this mesh; can be given more than once
        #[arg(long)]
        show: Vec<String>,
        /// Hide this mesh; can be given more than once
        #[arg(long)]
        hide: Vec<String>,
        /// Write the changes; without it, only say what would change
        #[arg(long)]
        apply: bool,
    },
    /// Brings meshes from glTF or GLB back into a model, on its own skeleton
    ///
    /// Meshes are found by their names. Where several have one name, the export numbers them
    /// (`name`, `name_2`); keep all of them in the file, or export from Blender with
    /// Include > Custom Properties on.
    Import {
        project: PathBuf,
        /// A model file (project-relative path)
        file: String,
        /// The .glb or .gltf
        gltf: PathBuf,
        /// This model of the file (the first without it)
        #[arg(long)]
        model: Option<String>,
        /// y or z, where the file does not say
        #[arg(long, value_parser = parse_model_up)]
        up: Option<citrustool_model::export::Up>,
        /// The scale it was exported with, where the file does not say
        #[arg(long)]
        scale: Option<f32>,
        /// V was flipped on export, where the file does not say
        #[arg(long)]
        flip_v: bool,
        /// Write the changes; without it, only say what would happen
        #[arg(long)]
        apply: bool,
        /// Go on without the meshes that are refused
        #[arg(long)]
        skip_refused: bool,
    },
    /// Puts a model file back as it was before the first change here
    Restore {
        project: PathBuf,
        /// A model file (project-relative path)
        file: String,
    },
    /// A BCH's animation curves: list them, or change a key in place
    #[command(subcommand)]
    Anim(AnimCommand),
    /// The animations that can play on a model
    Anims {
        project: PathBuf,
        /// A model file (project-relative path)
        file: String,
        /// This model of the file (all without it)
        #[arg(long)]
        model: Option<String>,
    },
}

#[derive(Subcommand)]
enum AnimCommand {
    /// The curves of a BCH's skeletal and material animations whose keys can be written
    Curves {
        project: PathBuf,
        /// A BCH model file (project-relative path)
        file: String,
        /// Only this animation
        #[arg(long)]
        animation: Option<String>,
    },
    /// Changes one key of a curve in place (same key count, format and range); a value outside
    /// the curve's quantised range re-quantises the curve
    Set {
        project: PathBuf,
        /// A BCH model file (project-relative path)
        file: String,
        /// The animation, by name
        #[arg(long)]
        animation: String,
        /// skeletal or material, where both have an animation of that name
        #[arg(long, value_parser = parse_anim_kind)]
        kind: Option<citrustool_model::anim::Kind>,
        /// The bone or material it moves
        #[arg(long)]
        target: String,
        /// The channel, as `model anim curves` names it (such as "rotate Z" or "diffuse R")
        #[arg(long)]
        curve: String,
        /// The key's place in the curve, from 0
        #[arg(long)]
        key: usize,
        /// The new value, in the file's units (radians for rotations)
        #[arg(long, allow_negative_numbers = true)]
        value: f32,
        /// The new frame: between the keys beside it, on a step of the curve
        #[arg(long, allow_negative_numbers = true)]
        frame: Option<f32>,
        /// Write the change; without it, only say what would change
        #[arg(long)]
        apply: bool,
    },
}

fn parse_anim_kind(s: &str) -> Result<citrustool_model::anim::Kind, String> {
    match s {
        "skeletal" | "skeleton" => Ok(citrustool_model::anim::Kind::Skeletal),
        "material" => Ok(citrustool_model::anim::Kind::Material),
        _ => Err("skeletal or material".into()),
    }
}

/// What to show of a video with several screens or in 3D.
#[derive(clap::Args)]
struct LookChoice {
    /// One of its screens, counted from 1 (else all, one above the other)
    #[arg(long, value_name = "N")]
    screen: Option<usize>,
    /// Which eye's pictures of a 3D video; both stand side by side
    #[arg(long, value_name = "left|right|both", value_parser = parse_eye, default_value = "left")]
    eye: citrustool_video::film::Eye,
}

#[derive(Subcommand)]
enum VideoCommand {
    /// List the project's videos, or with FILE its screens and its sound
    List {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        /// A video (project-relative path)
        #[arg(value_name = "FILE")]
        file: Option<String>,
    },
    /// Save a video for other programs
    Save {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        /// A video (project-relative path)
        #[arg(value_name = "FILE")]
        file: String,
        /// The file to write: .avi plays anywhere, .png is one picture, .wav its sound; without an
        /// ending, a new folder with every picture and the sound
        #[arg(short, long, value_name = "OUT")]
        output: PathBuf,
        #[command(flatten)]
        choice: LookChoice,
        /// The time of the one picture: seconds (12.5) or m:ss.mmm
        #[arg(long, value_name = "TIME", value_parser = parse_seconds)]
        at: Option<f64>,
        /// Write over a file that is there; of the folders only an earlier save of pictures is
        /// replaced
        #[arg(long)]
        force: bool,
    },
    /// Save every video as an AVI file into a folder
    Export {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        /// The folder to write
        #[arg(short, long, value_name = "FOLDER")]
        output: PathBuf,
        /// Only files whose project-relative path starts with this
        #[arg(long, value_name = "PATH")]
        only: Option<String>,
        #[command(flatten)]
        choice: LookChoice,
        /// Write over files that are there
        #[arg(long)]
        force: bool,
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
    /// Show what a sequence plays, or a bank's instruments; of a sound archive, list both
    Show {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        /// A BCSEQ or BCBNK file, a sound archive, or a sequence or bank in one as PATH#NAME
        #[arg(value_name = "FILE")]
        file: String,
    },
    /// Write a sequence as a MIDI file with the SoundFont (SF2) it plays with, a bank as a
    /// SoundFont, or all of a sound archive
    Midi {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        /// A BCSEQ file, a sound archive, or a sequence or bank in one as PATH#NAME
        #[arg(value_name = "FILE")]
        file: String,
        /// The folder to write (new or empty)
        #[arg(short, long, value_name = "FOLDER")]
        output: PathBuf,
        /// A variable the game sets before it plays, as `audio show` lists them (can be repeated)
        #[arg(long, value_name = "N=VALUE", value_parser = parse_variable)]
        set: Vec<(u8, i16)>,
        /// Write into a folder that is not empty
        #[arg(long)]
        force: bool,
    },
    /// Play a sequence with its instruments and write what sounds as a WAV file; a song that
    /// goes round is there twice, with the second round marked as the loop
    Render {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        /// A sequence in a sound archive as PATH#NAME
        #[arg(value_name = "FILE")]
        file: String,
        /// The WAV file to write
        #[arg(short, long, value_name = "WAV")]
        output: PathBuf,
        /// A variable the game sets before it plays, as `audio show` lists them (can be repeated)
        #[arg(long, value_name = "N=VALUE", value_parser = parse_variable)]
        set: Vec<(u8, i16)>,
        /// Overwrite the WAV file if it exists
        #[arg(long)]
        force: bool,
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
        /// Only the music streams and the sound of videos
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
        /// Keep only from..to in the source's time: whole numbers are samples (0..32000), others
        /// seconds (0.0..12.5) or m:ss.mmm (0:00..0:12)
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
    /// Conversation flows (MSBF): their nodes and where they go
    #[command(subcommand)]
    Flow(FlowCommand),
    /// Plain text files: loose `.txt`, packed XML, tables as CSV, parameters (BYML) as YAML, and
    /// course layouts (KMP) as tables
    #[command(subcommand)]
    Plain(PlainCommand),
    /// The title's names on the HOME Menu: shows them, with --language changes them with --apply
    Title {
        #[arg(value_name = "PROJECT")]
        project: PathBuf,
        /// The language to change, as listed
        #[arg(long, value_name = "NAME")]
        language: Option<String>,
        #[arg(long, requires = "language")]
        short: Option<String>,
        #[arg(long, requires = "language")]
        long: Option<String>,
        #[arg(long, requires = "language")]
        publisher: Option<String>,
        /// Write the change
        #[arg(long)]
        apply: bool,
    },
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
    /// The Game Freak text codes: number, name, group, parameter counts and meaning
    Codes,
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

fn parse_eye(text: &str) -> Result<citrustool_video::film::Eye, String> {
    citrustool::front::video::parse_eye(text).ok_or_else(|| "give left, right or both".into())
}

fn parse_seconds(text: &str) -> Result<f64, String> {
    citrustool::front::video::parse_seconds(text)
        .ok_or_else(|| "give seconds (12.5) or m:ss.mmm (1:02.250)".into())
}

fn parse_others(text: &str) -> Result<citrustool_audio::project::Others, String> {
    citrustool::front::audio::parse_others(text).ok_or_else(|| "mute or keep".to_string())
}

fn parse_variable(text: &str) -> Result<(u8, i16), String> {
    citrustool::front::audio::parse_variable(text)
        .ok_or_else(|| "a variable (0 to 31) and its value, as 0=1".to_string())
}

fn parse_model_target(text: &str) -> Result<citrustool_model::export::Target, String> {
    citrustool_model::export::Target::parse(text)
        .ok_or_else(|| format!("{text} is not a target this knows"))
}

fn parse_model_format(text: &str) -> Result<citrustool_model::export::Format, String> {
    citrustool_model::export::Format::parse(text)
        .ok_or_else(|| format!("{text} is not a format this writes"))
}

fn parse_model_up(text: &str) -> Result<citrustool_model::export::Up, String> {
    match text.to_ascii_lowercase().as_str() {
        "y" => Ok(citrustool_model::export::Up::Y),
        "z" => Ok(citrustool_model::export::Up::Z),
        _ => Err("the up axis is y or z".into()),
    }
}

fn parse_model_alpha(text: &str) -> Result<citrustool_model::export::AlphaOut, String> {
    use citrustool_model::export::AlphaOut;
    match text.to_ascii_lowercase().as_str() {
        "keep" => Ok(AlphaOut::Keep),
        "strip" => Ok(AlphaOut::Strip),
        "split" => Ok(AlphaOut::Split),
        _ => Err("alpha is keep, strip or split".into()),
    }
}

fn parse_model_size(text: &str) -> Result<(usize, usize), String> {
    citrustool::front::model::parse_size(text)
        .ok_or_else(|| format!("{text} is not a size like 1280x720"))
}

fn parse_model_shading(text: &str) -> Result<citrustool_model::render::Shading, String> {
    citrustool_model::render::Shading::parse(text)
        .ok_or_else(|| format!("{text} is not a shading this knows"))
}

fn parse_model_view(text: &str) -> Result<citrustool_model::render::Viewpoint, String> {
    citrustool_model::render::Viewpoint::parse(text)
        .ok_or_else(|| format!("{text} is not a view this knows"))
}

fn parse_model_background(text: &str) -> Result<citrustool_model::render::Background, String> {
    use citrustool_model::render::Background;
    match text.to_ascii_lowercase().as_str() {
        "gradient" => Ok(Background::Gradient),
        "checker" => Ok(Background::Checker),
        "transparent" => Ok(Background::Transparent),
        _ => Err("the background is gradient, checker or transparent".into()),
    }
}

fn run_model(command: ModelCommand) -> anyhow::Result<()> {
    match command {
        ModelCommand::Shader(command) => match command {
            ShaderCommand::List { project, file } => {
                model_cmd::run_shader_list(&project, file.as_deref())
            }
            ShaderCommand::Show {
                project,
                file,
                program,
            } => model_cmd::run_shader_show(&project, &file, program),
            ShaderCommand::Import {
                project,
                file,
                text,
                program,
                apply,
            } => model_cmd::run_shader_import(&project, &file, &text, program, apply),
        },
        ModelCommand::Emitter(command) => match command {
            EmitterCommand::List {
                project,
                file,
                emitter,
            } => model_cmd::run_emitter_list(&project, &file, emitter),
            EmitterCommand::Set {
                project,
                file,
                emitter,
                word,
                value,
                apply,
            } => model_cmd::run_emitter_set(&project, &file, emitter, word, &value, apply),
        },
        ModelCommand::List { project, only } => model_cmd::run_list(&project, only.as_deref()),
        ModelCommand::Info {
            project,
            file,
            model,
        } => model_cmd::run_info(&project, &file, model.as_deref()),
        ModelCommand::Export {
            project,
            file,
            output,
            all,
            animation,
            still,
            only,
            model,
            target,
            format,
            up,
            scale,
            flip_v,
            no_skeleton,
            no_normals,
            no_colors,
            no_textures,
            alpha,
            hidden,
        } => {
            let flags = model_cmd::ExportFlags {
                target,
                format,
                up,
                scale,
                flip_v,
                no_skeleton,
                no_normals,
                no_colors,
                no_textures,
                alpha,
                hidden,
            };
            match file {
                Some(file) if !all => {
                    let animation = model_cmd::ExportAnimation {
                        names: animation,
                        still,
                    };
                    model_cmd::run_export(
                        &project,
                        &file,
                        model.as_deref(),
                        &output,
                        &flags,
                        &animation,
                    )
                }
                _ => model_cmd::run_export_all(&project, only.as_deref(), &output, &flags),
            }
        }
        ModelCommand::Edit {
            project,
            file,
            model,
            color,
            uv,
            show,
            hide,
            apply,
        } => {
            let shown = show
                .into_iter()
                .map(|m| (m, true))
                .chain(hide.into_iter().map(|m| (m, false)))
                .collect();
            let edits = citrustool_model::patch::Edits {
                colors: color,
                maps: uv,
                shown,
            };
            model_cmd::run_edit(&project, &file, model.as_deref(), &edits, !apply)
        }
        ModelCommand::Import {
            project,
            file,
            gltf,
            model,
            up,
            scale,
            flip_v,
            apply,
            skip_refused,
        } => model_cmd::run_import(
            &project,
            &file,
            model.as_deref(),
            &gltf,
            &model_cmd::ImportFlags {
                up,
                scale,
                flip_v,
                dry_run: !apply,
                skip_refused,
            },
        ),
        ModelCommand::Restore { project, file } => model_cmd::run_restore(&project, &file),
        ModelCommand::Anim(AnimCommand::Curves {
            project,
            file,
            animation,
        }) => model_cmd::run_curves(&project, &file, animation.as_deref()),
        ModelCommand::Anim(AnimCommand::Set {
            project,
            file,
            animation,
            kind,
            target,
            curve,
            key,
            value,
            frame,
            apply,
        }) => model_cmd::run_set_key(
            &project,
            &file,
            &model_cmd::KeyFlags {
                animation,
                kind,
                target,
                curve,
                key,
                value,
                frame,
                dry_run: !apply,
            },
        ),
        ModelCommand::Anims {
            project,
            file,
            model,
        } => model_cmd::run_anims(&project, &file, model.as_deref()),
        ModelCommand::Render {
            project,
            file,
            output,
            model,
            size,
            shading,
            view,
            wireframe,
            skeleton,
            no_grid,
            background,
            antialias,
            animation,
            frame,
            sequence,
            animated_png,
            light_from,
            fog,
            camera,
        } => model_cmd::run_render(
            &project,
            &file,
            &output,
            &model_cmd::RenderFlags {
                model,
                size,
                shading,
                view,
                wireframe,
                skeleton,
                no_grid,
                background,
                antialias,
                animation,
                frame,
                sequence,
                animated: animated_png,
                light_from,
                fog,
                camera,
            },
        ),
    }
}

fn run_video(command: VideoCommand) -> anyhow::Result<()> {
    let look = |choice: LookChoice| citrustool_video::film::Look {
        screen: choice.screen,
        eye: choice.eye,
    };
    match command {
        VideoCommand::List { project, file } => video_cmd::run_list(&project, file.as_deref()),
        VideoCommand::Save {
            project,
            file,
            output,
            choice,
            at,
            force,
        } => video_cmd::run(|cancel| {
            video_cmd::save_video(&project, &file, &output, look(choice), at, force, cancel)
        }),
        VideoCommand::Export {
            project,
            output,
            only,
            choice,
            force,
        } => video_cmd::run(|cancel| {
            let only = only.as_deref();
            video_cmd::export_videos(&project, &output, only, look(choice), force, cancel)
        }),
    }
}

fn run_audio(command: AudioCommand) -> anyhow::Result<()> {
    match command {
        AudioCommand::List { project, file } => audio_cmd::run_list(&project, file.as_deref()),
        AudioCommand::Show { project, file } => audio_cmd::run_show(&project, &file),
        AudioCommand::Midi {
            project,
            file,
            output,
            set,
            force,
        } => audio_cmd::run_midi(&project, &file, &output, &set, force),
        AudioCommand::Render {
            project,
            file,
            output,
            set,
            force,
        } => video_cmd::run(|cancel| {
            audio_cmd::render_audio(&project, &file, &output, &set, force, cancel)
        }),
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

fn run_archive(command: ArchiveCommand) -> anyhow::Result<()> {
    use citrustool::archive_cmd as a;
    match command {
        ArchiveCommand::List { file, project } => a::run_list(&file, project.as_deref()),
        ArchiveCommand::Extract {
            file,
            output,
            nested,
            project,
        } => a::run_extract(&file, project.as_deref(), &output, nested),
        ArchiveCommand::Replace {
            file,
            address,
            new,
            output,
            in_place,
            project,
        } => a::run_replace(
            &file,
            project.as_deref(),
            &address,
            &new,
            output.as_deref(),
            in_place,
        ),
        ArchiveCommand::Build {
            folder,
            file,
            dry_run,
            output,
            in_place,
            project,
        } => a::run_build(
            &folder,
            &file,
            project.as_deref(),
            dry_run,
            output.as_deref(),
            in_place,
        ),
        ArchiveCommand::Restore { file, project } => a::run_restore(&project, &file),
    }
}

fn run_texture(command: TextureCommand) -> anyhow::Result<()> {
    match command {
        TextureCommand::Icon {
            project,
            region,
            rating,
            switch,
            apply,
        } => {
            let changes = texture_cmd::IconChanges {
                regions: region,
                ratings: rating,
                switches: switch,
            };
            texture_cmd::run_icon(&project, &changes, apply)
        }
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
        TextureCommand::Layout(command) => run_layout(command),
        TextureCommand::Font(command) => run_font(command),
    }
}

fn run_font(command: FontCommand) -> anyhow::Result<()> {
    match command {
        FontCommand::List { project, file } => texture_cmd::run_font_list(&project, &file),
        FontCommand::Width {
            project,
            file,
            char,
            left,
            glyph,
            advance,
            apply,
        } => texture_cmd::run_font_width(&project, &file, char, (left, glyph, advance), apply),
        FontCommand::Add {
            project,
            file,
            char,
            png,
            left,
            glyph,
            advance,
            apply,
        } => texture_cmd::run_font_add(&project, &file, char, &png, (left, glyph, advance), apply),
    }
}

fn command_of(command: HexCommand) -> hex_cmd::Hex {
    match command {
        HexCommand::Show {
            project,
            file,
            offset,
            length,
        } => hex_cmd::Hex::Show {
            project,
            file,
            offset,
            length,
        },
        HexCommand::Set {
            project,
            file,
            offset,
            bytes,
            apply,
        } => hex_cmd::Hex::Set {
            project,
            file,
            offset,
            bytes,
            apply,
        },
        HexCommand::Restore { project, file } => hex_cmd::Hex::Restore { project, file },
    }
}

fn run_layout(command: LayoutCommand) -> anyhow::Result<()> {
    match command {
        LayoutCommand::List { project, archive } => {
            layout_cmd::run_list(&project, archive.as_deref())
        }
        LayoutCommand::Panes { project, layout } => layout_cmd::run_panes(&project, &layout),
        LayoutCommand::Anims { project, layout } => layout_cmd::run_anims(&project, &layout),
        LayoutCommand::Render {
            project,
            layout,
            output,
            anim,
            frame,
            all_frames,
        } => layout_cmd::run_render(
            &project,
            &layout,
            &output,
            anim.as_deref(),
            frame,
            all_frames,
        ),
        LayoutCommand::Edit {
            project,
            layout,
            pane,
            x,
            y,
            turn,
            scale_x,
            scale_y,
            width,
            height,
            alpha,
            visible,
            color,
            material,
            slot,
            apply,
        } => layout_cmd::run_edit(
            &project,
            &layout,
            layout_cmd::EditFlags {
                pane,
                x,
                y,
                turn,
                scale_x,
                scale_y,
                width,
                height,
                alpha,
                visible,
                color,
                material,
                slot,
            },
            apply,
        ),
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
        TextCommand::Codes => text_cmd::run_codes(),
        TextCommand::Plain(command) => match command {
            PlainCommand::List { project } => text_cmd::run_plain_list(&project),
            PlainCommand::Show { project, file } => text_cmd::run_plain_show(&project, &file),
            PlainCommand::Map {
                project,
                file,
                output,
                layers,
                size,
                light,
                force,
            } => text_cmd::run_plain_map(&project, &file, &output, &layers, size, light, force),
            PlainCommand::Set {
                project,
                file,
                text,
                apply,
            } => text_cmd::run_plain_set(&project, &file, &text, apply),
        },
        TextCommand::Flow(command) => match command {
            FlowCommand::Show { project, file } => text_cmd::run_flow_show(&project, &file),
            FlowCommand::Edit {
                project,
                file,
                node,
                next,
                case,
                to,
                apply,
            } => text_cmd::run_flow_edit(&project, &file, node, next, case.zip(to), apply),
            FlowCommand::Add {
                project,
                file,
                kind,
                variant,
                next,
                cases,
                a,
                b,
                apply,
            } => text_cmd::run_flow_add(
                &project,
                &file,
                text_cmd::NewNode {
                    kind,
                    variant,
                    next,
                    cases,
                    a,
                    b,
                },
                apply,
            ),
        },
        TextCommand::Title {
            project,
            language,
            short,
            long,
            publisher,
            apply,
        } => text_cmd::run_title(
            &project,
            language.as_deref(),
            [short, long, publisher],
            apply,
        ),
        TextCommand::Restore {
            project,
            file,
            part,
            message,
        } => text_cmd::run_restore(&project, &file, part.as_deref(), message.which().as_ref()),
    }
}

/// Whether a command saves into a project, file by file.
fn saves(command: &Command) -> bool {
    match command {
        Command::Archive(c) => {
            matches!(
                c,
                ArchiveCommand::Replace { .. }
                    | ArchiveCommand::Build { .. }
                    | ArchiveCommand::Restore { .. }
            )
        }
        Command::Audio(c) => matches!(
            c,
            AudioCommand::Import { .. }
                | AudioCommand::Replace { .. }
                | AudioCommand::Restore { .. }
        ),
        Command::Hex(c) => matches!(c, HexCommand::Set { .. } | HexCommand::Restore { .. }),
        Command::Model(c) => matches!(
            c,
            ModelCommand::Edit { .. }
                | ModelCommand::Import { .. }
                | ModelCommand::Restore { .. }
                | ModelCommand::Anim(AnimCommand::Set { .. })
                | ModelCommand::Shader(ShaderCommand::Import { .. })
                | ModelCommand::Emitter(EmitterCommand::Set { .. })
        ),
        Command::Text(c) => matches!(
            c,
            TextCommand::Import { .. }
                | TextCommand::Set { .. }
                | TextCommand::Restore { .. }
                | TextCommand::Title { .. }
                | TextCommand::Flow(FlowCommand::Edit { .. } | FlowCommand::Add { .. })
                | TextCommand::Plain(PlainCommand::Set { .. })
        ),
        Command::Texture(c) => matches!(
            c,
            TextureCommand::Icon { .. }
                | TextureCommand::Import { .. }
                | TextureCommand::Restore { .. }
                | TextureCommand::Layout(LayoutCommand::Edit { .. })
                | TextureCommand::Font(FontCommand::Width { .. } | FontCommand::Add { .. })
        ),
        _ => false,
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if saves(&cli.command) {
        signals::after_writing();
    }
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
            drop_cci_tail,
        } => build_cmd::run_build(
            &project,
            &output,
            keys.as_deref(),
            build_cmd::BuildOptions {
                force,
                no_verify,
                no_crypto,
                keep_crypto,
                as_cia: as_kind == Some(BuildAs::Cia),
                as_cci: as_kind == Some(BuildAs::Cci),
                by_name: as_kind.is_none(),
                drop_cci_tail,
            },
        ),
        Command::Verify { file, keys } => verify_cmd::run_verify(&file, keys.as_deref()),
        Command::Files {
            project,
            kind,
            changed,
            no_archives,
        } => files_cmd::run_files(&project, kind.as_deref(), changed, !no_archives),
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
        Command::Hex(command) => hex_cmd::run(command_of(command)),
        Command::Archive(command) => run_archive(command),
        Command::Texture(command) => run_texture(command),
        Command::Audio(command) => run_audio(command),
        Command::Video(command) => run_video(command),
        Command::Model(command) => run_model(command),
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
        // the reader of the output has seen enough (`citrustool files | head`)
        Err(err) if is_stdout_closed(&err) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {}", citrustool::with_causes(&err));
            if let Some(hint) = citrustool::hint(&err) {
                eprintln!("{hint}");
            }
            if is_cancelled(&err) {
                // The shell convention: 128 + the signal number.
                ExitCode::from(signals::exit_code())
            } else {
                ExitCode::FAILURE
            }
        }
    }
}
