//! CLI integration tests for `init` and `project …`, against real temp git repos.

use std::path::{Path, PathBuf};
use std::process::Command as Proc;

use assert_cmd::Command;
use tempfile::TempDir;

/// A scratch world: a Shogen home plus a directory to put repos in.
struct World {
    home: TempDir,
    work: TempDir,
}

impl World {
    fn new() -> World {
        World {
            home: TempDir::new().unwrap(),
            work: TempDir::new().unwrap(),
        }
    }

    /// Canonical work dir (macOS temp dirs sit behind a symlink).
    fn root(&self) -> PathBuf {
        self.work.path().canonicalize().unwrap()
    }

    fn shogen(&self, cwd: &Path) -> Command {
        let mut cmd = Command::cargo_bin("shogen").unwrap();
        cmd.env("SHOGEN_HOME", self.home.path())
            .env_remove("SHOGEN_PROJECT")
            .env_remove("SHOGEN_SESSION")
            .current_dir(cwd);
        cmd
    }

    /// Run with `--json`, returning (exit code, stdout parsed, with the
    /// work dir replaced by `[work]` so snapshots don't depend on temp paths).
    fn json(&self, cwd: &Path, args: &[&str]) -> (i32, serde_json::Value) {
        let out = self.shogen(cwd).arg("--json").args(args).output().unwrap();
        let text = String::from_utf8(out.stdout)
            .unwrap()
            .replace(self.root().to_str().unwrap(), "[work]");
        let value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("not JSON: {text}"));
        (out.status.code().unwrap(), value)
    }

    fn text(&self, cwd: &Path, args: &[&str]) -> String {
        let out = self.shogen(cwd).args(args).output().unwrap();
        String::from_utf8(out.stdout)
            .unwrap()
            .replace(self.root().to_str().unwrap(), "[work]")
    }

    /// Row counts: (projects, repos, dirs, events).
    fn counts(&self) -> (i64, i64, i64, i64) {
        let conn = rusqlite::Connection::open(self.home.path().join("store.db")).unwrap();
        let n = |table: &str| -> i64 {
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap()
        };
        (n("projects"), n("repos"), n("dirs"), n("events"))
    }
}

fn git(cwd: &Path, args: &[&str]) {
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
fn make_repo(parent: &Path, name: &str) -> PathBuf {
    let dir = parent.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q"]);
    git(&dir, &["commit", "-q", "--allow-empty", "-m", "first"]);
    dir
}

#[test]
fn init_in_repo_creates_project_and_attaches_repo() {
    let w = World::new();
    let repo = make_repo(&w.root(), "My Game");

    let (code, value) = w.json(&repo, &["init"]);
    assert_eq!(code, 0);
    insta::assert_json_snapshot!(value);

    let text = w.text(&repo, &["init"]);
    assert_eq!(
        text,
        "already registered: project my-game\nalready registered: repo [work]/My Game (label My Game)\n"
    );
    let shown = w.text(&repo, &["project", "show"]);
    assert!(shown.contains("repo My Game: [work]/My Game"), "{shown}");
    assert!(
        shown.contains("resolved via registered path [work]/My Game"),
        "{shown}"
    );
    assert_eq!(w.counts(), (1, 1, 0, 2));
}

#[test]
fn init_twice_is_idempotent() {
    let w = World::new();
    let repo = make_repo(&w.root(), "game");

    w.shogen(&repo).arg("init").assert().success();
    let before = w.counts();
    assert_eq!(before, (1, 1, 0, 2));

    let text = w.text(&repo, &["init"]);
    assert!(text.contains("already registered: project game"), "{text}");
    assert!(text.contains("already registered: repo"), "{text}");
    assert_eq!(w.counts(), before, "second init wrote rows");

    let (_, value) = w.json(&repo, &["init"]);
    insta::assert_json_snapshot!(value);
}

#[test]
fn init_outside_a_repo_needs_a_name() {
    let w = World::new();
    let dir = w.root();

    let (code, value) = w.json(&dir, &["init"]);
    assert_eq!(code, 2);
    assert_eq!(value["error"]["code"], "usage");

    let (code, value) = w.json(&dir, &["init", "notes"]);
    assert_eq!(code, 0);
    assert_eq!(value["changes"].as_array().unwrap().len(), 1);
    assert_eq!(w.counts(), (1, 0, 0, 1));

    let (code, value) = w.json(&dir, &["init", "Bad Name"]);
    assert_eq!(code, 5);
    assert_eq!(value["error"]["code"], "invalid_name");
}

#[test]
fn worktree_resolves_to_main_repo_project() {
    let w = World::new();
    let repo = make_repo(&w.root(), "game");
    w.shogen(&repo).arg("init").assert().success();

    let worktree = w.root().join("game-wt");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "wt",
            worktree.to_str().unwrap(),
        ],
    );

    // From inside the worktree, and from a subdirectory of it.
    std::fs::create_dir(worktree.join("sub")).unwrap();
    for cwd in [worktree.clone(), worktree.join("sub")] {
        let (code, value) = w.json(&cwd, &["project", "show"]);
        assert_eq!(code, 0, "{value}");
        assert_eq!(value["name"], "game");
        assert_eq!(value["resolved_via"]["kind"], "path");
        assert_eq!(value["resolved_via"]["path"], "[work]/game");
    }

    // add-repo from the worktree is the same repo, so it's already registered.
    let (_, value) = w.json(&worktree, &["project", "add-repo"]);
    assert_eq!(value["changes"][0]["created"], false);
}

#[test]
fn add_repo_owned_by_other_project_fails() {
    let w = World::new();
    let repo = make_repo(&w.root(), "game");
    w.shogen(&repo).arg("init").assert().success();
    w.shogen(&w.root())
        .args(["project", "create", "other"])
        .assert()
        .success();
    let before = w.counts();

    let (code, value) = w.json(&repo, &["project", "add-repo", "--project", "other"]);
    assert_eq!(code, 5);
    assert_eq!(value["error"]["code"], "repo_owned");
    assert_eq!(value["error"]["details"]["owner"], "game");
    assert!(value["error"]["message"].as_str().unwrap().contains("game"));
    insta::assert_json_snapshot!(value);
    assert_eq!(w.counts(), before);

    // init with another name hits the same rule and rolls back the new project.
    let (code, value) = w.json(&repo, &["init", "third"]);
    assert_eq!(code, 5);
    assert_eq!(value["error"]["code"], "repo_owned");
    assert_eq!(w.counts(), before, "failed init left rows behind");
}

#[test]
fn add_repo_label_defaults_and_can_be_set() {
    let w = World::new();
    let a = make_repo(&w.root(), "alpha");
    let b = make_repo(&w.root(), "beta");
    let c = make_repo(&w.root(), "gamma");
    w.shogen(&a).arg("init").assert().success();

    // beta gets the default label; gamma gets an explicit one.
    let (_, v) = w.json(&a, &["project", "add-repo", b.to_str().unwrap()]);
    assert_eq!(v["changes"][0]["label"], "beta");
    let (_, v) = w.json(
        &a,
        &["project", "add-repo", c.to_str().unwrap(), "--as", "g"],
    );
    assert_eq!(v["changes"][0]["label"], "g");

    // A label already used in the project is refused.
    let d = make_repo(&w.root(), "delta");
    let (code, v) = w.json(
        &a,
        &["project", "add-repo", d.to_str().unwrap(), "--as", "g"],
    );
    assert_eq!(code, 5);
    assert_eq!(v["error"]["code"], "label_taken");

    // A path that isn't a repo.
    let plain = w.root().join("plain");
    std::fs::create_dir(&plain).unwrap();
    let (code, v) = w.json(&a, &["project", "add-repo", plain.to_str().unwrap()]);
    assert_eq!(code, 5);
    assert_eq!(v["error"]["code"], "not_a_repo");
}

#[test]
fn add_dir_is_idempotent_and_resolves_subdirectories() {
    let w = World::new();
    let dir = w.root().join("notes");
    std::fs::create_dir_all(dir.join("deep")).unwrap();
    w.shogen(&w.root())
        .args(["init", "notes"])
        .assert()
        .success();

    let (code, v) = w.json(
        &w.root(),
        &[
            "project",
            "add-dir",
            dir.to_str().unwrap(),
            "--project",
            "notes",
        ],
    );
    assert_eq!(code, 0);
    assert_eq!(v["changes"][0]["created"], true);
    let before = w.counts();

    let text = w.text(
        &w.root(),
        &[
            "project",
            "add-dir",
            dir.to_str().unwrap(),
            "--project",
            "notes",
        ],
    );
    assert!(text.contains("already registered: dir"), "{text}");
    assert_eq!(w.counts(), before);

    let (_, v) = w.json(&dir.join("deep"), &["project", "show"]);
    assert_eq!(v["name"], "notes");
    assert_eq!(v["resolved_via"]["kind"], "path");

    // Owned by another project.
    w.shogen(&w.root())
        .args(["project", "create", "other"])
        .assert()
        .success();
    let (code, v) = w.json(
        &w.root(),
        &[
            "project",
            "add-dir",
            dir.to_str().unwrap(),
            "--project",
            "other",
        ],
    );
    assert_eq!(code, 5);
    assert_eq!(v["error"]["code"], "dir_owned");

    // A path that doesn't exist.
    let (code, v) = w.json(
        &w.root(),
        &[
            "project",
            "add-dir",
            "/definitely/not/here",
            "--project",
            "notes",
        ],
    );
    assert_eq!(code, 5);
    assert_eq!(v["error"]["code"], "bad_path");
}

#[test]
fn project_create_list_and_show() {
    let w = World::new();
    let root = w.root();

    assert_eq!(w.text(&root, &["project", "list"]).trim(), "no projects");

    w.shogen(&root)
        .args(["project", "create", "zeta"])
        .assert()
        .success();
    let text = w.text(&root, &["project", "create", "zeta"]);
    assert!(text.contains("already registered: project zeta"), "{text}");
    assert_eq!(w.counts(), (1, 0, 0, 1));

    let repo = make_repo(&root, "alpha");
    w.shogen(&repo).arg("init").assert().success();

    let (_, list) = w.json(&root, &["project", "list"]);
    insta::assert_json_snapshot!(list);
    assert_eq!(
        w.text(&root, &["project", "list"]),
        "alpha  (1 repos, 0 dirs)\nzeta  (0 repos, 0 dirs)\n"
    );

    let (_, mut show) = w.json(&root, &["project", "show", "alpha"]);
    assert!(show["resolved_via"].is_null());
    show["created_at"] = "[time]".into();
    insta::assert_json_snapshot!(show);

    let (code, v) = w.json(&root, &["project", "show", "nope"]);
    assert_eq!(code, 3);
    assert_eq!(v["error"]["code"], "project_not_found");
}

#[test]
fn no_project_when_nothing_resolves() {
    let w = World::new();
    let (code, v) = w.json(&w.root(), &["project", "show"]);
    assert_eq!(code, 3);
    assert_eq!(v["error"]["code"], "no_project");
}

#[test]
fn env_and_config_default_resolve() {
    let w = World::new();
    let root = w.root();
    w.shogen(&root)
        .args(["project", "create", "viaenv"])
        .assert()
        .success();
    w.shogen(&root)
        .args(["project", "create", "viacfg"])
        .assert()
        .success();

    let out = w
        .shogen(&root)
        .env("SHOGEN_PROJECT", "viaenv")
        .args(["--json", "project", "show"])
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["name"], "viaenv");
    assert_eq!(v["resolved_via"]["kind"], "env");

    std::fs::write(
        w.home.path().join("config.toml"),
        "default_project = \"viacfg\"\n",
    )
    .unwrap();
    let (code, v) = w.json(&root, &["project", "show"]);
    assert_eq!(code, 0);
    assert_eq!(v["name"], "viacfg");
    assert_eq!(v["resolved_via"]["kind"], "default_project");
}
