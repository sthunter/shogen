//! Item operations: add, edit, list and the raw view. The CLI and, later,
//! the board call these; nothing here knows about clap or terminals.

use std::collections::HashMap;

use serde::Serialize;
use serde_json::json;

use crate::error::Error;
use crate::model::edges::EdgeType;
use crate::model::{
    DepRef, Edge, Item, ItemId, ItemKind, ModelClass, Named, NewItem, Project, State, Triage, time,
};
use crate::store::{Store, edges, events, items};

// ----------------------------------------------------------------------- add

pub struct AddRequest {
    pub kind: ItemKind,
    pub title: String,
    pub spec: String,
    pub criteria: String,
    pub depends: Vec<DepRef>,
    pub plan: Option<ItemId>,
    pub track: Option<String>,
    pub tags: Vec<String>,
    pub priority: i64,
    pub model: Option<ModelClass>,
}

/// What `add` wrote: the item, plus the edges that were created.
#[derive(Debug)]
pub struct Added {
    pub item: Item,
    pub depends: Vec<DepRef>,
    /// The plan and the `ord` the item got in it.
    pub plan: Option<(ItemId, i64)>,
}

/// Create an item (`open`, `untriaged`) and its edges, in one transaction.
/// Writes a `created` event, and an `edge_added` event for each edge.
pub fn add(
    store: &mut Store,
    project: &Project,
    req: AddRequest,
    actor: &str,
) -> Result<Added, Error> {
    let title = clean_title(&req.title)?;
    let tags = clean_tags(&req.tags)?;

    let mut new = NewItem::new(req.kind, &title);
    new.spec = req.spec;
    new.criteria = req.criteria;
    new.track = clean_track(req.track);
    new.tags = tags;
    new.priority = req.priority;
    new.model_class = req.model;

    store.write(|tx| {
        let now = time::now();
        let id = items::allocate_id(tx, project.id, req.kind.prefix())?;
        let item = items::insert_item(tx, project.id, &id, &new, &now)?;
        events::insert(
            tx,
            project.id,
            Some(&id.to_string()),
            "created",
            actor,
            &json!({ "kind": req.kind.as_str(), "title": title }),
            &now,
        )?;

        let mut depends = Vec::new();
        for dep in &req.depends {
            if add_depends_edge(tx, project.id, &id, dep, actor, &now)? {
                depends.push(dep.clone());
            }
        }

        let mut plan = None;
        if let Some(plan_id) = &req.plan {
            let ord = edges::next_plan_ord(tx, project.id, plan_id)?;
            let attrs = json!({ "ord": ord });
            if edges::add_edge(tx, project.id, &id, plan_id, EdgeType::Plan, &attrs, &now)? {
                events::insert(
                    tx,
                    project.id,
                    Some(&id.to_string()),
                    "edge_added",
                    actor,
                    &json!({ "type": "plan", "to": plan_id, "attrs": attrs }),
                    &now,
                )?;
                plan = Some((plan_id.clone(), ord));
            }
        }
        Ok(Added {
            item,
            depends,
            plan,
        })
    })
}

/// Add one `depends` edge and its event. `false` if it was already there.
fn add_depends_edge(
    conn: &rusqlite::Connection,
    project_id: i64,
    from: &ItemId,
    dep: &DepRef,
    actor: &str,
    now: &str,
) -> Result<bool, Error> {
    let attrs = json!({ "until": dep.until.as_str() });
    let created = edges::add_edge(
        conn,
        project_id,
        from,
        &dep.id,
        EdgeType::Depends,
        &attrs,
        now,
    )?;
    if created {
        events::insert(
            conn,
            project_id,
            Some(&from.to_string()),
            "edge_added",
            actor,
            &json!({ "type": "depends", "to": dep.id, "attrs": attrs }),
            now,
        )?;
    }
    Ok(created)
}

// ---------------------------------------------------------------------- edit

/// Every field is optional; only the ones given change.
#[derive(Default)]
pub struct EditRequest {
    pub title: Option<String>,
    pub spec: Option<String>,
    pub criteria: Option<String>,
    /// An empty string clears the track.
    pub track: Option<String>,
    pub tags_add: Vec<String>,
    pub tags_remove: Vec<String>,
    pub priority: Option<i64>,
    pub model: Option<ModelClass>,
    pub add_depends: Vec<DepRef>,
    pub remove_depends: Vec<ItemId>,
}

impl EditRequest {
    fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.spec.is_none()
            && self.criteria.is_none()
            && self.track.is_none()
            && self.tags_add.is_empty()
            && self.tags_remove.is_empty()
            && self.priority.is_none()
            && self.model.is_none()
            && self.add_depends.is_empty()
            && self.remove_depends.is_empty()
    }
}

#[derive(Debug)]
pub struct Edited {
    pub item: Item,
    /// Names of the fields whose value actually changed.
    pub fields: Vec<&'static str>,
    pub depends_added: Vec<DepRef>,
    pub depends_removed: Vec<ItemId>,
}

impl Edited {
    pub fn changed(&self) -> bool {
        !self.fields.is_empty()
            || !self.depends_added.is_empty()
            || !self.depends_removed.is_empty()
    }
}

/// Change an item. Writes nothing when the edit changes nothing. Field
/// changes get one `edited` event; each dependency change gets its own
/// `edge_added` / `edge_removed` event. Editing an item that came from a plan
/// sets `locally_edited` (WP-8 uses it to detect conflicts on re-import).
pub fn edit(
    store: &mut Store,
    project: &Project,
    id: &ItemId,
    req: EditRequest,
    actor: &str,
) -> Result<Edited, Error> {
    if req.is_empty() {
        return Err(Error::NothingToEdit);
    }

    store.write(|tx| {
        let before = items::find_item(tx, project.id, id)?
            .ok_or_else(|| Error::ItemNotFound { id: id.to_string() })?;
        let now = time::now();
        let mut item = before.clone();
        let mut fields: Vec<&'static str> = Vec::new();
        let mut changed_values = serde_json::Map::new();

        if let Some(title) = &req.title {
            item.title = clean_title(title)?;
        }
        if let Some(spec) = req.spec {
            item.spec = spec;
        }
        if let Some(criteria) = req.criteria {
            item.criteria = criteria;
        }
        if req.track.is_some() {
            item.track = clean_track(req.track.clone());
        }
        if let Some(priority) = req.priority {
            item.priority = priority;
        }
        if let Some(model) = req.model {
            item.model_class = Some(model);
        }
        for tag in clean_tags(&req.tags_add)? {
            if !item.tags.contains(&tag) {
                item.tags.push(tag);
            }
        }
        let tags_remove = clean_tags(&req.tags_remove)?;
        item.tags.retain(|t| !tags_remove.contains(t));

        if item.title != before.title {
            fields.push("title");
            changed_values.insert("title".into(), json!(item.title));
        }
        if item.spec != before.spec {
            fields.push("spec");
            changed_values.insert("spec".into(), json!(item.spec));
        }
        if item.criteria != before.criteria {
            fields.push("criteria");
            changed_values.insert("criteria".into(), json!(item.criteria));
        }
        if item.track != before.track {
            fields.push("track");
            changed_values.insert("track".into(), json!(item.track));
        }
        if item.tags != before.tags {
            fields.push("tags");
            changed_values.insert("tags".into(), json!(item.tags));
        }
        if item.priority != before.priority {
            fields.push("priority");
            changed_values.insert("priority".into(), json!(item.priority));
        }
        if item.model_class != before.model_class {
            fields.push("model");
            changed_values.insert("model".into(), json!(item.model_class));
        }

        // Dependencies. Removals first, so "swap A for B" can't trip the
        // cycle check on an edge that is about to go away.
        let mut depends_removed = Vec::new();
        for target in &req.remove_depends {
            if edges::remove_edge(tx, project.id, id, target, EdgeType::Depends)? {
                events::insert(
                    tx,
                    project.id,
                    Some(&id.to_string()),
                    "edge_removed",
                    actor,
                    &json!({ "type": "depends", "to": target }),
                    &now,
                )?;
                depends_removed.push(target.clone());
            }
        }
        let mut depends_added = Vec::new();
        for dep in &req.add_depends {
            if add_depends_edge(tx, project.id, id, dep, actor, &now)? {
                depends_added.push(dep.clone());
            }
        }

        let edges_changed = !depends_added.is_empty() || !depends_removed.is_empty();
        if !fields.is_empty() || edges_changed {
            if item.source_plan_version.is_some() {
                item.locally_edited = true;
            }
            items::update_item(tx, project.id, &item, &now)?;
            item.updated_at = now.clone();
        }
        if !fields.is_empty() {
            events::insert(
                tx,
                project.id,
                Some(&id.to_string()),
                "edited",
                actor,
                &json!({ "changed": changed_values }),
                &now,
            )?;
        }
        Ok(Edited {
            item,
            fields,
            depends_added,
            depends_removed,
        })
    })
}

// ---------------------------------------------------------------------- list

/// All filters must match. Tags: the item must carry every tag listed.
#[derive(Debug, Default)]
pub struct ListFilter {
    pub state: Option<State>,
    pub triage: Option<Triage>,
    pub plan: Option<ItemId>,
    pub track: Option<String>,
    pub tags: Vec<String>,
    pub model: Option<ModelClass>,
}

pub fn list(store: &Store, project: &Project, filter: &ListFilter) -> Result<Vec<Item>, Error> {
    let conn = store.conn();
    // Tags are matched the way they are stored: trimmed.
    let filter = ListFilter {
        state: filter.state,
        triage: filter.triage,
        plan: filter.plan.clone(),
        track: filter.track.clone(),
        tags: clean_tags(&filter.tags)?,
        model: filter.model,
    };
    let filter = &filter;
    let all = items::all_items(conn, project.id)?;
    let plan_of = if filter.plan.is_some() {
        items::plan_of_items(conn, project.id)?
    } else {
        HashMap::new()
    };
    Ok(filter_items(all, filter, &plan_of))
}

/// The pure part of `list`, so filter combinations can be tested without a store.
pub fn filter_items(
    items: Vec<Item>,
    filter: &ListFilter,
    plan_of: &HashMap<ItemId, ItemId>,
) -> Vec<Item> {
    items
        .into_iter()
        .filter(|item| {
            filter.state.is_none_or(|s| item.state == s)
                && filter.triage.is_none_or(|t| item.triage == t)
                && filter.model.is_none_or(|m| item.model_class == Some(m))
                && filter
                    .track
                    .as_ref()
                    .is_none_or(|t| item.track.as_ref() == Some(t))
                && filter.tags.iter().all(|t| item.tags.contains(t))
                && filter
                    .plan
                    .as_ref()
                    .is_none_or(|p| plan_of.get(&item.id) == Some(p))
        })
        .collect()
}

// ------------------------------------------------------------------ show raw

/// Every field of an item plus its edges in both directions.
#[derive(Debug, Serialize)]
pub struct RawItem {
    pub item: Item,
    pub edges_out: Vec<Edge>,
    pub edges_in: Vec<Edge>,
}

pub fn show_raw(store: &Store, project: &Project, id: &ItemId) -> Result<RawItem, Error> {
    let conn = store.conn();
    let item = items::find_item(conn, project.id, id)?
        .ok_or_else(|| Error::ItemNotFound { id: id.to_string() })?;
    Ok(RawItem {
        item,
        edges_out: edges::edges_out(conn, project.id, id)?,
        edges_in: edges::edges_in(conn, project.id, id)?,
    })
}

// ------------------------------------------------------------------- helpers

fn clean_title(title: &str) -> Result<String, Error> {
    let title = title.trim();
    if title.is_empty() {
        return Err(Error::InvalidValue {
            field: "title".to_string(),
            message: "a title cannot be empty".to_string(),
        });
    }
    Ok(title.to_string())
}

fn clean_tags(tags: &[String]) -> Result<Vec<String>, Error> {
    let mut out: Vec<String> = Vec::new();
    for tag in tags {
        let tag = tag.trim();
        if tag.is_empty() {
            return Err(Error::InvalidValue {
                field: "tag".to_string(),
                message: "a tag cannot be empty".to_string(),
            });
        }
        if !out.iter().any(|t| t == tag) {
            out.push(tag.to_string());
        }
    }
    Ok(out)
}

/// A blank track means "no track".
fn clean_track(track: Option<String>) -> Option<String> {
    track
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AcceptanceMode, ReviewMode};

    fn item(id: &str, f: impl FnOnce(&mut Item)) -> Item {
        let mut it = Item {
            id: ItemId::parse(id).unwrap(),
            kind: ItemKind::Todo,
            title: id.to_string(),
            spec: String::new(),
            criteria: String::new(),
            state: State::Open,
            triage: Triage::Untriaged,
            review_mode: ReviewMode::None,
            acceptance_mode: AcceptanceMode::None,
            track: None,
            tags: vec![],
            priority: 0,
            model_class: None,
            owner: None,
            claimed_at: None,
            done_at: None,
            source_plan_version: None,
            locally_edited: false,
            created_at: String::new(),
            updated_at: String::new(),
        };
        f(&mut it);
        it
    }

    fn ids(items: &[Item]) -> Vec<String> {
        items.iter().map(|i| i.id.to_string()).collect()
    }

    #[test]
    fn filters_compose() {
        let all = vec![
            item("T-1", |i| {
                i.state = State::Open;
                i.triage = Triage::Ready;
                i.track = Some("core".into());
                i.tags = vec!["a".into(), "b".into()];
                i.model_class = Some(ModelClass::Standard);
            }),
            item("T-2", |i| {
                i.state = State::Done;
                i.triage = Triage::Ready;
                i.track = Some("core".into());
                i.tags = vec!["a".into()];
                i.model_class = Some(ModelClass::Advanced);
            }),
            item("T-3", |i| {
                i.state = State::Open;
                i.triage = Triage::Backlog;
                i.track = Some("site".into());
                i.tags = vec!["b".into()];
            }),
            item("T-4", |_| {}),
        ];
        let plan_of: HashMap<ItemId, ItemId> =
            [("T-1", "PLAN-1"), ("T-3", "PLAN-1"), ("T-2", "PLAN-2")]
                .iter()
                .map(|(a, b)| (ItemId::parse(a).unwrap(), ItemId::parse(b).unwrap()))
                .collect();
        let plan = |s: &str| Some(ItemId::parse(s).unwrap());

        struct Case {
            name: &'static str,
            filter: ListFilter,
            want: &'static [&'static str],
        }
        let cases = [
            Case {
                name: "no filter",
                filter: ListFilter::default(),
                want: &["T-1", "T-2", "T-3", "T-4"],
            },
            Case {
                name: "state",
                filter: ListFilter {
                    state: Some(State::Open),
                    ..Default::default()
                },
                want: &["T-1", "T-3", "T-4"],
            },
            Case {
                name: "triage",
                filter: ListFilter {
                    triage: Some(Triage::Ready),
                    ..Default::default()
                },
                want: &["T-1", "T-2"],
            },
            Case {
                name: "state + triage",
                filter: ListFilter {
                    state: Some(State::Open),
                    triage: Some(Triage::Ready),
                    ..Default::default()
                },
                want: &["T-1"],
            },
            Case {
                name: "track",
                filter: ListFilter {
                    track: Some("core".into()),
                    ..Default::default()
                },
                want: &["T-1", "T-2"],
            },
            Case {
                name: "track + state",
                filter: ListFilter {
                    track: Some("core".into()),
                    state: Some(State::Done),
                    ..Default::default()
                },
                want: &["T-2"],
            },
            Case {
                name: "one tag",
                filter: ListFilter {
                    tags: vec!["a".into()],
                    ..Default::default()
                },
                want: &["T-1", "T-2"],
            },
            Case {
                name: "two tags need both",
                filter: ListFilter {
                    tags: vec!["a".into(), "b".into()],
                    ..Default::default()
                },
                want: &["T-1"],
            },
            Case {
                name: "model",
                filter: ListFilter {
                    model: Some(ModelClass::Advanced),
                    ..Default::default()
                },
                want: &["T-2"],
            },
            Case {
                name: "plan",
                filter: ListFilter {
                    plan: plan("PLAN-1"),
                    ..Default::default()
                },
                want: &["T-1", "T-3"],
            },
            Case {
                name: "plan + state + tag",
                filter: ListFilter {
                    plan: plan("PLAN-1"),
                    state: Some(State::Open),
                    tags: vec!["b".into()],
                    ..Default::default()
                },
                want: &["T-1", "T-3"],
            },
            Case {
                name: "plan + track",
                filter: ListFilter {
                    plan: plan("PLAN-1"),
                    track: Some("site".into()),
                    ..Default::default()
                },
                want: &["T-3"],
            },
            Case {
                name: "everything",
                filter: ListFilter {
                    state: Some(State::Open),
                    triage: Some(Triage::Ready),
                    plan: plan("PLAN-1"),
                    track: Some("core".into()),
                    tags: vec!["a".into()],
                    model: Some(ModelClass::Standard),
                },
                want: &["T-1"],
            },
            Case {
                name: "contradiction",
                filter: ListFilter {
                    state: Some(State::Done),
                    plan: plan("PLAN-1"),
                    ..Default::default()
                },
                want: &[],
            },
            Case {
                name: "no such plan",
                filter: ListFilter {
                    plan: plan("PLAN-9"),
                    ..Default::default()
                },
                want: &[],
            },
        ];
        for case in cases {
            let got = ids(&filter_items(all.clone(), &case.filter, &plan_of));
            assert_eq!(got, case.want, "{}", case.name);
        }
    }
}
