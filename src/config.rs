//! `config.toml` in the Shogen home. Hand-edited; Shogen never writes it.

use std::path::Path;

use serde::Deserialize;

use crate::error::Error;

pub const CONFIG_FILE: &str = "config.toml";

/// Unknown keys are ignored, so later builds can add settings without
/// breaking older ones.
#[derive(Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Config {
    pub default_project: Option<String>,
}

/// Load `<home>/config.toml`. A missing file means defaults.
pub fn load(home: &Path) -> Result<Config, Error> {
    let path = home.join(CONFIG_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
        Err(source) => return Err(Error::StoreIo { path, source }),
    };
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
    fn invalid_toml_is_config_invalid() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), "default_project = [").unwrap();
        assert_eq!(load(dir.path()).unwrap_err().code(), "config_invalid");
    }
}
