//! Settings the front ends remember between runs: where the console and AzaharPlus are, the
//! last destination for mods and the folder last browsed. Kept in `settings.toml` in the config folder; never credentials.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The settings file's name inside the config folder.
pub const SETTINGS_FILE: &str = "settings.toml";

/// Where a mod (a LayeredFS export) goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModDestination {
    /// AzaharPlus's own mods folder.
    Azahar,
    /// An empty folder, for copying to the SD card by hand.
    Folder,
    /// A mounted 3DS SD card.
    SdCard,
    /// A 3DS running an FTP server.
    Ftp,
}

/// Every destination, in the order the front ends show them.
pub const MOD_DESTINATIONS: [ModDestination; 4] = [
    ModDestination::Azahar,
    ModDestination::Folder,
    ModDestination::SdCard,
    ModDestination::Ftp,
];

impl ModDestination {
    pub fn label(self) -> &'static str {
        match self {
            ModDestination::Azahar => "AzaharPlus",
            ModDestination::Folder => "Folder",
            ModDestination::SdCard => "SD card",
            ModDestination::Ftp => "3DS (FTP)",
        }
    }
}

/// How the model viewer last looked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelView {
    /// By the word the viewer shows.
    pub shading: String,
    pub grid: bool,
    pub antialias: usize,
    pub game_lighting: bool,
    /// By the key the command line takes.
    pub target: String,
}

impl Default for ModelView {
    fn default() -> ModelView {
        ModelView {
            shading: String::new(),
            grid: true,
            antialias: 2,
            game_lighting: true,
            target: String::new(),
        }
    }
}

/// What the front ends remember. FTP credentials are deliberately not part of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The 3DS's address on the network, without a port.
    pub console: Option<String>,
    /// The port of the FTP server on the 3DS (ftpd uses 5000).
    pub ftp_port: u16,
    /// The SD-card folder CIAs are sent to.
    pub cia_folder: String,
    /// AzaharPlus's user folder, when the user chose one.
    pub azahar_dir: Option<PathBuf>,
    /// The destination last used for mods.
    pub mod_destination: Option<ModDestination>,
    /// The folder last browsed (the one holding the projects), where the front ends start.
    pub last_folder: Option<PathBuf>,
    /// How the model viewer last looked.
    pub model_view: Option<ModelView>,
    /// Whether the path shows its explanation column.
    pub explain_steps: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            console: None,
            ftp_port: 5000,
            cia_folder: "/cias".to_string(),
            azahar_dir: None,
            mod_destination: None,
            last_folder: None,
            model_view: None,
            explain_steps: true,
        }
    }
}

/// The folder the front ends start in: the one given on the command line, else the folder last
/// browsed while it still exists, else the current folder.
pub fn start_folder(given: Option<PathBuf>, settings: &Settings) -> io::Result<PathBuf> {
    match given {
        Some(dir) => Ok(dir),
        None => match settings.last_folder.clone().filter(|dir| dir.is_dir()) {
            Some(dir) => Ok(dir),
            None => std::env::current_dir(),
        },
    }
}

/// The folder to remember for a browsed `dir`: inside a project (or on one), the folder that
/// holds it, so the next start shows the projects rather than one project's insides.
pub fn folder_to_remember(dir: &Path) -> PathBuf {
    let project = dir
        .ancestors()
        .find(|d| matches!(crate::ops::kind_of(d), Ok(crate::ops::Target::Project)));
    match project.and_then(Path::parent) {
        Some(parent) => parent.to_path_buf(),
        None => dir.to_path_buf(),
    }
}

/// A port as typed: a number from 1 to 65535.
pub fn parse_port(text: &str) -> Option<u16> {
    text.trim().parse::<u16>().ok().filter(|&port| port > 0)
}

impl Settings {
    /// The console's address and the port typed after it, if any (ftpd shows "address:port").
    fn console_parts(&self) -> Option<(String, Option<u16>)> {
        let text = self.console.as_deref()?.trim();
        if text.is_empty() {
            return None;
        }
        // "[v6]:port", or a bare IPv6 address (several colons, no port)
        if let Ok(addr) = text.parse::<std::net::SocketAddr>() {
            return Some((addr.ip().to_string(), Some(addr.port())));
        }
        if let Ok(ip) = text.trim_matches(['[', ']']).parse::<std::net::Ipv6Addr>() {
            return Some((ip.to_string(), None));
        }
        match text.split_once(':') {
            Some((host, port)) if !port.contains(':') => {
                Some((host.to_string(), port.parse().ok()))
            }
            _ => Some((text.to_string(), None)),
        }
    }

    /// The console's address without a port.
    pub fn console_host(&self) -> Option<String> {
        self.console_parts().map(|(host, _)| host)
    }

    /// ftpd on the console as "address:port": the port typed with the address, else `ftp_port`.
    pub fn ftp_addr(&self) -> Option<String> {
        self.console_parts().map(|(host, port)| {
            let port = port.unwrap_or(self.ftp_port);
            match host.parse::<std::net::Ipv6Addr>() {
                Ok(_) => format!("[{host}]:{port}"),
                Err(_) => format!("{host}:{port}"),
            }
        })
    }

    /// The settings in `file`; a missing or unreadable file gives the defaults.
    pub fn load(file: &Path) -> Settings {
        std::fs::read_to_string(file)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Remembers the browsed `dir` (see [`folder_to_remember`]) and saves the settings to `file`
    /// when that changed them; true if it did. A failed save is not an error worth showing.
    pub fn remember_folder(&mut self, dir: &Path, file: Option<&Path>) -> bool {
        let folder = folder_to_remember(dir);
        if self.last_folder.as_ref() == Some(&folder) {
            return false;
        }
        self.last_folder = Some(folder);
        if let Some(file) = file {
            let _ = self.save(file);
        }
        true
    }

    /// Writes the settings to `file`, creating its folder.
    pub fn save(&self, file: &Path) -> io::Result<()> {
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = toml::to_string(self).map_err(io::Error::other)?;
        std::fs::write(file, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip_and_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sub/settings.toml");
        let defaults = Settings::load(&file);
        assert_eq!(defaults.ftp_port, 5000);
        assert_eq!(defaults.cia_folder, "/cias");
        assert_eq!(defaults, Settings::default());
        let filled = Settings {
            console: Some("192.168.1.20".into()),
            ftp_port: 5001,
            cia_folder: "/cia".into(),
            azahar_dir: Some(dir.path().join("az")),
            mod_destination: Some(ModDestination::SdCard),
            last_folder: Some(dir.path().join("games")),
            model_view: None,
            explain_steps: false,
        };
        filled.save(&file).unwrap();
        assert_eq!(Settings::load(&file), filled);
        std::fs::write(&file, "garbage = [").unwrap();
        assert_eq!(Settings::load(&file), Settings::default());
    }

    #[test]
    fn explain_steps_defaults_to_true_for_old_files() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(SETTINGS_FILE);
        std::fs::write(&file, "ftp_port = 5001\n").unwrap();
        assert!(Settings::load(&file).explain_steps);
        std::fs::write(&file, "explain_steps = false\n").unwrap();
        assert!(!Settings::load(&file).explain_steps);
    }

    #[test]
    fn settings_never_store_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(SETTINGS_FILE);
        Settings {
            console: Some("host".into()),
            azahar_dir: Some("/az".into()),
            mod_destination: Some(ModDestination::Ftp),
            ..Settings::default()
        }
        .save(&file)
        .unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("user"), "{text}");
        assert!(!text.contains("pass"), "{text}");
    }

    #[test]
    fn a_console_address_with_a_port_is_read_as_ftpd_shows_it() {
        let mut settings = Settings {
            console: Some(" 192.168.1.20:5001 ".into()),
            ..Settings::default()
        };
        assert_eq!(settings.console_host().as_deref(), Some("192.168.1.20"));
        assert_eq!(settings.ftp_addr().as_deref(), Some("192.168.1.20:5001"));
        settings.console = Some("192.168.1.20".into());
        assert_eq!(settings.ftp_addr().as_deref(), Some("192.168.1.20:5000"));
        settings.console = Some("3ds.local".into());
        assert_eq!(settings.console_host().as_deref(), Some("3ds.local"));
        settings.console = Some("  ".into());
        assert_eq!(settings.ftp_addr(), None);
    }

    #[test]
    fn ipv6_consoles_and_ports() {
        let mut settings = Settings {
            console: Some("fe80::1".into()),
            ..Settings::default()
        };
        assert_eq!(settings.console_host().as_deref(), Some("fe80::1"));
        assert_eq!(settings.ftp_addr().as_deref(), Some("[fe80::1]:5000"));
        settings.console = Some("[fe80::1]:5001".into());
        assert_eq!(settings.console_host().as_deref(), Some("fe80::1"));
        assert_eq!(settings.ftp_addr().as_deref(), Some("[fe80::1]:5001"));
        assert_eq!(parse_port("5000"), Some(5000));
        assert_eq!(parse_port(" 21 "), Some(21));
        assert_eq!(parse_port("0"), None);
        assert_eq!(parse_port("port"), None);
    }

    #[test]
    fn the_start_folder_is_the_given_one_else_the_last_one_still_there() {
        let dir = tempfile::tempdir().unwrap();
        let games = dir.path().join("games");
        std::fs::create_dir(&games).unwrap();
        let mut settings = Settings {
            last_folder: Some(games.clone()),
            ..Settings::default()
        };
        let given = dir.path().join("given");
        assert_eq!(start_folder(Some(given.clone()), &settings).unwrap(), given);
        assert_eq!(start_folder(None, &settings).unwrap(), games);
        settings.last_folder = Some(dir.path().join("gone"));
        assert_eq!(
            start_folder(None, &settings).unwrap(),
            std::env::current_dir().unwrap()
        );
    }

    #[test]
    fn inside_a_project_the_folder_holding_it_is_remembered() {
        let f = crate::front::testing::fixture();
        let projects = f.dir.path().join("project");
        let parent = f.dir.path().to_path_buf();
        assert_eq!(folder_to_remember(&projects), parent);
        assert_eq!(folder_to_remember(&projects.join("0000")), parent);
        assert_eq!(folder_to_remember(&parent), parent);
    }

    #[test]
    fn remembering_saves_only_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(SETTINGS_FILE);
        let mut settings = Settings::default();
        assert!(settings.remember_folder(dir.path(), Some(&file)));
        assert_eq!(
            Settings::load(&file).last_folder.as_deref(),
            Some(dir.path())
        );
        std::fs::remove_file(&file).unwrap();
        assert!(!settings.remember_folder(dir.path(), Some(&file)));
        assert!(!file.exists());
    }
}
