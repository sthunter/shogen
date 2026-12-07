//! SQL for edges, and the one function that adds them.
//!
//! `add_edge` is the only place an edge is validated: the type must be in
//! the closed vocabulary for these endpoint kinds, both ends must exist in
//! the same project, there are no self-edges, and `depends` stays acyclic.
//! The table has no foreign keys (a target can be an item or a plan), so
//! these checks are the only thing keeping it consistent.

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::Value;

use crate::error::Error;
use crate::model::edges::{EdgeType, NodeKind, find_cycle, is_allowed};
use crate::model::{Edge, ItemId};
use crate::store::items;

fn corrupt(e: Error) -> Error {
    Error::StoreCorrupt {
        message: e.to_string(),
    }
}

struct RawEdge {
    from: String,
    to: String,
    edge_type: String,
    attrs: String,
    created_at: String,
}

fn raw_edge(row: &Row<'_>) -> rusqlite::Result<RawEdge> {
    Ok(RawEdge {
        from: row.get(0)?,
        to: row.get(1)?,
        edge_type: row.get(2)?,
        attrs: row.get(3)?,
        created_at: row.get(4)?,
    })
}

impl RawEdge {
    fn into_edge(self) -> Result<Edge, Error> {
        Ok(Edge {
            from: ItemId::parse(&self.from).map_err(corrupt)?,
            to: ItemId::parse(&self.to).map_err(corrupt)?,
            edge_type: EdgeType::parse(&self.edge_type).ok_or_else(|| Error::StoreCorrupt {
                message: format!("unknown edge type {:?}", self.edge_type),
            })?,
            attrs: serde_json::from_str(&self.attrs).map_err(|e| Error::StoreCorrupt {
                message: format!("edge attrs: {e}"),
            })?,
            created_at: self.created_at,
        })
    }
}

const EDGE_COLS: &str = "from_id, to_id, type, attrs, created_at";

fn collect(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<Edge>, Error> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(params, raw_edge)?;
    let mut edges = Vec::new();
    for raw in rows {
        edges.push(raw?.into_edge()?);
    }
    edges.sort_by(|a, b| {
        (&a.edge_type.as_str(), &a.from, &a.to).cmp(&(&b.edge_type.as_str(), &b.from, &b.to))
    });
    Ok(edges)
}

/// Edges that start at `from`.
pub fn edges_out(conn: &Connection, project_id: i64, from: &ItemId) -> Result<Vec<Edge>, Error> {
    collect(
        conn,
        &format!("SELECT {EDGE_COLS} FROM edges WHERE project_id = ?1 AND from_id = ?2"),
        params![project_id, from.to_string()],
    )
}

/// Edges that point at `to`.
pub fn edges_in(conn: &Connection, project_id: i64, to: &ItemId) -> Result<Vec<Edge>, Error> {
    collect(
        conn,
        &format!("SELECT {EDGE_COLS} FROM edges WHERE project_id = ?1 AND to_id = ?2"),
        params![project_id, to.to_string()],
    )
}

/// The next `ord` for a plan edge into `plan`: one past the largest so far.
pub fn next_plan_ord(conn: &Connection, project_id: i64, plan: &ItemId) -> Result<i64, Error> {
    let max: Option<i64> = conn.query_row(
        "SELECT MAX(json_extract(attrs, '$.ord')) FROM edges
         WHERE project_id = ?1 AND to_id = ?2 AND type = 'plan'",
        params![project_id, plan.to_string()],
        |r| r.get(0),
    )?;
    Ok(max.unwrap_or(0) + 1)
}

fn depends_pairs(conn: &Connection, project_id: i64) -> Result<Vec<(ItemId, ItemId)>, Error> {
    let mut stmt = conn
        .prepare("SELECT from_id, to_id FROM edges WHERE project_id = ?1 AND type = 'depends'")?;
    let rows = stmt.query_map([project_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut pairs = Vec::new();
    for row in rows {
        let (a, b) = row?;
        pairs.push((
            ItemId::parse(&a).map_err(corrupt)?,
            ItemId::parse(&b).map_err(corrupt)?,
        ));
    }
    Ok(pairs)
}

fn node_exists(conn: &Connection, project_id: i64, id: &ItemId) -> Result<bool, Error> {
    match NodeKind::of(id) {
        NodeKind::Plan => items::plan_exists(conn, project_id, id),
        NodeKind::Item => Ok(items::find_item(conn, project_id, id)?.is_some()),
    }
}

/// Validate and insert an edge. Returns `true` if a row was written, `false`
/// if the identical edge was already there.
pub fn add_edge(
    conn: &Connection,
    project_id: i64,
    from: &ItemId,
    to: &ItemId,
    ty: EdgeType,
    attrs: &Value,
    now: &str,
) -> Result<bool, Error> {
    if !is_allowed(ty, NodeKind::of(from), NodeKind::of(to)) {
        return Err(Error::EdgeKindNotAllowed {
            edge_type: ty.as_str().to_string(),
            from: from.to_string(),
            to: to.to_string(),
        });
    }
    if from == to {
        return Err(Error::SelfEdge {
            id: from.to_string(),
        });
    }
    for end in [from, to] {
        if !node_exists(conn, project_id, end)? {
            return Err(Error::UnknownTarget {
                id: end.to_string(),
            });
        }
    }

    if let Some(existing) = existing_edge(conn, project_id, from, to, ty)? {
        return if existing.attrs == *attrs {
            Ok(false)
        } else {
            Err(edge_exists(ty, from, to))
        };
    }
    // An item belongs to at most one plan, and came from at most one item.
    if matches!(ty, EdgeType::Plan | EdgeType::From)
        && edges_out(conn, project_id, from)?
            .iter()
            .any(|e| e.edge_type == ty)
    {
        return Err(edge_exists(ty, from, to));
    }
    if ty == EdgeType::Depends {
        let existing = depends_pairs(conn, project_id)?;
        if let Some(path) = find_cycle(&existing, from, to) {
            return Err(Error::Cycle {
                path: path.iter().map(ToString::to_string).collect(),
            });
        }
    }

    conn.execute(
        "INSERT INTO edges (project_id, from_id, to_id, type, attrs, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            project_id,
            from.to_string(),
            to.to_string(),
            ty.as_str(),
            attrs.to_string(),
            now
        ],
    )?;
    Ok(true)
}

fn edge_exists(ty: EdgeType, from: &ItemId, to: &ItemId) -> Error {
    Error::EdgeExists {
        edge_type: ty.as_str().to_string(),
        from: from.to_string(),
        to: to.to_string(),
    }
}

fn existing_edge(
    conn: &Connection,
    project_id: i64,
    from: &ItemId,
    to: &ItemId,
    ty: EdgeType,
) -> Result<Option<Edge>, Error> {
    let raw = conn
        .query_row(
            &format!(
                "SELECT {EDGE_COLS} FROM edges
                 WHERE project_id = ?1 AND from_id = ?2 AND to_id = ?3 AND type = ?4"
            ),
            params![project_id, from.to_string(), to.to_string(), ty.as_str()],
            raw_edge,
        )
        .optional()?;
    raw.map(RawEdge::into_edge).transpose()
}

/// Replace an existing edge's attributes (a plan edge's `ord` and
/// `orphaned`). Returns `false` if there was no such edge.
pub fn set_attrs(
    conn: &Connection,
    project_id: i64,
    from: &ItemId,
    to: &ItemId,
    ty: EdgeType,
    attrs: &Value,
) -> Result<bool, Error> {
    let n = conn.execute(
        "UPDATE edges SET attrs = ?5
         WHERE project_id = ?1 AND from_id = ?2 AND to_id = ?3 AND type = ?4",
        params![
            project_id,
            from.to_string(),
            to.to_string(),
            ty.as_str(),
            attrs.to_string()
        ],
    )?;
    Ok(n > 0)
}

/// Delete an edge. Returns `false` if there was none.
pub fn remove_edge(
    conn: &Connection,
    project_id: i64,
    from: &ItemId,
    to: &ItemId,
    ty: EdgeType,
) -> Result<bool, Error> {
    let n = conn.execute(
        "DELETE FROM edges WHERE project_id = ?1 AND from_id = ?2 AND to_id = ?3 AND type = ?4",
        params![project_id, from.to_string(), to.to_string(), ty.as_str()],
    )?;
    Ok(n > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ItemKind, NewItem, ProjectName};
    use crate::project::create_project;
    use crate::store::Store;
    use serde_json::json;
    use tempfile::TempDir;

    const NOW: &str = "2026-11-24T00:00:00.000Z";

    fn id(s: &str) -> ItemId {
        ItemId::parse(s).unwrap()
    }

    /// Two projects. Project 1 has T-1..T-3; project 2 has T-1 and T-9.
    fn setup() -> (TempDir, Store, i64, i64) {
        let dir = TempDir::new().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let a = create_project(&mut store, &ProjectName::parse("a").unwrap(), "t")
            .unwrap()
            .value
            .id;
        let b = create_project(&mut store, &ProjectName::parse("b").unwrap(), "t")
            .unwrap()
            .value
            .id;
        let new = NewItem::new(ItemKind::Task, "x");
        for n in ["T-1", "T-2", "T-3"] {
            items::insert_item(store.conn(), a, &id(n), &new, NOW).unwrap();
        }
        for n in ["T-1", "T-9"] {
            items::insert_item(store.conn(), b, &id(n), &new, NOW).unwrap();
        }
        (dir, store, a, b)
    }

    fn depends(conn: &Connection, p: i64, from: &str, to: &str) -> Result<bool, Error> {
        add_edge(
            conn,
            p,
            &id(from),
            &id(to),
            EdgeType::Depends,
            &json!({}),
            NOW,
        )
    }

    #[test]
    fn rejects_unknown_targets_and_other_projects() {
        let (_dir, store, a, _b) = setup();
        let conn = store.conn();
        // Doesn't exist anywhere.
        let err = depends(conn, a, "T-1", "T-99").unwrap_err();
        assert_eq!(err.code(), "unknown_target");
        // T-9 exists, but only in project b.
        let err = depends(conn, a, "T-1", "T-9").unwrap_err();
        assert_eq!(err.code(), "unknown_target");
        let err = depends(conn, a, "T-9", "T-1").unwrap_err();
        assert_eq!(err.code(), "unknown_target");
    }

    #[test]
    fn rejects_self_edges_and_disallowed_kinds() {
        let (_dir, store, a, _b) = setup();
        let conn = store.conn();
        assert_eq!(
            depends(conn, a, "T-1", "T-1").unwrap_err().code(),
            "self_edge"
        );
        // depends must go item -> item.
        let err = add_edge(
            conn,
            a,
            &id("T-1"),
            &id("PLAN-1"),
            EdgeType::Depends,
            &json!({}),
            NOW,
        )
        .unwrap_err();
        assert_eq!(err.code(), "edge_kind_not_allowed");
        // plan must go item -> plan.
        let err = add_edge(
            conn,
            a,
            &id("T-1"),
            &id("T-2"),
            EdgeType::Plan,
            &json!({}),
            NOW,
        )
        .unwrap_err();
        assert_eq!(err.code(), "edge_kind_not_allowed");
    }

    #[test]
    fn cycle_error_carries_the_full_path() {
        let (_dir, store, a, _b) = setup();
        let conn = store.conn();
        assert!(depends(conn, a, "T-1", "T-2").unwrap());
        assert!(depends(conn, a, "T-2", "T-3").unwrap());
        let err = depends(conn, a, "T-3", "T-1").unwrap_err();
        assert_eq!(err.code(), "cycle");
        assert_eq!(err.to_string(), "dependency cycle: T-3 → T-1 → T-2 → T-3");
        assert_eq!(err.details()["path"], json!(["T-3", "T-1", "T-2", "T-3"]));
    }

    #[test]
    fn same_edge_twice_is_a_no_op_and_changed_attrs_conflict() {
        let (_dir, store, a, _b) = setup();
        let conn = store.conn();
        assert!(depends(conn, a, "T-1", "T-2").unwrap());
        assert!(!depends(conn, a, "T-1", "T-2").unwrap());
        let err = add_edge(
            conn,
            a,
            &id("T-1"),
            &id("T-2"),
            EdgeType::Depends,
            &json!({"extra": 1}),
            NOW,
        )
        .unwrap_err();
        assert_eq!(err.code(), "edge_exists");
    }

    #[test]
    fn an_item_has_at_most_one_plan_and_remove_works() {
        let (_dir, store, a, _b) = setup();
        let conn = store.conn();
        for plan in ["PLAN-1", "PLAN-2"] {
            conn.execute(
                "INSERT INTO plans (project_id, id, title, status, created_at, updated_at)
                 VALUES (?1, ?2, 't', 'draft', ?3, ?3)",
                params![a, plan, NOW],
            )
            .unwrap();
        }
        let first = add_edge(
            conn,
            a,
            &id("T-1"),
            &id("PLAN-1"),
            EdgeType::Plan,
            &json!({"ord": 1}),
            NOW,
        );
        assert!(first.unwrap());
        let err = add_edge(
            conn,
            a,
            &id("T-1"),
            &id("PLAN-2"),
            EdgeType::Plan,
            &json!({"ord": 1}),
            NOW,
        )
        .unwrap_err();
        assert_eq!(err.code(), "edge_exists");
        assert_eq!(next_plan_ord(conn, a, &id("PLAN-1")).unwrap(), 2);

        assert!(remove_edge(conn, a, &id("T-1"), &id("PLAN-1"), EdgeType::Plan).unwrap());
        assert!(!remove_edge(conn, a, &id("T-1"), &id("PLAN-1"), EdgeType::Plan).unwrap());
    }
}
