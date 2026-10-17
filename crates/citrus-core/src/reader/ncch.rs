//! Reading the regions of an NCCH, decrypted with the right key for each byte.
//!
//! Key routing (secure crypto): keyslot 0 (KeyX 0x2C + the header's KeyY) decrypts the ExHeader,
//! the ExeFS header and the ExeFS files `icon` and `banner`; keyslot 1 (the method's KeyX) decrypts
//! the exact byte ranges of every other ExeFS file and the RomFS. Header, logo and plain region are
//! never encrypted.

use std::ops::Range;

use sha2::{Digest, Sha256};

use crate::decrypt::{CtrReader, Decrypted, KeyMap, RegionReader};
use crate::error::ReadError;
use crate::formats::FormatError;
use crate::formats::exefs::{EXEFS_HEADER_LEN, ExeFsEntry, ExeFsHeader};
use crate::formats::ncch::{NcchCrypto, NcchHeader, NcchRegion, NcchSection, secure_key_x_slot};
use crate::io::{ReadAt, Window, read_bounded, sha256_range};
use crate::keys::{AesKey, KeyKind, KeyName, KeySet, scramble};

const HEADER_LEN: u64 = 0x200;
const EXHEADER_HASHED_LEN: u64 = 0x400;

fn key_x(slot: u8) -> KeyName {
    KeyName::Slot {
        slot,
        kind: KeyKind::X,
    }
}

/// How the regions of an NCCH are read.
#[derive(Debug)]
enum Access {
    /// The NoCrypto flag is set.
    Plain,
    /// The flags say encrypted, but the data is plaintext (decrypted by another tool).
    Stripped,
    /// A crypto mode this version cannot read.
    Unsupported(FormatError),
    /// Encrypted with the normal keys of keyslot 0 and keyslot 1.
    Keyed { key0: SlotKey, key1: SlotKey },
}

/// The normal key of one keyslot, or what the key set lacks to derive it, and the key names to
/// suspect when a region decrypted with it fails its hash.
#[derive(Debug, Clone)]
pub(crate) struct SlotKey {
    pub(crate) key: Option<AesKey>,
    pub(crate) missing: Vec<KeyName>,
    pub(crate) suspect: Vec<KeyName>,
    /// The title whose seed in the key set fails the seed check; the slot then has no key.
    pub(crate) wrong_seed: Option<u64>,
}

/// Why keyslot 1 of an ExeFS cannot be used.
#[derive(Debug, Clone)]
enum Unavailable {
    Missing(Vec<KeyName>),
    WrongSeed(u64),
}

impl Unavailable {
    fn error(&self) -> ReadError {
        match self {
            Unavailable::Missing(keys) => ReadError::MissingKeys { keys: keys.clone() },
            Unavailable::WrongSeed(title_id) => ReadError::WrongSeed {
                title_id: *title_id,
            },
        }
    }
}

/// What reading an NCCH takes, from its header and a key set.
#[derive(Debug, Clone)]
pub(crate) enum NcchKeyState {
    /// The NoCrypto flag is set.
    Plain,
    Keyed {
        key0: SlotKey,
        key1: SlotKey,
    },
    /// A mode or seed that cannot be used.
    Bad(FormatError),
}

/// The one place that turns an NCCH header and `keys` into its two normal keys, with ctrtool's
/// rules (`NcchProcess.cpp`):
/// - fixed key: zero for applications; for system titles (partition ID bit 0x10_0000_0000) the
///   `ncchFixedSystemKey` from the key set, the same key for both keyslots;
/// - secure: keyslot 0 = KeyX 0x2C + the header's KeyY; keyslot 1 = the method's KeyX + the same
///   KeyY, or for seed crypto SHA-256(KeyY ‖ seed)[0..16], after the seed passed its check
///   (SHA-256(seed ‖ program ID LE)[0..4] = header 0x114).
pub(crate) fn ncch_key_state(header: &NcchHeader, keys: &KeySet) -> NcchKeyState {
    let fixed = |key: Option<AesKey>, missing: Vec<KeyName>, suspect: Vec<KeyName>| {
        let slot = SlotKey {
            key,
            missing,
            suspect,
            wrong_seed: None,
        };
        NcchKeyState::Keyed {
            key0: slot.clone(),
            key1: slot,
        }
    };
    match header.crypto() {
        NcchCrypto::None => NcchKeyState::Plain,
        NcchCrypto::FixedKey { system: false } => {
            fixed(Some(AesKey::from_bytes([0; 16])), vec![], vec![])
        }
        NcchCrypto::FixedKey { system: true } => match keys.get(KeyName::FixedSystem) {
            Some(key) => fixed(Some(key.clone()), vec![], vec![KeyName::FixedSystem]),
            None => fixed(None, vec![KeyName::FixedSystem], vec![KeyName::FixedSystem]),
        },
        NcchCrypto::Secure { method, seeded } => {
            let Some(slot) = secure_key_x_slot(method) else {
                return NcchKeyState::Bad(FormatError::UnsupportedCrypto { method });
            };
            let x0 = keys.get(key_x(0x2C));
            let key0 = SlotKey {
                key: x0.map(|x| scramble(x, &header.key_y)),
                missing: if x0.is_none() {
                    vec![key_x(0x2C)]
                } else {
                    vec![]
                },
                suspect: vec![key_x(0x2C)],
                wrong_seed: None,
            };
            let mut missing1 = Vec::new();
            let mut wrong_seed = None;
            let mut suspect1 = vec![key_x(slot)];
            let y1 = if seeded {
                let name = KeyName::Seed {
                    title_id: header.program_id,
                };
                suspect1.push(name);
                match keys.get(name) {
                    None => {
                        missing1.push(name);
                        None
                    }
                    Some(seed) => {
                        let mut check = Sha256::new();
                        check.update(seed.as_bytes());
                        check.update(header.program_id.to_le_bytes());
                        if check.finalize()[..4] != header.seed_check {
                            // never used: keyslot 1 stays locked, keyslot 0 still reads
                            wrong_seed = Some(header.program_id);
                            None
                        } else {
                            let mut y = Sha256::new();
                            y.update(header.key_y.as_bytes());
                            y.update(seed.as_bytes());
                            let y: [u8; 32] = y.finalize().into();
                            Some(AesKey::from_bytes(y[..16].try_into().expect("16 bytes")))
                        }
                    }
                }
            } else {
                Some(header.key_y.clone())
            };
            let x1 = keys.get(key_x(slot));
            if x1.is_none() {
                missing1.insert(0, key_x(slot));
            }
            let key1 = SlotKey {
                key: match (x1, &y1) {
                    (Some(x), Some(y)) => Some(scramble(x, y)),
                    _ => None,
                },
                missing: missing1,
                suspect: suspect1,
                wrong_seed,
            };
            NcchKeyState::Keyed { key0, key1 }
        }
    }
}

/// The key a region is decrypted with.
#[derive(Clone, Copy)]
pub(crate) enum Slot {
    Original,
    Method,
}

/// An NCCH whose regions can be read decrypted.
#[derive(Debug)]
pub struct NcchReader<S> {
    source: S,
    header: NcchHeader,
    access: Access,
}

impl<S: ReadAt> NcchReader<S> {
    /// Opens the NCCH in `source`. A missing key never fails here: only reading a region that
    /// needs it does.
    pub fn open(source: S, keys: &KeySet) -> Result<NcchReader<S>, ReadError> {
        let header = NcchHeader::parse(&read_bounded(
            &source,
            0,
            HEADER_LEN,
            HEADER_LEN,
            "NCCH header",
        )?)?;
        if header.content_size > source.len() {
            return Err(FormatError::OutOfBounds {
                what: "NCCH content",
            }
            .into());
        }
        let access = if header.crypto() == NcchCrypto::None {
            Access::Plain
        } else if is_stripped(&source, &header)? {
            Access::Stripped
        } else {
            match ncch_key_state(&header, keys) {
                NcchKeyState::Plain => Access::Plain,
                NcchKeyState::Keyed { key0, key1 } => Access::Keyed { key0, key1 },
                NcchKeyState::Bad(err) => Access::Unsupported(err),
            }
        };
        Ok(NcchReader {
            source,
            header,
            access,
        })
    }

    pub fn header(&self) -> &NcchHeader {
        &self.header
    }

    /// The NCCH as stored (regions still encrypted); header, logo, plain region and the gaps
    /// between regions are plaintext.
    pub fn source(&self) -> &S {
        &self.source
    }

    /// The flags say encrypted, but the data is already plaintext.
    pub fn is_stripped(&self) -> bool {
        matches!(self.access, Access::Stripped)
    }

    /// The title whose seed in the key set fails this NCCH's seed check, if so; keyslot 1 is then
    /// locked.
    pub fn wrong_seed(&self) -> Option<u64> {
        match &self.access {
            Access::Keyed { key1, .. } => key1.wrong_seed,
            _ => None,
        }
    }

    /// The key names (KeyX, seed, system fixed key) reading this NCCH needs but the key set lacks.
    pub fn missing_keys(&self) -> Vec<KeyName> {
        let Access::Keyed { key0, key1 } = &self.access else {
            return vec![];
        };
        let mut missing = key0.missing.clone();
        for name in &key1.missing {
            if !missing.contains(name) {
                missing.push(*name);
            }
        }
        missing
    }

    pub fn logo(&self) -> Result<Option<Window<&S>>, ReadError> {
        self.plain_window(self.header.logo, "NCCH logo")
    }

    pub fn plain_region(&self) -> Result<Option<Window<&S>>, ReadError> {
        self.plain_window(self.header.plain, "NCCH plain region")
    }

    /// The ExHeader and its access descriptor (0x800 bytes), decrypted.
    pub fn exheader(&self) -> Result<Option<Vec<u8>>, ReadError> {
        let Some(range) = self.header.exheader_region() else {
            return Ok(None);
        };
        let region = NcchRegion {
            offset: range.start,
            size: range.end - range.start,
            hash_size: 0,
        };
        let reader = self.region(
            region,
            NcchSection::ExHeader,
            Slot::Original,
            "NCCH ExHeader",
        )?;
        let exheader = read_bounded(&reader, 0, region.size, region.size, "NCCH ExHeader")?;
        let hashed = &exheader[..self.header.exheader_size as usize];
        if Sha256::digest(hashed)[..] != self.header.exheader_hash {
            return Err(self.mismatch(Slot::Original, "NCCH ExHeader"));
        }
        Ok(Some(exheader))
    }

    /// The RomFS region, decrypted with keyslot 1.
    pub fn romfs(&self) -> Result<Option<RegionReader<'_, S>>, ReadError> {
        if !self.header.romfs.is_present() {
            return Ok(None);
        }
        self.region(
            self.header.romfs,
            NcchSection::RomFs,
            Slot::Method,
            "NCCH RomFS",
        )
        .map(Some)
    }

    /// The ExeFS: header and `icon`/`banner` with keyslot 0, the exact byte ranges of every
    /// other file with keyslot 1, everything else (padding) with keyslot 0.
    pub fn exefs(&self) -> Result<Option<ExeFsReader<'_, S>>, ReadError> {
        let region = self.header.exefs;
        if !region.is_present() {
            return Ok(None);
        }
        let key0 = self.key(Slot::Original)?;
        let (key1, key1_missing) = match self.key(Slot::Method) {
            Ok(key) => (key, None),
            Err(ReadError::MissingKeys { keys }) => (None, Some(Unavailable::Missing(keys))),
            Err(ReadError::WrongSeed { title_id }) => {
                (None, Some(Unavailable::WrongSeed(title_id)))
            }
            Err(err) => return Err(err),
        };
        if region.size < EXEFS_HEADER_LEN {
            return Err(FormatError::TooShort {
                what: "ExeFS header",
                needed: EXEFS_HEADER_LEN as usize,
                actual: region.size as usize,
            }
            .into());
        }
        let header_reader = self.region_with(
            region,
            NcchSection::ExeFs,
            key0.clone().map(KeyMap::new),
            "NCCH ExeFS",
        )?;
        let header_bytes = read_bounded(
            &header_reader,
            0,
            EXEFS_HEADER_LEN,
            EXEFS_HEADER_LEN,
            "ExeFS header",
        )?;
        // The superblock hash normally covers exactly this header: check it before trusting it.
        if region.hash_size == EXEFS_HEADER_LEN
            && Sha256::digest(&header_bytes)[..] != self.header.exefs_hash
        {
            return Err(self.mismatch(Slot::Original, "NCCH ExeFS"));
        }
        let header = ExeFsHeader::parse(&header_bytes)?;
        if header.data_end() > region.size {
            return Err(FormatError::OutOfBounds { what: "ExeFS file" }.into());
        }
        let method_ranges: Vec<Range<u64>> = header
            .entries
            .iter()
            .filter(|entry| !entry.uses_original_key())
            .map(ExeFsEntry::data_range)
            .collect();
        let keys = match key0 {
            None => None,
            Some(key0) => {
                let mut keys = KeyMap::new(key0);
                if let Some(key1) = &key1 {
                    for range in &method_ranges {
                        keys.insert(range.clone(), key1.clone())?;
                    }
                }
                Some(keys)
            }
        };
        Ok(Some(ExeFsReader {
            region: self.region_with(region, NcchSection::ExeFs, keys, "NCCH ExeFS")?,
            header,
            method_ranges,
            key1_missing,
        }))
    }

    /// The key name to suspect when a region decrypted with `slot` fails its hash; empty when
    /// the region was not decrypted.
    pub(crate) fn suspect(&self, slot: Slot) -> Vec<KeyName> {
        match (&self.access, slot) {
            (Access::Keyed { key0, .. }, Slot::Original) => key0.suspect.clone(),
            (Access::Keyed { key1, .. }, Slot::Method) => key1.suspect.clone(),
            _ => vec![],
        }
    }

    /// The error for a region whose hash does not match after reading it with `slot`.
    fn mismatch(&self, slot: Slot, what: &'static str) -> ReadError {
        let keys = self.suspect(slot);
        if keys.is_empty() {
            FormatError::HashMismatch { what }.into()
        } else {
            ReadError::WrongKey { what, keys }
        }
    }

    fn plain_window(
        &self,
        region: NcchRegion,
        what: &'static str,
    ) -> Result<Option<Window<&S>>, ReadError> {
        if !region.is_present() {
            return Ok(None);
        }
        Ok(Some(Window::new(
            &self.source,
            region.offset,
            region.size,
            what,
        )?))
    }

    /// The key of `slot`, or the error that says why there is none.
    fn key(&self, slot: Slot) -> Result<Option<AesKey>, ReadError> {
        match &self.access {
            Access::Plain | Access::Stripped => Ok(None),
            Access::Unsupported(err) => Err(err.clone().into()),
            Access::Keyed { key0, key1 } => {
                let slot_key = match slot {
                    Slot::Original => key0,
                    Slot::Method => key1,
                };
                match (&slot_key.key, slot_key.wrong_seed) {
                    (Some(key), _) => Ok(Some(key.clone())),
                    (None, Some(title_id)) => Err(ReadError::WrongSeed { title_id }),
                    (None, None) => Err(ReadError::MissingKeys {
                        keys: slot_key.missing.clone(),
                    }),
                }
            }
        }
    }

    /// `region` decrypted with the key of `slot` everywhere.
    fn region(
        &self,
        region: NcchRegion,
        section: NcchSection,
        slot: Slot,
        what: &'static str,
    ) -> Result<RegionReader<'_, S>, ReadError> {
        let key = self.key(slot)?;
        self.region_with(region, section, key.map(KeyMap::new), what)
    }

    /// `region` decrypted with `keys`, or plaintext when `keys` is `None`.
    fn region_with(
        &self,
        region: NcchRegion,
        section: NcchSection,
        keys: Option<KeyMap>,
        what: &'static str,
    ) -> Result<RegionReader<'_, S>, ReadError> {
        let window = Window::new(&self.source, region.offset, region.size, what)?;
        Ok(match keys {
            None => Decrypted::Plain(window),
            Some(keys) => {
                Decrypted::Ctr(CtrReader::new(window, keys, self.header.counter(section)))
            }
        })
    }
}

/// The files of an ExeFS, each decrypted with its own key.
#[derive(Debug)]
pub struct ExeFsReader<'a, S> {
    region: RegionReader<'a, S>,
    header: ExeFsHeader,
    /// Byte ranges that need keyslot 1.
    method_ranges: Vec<Range<u64>>,
    /// The missing key name, when keyslot 1 is not available.
    key1_missing: Option<Unavailable>,
}

impl<'a, S: ReadAt> ExeFsReader<'a, S> {
    pub fn header(&self) -> &ExeFsHeader {
        &self.header
    }

    /// The decrypted data of `entry`.
    pub fn file(&self, entry: &ExeFsEntry) -> Result<Window<&RegionReader<'a, S>>, ReadError> {
        let range = entry.data_range();
        self.guard(&range)?;
        Ok(Window::new(
            &self.region,
            range.start,
            range.end - range.start,
            "ExeFS file",
        )?)
    }

    /// SHA-256 of `range` of the decrypted ExeFS (header included).
    pub fn sha256(&self, range: Range<u64>) -> Result<[u8; 32], ReadError> {
        self.guard(&range)?;
        sha256_range(
            &self.region,
            range.start,
            range.end - range.start,
            "NCCH ExeFS",
        )
    }

    /// `range` of the decrypted ExeFS (header included), at most `cap` bytes.
    pub fn read_range(&self, range: Range<u64>, cap: u64) -> Result<Vec<u8>, ReadError> {
        self.guard(&range)?;
        read_bounded(
            &self.region,
            range.start,
            range.end - range.start,
            cap,
            "NCCH ExeFS",
        )
    }

    /// Fails with `MissingKeys` when `range` needs keyslot 1 and it is not available.
    fn guard(&self, range: &Range<u64>) -> Result<(), ReadError> {
        if let Some(unavailable) = &self.key1_missing {
            if self
                .method_ranges
                .iter()
                .any(|method| range.start < method.end && method.start < range.end)
            {
                return Err(unavailable.error());
            }
        }
        Ok(())
    }
}

/// ctrtool's heuristic, extended to NCCHs without an ExHeader: an NCCH whose raw ExHeader (or,
/// without one, raw ExeFS or RomFS superblock) matches the header's hash is plaintext.
fn is_stripped<S: ReadAt>(source: &S, header: &NcchHeader) -> Result<bool, ReadError> {
    if u64::from(header.exheader_size) == EXHEADER_HASHED_LEN {
        let raw = read_bounded(
            source,
            HEADER_LEN,
            EXHEADER_HASHED_LEN,
            EXHEADER_HASHED_LEN,
            "NCCH ExHeader",
        )?;
        return Ok(Sha256::digest(&raw)[..] == header.exheader_hash);
    }
    for (region, hash, what) in [
        (header.exefs, header.exefs_hash, "NCCH ExeFS"),
        (header.romfs, header.romfs_hash, "NCCH RomFS"),
    ] {
        if region.is_present() && region.hash_size > 0 {
            return Ok(sha256_range(source, region.offset, region.hash_size, what)? == hash);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ReadError;
    use crate::formats::FormatError;
    use crate::io::ReadAt;
    use crate::keys::{AesKey, KeyKind, KeyName, KeySet};
    use crate::reader::{CheckOutcome, check_ncch};
    use crate::test_support::ncch::{NcchSpec, build_ncch_spec, dummy_keys, dummy_keys_without};

    fn x(slot: u8) -> KeyName {
        KeyName::Slot {
            slot,
            kind: KeyKind::X,
        }
    }

    fn read_all(reader: &impl ReadAt) -> Vec<u8> {
        let mut buf = vec![0u8; reader.len() as usize];
        reader.read_exact_at(0, &mut buf).unwrap();
        buf
    }

    #[test]
    fn seven_x_regions_decrypt_with_the_split_keys() {
        let spec = NcchSpec::sample_cxi();
        let ncch = build_ncch_spec(&spec, &dummy_keys());
        let reader = NcchReader::open(&ncch[..], &dummy_keys()).unwrap();
        assert_eq!(reader.exheader().unwrap(), spec.exheader);
        assert_eq!(read_all(&reader.romfs().unwrap().unwrap()), spec.romfs);
        assert_eq!(read_all(&reader.logo().unwrap().unwrap()), spec.logo);
        assert_eq!(
            read_all(&reader.plain_region().unwrap().unwrap()),
            spec.plain
        );
        assert!(reader.missing_keys().is_empty() && !reader.is_stripped());
    }

    #[test]
    fn manual_cfa_counters_use_the_partition_id() {
        // partition ID 0005… differs from program ID 0004…; a program-ID counter would garble the RomFS
        let spec = NcchSpec::sample_cfa();
        let ncch = build_ncch_spec(&spec, &dummy_keys());
        let reader = NcchReader::open(&ncch[..], &dummy_keys()).unwrap();
        assert_eq!(read_all(&reader.romfs().unwrap().unwrap()), spec.romfs);
        assert_eq!(reader.exheader().unwrap(), None);
    }

    #[test]
    fn new_3ds_methods_use_slots_0x18_and_0x1b() {
        for method in [0x0A, 0x0B] {
            let spec = NcchSpec {
                method,
                ..NcchSpec::sample_cxi()
            };
            let ncch = build_ncch_spec(&spec, &dummy_keys());
            let reader = NcchReader::open(&ncch[..], &dummy_keys()).unwrap();
            assert_eq!(
                read_all(&reader.romfs().unwrap().unwrap()),
                spec.romfs,
                "method {method:#04x}"
            );
        }
    }

    #[test]
    fn missing_method_key_locks_only_its_regions() {
        let ncch = build_ncch_spec(&NcchSpec::sample_cxi(), &dummy_keys());
        let reader = NcchReader::open(&ncch[..], &dummy_keys_without(&[x(0x25)])).unwrap();
        assert!(reader.exheader().unwrap().is_some());
        assert_eq!(reader.missing_keys(), [x(0x25)]);
        assert!(
            matches!(reader.romfs(), Err(ReadError::MissingKeys { keys }) if keys == [x(0x25)])
        );
    }

    #[test]
    fn missing_original_key_locks_the_exheader_but_not_the_logo() {
        let spec = NcchSpec::sample_cxi();
        let ncch = build_ncch_spec(&spec, &dummy_keys());
        let reader = NcchReader::open(&ncch[..], &dummy_keys_without(&[x(0x2C)])).unwrap();
        assert!(
            matches!(reader.exheader(), Err(ReadError::MissingKeys { keys }) if keys == [x(0x2C)])
        );
        assert_eq!(read_all(&reader.logo().unwrap().unwrap()), spec.logo);
    }

    #[test]
    fn no_crypto_flag_reads_plaintext_without_keys() {
        let spec = NcchSpec {
            other_flags: 0x04,
            ..NcchSpec::sample_cxi()
        };
        let ncch = build_ncch_spec(&spec, &dummy_keys());
        let reader = NcchReader::open(&ncch[..], &KeySet::new()).unwrap();
        assert_eq!(read_all(&reader.romfs().unwrap().unwrap()), spec.romfs);
    }

    #[test]
    fn stripped_ncch_is_read_as_plaintext() {
        // a GodMode9-style decrypted copy: NoCrypto is clear, but the data is plaintext
        let spec = NcchSpec {
            other_flags: 0x04,
            ..NcchSpec::sample_cxi()
        };
        let mut ncch = build_ncch_spec(&spec, &dummy_keys());
        ncch[0x18F] = 0x00;
        let reader = NcchReader::open(&ncch[..], &KeySet::new()).unwrap();
        assert!(reader.is_stripped());
        assert_eq!(reader.exheader().unwrap(), spec.exheader);
    }

    fn all_good(ncch: &[u8], keys: &KeySet) -> bool {
        let reader = NcchReader::open(ncch, keys).unwrap();
        let checks = check_ncch(&reader).unwrap();
        !checks.is_empty() && checks.iter().all(|c| c.outcome == CheckOutcome::Good)
    }

    fn seeded() -> NcchSpec {
        NcchSpec {
            other_flags: 0x20,
            seed: Some(crate::test_support::ncch::SAMPLE_SEED),
            ..NcchSpec::sample_cxi_with_romfs(false)
        }
    }

    #[test]
    fn seeded_ncch_reads_all_regions() {
        let ncch = build_ncch_spec(&seeded(), &dummy_keys());
        assert!(all_good(&ncch, &dummy_keys()));
        let reader = NcchReader::open(&ncch[..], &dummy_keys()).unwrap();
        assert!(reader.romfs().unwrap().is_some());
    }

    #[test]
    fn missing_seed_is_named() {
        let ncch = build_ncch_spec(&seeded(), &dummy_keys());
        let keys = dummy_keys_without(&[KeyName::Seed {
            title_id: 0x0004_0000_00AB_C000,
        }]);
        let reader = NcchReader::open(&ncch[..], &keys).unwrap();
        assert_eq!(
            reader.missing_keys(),
            [KeyName::Seed {
                title_id: 0x0004_0000_00AB_C000
            }]
        );
        // keyslot 0 still reads: the ExHeader is not seeded
        assert!(reader.exheader().unwrap().is_some());
    }

    #[test]
    fn wrong_seed_locks_keyslot_1_only() {
        let ncch = build_ncch_spec(&seeded(), &dummy_keys());
        let mut keys = dummy_keys();
        keys.insert(
            KeyName::Seed {
                title_id: 0x0004_0000_00AB_C000,
            },
            AesKey::from_bytes([0x11; 16]),
        )
        .unwrap();
        let reader = NcchReader::open(&ncch[..], &keys).unwrap();
        assert!(reader.missing_keys().is_empty());
        assert!(reader.exheader().unwrap().is_some());
        let Err(err) = reader.romfs() else {
            panic!("keyslot 1 must not be used");
        };
        assert!(
            err.to_string()
                .contains("seed for 0004000000ABC000 does not belong"),
            "{err}"
        );
        let checks = check_ncch(&reader).unwrap();
        assert!(checks.iter().any(|c| c.outcome == CheckOutcome::Good));
        assert!(checks.iter().any(|c| c.outcome
            == CheckOutcome::WrongSeed {
                title_id: 0x0004_0000_00AB_C000
            }));
        assert!(
            !checks
                .iter()
                .any(|c| matches!(c.outcome, CheckOutcome::Bad { .. }))
        );
    }

    #[test]
    fn application_fixed_key_reads_without_keys() {
        let spec = NcchSpec {
            other_flags: 0x01,
            ..NcchSpec::sample_cxi_with_romfs(false)
        };
        let ncch = build_ncch_spec(&spec, &dummy_keys());
        assert!(all_good(&ncch, &KeySet::new()));
    }

    #[test]
    fn system_fixed_key_is_named_when_missing() {
        let spec = NcchSpec {
            other_flags: 0x01,
            partition_id: 0x0004_0010_00AB_C000,
            ..NcchSpec::sample_cxi_with_romfs(false)
        };
        let ncch = build_ncch_spec(&spec, &dummy_keys());
        let reader = NcchReader::open(&ncch[..], &KeySet::new()).unwrap();
        assert_eq!(reader.missing_keys(), [KeyName::FixedSystem]);
        assert!(all_good(&ncch, &dummy_keys()));
    }

    #[test]
    fn exefs_files_decrypt_with_nintendos_exact_key_ranges() {
        let spec = NcchSpec::sample_cxi();
        let ncch = build_ncch_spec(&spec, &dummy_keys());
        let reader = NcchReader::open(&ncch[..], &dummy_keys()).unwrap();
        let exefs = reader.exefs().unwrap().unwrap();
        for (name, data) in &spec.exefs_files {
            assert_eq!(
                read_all(&exefs.file(exefs.header().find(name).unwrap()).unwrap()),
                *data,
                "{name}"
            );
        }
        // the 12 padding bytes after .code are key0-encrypted zeros; ctrtool's key1 would not give zeros
        assert_eq!(
            exefs.sha256(0x7F4..0x800).unwrap(),
            <[u8; 32]>::from(Sha256::digest([0u8; 0xC]))
        );
    }

    #[test]
    fn icon_stays_readable_without_the_method_key() {
        let spec = NcchSpec::sample_cxi();
        let ncch = build_ncch_spec(&spec, &dummy_keys());
        let reader = NcchReader::open(&ncch[..], &dummy_keys_without(&[x(0x25)])).unwrap();
        let exefs = reader.exefs().unwrap().unwrap();
        assert_eq!(
            read_all(&exefs.file(exefs.header().find("icon").unwrap()).unwrap()),
            spec.exefs_files[2].1
        );
        assert!(matches!(
            exefs.file(exefs.header().find(".code").unwrap()),
            Err(ReadError::MissingKeys { keys }) if keys == [x(0x25)]
        ));
    }

    #[test]
    fn wrong_original_key_is_named_instead_of_showing_garbage() {
        let ncch = build_ncch_spec(&NcchSpec::sample_cxi(), &dummy_keys());
        let mut keys = dummy_keys();
        keys.insert(x(0x2C), AesKey::from_bytes([0x99; 16]))
            .unwrap();
        let reader = NcchReader::open(&ncch[..], &keys).unwrap();
        assert!(matches!(reader.exheader(),
            Err(ReadError::WrongKey { what: "NCCH ExHeader", keys }) if keys == [x(0x2C)]));
        assert!(matches!(reader.exefs(),
            Err(ReadError::WrongKey { what: "NCCH ExeFS", keys }) if keys == [x(0x2C)]));
    }

    #[test]
    fn stripped_cfa_without_exheader_is_read_as_plaintext() {
        let spec = NcchSpec {
            other_flags: 0x04,
            ..NcchSpec::sample_cfa()
        };
        let mut ncch = build_ncch_spec(&spec, &dummy_keys());
        ncch[0x18F] = 0x00;
        let reader = NcchReader::open(&ncch[..], &dummy_keys()).unwrap();
        assert!(reader.is_stripped());
        assert_eq!(read_all(&reader.romfs().unwrap().unwrap()), spec.romfs);
    }

    #[test]
    fn content_shorter_than_its_header_says_is_an_error() {
        let ncch = build_ncch_spec(&NcchSpec::sample_cfa(), &dummy_keys());
        assert!(matches!(
            NcchReader::open(&ncch[..ncch.len() - 0x200], &dummy_keys()),
            Err(ReadError::Format(FormatError::OutOfBounds {
                what: "NCCH content"
            }))
        ));
    }
}
