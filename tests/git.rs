//! Read-only git for items (T-11): HEAD at claim and done, the dirty-tree
//! refusal, and the `commit` and `merged` checks, against real temp repos.

mod common;

use std::path::{Path, PathBuf};

use common::{World, git, make_repo};
use serde_json::Value;
use shogen::model::HANDOFF_HEADINGS;

fn handoff() -> String {
    HANDOFF_HEADINGS
        .iter()
        .map(|h| format!("## {h}\n- done"))
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// A repo on branch `main` with a project `alpha` attached and one ready
/// task, T-1, whose checks are `checks` (JSON).
struct Fixture {
    w: World,
    repo: PathBuf,
}

impl Fixture {
    fn new(checks: &str) -> Fixture {
        let w = World::new();
        let repo = make_repo(&w.root(), "repo");
        git(&repo, &["branch", "-M", "main"]);
        w.shogen(&repo).args(["init", "alpha"]).assert().success();
        let f = Fixture { w, repo };
        f.ok(&["backlog", "add", "Work"]);
        f.w.sql(&format!(
            "UPDATE items SET checks = '{checks}' WHERE id = 'T-1'"
        ));
        f
    }

    fn run(&self, cwd: &Path, args: &[&str]) -> (i32, Value) {
        let (code, value) = self.w.json(cwd, args);
        (code, value)
    }

    fn ok(&self, args: &[&str]) -> Value {
        let (code, value) = self.run(&self.repo, args);
        assert_eq!(code, 0, "{args:?}: {value}");
        value
    }

    fn done(&self, extra: &[&str]) -> (i32, Value) {
        let mut cmd = self.w.shogen(&self.repo);
        cmd.args(["--json", "done", "T-1", "--handoff", "-"])
            .args(extra)
            .write_stdin(handoff());
        let out = cmd.output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        (
            out.status.code().unwrap(),
            serde_json::from_str(&text).unwrap_or_else(|_| panic!("not JSON: {text}")),
        )
    }

    fn commit(&self, file: &str) {
        std::fs::write(self.repo.join(file), file).unwrap();
        git(&self.repo, &["add", file]);
        git(&self.repo, &["commit", "-q", "-m", file]);
    }

    fn head(&self) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&self.repo)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    /// The outcome and text of one check on T-1, from `show`.
    fn check(&self, name: &str) -> (String, String) {
        let shown = self.ok(&["show", "T-1"]);
        let item = shown["sections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["key"] == "item")
            .unwrap();
        let c = item["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .unwrap_or_else(|| panic!("no check {name} in {item}"));
        (
            c["outcome"].as_str().unwrap().to_string(),
            c["text"].as_str().unwrap().to_string(),
        )
    }

    fn git_heads(&self) -> Vec<Value> {
        let conn = rusqlite::Connection::open(self.w.home.path().join("store.db")).unwrap();
        let mut stmt = conn
            .prepare("SELECT payload FROM events WHERE kind = 'git_head' ORDER BY id")
            .unwrap();
        stmt.query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|p| serde_json::from_str(&p.unwrap()).unwrap())
            .collect()
    }
}

#[test]
fn new_items_in_a_repo_project_default_to_the_commit_check() {
    let w = World::new();
    let repo = make_repo(&w.root(), "repo");
    w.shogen(&repo).args(["init", "alpha"]).assert().success();
    w.shogen(&repo)
        .args(["backlog", "add", "Work"])
        .assert()
        .success();
    let stored: String = rusqlite::Connection::open(w.home.path().join("store.db"))
        .unwrap()
        .query_row("SELECT checks FROM items WHERE id = 'T-1'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(stored, r#"["commit"]"#);
}

#[test]
fn a_clean_done_with_a_commit_records_both_heads_and_passes() {
    let f = Fixture::new(r#"["commit"]"#);
    let before = f.head();
    let claimed = f.ok(&["claim", "T-1"]);
    assert_eq!(claimed["head"], before.as_str());

    f.commit("a.txt");
    let after = f.head();
    let done = f.ok_done(&[]);
    assert_eq!(done["head"], after.as_str());
    assert_eq!(done["accepted"], true);

    let heads = f.git_heads();
    assert_eq!(heads.len(), 2);
    assert_eq!(heads[0]["phase"], "claim");
    assert_eq!(heads[0]["head"], before.as_str());
    assert_eq!(heads[0]["repo"], "repo");
    assert_eq!(heads[1]["phase"], "done");
    assert_eq!(heads[1]["head"], after.as_str());
    assert_eq!(heads[1]["clean"], true);
    let (outcome, text) = f.check("commit");
    assert_eq!(outcome, "passed", "{text}");
}

impl Fixture {
    fn ok_done(&self, extra: &[&str]) -> Value {
        let (code, value) = self.done(extra);
        assert_eq!(code, 0, "{value}");
        value
    }
}

#[test]
fn a_done_with_no_commit_since_claim_fails_the_commit_check() {
    let f = Fixture::new(r#"["commit"]"#);
    f.ok(&["claim", "T-1"]);
    let done = f.ok_done(&[]);
    assert_eq!(done["accepted"], false);
    let (outcome, text) = f.check("commit");
    assert_eq!(outcome, "failed");
    assert!(text.contains("no commit since claim"), "{text}");
}

#[test]
fn a_dirty_worktree_refuses_done_until_allow_dirty_with_a_reason() {
    let f = Fixture::new(r#"["commit"]"#);
    f.ok(&["claim", "T-1"]);
    f.commit("a.txt");
    std::fs::write(f.repo.join("scratch.txt"), "wip").unwrap();

    let (code, err) = f.done(&[]);
    assert_eq!(code, 4, "{err}");
    assert_eq!(err["error"]["code"], "dirty_worktree");
    assert!(
        err["error"]["details"]["paths"][0]
            .as_str()
            .unwrap()
            .contains("scratch.txt")
    );
    assert_eq!(
        f.w.scalar("SELECT COUNT(*) FROM events WHERE kind = 'done'"),
        0
    );
    assert_eq!(f.git_heads().len(), 1, "the refusal wrote nothing");

    // --allow-dirty needs --reason, and --reason needs --allow-dirty.
    assert_eq!(f.done(&["--allow-dirty"]).0, 2);
    assert_eq!(f.done(&["--reason", "because"]).0, 2);

    let done = f.ok_done(&[
        "--allow-dirty",
        "--reason",
        "scratch file is ignored on purpose",
    ]);
    assert_eq!(done["accepted"], true);
    let heads = f.git_heads();
    assert_eq!(heads[1]["clean"], false);
    assert_eq!(
        heads[1]["allow_dirty_reason"],
        "scratch file is ignored on purpose"
    );
    let (outcome, text) = f.check("commit");
    assert_eq!(outcome, "passed");
    assert!(
        text.contains("scratch file is ignored on purpose"),
        "{text}"
    );
}

#[test]
fn release_and_reclaim_keeps_the_base_and_still_passes_commit() {
    let f = Fixture::new(r#"["commit"]"#);
    let base = f.head();
    f.ok(&["claim", "T-1"]);
    f.commit("one.txt");
    let session1_end = f.head();
    let (code, _) = {
        let mut cmd = f.w.shogen(&f.repo);
        cmd.args(["--json", "release", "T-1", "--handoff", "-"])
            .write_stdin(handoff());
        let out = cmd.output().unwrap();
        (out.status.code().unwrap(), ())
    };
    assert_eq!(code, 0);

    // Session 2 commits nothing more.
    let reclaimed = f.ok(&["claim", "T-1"]);
    assert_eq!(reclaimed["head"], session1_end.as_str());
    let done = f.ok_done(&[]);
    assert_eq!(done["accepted"], true, "{done}");

    let heads = f.git_heads();
    assert_eq!(heads.len(), 3);
    assert_eq!(heads[0]["head"], base.as_str(), "base is the first claim");
    assert_eq!(heads[1]["head"], session1_end.as_str());
    assert_eq!(heads[2]["head"], session1_end.as_str());

    // The slice shows the full range and the latest session's.
    let shown = f.w.text(&f.repo, &["show", "T-1"]);
    assert!(
        shown.contains(&format!("Item range: `git diff {base}..{session1_end}`")),
        "{shown}"
    );
    assert!(
        shown.contains(&format!(
            "Latest session: `git diff {session1_end}..{session1_end}`"
        )),
        "{shown}"
    );
}

#[test]
fn merged_is_pending_on_its_branch_and_passes_once_merged() {
    let f = Fixture::new(r#"["merged"]"#);
    git(&f.repo, &["checkout", "-q", "-b", "task/T-1-work"]);
    f.ok(&["claim", "T-1"]);
    f.commit("a.txt");
    let done = f.ok_done(&[]);
    assert_eq!(done["accepted"], false);
    let (outcome, text) = f.check("merged");
    assert_eq!(outcome, "pending");
    assert!(text.contains("not in main yet"), "{text}");

    git(&f.repo, &["checkout", "-q", "main"]);
    git(
        &f.repo,
        &["merge", "-q", "--no-ff", "-m", "merge T-1", "task/T-1-work"],
    );
    let (outcome, text) = f.check("merged");
    assert_eq!(outcome, "passed", "{text}");
    let status = f.ok(&["status"]);
    assert_eq!(status["columns"]["accepted"], 1, "{status}");
}

#[test]
fn merged_follows_the_plans_merge_target() {
    let f = Fixture::new(r#"["merged"]"#);
    git(&f.repo, &["branch", "hub"]);
    f.w.sql(
        "INSERT INTO plans (project_id, id, title, merge_target, created_at, updated_at)
         VALUES (1, 'PLAN-1', 'P', 'hub', 't', 't');
         INSERT INTO edges (project_id, from_id, to_id, type, attrs, created_at)
         VALUES (1, 'T-1', 'PLAN-1', 'plan', '{\"ord\":1}', 't');",
    );
    git(&f.repo, &["checkout", "-q", "-b", "task/T-1-work"]);
    f.ok(&["claim", "T-1"]);
    f.commit("a.txt");
    f.ok_done(&[]);
    git(&f.repo, &["checkout", "-q", "main"]);
    git(&f.repo, &["merge", "-q", "task/T-1-work"]);
    // On main, but the plan's target is `hub`, which hasn't moved.
    let (outcome, text) = f.check("merged");
    assert_eq!(outcome, "pending");
    assert!(text.contains("not in hub yet"), "{text}");
    git(&f.repo, &["branch", "-f", "hub", "main"]);
    assert_eq!(f.check("merged").0, "passed");
}

#[test]
fn a_project_with_no_repo_makes_no_git_calls() {
    let w = World::new();
    let bin = w.root().join("fakebin");
    std::fs::create_dir_all(&bin).unwrap();
    let log = w.root().join("git-calls.log");
    let script = bin.join("git");
    std::fs::write(
        &script,
        format!("#!/bin/sh\necho \"$@\" >> {}\nexit 1\n", log.display()),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let run = |args: &[&str], stdin: Option<String>| {
        let mut cmd = w.shogen(&w.root());
        cmd.env("PATH", &path)
            .args(["--project", "alpha"])
            .args(args);
        if let Some(text) = stdin {
            cmd.write_stdin(text);
        }
        let out = cmd.output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{args:?}: {out:?}");
    };
    w.shogen(&w.root())
        .env("PATH", &path)
        .args(["project", "create", "alpha"])
        .assert()
        .success();
    run(&["backlog", "add", "Work"], None);
    run(&["claim", "T-1"], None);
    run(&["done", "T-1", "--handoff", "-"], Some(handoff()));
    run(&["show", "T-1"], None);
    run(&["status"], None);

    assert!(
        !log.exists(),
        "git was called: {:?}",
        std::fs::read_to_string(&log)
    );
    assert_eq!(
        w.scalar("SELECT COUNT(*) FROM events WHERE kind = 'git_head'"),
        0
    );
    let checks: String = rusqlite::Connection::open(w.home.path().join("store.db"))
        .unwrap()
        .query_row("SELECT checks FROM items WHERE id = 'T-1'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(checks, "[]");
}

#[test]
fn an_operator_item_can_be_done_with_a_dirty_tree() {
    let f = Fixture::new(r#"["commit"]"#);
    f.ok(&["backlog", "add", "Review", "--kind", "operator"]);
    f.ok(&["claim", "OP-1"]);
    std::fs::write(f.repo.join("wip.txt"), "wip").unwrap();
    let mut cmd = f.w.shogen(&f.repo);
    cmd.args(["--json", "done", "OP-1", "--handoff", "-"])
        .write_stdin(handoff());
    let out = cmd.output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

#[test]
fn a_missing_repo_path_records_nothing_instead_of_failing() {
    let f = Fixture::new(r#"["commit"]"#);
    let moved = f.w.root().join("moved");
    std::fs::rename(&f.repo, &moved).unwrap();
    let outside = f.w.root();
    let (code, value) = f.run(&outside, &["--project", "alpha", "claim", "T-1"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(f.git_heads().len(), 0);
}

#[test]
fn a_claim_before_the_first_commit_still_passes_commit_after_one() {
    let w = World::new();
    let repo = w.root().join("fresh");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    w.shogen(&repo).args(["init", "alpha"]).assert().success();
    let f = Fixture { w, repo };
    f.ok(&["backlog", "add", "Work"]);
    f.w.sql(r#"UPDATE items SET checks = '["commit"]' WHERE id = 'T-1'"#);
    f.ok(&["claim", "T-1"]);
    f.commit("first.txt");
    let done = f.ok_done(&[]);
    assert_eq!(done["accepted"], true, "{done}");
    assert_eq!(f.check("commit").0, "passed");
}

/// T-2 depends on T-1, both `merged`-checked; T-1 is claimed on a task
/// branch, committed and done there.
fn merged_upstream() -> Fixture {
    let f = Fixture::new(r#"["merged"]"#);
    f.ok(&["backlog", "add", "Second"]);
    f.w.sql(
        r#"UPDATE items SET checks = '["merged"]' WHERE id = 'T-2';
           INSERT INTO edges (project_id, from_id, to_id, type, attrs, created_at)
           VALUES (1, 'T-2', 'T-1', 'depends', '{}', 't');"#,
    );
    git(&f.repo, &["checkout", "-q", "-b", "task/T-1-work"]);
    f.ok(&["claim", "T-1"]);
    f.commit("a.txt");
    f.ok_done(&[]);
    f
}

#[test]
fn claim_of_a_dependent_waits_for_the_merge_then_works() {
    let f = merged_upstream();
    // Done but only on its branch: the upstream isn't accepted yet.
    let (code, v) = f.run(&f.repo, &["claim", "T-2"]);
    assert_eq!(code, 4, "{v}");
    assert_eq!(v["error"]["code"], "not_ready");

    git(&f.repo, &["checkout", "-q", "main"]);
    git(&f.repo, &["merge", "-q", "task/T-1-work"]);
    // `prompt` says the upstream is accepted, and so does `claim`, which
    // takes git's answer before its write lock.
    let prompt = f.w.text(&f.repo, &["prompt", "T-2"]);
    assert!(prompt.contains("T-1"), "{prompt}");
    let claimed = f.ok(&["claim", "T-2"]);
    assert_eq!(claimed["id"], "T-2", "{claimed}");
}

#[test]
fn approve_accepts_a_plan_whose_items_are_merged() {
    let f = merged_upstream();
    f.w.sql(
        "UPDATE items SET state = 'cancelled' WHERE id = 'T-2';
         INSERT INTO plans (project_id, id, title, created_at, updated_at)
         VALUES (1, 'PLAN-1', 'P', 't', 't');
         INSERT INTO edges (project_id, from_id, to_id, type, attrs, created_at)
         VALUES (1, 'T-1', 'PLAN-1', 'plan', '{\"ord\":1}', 't'),
                (1, 'T-2', 'PLAN-1', 'plan', '{\"ord\":2}', 't');",
    );
    git(&f.repo, &["checkout", "-q", "main"]);
    // Done but not merged: refused, listing T-1.
    let (code, v) = f.run(&f.repo, &["approve", "PLAN-1"]);
    assert_eq!(code, 4, "{v}");
    assert_eq!(v["error"]["code"], "plan_not_finished");
    git(&f.repo, &["merge", "-q", "task/T-1-work"]);
    let (code, v) = f.run(&f.repo, &["approve", "PLAN-1"]);
    assert_eq!(code, 0, "{v}");
}

#[test]
fn done_reports_accepted_when_its_head_is_already_merged() {
    let f = Fixture::new(r#"["merged"]"#);
    git(&f.repo, &["checkout", "-q", "-b", "task/T-1-work"]);
    f.ok(&["claim", "T-1"]);
    f.commit("a.txt");
    // Landed first, then done from the target branch (the `/land` order).
    git(&f.repo, &["checkout", "-q", "main"]);
    git(&f.repo, &["merge", "-q", "task/T-1-work"]);
    let done = f.ok_done(&[]);
    assert_eq!(done["accepted"], true, "{done}");
    assert_eq!(f.check("merged").0, "passed");
}

#[test]
fn backlog_add_checks_override_and_validation() {
    let w = World::new();
    let repo = make_repo(&w.root(), "repo");
    git(&repo, &["branch", "-M", "main"]);
    w.shogen(&repo).args(["init", "alpha"]).assert().success();

    // Omitting --checks keeps the repo project default (`[commit]`).
    let (code, v) = w.json(&repo, &["backlog", "add", "Default task"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["item"]["checks"], serde_json::json!(["commit"]));

    // `--checks none` and `--checks ""` both clear checks to `[]`.
    for args in [
        vec!["backlog", "add", "Spike none", "--checks", "none"],
        vec!["backlog", "add", "Spike empty", "--checks", ""],
    ] {
        let (code, v) = w.json(&repo, &args);
        assert_eq!(code, 0, "{args:?}: {v}");
        assert_eq!(v["item"]["checks"], serde_json::json!([]), "{args:?}");
    }

    // Comma-separated and repeated item-scoped checks deduplicate in order.
    let (code, v) = w.json(
        &repo,
        &["backlog", "add", "Both comma", "--checks", "commit,merged"],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["item"]["checks"], serde_json::json!(["commit", "merged"]));

    let (code, v) = w.json(
        &repo,
        &[
            "backlog",
            "add",
            "Repeated dedup",
            "--checks",
            "merged",
            "--checks",
            "commit,merged",
        ],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["item"]["checks"], serde_json::json!(["merged", "commit"]));

    // Unknown, plan-only, verify, and `none` combined with other names fail with exit 5.
    for args in [
        vec!["backlog", "add", "Bad unknown", "--checks", "bogus"],
        vec!["backlog", "add", "Bad plan-only", "--checks", "operator"],
        vec!["backlog", "add", "Bad verify", "--checks", "verify"],
        vec!["backlog", "add", "Bad combo", "--checks", "none,commit"],
        vec![
            "backlog",
            "add",
            "Bad combo repeat",
            "--checks",
            "commit",
            "--checks",
            "none",
        ],
    ] {
        let (code, v) = w.json(&repo, &args);
        assert_eq!(code, 5, "{args:?}: {v}");
        assert_eq!(v["error"]["code"], "invalid_value", "{args:?}: {v}");
        assert_eq!(v["error"]["details"]["field"], "checks", "{args:?}: {v}");
    }
}

#[test]
fn backlog_add_checks_none_accepts_without_commit_and_unblocks_dependent() {
    let w = World::new();
    let repo = make_repo(&w.root(), "repo");
    git(&repo, &["branch", "-M", "main"]);
    w.shogen(&repo).args(["init", "alpha"]).assert().success();

    let (code, spike) = w.json(
        &repo,
        &[
            "backlog",
            "add",
            "Research spike",
            "--type",
            "spike",
            "--checks",
            "none",
        ],
    );
    assert_eq!(code, 0, "{spike}");
    assert_eq!(spike["item"]["id"], "T-1");
    assert_eq!(spike["item"]["checks"], serde_json::json!([]));

    let (code, dep) = w.json(
        &repo,
        &["backlog", "add", "Follow-up work", "--depends", "T-1"],
    );
    assert_eq!(code, 0, "{dep}");
    assert_eq!(dep["item"]["id"], "T-2");
    assert_eq!(dep["item"]["checks"], serde_json::json!(["commit"]));

    // Dependent cannot be claimed while T-1 is still open.
    let (code, v) = w.json(&repo, &["claim", "T-2"]);
    assert_eq!(code, 4, "{v}");
    assert_eq!(v["error"]["code"], "not_ready");

    // Claim and finish T-1 with no git commit at all.
    let (code, v) = w.json(&repo, &["claim", "T-1"]);
    assert_eq!(code, 0, "{v}");
    let out = w
        .shogen(&repo)
        .args(["--json", "done", "T-1", "--handoff", "-"])
        .write_stdin(handoff())
        .output()
        .unwrap();
    let done: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(0), "{done}");
    assert_eq!(done["accepted"], true, "{done}");

    // T-2 is now unblocked and can be claimed immediately.
    let (code, claimed) = w.json(&repo, &["claim", "T-2"]);
    assert_eq!(code, 0, "{claimed}");
    assert_eq!(claimed["id"], "T-2");
}
