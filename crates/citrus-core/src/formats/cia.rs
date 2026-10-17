//! The CIA container: header, section layout, content placement and meta.

use super::tmd::{ContentChunk, Tmd};
use super::{FormatError, read_u16_le, read_u32_le, read_u64_le};

pub const CIA_HEADER_LEN: usize = 0x2020;
const SECTION_ALIGN: u64 = 64;
const CONTENT_ALIGN: u64 = 16;
const CONTENT_INDEX: usize = 0x20;
const META_HEADER_LEN: usize = 0x400;
/// The size of an SMDH icon.
pub const SMDH_LEN: usize = 0x36C0;

/// The CIA header: section sizes and the content index bitarray.
#[derive(Debug, Clone)]
pub struct CiaHeader {
    pub cert_size: u32,
    pub ticket_size: u32,
    pub tmd_size: u32,
    pub meta_size: u32,
    pub content_size: u64,
    content_index: Box<[u8]>,
}

impl CiaHeader {
    pub fn parse(bytes: &[u8]) -> Result<CiaHeader, FormatError> {
        if bytes.len() < 4 || read_u32_le(bytes, 0) as usize != CIA_HEADER_LEN {
            return Err(FormatError::WrongFormat { format: "CIA" });
        }
        let header = super::header_bytes(bytes, CIA_HEADER_LEN, "CIA header")?;
        if read_u16_le(header, 0x04) != 0 {
            return Err(FormatError::Unsupported { what: "CIA type" });
        }
        match read_u16_le(header, 0x06) {
            0 => {}
            0xFF => return Err(FormatError::Unsupported { what: "SimpleCIA" }),
            _ => {
                return Err(FormatError::BadValue {
                    what: "CIA format version",
                });
            }
        }
        let parsed = CiaHeader {
            cert_size: read_u32_le(header, 0x08),
            ticket_size: read_u32_le(header, 0x0C),
            tmd_size: read_u32_le(header, 0x10),
            meta_size: read_u32_le(header, 0x14),
            content_size: read_u64_le(header, 0x18),
            content_index: header[CONTENT_INDEX..].into(),
        };
        for (size, what) in [
            (u64::from(parsed.ticket_size), "CIA ticket size"),
            (u64::from(parsed.tmd_size), "CIA TMD size"),
            (parsed.content_size, "CIA content size"),
        ] {
            if size == 0 {
                return Err(FormatError::BadValue { what });
            }
        }
        Ok(parsed)
    }

    /// Whether the content with TMD index `index` is in the file (MSB-first bitarray).
    pub fn has_content(&self, index: u16) -> bool {
        self.content_index[usize::from(index) / 8] & (0x80 >> (index % 8)) != 0
    }
}

/// Absolute file offsets of the CIA sections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiaLayout {
    pub cert_offset: u64,
    pub ticket_offset: u64,
    pub tmd_offset: u64,
    pub content_offset: u64,
    pub meta_offset: Option<u64>,
    /// End of the last section; the file must be at least this long.
    pub end: u64,
}

fn align(value: u64, to: u64) -> Option<u64> {
    value.checked_next_multiple_of(to)
}

impl CiaLayout {
    /// Places cert, ticket, TMD, content and meta in that order, each non-empty one 64-aligned.
    pub fn compute(header: &CiaHeader) -> Result<CiaLayout, FormatError> {
        let overflow = FormatError::OutOfBounds {
            what: "CIA sections",
        };
        let mut pos = CIA_HEADER_LEN as u64;
        let mut place = |size: u64| -> Option<u64> {
            if size == 0 {
                return Some(pos);
            }
            let offset = align(pos, SECTION_ALIGN)?;
            pos = offset.checked_add(size)?;
            Some(offset)
        };
        let cert_offset = place(header.cert_size.into()).ok_or(overflow.clone())?;
        let ticket_offset = place(header.ticket_size.into()).ok_or(overflow.clone())?;
        let tmd_offset = place(header.tmd_size.into()).ok_or(overflow.clone())?;
        let content_offset = place(header.content_size).ok_or(overflow.clone())?;
        let meta_offset = match header.meta_size {
            0 => None,
            size => Some(place(size.into()).ok_or(overflow)?),
        };
        Ok(CiaLayout {
            cert_offset,
            ticket_offset,
            tmd_offset,
            content_offset,
            meta_offset,
            end: pos,
        })
    }
}

/// A content of the CIA and where it starts in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiaContent {
    pub chunk: ContentChunk,
    /// Absolute offset in the file.
    pub offset: u64,
}

/// ctrtool's placement: TMD order, contents whose index bit is clear are skipped, and each
/// content starts at the 16-aligned sum of the unaligned sizes before it.
pub fn place_contents(
    header: &CiaHeader,
    layout: &CiaLayout,
    tmd: &Tmd,
) -> Result<Vec<CiaContent>, FormatError> {
    let out_of_bounds = FormatError::OutOfBounds {
        what: "CIA content",
    };
    let section_end = layout
        .content_offset
        .checked_add(header.content_size)
        .ok_or(out_of_bounds.clone())?;
    let mut sum = 0u64;
    let mut placed = Vec::new();
    for chunk in tmd.contents.iter().filter(|c| header.has_content(c.index)) {
        let offset = align(sum, CONTENT_ALIGN)
            .and_then(|at| layout.content_offset.checked_add(at))
            .ok_or(out_of_bounds.clone())?;
        match offset.checked_add(chunk.size) {
            Some(end) if end <= section_end => {}
            _ => return Err(out_of_bounds),
        }
        sum = sum.checked_add(chunk.size).ok_or(out_of_bounds.clone())?;
        placed.push(CiaContent {
            chunk: chunk.clone(),
            offset,
        });
    }
    Ok(placed)
}

/// The CIA meta section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiaMeta {
    pub dependencies: Vec<u64>,
    pub core_version: u32,
    pub has_icon: bool,
}

impl CiaMeta {
    pub fn parse(bytes: &[u8]) -> Result<CiaMeta, FormatError> {
        let meta = super::header_bytes(bytes, META_HEADER_LEN, "CIA meta")?;
        Ok(CiaMeta {
            dependencies: (0..48)
                .map(|i| read_u64_le(meta, 8 * i))
                .filter(|&id| id != 0)
                .collect(),
            core_version: read_u32_le(meta, 0x300),
            has_icon: bytes.len() >= META_HEADER_LEN + SMDH_LEN
                && &bytes[META_HEADER_LEN..META_HEADER_LEN + 4] == b"SMDH",
        })
    }
}

/// Puts `icon` (an SMDH, [`SMDH_LEN`] bytes) into the icon slot of the raw meta section `meta`.
/// A meta without an icon is left alone (`Ok(false)`).
pub fn set_meta_icon(meta: &mut [u8], icon: &[u8]) -> Result<bool, FormatError> {
    if !CiaMeta::parse(meta)?.has_icon {
        return Ok(false);
    }
    if icon.len() != SMDH_LEN {
        return Err(FormatError::BadValue { what: "icon size" });
    }
    meta[META_HEADER_LEN..META_HEADER_LEN + SMDH_LEN].copy_from_slice(icon);
    Ok(true)
}

/// Sets the content section size (0x18, u64 LE) of a raw CIA header.
pub fn patch_cia_content_size(header: &mut [u8], content_size: u64) -> Result<(), FormatError> {
    header
        .get_mut(0x18..0x20)
        .ok_or(FormatError::OutOfBounds { what: "CIA header" })?
        .copy_from_slice(&content_size.to_le_bytes());
    Ok(())
}

/// A 0x2020-byte CIA header with the given section sizes; `contents` sets the content index bits.
pub fn build_cia_header(
    cert: u32,
    ticket: u32,
    tmd: u32,
    meta: u32,
    content: u64,
    contents: &[u16],
) -> Vec<u8> {
    let mut header = vec![0u8; 0x2020];
    header[0x00..0x04].copy_from_slice(&0x2020u32.to_le_bytes());
    header[0x08..0x0C].copy_from_slice(&cert.to_le_bytes());
    header[0x0C..0x10].copy_from_slice(&ticket.to_le_bytes());
    header[0x10..0x14].copy_from_slice(&tmd.to_le_bytes());
    header[0x14..0x18].copy_from_slice(&meta.to_le_bytes());
    header[0x18..0x20].copy_from_slice(&content.to_le_bytes());
    for &index in contents {
        header[0x20 + usize::from(index) / 8] |= 0x80 >> (index % 8);
    }
    header
}

/// A CIA meta section from a program's ExHeader, as makerom builds it: the dependency list
/// (ExHeader 0x40..0x1C0), the core version (ExHeader 0x208) and, when given, the SMDH icon.
pub fn build_cia_meta(exheader: &[u8], icon: Option<&[u8]>) -> Vec<u8> {
    let icon = icon.filter(|icon| icon.len() == SMDH_LEN);
    let mut meta = vec![0u8; META_HEADER_LEN + icon.map_or(0, <[u8]>::len)];
    if let Some(dependencies) = exheader.get(0x40..0x1C0) {
        meta[..0x180].copy_from_slice(dependencies);
    }
    if let Some(core) = exheader.get(0x208..0x20C) {
        meta[0x300..0x304].copy_from_slice(core);
    }
    if let Some(icon) = icon {
        meta[META_HEADER_LEN..].copy_from_slice(icon);
    }
    meta
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_header_and_meta_parse_back() {
        let header = super::build_cia_header(0xA00, 0x350, 0xB64, 0x3AC0, 0x5000, &[0, 1]);
        let parsed = CiaHeader::parse(&header).unwrap();
        assert_eq!(
            (
                parsed.cert_size,
                parsed.ticket_size,
                parsed.tmd_size,
                parsed.meta_size
            ),
            (0xA00, 0x350, 0xB64, 0x3AC0)
        );
        assert_eq!(header[0x20], 0xC0);
        let mut exheader = vec![0u8; 0x800];
        exheader[0x40..0x48].copy_from_slice(&0x0004_0130_0000_2402u64.to_le_bytes());
        exheader[0x208..0x20C].copy_from_slice(&2u32.to_le_bytes());
        let mut icon = vec![0u8; SMDH_LEN];
        icon[..4].copy_from_slice(b"SMDH");
        let meta = build_cia_meta(&exheader, Some(&icon));
        assert_eq!(meta.len(), 0x400 + SMDH_LEN);
        let parsed = CiaMeta::parse(&meta).unwrap();
        assert_eq!(
            (parsed.dependencies, parsed.core_version, parsed.has_icon),
            (vec![0x0004_0130_0000_2402], 2, true)
        );
        assert_eq!(build_cia_meta(&exheader, None).len(), 0x400);
    }
    use crate::formats::FormatError;
    use crate::formats::tmd::{ContentChunk, Tmd};
    use crate::test_support::cia::{build_cia_header, build_meta, build_tmd};

    #[test]
    fn cia_content_size_patch() {
        let mut bytes = build_cia_header(0xA00, 0x350, 0xB94, 0, 0x1040, &[0, 2]);
        patch_cia_content_size(&mut bytes, 0x2_0000_0040).unwrap();
        assert_eq!(
            CiaHeader::parse(&bytes).unwrap().content_size,
            0x2_0000_0040
        );
    }

    #[test]
    fn layout_matches_the_observed_retail_offsets() {
        // section sizes of the Tomodachi Life update CIA (two contents, meta present)
        let header = CiaHeader::parse(&build_cia_header(
            0xA00,
            0x350,
            0xB64,
            0x3AC0,
            0x2BDB000,
            &[0, 1],
        ))
        .unwrap();
        let layout = CiaLayout::compute(&header).unwrap();
        assert_eq!(
            (
                layout.cert_offset,
                layout.ticket_offset,
                layout.tmd_offset,
                layout.content_offset
            ),
            (0x2040, 0x2A40, 0x2DC0, 0x3940)
        );
        assert_eq!(
            (layout.meta_offset, layout.end),
            (Some(0x2BDE940), 0x2BE2400)
        );
    }

    #[test]
    fn single_content_tmd_starts_contents_at_0x3900() {
        let header = CiaHeader::parse(&build_cia_header(
            0xA00,
            0x350,
            0xB34,
            0x3AC0,
            0xEB4000,
            &[0],
        ))
        .unwrap();
        assert_eq!(CiaLayout::compute(&header).unwrap().content_offset, 0x3900);
    }

    #[test]
    fn contents_follow_tmd_order_and_skip_absent_indices() {
        let chunk = |id, index, size| ContentChunk {
            id,
            index,
            content_type: 1,
            size,
            hash: [0; 32],
        };
        let tmd = Tmd::parse(&build_tmd(
            1,
            0,
            0,
            &[chunk(2, 0, 0x1008), chunk(5, 1, 0x20), chunk(1, 2, 0x30)],
        ))
        .unwrap();
        let header =
            CiaHeader::parse(&build_cia_header(0xA00, 0x350, 0xB94, 0, 0x1040, &[0, 2])).unwrap();
        let layout = CiaLayout::compute(&header).unwrap();
        let placed = place_contents(&header, &layout, &tmd).unwrap();
        let got: Vec<_> = placed
            .iter()
            .map(|c| (c.chunk.index, c.offset - layout.content_offset))
            .collect();
        assert_eq!(got, [(0, 0), (2, 0x1010)]);
        let small =
            CiaHeader::parse(&build_cia_header(0xA00, 0x350, 0xB94, 0, 0x1030, &[0, 2])).unwrap();
        assert_eq!(
            place_contents(&small, &CiaLayout::compute(&small).unwrap(), &tmd).unwrap_err(),
            FormatError::OutOfBounds {
                what: "CIA content"
            }
        );
    }

    #[test]
    fn non_cia_and_simple_cia_are_rejected() {
        assert_eq!(
            CiaHeader::parse(b"NCCH").unwrap_err(),
            FormatError::WrongFormat { format: "CIA" }
        );
        let mut header = build_cia_header(0xA00, 0x350, 0xB34, 0, 0x1000, &[0]);
        header[6] = 0xFF;
        assert_eq!(
            CiaHeader::parse(&header).unwrap_err(),
            FormatError::Unsupported { what: "SimpleCIA" }
        );
    }

    #[test]
    fn meta_lists_dependencies_core_version_and_icon() {
        let meta = CiaMeta::parse(&build_meta(
            &[0x0004_0130_0000_2402, 0x0004_0130_0000_1502],
            2,
            true,
        ))
        .unwrap();
        assert_eq!(
            (
                meta.dependencies.as_slice(),
                meta.core_version,
                meta.has_icon
            ),
            (&[0x0004_0130_0000_2402, 0x0004_0130_0000_1502][..], 2, true)
        );
    }
}
