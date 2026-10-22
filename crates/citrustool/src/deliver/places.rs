//! Where things live on this machine: AzaharPlus's user folder (and with it its mods folder) and
//! mounted 3DS SD cards.

use std::path::{Path, PathBuf};

/// The operating system whose folder conventions apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Linux,
    Windows,
    MacOs,
}

/// The parts of the environment the searches depend on, passed in so tests need no real home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacesEnv {
    pub home: Option<PathBuf>,
    pub xdg_data_home: Option<PathBuf>,
    pub appdata: Option<PathBuf>,
    pub os: Os,
}

impl PlacesEnv {
    /// This process's environment.
    pub fn current() -> PlacesEnv {
        let var = |name: &str| {
            std::env::var_os(name)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        };
        let os = if cfg!(target_os = "windows") {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::MacOs
        } else {
            Os::Linux
        };
        PlacesEnv {
            home: var("HOME").or_else(|| var("USERPROFILE")),
            xdg_data_home: var("XDG_DATA_HOME"),
            appdata: var("APPDATA"),
            os,
        }
    }
}

/// AzaharPlus first, then Azahar, then the legacy Citra folder, as (XDG name, Windows/macOS name).
const EMULATORS: [(&str, &str); 3] = [
    ("azaharplus-emu", "AzaharPlus"),
    ("azahar-emu", "Azahar"),
    ("citra-emu", "Citra"),
];

/// Every folder where an Azahar-family emulator may keep its data, most likely first.
pub fn azahar_candidates(env: &PlacesEnv) -> Vec<PathBuf> {
    let mut out = Vec::new();
    match env.os {
        Os::Linux => {
            let data = env
                .xdg_data_home
                .clone()
                .or_else(|| env.home.as_ref().map(|home| home.join(".local/share")));
            if let Some(data) = data {
                out.extend(EMULATORS.iter().map(|(xdg, _)| data.join(xdg)));
            }
        }
        Os::Windows => {
            if let Some(appdata) = &env.appdata {
                out.extend(EMULATORS.iter().map(|(_, name)| appdata.join(name)));
            }
        }
        Os::MacOs => {
            if let Some(home) = &env.home {
                let support = home.join("Library/Application Support");
                out.extend(EMULATORS.iter().map(|(_, name)| support.join(name)));
                let data = home.join(".local/share");
                out.extend(EMULATORS.iter().map(|(xdg, _)| data.join(xdg)));
            }
        }
    }
    out
}

/// The emulator's user folder: `setting` if it exists, else the first existing candidate.
pub fn find_azahar(env: &PlacesEnv, setting: Option<&Path>) -> Option<PathBuf> {
    if let Some(setting) = setting.filter(|path| path.is_dir()) {
        return Some(setting.to_path_buf());
    }
    azahar_candidates(env)
        .into_iter()
        .find(|path| path.is_dir())
}

/// Where Azahar loads the mods of `title_id` from: `<user>/load/mods/<ID>`.
pub fn azahar_mods_dir(user_dir: &Path, title_id: u64) -> PathBuf {
    user_dir.join(format!("load/mods/{title_id:016X}"))
}

/// The folder every 3DS SD card holds.
const SD_MARK: &str = "Nintendo 3DS";

/// Mounted SD cards: children and grandchildren of `mount_roots` holding a `Nintendo 3DS` folder.
pub fn find_sd_cards(mount_roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for root in mount_roots {
        for child in sorted_dirs(root) {
            if child.join(SD_MARK).is_dir() {
                out.push(child);
                continue;
            }
            for grandchild in sorted_dirs(&child) {
                if grandchild.join(SD_MARK).is_dir() {
                    out.push(grandchild);
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// The sub-folders of `dir`, sorted; none if it cannot be read.
fn sorted_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort();
    dirs
}

/// Where removable media are mounted on this system.
pub fn default_mount_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if cfg!(target_os = "macos") {
        roots.push(PathBuf::from("/Volumes"));
    } else if cfg!(unix) {
        if let Some(user) = std::env::var_os("USER") {
            roots.push(Path::new("/run/media").join(&user));
            roots.push(Path::new("/media").join(&user));
        }
        roots.push(PathBuf::from("/media"));
        roots.push(PathBuf::from("/mnt"));
    }
    roots
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn linux(home: &Path, data: Option<PathBuf>) -> PlacesEnv {
        PlacesEnv {
            home: Some(home.to_path_buf()),
            xdg_data_home: data,
            appdata: None,
            os: Os::Linux,
        }
    }

    #[test]
    fn azahar_search_order_on_linux() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let env = linux(dir.path(), Some(data.clone()));
        assert_eq!(find_azahar(&env, None), None);
        fs::create_dir_all(data.join("azahar-emu")).unwrap();
        fs::create_dir_all(data.join("azaharplus-emu")).unwrap();
        assert_eq!(find_azahar(&env, None), Some(data.join("azaharplus-emu")));
        let own = dir.path().join("own");
        fs::create_dir(&own).unwrap();
        assert_eq!(find_azahar(&env, Some(&own)), Some(own));
    }

    #[test]
    fn azahar_default_data_home() {
        let dir = tempfile::tempdir().unwrap();
        let candidates = azahar_candidates(&linux(dir.path(), None));
        assert_eq!(
            candidates[0],
            dir.path().join(".local/share/azaharplus-emu")
        );
        assert!(candidates.contains(&dir.path().join(".local/share/citra-emu")));
    }

    #[test]
    fn windows_and_macos_names() {
        let windows = PlacesEnv {
            home: Some("C:/Users/me".into()),
            xdg_data_home: None,
            appdata: Some("C:/x".into()),
            os: Os::Windows,
        };
        assert_eq!(
            azahar_candidates(&windows)[0],
            PathBuf::from("C:/x/AzaharPlus")
        );
        let mac = PlacesEnv {
            home: Some("/Users/me".into()),
            xdg_data_home: None,
            appdata: None,
            os: Os::MacOs,
        };
        assert_eq!(
            azahar_candidates(&mac)[0],
            PathBuf::from("/Users/me/Library/Application Support/AzaharPlus")
        );
    }

    #[test]
    fn mods_dir_is_uppercase_hex() {
        let dir = azahar_mods_dir(Path::new("/u"), 0x0004_0000_00ab_c000);
        assert!(
            dir.ends_with("load/mods/0004000000ABC000"),
            "{}",
            dir.display()
        );
    }

    #[test]
    fn sd_cards_are_found_by_their_3ds_folder() {
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path().join("run");
        fs::create_dir_all(run.join("card/Nintendo 3DS")).unwrap();
        fs::create_dir_all(run.join("usb")).unwrap();
        fs::create_dir_all(run.join("user/label/Nintendo 3DS")).unwrap();
        let missing = dir.path().join("missing");
        assert_eq!(
            find_sd_cards(&[run.clone(), missing]),
            vec![run.join("card"), run.join("user/label")]
        );
    }
}
