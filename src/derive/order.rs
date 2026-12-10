//! `ready` and `next`: which ready plan items, in what order.
//!
//! Order: plan items only (standalone open items live in the backlog), by
//! plan ID (numerically: `PLAN-2` before `PLAN-10`), then in-plan wave depth
//! (counting intra-plan dependencies only), then position in the plan file,
//! then ties by the numeric part of the ID and its prefix.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::columns::{Column, Placement};
use super::graph;
use super::{Evaluation, Snapshot};
use crate::model::{ItemId, ItemKind, Prefix};

/// Wave depth of each plan item, counting only dependencies whose upstream
/// belongs to the same plan. External/other-plan upstreams are ignored so an
/// accepted upstream in `PLAN-1` does not push a `PLAN-2` item out of wave 0.
fn in_plan_waves(snapshot: &Snapshot) -> BTreeMap<ItemId, u32> {
    let mut by_plan: BTreeMap<&ItemId, BTreeSet<&ItemId>> = BTreeMap::new();
    for (id, slot) in &snapshot.plan_of {
        by_plan.entry(&slot.plan).or_default().insert(id);
    }
    let mut out = BTreeMap::new();
    for members in by_plan.values() {
        let edges: Vec<(ItemId, ItemId)> = snapshot
            .depends
            .iter()
            .filter(|(from, to)| members.contains(from) && members.contains(to))
            .cloned()
            .collect();
        out.extend(graph::waves_of(members.iter().copied(), &edges));
    }
    out
}

/// The sort key for one item: `(in_plan?, plan_id, in_plan_wave, slot.ord, id.num, prefix)`.
/// Tuples compare field by field, and `false` sorts before `true`, so plan
/// items sort first (and `ready_items` only passes `Column::Ready` plan items).
fn order_key(
    snapshot: &Snapshot,
    waves: &BTreeMap<ItemId, u32>,
    id: &ItemId,
) -> (bool, Option<ItemId>, u32, i64, u32, Prefix) {
    match snapshot.plan_of.get(id) {
        Some(slot) => (
            false,
            Some(slot.plan.clone()),
            waves.get(id).copied().unwrap_or(0),
            slot.ord,
            id.num,
            id.prefix,
        ),
        None => (true, None, 0, 0, id.num, id.prefix),
    }
}

/// Ready plan items (operator items included), in `next` order, optionally
/// only those in `plan`.
pub fn ready_items(eval: &Evaluation, snapshot: &Snapshot, plan: Option<&ItemId>) -> Vec<ItemId> {
    let waves = in_plan_waves(snapshot);
    let mut ready: Vec<ItemId> = eval
        .items
        .iter()
        .filter(|(_, view)| view.placement == Placement::Column(Column::Ready))
        .map(|(id, _)| id.clone())
        .filter(|id| plan.is_none_or(|p| snapshot.plan_of.get(id).is_some_and(|s| &s.plan == p)))
        .collect();
    ready.sort_by_key(|a| order_key(snapshot, &waves, a));
    ready
}

/// The item `next` picks and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Pick {
    pub id: ItemId,
    pub reason: String,
}

/// Ready plan items that aren't operator items, in `next` order.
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

/// The top ready plan task (operator items excluded). `None` when no plan
/// tasks are ready.
pub fn next(eval: &Evaluation, snapshot: &Snapshot) -> Option<Pick> {
    let id = ready_tasks(eval, snapshot).into_iter().next()?;
    let reason = match snapshot.plan_of.get(&id) {
        Some(slot) => format!("first ready item in {} order", slot.plan),
        None => "first ready item".to_string(),
    };
    Some(Pick { id, reason })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::derive::evaluate;
    use crate::derive::fixture::{Fx, id, ids, test_registry};
    use crate::model::State;

    fn eval(fx: Fx) -> (Snapshot, Evaluation) {
        let snap = fx.build();
        let e = evaluate(
            &snap,
            &test_registry(),
            "2026-11-28T12:00:00Z".parse().unwrap(),
        );
        (snap, e)
    }

    /// Two plans (PLAN-2 and PLAN-10, to prove numeric order), items placed
    /// out of ID order, standalone tasks, and operator items.
    fn fixture() -> Fx {
        Fx::new()
            .plan("PLAN-10", &[])
            .plan("PLAN-2", &[])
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
    fn next_order_is_pinned_and_excludes_standalone_items() {
        let (snap, e) = eval(fixture());
        assert_eq!(
            ids(&ready_items(&e, &snap, None)),
            ["T-9", "T-4", "OP-1", "T-1"]
        );
        assert_eq!(ids(&ready_items(&e, &snap, Some(&id("PLAN-10")))), ["T-1"]);
        let pick = next(&e, &snap).unwrap();
        assert_eq!(pick.id, id("T-9"));
        assert_eq!(pick.reason, "first ready item in PLAN-2 order");
    }

    #[test]
    fn standalone_items_are_not_ready_or_next() {
        let (snap, e) = eval(
            Fx::new()
                .item("T-10", |_| {})
                .item("OP-3", |_| {})
                .item("T-3", |_| {})
                .item("T-2", |_| {}),
        );
        assert!(ready_items(&e, &snap, None).is_empty());
        assert_eq!(next(&e, &snap), None);
    }

    #[test]
    fn in_plan_wave_first_beats_file_order() {
        // Branch A (T-1 -> T-2) is declared first in the file, followed by
        // wave-0 sibling T-3. Once T-1 is done, T-2 (wave 1, ord 2) and T-3
        // (wave 0, ord 3) are both ready: wave 0 must come before wave 1.
        let fx = Fx::new()
            .plan("PLAN-1", &[])
            .state("T-1", State::Done)
            .item("T-2", |_| {})
            .item("T-3", |_| {})
            .in_plan("T-1", "PLAN-1", 1)
            .in_plan("T-2", "PLAN-1", 2)
            .in_plan("T-3", "PLAN-1", 3)
            .dep("T-2", "T-1");
        let (snap, e) = eval(fx);
        assert_eq!(ids(&ready_items(&e, &snap, None)), ["T-3", "T-2"]);
        assert_eq!(next(&e, &snap).unwrap().id, id("T-3"));
    }

    #[test]
    fn cross_plan_upstream_does_not_push_item_out_of_wave_zero() {
        // T-1 is accepted in PLAN-1. In PLAN-2, T-2 (ord 1) depends on T-1,
        // while T-3 (ord 2) has no dependencies. Ignoring cross-plan edges
        // keeps T-2 in wave 0 of PLAN-2, so ord 1 beats ord 2.
        let fx = Fx::new()
            .plan("PLAN-1", &[])
            .plan("PLAN-2", &[])
            .state("T-1", State::Done)
            .item("T-2", |_| {})
            .item("T-3", |_| {})
            .in_plan("T-1", "PLAN-1", 1)
            .in_plan("T-2", "PLAN-2", 1)
            .in_plan("T-3", "PLAN-2", 2)
            .dep("T-2", "T-1");
        let (snap, e) = eval(fx);
        assert_eq!(ids(&ready_items(&e, &snap, None)), ["T-2", "T-3"]);
        assert_eq!(next(&e, &snap).unwrap().id, id("T-2"));
    }

    #[test]
    fn earlier_plan_wave_one_beats_later_plan_wave_zero() {
        let fx = Fx::new()
            .plan("PLAN-2", &[])
            .plan("PLAN-3", &[])
            .state("T-1", State::Done)
            .item("T-2", |_| {})
            .item("T-3", |_| {})
            .in_plan("T-1", "PLAN-2", 1)
            .in_plan("T-2", "PLAN-2", 2)
            .in_plan("T-3", "PLAN-3", 1)
            .dep("T-2", "T-1");
        let (snap, e) = eval(fx);
        assert_eq!(ids(&ready_items(&e, &snap, None)), ["T-2", "T-3"]);
        assert_eq!(next(&e, &snap).unwrap().id, id("T-2"));
    }

    #[test]
    fn nothing_ready_is_none() {
        let (snap, e) = eval(
            Fx::new()
                .plan("PLAN-1", &[])
                .state("T-1", State::Done)
                .item("OP-1", |_| {})
                .in_plan("T-1", "PLAN-1", 1)
                .in_plan("OP-1", "PLAN-1", 2),
        );
        assert_eq!(next(&e, &snap), None);
    }
}
