//! The information `info` shows about a CIA, gathered in one model for every front end.

use crate::error::ReadError;
use crate::formats::FormatError;
use crate::formats::cia::{CiaContent, CiaHeader, CiaLayout, CiaMeta};
use crate::formats::es::Certificate;
use crate::formats::exefs::ExeFsHeader;
use crate::formats::exheader::ExHeader;
use crate::formats::ncch::NcchHeader;
use crate::formats::ncsd::{NcsdHeader, Partition};
use crate::formats::ticket::Ticket;
use crate::formats::tmd::Tmd;
use crate::io::ReadAt;
use crate::keys::{KeyName, KeySet};
use crate::reader::{CciReader, CiaReader, HashCheck, NcchReader, check_ncch};

/// Everything known about a CIA.
#[derive(Debug)]
pub struct CiaInfo {
    pub header: CiaHeader,
    pub layout: CiaLayout,
    pub certificates: Vec<Certificate>,
    pub ticket: Ticket,
    pub tmd: Tmd,
    pub meta: Option<Result<CiaMeta, FormatError>>,
    pub contents: Vec<ContentInfo>,
}

/// One content of the CIA and what could be read of its NCCH.
#[derive(Debug)]
pub struct ContentInfo {
    pub content: CiaContent,
    pub ncch: Result<NcchInfo, ReadError>,
}

/// What could be read of an NCCH. `exheader` and `exefs` are `None` when the NCCH has none.
#[derive(Debug)]
pub struct NcchInfo {
    pub header: NcchHeader,
    pub stripped: bool,
    pub missing_keys: Vec<KeyName>,
    /// The key set's seed for the title fails the seed check (see [`NcchReader::wrong_seed`]).
    pub wrong_seed: bool,
    pub exheader: Option<Result<ExHeader, ReadError>>,
    pub exefs: Option<Result<ExeFsHeader, ReadError>>,
    pub checks: Result<Vec<HashCheck>, ReadError>,
}

/// Reads everything `info` shows, as far as `keys` allow.
pub fn inspect_cia<S: ReadAt>(cia: &CiaReader<S>, keys: &KeySet) -> CiaInfo {
    CiaInfo {
        header: cia.header().clone(),
        layout: cia.layout().clone(),
        certificates: cia.certificates().to_vec(),
        ticket: cia.ticket().clone(),
        tmd: cia.tmd().clone(),
        meta: cia.meta().cloned(),
        contents: cia
            .contents()
            .iter()
            .map(|content| ContentInfo {
                content: content.clone(),
                ncch: cia.ncch(content, keys).map(|ncch| inspect_ncch_file(&ncch)),
            })
            .collect(),
    }
}

/// Reads everything `info` shows of one NCCH, as far as the keys it was opened with allow.
pub fn inspect_ncch_file<S: ReadAt>(ncch: &NcchReader<S>) -> NcchInfo {
    let header = ncch.header().clone();
    let exheader = (header.exheader_size > 0).then(|| {
        ncch.exheader().and_then(|bytes| {
            Ok(ExHeader::parse(
                &bytes.expect("the header has an ExHeader"),
            )?)
        })
    });
    let exefs = header.exefs.is_present().then(|| {
        ncch.exefs()
            .map(|exefs| exefs.expect("the header has an ExeFS").header().clone())
    });
    NcchInfo {
        stripped: ncch.is_stripped(),
        missing_keys: ncch.missing_keys(),
        wrong_seed: ncch.wrong_seed().is_some(),
        exheader,
        exefs,
        checks: check_ncch(ncch),
        header,
    }
}

/// Everything `info` shows about a CCI. Only structural header fields are kept: the initial
/// data and card device info (key material) are never read into it.
#[derive(Debug)]
pub struct CciInfo {
    pub header: NcsdHeader,
    pub partitions: Vec<(Partition, Result<NcchInfo, ReadError>)>,
    /// The byte at 0x1500, which fills every gap of a CCI made by Nintendo's tools.
    pub fill: Option<u8>,
}

/// Reads everything `info` shows of `cci`, as far as `keys` allow.
pub fn inspect_cci<S: ReadAt>(cci: &CciReader<S>, keys: &KeySet) -> CciInfo {
    let mut fill = [0u8; 1];
    let fill = cci
        .source()
        .read_exact_at(0x1500, &mut fill)
        .ok()
        .map(|()| fill[0]);
    CciInfo {
        header: cci.header().clone(),
        partitions: cci
            .partitions()
            .into_iter()
            .map(|p| (p, cci.ncch(&p, keys).map(|ncch| inspect_ncch_file(&ncch))))
            .collect(),
        fill,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::cci::{CciSpec, build_cci};
    use crate::test_support::ncch::dummy_keys;

    #[test]
    fn cci_info_never_holds_initial_data() {
        let mut image = build_cci(&CciSpec::sample(&dummy_keys()));
        image[0x1000..0x1100].fill(0xA5);
        image[0x1200..0x1300].fill(0xA5);
        let cci = crate::reader::CciReader::open(&image[..]).unwrap();
        let info = inspect_cci(&cci, &dummy_keys());
        let indices: Vec<u8> = info.partitions.iter().map(|(p, _)| p.index).collect();
        assert_eq!(indices, [0, 1, 7]);
        assert!(info.partitions.iter().all(|(_, ncch)| ncch.is_ok()));
        let debug = format!("{info:?}");
        assert!(!debug.contains("a5a5a5a5") && !debug.contains("165, 165, 165"));
    }
}
