//! Plans: create-only import (dry run and `--apply`), activation, and the
//! `plan list` and `plan show` views.
//!
//! `parse` turns Markdown into a `ParsedPlan`, `validate` turns that into a
//! `PlanSpec` plus every problem, and this module builds the preflight and
//! writes the result in one transaction.

pub mod keys;
pub mod parse;
pub mod validate;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use jiff::Timestamp;
use rusqlite::Connection;
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::derive::checks::Registry;
use crate::derive::columns::Placement;
use crate::derive::graph;
use crate::derive::plans::PlanProgress;
use crate::derive::{Snapshot, evaluate};
use crate::error::Error;
use crate::model::edges::EdgeType;
use crate::model::{
    Item, ItemId, ItemKind, ModelClass, Named, NewItem, OPERATOR, PlanRecord, PlanStatus,
    PlanVersion, Project, Risk, State, Triage, plan_transition, plan_verbs_from, time,
};
use crate::store::snapshot::{load_snapshot, load_snapshot_in_tx};
use crate::store::{Store, edges, events, items, plans};

/// One validation error or warning, with the line it is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub line: usize,
    /// A stable code, such as `unknown_key` or `check_plan_only`.
    pub code: &'static str,
    pub message: String,
}

impl Problem {
    pub fn new(line: usize, code: &'static str, message: impl Into<String>) -> Problem {
        Problem {
            line,
            code,
            message: message.into(),
        }
    }
}

/// The plan's own fields, from its metadata and header sections.
#[derive(Debug, Clone, Serialize)]
pub struct PlanHeader {
    /// `None` if the file's id is missing or invalid (an error).
    pub id: Option<ItemId>,
    pub title: String,
    pub track: Option<String>,
    pub checks: Vec<String>,
    pub item_checks: Vec<String>,
    pub merge_target: Option<String>,
    pub base: Option<i64>,
    pub goal: String,
    pub constraints: String,
    pub non_goals: String,
    pub success_criteria: String,
}

/// One item as the plan defines it, with defaults resolved.
#[derive(Debug, Clone, Serialize)]
pub struct ItemSpec {
    pub id: ItemId,
    pub kind: ItemKind,
    pub title: String,
    pub summary: Option<String>,
    /// Left out of JSON: the dry run shows the shape of the plan, and the
    /// text is in the file.
    #[serde(skip)]
    pub spec: String,
    #[serde(skip)]
    pub criteria: String,
    pub triage: Triage,
    pub checks: Vec<String>,
    pub depends: Vec<ItemId>,
    pub risk: Option<Risk>,
    pub risk_reason: Option<String>,
    pub track: Option<String>,
    pub model: Option<ModelClass>,
    /// The heading's line in the file; `None` for a plan read back from the store.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct PlanSpec {
    pub header: PlanHeader,
    pub items: Vec<ItemSpec>,
}

// ----------------------------------------------------------------- preflight

/// What the operator should see before a plan is imported or activated.
#[derive(Debug, Clone, Serialize)]
pub struct Preflight {
    pub plan_checks: Vec<String>,
    pub item_checks: Vec<String>,
    pub success_criteria: String,
    /// Items whose checks differ from the plan's `item_checks`.
    pub custom_checks: Vec<CustomChecks>,
    pub operator_items: Vec<OperatorGate>,
    pub high_risk: Vec<HighRisk>,
    pub base: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CustomChecks {
    pub id: ItemId,
    pub checks: Vec<String>,
}

/// An operator item, and every item in the plan that waits on it, directly
/// or through other items.
#[derive(Debug, Clone, Serialize)]
pub struct OperatorGate {
    pub id: ItemId,
    pub title: String,
    /// The wave the gate sits in.
    pub wave: u32,
    pub waiting: Vec<ItemId>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HighRisk {
    pub id: ItemId,
    pub wave: u32,
    pub reason: String,
}

/// One wave of a plan: the items that can start together once every
/// earlier wave is done, sorted by ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Wave {
    pub wave: u32,
    pub items: Vec<ItemId>,
}

/// The wave of every item in `spec`, computed over the store's `depends`
/// edges plus the plan's own, so a plan item that depends on an item
/// already in the store sits after it.
pub fn spec_waves(spec: &PlanSpec, snapshot: &Snapshot) -> BTreeMap<ItemId, u32> {
    let mut depends = snapshot.depends.clone();
    for item in &spec.items {
        for dep in &item.depends {
            depends.push((item.id.clone(), dep.clone()));
        }
    }
    let nodes = snapshot
        .items
        .keys()
        .chain(spec.items.iter().map(|i| &i.id));
    graph::waves_of(nodes, &depends)
}

/// Group `ids` by their wave in `waves`, each wave sorted by ID.
pub fn group_by_wave<'a>(
    ids: impl IntoIterator<Item = &'a ItemId>,
    waves: &BTreeMap<ItemId, u32>,
) -> Vec<Wave> {
    let mut grouped: BTreeMap<u32, Vec<ItemId>> = BTreeMap::new();
    for id in ids {
        let wave = waves.get(id).copied().unwrap_or(0);
        grouped.entry(wave).or_default().push(id.clone());
    }
    grouped
        .into_iter()
        .map(|(wave, mut items)| {
            items.sort();
            Wave { wave, items }
        })
        .collect()
}

/// Every item that depends on `gate`, directly or transitively, sorted.
fn waiting_on(items: &[ItemSpec], gate: &ItemId) -> Vec<ItemId> {
    let mut found: BTreeSet<ItemId> = BTreeSet::new();
    let mut frontier = vec![gate.clone()];
    while let Some(upstream) = frontier.pop() {
        for item in items {
            if item.depends.contains(&upstream) && found.insert(item.id.clone()) {
                frontier.push(item.id.clone());
            }
        }
    }
    found.into_iter().collect()
}

/// The preflight for `spec`. `waves` holds each item's wave (`spec_waves`).
pub fn preflight(spec: &PlanSpec, waves: &BTreeMap<ItemId, u32>) -> Preflight {
    let header = &spec.header;
    let wave = |id: &ItemId| waves.get(id).copied().unwrap_or(0);
    Preflight {
        plan_checks: header.checks.clone(),
        item_checks: header.item_checks.clone(),
        success_criteria: header.success_criteria.clone(),
        custom_checks: spec
            .items
            .iter()
            .filter(|i| i.checks != header.item_checks)
            .map(|i| CustomChecks {
                id: i.id.clone(),
                checks: i.checks.clone(),
            })
            .collect(),
        operator_items: spec
            .items
            .iter()
            .filter(|i| i.kind == ItemKind::Operator)
            .map(|i| OperatorGate {
                id: i.id.clone(),
                title: i.title.clone(),
                wave: wave(&i.id),
                waiting: waiting_on(&spec.items, &i.id),
            })
            .collect(),
        high_risk: spec
            .items
            .iter()
            .filter(|i| i.risk == Some(Risk::High))
            .map(|i| HighRisk {
                id: i.id.clone(),
                wave: wave(&i.id),
                reason: i.risk_reason.clone().unwrap_or_default(),
            })
            .collect(),
        base: header.base,
    }
}

// -------------------------------------------------------------------- import

#[derive(Debug, Clone, Serialize)]
pub struct Source {
    pub path: String,
    pub sha256: String,
}

/// The dry run, or what `--apply` wrote. Text and JSON both come from this.
#[derive(Debug, Clone, Serialize)]
pub struct ImportReport {
    pub applied: bool,
    /// The store version written; `None` on a dry run.
    pub version: Option<u32>,
    pub plan: PlanHeader,
    pub source: Source,
    pub preflight: Preflight,
    /// Every item, in file order.
    pub items: Vec<ItemSpec>,
    /// The same items grouped by wave.
    pub waves: Vec<Wave>,
    pub errors: Vec<Problem>,
    pub warnings: Vec<Problem>,
}

pub struct ImportRequest<'a> {
    pub path: &'a Path,
    pub apply: bool,
    pub actor: &'a str,
    pub now: Timestamp,
}

/// Lowercase hex sha256 of `text`: plan sources and prompt snapshots.
pub(crate) fn sha256_hex(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn read_source(path: &Path) -> Result<(String, Source), Error> {
    let bad = |reason: String| Error::BadPath {
        path: path.to_path_buf(),
        reason,
    };
    let canonical = path
        .canonicalize()
        .map_err(|e| bad(format!("cannot read the plan file: {e}")))?;
    let text = std::fs::read_to_string(&canonical)
        .map_err(|e| bad(format!("cannot read the plan file: {e}")))?;
    let source = Source {
        path: canonical.to_string_lossy().into_owned(),
        sha256: sha256_hex(&text),
    };
    Ok((text, source))
}

/// Parse and validate `text` against `snapshot`. Fails only when the plan
/// already exists (create-only); validation problems go in the report.
fn build_report(
    text: &str,
    source: Source,
    snapshot: &Snapshot,
    registry: &Registry,
) -> Result<(PlanSpec, ImportReport), Error> {
    let parsed = parse::parse(text);
    let defaults = crate::item::default_checks(&snapshot.project);
    let (spec, errors) = validate::validate(&parsed, snapshot, registry, &defaults);
    if let Some(id) = &spec.header.id {
        if snapshot.plans.contains_key(id) {
            return Err(Error::ReimportUnsupported { id: id.to_string() });
        }
    }
    let waves = spec_waves(&spec, snapshot);
    let report = ImportReport {
        applied: false,
        version: None,
        plan: spec.header.clone(),
        source,
        preflight: preflight(&spec, &waves),
        items: spec.items.clone(),
        waves: group_by_wave(spec.items.iter().map(|i| &i.id), &waves),
        errors,
        warnings: parsed.warnings.clone(),
    };
    Ok((spec, report))
}

/// `plan import <file> [--apply]`. A dry run reads the store and writes
/// nothing. `--apply` validates again inside the write transaction (so a
/// concurrent change can't slip between check and write) and refuses a plan
/// with errors (`plan_invalid`), or operator items from a non-operator actor.
pub fn import(
    store: &mut Store,
    project: &Project,
    req: &ImportRequest<'_>,
    registry: &Registry,
) -> Result<ImportReport, Error> {
    let (text, source) = read_source(req.path)?;
    if !req.apply {
        let snapshot = load_snapshot(store.conn(), project)?;
        return Ok(build_report(&text, source, &snapshot, registry)?.1);
    }
    store.write(|tx| {
        let snapshot = load_snapshot_in_tx(tx, project)?;
        let (spec, mut report) = build_report(&text, source, &snapshot, registry)?;
        if !report.errors.is_empty() {
            return Err(Error::PlanInvalid {
                errors: report.errors,
            });
        }
        let operator_items: Vec<String> = spec
            .items
            .iter()
            .filter(|i| i.kind == ItemKind::Operator)
            .map(|i| i.id.to_string())
            .collect();
        if !operator_items.is_empty() && req.actor != OPERATOR {
            return Err(Error::OperatorOnly {
                action: format!("import operator items ({})", operator_items.join(", ")),
                actor: req.actor.to_string(),
            });
        }
        let version = write_plan(tx, project.id, &spec, &report.source, &text, req)?;
        report.applied = true;
        report.version = Some(version);
        Ok(report)
    })
}

/// Write a validated plan: the plan row, version 1, the items, their plan
/// and `depends` edges, and an event for each. Returns the version.
fn write_plan(
    tx: &Connection,
    project_id: i64,
    spec: &PlanSpec,
    source: &Source,
    text: &str,
    req: &ImportRequest<'_>,
) -> Result<u32, Error> {
    let header = &spec.header;
    let plan_id = header.id.clone().ok_or_else(|| Error::StoreCorrupt {
        // validate reports a missing id as an error, and apply refuses errors.
        message: "a valid plan has an id".to_string(),
    })?;
    let now = time::format(req.now);
    let version = 1;
    let actor = req.actor;

    plans::insert_plan(
        tx,
        project_id,
        &PlanRecord {
            id: plan_id.clone(),
            title: header.title.clone(),
            status: PlanStatus::Draft,
            checks: header.checks.clone(),
            item_checks: header.item_checks.clone(),
            merge_target: header.merge_target.clone(),
            goal: header.goal.clone(),
            constraints: header.constraints.clone(),
            non_goals: header.non_goals.clone(),
            success_criteria: header.success_criteria.clone(),
            track: header.track.clone(),
            created_at: now.clone(),
            updated_at: now.clone(),
        },
    )?;
    items::bump_counter_past(tx, project_id, &plan_id)?;
    plans::insert_version(
        tx,
        project_id,
        &plan_id,
        &PlanVersion {
            version,
            base_version: header.base,
            source_path: Some(source.path.clone()),
            source_sha256: source.sha256.clone(),
            imported_at: now.clone(),
        },
        text,
    )?;
    let plan_subject = plan_id.to_string();
    events::insert(
        tx,
        project_id,
        Some(&plan_subject),
        "imported",
        actor,
        &json!({
            "version": version,
            "base": header.base,
            "source_path": source.path,
            "sha256": source.sha256,
            "items": spec.items.len(),
        }),
        &now,
    )?;

    // Every item first, so the edges between them can be validated.
    for item in &spec.items {
        let mut new = NewItem::new(item.kind, &item.title);
        new.summary = item.summary.clone();
        new.spec = item.spec.clone();
        new.criteria = item.criteria.clone();
        new.triage = item.triage;
        new.checks = item.checks.clone();
        new.track = item.track.clone();
        new.model_class = item.model;
        new.risk = item.risk;
        new.risk_reason = item.risk_reason.clone();
        new.source_plan_version = Some(i64::from(version));
        items::insert_item(tx, project_id, &item.id, &new, &now)?;
        events::insert(
            tx,
            project_id,
            Some(&item.id.to_string()),
            "created",
            actor,
            &json!({ "kind": item.kind, "title": item.title, "plan": plan_id }),
            &now,
        )?;
    }

    for (ord, item) in (1..).zip(&spec.items) {
        let attrs = json!({ "ord": ord });
        add_edge(
            tx,
            project_id,
            &item.id,
            &plan_id,
            EdgeType::Plan,
            &attrs,
            actor,
            &now,
        )?;
        for dep in &item.depends {
            add_edge(
                tx,
                project_id,
                &item.id,
                dep,
                EdgeType::Depends,
                &json!({}),
                actor,
                &now,
            )?;
        }
    }
    Ok(version)
}

/// Add one edge through the store's validator, and its event.
#[allow(clippy::too_many_arguments)]
fn add_edge(
    tx: &Connection,
    project_id: i64,
    from: &ItemId,
    to: &ItemId,
    ty: EdgeType,
    attrs: &serde_json::Value,
    actor: &str,
    now: &str,
) -> Result<(), Error> {
    if edges::add_edge(tx, project_id, from, to, ty, attrs, now)? {
        events::insert(
            tx,
            project_id,
            Some(&from.to_string()),
            "edge_added",
            actor,
            &json!({ "type": ty.as_str(), "to": to, "attrs": attrs }),
            now,
        )?;
    }
    Ok(())
}

// ------------------------------------------------------------------ activate

/// The plan's items in plan order, as specs, read back from the snapshot.
fn stored_items(snapshot: &Snapshot, plan: &ItemId) -> Vec<ItemSpec> {
    let mut members: Vec<(&ItemId, i64)> = snapshot
        .plan_of
        .iter()
        .filter(|(_, slot)| &slot.plan == plan)
        .map(|(id, slot)| (id, slot.ord))
        .collect();
    members.sort_by_key(|(id, ord)| (*ord, (*id).clone()));
    members
        .into_iter()
        .filter_map(|(id, _)| snapshot.item(id))
        .map(|item| stored_spec(snapshot, item))
        .collect()
}

fn stored_spec(snapshot: &Snapshot, item: &Item) -> ItemSpec {
    ItemSpec {
        id: item.id.clone(),
        kind: item.kind,
        title: item.title.clone(),
        summary: item.summary.clone(),
        spec: item.spec.clone(),
        criteria: item.criteria.clone(),
        triage: item.triage,
        checks: item.checks.clone(),
        depends: snapshot.upstreams(&item.id).into_iter().cloned().collect(),
        risk: item.risk,
        risk_reason: item.risk_reason.clone(),
        track: item.track.clone(),
        model: item.model_class,
        line: None,
    }
}

fn stored_header(record: &PlanRecord, version: Option<&PlanVersion>) -> PlanHeader {
    PlanHeader {
        id: Some(record.id.clone()),
        title: record.title.clone(),
        track: record.track.clone(),
        checks: record.checks.clone(),
        item_checks: record.item_checks.clone(),
        merge_target: record.merge_target.clone(),
        base: version.and_then(|v| v.base_version),
        goal: record.goal.clone(),
        constraints: record.constraints.clone(),
        non_goals: record.non_goals.clone(),
        success_criteria: record.success_criteria.clone(),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Activated {
    pub id: ItemId,
    pub status: PlanStatus,
    pub preflight: Preflight,
}

/// `plan activate <id>`: the same preflight as the dry run, then `draft` to
/// `active`. No confirmation. An active plan can't be activated again.
pub fn activate(
    store: &mut Store,
    project: &Project,
    id: &ItemId,
    actor: &str,
    now: Timestamp,
) -> Result<Activated, Error> {
    store.write(|tx| {
        let record = plans::find_plan(tx, project.id, id)?
            .ok_or_else(|| Error::PlanNotFound { id: id.to_string() })?;
        let verb = "activate";
        let refused = |state: PlanStatus| Error::InvalidTransition {
            id: id.to_string(),
            verb,
            state: state.as_str(),
            allowed: plan_verbs_from(state),
        };
        let to = plan_transition(verb, record.status).ok_or_else(|| refused(record.status))?;
        let version = plans::latest_version(tx, project.id, id)?;
        let snapshot = load_snapshot_in_tx(tx, project)?;
        let spec = PlanSpec {
            header: stored_header(&record, version.as_ref()),
            items: stored_items(&snapshot, id),
        };
        let now = time::format(now);
        // Compare-and-set on the status just read. Inside `BEGIN IMMEDIATE`
        // nothing else can change it in between, but if the row didn't match,
        // write nothing rather than an `activated` event for a plan that
        // isn't active.
        if !plans::set_status(tx, project.id, id, record.status, to, &now)? {
            return Err(refused(record.status));
        }
        events::insert(
            tx,
            project.id,
            Some(&id.to_string()),
            "activated",
            actor,
            &json!({}),
            &now,
        )?;
        let waves = spec_waves(&spec, &snapshot);
        Ok(Activated {
            id: id.clone(),
            status: to,
            preflight: preflight(&spec, &waves),
        })
    })
}

// --------------------------------------------------------------- list, show

/// A plan with its derived progress.
#[derive(Debug, Clone, Serialize)]
pub struct PlanSummary {
    pub id: ItemId,
    pub title: String,
    pub status: PlanStatus,
    pub progress: PlanProgress,
    pub version: Option<u32>,
    pub items: usize,
    pub accepted: usize,
    pub cancelled: usize,
}

/// One item in `plan show`: its line and computed column.
#[derive(Debug, Clone, Serialize)]
pub struct PlanItemRow {
    pub id: ItemId,
    pub kind: ItemKind,
    pub title: String,
    pub summary: Option<String>,
    pub state: State,
    pub triage: Triage,
    pub wave: u32,
    /// The column's JSON name, or `backlog` or `cancelled`.
    pub column: &'static str,
    /// The display label for the same thing.
    #[serde(skip)]
    pub label: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanDetail {
    pub plan: PlanRecord,
    pub progress: PlanProgress,
    pub latest_version: Option<PlanVersion>,
    /// How many items the plan has, and how many are accepted or cancelled.
    pub items: usize,
    pub accepted: usize,
    pub cancelled: usize,
    /// Every item, in plan order.
    pub rows: Vec<PlanItemRow>,
    /// The same items grouped by wave.
    pub waves: Vec<Wave>,
}

fn placement_names(placement: Placement) -> (&'static str, &'static str) {
    match placement {
        Placement::Column(c) => (c.as_str(), c.label()),
        Placement::Backlog => ("backlog", "Backlog"),
        Placement::Hidden => ("cancelled", "Cancelled"),
    }
}

fn summarize(
    conn: &Connection,
    project: &Project,
    record: &PlanRecord,
    eval: &crate::derive::Evaluation,
) -> Result<PlanSummary, Error> {
    let view = eval.plans.get(&record.id);
    Ok(PlanSummary {
        id: record.id.clone(),
        title: record.title.clone(),
        status: record.status,
        progress: view.map_or(PlanProgress::Draft, |v| v.progress),
        version: plans::latest_version(conn, project.id, &record.id)?.map(|v| v.version),
        items: view.map_or(0, |v| v.items),
        accepted: view.map_or(0, |v| v.accepted),
        cancelled: view.map_or(0, |v| v.cancelled),
    })
}

pub fn list(
    store: &Store,
    project: &Project,
    registry: &Registry,
    now: Timestamp,
) -> Result<Vec<PlanSummary>, Error> {
    let conn = store.conn();
    let snapshot = load_snapshot(conn, project)?;
    let eval = evaluate(&snapshot, registry, now);
    plans::all_plans(conn, project.id)?
        .iter()
        .map(|record| summarize(conn, project, record, &eval))
        .collect()
}

pub fn show(
    store: &Store,
    project: &Project,
    id: &ItemId,
    registry: &Registry,
    now: Timestamp,
) -> Result<PlanDetail, Error> {
    let conn = store.conn();
    let record = plans::find_plan(conn, project.id, id)?
        .ok_or_else(|| Error::PlanNotFound { id: id.to_string() })?;
    let snapshot = load_snapshot(conn, project)?;
    let eval = evaluate(&snapshot, registry, now);
    let all_waves = graph::waves(&snapshot);
    let rows: Vec<PlanItemRow> = stored_items(&snapshot, id)
        .into_iter()
        .filter_map(|spec| {
            let item = snapshot.item(&spec.id)?;
            let (column, label) = placement_names(eval.item(&spec.id)?.placement);
            Some(PlanItemRow {
                id: spec.id,
                kind: item.kind,
                title: item.title.clone(),
                summary: item.summary.clone(),
                state: item.state,
                triage: item.triage,
                wave: all_waves.get(&item.id).copied().unwrap_or(0),
                column,
                label,
            })
        })
        .collect();
    let summary = summarize(conn, project, &record, &eval)?;
    let waves = group_by_wave(rows.iter().map(|r| &r.id), &all_waves);
    Ok(PlanDetail {
        waves,
        progress: summary.progress,
        latest_version: plans::latest_version(conn, project.id, id)?,
        items: summary.items,
        accepted: summary.accepted,
        cancelled: summary.cancelled,
        plan: record,
        rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::derive::Snapshot;
    use std::collections::BTreeMap;

    fn empty_snapshot() -> Snapshot {
        Snapshot {
            project: Project {
                id: 1,
                name: "p".into(),
                created_at: "t".into(),
            },
            items: BTreeMap::new(),
            depends: Vec::new(),
            plan_of: BTreeMap::new(),
            plans: BTreeMap::new(),
            events: Vec::new(),
        }
    }

    fn spec_of(source: &str) -> PlanSpec {
        let snapshot = empty_snapshot();
        let (spec, problems) =
            validate::validate(&parse::parse(source), &snapshot, &Registry::builtin(), &[]);
        assert_eq!(problems, []);
        spec
    }

    const GATED: &str = "# P\n\n```yaml\nid: PLAN-1\n```\n\n\
        ### T-1: Before\n\n```yaml\nid: T-1\n```\n\n\
        ### OP-1: Gate\n\n```yaml\nid: OP-1\ndepends: [T-1]\n```\n\n\
        ### T-2: After\n\n```yaml\nid: T-2\ndepends: [OP-1]\n```\n\n\
        ### T-3: Later still\n\n```yaml\nid: T-3\ndepends: [T-2]\nrisk: high\nrisk_reason: \"migrates data\"\n```\n\n\
        ### T-4: Unrelated\n\n```yaml\nid: T-4\nchecks: []\n```\n";

    #[test]
    fn operator_item_lists_waiting_items() {
        let spec = spec_of(GATED);
        let waves = spec_waves(&spec, &empty_snapshot());
        let pre = preflight(&spec, &waves);
        assert_eq!(pre.operator_items.len(), 1);
        let gate = &pre.operator_items[0];
        assert_eq!(
            (gate.id.to_string(), gate.title.as_str()),
            ("OP-1".to_string(), "Gate")
        );
        let waiting: Vec<String> = gate.waiting.iter().map(ToString::to_string).collect();
        assert_eq!(waiting, ["T-2", "T-3"], "transitive, and not T-1 or T-4");
        assert_eq!(gate.wave, 1);
        assert_eq!(pre.high_risk[0].wave, 3);
        let grouped = group_by_wave(spec.items.iter().map(|i| &i.id), &waves);
        let shape: Vec<(u32, Vec<String>)> = grouped
            .iter()
            .map(|w| (w.wave, w.items.iter().map(ToString::to_string).collect()))
            .collect();
        assert_eq!(
            shape,
            [
                (0, vec!["T-1".to_string(), "T-4".to_string()]),
                (1, vec!["OP-1".to_string()]),
                (2, vec!["T-2".to_string()]),
                (3, vec!["T-3".to_string()]),
            ]
        );
        let risky: Vec<(String, &str)> = pre
            .high_risk
            .iter()
            .map(|h| (h.id.to_string(), h.reason.as_str()))
            .collect();
        assert_eq!(risky, [("T-3".to_string(), "migrates data")]);
        // `checks: []` equals the default `[]`, so nothing differs.
        assert!(pre.custom_checks.is_empty());
    }

    #[test]
    fn sha256_is_lower_hex() {
        assert_eq!(
            sha256_hex("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
