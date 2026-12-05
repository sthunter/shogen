//! Everything the slice needs from the store, read on a connection whose
//! transaction the caller manages (a deferred read for `show` and `prompt`,
//! the open `BEGIN IMMEDIATE` for `claim`).

use jiff::Timestamp;
use rusqlite::Connection;

use crate::derive::checks::Registry;
use crate::derive::githeads::GitFacts;
use crate::derive::{Evaluation, Snapshot, evaluate};
use crate::error::Error;
use crate::model::{ItemId, Note, PlanRecord, PlanVersion, Project};
use crate::store::{notes, plans, snapshot};

/// The data [`super::build`] reads. Owned, so building borrows nothing from
/// the store.
#[derive(Debug, Clone)]
pub struct Loaded {
    pub snapshot: Snapshot,
    pub eval: Evaluation,
    /// Notes on the item and on its direct upstreams, oldest first.
    pub notes: Vec<Note>,
    /// The item's plan, if it has one, and that plan's latest version.
    pub plan: Option<PlanRecord>,
    pub version: Option<PlanVersion>,
}

pub fn load(
    conn: &Connection,
    project: &Project,
    id: &ItemId,
    registry: &Registry,
    now: Timestamp,
    git: Option<&GitFacts>,
) -> Result<Loaded, Error> {
    // Never `load_snapshot` here: it opens its own transaction, and the
    // caller already holds one.
    // Read paths (`show`, `prompt`) pass None and ask git whether done items
    // are merged. `claim` holds the write lock, so it passes the facts it took
    // before the transaction opened and spawns nothing.
    let snapshot = match git {
        Some(facts) => snapshot::load_snapshot_in_tx(conn, project, facts)?,
        None => {
            let mut snapshot = snapshot::load_snapshot_in_tx(conn, project, &GitFacts::default())?;
            snapshot.git = crate::project::git::probe_merged(&snapshot);
            snapshot
        }
    };
    if snapshot.item(id).is_none() {
        return Err(Error::ItemNotFound { id: id.to_string() });
    }
    let eval = evaluate(&snapshot, registry, now);

    let mut wanted: Vec<ItemId> = vec![id.clone()];
    wanted.extend(snapshot.upstreams(id).into_iter().cloned());
    let notes = notes::notes_for_items(conn, project.id, &wanted)?;

    let (plan, version) = match snapshot.plan_of.get(id) {
        Some(slot) => (
            plans::find_plan(conn, project.id, &slot.plan)?,
            plans::latest_version(conn, project.id, &slot.plan)?,
        ),
        None => (None, None),
    };

    Ok(Loaded {
        snapshot,
        eval,
        notes,
        plan,
        version,
    })
}
