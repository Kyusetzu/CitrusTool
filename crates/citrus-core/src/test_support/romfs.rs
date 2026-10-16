//! Builders for synthetic RomFS images: the IVFC hash tree and the RomFS level-3 tables.

use sha2::{Digest, Sha256};

const BLOCK: usize = 0x1000;

fn align(value: usize, to: usize) -> usize {
    value.next_multiple_of(to)
}

/// SHA-256 of every `BLOCK`-sized block of `level` (the last one zero-padded).
fn block_hashes(level: &[u8]) -> Vec<u8> {
    level
        .chunks(BLOCK)
        .flat_map(|chunk| {
            let mut block = chunk.to_vec();
            block.resize(BLOCK, 0);
            Sha256::digest(&block).to_vec()
        })
        .collect()
}

/// An IVFC image around `level3` as makerom builds it: 0x1000-byte blocks, logical offsets
/// 0 then 0x1000-aligned, physical order header + master hash, level 2 (data), level 0, level 1,
/// each 0x1000-aligned, zero padding.
pub fn build_ivfc(level3: &[u8]) -> Vec<u8> {
    let level1 = block_hashes(level3);
    let level0 = block_hashes(&level1);
    let master = block_hashes(&level0);
    let logical0 = 0usize;
    let logical1 = align(logical0 + level0.len(), BLOCK);
    let logical2 = align(logical1 + level1.len(), BLOCK);
    let mut image = vec![0u8; 0x60];
    image[0..4].copy_from_slice(b"IVFC");
    image[4..8].copy_from_slice(&0x1_0000u32.to_le_bytes());
    image[8..12].copy_from_slice(&(master.len() as u32).to_le_bytes());
    for (i, (logical, size)) in [
        (logical0, level0.len()),
        (logical1, level1.len()),
        (logical2, level3.len()),
    ]
    .into_iter()
    .enumerate()
    {
        let at = 0x0C + 0x18 * i;
        image[at..at + 8].copy_from_slice(&(logical as u64).to_le_bytes());
        image[at + 8..at + 16].copy_from_slice(&(size as u64).to_le_bytes());
        image[at + 16..at + 20].copy_from_slice(&12u32.to_le_bytes());
    }
    image[0x54..0x58].copy_from_slice(&0x5Cu32.to_le_bytes());
    image.extend_from_slice(&master);
    for level in [level3, &level0, &level1] {
        image.resize(align(image.len(), BLOCK), 0);
        image.extend_from_slice(level);
    }
    image.resize(align(image.len(), BLOCK), 0);
    image
}
