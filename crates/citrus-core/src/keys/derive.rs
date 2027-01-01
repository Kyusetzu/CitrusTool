//! Derives CitrusTool's keys from a New 3DS console dump made with `tools/gm9/CitrusToolDump.lua`.
//!
//! The procedure and every offset are documented in the design spec, section 13. Offsets are only
//! used after the firmware's ARM9 section matches a pinned SHA-256.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::{
    AesKey, BOOT9_SIZE, Boot9Error, KeyKind, KeyName, KeySet, boot9_keys, boot9_rsa_slot0,
};
use crate::crypto::{CryptoError, aes_ecb_decrypt_block, rsa_pkcs1_sha256_sign};
use crate::error::ReadError;
use crate::formats::FormatError;
use crate::formats::firm::{Arm9SectionHeader, FirmHeader, decrypt_arm9_binary};
use crate::formats::sub_slice;
use crate::io::ReadAt;
use crate::reader::NcchReader;

const BOOT9_FILE: &str = "boot9.bin";
const SECTOR_FILE: &str = "sector0x96.bin";
const SECTOR_LEN: usize = 0x200;
const NATIVE_PREFIX: &str = "firm_20000002_";
const SAFE_PREFIX: &str = "firm_20000003_";
const OLD_3DS_NATIVE_PREFIX: &str = "firm_00000002_";
const KEY_LEN: usize = 16;
const KEY_X_25_SECRET_LEN: usize = 64;

/// The largest FIRM title `.app` [`ConsoleDump::load`] reads. Retail FIRM titles are about 1 MiB.
pub const MAX_FIRM_APP_SIZE: u64 = 16 * 1024 * 1024;

/// SHA-256 pins of the dump files a supported New 3DS dump must contain. Offsets in `Layout` are
/// only trusted after every pin matches; a mismatch is an error, never a guess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pins {
    /// `boot9.bin` (the retail ARM9 bootrom).
    pub(crate) boot9: [u8; 32],
    /// `sector0x96.bin` as GodMode9 presents it (decrypted; GodMode9's own reference hash).
    pub(crate) sector0x96: [u8; 32],
    /// Encrypted ARM9 section of New 3DS NATIVE_FIRM 11.x (TMD v32673).
    pub(crate) native_firm: [u8; 32],
    /// Encrypted ARM9 section of New 3DS SAFE_MODE_FIRM (TMD v16081).
    pub(crate) safe_mode_firm: [u8; 32],
}

impl Pins {
    pub(crate) const NEW_3DS_V11: Pins = Pins {
        boot9: decode_hex32("2f88744feed717856386400a44bba4b9ca62e76a32c715d4f309c399bf28166f"),
        sector0x96: decode_hex32(
            "82f2730d2c2da3f30165f987fdccac5cbab24b4e5f65c981cd7be6f438e6d9d3",
        ),
        native_firm: decode_hex32(
            "72fba5d167234e6d54198967f04d1f3689673ccc04000cdc6251b2b79149d90c",
        ),
        safe_mode_firm: decode_hex32(
            "3a09403e1889247aeebf2e7220029098979674b4b7d559f812f791cbce6c715e",
        ),
    };
}

const fn slot(slot: u8, kind: KeyKind) -> KeyName {
    KeyName::Slot { slot, kind }
}

/// The keys `derive_keys` produces, in this order.
///
/// `tests/real_dump.rs` checks every one of them against ctrtool's keys or by decrypting the test
/// CIAs, except `slot0x31KeyY`: it is read with the same procedure as the common KeyYs, but it is
/// not verified against an independent reference.
pub const DERIVED_KEYS: [KeyName; 12] = [
    slot(0x2C, KeyKind::X),
    slot(0x3D, KeyKind::X),
    KeyName::CommonY { index: 0 },
    KeyName::CommonY { index: 1 },
    KeyName::CommonY { index: 2 },
    KeyName::CommonY { index: 3 },
    KeyName::CommonY { index: 4 },
    KeyName::CommonY { index: 5 },
    slot(0x25, KeyKind::X),
    slot(0x18, KeyKind::X),
    slot(0x1B, KeyKind::X),
    slot(0x31, KeyKind::Y),
];

#[derive(Debug, thiserror::Error)]
pub enum DeriveError {
    /// Nothing in the folder is from a console dump: another folder was meant, or none at all.
    #[error(
        "this folder is not a console dump. The one CitrusToolDump.lua writes on the console is named citrustool-<date>-<time> and holds boot9.bin and firm_*.app. Decrypted titles need no keys: open them without this step"
    )]
    NotADump,
    #[error("the dump folder has no {name}; copy the whole folder from the SD card again")]
    MissingFile { name: String },
    #[error("the dump folder has {count} files matching {pattern}; keep exactly one")]
    AmbiguousFile { pattern: String, count: usize },
    #[error("{name} must be {expected} bytes, found {actual}")]
    WrongSize {
        name: String,
        expected: usize,
        actual: usize,
    },
    #[error("{name} is larger than {limit} bytes; this is not a FIRM title")]
    TooLarge { name: String, limit: u64 },
    #[error("this is an Old 3DS dump; only New 3DS dumps are supported so far")]
    Old3dsNotSupported,
    #[error(
        "unsupported {title} (ARM9 section SHA-256 {sha256}); this CitrusTool version knows only the New 3DS 11.x firmware"
    )]
    UnsupportedFirmware { title: &'static str, sha256: String },
    #[error(
        "{name} (SHA-256 {sha256}) is not the expected retail New 3DS file; dump it again with tools/gm9/CitrusToolDump.lua"
    )]
    UnexpectedDumpFile { name: &'static str, sha256: String },
    /// A dump file is damaged or not what its name says; `file` is its name in the dump folder.
    #[error("{file}: {source}")]
    InFile {
        file: String,
        #[source]
        source: ReadError,
    },
    #[error(transparent)]
    Boot9(#[from] Boot9Error),
    #[error("cannot derive slot0x25KeyX with the RSA key from boot9.bin: {0}")]
    Rsa(#[source] CryptoError),
    #[error("cannot read {}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
}

/// Offsets inside the decrypted firmware; see the spec's derivation table.
#[derive(Debug, Clone)]
pub(crate) struct Layout {
    /// KeyX 0x18 block, offset in the NATIVE_FIRM ARM9 section.
    pub(crate) native_key_data_18: usize,
    /// KeyX 0x19 base block, offset in the NATIVE_FIRM ARM9 section.
    pub(crate) native_key_data_19: usize,
    /// 64-byte KeyX 0x25 secret, offset in the decrypted NATIVE_FIRM ARM9 binary.
    pub(crate) native_key_x_25_secret: usize,
    /// First common KeyY, offset in the decrypted SAFE_MODE_FIRM ARM9 binary.
    pub(crate) safe_common_key_y: usize,
    pub(crate) safe_common_key_y_stride: usize,
    /// KeyY 0x31, offset in the decrypted SAFE_MODE_FIRM ARM9 binary.
    pub(crate) safe_key_y_31: usize,
}

impl Layout {
    pub(crate) const NEW_3DS_V11: Layout = Layout {
        native_key_data_18: 0x8A204,
        native_key_data_19: 0x8A214,
        native_key_x_25_secret: 0x7C8A8,
        safe_common_key_y: 0x84189,
        safe_common_key_y_stride: 0x14,
        safe_key_y_31: 0x7E4F8,
    };
}

/// The files of one console dump folder, read into memory.
pub struct ConsoleDump {
    boot9: Zeroizing<Vec<u8>>,
    sector0x96: Zeroizing<Vec<u8>>,
    native_app: Zeroizing<Vec<u8>>,
    safe_app: Zeroizing<Vec<u8>>,
    /// File names of the two FIRM titles, for error messages.
    native_name: String,
    safe_name: String,
    inputs: Vec<PathBuf>,
}

impl ConsoleDump {
    /// Reads the dump folder `dir`. Every file's size is checked before it is read: `boot9.bin`
    /// and `sector0x96.bin` must have their exact sizes, each FIRM title at most
    /// [`MAX_FIRM_APP_SIZE`] bytes.
    pub fn load(dir: &Path) -> Result<ConsoleDump, DeriveError> {
        let names = list_dir(dir)?;
        let of_dump =
            |name: &String| name == BOOT9_FILE || name == SECTOR_FILE || name.starts_with("firm_");
        if !names.iter().any(of_dump) {
            return Err(DeriveError::NotADump);
        }
        let native_name = match single_app(&names, NATIVE_PREFIX) {
            Err(DeriveError::MissingFile { .. })
                if count_apps(&names, OLD_3DS_NATIVE_PREFIX) > 0 =>
            {
                return Err(DeriveError::Old3dsNotSupported);
            }
            other => other?,
        };
        let safe_name = single_app(&names, SAFE_PREFIX)?;
        let boot9_path = dir.join(BOOT9_FILE);
        let sector_path = dir.join(SECTOR_FILE);
        let native_path = dir.join(native_name);
        let safe_path = dir.join(safe_name);
        Ok(ConsoleDump {
            boot9: read_exact_size(&boot9_path, BOOT9_FILE, BOOT9_SIZE)?,
            sector0x96: read_exact_size(&sector_path, SECTOR_FILE, SECTOR_LEN)?,
            native_app: read_firm_app(&native_path, native_name)?,
            safe_app: read_firm_app(&safe_path, safe_name)?,
            native_name: native_name.to_string(),
            safe_name: safe_name.to_string(),
            inputs: vec![boot9_path, sector_path, native_path, safe_path],
        })
    }

    /// The dump files that were read; outputs must never overwrite them.
    pub fn input_paths(&self) -> &[PathBuf] {
        &self.inputs
    }
}

fn list_dir(dir: &Path) -> Result<Vec<String>, DeriveError> {
    let io_error = |source| DeriveError::Io {
        path: dir.to_path_buf(),
        source,
    };
    let mut names = Vec::new();
    for entry in fs::read_dir(dir).map_err(io_error)? {
        let entry = entry.map_err(io_error)?;
        if let Ok(name) = entry.file_name().into_string() {
            names.push(name);
        }
    }
    Ok(names)
}

fn is_app(name: &str, prefix: &str) -> bool {
    name.starts_with(prefix) && name.ends_with(".app")
}

fn count_apps(names: &[String], prefix: &str) -> usize {
    names.iter().filter(|name| is_app(name, prefix)).count()
}

fn single_app<'a>(names: &'a [String], prefix: &str) -> Result<&'a str, DeriveError> {
    let pattern = format!("{prefix}*.app");
    let mut matches = names.iter().filter(|name| is_app(name, prefix));
    match (matches.next(), count_apps(names, prefix)) {
        (Some(name), 1) => Ok(name),
        (None, _) => Err(DeriveError::MissingFile { name: pattern }),
        (_, count) => Err(DeriveError::AmbiguousFile { pattern, count }),
    }
}

fn io_error(path: &Path, source: io::Error) -> DeriveError {
    DeriveError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// The size of the regular file at `path`, found without reading it. `name` is the file's name
/// in the dump folder.
fn file_size(path: &Path, name: &str) -> Result<u64, DeriveError> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Err(DeriveError::MissingFile {
                name: name.to_string(),
            });
        }
        Err(source) => return Err(io_error(path, source)),
    };
    // Directories and devices get the same error on every platform, and a FIFO is never opened.
    if !metadata.is_file() {
        return Err(io_error(
            path,
            io::Error::new(io::ErrorKind::InvalidInput, "not a regular file"),
        ));
    }
    Ok(metadata.len())
}

/// Reads at most `limit + 1` bytes of `path` into a buffer sized for `size` bytes, the size
/// `file_size` found. The bound holds even if the file has grown since; the caller checks the
/// length that was read.
fn read_bounded(path: &Path, size: u64, limit: u64) -> Result<Zeroizing<Vec<u8>>, DeriveError> {
    let file = File::open(path).map_err(|source| io_error(path, source))?;
    let capacity = usize::try_from(size.min(limit) + 1).expect("dump file limits fit in memory");
    let mut data = Zeroizing::new(Vec::with_capacity(capacity));
    file.take(limit + 1)
        .read_to_end(&mut data)
        .map_err(|source| io_error(path, source))?;
    Ok(data)
}

/// Reads `path`, which must be exactly `expected` bytes. The size is checked before reading.
fn read_exact_size(
    path: &Path,
    name: &str,
    expected: usize,
) -> Result<Zeroizing<Vec<u8>>, DeriveError> {
    let wrong_size = |actual: usize| DeriveError::WrongSize {
        name: name.to_string(),
        expected,
        actual,
    };
    let size = file_size(path, name)?;
    if size != expected as u64 {
        return Err(wrong_size(usize::try_from(size).unwrap_or(usize::MAX)));
    }
    let data = read_bounded(path, size, expected as u64)?;
    if data.len() != expected {
        return Err(wrong_size(data.len()));
    }
    Ok(data)
}

/// Reads the FIRM title `path`, which must be at most [`MAX_FIRM_APP_SIZE`] bytes. The size is
/// checked before reading.
fn read_firm_app(path: &Path, name: &str) -> Result<Zeroizing<Vec<u8>>, DeriveError> {
    let too_large = || DeriveError::TooLarge {
        name: name.to_string(),
        limit: MAX_FIRM_APP_SIZE,
    };
    let size = file_size(path, name)?;
    if size > MAX_FIRM_APP_SIZE {
        return Err(too_large());
    }
    let data = read_bounded(path, size, MAX_FIRM_APP_SIZE)?;
    if data.len() as u64 > MAX_FIRM_APP_SIZE {
        return Err(too_large());
    }
    Ok(data)
}

/// Derives `DERIVED_KEYS` from a New 3DS dump whose firmware matches the pinned versions.
pub fn derive_keys(dump: &ConsoleDump) -> Result<KeySet, DeriveError> {
    derive_with(dump, &Layout::NEW_3DS_V11, Some(&Pins::NEW_3DS_V11))
}

/// `pins: None` skips every pin check (synthetic tests only).
pub(crate) fn derive_with(
    dump: &ConsoleDump,
    layout: &Layout,
    pins: Option<&Pins>,
) -> Result<KeySet, DeriveError> {
    if let Some(pins) = pins {
        check_pin(&dump.boot9, &pins.boot9, BOOT9_FILE)?;
        check_pin(&dump.sector0x96, &pins.sector0x96, SECTOR_FILE)?;
    }
    let boot9 = boot9_keys(&dump.boot9)?;
    let boot9_key = |slot| {
        boot9
            .get(KeyName::Slot {
                slot,
                kind: KeyKind::X,
            })
            .cloned()
            .expect("the boot9 table always contains this slot")
    };
    let key_x_2c = boot9_key(0x2C);
    let key_x_3d = boot9_key(0x3D);
    let (modulus, exponent) = boot9_rsa_slot0(&dump.boot9)?;
    let in_sector = in_file(SECTOR_FILE);
    let key1 =
        AesKey::from_bytes(read16(&dump.sector0x96, 0, "secret sector").map_err(&in_sector)?);
    let key2 =
        AesKey::from_bytes(read16(&dump.sector0x96, KEY_LEN, "secret sector").map_err(&in_sector)?);

    let mut keys = KeySet::new();
    let mut insert = |name: KeyName, key: AesKey| {
        keys.insert(name, key).expect("derived key names are valid");
    };
    insert(slot(0x2C, KeyKind::X), key_x_2c.clone());
    insert(slot(0x3D, KeyKind::X), key_x_3d);

    // SAFE_MODE_FIRM: common KeyYs and KeyY 0x31.
    let in_safe = in_file(&dump.safe_name);
    let safe_firm = firm_image(&dump.safe_app, &key_x_2c).map_err(read_in_file(&dump.safe_name))?;
    let safe_section = arm9_section(&safe_firm).map_err(&in_safe)?;
    check_firmware_pin(
        safe_section,
        "SAFE_MODE_FIRM",
        pins.map(|p| &p.safe_mode_firm),
    )?;
    let safe_header = Arm9SectionHeader::parse(safe_section).map_err(&in_safe)?;
    let key_x_15 = AesKey::from_bytes(aes_ecb_decrypt_block(&key1, &safe_header.enc_key_x_15));
    let safe_binary = decrypt_arm9_binary(safe_section, &key_x_15).map_err(&in_safe)?;
    for index in 0..6u8 {
        let offset =
            layout.safe_common_key_y + usize::from(index) * layout.safe_common_key_y_stride;
        let key_y = read16(&safe_binary, offset, "SAFE_MODE_FIRM common KeyY").map_err(&in_safe)?;
        insert(KeyName::CommonY { index }, AesKey::from_bytes(key_y));
    }
    let key_y_31 = read16(
        &safe_binary,
        layout.safe_key_y_31,
        "SAFE_MODE_FIRM KeyY 0x31",
    )
    .map_err(&in_safe)?;
    insert(slot(0x31, KeyKind::Y), AesKey::from_bytes(key_y_31));

    // NATIVE_FIRM: KeyX 0x25 from Process9, KeyX 0x18 and 0x1B from the arm9loader.
    let in_native = in_file(&dump.native_name);
    let native_firm =
        firm_image(&dump.native_app, &key_x_2c).map_err(read_in_file(&dump.native_name))?;
    let native_section = arm9_section(&native_firm).map_err(&in_native)?;
    check_firmware_pin(native_section, "NATIVE_FIRM", pins.map(|p| &p.native_firm))?;
    let native_header = Arm9SectionHeader::parse(native_section).map_err(&in_native)?;
    let key_x_16 = AesKey::from_bytes(aes_ecb_decrypt_block(&key2, &native_header.enc_key_x_16));
    let native_binary = decrypt_arm9_binary(native_section, &key_x_16).map_err(&in_native)?;
    let secret = sub_slice(
        &native_binary,
        layout.native_key_x_25_secret,
        KEY_X_25_SECRET_LEN,
        "NATIVE_FIRM KeyX 0x25 secret",
    )
    .map_err(&in_native)?;
    let signature = rsa_pkcs1_sha256_sign(secret, modulus.as_bytes(), exponent.as_bytes())
        .map_err(DeriveError::Rsa)?;
    let hash = Zeroizing::new(<[u8; 32]>::from(Sha256::digest(signature.as_bytes())));
    insert(
        slot(0x25, KeyKind::X),
        AesKey::from_bytes(hash[KEY_LEN..].try_into().expect("16 bytes")),
    );
    let block_18 = read16(
        native_section,
        layout.native_key_data_18,
        "NATIVE_FIRM KeyX 0x18 data",
    )
    .map_err(&in_native)?;
    insert(
        slot(0x18, KeyKind::X),
        AesKey::from_bytes(aes_ecb_decrypt_block(&key1, &block_18)),
    );
    let mut block_1b = read16(
        native_section,
        layout.native_key_data_19,
        "NATIVE_FIRM KeyX 0x19 data",
    )
    .map_err(&in_native)?;
    block_1b[15] = block_1b[15].wrapping_add(0x1B - 0x19);
    insert(
        slot(0x1B, KeyKind::X),
        AesKey::from_bytes(aes_ecb_decrypt_block(&key2, &block_1b)),
    );

    Ok(keys)
}

/// Turns a format error into one that names the dump file it was found in.
///
/// `DeriveError` has no `From<FormatError>`, so every format error has to pass through here.
fn in_file(file: &str) -> impl Fn(FormatError) -> DeriveError {
    move |source| DeriveError::InFile {
        file: file.to_string(),
        source: source.into(),
    }
}

/// Like [`in_file`], for errors of the NCCH read path.
fn read_in_file(file: &str) -> impl Fn(ReadError) -> DeriveError {
    move |source| DeriveError::InFile {
        file: file.to_string(),
        source,
    }
}

/// Decrypts the NCCH's ExeFS and returns its `.firm` file.
fn firm_image(app: &[u8], key_x_2c: &AesKey) -> Result<Zeroizing<Vec<u8>>, ReadError> {
    let mut keys = KeySet::new();
    keys.insert(slot(0x2C, KeyKind::X), key_x_2c.clone())
        .expect("slot0x2CKeyX is a valid key name");
    let missing = || FormatError::MissingExeFsFile {
        name: ".firm".to_string(),
    };
    let ncch = NcchReader::open(app, &keys)?;
    let exefs = ncch.exefs()?.ok_or_else(missing)?;
    let entry = exefs.header().find(".firm").ok_or_else(missing)?;
    let file = exefs.file(entry)?;
    // The .app was read under MAX_FIRM_APP_SIZE, so its .firm is smaller still.
    Ok(Zeroizing::new(crate::io::read_bounded(
        &file,
        0,
        file.len(),
        MAX_FIRM_APP_SIZE,
        ".firm",
    )?))
}

/// Returns the ARM9 section of `firm`.
fn arm9_section(firm: &[u8]) -> Result<&[u8], FormatError> {
    FirmHeader::parse(firm)?.arm9_section(firm)
}

/// Fails with `UnsupportedFirmware` unless SHA-256(`section`) equals `pin`; `None` skips the check.
fn check_firmware_pin(
    section: &[u8],
    title: &'static str,
    pin: Option<&[u8; 32]>,
) -> Result<(), DeriveError> {
    if let Some(pin) = pin {
        let hash: [u8; 32] = Sha256::digest(section).into();
        if &hash != pin {
            return Err(DeriveError::UnsupportedFirmware {
                title,
                sha256: lower_hex(&hash),
            });
        }
    }
    Ok(())
}

/// Fails with `UnexpectedDumpFile` unless SHA-256(`data`) equals `pin`.
fn check_pin(data: &[u8], pin: &[u8; 32], name: &'static str) -> Result<(), DeriveError> {
    let hash: [u8; 32] = Sha256::digest(data).into();
    if &hash == pin {
        Ok(())
    } else {
        Err(DeriveError::UnexpectedDumpFile {
            name,
            sha256: lower_hex(&hash),
        })
    }
}

fn lower_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn read16(data: &[u8], offset: usize, what: &'static str) -> Result<[u8; 16], FormatError> {
    Ok(sub_slice(data, offset, KEY_LEN, what)?
        .try_into()
        .expect("16 bytes"))
}

const fn decode_hex32(hex: &str) -> [u8; 32] {
    const fn nibble(c: u8) -> u8 {
        match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            _ => panic!("pin must be lowercase hex"),
        }
    }
    let bytes = hex.as_bytes();
    assert!(bytes.len() == 64, "pin must be 64 hex digits");
    let mut out = [0u8; 32];
    let mut i = 0;
    while i < 32 {
        out[i] = nibble(bytes[2 * i]) << 4 | nibble(bytes[2 * i + 1]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{aes_ecb_encrypt_block, rsa_pkcs1_sha256_sign};
    use crate::keys::{AesKey, KeyKind, KeyName};
    use crate::test_support::{build_arm9_section, build_firm, build_ncch};
    use sha2::{Digest, Sha256};
    use std::fs;

    const NATIVE_APP: &str = "firm_20000002_0000003d.app";
    const SAFE_APP: &str = "firm_20000003_00000002.app";

    fn x(slot: u8) -> KeyName {
        KeyName::Slot {
            slot,
            kind: KeyKind::X,
        }
    }

    /// Writes a synthetic New 3DS dump and returns its layout and the keys derivation must yield.
    fn synthetic_dump(dir: &Path) -> (Layout, Vec<(KeyName, AesKey)>, Pins) {
        // boot9: read i of the key table holds [i + 1; 16], so KeyX 0x2C = [1; 16], KeyX 0x3D = [6; 16].
        let mut boot9 = vec![0u8; 0x10000];
        for i in 0..36 {
            boot9[0xD9D0 + 16 * i..0xD9D0 + 16 * i + 16].fill(i as u8 + 1);
        }
        let modulus = [0xFFu8; 256];
        let mut exponent = [0u8; 256];
        exponent[255] = 1;
        boot9[0xB3E0..0xB3E0 + 256].copy_from_slice(&modulus);
        boot9[0xB4E0..0xB4E0 + 256].copy_from_slice(&exponent);
        let key_x_2c = AesKey::from_bytes([1; 16]);

        let mut sector = vec![0u8; 0x200];
        sector[..16].fill(0x10);
        sector[16..32].fill(0x20);
        let key1 = AesKey::from_bytes([0x10; 16]);
        let key2 = AesKey::from_bytes([0x20; 16]);

        let (k15, k16, k18, k1b) = ([0x51u8; 16], [0x52u8; 16], [0x58u8; 16], [0x5Bu8; 16]);

        // SAFE_MODE: common KeyY i = [0x60 + i; 16] at 0x10 + 0x14 * i, KeyY 0x31 = [0x71; 16] at 0x90.
        let mut safe_binary = vec![0u8; 0x100];
        for i in 0..6 {
            safe_binary[0x10 + 0x14 * i..0x10 + 0x14 * i + 16].fill(0x60 + i as u8);
        }
        safe_binary[0x90..0xA0].fill(0x71);
        let safe_section = build_arm9_section(
            aes_ecb_encrypt_block(&key1, &k15),
            [0x22; 16],
            [0x33; 16],
            [0; 16],
            &safe_binary,
            &AesKey::from_bytes(k15),
            &[],
        );

        // NATIVE: 64-byte secret at 0x40; loader tail holds the 0x18 block and the 0x19 base block.
        let mut native_binary = vec![0u8; 0x100];
        native_binary[0x40..0x80].copy_from_slice(&[0x77; 64]);
        let block_18 = aes_ecb_encrypt_block(&key1, &k18);
        let mut block_19 = aes_ecb_encrypt_block(&key2, &k1b);
        block_19[15] = block_19[15].wrapping_sub(2);
        let tail = [block_18, block_19].concat();
        let native_section = build_arm9_section(
            [0; 16],
            [0x23; 16],
            [0x34; 16],
            aes_ecb_encrypt_block(&key2, &k16),
            &native_binary,
            &AesKey::from_bytes(k16),
            &tail,
        );

        for (name, section, partition_id) in [
            (SAFE_APP, &safe_section, 0x0004_0138_2000_0003u64),
            (NATIVE_APP, &native_section, 0x0004_0138_2000_0002u64),
        ] {
            let firm = build_firm(section);
            let ncch = build_ncch(
                &key_x_2c,
                [0x44; 16],
                partition_id,
                &[(".firm", &firm)],
                true,
            );
            fs::write(dir.join(name), ncch).unwrap();
        }
        fs::write(dir.join("boot9.bin"), &boot9).unwrap();
        fs::write(dir.join("sector0x96.bin"), &sector).unwrap();
        fs::write(dir.join("firm_20000002_00000008.tmd"), [0u8; 4]).unwrap();

        let layout = Layout {
            native_key_data_18: 0x900,
            native_key_data_19: 0x910,
            native_key_x_25_secret: 0x40,
            safe_common_key_y: 0x10,
            safe_common_key_y_stride: 0x14,
            safe_key_y_31: 0x90,
        };
        let signature = rsa_pkcs1_sha256_sign(&[0x77; 64], &modulus, &exponent).unwrap();
        let hash = Sha256::digest(signature.as_bytes());
        let mut expected = vec![(x(0x2C), key_x_2c), (x(0x3D), AesKey::from_bytes([6; 16]))];
        for i in 0..6u8 {
            expected.push((
                KeyName::CommonY { index: i },
                AesKey::from_bytes([0x60 + i; 16]),
            ));
        }
        expected.push((
            x(0x25),
            AesKey::from_bytes(hash[16..32].try_into().unwrap()),
        ));
        expected.push((x(0x18), AesKey::from_bytes(k18)));
        expected.push((x(0x1B), AesKey::from_bytes(k1b)));
        expected.push((
            KeyName::Slot {
                slot: 0x31,
                kind: KeyKind::Y,
            },
            AesKey::from_bytes([0x71; 16]),
        ));
        let sha = |bytes: &[u8]| -> [u8; 32] { Sha256::digest(bytes).into() };
        let pins = Pins {
            boot9: sha(&boot9),
            sector0x96: sha(&sector),
            native_firm: sha(&native_section),
            safe_mode_firm: sha(&safe_section),
        };
        (layout, expected, pins)
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn derives_all_keys_from_a_synthetic_dump() {
        let dir = tempfile::tempdir().unwrap();
        let (layout, expected, _) = synthetic_dump(dir.path());
        let dump = ConsoleDump::load(dir.path()).unwrap();
        let keys = derive_with(&dump, &layout, None).unwrap();
        assert_eq!(keys.len(), DERIVED_KEYS.len());
        assert_eq!(expected.len(), DERIVED_KEYS.len());
        for (name, key) in &expected {
            assert!(DERIVED_KEYS.contains(name), "{name} is not in DERIVED_KEYS");
            assert!(
                keys.get(*name) == Some(key),
                "derived {name} differs from the expected value"
            );
        }
        assert_eq!(dump.input_paths().len(), 4);
    }

    #[test]
    fn unsupported_firmware_is_rejected_by_pin() {
        let dir = tempfile::tempdir().unwrap();
        let (layout, _, pins) = synthetic_dump(dir.path());
        let dump = ConsoleDump::load(dir.path()).unwrap();
        let real_safe = Pins {
            safe_mode_firm: Pins::NEW_3DS_V11.safe_mode_firm,
            ..pins.clone()
        };
        let result = derive_with(&dump, &layout, Some(&real_safe));
        assert!(
            matches!(&result, Err(DeriveError::UnsupportedFirmware { title: "SAFE_MODE_FIRM", sha256 })
                if *sha256 == hex(&pins.safe_mode_firm)),
            "expected UnsupportedFirmware for SAFE_MODE_FIRM naming the observed hash"
        );
        let real_native = Pins {
            native_firm: Pins::NEW_3DS_V11.native_firm,
            ..pins.clone()
        };
        let result = derive_with(&dump, &layout, Some(&real_native));
        assert!(
            matches!(&result, Err(DeriveError::UnsupportedFirmware { title: "NATIVE_FIRM", sha256 })
                if *sha256 == hex(&pins.native_firm)),
            "expected UnsupportedFirmware for NATIVE_FIRM naming the observed hash"
        );
    }

    #[test]
    fn matching_pins_derive_the_keys() {
        let dir = tempfile::tempdir().unwrap();
        let (layout, expected, pins) = synthetic_dump(dir.path());
        let dump = ConsoleDump::load(dir.path()).unwrap();
        let keys = derive_with(&dump, &layout, Some(&pins)).unwrap();
        assert_eq!(keys.len(), expected.len());
    }

    #[test]
    fn damaged_secret_sector_is_rejected_by_pin() {
        let dir = tempfile::tempdir().unwrap();
        let (layout, _, pins) = synthetic_dump(dir.path());
        let mut sector = fs::read(dir.path().join("sector0x96.bin")).unwrap();
        sector[0] ^= 0x01;
        fs::write(dir.path().join("sector0x96.bin"), &sector).unwrap();
        let dump = ConsoleDump::load(dir.path()).unwrap();
        let observed: [u8; 32] = Sha256::digest(&sector).into();
        let result = derive_with(&dump, &layout, Some(&pins));
        assert!(
            matches!(&result, Err(DeriveError::UnexpectedDumpFile { name: "sector0x96.bin", sha256 })
                if *sha256 == hex(&observed)),
            "expected UnexpectedDumpFile for sector0x96.bin naming the observed hash"
        );
    }

    #[test]
    fn damaged_boot9_is_rejected_by_pin() {
        let dir = tempfile::tempdir().unwrap();
        let (layout, _, pins) = synthetic_dump(dir.path());
        let mut boot9 = fs::read(dir.path().join("boot9.bin")).unwrap();
        boot9[0xB3E0] ^= 0x01;
        fs::write(dir.path().join("boot9.bin"), &boot9).unwrap();
        let dump = ConsoleDump::load(dir.path()).unwrap();
        let result = derive_with(&dump, &layout, Some(&pins));
        assert!(
            matches!(
                &result,
                Err(DeriveError::UnexpectedDumpFile {
                    name: "boot9.bin",
                    ..
                })
            ),
            "expected UnexpectedDumpFile for boot9.bin"
        );
    }

    #[test]
    fn firm_title_with_7x_crypto_names_the_missing_key() {
        use crate::error::ReadError;
        use crate::keys::KeySet;
        use crate::test_support::ncch::{NcchSpec, build_ncch_spec};
        let dir = tempfile::tempdir().unwrap();
        let (layout, _, _) = synthetic_dump(dir.path());
        let mut keys = KeySet::new();
        keys.insert(x(0x2C), AesKey::from_bytes([1; 16])).unwrap();
        keys.insert(x(0x25), AesKey::from_bytes([0x25; 16]))
            .unwrap();
        let spec = NcchSpec {
            method: 0x01,
            exheader: None,
            logo: vec![],
            plain: vec![],
            romfs: vec![],
            exefs_files: vec![(".firm".into(), vec![0xEE; 0x200])],
            ..NcchSpec::sample_cxi()
        };
        fs::write(dir.path().join(SAFE_APP), build_ncch_spec(&spec, &keys)).unwrap();
        let err = derive_with(&ConsoleDump::load(dir.path()).unwrap(), &layout, None)
            .map(|_| ())
            .unwrap_err();
        assert!(
            matches!(&err, DeriveError::InFile { file, source: ReadError::MissingKeys { keys } }
            if file == SAFE_APP && keys == &[x(0x25)])
        );
    }

    #[test]
    fn truncated_firm_app_errors_name_the_file() {
        for app in [SAFE_APP, NATIVE_APP] {
            let dir = tempfile::tempdir().unwrap();
            let (layout, _, _) = synthetic_dump(dir.path());
            fs::OpenOptions::new()
                .write(true)
                .open(dir.path().join(app))
                .unwrap()
                .set_len(0x300)
                .unwrap();
            let dump = ConsoleDump::load(dir.path()).unwrap();
            let err = derive_with(&dump, &layout, None).map(|_| ()).unwrap_err();
            let message = err.to_string();
            assert!(
                message.contains(app) && message.contains("points outside the file"),
                "unexpected error: {message}"
            );
        }
    }

    #[test]
    fn key_offsets_outside_the_arm9_binaries_name_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let (layout, _, _) = synthetic_dump(dir.path());
        let dump = ConsoleDump::load(dir.path()).unwrap();
        let cases = [
            (
                Layout {
                    safe_key_y_31: 0x1000,
                    ..layout.clone()
                },
                SAFE_APP,
                "SAFE_MODE_FIRM KeyY 0x31 points outside the file",
            ),
            (
                Layout {
                    native_key_x_25_secret: 0x1000,
                    ..layout.clone()
                },
                NATIVE_APP,
                "NATIVE_FIRM KeyX 0x25 secret points outside the file",
            ),
            (
                Layout {
                    native_key_data_19: 0x10000,
                    ..layout.clone()
                },
                NATIVE_APP,
                "NATIVE_FIRM KeyX 0x19 data points outside the file",
            ),
        ];
        for (layout, app, what) in cases {
            let err = derive_with(&dump, &layout, None).map(|_| ()).unwrap_err();
            assert_eq!(err.to_string(), format!("{app}: {what}"));
        }
    }

    #[test]
    fn zero_rsa_modulus_is_an_error_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let (layout, _, _) = synthetic_dump(dir.path());
        let mut boot9 = fs::read(dir.path().join("boot9.bin")).unwrap();
        boot9[0xB3E0..0xB3E0 + 256].fill(0);
        fs::write(dir.path().join("boot9.bin"), &boot9).unwrap();
        let dump = ConsoleDump::load(dir.path()).unwrap();
        let err = derive_with(&dump, &layout, None).map(|_| ()).unwrap_err();
        assert_eq!(
            err.to_string(),
            "cannot derive slot0x25KeyX with the RSA key from boot9.bin: RSA modulus is zero"
        );
    }

    #[test]
    fn a_folder_that_is_no_dump_is_told_apart_from_one_with_a_gap() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("Some Game (Europe).3ds"), b"NCSD").unwrap();
        let load = || ConsoleDump::load(dir.path()).map(|_| ()).unwrap_err();
        let err = load();
        assert!(matches!(err, DeriveError::NotADump), "{err}");
        let text = err.to_string();
        assert!(text.contains("not a console dump"), "{text}");
        assert!(text.contains("Decrypted titles need no keys"), "{text}");
        // one file of a dump, and what is missing is named again
        fs::write(dir.path().join(BOOT9_FILE), b"").unwrap();
        let err = load();
        assert_eq!(
            err.to_string(),
            "the dump folder has no firm_20000002_*.app; copy the whole folder from the SD card again"
        );
    }

    #[test]
    fn missing_dump_file_is_named() {
        let dir = tempfile::tempdir().unwrap();
        synthetic_dump(dir.path());
        fs::remove_file(dir.path().join(SAFE_APP)).unwrap();
        let err = ConsoleDump::load(dir.path()).map(|_| ()).unwrap_err();
        assert!(
            matches!(&err, DeriveError::MissingFile { name } if name == "firm_20000003_*.app"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn ambiguous_firm_app_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        synthetic_dump(dir.path());
        fs::copy(
            dir.path().join(NATIVE_APP),
            dir.path().join("firm_20000002_0000003e.app"),
        )
        .unwrap();
        let err = ConsoleDump::load(dir.path()).map(|_| ()).unwrap_err();
        assert!(
            matches!(&err, DeriveError::AmbiguousFile { pattern, count: 2 } if pattern == "firm_20000002_*.app"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn old_3ds_dump_is_reported_as_unsupported() {
        let dir = tempfile::tempdir().unwrap();
        synthetic_dump(dir.path());
        fs::rename(
            dir.path().join(NATIVE_APP),
            dir.path().join("firm_00000002_x.app"),
        )
        .unwrap();
        fs::rename(
            dir.path().join(SAFE_APP),
            dir.path().join("firm_00000003_x.app"),
        )
        .unwrap();
        let err = ConsoleDump::load(dir.path()).map(|_| ()).unwrap_err();
        assert!(
            matches!(err, DeriveError::Old3dsNotSupported),
            "unexpected error: {err}"
        );
    }

    fn set_len(path: &Path, len: u64) {
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_len(len)
            .unwrap();
    }

    #[test]
    fn oversized_firm_app_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        synthetic_dump(dir.path());
        // Sparse: takes no disk space.
        set_len(&dir.path().join(SAFE_APP), MAX_FIRM_APP_SIZE + 1);
        let err = ConsoleDump::load(dir.path()).map(|_| ()).unwrap_err();
        assert!(
            matches!(&err, DeriveError::TooLarge { name, limit: MAX_FIRM_APP_SIZE } if name == SAFE_APP),
            "unexpected error: {err}"
        );
        assert_eq!(
            err.to_string(),
            format!("{SAFE_APP} is larger than 16777216 bytes; this is not a FIRM title")
        );
    }

    #[test]
    fn firm_app_of_exactly_the_limit_is_loaded() {
        let dir = tempfile::tempdir().unwrap();
        synthetic_dump(dir.path());
        set_len(&dir.path().join(NATIVE_APP), MAX_FIRM_APP_SIZE);
        assert!(ConsoleDump::load(dir.path()).is_ok());
    }

    #[test]
    fn dump_paths_that_are_not_files_are_rejected() {
        for name in ["boot9.bin", "sector0x96.bin", SAFE_APP] {
            let dir = tempfile::tempdir().unwrap();
            synthetic_dump(dir.path());
            let path = dir.path().join(name);
            fs::remove_file(&path).unwrap();
            fs::create_dir(&path).unwrap();
            let err = ConsoleDump::load(dir.path()).map(|_| ()).unwrap_err();
            assert!(
                matches!(&err, DeriveError::Io { path: at, source }
                    if *at == path && source.to_string() == "not a regular file"),
                "unexpected error for {name}: {err}"
            );
        }
    }

    #[test]
    fn wrong_sector_size_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        synthetic_dump(dir.path());
        fs::write(dir.path().join("sector0x96.bin"), [0u8; 0x100]).unwrap();
        let err = ConsoleDump::load(dir.path()).map(|_| ()).unwrap_err();
        assert!(
            matches!(&err, DeriveError::WrongSize { name, expected: 0x200, actual: 0x100 } if name == "sector0x96.bin"),
            "unexpected error: {err}"
        );
    }
}
