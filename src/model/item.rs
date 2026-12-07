//! Items and edges as the rest of the program sees them.

use serde::Serialize;
use serde_json::Value;

use super::edges::EdgeType;
use super::id::{ItemId, Prefix};
use crate::error::Error;

/// A closed set of names stored as text in the database and shown the same
/// way in the CLI and JSON. Each enum below lists its names once in `TABLE`;
/// `as_str`, `parse` and `names` come from that table.
pub trait Named: Copy + PartialEq + 'static {
    /// What the values are called in error messages ("state", "triage", ...).
    const WHAT: &'static str;
    const TABLE: &'static [(&'static str, Self)];

    fn as_str(self) -> &'static str {
        Self::TABLE
            .iter()
            .find(|(_, v)| *v == self)
            .map_or("?", |(name, _)| *name)
    }

    fn parse(s: &str) -> Result<Self, Error> {
        Self::TABLE
            .iter()
            .find(|(name, _)| *name == s)
            .map(|(_, v)| *v)
            .ok_or_else(|| Error::InvalidValue {
                field: Self::WHAT.to_string(),
                message: format!("{s:?} is not one of: {}", Self::names().join(", ")),
            })
    }

    fn names() -> Vec<&'static str> {
        Self::TABLE.iter().map(|(name, _)| *name).collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    /// Agent-executable work, standalone or inside a plan.
    Task,
    /// A task only the operator does, such as the cutover.
    Operator,
}

impl Named for ItemKind {
    const WHAT: &'static str = "kind";
    const TABLE: &'static [(&'static str, ItemKind)] =
        &[("task", ItemKind::Task), ("operator", ItemKind::Operator)];
}

impl ItemKind {
    /// Tasks are `T-n`; operator items are `OP-n`.
    pub fn prefix(self) -> Prefix {
        match self {
            ItemKind::Task => Prefix::T,
            ItemKind::Operator => Prefix::Op,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Open,
    InProgress,
    Done,
    Cancelled,
}

impl Named for State {
    const WHAT: &'static str = "state";
    const TABLE: &'static [(&'static str, State)] = &[
        ("open", State::Open),
        ("in_progress", State::InProgress),
        ("done", State::Done),
        ("cancelled", State::Cancelled),
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Triage {
    Ready,
    Backlog,
}

impl Named for Triage {
    const WHAT: &'static str = "triage";
    const TABLE: &'static [(&'static str, Triage)] =
        &[("ready", Triage::Ready), ("backlog", Triage::Backlog)];
}

/// How much checking an item gets beyond the normal amount. Set only by plan import.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    High,
}

impl Named for Risk {
    const WHAT: &'static str = "risk";
    const TABLE: &'static [(&'static str, Risk)] = &[("high", Risk::High)];
}

/// The recommended implementer class (see the plan's "Reference: model classes").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelClass {
    Lightweight,
    Standard,
    Advanced,
    Frontier,
}

impl Named for ModelClass {
    const WHAT: &'static str = "model";
    const TABLE: &'static [(&'static str, ModelClass)] = &[
        ("lightweight", ModelClass::Lightweight),
        ("standard", ModelClass::Standard),
        ("advanced", ModelClass::Advanced),
        ("frontier", ModelClass::Frontier),
    ];
}

/// One row of `items`, with the text columns turned into enums.
#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub id: ItemId,
    pub kind: ItemKind,
    pub title: String,
    pub summary: Option<String>,
    pub spec: String,
    pub criteria: String,
    pub state: State,
    pub triage: Triage,
    pub checks: Vec<String>,
    /// The declared verify commands, as written in the plan (T-25). Left
    /// out of JSON when there are none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub verify: Vec<String>,
    pub risk: Option<Risk>,
    pub risk_reason: Option<String>,
    pub track: Option<String>,
    #[serde(rename = "model")]
    pub model_class: Option<ModelClass>,
    pub owner: Option<String>,
    pub claimed_at: Option<String>,
    pub source_plan_version: Option<i64>,
    pub created_at: String,
    pub updated_at: String,
}

/// What the store needs to insert an item. New items are always `open`.
#[derive(Debug, Clone)]
pub struct NewItem {
    pub kind: ItemKind,
    pub title: String,
    pub summary: Option<String>,
    pub spec: String,
    pub criteria: String,
    pub triage: Triage,
    /// Resolved when the item is created and stored as is.
    pub checks: Vec<String>,
    /// Declared verify commands; set only by plan import.
    pub verify: Vec<String>,
    pub track: Option<String>,
    pub model_class: Option<ModelClass>,
    /// Set only by plan import.
    pub risk: Option<Risk>,
    pub risk_reason: Option<String>,
    /// The plan version the item came from; `None` for items created with `add`.
    pub source_plan_version: Option<i64>,
}

impl NewItem {
    /// A backlog item with no checks. Nothing an agent captures is dispatched
    /// until the operator triages it `ready`.
    pub fn new(kind: ItemKind, title: &str) -> NewItem {
        NewItem {
            kind,
            title: title.to_string(),
            summary: None,
            spec: String::new(),
            criteria: String::new(),
            triage: Triage::Backlog,
            checks: Vec::new(),
            verify: Vec::new(),
            track: None,
            model_class: None,
            risk: None,
            risk_reason: None,
            source_plan_version: None,
        }
    }
}

/// One row of `edges`. `to` is an item, or a plan for `plan` edges.
#[derive(Debug, Clone, Serialize)]
pub struct Edge {
    pub from: ItemId,
    pub to: ItemId,
    #[serde(rename = "type")]
    pub edge_type: EdgeType,
    pub attrs: Value,
    pub created_at: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip<T: Named + std::fmt::Debug>() {
        for (name, value) in T::TABLE {
            assert_eq!(T::parse(name).unwrap(), *value);
            assert_eq!(value.as_str(), *name);
        }
        assert!(T::parse("bogus").is_err());
        assert_eq!(T::names().len(), T::TABLE.len());
    }

    #[test]
    fn every_enum_round_trips_through_its_names() {
        round_trip::<ItemKind>();
        round_trip::<State>();
        round_trip::<Triage>();
        round_trip::<Risk>();
        round_trip::<ModelClass>();
    }

    #[test]
    fn removed_names_are_gone() {
        assert!(ItemKind::parse("work_package").is_err());
        assert!(ItemKind::parse("wp").is_err());
        assert!(ItemKind::parse("todo").is_err());
        assert!(State::parse("accepted").is_err());
        assert!(State::parse("superseded").is_err());
        assert!(Triage::parse("shaping").is_err());
        assert!(Triage::parse("untriaged").is_err());
    }

    #[test]
    fn serde_names_match_the_database_names() {
        fn check<T: Named + Serialize>() {
            for (name, value) in T::TABLE {
                assert_eq!(serde_json::to_value(value).unwrap(), *name);
            }
        }
        check::<ItemKind>();
        check::<State>();
        check::<Triage>();
        check::<Risk>();
        check::<ModelClass>();
    }

    #[test]
    fn new_items_are_backlog_with_no_checks() {
        for kind in [ItemKind::Task, ItemKind::Operator] {
            let item = NewItem::new(kind, "x");
            assert_eq!(item.triage, Triage::Backlog);
            assert!(item.checks.is_empty());
        }
    }

    #[test]
    fn kinds_map_to_distinct_prefixes() {
        assert_eq!(ItemKind::Task.prefix(), Prefix::T);
        assert_eq!(ItemKind::Operator.prefix(), Prefix::Op);
    }
}
