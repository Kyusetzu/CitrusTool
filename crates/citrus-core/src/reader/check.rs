//! Hash checks of an NCCH's regions.

use std::fmt;

use sha2::{Digest, Sha256};

use crate::error::{ReadError, names};
use crate::io::{ReadAt, sha256_range};
use crate::keys::KeyName;
use crate::reader::NcchReader;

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
    Bad,
    /// The region could not be read because keys are missing.
    Locked {
        missing: Vec<KeyName>,
    },
}

impl fmt::Display for CheckOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CheckOutcome::Good => f.write_str("good"),
            CheckOutcome::Bad => f.write_str("BAD"),
            CheckOutcome::Locked { missing } => write!(f, "locked (missing {})", names(missing)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HashCheck {
    pub region: CheckedRegion,
    pub outcome: CheckOutcome,
}

/// Turns a hash comparison into an outcome; missing keys lock the check, other errors return.
fn outcome(compared: Result<bool, ReadError>) -> Result<CheckOutcome, ReadError> {
    match compared {
        Ok(true) => Ok(CheckOutcome::Good),
        Ok(false) => Ok(CheckOutcome::Bad),
        Err(ReadError::MissingKeys { keys }) => Ok(CheckOutcome::Locked { missing: keys }),
        Err(err) => Err(err),
    }
}

/// Checks every hash of the NCCH: ExHeader, logo, ExeFS superblock, each ExeFS file and the
/// RomFS superblock, in that order. Absent regions are left out.
pub fn check_ncch<S: ReadAt>(ncch: &NcchReader<S>) -> Result<Vec<HashCheck>, ReadError> {
    let header = ncch.header();
    let mut checks = Vec::new();
    let mut push = |region, compared| -> Result<(), ReadError> {
        checks.push(HashCheck {
            region,
            outcome: outcome(compared)?,
        });
        Ok(())
    };
    if header.exheader_size > 0 {
        let compared = ncch.exheader().map(|exheader| {
            let exheader = exheader.expect("the header has an ExHeader");
            Sha256::digest(&exheader[..header.exheader_size as usize])[..] == header.exheader_hash
        });
        push(CheckedRegion::ExHeader, compared)?;
    }
    if let Some(logo) = ncch.logo()? {
        let compared =
            sha256_range(&logo, 0, logo.len(), "NCCH logo").map(|hash| hash == header.logo_hash);
        push(CheckedRegion::Logo, compared)?;
    }
    if header.exefs.is_present() {
        match ncch.exefs() {
            Err(ReadError::MissingKeys { keys }) => {
                push(
                    CheckedRegion::ExeFsSuperblock,
                    Err(ReadError::MissingKeys { keys }),
                )?;
            }
            Err(err) => return Err(err),
            Ok(None) => {}
            Ok(Some(exefs)) => {
                let compared = exefs
                    .sha256(0..header.exefs.hash_size)
                    .map(|hash| hash == header.exefs_hash);
                push(CheckedRegion::ExeFsSuperblock, compared)?;
                for entry in &exefs.header().entries {
                    let compared = exefs.file(entry).and_then(|file| {
                        sha256_range(&file, 0, file.len(), "ExeFS file")
                            .map(|hash| hash == entry.hash)
                    });
                    push(CheckedRegion::ExeFsFile(entry.name.clone()), compared)?;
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
        push(CheckedRegion::RomFsSuperblock, compared)?;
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
            .filter(|(_, outcome)| *outcome == CheckOutcome::Bad)
            .map(|(name, _)| name)
            .collect();
        assert_eq!(bad, ["ExeFS .code", "RomFS superblock"]);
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
