//! `status`: the project at a glance. Built from an [`Evaluation`], so the
//! ages it reports are measured from the time the caller passed in.

use jiff::Timestamp;
use serde::Serialize;

use super::columns::{Column, Placement};
use super::flags::UpstreamFlag;
use super::order::{ready_items, ready_tasks};
use super::plans::PlanProgress;
use super::revisions::{PendingRevision, pending_revision};
use super::{Evaluation, Snapshot};
use crate::model::{Item, ItemId, ItemKind, time};

/// How many ready items `status` previews.
const NEXT_COUNT: usize = 3;

#[derive(Debug, Clone, Serialize)]
pub struct StatusReport {
    pub project: String,
    /// The time ages are measured from.
    pub as_of: String,
    pub columns: Counts,
    pub needs_you: NeedsYou,
    pub in_progress: Vec<InProgress>,
    /// The next ready items in `next` order, operator items excluded.
    pub next: Vec<Line>,
    #[serde(skip)]
    pub now: Timestamp,
}

/// Items per column, plus the backlog (listed separately) and cancelled
/// items (hidden from the board).
#[derive(Debug, Clone, Default, Serialize)]
pub struct Counts {
    pub awaiting_upstream: usize,
    pub ready: usize,
    pub in_progress: usize,
    pub blocked: usize,
    pub awaiting_checks: usize,
    pub check_failed: usize,
    pub accepted: usize,
    pub backlog: usize,
    pub cancelled: usize,
}

impl Counts {
    pub fn get(&self, column: Column) -> usize {
        match column {
            Column::AwaitingUpstream => self.awaiting_upstream,
            Column::Ready => self.ready,
            Column::InProgress => self.in_progress,
            Column::Blocked => self.blocked,
            Column::AwaitingChecks => self.awaiting_checks,
            Column::CheckFailed => self.check_failed,
            Column::Accepted => self.accepted,
        }
    }

    fn add(&mut self, placement: Placement) {
        let slot = match placement {
            Placement::Backlog => &mut self.backlog,
            Placement::Hidden => &mut self.cancelled,
            Placement::Column(Column::AwaitingUpstream) => &mut self.awaiting_upstream,
            Placement::Column(Column::Ready) => &mut self.ready,
            Placement::Column(Column::InProgress) => &mut self.in_progress,
            Placement::Column(Column::Blocked) => &mut self.blocked,
            Placement::Column(Column::AwaitingChecks) => &mut self.awaiting_checks,
            Placement::Column(Column::CheckFailed) => &mut self.check_failed,
            Placement::Column(Column::Accepted) => &mut self.accepted,
        };
        *slot += 1;
    }
}

/// One item as `ready`, `next` and `status` list it.
#[derive(Debug, Clone, Serialize)]
pub struct Line {
    pub id: ItemId,
    pub kind: ItemKind,
    pub title: String,
    pub summary: Option<String>,
}

impl Line {
    pub fn of(item: &Item) -> Line {
        Line {
            id: item.id.clone(),
            kind: item.kind,
            title: item.title.clone(),
            summary: item.summary.clone(),
        }
    }
}

/// What is waiting on the operator.
#[derive(Debug, Clone, Default, Serialize)]
pub struct NeedsYou {
    /// Ready operator items, in `next` order.
    pub operator_items: Vec<Line>,
    pub plans_awaiting_approval: Vec<PlanLine>,
    /// Done items with a failed check, by ID.
    pub check_failed: Vec<FailedItem>,
    /// Started items a re-import couldn't update, by ID.
    pub pending_revisions: Vec<RevisionLine>,
    /// Items whose upstream was cancelled or reopened (T-10), one line per
    /// flag, by item ID then upstream.
    pub upstream_flags: Vec<FlaggedItem>,
}

impl NeedsYou {
    pub fn is_empty(&self) -> bool {
        self.operator_items.is_empty()
            && self.plans_awaiting_approval.is_empty()
            && self.check_failed.is_empty()
            && self.pending_revisions.is_empty()
            && self.upstream_flags.is_empty()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct FlaggedItem {
    #[serde(flatten)]
    pub item: Line,
    /// Nested, not flattened: the flag's `kind` would clash with the item's.
    pub flag: UpstreamFlag,
}

#[derive(Debug, Clone, Serialize)]
pub struct RevisionLine {
    #[serde(flatten)]
    pub item: Line,
    #[serde(flatten)]
    pub revision: PendingRevision,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanLine {
    pub id: ItemId,
    pub title: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct FailedItem {
    #[serde(flatten)]
    pub item: Line,
    /// Names of the failed checks.
    pub failed: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InProgress {
    #[serde(flatten)]
    pub item: Line,
    pub owner: Option<String>,
    pub claimed_at: Option<String>,
    /// When the latest event about this item was written.
    pub last_event_at: Option<String>,
}

pub fn status(eval: &Evaluation, snapshot: &Snapshot) -> StatusReport {
    let mut counts = Counts::default();
    for view in eval.items.values() {
        counts.add(view.placement);
    }

    let lines = |ids: Vec<ItemId>| -> Vec<Line> {
        ids.iter()
            .filter_map(|id| snapshot.item(id))
            .map(Line::of)
            .collect()
    };

    let operator_items = lines(
        ready_items(eval, snapshot, None)
            .into_iter()
            .filter(|id| {
                snapshot
                    .item(id)
                    .is_some_and(|i| i.kind == ItemKind::Operator)
            })
            .collect(),
    );
    let plans_awaiting_approval = eval
        .plans
        .values()
        .filter(|p| p.progress == PlanProgress::AwaitingApproval)
        .map(|p| PlanLine {
            id: p.id.clone(),
            title: p.title.clone(),
        })
        .collect();
    let check_failed = eval
        .items
        .iter()
        .filter(|(_, v)| v.placement == Placement::Column(Column::CheckFailed))
        .filter_map(|(id, v)| {
            let item = snapshot.item(id)?;
            Some(FailedItem {
                item: Line::of(item),
                failed: v
                    .checks
                    .iter()
                    .filter(|c| c.outcome == super::checks::Outcome::Failed)
                    .map(|c| c.name.clone())
                    .collect(),
            })
        })
        .collect();

    let pending_revisions = snapshot
        .items
        .values()
        .filter_map(|item| {
            Some(RevisionLine {
                item: Line::of(item),
                revision: pending_revision(snapshot, item)?,
            })
        })
        .collect();

    let upstream_flags = eval
        .items
        .iter()
        .filter_map(|(id, v)| Some((snapshot.item(id)?, v)))
        .flat_map(|(item, v)| {
            v.flags.iter().map(move |flag| FlaggedItem {
                item: Line::of(item),
                flag: flag.clone(),
            })
        })
        .collect();

    let in_progress = eval
        .items
        .iter()
        .filter(|(_, v)| v.placement == Placement::Column(Column::InProgress))
        .filter_map(|(id, _)| snapshot.item(id))
        .map(|item| InProgress {
            item: Line::of(item),
            owner: item.owner.clone(),
            claimed_at: item.claimed_at.clone(),
            last_event_at: snapshot
                .events_for(&item.id)
                .last()
                .map(|e| e.created_at.clone()),
        })
        .collect();

    let next = lines(
        ready_tasks(eval, snapshot)
            .into_iter()
            .take(NEXT_COUNT)
            .collect(),
    );

    StatusReport {
        project: snapshot.project.name.clone(),
        as_of: time::format(eval.now),
        columns: counts,
        needs_you: NeedsYou {
            operator_items,
            plans_awaiting_approval,
            check_failed,
            pending_revisions,
            upstream_flags,
        },
        in_progress,
        next,
        now: eval.now,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::derive::evaluate;
    use crate::derive::fixture::{Fx, id, ids, test_registry};
    use crate::derive::order::next;
    use crate::model::State;
    use serde_json::json;

    fn now() -> Timestamp {
        "2026-11-28T12:00:00Z".parse().unwrap()
    }

    fn line_ids(lines: &[Line]) -> Vec<String> {
        ids(lines.iter().map(|l| &l.id))
    }

    /// OP-1 depends on T-1 and T-2; T-3 depends on OP-1 (all in PLAN-1).
    fn operator_fixture() -> Fx {
        Fx::new()
            .plan("PLAN-1", &[])
            .item("T-1", |_| {})
            .item("T-2", |_| {})
            .item("OP-1", |_| {})
            .item("T-3", |_| {})
            .in_plan("T-1", "PLAN-1", 1)
            .in_plan("T-2", "PLAN-1", 2)
            .in_plan("OP-1", "PLAN-1", 3)
            .in_plan("T-3", "PLAN-1", 4)
            .dep("OP-1", "T-1")
            .dep("OP-1", "T-2")
            .dep("T-3", "OP-1")
    }

    #[test]
    fn operator_item_fixture() {
        let registry = test_registry();
        let placement = |snap: &Snapshot, item: &str| {
            evaluate(snap, &registry, now())
                .item(&id(item))
                .unwrap()
                .placement
        };
        let upcoming = Placement::Column(Column::AwaitingUpstream);

        // Before T-1 and T-2 are accepted, OP-1 waits like any item.
        let snap = operator_fixture().state("T-1", State::Done).build();
        assert_eq!(placement(&snap, "OP-1"), upcoming);

        // Once both are accepted, OP-1 is ready and needs you; next skips it.
        let snap = operator_fixture()
            .state("T-1", State::Done)
            .state("T-2", State::Done)
            .build();
        let e = evaluate(&snap, &registry, now());
        assert_eq!(placement(&snap, "OP-1"), Placement::Column(Column::Ready));
        let report = status(&e, &snap);
        assert_eq!(line_ids(&report.needs_you.operator_items), ["OP-1"]);
        assert!(report.next.is_empty());
        assert_eq!(next(&e, &snap), None);
        assert_eq!(placement(&snap, "T-3"), upcoming);

        // In progress with the operator: T-3 still waits.
        let snap = operator_fixture()
            .state("T-1", State::Done)
            .state("T-2", State::Done)
            .state("OP-1", State::InProgress)
            .build();
        assert_eq!(placement(&snap, "T-3"), upcoming);

        // Done: T-3 is ready and next picks it.
        let snap = operator_fixture()
            .state("T-1", State::Done)
            .state("T-2", State::Done)
            .state("OP-1", State::Done)
            .build();
        let e = evaluate(&snap, &registry, now());
        assert_eq!(placement(&snap, "T-3"), Placement::Column(Column::Ready));
        assert_eq!(next(&e, &snap).unwrap().id, id("T-3"));
        assert!(status(&e, &snap).needs_you.operator_items.is_empty());
    }

    #[test]
    fn standalone_operator_items_stay_in_backlog_and_out_of_needs_you() {
        let snap = Fx::new().item("OP-4", |_| {}).build();
        let e = evaluate(&snap, &test_registry(), now());
        let report = status(&e, &snap);
        assert_eq!(report.columns.backlog, 1);
        assert_eq!(report.columns.ready, 0);
        assert!(report.needs_you.operator_items.is_empty());
        assert!(report.next.is_empty());
    }

    #[test]
    fn status_counts_needs_you_and_ages() {
        let snap = Fx::new()
            .plan("PLAN-1", &["signoff"])
            .plan("PLAN-2", &[])
            .state("T-1", State::Done)
            .in_plan("T-1", "PLAN-1", 1)
            .item("T-2", |i| {
                i.state = State::InProgress;
                i.owner = Some("agent-7".into());
                i.claimed_at = Some("2026-11-28T09:00:00.000Z".into());
            })
            .item("T-3", |i| {
                i.state = State::Done;
                i.checks = vec!["tests".into()];
            })
            .item("T-4", |_| {})
            .item("T-5", |_| {})
            .item("T-6", |_| {})
            .item("T-7", |_| {})
            .in_plan("T-4", "PLAN-2", 1)
            .in_plan("T-5", "PLAN-2", 2)
            .in_plan("T-6", "PLAN-2", 3)
            .in_plan("T-7", "PLAN-2", 4)
            .item("T-8", |_| {})
            .state("T-9", State::Cancelled)
            .event("T-2", "claimed", json!({}))
            .event("T-3", "tests_failed", json!({}))
            .build();
        let e = evaluate(&snap, &test_registry(), now());
        let report = status(&e, &snap);
        let c = &report.columns;
        assert_eq!(
            (
                c.ready,
                c.in_progress,
                c.check_failed,
                c.accepted,
                c.backlog,
                c.cancelled
            ),
            (4, 1, 1, 1, 1, 1)
        );
        assert_eq!(line_ids(&report.next), ["T-4", "T-5", "T-6"]);
        assert_eq!(
            ids(report
                .needs_you
                .plans_awaiting_approval
                .iter()
                .map(|p| &p.id)),
            ["PLAN-1"]
        );
        assert_eq!(report.needs_you.check_failed[0].failed, ["tests"]);
        let ip = &report.in_progress[0];
        assert_eq!(ip.owner.as_deref(), Some("agent-7"));
        assert_eq!(
            ip.last_event_at.as_deref(),
            Some("2026-11-01T00:00:00.000Z")
        );
        // Ages come from the time passed in, not the clock.
        assert_eq!(report.as_of, "2026-11-28T12:00:00.000Z");
        assert_eq!(
            time::relative(ip.claimed_at.as_deref().unwrap(), report.now),
            "3h ago"
        );
    }
}
