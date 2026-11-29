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
    ok(&w, EARLIER, None, None, &["plan", "activate", "PLAN-1"]);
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
        // Text mode prints exactly the JSON's `text`.
        assert_eq!(show_json["text"].as_str().unwrap(), show);
        assert_eq!(prompt_json["text"].as_str().unwrap(), prompt);
        insta::assert_json_snapshot!(format!("show_{id}_json"), show_json);
        insta::assert_json_snapshot!(format!("prompt_{id}_json"), prompt_json);
    }

    let risky = ok(&w, NOW, None, None, &["prompt", "T-4"]);
    assert!(risky.contains("**This item is high risk** (migrates real data)."));
    let plain = ok(&w, NOW, None, None, &["prompt", "T-1"]);
    assert!(!plain.contains("high risk"));
}

/// Every `` `shogen <word> `` the text names.
fn named_commands(text: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for (at, _) in text.match_indices("`shogen ") {
        let rest = &text[at + "`shogen ".len()..];
        let word: String = rest
            .chars()
            .take_while(|c| c.is_ascii_lowercase() || *c == '-')
            .collect();
        if !word.is_empty() {
            found.insert(word);
        }
    }
    found
}

#[test]
fn protocol_names_only_real_commands() {
    let w = world_with_history();
    let mut all = BTreeSet::new();
    for id in ["T-1", "T-3", "T-4", "OP-1"] {
        all.extend(named_commands(&ok(&w, NOW, None, None, &["prompt", id])));
    }
    for expected in ["claim", "show", "note", "done", "release"] {
        assert!(
            all.contains(expected),
            "the prompt names `shogen {expected}`"
        );
    }
    assert!(
        !all.contains("next"),
        "choosing the next item isn't the agent's job"
    );
    for word in &all {
        w.shogen(&w.root())
            .args([word.as_str(), "--help"])
            .assert()
            .success();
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

    // After the claim the prompt moves on (state, readiness); the snapshot doesn't.
    let after = json(&w, &["prompt", "T-1"]);
    assert_ne!(after["sha256"], before["sha256"]);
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
    assert_eq!(found["items"][1]["wave"], 1);
    let text = ok(&w, NOW, None, None, &["show", "T-3", "--independent"]);
    insta::assert_snapshot!("show_independent_text", text);

    let lonely = json(&w, &["show", "OP-1", "--independent"]);
    assert_eq!(lonely["items"].as_array().unwrap().len(), 1, "only T-1");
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
