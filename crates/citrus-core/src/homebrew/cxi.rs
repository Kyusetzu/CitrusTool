//! Assembling a homebrew CXI: header, ExHeader with access descriptor, logo, ExeFS and RomFS, laid
//! out as makerom lays them out (`ncch.c`), unencrypted.

use std::path::PathBuf;

use sha2::{Digest, Sha256};

use super::exheader::{ExHeaderSpec, build_exheader};
use crate::build::BuildError;
use crate::build::modified::{build_romfs_region, hash_range, romfs_tree};
use crate::formats::elf::ElfCode;
use crate::formats::exefs::{EXEFS_HEADER_LEN, ExeFsHeader};
use crate::formats::ncch::{NcchHashes, NcchLayout, NcchRegion, patch_ncch_header};
use crate::io::{Composite, LazyFile, ReadAt, Segment};
use crate::output::Cancel;

/// makerom's "Homebrew" logo (`Project_CTR/makerom/src/ncch_logo.h`, `Homebrew_LZ`, MIT; see
/// `README.md` beside it).
pub const HOMEBREW_LOGO: &[u8] = include_bytes!("homebrew_logo.bin");

const UNIT: u64 = 0x200;
const ROMFS_ALIGN: u64 = 0x1000;
const EXHEADER_OFFSET: u64 = 0x200;
/// ExHeader (0x400) and access descriptor (0x400).
const EXHEADER_AND_ACCESS_LEN: u64 = 0x800;
const DEFAULT_MAKER_CODE: &[u8; 2] = b"00";
const CXI_FORMAT_VERSION: u16 = 2;
/// flags[7]: NoCrypto and FixedKey (makerom without crypto), NoMountRomFs without a RomFS.
const FLAGS_NO_CRYPTO: u8 = 0x05;
const FLAG_NO_MOUNT_ROMFS: u8 = 0x02;

/// The logo region of a homebrew CXI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Logo {
    Homebrew,
    None,
    Custom(Vec<u8>),
}

/// Everything a homebrew CXI is made from. The caller has checked the values (see `citrustool
/// new`).
#[derive(Debug, Clone)]
pub struct CxiInput {
    pub code: ElfCode,
    pub program_id: u64,
    /// At most 8 ASCII bytes (ExHeader name).
    pub name: String,
    /// At most 16 ASCII bytes.
    pub product_code: String,
    pub stack_size: u32,
    pub icon: Option<Vec<u8>>,
    pub banner: Option<Vec<u8>>,
    pub logo: Logo,
    /// A folder whose tree becomes the RomFS.
    pub romfs: Option<PathBuf>,
}

/// The whole unencrypted CXI of `input`: header (signature 0xFF), ExHeader and access descriptor
/// at 0x200, logo at 0xA00, then ExeFS (`.code`, `banner`, `icon`) and the RomFS on 0x1000, as
/// makerom lays them out.
pub fn build_cxi(input: &CxiInput, cancel: &Cancel) -> Result<Composite, BuildError> {
    let has_romfs = input.romfs.is_some();
    let exheader = build_exheader(&ExHeaderSpec {
        name: &input.name,
        program_id: input.program_id,
        code: &input.code,
        stack_size: input.stack_size,
        has_romfs,
    });
    let mut hashes = NcchHashes {
        exheader: Some(Sha256::digest(&exheader[..0x400]).into()),
        ..NcchHashes::default()
    };

    let logo = match &input.logo {
        Logo::Homebrew => Some(HOMEBREW_LOGO.to_vec()),
        Logo::None => None,
        Logo::Custom(bytes) => Some(bytes.clone()),
    }
    .map(|mut logo| {
        logo.resize(logo.len().next_multiple_of(UNIT as usize), 0);
        logo
    });
    hashes.logo = logo.as_ref().map(|logo| Sha256::digest(logo).into());

    let mut files: Vec<(&str, &[u8])> = vec![(".code", &input.code.code)];
    if let Some(banner) = &input.banner {
        files.push(("banner", banner));
    }
    if let Some(icon) = &input.icon {
        files.push(("icon", icon));
    }
    let mut sizes = Vec::new();
    for (name, data) in &files {
        let size = u32::try_from(data.len())
            .map_err(|_| BuildError::Invalid(format!("{name} is too large for the ExeFS")))?;
        sizes.push((name.to_string(), size));
    }
    let exefs_header = ExeFsHeader::layout(&sizes)?;
    let file_hashes: Vec<[u8; 32]> = files
        .iter()
        .map(|(_, data)| Sha256::digest(data).into())
        .collect();
    let exefs_size = exefs_header.data_end().next_multiple_of(UNIT);
    let mut exefs = vec![0u8; exefs_size as usize];
    exefs[..EXEFS_HEADER_LEN as usize].copy_from_slice(&exefs_header.to_bytes(&file_hashes));
    for (entry, (_, data)) in exefs_header.entries.iter().zip(&files) {
        let start = entry.data_range().start as usize;
        exefs[start..start + <[u8]>::len(data)].copy_from_slice(data);
    }
    hashes.exefs = Some(Sha256::digest(&exefs[..EXEFS_HEADER_LEN as usize]).into());

    let romfs = match &input.romfs {
        None => None,
        Some(dir) => {
            let (dirs, paths) = romfs_tree(dir)?;
            let mut sources: Vec<(String, Box<dyn ReadAt + Send>)> = Vec::new();
            for path in paths {
                let source = LazyFile::open(&dir.join(&path))
                    .map_err(|source| crate::build::read_error("RomFS folder", source))?;
                sources.push((path, Box::new(source)));
            }
            let (region, hash_size) = build_romfs_region(sources, dirs, UNIT, cancel)?;
            hashes.romfs = Some(hash_range(&region, hash_size, cancel)?);
            Some((region, hash_size))
        }
    };

    let mut layout = NcchLayout {
        content_size: 0,
        plain: NcchRegion::default(),
        logo: NcchRegion::default(),
        exefs: NcchRegion::default(),
        romfs: NcchRegion::default(),
    };
    let mut end = EXHEADER_OFFSET + EXHEADER_AND_ACCESS_LEN;
    if let Some(logo) = &logo {
        layout.logo = NcchRegion {
            offset: end,
            size: logo.len() as u64,
            hash_size: 0,
        };
        end += logo.len() as u64;
    }
    layout.exefs = NcchRegion {
        offset: end,
        size: exefs_size,
        hash_size: EXEFS_HEADER_LEN,
    };
    end += exefs_size;
    if let Some((region, hash_size)) = &romfs {
        let offset = end.next_multiple_of(ROMFS_ALIGN);
        layout.romfs = NcchRegion {
            offset,
            size: region.len(),
            hash_size: *hash_size,
        };
        end = offset + region.len();
    }
    layout.content_size = end.next_multiple_of(UNIT);

    let mut header = header_template(input, has_romfs);
    patch_ncch_header(&mut header, &layout, &hashes, false)?;

    let mut image = Composite::new(layout.content_size);
    image.place(0, Segment::Bytes(header.to_vec()))?;
    image.place(EXHEADER_OFFSET, Segment::Bytes(exheader))?;
    if let Some(logo) = logo {
        image.place(layout.logo.offset, Segment::Bytes(logo))?;
    }
    image.place(layout.exefs.offset, Segment::Bytes(exefs))?;
    if let Some((region, _)) = romfs {
        image.place(layout.romfs.offset, Segment::Source(Box::new(region)))?;
    }
    Ok(image)
}

/// The NCCH header fields makerom sets for an unencrypted application CXI; offsets, sizes and
/// hashes follow from [`patch_ncch_header`].
fn header_template(input: &CxiInput, has_romfs: bool) -> [u8; 0x200] {
    let mut h = [0u8; 0x200];
    h[..0x100].fill(0xFF);
    h[0x100..0x104].copy_from_slice(b"NCCH");
    h[0x108..0x110].copy_from_slice(&input.program_id.to_le_bytes());
    h[0x110..0x112].copy_from_slice(DEFAULT_MAKER_CODE);
    h[0x112..0x114].copy_from_slice(&CXI_FORMAT_VERSION.to_le_bytes());
    h[0x118..0x120].copy_from_slice(&input.program_id.to_le_bytes());
    let code = input.product_code.as_bytes();
    h[0x150..0x150 + code.len().min(16)].copy_from_slice(&code[..code.len().min(16)]);
    h[0x180..0x184].copy_from_slice(&0x400u32.to_le_bytes());
    h[0x188 + 4] = 1; // platform CTR
    h[0x188 + 5] = if has_romfs { 3 } else { 2 }; // executable, with or without RomFS
    h[0x188 + 7] = FLAGS_NO_CRYPTO | if has_romfs { 0 } else { FLAG_NO_MOUNT_ROMFS };
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::exheader::CodeSegment;
    use crate::formats::ncch::NcchCrypto;
    use crate::io::ReadAt;
    use crate::keys::KeySet;
    use crate::reader::{CheckOutcome, NcchReader, check_ncch};

    fn elf_code() -> ElfCode {
        let mut code: Vec<u8> = (0..0x4000u32).map(|i| (i % 251) as u8).collect();
        code[0x1800..0x2000].fill(0);
        ElfCode {
            text: CodeSegment {
                address: 0x100000,
                pages: 2,
                size: 0x1800,
            },
            rodata: CodeSegment {
                address: 0x102000,
                pages: 1,
                size: 0x1000,
            },
            data: CodeSegment {
                address: 0x103000,
                pages: 1,
                size: 0x1000,
            },
            bss_size: 0x20,
            code,
        }
    }

    fn smdh() -> Vec<u8> {
        let mut icon = vec![0x1C; 0x36C0];
        icon[..4].copy_from_slice(b"SMDH");
        icon
    }

    fn input(romfs: Option<PathBuf>) -> CxiInput {
        CxiInput {
            code: elf_code(),
            program_id: 0x0004_0000_00AB_C100,
            name: "hello".into(),
            product_code: "CTR-P-CTAP".into(),
            stack_size: 0x4_0000,
            icon: Some(smdh()),
            banner: Some(vec![0xBA; 0x1234]),
            logo: Logo::Homebrew,
            romfs,
        }
    }

    fn bytes(cxi: &impl ReadAt) -> Vec<u8> {
        let mut out = vec![0; cxi.len() as usize];
        cxi.read_exact_at(0, &mut out).unwrap();
        out
    }

    fn exefs_names<S: ReadAt>(reader: &NcchReader<S>) -> Vec<String> {
        let exefs = reader.exefs().unwrap().unwrap();
        exefs
            .header()
            .entries
            .iter()
            .map(|e| e.name.clone())
            .collect()
    }

    /// `reader` extracted into `<tempdir>/p`.
    fn extracted<S: ReadAt>(reader: &NcchReader<S>) -> tempfile::TempDir {
        let out = tempfile::tempdir().unwrap();
        crate::extract::extract_ncch_file(
            reader,
            "x.cxi",
            &out.path().join("p"),
            &[],
            false,
            &Cancel::default(),
        )
        .unwrap();
        out
    }

    #[test]
    fn homebrew_cxi_reads_and_checks_good() {
        let cxi = bytes(&build_cxi(&input(None), &Cancel::default()).unwrap());
        let reader = NcchReader::open(&cxi[..], &KeySet::new()).unwrap();
        assert_eq!(reader.header().crypto(), NcchCrypto::None);
        let checks = check_ncch(&reader).unwrap();
        assert!(!checks.is_empty());
        assert!(
            checks.iter().all(|c| c.outcome == CheckOutcome::Good),
            "{checks:?}"
        );
        let exefs = reader.exefs().unwrap().unwrap();
        assert_eq!(exefs_names(&reader), [".code", "banner", "icon"]);
        let entry = exefs.header().find(".code").unwrap().clone();
        assert!(bytes(&exefs.file(&entry).unwrap()) == elf_code().code);
        assert_eq!((cxi[0x18D], cxi[0x18F]), (2, 0x07));
        let logo = reader.header().logo;
        assert_eq!(
            &cxi[logo.offset as usize..(logo.offset + logo.size) as usize],
            HOMEBREW_LOGO
        );
        assert!(cxi[..0x100].iter().all(|&b| b == 0xFF));
        assert_eq!(reader.header().program_id, 0x0004_0000_00AB_C100);
        assert_eq!(reader.header().partition_id, 0x0004_0000_00AB_C100);
        assert_eq!(reader.header().product_code, "CTR-P-CTAP");
    }

    #[test]
    fn homebrew_cxi_with_romfs_holds_the_tree() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), b"hello").unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/b.bin"), vec![7u8; 0x3000]).unwrap();
        let cxi = bytes(&build_cxi(&input(Some(dir.path().into())), &Cancel::default()).unwrap());
        let reader = NcchReader::open(&cxi[..], &KeySet::new()).unwrap();
        assert!(
            check_ncch(&reader)
                .unwrap()
                .iter()
                .all(|c| c.outcome == CheckOutcome::Good)
        );
        assert_eq!((cxi[0x18D], cxi[0x18F]), (3, 0x05));
        assert_eq!(reader.header().romfs.offset % 0x1000, 0);
        let out = extracted(&reader);
        assert_eq!(
            std::fs::read(out.path().join("p/0000/romfs/a.txt")).unwrap(),
            b"hello"
        );
        assert_eq!(
            std::fs::read(out.path().join("p/0000/romfs/sub/b.bin")).unwrap(),
            vec![7u8; 0x3000]
        );
    }

    #[test]
    fn romfs_folder_rules_apply() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".DS_Store"), b"junk").unwrap();
        let cxi = bytes(&build_cxi(&input(Some(dir.path().into())), &Cancel::default()).unwrap());
        let reader = NcchReader::open(&cxi[..], &KeySet::new()).unwrap();
        let out = extracted(&reader);
        assert_eq!(
            std::fs::read_dir(out.path().join("p/0000/romfs"))
                .unwrap()
                .count(),
            0
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc/hostname", dir.path().join("link")).unwrap();
            assert!(build_cxi(&input(Some(dir.path().into())), &Cancel::default()).is_err());
        }
    }

    #[test]
    fn logo_none_leaves_the_region_out() {
        let mut input = input(None);
        input.logo = Logo::None;
        input.icon = None;
        input.banner = None;
        let cxi = bytes(&build_cxi(&input, &Cancel::default()).unwrap());
        let reader = NcchReader::open(&cxi[..], &KeySet::new()).unwrap();
        assert_eq!(reader.header().logo.size, 0);
        assert!(
            check_ncch(&reader)
                .unwrap()
                .iter()
                .all(|c| c.outcome == CheckOutcome::Good)
        );
        assert_eq!(exefs_names(&reader), [".code"]);
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_names_are_named() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let name = std::ffi::OsStr::from_bytes(b"bad\xFFname.bin");
        // APFS (macOS) refuses names that are not UTF-8: nothing to check there
        if std::fs::write(dir.path().join(name), b"x").is_err() {
            return;
        }
        let Err(err) = build_cxi(&input(Some(dir.path().into())), &Cancel::default()) else {
            panic!("a non-UTF-8 name is refused");
        };
        let text = err.to_string();
        assert!(text.contains("UTF-8") && text.contains("bad"), "{text}");
    }
}
