//! CLI integration tests for `plan report`, on the slice fixture plan with
//! history: a high-risk item with a deviation, an assumption note, an item
//! with no handoff, and an operator close.

mod common;

use common::World;
use serde_json::Value;

const EARLIER: &str = "2026-11-28T09:00:00Z";
const NOW: &str = "2026-11-28T12:00:00Z";

const PLAN: &str = include_str!("fixtures/slice_plan.md");

fn run(w: &World, session: Option<&str>, stdin: Option<&str>, args: &[&str]) -> String {
    let mut cmd = w.shogen(&w.root());
    cmd.env("SHOGEN_NOW", NOW).args(["--project", "alpha"]);
    if let Some(s) = session {
        cmd.env("SHOGEN_SESSION", s);
    }
    cmd.args(args);
    if let Some(input) = stdin {
        cmd.write_stdin(input);
    }
    let out = cmd.output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(0), "{args:?} failed: {text}");
    text
}

const SIMPLE_HANDOFF: &str = "## Summary\nGroundwork.\n\n## What changed\nfiles\n\n\
## Verification\n- cargo test: ok\n\n## Deviations from spec\nNone\n\n\
## Not done\nNone\n\n## Follow-ups created\nNone\n\n## Gotchas\nNone";

const RISKY_HANDOFF: &str = "## Summary\nMigrated.\n\n## What changed\nrows\n\n\
## Verification\n- cargo test: ok\n- row count before and after: equal\n\n\
## Deviations from spec\nKept the old column as a fallback.\n\n\
## Not done\nNone\n\n## Follow-ups created\nT-30 drops the old column.\n\n\
## Gotchas\nRun it twice and it does nothing the second time.";

fn world() -> World {
    let w = World::new();
    w.shogen(&w.root())
        .args(["project", "create", "alpha"])
        .assert()
        .success();
    let path = w.root().join("plan.md");
    std::fs::write(&path, PLAN).unwrap();
    let path = path.to_str().unwrap();
    let mut cmd = w.shogen(&w.root());
    cmd.env("SHOGEN_NOW", EARLIER)
        .args(["--project", "alpha", "plan", "import", path, "--apply"])
        .assert()
        .success();
    run(&w, None, None, &["plan", "activate", "PLAN-1"]);

    let agent = Some("agent-1");
    run(&w, agent, None, &["claim", "T-2"]);
    run(
        &w,
        agent,
        Some(SIMPLE_HANDOFF),
        &["done", "T-2", "--handoff", "-"],
    );
    run(&w, agent, None, &["claim", "T-4"]);
    run(
        &w,
        agent,
        None,
        &[
            "note",
            "T-4",
            "--kind",
            "assumption",
            "the old column can stay for now",
        ],
    );
    run(
        &w,
        agent,
        Some(RISKY_HANDOFF),
        &["done", "T-4", "--handoff", "-"],
    );
    run(
        &w,
        None,
        None,
        &["close", "T-3", "--reason", "built elsewhere"],
    );
    w
}

#[test]
fn plan_report_text_snapshot() {
    let w = world();
    let text = run(&w, None, None, &["plan", "report", "PLAN-1"]);
    insta::assert_snapshot!("plan_report_text", text);
}

#[test]
fn plan_report_json_snapshot() {
    let w = world();
    let text = run(&w, None, None, &["--json", "plan", "report", "PLAN-1"]);
    let v: Value = serde_json::from_str(&text).unwrap();
    insta::assert_json_snapshot!("plan_report_json", v);

    // High risk first, with the claimed verification; T-1 has no handoff.
    assert_eq!(v["high_risk"][0]["id"], "T-4");
    assert!(
        v["high_risk"][0]["verification"]
            .as_str()
            .unwrap()
            .contains("row count")
    );
    let t1 = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == "T-1");
    assert!(t1.unwrap()["handoff"].is_null());
}

#[test]
fn unknown_plan_is_not_found() {
    let w = world();
    let mut cmd = w.shogen(&w.root());
    cmd.args(["--project", "alpha", "plan", "report", "PLAN-9"])
        .assert()
        .code(3);
}
