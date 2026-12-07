//! Test-only builders for snapshots, and a registry of test check kinds.

use std::collections::BTreeMap;

use serde_json::Value;

use super::checks::{CheckCtx, CheckKind, CheckResult, CheckScope, CheckStatus, Registry, Target};
use super::{Event, PlanSlot, Snapshot};
use crate::model::{Item, ItemId, ItemKind, Plan, PlanStatus, Project, State, Triage};

pub fn id(s: &str) -> ItemId {
    ItemId::parse(s).unwrap()
}

pub fn ids<'a>(list: impl IntoIterator<Item = &'a ItemId>) -> Vec<String> {
    list.into_iter().map(ToString::to_string).collect()
}

/// A snapshot builder. Items start `open` and triaged `ready`, with no plan
/// and no checks, so each case only states what is different.
pub struct Fx {
    snap: Snapshot,
}

impl Fx {
    pub fn new() -> Fx {
        Fx {
            snap: Snapshot {
                project: Project {
                    id: 1,
                    name: "fixture".to_string(),
                    created_at: "2026-11-01T00:00:00.000Z".to_string(),
                },
                items: BTreeMap::new(),
                depends: Vec::new(),
                plan_of: BTreeMap::new(),
                from_of: BTreeMap::new(),
                plans: BTreeMap::new(),
                events: Vec::new(),
                git: Default::default(),
            },
        }
    }

    pub fn item(mut self, item_id: &str, f: impl FnOnce(&mut Item)) -> Fx {
        let item_id = id(item_id);
        let kind = if item_id.prefix == crate::model::Prefix::Op {
            ItemKind::Operator
        } else {
            ItemKind::Task
        };
        let mut item = Item {
            id: item_id.clone(),
            kind,
            title: format!("Title of {item_id}"),
            summary: None,
            spec: String::new(),
            criteria: String::new(),
            state: State::Open,
            triage: Triage::Ready,
            checks: Vec::new(),
            verify: Vec::new(),
            risk: None,
            risk_reason: None,
            track: None,
            model_class: None,
            owner: None,
            claimed_at: None,
            source_plan_version: None,
            created_at: "2026-11-01T00:00:00.000Z".to_string(),
            updated_at: "2026-11-01T00:00:00.000Z".to_string(),
        };
        f(&mut item);
        self.snap.items.insert(item_id, item);
        self
    }

    /// Shorthand for an item in a given state.
    pub fn state(self, item_id: &str, state: State) -> Fx {
        self.item(item_id, |i| i.state = state)
    }

    /// `from` depends on `to`.
    pub fn dep(mut self, from: &str, to: &str) -> Fx {
        self.snap.depends.push((id(from), id(to)));
        self
    }

    /// `item` is attached to `origin` (a `from` edge).
    pub fn from(mut self, item: &str, origin: &str) -> Fx {
        self.snap.from_of.insert(id(item), id(origin));
        self
    }

    pub fn plan(mut self, plan_id: &str, status: PlanStatus, checks: &[&str]) -> Fx {
        let plan = Plan {
            id: id(plan_id),
            title: format!("Title of {plan_id}"),
            status,
            checks: checks.iter().map(ToString::to_string).collect(),
            merge_target: None,
        };
        self.snap.plans.insert(plan.id.clone(), plan);
        self
    }

    pub fn in_plan(mut self, item_id: &str, plan_id: &str, ord: i64) -> Fx {
        self.snap.plan_of.insert(
            id(item_id),
            PlanSlot {
                plan: id(plan_id),
                ord,
                orphaned: None,
            },
        );
        self
    }

    /// Mark an item as removed from its plan in `version` (re-import).
    pub fn orphaned(mut self, item_id: &str, version: u32) -> Fx {
        if let Some(slot) = self.snap.plan_of.get_mut(&id(item_id)) {
            slot.orphaned = Some(version);
        }
        self
    }

    /// Append an event; ids increase in the order events are added.
    pub fn event(mut self, subject: &str, kind: &str, payload: Value) -> Fx {
        let next = self.snap.events.len() as i64 + 1;
        self.snap.events.push(Event {
            id: next,
            subject: Some(id(subject)),
            kind: kind.to_string(),
            actor: "operator".to_string(),
            payload,
            created_at: "2026-11-01T00:00:00.000Z".to_string(),
        });
        self
    }

    pub fn build(self) -> Snapshot {
        self.snap
    }
}

/// The latest `<name>_passed` / `<name>_failed` event decides; none is pending.
fn by_events(ctx: &CheckCtx<'_>, target: Target<'_>, name: &str) -> CheckResult {
    let passed = format!("{name}_passed");
    let failed = format!("{name}_failed");
    let latest = ctx
        .snapshot
        .events_for(target.id())
        .filter(|e| e.kind == passed || e.kind == failed)
        .last();
    match latest {
        Some(e) if e.kind == passed => {
            CheckResult::new(CheckStatus::Passed, format!("{name} passed"))
        }
        Some(_) => CheckResult::new(CheckStatus::Failed, format!("{name} failed")),
        None => CheckResult::new(CheckStatus::Pending, format!("{name} not run")),
    }
}

fn tests_check(ctx: &CheckCtx<'_>, target: Target<'_>) -> CheckResult {
    by_events(ctx, target, "tests")
}

fn lint_check(ctx: &CheckCtx<'_>, target: Target<'_>) -> CheckResult {
    by_events(ctx, target, "lint")
}

fn signoff_check(ctx: &CheckCtx<'_>, target: Target<'_>) -> CheckResult {
    by_events(ctx, target, "signoff")
}

/// Item kinds `tests` and `lint`, and a plan kind `signoff`, standing in for
/// the kinds later packages add.
pub fn test_registry() -> Registry {
    Registry::new(vec![
        CheckKind {
            name: "tests",
            scope: CheckScope::Item,
            eval: tests_check,
        },
        CheckKind {
            name: "lint",
            scope: CheckScope::Item,
            eval: lint_check,
        },
        CheckKind {
            name: "signoff",
            scope: CheckScope::Plan,
            eval: signoff_check,
        },
    ])
}
