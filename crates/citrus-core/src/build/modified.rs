//! Building a changed content: a new NCCH laid out around the edited files, with every hash
//! recomputed and either no NCCH crypto or the original one.

use std::io;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::decrypt::KeyMap;
use crate::formats::blz::{BlzFooter, MAX_CODE, MAX_COMPRESSED_CODE};
use crate::formats::exefs::{EXEFS_HEADER_LEN, ExeFsHeader};
use crate::formats::exheader::set_code_compressed;
use crate::formats::ivfc::{IvfcHeader, IvfcLayout, MASTER_HASH_OFFSET};
use crate::formats::ncch::{NcchHashes, NcchHeader, NcchLayout, NcchSection, patch_ncch_header};
use crate::formats::patch::apply_patch;
use crate::formats::romfs::check_entry_name;
use crate::formats::romfs_write::{RomFsInput, build_romfs_meta};
use crate::io::{Composite, ReadAt, Segment, copy_range};
use crate::keys::KeySet;
use crate::output::Cancel;
use crate::project::{ContentChanges, ContentPart, LoadedProject, RomFsChanges};

use super::{
    BuildError, level_hashes, ncch_keys, open, open_lazy, read_all, read_error, region,
    romfs_region,
};

/// RomFS regions start on an IVFC block boundary.
const ROMFS_ALIGN: u64 = 0x1000;

/// How a modified build encrypts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CryptoMode {
    /// NCCH NoCrypto flag, no CIA CBC layer: loads in emulators without keys.
    NoCrypto,
    /// The original NCCH crypto and CIA CBC layer (needs the keys).
    KeepCrypto,
}

/// A rebuilt NCCH image of `size` bytes.
pub struct ModifiedNcch {
    pub image: Box<dyn ReadAt + Send>,
    pub size: u64,
}

/// Builds the NCCH of `content` from the project's current files. `patches` (name, bytes) apply
/// to `code.bin` in the given order; they must be empty unless this content has `.code`.
pub fn build_modified_ncch(
    project: &LoadedProject,
    content: &ContentPart,
    changes: &ContentChanges,
    patches: &[(String, Vec<u8>)],
    mode: CryptoMode,
    keys: &KeySet,
    cancel: &Cancel,
) -> Result<ModifiedNcch, BuildError> {
    let root = &project.root;
    let ncch = &content.ncch;
    let original_bytes = read_all(root, &ncch.header.file, 0x200)?;
    let original = NcchHeader::parse(&original_bytes)?;
    let unit = original.media_unit();
    let crypto_keys = match mode {
        CryptoMode::NoCrypto => None,
        CryptoMode::KeepCrypto => ncch_keys(&original, ncch.stripped, keys)?,
    };
    let mut hashes = NcchHashes::default();
    let mut layout = NcchLayout::of(&original);

    // Code first: it decides whether the ExHeader's compression bit changes.
    let code = code_bytes(project, content, changes, patches)?;
    let exheader = match &ncch.exheader {
        None => None,
        Some(blob) => {
            let mut bytes = read_all(root, &blob.file, 0x800)?;
            if code.as_ref().is_some_and(|code| code.was_compressed) {
                set_code_compressed(&mut bytes, false)?;
            }
            hashes.exheader = Some(Sha256::digest(&bytes[..0x400]).into());
            Some(bytes)
        }
    };

    let mut sections: Vec<(Section, u64)> = Vec::new();
    let mut logo = None;
    if let Some(blob) = &ncch.logo {
        let source = open(root, &blob.file)?;
        if changes.logo {
            layout.logo.size = source.len().next_multiple_of(unit);
            let mut padded = Composite::new(layout.logo.size);
            padded.place(0, Segment::Source(Box::new(source)))?;
            hashes.logo = Some(hash_all(&padded, cancel)?);
            logo = Some(Segment::Source(Box::new(padded)));
        } else {
            logo = Some(Segment::Source(Box::new(source)));
        }
        sections.push((Section::Logo, original.logo.offset));
    }
    let mut plain = None;
    if let Some(blob) = &ncch.plain {
        let source = open(root, &blob.file)?;
        if changes.plain {
            layout.plain.size = source.len().next_multiple_of(unit);
        }
        plain = Some(Segment::Source(Box::new(source)));
        sections.push((Section::Plain, original.plain.offset));
    }

    let mut exefs = None;
    if let Some(part) = &ncch.exefs {
        let (plain_exefs, header) = if changes.exefs.is_empty() && code.is_none() {
            let bytes = read_all(root, &part.header.file, EXEFS_HEADER_LEN)?;
            let header = ExeFsHeader::parse(&bytes)?;
            let mut region = Composite::new(original.exefs.size);
            region.place(0, Segment::Bytes(bytes))?;
            for (entry, file) in header.entries.iter().zip(&part.files) {
                let stored = file.compressed.as_ref().unwrap_or(&file.file);
                region.place(
                    entry.data_range().start,
                    Segment::Source(Box::new(open(root, &stored.file)?)),
                )?;
            }
            (region, header)
        } else {
            let mut stored: Vec<(Segment, u32, [u8; 32])> = Vec::new();
            for file in &part.files {
                if file.name == ".code" {
                    if let Some(code) = &code {
                        let size = u32::try_from(code.bytes.len()).expect("capped by MAX_CODE");
                        let hash = Sha256::digest(&code.bytes).into();
                        stored.push((Segment::Bytes(code.bytes.clone()), size, hash));
                        continue;
                    }
                }
                let rel = file.compressed.as_ref().unwrap_or(&file.file);
                let source = open(root, &rel.file)?;
                let size = u32::try_from(source.len()).map_err(|_| {
                    BuildError::Invalid(format!("{} is too large for the ExeFS", rel.file))
                })?;
                let hash = hash_all(&source, cancel)?;
                stored.push((Segment::Source(Box::new(source)), size, hash));
            }
            let names: Vec<(String, u32)> = part
                .files
                .iter()
                .zip(&stored)
                .map(|(file, (_, size, _))| (file.name.clone(), *size))
                .collect();
            let header = ExeFsHeader::layout(&names)
                .map_err(|err| BuildError::Invalid(format!("{}/exefs: {err}", content.folder)))?;
            let file_hashes: Vec<[u8; 32]> = stored.iter().map(|(_, _, hash)| *hash).collect();
            layout.exefs.size = header.data_end().next_multiple_of(unit);
            let mut region = Composite::new(layout.exefs.size);
            region.place(0, Segment::Bytes(header.to_bytes(&file_hashes).to_vec()))?;
            for (entry, (segment, _, _)) in header.entries.iter().zip(stored) {
                region.place(entry.data_range().start, segment)?;
            }
            let hash_len = layout.exefs.hash_size.min(layout.exefs.size);
            hashes.exefs = Some(hash_range(&region, hash_len, cancel)?);
            (region, header)
        };
        exefs = Some((plain_exefs, header));
        sections.push((Section::ExeFs, original.exefs.offset));
    }

    let mut romfs = None;
    if ncch.romfs.is_some() {
        let index_position = project
            .manifest
            .content
            .iter()
            .position(|c| c.index == content.index)
            .expect("content of this project");
        let region = match &changes.romfs {
            None => {
                let index = project.romfs[index_position]
                    .as_ref()
                    .expect("loaded with the RomFS part");
                // The RomFS was unchanged at load; a master-hash mismatch now means a file
                // changed since.
                romfs_region(project, content, index, original.romfs.size, cancel).map_err(
                    |err| match err {
                        BuildError::NotIdentical => BuildError::ChangedDuringBuild {
                            path: project
                                .changed_since_load()
                                .unwrap_or_else(|| format!("{}/romfs", content.folder)),
                        },
                        err => err,
                    },
                )?
            }
            Some(tree) => {
                let (region, hash_size) = changed_romfs(project, content, tree, unit, cancel)?;
                layout.romfs.size = region.len();
                layout.romfs.hash_size = hash_size;
                hashes.romfs = Some(hash_range(&region, hash_size, cancel)?);
                region
            }
        };
        romfs = Some(region);
        sections.push((Section::RomFs, original.romfs.offset));
    }

    // Layout: original order; a section keeps its offset unless the one before now reaches it.
    sections.sort_by_key(|(_, offset)| *offset);
    let mut end = original
        .exheader_region()
        .map_or(0x200, |range| range.end)
        .next_multiple_of(unit);
    for (section, original_offset) in &sections {
        let target = match section {
            Section::Logo => &mut layout.logo,
            Section::Plain => &mut layout.plain,
            Section::ExeFs => &mut layout.exefs,
            Section::RomFs => &mut layout.romfs,
        };
        let align = if *section == Section::RomFs {
            ROMFS_ALIGN.max(unit)
        } else {
            unit
        };
        target.offset = if *original_offset >= end {
            *original_offset
        } else {
            end.next_multiple_of(align)
        };
        end = target.offset + target.size;
    }
    layout.content_size = end.next_multiple_of(unit);

    let mut header_bytes: [u8; 0x200] = original_bytes
        .as_slice()
        .try_into()
        .expect("read_all read 0x200 bytes");
    patch_ncch_header(
        &mut header_bytes,
        &layout,
        &hashes,
        mode == CryptoMode::NoCrypto,
    )?;
    let header = NcchHeader::parse(&header_bytes)?;

    let mut image = Composite::new(layout.content_size);
    image.place(0, Segment::Bytes(header_bytes.to_vec()))?;
    if let (Some(bytes), Some(range)) = (exheader, header.exheader_region()) {
        let mut plain_exheader = Composite::new(range.end - range.start);
        plain_exheader.place(0, Segment::Bytes(bytes))?;
        let map = crypto_keys
            .as_ref()
            .map(|(key0, _)| KeyMap::new(key0.clone()));
        image.place(
            range.start,
            region(plain_exheader, map, &header, NcchSection::ExHeader),
        )?;
    }
    if let Some(segment) = logo {
        image.place(layout.logo.offset, segment)?;
    }
    if let Some(segment) = plain {
        image.place(layout.plain.offset, segment)?;
    }
    if let Some((plain_exefs, exefs_header)) = exefs {
        let mut map = crypto_keys
            .as_ref()
            .map(|(key0, _)| KeyMap::new(key0.clone()));
        if let (Some(map), Some((_, key1))) = (map.as_mut(), crypto_keys.as_ref()) {
            for entry in exefs_header
                .entries
                .iter()
                .filter(|e| !e.uses_original_key())
            {
                map.insert(entry.data_range(), key1.clone())?;
            }
        }
        image.place(
            layout.exefs.offset,
            region(plain_exefs, map, &header, NcchSection::ExeFs),
        )?;
    }
    if let Some(plain_romfs) = romfs {
        let map = crypto_keys
            .as_ref()
            .map(|(_, key1)| KeyMap::new(key1.clone()));
        image.place(
            layout.romfs.offset,
            region(plain_romfs, map, &header, NcchSection::RomFs),
        )?;
    }
    Ok(ModifiedNcch {
        size: layout.content_size,
        image: Box::new(image),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Logo,
    Plain,
    ExeFs,
    RomFs,
}

/// The new `.code` when it changed or patches apply; `None` keeps the stored one.
pub(crate) struct NewCode {
    pub(crate) bytes: Vec<u8>,
    /// The original `.code` was compressed, so the ExHeader bit must be cleared.
    was_compressed: bool,
}

pub(crate) fn code_bytes(
    project: &LoadedProject,
    content: &ContentPart,
    changes: &ContentChanges,
    patches: &[(String, Vec<u8>)],
) -> Result<Option<NewCode>, BuildError> {
    let code_part = content
        .ncch
        .exefs
        .iter()
        .flat_map(|exefs| &exefs.files)
        .find(|file| file.name == ".code");
    let Some(part) = code_part else {
        if !patches.is_empty() {
            return Err(BuildError::Invalid(format!(
                "content {:04x} has no code for the patches in patches/",
                content.index
            )));
        }
        return Ok(None);
    };
    if patches.is_empty() && !changes.exefs.iter().any(|name| name == ".code") {
        return Ok(None);
    }
    let root = &project.root;
    let expected = match &part.compressed {
        Some(lz) => {
            let lz = read_all(root, &lz.file, MAX_COMPRESSED_CODE)?;
            lz.len() as u64 + u64::from(BlzFooter::parse(&lz)?.delta)
        }
        None => u64::from(part.size),
    };
    let mut bytes = read_all(root, &part.file.file, MAX_CODE as u64)?;
    for (name, patch) in patches {
        bytes = apply_patch(name, &bytes, patch).map_err(|source| BuildError::Patch {
            name: name.clone(),
            source,
        })?;
    }
    if bytes.len() as u64 != expected {
        return Err(BuildError::CodeSize {
            expected,
            actual: bytes.len() as u64,
        });
    }
    Ok(Some(NewCode {
        bytes,
        was_compressed: part.compressed.is_some(),
    }))
}

/// A RomFS region rebuilt from the current tree, and its superblock hash size.
fn changed_romfs(
    project: &LoadedProject,
    content: &ContentPart,
    tree: &RomFsChanges,
    unit: u64,
    cancel: &Cancel,
) -> Result<(Composite, u64), BuildError> {
    let folder = format!("{}/romfs", content.folder);
    let mut files: Vec<(String, Box<dyn ReadAt + Send>)> = Vec::new();
    for path in &tree.files {
        let source = open_lazy(&project.root, &format!("{folder}/{path}"))?;
        files.push((path.clone(), Box::new(source)));
    }
    build_romfs_region(files, tree.dirs.clone(), unit, cancel).map_err(|err| match err {
        BuildError::Invalid(message) => BuildError::Invalid(format!("{folder}: {message}")),
        err => err,
    })
}

/// The IVFC-wrapped RomFS of `files` (paths '/'-separated, with their contents) and `dirs` (every
/// directory, empty ones included), and the size of its hashed start in whole `unit`s.
pub(crate) fn build_romfs_region(
    files: Vec<(String, Box<dyn ReadAt + Send>)>,
    dirs: Vec<String>,
    unit: u64,
    cancel: &Cancel,
) -> Result<(Composite, u64), BuildError> {
    let mut sources = std::collections::HashMap::new();
    let mut input = RomFsInput {
        dirs,
        files: Vec::new(),
    };
    for (path, source) in files {
        input.files.push((path.clone(), source.len()));
        sources.insert(path, source);
    }
    let meta = build_romfs_meta(&input).map_err(|err| BuildError::Invalid(err.to_string()))?;
    let level3_size = meta.data_offset + meta.data_size;
    let mut level3 = Composite::new(level3_size);
    let data_offset = meta.data_offset;
    level3.place(0, Segment::Bytes(meta.bytes))?;
    for file in meta.files.iter().filter(|f| f.size > 0) {
        let source = sources
            .remove(&file.path)
            .expect("every built file has a source");
        level3.place(data_offset + file.data_offset, Segment::Source(source))?;
    }
    let header = IvfcHeader::for_level3(level3_size);
    let ivfc_layout = IvfcLayout::compute(&header)?;
    let [l0, l1, l2] = header.levels;
    let level1 = level_hashes(&level3, l2, cancel)?;
    let level0 = level_hashes(&level1[..], l1, cancel)?;
    let master = level_hashes(&level0[..], l0, cancel)?;
    let mut head = header.to_bytes();
    head.extend_from_slice(&master);
    let hash_size = (MASTER_HASH_OFFSET + master.len() as u64).next_multiple_of(unit);
    let mut region = Composite::new(ivfc_layout.end.next_multiple_of(unit));
    region.place(0, Segment::Bytes(head))?;
    region.place(ivfc_layout.data_offset, Segment::Source(Box::new(level3)))?;
    region.place(ivfc_layout.level0_offset, Segment::Bytes(level0))?;
    region.place(ivfc_layout.level1_offset, Segment::Bytes(level1))?;
    Ok((region, hash_size))
}

/// The directories and files below `dir` for a RomFS, both sorted, by the rules of a project's
/// RomFS folder: OS and editor files are left out, a symlink or anything but a regular file or
/// folder is refused, and every name must be valid in a RomFS.
pub(crate) fn romfs_tree(dir: &Path) -> Result<(Vec<String>, Vec<String>), BuildError> {
    let (files, dirs) = crate::project::listing(dir)?;
    let mut kept = Vec::new();
    for file in files {
        if crate::project::is_os_or_editor_file(&file) {
            continue;
        }
        let path = dir.join(&file);
        let is_file = std::fs::symlink_metadata(&path)
            .map_err(|source| read_error("RomFS folder", source))?
            .is_file();
        if !is_file {
            return Err(BuildError::Invalid(format!(
                "{} is not a regular file",
                path.display()
            )));
        }
        kept.push(file);
    }
    for name in kept.iter().chain(&dirs).flat_map(|path| path.split('/')) {
        check_entry_name(name)
            .map_err(|err| BuildError::Invalid(format!("{}: {err}", dir.display())))?;
    }
    Ok((dirs.into_iter().collect(), kept))
}

pub(crate) fn hash_range<S: ReadAt + ?Sized>(
    source: &S,
    len: u64,
    cancel: &Cancel,
) -> Result<[u8; 32], BuildError> {
    copy_range(source, 0, len, &mut io::sink(), cancel).map_err(|err| {
        if cancel.is_cancelled() {
            BuildError::Cancelled
        } else {
            BuildError::Read(crate::error::ReadError::Io {
                what: "project file",
                source: err,
            })
        }
    })
}

fn hash_all<S: ReadAt + ?Sized>(source: &S, cancel: &Cancel) -> Result<[u8; 32], BuildError> {
    hash_range(source, source.len(), cancel)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::extract::extract_cia;
    use crate::formats::exheader::ExHeader;
    use crate::formats::romfs::{RomFsHeader, RomFsTree};
    use crate::reader::ivfc::verify_ivfc;
    use crate::reader::{CheckOutcome, CiaReader, NcchReader, check_ncch};
    use crate::test_support::cia::{CiaSpec, build_cia};
    use crate::test_support::ncch::dummy_keys;

    fn extracted(compressed: bool) -> (tempfile::TempDir, PathBuf) {
        let keys = dummy_keys();
        let cia = build_cia(&CiaSpec::sample_with_romfs(&keys, compressed), &keys);
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        extract_cia(
            &CiaReader::open(&cia[..]).unwrap(),
            &keys,
            "sample.cia",
            &root,
            &[],
            false,
            &Cancel::default(),
        )
        .unwrap();
        (dir, root)
    }

    /// Builds content 0 of the project at `root` and returns the image bytes.
    fn build(
        root: &Path,
        patches: &[(String, Vec<u8>)],
        mode: CryptoMode,
        keys: &KeySet,
    ) -> Result<Vec<u8>, BuildError> {
        let project = LoadedProject::load(root, &Cancel::default()).unwrap();
        let built = build_modified_ncch(
            &project,
            &project.manifest.content[0],
            &project.changes[0],
            patches,
            mode,
            keys,
            &Cancel::default(),
        )?;
        let mut bytes = vec![0u8; built.size as usize];
        built.image.read_exact_at(0, &mut bytes).unwrap();
        Ok(bytes)
    }

    fn assert_all_good(image: &[u8], keys: &KeySet) {
        let ncch = NcchReader::open(image, keys).unwrap();
        for check in check_ncch(&ncch).unwrap() {
            assert_eq!(check.outcome, CheckOutcome::Good, "{}", check.region);
        }
    }

    fn romfs_files(image: &[u8]) -> BTreeMap<String, Vec<u8>> {
        let ncch = NcchReader::open(image, &KeySet::new()).unwrap();
        let romfs = ncch.romfs().unwrap().unwrap();
        let ivfc = verify_ivfc(&romfs, &Cancel::default()).unwrap();
        let data = ivfc.data();
        let mut head = vec![0u8; 0x28];
        data.read_exact_at(0, &mut head).unwrap();
        let data_offset = u64::from(RomFsHeader::parse(&head).unwrap().data_offset);
        let mut meta = vec![0u8; data_offset as usize];
        data.read_exact_at(0, &mut meta).unwrap();
        RomFsTree::parse(&meta)
            .unwrap()
            .files
            .iter()
            .map(|file| {
                let mut bytes = vec![0u8; file.size as usize];
                data.read_exact_at(data_offset + file.data_offset, &mut bytes)
                    .unwrap();
                (file.path.join("/"), bytes)
            })
            .collect()
    }

    fn exefs_file(image: &[u8], name: &str) -> Vec<u8> {
        let ncch = NcchReader::open(image, &KeySet::new()).unwrap();
        let exefs = ncch.exefs().unwrap().unwrap();
        let entry = exefs.header().find(name).unwrap().clone();
        exefs.read_range(entry.data_range(), 0x100_0000).unwrap()
    }

    fn ips(offset: u32, data: &[u8]) -> Vec<u8> {
        let mut patch = b"PATCH".to_vec();
        patch.extend_from_slice(&offset.to_be_bytes()[1..]);
        patch.extend_from_slice(&(data.len() as u16).to_be_bytes());
        patch.extend_from_slice(data);
        patch.extend_from_slice(b"EOF");
        patch
    }

    #[test]
    fn edited_romfs_file_reads_back() {
        let (_dir, root) = extracted(false);
        std::fs::write(root.join("0000/romfs/a.txt"), b"a longer greeting").unwrap();
        let image = build(&root, &[], CryptoMode::NoCrypto, &KeySet::new()).unwrap();
        assert_all_good(&image, &KeySet::new());
        assert_eq!(romfs_files(&image)["a.txt"], b"a longer greeting");
    }

    #[test]
    fn added_and_removed_romfs_files_read_back() {
        let (_dir, root) = extracted(false);
        std::fs::remove_file(root.join("0000/romfs/a.txt")).unwrap();
        std::fs::create_dir_all(root.join("0000/romfs/new")).unwrap();
        std::fs::write(root.join("0000/romfs/new/n.bin"), vec![7u8; 0x2345]).unwrap();
        let image = build(&root, &[], CryptoMode::NoCrypto, &KeySet::new()).unwrap();
        assert_all_good(&image, &KeySet::new());
        let files = romfs_files(&image);
        assert!(!files.contains_key("a.txt"));
        assert_eq!(files["new/n.bin"], vec![7u8; 0x2345]);
        assert_eq!(files["Z.bin"], vec![0x5A; 0x21]);
    }

    #[test]
    fn patched_code_is_uncompressed_and_flagged() {
        let (_dir, root) = extracted(true);
        let code = std::fs::read(root.join("0000/exefs/code.bin")).unwrap();
        let patches = [("fix.ips".to_string(), ips(0x10, &[0xEE]))];
        let image = build(&root, &patches, CryptoMode::NoCrypto, &KeySet::new()).unwrap();
        assert_all_good(&image, &KeySet::new());
        let mut expected = code.clone();
        expected[0x10] = 0xEE;
        assert_eq!(exefs_file(&image, ".code"), expected);
        let ncch = NcchReader::open(&image[..], &KeySet::new()).unwrap();
        let exheader = ExHeader::parse(&ncch.exheader().unwrap().unwrap()).unwrap();
        assert!(!exheader.is_code_compressed());
    }

    #[test]
    fn unchanged_code_keeps_code_lz() {
        let (_dir, root) = extracted(true);
        std::fs::write(root.join("0000/exefs/icon.bin"), vec![0x77; 0x36C0]).unwrap();
        let image = build(&root, &[], CryptoMode::NoCrypto, &KeySet::new()).unwrap();
        assert_all_good(&image, &KeySet::new());
        let lz = std::fs::read(root.join(".citrus/0000/code.lz")).unwrap();
        assert_eq!(exefs_file(&image, ".code"), lz);
        assert_eq!(exefs_file(&image, "icon"), vec![0x77; 0x36C0]);
        let ncch = NcchReader::open(&image[..], &KeySet::new()).unwrap();
        let exheader = ExHeader::parse(&ncch.exheader().unwrap().unwrap()).unwrap();
        assert!(exheader.is_code_compressed());
    }

    #[test]
    fn growing_code_is_refused() {
        let (_dir, root) = extracted(false);
        let path = root.join("0000/exefs/code.bin");
        let mut code = std::fs::read(&path).unwrap();
        code.push(0);
        std::fs::write(&path, code).unwrap();
        assert!(matches!(
            build(&root, &[], CryptoMode::NoCrypto, &KeySet::new()),
            Err(BuildError::CodeSize { .. })
        ));
    }

    #[test]
    fn bad_patch_is_named() {
        let (_dir, root) = extracted(false);
        let patches = [("broken.ips".to_string(), b"NOPE".to_vec())];
        assert!(matches!(
            build(&root, &patches, CryptoMode::NoCrypto, &KeySet::new()),
            Err(BuildError::Patch { ref name, .. }) if name == "broken.ips"
        ));
    }

    #[test]
    fn exefs_growth_moves_romfs() {
        let (_dir, root) = extracted(false);
        let project = LoadedProject::load(&root, &Cancel::default()).unwrap();
        let header =
            std::fs::read(root.join(&project.manifest.content[0].ncch.header.file)).unwrap();
        let before = crate::formats::ncch::NcchHeader::parse(&header).unwrap();
        std::fs::write(
            root.join("0000/exefs/icon.bin"),
            vec![0x77; 0x36C0 + 0x10000],
        )
        .unwrap();
        let image = build(&root, &[], CryptoMode::NoCrypto, &KeySet::new()).unwrap();
        assert_all_good(&image, &KeySet::new());
        let after = crate::formats::ncch::NcchHeader::parse(&image).unwrap();
        assert!(after.romfs.offset >= after.exefs.offset + after.exefs.size);
        assert!(after.romfs.offset > before.romfs.offset);
        assert_eq!(after.romfs.offset % 0x1000, 0);
        assert_eq!(after.content_size, image.len() as u64);
    }

    #[test]
    fn keep_crypto_needs_and_uses_the_keys() {
        let (_dir, root) = extracted(false);
        std::fs::write(root.join("0000/romfs/a.txt"), b"secret greeting").unwrap();
        let image = build(&root, &[], CryptoMode::KeepCrypto, &dummy_keys()).unwrap();
        assert_all_good(&image, &dummy_keys());
        let ncch = NcchReader::open(&image[..], &dummy_keys()).unwrap();
        assert_ne!(
            ncch.header().crypto(),
            crate::formats::ncch::NcchCrypto::None
        );
        assert!(matches!(
            build(&root, &[], CryptoMode::KeepCrypto, &KeySet::new()),
            Err(BuildError::Read(
                crate::error::ReadError::MissingKeys { .. }
            ))
        ));
    }
}
