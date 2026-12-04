//! Integration tests for the operator overrides (T-9): `approve`, `reopen`
//! and `close`, the plan-level `operator` check, and how overrides show up
//! in the context slice.

mod common;

use common::World;
use jiff::Timestamp;
use serde_json::{Value, json};
use shogen::derive::checks::{
    CheckCtx, CheckKind, CheckResult, CheckScope, CheckStatus, Registry, Target,
};
use shogen::item::lifecycle;
use shogen::model::ItemId;
use shogen::store::Store;

const NOW: &str = "2026-11-28T12:00:00Z";

/// T-2 depends on T-1. No `checks:` key, so the plan gets the default `operator`.
const PLAN: &str = "# Overrides fixture

```yaml
id: PLAN-1
```

### T-1: First

```yaml
id: T-1
```

Do the first thing.

### T-2: Second

```yaml
id: T-2
depends: [T-1]
```

Build on the first thing.
";

fn run(w: &World, session: Option<&str>, args: &[&str]) -> (i32, String) {
    let mut cmd = w.shogen(&w.root());
    cmd.env("SHOGEN_NOW", NOW).args(["--project", "alpha"]);
    if let Some(s) = session {
        cmd.env("SHOGEN_SESSION", s);
    }
    cmd.args(args);
    let out = cmd.output().unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8(out.stdout).unwrap(),
    )
}

fn ok(w: &World, args: &[&str]) -> String {
    let (code, text) = run(w, None, args);
    assert_eq!(code, 0, "{args:?} failed: {text}");
    text
}

fn json_run(w: &World, session: Option<&str>, args: &[&str]) -> (i32, Value) {
    let mut full = vec!["--json"];
    full.extend_from_slice(args);
    let (code, text) = run(w, session, &full);
    let value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("not JSON: {text}"));
    (code, value)
}

/// The fixture plan, imported and active.
fn world() -> World {
    let w = World::new();
    w.shogen(&w.root())
        .args(["project", "create", "alpha"])
        .assert()
        .success();
    let path = w.root().join("plan.md");
    std::fs::write(&path, PLAN).unwrap();
    ok(&w, &["plan", "import", path.to_str().unwrap(), "--apply"]);
    ok(&w, &["plan", "activate", "PLAN-1"]);
    w
}

/// Claim and finish `id` as the operator, who needs no handoff.
fn finish(w: &World, id: &str) {
    ok(w, &["claim", id]);
    ok(w, &["done", id]);
}

fn progress(w: &World) -> String {
    let (_, v) = json_run(w, None, &["plan", "show", "PLAN-1"]);
    v["progress"].as_str().unwrap().to_string()
}

fn section<'a>(slice: &'a Value, key: &str) -> Option<&'a Value> {
    slice["sections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == key)
}

// ------------------------------------------------------------------ approve

#[test]
fn approve_is_operator_only() {
    let w = world();
    let (code, v) = json_run(&w, Some("agent-1"), &["approve", "PLAN-1"]);
    assert_eq!(code, 4, "{v}");
    assert_eq!(v["error"]["code"], "operator_only");
    assert_eq!(v["error"]["details"]["actor"], "agent-1");
    assert!(
        !w.event_kinds("alpha", "PLAN-1")
            .contains(&"approved".into())
    );
}

#[test]
fn approve_refuses_while_items_are_unaccepted_and_lists_them() {
    let w = world();
    finish(&w, "T-1");
    ok(&w, &["claim", "T-2"]);
    let (code, v) = json_run(&w, None, &["approve", "PLAN-1"]);
    assert_eq!(code, 4, "{v}");
    assert_eq!(v["error"]["code"], "plan_not_finished");
    assert_eq!(v["error"]["details"]["items"], json!(["T-2 (in_progress)"]));
    assert!(
        !w.event_kinds("alpha", "PLAN-1")
            .contains(&"approved".into())
    );

    let (code, v) = json_run(&w, None, &["approve", "PLAN-9"]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (3, Some("plan_not_found"))
    );
}

#[test]
fn approve_completes_a_plan_awaiting_approval_in_one_command() {
    let w = world();
    finish(&w, "T-1");
    finish(&w, "T-2");
    assert_eq!(progress(&w), "awaiting_approval");

    let (code, v) = json_run(&w, None, &["approve", "PLAN-1"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["progress"], "complete");
    assert_eq!(v["checks"][0]["name"], "operator");
    assert_eq!(v["checks"][0]["outcome"], "passed");
    assert_eq!(progress(&w), "complete");
    assert_eq!(
        ok(&w, &["approve", "PLAN-1"]).trim(),
        "approved PLAN-1 (complete)"
    );
}

#[test]
fn a_change_after_approval_voids_it() {
    let w = world();
    finish(&w, "T-1");
    finish(&w, "T-2");
    ok(&w, &["approve", "PLAN-1"]);
    assert_eq!(progress(&w), "complete");

    ok(&w, &["reopen", "T-2", "--reason", "missed a case"]);
    assert_eq!(progress(&w), "active");
    finish(&w, "T-2");
    // Accepted again, but the old approval predates the rework.
    assert_eq!(progress(&w), "awaiting_approval");
    ok(&w, &["approve", "PLAN-1"]);
    assert_eq!(progress(&w), "complete");
}

#[test]
fn a_cancelled_item_does_not_hold_up_approval() {
    let w = world();
    finish(&w, "T-1");
    ok(&w, &["cancel", "T-2", "--reason", "not needed"]);
    ok(&w, &["approve", "PLAN-1"]);
    assert_eq!(progress(&w), "complete");
}

#[test]
fn approving_a_draft_plan_is_an_invalid_transition() {
    let w = World::new();
    w.shogen(&w.root())
        .args(["project", "create", "alpha"])
        .assert()
        .success();
    let path = w.root().join("plan.md");
    std::fs::write(&path, PLAN).unwrap();
    ok(&w, &["plan", "import", path.to_str().unwrap(), "--apply"]);
    let (code, v) = json_run(&w, None, &["approve", "PLAN-1"]);
    assert_eq!(code, 4, "{v}");
    assert_eq!(v["error"]["code"], "invalid_transition");
    assert_eq!(v["error"]["details"]["allowed"], json!(["activate"]));
}

// ------------------------------------------------------------------- reopen

#[test]
fn reopen_is_operator_only_and_needs_a_reason() {
    let w = world();
    finish(&w, "T-1");

    let (code, v) = json_run(&w, Some("agent-1"), &["reopen", "T-1", "--reason", "x"]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (4, Some("operator_only"))
    );

    let (code, v) = json_run(&w, None, &["reopen", "T-1", "--reason", "  "]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (5, Some("invalid_value"))
    );

    // An item that isn't done can't be reopened.
    let (code, v) = json_run(&w, None, &["reopen", "T-2", "--reason", "x"]);
    assert_eq!(code, 4);
    assert_eq!(v["error"]["code"], "invalid_transition");
    assert_eq!(
        v["error"]["details"]["allowed"],
        json!(["claim", "triage", "cancel", "close"])
    );
}

#[test]
fn a_reopened_items_slice_opens_with_its_rejection_note() {
    let w = world();
    finish(&w, "T-1");
    let (code, v) = json_run(
        &w,
        None,
        &[
            "reopen",
            "T-1",
            "--reason",
            "The parser drops trailing newlines",
        ],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["state"], "open");

    // Back to open, and the event is recorded.
    assert!(
        w.event_kinds("alpha", "T-1")
            .ends_with(&["reopened".into()])
    );

    let (_, slice) = json_run(&w, None, &["show", "T-1"]);
    assert_eq!(slice["sections"][0]["key"], "overrides");
    let note = &slice["sections"][0]["notes"][0];
    assert_eq!(note["kind"], "rejection");
    assert_eq!(note["body"], "The parser drops trailing newlines");
    // It is not repeated in the ordinary notes.
    assert!(section(&slice, "notes").is_none());

    for verb in ["show", "prompt"] {
        let text = ok(&w, &[verb, "T-1"]);
        let first = text.lines().find(|l| l.starts_with("## ")).unwrap();
        assert_eq!(first, "## Overrides and rejections", "{verb}");
        assert!(
            text.contains("> The parser drops trailing newlines"),
            "{verb}"
        );
    }
    // Claim again: the owner is the new session's.
    ok(&w, &["claim", "T-1", "--as", "agent-2"]);
}

// -------------------------------------------------------------------- close

#[test]
fn close_is_operator_only_and_needs_a_reason() {
    let w = world();
    let (code, v) = json_run(&w, Some("agent-1"), &["close", "T-1", "--reason", "x"]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (4, Some("operator_only"))
    );

    let (code, v) = json_run(&w, None, &["close", "T-1", "--reason", ""]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (5, Some("invalid_value"))
    );

    // A done item is not closed: use `cancel` or `reopen`.
    finish(&w, "T-1");
    let (code, v) = json_run(&w, None, &["close", "T-1", "--reason", "x"]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (4, Some("invalid_transition"))
    );
}

#[test]
fn an_override_reason_shows_in_the_slice_and_in_dependents_upstream() {
    let w = world();
    let (code, v) = json_run(
        &w,
        None,
        &["close", "T-1", "--reason", "Landed in the old repo, PR 41"],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["state"], "done");
    assert_eq!(v["waived"], json!([]));

    // The overridden item's own slice.
    let (_, own) = json_run(&w, None, &["show", "T-1"]);
    assert_eq!(own["sections"][0]["key"], "overrides");
    assert_eq!(own["sections"][0]["notes"][0]["kind"], "override");
    assert_eq!(
        own["sections"][0]["notes"][0]["body"],
        "Landed in the old repo, PR 41"
    );
    let text = ok(&w, &["show", "T-1"]);
    assert!(
        text.contains("### Overridden (closed), by operator"),
        "{text}"
    );

    // Its dependent sees why the upstream counts as done.
    let (_, down) = json_run(&w, None, &["show", "T-2"]);
    let upstream = section(&down, "upstream").unwrap();
    assert_eq!(upstream["items"][0]["id"], "T-1");
    assert_eq!(upstream["items"][0]["accepted"], true);
    assert_eq!(
        upstream["items"][0]["overrides"][0]["body"],
        "Landed in the old repo, PR 41"
    );
    let text = ok(&w, &["prompt", "T-2"]);
    assert!(text.contains("Override (by operator"), "{text}");
    assert!(text.contains("> Landed in the old repo, PR 41"), "{text}");

    // And T-2 is ready, since T-1 is accepted.
    ok(&w, &["claim", "T-2"]);
}

#[test]
fn close_waives_the_checks_that_have_not_passed() {
    let dir = tempfile::TempDir::new().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let project = shogen::project::create_project(
        &mut store,
        &shogen::model::ProjectName::parse("alpha").unwrap(),
        "operator",
    )
    .unwrap()
    .value;
    let now: Timestamp = NOW.parse().unwrap();
    let added = shogen::item::add(
        &mut store,
        &project,
        shogen::item::AddRequest {
            kind: shogen::model::ItemKind::Task,
            title: "checked".into(),
            summary: None,
            spec: String::new(),
            criteria: String::new(),
            depends: vec![],
            track: None,
            model: None,
        },
        "operator",
    )
    .unwrap();
    let id: ItemId = added.item.id;
    // No command attaches a check to an `add`ed item yet, so set it directly.
    rusqlite::Connection::open(dir.path().join("store.db"))
        .unwrap()
        .execute("UPDATE items SET checks = '[\"tests\"]'", [])
        .unwrap();

    fn pending(_: &CheckCtx<'_>, _: Target<'_>) -> CheckResult {
        CheckResult::new(CheckStatus::Pending, "tests not run")
    }
    let registry = Registry::new(vec![CheckKind {
        name: "tests",
        scope: CheckScope::Item,
        eval: pending,
    }]);

    // An agent can't, and a missing reason is refused.
    let err = lifecycle::close(&mut store, &project, &id, "x", "agent-1", &registry, now);
    assert_eq!(err.unwrap_err().code(), "operator_only");
    let err = lifecycle::close(&mut store, &project, &id, "  ", "operator", &registry, now);
    assert_eq!(err.unwrap_err().code(), "invalid_value");

    let closed = lifecycle::close(
        &mut store,
        &project,
        &id,
        "ran in CI elsewhere",
        "operator",
        &registry,
        now,
    )
    .unwrap();
    assert_eq!(closed.waived, ["tests"]);

    // Accepted straight away: the waiver carries the same reason.
    let snap = shogen::store::snapshot::load_snapshot(store.conn(), &project).unwrap();
    let eval = shogen::derive::evaluate(&snap, &registry, now);
    let view = eval.item(&id).unwrap();
    assert!(view.accepted);
    assert_eq!(
        view.checks[0].reason.as_deref(),
        Some("ran in CI elsewhere")
    );
    let waived: Vec<_> = snap
        .events
        .iter()
        .filter(|e| e.kind == "check_waived")
        .collect();
    assert_eq!(waived.len(), 1);
    assert_eq!(waived[0].payload["check"], "tests");
}

// ------------------------------------------------------------ JSON contract

#[test]
fn override_json_shapes() {
    let w = world();
    let (_, closed) = json_run(&w, None, &["close", "T-1", "--reason", "done elsewhere"]);
    let (_, reopened) = json_run(&w, None, &["reopen", "T-1", "--reason", "needs rework"]);
    finish(&w, "T-1");
    finish(&w, "T-2");
    let (_, approved) = json_run(&w, None, &["approve", "PLAN-1"]);
    let (_, refused) = json_run(&w, Some("agent-1"), &["approve", "PLAN-1"]);
    insta::assert_json_snapshot!(json!({
        "close": closed,
        "reopen": reopened,
        "approve": approved,
        "approve_by_agent": refused,
    }));
}
