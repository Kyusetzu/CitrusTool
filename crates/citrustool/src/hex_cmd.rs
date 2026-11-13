//! `citrustool hex`: any file of the RomFS, byte by byte.

use std::io::Write;
use std::path::PathBuf;

use anyhow::{Result, anyhow};

use crate::front::hex;
use crate::front::restore_line;

/// What `hex` was asked to do.
pub enum Hex {
    Show {
        project: PathBuf,
        file: String,
        offset: String,
        length: String,
    },
    Set {
        project: PathBuf,
        file: String,
        offset: String,
        bytes: String,
        apply: bool,
    },
    Restore {
        project: PathBuf,
        file: String,
    },
}

/// A number as typed: decimal, or hex after 0x.
fn number(text: &str) -> Result<usize> {
    match text.strip_prefix("0x") {
        Some(h) => usize::from_str_radix(h, 16),
        None => text.parse(),
    }
    .map_err(|_| anyhow!("{text} is no number"))
}

/// What a `hex` command prints.
pub fn text(command: Hex) -> Result<String> {
    Ok(match command {
        Hex::Show {
            project,
            file,
            offset,
            length,
        } => {
            let bytes = hex::read(&project, &file)?;
            hex::dump(&bytes, number(&offset)?, number(&length)?)
        }
        Hex::Set {
            project,
            file,
            offset,
            bytes,
            apply,
        } => {
            let offset = number(&offset)?;
            let new = hex::parse_bytes(&bytes)?;
            let now = hex::read(&project, &file)?;
            let out = hex::patched(&now, offset, &new)?;
            if out == now {
                format!("{file}: nothing changes\n")
            } else if apply {
                hex::save(&project, &file, offset, &new)?;
                format!(
                    "{file}: {} bytes written at 0x{offset:x}. `citrustool hex restore` brings it back\n",
                    new.len()
                )
            } else {
                format!(
                    "{file}: {} bytes at 0x{offset:x} would change. Nothing written; --apply writes it\n",
                    new.len()
                )
            }
        }
        Hex::Restore { project, file } => {
            let also = crate::front::other_original(&project, &file, "the hex editor");
            restore_line(&file, hex::restore(&project, &file)?, also)
        }
    })
}

pub fn run(command: Hex) -> Result<()> {
    std::io::stdout().write_all(text(command)?.as_bytes())?;
    Ok(())
}
