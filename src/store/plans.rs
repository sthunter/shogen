//! SQL for plans and plan versions.

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::error::Error;
use crate::model::{ItemId, Named, PlanRecord, PlanStatus, PlanVersion};

const PLAN_COLS: &str = "id, title, status, checks, item_checks, merge_target, goal, constraints, \
    non_goals, success_criteria, track, created_at, updated_at";

/// A `plans` row as SQLite returns it; `into_record` parses it (see `RawItem`).
struct RawPlan {
    id: String,
    title: String,
    status: String,
    checks: String,
    item_checks: String,
    merge_target: Option<String>,
    goal: String,
    constraints: String,
    non_goals: String,
    success_criteria: String,
    track: Option<String>,
    created_at: String,
    updated_at: String,
}

fn raw_plan(row: &Row<'_>) -> rusqlite::Result<RawPlan> {
    Ok(RawPlan {
        id: row.get(0)?,
        title: row.get(1)?,
        status: row.get(2)?,
        checks: row.get(3)?,
        item_checks: row.get(4)?,
        merge_target: row.get(5)?,
        goal: row.get(6)?,
        constraints: row.get(7)?,
        non_goals: row.get(8)?,
        success_criteria: row.get(9)?,
        track: row.get(10)?,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

fn corrupt(message: String) -> Error {
    Error::StoreCorrupt { message }
}

fn json_list(text: &str, what: &str) -> Result<Vec<String>, Error> {
    serde_json::from_str(text).map_err(|e| corrupt(format!("{what}: {e}")))
}

impl RawPlan {
    fn into_record(self) -> Result<PlanRecord, Error> {
        let id = ItemId::parse(&self.id).map_err(|e| corrupt(e.to_string()))?;
        Ok(PlanRecord {
            status: PlanStatus::parse(&self.status).map_err(|e| corrupt(e.to_string()))?,
            checks: json_list(&self.checks, &format!("checks of {id}"))?,
            item_checks: json_list(&self.item_checks, &format!("item_checks of {id}"))?,
            id,
            title: self.title,
            merge_target: self.merge_target,
            goal: self.goal,
            constraints: self.constraints,
            non_goals: self.non_goals,
            success_criteria: self.success_criteria,
            track: self.track,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

/// Insert a plan row. The caller checks the ID is free (first import).
pub fn insert_plan(conn: &Connection, project_id: i64, plan: &PlanRecord) -> Result<(), Error> {
    conn.execute(
        "INSERT INTO plans (project_id, id, title, status, checks, item_checks, merge_target,
            goal, constraints, non_goals, success_criteria, track, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            project_id,
            plan.id.to_string(),
            plan.title,
            plan.status.as_str(),
            serde_json::to_string(&plan.checks)?,
            serde_json::to_string(&plan.item_checks)?,
            plan.merge_target,
            plan.goal,
            plan.constraints,
            plan.non_goals,
            plan.success_criteria,
            plan.track,
            plan.created_at,
            plan.updated_at,
        ],
    )?;
    Ok(())
}

/// Write a re-imported plan's header fields over the stored ones. Status and
/// `created_at` stay as they are.
pub fn update_header(conn: &Connection, project_id: i64, plan: &PlanRecord) -> Result<(), Error> {
    conn.execute(
        "UPDATE plans SET title = ?3, checks = ?4, item_checks = ?5, merge_target = ?6,
            goal = ?7, constraints = ?8, non_goals = ?9, success_criteria = ?10, track = ?11,
            updated_at = ?12
         WHERE project_id = ?1 AND id = ?2",
        params![
            project_id,
            plan.id.to_string(),
            plan.title,
            serde_json::to_string(&plan.checks)?,
            serde_json::to_string(&plan.item_checks)?,
            plan.merge_target,
            plan.goal,
            plan.constraints,
            plan.non_goals,
            plan.success_criteria,
            plan.track,
            plan.updated_at,
        ],
    )?;
    Ok(())
}

/// Insert one `plan_versions` row, with the full source text.
pub fn insert_version(
    conn: &Connection,
    project_id: i64,
    plan_id: &ItemId,
    version: &PlanVersion,
    source_text: &str,
) -> Result<(), Error> {
    conn.execute(
        "INSERT INTO plan_versions (project_id, plan_id, version, base_version, source_path,
            source_sha256, source_text, imported_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            project_id,
            plan_id.to_string(),
            version.version,
            version.base_version,
            version.source_path,
            version.source_sha256,
            source_text,
            version.imported_at,
        ],
    )?;
    Ok(())
}

pub fn find_plan(
    conn: &Connection,
    project_id: i64,
    id: &ItemId,
) -> Result<Option<PlanRecord>, Error> {
    let raw = conn
        .query_row(
            &format!("SELECT {PLAN_COLS} FROM plans WHERE project_id = ?1 AND id = ?2"),
            params![project_id, id.to_string()],
            raw_plan,
        )
        .optional()?;
    raw.map(RawPlan::into_record).transpose()
}

/// Every plan in the project, by ID (`PLAN-2` before `PLAN-10`).
pub fn all_plans(conn: &Connection, project_id: i64) -> Result<Vec<PlanRecord>, Error> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {PLAN_COLS} FROM plans WHERE project_id = ?1"
    ))?;
    let rows = stmt.query_map([project_id], raw_plan)?;
    let mut plans = Vec::new();
    for raw in rows {
        plans.push(raw?.into_record()?);
    }
    plans.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(plans)
}

/// The plan's newest version, without its source text.
///
/// `source_sha256` is how re-import spots an unchanged file.
pub fn latest_version(
    conn: &Connection,
    project_id: i64,
    id: &ItemId,
) -> Result<Option<PlanVersion>, Error> {
    Ok(conn
        .query_row(
            "SELECT version, base_version, source_path, source_sha256, imported_at
             FROM plan_versions WHERE project_id = ?1 AND plan_id = ?2
             ORDER BY version DESC LIMIT 1",
            params![project_id, id.to_string()],
            |r| {
                Ok(PlanVersion {
                    version: r.get(0)?,
                    base_version: r.get(1)?,
                    source_path: r.get(2)?,
                    source_sha256: r.get(3)?,
                    imported_at: r.get(4)?,
                })
            },
        )
        .optional()?)
}

/// Change a plan's status from `from` to `to`. `false` if the plan wasn't
/// in `from` (the caller decides what that means).
pub fn set_status(
    conn: &Connection,
    project_id: i64,
    id: &ItemId,
    from: PlanStatus,
    to: PlanStatus,
    now: &str,
) -> Result<bool, Error> {
    let changed = conn.execute(
        "UPDATE plans SET status = ?4, updated_at = ?5
         WHERE project_id = ?1 AND id = ?2 AND status = ?3",
        params![project_id, id.to_string(), from.as_str(), to.as_str(), now],
    )?;
    Ok(changed == 1)
}
