//! Plans: the lean view derived state reads (`Plan`), and the full row
//! (`PlanRecord`) that import writes and `plan show` reads.

use serde::Serialize;

use super::id::ItemId;

/// The columns of a `plans` row that derived state needs.
#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub id: ItemId,
    pub title: String,
    /// The plan's own checks (for example the end-of-plan `operator` approval).
    pub checks: Vec<String>,
    /// The branch the `merged` check looks at; `None` means `main`.
    pub merge_target: Option<String>,
}

/// A whole `plans` row.
#[derive(Debug, Clone, Serialize)]
pub struct PlanRecord {
    pub id: ItemId,
    pub title: String,
    pub checks: Vec<String>,
    pub item_checks: Vec<String>,
    /// `None` means `main`.
    pub merge_target: Option<String>,
    pub goal: String,
    pub constraints: String,
    pub non_goals: String,
    pub success_criteria: String,
    pub track: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// A `plan_versions` row without its source text.
#[derive(Debug, Clone, Serialize)]
pub struct PlanVersion {
    pub version: u32,
    /// The file's declared `base`; `None` when absent.
    pub base_version: Option<i64>,
    pub source_path: Option<String>,
    pub source_sha256: String,
    pub imported_at: String,
}
