//! Synthetic archives for tests (here and in other crates). They follow the layout measured on
//! real files: sub-files back to back from 0, each slot padded with 0xFF to the archive's
//! alignment, plus `extra` bytes of further padding where a test asks for an odd slot.

/// One sub-file: its bit in the FATB vector, its bytes and extra padding after its slot.
pub type SubSpec = (u8, Vec<u8>, usize);

fn align(v: usize, a: usize) -> usize {
    v.div_ceil(a) * a
}

/// A GARC of `version` (0x0400 or 0x0600) whose slots end on multiples of `pad` (v6 stores it;
/// v4 always uses 4 on real files, but a test may lay out with another value).
pub fn garc_bytes(version: u16, pad: u32, entries: &[Vec<SubSpec>]) -> Vec<u8> {
    let header_size: usize = if version == 0x0600 { 0x24 } else { 0x1C };
    let mut fatb = Vec::new();
    let mut data = Vec::new();
    let mut offsets = Vec::new();
    let mut total = 0u32;
    let mut largest = 0usize;
    for subs in entries {
        offsets.push(fatb.len() as u32);
        let vector = subs.iter().fold(0u32, |v, s| v | 1 << s.0);
        fatb.extend(vector.to_le_bytes());
        let mut sorted: Vec<&SubSpec> = subs.iter().collect();
        sorted.sort_by_key(|s| s.0);
        for (_, bytes, extra) in sorted {
            let start = data.len();
            data.extend(bytes);
            let end = align(data.len(), pad as usize) + extra;
            data.resize(end, 0xFF);
            for v in [start, end, bytes.len()] {
                fatb.extend((v as u32).to_le_bytes());
            }
            total += 1;
            largest = largest.max(bytes.len());
        }
    }
    let fato_size = 12 + 4 * offsets.len();
    let fatb_size = 12 + fatb.len();
    let data_offset = header_size + fato_size + fatb_size + 12;
    let mut out = Vec::new();
    out.extend(b"CRAG");
    out.extend((header_size as u32).to_le_bytes());
    out.extend(0xFEFFu16.to_le_bytes());
    out.extend(version.to_le_bytes());
    out.extend(4u32.to_le_bytes());
    out.extend((data_offset as u32).to_le_bytes());
    out.extend(((data_offset + data.len()) as u32).to_le_bytes());
    if version == 0x0600 {
        out.extend((align(largest, pad as usize) as u32).to_le_bytes());
        out.extend((largest as u32).to_le_bytes());
        out.extend(pad.to_le_bytes());
    } else {
        out.extend((largest as u32).to_le_bytes());
    }
    out.extend(b"OTAF");
    out.extend((fato_size as u32).to_le_bytes());
    out.extend((offsets.len() as u16).to_le_bytes());
    out.extend(0xFFFFu16.to_le_bytes());
    for o in offsets {
        out.extend(o.to_le_bytes());
    }
    out.extend(b"BTAF");
    out.extend((fatb_size as u32).to_le_bytes());
    out.extend(total.to_le_bytes());
    out.extend(fatb);
    out.extend(b"BMIF");
    out.extend(12u32.to_le_bytes());
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    out
}

/// A two-letter pack: the table, zeros up to the first member on a multiple of `align`, and each
/// member padded with zeros to a multiple of `align`.
pub fn pack_bytes(magic: &[u8; 2], align: usize, members: &[&[u8]]) -> Vec<u8> {
    let table_end = 4 + 4 * (members.len() + 1);
    let mut out = Vec::new();
    out.extend(magic);
    out.extend((members.len() as u16).to_le_bytes());
    let mut at = self::align(table_end, align);
    let mut offsets = vec![at];
    let mut body = Vec::new();
    for m in members {
        body.extend(*m);
        body.resize(self::align(body.len(), align), 0);
        at = self::align(table_end, align) + body.len();
        offsets.push(at);
    }
    for o in offsets {
        out.extend((o as u32).to_le_bytes());
    }
    out.resize(self::align(table_end, align), 0);
    out.extend(body);
    out
}
