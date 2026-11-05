//! Building a CCI or NCCH project as an installable CIA (makerom's `-ccitocia`, and `-f cia` of a
//! single CXI or CFA).

use std::io;
use std::path::Path;

use super::modified::{self, CryptoMode};
use super::{
    BuildError, BuildSummary, CONTENT_ALIGN, Stop, build_ncch_image, is_inside, read_all,
    read_error, write_image,
};
use crate::formats::cia::{
    CiaHeader, CiaLayout, SMDH_LEN, build_cia_header, build_cia_meta, place_contents,
};
use crate::formats::ncch::NcchHeader;
use crate::formats::ncsd::{
    CCI_HEADER_LEN, CciHeaderSpec, NcsdHeader, build_cci_header, card_layout,
};
use crate::formats::ticket::build_ticket;
use crate::formats::tmd::{Tmd, build_tmd};
use crate::io::{Composite, ReadAt, Segment, Window, copy_range};
use crate::keys::KeySet;
use crate::output::Cancel;
use crate::pki::RETAIL_CERT_CHAIN;
use crate::project::{Container, LoadedProject};

/// NCCH content types of a system update (1) and an extended system update (5): such a partition
/// (the card's update partition 7) is left out of the CIA, as makerom does by default.
const UPDATE_CONTENT_TYPES: [u8; 2] = [1, 5];

/// Builds the CCI or NCCH `project` as a CIA at `target`: every partition of a CCI but a system
/// update becomes a content with the same index (an NCCH project's one NCCH becomes content 0),
/// stored without the CIA's encryption. With `mode` `None` (an unchanged project) each
/// NCCH is rebuilt exactly, encrypted as on the card; with `Some`, by the modified build. Ticket and
/// TMD are generated (title ID from content 0, title version from the CCI header or 0 for an NCCH,
/// zero title key) and carry no valid signature, so installing needs signature patches. A CFA gets
/// no meta section.
pub fn build_cia_from_project(
    project: &LoadedProject,
    mode: Option<CryptoMode>,
    keys: &KeySet,
    target: &Path,
    inputs: &[&Path],
    force: bool,
    cancel: &Cancel,
) -> Result<BuildSummary, BuildError> {
    if !matches!(project.manifest.container, Container::Cci | Container::Ncch) {
        return Err(BuildError::Invalid(format!(
            "this is a {} project; only a CCI or NCCH project can be built as a CIA",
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
    if mode.is_none() {
        if let Some(path) = project.first_change() {
            return Err(BuildError::Modified { path });
        }
    }
    let root = &project.root;
    let title_version = match project.manifest.container {
        Container::Cci => {
            let cci = project.manifest.cci_part()?;
            NcsdHeader::parse(&read_all(root, &cci.header.file, CCI_HEADER_LEN)?)?.title_version
        }
        // makerom's version for a CXI: its ExHeader remaster version as the major version
        _ => match &project.manifest.content[0].ncch.exheader {
            Some(blob) => {
                let exheader = read_exheader(root, &blob.file)?;
                (u16::from_le_bytes([exheader[0x0E], exheader[0x0F]]) << 10) & 0xFC00
            }
            None => 0,
        },
    };
    let patches = crate::layeredfs::read_patches(project)?;
    let code = crate::layeredfs::code_content(project).map(|(position, _)| position);
    if !patches.is_empty() && code.is_none() {
        return Err(BuildError::Invalid(
            "patches/ holds patches, but no partition has code".to_string(),
        ));
    }
    let mut positions = Vec::new();
    for (i, content) in project.manifest.content.iter().enumerate() {
        let header = NcchHeader::parse(&read_all(root, &content.ncch.header.file, 0x200)?)?;
        if !UPDATE_CONTENT_TYPES.contains(&header.content_type()) {
            positions.push(i);
        }
    }
    positions.sort_by_key(|&i| project.manifest.content[i].index);
    let Some(&first) = positions.first() else {
        return Err(BuildError::Invalid(
            "the project has no content to install (only a system update)".to_string(),
        ));
    };
    if project.manifest.content[first].index != 0 {
        return Err(BuildError::Invalid(
            "the project has no content 0".to_string(),
        ));
    }

    struct Content {
        index: u16,
        size: u64,
        hash: [u8; 32],
        image: Window<Box<dyn ReadAt + Send>>,
    }
    let mut contents = Vec::new();
    let mut title_id = 0;
    let mut broken = vec!["ticket".to_string(), "TMD".to_string()];
    for &position in &positions {
        let content = &project.manifest.content[position];
        let image = match mode {
            None => build_ncch_image(project, content, keys, cancel)?,
            Some(mode) => {
                modified::build_modified_ncch(
                    project,
                    content,
                    &project.changes[position],
                    if code == Some(position) {
                        &patches
                    } else {
                        &[]
                    },
                    mode,
                    keys,
                    cancel,
                )?
                .image
            }
        };
        if mode.is_some() {
            // a changed NCCH no longer matches its header (and maybe access descriptor) signature
            broken.extend(super::broken_ncch_signatures(
                project,
                position,
                &*image,
                &format!("content {:04x} ", content.index),
            )?);
        }
        let mut raw = vec![0u8; 0x200];
        image
            .read_exact_at(0, &mut raw)
            .map_err(|source| read_error("project", source))?;
        let header = NcchHeader::parse(&raw)?;
        if content.index == 0 {
            title_id = header.program_id;
        }
        // The content is the NCCH itself; the partition's block padding is dropped.
        let image = Window::new(image, 0, header.content_size, "NCCH")?;
        let hash =
            copy_range(&image, 0, image.len(), &mut io::sink(), cancel).map_err(|source| {
                if cancel.is_cancelled() {
                    BuildError::Cancelled
                } else {
                    read_error("project", source)
                }
            })?;
        contents.push(Content {
            index: content.index,
            size: image.len(),
            hash,
            image,
        });
    }

    let first = &project.manifest.content[first];
    let exheader = match &first.ncch.exheader {
        Some(blob) => Some(read_exheader(root, &blob.file)?),
        None => None,
    };
    // A program's save size, low 32 bits, as makerom reads it; none for a CFA.
    let save_size = exheader.as_ref().map_or(0, |exheader| {
        u32::from_le_bytes(exheader[0x1C0..0x1C4].try_into().expect("4 bytes"))
    });
    let icon = match first
        .ncch
        .exefs
        .iter()
        .flat_map(|exefs| &exefs.files)
        .find(|file| file.name == "icon")
    {
        Some(file) => {
            // The same rule as for an edited icon in a CIA: the meta keeps only a real SMDH.
            let rel = &file.file.file;
            let len = super::open(root, rel)?.len();
            if len != SMDH_LEN as u64 {
                return Err(BuildError::Invalid(format!(
                    "{rel} is {len:#x} bytes; an SMDH icon is {SMDH_LEN:#x} bytes"
                )));
            }
            Some(read_all(root, rel, SMDH_LEN as u64)?)
        }
        None => None,
    };
    let meta = match &exheader {
        Some(exheader) => build_cia_meta(exheader, icon.as_deref()),
        None => Vec::new(),
    };
    let indices: Vec<u16> = contents.iter().map(|c| c.index).collect();
    let ticket = build_ticket(title_id, title_version, &indices);
    let entries: Vec<(u16, u64, [u8; 32])> =
        contents.iter().map(|c| (c.index, c.size, c.hash)).collect();
    let tmd = build_tmd(title_id, title_version, save_size, &entries);
    let mut content_size = 0u64;
    for c in &contents {
        content_size = content_size.next_multiple_of(CONTENT_ALIGN) + c.size;
    }
    let header = build_cia_header(
        RETAIL_CERT_CHAIN.len() as u32,
        ticket.len() as u32,
        tmd.len() as u32,
        meta.len() as u32,
        content_size,
        &indices,
    );
    let parsed = CiaHeader::parse(&header)?;
    let layout = CiaLayout::compute(&parsed)?;
    let placed = place_contents(&parsed, &layout, &Tmd::parse(&tmd)?)?;

    let mut image = Composite::new(layout.end);
    image.place(0, Segment::Bytes(header))?;
    image.place(
        layout.cert_offset,
        Segment::Bytes(RETAIL_CERT_CHAIN.to_vec()),
    )?;
    image.place(layout.ticket_offset, Segment::Bytes(ticket))?;
    image.place(layout.tmd_offset, Segment::Bytes(tmd))?;
    for (content, place) in contents.into_iter().zip(&placed) {
        image.place(place.offset, Segment::Source(Box::new(content.image)))?;
    }
    if let Some(offset) = layout.meta_offset {
        image.place(offset, Segment::Bytes(meta))?;
    }
    let bytes = write_image(&image, target, inputs, force, cancel, &mut |_| {
        project
            .changed_since_load()
            .map(|path| Stop::Changed { path })
    })?;
    Ok(BuildSummary {
        bytes,
        identical: false,
        broken_signatures: broken,
    })
}

/// The NCCH partition ID makerom gives partition `index` (1–7) of a card whose partition 0 has
/// the partition ID `card_id` (`GetNewNcchIdForCci`).
fn card_partition_id(card_id: u64, index: u16) -> u64 {
    (card_id & 0xFFFF_FFFF_FFFF) | (u64::from(index) + 4) << 48
}

/// Builds the CIA `project` of a game as a CCI at `target` (makerom's `-ciatocci`): each content
/// becomes the partition of the same index, back to back from 0x4000, under a header made by
/// makerom's card rules (see [`card_layout`]). With `mode` `None` (an unchanged project) each NCCH
/// is rebuilt exactly; with `Some`, by the modified build. The initial data uses the fixed zero
/// key (card crypto type 3) and the header carries no signature. The output ends after the last
/// partition.
pub fn build_cci_from_cia_project(
    project: &LoadedProject,
    mode: Option<CryptoMode>,
    keys: &KeySet,
    target: &Path,
    inputs: &[&Path],
    force: bool,
    cancel: &Cancel,
) -> Result<BuildSummary, BuildError> {
    if project.manifest.container != Container::Cia {
        return Err(BuildError::Invalid(format!(
            "this is a {} project; only a CIA project can be built as a CCI",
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
    if mode.is_none() {
        if let Some(path) = project.first_change() {
            return Err(BuildError::Modified { path });
        }
    }
    let root = &project.root;
    let cia = project.manifest.cia_part()?;
    let tmd = Tmd::parse(&read_all(root, &cia.tmd.file, crate::reader::cia::TMD_CAP)?)?;
    let kind = match tmd.title_id >> 32 {
        0x0004_0000 => None,
        0x0004_000E => Some("an update".to_string()),
        0x0004_008C => Some("a DLC".to_string()),
        category => Some(format!("of title category {category:08X}")),
    };
    if let Some(kind) = kind {
        return Err(BuildError::Invalid(format!(
            "this CIA is {kind}; only games can be built as a CCI"
        )));
    }
    let contents = &project.manifest.content;
    if contents.len() > 8 {
        return Err(BuildError::Invalid(
            "a CCI holds at most 8 contents".to_string(),
        ));
    }
    if let Some(content) = contents.iter().find(|content| content.index >= 8) {
        return Err(BuildError::Invalid(format!(
            "content {:04x} has no partition on a card (indices 0 to 7)",
            content.index
        )));
    }
    let header_of = |position: usize| -> Result<NcchHeader, BuildError> {
        Ok(NcchHeader::parse(&read_all(
            root,
            &contents[position].ncch.header.file,
            0x200,
        )?)?)
    };
    let Some(first) = contents.iter().position(|content| content.index == 0) else {
        return Err(BuildError::Invalid(
            "content 0000 is missing; it becomes partition 0".to_string(),
        ));
    };
    // makerom keys the card on partition 0's partition ID: media ID, initial data key Y and the
    // IDs of the other partitions (program ID = that ID)
    let card_id = header_of(first)?.partition_id;
    let mut positions: Vec<usize> = (0..contents.len()).collect();
    positions.sort_by_key(|&i| contents[i].index);
    for &position in &positions {
        let content = &contents[position];
        if content.index == 0 {
            continue;
        }
        let header = header_of(position)?;
        let expected = card_partition_id(card_id, content.index);
        if header.partition_id != expected || header.program_id != card_id {
            return Err(BuildError::Invalid(format!(
                "content {:04x}: its NCCH IDs do not follow the card layout (partition ID {:016X}, \
                 expected {expected:016X}); rewriting them is not supported",
                content.index, header.partition_id
            )));
        }
    }
    let patches = crate::layeredfs::read_patches(project)?;
    let code = crate::layeredfs::code_content(project).map(|(position, _)| position);
    if !patches.is_empty() && code.is_none() {
        return Err(BuildError::Invalid(
            "patches/ holds patches, but no content has code".to_string(),
        ));
    }

    let mut table = Vec::new();
    let mut parts = Vec::new();
    let mut offset = CCI_HEADER_LEN;
    let mut partition0 = [0u8; 0x100];
    let mut broken = vec!["NCSD header".to_string()];
    for &position in &positions {
        let content = &contents[position];
        let image = match mode {
            None => build_ncch_image(project, content, keys, cancel)?,
            Some(mode) => {
                modified::build_modified_ncch(
                    project,
                    content,
                    &project.changes[position],
                    if code == Some(position) {
                        &patches
                    } else {
                        &[]
                    },
                    mode,
                    keys,
                    cancel,
                )?
                .image
            }
        };
        if mode.is_some() {
            broken.extend(super::broken_ncch_signatures(
                project,
                position,
                &*image,
                &format!("partition {} ", content.index),
            )?);
        }
        let mut raw = vec![0u8; 0x200];
        image
            .read_exact_at(0, &mut raw)
            .map_err(|source| read_error("project", source))?;
        let header = NcchHeader::parse(&raw)?;
        if content.index == 0 {
            partition0.copy_from_slice(&raw[0x100..0x200]);
        }
        // the partition is the NCCH itself, its block padding zero
        let image = Window::new(image, 0, header.content_size, "NCCH")?;
        let size = image.len().next_multiple_of(0x200);
        table.push((content.index as u8, offset, size, header.partition_id));
        parts.push((offset, image));
        offset += size;
    }
    let used = offset;
    let layout = card_layout(used, u64::from(tmd.save_data_size))?;
    let header = build_cci_header(&CciHeaderSpec {
        media_id: card_id,
        partitions: &table,
        layout,
        used,
        title_version: tmd.title_version,
        partition0_header: &partition0,
        card_id,
    })?;
    let mut image = Composite::new(used);
    image.place(0, Segment::Bytes(header))?;
    for (offset, part) in parts {
        image.place(offset, Segment::Source(Box::new(part)))?;
    }
    let bytes = write_image(&image, target, inputs, force, cancel, &mut |_| {
        project
            .changed_since_load()
            .map(|path| Stop::Changed { path })
    })?;
    Ok(BuildSummary {
        bytes,
        identical: false,
        broken_signatures: broken,
    })
}
/// A project's ExHeader, whole: fields are read at fixed places.
fn read_exheader(root: &Path, file: &str) -> Result<Vec<u8>, BuildError> {
    let exheader = read_all(root, file, 0x800)?;
    if exheader.len() < 0x800 {
        return Err(BuildError::Invalid(format!(
            "{file} is shorter than an ExHeader"
        )));
    }
    Ok(exheader)
}

#[cfg(test)]
mod exheader_tests {
    use super::*;

    #[test]
    fn a_short_exheader_gives_an_error_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("exheader.bin"), [0u8; 16]).unwrap();
        let e = read_exheader(dir.path(), "exheader.bin").unwrap_err();
        assert!(e.to_string().contains("shorter"), "{e}");
    }
}
