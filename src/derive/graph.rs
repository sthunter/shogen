//! Parallelism, computed from `depends` and never declared.
//!
//! - **Waves:** each item's depth in the dependency graph (0 = no
//!   dependencies, else 1 + the deepest upstream): the earliest point at
//!   which items can start together.
//! - **Independent:** for one item, every other item with no dependency path
//!   in either direction. These can run alongside it at any time, which
//!   waves alone understate.
//!
//! Every item counts, whatever its state or triage.

use std::collections::{BTreeMap, BTreeSet};

use super::Snapshot;
use crate::model::ItemId;

/// The wave of every item.
pub fn waves(snapshot: &Snapshot) -> BTreeMap<ItemId, u32> {
    waves_of(snapshot.items.keys(), &snapshot.depends)
}

/// The wave of every node in a graph given as `depends` edges
/// `(dependent, upstream)`. Used directly by the `plan import` dry run,
/// whose items aren't in a snapshot yet. An upstream that isn't in `nodes`
/// still gets a wave (0 if it has no upstreams of its own).
pub fn waves_of<'a>(
    nodes: impl IntoIterator<Item = &'a ItemId>,
    depends: &[(ItemId, ItemId)],
) -> BTreeMap<ItemId, u32> {
    let mut ups: BTreeMap<&ItemId, Vec<&ItemId>> = BTreeMap::new();
    for (from, to) in depends {
        ups.entry(from).or_default().push(to);
    }
    let mut memo: BTreeMap<ItemId, u32> = BTreeMap::new();
    for id in nodes {
        let mut visiting = BTreeSet::new();
        wave_of(&ups, id, &mut memo, &mut visiting);
    }
    memo
}

/// Depth of `id`, memoized. `visiting` guards against a cycle, which the
/// edge validator never lets in (and the dry run reports as an error): if
/// one appears anyway, the repeated item counts as depth 0 rather than
/// looping forever.
fn wave_of(
    ups: &BTreeMap<&ItemId, Vec<&ItemId>>,
    id: &ItemId,
    memo: &mut BTreeMap<ItemId, u32>,
    visiting: &mut BTreeSet<ItemId>,
) -> u32 {
    if let Some(depth) = memo.get(id) {
        return *depth;
    }
    if !visiting.insert(id.clone()) {
        return 0;
    }
    let mut depth = 0;
    for up in ups.get(id).into_iter().flatten() {
        depth = depth.max(1 + wave_of(ups, up, memo, visiting));
    }
    visiting.remove(id);
    memo.insert(id.clone(), depth);
    depth
}

/// Items grouped by wave, each wave sorted by ID.
pub fn by_wave(snapshot: &Snapshot) -> BTreeMap<u32, Vec<ItemId>> {
    let mut out: BTreeMap<u32, Vec<ItemId>> = BTreeMap::new();
    for (id, wave) in waves(snapshot) {
        out.entry(wave).or_default().push(id);
    }
    out
}

/// Every other item with no dependency path to or from `id`, sorted.
pub fn independent(snapshot: &Snapshot, id: &ItemId) -> Vec<ItemId> {
    let ups = reachable(snapshot, id, |s, x| s.upstreams(x));
    let downs = reachable(snapshot, id, |s, x| s.dependents(x));
    snapshot
        .items
        .keys()
        .filter(|other| *other != id && !ups.contains(*other) && !downs.contains(*other))
        .cloned()
        .collect()
}

/// Everything reachable from `start` by repeatedly following `next`.
fn reachable<'a>(
    snapshot: &'a Snapshot,
    start: &'a ItemId,
    next: fn(&'a Snapshot, &ItemId) -> Vec<&'a ItemId>,
) -> BTreeSet<&'a ItemId> {
    let mut seen = BTreeSet::new();
    let mut stack = vec![start];
    while let Some(current) = stack.pop() {
        for n in next(snapshot, current) {
            if seen.insert(n) {
                stack.push(n);
            }
        }
    }
    seen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::derive::fixture::{Fx, id, ids};

    fn with_items(names: &[&str], fx: Fx) -> Fx {
        names.iter().fold(fx, |fx, n| fx.item(n, |_| {}))
    }

    fn waves_of(fx: Fx) -> Vec<(u32, Vec<String>)> {
        by_wave(&fx.build())
            .into_iter()
            .map(|(w, items)| (w, ids(&items)))
            .collect()
    }

    fn diamond() -> Fx {
        with_items(
            &["T-1", "T-2", "T-3", "T-4"],
            Fx::new()
                .dep("T-2", "T-1")
                .dep("T-3", "T-1")
                .dep("T-4", "T-2")
                .dep("T-4", "T-3"),
        )
    }

    /// A chain T-1 → T-2 → T-3 → T-4, plus a side branch T-5 → T-6 off T-1.
    fn chain_with_side_branch() -> Fx {
        with_items(
            &["T-1", "T-2", "T-3", "T-4", "T-5", "T-6"],
            Fx::new()
                .dep("T-2", "T-1")
                .dep("T-3", "T-2")
                .dep("T-4", "T-3")
                .dep("T-5", "T-1")
                .dep("T-6", "T-5"),
        )
    }

    fn s(list: &[&str]) -> Vec<String> {
        list.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn waves_and_independence_on_diamond() {
        assert_eq!(
            waves_of(diamond()),
            [(0, s(&["T-1"])), (1, s(&["T-2", "T-3"])), (2, s(&["T-4"]))]
        );
        let snap = diamond().build();
        assert_eq!(ids(&independent(&snap, &id("T-2"))), ["T-3"]);
        assert_eq!(ids(&independent(&snap, &id("T-3"))), ["T-2"]);
        assert!(independent(&snap, &id("T-1")).is_empty());
        assert!(independent(&snap, &id("T-4")).is_empty());
    }

    #[test]
    fn side_branch_is_independent_of_later_waves() {
        assert_eq!(
            waves_of(chain_with_side_branch()),
            [
                (0, s(&["T-1"])),
                (1, s(&["T-2", "T-5"])),
                (2, s(&["T-3", "T-6"])),
                (3, s(&["T-4"])),
            ]
        );
        let snap = chain_with_side_branch().build();
        // T-5 (wave 1) can run alongside T-3 (wave 2) and T-4 (wave 3), which
        // waves alone don't show.
        assert_eq!(ids(&independent(&snap, &id("T-5"))), ["T-2", "T-3", "T-4"]);
        assert_eq!(ids(&independent(&snap, &id("T-4"))), ["T-5", "T-6"]);
        assert!(independent(&snap, &id("T-1")).is_empty());
    }

    #[test]
    fn unconnected_items_are_wave_zero_and_independent_of_everything() {
        let snap = with_items(&["T-1", "T-2", "OP-1"], Fx::new().dep("T-2", "T-1")).build();
        assert_eq!(waves(&snap).get(&id("OP-1")), Some(&0));
        assert_eq!(ids(&independent(&snap, &id("OP-1"))), ["T-1", "T-2"]);
    }

    #[test]
    fn waves_of_matches_waves_and_tolerates_cycles() {
        let snap = chain_with_side_branch().build();
        assert_eq!(
            super::waves_of(snap.items.keys(), &snap.depends),
            waves(&snap)
        );

        // A cycle (only possible in an invalid dry run) still terminates.
        let edges = vec![(id("T-1"), id("T-2")), (id("T-2"), id("T-1"))];
        let got = super::waves_of([id("T-1"), id("T-2")].iter(), &edges);
        assert_eq!(got.len(), 2);
    }

    #[test]
    fn wave_is_one_more_than_the_deepest_upstream() {
        // T-3 depends on T-1 (wave 0) and T-2 (wave 1): it is wave 2.
        let snap = with_items(
            &["T-1", "T-2", "T-3"],
            Fx::new()
                .dep("T-2", "T-1")
                .dep("T-3", "T-1")
                .dep("T-3", "T-2"),
        )
        .build();
        assert_eq!(waves(&snap).get(&id("T-3")), Some(&2));
    }
}
