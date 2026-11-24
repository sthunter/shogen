//! Helpers shared by the CLI integration tests.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command as Proc;

use assert_cmd::Command;
use tempfile::TempDir;

/// A scratch world: a Shogen home plus a directory to put repos in.
pub struct World {
    pub home: TempDir,
    pub work: TempDir,
}

impl World {
    pub fn new() -> World {
        World {
            home: TempDir::new().unwrap(),
            work: TempDir::new().unwrap(),
        }
    }

    /// Canonical work dir (macOS temp dirs sit behind a symlink).
    pub fn root(&self) -> PathBuf {
        self.work.path().canonicalize().unwrap()
    }

    pub fn shogen(&self, cwd: &Path) -> Command {
        let mut cmd = Command::cargo_bin("shogen").unwrap();
        cmd.env("SHOGEN_HOME", self.home.path())
            .env_remove("SHOGEN_PROJECT")
            .env_remove("SHOGEN_SESSION")
            .current_dir(cwd);
        cmd
    }

    /// Run with `--json`, returning (exit code, stdout parsed, with the
    /// work dir replaced by `[work]` so snapshots don't depend on temp paths).
    pub fn json(&self, cwd: &Path, args: &[&str]) -> (i32, serde_json::Value) {
        let out = self.shogen(cwd).arg("--json").args(args).output().unwrap();
        let text = String::from_utf8(out.stdout)
            .unwrap()
            .replace(self.root().to_str().unwrap(), "[work]");
        let value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("not JSON: {text}"));
        (out.status.code().unwrap(), value)
    }

    pub fn text(&self, cwd: &Path, args: &[&str]) -> String {
        let out = self.shogen(cwd).args(args).output().unwrap();
        String::from_utf8(out.stdout)
            .unwrap()
            .replace(self.root().to_str().unwrap(), "[work]")
    }

    /// Row counts: (projects, repos, dirs, events).
    pub fn counts(&self) -> (i64, i64, i64, i64) {
        let conn = rusqlite::Connection::open(self.home.path().join("store.db")).unwrap();
        let n = |table: &str| -> i64 {
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap()
        };
        (n("projects"), n("repos"), n("dirs"), n("events"))
    }
}

pub fn git(cwd: &Path, args: &[&str]) {
    let status = Proc::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} failed");
}

/// A real repo with one commit (worktrees need a commit).
pub fn make_repo(parent: &Path, name: &str) -> PathBuf {
    let dir = parent.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q"]);
    git(&dir, &["commit", "-q", "--allow-empty", "-m", "first"]);
    dir
}

impl World {
    /// Run SQL against the store directly (tests set state that no command can yet).
    pub fn sql(&self, sql: &str) {
        let conn = rusqlite::Connection::open(self.home.path().join("store.db")).unwrap();
        conn.execute_batch(sql).unwrap();
    }

    /// One integer from a query, e.g. a count.
    pub fn scalar(&self, sql: &str) -> i64 {
        let conn = rusqlite::Connection::open(self.home.path().join("store.db")).unwrap();
        conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    /// Event kinds, oldest first, for one subject.
    pub fn event_kinds(&self, project: &str, subject: &str) -> Vec<String> {
        let conn = rusqlite::Connection::open(self.home.path().join("store.db")).unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT e.kind FROM events e JOIN projects p ON p.id = e.project_id
                 WHERE p.name = ?1 AND e.subject_id = ?2 ORDER BY e.id",
            )
            .unwrap();
        stmt.query_map([project, subject], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    }
}
