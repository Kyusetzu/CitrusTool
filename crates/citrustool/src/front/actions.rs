//! The quick actions of a selection: what can be done with it, in the order a front end lists
//! them, with the key letter that chooses each one.

use citrus_core::detect::FileKind;

use crate::front::listing::{EntryKind, extractable};

/// One thing the selection can do; choosing it shows its editor (Info and Verify run at once).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickAction {
    Unpack,
    Info,
    Verify,
    Send,
    Elf,
    Build,
    Mod,
    Files,
    /// The game text of a project (CitrusTool-Text): search, export, import.
    Text,
    /// The textures of a project (CitrusTool-Texture): export and import a PNG folder.
    Textures,
    /// The music and sound effects of a project (CitrusTool-Audio): export and import a WAV folder.
    Audio,
    /// The 3D models of a project (CitrusTool-Model): export them for model editors.
    Models,
    /// The GARC archives of a project: an archive to a folder of numbered files and back.
    Archives,
    New,
    Decompress,
}

impl QuickAction {
    /// The label every front end uses.
    pub fn label(self) -> &'static str {
        match self {
            QuickAction::Unpack => "Unpack",
            QuickAction::Info => "Info",
            QuickAction::Verify => "Verify",
            QuickAction::Send => "Send to 3DS",
            QuickAction::Elf => "Code for Ghidra",
            QuickAction::Build => "Build",
            QuickAction::Mod => "As a mod",
            QuickAction::Files => "Files",
            QuickAction::Text => "Text",
            QuickAction::Textures => "Textures",
            QuickAction::Audio => "Audio",
            QuickAction::Models => "Models",
            QuickAction::Archives => "Archives",
            QuickAction::New => "New project",
            QuickAction::Decompress => "Decompress",
        }
    }

    /// The key that chooses it: decompressing is the code's unpacking.
    pub fn key(self) -> char {
        match self {
            QuickAction::Unpack | QuickAction::Decompress => 'X',
            QuickAction::Info => 'I',
            QuickAction::Verify => 'V',
            QuickAction::Send => 'T',
            QuickAction::Elf => 'E',
            QuickAction::Build => 'B',
            QuickAction::Mod => 'M',
            QuickAction::Files => 'F',
            QuickAction::Text => 'W',
            QuickAction::Textures => 'G',
            QuickAction::Audio => 'A',
            QuickAction::Models => 'D',
            QuickAction::Archives => 'R',
            QuickAction::New => 'N',
        }
    }

    /// Whether choosing it runs it: Info and Verify have no options.
    pub fn runs_at_once(self) -> bool {
        matches!(self, QuickAction::Info | QuickAction::Verify)
    }
}

/// The quick actions of a selection of `kind`; `elf_allowed` says whether it has code to export
/// (see [`crate::front::listing::has_code`]).
pub fn quick_actions(kind: &EntryKind, elf_allowed: bool) -> Vec<QuickAction> {
    use QuickAction::*;
    match kind {
        EntryKind::Title(FileKind::Cia) if elf_allowed => vec![Unpack, Info, Verify, Send, Elf],
        EntryKind::Title(FileKind::Cia) => vec![Unpack, Info, Verify, Send],
        EntryKind::Title(FileKind::Ncch) if elf_allowed => vec![Unpack, Info, Verify, Elf],
        EntryKind::Title(kind) if extractable(*kind) => vec![Unpack, Info, Verify],
        EntryKind::Title(_) => vec![Info, Verify],
        EntryKind::Project if elf_allowed => {
            vec![
                Build, Mod, Files, Text, Textures, Audio, Models, Archives, Elf, Info,
            ]
        }
        EntryKind::Project => vec![
            Build, Mod, Files, Text, Textures, Audio, Models, Archives, Info,
        ],
        EntryKind::Elf => vec![New],
        EntryKind::Code => vec![Decompress],
        _ => Vec::new(),
    }
}

/// The action a new selection of `kind` shows first.
pub fn default_action(kind: &EntryKind) -> Option<QuickAction> {
    quick_actions(kind, false).first().copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actions(kind: EntryKind) -> Vec<QuickAction> {
        quick_actions(&kind, false)
    }

    #[test]
    fn actions_follow_the_table() {
        use QuickAction::*;
        assert_eq!(
            quick_actions(&EntryKind::Title(FileKind::Cia), true),
            [Unpack, Info, Verify, Send, Elf]
        );
        // a DLC or data title has no code to export
        assert_eq!(
            actions(EntryKind::Title(FileKind::Cia)),
            [Unpack, Info, Verify, Send]
        );
        assert_eq!(
            quick_actions(&EntryKind::Title(FileKind::Ncch), true),
            [Unpack, Info, Verify, Elf]
        );
        assert_eq!(
            actions(EntryKind::Title(FileKind::Ncch)),
            [Unpack, Info, Verify]
        );
        assert!(actions(EntryKind::ExportedCode).is_empty());
        for kind in [
            FileKind::Ncsd,
            FileKind::ExeFs,
            FileKind::RomFs,
            FileKind::Ivfc,
            FileKind::Firm,
        ] {
            assert_eq!(
                actions(EntryKind::Title(kind)),
                [Unpack, Info, Verify],
                "{kind}"
            );
        }
        for kind in [
            FileKind::Tmd,
            FileKind::Ticket,
            FileKind::Certificate,
            FileKind::Crr,
            FileKind::Cro,
            FileKind::Smdh,
        ] {
            assert_eq!(actions(EntryKind::Title(kind)), [Info, Verify], "{kind}");
        }
        assert_eq!(
            quick_actions(&EntryKind::Project, true),
            [
                Build, Mod, Files, Text, Textures, Audio, Models, Archives, Elf, Info
            ]
        );
        assert_eq!(
            quick_actions(&EntryKind::Project, false),
            [
                Build, Mod, Files, Text, Textures, Audio, Models, Archives, Info
            ]
        );
        assert_eq!(actions(EntryKind::Elf), [New]);
        assert_eq!(actions(EntryKind::Code), [Decompress]);
        for kind in [
            EntryKind::Folder,
            EntryKind::Parent,
            EntryKind::Other,
            EntryKind::Pending,
        ] {
            assert!(actions(kind.clone()).is_empty(), "{kind:?}");
        }
    }

    #[test]
    fn defaults_per_kind() {
        use QuickAction::*;
        assert_eq!(
            default_action(&EntryKind::Title(FileKind::Cia)),
            Some(Unpack)
        );
        assert_eq!(default_action(&EntryKind::Title(FileKind::Tmd)), Some(Info));
        assert_eq!(default_action(&EntryKind::Project), Some(Build));
        assert_eq!(default_action(&EntryKind::Elf), Some(New));
        assert_eq!(default_action(&EntryKind::Code), Some(Decompress));
        assert_eq!(default_action(&EntryKind::Folder), None);
    }

    #[test]
    fn labels_and_letters() {
        use QuickAction::*;
        let all = [
            Unpack, Info, Verify, Send, Elf, Build, Mod, Files, Archives, New, Decompress,
        ];
        let labels: Vec<&str> = all.iter().map(|a| a.label()).collect();
        assert_eq!(
            labels,
            [
                "Unpack",
                "Info",
                "Verify",
                "Send to 3DS",
                "Code for Ghidra",
                "Build",
                "As a mod",
                "Files",
                "Archives",
                "New project",
                "Decompress"
            ]
        );
        let keys: String = all.iter().map(|a| a.key()).collect();
        assert_eq!(keys, "XIVTEBMFRNX");
        assert!(Info.runs_at_once() && Verify.runs_at_once() && !Build.runs_at_once());
    }
}
