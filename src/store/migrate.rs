//! Schema migrations, tracked with `PRAGMA user_version`.
//!
//! Before cutover, `0001_init.sql` is edited in place. After cutover the list is
//! append-only: never edit a migration that has run against the real store.

use std::path::Path;

use rusqlite::{Connection, TransactionBehavior};

use crate::error::Error;

pub(crate) struct Migration {
    pub version: u32,
    pub sql: &'static str,
}

/// Every migration, in order. Versions must be 1, 2, 3, ... with no gaps.
pub(crate) const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        sql: include_str!("../../migrations/0001_init.sql"),
    },
    Migration {
        version: 2,
        sql: include_str!("../../migrations/0002_verify.sql"),
    },
    Migration {
        version: 3,
        sql: include_str!("../../migrations/0003_drop_plan_status.sql"),
    },
    Migration {
        version: 4,
        sql: include_str!("../../migrations/0004_drop_triage.sql"),
    },
    Migration {
        version: 5,
        sql: include_str!("../../migrations/0005_item_type.sql"),
    },
];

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
        super::backup::write(conn, backups_dir, current)?;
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
    use std::path::PathBuf;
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
        assert_eq!(user_version(&conn).unwrap(), latest_version(MIGRATIONS));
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
        assert_eq!(user_version(&conn).unwrap(), latest_version(MIGRATIONS));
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

    #[test]
    fn v2_store_with_draft_plan_upgrades_to_v3_as_active() {
        use crate::derive::checks::Registry;
        use crate::derive::evaluate;
        use crate::derive::plans::PlanProgress;
        use crate::model::{ItemId, Project};
        use crate::store::plans::find_plan;
        use crate::store::snapshot::load_snapshot;

        let (_dir, mut conn, backups) = setup();
        migrate(&mut conn, &MIGRATIONS[..2], &backups).unwrap();
        assert_eq!(user_version(&conn).unwrap(), 2);

        conn.execute_batch(
            "INSERT INTO projects (name, created_at) VALUES ('p', '2026-11-23T00:00:00.000Z');
             INSERT INTO plans (project_id, id, title, status, checks, created_at, updated_at)
             VALUES (1, 'PLAN-1', 'Draft plan', 'draft', '[]', '2026-11-23T00:00:00.000Z', '2026-11-23T00:00:00.000Z');
             INSERT INTO items (project_id, id, kind, title, state, triage, created_at, updated_at)
             VALUES (1, 'T-1', 'task', 'First task', 'open', 'ready', '2026-11-23T00:00:00.000Z', '2026-11-23T00:00:00.000Z');
             INSERT INTO edges (project_id, from_id, to_id, type, attrs, created_at)
             VALUES (1, 'T-1', 'PLAN-1', 'plan', '{\"ord\":1}', '2026-11-23T00:00:00.000Z');",
        )
        .unwrap();

        migrate(&mut conn, MIGRATIONS, &backups).unwrap();
        assert_eq!(user_version(&conn).unwrap(), latest_version(MIGRATIONS));

        // Backup written before migrating from v2.
        let files = backup_files(&backups);
        assert_eq!(files.len(), 1, "expected one backup, got {files:?}");
        let name = files[0].file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with("store-v2-") && name.ends_with(".db"),
            "{name}"
        );

        // `plans.status` is gone.
        let has_status: i64 = conn
            .query_row(
                "SELECT count(*) FROM pragma_table_info('plans') WHERE name = 'status'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(has_status, 0);

        // The formerly draft plan loads cleanly and is treated as active with T-1 ready.
        let plan_id = ItemId::parse("PLAN-1").unwrap();
        let record = find_plan(&conn, 1, &plan_id).unwrap().unwrap();
        assert_eq!(record.title, "Draft plan");

        let project = Project {
            id: 1,
            name: "p".to_string(),
            created_at: "2026-11-23T00:00:00.000Z".to_string(),
        };
        let snap = load_snapshot(&conn, &project).unwrap();
        let eval = evaluate(
            &snap,
            &Registry::builtin(),
            "2026-11-28T12:00:00Z".parse().unwrap(),
        );
        assert_eq!(eval.plans[&plan_id].progress, PlanProgress::Active);
        assert!(
            eval.item(&ItemId::parse("T-1").unwrap())
                .unwrap()
                .readiness
                .ready
        );
    }

    #[test]
    fn v3_store_with_ready_and_backlog_items_upgrades_to_v4() {
        use crate::derive::checks::Registry;
        use crate::derive::columns::{Column, Placement};
        use crate::derive::evaluate;
        use crate::model::{ItemId, Project};
        use crate::store::snapshot::load_snapshot;

        let (_dir, mut conn, backups) = setup();
        migrate(&mut conn, &MIGRATIONS[..3], &backups).unwrap();
        assert_eq!(user_version(&conn).unwrap(), 3);

        conn.execute_batch(
            "INSERT INTO projects (name, created_at) VALUES ('p', '2026-11-23T00:00:00.000Z');
             INSERT INTO plans (project_id, id, title, checks, created_at, updated_at)
             VALUES (1, 'PLAN-1', 'Plan one', '[]', '2026-11-23T00:00:00.000Z', '2026-11-23T00:00:00.000Z');
             INSERT INTO items (project_id, id, kind, title, state, triage, created_at, updated_at)
             VALUES (1, 'T-1', 'task', 'Plan item was backlog', 'open', 'backlog', '2026-11-23T00:00:00.000Z', '2026-11-23T00:00:00.000Z'),
                    (1, 'T-2', 'task', 'Plan item was ready', 'open', 'ready', '2026-11-23T00:00:00.000Z', '2026-11-23T00:00:00.000Z'),
                    (1, 'T-3', 'task', 'Standalone was ready', 'open', 'ready', '2026-11-23T00:00:00.000Z', '2026-11-23T00:00:00.000Z'),
                    (1, 'T-4', 'task', 'Standalone was backlog', 'open', 'backlog', '2026-11-23T00:00:00.000Z', '2026-11-23T00:00:00.000Z');
             INSERT INTO edges (project_id, from_id, to_id, type, attrs, created_at)
             VALUES (1, 'T-1', 'PLAN-1', 'plan', '{\"ord\":1}', '2026-11-23T00:00:00.000Z'),
                    (1, 'T-2', 'PLAN-1', 'plan', '{\"ord\":2}', '2026-11-23T00:00:00.000Z');",
        )
        .unwrap();

        migrate(&mut conn, MIGRATIONS, &backups).unwrap();
        assert_eq!(user_version(&conn).unwrap(), latest_version(MIGRATIONS));

        // Backup written before migrating from v3.
        let files = backup_files(&backups);
        assert_eq!(files.len(), 1, "expected one backup, got {files:?}");
        let name = files[0].file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with("store-v3-") && name.ends_with(".db"),
            "{name}"
        );

        // `items.triage` is gone.
        let has_triage: i64 = conn
            .query_row(
                "SELECT count(*) FROM pragma_table_info('items') WHERE name = 'triage'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(has_triage, 0);

        let project = Project {
            id: 1,
            name: "p".to_string(),
            created_at: "2026-11-23T00:00:00.000Z".to_string(),
        };
        let snap = load_snapshot(&conn, &project).unwrap();
        let eval = evaluate(
            &snap,
            &Registry::builtin(),
            "2026-11-28T12:00:00Z".parse().unwrap(),
        );
        // Plan items are Ready regardless of their old triage value.
        for id in ["T-1", "T-2"] {
            let view = eval.item(&ItemId::parse(id).unwrap()).unwrap();
            assert!(view.readiness.ready, "{id} ready");
            assert_eq!(view.placement, Placement::Column(Column::Ready), "{id}");
        }
        // Standalone items are Backlog (and still claimable/ready) regardless of old triage.
        for id in ["T-3", "T-4"] {
            let view = eval.item(&ItemId::parse(id).unwrap()).unwrap();
            assert!(view.readiness.ready, "{id} ready");
            assert_eq!(view.placement, Placement::Backlog, "{id}");
        }
    }

    #[test]
    fn v4_store_upgrades_to_v5_with_null_item_type() {
        use crate::model::{ItemId, Project};
        use crate::store::items::find_item;
        use crate::store::snapshot::load_snapshot;

        let (_dir, mut conn, backups) = setup();
        migrate(&mut conn, &MIGRATIONS[..4], &backups).unwrap();
        assert_eq!(user_version(&conn).unwrap(), 4);

        conn.execute_batch(
            "INSERT INTO projects (name, created_at) VALUES ('p', '2026-11-23T00:00:00.000Z');
             INSERT INTO items (project_id, id, kind, title, state, created_at, updated_at)
             VALUES (1, 'T-1', 'task', 'Existing item', 'open', '2026-11-23T00:00:00.000Z', '2026-11-23T00:00:00.000Z');",
        )
        .unwrap();

        migrate(&mut conn, MIGRATIONS, &backups).unwrap();
        assert_eq!(user_version(&conn).unwrap(), latest_version(MIGRATIONS));

        // Backup written before migrating from v4.
        let files = backup_files(&backups);
        assert_eq!(files.len(), 1, "expected one backup, got {files:?}");
        let name = files[0].file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with("store-v4-") && name.ends_with(".db"),
            "{name}"
        );

        let has_col: i64 = conn
            .query_row(
                "SELECT count(*) FROM pragma_table_info('items') WHERE name = 'item_type'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(has_col, 1);

        let item = find_item(&conn, 1, &ItemId::parse("T-1").unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(item.item_type, None);

        let project = Project {
            id: 1,
            name: "p".to_string(),
            created_at: "2026-11-23T00:00:00.000Z".to_string(),
        };
        let snap = load_snapshot(&conn, &project).unwrap();
        assert_eq!(
            snap.item(&ItemId::parse("T-1").unwrap()).unwrap().item_type,
            None
        );
    }
}
