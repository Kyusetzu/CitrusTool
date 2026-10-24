//! `citrustool layeredfs`: a project's changes as a Luma3DS game-patching folder, straight into
//! AzaharPlus's mods folder, onto a mounted SD card or onto a 3DS over FTP.

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use citrus_core::output::Cancel;

use crate::deliver::Progress;
use crate::deliver::places::{PlacesEnv, find_azahar};
use crate::front::settings::{SETTINGS_FILE, Settings};
use crate::ops::{ModTarget, NeedsConfirmation};

/// `--to`: `azahar`, `sd:<card>` or `ftp://host[:port]` (ftpd's port 5000 by default).
pub fn parse_destination(to: &str, azahar: Option<&Path>) -> Result<ModTarget> {
    if to == "azahar" {
        let saved = citrus_core::keys::default_config_dir()
            .map(|dir| Settings::load(&dir.join(SETTINGS_FILE)).azahar_dir)
            .unwrap_or_default();
        let chosen = azahar.map(Path::to_path_buf).or(saved);
        return find_azahar(&PlacesEnv::current(), chosen.as_deref())
            .map(ModTarget::Azahar)
            .ok_or_else(|| anyhow!("AzaharPlus data folder not found; pass --azahar <dir>"));
    }
    if let Some(card) = to.strip_prefix("sd:") {
        let card = PathBuf::from(card);
        if !card.is_dir() {
            bail!("{} is not a folder", card.display());
        }
        return Ok(ModTarget::SdCard(card));
    }
    if let Some(host) = to.strip_prefix("ftp://") {
        // an address only: a path after it ("/luma/titles") is CitrusTool's to choose
        let host = host.split('/').next().unwrap_or_default();
        let addr = if host.contains(':') {
            host.to_string()
        } else {
            format!("{host}:5000")
        };
        return Ok(ModTarget::Ftp(addr));
    }
    bail!("unknown destination {to:?}: use azahar, sd:<folder> or ftp://<address>")
}

/// Turns a refusal to replace into the CLI's advice.
pub fn with_replace_hint(err: anyhow::Error) -> anyhow::Error {
    match err.downcast_ref::<NeedsConfirmation>() {
        Some(NeedsConfirmation(text)) => anyhow!("{text}; use --replace to replace it"),
        None => err,
    }
}

/// `citrustool layeredfs`: to `output` (a new folder) or to the destination `to`. Needs no keys.
pub fn run_layeredfs(
    project: &Path,
    output: Option<&Path>,
    to: Option<&str>,
    azahar: Option<&Path>,
    replace: bool,
) -> Result<()> {
    let cancel = Cancel::default();
    crate::signals::install(&cancel)?;
    let target = match (output, to) {
        (Some(output), _) => ModTarget::Folder(output.to_path_buf()),
        (None, Some(to)) => parse_destination(to, azahar)?,
        (None, None) => bail!("say where the mod goes: -o <dir> or --to <destination>"),
    };
    let progress = Progress::default();
    let watch = crate::deliver::watch_on_terminal(&progress);
    let outcome = crate::ops::layeredfs(project, &target, replace, &progress, &cancel);
    drop(watch);
    crate::ops::print(outcome.map_err(with_replace_hint)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ftp_destination_drops_a_path() {
        let target = parse_destination("ftp://192.168.1.30:5000/luma/titles", None).unwrap();
        assert!(matches!(target, ModTarget::Ftp(addr) if addr == "192.168.1.30:5000"));
        let target = parse_destination("ftp://192.168.1.30/", None).unwrap();
        assert!(matches!(target, ModTarget::Ftp(addr) if addr == "192.168.1.30:5000"));
    }
}
