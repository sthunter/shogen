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
    WorkPackage,
    Todo,
}

impl Named for ItemKind {
    const WHAT: &'static str = "kind";
    const TABLE: &'static [(&'static str, ItemKind)] = &[
        ("work_package", ItemKind::WorkPackage),
        ("todo", ItemKind::Todo),
    ];
}

impl ItemKind {
    /// Work packages are `WP-n`, todos `T-n`.
    pub fn prefix(self) -> Prefix {
        match self {
            ItemKind::WorkPackage => Prefix::Wp,
            ItemKind::Todo => Prefix::T,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Open,
    InProgress,
    Done,
    Accepted,
    Cancelled,
    Superseded,
}

impl Named for State {
    const WHAT: &'static str = "state";
    const TABLE: &'static [(&'static str, State)] = &[
        ("open", State::Open),
        ("in_progress", State::InProgress),
        ("done", State::Done),
        ("accepted", State::Accepted),
        ("cancelled", State::Cancelled),
        ("superseded", State::Superseded),
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Triage {
    Untriaged,
    Ready,
    Backlog,
    Shaping,
}

impl Named for Triage {
    const WHAT: &'static str = "triage";
    const TABLE: &'static [(&'static str, Triage)] = &[
        ("untriaged", Triage::Untriaged),
        ("ready", Triage::Ready),
        ("backlog", Triage::Backlog),
        ("shaping", Triage::Shaping),
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ReviewMode {
    #[serde(rename = "none")]
    None,
    #[serde(rename = "agent")]
    Agent,
    #[serde(rename = "agent+operator")]
    AgentAndOperator,
}

impl Named for ReviewMode {
    const WHAT: &'static str = "review";
    const TABLE: &'static [(&'static str, ReviewMode)] = &[
        ("none", ReviewMode::None),
        ("agent", ReviewMode::Agent),
        ("agent+operator", ReviewMode::AgentAndOperator),
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AcceptanceMode {
    Operator,
    None,
}

impl Named for AcceptanceMode {
    const WHAT: &'static str = "acceptance";
    const TABLE: &'static [(&'static str, AcceptanceMode)] = &[
        ("operator", AcceptanceMode::Operator),
        ("none", AcceptanceMode::None),
    ];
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
    pub spec: String,
    pub criteria: String,
    pub state: State,
    pub triage: Triage,
    pub review_mode: ReviewMode,
    pub acceptance_mode: AcceptanceMode,
    pub track: Option<String>,
    pub tags: Vec<String>,
    pub priority: i64,
    #[serde(rename = "model")]
    pub model_class: Option<ModelClass>,
    pub owner: Option<String>,
    pub claimed_at: Option<String>,
    pub done_at: Option<String>,
    pub source_plan_version: Option<i64>,
    pub locally_edited: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// What the store needs to insert an item. New items are always `open`.
#[derive(Debug, Clone)]
pub struct NewItem {
    pub kind: ItemKind,
    pub title: String,
    pub spec: String,
    pub criteria: String,
    pub triage: Triage,
    pub review_mode: ReviewMode,
    pub acceptance_mode: AcceptanceMode,
    pub track: Option<String>,
    pub tags: Vec<String>,
    pub priority: i64,
    pub model_class: Option<ModelClass>,
}

impl NewItem {
    /// An untriaged item with the plan format's defaults for its kind: work
    /// packages get agent + operator review and operator acceptance, todos get
    /// neither.
    pub fn new(kind: ItemKind, title: &str) -> NewItem {
        let (review_mode, acceptance_mode) = match kind {
            ItemKind::WorkPackage => (ReviewMode::AgentAndOperator, AcceptanceMode::Operator),
            ItemKind::Todo => (ReviewMode::None, AcceptanceMode::None),
        };
        NewItem {
            kind,
            title: title.to_string(),
            spec: String::new(),
            criteria: String::new(),
            triage: Triage::Untriaged,
            review_mode,
            acceptance_mode,
            track: None,
            tags: Vec::new(),
            priority: 0,
            model_class: None,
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
        round_trip::<ReviewMode>();
        round_trip::<AcceptanceMode>();
        round_trip::<ModelClass>();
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
        check::<ReviewMode>();
        check::<AcceptanceMode>();
        check::<ModelClass>();
    }

    #[test]
    fn new_item_defaults_follow_the_kind() {
        let wp = NewItem::new(ItemKind::WorkPackage, "x");
        assert_eq!(wp.review_mode, ReviewMode::AgentAndOperator);
        assert_eq!(wp.acceptance_mode, AcceptanceMode::Operator);
        let todo = NewItem::new(ItemKind::Todo, "x");
        assert_eq!(todo.review_mode, ReviewMode::None);
        assert_eq!(todo.acceptance_mode, AcceptanceMode::None);
        assert_eq!(todo.triage, Triage::Untriaged);
    }
}
