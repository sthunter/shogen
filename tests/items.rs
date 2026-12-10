//! CLI integration tests for `add`, `edit`, `list` and `show --raw`.

mod common;

use common::World;
use serde_json::{Value, json};

/// Run a command for a project, with `--json`. Returns (exit code, stdout JSON).
fn run(w: &World, project: &str, args: &[&str]) -> (i32, Value) {
    let mut full = vec!["--project", project];
    full.extend_from_slice(args);
    w.json(&w.root(), &full)
}

/// A world with the given projects created.
fn world_with(projects: &[&str]) -> World {
    let w = World::new();
    for name in projects {
        w.shogen(&w.root())
            .args(["project", "create", name])
            .assert()
            .success();
    }
    w
}

fn events(w: &World) -> i64 {
    w.scalar("SELECT COUNT(*) FROM events")
}

/// Replace every `*_at` timestamp with a fixed string so snapshots are stable.
fn redact_times(v: &mut Value) {
    match v {
        Value::Object(map) => {
            for (key, value) in map.iter_mut() {
                if key.ends_with("_at") && value.is_string() {
                    *value = json!("[time]");
                } else {
                    redact_times(value);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(redact_times),
        _ => {}
    }
}

fn ids(list: &Value) -> Vec<String> {
    list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn add_creates_open_items_with_no_checks() {
    let w = world_with(&["alpha"]);
    let (code, task) = run(&w, "alpha", &["backlog", "add", "A task"]);
    assert_eq!(code, 0);
    assert_eq!(task["item"]["id"], "T-1");
    assert_eq!(task["item"]["kind"], "task");
    assert_eq!(task["item"]["state"], "open");
    assert_eq!(task["item"]["checks"], json!([]));
    assert_eq!(task["item"]["summary"], Value::Null);
    assert_eq!(task["item"]["risk"], Value::Null);

    let (_, op) = run(
        &w,
        "alpha",
        &["backlog", "add", "Cutover", "--kind", "operator"],
    );
    assert_eq!(op["item"]["id"], "OP-1");
    assert_eq!(op["item"]["kind"], "operator");
    assert_eq!(op["item"]["checks"], json!([]));

    // Removed fields are gone from the JSON.
    for key in [
        "review_mode",
        "acceptance_mode",
        "tags",
        "priority",
        "done_at",
        "locally_edited",
        "triage",
    ] {
        assert!(
            task["item"].get(key).is_none(),
            "{key} is still in the JSON"
        );
    }

    let (code, v) = run(&w, "alpha", &["backlog", "add", "   "]);
    assert_eq!(code, 5);
    assert_eq!(v["error"]["code"], "invalid_value");
}

#[test]
fn ids_allocate_per_project_and_prefix() {
    let w = world_with(&["alpha", "beta"]);
    let mut got = Vec::new();
    for (project, args) in [
        ("alpha", vec!["backlog", "add", "a"]),
        ("alpha", vec!["backlog", "add", "b"]),
        ("alpha", vec!["backlog", "add", "c", "--kind", "operator"]),
        ("beta", vec!["backlog", "add", "d"]),
        ("beta", vec!["backlog", "add", "e", "--kind", "operator"]),
        ("alpha", vec!["backlog", "add", "f", "--kind", "operator"]),
    ] {
        let (_, v) = run(&w, project, &args);
        got.push(v["item"]["id"].as_str().unwrap().to_string());
    }
    assert_eq!(got, ["T-1", "T-2", "OP-1", "T-1", "OP-1", "OP-2"]);
}

#[test]
fn literal_id_bumps_the_counter_past_it() {
    // Plan import (T-6) inserts literal IDs through the library; this is the
    // end-to-end check that the next `add` continues after them.
    let w = world_with(&["alpha"]);
    w.sql(
        "INSERT INTO items (project_id, id, kind, title, state, created_at, updated_at)
         VALUES ((SELECT id FROM projects WHERE name = 'alpha'), 'T-40', 'task', 'x',
                 'open', 't', 't');
         INSERT INTO id_counters (project_id, prefix, next)
         VALUES ((SELECT id FROM projects WHERE name = 'alpha'), 'T', 41);",
    );
    let (_, v) = run(&w, "alpha", &["backlog", "add", "next"]);
    assert_eq!(v["item"]["id"], "T-41");
}

#[test]
fn cycle_is_rejected_with_full_path() {
    let w = world_with(&["alpha"]);
    run(&w, "alpha", &["backlog", "add", "first"]); // T-1
    run(
        &w,
        "alpha",
        &["backlog", "add", "second", "--depends", "T-1"],
    ); // T-2
    run(
        &w,
        "alpha",
        &["backlog", "add", "third", "--depends", "T-2"],
    ); // T-3
    let before = events(&w);

    let (code, v) = run(&w, "alpha", &["edit", "T-1", "--add-depends", "T-3"]);
    assert_eq!(code, 5);
    assert_eq!(v["error"]["code"], "cycle");
    assert_eq!(
        v["error"]["details"]["path"],
        json!(["T-1", "T-3", "T-2", "T-1"])
    );
    assert_eq!(
        v["error"]["message"],
        "dependency cycle: T-1 → T-3 → T-2 → T-1"
    );
    assert_eq!(events(&w), before, "a rejected edit wrote events");
    insta::assert_json_snapshot!(v);

    let (code, v) = run(&w, "alpha", &["edit", "T-2", "--add-depends", "T-2"]);
    assert_eq!(code, 5);
    assert_eq!(v["error"]["code"], "self_edge");
}

#[test]
fn unknown_targets_are_rejected_and_nothing_is_written() {
    let w = world_with(&["alpha"]);
    run(&w, "alpha", &["backlog", "add", "first"]);
    let before = (events(&w), w.scalar("SELECT COUNT(*) FROM items"));

    let (code, v) = run(&w, "alpha", &["backlog", "add", "x", "--depends", "T-99"]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (5, Some("unknown_target"))
    );
    assert_eq!(v["error"]["details"]["id"], "T-99");

    let (code, v) = run(&w, "alpha", &["edit", "T-1", "--add-depends", "T-99"]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (5, Some("unknown_target"))
    );

    // The failed `add` rolled back its item, event and counter bump together.
    assert_eq!((events(&w), w.scalar("SELECT COUNT(*) FROM items")), before);
    let (_, v) = run(&w, "alpha", &["backlog", "add", "next"]);
    assert_eq!(v["item"]["id"], "T-2");
}

#[test]
fn edges_do_not_cross_projects() {
    let w = world_with(&["alpha", "beta"]);
    run(&w, "alpha", &["backlog", "add", "in alpha"]); // T-1
    run(&w, "beta", &["backlog", "add", "in beta one"]); // T-1
    run(&w, "beta", &["backlog", "add", "in beta two"]); // T-2
    run(&w, "beta", &["backlog", "add", "in beta three"]); // T-3

    // T-3 exists only in beta.
    let (code, v) = run(&w, "alpha", &["backlog", "add", "x", "--depends", "T-3"]);
    assert_eq!(code, 5);
    assert_eq!(v["error"]["code"], "unknown_target");
    let (code, v) = run(&w, "alpha", &["edit", "T-1", "--add-depends", "T-3"]);
    assert_eq!(code, 5);
    assert_eq!(v["error"]["code"], "unknown_target");
    // And an item of beta isn't visible from alpha at all.
    let (code, v) = run(&w, "alpha", &["edit", "T-3", "--title", "x"]);
    assert_eq!(code, 3);
    assert_eq!(v["error"]["code"], "item_not_found");
}

#[test]
fn events_written_per_command() {
    let w = world_with(&["alpha"]);
    // (what we do, events it should write)
    let steps: Vec<(Vec<&str>, i64)> = vec![
        (vec!["backlog", "add", "one"], 1), // created
        (vec!["backlog", "add", "two", "--depends", "T-1,T-1"], 2), // created + one edge (repeat is a no-op)
        (vec!["backlog", "add", "three", "--depends", "T-1,T-2"], 3), // created + 2 depends
        (vec!["edit", "T-3", "--title", "Three"], 1),               // edited
        (vec!["edit", "T-3", "--title", "Three"], 0),               // unchanged
        (vec!["edit", "T-3", "--summary", "x", "--track", "core"], 1), // one edited event for all fields
    ];
    for (args, want) in &steps {
        let before = events(&w);
        let (code, v) = run(&w, "alpha", args);
        assert_eq!(code, 0, "{args:?}: {v}");
        assert_eq!(events(&w) - before, *want, "{args:?}");
    }

    // Edge changes get their own events and no `edited` event.
    let before = events(&w);
    run(&w, "alpha", &["edit", "T-3", "--remove-depends", "T-1"]);
    assert_eq!(events(&w) - before, 1);
    let before = events(&w);
    run(&w, "alpha", &["edit", "T-3", "--remove-depends", "T-1"]); // already gone
    assert_eq!(events(&w) - before, 0);
    let before = events(&w);
    run(
        &w,
        "alpha",
        &[
            "edit",
            "T-3",
            "--add-depends",
            "T-1",
            "--title",
            "Three again",
        ],
    );
    assert_eq!(events(&w) - before, 2);

    assert_eq!(
        w.event_kinds("alpha", "T-3"),
        [
            "created",
            "edge_added",
            "edge_added",
            "edited",
            "edited",
            "edge_removed",
            "edge_added",
            "edited"
        ]
    );

    // Reads write nothing.
    let before = events(&w);
    run(&w, "alpha", &["list"]);
    run(&w, "alpha", &["show", "T-3", "--raw"]);
    assert_eq!(events(&w), before);
}

#[test]
fn edit_changing_nothing_writes_nothing() {
    let w = world_with(&["alpha"]);
    run(&w, "alpha", &["backlog", "add", "same", "--summary", "a"]);
    let updated = w.scalar("SELECT COUNT(*) FROM items WHERE updated_at = created_at");
    let before = events(&w);
    let (code, v) = run(
        &w,
        "alpha",
        &["edit", "T-1", "--title", "same", "--summary", "a"],
    );
    assert_eq!(code, 0);
    assert_eq!(v["changed"], false);
    assert_eq!(v["fields"], json!([]));
    assert_eq!(events(&w), before);
    assert_eq!(
        w.scalar("SELECT COUNT(*) FROM items WHERE updated_at = created_at"),
        updated
    );

    let (code, v) = run(&w, "alpha", &["edit", "T-1"]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (2, Some("nothing_to_edit"))
    );
}

#[test]
fn edit_updates_fields_and_dependencies() {
    let w = world_with(&["alpha"]);
    run(&w, "alpha", &["backlog", "add", "dep"]); // T-1
    run(&w, "alpha", &["backlog", "add", "dep2"]); // T-2
    run(
        &w,
        "alpha",
        &[
            "backlog",
            "add",
            "main",
            "--summary",
            "old",
            "--track",
            "core",
        ],
    ); // T-3

    let (code, v) = run(
        &w,
        "alpha",
        &[
            "edit",
            "T-3",
            "--summary",
            "new",
            "--track",
            "",
            "--model",
            "advanced",
            "--add-depends",
            "T-1,T-2",
        ],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["fields"], json!(["summary", "track", "model"]));
    assert_eq!(v["depends_added"], json!(["T-1", "T-2"]));

    let (_, raw) = run(&w, "alpha", &["show", "T-3", "--raw"]);
    assert_eq!(raw["item"]["summary"], "new");
    assert_eq!(raw["item"]["track"], Value::Null);
    assert_eq!(raw["item"]["model"], "advanced");
    assert_eq!(raw["edges_out"].as_array().unwrap().len(), 2);

    // An empty summary clears it.
    let (code, v) = run(&w, "alpha", &["edit", "T-3", "--summary", ""]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["fields"], json!(["summary"]));
    let (_, raw) = run(&w, "alpha", &["show", "T-3", "--raw"]);
    assert_eq!(raw["item"]["summary"], Value::Null);

    // Adding an existing dependency again does nothing.
    let (code, v) = run(&w, "alpha", &["edit", "T-3", "--add-depends", "T-1"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["changed"], false);

    // Removing and adding in one edit works (removals run first).
    let (code, v) = run(
        &w,
        "alpha",
        &[
            "edit",
            "T-3",
            "--remove-depends",
            "T-1",
            "--add-depends",
            "T-1",
        ],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["depends_removed"], json!(["T-1"]));
    assert_eq!(v["depends_added"], json!(["T-1"]));
}

#[test]
fn edit_refuses_items_that_came_from_a_plan() {
    let w = world_with(&["alpha"]);
    run(&w, "alpha", &["backlog", "add", "from a plan"]); // T-1
    run(&w, "alpha", &["backlog", "add", "by hand"]); // T-2
    // Plan import (T-6) will set source_plan_version; do it by hand here.
    w.sql("UPDATE items SET source_plan_version = 1 WHERE id = 'T-1'");
    let events_before = events(&w);
    let updated_before = w.scalar("SELECT COUNT(*) FROM items WHERE updated_at = created_at");

    for args in [
        vec!["edit", "T-1", "--title", "changed"],
        vec!["edit", "T-1", "--summary", "changed"],
        vec!["edit", "T-1", "--add-depends", "T-2"],
    ] {
        let (code, v) = run(&w, "alpha", &args);
        assert_eq!(
            (code, v["error"]["code"].as_str()),
            (4, Some("plan_owned")),
            "{args:?}"
        );
        assert_eq!(v["error"]["details"]["id"], "T-1");
    }
    insta::assert_json_snapshot!(run(&w, "alpha", &["edit", "T-1", "--title", "x"]).1);
    assert_eq!(events(&w), events_before, "a refused edit wrote events");
    assert_eq!(
        w.scalar("SELECT COUNT(*) FROM items WHERE updated_at = created_at"),
        updated_before
    );
    assert_eq!(w.scalar("SELECT COUNT(*) FROM edges"), 0);

    // Items made with `add` still edit as before.
    let (code, v) = run(&w, "alpha", &["edit", "T-2", "--title", "changed"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["changed"], true);
}

#[test]
fn dependency_refs_are_bare_ids() {
    let w = world_with(&["alpha"]);
    run(&w, "alpha", &["backlog", "add", "upstream"]); // T-1

    for text in ["T-1@accepted", "T-1@done", "T-1@", "WP-1"] {
        let (code, v) = run(&w, "alpha", &["backlog", "add", "x", "--depends", text]);
        assert_eq!(
            (code, v["error"]["code"].as_str()),
            (2, Some("bad_ref")),
            "{text}"
        );
        let (code, v) = run(&w, "alpha", &["edit", "T-1", "--add-depends", text]);
        assert_eq!(
            (code, v["error"]["code"].as_str()),
            (2, Some("bad_ref")),
            "{text}"
        );
    }
    assert_eq!(
        w.scalar("SELECT COUNT(*) FROM items"),
        1,
        "a rejected add left an item"
    );

    let (code, v) = run(&w, "alpha", &["backlog", "add", "x", "--depends", "T-1"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["depends"], json!(["T-1"]));
    let (_, raw) = run(&w, "alpha", &["show", "T-2", "--raw"]);
    assert_eq!(raw["edges_out"][0]["type"], "depends");
    assert_eq!(raw["edges_out"][0]["attrs"], json!({}));
    assert_eq!(
        w.scalar("SELECT COUNT(*) FROM edges WHERE type = 'depends' AND attrs = '{}'"),
        1
    );
    assert_eq!(
        w.scalar(
            "SELECT COUNT(*) FROM events WHERE kind = 'edge_added' AND payload LIKE '%until%'"
        ),
        0
    );
}

#[test]
fn removed_flags_are_usage_errors() {
    let w = world_with(&["alpha"]);
    run(&w, "alpha", &["backlog", "add", "one"]); // T-1
    for args in [
        vec!["backlog", "add", "x", "--kind", "wp"],
        vec!["backlog", "add", "x", "--kind", "todo"],
        vec!["backlog", "add", "x", "--plan", "PLAN-1"],
        vec!["backlog", "add", "x", "--priority", "1"],
        vec!["backlog", "add", "x", "--tag", "x"],
        vec!["edit", "T-1", "--priority", "1"],
        vec!["edit", "T-1", "--tag", "x"],
        vec!["edit", "T-1", "--untag", "x"],
        vec!["list", "--tag", "x"],
        vec!["list", "--triage", "ready"],
        vec!["list", "--triage", "shaping"],
    ] {
        let (code, v) = run(&w, "alpha", &args);
        assert_eq!(
            (code, v["error"]["code"].as_str()),
            (2, Some("usage")),
            "{args:?}"
        );
    }
    assert_eq!(w.scalar("SELECT COUNT(*) FROM items"), 1);
}

#[test]
fn summaries_are_stored_shown_and_checked() {
    let w = world_with(&["alpha"]);
    let (code, v) = run(
        &w,
        "alpha",
        &["backlog", "add", "x", "--summary", "one line"],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["item"]["summary"], "one line");
    let (_, raw) = run(&w, "alpha", &["show", "T-1", "--raw"]);
    assert_eq!(raw["item"]["summary"], "one line");
    let (_, list) = run(&w, "alpha", &["list"]);
    assert_eq!(list["items"][0]["summary"], "one line");

    // Text output shows the summary in place of the title.
    let out = w
        .shogen(&w.root())
        .args(["--project", "alpha", "list"])
        .output()
        .unwrap();
    assert!(String::from_utf8(out.stdout).unwrap().contains("one line"));

    // 120 characters is fine, 121 and newlines are `usage` errors that write nothing.
    let events_before = events(&w);
    let (code, _) = run(
        &w,
        "alpha",
        &["backlog", "add", "y", "--summary", &"é".repeat(120)],
    );
    assert_eq!(code, 0);
    let events_before = events_before + 1;
    for text in ["x".repeat(121).as_str(), "two\nlines"] {
        let (code, v) = run(&w, "alpha", &["backlog", "add", "z", "--summary", text]);
        assert_eq!((code, v["error"]["code"].as_str()), (2, Some("usage")));
        let (code, v) = run(&w, "alpha", &["edit", "T-1", "--summary", text]);
        assert_eq!((code, v["error"]["code"].as_str()), (2, Some("usage")));
    }
    assert_eq!(events(&w), events_before);
    assert_eq!(w.scalar("SELECT COUNT(*) FROM items"), 2);
}

#[test]
fn list_text_fits_summaries_to_the_terminal_width() {
    let w = world_with(&["alpha"]);
    run(
        &w,
        "alpha",
        &[
            "backlog",
            "add",
            "title",
            "--summary",
            "a summary that is far too long to fit on a narrow terminal line",
        ],
    );
    run(&w, "alpha", &["backlog", "add", "no summary here"]);
    let text = |columns: &str| {
        let out = w
            .shogen(&w.root())
            .env("COLUMNS", columns)
            .args(["--project", "alpha", "list"])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    let narrow = text("50");
    assert!(narrow.lines().all(|l| l.chars().count() <= 50), "{narrow}");
    assert!(narrow.contains("a summary that"), "{narrow}");
    assert!(!narrow.contains("title"), "{narrow}");
    assert!(narrow.contains('…'), "{narrow}");
    insta::assert_snapshot!(narrow);
    let wide = text("200");
    assert!(wide.contains("far too long to fit on a narrow terminal line"));
    assert!(!wide.contains('…'));
}

#[test]
fn operator_items_are_for_the_operator() {
    let w = world_with(&["alpha"]);
    let (code, v) = run(
        &w,
        "alpha",
        &["backlog", "add", "Cutover", "--kind", "operator"],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["item"]["kind"], "operator");
    assert_eq!(v["item"]["id"], "OP-1");
    assert_eq!(w.event_kinds("alpha", "OP-1"), ["created"]);

    let run_as = |session: &str, extra: &[&str]| {
        let mut args = vec![
            "--project",
            "alpha",
            "backlog",
            "add",
            "Gate",
            "--kind",
            "operator",
        ];
        args.extend_from_slice(extra);
        let out = w
            .shogen(&w.root())
            .env("SHOGEN_SESSION", session)
            .arg("--json")
            .args(args)
            .output()
            .unwrap();
        (
            out.status.code().unwrap(),
            serde_json::from_slice::<Value>(&out.stdout).unwrap(),
        )
    };
    let events_before = events(&w);
    let (code, v) = run_as("agent-7", &[]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (4, Some("operator_only"))
    );
    assert_eq!(v["error"]["details"]["actor"], "agent-7");
    let (code, v) = run_as("operator", &["--as", "agent-7"]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (4, Some("operator_only")),
        "{v}"
    );
    assert_eq!(events(&w), events_before);
    assert_eq!(w.scalar("SELECT COUNT(*) FROM items"), 1);

    // `--as operator` is the operator, even inside a session.
    let (code, v) = run_as("agent-7", &["--as", "operator"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["item"]["id"], "OP-2");

    // Agents can still add tasks.
    let out = w
        .shogen(&w.root())
        .env("SHOGEN_SESSION", "agent-7")
        .args(["--project", "alpha", "backlog", "add", "task"])
        .output()
        .unwrap();
    assert!(out.status.success());
}

#[test]
fn list_filters_compose() {
    let w = world_with(&["alpha"]);
    w.sql(
        "INSERT INTO plans (project_id, id, title, created_at, updated_at)
         VALUES ((SELECT id FROM projects WHERE name = 'alpha'), 'PLAN-1', 'p', 't', 't');",
    );
    run(
        &w,
        "alpha",
        &[
            "backlog", "add", "one", "--track", "core", "--model", "standard",
        ],
    ); // T-1
    run(
        &w,
        "alpha",
        &[
            "backlog", "add", "two", "--track", "core", "--model", "advanced",
        ],
    ); // T-2
    run(
        &w,
        "alpha",
        &[
            "backlog", "add", "three", "--kind", "operator", "--track", "site",
        ],
    ); // OP-1
    run(&w, "alpha", &["backlog", "add", "four"]); // T-3
    w.sql(
        "UPDATE items SET state = 'done' WHERE id = 'T-2';
         INSERT INTO edges (project_id, from_id, to_id, type, attrs, created_at)
         VALUES
           ((SELECT id FROM projects WHERE name = 'alpha'), 'T-1', 'PLAN-1', 'plan', '{\"ord\":1}', 't'),
           ((SELECT id FROM projects WHERE name = 'alpha'), 'OP-1', 'PLAN-1', 'plan', '{\"ord\":2}', 't');",
    );

    let list = |args: &[&str]| {
        let mut full = vec!["list"];
        full.extend_from_slice(args);
        let (code, v) = run(&w, "alpha", &full);
        assert_eq!(code, 0, "{args:?}: {v}");
        ids(&v)
    };
    assert_eq!(list(&[]), ["T-1", "T-2", "T-3", "OP-1"]);
    assert_eq!(list(&["--state", "done"]), ["T-2"]);
    assert_eq!(list(&["--track", "core"]), ["T-1", "T-2"]);
    assert_eq!(list(&["--model", "advanced"]), ["T-2"]);
    assert_eq!(list(&["--plan", "PLAN-1"]), ["T-1", "OP-1"]);
    assert_eq!(
        list(&["--plan", "PLAN-1", "--state", "done"]),
        Vec::<String>::new()
    );
    assert_eq!(list(&["--plan", "PLAN-2"]), Vec::<String>::new());
    assert_eq!(
        list(&[
            "--state", "open", "--plan", "PLAN-1", "--track", "core", "--model", "standard"
        ]),
        ["T-1"]
    );

    // A bad filter value is a usage error from clap, with the allowed names.
    let (code, v) = run(&w, "alpha", &["list", "--state", "nope"]);
    assert_eq!(code, 2);
    assert_eq!(v["error"]["code"], "usage");
}

#[test]
fn list_text_is_a_compact_table() {
    let w = world_with(&["alpha"]);
    run(&w, "alpha", &["backlog", "add", "short", "--track", "core"]);
    run(
        &w,
        "alpha",
        &[
            "backlog",
            "add",
            "a much longer title",
            "--kind",
            "operator",
        ],
    );
    run(&w, "alpha", &["backlog", "add", "third"]);
    let out = w
        .shogen(&w.root())
        .args(["--project", "alpha", "list"])
        .output()
        .unwrap();
    insta::assert_snapshot!(String::from_utf8(out.stdout).unwrap());

    let w = world_with(&["empty"]);
    let out = w
        .shogen(&w.root())
        .args(["--project", "empty", "list"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "no items\n");
}

#[test]
fn show_raw_json_snapshot() {
    let w = world_with(&["alpha"]);
    w.sql(
        "INSERT INTO plans (project_id, id, title, created_at, updated_at)
         VALUES ((SELECT id FROM projects WHERE name = 'alpha'), 'PLAN-1', 'p', 't', 't');",
    );
    run(&w, "alpha", &["backlog", "add", "upstream"]); // T-1
    run(
        &w,
        "alpha",
        &[
            "backlog",
            "add",
            "The task",
            "--spec",
            "Spec text.",
            "--criteria",
            "- first\n- second",
            "--depends",
            "T-1",
            "--track",
            "core",
            "--summary",
            "One line about it",
            "--model",
            "standard",
        ],
    ); // T-2
    w.sql(
        "INSERT INTO edges (project_id, from_id, to_id, type, attrs, created_at)
         VALUES ((SELECT id FROM projects WHERE name = 'alpha'), 'T-2', 'PLAN-1', 'plan', '{\"ord\":1}', 't');",
    );
    run(
        &w,
        "alpha",
        &["backlog", "add", "downstream", "--depends", "T-2"],
    ); // T-3

    let (code, mut v) = run(&w, "alpha", &["show", "T-2", "--raw"]);
    assert_eq!(code, 0);
    redact_times(&mut v);
    insta::assert_json_snapshot!(v);

    let out = w
        .shogen(&w.root())
        .args(["--project", "alpha", "show", "T-2", "--raw"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("T-2  The task"), "{text}");
    assert!(text.contains("summary: One line about it"), "{text}");
    assert!(text.contains("depends T-1\n"), "{text}");
    assert!(text.contains("depends T-3"), "{text}");
}

#[test]
fn show_and_edit_report_bad_input_with_the_right_codes() {
    let w = world_with(&["alpha"]);
    run(&w, "alpha", &["backlog", "add", "one"]);

    let (code, v) = run(&w, "alpha", &["show", "T-9", "--raw"]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (3, Some("item_not_found"))
    );
    let (code, v) = run(&w, "alpha", &["show", "nonsense", "--raw"]);
    assert_eq!((code, v["error"]["code"].as_str()), (2, Some("bad_ref")));
    let (code, v) = run(
        &w,
        "alpha",
        &["edit", "T-1", "--add-depends", "T-2@someday"],
    );
    assert_eq!((code, v["error"]["code"].as_str()), (2, Some("bad_ref")));
    // Plain `show` is the context slice (T-7), with the same not-found code.
    let (code, v) = run(&w, "alpha", &["show", "T-1"]);
    assert_eq!((code, v["id"].as_str()), (0, Some("T-1")));
    let (code, v) = run(&w, "alpha", &["show", "T-9"]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (3, Some("item_not_found"))
    );
    // --raw and --independent are different views; asking for both is a usage error.
    let (code, v) = run(&w, "alpha", &["show", "T-1", "--raw", "--independent"]);
    assert_eq!((code, v["error"]["code"].as_str()), (2, Some("usage")));
}

#[test]
fn spec_and_criteria_can_come_from_stdin() {
    let w = world_with(&["alpha"]);
    let out = w
        .shogen(&w.root())
        .args([
            "--json",
            "--project",
            "alpha",
            "backlog",
            "add",
            "from stdin",
            "--spec",
            "-",
        ])
        .write_stdin("line one\nline two\n")
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["item"]["spec"], "line one\nline two");

    let out = w
        .shogen(&w.root())
        .args([
            "--json",
            "--project",
            "alpha",
            "edit",
            "T-1",
            "--criteria",
            "-",
        ])
        .write_stdin("- done when done\n")
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["fields"], json!(["criteria"]));

    // stdin can only be read once.
    let out = w
        .shogen(&w.root())
        .args([
            "--json",
            "--project",
            "alpha",
            "backlog",
            "add",
            "both",
            "--spec",
            "-",
            "--criteria",
            "-",
        ])
        .write_stdin("x")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["error"]["code"], "usage");
}

#[test]
fn actor_comes_from_as_then_session_then_operator() {
    let w = world_with(&["alpha"]);
    let actor = |w: &World, id: &str| -> String {
        w.scalar(&format!(
            "SELECT COUNT(*) FROM events WHERE subject_id = '{id}'"
        ));
        let conn = rusqlite::Connection::open(w.home.path().join("store.db")).unwrap();
        conn.query_row(
            "SELECT actor FROM events WHERE subject_id = ?1 ORDER BY id LIMIT 1",
            [id],
            |r| r.get(0),
        )
        .unwrap()
    };
    run(&w, "alpha", &["backlog", "add", "default actor"]);
    assert_eq!(actor(&w, "T-1"), "operator");

    run(&w, "alpha", &["backlog", "add", "named", "--as", "agent-7"]);
    assert_eq!(actor(&w, "T-2"), "agent-7");

    w.shogen(&w.root())
        .env("SHOGEN_SESSION", "session-3")
        .args(["--project", "alpha", "backlog", "add", "from session"])
        .assert()
        .success();
    assert_eq!(actor(&w, "T-3"), "session-3");

    w.shogen(&w.root())
        .env("SHOGEN_SESSION", "session-3")
        .args([
            "--project",
            "alpha",
            "backlog",
            "add",
            "flag wins",
            "--as",
            "flag",
        ])
        .assert()
        .success();
    assert_eq!(actor(&w, "T-4"), "flag");
}

/// The text of `shogen --project <p> <args>` at a fixed terminal width.
fn text_at(w: &World, project: &str, columns: &str, args: &[&str]) -> String {
    let out = w
        .shogen(&w.root())
        .env("COLUMNS", columns)
        .args(["--project", project])
        .args(args)
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn from_attaches_an_item_and_show_lists_both_ends() {
    let w = world_with(&["alpha"]);
    run(&w, "alpha", &["backlog", "add", "origin"]);
    let (code, v) = run(
        &w,
        "alpha",
        &["backlog", "add", "idea one", "--from", "T-1"],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["from"], "T-1");
    run(
        &w,
        "alpha",
        &["backlog", "add", "idea two", "--from", "T-1"],
    );
    run(&w, "alpha", &["backlog", "add", "loose"]);

    let origin = text_at(&w, "alpha", "80", &["show", "T-1"]);
    assert!(origin.contains("Spawned: T-2, T-3"), "{origin}");
    let spawn = text_at(&w, "alpha", "80", &["show", "T-2"]);
    assert!(spawn.contains("From: T-1"), "{spawn}");
    assert!(!spawn.contains("Spawned:"), "{spawn}");
    let loose = text_at(&w, "alpha", "80", &["show", "T-4"]);
    assert!(
        !loose.contains("From:") && !loose.contains("Spawned:"),
        "{loose}"
    );
    let (_, sliced) = run(&w, "alpha", &["show", "T-2"]);
    assert_eq!(sliced["sections"][0]["from"], "T-1");

    assert_eq!(w.event_kinds("alpha", "T-2"), ["created", "edge_added"]);

    // Unknown and self targets are refused, and write nothing.
    let before = events(&w);
    let (code, v) = run(&w, "alpha", &["backlog", "add", "bad", "--from", "T-99"]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (5, Some("unknown_target"))
    );
    let (code, v) = run(&w, "alpha", &["edit", "T-1", "--from", "T-1"]);
    assert_eq!((code, v["error"]["code"].as_str()), (5, Some("self_edge")));
    assert_eq!(events(&w), before);
}

#[test]
fn edit_from_replaces_clears_and_never_affects_readiness() {
    let w = world_with(&["alpha"]);
    for title in ["a", "b", "c"] {
        run(&w, "alpha", &["backlog", "add", title]);
    }
    let (code, v) = run(&w, "alpha", &["edit", "T-3", "--from", "T-1"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["from_set"], "T-1");
    // One `from` per item: a second one replaces the first.
    let (_, v) = run(&w, "alpha", &["edit", "T-3", "--from", "T-2"]);
    assert_eq!(
        (&v["from_set"], &v["from_removed"]),
        (&json!("T-2"), &json!("T-1"))
    );
    // The same value again changes nothing.
    let (_, v) = run(&w, "alpha", &["edit", "T-3", "--from", "T-2"]);
    assert_eq!(v["changed"], false);
    assert!(text_at(&w, "alpha", "80", &["show", "T-2"]).contains("Spawned: T-3"));
    // An empty value removes it.
    let (_, v) = run(&w, "alpha", &["edit", "T-3", "--from", ""]);
    assert_eq!(
        (&v["from_set"], &v["from_removed"]),
        (&json!(null), &json!("T-2"))
    );
    assert!(!text_at(&w, "alpha", "80", &["show", "T-3"]).contains("From:"));
    assert_eq!(
        w.scalar("SELECT COUNT(*) FROM edges WHERE type = 'from'"),
        0
    );

    // Attached items stay ready, in the same order, whatever they came from.
    let (_, before) = run(&w, "alpha", &["ready"]);
    run(&w, "alpha", &["edit", "T-1", "--from", "T-3"]);
    run(&w, "alpha", &["edit", "T-2", "--from", "T-1"]);
    let (_, after) = run(&w, "alpha", &["ready"]);
    assert_eq!(before, after);
}

#[test]
fn edit_from_works_on_plan_items_but_nothing_else_does() {
    let w = world_with(&["alpha"]);
    run(&w, "alpha", &["backlog", "add", "origin"]);
    run(&w, "alpha", &["backlog", "add", "from a plan"]);
    w.sql("UPDATE items SET source_plan_version = 1 WHERE id = 'T-2'");
    let (code, v) = run(&w, "alpha", &["edit", "T-2", "--from", "T-1"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["from_set"], "T-1");
    let (code, v) = run(
        &w,
        "alpha",
        &["edit", "T-2", "--from", "T-1", "--title", "x"],
    );
    assert_eq!((code, v["error"]["code"].as_str()), (4, Some("plan_owned")));
}

#[test]
fn backlog_lists_one_line_per_item_with_needs_and_origin() {
    let w = world_with(&["alpha"]);
    run(&w, "alpha", &["backlog", "add", "Plain title"]);
    run(
        &w,
        "alpha",
        &[
            "backlog",
            "add",
            "Verify check",
            "--summary",
            "Shogen runs each declared command and records the result",
            "--depends",
            "T-1",
            "--from",
            "T-1",
        ],
    );
    run(
        &w,
        "alpha",
        &["backlog", "add", "Third", "--depends", "T-1,T-2"],
    );

    let text = text_at(&w, "alpha", "80", &["backlog"]);
    insta::assert_snapshot!("backlog_text", text);
    let narrow = text_at(&w, "alpha", "40", &["backlog"]);
    assert!(narrow.contains('…'), "{narrow}");
    assert!(narrow.contains("needs T-1"), "{narrow}");
    insta::assert_snapshot!("backlog_text_narrow", narrow);

    let (code, v) = run(&w, "alpha", &["backlog"]);
    assert_eq!(code, 0, "{v}");
    insta::assert_json_snapshot!("backlog_json", v);

    // Accepted dependencies drop out of `needs`.
    w.sql("UPDATE items SET state = 'done' WHERE id = 'T-1'");
    let (_, v) = run(&w, "alpha", &["backlog"]);
    assert_eq!(v["items"][1]["needs"], json!(["T-2"]));
    // Nothing in the backlog once all standalone items are no longer open.
    w.sql("UPDATE items SET state = 'done'");
    assert_eq!(
        text_at(&w, "alpha", "80", &["backlog"]).trim(),
        "The backlog is empty."
    );
}

#[test]
fn item_type_round_trips_through_add_edit_list_and_show_raw() {
    let w = world_with(&["alpha"]);
    let (code, added) = run(
        &w,
        "alpha",
        &["backlog", "add", "Fix leak", "--type", "  fix  "],
    );
    assert_eq!(code, 0, "{added}");
    assert_eq!(added["item"]["type"], "fix");

    let (code, blank) = run(
        &w,
        "alpha",
        &["backlog", "add", "Blank type", "--type", "   "],
    );
    assert_eq!(code, 0, "{blank}");
    assert_eq!(blank["item"]["type"], Value::Null);

    // `list --type` filters by exact match and `list --json` includes `"type"`.
    let (_, all) = run(&w, "alpha", &["list"]);
    assert_eq!(all["items"][0]["type"], "fix");
    assert_eq!(all["items"][1]["type"], Value::Null);

    let (_, filtered) = run(&w, "alpha", &["list", "--type", "fix"]);
    assert_eq!(ids(&filtered), ["T-1"]);

    // `edit --type` updates and records `"type"` in changed fields; empty clears it.
    let (code, edited) = run(&w, "alpha", &["edit", "T-1", "--type", "chore"]);
    assert_eq!(code, 0, "{edited}");
    assert_eq!(edited["changed"], true);
    assert_eq!(edited["fields"], json!(["type"]));

    let (_, raw) = run(&w, "alpha", &["show", "T-1", "--raw"]);
    assert_eq!(raw["item"]["type"], "chore");
    let raw_text = text_at(&w, "alpha", "80", &["show", "T-1", "--raw"]);
    assert!(raw_text.contains("type: chore"), "{raw_text}");

    let (code, cleared) = run(&w, "alpha", &["edit", "T-1", "--type", ""]);
    assert_eq!(code, 0, "{cleared}");
    assert_eq!(cleared["changed"], true);
    assert_eq!(cleared["fields"], json!(["type"]));

    let (_, raw_after) = run(&w, "alpha", &["show", "T-1", "--raw"]);
    assert_eq!(raw_after["item"]["type"], Value::Null);
}
