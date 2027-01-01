//! The extract and build requests: their default outputs, the build kinds a project allows, and
//! the action a request starts.

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use citrus_core::output::Cancel;
use citrus_core::project::{Container, MANIFEST, Manifest};

use crate::deliver::Progress;
use crate::front::guide::Target;
use crate::front::settings::{ModDestination, Settings};
use crate::ops::{BuildOptions, ModTarget, Outcome, SendHow};

/// How a build encrypts: as `build` does without a flag, `--no-crypto` or `--keep-crypto`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildMode {
    Auto,
    NoCrypto,
    KeepCrypto,
}

/// What a build produces: the project's own kind, or `--as cia` / `--as cci`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildKind {
    Same,
    Cia,
    Cci,
}

impl BuildMode {
    /// How a front end names this mode.
    pub fn label(self) -> &'static str {
        match self {
            BuildMode::Auto => "Automatic: unchanged parts keep the source's crypto",
            BuildMode::NoCrypto => "Unencrypted (for emulators such as AzaharPlus)",
            BuildMode::KeepCrypto => "Encrypted like the source",
        }
    }
    /// What a build in this mode gives the emulator, as one sentence for the dialog.
    pub fn outcome(self) -> &'static str {
        match self {
            BuildMode::Auto => {
                "Changed projects build unencrypted and run in the emulator; an unchanged one \
                 builds encrypted like the source, which the emulator cannot load."
            }
            BuildMode::NoCrypto => "Runs in the emulator.",
            BuildMode::KeepCrypto => {
                "Encrypted like the source: for a console; the emulator cannot load it."
            }
        }
    }
}

impl BuildKind {
    /// How a front end names this kind.
    pub fn label(self) -> &'static str {
        match self {
            BuildKind::Same => "The project's own kind",
            BuildKind::Cia => "CIA (installable)",
            BuildKind::Cci => "CCI (game card image)",
        }
    }
}

/// The names of the dialogs' fields.
pub mod field {
    pub const OUTPUT: &str = "Output";
    pub const CRYPTO: &str = "Crypto";
    pub const BUILD_AS: &str = "Build as";
}

/// Every build mode, in the order a front end offers them.
pub const BUILD_MODES: [BuildMode; 3] =
    [BuildMode::Auto, BuildMode::NoCrypto, BuildMode::KeepCrypto];

/// The action a request starts: its title and the work.
pub type Action = (String, Box<dyn FnOnce(&Cancel) -> Result<Outcome> + Send>);

/// The folder name a title unpacks into: its clean name, its kind when it is no game, and its
/// version, with characters file systems reject replaced by `-`.
pub fn project_folder_name(line: &crate::front::title::TitleLine) -> String {
    use crate::front::title::{TitleKind, version_text};
    let mut name = line.name.clone();
    if let Some(kind @ (TitleKind::Update | TitleKind::Dlc | TitleKind::Demo)) = line.kind {
        name = format!("{name} {}", kind.label());
    }
    if let Some(version) = line.version {
        name = format!("{name} {}", version_text(version));
    }
    let name: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            c if c.is_control() => '-',
            c => c,
        })
        .collect();
    let name = name.trim_end_matches(['.', ' ']).trim_start();
    if name.is_empty() {
        "project".to_string()
    } else {
        name.to_string()
    }
}

/// Extracting a title into a project folder.
#[derive(Debug, Clone)]
pub struct ExtractRequest {
    pub source: PathBuf,
    /// The project folder; a relative path is taken in the browsed folder.
    pub output: String,
    pub replace: bool,
}

impl ExtractRequest {
    /// Extracting `source` into a folder beside it named after the title: its clean name, its
    /// kind when it is no game, and its version ("Tomodachi Life Update v3.4.0").
    pub fn new(source: &Path) -> ExtractRequest {
        let line = match crate::ops::kind_of(source) {
            Ok(crate::ops::Target::File(kind)) => crate::front::listing::title_line(source, kind),
            _ => {
                let name = source.file_name().unwrap_or_default().to_string_lossy();
                let parts = crate::front::title::parse_file_name(&name);
                let version = parts
                    .version_tag
                    .as_deref()
                    .and_then(crate::front::listing::version_from_tag);
                crate::front::title::TitleLine {
                    name: parts.name,
                    kind: None,
                    title_id: None,
                    version,
                    region: parts.region,
                    project: false,
                }
            }
        };
        ExtractRequest {
            source: source.to_path_buf(),
            output: source
                .with_file_name(project_folder_name(&line))
                .display()
                .to_string(),
            replace: false,
        }
    }

    /// Where the output goes: a relative path is taken in `base`.
    pub fn output_in(&self, base: &Path) -> PathBuf {
        base.join(&self.output)
    }

    /// The work, with the key file `keys`.
    pub fn action(&self, keys: Option<PathBuf>, base: &Path) -> Action {
        let (source, output, replace) = (self.source.clone(), self.output_in(base), self.replace);
        let name = source
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        (
            format!("extract {name}"),
            Box::new(move |cancel: &Cancel| {
                crate::ops::extract(&source, &output, keys.as_deref(), replace, cancel)
            }),
        )
    }
}

/// Building a project.
#[derive(Debug, Clone)]
pub struct BuildRequest {
    pub project: PathBuf,
    pub container: Container,
    /// The extension of a same-kind NCCH build: "cxi" or "cfa".
    pub ncch_ext: &'static str,
    /// The file to write; a relative path is taken in the browsed folder.
    pub output: String,
    /// The user changed `output`, so a kind change keeps it.
    pub edited: bool,
    pub mode: BuildMode,
    pub kind: BuildKind,
    pub replace: bool,
    pub verify: bool,
    /// What the request builds for (set by [`Target::apply`]).
    pub target: Target,
    /// Where a mod goes, for [`Target::Mod`].
    pub destination: ModDestination,
    /// What a mod transfer reports its progress to.
    pub progress: Progress,
    /// Write a CCI's kept tail as blank fill (after the user agreed to leave it out).
    pub drop_cci_tail: bool,
}

impl BuildRequest {
    /// Building `project` into `<project name>-build.<extension>` beside it: never the extracted
    /// source's own name (after `extract game.cia` the project is `game/`, and `game.cia` would be
    /// overwritten with "replace" on).
    pub fn new(project: &Path) -> Result<BuildRequest> {
        let manifest_path = project.join(MANIFEST);
        let text = citrus_core::project::read_manifest_text(project)
            .map_err(|err| anyhow!("{}: {err}", manifest_path.display()))?;
        let manifest = Manifest::from_toml(&text)
            .map_err(|err| anyhow!("{}: {err}", manifest_path.display()))?;
        let ncch_ext = match manifest.content.first() {
            Some(content) if content.ncch.kind == "CFA" => "cfa",
            _ => "cxi",
        };
        let mut request = BuildRequest {
            project: project.to_path_buf(),
            container: manifest.container,
            ncch_ext,
            output: String::new(),
            edited: false,
            mode: BuildMode::Auto,
            kind: BuildKind::Same,
            replace: false,
            verify: true,
            target: Target::Emulator,
            destination: ModDestination::Folder,
            progress: Progress::default(),
            drop_cci_tail: false,
        };
        request.default_output();
        Ok(request)
    }

    /// The kinds the project allows, as the CLI's `--as` rules.
    pub fn kinds(&self) -> Vec<BuildKind> {
        match self.container {
            Container::Cia => vec![BuildKind::Same, BuildKind::Cci],
            Container::Cci | Container::Ncch => vec![BuildKind::Same, BuildKind::Cia],
        }
    }

    /// Sets the kind; the output follows it unless the user edited it.
    pub fn set_kind(&mut self, kind: BuildKind) {
        self.kind = kind;
        self.default_output();
    }

    /// Chooses where a mod goes; unless the user edited it, the output becomes a new folder
    /// `<project>-luma` beside the project (Folder) or the first SD card in `sd_cards`.
    pub fn set_destination(&mut self, destination: ModDestination, sd_cards: &[PathBuf]) {
        self.destination = destination;
        if self.edited {
            return;
        }
        self.output = match destination {
            ModDestination::Folder => {
                let name = self
                    .project
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "project".into());
                self.project
                    .with_file_name(format!("{name}-luma"))
                    .display()
                    .to_string()
            }
            ModDestination::SdCard => sd_cards
                .first()
                .map(|card| card.display().to_string())
                .unwrap_or_default(),
            ModDestination::Azahar | ModDestination::Ftp => String::new(),
        };
    }

    /// The work of a mod export to `target` ([`Target::Mod`]).
    pub fn mod_action(&self, target: ModTarget) -> Action {
        let (project, replace, progress) =
            (self.project.clone(), self.replace, self.progress.clone());
        let name = project
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        (
            format!("send {name} as a mod"),
            Box::new(move |cancel: &Cancel| {
                crate::ops::layeredfs(&project, &target, replace, &progress, cancel)
            }),
        )
    }

    fn default_output(&mut self) {
        if self.edited {
            return;
        }
        let ext = match (self.kind, self.container) {
            (BuildKind::Cia, _) | (BuildKind::Same, Container::Cia) => "cia",
            (BuildKind::Cci, _) | (BuildKind::Same, Container::Cci) => "cci",
            (BuildKind::Same, Container::Ncch) => self.ncch_ext,
        };
        let name = self
            .project
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "build".into());
        self.output = self
            .project
            .with_file_name(format!("{name}-build.{ext}"))
            .display()
            .to_string();
    }

    /// Where the output goes: a relative path is taken in `base`.
    pub fn output_in(&self, base: &Path) -> PathBuf {
        base.join(&self.output)
    }

    /// The `build` flags this request stands for.
    pub fn options(&self) -> BuildOptions {
        BuildOptions {
            force: self.replace,
            no_verify: !self.verify,
            no_crypto: self.mode == BuildMode::NoCrypto,
            keep_crypto: self.mode == BuildMode::KeepCrypto,
            as_cia: self.kind == BuildKind::Cia,
            as_cci: self.kind == BuildKind::Cci,
            // the kind is chosen in the window
            by_name: false,
            drop_cci_tail: self.drop_cci_tail,
        }
    }

    /// The work, with the key file `keys`.
    pub fn action(&self, keys: Option<PathBuf>, base: &Path) -> Action {
        let options = self.options();
        let (project, output) = (self.project.clone(), self.output_in(base));
        let name = project
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        (
            format!("build {name}"),
            Box::new(move |cancel: &Cancel| {
                crate::ops::build(&project, &output, keys.as_deref(), options, cancel)
            }),
        )
    }
}

/// How a CIA goes to the 3DS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendChoice {
    /// Copied over FTP into the CIA folder on the SD card.
    FtpToSd,
    /// Installed with FBI's network install.
    Fbi,
}

/// The ways a CIA goes to the 3DS, in the order a UI offers them.
pub const SEND_CHOICES: &[SendChoice] = &[SendChoice::FtpToSd, SendChoice::Fbi];

impl SendChoice {
    pub fn label(self) -> &'static str {
        match self {
            SendChoice::FtpToSd => "Copy to SD card (FTP)",
            SendChoice::Fbi => "Install with FBI",
        }
    }
}

/// Sending a CIA to the 3DS.
#[derive(Debug, Clone)]
pub struct SendRequest {
    pub cia: PathBuf,
    pub choice: SendChoice,
    pub progress: Progress,
}

impl SendRequest {
    pub fn new(cia: &Path, choice: SendChoice) -> SendRequest {
        SendRequest {
            cia: cia.to_path_buf(),
            choice,
            progress: Progress::default(),
        }
    }

    /// The work, with the console from `settings`; an error says what Setup still needs.
    pub fn action(&self, settings: &Settings) -> Result<Action, &'static str> {
        let (Some(console), Some(addr)) = (settings.console_host(), settings.ftp_addr()) else {
            return Err("Set the console address under Console in the CitrusTool menu");
        };
        let how = match self.choice {
            SendChoice::FtpToSd => SendHow::Ftp {
                addr,
                folder: settings.cia_folder.clone(),
            },
            SendChoice::Fbi => SendHow::Fbi { console },
        };
        let (cia, progress) = (self.cia.clone(), self.progress.clone());
        let name = cia
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        Ok((
            format!("send {name}"),
            Box::new(move |cancel: &Cancel| crate::ops::send_cia(&cia, &how, &progress, cancel)),
        ))
    }
}

/// Exporting the code of a project, a CIA or a CXI as an ELF for Ghidra.
#[derive(Debug, Clone)]
pub struct ExportElfRequest {
    pub input: PathBuf,
    /// `<project folder name>.elf` or `<file stem>.elf` beside the input.
    pub output: PathBuf,
}

impl ExportElfRequest {
    pub fn new(input: &Path) -> ExportElfRequest {
        // a project folder keeps its whole name ("Game v1.0.0"); a title file loses its extension
        let title_file = !input.is_dir()
            && input.extension().is_some_and(|ext| {
                ["cia", "cxi", "cci", "3ds", "app", "ncch"]
                    .iter()
                    .any(|known| ext.eq_ignore_ascii_case(known))
            });
        let name = if title_file {
            input.file_stem()
        } else {
            input.file_name()
        }
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "code".into());
        ExportElfRequest {
            input: input.to_path_buf(),
            output: input.with_file_name(format!("{name}.elf")),
        }
    }

    /// The work, with the key file `keys` for encrypted titles; `replace` allows overwriting an
    /// existing ELF.
    pub fn action(&self, keys: Option<PathBuf>, replace: bool) -> Action {
        let (input, output) = (self.input.clone(), self.output.clone());
        (
            format!("export {}", file_name(&output)),
            Box::new(move |cancel: &Cancel| {
                crate::ops::export_elf(&input, &output, keys.as_deref(), replace, cancel)
            }),
        )
    }
}

/// The file name of `path`, for an action's title.
fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// `path` typed in a field, taken in `base` when relative; none when the field is empty.
fn typed_path(text: &str, base: &Path) -> Option<PathBuf> {
    let text = text.trim();
    (!text.is_empty()).then(|| base.join(text))
}

/// The logo a new project gets, as `new --logo` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogoChoice {
    Homebrew,
    None,
    File,
}

/// The logo choices in the order a UI offers them.
pub const LOGO_CHOICES: [LogoChoice; 3] =
    [LogoChoice::Homebrew, LogoChoice::None, LogoChoice::File];

impl LogoChoice {
    pub fn label(self) -> &'static str {
        match self {
            LogoChoice::Homebrew => "Homebrew",
            LogoChoice::None => "None",
            LogoChoice::File => "File",
        }
    }
}

/// Making a new CXI project from a homebrew ELF: the fields of `citrustool new`, as typed.
/// Every field starts at the CLI's default; an empty optional field omits its option.
#[derive(Debug, Clone)]
pub struct NewRequest {
    pub elf: PathBuf,
    pub output: String,
    pub name: String,
    pub icon: String,
    pub banner: String,
    pub romfs: String,
    pub title_id: String,
    pub product_code: String,
    pub stack_size: String,
    pub logo: LogoChoice,
    pub logo_file: String,
    pub replace: bool,
    /// The user changed the output.
    pub edited: bool,
}

impl NewRequest {
    /// The project goes into `<ELF stem>` beside the ELF.
    pub fn new(elf: &Path) -> NewRequest {
        let stem = elf
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "homebrew".into());
        NewRequest {
            elf: elf.to_path_buf(),
            output: elf.with_file_name(stem).display().to_string(),
            name: crate::new_cmd::default_name(elf),
            icon: String::new(),
            banner: String::new(),
            romfs: String::new(),
            title_id: format!("{:016X}", citrus_core::homebrew::DEFAULT_PROGRAM_ID),
            product_code: crate::new_cmd::DEFAULT_PRODUCT_CODE.to_string(),
            stack_size: format!("{:#x}", citrus_core::homebrew::DEFAULT_STACK_SIZE),
            logo: LogoChoice::Homebrew,
            logo_file: String::new(),
            replace: false,
            edited: false,
        }
    }

    /// Where the project goes: a relative output is taken in `base`.
    pub fn output_in(&self, base: &Path) -> PathBuf {
        base.join(self.output.trim())
    }

    /// The fields as `new`'s options; relative paths are taken in `base`.
    pub fn options(&self, base: &Path) -> crate::new_cmd::NewOptions {
        let text = |field: &str| {
            let field = field.trim();
            (!field.is_empty()).then(|| field.to_string())
        };
        let logo = match self.logo {
            LogoChoice::Homebrew => Some("homebrew".to_string()),
            LogoChoice::None => Some("none".to_string()),
            // always a path, so a file named "none" is not read as the keyword
            LogoChoice::File => typed_path(&self.logo_file, base)
                .map(|path| path.display().to_string())
                .or_else(|| Some(String::new())),
        };
        crate::new_cmd::NewOptions {
            title_id: text(&self.title_id),
            name: text(&self.name),
            product_code: text(&self.product_code),
            stack_size: text(&self.stack_size),
            icon: typed_path(&self.icon, base),
            banner: typed_path(&self.banner, base),
            logo,
            romfs: typed_path(&self.romfs, base),
            force: self.replace,
        }
    }

    /// The work; relative paths are taken in `base`.
    pub fn action(&self, base: &Path) -> Action {
        let (elf, output, options) = (self.elf.clone(), self.output_in(base), self.options(base));
        (
            format!("new project {}", file_name(&output)),
            Box::new(move |cancel: &Cancel| {
                crate::ops::new_project(&elf, &output, options, cancel)
            }),
        )
    }
}

/// Decompressing BLZ code into `<stem>-decompressed.bin` beside it.
#[derive(Debug, Clone)]
pub struct DecompressRequest {
    pub input: PathBuf,
    pub output: String,
    pub replace: bool,
    /// The user changed the output.
    pub edited: bool,
}

impl DecompressRequest {
    pub fn new(input: &Path) -> DecompressRequest {
        let stem = input
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|stem| !stem.is_empty())
            .unwrap_or_else(|| "code".into());
        DecompressRequest {
            input: input.to_path_buf(),
            output: input
                .with_file_name(format!("{stem}-decompressed.bin"))
                .display()
                .to_string(),
            replace: false,
            edited: false,
        }
    }

    pub fn output_in(&self, base: &Path) -> PathBuf {
        base.join(self.output.trim())
    }

    /// The work; a relative output is taken in `base`.
    pub fn action(&self, base: &Path) -> Action {
        let (input, output, replace) = (self.input.clone(), self.output_in(base), self.replace);
        (
            format!("decompress {}", file_name(&input)),
            Box::new(move |_: &Cancel| crate::ops::decompress(&input, &output, replace)),
        )
    }
}

/// Exporting the key file for another emulator.
#[derive(Debug, Clone)]
pub struct KeysExportRequest {
    pub output: PathBuf,
    pub format: crate::keys_cmd::ExportFormat,
    pub replace: bool,
}

impl KeysExportRequest {
    pub fn new(output: &Path) -> KeysExportRequest {
        KeysExportRequest {
            output: output.to_path_buf(),
            format: crate::keys_cmd::ExportFormat::Azahar,
            replace: false,
        }
    }

    /// The work, reading the key file `keys`.
    pub fn action(&self, keys: Option<PathBuf>) -> Action {
        let (output, format, replace) = (self.output.clone(), self.format, self.replace);
        (
            "export the key file".to_string(),
            Box::new(move |_: &Cancel| {
                crate::ops::keys_export(&output, format, keys.as_deref(), replace)
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `name` in the folder `dir`, with the platform's separator, as the requests join them.
    fn beside(dir: &str, name: &str) -> String {
        Path::new(dir).join(name).display().to_string()
    }

    #[test]
    fn crypto_choices_say_what_the_emulator_gets() {
        assert_eq!(
            BuildMode::Auto.outcome(),
            "Changed projects build unencrypted and run in the emulator; an unchanged one builds encrypted like the source, which the emulator cannot load."
        );
        assert_eq!(BuildMode::NoCrypto.outcome(), "Runs in the emulator.");
        assert_eq!(
            BuildMode::KeepCrypto.outcome(),
            "Encrypted like the source: for a console; the emulator cannot load it."
        );
    }

    #[test]
    fn build_choices_have_one_label_for_every_front_end() {
        assert_eq!(
            BuildMode::Auto.label(),
            "Automatic: unchanged parts keep the source's crypto"
        );
        assert_eq!(
            BuildMode::NoCrypto.label(),
            "Unencrypted (for emulators such as AzaharPlus)"
        );
        assert_eq!(BuildMode::KeepCrypto.label(), "Encrypted like the source");
        assert_eq!(BuildKind::Same.label(), "The project's own kind");
        assert_eq!(BuildKind::Cia.label(), "CIA (installable)");
        assert_eq!(BuildKind::Cci.label(), "CCI (game card image)");
    }
    use crate::front::testing::fixture;
    use citrus_core::test_support::cci::{CciSpec, build_cci};
    use citrus_core::test_support::ncch::dummy_keys;

    #[test]
    fn extract_defaults_to_the_stem_beside_the_source() {
        let request = ExtractRequest::new(Path::new("/x/game.cia"));
        assert_eq!(request.output, beside("/x", "game"));
        assert!(!request.replace);
    }

    #[test]
    fn unpacking_names_the_folder_after_the_title() {
        let request = ExtractRequest::new(Path::new(
            "/x/000400000008C400 Tomodachi Life (CTR-P-EC6P) (v2.3.0) (E).legit.cia",
        ));
        assert_eq!(request.output, beside("/x", "Tomodachi Life v2.3.0"));
        let f = fixture();
        let request = ExtractRequest::new(&f.dir.path().join("game.cia"));
        assert_eq!(
            request.output,
            f.dir.path().join("game v2.3.0").display().to_string()
        );
        let request = ExtractRequest::new(Path::new("/x/A: B? (v1.0.0).cia"));
        assert_eq!(request.output, beside("/x", "A- B- v1.0.0"));
    }

    #[test]
    fn build_offers_only_valid_kinds_and_safe_defaults() {
        let f = fixture();
        let keys = dummy_keys();
        std::fs::write(
            f.dir.path().join("card.cci"),
            build_cci(&CciSpec::sample(&keys)),
        )
        .unwrap();
        let cancel = Cancel::default();
        for (file, project) in [("card.cci", "cci-project"), ("app.cxi", "cxi-project")] {
            crate::ops::extract(
                &f.dir.path().join(file),
                &f.dir.path().join(project),
                Some(&f.keys),
                false,
                &cancel,
            )
            .unwrap();
        }
        for (project, kinds) in [
            ("project", vec![BuildKind::Same, BuildKind::Cci]),
            ("cci-project", vec![BuildKind::Same, BuildKind::Cia]),
            ("cxi-project", vec![BuildKind::Same, BuildKind::Cia]),
        ] {
            assert_eq!(
                BuildRequest::new(&f.dir.path().join(project))
                    .unwrap()
                    .kinds(),
                kinds
            );
        }
        let mut request = BuildRequest::new(&f.dir.path().join("cxi-project")).unwrap();
        assert!(
            request.output.ends_with("cxi-project-build.cxi"),
            "{}",
            request.output
        );
        request.set_kind(BuildKind::Cia);
        assert!(
            request.output.ends_with("cxi-project-build.cia"),
            "{}",
            request.output
        );
        request.output = "mine.cia".into();
        request.edited = true;
        request.set_kind(BuildKind::Same);
        assert_eq!(request.output, "mine.cia");
        assert_eq!(
            request.output_in(f.dir.path()),
            f.dir.path().join("mine.cia")
        );
    }

    #[test]
    fn cancelled_extract_writes_nothing() {
        let f = fixture();
        let request = ExtractRequest::new(&f.dir.path().join("game.cia"));
        let (_, action) = request.action(Some(f.keys.clone()), f.dir.path());
        let cancel = Cancel::default();
        cancel.cancel();
        assert!(action(&cancel).is_err());
        assert!(!f.dir.path().join("game").exists());
    }

    #[test]
    fn build_request_builds_identically() {
        let f = fixture();
        let request = BuildRequest::new(&f.dir.path().join("project")).unwrap();
        let (what, action) = request.action(Some(f.keys.clone()), f.dir.path());
        assert_eq!(what, "build project");
        let outcome = action(&Cancel::default()).unwrap();
        assert!(outcome.text.contains("identical to the source"));
        assert!(
            std::fs::read(f.dir.path().join("project-build.cia")).unwrap()
                == std::fs::read(f.dir.path().join("game.cia")).unwrap()
        );
    }

    #[test]
    fn new_request_defaults_match_the_cli() {
        let request = NewRequest::new(Path::new("/x/my-app.v2.elf"));
        assert_eq!(request.output, beside("/x", "my-app.v2"));
        assert_eq!(request.name, "my-appv2");
        assert_eq!(request.title_id, "000400000FF3FF00");
        assert_eq!(request.product_code, "CTR-P-CTAP");
        assert_eq!(request.stack_size, "0x40000");
        assert_eq!(request.logo, LogoChoice::Homebrew);
        assert!(!request.replace);
    }

    #[test]
    fn empty_optional_fields_are_omitted() {
        let mut request = NewRequest::new(Path::new("/x/app.elf"));
        let options = request.options(Path::new("/base"));
        assert!(options.icon.is_none() && options.banner.is_none() && options.romfs.is_none());
        assert_eq!(options.logo.as_deref(), Some("homebrew"));
        request.icon = "icon.smdh".into();
        request.romfs = " ".into();
        request.logo = LogoChoice::File;
        request.logo_file = "none".into();
        let options = request.options(Path::new("/base"));
        assert_eq!(options.icon.as_deref(), Some(Path::new("/base/icon.smdh")));
        assert!(options.romfs.is_none());
        // a logo file named like a keyword is still a file
        assert_eq!(options.logo, Some(beside("/base", "none")));
        request.logo = LogoChoice::None;
        assert_eq!(
            request.options(Path::new("/base")).logo.as_deref(),
            Some("none")
        );
    }

    #[test]
    fn decompress_default_output() {
        let request = DecompressRequest::new(Path::new("/x/code.lz"));
        assert_eq!(request.output, beside("/x", "code-decompressed.bin"));
    }

    #[test]
    fn export_elf_request_names_the_elf_after_the_input() {
        assert_eq!(
            ExportElfRequest::new(Path::new("/x/Game v1.0.0")).output,
            Path::new("/x/Game v1.0.0.elf")
        );
        assert_eq!(
            ExportElfRequest::new(Path::new("/x/game.cia")).output,
            Path::new("/x/game.elf")
        );
    }

    #[test]
    fn keys_export_request_defaults_to_azahar() {
        let request = KeysExportRequest::new(Path::new("/x/keys.txt"));
        assert_eq!(request.format, crate::keys_cmd::ExportFormat::Azahar);
        assert!(!request.replace);
    }
}
