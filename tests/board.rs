//! CLI integration tests for `ready`, `next` and `status`.

mod common;

use common::World;
use serde_json::{Value, json};

/// The fixed time the fixture is read at (debug builds honour SHOGEN_NOW).
const NOW: &str = "2026-11-28T12:00:00Z";

/// Run a command in the work dir with the fixed time. Returns (exit code, stdout).
fn run(w: &World, args: &[&str]) -> (i32, String) {
    let out = w
        .shogen(&w.root())
        .env("SHOGEN_NOW", NOW)
        .args(args)
        .output()
        .unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8(out.stdout).unwrap(),
    )
}

fn run_json(w: &World, args: &[&str]) -> (i32, Value) {
    let mut full = vec!["--json"];
    full.extend_from_slice(args);
    let (code, text) = run(w, &full);
    let value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("not JSON: {text}"));
    (code, value)
}

/// A project `alpha` covering every column, both plan outcomes and an
/// operator item. Inserted with SQL for exact timestamps and state coverage.
///
/// - PLAN-1 (plan check `operator`): T-1 and T-2, both done, so it
///   awaits approval.
/// - PLAN-2: T-3 in progress; T-4 waits on it; T-5 ready; OP-1 ready;
///   T-9 blocked on cancelled T-8.
/// - Standalone: T-6 backlog; T-7 backlog; T-8 cancelled;
///   T-10 done with a pending check; T-12 backlog (depending on T-1).
fn fixture() -> World {
    let w = World::new();
    w.shogen(&w.root())
        .args(["project", "create", "alpha"])
        .assert()
        .success();
    let t = "2026-11-01T00:00:00.000Z";
    w.sql(&format!(
        "INSERT INTO plans (project_id, id, title, checks, created_at, updated_at) VALUES
           (1, 'PLAN-1', 'Groundwork', '[\"operator\"]', '{t}', '{t}'),
           (1, 'PLAN-2', 'Agent loop', '[]', '{t}', '{t}');
         INSERT INTO items (project_id, id, kind, title, summary, state, checks,
                            owner, claimed_at, created_at, updated_at) VALUES
           (1, 'T-1', 'task', 'Store', NULL, 'done', '[]', NULL, NULL, '{t}', '{t}'),
           (1, 'T-2', 'task', 'Projects', NULL, 'done', '[]', NULL, NULL, '{t}', '{t}'),
           (1, 'T-3', 'task', 'Derived state', 'readiness and columns', 'in_progress', '[]',
               'agent-7', '2026-11-28T09:00:00.000Z', '{t}', '{t}'),
           (1, 'T-4', 'task', 'Lifecycle verbs', NULL, 'open', '[]', NULL, NULL, '{t}', '{t}'),
           (1, 'T-5', 'task', 'Plan import', 'create-only import', 'open', '[]', NULL, NULL, '{t}', '{t}'),
           (1, 'OP-1', 'operator', 'Cutover', 'import the plan', 'open', '[]', NULL, NULL, '{t}', '{t}'),
           (1, 'T-6', 'task', 'Backup', NULL, 'open', '[]', NULL, NULL, '{t}', '{t}'),
           (1, 'T-7', 'task', 'Someday', NULL, 'open', '[]', NULL, NULL, '{t}', '{t}'),
           (1, 'T-8', 'task', 'Dropped', NULL, 'cancelled', '[]', NULL, NULL, '{t}', '{t}'),
           (1, 'T-9', 'task', 'Needs dropped', NULL, 'open', '[]', NULL, NULL, '{t}', '{t}'),
           (1, 'T-10', 'task', 'Merged later', NULL, 'done', '[\"code-review\"]', NULL, NULL, '{t}', '{t}'),
           (1, 'T-12', 'task', 'Follow-up', NULL, 'open', '[]', NULL, NULL, '{t}', '{t}');
         INSERT INTO edges (project_id, from_id, to_id, type, attrs, created_at) VALUES
           (1, 'T-1', 'PLAN-1', 'plan', '{{\"ord\":1}}', '{t}'),
           (1, 'T-2', 'PLAN-1', 'plan', '{{\"ord\":2}}', '{t}'),
           (1, 'T-3', 'PLAN-2', 'plan', '{{\"ord\":1}}', '{t}'),
           (1, 'T-4', 'PLAN-2', 'plan', '{{\"ord\":2}}', '{t}'),
           (1, 'T-5', 'PLAN-2', 'plan', '{{\"ord\":3}}', '{t}'),
           (1, 'OP-1', 'PLAN-2', 'plan', '{{\"ord\":4}}', '{t}'),
           (1, 'T-9', 'PLAN-2', 'plan', '{{\"ord\":5}}', '{t}'),
           (1, 'T-4', 'T-3', 'depends', '{{}}', '{t}'),
           (1, 'T-9', 'T-8', 'depends', '{{}}', '{t}'),
           (1, 'T-12', 'T-1', 'depends', '{{}}', '{t}');
         INSERT INTO events (project_id, subject_id, kind, actor, payload, created_at) VALUES
           (1, 'T-3', 'claimed', 'agent-7', '{{}}', '2026-11-28T09:00:00.000Z'),
           (1, 'T-3', 'note', 'agent-7', '{{}}', '2026-11-28T11:55:00.000Z');"
    ));
    w
}

#[test]
fn status_text_snapshot() {
    let w = fixture();
    let (code, text) = run(&w, &["--project", "alpha", "status"]);
    assert_eq!(code, 0);
    insta::assert_snapshot!(text);
}

#[test]
fn status_json_snapshot() {
    let w = fixture();
    let (code, value) = run_json(&w, &["--project", "alpha", "status"]);
    assert_eq!(code, 0);
    insta::assert_json_snapshot!(value);
}

#[test]
fn status_stays_plain_when_piped_or_no_color_or_session() {
    let w = fixture();
    for (name, extra_env) in [
        ("piped", None),
        ("no_color", Some(("NO_COLOR", "1"))),
        ("dumb_term", Some(("TERM", "dumb"))),
        ("session", Some(("SHOGEN_SESSION", "agent-1"))),
    ] {
        let mut cmd = w.shogen(&w.root());
        cmd.env("SHOGEN_NOW", NOW);
        if let Some((k, v)) = extra_env {
            cmd.env(k, v);
        }
        let out = cmd.args(["--project", "alpha", "status"]).output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{name}");
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(
            !text.contains('\x1b'),
            "{name}: unexpected ANSI in {text:?}"
        );
    }
}

#[test]
fn status_outside_any_project_exits_0() {
    let w = World::new();
    let (code, text) = run(&w, &["status"]);
    assert_eq!(code, 0);
    assert_eq!(text, "No Shogen project for this directory.\n");

    let (code, value) = run_json(&w, &["status"]);
    assert_eq!(code, 0);
    assert_eq!(
        value,
        json!({"project": null, "message": "No Shogen project for this directory."})
    );

    // Naming a project that doesn't exist is still an error.
    let (code, value) = run_json(&w, &["--project", "nope", "status"]);
    assert_eq!(code, 3);
    assert_eq!(value["error"]["code"], "project_not_found");
}

fn ids(list: &Value) -> Vec<String> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn ready_lists_in_next_order_with_operator_marker() {
    let w = fixture();
    let (code, text) = run(&w, &["--project", "alpha", "ready"]);
    assert_eq!(code, 0);
    insta::assert_snapshot!(text);

    let (_, value) = run_json(&w, &["--project", "alpha", "ready"]);
    assert_eq!(ids(&value["items"]), ["T-5", "OP-1"]);
    assert_eq!(value["items"][1]["kind"], "operator");
    assert_eq!(value["items"][1]["plan"], "PLAN-2");
    assert_eq!(value["items"][0]["summary"], "create-only import");

    let (_, value) = run_json(&w, &["--project", "alpha", "ready", "--plan", "PLAN-2"]);
    assert_eq!(ids(&value["items"]), ["T-5", "OP-1"]);
    let (_, value) = run_json(&w, &["--project", "alpha", "ready", "--plan", "PLAN-1"]);
    assert_eq!(value["items"], json!([]));
}

#[test]
fn next_picks_top_plan_item_and_rejects_removed_after_flag() {
    let w = fixture();
    let (code, value) = run_json(&w, &["--project", "alpha", "next"]);
    assert_eq!(code, 0);
    assert_eq!(value["item"]["id"], "T-5");
    assert_eq!(value["reason"], "first ready item in PLAN-2 order");

    let (_, text) = run(&w, &["--project", "alpha", "next"]);
    assert_eq!(
        text,
        "T-5  Plan import — create-only import\nwhy: first ready item in PLAN-2 order\n"
    );

    // `--after` is removed from `next`.
    let (code, value) = run_json(&w, &["--project", "alpha", "next", "--after", "T-1"]);
    assert_eq!(code, 2);
    assert_eq!(value["error"]["code"], "usage");
}

#[test]
fn wave_first_ordering_beats_file_order_and_ignores_cross_plan_upstreams() {
    let w = World::new();
    w.shogen(&w.root())
        .args(["project", "create", "alpha"])
        .assert()
        .success();
    let plan1 = w.root().join("plan1.md");
    std::fs::write(
        &plan1,
        "# Plan 1\n\n```yaml\nid: PLAN-1\nchecks: []\n```\n\n\
         ### T-1: Base\n\n```yaml\nid: T-1\n```\n",
    )
    .unwrap();
    let (code, _) = run(
        &w,
        &[
            "--project",
            "alpha",
            "plan",
            "import",
            plan1.to_str().unwrap(),
            "--apply",
        ],
    );
    assert_eq!(code, 0);
    assert_eq!(run(&w, &["--project", "alpha", "claim", "T-1"]).0, 0);
    assert_eq!(run(&w, &["--project", "alpha", "done", "T-1"]).0, 0);

    // Branch A (T-2 -> T-3) is declared before wave-0 sibling T-4.
    // T-2 depends on accepted T-1 in PLAN-1 (cross-plan edge).
    let plan2 = w.root().join("plan2.md");
    std::fs::write(
        &plan2,
        "# Plan 2\n\n```yaml\nid: PLAN-2\nchecks: []\n```\n\n\
         ### T-2: Branch A root\n\n```yaml\nid: T-2\ndepends: [T-1]\n```\n\n\
         ### T-3: Branch A child\n\n```yaml\nid: T-3\ndepends: [T-2]\n```\n\n\
         ### T-4: Branch B root\n\n```yaml\nid: T-4\n```\n",
    )
    .unwrap();
    let (code, _) = run(
        &w,
        &[
            "--project",
            "alpha",
            "plan",
            "import",
            plan2.to_str().unwrap(),
            "--apply",
        ],
    );
    assert_eq!(code, 0);

    // Cross-plan upstream T-1 does not push T-2 out of wave 0 of PLAN-2, so
    // T-2 (ord 1) comes before T-4 (ord 3).
    let (_, ready) = run_json(&w, &["--project", "alpha", "ready"]);
    assert_eq!(ids(&ready["items"]), ["T-2", "T-4"]);
    let (_, pick) = run_json(&w, &["--project", "alpha", "next"]);
    assert_eq!(pick["item"]["id"], "T-2");

    // Once T-2 finishes, T-3 (in-plan wave 1, ord 2) and T-4 (in-plan wave 0,
    // ord 3) are both ready: wave 0 wins over file order.
    assert_eq!(run(&w, &["--project", "alpha", "claim", "T-2"]).0, 0);
    assert_eq!(run(&w, &["--project", "alpha", "done", "T-2"]).0, 0);
    let (_, ready) = run_json(&w, &["--project", "alpha", "ready"]);
    assert_eq!(ids(&ready["items"]), ["T-4", "T-3"]);
    let (_, pick) = run_json(&w, &["--project", "alpha", "next"]);
    assert_eq!(pick["item"]["id"], "T-4");
}

#[test]
fn standalone_items_and_operator_items_stay_in_backlog_while_claim_checks_deps() {
    let w = World::new();
    w.shogen(&w.root())
        .args(["project", "create", "alpha"])
        .assert()
        .success();
    assert_eq!(
        run(
            &w,
            &["--project", "alpha", "backlog", "add", "Standalone root"]
        )
        .0,
        0
    ); // T-1
    assert_eq!(
        run(
            &w,
            &[
                "--project",
                "alpha",
                "backlog",
                "add",
                "Standalone dependent",
                "--depends",
                "T-1"
            ]
        )
        .0,
        0
    ); // T-2
    assert_eq!(
        run(
            &w,
            &[
                "--project",
                "alpha",
                "backlog",
                "add",
                "Publish crate",
                "--kind",
                "operator"
            ]
        )
        .0,
        0
    ); // OP-1

    // All three count under Backlog; none are Ready, Next, or Needs you.
    let (_, status) = run_json(&w, &["--project", "alpha", "status"]);
    assert_eq!(status["columns"]["backlog"], 3);
    assert_eq!(status["columns"]["ready"], 0);
    assert_eq!(status["columns"]["awaiting_upstream"], 0);
    assert_eq!(status["needs_you"]["operator_items"], json!([]));
    assert_eq!(status["next"], json!([]));

    let (_, ready) = run_json(&w, &["--project", "alpha", "ready"]);
    assert_eq!(ready["items"], json!([]));
    let (_, next) = run_json(&w, &["--project", "alpha", "next"]);
    assert_eq!(next, json!({"item": null, "reason": null}));

    // `backlog` lists all three and shows `needs T-1` for T-2.
    let (_, backlog_json) = run_json(&w, &["--project", "alpha", "backlog"]);
    assert_eq!(ids(&backlog_json["items"]), ["T-1", "T-2", "OP-1"]);
    assert_eq!(backlog_json["items"][1]["needs"], json!(["T-1"]));
    let (_, backlog_text) = run(&w, &["--project", "alpha", "backlog"]);
    assert!(backlog_text.contains("needs T-1"), "{backlog_text}");

    // `claim` enforces dependencies on standalone items without any triage step.
    let (code, err) = run_json(&w, &["--project", "alpha", "claim", "T-2"]);
    assert_eq!(code, 4);
    assert_eq!(err["error"]["code"], "not_ready");
    assert_eq!(
        err["error"]["details"]["reasons"],
        json!(["T-1 not done (open)"])
    );

    // Unblocked standalone items can be claimed directly.
    assert_eq!(run(&w, &["--project", "alpha", "claim", "T-1"]).0, 0);
    assert_eq!(run(&w, &["--project", "alpha", "done", "T-1"]).0, 0);
    // Once T-1 is accepted, T-2 can be claimed directly too.
    assert_eq!(run(&w, &["--project", "alpha", "claim", "T-2"]).0, 0);
    // Standalone operator item can be claimed directly by the operator.
    assert_eq!(run(&w, &["--project", "alpha", "claim", "OP-1"]).0, 0);
}

#[test]
fn next_with_nothing_ready_is_null() {
    let w = World::new();
    w.shogen(&w.root())
        .args(["project", "create", "empty"])
        .assert()
        .success();
    // A backlog item is never ready.
    w.shogen(&w.root())
        .args(["--project", "empty", "backlog", "add", "Idea"])
        .assert()
        .success();
    let (code, value) = run_json(&w, &["--project", "empty", "next"]);
    assert_eq!(code, 0);
    assert_eq!(value, json!({"item": null, "reason": null}));
    let (_, text) = run(&w, &["--project", "empty", "next"]);
    assert_eq!(text, "Nothing is ready.\n");
    let (_, text) = run(&w, &["--project", "empty", "ready"]);
    assert_eq!(text, "Nothing is ready.\n");
}

#[test]
fn bad_shogen_now_is_a_usage_error() {
    let w = fixture();
    let out = w
        .shogen(&w.root())
        .env("SHOGEN_NOW", "yesterday")
        .args(["--json", "--project", "alpha", "status"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["error"]["code"], "usage");
}

#[test]
fn top_level_add_is_removed_and_backlog_supports_type_column_and_filter() {
    let w = World::new();
    w.shogen(&w.root())
        .args(["project", "create", "alpha"])
        .assert()
        .success();

    // Top-level `shogen add` is removed.
    let (code, err) = run_json(&w, &["--project", "alpha", "add", "Nope"]);
    assert_eq!(code, 2);
    assert_eq!(err["error"]["code"], "usage");

    // Passing --type before `backlog add` is rejected as usage.
    let (code, err) = run_json(
        &w,
        &[
            "--project",
            "alpha",
            "backlog",
            "--type",
            "fix",
            "add",
            "Bad",
        ],
    );
    assert_eq!(code, 2);
    assert_eq!(err["error"]["code"], "usage");

    // Untyped backlog items omit the type column.
    assert_eq!(
        run(&w, &["--project", "alpha", "backlog", "add", "Plain one"]).0,
        0
    ); // T-1
    let (_, plain_text) = run(&w, &["--project", "alpha", "backlog"]);
    assert_eq!(plain_text, "T-1  Plain one\n");

    // Adding typed items displays an aligned type column right after ID and
    // preserves blank space for untyped rows.
    assert_eq!(
        run(
            &w,
            &[
                "--project",
                "alpha",
                "backlog",
                "add",
                "Fix crash",
                "--type",
                "  fix  ",
                "--depends",
                "T-1",
            ]
        )
        .0,
        0
    ); // T-2
    assert_eq!(
        run(
            &w,
            &[
                "--project",
                "alpha",
                "backlog",
                "add",
                "Explore TUI",
                "--type",
                "spike",
                "--from",
                "T-1",
            ]
        )
        .0,
        0
    ); // T-3

    let (_, typed_text) = run(&w, &["--project", "alpha", "backlog"]);
    assert_eq!(
        typed_text,
        concat!(
            "T-1         Plain one\n",
            "T-2  fix    Fix crash     needs T-1\n",
            "T-3  spike  Explore TUI               from T-1\n",
        )
    );

    // Narrow COLUMNS accounts for the type column width when truncating summary.
    let narrow_out = w
        .shogen(&w.root())
        .env("COLUMNS", "40")
        .args(["--project", "alpha", "backlog"])
        .output()
        .unwrap();
    assert_eq!(narrow_out.status.code(), Some(0));
    let narrow = String::from_utf8(narrow_out.stdout).unwrap();
    assert!(narrow.contains("T-2  fix  "), "{narrow}");

    // `backlog --json` includes `"type"` on every row.
    let (_, all_json) = run_json(&w, &["--project", "alpha", "backlog"]);
    assert_eq!(all_json["items"][0]["type"], Value::Null);
    assert_eq!(all_json["items"][1]["type"], "fix");
    assert_eq!(all_json["items"][2]["type"], "spike");

    // `backlog --type <t>` filters by exact match.
    let (_, fix_json) = run_json(&w, &["--project", "alpha", "backlog", "--type", "fix"]);
    assert_eq!(ids(&fix_json["items"]), ["T-2"]);
    let (_, fix_text) = run(&w, &["--project", "alpha", "backlog", "--type", "fix"]);
    assert_eq!(fix_text, "T-2  fix  Fix crash   needs T-1\n");

    let (_, missing_text) = run(&w, &["--project", "alpha", "backlog", "--type", "chore"]);
    assert_eq!(missing_text, "The backlog is empty.\n");
}
