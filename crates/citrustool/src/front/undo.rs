//! Undo one changed project file through the tools that keep its original.

use std::path::Path;

use super::other_original;

/// Every tool that can keep an original, with the folder it keeps it in.
fn tools() -> [(&'static str, &'static str); 5] {
    [
        ("CitrusTool-Texture", citrustool_texture::project::ORIGINALS),
        ("CitrusTool-Model", citrustool_model::project::ORIGINALS),
        ("CitrusTool-Audio", citrustool_audio::project::ORIGINALS),
        ("CitrusTool-Text", citrustool_text::project::ORIGINALS),
        ("the hex editor", super::hex::ORIGINALS),
    ]
}

/// The tools that keep an original of `file`, the one whose original is the newest first.
fn owners(project: &Path, file: &str) -> Vec<&'static str> {
    let mut found: Vec<_> = tools()
        .into_iter()
        .filter_map(|(tool, originals)| {
            let meta = std::fs::metadata(project.join(originals).join(file)).ok()?;
            meta.is_file()
                .then(|| (tool, meta.modified().unwrap_or(std::time::UNIX_EPOCH)))
        })
        .collect();
    found.sort_by_key(|(_, modified)| std::cmp::Reverse(*modified));
    found.into_iter().map(|(tool, _)| tool).collect()
}

/// The tool that keeps the original of `file` (project-relative, as `FileNode` paths are), if any.
/// With several, the one whose original is the oldest: undo ends with its bytes.
pub fn undo_owner(project: &Path, file: &str) -> Option<&'static str> {
    owners(project, file).last().copied()
}

fn restore_through(project: &Path, file: &str, tool: &str) -> anyhow::Result<String> {
    match tool {
        "CitrusTool-Texture" => crate::texture_cmd::restore_texture(project, file),
        "CitrusTool-Model" => crate::model_cmd::restore_model(project, file),
        "CitrusTool-Audio" => crate::audio_cmd::restore_audio(project, file),
        "CitrusTool-Text" => crate::text_cmd::restore_text(project, file, None, None),
        _ => {
            let restored = super::hex::restore(project, file)?;
            let also = other_original(project, file, tool);
            Ok(super::restore_line(file, restored, also))
        }
    }
}

/// Puts the file back as unpacked: through every tool holding an original, the oldest original
/// last. The line is what the tools' restores print, naming the tools when there were several.
pub fn undo_change(project: &Path, file: &str) -> Result<String, String> {
    let owners = owners(project, file);
    if owners.is_empty() {
        return Err(format!(
            "{file} has no original to put back: it is as unpacked"
        ));
    }
    let mut lines = Vec::new();
    for (done, tool) in owners.iter().enumerate() {
        match restore_through(project, file, tool) {
            Ok(line) => lines.push(line),
            Err(e) if done == 0 => return Err(format!("{e:#}")),
            // the restores before this one have run: the file is at an earlier edit, not as unpacked
            Err(e) => {
                return Err(format!(
                    "{file} is partly restored: restored through {}, {tool} failed: {e:#}",
                    owners[..done].join(" and ")
                ));
            }
        }
    }
    if owners.len() == 1 {
        return Ok(lines.remove(0));
    }
    // each restore notes the other tools' originals still there: the summary says it better
    Ok(format!(
        "restored {file} as unpacked\nundone through {}\n",
        owners.join(" and ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    const MANIFEST: &str = "schema = 2\n\n[[content]]\nindex = 0\nfolder = \"0000\"\n";

    /// A project with `file` holding `changed` and an original of `original` under each of
    /// `originals` (oldest first: later ones are written later).
    fn project_with_originals(file: &str, originals: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("citrus.toml"), MANIFEST).unwrap();
        put(dir.path(), Path::new(file), b"changed");
        for (n, base) in originals.iter().enumerate() {
            put(
                &dir.path().join(base),
                Path::new(file),
                format!("original {n}").as_bytes(),
            );
            // distinct modification times, whatever the file system's resolution
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        dir
    }

    fn put(base: &Path, file: &Path, bytes: &[u8]) {
        let path: PathBuf = base.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn undo_texture_change_made_through_the_tool() {
        use citrustool_texture::project::{ORIGINALS, TextureProject};
        use citrustool_texture::testing::{cgfx_bytes, project_with};
        let file = "0000/romfs/a.bcres";
        let bytes = cgfx_bytes(
            &[("t", 8, 8, citrustool_texture::pica::Format::Rgb565, 1)],
            &[],
        );
        let dir = project_with(&[(file, bytes.clone())]);
        let p = TextureProject::open(dir.path()).unwrap();
        let (entry, mut image) = p.images(file).unwrap().remove(0);
        image.pixels.iter_mut().for_each(|px| *px = [255; 4]);
        p.replace(file, &[(entry, image)]).unwrap();
        assert_ne!(std::fs::read(dir.path().join(file)).unwrap(), bytes);
        assert!(dir.path().join(ORIGINALS).join(file).is_file());
        assert_eq!(undo_owner(dir.path(), file), Some("CitrusTool-Texture"));
        let line = undo_change(dir.path(), file).unwrap();
        assert_eq!(line, format!("restored {file} as unpacked\n"));
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), bytes);
        assert_eq!(undo_owner(dir.path(), file), None);
    }

    #[test]
    fn undo_audio_change_made_through_the_tool_drops_the_source() {
        use citrustool_audio::testing::{STREAM, sample_project, tone};
        use citrustool_audio::{project::SOURCES, wav};
        let dir = sample_project();
        let before = std::fs::read(dir.path().join(STREAM)).unwrap();
        let src = dir.path().join("new.wav");
        let ch = tone(32_000, 32_000, 330.0, 9000.0);
        std::fs::write(&src, wav::write(32_000, &[ch.clone(), ch], None)).unwrap();
        crate::audio_cmd::replace_item(
            dir.path(),
            STREAM,
            Some(&src),
            &crate::audio_cmd::EditFlags::default(),
        )
        .unwrap();
        assert_ne!(std::fs::read(dir.path().join(STREAM)).unwrap(), before);
        let source = dir.path().join(SOURCES).join(format!("{STREAM}.wav"));
        assert!(source.is_file(), "the import keeps its source");
        assert_eq!(undo_owner(dir.path(), STREAM), Some("CitrusTool-Audio"));
        undo_change(dir.path(), STREAM).unwrap();
        assert_eq!(std::fs::read(dir.path().join(STREAM)).unwrap(), before);
        assert!(!source.exists(), "the source goes with the change");
        assert_eq!(undo_owner(dir.path(), STREAM), None);
    }

    #[test]
    fn undo_text_change_made_through_the_tool() {
        use citrustool_text::testing::project_with;
        let file = "0000/romfs/face/E00_m.txt";
        let bytes = b"// \x96\xda\r\nA=1\r\n".to_vec();
        let dir = project_with(&[(file, bytes.clone())]);
        let p = crate::front::text::open(dir.path()).unwrap();
        let (text, ..) = p.plain(file).unwrap();
        assert!(p.save_plain(file, &text.replace("A=1", "A=7")).unwrap());
        assert_ne!(std::fs::read(dir.path().join(file)).unwrap(), bytes);
        assert_eq!(undo_owner(dir.path(), file), Some("CitrusTool-Text"));
        undo_change(dir.path(), file).unwrap();
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), bytes);
        assert_eq!(undo_owner(dir.path(), file), None);
    }

    #[test]
    fn undo_hex_change_made_through_the_tool() {
        let file = "0000/romfs/Param/a.bin";
        let dir = project_with_originals(file, &[]);
        std::fs::write(dir.path().join(file), [0u8, 1, 2, 3, 4]).unwrap();
        assert!(crate::front::hex::save(dir.path(), file, 1, &[9, 9]).unwrap());
        assert_eq!(undo_owner(dir.path(), file), Some("the hex editor"));
        let line = undo_change(dir.path(), file).unwrap();
        assert_eq!(line, format!("restored {file} as unpacked\n"));
        assert_eq!(
            std::fs::read(dir.path().join(file)).unwrap(),
            [0u8, 1, 2, 3, 4]
        );
        assert_eq!(undo_owner(dir.path(), file), None);
    }

    #[test]
    fn undo_model_goes_through_the_model_tool() {
        // a model restore only copies bytes back, so a plain file stands in for a model
        let file = "0000/romfs/m.bcres";
        let dir = project_with_originals(file, &[citrustool_model::project::ORIGINALS]);
        assert_eq!(undo_owner(dir.path(), file), Some("CitrusTool-Model"));
        undo_change(dir.path(), file).unwrap();
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), b"original 0");
        assert_eq!(undo_owner(dir.path(), file), None);
    }

    #[test]
    fn two_originals_end_at_the_oldest_one() {
        let file = "0000/romfs/m.bcres";
        // the hex editor kept its original first: that is the unpacked file
        let dir = project_with_originals(
            file,
            &[
                crate::front::hex::ORIGINALS,
                citrustool_texture::project::ORIGINALS,
            ],
        );
        let line = undo_change(dir.path(), file).unwrap();
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), b"original 0");
        assert_eq!(undo_owner(dir.path(), file), None);
        assert!(
            line.contains("CitrusTool-Texture") && line.contains("the hex editor"),
            "{line}"
        );
        // the other way round: the texture original is the oldest
        let dir = project_with_originals(
            file,
            &[
                citrustool_texture::project::ORIGINALS,
                crate::front::hex::ORIGINALS,
            ],
        );
        undo_change(dir.path(), file).unwrap();
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), b"original 0");
        assert_eq!(undo_owner(dir.path(), file), None);
    }

    #[test]
    fn equal_times_keep_the_list_order() {
        let file = "0000/romfs/m.bcres";
        let dir = project_with_originals(
            file,
            &[
                citrustool_texture::project::ORIGINALS,
                citrustool_audio::project::ORIGINALS,
            ],
        );
        let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        for base in [
            citrustool_texture::project::ORIGINALS,
            citrustool_audio::project::ORIGINALS,
        ] {
            let f = std::fs::File::options()
                .write(true)
                .open(dir.path().join(base).join(file))
                .unwrap();
            f.set_modified(time).unwrap();
        }
        // a tie: the tool listed last counts as the oldest
        assert_eq!(undo_owner(dir.path(), file), Some("CitrusTool-Audio"));
        let line = undo_change(dir.path(), file).unwrap();
        assert!(
            line.contains("CitrusTool-Texture and CitrusTool-Audio"),
            "{line}"
        );
        assert!(!line.contains("changed it too"), "{line}");
    }

    #[test]
    fn a_failure_halfway_says_what_was_restored_and_what_failed() {
        // the text tool kept the oldest original, but cannot restore a file it does not read:
        // the hex editor's restore runs first and succeeds, the text one fails
        let file = "0000/romfs/m.bin";
        let dir = project_with_originals(
            file,
            &[
                citrustool_text::project::ORIGINALS,
                crate::front::hex::ORIGINALS,
            ],
        );
        let err = undo_change(dir.path(), file).unwrap_err();
        assert!(err.contains("partly restored"), "{err}");
        assert!(err.contains("restored through the hex editor"), "{err}");
        assert!(err.contains("CitrusTool-Text failed"), "{err}");
    }

    #[test]
    fn a_file_without_original_has_no_owner() {
        let dir = project_with_originals("0000/romfs/a.bin", &[crate::front::hex::ORIGINALS]);
        assert_eq!(undo_owner(dir.path(), "0000/romfs/other.bin"), None);
    }

    #[test]
    fn archive_members_have_no_owner_deliberately() {
        // `front::files` lists only files of the project, never "archive::member" entries
        let dir =
            project_with_originals("0000/romfs/a.darc", &[citrustool_text::project::ORIGINALS]);
        assert_eq!(undo_owner(dir.path(), "0000/romfs/a.darc::x.msbt"), None);
        assert_eq!(
            undo_owner(dir.path(), "0000/romfs/a.darc"),
            Some("CitrusTool-Text")
        );
    }

    #[test]
    fn undo_of_an_unchanged_file_is_an_error_not_a_panic() {
        let dir = project_with_originals("0000/romfs/a.bin", &[crate::front::hex::ORIGINALS]);
        assert!(undo_change(dir.path(), "0000/romfs/other.bin").is_err());
        assert!(undo_change(dir.path(), "../outside").is_err());
    }
}
