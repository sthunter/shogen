//! Schema migrations, tracked with `PRAGMA user_version`.
//!
//! Before cutover, `0001_init.sql` is edited in place. After cutover the list is
//! append-only: never edit a migration that has run against the real store.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, TransactionBehavior};

use crate::error::Error;

pub(crate) struct Migration {
    pub version: u32,
    pub sql: &'static str,
}

/// Every migration, in order. Versions must be 1, 2, 3, ... with no gaps.
pub(crate) const MIGRATIONS: &[Migration] = &[Migration {
    version: 1,
    sql: include_str!("../../migrations/0001_init.sql"),
}];

/// The schema version this build expects.
pub(crate) fn latest_version(migrations: &[Migration]) -> u32 {
    migrations.last().map_or(0, |m| m.version)
}

pub(crate) fn user_version(conn: &Connection) -> Result<u32, Error> {
    Ok(conn.query_row("PRAGMA user_version", [], |row| row.get(0))?)
}

/// Bring the store up to the latest version in `migrations`.
///
/// A non-empty store that is behind is first copied with `VACUUM INTO` to
/// `backups_dir/store-v<from>-<timestamp>.db`. A store from a newer build is
/// refused rather than touched.
///
/// `migrations` is a parameter (not always `MIGRATIONS`) so tests can supply a
/// throwaway second migration.
pub(crate) fn migrate(
    conn: &mut Connection,
    migrations: &[Migration],
    backups_dir: &Path,
) -> Result<(), Error> {
    let latest = latest_version(migrations);
    let current = user_version(conn)?;

    if current > latest {
        return Err(Error::StoreTooNew {
            found: current,
            supported: latest,
        });
    }
    if current == latest {
        return Ok(());
    }

    if !is_empty(conn)? {
        backup(conn, backups_dir, current)?;
    }

    for migration in migrations.iter().filter(|m| m.version > current) {
        apply(conn, migration)?;
    }
    Ok(())
}

/// True for a brand-new database file with no schema objects at all.
fn is_empty(conn: &Connection) -> Result<bool, Error> {
    let count: i64 = conn.query_row("SELECT count(*) FROM sqlite_master", [], |row| row.get(0))?;
    Ok(count == 0)
}

fn backup(conn: &Connection, backups_dir: &Path, from_version: u32) -> Result<PathBuf, Error> {
    // No colons, so the name is safe on every filesystem. Milliseconds keep
    // two quick upgrades from colliding.
    let stamp = jiff::Timestamp::now().strftime("%Y%m%dT%H%M%S%.3fZ");
    let path = backups_dir.join(format!("store-v{from_version}-{stamp}.db"));

    // VACUUM INTO takes an expression, so the path is bound as a parameter
    // instead of being spliced into the SQL string.
    let path_text = path.to_string_lossy().into_owned();
    conn.execute("VACUUM INTO ?1", [&path_text])?;
    Ok(path)
}

/// Apply one migration in its own `BEGIN IMMEDIATE` transaction.
fn apply(conn: &mut Connection, migration: &Migration) -> Result<(), Error> {
    let failed = |source| Error::MigrationFailed {
        version: migration.version,
        source,
    };

    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(failed)?;

    // Re-check under the write lock: another process may have opened the same
    // store at the same moment and already applied this migration.
    let current: u32 = tx
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(failed)?;
    if current >= migration.version {
        return Ok(()); // dropping `tx` rolls back the (empty) transaction
    }

    tx.execute_batch(migration.sql).map_err(failed)?;
    // PRAGMA doesn't accept bound parameters; `version` is a u32 we control.
    tx.execute_batch(&format!("PRAGMA user_version = {}", migration.version))
        .map_err(failed)?;
    tx.commit().map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    const V2: Migration = Migration {
        version: 2,
        sql: "CREATE TABLE wp1_test_extra (x INTEGER);",
    };

    fn setup() -> (TempDir, Connection, PathBuf) {
        let dir = TempDir::new().unwrap();
        let backups = dir.path().join("backups");
        std::fs::create_dir(&backups).unwrap();
        let conn = Connection::open(dir.path().join("store.db")).unwrap();
        (dir, conn, backups)
    }

    fn backup_files(backups: &Path) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = std::fs::read_dir(backups)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        files.sort();
        files
    }

    #[test]
    fn fresh_store_migrates_to_latest_without_backup() {
        let (_dir, mut conn, backups) = setup();
        migrate(&mut conn, MIGRATIONS, &backups).unwrap();
        assert_eq!(user_version(&conn).unwrap(), 1);
        assert!(backup_files(&backups).is_empty());
    }

    #[test]
    fn upgrade_from_older_version_writes_backup() {
        let (_dir, mut conn, backups) = setup();
        let v1_only = &MIGRATIONS[..1];
        let v1_and_v2 = [
            Migration {
                version: 1,
                sql: MIGRATIONS[0].sql,
            },
            V2,
        ];

        migrate(&mut conn, v1_only, &backups).unwrap();
        conn.execute(
            "INSERT INTO projects (name, created_at) VALUES ('p', '2026-11-23T00:00:00.000Z')",
            [],
        )
        .unwrap();

        migrate(&mut conn, &v1_and_v2, &backups).unwrap();
        assert_eq!(user_version(&conn).unwrap(), 2);

        let files = backup_files(&backups);
        assert_eq!(files.len(), 1, "expected one backup, got {files:?}");
        let name = files[0].file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with("store-v1-") && name.ends_with(".db"),
            "{name}"
        );

        // The backup is the pre-migration store: version 1, with our row, without v2's table.
        let backup = Connection::open(&files[0]).unwrap();
        assert_eq!(user_version(&backup).unwrap(), 1);
        let projects: i64 = backup
            .query_row("SELECT count(*) FROM projects", [], |r| r.get(0))
            .unwrap();
        assert_eq!(projects, 1);
        let extra: i64 = backup
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name = 'wp1_test_extra'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(extra, 0);
    }

    #[test]
    fn migrate_is_idempotent() {
        let (_dir, mut conn, backups) = setup();
        migrate(&mut conn, MIGRATIONS, &backups).unwrap();
        migrate(&mut conn, MIGRATIONS, &backups).unwrap();
        assert_eq!(user_version(&conn).unwrap(), 1);
        assert!(backup_files(&backups).is_empty());
    }

    #[test]
    fn newer_store_is_refused() {
        let (_dir, mut conn, backups) = setup();
        conn.execute_batch("PRAGMA user_version = 99").unwrap();
        let err = migrate(&mut conn, MIGRATIONS, &backups).unwrap_err();
        assert_eq!(err.code(), "store_too_new");
        assert_eq!(user_version(&conn).unwrap(), 99);
    }

    #[test]
    fn failed_migration_rolls_back_and_keeps_version() {
        let (_dir, mut conn, backups) = setup();
        migrate(&mut conn, &MIGRATIONS[..1], &backups).unwrap();
        let broken = [
            Migration {
                version: 1,
                sql: MIGRATIONS[0].sql,
            },
            Migration {
                version: 2,
                sql: "CREATE TABLE half_done (x); THIS IS NOT SQL;",
            },
        ];
        let err = migrate(&mut conn, &broken, &backups).unwrap_err();
        assert_eq!(err.code(), "migration_failed");
        assert_eq!(user_version(&conn).unwrap(), 1);
        let half: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name = 'half_done'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(half, 0, "partial migration was not rolled back");
    }

    #[test]
    fn migration_versions_are_sequential() {
        for (i, m) in MIGRATIONS.iter().enumerate() {
            assert_eq!(m.version as usize, i + 1);
        }
    }
}
