//! Builders for synthetic NCCH parts: ExHeader, ExeFS and whole NCCHs.

use sha2::{Digest, Sha256};

fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
    bytes[at..at + value.len()].copy_from_slice(value);
}

/// A 0x800-byte ExHeader plus access descriptor with fixed, recognisable values.
pub fn build_exheader(name: &str, compressed: bool, program_id: u64) -> Vec<u8> {
    let mut exheader = vec![0u8; 0x800];
    put(&mut exheader, 0x000, name.as_bytes());
    exheader[0x00D] = 0x02 | u8::from(compressed);
    put(&mut exheader, 0x00E, &3u16.to_le_bytes());
    for (at, values) in [
        (0x010, [0x0010_0000u32, 0x10, 0xF00C]),
        (0x020, [0x0011_0000, 2, 0x1234]),
        (0x030, [0x0011_2000, 1, 0x456]),
    ] {
        for (i, value) in values.into_iter().enumerate() {
            put(&mut exheader, at + 4 * i, &value.to_le_bytes());
        }
    }
    put(&mut exheader, 0x01C, &0x4000u32.to_le_bytes());
    put(&mut exheader, 0x03C, &0x789u32.to_le_bytes());
    put(
        &mut exheader,
        0x040,
        &0x0004_0130_0000_2402u64.to_le_bytes(),
    );
    put(
        &mut exheader,
        0x048,
        &0x0004_0130_0000_1502u64.to_le_bytes(),
    );
    put(&mut exheader, 0x1C0, &0x40_0000u64.to_le_bytes());
    put(&mut exheader, 0x1C8, &program_id.to_le_bytes());
    put(&mut exheader, 0x200, &program_id.to_le_bytes());
    put(&mut exheader, 0x208, &2u32.to_le_bytes());
    exheader[0x400..].fill(0xAD);
    exheader
}

/// An ExeFS: the 0x200-byte header (files at 0x200-aligned offsets, SHA-256 of each file's exact
/// bytes at 0x1E0 - 0x20 * i), then the data, each file zero-padded to 0x200.
pub fn build_exefs(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut exefs = vec![0u8; 0x200];
    let mut offset = 0usize;
    for (i, (name, data)) in files.iter().enumerate() {
        put(&mut exefs, 0x10 * i, name.as_bytes());
        put(&mut exefs, 0x10 * i + 8, &(offset as u32).to_le_bytes());
        put(
            &mut exefs,
            0x10 * i + 12,
            &(data.len() as u32).to_le_bytes(),
        );
        put(&mut exefs, 0x1E0 - 0x20 * i, &Sha256::digest(data));
        offset += data.len().next_multiple_of(0x200);
    }
    for (_, data) in files {
        let start = exefs.len();
        exefs.extend_from_slice(data);
        exefs.resize(start + data.len().next_multiple_of(0x200), 0);
    }
    exefs
}
