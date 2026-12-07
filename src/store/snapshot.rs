//! Loading a project snapshot for derived state, in one read transaction so
//! the parts are consistent with each other.

use std::collections::BTreeMap;

use rusqlite::{Connection, params, params_from_iter};
use serde_json::Value;

use crate::derive::githeads::GitFacts;
use crate::derive::{Event, PlanSlot, Snapshot};
use crate::error::Error;
use crate::model::{ItemId, Named, Plan, PlanStatus, Project};
use crate::store::items;

/// Event kinds whose payloads derived state reads. Every other event is
/// still loaded (its id, subject, kind, actor and time matter for ordering
/// and ages), but with an empty payload, so heavy payloads such as claim
/// slices (T-7) never get read. A package whose check needs a payload adds
/// its kind here, and keeps large text out of it: `verified` payloads are
/// loaded without their `output` (T-25).
pub const PAYLOAD_KINDS: &[&str] = &[
    "check_waived",
    "dep_waived",
    "approved",
    "verified",
    "revision_pending",
    "git_head",
];

fn corrupt(e: Error) -> Error {
    Error::StoreCorrupt {
        message: e.to_string(),
    }
}

fn parse_id(text: &str) -> Result<ItemId, Error> {
    ItemId::parse(text).map_err(corrupt)
}

/// Everything derived state needs for `project`. Opens a deferred read
/// transaction so all reads come from the same moment.
pub fn load_snapshot(conn: &Connection, project: &Project) -> Result<Snapshot, Error> {
    // A deferred transaction: reads only, but all from the same moment.
    conn.execute_batch("BEGIN DEFERRED")?;
    let result = load(conn, project);
    // Nothing was written, so ending the transaction cannot lose anything.
    conn.execute_batch("COMMIT")?;
    let mut snapshot = result?;
    // The one place derived state reads git: ask once, here, after the read
    // transaction has ended, so every check after this is a pure function of
    // the snapshot. Never inside a write transaction (below): git must not
    // run while the store's write lock is held.
    snapshot.git = crate::project::git::probe_merged(&snapshot);
    Ok(snapshot)
}

/// Git answers for `project`, taken outside any write transaction. A verb
/// that writes calls this first, then passes the result to
/// [`load_snapshot_in_tx`], so git never runs under the store's write lock.
pub fn probe_git(conn: &Connection, project: &Project) -> Result<GitFacts, Error> {
    Ok(load_snapshot(conn, project)?.git)
}

/// Same as [`load_snapshot`], for callers that already hold an open
/// transaction (e.g. `claim` inside `Store::write`). It makes no git call:
/// the caller passes the facts it took earlier with [`probe_git`].
pub fn load_snapshot_in_tx(
    conn: &Connection,
    project: &Project,
    git: &GitFacts,
) -> Result<Snapshot, Error> {
    let mut snapshot = load(conn, project)?;
    snapshot.git = git.clone();
    Ok(snapshot)
}

fn load(conn: &Connection, project: &Project) -> Result<Snapshot, Error> {
    let items = items::all_items(conn, project.id)?
        .into_iter()
        .map(|item| (item.id.clone(), item))
        .collect();

    let mut depends = Vec::new();
    let mut plan_of = BTreeMap::new();
    let mut from_of = BTreeMap::new();
    let mut stmt = conn.prepare(
        "SELECT from_id, to_id, type, json_extract(attrs, '$.ord'),
                json_extract(attrs, '$.orphaned') FROM edges
         WHERE project_id = ?1 ORDER BY from_id, to_id",
    )?;
    let rows = stmt.query_map([project.id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<i64>>(3)?,
            r.get::<_, Option<u32>>(4)?,
        ))
    })?;
    for row in rows {
        let (from, to, ty, ord, orphaned) = row?;
        let (from, to) = (parse_id(&from)?, parse_id(&to)?);
        match ty.as_str() {
            "depends" => depends.push((from, to)),
            "plan" => {
                plan_of.insert(
                    from,
                    PlanSlot {
                        plan: to,
                        ord: ord.unwrap_or(0),
                        orphaned,
                    },
                );
            }
            "from" => {
                from_of.insert(from, to);
            }
            other => {
                return Err(Error::StoreCorrupt {
                    message: format!("unknown edge type {other:?}"),
                });
            }
        }
    }

    Ok(Snapshot {
        project: project.clone(),
        items,
        depends,
        plan_of,
        from_of,
        plans: load_plans(conn, project.id)?,
        events: load_events(conn, project.id)?,
        git: GitFacts::default(),
    })
}

fn load_plans(conn: &Connection, project_id: i64) -> Result<BTreeMap<ItemId, Plan>, Error> {
    let mut stmt = conn.prepare(
        "SELECT id, title, status, checks, merge_target FROM plans WHERE project_id = ?1",
    )?;
    let rows = stmt.query_map(params![project_id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, Option<String>>(4)?,
        ))
    })?;
    let mut plans = BTreeMap::new();
    for row in rows {
        let (id, title, status, checks, merge_target) = row?;
        let id = parse_id(&id)?;
        let status = PlanStatus::parse(&status).map_err(corrupt)?;
        let checks: Vec<String> =
            serde_json::from_str(&checks).map_err(|e| Error::StoreCorrupt {
                message: format!("checks of {id}: {e}"),
            })?;
        plans.insert(
            id.clone(),
            Plan {
                id,
                title,
                status,
                checks,
                merge_target,
            },
        );
    }
    Ok(plans)
}

fn load_events(conn: &Connection, project_id: i64) -> Result<Vec<Event>, Error> {
    // `?2, ?3, ...`: one placeholder per payload kind.
    let placeholders: Vec<String> = (0..PAYLOAD_KINDS.len())
        .map(|i| format!("?{}", i + 2))
        .collect();
    let sql = format!(
        "SELECT id, subject_id, kind, actor,
                CASE WHEN kind = 'verified' THEN json_remove(payload, '$.output')
                     WHEN kind IN ({}) THEN payload ELSE '{{}}' END,
                created_at
         FROM events WHERE project_id = ?1 ORDER BY id",
        placeholders.join(", ")
    );
    let mut values: Vec<rusqlite::types::Value> = vec![project_id.into()];
    values.extend(PAYLOAD_KINDS.iter().map(|k| k.to_string().into()));

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(values), |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
        ))
    })?;
    let mut events = Vec::new();
    for row in rows {
        let (id, subject, kind, actor, payload, created_at) = row?;
        let payload: Value = serde_json::from_str(&payload).map_err(|e| Error::StoreCorrupt {
            message: format!("payload of event {id}: {e}"),
        })?;
        events.push(Event {
            id,
            subject: subject.as_deref().map(parse_id).transpose()?,
            kind,
            actor,
            payload,
            created_at,
        });
    }
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ProjectName;
    use crate::project::create_project;
    use crate::store::Store;
    use tempfile::TempDir;

    #[test]
    fn loads_every_part_and_stubs_unlisted_payloads() {
        let dir = TempDir::new().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let project = create_project(&mut store, &ProjectName::parse("a").unwrap(), "t")
            .unwrap()
            .value;
        let other = create_project(&mut store, &ProjectName::parse("b").unwrap(), "t")
            .unwrap()
            .value;
        let pid = project.id;
        store
            .conn()
            .execute_batch(&format!(
                "INSERT INTO plans (project_id, id, title, status, checks, created_at, updated_at)
                 VALUES ({pid}, 'PLAN-2', 'Plan', 'active', '[\"operator\"]', 't', 't');
                 INSERT INTO items (project_id, id, kind, title, state, triage, created_at, updated_at)
                 VALUES ({pid}, 'T-1', 'task', 'one', 'done', 'ready', 't', 't'),
                        ({pid}, 'T-2', 'task', 'two', 'open', 'ready', 't', 't'),
                        ({}, 'T-9', 'task', 'other project', 'open', 'ready', 't', 't');
                 INSERT INTO edges (project_id, from_id, to_id, type, attrs, created_at)
                 VALUES ({pid}, 'T-2', 'T-1', 'depends', '{{}}', 't'),
                        ({pid}, 'T-2', 'PLAN-2', 'plan', '{{\"ord\":4}}', 't');
                 INSERT INTO events (project_id, subject_id, kind, actor, payload, created_at)
                 VALUES ({pid}, 'T-1', 'claimed', 'a', '{{\"slice\":\"big\"}}', 't1'),
                        ({pid}, 'T-1', 'check_waived', 'operator', '{{\"check\":\"x\",\"reason\":\"r\"}}', 't2'),
                        ({pid}, NULL, 'repo_added', 'operator', '{{\"path\":\"/x\"}}', 't3');",
                other.id
            ))
            .unwrap();

        let snap = load_snapshot(store.conn(), &project).unwrap();
        let id = |s: &str| ItemId::parse(s).unwrap();
        assert_eq!(
            snap.items
                .keys()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            ["T-1", "T-2"]
        );
        assert_eq!(snap.depends, [(id("T-2"), id("T-1"))]);
        assert_eq!(
            snap.plan_of.get(&id("T-2")),
            Some(&PlanSlot {
                plan: id("PLAN-2"),
                ord: 4,
                orphaned: None,
            })
        );
        let plan = snap.plans.get(&id("PLAN-2")).unwrap();
        assert_eq!(
            (plan.status, plan.checks.clone()),
            (PlanStatus::Active, vec!["operator".to_string()])
        );

        // The project's own events (creation included), oldest first, with
        // every column; only listed kinds keep their payload.
        let mine: Vec<&Event> = snap.events.iter().filter(|e| e.subject.is_some()).collect();
        assert_eq!(mine.len(), 2);
        assert_eq!(mine[0].kind, "claimed");
        assert_eq!(mine[0].actor, "a");
        assert_eq!(mine[0].created_at, "t1");
        assert_eq!(mine[0].payload, serde_json::json!({}));
        assert_eq!(mine[1].payload["reason"], "r");
        assert!(mine[0].id < mine[1].id);
        let last = snap.events.last().unwrap();
        assert_eq!(
            (last.subject.as_ref(), last.kind.as_str()),
            (None, "repo_added")
        );
        assert_eq!(last.payload, serde_json::json!({}));
        assert!(snap.events.windows(2).all(|w| w[0].id < w[1].id));
    }
}
