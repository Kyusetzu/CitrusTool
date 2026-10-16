//! An ELF32 ARM file from a title's decompressed code and its ExHeader code set, for Ghidra.
//!
//! The decompressed `code.bin` holds text at 0, read-only data at `text.pages * 0x1000` and data at
//! `(text.pages + rodata.pages) * 0x1000`; BSS follows the data in memory.

use super::FormatError;
use super::exheader::ExHeader;

const PAGE: u64 = 0x1000;
const EHDR_LEN: usize = 52;
const PHDR_LEN: usize = 32;
const SHDR_LEN: usize = 40;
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

    let code_end = CODE_OFFSET.checked_add(code.len() as u64).ok_or_else(bad)?;
    let shstrtab_offset = to_u32(code_end)?;
    let shoff = to_u32((code_end + shstrtab.len() as u64).next_multiple_of(4))?;
    let file_offset = |part: &Part| to_u32(CODE_OFFSET + part.code_offset);

    let mut elf = Vec::with_capacity(shoff as usize + 6 * SHDR_LEN);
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
    put16(&mut elf, 6);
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
    Ok(elf)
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
}
