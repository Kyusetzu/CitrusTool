//! Writing a BCH: a bounded patch of its bytes, the relocation check (survey §12.7) and data
//! growth for compat 0x22 (survey §12.6).

use crate::header::u32_at;
use crate::{Bch, H3dError};

/// The relocation check of a BCH (survey §12.7): how many entries its table has, and how many
/// of them name a word outside its source section or hold a value outside its target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelocCheck {
    pub entries: usize,
    pub outside: usize,
}

/// Runs [`Bch::parse`]'s relocation check on the BCH that `bytes` start with. A file relocated
/// already holds addresses, which the check cannot judge: an error.
pub fn reloc_check(bytes: &[u8]) -> Result<RelocCheck, H3dError> {
    let bch = Bch::parse(bytes)?;
    if bch.header().relocated() {
        return Err(H3dError::format(
            "relocation",
            "the file is relocated already: its words are addresses",
        ));
    }
    Ok(RelocCheck {
        entries: bch.relocs().len() + bch.broken().len(),
        outside: bch.broken().len(),
    })
}

/// The alignment of the data and extended-data offsets, and the unit of growth (§12.5, §12.6).
const BLOCK: u32 = 0x80;

/// The relocation flags of 0x22 (§12.7, table 3): growth knows what each of them needs.
const FLAGS_0X22: [u8; 14] = [0, 1, 2, 3, 4, 7, 8, 37, 38, 39, 40, 42, 43, 46];

/// The header words of 0x22 that growth changes.
const EXT_OFFSET: usize = 0x18;
const RELOC_OFFSET: usize = 0x1C;
const DATA_LEN: usize = 0x2C;

/// An edit of a BCH's bytes: writes inside its extent and, in 0x22, growth of its data. The
/// bytes after the extent (a tail that is not the BCH's own) stay as they are, after it.
///
/// Positions are file positions of the bytes as patched so far. Growth moves everything at or
/// past the old data end (the padding, the extended data, the relocation table): a position
/// there that a caller held from before [`BchPatch::grow_data`] is stale and must be found
/// again in [`BchPatch::bytes`]. Positions before the old data end (the header, main, the
/// strings, the command lists and the data) stay where they are.
#[derive(Debug, Clone)]
pub struct BchPatch {
    bytes: Vec<u8>,
    extent: usize,
}

impl BchPatch {
    /// A patch of the BCH that `bytes` start with. It must parse, and not be relocated already
    /// (its words would be addresses, which [`BchPatch::finish`]'s check cannot judge).
    pub fn new(bytes: &[u8]) -> Result<BchPatch, H3dError> {
        let bch = Bch::parse(bytes)?;
        if bch.header().relocated() {
            return Err(H3dError::format(
                "patch",
                "the file is relocated already: its words are addresses",
            ));
        }
        let extent = bch.header().extent() as usize;
        Ok(BchPatch {
            bytes: bytes.to_vec(),
            extent,
        })
    }

    /// The bytes as patched so far, the tail included: where a caller finds positions again
    /// after growth.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Writes `new` at file position `at`; every byte must lie inside the extent.
    pub fn put(&mut self, at: usize, new: &[u8]) -> Result<(), H3dError> {
        let outside = H3dError::Outside {
            at,
            len: new.len(),
            extent: self.extent,
        };
        match at.checked_add(new.len()) {
            Some(end) if end <= self.extent => {
                self.bytes[at..end].copy_from_slice(new);
                Ok(())
            }
            _ => Err(outside),
        }
    }

    /// Writes the bytes of the little-endian `value` that `mask` selects (bit k for byte k, as
    /// a GPU command's byte mask) at file position `at`; the other bytes stay. The whole word must
    /// lie inside the extent, and the mask must fit in four bits.
    pub fn put_masked(&mut self, at: usize, value: u32, mask: u8) -> Result<(), H3dError> {
        if mask > 0xF {
            return Err(H3dError::format(
                "patch",
                format!("the byte mask {mask:#x} has more than four bits"),
            ));
        }
        let mut word: [u8; 4] = match at.checked_add(4) {
            Some(end) if end <= self.extent => self.bytes[at..end].try_into().unwrap(),
            _ => {
                return Err(H3dError::Outside {
                    at,
                    len: 4,
                    extent: self.extent,
                });
            }
        };
        for (k, (old, new)) in word.iter_mut().zip(value.to_le_bytes()).enumerate() {
            if mask & (1 << k) != 0 {
                *old = new;
            }
        }
        self.put(at, &word)
    }

    /// Makes room for `len` new bytes at the end of the data of a 0x22 file (§12.6) and returns
    /// where they start, relative to the data: the old data length padded to `align` (a power
    /// of two up to 0x80: 0x80 for textures, 4 for vertices, 2 for 16-bit indices, §12.5).
    ///
    /// `n` zero bytes go in at the old data end, `n` the padding and `len` rounded up to a
    /// multiple of 0x80. Then `n` is added to the data length (0x2C), the extended-data offset
    /// (0x18), the relocation offset (0x1C) and every flag-4 value greater than the old data
    /// length; nothing else changes. Refused, with nothing changed: every other compat value,
    /// a file relocated already, one that fails the relocation check or holds a flag the
    /// survey does not list, one whose data the header does not state whole, one with a flag-4
    /// value equal to the old data length, and sizes past 4 GiB.
    pub fn grow_data(&mut self, len: usize, align: usize) -> Result<u32, H3dError> {
        let refuse = |why: &str| H3dError::GrowthRefused {
            why: why.to_string(),
        };
        let bch = Bch::parse(&self.bytes)?;
        let h = bch.header();
        if h.compat != 0x22 {
            return Err(H3dError::NoGrowth { compat: h.compat });
        }
        if h.relocated() {
            return Err(refuse("the file is relocated already"));
        }
        if let Some(&(i, r)) = bch.broken().first() {
            return Err(bch.why(i, r));
        }
        if bch.relocs().iter().any(|r| !FLAGS_0X22.contains(&r.flag)) {
            return Err(refuse(
                "a relocation flag the survey does not list for 0x22",
            ));
        }
        if h.stored_data() != h.data {
            return Err(refuse("the data runs into the relocation table"));
        }
        let ext = h
            .extended
            .ok_or_else(|| refuse("no extended-data header"))?;
        let old_len = h.data.len;
        let data_end = h.data.offset + old_len;
        if ext.offset < data_end {
            return Err(refuse(
                "the extended data's offset lies before the data end",
            ));
        }
        if !align.is_power_of_two() || align > BLOCK as usize {
            return Err(refuse("the alignment is not a power of two up to 0x80"));
        }
        let too_big = || refuse("the file would pass 4 GiB");
        let start = old_len
            .checked_next_multiple_of(align as u32)
            .ok_or_else(too_big)?;
        let n = u32::try_from(len)
            .ok()
            .and_then(|len| (start - old_len).checked_add(len))
            .and_then(|need| need.checked_next_multiple_of(BLOCK))
            .ok_or_else(too_big)?;
        if u32::try_from(self.bytes.len())
            .ok()
            .and_then(|l| l.checked_add(n))
            .is_none()
        {
            return Err(too_big());
        }
        // the flag-4 words: main words holding data-relative offsets, each changed once
        let main = h.main.offset as usize;
        let mut pointers: Vec<usize> = bch
            .relocs()
            .iter()
            .filter(|r| r.flag == 4)
            .map(|r| main + r.position() as usize)
            .collect();
        pointers.sort_unstable();
        pointers.dedup();
        let value = |at: usize| u32_at(&self.bytes, at).unwrap_or(0);
        let at_end = pointers.iter().filter(|&&p| value(p) == old_len).count();
        if at_end > 0 {
            return Err(H3dError::DataEndPointer { count: at_end });
        }
        let (ext_offset, reloc_offset) = (ext.offset, h.reloc.offset);
        let moved: Vec<(usize, u32)> = pointers
            .into_iter()
            .map(|p| (p, value(p)))
            .filter(|&(_, v)| v > old_len)
            .collect();

        // every check passed: change the bytes
        let at = data_end as usize;
        self.bytes
            .splice(at..at, std::iter::repeat_n(0, n as usize));
        self.extent += n as usize;
        let mut set = |at: usize, v: u32| self.bytes[at..at + 4].copy_from_slice(&v.to_le_bytes());
        // the sums stay below the file's new length, itself below 4 GiB
        set(DATA_LEN, old_len + n);
        set(EXT_OFFSET, ext_offset + n);
        set(RELOC_OFFSET, reloc_offset + n);
        for (p, v) in moved {
            set(p, v + n);
        }
        Ok(start)
    }

    /// The patched bytes, once they parse as a BCH of the patched extent whose relocation check
    /// is clean.
    pub fn finish(self) -> Result<Vec<u8>, H3dError> {
        let bch = Bch::parse(&self.bytes)?;
        if let Some(&(i, r)) = bch.broken().first() {
            return Err(bch.why(i, r));
        }
        if bch.header().extent() as usize != self.extent {
            return Err(H3dError::format(
                "patch",
                "the header no longer states the patched extent",
            ));
        }
        reloc_check(&self.bytes)?;
        Ok(self.bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, DataPointer, Scene};
    use crate::{Bch, header};

    fn u32_at(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    fn put_u32(b: &mut [u8], at: usize, v: u32) {
        b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }

    /// The triangle (vertex and index buffers, so the data end is not 0x80-aligned) with an
    /// extended data section and flag-4 words into the data and the extended data.
    fn with_ext(pointers: &[DataPointer]) -> Vec<u8> {
        let scene = Scene {
            extended: (0..0x40u8).map(|i| i ^ 0x5A).collect(),
            data_pointers: pointers.to_vec(),
            ..testing::triangle_scene()
        };
        testing::scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &scene)
    }

    /// The file positions and values of the flag-4 words.
    fn flag_4(b: &[u8]) -> Vec<(usize, u32)> {
        let bch = Bch::parse(b).unwrap();
        let main = bch.header().main.offset as usize;
        bch.relocs()
            .iter()
            .filter(|r| r.flag == 4)
            .map(|r| {
                let at = main + r.position() as usize;
                (at, u32_at(b, at))
            })
            .collect()
    }

    #[test]
    fn put_masked_writes_only_the_masked_bytes() {
        let mut b = testing::bch(0x22, &[("tex", 8, 8, 0, 1)]);
        let extent = header(&b).unwrap().extent() as usize;
        b.extend([0xEE; 8]);
        let data = header(&b).unwrap().data.offset as usize;
        let old = b[data..data + 4].to_vec();
        let mut p = BchPatch::new(&b).unwrap();
        // bytes 0 and 2 only
        p.put_masked(data, 0x4433_2211, 0b0101).unwrap();
        // a whole word, and a mask of 0 writes nothing
        p.put_masked(data + 4, 0x8877_6655, 0xF).unwrap();
        p.put_masked(data + 8, 0xFFFF_FFFF, 0).unwrap();
        // past four bits, and a word reaching past the extent, are refused
        assert!(p.put_masked(data, 1, 0x10).is_err());
        let e = p.put_masked(extent - 2, 1, 0x1).unwrap_err();
        assert!(matches!(e, H3dError::Outside { .. }), "{e}");
        let out = p.finish().unwrap();
        assert_eq!(&out[data..data + 4], &[0x11, old[1], 0x33, old[3]]);
        assert_eq!(&out[data + 4..data + 8], &[0x55, 0x66, 0x77, 0x88]);
        assert_eq!(&out[data + 8..data + 12], &b[data + 8..data + 12]);
        assert!(out.ends_with(&[0xEE; 8]));
    }

    #[test]
    fn a_patch_outside_the_extent_is_refused() {
        let mut b = testing::bch(0x22, &[("tex", 8, 8, 0, 1)]);
        let extent = header(&b).unwrap().extent() as usize;
        b.extend([0xEE; 16]);
        let mut p = BchPatch::new(&b).unwrap();
        for (at, len) in [
            (extent - 2, 3),
            (extent, 1),
            (extent + 4, 4),
            (usize::MAX, 1),
            (usize::MAX - 1, 4),
        ] {
            let e = p.put(at, &vec![1; len]).unwrap_err();
            assert!(matches!(e, H3dError::Outside { .. }), "{at:#x}+{len}: {e}");
        }
        // the last word of the extent, and nothing at its end
        let last = b[extent - 4..extent].to_vec();
        p.put(extent - 4, &last).unwrap();
        p.put(extent, &[]).unwrap();
        assert_eq!(p.finish().unwrap(), b);
    }

    #[test]
    fn grow_data_shifts_ext_and_relocation_and_nothing_else() {
        let b = with_ext(&[
            DataPointer::Extended(8),
            DataPointer::Data(0),
            DataPointer::Extended(0),
        ]);
        let h = header(&b).unwrap();
        let ext = h.extended.unwrap();
        let old_len = h.data.len;
        let data_end = (h.data.offset + old_len) as usize;
        // the fixture as §12.6 lays it out: a gap before the extended data, the table after it
        assert!(ext.len > 0 && ext.offset as usize > data_end);
        assert_eq!(ext.offset % 0x80, 0);
        assert_eq!(h.reloc.offset, ext.offset + ext.len);
        assert_ne!(old_len % 4, 0, "a data end that needs padding");
        let before = reloc_check(&b).unwrap();
        assert_eq!(before.outside, 0);
        let pointers = flag_4(&b);
        assert_eq!(pointers.len(), 3);

        let mut p = BchPatch::new(&b).unwrap();
        let start = p.grow_data(10, 4).unwrap();
        assert_eq!(start, old_len.next_multiple_of(4));
        let n = 0x80;
        // the new bytes are inside the extent
        p.put(h.data.offset as usize + start as usize, &[7; 10])
            .unwrap();
        // the caller finds moved positions again in the patched bytes
        assert_eq!(p.bytes().len(), b.len() + n);
        let moved_ext = (ext.offset as usize + n)..(ext.offset + ext.len) as usize + n;
        assert_eq!(
            &p.bytes()[moved_ext],
            &b[ext.offset as usize..(ext.offset + ext.len) as usize]
        );
        let out = p.finish().unwrap();
        assert_eq!(out.len(), b.len() + n);

        // before the data end: the same bytes but for the three header words and the flag-4
        // words past the old data length
        let mut expect = b[..data_end].to_vec();
        put_u32(&mut expect, 0x18, ext.offset + n as u32);
        put_u32(&mut expect, 0x1C, h.reloc.offset + n as u32);
        put_u32(&mut expect, 0x2C, old_len + n as u32);
        let mut moved = 0;
        for &(at, v) in &pointers {
            if v > old_len {
                put_u32(&mut expect, at, v + n as u32);
                moved += 1;
            }
        }
        assert_eq!(moved, 2);
        assert_eq!(&out[..data_end], &expect[..]);
        // the inserted bytes, then everything after the old data end, moved by n
        let new = &out[data_end..data_end + n];
        let first = start as usize - old_len as usize;
        assert!(new[..first].iter().all(|&x| x == 0));
        assert_eq!(&new[first..first + 10], &[7; 10]);
        assert!(new[first + 10..].iter().all(|&x| x == 0));
        assert_eq!(&out[data_end + n..], &b[data_end..]);

        let g = header(&out).unwrap();
        assert_eq!(g.extended.unwrap().offset, ext.offset + n as u32);
        assert_eq!(g.extended.unwrap().len, ext.len);
        assert_eq!(g.reloc.offset, h.reloc.offset + n as u32);
        assert_eq!(g.reloc.len, h.reloc.len);
        assert_eq!(g.data.len, old_len + n as u32);
        assert_eq!(
            (g.uninit_data, g.uninit_desc),
            (h.uninit_data, h.uninit_desc)
        );
        assert_eq!(
            reloc_check(&out).unwrap(),
            RelocCheck {
                entries: before.entries,
                outside: 0
            }
        );
        // the pointers into the extended data still land on the same bytes
        let ext_rel = |b: &[u8], v: u32| {
            let h = header(b).unwrap();
            b[(h.data.offset + v) as usize]
        };
        for (&(_, old), &(_, grown)) in pointers.iter().zip(&flag_4(&out)) {
            assert_eq!(ext_rel(&b, old), ext_rel(&out, grown));
        }
    }

    #[test]
    fn growth_pads_each_start_and_grows_by_whole_0x80s() {
        let b = with_ext(&[DataPointer::Extended(4)]);
        let old_len = header(&b).unwrap().data.len;
        for (len, align) in [(0x80, 0x80), (1, 1), (0x81, 0x80), (3, 2), (0, 4)] {
            let mut p = BchPatch::new(&b).unwrap();
            let start = p.grow_data(len, align).unwrap();
            assert_eq!(start, old_len.next_multiple_of(align as u32));
            let n = (start - old_len + len as u32).next_multiple_of(0x80) as usize;
            let out = p.finish().unwrap();
            assert_eq!(out.len(), b.len() + n, "{len:#x} at {align}");
            assert_eq!(header(&out).unwrap().data.len, old_len + n as u32);
        }
        for align in [0, 3, 6, 0x100] {
            let mut p = BchPatch::new(&b).unwrap();
            let e = p.grow_data(4, align).unwrap_err();
            assert!(matches!(e, H3dError::GrowthRefused { .. }), "{align}: {e}");
            assert_eq!(p.finish().unwrap(), b, "a refusal changes nothing");
        }
        let mut p = BchPatch::new(&b).unwrap();
        assert!(p.grow_data(usize::MAX - 8, 4).is_err());
        assert!(p.grow_data(u32::MAX as usize, 1).is_err());
        assert_eq!(p.finish().unwrap(), b);
    }

    #[test]
    fn a_grown_file_grows_again_and_keeps_its_tail() {
        let mut b = with_ext(&[DataPointer::Extended(4), DataPointer::Data(4)]);
        b.extend([0xEE; 5]);
        let old_len = header(&b).unwrap().data.len;
        let grown = |len: u32, start: u32, add: u32| (start - len + add).next_multiple_of(0x80);
        let mut p = BchPatch::new(&b).unwrap();
        let first = p.grow_data(0x80, 0x80).unwrap();
        let n1 = grown(old_len, first, 0x80);
        let second = p.grow_data(6, 4).unwrap();
        assert_eq!(second, (old_len + n1).next_multiple_of(4));
        let n2 = grown(old_len + n1, second, 6);
        let out = p.finish().unwrap();
        assert_eq!(out.len(), b.len() + (n1 + n2) as usize);
        assert_eq!(header(&out).unwrap().data.len, old_len + n1 + n2);
        assert!(out.ends_with(&[0xEE; 5]));
        assert_eq!(reloc_check(&out).unwrap().outside, 0);
        let values: Vec<u32> = flag_4(&out).iter().map(|&(_, v)| v).collect();
        let old: Vec<u32> = flag_4(&b).iter().map(|&(_, v)| v).collect();
        assert_eq!(values, [old[0] + n1 + n2, 4]);
    }

    #[test]
    fn growth_without_an_extended_section_moves_the_table() {
        let b = testing::bch(0x22, &[("tex", 8, 8, 0, 1)]);
        let h = header(&b).unwrap();
        assert_eq!(h.extended.unwrap().len, 0);
        let mut p = BchPatch::new(&b).unwrap();
        p.grow_data(0x80, 0x80).unwrap();
        let out = p.finish().unwrap();
        let g = header(&out).unwrap();
        assert_eq!(
            g.extended.unwrap().offset,
            h.extended.unwrap().offset + 0x80
        );
        assert_eq!(g.reloc.offset, h.reloc.offset + 0x80);
        assert_eq!(
            &out[g.reloc.offset as usize..],
            &b[h.reloc.offset as usize..]
        );
        assert_eq!(
            crate::textures(&Bch::parse(&out).unwrap()).unwrap().len(),
            1
        );
    }

    /// `b` with its relocation entry `index` stated twice: the table is the last section.
    fn with_duplicate_entry(b: &[u8], index: usize) -> Vec<u8> {
        let h = header(b).unwrap();
        let table = h.reloc.offset as usize;
        assert_eq!(table + h.reloc.len as usize, b.len());
        let mut b = b.to_vec();
        let entry = b[table + 4 * index..table + 4 * index + 4].to_vec();
        b.extend(entry);
        put_u32(&mut b, 0x34, h.reloc.len + 4);
        b
    }

    #[test]
    fn growth_moves_padding_pointers_once_each() {
        let b = with_ext(&[
            DataPointer::PastDataEnd(1),
            DataPointer::PastDataEnd(2),
            DataPointer::Extended(4),
        ]);
        let old_len = header(&b).unwrap().data.len;
        let pointers = flag_4(&b);
        assert_eq!(pointers[0].1, old_len + 1, "just above the old length");
        // the first flag-4 entry stated twice: its word grows once
        let table = Bch::parse(&b).unwrap();
        let index = table.relocs().iter().position(|r| r.flag == 4).unwrap();
        let b = with_duplicate_entry(&b, index);
        assert_eq!(flag_4(&b).len(), 4);
        assert_eq!(reloc_check(&b).unwrap().outside, 0);
        let mut p = BchPatch::new(&b).unwrap();
        p.grow_data(0x80, 0x80).unwrap();
        let out = p.finish().unwrap();
        let n = header(&out).unwrap().data.len - old_len;
        let grown: Vec<u32> = flag_4(&out).iter().map(|&(_, v)| v).collect();
        let old: Vec<u32> = flag_4(&b).iter().map(|&(_, v)| v).collect();
        assert_eq!(grown, old.iter().map(|v| v + n).collect::<Vec<_>>());
        // the padding moves with them: the same bytes are reached
        let data = header(&b).unwrap().data.offset;
        for (&o, &g) in old.iter().zip(&grown) {
            assert_eq!(b[(data + o) as usize], out[(data + g) as usize]);
        }
    }

    #[test]
    fn a_relocated_file_is_refused_at_the_start() {
        let mut b = testing::bch(0x22, &[("tex", 8, 8, 0, 1)]);
        // header flag bit 1, the last u16 but one of the 0x44-byte header
        b[0x40] |= 2;
        assert!(header(&b).unwrap().relocated());
        let e = BchPatch::new(&b).unwrap_err();
        assert!(e.to_string().contains("relocated"), "{e}");
    }

    #[test]
    fn a_flag_4_value_at_the_data_end_refuses_growth() {
        let b = with_ext(&[DataPointer::Extended(4), DataPointer::DataEnd]);
        assert_eq!(reloc_check(&b).unwrap().outside, 0);
        let mut p = BchPatch::new(&b).unwrap();
        let e = p.grow_data(0x80, 0x80).unwrap_err();
        assert_eq!(e, H3dError::DataEndPointer { count: 1 });
        let text = e.to_string();
        assert!(
            text.contains("flag-4") && text.contains("data length"),
            "{text}"
        );
        assert_eq!(p.finish().unwrap(), b);
        // the same word stated twice is one value
        let bch = Bch::parse(&b).unwrap();
        let index = bch.relocs().iter().rposition(|r| r.flag == 4).unwrap();
        let twice = with_duplicate_entry(&b, index);
        let mut p = BchPatch::new(&twice).unwrap();
        assert_eq!(
            p.grow_data(0x80, 0x80),
            Err(H3dError::DataEndPointer { count: 1 })
        );
    }

    #[test]
    fn grow_data_is_refused_for_every_other_compat() {
        for compat in [0x21, 0x20, 0x08, 0x07, 0x04] {
            let b = testing::bch(compat, &[("tex", 8, 8, 0, 1)]);
            let mut p = BchPatch::new(&b).unwrap();
            assert_eq!(
                p.grow_data(0x80, 0x80),
                Err(H3dError::NoGrowth { compat }),
                "{compat:#x}"
            );
        }
        assert_eq!(
            H3dError::NoGrowth { compat: 0x21 }.to_string(),
            "compat 0x21 cannot grow yet"
        );
    }

    #[test]
    fn growth_is_refused_for_a_file_that_fails_the_relocation_check() {
        let mut b = with_ext(&[DataPointer::Extended(4)]);
        let (at, _) = flag_4(&b)[0];
        // past the extended data's end
        put_u32(&mut b, at, 0x10_0000);
        assert_eq!(reloc_check(&b).unwrap().outside, 1);
        let mut p = BchPatch::new(&b).unwrap();
        assert!(matches!(
            p.grow_data(0x80, 0x80),
            Err(H3dError::Relocation { flag: 4, .. })
        ));
    }

    #[test]
    fn finish_reads_back_and_refuses_a_broken_result() {
        let b = testing::bch(0x22, &[("tex", 8, 8, 0, 1)]);
        // a harmless patch reads back
        let mut p = BchPatch::new(&b).unwrap();
        let data = header(&b).unwrap().data.offset as usize;
        p.put(data, &[1, 2, 3]).unwrap();
        let out = p.finish().unwrap();
        assert_eq!(&out[data..data + 3], &[1, 2, 3]);
        assert_eq!(out.len(), b.len());
        // a broken magic
        let mut p = BchPatch::new(&b).unwrap();
        p.put(0, b"XCH\0").unwrap();
        assert_eq!(p.finish(), Err(H3dError::NotBch));
        // a section that no longer fits
        let mut p = BchPatch::new(&b).unwrap();
        p.put(0x34, &0x10_0000u32.to_le_bytes()).unwrap();
        assert!(matches!(p.finish(), Err(H3dError::Format { .. })));
        // a relocated word past its target
        let bch = Bch::parse(&b).unwrap();
        // past the content header, which the parse reads itself
        let r = bch
            .relocs()
            .iter()
            .find(|r| r.flag == 0 && r.position() >= 15 * 12)
            .copied()
            .unwrap();
        let at = bch.header().main.offset as usize + r.position() as usize;
        let mut p = BchPatch::new(&b).unwrap();
        p.put(at, &0x0FFF_FFFFu32.to_le_bytes()).unwrap();
        let e = p.finish();
        assert!(
            matches!(e, Err(H3dError::Relocation { flag: 0, .. })),
            "{e:?}"
        );
    }

    #[test]
    fn reloc_check_counts_every_entry() {
        let b = with_ext(&[DataPointer::Extended(4)]);
        let bch = Bch::parse(&b).unwrap();
        let check = reloc_check(&b).unwrap();
        assert_eq!(check.entries, bch.header().reloc.len as usize / 4);
        assert_eq!(check.outside, 0);
        assert!(reloc_check(b"BCH").is_err());
    }
}
