//! Undo one changed project file through the tools that keep its original.

use std::path::Path;

use super::other_original;

/// Every tool that can keep an original, with the folder it keeps it in.
fn tools() -> [(&'static str, &'static str); 6] {
    [
        // a GARC changed through its members, by any tool: kept once for all of them
        (GARC_MEMBERS, citrustool_archive::members::ORIGINALS),
        ("CitrusTool-Texture", citrustool_texture::project::ORIGINALS),
        ("CitrusTool-Model", citrustool_model::project::ORIGINALS),
        ("CitrusTool-Audio", citrustool_audio::project::ORIGINALS),
        ("CitrusTool-Text", citrustool_text::project::ORIGINALS),
        ("the hex editor", super::hex::ORIGINALS),
    ]
}

/// The owner of an archive kept for changes of its members.
pub const GARC_MEMBERS: &str = "GARC members";

/// How the owner `owner` (a tool's name or [`GARC_MEMBERS`]) reads in a sentence, in lower case
/// where it is not a name: "archive editing".
pub fn display_name(owner: &str) -> &str {
    if owner == GARC_MEMBERS {
        "archive editing"
    } else {
        owner
    }
}

/// [`display_name`] starting a sentence.
pub fn display_start(owner: &str) -> String {
    let name = display_name(owner);
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Puts an archive changed through its members back whole, with the imported audio of its
/// members (through CitrusTool-Audio when the project opens there).
fn restore_archive(project: &Path, file: &str) -> anyhow::Result<bool> {
    if let Ok(audio) = citrustool_audio::project::AudioProject::open(project) {
        match audio.restore(file) {
            Err(citrustool_audio::AudioError::NotAudio(_)) => {}
            done => return Ok(done?),
        }
    }
    Ok(citrustool_archive::members::restore_archive(project, file)?)
}

/// Puts the container `file` of a project back whole, or the member an address names, and says what
/// that did.
pub fn restore_archive_said(project: &Path, file: &str) -> anyhow::Result<String> {
    if file.contains("::") {
        let beside = citrustool_model::project::goes_back_with(project, file);
        let restored = citrustool_archive::members::restore_with(project, file, &beside)?;
        return Ok(super::restore_line(project, file, restored, None));
    }
    let inside = std::path::Path::new(file).components().all(|c| {
        matches!(
            c,
            std::path::Component::Normal(_) | std::path::Component::CurDir
        )
    });
    if !inside || !project.join(file).is_file() {
        anyhow::bail!("{file} is no file of this project");
    }
    // one that lost its form still goes back: then there is an original of it
    if citrustool_archive::members::list(project, file).is_err() && owners(project, file).is_empty()
    {
        anyhow::bail!("{file} is no archive, and no tool has changed it");
    }
    restore_through(project, file, GARC_MEMBERS)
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

/// The other changed files that [`undo_change`] puts back with `file`: a sound archive and its
/// loose group files go back together.
pub fn goes_with(project: &Path, file: &str) -> Vec<String> {
    if !owners(project, file).contains(&"CitrusTool-Audio") {
        return Vec::new();
    }
    citrustool_audio::project::AudioProject::open(project)
        .map(|p| p.goes_with(file))
        .unwrap_or_default()
}

fn restore_through(project: &Path, file: &str, tool: &str) -> anyhow::Result<String> {
    match tool {
        "CitrusTool-Texture" => crate::texture_cmd::restore_texture(project, file),
        "CitrusTool-Model" => crate::model_cmd::restore_model(project, file),
        "CitrusTool-Audio" => crate::audio_cmd::restore_audio(project, file),
        "CitrusTool-Text" => crate::text_cmd::restore_text(project, file, None, None),
        GARC_MEMBERS => {
            let restored = restore_archive(project, file)?;
            let also = other_original(project, file, tool);
            Ok(super::restore_line(project, file, restored, also))
        }
        _ => super::hex::restore_said(project, file),
    }
}

/// Puts the file back as unpacked: through every tool holding an original, the oldest original
/// last. The line is what the tools' restores print, naming the tools when there were several.
pub fn undo_change(project: &Path, file: &str) -> Result<String, String> {
    let owners = owners(project, file);
    if owners.is_empty() && super::still_changed(project, file) {
        return Err(super::restore_line(project, file, false, None)
            .trim_end()
            .to_string());
    }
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
                    "{file} is partly restored: restored through {}, {} failed: {e:#}",
                    names(&owners[..done]),
                    display_name(tool)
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
        names(&owners)
    ))
}

/// The owners' names in a sentence, joined with "and".
fn names(owners: &[&str]) -> String {
    owners
        .iter()
        .map(|o| display_name(o))
        .collect::<Vec<_>>()
        .join(" and ")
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

    /// An old Tomodachi-style address (an LZ11-packed DARC, `_LZ.bin`): its kinds, its undo
    /// entry and its restore are as before members took DARCs over.
    #[test]
    fn a_packed_darc_member_edit_undoes_as_before() {
        use citrustool_text::lms::Token;
        let file = "0000/romfs/msg/talk_LZ.bin";
        let darc = citrustool_texture::testing::darc_bytes(&[
            (
                "message/a.msbt",
                citrustool_text::testing::msbt_bytes(&[("1", "Hello")]),
            ),
            (
                "message/b.msbt",
                citrustool_text::testing::msbt_bytes(&[("2", "World")]),
            ),
        ]);
        let packed = citrustool_texture::lz11::compress(&darc);
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("citrus.toml"), MANIFEST).unwrap();
        put(root, Path::new(file), &packed);
        let cancel = citrus_core::output::Cancel::default();
        let kinds = |root: &Path| {
            let (nodes, _) = crate::front::archives::expand(root, file, &cancel).unwrap();
            nodes
                .iter()
                .map(|n| (n.path.clone(), n.kind.as_ref().map(|k| k.format)))
                .collect::<Vec<_>>()
        };
        let before = kinds(root);
        assert_eq!(before.len(), 2, "{before:?}");
        assert!(
            crate::front::archives::fresh(root, file),
            "the kinds are cached"
        );
        // the edit, as the text view saves it
        let text = citrustool_text::project::TextProject::open(root, None).unwrap();
        let path = format!("{file}::message/a.msbt");
        let mut msg = text.load(&path).unwrap();
        msg.parts[0].messages[0].set_tokens(vec![Token::Text("Changed".into())]);
        text.save(&path, &msg).unwrap();
        // the undo entry: the whole file, kept by CitrusTool-Text where it always was
        assert_eq!(undo_owner(root, file), Some("CitrusTool-Text"));
        assert_eq!(
            std::fs::read(root.join(citrustool_text::project::ORIGINALS).join(file)).unwrap(),
            packed
        );
        assert!(
            !root
                .join(citrustool_archive::members::ORIGINALS)
                .join(file)
                .exists()
        );
        let line = undo_change(root, file).unwrap();
        assert!(line.contains(file), "{line}");
        assert_eq!(std::fs::read(root.join(file)).unwrap(), packed);
        assert_eq!(undo_owner(root, file), None);
        assert_eq!(kinds(root), before, "the same kinds");
        // and the member's own restore (the editor's "Restore original") after a second edit
        text.save(&path, &msg).unwrap();
        assert!(text.restore_file(&path).unwrap());
        assert_eq!(std::fs::read(root.join(file)).unwrap(), packed);
        assert_eq!(undo_owner(root, file), None);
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
        // the text tool kept the oldest original, but restores nothing outside a RomFS:
        // the texture tool's restore runs first and succeeds, the text one fails
        let file = "0000/exefs/icon.bin";
        let dir = project_with_originals(
            file,
            &[
                citrustool_text::project::ORIGINALS,
                citrustool_texture::project::ORIGINALS,
            ],
        );
        let err = undo_change(dir.path(), file).unwrap_err();
        assert!(err.contains("partly restored"), "{err}");
        assert!(err.contains("restored through CitrusTool-Texture"), "{err}");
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

    /// A GARC with a model in entry 0 and a pack with an image in entry 1, and its bytes.
    fn garc_of_two_tools() -> (tempfile::TempDir, &'static str, Vec<u8>) {
        use citrustool_archive::testing::{garc_bytes, pack_bytes};
        use citrustool_texture::pica::Format;
        let image = citrustool_texture::testing::clim_bytes(8, 8, Format::Rgba4);
        let pack = pack_bytes(b"PK", 0x80, &[b"other", &image]);
        let garc = garc_bytes(
            0x0400,
            4,
            &[
                vec![(0, citrustool_model::testing::cgfx_model(), 0)],
                vec![(0, citrustool_archive::lz11::compress(&pack), 0)],
            ],
        );
        let file = "0000/romfs/a/0/0/0";
        let dir = project_with_originals("0000/romfs/unused.bin", &[]);
        put(dir.path(), Path::new(file), &garc);
        (dir, file, garc)
    }

    fn change_both(dir: &Path, file: &str) -> (String, String) {
        use citrustool_model::project::ModelProject;
        use citrustool_texture::project::TextureProject;
        let (model, image) = (format!("{file}::0000"), format!("{file}::0001::1"));
        let t = TextureProject::open(dir).unwrap();
        let (entry, mut white) = t.images(&image).unwrap().remove(0);
        white.pixels.iter_mut().for_each(|px| *px = [255; 4]);
        t.replace(&image, &[(entry, white)]).unwrap();
        let mut changed = citrustool_model::testing::cgfx_model();
        changed.extend([0xAB; 8]);
        ModelProject::open(dir)
            .unwrap()
            .save(&model, &changed)
            .unwrap();
        (model, image)
    }

    #[test]
    fn two_tools_on_one_archive_keep_one_original_and_restore_in_either_order() {
        use citrustool_model::project::ModelProject;
        use citrustool_texture::project::TextureProject;
        for texture_first in [true, false] {
            let (dir, file, garc) = garc_of_two_tools();
            let (model, image) = change_both(dir.path(), file);
            let kept = dir
                .path()
                .join(citrustool_archive::members::ORIGINALS)
                .join(file);
            assert_eq!(std::fs::read(&kept).unwrap(), garc, "one pristine copy");
            for tool in ["texture", "model"] {
                assert!(
                    !dir.path()
                        .join(format!(".citrus/{tool}/original"))
                        .join(file)
                        .exists()
                );
            }
            let t = TextureProject::open(dir.path()).unwrap();
            let m = ModelProject::open(dir.path()).unwrap();
            if texture_first {
                assert!(t.restore(&image).unwrap());
                assert!(m.restore(&model).unwrap());
            } else {
                assert!(m.restore(&model).unwrap());
                assert!(t.restore(&image).unwrap());
            }
            assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), garc);
            assert!(!kept.exists(), "no copy left");
        }
    }

    #[test]
    fn archive_editing_is_named_as_one() {
        assert_eq!(display_name(GARC_MEMBERS), "archive editing");
        assert_eq!(display_name("the hex editor"), "the hex editor");
        let line = crate::front::restore_line(Path::new("x"), "f", true, Some(GARC_MEMBERS));
        assert!(
            line.contains("Archive editing changed it too and keeps its own original"),
            "{line}"
        );
        assert!(line.contains("as archive editing first found it"), "{line}");
        assert!(!line.contains(GARC_MEMBERS), "{line}");
    }

    #[test]
    fn a_tool_putting_the_archive_back_whole_names_no_other_original() {
        let (dir, file, garc) = garc_of_two_tools();
        change_both(dir.path(), file);
        let line = crate::texture_cmd::restore_texture(dir.path(), file).unwrap();
        assert_eq!(line, format!("restored {file} as unpacked\n"));
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), garc);
    }

    #[test]
    fn undo_of_an_archive_changed_through_members_ends_as_unpacked() {
        let (dir, file, garc) = garc_of_two_tools();
        change_both(dir.path(), file);
        assert_eq!(undo_owner(dir.path(), file), Some("GARC members"));
        undo_change(dir.path(), file).unwrap();
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), garc);
        assert_eq!(undo_owner(dir.path(), file), None);
    }
}
