//! Plans as derived state sees them. T-6 (import) adds the rest of the row.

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

/// The columns of a `plans` row that derived state needs.
#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub id: ItemId,
    pub title: String,
    pub status: PlanStatus,
    /// The plan's own checks (for example the end-of-plan `operator` approval).
    pub checks: Vec<String>,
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
}
