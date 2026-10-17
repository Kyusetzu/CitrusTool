//! Builders for synthetic 3DS structures used by unit tests. Test-only.

pub mod cci;
pub mod cia;
pub mod ncch;
pub mod romfs;
pub mod rsa;

use crate::crypto::aes_ctr_apply;
use crate::keys::{AesKey, KeyKind, KeyName, KeySet, scramble};

pub use ncch::{dummy_keys, dummy_keys_without};

/// A BLZ-compressed `.code`: raw prefix `XY`, then literals `A B C` and one back-reference
/// (length 18, distance 3), which decompresses to `"XY" + "ABC" * 7`.
pub const BLZ_VECTOR: [u8; 16] = [
    b'X', b'Y', // raw prefix, P = 2
    0x00, 0xF0, b'A', b'B', b'C',
    0x10, // stream: ref (v = 0xF000), literals, flag 0b0001_0000
    0x0E, 0x00, 0x00, 0x08, // w0: E = 14 (N - P), H = 8
    0x07, 0x00, 0x00, 0x00, // delta = 23 - 16
];

/// Builds an NCCH (format version 2, crypto method 0) whose ExeFS holds `exefs_files`.
pub fn build_ncch(
    key_x_2c: &AesKey,
    key_y: [u8; 16],
    partition_id: u64,
    exefs_files: &[(&str, &[u8])],
    encrypted: bool,
) -> Vec<u8> {
    let mut keys = KeySet::new();
    keys.insert(
        KeyName::Slot {
            slot: 0x2C,
            kind: KeyKind::X,
        },
        key_x_2c.clone(),
    )
    .expect("valid key name");
    let spec = ncch::NcchSpec {
        key_y,
        partition_id,
        program_id: partition_id,
        format_version: 2,
        method: 0,
        other_flags: if encrypted { 0x00 } else { 0x04 },
        form_and_type: 0x03,
        media_unit_log: 0,
        product_code: String::new(),
        exheader: None,
        logo: vec![],
        plain: vec![],
        exefs_files: exefs_files
            .iter()
            .map(|(name, data)| (name.to_string(), data.to_vec()))
            .collect(),
        romfs: vec![],
        seed: None,
    };
    ncch::build_ncch_spec(&spec, &keys)
}

const MEDIA_UNIT: usize = 0x200;
const ARM9_HEADER_LEN: usize = 0x800;

/// Builds an ARM9 section: a 0x800 header, `binary` encrypted with `scramble(binary_key_x, key_y)`
/// and `ctr`, then `tail` unencrypted (the loader region).
pub fn build_arm9_section(
    enc_key_x_15: [u8; 16],
    key_y: [u8; 16],
    ctr: [u8; 16],
    enc_key_x_16: [u8; 16],
    binary: &[u8],
    binary_key_x: &AesKey,
    tail: &[u8],
) -> Vec<u8> {
    let mut section = vec![0u8; ARM9_HEADER_LEN];
    section[0x00..0x10].copy_from_slice(&enc_key_x_15);
    section[0x10..0x20].copy_from_slice(&key_y);
    section[0x20..0x30].copy_from_slice(&ctr);
    let size = binary.len().to_string();
    section[0x30..0x30 + size.len()].copy_from_slice(size.as_bytes());
    section[0x60..0x70].copy_from_slice(&enc_key_x_16);
    let mut encrypted = binary.to_vec();
    aes_ctr_apply(
        &scramble(binary_key_x, &AesKey::from_bytes(key_y)),
        &ctr,
        &mut encrypted,
    );
    section.extend_from_slice(&encrypted);
    section.extend_from_slice(tail);
    section
}

/// Builds a FIRM image: two dummy ARM11 sections (copy method 1) and `arm9_section` at offset
/// 0x200 (copy method 0) as section 2.
pub fn build_firm(arm9_section: &[u8]) -> Vec<u8> {
    let mut firm = vec![0u8; MEDIA_UNIT];
    firm[..4].copy_from_slice(b"FIRM");
    firm[0x08..0x0C].copy_from_slice(&0x1FF0_0000u32.to_le_bytes());
    firm[0x0C..0x10].copy_from_slice(&0x0800_6000u32.to_le_bytes());
    let arm11_start = (MEDIA_UNIT + arm9_section.len()) as u32;
    let sections: [(u32, u32, u32, u32); 3] = [
        (arm11_start, 0x1FF0_0000, 0x10, 1),
        (arm11_start + 0x10, 0x1FF8_0000, 0x10, 1),
        (MEDIA_UNIT as u32, 0x0800_6000, arm9_section.len() as u32, 0),
    ];
    for (i, (offset, load, size, method)) in sections.into_iter().enumerate() {
        let at = 0x40 + i * 0x30;
        for (j, value) in [offset, load, size, method].into_iter().enumerate() {
            firm[at + j * 4..at + j * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
    }
    firm.extend_from_slice(arm9_section);
    firm.extend_from_slice(&[0xEE; 0x20]);
    firm
}
