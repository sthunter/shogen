//! What the `verified` events say about an item's declared commands (T-25).
//!
//! `shogen verify <id>` writes one `verified` event per command it ran. The
//! snapshot loads their payloads without the output tail, so this module
//! sees what ran, where, and how it ended. Pure functions over a snapshot.

use serde::{Deserialize, Serialize};

use super::Snapshot;
use super::githeads::GitHead;
use crate::model::ItemId;

/// The event `shogen verify` writes, one per command run.
pub const VERIFIED_EVENT: &str = "verified";

/// One recorded run of a declared command. The `verified` payload is this,
/// plus `output` (the last 8 KB) and `output_truncated`, which the snapshot
/// leaves out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    /// The `events.id` of the record, so later runs sort after earlier ones.
    #[serde(skip)]
    pub event_id: i64,
    /// Who ran it (`events.actor`).
    #[serde(skip)]
    pub actor: String,
    /// When it was recorded (`events.created_at`).
    #[serde(skip)]
    pub at: String,
    /// The command as declared in the plan.
    pub command: String,
    /// `None` when it was killed (timeout or signal) or never started.
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub duration_ms: u64,
    /// The main repo root it ran in, as `git_head` records it.
    pub repo_path: String,
    /// HEAD when it started; `None` in a repo with no commits.
    pub head: Option<String>,
    /// The tree was clean before and after the run, and HEAD didn't move.
    pub clean: bool,
    /// Why the command couldn't be started, when it couldn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Run {
    /// Exited 0, on its own, within the time limit.
    pub fn passed(&self) -> bool {
        self.exit_code == Some(0) && !self.timed_out && self.error.is_none()
    }

    /// Whether this run is evidence for a done at `done`: the same repo and
    /// HEAD, on a clean tree.
    pub fn counts_for(&self, done: &GitHead) -> bool {
        self.clean && self.repo_path == done.repo_path && self.head.as_deref() == Some(&done.head)
    }

    /// How it ended, in a few words: "exit 0", "timed out", ...
    pub fn outcome_text(&self) -> String {
        if let Some(error) = &self.error {
            return format!("could not start: {error}");
        }
        if self.timed_out {
            return "timed out".to_string();
        }
        match self.exit_code {
            Some(code) => format!("exit {code}"),
            None => "killed by a signal".to_string(),
        }
    }
}

/// Every recorded run on `id`, oldest first.
pub fn runs(snapshot: &Snapshot, id: &ItemId) -> Vec<Run> {
    snapshot
        .events_for(id)
        .filter(|e| e.kind == VERIFIED_EVENT)
        .filter_map(|e| {
            let mut run: Run = serde_json::from_value(e.payload.clone()).ok()?;
            run.event_id = e.id;
            run.actor = e.actor.clone();
            run.at = e.created_at.clone();
            Some(run)
        })
        .collect()
}

/// The latest run of `command` on `id`, wherever it ran.
pub fn latest(snapshot: &Snapshot, id: &ItemId, command: &str) -> Option<Run> {
    runs(snapshot, id)
        .into_iter()
        .rev()
        .find(|r| r.command == command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::derive::fixture::{Fx, id};
    use serde_json::json;

    #[test]
    fn runs_read_the_payload_and_skip_bad_ones() {
        let snap = Fx::new()
            .item("T-1", |_| {})
            .event(
                "T-1",
                VERIFIED_EVENT,
                json!({"command": "cargo test", "exit_code": 0, "timed_out": false,
                       "duration_ms": 5, "repo_path": "/r", "head": "abc", "clean": true}),
            )
            .event("T-1", VERIFIED_EVENT, json!({"command": "broken"}))
            .event(
                "T-1",
                VERIFIED_EVENT,
                json!({"command": "cargo test", "exit_code": null, "timed_out": true,
                       "duration_ms": 9, "repo_path": "/r", "head": "abc", "clean": true}),
            )
            .build();
        let all = runs(&snap, &id("T-1"));
        assert_eq!(all.len(), 2);
        assert!(all[0].passed());
        let last = latest(&snap, &id("T-1"), "cargo test").unwrap();
        assert!(!last.passed());
        assert_eq!(last.outcome_text(), "timed out");
        assert!(latest(&snap, &id("T-1"), "other").is_none());
    }
}
