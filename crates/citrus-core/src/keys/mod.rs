mod aes_key;
mod boot9;
mod derive;
mod keyfile;
mod keyset;
mod location;
mod name;
mod scrambler;
mod seeddb;

#[cfg(test)]
pub(crate) mod test_util;

pub use aes_key::AesKey;
pub use boot9::{
    BOOT9_KEY_SECTION, BOOT9_RSA_EXPONENT, BOOT9_RSA_MODULUS, BOOT9_SIZE, Boot9Error, boot9_keys,
    boot9_rsa_slot0,
};
pub use derive::{ConsoleDump, DERIVED_KEYS, DeriveError, MAX_FIRM_APP_SIZE, derive_keys};
pub use keyfile::{
    KeyFileError, KeyFileFormat, KeyFileWarning, MAX_KEY_FILE_SIZE, ParsedKeyFile, load_key_file,
    parse_key_file, write_key_file,
};
pub use keyset::KeySet;
pub use location::{
    CONFIG_DIR_ENV, KEY_FILE_NAME, config_dir_from, default_config_dir, default_key_file,
};
pub use name::{COMMON_KEY_COUNT, KeyKind, KeyName, SLOT_COUNT, TITLE_KEYS};
pub use scrambler::{GENERATOR_CONSTANT, scramble};
pub use seeddb::{MAX_SEEDDB_SIZE, SEEDDB_FILE_NAME, parse_seeddb};

/// Errors raised while parsing, selecting or storing keys.
///
/// No variant carries key bytes, so every message is safe to log or show.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    #[error("expected 32 hex digits, found {len} characters")]
    InvalidHexLength { len: usize },
    #[error("key contains a character that is not a hex digit")]
    InvalidHexDigit,
    #[error("key slot {slot:#04X} is out of range (0x00-0x3F)")]
    SlotOutOfRange { slot: u8 },
    #[error("common key index {index} is out of range (0-5)")]
    CommonIndexOutOfRange { index: u8 },
    #[error("generatorConstant is built into CitrusTool and is not stored")]
    BuiltInKey,
}
