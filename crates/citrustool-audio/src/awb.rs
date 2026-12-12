//! AWB (`AFS2`): CRI's wave bank, a plain list of waves (HCA, ADX or CWAV) by cue ID.
//!
//! Layout (Mario & Sonic, 1,101 banks): `AFS2`, a version byte, the offset size (2 or 4), the ID
//! size (u16, 2), the entry count (u32), the alignment (u16) and a subkey (u16); then the IDs and
//! `count + 1` offsets, little-endian. Entry `k` starts at offset `k` aligned up and ends at offset
//! `k + 1`, unaligned; the first offset is the table's end, the last the file's.

use std::collections::BTreeMap;
use std::ops::Range;

use crate::AudioError;

const WHAT: &str = "AWB";

/// A wave bank's table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Awb {
    pub ids: Vec<u32>,
    /// Each entry's bytes in the file.
    pub entries: Vec<Range<usize>>,
    pub align: u16,
    pub osize: u8,
    pub isize: u8,
    pub subkey: u16,
    /// Where offset `k` is stored.
    offsets_at: usize,
}

fn le(b: &[u8], at: usize, n: usize) -> Option<u64> {
    let s = b.get(at..at.checked_add(n)?)?;
    Some(s.iter().rev().fold(0, |v, &x| (v << 8) | u64::from(x)))
}

/// Whether `head` starts as a wave bank.
pub fn is_awb(head: &[u8]) -> bool {
    head.starts_with(b"AFS2")
}

/// The table of the wave bank `b`, checked: offsets rising and inside the file.
pub fn read(b: &[u8]) -> Result<Awb, AudioError> {
    let bad = |why: &str| AudioError::format(WHAT, why.to_string());
    if !is_awb(b) {
        return Err(bad("no AFS2 magic"));
    }
    let short = || bad("the table ends early");
    let osize = *b.get(5).ok_or_else(short)?;
    let isize = le(b, 6, 2).ok_or_else(short)? as u8;
    if !matches!(osize, 2 | 4) || !matches!(isize, 2 | 4) {
        return Err(AudioError::Unsupported(format!(
            "an AWB with {osize}-byte offsets and {isize}-byte IDs"
        )));
    }
    let count = le(b, 8, 4).ok_or_else(short)? as usize;
    let align = le(b, 12, 2).ok_or_else(short)? as u16;
    let subkey = le(b, 14, 2).ok_or_else(short)? as u16;
    if count > b.len() / 2 {
        return Err(bad("more entries than the file can hold"));
    }
    let ids = (0..count)
        .map(|k| le(b, 16 + k * usize::from(isize), usize::from(isize)).map(|v| v as u32))
        .collect::<Option<Vec<u32>>>()
        .ok_or_else(short)?;
    let offsets_at = 16 + count * usize::from(isize);
    let offs = (0..=count)
        .map(|k| le(b, offsets_at + k * usize::from(osize), usize::from(osize)))
        .collect::<Option<Vec<u64>>>()
        .ok_or_else(short)?;
    let table_end = offsets_at + (count + 1) * usize::from(osize);
    if offs[0] < table_end as u64 {
        return Err(bad("the first entry overlaps the table"));
    }
    let mut entries = Vec::with_capacity(count);
    for k in 0..count {
        let start = offs[k].next_multiple_of(u64::from(align.max(1)));
        let end = offs[k + 1];
        if start > end || end > b.len() as u64 {
            return Err(bad(
                "an entry lies outside the file or before the one before it",
            ));
        }
        entries.push(start as usize..end as usize);
    }
    Ok(Awb {
        ids,
        entries,
        align,
        osize,
        isize,
        subkey,
        offsets_at,
    })
}

/// The wave bank `b` with the entries in `new` (by index) replaced: IDs, alignment, sizes and
/// subkey kept, offsets recomputed (each entry at the end before it aligned up, zeros between).
/// The bytes before the first replaced entry are copied as they are; with nothing replaced the
/// bank comes back byte for byte. Refused when an offset outgrows the offset size.
pub fn replace(b: &[u8], new: &BTreeMap<usize, Vec<u8>>) -> Result<Vec<u8>, AudioError> {
    let awb = read(b)?;
    if let Some((&k, _)) = new.iter().find(|(k, _)| **k >= awb.entries.len()) {
        return Err(AudioError::format(WHAT, format!("no entry {k}")));
    }
    let Some(&first) = new.keys().next() else {
        return Ok(b.to_vec());
    };
    let align = u64::from(awb.align.max(1));
    let mut out = b[..awb.entries[first].start].to_vec();
    let mut ends = Vec::with_capacity(awb.entries.len());
    for (k, r) in awb.entries.iter().enumerate() {
        if k < first {
            ends.push(r.end as u64);
            continue;
        }
        let start = (out.len() as u64).next_multiple_of(align) as usize;
        out.resize(start, 0);
        out.extend_from_slice(new.get(&k).map_or(&b[r.clone()], Vec::as_slice));
        ends.push(out.len() as u64);
    }
    // the original's trailing bytes past its last entry (padding) keep their length
    let last = awb.entries.last().map_or(b.len(), |r| r.end);
    out.extend_from_slice(&b[last..]);
    let osize = usize::from(awb.osize);
    let max = if osize == 2 { 0xFFFF } else { 0xFFFF_FFFF };
    for (k, end) in ends.iter().enumerate() {
        if *end > max {
            return Err(AudioError::Audio(format!(
                "the wave bank would be larger than its {osize}-byte offsets can state"
            )));
        }
        let at = awb.offsets_at + (k + 1) * osize;
        out[at..at + osize].copy_from_slice(&end.to_le_bytes()[..osize]);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bank of `waves` aligned to `align` with `osize`-byte offsets.
    pub(crate) fn bank(waves: &[&[u8]], align: u16, osize: u8) -> Vec<u8> {
        crate::testing::awb_bytes(waves, align, osize)
    }

    #[test]
    fn awb_reads_and_rebuilds() {
        let b = bank(&[b"first", b"second wave", b"3"], 0x20, 4);
        let awb = read(&b).unwrap();
        assert_eq!(awb.ids, [0, 1, 2]);
        assert_eq!(&b[awb.entries[1].clone()], b"second wave");
        assert_eq!(awb.entries[0].start % 0x20, 0);
        assert_eq!(replace(&b, &BTreeMap::new()).unwrap(), b);
        let same = BTreeMap::from([(1, b"second wave".to_vec())]);
        assert_eq!(replace(&b, &same).unwrap(), b);
    }

    #[test]
    fn awb_replaces_a_wave() {
        let b = bank(&[b"first", b"second wave", b"3"], 0x20, 4);
        let longer = vec![9u8; 111];
        let out = replace(&b, &BTreeMap::from([(1, longer.clone())])).unwrap();
        let awb = read(&out).unwrap();
        assert_eq!(&out[awb.entries[0].clone()], b"first");
        assert_eq!(&out[awb.entries[1].clone()], &longer[..]);
        assert_eq!(&out[awb.entries[2].clone()], b"3");
        assert!(awb.entries.iter().all(|r| r.start % 0x20 == 0));
        assert_eq!(awb.entries[2].end, out.len());
        // bytes past the last entry are copied, not zeroed
        let mut tailed = b.clone();
        tailed.extend(b"tail");
        let out = replace(&tailed, &BTreeMap::from([(0, b"1".to_vec())])).unwrap();
        assert!(out.ends_with(b"tail"));
    }

    #[test]
    fn awb_refuses_offsets_past_its_size() {
        let b = bank(&[b"a", b"b"], 4, 2);
        let err = replace(&b, &BTreeMap::from([(0, vec![0u8; 0x1_0000])])).unwrap_err();
        assert!(err.to_string().contains("2-byte offsets"), "{err}");
        assert!(read(b"AFS2\x01\x04\x02\x00").is_err());
        assert!(replace(&b, &BTreeMap::from([(5, vec![1])])).is_err());
    }
}
