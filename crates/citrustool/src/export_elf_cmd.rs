//! `citrustool export-elf`: the game code of a project, a CXI or a CIA as an ARM ELF.

use std::io::Write;
use std::path::Path;

use anyhow::{Result, anyhow, bail};
use citrus_core::detect::{FileKind, detect};
use citrus_core::elf_export::{ElfSource, export_elf};
use citrus_core::io::FileSource;
use citrus_core::keys::KeySet;
use citrus_core::output::Cancel;
use citrus_core::project::{LoadedProject, MANIFEST};
use citrus_core::reader::{CiaReader, NcchReader};

use crate::keys_cmd::{OptionalKeys, optional_keys};

const ACCEPTED: &str = "a project folder, a CXI, a CIA or a CRO";

pub fn run_export_elf(input: &Path, output: &Path, keys: Option<&Path>, force: bool) -> Result<()> {
    let cancel = Cancel::default();
    crate::signals::install(&cancel)?;
    let text = export_elf_text(input, output, keys, force, &cancel)?;
    crate::stdout().write_all(text.as_bytes())?;
    Ok(())
}

/// The file's bytes when it is a CRO.
fn cro_at(path: &Path) -> Option<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let mut magic = [0u8; 4];
    f.seek(SeekFrom::Start(0x80)).ok()?;
    f.read_exact(&mut magic).ok()?;
    if magic != *b"CRO0" {
        return None;
    }
    f.seek(SeekFrom::Start(0)).ok()?;
    let mut bytes = Vec::new();
    // a module is a fraction of the most code a title can have
    f.take(citrus_core::formats::blz::MAX_CODE as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

/// Exports like [`run_export_elf`] and says what the ELF holds.
pub(crate) fn export_elf_text(
    input: &Path,
    output: &Path,
    keys: Option<&Path>,
    force: bool,
    cancel: &Cancel,
) -> Result<String> {
    // a module of the game's code, as it comes out of a project
    if input.is_file()
        && let Some(bytes) = cro_at(input)
    {
        if bytes.len() > citrus_core::formats::blz::MAX_CODE {
            bail!("{} is larger than any module can be", input.display());
        }
        if input
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("crs"))
        {
            bail!(
                "{} holds names for the game's code and no code of its own: export the project, \
                 its ELF carries these names",
                input.display()
            );
        }
        let elf = citrus_core::formats::cro::elf_of(&bytes)?;
        citrus_core::output::write_file_atomic(
            output,
            &[input],
            citrus_core::output::WriteOptions {
                force,
                private: false,
            },
            |w| w.write_all(&elf),
        )?;
        return Ok(format!(
            "exported the module {} to {} ({} bytes)\n",
            input.display(),
            output.display(),
            elf.len()
        ));
    }
    let summary = if input.is_dir() {
        let project = LoadedProject::load(input, cancel)?;
        crate::build_cmd::note_ignored(&project);
        let manifest = input.join(MANIFEST);
        export_elf(
            ElfSource::Project(&project),
            &KeySet::new(),
            output,
            &[&manifest],
            force,
            cancel,
        )?
    } else {
        let kind = detect(
            &FileSource::open(input)
                .map_err(|err| anyhow!("cannot open {}: {err}", input.display()))?,
        )?;
        if !matches!(kind, Some(FileKind::Cia | FileKind::Ncch)) {
            bail!("{} is not {ACCEPTED}", input.display());
        }
        let OptionalKeys {
            keys: key_set,
            file: key_file,
        } = optional_keys(keys, false, "only unencrypted titles can be exported")?;
        let mut inputs: Vec<&Path> = vec![input];
        if let Some(key_file) = &key_file {
            inputs.push(key_file);
        }
        let source = FileSource::open(input)
            .map_err(|err| anyhow!("cannot open {}: {err}", input.display()))?;
        if kind == Some(FileKind::Ncch) {
            let ncch = NcchReader::open(source, &key_set)?;
            export_elf(
                ElfSource::Ncch(&ncch),
                &key_set,
                output,
                &inputs,
                force,
                cancel,
            )?
        } else {
            let cia = CiaReader::open(source)?;
            export_elf(
                ElfSource::Cia(&cia),
                &key_set,
                output,
                &inputs,
                force,
                cancel,
            )?
        }
    };
    let names = match summary.names {
        0 => String::new(),
        1 => ", 1 name from static.crs".to_string(),
        n => format!(", {n} names from static.crs"),
    };
    Ok(format!(
        "wrote {} ({} bytes): text {:#x}, rodata {:#x}, data {:#x}, entry {:#x}{names}\n",
        output.display(),
        summary.bytes,
        summary.text,
        summary.rodata,
        summary.data,
        summary.entry
    ))
}
