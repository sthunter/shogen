//! `backup`: timestamped copies under backups/, pruned to backup_retention.

mod common;

use std::path::Path;

use common::World;
use rusqlite::{Connection, OpenFlags};

fn backup_names(w: &World) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(w.home.path().join("backups"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn backup_keeps_only_the_newest_copies_and_each_opens() {
    let w = World::new();
    std::fs::write(w.home.path().join("config.toml"), "backup_retention = 2\n").unwrap();
    w.shogen(&w.root())
        .args(["project", "create", "p"])
        .assert()
        .success();

    let mut written = Vec::new();
    for run in 1..=3 {
        let (code, value) = w.json(&w.root(), &["backup"]);
        assert_eq!(code, 0, "{value}");
        assert_eq!(value["retention"], 2);
        let removed = value["removed"].as_array().unwrap();
        if run < 3 {
            assert!(removed.is_empty(), "run {run} removed {removed:?}");
        } else {
            // The third run goes over retention and removes the oldest copy.
            assert_eq!(removed.len(), 1);
            assert_eq!(removed[0], written[0]);
        }
        written.push(value["path"].as_str().unwrap().to_string());
    }

    // Two copies remain, and they are the two newest. Check the names before
    // opening anything, since opening a WAL-mode copy can add sidecar files.
    let names = backup_names(&w);
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(!Path::new(&written[0]).exists(), "oldest copy was kept");

    for path in &written[1..] {
        assert!(Path::new(path).exists(), "{path} was pruned");
        assert!(
            names.contains(
                &Path::new(path)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            )
        );
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let check: String = conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(check, "ok");
        let version: u32 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 1);
        let projects: i64 = conn
            .query_row("SELECT count(*) FROM projects", [], |r| r.get(0))
            .unwrap();
        assert_eq!(projects, 1);
    }
}

#[test]
fn backup_writes_a_copy_named_like_the_migration_backups() {
    let w = World::new();
    let (code, value) = w.json(&w.root(), &["backup"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["retention"], 10);
    let name = Path::new(value["path"].as_str().unwrap())
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(
        name.starts_with("store-v1-") && name.ends_with(".db"),
        "{name}"
    );
    assert_eq!(value["removed"].as_array().unwrap().len(), 0);
}

/// Each bad `backup_retention` value must leave every other command alone and
/// make only `backup` refuse, with nothing written.
const BAD_RETENTION: [&str; 5] = ["0", "-1", "\"5\"", "2.5", "4294967296"];

#[test]
fn bad_retention_does_not_break_commands_that_do_not_back_up() {
    for value in BAD_RETENTION {
        let w = World::new();
        let root = w.root();
        std::fs::write(
            w.home.path().join("config.toml"),
            format!("backup_retention = {value}\n"),
        )
        .unwrap();

        // No project here: status still reports that and exits 0.
        let (code, out) = w.json(&root, &["status"]);
        assert_eq!(code, 0, "backup_retention = {value}: {out}");
        assert_eq!(out["project"], serde_json::Value::Null, "{value}");

        // Resolution through default_project loads the same config.toml.
        w.shogen(&root)
            .args(["project", "create", "p"])
            .assert()
            .success();
        std::fs::write(
            w.home.path().join("config.toml"),
            format!("backup_retention = {value}\ndefault_project = \"p\"\n"),
        )
        .unwrap();
        let (code, out) = w.json(&root, &["project", "show"]);
        assert_eq!(code, 0, "backup_retention = {value}: {out}");
        assert_eq!(out["name"], "p", "{value}");
        assert_eq!(out["resolved_via"]["kind"], "default_project", "{value}");

        // Only backup itself refuses, and it writes nothing.
        let (code, out) = w.json(&root, &["backup"]);
        assert_eq!(code, 5, "backup_retention = {value}: {out}");
        assert_eq!(out["error"]["code"], "config_invalid", "{value}");
        assert!(
            backup_names(&w).is_empty(),
            "backup_retention = {value}: a refused backup wrote a copy"
        );
    }
}

#[test]
fn bad_retention_is_a_config_error_for_backup() {
    for value in BAD_RETENTION {
        let w = World::new();
        std::fs::write(
            w.home.path().join("config.toml"),
            format!("backup_retention = {value}\n"),
        )
        .unwrap();
        let (code, out) = w.json(&w.root(), &["backup"]);
        assert_eq!(code, 5, "backup_retention = {value}: {out}");
        assert_eq!(out["error"]["code"], "config_invalid", "{value}");
        assert!(
            backup_names(&w).is_empty(),
            "backup_retention = {value}: a refused backup wrote a copy"
        );
    }
}
