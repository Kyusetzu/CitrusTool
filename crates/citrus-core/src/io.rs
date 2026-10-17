//! Positional, read-only data sources.
//!
//! Every reader in the read path works on a [`ReadAt`] source: it reads at an absolute offset and
//! keeps no cursor, so nested views (content, NCCH region, ExeFS file) never disturb each other.

use std::fs::File;
use std::io;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::error::ReadError;
use crate::formats::FormatError;
use crate::output::Cancel;

/// Size of the buffer used for streaming reads (hashing, copying).
pub const CHUNK_LEN: usize = 1 << 20;

/// A byte source that reads at absolute offsets.
pub trait ReadAt {
    /// Length of the source in bytes.
    fn len(&self) -> u64;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Fills `buf` with the bytes at `offset`. A read that does not fit inside [`ReadAt::len`]
    /// fails with [`io::ErrorKind::UnexpectedEof`].
    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()>;
}

/// The error for a read that leaves its source.
pub(crate) fn eof() -> io::Error {
    io::Error::new(
        io::ErrorKind::UnexpectedEof,
        "read past the end of the source",
    )
}

/// Checks that `offset..offset + len` lies inside a source of `total` bytes.
pub(crate) fn check_range(offset: u64, len: usize, total: u64) -> io::Result<()> {
    match offset.checked_add(len as u64) {
        Some(end) if end <= total => Ok(()),
        _ => Err(eof()),
    }
}

impl ReadAt for [u8] {
    fn len(&self) -> u64 {
        <[u8]>::len(self) as u64
    }

    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        check_range(offset, buf.len(), ReadAt::len(self))?;
        let start = offset as usize;
        buf.copy_from_slice(&self[start..start + buf.len()]);
        Ok(())
    }
}

impl ReadAt for Vec<u8> {
    fn len(&self) -> u64 {
        ReadAt::len(self.as_slice())
    }

    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        self.as_slice().read_exact_at(offset, buf)
    }
}

impl<T: ReadAt + ?Sized> ReadAt for &T {
    fn len(&self) -> u64 {
        (**self).len()
    }

    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        (**self).read_exact_at(offset, buf)
    }
}

/// A file opened read-only.
#[derive(Debug)]
pub struct FileSource {
    file: File,
    len: u64,
}

/// Opens `path` for reading, but only when it is a regular file (following symlinks): opening a
/// FIFO blocks until a writer appears, and a device can have side effects, so neither is opened.
pub fn open_regular(path: &Path) -> io::Result<File> {
    if !std::fs::metadata(path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    File::open(path)
}

impl FileSource {
    /// Opens `path` for reading only; the file is never created or modified.
    pub fn open(path: &Path) -> io::Result<FileSource> {
        let file = open_regular(path)?;
        let len = file.metadata()?.len();
        Ok(FileSource { file, len })
    }
}

impl<T: ReadAt + ?Sized> ReadAt for Box<T> {
    fn len(&self) -> u64 {
        (**self).len()
    }

    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        (**self).read_exact_at(offset, buf)
    }
}

impl ReadAt for FileSource {
    fn len(&self) -> u64 {
        self.len
    }

    #[cfg(unix)]
    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        use std::os::unix::fs::FileExt;
        check_range(offset, buf.len(), self.len)?;
        self.file.read_exact_at(buf, offset)
    }

    #[cfg(windows)]
    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        use std::os::windows::fs::FileExt;
        check_range(offset, buf.len(), self.len)?;
        let mut done = 0;
        while done < buf.len() {
            match self.file.seek_read(&mut buf[done..], offset + done as u64) {
                Ok(0) => return Err(eof()),
                Ok(n) => done += n,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }
}

/// A file that is opened only for each read, so that thousands of them (RomFS files) can be
/// placed in a [`Composite`] without holding a file descriptor each. A file whose length changed
/// since [`LazyFile::open`] fails to read.
#[derive(Debug)]
pub struct LazyFile {
    path: std::path::PathBuf,
    len: u64,
}

impl LazyFile {
    pub fn open(path: &Path) -> io::Result<LazyFile> {
        let len = open_regular(path)?.metadata()?.len();
        Ok(LazyFile {
            path: path.to_path_buf(),
            len,
        })
    }
}

impl ReadAt for LazyFile {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let file = FileSource::open(&self.path)?;
        if file.len() != self.len {
            return Err(io::Error::other(format!(
                "{} changed while it was being read",
                self.path.display()
            )));
        }
        file.read_exact_at(offset, buf)
    }
}

/// A bounds-checked sub-range of another source. Reads are relative to its start.
#[derive(Debug)]
pub struct Window<S> {
    inner: S,
    start: u64,
    len: u64,
}

impl<S: ReadAt> Window<S> {
    /// The `len` bytes of `inner` at `start`; `OutOfBounds { what }` when they leave `inner`.
    pub fn new(
        inner: S,
        start: u64,
        len: u64,
        what: &'static str,
    ) -> Result<Window<S>, FormatError> {
        match start.checked_add(len) {
            Some(end) if end <= inner.len() => Ok(Window { inner, start, len }),
            _ => Err(FormatError::OutOfBounds { what }),
        }
    }
}

impl<S: ReadAt> ReadAt for Window<S> {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        check_range(offset, buf.len(), self.len)?;
        self.inner.read_exact_at(self.start + offset, buf)
    }
}

/// Reads `len` bytes at `offset`, refusing with `TooLarge` before allocating when `len > cap`.
pub fn read_bounded<S: ReadAt + ?Sized>(
    source: &S,
    offset: u64,
    len: u64,
    cap: u64,
    what: &'static str,
) -> Result<Vec<u8>, ReadError> {
    if len > cap {
        return Err(ReadError::TooLarge {
            what,
            size: len,
            cap,
        });
    }
    let len = usize::try_from(len).map_err(|_| ReadError::TooLarge {
        what,
        size: len,
        cap,
    })?;
    let mut buf = vec![0u8; len];
    source
        .read_exact_at(offset, &mut buf)
        .map_err(|source| ReadError::Io { what, source })?;
    Ok(buf)
}

/// SHA-256 of the `len` bytes at `offset`, read in [`CHUNK_LEN`] pieces.
pub fn sha256_range<S: ReadAt + ?Sized>(
    source: &S,
    offset: u64,
    len: u64,
    what: &'static str,
) -> Result<[u8; 32], ReadError> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK_LEN.min(usize::try_from(len).unwrap_or(CHUNK_LEN))];
    let mut done = 0u64;
    while done < len {
        let n = (len - done).min(buf.len() as u64) as usize;
        let at = offset.checked_add(done).ok_or_else(|| ReadError::Io {
            what,
            source: eof(),
        })?;
        source
            .read_exact_at(at, &mut buf[..n])
            .map_err(|source| ReadError::Io { what, source })?;
        hasher.update(&buf[..n]);
        done += n as u64;
    }
    Ok(hasher.finalize().into())
}

/// Copies the `len` bytes at `offset` to `out` in [`CHUNK_LEN`] pieces and returns their
/// SHA-256. A cancel between pieces stops the copy with [`io::ErrorKind::Interrupted`].
pub fn copy_range<S: ReadAt + ?Sized>(
    source: &S,
    offset: u64,
    len: u64,
    out: &mut dyn io::Write,
    cancel: &Cancel,
) -> io::Result<[u8; 32]> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK_LEN.min(usize::try_from(len).unwrap_or(CHUNK_LEN))];
    let mut done = 0u64;
    loop {
        if cancel.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        if done >= len {
            break;
        }
        let n = (len - done).min(buf.len() as u64) as usize;
        let at = offset.checked_add(done).ok_or_else(eof)?;
        source.read_exact_at(at, &mut buf[..n])?;
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n])?;
        done += n as u64;
    }
    Ok(hasher.finalize().into())
}

/// One placed part of a [`Composite`].
pub enum Segment {
    /// `len` zero bytes.
    Zero(u64),
    /// Bytes held in memory (blobs, headers, hash levels).
    Bytes(Vec<u8>),
    /// Bytes read from another source (project files, nested composites, decryption views).
    Source(Box<dyn ReadAt + Send>),
}

impl Segment {
    fn len(&self) -> u64 {
        match self {
            Segment::Zero(len) => *len,
            Segment::Bytes(bytes) => bytes.len() as u64,
            Segment::Source(source) => source.len(),
        }
    }
}

impl std::fmt::Debug for Segment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Segment::Zero(len) => write!(f, "Zero({len:#x})"),
            Segment::Bytes(bytes) => write!(f, "Bytes({:#x} bytes)", bytes.len()),
            Segment::Source(source) => write!(f, "Source({:#x} bytes)", source.len()),
        }
    }
}

/// `len` copies of one byte, as a source (the fill of card images).
#[derive(Debug, Clone, Copy)]
pub struct Repeat {
    pub byte: u8,
    pub len: u64,
}

impl ReadAt for Repeat {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        check_range(offset, buf.len(), self.len)?;
        buf.fill(self.byte);
        Ok(())
    }
}

/// A virtual file of a fixed length stitched from segments; unplaced bytes read as zero.
#[derive(Debug)]
pub struct Composite {
    len: u64,
    /// Sorted by offset, never overlapping.
    segments: Vec<(u64, Segment)>,
}

impl Composite {
    pub fn new(len: u64) -> Composite {
        Composite {
            len,
            segments: Vec::new(),
        }
    }

    /// Places `segment` at `offset`; overlaps and segments past the end are rejected.
    pub fn place(&mut self, offset: u64, segment: Segment) -> Result<(), FormatError> {
        let bad = FormatError::BadValue {
            what: "composite layout",
        };
        let end = offset.checked_add(segment.len()).ok_or(bad.clone())?;
        if end > self.len {
            return Err(bad);
        }
        if segment.len() == 0 {
            return Ok(());
        }
        let at = self.segments.partition_point(|(start, _)| *start < offset);
        let overlaps_previous = at > 0 && {
            let (start, previous) = &self.segments[at - 1];
            start + previous.len() > offset
        };
        let overlaps_next = self.segments.get(at).is_some_and(|(start, _)| *start < end);
        if overlaps_previous || overlaps_next {
            return Err(bad);
        }
        self.segments.insert(at, (offset, segment));
        Ok(())
    }
}

impl ReadAt for Composite {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        check_range(offset, buf.len(), self.len)?;
        buf.fill(0);
        let end = offset + buf.len() as u64;
        let first = self
            .segments
            .partition_point(|(start, segment)| start + segment.len() <= offset);
        for (start, segment) in &self.segments[first..] {
            if *start >= end {
                break;
            }
            let from = offset.max(*start);
            let to = end.min(start + segment.len());
            let out = &mut buf[(from - offset) as usize..(to - offset) as usize];
            match segment {
                Segment::Zero(_) => {}
                Segment::Bytes(bytes) => {
                    out.copy_from_slice(&bytes[(from - start) as usize..(to - start) as usize])
                }
                Segment::Source(source) => source.read_exact_at(from - start, out)?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ReadError;
    use crate::formats::FormatError;
    use sha2::{Digest, Sha256};
    #[cfg(unix)]
    use std::fs;
    use std::io;

    #[test]
    fn slices_and_windows_read_at_offsets() {
        let data: Vec<u8> = (0..=255).collect();
        let window = Window::new(&data[..], 16, 32, "test window").unwrap();
        let mut buf = [0u8; 2];
        window.read_exact_at(30, &mut buf).unwrap();
        assert_eq!(buf, [46, 47]);
        assert_eq!(window.len(), 32);
        assert_eq!(
            window.read_exact_at(31, &mut buf).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }

    #[test]
    fn window_outside_its_source_is_an_error() {
        let data = [0u8; 64];
        assert_eq!(
            Window::new(&data[..], 60, 8, "region").err(),
            Some(FormatError::OutOfBounds { what: "region" })
        );
        assert_eq!(
            Window::new(&data[..], u64::MAX, 2, "region").err(),
            Some(FormatError::OutOfBounds { what: "region" })
        );
    }

    #[test]
    fn read_bounded_refuses_oversized_reads_before_allocating() {
        let data = [7u8; 16];
        assert!(matches!(
            read_bounded(&data[..], 0, 1 << 40, 1 << 20, "ticket"),
            Err(ReadError::TooLarge { what: "ticket", size, cap }) if size == 1 << 40 && cap == 1 << 20
        ));
        assert_eq!(
            read_bounded(&data[..], 4, 8, 16, "ticket").unwrap(),
            vec![7u8; 8]
        );
        assert!(matches!(
            read_bounded(&data[..], 12, 8, 16, "ticket"),
            Err(ReadError::Io { what: "ticket", .. })
        ));
    }

    #[test]
    fn copy_range_hashes_and_honours_cancel() {
        use crate::output::Cancel;
        let data: Vec<u8> = (0..CHUNK_LEN + 3).map(|i| i as u8).collect();
        let mut out = Vec::new();
        let hash = copy_range(
            &data[..],
            0,
            data.len() as u64,
            &mut out,
            &Cancel::default(),
        )
        .unwrap();
        assert_eq!(hash, <[u8; 32]>::from(Sha256::digest(&data)));
        assert_eq!(out, data);
        let cancel = Cancel::default();
        cancel.cancel();
        let err = copy_range(&data[..], 0, 4, &mut Vec::new(), &cancel).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
    }

    #[test]
    fn composite_reads_across_segments() {
        let mut composite = Composite::new(0x40);
        composite.place(0, Segment::Bytes(vec![1; 0x10])).unwrap();
        let tail: Vec<u8> = (0..0x10).collect();
        composite
            .place(0x20, Segment::Source(Box::new(tail.clone())))
            .unwrap();
        let mut buf = vec![0xEEu8; 0x30];
        composite.read_exact_at(0x08, &mut buf).unwrap();
        let mut expected = vec![1u8; 8];
        expected.extend([0u8; 0x10]);
        expected.extend(&tail);
        expected.extend([0u8; 0x8]);
        assert_eq!(buf, expected);
        assert_eq!(
            composite.place(0x0F, Segment::Zero(2)),
            Err(FormatError::BadValue {
                what: "composite layout"
            })
        );
        assert_eq!(
            composite.place(0x3F, Segment::Zero(2)),
            Err(FormatError::BadValue {
                what: "composite layout"
            })
        );
    }

    #[test]
    fn sha256_range_hashes_across_chunks() {
        let data: Vec<u8> = (0..CHUNK_LEN * 2 + 5).map(|i| i as u8).collect();
        let expected: [u8; 32] = Sha256::digest(&data[3..]).into();
        assert_eq!(
            sha256_range(&data[..], 3, data.len() as u64 - 3, "data").unwrap(),
            expected
        );
    }

    #[cfg(unix)]
    #[test]
    fn file_source_reads_a_read_only_file_without_changing_it() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("input.bin");
        fs::write(&path, b"citrus input").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
        let source = FileSource::open(&path).unwrap();
        let mut buf = [0u8; 5];
        source.read_exact_at(7, &mut buf).unwrap();
        assert_eq!((&buf, source.len()), (b"input", 12));
        drop(source);
        assert_eq!(fs::read(&path).unwrap(), b"citrus input");
    }

    /// Runs `f` on a thread and fails the test when it does not return in 5 s (a FIFO open).
    #[cfg(unix)]
    fn within_5s<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(f()).unwrap());
        rx.recv_timeout(std::time::Duration::from_secs(5))
            .expect("opening blocked")
    }

    #[cfg(unix)]
    #[test]
    fn fifos_are_refused_not_opened() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("pipe");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        let path = fifo.clone();
        let err = within_5s(move || FileSource::open(&path).err().map(|e| e.to_string()));
        assert!(err.unwrap().contains("not a regular file"));
        let path = fifo.clone();
        assert!(within_5s(move || LazyFile::open(&path).is_err()));
        let path = fifo.clone();
        assert!(within_5s(move || crate::keys::load_key_file(&path).is_err()));
    }
}
