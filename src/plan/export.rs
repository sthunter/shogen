//! `plan export <plan>`: the current plan as plan Markdown, rendered from
//! the store's tables (not from a stored source text), so allocated
//! `new-<n>` IDs and `base` are always current. The output re-imports
//! cleanly: it is how the operator edits a plan once the original file is
//! gone.
//!
//! Text values in yaml blocks are written as JSON strings, which YAML reads
//! as double-quoted scalars, so quotes, colons and `#` survive the trip.

use serde::Serialize;

use super::{ItemSpec, stored_items};
use crate::derive::checks::VERIFY_CHECK;
use crate::derive::revisions::{PendingRevision, pending_revision};
use crate::error::Error;
use crate::model::{ItemId, Named, PlanRecord, Project, Triage};
use crate::store::snapshot::load_snapshot;
use crate::store::{Store, plans};

#[derive(Debug, Clone, Serialize)]
pub struct PlanExport {
    pub plan: ItemId,
    /// The latest version, written as the file's `base`.
    pub version: u32,
    pub markdown: String,
}

pub fn export(store: &Store, project: &Project, id: &ItemId) -> Result<PlanExport, Error> {
    let conn = store.conn();
    let record = plans::find_plan(conn, project.id, id)?
        .ok_or_else(|| Error::PlanNotFound { id: id.to_string() })?;
    let version = plans::latest_version(conn, project.id, id)?
        .ok_or_else(|| Error::StoreCorrupt {
            message: format!("{id} has no version"),
        })?
        .version;
    let snapshot = load_snapshot(conn, project)?;
    let items = stored_items(&snapshot, id);
    let pending: Vec<(ItemId, PendingRevision)> = items
        .iter()
        .filter_map(|spec| {
            let item = snapshot.item(&spec.id)?;
            Some((spec.id.clone(), pending_revision(&snapshot, item)?))
        })
        .collect();
    Ok(PlanExport {
        plan: id.clone(),
        version,
        markdown: render(&record, version, &items, &pending),
    })
}

/// A text value as a YAML double-quoted scalar.
fn quoted(text: &str) -> String {
    serde_json::Value::String(text.to_string()).to_string()
}

/// A flow list: `[T-1, OP-2]` for IDs, quoted for check names.
fn id_list(ids: &[ItemId]) -> String {
    let ids: Vec<String> = ids.iter().map(ToString::to_string).collect();
    format!("[{}]", ids.join(", "))
}

fn name_list(names: &[String]) -> String {
    let names: Vec<String> = names.iter().map(|n| quoted(n)).collect();
    format!("[{}]", names.join(", "))
}

fn yaml_block(lines: &[String]) -> String {
    format!("```yaml\n{}\n```", lines.join("\n"))
}

/// The plan as Markdown: title, metadata, header sections, then every item
/// in plan order. Orphaned items are not in `items`. Items with a pending
/// revision are rendered as stored, and listed in the intro (text between
/// the metadata and the first section, which import ignores).
pub fn render(
    record: &PlanRecord,
    version: u32,
    items: &[ItemSpec],
    pending: &[(ItemId, PendingRevision)],
) -> String {
    let mut meta = vec![format!("id: {}", record.id)];
    if let Some(track) = &record.track {
        meta.push(format!("track: {}", quoted(track)));
    }
    // Always written, so a default (`operator`, T-9) can't change what
    // re-import resolves for the plan or for items without their own checks.
    meta.push(format!("checks: {}", name_list(&record.checks)));
    meta.push(format!("item_checks: {}", name_list(&record.item_checks)));
    if let Some(target) = &record.merge_target {
        meta.push(format!("merge_target: {}", quoted(target)));
    }
    meta.push(format!("base: {version}"));

    let mut out = vec![format!("# {}", record.title), yaml_block(&meta)];
    if !pending.is_empty() {
        let mut note = vec![
            "Pending revisions, not in this export (it shows these items as stored; re-importing them unchanged withdraws the revision):".to_string(),
        ];
        for (id, rev) in pending {
            note.push(format!(
                "- {id}: v{} changes {}",
                rev.version,
                rev.fields.join(", ")
            ));
        }
        out.push(note.join("\n"));
    }
    for (heading, text) in [
        ("Goal", &record.goal),
        ("Constraints", &record.constraints),
        ("Non-goals", &record.non_goals),
        ("Success criteria", &record.success_criteria),
    ] {
        if !text.is_empty() {
            out.push(format!("## {heading}"));
            out.push(text.clone());
        }
    }
    out.push("## Items".to_string());
    for item in items {
        render_item(item, &record.item_checks, &mut out);
    }
    let mut text = out.join("\n\n");
    text.push('\n');
    text
}

fn render_item(item: &ItemSpec, plan_item_checks: &[String], out: &mut Vec<String>) {
    out.push(format!("### {}: {}", item.id, item.title));
    let mut meta = vec![format!("id: {}", item.id)];
    if let Some(summary) = &item.summary {
        meta.push(format!("summary: {}", quoted(summary)));
    }
    if !item.depends.is_empty() {
        meta.push(format!("depends: {}", id_list(&item.depends)));
    }
    // The verify check comes with the verify key, which adds it at the end:
    // leave it out of `checks` when that is where it is, so a plan that
    // never wrote it doesn't gain a `checks` line.
    let mut checks = item.checks.clone();
    if !item.verify.is_empty() && checks.last().map(String::as_str) == Some(VERIFY_CHECK) {
        checks.pop();
    }
    if checks != plan_item_checks {
        meta.push(format!("checks: {}", name_list(&checks)));
    }
    if !item.verify.is_empty() {
        meta.push(format!("verify: {}", name_list(&item.verify)));
    }
    if let Some(risk) = item.risk {
        meta.push(format!("risk: {}", risk.as_str()));
    }
    if let Some(reason) = &item.risk_reason {
        meta.push(format!("risk_reason: {}", quoted(reason)));
    }
    if let Some(track) = &item.track {
        meta.push(format!("track: {}", quoted(track)));
    }
    if item.triage != Triage::Ready {
        meta.push(format!("triage: {}", item.triage.as_str()));
    }
    if let Some(model) = item.model {
        meta.push(format!("model: {}", model.as_str()));
    }
    out.push(yaml_block(&meta));
    if !item.spec.is_empty() {
        out.push(item.spec.clone());
    }
    if !item.criteria.is_empty() {
        out.push("#### Acceptance criteria".to_string());
        out.push(item.criteria.clone());
    }
}
