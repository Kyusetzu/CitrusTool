//! Builders for synthetic 3DS structures used by unit tests. Test-only.

use crate::crypto::aes_ctr_apply;
use crate::keys::{AesKey, scramble};

const MEDIA_UNIT: usize = 0x200;

fn align_media(len: usize) -> usize {
    len.div_ceil(MEDIA_UNIT) * MEDIA_UNIT
}

/// Builds an NCCH (format version 2, crypto method 0) whose ExeFS holds `exefs_files`.
pub(crate) fn build_ncch(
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
