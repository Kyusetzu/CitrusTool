//! Synthetic CCIs (NCSD game card images) for tests.

use crate::keys::KeySet;
use crate::test_support::ncch::{NcchSpec, build_ncch_spec};

/// Everything a synthetic CCI is built from. Partitions are placed back to back from 0x4000.
#[derive(Debug, Clone)]
pub struct CciSpec {
    /// (partition index, NCCH bytes)
    pub partitions: Vec<(u8, Vec<u8>)>,
    pub media_type: u8,
    pub media_blocks: u32,
    pub writable_region: u32,
    pub fill: u8,
    pub trimmed: bool,
    /// Blocks of fill in front of every partition (0 = back to back from 0x4000).
    pub gap_blocks: u32,
}

const BLOCK: u64 = 0x200;

impl CciSpec {
    /// Partition 0 = the encrypted sample CXI with RomFS, 1 = the sample manual CFA, 7 = a system
    /// update CFA; Card2, 0x1000 blocks of 0x200, fill 0xFF, untrimmed, no gaps.
    pub fn sample(keys: &KeySet) -> CciSpec {
        let update = NcchSpec {
            partition_id: 0x1810_0000_00AB_C000,
            // content type 1 (system update), form type 1 (CFA)
            form_and_type: 0x05,
            ..NcchSpec::sample_cfa_with_romfs()
        };
        CciSpec {
            partitions: vec![
                (
                    0,
                    build_ncch_spec(&NcchSpec::sample_cxi_with_romfs(true), keys),
                ),
                (1, build_ncch_spec(&NcchSpec::sample_cfa_with_romfs(), keys)),
                (7, build_ncch_spec(&update, keys)),
            ],
            media_type: 2,
            media_blocks: 0x1000,
            writable_region: 0x0C00,
            fill: 0xFF,
            trimmed: false,
            gap_blocks: 0,
        }
    }
}

fn put(buf: &mut [u8], at: usize, bytes: &[u8]) {
    buf[at..at + bytes.len()].copy_from_slice(bytes);
}

/// The CCI image of `spec`.
pub fn build_cci(spec: &CciSpec) -> Vec<u8> {
    let mut header = vec![spec.fill; 0x4000];
    header[..0x1000].fill(0);
    put(&mut header, 0x100, b"NCSD");
    put(&mut header, 0x104, &spec.media_blocks.to_le_bytes());
    let first = &spec.partitions[0].1;
    put(&mut header, 0x108, &first[0x118..0x120]); // media ID = partition 0's program ID
    // flags: card device, media platform CTR, media type, block size log 0
    header[0x188 + 3] = 1;
    header[0x188 + 4] = 1;
    header[0x188 + 5] = spec.media_type;
    let mut offset = 0x4000u64;
    let mut image = Vec::new();
    for (index, ncch) in &spec.partitions {
        let i = usize::from(*index);
        offset += u64::from(spec.gap_blocks) * BLOCK;
        let size = (ncch.len() as u64).next_multiple_of(BLOCK);
        put(
            &mut header,
            0x120 + 8 * i,
            &((offset / BLOCK) as u32).to_le_bytes(),
        );
        put(
            &mut header,
            0x124 + 8 * i,
            &((size / BLOCK) as u32).to_le_bytes(),
        );
        put(&mut header, 0x190 + 8 * i, &ncch[0x108..0x110]);
        let mut part = ncch.clone();
        part.resize(size as usize, 0);
        image.push((offset, part));
        offset += size;
    }
    put(&mut header, 0x200, &spec.writable_region.to_le_bytes());
    put(&mut header, 0x300, &offset.to_le_bytes());
    put(&mut header, 0x310, &0x10u16.to_le_bytes());
    // initial data: a recognisable dummy, not a key
    header[0x1000..0x1100].fill(0x11);
    put(&mut header, 0x1100, &first[0x100..0x200]);
    let mut out = header;
    for (at, part) in image {
        out.resize(at as usize, spec.fill);
        out.extend_from_slice(&part);
    }
    if !spec.trimmed {
        out.resize((u64::from(spec.media_blocks) * BLOCK) as usize, spec.fill);
    }
    out
}
