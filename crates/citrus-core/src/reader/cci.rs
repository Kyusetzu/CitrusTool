//! A game card image (CCI) down to its NCCH partitions.

use std::ops::Range;

use crate::error::ReadError;
use crate::formats::FormatError;
use crate::formats::ncsd::{CCI_HEADER_LEN, NcsdHeader, Partition};
use std::io;

use crate::io::{CHUNK_LEN, ReadAt, Window, read_bounded};
use crate::keys::KeySet;
use crate::output::Cancel;
use crate::reader::NcchReader;

/// An opened CCI: its header and partition table, checked against the file length.
#[derive(Debug)]
pub struct CciReader<S> {
    source: S,
    header: NcsdHeader,
}

impl<S: ReadAt> CciReader<S> {
    /// Opens the CCI in `source`; the file must hold every partition.
    pub fn open(source: S) -> Result<CciReader<S>, ReadError> {
        if source.len() < CCI_HEADER_LEN {
            return Err(FormatError::WrongFormat { format: "CCI" }.into());
        }
        let bytes = read_bounded(&source, 0, CCI_HEADER_LEN, CCI_HEADER_LEN, "CCI header")?;
        let header = NcsdHeader::parse(&bytes)?;
        if source.len() < header.used_end() {
            return Err(FormatError::OutOfBounds {
                what: "CCI partitions (the file is shorter)",
            }
            .into());
        }
        Ok(CciReader { source, header })
    }

    pub fn header(&self) -> &NcsdHeader {
        &self.header
    }

    pub fn source(&self) -> &S {
        &self.source
    }

    /// The present partitions, by ascending index.
    pub fn partitions(&self) -> Vec<Partition> {
        self.header.partitions.iter().flatten().copied().collect()
    }

    /// The NCCH of `partition`.
    pub fn ncch(
        &self,
        partition: &Partition,
        keys: &KeySet,
    ) -> Result<NcchReader<Window<&S>>, ReadError> {
        let window = Window::new(
            &self.source,
            partition.offset,
            partition.size,
            "CCI partition",
        )?;
        NcchReader::open(window, keys)
    }

    /// The fill byte of the image: the byte at 0x1500 (0xFF for retail images, 0x00 for
    /// development ones), which every gap and the tail consist of.
    pub fn fill_byte(&self) -> Result<u8, ReadError> {
        let mut byte = [0u8; 1];
        self.source
            .read_exact_at(0x1500, &mut byte)
            .map_err(|source| ReadError::Io {
                what: "CCI header",
                source,
            })?;
        Ok(byte[0])
    }

    /// The first gap between partitions (`"gap before partition N"`) that is not entirely `fill`,
    /// with its length in bytes; `None` when every one is. The tail is not a gap: see
    /// [`CciReader::tail`].
    pub fn bad_fill(&self, fill: u8, cancel: &Cancel) -> Result<Option<(String, u64)>, ReadError> {
        let used = self.header.used_end();
        let partitions = self.partitions();
        for gap in self.gaps()?.into_iter().filter(|gap| gap.start < used) {
            if !self.all_fill(&gap, fill, cancel)? {
                let next = partitions
                    .iter()
                    .find(|p| p.offset == gap.end)
                    .map_or(0, |p| p.index);
                return Ok(Some((
                    format!("gap before partition {next}"),
                    gap.end - gap.start,
                )));
            }
        }
        Ok(None)
    }

    /// The bytes after the last partition when they are not entirely `fill` (data a build must
    /// keep); `None` for a trimmed image or a blank tail.
    pub fn tail(&self, fill: u8, cancel: &Cancel) -> Result<Option<Range<u64>>, ReadError> {
        let tail = self.header.used_end().min(self.source.len())..self.source.len();
        if tail.is_empty() || self.all_fill(&tail, fill, cancel)? {
            Ok(None)
        } else {
            Ok(Some(tail))
        }
    }

    /// Whether every byte of `range` is `fill`.
    fn all_fill(&self, range: &Range<u64>, fill: u8, cancel: &Cancel) -> Result<bool, ReadError> {
        let mut buf = vec![0u8; CHUNK_LEN];
        let mut at = range.start;
        while at < range.end {
            if cancel.is_cancelled() {
                return Err(ReadError::Io {
                    what: "CCI",
                    source: io::Error::new(io::ErrorKind::Interrupted, "cancelled"),
                });
            }
            let n = (range.end - at).min(CHUNK_LEN as u64) as usize;
            self.source
                .read_exact_at(at, &mut buf[..n])
                .map_err(|source| ReadError::Io {
                    what: "CCI",
                    source,
                })?;
            if buf[..n].iter().any(|&b| b != fill) {
                return Ok(false);
            }
            at += n as u64;
        }
        Ok(true)
    }

    /// Every byte range of `[0x4000, file length)` that no partition covers.
    pub fn gaps(&self) -> Result<Vec<Range<u64>>, FormatError> {
        let mut spans = Vec::with_capacity(9);
        spans.push(0..CCI_HEADER_LEN);
        spans.extend(
            self.partitions()
                .iter()
                .map(|p| p.offset..p.offset + p.size),
        );
        crate::project::gaps(self.source.len(), &spans)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::{CheckOutcome, check_ncch};
    use crate::test_support::cci::{CciSpec, build_cci};
    use crate::test_support::ncch::dummy_keys;

    fn image(trimmed: bool) -> Vec<u8> {
        let mut spec = CciSpec::sample(&dummy_keys());
        spec.trimmed = trimmed;
        build_cci(&spec)
    }

    #[test]
    fn sample_opens_and_lists_partitions() {
        let image = image(false);
        let cci = CciReader::open(&image[..]).unwrap();
        let indices: Vec<u8> = cci.partitions().iter().map(|p| p.index).collect();
        assert_eq!(indices, [0, 1, 7]);
    }

    #[test]
    fn partition_ncch_opens_with_keys() {
        let image = image(false);
        let cci = CciReader::open(&image[..]).unwrap();
        let ncch = cci.ncch(&cci.partitions()[0], &dummy_keys()).unwrap();
        let checks = check_ncch(&ncch).unwrap();
        assert!(!checks.is_empty());
        assert!(checks.iter().all(|c| c.outcome == CheckOutcome::Good));
    }

    #[test]
    fn short_file_is_refused() {
        let image = image(true);
        assert!(CciReader::open(&image[..image.len() - 1]).is_err());
        assert!(CciReader::open(&image[..]).is_ok());
    }

    #[test]
    fn gaps_cover_the_tail() {
        let full = image(false);
        let cci = CciReader::open(&full[..]).unwrap();
        let used = cci.header().used_end();
        let gaps = cci.gaps().unwrap();
        assert_eq!(gaps.len(), 1);
        assert_eq!(gaps[0], used..full.len() as u64);
        let trimmed = image(true);
        assert!(
            CciReader::open(&trimmed[..])
                .unwrap()
                .gaps()
                .unwrap()
                .is_empty()
        );
    }
}
