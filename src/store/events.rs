//! The `events` table. Callers pass the transaction from `Store::write`, so
//! a mutation and its event row always commit together.

use rusqlite::{Connection, params};
use serde_json::Value;

use crate::error::Error;

/// The payloads of `subject`'s events of `kind`, oldest first. For the
/// few readers that need a payload the snapshot doesn't load (such as the
/// `imported` summaries a stale-base warning lists).
pub fn payloads(
    conn: &Connection,
    project_id: i64,
    subject_id: &str,
    kind: &str,
) -> Result<Vec<Value>, Error> {
    let mut stmt = conn.prepare(
        "SELECT payload FROM events WHERE project_id = ?1 AND subject_id = ?2 AND kind = ?3
         ORDER BY id",
    )?;
    let rows = stmt.query_map(params![project_id, subject_id, kind], |r| {
        r.get::<_, String>(0)
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(serde_json::from_str(&row?)?);
    }
    Ok(out)
}

pub fn insert(
    conn: &Connection,
    project_id: i64,
    subject_id: Option<&str>,
    kind: &str,
    actor: &str,
    payload: &Value,
    now: &str,
) -> Result<(), Error> {
    conn.execute(
        "INSERT INTO events (project_id, subject_id, kind, actor, payload, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            project_id,
            subject_id,
            kind,
            actor,
            payload.to_string(),
            now
        ],
    )?;
    Ok(())
}
