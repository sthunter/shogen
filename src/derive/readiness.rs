//! Readiness: can an item be claimed now, and if not, why not.
//!
//! The answer is `ready` plus one line per precondition, each `ok` or not,
//! which the context slice prints as is (5.5):
//! - the state is `open`;
//! - the item's plan exists (if it belongs to one) and the item is still in
//!   its plan's latest version (not orphaned);
//! - each upstream in `depends` is accepted, or waived for this item
//!   (`waive --dep`, T-10).
//!
//! Readiness answers "can this item be claimed right now?" identically for
//! plan items and standalone items. Whether an open item shows up on the
//! board (`Ready`/`Upcoming`/`Blocked`) or in `Backlog` is decided separately
//! by `columns::placement`.
//!
//! Every waiver that lets the item go ahead gets its own `ok` line with its
//! reason: a dependency waiver replaces the upstream's line, and each waived
//! check on an upstream follows that upstream's line, accepted or not.

use std::collections::BTreeMap;

use serde::Serialize;

use super::Snapshot;
use super::checks::{CheckOutcome, Outcome, dep_waiver, is_accepted};
use crate::model::{Item, ItemId, Named, State};

/// Why a failing precondition fails, which decides the item's column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// Nothing: the precondition holds.
    None,
    /// An upstream is not accepted yet. Waiting is normal (Upcoming).
    Waiting,
    /// Something is wrong and won't fix itself: a cancelled or missing
    /// upstream, a missing plan, or an item orphaned by a re-import (Blocked).
    Wrong,
    /// Anything else: not open.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Precondition {
    pub ok: bool,
    pub text: String,
    #[serde(skip)]
    pub problem: Problem,
}

impl Precondition {
    fn ok(text: String) -> Precondition {
        Precondition {
            ok: true,
            text,
            problem: Problem::None,
        }
    }

    fn fails(problem: Problem, text: String) -> Precondition {
        Precondition {
            ok: false,
            text,
            problem,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Readiness {
    pub ready: bool,
    pub preconditions: Vec<Precondition>,
}

/// Readiness of `item`. `checks` holds every item's check outcomes, which is
/// how an upstream's acceptance is looked up.
pub fn readiness(
    snapshot: &Snapshot,
    item: &Item,
    checks: &BTreeMap<ItemId, Vec<CheckOutcome>>,
) -> Readiness {
    let mut pre = Vec::new();

    pre.push(if item.state == State::Open {
        Precondition::ok("state is open".to_string())
    } else {
        Precondition::fails(
            Problem::Other,
            format!("state is {}, not open", item.state.as_str()),
        )
    });

    // Only shown when it fails: a dangling plan edge or an item dropped from
    // its plan by a re-import is the operator's to fix, so it is Blocked.
    if let Some(slot) = snapshot.plan_of.get(&item.id) {
        if !snapshot.plans.contains_key(&slot.plan) {
            pre.push(Precondition::fails(
                Problem::Wrong,
                format!("plan {} not found", slot.plan),
            ));
        }
        if let Some(version) = slot.orphaned {
            pre.push(Precondition::fails(
                Problem::Wrong,
                format!("removed from plan {} in v{version}", slot.plan),
            ));
        }
    }

    for up in snapshot.upstreams(&item.id) {
        pre.extend(upstream(snapshot, &item.id, up, checks));
    }

    Readiness {
        ready: pre.iter().all(|p| p.ok),
        preconditions: pre,
    }
}

/// The lines for one upstream of `dependent`: usually one, plus one per
/// waived check when the upstream is accepted.
fn upstream(
    snapshot: &Snapshot,
    dependent: &ItemId,
    up: &ItemId,
    checks: &BTreeMap<ItemId, Vec<CheckOutcome>>,
) -> Vec<Precondition> {
    // A dependency waiver wins over whatever the upstream's state is: the
    // operator said this item goes ahead without it.
    if let Some(reason) = dep_waiver(snapshot, dependent, up) {
        return vec![Precondition::ok(format!("{up} waived: {reason}"))];
    }
    let Some(item) = snapshot.item(up) else {
        // The edge validator never lets this in, so a damaged store is the
        // only cause: something is wrong, so the dependent shows as Blocked.
        return vec![Precondition::fails(
            Problem::Wrong,
            format!("{up} upstream not found"),
        )];
    };
    let outcomes = checks.get(up).map(Vec::as_slice).unwrap_or_default();
    // Each waived check follows the upstream's own line, whether or not the
    // upstream is accepted yet: a waiver is shown as soon as it is made.
    let waived = outcomes
        .iter()
        .filter(|c| c.outcome == Outcome::Waived)
        .map(|c| {
            let reason = c.reason.as_deref().unwrap_or("");
            Precondition::ok(format!("{up} check {} waived: {reason}", c.name))
        });
    if is_accepted(item, outcomes) {
        let mut lines = vec![Precondition::ok(format!("{up} accepted"))];
        lines.extend(waived);
        return lines;
    }
    let line = match item.state {
        State::Cancelled => Precondition::fails(Problem::Wrong, format!("{up} upstream cancelled")),
        State::Done => {
            let named = |want: Outcome| -> Vec<&str> {
                outcomes
                    .iter()
                    .filter(|c| c.outcome == want)
                    .map(|c| c.name.as_str())
                    .collect()
            };
            let failed = named(Outcome::Failed);
            let text = if failed.is_empty() {
                format!(
                    "{up} done, awaiting check: {}",
                    named(Outcome::Pending).join(", ")
                )
            } else {
                format!("{up} done, check failed: {}", failed.join(", "))
            };
            Precondition::fails(Problem::Waiting, text)
        }
        State::Open | State::InProgress => Precondition::fails(
            Problem::Waiting,
            format!("{up} not done ({})", item.state.as_str()),
        ),
    };
    let mut lines = vec![line];
    lines.extend(waived);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::derive::columns::{Column, Placement};
    use crate::derive::evaluate;
    use crate::derive::fixture::{Fx, id, test_registry};
    use jiff::Timestamp;
    use serde_json::json;

    fn now() -> Timestamp {
        "2026-11-28T12:00:00Z".parse().unwrap()
    }

    /// (ready, failing precondition texts, placement) for `item`.
    fn check(fx: Fx, item: &str) -> (bool, Vec<String>, Placement) {
        let snap = fx.build();
        let eval = evaluate(&snap, &test_registry(), now());
        let view = eval.item(&id(item)).unwrap();
        let failing = view
            .readiness
            .preconditions
            .iter()
            .filter(|p| !p.ok)
            .map(|p| p.text.clone())
            .collect();
        (view.readiness.ready, failing, view.placement)
    }

    const UPCOMING: Placement = Placement::Column(Column::AwaitingUpstream);
    const READY: Placement = Placement::Column(Column::Ready);
    const BLOCKED: Placement = Placement::Column(Column::Blocked);

    #[test]
    #[rustfmt::skip]
    fn readiness_table() {
        use State::{Cancelled, Done, InProgress};
        let planned = || Fx::new().plan("PLAN-1", &[]);
        // A done upstream T-1 with a `tests` check, plus planned T-2 depending on it.
        let checked = || planned()
            .item("T-1", |i| { i.state = Done; i.checks = vec!["tests".into()]; })
            .in_plan("T-1", "PLAN-1", 1)
            .in_plan("T-2", "PLAN-1", 2)
            .dep("T-2", "T-1");
        let chain = || planned()
            .in_plan("T-1", "PLAN-1", 1)
            .in_plan("T-2", "PLAN-1", 2)
            .in_plan("T-3", "PLAN-1", 3)
            .dep("T-2", "T-1")
            .dep("T-3", "T-2");
        let diamond = || planned()
            .in_plan("T-1", "PLAN-1", 1)
            .in_plan("T-2", "PLAN-1", 2)
            .in_plan("T-3", "PLAN-1", 3)
            .in_plan("T-4", "PLAN-1", 4)
            .dep("T-2", "T-1")
            .dep("T-3", "T-1")
            .dep("T-4", "T-2")
            .dep("T-4", "T-3");

        // (name, fixture, item, ready, failing precondition texts, placement)
        type Case = (&'static str, Fx, &'static str, bool, &'static [&'static str], Placement);
        let cases: Vec<Case> = vec![
            ("standalone, no deps (claimable, backlog)", Fx::new().item("T-1", |_| {}), "T-1", true, &[], Placement::Backlog),
            ("standalone waits for open upstream (unclaimable, backlog)", Fx::new().item("T-1", |_| {}).item("T-2", |_| {}).dep("T-2", "T-1"), "T-2", false, &["T-1 not done (open)"], Placement::Backlog),
            ("standalone with cancelled upstream stays backlog", Fx::new().state("T-1", Cancelled).item("T-2", |_| {}).dep("T-2", "T-1"), "T-2", false, &["T-1 upstream cancelled"], Placement::Backlog),
            ("standalone with met upstream is claimable in backlog", Fx::new().state("T-1", Done).item("T-2", |_| {}).dep("T-2", "T-1"), "T-2", true, &[], Placement::Backlog),
            ("standalone operator item stays backlog", Fx::new().item("OP-1", |_| {}), "OP-1", true, &[], Placement::Backlog),
            ("chain head", chain().item("T-1", |_| {}), "T-1", true, &[], READY),
            ("chain waits for open upstream", chain().item("T-1", |_| {}).item("T-2", |_| {}), "T-2", false, &["T-1 not done (open)"], UPCOMING),
            ("chain waits two deep", chain().state("T-1", Done).item("T-2", |_| {}).item("T-3", |_| {}), "T-3", false, &["T-2 not done (open)"], UPCOMING),
            ("chain next link ready", chain().state("T-1", Done).item("T-2", |_| {}), "T-2", true, &[], READY),
            ("in-progress upstream", chain().state("T-1", InProgress).item("T-2", |_| {}), "T-2", false, &["T-1 not done (in_progress)"], UPCOMING),
            ("diamond needs both sides", diamond().state("T-1", Done).state("T-2", Done).item("T-3", |_| {}).item("T-4", |_| {}), "T-4", false, &["T-3 not done (open)"], UPCOMING),
            ("diamond both sides done", diamond().state("T-1", Done).state("T-2", Done).state("T-3", Done).item("T-4", |_| {}), "T-4", true, &[], READY),
            ("pending check holds dependents", checked().item("T-2", |_| {}), "T-2", false, &["T-1 done, awaiting check: tests"], UPCOMING),
            ("passed check releases them", checked().item("T-2", |_| {}).event("T-1", "tests_passed", json!({})), "T-2", true, &[], READY),
            ("failed check holds them", checked().item("T-2", |_| {}).event("T-1", "tests_failed", json!({})), "T-2", false, &["T-1 done, check failed: tests"], UPCOMING),
            ("waived check releases them", checked().item("T-2", |_| {}).event("T-1", "check_waived", json!({"check": "tests", "reason": "r"})), "T-2", true, &[], READY),
            ("in plan", planned().item("T-1", |_| {}).in_plan("T-1", "PLAN-1", 1), "T-1", true, &[], READY),
            ("missing plan is blocked", Fx::new().item("T-1", |_| {}).in_plan("T-1", "PLAN-1", 1), "T-1", false, &["plan PLAN-1 not found"], BLOCKED),
            ("orphaned by a re-import is blocked", planned().item("T-1", |_| {}).in_plan("T-1", "PLAN-1", 1).orphaned("T-1", 3), "T-1", false, &["removed from plan PLAN-1 in v3"], BLOCKED),
            ("cancelled upstream", chain().state("T-1", Cancelled).item("T-2", |_| {}), "T-2", false, &["T-1 upstream cancelled"], BLOCKED),
            ("missing upstream is blocked", planned().item("T-2", |_| {}).in_plan("T-2", "PLAN-1", 1).dep("T-2", "T-1"), "T-2", false, &["T-1 upstream not found"], BLOCKED),
            ("cancelled beats waiting", planned().state("T-1", Cancelled).item("T-3", |_| {}).item("T-4", |_| {}).in_plan("T-4", "PLAN-1", 1).dep("T-4", "T-1").dep("T-4", "T-3"), "T-4", false, &["T-1 upstream cancelled", "T-3 not done (open)"], BLOCKED),
            ("in progress is not ready", Fx::new().state("T-1", InProgress), "T-1", false, &["state is in_progress, not open"], Placement::Column(Column::InProgress)),
            ("done is not ready", Fx::new().state("T-1", Done), "T-1", false, &["state is done, not open"], Placement::Column(Column::Accepted)),
            ("cancelled is hidden", Fx::new().state("T-1", Cancelled), "T-1", false, &["state is cancelled, not open"], Placement::Hidden),
            // T-10: waivers and upstream changes.
            ("dependency waiver releases a waiting item", chain().item("T-1", |_| {}).item("T-2", |_| {}).event("T-2", "dep_waived", json!({"dep": "T-1", "reason": "r"})), "T-2", true, &[], READY),
            ("dependency waiver answers a cancelled upstream", chain().state("T-1", Cancelled).item("T-2", |_| {}).event("T-2", "dep_waived", json!({"dep": "T-1", "reason": "r"})), "T-2", true, &[], READY),
            ("a waiver for another upstream does not count", chain().state("T-1", Cancelled).item("T-2", |_| {}).event("T-2", "dep_waived", json!({"dep": "T-9", "reason": "r"})), "T-2", false, &["T-1 upstream cancelled"], BLOCKED),
            ("a reopen of the dependent voids its dependency waiver", chain().item("T-1", |_| {}).item("T-2", |_| {}).event("T-2", "dep_waived", json!({"dep": "T-1", "reason": "r"})).event("T-2", "reopened", json!({})), "T-2", false, &["T-1 not done (open)"], UPCOMING),
            ("reopened upstream: open again, the dependent waits", chain().item("T-1", |_| {}).item("T-2", |_| {}).event("T-1", "done", json!({})).event("T-1", "reopened", json!({"reason": "r"})), "T-2", false, &["T-1 not done (open)"], UPCOMING),
            ("reopened upstream with an in-progress dependent", chain().item("T-1", |_| {}).state("T-2", InProgress).event("T-1", "done", json!({})).event("T-2", "claimed", json!({})).event("T-1", "reopened", json!({"reason": "r"})), "T-2", false, &["state is in_progress, not open", "T-1 not done (open)"], Placement::Column(Column::InProgress)),
        ];
        for (name, fx, item, ready, failing, placement) in cases {
            let (got_ready, got_failing, got_placement) = check(fx, item);
            assert_eq!(got_ready, ready, "{name}: ready");
            assert_eq!(got_failing, failing, "{name}: failing preconditions");
            assert_eq!(got_placement, placement, "{name}: placement");
        }
    }

    /// One fixture, two moments: while the upstream is done with a pending
    /// check it is Checking and its dependent is Upcoming; once the check
    /// passes the upstream is Accepted and the dependent is Ready.
    #[test]
    fn pending_check_upstream_is_checking_while_dependent_waits() {
        let fx = || {
            Fx::new()
                .plan("PLAN-1", &[])
                .item("T-1", |i| {
                    i.state = State::Done;
                    i.checks = vec!["tests".into()];
                })
                .item("T-2", |_| {})
                .in_plan("T-1", "PLAN-1", 1)
                .in_plan("T-2", "PLAN-1", 2)
                .dep("T-2", "T-1")
        };
        let placements = |fx: Fx| {
            let snap = fx.build();
            let eval = evaluate(&snap, &test_registry(), now());
            (
                eval.item(&id("T-1")).unwrap().placement,
                eval.item(&id("T-2")).unwrap().placement,
            )
        };
        assert_eq!(
            placements(fx()),
            (Placement::Column(Column::AwaitingChecks), UPCOMING)
        );
        assert_eq!(
            placements(fx().event("T-1", "tests_passed", json!({}))),
            (Placement::Column(Column::Accepted), READY)
        );
    }

    /// Each waiver gets its own `ok` line with its reason (T-10): a
    /// dependency waiver replaces the upstream's line, and a waived check
    /// follows its upstream's line, accepted or not.
    #[test]
    fn every_waiver_gets_a_readiness_line() {
        let snap = Fx::new()
            .plan("PLAN-1", &[])
            .item("T-1", |i| {
                i.state = State::Done;
                i.checks = vec!["tests".into(), "lint".into()];
            })
            .state("T-2", State::Cancelled)
            .item("T-3", |_| {})
            .in_plan("T-3", "PLAN-1", 1)
            .dep("T-3", "T-1")
            .dep("T-3", "T-2")
            .event("T-1", "tests_passed", json!({}))
            .event(
                "T-1",
                "check_waived",
                json!({"check": "lint", "reason": "lint is broken upstream"}),
            )
            .event(
                "T-3",
                "dep_waived",
                json!({"dep": "T-2", "reason": "replanned without it"}),
            )
            .build();
        let eval = evaluate(&snap, &test_registry(), now());
        let view = eval.item(&id("T-3")).unwrap();
        let lines: Vec<(bool, &str)> = view
            .readiness
            .preconditions
            .iter()
            .map(|p| (p.ok, p.text.as_str()))
            .collect();
        assert_eq!(
            lines,
            [
                (true, "state is open"),
                (true, "T-1 accepted"),
                (true, "T-1 check lint waived: lint is broken upstream"),
                (true, "T-2 waived: replanned without it"),
            ]
        );
        assert!(view.readiness.ready);
        assert_eq!(view.placement, READY);
        assert!(view.flags.is_empty());
    }

    /// A check waiver shows before the upstream is accepted: `lint` waived
    /// while `tests` is still pending.
    #[test]
    fn a_waived_check_shows_while_its_upstream_still_waits() {
        let snap = Fx::new()
            .item("T-1", |i| {
                i.state = State::Done;
                i.checks = vec!["tests".into(), "lint".into()];
            })
            .item("T-2", |_| {})
            .dep("T-2", "T-1")
            .event(
                "T-1",
                "check_waived",
                json!({"check": "lint", "reason": "lint is broken upstream"}),
            )
            .build();
        let eval = evaluate(&snap, &test_registry(), now());
        let lines: Vec<(bool, String)> = eval
            .item(&id("T-2"))
            .unwrap()
            .readiness
            .preconditions
            .iter()
            .skip(1)
            .map(|p| (p.ok, p.text.clone()))
            .collect();
        assert_eq!(
            lines,
            [
                (false, "T-1 done, awaiting check: tests".to_string()),
                (
                    true,
                    "T-1 check lint waived: lint is broken upstream".to_string()
                ),
            ]
        );
    }

    #[test]
    fn every_precondition_is_listed_in_order() {
        let snap = Fx::new()
            .plan("PLAN-1", &[])
            .state("T-1", State::Done)
            .item("T-2", |_| {})
            .in_plan("T-2", "PLAN-1", 1)
            .dep("T-2", "T-1")
            .build();
        let eval = evaluate(&snap, &test_registry(), now());
        let r = &eval.item(&id("T-2")).unwrap().readiness;
        let lines: Vec<(bool, &str)> = r
            .preconditions
            .iter()
            .map(|p| (p.ok, p.text.as_str()))
            .collect();
        assert_eq!(lines, [(true, "state is open"), (true, "T-1 accepted")]);
        assert_eq!(
            serde_json::to_value(r).unwrap()["preconditions"][1],
            json!({"ok": true, "text": "T-1 accepted"})
        );
    }
}
