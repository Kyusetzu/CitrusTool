//! Opt-in verification of key derivation against the owner's real console dump.
//!
//! The test is ignored by default, so a plain `cargo test` reports it as ignored. Run it
//! with `-- --ignored` and these variables set; the test fails and names the variable when one is
//! missing:
//!
//! - `CITRUSTOOL_DUMP_DIR`: the dump folder made by `tools/gm9/CitrusToolDump.lua`
//! - `CITRUSTOOL_CTRTOOL_KEYBAG`: ctrtool's `src/KeyBag.cpp`
//!
//! The CIAs are checked by `tests/real_cias.rs`.
//!
//! From the repository root, with the dump folder of your console:
//!
//! ```text
//! CITRUSTOOL_DUMP_DIR="$HOME/.config/citrustool/dumps/<dump-folder>" \
//! CITRUSTOOL_CTRTOOL_KEYBAG="$PWD/Project_CTR/ctrtool/src/KeyBag.cpp" \
//! cargo test -p citrus-core --test real_dump -- --ignored
//! ```
//!
//! The test only reads the dump and never prints key values: every comparison uses a fixed failure
//! message.

use std::fs;
use std::path::{Path, PathBuf};

use citrus_core::keys::{
    AesKey, ConsoleDump, DERIVED_KEYS, KeyKind, KeyName, KeySet, derive_keys, scramble,
};
use zeroize::Zeroizing;

/// Returns the paths of all `names`; fails the test naming the first one that is not set.
fn env_paths<const N: usize>(names: [&str; N]) -> [PathBuf; N] {
    names.map(|name| match std::env::var_os(name) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => panic!("{name} is not set; see the documentation of tests/real_dump.rs"),
    })
}

fn derived_keys(dump_dir: &Path) -> KeySet {
    let dump = ConsoleDump::load(dump_dir).expect("the dump folder loads");
    derive_keys(&dump).expect("keys derive from the dump")
}

fn key(keys: &KeySet, name: KeyName) -> AesKey {
    keys.get(name)
        .cloned()
        .unwrap_or_else(|| panic!("{name} was not derived"))
}

fn slot(slot: u8, kind: KeyKind) -> KeyName {
    KeyName::Slot { slot, kind }
}

/// ctrtool's built-in retail keys, read from `KeyBag.cpp`.
struct CtrtoolKeys {
    secure_x: Vec<(String, AesKey)>,
    common: Vec<AesKey>,
}

/// The `{NAME, {0x.., ..}}` initializers that follow a `// retail` comment inside `array`.
fn retail_entries(source: &str, array: &str) -> Vec<(String, AesKey)> {
    let start = source.find(array).expect("array present in KeyBag.cpp");
    let body = &source[start..];
    let body = &body[..body.find("};").expect("array end")];
    body.match_indices("// retail")
        .map(|(pos, marker)| {
            let rest = &body[pos + marker.len()..];
            let rest = &rest[rest.find('{').expect("entry start") + 1..];
            let comma = rest.find(',').expect("name separator");
            let name = rest[..comma].trim().to_string();
            let rest = &rest[comma..];
            let bytes =
                &rest[rest.find('{').expect("bytes start") + 1..rest.find('}').expect("bytes end")];
            let bytes: Zeroizing<Vec<u8>> = Zeroizing::new(
                bytes
                    .split(',')
                    .map(str::trim)
                    .filter(|token| !token.is_empty())
                    .map(|token| {
                        u8::from_str_radix(token.trim_start_matches("0x"), 16).expect("hex byte")
                    })
                    .collect(),
            );
            let key: [u8; 16] = bytes.as_slice().try_into().expect("16-byte key");
            (name, AesKey::from_bytes(key))
        })
        .collect()
}

fn ctrtool_retail_keys(keybag_cpp: &str) -> CtrtoolKeys {
    CtrtoolKeys {
        secure_x: retail_entries(keybag_cpp, "default_ncch_secure_aes_keys_x"),
        common: retail_entries(keybag_cpp, "default_common_aes_keys")
            .into_iter()
            .map(|(_, key)| key)
            .collect(),
    }
}

fn ctrtool_secure_x(keys: &CtrtoolKeys, name: &str) -> AesKey {
    keys.secure_x
        .iter()
        .find(|(entry, _)| entry == name)
        .map(|(_, key)| key.clone())
        .unwrap_or_else(|| panic!("{name} not found in KeyBag.cpp"))
}

#[test]
#[ignore = "needs CITRUSTOOL_DUMP_DIR (and the other CITRUSTOOL_* vars); run with -- --ignored"]
fn derived_keys_match_ctrtool() {
    let [dump_dir, keybag] = env_paths(["CITRUSTOOL_DUMP_DIR", "CITRUSTOOL_CTRTOOL_KEYBAG"]);
    let keys = derived_keys(&dump_dir);
    assert_eq!(keys.len(), DERIVED_KEYS.len());
    let ctrtool = ctrtool_retail_keys(&fs::read_to_string(keybag).expect("KeyBag.cpp is readable"));

    for (slot_id, ctrtool_name) in [
        (0x2C, "NCCH_SECURE_KEY_FW1"),
        (0x25, "NCCH_SECURE_KEY_FW7"),
        (0x18, "NCCH_SECURE_KEY_FW9_3"),
        (0x1B, "NCCH_SECURE_KEY_FW9_6"),
    ] {
        let name = slot(slot_id, KeyKind::X);
        assert!(
            key(&keys, name) == ctrtool_secure_x(&ctrtool, ctrtool_name),
            "{name} differs from ctrtool"
        );
    }

    assert_eq!(
        ctrtool.common.len(),
        6,
        "KeyBag.cpp lists 6 retail common keys"
    );
    let key_x_3d = key(&keys, slot(0x3D, KeyKind::X));
    for (index, expected) in (0u8..6).zip(&ctrtool.common) {
        let normal = scramble(&key_x_3d, &key(&keys, KeyName::CommonY { index }));
        assert!(normal == *expected, "common{index} differs from ctrtool");
    }
}
