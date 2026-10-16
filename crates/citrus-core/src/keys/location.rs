use std::ffi::OsString;
use std::path::PathBuf;

use directories::ProjectDirs;

/// The name of CitrusTool's own key file inside the config directory.
pub const KEY_FILE_NAME: &str = "keys.txt";

/// Environment variable that overrides the config directory.
pub const CONFIG_DIR_ENV: &str = "CITRUSTOOL_CONFIG_DIR";

/// The config directory for an environment value of [`CONFIG_DIR_ENV`].
///
/// A non-empty value is used as is. Otherwise the platform's per-user config
/// directory for `citrustool` is used; it is `None` when the platform has no
/// home directory to derive it from.
pub fn config_dir_from(env_value: Option<OsString>) -> Option<PathBuf> {
    match env_value {
        Some(value) if !value.is_empty() => Some(PathBuf::from(value)),
        _ => ProjectDirs::from("", "", "citrustool").map(|dirs| dirs.config_dir().to_path_buf()),
    }
}

/// The config directory, taking [`CONFIG_DIR_ENV`] from the process environment.
pub fn default_config_dir() -> Option<PathBuf> {
    config_dir_from(std::env::var_os(CONFIG_DIR_ENV))
}

/// Where `keys.txt` lives by default: [`KEY_FILE_NAME`] in [`default_config_dir`].
pub fn default_key_file() -> Option<PathBuf> {
    default_config_dir().map(|dir| dir.join(KEY_FILE_NAME))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_value_overrides_default() {
        assert_eq!(
            config_dir_from(Some("/tmp/ct".into())),
            Some(PathBuf::from("/tmp/ct"))
        );
    }

    #[test]
    fn empty_env_value_falls_back_to_platform_dir() {
        let dir = config_dir_from(Some("".into())).expect("platform config dir");
        assert!(dir.components().any(|c| c.as_os_str() == "citrustool"));
    }
}
