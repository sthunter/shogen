//! CLI integration tests for the context slice: `show`, `prompt`,
//! `show --independent`, and the prompt snapshot `claim` stores.

mod common;

use std::collections::BTreeSet;

use common::World;
use serde_json::Value;

/// When the history happened, and when it is looked at (three hours later).
const EARLIER: &str = "2026-11-28T09:00:00Z";
const NOW: &str = "2026-11-28T12:00:00Z";

const PLAN: &str = include_str!("fixtures/slice_plan.md");

fn handoff(summary: &str) -> String {
    shogen::model::HANDOFF_HEADINGS
        .iter()
        .map(|h| {
            if *h == "Summary" {
                format!("## {h}\n{summary}")
            } else {
                format!("## {h}\nNone")
            }
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Run in project `alpha` at `at`, as `session` (else the operator).
fn run_at(
    w: &World,
    at: &str,
    session: Option<&str>,
    stdin: Option<&str>,
    args: &[&str],
) -> (i32, String) {
    let mut cmd = w.shogen(&w.root());
    cmd.env("SHOGEN_NOW", at).args(["--project", "alpha"]);
    if let Some(s) = session {
        cmd.env("SHOGEN_SESSION", s);
    }
    cmd.args(args);
    if let Some(input) = stdin {
        cmd.write_stdin(input);
    }
    let out = cmd.output().unwrap();
    let text = String::from_utf8(out.stdout)
        .unwrap()
        .replace(w.root().to_str().unwrap(), "[work]");
    (out.status.code().unwrap(), text)
}

fn ok(w: &World, at: &str, session: Option<&str>, stdin: Option<&str>, args: &[&str]) -> String {
    let (code, text) = run_at(w, at, session, stdin, args);
    assert_eq!(code, 0, "{args:?} failed: {text}");
    text
}

fn json(w: &World, args: &[&str]) -> Value {
    let mut full = vec!["--json"];
    full.extend_from_slice(args);
    let text = ok(w, NOW, None, None, &full);
    serde_json::from_str(&text).unwrap_or_else(|_| panic!("not JSON: {text}"))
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
    let path = path.to_str().unwrap();
    ok(
        &w,
        EARLIER,
        None,
        None,
        &["plan", "import", path, "--apply"],
    );
    w
}

/// The fixture plus history: T-2 done with a handoff, and T-3 claimed,
/// given a finding note and released with a handoff.
fn world_with_history() -> World {
    let w = world();
    let a1 = Some("agent-1");
    let a2 = Some("agent-2");
    ok(&w, EARLIER, a1, None, &["claim", "T-2"]);
    let done = handoff("Laid the groundwork.");
    ok(
        &w,
        EARLIER,
        a1,
        Some(&done),
        &["done", "T-2", "--handoff", "-"],
    );
    ok(&w, EARLIER, a2, None, &["claim", "T-3"]);
    ok(
        &w,
        EARLIER,
        a2,
        None,
        &[
            "note",
            "T-3",
            "--kind",
            "finding",
            "T-2 left a TODO in the parser",
        ],
    );
    let released = handoff("Got halfway; ran out of context.");
    ok(
        &w,
        EARLIER,
        a2,
        Some(&released),
        &["release", "T-3", "--handoff", "-"],
    );
    w
}

#[test]
fn slice_snapshots() {
    let w = world_with_history();
    // T-1 is fresh, T-3 has upstream and release handoffs, T-4 is high risk.
    for id in ["T-1", "T-3", "T-4"] {
        let show = ok(&w, NOW, None, None, &["show", id]);
        let prompt = ok(&w, NOW, None, None, &["prompt", id]);
        assert!(!show.contains("## Protocol"), "{id}: show has no protocol");
        assert!(
            prompt.contains("## Protocol"),
            "{id}: prompt has the protocol"
        );
        insta::assert_snapshot!(format!("show_{id}_text"), show);
        insta::assert_snapshot!(format!("prompt_{id}_text"), prompt);

        let show_json = json(&w, &["show", id]);
        let prompt_json = json(&w, &["prompt", id]);
        // `show --json` omits duplicate rendered `text`; `prompt --json` keeps it.
        assert!(show_json.get("text").is_none(), "{id}: {show_json}");
        assert_eq!(prompt_json["text"].as_str().unwrap(), prompt);
        assert_eq!(prompt_json["size_chars"], prompt.chars().count());
        assert!(prompt_json["sha256"].is_string());
        insta::assert_json_snapshot!(format!("show_{id}_json"), show_json);
        insta::assert_json_snapshot!(format!("prompt_{id}_json"), prompt_json);
    }

    let risky = ok(&w, NOW, None, None, &["prompt", "T-4"]);
    assert!(risky.contains("**This item is high risk** (migrates real data)."));
    let plain = ok(&w, NOW, None, None, &["prompt", "T-1"]);
    assert!(!plain.contains("high risk"));
}

/// One command a prompt names: its command path (`["plan", "show"]`) and
/// the flags written after it (`["--kind"]`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Named {
    path: Vec<String>,
    flags: Vec<String>,
}

/// Every `` `shogen ...` `` span in the text. The path is the leading
/// lowercase words, up to the first ID, placeholder, flag or quoted text.
fn named_commands(text: &str) -> BTreeSet<Named> {
    let mut found = BTreeSet::new();
    for span in text.split('`').skip(1).step_by(2) {
        let Some(rest) = span.strip_prefix("shogen ") else {
            continue;
        };
        let words: Vec<&str> = rest.split_whitespace().collect();
        let path: Vec<String> = words
            .iter()
            .take_while(|w| !w.is_empty() && w.chars().all(|c| c.is_ascii_lowercase()))
            .map(ToString::to_string)
            .collect();
        let flags: Vec<String> = words
            .iter()
            .filter(|w| w.starts_with("--"))
            .map(ToString::to_string)
            .collect();
        if !path.is_empty() {
            found.insert(Named { path, flags });
        }
    }
    found
}

#[test]
fn protocol_names_only_real_commands() {
    let w = world_with_history();
    // A plan whose goal is too long, so the prompt also names `plan show`.
    w.sql(&format!(
        "UPDATE plans SET goal = '{}' WHERE id = 'PLAN-1'",
        "A long goal line.\n".repeat(200)
    ));
    let mut all = BTreeSet::new();
    for id in ["T-1", "T-3", "T-4", "OP-1"] {
        all.extend(named_commands(&ok(&w, NOW, None, None, &["prompt", id])));
    }
    let paths: BTreeSet<String> = all.iter().map(|n| n.path.join(" ")).collect();
    for expected in [
        "claim",
        "show",
        "note",
        "backlog add",
        "done",
        "release",
        "plan show",
    ] {
        assert!(
            paths.contains(expected),
            "the prompt names `shogen {expected}`: {paths:?}"
        );
    }
    assert!(
        !paths.iter().any(|p| p.starts_with("next")),
        "choosing the next item isn't the agent's job"
    );
    let flags: BTreeSet<&str> = all
        .iter()
        .flat_map(|n| n.flags.iter().map(String::as_str))
        .collect();
    assert!(
        flags.contains("--as") && flags.contains("--kind") && flags.contains("--handoff"),
        "{flags:?}"
    );
    for lifecycle_cmd in ["claim", "note", "done", "release"] {
        assert!(
            all.iter()
                .any(|n| n.path == [lifecycle_cmd] && n.flags.iter().any(|f| f == "--as")),
            "expected `shogen {lifecycle_cmd}` to include --as: {all:?}"
        );
    }

    // Every path is a real (sub)command, and its help lists every flag the
    // prompt passes it.
    for named in &all {
        let out = w
            .shogen(&w.root())
            .args(&named.path)
            .arg("--help")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "`shogen {} --help` failed",
            named.path.join(" ")
        );
        let help = String::from_utf8(out.stdout).unwrap();
        for flag in &named.flags {
            assert!(
                help.contains(flag.as_str()),
                "`shogen {}` has no {flag}",
                named.path.join(" ")
            );
        }
    }
}

#[test]
fn operator_items_say_they_are_the_operators() {
    let w = world();
    let prompt = ok(&w, NOW, None, None, &["prompt", "OP-1"]);
    assert!(prompt.contains("OP-1 is an operator item"));
    assert!(prompt.ends_with(
        "## Protocol\n\nThis item is the operator's to complete. Don't claim it or start work on it.\n"
    ));
    assert!(!prompt.contains("shogen claim"));
}

#[test]
fn claim_snapshots_the_prompt() {
    let w = world_with_history();
    let before = json(&w, &["prompt", "T-1"]);
    ok(&w, NOW, Some("agent-3"), None, &["claim", "T-1"]);

    let conn = rusqlite::Connection::open(w.home.path().join("store.db")).unwrap();
    let payload: String = conn
        .query_row(
            "SELECT payload FROM events WHERE kind = 'claimed' AND subject_id = 'T-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let payload: Value = serde_json::from_str(&payload).unwrap();
    assert_eq!(payload["sha256"], before["sha256"]);
    assert_eq!(payload["size_chars"], before["size_chars"]);
    assert_eq!(payload["prompt"], before["text"]);

    // After the claim the prompt moves on (state, readiness); the snapshot
    // doesn't. Re-reading it mid-session doesn't say to claim again.
    let after = json(&w, &["prompt", "T-1"]);
    assert_ne!(after["sha256"], before["sha256"]);
    let text = after["text"].as_str().unwrap();
    assert!(text.contains("It is already claimed by agent-3: don't claim it again."));
    assert!(!text.contains("shogen claim"));
}

/// Row counts of every table, plus the newest event id.
fn fingerprint(w: &World) -> Vec<i64> {
    let mut out: Vec<i64> = [
        "projects",
        "repos",
        "dirs",
        "items",
        "edges",
        "events",
        "notes",
        "plans",
        "plan_versions",
        "id_counters",
    ]
    .iter()
    .map(|t| w.scalar(&format!("SELECT COUNT(*) FROM {t}")))
    .collect();
    out.push(w.scalar("SELECT COALESCE(MAX(id), 0) FROM events"));
    out.push(w.scalar("SELECT COUNT(*) FROM items WHERE updated_at > '2026-11-28T09:00:00.000Z'"));
    out
}

#[test]
fn show_and_prompt_write_nothing() {
    let w = world_with_history();
    let before = fingerprint(&w);
    for args in [
        vec!["show", "T-3"],
        vec!["prompt", "T-3"],
        vec!["--json", "prompt", "T-3"],
        vec!["show", "T-3", "--independent"],
        vec!["prompt", "OP-1"],
    ] {
        ok(&w, NOW, Some("agent-9"), None, &args);
    }
    assert_eq!(fingerprint(&w), before);
}

#[test]
fn show_independent_lists_what_can_run_alongside() {
    let w = world();
    let found = json(&w, &["show", "T-3", "--independent"]);
    let ids: Vec<&str> = found["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    // T-1 is unconnected; T-4 shares an upstream with T-3 but no path.
    assert_eq!(ids, ["T-1", "T-4"]);
    assert_eq!(found["items"][0]["plan"], "PLAN-1");
    assert_eq!(found["items"][1]["plan"], "PLAN-1");
    assert_eq!(found["items"][1]["wave"], 1);
    let text = ok(&w, NOW, None, None, &["show", "T-3", "--independent"]);
    insta::assert_snapshot!("show_independent_text", text);

    let lonely = json(&w, &["show", "OP-1", "--independent"]);
    assert_eq!(lonely["items"].as_array().unwrap().len(), 1, "only T-1");

    // Finished work has nothing left to run: an accepted T-1 and a
    // cancelled T-4 drop out.
    ok(&w, NOW, None, None, &["claim", "T-1"]);
    ok(&w, NOW, None, None, &["done", "T-1"]);
    ok(
        &w,
        NOW,
        None,
        None,
        &["cancel", "T-4", "--reason", "not needed"],
    );
    let after = json(&w, &["show", "T-3", "--independent"]);
    assert_eq!(after["items"], serde_json::json!([]));
}

#[test]
fn show_independent_scopes_plan_items_and_keeps_standalone_project_wide() {
    let w = world();

    // Add a second plan (T-5 in PLAN-2) and two standalone backlog items (T-6, T-7).
    let plan2 = w.root().join("plan2.md");
    std::fs::write(
        &plan2,
        "# Second plan\n\n```yaml\nid: PLAN-2\nchecks: []\n```\n\n\
         ### T-5: Other plan item\n\n```yaml\nid: T-5\n```\n",
    )
    .unwrap();
    ok(
        &w,
        EARLIER,
        None,
        None,
        &["plan", "import", plan2.to_str().unwrap(), "--apply"],
    );
    ok(&w, EARLIER, None, None, &["backlog", "add", "Standalone A"]);
    ok(&w, EARLIER, None, None, &["backlog", "add", "Standalone B"]);

    // Plan item T-3: excludes T-5 (PLAN-2) and T-6/T-7 (standalone), includes PLAN-1 items.
    let plan_json = json(&w, &["show", "T-3", "--independent"]);
    let plan_items = plan_json["items"].as_array().unwrap();
    let plan_ids: Vec<&str> = plan_items
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(plan_ids, ["T-1", "T-4"]);
    assert!(plan_items.iter().all(|i| i["plan"] == "PLAN-1"));

    let plan_text = ok(&w, NOW, None, None, &["show", "T-3", "--independent"]);
    assert!(plan_text.contains("T-1"), "{plan_text}");
    assert!(plan_text.contains("T-4"), "{plan_text}");
    assert!(!plan_text.contains("T-5"), "{plan_text}");
    assert!(!plan_text.contains("T-6"), "{plan_text}");
    assert!(!plan_text.contains("T-7"), "{plan_text}");

    // PLAN-2's sole item T-5 has nothing in PLAN-2 alongside it.
    let other_plan_text = ok(&w, NOW, None, None, &["show", "T-5", "--independent"]);
    assert_eq!(other_plan_text, "Nothing can run alongside T-5.\n");

    // Standalone T-6: returns all independent unfinished items project-wide,
    // with `plan` populated for plan items and omitted for standalone items.
    let standalone_json = json(&w, &["show", "T-6", "--independent"]);
    let standalone_items = standalone_json["items"].as_array().unwrap();
    let standalone_ids: Vec<&str> = standalone_items
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        standalone_ids,
        ["T-1", "T-2", "T-3", "T-4", "T-5", "T-7", "OP-1"]
    );
    let plan_of = |item_id: &str| -> Option<&str> {
        standalone_items
            .iter()
            .find(|i| i["id"] == item_id)
            .unwrap()
            .get("plan")
            .and_then(|p| p.as_str())
    };
    assert_eq!(plan_of("OP-1"), Some("PLAN-1"));
    assert_eq!(plan_of("T-1"), Some("PLAN-1"));
    assert_eq!(plan_of("T-5"), Some("PLAN-2"));
    assert_eq!(plan_of("T-7"), None);

    let standalone_text = ok(&w, NOW, None, None, &["show", "T-6", "--independent"]);
    assert!(standalone_text.contains("T-1"), "{standalone_text}");
    assert!(standalone_text.contains("T-5"), "{standalone_text}");
    assert!(standalone_text.contains("T-7"), "{standalone_text}");
}

#[test]
fn show_and_prompt_report_unknown_items() {
    let w = world();
    for cmd in ["show", "prompt"] {
        let (code, text) = run_at(&w, NOW, None, None, &["--json", cmd, "T-99"]);
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            (code, v["error"]["code"].as_str()),
            (3, Some("item_not_found"))
        );
        let (code, _) = run_at(&w, NOW, None, None, &[cmd, "PLAN-1"]);
        assert_eq!(code, 2, "{cmd} PLAN-1 is a bad ref");
    }
}

#[test]
fn show_includes_item_type_in_text_and_json() {
    let w = world();
    ok(
        &w,
        NOW,
        None,
        None,
        &[
            "backlog",
            "add",
            "Fix bug",
            "--type",
            "fix",
            "--summary",
            "Repro crash",
        ],
    );
    let show_text = ok(&w, NOW, None, None, &["show", "T-5"]);
    assert!(show_text.contains("\nType: fix\n"), "{show_text}");
    let show_json = json(&w, &["show", "T-5"]);
    assert_eq!(show_json["sections"][0]["type"], "fix");

    // Untyped items omit the `Type:` line in text and emit `"type": null` in JSON.
    let plain_text = ok(&w, NOW, None, None, &["show", "T-1"]);
    assert!(!plain_text.contains("\nType:"), "{plain_text}");
    let plain_json = json(&w, &["show", "T-1"]);
    assert_eq!(plain_json["sections"][0]["type"], Value::Null);
}

#[test]
fn show_and_prompt_surface_post_done_upstream_findings() {
    let w = world();
    let a1 = Some("agent-1");
    let reviewer = Some("reviewer");
    ok(&w, EARLIER, a1, None, &["claim", "T-2"]);
    ok(
        &w,
        EARLIER,
        a1,
        None,
        &["note", "T-2", "--kind", "finding", "Pre-done finding"],
    );
    let done = handoff("Laid the groundwork.");
    ok(
        &w,
        EARLIER,
        a1,
        Some(&done),
        &["done", "T-2", "--handoff", "-"],
    );

    // Without post-done findings, `later_findings` is omitted from JSON and text.
    let clean_json = json(&w, &["show", "T-3"]);
    let clean_upstream = clean_json["sections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == "upstream")
        .unwrap();
    assert!(clean_upstream["items"][0].get("later_findings").is_none());

    ok(
        &w,
        "2026-11-28T10:00:00Z",
        reviewer,
        None,
        &["note", "T-2", "--kind", "progress", "Applying review fix"],
    );
    ok(
        &w,
        "2026-11-28T11:00:00Z",
        reviewer,
        None,
        &[
            "note",
            "T-2",
            "--kind",
            "finding",
            "## Review fix\nChanged parser signature.",
        ],
    );

    let expected_block = "\
Later findings:

Finding (by reviewer, 1h ago):

> ## Review fix
> Changed parser signature.";

    for cmd in ["show", "prompt"] {
        let text = ok(&w, NOW, None, None, &[cmd, "T-3"]);
        assert!(text.contains(expected_block), "{cmd}: {text}");
        assert!(!text.contains("Pre-done finding"), "{cmd}: {text}");
        assert!(!text.contains("Applying review fix"), "{cmd}: {text}");

        let payload = json(&w, &[cmd, "T-3"]);
        if cmd == "show" {
            assert!(payload.get("text").is_none(), "{payload}");
        } else {
            assert_eq!(payload["text"].as_str().unwrap(), text);
        }
        let upstream = payload["sections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["key"] == "upstream")
            .unwrap();
        let later = upstream["items"][0]["later_findings"].as_array().unwrap();
        assert_eq!(later.len(), 1);
        assert_eq!(later[0]["author"], "reviewer");
        assert_eq!(later[0]["kind"], "finding");
        assert_eq!(later[0]["body"], "## Review fix\nChanged parser signature.");
    }
}

#[test]
fn show_json_omits_text_and_includes_owner_and_claimed_at_when_claimed() {
    let w = world();

    let unclaimed_show = json(&w, &["show", "T-1"]);
    assert!(unclaimed_show.get("text").is_none(), "{unclaimed_show}");
    let item = &unclaimed_show["sections"][0];
    assert_eq!(item["key"], "item");
    assert!(item.get("owner").is_none(), "{item}");
    assert!(item.get("claimed_at").is_none(), "{item}");

    ok(&w, EARLIER, Some("agent-7"), None, &["claim", "T-1"]);

    let claimed_show = json(&w, &["show", "T-1"]);
    assert!(claimed_show.get("text").is_none(), "{claimed_show}");
    let claimed_item = &claimed_show["sections"][0];
    assert_eq!(claimed_item["key"], "item");
    assert_eq!(claimed_item["owner"], "agent-7");
    assert_eq!(claimed_item["claimed_at"], "2026-11-28T09:00:00.000Z");

    let claimed_prompt = json(&w, &["prompt", "T-1"]);
    let claimed_prompt_text = ok(&w, NOW, None, None, &["prompt", "T-1"]);
    assert_eq!(claimed_prompt["text"], claimed_prompt_text);
    assert_eq!(
        claimed_prompt["size_chars"],
        claimed_prompt_text.chars().count()
    );
    assert!(claimed_prompt["sha256"].is_string());
    assert_eq!(claimed_prompt["sections"][0]["owner"], "agent-7");
    assert_eq!(
        claimed_prompt["sections"][0]["claimed_at"],
        "2026-11-28T09:00:00.000Z"
    );

    let released_handoff = handoff("Pausing.");
    ok(
        &w,
        EARLIER,
        Some("agent-7"),
        Some(&released_handoff),
        &["release", "T-1", "--handoff", "-"],
    );
    let released_show = json(&w, &["show", "T-1"]);
    assert!(released_show["sections"][0].get("owner").is_none());
    assert!(released_show["sections"][0].get("claimed_at").is_none());

    ok(&w, EARLIER, Some("agent-8"), None, &["claim", "T-1"]);
    let done_handoff = handoff("Finished.");
    ok(
        &w,
        NOW,
        Some("agent-8"),
        Some(&done_handoff),
        &["done", "T-1", "--handoff", "-"],
    );
    let done_show = json(&w, &["show", "T-1"]);
    assert_eq!(done_show["sections"][0]["owner"], "agent-8");
    assert_eq!(
        done_show["sections"][0]["claimed_at"],
        "2026-11-28T09:00:00.000Z"
    );
}
