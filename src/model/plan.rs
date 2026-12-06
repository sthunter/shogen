//! Plans: the lean view derived state reads (`Plan`), and the full row
//! (`PlanRecord`) that import writes and `plan show` reads.

use serde::Serialize;

use super::id::ItemId;
use super::item::Named;

/// The stored plan status. `awaiting approval` and `complete` are never
/// stored: they are derived on read (`derive::plans`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    Draft,
    Active,
}

impl Named for PlanStatus {
    const WHAT: &'static str = "plan status";
    const TABLE: &'static [(&'static str, PlanStatus)] =
        &[("draft", PlanStatus::Draft), ("active", PlanStatus::Active)];
}

/// Plan verbs, as data: `(verb, from, to)`. A new plan verb is a new row
/// here, not an `if` in its handler. `approve` leaves the stored status
/// alone (`to == from`): approval is an event the `operator` check reads.
pub const PLAN_TRANSITIONS: &[(&str, PlanStatus, PlanStatus)] = &[
    ("activate", PlanStatus::Draft, PlanStatus::Active),
    ("approve", PlanStatus::Active, PlanStatus::Active),
];

/// The status `verb` moves a plan in `from` to, if the table allows it.
pub fn plan_transition(verb: &str, from: PlanStatus) -> Option<PlanStatus> {
    PLAN_TRANSITIONS
        .iter()
        .find(|(v, f, _)| *v == verb && *f == from)
        .map(|(_, _, to)| *to)
}

/// The verbs allowed on a plan in `from`, in table order.
pub fn plan_verbs_from(from: PlanStatus) -> Vec<&'static str> {
    PLAN_TRANSITIONS
        .iter()
        .filter(|(_, f, _)| *f == from)
        .map(|(v, _, _)| *v)
        .collect()
}

/// The columns of a `plans` row that derived state needs.
#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub id: ItemId,
    pub title: String,
    pub status: PlanStatus,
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
    pub status: PlanStatus,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_status_names_round_trip() {
        for (name, value) in PlanStatus::TABLE {
            assert_eq!(PlanStatus::parse(name).unwrap(), *value);
            assert_eq!(serde_json::to_value(value).unwrap(), *name);
        }
        assert!(PlanStatus::parse("completed").is_err());
    }

    #[test]
    fn plan_transitions_come_from_the_table() {
        assert_eq!(
            plan_transition("activate", PlanStatus::Draft),
            Some(PlanStatus::Active)
        );
        assert_eq!(plan_transition("activate", PlanStatus::Active), None);
        assert_eq!(plan_transition("archive", PlanStatus::Draft), None);
        assert_eq!(plan_verbs_from(PlanStatus::Draft), ["activate"]);
        assert_eq!(plan_verbs_from(PlanStatus::Active), ["approve"]);
        assert_eq!(
            plan_transition("approve", PlanStatus::Active),
            Some(PlanStatus::Active)
        );
        assert_eq!(plan_transition("approve", PlanStatus::Draft), None);
    }
}
