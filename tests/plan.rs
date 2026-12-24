//! CLI integration tests for `plan import`, `plan list` and `plan show`.

mod common;

use std::path::PathBuf;

use common::World;
use serde_json::{Value, json};

/// The fixed time every command runs at (debug builds honour SHOGEN_NOW).
const NOW: &str = "2026-11-28T12:00:00Z";

/// A copy of `docs/IMPLEMENTATION_PLAN.md` at revision 8.
const GOLDEN: &str = include_str!("fixtures/implementation_plan_rev8.md");

/// Revision 8's golden plan with the removed `triage:` YAML lines stripped.
fn golden() -> String {
    GOLDEN
        .lines()
        .filter(|line| *line != "triage: ready" && *line != "triage: backlog")
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

fn world() -> World {
    let w = World::new();
    w.shogen(&w.root())
        .args(["project", "create", "alpha"])
        .assert()
        .success();
    w
}

/// Write `text` as `name` in the work dir and return its path.
fn write_plan(w: &World, name: &str, text: &str) -> PathBuf {
    let path = w.root().join(name);
    std::fs::write(&path, text).unwrap();
    path
}

/// Run in project `alpha` at the fixed time. Returns (exit code, stdout with
/// the work dir shown as `[work]`).
fn run_as(w: &World, actor: Option<&str>, args: &[&str]) -> (i32, String) {
    let mut cmd = w.shogen(&w.root());
    cmd.env("SHOGEN_NOW", NOW)
        .args(["--project", "alpha"])
        .args(args);
    if let Some(actor) = actor {
        cmd.env("SHOGEN_SESSION", actor);
    }
    let out = cmd.output().unwrap();
    let text = String::from_utf8(out.stdout)
        .unwrap()
        .replace(w.root().to_str().unwrap(), "[work]");
    (out.status.code().unwrap(), text)
}

fn run(w: &World, args: &[&str]) -> (i32, String) {
    run_as(w, None, args)
}

fn run_json_as(w: &World, actor: Option<&str>, args: &[&str]) -> (i32, Value) {
    let mut full = vec!["--json"];
    full.extend_from_slice(args);
    let (code, text) = run_as(w, actor, &full);
    let value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("not JSON: {text}"));
    (code, value)
}

fn run_json(w: &World, args: &[&str]) -> (i32, Value) {
    run_json_as(w, None, args)
}

fn ids(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|v| match v {
            Value::String(s) => s.clone(),
            other => other["id"].as_str().unwrap().to_string(),
        })
        .collect()
}

/// Row counts that any write would change.
fn counts(w: &World) -> [i64; 5] {
    ["plans", "plan_versions", "items", "edges", "events"]
        .map(|t| w.scalar(&format!("SELECT COUNT(*) FROM {t}")))
}

/// Item IDs in the order their `### <ID>: ` headings appear. The only such
/// heading inside a code fence is the plan-format example `### T-3: Title`,
/// which repeats the real T-3, so keeping first occurrences skips it.
fn golden_ids() -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in GOLDEN.lines() {
        let Some((id, _)) = line.strip_prefix("### ").and_then(|r| r.split_once(':')) else {
            continue;
        };
        if (id.starts_with("T-") || id.starts_with("OP-")) && !out.iter().any(|o| o == id) {
            out.push(id.to_string());
        }
    }
    out
}

/// The table under "Reference: parallelism in this plan", in the golden
/// fixture: wave and the items in it, sorted by ID.
const GOLDEN_WAVES: &[(u32, &[&str])] = &[
    (0, &["T-1", "T-27"]),
    (1, &["T-2"]),
    (2, &["T-3"]),
    (3, &["T-22"]),
    (4, &["T-4", "T-6"]),
    (5, &["T-5"]),
    (6, &["T-7"]),
    (7, &["OP-1"]),
    (
        8,
        &[
            "T-8", "T-9", "T-11", "T-12", "T-13", "T-14", "T-15", "T-16", "T-21", "T-23", "T-26",
            "OP-3",
        ],
    ),
    (9, &["T-10", "T-17", "T-20", "T-24", "T-25"]),
    (10, &["T-18", "T-19", "OP-2"]),
];

#[test]
fn golden_dry_run_groups_items_into_the_reference_waves() {
    let w = world();
    let path = write_plan(&w, "plan.md", &golden());
    let (code, report) = run_json(&w, &["plan", "import", path.to_str().unwrap()]);
    assert_eq!(code, 0);
    let got: Vec<(u64, Vec<String>)> = report["waves"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| (w["wave"].as_u64().unwrap(), ids(&w["items"])))
        .collect();
    let want: Vec<(u64, Vec<String>)> = GOLDEN_WAVES
        .iter()
        .map(|(n, items)| {
            (
                u64::from(*n),
                items.iter().map(ToString::to_string).collect(),
            )
        })
        .collect();
    assert_eq!(got, want);

    // Gates and high-risk items carry their wave in the preflight.
    let pre = &report["preflight"];
    let gate_waves: Vec<(String, u64)> = pre["operator_items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| {
            (
                g["id"].as_str().unwrap().to_string(),
                g["wave"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        gate_waves,
        [("OP-1".into(), 7), ("OP-2".into(), 10), ("OP-3".into(), 8)]
    );
    let risk_waves: Vec<u64> = pre["high_risk"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["wave"].as_u64().unwrap())
        .collect();
    assert_eq!(risk_waves, [4, 8, 9], "T-4, T-8, T-25");
}

#[test]
fn golden_plan_dry_run() {
    let w = world();
    let path = write_plan(&w, "plan.md", &golden());
    let before = counts(&w);

    let (code, report) = run_json(&w, &["plan", "import", path.to_str().unwrap()]);
    assert_eq!(code, 0);
    assert_eq!(report["applied"], false);
    assert_eq!(report["errors"], json!([]));
    assert_eq!(report["plan"]["id"], "PLAN-1");

    // Every item, in file order. The `### T-3: Title` example sits inside a
    // fence and is not an item (it would also be a duplicate).
    let items = ids(&report["items"]);
    assert_eq!(items.len(), 30);
    assert_eq!(items, golden_ids());

    let pre = &report["preflight"];
    // The golden file has no `checks:`, so it gets the new default (T-9).
    assert_eq!(pre["plan_checks"], json!(["operator"]));
    assert_eq!(pre["item_checks"], json!([]));
    assert_eq!(pre["custom_checks"], json!([]));
    assert_eq!(ids(&pre["operator_items"]), ["OP-1", "OP-2", "OP-3"]);

    // Everything after the cutover waits on OP-1, except T-27, which
    // depends on nothing.
    let at = items.iter().position(|i| i == "OP-1").unwrap();
    let mut after: Vec<String> = items[at + 1..]
        .iter()
        .filter(|i| *i != "T-27")
        .cloned()
        .collect();
    let mut waiting = ids(&pre["operator_items"][0]["waiting"]);
    after.sort();
    waiting.sort();
    assert_eq!(waiting, after);

    let risky: Vec<(String, String)> = pre["high_risk"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| {
            (
                h["id"].as_str().unwrap().to_string(),
                h["reason"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        risky,
        [
            (
                "T-4".to_string(),
                "readiness errors send agents to work that isn't ready (success measure 1)"
                    .to_string()
            ),
            (
                "T-8".to_string(),
                "re-import can overwrite started work".to_string()
            ),
            (
                "T-25".to_string(),
                "a wrong pass lets unverified work through as accepted".to_string()
            ),
        ]
    );
    assert!(
        pre["success_criteria"]
            .as_str()
            .unwrap()
            .starts_with("- Shogen tracks its own build")
    );

    // A dry run writes nothing.
    assert_eq!(counts(&w), before);

    let (code, text) = run(&w, &["plan", "import", path.to_str().unwrap()]);
    assert_eq!(code, 0);
    insta::assert_snapshot!(text);
}

const BAD: &str = "\
# Bad plan

```yaml
id: PLAN-4
tags: [x]
```

### T-1: Risky

```yaml
id: T-1
risk: high
checks: [code-review]
decisions: [D-1]
```

### T-2: Bad ref

```yaml
id: T-3
depends: [T-1@accepted, T-9]
priority: 1
```

### WP-7: Old style
";

#[test]
fn invalid_plan_reports_every_error_and_apply_refuses() {
    let w = world();
    let path = write_plan(&w, "bad.md", BAD);
    let path = path.to_str().unwrap();
    let before = counts(&w);

    let (code, report) = run_json(&w, &["plan", "import", path]);
    assert_eq!(code, 0, "a dry run is a report");
    insta::assert_json_snapshot!(report["errors"]);
    assert_eq!(report["warnings"][0]["code"], "not_an_item");

    let (code, err) = run_json(&w, &["plan", "import", path, "--apply"]);
    assert_eq!(code, 5);
    assert_eq!(err["error"]["code"], "plan_invalid");
    assert_eq!(err["error"]["details"]["errors"], report["errors"]);
    assert!(
        !err["error"]["message"]
            .as_str()
            .unwrap()
            .contains("shogen plan format"),
        "JSON error message stays clean: {err}"
    );
    assert_eq!(counts(&w), before);

    let (code, text) = run(&w, &["plan", "import", path]);
    assert_eq!(code, 0);
    assert!(text.contains("Fix the errors below before --apply."));
    assert!(text.contains("Errors (8)"), "{text}");
    assert!(
        text.contains(
            "Hint: run `shogen plan format` for the required structure, keys, and example."
        ),
        "{text}"
    );

    // Text-mode --apply also hints `shogen plan format` on stderr.
    let apply_text = w
        .shogen(&w.root())
        .env("SHOGEN_NOW", NOW)
        .args(["--project", "alpha", "plan", "import", path, "--apply"])
        .output()
        .unwrap();
    assert_eq!(apply_text.status.code(), Some(5));
    assert!(apply_text.stdout.is_empty());
    let stderr = String::from_utf8(apply_text.stderr).unwrap();
    assert!(
        stderr.contains("the plan has 8 validation error(s):"),
        "{stderr}"
    );
    assert!(
        stderr.contains(
            "Hint: run `shogen plan format` for the required structure, keys, and example."
        ),
        "{stderr}"
    );

    // Warnings alone do not trigger the validation-error hint.
    let warn_only = "# Warn only\n\n```yaml\nid: PLAN-5\n```\n\n\
        ### T-1: Good\n\n```yaml\nid: T-1\n```\n\n\
        ### WP-7: Ignored heading\n";
    let warn_path = write_plan(&w, "warn.md", warn_only);
    let (code, warn_text) = run(&w, &["plan", "import", warn_path.to_str().unwrap()]);
    assert_eq!(code, 0);
    assert!(warn_text.contains("No errors."), "{warn_text}");
    assert!(warn_text.contains("Warnings (1)"), "{warn_text}");
    assert!(!warn_text.contains("shogen plan format"), "{warn_text}");
}

#[test]
fn plan_containing_triage_is_rejected_as_unknown_key() {
    let w = world();
    let source = "# Old plan\n\n```yaml\nid: PLAN-1\n```\n\n\
        ### T-1: First\n\n```yaml\nid: T-1\ntriage: backlog\n```\n";
    let path = write_plan(&w, "triage.md", source);
    let path = path.to_str().unwrap();

    let (code, report) = run_json(&w, &["plan", "import", path]);
    assert_eq!(code, 0);
    assert_eq!(report["warnings"], json!([]));
    assert_eq!(report["errors"].as_array().unwrap().len(), 1);
    assert_eq!(report["errors"][0]["code"], "unknown_key");
    assert!(
        report["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("\"triage\" is not a item key"),
        "{report}"
    );

    let (code, err) = run_json(&w, &["plan", "import", path, "--apply"]);
    assert_eq!(code, 5);
    assert_eq!(err["error"]["code"], "plan_invalid");
}

const GATED: &str = "\
# Gated

```yaml
id: PLAN-2
```

## Success criteria

- It ships.

### T-10: First

```yaml
id: T-10
summary: \"before the gate\"
```

### OP-5: Sign off

```yaml
id: OP-5
depends: [T-10]
```

### T-11: After

```yaml
id: T-11
depends: [OP-5]
```

### T-12: Later

```yaml
id: T-12
depends: [T-11]
```

### T-13: Independent

```yaml
id: T-13
```

### T-14: Needs the standalone task

```yaml
id: T-14
depends: [T-1]
```
";

#[test]
fn operator_item_shows_its_waiting_items_and_needs_the_operator() {
    let w = world();
    run(&w, &["backlog", "add", "Standalone"]);
    let path = write_plan(&w, "gated.md", GATED);
    let path = path.to_str().unwrap();

    let (code, report) = run_json(&w, &["plan", "import", path]);
    assert_eq!(code, 0);
    let gates = &report["preflight"]["operator_items"];
    assert_eq!(ids(gates), ["OP-5"]);
    assert_eq!(gates[0]["title"], "Sign off");
    assert_eq!(ids(&gates[0]["waiting"]), ["T-11", "T-12"]);

    let before = counts(&w);
    let (code, err) = run_json_as(&w, Some("agent-1"), &["plan", "import", path, "--apply"]);
    assert_eq!(code, 4);
    assert_eq!(err["error"]["code"], "operator_only");
    assert!(err["error"]["message"].as_str().unwrap().contains("OP-5"));
    assert_eq!(counts(&w), before);
}

#[test]
fn plan_import_apply_rejects_non_operator_even_without_operator_items() {
    let w = world();
    let plain = "\
# Plain

```yaml
id: PLAN-3
```

### T-1: Task only

```yaml
id: T-1
```
";
    let path = write_plan(&w, "plain.md", plain);
    let path = path.to_str().unwrap();

    // Dry run stays open to non-operators.
    let before = counts(&w);
    let (code, dry) = run_json(&w, &["plan", "import", path, "--as", "agent-1"]);
    assert_eq!(code, 0, "{dry}");
    assert_eq!(dry["applied"], false);
    assert_eq!(counts(&w), before);

    // Apply fails with operator_only (exit 4) even with no OP-* items.
    let (code, err) = run_json(&w, &["plan", "import", path, "--apply", "--as", "agent-1"]);
    assert_eq!(code, 4, "{err}");
    assert_eq!(err["error"]["code"], "operator_only");
    assert_eq!(err["error"]["details"]["actor"], "agent-1");
    assert!(err["error"]["message"].as_str().unwrap().contains("PLAN-3"));
    assert_eq!(counts(&w), before);

    // Default operator succeeds.
    let (code, applied) = run_json(&w, &["plan", "import", path, "--apply"]);
    assert_eq!(code, 0, "{applied}");
    assert_eq!(applied["applied"], true);
    assert_eq!(applied["version"], 1);

    // Re-running --apply as a non-operator on an unchanged file is also refused.
    let (code, err) = run_json(&w, &["plan", "import", path, "--apply", "--as", "agent-1"]);
    assert_eq!(code, 4, "{err}");
    assert_eq!(err["error"]["code"], "operator_only");
}

#[test]
fn apply_is_immediately_ready() {
    let w = world();
    // T-1: a standalone backlog task, so T-14 waits on something not accepted.
    run(&w, &["backlog", "add", "Standalone"]);
    let path = write_plan(&w, "gated.md", GATED);
    let path_text = path.to_str().unwrap();

    // Dry run writes nothing.
    let before = counts(&w);
    let (code, dry) = run_json(&w, &["plan", "import", path_text]);
    assert_eq!(code, 0);
    assert_eq!(dry["applied"], false);
    assert_eq!(counts(&w), before);

    // Apply writes the plan directly as active; wave-0 items are immediately ready.
    let (code, text) = run(&w, &["plan", "import", path_text, "--apply"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("Imported as version 1."), "{text}");
    assert!(!text.contains("draft"), "{text}");
    assert!(!text.contains("plan activate"), "{text}");

    // Exactly the plan items with no unmet dependency.
    let (_, ready) = run_json(&w, &["ready"]);
    assert_eq!(ids(&ready["items"]), ["T-10", "T-13"]);

    // What was written.
    assert_eq!(
        w.scalar("SELECT COUNT(*) FROM items WHERE source_plan_version = 1"),
        6
    );
    assert_eq!(
        w.scalar("SELECT COUNT(*) FROM items WHERE source_plan_version IS NULL"),
        1
    );
    assert_eq!(
        w.scalar("SELECT COUNT(*) FROM edges WHERE type = 'plan' AND to_id = 'PLAN-2'"),
        6
    );
    assert_eq!(
        w.scalar("SELECT json_extract(attrs, '$.ord') FROM edges WHERE type = 'plan' AND from_id = 'T-13'"),
        5
    );
    assert_eq!(
        w.scalar("SELECT COUNT(*) FROM edges WHERE type = 'depends'"),
        4
    );
    assert_eq!(
        w.scalar("SELECT COUNT(*) FROM items WHERE kind = 'operator' AND id = 'OP-5'"),
        1
    );
    assert_eq!(w.scalar("SELECT COUNT(*) FROM plans"), 1);
    let stored_text: String = rusqlite::Connection::open(w.home.path().join("store.db"))
        .unwrap()
        .query_row(
            "SELECT source_text FROM plan_versions WHERE plan_id = 'PLAN-2'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stored_text, GATED);
    assert_eq!(w.event_kinds("alpha", "PLAN-2"), ["imported"]);
    assert_eq!(
        w.event_kinds("alpha", "T-14"),
        ["created", "edge_added", "edge_added"]
    );
    assert_eq!(w.event_kinds("alpha", "T-13"), ["created", "edge_added"]);

    // Counters moved past the literal IDs; plan items are owned by the plan.
    let (_, added) = run_json(&w, &["backlog", "add", "Next one"]);
    assert_eq!(added["item"]["id"], "T-15");
    let (code, err) = run_json(&w, &["edit", "T-10", "--title", "x"]);
    assert_eq!(
        (code, err["error"]["code"].clone()),
        (4, json!("plan_owned"))
    );

    // `plan activate` is removed: clap rejects it as an unknown subcommand.
    let (code, err) = run_json(&w, &["plan", "activate", "PLAN-2"]);
    assert_eq!((code, err["error"]["code"].clone()), (2, json!("usage")));

    // list and show.
    let (_, list) = run(&w, &["plan", "list"]);
    insta::assert_snapshot!("plan_list_text", list);
    let (_, show) = run_json(&w, &["plan", "show", "PLAN-2"]);
    insta::assert_json_snapshot!("plan_show_json", show);
    let (_, show) = run(&w, &["plan", "show", "PLAN-2"]);
    insta::assert_snapshot!("plan_show_text", show);
}

#[test]
fn import_of_a_missing_file_is_bad_path() {
    let w = world();
    let (code, err) = run_json(&w, &["plan", "import", "nope.md"]);
    assert_eq!((code, err["error"]["code"].clone()), (5, json!("bad_path")));
    let (_, list) = run(&w, &["plan", "list"]);
    assert_eq!(list.trim(), "No plans.");
}
