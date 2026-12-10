//! Derived state: accepted, readiness, columns, plan progress, waves,
//! independence, `next` ordering and `status`.
//!
//! Everything here is a pure function over a [`Snapshot`] loaded once per
//! command (`store::snapshot::load_snapshot`). Nothing reads the database or
//! the clock: the current time is an argument. So the CLI, the board and the
//! Stage 2 runner get the same answers for the same snapshot and time, and
//! every rule is testable without a store. Nothing computed here is stored.

pub mod backlog;
pub mod checks;
pub mod columns;
pub mod flags;
pub mod githeads;
pub mod graph;
pub mod order;
pub mod plans;
pub mod readiness;
pub mod revisions;
pub mod status;
pub mod verify;

#[cfg(test)]
pub(crate) mod fixture;

use std::collections::BTreeMap;

use jiff::Timestamp;
use serde_json::Value;

use crate::model::{Item, ItemId, Plan, Project};

use checks::{CheckCtx, CheckOutcome, Registry};
use columns::Placement;
use flags::UpstreamFlag;
use plans::PlanView;
use readiness::Readiness;

/// Everything derived state reads about one project, loaded in one go.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub project: Project,
    pub items: BTreeMap<ItemId, Item>,
    /// `depends` edges as `(dependent, upstream)`.
    pub depends: Vec<(ItemId, ItemId)>,
    /// The plan each item belongs to, with its position in that plan.
    pub plan_of: BTreeMap<ItemId, PlanSlot>,
    /// The item each item was attached to (`from` edges), as `(item, origin)`.
    /// Information only: nothing derived reads it.
    pub from_of: BTreeMap<ItemId, ItemId>,
    pub plans: BTreeMap<ItemId, Plan>,
    /// Every event in the project, oldest first (by `events.id`). Payloads
    /// are only loaded for the kinds derived state inspects; the others are `{}`.
    pub events: Vec<Event>,
    /// Read-time git answers for the `merged` check (empty unless the loader probed).
    pub git: githeads::GitFacts,
}

/// Where an item sits in its plan: the `plan` edge and its attributes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanSlot {
    pub plan: ItemId,
    pub ord: i64,
    /// The plan version that dropped the item (re-import marks it, never
    /// deletes it). `None` while the plan's latest version still has it.
    pub orphaned: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct Event {
    /// The monotonic `events.id`: later events have larger ids.
    pub id: i64,
    /// The item or plan the event is about; `None` for project-level events.
    pub subject: Option<ItemId>,
    pub kind: String,
    pub actor: String,
    pub payload: Value,
    pub created_at: String,
}

impl Snapshot {
    pub fn item(&self, id: &ItemId) -> Option<&Item> {
        self.items.get(id)
    }

    /// The items `id` depends on, sorted.
    pub fn upstreams(&self, id: &ItemId) -> Vec<&ItemId> {
        let mut ups: Vec<&ItemId> = self
            .depends
            .iter()
            .filter(|(from, _)| from == id)
            .map(|(_, to)| to)
            .collect();
        ups.sort();
        ups
    }

    /// The items that depend directly on `id`, sorted.
    pub fn dependents(&self, id: &ItemId) -> Vec<&ItemId> {
        let mut downs: Vec<&ItemId> = self
            .depends
            .iter()
            .filter(|(_, to)| to == id)
            .map(|(from, _)| from)
            .collect();
        downs.sort();
        downs
    }

    /// Events about `subject`, oldest first.
    pub fn events_for<'a>(&'a self, subject: &'a ItemId) -> impl Iterator<Item = &'a Event> {
        self.events
            .iter()
            .filter(move |e| e.subject.as_ref() == Some(subject))
    }
}

/// What derived state says about one item.
#[derive(Debug, Clone)]
pub struct ItemView {
    /// One outcome per name in the item's `checks`, in that order.
    pub checks: Vec<CheckOutcome>,
    /// Done, and every check passed or was waived.
    pub accepted: bool,
    pub readiness: Readiness,
    pub placement: Placement,
    /// Upstream changes the operator has to act on (T-10).
    pub flags: Vec<UpstreamFlag>,
}

/// Derived state for a whole snapshot, computed once per command.
#[derive(Debug, Clone)]
pub struct Evaluation {
    /// The time the caller passed in. Ages in `status` are measured from it.
    pub now: Timestamp,
    pub items: BTreeMap<ItemId, ItemView>,
    pub plans: BTreeMap<ItemId, PlanView>,
}

impl Evaluation {
    pub fn item(&self, id: &ItemId) -> Option<&ItemView> {
        self.items.get(id)
    }
}

/// Compute everything for `snapshot` at time `now`.
///
/// Order matters: an item's checks and acceptance depend only on the item
/// itself, so they are computed first for every item; readiness then looks
/// up each upstream's results; placement and plan progress come last.
pub fn evaluate(snapshot: &Snapshot, registry: &Registry, now: Timestamp) -> Evaluation {
    let ctx = CheckCtx { snapshot, registry };

    let mut outcomes: BTreeMap<ItemId, Vec<CheckOutcome>> = BTreeMap::new();
    for item in snapshot.items.values() {
        outcomes.insert(item.id.clone(), checks::evaluate_item(&ctx, item));
    }

    let mut items = BTreeMap::new();
    for item in snapshot.items.values() {
        let item_checks = outcomes.get(&item.id).cloned().unwrap_or_default();
        let readiness = readiness::readiness(snapshot, item, &outcomes);
        let in_plan = snapshot.plan_of.contains_key(&item.id);
        let placement = columns::placement(item, in_plan, &readiness, &item_checks);
        let accepted = checks::is_accepted(item, &item_checks);
        let flags = flags::upstream_flags(snapshot, item, &outcomes);
        items.insert(
            item.id.clone(),
            ItemView {
                checks: item_checks,
                accepted,
                readiness,
                placement,
                flags,
            },
        );
    }

    let mut plan_views = BTreeMap::new();
    for plan in snapshot.plans.values() {
        plan_views.insert(plan.id.clone(), plans::plan_view(&ctx, plan, &items));
    }

    Evaluation {
        now,
        items,
        plans: plan_views,
    }
}
