//! "The path": the three steps (unpack, change, build and send) that every library entry sits on,
//! per kind of entry. Pure data: a front end draws it.

use citrus_core::detect::FileKind;

use crate::front::actions::{QuickAction, QuickAction::*, quick_actions};
use crate::front::guide::INSPECT_ONLY;
use crate::front::listing::{EntryKind, extractable};

/// Which path an entry is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scenario {
    /// A game or other title file: unpack it, change it, build and send.
    Game,
    /// An unpacked project folder.
    Project,
    /// A file from elsewhere (homebrew ELF, code, anything else).
    Foreign,
}

/// Where the user is on a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepState {
    Done,
    Current,
    Later,
}

/// One of the three steps of a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathStep {
    pub title: &'static str,
    pub state: StepState,
    pub body: String,
    pub actions: Vec<QuickAction>,
    /// A placeholder for what this step will do in a later version.
    pub not_yet: Option<&'static str>,
}

/// What the selection allows beyond its kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Facts {
    /// The entry has code to export (see [`crate::front::listing::has_code`]).
    pub elf_allowed: bool,
    /// A project can be sent to the 3DS.
    pub sendable: bool,
}

/// A short text for a scenario's current step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Explanation {
    pub title: &'static str,
    pub body: &'static str,
}

/// The path an entry is on; folders and unreadable files have none.
pub fn scenario(kind: &EntryKind) -> Option<Scenario> {
    match kind {
        EntryKind::Title(_) => Some(Scenario::Game),
        EntryKind::Project => Some(Scenario::Project),
        EntryKind::Elf | EntryKind::Code | EntryKind::ExportedCode | EntryKind::Other => {
            Some(Scenario::Foreign)
        }
        EntryKind::Parent | EntryKind::Folder | EntryKind::Unreadable(_) | EntryKind::Pending => {
            None
        }
    }
}

fn step(
    title: &'static str,
    state: StepState,
    body: &str,
    actions: Vec<QuickAction>,
    not_yet: Option<&'static str>,
) -> PathStep {
    PathStep {
        title,
        state,
        body: body.to_string(),
        actions,
        not_yet,
    }
}

/// The three steps of `kind`. Each step lists the actions `quick_actions` offers for it (plus Send
/// for a project when `facts.sendable`); an action that is not offered never appears.
pub fn steps(kind: &EntryKind, facts: Facts) -> Option<[PathStep; 3]> {
    use StepState::*;
    let mut offered = quick_actions(kind, facts.elf_allowed);
    if *kind == EntryKind::Project && facts.sendable {
        offered.push(Send);
    }
    let pick = |wanted: &[QuickAction]| -> Vec<QuickAction> {
        wanted
            .iter()
            .copied()
            .filter(|a| offered.contains(a))
            .collect()
    };
    Some(match kind {
        EntryKind::Title(k) if extractable(*k) => {
            let step3 = match k {
                FileKind::Cia => "Nothing to build yet. You can send the CIA to the 3DS unchanged.",
                FileKind::Ncch | FileKind::Ncsd => "Unpack first; then build a CIA and send it.",
                _ => "Nothing to build from this file yet.",
            };
            let game = matches!(k, FileKind::Cia | FileKind::Ncch | FileKind::Ncsd);
            let step2 = if game {
                "Once it is unpacked: texts, textures, sounds and models, each in its tool."
            } else {
                "Unpacking gives you its files; there is no project to change yet."
            };
            let step1 = if game {
                "Unpack it into a project folder you can change."
            } else {
                "Unpack it into a folder of files."
            };
            [
                step(
                    "Unpack",
                    Current,
                    step1,
                    pick(&[Unpack, Info, Verify]),
                    None,
                ),
                step("Change", Later, step2, pick(&[Elf]), None),
                step("Build and send", Later, step3, pick(&[Send]), None),
            ]
        }
        EntryKind::Title(_) => [
            step("Check", Current, INSPECT_ONLY, pick(&[Info, Verify]), None),
            step("Change", Later, "This file is not changed.", vec![], None),
            step(
                "Build and send",
                Later,
                "Nothing to build from this file.",
                vec![],
                None,
            ),
        ],
        EntryKind::Project => [
            step(
                "Unpack",
                Done,
                "Unpacked into this project folder.",
                vec![],
                None,
            ),
            step(
                "Change",
                Current,
                "Change texts, textures, sounds, models and archive entries, each in its tool.",
                pick(&[Files, Text, Textures, Audio, Models, Archives, Elf]),
                None,
            ),
            step(
                "Build and send",
                Later,
                "Choose where it should run.",
                pick(&[Build, Mod, Send, Info]),
                None,
            ),
        ],
        EntryKind::Elf => [
            step(
                "Make a project",
                Current,
                "An ARM program (ELF), as devkitARM links homebrew.",
                pick(&[New]),
                None,
            ),
            step(
                "Change",
                Later,
                "Once it is a project, change its files.",
                vec![],
                None,
            ),
            step(
                "Build and send",
                Later,
                "Then build it as a CIA and send it.",
                vec![],
                None,
            ),
        ],
        EntryKind::Code => [
            step(
                "Recognise",
                Done,
                "Compressed code (BLZ), as in an ExeFS.",
                vec![],
                None,
            ),
            step(
                "Change",
                Current,
                "Decompress it to read the code.",
                pick(&[Decompress]),
                None,
            ),
            step("Put it somewhere", Later, "", vec![], Some(NOT_YET_PUT)),
        ],
        EntryKind::ExportedCode => [
            step("Recognise", Done, "Code exported for Ghidra.", vec![], None),
            step(
                "Change",
                Current,
                "Open it in Ghidra; CitrusTool does not change it.",
                vec![],
                None,
            ),
            step("Put it somewhere", Later, "", vec![], Some(NOT_YET_PUT)),
        ],
        EntryKind::Other => [
            step(
                "Recognise",
                Done,
                "No tool reads this file yet.",
                vec![],
                None,
            ),
            step(
                "Change",
                Current,
                "",
                vec![],
                Some("Files from elsewhere will open in their tool or the hex editor."),
            ),
            step("Put it somewhere", Later, "", vec![], Some(NOT_YET_PUT)),
        ],
        _ => return None,
    })
}

/// The step (0, 1, 2) whose actions hold `action`.
pub fn step_of(kind: &EntryKind, facts: Facts, action: QuickAction) -> Option<usize> {
    steps(kind, facts)?
        .iter()
        .position(|s| s.actions.contains(&action))
}

/// The action whose card a fresh selection opens (None: the current step has its own content).
pub fn first_action(kind: &EntryKind) -> Option<QuickAction> {
    match kind {
        EntryKind::Title(k) if extractable(*k) => Some(Unpack),
        EntryKind::Title(_) => Some(Info),
        EntryKind::Elf => Some(New),
        EntryKind::Code => Some(Decompress),
        _ => None,
    }
}

/// Where it stands, for the library row.
pub fn stand(kind: &EntryKind) -> Option<&'static str> {
    Some(match scenario(kind)? {
        Scenario::Game => "step 1 of 3",
        Scenario::Project => "step 2 of 3",
        Scenario::Foreign => "from elsewhere",
    })
}

/// The last step of a file from elsewhere, which has no actions yet.
pub const NOT_YET_PUT: &str =
    "Putting it into a project, saving it as a new file or sending it to the 3DS comes later.";

/// The explanation of an entry's scenario and current step.
pub fn explain(kind: &EntryKind) -> Option<Explanation> {
    Some(match (scenario(kind)?, kind) {
        (Scenario::Game, EntryKind::Title(k)) if !extractable(*k) => Explanation {
            title: "A file to inspect",
            body: "This file is inspected, not unpacked. Info shows what is in it and Verify \
                   checks its hashes and signatures. Nothing in it is changed or built.",
        },
        (Scenario::Game, _) => Explanation {
            title: "A game or title",
            body: "Unpack it first; what you unpack is what you change. \
                   An update is a project of its own: the game reads the base and the update as \
                   separate archives and picks each file from one of them.",
        },
        (Scenario::Project, _) => Explanation {
            title: "An unpacked project",
            body: "This is the step where you change things: texts, textures, sounds and models, \
                   each in its own tool. When you are done, build it and choose where it should run.",
        },
        (Scenario::Foreign, _) => Explanation {
            title: "A file from elsewhere",
            body: "This file did not come from an unpacked title. CitrusTool does not put it into \
                   a project yet. Its steps show what CitrusTool can do with it today.",
        },
    })
}

/// Wide actions open over the path instead of inside a column.
pub fn is_wide(action: QuickAction) -> bool {
    matches!(action, Files | Text | Textures | Audio | Models | Archives)
}

/// The tool that shows a file in the file view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum View {
    /// Messages and flows.
    Text,
    /// Images, icon, fonts, particle images.
    Texture,
    /// Archives with layouts.
    Layout,
    Audio,
    /// A sequence or a bank: what it holds, line by line.
    Score,
    /// A video: its pictures and its sound.
    Video,
    /// Models, shaders, emitters, banner.
    Model,
    /// Plain text.
    Plain,
    /// A course layout: its map, or its tables.
    Course,
    /// The hex editor: no tool reads this file.
    Bytes,
    /// ExeFS code and CRO: the Ghidra exports.
    Code,
}

/// Whether the view has an expert view; Score, Video, Plain, Bytes and Code have only one view.
pub fn has_expert(view: View) -> bool {
    use View::*;
    !matches!(view, Score | Video | Plain | Bytes | Code)
}

/// What the "?" of a file view says, simple or expert. Views without an expert view answer the
/// simple text for both.
pub fn explain_view(view: View, expert: bool) -> Explanation {
    let expert = expert && has_expert(view);
    let (title, body) = match (view, expert) {
        (View::Text, false) => (
            "Text",
            "This view shows the messages of the file, with the tags kept safe. Edit a message and press Save to write it back into the project. Nothing changes in the game until you build.",
        ),
        (View::Text, true) => (
            "Text, expert",
            "The expert view adds a tag bar, colours, a preview of the text box, the languages of the file and its info. Save writes your edits back into the project file. Use it when messages carry tags or when the width of a line matters.",
        ),
        (View::Texture, false) => (
            "Textures",
            "This is the simple view of the images in the file. Export writes them as PNG files into a folder, and Import reads changed PNG files back, with a check before Apply. Restore original brings the first version of the file back, and the Expert switch shows each image closely.",
        ),
        (View::Texture, true) => (
            "Textures, expert",
            "The expert view lists the textures of the file and previews one, with Zoom and Level. Beside it are the facts: Name, Format, Size, Levels, Bytes, where it sits in the archive, what uses it, and Find models. Nothing changes in the game until you build.",
        ),
        (View::Layout, false) => (
            "Layouts",
            "The simple view draws the layout on its screen, top and bottom together when the file has both, and plays its animations with Play and Loop. Click an image to choose it: Images on this screen lists the images these layouts show, with Replace with a PNG and Save as PNG, and All images lists every image in the file. Save picture, Save animation and Restore original stay below the screens, and the background, outlines and edits are in the expert view.",
        ),
        (View::Layout, true) => (
            "Layouts, expert",
            "The expert view has the tabs Layout, Animations, Tables and File. Layout holds the pane tree, the picture and the inspector, which changes position, size, opacity, visibility and colours of a pane until Save to project writes the file. Animations shows the keys on a timeline (Space plays), Tables lists every pane and material, and File shows the archive's members, the sections and the first bytes.",
        ),
        (View::Audio, false) => (
            "Audio",
            "The simple view plays the sound and draws its wave. Export writes sounds as WAV files into a folder, and Import reads changed WAV files back, with a check before Apply. Restore original brings the first version back, and the Expert switch works on one sound.",
        ),
        (View::Audio, true) => (
            "Audio, expert",
            "The expert view plays one sound and lets you set trim, loop markers and gain, then Apply edits writes them into the file. Import file replaces the sound with a WAV, FLAC, OGG or MP3, converted to its rate and channels. Reset edits forgets what you set.",
        ),
        (View::Score, _) => (
            "Sequence or bank",
            "Listing shows what a sequence plays, or the instruments of a bank, line by line; it is only read. Bytes shows the file itself, which can be changed byte by byte.",
        ),
        (View::Video, _) => (
            "Video",
            "This view plays the video with its sound: Space plays and pauses, Left and Right go a picture back or on. For a video in 3D choose the eye, for one on two screens the screen. Save as video writes an AVI file for other programs, Save this picture a PNG. A video is only read: its pictures and its sound cannot be replaced yet.",
        ),
        (View::Model, false) => (
            "Models",
            "The simple view lists the animations that fit the model, from this file and from other files, and plays the one you choose: Space plays and pauses, Left and Right step a frame, Loop and Slow change how it runs. Save as video writes it as an animated PNG, and Save for Blender writes the model with that animation as glTF. Restore original appears once the file has changed. Shading, export targets, cameras, pictures and edits are in the expert view.",
        ),
        (View::Model, true) => (
            "Models, expert",
            "The expert view has the tabs View, Light, Maps, Edit, Export and Info. Edit changes colours and visibility, and Import mesh brings in a glTF file, then Save to project writes the file. Whether the game accepts a grown file only the emulator shows.",
        ),
        (View::Plain, _) => (
            "Plain text",
            "This view shows the file as text that you can edit. Save to project writes the text into the project, and Restore original brings the first version back. Nothing changes in the game until you build.",
        ),
        (View::Course, false) => (
            "Course map",
            "This view shows the course from above, with its routes, checkpoints, objects and cameras. Click a point to choose it and drag it to move it. Its values stand beside the map, where points are added and deleted too; what refers to a point by its number follows. Save to project writes the layout, and Restore original brings the first version back. Whether the game takes a layout with more points only the emulator shows.",
        ),
        (View::Course, true) => (
            "Course map, expert",
            "The expert view shows the same layout as tables, one for each kind of entry. Rows can be changed, added and removed; the [sections] and the column names stay. The map follows once the tables are right.",
        ),
        (View::Bytes, _) => (
            "Bytes",
            "No tool knows this kind of file, so it is shown as raw bytes. A file in the RomFS can be changed byte by byte, keeping its length, and Write puts the change into the project. Other files are shown only.",
        ),
        (View::Code, _) => (
            "Code",
            "This is the program code of the game, which has no editor. Code for Ghidra exports the ExeFS code (code.bin) as an ELF file when the project allows it, and Module for Ghidra does the same for a CRO module. The project itself stays as it is.",
        ),
    };
    Explanation { title, body }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::front::actions::quick_actions;
    use crate::front::guide::INSPECT_ONLY;
    use crate::front::listing::EntryKind;
    use citrus_core::detect::FileKind;

    const NONE: Facts = Facts {
        elf_allowed: false,
        sendable: false,
    };
    const BOTH: Facts = Facts {
        elf_allowed: true,
        sendable: true,
    };

    fn kinds() -> Vec<EntryKind> {
        let mut v = vec![
            EntryKind::Parent,
            EntryKind::Folder,
            EntryKind::Project,
            EntryKind::Elf,
            EntryKind::Code,
            EntryKind::ExportedCode,
            EntryKind::Other,
            EntryKind::Unreadable("x".into()),
            EntryKind::Pending,
        ];
        for k in [
            FileKind::Cia,
            FileKind::Ncch,
            FileKind::Ncsd,
            FileKind::ExeFs,
            FileKind::RomFs,
            FileKind::Firm,
            FileKind::Tmd,
            FileKind::Ticket,
            FileKind::Smdh,
        ] {
            v.push(EntryKind::Title(k));
        }
        v
    }

    fn all_facts() -> [Facts; 4] {
        [
            NONE,
            BOTH,
            Facts {
                elf_allowed: true,
                sendable: false,
            },
            Facts {
                elf_allowed: false,
                sendable: true,
            },
        ]
    }

    fn acts(s: &[PathStep; 3]) -> [Vec<QuickAction>; 3] {
        [
            s[0].actions.clone(),
            s[1].actions.clone(),
            s[2].actions.clone(),
        ]
    }

    #[test]
    fn every_kind_has_its_scenario() {
        assert_eq!(
            scenario(&EntryKind::Title(FileKind::Cia)),
            Some(Scenario::Game)
        );
        assert_eq!(
            scenario(&EntryKind::Title(FileKind::Tmd)),
            Some(Scenario::Game)
        );
        assert_eq!(scenario(&EntryKind::Project), Some(Scenario::Project));
        for k in [
            EntryKind::Elf,
            EntryKind::Code,
            EntryKind::ExportedCode,
            EntryKind::Other,
        ] {
            assert_eq!(scenario(&k), Some(Scenario::Foreign), "{k:?}");
        }
    }

    #[test]
    fn steps_follow_the_table() {
        use StepState::*;
        let s = steps(&EntryKind::Title(FileKind::Cia), NONE).unwrap();
        assert_eq!(
            [s[0].title, s[1].title, s[2].title],
            ["Unpack", "Change", "Build and send"]
        );
        assert_eq!(
            [s[0].state, s[1].state, s[2].state],
            [Current, Later, Later]
        );
        assert_eq!(acts(&s), [vec![Unpack, Info, Verify], vec![], vec![Send]]);
        assert_eq!(
            s[2].body,
            "Nothing to build yet. You can send the CIA to the 3DS unchanged."
        );

        let s = steps(&EntryKind::Title(FileKind::Ncch), NONE).unwrap();
        assert_eq!(acts(&s), [vec![Unpack, Info, Verify], vec![], vec![]]);
        assert_eq!(s[2].body, "Unpack first; then build a CIA and send it.");

        let s = steps(&EntryKind::Title(FileKind::Tmd), BOTH).unwrap();
        assert_eq!(
            [s[0].title, s[1].title, s[2].title],
            ["Check", "Change", "Build and send"]
        );
        assert_eq!(
            [s[0].state, s[1].state, s[2].state],
            [Current, Later, Later]
        );
        assert_eq!(acts(&s), [vec![Info, Verify], vec![], vec![]]);
        assert_eq!(s[0].body, INSPECT_ONLY);

        let s = steps(&EntryKind::Project, NONE).unwrap();
        assert_eq!(
            [s[0].title, s[1].title, s[2].title],
            ["Unpack", "Change", "Build and send"]
        );
        assert_eq!([s[0].state, s[1].state, s[2].state], [Done, Current, Later]);
        assert_eq!(
            acts(&s),
            [
                vec![],
                vec![Files, Text, Textures, Audio, Models, Archives],
                vec![Build, Mod, Info]
            ]
        );
        assert_eq!(s[0].body, "Unpacked into this project folder.");
        assert_eq!(
            s[1].body,
            "Change texts, textures, sounds, models and archive entries, each in its tool."
        );
        assert_eq!(s[2].body, "Choose where it should run.");

        let s = steps(&EntryKind::Elf, NONE).unwrap();
        assert_eq!(s[0].title, "Make a project");
        assert_eq!(
            [s[0].state, s[1].state, s[2].state],
            [Current, Later, Later]
        );
        assert_eq!(acts(&s), [vec![New], vec![], vec![]]);

        let s = steps(&EntryKind::Code, NONE).unwrap();
        assert_eq!(
            [s[0].title, s[1].title, s[2].title],
            ["Recognise", "Change", "Put it somewhere"]
        );
        assert_eq!([s[0].state, s[1].state, s[2].state], [Done, Current, Later]);
        assert_eq!(acts(&s), [vec![], vec![Decompress], vec![]]);
        assert!(s[2].not_yet.is_some());

        let s = steps(&EntryKind::ExportedCode, NONE).unwrap();
        assert_eq!(acts(&s), [vec![], vec![], vec![]]);
        assert_eq!(
            s[1].body,
            "Open it in Ghidra; CitrusTool does not change it."
        );
        assert!(s[2].not_yet.is_some());

        let s = steps(&EntryKind::Other, NONE).unwrap();
        assert_eq!(s[0].body, "No tool reads this file yet.");
        assert_eq!(
            s[1].not_yet,
            Some("Files from elsewhere will open in their tool or the hex editor.")
        );
        assert_eq!(s[2].not_yet, Some(NOT_YET_PUT));
        assert_eq!(
            NOT_YET_PUT,
            "Putting it into a project, saving it as a new file or sending it to the 3DS comes later."
        );
    }

    #[test]
    fn texts_say_only_what_exists() {
        let t = |k| steps(&EntryKind::Title(k), NONE).unwrap();
        let build_cia = "Unpack first; then build a CIA and send it.";
        for k in [FileKind::Ncch, FileKind::Ncsd] {
            assert_eq!(t(k)[2].body, build_cia);
        }
        for k in [
            FileKind::ExeFs,
            FileKind::RomFs,
            FileKind::Ivfc,
            FileKind::Firm,
        ] {
            let s = t(k);
            assert_eq!(s[2].body, "Nothing to build from this file yet.", "{k}");
            assert!(!s[1].body.contains("textures"), "{k}");
        }
        for k in [FileKind::Cia, FileKind::Ncch, FileKind::Ncsd] {
            assert!(t(k)[1].body.contains("textures"), "{k}");
        }
        for k in [FileKind::Tmd, FileKind::Ticket, FileKind::Smdh] {
            let e = explain(&EntryKind::Title(k)).unwrap();
            assert!(!e.body.contains("Unpack"), "{k}");
            assert!(e.body.contains("Info"), "{k}");
        }
        let game = explain(&EntryKind::Title(FileKind::Cia)).unwrap();
        assert!(game.body.contains("update is a project of its own"));
        let foreign = explain(&EntryKind::Other).unwrap();
        assert!(foreign.body.contains("does not put it into a project yet"));
        assert!(!foreign.body.contains("choose"));
        assert!(
            foreign
                .body
                .ends_with("Its steps show what CitrusTool can do with it today."),
            "{}",
            foreign.body
        );
        // the Check and Elf steps say what they do, or are deliberately empty
        let c = t(FileKind::Tmd);
        assert_eq!(c[1].body, "This file is not changed.");
        assert_eq!(c[2].body, "Nothing to build from this file.");
        let e = steps(&EntryKind::Elf, NONE).unwrap();
        assert_eq!(e[1].body, "Once it is a project, change its files.");
        assert_eq!(e[2].body, "Then build it as a CIA and send it.");
    }

    #[test]
    fn facts_add_their_actions() {
        let cia = EntryKind::Title(FileKind::Cia);
        assert_eq!(steps(&cia, BOTH).unwrap()[1].actions, [Elf]);
        assert!(steps(&cia, NONE).unwrap()[1].actions.is_empty());
        let p = steps(&EntryKind::Project, BOTH).unwrap();
        assert_eq!(
            p[1].actions,
            [Files, Text, Textures, Audio, Models, Archives, Elf]
        );
        assert_eq!(p[2].actions, [Build, Mod, Send, Info]);
        let cci = EntryKind::Title(FileKind::Ncsd);
        for f in all_facts() {
            let s = steps(&cci, f).unwrap();
            assert!(!s.iter().any(|st| st.actions.contains(&Send)), "{f:?}");
        }
        let c = steps(
            &EntryKind::Project,
            Facts {
                elf_allowed: false,
                sendable: true,
            },
        )
        .unwrap();
        assert_eq!(c[2].actions, [Build, Mod, Send, Info]);
    }

    #[test]
    fn step_of_agrees_with_steps() {
        for kind in kinds() {
            for f in all_facts() {
                let Some(s) = steps(&kind, f) else {
                    assert_eq!(step_of(&kind, f, Info), None);
                    continue;
                };
                let mut offered = quick_actions(&kind, f.elf_allowed);
                if kind == EntryKind::Project && f.sendable {
                    offered.push(Send);
                }
                let mut union: Vec<_> = s.iter().flat_map(|st| st.actions.clone()).collect();
                let mut want = offered.clone();
                let key = |a: &QuickAction| a.label();
                union.sort_by_key(key);
                want.sort_by_key(key);
                assert_eq!(union, want, "{kind:?} {f:?}");
                for a in offered {
                    let i = step_of(&kind, f, a).unwrap();
                    assert!(s[i].actions.contains(&a), "{kind:?} {a:?}");
                }
            }
        }
        assert_eq!(step_of(&EntryKind::Elf, NONE, Build), None);
    }

    #[test]
    fn first_action_is_in_the_current_step() {
        assert_eq!(first_action(&EntryKind::Title(FileKind::Cia)), Some(Unpack));
        assert_eq!(first_action(&EntryKind::Title(FileKind::Tmd)), Some(Info));
        assert_eq!(first_action(&EntryKind::Elf), Some(New));
        assert_eq!(first_action(&EntryKind::Code), Some(Decompress));
        assert_eq!(first_action(&EntryKind::Project), None);
        for kind in kinds() {
            if let Some(a) = first_action(&kind) {
                let s = steps(&kind, NONE).unwrap();
                let cur = s.iter().find(|st| st.state == StepState::Current).unwrap();
                assert!(cur.actions.contains(&a), "{kind:?}");
            }
        }
    }

    #[test]
    fn folders_have_no_path() {
        for k in [
            EntryKind::Parent,
            EntryKind::Folder,
            EntryKind::Unreadable("x".into()),
            EntryKind::Pending,
        ] {
            assert_eq!(scenario(&k), None);
            assert!(steps(&k, BOTH).is_none());
            assert_eq!(first_action(&k), None);
            assert_eq!(stand(&k), None);
            assert!(explain(&k).is_none());
        }
    }

    #[test]
    fn stand_and_wide() {
        assert_eq!(stand(&EntryKind::Title(FileKind::Cia)), Some("step 1 of 3"));
        assert_eq!(stand(&EntryKind::Project), Some("step 2 of 3"));
        assert_eq!(stand(&EntryKind::Other), Some("from elsewhere"));
        for a in [Files, Text, Textures, Audio, Models, Archives] {
            assert!(is_wide(a));
        }
        for a in [Unpack, Info, Verify, Send, Elf, Build, Mod, New, Decompress] {
            assert!(!is_wide(a));
        }
    }

    #[test]
    fn every_view_has_both_explanations() {
        use View::*;
        for v in [
            Text, Texture, Layout, Audio, Score, Video, Model, Plain, Bytes, Code,
        ] {
            for expert in [false, true] {
                let e = explain_view(v, expert);
                assert!(!e.title.is_empty());
                assert!(!e.title.contains('\u{b7}') && !e.body.contains('\u{b7}'));
                let n = e.body.matches('.').count();
                assert!((2..=4).contains(&n), "{v:?} {expert}: {n} sentences");
            }
        }
    }

    #[test]
    fn plain_bytes_and_code_have_no_expert_view() {
        use View::*;
        for v in [Score, Video, Plain, Bytes, Code] {
            assert!(!has_expert(v));
            assert_eq!(explain_view(v, true), explain_view(v, false));
        }
        for v in [Text, Texture, Layout, Audio, Model] {
            assert!(has_expert(v));
            assert_ne!(explain_view(v, true), explain_view(v, false));
        }
    }

    #[test]
    fn view_texts_name_the_switch_spell_colour_and_place_the_hex_editor() {
        use View::*;
        for v in [
            Text, Texture, Layout, Audio, Score, Video, Model, Plain, Bytes, Code,
        ] {
            for expert in [false, true] {
                let body = explain_view(v, expert).body;
                assert!(!body.contains("color"), "{body}");
                assert!(!body.contains("Expert view"), "{body}");
            }
        }
        // the hex editor shows only for RomFS files
        assert!(explain_view(Bytes, false).body.contains("RomFS"));
    }

    #[test]
    fn view_texts_name_no_window_or_files_view() {
        use View::*;
        for v in [
            Text, Texture, Layout, Audio, Score, Video, Model, Plain, Bytes, Code,
        ] {
            for expert in [false, true] {
                let e = explain_view(v, expert);
                for t in [e.title, e.body] {
                    assert!(!t.contains("window") && !t.contains("Files view"), "{t}");
                }
            }
        }
    }

    #[test]
    fn texts_use_no_middle_dots() {
        for kind in kinds() {
            if let Some(e) = explain(&kind) {
                assert!(!e.title.contains('\u{b7}') && !e.body.contains('\u{b7}'));
                let n = e.body.matches('.').count();
                assert!((2..=4).contains(&n), "{kind:?}: {n} sentences");
            }
            for f in all_facts() {
                for st in steps(&kind, f).into_iter().flatten() {
                    for t in [st.title, st.body.as_str(), st.not_yet.unwrap_or("")] {
                        assert!(!t.contains('\u{b7}'), "{t}");
                    }
                }
            }
        }
    }
}
