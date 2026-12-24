//! An ELF32 ARM file from a title's decompressed code and its ExHeader code set, for Ghidra.
//!
//! The decompressed `code.bin` holds text at 0, read-only data at `text.pages * 0x1000` and data at
//! `(text.pages + rodata.pages) * 0x1000`; BSS follows the data in memory.

use super::FormatError;
use super::exheader::{CodeSegment, ExHeader};

const PAGE: u64 = 0x1000;
const EHDR_LEN: usize = 52;
const PHDR_LEN: usize = 32;
const SHDR_LEN: usize = 40;
const SYM_LEN: usize = 16;
/// Where the code starts in the ELF file (page-aligned, so segment offsets match vaddrs mod 0x1000).
const CODE_OFFSET: u64 = PAGE;
const EM_ARM: u16 = 40;
/// ARM EABI version 5, as 3DS toolchains write it.
const EF_ARM_EABI_VER5: u32 = 0x0500_0000;

fn bad() -> FormatError {
    FormatError::BadValue { what: "code set" }
}

fn to_u32(value: u64) -> Result<u32, FormatError> {
    u32::try_from(value).map_err(|_| bad())
}

/// A name for a place in the code: Thumb functions have the lowest bit of their address set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    pub address: u32,
}

/// One loadable part of the code: where it lies in `code.bin` and in memory.
struct Part {
    name: &'static str,
    code_offset: u64,
    address: u32,
    file_size: u32,
    mem_size: u32,
    /// PF_X = 1, PF_W = 2, PF_R = 4.
    flags: u32,
    /// SHF_WRITE = 1, SHF_ALLOC = 2, SHF_EXECINSTR = 4.
    section_flags: u32,
}

/// Builds the ELF for `code` (decompressed) as laid out by `exheader`'s code set: three PT_LOAD
/// segments (text R+X, rodata R, data R+W with BSS), entry at the text address, and the
/// sections `.text`, `.rodata`, `.data`, `.bss` and `.shstrtab`.
pub fn build_arm_elf(code: &[u8], exheader: &ExHeader) -> Result<Vec<u8>, FormatError> {
    Ok(build_arm_elf_named(code, exheader, &[])?.0)
}

/// Like [`build_arm_elf`], with `symbols` in a symbol table (`.symtab` and `.strtab`): functions
/// in the text, objects elsewhere. Those outside the code set are left out; the number beside the
/// ELF counts those in it.
pub fn build_arm_elf_named(
    code: &[u8],
    exheader: &ExHeader,
    symbols: &[Symbol],
) -> Result<(Vec<u8>, usize), FormatError> {
    let (text, rodata, data) = (exheader.text, exheader.rodata, exheader.data);
    let pages = |n: u32| u64::from(n).checked_mul(PAGE).ok_or_else(bad);
    let rodata_offset = pages(text.pages)?;
    let data_offset = rodata_offset
        .checked_add(pages(rodata.pages)?)
        .ok_or_else(bad)?;
    let required = data_offset
        .checked_add(u64::from(data.size))
        .ok_or_else(bad)?;
    if (code.len() as u64) < required
        || u64::from(text.size) > pages(text.pages)?
        || u64::from(rodata.size) > pages(rodata.pages)?
    {
        return Err(bad());
    }
    // Each segment starts on a page, ends inside the 32-bit address space and before the next.
    let spans = [
        (text.address, pages(text.pages)?),
        (rodata.address, pages(rodata.pages)?),
        (
            data.address,
            u64::from(data.size) + u64::from(exheader.bss_size),
        ),
    ];
    let mut previous_end = 0;
    for (address, len) in spans {
        let start = u64::from(address);
        if start % PAGE != 0 || start < previous_end || start + len > 1 << 32 {
            return Err(bad());
        }
        previous_end = start + len;
    }
    let parts = [
        Part {
            name: ".text",
            code_offset: 0,
            address: text.address,
            file_size: text.size,
            mem_size: to_u32(pages(text.pages)?)?,
            flags: 5,
            section_flags: 6,
        },
        Part {
            name: ".rodata",
            code_offset: rodata_offset,
            address: rodata.address,
            file_size: rodata.size,
            mem_size: to_u32(pages(rodata.pages)?)?,
            flags: 4,
            section_flags: 2,
        },
        Part {
            name: ".data",
            code_offset: data_offset,
            address: data.address,
            file_size: data.size,
            mem_size: data.size.checked_add(exheader.bss_size).ok_or_else(bad)?,
            flags: 6,
            section_flags: 3,
        },
    ];
    let bss_address = data.address.checked_add(data.size).ok_or_else(bad)?;

    let mut shstrtab = vec![0u8];
    let mut name_at = |name: &str| {
        let at = shstrtab.len() as u32;
        shstrtab.extend_from_slice(name.as_bytes());
        shstrtab.push(0);
        at
    };
    let names: Vec<u32> = parts.iter().map(|p| name_at(p.name)).collect();
    let bss_name = name_at(".bss");
    let shstrtab_name = name_at(".shstrtab");
    // an ELF without names has no table for them
    let table_names = (!symbols.is_empty()).then(|| (name_at(".symtab"), name_at(".strtab")));
    // the sections a name can lie in, by number: text, rodata, data, bss
    let spans = [
        (text.address, text.size, 1u16),
        (rodata.address, rodata.size, 2),
        (data.address, data.size, 3),
        (bss_address, exheader.bss_size, 4),
    ];
    let mut symtab = vec![0u8; if symbols.is_empty() { 0 } else { SYM_LEN }];
    let mut strtab = vec![0u8; symtab.len().min(1)];
    for s in symbols {
        let at = u64::from(s.address);
        let end = |p: &(u32, u32, u16)| u64::from(p.0) + u64::from(p.1);
        let inside = spans
            .iter()
            .find(|p| (u64::from(p.0)..end(p)).contains(&at));
        // the end of a part has names of its own, where no other part begins
        let Some(&(.., section)) = inside.or_else(|| spans.iter().find(|p| end(p) == at)) else {
            continue;
        };
        symtab.extend_from_slice(&to_u32(strtab.len() as u64)?.to_le_bytes());
        symtab.extend_from_slice(&s.address.to_le_bytes());
        symtab.extend_from_slice(&[0; 4]);
        // global; a function or an object
        symtab.extend_from_slice(&[if section == 1 { 0x12 } else { 0x11 }, 0]);
        symtab.extend_from_slice(&section.to_le_bytes());
        strtab.extend_from_slice(s.name.as_bytes());
        strtab.push(0);
    }

    let code_end = CODE_OFFSET.checked_add(code.len() as u64).ok_or_else(bad)?;
    let shstrtab_offset = to_u32(code_end)?;
    let symtab_offset = to_u32((code_end + shstrtab.len() as u64).next_multiple_of(4))?;
    let strtab_offset = to_u32(u64::from(symtab_offset) + symtab.len() as u64)?;
    let shoff = to_u32((u64::from(strtab_offset) + strtab.len() as u64).next_multiple_of(4))?;
    let file_offset = |part: &Part| to_u32(CODE_OFFSET + part.code_offset);

    let mut elf = Vec::with_capacity(shoff as usize + 8 * SHDR_LEN);
    elf.extend_from_slice(&[0x7F, b'E', b'L', b'F', 1, 1, 1, 0]);
    elf.resize(16, 0);
    let put16 = |elf: &mut Vec<u8>, v: u16| elf.extend_from_slice(&v.to_le_bytes());
    put16(&mut elf, 2); // ET_EXEC
    put16(&mut elf, EM_ARM);
    let put32 = |elf: &mut Vec<u8>, v: u32| elf.extend_from_slice(&v.to_le_bytes());
    put32(&mut elf, 1); // EV_CURRENT
    put32(&mut elf, text.address);
    put32(&mut elf, EHDR_LEN as u32);
    put32(&mut elf, shoff);
    put32(&mut elf, EF_ARM_EABI_VER5);
    put16(&mut elf, EHDR_LEN as u16);
    put16(&mut elf, PHDR_LEN as u16);
    put16(&mut elf, parts.len() as u16);
    put16(&mut elf, SHDR_LEN as u16);
    put16(&mut elf, if table_names.is_some() { 8 } else { 6 });
    put16(&mut elf, 5);
    for part in &parts {
        for value in [
            1, // PT_LOAD
            file_offset(part)?,
            part.address,
            part.address,
            part.file_size,
            part.mem_size,
            part.flags,
            PAGE as u32,
        ] {
            put32(&mut elf, value);
        }
    }
    elf.resize(CODE_OFFSET as usize, 0);
    elf.extend_from_slice(code);
    elf.extend_from_slice(&shstrtab);
    elf.resize(symtab_offset as usize, 0);
    elf.extend_from_slice(&symtab);
    elf.extend_from_slice(&strtab);
    elf.resize(shoff as usize, 0);

    let section = |elf: &mut Vec<u8>, fields: [u32; 10]| {
        fields.iter().for_each(|v| put32(elf, *v));
    };
    section(&mut elf, [0; 10]);
    for (part, name) in parts.iter().zip(&names) {
        section(
            &mut elf,
            [
                *name,
                1, // SHT_PROGBITS
                part.section_flags,
                part.address,
                file_offset(part)?,
                part.file_size,
                0,
                0,
                4,
                0,
            ],
        );
    }
    section(
        &mut elf,
        [
            bss_name,
            8, // SHT_NOBITS
            3,
            bss_address,
            file_offset(&parts[2])? + data.size,
            exheader.bss_size,
            0,
            0,
            if bss_address % 4 == 0 { 4 } else { 1 },
            0,
        ],
    );
    section(
        &mut elf,
        [
            shstrtab_name,
            3, // SHT_STRTAB
            0,
            0,
            shstrtab_offset,
            shstrtab.len() as u32,
            0,
            0,
            1,
            0,
        ],
    );
    if let Some((symtab_name, strtab_name)) = table_names {
        let (symbols, names) = (symtab.len() as u32, strtab.len() as u32);
        // SHT_SYMTAB: its names are in section 7, the globals start at 1
        section(
            &mut elf,
            [
                symtab_name,
                2,
                0,
                0,
                symtab_offset,
                symbols,
                7,
                1,
                4,
                SYM_LEN as u32,
            ],
        );
        section(
            &mut elf,
            [strtab_name, 3, 0, 0, strtab_offset, names, 0, 0, 1, 0],
        );
    }
    Ok((elf, (symtab.len() / SYM_LEN).saturating_sub(1)))
}

/// The largest ELF [`parse_arm_elf`] is given: room for a code set at the 3DS's code limit.
pub const MAX_ELF_SIZE: u64 = 0x800_0000;

/// Where 3DS applications load their text segment.
const APPLICATION_BASE: u32 = 0x0010_0000;
const PT_LOAD: u32 = 1;
/// makerom's `PF_CTRSDK` marker in `p_flags`; it says nothing about the access rights.
const PF_CTRSDK: u32 = 0x8000_0000;

/// The code set of an ARM ELF, as a CXI stores it: three segments, the BSS size, and `code.bin`
/// with text at 0, rodata at `text.pages * 0x1000` and data at `(text.pages + rodata.pages) *
/// 0x1000`, each padded with zeros to whole pages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElfCode {
    pub text: CodeSegment,
    pub rodata: CodeSegment,
    pub data: CodeSegment,
    pub bss_size: u32,
    pub code: Vec<u8>,
}

/// Why an ELF cannot become a 3DS code set.
#[derive(Debug, thiserror::Error)]
pub enum ElfError {
    #[error("not an ELF file")]
    NotElf,
    #[error("not a 32-bit little-endian ARM ELF")]
    NotArm32,
    #[error("not an executable ELF (e_type is not ET_EXEC)")]
    NotExecutable,
    #[error("the ELF is larger than {MAX_ELF_SIZE:#x} bytes")]
    TooLarge,
    #[error(
        "the code set is larger than the 3DS code limit of {:#x} bytes",
        super::blz::MAX_CODE
    )]
    CodeTooLarge,
    #[error("the ELF is truncated: {what} lies past its end")]
    Truncated { what: &'static str },
    #[error("the ELF has no text segment (a PT_LOAD with flags R+X and file data)")]
    NoText,
    #[error(
        "program header {index}: flags {flags:#x} make a second segment of its kind or are not R+X, R or R+W"
    )]
    AmbiguousSegment { index: usize, flags: u32 },
    #[error("program header {index}: {what}")]
    BadSegment { index: usize, what: &'static str },
    #[error("the entry point {entry:#x} is not the start of the text segment")]
    NotAtCodeStart { entry: u32 },
    #[error("3DS applications load at 0x00100000, but the text segment is at {address:#x}")]
    WrongBase { address: u32 },
}

/// One `PT_LOAD` program header.
struct Load {
    index: usize,
    offset: u32,
    vaddr: u32,
    filesz: u32,
    memsz: u32,
}

/// Reads the code set of an ARM ELF (devkitARM/libctru homebrew), as makerom's `code.c` does but
/// strictly: exactly one R+X `PT_LOAD` (text, at 0x00100000, holding the entry point), at most one
/// R (rodata) and one R+W (data, its BSS is `p_memsz - p_filesz`), page-aligned and in that order.
/// Any other `PT_LOAD` with contents is refused instead of being dropped; other header types are
/// ignored. A missing rodata or data segment is empty and placed right after the one before.
pub fn parse_arm_elf(bytes: &[u8]) -> Result<ElfCode, ElfError> {
    if bytes.len() as u64 > MAX_ELF_SIZE {
        return Err(ElfError::TooLarge);
    }
    if bytes.len() < 4 || bytes[..4] != [0x7F, b'E', b'L', b'F'] {
        return Err(ElfError::NotElf);
    }
    if bytes.len() < EHDR_LEN {
        return Err(ElfError::Truncated {
            what: "the ELF header",
        });
    }
    let u16_at = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let u32_at = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().expect("4 bytes"));
    if bytes[4] != 1 || bytes[5] != 1 || u16_at(0x12) != EM_ARM {
        return Err(ElfError::NotArm32);
    }
    if u16_at(0x10) != 2 {
        return Err(ElfError::NotExecutable);
    }
    let entry = u32_at(0x18);
    let (phoff, phentsize, phnum) = (
        u64::from(u32_at(0x1C)),
        u64::from(u16_at(0x2A)),
        u64::from(u16_at(0x2C)),
    );
    if phnum > 0 && phentsize < PHDR_LEN as u64 {
        return Err(ElfError::Truncated {
            what: "a program header (e_phentsize is too small)",
        });
    }
    if phoff + phentsize * phnum > bytes.len() as u64 {
        return Err(ElfError::Truncated {
            what: "the program header table",
        });
    }

    let mut classes: [Option<Load>; 3] = [None, None, None];
    for index in 0..phnum as usize {
        let at = (phoff + phentsize * index as u64) as usize;
        if u32_at(at) != PT_LOAD {
            continue;
        }
        let load = Load {
            index,
            offset: u32_at(at + 4),
            vaddr: u32_at(at + 8),
            filesz: u32_at(at + 16),
            memsz: u32_at(at + 20),
        };
        let flags = u32_at(at + 24) & !PF_CTRSDK;
        if load.memsz == 0 && load.filesz == 0 {
            continue;
        }
        let class = match flags {
            5 => 0,
            4 => 1,
            6 => 2,
            _ => return Err(ElfError::AmbiguousSegment { index, flags }),
        };
        if classes[class].is_some() {
            return Err(ElfError::AmbiguousSegment { index, flags });
        }
        if load.filesz > load.memsz {
            return Err(ElfError::BadSegment {
                index,
                what: "p_filesz is larger than p_memsz",
            });
        }
        if u64::from(load.offset) + u64::from(load.filesz) > bytes.len() as u64 {
            return Err(ElfError::Truncated {
                what: "a segment's file data",
            });
        }
        if u64::from(load.vaddr) % PAGE != 0 {
            return Err(ElfError::BadSegment {
                index,
                what: "the address is not page-aligned",
            });
        }
        if u64::from(load.vaddr) + u64::from(load.memsz) > 1 << 32 {
            return Err(ElfError::BadSegment {
                index,
                what: "the segment runs past 4 GiB",
            });
        }
        classes[class] = Some(load);
    }
    let [text, rodata, data] = classes;
    let text = match text {
        Some(text) if text.filesz > 0 => text,
        _ => return Err(ElfError::NoText),
    };
    if text.vaddr != APPLICATION_BASE {
        return Err(ElfError::WrongBase {
            address: text.vaddr,
        });
    }
    if entry != text.vaddr {
        return Err(ElfError::NotAtCodeStart { entry });
    }

    let bss_size = data.as_ref().map_or(0, |data| data.memsz - data.filesz);
    let data_index = data.as_ref().map(|data| data.index);
    let pages = |size: u32| u32::try_from(u64::from(size).div_ceil(PAGE)).expect("< 2^20");
    let mut code = Vec::new();
    let mut segments = Vec::with_capacity(3);
    // where the next segment may start: after the previous one's pages (text, rodata) or memory
    let mut next = u64::from(text.vaddr);
    for load in [Some(text), rodata, data] {
        let Some(load) = load else {
            segments.push(CodeSegment {
                address: u32::try_from(next).map_err(|_| ElfError::BadSegment {
                    index: 0,
                    what: "the code set runs past 4 GiB",
                })?,
                pages: 0,
                size: 0,
            });
            continue;
        };
        if u64::from(load.vaddr) < next {
            return Err(ElfError::BadSegment {
                index: load.index,
                what: "the segment overlaps the one before or is out of order (text, rodata, data)",
            });
        }
        let segment = CodeSegment {
            address: load.vaddr,
            pages: pages(load.filesz),
            size: load.filesz,
        };
        // Only data may continue as zero-filled memory (its BSS); a CXI has no room for it in
        // text or rodata, and makerom would drop it silently.
        if Some(load.index) != data_index && u64::from(load.memsz) > u64::from(segment.pages) * PAGE
        {
            return Err(ElfError::BadSegment {
                index: load.index,
                what: "text and rodata cannot have zero-filled memory beyond their file data",
            });
        }
        // checked before allocating: segments may share file data, so the code can outgrow the ELF
        if code.len() as u64 + u64::from(segment.pages) * PAGE > super::blz::MAX_CODE as u64 {
            return Err(ElfError::CodeTooLarge);
        }
        let start = load.offset as usize;
        code.extend_from_slice(&bytes[start..start + load.filesz as usize]);
        code.resize(
            code.len() + (u64::from(segment.pages) * PAGE) as usize - load.filesz as usize,
            0,
        );
        next = u64::from(load.vaddr) + (u64::from(segment.pages) * PAGE).max(u64::from(load.memsz));
        segments.push(segment);
    }
    Ok(ElfCode {
        text: segments[0],
        rodata: segments[1],
        data: segments[2],
        bss_size,
        code,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::ncch::build_exheader;

    fn u16_at(b: &[u8], at: usize) -> u16 {
        u16::from_le_bytes(b[at..at + 2].try_into().unwrap())
    }

    fn u32_at(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    /// (type, offset, vaddr, filesz, memsz, flags) of every program header.
    fn segments(elf: &[u8]) -> Vec<(u32, u32, u32, u32, u32, u32)> {
        let (phoff, phnum) = (u32_at(elf, 0x1C) as usize, u16_at(elf, 0x2C) as usize);
        (0..phnum)
            .map(|i| {
                let at = phoff + 32 * i;
                (
                    u32_at(elf, at),
                    u32_at(elf, at + 4),
                    u32_at(elf, at + 8),
                    u32_at(elf, at + 16),
                    u32_at(elf, at + 20),
                    u32_at(elf, at + 24),
                )
            })
            .collect()
    }

    /// text 0x100000 / 2 pages / 0x1800, rodata 0x102000 / 1 page / 0x800, data 0x103000 / 1 page /
    /// 0x10, bss 0x20.
    fn exheader() -> ExHeader {
        exheader_with(&[])
    }

    fn code() -> Vec<u8> {
        (0..0x4000u32).map(|i| (i / 0x1000) as u8 + 1).collect()
    }

    #[test]
    fn elf_header_is_arm_little_endian() {
        let elf = build_arm_elf(&code(), &exheader()).unwrap();
        assert_eq!(elf[..6], [0x7F, b'E', b'L', b'F', 1, 1]);
        assert_eq!(u16_at(&elf, 0x10), 2);
        assert_eq!(u16_at(&elf, 0x12), 40);
        assert_eq!(u32_at(&elf, 0x18), 0x100000);
        assert_eq!(u32_at(&elf, 0x24), 0x0500_0000);
    }

    #[test]
    fn names_go_into_a_symbol_table() {
        let named = |name: &str, address| Symbol {
            name: name.to_string(),
            address,
        };
        let symbols = [
            named("arm", 0x10_0010),
            named("thumb", 0x10_0021),
            named("table", 0x10_2004),
            named("value", 0x10_3008),
            named("bss", 0x10_3010),
            named("end", 0x10_3018),
            named("nowhere", 0x20_0000),
        ];
        let plain = build_arm_elf(&code(), &exheader()).unwrap();
        let (elf, held) = build_arm_elf_named(&code(), &exheader(), &symbols).unwrap();
        assert_eq!(held, 6);
        assert_eq!(segments(&elf), segments(&plain));
        let sections = u32_at(&elf, 0x20) as usize;
        assert_eq!((u16_at(&elf, 0x30), u16_at(&elf, 0x32)), (8, 5));
        let (table, text) = (sections + 6 * 40, sections + 7 * 40);
        assert_eq!((u32_at(&elf, table + 4), u32_at(&elf, table + 24)), (2, 7));
        let (from, size) = (u32_at(&elf, table + 16) as usize, u32_at(&elf, table + 20));
        let names = u32_at(&elf, text + 16) as usize;
        let got: Vec<(String, u32, u8, u16)> = (1..size as usize / 16)
            .map(|i| {
                let at = from + 16 * i;
                let name = names + u32_at(&elf, at) as usize;
                let end = name + elf[name..].iter().position(|&b| b == 0).unwrap();
                (
                    String::from_utf8(elf[name..end].to_vec()).unwrap(),
                    u32_at(&elf, at + 4),
                    elf[at + 12],
                    u16_at(&elf, at + 14),
                )
            })
            .collect();
        let want = [
            ("arm", 0x10_0010, 0x12, 1),
            ("thumb", 0x10_0021, 0x12, 1),
            ("table", 0x10_2004, 0x11, 2),
            ("value", 0x10_3008, 0x11, 3),
            ("bss", 0x10_3010, 0x11, 4),
            ("end", 0x10_3018, 0x11, 4),
        ];
        assert_eq!(got, want.map(|(n, a, i, s)| (n.to_string(), a, i, s)));
    }

    #[test]
    fn segments_match_the_code_set() {
        let code = code();
        let elf = build_arm_elf(&code, &exheader()).unwrap();
        let segs = segments(&elf);
        assert_eq!(segs.len(), 3);
        let expected = [
            (0x100000, 0x1800, 0x2000, 5, 0),
            (0x102000, 0x800, 0x1000, 4, 0x2000),
            (0x103000, 0x10, 0x30, 6, 0x3000),
        ];
        for (seg, (vaddr, filesz, memsz, flags, code_at)) in segs.iter().zip(expected) {
            assert_eq!(
                (seg.0, seg.2, seg.3, seg.4, seg.5),
                (1, vaddr, filesz, memsz, flags)
            );
            let at = seg.1 as usize;
            assert_eq!(
                elf[at..at + filesz as usize],
                code[code_at..code_at + filesz as usize]
            );
        }
    }

    #[test]
    fn short_code_is_refused() {
        let code = code();
        assert!(build_arm_elf(&code[..0x3000 + 0x10 - 1], &exheader()).is_err());
        assert!(build_arm_elf(&code[..0x3010], &exheader()).is_ok());
    }

    #[test]
    fn overflowing_pages_are_refused() {
        let mut bytes = build_exheader("citrus", false, 1);
        bytes[0x14..0x18].copy_from_slice(&u32::MAX.to_le_bytes());
        let exheader = ExHeader::parse(&bytes).unwrap();
        assert!(build_arm_elf(&code(), &exheader).is_err());
    }

    fn exheader_with(changes: &[(usize, u32)]) -> ExHeader {
        let mut bytes = build_exheader("citrus", false, 1);
        for (at, value) in [
            (0x10, 0x100000u32),
            (0x14, 2),
            (0x18, 0x1800),
            (0x20, 0x102000),
            (0x24, 1),
            (0x28, 0x800),
            (0x30, 0x103000),
            (0x34, 1),
            (0x38, 0x10),
            (0x3C, 0x20),
        ]
        .into_iter()
        .chain(changes.iter().copied())
        {
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        ExHeader::parse(&bytes).unwrap()
    }

    #[test]
    fn unaligned_segment_address_is_refused() {
        for (at, address) in [(0x10, 0x100010), (0x20, 0x102010), (0x30, 0x103010)] {
            let exheader = exheader_with(&[(at, address)]);
            assert!(build_arm_elf(&code(), &exheader).is_err(), "{at:#x}");
        }
    }

    #[test]
    fn segment_past_the_address_space_is_refused() {
        // data at 0xFFFFF000, 0x10 bytes + bss 0x1000 runs past 4 GiB
        let exheader = exheader_with(&[(0x30, 0xFFFF_F000), (0x3C, 0x1000)]);
        assert!(build_arm_elf(&code(), &exheader).is_err());
    }

    #[test]
    fn overlapping_segments_are_refused() {
        // rodata starts inside the two text pages
        let exheader = exheader_with(&[(0x20, 0x101000)]);
        assert!(build_arm_elf(&code(), &exheader).is_err());
    }

    /// sh_addralign of `.bss` (section 4).
    fn bss_align(elf: &[u8]) -> u32 {
        u32_at(elf, u32_at(elf, 0x20) as usize + 40 * 4 + 32)
    }

    #[test]
    fn bss_alignment_fits_its_address() {
        assert_eq!(bss_align(&build_arm_elf(&code(), &exheader()).unwrap()), 4);
        let odd = exheader_with(&[(0x38, 0x11)]);
        assert_eq!(bss_align(&build_arm_elf(&code(), &odd).unwrap()), 1);
    }

    #[test]
    fn section_names_are_present() {
        let elf = build_arm_elf(&code(), &exheader()).unwrap();
        let (shoff, shnum, shstrndx) = (
            u32_at(&elf, 0x20) as usize,
            u16_at(&elf, 0x30) as usize,
            u16_at(&elf, 0x32) as usize,
        );
        assert_eq!((shnum, shstrndx), (6, 5));
        let strtab = shoff + 40 * shstrndx;
        let (off, size) = (
            u32_at(&elf, strtab + 16) as usize,
            u32_at(&elf, strtab + 20) as usize,
        );
        let names = String::from_utf8_lossy(&elf[off..off + size]).into_owned();
        for name in [".text", ".rodata", ".data", ".bss", ".shstrtab"] {
            assert!(names.contains(name), "{name}");
        }
    }

    /// The input of [`build_arm_elf`] as a parse should give it back: every byte past a segment's
    /// file size zeroed.
    fn padded_code() -> Vec<u8> {
        let mut code = code();
        for (start, size) in [(0, 0x1800), (0x2000, 0x800), (0x3000, 0x10)] {
            let page_end = (start + size as usize).next_multiple_of(0x1000);
            code[start + size as usize..page_end].fill(0);
        }
        code
    }

    #[test]
    fn exported_elf_parses_back() {
        let elf = build_arm_elf(&code(), &exheader()).unwrap();
        let parsed = parse_arm_elf(&elf).unwrap();
        let exheader = exheader();
        assert_eq!(
            (parsed.text, parsed.rodata, parsed.data, parsed.bss_size),
            (
                exheader.text,
                exheader.rodata,
                exheader.data,
                exheader.bss_size
            )
        );
        assert!(parsed.code == padded_code());
    }

    /// An ELF with the given `(type, flags, vaddr, filesz, memsz)` program headers; each segment's
    /// bytes (a fill of its index + 1) start on their own page of the file.
    fn raw_elf(entry: u32, headers: &[(u32, u32, u32, u32, u32)]) -> Vec<u8> {
        let mut elf = vec![0x7F, b'E', b'L', b'F', 1, 1, 1];
        elf.resize(16, 0);
        let put16 = |elf: &mut Vec<u8>, v: u16| elf.extend_from_slice(&v.to_le_bytes());
        let put32 = |elf: &mut Vec<u8>, v: u32| elf.extend_from_slice(&v.to_le_bytes());
        put16(&mut elf, 2);
        put16(&mut elf, 40);
        put32(&mut elf, 1);
        put32(&mut elf, entry);
        put32(&mut elf, 52);
        put32(&mut elf, 0);
        put32(&mut elf, 0x0500_0000);
        put16(&mut elf, 52);
        put16(&mut elf, 32);
        put16(&mut elf, headers.len() as u16);
        put16(&mut elf, 40);
        put16(&mut elf, 0);
        put16(&mut elf, 0);
        let offset = |i: usize| 0x1000 * (i as u32 + 1);
        for (i, &(kind, flags, vaddr, filesz, memsz)) in headers.iter().enumerate() {
            for v in [kind, offset(i), vaddr, vaddr, filesz, memsz, flags, 0x1000] {
                put32(&mut elf, v);
            }
        }
        for (i, &(_, _, _, filesz, _)) in headers.iter().enumerate() {
            elf.resize(offset(i) as usize, 0);
            elf.extend(std::iter::repeat_n(i as u8 + 1, filesz as usize));
        }
        elf
    }

    const LOAD: u32 = 1;
    /// text, rodata and data as the 3dsx linker script lays them out.
    fn standard() -> Vec<(u32, u32, u32, u32, u32)> {
        vec![
            (LOAD, 5, 0x100000, 0x1800, 0x1800),
            (LOAD, 4, 0x102000, 0x800, 0x800),
            (LOAD, 6, 0x103000, 0x10, 0x30),
        ]
    }

    #[test]
    fn standard_layout_parses() {
        let parsed = parse_arm_elf(&raw_elf(0x100000, &standard())).unwrap();
        assert_eq!(
            parsed.text,
            CodeSegment {
                address: 0x100000,
                pages: 2,
                size: 0x1800
            }
        );
        assert_eq!(
            parsed.rodata,
            CodeSegment {
                address: 0x102000,
                pages: 1,
                size: 0x800
            }
        );
        assert_eq!(
            parsed.data,
            CodeSegment {
                address: 0x103000,
                pages: 1,
                size: 0x10
            }
        );
        assert_eq!(parsed.bss_size, 0x20);
        assert_eq!(parsed.code.len(), 0x4000);
        assert_eq!(
            (parsed.code[0], parsed.code[0x2000], parsed.code[0x3000]),
            (1, 2, 3)
        );
        assert_eq!(parsed.code[0x1800], 0);
    }

    #[test]
    fn other_header_types_and_sdk_bit_are_ignored() {
        let mut headers = standard();
        headers[1].1 |= 0x8000_0000;
        headers.push((0x7000_0001, 4, 0x102100, 0x10, 0x10)); // PT_ARM_EXIDX
        headers.push((LOAD, 6, 0x104000, 0, 0)); // empty PT_LOAD
        assert!(parse_arm_elf(&raw_elf(0x100000, &headers)).is_ok());
    }

    #[test]
    fn bss_only_data_keeps_its_bss() {
        let mut headers = standard();
        headers[2] = (LOAD, 6, 0x103000, 0, 0x2000);
        let parsed = parse_arm_elf(&raw_elf(0x100000, &headers)).unwrap();
        assert_eq!(
            parsed.data,
            CodeSegment {
                address: 0x103000,
                pages: 0,
                size: 0
            }
        );
        assert_eq!(parsed.bss_size, 0x2000);
        assert_eq!(parsed.code.len(), 0x3000);
    }

    #[test]
    fn missing_rodata_and_data_follow_the_text() {
        let parsed = parse_arm_elf(&raw_elf(0x100000, &standard()[..1])).unwrap();
        assert_eq!(
            parsed.rodata,
            CodeSegment {
                address: 0x102000,
                pages: 0,
                size: 0
            }
        );
        assert_eq!(
            parsed.data,
            CodeSegment {
                address: 0x102000,
                pages: 0,
                size: 0
            }
        );
        assert_eq!(parsed.bss_size, 0);
    }

    #[test]
    fn ambiguous_segments_are_refused() {
        for (extra, index) in [
            ((LOAD, 5, 0x105000, 0x10, 0x10), 3), // a second R+X
            ((LOAD, 7, 0x105000, 0x10, 0x10), 3), // R+W+X
            ((LOAD, 2, 0x105000, 0x10, 0x10), 3), // W only
        ] {
            let mut headers = standard();
            headers.push(extra);
            match parse_arm_elf(&raw_elf(0x100000, &headers)) {
                Err(ElfError::AmbiguousSegment { index: i, .. }) => assert_eq!(i, index),
                other => panic!("{extra:?}: {other:?}"),
            }
        }
    }

    #[test]
    fn broken_program_headers_are_errors() {
        // file data past the end
        let mut elf = raw_elf(0x100000, &standard());
        let len = elf.len();
        elf.truncate(len - 8);
        assert!(parse_arm_elf(&elf).is_err());
        // filesz > memsz
        let mut headers = standard();
        headers[1].4 = 0x10;
        assert!(parse_arm_elf(&raw_elf(0x100000, &headers)).is_err());
        // program header table past the end
        let mut elf = raw_elf(0x100000, &standard());
        elf[0x2C..0x2E].copy_from_slice(&0x7FFFu16.to_le_bytes());
        assert!(parse_arm_elf(&elf).is_err());
        let mut elf = raw_elf(0x100000, &standard());
        elf[0x1C..0x20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_arm_elf(&elf).is_err());
        // past 4 GiB, unaligned rodata, rodata below text, rodata inside the text pages
        for (i, vaddr, memsz) in [
            (2, 0xFFFF_F000, 0x2000),
            (1, 0x102010, 0x800),
            (1, 0x0F_F000, 0x800),
            (1, 0x101000, 0x800),
        ] {
            let mut headers = standard();
            headers[i].2 = vaddr;
            headers[i].4 = memsz;
            assert!(
                parse_arm_elf(&raw_elf(0x100000, &headers)).is_err(),
                "{vaddr:#x}"
            );
        }
        // too short for a header
        assert!(parse_arm_elf(&[0x7F, b'E', b'L', b'F']).is_err());
    }

    #[test]
    fn wrong_identity_is_refused() {
        let elf = raw_elf(0x100000, &standard());
        let mut bad = elf.clone();
        bad[3] = b'G';
        assert!(matches!(parse_arm_elf(&bad), Err(ElfError::NotElf)));
        let mut bad = elf.clone();
        bad[4] = 2;
        assert!(matches!(parse_arm_elf(&bad), Err(ElfError::NotArm32)));
        let mut bad = elf.clone();
        bad[5] = 2;
        assert!(matches!(parse_arm_elf(&bad), Err(ElfError::NotArm32)));
        let mut bad = elf.clone();
        bad[0x12] = 62;
        assert!(matches!(parse_arm_elf(&bad), Err(ElfError::NotArm32)));
        let mut bad = elf.clone();
        bad[0x10] = 3;
        assert!(matches!(parse_arm_elf(&bad), Err(ElfError::NotExecutable)));
        let mut headers = standard();
        for h in &mut headers {
            h.2 += 0x100000;
        }
        assert!(matches!(
            parse_arm_elf(&raw_elf(0x200000, &headers)),
            Err(ElfError::WrongBase { address: 0x200000 })
        ));
        assert!(matches!(
            parse_arm_elf(&raw_elf(0x100004, &standard())),
            Err(ElfError::NotAtCodeStart { entry: 0x100004 })
        ));
        assert!(matches!(
            parse_arm_elf(&raw_elf(0x100000, &standard()[1..])),
            Err(ElfError::NoText)
        ));
    }

    #[test]
    fn zero_fill_in_text_or_rodata_is_refused() {
        for (i, filesz, memsz) in [(0, 0x1000, 0x5000), (1, 0x10, 0x4000)] {
            let mut headers = standard();
            headers[i].3 = filesz;
            headers[i].4 = memsz;
            if i == 0 {
                // keep rodata and data after the text's memory
                headers[1].2 = 0x105000;
                headers[2].2 = 0x106000;
            }
            match parse_arm_elf(&raw_elf(0x100000, &headers)) {
                Err(ElfError::BadSegment { index, .. }) => assert_eq!(index, i),
                other => panic!("{i}: {other:?}"),
            }
        }
    }

    #[test]
    fn code_over_the_code_limit_is_refused() {
        // three segments over the same 30 MiB of the file: 90 MiB of code from a 30 MiB ELF
        let size = 30 * 1024 * 1024;
        let headers = [
            (LOAD, 5, 0x100000, size, size),
            (LOAD, 4, 0x100000 + size, size, size),
            (LOAD, 6, 0x100000 + 2 * size, size, size),
        ];
        let mut elf = raw_elf(0x100000, &headers[..1]);
        elf[0x2C..0x2E].copy_from_slice(&3u16.to_le_bytes());
        for (i, &(kind, flags, vaddr, filesz, memsz)) in headers.iter().enumerate().skip(1) {
            let at = 52 + 32 * i;
            let row: Vec<u8> = [kind, 0x1000, vaddr, vaddr, filesz, memsz, flags, 0x1000]
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect();
            elf[at..at + 32].copy_from_slice(&row);
        }
        assert!(matches!(parse_arm_elf(&elf), Err(ElfError::CodeTooLarge)));
    }
}
