//! Hash checks of an NCCH's regions.

use std::fmt;

use crate::error::{ReadError, names};
use crate::formats::FormatError;
use crate::io::{ReadAt, sha256_range};
use crate::keys::KeyName;
use crate::reader::NcchReader;
use crate::reader::ncch::Slot;

/// The region a [`HashCheck`] covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckedRegion {
    ExHeader,
    Logo,
    ExeFsSuperblock,
    ExeFsFile(String),
    RomFsSuperblock,
}

impl fmt::Display for CheckedRegion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CheckedRegion::ExHeader => f.write_str("ExHeader"),
            CheckedRegion::Logo => f.write_str("logo"),
            CheckedRegion::ExeFsSuperblock => f.write_str("ExeFS superblock"),
            CheckedRegion::ExeFsFile(name) => write!(f, "ExeFS {name}"),
            CheckedRegion::RomFsSuperblock => f.write_str("RomFS superblock"),
        }
    }
}

/// The result of one hash check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckOutcome {
    Good,
    /// The hash does not match; `suspect` names the key that decrypted the region, if any.
    Bad {
        suspect: Vec<KeyName>,
    },
    /// The region could not be read because keys are missing.
    Locked {
        missing: Vec<KeyName>,
    },
    /// The region could not be read because the key set's seed for the title fails its check.
    WrongSeed {
        title_id: u64,
    },
}

impl fmt::Display for CheckOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CheckOutcome::Good => f.write_str("good"),
            CheckOutcome::Bad { suspect } if suspect.is_empty() => f.write_str("BAD"),
            CheckOutcome::Bad { suspect } => {
                write!(f, "BAD (wrong {} or a damaged file)", names(suspect))
            }
            CheckOutcome::Locked { missing } => write!(f, "locked (missing {})", names(missing)),
            CheckOutcome::WrongSeed { title_id } => write!(
                f,
                "locked (the seed for {title_id:016X} does not belong to this title)"
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HashCheck {
    pub region: CheckedRegion,
    pub outcome: CheckOutcome,
}

/// Turns a hash comparison into an outcome: missing keys lock the check, a mismatch is `Bad`
/// with the key to suspect, other errors return.
fn outcome(
    suspect: Vec<KeyName>,
    compared: Result<bool, ReadError>,
) -> Result<CheckOutcome, ReadError> {
    match compared {
        Ok(true) => Ok(CheckOutcome::Good),
        Ok(false) => Ok(CheckOutcome::Bad { suspect }),
        Err(ReadError::MissingKeys { keys }) => Ok(CheckOutcome::Locked { missing: keys }),
        Err(ReadError::WrongSeed { title_id }) => Ok(CheckOutcome::WrongSeed { title_id }),
        Err(ReadError::WrongKey { keys, .. }) => Ok(CheckOutcome::Bad { suspect: keys }),
        Err(ReadError::Format(FormatError::HashMismatch { .. })) => {
            Ok(CheckOutcome::Bad { suspect: vec![] })
        }
        Err(err) => Err(err),
    }
}

/// Checks every hash of the NCCH: ExHeader, logo, ExeFS superblock, each ExeFS file and the
/// RomFS superblock, in that order. Absent regions are left out.
pub fn check_ncch<S: ReadAt>(ncch: &NcchReader<S>) -> Result<Vec<HashCheck>, ReadError> {
    let header = ncch.header();
    let (original, method) = (ncch.suspect(Slot::Original), ncch.suspect(Slot::Method));
    let mut checks = Vec::new();
    let mut push = |region, suspect: &[KeyName], compared| -> Result<(), ReadError> {
        checks.push(HashCheck {
            region,
            outcome: outcome(suspect.to_vec(), compared)?,
        });
        Ok(())
    };
    if header.exheader_size > 0 {
        // exheader() verifies the hash itself and reports a mismatch as an error.
        push(
            CheckedRegion::ExHeader,
            &original,
            ncch.exheader().map(|_| true),
        )?;
    }
    if let Some(logo) = ncch.logo()? {
        let compared =
            sha256_range(&logo, 0, logo.len(), "NCCH logo").map(|hash| hash == header.logo_hash);
        push(CheckedRegion::Logo, &[], compared)?;
    }
    if header.exefs.is_present() {
        match ncch.exefs() {
            Err(err) => push(CheckedRegion::ExeFsSuperblock, &original, Err(err))?,
            Ok(None) => {}
            Ok(Some(exefs)) => {
                let compared = exefs
                    .sha256(0..header.exefs.hash_size)
                    .map(|hash| hash == header.exefs_hash);
                push(CheckedRegion::ExeFsSuperblock, &original, compared)?;
                for entry in &exefs.header().entries {
                    let compared = exefs.file(entry).and_then(|file| {
                        sha256_range(&file, 0, file.len(), "ExeFS file")
                            .map(|hash| hash == entry.hash)
                    });
                    let suspect = if entry.uses_original_key() {
                        &original
                    } else {
                        &method
                    };
                    push(
                        CheckedRegion::ExeFsFile(entry.name.clone()),
                        suspect,
                        compared,
                    )?;
                }
            }
        }
    }
    if header.romfs.is_present() {
        let compared = ncch.romfs().and_then(|romfs| {
            let romfs = romfs.expect("the header has a RomFS");
            sha256_range(&romfs, 0, header.romfs.hash_size, "NCCH RomFS")
                .map(|hash| hash == header.romfs_hash)
        });
        push(CheckedRegion::RomFsSuperblock, &method, compared)?;
    }
    Ok(checks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::{AesKey, KeyKind, KeyName, KeySet};
    use crate::reader::NcchReader;
    use crate::test_support::ncch::{NcchSpec, build_ncch_spec, dummy_keys, dummy_keys_without};

    fn x(slot: u8) -> KeyName {
        KeyName::Slot {
            slot,
            kind: KeyKind::X,
        }
    }

    fn outcomes(keys: &KeySet) -> Vec<(String, CheckOutcome)> {
        let ncch = build_ncch_spec(&NcchSpec::sample_cxi(), &dummy_keys());
        check_ncch(&NcchReader::open(&ncch[..], keys).unwrap())
            .unwrap()
            .into_iter()
            .map(|check| (check.region.to_string(), check.outcome))
            .collect()
    }

    #[test]
    fn all_hashes_of_a_good_ncch_check_out() {
        let names: Vec<_> = outcomes(&dummy_keys())
            .into_iter()
            .inspect(|(_, outcome)| assert_eq!(*outcome, CheckOutcome::Good))
            .map(|(name, _)| name)
            .collect();
        assert_eq!(
            names,
            [
                "ExHeader",
                "logo",
                "ExeFS superblock",
                "ExeFS .code",
                "ExeFS banner",
                "ExeFS icon",
                "RomFS superblock"
            ]
        );
    }

    #[test]
    fn wrong_key_x_fails_the_hash_checks() {
        let mut keys = dummy_keys();
        keys.insert(x(0x25), AesKey::from_bytes([0x99; 16]))
            .unwrap();
        let bad: Vec<_> = outcomes(&keys)
            .into_iter()
            .filter(|(_, outcome)| matches!(outcome, CheckOutcome::Bad { .. }))
            .map(|(name, outcome)| (name, outcome.to_string()))
            .collect();
        let suspect = "BAD (wrong slot0x25KeyX or a damaged file)".to_string();
        assert_eq!(
            bad,
            [
                ("ExeFS .code".to_string(), suspect.clone()),
                ("RomFS superblock".to_string(), suspect)
            ]
        );
    }

    #[test]
    fn wrong_original_key_fails_its_checks_and_names_the_slot() {
        let mut keys = dummy_keys();
        keys.insert(x(0x2C), AesKey::from_bytes([0x99; 16]))
            .unwrap();
        let got: Vec<_> = outcomes(&keys)
            .into_iter()
            .map(|(name, outcome)| format!("{name}: {outcome}"))
            .collect();
        assert_eq!(
            got,
            [
                "ExHeader: BAD (wrong slot0x2CKeyX or a damaged file)",
                "logo: good",
                "ExeFS superblock: BAD (wrong slot0x2CKeyX or a damaged file)",
                "RomFS superblock: good",
            ]
        );
    }

    #[test]
    fn missing_method_key_reports_locked_checks() {
        let locked = CheckOutcome::Locked {
            missing: vec![x(0x25)],
        };
        let got = outcomes(&dummy_keys_without(&[x(0x25)]));
        assert_eq!(
            got.iter()
                .filter(|(_, outcome)| *outcome == locked)
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>(),
            ["ExeFS .code", "RomFS superblock"]
        );
        assert_eq!(locked.to_string(), "locked (missing slot0x25KeyX)");
    }
}
