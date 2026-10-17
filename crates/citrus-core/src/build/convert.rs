//! Building a CCI project as an installable CIA (makerom's `-ccitocia`).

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
use crate::formats::ncsd::{CCI_HEADER_LEN, NcsdHeader};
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

/// Builds the CCI `project` as a CIA at `target`: every partition but a system update becomes a
/// content with the same index, stored without the CIA's encryption. With `mode` `None` (an unchanged project) each
/// NCCH is rebuilt exactly, encrypted as on the card; with `Some`, by the modified build. Ticket and
/// TMD are generated (title ID from partition 0, title version from the CCI header, zero title key)
/// and carry no valid signature, so installing needs signature patches.
pub fn build_cia_from_cci_project(
    project: &LoadedProject,
    mode: Option<CryptoMode>,
    keys: &KeySet,
    target: &Path,
    inputs: &[&Path],
    force: bool,
    cancel: &Cancel,
) -> Result<BuildSummary, BuildError> {
    if project.manifest.container != Container::Cci {
        return Err(BuildError::Invalid(format!(
            "this is a {} project; only a CCI project can be built as a CIA",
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
    let cci = project.manifest.cci_part()?;
    let ncsd = NcsdHeader::parse(&read_all(root, &cci.header.file, CCI_HEADER_LEN)?)?;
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
            "the CCI has no game partition".to_string(),
        ));
    };
    if project.manifest.content[first].index != 0 {
        return Err(BuildError::Invalid(
            "the CCI has no partition 0".to_string(),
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
        Some(blob) => Some(read_all(root, &blob.file, 0x800)?),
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
    let ticket = build_ticket(title_id, ncsd.title_version, &indices);
    let entries: Vec<(u16, u64, [u8; 32])> =
        contents.iter().map(|c| (c.index, c.size, c.hash)).collect();
    let tmd = build_tmd(title_id, ncsd.title_version, save_size, &entries);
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
        broken_signatures: vec!["ticket".to_string(), "TMD".to_string()],
    })
}
