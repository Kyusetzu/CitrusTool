//! Undo one changed project file through the tool that keeps its original.

use std::path::Path;

use super::other_original;

/// The tool that keeps the original of `file` (project-relative, as `FileNode` paths are), if any.
pub fn undo_owner(project: &Path, file: &str) -> Option<&'static str> {
    other_original(project, file, "")
}

/// Puts the original back through that tool's own restore; the line its CLI restore prints.
pub fn undo_change(project: &Path, file: &str) -> Result<String, String> {
    let owner = undo_owner(project, file)
        .ok_or_else(|| format!("{file} has no original to put back: it is as unpacked"))?;
    let line = match owner {
        "CitrusTool-Texture" => crate::texture_cmd::restore_texture(project, file),
        "CitrusTool-Model" => crate::model_cmd::restore_model(project, file),
        "CitrusTool-Audio" => crate::audio_cmd::restore_audio(project, file),
        "CitrusTool-Text" => crate::text_cmd::restore_text(project, file, None, None),
        _ => super::hex::restore(project, file).map(|restored| {
            let also = other_original(project, file, "the hex editor");
            super::restore_line(file, restored, also)
        }),
    };
    line.map_err(|e| format!("{e:#}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::front::testing_project::with_original;

    #[test]
    fn undo_owner_finds_the_tool() {
        for (tool, originals) in [
            ("CitrusTool-Texture", citrustool_texture::project::ORIGINALS),
            ("CitrusTool-Audio", citrustool_audio::project::ORIGINALS),
            ("CitrusTool-Text", citrustool_text::project::ORIGINALS),
            ("the hex editor", crate::front::hex::ORIGINALS),
        ] {
            let dir = with_original(originals, "0000/romfs/a.msbt");
            assert_eq!(undo_owner(dir.path(), "0000/romfs/a.msbt"), Some(tool));
        }
    }

    #[test]
    fn undo_puts_the_original_back() {
        for originals in [
            citrustool_texture::project::ORIGINALS,
            citrustool_audio::project::ORIGINALS,
            citrustool_text::project::ORIGINALS,
            crate::front::hex::ORIGINALS,
        ] {
            let dir = with_original(originals, "0000/romfs/a.msbt");
            let file = "0000/romfs/a.msbt";
            let line = undo_change(dir.path(), file).unwrap();
            assert!(line.contains("restored"), "{line}");
            assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), b"original");
            assert_eq!(undo_owner(dir.path(), file), None);
        }
    }

    #[test]
    fn a_file_without_original_has_no_owner() {
        let dir = with_original(crate::front::hex::ORIGINALS, "0000/romfs/a.msbt");
        assert_eq!(undo_owner(dir.path(), "0000/romfs/other.bin"), None);
    }

    #[test]
    fn undo_of_an_unchanged_file_is_an_error_not_a_panic() {
        let dir = with_original(crate::front::hex::ORIGINALS, "0000/romfs/a.msbt");
        assert!(undo_change(dir.path(), "0000/romfs/other.bin").is_err());
        assert!(undo_change(dir.path(), "../outside").is_err());
    }
}
