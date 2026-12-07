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
/// operator item. Inserted with SQL, since no command sets state, triage or
/// plans yet.
///
/// - PLAN-1 (active, plan check `operator`): T-1 and T-2, both done, so it
///   awaits approval (no `operator` kind is registered yet, so the check is pending).
/// - PLAN-2 (active): T-3 in progress; T-4 waits on it; T-5 ready; OP-1 ready.
/// - PLAN-3 (draft): T-11, listed with the backlog.
/// - Standalone: T-6 ready; T-7 backlog; T-8 cancelled; T-9 blocked on T-8;
///   T-10 done with a pending check; T-12 ready, depending on T-1.
fn fixture() -> World {
    let w = World::new();
    w.shogen(&w.root())
        .args(["project", "create", "alpha"])
        .assert()
        .success();
    let t = "2026-11-01T00:00:00.000Z";
    w.sql(&format!(
        "INSERT INTO plans (project_id, id, title, status, checks, created_at, updated_at) VALUES
           (1, 'PLAN-1', 'Groundwork', 'active', '[\"operator\"]', '{t}', '{t}'),
           (1, 'PLAN-2', 'Agent loop', 'active', '[]', '{t}', '{t}'),
           (1, 'PLAN-3', 'Later', 'draft', '[]', '{t}', '{t}');
         INSERT INTO items (project_id, id, kind, title, summary, state, triage, checks,
                            owner, claimed_at, created_at, updated_at) VALUES
           (1, 'T-1', 'task', 'Store', NULL, 'done', 'ready', '[]', NULL, NULL, '{t}', '{t}'),
           (1, 'T-2', 'task', 'Projects', NULL, 'done', 'ready', '[]', NULL, NULL, '{t}', '{t}'),
           (1, 'T-3', 'task', 'Derived state', 'readiness and columns', 'in_progress', 'ready', '[]',
               'agent-7', '2026-11-28T09:00:00.000Z', '{t}', '{t}'),
           (1, 'T-4', 'task', 'Lifecycle verbs', NULL, 'open', 'ready', '[]', NULL, NULL, '{t}', '{t}'),
           (1, 'T-5', 'task', 'Plan import', 'create-only import', 'open', 'ready', '[]', NULL, NULL, '{t}', '{t}'),
           (1, 'OP-1', 'operator', 'Cutover', 'import the plan', 'open', 'ready', '[]', NULL, NULL, '{t}', '{t}'),
           (1, 'T-6', 'task', 'Backup', NULL, 'open', 'ready', '[]', NULL, NULL, '{t}', '{t}'),
           (1, 'T-7', 'task', 'Someday', NULL, 'open', 'backlog', '[]', NULL, NULL, '{t}', '{t}'),
           (1, 'T-8', 'task', 'Dropped', NULL, 'cancelled', 'ready', '[]', NULL, NULL, '{t}', '{t}'),
           (1, 'T-9', 'task', 'Needs dropped', NULL, 'open', 'ready', '[]', NULL, NULL, '{t}', '{t}'),
           (1, 'T-10', 'task', 'Merged later', NULL, 'done', 'ready', '[\"code-review\"]', NULL, NULL, '{t}', '{t}'),
           (1, 'T-11', 'task', 'Drafted', NULL, 'open', 'ready', '[]', NULL, NULL, '{t}', '{t}'),
           (1, 'T-12', 'task', 'Follow-up', NULL, 'open', 'ready', '[]', NULL, NULL, '{t}', '{t}');
         INSERT INTO edges (project_id, from_id, to_id, type, attrs, created_at) VALUES
           (1, 'T-1', 'PLAN-1', 'plan', '{{\"ord\":1}}', '{t}'),
           (1, 'T-2', 'PLAN-1', 'plan', '{{\"ord\":2}}', '{t}'),
           (1, 'T-3', 'PLAN-2', 'plan', '{{\"ord\":1}}', '{t}'),
           (1, 'T-4', 'PLAN-2', 'plan', '{{\"ord\":2}}', '{t}'),
           (1, 'T-5', 'PLAN-2', 'plan', '{{\"ord\":3}}', '{t}'),
           (1, 'OP-1', 'PLAN-2', 'plan', '{{\"ord\":4}}', '{t}'),
           (1, 'T-11', 'PLAN-3', 'plan', '{{\"ord\":1}}', '{t}'),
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
    assert_eq!(ids(&value["items"]), ["T-5", "OP-1", "T-6", "T-12"]);
    assert_eq!(value["items"][1]["kind"], "operator");
    assert_eq!(value["items"][1]["plan"], "PLAN-2");
    assert_eq!(value["items"][0]["summary"], "create-only import");

    let (_, value) = run_json(&w, &["--project", "alpha", "ready", "--plan", "PLAN-2"]);
    assert_eq!(ids(&value["items"]), ["T-5", "OP-1"]);
    let (_, value) = run_json(&w, &["--project", "alpha", "ready", "--plan", "PLAN-3"]);
    assert_eq!(value["items"], json!([]));
}

#[test]
fn next_and_next_after() {
    let w = fixture();
    let (code, value) = run_json(&w, &["--project", "alpha", "next"]);
    assert_eq!(code, 0);
    assert_eq!(value["item"]["id"], "T-5");
    assert_eq!(value["reason"], "first ready item in PLAN-2 order");

    let (_, value) = run_json(&w, &["--project", "alpha", "next", "--after", "T-1"]);
    assert_eq!(value["item"]["id"], "T-12");
    assert_eq!(value["reason"], "ready direct dependent of T-1");

    let (_, value) = run_json(&w, &["--project", "alpha", "next", "--after", "T-3"]);
    assert_eq!(value["item"]["id"], "T-5");
    assert_eq!(
        value["reason"],
        "no ready dependent of T-3; first ready item in PLAN-2 order"
    );

    let (_, text) = run(&w, &["--project", "alpha", "next"]);
    assert_eq!(
        text,
        "T-5  Plan import — create-only import\nwhy: first ready item in PLAN-2 order\n"
    );

    let (code, value) = run_json(&w, &["--project", "alpha", "next", "--after", "T-99"]);
    assert_eq!(code, 3);
    assert_eq!(value["error"]["code"], "item_not_found");
    let (code, value) = run_json(
        &w,
        &["--project", "alpha", "next", "--after", "T-1@accepted"],
    );
    assert_eq!(code, 2);
    assert_eq!(value["error"]["code"], "bad_ref");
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
        .args(["--project", "empty", "add", "Idea"])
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
