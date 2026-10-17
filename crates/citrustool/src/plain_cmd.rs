//! `info`, `verify` and `extract` for the file kinds that are not projects: TMD, ticket,
//! certificate chain, standalone ExeFS, RomFS/IVFC, FIRM and CRR.

use std::io::{self, Write};
use std::path::Path;

use anyhow::{Result, anyhow, bail};
use citrus_core::detect::FileKind;
use citrus_core::es_file::{EsFile, read_es_file, verify_es_file};
use citrus_core::formats::es::PublicKeyType;
use citrus_core::formats::firm::FirmSignature;
use citrus_core::io::FileSource;
use citrus_core::output::Cancel;
use citrus_core::standalone::{
    PlainSummary, extract_exefs_file, extract_firm, extract_romfs_file, inspect_crr, inspect_exefs,
    inspect_firm, inspect_romfs_file, verify_crr, verify_exefs, verify_firm, verify_romfs_file,
};
use citrus_core::verify::VerifyReport;

use crate::info_cmd::{field, version};

/// Notes on stderr that `--keys` has no effect: none of these kinds is encrypted.
pub(crate) fn note_unused_keys(keys: Option<&Path>, kind: FileKind) {
    if keys.is_some() {
        eprintln!("note: --keys is not used for {kind} files");
    }
}

fn open(path: &Path) -> Result<FileSource> {
    FileSource::open(path).map_err(|err| anyhow!("cannot open {}: {err}", path.display()))
}

/// The `info` report of a plain file of `kind`. Personal ticket fields and title keys are not
/// part of what the core reads out, so they cannot appear.
pub(crate) fn info(path: &Path, kind: FileKind) -> Result<String> {
    let source = open(path)?;
    let mut out = String::new();
    match kind {
        FileKind::Tmd | FileKind::Ticket | FileKind::Certificate => {
            match read_es_file(&source, kind)? {
                EsFile::Tmd(tmd) => {
                    out += "TMD\n";
                    out += &field("Title ID", format!("{:016X}", tmd.title_id));
                    out += &field("Title version", version(tmd.title_version));
                    out += &field("Save data size", format!("{:#X} bytes", tmd.save_data_size));
                    out += &field("Issuer", &tmd.issuer);
                    out += &format!("\nContents ({})\n", tmd.contents.len());
                    for chunk in &tmd.contents {
                        out += &format!(
                            "  {:04X}  ID {:08X}  type {:#06X}  {:#X} bytes\n",
                            chunk.index, chunk.id, chunk.content_type, chunk.size
                        );
                    }
                }
                EsFile::Ticket(ticket) => {
                    out += "Ticket\n";
                    out += &field("Title ID", format!("{:016X}", ticket.title_id));
                    out += &field("Ticket version", version(ticket.ticket_version));
                    out += &field("License type", ticket.license_type);
                    out += &field("Common key", ticket.common_key_index);
                    out += &field("Issuer", &ticket.issuer);
                }
                EsFile::Certificates(certificates) => {
                    out += &format!("Certificates ({})\n", certificates.len());
                    for cert in &certificates {
                        let key = match cert.key_type {
                            PublicKeyType::Rsa4096 => "RSA-4096",
                            PublicKeyType::Rsa2048 => "RSA-2048",
                            PublicKeyType::Ecc => "ECC",
                        };
                        out += &format!("  {} (issuer {}, {key})\n", cert.subject, cert.issuer);
                    }
                }
            }
        }
        FileKind::ExeFs => {
            let header = inspect_exefs(&source)?;
            out += "ExeFS\n";
            for entry in &header.entries {
                out += &format!(
                    "  {:<8} {:#X} bytes at {:#X}\n",
                    entry.name,
                    entry.size,
                    0x200 + u64::from(entry.offset)
                );
            }
        }
        FileKind::RomFs | FileKind::Ivfc => {
            let summary = inspect_romfs_file(&source, kind)?;
            out += if kind == FileKind::Ivfc {
                "RomFS (IVFC)\n"
            } else {
                "RomFS\n"
            };
            if let Some(levels) = &summary.ivfc_levels {
                for (i, (offset, size)) in levels.iter().enumerate() {
                    out += &field(
                        &format!("Level {}", i + 1),
                        format!("{size:#X} bytes at logical {offset:#X}"),
                    );
                }
            }
            out += &field("Directories", summary.dirs);
            out += &field("Files", summary.files);
            out += &field("File bytes", format!("{:#X}", summary.bytes));
        }
        FileKind::Firm => {
            let info = inspect_firm(&source)?;
            let header = &info.header;
            out += "FIRM\n";
            out += &field("Priority", header.priority);
            out += &field("ARM11 entry", format!("{:08X}", header.arm11_entry));
            out += &field("ARM9 entry", format!("{:08X}", header.arm9_entry));
            out += &field(
                "Signature",
                match info.signature {
                    FirmSignature::Valid => "valid",
                    FirmSignature::Sighax => "invalid, but boot9strap's sighax signature",
                    FirmSignature::Invalid => "invalid",
                },
            );
            for (i, section) in header.sections.iter().enumerate() {
                if section.size == 0 {
                    continue;
                }
                let method = match section.copy_method {
                    0 => "NDMA",
                    1 => "XDMA",
                    2 => "MEMCPY",
                    _ => "unknown",
                };
                out += &format!(
                    "  Section {i}: {:#X} bytes at {:#X}, load address {:08X}, {method}\n",
                    section.size, section.offset, section.load_address
                );
            }
        }
        FileKind::Crr => {
            let crr = inspect_crr(&source)?;
            out += "CRR\n";
            out += &field("Unique ID", format!("{:08X}", crr.unique_id));
            out += &field("ID mask", format!("{:08X}", crr.unique_id_mask));
            out += &field("ID pattern", format!("{:08X}", crr.unique_id_pattern));
            out += &field("Hashes", crr.num_hash);
        }
        other => bail!("{}: {other} files are not supported yet", path.display()),
    }
    Ok(out)
}

/// The `verify` report of a plain file of `kind`.
pub(crate) fn verify(path: &Path, kind: FileKind, cancel: &Cancel) -> Result<VerifyReport> {
    let source = open(path)?;
    Ok(match kind {
        FileKind::Tmd | FileKind::Ticket | FileKind::Certificate => verify_es_file(&source, kind)?,
        FileKind::ExeFs => verify_exefs(&source, cancel)?,
        FileKind::RomFs | FileKind::Ivfc => verify_romfs_file(&source, kind, cancel)?,
        FileKind::Firm => verify_firm(&source, cancel)?,
        FileKind::Crr => verify_crr(&source)?,
        other => bail!("{}: {other} files are not supported yet", path.display()),
    })
}

/// `extract` of a plain file of `kind` into the new folder `output`.
pub(crate) fn extract(
    path: &Path,
    kind: FileKind,
    output: &Path,
    force: bool,
    cancel: &Cancel,
) -> Result<()> {
    if matches!(
        kind,
        FileKind::Tmd | FileKind::Ticket | FileKind::Certificate | FileKind::Crr
    ) {
        bail!("nothing to extract from a {kind}; use info or verify");
    }
    if force {
        bail!("--force is not supported for {kind} output; remove the folder first");
    }
    let source = open(path)?;
    let inputs = [path];
    let summary: PlainSummary = match kind {
        FileKind::ExeFs => extract_exefs_file(&source, output, &inputs, cancel)?,
        FileKind::RomFs | FileKind::Ivfc => {
            extract_romfs_file(&source, kind, output, &inputs, cancel)?
        }
        FileKind::Firm => extract_firm(&source, output, &inputs, cancel)?,
        other => bail!("{}: {other} files are not supported yet", path.display()),
    };
    writeln!(
        io::stdout(),
        "extracted {} files ({} bytes) to {}",
        summary.files,
        summary.bytes,
        output.display()
    )?;
    Ok(())
}
