//! Lifecycle verbs: claim, release, done, note, triage and cancel.
//!
//! Every verb runs its checks, updates and event writes inside one
//! `BEGIN IMMEDIATE` transaction (`Store::write`), and takes an explicit
//! `now: Timestamp` so the library never reads the wall clock or env vars.

use jiff::Timestamp;
use rusqlite::Connection;
use serde::Serialize;
use serde_json::json;

use crate::derive::checks::Registry;
use crate::derive::evaluate;
use crate::error::Error;
use crate::item::OPERATOR;
use crate::model::note::handoff_warnings;
use crate::model::transitions::{self, Verb};
use crate::model::{
    HandoffSubkind, Item, ItemId, ItemKind, Named, Note, NoteKind, Project, State, Triage, time,
};
use crate::store::{Store, events, items, notes, snapshot};

// --------------------------------------------------------------------- claim

#[derive(Debug, Clone, Serialize)]
pub struct Claimed {
    pub id: ItemId,
    pub state: State,
    pub owner: String,
    pub claimed_at: String,
}

/// Claim an open, ready item inside one `BEGIN IMMEDIATE` transaction.
///
/// Check order is load-bearing:
/// 1. item exists (`item_not_found`);
/// 2. operator items require the `operator` actor (`operator_only`);
/// 3. if `in_progress`, fail with `already_claimed` (naming owner and claim
///    time) — checked BEFORE readiness so the loser of a claim race gets
///    `already_claimed` rather than `not_ready`;
/// 4. any other non-`open` state fails with `invalid_transition`;
/// 5. readiness is evaluated against the transaction's snapshot (`not_ready`).
pub fn claim(
    store: &mut Store,
    project: &Project,
    id: &ItemId,
    actor: &str,
    registry: &Registry,
    now: Timestamp,
) -> Result<Claimed, Error> {
    let now_str = time::format(now);
    store.write(|tx| {
        let item = find_item_or_err(tx, project.id, id)?;
        require_operator_for_operator_item(&item, "claim", actor)?;

        if item.state == State::InProgress {
            return Err(Error::AlreadyClaimed {
                id: id.to_string(),
                owner: item.owner,
                claimed_at: item.claimed_at,
            });
        }
        transitions::check(Verb::Claim, item.state, id)?;

        let snap = snapshot::load_snapshot_in_tx(tx, project)?;
        let eval = evaluate(&snap, registry, now);
        let view = eval.item(id).ok_or_else(|| Error::StoreCorrupt {
            message: format!("{id} vanished from snapshot"),
        })?;
        if !view.readiness.ready {
            let reasons = view
                .readiness
                .preconditions
                .iter()
                .filter(|p| !p.ok)
                .map(|p| p.text.clone())
                .collect();
            return Err(Error::NotReady {
                id: id.to_string(),
                reasons,
            });
        }

        if !items::claim_item(tx, project.id, id, actor, &now_str)? {
            return Err(Error::StoreCorrupt {
                message: format!("claim {id} updated no row"),
            });
        }
        events::insert(
            tx,
            project.id,
            Some(&id.to_string()),
            "claimed",
            actor,
            &json!({}),
            &now_str,
        )?;

        Ok(Claimed {
            id: id.clone(),
            state: State::InProgress,
            owner: actor.to_string(),
            claimed_at: now_str,
        })
    })
}

// ------------------------------------------------------------------- release

#[derive(Debug, Clone, Serialize)]
pub struct Released {
    pub id: ItemId,
    pub state: State,
    pub note_id: Option<i64>,
    pub warnings: Vec<String>,
}

/// Release an `in_progress` item back to `open`, clearing `owner` and `claimed_at`.
/// Stores the handoff as a `handoff` / `release` note when provided.
pub fn release(
    store: &mut Store,
    project: &Project,
    id: &ItemId,
    handoff: Option<&str>,
    actor: &str,
    now: Timestamp,
) -> Result<Released, Error> {
    let now_str = time::format(now);
    store.write(|tx| {
        let item = find_item_or_err(tx, project.id, id)?;
        require_operator_for_operator_item(&item, "release", actor)?;
        transitions::check(Verb::Release, item.state, id)?;

        let (body, warnings) = prepare_handoff(&item, Verb::Release, handoff, actor)?;

        if !items::release_item(tx, project.id, id, &now_str)? {
            return Err(Error::StoreCorrupt {
                message: format!("release {id} updated no row"),
            });
        }
        let note_id = match body {
            Some(text) => Some(
                notes::insert_note(
                    tx,
                    project.id,
                    id,
                    NoteKind::Handoff,
                    Some(HandoffSubkind::Release),
                    &text,
                    actor,
                    &now_str,
                )?
                .id,
            ),
            None => None,
        };
        let payload = match note_id {
            Some(nid) => json!({ "note_id": nid }),
            None => json!({}),
        };
        events::insert(
            tx,
            project.id,
            Some(&id.to_string()),
            "released",
            actor,
            &payload,
            &now_str,
        )?;

        Ok(Released {
            id: id.clone(),
            state: State::Open,
            note_id,
            warnings,
        })
    })
}

// ---------------------------------------------------------------------- done

#[derive(Debug, Clone, Serialize)]
pub struct Completed {
    pub id: ItemId,
    pub state: State,
    /// Derived from checks immediately after marking `done`.
    pub accepted: bool,
    pub note_id: Option<i64>,
    pub warnings: Vec<String>,
}

/// Mark an `in_progress` item `done`, keeping `owner` and `claimed_at`.
/// Stores the handoff as a `handoff` / `done` note when provided.
pub fn done(
    store: &mut Store,
    project: &Project,
    id: &ItemId,
    handoff: Option<&str>,
    actor: &str,
    registry: &Registry,
    now: Timestamp,
) -> Result<Completed, Error> {
    let now_str = time::format(now);
    store.write(|tx| {
        let item = find_item_or_err(tx, project.id, id)?;
        require_operator_for_operator_item(&item, "complete", actor)?;
        transitions::check(Verb::Done, item.state, id)?;

        let (body, warnings) = prepare_handoff(&item, Verb::Done, handoff, actor)?;

        if !items::complete_item(tx, project.id, id, &now_str)? {
            return Err(Error::StoreCorrupt {
                message: format!("done {id} updated no row"),
            });
        }
        let note_id = match body {
            Some(text) => Some(
                notes::insert_note(
                    tx,
                    project.id,
                    id,
                    NoteKind::Handoff,
                    Some(HandoffSubkind::Done),
                    &text,
                    actor,
                    &now_str,
                )?
                .id,
            ),
            None => None,
        };
        let payload = match note_id {
            Some(nid) => json!({ "note_id": nid }),
            None => json!({}),
        };
        events::insert(
            tx,
            project.id,
            Some(&id.to_string()),
            "done",
            actor,
            &payload,
            &now_str,
        )?;

        // Acceptance is derived, never stored: evaluate right after the write.
        let snap = snapshot::load_snapshot_in_tx(tx, project)?;
        let eval = evaluate(&snap, registry, now);
        let accepted = eval.item(id).is_some_and(|v| v.accepted);

        Ok(Completed {
            id: id.clone(),
            state: State::Done,
            accepted,
            note_id,
            warnings,
        })
    })
}

// ---------------------------------------------------------------------- note

/// Record a `progress`, `finding`, `gap` or `assumption` note on an item.
pub fn add_note(
    store: &mut Store,
    project: &Project,
    id: &ItemId,
    kind: NoteKind,
    body: &str,
    actor: &str,
    now: Timestamp,
) -> Result<Note, Error> {
    if !NoteKind::USER_KINDS.iter().any(|(_, k)| *k == kind) {
        return Err(Error::InvalidValue {
            field: NoteKind::WHAT.to_string(),
            message: format!(
                "{:?} is not one of: {}",
                kind.as_str(),
                NoteKind::user_names().join(", ")
            ),
        });
    }
    let body = body.trim_end();
    if body.trim().is_empty() {
        return Err(Error::InvalidValue {
            field: "note".to_string(),
            message: "note text cannot be empty".to_string(),
        });
    }

    let now_str = time::format(now);
    store.write(|tx| {
        let _item = find_item_or_err(tx, project.id, id)?;
        let note = notes::insert_note(tx, project.id, id, kind, None, body, actor, &now_str)?;
        events::insert(
            tx,
            project.id,
            Some(&id.to_string()),
            "note",
            actor,
            &json!({ "note_id": note.id, "kind": kind.as_str() }),
            &now_str,
        )?;
        Ok(note)
    })
}

// -------------------------------------------------------------------- triage

#[derive(Debug, Clone, Serialize)]
pub struct TriagedItem {
    pub id: ItemId,
    pub changed: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Triaged {
    pub triage: Triage,
    pub items: Vec<TriagedItem>,
}

/// Set `triage` (`ready` or `backlog`) on one or more `open` items in one
/// atomic transaction. Never changes `state`. An item already at `target`
/// is left untouched (no event written) and reported with `changed: false`.
pub fn triage(
    store: &mut Store,
    project: &Project,
    ids: &[ItemId],
    target: Triage,
    actor: &str,
    now: Timestamp,
) -> Result<Triaged, Error> {
    let unique = dedup_ids(ids);
    if unique.is_empty() {
        return Err(Error::Usage {
            message: "pass at least one item ID".to_string(),
        });
    }

    let now_str = time::format(now);
    store.write(|tx| {
        let mut results = Vec::with_capacity(unique.len());
        for id in &unique {
            let item = find_item_or_err(tx, project.id, id)?;
            transitions::check(Verb::Triage, item.state, id)?;
            if item.triage == target {
                results.push(TriagedItem {
                    id: id.clone(),
                    changed: false,
                });
                continue;
            }
            if !items::set_triage(tx, project.id, id, target, &now_str)? {
                return Err(Error::StoreCorrupt {
                    message: format!("triage {id} updated no row"),
                });
            }
            events::insert(
                tx,
                project.id,
                Some(&id.to_string()),
                "triaged",
                actor,
                &json!({ "from": item.triage.as_str(), "to": target.as_str() }),
                &now_str,
            )?;
            results.push(TriagedItem {
                id: id.clone(),
                changed: true,
            });
        }
        Ok(Triaged {
            triage: target,
            items: results,
        })
    })
}

// -------------------------------------------------------------------- cancel

#[derive(Debug, Clone, Serialize)]
pub struct CancelledItem {
    pub id: ItemId,
    pub state: State,
}

#[derive(Debug, Clone, Serialize)]
pub struct Cancelled {
    pub items: Vec<CancelledItem>,
    pub reason: Option<String>,
}

/// Cancel one or more items in one atomic transaction.
///
/// `--reason` is optional for standalone open items (backlog or ready) and
/// open items in draft plans, and required when an item is started
/// (`in_progress` or `done`) or sits in an `active` plan.
pub fn cancel(
    store: &mut Store,
    project: &Project,
    ids: &[ItemId],
    reason: Option<&str>,
    actor: &str,
    now: Timestamp,
) -> Result<Cancelled, Error> {
    let unique = dedup_ids(ids);
    if unique.is_empty() {
        return Err(Error::Usage {
            message: "pass at least one item ID".to_string(),
        });
    }
    let reason = match reason {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(Error::InvalidValue {
                    field: "reason".to_string(),
                    message: "reason cannot be empty".to_string(),
                });
            }
            Some(trimmed.to_string())
        }
        None => None,
    };

    let now_str = time::format(now);
    store.write(|tx| {
        let mut results = Vec::with_capacity(unique.len());
        for id in &unique {
            let item = find_item_or_err(tx, project.id, id)?;
            transitions::check(Verb::Cancel, item.state, id)?;

            if reason.is_none() {
                if matches!(item.state, State::InProgress | State::Done) {
                    return Err(Error::ReasonRequired {
                        id: id.to_string(),
                        verb: Verb::Cancel.as_str(),
                        why: format!("item is {}", item.state.as_str()),
                    });
                }
                if let Some(plan_id) = items::active_plan_of_item(tx, project.id, id)? {
                    return Err(Error::ReasonRequired {
                        id: id.to_string(),
                        verb: Verb::Cancel.as_str(),
                        why: format!("item is in active plan {plan_id}"),
                    });
                }
            }

            if !items::cancel_item(tx, project.id, id, &now_str)? {
                return Err(Error::StoreCorrupt {
                    message: format!("cancel {id} updated no row"),
                });
            }
            let payload = match &reason {
                Some(r) => json!({ "from": item.state.as_str(), "reason": r }),
                None => json!({ "from": item.state.as_str() }),
            };
            events::insert(
                tx,
                project.id,
                Some(&id.to_string()),
                "cancelled",
                actor,
                &payload,
                &now_str,
            )?;
            results.push(CancelledItem {
                id: id.clone(),
                state: State::Cancelled,
            });
        }
        Ok(Cancelled {
            items: results,
            reason,
        })
    })
}

// ------------------------------------------------------------------- helpers

fn find_item_or_err(conn: &Connection, project_id: i64, id: &ItemId) -> Result<Item, Error> {
    items::find_item(conn, project_id, id)?
        .ok_or_else(|| Error::ItemNotFound { id: id.to_string() })
}

fn require_operator_for_operator_item(
    item: &Item,
    verb_word: &str,
    actor: &str,
) -> Result<(), Error> {
    if item.kind == ItemKind::Operator && actor != OPERATOR {
        return Err(Error::OperatorOnly {
            action: format!("{verb_word} {}", item.id),
            actor: actor.to_string(),
        });
    }
    Ok(())
}

/// Validate and normalize an optional handoff for `done` or `release`.
///
/// - When given, empty or whitespace-only text is always rejected (`empty_handoff`).
/// - When omitted, non-`operator` actors on `task` items fail with `handoff_required`;
///   `operator` actors and `operator` items may omit it.
/// - Missing template headings produce warnings, never an error.
fn prepare_handoff(
    item: &Item,
    verb: Verb,
    handoff: Option<&str>,
    actor: &str,
) -> Result<(Option<String>, Vec<String>), Error> {
    match handoff {
        Some(raw) => {
            let body = raw.trim_end();
            if body.trim().is_empty() {
                return Err(Error::EmptyHandoff);
            }
            let warnings = handoff_warnings(body);
            Ok((Some(body.to_string()), warnings))
        }
        None => {
            if item.kind == ItemKind::Task && actor != OPERATOR {
                return Err(Error::HandoffRequired {
                    id: item.id.to_string(),
                    verb: verb.as_str(),
                });
            }
            Ok((None, Vec::new()))
        }
    }
}

/// Deduplicate IDs while preserving their original order.
fn dedup_ids(ids: &[ItemId]) -> Vec<ItemId> {
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        if !out.contains(id) {
            out.push(id.clone());
        }
    }
    out
}
