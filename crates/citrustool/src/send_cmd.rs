//! `citrustool send`: a CIA to a 3DS, over FTP into a folder on the SD card or straight into
//! FBI's network install.

use std::path::Path;

use anyhow::{Result, bail};
use citrus_core::output::Cancel;

use crate::deliver::Progress;
use crate::ops::SendHow;

pub fn run_send(cia: &Path, ftp: Option<&str>, folder: &str, fbi: Option<&str>) -> Result<()> {
    let cancel = Cancel::default();
    crate::signals::install(&cancel)?;
    let how = match (ftp, fbi) {
        (Some(addr), None) => SendHow::Ftp {
            addr: if addr.contains(':') {
                addr.to_string()
            } else {
                format!("{addr}:5000")
            },
            folder: folder.to_string(),
        },
        (None, Some(console)) => SendHow::Fbi {
            console: console.to_string(),
        },
        _ => bail!(
            "say how to send: --fbi <address> installs it with FBI, --ftp <address> copies it onto \
             the SD card through ftpd"
        ),
    };
    let progress = Progress::default();
    let watch = crate::deliver::watch_on_terminal(&progress);
    let outcome = crate::ops::send_cia(cia, &how, &progress, &cancel);
    drop(watch);
    crate::ops::print(outcome?)
}
