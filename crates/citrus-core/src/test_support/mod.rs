//! Builders for synthetic 3DS structures used by unit tests. Test-only.

pub mod cia;
pub mod ncch;

use crate::crypto::aes_ctr_apply;
use crate::keys::{AesKey, scramble};

const MEDIA_UNIT: usize = 0x200;

fn align_media(len: usize) -> usize {
    len.div_ceil(MEDIA_UNIT) * MEDIA_UNIT
}

/// Builds an NCCH (format version 2, crypto method 0) whose ExeFS holds `exefs_files`.
pub fn build_ncch(
    key_x_2c: &AesKey,
    key_y: [u8; 16],
    partition_id: u64,
    exefs_files: &[(&str, &[u8])],
    encrypted: bool,
) -> Vec<u8> {
    let mut exefs = vec![0u8; MEDIA_UNIT];
    let mut data_offset = 0usize;
    for (i, (name, data)) in exefs_files.iter().enumerate() {
        let entry = &mut exefs[i * 16..i * 16 + 16];
        entry[..name.len()].copy_from_slice(name.as_bytes());
        entry[8..12].copy_from_slice(&(data_offset as u32).to_le_bytes());
        entry[12..16].copy_from_slice(&(data.len() as u32).to_le_bytes());
        data_offset += align_media(data.len());
    }
    for (_, data) in exefs_files {
        let start = exefs.len();
        exefs.extend_from_slice(data);
        exefs.resize(start + align_media(data.len()), 0);
    }
    if encrypted {
        let mut counter = [0u8; 16];
        counter[..8].copy_from_slice(&partition_id.to_be_bytes());
        counter[8] = 2;
        aes_ctr_apply(
            &scramble(key_x_2c, &AesKey::from_bytes(key_y)),
            &counter,
            &mut exefs,
        );
    }

    let mut ncch = vec![0u8; MEDIA_UNIT];
    ncch[..16].copy_from_slice(&key_y);
    ncch[0x100..0x104].copy_from_slice(b"NCCH");
    ncch[0x108..0x110].copy_from_slice(&partition_id.to_le_bytes());
    ncch[0x112..0x114].copy_from_slice(&2u16.to_le_bytes());
    ncch[0x118..0x120].copy_from_slice(&partition_id.to_le_bytes());
    ncch[0x18F] = if encrypted { 0x00 } else { 0x04 };
    ncch[0x1A0..0x1A4].copy_from_slice(&1u32.to_le_bytes());
    ncch[0x1A4..0x1A8].copy_from_slice(&((exefs.len() / MEDIA_UNIT) as u32).to_le_bytes());
    ncch.extend_from_slice(&exefs);
    ncch
}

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
