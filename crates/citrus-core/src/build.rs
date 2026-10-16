//! `build`: an unchanged project back into its CIA, bit for bit.

use std::io;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::decrypt::{CtrReader, KeyMap};
use crate::error::ReadError;
use crate::formats::FormatError;
use crate::formats::exefs::ExeFsHeader;
use crate::formats::ivfc::{IvfcHeader, IvfcLayout, IvfcLevel, MASTER_HASH_OFFSET};
use crate::formats::ncch::{NcchCrypto, NcchHeader, NcchSection, secure_key_x_slot};
use crate::formats::romfs::RomFsHeader;
use crate::io::{CHUNK_LEN, Composite, FileSource, ReadAt, Segment};
use crate::keys::{AesKey, KeyKind, KeyName, KeySet, scramble};
use crate::output::{Cancel, OutputError};
use crate::project::{ContentPart, LoadedProject, RomFsIndex};

/// Why `build` stopped. Nothing was written when it returns one.
#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    #[error(transparent)]
    Read(#[from] ReadError),
    #[error(transparent)]
    Output(#[from] OutputError),
    #[error("citrus.toml cannot be read: {0}")]
    Manifest(String),
    #[error("{path} was changed; building changed projects comes in M4")]
    Modified { path: String },
    #[error("the rebuilt CIA differs from the source; this is a bug, please report it")]
    NotIdentical,
    #[error("cancelled")]
    Cancelled,
}

impl From<FormatError> for BuildError {
    fn from(err: FormatError) -> BuildError {
        BuildError::Read(err.into())
    }
}

fn read_error(what: &'static str, source: io::Error) -> BuildError {
    BuildError::Read(ReadError::Io { what, source })
}

/// The project file `rel` (already hash-checked by [`LoadedProject::load`]) as a source.
fn open(root: &Path, rel: &str) -> Result<FileSource, BuildError> {
    FileSource::open(&root.join(rel)).map_err(|source| read_error("project file", source))
}

fn read_all(root: &Path, rel: &str) -> Result<Vec<u8>, BuildError> {
    std::fs::read(root.join(rel)).map_err(|source| read_error("project file", source))
}

fn key_x(slot: u8) -> KeyName {
    KeyName::Slot {
        slot,
        kind: KeyKind::X,
    }
}

/// The two NCCH keys, or `None` when the NCCH is stored without NCCH encryption.
fn ncch_keys(
    header: &NcchHeader,
    stripped: bool,
    keys: &KeySet,
) -> Result<Option<(AesKey, AesKey)>, BuildError> {
    let crypto = header.crypto();
    if crypto == NcchCrypto::None || stripped {
        return Ok(None);
    }
    crypto.required_keys()?;
    let NcchCrypto::Secure { method, .. } = crypto else {
        return Ok(None);
    };
    let slot = secure_key_x_slot(method).expect("required_keys checked the method");
    let missing: Vec<KeyName> = [key_x(0x2C), key_x(slot)]
        .into_iter()
        .filter(|name| !keys.contains(*name))
        .collect();
    if !missing.is_empty() {
        let mut missing = missing;
        missing.dedup();
        return Err(ReadError::MissingKeys { keys: missing }.into());
    }
    let normal = |slot| scramble(keys.get(key_x(slot)).expect("checked above"), &header.key_y);
    Ok(Some((normal(0x2C), normal(slot))))
}

/// A region of the NCCH, CTR-encrypted with `keys` when given.
fn region(
    plain: Composite,
    keys: Option<KeyMap>,
    header: &NcchHeader,
    section: NcchSection,
) -> Segment {
    match keys {
        None => Segment::Source(Box::new(plain)),
        Some(keys) => Segment::Source(Box::new(CtrReader::new(
            plain,
            keys,
            header.counter(section),
        ))),
    }
}

/// Level 3 of a RomFS: the metadata blob and every indexed file at its data offset.
fn romfs_level3(
    root: &Path,
    folder: &str,
    meta: &str,
    index: &RomFsIndex,
    size: u64,
) -> Result<Composite, BuildError> {
    let meta_bytes = read_all(root, meta)?;
    let data_offset = u64::from(RomFsHeader::parse(&meta_bytes)?.data_offset);
    let mut level3 = Composite::new(size);
    level3.place(0, Segment::Bytes(meta_bytes))?;
    for file in &index.files {
        let start = data_offset
            .checked_add(file.data_offset)
            .ok_or(FormatError::OutOfBounds { what: "RomFS file" })?;
        let source = open(root, &format!("{folder}/romfs/{}", file.path))?;
        level3.place(start, Segment::Source(Box::new(source)))?;
    }
    Ok(level3)
}

/// SHA-256 of every zero-padded block of `level`.
fn level_hashes<S: ReadAt + ?Sized>(
    level: &S,
    info: IvfcLevel,
    cancel: &Cancel,
) -> Result<Vec<u8>, BuildError> {
    let block = info.block_size() as usize;
    let per_chunk = (CHUNK_LEN / block).max(1);
    let mut buf = vec![0u8; per_chunk * block];
    let mut hashes = Vec::with_capacity(info.blocks() as usize * 32);
    let mut at = 0u64;
    while at < info.size {
        if cancel.is_cancelled() {
            return Err(BuildError::Cancelled);
        }
        let n = (info.size - at).min(buf.len() as u64) as usize;
        let padded = n.next_multiple_of(block);
        buf[n..padded].fill(0);
        level
            .read_exact_at(at, &mut buf[..n])
            .map_err(|source| read_error("RomFS", source))?;
        for chunk in buf[..padded].chunks_exact(block) {
            hashes.extend_from_slice(&Sha256::digest(chunk));
        }
        at += n as u64;
    }
    Ok(hashes)
}

/// The RomFS region: IVFC header and master hash from the blob, level 3 from the project,
/// levels 0 and 1 recomputed. The recomputed master hash must equal the blob's.
fn romfs_region(
    project: &LoadedProject,
    content: &ContentPart,
    index: &RomFsIndex,
    size: u64,
    cancel: &Cancel,
) -> Result<Composite, BuildError> {
    let part = content
        .ncch
        .romfs
        .as_ref()
        .expect("the caller checked the RomFS");
    let ivfc = read_all(&project.root, &part.ivfc.file)?;
    let header = IvfcHeader::parse(&ivfc)?;
    let layout = IvfcLayout::compute(&header)?;
    let [l0, l1, l2] = header.levels;
    let level3 = romfs_level3(
        &project.root,
        &content.folder,
        &part.meta.file,
        index,
        l2.size,
    )?;
    let level1 = level_hashes(&level3, l2, cancel)?;
    let level0 = level_hashes(&level1[..], l1, cancel)?;
    let master = level_hashes(&level0[..], l0, cancel)?;
    let stored = ivfc.get(MASTER_HASH_OFFSET as usize..).unwrap_or_default();
    if level1.len() as u64 != l1.size
        || level0.len() as u64 != l0.size
        || stored != master.as_slice()
    {
        return Err(BuildError::NotIdentical);
    }
    let mut region = Composite::new(size);
    region.place(0, Segment::Bytes(ivfc))?;
    region.place(layout.data_offset, Segment::Source(Box::new(level3)))?;
    region.place(layout.level0_offset, Segment::Bytes(level0))?;
    region.place(layout.level1_offset, Segment::Bytes(level1))?;
    Ok(region)
}

/// The NCCH of `content` as it is stored inside the CIA content: recomposed from the project's
/// blobs and files and NCCH-encrypted like the original. The CIA's CBC layer is not applied.
pub fn build_ncch_image(
    project: &LoadedProject,
    content: &ContentPart,
    keys: &KeySet,
    cancel: &Cancel,
) -> Result<Box<dyn ReadAt + Send>, BuildError> {
    let root = &project.root;
    let ncch = &content.ncch;
    let header_bytes = read_all(root, &ncch.header.file)?;
    let header = NcchHeader::parse(&header_bytes)?;
    let crypto_keys = ncch_keys(&header, ncch.stripped, keys)?;
    let mut image = Composite::new(content.size);
    image.place(0, Segment::Bytes(header_bytes))?;

    if let (Some(blob), Some(range)) = (&ncch.exheader, header.exheader_region()) {
        let mut plain = Composite::new(range.end - range.start);
        plain.place(0, Segment::Bytes(read_all(root, &blob.file)?))?;
        let map = crypto_keys
            .as_ref()
            .map(|(key0, _)| KeyMap::new(key0.clone()));
        image.place(
            range.start,
            region(plain, map, &header, NcchSection::ExHeader),
        )?;
    }
    for (blob, at) in [
        (&ncch.logo, header.logo.offset),
        (&ncch.plain, header.plain.offset),
    ] {
        if let Some(blob) = blob {
            image.place(at, Segment::Source(Box::new(open(root, &blob.file)?)))?;
        }
    }
    if let Some(exefs) = &ncch.exefs {
        let exefs_header_bytes = read_all(root, &exefs.header.file)?;
        let exefs_header = ExeFsHeader::parse(&exefs_header_bytes)?;
        let mut plain = Composite::new(header.exefs.size);
        plain.place(0, Segment::Bytes(exefs_header_bytes))?;
        let mut map = crypto_keys
            .as_ref()
            .map(|(key0, _)| KeyMap::new(key0.clone()));
        for (entry, file) in exefs_header.entries.iter().zip(&exefs.files) {
            let rel = file.compressed.as_ref().unwrap_or(&file.file);
            plain.place(
                entry.data_range().start,
                Segment::Source(Box::new(open(root, &rel.file)?)),
            )?;
            if let (Some(map), Some((_, key1))) = (map.as_mut(), crypto_keys.as_ref()) {
                if !entry.uses_original_key() {
                    map.insert(entry.data_range(), key1.clone())?;
                }
            }
        }
        image.place(
            header.exefs.offset,
            region(plain, map, &header, NcchSection::ExeFs),
        )?;
    }
    if let (Some(_), Some(Some(index))) = (
        &ncch.romfs,
        project
            .manifest
            .content
            .iter()
            .position(|c| c.index == content.index)
            .map(|i| &project.romfs[i]),
    ) {
        let plain = romfs_region(project, content, index, header.romfs.size, cancel)?;
        let map = crypto_keys
            .as_ref()
            .map(|(_, key1)| KeyMap::new(key1.clone()));
        image.place(
            header.romfs.offset,
            region(plain, map, &header, NcchSection::RomFs),
        )?;
    }
    Ok(Box::new(image))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::extract_cia;
    use crate::io::{ReadAt, sha256_range};
    use crate::output::Cancel;
    use crate::project::LoadedProject;
    use crate::reader::CiaReader;
    use crate::test_support::cia::{CiaSpec, build_cia};
    use crate::test_support::ncch::dummy_keys;
    use std::path::PathBuf;

    fn extracted(spec: CiaSpec) -> (tempfile::TempDir, Vec<u8>, PathBuf) {
        let keys = dummy_keys();
        let cia = build_cia(&spec, &keys);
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
        (dir, cia, root)
    }

    /// Checks every content's rebuilt NCCH against the CIA's content without its CBC layer.
    fn assert_ncch_images_match(cia: &[u8], root: &std::path::Path) {
        let keys = dummy_keys();
        let reader = CiaReader::open(cia).unwrap();
        let project = LoadedProject::load(root, &Cancel::default()).unwrap();
        for (content, part) in reader.contents().iter().zip(&project.manifest.content) {
            let original = reader.content_reader(content, &keys).unwrap();
            let rebuilt = build_ncch_image(&project, part, &keys, &Cancel::default()).unwrap();
            assert_eq!(rebuilt.len(), original.len());
            assert!(
                sha256_range(&*rebuilt, 0, rebuilt.len(), "rebuilt").unwrap()
                    == sha256_range(&original, 0, original.len(), "original").unwrap(),
                "content {:04x} differs",
                content.chunk.index
            );
        }
    }

    #[test]
    fn seven_x_ncch_rebuilds_bit_identically() {
        let (_dir, cia, root) = extracted(CiaSpec::sample_with_romfs(&dummy_keys(), false));
        assert_ncch_images_match(&cia, &root);
    }

    #[test]
    fn compressed_code_is_rebuilt_from_code_lz() {
        let (_dir, cia, root) = extracted(CiaSpec::sample_with_romfs(&dummy_keys(), true));
        assert_ncch_images_match(&cia, &root);
    }

    #[test]
    fn changed_master_hash_is_not_identical() {
        let (_dir, _cia, root) = extracted(CiaSpec::sample_with_romfs(&dummy_keys(), false));
        let project = LoadedProject::load(&root, &Cancel::default()).unwrap();
        let ivfc = root.join(".citrus/0000/ivfc.bin");
        let mut bytes = std::fs::read(&ivfc).unwrap();
        bytes[0x60] ^= 1;
        std::fs::write(&ivfc, bytes).unwrap();
        let result = build_ncch_image(
            &project,
            &project.manifest.content[0],
            &dummy_keys(),
            &Cancel::default(),
        );
        assert!(
            matches!(result, Err(BuildError::NotIdentical)),
            "{:?}",
            result.err()
        );
    }
}
