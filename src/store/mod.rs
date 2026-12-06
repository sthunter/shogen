//! The SQLite store: opening, migrating, and the single write path.

pub mod backup;
pub mod edges;
pub mod events;
pub mod home;
pub mod items;
mod migrate;
pub mod notes;
pub mod plans;
pub mod projects;
pub mod snapshot;

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, ErrorCode, Transaction, TransactionBehavior};

use crate::error::Error;

pub const STORE_FILE: &str = "store.db";
pub const BACKUPS_DIR: &str = "backups";

/// An open, migrated store.
///
/// Owns one `rusqlite::Connection`. A connection can move between threads
/// (`Send`) but can't be shared by them (not `Sync`), so each thread opens its
/// own `Store` on the same home. SQLite's locking plus `busy_timeout`
/// serialize the writers.
pub struct Store {
    conn: Connection,
    /// The store directory, kept so write failures can name it.
    home: PathBuf,
}

impl Store {
    /// Open the store under `home`, creating `home` and `home/backups`
    /// (mode 0700) and migrating to the latest schema.
    ///
    /// Takes an explicit path and never reads the environment; the binary
    /// resolves the home with `home::home_from_env()` first.
    pub fn open(home: &Path) -> Result<Store, Error> {
        let backups = home.join(BACKUPS_DIR);
        home::ensure_private_dir(home)?;
        home::ensure_private_dir(&backups)?;
        open_db(home, &backups).map_err(|err| unreachable_if_denied(home, err))
    }

    /// Run `f` inside a `BEGIN IMMEDIATE` transaction: commit if it returns
    /// `Ok`, roll back if it returns `Err`. This is the only way to write.
    ///
    /// `IMMEDIATE` takes the write lock up front, so two writers queue on
    /// `busy_timeout` instead of failing midway with `SQLITE_BUSY` when a read
    /// transaction tries to upgrade.
    ///
    /// Every mutation and its `events` row must happen inside the same call.
    ///
    /// A SQLite access failure here (for example `SQLITE_READONLY` when the
    /// sandbox allows reads but not writes, after the open succeeded) maps to
    /// `store_unreachable`, the same as one at open.
    pub fn write<T, F>(&mut self, f: F) -> Result<T, Error>
    where
        F: FnOnce(&Transaction<'_>) -> Result<T, Error>,
    {
        write_tx(&mut self.conn, f).map_err(|err| unreachable_if_denied(&self.home, err))
    }

    /// Shared, read-only access for queries.
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    pub fn schema_version(&self) -> Result<u32, Error> {
        migrate::user_version(&self.conn)
    }

    /// The schema version this build migrates to.
    pub fn latest_schema_version() -> u32 {
        migrate::latest_version(migrate::MIGRATIONS)
    }
}

/// Open the database file, set its pragmas and migrate it. Every failure here
/// is raw: `Store::open` decides which ones mean "this process can't reach the
/// store".
fn open_db(home: &Path, backups: &Path) -> Result<Store, Error> {
    let mut conn = Connection::open(home.join(STORE_FILE))?;
    configure(&conn)?;
    migrate::migrate(&mut conn, migrate::MIGRATIONS, backups)?;
    Ok(Store {
        conn,
        home: home.to_path_buf(),
    })
}

/// One `BEGIN IMMEDIATE` transaction around `f`, with no error mapping.
/// `Store::write` maps the result.
fn write_tx<T, F>(conn: &mut Connection, f: F) -> Result<T, Error>
where
    F: FnOnce(&Transaction<'_>) -> Result<T, Error>,
{
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // On `Err` (or a panic) `tx` is dropped here, which rolls it back.
    let value = f(&tx)?;
    tx.commit()?;
    Ok(value)
}

/// Report a SQLite failure that means the store files can't be opened or
/// written by this process as `store_unreachable`, the same error as a failed
/// directory create. A sandbox can allow the stat and still deny the database,
/// its `-wal` or `-shm` file, or the backup write, and each of those shows up
/// here as a SQLite access error. Other failures (corruption, a locked
/// database) are returned unchanged.
fn unreachable_if_denied(home: &Path, err: Error) -> Error {
    let sqlite = match &err {
        Error::Db(source) | Error::MigrationFailed { source, .. } => source,
        _ => return err,
    };
    let denied = matches!(
        sqlite,
        rusqlite::Error::SqliteFailure(e, _)
            if matches!(
                e.code,
                ErrorCode::CannotOpen | ErrorCode::PermissionDenied | ErrorCode::ReadOnly
            )
    );
    if !denied {
        return err;
    }
    Error::StoreUnreachable {
        path: home.to_path_buf(),
        source: io::Error::other(sqlite.to_string()),
    }
}

fn configure(conn: &Connection) -> Result<(), Error> {
    // Set the timeout first so switching the journal mode can wait for a lock too.
    conn.busy_timeout(Duration::from_millis(5000))?;
    // journal_mode answers with the resulting mode as a row, so it needs
    // pragma_update_and_check; WAL is persistent in the file once set.
    let _mode: String =
        conn.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::ffi;

    /// A case for `unreachable_if_denied`: a name, a way to build the error
    /// (`Error` is not `Clone`), and the expected code.
    type Case = (&'static str, fn() -> Error, &'static str);

    fn sqlite_failure(code: std::os::raw::c_int) -> rusqlite::Error {
        rusqlite::Error::SqliteFailure(ffi::Error::new(code), None)
    }

    #[test]
    fn sqlite_access_failures_become_store_unreachable() {
        let home = Path::new("/nonexistent/store");
        let cases: &[Case] = &[
            (
                "cannot open the file or its -wal/-shm",
                || Error::Db(sqlite_failure(ffi::SQLITE_CANTOPEN)),
                "store_unreachable",
            ),
            (
                "permission denied by the OS",
                || Error::Db(sqlite_failure(ffi::SQLITE_PERM)),
                "store_unreachable",
            ),
            (
                "read-only database file",
                || Error::Db(sqlite_failure(ffi::SQLITE_READONLY)),
                "store_unreachable",
            ),
            (
                "migration cannot write the store",
                || Error::MigrationFailed {
                    version: 1,
                    source: sqlite_failure(ffi::SQLITE_READONLY),
                },
                "store_unreachable",
            ),
            (
                "corrupt file is not an access failure",
                || Error::Db(sqlite_failure(ffi::SQLITE_CORRUPT)),
                "store_io",
            ),
            (
                "migration SQL error is not an access failure",
                || Error::MigrationFailed {
                    version: 1,
                    source: sqlite_failure(ffi::SQLITE_ERROR),
                },
                "migration_failed",
            ),
            ("not a SQLite error", || Error::NoHomeDir, "no_home_dir"),
        ];
        for (name, make, want) in cases {
            let got = unreachable_if_denied(home, make());
            assert_eq!(got.code(), *want, "{name}: {got}");
        }
    }

    #[test]
    fn mapped_error_names_the_home_and_the_sqlite_cause() {
        let home = Path::new("/nonexistent/store");
        let got = unreachable_if_denied(home, Error::Db(sqlite_failure(ffi::SQLITE_CANTOPEN)));
        assert_eq!(got.code(), "store_unreachable");
        let message = got.to_string();
        assert!(
            message.starts_with("store at /nonexistent/store "),
            "{message}"
        );
        assert!(
            message.contains("unable to open database file"),
            "{message}"
        );
    }
}
