//! Plans: import and re-import (dry run and `--apply`), activation, export,
//! and the `plan list` and `plan show` views.
//!
//! `parse` turns Markdown into a `ParsedPlan`, `validate` turns that into a
//! `PlanSpec` plus every problem, and this module builds the preflight and
//! writes the result in one transaction. A plan that already exists is
//! re-imported: `reimport` computes the diff and writes it.

pub mod export;
pub mod format;
pub mod keys;
pub mod parse;
pub mod reimport;
pub mod report;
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
use crate::store::snapshot::{load_snapshot, load_snapshot_in_tx, probe_git};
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
    /// Declared verify commands, as written (T-25).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub verify: Vec<String>,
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
    /// The file's `new-<n>` keys and the IDs their items get.
    pub new_ids: Vec<NewId>,
}

/// A `new-<n>` key and its ID: provisional on a dry run, allocated by apply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NewId {
    pub key: String,
    pub id: ItemId,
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

/// How the file's items relate to the stored plan they re-import. Both sets
/// are empty on a first import.
pub(crate) struct Roles {
    /// In the stored plan and started: they keep their stored `depends`,
    /// and the file's become part of a pending revision.
    pub started: BTreeSet<ItemId>,
    /// In the stored plan and open: the file's `depends` replace theirs.
    pub replaced: BTreeSet<ItemId>,
}

pub(crate) fn roles<'a>(
    plan: Option<&ItemId>,
    ids: impl IntoIterator<Item = &'a ItemId>,
    snapshot: &Snapshot,
) -> Roles {
    let mut roles = Roles {
        started: BTreeSet::new(),
        replaced: BTreeSet::new(),
    };
    let Some(plan) = plan.filter(|p| snapshot.plans.contains_key(*p)) else {
        return roles;
    };
    for id in ids {
        let in_plan = snapshot.plan_of.get(id).is_some_and(|s| &s.plan == plan);
        match snapshot.item(id).filter(|_| in_plan) {
            Some(item) if item.state == State::Open => roles.replaced.insert(id.clone()),
            Some(_) => roles.started.insert(id.clone()),
            None => false,
        };
    }
    roles
}

/// The `depends` graph the import leaves: the store's edges, except those
/// of open items the file replaces, plus the file's edges for every item
/// that isn't started. Validation's cycle check and the waves both use it.
pub(crate) fn import_graph(spec: &PlanSpec, snapshot: &Snapshot) -> Vec<(ItemId, ItemId)> {
    let roles = roles(
        spec.header.id.as_ref(),
        spec.items.iter().map(|i| &i.id),
        snapshot,
    );
    let mut depends: Vec<(ItemId, ItemId)> = snapshot
        .depends
        .iter()
        .filter(|(from, _)| !roles.replaced.contains(from))
        .cloned()
        .collect();
    for item in spec.items.iter().filter(|i| !roles.started.contains(&i.id)) {
        for dep in &item.depends {
            depends.push((item.id.clone(), dep.clone()));
        }
    }
    depends
}

/// The wave of every item in `spec`, computed over the graph the import
/// leaves (`import_graph`), so a plan item that depends on an item already
/// in the store sits after it, and a re-import's waves match its result.
pub fn spec_waves(spec: &PlanSpec, snapshot: &Snapshot) -> BTreeMap<ItemId, u32> {
    let depends = import_graph(spec, snapshot);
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
    /// The store version written; `None` on a dry run or an unchanged file.
    pub version: Option<u32>,
    /// The file is byte for byte the plan's latest version: nothing to write.
    pub unchanged: bool,
    /// For a plan that already exists: its latest version before this import.
    pub latest_version: Option<u32>,
    pub plan: PlanHeader,
    pub source: Source,
    pub preflight: Preflight,
    /// Every item, in file order.
    pub items: Vec<ItemSpec>,
    /// The same items grouped by wave.
    pub waves: Vec<Wave>,
    /// `new-<n>` keys and their IDs. On a dry run the IDs are the ones apply
    /// would allocate if nothing else is created first.
    pub new_ids: Vec<NewId>,
    /// A re-import's changes against the store; `None` on a first import
    /// and for an unchanged file.
    pub diff: Option<reimport::PlanDiff>,
    /// Set when the file's `base` is behind the latest version.
    pub stale_base: Option<reimport::StaleBase>,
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

/// The stored plan a re-import revises.
struct Existing {
    record: PlanRecord,
    latest: PlanVersion,
    /// The file's `base`, or the latest version when it has none.
    base: u32,
}

/// A validated file and what it is checked against.
struct Prepared {
    spec: PlanSpec,
    errors: Vec<Problem>,
    warnings: Vec<Problem>,
    existing: Option<Existing>,
    stale_base: Option<reimport::StaleBase>,
    /// The file matches the latest version byte for byte.
    unchanged: bool,
}

/// Parse and validate `text` against `snapshot`. For a plan that already
/// exists, also check `base` against the stored versions: a missing base is
/// a warning, an unknown one an error, a stale one a warning that names
/// what the versions in between changed.
///
/// A file whose sha256 matches the latest version is that version, which
/// was validated when it was imported: the result is the plan as stored,
/// with no problems, no base checks and no provisional IDs.
fn prepare(
    conn: &Connection,
    project: &Project,
    snapshot: &Snapshot,
    text: &str,
    source: &Source,
    registry: &Registry,
) -> Result<Prepared, Error> {
    let parsed = parse::parse(text);
    let defaults = crate::item::default_checks(conn, &snapshot.project)?;
    let (mut spec, mut errors) = validate::validate(&parsed, snapshot, registry, &defaults);
    // A plan already in the store keeps its own item_checks when the file has
    // no such key: the project default (T-11) is for new plans only, so a
    // re-import never changes items that were created earlier.
    if let Some(id) = &spec.header.id
        && snapshot.plans.contains_key(id)
        && let Some(plan) = plans::find_plan(conn, project.id, id)?
        && plan.item_checks != defaults
    {
        (spec, errors) = validate::validate(&parsed, snapshot, registry, &plan.item_checks);
    }
    let mut warnings = parsed.warnings.clone();
    let record = match &spec.header.id {
        Some(id) if snapshot.plans.contains_key(id) => plans::find_plan(conn, project.id, id)?,
        _ => None,
    };
    let mut existing = None;
    let mut stale_base = None;
    if let Some(record) = record {
        let latest = plans::latest_version(conn, project.id, &record.id)?.ok_or_else(|| {
            Error::StoreCorrupt {
                message: format!("{} has no version", record.id),
            }
        })?;
        let newest = latest.version;
        if latest.source_sha256 == source.sha256 {
            return Ok(Prepared {
                spec: PlanSpec {
                    header: stored_header(&record, Some(&latest)),
                    items: stored_items(snapshot, &record.id),
                    new_ids: Vec::new(),
                },
                errors: Vec::new(),
                warnings: Vec::new(),
                existing: Some(Existing {
                    record,
                    latest,
                    base: newest,
                }),
                stale_base: None,
                unchanged: true,
            });
        }
        let base = match spec.header.base {
            None => {
                warnings.push(Problem::new(
                    1,
                    "no_base",
                    format!(
                        "the file has no base, so it is treated as written against v{newest}; add base: {newest} to the plan's yaml block"
                    ),
                ));
                newest
            }
            Some(b) => match u32::try_from(b) {
                Ok(b) if b <= newest => b,
                _ => {
                    errors.push(Problem::new(
                        1,
                        "base_unknown",
                        format!("base is {b}, but {} has versions 1 to {newest}", record.id),
                    ));
                    newest
                }
            },
        };
        stale_base = reimport::stale_base(conn, project.id, &record.id, base, newest)?;
        if let Some(stale) = &stale_base {
            let between: Vec<String> = stale
                .versions
                .iter()
                .map(|v| format!("v{}: {}", v.version, v.changes.describe()))
                .collect();
            warnings.push(Problem::new(
                1,
                "stale_base",
                format!(
                    "base is v{base}, but the latest version is v{newest}. Check that this file doesn't undo what changed since. {}",
                    between.join(". ")
                ),
            ));
        }
        existing = Some(Existing {
            record,
            latest,
            base,
        });
    }
    errors.sort_by_key(|p| p.line);
    Ok(Prepared {
        spec,
        errors,
        warnings,
        existing,
        stale_base,
        unchanged: false,
    })
}

/// The report for a prepared file. `spec` may have real IDs by now (apply).
fn report(prepared: Prepared, source: Source, snapshot: &Snapshot) -> ImportReport {
    let Prepared {
        spec,
        errors,
        mut warnings,
        existing,
        stale_base,
        unchanged,
    } = prepared;
    let diff = match &existing {
        Some(e) if !unchanged => {
            let (diff, triage) =
                reimport::diff(&spec, &e.record, snapshot, e.latest.version, e.base);
            warnings.extend(triage);
            Some(diff)
        }
        _ => None,
    };
    warnings.sort_by_key(|p| p.line);
    let waves = spec_waves(&spec, snapshot);
    ImportReport {
        applied: false,
        version: None,
        unchanged,
        latest_version: existing.as_ref().map(|e| e.latest.version),
        plan: spec.header.clone(),
        source,
        preflight: preflight(&spec, &waves),
        items: spec.items.clone(),
        waves: group_by_wave(spec.items.iter().map(|i| &i.id), &waves),
        new_ids: spec.new_ids,
        diff,
        stale_base,
        errors,
        warnings,
    }
}

/// `plan import <file> [--apply]`. A dry run reads the store and writes
/// nothing. `--apply` validates again inside the write transaction (so a
/// concurrent change can't slip between check and write) and refuses a plan
/// with errors (`plan_invalid`), or operator items from a non-operator actor.
///
/// A plan that already exists is re-imported (see `reimport`). A file whose
/// sha256 matches the latest version reports `unchanged` and writes nothing,
/// even with `--apply`.
pub fn import(
    store: &mut Store,
    project: &Project,
    req: &ImportRequest<'_>,
    registry: &Registry,
) -> Result<ImportReport, Error> {
    let (text, source) = read_source(req.path)?;
    if !req.apply {
        let conn = store.conn();
        let snapshot = load_snapshot(conn, project)?;
        let prepared = prepare(conn, project, &snapshot, &text, &source, registry)?;
        return Ok(report(prepared, source, &snapshot));
    }
    // Git is asked before the write lock is taken, so apply and the dry run
    // see the same facts.
    let git = probe_git(store.conn(), project)?;
    store.write(|tx| {
        let snapshot = load_snapshot_in_tx(tx, project, &git)?;
        let mut prepared = prepare(tx, project, &snapshot, &text, &source, registry)?;
        if prepared.unchanged {
            return Ok(report(prepared, source, &snapshot));
        }
        if !prepared.errors.is_empty() {
            return Err(Error::PlanInvalid {
                errors: prepared.errors,
            });
        }
        let operator_items: Vec<String> = prepared
            .spec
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
        reimport::allocate_new_ids(tx, project.id, &mut prepared.spec, &snapshot)?;
        let record = prepared.existing.as_ref().map(|e| e.record.clone());
        let spec = prepared.spec.clone();
        let mut report = report(prepared, source, &snapshot);
        let version = match (record, &report.diff) {
            (Some(record), Some(diff)) => {
                reimport::write_revision(
                    tx,
                    project.id,
                    &record,
                    &spec,
                    diff,
                    &snapshot,
                    &report.source,
                    &text,
                    req,
                )?;
                diff.version
            }
            (Some(_), None) => {
                // `report` computes a diff for every changed re-import.
                return Err(Error::StoreCorrupt {
                    message: "a re-import without a diff".to_string(),
                });
            }
            (None, _) => write_plan(tx, project.id, &spec, &report.source, &text, req)?,
        };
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
        new.verify = item.verify.clone();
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

/// The plan's members in plan order, orphaned ones included when asked.
fn members<'a>(snapshot: &'a Snapshot, plan: &ItemId, orphaned: bool) -> Vec<&'a Item> {
    let mut members: Vec<(&ItemId, i64)> = snapshot
        .plan_of
        .iter()
        .filter(|(_, slot)| &slot.plan == plan && (orphaned || slot.orphaned.is_none()))
        .map(|(id, slot)| (id, slot.ord))
        .collect();
    members.sort_by_key(|(id, ord)| (*ord, (*id).clone()));
    members
        .into_iter()
        .filter_map(|(id, _)| snapshot.item(id))
        .collect()
}

/// The plan's items in plan order, as specs, read back from the snapshot.
/// Orphaned items are left out: they are no longer in the plan's latest
/// version.
fn stored_items(snapshot: &Snapshot, plan: &ItemId) -> Vec<ItemSpec> {
    members(snapshot, plan, false)
        .into_iter()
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
        verify: item.verify.clone(),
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
    let git = probe_git(store.conn(), project)?;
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
        let snapshot = load_snapshot_in_tx(tx, project, &git)?;
        let spec = PlanSpec {
            header: stored_header(&record, version.as_ref()),
            items: stored_items(&snapshot, id),
            new_ids: Vec::new(),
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

// ------------------------------------------------------------------ approve

#[derive(Debug, Clone, Serialize)]
pub struct Approved {
    pub id: ItemId,
    /// The plan's progress right after approving: `complete` when the
    /// `operator` check was the last thing it waited for.
    pub progress: PlanProgress,
    pub checks: Vec<crate::derive::checks::CheckOutcome>,
}

/// `approve <plan>`: record that the operator has read the finished plan.
/// Only the operator may. Refused while any item is open, in progress or
/// not yet accepted (cancelled items don't count), listing them. The
/// `approved` event is what the `operator` check reads: it holds only until
/// an item in the plan changes again.
pub fn approve(
    store: &mut Store,
    project: &Project,
    id: &ItemId,
    actor: &str,
    registry: &Registry,
    now: Timestamp,
) -> Result<Approved, Error> {
    if actor != OPERATOR {
        return Err(Error::OperatorOnly {
            action: format!("approve {id}"),
            actor: actor.to_string(),
        });
    }
    // Taken before the write lock: a done, merged item must read as accepted.
    let git = probe_git(store.conn(), project)?;
    store.write(|tx| {
        let record = plans::find_plan(tx, project.id, id)?
            .ok_or_else(|| Error::PlanNotFound { id: id.to_string() })?;
        let verb = "approve";
        if plan_transition(verb, record.status).is_none() {
            return Err(Error::InvalidTransition {
                id: id.to_string(),
                verb,
                state: record.status.as_str(),
                allowed: plan_verbs_from(record.status),
            });
        }
        let snapshot = load_snapshot_in_tx(tx, project, &git)?;
        let eval = evaluate(&snapshot, registry, now);
        let unfinished: Vec<String> = snapshot
            .plan_of
            .iter()
            .filter(|(_, slot)| slot.plan == *id)
            .filter_map(|(item_id, _)| {
                let item = snapshot.item(item_id)?;
                let accepted = eval.item(item_id).is_some_and(|v| v.accepted);
                (!accepted && item.state != State::Cancelled)
                    .then(|| format!("{item_id} ({})", item.state.as_str()))
            })
            .collect();
        if !unfinished.is_empty() {
            return Err(Error::PlanNotFinished {
                id: id.to_string(),
                items: unfinished,
            });
        }

        let now_str = time::format(now);
        events::insert(
            tx,
            project.id,
            Some(&id.to_string()),
            crate::derive::checks::APPROVED_EVENT,
            actor,
            &json!({}),
            &now_str,
        )?;
        let snapshot = load_snapshot_in_tx(tx, project, &git)?;
        let eval = evaluate(&snapshot, registry, now);
        let view = eval.plans.get(id).ok_or_else(|| Error::StoreCorrupt {
            message: format!("{id} vanished from snapshot"),
        })?;
        Ok(Approved {
            id: id.clone(),
            progress: view.progress,
            checks: view.checks.clone(),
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
    /// The version that dropped the item from the plan (re-import).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orphaned: Option<u32>,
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
    let rows: Vec<PlanItemRow> = members(&snapshot, id, true)
        .into_iter()
        .filter_map(|item| {
            let (column, label) = placement_names(eval.item(&item.id)?.placement);
            Some(PlanItemRow {
                id: item.id.clone(),
                kind: item.kind,
                title: item.title.clone(),
                summary: item.summary.clone(),
                state: item.state,
                triage: item.triage,
                wave: all_waves.get(&item.id).copied().unwrap_or(0),
                column,
                label,
                orphaned: snapshot.plan_of.get(&item.id).and_then(|s| s.orphaned),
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
            from_of: BTreeMap::new(),
            plans: BTreeMap::new(),
            events: Vec::new(),
            git: Default::default(),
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
