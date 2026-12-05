//! Timestamped copies of the store in `backups/`, written with `VACUUM INTO`
//! and pruned to the newest few.
//!
//! Pre-migration copies (see `migrate.rs`) use the same folder and naming, so
//! they count toward retention too.

use std::path::{Path, PathBuf};

use rusqlite::Connection;

use super::{BACKUPS_DIR, Store};
use crate::config;
use crate::error::Error;

/// What one `run` wrote and removed.
#[derive(Debug)]
pub struct Outcome {
    pub written: PathBuf,
    pub removed: Vec<PathBuf>,
    pub retention: u32,
}

/// Copy the open store into `home/backups/`, then keep only the newest
/// `backup_retention` copies (from `config.toml`, default 10).
pub fn run(store: &Store, home: &Path) -> Result<Outcome, Error> {
    let retention = config::load(home)?.backup_retention();
    if retention == 0 {
        // Checked here rather than in config::load, so other commands that
        // load config.toml (project resolution, status) keep working.
        return Err(Error::ConfigInvalid {
            path: home.join(config::CONFIG_FILE),
            message: "backup_retention must be at least 1".to_string(),
        });
    }
    let backups_dir = home.join(BACKUPS_DIR);
    let written = write(store.conn(), &backups_dir, store.schema_version()?)?;
    let removed = prune(&backups_dir, retention)?;
    Ok(Outcome {
        written,
        removed,
        retention,
    })
}

/// `VACUUM INTO` a new file named `store-v<version>-<stamp>.db`.
pub(crate) fn write(conn: &Connection, backups_dir: &Path, version: u32) -> Result<PathBuf, Error> {
    // No colons, so the name is safe on every filesystem. Milliseconds keep
    // two quick copies from colliding.
    let stamp = jiff::Timestamp::now().strftime("%Y%m%dT%H%M%S%.3fZ");
    let path = backups_dir.join(format!("store-v{version}-{stamp}.db"));

    // VACUUM INTO takes an expression, so the path is bound as a parameter
    // instead of being spliced into the SQL string.
    let path_text = path.to_string_lossy().into_owned();
    conn.execute("VACUUM INTO ?1", [&path_text])?;
    Ok(path)
}

/// Remove all but the newest `keep` copies and return the removed paths.
///
/// Copies are ordered by their timestamp, not their file name: the version
/// prefix would otherwise sort ahead of the time. Files that don't match the
/// naming are left alone.
pub(crate) fn prune(backups_dir: &Path, keep: u32) -> Result<Vec<PathBuf>, Error> {
    let mut copies: Vec<(String, PathBuf)> = Vec::new();
    let entries = std::fs::read_dir(backups_dir).map_err(|e| io_error(backups_dir, e))?;
    for entry in entries {
        let entry = entry.map_err(|e| io_error(backups_dir, e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(stamp) = stamp_of(&name) {
            copies.push((stamp.to_string(), entry.path()));
        }
    }
    copies.sort();

    let excess = copies.len().saturating_sub(keep as usize);
    let mut removed = Vec::with_capacity(excess);
    for (_, path) in copies.drain(..excess) {
        std::fs::remove_file(&path).map_err(|e| io_error(&path, e))?;
        removed.push(path);
    }
    Ok(removed)
}

/// The timestamp in a `store-v<n>-<stamp>.db` name, or `None` for anything else.
fn stamp_of(name: &str) -> Option<&str> {
    let rest = name.strip_prefix("store-v")?.strip_suffix(".db")?;
    let (version, stamp) = rest.split_once('-')?;
    let version_ok = !version.is_empty() && version.bytes().all(|b| b.is_ascii_digit());
    (version_ok && !stamp.is_empty()).then_some(stamp)
}

fn io_error(path: &Path, source: std::io::Error) -> Error {
    Error::StoreIo {
        path: path.to_path_buf(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn only_store_copies_have_a_stamp() {
        let cases = [
            (
                "store-v1-20260101T000000.000Z.db",
                Some("20260101T000000.000Z"),
            ),
            (
                "store-v12-20260101T000000.000Z.db",
                Some("20260101T000000.000Z"),
            ),
            ("store-v-20260101T000000.000Z.db", None),
            ("store-vx-20260101T000000.000Z.db", None),
            ("store-v1-.db", None),
            ("store-v1-20260101.txt", None),
            ("store.db", None),
            ("notes.txt", None),
        ];
        for (name, want) in cases {
            assert_eq!(stamp_of(name), want, "{name}");
        }
    }

    #[test]
    fn prune_keeps_the_newest_by_time_not_by_name() {
        let dir = TempDir::new().unwrap();
        // Version 2 sorts after version 1 by name, but this copy is the oldest.
        let names = [
            "store-v2-20260101T000000.000Z.db",
            "store-v1-20261231T000000.000Z.db",
            "store-v1-20260601T000000.000Z.db",
            "notes.txt",
        ];
        for name in names {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }

        let removed = prune(dir.path(), 2).unwrap();
        assert_eq!(removed, vec![dir.path().join(names[0])]);
        assert!(dir.path().join(names[1]).exists());
        assert!(dir.path().join(names[2]).exists());
        assert!(
            dir.path().join("notes.txt").exists(),
            "unrelated file removed"
        );
    }

    #[test]
    fn prune_with_fewer_copies_than_keep_removes_nothing() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("store-v1-20260101T000000.000Z.db"), "x").unwrap();
        assert!(prune(dir.path(), 10).unwrap().is_empty());
    }
}
