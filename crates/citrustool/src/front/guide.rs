//! What the front ends say about the three jobs: unpacking a title, building a project back into
//! something that runs, and what that needs. One place for every sentence, so the GUI and the TUI
//! say the same.

use std::path::Path;

use citrus_core::project::Container;

use crate::front::listing::project_title;
use crate::front::requests::{BuildKind, BuildMode, BuildRequest};
use crate::front::title::TitleKind;

/// Where a build should run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Emulator,
    Console,
    GameCard,
}

impl Target {
    pub fn label(self) -> &'static str {
        match self {
            Target::Emulator => "For the emulator",
            Target::Console => "For the console",
            Target::GameCard => "Game card image",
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
        }
    }

    /// Sets `request`'s crypto mode and kind for this target.
    pub fn apply(self, request: &mut BuildRequest) {
        let (mode, kind) = match self {
            Target::Emulator => (BuildMode::NoCrypto, cia_kind(request)),
            Target::Console => (BuildMode::Auto, cia_kind(request)),
            Target::GameCard => (
                BuildMode::Auto,
                cci_kind(request).unwrap_or(BuildKind::Same),
            ),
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
    if cci_kind(request).is_some() && card_allowed(project_title(&request.project).kind) {
        targets.push(Target::GameCard);
    }
    targets
}

/// The target `request` currently builds for, if its mode and kind match one.
pub fn target_of(request: &BuildRequest) -> Option<Target> {
    targets(request).into_iter().find(|target| {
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
            body: "Encrypted games need your console's keys once. Setup shows where to get them \
                   and puts them in place."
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

/// The TUI's keys.
pub const TUI_ACTIONS: SetupActions = SetupActions {
    dump: "d (use a console dump)",
    import: "m (import a key file)",
};

/// The setup page: keys, seeds, and how to play what was built. `keys` is the key file's state:
/// how many keys it holds, or `None` when it cannot be read; `actions` names the front end's
/// setup actions.
pub fn setup_sections(
    key_file: &Path,
    keys: Option<usize>,
    seeddb: bool,
    actions: &SetupActions,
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
                "Needed to unpack encrypted games and apps (most dumps from a console).".into(),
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
                "Only for seed-encrypted titles. seeddb.bin comes with the console dump; Setup \
                 copies it next to the key file."
                    .into(),
            ],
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
            [Target::Emulator, Target::Console, Target::GameCard]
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
        let sections = setup_sections(Path::new("/k/keys.txt"), Some(12), false, &GUI_ACTIONS);
        assert_eq!(
            sections.iter().map(|s| s.title).collect::<Vec<_>>(),
            ["Keys", "Seeds", "Playing"]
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
        let missing = setup_sections(Path::new("/k/keys.txt"), None, true, &TUI_ACTIONS);
        assert_eq!(
            missing[0].status.as_deref(),
            Some("Missing: no key file at /k/keys.txt")
        );
        assert_eq!(
            missing[2].lines[0],
            "For the emulator: Unencrypted CIA: AzaharPlus loads only unencrypted titles."
        );
    }
}
