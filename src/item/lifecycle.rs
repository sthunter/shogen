//! Lifecycle verbs: claim, release, done, note, triage, cancel, reopen, close
//! and waive.
//!
//! Every verb runs its checks, updates and event writes inside one
//! `BEGIN IMMEDIATE` transaction (`Store::write`), and takes an explicit
//! `now: Timestamp` so the library never reads the wall clock or env vars.
//! Role, state and requirement checks all go through [`transitions::validate`],
//! driven by the data table in `model::transitions`.

use jiff::Timestamp;
use rusqlite::Connection;
use serde::Serialize;
use serde_json::json;

use crate::derive::checks::{DEP_WAIVED_EVENT, REOPENED_EVENT, Registry, WAIVED_EVENT};
use crate::derive::evaluate;
use crate::derive::githeads::{self, GIT_HEAD_EVENT, MergedKey, Phase};
use crate::error::Error;
use crate::model::transitions::{self, Requirement, TransitionCtx, Verb};
use crate::model::{
    HandoffSubkind, Item, ItemId, Named, Note, NoteKind, Project, State, Triage, time,
};
use crate::project::git::{self, Workspace};
use crate::slice;
use crate::store::{Store, events, items, notes, snapshot};

// --------------------------------------------------------------------- claim

#[derive(Debug, Clone, Serialize)]
pub struct Claimed {
    pub id: ItemId,
    pub state: State,
    pub owner: String,
    pub claimed_at: String,
    /// The git HEAD recorded at claim; absent when the project has no repo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
}

/// Claim an open, ready item inside one `BEGIN IMMEDIATE` transaction.
///
/// Check order is enforced by [`transitions::validate`] before readiness:
/// 1. item exists (`item_not_found`);
/// 2. role (`operator_only` for operator items);
/// 3. state (`already_claimed` if `in_progress`, else `invalid_transition`);
/// 4. readiness evaluated against the transaction's snapshot (`not_ready`).
///
/// The `claimed` event stores the item's prompt (T-7) as it stood just
/// before the claim, with its sha256 and size: the record of what the
/// session saw. It is the same text `prompt <id>` prints at the same time.
pub fn claim(
    store: &mut Store,
    project: &Project,
    id: &ItemId,
    actor: &str,
    registry: &Registry,
    workspace: Option<&Workspace>,
    now: Timestamp,
) -> Result<Claimed, Error> {
    let now_str = time::format(now);
    // Git is asked before the write lock is taken; the transaction only uses
    // the answers, so readiness and the stored prompt match `show`/`prompt`.
    let git = snapshot::probe_git(store.conn(), project)?;
    let head_read = read_head(workspace, Phase::Claim)?;
    store.write(|tx| {
        let item = find_item_or_err(tx, project.id, id)?;
        let validated = transitions::validate(
            Verb::Claim,
            &TransitionCtx {
                item: &item,
                actor,
                active_plan: None,
                handoff: None,
                reason: None,
            },
        )?;
        let next_state = validated.transition.to.unwrap_or(item.state);

        let snap = snapshot::load_snapshot_in_tx(tx, project, &git)?;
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

        // Built before the state changes, so it matches `prompt` run just
        // before the claim.
        let prompt = slice::prompt_in_tx(tx, project, id, registry, now, &git)?;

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
            &json!({
                "prompt": prompt.text,
                "sha256": prompt.sha256,
                "size_chars": prompt.size_chars,
            }),
            &now_str,
        )?;
        let head = record_head(
            tx,
            project,
            id,
            workspace,
            head_read,
            Phase::Claim,
            None,
            actor,
            &now_str,
        )?;

        Ok(Claimed {
            id: id.clone(),
            state: next_state,
            owner: actor.to_string(),
            claimed_at: now_str,
            head,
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
        let validated = transitions::validate(
            Verb::Release,
            &TransitionCtx {
                item: &item,
                actor,
                active_plan: None,
                handoff,
                reason: None,
            },
        )?;
        let next_state = validated.transition.to.unwrap_or(item.state);

        if !items::release_item(tx, project.id, id, &now_str)? {
            return Err(Error::StoreCorrupt {
                message: format!("release {id} updated no row"),
            });
        }
        let note_id = match validated.handoff {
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
            state: next_state,
            note_id,
            warnings: validated.warnings,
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
    /// The git HEAD recorded at done; absent when the project has no repo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
}

/// Where `done` reads git, and what the caller said about a dirty tree.
#[derive(Debug, Clone, Copy, Default)]
pub struct DoneGit<'a> {
    /// `None` for a project with no repo: no git call is made.
    pub workspace: Option<&'a Workspace>,
    /// The reason from `--allow-dirty --reason`; lets `done` go ahead with a
    /// dirty tree and is kept in the record.
    pub allow_dirty: Option<&'a str>,
}

/// Mark an `in_progress` item `done`, keeping `owner` and `claimed_at`.
/// Stores the handoff as a `handoff` / `done` note when provided. In a
/// project with a repo it refuses a dirty worktree (`dirty_worktree`) unless
/// `git.allow_dirty` has a reason, and records the HEAD it finished at.
#[allow(clippy::too_many_arguments)]
pub fn done(
    store: &mut Store,
    project: &Project,
    id: &ItemId,
    handoff: Option<&str>,
    actor: &str,
    registry: &Registry,
    git: DoneGit<'_>,
    now: Timestamp,
) -> Result<Completed, Error> {
    let now_str = time::format(now);
    // All git runs here, before the write lock is taken: the facts for every
    // other done item, then this worktree's status and HEAD, then whether
    // that HEAD is already in the merge target (so `accepted` below sees the
    // item's own `merged` check evaluated). A missing item or an operator
    // item skips the status read; the transaction reports the real error.
    let pre = snapshot::load_snapshot(store.conn(), project)?;
    let mut facts = pre.git.clone();
    let pre_item = pre.items.get(id);
    let is_task = pre_item.is_some_and(|i| i.kind == crate::model::ItemKind::Task);
    let pre_dirty = match git.workspace {
        Some(ws) if is_task => git::dirty_paths(&ws.work_dir)?,
        _ => Vec::new(),
    };
    let head_read = read_head(git.workspace, Phase::Done)?;
    if let (Some(item), Some(ws), Some(Some(head))) = (pre_item, git.workspace, head_read.as_ref())
        && item.checks.iter().any(|c| c == "merged")
    {
        let key = MergedKey {
            repo_path: ws.repo_path.to_string_lossy().into_owned(),
            head: head.clone(),
            target: githeads::merge_target(&pre, item),
        };
        let answer = git::probe_key(&key);
        facts.merged.insert(key, answer);
    }
    store.write(|tx| {
        let item = find_item_or_err(tx, project.id, id)?;
        let validated = transitions::validate(
            Verb::Done,
            &TransitionCtx {
                item: &item,
                actor,
                active_plan: None,
                handoff,
                reason: None,
            },
        )?;
        let next_state = validated.transition.to.unwrap_or(item.state);

        // Refuse before writing anything, from the status read above.
        // Operator items have no commit and no git check, so the tree is
        // none of their business.
        let dirty = pre_dirty;
        let allow_reason = git.allow_dirty.map(str::trim).filter(|r| !r.is_empty());
        if !dirty.is_empty() && allow_reason.is_none() {
            return Err(Error::DirtyWorktree {
                id: id.to_string(),
                paths: dirty,
            });
        }

        if !items::complete_item(tx, project.id, id, &now_str)? {
            return Err(Error::StoreCorrupt {
                message: format!("done {id} updated no row"),
            });
        }
        let note_id = match validated.handoff {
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
        // Written after the `done` event, so its event id is newer than the
        // claim's and `item_git` pairs it with this session.
        let dirty_reason = if dirty.is_empty() { None } else { allow_reason };
        let head = record_head(
            tx,
            project,
            id,
            git.workspace,
            head_read,
            Phase::Done,
            Some((dirty.is_empty(), dirty_reason)),
            actor,
            &now_str,
        )?;

        // Acceptance is derived, never stored: evaluate right after the write.
        let snap = snapshot::load_snapshot_in_tx(tx, project, &facts)?;
        let eval = evaluate(&snap, registry, now);
        let accepted = eval.item(id).is_some_and(|v| v.accepted);

        Ok(Completed {
            id: id.clone(),
            state: next_state,
            accepted,
            note_id,
            warnings: validated.warnings,
            head,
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
            transitions::validate(
                Verb::Triage,
                &TransitionCtx {
                    item: &item,
                    actor,
                    active_plan: None,
                    handoff: None,
                    reason: None,
                },
            )?;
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
/// Requirement rules come from [`transitions::validate`] (`ReasonWhenActiveOrStarted`).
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

    let needs_active_plan =
        transitions::row(Verb::Cancel).requires == Requirement::ReasonWhenActiveOrStarted;
    let now_str = time::format(now);
    store.write(|tx| {
        let mut results = Vec::with_capacity(unique.len());
        let mut normalized_reason = None;
        for id in &unique {
            let item = find_item_or_err(tx, project.id, id)?;
            let active_plan = if needs_active_plan {
                items::active_plan_of_item(tx, project.id, id)?
            } else {
                None
            };
            let validated = transitions::validate(
                Verb::Cancel,
                &TransitionCtx {
                    item: &item,
                    actor,
                    active_plan: active_plan.as_ref(),
                    handoff: None,
                    reason,
                },
            )?;
            let next_state = validated.transition.to.unwrap_or(item.state);
            normalized_reason = validated.reason;

            if !items::cancel_item(tx, project.id, id, &now_str)? {
                return Err(Error::StoreCorrupt {
                    message: format!("cancel {id} updated no row"),
                });
            }
            let payload = match &normalized_reason {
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
                state: next_state,
            });
        }
        Ok(Cancelled {
            items: results,
            reason: normalized_reason,
        })
    })
}

// -------------------------------------------------------------------- reopen

#[derive(Debug, Clone, Serialize)]
pub struct Reopened {
    pub id: ItemId,
    pub state: State,
    pub reason: String,
    /// The `rejection` note, which opens the item's slice.
    pub note_id: i64,
}

/// Return a `done` item to `open`: an operator override. The reason is
/// stored as a `rejection` note, so the next session sees first why the
/// work came back. Waivers made before this no longer count (`derive::checks`).
pub fn reopen(
    store: &mut Store,
    project: &Project,
    id: &ItemId,
    reason: &str,
    actor: &str,
    now: Timestamp,
) -> Result<Reopened, Error> {
    let now_str = time::format(now);
    store.write(|tx| {
        let item = find_item_or_err(tx, project.id, id)?;
        let validated = transitions::validate(
            Verb::Reopen,
            &TransitionCtx {
                item: &item,
                actor,
                active_plan: None,
                handoff: None,
                reason: Some(reason),
            },
        )?;
        let next_state = validated.transition.to.unwrap_or(item.state);
        let reason = validated.reason.unwrap_or_default();

        if !items::reopen_item(tx, project.id, id, &now_str)? {
            return Err(Error::StoreCorrupt {
                message: format!("reopen {id} updated no row"),
            });
        }
        let note = notes::insert_note(
            tx,
            project.id,
            id,
            NoteKind::Rejection,
            None,
            &reason,
            actor,
            &now_str,
        )?;
        events::insert(
            tx,
            project.id,
            Some(&id.to_string()),
            REOPENED_EVENT,
            actor,
            &json!({ "reason": reason, "note_id": note.id }),
            &now_str,
        )?;
        Ok(Reopened {
            id: id.clone(),
            state: next_state,
            reason,
            note_id: note.id,
        })
    })
}

// --------------------------------------------------------------------- close

#[derive(Debug, Clone, Serialize)]
pub struct Closed {
    pub id: ItemId,
    pub state: State,
    pub reason: String,
    /// The checks that hadn't passed, now waived with the same reason.
    pub waived: Vec<String>,
    /// The `override` note, shown in the slice of the item and of its dependents.
    pub note_id: i64,
}

/// Mark an `open` or `in_progress` item `done` because the work happened
/// elsewhere: an operator override. Every check that hasn't passed is
/// waived with the same reason, so the item is accepted at once.
pub fn close(
    store: &mut Store,
    project: &Project,
    id: &ItemId,
    reason: &str,
    actor: &str,
    registry: &Registry,
    now: Timestamp,
) -> Result<Closed, Error> {
    let now_str = time::format(now);
    let git = snapshot::probe_git(store.conn(), project)?;
    store.write(|tx| {
        let item = find_item_or_err(tx, project.id, id)?;
        let validated = transitions::validate(
            Verb::Close,
            &TransitionCtx {
                item: &item,
                actor,
                active_plan: None,
                handoff: None,
                reason: Some(reason),
            },
        )?;
        let next_state = validated.transition.to.unwrap_or(item.state);
        let reason = validated.reason.unwrap_or_default();

        let snap = snapshot::load_snapshot_in_tx(tx, project, &git)?;
        let eval = evaluate(&snap, registry, now);
        let waived: Vec<String> = eval
            .item(id)
            .map(|view| {
                view.checks
                    .iter()
                    .filter(|c| !c.outcome.is_pass())
                    .map(|c| c.name.clone())
                    .collect()
            })
            .unwrap_or_default();

        if !items::close_item(tx, project.id, id, &now_str)? {
            return Err(Error::StoreCorrupt {
                message: format!("close {id} updated no row"),
            });
        }
        for check in &waived {
            events::insert(
                tx,
                project.id,
                Some(&id.to_string()),
                WAIVED_EVENT,
                actor,
                &json!({ "check": check, "reason": reason }),
                &now_str,
            )?;
        }
        let note = notes::insert_note(
            tx,
            project.id,
            id,
            NoteKind::Override,
            None,
            &reason,
            actor,
            &now_str,
        )?;
        events::insert(
            tx,
            project.id,
            Some(&id.to_string()),
            "closed",
            actor,
            &json!({
                "from": item.state.as_str(),
                "reason": reason,
                "waived": waived,
                "note_id": note.id,
            }),
            &now_str,
        )?;
        Ok(Closed {
            id: id.clone(),
            state: next_state,
            reason,
            waived,
            note_id: note.id,
        })
    })
}

// --------------------------------------------------------------------- waive

/// What `waive` lets go: one check on the item, or one of its upstreams.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Waiver {
    Check(String),
    Dep(ItemId),
}

#[derive(Debug, Clone, Serialize)]
pub struct Waived {
    pub id: ItemId,
    pub state: State,
    /// The waived check, for `waive --check`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    /// The waived upstream, for `waive --dep`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dep: Option<ItemId>,
    pub reason: String,
    /// The `override` note, shown in the slice of the item and of its dependents.
    pub note_id: i64,
}

/// Waive a check on `id` (`check_waived`) or let `id` go ahead without one
/// of its upstreams (`dep_waived`): an operator override that counts as a
/// pass and keeps its reason. The item's state is unchanged. A reopen of the
/// item voids its earlier waivers (`derive::checks`).
///
/// The check must be one the item lists, and the upstream one it depends
/// on; anything else is `invalid_value`, so a typo never records a waiver
/// that does nothing.
pub fn waive(
    store: &mut Store,
    project: &Project,
    id: &ItemId,
    waiver: &Waiver,
    reason: &str,
    actor: &str,
    now: Timestamp,
) -> Result<Waived, Error> {
    let now_str = time::format(now);
    let git = snapshot::probe_git(store.conn(), project)?;
    store.write(|tx| {
        let item = find_item_or_err(tx, project.id, id)?;
        let validated = transitions::validate(
            Verb::Waive,
            &TransitionCtx {
                item: &item,
                actor,
                active_plan: None,
                handoff: None,
                reason: Some(reason),
            },
        )?;
        let reason = validated.reason.unwrap_or_default();

        let (kind, key, value, what) = match waiver {
            Waiver::Check(name) => {
                if !item.checks.contains(name) {
                    let listed = if item.checks.is_empty() {
                        "none".to_string()
                    } else {
                        item.checks.join(", ")
                    };
                    return Err(Error::InvalidValue {
                        field: "check".to_string(),
                        message: format!("{id} has no check {name} (its checks: {listed})"),
                    });
                }
                (WAIVED_EVENT, "check", name.clone(), format!("check {name}"))
            }
            Waiver::Dep(up) => {
                let snap = snapshot::load_snapshot_in_tx(tx, project, &git)?;
                if !snap.upstreams(id).contains(&up) {
                    return Err(Error::InvalidValue {
                        field: "dep".to_string(),
                        message: format!("{id} does not depend on {up}"),
                    });
                }
                (
                    DEP_WAIVED_EVENT,
                    "dep",
                    up.to_string(),
                    format!("dependency {up}"),
                )
            }
        };

        let note = notes::insert_note(
            tx,
            project.id,
            id,
            NoteKind::Override,
            None,
            &format!("Waived {what}: {reason}"),
            actor,
            &now_str,
        )?;
        events::insert(
            tx,
            project.id,
            Some(&id.to_string()),
            kind,
            actor,
            &json!({ key: value, "reason": reason, "note_id": note.id }),
            &now_str,
        )?;
        let (check, dep) = match waiver {
            Waiver::Check(name) => (Some(name.clone()), None),
            Waiver::Dep(up) => (None, Some(up.clone())),
        };
        Ok(Waived {
            id: id.clone(),
            state: item.state,
            check,
            dep,
            reason,
            note_id: note.id,
        })
    })
}

// ------------------------------------------------------------------- helpers

/// Read HEAD for a claim or a done, before any write transaction is open.
/// `None`: no workspace, no git call was made. `Some(None)`: the repo has no
/// commits and nothing is recorded. An unborn HEAD at claim becomes
/// `Some(Some(""))`, a base the first commit differs from.
fn read_head(workspace: Option<&Workspace>, phase: Phase) -> Result<Option<Option<String>>, Error> {
    let Some(ws) = workspace else {
        return Ok(None);
    };
    Ok(Some(match git::head(&ws.work_dir)? {
        Some(head) => Some(head),
        None if phase == Phase::Claim => Some(String::new()),
        None => None,
    }))
}

/// Write the `git_head` event for a claim or a done and return the HEAD it
/// holds. Makes no git call: `head` came from [`read_head`] before the
/// transaction. Does nothing without a workspace or a commit. `done` passes
/// `(clean, allow-dirty reason)`.
#[allow(clippy::too_many_arguments)]
fn record_head(
    tx: &Connection,
    project: &Project,
    id: &ItemId,
    workspace: Option<&Workspace>,
    head: Option<Option<String>>,
    phase: Phase,
    tree: Option<(bool, Option<&str>)>,
    actor: &str,
    now: &str,
) -> Result<Option<String>, Error> {
    let Some(ws) = workspace else {
        return Ok(None);
    };
    let Some(Some(head)) = head else {
        return Ok(None);
    };
    let (clean, reason) = tree.unwrap_or((true, None));
    events::insert(
        tx,
        project.id,
        Some(&id.to_string()),
        GIT_HEAD_EVENT,
        actor,
        &json!({
            "phase": phase,
            "repo": ws.repo,
            "repo_path": ws.repo_path.to_string_lossy(),
            "head": head,
            "clean": clean,
            "allow_dirty_reason": reason,
        }),
        now,
    )?;
    Ok(Some(head))
}

fn find_item_or_err(conn: &Connection, project_id: i64, id: &ItemId) -> Result<Item, Error> {
    items::find_item(conn, project_id, id)?
        .ok_or_else(|| Error::ItemNotFound { id: id.to_string() })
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
