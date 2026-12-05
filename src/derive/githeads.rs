//! What the `git_head` events say about an item (5.7 item 5), and the
//! read-time git facts the `merged` check reads.
//!
//! `claim` and `done` each write one `git_head` event when the project has a
//! repo. Nothing is stored on the item: the item's `base_head` is its first
//! claim's HEAD (so a release and reclaim, or a reopen, keeps it), a
//! session's `claim_head` is the HEAD at that claim, and the done HEAD is the
//! latest done record. Everything here is a pure function over a snapshot.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::Snapshot;
use crate::model::{Item, ItemId};

/// The event `claim` and `done` write next to their own event.
pub const GIT_HEAD_EVENT: &str = "git_head";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Claim,
    Done,
}

/// One recorded HEAD.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct GitHead {
    /// The `events.id` of the record, so later records sort after earlier ones.
    #[serde(default)]
    pub event_id: i64,
    pub phase: Phase,
    /// The repo's label in the project (`repo_id`).
    pub repo: String,
    /// The main repo root the HEAD was read from.
    pub repo_path: String,
    pub head: String,
    /// Whether the tree was clean (always true at claim: it isn't checked).
    #[serde(default = "yes")]
    pub clean: bool,
    /// The reason `done --allow-dirty` was given, when it was needed.
    #[serde(default)]
    pub allow_dirty_reason: Option<String>,
}

fn yes() -> bool {
    true
}

/// The first 8 characters of a commit hash, for text.
pub fn short(head: &str) -> &str {
    head.get(..8).unwrap_or(head)
}

/// Every `git_head` record on `id`, oldest first.
pub fn records(snapshot: &Snapshot, id: &ItemId) -> Vec<GitHead> {
    snapshot
        .events_for(id)
        .filter(|e| e.kind == GIT_HEAD_EVENT)
        .filter_map(|e| {
            let mut head: GitHead = serde_json::from_value(e.payload.clone()).ok()?;
            head.event_id = e.id;
            Some(head)
        })
        .collect()
}

/// An item's recorded commit range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemGit {
    /// HEAD at the item's first claim.
    pub base: GitHead,
    /// HEAD at the latest claim.
    pub claim: GitHead,
    /// HEAD at the latest done, if it has been done since that claim.
    pub done: Option<GitHead>,
}

impl ItemGit {
    /// Whether the latest session started somewhere other than the item's
    /// first claim: the item was released or reopened and claimed again.
    pub fn is_reclaimed(&self) -> bool {
        self.claim.event_id != self.base.event_id
    }
}

/// `None` when the item has no claim record: no repo, or claimed before
/// Shogen recorded HEADs.
pub fn item_git(snapshot: &Snapshot, id: &ItemId) -> Option<ItemGit> {
    let all = records(snapshot, id);
    let base = all.iter().find(|r| r.phase == Phase::Claim)?.clone();
    let claim = all.iter().rev().find(|r| r.phase == Phase::Claim)?.clone();
    // A done record only counts if it is newer than the latest claim: after
    // a reopen and reclaim, the old done HEAD belongs to the earlier session.
    let done = all
        .iter()
        .rev()
        .find(|r| r.phase == Phase::Done && r.event_id > claim.event_id)
        .cloned();
    Some(ItemGit { base, claim, done })
}

/// The branch an item's `merged` check looks at: its plan's `merge_target`,
/// default `main`.
pub fn merge_target(snapshot: &Snapshot, item: &Item) -> String {
    snapshot
        .plan_of
        .get(&item.id)
        .and_then(|slot| snapshot.plans.get(&slot.plan))
        .and_then(|plan| plan.merge_target.clone())
        .unwrap_or_else(|| "main".to_string())
}

// ------------------------------------------------------------ merged facts

/// What a read-time `merge-base --is-ancestor` said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Merged {
    Yes,
    No,
    /// Git couldn't tell (target missing, repo gone); the text says why.
    Unknown(String),
}

/// What was asked: this commit, in this repo, against this target branch.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct MergedKey {
    pub repo_path: String,
    pub head: String,
    pub target: String,
}

/// Git answers for the snapshot, gathered once per command when the
/// snapshot is loaded (`project::git::probe_merged`). The checks only read it.
#[derive(Debug, Clone, Default)]
pub struct GitFacts {
    pub merged: BTreeMap<MergedKey, Merged>,
}
