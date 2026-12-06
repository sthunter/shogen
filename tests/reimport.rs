//! CLI integration tests for re-import (`plan import` of a plan that
//! already exists) and `plan export`.

mod common;

use std::path::PathBuf;

use common::World;
use serde_json::{Value, json};

/// The fixed time every command runs at (debug builds honour SHOGEN_NOW).
const NOW: &str = "2026-11-28T12:00:00Z";

fn world() -> World {
    let w = World::new();
    w.shogen(&w.root())
        .args(["project", "create", "alpha"])
        .assert()
        .success();
    w
}

fn write_plan(w: &World, name: &str, text: &str) -> String {
    let path: PathBuf = w.root().join(name);
    std::fs::write(&path, text).unwrap();
    path.to_str().unwrap().to_string()
}

/// Run in project `alpha` at the fixed time, as `actor` (the operator when
/// `None`). Returns (exit code, stdout with the work dir shown as `[work]`).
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

fn run_json(w: &World, args: &[&str]) -> (i32, Value) {
    let mut full = vec!["--json"];
    full.extend_from_slice(args);
    let (code, text) = run(w, &full);
    let value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("not JSON: {text}"));
    (code, value)
}

/// Row counts that any write would change.
fn counts(w: &World) -> [i64; 6] {
    [
        "plans",
        "plan_versions",
        "items",
        "edges",
        "events",
        "id_counters",
    ]
    .map(|t| w.scalar(&format!("SELECT COUNT(*) FROM {t}")))
}

fn text_of(w: &World, sql: &str) -> String {
    let conn = rusqlite::Connection::open(w.home.path().join("store.db")).unwrap();
    conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

/// `(id, change, fields)` for every item in a report's diff.
fn changes(report: &Value) -> Vec<(String, String, Vec<String>)> {
    report["diff"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["id"].as_str().unwrap().to_string(),
                c["change"].as_str().unwrap().to_string(),
                c["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|f| f.as_str().unwrap().to_string())
                    .collect(),
            )
        })
        .collect()
}

fn change(id: &str, case: &str, fields: &[&str]) -> (String, String, Vec<String>) {
    (
        id.to_string(),
        case.to_string(),
        fields.iter().map(ToString::to_string).collect(),
    )
}

fn codes(problems: &Value) -> Vec<String> {
    problems
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            p.as_str()
                .map_or_else(|| p["code"].as_str().unwrap().to_string(), str::to_string)
        })
        .collect()
}

const V1: &str = "\
# Demo

```yaml
id: PLAN-1
```

## Goal

Ship it.

### T-1: First

```yaml
id: T-1
```

One.

### T-2: Second

```yaml
id: T-2
depends: [T-1]
```

Two.

### T-3: Third

```yaml
id: T-3
depends: [T-2]
```

Three.

### T-4: Fourth

```yaml
id: T-4
```

Four.
";

/// Revises V1: T-1 (started by then) and T-2 change, T-3 is unchanged but
/// says backlog, T-4 is gone, and three new items arrive, one depending on
/// another and one an operator item.
const V2: &str = "\
# Demo

```yaml
id: PLAN-1
base: 1
```

## Goal

Ship it.

### T-1: First

```yaml
id: T-1
```

One, revised.

### T-2: Second

```yaml
id: T-2
depends: [T-1, new-1]
```

Two, revised.

### new-1: Added one

```yaml
id: new-1
```

New one.

### new-2: Added two

```yaml
id: new-2
depends: [new-1]
```

New two.

### new-3: Sign off

```yaml
id: new-3
kind: operator
depends: [new-2]
```

### T-3: Third

```yaml
id: T-3
depends: [T-2]
triage: backlog
```

Three.
";

/// V1 imported and active, with T-1 claimed (started).
fn started_world() -> World {
    let w = world();
    let v1 = write_plan(&w, "v1.md", V1);
    assert_eq!(run(&w, &["plan", "import", &v1, "--apply"]).0, 0);
    assert_eq!(run(&w, &["plan", "activate", "PLAN-1"]).0, 0);
    assert_eq!(run_as(&w, Some("agent-1"), &["claim", "T-1"]).0, 0);
    w
}

#[test]
fn reimport_diff_names_every_case_and_apply_follows_it() {
    let w = started_world();
    let v2 = write_plan(&w, "v2.md", V2);

    // The dry run: preflight and diff, nothing written.
    let before = counts(&w);
    let (code, report) = run_json(&w, &["plan", "import", &v2]);
    assert_eq!(code, 0);
    assert_eq!(report["errors"], json!([]));
    assert_eq!(report["applied"], false);
    assert_eq!(report["latest_version"], 1);
    assert_eq!(
        changes(&report),
        [
            change("T-1", "pending_revision", &["spec"]),
            change("T-2", "updated", &["spec", "depends"]),
            change("T-5", "added", &[]),
            change("T-6", "added", &[]),
            change("OP-1", "added", &[]),
            change("T-4", "orphaned", &[]),
        ]
    );
    let diff = &report["diff"];
    assert_eq!(
        (
            diff["version"].clone(),
            diff["base"].clone(),
            diff["unchanged"].clone()
        ),
        (json!(2), json!(1), json!(1))
    );
    assert_eq!(diff["items"][0]["state"], "in_progress");
    assert_eq!(diff["header"], json!([]));
    assert_eq!(
        report["new_ids"],
        json!([
            {"key": "new-1", "id": "T-5"},
            {"key": "new-2", "id": "T-6"},
            {"key": "new-3", "id": "OP-1"},
        ])
    );
    // T-3's triage stays the store's.
    assert_eq!(codes(&report["warnings"]), ["triage_kept"]);
    assert_eq!(counts(&w), before);
    let (_, text) = run(&w, &["plan", "import", &v2]);
    insta::assert_snapshot!("reimport_dry_run_text", text);

    // Apply writes exactly that.
    let (code, applied) = run_json(&w, &["plan", "import", &v2, "--apply"]);
    assert_eq!(code, 0);
    assert_eq!(
        (applied["applied"].clone(), applied["version"].clone()),
        (json!(true), json!(2))
    );
    assert_eq!(applied["new_ids"], report["new_ids"]);
    assert_eq!(w.scalar("SELECT COUNT(*) FROM plan_versions"), 2);

    // Started T-1 is not overwritten: still v1's text, a revision pending.
    assert_eq!(
        text_of(&w, "SELECT spec FROM items WHERE id = 'T-1'"),
        "One."
    );
    assert_eq!(
        w.scalar("SELECT source_plan_version FROM items WHERE id = 'T-1'"),
        1
    );
    assert!(
        w.event_kinds("alpha", "T-1")
            .contains(&"revision_pending".to_string())
    );
    let (_, status) = run_json(&w, &["status"]);
    assert_eq!(
        status["needs_you"]["pending_revisions"],
        json!([{
            "id": "T-1", "kind": "task", "title": "First", "summary": null,
            "plan": "PLAN-1", "version": 2, "fields": ["spec"],
        }])
    );
    // show and prompt carry it too, so the agent working T-1 sees it.
    let (_, shown) = run_json(&w, &["show", "T-1"]);
    assert_eq!(
        shown["sections"][0]["pending_revision"],
        json!({"plan": "PLAN-1", "version": 2, "fields": ["spec"]})
    );
    let line = "Revision pending: PLAN-1 v2 changes spec.";
    for verb in ["show", "prompt"] {
        let (code, text) = run(&w, &[verb, "T-1"]);
        assert_eq!(code, 0);
        assert!(text.contains(line), "{verb}: {text}");
    }

    // Open T-2 is updated in place, depends included.
    assert_eq!(
        text_of(&w, "SELECT spec FROM items WHERE id = 'T-2'"),
        "Two, revised."
    );
    assert_eq!(
        w.scalar("SELECT source_plan_version FROM items WHERE id = 'T-2'"),
        2
    );
    assert_eq!(
        w.scalar("SELECT COUNT(*) FROM edges WHERE type = 'depends' AND from_id = 'T-2'"),
        2
    );
    // Unchanged T-3 now comes from v2, still triaged ready.
    assert_eq!(
        w.scalar("SELECT source_plan_version FROM items WHERE id = 'T-3'"),
        2
    );
    assert_eq!(
        text_of(&w, "SELECT triage FROM items WHERE id = 'T-3'"),
        "ready"
    );

    // T-4 is kept, orphaned, and blocked.
    assert_eq!(w.scalar("SELECT COUNT(*) FROM items WHERE id = 'T-4'"), 1);
    assert_eq!(
        w.scalar(
            "SELECT json_extract(attrs, '$.orphaned') FROM edges WHERE type = 'plan' AND from_id = 'T-4'"
        ),
        2
    );
    let (_, shown) = run_json(&w, &["show", "T-4"]);
    let readiness = shown["sections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == "readiness")
        .unwrap();
    assert_eq!(readiness["ready"], false);
    assert!(
        readiness["preconditions"]
            .as_array()
            .unwrap()
            .contains(&json!({"ok": false, "text": "removed from plan PLAN-1 in v2"}))
    );

    // New items, with the dependency between two of them.
    assert_eq!(
        text_of(&w, "SELECT kind FROM items WHERE id = 'OP-1'"),
        "operator"
    );
    for (from, to) in [("T-6", "T-5"), ("OP-1", "T-6"), ("T-2", "T-5")] {
        assert_eq!(
            w.scalar(&format!(
                "SELECT COUNT(*) FROM edges WHERE type = 'depends' AND from_id = '{from}' AND to_id = '{to}'"
            )),
            1,
            "{from} -> {to}"
        );
    }
    let (_, show) = run(&w, &["plan", "show", "PLAN-1"]);
    insta::assert_snapshot!("reimport_plan_show_text", show);
}

/// Review finding #36: an unchanged file is the stored version. No base
/// checks, no provisional IDs: the report shows the plan as stored.
#[test]
fn unchanged_revision_reports_the_stored_plan() {
    let w = started_world();
    let v2 = write_plan(&w, "v2.md", V2);
    assert_eq!(run(&w, &["plan", "import", &v2, "--apply"]).0, 0);
    let (code, report) = run_json(&w, &["plan", "import", &v2]);
    assert_eq!(code, 0);
    assert_eq!(report["unchanged"], true);
    assert_eq!(
        (
            report["errors"].clone(),
            report["warnings"].clone(),
            report["stale_base"].clone(),
            report["new_ids"].clone()
        ),
        (json!([]), json!([]), json!(null), json!([]))
    );
    let items: Vec<&str> = report["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(items, ["T-1", "T-2", "T-5", "T-6", "OP-1", "T-3"]);
}

/// Review finding #34: waves come from the graph the import leaves.
#[test]
fn reimport_waves_follow_the_resulting_graph() {
    let waves = |report: &Value| -> Vec<(u64, Vec<String>)> {
        report["waves"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| {
                (
                    w["wave"].as_u64().unwrap(),
                    w["items"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|i| i.as_str().unwrap().to_string())
                        .collect(),
                )
            })
            .collect()
    };
    let wave = |n: u64, ids: &[&str]| (n, ids.iter().map(ToString::to_string).collect());
    // Open items: T-1 and T-2 swap their edge; the stored T-2 -> T-1 is gone.
    let w = world();
    let v1 = write_plan(&w, "v1.md", V1);
    assert_eq!(run(&w, &["plan", "import", &v1, "--apply"]).0, 0);
    let swapped = V1
        .replace("id: PLAN-1\n", "id: PLAN-1\nbase: 1\n")
        .replace("id: T-1\n", "id: T-1\ndepends: [T-2]\n")
        .replace("id: T-2\ndepends: [T-1]\n", "id: T-2\n");
    let swapped = write_plan(&w, "swapped.md", &swapped);
    let (_, report) = run_json(&w, &["plan", "import", &swapped]);
    assert_eq!(report["errors"], json!([]));
    assert_eq!(
        waves(&report),
        [wave(0, &["T-2", "T-4"]), wave(1, &["T-1", "T-3"])]
    );

    // Started T-1: its new depends are only a pending revision.
    let w = started_world();
    let pending = V1
        .replace("id: PLAN-1\n", "id: PLAN-1\nbase: 1\n")
        .replace("id: T-1\n", "id: T-1\ndepends: [T-4]\n");
    let pending = write_plan(&w, "pending.md", &pending);
    let (_, report) = run_json(&w, &["plan", "import", &pending]);
    assert_eq!(
        changes(&report),
        [change("T-1", "pending_revision", &["depends"])]
    );
    assert_eq!(
        waves(&report),
        [
            wave(0, &["T-1", "T-4"]),
            wave(1, &["T-2"]),
            wave(2, &["T-3"])
        ]
    );
}

/// Review finding #35: a revision isn't pending once its item is orphaned,
/// and restoring the item with its stored text names the withdrawal.
#[test]
fn orphaning_clears_a_pending_revision_and_restoring_withdraws_it() {
    let w = started_world();
    let v2 = write_plan(&w, "v2.md", V2);
    assert_eq!(run(&w, &["plan", "import", &v2, "--apply"]).0, 0);
    // The export has the allocated IDs, and T-1 as stored ("One.").
    let (_, exported) = run(&w, &["plan", "export", "PLAN-1"]);
    let t1 = "### T-1: First\n\n```yaml\nid: T-1\n```\n\nOne.\n\n";
    assert!(exported.contains(t1), "{exported}");

    let v3 = write_plan(&w, "v3.md", &exported.replace(t1, ""));
    let (code, report) = run_json(&w, &["plan", "import", &v3, "--apply"]);
    assert_eq!(code, 0);
    assert_eq!(changes(&report), [change("T-1", "orphaned", &[])]);
    let (_, status) = run_json(&w, &["status"]);
    assert_eq!(status["needs_you"]["pending_revisions"], json!([]));

    // Back with its stored text: restored, and revision v2 withdrawn.
    let v4 = write_plan(&w, "v4.md", &exported.replace("base: 2", "base: 3"));
    let (code, report) = run_json(&w, &["plan", "import", &v4, "--apply"]);
    assert_eq!(code, 0);
    assert_eq!(report["warnings"], json!([]));
    assert_eq!(changes(&report), [change("T-1", "restored", &["spec"])]);
    assert_eq!(report["diff"]["items"][0]["withdrawn"], 2);
    assert!(
        w.event_kinds("alpha", "T-1")
            .contains(&"revision_withdrawn".to_string())
    );
    assert_eq!(
        w.scalar("SELECT source_plan_version FROM items WHERE id = 'T-1'"),
        4
    );
    let (_, text) = run(&w, &["plan", "import", &v4]);
    assert!(text.contains("Unchanged: the file matches v4."), "{text}");
}

#[test]
fn unchanged_file_writes_nothing() {
    let w = started_world();
    let v1 = write_plan(&w, "v1.md", V1);
    let before = counts(&w);
    for args in [
        vec!["plan", "import", &v1],
        vec!["plan", "import", &v1, "--apply"],
    ] {
        let (code, report) = run_json(&w, &args);
        assert_eq!(code, 0, "{args:?}");
        assert_eq!(
            (
                report["unchanged"].clone(),
                report["applied"].clone(),
                report["version"].clone()
            ),
            (json!(true), json!(false), json!(null)),
            "{args:?}"
        );
        assert_eq!(report["diff"], json!(null));
    }
    assert_eq!(counts(&w), before);
    let (_, text) = run(&w, &["plan", "import", &v1, "--apply"]);
    assert!(
        text.contains("Unchanged: the file matches v1. Nothing written."),
        "{text}"
    );
}

#[test]
fn stale_base_warns_and_names_the_versions_in_between() {
    let w = started_world();
    let v2 = write_plan(&w, "v2.md", V2);
    assert_eq!(run(&w, &["plan", "import", &v2, "--apply"]).0, 0);

    // V1 again, declaring base 1: written before v2.
    let stale = write_plan(
        &w,
        "stale.md",
        &V1.replace("id: PLAN-1\n", "id: PLAN-1\nbase: 1\n"),
    );
    let (code, report) = run_json(&w, &["plan", "import", &stale]);
    assert_eq!(code, 0);
    assert_eq!(report["errors"], json!([]));
    assert_eq!(codes(&report["warnings"]), ["stale_base"]);
    let message = report["warnings"][0]["message"].as_str().unwrap();
    assert!(
        message.contains("base is v1, but the latest version is v2")
            && message.contains(
                "v2: added T-5, T-6, OP-1; updated T-2; pending revision T-1; orphaned T-4"
            ),
        "{message}"
    );
    assert_eq!(
        report["stale_base"],
        json!({
            "base": 1,
            "latest": 2,
            "versions": [{
                "version": 2,
                "changes": {
                    "header": [], "added": ["T-5", "T-6", "OP-1"], "updated": ["T-2"],
                    "pending_revision": ["T-1"], "orphaned": ["T-4"], "restored": [],
                    "revision_withdrawn": [],
                },
            }],
        })
    );
    // The diff shows what applying it would undo, T-1's pending revision
    // included (the old text matches the started item as stored).
    assert_eq!(
        changes(&report),
        [
            change("T-1", "revision_withdrawn", &["spec"]),
            change("T-2", "updated", &["spec", "depends"]),
            change("T-4", "restored", &[]),
            change("T-5", "orphaned", &[]),
            change("T-6", "orphaned", &[]),
            change("OP-1", "orphaned", &[]),
        ]
    );
}

#[test]
fn base_rules_and_restoring_an_orphan() {
    let w = world();
    let v1 = write_plan(&w, "v1.md", V1);
    assert_eq!(run(&w, &["plan", "import", &v1, "--apply"]).0, 0);
    let without_t4 = V1.split("### T-4").next().unwrap().to_string();

    // No base: a warning, treated as written against the latest.
    let no_base = write_plan(&w, "no_base.md", &without_t4);
    let (code, report) = run_json(&w, &["plan", "import", &no_base, "--apply"]);
    assert_eq!(code, 0);
    assert_eq!(codes(&report["warnings"]), ["no_base"]);
    assert_eq!(report["diff"]["base"], 1);
    assert_eq!(changes(&report), [change("T-4", "orphaned", &[])]);

    // A base past the latest version is an error, and apply refuses it.
    let ahead = write_plan(
        &w,
        "ahead.md",
        &V1.replace("id: PLAN-1\n", "id: PLAN-1\nbase: 9\n"),
    );
    let (_, report) = run_json(&w, &["plan", "import", &ahead]);
    assert_eq!(codes(&report["errors"]), ["base_unknown"]);
    let before = counts(&w);
    let (code, err) = run_json(&w, &["plan", "import", &ahead, "--apply"]);
    assert_eq!(
        (code, err["error"]["code"].clone()),
        (5, json!("plan_invalid"))
    );
    assert_eq!(counts(&w), before);

    // T-4 back in the file: restored, and no longer orphaned.
    let back = write_plan(
        &w,
        "back.md",
        &V1.replace("id: PLAN-1\n", "id: PLAN-1\nbase: 2\n"),
    );
    let (code, report) = run_json(&w, &["plan", "import", &back, "--apply"]);
    assert_eq!(code, 0);
    assert_eq!(report["warnings"], json!([]));
    assert_eq!(changes(&report), [change("T-4", "restored", &[])]);
    assert_eq!(
        w.scalar(
            "SELECT json_extract(attrs, '$.orphaned') IS NULL FROM edges WHERE type = 'plan' AND from_id = 'T-4'"
        ),
        1
    );
    assert_eq!(
        w.event_kinds("alpha", "T-4"),
        [
            "created",
            "edge_added",
            "orphaned",
            "edge_updated",
            "restored",
            "edge_updated"
        ]
    );
}

#[test]
fn export_reimports_cleanly_after_new_keys() {
    let w = started_world();
    let v2 = write_plan(&w, "v2.md", V2);
    assert_eq!(run(&w, &["plan", "import", &v2, "--apply"]).0, 0);

    let (code, markdown) = run(&w, &["plan", "export", "PLAN-1"]);
    assert_eq!(code, 0);
    insta::assert_snapshot!("export_after_new_keys", markdown);
    assert!(!markdown.contains("new-"), "allocated IDs, not keys");
    let (_, json_export) = run_json(&w, &["plan", "export", "PLAN-1"]);
    assert_eq!(
        (json_export["plan"].clone(), json_export["version"].clone()),
        (json!("PLAN-1"), json!(2))
    );
    assert_eq!(
        json_export["markdown"].as_str().unwrap().trim_end(),
        markdown.trim_end()
    );

    // A dry run of the export: no errors, no warnings, and it matches the
    // store, apart from T-1's pending revision, which it names.
    let exported = write_plan(&w, "exported.md", &markdown);
    let (code, report) = run_json(&w, &["plan", "import", &exported]);
    assert_eq!(code, 0);
    assert_eq!(report["errors"], json!([]));
    assert_eq!(report["warnings"], json!([]));
    assert_eq!(report["diff"]["header"], json!([]));
    assert_eq!(
        changes(&report),
        [change("T-1", "revision_withdrawn", &["spec"])]
    );
    assert_eq!(report["diff"]["items"][0]["withdrawn"], 2);
    assert_eq!(report["diff"]["unchanged"], 5);

    // Applying it clears the pending revision; a second export is the same
    // apart from the base and the note.
    assert_eq!(run(&w, &["plan", "import", &exported, "--apply"]).0, 0);
    let (_, status) = run_json(&w, &["status"]);
    assert_eq!(status["needs_you"]["pending_revisions"], json!([]));
    let (_, again) = run(&w, &["plan", "export", "PLAN-1"]);
    assert!(again.contains("base: 3"));
    assert!(!again.contains("Pending revisions"));
    let again_file = write_plan(&w, "again.md", &again);
    let (_, report) = run_json(&w, &["plan", "import", &again_file]);
    assert_eq!(
        (
            report["errors"].clone(),
            report["warnings"].clone(),
            report["diff"]["items"].clone()
        ),
        (json!([]), json!([]), json!([]))
    );
}

#[test]
fn export_of_an_unknown_plan_is_not_found() {
    let w = world();
    let (code, err) = run_json(&w, &["plan", "export", "PLAN-7"]);
    assert_eq!(
        (code, err["error"]["code"].clone()),
        (3, json!("plan_not_found"))
    );
}
