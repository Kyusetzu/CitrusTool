//! The setup actions of the front ends: putting the keys (and `seeddb.bin`) where CitrusTool reads
//! them. Each takes its target paths explicitly, so tests never touch the real config folder.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use citrus_core::keys::{SEEDDB_FILE_NAME, load_key_file};
use citrus_core::output::{WriteOptions, write_file_atomic};

use crate::ops::Outcome;

/// How many keys the key file `key_file` holds; `None` when it cannot be read or holds none. Key
/// values are never looked at beyond counting them.
pub fn keys_ready(key_file: &Path) -> Option<usize> {
    load_key_file(key_file)
        .ok()
        .map(|parsed| parsed.keys.len())
        .filter(|&n| n > 0)
}

/// Where `seeddb.bin` belongs: next to the key file.
pub fn seeddb_path(key_file: &Path) -> PathBuf {
    key_file.with_file_name(SEEDDB_FILE_NAME)
}

/// Whether a `seeddb.bin` sits next to the key file.
pub fn seeddb_ready(key_file: &Path) -> bool {
    seeddb_path(key_file).is_file()
}

/// What happened to a dump's `seeddb.bin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeedDb {
    /// Copied next to the key file.
    Copied,
    /// One was already there and stays (no `force`).
    Kept,
    /// The dump has none.
    NotInDump,
}

/// Copies the dump's `seeddb.bin` next to `key_file`; an existing one is replaced only with
/// `force`.
pub fn install_seeddb(dump: &Path, key_file: &Path, force: bool) -> Result<SeedDb> {
    let source = dump.join(SEEDDB_FILE_NAME);
    if !source.is_file() {
        return Ok(SeedDb::NotInDump);
    }
    let target = seeddb_path(key_file);
    if target.exists() && !force {
        return Ok(SeedDb::Kept);
    }
    let bytes =
        std::fs::read(&source).with_context(|| format!("cannot read {}", source.display()))?;
    create_parent(&target)?;
    write_file_atomic(
        &target,
        &[source.as_path()],
        WriteOptions {
            force: true,
            private: true,
        },
        |w| w.write_all(&bytes),
    )?;
    Ok(SeedDb::Copied)
}

/// Refuses to write over an existing key file unless `force`, in the front ends' words.
fn refuse_existing(key_file: &Path, force: bool) -> Result<()> {
    if key_file.exists() && !force {
        anyhow::bail!(
            "{} already has a key file; choose to replace the existing keys to write new ones",
            key_file.display()
        );
    }
    Ok(())
}

/// An error as the front ends show it: advice that names CLI commands points at Setup instead.
pub fn for_front_ends(err: &anyhow::Error) -> String {
    let text = format!("{err:#}");
    text.replace(
        "run `citrustool keys derive <dump-dir>` or `citrustool keys import <file>` first",
        "open Keys and seeds in the CitrusTool menu to put your console's keys in place",
    )
}

fn create_parent(target: &Path) -> Result<()> {
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    Ok(())
}

/// Derives the keys of the console dump folder `dump` into `key_file` and copies its
/// `seeddb.bin` next to it. An existing key file (or seed file) is replaced only with `force`.
pub fn derive_from_dump(dump: &Path, key_file: &Path, force: bool) -> Result<Outcome> {
    refuse_existing(key_file, force)?;
    create_parent(key_file)?;
    let count = crate::keys_cmd::derive_into(dump, key_file, force)?;
    let mut text = format!("Derived {count} keys into {}.\n", key_file.display());
    // the keys are written: a seed file that cannot be copied is told, not an error
    text += &match install_seeddb(dump, key_file, force) {
        Ok(SeedDb::Copied) => "Copied seeddb.bin next to it.\n".to_string(),
        Ok(SeedDb::Kept) => "Kept the seeddb.bin that was already there.\n".to_string(),
        Ok(SeedDb::NotInDump) => {
            "The dump has no seeddb.bin (only needed for seed-encrypted titles).\n".to_string()
        }
        Err(err) => format!("Could not copy seeddb.bin: {err:#}\n"),
    };
    Ok(Outcome {
        text,
        ..Outcome::default()
    })
}

/// Imports the Azahar or Citra key file `file` into `key_file`; an existing key file is replaced
/// only with `force`.
pub fn import_key_file(file: &Path, key_file: &Path, force: bool) -> Result<Outcome> {
    refuse_existing(key_file, force)?;
    create_parent(key_file)?;
    let (warnings, count) = crate::keys_cmd::import_into(file, key_file, force)?;
    Ok(Outcome {
        text: format!(
            "{warnings}Imported {count} keys into {}.\n",
            key_file.display()
        ),
        ..Outcome::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use citrus_core::keys::{KeyFileFormat, write_key_file};
    use citrus_core::test_support::ncch::dummy_keys;

    #[test]
    fn importing_writes_the_key_file_once() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("aes_keys.txt");
        std::fs::write(
            &source,
            write_key_file(&dummy_keys(), KeyFileFormat::Azahar),
        )
        .unwrap();
        let target = dir.path().join("cfg").join("keys.txt");
        assert_eq!(keys_ready(&target), None);
        let outcome = import_key_file(&source, &target, false).unwrap();
        let n = keys_ready(&target).expect("keys after the import");
        assert!(n > 0);
        assert!(
            outcome.text.contains(&format!("Imported {n} keys into")),
            "{}",
            outcome.text
        );
        assert!(
            import_key_file(&source, &target, false).is_err(),
            "no silent overwrite"
        );
        assert!(import_key_file(&source, &target, true).is_ok());
    }

    #[test]
    fn seeddb_comes_along_without_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let dump = dir.path().join("dump");
        std::fs::create_dir(&dump).unwrap();
        let target = dir.path().join("cfg").join("keys.txt");
        assert_eq!(
            install_seeddb(&dump, &target, false).unwrap(),
            SeedDb::NotInDump
        );
        std::fs::write(dump.join("seeddb.bin"), [1u8; 16]).unwrap();
        assert_eq!(
            install_seeddb(&dump, &target, false).unwrap(),
            SeedDb::Copied
        );
        assert!(seeddb_ready(&target));
        std::fs::write(dump.join("seeddb.bin"), [2u8; 16]).unwrap();
        assert_eq!(install_seeddb(&dump, &target, false).unwrap(), SeedDb::Kept);
        assert_eq!(
            std::fs::read(dir.path().join("cfg/seeddb.bin")).unwrap(),
            [1u8; 16]
        );
        assert_eq!(
            install_seeddb(&dump, &target, true).unwrap(),
            SeedDb::Copied
        );
    }

    #[test]
    fn an_existing_key_file_is_refused_in_plain_words() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("aes_keys.txt");
        std::fs::write(
            &source,
            write_key_file(&dummy_keys(), KeyFileFormat::Azahar),
        )
        .unwrap();
        let target = dir.path().join("keys.txt");
        std::fs::write(&target, "").unwrap();
        let err = format!(
            "{:#}",
            import_key_file(&source, &target, false).unwrap_err()
        );
        assert!(err.contains("already has a key file"), "{err}");
        assert!(!err.contains("--force"), "{err}");
    }

    #[test]
    fn cli_advice_becomes_setup_advice() {
        let err = anyhow::anyhow!(
            "no key file at /k/keys.txt; run `citrustool keys derive <dump-dir>` or `citrustool keys import <file>` first"
        );
        assert_eq!(
            for_front_ends(&err),
            "no key file at /k/keys.txt; open Keys and seeds in the CitrusTool menu to put your console's keys in place"
        );
        let other = anyhow::anyhow!("something else");
        assert_eq!(for_front_ends(&other), "something else");
    }

    #[test]
    fn a_folder_that_is_no_dump_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("cfg").join("keys.txt");
        assert!(derive_from_dump(dir.path(), &target, false).is_err());
        assert!(!target.exists());
    }
}
