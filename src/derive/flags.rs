//! Upstream flags: an upstream change that the operator has to act on is
//! flagged on its dependents, never left silent (T-10).
//!
//! - A cancelled upstream flags every open or in-progress dependent:
//!   "dependency cancelled: waive, cancel or replan".
//! - An accepted upstream that is reopened is no longer accepted. A dependent
//!   that was already in progress (claimed before the reopen) is flagged
//!   "upstream reopened"; one that is still open just waits again, as
//!   readiness shows.
//!
//! A dependency waiver (`waive --dep`) answers either flag, so a waived
//! upstream never flags. Like the rest of `derive`, flags are computed on
//! read and never stored.

use std::collections::BTreeMap;

use serde::Serialize;

use super::Snapshot;
use super::checks::{CheckOutcome, REOPENED_EVENT, dep_waiver, is_accepted};
use crate::model::{Item, ItemId, State};

/// The event `claim` writes.
const CLAIMED_EVENT: &str = "claimed";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FlagKind {
    DependencyCancelled,
    UpstreamReopened,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UpstreamFlag {
    pub upstream: ItemId,
    pub kind: FlagKind,
    /// One line, shown as is.
    pub text: String,
}

/// The flags on `item`, one per flagged upstream, in upstream order.
/// `checks` holds every item's check outcomes, as for readiness.
pub fn upstream_flags(
    snapshot: &Snapshot,
    item: &Item,
    checks: &BTreeMap<ItemId, Vec<CheckOutcome>>,
) -> Vec<UpstreamFlag> {
    if !matches!(item.state, State::Open | State::InProgress) {
        return Vec::new();
    }
    let mut flags = Vec::new();
    for up in snapshot.upstreams(&item.id) {
        let Some(upstream) = snapshot.item(up) else {
            continue;
        };
        if dep_waiver(snapshot, &item.id, up).is_some() {
            continue;
        }
        if upstream.state == State::Cancelled {
            flags.push(UpstreamFlag {
                upstream: up.clone(),
                kind: FlagKind::DependencyCancelled,
                text: format!("dependency {up} cancelled: waive, cancel or replan"),
            });
            continue;
        }
        let outcomes = checks.get(up).map(Vec::as_slice).unwrap_or_default();
        if item.state == State::InProgress
            && !is_accepted(upstream, outcomes)
            && reopened_since_claim(snapshot, &item.id, up)
        {
            flags.push(UpstreamFlag {
                upstream: up.clone(),
                kind: FlagKind::UpstreamReopened,
                text: format!("upstream {up} reopened"),
            });
        }
    }
    flags
}

/// Whether `upstream` was reopened after `dependent` was last claimed.
/// Compares `events.id`, so events in the same millisecond still order.
fn reopened_since_claim(snapshot: &Snapshot, dependent: &ItemId, upstream: &ItemId) -> bool {
    let latest = |subject: &ItemId, kind: &str| {
        snapshot
            .events_for(subject)
            .filter(|e| e.kind == kind)
            .map(|e| e.id)
            .max()
    };
    match latest(upstream, REOPENED_EVENT) {
        None => false,
        Some(reopened) => reopened > latest(dependent, CLAIMED_EVENT).unwrap_or(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::derive::evaluate;
    use crate::derive::fixture::{Fx, id, test_registry};
    use jiff::Timestamp;
    use serde_json::json;

    fn flags(fx: Fx, item: &str) -> Vec<(FlagKind, String)> {
        let snap = fx.build();
        let now: Timestamp = "2026-11-28T12:00:00Z".parse().unwrap();
        let eval = evaluate(&snap, &test_registry(), now);
        eval.item(&id(item))
            .unwrap()
            .flags
            .iter()
            .map(|f| (f.kind, f.text.clone()))
            .collect()
    }

    const CANCELLED: FlagKind = FlagKind::DependencyCancelled;
    const REOPENED: FlagKind = FlagKind::UpstreamReopened;

    #[test]
    #[rustfmt::skip]
    fn upstream_flag_table() {
        use State::{Cancelled, Done, InProgress, Open};
        let chain = |up: State, down: State| Fx::new().state("T-1", up).state("T-2", down).dep("T-2", "T-1");
        // T-2 claimed while T-1 was accepted; then T-1 reopened (events in that order).
        let reopened_after_claim = || chain(Open, InProgress)
            .event("T-1", "done", json!({}))
            .event("T-2", "claimed", json!({}))
            .event("T-1", "reopened", json!({"reason": "r"}));
        const CANCELLED_MSG: &str = "dependency T-1 cancelled: waive, cancel or replan";

        type Case = (&'static str, Fx, &'static [(FlagKind, &'static str)]);
        let cases: Vec<Case> = vec![
            ("no upstream change", chain(Done, InProgress), &[]),
            ("cancelled upstream flags an open dependent", chain(Cancelled, Open), &[(CANCELLED, CANCELLED_MSG)]),
            ("cancelled upstream flags an in-progress dependent", chain(Cancelled, InProgress), &[(CANCELLED, CANCELLED_MSG)]),
            ("a done dependent is not flagged", chain(Cancelled, Done), &[]),
            ("a cancelled dependent is not flagged", chain(Cancelled, Cancelled), &[]),
            ("a dependency waiver answers a cancelled flag", chain(Cancelled, Open).event("T-2", "dep_waived", json!({"dep": "T-1", "reason": "not needed"})), &[]),
            ("reopened upstream flags an in-progress dependent", reopened_after_claim(), &[(REOPENED, "upstream T-1 reopened")]),
            ("an open dependent just waits again", chain(Open, Open).event("T-1", "reopened", json!({"reason": "r"})), &[]),
            ("a reopen before the claim is not news", chain(Open, InProgress).event("T-1", "reopened", json!({"reason": "r"})).event("T-2", "claimed", json!({})), &[]),
            ("accepted again after the reopen", chain(Done, InProgress).event("T-2", "claimed", json!({})).event("T-1", "reopened", json!({"reason": "r"})), &[]),
            ("a dependency waiver answers a reopened flag", reopened_after_claim().event("T-2", "dep_waived", json!({"dep": "T-1", "reason": "go on"})), &[]),
        ];
        for (name, fx, want) in cases {
            let want: Vec<(FlagKind, String)> = want.iter().map(|(k, t)| (*k, t.to_string())).collect();
            assert_eq!(flags(fx, "T-2"), want, "{name}");
        }
    }
}
