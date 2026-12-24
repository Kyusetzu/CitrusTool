use super::*;
use crate::lms::Token;
use crate::testing::{bcfnt_bytes, msbt_bytes, project_with, umsbt_bytes};

const ACNL: Option<u64> = Some(0x0004_0000_0019_8F00);
const TALK: &str = "0000/romfs/Script/Talk/NPC_Test.umsbt";

fn talk() -> Vec<u8> {
    umsbt_bytes(&[
        msbt_bytes(&[("001", "Hello"), ("002", "Bye")]),
        msbt_bytes(&[("001", "Hola"), ("002", "Adios")]),
    ])
}

fn project() -> (tempfile::TempDir, TextProject) {
    let dir = project_with(&[
        (TALK, talk()),
        ("0000/romfs/Script/Flow/NPC_Test.msbf", b"MsgFlwBn".to_vec()),
        (
            "0000/romfs/Font/Garden_msg_size16.bcfnt",
            bcfnt_bytes(&[('?', 7), ('a', 10)]),
        ),
        ("0000/romfs/Model/a.bcres", vec![1, 2, 3]),
        ("0000/exefs/code.bin", vec![0; 4]),
    ]);
    let project = TextProject::open(dir.path(), ACNL).unwrap();
    (dir, project)
}

fn edited(project: &TextProject, part: usize, index: usize, text: &str) -> TextFile {
    let mut file = project.load(TALK).unwrap();
    file.parts[part].messages[index].set_tokens(vec![Token::Text(text.into())]);
    file
}

#[test]
fn files_lists_text_files_with_their_class() {
    let (_dir, project) = project();
    let files = project.files();
    let listed: Vec<(&str, Option<&str>)> = files
        .iter()
        .map(|f| (f.romfs.as_str(), f.class.as_ref().map(|c| c.label.as_str())))
        .collect();
    assert_eq!(
        listed,
        vec![
            ("Font/Garden_msg_size16.bcfnt", Some("Font")),
            ("Script/Flow/NPC_Test.msbf", Some("Conversation flow")),
            ("Script/Talk/NPC_Test.umsbt", Some("Dialogue")),
        ]
    );
    assert_eq!(files[2].path, TALK);
    assert!(files[2].editable() && !files[1].editable());
    assert!(!files[2].changed);
    assert_eq!(files[2].size, talk().len() as u64);
    assert!(project.font(project.class_of(TALK).unwrap()).is_some());
}

#[test]
fn save_keeps_the_first_original() {
    let (dir, project) = project();
    let report = project
        .save(TALK, &edited(&project, 0, 0, "Hello there"))
        .unwrap();
    assert_eq!(report.changed, 1);
    project
        .save(TALK, &edited(&project, 0, 1, "See you"))
        .unwrap();
    let original = std::fs::read(dir.path().join(ORIGINALS).join(TALK)).unwrap();
    assert_eq!(original, talk(), "the backup is the file as unpacked");
    let now = project.load(TALK).unwrap();
    assert_eq!(now.parts[0].messages[0].plain_text(), "Hello there");
    assert_eq!(now.parts[0].messages[1].plain_text(), "See you");
    assert_eq!(now.parts[1].messages[0].plain_text(), "Hola");
    assert!(
        project
            .files()
            .iter()
            .find(|f| f.path == TALK)
            .unwrap()
            .changed
    );
    let report = project.report(TALK, &now).unwrap();
    assert_eq!(report.changed, 2);
    assert_eq!(report.original_size, talk().len() as u64);
    assert!(project.original(TALK).unwrap().is_some());
}

#[test]
fn restore_file_puts_the_original_back_and_drops_the_backup() {
    let (dir, project) = project();
    project
        .save(TALK, &edited(&project, 0, 0, "Changed"))
        .unwrap();
    assert!(project.restore_file(TALK).unwrap());
    assert_eq!(std::fs::read(dir.path().join(TALK)).unwrap(), talk());
    assert!(!dir.path().join(ORIGINALS).join(TALK).exists());
    assert!(project.original(TALK).unwrap().is_none());
}

#[test]
fn an_original_another_tool_kept_counts_for_text() {
    let (dir, project) = project();
    // the hex editor changed the file first and kept its original
    let hex = dir.path().join(".citrus/hex/original").join(TALK);
    std::fs::create_dir_all(hex.parent().unwrap()).unwrap();
    std::fs::write(&hex, talk()).unwrap();
    project
        .save(TALK, &edited(&project, 0, 0, "Changed"))
        .unwrap();
    assert!(!dir.path().join(ORIGINALS).join(TALK).exists(), "kept once");
    let listed = project.files();
    assert!(listed.iter().find(|f| f.path == TALK).unwrap().changed);
    let original = project.original(TALK).unwrap().unwrap();
    assert_eq!(original.parts[0].messages[0].plain_text(), "Hello");
    project.restore_message(TALK, 0, 0).unwrap();
    assert_eq!(
        project.load(TALK).unwrap().parts[0].messages[0].plain_text(),
        "Hello"
    );
    assert!(project.restore_file(TALK).unwrap());
    assert_eq!(std::fs::read(dir.path().join(TALK)).unwrap(), talk());
    assert!(!hex.exists(), "the one original went back");
}

#[test]
fn a_chain_of_packed_text_streams_is_not_saved_as_text() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("citrus.toml"),
        "[[content]]\nfolder = \"0000\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("0000/romfs/msg")).unwrap();
    let file = "0000/romfs/msg/a.dat";
    let one = citrustool_texture::lz11::compress(&msbt_bytes(&[("001", "Hello")]));
    let mut chain = one.clone();
    chain.resize(chain.len().div_ceil(4) * 4, 0);
    chain.extend(&one);
    std::fs::write(dir.path().join(file), &chain).unwrap();
    let p = TextProject::open(dir.path(), None).unwrap();
    // a save would pack the first stream alone and drop the second
    assert!(p.load(file).is_err());
    let mut text = TextFile::parse(&msbt_bytes(&[("001", "Hello")]), false).unwrap();
    text.parts[0].messages[0].set_tokens(vec![Token::Text("Bye".into())]);
    assert!(p.save(file, &text).is_err());
    assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), chain);
}

#[test]
fn a_blz_packed_text_file_loads_and_saves_as_blz() {
    use citrustool_archive::{blz, wrap};
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("citrus.toml"),
        "[[content]]\nfolder = \"0000\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("0000/romfs/msg")).unwrap();
    let file = "0000/romfs/msg/a.msbt";
    let plain = msbt_bytes(&[
        ("001", "Hello hello hello hello"),
        ("002", "Hello hello again"),
    ]);
    let packed = blz::compress(&plain).unwrap();
    assert!(
        packed.starts_with(b"MsgStdBn"),
        "the test needs the magic to show"
    );
    assert!(packed_text(&packed));
    std::fs::write(dir.path().join(file), &packed).unwrap();
    let p = TextProject::open(dir.path(), None).unwrap();
    let mut text = p.load(file).unwrap();
    assert_eq!(
        text.parts[0].messages[0].plain_text(),
        "Hello hello hello hello"
    );
    text.parts[0].messages[0].set_tokens(vec![Token::Text("Bye bye bye bye bye".into())]);
    p.save(file, &text).unwrap();
    let now = std::fs::read(dir.path().join(file)).unwrap();
    assert_eq!(wrap::detect(&now), Some(wrap::Wrap::Blz), "still BLZ");
    assert_eq!(
        p.load(file).unwrap().parts[0].messages[0].plain_text(),
        "Bye bye bye bye bye"
    );
}

/// A packed file goes back packed, also when it is no text any more.
#[test]
fn a_packed_file_goes_back_as_it_was_stored() {
    use citrustool_archive::{blz, lz11};
    let plain = msbt_bytes(&[
        ("001", "Hello hello hello hello"),
        ("002", "Hello hello again"),
    ]);
    for packed in [lz11::compress(&plain), blz::compress(&plain).unwrap()] {
        for broken in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let toml = "[[content]]\nfolder = \"0000\"\n";
            std::fs::write(dir.path().join("citrus.toml"), toml).unwrap();
            std::fs::create_dir_all(dir.path().join("0000/romfs/msg")).unwrap();
            let file = "0000/romfs/msg/a.dat";
            std::fs::write(dir.path().join(file), &packed).unwrap();
            let p = TextProject::open(dir.path(), None).unwrap();
            let mut text = p.load(file).unwrap();
            text.parts[0].messages[0].set_tokens(vec![Token::Text("Bye".into())]);
            p.save(file, &text).unwrap();
            if broken {
                std::fs::write(dir.path().join(file), b"broken").unwrap();
            }
            assert!(p.restore_file(file).unwrap());
            assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), packed);
            assert!(!p.restore_file(file).unwrap(), "nothing is left to restore");
        }
    }
}

#[test]
fn restore_message_takes_one_message_from_the_original() {
    let (_dir, project) = project();
    let mut file = edited(&project, 0, 0, "One");
    file.parts[1].messages[1].set_tokens(vec![Token::Text("Two".into())]);
    project.save(TALK, &file).unwrap();
    let report = project.restore_message(TALK, 1, 1).unwrap();
    assert_eq!(report.changed, 1);
    let now = project.load(TALK).unwrap();
    assert_eq!(now.parts[1].messages[1].plain_text(), "Adios");
    assert_eq!(now.parts[0].messages[0].plain_text(), "One");
}

#[test]
fn restore_without_a_backup_is_a_noop() {
    let (dir, project) = project();
    assert!(!project.restore_file(TALK).unwrap());
    assert_eq!(std::fs::read(dir.path().join(TALK)).unwrap(), talk());
    assert!(matches!(
        project.restore_message(TALK, 0, 0),
        Err(TextError::NoOriginal(_))
    ));
}

#[test]
fn growth_and_heap_warnings() {
    let (_dir, project) = project();
    let report = project
        .save(TALK, &edited(&project, 0, 0, &"x".repeat(200)))
        .unwrap();
    assert_eq!(report.part_sizes.len(), 2);
    assert!(report.part_sizes[0].0 > report.part_sizes[0].1);
    assert_eq!(report.part_sizes[1].0, report.part_sizes[1].1);
    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
    assert!(
        report.warnings[0].starts_with("English is "),
        "{:?}",
        report.warnings
    );
    let huge = project
        .report(TALK, &edited(&project, 1, 0, &"y".repeat(230_000)))
        .unwrap();
    assert!(
        huge.warnings
            .iter()
            .any(|w| w.contains("text memory (440320 bytes)")),
        "{:?}",
        huge.warnings
    );
}

#[test]
fn paths_outside_the_project_are_refused() {
    let (_dir, project) = project();
    for path in [
        "../x.msbt",
        "/etc/passwd",
        "0000/romfs/../../citrus.toml",
        "0000/exefs/code.bin",
        "0000/romfs/Model/a.bcres",
        "0000/romfs/Script/Flow/NPC_Test.msbf",
    ] {
        assert!(
            matches!(project.load(path), Err(TextError::NotText(_))),
            "{path}"
        );
    }
}

#[test]
fn latin1_files_refuse_characters_they_cannot_store() {
    let mut latin = crate::testing::msbt_raw(None, &[b"abc\0".to_vec()], &[]);
    latin[0x0C] = 0;
    let mut latin_body = latin.clone();
    // make it Latin-1, not UTF-8
    let at = latin_body.windows(3).position(|w| w == b"abc").unwrap();
    latin_body[at] = 0xFC;
    let path = "0000/romfs/Script/Str/STR_X_ASR.umsbt";
    let dir = project_with(&[(path, umsbt_bytes(&[latin_body]))]);
    let project = TextProject::open(dir.path(), ACNL).unwrap();
    let mut file = project.load(path).unwrap();
    file.parts[0].messages[0].set_tokens(vec![Token::Text("€".into())]);
    assert!(matches!(
        project.save(path, &file),
        Err(TextError::Encoding { index: 0, .. })
    ));
}

#[test]
fn a_folder_without_a_manifest_is_no_project() {
    let dir = tempfile::tempdir().unwrap();
    assert!(matches!(
        TextProject::open(dir.path(), None),
        Err(TextError::Project(_))
    ));
}

#[test]
fn an_unlisted_title_is_recognised_by_its_marker_file() {
    let dir = project_with(&[
        (TALK, talk()),
        ("0000/romfs/Script/CTR_GardenPlus.msbp", vec![0]),
    ]);
    let project = TextProject::open(dir.path(), Some(0x0004_0000_0019_8E00)).unwrap();
    assert_eq!(project.class_of(TALK).unwrap().label, "Dialogue");
    let dir = project_with(&[(TALK, talk())]);
    let project = TextProject::open(dir.path(), None).unwrap();
    assert_eq!(project.class_of(TALK).unwrap().label, "Messages");
}

#[test]
fn find_takes_paths_and_unique_names() {
    let (_dir, project) = project();
    assert_eq!(project.find(TALK).unwrap(), TALK);
    assert_eq!(project.find("Script/Talk/NPC_Test.umsbt").unwrap(), TALK);
    assert_eq!(project.find("NPC_Test.umsbt").unwrap(), TALK);
    assert!(project.find("Nope.umsbt").is_err());
}

#[cfg(unix)]
#[test]
fn a_linked_folder_inside_romfs_is_refused() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(outside.path().join("Talk")).unwrap();
    std::fs::write(outside.path().join("Talk/X.umsbt"), talk()).unwrap();
    let dir = project_with(&[("0000/romfs/Font/a.bcfnt", vec![0])]);
    std::os::unix::fs::symlink(outside.path(), dir.path().join("0000/romfs/Script")).unwrap();
    let project = TextProject::open(dir.path(), ACNL).unwrap();
    let path = "0000/romfs/Script/Talk/X.umsbt";
    assert!(matches!(project.load(path), Err(TextError::NotText(_))));
    let file = TextFile::parse(&talk(), true).unwrap();
    assert!(project.save(path, &file).is_err());
    assert_eq!(
        std::fs::read(outside.path().join("Talk/X.umsbt")).unwrap(),
        talk()
    );
}

#[test]
fn a_file_without_parts_cannot_be_opened() {
    let dir = project_with(&[(TALK, vec![0u8; 16])]);
    let project = TextProject::open(dir.path(), ACNL).unwrap();
    assert!(project.load(TALK).is_err());
}

#[test]
fn colours_come_from_the_project_msbp() {
    let msbp = crate::testing::msbp_bytes(&[("Red", [255, 0, 0, 255])], true);
    let dir = project_with(&[
        (TALK, talk()),
        ("0000/romfs/Script/CTR_GardenPlus.msbp", msbp),
    ]);
    let project = TextProject::open(dir.path(), ACNL).unwrap();
    let colors = project.colors();
    assert_eq!(colors[0].name.as_deref(), Some("Red"));
    let (_dir, without) = self::project();
    assert!(without.colors().is_empty());
}

#[test]
fn the_catalogue_comes_from_the_project_msbp() {
    use crate::testing::{MsbpSpec, msbp_catalogue_bytes};
    let msbp = msbp_catalogue_bytes(&MsbpSpec {
        colors: &[("Red", [255, 0, 0, 255])],
        groups: &[("System", &[("Ruby", &[])])],
        ..MsbpSpec::default()
    });
    let dir = project_with(&[
        (TALK, talk()),
        ("0000/romfs/Script/CTR_GardenPlus.msbp", msbp),
    ]);
    let project = TextProject::open(dir.path(), ACNL).unwrap();
    let catalogue = project.catalogue().unwrap();
    assert_eq!(catalogue.groups[0].tags[0].name, "Ruby");
    assert_eq!(catalogue.colors, project.colors());
    let (_dir, without) = self::project();
    assert!(without.catalogue().is_none());
}

mod in_archives {
    use super::super::*;
    use crate::lms::Token;
    use crate::testing::{msbt_bytes, project_with};
    use citrustool_texture::{lz11, testing::darc_bytes};

    const PACKED: &str = "0000/romfs/layout/menu_LZ.bin.en";

    fn archive() -> Vec<u8> {
        darc_bytes(&[
            ("message/a.msbt", msbt_bytes(&[("one", "Hello")])),
            ("message/b.msbt", msbt_bytes(&[("two", "World")])),
            ("timg/c.bclim", vec![3; 64]),
        ])
    }

    fn fixture() -> tempfile::TempDir {
        project_with(&[
            (PACKED, lz11::compress(&archive())),
            ("0000/romfs/layout/plain.arc", archive()),
            (
                "0000/romfs/model/nothing_LZ.bin",
                lz11::compress(&[9u8; 300]),
            ),
        ])
    }

    fn member(name: &str) -> String {
        format!("{PACKED}::message/{name}.msbt")
    }

    #[test]
    fn messages_in_archives_are_listed_and_read() {
        let dir = fixture();
        let p = TextProject::open(dir.path(), None).unwrap();
        let paths: Vec<String> = p.files().into_iter().map(|f| f.path).collect();
        assert!(paths.contains(&member("a")), "{paths:?}");
        assert!(
            paths
                .iter()
                .any(|f| f == "0000/romfs/layout/plain.arc::message/b.msbt")
        );
        assert_eq!(paths.len(), 4, "the image and the rest stay out: {paths:?}");
        let file = p.load(&member("b")).unwrap();
        assert_eq!(file.parts[0].messages[0].plain_text(), "World");
        assert_eq!(
            p.find("layout/menu_LZ.bin.en::message/a.msbt").unwrap(),
            member("a")
        );
    }

    #[test]
    fn a_longer_message_goes_in_and_the_rest_of_the_archive_stays() {
        let dir = fixture();
        let p = TextProject::open(dir.path(), None).unwrap();
        let before = std::fs::read(dir.path().join(PACKED)).unwrap();
        let path = member("a");
        let mut file = p.load(&path).unwrap();
        file.parts[0].messages[0].set_tokens(vec![crate::lms::Token::Text("Long ".repeat(200))]);
        p.save(&path, &file).unwrap();
        let raw = std::fs::read(dir.path().join(PACKED)).unwrap();
        assert_eq!(raw[0], 0x11, "still packed");
        let again = TextProject::open(dir.path(), None).unwrap();
        let read = again.load(&path).unwrap();
        assert!(
            read.parts[0].messages[0]
                .plain_text()
                .starts_with("Long Long")
        );
        assert_eq!(
            again.load(&member("b")).unwrap().parts[0].messages[0].plain_text(),
            "World"
        );
        let unpacked = lz11::decompress(&raw).unwrap();
        let image = citrustool_texture::darc::files(&unpacked)
            .unwrap()
            .into_iter()
            .find(|f| f.path.ends_with("c.bclim"))
            .unwrap();
        assert_eq!(&unpacked[image.offset..image.offset + 64], &[3u8; 64][..]);
        let entry = |p: &TextProject, name: String| {
            p.files()
                .into_iter()
                .find(|f| f.path == name)
                .unwrap()
                .changed
        };
        assert!(entry(&again, path.clone()));
        assert!(
            !entry(&again, member("b")),
            "only the one saved counts as changed"
        );
        // back again: the whole file, when nothing else is changed
        assert!(again.restore_file(&path).unwrap());
        assert_eq!(std::fs::read(dir.path().join(PACKED)).unwrap(), before);
        assert!(!entry(&again, path));
    }

    #[test]
    fn restoring_one_message_file_keeps_the_others_changes() {
        let dir = fixture();
        let p = TextProject::open(dir.path(), None).unwrap();
        for name in ["a", "b"] {
            let mut file = p.load(&member(name)).unwrap();
            file.parts[0].messages[0].set_tokens(vec![crate::lms::Token::Text("Changed".into())]);
            p.save(&member(name), &file).unwrap();
        }
        assert!(p.restore_file(&member("a")).unwrap());
        assert_eq!(
            p.load(&member("a")).unwrap().parts[0].messages[0].plain_text(),
            "Hello"
        );
        assert_eq!(
            p.load(&member("b")).unwrap().parts[0].messages[0].plain_text(),
            "Changed"
        );
        assert!(p.restore_file(&member("b")).unwrap());
        assert!(
            !dir.path().join(ORIGINALS).join(PACKED).exists(),
            "nothing left to go back to"
        );
    }

    #[test]
    fn a_name_that_leaves_the_archive_or_the_project_is_refused() {
        let dir = fixture();
        let p = TextProject::open(dir.path(), None).unwrap();
        assert!(p.load(&format!("{PACKED}::message/none.msbt")).is_err());
        assert!(p.load("0000/romfs/../../x.arc::a.msbt").is_err());
        assert!(p.load("0000/romfs/layout/plain.arc::timg/c.bclim").is_err());
    }

    #[test]
    fn a_listing_unpacks_a_changed_archive_once_per_side() {
        let dir = fixture();
        let p = TextProject::open(dir.path(), None).unwrap();
        let mut file = p.load(&member("a")).unwrap();
        file.parts[0].messages[0].set_tokens(vec![Token::Text("Changed".into())]);
        p.save(&member("a"), &file).unwrap();
        // opened anew: nothing is kept unpacked yet
        let p = TextProject::open(dir.path(), None).unwrap();
        let files = p.files();
        assert_eq!(p.unpack_count(), 2, "the original and the file");
        let changed: Vec<&str> = files
            .iter()
            .filter(|f| f.changed)
            .map(|f| f.path.as_str())
            .collect();
        assert_eq!(changed, [member("a").as_str()]);
    }

    #[test]
    fn going_between_a_file_and_its_original_keeps_both_unpacked() {
        let dir = fixture();
        let p = TextProject::open(dir.path(), None).unwrap();
        let mut file = p.load(&member("a")).unwrap();
        file.parts[0].messages[0].set_tokens(vec![Token::Text("Changed".into())]);
        p.save(&member("a"), &file).unwrap();
        p.load(&member("a")).unwrap();
        p.original(&member("a")).unwrap();
        let before = p.unpack_count();
        for _ in 0..5 {
            p.load(&member("b")).unwrap();
            p.original(&member("b")).unwrap();
        }
        assert_eq!(p.unpack_count(), before);
    }

    #[test]
    fn a_packed_archive_that_would_unpack_too_large_is_refused() {
        // zeros pack small; what counts is what a reader has to unpack
        let big = darc_bytes(&[
            ("message/a.msbt", msbt_bytes(&[("one", "Hello")])),
            ("pad.bin", vec![0; (64 << 20) - 0x400]),
        ]);
        let dir = project_with(&[(PACKED, lz11::compress(&big))]);
        let p = TextProject::open(dir.path(), None).unwrap();
        let mut file = p.load(&member("a")).unwrap();
        let long = "x".repeat(0x2000);
        file.parts[0].messages[0].set_tokens(vec![Token::Text(long)]);
        assert!(p.save(&member("a"), &file).is_err());
        assert_eq!(
            p.load(&member("a")).unwrap().parts[0].messages[0].plain_text(),
            "Hello"
        );
    }

    #[test]
    fn a_damaged_archive_goes_back_to_its_original() {
        let dir = fixture();
        let p = TextProject::open(dir.path(), None).unwrap();
        let before = std::fs::read(dir.path().join(PACKED)).unwrap();
        let mut file = p.load(&member("a")).unwrap();
        file.parts[0].messages[0].set_tokens(vec![Token::Text("Changed".into())]);
        p.save(&member("a"), &file).unwrap();
        std::fs::write(dir.path().join(PACKED), b"garbage").unwrap();
        assert!(p.restore_file(&member("a")).unwrap());
        assert_eq!(std::fs::read(dir.path().join(PACKED)).unwrap(), before);
        assert!(!dir.path().join(ORIGINALS).join(PACKED).exists());
    }

    #[test]
    fn a_file_at_an_archives_root_is_found_by_its_name() {
        let dir = project_with(&[(
            "0000/romfs/a.arc",
            darc_bytes(&[("rootonly.msbt", msbt_bytes(&[("one", "Hello")]))]),
        )]);
        let p = TextProject::open(dir.path(), None).unwrap();
        assert_eq!(
            p.find("rootonly.msbt").unwrap(),
            "0000/romfs/a.arc::rootonly.msbt"
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_file_named_like_an_archive_path_is_not_listed() {
        // it could not be told from a file inside an archive
        let dir = project_with(&[("0000/romfs/x::y.msbt", msbt_bytes(&[("one", "Hello")]))]);
        let p = TextProject::open(dir.path(), None).unwrap();
        assert!(p.files().is_empty());
    }

    #[test]
    fn colours_come_from_a_loose_file_first_and_do_not_wait_for_archives() {
        use crate::testing::msbp_bytes;
        let loose = msbp_bytes(&[("loose", [1, 2, 3, 4])], true);
        let packed = msbp_bytes(&[("packed", [5, 6, 7, 8])], true);
        let dir = project_with(&[
            (
                "0000/romfs/a.arc",
                darc_bytes(&[("p.msbp", packed.clone())]),
            ),
            ("0000/romfs/z.msbp", loose),
        ]);
        let p = TextProject::open(dir.path(), None).unwrap();
        p.files();
        assert_eq!(p.colors()[0].name.as_deref(), Some("loose"));
        let only = project_with(&[("0000/romfs/a.arc", darc_bytes(&[("p.msbp", packed)]))]);
        let p = TextProject::open(only.path(), None).unwrap();
        assert!(p.colors().is_empty(), "the search has not run");
        assert!(!p.index_ready(), "and asking for colours does not run it");
        p.files();
        assert_eq!(p.colors()[0].name.as_deref(), Some("packed"));
    }
}

#[test]
fn a_flow_is_read_saved_and_restored_loose_and_in_an_archive() {
    use crate::flow::{self, FlowEdit};
    let bytes = crate::testing::flow_bytes(
        &[
            ([4, 0xFF], [0, 0], 1, [0, 0, 0]),
            ([3, 0], [0, 0], flow::NOWHERE, [0, 0, 0]),
        ],
        &[],
        &[("start", 0)],
    );
    let archive = citrustool_texture::testing::darc_bytes(&[("a.msbf", bytes.clone())]);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("citrus.toml"),
        "[[content]]\nfolder = \"0000\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("0000/romfs/Script/Flow")).unwrap();
    std::fs::write(dir.path().join("0000/romfs/Script/Flow/a.msbf"), &bytes).unwrap();
    std::fs::write(dir.path().join("0000/romfs/Script/b.arc"), &archive).unwrap();
    let p = TextProject::open(dir.path(), None).unwrap();
    for (path, file) in [
        (
            "0000/romfs/Script/Flow/a.msbf",
            "0000/romfs/Script/Flow/a.msbf",
        ),
        ("0000/romfs/Script/b.arc::a.msbf", "0000/romfs/Script/b.arc"),
    ] {
        let before = std::fs::read(dir.path().join(file)).unwrap();
        let (old, f) = p.flow(path).unwrap();
        assert_eq!(f.nodes.len(), 2);
        assert!(!p.save_flow(path, &old).unwrap(), "the same bytes");
        let new = flow::apply(
            &old,
            &[FlowEdit::Next {
                node: 0,
                target: flow::NOWHERE,
            }],
        )
        .unwrap();
        assert!(p.save_flow(path, &new).unwrap());
        assert_eq!(p.flow(path).unwrap().1.nodes[0].next, flow::NOWHERE);
        assert!(p.save_flow(path, b"junk").is_err());
        assert!(p.restore_file(path).unwrap());
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), before);
    }
}

#[test]
fn plain_files_are_found_read_saved_and_restored() {
    let sjis = encoding_rs::SHIFT_JIS
        .encode("// \u{76ee}\r\nA=1\r\n")
        .0
        .into_owned();
    let xml = b"<?xml version=\"1.0\"?><a/>".to_vec();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("citrus.toml"),
        "[[content]]\nfolder = \"0000\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("0000/romfs/face")).unwrap();
    std::fs::write(dir.path().join("0000/romfs/face/E00_m.txt"), &sjis).unwrap();
    std::fs::write(
        dir.path().join("0000/romfs/face/header_LZ.bin"),
        citrustool_texture::lz11::compress(&xml),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("0000/romfs/face/other_LZ.bin"),
        citrustool_texture::lz11::compress(b"CGFX...."),
    )
    .unwrap();
    let p = TextProject::open(dir.path(), None).unwrap();
    assert_eq!(
        p.plain_files(),
        ["0000/romfs/face/E00_m.txt", "0000/romfs/face/header_LZ.bin"]
    );
    let txt = "0000/romfs/face/E00_m.txt";
    let (text, encoding, packed) = p.plain(txt).unwrap();
    assert_eq!(
        (encoding, packed),
        (crate::plain::Encoding::ShiftJis, false)
    );
    assert!(text.contains("\r\n"), "line ends stay");
    assert!(!p.save_plain(txt, &text).unwrap());
    assert!(p.is_plain(txt) && !p.is_plain("0000/romfs/none.txt") && !p.is_plain("../x.txt"));
    assert!(p.save_plain(txt, &text.replace("A=1", "A=2")).unwrap());
    assert!(p.plain(txt).unwrap().0.contains("A=2"));
    assert!(p.save_plain(txt, "\u{1F600}").is_err());
    assert!(p.restore_file(txt).unwrap());
    assert_eq!(std::fs::read(dir.path().join(txt)).unwrap(), sjis);
    let packed_path = "0000/romfs/face/header_LZ.bin";
    let (text, _, packed) = p.plain(packed_path).unwrap();
    assert!(packed);
    assert!(
        p.save_plain(packed_path, &text.replace("<a/>", "<b/>"))
            .unwrap()
    );
    let raw = std::fs::read(dir.path().join(packed_path)).unwrap();
    assert_eq!(raw[0], 0x11, "packed again");
    assert!(p.plain(packed_path).unwrap().0.contains("<b/>"));
    assert!(matches!(p.load(txt), Err(TextError::NotText(_))));
}

#[test]
fn a_rule_set_inside_a_packed_archive_is_plain_text() {
    let archive =
        citrustool_texture::testing::darc_bytes(&[("rules.rst", b"[header]\nx=1\n".to_vec())]);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("citrus.toml"),
        "[[content]]\nfolder = \"0000\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("0000/romfs/tts")).unwrap();
    let file = "0000/romfs/tts/ruleset_LZ.bin";
    let packed = citrustool_texture::lz11::compress(&archive);
    std::fs::write(dir.path().join(file), &packed).unwrap();
    let p = TextProject::open(dir.path(), None).unwrap();
    let member = format!("{file}::rules.rst");
    assert_eq!(p.plain_files(), [member.as_str()]);
    assert!(p.is_plain(&member) && !p.is_plain(&format!("{file}::none.rst")));
    let (text, ..) = p.plain(&member).unwrap();
    assert!(p.save_plain(&member, &text.replace("x=1", "x=2")).unwrap());
    assert!(p.plain(&member).unwrap().0.contains("x=2"));
    assert!(p.restore_file(&member).unwrap());
    assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), packed);
}

/// Loose, and in a packed archive whose table knows only the hashes of the names.
#[test]
fn a_parameter_table_is_changed_as_csv() {
    use citrustool_archive::{testing::sarc_bytes, yaz0};
    let cells: Vec<Vec<u8>> = [1i32, 2].iter().map(|v| v.to_le_bytes().to_vec()).collect();
    let b = crate::testing::table_bytes(0, &["Mario"], &["Speed", "Weight"], &cells);
    let sarc = sarc_bytes(
        false,
        4,
        &[("#s.bin", &b), ("t.bin", &b), ("x.bin", b"no table")],
    );
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("citrus.toml"),
        "[[content]]\nfolder = \"0000\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("0000/romfs")).unwrap();
    std::fs::write(dir.path().join("0000/romfs/a.bin"), &b).unwrap();
    std::fs::write(dir.path().join("0000/romfs/c.szs"), yaz0::compress(&sarc)).unwrap();
    let p = TextProject::open(dir.path(), None).unwrap();
    let all = p.plain_files();
    assert_eq!(all.len(), 3, "{all:?}");
    assert!(all.iter().any(|p| p.contains("::#")), "{all:?}");
    // the GUI's tree tells what is inside an archive
    let gui = TextProject::open(dir.path(), None)
        .unwrap()
        .leave_nested_to_tree();
    assert_eq!(gui.plain_files(), ["0000/romfs/a.bin"]);
    assert!(!p.is_plain("0000/romfs/c.szs") && !p.is_plain("0000/romfs/c.szs::x.bin"));
    for path in all {
        assert!(p.is_plain(&path), "{path}");
        let top = dir.path().join(path.split("::").next().unwrap());
        let before = std::fs::read(&top).unwrap();
        let (csv, encoding, packed) = p.plain(&path).unwrap();
        assert_eq!(csv, "row,Speed,Weight\nMario,1,2\n");
        assert_eq!((encoding, packed), (crate::plain::Encoding::Table, false));
        assert!(!p.check_plain(&path, &csv.replace(',', ";")).unwrap());
        assert!(!p.save_plain(&path, &csv.replace(',', ";")).unwrap());
        assert!(p.check_plain(&path, "row,Speed\nMario,1\n").is_err());
        let new = csv.replace(",2\n", ",9\n");
        assert!(p.check_plain(&path, &new).unwrap());
        assert!(p.save_plain(&path, &new).unwrap(), "{path}");
        assert_eq!(p.plain(&path).unwrap().0, new);
        assert!(p.restore_file(&path).unwrap());
        assert_eq!(std::fs::read(&top).unwrap(), before);
    }
    assert!(p.plain("0000/romfs/c.szs::x.bin").is_err());
    // changed, then broken by another tool: the original still goes back
    let file = "0000/romfs/a.bin";
    p.save_plain(file, "row,Speed,Weight\nMario,1,9\n").unwrap();
    std::fs::write(dir.path().join(file), b"broken").unwrap();
    assert!(!p.is_plain(file) && p.was_text(file));
    assert!(p.restore_file(file).unwrap());
    assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), b);
    let member = "0000/romfs/c.szs::t.bin";
    p.save_plain(member, "row,Speed,Weight\nMario,1,9\n")
        .unwrap();
    citrustool_archive::members::write(dir.path(), member, b"broken").unwrap();
    assert!(p.restore_file(member).unwrap());
    assert_eq!(p.plain(member).unwrap().0, "row,Speed,Weight\nMario,1,2\n");
    assert!(!p.was_text("0000/romfs/c.szs::x.bin") && !p.was_text("../a.bin"));
    // packed XML too
    let text = "0000/romfs/a_LZ.bin";
    let packed = citrustool_archive::lz11::compress(b"<?xml version=\"1.0\"?><a>1</a>");
    std::fs::write(dir.path().join(text), &packed).unwrap();
    let xml = p.plain(text).unwrap().0;
    p.save_plain(text, &xml.replace("1</a>", "2</a>")).unwrap();
    std::fs::write(dir.path().join(text), [0; 9]).unwrap();
    assert!(!p.is_plain(text) && p.was_text(text));
    assert!(p.restore_file(text).unwrap());
    assert_eq!(std::fs::read(dir.path().join(text)).unwrap(), packed);
    assert!(p.restore_file("0000/romfs/c.szs::x.bin").is_err());
}

#[test]
fn a_plain_file_of_ascii_takes_its_folders_encoding_and_keeps_untouched_lines() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("citrus.toml"),
        "[[content]]\nfolder = \"0000\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("0000/romfs/face")).unwrap();
    // a sibling in Shift_JIS; NEC's circled one (0x8740) beside it
    let mut sjis = encoding_rs::SHIFT_JIS
        .encode("// \u{76ee}\r\n")
        .0
        .into_owned();
    sjis.extend_from_slice(&[0x87, 0x40, b'\r', b'\n', b'A', b'=', b'1', b'\r', b'\n']);
    std::fs::write(dir.path().join("0000/romfs/face/b.txt"), &sjis).unwrap();
    std::fs::write(dir.path().join("0000/romfs/face/a.txt"), b"// a\r\nA=1\r\n").unwrap();
    let p = TextProject::open(dir.path(), None).unwrap();
    let (_, encoding, _) = p.plain("0000/romfs/face/a.txt").unwrap();
    assert_eq!(
        encoding,
        crate::plain::Encoding::ShiftJis,
        "as the folder's others"
    );
    p.save_plain("0000/romfs/face/a.txt", "// \u{76ee}\r\nA=1\r\n")
        .unwrap();
    let raw = std::fs::read(dir.path().join("0000/romfs/face/a.txt")).unwrap();
    assert!(std::str::from_utf8(&raw).is_err(), "written in Shift_JIS");
    let (text, ..) = p.plain("0000/romfs/face/b.txt").unwrap();
    p.save_plain("0000/romfs/face/b.txt", &text.replace("A=1", "A=2"))
        .unwrap();
    let raw = std::fs::read(dir.path().join("0000/romfs/face/b.txt")).unwrap();
    assert_eq!(
        raw[..sjis.len() - 3],
        sjis[..sjis.len() - 3],
        "untouched lines keep their bytes"
    );
}

#[test]
fn a_packed_file_that_is_no_text_is_not_written_as_text() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("citrus.toml"),
        "[[content]]\nfolder = \"0000\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("0000/romfs/param")).unwrap();
    let file = "0000/romfs/param/table_LZ.bin";
    std::fs::write(
        dir.path().join(file),
        citrustool_texture::lz11::compress(b"ABCD1234"),
    )
    .unwrap();
    let p = TextProject::open(dir.path(), None).unwrap();
    assert!(p.plain(file).is_err());
    assert!(p.save_plain(file, "x").is_err());
}

const GARC: &str = "0000/romfs/a/0/0/0";

/// A GARC with messages in entry 0 and, LZ11-packed, a pack with messages in entry 1.
fn garc_project() -> (tempfile::TempDir, TextProject) {
    use citrustool_archive::testing::{garc_bytes, pack_bytes};
    let msbt = msbt_bytes(&[("001", "Hello"), ("002", "Bye")]);
    let pack = pack_bytes(b"PK", 4, &[b"other", &msbt]);
    let garc = garc_bytes(
        0x0400,
        4,
        &[
            vec![(0, msbt, 0)],
            vec![(0, citrustool_archive::lz11::compress(&pack), 0)],
        ],
    );
    let dir = project_with(&[(GARC, garc)]);
    let project = TextProject::open(dir.path(), None).unwrap();
    (dir, project)
}

fn first_message(project: &TextProject, path: &str) -> String {
    project.load(path).unwrap().parts[0].messages[0].plain_text()
}

#[test]
fn text_reads_a_member() {
    let (_dir, project) = garc_project();
    for at in ["::0000", "::0001::1"] {
        assert_eq!(
            first_message(&project, &format!("{GARC}{at}")),
            "Hello",
            "{at}"
        );
    }
    assert!(
        project.load(&format!("{GARC}::0001::0")).is_err(),
        "no text"
    );
}

#[test]
fn text_saves_a_member_and_the_archive_rebuilds() {
    let (dir, project) = garc_project();
    let before = std::fs::read(dir.path().join(GARC)).unwrap();
    let path = format!("{GARC}::0001::1");
    let mut file = project.load(&path).unwrap();
    file.parts[0].messages[0].set_tokens(vec![Token::Text("Hello there, longer".into())]);
    project.save(&path, &file).unwrap();
    assert_eq!(first_message(&project, &path), "Hello there, longer");
    assert_eq!(first_message(&project, &format!("{GARC}::0000")), "Hello");
    let original = project.original(&path).unwrap().unwrap();
    assert_eq!(original.parts[0].messages[0].plain_text(), "Hello");
    assert_eq!(
        std::fs::read(
            dir.path()
                .join(citrustool_archive::members::ORIGINALS)
                .join(GARC)
        )
        .unwrap(),
        before
    );
}

#[test]
fn text_restores_a_member() {
    let (dir, project) = garc_project();
    let before = std::fs::read(dir.path().join(GARC)).unwrap();
    let path = format!("{GARC}::0000");
    assert!(!project.restore_file(&path).unwrap());
    let mut file = project.load(&path).unwrap();
    file.parts[0].messages[1].set_tokens(vec![Token::Text("Later".into())]);
    project.save(&path, &file).unwrap();
    assert!(project.restore_file(&path).unwrap());
    assert_eq!(std::fs::read(dir.path().join(GARC)).unwrap(), before);
    assert!(
        !dir.path()
            .join(citrustool_archive::members::ORIGINALS)
            .join(GARC)
            .exists()
    );
}

#[test]
fn text_puts_an_archive_changed_through_members_back_whole() {
    let (dir, project) = garc_project();
    let before = std::fs::read(dir.path().join(GARC)).unwrap();
    let path = format!("{GARC}::0001::1");
    let mut file = project.load(&path).unwrap();
    file.parts[0].messages[0].set_tokens(vec![Token::Text("Other".into())]);
    project.save(&path, &file).unwrap();
    assert!(project.restore_file(GARC).unwrap());
    assert_eq!(std::fs::read(dir.path().join(GARC)).unwrap(), before);
    assert!(!project.restore_file(GARC).unwrap_or(false));
}

#[test]
fn text_tells_a_changed_member() {
    let (_dir, project) = garc_project();
    let path = format!("{GARC}::0000");
    assert!(!project.differs_from_original(&path));
    let mut file = project.load(&path).unwrap();
    file.parts[0].messages[0].set_tokens(vec![Token::Text("Changed".into())]);
    project.save(&path, &file).unwrap();
    assert!(project.differs_from_original(&path));
    assert!(!project.differs_from_original(&format!("{GARC}::0001::1")));
}

#[test]
fn a_darc_member_with_a_numeric_name_still_reads_from_the_darc() {
    use citrustool_texture::testing::darc_bytes;
    let msbt = msbt_bytes(&[("001", "Numbered")]);
    let darc = darc_bytes(&[("0000", msbt)]);
    let dir = project_with(&[("0000/romfs/x.arc", darc)]);
    let project = TextProject::open(dir.path(), None).unwrap();
    // Task 8 ruling: a DARC member goes through `members` too (it was no member before)
    assert!(citrustool_archive::members::is_member(
        dir.path(),
        "0000/romfs/x.arc::0000"
    ));
    let archive = project
        .unpacked(&dir.path().join("0000/romfs/x.arc"), "0000/romfs/x.arc")
        .unwrap();
    // the member read from the unpacked archive by its name, as `member_of` read it
    let bytes = citrustool_archive::members::read_in("0000/romfs/x.arc::0000", &archive).unwrap();
    assert!(bytes.starts_with(b"MsgStdBn"));
}

#[test]
fn msbt_as_dat_opens_in_text() {
    const DAT: &str = "0000/romfs/Message/menu.dat";
    let archive = citrustool_texture::testing::darc_bytes(&[(
        "message/inner.bin",
        msbt_bytes(&[("001", "Inside")]),
    )]);
    let dir = project_with(&[
        (DAT, msbt_bytes(&[("001", "Hello")])),
        ("0000/romfs/Message/flow.dat", b"MsgFlwBn".to_vec()),
        ("0000/romfs/Message/other.dat", b"no text here".to_vec()),
        (
            "0000/romfs/Message/pack.cmp",
            citrustool_archive::lz10::compress(&archive),
        ),
    ]);
    let project = TextProject::open(dir.path(), None).unwrap();
    let files = project.files();
    let listed: Vec<(&str, Option<&str>)> = files
        .iter()
        .map(|f| (f.romfs.as_str(), f.class.as_ref().map(|c| c.id.as_str())))
        .collect();
    assert_eq!(
        listed,
        [
            ("Message/flow.dat", Some("flow")),
            ("Message/menu.dat", Some("messages")),
            ("Message/pack.cmp::message/inner.bin", Some("messages")),
        ]
    );
    let file = project.load(DAT).unwrap();
    assert_eq!(file.parts[0].labels[0].as_deref(), Some("001"));
    assert!(project.load("0000/romfs/Message/flow.dat").is_err());
    let mut file = project.load(DAT).unwrap();
    file.parts[0].messages[0].set_tokens(vec![Token::Text("Hi".into())]);
    project.save(DAT, &file).unwrap();
    assert_eq!(
        project.load(DAT).unwrap().parts[0].messages[0].tokens(),
        [Token::Text("Hi".into())]
    );
    // saved back, the packed archive keeps its codec
    let inner = "0000/romfs/Message/pack.cmp::message/inner.bin";
    let mut file = project.load(inner).unwrap();
    file.parts[0].messages[0].set_tokens(vec![Token::Text("Changed".into())]);
    project.save(inner, &file).unwrap();
    let now = std::fs::read(dir.path().join("0000/romfs/Message/pack.cmp")).unwrap();
    assert_eq!(
        citrustool_archive::wrap::detect(&now),
        Some(citrustool_archive::wrap::Wrap::Lz10)
    );
    assert_eq!(
        TextProject::open(dir.path(), None)
            .unwrap()
            .load(inner)
            .unwrap()
            .parts[0]
            .messages[0]
            .tokens(),
        [Token::Text("Changed".into())]
    );
}

#[test]
fn loose_packed_msbt_and_msbf_open_and_save() {
    let msbt = msbt_bytes(&[("001", "Hello")]);
    type Pack = fn(&[u8]) -> Vec<u8>;
    let packs: [(&str, Pack); 2] = [
        ("LZ10", citrustool_archive::lz10::compress),
        ("LZ11", citrustool_archive::lz11::compress),
    ];
    for (codec, pack) in packs {
        let (a, b) = ("0000/romfs/Message/a.msbt", "0000/romfs/Message/b.dat");
        let flow = "0000/romfs/Message/c.bin";
        let dir = project_with(&[
            (a, pack(&msbt)),
            (b, pack(&msbt)),
            (flow, pack(b"MsgFlwBn")),
        ]);
        let project = TextProject::open(dir.path(), None).unwrap();
        let files = project.files();
        let listed: Vec<(&str, Option<&str>)> = files
            .iter()
            .map(|f| (f.romfs.as_str(), f.class.as_ref().map(|c| c.id.as_str())))
            .collect();
        assert_eq!(
            listed,
            [
                ("Message/a.msbt", Some("messages")),
                ("Message/b.dat", Some("messages")),
                ("Message/c.bin", Some("flow")),
            ],
            "{codec}"
        );
        for path in [a, b] {
            let before = std::fs::read(dir.path().join(path)).unwrap();
            let file = project.load(path).unwrap();
            assert_eq!(
                file.parts[0].labels[0].as_deref(),
                Some("001"),
                "{codec} {path}"
            );
            // unchanged: the very bytes
            project.save(path, &file).unwrap();
            assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), before);
            let mut file = file;
            file.parts[0].messages[0].set_tokens(vec![Token::Text("Changed".into())]);
            project.save(path, &file).unwrap();
            let now = std::fs::read(dir.path().join(path)).unwrap();
            assert_eq!(now[0], before[0], "{codec} {path} keeps its codec");
            assert_eq!(
                project.load(path).unwrap().parts[0].messages[0].tokens(),
                [Token::Text("Changed".into())]
            );
        }
    }
}

const NARC: &str = "0000/romfs/n.narc";

/// A nameless NARC: messages as member 0, a Yaz0-packed SARC as member 1 with messages and an
/// image in it.
fn nested_project() -> (tempfile::TempDir, TextProject) {
    use citrustool_archive::testing::{narc_bytes, sarc_bytes};
    let msbt = msbt_bytes(&[("001", "Top"), ("002", "Bye")]);
    let deep = msbt_bytes(&[("001", "Deep"), ("002", "Bye")]);
    let sarc = sarc_bytes(
        false,
        0x10,
        &[("m.msbt", &deep), ("i.bclim", b"CLIM image")],
    );
    let packed = citrustool_archive::yaz0::compress(&sarc);
    let narc = narc_bytes(false, false, 4, &[("0", &msbt), ("1", &packed)]);
    let dir = project_with(&[(NARC, narc)]);
    let project = TextProject::open(dir.path(), None).unwrap();
    (dir, project)
}

#[test]
fn text_lists_msbt_in_an_lh_packed_sarc_and_an_lh_msbt() {
    use citrustool_archive::{lh, testing::sarc_bytes};
    // every byte value, so the trees take more than a probe's first 0x40 bytes
    let all: Vec<u8> = (0..=255).collect();
    let msbt = msbt_bytes(&[("001", "Top"), ("002", "Bye")]);
    let sarc = sarc_bytes(false, 0x10, &[("m.msbt", &msbt), ("x.bin", &all)]);
    let mut loose = msbt.clone();
    loose.extend(&all);
    let dir = project_with(&[
        ("0000/romfs/a.cx", lh::compress(&sarc)),
        ("0000/romfs/t.cx", lh::compress(&loose)),
    ]);
    let project = TextProject::open(dir.path(), None).unwrap();
    let paths: Vec<String> = project.files().into_iter().map(|f| f.path).collect();
    assert!(
        paths.contains(&"0000/romfs/a.cx::m.msbt".to_string()),
        "{paths:?}"
    );
    assert!(
        paths.iter().any(|p| p.starts_with("0000/romfs/t.cx")),
        "{paths:?}"
    );
}

#[test]
fn text_lists_msbt_in_narc() {
    let (_dir, project) = nested_project();
    let paths: Vec<String> = project.files().into_iter().map(|f| f.path).collect();
    assert_eq!(
        paths,
        [format!("{NARC}::0"), format!("{NARC}::1::m.msbt")],
        "the image and the SARC itself stay out"
    );
}

#[test]
fn text_reads_a_nested_member() {
    let (_dir, project) = nested_project();
    assert_eq!(first_message(&project, &format!("{NARC}::0")), "Top");
    assert_eq!(
        first_message(&project, &format!("{NARC}::1::m.msbt")),
        "Deep"
    );
    assert!(
        matches!(
            project.load(&format!("{NARC}::1::i.bclim")),
            Err(TextError::NotText(_))
        ),
        "an image is no text"
    );
}

#[test]
fn text_saves_two_levels_deep() {
    let (dir, project) = nested_project();
    let before = std::fs::read(dir.path().join(NARC)).unwrap();
    let path = format!("{NARC}::1::m.msbt");
    let mut file = project.load(&path).unwrap();
    file.parts[0].messages[0].set_tokens(vec![Token::Text("Deeper and longer".into())]);
    project.save(&path, &file).unwrap();
    let again = TextProject::open(dir.path(), None).unwrap();
    assert_eq!(first_message(&again, &path), "Deeper and longer");
    assert_eq!(first_message(&again, &format!("{NARC}::0")), "Top");
    let image = citrustool_archive::members::read(dir.path(), &format!("{NARC}::1::i.bclim"));
    assert_eq!(image.unwrap(), b"CLIM image");
    let kept = dir
        .path()
        .join(citrustool_archive::members::ORIGINALS)
        .join(NARC);
    assert_eq!(
        std::fs::read(kept).unwrap(),
        before,
        "one original, kept whole"
    );
    assert!(!dir.path().join(ORIGINALS).join(NARC).exists());
    let changed: Vec<String> = again
        .files()
        .into_iter()
        .filter(|f| f.changed)
        .map(|f| f.path)
        .collect();
    assert_eq!(changed, [path]);
}

#[test]
fn text_restores_a_nested_member() {
    let (dir, project) = nested_project();
    let before = std::fs::read(dir.path().join(NARC)).unwrap();
    let path = format!("{NARC}::1::m.msbt");
    assert!(!project.restore_file(&path).unwrap(), "nothing kept yet");
    let mut file = project.load(&path).unwrap();
    file.parts[0].messages[1].set_tokens(vec![Token::Text("Later".into())]);
    project.save(&path, &file).unwrap();
    assert_eq!(
        project.original(&path).unwrap().unwrap().parts[0].messages[1].plain_text(),
        "Bye"
    );
    assert!(project.restore_file(&path).unwrap());
    assert_eq!(std::fs::read(dir.path().join(NARC)).unwrap(), before);
    assert!(
        !dir.path()
            .join(citrustool_archive::members::ORIGINALS)
            .join(NARC)
            .exists()
    );
}

#[test]
fn a_darc_changed_by_text_then_texture_keeps_one_original() {
    use citrustool_texture::{project::TextureProject, testing::darc_bytes};
    let file = "0000/romfs/a.arc";
    let image =
        citrustool_texture::testing::clim_bytes(8, 8, citrustool_texture::pica::Format::Rgba8);
    let darc = darc_bytes(&[
        ("m.msbt", msbt_bytes(&[("001", "Hello")])),
        ("timg/i.bclim", image),
    ]);
    let dir = project_with(&[(file, darc.clone())]);
    let text = TextProject::open(dir.path(), None).unwrap();
    let path = format!("{file}::m.msbt");
    let mut msg = text.load(&path).unwrap();
    msg.parts[0].messages[0].set_tokens(vec![Token::Text("Changed".into())]);
    text.save(&path, &msg).unwrap();
    let kept = dir.path().join(ORIGINALS).join(file);
    assert_eq!(
        std::fs::read(&kept).unwrap(),
        darc,
        "Text keeps it where it did"
    );
    let texture = TextureProject::open(dir.path()).unwrap();
    let (entry, mut image) = texture.images(file).unwrap().remove(0);
    image.pixels[0] = [1, 2, 3, 255];
    texture.replace(file, &[(entry, image)]).unwrap();
    let originals: Vec<std::path::PathBuf> = [
        ORIGINALS,
        citrustool_texture::project::ORIGINALS,
        citrustool_archive::members::ORIGINALS,
    ]
    .iter()
    .map(|base| dir.path().join(base).join(file))
    .filter(|p| p.exists())
    .collect();
    assert_eq!(
        originals,
        std::slice::from_ref(&kept),
        "one original for the file"
    );
    assert_eq!(std::fs::read(&kept).unwrap(), darc);
}

#[test]
fn text_grows_a_member_three_levels_deep_and_restores_it() {
    use citrustool_archive::testing::{narc_bytes, sarc_bytes};
    let deep = msbt_bytes(&[("001", "Deep"), ("002", "Bye")]);
    let inner = sarc_bytes(false, 0x10, &[("m.msbt", &deep), ("x.bin", b"x")]);
    let outer = sarc_bytes(false, 0x10, &[("inner.sarc", &inner), ("y.bin", b"y")]);
    let packed = citrustool_archive::yaz0::compress(&outer);
    let narc = narc_bytes(
        false,
        false,
        4,
        &[("0", b"first".as_slice()), ("1", &packed)],
    );
    let dir = project_with(&[(NARC, narc.clone())]);
    let project = TextProject::open(dir.path(), None).unwrap();
    let path = format!("{NARC}::1::inner.sarc::m.msbt");
    assert!(project.files().iter().any(|f| f.path == path));
    let mut file = project.load(&path).unwrap();
    file.parts[0].messages[0].set_tokens(vec![Token::Text("Deep ".repeat(100))]);
    project.save(&path, &file).unwrap();
    assert!(first_message(&project, &path).starts_with("Deep Deep"));
    let read = |at: &str| citrustool_archive::members::read(dir.path(), &format!("{NARC}{at}"));
    assert_eq!(read("::1::inner.sarc::x.bin").unwrap(), b"x");
    assert_eq!(read("::1::y.bin").unwrap(), b"y");
    assert!(project.restore_file(&path).unwrap());
    assert_eq!(std::fs::read(dir.path().join(NARC)).unwrap(), narc);
}

#[test]
fn a_damaged_archive_goes_back_and_leaves_no_empty_folders() {
    use citrustool_texture::testing::darc_bytes;
    let file = "0000/romfs/layout/menu_LZ.bin.en";
    let darc = darc_bytes(&[("message/a.msbt", msbt_bytes(&[("one", "Hello")]))]);
    let packed = citrustool_texture::lz11::compress(&darc);
    let dir = project_with(&[(file, packed.clone())]);
    let p = TextProject::open(dir.path(), None).unwrap();
    let path = format!("{file}::message/a.msbt");
    let mut msg = p.load(&path).unwrap();
    msg.parts[0].messages[0].set_tokens(vec![Token::Text("Changed".into())]);
    p.save(&path, &msg).unwrap();
    std::fs::write(dir.path().join(file), b"garbage").unwrap();
    assert!(p.restore_file(&path).unwrap());
    assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), packed);
    assert!(
        !dir.path().join(ORIGINALS).join("0000").exists(),
        "no empty folders left"
    );
}

#[test]
fn with_the_tree_listing_containers_only_darc_members_are_indexed() {
    let (dir, _) = nested_project();
    let darc = citrustool_texture::testing::darc_bytes(&[("m.msbt", msbt_bytes(&[("1", "D")]))]);
    std::fs::write(dir.path().join("0000/romfs/a.arc"), darc).unwrap();
    let all = TextProject::open(dir.path(), None).unwrap();
    assert_eq!(all.files().len(), 3, "the CLI lists every container");
    let gui = TextProject::open(dir.path(), None)
        .unwrap()
        .leave_nested_to_tree();
    let paths: Vec<String> = gui.files().into_iter().map(|f| f.path).collect();
    assert_eq!(
        paths,
        ["0000/romfs/a.arc::m.msbt"],
        "SARC and NARC come from the file tree"
    );
}

const GF_GARC: &str = "0000/romfs/a/0/7/1";

/// A GARC whose entry 0 is Game Freak text and entry 1 is not text.
fn gf_project() -> (tempfile::TempDir, TextProject) {
    use citrustool_archive::testing::garc_bytes;
    let gf = crate::testing::gf_text(&["Hello", "Bye"]);
    let garc = garc_bytes(
        0x0600,
        4,
        &[vec![(0, gf, 0)], vec![(0, b"not text at all".to_vec(), 0)]],
    );
    let dir = project_with(&[(GF_GARC, garc)]);
    let project = TextProject::open(dir.path(), None).unwrap();
    (dir, project)
}

#[test]
fn gf_members_are_listed_and_read() {
    let (_dir, project) = gf_project();
    let gf: Vec<TextEntry> = project
        .files()
        .into_iter()
        .filter(|e| e.path.starts_with(GF_GARC))
        .collect();
    assert_eq!(gf.len(), 1, "{gf:?}");
    assert_eq!(gf[0].path, format!("{GF_GARC}::0000"));
    assert_eq!(gf[0].class.as_ref().map(|c| c.id.as_str()), Some("gf-text"));
    assert!(gf[0].editable());
    let file = project.load(&gf[0].path).unwrap();
    assert!(file.is_gf());
    assert_eq!(file.parts[0].messages[1].plain_text(), "Bye");
    assert!(project.load(&format!("{GF_GARC}::0001")).is_err());
}

#[test]
fn a_grown_gf_member_saves_and_restores_in_its_garc() {
    let (dir, project) = gf_project();
    let before = std::fs::read(dir.path().join(GF_GARC)).unwrap();
    let path = format!("{GF_GARC}::0000");
    let mut file = project.load(&path).unwrap();
    file.parts[0].messages[0].set_tokens(vec![
        Token::Text("Hello, a much longer line ".into()),
        Token::Pua(0xE07F),
    ]);
    project.save(&path, &file).unwrap();
    let again = project.load(&path).unwrap();
    assert_eq!(
        again.parts[0].messages[0].tokens(),
        file.parts[0].messages[0].tokens()
    );
    assert_eq!(again.parts[0].messages[1].plain_text(), "Bye");
    let sibling = citrustool_archive::members::read(dir.path(), &format!("{GF_GARC}::0001"));
    assert_eq!(sibling.unwrap(), b"not text at all");
    assert!(project.restore_file(&path).unwrap());
    assert_eq!(std::fs::read(dir.path().join(GF_GARC)).unwrap(), before);
}

#[test]
fn a_refused_markup_edit_saves_nothing() {
    let (dir, project) = gf_project();
    let before = std::fs::read(dir.path().join(GF_GARC)).unwrap();
    let path = format!("{GF_GARC}::0000");
    for tokens in [
        vec![Token::Gf {
            code: 0x7777,
            params: vec![],
        }],
        vec![Token::Tag {
            group: 0,
            kind: 3,
            params: vec![],
        }],
    ] {
        let mut file = project.load(&path).unwrap();
        file.parts[0].messages[0].set_tokens(tokens);
        assert!(project.save(&path, &file).is_err());
    }
    assert_eq!(std::fs::read(dir.path().join(GF_GARC)).unwrap(), before);
    assert!(
        !dir.path()
            .join(citrustool_archive::members::ORIGINALS)
            .join(GF_GARC)
            .exists()
    );
}

/// The CSV of the GF project with line `index`'s text cell set to `text`.
fn gf_csv(project: &TextProject, dir: &std::path::Path, index: &str, text: &str) -> PathBuf {
    use crate::csv_io::{COLUMNS, Scope, export, read_records, write_record};
    let out = dir.join("gf.csv");
    let exported = export(project, &Scope::default(), &out, true).unwrap();
    assert_eq!(exported.rows, 2);
    let rows = read_records(&std::fs::read_to_string(&out).unwrap()).unwrap();
    let mut csv = write_record(&COLUMNS);
    for (_, mut row) in rows.into_iter().skip(1) {
        if row[3] == index {
            row[5] = text.into();
        }
        let cells: Vec<&str> = row.iter().map(String::as_str).collect();
        csv.push_str(&write_record(&cells));
    }
    std::fs::write(&out, csv).unwrap();
    out
}

#[test]
fn csv_export_and_import_round_trip_gf_text() {
    let (dir, project) = gf_project();
    let far = tempfile::tempdir().unwrap();
    let path = format!("{GF_GARC}::0000");
    let csv = gf_csv(&project, far.path(), "1", "Bye now{pua:E07F}");
    crate::csv_io::import(&project, &csv, true).unwrap();
    let file = project.load(&path).unwrap();
    assert_eq!(file.parts[0].messages[0].plain_text(), "Hello");
    assert_eq!(
        file.parts[0].messages[1].tokens(),
        [Token::Text("Bye now".into()), Token::Pua(0xE07F)]
    );
    // a code typed new must be known
    let before = std::fs::read(dir.path().join(GF_GARC)).unwrap();
    let csv = gf_csv(&project, far.path(), "0", "Hi{gf:7777}");
    let _ = crate::csv_io::import(&project, &csv, true);
    assert_eq!(std::fs::read(dir.path().join(GF_GARC)).unwrap(), before);
}

#[test]
fn search_reaches_gf_text() {
    let (_dir, project) = gf_project();
    let mut hits = Vec::new();
    let query = crate::search::Query {
        text: "bye".into(),
        class: None,
        part: None,
        markup: false,
    };
    crate::search::search(&project, &query, &|| false, &mut |h| hits.push(h));
    assert_eq!(hits.len(), 1);
}

#[test]
fn a_line_with_an_unknown_code_restores() {
    let gf = crate::testing::gf_text(&["\u{10}\u{1}\u{7777}Hi", "Bye"]);
    let bytes = citrustool_archive::testing::garc_bytes(0x0600, 4, &[vec![(0, gf, 0)]]);
    let dir = crate::testing::project_with(&[(GF_GARC, bytes)]);
    let project = TextProject::open(dir.path(), None).unwrap();
    let path = format!("{GF_GARC}::0000");
    let mut file = project.load(&path).unwrap();
    file.parts[0].messages[0].set_tokens(vec![Token::Text("Hi".into())]);
    project.save(&path, &file).unwrap();
    // the code is gone from the line now, but the original holds it
    project.restore_message(&path, 0, 0).unwrap();
    assert_eq!(
        project.load(&path).unwrap().parts[0].messages[0].tokens()[0],
        Token::Gf {
            code: 0x7777,
            params: vec![]
        }
    );
}

#[test]
fn gf_text_is_measured_with_the_font_of_its_garcs_in_both_index_modes() {
    use citrustool_archive::testing::garc_bytes;
    let gf = crate::testing::gf_text(&["ab", "Bye"]);
    let font = crate::testing::bcfnt_bytes(&[('a', 10), ('b', 5)]);
    let garc = garc_bytes(0x0600, 4, &[vec![(0, gf, 0)], vec![(0, font, 0)]]);
    let dir = project_with(&[(GF_GARC, garc)]);
    for tree in [false, true] {
        let mut project = TextProject::open(dir.path(), None).unwrap();
        if tree {
            project = project.leave_nested_to_tree();
        }
        let font = project.gf_font().expect("the GARC's font");
        assert_eq!(font.advance('a'), 10, "tree mode {tree}");
    }
}

/// Loose, and in a packed archive.
#[test]
fn a_tree_of_parameters_is_changed_as_yaml() {
    use citrustool_archive::{testing::narc_bytes, yaz0};
    let yaml = "Scale: 1.5\nObjs:\n  - Id: 7\n    Name: Goomba\n";
    let b = crate::testing::byml_bytes(yaml);
    let narc = narc_bytes(false, true, 4, &[("s.byml", &b), ("x.bin", b"none")]);
    let dir = crate::testing::project_with(&[
        ("0000/romfs/a.byaml", b.clone()),
        ("0000/romfs/c.szs", yaz0::compress(&narc)),
    ]);
    let p = TextProject::open(dir.path(), None).unwrap();
    let all = p.plain_files();
    assert_eq!(all, ["0000/romfs/a.byaml", "0000/romfs/c.szs::s.byml"]);
    for path in all {
        assert!(p.is_plain(&path), "{path}");
        let top = dir.path().join(path.split("::").next().unwrap());
        let before = std::fs::read(&top).unwrap();
        let (text, encoding, packed) = p.plain(&path).unwrap();
        assert_eq!(
            (text.as_str(), encoding, packed),
            (yaml, Encoding::Tree, false)
        );
        // another way to write the same changes nothing
        let same = yaml.replace("Scale: 1.5", "Scale: 1.50 # as before");
        assert!(!p.save_plain(&path, &same).unwrap());
        let err = p.check_plain(&path, "Scale: \"").unwrap_err().to_string();
        assert!(err.contains("line 1"), "{err}");
        let new = format!("{yaml}  - Id: 8\n    Name: Koopa\n");
        assert!(p.check_plain(&path, &new).unwrap());
        assert!(p.save_plain(&path, &new).unwrap(), "{path}");
        assert_eq!(p.plain(&path).unwrap().0, new);
        assert!(p.restore_file(&path).unwrap());
        assert_eq!(std::fs::read(&top).unwrap(), before);
    }
}
