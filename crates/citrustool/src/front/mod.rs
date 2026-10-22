//! Front-end logic without a toolkit, shared by the TUI and the GUI: actions on a worker thread,
//! the folder listing with title detection, and the extract and build requests.

pub mod guide;
pub mod jobs;
pub mod listing;
pub mod requests;
pub mod settings;
pub mod setup;
pub mod summary;
pub mod title;
pub mod tone;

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
}
