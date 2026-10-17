//! The ExHeader and access descriptor of a homebrew CXI.
//!
//! The settings are the homebrew profile of buildtools' `template.rsf` (Steveice10/buildtools,
//! `3ds/template.rsf`, with its Makefile defaults: memory type Application, system mode 64 MB, use on
//! SD), encoded as makerom's `exheader.c` and `accessdesc.c` do.

use crate::formats::elf::ElfCode;
use crate::formats::exheader::CodeSegment;

/// makerom's default program ID: application category, UniqueId 0xFF3FF, variation 0.
pub const DEFAULT_PROGRAM_ID: u64 = 0x0004_0000_0FF3_FF00;
/// The template's stack size.
pub const DEFAULT_STACK_SIZE: u32 = 0x4_0000;

/// The template's services, in its order (ExHeader 0x250, 8 bytes each).
pub const SERVICES: [&str; 31] = [
    "APT:U", "ac:u", "am:net", "boss:U", "cam:u", "cecd:u", "cfg:nor", "cfg:u", "csnd:SND",
    "dsp::DSP", "frd:u", "fs:USER", "gsp::Gpu", "gsp::Lcd", "hid:USER", "http:C", "ir:rst", "ir:u",
    "ir:USER", "mic:u", "mcu::HWC", "ndm:u", "news:s", "nwm::EXT", "nwm::UDS", "ptm:sysm", "ptm:u",
    "pxi:dev", "soc:U", "ssl:C", "y2r:u",
];

/// The template's dependencies (system modules), in its order (ExHeader 0x040).
pub const DEPENDENCIES: [u64; 30] = [
    0x0004_0130_0000_2402, // ac
    0x0004_0130_0000_1502, // am
    0x0004_0130_0000_3402, // boss
    0x0004_0130_0000_1602, // camera
    0x0004_0130_0000_2602, // cecd
    0x0004_0130_0000_1702, // cfg
    0x0004_0130_0000_1802, // codec
    0x0004_0130_0000_2702, // csnd
    0x0004_0130_0000_2802, // dlp
    0x0004_0130_0000_1A02, // dsp
    0x0004_0130_0000_3202, // friends
    0x0004_0130_0000_1B02, // gpio
    0x0004_0130_0000_1C02, // gsp
    0x0004_0130_0000_1D02, // hid
    0x0004_0130_0000_2902, // http
    0x0004_0130_0000_1E02, // i2c
    0x0004_0130_0000_3302, // ir
    0x0004_0130_0000_1F02, // mcu
    0x0004_0130_0000_2002, // mic
    0x0004_0130_0000_2B02, // ndm
    0x0004_0130_0000_3502, // news
    0x0004_0130_0000_2C02, // nim
    0x0004_0130_0000_2D02, // nwm
    0x0004_0130_0000_2102, // pdn
    0x0004_0130_0000_3102, // ps
    0x0004_0130_0000_2202, // ptm
    0x0004_0130_0000_3702, // ro
    0x0004_0130_0000_2E02, // socket
    0x0004_0130_0000_2302, // spi
    0x0004_0130_0000_2F02, // ssl
];

/// The ARM11 kernel capabilities (ExHeader 0x370), in makerom's order; the other 15 slots are
/// 0xFFFFFFFF.
pub const KERNEL_CAPS: [u32; 13] = [
    // syscalls 1-62, 71-88, 96-109, 112-115, 117-125: SVC n is bit n % 24 of mask n / 24
    0xF0FF_FFFE,
    0xF1FF_FFFF,
    0xF280_7FFF,
    0xF301_FFFF,
    0xF4EF_3FFF,
    0xF500_003F,
    // IO mapping 1FF00000-1FF7FFFF (DSP memory)
    0xFF81_FF00,
    0xFF81_FF80,
    // static mapping 1F000000-1F5FFFFF (VRAM), read-only
    0xFF91_F000,
    0xFF91_F600,
    // debug, non-alphanumeric names, shared page, main arguments, device memory, memory type
    // application, special memory arrangement, core 2
    0xFF00_316D,
    // handle table 0x200
    0xFE00_0200,
    // kernel release 2.33 (makerom reads the template's "33" as decimal)
    0xFC00_0221,
];

/// Every FS access right of the template (bits 0-21, makerom `exheader.h`).
const FS_ACCESS: u32 = 0x003F_FFFF;
/// The eight ARM9 IO rights, bit 8 use-on-SD and bit 9 DirectSdmc.
const ARM9_ACCESS: u32 = 0x3FF;
const ARM9_DESC_VERSION: u8 = 2;
/// Core version 2, affinity mask 1 and ideal processor 0, 64 MB system mode, priority 16 + 32.
const CORE_VERSION: u32 = 2;
const FLAG2: u8 = 0x04;
const PRIORITY: u8 = 0x30;
const MAX_CPU: u16 = 0x9E;
/// ExHeader flags: SD application, code not compressed.
const EXHEADER_FLAGS: u8 = 0x02;
/// Other attributes: the title has no RomFS.
const NOT_USE_ROMFS: u8 = 0x01;

/// What the ExHeader of one homebrew title is made from.
#[derive(Debug, Clone)]
pub struct ExHeaderSpec<'a> {
    /// At most 8 ASCII bytes.
    pub name: &'a str,
    pub program_id: u64,
    pub code: &'a ElfCode,
    pub stack_size: u32,
    pub has_romfs: bool,
}

/// The 0x800 bytes at NCCH 0x200: the ExHeader (0x400) and the access descriptor (0x400). The
/// access descriptor's signature is 0xFF and its NCCH-header modulus zero, as makerom writes them
/// without a signing key; its capabilities are the ExHeader's in makerom's subset form (priority
/// halved, ideal processor as a bitmask).
pub fn build_exheader(spec: &ExHeaderSpec) -> Vec<u8> {
    let mut b = vec![0u8; 0x800];
    let name = spec.name.as_bytes();
    b[..name.len().min(8)].copy_from_slice(&name[..name.len().min(8)]);
    b[0x0D] = EXHEADER_FLAGS;
    let mut segment = |at: usize, segment: CodeSegment| {
        b[at..at + 4].copy_from_slice(&segment.address.to_le_bytes());
        b[at + 4..at + 8].copy_from_slice(&segment.pages.to_le_bytes());
        b[at + 8..at + 12].copy_from_slice(&segment.size.to_le_bytes());
    };
    segment(0x10, spec.code.text);
    segment(0x20, spec.code.rodata);
    segment(0x30, spec.code.data);
    b[0x1C..0x20].copy_from_slice(&spec.stack_size.to_le_bytes());
    b[0x3C..0x40].copy_from_slice(&spec.code.bss_size.to_le_bytes());
    for (i, id) in DEPENDENCIES.iter().enumerate() {
        b[0x40 + 8 * i..0x48 + 8 * i].copy_from_slice(&id.to_le_bytes());
    }
    b[0x1C8..0x1D0].copy_from_slice(&spec.program_id.to_le_bytes());
    b[0x200..0x208].copy_from_slice(&spec.program_id.to_le_bytes());
    b[0x208..0x20C].copy_from_slice(&CORE_VERSION.to_le_bytes());
    b[0x20E] = FLAG2;
    b[0x20F] = PRIORITY;
    b[0x210..0x212].copy_from_slice(&MAX_CPU.to_le_bytes());
    b[0x248..0x24C].copy_from_slice(&FS_ACCESS.to_le_bytes());
    if !spec.has_romfs {
        b[0x24F] = NOT_USE_ROMFS;
    }
    for (i, service) in SERVICES.iter().enumerate() {
        let at = 0x250 + 8 * i;
        b[at..at + service.len()].copy_from_slice(service.as_bytes());
    }
    for i in 0..28 {
        let word = KERNEL_CAPS.get(i).copied().unwrap_or(0xFFFF_FFFF);
        b[0x370 + 4 * i..0x374 + 4 * i].copy_from_slice(&word.to_le_bytes());
    }
    b[0x3F0..0x3F4].copy_from_slice(&ARM9_ACCESS.to_le_bytes());
    b[0x3FF] = ARM9_DESC_VERSION;

    b[0x400..0x500].fill(0xFF);
    b.copy_within(0x200..0x400, 0x600);
    let ideal_processor = b[0x60E] & 0x03;
    b[0x60E] = (b[0x60E] & !0x03) | (1 << ideal_processor);
    b[0x60F] /= 2;
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::elf::ElfCode;
    use crate::formats::exheader::{CodeSegment, ExHeader};

    fn code() -> ElfCode {
        ElfCode {
            text: CodeSegment {
                address: 0x100000,
                pages: 2,
                size: 0x1800,
            },
            rodata: CodeSegment {
                address: 0x102000,
                pages: 1,
                size: 0x800,
            },
            data: CodeSegment {
                address: 0x103000,
                pages: 1,
                size: 0x10,
            },
            bss_size: 0x20,
            code: vec![0; 0x4000],
        }
    }

    fn built(has_romfs: bool) -> Vec<u8> {
        let code = code();
        build_exheader(&ExHeaderSpec {
            name: "hello",
            program_id: 0x0004_0000_00AB_C100,
            code: &code,
            stack_size: DEFAULT_STACK_SIZE,
            has_romfs,
        })
    }

    fn u32_at(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn exheader_reads_back() {
        let bytes = built(false);
        assert_eq!(bytes.len(), 0x800);
        let exheader = ExHeader::parse(&bytes).unwrap();
        let code = code();
        assert_eq!(exheader.name, "hello");
        assert_eq!(exheader.flags, 0x02);
        assert_eq!(
            (
                exheader.text,
                exheader.rodata,
                exheader.data,
                exheader.bss_size
            ),
            (code.text, code.rodata, code.data, code.bss_size)
        );
        assert_eq!(exheader.stack_size, 0x40000);
        assert_eq!(exheader.dependencies, DEPENDENCIES);
        assert_eq!(exheader.save_data_size, 0);
        assert_eq!(exheader.jump_id, 0x0004_0000_00AB_C100);
        assert_eq!(exheader.program_id, 0x0004_0000_00AB_C100);
        assert_eq!(exheader.core_version, 2);
    }

    #[test]
    fn profile_bytes_are_the_template() {
        let bytes = built(false);
        assert_eq!(bytes[0x20C..0x210], [0, 0, 0x04, 0x30]);
        assert_eq!(u16::from_le_bytes([bytes[0x210], bytes[0x211]]), 0x9E);
        assert_eq!(u32_at(&bytes, 0x248), 0x003F_FFFF);
        assert_eq!(bytes[0x24F], 1);
        assert_eq!(built(true)[0x24F], 0);
        assert_eq!(&bytes[0x250..0x258], b"APT:U\0\0\0");
        assert_eq!(&bytes[0x250 + 30 * 8..0x250 + 31 * 8], b"y2r:u\0\0\0");
        assert!(bytes[0x250 + 31 * 8..0x36F].iter().all(|&b| b == 0));
        assert_eq!(bytes[0x36F], 0);
        assert_eq!(u32_at(&bytes, 0x3F0), 0x3FF);
        assert_eq!(bytes[0x3FF], 2);
        for (i, name) in SERVICES.iter().enumerate() {
            let field = &bytes[0x250 + 8 * i..0x258 + 8 * i];
            assert_eq!(&field[..name.len()], name.as_bytes());
        }
    }

    #[test]
    fn kernel_caps_are_exact() {
        let bytes = built(false);
        let words: Vec<u32> = (0..28).map(|i| u32_at(&bytes, 0x370 + 4 * i)).collect();
        assert_eq!(words[..13], KERNEL_CAPS);
        assert!(words[13..].iter().all(|&w| w == 0xFFFF_FFFF));
        // the syscall words agree with the template's SVC list
        let svcs = (1..=62)
            .chain(71..=88)
            .chain(96..=109)
            .chain(112..=115)
            .chain(117..=125);
        let mut masks = [0u32; 8];
        for n in svcs {
            masks[n / 24] |= 1 << (n % 24);
        }
        let encoded: Vec<u32> = masks
            .iter()
            .enumerate()
            .filter(|(_, m)| **m != 0)
            .map(|(i, m)| 0xF000_0000 | (i as u32) << 24 | m)
            .collect();
        assert_eq!(encoded, KERNEL_CAPS[..6]);
    }

    #[test]
    fn access_descriptor_is_the_subset_form() {
        let bytes = built(true);
        assert!(bytes[0x400..0x500].iter().all(|&b| b == 0xFF));
        assert!(bytes[0x500..0x600].iter().all(|&b| b == 0));
        let mut expected = bytes[0x200..0x400].to_vec();
        expected[0x0E] = 0x05;
        expected[0x0F] = 0x18;
        assert_eq!(bytes[0x600..0x800], expected[..]);
    }
}
