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
        _ => bail!("say how to send: --ftp <address> or --fbi <address>"),
    };
    crate::ops::print(crate::ops::send_cia(
        cia,
        &how,
        &Progress::default(),
        &cancel,
    )?)
}
