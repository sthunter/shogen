//! Item operations: add, edit, list, the raw view and lifecycle verbs. The
//! CLI and, later, the board call these; nothing here knows about clap or
//! terminals.

pub mod lifecycle;

use std::collections::HashMap;

use rusqlite::Connection;
use serde::Serialize;
use serde_json::json;

use crate::derive::checks::{CheckScope, Registry, VERIFY_CHECK};
use crate::error::Error;
use crate::model::edges::EdgeType;
use crate::model::{
    Edge, Item, ItemId, ItemKind, ModelClass, Named, NewItem, Project, State, time,
};
use crate::store::{Store, edges, events, items};

// ----------------------------------------------------------------------- add

pub struct AddRequest {
    pub kind: ItemKind,
    pub title: String,
    pub summary: Option<String>,
    pub spec: String,
    pub criteria: String,
    pub depends: Vec<ItemId>,
    /// The item this one came from.
    pub from: Option<ItemId>,
    pub track: Option<String>,
    pub item_type: Option<String>,
    pub model: Option<ModelClass>,
    /// Explicit check names overriding the project default. `None` keeps the
    /// default (`[commit]` in a repo-backed project, `[]` outside a repo);
    /// `Some` replaces it (`[]` or `["none"]` / `[""]` clears all checks).
    pub checks: Option<Vec<String>>,
}

/// What `add` wrote: the item, plus the dependency edges that were created.
#[derive(Debug)]
pub struct Added {
    pub item: Item,
    pub depends: Vec<ItemId>,
    pub from: Option<ItemId>,
}

/// The operator is the only actor that may create operator items: they hold up
/// the items that depend on them, and only the operator creates gates.
pub use crate::model::OPERATOR;

/// The checks a new item starts with, resolved now and stored as is, so a
/// later package that adds a check kind never changes existing items.
/// A project with a repo defaults to `[commit]` (T-11); one without has no
/// default checks. Items created earlier keep what they were given.
pub(crate) fn default_checks(conn: &Connection, project: &Project) -> Result<Vec<String>, Error> {
    let repos = crate::store::projects::repos_of(conn, project.id)?;
    Ok(if repos.is_empty() {
        Vec::new()
    } else {
        vec![crate::derive::checks::COMMIT_CHECK.to_string()]
    })
}

/// Create a standalone item (`open`) and its edges, in one transaction.
/// Writes a `created` event, and an `edge_added` event for each edge.
pub fn add(
    store: &mut Store,
    project: &Project,
    req: AddRequest,
    actor: &str,
) -> Result<Added, Error> {
    if req.kind == ItemKind::Operator && actor != OPERATOR {
        return Err(Error::OperatorOnly {
            action: "create an operator item".to_string(),
            actor: actor.to_string(),
        });
    }
    let title = clean_title(&req.title)?;

    let mut new = NewItem::new(req.kind, &title);
    new.summary = clean_summary(req.summary.as_deref())?;
    new.spec = req.spec;
    new.criteria = req.criteria;
    // Operator items are the operator's own work: no commit to wait for.
    new.checks = match req.checks {
        Some(list) => clean_checks(&list, &Registry::builtin())?,
        None if req.kind == ItemKind::Task => default_checks(store.conn(), project)?,
        None => Vec::new(),
    };
    new.track = clean_opt(req.track);
    new.item_type = clean_opt(req.item_type);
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

        let from = match &req.from {
            Some(origin) if add_from_edge(tx, project.id, &id, origin, actor, &now)? => {
                Some(origin.clone())
            }
            _ => None,
        };

        Ok(Added {
            item,
            depends,
            from,
        })
    })
}

/// Add one `depends` edge and its event. `false` if it was already there.
fn add_depends_edge(
    conn: &rusqlite::Connection,
    project_id: i64,
    from: &ItemId,
    dep: &ItemId,
    actor: &str,
    now: &str,
) -> Result<bool, Error> {
    // Dependencies carry no attributes: each waits for its upstream to be accepted.
    let attrs = json!({});
    let created = edges::add_edge(conn, project_id, from, dep, EdgeType::Depends, &attrs, now)?;
    if created {
        events::insert(
            conn,
            project_id,
            Some(&from.to_string()),
            "edge_added",
            actor,
            &json!({ "type": "depends", "to": dep, "attrs": attrs }),
            now,
        )?;
    }
    Ok(created)
}

/// Attach `item` to the item it `origin`ated from, and write the event.
/// `false` if that attachment was already there.
fn add_from_edge(
    conn: &rusqlite::Connection,
    project_id: i64,
    item: &ItemId,
    origin: &ItemId,
    actor: &str,
    now: &str,
) -> Result<bool, Error> {
    let attrs = json!({});
    let created = edges::add_edge(conn, project_id, item, origin, EdgeType::From, &attrs, now)?;
    if created {
        events::insert(
            conn,
            project_id,
            Some(&item.to_string()),
            "edge_added",
            actor,
            &json!({ "type": "from", "to": origin, "attrs": attrs }),
            now,
        )?;
    }
    Ok(created)
}

/// What `edit --from` was asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FromChange {
    /// Attach to this item, replacing any current attachment.
    Set(ItemId),
    /// Remove the attachment.
    Clear,
}

// ---------------------------------------------------------------------- edit

/// Every field is optional; only the ones given change.
#[derive(Default)]
pub struct EditRequest {
    pub title: Option<String>,
    /// An empty string clears the summary.
    pub summary: Option<String>,
    pub spec: Option<String>,
    pub criteria: Option<String>,
    /// An empty string clears the track.
    pub track: Option<String>,
    /// An empty string clears the item type.
    pub item_type: Option<String>,
    pub model: Option<ModelClass>,
    pub add_depends: Vec<ItemId>,
    pub remove_depends: Vec<ItemId>,
    pub from: Option<FromChange>,
}

impl EditRequest {
    fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.summary.is_none()
            && self.spec.is_none()
            && self.criteria.is_none()
            && self.track.is_none()
            && self.item_type.is_none()
            && self.model.is_none()
            && self.add_depends.is_empty()
            && self.remove_depends.is_empty()
            && self.from.is_none()
    }

    /// Whether anything besides the `from` attachment is being changed.
    /// The attachment isn't plan content, so it may be edited on plan items.
    fn touches_content(&self) -> bool {
        self.title.is_some()
            || self.summary.is_some()
            || self.spec.is_some()
            || self.criteria.is_some()
            || self.track.is_some()
            || self.item_type.is_some()
            || self.model.is_some()
            || !self.add_depends.is_empty()
            || !self.remove_depends.is_empty()
    }
}

#[derive(Debug)]
pub struct Edited {
    pub item: Item,
    /// Names of the fields whose value actually changed.
    pub fields: Vec<&'static str>,
    pub depends_added: Vec<ItemId>,
    pub depends_removed: Vec<ItemId>,
    /// The item it is now attached to, when this edit changed that.
    pub from_set: Option<ItemId>,
    /// The item it was detached from, when this edit removed or replaced that.
    pub from_removed: Option<ItemId>,
}

impl Edited {
    pub fn changed(&self) -> bool {
        !self.fields.is_empty()
            || !self.depends_added.is_empty()
            || !self.depends_removed.is_empty()
            || self.from_set.is_some()
            || self.from_removed.is_some()
    }
}

/// Change an item. Writes nothing when the edit changes nothing. Field
/// changes get one `edited` event; each dependency change gets its own
/// `edge_added` / `edge_removed` event. An item that came from a plan is
/// refused with `plan_owned` (it changes only through the plan), except for
/// its `from` attachment.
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
        if before.source_plan_version.is_some() && req.touches_content() {
            return Err(Error::PlanOwned { id: id.to_string() });
        }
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
        if req.summary.is_some() {
            item.summary = clean_summary(req.summary.as_deref())?;
        }
        if req.track.is_some() {
            item.track = clean_opt(req.track.clone());
        }
        if req.item_type.is_some() {
            item.item_type = clean_opt(req.item_type.clone());
        }
        if let Some(model) = req.model {
            item.model_class = Some(model);
        }

        if item.title != before.title {
            fields.push("title");
            changed_values.insert("title".into(), json!(item.title));
        }
        if item.summary != before.summary {
            fields.push("summary");
            changed_values.insert("summary".into(), json!(item.summary));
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
        if item.item_type != before.item_type {
            fields.push("type");
            changed_values.insert("type".into(), json!(item.item_type));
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

        // The attachment: one `from` per item, so a new one replaces the old.
        let current = edges::edges_out(tx, project.id, id)?
            .into_iter()
            .find(|e| e.edge_type == EdgeType::From)
            .map(|e| e.to);
        let mut from_set = None;
        let mut from_removed = None;
        if let Some(change) = &req.from {
            let wanted = match change {
                FromChange::Set(origin) => Some(origin),
                FromChange::Clear => None,
            };
            if current.as_ref() != wanted {
                if let Some(old) = &current {
                    edges::remove_edge(tx, project.id, id, old, EdgeType::From)?;
                    events::insert(
                        tx,
                        project.id,
                        Some(&id.to_string()),
                        "edge_removed",
                        actor,
                        &json!({ "type": "from", "to": old }),
                        &now,
                    )?;
                    from_removed = Some(old.clone());
                }
                if let Some(origin) = wanted {
                    add_from_edge(tx, project.id, id, origin, actor, &now)?;
                    from_set = Some(origin.clone());
                }
            }
        }

        let edges_changed = !depends_added.is_empty() || !depends_removed.is_empty();
        if !fields.is_empty() || edges_changed {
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
            from_set,
            from_removed,
        })
    })
}

// ---------------------------------------------------------------------- list

/// All filters must match.
#[derive(Debug, Default)]
pub struct ListFilter {
    pub state: Option<State>,
    pub plan: Option<ItemId>,
    pub track: Option<String>,
    pub item_type: Option<String>,
    pub model: Option<ModelClass>,
}

pub fn list(store: &Store, project: &Project, filter: &ListFilter) -> Result<Vec<Item>, Error> {
    let conn = store.conn();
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
                && filter.model.is_none_or(|m| item.model_class == Some(m))
                && filter
                    .track
                    .as_ref()
                    .is_none_or(|t| item.track.as_ref() == Some(t))
                && filter
                    .item_type
                    .as_ref()
                    .is_none_or(|t| item.item_type.as_ref() == Some(t))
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

/// A summary is one line of at most 120 characters. `None` and a blank
/// value both mean "no summary".
fn clean_summary(summary: Option<&str>) -> Result<Option<String>, Error> {
    let Some(summary) = summary.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if summary.contains('\n') || summary.contains('\r') {
        return Err(Error::Usage {
            message: "--summary must be a single line".to_string(),
        });
    }
    let len = summary.chars().count();
    if len > MAX_SUMMARY_CHARS {
        return Err(Error::Usage {
            message: format!("--summary is {len} characters; the limit is {MAX_SUMMARY_CHARS}"),
        });
    }
    Ok(Some(summary.to_string()))
}

const MAX_SUMMARY_CHARS: usize = 120;

/// Trim whitespace; a blank value means "none" (used for `track` and `type`).
fn clean_opt(value: Option<String>) -> Option<String> {
    value
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

/// Validate and normalize an explicit check list for a standalone item.
///
/// An empty list, `[""]`, or `["none"]` clears all checks (`[]`). Otherwise
/// every name must be an item-scoped check other than `verify` (standalone
/// items have no declared verify commands), deduplicated in order.
fn clean_checks(raw: &[String], registry: &Registry) -> Result<Vec<String>, Error> {
    if raw.is_empty() || (raw.len() == 1 && raw[0].trim().is_empty()) {
        return Ok(Vec::new());
    }
    let mut saw_none = false;
    let mut out = Vec::new();
    for entry in raw {
        let name = entry.trim();
        if name.is_empty() {
            return Err(Error::InvalidValue {
                field: "checks".to_string(),
                message: "check name cannot be empty".to_string(),
            });
        }
        if name == "none" {
            saw_none = true;
            continue;
        }
        if name == VERIFY_CHECK {
            return Err(Error::InvalidValue {
                field: "checks".to_string(),
                message:
                    "\"verify\" cannot be used on standalone items (they have no declared verify commands)"
                        .to_string(),
            });
        }
        match registry.scope_of(name) {
            Some(CheckScope::Item) => {
                if !out.iter().any(|existing| existing == name) {
                    out.push(name.to_string());
                }
            }
            Some(CheckScope::Plan) => {
                return Err(Error::InvalidValue {
                    field: "checks".to_string(),
                    message: format!("{name:?} is a plan check; it cannot be used on an item"),
                });
            }
            None => {
                let allowed = registry
                    .names(CheckScope::Item)
                    .into_iter()
                    .filter(|&n| n != VERIFY_CHECK)
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(Error::InvalidValue {
                    field: "checks".to_string(),
                    message: format!("{name:?} is not a known check (allowed: {allowed}, or none)"),
                });
            }
        }
    }
    if saw_none {
        if !out.is_empty() {
            return Err(Error::InvalidValue {
                field: "checks".to_string(),
                message: "\"none\" cannot be combined with other checks".to_string(),
            });
        }
        return Ok(Vec::new());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, f: impl FnOnce(&mut Item)) -> Item {
        let mut it = Item {
            id: ItemId::parse(id).unwrap(),
            kind: ItemKind::Task,
            title: id.to_string(),
            summary: None,
            spec: String::new(),
            criteria: String::new(),
            state: State::Open,
            checks: vec![],
            verify: Vec::new(),
            risk: None,
            risk_reason: None,
            track: None,
            item_type: None,
            model_class: None,
            owner: None,
            claimed_at: None,
            source_plan_version: None,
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
                i.track = Some("core".into());
                i.item_type = Some("fix".into());
                i.model_class = Some(ModelClass::Standard);
            }),
            item("T-2", |i| {
                i.state = State::Done;
                i.track = Some("core".into());
                i.model_class = Some(ModelClass::Advanced);
            }),
            item("T-3", |i| {
                i.state = State::Open;
                i.track = Some("site".into());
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
                name: "plan + state",
                filter: ListFilter {
                    plan: plan("PLAN-1"),
                    state: Some(State::Open),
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
                    plan: plan("PLAN-1"),
                    track: Some("core".into()),
                    item_type: Some("fix".into()),
                    model: Some(ModelClass::Standard),
                },
                want: &["T-1"],
            },
            Case {
                name: "type",
                filter: ListFilter {
                    item_type: Some("fix".into()),
                    ..Default::default()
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

    #[test]
    fn summaries_are_one_short_line() {
        let long = "x".repeat(121);
        let max = "é".repeat(120); // 120 characters, 240 bytes
        let accepted = [
            (None, None),
            (Some("   "), None),
            (Some(" one line "), Some("one line")),
            (Some(max.as_str()), Some(max.as_str())),
        ];
        for (input, want) in accepted {
            assert_eq!(clean_summary(input).unwrap().as_deref(), want, "{input:?}");
        }
        for input in [long.as_str(), "two\nlines", "cr\rhere"] {
            let err = clean_summary(Some(input)).unwrap_err();
            assert_eq!(err.code(), "usage", "{input:?}");
        }
    }

    #[test]
    fn clean_checks_validates_and_deduplicates() {
        let reg = Registry::builtin();
        let vec_of = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();

        let accepted: &[(&[&str], &[&str])] = &[
            (&[], &[]),
            (&[""], &[]),
            (&["   "], &[]),
            (&["none"], &[]),
            (&[" none "], &[]),
            (&["none", "none"], &[]),
            (&["commit"], &["commit"]),
            (&["commit", "merged"], &["commit", "merged"]),
            (&["merged", "commit", "merged"], &["merged", "commit"]),
            (&[" commit ", " merged "], &["commit", "merged"]),
        ];
        for (input, want) in accepted {
            let got = clean_checks(&vec_of(input), &reg).unwrap();
            assert_eq!(got, vec_of(want), "{input:?}");
        }

        let rejected: &[&[&str]] = &[
            &["none", "commit"],
            &["commit", "none"],
            &["operator"],
            &["verify"],
            &["commit", "verify"],
            &["unknown"],
            &["commit", ""],
            &["", ""],
        ];
        for input in rejected {
            let err = clean_checks(&vec_of(input), &reg).unwrap_err();
            assert_eq!(err.code(), "invalid_value", "{input:?}: {err}");
            assert_eq!(err.details()["field"], "checks", "{input:?}: {err}");
        }
    }
}
