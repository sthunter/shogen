//! The backlog as `shogen backlog` lists it: one row per backlog item, with
//! what it still waits on and the item it came from.

use serde::Serialize;

use super::columns::Placement;
use super::{Evaluation, Snapshot};
use crate::model::ItemId;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BacklogRow {
    pub id: ItemId,
    #[serde(rename = "type")]
    pub item_type: Option<String>,
    pub title: String,
    pub summary: Option<String>,
    /// Dependencies that are not accepted yet, in ID order.
    pub needs: Vec<ItemId>,
    /// The item this one is attached to.
    pub from: Option<ItemId>,
}

impl BacklogRow {
    /// What the line says about the item: the summary, else the title.
    pub fn text(&self) -> &str {
        self.summary.as_deref().unwrap_or(&self.title)
    }
}

/// Every item placed in the backlog (the same set `status` counts), by ID.
pub fn backlog(snapshot: &Snapshot, eval: &Evaluation) -> Vec<BacklogRow> {
    snapshot
        .items
        .values()
        .filter(|item| eval.item(&item.id).map(|v| v.placement) == Some(Placement::Backlog))
        .map(|item| {
            let mut needs: Vec<ItemId> = snapshot
                .upstreams(&item.id)
                .into_iter()
                .filter(|up| !eval.item(up).is_some_and(|v| v.accepted))
                .cloned()
                .collect();
            needs.sort();
            BacklogRow {
                id: item.id.clone(),
                item_type: item.item_type.clone(),
                title: item.title.clone(),
                summary: item.summary.clone(),
                needs,
                from: snapshot.from_of.get(&item.id).cloned(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::derive::evaluate;
    use crate::derive::fixture::{Fx, id, ids, test_registry};
    use crate::model::State;

    #[test]
    fn lists_backlog_items_with_unaccepted_needs_and_origin() {
        let snap = Fx::new()
            .plan("PLAN-1", &[])
            .item("T-1", |i| i.state = State::Done)
            .item("T-2", |_| {})
            .in_plan("T-1", "PLAN-1", 1)
            .in_plan("T-2", "PLAN-1", 2)
            .item("T-3", |i| {
                i.summary = Some("Three".into());
            })
            .item("T-4", |_| {})
            .dep("T-3", "T-1")
            .dep("T-3", "T-2")
            .from("T-4", "T-3")
            .build();
        let eval = evaluate(&snap, &test_registry(), jiff::Timestamp::UNIX_EPOCH);
        let rows = backlog(&snap, &eval);
        assert_eq!(ids(rows.iter().map(|r| &r.id)), ["T-3", "T-4"]);
        assert_eq!(rows[0].text(), "Three");
        assert_eq!(ids(&rows[0].needs), ["T-2"]);
        assert_eq!(rows[0].from, None);
        assert_eq!(rows[1].text(), "Title of T-4");
        assert!(rows[1].needs.is_empty());
        assert_eq!(rows[1].from, Some(id("T-3")));
    }
}
