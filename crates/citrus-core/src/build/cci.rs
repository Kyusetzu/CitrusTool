//! Building a CCI project back into a game card image.

use std::path::Path;
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};

use super::modified::{self, CryptoMode};
use super::{
    BuildError, BuildSummary, Stop, broken_ncch_signatures, build_ncch_image, is_inside,
    ncch_suspects, open_lazy, read_all, read_error, write_image,
};
use crate::formats::ncsd::{CCI_HEADER_LEN, NcsdHeader, patch_ncsd_layout};
use crate::io::{Composite, ReadAt, Repeat, Segment};
use crate::keys::KeySet;
use crate::output::Cancel;
use crate::project::{CciPart, Container, LoadedProject};

/// How a changed CCI is built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CciBuildOptions {
    pub mode: CryptoMode,
    /// Write the fill byte where the kept tail was.
    pub drop_tail: bool,
}

/// The CCI part of `project`, after the checks every CCI build makes first.
fn cci_project<'a>(
    project: &'a LoadedProject,
    target: &Path,
    cancel: &Cancel,
) -> Result<&'a CciPart, BuildError> {
    if project.manifest.container != Container::Cci {
        return Err(BuildError::Invalid(format!(
            "this is a {} project, not a CCI project",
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
    project.manifest.cci_part()
}

/// Every partition the CCI header lists must be a content of the project: a hand-edited
/// `citrus.toml` must not drop one silently.
fn require_every_partition(project: &LoadedProject, ncsd: &NcsdHeader) -> Result<(), BuildError> {
    for partition in ncsd.partitions.iter().flatten() {
        let listed = project
            .manifest
            .content
            .iter()
            .any(|content| content.index == u16::from(partition.index));
        if !listed {
            return Err(BuildError::Invalid(format!(
                "partition {} is in the CCI header but not in citrus.toml",
                partition.index
            )));
        }
    }
    Ok(())
}

/// A piece of the image: its offset, its size and its bytes.
type Part = (u64, u64, Box<dyn ReadAt + Send>);

/// The kept tail of `cci` as a part at `start` (where the source's last partition ended), or
/// `None` when the source had a blank tail or none.
fn tail_part(
    project: &LoadedProject,
    cci: &CciPart,
    start: u64,
) -> Result<Option<Part>, BuildError> {
    let Some(blob) = &cci.tail else {
        return Ok(None);
    };
    let tail = open_lazy(&project.root, &blob.file)?;
    let len = tail.len();
    if start.checked_add(len) != Some(project.manifest.source.size) {
        return Err(BuildError::Manifest(format!(
            "{} does not run from the last partition to the end of the source",
            blob.file
        )));
    }
    Ok(Some((start, len, Box::new(tail))))
}

/// What a [`Hashed`] part saw: the bytes read in order from 0, hashed.
struct HashState {
    next: u64,
    hasher: Sha256,
    in_order: bool,
}

/// A part that hashes what the image writer reads from it; the writer reads every part once, in
/// order, so the hash covers exactly the bytes written.
struct Hashed {
    inner: Box<dyn ReadAt + Send>,
    state: Arc<Mutex<HashState>>,
}

impl Hashed {
    fn new(inner: Box<dyn ReadAt + Send>) -> (Hashed, Arc<Mutex<HashState>>) {
        let state = Arc::new(Mutex::new(HashState {
            next: 0,
            hasher: Sha256::new(),
            in_order: true,
        }));
        (
            Hashed {
                inner,
                state: state.clone(),
            },
            state,
        )
    }
}

impl ReadAt for Hashed {
    fn len(&self) -> u64 {
        self.inner.len()
    }

    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
        self.inner.read_exact_at(offset, buf)?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| std::io::Error::other("poisoned"))?;
        if state.in_order && offset == state.next {
            state.hasher.update(&*buf);
            state.next += buf.len() as u64;
        } else {
            state.in_order = false;
        }
        Ok(())
    }
}

/// Whether the part behind `state`, `len` bytes in a slot of `size` (the rest stays zero), was
/// read whole and hashes to `sha256` (hex).
fn hashes_to(state: &Mutex<HashState>, len: u64, size: u64, sha256: &str) -> bool {
    let Ok(state) = state.lock() else {
        return false;
    };
    if !state.in_order || state.next != len || len > size {
        return false;
    }
    let mut hasher = state.hasher.clone();
    let zeros = [0u8; 0x200];
    let mut left = size - len;
    while left > 0 {
        let n = left.min(zeros.len() as u64) as usize;
        hasher.update(&zeros[..n]);
        left -= n as u64;
    }
    let hash: [u8; 32] = hasher.finalize().into();
    hash.iter().map(|b| format!("{b:02x}")).collect::<String>() == sha256
}

/// The image of `len` bytes: `header` at 0, each `(offset, image)` in place, `fill` everywhere
/// else (a partition's own padding inside its block stays zero).
fn compose(len: u64, header: Vec<u8>, parts: Vec<Part>, fill: u8) -> Result<Composite, BuildError> {
    let mut spans = Vec::with_capacity(parts.len() + 1);
    spans.push(0..CCI_HEADER_LEN);
    spans.extend(parts.iter().map(|(offset, size, _)| *offset..offset + size));
    let gaps = crate::project::gaps(len, &spans)?;
    let mut image = Composite::new(len);
    image.place(0, Segment::Bytes(header))?;
    for (offset, _, part) in parts {
        image.place(offset, Segment::Source(part))?;
    }
    for gap in gaps {
        image.place(
            gap.start,
            Segment::Source(Box::new(Repeat {
                byte: fill,
                len: gap.end - gap.start,
            })),
        )?;
    }
    Ok(image)
}

/// Builds the CCI of the unchanged CCI `project` at `target`, encrypted like the original. The
/// file appears only when its SHA-256 equals the source's. With `drop_tail` a kept tail is
/// written as the fill byte instead, and every partition must hash like the original.
pub fn build_cci_file(
    project: &LoadedProject,
    drop_tail: bool,
    keys: &KeySet,
    target: &Path,
    inputs: &[&Path],
    force: bool,
    cancel: &Cancel,
) -> Result<BuildSummary, BuildError> {
    let cci = cci_project(project, target, cancel)?;
    if let Some(path) = project.first_change() {
        return Err(BuildError::Modified { path });
    }
    let header = read_all(&project.root, &cci.header.file, CCI_HEADER_LEN)?;
    let ncsd = NcsdHeader::parse(&header)?;
    require_every_partition(project, &ncsd)?;
    let drops = drop_tail && cci.tail.is_some();
    let mut parts: Vec<Part> = Vec::new();
    let mut hashed = Vec::new();
    for content in &project.manifest.content {
        let partition = ncsd.partitions[usize::from(content.index)]
            .filter(|p| p.size == content.size)
            .ok_or_else(|| {
                BuildError::Manifest(format!(
                    "partition {} does not match the CCI header",
                    content.index
                ))
            })?;
        let mut image = build_ncch_image(project, content, keys, cancel)?;
        if drops {
            let len = image.len();
            let (part, state) = Hashed::new(image);
            hashed.push((content, len, state));
            image = Box::new(part);
        }
        parts.push((partition.offset, partition.size, image));
    }
    let size = project.manifest.source.size;
    if size < ncsd.used_end() {
        return Err(BuildError::Manifest(
            "the source size is smaller than the CCI's partitions".to_string(),
        ));
    }
    if !drops {
        parts.extend(tail_part(project, cci, ncsd.used_end())?);
    }
    let image = compose(size, header, parts, cci.fill)?;
    let expected = project.manifest.source.sha256.clone();
    let bytes = super::write_image(&image, target, inputs, force, cancel, &mut |hash| {
        let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
        if drops {
            // the header is the pristine blob and the gaps are fill: the partitions decide
            let wrong = hashed.iter().find(|(content, len, state)| {
                !hashes_to(state, *len, content.size, &content.sha256)
            });
            return wrong.map(|(content, _, _)| {
                let keys = ncch_suspects(project, content);
                if keys.is_empty() {
                    Stop::NotIdentical
                } else {
                    Stop::WrongKeys {
                        what: format!("partition {}", content.index),
                        keys,
                    }
                }
            });
        }
        if hex == expected {
            None
        } else {
            let mut suspects = Vec::new();
            for key in project
                .manifest
                .content
                .iter()
                .flat_map(|part| ncch_suspects(project, part))
            {
                if !suspects.contains(&key) {
                    suspects.push(key);
                }
            }
            Some(if suspects.is_empty() {
                Stop::NotIdentical
            } else {
                Stop::WrongKeys {
                    what: "CCI".to_string(),
                    keys: suspects,
                }
            })
        }
    })?;
    Ok(BuildSummary {
        bytes,
        identical: !drops,
        broken_signatures: Vec::new(),
    })
}

/// Builds the changed CCI `project` (or, with `NoCrypto`, an unencrypted copy of an unchanged
/// one) at `target`. Partitions keep their offsets unless the one before now reaches them; the
/// result must fit the media and, on Card2, end before the card's save area. A trimmed source
/// gives a trimmed output, a full one is padded with the fill byte to its original size. A kept
/// tail stays where it was, so the partitions must still end before it; `options.drop_tail` writes the
/// fill byte there instead.
pub fn build_modified_cci_file(
    project: &LoadedProject,
    options: CciBuildOptions,
    keys: &KeySet,
    target: &Path,
    inputs: &[&Path],
    force: bool,
    cancel: &Cancel,
) -> Result<BuildSummary, BuildError> {
    let cci = cci_project(project, target, cancel)?;
    let mut header = read_all(&project.root, &cci.header.file, CCI_HEADER_LEN)?;
    let original = header.clone();
    let ncsd = NcsdHeader::parse(&header)?;
    require_every_partition(project, &ncsd)?;
    let block = ncsd.block_size;
    let patches = crate::layeredfs::read_patches(project)?;
    let code = crate::layeredfs::code_content(project).map(|(position, _)| position);
    if !patches.is_empty() && code.is_none() {
        return Err(BuildError::Invalid(
            "patches/ holds patches, but no partition has code".to_string(),
        ));
    }

    let mut parts = Vec::new();
    let mut table = Vec::new();
    let mut broken = Vec::new();
    let mut end = CCI_HEADER_LEN;
    let mut partition0 = None;
    let mut positions: Vec<usize> = (0..project.manifest.content.len()).collect();
    positions.sort_by_key(|&i| project.manifest.content[i].index);
    for position in positions {
        let content = &project.manifest.content[position];
        let partition = ncsd.partitions[usize::from(content.index)].ok_or_else(|| {
            BuildError::Manifest(format!(
                "partition {} is missing from the CCI header",
                content.index
            ))
        })?;
        let ncch = modified::build_modified_ncch(
            project,
            content,
            &project.changes[position],
            if code == Some(position) {
                &patches
            } else {
                &[]
            },
            options.mode,
            keys,
            cancel,
        )?;
        let size = ncch.size.next_multiple_of(block);
        let offset = if end > partition.offset {
            end.next_multiple_of(block)
        } else {
            partition.offset
        };
        broken.extend(broken_ncch_signatures(
            project,
            position,
            &*ncch.image,
            &format!("partition {} ", content.index),
        )?);
        if content.index == 0 {
            let mut bytes = [0u8; 0x100];
            ncch.image
                .read_exact_at(0x100, &mut bytes)
                .map_err(|source| read_error("project", source))?;
            partition0 = Some(bytes);
        }
        table.push((content.index as u8, offset, size));
        parts.push((offset, size, ncch.image));
        end = offset + size;
    }
    let used = end;
    if used > ncsd.media_size() {
        return Err(BuildError::Invalid(format!(
            "the modified title needs {used:#x} bytes, more than the card's {:#x}",
            ncsd.media_size()
        )));
    }
    if ncsd.media_type == 2 {
        let save = u64::from(ncsd.writable_region) * block;
        if used > save {
            return Err(BuildError::Invalid(format!(
                "the modified title ends at {used:#x} and would overlap the card's save area at {save:#x}"
            )));
        }
    }
    let partition0 =
        partition0.unwrap_or_else(|| original[0x1100..0x1200].try_into().expect("0x100 bytes"));
    patch_ncsd_layout(&mut header, &table, used, &partition0)?;
    if header[0x100..0x200] != original[0x100..0x200] {
        broken.insert(0, "NCSD header".to_string());
    }
    let tail = if options.drop_tail {
        None
    } else {
        tail_part(project, cci, ncsd.used_end())?
    };
    if let Some((start, bytes, _)) = &tail
        && used > *start
    {
        return Err(BuildError::TailInTheWay { bytes: *bytes });
    }
    parts.extend(tail);
    let trimmed = project.manifest.source.size == ncsd.used_end();
    let size = if trimmed {
        used
    } else {
        project.manifest.source.size.max(used)
    };
    let image = compose(size, header, parts, cci.fill)?;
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
