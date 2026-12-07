//! Re-import: compare a validated plan with what the store holds for it, and
//! write the difference as a new plan version.
//!
//! Items are matched by ID. The rules (UC3, 5.11):
//! - an item that is still `open` is updated in place;
//! - an item that has started (any other state) is never overwritten: the
//!   differences become a pending revision (a `revision_pending` event) for
//!   the operator;
//! - an item with an outstanding revision that the file now matches (as
//!   stored) has the revision withdrawn, which the diff names: as its own
//!   case, or on a `restored` item (an export shows items as stored, so
//!   re-importing one is how this happens);
//! - an item missing from the file is marked orphaned on its plan edge,
//!   never deleted; one that comes back is restored;
//! - an item the file adds (a `new-<n>` key or an unused literal ID) is
//!   created.
//!
//! Triage is the operator's (the `triage` verb), so a re-import never
//! changes an existing item's triage; a difference is reported as a warning.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{ImportRequest, ItemSpec, PlanSpec, Problem, Source, add_edge, import_graph};
use crate::derive::Snapshot;
use crate::derive::revisions::outstanding_revision;
use crate::error::Error;
use crate::model::edges::EdgeType;
use crate::model::{Item, ItemId, Named, NewItem, PlanRecord, PlanVersion, State, time};
use crate::store::{edges, events, items, plans};

/// What happens to one item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    /// New in this version: created.
    Added,
    /// Open, and its fields differ: updated in place.
    Updated,
    /// Started, and its fields differ: left as is, revision pending.
    PendingRevision,
    /// No longer in the file: marked orphaned, not deleted.
    Orphaned,
    /// Orphaned before and back in the file, with no field changes.
    Restored,
    /// Started, with a pending revision, and the file now matches the item
    /// as stored: the revision is withdrawn.
    RevisionWithdrawn,
}

impl Change {
    pub fn label(self) -> &'static str {
        match self {
            Change::Added => "added",
            Change::Updated => "updated",
            Change::PendingRevision => "pending revision",
            Change::Orphaned => "orphaned",
            Change::Restored => "restored",
            Change::RevisionWithdrawn => "revision withdrawn",
        }
    }
}

/// An item gaining or losing checks, and who that touches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckChange {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    /// The items whose readiness reads this item's acceptance: its direct
    /// dependents after the import.
    pub affects: Vec<ItemId>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ItemChange {
    pub id: ItemId,
    pub title: String,
    pub change: Change,
    /// The item's state now (`open` for an added item).
    pub state: State,
    /// The fields that differ, in a fixed order. Empty for added and
    /// orphaned items; for a withdrawn revision (`revision_withdrawn`, or a
    /// `restored` item that had one), the fields that revision had.
    pub fields: Vec<String>,
    /// The version of the revision this import withdraws: the item matches
    /// the file as stored, so its outstanding revision no longer applies.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub withdrawn: Option<u32>,
    /// Also brought back from orphaned (an updated or pending item).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub restored: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checks: Option<CheckChange>,
}

/// A re-import's diff against the store.
#[derive(Debug, Clone, Serialize)]
pub struct PlanDiff {
    /// The store's latest version before this import.
    pub latest_version: u32,
    /// The version this import writes.
    pub version: u32,
    /// The version the file was written against: its `base`, or the
    /// latest when it has none.
    pub base: u32,
    /// Plan header fields that change, such as `goal` or `item_checks`.
    pub header: Vec<&'static str>,
    /// Every item that changes: file order, then orphaned items.
    pub items: Vec<ItemChange>,
    /// How many of the file's items match the store exactly.
    pub unchanged: usize,
}

impl PlanDiff {
    fn ids(&self, change: Change) -> Vec<String> {
        self.items
            .iter()
            .filter(|c| c.change == change)
            .map(|c| c.id.to_string())
            .collect()
    }

    /// The summary kept in the `imported` event, which a later stale-base
    /// warning lists.
    pub fn summary(&self) -> VersionChanges {
        VersionChanges {
            header: self.header.iter().map(ToString::to_string).collect(),
            added: self.ids(Change::Added),
            updated: self.ids(Change::Updated),
            pending_revision: self.ids(Change::PendingRevision),
            orphaned: self.ids(Change::Orphaned),
            revision_withdrawn: self
                .items
                .iter()
                .filter(|c| c.withdrawn.is_some())
                .map(|c| c.id.to_string())
                .collect(),
            restored: self
                .items
                .iter()
                .filter(|c| c.change == Change::Restored || c.restored)
                .map(|c| c.id.to_string())
                .collect(),
        }
    }
}

/// What one version changed, as IDs and field names.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionChanges {
    #[serde(default)]
    pub header: Vec<String>,
    #[serde(default)]
    pub added: Vec<String>,
    #[serde(default)]
    pub updated: Vec<String>,
    #[serde(default)]
    pub pending_revision: Vec<String>,
    #[serde(default)]
    pub orphaned: Vec<String>,
    #[serde(default)]
    pub restored: Vec<String>,
    #[serde(default)]
    pub revision_withdrawn: Vec<String>,
}

impl VersionChanges {
    /// `updated T-3, T-4; added T-9`, or `no item or header changes`.
    pub fn describe(&self) -> String {
        let parts: Vec<String> = [
            ("header", &self.header),
            ("added", &self.added),
            ("updated", &self.updated),
            ("pending revision", &self.pending_revision),
            ("orphaned", &self.orphaned),
            ("restored", &self.restored),
            ("revision withdrawn", &self.revision_withdrawn),
        ]
        .into_iter()
        .filter(|(_, list)| !list.is_empty())
        .map(|(name, list)| format!("{name} {}", list.join(", ")))
        .collect();
        if parts.is_empty() {
            "no item or header changes".to_string()
        } else {
            parts.join("; ")
        }
    }
}

/// One version between a stale base and the latest.
#[derive(Debug, Clone, Serialize)]
pub struct VersionSummary {
    pub version: u32,
    pub changes: VersionChanges,
}

/// The file's `base` is behind the latest version.
#[derive(Debug, Clone, Serialize)]
pub struct StaleBase {
    pub base: u32,
    pub latest: u32,
    /// Each version after the base, oldest first.
    pub versions: Vec<VersionSummary>,
}

// ---------------------------------------------------------------------- diff

/// Is `id` in plan `plan` in the store (orphaned or not)?
fn member(snapshot: &Snapshot, plan: &ItemId, id: &ItemId) -> bool {
    snapshot.plan_of.get(id).is_some_and(|s| &s.plan == plan)
}

fn sorted(ids: &[ItemId]) -> Vec<ItemId> {
    let mut out = ids.to_vec();
    out.sort();
    out.dedup();
    out
}

/// The fields of `spec` that differ from the stored item, in a fixed order.
/// Triage is not compared (see the module comment).
fn changed_fields(spec: &ItemSpec, item: &Item, snapshot: &Snapshot) -> Vec<&'static str> {
    let stored_depends: Vec<ItemId> = snapshot.upstreams(&item.id).into_iter().cloned().collect();
    let mut fields = Vec::new();
    let mut differs = |name: &'static str, different: bool| {
        if different {
            fields.push(name);
        }
    };
    differs("title", spec.title != item.title);
    differs("summary", spec.summary != item.summary);
    differs("spec", spec.spec != item.spec);
    differs("criteria", spec.criteria != item.criteria);
    differs("checks", spec.checks != item.checks);
    differs("verify", spec.verify != item.verify);
    differs("depends", sorted(&spec.depends) != stored_depends);
    differs("risk", spec.risk != item.risk);
    differs("risk_reason", spec.risk_reason != item.risk_reason);
    differs("track", spec.track != item.track);
    differs("model", spec.model != item.model_class);
    fields
}

fn header_fields(spec: &PlanSpec, record: &PlanRecord) -> Vec<&'static str> {
    let h = &spec.header;
    let mut fields = Vec::new();
    let mut differs = |name: &'static str, different: bool| {
        if different {
            fields.push(name);
        }
    };
    differs("title", h.title != record.title);
    differs("track", h.track != record.track);
    differs("checks", h.checks != record.checks);
    differs("item_checks", h.item_checks != record.item_checks);
    differs("merge_target", h.merge_target != record.merge_target);
    differs("goal", h.goal != record.goal);
    differs("constraints", h.constraints != record.constraints);
    differs("non_goals", h.non_goals != record.non_goals);
    differs(
        "success_criteria",
        h.success_criteria != record.success_criteria,
    );
    fields
}

/// The direct dependents of `id` once the import is applied, from the graph
/// it leaves (`import_graph`): a started item counts by its stored
/// `depends`, since its file `depends` are only a pending revision.
fn dependents_after(spec: &PlanSpec, snapshot: &Snapshot, id: &ItemId) -> Vec<ItemId> {
    let out: BTreeSet<ItemId> = import_graph(spec, snapshot)
        .into_iter()
        .filter(|(_, to)| to == id)
        .map(|(from, _)| from)
        .collect();
    out.into_iter().collect()
}

fn check_change(
    spec: &PlanSpec,
    item: &ItemSpec,
    stored: &Item,
    snapshot: &Snapshot,
) -> Option<CheckChange> {
    let missing_from = |a: &[String], b: &[String]| -> Vec<String> {
        a.iter().filter(|c| !b.contains(c)).cloned().collect()
    };
    let added = missing_from(&item.checks, &stored.checks);
    let removed = missing_from(&stored.checks, &item.checks);
    // A reorder still shows as a `checks` field change, but no check is
    // gained or lost, so no one's readiness changes.
    if added.is_empty() && removed.is_empty() {
        return None;
    }
    Some(CheckChange {
        added,
        removed,
        affects: dependents_after(spec, snapshot, &item.id),
    })
}

/// Compare `spec` with plan `record` in `snapshot`. Returns the diff and
/// its warnings (`triage_kept`).
pub fn diff(
    spec: &PlanSpec,
    record: &PlanRecord,
    snapshot: &Snapshot,
    latest: u32,
    base: u32,
) -> (PlanDiff, Vec<Problem>) {
    let plan = &record.id;
    let mut warnings = Vec::new();
    let mut changes = Vec::new();
    let mut unchanged = 0;
    for item in &spec.items {
        let stored = snapshot
            .item(&item.id)
            .filter(|_| member(snapshot, plan, &item.id));
        let Some(stored) = stored else {
            changes.push(ItemChange {
                id: item.id.clone(),
                title: item.title.clone(),
                change: Change::Added,
                state: State::Open,
                fields: Vec::new(),
                withdrawn: None,
                restored: false,
                checks: None,
            });
            continue;
        };
        if item.triage != stored.triage {
            warnings.push(Problem::new(
                item.line.unwrap_or(1),
                "triage_kept",
                format!(
                    "{} is triaged {} in the store and {} in the file; re-import keeps the store's (change it with shogen triage)",
                    item.id,
                    stored.triage.as_str(),
                    item.triage.as_str()
                ),
            ));
        }
        let fields = changed_fields(item, stored, snapshot);
        let was_orphaned = snapshot
            .plan_of
            .get(&item.id)
            .is_some_and(|s| s.orphaned.is_some());
        // Outstanding even when not pending (cancelled or orphaned), so a
        // match that clears it is always named.
        let outstanding = outstanding_revision(snapshot, stored);
        if fields.is_empty() && !was_orphaned {
            if let Some(p) = outstanding {
                changes.push(ItemChange {
                    id: item.id.clone(),
                    title: item.title.clone(),
                    change: Change::RevisionWithdrawn,
                    state: stored.state,
                    fields: p.fields,
                    withdrawn: Some(p.version),
                    restored: false,
                    checks: None,
                });
            } else {
                unchanged += 1;
            }
            continue;
        }
        if fields.is_empty() {
            // Back from orphaned, matching the item as stored.
            let (withdrawn, fields) = match outstanding {
                Some(p) => (Some(p.version), p.fields),
                None => (None, Vec::new()),
            };
            changes.push(ItemChange {
                id: item.id.clone(),
                title: item.title.clone(),
                change: Change::Restored,
                state: stored.state,
                fields,
                withdrawn,
                restored: false,
                checks: None,
            });
            continue;
        }
        let change = if stored.state == State::Open {
            Change::Updated
        } else {
            Change::PendingRevision
        };
        changes.push(ItemChange {
            id: item.id.clone(),
            title: item.title.clone(),
            change,
            state: stored.state,
            restored: was_orphaned,
            checks: check_change(spec, item, stored, snapshot),
            fields: fields.into_iter().map(str::to_string).collect(),
            withdrawn: None,
        });
    }

    // Members of the plan the file no longer lists, in plan order.
    let in_file: BTreeSet<&ItemId> = spec.items.iter().map(|i| &i.id).collect();
    let mut dropped: Vec<(&ItemId, i64)> = snapshot
        .plan_of
        .iter()
        .filter(|(id, slot)| &slot.plan == plan && slot.orphaned.is_none() && !in_file.contains(id))
        .map(|(id, slot)| (id, slot.ord))
        .collect();
    dropped.sort_by_key(|(id, ord)| (*ord, (*id).clone()));
    for (id, _) in dropped {
        if let Some(item) = snapshot.item(id) {
            changes.push(ItemChange {
                id: id.clone(),
                title: item.title.clone(),
                change: Change::Orphaned,
                state: item.state,
                fields: Vec::new(),
                withdrawn: None,
                restored: false,
                checks: None,
            });
        }
    }

    let diff = PlanDiff {
        latest_version: latest,
        version: latest + 1,
        base,
        header: header_fields(spec, record),
        items: changes,
        unchanged,
    };
    (diff, warnings)
}

// --------------------------------------------------------------------- write

/// Give every `new-<n>` item its real ID, and rewrite the spec (IDs and
/// `depends`) to match. Literal IDs new to the store are reserved first, so
/// an allocated number never lands on one of them.
pub fn allocate_new_ids(
    tx: &Connection,
    project_id: i64,
    spec: &mut PlanSpec,
    snapshot: &Snapshot,
) -> Result<(), Error> {
    let provisional: BTreeSet<ItemId> = spec.new_ids.iter().map(|n| n.id.clone()).collect();
    for item in &spec.items {
        if !provisional.contains(&item.id) && snapshot.item(&item.id).is_none() {
            items::bump_counter_past(tx, project_id, &item.id)?;
        }
    }
    let mut remap: BTreeMap<ItemId, ItemId> = BTreeMap::new();
    for new in &mut spec.new_ids {
        let real = items::allocate_id(tx, project_id, new.id.prefix)?;
        remap.insert(new.id.clone(), real.clone());
        new.id = real;
    }
    let map = |id: &ItemId| remap.get(id).cloned().unwrap_or_else(|| id.clone());
    for item in &mut spec.items {
        item.id = map(&item.id);
        item.depends = item.depends.iter().map(map).collect();
    }
    Ok(())
}

/// The item with the plan-owned fields from `spec`.
fn with_plan_fields(stored: &Item, spec: &ItemSpec, version: u32) -> Item {
    Item {
        title: spec.title.clone(),
        summary: spec.summary.clone(),
        spec: spec.spec.clone(),
        criteria: spec.criteria.clone(),
        checks: spec.checks.clone(),
        verify: spec.verify.clone(),
        risk: spec.risk,
        risk_reason: spec.risk_reason.clone(),
        track: spec.track.clone(),
        model_class: spec.model,
        source_plan_version: Some(i64::from(version)),
        ..stored.clone()
    }
}

/// Everything a re-import writes, in one transaction: the version row, the
/// header, each item by its change, the plan and `depends` edges, and the
/// events. `spec` already has real IDs (`allocate_new_ids`) and `diff` was
/// computed from it.
#[allow(clippy::too_many_arguments)]
pub fn write_revision(
    tx: &Connection,
    project_id: i64,
    record: &PlanRecord,
    spec: &PlanSpec,
    diff: &PlanDiff,
    snapshot: &Snapshot,
    source: &Source,
    text: &str,
    req: &ImportRequest<'_>,
) -> Result<(), Error> {
    let plan = &record.id;
    let plan_text = plan.to_string();
    let now = time::format(req.now);
    let actor = req.actor;
    let version = diff.version;
    let v64 = i64::from(version);

    plans::insert_version(
        tx,
        project_id,
        plan,
        &PlanVersion {
            version,
            base_version: spec.header.base,
            source_path: Some(source.path.clone()),
            source_sha256: source.sha256.clone(),
            imported_at: now.clone(),
        },
        text,
    )?;
    if !diff.header.is_empty() {
        let h = &spec.header;
        plans::update_header(
            tx,
            project_id,
            &PlanRecord {
                title: h.title.clone(),
                checks: h.checks.clone(),
                item_checks: h.item_checks.clone(),
                merge_target: h.merge_target.clone(),
                goal: h.goal.clone(),
                constraints: h.constraints.clone(),
                non_goals: h.non_goals.clone(),
                success_criteria: h.success_criteria.clone(),
                track: h.track.clone(),
                updated_at: now.clone(),
                ..record.clone()
            },
        )?;
    }
    events::insert(
        tx,
        project_id,
        Some(&plan_text),
        "imported",
        actor,
        &json!({
            "version": version,
            "base": spec.header.base,
            "source_path": source.path,
            "sha256": source.sha256,
            "items": spec.items.len(),
            "changes": diff.summary(),
        }),
        &now,
    )?;

    let change_of: BTreeMap<&ItemId, &ItemChange> = diff.items.iter().map(|c| (&c.id, c)).collect();
    let item_event = |id: &ItemId, kind: &str, payload: serde_json::Value| {
        events::insert(
            tx,
            project_id,
            Some(&id.to_string()),
            kind,
            actor,
            &payload,
            &now,
        )
    };

    // Items first, so the edges between them can be validated.
    for item in &spec.items {
        let change = change_of.get(&item.id);
        match change.map(|c| c.change) {
            Some(Change::Added) => {
                let mut new = NewItem::new(item.kind, &item.title);
                new.summary = item.summary.clone();
                new.spec = item.spec.clone();
                new.criteria = item.criteria.clone();
                new.triage = item.triage;
                new.checks = item.checks.clone();
                new.verify = item.verify.clone();
                new.track = item.track.clone();
                new.model_class = item.model;
                new.risk = item.risk;
                new.risk_reason = item.risk_reason.clone();
                new.source_plan_version = Some(v64);
                items::insert_item(tx, project_id, &item.id, &new, &now)?;
                item_event(
                    &item.id,
                    "created",
                    json!({ "kind": item.kind, "title": item.title, "plan": plan, "version": version }),
                )?;
            }
            Some(Change::Updated) => {
                let stored = snapshot.item(&item.id).ok_or_else(|| missing(&item.id))?;
                items::update_from_plan(
                    tx,
                    project_id,
                    &with_plan_fields(stored, item, version),
                    &now,
                )?;
                let fields = change.map(|c| c.fields.clone()).unwrap_or_default();
                item_event(
                    &item.id,
                    "revised",
                    json!({ "plan": plan, "version": version, "fields": fields }),
                )?;
            }
            Some(Change::PendingRevision) => {
                let fields = change.map(|c| c.fields.clone()).unwrap_or_default();
                item_event(
                    &item.id,
                    "revision_pending",
                    json!({ "plan": plan, "version": version, "fields": fields }),
                )?;
            }
            // The item matches this version, which also moves it past any
            // outstanding revision (withdrawn below).
            Some(Change::Restored | Change::RevisionWithdrawn) | None => {
                items::set_source_version(tx, project_id, &item.id, v64)?;
            }
            Some(Change::Orphaned) => {}
        }
        if let Some(withdrawn) = change.and_then(|c| c.withdrawn) {
            item_event(
                &item.id,
                "revision_withdrawn",
                json!({ "plan": plan, "version": version, "withdrawn": withdrawn }),
            )?;
        }
        if change.is_some_and(|c| c.change == Change::Restored || c.restored) {
            item_event(
                &item.id,
                "restored",
                json!({ "plan": plan, "version": version }),
            )?;
        }
    }

    // Plan edges: the file's items in file order, then the orphaned ones
    // (newly or earlier), which keep their relative order after them.
    let mut ord: i64 = 0;
    for item in &spec.items {
        ord += 1;
        let attrs = json!({ "ord": ord });
        match snapshot.plan_of.get(&item.id).filter(|s| &s.plan == plan) {
            None => add_edge(
                tx,
                project_id,
                &item.id,
                plan,
                EdgeType::Plan,
                &attrs,
                actor,
                &now,
            )?,
            Some(slot) if slot.ord != ord || slot.orphaned.is_some() => {
                set_plan_attrs(tx, project_id, &item.id, plan, &attrs, actor, &now)?;
            }
            Some(_) => {}
        }
    }
    let in_file: BTreeSet<&ItemId> = spec.items.iter().map(|i| &i.id).collect();
    let mut left: Vec<(&ItemId, i64, Option<u32>)> = snapshot
        .plan_of
        .iter()
        .filter(|(id, slot)| &slot.plan == plan && !in_file.contains(id))
        .map(|(id, slot)| (id, slot.ord, slot.orphaned))
        .collect();
    left.sort_by_key(|(id, ord, _)| (*ord, (*id).clone()));
    for (id, old_ord, orphaned) in left {
        ord += 1;
        let since = orphaned.unwrap_or(version);
        let attrs = json!({ "ord": ord, "orphaned": since });
        if orphaned.is_none() {
            item_event(id, "orphaned", json!({ "plan": plan, "version": version }))?;
        }
        if orphaned.is_none() || old_ord != ord {
            set_plan_attrs(tx, project_id, id, plan, &attrs, actor, &now)?;
        }
    }

    // `depends`: removals first, so a reshaped graph never passes through a
    // cycle, then additions (updated and added items only).
    let mut additions: Vec<(&ItemId, &ItemId)> = Vec::new();
    for item in &spec.items {
        let change = change_of.get(&item.id).map(|c| c.change);
        match change {
            Some(Change::Added) => {
                additions.extend(item.depends.iter().map(|d| (&item.id, d)));
            }
            Some(Change::Updated) => {
                let stored = snapshot.upstreams(&item.id);
                for old in &stored {
                    if !item.depends.contains(old) {
                        edges::remove_edge(tx, project_id, &item.id, old, EdgeType::Depends)?;
                        item_event(
                            &item.id,
                            "edge_removed",
                            json!({ "type": EdgeType::Depends.as_str(), "to": old }),
                        )?;
                    }
                }
                additions.extend(
                    item.depends
                        .iter()
                        .filter(|d| !stored.contains(d))
                        .map(|d| (&item.id, d)),
                );
            }
            _ => {}
        }
    }
    for (from, to) in additions {
        add_edge(
            tx,
            project_id,
            from,
            to,
            EdgeType::Depends,
            &json!({}),
            actor,
            &now,
        )?;
    }
    Ok(())
}

fn missing(id: &ItemId) -> Error {
    Error::StoreCorrupt {
        message: format!("{id} is in the diff but not in the snapshot"),
    }
}

/// Replace a plan edge's attributes, and its event.
#[allow(clippy::too_many_arguments)]
fn set_plan_attrs(
    tx: &Connection,
    project_id: i64,
    from: &ItemId,
    plan: &ItemId,
    attrs: &serde_json::Value,
    actor: &str,
    now: &str,
) -> Result<(), Error> {
    if edges::set_attrs(tx, project_id, from, plan, EdgeType::Plan, attrs)? {
        events::insert(
            tx,
            project_id,
            Some(&from.to_string()),
            "edge_updated",
            actor,
            &json!({ "type": EdgeType::Plan.as_str(), "to": plan, "attrs": attrs }),
            now,
        )?;
    }
    Ok(())
}

/// The stale-base summary: what each version after `base` changed, from
/// the `imported` events. `None` unless `base` is behind `latest`.
pub fn stale_base(
    conn: &Connection,
    project_id: i64,
    plan: &ItemId,
    base: u32,
    latest: u32,
) -> Result<Option<StaleBase>, Error> {
    if base >= latest {
        return Ok(None);
    }
    let mut versions = Vec::new();
    for payload in events::payloads(conn, project_id, &plan.to_string(), "imported")? {
        let Some(version) = payload
            .get("version")
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
        else {
            continue;
        };
        if version <= base || version > latest {
            continue;
        }
        let changes = payload
            .get("changes")
            .cloned()
            .map(serde_json::from_value::<VersionChanges>)
            .transpose()?
            .unwrap_or_default();
        versions.push(VersionSummary { version, changes });
    }
    Ok(Some(StaleBase {
        base,
        latest,
        versions,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::derive::fixture::{Fx, test_registry};
    use crate::model::PlanStatus;
    use crate::plan::{parse, validate};

    fn record() -> PlanRecord {
        PlanRecord {
            id: ItemId::parse("PLAN-1").unwrap(),
            title: "P".into(),
            status: PlanStatus::Active,
            checks: Vec::new(),
            item_checks: Vec::new(),
            merge_target: None,
            goal: String::new(),
            constraints: String::new(),
            non_goals: String::new(),
            success_criteria: String::new(),
            track: None,
            created_at: "t".into(),
            updated_at: "t".into(),
        }
    }

    /// PLAN-1 with T-1 (done) and T-2 (open, depends on T-1); T-3, outside
    /// the plan, also depends on T-1.
    fn snapshot() -> Snapshot {
        Fx::new()
            .plan("PLAN-1", PlanStatus::Active, &[])
            .item("T-1", |i| i.state = State::Done)
            .item("T-2", |_| {})
            .item("T-3", |_| {})
            .in_plan("T-1", "PLAN-1", 1)
            .in_plan("T-2", "PLAN-1", 2)
            .dep("T-2", "T-1")
            .dep("T-3", "T-1")
            .build()
    }

    fn diff_of(source: &str) -> PlanDiff {
        let snap = snapshot();
        let (spec, problems) =
            validate::validate(&parse::parse(source), &snap, &test_registry(), &[]);
        assert_eq!(problems, []);
        diff(&spec, &record(), &snap, 1, 1).0
    }

    #[test]
    fn check_changes_list_the_items_whose_readiness_reads_them() {
        let source = "# P\n\n```yaml\nid: PLAN-1\n```\n\n\
            ### T-1: Title of T-1\n\n```yaml\nid: T-1\nchecks: [tests]\n```\n\n\
            ### T-2: Title of T-2\n\n```yaml\nid: T-2\ndepends: [T-1]\nchecks: [lint]\n```\n";
        let d = diff_of(source);
        let got: Vec<(String, Change, Vec<String>, Option<CheckChange>)> = d
            .items
            .iter()
            .map(|c| {
                (
                    c.id.to_string(),
                    c.change,
                    c.fields.clone(),
                    c.checks.clone(),
                )
            })
            .collect();
        let id = |s: &str| ItemId::parse(s).unwrap();
        assert_eq!(
            got,
            [
                (
                    "T-1".to_string(),
                    Change::PendingRevision,
                    vec!["checks".to_string()],
                    Some(CheckChange {
                        added: vec!["tests".into()],
                        removed: vec![],
                        affects: vec![id("T-2"), id("T-3")],
                    })
                ),
                (
                    "T-2".to_string(),
                    Change::Updated,
                    vec!["checks".to_string()],
                    Some(CheckChange {
                        added: vec!["lint".into()],
                        removed: vec![],
                        affects: vec![],
                    })
                ),
            ]
        );
    }

    #[test]
    fn summary_describes_each_case() {
        let changes = VersionChanges {
            added: vec!["T-5".into()],
            orphaned: vec!["T-4".into()],
            ..VersionChanges::default()
        };
        assert_eq!(changes.describe(), "added T-5; orphaned T-4");
        assert_eq!(
            VersionChanges::default().describe(),
            "no item or header changes"
        );
    }

    /// Review finding #37: a reorder is a field change with no check
    /// change, and a started dependent counts by its stored `depends`.
    #[test]
    fn reorders_and_started_dependents() {
        let snap = Fx::new()
            .plan("PLAN-1", PlanStatus::Active, &[])
            .item("T-1", |i| i.checks = vec!["tests".into(), "lint".into()])
            .item("T-2", |i| i.state = State::InProgress)
            .in_plan("T-1", "PLAN-1", 1)
            .in_plan("T-2", "PLAN-1", 2)
            .dep("T-2", "T-1")
            .build();
        let run = |source: &str| {
            let (spec, problems) =
                validate::validate(&parse::parse(source), &snap, &test_registry(), &[]);
            assert_eq!(problems, []);
            diff(&spec, &record(), &snap, 1, 1).0
        };
        let head = "# P\n\n```yaml\nid: PLAN-1\n```\n\n";
        let reordered = format!(
            "{head}### T-1: Title of T-1\n\n```yaml\nid: T-1\nchecks: [lint, tests]\n```\n\n\
             ### T-2: Title of T-2\n\n```yaml\nid: T-2\ndepends: [T-1]\n```\n"
        );
        let d = run(&reordered);
        assert_eq!(d.items.len(), 1);
        assert_eq!(
            (d.items[0].fields.clone(), d.items[0].checks.clone()),
            (vec!["checks".to_string()], None)
        );

        // T-1 loses lint; started T-2 drops its dependency in the file, but
        // that is only a pending revision, so T-2 still reads T-1.
        let dropped = format!(
            "{head}### T-1: Title of T-1\n\n```yaml\nid: T-1\nchecks: [tests]\n```\n\n\
             ### T-2: Title of T-2\n\n```yaml\nid: T-2\n```\n"
        );
        let d = run(&dropped);
        let t1 = d.items.iter().find(|c| c.id.to_string() == "T-1").unwrap();
        assert_eq!(
            t1.checks,
            Some(CheckChange {
                added: vec![],
                removed: vec!["lint".into()],
                affects: vec![ItemId::parse("T-2").unwrap()],
            })
        );
    }
}
