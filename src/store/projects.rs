//! SQL for projects, repos and directories. Plain functions over a
//! `Connection`; a `Transaction` derefs to one, so the same functions serve
//! reads and the writes inside `Store::write`.

use std::path::PathBuf;

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::error::Error;
use crate::model::{Dir, Project, Repo};

fn project_row(row: &Row<'_>) -> rusqlite::Result<Project> {
    Ok(Project {
        id: row.get(0)?,
        name: row.get(1)?,
        created_at: row.get(2)?,
    })
}

fn repo_row(row: &Row<'_>) -> rusqlite::Result<Repo> {
    Ok(Repo {
        id: row.get(0)?,
        project_id: row.get(1)?,
        path: row.get(2)?,
        label: row.get(3)?,
        created_at: row.get(4)?,
    })
}

fn dir_row(row: &Row<'_>) -> rusqlite::Result<Dir> {
    Ok(Dir {
        id: row.get(0)?,
        project_id: row.get(1)?,
        path: row.get(2)?,
        created_at: row.get(3)?,
    })
}

const PROJECT_COLS: &str = "id, name, created_at";
const REPO_COLS: &str = "id, project_id, path, label, created_at";
const DIR_COLS: &str = "id, project_id, path, created_at";

pub fn find_project(conn: &Connection, name: &str) -> Result<Option<Project>, Error> {
    Ok(conn
        .query_row(
            &format!("SELECT {PROJECT_COLS} FROM projects WHERE name = ?1"),
            [name],
            project_row,
        )
        .optional()?)
}

pub fn project_by_id(conn: &Connection, id: i64) -> Result<Project, Error> {
    Ok(conn.query_row(
        &format!("SELECT {PROJECT_COLS} FROM projects WHERE id = ?1"),
        [id],
        project_row,
    )?)
}

pub fn insert_project(conn: &Connection, name: &str, now: &str) -> Result<Project, Error> {
    conn.execute(
        "INSERT INTO projects (name, created_at) VALUES (?1, ?2)",
        params![name, now],
    )?;
    Ok(Project {
        id: conn.last_insert_rowid(),
        name: name.to_string(),
        created_at: now.to_string(),
    })
}

pub fn list_projects(conn: &Connection) -> Result<Vec<Project>, Error> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {PROJECT_COLS} FROM projects ORDER BY name"
    ))?;
    let rows = stmt.query_map([], project_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn find_repo_by_path(conn: &Connection, path: &str) -> Result<Option<Repo>, Error> {
    Ok(conn
        .query_row(
            &format!("SELECT {REPO_COLS} FROM repos WHERE path = ?1"),
            [path],
            repo_row,
        )
        .optional()?)
}

pub fn repo_label_taken(conn: &Connection, project_id: i64, label: &str) -> Result<bool, Error> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM repos WHERE project_id = ?1 AND label = ?2",
            params![project_id, label],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

pub fn insert_repo(
    conn: &Connection,
    project_id: i64,
    path: &str,
    label: &str,
    now: &str,
) -> Result<Repo, Error> {
    conn.execute(
        "INSERT INTO repos (project_id, path, label, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![project_id, path, label, now],
    )?;
    Ok(Repo {
        id: conn.last_insert_rowid(),
        project_id,
        path: path.to_string(),
        label: label.to_string(),
        created_at: now.to_string(),
    })
}

pub fn repos_of(conn: &Connection, project_id: i64) -> Result<Vec<Repo>, Error> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {REPO_COLS} FROM repos WHERE project_id = ?1 ORDER BY label"
    ))?;
    let rows = stmt.query_map([project_id], repo_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn find_dir_by_path(conn: &Connection, path: &str) -> Result<Option<Dir>, Error> {
    Ok(conn
        .query_row(
            &format!("SELECT {DIR_COLS} FROM dirs WHERE path = ?1"),
            [path],
            dir_row,
        )
        .optional()?)
}

pub fn insert_dir(conn: &Connection, project_id: i64, path: &str, now: &str) -> Result<Dir, Error> {
    conn.execute(
        "INSERT INTO dirs (project_id, path, created_at) VALUES (?1, ?2, ?3)",
        params![project_id, path, now],
    )?;
    Ok(Dir {
        id: conn.last_insert_rowid(),
        project_id,
        path: path.to_string(),
        created_at: now.to_string(),
    })
}

pub fn dirs_of(conn: &Connection, project_id: i64) -> Result<Vec<Dir>, Error> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {DIR_COLS} FROM dirs WHERE project_id = ?1 ORDER BY path"
    ))?;
    let rows = stmt.query_map([project_id], dir_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// `(repo count, dir count)` for a project, for `project list`.
pub fn counts(conn: &Connection, project_id: i64) -> Result<(usize, usize), Error> {
    let repos: i64 = conn.query_row(
        "SELECT COUNT(*) FROM repos WHERE project_id = ?1",
        [project_id],
        |r| r.get(0),
    )?;
    let dirs: i64 = conn.query_row(
        "SELECT COUNT(*) FROM dirs WHERE project_id = ?1",
        [project_id],
        |r| r.get(0),
    )?;
    // COUNT(*) is never negative, so the casts can't wrap.
    Ok((repos as usize, dirs as usize))
}

/// Every registered repo path, then every registered directory path, each
/// with its owning project id. Repos come first so they win exact ties.
pub fn registered_paths(conn: &Connection) -> Result<Vec<(PathBuf, i64)>, Error> {
    let mut out = Vec::new();
    for table in ["repos", "dirs"] {
        let mut stmt = conn.prepare(&format!("SELECT path, project_id FROM {table}"))?;
        let rows = stmt.query_map([], |r| {
            Ok((PathBuf::from(r.get::<_, String>(0)?), r.get(1)?))
        })?;
        for row in rows {
            out.push(row?);
        }
    }
    Ok(out)
}
