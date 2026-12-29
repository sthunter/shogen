//! Unit tests for building and rendering the slice, over fixture snapshots.

use super::*;
use crate::derive::evaluate;
use crate::derive::fixture::{Fx, id, test_registry};
use crate::model::{PlanRecord, PlanVersion};

const NOW: &str = "2026-11-28T12:00:00Z";

fn now() -> Timestamp {
    NOW.parse().unwrap()
}

fn note(n: i64, item: &str, kind: NoteKind, subkind: Option<HandoffSubkind>, body: &str) -> Note {
    Note {
        id: n,
        item_id: id(item),
        kind,
        subkind,
        body: body.to_string(),
        author: "agent-1".to_string(),
        created_at: "2026-11-28T09:00:00.000Z".to_string(),
    }
}

fn plan_record(goal: &str) -> PlanRecord {
    PlanRecord {
        id: id("PLAN-1"),
        title: "Title of PLAN-1".to_string(),
        checks: Vec::new(),
        item_checks: Vec::new(),
        merge_target: None,
        goal: goal.to_string(),
        constraints: String::new(),
        non_goals: String::new(),
        success_criteria: String::new(),
        track: None,
        created_at: "t".to_string(),
        updated_at: "t".to_string(),
    }
}

fn loaded(fx: Fx, notes: Vec<Note>, plan: Option<PlanRecord>) -> Loaded {
    let snapshot = fx.build();
    let eval = evaluate(&snapshot, &test_registry(), now());
    let version = plan.as_ref().map(|_| PlanVersion {
        version: 3,
        base_version: None,
        source_path: None,
        source_sha256: "x".to_string(),
        imported_at: "t".to_string(),
    });
    Loaded {
        snapshot,
        eval,
        notes,
        plan,
        version,
    }
}

fn keys(slice: &Slice) -> Vec<String> {
    slice
        .sections
        .iter()
        .map(|s| {
            serde_json::to_value(s).unwrap()["key"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect()
}

/// T-3 in PLAN-1, depending on T-2 (done, with a handoff), which depends
/// on T-1. T-4 depends on T-3; T-5 is an in-progress sibling with no path to
/// T-3; T-6 is a sibling that is also downstream.
fn busy() -> Loaded {
    let fx = Fx::new()
        .plan("PLAN-1", &[])
        .state("T-1", State::Done)
        .state("T-2", State::Done)
        .item("T-3", |i| {
            i.risk = Some(Risk::High);
            i.risk_reason = Some("touches real data".to_string());
            i.spec = "Do the thing.".to_string();
        })
        .item("T-4", |_| {})
        .state("T-5", State::InProgress)
        .item("T-6", |_| {})
        .dep("T-2", "T-1")
        .dep("T-3", "T-2")
        .dep("T-4", "T-3")
        .dep("T-6", "T-3")
        .in_plan("T-1", "PLAN-1", 1)
        .in_plan("T-2", "PLAN-1", 2)
        .in_plan("T-3", "PLAN-1", 3)
        .in_plan("T-4", "PLAN-1", 4)
        .in_plan("T-5", "PLAN-1", 5)
        .in_plan("T-6", "PLAN-1", 6);
    let notes = vec![
        note(
            1,
            "T-2",
            NoteKind::Handoff,
            Some(HandoffSubkind::Release),
            "first try",
        ),
        note(
            2,
            "T-2",
            NoteKind::Handoff,
            Some(HandoffSubkind::Done),
            "## Summary\nDone it.",
        ),
        note(
            3,
            "T-3",
            NoteKind::Handoff,
            Some(HandoffSubkind::Release),
            "ran out of context",
        ),
        note(4, "T-3", NoteKind::Finding, None, "the parser drops tabs"),
    ];
    loaded(fx, notes, Some(plan_record("Ship it.")))
}

#[test]
fn a_fresh_standalone_item_has_only_the_item_and_readiness() {
    let l = loaded(Fx::new().item("T-1", |_| {}), Vec::new(), None);
    let slice = build(&l, &id("T-1")).unwrap();
    assert_eq!(keys(&slice), ["item", "readiness"]);
}

#[test]
fn sections_come_in_order() {
    let slice = build(&busy(), &id("T-3")).unwrap();
    assert_eq!(
        keys(&slice),
        [
            "item",
            "plan",
            "readiness",
            "upstream",
            "release_handoffs",
            "notes",
            "pointers"
        ]
    );
}

#[test]
fn upstream_shows_its_latest_handoff_and_pointers_list_each_item_once() {
    let slice = build(&busy(), &id("T-3")).unwrap();
    let Some(Section::Upstream { items }) = slice
        .sections
        .iter()
        .find(|s| matches!(s, Section::Upstream { .. }))
    else {
        panic!("no upstream section");
    };
    assert_eq!(items.len(), 1);
    assert!(items[0].accepted);
    let handoff = items[0].latest_handoff.as_ref().unwrap();
    assert_eq!(
        (handoff.id, handoff.subkind),
        (2, Some(HandoffSubkind::Done))
    );

    let Some(Section::Pointers(p)) = slice.sections.last() else {
        panic!("no pointers");
    };
    let ids_of =
        |list: &[Pointer]| -> Vec<String> { list.iter().map(|p| p.id.to_string()).collect() };
    assert_eq!(ids_of(&p.downstream), ["T-4", "T-6"]);
    assert_eq!(ids_of(&p.upstream_transitive), ["T-1"]);
    assert_eq!(ids_of(&p.in_progress_independent), ["T-5"]);
    // T-1, T-2, T-4, T-5 and T-6 are all listed elsewhere already.
    assert!(p.siblings.is_empty());
}

#[test]
fn release_handoffs_and_other_notes_are_separate() {
    let slice = build(&busy(), &id("T-3")).unwrap();
    let mut releases = 0;
    let mut others = 0;
    for s in &slice.sections {
        match s {
            Section::ReleaseHandoffs { notes } => releases = notes.len(),
            Section::Notes { notes } => others = notes.len(),
            _ => {}
        }
    }
    assert_eq!((releases, others), (1, 1));
}

#[test]
fn long_header_parts_are_cut_at_a_line_with_a_pointer() {
    let line = "x".repeat(99);
    let goal = vec![line; 30].join("\n"); // 3,000 characters
    let fx = Fx::new()
        .plan("PLAN-1", &[])
        .item("T-1", |_| {})
        .in_plan("T-1", "PLAN-1", 1);
    let l = loaded(fx, Vec::new(), Some(plan_record(&goal)));
    let slice = build(&l, &id("T-1")).unwrap();
    let Some(Section::Plan(plan)) = slice.sections.get(1) else {
        panic!("no plan section");
    };
    assert!(plan.goal.truncated);
    assert_eq!(
        plan.goal.text.chars().count(),
        15 * 100 - 1,
        "15 whole lines"
    );
    assert!(!plan.constraints.truncated);
    let text = render_show(&slice, now()).text;
    assert!(text.contains("## Plan: PLAN-1 v3: Title of PLAN-1"));
    assert!(text.contains("… (cut; full text: `shogen plan show PLAN-1`)"));
}

#[test]
fn long_constraints_are_never_cut() {
    let long = vec!["x".repeat(99); 30].join("\n"); // 3,000 characters
    let constraints = format!("{long}\nlast constraint");
    let mut record = plan_record(&long);
    record.constraints = constraints.clone();
    record.non_goals = long.clone();
    record.success_criteria = long;
    let fx = Fx::new()
        .plan("PLAN-1", &[])
        .item("T-1", |_| {})
        .in_plan("T-1", "PLAN-1", 1);
    let slice = build(&loaded(fx, Vec::new(), Some(record)), &id("T-1")).unwrap();

    let show = render_show(&slice, now());
    for text in [&show.text, &render_prompt(&slice, now()).text] {
        // Whole, and followed directly by the next heading: no "cut" line.
        assert!(text.contains(&format!("{constraints}\n\n### Non-goals")));
        assert_eq!(text.matches("… (cut;").count(), 3, "the other three parts");
    }
    let json = serde_json::to_value(&show).unwrap();
    let plan = &json["sections"][1];
    assert_eq!(
        plan["constraints"],
        serde_json::json!({ "text": constraints, "truncated": false })
    );
    for part in ["goal", "non_goals", "success_criteria"] {
        assert_eq!(plan[part]["truncated"], true, "{part}");
    }
}

#[test]
fn cap_without_a_late_line_break_cuts_at_the_limit() {
    let c = cap(&"y".repeat(20), 10);
    assert_eq!((c.text.as_str(), c.truncated), ("yyyyyyyyyy", true));
    let c = cap("short", 10);
    assert_eq!((c.text.as_str(), c.truncated), ("short", false));
}

#[test]
fn notes_are_quoted_so_their_headings_stay_inside() {
    let text = render_show(&build(&busy(), &id("T-3")).unwrap(), now()).text;
    assert!(text.contains("> ## Summary\n> Done it."));
    assert!(text.contains("Latest handoff (done, by agent-1, 3h ago):"));
    assert!(!text.contains("## Protocol"), "show has no protocol");
}

#[test]
fn prompt_adds_preamble_and_protocol_and_hashes_its_text() {
    let slice = build(&busy(), &id("T-3")).unwrap();
    let r = render_prompt(&slice, now());
    assert!(
        r.text
            .starts_with("You are picking up T-3 in project fixture.")
    );
    assert!(r.text.contains("`shogen claim T-3 --as <actor>`"));
    assert!(
        r.text
            .contains("**This item is high risk** (touches real data).")
    );
    assert!(r.text.contains("## Verification"));
    assert!(!r.text.contains("shogen next"));
    assert_eq!(r.size_chars, r.text.chars().count());
    assert_eq!(r.sha256, crate::plan::sha256_hex(&r.text));
    // The prompt is the preamble, the show text, then the protocol.
    let show = render_show(&slice, now()).text;
    assert!(r.text.contains(show.trim_end()));
}

#[test]
fn ordinary_items_get_no_high_risk_line() {
    let l = loaded(Fx::new().item("T-1", |_| {}), Vec::new(), None);
    let r = render_prompt(&build(&l, &id("T-1")).unwrap(), now());
    assert!(!r.text.contains("high risk"));
}

#[test]
fn operator_items_replace_the_protocol_with_one_line() {
    let l = loaded(Fx::new().item("OP-1", |_| {}), Vec::new(), None);
    let r = render_prompt(&build(&l, &id("OP-1")).unwrap(), now());
    let protocol = r.protocol.unwrap();
    assert_eq!(
        protocol,
        "## Protocol\n\nThis item is the operator's to complete. Don't claim it or start work on it."
    );
    assert!(!r.text.contains("shogen claim"));
    assert!(!r.text.contains("Handoff template"));
}

#[test]
fn unknown_item_is_not_found() {
    let l = loaded(Fx::new(), Vec::new(), None);
    assert!(matches!(
        build(&l, &id("T-9")),
        Err(Error::ItemNotFound { .. })
    ));
}

#[test]
fn an_in_progress_item_is_continued_not_claimed() {
    let fx = Fx::new().item("T-1", |i| {
        i.state = State::InProgress;
        i.owner = Some("agent-1".to_string());
    });
    let l = loaded(fx, Vec::new(), None);
    let r = render_prompt(&build(&l, &id("T-1")).unwrap(), now());
    assert!(
        r.text
            .starts_with("You are continuing T-1 in project fixture.")
    );
    assert!(
        r.text
            .contains("It is already claimed by agent-1: don't claim it again.")
    );
    assert!(
        r.text
            .contains("1. Already claimed by agent-1. Don't claim it again")
    );
    assert!(!r.text.contains("shogen claim"));
    assert!(
        r.text
            .contains("`shogen done T-1 --as <actor> --handoff -`")
    );
}

#[test]
fn done_and_cancelled_items_have_nothing_to_pick_up() {
    for (state, name) in [(State::Done, "done"), (State::Cancelled, "cancelled")] {
        let l = loaded(Fx::new().state("T-1", state), Vec::new(), None);
        let r = render_prompt(&build(&l, &id("T-1")).unwrap(), now());
        assert!(
            r.text
                .contains(&format!("T-1 is {name}: there is nothing to pick up."))
        );
        assert_eq!(
            r.protocol.unwrap(),
            format!("## Protocol\n\nT-1 is {name}. Don't claim it or start work on it.")
        );
        assert!(!r.text.contains("shogen claim"), "{name}");
        assert!(!r.text.contains("Handoff template"), "{name}");
    }
}

#[test]
fn a_pending_revision_shows_in_the_item_section() {
    let revised =
        serde_json::json!({"plan": "PLAN-1", "version": 2, "fields": ["spec", "depends"]});
    let fx = Fx::new()
        .item("T-1", |i| {
            i.state = State::InProgress;
            i.source_plan_version = Some(1);
        })
        .event("T-1", "revision_pending", revised);
    let l = loaded(fx, Vec::new(), None);
    let slice = build(&l, &id("T-1")).unwrap();
    let json = serde_json::to_value(&slice.sections[0]).unwrap();
    assert_eq!(
        json["pending_revision"],
        serde_json::json!({"plan": "PLAN-1", "version": 2, "fields": ["spec", "depends"]})
    );
    for text in [
        render_show(&slice, now()).text,
        render_prompt(&slice, now()).text,
    ] {
        assert!(
            text.contains(
                "Revision pending: PLAN-1 v2 changes spec, depends. The item started before \
                 that version, so the text here is the earlier one; the operator decides \
                 whether the revision applies."
            ),
            "{}",
            text
        );
    }
}

#[test]
fn no_pending_revision_leaves_no_line_or_field() {
    // Resolved: the item already comes from v2.
    let revised = serde_json::json!({"plan": "PLAN-1", "version": 2, "fields": ["spec"]});
    let fx = Fx::new()
        .item("T-1", |i| {
            i.state = State::InProgress;
            i.source_plan_version = Some(2);
        })
        .event("T-1", "revision_pending", revised);
    let l = loaded(fx, Vec::new(), None);
    let slice = build(&l, &id("T-1")).unwrap();
    let json = serde_json::to_value(&slice.sections[0]).unwrap();
    assert!(json.get("pending_revision").is_none());
    assert!(!render_show(&slice, now()).text.contains("Revision pending"));
}

fn note_at(
    n: i64,
    item: &str,
    kind: NoteKind,
    subkind: Option<HandoffSubkind>,
    created_at: &str,
    body: &str,
) -> Note {
    Note {
        created_at: created_at.to_string(),
        ..note(n, item, kind, subkind, body)
    }
}

fn upstream_entry(slice: &Slice) -> &UpstreamEntry {
    let Some(Section::Upstream { items }) = slice
        .sections
        .iter()
        .find(|s| matches!(s, Section::Upstream { .. }))
    else {
        panic!("no upstream section");
    };
    assert_eq!(items.len(), 1);
    &items[0]
}

#[test]
fn upstream_later_findings_appear_after_done_handoff_in_slice_and_rendered_text() {
    let fx = Fx::new()
        .state("T-2", State::Done)
        .item("T-3", |_| {})
        .dep("T-3", "T-2");
    let notes = vec![
        note_at(
            1,
            "T-2",
            NoteKind::Handoff,
            Some(HandoffSubkind::Done),
            "2026-11-28T09:00:00.000Z",
            "## Summary\nInitial done.",
        ),
        note_at(
            2,
            "T-2",
            NoteKind::Progress,
            None,
            "2026-11-28T09:30:00.000Z",
            "Working on review fix",
        ),
        note_at(
            3,
            "T-2",
            NoteKind::Finding,
            None,
            "2026-11-28T10:00:00.000Z",
            "## Fix\nChanged return type.",
        ),
        note_at(
            4,
            "T-2",
            NoteKind::Finding,
            None,
            "2026-11-28T11:00:00.000Z",
            "Updated downstream caller.",
        ),
    ];
    let l = loaded(fx, notes, None);
    let slice = build(&l, &id("T-3")).unwrap();
    let up = upstream_entry(&slice);
    let ids: Vec<i64> = up.later_findings.iter().map(|n| n.id).collect();
    assert_eq!(ids, [3, 4]);

    let expected_block = "\
Later findings:

Finding (by agent-1, 2h ago):

> ## Fix
> Changed return type.

Finding (by agent-1, 1h ago):

> Updated downstream caller.";
    for text in [
        render_show(&slice, now()).text,
        render_prompt(&slice, now()).text,
    ] {
        assert!(text.contains(expected_block), "{text}");
        assert!(!text.contains("Working on review fix"), "{text}");
    }
}

#[test]
fn upstream_findings_before_latest_done_handoff_are_excluded_from_later_findings() {
    let fx = Fx::new()
        .state("T-2", State::Done)
        .item("T-3", |_| {})
        .dep("T-3", "T-2");
    let notes = vec![
        note_at(
            1,
            "T-2",
            NoteKind::Finding,
            None,
            "2026-11-28T08:00:00.000Z",
            "pre-done finding",
        ),
        note_at(
            2,
            "T-2",
            NoteKind::Handoff,
            Some(HandoffSubkind::Done),
            "2026-11-28T09:00:00.000Z",
            "## Summary\nFirst done.",
        ),
        note_at(
            3,
            "T-2",
            NoteKind::Finding,
            None,
            "2026-11-28T09:00:00.000Z",
            "between first and second done",
        ),
        note_at(
            4,
            "T-2",
            NoteKind::Handoff,
            Some(HandoffSubkind::Done),
            "2026-11-28T10:00:00.000Z",
            "## Summary\nSecond done.",
        ),
        note_at(
            5,
            "T-2",
            NoteKind::Finding,
            None,
            "2026-11-28T10:00:00.000Z",
            "same timestamp, higher id",
        ),
    ];
    let l = loaded(fx, notes, None);
    let slice = build(&l, &id("T-3")).unwrap();
    let up = upstream_entry(&slice);
    let ids: Vec<i64> = up.later_findings.iter().map(|n| n.id).collect();
    assert_eq!(ids, [5]);
}

#[test]
fn upstream_without_post_done_findings_omits_later_findings_from_json_and_text() {
    let slice = build(&busy(), &id("T-3")).unwrap();
    let up = upstream_entry(&slice);
    assert!(up.later_findings.is_empty());
    let json = serde_json::to_value(up).unwrap();
    assert!(json.get("later_findings").is_none());
    let text = render_show(&slice, now()).text;
    assert!(!text.contains("Later findings:"));

    // A done upstream with no done handoff note leaves later_findings empty.
    let fx = Fx::new()
        .state("T-2", State::Done)
        .item("T-3", |_| {})
        .dep("T-3", "T-2");
    let notes = vec![note_at(
        1,
        "T-2",
        NoteKind::Finding,
        None,
        "2026-11-28T11:00:00.000Z",
        "finding without done handoff",
    )];
    let no_handoff_slice = build(&loaded(fx, notes, None), &id("T-3")).unwrap();
    let no_handoff_up = upstream_entry(&no_handoff_slice);
    assert!(no_handoff_up.later_findings.is_empty());
    assert!(
        serde_json::to_value(no_handoff_up)
            .unwrap()
            .get("later_findings")
            .is_none()
    );
    assert!(
        !render_show(&no_handoff_slice, now())
            .text
            .contains("Later findings:")
    );
}

#[test]
fn show_json_omits_text_while_prompt_json_keeps_text_size_chars_and_sha256() {
    let slice = build(&busy(), &id("T-3")).unwrap();
    let show = render_show(&slice, now());
    let prompt = render_prompt(&slice, now());

    let show_json = serde_json::to_value(&show).unwrap();
    assert!(show_json.get("text").is_none(), "{show_json}");
    assert_eq!(show_json["size_chars"], show.size_chars);
    assert_eq!(show_json["sha256"], show.sha256);

    let prompt_json = serde_json::to_value(&prompt).unwrap();
    assert_eq!(prompt_json["text"], prompt.text);
    assert_eq!(prompt_json["size_chars"], prompt.size_chars);
    assert_eq!(prompt_json["sha256"], prompt.sha256);
}

#[test]
fn item_section_includes_owner_and_claimed_at_when_claimed_and_omits_when_unclaimed() {
    let unclaimed = loaded(Fx::new().item("T-1", |_| {}), Vec::new(), None);
    let unclaimed_slice = build(&unclaimed, &id("T-1")).unwrap();
    let unclaimed_item = serde_json::to_value(&unclaimed_slice.sections[0]).unwrap();
    assert!(unclaimed_item.get("owner").is_none(), "{unclaimed_item}");
    assert!(
        unclaimed_item.get("claimed_at").is_none(),
        "{unclaimed_item}"
    );

    let claimed = loaded(
        Fx::new().item("T-1", |i| {
            i.state = State::InProgress;
            i.owner = Some("agent-1".to_string());
            i.claimed_at = Some("2026-11-28T10:30:00.000Z".to_string());
        }),
        Vec::new(),
        None,
    );
    let claimed_slice = build(&claimed, &id("T-1")).unwrap();
    let claimed_item = serde_json::to_value(&claimed_slice.sections[0]).unwrap();
    assert_eq!(claimed_item["owner"], "agent-1");
    assert_eq!(claimed_item["claimed_at"], "2026-11-28T10:30:00.000Z");
}

#[test]
fn independent_scopes_plan_items_and_populates_plan_id() {
    let fx = Fx::new()
        .plan("PLAN-1", &[])
        .plan("PLAN-2", &[])
        .item("T-1", |_| {})
        .item("T-2", |_| {})
        .item("T-3", |_| {})
        .item("T-4", |_| {})
        .item("T-5", |_| {})
        .state("T-6", State::Done)
        .item("T-7", |_| {})
        .item("T-8", |_| {})
        .dep("T-3", "T-1")
        .dep("T-8", "T-5")
        .in_plan("T-1", "PLAN-1", 1)
        .in_plan("T-2", "PLAN-1", 2)
        .in_plan("T-3", "PLAN-1", 3)
        .in_plan("T-6", "PLAN-1", 4)
        .in_plan("T-4", "PLAN-2", 1);
    let snapshot = fx.build();
    let eval = evaluate(&snapshot, &test_registry(), now());

    // Plan item T-1: only unfinished independent items in PLAN-1 (T-2).
    let plan_scoped = independent_for(&snapshot, &eval, &id("T-1"));
    let plan_ids: Vec<String> = plan_scoped.items.iter().map(|e| e.id.to_string()).collect();
    assert_eq!(plan_ids, ["T-2"]);
    assert_eq!(plan_scoped.items[0].plan, Some(id("PLAN-1")));
    let plan_json = serde_json::to_value(&plan_scoped).unwrap();
    assert_eq!(plan_json["items"][0]["plan"], "PLAN-1");

    // Standalone item T-5: project-wide unfinished independent items with plan populated when in a plan.
    let standalone = independent_for(&snapshot, &eval, &id("T-5"));
    let standalone_ids: Vec<String> = standalone.items.iter().map(|e| e.id.to_string()).collect();
    assert_eq!(standalone_ids, ["T-1", "T-2", "T-3", "T-4", "T-7"]);
    assert_eq!(standalone.items[0].plan, Some(id("PLAN-1")));
    assert_eq!(standalone.items[3].plan, Some(id("PLAN-2")));
    assert_eq!(standalone.items[4].plan, None);

    let standalone_json = serde_json::to_value(&standalone).unwrap();
    assert_eq!(standalone_json["items"][0]["plan"], "PLAN-1");
    assert_eq!(standalone_json["items"][3]["plan"], "PLAN-2");
    assert!(
        standalone_json["items"][4].get("plan").is_none(),
        "{standalone_json}"
    );
}
