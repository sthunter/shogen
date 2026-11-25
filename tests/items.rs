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
fn add_creates_open_untriaged_items_with_kind_defaults() {
    let w = world_with(&["alpha"]);
    let (code, todo) = run(&w, "alpha", &["add", "A todo"]);
    assert_eq!(code, 0);
    assert_eq!(todo["item"]["id"], "T-1");
    assert_eq!(todo["item"]["state"], "open");
    assert_eq!(todo["item"]["triage"], "untriaged");
    assert_eq!(todo["item"]["review_mode"], "none");
    assert_eq!(todo["item"]["acceptance_mode"], "none");

    let (_, wp) = run(&w, "alpha", &["add", "A package", "--kind", "wp"]);
    assert_eq!(wp["item"]["id"], "WP-1");
    assert_eq!(wp["item"]["review_mode"], "agent+operator");
    assert_eq!(wp["item"]["acceptance_mode"], "operator");

    let (code, v) = run(&w, "alpha", &["add", "   "]);
    assert_eq!(code, 5);
    assert_eq!(v["error"]["code"], "invalid_value");
}

#[test]
fn ids_allocate_per_project_and_prefix() {
    let w = world_with(&["alpha", "beta"]);
    let mut got = Vec::new();
    for (project, args) in [
        ("alpha", vec!["add", "a"]),
        ("alpha", vec!["add", "b"]),
        ("alpha", vec!["add", "c", "--kind", "wp"]),
        ("beta", vec!["add", "d"]),
        ("beta", vec!["add", "e", "--kind", "wp"]),
        ("alpha", vec!["add", "f", "--kind", "wp"]),
    ] {
        let (_, v) = run(&w, project, &args);
        got.push(v["item"]["id"].as_str().unwrap().to_string());
    }
    assert_eq!(got, ["T-1", "T-2", "WP-1", "T-1", "WP-1", "WP-2"]);
}

#[test]
fn literal_id_bumps_the_counter_past_it() {
    // Plan import (WP-6) inserts literal IDs through the library; this is the
    // end-to-end check that the next `add` continues after them.
    let w = world_with(&["alpha"]);
    w.sql(
        "INSERT INTO items (project_id, id, kind, title, state, triage, review_mode, acceptance_mode,
                            created_at, updated_at)
         VALUES ((SELECT id FROM projects WHERE name = 'alpha'), 'WP-40', 'work_package', 'x',
                 'open', 'ready', 'none', 'none', 't', 't');
         INSERT INTO id_counters (project_id, prefix, next)
         VALUES ((SELECT id FROM projects WHERE name = 'alpha'), 'WP', 41);",
    );
    let (_, v) = run(&w, "alpha", &["add", "next", "--kind", "wp"]);
    assert_eq!(v["item"]["id"], "WP-41");
}

#[test]
fn cycle_is_rejected_with_full_path() {
    let w = world_with(&["alpha"]);
    run(&w, "alpha", &["add", "first", "--kind", "wp"]); // WP-1
    run(
        &w,
        "alpha",
        &["add", "second", "--kind", "wp", "--depends", "WP-1"],
    ); // WP-2
    run(
        &w,
        "alpha",
        &["add", "third", "--kind", "wp", "--depends", "WP-2"],
    ); // WP-3
    let before = events(&w);

    let (code, v) = run(&w, "alpha", &["edit", "WP-1", "--add-depends", "WP-3"]);
    assert_eq!(code, 5);
    assert_eq!(v["error"]["code"], "cycle");
    assert_eq!(
        v["error"]["details"]["path"],
        json!(["WP-1", "WP-3", "WP-2", "WP-1"])
    );
    assert_eq!(
        v["error"]["message"],
        "dependency cycle: WP-1 → WP-3 → WP-2 → WP-1"
    );
    assert_eq!(events(&w), before, "a rejected edit wrote events");
    insta::assert_json_snapshot!(v);

    let (code, v) = run(&w, "alpha", &["edit", "WP-2", "--add-depends", "WP-2"]);
    assert_eq!(code, 5);
    assert_eq!(v["error"]["code"], "self_edge");
}

#[test]
fn unknown_targets_are_rejected_and_nothing_is_written() {
    let w = world_with(&["alpha"]);
    run(&w, "alpha", &["add", "first"]);
    let before = (events(&w), w.scalar("SELECT COUNT(*) FROM items"));

    let (code, v) = run(&w, "alpha", &["add", "x", "--depends", "WP-99"]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (5, Some("unknown_target"))
    );
    assert_eq!(v["error"]["details"]["id"], "WP-99");

    let (code, v) = run(&w, "alpha", &["add", "x", "--plan", "PLAN-1"]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (5, Some("unknown_target"))
    );

    let (code, v) = run(&w, "alpha", &["edit", "T-1", "--add-depends", "WP-99"]);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (5, Some("unknown_target"))
    );

    // The failed `add` rolled back its item, event and counter bump together.
    assert_eq!((events(&w), w.scalar("SELECT COUNT(*) FROM items")), before);
    let (_, v) = run(&w, "alpha", &["add", "next"]);
    assert_eq!(v["item"]["id"], "T-2");
}

#[test]
fn edges_do_not_cross_projects() {
    let w = world_with(&["alpha", "beta"]);
    run(&w, "alpha", &["add", "in alpha"]); // T-1
    run(&w, "beta", &["add", "in beta one"]); // T-1
    run(&w, "beta", &["add", "in beta two"]); // T-2
    run(&w, "beta", &["add", "in beta three"]); // T-3

    // T-3 exists only in beta.
    let (code, v) = run(&w, "alpha", &["add", "x", "--depends", "T-3"]);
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
fn plan_edges_get_increasing_positions() {
    let w = world_with(&["alpha"]);
    w.sql(
        "INSERT INTO plans (project_id, id, title, status, created_at, updated_at)
         VALUES ((SELECT id FROM projects WHERE name = 'alpha'), 'PLAN-1', 'p', 'draft', 't', 't');",
    );
    let (_, one) = run(&w, "alpha", &["add", "one", "--plan", "PLAN-1"]);
    let (_, two) = run(&w, "alpha", &["add", "two", "--plan", "PLAN-1"]);
    assert_eq!(one["plan"], json!({"id": "PLAN-1", "ord": 1}));
    assert_eq!(two["plan"], json!({"id": "PLAN-1", "ord": 2}));

    let (_, raw) = run(&w, "alpha", &["show", "T-2", "--raw"]);
    assert_eq!(raw["edges_out"][0]["type"], "plan");
    assert_eq!(raw["edges_out"][0]["attrs"], json!({"ord": 2}));
    let (code, v) = run(&w, "alpha", &["add", "bad", "--plan", "WP-1"]);
    assert_eq!((code, v["error"]["code"].as_str()), (2, Some("bad_ref")));
}

#[test]
fn events_written_per_command() {
    let w = world_with(&["alpha"]);
    w.sql(
        "INSERT INTO plans (project_id, id, title, status, created_at, updated_at)
         VALUES ((SELECT id FROM projects WHERE name = 'alpha'), 'PLAN-1', 'p', 'draft', 't', 't');",
    );
    // (what we do, events it should write)
    let steps: Vec<(Vec<&str>, i64)> = vec![
        (vec!["add", "one"], 1),                              // created
        (vec!["add", "two", "--depends", "T-1,T-1@done"], 2), // created + one edge (repeat is a no-op)
        (
            vec![
                "add",
                "three",
                "--depends",
                "T-1,T-2@accepted",
                "--plan",
                "PLAN-1",
            ],
            4,
        ), // created + 2 depends + plan
        (vec!["edit", "T-3", "--title", "Three"], 1),         // edited
        (vec!["edit", "T-3", "--title", "Three"], 0),         // unchanged
        (
            vec![
                "edit",
                "T-3",
                "--tag",
                "x",
                "--priority",
                "5",
                "--track",
                "core",
            ],
            1,
        ), // one edited event for all fields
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
    run(&w, "alpha", &["add", "same", "--tag", "a"]);
    let updated = w.scalar("SELECT COUNT(*) FROM items WHERE updated_at = created_at");
    let before = events(&w);
    let (code, v) = run(
        &w,
        "alpha",
        &[
            "edit",
            "T-1",
            "--title",
            "same",
            "--tag",
            "a",
            "--priority",
            "0",
        ],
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
fn edit_updates_fields_tags_and_dependencies() {
    let w = world_with(&["alpha"]);
    run(&w, "alpha", &["add", "dep"]); // T-1
    run(&w, "alpha", &["add", "dep2"]); // T-2
    run(
        &w,
        "alpha",
        &["add", "main", "--tag", "a", "--tag", "b", "--track", "core"],
    ); // T-3

    let (code, v) = run(
        &w,
        "alpha",
        &[
            "edit",
            "T-3",
            "--untag",
            "a",
            "--tag",
            "c",
            "--track",
            "",
            "--model",
            "advanced",
            "--add-depends",
            "T-1,T-2@accepted",
        ],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["fields"], json!(["track", "tags", "model"]));
    assert_eq!(v["depends_added"], json!(["T-1", "T-2@accepted"]));

    let (_, raw) = run(&w, "alpha", &["show", "T-3", "--raw"]);
    assert_eq!(raw["item"]["tags"], json!(["b", "c"]));
    assert_eq!(raw["item"]["track"], Value::Null);
    assert_eq!(raw["item"]["model"], "advanced");
    assert_eq!(raw["edges_out"].as_array().unwrap().len(), 2);

    // Same edge, different `until`: refused rather than silently changed.
    let (code, v) = run(
        &w,
        "alpha",
        &["edit", "T-3", "--add-depends", "T-1@accepted"],
    );
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (5, Some("edge_exists"))
    );

    // Swapping a dependency in one edit works (removals run first).
    let (code, v) = run(
        &w,
        "alpha",
        &[
            "edit",
            "T-3",
            "--remove-depends",
            "T-1",
            "--add-depends",
            "T-1@accepted",
        ],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["depends_removed"], json!(["T-1"]));
    assert_eq!(v["depends_added"], json!(["T-1@accepted"]));
}

#[test]
fn editing_an_item_that_came_from_a_plan_sets_locally_edited() {
    let w = world_with(&["alpha"]);
    run(&w, "alpha", &["add", "from a plan"]); // T-1
    run(&w, "alpha", &["add", "by hand"]); // T-2
    run(&w, "alpha", &["add", "dep"]); // T-3
    // Plan import (WP-6) will set source_plan_version; do it by hand here.
    w.sql("UPDATE items SET source_plan_version = 1 WHERE id = 'T-1'");

    run(&w, "alpha", &["edit", "T-1", "--title", "changed"]);
    run(&w, "alpha", &["edit", "T-2", "--title", "changed"]);
    let (_, one) = run(&w, "alpha", &["show", "T-1", "--raw"]);
    let (_, two) = run(&w, "alpha", &["show", "T-2", "--raw"]);
    assert_eq!(one["item"]["locally_edited"], true);
    assert_eq!(two["item"]["locally_edited"], false);

    // A dependency-only edit counts too, and a no-op doesn't.
    w.sql("UPDATE items SET source_plan_version = 1, locally_edited = 0 WHERE id = 'T-3'");
    run(&w, "alpha", &["edit", "T-3", "--title", "dep"]);
    let (_, three) = run(&w, "alpha", &["show", "T-3", "--raw"]);
    assert_eq!(three["item"]["locally_edited"], false);
    run(&w, "alpha", &["edit", "T-3", "--add-depends", "T-2"]);
    let (_, three) = run(&w, "alpha", &["show", "T-3", "--raw"]);
    assert_eq!(three["item"]["locally_edited"], true);
}

#[test]
fn list_filters_compose() {
    let w = world_with(&["alpha"]);
    w.sql(
        "INSERT INTO plans (project_id, id, title, status, created_at, updated_at)
         VALUES ((SELECT id FROM projects WHERE name = 'alpha'), 'PLAN-1', 'p', 'draft', 't', 't');",
    );
    run(
        &w,
        "alpha",
        &[
            "add", "one", "--track", "core", "--tag", "a", "--tag", "b", "--model", "standard",
            "--plan", "PLAN-1",
        ],
    ); // T-1
    run(
        &w,
        "alpha",
        &[
            "add", "two", "--track", "core", "--tag", "a", "--model", "advanced",
        ],
    ); // T-2
    run(
        &w,
        "alpha",
        &[
            "add", "three", "--kind", "wp", "--track", "site", "--tag", "b", "--plan", "PLAN-1",
        ],
    ); // WP-1
    run(&w, "alpha", &["add", "four"]); // T-3
    w.sql(
        "UPDATE items SET state = 'done', triage = 'ready' WHERE id = 'T-2';
         UPDATE items SET triage = 'ready' WHERE id = 'T-1';
         UPDATE items SET triage = 'backlog' WHERE id = 'WP-1';",
    );

    let list = |args: &[&str]| {
        let mut full = vec!["list"];
        full.extend_from_slice(args);
        let (code, v) = run(&w, "alpha", &full);
        assert_eq!(code, 0, "{args:?}: {v}");
        ids(&v)
    };
    assert_eq!(list(&[]), ["WP-1", "T-1", "T-2", "T-3"]);
    assert_eq!(list(&["--state", "done"]), ["T-2"]);
    assert_eq!(list(&["--triage", "ready"]), ["T-1", "T-2"]);
    assert_eq!(list(&["--state", "open", "--triage", "ready"]), ["T-1"]);
    assert_eq!(list(&["--track", "core"]), ["T-1", "T-2"]);
    assert_eq!(list(&["--tag", "a"]), ["T-1", "T-2"]);
    assert_eq!(list(&["--tag", "a", "--tag", "b"]), ["T-1"]);
    assert_eq!(list(&["--model", "advanced"]), ["T-2"]);
    assert_eq!(list(&["--plan", "PLAN-1"]), ["WP-1", "T-1"]);
    assert_eq!(
        list(&["--plan", "PLAN-1", "--tag", "b", "--triage", "backlog"]),
        ["WP-1"]
    );
    assert_eq!(
        list(&["--plan", "PLAN-1", "--state", "done"]),
        Vec::<String>::new()
    );
    assert_eq!(list(&["--plan", "PLAN-2"]), Vec::<String>::new());
    assert_eq!(
        list(&[
            "--state", "open", "--triage", "ready", "--plan", "PLAN-1", "--track", "core", "--tag",
            "a", "--model", "standard"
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
    run(&w, "alpha", &["add", "short", "--track", "core"]);
    run(&w, "alpha", &["add", "a much longer title", "--kind", "wp"]);
    run(&w, "alpha", &["add", "third"]);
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
        "INSERT INTO plans (project_id, id, title, status, created_at, updated_at)
         VALUES ((SELECT id FROM projects WHERE name = 'alpha'), 'PLAN-1', 'p', 'draft', 't', 't');",
    );
    run(&w, "alpha", &["add", "upstream"]); // T-1
    run(
        &w,
        "alpha",
        &[
            "add",
            "The package",
            "--kind",
            "wp",
            "--spec",
            "Spec text.",
            "--criteria",
            "- first\n- second",
            "--depends",
            "T-1@accepted",
            "--plan",
            "PLAN-1",
            "--track",
            "core",
            "--tag",
            "x",
            "--tag",
            "y",
            "--priority",
            "3",
            "--model",
            "standard",
        ],
    ); // WP-1
    run(&w, "alpha", &["add", "downstream", "--depends", "WP-1"]); // T-2

    let (code, mut v) = run(&w, "alpha", &["show", "WP-1", "--raw"]);
    assert_eq!(code, 0);
    redact_times(&mut v);
    insta::assert_json_snapshot!(v);

    let out = w
        .shogen(&w.root())
        .args(["--project", "alpha", "show", "WP-1", "--raw"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("WP-1  The package"), "{text}");
    assert!(
        text.contains("depends T-1 {\"until\":\"accepted\"}"),
        "{text}"
    );
    assert!(text.contains("depends T-2"), "{text}");
}

#[test]
fn show_and_edit_report_bad_input_with_the_right_codes() {
    let w = world_with(&["alpha"]);
    run(&w, "alpha", &["add", "one"]);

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
    // Plain `show` (the context slice) doesn't exist yet.
    let (code, v) = run(&w, "alpha", &["show", "T-1"]);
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
    run(&w, "alpha", &["add", "default actor"]);
    assert_eq!(actor(&w, "T-1"), "operator");

    run(&w, "alpha", &["add", "named", "--as", "agent-7"]);
    assert_eq!(actor(&w, "T-2"), "agent-7");

    w.shogen(&w.root())
        .env("SHOGEN_SESSION", "session-3")
        .args(["--project", "alpha", "add", "from session"])
        .assert()
        .success();
    assert_eq!(actor(&w, "T-3"), "session-3");

    w.shogen(&w.root())
        .env("SHOGEN_SESSION", "session-3")
        .args(["--project", "alpha", "add", "flag wins", "--as", "flag"])
        .assert()
        .success();
    assert_eq!(actor(&w, "T-4"), "flag");
}

#[test]
fn tags_are_trimmed_the_same_way_everywhere() {
    let w = world_with(&["alpha"]);
    run(&w, "alpha", &["add", "one", "--tag", " core"]); // T-1 stores "core"

    // list --tag with padding still matches.
    let (code, v) = run(&w, "alpha", &["list", "--tag", " core "]);
    assert_eq!(code, 0);
    assert_eq!(ids(&v), vec!["T-1"]);

    // edit --untag with padding really removes the tag.
    let (code, v) = run(&w, "alpha", &["edit", "T-1", "--untag", " core"]);
    assert_eq!(code, 0);
    assert_eq!(v["changed"], json!(true));
    let (_, v) = run(&w, "alpha", &["show", "T-1", "--raw"]);
    assert_eq!(v["item"]["tags"], json!([]));

    // An empty tag is a validation error for the filter too.
    let (code, v) = run(&w, "alpha", &["list", "--tag", " "]);
    assert_eq!(code, 5);
    assert_eq!(v["error"]["code"], "invalid_value");
}
