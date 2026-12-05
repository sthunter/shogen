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

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, Transaction, TransactionBehavior};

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

        let mut conn = Connection::open(home.join(STORE_FILE))?;
        configure(&conn)?;
        migrate::migrate(&mut conn, migrate::MIGRATIONS, &backups)?;
        Ok(Store { conn })
    }

    /// Run `f` inside a `BEGIN IMMEDIATE` transaction: commit if it returns
    /// `Ok`, roll back if it returns `Err`. This is the only way to write.
    ///
    /// `IMMEDIATE` takes the write lock up front, so two writers queue on
    /// `busy_timeout` instead of failing midway with `SQLITE_BUSY` when a read
    /// transaction tries to upgrade.
    ///
    /// Every mutation and its `events` row must happen inside the same call.
    pub fn write<T, F>(&mut self, f: F) -> Result<T, Error>
    where
        F: FnOnce(&Transaction<'_>) -> Result<T, Error>,
    {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // On `Err` (or a panic) `tx` is dropped here, which rolls it back.
        let value = f(&tx)?;
        tx.commit()?;
        Ok(value)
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
