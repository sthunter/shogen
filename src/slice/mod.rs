//! The context slice (design 5.5): what an agent session reads about one item.
//!
//! - [`build`] turns loaded data into a [`Slice`]: sections 1 to 7, in a fixed
//!   order. It is pure: no store, no clock.
//! - `render` turns a slice into text: `show` is the slice alone, and
//!   `prompt` adds a preamble and section 8 (the protocol).
//! - [`show`], [`prompt`] and [`independent`] read the store in one read
//!   transaction and write nothing. `claim` calls [`prompt_in_tx`] on its
//!   open write transaction and stores the result in its `claimed` event.
//!
//! Rejection and override notes get their own section above section 1.
//! Later packages add sections (findings, then declared verification)
//! without reordering these.

mod load;
mod render;

use std::collections::BTreeSet;

use jiff::Timestamp;
use rusqlite::Connection;
use serde::Serialize;

use crate::derive::checks::{CheckOutcome, Registry};
use crate::derive::githeads;
use crate::derive::graph;
use crate::derive::readiness::Readiness;
use crate::derive::revisions::{PendingRevision, pending_revision};
use crate::derive::verify::{self, Run};
use crate::error::Error;
use crate::model::{
    HandoffSubkind, ItemId, ItemKind, ModelClass, Note, NoteKind, Project, Risk, State,
};
use crate::store::Store;

pub use load::Loaded;
pub use render::{Rendered, ShowSlice, render_prompt, render_show};

/// The plan's goal, non-goals and success criteria are each cut to about this
/// many characters, with a pointer to `shogen plan show` for the rest.
/// Constraints are never cut: every item must follow them.
pub const HEADER_CAP: usize = 1500;

/// Sections 1 to 7 for one item. Empty sections are left out, except
/// readiness, which is always there.
#[derive(Debug, Clone, Serialize)]
pub struct Slice {
    pub id: ItemId,
    pub project: String,
    pub kind: ItemKind,
    /// The item's state and owner, so the prompt only says "claim first"
    /// when there is something to claim.
    pub state: State,
    pub owner: Option<String>,
    pub risk: Option<Risk>,
    pub risk_reason: Option<String>,
    pub sections: Vec<Section>,
}

/// One section. In JSON each is an object whose `key` names the section.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "key", rename_all = "snake_case")]
pub enum Section {
    /// Above the numbered sections: why work came back (`reopen`) or was
    /// overridden (`close`), so a session reads that first.
    Overrides { notes: Vec<Note> },
    /// 1: the item itself.
    Item(ItemSection),
    /// 1b: the git range the item's work covers (T-11); only for items
    /// claimed in a project with a repo.
    Commits(CommitsSection),
    /// 1c: the item's declared verify commands and each one's latest run
    /// (T-25); only for items that declare any.
    Verify { commands: Vec<VerifyEntry> },
    /// 2: the plan the item belongs to.
    Plan(PlanSection),
    /// 3: can it be claimed now, and if not, why not.
    Readiness(Readiness),
    /// 4: the items it depends on directly.
    Upstream { items: Vec<UpstreamEntry> },
    /// 5: handoffs from earlier sessions that released this item.
    ReleaseHandoffs { notes: Vec<Note> },
    /// 6: every other note on this item, oldest first.
    Notes { notes: Vec<Note> },
    /// 7: other items, by ID and title only.
    Pointers(Pointers),
}

#[derive(Debug, Clone, Serialize)]
pub struct ItemSection {
    pub id: ItemId,
    pub title: String,
    pub summary: Option<String>,
    pub kind: ItemKind,
    pub state: State,
    /// Current claim owner. Left out of JSON when unclaimed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// Claim timestamp in RFC 3339 UTC. Left out of JSON when unclaimed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claimed_at: Option<String>,
    /// One outcome per check, in the item's order.
    pub checks: Vec<CheckOutcome>,
    pub risk: Option<Risk>,
    pub risk_reason: Option<String>,
    pub model: Option<ModelClass>,
    #[serde(rename = "type")]
    pub item_type: Option<String>,
    pub spec: String,
    pub criteria: String,
    /// The item this one was attached to. Left out of JSON when standalone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<ItemId>,
    /// Items attached to this one, in ID order. Left out of JSON when none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub spawned: Vec<ItemId>,
    /// A newer plan version whose text differs from the item's, not applied
    /// because the item had started (T-8). Left out of JSON when there is none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_revision: Option<PendingRevision>,
}

/// The item's commit range: `base_head` (HEAD at its first claim) to the
/// HEAD at done. Full hashes, so the diff command can be pasted.
#[derive(Debug, Clone, Serialize)]
pub struct CommitsSection {
    /// The repo's label in the project.
    pub repo: String,
    pub base: String,
    /// `None` until the item is done.
    pub done: Option<String>,
    /// Only when the item was released or reopened and claimed again: the
    /// latest session's own range.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionRange>,
}

/// One declared command and its latest recorded run, wherever it ran.
/// Whether that run counts is the `verify` check's call (section 1).
#[derive(Debug, Clone, Serialize)]
pub struct VerifyEntry {
    pub command: String,
    pub latest: Option<LatestRun>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LatestRun {
    #[serde(flatten)]
    pub run: Run,
    pub passed: bool,
    pub actor: String,
    pub at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionRange {
    pub claim: String,
    pub done: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanSection {
    pub id: ItemId,
    pub title: String,
    /// The latest store version (`PLAN-1 v3`).
    pub version: Option<u32>,
    pub goal: Capped,
    pub constraints: Capped,
    pub non_goals: Capped,
    pub success_criteria: Capped,
}

/// A plan header part, which [`cap`] may have cut.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Capped {
    pub text: String,
    /// Whether anything was cut.
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpstreamEntry {
    pub id: ItemId,
    pub title: String,
    pub state: State,
    pub accepted: bool,
    /// The checks that haven't passed (pending or failed), if any.
    pub open_checks: Vec<CheckOutcome>,
    /// Its most recent handoff, done or release.
    pub latest_handoff: Option<Note>,
    /// Operator overrides on it (`close`), so a dependent sees why it counts as done.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub overrides: Vec<Note>,
    /// Finding notes recorded strictly after its latest `done` handoff.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub later_findings: Vec<Note>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Pointers {
    /// Items that depend directly on this one.
    pub downstream: Vec<Pointer>,
    /// Other items in the same plan, in plan order, except those listed
    /// elsewhere in the slice.
    pub siblings: Vec<Pointer>,
    /// Upstream of the direct upstreams, transitively.
    pub upstream_transitive: Vec<Pointer>,
    /// In-progress items with no dependency path to or from this one:
    /// another session may be working nearby.
    pub in_progress_independent: Vec<Pointer>,
}

impl Pointers {
    fn is_empty(&self) -> bool {
        self.downstream.is_empty()
            && self.siblings.is_empty()
            && self.upstream_transitive.is_empty()
            && self.in_progress_independent.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Pointer {
    pub id: ItemId,
    pub title: String,
}

/// Cut `text` to at most `cap` characters. When it is cut, it ends at the
/// last line break inside the limit (if there is one in its second half),
/// so a list item or paragraph isn't split mid-sentence.
pub fn cap(text: &str, cap: usize) -> Capped {
    if text.chars().count() <= cap {
        return Capped {
            text: text.to_string(),
            truncated: false,
        };
    }
    let head: String = text.chars().take(cap).collect();
    let cut = match head.rfind('\n') {
        Some(at) if head[..at].chars().count() >= cap / 2 => head[..at].trim_end().to_string(),
        _ => head.trim_end().to_string(),
    };
    Capped {
        text: cut,
        truncated: true,
    }
}

/// Build the slice for `id` from loaded data.
pub fn build(loaded: &Loaded, id: &ItemId) -> Result<Slice, Error> {
    let snapshot = &loaded.snapshot;
    let not_found = || Error::ItemNotFound { id: id.to_string() };
    let item = snapshot.item(id).ok_or_else(not_found)?;
    let view = loaded.eval.item(id).ok_or_else(not_found)?;
    let pointer = |other: &ItemId| Pointer {
        id: other.clone(),
        title: snapshot
            .item(other)
            .map_or_else(String::new, |i| i.title.clone()),
    };

    // Above section 1: rejections and overrides on this item, oldest first.
    let mut sections = Vec::new();
    let flagged: Vec<Note> = loaded
        .notes
        .iter()
        .filter(|n| &n.item_id == id && is_flag(n))
        .cloned()
        .collect();
    if !flagged.is_empty() {
        sections.push(Section::Overrides { notes: flagged });
    }

    sections.push(Section::Item(ItemSection {
        id: item.id.clone(),
        title: item.title.clone(),
        summary: item.summary.clone(),
        kind: item.kind,
        state: item.state,
        owner: item.owner.clone(),
        claimed_at: item.claimed_at.clone(),
        checks: view.checks.clone(),
        risk: item.risk,
        risk_reason: item.risk_reason.clone(),
        model: item.model_class,
        item_type: item.item_type.clone(),
        spec: item.spec.clone(),
        criteria: item.criteria.clone(),
        from: snapshot.from_of.get(id).cloned(),
        spawned: snapshot
            .from_of
            .iter()
            .filter(|(_, origin)| *origin == id)
            .map(|(spawn, _)| spawn.clone())
            .collect(),
        pending_revision: pending_revision(snapshot, item),
    }));

    // 1b: the recorded commit range, when the project has a repo.
    if let Some(git) = githeads::item_git(snapshot, id) {
        // A done recorded in another repo than the base has no range with it.
        let done = git
            .done
            .as_ref()
            .filter(|d| d.repo == git.base.repo)
            .map(|d| d.head.clone());
        // The latest session's own range is judged against its own claim's
        // repo, which can differ from the base's.
        let session_done = git
            .done
            .as_ref()
            .filter(|d| d.repo == git.claim.repo)
            .map(|d| d.head.clone());
        sections.push(Section::Commits(CommitsSection {
            repo: git.base.repo.clone(),
            base: git.base.head.clone(),
            done,
            session: git.is_reclaimed().then(|| SessionRange {
                claim: git.claim.head.clone(),
                done: session_done,
            }),
        }));
    }

    // 1c: declared verify commands and their latest runs.
    if !item.verify.is_empty() {
        let runs = verify::runs(snapshot, id);
        let commands = item
            .verify
            .iter()
            .map(|command| VerifyEntry {
                command: command.clone(),
                latest: runs
                    .iter()
                    .rev()
                    .find(|r| &r.command == command)
                    .map(|r| LatestRun {
                        passed: r.passed(),
                        actor: r.actor.clone(),
                        at: r.at.clone(),
                        run: r.clone(),
                    }),
            })
            .collect();
        sections.push(Section::Verify { commands });
    }

    // 2: the plan header.
    if let Some(plan) = &loaded.plan {
        sections.push(Section::Plan(PlanSection {
            id: plan.id.clone(),
            title: plan.title.clone(),
            version: loaded.version.as_ref().map(|v| v.version),
            goal: cap(&plan.goal, HEADER_CAP),
            constraints: Capped {
                text: plan.constraints.clone(),
                truncated: false,
            },
            non_goals: cap(&plan.non_goals, HEADER_CAP),
            success_criteria: cap(&plan.success_criteria, HEADER_CAP),
        }));
    }

    // 3: readiness, always.
    sections.push(Section::Readiness(view.readiness.clone()));

    // 4: direct upstreams.
    let direct: Vec<&ItemId> = snapshot.upstreams(id);
    let upstream: Vec<UpstreamEntry> = direct
        .iter()
        .filter_map(|up| {
            let up_item = snapshot.item(up)?;
            let up_view = loaded.eval.item(up)?;
            Some(UpstreamEntry {
                id: up_item.id.clone(),
                title: up_item.title.clone(),
                state: up_item.state,
                accepted: up_view.accepted,
                open_checks: up_view
                    .checks
                    .iter()
                    .filter(|c| !c.outcome.is_pass())
                    .cloned()
                    .collect(),
                latest_handoff: loaded
                    .notes
                    .iter()
                    .filter(|n| &n.item_id == *up && n.kind == NoteKind::Handoff)
                    .max_by_key(|n| n.id)
                    .cloned(),
                overrides: loaded
                    .notes
                    .iter()
                    .filter(|n| &n.item_id == *up && n.kind == NoteKind::Override)
                    .cloned()
                    .collect(),
                later_findings: later_findings_for(&loaded.notes, up),
            })
        })
        .collect();
    if !upstream.is_empty() {
        sections.push(Section::Upstream { items: upstream });
    }

    // 5 and 6: this item's notes, split into release handoffs and the rest.
    let (releases, others): (Vec<Note>, Vec<Note>) = loaded
        .notes
        .iter()
        .filter(|n| &n.item_id == id && !is_flag(n))
        .cloned()
        .partition(|n| n.kind == NoteKind::Handoff && n.subkind == Some(HandoffSubkind::Release));
    if !releases.is_empty() {
        sections.push(Section::ReleaseHandoffs { notes: releases });
    }
    if !others.is_empty() {
        sections.push(Section::Notes { notes: others });
    }

    // 7: pointers. Each item is listed at most once, in the first list
    // that claims it, and never if section 4 already shows it.
    let mut listed: BTreeSet<ItemId> = direct.iter().map(|i| (*i).clone()).collect();
    listed.insert(id.clone());
    let mut take = |ids: Vec<ItemId>| -> Vec<Pointer> {
        ids.into_iter()
            .filter(|i| listed.insert(i.clone()))
            .map(|i| pointer(&i))
            .collect()
    };
    let downstream = take(snapshot.dependents(id).into_iter().cloned().collect());
    let upstream_transitive = take(transitive_upstream(snapshot, id, &direct));
    let in_progress_independent = take(
        graph::independent(snapshot, id)
            .into_iter()
            .filter(|i| {
                snapshot
                    .item(i)
                    .is_some_and(|x| x.state == State::InProgress)
            })
            .collect(),
    );
    let siblings = take(siblings(snapshot, id));
    let pointers = Pointers {
        downstream,
        siblings,
        upstream_transitive,
        in_progress_independent,
    };
    if !pointers.is_empty() {
        sections.push(Section::Pointers(pointers));
    }

    Ok(Slice {
        id: id.clone(),
        project: snapshot.project.name.clone(),
        kind: item.kind,
        state: item.state,
        owner: item.owner.clone(),
        risk: item.risk,
        risk_reason: item.risk_reason.clone(),
        sections,
    })
}

/// Rejection and override notes: shown above the numbered sections.
fn is_flag(note: &Note) -> bool {
    matches!(note.kind, NoteKind::Rejection | NoteKind::Override)
}

fn note_order_key(note: &Note) -> (&str, i64) {
    (note.created_at.as_str(), note.id)
}

/// Finding notes on `item_id` recorded strictly after its latest `done`
/// handoff, in chronological order. Empty if there is no `done` handoff.
fn later_findings_for(notes: &[Note], item_id: &ItemId) -> Vec<Note> {
    let Some(latest_done) = notes
        .iter()
        .filter(|n| {
            &n.item_id == item_id
                && n.kind == NoteKind::Handoff
                && n.subkind == Some(HandoffSubkind::Done)
        })
        .max_by_key(|n| note_order_key(n))
    else {
        return Vec::new();
    };
    let done_key = note_order_key(latest_done);
    let mut findings: Vec<Note> = notes
        .iter()
        .filter(|n| {
            &n.item_id == item_id && n.kind == NoteKind::Finding && note_order_key(n) > done_key
        })
        .cloned()
        .collect();
    findings.sort_by(|a, b| note_order_key(a).cmp(&note_order_key(b)));
    findings
}

/// Everything upstream of `id` except its direct upstreams, sorted.
fn transitive_upstream(
    snapshot: &crate::derive::Snapshot,
    id: &ItemId,
    direct: &[&ItemId],
) -> Vec<ItemId> {
    let mut seen: BTreeSet<ItemId> = BTreeSet::new();
    let mut stack: Vec<ItemId> = direct.iter().map(|i| (*i).clone()).collect();
    while let Some(current) = stack.pop() {
        for up in snapshot.upstreams(&current) {
            if up != id && seen.insert(up.clone()) {
                stack.push(up.clone());
            }
        }
    }
    seen.into_iter().filter(|i| !direct.contains(&i)).collect()
}

/// The other items in `id`'s plan, in plan order.
fn siblings(snapshot: &crate::derive::Snapshot, id: &ItemId) -> Vec<ItemId> {
    let Some(slot) = snapshot.plan_of.get(id) else {
        return Vec::new();
    };
    let mut members: Vec<(i64, &ItemId)> = snapshot
        .plan_of
        .iter()
        .filter(|(other, s)| s.plan == slot.plan && *other != id)
        .map(|(other, s)| (s.ord, other))
        .collect();
    members.sort();
    members.into_iter().map(|(_, i)| i.clone()).collect()
}

// ------------------------------------------------------------ entry points

/// Run `f` in a deferred read transaction, so everything it reads comes
/// from the same moment. Nothing is written, so the transaction is always
/// committed, even when `f` fails.
fn read<T>(conn: &Connection, f: impl FnOnce(&Connection) -> Result<T, Error>) -> Result<T, Error> {
    conn.execute_batch("BEGIN DEFERRED")?;
    let result = f(conn);
    conn.execute_batch("COMMIT")?;
    result
}

/// `show <id>`: sections 1 to 7.
pub fn show(
    store: &Store,
    project: &Project,
    id: &ItemId,
    registry: &Registry,
    now: Timestamp,
) -> Result<ShowSlice, Error> {
    read(store.conn(), |conn| {
        let loaded = load::load(conn, project, id, registry, now, None)?;
        Ok(render_show(&build(&loaded, id)?, now))
    })
}

/// `prompt <id>`: the preamble, sections 1 to 7, and the protocol.
pub fn prompt(
    store: &Store,
    project: &Project,
    id: &ItemId,
    registry: &Registry,
    now: Timestamp,
) -> Result<Rendered, Error> {
    read(store.conn(), |conn| {
        let loaded = load::load(conn, project, id, registry, now, None)?;
        Ok(render_prompt(&build(&loaded, id)?, now))
    })
}

/// The prompt, read on a transaction the caller already holds (`claim`).
pub fn prompt_in_tx(
    conn: &Connection,
    project: &Project,
    id: &ItemId,
    registry: &Registry,
    now: Timestamp,
    git: &crate::derive::githeads::GitFacts,
) -> Result<Rendered, Error> {
    // No git probe: `claim` calls this inside its write transaction, with the
    // facts it took before the transaction opened, so the prompt matches what
    // `shogen prompt` printed.
    let loaded = load::load(conn, project, id, registry, now, Some(git))?;
    Ok(render_prompt(&build(&loaded, id)?, now))
}

/// `show <id> --independent`: every unfinished item with no dependency
/// path to or from `id`, so it can run alongside it. Accepted and cancelled
/// items are left out: there is nothing left to run. When `id` belongs to a
/// plan, only items in that same plan are included; standalone items keep
/// project-wide scope.
#[derive(Debug, Clone, Serialize)]
pub struct Independent {
    pub id: ItemId,
    pub items: Vec<IndependentEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct IndependentEntry {
    pub id: ItemId,
    pub title: String,
    pub state: State,
    pub wave: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<ItemId>,
}

pub fn independent(
    store: &Store,
    project: &Project,
    id: &ItemId,
    registry: &Registry,
    now: Timestamp,
) -> Result<Independent, Error> {
    let snapshot = crate::store::snapshot::load_snapshot(store.conn(), project)?;
    if snapshot.item(id).is_none() {
        return Err(Error::ItemNotFound { id: id.to_string() });
    }
    let eval = crate::derive::evaluate(&snapshot, registry, now);
    Ok(independent_for(&snapshot, &eval, id))
}

pub(crate) fn independent_for(
    snapshot: &crate::derive::Snapshot,
    eval: &crate::derive::Evaluation,
    id: &ItemId,
) -> Independent {
    let target_plan = snapshot.plan_of.get(id).map(|slot| &slot.plan);
    let waves = graph::waves(snapshot);
    let items = graph::independent(snapshot, id)
        .into_iter()
        .filter_map(|other| {
            let item = snapshot.item(&other)?;
            let accepted = eval.item(&other).is_some_and(|v| v.accepted);
            if accepted || item.state == State::Cancelled {
                return None;
            }
            let other_plan = snapshot.plan_of.get(&other).map(|slot| &slot.plan);
            if target_plan.is_some_and(|p| other_plan != Some(p)) {
                return None;
            }
            Some(IndependentEntry {
                title: item.title.clone(),
                state: item.state,
                wave: waves.get(&other).copied().unwrap_or(0),
                plan: other_plan.cloned(),
                id: other,
            })
        })
        .collect();
    Independent {
        id: id.clone(),
        items,
    }
}

#[cfg(test)]
mod tests;
