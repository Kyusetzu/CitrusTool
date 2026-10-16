//! `build`: an unchanged project back into its CIA, bit for bit.

use std::io;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::crypto::CbcEncryptWriter;
use crate::decrypt::{CtrReader, KeyMap};
use crate::error::ReadError;
use crate::formats::FormatError;
use crate::formats::cia::{CiaHeader, CiaLayout, place_contents};
use crate::formats::exefs::ExeFsHeader;
use crate::formats::ivfc::{IvfcHeader, IvfcLayout, IvfcLevel, MASTER_HASH_OFFSET};
use crate::formats::ncch::{NcchCrypto, NcchHeader, NcchSection, secure_key_x_slot};
use crate::formats::romfs::RomFsHeader;
use crate::formats::ticket::Ticket;
use crate::formats::tmd::Tmd;
use crate::io::{CHUNK_LEN, Composite, FileSource, ReadAt, Segment};
use crate::keys::{AesKey, KeyKind, KeyName, KeySet, scramble};
use crate::output::{Cancel, OutputError};
use crate::output::{WriteOptions, write_file_atomic};
use crate::project::{ContentPart, LoadedProject, RomFsIndex};
use crate::reader::cia::decrypt_title_key;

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
    #[error(
        "{what} does not match the source; check {} or the project is damaged",
        crate::error::names(keys)
    )]
    WrongKeys { what: String, keys: Vec<KeyName> },
    #[error("{path} is a symbolic link; a project may hold only regular files")]
    Symlink { path: String },
    #[error("cannot read {path}: {source}")]
    Unreadable { path: String, source: io::Error },
    #[error("{} lies inside the project; write the CIA somewhere else", .target.display())]
    TargetInsideProject { target: std::path::PathBuf },
    #[error("cancelled")]
    Cancelled,
}

/// Whether `target` (which may not exist yet) lies inside the folder `root`.
fn is_inside(root: &Path, target: &Path) -> bool {
    let Ok(root) = std::fs::canonicalize(root) else {
        return false;
    };
    let Ok(absolute) = std::path::absolute(target) else {
        return false;
    };
    // Canonicalize the deepest existing ancestor and append the rest.
    let mut probe = absolute.as_path();
    let mut rest = Vec::new();
    loop {
        if let Ok(canonical) = std::fs::canonicalize(probe) {
            let full = rest
                .iter()
                .rev()
                .fold(canonical, |path, name| path.join(name));
            return full.starts_with(&root);
        }
        match (probe.parent(), probe.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_owned());
                probe = parent;
            }
            _ => return false,
        }
    }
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

/// Reads the project file `rel` whole; more than `cap` bytes is refused before reading.
fn read_all(root: &Path, rel: &str, cap: u64) -> Result<Vec<u8>, BuildError> {
    let source = open(root, rel)?;
    crate::io::read_bounded(&source, 0, source.len(), cap, "project file").map_err(BuildError::Read)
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
    let meta_bytes = read_all(root, meta, crate::formats::romfs::MAX_ROMFS_META)?;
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
    let ivfc = read_all(
        &project.root,
        &part.ivfc.file,
        MASTER_HASH_OFFSET + crate::reader::ivfc::MAX_HASH_LEVEL,
    )?;
    let header = IvfcHeader::parse(&ivfc)?;
    let layout = IvfcLayout::compute(&header)?;
    if layout.end > size {
        return Err(FormatError::OutOfBounds {
            what: "IVFC levels",
        }
        .into());
    }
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
    let header_bytes = read_all(root, &ncch.header.file, 0x200)?;
    let header = NcchHeader::parse(&header_bytes)?;
    if header.content_size > content.size {
        return Err(BuildError::Manifest(format!(
            "content {:04x}: the NCCH is larger than the content",
            content.index
        )));
    }
    let crypto_keys = ncch_keys(&header, ncch.stripped, keys)?;
    let mut image = Composite::new(content.size);
    image.place(0, Segment::Bytes(header_bytes))?;

    if let (Some(blob), Some(range)) = (&ncch.exheader, header.exheader_region()) {
        let mut plain = Composite::new(range.end - range.start);
        plain.place(0, Segment::Bytes(read_all(root, &blob.file, 0x800)?))?;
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
        let exefs_header_bytes = read_all(root, &exefs.header.file, 0x200)?;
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

/// What `build` wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuildSummary {
    pub bytes: u64,
    /// The output equals the source (always true in M3, which builds only unchanged projects).
    pub identical: bool,
}

/// Passes writes through to `inner` while hashing them.
struct Tee<'a> {
    inner: &'a mut dyn io::Write,
    hasher: Sha256,
    written: u64,
}

impl io::Write for Tee<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Why the writer closure stopped, carried out of the `io::Result` it must return.
enum Stop {
    Cancelled,
    NotIdentical,
    WrongKeys { what: String, keys: Vec<KeyName> },
}

fn copy_all<S: ReadAt + ?Sized>(
    source: &S,
    out: &mut dyn io::Write,
    cancel: &Cancel,
    stop: &mut Option<Stop>,
) -> io::Result<[u8; 32]> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK_LEN];
    let mut at = 0u64;
    while at < source.len() {
        if cancel.is_cancelled() {
            *stop = Some(Stop::Cancelled);
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let n = (source.len() - at).min(CHUNK_LEN as u64) as usize;
        source.read_exact_at(at, &mut buf[..n])?;
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n])?;
        at += n as u64;
    }
    Ok(hasher.finalize().into())
}

/// The NCCH keys to suspect when a rebuilt content does not match its TMD hash.
fn ncch_suspects(project: &LoadedProject, part: &ContentPart) -> Vec<KeyName> {
    let Ok(bytes) = read_all(&project.root, &part.ncch.header.file, 0x200) else {
        return vec![];
    };
    match NcchHeader::parse(&bytes).map(|h| h.crypto()) {
        Ok(NcchCrypto::Secure { method, .. }) if !part.ncch.stripped => {
            let mut keys = vec![key_x(0x2C)];
            if let Some(slot) = secure_key_x_slot(method).filter(|&slot| slot != 0x2C) {
                keys.push(key_x(slot));
            }
            keys
        }
        _ => vec![],
    }
}

fn pad_to(out: &mut Tee, offset: u64) -> io::Result<()> {
    if offset < out.written {
        return Err(io::Error::other("sections overlap"));
    }
    io::copy(&mut io::repeat(0).take(offset - out.written), out).map(|_| ())
}

use std::io::{Read as _, Write as _};

/// Builds the CIA of the unchanged `project` at `target`, re-encrypted like the original. The
/// file appears only when its SHA-256 equals the source's.
pub fn build_cia(
    project: &LoadedProject,
    keys: &KeySet,
    target: &Path,
    inputs: &[&Path],
    force: bool,
    cancel: &Cancel,
) -> Result<BuildSummary, BuildError> {
    let root = &project.root;
    if let Some(path) = project.first_change() {
        return Err(BuildError::Modified { path });
    }
    if is_inside(root, target) {
        return Err(BuildError::TargetInsideProject {
            target: target.to_path_buf(),
        });
    }
    let cia = &project.manifest.cia;
    let header_bytes = read_all(root, &cia.header.file, 0x2020)?;
    let header = CiaHeader::parse(&header_bytes)?;
    let layout = CiaLayout::compute(&header)?;
    let tmd_bytes = read_all(root, &cia.tmd.file, crate::reader::cia::TMD_CAP)?;
    let tmd = Tmd::parse(&tmd_bytes)?;
    let ticket_bytes = read_all(root, &cia.ticket.file, crate::reader::cia::TICKET_CAP)?;
    let ticket = Ticket::parse(&ticket_bytes)?;
    let placed = place_contents(&header, &layout, &tmd)?;
    let common_key_index = ticket.common_key_index;

    // Sizes from the project must agree with each other before anything is written, so a crafted
    // project cannot make build write an arbitrarily large file.
    if layout.end != project.manifest.source.size {
        return Err(BuildError::Manifest(
            "the CIA layout does not match the source size".to_string(),
        ));
    }
    for content in &placed {
        let matches = project
            .manifest
            .content
            .iter()
            .any(|part| part.index == content.chunk.index && part.size == content.chunk.size);
        if !matches {
            return Err(BuildError::Manifest(format!(
                "content {:04x} does not match the TMD",
                content.chunk.index
            )));
        }
    }
    // Every content image first: missing keys or a changed RomFS fail before anything is written.
    let mut contents = Vec::new();
    let mut title_key = None;
    for content in &placed {
        let part = project
            .manifest
            .content
            .iter()
            .find(|part| part.index == content.chunk.index)
            .ok_or_else(|| {
                BuildError::Manifest(format!("content {:04x} is missing", content.chunk.index))
            })?;
        if part.stored_encrypted && title_key.is_none() {
            title_key = Some(decrypt_title_key(&ticket, keys)?);
        }
        contents.push((
            content.offset,
            part,
            build_ncch_image(project, part, keys, cancel)?,
        ));
    }
    let mut blobs = vec![
        (0u64, header_bytes),
        (layout.ticket_offset, ticket_bytes),
        (layout.tmd_offset, tmd_bytes),
    ];
    if let Some(certs) = &cia.certs {
        blobs.push((
            layout.cert_offset,
            read_all(root, &certs.file, crate::reader::cia::CERT_CHAIN_CAP)?,
        ));
    }
    let meta = match (&cia.meta, layout.meta_offset) {
        (Some(blob), Some(offset)) => Some((
            offset,
            read_all(root, &blob.file, crate::reader::cia::META_CAP)?,
        )),
        _ => None,
    };
    blobs.sort_by_key(|(offset, _)| *offset);
    let expected = project.manifest.source.sha256.clone();

    let mut stop = None;
    let mut bytes = 0;
    let result = write_file_atomic(
        target,
        inputs,
        WriteOptions {
            force,
            private: false,
        },
        |w| {
            let mut out = Tee {
                inner: w,
                hasher: Sha256::new(),
                written: 0,
            };
            for (offset, blob) in &blobs {
                pad_to(&mut out, *offset)?;
                out.write_all(blob)?;
            }
            for (offset, part, image) in &contents {
                pad_to(&mut out, *offset)?;
                let hash = if part.stored_encrypted {
                    let mut iv = [0u8; 16];
                    iv[..2].copy_from_slice(&part.index.to_be_bytes());
                    let key = title_key.as_ref().expect("derived above");
                    let mut cbc = CbcEncryptWriter::new(&mut out, key, iv);
                    let hash = copy_all(&**image, &mut cbc, cancel, &mut stop)?;
                    cbc.finish()?;
                    hash
                } else {
                    copy_all(&**image, &mut out, cancel, &mut stop)?
                };
                let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
                if hex != part.sha256 {
                    stop = Some(Stop::WrongKeys {
                        what: format!("content {:04x}", part.index),
                        keys: ncch_suspects(project, part),
                    });
                    return Err(io::Error::other(
                        "a rebuilt content differs from its TMD hash",
                    ));
                }
            }
            if let Some((offset, blob)) = &meta {
                pad_to(&mut out, *offset)?;
                out.write_all(blob)?;
            }
            pad_to(&mut out, layout.end)?;
            bytes = out.written;
            let hash: [u8; 32] = out.hasher.finalize().into();
            let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
            if hex != expected {
                // Every content matched its TMD hash, so the CBC layer is the likely culprit.
                stop = Some(
                    if contents.iter().any(|(_, part, _)| part.stored_encrypted) {
                        Stop::WrongKeys {
                            what: "CIA".to_string(),
                            keys: vec![
                                key_x(0x3D),
                                KeyName::CommonY {
                                    index: common_key_index,
                                },
                            ],
                        }
                    } else {
                        Stop::NotIdentical
                    },
                );
                return Err(io::Error::other("the rebuilt CIA differs from the source"));
            }
            Ok(())
        },
    );
    match (result, stop) {
        (Ok(()), _) => Ok(BuildSummary {
            bytes,
            identical: true,
        }),
        (Err(_), Some(Stop::Cancelled)) => Err(BuildError::Cancelled),
        (Err(_), Some(Stop::NotIdentical)) => Err(BuildError::NotIdentical),
        (Err(_), Some(Stop::WrongKeys { what, keys })) => Err(BuildError::WrongKeys { what, keys }),
        (Err(err), None) => Err(err.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::extract_cia;
    use crate::io::{ReadAt, sha256_range};
    use crate::output::Cancel;
    use crate::project::LoadedProject;
    use crate::reader::CiaReader;
    use crate::test_support::cia::{CiaSpec, build_cia as build_sample_cia};
    use crate::test_support::ncch::dummy_keys;
    use std::path::PathBuf;

    fn extracted(spec: CiaSpec) -> (tempfile::TempDir, Vec<u8>, PathBuf) {
        let keys = dummy_keys();
        let cia = build_sample_cia(&spec, &keys);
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

    fn roundtrip(spec: CiaSpec) {
        let (dir, cia, root) = extracted(spec);
        let project = LoadedProject::load(&root, &Cancel::default()).unwrap();
        let target = dir.path().join("rebuilt.cia");
        let summary = build_cia(
            &project,
            &dummy_keys(),
            &target,
            &[],
            false,
            &Cancel::default(),
        )
        .unwrap();
        assert!(summary.identical);
        assert!(
            std::fs::read(&target).unwrap() == cia,
            "rebuilt CIA differs"
        );
    }

    #[test]
    fn sample_roundtrips_bit_identically() {
        roundtrip(CiaSpec::sample_with_romfs(&dummy_keys(), false));
        roundtrip(CiaSpec::sample_with_romfs(&dummy_keys(), true));
    }

    #[test]
    fn odd_storage_rebuilds_bit_identically() {
        let keys = dummy_keys();
        let mut plain_stored = CiaSpec::sample_with_romfs(&keys, false);
        plain_stored.contents[1].encrypted = false;
        plain_stored.contents[1].tmd_encrypted_flag = Some(true);
        roundtrip(plain_stored);

        let mut stripped = CiaSpec::sample_with_romfs(&keys, false);
        let cxi = crate::test_support::ncch::NcchSpec {
            other_flags: 0x04,
            ..crate::test_support::ncch::NcchSpec::sample_cxi_with_romfs(false)
        };
        let mut data = crate::test_support::ncch::build_ncch_spec(&cxi, &keys);
        data[0x18F] = 0;
        stripped.contents[0].data = data;
        roundtrip(stripped);

        let mut tail = CiaSpec::sample_with_romfs(&keys, false);
        tail.contents[1].data.extend_from_slice(&[0; 0x200]);
        roundtrip(tail);

        let mut no_meta = CiaSpec::sample_with_romfs(&keys, false);
        no_meta.meta = None;
        roundtrip(no_meta);
    }

    #[test]
    fn missing_keys_leave_no_output() {
        let (dir, _cia, root) = extracted(CiaSpec::sample_with_romfs(&dummy_keys(), false));
        let project = LoadedProject::load(&root, &Cancel::default()).unwrap();
        let target = dir.path().join("rebuilt.cia");
        let x25 = crate::keys::KeyName::Slot {
            slot: 0x25,
            kind: crate::keys::KeyKind::X,
        };
        let keys = crate::test_support::ncch::dummy_keys_without(&[x25]);
        let result = build_cia(&project, &keys, &target, &[], false, &Cancel::default());
        assert!(
            matches!(result, Err(BuildError::Read(ReadError::MissingKeys { ref keys })) if keys == &[x25]),
            "{result:?}"
        );
        assert!(!target.exists());
    }

    #[test]
    fn wrong_keys_are_named() {
        let (dir, _cia, root) = extracted(CiaSpec::sample_with_romfs(&dummy_keys(), false));
        let project = LoadedProject::load(&root, &Cancel::default()).unwrap();
        let target = dir.path().join("rebuilt.cia");
        let x = |slot| crate::keys::KeyName::Slot {
            slot,
            kind: crate::keys::KeyKind::X,
        };
        let mut wrong_ncch = dummy_keys();
        wrong_ncch
            .insert(x(0x25), crate::keys::AesKey::from_bytes([0x99; 16]))
            .unwrap();
        let result = build_cia(
            &project,
            &wrong_ncch,
            &target,
            &[],
            false,
            &Cancel::default(),
        );
        assert!(
            matches!(result, Err(BuildError::WrongKeys { ref what, ref keys }) if what == "content 0000" && keys == &[x(0x2C), x(0x25)]),
            "{result:?}"
        );
        let common0 = crate::keys::KeyName::CommonY { index: 0 };
        let mut wrong_common = dummy_keys();
        wrong_common
            .insert(common0, crate::keys::AesKey::from_bytes([0x99; 16]))
            .unwrap();
        let result = build_cia(
            &project,
            &wrong_common,
            &target,
            &[],
            false,
            &Cancel::default(),
        );
        assert!(
            matches!(result, Err(BuildError::WrongKeys { ref what, ref keys }) if what == "CIA" && keys == &[x(0x3D), common0]),
            "{result:?}"
        );
        assert!(!target.exists());
    }

    #[test]
    fn crafted_sizes_are_refused_before_writing() {
        let (dir, _cia, root) = extracted(CiaSpec::sample_with_romfs(&dummy_keys(), false));
        let mut project = LoadedProject::load(&root, &Cancel::default()).unwrap();
        project.manifest.content[0].size = 1 << 50;
        let target = dir.path().join("rebuilt.cia");
        let result = build_cia(
            &project,
            &dummy_keys(),
            &target,
            &[],
            false,
            &Cancel::default(),
        );
        assert!(matches!(result, Err(BuildError::Manifest(_))), "{result:?}");
        let mut project = LoadedProject::load(&root, &Cancel::default()).unwrap();
        project.manifest.source.size += 1;
        let result = build_cia(
            &project,
            &dummy_keys(),
            &target,
            &[],
            false,
            &Cancel::default(),
        );
        assert!(matches!(result, Err(BuildError::Manifest(_))), "{result:?}");
        assert!(!target.exists());
    }

    #[test]
    fn target_inside_the_project_is_refused() {
        let (_dir, _cia, root) = extracted(CiaSpec::sample_with_romfs(&dummy_keys(), false));
        let project = LoadedProject::load(&root, &Cancel::default()).unwrap();
        for target in [
            root.join("rebuilt.cia"),
            root.join(".citrus/cia/header.bin"),
        ] {
            let before = std::fs::read(&target).ok();
            let result = build_cia(
                &project,
                &dummy_keys(),
                &target,
                &[],
                true,
                &Cancel::default(),
            );
            assert!(
                matches!(result, Err(BuildError::TargetInsideProject { .. })),
                "{result:?}"
            );
            assert_eq!(std::fs::read(&target).ok(), before);
        }
    }

    #[test]
    fn build_refuses_an_existing_target_without_force() {
        let (dir, _cia, root) = extracted(CiaSpec::sample_with_romfs(&dummy_keys(), false));
        let project = LoadedProject::load(&root, &Cancel::default()).unwrap();
        let target = dir.path().join("rebuilt.cia");
        std::fs::write(&target, b"old").unwrap();
        let result = build_cia(
            &project,
            &dummy_keys(),
            &target,
            &[],
            false,
            &Cancel::default(),
        );
        assert!(
            matches!(result, Err(BuildError::Output(OutputError::Exists { .. }))),
            "{result:?}"
        );
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
    }

    #[test]
    fn build_cia_refuses_changed_project() {
        let (dir, _cia, root) = extracted(CiaSpec::sample_with_romfs(&dummy_keys(), false));
        std::fs::write(root.join("0000/romfs/a.txt"), b"changed").unwrap();
        let project = LoadedProject::load(&root, &Cancel::default()).unwrap();
        let result = build_cia(
            &project,
            &dummy_keys(),
            &dir.path().join("out.cia"),
            &[],
            false,
            &Cancel::default(),
        );
        assert!(
            matches!(result, Err(BuildError::Modified { ref path }) if path == "0000/romfs/a.txt"),
            "{result:?}"
        );
        assert!(!dir.path().join("out.cia").exists());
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
