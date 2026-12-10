//! Library-level store tests. No T-1 command opens the store, so these call
//! `Store::open` directly with a temp home.

use std::path::{Path, PathBuf};
use std::thread;

use shogen::store::Store;
use tempfile::TempDir;

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn open_creates_private_home_and_migrates_to_the_latest_version() {
    let tmp = TempDir::new().unwrap();
    // A nested path that doesn't exist yet, as on a real first run.
    let home = tmp.path().join("nested").join("shogen-home");

    let store = Store::open(&home).unwrap();

    assert!(home.join("store.db").is_file());
    assert!(home.join("backups").is_dir());
    assert_eq!(store.schema_version().unwrap(), 5);
    assert_eq!(Store::latest_schema_version(), 5);
    #[cfg(unix)]
    {
        assert_eq!(mode(&home), 0o700, "home mode");
        assert_eq!(mode(&home.join("backups")), 0o700, "backups mode");
    }
    // A fresh store has nothing to back up.
    assert_eq!(std::fs::read_dir(home.join("backups")).unwrap().count(), 0);
}

#[test]
fn open_sets_connection_pragmas() {
    let tmp = TempDir::new().unwrap();
    let store = Store::open(tmp.path()).unwrap();
    let conn = store.conn();

    let journal: String = conn
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    let fk: i64 = conn
        .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
        .unwrap();
    let busy: i64 = conn
        .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
        .unwrap();
    let sync: i64 = conn
        .query_row("PRAGMA synchronous", [], |r| r.get(0))
        .unwrap();

    assert_eq!(journal.to_lowercase(), "wal");
    assert_eq!(fk, 1);
    assert_eq!(busy, 5000);
    assert_eq!(sync, 1, "synchronous = NORMAL");
}

#[test]
fn reopening_is_a_no_op() {
    let tmp = TempDir::new().unwrap();
    drop(Store::open(tmp.path()).unwrap());
    let store = Store::open(tmp.path()).unwrap();
    assert_eq!(store.schema_version().unwrap(), 5);
    assert_eq!(
        std::fs::read_dir(tmp.path().join("backups"))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn write_commits_on_ok_and_rolls_back_on_err() {
    let tmp = TempDir::new().unwrap();
    let mut store = Store::open(tmp.path()).unwrap();

    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO projects (name, created_at) VALUES ('kept', '2026-11-23T00:00:00.000Z')",
                [],
            )?;
            Ok(())
        })
        .unwrap();

    let result: Result<(), shogen::Error> = store.write(|tx| {
        tx.execute(
            "INSERT INTO projects (name, created_at) VALUES ('dropped', '2026-11-23T00:00:00.000Z')",
            [],
        )?;
        Err(shogen::Error::NoHomeDir) // any error: the insert above must roll back
    });
    assert!(result.is_err());

    let names: Vec<String> = store
        .conn()
        .prepare("SELECT name FROM projects ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert_eq!(names, vec!["kept".to_string()]);
}

#[test]
fn foreign_keys_are_enforced_in_writes() {
    let tmp = TempDir::new().unwrap();
    let mut store = Store::open(tmp.path()).unwrap();
    let err = store
        .write(|tx| {
            tx.execute(
                "INSERT INTO events (project_id, kind, actor, created_at)
                 VALUES (999, 'created', 'operator', '2026-11-23T00:00:00.000Z')",
                [],
            )?;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(err.code(), "store_io");
}

/// An existing directory set to `mode`, restored to 0700 on drop, so a panic in
/// the test still lets `TempDir` remove it. Declare it after the `TempDir` so it
/// drops first.
#[cfg(unix)]
struct LockedDir(PathBuf);

#[cfg(unix)]
impl LockedDir {
    /// Sets `dir` to `mode`. Mode 000 hides the directory from this process;
    /// 0500 lets it read but not create or write. `None` when the mode doesn't
    /// restrict this process (root ignores it), so the caller can skip.
    fn lock(dir: PathBuf, mode: u32) -> Option<Self> {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).unwrap();
        let locked = LockedDir(dir);
        match std::fs::create_dir(locked.0.join("probe")) {
            Ok(()) => {
                let _ = std::fs::remove_dir(locked.0.join("probe"));
                None
            }
            Err(_) => Some(locked),
        }
    }
}

#[cfg(unix)]
impl Drop for LockedDir {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        // Errors can't be reported from drop; the TempDir cleanup shows any leftover.
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
    }
}

#[cfg(unix)]
#[test]
fn a_home_that_cannot_be_reached_is_store_unreachable() {
    let tmp = TempDir::new().unwrap();
    let parent = tmp.path().join("locked");
    std::fs::create_dir(&parent).unwrap();
    let Some(locked) = LockedDir::lock(parent, 0o000) else {
        eprintln!("skipped: mode 000 does not restrict this process (running as root?)");
        return;
    };
    let err = Store::open(&locked.0.join("shogen-home"))
        .err()
        .expect("open must fail under a locked parent");
    assert_eq!(err.code(), "store_unreachable");
    assert_eq!(err.kind(), shogen::error::ErrorKind::Internal);
}

/// The sandbox case that allows the stat but denies writes: the home can be
/// read, so the directory checks pass, but SQLite can't create the `-wal` and
/// `-shm` files for the existing store. This must be `store_unreachable`, not a
/// generic `store_io`.
#[cfg(unix)]
#[test]
fn a_home_that_is_readable_but_not_writable_is_store_unreachable() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    // A store that already exists, so the next open must read it.
    drop(Store::open(&home).unwrap());
    let Some(_locked) = LockedDir::lock(home.clone(), 0o500) else {
        eprintln!("skipped: mode 0500 does not restrict this process (running as root?)");
        return;
    };
    let err = Store::open(&home)
        .err()
        .expect("open must fail when the home is read-only");
    assert_eq!(err.code(), "store_unreachable", "{err}");
    assert_eq!(err.kind(), shogen::error::ErrorKind::Internal);
}

/// A store file that can be read but not written: the first write (here, the
/// v1 migration of an empty database) is denied by the file's mode.
#[cfg(unix)]
#[test]
fn a_store_file_that_is_read_only_is_store_unreachable() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    std::fs::create_dir(&home).unwrap();
    std::fs::create_dir(home.join("backups")).unwrap();
    let file = home.join("store.db");
    std::fs::write(&file, b"").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o400)).unwrap();
    if std::fs::OpenOptions::new().write(true).open(&file).is_ok() {
        eprintln!("skipped: mode 0400 does not restrict this process (running as root?)");
        return;
    }
    let err = Store::open(&home)
        .err()
        .expect("open must fail when the store file is read-only");
    assert_eq!(err.code(), "store_unreachable", "{err}");
    assert_eq!(err.kind(), shogen::error::ErrorKind::Internal);
}

/// The sandbox case that allows reads but denies writes after the open already
/// succeeded (for example, another process holds the store with `-wal` and
/// `-shm` present, and this process's writes are refused). Opening is fine, so
/// the first write must fail as `store_unreachable`, not `store_io`.
///
/// This reproduces the refusal with SQLite's `query_only`, which makes every
/// write fail with `SQLITE_READONLY` ("attempt to write a readonly database")
/// without needing a sandbox or root-sensitive file modes.
#[test]
fn a_write_refused_after_open_is_store_unreachable() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().to_path_buf();
    let mut store = Store::open(&home).unwrap();
    store
        .conn()
        .pragma_update(None, "query_only", true)
        .unwrap();

    let err = store
        .write(|tx| {
            tx.execute(
                "INSERT INTO projects (name, created_at) VALUES ('p', '2026-11-23T00:00:00.000Z')",
                [],
            )?;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(err.code(), "store_unreachable", "{err}");
    assert_eq!(err.kind(), shogen::error::ErrorKind::Internal);
    assert!(
        err.to_string().contains(&home.display().to_string()),
        "message should name the store: {err}"
    );
}

/// The write path maps only SQLite access failures. Any other error the write
/// closure returns (here a usage error) reaches the caller unchanged.
#[test]
fn a_write_closure_error_is_not_remapped() {
    let tmp = TempDir::new().unwrap();
    let mut store = Store::open(tmp.path()).unwrap();
    let err = store
        .write(|_tx| -> Result<(), shogen::Error> {
            Err(shogen::Error::Usage {
                message: "bad input".into(),
            })
        })
        .unwrap_err();
    assert_eq!(err.code(), "usage");
}

#[test]
fn a_file_at_the_home_path_is_store_not_dir() {
    let tmp = TempDir::new().unwrap();
    let file = tmp.path().join("shogen-home");
    std::fs::write(&file, b"x").unwrap();
    let err = Store::open(&file).err().expect("open must fail");
    assert_eq!(err.code(), "store_not_dir");
}

#[test]
fn two_threads_write_200_rows_each_without_busy() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().to_path_buf();

    let mut setup = Store::open(&home).unwrap();
    let project_id: i64 = setup
        .write(|tx| {
            tx.execute(
                "INSERT INTO projects (name, created_at) VALUES ('p', '2026-11-23T00:00:00.000Z')",
                [],
            )?;
            Ok(tx.last_insert_rowid())
        })
        .unwrap();

    // Each thread owns its own Store (a Connection can't be shared between
    // threads), and `home` is cloned into each closure because `move` takes ownership.
    let handles: Vec<_> = (0..2)
        .map(|t| {
            let home = home.clone();
            thread::spawn(move || -> Result<(), shogen::Error> {
                let mut store = Store::open(&home)?;
                for i in 0..200 {
                    store.write(|tx| {
                        tx.execute(
                            "INSERT INTO events (project_id, kind, actor, payload, created_at)
                             VALUES (?1, 'test', ?2, ?3, '2026-11-23T00:00:00.000Z')",
                            (project_id, format!("thread-{t}"), format!("{{\"i\":{i}}}")),
                        )?;
                        Ok(())
                    })?;
                }
                Ok(())
            })
        })
        .collect();

    for handle in handles {
        handle
            .join()
            .expect("writer thread panicked")
            .expect("write failed");
    }

    let count: i64 = setup
        .conn()
        .query_row("SELECT count(*) FROM events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 400);
}

/// The column names of a table in a fresh store.
fn columns(store: &Store, table: &str) -> Vec<String> {
    let mut stmt = store
        .conn()
        .prepare("SELECT name FROM pragma_table_info(?1)")
        .unwrap();
    stmt.query_map([table], |r| r.get::<_, String>(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn schema_has_the_revision_7_columns_and_none_of_the_removed_ones() {
    let tmp = TempDir::new().unwrap();
    let store = Store::open(tmp.path()).unwrap();
    assert_eq!(store.schema_version().unwrap(), 5);

    let items = columns(&store, "items");
    for want in [
        "summary",
        "risk",
        "risk_reason",
        "checks",
        "owner",
        "claimed_at",
        "source_plan_version",
        "verify",
        "item_type",
    ] {
        assert!(items.iter().any(|c| c == want), "items lacks {want}");
    }
    for gone in [
        "done_at",
        "acceptance_mode",
        "review_mode",
        "priority",
        "tags",
        "locally_edited",
        "triage",
    ] {
        assert!(!items.iter().any(|c| c == gone), "items still has {gone}");
    }

    let plans = columns(&store, "plans");
    for want in ["success_criteria", "checks", "item_checks", "merge_target"] {
        assert!(plans.iter().any(|c| c == want), "plans lacks {want}");
    }
    for gone in ["tags", "acceptance_mode", "status"] {
        assert!(!plans.iter().any(|c| c == gone), "plans still has {gone}");
    }

    assert!(
        columns(&store, "plan_versions")
            .iter()
            .any(|c| c == "base_version")
    );
}
