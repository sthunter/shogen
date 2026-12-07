//! CLI integration tests for `export <id|plan> --to <path>`.

mod common;

use std::path::Path;

use common::World;
use rusqlite::Connection;
use serde_json::{Value, json};

/// The fixed time every command runs at (debug builds honour SHOGEN_NOW).
const NOW: &str = "2026-12-06T12:00:00Z";

/// Every key the round trip must keep: plan checks, item checks (default and
/// overridden), dependencies on tasks and operator items, verify commands
/// (with characters YAML cares about), risk keys, summary, track, model and
/// triage.
const PLAN: &str = r#"# Export round trip

```yaml
id: PLAN-1
track: "core"
checks: [operator]
item_checks: [commit]
merge_target: "dev"
```

## Goal

Ship it: with "quotes", colons and a # sign.

## Constraints

- No network.

### T-1: Store

```yaml
id: T-1
summary: "The store: one SQLite file"
risk: high
risk_reason: "everything else reads it: a bad schema costs a migration"
verify: ["cargo test store", "printf '%s' 'a: #b'"]
model: advanced
track: "store"
```

Build the store.

#### Acceptance criteria

- It opens.

### T-2: Items

```yaml
id: T-2
depends: [T-1]
checks: [merged]
```

Items on top of the store.

### OP-1: Sign off

```yaml
id: OP-1
depends: [T-2]
triage: backlog
```

The operator looks it over.

### T-3: After sign-off

```yaml
id: T-3
depends: [T-1, OP-1]
checks: []
verify: ["true"]
model: lightweight
```

Last.
"#;

fn world(project: &str) -> World {
    let w = World::new();
    w.shogen(&w.root())
        .args(["project", "create", project])
        .assert()
        .success();
    w
}

/// Run in `project` at the fixed time. Returns (exit code, stdout with the
/// work dir shown as `[work]`).
fn run(w: &World, project: &str, args: &[&str]) -> (i32, String) {
    let out = w
        .shogen(&w.root())
        .env("SHOGEN_NOW", NOW)
        .args(["--project", project])
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout)
        .unwrap()
        .replace(w.root().to_str().unwrap(), "[work]");
    (out.status.code().unwrap(), text)
}

fn run_json(w: &World, project: &str, args: &[&str]) -> (i32, Value) {
    let mut full = vec!["--json"];
    full.extend_from_slice(args);
    let (code, text) = run(w, project, &full);
    let value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("not JSON: {text}"));
    (code, value)
}

/// A world with project `alpha` and PLAN-1 imported and activated.
fn source() -> World {
    let w = world("alpha");
    let path = w.root().join("plan.md");
    std::fs::write(&path, PLAN).unwrap();
    let path = path.to_str().unwrap();
    assert_eq!(run(&w, "alpha", &["plan", "import", path, "--apply"]).0, 0);
    assert_eq!(run(&w, "alpha", &["plan", "activate", "PLAN-1"]).0, 0);
    w
}

/// Rows of `sql`, each column read as text (NULL as `None`).
fn rows(w: &World, sql: &str) -> Vec<Vec<Option<String>>> {
    let conn = Connection::open(w.home.path().join("store.db")).unwrap();
    let mut stmt = conn.prepare(sql).unwrap();
    let n = stmt.column_count();
    stmt.query_map([], |row| {
        (0..n)
            .map(|i| {
                let value: rusqlite::types::Value = row.get(i)?;
                Ok(match value {
                    rusqlite::types::Value::Null => None,
                    rusqlite::types::Value::Integer(i) => Some(i.to_string()),
                    rusqlite::types::Value::Real(f) => Some(f.to_string()),
                    rusqlite::types::Value::Text(t) => Some(t),
                    rusqlite::types::Value::Blob(_) => Some("<blob>".to_string()),
                })
            })
            .collect()
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

/// What a plan import decides, without state, times or the project row.
fn planned_state(w: &World) -> [Vec<Vec<Option<String>>>; 3] {
    [
        rows(
            w,
            "SELECT id, title, checks, item_checks, merge_target, goal, constraints, \
             non_goals, success_criteria, track FROM plans ORDER BY id",
        ),
        rows(
            w,
            "SELECT id, kind, title, summary, spec, criteria, triage, checks, verify, \
             risk, risk_reason, track, model_class FROM items ORDER BY id",
        ),
        rows(
            w,
            "SELECT from_id, to_id, type, attrs FROM edges ORDER BY from_id, to_id, type",
        ),
    ]
}

#[test]
fn exported_plan_reimports_into_a_scratch_store_unchanged() {
    let src = source();
    // Work on one item, so the export is from a store with some history.
    assert_eq!(run(&src, "alpha", &["claim", "T-1"]).0, 0);

    let file = src.root().join("export.md");
    let (code, result) = run_json(
        &src,
        "alpha",
        &["export", "PLAN-1", "--to", file.to_str().unwrap()],
    );
    assert_eq!(code, 0);
    insta::assert_json_snapshot!("export_plan_json", result);
    let markdown = std::fs::read_to_string(&file).unwrap();
    assert!(markdown.starts_with(
        "> Snapshot of PLAN-1 from Shogen project alpha, as of 2026-12-06T12:00:00.000Z. \
         It is not kept up to date: current state lives in Shogen (`shogen plan show PLAN-1`).\n\n# Export round trip\n"
    ));
    assert_eq!(result["bytes"], json!(markdown.len()));

    // Import into a separate store: no problems, and the same plan, items,
    // edges, checks, verify commands and risk keys.
    let scratch = world("beta");
    let path = file.to_str().unwrap();
    let (code, report) = run_json(&scratch, "beta", &["plan", "import", path]);
    assert_eq!(code, 0);
    assert_eq!(
        (report["errors"].clone(), report["warnings"].clone()),
        (json!([]), json!([]))
    );
    assert_eq!(
        run(&scratch, "beta", &["plan", "import", path, "--apply"]).0,
        0
    );
    let expected = planned_state(&src);
    assert_eq!(expected[1].len(), 4, "every item was compared");
    assert_eq!(planned_state(&scratch), expected);
}

#[test]
fn item_export_is_its_context_under_the_snapshot_header() {
    let w = source();
    let file = w.root().join("t2.md");
    let (code, text) = run(&w, "alpha", &["export", "T-2", "--to", "t2.md"]);
    assert_eq!(code, 0);
    assert_eq!(
        text,
        "exported T-2 to [work]/t2.md (snapshot as of 2026-12-06T12:00:00.000Z)\n"
    );
    let (_, show) = run(&w, "alpha", &["show", "T-2"]);
    let header = "> Snapshot of T-2 from Shogen project alpha, as of 2026-12-06T12:00:00.000Z. \
                  It is not kept up to date: current state lives in Shogen (`shogen show T-2`).";
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        format!("{header}\n\n{show}")
    );
}

#[test]
fn export_replaces_an_existing_file() {
    let w = source();
    let file = w.root().join("op1.md");
    std::fs::write(&file, "old contents\n").unwrap();
    assert_eq!(run(&w, "alpha", &["export", "OP-1", "--to", "op1.md"]).0, 0);
    let written = std::fs::read_to_string(&file).unwrap();
    assert!(written.starts_with("> Snapshot of OP-1 "));
    assert!(!written.contains("old contents"));
}

#[test]
fn bad_targets_and_unknown_ids_write_nothing() {
    let w = source();
    let missing_dir = w.root().join("nope").join("x.md");
    let cases: [(&str, &Path, i32, &str); 4] = [
        ("T-1", &missing_dir, 5, "bad_path"),
        ("T-1", &w.root(), 5, "bad_path"),
        ("T-9", &w.root().join("t9.md"), 3, "item_not_found"),
        ("PLAN-7", &w.root().join("p7.md"), 3, "plan_not_found"),
    ];
    for (id, path, want_code, want_error) in cases {
        let (code, err) = run_json(&w, "alpha", &["export", id, "--to", path.to_str().unwrap()]);
        assert_eq!(
            (code, err["error"]["code"].clone()),
            (want_code, json!(want_error)),
            "{id} to {}",
            path.display()
        );
    }
    assert!(!w.root().join("nope").exists());
    assert!(!w.root().join("t9.md").exists());
    assert!(!w.root().join("p7.md").exists());
}
