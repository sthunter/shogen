//! `config.toml` in the Shogen home. Hand-edited; Shogen never writes it.

use std::path::Path;

use serde::Deserialize;

use crate::error::Error;

pub const CONFIG_FILE: &str = "config.toml";

/// How many store copies `backup` keeps when config.toml doesn't say.
pub const DEFAULT_BACKUP_RETENTION: u32 = 10;

/// Unknown keys are ignored, so later builds can add settings without
/// breaking older ones.
#[derive(Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Config {
    pub default_project: Option<String>,
    /// Newest store copies to keep; `None` means the default.
    pub backup_retention: Option<u32>,
}

impl Config {
    pub fn backup_retention(&self) -> u32 {
        self.backup_retention.unwrap_or(DEFAULT_BACKUP_RETENTION)
    }
}

/// Load `<home>/config.toml`. A missing file means defaults.
pub fn load(home: &Path) -> Result<Config, Error> {
    let path = home.join(CONFIG_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
        Err(source) => return Err(Error::StoreIo { path, source }),
    };
    // Only parsing is checked here. Value rules belong to the code that uses
    // the value, so a bad backup setting can't break commands that never
    // read it.
    toml::from_str(&text).map_err(|e| Error::ConfigInvalid {
        path,
        message: e.message().to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_is_default() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()).unwrap(), Config::default());
    }

    #[test]
    fn reads_default_project_and_ignores_unknown_keys() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(CONFIG_FILE),
            "default_project = \"shogen\"\nfuture = 1\n",
        )
        .unwrap();
        assert_eq!(
            load(dir.path()).unwrap().default_project.as_deref(),
            Some("shogen")
        );
    }

    #[test]
    fn backup_retention_defaults_to_ten() {
        assert_eq!(Config::default().backup_retention(), 10);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), "backup_retention = 3\n").unwrap();
        assert_eq!(load(dir.path()).unwrap().backup_retention(), 3);
    }

    #[test]
    fn zero_retention_still_loads() {
        // The value is refused by `backup`, not here; see store::backup::run.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), "backup_retention = 0\n").unwrap();
        assert_eq!(load(dir.path()).unwrap().backup_retention(), 0);
    }

    #[test]
    fn invalid_toml_is_config_invalid() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), "default_project = [").unwrap();
        assert_eq!(load(dir.path()).unwrap_err().code(), "config_invalid");
    }
}
