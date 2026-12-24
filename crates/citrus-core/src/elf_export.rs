//! `export-elf`: the game code of a project, a CXI or a CIA as an ARM ELF.

use std::path::Path;

use crate::build::BuildError;
use crate::build::modified::code_bytes;
use crate::error::ReadError;
use crate::formats::blz::{MAX_CODE, MAX_COMPRESSED_CODE, blz_decompress};
use crate::formats::cro::static_names;
use crate::formats::elf::{Symbol, build_arm_elf_named};
use crate::formats::exheader::ExHeader;
use crate::formats::ivfc::{IVFC_HEADER_LEN, IvfcHeader, IvfcLayout};
use crate::formats::romfs::{HEADER_LEN, MAX_ROMFS_META, RomFsHeader, RomFsTree};
use crate::io::{FileSource, ReadAt, read_bounded};
use crate::keys::KeySet;
use crate::layeredfs::{code_content, read_patches};
use crate::output::{Cancel, WriteOptions, write_file_atomic};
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

/// The list a title with modules (CRO) carries of names in its own code, somewhere in its RomFS.
const NAME_LIST: &str = "static.crs";
/// The largest list read: 2 MiB is the largest seen.
const MAX_NAME_LIST: u64 = 0x100_0000;

/// What [`export_elf`] wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElfSummary {
    pub bytes: u64,
    pub text: u32,
    pub rodata: u32,
    pub data: u32,
    pub entry: u32,
    /// How many names from the title's `static.crs` it holds.
    pub names: usize,
}

/// The name lists in an NCCH's RomFS. The names are an extra: a RomFS that cannot be read has none.
fn ncch_lists<S: ReadAt>(ncch: &NcchReader<S>) -> Vec<Vec<u8>> {
    let read = || -> Result<Vec<Vec<u8>>, ReadError> {
        let Some(romfs) = ncch.romfs()? else {
            return Ok(Vec::new());
        };
        let len = IVFC_HEADER_LEN as u64;
        let head = read_bounded(&romfs, 0, len, len, "IVFC header")?;
        let start = IvfcLayout::compute(&IvfcHeader::parse(&head)?)?.data_offset;
        let len = HEADER_LEN as u64;
        let head = read_bounded(&romfs, start, len, len, "RomFS header")?;
        let data = u64::from(RomFsHeader::parse(&head)?.data_offset);
        let meta = read_bounded(&romfs, start, data, MAX_ROMFS_META, "RomFS metadata")?;
        let tree = RomFsTree::parse(&meta)?;
        let lists = tree
            .files
            .iter()
            .filter(|f| f.path.last().is_some_and(|n| n == NAME_LIST));
        lists
            .map(|f| {
                let at = start.saturating_add(data).saturating_add(f.data_offset);
                read_bounded(&romfs, at, f.size, MAX_NAME_LIST, NAME_LIST)
            })
            .collect()
    };
    read().unwrap_or_default()
}

/// The names of the first list made for this code.
fn names_from(lists: &[Vec<u8>], exheader: &ExHeader) -> Vec<Symbol> {
    let starts = [&exheader.text, &exheader.rodata, &exheader.data].map(|s| s.address);
    lists
        .iter()
        .find_map(|b| static_names(b, starts).ok())
        .unwrap_or_default()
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

/// The code and ExHeader of `source`, and the names it carries for places in the code.
fn code_of(
    source: &ElfSource,
    keys: &KeySet,
) -> Result<(Vec<u8>, ExHeader, Vec<Symbol>), BuildError> {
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
            let files = project.romfs[index].iter().flat_map(|r| &r.files);
            let lists: Vec<Vec<u8>> = files
                .filter(|f| f.path.rsplit('/').next() == Some(NAME_LIST))
                .filter_map(|f| {
                    let rel = format!("{}/romfs/{}", content.folder, f.path);
                    read(&rel, MAX_NAME_LIST).ok()
                })
                .collect();
            let names = names_from(&lists, &exheader);
            Ok((code, exheader, names))
        }
        ElfSource::Ncch(ncch) => named(*ncch),
        ElfSource::Cia(cia) => {
            let content = cia
                .contents()
                .first()
                .ok_or(BuildError::Read(ReadError::Format(
                    crate::formats::FormatError::BadValue {
                        what: "CIA without contents",
                    },
                )))?;
            named(&cia.ncch(content, keys)?)
        }
    }
}

/// The code, ExHeader and names of an NCCH.
fn named<S: ReadAt>(ncch: &NcchReader<S>) -> Result<(Vec<u8>, ExHeader, Vec<Symbol>), BuildError> {
    let (code, exheader) = ncch_code(ncch)?;
    let names = names_from(&ncch_lists(ncch), &exheader);
    Ok((code, exheader, names))
}

/// Writes the ARM ELF of `source`'s code to `target` (atomically; `inputs` are never replaced).
/// A `cancel` before the commit leaves nothing behind.
pub fn export_elf(
    source: ElfSource,
    keys: &KeySet,
    target: &Path,
    inputs: &[&Path],
    force: bool,
    cancel: &Cancel,
) -> Result<ElfSummary, BuildError> {
    if let ElfSource::Project(project) = &source {
        if crate::build::is_inside(&project.root, target) {
            return Err(BuildError::TargetInsideProject {
                target: target.to_path_buf(),
            });
        }
    }
    let (code, exheader, names) = code_of(&source, keys)?;
    let elf = build_arm_elf_named(&code, &exheader, &names)?;
    if cancel.is_cancelled() {
        return Err(BuildError::Cancelled);
    }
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
        |w| {
            w.write_all(&elf)?;
            if cancel.is_cancelled() {
                return Err(std::io::Error::other("cancelled"));
            }
            Ok(())
        },
    )
    .map_err(|err| {
        if cancel.is_cancelled() {
            BuildError::Cancelled
        } else {
            err.into()
        }
    })?;
    Ok(ElfSummary {
        bytes: elf.len() as u64,
        text: exheader.text.address,
        rodata: exheader.rodata.address,
        data: exheader.data.address,
        entry: exheader.text.address,
        names: names.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::cia::{CiaSpec, build_cia};
    use crate::test_support::ncch::{NcchSpec, build_ncch_spec, dummy_keys};

    /// A CIA whose code fills the sample ExHeader's code set.
    fn cia(dir: &Path) -> CiaReader<FileSource> {
        cia_with(dir, &[])
    }

    /// The same with a RomFS of `files`, if there are any.
    fn cia_with(dir: &Path, files: &[(&str, &[u8])]) -> CiaReader<FileSource> {
        use crate::test_support::romfs::{build_ivfc, build_romfs};
        let keys = dummy_keys();
        let mut ncch = NcchSpec::sample_cxi_with_romfs(false);
        ncch.exefs_files[0].1 = vec![0x5A; 0x13000];
        if !files.is_empty() {
            ncch.romfs = build_ivfc(&build_romfs(files));
        }
        let mut spec = CiaSpec::sample_with_romfs(&keys, false);
        spec.contents[0].data = build_ncch_spec(&ncch, &keys);
        let path = dir.join("sample.cia");
        std::fs::write(&path, build_cia(&spec, &keys)).unwrap();
        CiaReader::open(FileSource::open(&path).unwrap()).unwrap()
    }

    #[test]
    fn cancelled_export_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let cia = cia(dir.path());
        let target = dir.path().join("code.elf");
        let cancel = Cancel::default();
        cancel.cancel();
        let result = export_elf(
            ElfSource::Cia(&cia),
            &dummy_keys(),
            &target,
            &[],
            false,
            &cancel,
        );
        assert!(matches!(result, Err(BuildError::Cancelled)), "{result:?}");
        assert!(!target.exists());
        export_elf(
            ElfSource::Cia(&cia),
            &dummy_keys(),
            &target,
            &[],
            false,
            &Cancel::default(),
        )
        .unwrap();
        assert!(target.exists());
    }

    /// The names of the title's `static.crs`, from the CIA and from its project, wherever in the
    /// RomFS the list lies; one that cannot be read or belongs to other code does no harm.
    #[test]
    fn the_names_of_static_crs_go_into_the_elf() {
        use crate::formats::cro::tests::crs_bytes;
        let dir = tempfile::tempdir().unwrap();
        let good = crs_bytes(&[("main_loop", 0, 0x21), ("table", 1, 4)]);
        let mut other = good.clone();
        let at = other.windows(4).position(|w| w == [0, 0, 0x11, 0]).unwrap();
        other[at + 2] = 0x22;
        let export = |cia: &CiaReader<FileSource>, name: &str| {
            let target = dir.path().join(name);
            let (keys, cancel) = (dummy_keys(), Cancel::default());
            let source = ElfSource::Cia(cia);
            let done = export_elf(source, &keys, &target, &[], false, &cancel).unwrap();
            (done.names, std::fs::read(&target).unwrap())
        };
        let files: [(&str, &[u8]); 3] = [
            ("RO/static.crs", &good),
            ("a/static.crs", &other),
            ("b/static.crs", b"no list"),
        ];
        let cia = cia_with(dir.path(), &files);
        let (names, elf) = export(&cia, "named.elf");
        assert_eq!(names, 2);
        assert!(elf.windows(10).any(|w| w == b"main_loop\0"));

        let root = dir.path().join("project");
        let (keys, cancel) = (dummy_keys(), Cancel::default());
        crate::extract::extract_cia(&cia, &keys, "sample.cia", &root, &[], false, &cancel).unwrap();
        let project = LoadedProject::load(&root, &Cancel::default()).unwrap();
        let target = dir.path().join("project.elf");
        let (keys, cancel) = (KeySet::new(), Cancel::default());
        let source = ElfSource::Project(&project);
        let done = export_elf(source, &keys, &target, &[], false, &cancel).unwrap();
        assert_eq!(done.names, 2);
        assert_eq!(std::fs::read(&target).unwrap(), elf);

        let (names, elf) = export(&cia_with(dir.path(), &files[1..]), "plain.elf");
        assert_eq!(names, 0);
        assert!(!elf.windows(8).any(|w| w == b".symtab\0"));
    }
}
