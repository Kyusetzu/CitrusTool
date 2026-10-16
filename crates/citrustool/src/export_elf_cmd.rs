//! `citrustool export-elf`: the game code of a project, a CXI or a CIA as an ARM ELF.

use std::io::{self, Read, Write};
use std::path::Path;

use anyhow::{Result, anyhow, bail};
use citrus_core::elf_export::{ElfSource, export_elf};
use citrus_core::io::FileSource;
use citrus_core::keys::KeySet;
use citrus_core::output::Cancel;
use citrus_core::project::{LoadedProject, MANIFEST};
use citrus_core::reader::{CiaReader, NcchReader};

use crate::keys_cmd::{load_own_key_file, render_warnings, resolve_key_file};

const ACCEPTED: &str = "a project folder, a CXI or a CIA";

/// The keys for an encrypted input: the key file when there is one; without `--keys` a missing
/// default key file gives an empty set (unencrypted input needs none).
fn optional_keys(keys: Option<&Path>) -> Result<(KeySet, Option<std::path::PathBuf>)> {
    let key_file = resolve_key_file(keys)?;
    if keys.is_none() && !key_file.exists() {
        return Ok((KeySet::new(), None));
    }
    let parsed = load_own_key_file(&key_file)?;
    io::stderr().write_all(render_warnings(&parsed.warnings).as_bytes())?;
    Ok((parsed.keys, Some(key_file)))
}

pub fn run_export_elf(input: &Path, output: &Path, keys: Option<&Path>, force: bool) -> Result<()> {
    let summary = if input.is_dir() {
        let cancel = Cancel::default();
        crate::signals::install(&cancel)?;
        let project = LoadedProject::load(input, &cancel)?;
        let manifest = input.join(MANIFEST);
        export_elf(
            ElfSource::Project(&project),
            &KeySet::new(),
            output,
            &[&manifest],
            force,
        )?
    } else {
        let mut magic = [0u8; 0x104];
        let is_ncch = std::fs::File::open(input)
            .and_then(|mut file| file.read_exact(&mut magic))
            .is_ok()
            && &magic[0x100..] == b"NCCH";
        let (key_set, key_file) = optional_keys(keys)?;
        let mut inputs: Vec<&Path> = vec![input];
        if let Some(key_file) = &key_file {
            inputs.push(key_file);
        }
        let source = FileSource::open(input)
            .map_err(|err| anyhow!("cannot open {}: {err}", input.display()))?;
        if is_ncch {
            let ncch = NcchReader::open(source, &key_set)?;
            export_elf(ElfSource::Ncch(&ncch), &key_set, output, &inputs, force)?
        } else {
            let Ok(cia) = CiaReader::open(source) else {
                bail!("{} is not {ACCEPTED}", input.display());
            };
            export_elf(ElfSource::Cia(&cia), &key_set, output, &inputs, force)?
        }
    };
    writeln!(
        io::stdout(),
        "wrote {} ({} bytes): text {:#x}, rodata {:#x}, data {:#x}, entry {:#x}",
        output.display(),
        summary.bytes,
        summary.text,
        summary.rodata,
        summary.data,
        summary.entry
    )?;
    Ok(())
}
