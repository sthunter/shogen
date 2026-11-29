//! SQL for the `notes` table. Callers pass the transaction from `Store::write`
//! so the note and its event row commit together.

use rusqlite::{Connection, Row, params};

use crate::error::Error;
use crate::model::{HandoffSubkind, ItemId, Named, Note, NoteKind};

struct RawNote {
    id: i64,
    item_id: String,
    kind: String,
    subkind: Option<String>,
    body: String,
    author: String,
    created_at: String,
}

fn raw_note(row: &Row<'_>) -> rusqlite::Result<RawNote> {
    Ok(RawNote {
        id: row.get(0)?,
        item_id: row.get(1)?,
        kind: row.get(2)?,
        subkind: row.get(3)?,
        body: row.get(4)?,
        author: row.get(5)?,
        created_at: row.get(6)?,
    })
}

fn stored<T: Named>(text: &str) -> Result<T, Error> {
    T::parse(text).map_err(|e| Error::StoreCorrupt {
        message: e.to_string(),
    })
}

impl RawNote {
    fn into_note(self) -> Result<Note, Error> {
        let item_id = ItemId::parse(&self.item_id).map_err(|e| Error::StoreCorrupt {
            message: e.to_string(),
        })?;
        let kind = stored::<NoteKind>(&self.kind)?;
        let subkind = match self.subkind {
            Some(text) => Some(stored::<HandoffSubkind>(&text)?),
            None => None,
        };
        Ok(Note {
            id: self.id,
            item_id,
            kind,
            subkind,
            body: self.body,
            author: self.author,
            created_at: self.created_at,
        })
    }
}

#[allow(clippy::too_many_arguments)]
pub fn insert_note(
    conn: &Connection,
    project_id: i64,
    item_id: &ItemId,
    kind: NoteKind,
    subkind: Option<HandoffSubkind>,
    body: &str,
    author: &str,
    now: &str,
) -> Result<Note, Error> {
    conn.execute(
        "INSERT INTO notes (project_id, item_id, kind, subkind, body, author, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            project_id,
            item_id.to_string(),
            kind.as_str(),
            subkind.map(HandoffSubkind::as_str),
            body,
            author,
            now,
        ],
    )?;
    Ok(Note {
        id: conn.last_insert_rowid(),
        item_id: item_id.clone(),
        kind,
        subkind,
        body: body.to_string(),
        author: author.to_string(),
        created_at: now.to_string(),
    })
}

/// Every note on `item_id`, oldest first.
pub fn notes_for_item(
    conn: &Connection,
    project_id: i64,
    item_id: &ItemId,
) -> Result<Vec<Note>, Error> {
    let mut stmt = conn.prepare(
        "SELECT id, item_id, kind, subkind, body, author, created_at
         FROM notes WHERE project_id = ?1 AND item_id = ?2 ORDER BY id",
    )?;
    let rows = stmt.query_map(params![project_id, item_id.to_string()], raw_note)?;
    let mut out = Vec::new();
    for raw in rows {
        out.push(raw?.into_note()?);
    }
    Ok(out)
}

/// Every note on any of `item_ids`, oldest first.
pub fn notes_for_items(
    conn: &Connection,
    project_id: i64,
    item_ids: &[ItemId],
) -> Result<Vec<Note>, Error> {
    if item_ids.is_empty() {
        return Ok(Vec::new());
    }
    // `?2, ?3, ...`: one placeholder per ID, so IDs are never spliced into SQL.
    let placeholders: Vec<String> = (0..item_ids.len()).map(|i| format!("?{}", i + 2)).collect();
    let sql = format!(
        "SELECT id, item_id, kind, subkind, body, author, created_at
         FROM notes WHERE project_id = ?1 AND item_id IN ({}) ORDER BY id",
        placeholders.join(", ")
    );
    let mut values: Vec<rusqlite::types::Value> = vec![project_id.into()];
    values.extend(item_ids.iter().map(|id| id.to_string().into()));
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(values), raw_note)?;
    let mut out = Vec::new();
    for raw in rows {
        out.push(raw?.into_note()?);
    }
    Ok(out)
}
