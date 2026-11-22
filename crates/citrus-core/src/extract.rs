//! `extract`: a CIA into a verified project folder.
//!
//! Order of work: preflight every content (keys, crypto) before anything is created; then write
//! into a temporary folder while checking every hash and every gap, and commit the folder only
//! at the end. Any error, a cancel or a panic leaves nothing behind.

use std::io;
use std::ops::Range;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::error::{ReadError, names};
use crate::formats::FormatError;
use crate::formats::blz::{MAX_CODE, MAX_COMPRESSED_CODE, blz_decompress};
use crate::formats::cia::{CIA_HEADER_LEN, CiaContent};
use crate::formats::exefs::EXEFS_HEADER_LEN;
use crate::formats::exheader::ExHeader;
use crate::formats::ivfc::MASTER_HASH_OFFSET;
use crate::formats::ncsd::CCI_HEADER_LEN;
use crate::formats::romfs::{MAX_ROMFS_META, RomFsHeader, RomFsTree};
use crate::io::{CHUNK_LEN, ReadAt, Window, copy_range, read_bounded};
use crate::keys::{KeyName, KeySet};
use crate::output::{Cancel, DirWriter, OutputError};
use crate::project::{
    Blob, CCI_TAIL_FILE, CciPart, CiaPart, Container, ContentPart, ExeFsFilePart, ExeFsPart,
    MANIFEST, Manifest, NcchPart, RomFsFilePart, RomFsIndex, RomFsPart, SCHEMA, Source,
    content_folder, exefs_file_name, gaps,
};
use crate::reader::cia::{CERT_CHAIN_CAP, META_CAP, TICKET_CAP, TMD_CAP};
use crate::reader::ivfc::{MAX_HASH_LEVEL, verify_ivfc};
use crate::reader::{CciReader, CheckOutcome, CiaReader, NcchReader, check_ncch};

const ROMFS_HEADER_LEN: u64 = 0x28;

/// Why `extract` stopped. Nothing was written when it returns one.
#[derive(Debug, thiserror::Error)]
pub enum ExtractError {
    #[error(transparent)]
    Read(#[from] ReadError),
    #[error(transparent)]
    Output(#[from] OutputError),
    #[error("content {index:04x}: {source}")]
    InContent {
        index: u16,
        source: Box<ExtractError>,
    },
    #[error("partition {index}: {source}")]
    InPartition {
        index: u8,
        source: Box<ExtractError>,
    },
    #[error(
        "FIRM section {index} hash does not match{}",
        crate::standalone::FIRM_TYPE_HINT
    )]
    FirmSectionHash { index: usize },
    #[error("{region} hash does not match{}", suspect_hint(suspect))]
    CheckFailed {
        region: String,
        suspect: Vec<KeyName>,
    },
    #[error("{what} contains non-zero padding, which this version cannot keep")]
    NonZeroPadding { what: &'static str },
    #[error("the CIA has {bytes} bytes after its last section, which this version cannot keep")]
    TrailingData { bytes: u64 },
    #[error(
        "the NCCH file has {bytes} bytes after the NCCH that are not all zero, which this version cannot keep"
    )]
    NcchTrailingData { bytes: u64 },
    #[error(
        "the CCI's {region} ({bytes} bytes) is not all {fill:#04x}, which this version cannot keep"
    )]
    CciFill {
        region: String,
        bytes: u64,
        fill: u8,
    },
    #[error("the input changed while it was being extracted")]
    SourceChanged,
    #[error("cancelled")]
    Cancelled,
}

fn suspect_hint(suspect: &[KeyName]) -> String {
    if suspect.is_empty() {
        String::new()
    } else {
        format!("; check {} or the file is damaged", names(suspect))
    }
}

impl From<FormatError> for ExtractError {
    fn from(err: FormatError) -> ExtractError {
        ExtractError::Read(err.into())
    }
}

/// What `extract` wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtractSummary {
    pub contents: usize,
    pub files: usize,
    pub bytes: u64,
}

/// Lowercase hex of a SHA-256.
pub(crate) fn hex(hash: &[u8; 32]) -> String {
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

/// The project writer plus the counters of the summary.
pub(crate) struct Out<'a> {
    pub(crate) writer: DirWriter,
    pub(crate) cancel: &'a Cancel,
    pub(crate) files: usize,
    pub(crate) bytes: u64,
}

impl<'a> Out<'a> {
    pub(crate) fn new(writer: DirWriter, cancel: &'a Cancel) -> Out<'a> {
        Out {
            writer,
            cancel,
            files: 0,
            bytes: 0,
        }
    }

    pub(crate) fn check_cancel(&self) -> Result<(), ExtractError> {
        if self.cancel.is_cancelled() {
            Err(ExtractError::Cancelled)
        } else {
            Ok(())
        }
    }

    fn output_error(&self, err: OutputError) -> ExtractError {
        if self.cancel.is_cancelled() {
            ExtractError::Cancelled
        } else {
            ExtractError::Output(err)
        }
    }

    pub(crate) fn dir(&mut self, rel: &str) -> Result<(), ExtractError> {
        self.writer
            .create_dir(Path::new(rel))
            .map_err(|err| self.output_error(err))
    }

    /// Writes `data` to `rel` and returns its blob record.
    pub(crate) fn bytes(&mut self, rel: &str, data: &[u8]) -> Result<Blob, ExtractError> {
        self.check_cancel()?;
        self.writer
            .write_file(Path::new(rel), |w| w.write_all(data))
            .map_err(|err| self.output_error(err))?;
        self.files += 1;
        self.bytes += data.len() as u64;
        Ok(Blob {
            file: rel.to_string(),
            sha256: hex(&Sha256::digest(data).into()),
        })
    }

    /// Streams `len` bytes at `offset` of `source` to `rel` and returns their SHA-256.
    fn copy<S: ReadAt + ?Sized>(
        &mut self,
        rel: &str,
        source: &S,
        offset: u64,
        len: u64,
    ) -> Result<[u8; 32], ExtractError> {
        self.check_cancel()?;
        let mut hash = [0u8; 32];
        let cancel = self.cancel;
        let source = Recording {
            inner: source,
            error: std::cell::RefCell::new(None),
        };
        let written = self.writer.write_file(Path::new(rel), |w| {
            hash = copy_range(&source, offset, len, w, cancel)?;
            Ok(())
        });
        if let Err(err) = written {
            if let Some((kind, message)) = source.error.take() {
                if !self.cancel.is_cancelled() {
                    return Err(ReadError::Io {
                        what: "input",
                        source: io::Error::new(kind, message),
                    }
                    .into());
                }
            }
            return Err(self.output_error(err));
        }
        self.files += 1;
        self.bytes += len;
        Ok(hash)
    }

    pub(crate) fn copy_blob<S: ReadAt + ?Sized>(
        &mut self,
        rel: &str,
        source: &S,
    ) -> Result<Blob, ExtractError> {
        let hash = self.copy(rel, source, 0, source.len())?;
        Ok(Blob {
            file: rel.to_string(),
            sha256: hex(&hash),
        })
    }
}

/// Passes reads through and remembers the first failure, so a failed copy can tell a read error
/// from a write error.
struct Recording<'a, S: ?Sized> {
    inner: &'a S,
    error: std::cell::RefCell<Option<(io::ErrorKind, String)>>,
}

impl<S: ReadAt + ?Sized> ReadAt for Recording<'_, S> {
    fn len(&self) -> u64 {
        self.inner.len()
    }

    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        self.inner.read_exact_at(offset, buf).inspect_err(|err| {
            self.error
                .borrow_mut()
                .get_or_insert_with(|| (err.kind(), err.to_string()));
        })
    }
}

/// SHA-256 of the `len` bytes at `offset`, cancellable.
fn hash_range<S: ReadAt + ?Sized>(
    source: &S,
    offset: u64,
    len: u64,
    cancel: &Cancel,
) -> Result<[u8; 32], ExtractError> {
    copy_range(source, offset, len, &mut io::sink(), cancel).map_err(|source| {
        if cancel.is_cancelled() {
            ExtractError::Cancelled
        } else {
            ReadError::Io {
                what: "input",
                source,
            }
            .into()
        }
    })
}

/// Fails with `NonZeroPadding { what }` unless every byte of `ranges` in `source` is zero.
fn require_zero<S: ReadAt + ?Sized>(
    source: &S,
    ranges: &[Range<u64>],
    what: &'static str,
    cancel: &Cancel,
) -> Result<(), ExtractError> {
    let mut buf = vec![0u8; CHUNK_LEN];
    for range in ranges {
        let mut at = range.start;
        while at < range.end {
            if cancel.is_cancelled() {
                return Err(ExtractError::Cancelled);
            }
            let n = (range.end - at).min(CHUNK_LEN as u64) as usize;
            source
                .read_exact_at(at, &mut buf[..n])
                .map_err(|source| ReadError::Io { what, source })?;
            if buf[..n].iter().any(|&b| b != 0) {
                return Err(ExtractError::NonZeroPadding { what });
            }
            at += n as u64;
        }
    }
    Ok(())
}

fn span(offset: u64, len: u64) -> Range<u64> {
    offset..offset.saturating_add(len)
}

/// Unpacks `cia` into a new project folder at `target`. `source_name` is the input's file name
/// for the manifest; `inputs` are protected from being replaced. Nothing appears at `target`
/// unless every check passed.
pub fn extract_cia<S: ReadAt>(
    cia: &CiaReader<S>,
    keys: &KeySet,
    source_name: &str,
    target: &Path,
    inputs: &[&Path],
    force: bool,
    cancel: &Cancel,
) -> Result<ExtractSummary, ExtractError> {
    for content in cia.contents() {
        preflight(cia, content, keys).map_err(|err| in_content(content, err))?;
    }
    let source = cia.source();
    let source_sha = hash_range(source, 0, source.len(), cancel)?;
    let mut out = Out {
        writer: DirWriter::create(target, inputs, force)?,
        cancel,
        files: 0,
        bytes: 0,
    };
    let cia_part = extract_cia_level(cia, &mut out)?;
    let mut contents = Vec::new();
    for content in cia.contents() {
        let part = extract_content(cia, content, keys, &mut out)
            .map_err(|err| in_content(content, err))?;
        contents.push(part);
    }
    out.dir("patches")?;
    let manifest = Manifest {
        schema: SCHEMA,
        generator: format!("citrustool {}", env!("CARGO_PKG_VERSION")),
        source: Source {
            name: source_name.to_string(),
            size: source.len(),
            sha256: hex(&source_sha),
        },
        container: Container::Cia,
        cia: Some(cia_part),
        cci: None,
        content: contents,
    };
    out.bytes(MANIFEST, manifest.to_toml().as_bytes())?;
    // Every part was verified when it was read, but files were read again to be written. The
    // source must still be what was hashed at the start, or a written file may differ from the
    // verified one.
    if hash_range(source, 0, source.len(), cancel)? != source_sha {
        return Err(ExtractError::SourceChanged);
    }
    out.check_cancel()?;
    let summary = ExtractSummary {
        contents: cia.contents().len(),
        files: out.files,
        bytes: out.bytes,
    };
    out.writer.commit()?;
    Ok(summary)
}

/// Extracts the standalone NCCH `ncch` (a CXI or CFA file) into a project at `target`: one content
/// in folder `0000`, no CIA parts. Like [`extract_cia`], nothing is written unless every key is
/// present and every hash checks out, and the source must not change during the run. The keys are
/// the ones `ncch` was opened with.
pub fn extract_ncch_file<S: ReadAt>(
    ncch: &NcchReader<S>,
    source_name: &str,
    target: &Path,
    inputs: &[&Path],
    force: bool,
    cancel: &Cancel,
) -> Result<ExtractSummary, ExtractError> {
    preflight_ncch(ncch)?;
    let source = ncch.source();
    let tail = ncch.header().content_size..source.len();
    match require_zero(source, std::slice::from_ref(&tail), "NCCH file", cancel) {
        Err(ExtractError::NonZeroPadding { .. }) => {
            return Err(ExtractError::NcchTrailingData {
                bytes: tail.end - tail.start,
            });
        }
        other => other?,
    }
    let source_sha = hash_range(source, 0, source.len(), cancel)?;
    require_good_ncch(ncch)?;
    let mut out = Out {
        writer: DirWriter::create(target, inputs, force)?,
        cancel,
        files: 0,
        bytes: 0,
    };
    let folder = content_folder(0);
    let part = ContentPart {
        index: 0,
        id: "00000000".to_string(),
        type_flags: 0,
        stored_encrypted: false,
        size: source.len(),
        sha256: hex(&source_sha),
        ncch: extract_ncch(ncch, &folder, &mut out)?,
        folder,
    };
    out.dir("patches")?;
    let manifest = Manifest {
        schema: SCHEMA,
        generator: format!("citrustool {}", env!("CARGO_PKG_VERSION")),
        container: Container::Ncch,
        source: Source {
            name: source_name.to_string(),
            size: source.len(),
            sha256: hex(&source_sha),
        },
        cia: None,
        cci: None,
        content: vec![part],
    };
    out.bytes(MANIFEST, manifest.to_toml().as_bytes())?;
    if hash_range(source, 0, source.len(), cancel)? != source_sha {
        return Err(ExtractError::SourceChanged);
    }
    out.check_cancel()?;
    let summary = ExtractSummary {
        contents: 1,
        files: out.files,
        bytes: out.bytes,
    };
    out.writer.commit()?;
    Ok(summary)
}

/// Extracts the game card image `cci` into a project at `target`: the 0x4000-byte header as a
/// blob, every partition as a content (folder = partition index). Every gap between partitions
/// must consist of the fill byte (the byte at 0x1500), which the build restores; a tail that is
/// not all fill goes to [`CCI_TAIL_FILE`] as it is.
pub fn extract_cci<S: ReadAt>(
    cci: &CciReader<S>,
    keys: &KeySet,
    source_name: &str,
    target: &Path,
    inputs: &[&Path],
    force: bool,
    cancel: &Cancel,
) -> Result<ExtractSummary, ExtractError> {
    let in_partition = |index: u8, err: ExtractError| match err {
        ExtractError::Cancelled => ExtractError::Cancelled,
        err => ExtractError::InPartition {
            index,
            source: Box::new(err),
        },
    };
    let partitions = cci.partitions();
    for partition in &partitions {
        preflight_ncch(&cci.ncch(partition, keys)?)
            .map_err(|err| in_partition(partition.index, err))?;
    }
    let source = cci.source();
    let header = read_bounded(source, 0, CCI_HEADER_LEN, CCI_HEADER_LEN, "CCI header")?;
    let fill = cci.fill_byte()?;
    let cancelled = |err: ReadError| {
        if cancel.is_cancelled() {
            ExtractError::Cancelled
        } else {
            err.into()
        }
    };
    if let Some((region, bytes)) = cci.bad_fill(fill, cancel).map_err(cancelled)? {
        return Err(ExtractError::CciFill {
            region,
            bytes,
            fill,
        });
    }
    let tail = cci.tail(fill, cancel).map_err(cancelled)?;
    let source_sha = hash_range(source, 0, source.len(), cancel)?;
    let mut out = Out {
        writer: DirWriter::create(target, inputs, force)?,
        cancel,
        files: 0,
        bytes: 0,
    };
    let header_blob = out.bytes(".citrus/cci/header.bin", &header)?;
    let mut contents = Vec::new();
    for partition in &partitions {
        let part = (|| {
            let ncch = cci.ncch(partition, keys)?;
            require_good_ncch(&ncch)?;
            let hash = hash_range(ncch.source(), 0, partition.size, cancel)?;
            let folder = content_folder(u16::from(partition.index));
            Ok(ContentPart {
                index: u16::from(partition.index),
                id: "00000000".to_string(),
                type_flags: 0,
                stored_encrypted: false,
                size: partition.size,
                sha256: hex(&hash),
                ncch: extract_ncch(&ncch, &folder, &mut out)?,
                folder,
            })
        })()
        .map_err(|err| in_partition(partition.index, err))?;
        contents.push(part);
    }
    let tail = match tail {
        Some(range) => Some(out.copy_blob(
            CCI_TAIL_FILE,
            &Window::new(source, range.start, range.end - range.start, "CCI tail")?,
        )?),
        None => None,
    };
    out.dir("patches")?;
    let manifest = Manifest {
        schema: SCHEMA,
        generator: format!("citrustool {}", env!("CARGO_PKG_VERSION")),
        container: Container::Cci,
        source: Source {
            name: source_name.to_string(),
            size: source.len(),
            sha256: hex(&source_sha),
        },
        cia: None,
        cci: Some(CciPart {
            header: header_blob,
            fill,
            tail,
        }),
        content: contents,
    };
    out.bytes(MANIFEST, manifest.to_toml().as_bytes())?;
    if hash_range(source, 0, source.len(), cancel)? != source_sha {
        return Err(ExtractError::SourceChanged);
    }
    out.check_cancel()?;
    let summary = ExtractSummary {
        contents: partitions.len(),
        files: out.files,
        bytes: out.bytes,
    };
    out.writer.commit()?;
    Ok(summary)
}

fn in_content(content: &CiaContent, err: ExtractError) -> ExtractError {
    match err {
        ExtractError::Cancelled => ExtractError::Cancelled,
        err => ExtractError::InContent {
            index: content.chunk.index,
            source: Box::new(err),
        },
    }
}

/// Everything that can fail for lack of keys or support, checked before anything is written.
fn preflight<S: ReadAt>(
    cia: &CiaReader<S>,
    content: &CiaContent,
    keys: &KeySet,
) -> Result<(), ExtractError> {
    preflight_ncch(&cia.ncch(content, keys)?)
}

/// The NCCH part of [`preflight`]: every key the NCCH needs is present and its crypto supported.
fn preflight_ncch<S: ReadAt>(ncch: &NcchReader<S>) -> Result<(), ExtractError> {
    let missing = ncch.missing_keys();
    if !missing.is_empty() {
        return Err(ReadError::MissingKeys { keys: missing }.into());
    }
    if !ncch.is_stripped() {
        ncch.header()
            .crypto()
            .required_keys(ncch.header().program_id)?;
    }
    if let Some(title_id) = ncch.wrong_seed() {
        return Err(ReadError::WrongSeed { title_id }.into());
    }
    Ok(())
}

/// Every hash of `ncch` checks out; the first bad or locked region is the error.
fn require_good_ncch<S: ReadAt>(ncch: &NcchReader<S>) -> Result<(), ExtractError> {
    for check in check_ncch(ncch)? {
        match check.outcome {
            CheckOutcome::Good => {}
            CheckOutcome::Bad { suspect } => {
                return Err(ExtractError::CheckFailed {
                    region: check.region.to_string(),
                    suspect,
                });
            }
            CheckOutcome::Locked { missing } => {
                return Err(ReadError::MissingKeys { keys: missing }.into());
            }
            CheckOutcome::WrongSeed { title_id } => {
                return Err(ReadError::WrongSeed { title_id }.into());
            }
        }
    }
    Ok(())
}

fn extract_cia_level<S: ReadAt>(
    cia: &CiaReader<S>,
    out: &mut Out,
) -> Result<CiaPart, ExtractError> {
    let source = cia.source();
    let (header, layout) = (cia.header(), cia.layout());
    if source.len() > layout.end {
        return Err(ExtractError::TrailingData {
            bytes: source.len() - layout.end,
        });
    }
    let mut spans = vec![
        0..CIA_HEADER_LEN as u64,
        span(layout.cert_offset, header.cert_size.into()),
        span(layout.ticket_offset, header.ticket_size.into()),
        span(layout.tmd_offset, header.tmd_size.into()),
    ];
    spans.extend(cia.contents().iter().map(|c| span(c.offset, c.chunk.size)));
    if let Some(offset) = layout.meta_offset {
        spans.push(span(offset, header.meta_size.into()));
    }
    require_zero(source, &gaps(layout.end, &spans)?, "CIA", out.cancel)?;
    let blob = |out: &mut Out, rel: &str, offset: u64, len: u64, cap: u64, what| {
        let data = read_bounded(source, offset, len, cap, what)?;
        out.bytes(rel, &data)
    };
    let header_len = CIA_HEADER_LEN as u64;
    Ok(CiaPart {
        header: blob(
            out,
            ".citrus/cia/header.bin",
            0,
            header_len,
            header_len,
            "CIA header",
        )?,
        certs: match header.cert_size {
            0 => None,
            size => Some(blob(
                out,
                ".citrus/cia/certs.bin",
                layout.cert_offset,
                size.into(),
                CERT_CHAIN_CAP,
                "certificate chain",
            )?),
        },
        ticket: blob(
            out,
            ".citrus/cia/ticket.bin",
            layout.ticket_offset,
            header.ticket_size.into(),
            TICKET_CAP,
            "ticket",
        )?,
        tmd: blob(
            out,
            ".citrus/cia/tmd.bin",
            layout.tmd_offset,
            header.tmd_size.into(),
            TMD_CAP,
            "TMD",
        )?,
        meta: match layout.meta_offset {
            None => None,
            Some(offset) => Some(blob(
                out,
                ".citrus/cia/meta.bin",
                offset,
                header.meta_size.into(),
                META_CAP,
                "CIA meta",
            )?),
        },
    })
}

fn extract_content<S: ReadAt>(
    cia: &CiaReader<S>,
    content: &CiaContent,
    keys: &KeySet,
    out: &mut Out,
) -> Result<ContentPart, ExtractError> {
    let chunk = &content.chunk;
    let reader = cia.content_reader(content, keys)?;
    if hash_range(&reader, 0, reader.len(), out.cancel)? != chunk.hash {
        let suspect = if chunk.is_encrypted() {
            cia.title_key_names().to_vec()
        } else {
            vec![]
        };
        return Err(ExtractError::CheckFailed {
            region: "content".to_string(),
            suspect,
        });
    }
    let ncch = cia.ncch(content, keys)?;
    require_good_ncch(&ncch)?;
    let folder = content_folder(chunk.index);
    Ok(ContentPart {
        index: chunk.index,
        id: format!("{:08x}", chunk.id),
        type_flags: chunk.content_type,
        stored_encrypted: cia.is_stored_encrypted(content),
        size: chunk.size,
        sha256: hex(&chunk.hash),
        ncch: extract_ncch(&ncch, &folder, out)?,
        folder,
    })
}

fn extract_ncch<S: ReadAt>(
    ncch: &NcchReader<S>,
    folder: &str,
    out: &mut Out,
) -> Result<NcchPart, ExtractError> {
    let header = ncch.header();
    let hidden = format!(".citrus/{folder}");
    let region = |r: crate::formats::ncch::NcchRegion| span(r.offset, r.size);
    let mut spans = vec![
        0..0x200,
        region(header.logo),
        region(header.plain),
        region(header.exefs),
        region(header.romfs),
    ];
    spans.extend(header.exheader_region());
    require_zero(
        ncch.source(),
        &gaps(header.content_size, &spans)?,
        "NCCH",
        out.cancel,
    )?;
    // Bytes of the content after the NCCH are not part of any file: they must be zero, so the
    // build can restore them from the content size in the manifest.
    let tail = header.content_size..ncch.source().len();
    require_zero(ncch.source(), &[tail], "content", out.cancel)?;
    let raw_header = read_bounded(ncch.source(), 0, 0x200, 0x200, "NCCH header")?;
    let header_blob = out.bytes(&format!("{hidden}/ncch-header.bin"), &raw_header)?;
    let mut compressed = false;
    let exheader = match ncch.exheader()? {
        None => None,
        Some(bytes) => {
            compressed = ExHeader::parse(&bytes)?.is_code_compressed();
            Some(out.bytes(&format!("{folder}/exheader.bin"), &bytes)?)
        }
    };
    let logo = match ncch.logo()? {
        None => None,
        Some(logo) => Some(out.copy_blob(&format!("{folder}/logo.bin"), &logo)?),
    };
    let plain = match ncch.plain_region()? {
        None => None,
        Some(plain) => Some(out.copy_blob(&format!("{folder}/plain.bin"), &plain)?),
    };
    let exefs = extract_exefs(ncch, folder, &hidden, compressed, out)?;
    let romfs = extract_romfs(ncch, folder, &hidden, out)?;
    Ok(NcchPart {
        header: header_blob,
        kind: header.kind_name().to_string(),
        crypto: header.crypto().to_string(),
        stripped: ncch.is_stripped(),
        exheader,
        logo,
        plain,
        exefs,
        romfs,
    })
}

fn extract_exefs<S: ReadAt>(
    ncch: &NcchReader<S>,
    folder: &str,
    hidden: &str,
    compressed: bool,
    out: &mut Out,
) -> Result<Option<ExeFsPart>, ExtractError> {
    let Some(exefs) = ncch.exefs()? else {
        return Ok(None);
    };
    let size = ncch.header().exefs.size;
    let mut spans = vec![span(0, EXEFS_HEADER_LEN)];
    spans.extend(exefs.header().entries.iter().map(|e| e.data_range()));
    for gap in gaps(size, &spans)? {
        let mut at = gap.start;
        while at < gap.end {
            out.check_cancel()?;
            let end = gap.end.min(at + CHUNK_LEN as u64);
            if exefs
                .read_range(at..end, CHUNK_LEN as u64)?
                .iter()
                .any(|&b| b != 0)
            {
                return Err(ExtractError::NonZeroPadding { what: "ExeFS" });
            }
            at = end;
        }
    }
    let header = exefs.read_range(0..EXEFS_HEADER_LEN, EXEFS_HEADER_LEN)?;
    let header_blob = out.bytes(&format!("{hidden}/exefs-header.bin"), &header)?;
    let mut files = Vec::new();
    for entry in &exefs.header().entries {
        let rel = format!("{folder}/exefs/{}", exefs_file_name(&entry.name)?);
        let region = format!("ExeFS {}", entry.name);
        let (file, original) = if entry.name_bytes() == b".code" && compressed {
            let data = exefs.read_range(entry.data_range(), MAX_COMPRESSED_CODE)?;
            if Sha256::digest(&data)[..] != entry.hash {
                return Err(ExtractError::CheckFailed {
                    region,
                    suspect: vec![],
                });
            }
            let original = out.bytes(&format!("{hidden}/code.lz"), &data)?;
            (
                out.bytes(&rel, &blz_decompress(&data, MAX_CODE)?)?,
                Some(original),
            )
        } else {
            let data = exefs.file(entry)?;
            let hash = out.copy(&rel, &data, 0, data.len())?;
            if hash != entry.hash {
                return Err(ExtractError::CheckFailed {
                    region,
                    suspect: vec![],
                });
            }
            (
                Blob {
                    file: rel,
                    sha256: hex(&hash),
                },
                None,
            )
        };
        files.push(ExeFsFilePart {
            name: entry.name.clone(),
            size: entry.size,
            file,
            compressed: original,
        });
    }
    Ok(Some(ExeFsPart {
        header: header_blob,
        files,
    }))
}

fn extract_romfs<S: ReadAt>(
    ncch: &NcchReader<S>,
    folder: &str,
    hidden: &str,
    out: &mut Out,
) -> Result<Option<RomFsPart>, ExtractError> {
    let Some(romfs) = ncch.romfs()? else {
        return Ok(None);
    };
    let ivfc = verify_ivfc(&romfs, out.cancel).map_err(|err| match err {
        ReadError::Io { ref source, .. } if source.kind() == io::ErrorKind::Interrupted => {
            ExtractError::Cancelled
        }
        err => err.into(),
    })?;
    let [l0, l1, l2] = ivfc.header.levels;
    let layout = ivfc.layout;
    let head_len = MASTER_HASH_OFFSET + u64::from(ivfc.header.master_hash_size);
    let spans = [
        0..head_len,
        span(layout.data_offset, l2.size),
        span(layout.level0_offset, l0.size),
        span(layout.level1_offset, l1.size),
    ];
    require_zero(&romfs, &gaps(romfs.len(), &spans)?, "IVFC", out.cancel)?;
    let ivfc_bytes = read_bounded(
        &romfs,
        0,
        head_len,
        MASTER_HASH_OFFSET + MAX_HASH_LEVEL,
        "IVFC header",
    )?;
    let ivfc_blob = out.bytes(&format!("{hidden}/ivfc.bin"), &ivfc_bytes)?;

    let (meta, index) = write_romfs_tree(ivfc.data(), &format!("{folder}/romfs"), true, out)?;
    let meta_blob = out.bytes(&format!("{hidden}/romfs-meta.bin"), &meta)?;
    let index_blob = out.bytes(&format!("{hidden}/romfs.toml"), index.to_toml().as_bytes())?;
    Ok(Some(RomFsPart {
        ivfc: ivfc_blob,
        meta: meta_blob,
        index: index_blob,
    }))
}

/// Writes the RomFS tree in `data` (level 3: header, tables, file data) below `root` (`""` for the
/// target's top level): every directory, every file streamed, after the tables parsed with their
/// name checks. With `zero_gaps` (projects, which must rebuild bit for bit) every byte outside the
/// files must be zero; a plain extract skips that, as ctrtool does. Returns the metadata bytes and
/// the index of the tree.
pub(crate) fn write_romfs_tree<D: ReadAt + ?Sized>(
    data: &D,
    root: &str,
    zero_gaps: bool,
    out: &mut Out,
) -> Result<(Vec<u8>, RomFsIndex), ExtractError> {
    let head = read_bounded(data, 0, ROMFS_HEADER_LEN, ROMFS_HEADER_LEN, "RomFS header")?;
    let data_offset = u64::from(RomFsHeader::parse(&head)?.data_offset);
    let meta = read_bounded(data, 0, data_offset, MAX_ROMFS_META, "RomFS metadata")?;
    let tree = RomFsTree::parse(&meta)?;
    let mut spans = vec![span(0, data_offset)];
    let mut starts = Vec::new();
    for file in &tree.files {
        let start = data_offset
            .checked_add(file.data_offset)
            .ok_or(FormatError::OutOfBounds { what: "RomFS file" })?;
        starts.push(start);
        spans.push(span(start, file.size));
    }
    // the spans are also the bounds check: a file past the data fails here either way
    let unused = gaps(data.len(), &spans)?;
    if zero_gaps {
        require_zero(data, &unused, "RomFS", out.cancel)?;
    }
    let under = |rel: &str| {
        if root.is_empty() {
            rel.to_string()
        } else {
            format!("{root}/{rel}")
        }
    };
    if !root.is_empty() {
        out.dir(root)?;
    }
    for dir in tree.dirs.iter().skip(1) {
        out.dir(&under(&dir.path.join("/")))?;
    }
    let mut index = RomFsIndex {
        dirs: tree.dirs.iter().map(|d| d.path.join("/")).collect(),
        files: Vec::new(),
    };
    for (file, start) in tree.files.iter().zip(starts) {
        let path = file.path.join("/");
        let hash = out.copy(&under(&path), data, start, file.size)?;
        index.files.push(RomFsFilePart {
            path,
            data_offset: file.data_offset,
            size: file.size,
            sha256: hex(&hash),
        });
    }
    Ok((meta, index))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::FormatError;
    use crate::keys::{KeyKind, KeyName, KeySet};
    use crate::project::{Blob, Manifest};
    use crate::reader::CiaReader;
    use crate::test_support::BLZ_VECTOR;
    use crate::test_support::cci::{CciSpec, build_cci};
    use crate::test_support::cia::{CiaSpec, build_cia};
    use crate::test_support::ncch::{NcchSpec, dummy_keys, dummy_keys_without};
    use crate::test_support::romfs::sample_romfs_files;
    use sha2::{Digest, Sha256};
    use std::path::{Path, PathBuf};

    fn sample_cia(compressed: bool) -> Vec<u8> {
        let keys = dummy_keys();
        build_cia(&CiaSpec::sample_with_romfs(&keys, compressed), &keys)
    }

    fn run(
        cia: &[u8],
        keys: &KeySet,
        target: &Path,
        cancel: &Cancel,
    ) -> Result<ExtractSummary, ExtractError> {
        let reader = CiaReader::open(cia)?;
        extract_cia(&reader, keys, "sample.cia", target, &[], false, cancel)
    }

    fn run_ncch(ncch: &[u8], keys: &KeySet, target: &Path) -> Result<ExtractSummary, ExtractError> {
        let reader = NcchReader::open(ncch, keys)?;
        extract_ncch_file(
            &reader,
            "sample.cxi",
            target,
            &[],
            false,
            &Cancel::default(),
        )
    }

    /// The NCCH of the sample CIA's content 0, as stored inside the content.
    fn sample_ncch() -> Vec<u8> {
        let keys = dummy_keys();
        CiaSpec::sample_with_romfs(&keys, true).contents[0]
            .data
            .clone()
    }

    #[test]
    fn ncch_file_extracts_like_the_cia_content() {
        let keys = dummy_keys();
        let dir = tempfile::tempdir().unwrap();
        let (from_cia, from_ncch) = (dir.path().join("cia"), dir.path().join("ncch"));
        run(&sample_cia(true), &keys, &from_cia, &Cancel::default()).unwrap();
        let summary = run_ncch(&sample_ncch(), &keys, &from_ncch).unwrap();
        assert_eq!(summary.contents, 1);
        let ours: Vec<String> = files(&from_ncch);
        assert!(
            !ours.iter().any(|f| f.starts_with(".citrus/cia/")),
            "{ours:?}"
        );
        let content = |list: Vec<String>| -> Vec<String> {
            list.into_iter()
                .filter(|f| f.starts_with("0000/") || f.starts_with(".citrus/0000/"))
                .collect()
        };
        let theirs = content(files(&from_cia));
        assert_eq!(content(ours), theirs);
        for rel in &theirs {
            assert!(
                std::fs::read(from_cia.join(rel)).unwrap()
                    == std::fs::read(from_ncch.join(rel)).unwrap(),
                "{rel}"
            );
        }
        let manifest =
            Manifest::from_toml(&std::fs::read_to_string(from_ncch.join(MANIFEST)).unwrap())
                .unwrap();
        assert_eq!(
            (manifest.container, manifest.cia.is_none()),
            (Container::Ncch, true)
        );
        assert_eq!(manifest.content[0].folder, "0000");
    }

    #[test]
    fn zero_tail_roundtrips() {
        let mut ncch = sample_ncch();
        ncch.extend_from_slice(&[0; 0x200]);
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("p");
        run_ncch(&ncch, &dummy_keys(), &target).unwrap();
        let manifest =
            Manifest::from_toml(&std::fs::read_to_string(target.join(MANIFEST)).unwrap()).unwrap();
        assert_eq!(manifest.content[0].size, ncch.len() as u64);
        let project = crate::project::LoadedProject::load(&target, &Cancel::default()).unwrap();
        let rebuilt = dir.path().join("rebuilt.cxi");
        crate::build::build_ncch_file(
            &project,
            &dummy_keys(),
            &rebuilt,
            &[],
            false,
            &Cancel::default(),
        )
        .unwrap();
        assert!(
            std::fs::read(&rebuilt).unwrap() == ncch,
            "the zero tail must come back"
        );
    }

    #[test]
    fn non_zero_tail_after_the_ncch_is_refused() {
        let mut ncch = sample_ncch();
        ncch.extend_from_slice(&[0xFF; 0x200]);
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("p");
        let err = run_ncch(&ncch, &dummy_keys(), &target).unwrap_err();
        assert!(
            matches!(err, ExtractError::NcchTrailingData { bytes: 0x200 }),
            "{err:?}"
        );
        assert_eq!(
            err.to_string(),
            "the NCCH file has 512 bytes after the NCCH that are not all zero, which this version cannot keep"
        );
        assert!(!target.exists());
    }

    #[test]
    fn encrypted_ncch_without_keys_names_them() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("p");
        let err = run_ncch(&sample_ncch(), &KeySet::new(), &target).unwrap_err();
        assert!(err.to_string().contains("slot0x2CKeyX"), "{err}");
        assert!(!target.exists());
    }

    fn run_cci(image: &[u8], keys: &KeySet, target: &Path) -> Result<ExtractSummary, ExtractError> {
        let reader = CciReader::open(image)?;
        extract_cci(
            &reader,
            keys,
            "sample.3ds",
            target,
            &[],
            false,
            &Cancel::default(),
        )
    }

    #[test]
    fn cci_extracts_every_partition() {
        let keys = dummy_keys();
        let spec = CciSpec::sample(&keys);
        let dir = tempfile::tempdir().unwrap();
        let (from_cci, from_ncch) = (dir.path().join("cci"), dir.path().join("ncch"));
        let summary = run_cci(&build_cci(&spec), &keys, &from_cci).unwrap();
        assert_eq!(summary.contents, 3);
        for folder in ["0000", "0001", "0007"] {
            assert!(from_cci.join(folder).is_dir(), "{folder}");
        }
        run_ncch(&spec.partitions[0].1, &keys, &from_ncch).unwrap();
        let content = |list: Vec<String>| -> Vec<String> {
            list.into_iter()
                .filter(|f| f.starts_with("0000/") || f.starts_with(".citrus/0000/"))
                .collect()
        };
        let theirs = content(files(&from_ncch));
        assert_eq!(content(files(&from_cci)), theirs);
        for rel in &theirs {
            assert!(
                std::fs::read(from_cci.join(rel)).unwrap()
                    == std::fs::read(from_ncch.join(rel)).unwrap(),
                "{rel}"
            );
        }
        let manifest =
            Manifest::from_toml(&std::fs::read_to_string(from_cci.join(MANIFEST)).unwrap())
                .unwrap();
        assert_eq!(manifest.container, Container::Cci);
        assert_eq!(manifest.cci.as_ref().unwrap().fill, 0xFF);
        assert!(from_cci.join(".citrus/cci/header.bin").is_file());
    }

    #[test]
    fn cci_tail_kept_on_extract() {
        let keys = dummy_keys();
        let mut image = build_cci(&CciSpec::sample(&keys));
        let used = CciReader::open(&image[..]).unwrap().header().used_end() as usize;
        let at = image.len() - 0x10;
        image[at] = 0x00;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("p");
        run_cci(&image, &keys, &target).unwrap();
        assert!(std::fs::read(target.join(CCI_TAIL_FILE)).unwrap() == image[used..]);
        let manifest =
            Manifest::from_toml(&std::fs::read_to_string(target.join(MANIFEST)).unwrap()).unwrap();
        let cci = manifest.cci.unwrap();
        assert_eq!(cci.tail.unwrap().file, CCI_TAIL_FILE);
        // a blank tail is not kept
        let blank = build_cci(&CciSpec::sample(&keys));
        let other = dir.path().join("q");
        run_cci(&blank, &keys, &other).unwrap();
        assert!(!other.join(CCI_TAIL_FILE).exists());
        let text = std::fs::read_to_string(other.join(MANIFEST)).unwrap();
        assert!(!text.contains("tail"), "{text}");
    }

    #[test]
    fn gap_still_refused() {
        let keys = dummy_keys();
        let mut spec = CciSpec::sample(&keys);
        spec.gap_blocks = 1;
        let mut image = build_cci(&spec);
        let offset = CciReader::open(&image[..]).unwrap().partitions()[1].offset as usize;
        image[offset - 0x10] = 0x00;
        let at = image.len() - 0x10;
        image[at] = 0x00;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("p");
        let err = run_cci(&image, &keys, &target).unwrap_err();
        assert!(
            matches!(&err, ExtractError::CciFill { region, bytes: 0x200, fill: 0xFF } if region == "gap before partition 1"),
            "{err:?}"
        );
        assert!(!target.exists());
    }

    #[test]
    fn mixed_fill_in_a_gap_names_the_partition() {
        let keys = dummy_keys();
        let mut spec = CciSpec::sample(&keys);
        spec.gap_blocks = 1;
        let image = build_cci(&spec);
        let reader = CciReader::open(&image[..]).unwrap();
        let partitions = reader.partitions();
        for (index, offset) in [(0u8, partitions[0].offset), (1, partitions[1].offset)] {
            let mut bad = image.clone();
            bad[offset as usize - 0x10] = 0x00;
            let dir = tempfile::tempdir().unwrap();
            let target = dir.path().join("p");
            let err = run_cci(&bad, &keys, &target).unwrap_err();
            let name = format!("gap before partition {index}");
            assert!(
                matches!(&err, ExtractError::CciFill { region, bytes: 0x200, fill: 0xFF } if *region == name),
                "{err:?}"
            );
            assert!(!target.exists());
        }
        // with intact gaps the image extracts
        let dir = tempfile::tempdir().unwrap();
        run_cci(&image, &keys, &dir.path().join("p")).unwrap();
    }

    #[test]
    fn development_fill_is_kept() {
        let keys = dummy_keys();
        let mut spec = CciSpec::sample(&keys);
        spec.fill = 0x00;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("p");
        run_cci(&build_cci(&spec), &keys, &target).unwrap();
        let manifest =
            Manifest::from_toml(&std::fs::read_to_string(target.join(MANIFEST)).unwrap()).unwrap();
        assert_eq!(manifest.cci.unwrap().fill, 0x00);
    }

    #[test]
    fn encrypted_cci_without_keys_names_them() {
        let image = build_cci(&CciSpec::sample(&dummy_keys()));
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("p");
        let err = run_cci(&image, &KeySet::new(), &target).unwrap_err();
        assert!(err.to_string().contains("slot0x2CKeyX"), "{err}");
        assert!(err.to_string().starts_with("partition 0: "), "{err}");
        assert!(!target.exists());
    }

    /// Relative paths of all files below `dir`, sorted, '/'-separated.
    fn files(dir: &Path) -> Vec<String> {
        fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(root, &path, out);
                } else {
                    let rel = path.strip_prefix(root).unwrap();
                    out.push(
                        rel.components()
                            .map(|c| c.as_os_str().to_string_lossy())
                            .collect::<Vec<_>>()
                            .join("/"),
                    );
                }
            }
        }
        let mut out = Vec::new();
        walk(dir, dir, &mut out);
        out.sort();
        out
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn check_blob(root: &Path, blob: &Blob) {
        let data = std::fs::read(root.join(&blob.file)).unwrap();
        assert_eq!(
            blob.sha256,
            hex(&Sha256::digest(&data).into()),
            "{}",
            blob.file
        );
    }

    #[test]
    fn extracts_the_sample_cia() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("project");
        let cia = sample_cia(false);
        let summary = run(&cia, &dummy_keys(), &target, &Cancel::default()).unwrap();
        assert_eq!(summary.contents, 2);
        assert_eq!(
            files(&target),
            [
                ".citrus/0000/exefs-header.bin",
                ".citrus/0000/ivfc.bin",
                ".citrus/0000/ncch-header.bin",
                ".citrus/0000/romfs-meta.bin",
                ".citrus/0000/romfs.toml",
                ".citrus/0001/ivfc.bin",
                ".citrus/0001/ncch-header.bin",
                ".citrus/0001/romfs-meta.bin",
                ".citrus/0001/romfs.toml",
                ".citrus/cia/certs.bin",
                ".citrus/cia/header.bin",
                ".citrus/cia/meta.bin",
                ".citrus/cia/ticket.bin",
                ".citrus/cia/tmd.bin",
                "0000/exefs/banner.bin",
                "0000/exefs/code.bin",
                "0000/exefs/icon.bin",
                "0000/exheader.bin",
                "0000/logo.bin",
                "0000/plain.bin",
                "0000/romfs/Dir/Sub/c.bin",
                "0000/romfs/Dir/b.bin",
                "0000/romfs/Z.bin",
                "0000/romfs/a.txt",
                "0000/romfs/dir2/empty.bin",
                "0001/romfs/Manual.bcma",
                "citrus.toml",
            ]
        );
        assert!(target.join("patches").is_dir() && names(&target.join("patches")).is_empty());
        let spec = NcchSpec::sample_cxi_with_romfs(false);
        assert_eq!(
            std::fs::read(target.join("0000/exefs/code.bin")).unwrap(),
            spec.exefs_files[0].1
        );
        for (path, data) in sample_romfs_files() {
            assert_eq!(
                std::fs::read(target.join("0000/romfs").join(path)).unwrap(),
                data,
                "{path}"
            );
        }
        let manifest =
            Manifest::from_toml(&std::fs::read_to_string(target.join("citrus.toml")).unwrap())
                .unwrap();
        assert_eq!(manifest.source.sha256, hex(&Sha256::digest(&cia).into()));
        let cia_part = manifest.cia.as_ref().unwrap();
        for blob in [
            Some(&cia_part.header),
            cia_part.certs.as_ref(),
            Some(&cia_part.ticket),
            Some(&cia_part.tmd),
            cia_part.meta.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            check_blob(&target, blob);
        }
        for content in &manifest.content {
            let ncch = &content.ncch;
            check_blob(&target, &ncch.header);
            for blob in [&ncch.exheader, &ncch.logo, &ncch.plain]
                .into_iter()
                .flatten()
            {
                check_blob(&target, blob);
            }
            if let Some(exefs) = &ncch.exefs {
                check_blob(&target, &exefs.header);
                exefs
                    .files
                    .iter()
                    .for_each(|file| check_blob(&target, &file.file));
            }
            if let Some(romfs) = &ncch.romfs {
                [&romfs.ivfc, &romfs.meta, &romfs.index]
                    .into_iter()
                    .for_each(|blob| check_blob(&target, blob));
            }
        }
        assert!(
            names(dir.path()) == ["project"],
            "temporary entries are left"
        );
    }

    #[test]
    fn compressed_code_is_decompressed_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("project");
        run(
            &sample_cia(true),
            &dummy_keys(),
            &target,
            &Cancel::default(),
        )
        .unwrap();
        assert_eq!(
            std::fs::read(target.join("0000/exefs/code.bin")).unwrap(),
            [b"XY".as_slice(), &b"ABC".repeat(7)].concat()
        );
        assert_eq!(
            std::fs::read(target.join(".citrus/0000/code.lz")).unwrap(),
            BLZ_VECTOR
        );
    }

    #[test]
    fn extraction_is_deterministic() {
        let dir = tempfile::tempdir().unwrap();
        let cia = sample_cia(true);
        let (a, b): (PathBuf, PathBuf) = (dir.path().join("a"), dir.path().join("b"));
        run(&cia, &dummy_keys(), &a, &Cancel::default()).unwrap();
        run(&cia, &dummy_keys(), &b, &Cancel::default()).unwrap();
        assert_eq!(files(&a), files(&b));
        for file in files(&a) {
            assert!(
                std::fs::read(a.join(&file)).unwrap() == std::fs::read(b.join(&file)).unwrap(),
                "{file} differs"
            );
        }
    }

    #[test]
    fn missing_keys_fail_before_anything_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let x25 = KeyName::Slot {
            slot: 0x25,
            kind: KeyKind::X,
        };
        let result = run(
            &sample_cia(false),
            &dummy_keys_without(&[x25]),
            &dir.path().join("p"),
            &Cancel::default(),
        );
        match result {
            Err(ExtractError::InContent { index: 0, source }) => {
                assert!(
                    matches!(*source, ExtractError::Read(ReadError::MissingKeys { ref keys }) if keys == &[x25])
                )
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(names(dir.path()).is_empty());
    }

    #[test]
    fn tampered_romfs_leaves_no_folder() {
        let keys = dummy_keys();
        let mut spec = CiaSpec::sample_with_romfs(&keys, false);
        let mut cxi = NcchSpec::sample_cxi_with_romfs(false);
        cxi.romfs[0x1010] ^= 1; // inside level 2, outside the NCCH's RomFS superblock hash
        spec.contents[0].data = crate::test_support::ncch::build_ncch_spec(&cxi, &keys);
        let cia = build_cia(&spec, &keys);
        let dir = tempfile::tempdir().unwrap();
        match run(&cia, &keys, &dir.path().join("p"), &Cancel::default()) {
            Err(ExtractError::InContent { index: 0, source }) => assert!(matches!(
                *source,
                ExtractError::Read(ReadError::Format(FormatError::HashMismatch {
                    what: "IVFC level 2"
                }))
            )),
            other => panic!("unexpected {other:?}"),
        }
        assert!(names(dir.path()).is_empty());
    }

    #[test]
    fn non_zero_padding_is_refused() {
        let mut cia = sample_cia(false);
        cia[0x2030] = 1;
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            run(
                &cia,
                &dummy_keys(),
                &dir.path().join("p"),
                &Cancel::default()
            ),
            Err(ExtractError::NonZeroPadding { what: "CIA" })
        ));
        assert!(names(dir.path()).is_empty());
    }

    #[test]
    fn content_tail_after_the_ncch_must_be_zero() {
        let keys = dummy_keys();
        for (tail, ok) in [(0u8, true), (1u8, false)] {
            let mut spec = CiaSpec::sample_with_romfs(&keys, false);
            spec.contents[1].data.extend_from_slice(&[tail; 0x200]);
            let cia = build_cia(&spec, &keys);
            let dir = tempfile::tempdir().unwrap();
            let result = run(&cia, &keys, &dir.path().join("p"), &Cancel::default());
            if ok {
                result.unwrap();
            } else {
                match result {
                    Err(ExtractError::InContent { index: 1, source }) => {
                        assert!(matches!(
                            *source,
                            ExtractError::NonZeroPadding { what: "content" }
                        ))
                    }
                    other => panic!("unexpected {other:?}"),
                }
            }
        }
    }

    /// A source that flips one byte right after the first read that reaches its end.
    struct Flipping {
        data: std::sync::Mutex<Vec<u8>>,
        at: usize,
        done: std::sync::atomic::AtomicBool,
    }

    impl ReadAt for Flipping {
        fn len(&self) -> u64 {
            self.data.lock().unwrap().len() as u64
        }

        fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
            let mut data = self.data.lock().unwrap();
            let start = offset as usize;
            buf.copy_from_slice(&data[start..start + buf.len()]);
            if start + buf.len() == data.len()
                && !self.done.swap(true, std::sync::atomic::Ordering::SeqCst)
            {
                let at = self.at;
                data[at] ^= 1;
            }
            Ok(())
        }
    }

    #[test]
    fn source_changed_during_extraction_is_refused() {
        let cia = sample_cia(false);
        let len = cia.len();
        let source = Flipping {
            data: std::sync::Mutex::new(cia),
            // Inside the meta section, which is the last section and covered by no hash.
            at: len - 0x100,
            done: std::sync::atomic::AtomicBool::new(true),
        };
        let reader = CiaReader::open(source).unwrap();
        // Armed only now: opening the CIA reads up to its end too.
        reader
            .source()
            .done
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let dir = tempfile::tempdir().unwrap();
        let result = extract_cia(
            &reader,
            &dummy_keys(),
            "sample.cia",
            &dir.path().join("p"),
            &[],
            false,
            &Cancel::default(),
        );
        assert!(
            matches!(result, Err(ExtractError::SourceChanged)),
            "{result:?}"
        );
        assert!(names(dir.path()).is_empty());
    }

    #[test]
    fn zero_trailing_data_is_named_as_trailing_data() {
        let mut cia = sample_cia(false);
        cia.extend_from_slice(&[0u8; 0x40]);
        let dir = tempfile::tempdir().unwrap();
        let err = run(
            &cia,
            &dummy_keys(),
            &dir.path().join("p"),
            &Cancel::default(),
        )
        .unwrap_err();
        assert!(
            matches!(err, ExtractError::TrailingData { bytes: 0x40 }),
            "{err:?}"
        );
        assert!(!err.to_string().contains("non-zero"));
    }

    /// A source whose every read fails.
    struct Broken;

    impl ReadAt for Broken {
        fn len(&self) -> u64 {
            0x1000
        }

        fn read_exact_at(&self, _offset: u64, _buf: &mut [u8]) -> io::Result<()> {
            Err(io::Error::other("disk on fire"))
        }
    }

    #[test]
    fn read_errors_while_copying_are_read_errors() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = Cancel::default();
        let mut out = Out {
            writer: DirWriter::create(&dir.path().join("p"), &[], false).unwrap(),
            cancel: &cancel,
            files: 0,
            bytes: 0,
        };
        let err = out.copy("a.bin", &Broken, 0, 0x1000).unwrap_err();
        assert!(
            matches!(err, ExtractError::Read(ReadError::Io { what: "input", .. })),
            "{err:?}"
        );
    }

    #[test]
    fn manifest_records_how_each_content_is_stored() {
        let keys = dummy_keys();
        let mut spec = CiaSpec::sample_with_romfs(&keys, false);
        spec.contents[1].encrypted = false;
        spec.contents[1].tmd_encrypted_flag = Some(true);
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("p");
        run(&build_cia(&spec, &keys), &keys, &target, &Cancel::default()).unwrap();
        let manifest =
            Manifest::from_toml(&std::fs::read_to_string(target.join("citrus.toml")).unwrap())
                .unwrap();
        let stored: Vec<(u16, bool)> = manifest
            .content
            .iter()
            .map(|c| (c.type_flags, c.stored_encrypted))
            .collect();
        assert_eq!(stored, [(1, true), (1, false)]);
    }

    #[test]
    fn cancel_leaves_nothing() {
        let cancel = Cancel::default();
        cancel.cancel();
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            run(
                &sample_cia(false),
                &dummy_keys(),
                &dir.path().join("p"),
                &cancel
            ),
            Err(ExtractError::Cancelled)
        ));
        assert!(names(dir.path()).is_empty());
    }

    #[test]
    fn manifest_has_no_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("p");
        run(
            &sample_cia(false),
            &dummy_keys(),
            &target,
            &Cancel::default(),
        )
        .unwrap();
        for file in [
            "citrus.toml",
            ".citrus/0000/romfs.toml",
            ".citrus/0001/romfs.toml",
        ] {
            let text = std::fs::read_to_string(target.join(file))
                .unwrap()
                .to_lowercase();
            for secret in [
                "7e7e7e7e",
                "5a5a5a5a",
                "6b6b6b6b",
                "1122334455667788",
                "a1b2c3d4",
                "0badf00d",
                "0df0ad0b",
            ] {
                assert!(!text.contains(secret), "{file} shows a secret value");
            }
        }
    }
}
