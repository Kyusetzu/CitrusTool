//! `export-elf`: the game code of a project, a CXI or a CIA as an ARM ELF.

use std::path::Path;

use crate::build::BuildError;
use crate::build::modified::code_bytes;
use crate::error::ReadError;
use crate::formats::blz::{MAX_CODE, MAX_COMPRESSED_CODE, blz_decompress};
use crate::formats::elf::build_arm_elf;
use crate::formats::exheader::ExHeader;
use crate::io::{FileSource, ReadAt, read_bounded};
use crate::keys::KeySet;
use crate::layeredfs::{code_content, read_patches};
use crate::output::{WriteOptions, write_file_atomic};
use crate::project::LoadedProject;
use crate::reader::{CiaReader, NcchReader};

/// Where the code comes from.
pub enum ElfSource<'a> {
    /// The project's current code, edits and patches included.
    Project(&'a LoadedProject),
    Ncch(&'a NcchReader<FileSource>),
    /// The CIA's first content.
    Cia(&'a CiaReader<FileSource>),
}

/// What [`export_elf`] wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElfSummary {
    pub bytes: u64,
    pub text: u32,
    pub rodata: u32,
    pub data: u32,
    pub entry: u32,
}

/// The decompressed code and the ExHeader of an NCCH.
fn ncch_code<S: ReadAt>(ncch: &NcchReader<S>) -> Result<(Vec<u8>, ExHeader), BuildError> {
    let no_code = || BuildError::Invalid("the title has no code (not a CXI)".to_string());
    let exheader = ExHeader::parse(&ncch.exheader()?.ok_or_else(no_code)?)?;
    let exefs = ncch.exefs()?.ok_or_else(no_code)?;
    let entry = exefs.header().find(".code").ok_or_else(no_code)?.clone();
    let cap = if exheader.is_code_compressed() {
        MAX_COMPRESSED_CODE
    } else {
        MAX_CODE as u64
    };
    let stored = exefs.read_range(entry.data_range(), cap)?;
    let code = if exheader.is_code_compressed() {
        blz_decompress(&stored, MAX_CODE)?
    } else {
        stored
    };
    Ok((code, exheader))
}

/// The code and ExHeader of `source`.
fn code_of(source: &ElfSource, keys: &KeySet) -> Result<(Vec<u8>, ExHeader), BuildError> {
    match source {
        ElfSource::Project(project) => {
            let (index, content) = code_content(project).ok_or_else(|| {
                BuildError::Invalid("no content of the project holds code".to_string())
            })?;
            let root = &project.root;
            let read = |rel: &str, cap: u64| -> Result<Vec<u8>, BuildError> {
                let file =
                    FileSource::open(&root.join(rel)).map_err(|source| BuildError::Unreadable {
                        path: rel.to_string(),
                        source,
                    })?;
                Ok(read_bounded(&file, 0, file.len(), cap, "project file")?)
            };
            let exheader_blob = content.ncch.exheader.as_ref().ok_or_else(|| {
                BuildError::Invalid(format!("{} has no exheader.bin", content.folder))
            })?;
            let exheader = ExHeader::parse(&read(&exheader_blob.file, 0x800)?)?;
            let patches = read_patches(project)?;
            let code = match code_bytes(project, content, &project.changes[index], &patches)? {
                Some(code) => code.bytes,
                None => {
                    let file = content
                        .ncch
                        .exefs
                        .iter()
                        .flat_map(|exefs| &exefs.files)
                        .find(|file| file.name == ".code")
                        .expect("code_content found it");
                    read(&file.file.file, MAX_CODE as u64)?
                }
            };
            Ok((code, exheader))
        }
        ElfSource::Ncch(ncch) => ncch_code(*ncch),
        ElfSource::Cia(cia) => {
            let content = cia
                .contents()
                .first()
                .ok_or(BuildError::Read(ReadError::Format(
                    crate::formats::FormatError::BadValue {
                        what: "CIA without contents",
                    },
                )))?;
            ncch_code(&cia.ncch(content, keys)?)
        }
    }
}

/// Writes the ARM ELF of `source`'s code to `target` (atomically; `inputs` are never replaced).
pub fn export_elf(
    source: ElfSource,
    keys: &KeySet,
    target: &Path,
    inputs: &[&Path],
    force: bool,
) -> Result<ElfSummary, BuildError> {
    if let ElfSource::Project(project) = &source {
        if crate::build::is_inside(&project.root, target) {
            return Err(BuildError::TargetInsideProject {
                target: target.to_path_buf(),
            });
        }
    }
    let (code, exheader) = code_of(&source, keys)?;
    let elf = build_arm_elf(&code, &exheader)?;
    if let ElfSource::Project(project) = &source {
        if let Some(path) = project.changed_since_load() {
            return Err(BuildError::ChangedDuringBuild { path });
        }
    }
    write_file_atomic(
        target,
        inputs,
        WriteOptions {
            force,
            private: false,
        },
        |w| w.write_all(&elf),
    )?;
    Ok(ElfSummary {
        bytes: elf.len() as u64,
        text: exheader.text.address,
        rodata: exheader.rodata.address,
        data: exheader.data.address,
        entry: exheader.text.address,
    })
}
