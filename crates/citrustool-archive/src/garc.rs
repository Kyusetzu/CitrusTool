//! GARC (magic `CRAG`): Game Freak's archive of numbered entries, versions 0x0400 (X/Y, ORAS)
//! and 0x0600 (Sun/Moon, Ultra). A header, then FATO (one offset per entry into FATB), FATB (per
//! entry a u32 bit vector and one start/end/length triple per set bit), FIMB (the data).
//!
//! Measured on real files: the FATB count is the number of sub-files over all entries (equal to
//! the entry count only when every entry has one); sub-files lie back to back from 0, each slot
//! ends on `align(start + length, pad)` and is padded with 0xFF; `pad` is 4 in v4 and stored in
//! the v6 header. v4 stores the largest length; v6 the largest length padded and unpadded.

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom, Write};

use crate::ArchiveError;

const WHAT: &str = "GARC";
/// The largest FATO or FATB this reads (65,535 entries with 32 sub-files each need about 25 MB).
const MAX_TABLE: u64 = 32 << 20;

/// A GARC's tables, enough to read any sub-file and to write the archive again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Garc {
    pub version: u16,
    pub entries: Vec<Entry>,
    /// The header, FATO, FATB and FIMB header as stored (fields are patched when writing).
    header: Vec<u8>,
    fato: Vec<u8>,
    fatb: Vec<u8>,
    fimb: Vec<u8>,
    /// Where each sub-file's triple sits in `fatb`, entry by entry.
    triples: Vec<Vec<usize>>,
    data_offset: u64,
    data_size: u64,
    /// Bytes after the FIMB data (none in real files), kept as they are.
    source_len: u64,
    pad: u64,
}

/// One numbered entry: its sub-files, one per set bit of the FATB vector, in bit order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub subs: Vec<Sub>,
}

/// One sub-file; offsets are relative to the FIMB data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sub {
    pub bit: u8,
    pub start: u64,
    pub end: u64,
    pub length: u64,
}

impl Garc {
    /// Where the FIMB data starts in the file.
    pub fn data_offset(&self) -> u64 {
        self.data_offset
    }

    /// The alignment a rewritten slot ends on (relative to the FIMB data).
    pub fn padding(&self) -> u64 {
        self.pad
    }

    /// The sub-file `sub` of `entry`, if there is one.
    pub fn sub(&self, entry: usize, sub: usize) -> Option<&Sub> {
        self.entries.get(entry)?.subs.get(sub)
    }
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn put_u32(b: &mut [u8], at: usize, v: u64) -> Result<(), ArchiveError> {
    let v = u32::try_from(v).map_err(|_| ArchiveError::format(WHAT, "larger than 4 GiB"))?;
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    Ok(())
}

fn align(v: u64, a: u64) -> u64 {
    v.div_ceil(a) * a
}

/// Reads `size` bytes at `at`, after checking they lie inside the file.
fn read_at(
    r: &mut (impl Read + Seek),
    at: u64,
    size: u64,
    len: u64,
) -> Result<Vec<u8>, ArchiveError> {
    if at.checked_add(size).is_none_or(|end| end > len) {
        return Err(ArchiveError::format(WHAT, "a section runs past the end"));
    }
    r.seek(SeekFrom::Start(at))?;
    let mut out = vec![0; size as usize];
    r.read_exact(&mut out)?;
    Ok(out)
}

/// A section that starts with `magic` and its u32 size, read whole (`size` bounded).
fn section(
    r: &mut (impl Read + Seek),
    at: u64,
    magic: &[u8; 4],
    len: u64,
) -> Result<Vec<u8>, ArchiveError> {
    let head = read_at(r, at, 12, len)?;
    if &head[..4] != magic {
        return Err(ArchiveError::format(
            WHAT,
            format!("no {} section", String::from_utf8_lossy(magic)),
        ));
    }
    let size = u64::from(u32_at(&head, 4));
    if !(12..=MAX_TABLE).contains(&size) {
        return Err(ArchiveError::format(WHAT, "a section size out of range"));
    }
    read_at(r, at, size, len)
}

/// The header and tables of a GARC; the data is not read.
pub fn read_tables(r: &mut (impl Read + Seek)) -> Result<Garc, ArchiveError> {
    let len = r.seek(SeekFrom::End(0))?;
    let head = read_at(r, 0, 12, len)?;
    if &head[..4] != b"CRAG" {
        return Err(ArchiveError::format(WHAT, "no CRAG magic"));
    }
    let header_size = u64::from(u32_at(&head, 4));
    if u16_at(&head, 8) != 0xFEFF {
        return Err(ArchiveError::Unsupported("a big-endian GARC".into()));
    }
    let version = u16_at(&head, 10);
    let least = match version {
        0x0400 => 0x1C,
        0x0600 => 0x24,
        v => return Err(ArchiveError::Unsupported(format!("GARC version {v:#06x}"))),
    };
    if !(least..=0x100).contains(&header_size) {
        return Err(ArchiveError::format(WHAT, "a header size out of range"));
    }
    let header = read_at(r, 0, header_size, len)?;
    let pad = if version == 0x0600 {
        u64::from(u32_at(&header, 0x20))
    } else {
        4
    };
    if !pad.is_power_of_two() || pad > 1 << 16 {
        return Err(ArchiveError::format(WHAT, "a padding value out of range"));
    }
    let fato = section(r, header_size, b"OTAF", len)?;
    let count = usize::from(u16_at(&fato, 8));
    if 12 + 4 * count > fato.len() {
        return Err(ArchiveError::format(WHAT, "FATO is shorter than its count"));
    }
    let fatb_at = header_size + fato.len() as u64;
    let fatb = section(r, fatb_at, b"BTAF", len)?;
    let fimb_at = fatb_at + fatb.len() as u64;
    let fimb_head = read_at(r, fimb_at, 12, len)?;
    if &fimb_head[..4] != b"BMIF" {
        return Err(ArchiveError::format(WHAT, "no FIMB section"));
    }
    let fimb_size = u64::from(u32_at(&fimb_head, 4));
    if !(12..=0x100).contains(&fimb_size) {
        return Err(ArchiveError::format(
            WHAT,
            "a FIMB header size out of range",
        ));
    }
    let fimb = read_at(r, fimb_at, fimb_size, len)?;
    let data_offset = fimb_at + fimb_size;
    if u64::from(u32_at(&header, 0x10)) != data_offset {
        return Err(ArchiveError::format(
            WHAT,
            "the data offset is not after FIMB",
        ));
    }
    let data_size = u64::from(u32_at(&fimb, 8));
    if data_offset + data_size > len {
        return Err(ArchiveError::format(WHAT, "the data runs past the end"));
    }
    let mut entries = Vec::with_capacity(count);
    let mut triples = Vec::with_capacity(count);
    for i in 0..count {
        let at = usize::try_from(u32_at(&fato, 12 + 4 * i))
            .ok()
            .and_then(|o| o.checked_add(12))
            .filter(|&at| at.checked_add(4).is_some_and(|end| end <= fatb.len()))
            .ok_or_else(|| ArchiveError::format(WHAT, "a FATO offset past FATB"))?;
        let vector = u32_at(&fatb, at);
        let mut subs = Vec::new();
        let mut places = Vec::new();
        let mut t = at + 4;
        for bit in 0..32u8 {
            if vector & 1 << bit == 0 {
                continue;
            }
            if t + 12 > fatb.len() {
                return Err(ArchiveError::format(WHAT, "an entry runs past FATB"));
            }
            let [start, end, length] = [0, 4, 8].map(|k| u64::from(u32_at(&fatb, t + k)));
            if end < start || length > end - start || end > data_size {
                return Err(ArchiveError::format(
                    WHAT,
                    format!("entry {i} out of range"),
                ));
            }
            subs.push(Sub {
                bit,
                start,
                end,
                length,
            });
            places.push(t);
            t += 12;
        }
        entries.push(Entry { subs });
        triples.push(places);
    }
    Ok(Garc {
        version,
        entries,
        header,
        fato,
        fatb,
        fimb,
        triples,
        data_offset,
        data_size,
        source_len: len,
        pad,
    })
}

/// The stored bytes of sub-file `sub` of `entry` (LZ11-packed if the archive keeps it packed).
pub fn read_sub(
    r: &mut (impl Read + Seek),
    g: &Garc,
    entry: usize,
    sub: usize,
) -> Result<Vec<u8>, ArchiveError> {
    let s = g
        .sub(entry, sub)
        .ok_or_else(|| ArchiveError::format(WHAT, format!("no entry {entry}.{sub}")))?;
    read_at(r, g.data_offset + s.start, s.length, g.source_len)
}

/// Copies `n` bytes of `src` from `at` to `out`.
fn copy(
    src: &mut (impl Read + Seek),
    at: u64,
    n: u64,
    out: &mut impl Write,
) -> Result<(), ArchiveError> {
    if n == 0 {
        return Ok(());
    }
    src.seek(SeekFrom::Start(at))?;
    let copied = std::io::copy(&mut src.take(n), out)?;
    if copied != n {
        return Err(ArchiveError::format(
            WHAT,
            "the source is shorter than its tables",
        ));
    }
    Ok(())
}

/// Writes `g` again to `out` with the sub-files in `replace` (keyed by entry and sub index, as
/// stored bytes) in place of the old ones. Every other slot is streamed unchanged from `src`,
/// padding included; a replaced slot ends on the archive's alignment and is padded with 0xFF,
/// later slots move by the difference. With nothing replaced the output equals the source.
///
/// Header fields: the file size and the largest sizes are recomputed when the source's values
/// follow their rule (they do in every real file); a value that does not is kept, a largest size
/// raised only when a replaced sub-file exceeds it, a file size moved by the change in length
/// (so bytes after the data stay counted).
pub fn rewrite(
    src: &mut (impl Read + Seek),
    g: &Garc,
    replace: &BTreeMap<(usize, usize), Vec<u8>>,
    out: &mut impl Write,
) -> Result<(), ArchiveError> {
    if let Some(&(e, s)) = replace.keys().find(|&&(e, s)| g.sub(e, s).is_none()) {
        return Err(ArchiveError::format(WHAT, format!("no entry {e}.{s}")));
    }
    // the new place of every slot, in table order (which is data order in real files)
    let mut fatb = g.fatb.clone();
    let mut old_end = 0u64;
    let mut new_end = 0u64;
    let (mut largest, mut largest_slot) = (0u64, 0u64);
    let (mut was_largest, mut was_largest_slot) = (0u64, 0u64);
    let (mut new_largest, mut new_largest_slot) = (0u64, 0u64);
    let mut plan = Vec::new();
    for (e, entry) in g.entries.iter().enumerate() {
        for (k, s) in entry.subs.iter().enumerate() {
            if s.start < old_end {
                return Err(ArchiveError::Unsupported(
                    "rewriting a GARC whose entries overlap or are out of order".into(),
                ));
            }
            let gap = s.start - old_end;
            let start = new_end + gap;
            let (length, end) = match replace.get(&(e, k)) {
                Some(bytes) => {
                    let length = bytes.len() as u64;
                    (length, align(start + length, g.pad))
                }
                None => (s.length, start + (s.end - s.start)),
            };
            let at = g.triples[e][k];
            put_u32(&mut fatb, at, start)?;
            put_u32(&mut fatb, at + 4, end)?;
            put_u32(&mut fatb, at + 8, length)?;
            // a replaced slot counts with its real span (after an odd gap it is not
            // `align(length, pad)`); untouched ones as the rule has them
            let replaced = replace.contains_key(&(e, k));
            let slot = if replaced {
                end - start
            } else {
                align(length, g.pad)
            };
            largest = largest.max(length);
            largest_slot = largest_slot.max(slot);
            was_largest = was_largest.max(s.length);
            was_largest_slot = was_largest_slot.max(align(s.length, g.pad));
            if replaced {
                new_largest = new_largest.max(length);
                new_largest_slot = new_largest_slot.max(slot);
            }
            plan.push((s, replace.get(&(e, k)), old_end, end - start));
            old_end = s.end;
            new_end = end;
        }
    }
    let data_size = new_end + (g.data_size - old_end);
    let mut header = g.header.clone();
    let mut fimb = g.fimb.clone();
    put_u32(&mut fimb, 8, data_size)?;
    // a field that followed its rule follows it again; another one is kept (see above)
    let field = |header: &mut Vec<u8>, at: usize, was: u64, now: u64, raise: u64| {
        let stored = u64::from(u32_at(header, at));
        let value = if stored == was {
            now
        } else {
            stored.max(raise)
        };
        put_u32(header, at, value)
    };
    let stored_size = u64::from(u32_at(&header, 0x14));
    let size = if stored_size == g.data_offset + g.data_size {
        g.data_offset + data_size
    } else {
        (stored_size + data_size).saturating_sub(g.data_size)
    };
    put_u32(&mut header, 0x14, size)?;
    if g.version == 0x0600 {
        field(
            &mut header,
            0x18,
            was_largest_slot,
            largest_slot,
            new_largest_slot,
        )?;
        field(&mut header, 0x1C, was_largest, largest, new_largest)?;
    } else {
        field(&mut header, 0x18, was_largest, largest, new_largest)?;
    }
    for part in [&header, &g.fato, &fatb, &fimb] {
        out.write_all(part)?;
    }
    for (s, new, from, slot) in plan {
        // the gap before the slot, then the slot
        copy(src, g.data_offset + from, s.start - from, out)?;
        match new {
            Some(bytes) => {
                out.write_all(bytes)?;
                let fill = slot - bytes.len() as u64;
                out.write_all(&vec![0xFF; fill as usize])?;
            }
            None => copy(src, g.data_offset + s.start, s.end - s.start, out)?,
        }
    }
    let rest = g.data_offset + old_end;
    copy(src, rest, g.source_len - rest, out)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lz11;
    use crate::testing::{SubSpec, garc_bytes};
    use std::io::Cursor;

    fn one(bytes: &[u8]) -> Vec<SubSpec> {
        vec![(0, bytes.to_vec(), 0)]
    }

    fn sample(version: u16, pad: u32) -> Vec<u8> {
        garc_bytes(
            version,
            pad,
            &[
                one(b"first"),
                vec![(0, b"a".to_vec(), 0), (3, b"bbbbbbb".to_vec(), 0)],
                one(b""),
                one(&[7u8; 300]),
            ],
        )
    }

    fn rewritten(bytes: &[u8], replace: &BTreeMap<(usize, usize), Vec<u8>>) -> Vec<u8> {
        let mut src = Cursor::new(bytes);
        let g = read_tables(&mut src).unwrap();
        let mut out = Vec::new();
        rewrite(&mut src, &g, replace, &mut out).unwrap();
        out
    }

    fn all_subs(bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut src = Cursor::new(bytes);
        let g = read_tables(&mut src).unwrap();
        let mut out = Vec::new();
        for (e, entry) in g.entries.iter().enumerate() {
            for k in 0..entry.subs.len() {
                out.push(read_sub(&mut src, &g, e, k).unwrap());
            }
        }
        out
    }

    #[test]
    fn garc_v4_round_trip() {
        let bytes = sample(0x0400, 4);
        let g = read_tables(&mut Cursor::new(&bytes)).unwrap();
        assert_eq!(g.version, 0x0400);
        assert_eq!(g.entries.len(), 4);
        assert_eq!(rewritten(&bytes, &BTreeMap::new()), bytes);
        assert_eq!(all_subs(&bytes)[0], b"first");
    }

    #[test]
    fn garc_v6_round_trip() {
        let bytes = sample(0x0600, 128);
        let g = read_tables(&mut Cursor::new(&bytes)).unwrap();
        assert_eq!((g.version, g.padding()), (0x0600, 128));
        assert_eq!(g.sub(1, 0).unwrap().start, 128);
        assert_eq!(rewritten(&bytes, &BTreeMap::new()), bytes);
        assert_eq!(all_subs(&bytes)[4], [7u8; 300]);
    }

    #[test]
    fn sub_files_by_bit() {
        // a sparse vector: bits 0, 3 and 8, and the FATB count is the number of sub-files
        let bytes = garc_bytes(
            0x0400,
            4,
            &[
                vec![
                    (0, b"x".to_vec(), 0),
                    (3, b"yy".to_vec(), 0),
                    (8, b"zzz".to_vec(), 0),
                ],
                one(b"w"),
            ],
        );
        let g = read_tables(&mut Cursor::new(&bytes)).unwrap();
        let bits: Vec<u8> = g.entries[0].subs.iter().map(|s| s.bit).collect();
        assert_eq!(bits, [0, 3, 8]);
        assert_eq!(all_subs(&bytes), [&b"x"[..], b"yy", b"zzz", b"w"]);
    }

    #[test]
    fn odd_alignment_kept() {
        // a slot with 5 more bytes than the rule asks: kept as it is, also when another changes
        let bytes = garc_bytes(
            0x0400,
            4,
            &[one(b"ab"), vec![(0, b"odd".to_vec(), 5)], one(b"last")],
        );
        assert_eq!(rewritten(&bytes, &BTreeMap::new()), bytes);
        let new = rewritten(&bytes, &BTreeMap::from([((0, 0), b"abcdefgh".to_vec())]));
        let g = read_tables(&mut Cursor::new(&new)).unwrap();
        let odd = g.sub(1, 0).unwrap();
        assert_eq!((odd.start, odd.end - odd.start), (8, 9));
        assert_eq!(g.sub(2, 0).unwrap().start, 17);
        assert_eq!(all_subs(&new), [&b"abcdefgh"[..], b"odd", b"last"]);
    }

    #[test]
    fn replace_keeps_others_and_fixes_tables() {
        for (version, pad) in [(0x0400, 4), (0x0600, 128)] {
            let bytes = sample(version, pad);
            let new = rewritten(&bytes, &BTreeMap::from([((1, 1), b"B".to_vec())]));
            let (old, now) = (all_subs(&bytes), all_subs(&new));
            assert_eq!(now[2], b"B");
            for i in [0, 1, 3, 4] {
                assert_eq!(old[i], now[i], "{version:#x} sub {i}");
            }
            // the result is the archive the builder makes with the new content
            let expected = garc_bytes(
                version,
                pad,
                &[
                    one(b"first"),
                    vec![(0, b"a".to_vec(), 0), (3, b"B".to_vec(), 0)],
                    one(b""),
                    one(&[7u8; 300]),
                ],
            );
            assert_eq!(new, expected, "{version:#x}");
        }
    }

    #[test]
    fn odd_header_and_trailing_bytes_kept() {
        let mut b = sample(0x0400, 4);
        b.extend([1, 2, 3]);
        let n = b.len() as u32;
        b[0x14..0x18].copy_from_slice(&n.to_le_bytes());
        b[0x18..0x1C].copy_from_slice(&9999u32.to_le_bytes());
        assert_eq!(rewritten(&b, &BTreeMap::new()), b);
        // a small replacement keeps the odd largest value and the trailing bytes
        let new = rewritten(&b, &BTreeMap::from([((0, 0), b"f".to_vec())]));
        assert_eq!(u32_at(&new, 0x18), 9999);
        assert_eq!(u32_at(&new, 0x14) as usize, new.len());
        assert!(new.ends_with(&[1, 2, 3]));
        assert_eq!(all_subs(&new)[0], b"f");
        // a grown one raises it
        let new = rewritten(&b, &BTreeMap::from([((0, 0), vec![0; 20_000])]));
        assert_eq!(u32_at(&new, 0x18), 20_000);
        assert_eq!(u32_at(&new, 0x14) as usize, new.len());
    }

    #[test]
    fn odd_v6_largest_fields_kept() {
        let mut b = sample(0x0600, 128);
        b[0x18..0x1C].copy_from_slice(&9000u32.to_le_bytes());
        b[0x1C..0x20].copy_from_slice(&8999u32.to_le_bytes());
        assert_eq!(rewritten(&b, &BTreeMap::new()), b);
        let new = rewritten(&b, &BTreeMap::from([((0, 0), b"f".to_vec())]));
        assert_eq!((u32_at(&new, 0x18), u32_at(&new, 0x1C)), (9000, 8999));
        let new = rewritten(&b, &BTreeMap::from([((0, 0), vec![0; 10_000])]));
        assert_eq!((u32_at(&new, 0x18), u32_at(&new, 0x1C)), (10_112, 10_000));
        assert_eq!(all_subs(&new)[1..], all_subs(&b)[1..]);
    }

    #[test]
    fn largest_slot_is_the_real_span_after_an_odd_gap() {
        // entry 1 starts at 133 (5 extra bytes after entry 0), so a replaced slot there spans
        // 133..align(133 + 200, 128) = 251 bytes, not align(200, 128) = 256
        let b = garc_bytes(0x0600, 128, &[vec![(0, b"a".to_vec(), 5)], one(b"b")]);
        let new = rewritten(&b, &BTreeMap::from([((1, 0), vec![9; 200])]));
        let g = read_tables(&mut Cursor::new(&new)).unwrap();
        let s = g.sub(1, 0).unwrap();
        assert_eq!((s.start, s.end), (133, 384));
        assert_eq!((u32_at(&new, 0x18), u32_at(&new, 0x1C)), (251, 200));
    }

    #[test]
    fn replace_grows_an_entry() {
        let bytes = sample(0x0600, 128);
        let big = vec![1u8; 1000];
        let new = rewritten(&bytes, &BTreeMap::from([((0, 0), big.clone())]));
        let g = read_tables(&mut Cursor::new(&new)).unwrap();
        assert_eq!(g.sub(1, 0).unwrap().start, 1024);
        assert_eq!(u32_at(&new, 0x18), 1024);
        assert_eq!(u32_at(&new, 0x1C), 1000);
        assert_eq!(u32_at(&new, 0x14) as usize, new.len());
        assert_eq!(all_subs(&new)[0], big);
        assert_eq!(all_subs(&new)[1..], all_subs(&bytes)[1..]);
    }

    #[test]
    fn lz11_entry_packed_again() {
        let plain = b"model model model model".to_vec();
        let bytes = garc_bytes(0x0400, 4, &[one(&lz11::compress(&plain)), one(b"raw")]);
        let mut src = Cursor::new(&bytes);
        let g = read_tables(&mut src).unwrap();
        let stored = read_sub(&mut src, &g, 0, 0).unwrap();
        let mut changed = lz11::decompress(&stored).unwrap();
        changed.extend(b" more");
        let new = rewritten(
            &bytes,
            &BTreeMap::from([((0, 0), lz11::again(&stored, changed.clone()))]),
        );
        let now = all_subs(&new);
        assert!(lz11::is_lz11(&now[0]));
        assert_eq!(lz11::decompress(&now[0]).unwrap(), changed);
        assert_eq!(now[1], b"raw");
    }

    #[test]
    fn a_missing_entry_is_an_error() {
        let bytes = sample(0x0400, 4);
        let mut src = Cursor::new(&bytes);
        let g = read_tables(&mut src).unwrap();
        assert!(read_sub(&mut src, &g, 9, 0).is_err());
        let replace = BTreeMap::from([((1, 2), vec![])]);
        assert!(rewrite(&mut src, &g, &replace, &mut Vec::new()).is_err());
    }

    /// Counts what is read, to show listing reads the tables only.
    struct Counting<'a> {
        inner: Cursor<&'a [u8]>,
        read: usize,
    }

    impl Read for Counting<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.inner.read(buf)?;
            self.read += n;
            Ok(n)
        }
    }

    impl Seek for Counting<'_> {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.inner.seek(pos)
        }
    }

    #[test]
    fn listing_reads_no_data() {
        let bytes = garc_bytes(0x0400, 4, &[one(&[5u8; 100_000]), one(&[6u8; 100_000])]);
        let mut r = Counting {
            inner: Cursor::new(&bytes),
            read: 0,
        };
        let g = read_tables(&mut r).unwrap();
        assert!(
            r.read < 3 * g.data_offset() as usize,
            "{} bytes read",
            r.read
        );
    }

    #[test]
    fn every_prefix_is_an_error_not_a_panic() {
        let bytes = sample(0x0600, 128);
        for n in 0..bytes.len() {
            let mut src = Cursor::new(&bytes[..n]);
            if let Ok(g) = read_tables(&mut src) {
                // only possible once the tables are whole; reading the data then fails cleanly
                for (e, entry) in g.entries.iter().enumerate() {
                    for k in 0..entry.subs.len() {
                        let _ = read_sub(&mut src, &g, e, k);
                    }
                }
            }
        }
    }

    #[test]
    fn hostile_counts_are_errors() {
        let good = sample(0x0400, 4);
        let fato = 0x1C;
        let fatb = fato + 12 + 4 * 4;
        let patch = |at: usize, v: &[u8]| {
            let mut b = good.clone();
            b[at..at + v.len()].copy_from_slice(v);
            b
        };
        for bad in [
            patch(4, &0xFFFF_FFF0u32.to_le_bytes()),        // header size
            patch(fato + 4, &0xFFFF_FFF0u32.to_le_bytes()), // FATO size
            patch(fato + 8, &0xFFFFu16.to_le_bytes()),      // entry count
            patch(fatb + 4, &0x7FFF_FFF0u32.to_le_bytes()), // FATB size
            patch(fatb + 12, &u32::MAX.to_le_bytes()),      // every bit set
            patch(fatb + 20, &u32::MAX.to_le_bytes()),      // end past the data
            patch(fato + 12, &0x0FFF_FFFFu32.to_le_bytes()), // FATO offset
            patch(0x10, &1u32.to_le_bytes()),               // data offset
            patch(10, &0x0500u16.to_le_bytes()),            // version
        ] {
            assert!(read_tables(&mut Cursor::new(&bad)).is_err());
        }
    }
}
