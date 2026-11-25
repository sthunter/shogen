//! SQL for items and the per-project ID counters.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::error::Error;
use crate::model::{
    AcceptanceMode, Item, ItemId, ItemKind, ModelClass, Named, NewItem, Prefix, ReviewMode, State,
    Triage,
};

const ITEM_COLS: &str = "id, kind, title, spec, criteria, state, triage, review_mode, \
    acceptance_mode, track, tags, priority, model_class, owner, claimed_at, done_at, \
    source_plan_version, locally_edited, created_at, updated_at";

/// An `items` row exactly as SQLite returns it. Turning the text columns into
/// enums can fail on a damaged store, so that happens in `into_item`, where
/// we can return our own `Error`, instead of inside rusqlite's row callback.
struct RawItem {
    id: String,
    kind: String,
    title: String,
    spec: String,
    criteria: String,
    state: String,
    triage: String,
    review_mode: String,
    acceptance_mode: String,
    track: Option<String>,
    tags: String,
    priority: i64,
    model_class: Option<String>,
    owner: Option<String>,
    claimed_at: Option<String>,
    done_at: Option<String>,
    source_plan_version: Option<i64>,
    locally_edited: bool,
    created_at: String,
    updated_at: String,
}

fn raw_item(row: &Row<'_>) -> rusqlite::Result<RawItem> {
    Ok(RawItem {
        id: row.get(0)?,
        kind: row.get(1)?,
        title: row.get(2)?,
        spec: row.get(3)?,
        criteria: row.get(4)?,
        state: row.get(5)?,
        triage: row.get(6)?,
        review_mode: row.get(7)?,
        acceptance_mode: row.get(8)?,
        track: row.get(9)?,
        tags: row.get(10)?,
        priority: row.get(11)?,
        model_class: row.get(12)?,
        owner: row.get(13)?,
        claimed_at: row.get(14)?,
        done_at: row.get(15)?,
        source_plan_version: row.get(16)?,
        locally_edited: row.get(17)?,
        created_at: row.get(18)?,
        updated_at: row.get(19)?,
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
        let tags: Vec<String> =
            serde_json::from_str(&self.tags).map_err(|e| Error::StoreCorrupt {
                message: format!("tags of {id}: {e}"),
            })?;
        let model_class = match self.model_class {
            Some(text) => Some(stored::<ModelClass>(&text)?),
            None => None,
        };
        Ok(Item {
            id,
            kind: stored::<ItemKind>(&self.kind)?,
            title: self.title,
            spec: self.spec,
            criteria: self.criteria,
            state: stored::<State>(&self.state)?,
            triage: stored::<Triage>(&self.triage)?,
            review_mode: stored::<ReviewMode>(&self.review_mode)?,
            acceptance_mode: stored::<AcceptanceMode>(&self.acceptance_mode)?,
            track: self.track,
            tags,
            priority: self.priority,
            model_class,
            owner: self.owner,
            claimed_at: self.claimed_at,
            done_at: self.done_at,
            source_plan_version: self.source_plan_version,
            locally_edited: self.locally_edited,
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

/// Every item in the project, sorted by ID (`WP-2` before `WP-10`).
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
    let tags = serde_json::to_string(&new.tags)?;
    conn.execute(
        "INSERT INTO items (project_id, id, kind, title, spec, criteria, state, triage,
            review_mode, acceptance_mode, track, tags, priority, model_class,
            created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'open', ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?14)",
        params![
            project_id,
            id.to_string(),
            new.kind.as_str(),
            new.title,
            new.spec,
            new.criteria,
            new.triage.as_str(),
            new.review_mode.as_str(),
            new.acceptance_mode.as_str(),
            new.track,
            tags,
            new.priority,
            new.model_class.map(ModelClass::as_str),
            now,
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
    let tags = serde_json::to_string(&item.tags)?;
    conn.execute(
        "UPDATE items SET title = ?3, spec = ?4, criteria = ?5, track = ?6, tags = ?7,
            priority = ?8, model_class = ?9, locally_edited = ?10, updated_at = ?11
         WHERE project_id = ?1 AND id = ?2",
        params![
            project_id,
            item.id.to_string(),
            item.title,
            item.spec,
            item.criteria,
            item.track,
            tags,
            item.priority,
            item.model_class.map(ModelClass::as_str),
            item.locally_edited,
            now,
        ],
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
            (a, Prefix::Wp),
            (a, Prefix::Wp),
            (a, Prefix::T),
            (b, Prefix::Wp),
            (a, Prefix::Wp),
            (a, Prefix::Plan),
        ]
        .iter()
        .map(|(p, prefix)| allocate_id(conn, *p, *prefix).unwrap().to_string())
        .collect();
        assert_eq!(got, ["WP-1", "WP-2", "T-1", "WP-1", "WP-3", "PLAN-1"]);
    }

    #[test]
    fn literal_id_bumps_the_counter_past_it() {
        let (_dir, store, pids) = store_with_projects(&["a"]);
        let conn = store.conn();
        let now = time::now();
        let new = NewItem::new(ItemKind::WorkPackage, "imported");

        insert_item(conn, pids[0], &id("WP-40"), &new, &now).unwrap();
        assert_eq!(allocate_id(conn, pids[0], Prefix::Wp).unwrap(), id("WP-41"));

        // A smaller literal ID never lowers the counter.
        insert_item(conn, pids[0], &id("WP-5"), &new, &now).unwrap();
        assert_eq!(allocate_id(conn, pids[0], Prefix::Wp).unwrap(), id("WP-42"));

        // Other prefixes are untouched.
        assert_eq!(allocate_id(conn, pids[0], Prefix::T).unwrap(), id("T-1"));
    }

    #[test]
    fn the_largest_id_number_is_rejected_not_wrapped() {
        let (_dir, store, pids) = store_with_projects(&["a"]);
        let conn = store.conn();
        let now = time::now();
        let new = NewItem::new(ItemKind::WorkPackage, "huge");

        let err = insert_item(conn, pids[0], &id("WP-4294967295"), &new, &now).unwrap_err();
        assert_eq!(err.code(), "invalid_value");

        // Counter is unchanged: the next allocation is still WP-1.
        assert_eq!(allocate_id(conn, pids[0], Prefix::Wp).unwrap(), id("WP-1"));
    }

    #[test]
    fn insert_then_find_round_trips_every_field() {
        let (_dir, store, pids) = store_with_projects(&["a"]);
        let conn = store.conn();
        let mut new = NewItem::new(ItemKind::WorkPackage, "Title");
        new.spec = "spec text".into();
        new.criteria = "- one".into();
        new.track = Some("core".into());
        new.tags = vec!["x".into(), "y".into()];
        new.priority = -2;
        new.model_class = Some(ModelClass::Advanced);

        let inserted =
            insert_item(conn, pids[0], &id("WP-1"), &new, "2026-11-24T00:00:00.000Z").unwrap();
        let found = find_item(conn, pids[0], &id("WP-1")).unwrap().unwrap();
        assert_eq!(inserted.title, found.title);
        assert_eq!(found.state, State::Open);
        assert_eq!(found.triage, Triage::Untriaged);
        assert_eq!(found.tags, ["x", "y"]);
        assert_eq!(found.priority, -2);
        assert_eq!(found.model_class, Some(ModelClass::Advanced));
        assert_eq!(found.created_at, "2026-11-24T00:00:00.000Z");
        assert!(!found.locally_edited);
        // Other projects don't see it.
        assert!(find_item(conn, pids[0] + 1, &id("WP-1")).unwrap().is_none());
    }
}
