//! `config.toml` in the Shogen home. Hand-edited; Shogen never writes it.

use std::path::Path;

use serde::Deserialize;

use crate::error::Error;

pub const CONFIG_FILE: &str = "config.toml";

/// How many store copies `backup` keeps when config.toml doesn't say.
pub const DEFAULT_BACKUP_RETENTION: u32 = 10;

/// Unknown keys are ignored, so later builds can add settings without
/// breaking older ones.
#[derive(Debug, Default, Deserialize, PartialEq)]
pub struct Config {
    pub default_project: Option<String>,
    /// Newest store copies to keep, as written in the file. Kept as a raw
    /// TOML value so that a bad value can't stop `load` itself: only
    /// `backup` reads it, through [`Config::backup_retention`].
    pub backup_retention: Option<toml::Value>,
}

impl Config {
    /// The retention `backup` should use: the file's value, or the default
    /// when the key is absent. Refuses anything that isn't a whole number
    /// from 1 to `u32::MAX`, with a message for the `config_invalid` error.
    pub fn backup_retention(&self) -> Result<u32, String> {
        match &self.backup_retention {
            None => Ok(DEFAULT_BACKUP_RETENTION),
            Some(toml::Value::Integer(n)) => u32::try_from(*n)
                .ok()
                .filter(|n| *n >= 1)
                .ok_or_else(|| format!("backup_retention must be from 1 to {}, not {n}", u32::MAX)),
            Some(other) => Err(format!(
                "backup_retention must be a whole number, not {}",
                other.type_str()
            )),
        }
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
        assert_eq!(Config::default().backup_retention(), Ok(10));
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), "backup_retention = 3\n").unwrap();
        assert_eq!(load(dir.path()).unwrap().backup_retention(), Ok(3));
    }

    #[test]
    fn retention_bounds() {
        let cases = [
            ("1", Ok(1)),
            ("4294967295", Ok(u32::MAX)),
            ("0", Err(())),
            ("-1", Err(())),
            ("4294967296", Err(())),
            ("\"5\"", Err(())),
            ("2.0", Err(())),
            ("true", Err(())),
        ];
        for (value, want) in cases {
            let config: Config = toml::from_str(&format!("backup_retention = {value}")).unwrap();
            let got = config.backup_retention().map_err(|_| ());
            assert_eq!(got, want, "backup_retention = {value}");
        }
    }

    #[test]
    fn bad_retention_still_loads() {
        // The value is refused by `backup`, not here; see store::backup::run.
        for value in ["0", "-1", "\"5\"", "2.5", "4294967296"] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(
                dir.path().join(CONFIG_FILE),
                format!("backup_retention = {value}\n"),
            )
            .unwrap();
            assert!(load(dir.path()).is_ok(), "backup_retention = {value}");
        }
    }

    #[test]
    fn invalid_toml_is_config_invalid() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), "default_project = [").unwrap();
        assert_eq!(load(dir.path()).unwrap_err().code(), "config_invalid");
    }
}
