//! `ready` and `next`: which ready items, in what order.
//!
//! Order: items in a plan first, by plan ID (numerically: `PLAN-2` before
//! `PLAN-10`) and then their position in the plan; then items with no plan;
//! ties by the numeric part of the ID, then its prefix. With `next --after
//! <id>`, ready direct dependents of that item come first.

use std::cmp::Ordering;

use serde::Serialize;

use super::columns::{Column, Placement};
use super::{Evaluation, Snapshot};
use crate::error::Error;
use crate::model::{ItemId, ItemKind, Prefix};

/// The sort key for one item. Tuples compare field by field, and `false`
/// sorts before `true`, so items in a plan come first.
fn order_key(snapshot: &Snapshot, id: &ItemId) -> (bool, Option<ItemId>, i64, u32, Prefix) {
    match snapshot.plan_of.get(id) {
        Some(slot) => (false, Some(slot.plan.clone()), slot.ord, id.num, id.prefix),
        None => (true, None, 0, id.num, id.prefix),
    }
}

fn by_order(snapshot: &Snapshot) -> impl Fn(&ItemId, &ItemId) -> Ordering + '_ {
    move |a, b| order_key(snapshot, a).cmp(&order_key(snapshot, b))
}

/// Ready items (operator items included), in `next` order, optionally only
/// those in `plan`.
pub fn ready_items(eval: &Evaluation, snapshot: &Snapshot, plan: Option<&ItemId>) -> Vec<ItemId> {
    let mut ready: Vec<ItemId> = eval
        .items
        .iter()
        .filter(|(_, view)| view.placement == Placement::Column(Column::Ready))
        .map(|(id, _)| id.clone())
        .filter(|id| plan.is_none_or(|p| snapshot.plan_of.get(id).is_some_and(|s| &s.plan == p)))
        .collect();
    ready.sort_by(by_order(snapshot));
    ready
}

/// The item `next` picks and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Pick {
    pub id: ItemId,
    pub reason: String,
}

/// Ready items that aren't operator items, in `next` order.
pub fn ready_tasks(eval: &Evaluation, snapshot: &Snapshot) -> Vec<ItemId> {
    ready_items(eval, snapshot, None)
        .into_iter()
        .filter(|id| {
            snapshot
                .item(id)
                .is_some_and(|i| i.kind != ItemKind::Operator)
        })
        .collect()
}

/// The top ready item that isn't an operator item. `None` when nothing is
/// ready. `after` must name an item in the snapshot.
pub fn next(
    eval: &Evaluation,
    snapshot: &Snapshot,
    after: Option<&ItemId>,
) -> Result<Option<Pick>, Error> {
    let candidates = ready_tasks(eval, snapshot);

    let mut prefix = String::new();
    if let Some(after) = after {
        if snapshot.item(after).is_none() {
            return Err(Error::ItemNotFound {
                id: after.to_string(),
            });
        }
        let dependents = snapshot.dependents(after);
        // `candidates` is already in order, so the first match is the top one.
        if let Some(id) = candidates.iter().find(|c| dependents.contains(c)) {
            return Ok(Some(Pick {
                id: id.clone(),
                reason: format!("ready direct dependent of {after}"),
            }));
        }
        prefix = format!("no ready dependent of {after}; ");
    }

    let Some(id) = candidates.into_iter().next() else {
        return Ok(None);
    };
    let reason = match snapshot.plan_of.get(&id) {
        Some(slot) => format!("{prefix}first ready item in {} order", slot.plan),
        None => format!("{prefix}first ready item (no plan items are ready)"),
    };
    Ok(Some(Pick { id, reason }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::derive::evaluate;
    use crate::derive::fixture::{Fx, id, ids, test_registry};
    use crate::model::{PlanStatus, State};

    fn eval(fx: Fx) -> (Snapshot, Evaluation) {
        let snap = fx.build();
        let e = evaluate(
            &snap,
            &test_registry(),
            "2026-11-28T12:00:00Z".parse().unwrap(),
        );
        (snap, e)
    }

    /// Two active plans (PLAN-2 and PLAN-10, to prove numeric order), items
    /// placed out of ID order, standalone tasks, and an operator item.
    fn fixture() -> Fx {
        Fx::new()
            .plan("PLAN-10", PlanStatus::Active, &[])
            .plan("PLAN-2", PlanStatus::Active, &[])
            .item("T-9", |_| {})
            .in_plan("T-9", "PLAN-2", 1)
            .item("T-4", |_| {})
            .in_plan("T-4", "PLAN-2", 2)
            .item("T-1", |_| {})
            .in_plan("T-1", "PLAN-10", 1)
            .item("T-12", |_| {})
            .item("T-3", |_| {})
            .item("OP-2", |_| {})
            .item("OP-1", |_| {})
            .in_plan("OP-1", "PLAN-2", 3)
    }

    #[test]
    fn next_order_is_pinned() {
        let (snap, e) = eval(fixture());
        assert_eq!(
            ids(&ready_items(&e, &snap, None)),
            ["T-9", "T-4", "OP-1", "T-1", "OP-2", "T-3", "T-12"]
        );
        assert_eq!(ids(&ready_items(&e, &snap, Some(&id("PLAN-10")))), ["T-1"]);
        let pick = next(&e, &snap, None).unwrap().unwrap();
        assert_eq!(pick.id, id("T-9"));
        assert_eq!(pick.reason, "first ready item in PLAN-2 order");
    }

    #[test]
    fn standalone_items_sort_by_number_then_prefix() {
        let (snap, e) = eval(
            Fx::new()
                .item("T-10", |_| {})
                .item("OP-3", |_| {})
                .item("T-3", |_| {})
                .item("T-2", |_| {}),
        );
        assert_eq!(
            ids(&ready_items(&e, &snap, None)),
            ["T-2", "T-3", "OP-3", "T-10"]
        );
        let pick = next(&e, &snap, None).unwrap().unwrap();
        assert_eq!(pick.reason, "first ready item (no plan items are ready)");
    }

    #[test]
    fn next_after_puts_direct_dependents_first() {
        // T-20 is done, and T-12 and T-3 depend on it. Both are behind T-9 in
        // normal order; with --after, the first of them in order wins.
        let fx = fixture()
            .state("T-20", State::Done)
            .dep("T-12", "T-20")
            .dep("T-3", "T-20");
        let (snap, e) = eval(fx);
        let pick = next(&e, &snap, Some(&id("T-20"))).unwrap().unwrap();
        assert_eq!(pick.id, id("T-3"));
        assert_eq!(pick.reason, "ready direct dependent of T-20");

        // No ready dependents: fall back to the normal order and say so.
        let pick = next(&e, &snap, Some(&id("T-9"))).unwrap().unwrap();
        assert_eq!(pick.id, id("T-9"));
        assert_eq!(
            pick.reason,
            "no ready dependent of T-9; first ready item in PLAN-2 order"
        );
    }

    #[test]
    fn next_after_skips_operator_dependents() {
        let fx = Fx::new()
            .state("T-1", State::Done)
            .item("OP-1", |_| {})
            .item("T-5", |_| {})
            .dep("OP-1", "T-1");
        let (snap, e) = eval(fx);
        let pick = next(&e, &snap, Some(&id("T-1"))).unwrap().unwrap();
        assert_eq!(pick.id, id("T-5"));
    }

    #[test]
    fn next_after_unknown_item_is_not_found() {
        let (snap, e) = eval(fixture());
        let err = next(&e, &snap, Some(&id("T-99"))).unwrap_err();
        assert_eq!(err.code(), "item_not_found");
    }

    #[test]
    fn nothing_ready_is_none() {
        let (snap, e) = eval(Fx::new().state("T-1", State::Done).item("OP-1", |_| {}));
        assert_eq!(next(&e, &snap, None).unwrap(), None);
    }
}
