//! `build`: a project back into its CIA. Unchanged projects come back bit for bit; changed ones
//! are rebuilt by [`modified`].

mod cci;
mod convert;
pub mod modified;

pub use cci::{CciBuildOptions, build_cci_file, build_modified_cci_file};
pub use convert::{build_cci_from_cia_project, build_cia_from_project};
pub use modified::CryptoMode;

/// Contents of a CIA start at multiples of 0x40.
const CONTENT_ALIGN: u64 = 0x40;

use std::io;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::crypto::CbcEncryptWriter;
use crate::decrypt::{CtrReader, KeyMap};
use crate::error::ReadError;
use crate::formats::FormatError;
use crate::formats::cia::{
    CiaHeader, CiaLayout, SMDH_LEN, patch_cia_content_size, place_contents, set_meta_icon,
};
use crate::formats::exefs::ExeFsHeader;
use crate::formats::ivfc::{IvfcHeader, IvfcLayout, IvfcLevel, MASTER_HASH_OFFSET};
use crate::formats::ncch::{NcchCrypto, NcchHeader, NcchSection, secure_key_x_slot};
use crate::formats::romfs::RomFsHeader;
use crate::formats::ticket::Ticket;
use crate::formats::tmd::{Tmd, patch_tmd};
use crate::io::{CHUNK_LEN, Composite, FileSource, ReadAt, Segment, copy_range};
use crate::keys::{AesKey, KeyKind, KeyName, KeySet};
use crate::output::{Cancel, OutputError};
use crate::output::{WriteOptions, write_file_atomic};
use crate::project::{Container, ContentPart, LoadedProject, RomFsIndex};
use crate::reader::cia::decrypt_title_key;
use crate::reader::ncch::{NcchKeyState, ncch_key_state};

/// What [`BuildError::NothingForAMod`] says.
fn nothing_for_a_mod(not_exported: &[String]) -> String {
    if not_exported.is_empty() {
        return "the project has no changes to export as a mod".to_string();
    }
    let changes = not_exported.join(", ");
    format!("none of the project's changes can go into a mod; not exported: {changes}")
}

/// Why `build` stopped. Nothing was written when it returns one.
#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    #[error(transparent)]
    Read(#[from] ReadError),
    #[error(transparent)]
    Output(#[from] OutputError),
    #[error("citrus.toml cannot be read: {0}")]
    Manifest(String),
    /// The project holds something `build` cannot turn into a title.
    #[error("{0}")]
    Invalid(String),
    /// A mod would hold nothing. `not_exported`: what is changed, but no part of a mod.
    #[error("{}", nothing_for_a_mod(.not_exported))]
    NothingForAMod {
        title_id: u64,
        not_exported: Vec<String>,
    },
    #[error(
        "code.bin must keep its length of {expected} bytes, but is {actual} bytes after editing and patches"
    )]
    CodeSize { expected: u64, actual: u64 },
    #[error("patch {name}: {source}")]
    Patch { name: String, source: FormatError },
    #[error("{path} differs from the extracted original, so the build cannot be identical")]
    Modified { path: String },
    #[error("{path} changed during the run; nothing was written, run the command again")]
    ChangedDuringBuild { path: String },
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
    #[error("{} lies inside the project; write the output somewhere else", .target.display())]
    TargetInsideProject { target: std::path::PathBuf },
    #[error(
        "the changed partitions would overwrite the data after the last partition ({bytes} bytes); build with --drop-cci-tail to leave it out"
    )]
    TailInTheWay { bytes: u64 },
    #[error("cancelled")]
    Cancelled,
}

/// Whether `target` (which may not exist yet) lies inside the folder `root`, judged on the path
/// it really goes to ([`crate::output::resolve_target`]).
pub(crate) fn is_inside(root: &Path, target: &Path) -> bool {
    let Ok(root) = std::fs::canonicalize(root) else {
        return false;
    };
    crate::output::resolve_target(target).is_ok_and(|resolved| resolved.starts_with(&root))
}

impl From<FormatError> for BuildError {
    fn from(err: FormatError) -> BuildError {
        BuildError::Read(err.into())
    }
}

pub(crate) fn read_error(what: &'static str, source: io::Error) -> BuildError {
    BuildError::Read(ReadError::Io { what, source })
}

/// The project file `rel` (already hash-checked by [`LoadedProject::load`]) as a source.
fn open(root: &Path, rel: &str) -> Result<FileSource, BuildError> {
    FileSource::open(&root.join(rel)).map_err(|source| read_error("project file", source))
}

/// Like [`open`], but the file is opened only while it is read (see [`crate::io::LazyFile`]).
fn open_lazy(root: &Path, rel: &str) -> Result<crate::io::LazyFile, BuildError> {
    crate::io::LazyFile::open(&root.join(rel)).map_err(|source| read_error("project file", source))
}

/// Reads the project file `rel` whole; more than `cap` bytes is refused before reading.
pub(crate) fn read_all(root: &Path, rel: &str, cap: u64) -> Result<Vec<u8>, BuildError> {
    let source = open(root, rel)?;
    crate::io::read_bounded(&source, 0, source.len(), cap, "project file").map_err(BuildError::Read)
}

fn key_x(slot: u8) -> KeyName {
    KeyName::Slot {
        slot,
        kind: KeyKind::X,
    }
}

/// The two NCCH keys, or `None` when the NCCH is stored without NCCH encryption. Same rules as
/// reading: [`crate::reader::ncch::ncch_key_state`].
fn ncch_keys(
    header: &NcchHeader,
    stripped: bool,
    keys: &KeySet,
) -> Result<Option<(AesKey, AesKey)>, BuildError> {
    if header.crypto() == NcchCrypto::None || stripped {
        return Ok(None);
    }
    match ncch_key_state(header, keys) {
        NcchKeyState::Plain => Ok(None),
        NcchKeyState::Bad(err) => Err(err.into()),
        NcchKeyState::Keyed { key0, key1 } => match (key0.key, key1.key) {
            (Some(k0), Some(k1)) => Ok(Some((k0, k1))),
            (Some(_), None) if key1.wrong_seed.is_some() => Err(ReadError::WrongSeed {
                title_id: key1.wrong_seed.expect("checked"),
            }
            .into()),
            _ => {
                let mut missing = key0.missing;
                for name in key1.missing {
                    if !missing.contains(&name) {
                        missing.push(name);
                    }
                }
                Err(ReadError::MissingKeys { keys: missing }.into())
            }
        },
    }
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
        let source = open_lazy(root, &format!("{folder}/romfs/{}", file.path))?;
        level3.place(start, Segment::Source(Box::new(source)))?;
    }
    Ok(level3)
}

/// [`crate::reader::ivfc::level_hashes`] with a cancellation reported as `Cancelled`.
fn level_hashes<S: ReadAt + ?Sized>(
    level: &S,
    info: IvfcLevel,
    cancel: &Cancel,
) -> Result<Vec<u8>, BuildError> {
    crate::reader::ivfc::level_hashes(level, info, cancel).map_err(|err| {
        if cancel.is_cancelled() {
            BuildError::Cancelled
        } else {
            BuildError::Read(err)
        }
    })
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildSummary {
    pub bytes: u64,
    /// The output equals the source.
    pub identical: bool,
    /// Signatures whose signed data changed: `"TMD"`, `"content XXXX NCCH header"`,
    /// `"content XXXX access descriptor"`. Empty for identical builds.
    pub broken_signatures: Vec<String>,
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
    Changed { path: String },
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
    let cia = project.manifest.cia_part()?;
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
            broken_signatures: Vec::new(),
        }),
        (Err(_), Some(Stop::Cancelled)) => Err(BuildError::Cancelled),
        (Err(_), Some(Stop::NotIdentical)) => Err(BuildError::NotIdentical),
        (Err(_), Some(Stop::WrongKeys { what, keys })) => Err(BuildError::WrongKeys { what, keys }),
        (Err(_), Some(Stop::Changed { path })) => Err(BuildError::ChangedDuringBuild { path }),
        (Err(err), None) => Err(err.into()),
    }
}

/// Largest patch file read from `patches/`.
pub const MAX_PATCH: u64 = 0x800_0000;

/// Builds the changed `project` (or, with `NoCrypto`, an unencrypted copy of an unchanged one) at
/// `target`: every content is rebuilt by [`modified::build_modified_ncch`], the TMD gets the new
/// sizes and hashes, and the original ticket, certificates and meta section are copied over.
pub fn build_modified_cia(
    project: &LoadedProject,
    mode: CryptoMode,
    keys: &KeySet,
    target: &Path,
    inputs: &[&Path],
    force: bool,
    cancel: &Cancel,
) -> Result<BuildSummary, BuildError> {
    build_modified_cia_with_hook(
        project,
        mode,
        keys,
        target,
        inputs,
        force,
        cancel,
        &mut || {},
    )
}

/// The NCCH signatures of content `position` whose signed data the rebuilt `image` changed:
/// `"<prefix>NCCH header"` and `"<prefix>access descriptor"`.
pub(crate) fn broken_ncch_signatures(
    project: &LoadedProject,
    position: usize,
    image: &dyn ReadAt,
    prefix: &str,
) -> Result<Vec<String>, BuildError> {
    let part = &project.manifest.content[position];
    let mut broken = Vec::new();
    let mut new_header = vec![0u8; 0x200];
    image
        .read_exact_at(0, &mut new_header)
        .map_err(|source| read_error("project", source))?;
    let old_header = read_all(&project.root, &part.ncch.header.file, 0x200)?;
    if new_header[0x100..] != old_header[0x100..] {
        broken.push(format!("{prefix}NCCH header"));
    }
    // Only the edited ExHeader's bytes are kept, not the original ones, so the access
    // descriptor (which signs 0x500..0x800) is checked directly.
    if let (true, Some(blob)) = (project.changes[position].exheader, &part.ncch.exheader) {
        let exheader = read_all(&project.root, &blob.file, 0x800)?;
        let valid = crate::crypto::rsa_pkcs1_sha256_verify(
            &exheader[0x500..0x800],
            &exheader[0x400..0x500],
            &crate::pki::ACCESS_DESC_MODULUS,
            crate::pki::PUBLIC_EXPONENT,
        );
        if !valid {
            broken.push(format!("{prefix}access descriptor"));
        }
    }
    Ok(broken)
}

/// The single content of an NCCH project, after the checks every NCCH build makes first.
fn ncch_project_part<'a>(
    project: &'a LoadedProject,
    target: &Path,
    cancel: &Cancel,
) -> Result<&'a ContentPart, BuildError> {
    if project.manifest.container != Container::Ncch {
        return Err(BuildError::Invalid(format!(
            "this is a {} project, not an NCCH project",
            project.manifest.container.name().to_uppercase()
        )));
    }
    if is_inside(&project.root, target) {
        return Err(BuildError::TargetInsideProject {
            target: target.to_path_buf(),
        });
    }
    if cancel.is_cancelled() {
        return Err(BuildError::Cancelled);
    }
    Ok(&project.manifest.content[0])
}

/// Streams `image` into `target` atomically; `check` runs after the last byte and may stop the
/// commit. Returns the bytes written.
fn write_image(
    image: &dyn ReadAt,
    target: &Path,
    inputs: &[&Path],
    force: bool,
    cancel: &Cancel,
    check: &mut dyn FnMut(&[u8; 32]) -> Option<Stop>,
) -> Result<u64, BuildError> {
    let mut stop = None;
    let result = write_file_atomic(
        target,
        inputs,
        WriteOptions {
            force,
            private: false,
        },
        |w| {
            let hash = copy_all(image, w, cancel, &mut stop)?;
            if let Some(reason) = check(&hash) {
                stop = Some(reason);
                return Err(io::Error::other("the NCCH was not committed"));
            }
            Ok(())
        },
    );
    match (result, stop) {
        (Ok(()), _) => Ok(image.len()),
        (Err(_), Some(Stop::Cancelled)) => Err(BuildError::Cancelled),
        (Err(_), Some(Stop::NotIdentical)) => Err(BuildError::NotIdentical),
        (Err(_), Some(Stop::WrongKeys { what, keys })) => Err(BuildError::WrongKeys { what, keys }),
        (Err(_), Some(Stop::Changed { path })) => Err(BuildError::ChangedDuringBuild { path }),
        (Err(err), None) => {
            if cancel.is_cancelled() {
                Err(BuildError::Cancelled)
            } else {
                Err(err.into())
            }
        }
    }
}

/// Builds the NCCH file of the unchanged NCCH `project` at `target`, encrypted like the original.
/// The file appears only when its SHA-256 equals the source's.
pub fn build_ncch_file(
    project: &LoadedProject,
    keys: &KeySet,
    target: &Path,
    inputs: &[&Path],
    force: bool,
    cancel: &Cancel,
) -> Result<BuildSummary, BuildError> {
    let part = ncch_project_part(project, target, cancel)?;
    if let Some(path) = project.first_change() {
        return Err(BuildError::Modified { path });
    }
    let image = build_ncch_image(project, part, keys, cancel)?;
    let bytes = write_image(&*image, target, inputs, force, cancel, &mut |hash| {
        let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
        if hex == part.sha256 {
            None
        } else {
            let suspects = ncch_suspects(project, part);
            Some(if suspects.is_empty() {
                Stop::NotIdentical
            } else {
                Stop::WrongKeys {
                    what: "NCCH".to_string(),
                    keys: suspects,
                }
            })
        }
    })?;
    Ok(BuildSummary {
        bytes,
        identical: true,
        broken_signatures: Vec::new(),
    })
}

/// Builds the changed NCCH `project` (or, with `NoCrypto`, an unencrypted copy of an unchanged
/// one) at `target` with [`modified::build_modified_ncch`]. Nothing is committed when a project
/// file changed since `load`.
pub fn build_modified_ncch_file(
    project: &LoadedProject,
    mode: CryptoMode,
    keys: &KeySet,
    target: &Path,
    inputs: &[&Path],
    force: bool,
    cancel: &Cancel,
) -> Result<BuildSummary, BuildError> {
    let part = ncch_project_part(project, target, cancel)?;
    let patches = crate::layeredfs::read_patches(project)?;
    let has_code = part
        .ncch
        .exefs
        .iter()
        .flat_map(|exefs| &exefs.files)
        .any(|file| file.name == ".code");
    if !patches.is_empty() && !has_code {
        return Err(BuildError::Invalid(
            "patches/ holds patches, but the NCCH has no code".to_string(),
        ));
    }
    let ncch = modified::build_modified_ncch(
        project,
        part,
        &project.changes[0],
        &patches,
        mode,
        keys,
        cancel,
    )?;
    let broken_signatures = broken_ncch_signatures(project, 0, &*ncch.image, "")?;
    let bytes = write_image(&*ncch.image, target, inputs, force, cancel, &mut |_| {
        project
            .changed_since_load()
            .map(|path| Stop::Changed { path })
    })?;
    Ok(BuildSummary {
        bytes,
        identical: false,
        broken_signatures,
    })
}

/// The project path of content 0's `icon.bin` when it was edited.
fn edited_icon(project: &LoadedProject) -> Option<&str> {
    let position = project
        .manifest
        .content
        .iter()
        .position(|part| part.index == 0)?;
    if !project.changes[position]
        .exefs
        .iter()
        .any(|name| name == "icon")
    {
        return None;
    }
    project.manifest.content[position]
        .ncch
        .exefs
        .iter()
        .flat_map(|exefs| &exefs.files)
        .find(|file| file.name == "icon")
        .map(|file| file.file.file.as_str())
}

/// [`build_modified_cia`] with `between` called after the hashing pass, before the writing pass.
#[allow(clippy::too_many_arguments)]
fn build_modified_cia_with_hook(
    project: &LoadedProject,
    mode: CryptoMode,
    keys: &KeySet,
    target: &Path,
    inputs: &[&Path],
    force: bool,
    cancel: &Cancel,
    between: &mut dyn FnMut(),
) -> Result<BuildSummary, BuildError> {
    let root = &project.root;
    if is_inside(root, target) {
        return Err(BuildError::TargetInsideProject {
            target: target.to_path_buf(),
        });
    }
    if cancel.is_cancelled() {
        return Err(BuildError::Cancelled);
    }
    let cia = project.manifest.cia_part()?;
    let mut header_bytes = read_all(root, &cia.header.file, 0x2020)?;
    let header = CiaHeader::parse(&header_bytes)?;
    let layout = CiaLayout::compute(&header)?;
    let mut tmd_bytes = read_all(root, &cia.tmd.file, crate::reader::cia::TMD_CAP)?;
    let tmd = Tmd::parse(&tmd_bytes)?;
    let ticket_bytes = read_all(root, &cia.ticket.file, crate::reader::cia::TICKET_CAP)?;
    let ticket = Ticket::parse(&ticket_bytes)?;
    let placed = place_contents(&header, &layout, &tmd)?;

    let mut patches = Vec::new();
    for name in &project.patches {
        patches.push((
            name.clone(),
            read_all(root, &format!("patches/{name}"), MAX_PATCH)?,
        ));
    }
    let code_content = project.manifest.content.iter().position(|part| {
        part.ncch
            .exefs
            .iter()
            .flat_map(|exefs| &exefs.files)
            .any(|file| file.name == ".code")
    });
    if !patches.is_empty() && code_content.is_none() {
        return Err(BuildError::Invalid(
            "patches/ holds patches, but no content has code".to_string(),
        ));
    }

    struct Built<'a> {
        position: usize,
        part: &'a ContentPart,
        image: Box<dyn ReadAt + Send>,
        size: u64,
        stored_encrypted: bool,
        tmd_encrypted: bool,
        hash: [u8; 32],
    }
    let mut built = Vec::new();
    let mut title_key = None;
    for content in &placed {
        let position = project
            .manifest
            .content
            .iter()
            .position(|part| part.index == content.chunk.index)
            .ok_or_else(|| {
                BuildError::Manifest(format!("content {:04x} is missing", content.chunk.index))
            })?;
        let part = &project.manifest.content[position];
        let keep = mode == CryptoMode::KeepCrypto;
        let stored_encrypted = keep && part.stored_encrypted;
        if stored_encrypted && title_key.is_none() {
            title_key = Some(decrypt_title_key(&ticket, keys)?);
        }
        let ncch = modified::build_modified_ncch(
            project,
            part,
            &project.changes[position],
            if code_content == Some(position) {
                &patches
            } else {
                &[]
            },
            mode,
            keys,
            cancel,
        )?;
        let hash =
            copy_range(&*ncch.image, 0, ncch.size, &mut io::sink(), cancel).map_err(|source| {
                if cancel.is_cancelled() {
                    BuildError::Cancelled
                } else {
                    read_error("project", source)
                }
            })?;
        built.push(Built {
            position,
            part,
            image: ncch.image,
            size: ncch.size,
            stored_encrypted,
            tmd_encrypted: keep && content.chunk.is_encrypted(),
            hash,
        });
    }

    let original_tmd = tmd_bytes.clone();
    let entries: Vec<(u16, u64, [u8; 32], bool)> = built
        .iter()
        .map(|b| (b.part.index, b.size, b.hash, b.tmd_encrypted))
        .collect();
    patch_tmd(&mut tmd_bytes, &entries)?;
    let mut content_size = 0u64;
    for b in &built {
        content_size = content_size.next_multiple_of(CONTENT_ALIGN) + b.size;
    }
    patch_cia_content_size(&mut header_bytes, content_size)?;
    let header = CiaHeader::parse(&header_bytes)?;
    let layout = CiaLayout::compute(&header)?;
    let placed = place_contents(&header, &layout, &Tmd::parse(&tmd_bytes)?)?;

    let mut broken_signatures = Vec::new();
    if tmd_bytes != original_tmd {
        broken_signatures.push("TMD".to_string());
    }
    for b in &built {
        broken_signatures.extend(broken_ncch_signatures(
            project,
            b.position,
            &*b.image,
            &format!("content {:04x} ", b.part.index),
        )?);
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
    let mut meta = match (&cia.meta, layout.meta_offset) {
        (Some(blob), Some(offset)) => Some((
            offset,
            read_all(root, &blob.file, crate::reader::cia::META_CAP)?,
        )),
        _ => None,
    };
    // The meta section carries a copy of the main content's icon: an edited icon replaces it.
    if let (Some((_, blob)), Some(icon)) = (&mut meta, edited_icon(project)) {
        let bytes = read_all(root, icon, SMDH_LEN as u64 + 1)?;
        set_meta_icon(blob, &bytes).map_err(|_| {
            BuildError::Invalid(format!(
                "{icon} is {:#x} bytes; an SMDH icon is {SMDH_LEN:#x} bytes",
                bytes.len()
            ))
        })?;
    }
    blobs.sort_by_key(|(offset, _)| *offset);
    between();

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
            for (content, b) in placed.iter().zip(&built) {
                pad_to(&mut out, content.offset)?;
                let hash = if b.stored_encrypted {
                    let mut iv = [0u8; 16];
                    iv[..2].copy_from_slice(&b.part.index.to_be_bytes());
                    let key = title_key.as_ref().expect("derived above");
                    let mut cbc = CbcEncryptWriter::new(&mut out, key, iv);
                    let hash = copy_all(&*b.image, &mut cbc, cancel, &mut stop)?;
                    cbc.finish()?;
                    hash
                } else {
                    copy_all(&*b.image, &mut out, cancel, &mut stop)?
                };
                if hash != b.hash {
                    stop = Some(Stop::Changed {
                        path: project
                            .changed_since_load()
                            .unwrap_or_else(|| format!("a file of content {:04x}", b.part.index)),
                    });
                    return Err(io::Error::other("a content changed between the passes"));
                }
            }
            if let Some((offset, blob)) = &meta {
                pad_to(&mut out, *offset)?;
                out.write_all(blob)?;
            }
            pad_to(&mut out, layout.end)?;
            // Hashes inside the NCCHs were computed from earlier reads than the two passes, so
            // every file must still be what `load` saw.
            if let Some(path) = project.changed_since_load() {
                stop = Some(Stop::Changed { path });
                return Err(io::Error::other("a project file changed during the build"));
            }
            bytes = out.written;
            Ok(())
        },
    );
    match (result, stop) {
        (Ok(()), _) => Ok(BuildSummary {
            bytes,
            identical: false,
            broken_signatures,
        }),
        (Err(_), Some(Stop::Cancelled)) => Err(BuildError::Cancelled),
        (Err(_), Some(Stop::Changed { path })) => Err(BuildError::ChangedDuringBuild { path }),
        (Err(_), Some(Stop::NotIdentical | Stop::WrongKeys { .. })) => {
            unreachable!("only the identical build sets these")
        }
        (Err(err), None) => {
            if cancel.is_cancelled() {
                Err(BuildError::Cancelled)
            } else {
                Err(err.into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build::modified::CryptoMode;
    use crate::extract::extract_cia;
    use crate::formats::ncsd::NcsdHeader;
    use crate::io::FileSource;
    use crate::io::{ReadAt, sha256_range};
    use crate::keys::KeySet;
    use crate::output::Cancel;
    use crate::project::LoadedProject;
    use crate::reader::CiaReader;
    use crate::reader::{CciReader, NcchReader};
    use crate::test_support::cci::{CciSpec, build_cci};
    use crate::test_support::cia::{CiaSpec, build_cia as build_sample_cia};
    use crate::test_support::ncch::{
        NcchSpec, SAMPLE_SEED, build_ncch_spec, dummy_keys, dummy_keys_without,
    };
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

    /// Writes `ncch` as a file and extracts it into `<dir>/project`.
    fn extracted_ncch(ncch: &[u8]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.cxi");
        std::fs::write(&path, ncch).unwrap();
        let root = dir.path().join("project");
        let reader = NcchReader::open(FileSource::open(&path).unwrap(), &dummy_keys()).unwrap();
        crate::extract::extract_ncch_file(&reader, "x.cxi", &root, &[], false, &Cancel::default())
            .unwrap();
        (dir, root)
    }

    fn sample_ncch(spec: NcchSpec) -> Vec<u8> {
        build_ncch_spec(&spec, &dummy_keys())
    }

    fn plain(mut spec: NcchSpec) -> NcchSpec {
        spec.other_flags |= 0x04;
        spec
    }

    fn load_project(root: &std::path::Path) -> LoadedProject {
        LoadedProject::load(root, &Cancel::default()).unwrap()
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

    fn ips(offset: u32, data: &[u8]) -> Vec<u8> {
        let mut patch = b"PATCH".to_vec();
        patch.extend_from_slice(&offset.to_be_bytes()[1..]);
        patch.extend_from_slice(&(data.len() as u16).to_be_bytes());
        patch.extend_from_slice(data);
        patch.extend_from_slice(b"EOF");
        patch
    }

    /// Criterion 2's edit set: RomFS edit, add and remove, an icon edit and an IPS patch.
    fn edited() -> (tempfile::TempDir, Vec<u8>, PathBuf) {
        let (dir, cia, root) = extracted(CiaSpec::sample_with_romfs(&dummy_keys(), true));
        std::fs::write(root.join("0000/romfs/a.txt"), b"a longer greeting").unwrap();
        std::fs::write(root.join("0000/romfs/Dir/added.bin"), vec![9u8; 0x777]).unwrap();
        std::fs::remove_file(root.join("0000/romfs/Z.bin")).unwrap();
        std::fs::write(root.join("0000/exefs/icon.bin"), vec![0x66; 0x36C0]).unwrap();
        std::fs::write(root.join("patches/fix.ips"), ips(0x10, &[0xEE])).unwrap();
        (dir, cia, root)
    }

    fn build_modified(
        root: &std::path::Path,
        target: &std::path::Path,
        mode: CryptoMode,
        keys: &KeySet,
    ) -> Result<BuildSummary, BuildError> {
        let project = LoadedProject::load(root, &Cancel::default()).unwrap();
        build_modified_cia(&project, mode, keys, target, &[], false, &Cancel::default())
    }

    fn verify_file(path: &std::path::Path, keys: &KeySet) -> crate::verify::VerifyReport {
        let reader = CiaReader::open(FileSource::open(path).unwrap()).unwrap();
        crate::verify::verify_cia(&reader, keys, &Cancel::default()).unwrap()
    }

    /// Relative paths and bytes of every file below `dir`.
    fn tree(dir: &std::path::Path) -> std::collections::BTreeMap<String, Vec<u8>> {
        fn walk(
            root: &std::path::Path,
            dir: &std::path::Path,
            out: &mut std::collections::BTreeMap<String, Vec<u8>>,
        ) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(root, &path, out);
                } else {
                    let rel = path
                        .strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned();
                    out.insert(rel, std::fs::read(&path).unwrap());
                }
            }
        }
        let mut out = std::collections::BTreeMap::new();
        walk(dir, dir, &mut out);
        out
    }

    #[test]
    fn modified_cia_verifies_without_keys() {
        let (dir, cia, root) = edited();
        let target = dir.path().join("modified.cia");
        let summary = build_modified(&root, &target, CryptoMode::NoCrypto, &KeySet::new()).unwrap();
        assert!(!summary.identical);
        let report = verify_file(&target, &KeySet::new());
        assert!(report.findings.is_empty(), "{:?}", report.findings);
        assert_eq!(report.skipped(), 0);
        let (original, output) = (
            CiaReader::open(&cia[..]).unwrap(),
            CiaReader::open(FileSource::open(&target).unwrap()).unwrap(),
        );
        let out_bytes = std::fs::read(&target).unwrap();
        for (a, b, len) in [
            (
                original.layout().ticket_offset,
                output.layout().ticket_offset,
                original.header().ticket_size,
            ),
            (
                original.layout().cert_offset,
                output.layout().cert_offset,
                original.header().cert_size,
            ),
        ] {
            let (a, b, len) = (a as usize, b as usize, len as usize);
            assert_eq!(cia[a..a + len], out_bytes[b..b + len]);
        }
    }

    #[test]
    fn modified_cia_re_extracts_to_the_edited_tree() {
        let (dir, _cia, root) = edited();
        let target = dir.path().join("modified.cia");
        build_modified(&root, &target, CryptoMode::NoCrypto, &KeySet::new()).unwrap();
        let again = dir.path().join("again");
        extract_cia(
            &CiaReader::open(FileSource::open(&target).unwrap()).unwrap(),
            &KeySet::new(),
            "modified.cia",
            &again,
            &[],
            false,
            &Cancel::default(),
        )
        .unwrap();
        for folder in ["0000/romfs", "0001/romfs"] {
            assert!(
                tree(&root.join(folder)) == tree(&again.join(folder)),
                "{folder} differs"
            );
        }
        let read = |root: &std::path::Path, rel: &str| std::fs::read(root.join(rel)).unwrap();
        assert_eq!(
            read(&again, "0000/exefs/icon.bin"),
            read(&root, "0000/exefs/icon.bin")
        );
        let mut code = read(&root, "0000/exefs/code.bin");
        code[0x10] = 0xEE;
        assert_eq!(read(&again, "0000/exefs/code.bin"), code);
        let (old, new) = (
            read(&root, "0000/exheader.bin"),
            read(&again, "0000/exheader.bin"),
        );
        let differing: Vec<usize> = (0..old.len()).filter(|&i| old[i] != new[i]).collect();
        assert_eq!(differing, [0x00D]);
    }

    #[test]
    fn no_crypto_copy_of_unchanged_project() {
        let (dir, _cia, root) = extracted(CiaSpec::sample_with_romfs(&dummy_keys(), false));
        let target = dir.path().join("plain.cia");
        build_modified(&root, &target, CryptoMode::NoCrypto, &dummy_keys()).unwrap();
        let output = CiaReader::open(FileSource::open(&target).unwrap()).unwrap();
        assert!(output.tmd().contents.iter().all(|c| !c.is_encrypted()));
        let report = verify_file(&target, &KeySet::new());
        assert!(
            report.findings.is_empty() && report.skipped() == 0,
            "{:?}",
            report.findings
        );
    }

    #[test]
    fn keep_crypto_cia_needs_keys() {
        let (dir, _cia, root) = edited();
        std::fs::remove_file(root.join("patches/fix.ips")).unwrap();
        let target = dir.path().join("encrypted.cia");
        build_modified(&root, &target, CryptoMode::KeepCrypto, &dummy_keys()).unwrap();
        assert!(verify_file(&target, &KeySet::new()).skipped() > 0);
        let report = verify_file(&target, &dummy_keys());
        assert!(
            report.findings.is_empty() && report.skipped() == 0,
            "{:?}",
            report.findings
        );
    }

    #[test]
    fn modified_build_failure_leaves_no_output() {
        let (dir, _cia, root) = edited();
        let project = LoadedProject::load(&root, &Cancel::default()).unwrap();
        let cancel = Cancel::default();
        cancel.cancel();
        let target = dir.path().join("modified.cia");
        let result = build_modified_cia(
            &project,
            CryptoMode::NoCrypto,
            &KeySet::new(),
            &target,
            &[],
            false,
            &cancel,
        );
        assert!(matches!(result, Err(BuildError::Cancelled)), "{result:?}");
        assert!(!target.exists());
    }

    #[test]
    fn file_changed_between_passes_fails() {
        let (dir, _cia, root) = edited();
        let project = LoadedProject::load(&root, &Cancel::default()).unwrap();
        let target = dir.path().join("modified.cia");
        let file = root
            .join("0001/romfs")
            .join(project.romfs[1].as_ref().unwrap().files[0].path.clone());
        let result = build_modified_cia_with_hook(
            &project,
            CryptoMode::NoCrypto,
            &KeySet::new(),
            &target,
            &[],
            false,
            &Cancel::default(),
            &mut || {
                let mut bytes = std::fs::read(&file).unwrap();
                bytes[0] ^= 1;
                std::fs::write(&file, bytes).unwrap();
            },
        );
        assert!(
            matches!(result, Err(BuildError::ChangedDuringBuild { .. })),
            "{result:?}"
        );
        assert!(!target.exists());
    }

    /// The icon copy in the meta section of the CIA at `path`.
    fn meta_icon(path: &std::path::Path) -> Vec<u8> {
        let bytes = std::fs::read(path).unwrap();
        let layout = CiaLayout::compute(&CiaHeader::parse(&bytes[..0x2020]).unwrap()).unwrap();
        let at = layout.meta_offset.unwrap() as usize + 0x400;
        bytes[at..at + 0x36C0].to_vec()
    }

    #[test]
    fn edited_icon_is_copied_into_the_meta_section() {
        let (dir, _cia, root) = edited();
        let target = dir.path().join("modified.cia");
        build_modified(&root, &target, CryptoMode::NoCrypto, &KeySet::new()).unwrap();
        assert!(meta_icon(&target) == vec![0x66; 0x36C0]);
    }

    #[test]
    fn icon_that_is_no_smdh_is_refused() {
        let (dir, _cia, root) = edited();
        std::fs::write(root.join("0000/exefs/icon.bin"), vec![0x66; 0x100]).unwrap();
        let target = dir.path().join("modified.cia");
        let err = build_modified(&root, &target, CryptoMode::NoCrypto, &KeySet::new()).unwrap_err();
        assert!(err.to_string().contains("0000/exefs/icon.bin"), "{err}");
        assert!(!target.exists());
    }

    #[test]
    fn ncch_project_rebuilds_identically() {
        for ncch in [
            sample_ncch(NcchSpec::sample_cxi_with_romfs(true)),
            sample_ncch(plain(NcchSpec::sample_cxi_with_romfs(false))),
            sample_ncch(NcchSpec::sample_cfa_with_romfs()),
        ] {
            let (dir, root) = extracted_ncch(&ncch);
            let target = dir.path().join("rebuilt.cxi");
            let summary = build_ncch_file(
                &load_project(&root),
                &dummy_keys(),
                &target,
                &[],
                false,
                &Cancel::default(),
            )
            .unwrap();
            assert!(summary.identical);
            assert!(std::fs::read(&target).unwrap() == ncch);
        }
    }

    fn edit_ncch_project(root: &std::path::Path) {
        std::fs::write(root.join("0000/romfs/a.txt"), b"a longer greeting").unwrap();
        std::fs::write(root.join("patches/fix.ips"), ips(0x10, &[0xEE])).unwrap();
    }

    fn all_good(path: &std::path::Path, keys: &KeySet) -> bool {
        let reader = NcchReader::open(FileSource::open(path).unwrap(), keys).unwrap();
        crate::reader::check_ncch(&reader)
            .unwrap()
            .iter()
            .all(|check| matches!(check.outcome, crate::reader::CheckOutcome::Good))
    }

    #[test]
    fn modified_ncch_project_builds_unencrypted() {
        let (dir, root) = extracted_ncch(&sample_ncch(NcchSpec::sample_cxi_with_romfs(true)));
        edit_ncch_project(&root);
        let target = dir.path().join("modified.cxi");
        let summary = build_modified_ncch_file(
            &load_project(&root),
            CryptoMode::NoCrypto,
            &KeySet::new(),
            &target,
            &[],
            false,
            &Cancel::default(),
        )
        .unwrap();
        assert!(!summary.identical);
        assert_eq!(summary.broken_signatures, ["NCCH header"]);
        assert!(all_good(&target, &KeySet::new()));
    }

    #[test]
    fn keep_crypto_ncch_needs_keys() {
        let (dir, root) = extracted_ncch(&sample_ncch(NcchSpec::sample_cxi_with_romfs(true)));
        edit_ncch_project(&root);
        let target = dir.path().join("modified.cxi");
        build_modified_ncch_file(
            &load_project(&root),
            CryptoMode::KeepCrypto,
            &dummy_keys(),
            &target,
            &[],
            false,
            &Cancel::default(),
        )
        .unwrap();
        let reader = NcchReader::open(FileSource::open(&target).unwrap(), &KeySet::new()).unwrap();
        assert!(
            !reader.missing_keys().is_empty(),
            "the output must stay encrypted"
        );
        assert!(all_good(&target, &dummy_keys()));
    }

    #[test]
    fn cia_build_of_an_ncch_project_is_refused() {
        let (dir, root) = extracted_ncch(&sample_ncch(NcchSpec::sample_cxi_with_romfs(true)));
        let target = dir.path().join("x.cia");
        let project = load_project(&root);
        let identical = build_cia(
            &project,
            &dummy_keys(),
            &target,
            &[],
            false,
            &Cancel::default(),
        );
        assert!(
            matches!(identical, Err(BuildError::Invalid(_))),
            "{identical:?}"
        );
        let modified = build_modified_cia(
            &project,
            CryptoMode::NoCrypto,
            &KeySet::new(),
            &target,
            &[],
            false,
            &Cancel::default(),
        );
        assert!(
            matches!(modified, Err(BuildError::Invalid(_))),
            "{modified:?}"
        );
    }

    #[test]
    fn ncch_build_of_a_cia_project_is_refused() {
        let (dir, _cia, root) = extracted(CiaSpec::sample_with_romfs(&dummy_keys(), true));
        let target = dir.path().join("x.cxi");
        let project = load_project(&root);
        let identical = build_ncch_file(
            &project,
            &dummy_keys(),
            &target,
            &[],
            false,
            &Cancel::default(),
        );
        assert!(
            matches!(identical, Err(BuildError::Invalid(_))),
            "{identical:?}"
        );
        let modified = build_modified_ncch_file(
            &project,
            CryptoMode::NoCrypto,
            &KeySet::new(),
            &target,
            &[],
            false,
            &Cancel::default(),
        );
        assert!(
            matches!(modified, Err(BuildError::Invalid(_))),
            "{modified:?}"
        );
    }

    #[test]
    fn ncch_file_changed_after_load_fails() {
        let (dir, root) = extracted_ncch(&sample_ncch(NcchSpec::sample_cxi_with_romfs(true)));
        edit_ncch_project(&root);
        let project = load_project(&root);
        std::fs::write(root.join("0000/exefs/icon.bin"), vec![0x55; 0x36C0]).unwrap();
        let target = dir.path().join("modified.cxi");
        let result = build_modified_ncch_file(
            &project,
            CryptoMode::NoCrypto,
            &KeySet::new(),
            &target,
            &[],
            false,
            &Cancel::default(),
        );
        assert!(
            matches!(result, Err(BuildError::ChangedDuringBuild { ref path }) if path == "0000/exefs/icon.bin"),
            "{result:?}"
        );
        assert!(!target.exists());
    }

    /// Writes the CCI of `spec` and extracts it into `<dir>/project`; returns the image too.
    fn extracted_cci(spec: &CciSpec) -> (tempfile::TempDir, Vec<u8>, PathBuf) {
        extracted_cci_image(build_cci(spec))
    }

    /// Extracts the CCI `image` into `<dir>/project`; returns the image too.
    fn extracted_cci_image(image: Vec<u8>) -> (tempfile::TempDir, Vec<u8>, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        crate::extract::extract_cci(
            &CciReader::open(&image[..]).unwrap(),
            &dummy_keys(),
            "x.3ds",
            &root,
            &[],
            false,
            &Cancel::default(),
        )
        .unwrap();
        (dir, image, root)
    }

    fn build_cci_modified(
        root: &std::path::Path,
        target: &std::path::Path,
        mode: CryptoMode,
    ) -> Result<BuildSummary, BuildError> {
        build_cci_modified_tail(root, target, mode, false)
    }

    fn build_cci_modified_tail(
        root: &std::path::Path,
        target: &std::path::Path,
        mode: CryptoMode,
        drop_tail: bool,
    ) -> Result<BuildSummary, BuildError> {
        build_modified_cci_file(
            &load_project(root),
            CciBuildOptions { mode, drop_tail },
            &KeySet::new(),
            target,
            &[],
            false,
            &Cancel::default(),
        )
    }

    #[test]
    fn cci_project_rebuilds_identically() {
        for trimmed in [false, true] {
            let mut spec = CciSpec::sample(&dummy_keys());
            spec.trimmed = trimmed;
            let (dir, image, root) = extracted_cci(&spec);
            let target = dir.path().join("rebuilt.3ds");
            let summary = build_cci_file(
                &load_project(&root),
                false,
                &dummy_keys(),
                &target,
                &[],
                false,
                &Cancel::default(),
            )
            .unwrap();
            assert!(summary.identical);
            assert!(
                std::fs::read(&target).unwrap() == image,
                "trimmed: {trimmed}"
            );
        }
    }

    /// The sample CCI with data in the last 0x10 bytes of its tail, and where the tail starts.
    fn cci_with_tail() -> (Vec<u8>, usize) {
        let mut image = build_cci(&CciSpec::sample(&dummy_keys()));
        let used = NcsdHeader::parse(&image[..0x4000]).unwrap().used_end() as usize;
        let at = image.len() - 0x10;
        image[at..].fill(0x5A);
        (image, used)
    }

    #[test]
    fn unchanged_build_with_tail_is_identical() {
        let (dir, image, root) = extracted_cci_image(cci_with_tail().0);
        let target = dir.path().join("rebuilt.3ds");
        let summary = build_cci_file(
            &load_project(&root),
            false,
            &dummy_keys(),
            &target,
            &[],
            false,
            &Cancel::default(),
        )
        .unwrap();
        assert!(summary.identical);
        assert!(std::fs::read(&target).unwrap() == image);
        // a tail that no longer matches the manifest stops the build at load
        std::fs::write(root.join(crate::project::CCI_TAIL_FILE), b"x").unwrap();
        assert!(LoadedProject::load(&root, &Cancel::default()).is_err());
    }

    #[test]
    fn changed_build_keeps_the_tail() {
        let (image, used) = cci_with_tail();
        let (dir, _image, root) = extracted_cci_image(image.clone());
        let target = dir.path().join("plain.3ds");
        build_cci_modified(&root, &target, CryptoMode::NoCrypto).unwrap();
        let built = std::fs::read(&target).unwrap();
        assert_eq!(built.len(), image.len());
        assert!(built[used..] == image[used..]);
        assert!(cci_all_good(&target));
    }

    #[test]
    fn drop_cci_tail_flag() {
        let (image, used) = cci_with_tail();
        let (dir, _image, root) = extracted_cci_image(image.clone());
        for mode in [CryptoMode::KeepCrypto, CryptoMode::NoCrypto] {
            let target = dir.path().join(format!("{mode:?}.3ds"));
            build_modified_cci_file(
                &load_project(&root),
                CciBuildOptions {
                    mode,
                    drop_tail: true,
                },
                &dummy_keys(),
                &target,
                &[],
                false,
                &Cancel::default(),
            )
            .unwrap();
            let built = std::fs::read(&target).unwrap();
            assert_eq!(built.len(), image.len());
            assert!(built[used..].iter().all(|&b| b == 0xFF), "{mode:?}");
            if mode == CryptoMode::KeepCrypto {
                assert!(built[..used] == image[..used]);
            }
        }
    }

    #[test]
    fn unchanged_build_drops_the_tail_behind_the_gate() {
        let (image, used) = cci_with_tail();
        let (dir, _image, root) = extracted_cci_image(image.clone());
        let target = dir.path().join("dropped.3ds");
        let summary = build_cci_file(
            &load_project(&root),
            true,
            &dummy_keys(),
            &target,
            &[],
            false,
            &Cancel::default(),
        )
        .unwrap();
        assert!(!summary.identical);
        let built = std::fs::read(&target).unwrap();
        assert_eq!(built.len(), image.len());
        assert!(built[..used] == image[..used]);
        assert!(built[used..].iter().all(|&b| b == 0xFF));
        // a partition that does not rebuild like the original is refused, as without the flag
        let x = |slot| crate::keys::KeyName::Slot {
            slot,
            kind: crate::keys::KeyKind::X,
        };
        let mut wrong = dummy_keys();
        wrong
            .insert(x(0x2C), crate::keys::AesKey::from_bytes([0x99; 16]))
            .unwrap();
        let other = dir.path().join("wrong.3ds");
        let result = build_cci_file(
            &load_project(&root),
            true,
            &wrong,
            &other,
            &[],
            false,
            &Cancel::default(),
        );
        assert!(
            matches!(result, Err(BuildError::WrongKeys { ref what, .. }) if what == "partition 0"),
            "{result:?}"
        );
        assert!(!other.exists());
    }

    #[test]
    fn grown_partitions_do_not_overwrite_the_tail() {
        let (image, used) = cci_with_tail();
        let image_len = image.len();
        let (dir, _image, root) = extracted_cci_image(image);
        // the image ends right after the last partition's data: a bigger file needs more room
        let romfs = root.join("0007/romfs");
        let file = std::fs::read_dir(&romfs)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        std::fs::write(&file, vec![0u8; 0x8000]).unwrap();
        let target = dir.path().join("grown.3ds");
        let err = build_cci_modified(&root, &target, CryptoMode::NoCrypto).unwrap_err();
        let tail = image_len as u64 - used as u64;
        assert!(
            matches!(err, BuildError::TailInTheWay { bytes } if bytes == tail),
            "{err:?}"
        );
        assert!(err.to_string().contains("--drop-cci-tail"), "{err}");
        assert!(!target.exists());
        build_cci_modified_tail(&root, &target, CryptoMode::NoCrypto, true).unwrap();
        assert!(std::fs::metadata(&target).unwrap().len() > used as u64);
    }

    fn cci_all_good(path: &std::path::Path) -> bool {
        let source = FileSource::open(path).unwrap();
        let cci = CciReader::open(&source).unwrap();
        cci.partitions().iter().all(|p| {
            let ncch = cci.ncch(p, &KeySet::new()).unwrap();
            crate::reader::check_ncch(&ncch)
                .unwrap()
                .iter()
                .all(|check| matches!(check.outcome, crate::reader::CheckOutcome::Good))
        })
    }

    #[test]
    fn modified_cci_builds_unencrypted() {
        let (dir, _image, root) = extracted_cci(&CciSpec::sample(&dummy_keys()));
        edit_ncch_project(&root);
        let target = dir.path().join("modified.3ds");
        let summary = build_cci_modified(&root, &target, CryptoMode::NoCrypto).unwrap();
        assert!(cci_all_good(&target));
        // the layout did not change, so the signed NCSD header bytes did not either
        assert_eq!(summary.broken_signatures[0], "partition 0 NCCH header");
        assert!(!summary.broken_signatures.iter().any(|s| s == "NCSD header"));
    }

    #[test]
    fn modified_build_refreshes_header_copies() {
        let (dir, image, root) = extracted_cci(&CciSpec::sample(&dummy_keys()));
        std::fs::write(root.join("0000/romfs/a.txt"), vec![0x42; 0x10000]).unwrap();
        let target = dir.path().join("modified.3ds");
        let summary = build_cci_modified(&root, &target, CryptoMode::NoCrypto).unwrap();
        assert_eq!(summary.broken_signatures[0], "NCSD header");
        let out = std::fs::read(&target).unwrap();
        let (before, after) = (
            NcsdHeader::parse(&image[..0x4000]).unwrap(),
            NcsdHeader::parse(&out[..0x4000]).unwrap(),
        );
        let p1 = |h: &NcsdHeader| h.partitions[1].unwrap().offset;
        assert!(p1(&after) > p1(&before), "partition 1 must move");
        assert_eq!(after.media_size_used, after.used_end());
        let p0 = after.partitions[0].unwrap().offset as usize;
        assert_eq!(&out[0x1100..0x1200], &out[p0 + 0x100..p0 + 0x200]);
    }

    #[test]
    fn modified_full_dump_stays_full() {
        let (dir, image, root) = extracted_cci(&CciSpec::sample(&dummy_keys()));
        edit_ncch_project(&root);
        let target = dir.path().join("modified.3ds");
        build_cci_modified(&root, &target, CryptoMode::NoCrypto).unwrap();
        let out = std::fs::read(&target).unwrap();
        assert_eq!(out.len(), image.len());
        let used = NcsdHeader::parse(&out[..0x4000]).unwrap().used_end() as usize;
        assert!(out[used..].iter().all(|&b| b == 0xFF));
    }

    #[test]
    fn growth_into_the_card2_save_area_is_refused() {
        let mut spec = CciSpec::sample(&dummy_keys());
        let used = NcsdHeader::parse(&build_cci(&spec)[..0x4000])
            .unwrap()
            .used_end();
        spec.writable_region = (used / 0x200) as u32 + 1;
        let (dir, _image, root) = extracted_cci(&spec);
        std::fs::write(root.join("0000/romfs/a.txt"), vec![0x42; 0x10000]).unwrap();
        let target = dir.path().join("modified.3ds");
        let err = build_cci_modified(&root, &target, CryptoMode::NoCrypto).unwrap_err();
        assert!(err.to_string().contains("save area"), "{err}");
        assert!(!target.exists());
    }

    #[test]
    fn partition_missing_from_the_manifest_is_refused() {
        let (dir, _image, root) = extracted_cci(&CciSpec::sample(&dummy_keys()));
        let path = root.join(crate::project::MANIFEST);
        let mut manifest =
            crate::project::Manifest::from_toml(&std::fs::read_to_string(&path).unwrap()).unwrap();
        manifest.content.retain(|part| part.index != 7);
        std::fs::write(&path, manifest.to_toml()).unwrap();
        let target = dir.path().join("x.3ds");
        let project = load_project(&root);
        let identical = build_cci_file(
            &project,
            false,
            &dummy_keys(),
            &target,
            &[],
            false,
            &Cancel::default(),
        );
        let modified = build_cci_modified(&root, &target, CryptoMode::NoCrypto);
        for result in [identical, modified] {
            let err = result.unwrap_err();
            assert!(err.to_string().contains("partition 7"), "{err}");
        }
        assert!(!target.exists());
    }

    #[test]
    fn growth_past_the_media_size_is_refused() {
        let mut spec = CciSpec::sample(&dummy_keys());
        let used = NcsdHeader::parse(&build_cci(&spec)[..0x4000])
            .unwrap()
            .used_end();
        spec.media_blocks = (used / 0x200) as u32 + 1;
        spec.writable_region = spec.media_blocks;
        let (dir, _image, root) = extracted_cci(&spec);
        std::fs::write(root.join("0000/romfs/a.txt"), vec![0x42; 0x10000]).unwrap();
        let target = dir.path().join("modified.3ds");
        let err = build_cci_modified(&root, &target, CryptoMode::NoCrypto).unwrap_err();
        assert!(err.to_string().contains("more than the card"), "{err}");
        assert!(!target.exists());
    }

    fn cia_from_cci(
        root: &std::path::Path,
        target: &std::path::Path,
        mode: Option<CryptoMode>,
        keys: &KeySet,
    ) -> BuildSummary {
        build_cia_from_project(
            &load_project(root),
            mode,
            keys,
            target,
            &[],
            false,
            &Cancel::default(),
        )
        .unwrap()
    }

    #[test]
    fn cci_project_builds_an_installable_cia() {
        let (dir, image, root) = extracted_cci(&CciSpec::sample(&dummy_keys()));
        let target = dir.path().join("x.cia");
        let summary = cia_from_cci(&root, &target, None, &dummy_keys());
        assert_eq!(summary.broken_signatures, ["ticket", "TMD"]);
        let cia = CiaReader::open(FileSource::open(&target).unwrap()).unwrap();
        let indices: Vec<u16> = cia.tmd().contents.iter().map(|c| c.index).collect();
        assert_eq!(indices, [0, 1]);
        let media_id = NcsdHeader::parse(&image[..0x4000]).unwrap().media_id;
        assert_eq!(cia.tmd().title_id, media_id);
        let report = crate::verify::verify_cia(&cia, &dummy_keys(), &Cancel::default()).unwrap();
        assert!(report.ok(), "{:?}", report.findings);
        let status = |name: &str| {
            report
                .signatures
                .iter()
                .find(|c| c.object == name)
                .map(|c| c.status.to_string())
                .unwrap_or_default()
        };
        assert!(
            status("ticket").starts_with("invalid"),
            "{}",
            status("ticket")
        );
        assert!(status("TMD").starts_with("invalid"), "{}", status("TMD"));
    }

    #[test]
    fn non_update_partition_7_is_kept_in_the_cia() {
        let keys = dummy_keys();
        let mut spec = CciSpec::sample(&keys);
        let not_update = crate::test_support::ncch::NcchSpec {
            partition_id: 0x1810_0000_00AB_C000,
            ..crate::test_support::ncch::NcchSpec::sample_cfa_with_romfs()
        };
        spec.partitions[2].1 = build_ncch_spec(&not_update, &keys);
        let (dir, _image, root) = extracted_cci(&spec);
        let target = dir.path().join("x.cia");
        cia_from_cci(&root, &target, Some(CryptoMode::NoCrypto), &KeySet::new());
        let cia = CiaReader::open(FileSource::open(&target).unwrap()).unwrap();
        let indices: Vec<u16> = cia.tmd().contents.iter().map(|c| c.index).collect();
        assert_eq!(indices, [0, 1, 7]);
    }

    #[test]
    fn cia_from_cci_refuses_an_icon_that_is_no_smdh() {
        for size in [0x100usize, 0x36C1] {
            let (dir, _image, root) = extracted_cci(&CciSpec::sample(&dummy_keys()));
            std::fs::write(root.join("0000/exefs/icon.bin"), vec![0x66; size]).unwrap();
            let target = dir.path().join("x.cia");
            let err = build_cia_from_project(
                &load_project(&root),
                Some(CryptoMode::NoCrypto),
                &KeySet::new(),
                &target,
                &[],
                false,
                &Cancel::default(),
            )
            .unwrap_err();
            let text = err.to_string();
            assert!(
                text.contains("0000/exefs/icon.bin") && text.contains("SMDH"),
                "{size:#x}: {text}"
            );
            assert!(!target.exists());
        }
    }

    #[test]
    fn no_crypto_cia_from_cci_needs_no_keys() {
        let (dir, _image, root) = extracted_cci(&CciSpec::sample(&dummy_keys()));
        let target = dir.path().join("x.cia");
        cia_from_cci(&root, &target, Some(CryptoMode::NoCrypto), &KeySet::new());
        let cia = CiaReader::open(FileSource::open(&target).unwrap()).unwrap();
        let report = crate::verify::verify_cia(&cia, &KeySet::new(), &Cancel::default()).unwrap();
        assert!(
            report.ok() && report.skipped() == 0,
            "{:?}",
            report.findings
        );
    }

    fn cci_from(
        root: &std::path::Path,
        target: &std::path::Path,
        mode: Option<CryptoMode>,
        keys: &KeySet,
    ) -> Result<BuildSummary, BuildError> {
        build_cci_from_cia_project(
            &load_project(root),
            mode,
            keys,
            target,
            &[],
            false,
            &Cancel::default(),
        )
    }

    /// The bytes of `partition` of the CCI at `path`.
    fn partition_bytes(path: &std::path::Path, index: u8) -> Vec<u8> {
        let image = std::fs::read(path).unwrap();
        let header = NcsdHeader::parse(&image[..0x4000]).unwrap();
        let p = header.partitions[usize::from(index)].unwrap();
        image[p.offset as usize..(p.offset + p.size) as usize].to_vec()
    }

    #[test]
    fn cia_project_builds_a_cci() {
        let keys = dummy_keys();
        let spec = CiaSpec::sample_with_romfs(&keys, true);
        let (dir, _cia, root) = extracted(spec.clone());
        let target = dir.path().join("x.cci");
        let summary = cci_from(&root, &target, None, &keys).unwrap();
        assert_eq!(summary.broken_signatures, ["NCSD header"]);
        let image = std::fs::read(&target).unwrap();
        let cci = CciReader::open(&image[..]).unwrap();
        let indices: Vec<u8> = cci.partitions().iter().map(|p| p.index).collect();
        assert_eq!(indices, [0, 1]);
        let ncch = &spec.contents[0].data;
        assert!(partition_bytes(&target, 0)[..ncch.len()] == ncch[..]);
        let report = crate::verify::verify_cci(&cci, &keys, &Cancel::default()).unwrap();
        assert!(report.ok(), "{:?}", report.findings);
        let ncsd = report
            .signatures
            .iter()
            .find(|c| c.object == "NCSD header")
            .unwrap();
        assert_eq!(
            ncsd.status,
            crate::reader::signatures::SignatureStatus::Invalid
        );
    }

    #[test]
    fn no_crypto_cci_from_cia_needs_no_keys() {
        let (dir, _cia, root) = extracted(CiaSpec::sample_with_romfs(&dummy_keys(), true));
        let target = dir.path().join("x.cci");
        cci_from(&root, &target, Some(CryptoMode::NoCrypto), &KeySet::new()).unwrap();
        let image = std::fs::read(&target).unwrap();
        let cci = CciReader::open(&image[..]).unwrap();
        let report = crate::verify::verify_cci(&cci, &KeySet::new(), &Cancel::default()).unwrap();
        assert!(
            report.ok() && report.skipped() == 0,
            "{:?}",
            report.findings
        );
    }

    #[test]
    fn update_cia_is_refused() {
        let keys = dummy_keys();
        let mut spec = CiaSpec::sample_with_romfs(&keys, true);
        spec.ticket.title_id = 0x0004_000E_00AB_C000;
        let (dir, _cia, root) = extracted(spec);
        let target = dir.path().join("x.cci");
        let err = cci_from(&root, &target, None, &keys).unwrap_err();
        assert!(matches!(err, BuildError::Invalid(_)), "{err:?}");
        assert!(err.to_string().contains("update"), "{err}");
        assert!(!target.exists());
    }

    #[test]
    fn mismatching_manual_id_is_refused() {
        let keys = dummy_keys();
        let mut spec = CiaSpec::sample_with_romfs(&keys, true);
        let manual = crate::test_support::ncch::NcchSpec {
            partition_id: 0x0006_0000_00AB_C000,
            ..NcchSpec::sample_cfa_with_romfs()
        };
        spec.contents[1].data = build_ncch_spec(&manual, &keys);
        let (dir, _cia, root) = extracted(spec);
        let target = dir.path().join("x.cci");
        let err = cci_from(&root, &target, None, &keys).unwrap_err();
        assert!(err.to_string().contains("content 0001"), "{err}");
        assert!(!target.exists());
    }

    #[test]
    fn cci_with_broken_initial_data_is_a_finding() {
        let (dir, _cia, root) = extracted(CiaSpec::sample_with_romfs(&dummy_keys(), true));
        let target = dir.path().join("x.cci");
        cci_from(&root, &target, Some(CryptoMode::NoCrypto), &KeySet::new()).unwrap();
        let mut image = std::fs::read(&target).unwrap();
        let verify = |image: &[u8]| {
            let cci = CciReader::open(image).unwrap();
            crate::verify::verify_cci(&cci, &KeySet::new(), &Cancel::default()).unwrap()
        };
        let report = verify(&image);
        assert!(
            report
                .hashes
                .iter()
                .any(|(name, outcome)| name == "initial data"
                    && *outcome == crate::reader::CheckOutcome::Good),
            "{:?}",
            report.hashes
        );
        image[0x1025] ^= 1;
        let report = verify(&image);
        assert_eq!(report.findings.len(), 1, "{:?}", report.findings);
        assert_eq!(report.findings[0].kind, crate::verify::FindingKind::Hash);
    }

    #[test]
    fn card_ids_come_from_partition_0s_partition_id() {
        let keys = dummy_keys();
        let mut spec = CiaSpec::sample_with_romfs(&keys, true);
        // program ID differs from the partition ID; makerom keys the card on the partition ID
        let game = NcchSpec {
            program_id: 0x0004_0000_00AB_CFFF,
            ..NcchSpec::sample_cxi_with_romfs(true)
        };
        spec.contents[0].data = build_ncch_spec(&game, &keys);
        let (dir, _cia, root) = extracted(spec);
        let target = dir.path().join("x.cci");
        cci_from(&root, &target, Some(CryptoMode::NoCrypto), &KeySet::new()).unwrap();
        let image = std::fs::read(&target).unwrap();
        let header = NcsdHeader::parse(&image[..0x4000]).unwrap();
        assert_eq!(header.media_id, 0x0004_0000_00AB_C000);
        assert_eq!(
            &image[0x1000..0x1008],
            &0x0004_0000_00AB_C000u64.to_le_bytes()
        );
    }

    #[test]
    fn cci_from_cia_is_deterministic() {
        let (dir, _cia, root) = extracted(CiaSpec::sample_with_romfs(&dummy_keys(), true));
        let (a, b) = (dir.path().join("a.cci"), dir.path().join("b.cci"));
        cci_from(&root, &a, Some(CryptoMode::NoCrypto), &KeySet::new()).unwrap();
        cci_from(&root, &b, Some(CryptoMode::NoCrypto), &KeySet::new()).unwrap();
        assert!(std::fs::read(&a).unwrap() == std::fs::read(&b).unwrap());
    }

    #[test]
    fn cci_round_trip_keeps_the_partitions() {
        let keys = dummy_keys();
        let (dir, image, root) = extracted_cci(&CciSpec::sample(&keys));
        let cia = dir.path().join("x.cia");
        cia_from_cci(&root, &cia, None, &keys);
        let cia_root = dir.path().join("cia-project");
        extract_cia(
            &CiaReader::open(FileSource::open(&cia).unwrap()).unwrap(),
            &keys,
            "x.cia",
            &cia_root,
            &[],
            false,
            &Cancel::default(),
        )
        .unwrap();
        let target = dir.path().join("back.cci");
        cci_from(&cia_root, &target, None, &keys).unwrap();
        let (before, after) = (
            NcsdHeader::parse(&image[..0x4000]).unwrap(),
            NcsdHeader::parse(&std::fs::read(&target).unwrap()[..0x4000]).unwrap(),
        );
        for index in [0usize, 1] {
            assert_eq!(
                after.partitions[index], before.partitions[index],
                "partition {index}"
            );
            let p = before.partitions[index].unwrap();
            assert!(
                partition_bytes(&target, index as u8)
                    == image[p.offset as usize..(p.offset + p.size) as usize],
                "partition {index} bytes"
            );
        }
        assert!(after.partitions[7].is_none());
        assert_eq!(after.media_id, before.media_id);
    }

    #[test]
    fn changed_during_build_message_fits_build_and_exports() {
        let err = BuildError::ChangedDuringBuild {
            path: "0000/exefs/icon.bin".to_string(),
        };
        assert_eq!(
            err.to_string(),
            "0000/exefs/icon.bin changed during the run; nothing was written, run the command again"
        );
    }

    #[test]
    fn file_changed_after_load_fails_and_names_the_file() {
        let (dir, _cia, root) = edited();
        let project = LoadedProject::load(&root, &Cancel::default()).unwrap();
        std::fs::write(root.join("0000/exefs/icon.bin"), vec![0x55; 0x36C0]).unwrap();
        let target = dir.path().join("modified.cia");
        let result = build_modified_cia(
            &project,
            CryptoMode::NoCrypto,
            &KeySet::new(),
            &target,
            &[],
            false,
            &Cancel::default(),
        );
        assert!(
            matches!(result, Err(BuildError::ChangedDuringBuild { ref path }) if path == "0000/exefs/icon.bin"),
            "{result:?}"
        );
        assert!(!target.exists());
    }

    #[test]
    fn unchanged_romfs_edited_after_load_is_not_called_a_bug() {
        let (dir, _cia, root) = edited();
        let project = LoadedProject::load(&root, &Cancel::default()).unwrap();
        let file = root
            .join("0001/romfs")
            .join(&project.romfs[1].as_ref().unwrap().files[0].path);
        let mut bytes = std::fs::read(&file).unwrap();
        bytes[0] ^= 1;
        std::fs::write(&file, bytes).unwrap();
        let target = dir.path().join("modified.cia");
        let result = build_modified_cia(
            &project,
            CryptoMode::NoCrypto,
            &KeySet::new(),
            &target,
            &[],
            false,
            &Cancel::default(),
        );
        assert!(
            matches!(result, Err(BuildError::ChangedDuringBuild { .. })),
            "{result:?}"
        );
        assert!(!target.exists());
    }

    #[test]
    fn cancel_during_the_write_pass_leaves_no_output() {
        let (dir, _cia, root) = edited();
        let project = LoadedProject::load(&root, &Cancel::default()).unwrap();
        let target = dir.path().join("modified.cia");
        let cancel = Cancel::default();
        let trigger = cancel.clone();
        let result = build_modified_cia_with_hook(
            &project,
            CryptoMode::NoCrypto,
            &KeySet::new(),
            &target,
            &[],
            false,
            &cancel,
            &mut || trigger.cancel(),
        );
        assert!(matches!(result, Err(BuildError::Cancelled)), "{result:?}");
        assert!(!target.exists());
    }

    #[test]
    fn broken_signatures_are_named() {
        let (dir, _cia, root) = extracted(CiaSpec::sample_with_romfs(&dummy_keys(), false));
        std::fs::write(root.join("0000/romfs/a.txt"), b"changed").unwrap();
        let target = dir.path().join("modified.cia");
        let summary =
            build_modified(&root, &target, CryptoMode::KeepCrypto, &dummy_keys()).unwrap();
        assert_eq!(
            summary.broken_signatures,
            ["TMD", "content 0000 NCCH header"]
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

    const SEED_NAME: KeyName = KeyName::Seed {
        title_id: 0x0004_0000_00AB_C000,
    };

    /// [`CiaSpec::sample_with_romfs`] whose content 0 uses seed crypto.
    fn seeded_spec() -> CiaSpec {
        let keys = dummy_keys();
        let mut spec = CiaSpec::sample_with_romfs(&keys, false);
        let mut cxi = NcchSpec::sample_cxi_with_romfs(false);
        cxi.other_flags = 0x20;
        cxi.seed = Some(SAMPLE_SEED);
        spec.contents[0].data = build_ncch_spec(&cxi, &keys);
        spec
    }

    /// [`CiaSpec::sample_with_romfs`] whose content 0 uses the (application) fixed key.
    fn fixed_key_spec() -> CiaSpec {
        let keys = dummy_keys();
        let mut spec = CiaSpec::sample_with_romfs(&keys, false);
        let mut cxi = NcchSpec::sample_cxi_with_romfs(false);
        cxi.other_flags = 0x01;
        spec.contents[0].data = build_ncch_spec(&cxi, &keys);
        spec
    }

    fn content0_flags(path: &std::path::Path) -> u8 {
        let cia = CiaReader::open(FileSource::open(path).unwrap()).unwrap();
        let content = cia.contents()[0].clone();
        let ncch = cia.ncch(&content, &dummy_keys()).unwrap();
        ncch.header().flags[7]
    }

    #[test]
    fn seeded_cia_roundtrips() {
        roundtrip(seeded_spec());
        roundtrip(fixed_key_spec());
    }

    #[test]
    fn seeded_cia_without_seed_writes_nothing() {
        let cia = build_sample_cia(&seeded_spec(), &dummy_keys());
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        let err = extract_cia(
            &CiaReader::open(&cia[..]).unwrap(),
            &dummy_keys_without(&[SEED_NAME]),
            "sample.cia",
            &root,
            &[],
            false,
            &Cancel::default(),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("seed for 0004000000ABC000"),
            "{err}"
        );
        assert!(!root.exists());
    }

    #[test]
    fn verify_locks_a_seeded_content_without_seed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("seeded.cia");
        std::fs::write(&path, build_sample_cia(&seeded_spec(), &dummy_keys())).unwrap();
        let report = verify_file(&path, &dummy_keys_without(&[SEED_NAME]));
        assert!(report.ok(), "{:?}", report.findings);
        assert!(report.skipped() > 0);
        assert!(report.hashes.iter().any(|(_, outcome)| matches!(
            outcome,
            crate::reader::CheckOutcome::Locked { missing } if missing.contains(&SEED_NAME)
        )));
        let full = verify_file(&path, &dummy_keys());
        assert!(full.ok() && full.skipped() == 0, "{:?}", full.findings);
    }

    /// A seeded project with one RomFS edit.
    fn edited_seeded() -> (tempfile::TempDir, PathBuf) {
        let (dir, _cia, root) = extracted(seeded_spec());
        std::fs::write(root.join("0000/romfs/a.txt"), b"a seeded greeting").unwrap();
        (dir, root)
    }

    #[test]
    fn modified_seeded_title_builds_unencrypted() {
        let (dir, root) = edited_seeded();
        let target = dir.path().join("plain.cia");
        build_modified(&root, &target, CryptoMode::NoCrypto, &KeySet::new()).unwrap();
        let flags = content0_flags(&target);
        assert_eq!(flags & 0x21, 0, "{flags:#x}");
        assert_ne!(flags & 0x04, 0, "{flags:#x}");
        let report = verify_file(&target, &KeySet::new());
        assert!(
            report.ok() && report.skipped() == 0,
            "{:?}",
            report.findings
        );
    }

    #[test]
    fn keep_crypto_keeps_the_seed() {
        let (dir, root) = edited_seeded();
        let target = dir.path().join("encrypted.cia");
        build_modified(&root, &target, CryptoMode::KeepCrypto, &dummy_keys()).unwrap();
        assert_ne!(content0_flags(&target) & 0x20, 0);
        let report = verify_file(&target, &dummy_keys());
        assert!(
            report.ok() && report.skipped() == 0,
            "{:?}",
            report.findings
        );
        let without = verify_file(&target, &dummy_keys_without(&[SEED_NAME]));
        assert!(
            without.ok() && without.skipped() > 0,
            "{:?}",
            without.findings
        );
    }

    const DLC_ID: u64 = 0x0004_008C_00AB_C000;

    /// A DLC CIA: one small CFA per TMD index in `indices`, `included` of them in the CIA.
    fn dlc_spec(indices: &[u16], included: &[u16]) -> CiaSpec {
        let keys = dummy_keys();
        let mut spec = CiaSpec::sample(&keys);
        spec.ticket.title_id = DLC_ID;
        spec.meta = None;
        spec.save_data_size = 0;
        spec.contents = indices
            .iter()
            .map(|&index| {
                let mut cfa = NcchSpec::sample_cfa_with_romfs();
                cfa.partition_id = DLC_ID;
                cfa.program_id = DLC_ID;
                crate::test_support::cia::CiaContentSpec {
                    index,
                    id: u32::from(index) + 0x10,
                    data: build_ncch_spec(&cfa, &keys),
                    encrypted: true,
                    tmd_encrypted_flag: None,
                }
            })
            .collect();
        spec.included = included.to_vec();
        spec
    }

    #[test]
    fn dlc_with_missing_contents_roundtrips() {
        let spec = dlc_spec(&[0, 1, 2, 5, 9], &[0, 1, 5, 9]);
        let (dir, _cia, root) = extracted(spec.clone());
        let mut folders: Vec<String> = std::fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.len() == 4 && name.chars().all(|c| c.is_ascii_hexdigit()))
            .collect();
        folders.sort();
        assert_eq!(folders, ["0000", "0001", "0005", "0009"]);
        roundtrip(spec.clone());
        let path = dir.path().join("dlc.cia");
        std::fs::write(&path, build_sample_cia(&spec, &dummy_keys())).unwrap();
        let report = verify_file(&path, &dummy_keys());
        assert!(
            report.ok() && report.skipped() == 0,
            "{:?}",
            report.findings
        );

        // a content the CIA does not carry cannot be added by editing the manifest
        let manifest_path = root.join(crate::project::MANIFEST);
        let mut manifest =
            crate::project::Manifest::from_toml(&std::fs::read_to_string(&manifest_path).unwrap())
                .unwrap();
        let mut added = manifest.content[1].clone();
        added.index = 2;
        added.folder = "0002".into();
        manifest.content.insert(2, added);
        std::fs::write(&manifest_path, manifest.to_toml()).unwrap();
        let err = LoadedProject::load(&root, &Cancel::default())
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("content 0002") && err.contains("not in the original CIA"),
            "{err}"
        );
    }

    #[test]
    fn dlc_with_many_contents_roundtrips() {
        let indices: Vec<u16> = (0..40).collect();
        roundtrip(dlc_spec(&indices, &indices));
    }

    /// [`dummy_keys`] with a seed for the sample title that does not belong to it.
    fn wrong_seed_keys() -> KeySet {
        let mut keys = dummy_keys();
        keys.insert(SEED_NAME, AesKey::from_bytes([0x11; 16]))
            .unwrap();
        keys
    }

    #[test]
    fn verify_reports_a_wrong_seed_as_locked() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("seeded.cia");
        std::fs::write(&path, build_sample_cia(&seeded_spec(), &dummy_keys())).unwrap();
        let report = verify_file(&path, &wrong_seed_keys());
        assert!(report.ok(), "{:?}", report.findings);
        assert!(report.skipped() > 0);
        assert!(report.hashes.iter().any(|(_, outcome)| {
            outcome
                .to_string()
                .contains("seed for 0004000000ABC000 does not belong")
        }));
        assert!(
            report
                .hashes
                .iter()
                .any(|(name, outcome)| name.contains("ExHeader")
                    && *outcome == crate::reader::CheckOutcome::Good)
        );
    }

    #[test]
    fn wrong_seed_extracts_and_builds_nothing() {
        let cia = build_sample_cia(&seeded_spec(), &dummy_keys());
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("wrong");
        let err = extract_cia(
            &CiaReader::open(&cia[..]).unwrap(),
            &wrong_seed_keys(),
            "sample.cia",
            &root,
            &[],
            false,
            &Cancel::default(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("does not belong"), "{err}");
        assert!(!root.exists());

        let (dir, root) = edited_seeded();
        let target = dir.path().join("encrypted.cia");
        let err =
            build_modified(&root, &target, CryptoMode::KeepCrypto, &wrong_seed_keys()).unwrap_err();
        assert!(err.to_string().contains("does not belong"), "{err}");
        assert!(!target.exists());
    }

    #[test]
    fn only_encrypted_projects_need_keys() {
        let (_dir, _cia, root) = extracted(CiaSpec::sample_with_romfs(&dummy_keys(), false));
        assert!(
            LoadedProject::load(&root, &Cancel::default())
                .unwrap()
                .needs_keys()
        );
        for other_flags in [0x04, 0x01] {
            let spec = NcchSpec {
                other_flags,
                ..NcchSpec::sample_cxi_with_romfs(false)
            };
            let (_dir, root) = extracted_ncch(&build_ncch_spec(&spec, &dummy_keys()));
            let project = LoadedProject::load(&root, &Cancel::default()).unwrap();
            assert!(!project.needs_keys(), "{other_flags:#x}");
        }
        let (_dir, root) = extracted_ncch(&build_ncch_spec(
            &NcchSpec::sample_cxi_with_romfs(false),
            &dummy_keys(),
        ));
        assert!(
            LoadedProject::load(&root, &Cancel::default())
                .unwrap()
                .needs_keys()
        );
    }

    fn ncch_as_cia(ncch: &[u8]) -> (tempfile::TempDir, PathBuf, crate::verify::VerifyReport) {
        let (dir, root) = extracted_ncch(ncch);
        let project = LoadedProject::load(&root, &Cancel::default()).unwrap();
        let target = dir.path().join("out.cia");
        crate::build::convert::build_cia_from_project(
            &project,
            Some(CryptoMode::NoCrypto),
            &KeySet::new(),
            &target,
            &[],
            false,
            &Cancel::default(),
        )
        .unwrap();
        let report = verify_file(&target, &KeySet::new());
        (dir, target, report)
    }

    #[test]
    fn ncch_project_builds_as_cia() {
        let ncch = build_ncch_spec(&NcchSpec::sample_cxi_with_romfs(false), &dummy_keys());
        let (_dir, target, report) = ncch_as_cia(&ncch);
        assert!(
            report.ok() && report.skipped() == 0,
            "{:?}",
            report.findings
        );
        let cia = CiaReader::open(FileSource::open(&target).unwrap()).unwrap();
        assert_eq!(cia.tmd().title_id, 0x0004_0000_00AB_C000);
        assert_eq!(cia.tmd().contents.len(), 1);
        assert_eq!(cia.tmd().contents[0].index, 0);
        assert!(cia.layout().meta_offset.is_some());
    }

    #[test]
    fn cfa_project_builds_as_cia_without_meta() {
        let ncch = build_ncch_spec(&NcchSpec::sample_cfa_with_romfs(), &dummy_keys());
        let (_dir, target, report) = ncch_as_cia(&ncch);
        assert!(report.ok(), "{:?}", report.findings);
        let cia = CiaReader::open(FileSource::open(&target).unwrap()).unwrap();
        assert!(cia.layout().meta_offset.is_none());
    }

    #[test]
    fn ncch_as_cia_takes_the_remaster_version() {
        let mut spec = NcchSpec::sample_cxi_with_romfs(false);
        let exheader = spec.exheader.as_mut().unwrap();
        exheader[0x0E..0x10].copy_from_slice(&3u16.to_le_bytes());
        let (_dir, target, report) = ncch_as_cia(&build_ncch_spec(&spec, &dummy_keys()));
        assert!(report.ok(), "{:?}", report.findings);
        let cia = CiaReader::open(FileSource::open(&target).unwrap()).unwrap();
        assert_eq!(cia.tmd().title_version, 3 << 10);
        let cfa = build_ncch_spec(&NcchSpec::sample_cfa_with_romfs(), &dummy_keys());
        let (_dir, target, _) = ncch_as_cia(&cfa);
        let cia = CiaReader::open(FileSource::open(&target).unwrap()).unwrap();
        assert_eq!(cia.tmd().title_version, 0);
    }

    #[test]
    fn is_inside_sees_through_dotdot_after_a_missing_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("pin");
        std::fs::create_dir_all(root.join(".citrus")).unwrap();
        assert!(is_inside(
            &root,
            &dir.path().join("nothere/../pin/.citrus/ticket.bin")
        ));
        assert!(!is_inside(&root, &dir.path().join("pin/../elsewhere.cia")));
    }

    #[test]
    fn a_modified_ncch_as_cia_names_its_broken_ncch_signature() {
        let ncch = build_ncch_spec(&NcchSpec::sample_cxi_with_romfs(false), &dummy_keys());
        let (dir, root) = extracted_ncch(&ncch);
        std::fs::write(root.join("0000/romfs/a.txt"), b"changed").unwrap();
        let project = LoadedProject::load(&root, &Cancel::default()).unwrap();
        let summary = crate::build::convert::build_cia_from_project(
            &project,
            Some(CryptoMode::NoCrypto),
            &KeySet::new(),
            &dir.path().join("out.cia"),
            &[],
            false,
            &Cancel::default(),
        )
        .unwrap();
        assert!(
            summary
                .broken_signatures
                .iter()
                .any(|s| s == "content 0000 NCCH header"),
            "{:?}",
            summary.broken_signatures
        );
    }
}
