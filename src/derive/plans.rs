//! Plan progress, computed on read. The stored status is only `draft` or
//! `active`; `awaiting approval` and `complete` are derived, so reopening an
//! item returns a complete plan to active progress without any write.

use std::collections::BTreeMap;

use serde::Serialize;

use super::ItemView;
use super::checks::{CheckCtx, CheckOutcome, evaluate_plan};
use crate::model::{ItemId, Plan, PlanStatus, State};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanProgress {
    /// Stored `draft`: its items are not on the board yet.
    Draft,
    /// Stored `active`, with items still to finish.
    Active,
    /// Every item is accepted or cancelled, and a plan check hasn't passed.
    AwaitingApproval,
    /// Every item is accepted or cancelled, and every plan check passed.
    Complete,
}

impl PlanProgress {
    pub fn label(self) -> &'static str {
        match self {
            PlanProgress::Draft => "draft",
            PlanProgress::Active => "active",
            PlanProgress::AwaitingApproval => "awaiting approval",
            PlanProgress::Complete => "complete",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanView {
    pub id: ItemId,
    pub title: String,
    pub progress: PlanProgress,
    /// How many items the plan has, and how many of those are accepted or cancelled.
    pub items: usize,
    pub accepted: usize,
    pub cancelled: usize,
    /// The plan's own checks.
    pub checks: Vec<CheckOutcome>,
}

/// Progress for one plan. `items` must already hold every item's view.
pub fn plan_view(ctx: &CheckCtx<'_>, plan: &Plan, items: &BTreeMap<ItemId, ItemView>) -> PlanView {
    let snapshot = ctx.snapshot;
    let members: Vec<&ItemId> = snapshot
        .plan_of
        .iter()
        .filter(|(_, slot)| slot.plan == plan.id)
        .map(|(id, _)| id)
        .collect();

    let mut accepted = 0;
    let mut cancelled = 0;
    for id in &members {
        if items.get(*id).is_some_and(|v| v.accepted) {
            accepted += 1;
        } else if snapshot
            .item(id)
            .is_some_and(|i| i.state == State::Cancelled)
        {
            cancelled += 1;
        }
    }

    let checks = evaluate_plan(ctx, plan);
    let finished = accepted + cancelled == members.len();
    let progress = match plan.status {
        PlanStatus::Draft => PlanProgress::Draft,
        PlanStatus::Active if !finished => PlanProgress::Active,
        // A failed plan check is still awaiting approval, never complete.
        PlanStatus::Active if checks.iter().all(|c| c.outcome.is_pass()) => PlanProgress::Complete,
        PlanStatus::Active => PlanProgress::AwaitingApproval,
    };

    PlanView {
        id: plan.id.clone(),
        title: plan.title.clone(),
        progress,
        items: members.len(),
        accepted,
        cancelled,
        checks,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::derive::evaluate;
    use crate::derive::fixture::{Fx, id, test_registry};
    use serde_json::json;

    fn progress(fx: Fx) -> PlanProgress {
        let snap = fx.build();
        let eval = evaluate(
            &snap,
            &test_registry(),
            "2026-11-28T12:00:00Z".parse().unwrap(),
        );
        eval.plans.get(&id("PLAN-1")).unwrap().progress
    }

    /// An active plan with T-1 and T-2.
    fn plan(checks: &[&str]) -> Fx {
        Fx::new()
            .plan("PLAN-1", PlanStatus::Active, checks)
            .item("T-1", |_| {})
            .item("T-2", |_| {})
            .in_plan("T-1", "PLAN-1", 1)
            .in_plan("T-2", "PLAN-1", 2)
    }

    #[test]
    #[rustfmt::skip]
    fn plan_progress_table() {
        use PlanProgress::*;
        let cases: Vec<(&str, Fx, PlanProgress)> = vec![
            ("items still open", plan(&["signoff"]).state("T-1", State::Done), Active),
            ("all accepted, plan check pending", plan(&["signoff"]).state("T-1", State::Done).state("T-2", State::Done), AwaitingApproval),
            ("all accepted, plan check passed", plan(&["signoff"]).state("T-1", State::Done).state("T-2", State::Done).event("PLAN-1", "signoff_passed", json!({})), Complete),
            ("plan check failed is not complete", plan(&["signoff"]).state("T-1", State::Done).state("T-2", State::Done).event("PLAN-1", "signoff_failed", json!({})), AwaitingApproval),
            ("plan check waived", plan(&["signoff"]).state("T-1", State::Done).state("T-2", State::Done).event("PLAN-1", "check_waived", json!({"check": "signoff", "reason": "r"})), Complete),
            ("no plan checks: complete with its items", plan(&[]).state("T-1", State::Done).state("T-2", State::Done), Complete),
            ("a cancelled item doesn't hold up approval", plan(&["signoff"]).state("T-1", State::Done).state("T-2", State::Cancelled), AwaitingApproval),
            ("a cancelled item doesn't hold up completion", plan(&[]).state("T-1", State::Done).state("T-2", State::Cancelled), Complete),
            ("an item awaiting its check holds the plan", plan(&[]).state("T-1", State::Done).item("T-2", |i| { i.state = State::Done; i.checks = vec!["tests".into()]; }), Active),
            ("reopened item: back to active", plan(&[]).state("T-1", State::Done).state("T-2", State::Open), Active),
            ("draft stays draft", Fx::new().plan("PLAN-1", PlanStatus::Draft, &[]).state("T-1", State::Done).in_plan("T-1", "PLAN-1", 1), Draft),
            ("empty active plan with no checks", Fx::new().plan("PLAN-1", PlanStatus::Active, &[]), Complete),
        ];
        for (name, fx, want) in cases {
            assert_eq!(progress(fx), want, "{name}");
        }
    }

    #[test]
    fn counts_items() {
        let snap = plan(&[])
            .state("T-1", State::Done)
            .state("T-2", State::Cancelled)
            .item("T-3", |_| {})
            .in_plan("T-3", "PLAN-1", 3)
            .build();
        let eval = evaluate(
            &snap,
            &test_registry(),
            "2026-11-28T12:00:00Z".parse().unwrap(),
        );
        let view = eval.plans.get(&id("PLAN-1")).unwrap();
        assert_eq!((view.items, view.accepted, view.cancelled), (3, 1, 1));
    }
}
