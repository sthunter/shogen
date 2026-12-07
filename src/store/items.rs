//! SQL for items and the per-project ID counters.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::error::Error;
use crate::model::{
    Item, ItemId, ItemKind, ModelClass, Named, NewItem, Prefix, Risk, State, Triage,
};

const ITEM_COLS: &str = "id, kind, title, summary, spec, criteria, state, triage, checks, \
    risk, risk_reason, track, model_class, owner, claimed_at, source_plan_version, \
    created_at, updated_at, verify";

/// An `items` row exactly as SQLite returns it. Turning the text columns into
/// enums can fail on a damaged store, so that happens in `into_item`, where
/// we can return our own `Error`, instead of inside rusqlite's row callback.
struct RawItem {
    id: String,
    kind: String,
    title: String,
    summary: Option<String>,
    spec: String,
    criteria: String,
    state: String,
    triage: String,
    checks: String,
    risk: Option<String>,
    risk_reason: Option<String>,
    track: Option<String>,
    model_class: Option<String>,
    owner: Option<String>,
    claimed_at: Option<String>,
    source_plan_version: Option<i64>,
    created_at: String,
    updated_at: String,
    verify: String,
}

fn raw_item(row: &Row<'_>) -> rusqlite::Result<RawItem> {
    Ok(RawItem {
        id: row.get(0)?,
        kind: row.get(1)?,
        title: row.get(2)?,
        summary: row.get(3)?,
        spec: row.get(4)?,
        criteria: row.get(5)?,
        state: row.get(6)?,
        triage: row.get(7)?,
        checks: row.get(8)?,
        risk: row.get(9)?,
        risk_reason: row.get(10)?,
        track: row.get(11)?,
        model_class: row.get(12)?,
        owner: row.get(13)?,
        claimed_at: row.get(14)?,
        source_plan_version: row.get(15)?,
        created_at: row.get(16)?,
        updated_at: row.get(17)?,
        verify: row.get(18)?,
    })
}

/// Parse a stored name, reporting a bad value as store corruption (the
/// user didn't type it).
fn stored<T: Named>(text: &str) -> Result<T, Error> {
    T::parse(text).map_err(|e| Error::StoreCorrupt {
        message: e.to_string(),
    })
}

impl RawItem {
    fn into_item(self) -> Result<Item, Error> {
        let id = ItemId::parse(&self.id).map_err(|e| Error::StoreCorrupt {
            message: e.to_string(),
        })?;
        let checks: Vec<String> =
            serde_json::from_str(&self.checks).map_err(|e| Error::StoreCorrupt {
                message: format!("checks of {id}: {e}"),
            })?;
        let verify: Vec<String> =
            serde_json::from_str(&self.verify).map_err(|e| Error::StoreCorrupt {
                message: format!("verify of {id}: {e}"),
            })?;
        let model_class = match self.model_class {
            Some(text) => Some(stored::<ModelClass>(&text)?),
            None => None,
        };
        let risk = match self.risk {
            Some(text) => Some(stored::<Risk>(&text)?),
            None => None,
        };
        Ok(Item {
            id,
            kind: stored::<ItemKind>(&self.kind)?,
            title: self.title,
            summary: self.summary,
            spec: self.spec,
            criteria: self.criteria,
            state: stored::<State>(&self.state)?,
            triage: stored::<Triage>(&self.triage)?,
            checks,
            verify,
            risk,
            risk_reason: self.risk_reason,
            track: self.track,
            model_class,
            owner: self.owner,
            claimed_at: self.claimed_at,
            source_plan_version: self.source_plan_version,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

pub fn find_item(conn: &Connection, project_id: i64, id: &ItemId) -> Result<Option<Item>, Error> {
    let raw = conn
        .query_row(
            &format!("SELECT {ITEM_COLS} FROM items WHERE project_id = ?1 AND id = ?2"),
            params![project_id, id.to_string()],
            raw_item,
        )
        .optional()?;
    raw.map(RawItem::into_item).transpose()
}

/// Every item in the project, sorted by ID (`T-2` before `T-10`).
pub fn all_items(conn: &Connection, project_id: i64) -> Result<Vec<Item>, Error> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {ITEM_COLS} FROM items WHERE project_id = ?1"
    ))?;
    let rows = stmt.query_map([project_id], raw_item)?;
    let mut items = Vec::new();
    for raw in rows {
        items.push(raw?.into_item()?);
    }
    items.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(items)
}

pub fn plan_exists(conn: &Connection, project_id: i64, id: &ItemId) -> Result<bool, Error> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM plans WHERE project_id = ?1 AND id = ?2",
            params![project_id, id.to_string()],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// The counter value that follows `num`. A number at the top of the range
/// has no successor, so that is a validation error rather than an overflow.
fn number_after(num: u32) -> Result<u32, Error> {
    num.checked_add(1).ok_or_else(|| Error::InvalidValue {
        field: "id".to_string(),
        message: format!("{num} is the largest ID number, so no later one can be allocated"),
    })
}

/// Take the next number for `prefix` in this project and return it as an ID.
/// Counters are per project and per prefix, and start at 1.
pub fn allocate_id(conn: &Connection, project_id: i64, prefix: Prefix) -> Result<ItemId, Error> {
    conn.execute(
        "INSERT OR IGNORE INTO id_counters (project_id, prefix, next) VALUES (?1, ?2, 1)",
        params![project_id, prefix.as_str()],
    )?;
    let num: u32 = conn.query_row(
        "SELECT next FROM id_counters WHERE project_id = ?1 AND prefix = ?2",
        params![project_id, prefix.as_str()],
        |r| r.get(0),
    )?;
    conn.execute(
        "UPDATE id_counters SET next = ?3 WHERE project_id = ?1 AND prefix = ?2",
        params![project_id, prefix.as_str(), number_after(num)?],
    )?;
    Ok(ItemId::new(prefix, num))
}

/// Make sure the next allocated number for this ID's prefix is past it.
/// Never lowers the counter.
pub fn bump_counter_past(conn: &Connection, project_id: i64, id: &ItemId) -> Result<(), Error> {
    conn.execute(
        "INSERT OR IGNORE INTO id_counters (project_id, prefix, next) VALUES (?1, ?2, 1)",
        params![project_id, id.prefix.as_str()],
    )?;
    conn.execute(
        "UPDATE id_counters SET next = MAX(next, ?3) WHERE project_id = ?1 AND prefix = ?2",
        params![project_id, id.prefix.as_str(), number_after(id.num)?],
    )?;
    Ok(())
}

/// Insert a new `open` item under `id`. Works for an allocated ID and for a
/// literal one (plan import): either way the counter ends up past it.
pub fn insert_item(
    conn: &Connection,
    project_id: i64,
    id: &ItemId,
    new: &NewItem,
    now: &str,
) -> Result<Item, Error> {
    let checks = serde_json::to_string(&new.checks)?;
    let verify = serde_json::to_string(&new.verify)?;
    conn.execute(
        "INSERT INTO items (project_id, id, kind, title, summary, spec, criteria, state,
            triage, checks, track, model_class, risk, risk_reason, source_plan_version,
            created_at, updated_at, verify)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'open', ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?15,
            ?16)",
        params![
            project_id,
            id.to_string(),
            new.kind.as_str(),
            new.title,
            new.summary,
            new.spec,
            new.criteria,
            new.triage.as_str(),
            checks,
            new.track,
            new.model_class.map(ModelClass::as_str),
            new.risk.map(Risk::as_str),
            new.risk_reason,
            new.source_plan_version,
            now,
            verify,
        ],
    )?;
    bump_counter_past(conn, project_id, id)?;
    find_item(conn, project_id, id)?.ok_or_else(|| Error::StoreCorrupt {
        message: format!("{id} vanished after insert"),
    })
}

/// Write back the fields `edit` can change, and bump `updated_at`.
pub fn update_item(
    conn: &Connection,
    project_id: i64,
    item: &Item,
    now: &str,
) -> Result<(), Error> {
    conn.execute(
        "UPDATE items SET title = ?3, summary = ?4, spec = ?5, criteria = ?6, track = ?7,
            model_class = ?8, updated_at = ?9
         WHERE project_id = ?1 AND id = ?2",
        params![
            project_id,
            item.id.to_string(),
            item.title,
            item.summary,
            item.spec,
            item.criteria,
            item.track,
            item.model_class.map(ModelClass::as_str),
            now,
        ],
    )?;
    Ok(())
}

/// Write back every field a plan owns (re-import of an open item), the plan
/// version it now comes from, and bump `updated_at`. Never touches state,
/// triage, owner or claim.
pub fn update_from_plan(
    conn: &Connection,
    project_id: i64,
    item: &Item,
    now: &str,
) -> Result<(), Error> {
    conn.execute(
        "UPDATE items SET title = ?3, summary = ?4, spec = ?5, criteria = ?6, checks = ?7,
            risk = ?8, risk_reason = ?9, track = ?10, model_class = ?11,
            source_plan_version = ?12, updated_at = ?13, verify = ?14
         WHERE project_id = ?1 AND id = ?2",
        params![
            project_id,
            item.id.to_string(),
            item.title,
            item.summary,
            item.spec,
            item.criteria,
            serde_json::to_string(&item.checks)?,
            item.risk.map(Risk::as_str),
            item.risk_reason,
            item.track,
            item.model_class.map(ModelClass::as_str),
            item.source_plan_version,
            now,
            serde_json::to_string(&item.verify)?,
        ],
    )?;
    Ok(())
}

/// Record that an item matches plan `version` (re-import, no field changed).
/// Its content is unchanged, so `updated_at` is left alone.
pub fn set_source_version(
    conn: &Connection,
    project_id: i64,
    id: &ItemId,
    version: i64,
) -> Result<(), Error> {
    conn.execute(
        "UPDATE items SET source_plan_version = ?3 WHERE project_id = ?1 AND id = ?2",
        params![project_id, id.to_string(), version],
    )?;
    Ok(())
}

/// Which plan each item belongs to (at most one, per the schema).
pub fn plan_of_items(conn: &Connection, project_id: i64) -> Result<HashMap<ItemId, ItemId>, Error> {
    let mut stmt =
        conn.prepare("SELECT from_id, to_id FROM edges WHERE project_id = ?1 AND type = 'plan'")?;
    let rows = stmt.query_map([project_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut out = HashMap::new();
    for row in rows {
        let (from, to) = row?;
        let parse = |s: &str| {
            ItemId::parse(s).map_err(|e| Error::StoreCorrupt {
                message: e.to_string(),
            })
        };
        out.insert(parse(&from)?, parse(&to)?);
    }
    Ok(out)
}

/// Transition an `open` item to `in_progress`, setting `owner` and `claimed_at`.
/// Returns `true` if the row matched `state = 'open'` and was updated.
pub fn claim_item(
    conn: &Connection,
    project_id: i64,
    id: &ItemId,
    owner: &str,
    now: &str,
) -> Result<bool, Error> {
    let changed = conn.execute(
        "UPDATE items SET state = 'in_progress', owner = ?3, claimed_at = ?4, updated_at = ?4
         WHERE project_id = ?1 AND id = ?2 AND state = 'open'",
        params![project_id, id.to_string(), owner, now],
    )?;
    Ok(changed == 1)
}

/// Return an `in_progress` item to `open` and clear its `owner` and `claimed_at`.
pub fn release_item(
    conn: &Connection,
    project_id: i64,
    id: &ItemId,
    now: &str,
) -> Result<bool, Error> {
    let changed = conn.execute(
        "UPDATE items SET state = 'open', owner = NULL, claimed_at = NULL, updated_at = ?3
         WHERE project_id = ?1 AND id = ?2 AND state = 'in_progress'",
        params![project_id, id.to_string(), now],
    )?;
    Ok(changed == 1)
}

/// Mark an `in_progress` item `done`, keeping `owner` and `claimed_at`.
pub fn complete_item(
    conn: &Connection,
    project_id: i64,
    id: &ItemId,
    now: &str,
) -> Result<bool, Error> {
    let changed = conn.execute(
        "UPDATE items SET state = 'done', updated_at = ?3
         WHERE project_id = ?1 AND id = ?2 AND state = 'in_progress'",
        params![project_id, id.to_string(), now],
    )?;
    Ok(changed == 1)
}

/// Return a `done` item to `open`, clearing its claim (an open item has none).
pub fn reopen_item(
    conn: &Connection,
    project_id: i64,
    id: &ItemId,
    now: &str,
) -> Result<bool, Error> {
    let changed = conn.execute(
        "UPDATE items SET state = 'open', owner = NULL, claimed_at = NULL, updated_at = ?3
         WHERE project_id = ?1 AND id = ?2 AND state = 'done'",
        params![project_id, id.to_string(), now],
    )?;
    Ok(changed == 1)
}

/// Mark an `open` or `in_progress` item `done`, keeping any claim.
pub fn close_item(
    conn: &Connection,
    project_id: i64,
    id: &ItemId,
    now: &str,
) -> Result<bool, Error> {
    let changed = conn.execute(
        "UPDATE items SET state = 'done', updated_at = ?3
         WHERE project_id = ?1 AND id = ?2 AND state IN ('open', 'in_progress')",
        params![project_id, id.to_string(), now],
    )?;
    Ok(changed == 1)
}

/// Change an `open` item's `triage`, leaving `state` alone.
pub fn set_triage(
    conn: &Connection,
    project_id: i64,
    id: &ItemId,
    triage: Triage,
    now: &str,
) -> Result<bool, Error> {
    let changed = conn.execute(
        "UPDATE items SET triage = ?3, updated_at = ?4
         WHERE project_id = ?1 AND id = ?2 AND state = 'open'",
        params![project_id, id.to_string(), triage.as_str(), now],
    )?;
    Ok(changed == 1)
}

/// Mark a non-cancelled item `cancelled`.
pub fn cancel_item(
    conn: &Connection,
    project_id: i64,
    id: &ItemId,
    now: &str,
) -> Result<bool, Error> {
    let changed = conn.execute(
        "UPDATE items SET state = 'cancelled', updated_at = ?3
         WHERE project_id = ?1 AND id = ?2 AND state != 'cancelled'",
        params![project_id, id.to_string(), now],
    )?;
    Ok(changed == 1)
}

/// If `id` belongs to an `active` plan, return that plan's ID.
pub fn active_plan_of_item(
    conn: &Connection,
    project_id: i64,
    id: &ItemId,
) -> Result<Option<ItemId>, Error> {
    let plan: Option<String> = conn
        .query_row(
            "SELECT p.id
             FROM edges e
             JOIN plans p ON p.project_id = e.project_id AND p.id = e.to_id
             WHERE e.project_id = ?1 AND e.from_id = ?2 AND e.type = 'plan' AND p.status = 'active'",
            params![project_id, id.to_string()],
            |r| r.get(0),
        )
        .optional()?;
    plan.as_deref()
        .map(|s| {
            ItemId::parse(s).map_err(|e| Error::StoreCorrupt {
                message: e.to_string(),
            })
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ProjectName;
    use crate::model::time;
    use crate::project::create_project;
    use crate::store::Store;
    use tempfile::TempDir;

    fn store_with_projects(names: &[&str]) -> (TempDir, Store, Vec<i64>) {
        let dir = TempDir::new().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let mut ids = Vec::new();
        for name in names {
            let p = create_project(&mut store, &ProjectName::parse(name).unwrap(), "t").unwrap();
            ids.push(p.value.id);
        }
        (dir, store, ids)
    }

    fn id(s: &str) -> ItemId {
        ItemId::parse(s).unwrap()
    }

    #[test]
    fn ids_allocate_per_project_and_prefix() {
        let (_dir, store, pids) = store_with_projects(&["a", "b"]);
        let conn = store.conn();
        let (a, b) = (pids[0], pids[1]);
        let got: Vec<String> = [
            (a, Prefix::T),
            (a, Prefix::T),
            (a, Prefix::Op),
            (b, Prefix::T),
            (a, Prefix::T),
            (a, Prefix::Plan),
        ]
        .iter()
        .map(|(p, prefix)| allocate_id(conn, *p, *prefix).unwrap().to_string())
        .collect();
        assert_eq!(got, ["T-1", "T-2", "OP-1", "T-1", "T-3", "PLAN-1"]);
    }

    #[test]
    fn literal_id_bumps_the_counter_past_it() {
        let (_dir, store, pids) = store_with_projects(&["a"]);
        let conn = store.conn();
        let now = time::now();
        let new = NewItem::new(ItemKind::Task, "imported");

        insert_item(conn, pids[0], &id("T-40"), &new, &now).unwrap();
        assert_eq!(allocate_id(conn, pids[0], Prefix::T).unwrap(), id("T-41"));

        // A smaller literal ID never lowers the counter.
        insert_item(conn, pids[0], &id("T-5"), &new, &now).unwrap();
        assert_eq!(allocate_id(conn, pids[0], Prefix::T).unwrap(), id("T-42"));

        // Other prefixes are untouched.
        assert_eq!(allocate_id(conn, pids[0], Prefix::Op).unwrap(), id("OP-1"));
    }

    #[test]
    fn the_largest_id_number_is_rejected_not_wrapped() {
        let (_dir, store, pids) = store_with_projects(&["a"]);
        let conn = store.conn();
        let now = time::now();
        let new = NewItem::new(ItemKind::Task, "huge");

        let err = insert_item(conn, pids[0], &id("T-4294967295"), &new, &now).unwrap_err();
        assert_eq!(err.code(), "invalid_value");

        // Counter is unchanged: the next allocation is still T-1.
        assert_eq!(allocate_id(conn, pids[0], Prefix::T).unwrap(), id("T-1"));
    }

    #[test]
    fn insert_then_find_round_trips_every_field() {
        let (_dir, store, pids) = store_with_projects(&["a"]);
        let conn = store.conn();
        let mut new = NewItem::new(ItemKind::Task, "Title");
        new.spec = "spec text".into();
        new.criteria = "- one".into();
        new.track = Some("core".into());
        new.summary = Some("one line".into());
        new.checks = vec!["tests".into()];
        new.model_class = Some(ModelClass::Advanced);

        let inserted =
            insert_item(conn, pids[0], &id("T-1"), &new, "2026-11-24T00:00:00.000Z").unwrap();
        let found = find_item(conn, pids[0], &id("T-1")).unwrap().unwrap();
        assert_eq!(inserted.title, found.title);
        assert_eq!(found.state, State::Open);
        assert_eq!(found.triage, Triage::Backlog);
        assert_eq!(found.summary.as_deref(), Some("one line"));
        assert_eq!(found.checks, ["tests"]);
        assert_eq!(found.risk, None);
        assert_eq!(found.model_class, Some(ModelClass::Advanced));
        assert_eq!(found.created_at, "2026-11-24T00:00:00.000Z");
        // Other projects don't see it.
        assert!(find_item(conn, pids[0] + 1, &id("T-1")).unwrap().is_none());
    }
}
