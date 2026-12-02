//! Pending revisions. A re-import never overwrites an item that has
//! started (in progress, done or cancelled): it records a `revision_pending`
//! event naming the plan version and the fields that differ. The revision is
//! outstanding while that version is newer than the one the item last came
//! from (`source_plan_version`); a later re-import that matches the item, or
//! updates it once it is open again, moves `source_plan_version` past it.
//!
//! It is *pending* (something for the operator) only while it can still
//! apply: not once the item is cancelled or orphaned from its plan. Re-import
//! reads the outstanding revision regardless, so restoring or matching such
//! an item still names the revision it withdraws.

use serde::Serialize;

use super::Snapshot;
use crate::model::{Item, ItemId, State};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PendingRevision {
    pub plan: ItemId,
    /// The plan version whose text differs from the item.
    pub version: u32,
    /// The fields that differ, such as `spec` or `depends`.
    pub fields: Vec<String>,
}

/// The item's pending revision, if any: its outstanding revision, unless
/// the item is cancelled or orphaned (then there is nothing to apply it to).
pub fn pending_revision(snapshot: &Snapshot, item: &Item) -> Option<PendingRevision> {
    let orphaned = snapshot
        .plan_of
        .get(&item.id)
        .is_some_and(|s| s.orphaned.is_some());
    if item.state == State::Cancelled || orphaned {
        return None;
    }
    outstanding_revision(snapshot, item)
}

/// The newest `revision_pending` event, if its version is newer than the
/// item's `source_plan_version`, whatever the item's state or plan slot.
pub fn outstanding_revision(snapshot: &Snapshot, item: &Item) -> Option<PendingRevision> {
    let event = snapshot
        .events_for(&item.id)
        .filter(|e| e.kind == "revision_pending")
        .last()?;
    let payload = &event.payload;
    let version = u32::try_from(payload.get("version")?.as_u64()?).ok()?;
    if i64::from(version) <= item.source_plan_version.unwrap_or(0) {
        return None;
    }
    let plan = ItemId::parse_plan(payload.get("plan")?.as_str()?).ok()?;
    let fields = payload
        .get("fields")?
        .as_array()?
        .iter()
        .filter_map(|f| f.as_str().map(str::to_string))
        .collect();
    Some(PendingRevision {
        plan,
        version,
        fields,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::derive::fixture::{Fx, id};
    use serde_json::json;

    fn pending(fx: Fx) -> Option<u32> {
        let snap = fx.build();
        let item = snap.item(&id("T-1")).unwrap();
        pending_revision(&snap, item).map(|p| p.version)
    }

    #[test]
    fn pending_while_newer_than_the_source_version() {
        let revised = |v: u32| json!({"plan": "PLAN-1", "version": v, "fields": ["spec"]});
        let base = || {
            Fx::new().item("T-1", |i| {
                i.state = State::Done;
                i.source_plan_version = Some(1);
            })
        };
        // (name, fixture, pending version)
        let cases: Vec<(&str, Fx, Option<u32>)> = vec![
            ("none recorded", base(), None),
            (
                "v2 against v1",
                base().event("T-1", "revision_pending", revised(2)),
                Some(2),
            ),
            (
                "the newest event wins",
                base().event("T-1", "revision_pending", revised(2)).event(
                    "T-1",
                    "revision_pending",
                    revised(3),
                ),
                Some(3),
            ),
            (
                "not pending once cancelled",
                base()
                    .event("T-1", "revision_pending", revised(2))
                    .item("T-1", |i| {
                        i.state = State::Cancelled;
                        i.source_plan_version = Some(1);
                    }),
                None,
            ),
            (
                "not pending once orphaned",
                base()
                    .plan("PLAN-1", crate::model::PlanStatus::Active, &[])
                    .in_plan("T-1", "PLAN-1", 1)
                    .orphaned("T-1", 3)
                    .event("T-1", "revision_pending", revised(2)),
                None,
            ),
            (
                "resolved once the item comes from v2",
                base()
                    .event("T-1", "revision_pending", revised(2))
                    .item("T-1", |i| i.source_plan_version = Some(2)),
                None,
            ),
        ];
        for (name, fx, want) in cases {
            assert_eq!(pending(fx), want, "{name}");
        }
    }
}
