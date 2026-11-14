//! Front-end logic without a toolkit, used by the GUI: actions on a worker thread,
//! the folder listing with title detection, and the extract and build requests.

/// What a restore says, the same for all the tools. `also` names another tool that changed the file
/// too: each keeps the file as it found it, so this is not the file as unpacked any more.
pub fn restore_line(file: &str, restored: bool, also: Option<&str>) -> String {
    match (restored, also) {
        (false, _) => format!("{file} is as unpacked already\n"),
        (true, None) => format!("restored {file} as unpacked\n"),
        (true, Some(tool)) => format!(
            "restored {file} as it was before this tool's first change. {tool} changed it too and \
             keeps its own original: restoring there would bring back the file as {tool} first \
             found it, changes made here before then included.\n"
        ),
    }
}

/// Which other tool changed the file too and keeps an original of its own: a banner goes through
/// three of them, a model file through two.
pub fn other_original(root: &std::path::Path, file: &str, own: &str) -> Option<&'static str> {
    [
        ("CitrusTool-Texture", citrustool_texture::project::ORIGINALS),
        ("CitrusTool-Model", citrustool_model::project::ORIGINALS),
        ("CitrusTool-Audio", citrustool_audio::project::ORIGINALS),
        ("CitrusTool-Text", citrustool_text::project::ORIGINALS),
        ("the hex editor", hex::ORIGINALS),
    ]
    .into_iter()
    .find(|(tool, originals)| *tool != own && root.join(originals).join(file).is_file())
    .map(|(tool, _)| tool)
}

pub mod actions;
pub mod audio;
pub mod files;
pub mod guide;
pub mod hex;
pub mod jobs;
pub mod kinds;
pub mod listing;
pub mod model;
pub mod path;
pub mod requests;
pub mod settings;
pub mod setup;
pub mod summary;
pub mod text;
pub mod texture;
pub mod title;
pub mod tone;
pub mod undo;

/// A project holding a changed file and its original, for the undo tests.
#[cfg(test)]
pub mod testing_project {
    pub fn with_original(originals: &str, file: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("citrus.toml"),
            "schema = 2\n\n[[content]]\nindex = 0\nfolder = \"0000\"\n",
        )
        .unwrap();
        for (base, bytes) in [("", &b"changed"[..]), (originals, &b"original"[..])] {
            let path = dir.path().join(base).join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        dir
    }
}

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
