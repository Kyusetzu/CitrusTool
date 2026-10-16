//! Verifying the IVFC hash tree of a RomFS region.

use std::io;

use sha2::{Digest, Sha256};

use crate::error::ReadError;
use crate::formats::FormatError;
use crate::formats::ivfc::{IVFC_HEADER_LEN, IvfcHeader, IvfcLayout, IvfcLevel};
use crate::io::{CHUNK_LEN, ReadAt, Window, read_bounded};
use crate::output::Cancel;

/// Largest hash level (or master hash) read into memory.
pub const MAX_HASH_LEVEL: u64 = 0x400_0000;
const HASH_LEN: usize = 32;

/// An IVFC region whose every hash checked out.
#[derive(Debug)]
pub struct VerifiedIvfc<'a, S: ?Sized> {
    pub header: IvfcHeader,
    pub layout: IvfcLayout,
    data: Window<&'a S>,
}

impl<'a, S: ReadAt + ?Sized> VerifiedIvfc<'a, S> {
    /// Level 2: the RomFS image, `levels[2].size` bytes.
    pub fn data(&self) -> &Window<&'a S> {
        &self.data
    }
}

/// SHA-256 of every zero-padded block of `level`: the level above it in the IVFC tree.
pub fn level_hashes<S: ReadAt + ?Sized>(
    level: &S,
    info: IvfcLevel,
    cancel: &Cancel,
) -> Result<Vec<u8>, ReadError> {
    let block = info.block_size() as usize;
    let per_chunk = (CHUNK_LEN / block).max(1);
    let mut buf = vec![0u8; per_chunk * block];
    let mut hashes = Vec::with_capacity(info.blocks() as usize * 32);
    let mut at = 0u64;
    while at < info.size {
        if cancel.is_cancelled() {
            return Err(ReadError::Io {
                what: "RomFS",
                source: io::Error::new(io::ErrorKind::Interrupted, "cancelled"),
            });
        }
        let n = (info.size - at).min(buf.len() as u64) as usize;
        let padded = n.next_multiple_of(block);
        buf[n..padded].fill(0);
        level
            .read_exact_at(at, &mut buf[..n])
            .map_err(|source| ReadError::Io {
                what: "RomFS",
                source,
            })?;
        for chunk in buf[..padded].chunks_exact(block) {
            hashes.extend_from_slice(&Sha256::digest(chunk));
        }
        at += n as u64;
    }
    Ok(hashes)
}

/// Checks the master hash, both hash levels and every block of the data level of the IVFC region
/// in `romfs`.
pub fn verify_ivfc<'a, S: ReadAt + ?Sized>(
    romfs: &'a S,
    cancel: &Cancel,
) -> Result<VerifiedIvfc<'a, S>, ReadError> {
    let head = read_bounded(
        romfs,
        0,
        IVFC_HEADER_LEN as u64,
        IVFC_HEADER_LEN as u64,
        "IVFC header",
    )?;
    let header = IvfcHeader::parse(&head)?;
    let layout = IvfcLayout::compute(&header)?;
    if layout.end > romfs.len() {
        return Err(FormatError::OutOfBounds {
            what: "IVFC levels",
        }
        .into());
    }
    let [l0, l1, l2] = header.levels;
    let master = read_bounded(
        romfs,
        layout.master_offset,
        header.master_hash_size.into(),
        MAX_HASH_LEVEL,
        "IVFC master hash",
    )?;
    let level0 = read_bounded(
        romfs,
        layout.level0_offset,
        l0.size,
        MAX_HASH_LEVEL,
        "IVFC level 0",
    )?;
    let level1 = read_bounded(
        romfs,
        layout.level1_offset,
        l1.size,
        MAX_HASH_LEVEL,
        "IVFC level 1",
    )?;
    check_level(
        romfs,
        layout.level0_offset,
        l0,
        &master,
        "IVFC level 0",
        cancel,
    )?;
    check_level(
        romfs,
        layout.level1_offset,
        l1,
        &level0,
        "IVFC level 1",
        cancel,
    )?;
    check_level(
        romfs,
        layout.data_offset,
        l2,
        &level1,
        "IVFC level 2",
        cancel,
    )?;
    Ok(VerifiedIvfc {
        header,
        layout,
        data: Window::new(romfs, layout.data_offset, l2.size, "IVFC level 2")?,
    })
}

/// Checks every full block (zero padding included) of the level at `offset` against `hashes`.
fn check_level<S: ReadAt + ?Sized>(
    romfs: &S,
    offset: u64,
    level: IvfcLevel,
    hashes: &[u8],
    what: &'static str,
    cancel: &Cancel,
) -> Result<(), ReadError> {
    let block = level.block_size() as usize;
    let per_chunk = (CHUNK_LEN / block).max(1);
    let mut buf = vec![0u8; block * per_chunk];
    let blocks = level.blocks() as usize;
    let mut done = 0usize;
    while done < blocks {
        if cancel.is_cancelled() {
            return Err(ReadError::Io {
                what,
                source: io::Error::new(io::ErrorKind::Interrupted, "cancelled"),
            });
        }
        let count = per_chunk.min(blocks - done);
        let chunk = &mut buf[..count * block];
        romfs
            .read_exact_at(offset + (done * block) as u64, chunk)
            .map_err(|source| ReadError::Io { what, source })?;
        for (i, data) in chunk.chunks_exact(block).enumerate() {
            let at = (done + i) * HASH_LEN;
            let expected = hashes
                .get(at..at + HASH_LEN)
                .ok_or(FormatError::HashMismatch { what })?;
            if Sha256::digest(data)[..] != *expected {
                return Err(FormatError::HashMismatch { what }.into());
            }
        }
        done += count;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ReadError;
    use crate::formats::FormatError;
    use crate::io::ReadAt;
    use crate::output::Cancel;
    use crate::test_support::romfs::build_ivfc;

    fn data() -> Vec<u8> {
        (0..0x2345).map(|i| (i * 7) as u8).collect()
    }

    #[test]
    fn verified_data_reads_level_three() {
        let image = build_ivfc(&data());
        let ivfc = verify_ivfc(&image[..], &Cancel::default()).unwrap();
        let mut buf = vec![0u8; ivfc.data().len() as usize];
        ivfc.data().read_exact_at(0, &mut buf).unwrap();
        assert_eq!(buf, data());
    }

    #[test]
    fn tampered_level_is_named() {
        for (at, what) in [
            (0x1000, "IVFC level 2"),
            (0x5000, "IVFC level 1"),
            (0x4000, "IVFC level 0"),
        ] {
            let mut image = build_ivfc(&data());
            image[at] ^= 1;
            assert!(
                matches!(verify_ivfc(&image[..], &Cancel::default()),
                    Err(ReadError::Format(FormatError::HashMismatch { what: w })) if w == what),
                "flip at {at:#x}"
            );
        }
    }
}
