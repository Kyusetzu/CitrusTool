//! Front-end logic without a toolkit, used by the GUI: actions on a worker thread,
//! the folder listing with title detection, and the extract and build requests.

/// Whether the whole file `file` of the project differs from the one unpacked. (Of an entry in an
/// archive only the archive could be asked, where other entries may be changed.)
pub fn still_changed(root: &std::path::Path, file: &str) -> bool {
    !file.contains("::") && citrus_core::project::is_as_unpacked(root, file) == Some(false)
}

/// What a restore says, the same for all the tools. `also` names another tool that changed the file
/// too: each keeps the file as it found it, so this is not the file as unpacked any more. Nor is
/// it one that another program changed before.
pub fn restore_line(
    root: &std::path::Path,
    file: &str,
    restored: bool,
    also: Option<&str>,
) -> String {
    match (restored, also) {
        (false, None) if still_changed(root, file) => format!(
            "{file} was changed by another program, which left no original: unpack the title \
             again to get it back\n"
        ),
        (false, _) => format!("{file} is as unpacked already\n"),
        (true, None) if still_changed(root, file) => format!(
            "restored {file} as it was before CitrusTool first changed it. Another program had \
             changed it by then: unpack the title again for the file as unpacked\n"
        ),
        (true, None) => format!("restored {file} as unpacked\n"),
        (true, Some(tool)) => format!(
            "restored {file} as it was before this tool's first change. {} changed it too and \
             keeps its own original: restoring there would bring back the file as {} first \
             found it, changes made here before then included.\n",
            undo::display_start(tool),
            undo::display_name(tool)
        ),
    }
}

/// The tools that keep originals, and where.
fn keepers() -> [(&'static str, &'static str); 6] {
    [
        ("CitrusTool-Texture", citrustool_texture::project::ORIGINALS),
        ("CitrusTool-Model", citrustool_model::project::ORIGINALS),
        ("CitrusTool-Audio", citrustool_audio::project::ORIGINALS),
        ("CitrusTool-Text", citrustool_text::project::ORIGINALS),
        ("the hex editor", hex::ORIGINALS),
        (undo::GARC_MEMBERS, citrustool_archive::members::ORIGINALS),
    ]
}

/// Which other tool changed the file too and keeps an original of its own: a banner goes through
/// three of them, a model file through two.
pub fn other_original(root: &std::path::Path, file: &str, own: &str) -> Option<&'static str> {
    keepers()
        .into_iter()
        .find(|(tool, originals)| *tool != own && root.join(originals).join(file).is_file())
        .map(|(tool, _)| tool)
}

/// What a tool's `restore` of `file` (by the tool `own`) says: [`restore_line`], or, when the tool
/// kept no original of its own and put back the one another tool kept as a whole-file backup,
/// that this undid that tool's changes too.
pub fn restore_said_by<E>(
    root: &std::path::Path,
    file: &str,
    own: &str,
    restore: impl FnOnce() -> Result<bool, E>,
) -> Result<String, E> {
    let kept_here = keepers()
        .into_iter()
        .any(|(tool, originals)| tool == own && root.join(originals).join(file).is_file());
    // an archive's original from member changes goes back with a whole restore, as it always did
    let before =
        other_original(root, file, own).filter(|tool| !kept_here && *tool != undo::GARC_MEMBERS);
    let restored = restore()?;
    let also = other_original(root, file, own);
    Ok(
        match before.filter(|tool| restored && also != Some(*tool)) {
            Some(tool) => format!(
                "restored {file} as unpacked from the original {} kept: its changes are undone too\n",
                undo::display_name(tool)
            ),
            None => restore_line(root, file, restored, also),
        },
    )
}

pub mod actions;
pub mod archive_folder;
pub mod archives;
pub mod audio;
pub mod course;
pub mod farc_names;
pub mod files;
pub mod guide;
pub mod hex;
pub mod jobs;
pub mod kinds;
pub mod listing;
pub mod model;
pub mod path;
pub mod requests;
pub mod sarc_names;
pub mod settings;
pub mod setup;
pub mod summary;
pub mod text;
pub mod texture;
pub mod title;
pub mod tone;
pub mod undo;
pub mod video;

/// A sample folder for the front ends' tests (feature `test-support`).
#[cfg(any(test, feature = "test-support"))]
pub mod testing {
    use std::path::PathBuf;

    use citrus_core::keys::{KeyFileFormat, write_key_file};
    use citrus_core::output::Cancel;
    use citrus_core::test_support::cia::{CiaSpec, build_cia};
    use citrus_core::test_support::ncch::{NcchSpec, build_ncch_spec, dummy_keys};

    /// A folder with a sample CIA, a CXI, a project extracted from the CIA, a text file, a
    /// subfolder and a key file in `keys/`.
    pub struct Fixture {
        pub dir: tempfile::TempDir,
        pub keys: PathBuf,
    }

    pub fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let keys = dummy_keys();
        let root = dir.path();
        std::fs::write(
            root.join("game.cia"),
            build_cia(&CiaSpec::sample_with_romfs(&keys, false), &keys),
        )
        .unwrap();
        std::fs::write(
            root.join("app.cxi"),
            build_ncch_spec(&NcchSpec::sample_cxi_with_romfs(false), &keys),
        )
        .unwrap();
        std::fs::write(root.join("notes.txt"), b"hello").unwrap();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::create_dir(root.join("keys")).unwrap();
        let key_file = root.join("keys/keys.txt");
        std::fs::write(&key_file, write_key_file(&keys, KeyFileFormat::Azahar)).unwrap();
        crate::ops::extract(
            &root.join("game.cia"),
            &root.join("project"),
            Some(&key_file),
            false,
            &Cancel::default(),
        )
        .unwrap();
        Fixture {
            dir,
            keys: key_file,
        }
    }

    /// A homebrew ELF as devkitARM links it: text 0x100000 (0x1800 bytes), rodata 0x102000
    /// (0x800), data 0x103000 (0x10) and 0x20 bytes of BSS.
    pub fn sample_elf() -> Vec<u8> {
        use citrus_core::formats::elf::build_arm_elf;
        use citrus_core::formats::exheader::ExHeader;
        use citrus_core::test_support::ncch::build_exheader;
        let mut bytes = build_exheader("citrus", false, 1);
        for (at, value) in [
            (0x10, 0x100000u32),
            (0x14, 2),
            (0x18, 0x1800),
            (0x20, 0x102000),
            (0x24, 1),
            (0x28, 0x800),
            (0x30, 0x103000),
            (0x34, 1),
            (0x38, 0x10),
            (0x3C, 0x20),
        ] {
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        let code: Vec<u8> = (0..0x4000u32).map(|i| (i % 251) as u8).collect();
        build_arm_elf(&code, &ExHeader::parse(&bytes).unwrap()).unwrap()
    }

    /// `name` in `dir`: a CIA whose code fills its ExHeader code set (0x10 text, 2 rodata and 1
    /// data pages), so its code exports as an ELF; encrypted with the dummy keys.
    pub fn full_code_cia(dir: &std::path::Path, name: &str) -> PathBuf {
        let keys = dummy_keys();
        let mut cxi = NcchSpec::sample_cxi_with_romfs(false);
        cxi.exefs_files[0].1 = (0..0x13000u32).map(|i| (i * 7) as u8).collect();
        let mut spec = CiaSpec::sample_with_romfs(&keys, false);
        spec.contents[0].data = build_ncch_spec(&cxi, &keys);
        let cia = dir.join(name);
        std::fs::write(&cia, build_cia(&spec, &keys)).unwrap();
        cia
    }
}
