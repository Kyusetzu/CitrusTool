//! `citrustool export-elf`: the game code of a project, a CXI or a CIA as an ARM ELF.

use std::io::{self, Write};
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

const ACCEPTED: &str = "a project folder, a CXI or a CIA";

pub fn run_export_elf(input: &Path, output: &Path, keys: Option<&Path>, force: bool) -> Result<()> {
    let cancel = Cancel::default();
    crate::signals::install(&cancel)?;
    let text = export_elf_text(input, output, keys, force, &cancel)?;
    io::stdout().write_all(text.as_bytes())?;
    Ok(())
}

/// Exports like [`run_export_elf`] and says what the ELF holds.
pub(crate) fn export_elf_text(
    input: &Path,
    output: &Path,
    keys: Option<&Path>,
    force: bool,
    cancel: &Cancel,
) -> Result<String> {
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
    Ok(format!(
        "wrote {} ({} bytes): text {:#x}, rodata {:#x}, data {:#x}, entry {:#x}\n",
        output.display(),
        summary.bytes,
        summary.text,
        summary.rodata,
        summary.data,
        summary.entry
    ))
}
