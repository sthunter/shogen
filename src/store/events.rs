//! The `events` table. Callers pass the transaction from `Store::write`, so
//! a mutation and its event row always commit together.

use rusqlite::{Connection, params};
use serde_json::Value;

use crate::error::Error;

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
