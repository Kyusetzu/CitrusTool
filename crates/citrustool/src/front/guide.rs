//! What the front ends say about the three jobs: unpacking a title, building a project back into
//! something that runs, and what that needs. One place for every sentence, so every screen
//! says the same.

use std::path::Path;

use citrus_core::project::Container;

use crate::front::listing::project_title;
use crate::front::requests::{BuildKind, BuildMode, BuildRequest};
pub use crate::front::requests::{
    DecompressRequest, ExportElfRequest, KeysExportRequest, LOGO_CHOICES, LogoChoice, NewRequest,
    SEND_CHOICES, SendChoice, SendRequest,
};

/// The step after a project was made from an ELF.
pub fn new_next_step() -> &'static str {
    "Select it and build it For the emulator or For the console."
}

/// Why a file that is only inspected has no Unpack.
pub const INSPECT_ONLY: &str = "This file is inspected, not unpacked: use Info and Verify below.";
pub use crate::front::settings::{MOD_DESTINATIONS, ModDestination, Settings};
use crate::front::title::TitleKind;
use crate::ops::ModTarget;

/// Where a build should run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Emulator,
    Console,
    GameCard,
    /// Only the changes, as a LayeredFS mod (to AzaharPlus, an SD card or a 3DS).
    Mod,
}

impl Target {
    pub fn label(self) -> &'static str {
        match self {
            Target::Emulator => "For the emulator",
            Target::Console => "For the console",
            Target::GameCard => "Game card image",
            Target::Mod => "As a mod (LayeredFS)",
        }
    }

    /// What this target builds, in one sentence.
    pub fn explain(self) -> &'static str {
        match self {
            Target::Emulator => "Unencrypted CIA: AzaharPlus loads only unencrypted titles.",
            Target::Console => {
                "CIA as installable as the original: unchanged parts keep their encryption."
            }
            Target::GameCard => "CCI (.3ds), for flashcarts and emulators that load card images.",
            Target::Mod => {
                "Only the changed files go to the device; the installed game stays as it is."
            }
        }
    }

    /// What to do with the built file.
    pub fn next_step(self) -> &'static str {
        match self {
            Target::Emulator => {
                "Install it in AzaharPlus: File > Install CIA…, then start it from the game list."
            }
            Target::Console => {
                "Copy it to the SD card and install it with FBI. Changed titles need signature \
                 patches (Luma3DS)."
            }
            Target::GameCard => "Load the .3ds in your emulator or copy it to your flashcart.",
            Target::Mod => destination_next_step(ModDestination::Folder),
        }
    }

    /// What to do with the result; a mod's next step depends on where it went.
    pub fn next_step_for(self, destination: Option<ModDestination>) -> &'static str {
        match (self, destination) {
            (Target::Mod, Some(destination)) => destination_next_step(destination),
            _ => self.next_step(),
        }
    }

    /// Sets `request`'s crypto mode and kind for this target.
    pub fn apply(self, request: &mut BuildRequest) {
        request.target = self;
        if self == Target::Mod {
            let destination = request.destination;
            request.set_destination(destination, &[]);
            return;
        }
        let (mode, kind) = match self {
            Target::Emulator => (BuildMode::NoCrypto, cia_kind(request)),
            Target::Console => (BuildMode::Auto, cia_kind(request)),
            Target::GameCard => (
                BuildMode::Auto,
                cci_kind(request).unwrap_or(BuildKind::Same),
            ),
            Target::Mod => unreachable!("handled above"),
        };
        request.mode = mode;
        request.set_kind(kind);
    }
}

/// The kind that makes `request` build a CIA.
fn cia_kind(request: &BuildRequest) -> BuildKind {
    if request.container == Container::Cia {
        BuildKind::Same
    } else {
        BuildKind::Cia
    }
}

/// The kind that makes `request` build a CCI, if the project can become one.
fn cci_kind(request: &BuildRequest) -> Option<BuildKind> {
    if request.container == Container::Cci {
        Some(BuildKind::Same)
    } else {
        request
            .kinds()
            .contains(&BuildKind::Cci)
            .then_some(BuildKind::Cci)
    }
}

/// Whether a title of `kind` can become a game card image: games can, updates, DLC and system
/// titles cannot; an unknown kind is left to the build.
pub fn card_allowed(kind: Option<TitleKind>) -> bool {
    matches!(kind, None | Some(TitleKind::Game))
}

/// The targets `request`'s project can be built for.
pub fn targets(request: &BuildRequest) -> Vec<Target> {
    let mut targets = vec![Target::Emulator, Target::Console];
    let kind = project_title(&request.project).kind;
    if cci_kind(request).is_some() && card_allowed(kind) {
        targets.push(Target::GameCard);
    }
    if matches!(kind, None | Some(TitleKind::Game) | Some(TitleKind::Update))
        && elf_allowed(&request.project)
    {
        targets.push(Target::Mod);
    }
    targets
}

/// Whether `project` holds game code: a content whose ExeFS has `.code` and whose ExHeader is
/// there. Such projects can become mods and can export their code as an ELF.
pub fn elf_allowed(project: &Path) -> bool {
    let Ok(text) = citrus_core::project::read_manifest_text(project) else {
        return false;
    };
    let Ok(manifest) = citrus_core::project::Manifest::from_toml(&text) else {
        return false;
    };
    manifest.content.iter().any(|content| {
        let has_code = content
            .ncch
            .exefs
            .iter()
            .flat_map(|exefs| &exefs.files)
            .any(|file| file.name == ".code");
        has_code && project.join(&content.folder).join("exheader.bin").is_file()
    })
}

/// What a mod export of a project would hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModPreview {
    /// RomFS files plus code and ExHeader, if changed. None: sending takes an earlier mod away.
    pub files: usize,
    /// Changes LayeredFS cannot carry, each "path (reason)".
    pub not_exported: Vec<String>,
}

/// What exporting `project` as a mod would send, or why it cannot be exported. Loads the
/// project, so front ends call it once per selection, never per frame.
pub fn mod_preview(project: &Path) -> Result<ModPreview, String> {
    let cancel = citrus_core::output::Cancel::default();
    let loaded = citrus_core::project::LoadedProject::load(project, &cancel)
        .map_err(|err| err.to_string())?;
    let plan = match citrus_core::layeredfs::plan_layeredfs(&loaded) {
        Ok(plan) => plan,
        Err(citrus_core::build::BuildError::NothingForAMod { not_exported, .. }) => {
            return Ok(ModPreview {
                files: 0,
                not_exported,
            });
        }
        Err(err) => return Err(err.to_string()),
    };
    Ok(ModPreview {
        files: plan.romfs.len() + usize::from(plan.code.is_some()) + usize::from(plan.exheader),
        not_exported: plan.not_exported,
    })
}

/// What to do after a mod went to `destination`.
pub fn destination_next_step(destination: ModDestination) -> &'static str {
    match destination {
        ModDestination::Azahar => "Start the game in AzaharPlus; the mod is loaded automatically.",
        ModDestination::Folder => {
            "Copy the luma folder to the root of the SD card and enable \"Enable game patching\" in the Luma3DS configuration (hold SELECT while powering on)."
        }
        ModDestination::SdCard | ModDestination::Ftp => {
            "Restart the game on the 3DS. If game patching is off, enable it in the Luma3DS configuration (hold SELECT while powering on)."
        }
    }
}

/// Why no mod goes to the SD card yet.
pub const NO_SD_CARD: &str = if cfg!(windows) {
    "No SD card found - insert one, enter its drive (for example E:\\) or choose Folder"
} else {
    "No SD card found - insert one, enter its folder or choose Folder"
};

/// Where `request`'s mod goes, or why it cannot go there yet. `azahar` is AzaharPlus's user
/// folder if found; Folder and SD card take their path from the output field.
pub fn destination_target(
    request: &BuildRequest,
    settings: &Settings,
    azahar: Option<std::path::PathBuf>,
    base: &Path,
) -> Result<ModTarget, &'static str> {
    match request.destination {
        ModDestination::Azahar => azahar.map(ModTarget::Azahar).ok_or(
            "AzaharPlus data folder not found - set it under Emulator in the CitrusTool menu",
        ),
        ModDestination::Folder => Ok(ModTarget::Folder(request.output_in(base))),
        ModDestination::SdCard => {
            let card = base.join(crate::deliver::places::card_named(&request.output));
            if request.output.is_empty() || !card.is_dir() {
                Err(NO_SD_CARD)
            } else {
                Ok(ModTarget::SdCard(card))
            }
        }
        ModDestination::Ftp => settings
            .ftp_addr()
            .map(ModTarget::Ftp)
            .ok_or("Set the console address under Console in the CitrusTool menu"),
    }
}

/// The target `request` currently builds for, if its mode and kind match one.
pub fn target_of(request: &BuildRequest) -> Option<Target> {
    if request.target == Target::Mod {
        return Some(Target::Mod);
    }
    targets(request)
        .into_iter()
        .filter(|t| *t != Target::Mod)
        .find(|target| {
            let mut probe = request.clone();
            target.apply(&mut probe);
            probe.mode == request.mode && probe.kind == request.kind
        })
}

/// One step of the start card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub title: &'static str,
    pub body: String,
}

/// The start card: the three jobs in order.
pub fn start_steps() -> [Step; 3] {
    [
        Step {
            title: "Unpack a game or app",
            body: "Select a .cia, .3ds or .cxi file on the left and press Unpack. You get a \
                   project folder you can edit."
                .into(),
        },
        Step {
            title: "Build it again",
            body: "Select the project folder, choose where it should run, and press Build. \
                   Changed files are packed in; nothing else changes."
                .into(),
        },
        Step {
            title: "What you need",
            body: "Decrypted games need no keys. Encrypted ones need your console's keys once: \
                   Keys and seeds in the CitrusTool menu shows where to get them."
                .into(),
        },
    ]
}

/// A section of the setup page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub title: &'static str,
    /// Ready or missing, for sections that have a state.
    pub status: Option<String>,
    pub lines: Vec<String>,
}

/// How a front end names the two setup actions: from a console dump, and importing a key file.
pub struct SetupActions {
    pub dump: &'static str,
    pub import: &'static str,
}

/// The GUI's buttons.
pub const GUI_ACTIONS: SetupActions = SetupActions {
    dump: "\"Use console dump…\"",
    import: "\"Import key file…\"",
};

/// The setup page: keys, seeds, and how to play what was built. `keys` is the key file's state:
/// how many keys it holds, or `None` when it cannot be read; `actions` names the front end's
/// setup actions.
pub fn setup_sections(
    key_file: &Path,
    keys: Option<usize>,
    seeddb: bool,
    actions: &SetupActions,
    console: Option<&str>,
    azahar: Option<&Path>,
) -> Vec<Section> {
    let file = key_file.display();
    vec![
        Section {
            title: "Keys",
            status: Some(match keys {
                Some(n) => format!("Ready: {n} keys in {file}"),
                None => format!("Missing: no key file at {file}"),
            }),
            lines: vec![
                "Needed to unpack encrypted games and apps (most dumps from a console). Decrypted \
                 ones need no keys."
                    .into(),
                "Get them from your own 3DS: put tools/gm9/CitrusToolDump.lua into \
                 0:/gm9/luascripts/ on the SD card, run it in GodMode9 (HOME menu > Lua scripts…), \
                 then copy 0:/gm9/out/citrustool-… to this computer."
                    .into(),
                format!(
                    "Then choose {} here. CitrusTool writes the keys to {file}.",
                    actions.dump
                ),
                format!(
                    "Already have an Azahar or Citra aes_keys.txt? Choose {}.",
                    actions.import
                ),
            ],
        },
        Section {
            title: "Seeds",
            status: Some(if seeddb {
                "Ready".into()
            } else {
                "Missing (only needed for seed-encrypted titles)".into()
            }),
            lines: vec![
                "Only for seed-encrypted titles. seeddb.bin comes with the console dump; Use \
                 console dump… copies it next to the key file."
                    .into(),
            ],
        },
        Section {
            title: "Console",
            status: Some(match console {
                Some(console) => format!("Set: {console}"),
                None => "Not set".into(),
            }),
            lines: vec![
                "For sending to the 3DS over FTP (ftpd) and installing with FBI.".into(),
                "ftpd shows the address on the 3DS's top screen, for example 192.168.1.20:5000;"
                    .into(),
                "enter it as shown, or the address alone with ftpd's port separately.".into(),
            ],
        },
        Section {
            title: "Emulator",
            status: Some(match azahar {
                Some(dir) => format!("Found: {}", dir.display()),
                None => "Not found".into(),
            }),
            lines: vec!["Where AzaharPlus keeps its data; mods go to load/mods/ inside it.".into()],
        },
        Section {
            title: "Playing",
            status: None,
            lines: [Target::Emulator, Target::Console]
                .into_iter()
                .flat_map(|t| {
                    [
                        format!("{}: {}", t.label(), t.explain()),
                        t.next_step().into(),
                    ]
                })
                .collect(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(f: &crate::front::testing::Fixture) -> BuildRequest {
        BuildRequest::new(&f.dir.path().join("project")).unwrap()
    }

    #[test]
    fn targets_set_mode_and_kind() {
        let f = crate::front::testing::fixture();
        let mut r = request(&f);
        assert_eq!(
            targets(&r),
            [
                Target::Emulator,
                Target::Console,
                Target::GameCard,
                Target::Mod
            ]
        );
        Target::Emulator.apply(&mut r);
        assert_eq!((r.mode, r.kind), (BuildMode::NoCrypto, BuildKind::Same));
        assert!(r.output.ends_with(".cia"), "{}", r.output);
        assert_eq!(target_of(&r), Some(Target::Emulator));
        Target::GameCard.apply(&mut r);
        assert_eq!((r.mode, r.kind), (BuildMode::Auto, BuildKind::Cci));
        assert!(r.output.ends_with(".cci"), "{}", r.output);
        Target::Console.apply(&mut r);
        assert_eq!(target_of(&r), Some(Target::Console));
    }

    #[test]
    fn only_games_become_game_cards() {
        use crate::front::title::TitleKind;
        assert!(card_allowed(Some(TitleKind::Game)));
        assert!(card_allowed(None), "unknown: the build decides");
        for kind in [
            TitleKind::Update,
            TitleKind::Dlc,
            TitleKind::System,
            TitleKind::Demo,
        ] {
            assert!(!card_allowed(Some(kind)), "{kind:?}");
        }
    }

    #[test]
    fn copy_is_as_agreed() {
        assert_eq!(Target::Emulator.label(), "For the emulator");
        assert_eq!(
            Target::Emulator.explain(),
            "Unencrypted CIA: AzaharPlus loads only unencrypted titles."
        );
        assert_eq!(
            Target::Console.next_step(),
            "Copy it to the SD card and install it with FBI. Changed titles need signature patches (Luma3DS)."
        );
        let steps = start_steps();
        assert_eq!(
            steps.map(|s| s.title),
            ["Unpack a game or app", "Build it again", "What you need"]
        );
        let sections = setup_sections(
            Path::new("/k/keys.txt"),
            Some(12),
            false,
            &GUI_ACTIONS,
            Some("192.168.1.20:5000"),
            None,
        );
        // the window has no place of that name any more
        let lines = sections.iter().flat_map(|s| &s.lines);
        assert!(lines.clone().count() > 0 && lines.clone().all(|l| !l.contains("Setup")));
        assert_eq!(
            sections.iter().map(|s| s.title).collect::<Vec<_>>(),
            ["Keys", "Seeds", "Console", "Emulator", "Playing"]
        );
        assert_eq!(
            sections[0].status.as_deref(),
            Some("Ready: 12 keys in /k/keys.txt")
        );
        assert_eq!(
            sections[1].status.as_deref(),
            Some("Missing (only needed for seed-encrypted titles)")
        );
        assert_eq!(
            sections[0].lines[2],
            "Then choose \"Use console dump…\" here. CitrusTool writes the keys to /k/keys.txt."
        );
        assert_eq!(
            sections[2].status.as_deref(),
            Some("Set: 192.168.1.20:5000")
        );
        assert_eq!(
            sections[2].lines,
            [
                "For sending to the 3DS over FTP (ftpd) and installing with FBI.",
                "ftpd shows the address on the 3DS's top screen, for example 192.168.1.20:5000;",
                "enter it as shown, or the address alone with ftpd's port separately.",
            ]
        );
        assert_eq!(sections[3].status.as_deref(), Some("Not found"));
        assert_eq!(
            sections[3].lines,
            ["Where AzaharPlus keeps its data; mods go to load/mods/ inside it."]
        );
        let missing = setup_sections(
            Path::new("/k/keys.txt"),
            None,
            true,
            &GUI_ACTIONS,
            None,
            Some(Path::new("/az")),
        );
        assert_eq!(
            missing[0].status.as_deref(),
            Some("Missing: no key file at /k/keys.txt")
        );
        assert_eq!(missing[2].status.as_deref(), Some("Not set"));
        assert_eq!(missing[3].status.as_deref(), Some("Found: /az"));
        assert_eq!(
            missing[4].lines[0],
            "For the emulator: Unencrypted CIA: AzaharPlus loads only unencrypted titles."
        );
    }

    #[test]
    fn mod_target_is_offered_for_games() {
        let f = crate::front::testing::fixture();
        let r = request(&f);
        assert!(targets(&r).contains(&Target::Mod));
        assert!(elf_allowed(&r.project));
        assert!(!elf_allowed(f.dir.path()));
    }

    #[test]
    fn mod_target_keeps_mode_and_kind() {
        let f = crate::front::testing::fixture();
        let mut r = request(&f);
        Target::Console.apply(&mut r);
        let (mode, kind) = (r.mode, r.kind);
        Target::Mod.apply(&mut r);
        assert_eq!((r.mode, r.kind), (mode, kind));
        assert_eq!(target_of(&r), Some(Target::Mod));
        Target::Emulator.apply(&mut r);
        assert_eq!(target_of(&r), Some(Target::Emulator));
    }

    #[test]
    fn mod_copy_and_next_step_per_destination() {
        assert_eq!(Target::Mod.label(), "As a mod (LayeredFS)");
        assert_eq!(
            Target::Mod.explain(),
            "Only the changed files go to the device; the installed game stays as it is."
        );
        assert_eq!(
            Target::Mod.next_step_for(Some(ModDestination::Azahar)),
            "Start the game in AzaharPlus; the mod is loaded automatically."
        );
        assert_eq!(
            Target::Mod.next_step_for(Some(ModDestination::Folder)),
            "Copy the luma folder to the root of the SD card and enable \"Enable game patching\" in the Luma3DS configuration (hold SELECT while powering on)."
        );
        let device = "Restart the game on the 3DS. If game patching is off, enable it in the Luma3DS configuration (hold SELECT while powering on).";
        assert_eq!(
            Target::Mod.next_step_for(Some(ModDestination::SdCard)),
            device
        );
        assert_eq!(Target::Mod.next_step_for(Some(ModDestination::Ftp)), device);
        assert_eq!(
            Target::Console.next_step_for(None),
            Target::Console.next_step()
        );
        assert_eq!(
            MOD_DESTINATIONS.map(ModDestination::label),
            ["AzaharPlus", "Folder", "SD card", "3DS (FTP)"]
        );
    }

    #[test]
    fn destination_reasons() {
        let f = crate::front::testing::fixture();
        let base = f.dir.path();
        let mut r = request(&f);
        Target::Mod.apply(&mut r);
        let settings = Settings::default();
        r.set_destination(ModDestination::Azahar, &[]);
        assert_eq!(
            destination_target(&r, &settings, None, base).unwrap_err(),
            "AzaharPlus data folder not found - set it under Emulator in the CitrusTool menu"
        );
        assert_eq!(
            destination_target(&r, &settings, Some(base.join("az")), base).unwrap(),
            ModTarget::Azahar(base.join("az"))
        );
        r.set_destination(ModDestination::SdCard, &[]);
        assert_eq!(
            destination_target(&r, &settings, None, base).unwrap_err(),
            NO_SD_CARD
        );
        r.set_destination(ModDestination::SdCard, &[base.join("sub")]);
        assert_eq!(
            destination_target(&r, &settings, None, base).unwrap(),
            ModTarget::SdCard(base.join("sub"))
        );
        r.set_destination(ModDestination::Ftp, &[]);
        assert_eq!(
            destination_target(&r, &settings, None, base).unwrap_err(),
            "Set the console address under Console in the CitrusTool menu"
        );
        let console = Settings {
            console: Some("192.168.1.20".into()),
            ..Settings::default()
        };
        assert_eq!(
            destination_target(&r, &console, None, base).unwrap(),
            ModTarget::Ftp("192.168.1.20:5000".into())
        );
        r.set_destination(ModDestination::Folder, &[]);
        assert!(r.output.ends_with("project-luma"), "{}", r.output);
        assert_eq!(
            destination_target(&r, &settings, None, base).unwrap(),
            ModTarget::Folder(base.join(&r.output))
        );
    }

    #[test]
    fn mod_preview_counts_and_lists() {
        let f = crate::front::testing::fixture();
        let project = f.dir.path().join("project");
        let preview = mod_preview(&project).unwrap();
        assert!(
            preview.files == 0 && preview.not_exported.is_empty(),
            "{preview:?}"
        );
        std::fs::write(project.join("0000/romfs/a.txt"), b"edited").unwrap();
        std::fs::remove_file(project.join("0000/romfs/Z.bin")).unwrap();
        let preview = mod_preview(&project).unwrap();
        assert_eq!(preview.files, 1);
        assert_eq!(preview.not_exported, ["0000/romfs/Z.bin (removed)"]);
    }

    #[test]
    fn send_and_elf_requests() {
        let f = crate::front::testing::fixture();
        let send = SendRequest::new(&f.dir.path().join("game.cia"), SendChoice::Fbi);
        assert_eq!(
            send.action(&Settings::default()).err(),
            Some("Set the console address under Console in the CitrusTool menu")
        );
        assert_eq!(SendChoice::FtpToSd.label(), "Copy to SD card (FTP)");
        assert_eq!(SendChoice::Fbi.label(), "Install with FBI");
        let elf = ExportElfRequest::new(&f.dir.path().join("project"));
        assert_eq!(elf.output, f.dir.path().join("project.elf"));
    }
}
