//! `shogen verify` and the `verify` check (T-25), against real temp repos.
//! The declared commands are plain programs (`true`, `false`, `printf`,
//! `sleep`, `seq`, `test`), run without a shell.

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{World, git, make_repo};
use serde_json::Value;
use shogen::model::HANDOFF_HEADINGS;

/// A repo on `main` with project `alpha`, and an active plan whose T-1
/// declares `verify` (YAML list items, as written) and whose T-2 declares
/// none. The plan file lives outside the repo, so the tree stays clean.
struct Fixture {
    w: World,
    repo: PathBuf,
}

impl Fixture {
    fn new(verify: &[&str]) -> Fixture {
        let w = World::new();
        let repo = make_repo(&w.root(), "repo");
        git(&repo, &["branch", "-M", "main"]);
        w.shogen(&repo).args(["init", "alpha"]).assert().success();
        let f = Fixture { w, repo };
        let path = f.w.root().join("plan.md");
        std::fs::write(&path, plan(verify)).unwrap();
        f.ok(&["plan", "import", path.to_str().unwrap(), "--apply"]);
        f
    }

    fn run(&self, args: &[&str]) -> (i32, Value) {
        self.w.json(&self.repo, args)
    }

    fn ok(&self, args: &[&str]) -> Value {
        let (code, value) = self.run(args);
        assert_eq!(code, 0, "{args:?}: {value}");
        value
    }

    /// `verify T-1`, with a timeout in seconds when given.
    fn verify(&self, timeout: Option<u64>) -> (i32, Value) {
        let mut cmd = self.w.shogen(&self.repo);
        cmd.args(["--json", "verify", "T-1", "--as", "agent-1"]);
        if let Some(secs) = timeout {
            cmd.env("SHOGEN_VERIFY_TIMEOUT_SECS", secs.to_string());
        }
        let out = cmd.output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        (
            out.status.code().unwrap(),
            serde_json::from_str(&text).unwrap_or_else(|_| panic!("not JSON: {text}")),
        )
    }

    /// The runs of a verify result, whether it passed or failed.
    fn runs(result: &Value) -> Vec<Value> {
        let runs = if result["error"].is_object() {
            &result["error"]["details"]["runs"]
        } else {
            &result["runs"]
        };
        runs.as_array().unwrap().clone()
    }

    fn done(&self) {
        let handoff = HANDOFF_HEADINGS
            .iter()
            .map(|h| format!("## {h}\n- done"))
            .collect::<Vec<_>>()
            .join("\n\n");
        self.w
            .shogen(&self.repo)
            .args(["done", "T-1", "--handoff", "-"])
            .write_stdin(handoff)
            .assert()
            .success();
    }

    fn commit(&self, file: &str) {
        std::fs::write(self.repo.join(file), file).unwrap();
        git(&self.repo, &["add", file]);
        git(&self.repo, &["commit", "-q", "-m", file]);
    }

    /// The `verify` check on `id`, as (outcome, text), or `None` without one.
    fn check(&self, id: &str) -> Option<(String, String)> {
        let shown = self.ok(&["show", id]);
        let item = shown["sections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["key"] == "item")
            .unwrap()
            .clone();
        item["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "verify")
            .map(|c| {
                (
                    c["outcome"].as_str().unwrap().to_string(),
                    c["text"].as_str().unwrap().to_string(),
                )
            })
    }

    fn outcome(&self) -> String {
        self.check("T-1").expect("T-1 has a verify check").0
    }

    /// Every `verified` payload, oldest first, read straight from the store.
    fn payloads(&self) -> Vec<Value> {
        let conn = rusqlite::Connection::open(self.w.home.path().join("store.db")).unwrap();
        let mut stmt = conn
            .prepare("SELECT payload FROM events WHERE kind = 'verified' ORDER BY id")
            .unwrap();
        stmt.query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|p| serde_json::from_str(&p.unwrap()).unwrap())
            .collect()
    }

    /// Files left in the home's verify scratch directory.
    fn scratch_files(&self) -> usize {
        match std::fs::read_dir(self.w.home.path().join("verify")) {
            Ok(entries) => entries.count(),
            Err(_) => 0,
        }
    }
}

fn plan(verify: &[&str]) -> String {
    let list = verify
        .iter()
        .map(|c| format!("{c:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "# Verify plan\n\n```yaml\nid: PLAN-1\nchecks: []\nitem_checks: []\n```\n\n\
         ### T-1: Declares verify\n\n```yaml\nid: T-1\nverify: [{list}]\n```\n\nSpec.\n\n\
         ### T-2: Declares nothing\n\n```yaml\nid: T-2\n```\n\nSpec.\n"
    )
}

/// `test -e '<path>'`: passes while the flag file outside the repo exists.
fn flag_command(flag: &Path) -> String {
    format!("test -e '{}'", flag.display())
}

#[test]
fn passing_and_failing_commands_are_recorded_and_set_the_exit_code() {
    let f = Fixture::new(&["true", "false"]);
    let (code, result) = f.verify(None);
    assert_eq!(code, 5, "{result}");
    assert_eq!(result["error"]["code"], "verify_failed");
    let runs = Fixture::runs(&result);
    let got: Vec<(Value, Value, Value)> = runs
        .iter()
        .map(|r| {
            (
                r["command"].clone(),
                r["exit_code"].clone(),
                r["passed"].clone(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            ("true".into(), 0.into(), true.into()),
            ("false".into(), 1.into(), false.into()),
        ]
    );
    // Both runs were recorded, with what the spec names.
    let payloads = f.payloads();
    assert_eq!(payloads.len(), 2);
    for key in [
        "command",
        "exit_code",
        "duration_ms",
        "head",
        "clean",
        "output",
        "repo_path",
    ] {
        assert!(payloads[0].get(key).is_some(), "payload lacks {key}");
    }
    assert_eq!(
        f.w.scalar("SELECT COUNT(*) FROM events WHERE kind = 'verified' AND actor = 'agent-1'"),
        2
    );

    // The text error names the failed command.
    let out =
        f.w.shogen(&f.repo)
            .args(["verify", "T-1"])
            .output()
            .unwrap();
    assert_eq!(out.status.code(), Some(5));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        stderr.contains("1 of 2 verify command(s) failed"),
        "{stderr}"
    );
    assert!(stderr.contains("FAILED `false` (exit 1)"), "{stderr}");

    // All passing: exit 0.
    let g = Fixture::new(&["true"]);
    let (code, result) = g.verify(None);
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["runs"][0]["passed"], true);
    assert_eq!(result["runs"][0]["clean"], true);
}

#[test]
fn quoted_arguments_group_and_a_pipe_is_a_literal_argument() {
    let f = Fixture::new(&["printf '[%s]' 'a b' '|' \"c d\" e"]);
    let (code, result) = f.verify(None);
    assert_eq!(code, 0, "{result}");
    // printf saw four arguments after the format: no shell split or pipe.
    assert_eq!(result["runs"][0]["output"], "[a b][|][c d][e]");
    assert_eq!(f.payloads()[0]["output"], "[a b][|][c d][e]");
}

#[test]
fn a_command_that_runs_too_long_is_killed_and_recorded_as_failed() {
    let f = Fixture::new(&["sleep 30"]);
    let started = Instant::now();
    let (code, result) = f.verify(Some(1));
    assert!(started.elapsed() < Duration::from_secs(20), "not killed");
    assert_eq!(code, 5, "{result}");
    let run = &Fixture::runs(&result)[0];
    assert_eq!(run["timed_out"], true);
    assert_eq!(run["exit_code"], Value::Null);
    assert_eq!(run["passed"], false);
    assert_eq!(f.payloads()[0]["timed_out"], true);
    assert_eq!(f.scratch_files(), 0);
}

#[test]
fn recorded_output_is_capped_and_no_output_file_remains() {
    let f = Fixture::new(&["seq 1 20000"]);
    let (code, result) = f.verify(None);
    assert_eq!(code, 0, "{result}");
    let payload = &f.payloads()[0];
    let output = payload["output"].as_str().unwrap();
    assert!(output.len() <= 8 * 1024, "{} bytes", output.len());
    assert!(output.len() > 8 * 1024 - 8, "{} bytes", output.len());
    assert!(output.ends_with("19999\n20000\n"), "{output:?}");
    assert_eq!(payload["output_truncated"], true);
    assert_eq!(f.scratch_files(), 0);
    assert!(f.w.home.path().join("verify").is_dir());
}

#[test]
fn outside_a_repo_verify_fails_with_a_clear_error() {
    let f = Fixture::new(&["true"]);
    let outside = f.w.root().join("plain");
    std::fs::create_dir(&outside).unwrap();
    let (code, err) = f.w.json(&outside, &["--project", "alpha", "verify", "T-1"]);
    assert_eq!(code, 5, "{err}");
    assert_eq!(err["error"]["code"], "not_a_repo");
    assert!(
        err["error"]["message"]
            .as_str()
            .unwrap()
            .contains("is not inside a git repository")
    );
    assert!(f.payloads().is_empty());
}

#[test]
fn an_item_without_verify_has_no_check_and_nothing_to_run() {
    let f = Fixture::new(&["true"]);
    assert!(f.check("T-2").is_none());
    assert!(f.check("T-1").is_some());
    let (code, err) = f.run(&["verify", "T-2"]);
    assert_eq!(code, 4, "{err}");
    assert_eq!(err["error"]["code"], "no_verify_commands");
}

#[test]
fn the_check_follows_runs_at_the_done_head() {
    let flag = tempfile::TempDir::new().unwrap();
    let flag = flag.path().join("flag");
    let f = Fixture::new(&[&flag_command(&flag)]);
    f.ok(&["claim", "T-1"]);
    assert_eq!(f.outcome(), "pending");

    // A pass at an older HEAD doesn't count for the done HEAD.
    f.commit("a.txt");
    std::fs::write(&flag, "").unwrap();
    assert_eq!(f.verify(None).0, 0);
    f.commit("b.txt");
    f.done();
    let (outcome, text) = f.check("T-1").unwrap();
    assert_eq!(outcome, "pending", "{text}");
    assert!(text.contains("no run at"), "{text}");

    // A pass at the done HEAD on a clean tree passes it.
    assert_eq!(f.verify(None).0, 0);
    let (outcome, text) = f.check("T-1").unwrap();
    assert_eq!(outcome, "passed", "{text}");
    let (_, status) = f.run(&["show", "T-1"]);
    assert!(status.to_string().contains("1 command(s) passed at"));

    // A later failing run at the same HEAD fails it.
    std::fs::remove_file(&flag).unwrap();
    assert_eq!(f.verify(None).0, 5);
    let (outcome, text) = f.check("T-1").unwrap();
    assert_eq!(outcome, "failed", "{text}");
    assert!(text.contains("(exit 1)"), "{text}");

    // And a pass after it brings it back.
    std::fs::write(&flag, "").unwrap();
    assert_eq!(f.verify(None).0, 0);
    assert_eq!(f.outcome(), "passed");
}

#[test]
fn a_run_on_a_dirty_tree_is_recorded_but_does_not_pass_the_check() {
    let f = Fixture::new(&["true"]);
    f.ok(&["claim", "T-1"]);
    f.commit("a.txt");

    std::fs::write(f.repo.join("scratch.txt"), "x").unwrap();
    let (code, result) = f.verify(None);
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["runs"][0]["clean"], false);
    assert_eq!(f.payloads()[0]["clean"], false);
    let text = f.w.text(&f.repo, &["verify", "T-1"]);
    assert!(text.contains("dirty tree"), "{text}");
    assert!(text.contains("don't count for the verify check"), "{text}");

    std::fs::remove_file(f.repo.join("scratch.txt")).unwrap();
    f.done();
    assert_eq!(f.outcome(), "pending");

    assert_eq!(f.verify(None).0, 0);
    assert_eq!(f.outcome(), "passed");
}

#[test]
fn a_command_that_changes_the_tree_while_running_is_not_clean() {
    let f = Fixture::new(&["touch made-by-verify.txt"]);
    let (code, result) = f.verify(None);
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["runs"][0]["clean"], false);
}

#[test]
fn the_slice_and_protocol_show_the_declared_commands() {
    let f = Fixture::new(&["true", "false"]);
    let before = f.w.text(&f.repo, &["prompt", "T-1"]);
    assert!(before.contains("## Verify"), "{before}");
    assert!(before.contains("- `true`: not run yet"), "{before}");
    assert!(
        before.contains(
            "4. Commit your work (with the handoff in the last commit body if your workflow has a pre-merge review step), then run `shogen verify T-1 --as <actor>`"
        ),
        "{before}"
    );

    f.verify(None);
    let after = f.w.text(&f.repo, &["show", "T-1"]);
    assert!(after.contains("- `true`: passed (exit 0) at "), "{after}");
    assert!(after.contains("- `false`: failed (exit 1) at "), "{after}");
    assert!(after.contains("by agent-1"), "{after}");
    let (_, shown) = f.run(&["show", "T-1"]);
    let section = shown["sections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == "verify")
        .unwrap()
        .clone();
    assert_eq!(section["commands"][1]["command"], "false");
    assert_eq!(section["commands"][1]["latest"]["exit_code"], 1);
    assert_eq!(section["commands"][1]["latest"]["passed"], false);
    // The snapshot never loads the output.
    assert!(section["commands"][0]["latest"].get("output").is_none());

    let other = f.w.text(&f.repo, &["prompt", "T-2"]);
    assert!(!other.contains("shogen verify"), "{other}");
    assert!(!other.contains("## Verify"), "{other}");
}

#[test]
fn plan_import_rejects_empty_commands_and_unclosed_quotes() {
    let w = World::new();
    let repo = make_repo(&w.root(), "repo");
    w.shogen(&repo).args(["init", "alpha"]).assert().success();
    for (verify, want) in [
        ("[\"\"]", "the command is empty"),
        ("[\"echo 'a\"]", "unclosed ' quote"),
    ] {
        let path = w.root().join("bad.md");
        std::fs::write(
            &path,
            format!(
                "# P\n\n```yaml\nid: PLAN-1\n```\n\n### T-1: T\n\n```yaml\nid: T-1\nverify: {verify}\n```\n"
            ),
        )
        .unwrap();
        let (code, err) = w.json(
            &repo,
            &["plan", "import", path.to_str().unwrap(), "--apply"],
        );
        assert_eq!(code, 5, "{err}");
        assert_eq!(err["error"]["code"], "plan_invalid");
        let message = err["error"]["message"].as_str().unwrap();
        assert!(message.contains(want), "{message}");
    }
}

#[test]
fn export_writes_verify_back_and_reimports_unchanged() {
    let f = Fixture::new(&["true", "printf '[%s]' 'a b'"]);
    let markdown = f.w.text(&f.repo, &["plan", "export", "PLAN-1"]);
    assert!(
        markdown.contains("verify: [\"true\", \"printf '[%s]' 'a b'\"]"),
        "{markdown}"
    );
    // The check comes with the key, so no `checks` line is written for it.
    assert!(!markdown.contains("checks: [\"verify\"]"), "{markdown}");

    let path = f.w.root().join("exported.md");
    std::fs::write(&path, markdown).unwrap();
    let (code, report) = f.run(&["plan", "import", path.to_str().unwrap()]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["diff"]["items"], serde_json::json!([]), "{report}");
    assert_eq!(report["diff"]["unchanged"], 2, "{report}");
}

#[test]
fn a_file_left_by_a_killed_run_is_swept_by_the_next_run() {
    let f = Fixture::new(&["true"]);
    let scratch = f.w.home.path().join("verify");
    std::fs::create_dir_all(&scratch).unwrap();
    // What a run killed before it could clean up leaves behind, an hour old.
    let stale = std::fs::File::create(scratch.join("verify-99999-0.out")).unwrap();
    stale
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(3600))
        .unwrap();
    drop(stale);
    assert_eq!(f.scratch_files(), 1);
    assert_eq!(f.verify(None).0, 0);
    assert_eq!(f.scratch_files(), 0);
}

#[test]
fn omitted_actor_inherits_claim_owner_on_verify_done_and_release_but_not_note() {
    let f = Fixture::new(&["true"]);
    let event_actors = |kind: &str| -> Vec<String> {
        let conn = rusqlite::Connection::open(f.w.home.path().join("store.db")).unwrap();
        let mut stmt = conn
            .prepare("SELECT actor FROM events WHERE subject_id = 'T-1' AND kind = ?1 ORDER BY id")
            .unwrap();
        stmt.query_map([kind], |r| r.get::<_, String>(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let note_authors = |kind: &str| -> Vec<String> {
        let conn = rusqlite::Connection::open(f.w.home.path().join("store.db")).unwrap();
        let mut stmt = conn
            .prepare("SELECT author FROM notes WHERE item_id = 'T-1' AND kind = ?1 ORDER BY id")
            .unwrap();
        stmt.query_map([kind], |r| r.get::<_, String>(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };

    f.ok(&["claim", "T-1", "--as", "agent-1"]);

    // `note` without --as / SHOGEN_SESSION still records "operator".
    f.ok(&["note", "T-1", "operator check-in"]);
    assert_eq!(event_actors("note"), ["operator"]);
    assert_eq!(note_authors("progress"), ["operator"]);

    // `verify` without --as / SHOGEN_SESSION inherits "agent-1".
    f.ok(&["verify", "T-1"]);
    assert_eq!(event_actors("verified"), ["agent-1"]);

    // Explicit --as and SHOGEN_SESSION take precedence over item.owner.
    f.ok(&["verify", "T-1", "--as", "agent-2"]);
    let out =
        f.w.shogen(&f.repo)
            .env("SHOGEN_SESSION", "agent-3")
            .args(["--json", "verify", "T-1"])
            .output()
            .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(event_actors("verified"), ["agent-1", "agent-2", "agent-3"]);

    // `release` without --as / SHOGEN_SESSION inherits "agent-1".
    let handoff = HANDOFF_HEADINGS
        .iter()
        .map(|h| format!("## {h}\n- done"))
        .collect::<Vec<_>>()
        .join("\n\n");
    f.w.shogen(&f.repo)
        .args(["release", "T-1", "--handoff", "-"])
        .write_stdin(handoff.clone())
        .assert()
        .success();
    assert_eq!(event_actors("released"), ["agent-1"]);
    assert_eq!(note_authors("handoff"), ["agent-1"]);

    // Re-claim, verify, and finish without --as / SHOGEN_SESSION.
    f.ok(&["claim", "T-1", "--as", "agent-1"]);
    f.done();
    assert_eq!(event_actors("done"), ["agent-1"]);
    assert_eq!(event_actors("git_head"), ["agent-1", "agent-1", "agent-1"]);
    assert_eq!(note_authors("handoff"), ["agent-1", "agent-1"]);

    // Once done (not in_progress), omitting --as falls back to "operator".
    f.ok(&["verify", "T-1"]);
    assert_eq!(
        event_actors("verified"),
        ["agent-1", "agent-2", "agent-3", "operator"]
    );
}
