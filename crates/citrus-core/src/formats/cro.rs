//! CRO: a module of game code loaded at run time. `CRO0` at +0x80, the file's size at +0x90, then pairs
//! of offset and count: code +0xB0, segments +0xC8, named exports +0xD0, internal relocations +0x128.
//! This makes an ARM ELF of one for Ghidra, with its names and internal references filled in. It does
//! not make a CRO: the title's CRR holds their hashes, so a changed one would not load.

use super::FormatError;
use super::elf::Symbol;

const MAGIC_AT: usize = 0x80;
/// Where the module goes in the ELF: an address no zero looks like a reference to.
const BASE: u32 = 0x0010_0000;
/// The most bytes the names of a module may have in all: far above any title's.
const MAX_NAMES: usize = 1 << 24;

fn bad(what: &'static str) -> FormatError {
    FormatError::BadValue { what }
}

fn u32_at(b: &[u8], at: usize) -> Result<u32, FormatError> {
    b.get(at..at.saturating_add(4))
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| bad("the file ends early"))
}

/// One segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Segment {
    pub offset: u32,
    pub size: u32,
    /// 0 code, 1 read-only data, 2 data, 3 zeros.
    pub id: u32,
}

/// A CRO as far as the ELF needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cro {
    pub name: String,
    pub segments: Vec<Segment>,
    /// A name and where it points: segment, offset in it.
    pub exports: Vec<(String, usize, u32)>,
    /// Where to write (segment, offset), and the target (segment, addend).
    pub relocations: Vec<((usize, u32), (usize, u32))>,
}

/// Whether these bytes are a CRO.
pub fn is_cro(b: &[u8]) -> bool {
    b.get(MAGIC_AT..MAGIC_AT + 4) == Some(b"CRO0".as_slice())
}

fn text_at(b: &[u8], at: usize) -> String {
    let tail = b.get(at..).unwrap_or_default();
    let end = tail.iter().position(|&c| c == 0).unwrap_or(tail.len());
    String::from_utf8_lossy(&tail[..end]).into_owned()
}

/// Splits a segment tag: the segment in the low 4 bits, the offset above.
fn tag(v: u32) -> (usize, u32) {
    ((v & 0xF) as usize, v >> 4)
}

/// Reads a CRO.
pub fn read(b: &[u8]) -> Result<Cro, FormatError> {
    if !is_cro(b) {
        return Err(bad("no CRO0 header"));
    }
    let table = |at: usize, each: usize| -> Result<(usize, usize), FormatError> {
        let from = u32_at(b, at)? as usize;
        let count = u32_at(b, at + 4)? as usize;
        let end = count
            .checked_mul(each)
            .and_then(|n| n.checked_add(from))
            .ok_or_else(|| bad("a table too large"))?;
        if end > b.len() {
            return Err(bad("a table outside the file"));
        }
        Ok((from, count))
    };
    let (at, count) = table(0xC8, 12)?;
    let segments = (0..count)
        .map(|i| {
            Ok(Segment {
                offset: u32_at(b, at + 12 * i)?,
                size: u32_at(b, at + 12 * i + 4)?,
                id: u32_at(b, at + 12 * i + 8)?,
            })
        })
        .collect::<Result<Vec<_>, FormatError>>()?;
    let (at, count) = table(0xD0, 8)?;
    let mut exports = Vec::with_capacity(count);
    let mut names = 0;
    for i in 0..count {
        let name = text_at(b, u32_at(b, at + 8 * i)? as usize);
        // names can share their bytes
        names += name.len();
        if names > MAX_NAMES {
            return Err(bad("names without end"));
        }
        let (segment, offset) = tag(u32_at(b, at + 8 * i + 4)?);
        if segment < segments.len() {
            exports.push((name, segment, offset));
        }
    }
    let (at, count) = table(0x128, 12)?;
    let mut relocations = Vec::with_capacity(count);
    for i in 0..count {
        let p = at + 12 * i;
        let (from_segment, from_offset) = tag(u32_at(b, p)?);
        let kind = b[p + 4];
        let to_segment = usize::from(b[p + 5]);
        let addend = u32_at(b, p + 8)?;
        // 2 is an absolute address; no other kind occurs here
        if kind == 2 && from_segment < segments.len() && to_segment < segments.len() {
            relocations.push(((from_segment, from_offset), (to_segment, addend)));
        }
    }
    Ok(Cro {
        name: text_at(b, u32_at(b, 0xC0)? as usize),
        segments,
        exports,
        relocations,
    })
}

/// The names a CRS (`static.crs`) gives to places in the game's own code: it is a CRO without code,
/// whose segments are addresses. `starts` are the addresses of the code's text, read-only data and
/// data; a list made for other code is refused.
pub fn static_names(b: &[u8], starts: [u32; 3]) -> Result<Vec<Symbol>, FormatError> {
    let list = read(b)?;
    let own = list.segments.iter().take(3).map(|s| s.offset);
    if !own.eq(starts) {
        return Err(bad("a list of names for other code"));
    }
    Ok(list
        .exports
        .into_iter()
        .filter_map(|(name, segment, offset)| {
            let s = list.segments[segment];
            let address = s.offset.checked_add(offset)?;
            (offset <= s.size).then_some(Symbol { name, address })
        })
        .collect())
}

fn put(out: &mut Vec<u8>, values: &[u32]) {
    for v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

/// An ELF of the CRO: each segment at the address of its place in the file, zeros behind the file, its
/// internal references filled in and its names as symbols.
pub fn elf_of(b: &[u8]) -> Result<Vec<u8>, FormatError> {
    let cro = read(b)?;
    let mut image = b.to_vec();
    // zeros have no place in the file: they go behind it
    let mut top = u32::try_from(image.len()).map_err(|_| bad("a file too large"))?;
    let mut addresses = Vec::with_capacity(cro.segments.len());
    for s in &cro.segments {
        if s.id == 3 {
            top = top.next_multiple_of(8);
            addresses.push(BASE + top);
            top = top
                .checked_add(s.size)
                .filter(|t| *t < 0x4000_0000)
                .ok_or_else(|| bad("zeros without end"))?;
        } else {
            let end = s
                .offset
                .checked_add(s.size)
                .ok_or_else(|| bad("a segment too large"))?;
            if end as usize > image.len() {
                return Err(bad("a segment outside the file"));
            }
            addresses.push(BASE + s.offset);
        }
    }
    for &((from, offset), (to, addend)) in &cro.relocations {
        let s = cro.segments[from];
        if s.id == 3 || offset.checked_add(4).is_none_or(|e| e > s.size) {
            continue;
        }
        let at = (s.offset + offset) as usize;
        let value = addresses[to].wrapping_add(addend);
        image[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    // the ELF: head, program headers, the file, then symbols and sections
    let loads: Vec<(usize, &Segment)> = cro
        .segments
        .iter()
        .enumerate()
        .filter(|(_, s)| s.size > 0)
        .collect();
    let head: usize = 52 + 32 * loads.len();
    let image_at = head.next_multiple_of(0x10);
    let mut out = vec![0u8; image_at];
    out.extend_from_slice(&image);
    out.resize(out.len().next_multiple_of(4), 0);
    let mut names = vec![0u8];
    let symtab_at = out.len();
    out.extend_from_slice(&[0; 16]);
    let mut symbols = 1u32;
    for (name, segment, offset) in &cro.exports {
        let s = cro.segments[*segment];
        let value = addresses[*segment].wrapping_add(*offset);
        let name_at = u32::try_from(names.len()).map_err(|_| bad("too many names"))?;
        names.extend_from_slice(name.as_bytes());
        names.push(0);
        // global; a function in code, an object elsewhere
        let info = if s.id == 0 { 0x12u8 } else { 0x11 };
        put(&mut out, &[name_at, value, 0]);
        out.extend_from_slice(&[info, 0, 0xF1, 0xFF]);
        symbols += 1;
    }
    let strtab_at = out.len();
    out.extend_from_slice(&names);
    let shstr = b"\0.symtab\0.strtab\0.shstrtab\0";
    let shstr_at = out.len();
    out.extend_from_slice(shstr);
    out.resize(out.len().next_multiple_of(4), 0);
    let sections_at = out.len();
    let size = |v: usize| u32::try_from(v).map_err(|_| bad("a file too large"));
    put(&mut out, &[0; 10]);
    put(
        &mut out,
        &[1, 2, 0, 0, size(symtab_at)?, symbols * 16, 2, 1, 4, 16],
    );
    put(
        &mut out,
        &[9, 3, 0, 0, size(strtab_at)?, size(names.len())?, 0, 0, 1, 0],
    );
    put(
        &mut out,
        &[17, 3, 0, 0, size(shstr_at)?, size(shstr.len())?, 0, 0, 1, 0],
    );
    out[..16].copy_from_slice(b"\x7fELF\x01\x01\x01\0\0\0\0\0\0\0\0\0");
    let mut h = Vec::with_capacity(36);
    h.extend_from_slice(&2u16.to_le_bytes());
    h.extend_from_slice(&40u16.to_le_bytes());
    put(&mut h, &[1, 0, 52, size(sections_at)?, 0x0500_0000]);
    for v in [
        52u16,
        32,
        u16::try_from(loads.len()).map_err(|_| bad("too many segments"))?,
        40,
        4,
        3,
    ] {
        h.extend_from_slice(&v.to_le_bytes());
    }
    out[16..52].copy_from_slice(&h);
    for (i, (index, s)) in loads.iter().enumerate() {
        let file_size = if s.id == 3 { 0 } else { s.size };
        let flags: u32 = match s.id {
            0 => 5,
            1 => 4,
            _ => 6,
        };
        let at = 52 + 32 * i;
        let mut p = Vec::with_capacity(32);
        put(
            &mut p,
            &[
                1,
                size(image_at)? + if s.id == 3 { 0 } else { s.offset },
                addresses[*index],
                addresses[*index],
                file_size,
                s.size,
                flags,
                4,
            ],
        );
        out[at..at + 32].copy_from_slice(&p);
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A CRO of code, data and zeros: a word in the data points at the code, one name.
    pub(crate) fn cro_bytes() -> Vec<u8> {
        let mut b = vec![0u8; 0x138];
        b[0x80..0x84].copy_from_slice(b"CRO0");
        let code = b.len() as u32;
        b.extend_from_slice(&[0xAA; 16]);
        let data = b.len() as u32;
        b.extend_from_slice(&[0xBB; 8]);
        let name = b.len() as u32;
        b.extend_from_slice(b"mod\0hello\0\0\0");
        let segments = b.len() as u32;
        for (o, s, i) in [(code, 16u32, 0u32), (data, 8, 2), (0, 32, 3)] {
            for v in [o, s, i] {
                b.extend_from_slice(&v.to_le_bytes());
            }
        }
        let exports = b.len() as u32;
        for v in [name + 4, (4 << 4)] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        let relocs = b.len() as u32;
        b.extend_from_slice(&(4u32 << 4 | 1).to_le_bytes());
        b.extend_from_slice(&[2, 0, 0, 0]);
        b.extend_from_slice(&8u32.to_le_bytes());
        let total = b.len() as u32;
        b[0x90..0x94].copy_from_slice(&total.to_le_bytes());
        for (at, v) in [
            (0xC0, name),
            (0xC8, segments),
            (0xCC, 3),
            (0xD0, exports),
            (0xD4, 1),
            (0x128, relocs),
            (0x12C, 1),
        ] {
            b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        b
    }

    /// A CRS for the sample ExHeader's code set: names with their segment and offset.
    pub(crate) fn crs_bytes(names: &[(&str, u32, u32)]) -> Vec<u8> {
        let mut b = vec![0u8; 0x138];
        b[0x80..0x84].copy_from_slice(b"CRO0");
        let title = b.len() as u32;
        b.extend_from_slice(b"|static|\0\0\0\0");
        let segments = b.len() as u32;
        for v in [
            0x10_0000u32,
            0xF00C,
            0,
            0x11_0000,
            0x1234,
            1,
            0x11_2000,
            0x456,
            2,
        ] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        let exports = b.len() as u32;
        let mut text = exports + 8 * names.len() as u32;
        for (name, segment, offset) in names {
            b.extend_from_slice(&text.to_le_bytes());
            b.extend_from_slice(&(offset << 4 | segment).to_le_bytes());
            text += name.len() as u32 + 1;
        }
        for (name, ..) in names {
            b.extend_from_slice(name.as_bytes());
            b.push(0);
        }
        let total = b.len() as u32;
        for (at, v) in [
            (0x90, total),
            (0xC0, title),
            (0xC8, segments),
            (0xCC, 3),
            (0xD0, exports),
            (0xD4, names.len() as u32),
            (0x128, total),
        ] {
            b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        b
    }

    #[test]
    fn a_cro_reads_with_its_tables() {
        let c = read(&cro_bytes()).unwrap();
        assert_eq!(c.name, "mod");
        assert_eq!(c.segments.len(), 3);
        assert_eq!(c.exports, [("hello".to_string(), 0, 4)]);
        assert_eq!(c.relocations, [((1, 4), (0, 8))]);
        assert!(!is_cro(b"nothing"));
    }

    fn word(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn the_elf_places_segments_fills_references_and_names_things() {
        let source = cro_bytes();
        let elf = elf_of(&source).unwrap();
        assert_eq!(&elf[..4], b"\x7fELF");
        assert_eq!(u16::from_le_bytes([elf[18], elf[19]]), 40, "ARM");
        let segments = u16::from_le_bytes([elf[44], elf[45]]) as usize;
        assert_eq!(segments, 3);
        // the program headers: code at its place, zeros without bytes in the file
        let at = 52;
        assert_eq!(word(&elf, at + 8), BASE + 0x138);
        assert_eq!((word(&elf, at + 16), word(&elf, at + 24)), (16, 5));
        let zeros = 52 + 32 * 2;
        assert_eq!((word(&elf, zeros + 16), word(&elf, zeros + 20)), (0, 32));
        // the word in the data points at the code + 8
        let image = word(&elf, at + 4) as usize - 0x138;
        let data = image + 0x138 + 16;
        assert_eq!(word(&elf, data + 4), BASE + 0x138 + 8);
        assert_eq!(word(&elf, data), 0xBBBB_BBBB, "the rest stays");
        // the symbol
        let sections = word(&elf, 32) as usize;
        let symtab = sections + 40;
        let (from, size) = (word(&elf, symtab + 16) as usize, word(&elf, symtab + 20));
        assert_eq!(size, 32);
        assert_eq!(word(&elf, from + 16 + 4), BASE + 0x138 + 4);
        assert_eq!(elf[from + 16 + 12], 0x12, "a global function");
    }

    #[test]
    fn a_list_of_the_games_own_code_names_addresses() {
        let crs = crs_bytes(&[
            ("arm", 0, 0x10),
            ("thumb", 0, 0x21),
            ("table", 1, 4),
            ("value", 2, 8),
            ("far", 2, 0x9000),
        ]);
        let starts = [0x10_0000, 0x11_0000, 0x11_2000];
        let names: Vec<(String, u32)> = static_names(&crs, starts)
            .unwrap()
            .into_iter()
            .map(|s| (s.name, s.address))
            .collect();
        let want = [
            ("arm", 0x10_0010),
            ("thumb", 0x10_0021),
            ("table", 0x11_0004),
            ("value", 0x11_2008),
        ];
        assert_eq!(names, want.map(|(n, a)| (n.to_string(), a)));
        assert!(static_names(&crs, [0x10_0000, 0x11_0000, 0x14_0000]).is_err());
        assert!(static_names(&cro_bytes(), starts).is_err());
    }

    /// Many exports that share one long name would take far more memory than the file has.
    #[test]
    fn names_that_share_their_bytes_are_bounded() {
        let mut b = crs_bytes(&[("x", 0, 0)]);
        let long = b.len() as u32;
        b.extend(vec![b'a'; 0x1_0000]);
        b.push(0);
        let at = b.len() as u32;
        for _ in 0..1000 {
            b.extend_from_slice(&long.to_le_bytes());
            b.extend_from_slice(&[0; 4]);
        }
        b[0xD0..0xD4].copy_from_slice(&at.to_le_bytes());
        b[0xD4..0xD8].copy_from_slice(&1000u32.to_le_bytes());
        assert!(read(&b).is_err());
    }

    #[test]
    fn damaged_files_are_errors_not_panics() {
        let crs = crs_bytes(&[("arm", 0, 0x10), ("value", 2, 8)]);
        for at in 0..crs.len() {
            let _ = static_names(&crs[..at], [0x10_0000, 0x11_0000, 0x11_2000]);
            let mut d = crs.clone();
            d[at] ^= 0xFF;
            let _ = static_names(&d, [0x10_0000, 0x11_0000, 0x11_2000]);
        }
        let b = cro_bytes();
        for cut in 0..b.len() {
            let _ = elf_of(&b[..cut]);
        }
        for at in 0..b.len() {
            for flip in [0xFF, 0x80, 0x01] {
                let mut d = b.clone();
                d[at] ^= flip;
                let _ = elf_of(&d);
            }
        }
    }
}
