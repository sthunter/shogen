//! `plan report`: the one page the operator reads to decide between
//! approving a plan and revising it. Built from the store, writes nothing.
//!
//! Sections, in order: the plan header, high-risk items, every item, open
//! assumption and gap notes, and overrides and waivers. Sections with
//! nothing in them are left out of the JSON and the text.

use jiff::Timestamp;
use serde::Serialize;

use crate::derive::checks::{CheckOutcome, DEP_WAIVED_EVENT, Outcome, Registry};
use crate::derive::evaluate;
use crate::derive::plans::PlanProgress;
use crate::error::Error;
use crate::model::note::handoff_section;
use crate::model::{HandoffSubkind, ItemId, Note, NoteKind, PlanStatus, Project, Risk, State};
use crate::store::snapshot::load_snapshot;
use crate::store::{Store, notes, plans};

/// The whole report. Text and JSON both come from this.
#[derive(Debug, Clone, Serialize)]
pub struct PlanReport {
    pub plan: ReportHeader,
    /// High-risk items first, each with the verification it claimed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub high_risk: Vec<HighRiskEntry>,
    /// Every item in plan order.
    pub items: Vec<ReportItem>,
    /// `assumption` and `gap` notes on the plan's items, oldest first.
    /// Notes have no resolved state yet, so every one counts as open.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub open_notes: Vec<ReportNote>,
    /// Operator overrides and waivers.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub overrides: Vec<ReportOverride>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReportHeader {
    pub id: ItemId,
    pub title: String,
    pub status: PlanStatus,
    pub progress: PlanProgress,
    pub version: Option<u32>,
    pub items: usize,
    pub accepted: usize,
    pub cancelled: usize,
    /// The plan's own checks, such as `operator`.
    pub checks: Vec<CheckOutcome>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub success_criteria: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct HighRiskEntry {
    pub id: ItemId,
    pub title: String,
    pub state: State,
    pub reason: String,
    /// The `Verification` section of the item's latest done handoff;
    /// `None` when there is no handoff or the section is empty.
    pub verification: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReportItem {
    pub id: ItemId,
    pub title: String,
    pub state: State,
    pub accepted: bool,
    pub checks: Vec<CheckOutcome>,
    /// `None` is "no handoff": the item has no done handoff.
    pub handoff: Option<ReportHandoff>,
}

/// The sections of an item's latest done handoff that the operator reads.
/// A section that is missing or says only "None" is `None`.
#[derive(Debug, Clone, Serialize)]
pub struct ReportHandoff {
    pub author: String,
    pub created_at: String,
    pub deviations: Option<String>,
    pub not_done: Option<String>,
    pub follow_ups: Option<String>,
    pub gotchas: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReportNote {
    pub item: ItemId,
    pub kind: NoteKind,
    pub author: String,
    pub created_at: String,
    pub body: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OverrideKind {
    /// An operator `close` or `reopen` note.
    Override,
    /// A waived check, on an item or on the plan.
    CheckWaiver,
    /// An upstream a dependent was allowed to go ahead without.
    DepWaiver,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReportOverride {
    pub item: ItemId,
    pub kind: OverrideKind,
    /// The check or upstream waived; `None` for an override note.
    pub target: Option<String>,
    pub reason: String,
}

/// A section that says only "None" (or nothing) has nothing to report.
fn meaningful(section: Option<String>) -> Option<String> {
    section.filter(|text| {
        let bare = text.trim().trim_end_matches('.').trim();
        !bare.eq_ignore_ascii_case("none") && !bare.is_empty()
    })
}

fn report_handoff(note: &Note) -> ReportHandoff {
    let section = |name: &str| meaningful(handoff_section(&note.body, name));
    ReportHandoff {
        author: note.author.clone(),
        created_at: note.created_at.clone(),
        deviations: section("Deviations from spec"),
        not_done: section("Not done"),
        follow_ups: section("Follow-ups created"),
        gotchas: section("Gotchas"),
    }
}

/// Build the report for `id`.
///
/// The snapshot is one read transaction; notes are read after it. Notes are
/// only ever appended, so a note written in between shows up at worst as one
/// more line.
pub fn report(
    store: &Store,
    project: &Project,
    id: &ItemId,
    registry: &Registry,
    now: Timestamp,
) -> Result<PlanReport, Error> {
    let conn = store.conn();
    let record = plans::find_plan(conn, project.id, id)?
        .ok_or_else(|| Error::PlanNotFound { id: id.to_string() })?;
    let snapshot = load_snapshot(conn, project)?;
    let eval = evaluate(&snapshot, registry, now);
    let view = eval.plans.get(id).ok_or_else(|| Error::StoreCorrupt {
        message: format!("{id} vanished from snapshot"),
    })?;
    let member_ids: Vec<ItemId> = super::members(&snapshot, id, false)
        .into_iter()
        .map(|item| item.id.clone())
        .collect();
    let all_notes = notes::notes_for_items(conn, project.id, &member_ids)?;

    let mut items = Vec::new();
    let mut high_risk = Vec::new();
    let mut overrides = Vec::new();
    for item_id in &member_ids {
        let (Some(item), Some(item_view)) = (snapshot.item(item_id), eval.item(item_id)) else {
            continue;
        };
        let handoff_note = all_notes
            .iter()
            .filter(|n| {
                &n.item_id == item_id
                    && n.kind == NoteKind::Handoff
                    && n.subkind == Some(HandoffSubkind::Done)
            })
            .max_by_key(|n| n.id);
        if item.risk == Some(Risk::High) {
            high_risk.push(HighRiskEntry {
                id: item.id.clone(),
                title: item.title.clone(),
                state: item.state,
                reason: item.risk_reason.clone().unwrap_or_default(),
                verification: handoff_note
                    .and_then(|n| meaningful(handoff_section(&n.body, "Verification"))),
            });
        }
        for check in item_view
            .checks
            .iter()
            .filter(|c| c.outcome == Outcome::Waived)
        {
            overrides.push(ReportOverride {
                item: item.id.clone(),
                kind: OverrideKind::CheckWaiver,
                target: Some(check.name.clone()),
                reason: check.reason.clone().unwrap_or_default(),
            });
        }
        for event in snapshot
            .events_for(item_id)
            .filter(|e| e.kind == DEP_WAIVED_EVENT)
        {
            overrides.push(ReportOverride {
                item: item.id.clone(),
                kind: OverrideKind::DepWaiver,
                target: event.payload["dep"].as_str().map(str::to_string),
                reason: event.payload["reason"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            });
        }
        for note in all_notes
            .iter()
            .filter(|n| &n.item_id == item_id && n.kind == NoteKind::Override)
        {
            overrides.push(ReportOverride {
                item: item.id.clone(),
                kind: OverrideKind::Override,
                target: None,
                reason: note.body.clone(),
            });
        }
        items.push(ReportItem {
            id: item.id.clone(),
            title: item.title.clone(),
            state: item.state,
            accepted: item_view.accepted,
            checks: item_view.checks.clone(),
            handoff: handoff_note.map(report_handoff),
        });
    }
    for check in view.checks.iter().filter(|c| c.outcome == Outcome::Waived) {
        overrides.push(ReportOverride {
            item: id.clone(),
            kind: OverrideKind::CheckWaiver,
            target: Some(check.name.clone()),
            reason: check.reason.clone().unwrap_or_default(),
        });
    }

    let open_notes = all_notes
        .iter()
        .filter(|n| matches!(n.kind, NoteKind::Assumption | NoteKind::Gap))
        .map(|n| ReportNote {
            item: n.item_id.clone(),
            kind: n.kind,
            author: n.author.clone(),
            created_at: n.created_at.clone(),
            body: n.body.clone(),
        })
        .collect();

    Ok(PlanReport {
        plan: ReportHeader {
            id: record.id.clone(),
            title: record.title.clone(),
            status: record.status,
            progress: view.progress,
            version: plans::latest_version(conn, project.id, id)?.map(|v| v.version),
            items: view.items,
            accepted: view.accepted,
            cancelled: view.cancelled,
            checks: view.checks.clone(),
            success_criteria: record.success_criteria.clone(),
        },
        high_risk,
        items,
        open_notes,
        overrides,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn none_sections_are_not_meaningful() {
        for empty in ["None", "none.", "  None  ", ""] {
            assert_eq!(meaningful(Some(empty.to_string())), None, "{empty:?}");
        }
        assert_eq!(meaningful(None), None);
        assert_eq!(
            meaningful(Some("None of the tests ran".to_string())),
            Some("None of the tests ran".to_string())
        );
    }
}
