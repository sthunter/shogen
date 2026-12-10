//! Computed columns. The JSON names are a contract; the labels are display
//! text and can change.

use serde::Serialize;

use super::checks::{CheckOutcome, Outcome};
use super::readiness::{Problem, Readiness};
use crate::model::{Item, State};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Column {
    /// Open plan item; every failing precondition is an upstream not yet accepted.
    AwaitingUpstream,
    /// Open plan item ready to claim.
    Ready,
    /// Claimed.
    InProgress,
    /// Open plan item with something wrong: a cancelled/missing upstream, missing plan, or orphan.
    Blocked,
    /// Done, with at least one check pending and none failed.
    AwaitingChecks,
    /// Done, with at least one check failed.
    CheckFailed,
    /// Done, every check passed or waived.
    Accepted,
}

impl Column {
    /// Board order.
    pub const ALL: [Column; 7] = [
        Column::AwaitingUpstream,
        Column::Ready,
        Column::InProgress,
        Column::Blocked,
        Column::AwaitingChecks,
        Column::CheckFailed,
        Column::Accepted,
    ];

    /// The JSON name.
    pub fn as_str(self) -> &'static str {
        match self {
            Column::AwaitingUpstream => "awaiting_upstream",
            Column::Ready => "ready",
            Column::InProgress => "in_progress",
            Column::Blocked => "blocked",
            Column::AwaitingChecks => "awaiting_checks",
            Column::CheckFailed => "check_failed",
            Column::Accepted => "accepted",
        }
    }

    /// The display label.
    pub fn label(self) -> &'static str {
        match self {
            Column::AwaitingUpstream => "Upcoming",
            Column::Ready => "Ready",
            Column::InProgress => "In progress",
            Column::Blocked => "Blocked",
            Column::AwaitingChecks => "Checking",
            Column::CheckFailed => "Check failed",
            Column::Accepted => "Accepted",
        }
    }
}

/// Where an item shows up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    Column(Column),
    /// Listed separately, not on the board: open standalone items (no plan).
    Backlog,
    /// Cancelled items, hidden by default.
    Hidden,
}

/// Place one item, given whether it belongs to a plan, its readiness, and its
/// own check outcomes.
pub fn placement(
    item: &Item,
    in_plan: bool,
    readiness: &Readiness,
    checks: &[CheckOutcome],
) -> Placement {
    match item.state {
        State::Cancelled => Placement::Hidden,
        State::InProgress => Placement::Column(Column::InProgress),
        State::Done => {
            let any = |o: Outcome| checks.iter().any(|c| c.outcome == o);
            if any(Outcome::Failed) {
                Placement::Column(Column::CheckFailed)
            } else if any(Outcome::Pending) {
                Placement::Column(Column::AwaitingChecks)
            } else {
                Placement::Column(Column::Accepted)
            }
        }
        State::Open => {
            if !in_plan {
                return Placement::Backlog;
            }
            if readiness.ready {
                return Placement::Column(Column::Ready);
            }
            let blocked = readiness
                .preconditions
                .iter()
                .any(|p| !p.ok && p.problem != Problem::Waiting);
            if blocked {
                Placement::Column(Column::Blocked)
            } else {
                // Every failing precondition is an upstream not yet accepted.
                Placement::Column(Column::AwaitingUpstream)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::derive::evaluate;
    use crate::derive::fixture::{Fx, id, test_registry};
    use serde_json::json;

    fn place(fx: Fx, item: &str) -> Placement {
        let snap = fx.build();
        let eval = evaluate(
            &snap,
            &test_registry(),
            "2026-11-28T12:00:00Z".parse().unwrap(),
        );
        eval.item(&id(item)).unwrap().placement
    }

    #[test]
    fn upstream_wait_is_upcoming_not_blocked() {
        let fx = Fx::new()
            .plan("PLAN-1", &[])
            .item("T-1", |_| {})
            .item("T-2", |_| {})
            .in_plan("T-1", "PLAN-1", 1)
            .in_plan("T-2", "PLAN-1", 2)
            .dep("T-2", "T-1");
        assert_eq!(
            place(fx, "T-2"),
            Placement::Column(Column::AwaitingUpstream)
        );
    }

    #[test]
    fn cancelled_upstream_is_blocked() {
        let fx = Fx::new()
            .plan("PLAN-1", &[])
            .state("T-1", State::Cancelled)
            .item("T-2", |_| {})
            .in_plan("T-2", "PLAN-1", 1)
            .dep("T-2", "T-1");
        assert_eq!(place(fx, "T-2"), Placement::Column(Column::Blocked));
    }

    #[test]
    #[rustfmt::skip]
    fn columns_table() {
        let done_with = |checks: &[&str]| {
            let checks: Vec<String> = checks.iter().map(ToString::to_string).collect();
            Fx::new().item("T-1", move |i| { i.state = State::Done; i.checks = checks; })
        };
        let cases: Vec<(&str, Fx, Placement)> = vec![
            ("open ready in plan", Fx::new().plan("PLAN-1", &[]).item("T-1", |_| {}).in_plan("T-1", "PLAN-1", 1), Placement::Column(Column::Ready)),
            ("open standalone is backlog", Fx::new().item("T-1", |_| {}), Placement::Backlog),
            ("open standalone waiting on dep is still backlog", Fx::new().item("T-1", |_| {}).item("T-2", |_| {}).dep("T-1", "T-2"), Placement::Backlog),
            ("open standalone with cancelled dep is still backlog", Fx::new().item("T-1", |_| {}).state("T-2", State::Cancelled).dep("T-1", "T-2"), Placement::Backlog),
            ("in progress", Fx::new().state("T-1", State::InProgress), Placement::Column(Column::InProgress)),
            ("in progress with a cancelled upstream stays in progress", Fx::new().state("T-1", State::InProgress).state("T-2", State::Cancelled).dep("T-1", "T-2"), Placement::Column(Column::InProgress)),
            ("done, no checks", done_with(&[]), Placement::Column(Column::Accepted)),
            ("done, pending", done_with(&["tests"]), Placement::Column(Column::AwaitingChecks)),
            ("done, one passed one pending", done_with(&["tests", "lint"]).event("T-1", "lint_passed", json!({})), Placement::Column(Column::AwaitingChecks)),
            ("done, failed and pending", done_with(&["tests", "lint"]).event("T-1", "lint_failed", json!({})), Placement::Column(Column::CheckFailed)),
            ("done, all passed", done_with(&["tests"]).event("T-1", "tests_passed", json!({})), Placement::Column(Column::Accepted)),
            ("done, waived", done_with(&["tests"]).event("T-1", "check_waived", json!({"check": "tests", "reason": "r"})), Placement::Column(Column::Accepted)),
            ("cancelled", Fx::new().state("T-1", State::Cancelled), Placement::Hidden),
        ];
        for (name, fx, want) in cases {
            assert_eq!(place(fx, "T-1"), want, "{name}");
        }
    }

    #[test]
    fn json_names_are_the_contract() {
        for column in Column::ALL {
            assert_eq!(serde_json::to_value(column).unwrap(), column.as_str());
        }
    }
}
