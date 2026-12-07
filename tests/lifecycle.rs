//! Integration and concurrency tests for lifecycle verbs:
//! `claim`, `release`, `done`, `note`, `triage` and `cancel`.

mod common;

use std::sync::Barrier;

use common::World;
use jiff::Timestamp;
use serde_json::{Value, json};
use shogen::Error;
use shogen::derive::checks::Registry;
use shogen::item::lifecycle;
use shogen::model::{HANDOFF_HEADINGS, ItemId, ProjectName, Triage};
use shogen::project::create_project;
use shogen::store::{Store, notes};
use tempfile::TempDir;

const NOW: &str = "2026-11-28T12:00:00Z";
const NOW_STORED: &str = "2026-11-28T12:00:00.000Z";

fn world() -> World {
    let w = World::new();
    w.shogen(&w.root())
        .args(["project", "create", "alpha"])
        .assert()
        .success();
    w
}

fn full_handoff() -> String {
    HANDOFF_HEADINGS
        .iter()
        .map(|h| format!("## {h}\n- done"))
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Run a command against project `alpha` with `SHOGEN_NOW` pinned.
fn run_text(w: &World, session: Option<&str>, stdin: Option<&str>, args: &[&str]) -> (i32, String) {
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
    (
        out.status.code().unwrap(),
        String::from_utf8(out.stdout).unwrap(),
    )
}

fn run_json(w: &World, session: Option<&str>, stdin: Option<&str>, args: &[&str]) -> (i32, Value) {
    let mut full = vec!["--json"];
    full.extend_from_slice(args);
    let (code, text) = run_text(w, session, stdin, &full);
    let value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("not JSON: {text}"));
    (code, value)
}

fn events(w: &World) -> i64 {
    w.scalar("SELECT COUNT(*) FROM events")
}

// --------------------------------------------------------------- concurrency

#[test]
fn concurrent_claims_pick_one_winner_and_give_loser_already_claimed() {
    let dir = TempDir::new().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let project = create_project(&mut store, &ProjectName::parse("race").unwrap(), "operator")
        .unwrap()
        .value;
    let now: Timestamp = NOW.parse().unwrap();

    // Run 10 races on 10 separate ready items so two threads truly contend.
    let mut item_ids = Vec::new();
    for i in 0..10 {
        let added = shogen::item::add(
            &mut store,
            &project,
            shogen::item::AddRequest {
                kind: shogen::model::ItemKind::Task,
                title: format!("task {i}"),
                summary: None,
                spec: String::new(),
                criteria: String::new(),
                depends: vec![],
                from: None,
                track: None,
                model: None,
            },
            "operator",
        )
        .unwrap();
        item_ids.push(added.item.id);
    }
    lifecycle::triage(
        &mut store,
        &project,
        &item_ids,
        Triage::Ready,
        "operator",
        now,
    )
    .unwrap();

    for id in &item_ids {
        let barrier = Barrier::new(2);
        let (r1, r2) = std::thread::scope(|s| {
            let h1 = s.spawn(|| {
                let mut s1 = Store::open(dir.path()).unwrap();
                barrier.wait();
                lifecycle::claim(
                    &mut s1,
                    &project,
                    id,
                    "agent-1",
                    &Registry::builtin(),
                    None,
                    now,
                )
            });
            let h2 = s.spawn(|| {
                let mut s2 = Store::open(dir.path()).unwrap();
                barrier.wait();
                lifecycle::claim(
                    &mut s2,
                    &project,
                    id,
                    "agent-2",
                    &Registry::builtin(),
                    None,
                    now,
                )
            });
            (h1.join().unwrap(), h2.join().unwrap())
        });

        let (winner, loser) = match (r1, r2) {
            (Ok(ok), Err(err)) | (Err(err), Ok(ok)) => (ok, err),
            (Ok(_), Ok(_)) => panic!("both threads claimed {id}"),
            (Err(e1), Err(e2)) => panic!("both threads failed on {id}: {e1:?} / {e2:?}"),
        };
        match loser {
            Error::AlreadyClaimed {
                id: err_id,
                owner,
                claimed_at,
            } => {
                assert_eq!(err_id, id.to_string());
                assert_eq!(owner.as_deref(), Some(winner.owner.as_str()));
                assert_eq!(claimed_at.as_deref(), Some(NOW_STORED));
            }
            other => panic!("expected AlreadyClaimed, got {other:?}"),
        }
        let claimed_events: i64 = store
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM events WHERE subject_id = ?1 AND kind = 'claimed'",
                [id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(claimed_events, 1, "only one claimed event for {id}");
    }
}

// --------------------------------------------------------------------- claim

#[test]
fn claim_checks_already_claimed_before_readiness() {
    let w = world();
    run_json(&w, None, None, &["add", "upstream"]); // T-1
    run_json(&w, None, None, &["add", "child", "--depends", "T-1"]); // T-2
    // Put T-2 in_progress with backlog triage AND an open upstream so readiness
    // would fail on multiple counts if checked first.
    w.sql(
        "UPDATE items SET state = 'in_progress', owner = 'agent-1',
                          claimed_at = '2026-11-28T11:00:00.000Z'
         WHERE id = 'T-2'",
    );

    let (code, v) = run_json(&w, Some("agent-2"), None, &["claim", "T-2"]);
    assert_eq!(code, 4);
    assert_eq!(v["error"]["code"], "already_claimed");
    assert_eq!(v["error"]["details"]["id"], "T-2");
    assert_eq!(v["error"]["details"]["owner"], "agent-1");
    assert_eq!(
        v["error"]["details"]["claimed_at"],
        "2026-11-28T11:00:00.000Z"
    );
    assert!(v["error"]["message"].as_str().unwrap().contains("agent-1"));
}

#[test]
fn claim_refuses_not_ready_and_invalid_states() {
    let w = world();
    run_json(&w, None, None, &["add", "first"]); // T-1 (backlog)
    run_json(&w, None, None, &["add", "second", "--depends", "T-1"]); // T-2

    let before = events(&w);
    // Backlog -> not_ready.
    let (code, v) = run_json(&w, Some("agent-1"), None, &["claim", "T-1"]);
    assert_eq!(code, 4);
    assert_eq!(v["error"]["code"], "not_ready");
    assert_eq!(
        v["error"]["details"]["reasons"],
        json!(["triage is backlog, not ready"])
    );

    // Ready but upstream open -> not_ready with upstream line.
    run_json(&w, None, None, &["triage", "T-2", "ready"]);
    let (code, v) = run_json(&w, Some("agent-1"), None, &["claim", "T-2"]);
    assert_eq!(code, 4);
    assert_eq!(v["error"]["code"], "not_ready");
    assert_eq!(
        v["error"]["details"]["reasons"],
        json!(["T-1 not done (open)"])
    );

    // Triage T-1 ready, claim, done, then claim again -> invalid_transition.
    run_json(&w, None, None, &["triage", "T-1", "ready"]);
    let (code, claimed) = run_json(&w, Some("agent-1"), None, &["claim", "T-1"]);
    assert_eq!(code, 0, "{claimed}");
    assert_eq!(claimed["state"], "in_progress");
    assert_eq!(claimed["owner"], "agent-1");
    assert_eq!(claimed["claimed_at"], NOW_STORED);

    run_json(
        &w,
        Some("agent-1"),
        Some(&full_handoff()),
        &["done", "T-1", "--handoff", "-"],
    );
    let (code, v) = run_json(&w, Some("agent-2"), None, &["claim", "T-1"]);
    assert_eq!(code, 4);
    assert_eq!(v["error"]["code"], "invalid_transition");
    assert_eq!(
        v["error"]["details"]["allowed"],
        json!(["cancel", "reopen", "waive"])
    );

    // Now T-2 is ready because T-1 is accepted; claim succeeds.
    let (code, _) = run_json(&w, Some("agent-2"), None, &["claim", "T-2"]);
    assert_eq!(code, 0);
    assert!(events(&w) > before);
}

// ------------------------------------------------------------- operator item

#[test]
fn operator_item_enforces_operator_only_on_claim_release_and_done() {
    let w = world();
    run_json(&w, None, None, &["add", "Cutover", "--kind", "operator"]); // OP-1
    run_json(&w, None, None, &["triage", "OP-1", "ready"]);

    // Agent session cannot claim OP-1.
    let before = events(&w);
    let (code, v) = run_json(&w, Some("agent-7"), None, &["claim", "OP-1"]);
    assert_eq!(code, 4);
    assert_eq!(v["error"]["code"], "operator_only");
    assert_eq!(v["error"]["details"], json!({ "actor": "agent-7" }));
    assert_eq!(
        v["error"]["message"],
        "only the operator can claim OP-1 (acting as agent-7)"
    );
    assert_eq!(events(&w), before);

    // Operator claims OP-1 (even with SHOGEN_SESSION set if `--as operator`).
    let (code, _) = run_json(
        &w,
        Some("agent-7"),
        None,
        &["claim", "OP-1", "--as", "operator"],
    );
    assert_eq!(code, 0);

    // Agent session cannot release or done OP-1 (checked before handoff requirement).
    let (code, v) = run_json(&w, Some("agent-7"), None, &["release", "OP-1"]);
    assert_eq!(code, 4);
    assert_eq!(v["error"]["code"], "operator_only");
    assert_eq!(v["error"]["details"], json!({ "actor": "agent-7" }));

    let (code, v) = run_json(&w, Some("agent-7"), None, &["done", "OP-1"]);
    assert_eq!(code, 4);
    assert_eq!(v["error"]["code"], "operator_only");
    assert_eq!(v["error"]["details"], json!({ "actor": "agent-7" }));

    // Operator can release and re-claim without a handoff, and finish without a handoff.
    let (code, rel) = run_json(&w, None, None, &["release", "OP-1"]);
    assert_eq!(code, 0, "{rel}");
    assert_eq!(rel["note_id"], Value::Null);
    assert_eq!(rel["warnings"], json!([]));

    // Operator cannot `done` directly from `open`: must claim first.
    let (code, v) = run_json(&w, None, None, &["done", "OP-1"]);
    assert_eq!(code, 4);
    assert_eq!(v["error"]["code"], "invalid_transition");

    assert_eq!(run_json(&w, None, None, &["claim", "OP-1"]).0, 0);
    let (code, done) = run_json(&w, None, None, &["done", "OP-1"]);
    assert_eq!(code, 0, "{done}");
    assert_eq!(done["state"], "done");
    assert_eq!(done["accepted"], true);
    assert_eq!(done["note_id"], Value::Null);
}

// ------------------------------------------------------ handoffs, release, done

#[test]
fn done_and_release_handoff_rules_and_missing_heading_warning() {
    let w = world();
    run_json(&w, None, None, &["add", "Work"]); // T-1
    run_json(&w, None, None, &["add", "Work two"]); // T-2
    run_json(&w, None, None, &["triage", "T-1", "T-2", "ready"]);
    run_json(&w, Some("agent-1"), None, &["claim", "T-1"]);

    // Agent session without handoff fails with handoff_required (exit 5).
    let before = events(&w);
    let (code, v) = run_json(&w, Some("agent-1"), None, &["done", "T-1"]);
    assert_eq!(code, 5);
    assert_eq!(v["error"]["code"], "handoff_required");
    let (code, v) = run_json(&w, Some("agent-1"), None, &["release", "T-1"]);
    assert_eq!(code, 5);
    assert_eq!(v["error"]["code"], "handoff_required");
    assert_eq!(events(&w), before);

    // Empty or whitespace-only handoff is rejected even for operator.
    let (code, v) = run_json(
        &w,
        Some("agent-1"),
        Some("   \n\t "),
        &["done", "T-1", "--handoff", "-"],
    );
    assert_eq!(code, 5);
    assert_eq!(v["error"]["code"], "empty_handoff");
    let (code, v) = run_json(&w, None, Some("  "), &["done", "T-1", "--handoff", "-"]);
    assert_eq!(code, 5);
    assert_eq!(v["error"]["code"], "empty_handoff");

    // Release with handoff missing Verification stores the note, warns, clears owner,
    // and makes T-1 ready again.
    let no_verify = full_handoff().replace("## Verification\n- done\n\n", "");
    let (code, rel_text) = run_text(
        &w,
        Some("agent-1"),
        Some(&no_verify),
        &["release", "T-1", "--handoff", "-"],
    );
    assert_eq!(code, 0, "{rel_text}");
    assert!(rel_text.contains("released T-1 (open)"), "{rel_text}");
    assert!(
        rel_text.contains("warning: handoff is missing heading: Verification"),
        "{rel_text}"
    );

    // Owner and claimed_at are cleared; handoff note is stored; T-1 is ready again.
    let (_, raw) = run_json(&w, None, None, &["show", "T-1", "--raw"]);
    assert_eq!(raw["item"]["state"], "open");
    assert_eq!(raw["item"]["owner"], Value::Null);
    assert_eq!(raw["item"]["claimed_at"], Value::Null);

    let (_, ready) = run_json(&w, None, None, &["ready"]);
    let ready_ids: Vec<&str> = ready["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert!(ready_ids.contains(&"T-1"), "{ready}");

    // Another actor claims T-1, and a third actor finishes it via --handoff-file
    // (no owner check; done keeps the claim's owner and claimed_at).
    run_json(&w, Some("agent-2"), None, &["claim", "T-1"]);
    let file = w.root().join("handoff.md");
    std::fs::write(&file, &no_verify).unwrap();
    let (code, done) = run_json(
        &w,
        Some("agent-3"),
        None,
        &["done", "T-1", "--handoff-file", file.to_str().unwrap()],
    );
    assert_eq!(code, 0, "{done}");
    assert_eq!(done["state"], "done");
    assert_eq!(done["accepted"], true);
    assert_eq!(
        done["warnings"],
        json!(["handoff is missing heading: Verification"])
    );
    assert!(done["note_id"].is_i64());

    let (_, raw) = run_json(&w, None, None, &["show", "T-1", "--raw"]);
    assert_eq!(raw["item"]["owner"], "agent-2");
    assert_eq!(raw["item"]["claimed_at"], NOW_STORED);

    // Both handoff notes (release then done) are persisted in `notes`.
    let store = Store::open(w.home.path()).unwrap();
    let saved = notes::notes_for_item(store.conn(), 1, &ItemId::parse("T-1").unwrap()).unwrap();
    assert_eq!(saved.len(), 2);
    assert_eq!(
        saved[0].subkind,
        Some(shogen::model::HandoffSubkind::Release)
    );
    assert_eq!(saved[0].author, "agent-1");
    assert_eq!(saved[1].subkind, Some(shogen::model::HandoffSubkind::Done));
    assert_eq!(saved[1].author, "agent-3");

    // Operator can finish a task without a handoff.
    run_json(&w, Some("agent-1"), None, &["claim", "T-2"]);
    let (code, done) = run_json(&w, None, None, &["done", "T-2"]);
    assert_eq!(code, 0, "{done}");
    assert_eq!(done["note_id"], Value::Null);
    assert_eq!(done["warnings"], json!([]));
}

// ---------------------------------------------------------------------- note

#[test]
fn note_records_all_user_kinds_and_supports_stdin() {
    let w = world();
    run_json(&w, None, None, &["add", "Task"]); // T-1

    // Default kind is progress.
    let (code, v) = run_json(&w, Some("agent-1"), None, &["note", "T-1", "halfway"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["note"]["kind"], "progress");
    assert_eq!(v["note"]["body"], "halfway");
    assert_eq!(v["note"]["author"], "agent-1");
    assert_eq!(v["note"]["created_at"], NOW_STORED);

    // Explicit kinds including stdin `-`.
    for (kind, body) in [
        ("finding", "found a race"),
        ("gap", "missing fixture"),
        ("assumption", "assuming UTF-8"),
    ] {
        let (code, v) = run_json(
            &w,
            Some("agent-1"),
            Some(&format!("{body}\n")),
            &["note", "T-1", "--kind", kind, "-"],
        );
        assert_eq!(code, 0, "{kind}: {v}");
        assert_eq!(v["note"]["kind"], kind);
        assert_eq!(v["note"]["body"], body);
    }

    // Internal note kinds are rejected as usage errors.
    for bad in ["handoff", "rejection"] {
        let (code, v) = run_json(&w, None, None, &["note", "T-1", "--kind", bad, "x"]);
        assert_eq!(code, 2);
        assert_eq!(v["error"]["code"], "usage");
    }

    // Empty body is rejected.
    let (code, v) = run_json(&w, None, Some("  \n"), &["note", "T-1", "-"]);
    assert_eq!(code, 5);
    assert_eq!(v["error"]["code"], "invalid_value");

    // Inline note bodies starting with '-' work alongside flags.
    let (code, v) = run_json(
        &w,
        Some("agent-1"),
        None,
        &["note", "T-1", "-5 tests still failing after rebase"],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["note"]["body"], "-5 tests still failing after rebase");

    let (code, v) = run_json(
        &w,
        Some("agent-1"),
        None,
        &["note", "T-1", "--kind", "finding", "--json output is wrong"],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["note"]["kind"], "finding");
    assert_eq!(v["note"]["body"], "--json output is wrong");

    assert_eq!(
        w.event_kinds("alpha", "T-1"),
        ["created", "note", "note", "note", "note", "note", "note"]
    );
}

// ------------------------------------------------------------ triage & cancel

#[test]
fn triage_accepts_multiple_ids_is_atomic_and_only_from_open() {
    let w = world();
    run_json(&w, None, None, &["add", "one"]); // T-1
    run_json(&w, None, None, &["add", "two"]); // T-2
    run_json(&w, None, None, &["add", "three"]); // T-3

    // Agents are allowed to run triage when asked.
    let (code, v) = run_json(
        &w,
        Some("agent-1"),
        None,
        &["triage", "T-1", "T-2", "ready"],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["triage"], "ready");
    assert_eq!(
        v["items"],
        json!([{"id": "T-1", "changed": true}, {"id": "T-2", "changed": true}])
    );

    // Repeating triage is a no-op (no event).
    let before = events(&w);
    let (code, v) = run_json(&w, None, None, &["triage", "T-1", "ready"]);
    assert_eq!(code, 0);
    assert_eq!(v["items"], json!([{"id": "T-1", "changed": false}]));
    assert_eq!(events(&w), before);

    // Triage is refused on in_progress, done and cancelled, and rolls back the batch.
    run_json(&w, Some("agent-1"), None, &["claim", "T-1"]);
    let before = events(&w);
    let (code, v) = run_json(&w, None, None, &["triage", "T-3", "T-1", "ready"]);
    assert_eq!(code, 4);
    assert_eq!(v["error"]["code"], "invalid_transition");
    assert_eq!(events(&w), before);
    // T-3 is still backlog because the transaction rolled back.
    let (_, raw) = run_json(&w, None, None, &["show", "T-3", "--raw"]);
    assert_eq!(raw["item"]["triage"], "backlog");

    // Cancelled is terminal for triage too.
    run_json(&w, None, None, &["cancel", "T-3"]);
    let (code, v) = run_json(&w, None, None, &["triage", "T-3", "ready"]);
    assert_eq!(code, 4);
    assert_eq!(v["error"]["code"], "invalid_transition");
    assert_eq!(v["error"]["details"]["allowed"], json!([]));

    // Bad triage value is a usage error.
    let (code, v) = run_json(&w, None, None, &["triage", "T-2", "shaping"]);
    assert_eq!(code, 2);
    assert_eq!(v["error"]["code"], "usage");
}

#[test]
fn cancel_reason_rules_and_atomicity() {
    let w = world();
    // Create plans: PLAN-1 (draft) and PLAN-2 (active).
    w.sql(
        "INSERT INTO plans (project_id, id, title, status, created_at, updated_at) VALUES
           (1, 'PLAN-1', 'Draft', 'draft', 't', 't'),
           (1, 'PLAN-2', 'Active', 'active', 't', 't');",
    );
    for i in 1..=7 {
        run_json(&w, None, None, &["add", &format!("item {i}")]);
    }
    // T-1: standalone open backlog
    // T-2: standalone open ready
    // T-3: open in draft plan
    // T-4: open in active plan
    // T-5: in_progress standalone
    // T-6: done standalone
    // T-7: standalone open backlog (to test atomicity)
    run_json(&w, None, None, &["triage", "T-2", "T-5", "T-6", "ready"]);
    run_json(&w, None, None, &["claim", "T-5"]);
    run_json(&w, None, None, &["claim", "T-6"]);
    run_json(&w, None, None, &["done", "T-6"]);
    w.sql(
        "INSERT INTO edges (project_id, from_id, to_id, type, attrs, created_at) VALUES
           (1, 'T-3', 'PLAN-1', 'plan', '{\"ord\":1}', 't'),
           (1, 'T-4', 'PLAN-2', 'plan', '{\"ord\":1}', 't');",
    );

    // Optional reason: standalone backlog, standalone ready, open in draft plan.
    let (code, v) = run_json(&w, Some("agent-1"), None, &["cancel", "T-1", "T-2", "T-3"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["reason"], Value::Null);
    assert_eq!(v["items"].as_array().unwrap().len(), 3);

    // Required reason: open in active plan, in_progress, done.
    for id in ["T-4", "T-5", "T-6"] {
        let before = events(&w);
        // Include T-7 first to prove atomicity: failure on `id` rolls back T-7 too.
        let (code, v) = run_json(&w, None, None, &["cancel", "T-7", id]);
        assert_eq!(code, 5, "{id}: {v}");
        assert_eq!(v["error"]["code"], "reason_required");
        assert_eq!(v["error"]["details"]["id"], id);
        assert_eq!(events(&w), before);
        let (_, raw) = run_json(&w, None, None, &["show", "T-7", "--raw"]);
        assert_eq!(raw["item"]["state"], "open");
    }

    // With --reason, all three succeed and record the reason in events.
    let (code, v) = run_json(
        &w,
        None,
        None,
        &["cancel", "T-4", "T-5", "T-6", "--reason", "scope cut"],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["reason"], "scope cut");

    let conn = rusqlite::Connection::open(w.home.path().join("store.db")).unwrap();
    let payload: String = conn
        .query_row(
            "SELECT payload FROM events WHERE subject_id = 'T-5' AND kind = 'cancelled'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let parsed: Value = serde_json::from_str(&payload).unwrap();
    assert_eq!(parsed["from"], "in_progress");
    assert_eq!(parsed["reason"], "scope cut");

    // Cancelling an already-cancelled item fails with invalid_transition.
    let (code, v) = run_json(&w, None, None, &["cancel", "T-1", "--reason", "again"]);
    assert_eq!(code, 4);
    assert_eq!(v["error"]["code"], "invalid_transition");
    assert_eq!(v["error"]["details"]["allowed"], json!([]));

    // Whitespace-only --reason is rejected.
    let (code, v) = run_json(&w, None, None, &["cancel", "T-7", "--reason", "   "]);
    assert_eq!(code, 5);
    assert_eq!(v["error"]["code"], "invalid_value");

    // Duplicate IDs in a single call are deduplicated (no false invalid_transition).
    let (code, v) = run_json(&w, None, None, &["cancel", "T-7", "T-7"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["items"].as_array().unwrap().len(), 1);
}

#[test]
fn done_with_pending_check_is_not_yet_accepted() {
    let w = world();
    run_json(&w, None, None, &["add", "Checked task"]); // T-1
    // Attach an unimplemented check (`code-review`), which evaluates as pending.
    w.sql("UPDATE items SET checks = '[\"code-review\"]' WHERE id = 'T-1'");
    run_json(&w, None, None, &["triage", "T-1", "ready"]);
    run_json(&w, Some("agent-1"), None, &["claim", "T-1"]);

    let (code, text) = run_text(
        &w,
        Some("agent-1"),
        None,
        &["done", "T-1", "--handoff", &full_handoff()],
    );
    assert_eq!(code, 0, "{text}");
    assert_eq!(text, "done T-1 (awaiting checks)\n");

    let (_, status) = run_json(&w, None, None, &["status"]);
    assert_eq!(status["columns"]["awaiting_checks"], 1);
    assert_eq!(status["columns"]["accepted"], 0);
}

#[test]
fn edge_cases_bad_inputs_flag_positions_and_shared_clock() {
    let w = world();
    run_json(&w, None, None, &["add", "Task"]); // T-1
    run_json(&w, None, None, &["triage", "T-1", "T-1", "ready"]);

    // Missing items return item_not_found (exit 3); bad refs return bad_ref (exit 2).
    for args in [
        vec!["claim", "T-99"],
        vec!["release", "T-99"],
        vec!["done", "T-99"],
        vec!["note", "T-99", "hi"],
        vec!["triage", "T-99", "ready"],
        vec!["cancel", "T-99"],
    ] {
        let (code, v) = run_json(&w, None, None, &args);
        assert_eq!(
            (code, v["error"]["code"].as_str()),
            (3, Some("item_not_found")),
            "{args:?}"
        );
    }
    for args in [
        vec!["claim", "PLAN-1"],
        vec!["done", "T-1@accepted"],
        vec!["triage", "bogus", "ready"],
        vec!["cancel", "bogus"],
    ] {
        let (code, v) = run_json(&w, None, None, &args);
        assert_eq!(
            (code, v["error"]["code"].as_str()),
            (2, Some("bad_ref")),
            "{args:?}"
        );
    }

    // Triage with no ready|backlog target is a usage error.
    let (code, v) = run_json(&w, None, None, &["triage", "T-1"]);
    assert_eq!((code, v["error"]["code"].as_str()), (2, Some("usage")));

    // Conflicting --handoff and --handoff-file is a usage error.
    let (code, v) = run_json(
        &w,
        None,
        None,
        &["done", "T-1", "--handoff", "x", "--handoff-file", "y"],
    );
    assert_eq!((code, v["error"]["code"].as_str()), (2, Some("usage")));

    // Missing --handoff-file fails with bad_path (exit 5).
    run_json(&w, None, None, &["claim", "T-1"]);
    let (code, v) = run_json(
        &w,
        None,
        None,
        &["done", "T-1", "--handoff-file", "/nonexistent/handoff.md"],
    );
    assert_eq!((code, v["error"]["code"].as_str()), (5, Some("bad_path")));
    run_json(&w, None, None, &["release", "T-1"]);

    // Note flags work in either order (before or after body).
    let (code, v) = run_json(
        &w,
        None,
        None,
        &["note", "T-1", "assuming ok", "--kind", "assumption"],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["note"]["kind"], "assumption");
    let (code, v) = run_json(
        &w,
        None,
        Some("stuck on docs\n"),
        &["note", "--kind", "gap", "T-1", "-"],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["note"]["kind"], "gap");

    // Shared clock: claim at 09:00, note at 11:55, status at 12:00 shows exact ages.
    let out = w
        .shogen(&w.root())
        .env("SHOGEN_NOW", "2026-11-28T09:00:00Z")
        .args(["--project", "alpha", "claim", "T-1", "--as", "agent-9"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let out = w
        .shogen(&w.root())
        .env("SHOGEN_NOW", "2026-11-28T11:55:00Z")
        .args([
            "--project",
            "alpha",
            "note",
            "T-1",
            "working",
            "--as",
            "agent-9",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    let (code, status_text) = run_text(&w, None, None, &["status"]);
    assert_eq!(code, 0);
    assert!(
        status_text.contains("(agent-9, claimed 3h ago, last event 5m ago)"),
        "{status_text}"
    );

    // Invalid SHOGEN_NOW fails with usage on lifecycle commands too.
    let out = w
        .shogen(&w.root())
        .env("SHOGEN_NOW", "not-a-time")
        .args(["--json", "--project", "alpha", "note", "T-1", "x"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["error"]["code"], "usage");
}

// ----------------------------------------------------------------- snapshots

#[test]
fn lifecycle_text_snapshot() {
    let w = world();
    run_json(&w, None, None, &["add", "Ship lifecycle"]); // T-1
    run_json(&w, None, None, &["add", "Extra"]); // T-2

    let (_, triage_text) = run_text(&w, None, None, &["triage", "T-1", "T-2", "ready"]);
    let (_, claim_text) = run_text(&w, Some("agent-1"), None, &["claim", "T-1"]);
    let (_, note_text) = run_text(
        &w,
        Some("agent-1"),
        None,
        &["note", "T-1", "--kind", "finding", "checked lock order"],
    );
    let partial = full_handoff().replace("## Verification\n- done\n\n", "");
    let (_, release_text) = run_text(
        &w,
        Some("agent-1"),
        Some(&partial),
        &["release", "T-1", "--handoff", "-"],
    );
    run_json(&w, Some("agent-2"), None, &["claim", "T-1"]);
    let (_, done_text) = run_text(
        &w,
        Some("agent-2"),
        Some(&partial),
        &["done", "T-1", "--handoff", "-"],
    );
    let (_, cancel_text) = run_text(&w, None, None, &["cancel", "T-2", "--reason", "not needed"]);

    insta::assert_snapshot!(format!(
        "{triage_text}---\n{claim_text}---\n{note_text}---\n{release_text}---\n{done_text}---\n{cancel_text}"
    ));
}

#[test]
fn lifecycle_json_snapshot() {
    let w = world();
    run_json(&w, None, None, &["add", "Ship lifecycle"]); // T-1
    run_json(&w, None, None, &["add", "Extra"]); // T-2

    let (_, triage) = run_json(&w, None, None, &["triage", "T-1", "T-2", "ready"]);
    let (_, claim) = run_json(&w, Some("agent-1"), None, &["claim", "T-1"]);
    let (_, note) = run_json(
        &w,
        Some("agent-1"),
        None,
        &["note", "T-1", "--kind", "finding", "checked lock order"],
    );
    let partial = full_handoff().replace("## Verification\n- done\n\n", "");
    let (_, release) = run_json(
        &w,
        Some("agent-1"),
        Some(&partial),
        &["release", "T-1", "--handoff", "-"],
    );
    run_json(&w, Some("agent-2"), None, &["claim", "T-1"]);
    let (_, done) = run_json(
        &w,
        Some("agent-2"),
        Some(&partial),
        &["done", "T-1", "--handoff", "-"],
    );
    let (_, cancel) = run_json(&w, None, None, &["cancel", "T-2", "--reason", "not needed"]);

    insta::assert_json_snapshot!(json!({
        "triage": triage,
        "claim": claim,
        "note": note,
        "release": release,
        "done": done,
        "cancel": cancel,
    }));
}
