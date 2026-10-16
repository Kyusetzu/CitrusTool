//! Opt-in verification of key derivation against the owner's real console dump.
//!
//! Both tests are ignored by default, so a plain `cargo test` reports them as ignored. Run them
//! with `-- --ignored` and these variables set; a test fails and names the variable when one is
//! missing:
//!
//! - `CITRUSTOOL_DUMP_DIR`: the dump folder made by `tools/gm9/CitrusToolDump.lua`
//! - `CITRUSTOOL_CTRTOOL_KEYBAG`: ctrtool's `src/KeyBag.cpp`
//! - `CITRUSTOOL_CIA_DIR`: a folder with at least four test CIAs
//!
//! From the repository root, with the dump folder of your console:
//!
//! ```text
//! CITRUSTOOL_DUMP_DIR="$HOME/.config/citrustool/dumps/<dump-folder>" \
//! CITRUSTOOL_CTRTOOL_KEYBAG="$PWD/Project_CTR/ctrtool/src/KeyBag.cpp" \
//! CITRUSTOOL_CIA_DIR="$PWD" \
//! cargo test -p citrus-core --test real_dump -- --ignored
//! ```
//!
//! The tests only read the dump and never print key values: every comparison uses a fixed failure
//! message.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use citrus_core::crypto::aes_cbc_decrypt;
use citrus_core::formats::ncch::NcchHeader;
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

/// Decrypts the ticket's title key and the first block of content 0, and parses it as NCCH.
fn cia_title_key_and_first_block(cia: &Path, common_normal: &[AesKey; 6]) -> NcchHeader {
    let read_u32 =
        |bytes: &[u8], at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let align = |len: u64| len.div_ceil(64) * 64;
    let mut file = File::open(cia).expect("CIA is readable");
    let mut header = [0u8; 0x20];
    file.read_exact(&mut header).expect("CIA header");
    let (header_len, cert_len, ticket_len, tmd_len) = (
        u64::from(read_u32(&header, 0x00)),
        u64::from(read_u32(&header, 0x08)),
        u64::from(read_u32(&header, 0x0C)),
        u64::from(read_u32(&header, 0x10)),
    );
    let ticket_offset = align(header_len) + align(cert_len);
    let content_offset = ticket_offset + align(ticket_len) + align(tmd_len);

    let mut ticket = vec![0u8; ticket_len as usize];
    file.seek(SeekFrom::Start(ticket_offset)).unwrap();
    file.read_exact(&mut ticket).expect("ticket");
    assert_eq!(
        &ticket[..4],
        &[0x00, 0x01, 0x00, 0x04],
        "ticket has an RSA-2048 SHA-256 signature"
    );
    let body = 4 + 0x100 + 0x3C;
    let common_index = usize::from(ticket[body + 0xB1]);
    let mut iv = [0u8; 16];
    iv[..8].copy_from_slice(&ticket[body + 0x9C..body + 0xA4]);
    let mut title_key =
        Zeroizing::new(<[u8; 16]>::try_from(&ticket[body + 0x7F..body + 0x8F]).unwrap());
    aes_cbc_decrypt(&common_normal[common_index], &iv, &mut title_key[..]).unwrap();

    let mut block = Zeroizing::new(vec![0u8; 0x200]);
    file.seek(SeekFrom::Start(content_offset)).unwrap();
    file.read_exact(&mut block).expect("content 0");
    aes_cbc_decrypt(&AesKey::from_bytes(*title_key), &[0; 16], &mut block).unwrap();
    NcchHeader::parse(&block).unwrap_or_else(|err| panic!("{}: {err}", cia.display()))
}

#[test]
#[ignore = "needs CITRUSTOOL_DUMP_DIR (and the other CITRUSTOOL_* vars); run with -- --ignored"]
fn derived_keys_decrypt_all_test_cias() {
    let [dump_dir, cia_dir] = env_paths(["CITRUSTOOL_DUMP_DIR", "CITRUSTOOL_CIA_DIR"]);
    let keys = derived_keys(&dump_dir);
    let key_x_3d = key(&keys, slot(0x3D, KeyKind::X));
    let common_normal: [AesKey; 6] = std::array::from_fn(|i| {
        scramble(&key_x_3d, &key(&keys, KeyName::CommonY { index: i as u8 }))
    });

    let mut checked = 0;
    for entry in fs::read_dir(&cia_dir).expect("CIA folder is readable") {
        let path = entry.unwrap().path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("cia") {
            continue;
        }
        cia_title_key_and_first_block(&path, &common_normal);
        checked += 1;
    }
    assert!(checked >= 4, "expected at least four CIAs, found {checked}");
}
