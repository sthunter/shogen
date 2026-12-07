//! Validation: turn a `ParsedPlan` into a `PlanSpec`, collecting every
//! problem (with its line) rather than stopping at the first.
//!
//! Pure: the store's side (existing items, dependency edges, plans) comes in
//! as a snapshot, and the check names come from the registry passed in.

use std::collections::{BTreeMap, BTreeSet};

use yaml_serde::Value;

use super::keys::{self, Allowed, KeyDefault, KeySpec, Scope};
use super::parse::{ParsedItem, ParsedPlan, YamlBlock};
use super::{ItemSpec, NewId, PlanHeader, PlanSpec, Problem, Roles, roles};
use crate::derive::Snapshot;
use crate::derive::checks::VERIFY_CHECK;
use crate::derive::checks::{CheckScope, Registry};
use crate::model::command;
use crate::model::edges::find_cycle;
use crate::model::{ItemId, ItemKind, ModelClass, Named, Prefix, Risk, Triage};

/// A value that passed its key's shape check.
#[derive(Debug, Clone)]
enum Val {
    Text(String),
    Int(i64),
    List(Vec<String>),
}

/// The keys of one yaml block, shape-checked against the key table.
struct Fields<'a> {
    block: &'a YamlBlock,
    values: BTreeMap<&'static str, Val>,
}

impl Fields<'_> {
    fn text(&self, key: &str) -> Option<&str> {
        match self.values.get(key) {
            Some(Val::Text(t)) => Some(t),
            _ => None,
        }
    }

    fn int(&self, key: &str) -> Option<i64> {
        match self.values.get(key) {
            Some(Val::Int(n)) => Some(*n),
            _ => None,
        }
    }

    fn list(&self, key: &str) -> Option<&[String]> {
        match self.values.get(key) {
            Some(Val::List(l)) => Some(l),
            _ => None,
        }
    }

    /// Whether the block wrote `key` at all (valid or not). Defaults don't count.
    fn has(&self, key: &str) -> bool {
        self.block.map.get(key).is_some()
    }

    fn line(&self, key: &str) -> usize {
        self.block.line_of(key)
    }
}

fn describe(v: &Value) -> &'static str {
    match v {
        Value::Null => "nothing",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "text",
        Value::Sequence(_) => "a list",
        Value::Mapping(_) => "a mapping",
        Value::Tagged(_) => "a tagged value",
    }
}

/// Check one value's shape. `Err` is `(code, message)`.
fn shape(spec: &KeySpec, v: &Value) -> Result<Val, (&'static str, String)> {
    let key = spec.key;
    let wrong = |want: &str| {
        (
            "invalid_value",
            format!("{key} must be {want}, not {}", describe(v)),
        )
    };
    match spec.allowed {
        Allowed::Text | Allowed::Id => match v {
            Value::String(s) if s.trim().contains('\n') => {
                Err(("invalid_value", format!("{key} must be one line")))
            }
            Value::String(s) if s.trim().is_empty() => {
                Err(("invalid_value", format!("{key} is empty")))
            }
            Value::String(s) => Ok(Val::Text(s.trim().to_string())),
            _ => Err(wrong("text")),
        },
        Allowed::OneLine { max_chars } => {
            let code = if key == "summary" {
                "summary_invalid"
            } else {
                "invalid_value"
            };
            match v {
                Value::String(s) => {
                    let s = s.trim();
                    if s.contains('\n') {
                        Err((code, format!("{key} must be one line")))
                    } else if s.chars().count() > max_chars {
                        Err((
                            code,
                            format!(
                                "{key} is {} characters; the limit is {max_chars}",
                                s.chars().count()
                            ),
                        ))
                    } else if s.is_empty() {
                        Err((code, format!("{key} is empty")))
                    } else {
                        Ok(Val::Text(s.to_string()))
                    }
                }
                _ => Err(wrong("text")),
            }
        }
        Allowed::Integer => match v.as_i64() {
            Some(n) if n >= 1 => Ok(Val::Int(n)),
            _ => Err(wrong("a positive integer")),
        },
        Allowed::IdList | Allowed::CheckList => match v {
            Value::Sequence(seq) => {
                let mut out = Vec::new();
                for entry in seq {
                    match entry {
                        Value::String(s) => out.push(s.trim().to_string()),
                        other => {
                            return Err(wrong(&format!(
                                "a list of text, with no {}",
                                describe(other)
                            )));
                        }
                    }
                }
                Ok(Val::List(out))
            }
            _ => Err(wrong("a list, such as [a, b]")),
        },
        Allowed::CommandList => match v {
            Value::Sequence(seq) => {
                let mut out = Vec::new();
                for entry in seq {
                    let Value::String(s) = entry else {
                        return Err(wrong(&format!(
                            "a list of commands as text, with no {}",
                            describe(entry)
                        )));
                    };
                    let s = s.trim();
                    if s.contains('\n') {
                        return Err((
                            "invalid_value",
                            format!("{key}: each command must be one line"),
                        ));
                    }
                    if let Err(e) = command::split(s) {
                        let shown = if s.is_empty() {
                            String::new()
                        } else {
                            format!(" {s:?}")
                        };
                        return Err(("invalid_value", format!("{key}: command{shown}: {e}")));
                    }
                    out.push(s.to_string());
                }
                Ok(Val::List(out))
            }
            _ => Err(wrong("a list of commands, such as [\"cargo test\"]")),
        },
        Allowed::OneOf(words) => match v {
            Value::String(s) if words.contains(&s.trim()) => Ok(Val::Text(s.trim().to_string())),
            Value::String(s) => Err((
                "invalid_value",
                format!(
                    "{key} is {:?}, which is not one of: {}",
                    s.trim(),
                    words.join(", ")
                ),
            )),
            _ => Err(wrong(&format!("one of: {}", words.join(", ")))),
        },
    }
}

/// Shape-check every key in a block; unknown keys and bad shapes go to
/// `problems`. Then, from the key table: every key with a `Value` default
/// that is absent (or whose written value was rejected) gets that default,
/// and, when `check_required`, every absent required key is a problem.
fn fields<'a>(
    block: &'a YamlBlock,
    scope: Scope,
    check_required: bool,
    problems: &mut Vec<Problem>,
) -> Fields<'a> {
    let mut values = BTreeMap::new();
    for (k, v) in &block.map {
        let Some(key) = k.as_str() else {
            problems.push(Problem::new(
                block.line,
                "unknown_key",
                format!("keys must be text, not {}", describe(k)),
            ));
            continue;
        };
        let line = block.line_of(key);
        match keys::spec(scope, key) {
            None => problems.push(Problem::new(
                line,
                "unknown_key",
                keys::unknown_key_message(key, scope),
            )),
            Some(spec) => match shape(spec, v) {
                Ok(val) => {
                    values.insert(spec.key, val);
                }
                Err((code, message)) => problems.push(Problem::new(line, code, message)),
            },
        }
    }

    for spec in keys::KEYS.iter().filter(|k| k.scope == scope) {
        let written = block.map.get(spec.key).is_some();
        if let KeyDefault::Value(yaml) = spec.default {
            if !values.contains_key(spec.key) {
                // The table's defaults are valid (`table_defaults_pass_their_own_shape`).
                if let Some(val) = yaml_serde::from_str::<Value>(yaml)
                    .ok()
                    .and_then(|v| shape(spec, &v).ok())
                {
                    values.insert(spec.key, val);
                }
            }
        }
        if check_required && spec.required && !written {
            problems.push(Problem::new(
                block.line,
                missing_code(spec.key),
                format!("the yaml block needs {}: {}", spec.key, spec.description),
            ));
        }
    }
    Fields { block, values }
}

/// The problem code for a missing required key: `missing_id` for `id`.
fn missing_code(key: &str) -> &'static str {
    match key {
        "id" => "missing_id",
        _ => "missing_key",
    }
}

/// The check names, deduplicated in order; unknown or misplaced ones are problems.
fn checks(
    names: &[String],
    on: Scope,
    registry: &Registry,
    line: usize,
    problems: &mut Vec<Problem>,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in names {
        if out.contains(name) {
            continue;
        }
        match (registry.scope_of(name), on) {
            (None, _) => problems.push(Problem::new(line, "check_unknown", keys::unknown_check_message(name))),
            (Some(CheckScope::Plan), Scope::Item) => problems.push(Problem::new(
                line,
                "check_plan_only",
                format!("{name:?} is a plan check; it can't be an item check (stopping at an item is a checkpoint, the operator's call)"),
            )),
            (Some(CheckScope::Item), Scope::Plan) => problems.push(Problem::new(
                line,
                "check_item_only",
                format!("{name:?} is an item check; use it in item_checks or an item's checks"),
            )),
            _ => out.push(name.clone()),
        }
    }
    out
}

fn named<T: Named>(text: Option<&str>) -> Option<T> {
    text.and_then(|t| T::parse(t).ok())
}

/// Validate the whole plan against the store's `snapshot`. Items whose
/// heading is unusable (a bad or duplicate ID) are left out of the spec;
/// every other item is included, with defaults where its values were bad,
/// so the dry run can still show it.
///
/// When the plan already exists (a re-import), its own items may appear
/// again, and the cycle check uses the graph the import would leave: an
/// open item's stored `depends` are replaced by the file's, while a started
/// item keeps its stored ones (its file `depends` become a pending revision).
///
/// A `new-<n>` heading gets a provisional ID, the next free number for its
/// kind; `spec.new_ids` holds the mapping, and apply allocates the real IDs.
pub fn validate(
    parsed: &ParsedPlan,
    snapshot: &Snapshot,
    registry: &Registry,
    project_item_checks: &[String],
) -> (PlanSpec, Vec<Problem>) {
    let mut problems = parsed.errors.clone();
    let mut header = header(parsed, registry, project_item_checks, &mut problems);
    // The plan being re-imported, if it already exists.
    let existing_plan = header
        .id
        .clone()
        .filter(|id| snapshot.plans.contains_key(id));
    // A plan keeps the checks it was imported with unless the file says
    // otherwise, so a default that changed since (`operator`, T-9) never
    // reaches a plan that was imported before it.
    let checks_written = parsed
        .meta
        .as_ref()
        .is_some_and(|block| block.map.get("checks").is_some());
    if let (false, Some(id)) = (checks_written, &existing_plan) {
        if let Some(stored) = snapshot.plans.get(id) {
            header.checks = stored.checks.clone();
        }
    }
    let in_existing_plan = |id: &ItemId| {
        existing_plan.is_some()
            && snapshot.plan_of.get(id).map(|slot| &slot.plan) == existing_plan.as_ref()
    };

    let mut next_num = next_numbers(snapshot, parsed);
    let mut new_ids: Vec<NewId> = Vec::new();
    let mut items: Vec<ItemSpec> = Vec::new();
    let mut seen: BTreeSet<ItemId> = BTreeSet::new();
    // (item, line of its `depends` key, raw refs) for the graph pass below.
    let mut deps: Vec<(ItemId, usize, Vec<String>)> = Vec::new();
    for parsed_item in &parsed.items {
        let line = parsed_item.heading_line;
        let heading = parsed_item.heading_id.as_str();
        let id = if heading.starts_with("new-") {
            if !is_new_key(heading) {
                problems.push(Problem::new(
                    line,
                    "invalid_value",
                    format!(
                        "heading key {heading:?}: write new-<n> without a sign or leading zeros"
                    ),
                ));
                continue;
            }
            if new_ids.iter().any(|n| n.key == heading) {
                problems.push(Problem::new(
                    line,
                    "duplicate_id",
                    format!("{heading} appears more than once in this plan"),
                ));
                continue;
            }
            let prefix = if raw_kind(parsed_item) == Some("operator") {
                Prefix::Op
            } else {
                Prefix::T
            };
            let num = next_num.entry(prefix).or_insert(1);
            let id = ItemId::new(prefix, *num);
            *num = num.saturating_add(1);
            new_ids.push(NewId {
                key: heading.to_string(),
                id: id.clone(),
            });
            id
        } else {
            match ItemId::parse_item(heading) {
                Ok(id) => id,
                Err(e) => {
                    problems.push(Problem::new(
                        line,
                        "invalid_value",
                        format!("heading ID: {e}"),
                    ));
                    continue;
                }
            }
        };
        if !seen.insert(id.clone()) {
            problems.push(Problem::new(
                line,
                "duplicate_id",
                format!("{id} appears more than once in this plan"),
            ));
            continue;
        }
        if snapshot.items.contains_key(&id) && !in_existing_plan(&id) {
            problems.push(Problem::new(
                line,
                "id_taken",
                format!("{id} already exists in this project, outside this plan"),
            ));
        }
        let (spec, raw_deps) = item(
            parsed_item,
            id.clone(),
            &header.item_checks,
            registry,
            &mut problems,
        );
        if let Some(raw) = raw_deps {
            deps.push((id, raw.0, raw.1));
        }
        items.push(spec);
    }

    // Started items keep their stored edges; open items of this plan have
    // theirs replaced by the file's (the same rule as `import_graph`).
    let Roles { started, replaced } =
        roles(header.id.as_ref(), items.iter().map(|i| &i.id), snapshot);
    let graph: Vec<(ItemId, ItemId)> = snapshot
        .depends
        .iter()
        .filter(|(from, _)| !replaced.contains(from))
        .cloned()
        .collect();
    let refs = Refs {
        new_ids: &new_ids,
        started: &started,
    };
    resolve_depends(&mut items, deps, snapshot, graph, &refs, &mut problems);
    problems.sort_by_key(|p| p.line);
    (
        PlanSpec {
            header,
            items,
            new_ids,
        },
        problems,
    )
}

/// `new-<n>`, with `n` written canonically (no sign or leading zeros).
pub fn is_new_key(text: &str) -> bool {
    text.strip_prefix("new-")
        .and_then(|n| n.parse::<u32>().ok().map(|num| num.to_string() == n))
        .unwrap_or(false)
}

/// The item's `kind` as written, before validation (a `new-<n>` item's
/// kind decides its prefix).
fn raw_kind(item: &ParsedItem) -> Option<&str> {
    item.meta.as_ref()?.map.get("kind")?.as_str().map(str::trim)
}

/// The first number free for each prefix: past every stored item and every
/// literal ID in the file. Items are never deleted, so this is also where
/// the store's counter stands.
fn next_numbers(snapshot: &Snapshot, parsed: &ParsedPlan) -> BTreeMap<Prefix, u32> {
    let literal = parsed
        .items
        .iter()
        .filter_map(|i| ItemId::parse_item(&i.heading_id).ok());
    let mut next: BTreeMap<Prefix, u32> = BTreeMap::new();
    for id in snapshot.items.keys().cloned().chain(literal) {
        let slot = next.entry(id.prefix).or_insert(1);
        *slot = (*slot).max(id.num.saturating_add(1));
    }
    next
}

fn header(
    parsed: &ParsedPlan,
    registry: &Registry,
    project_item_checks: &[String],
    problems: &mut Vec<Problem>,
) -> PlanHeader {
    let mut header = PlanHeader {
        id: None,
        title: parsed.title.clone().unwrap_or_default(),
        track: None,
        checks: Vec::new(),
        item_checks: project_item_checks.to_vec(),
        merge_target: None,
        base: None,
        goal: parsed.goal.clone(),
        constraints: parsed.constraints.clone(),
        non_goals: parsed.non_goals.clone(),
        success_criteria: parsed.success_criteria.clone(),
    };
    let Some(block) = &parsed.meta else {
        return header;
    };
    let f = fields(block, Scope::Plan, true, problems);
    if let Some(text) = f.text("id") {
        match ItemId::parse_plan(text) {
            Ok(id) => header.id = Some(id),
            Err(e) => problems.push(Problem::new(f.line("id"), "invalid_value", e.to_string())),
        }
    }
    header.track = f.text("track").map(str::to_string);
    header.merge_target = f.text("merge_target").map(str::to_string);
    header.base = f.int("base");
    if f.has("checks") {
        if let Some(names) = f.list("checks") {
            header.checks = checks(names, Scope::Plan, registry, f.line("checks"), problems);
        }
    } else {
        // The table's default (`operator`), for builds that register it.
        // A registry without it (tests) gets no plan checks, not an error.
        header.checks = f
            .list("checks")
            .unwrap_or_default()
            .iter()
            .filter(|name| registry.scope_of(name) == Some(CheckScope::Plan))
            .cloned()
            .collect();
    }
    if let Some(names) = f.list("item_checks") {
        header.item_checks = checks(
            names,
            Scope::Item,
            registry,
            f.line("item_checks"),
            problems,
        );
    }
    header
}

/// One item's spec, and its raw `depends` refs with their line.
fn item(
    parsed: &ParsedItem,
    id: ItemId,
    default_checks: &[String],
    registry: &Registry,
    problems: &mut Vec<Problem>,
) -> (ItemSpec, Option<(usize, Vec<String>)>) {
    let prefix_kind = if id.prefix == Prefix::Op {
        ItemKind::Operator
    } else {
        ItemKind::Task
    };
    if parsed.title.is_empty() {
        problems.push(Problem::new(
            parsed.heading_line,
            "invalid_value",
            format!("{id} has no title after the colon"),
        ));
    }
    // A missing or invalid block was already reported by the parser. The
    // item still gets the table's defaults, from an empty block, so the
    // dry run can show it.
    let empty;
    let (block, check_required) = match &parsed.meta {
        Some(block) => (block, true),
        None => {
            empty = YamlBlock {
                line: parsed.heading_line,
                map: yaml_serde::Mapping::new(),
                key_lines: BTreeMap::new(),
            };
            (&empty, false)
        }
    };
    let f = fields(block, Scope::Item, check_required, problems);

    let heading = parsed.heading_id.as_str();
    if let Some(text) = f.text("id") {
        if text != heading {
            problems.push(Problem::new(
                f.line("id"),
                "id_mismatch",
                format!("the yaml id {text:?} doesn't match the heading ID {heading}"),
            ));
        }
    }
    let mut spec = ItemSpec {
        id: id.clone(),
        kind: prefix_kind,
        title: parsed.title.clone(),
        summary: f.text("summary").map(str::to_string),
        spec: parsed.spec.clone(),
        criteria: parsed.criteria.clone(),
        depends: Vec::new(),
        // The `Rule` default for checks: the plan's item_checks.
        checks: default_checks.to_vec(),
        verify: f.list("verify").map(<[String]>::to_vec).unwrap_or_default(),
        // `fields` always fills triage from the table's `Value` default, so
        // the fallback is never used (`table_defaults_pass_their_own_shape`).
        triage: named(f.text("triage")).unwrap_or(Triage::Ready),
        risk: named::<Risk>(f.text("risk")),
        risk_reason: f.text("risk_reason").map(str::to_string),
        track: f.text("track").map(str::to_string),
        model: named::<ModelClass>(f.text("model")),
        line: Some(parsed.heading_line),
    };
    if let Some(kind) = named::<ItemKind>(f.text("kind")) {
        if kind != prefix_kind {
            problems.push(Problem::new(
                f.line("kind"),
                "kind_mismatch",
                format!(
                    "{id} has kind {}, but {}-n IDs are {}",
                    kind.as_str(),
                    id.prefix.as_str(),
                    prefix_kind.as_str()
                ),
            ));
        }
    }
    if f.has("risk") && !f.has("risk_reason") {
        problems.push(Problem::new(
            f.line("risk"),
            "risk_reason_required",
            format!("{id} has risk but no risk_reason (one line saying why)"),
        ));
    }
    if f.has("risk_reason") && !f.has("risk") {
        problems.push(Problem::new(
            f.line("risk_reason"),
            "invalid_value",
            format!("{id} has a risk_reason but no risk: high"),
        ));
    }
    if let Some(names) = f.list("checks") {
        spec.checks = checks(names, Scope::Item, registry, f.line("checks"), problems);
    }
    // The verify check comes with the commands: declaring any adds it, and
    // it can't be asked for without them.
    let has_verify_check = spec.checks.iter().any(|c| c == VERIFY_CHECK);
    if !spec.verify.is_empty() && !has_verify_check {
        spec.checks.push(VERIFY_CHECK.to_string());
    }
    if spec.verify.is_empty() && has_verify_check {
        let line = if f.has("checks") {
            f.line("checks")
        } else {
            parsed.heading_line
        };
        problems.push(Problem::new(
            line,
            "invalid_value",
            format!(
                "{id} has the verify check but no verify commands; declare them with a verify key, which adds the check"
            ),
        ));
    }
    let raw = f
        .list("depends")
        .map(|refs| (f.line("depends"), refs.to_vec()));
    (spec, raw)
}

/// What `resolve_depends` needs to know besides the snapshot.
struct Refs<'a> {
    /// `new-<n>` keys and their provisional IDs.
    new_ids: &'a [NewId],
    /// Started items of the plan being re-imported: their file `depends`
    /// are checked, but not added to the graph (they don't take effect).
    started: &'a BTreeSet<ItemId>,
}

/// Parse dependency refs, check their targets, and reject cycles across the
/// store's and the file's edges together. `graph` is the store's edges the
/// import keeps.
fn resolve_depends(
    items: &mut [ItemSpec],
    deps: Vec<(ItemId, usize, Vec<String>)>,
    snapshot: &Snapshot,
    mut graph: Vec<(ItemId, ItemId)>,
    refs: &Refs<'_>,
    problems: &mut Vec<Problem>,
) {
    let in_file: BTreeSet<ItemId> = items.iter().map(|i| i.id.clone()).collect();
    // Add the file's edges one at a time, so each cycle is reported on the
    // edge that closes it. Started items' edges go last, once every edge
    // that takes effect is in the graph, so the answer doesn't depend on
    // the order of headings in the file.
    let (mut deps, last): (Vec<_>, Vec<_>) = deps
        .into_iter()
        .partition(|(from, _, _)| !refs.started.contains(from));
    deps.extend(last);
    for (from, line, texts) in deps {
        let mut ok: Vec<ItemId> = Vec::new();
        for text in texts {
            let parsed = if text.starts_with("new-") {
                match refs.new_ids.iter().find(|n| n.key == text) {
                    Some(n) => Ok(n.id.clone()),
                    None => {
                        problems.push(Problem::new(
                            line,
                            "unknown_target",
                            format!(
                                "{from} depends on {text}, which no heading in this plan defines"
                            ),
                        ));
                        continue;
                    }
                }
            } else {
                ItemId::parse_item(&text)
            };
            let to = match parsed {
                Ok(to) => to,
                Err(e) => {
                    problems.push(Problem::new(line, "bad_ref", e.to_string()));
                    continue;
                }
            };
            if ok.contains(&to) {
                continue;
            }
            if to == from {
                problems.push(Problem::new(
                    line,
                    "self_edge",
                    format!("{from} cannot depend on itself"),
                ));
                continue;
            }
            if !in_file.contains(&to) && !snapshot.items.contains_key(&to) {
                problems.push(Problem::new(
                    line,
                    "unknown_target",
                    format!(
                        "{from} depends on {to}, which is neither in this plan nor in the store"
                    ),
                ));
                continue;
            }
            if let Some(path) = find_cycle(&graph, &from, &to) {
                let path: Vec<String> = path.iter().map(ToString::to_string).collect();
                problems.push(Problem::new(
                    line,
                    "cycle",
                    format!("dependency cycle: {}", path.join(" → ")),
                ));
                continue;
            }
            if !refs.started.contains(&from) {
                graph.push((from.clone(), to.clone()));
            }
            ok.push(to);
        }
        if let Some(item) = items.iter_mut().find(|i| i.id == from) {
            item.depends = ok;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::derive::checks::{CheckCtx, CheckKind, CheckResult, CheckStatus, Target};
    use crate::model::{Item, Project, State};
    use crate::plan::parse::parse;

    fn empty_snapshot() -> Snapshot {
        Snapshot {
            project: Project {
                id: 1,
                name: "p".into(),
                created_at: "t".into(),
            },
            items: BTreeMap::new(),
            depends: Vec::new(),
            plan_of: BTreeMap::new(),
            from_of: BTreeMap::new(),
            plans: BTreeMap::new(),
            events: Vec::new(),
            git: Default::default(),
        }
    }

    fn stored_item(id: &str) -> Item {
        Item {
            id: ItemId::parse(id).unwrap(),
            kind: ItemKind::Task,
            title: "stored".into(),
            summary: None,
            spec: String::new(),
            criteria: String::new(),
            state: State::Open,
            triage: Triage::Ready,
            checks: Vec::new(),
            verify: Vec::new(),
            risk: None,
            risk_reason: None,
            track: None,
            model_class: None,
            owner: None,
            claimed_at: None,
            source_plan_version: None,
            created_at: "t".into(),
            updated_at: "t".into(),
        }
    }

    /// The store holds T-50 and T-51, with T-51 depending on T-50.
    fn store_snapshot() -> Snapshot {
        let mut snap = empty_snapshot();
        for id in ["T-50", "T-51"] {
            snap.items
                .insert(ItemId::parse(id).unwrap(), stored_item(id));
        }
        snap.depends.push((
            ItemId::parse("T-51").unwrap(),
            ItemId::parse("T-50").unwrap(),
        ));
        snap
    }

    fn pass(_: &CheckCtx<'_>, _: Target<'_>) -> CheckResult {
        CheckResult::new(CheckStatus::Passed, "ok")
    }

    /// A registry with what later packages add: `operator` (plan) and `merged` (item).
    fn later_registry() -> Registry {
        Registry::new(vec![
            CheckKind {
                name: "operator",
                scope: CheckScope::Plan,
                eval: pass,
            },
            CheckKind {
                name: "merged",
                scope: CheckScope::Item,
                eval: pass,
            },
        ])
    }

    fn run(
        source: &str,
        snap: &Snapshot,
        registry: &Registry,
    ) -> (PlanSpec, Vec<(usize, &'static str)>) {
        let (spec, problems) = validate(&parse(source), snap, registry, &[]);
        (spec, problems.iter().map(|p| (p.line, p.code)).collect())
    }

    /// A plan header (lines 1 to 5) followed by `items`, so item lines start at 7.
    fn plan(items: &str) -> String {
        format!("# Plan\n\n```yaml\nid: PLAN-1\n```\n\n{items}")
    }

    fn item(id: &str, yaml: &str) -> String {
        format!("### {id}: Title\n\n```yaml\nid: {id}\n{yaml}```\n\nSpec.\n\n")
    }

    #[test]
    #[rustfmt::skip]
    fn each_error_with_its_line() {
        // Items start at line 7: heading 7, fence 9, `id:` 10, the first extra
        // key 11. Each helper item is 8 lines plus its extra keys, so a second
        // item after one with no extra keys has its heading on 15 and its first
        // extra key on 19.
        // (name, source, expected (line, code) pairs)
        type Case = (&'static str, String, Vec<(usize, &'static str)>);
        let cases: Vec<Case> = vec![
            ("clean", plan(&item("T-1", "summary: \"fine\"\n")), vec![]),
            ("risk without a reason", plan(&item("T-1", "risk: high\n")), vec![(11, "risk_reason_required")]),
            ("@accepted ref", plan(&(item("T-1", "") + &item("T-2", "depends: [T-1@accepted]\n"))), vec![(19, "bad_ref")]),
            ("not a ref", plan(&item("T-1", "depends: [nope]\n")), vec![(11, "bad_ref")]),
            ("unimplemented check", plan(&item("T-1", "checks: [code-review]\n")), vec![(11, "check_unknown")]),
            ("verify check without commands", plan(&item("T-1", "checks: [verify]\n")), vec![(11, "invalid_value")]),
            ("verify from item_checks without commands", "# P\n\n```yaml\nid: PLAN-1\nitem_checks: [verify]\n```\n\n### T-1: T\n\n```yaml\nid: T-1\n```\n".to_string(), vec![(8, "invalid_value")]),
            ("empty verify command", plan(&item("T-1", "verify: [\"cargo test\", \"  \"]\n")), vec![(11, "invalid_value")]),
            ("unclosed quote in verify", plan(&item("T-1", "verify: [\"echo 'a b\"]\n")), vec![(11, "invalid_value")]),
            ("verify not a list", plan(&item("T-1", "verify: cargo test\n")), vec![(11, "invalid_value")]),
            ("verify entry not text", plan(&item("T-1", "verify: [[a]]\n")), vec![(11, "invalid_value")]),
            ("unknown check", plan(&item("T-1", "checks: [lint]\n")), vec![(11, "check_unknown")]),
            ("decisions key", plan(&item("T-1", "decisions: [D-1]\n")), vec![(11, "unknown_key")]),
            ("refs key", plan(&item("T-1", "refs: [R-1]\n")), vec![(11, "unknown_key")]),
            ("tags key", plan(&item("T-1", "tags: [a]\n")), vec![(11, "unknown_key")]),
            ("priority key", plan(&item("T-1", "priority: 1\n")), vec![(11, "unknown_key")]),
            ("review key", plan(&item("T-1", "review: agent\n")), vec![(11, "unknown_key")]),
            ("unknown value", plan(&item("T-1", "triage: shaping\n")), vec![(11, "invalid_value")]),
            ("wrong shape", plan(&item("T-1", "depends: T-2\n")), vec![(11, "invalid_value")]),
            ("kind conflicts with prefix", plan(&item("OP-1", "kind: task\n")), vec![(11, "kind_mismatch")]),
            ("kind conflicts with T prefix", plan(&item("T-1", "kind: operator\n")), vec![(11, "kind_mismatch")]),
            ("heading and yaml id differ", plan("### T-1: Title\n\n```yaml\nid: T-2\n```\n"), vec![(10, "id_mismatch")]),
            ("yaml id missing", plan("### T-1: Title\n\n```yaml\nsummary: \"x\"\n```\n"), vec![(10, "missing_id")]),
            ("duplicate id", plan(&(item("T-1", "") + &item("T-1", ""))), vec![(15, "duplicate_id")]),
            ("missing target", plan(&item("T-1", "depends: [T-9]\n")), vec![(11, "unknown_target")]),
            ("self dependency", plan(&item("T-1", "depends: [T-1]\n")), vec![(11, "self_edge")]),
            ("cycle in the file", plan(&(item("T-1", "depends: [T-2]\n") + &item("T-2", "depends: [T-1]\n"))), vec![(20, "cycle")]),
            ("summary too long", plan(&item("T-1", &format!("summary: \"{}\"\n", "x".repeat(121)))), vec![(11, "summary_invalid")]),
            ("summary spans lines", plan(&item("T-1", "summary: |\n  one\n  two\n")), vec![(11, "summary_invalid")]),
            ("long risk_reason is fine", plan(&item("T-1", &format!("risk: high\nrisk_reason: \"{}\"\n", "x".repeat(300)))), vec![]),
            ("risk_reason spans lines", plan(&item("T-1", "risk: high\nrisk_reason: |\n  one\n  two\n")), vec![(12, "invalid_value")]),
            ("summary of 120 is fine", plan(&item("T-1", &format!("summary: \"{}\"\n", "é".repeat(120)))), vec![]),
            ("missing yaml block", plan("### T-1: Title\n\nSpec.\n"), vec![(7, "missing_metadata")]),
            ("bad plan key", "# P\n\n```yaml\nid: PLAN-1\nreview_mode: none\n```\n".to_string(), vec![(5, "unknown_key")]),
            ("plan id missing", "# P\n\n```yaml\ntrack: core\n```\n".to_string(), vec![(4, "missing_id")]),
            ("plan id not a plan", "# P\n\n```yaml\nid: T-1\n```\n".to_string(), vec![(4, "invalid_value")]),
            ("base not an integer", "# P\n\n```yaml\nid: PLAN-1\nbase: two\n```\n".to_string(), vec![(5, "invalid_value")]),
            ("unknown plan check", "# P\n\n```yaml\nid: PLAN-1\nchecks: [signoff]\n```\n".to_string(), vec![(5, "check_unknown")]),
            ("leading zero heading", plan(&item("T-01", "")), vec![(7, "invalid_value")]),
        ];
        let snap = empty_snapshot();
        for (name, source, want) in cases {
            let (_, got) = run(&source, &snap, &Registry::builtin());
            assert_eq!(got, want, "{name}\n{source}");
        }
    }

    #[test]
    fn errors_against_the_store_have_lines() {
        let snap = store_snapshot();
        // T-50 is taken; T-1 may depend on a stored item.
        let source = plan(&(item("T-50", "") + &item("T-1", "depends: [T-51]\n")));
        let (spec, got) = run(&source, &snap, &Registry::builtin());
        assert_eq!(got, [(7, "id_taken")]);
        assert_eq!(spec.items[1].depends, [ItemId::parse("T-51").unwrap()]);

        // Store edges are part of the cycle check. A healthy store can't
        // have an edge into a file item that doesn't exist yet, so this
        // snapshot is hand-made: stored T-50 -> T-2, with T-51 -> T-50.
        // The file adds T-1 -> T-51 and T-2 -> T-1, which closes the loop.
        let mut snap = store_snapshot();
        snap.depends.push((
            ItemId::parse("T-50").unwrap(),
            ItemId::parse("T-2").unwrap(),
        ));
        let source = plan(&(item("T-1", "depends: [T-51]\n") + &item("T-2", "depends: [T-1]\n")));
        let (_, got) = run(&source, &snap, &Registry::builtin());
        assert_eq!(got, [(20, "cycle")]);
    }

    #[test]
    fn table_defaults_pass_their_own_shape() {
        for spec in keys::KEYS {
            if let KeyDefault::Value(yaml) = spec.default {
                let value: Value = yaml_serde::from_str(yaml).unwrap();
                assert!(shape(spec, &value).is_ok(), "{:?} {}", spec.scope, spec.key);
            }
        }
    }

    /// Every key's default, as the table describes it, is what validation
    /// resolves when the key is absent. A new key fails here until it is
    /// added, so `plan format` (T-23) can't print a default import doesn't use.
    #[test]
    fn every_default_matches_what_validation_does() {
        let source = "# P\n\n```yaml\nid: PLAN-1\n```\n\n\
            ### T-1: Task\n\n```yaml\nid: T-1\n```\n\n\
            ### OP-1: Gate\n\n```yaml\nid: OP-1\n```\n";
        let project_default = vec!["from-project".to_string()];
        let registry = Registry::new(vec![
            CheckKind {
                name: "from-project",
                scope: CheckScope::Item,
                eval: pass,
            },
            CheckKind {
                name: "operator",
                scope: CheckScope::Plan,
                eval: pass,
            },
        ]);
        let (spec, problems) = validate(
            &parse(source),
            &empty_snapshot(),
            &registry,
            &project_default,
        );
        assert_eq!(problems, []);
        let (h, task, op) = (&spec.header, &spec.items[0], &spec.items[1]);
        for key in keys::KEYS {
            match (key.scope, key.key, key.default) {
                (_, "id", _) => assert!(key.required),
                (Scope::Plan, "track", KeyDefault::Empty(_)) => assert_eq!(h.track, None),
                (Scope::Plan, "checks", KeyDefault::Value("[operator]")) => {
                    assert_eq!(h.checks, ["operator"])
                }
                (Scope::Plan, "item_checks", KeyDefault::Rule(_)) => {
                    assert_eq!(h.item_checks, project_default)
                }
                // `None` is stored as NULL, which the merged check reads as main.
                (Scope::Plan, "merge_target", KeyDefault::Empty("main")) => {
                    assert_eq!(h.merge_target, None)
                }
                (Scope::Plan, "base", KeyDefault::Empty(_)) => assert_eq!(h.base, None),
                (Scope::Item, "summary", KeyDefault::Empty(_)) => assert_eq!(task.summary, None),
                (Scope::Item, "kind", KeyDefault::Rule(_)) => {
                    assert_eq!((task.kind, op.kind), (ItemKind::Task, ItemKind::Operator))
                }
                (Scope::Item, "depends", KeyDefault::Value("[]")) => {
                    assert!(task.depends.is_empty())
                }
                (Scope::Item, "checks", KeyDefault::Rule(_)) => {
                    assert_eq!(task.checks, h.item_checks)
                }
                (Scope::Item, "risk", KeyDefault::Empty(_)) => assert_eq!(task.risk, None),
                (Scope::Item, "risk_reason", KeyDefault::Empty(_)) => {
                    assert_eq!(task.risk_reason, None)
                }
                (Scope::Item, "track", KeyDefault::Empty(_)) => assert_eq!(task.track, None),
                (Scope::Item, "triage", KeyDefault::Value(word)) => {
                    assert_eq!(task.triage.as_str(), word)
                }
                (Scope::Item, "model", KeyDefault::Empty(_)) => assert_eq!(task.model, None),
                (Scope::Item, "verify", KeyDefault::Empty(_)) => {
                    assert!(task.verify.is_empty());
                    assert!(!task.checks.iter().any(|c| c == "verify"));
                }
                other => panic!("no default test for {other:?}: add one here"),
            }
        }
    }

    #[test]
    fn several_errors_are_all_reported_in_line_order() {
        let source = plan(
            &(item("T-1", "risk: high\ntags: [x]\n")
                + &item("OP-1", "kind: task\ndepends: [T-1@accepted]\n")),
        );
        let (spec, got) = run(&source, &empty_snapshot(), &Registry::builtin());
        assert_eq!(
            got,
            [
                (11, "risk_reason_required"),
                (12, "unknown_key"),
                (21, "kind_mismatch"),
                (22, "bad_ref")
            ]
        );
        // Both items are still in the spec, for the dry run's diff.
        assert_eq!(spec.items.len(), 2);
    }

    #[test]
    fn plan_only_check_with_test_registry() {
        let registry = later_registry();
        let on_item = plan(&item("T-1", "checks: [operator]\n"));
        assert_eq!(
            run(&on_item, &empty_snapshot(), &registry).1,
            [(11, "check_plan_only")]
        );

        let as_item_default = "# P\n\n```yaml\nid: PLAN-1\nitem_checks: [operator]\n```\n";
        assert_eq!(
            run(as_item_default, &empty_snapshot(), &registry).1,
            [(5, "check_plan_only")]
        );

        let on_plan =
            "# P\n\n```yaml\nid: PLAN-1\nchecks: [operator]\nitem_checks: [merged]\n```\n";
        let (spec, got) = run(on_plan, &empty_snapshot(), &registry);
        assert_eq!(got, []);
        assert_eq!(spec.header.checks, ["operator"]);
        assert_eq!(spec.header.item_checks, ["merged"]);

        let item_check_on_plan = "# P\n\n```yaml\nid: PLAN-1\nchecks: [merged]\n```\n";
        assert_eq!(
            run(item_check_on_plan, &empty_snapshot(), &registry).1,
            [(5, "check_item_only")]
        );
    }

    #[test]
    fn declaring_verify_adds_the_check() {
        let source = plan(
            &(item("T-1", "verify: [\"cargo test\", \"echo 'a | b'\"]\n")
                + &item("T-2", "checks: []\nverify: [\"cargo test\"]\n")
                + &item(
                    "T-3",
                    "checks: [verify, commit]\nverify: [\"cargo test\"]\n",
                )),
        );
        let (spec, problems) = validate(
            &parse(&source),
            &empty_snapshot(),
            &Registry::builtin(),
            &["commit".to_string()],
        );
        assert_eq!(problems, []);
        let got: Vec<(Vec<String>, Vec<String>)> = spec
            .items
            .iter()
            .map(|i| (i.checks.clone(), i.verify.clone()))
            .collect();
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(
            got,
            [
                (s(&["commit", "verify"]), s(&["cargo test", "echo 'a | b'"])),
                (s(&["verify"]), s(&["cargo test"])),
                (s(&["verify", "commit"]), s(&["cargo test"])),
            ]
        );
    }

    #[test]
    fn defaults_are_resolved() {
        let registry = later_registry();
        let source = "# P\n\n```yaml\nid: PLAN-2\nitem_checks: [merged]\nbase: 3\n```\n\n### OP-4: Gate\n\n```yaml\nid: OP-4\n```\n\n### T-5: Own checks\n\n```yaml\nid: T-5\nchecks: []\ntriage: backlog\nrisk: high\nrisk_reason: \"touches auth\"\nmodel: advanced\ndepends: [OP-4, OP-4]\n```\n";
        let (spec, got) = run(source, &empty_snapshot(), &registry);
        assert_eq!(got, []);
        assert_eq!(spec.header.id, Some(ItemId::parse("PLAN-2").unwrap()));
        assert_eq!(spec.header.base, Some(3));
        let (op, t) = (&spec.items[0], &spec.items[1]);
        assert_eq!(
            (op.kind, op.triage, op.checks.clone()),
            (
                ItemKind::Operator,
                Triage::Ready,
                vec!["merged".to_string()]
            )
        );
        assert_eq!((t.kind, t.triage), (ItemKind::Task, Triage::Backlog));
        assert!(t.checks.is_empty());
        assert_eq!(
            (t.risk, t.risk_reason.as_deref()),
            (Some(Risk::High), Some("touches auth"))
        );
        assert_eq!(t.model, Some(ModelClass::Advanced));
        assert_eq!(
            t.depends,
            [ItemId::parse("OP-4").unwrap()],
            "duplicates collapse"
        );
    }

    #[test]
    #[rustfmt::skip]
    fn new_keys_get_provisional_ids() {
        // The store holds T-50 and T-51; the file has a literal T-60.
        let source = plan(&(item("T-60", "")
            + &item("new-1", "")
            + &item("new-2", "depends: [new-1, T-60]\n")
            + &item("new-3", "kind: operator\ndepends: [new-2]\n")));
        let (spec, got) = run(&source, &store_snapshot(), &Registry::builtin());
        assert_eq!(got, []);
        let pairs: Vec<(String, String)> = spec.new_ids.iter().map(|n| (n.key.clone(), n.id.to_string())).collect();
        assert_eq!(pairs, [("new-1".into(), "T-61".into()), ("new-2".into(), "T-62".into()), ("new-3".into(), "OP-1".into())]);
        let ids: Vec<String> = spec.items.iter().map(|i| i.id.to_string()).collect();
        assert_eq!(ids, ["T-60", "T-61", "T-62", "OP-1"]);
        assert_eq!(spec.items[2].depends, [ItemId::parse("T-61").unwrap(), ItemId::parse("T-60").unwrap()]);
        assert_eq!((spec.items[3].kind, spec.items[3].depends.clone()), (ItemKind::Operator, vec![ItemId::parse("T-62").unwrap()]));
    }

    #[test]
    #[rustfmt::skip]
    fn new_key_errors() {
        // (name, source, expected (line, code) pairs); items as in `each_error_with_its_line`.
        type Case = (&'static str, String, Vec<(usize, &'static str)>);
        let cases: Vec<Case> = vec![
            ("undefined key", plan(&item("T-1", "depends: [new-4]\n")), vec![(11, "unknown_target")]),
            ("duplicate key", plan(&(item("new-1", "") + &item("new-1", ""))), vec![(15, "duplicate_id")]),
            ("leading zero key", plan(&item("new-01", "")), vec![(7, "invalid_value")]),
            ("yaml id differs", plan("### new-1: Title\n\n```yaml\nid: T-1\n```\n"), vec![(10, "id_mismatch")]),
            ("cycle between new items", plan(&(item("new-1", "depends: [new-2]\n") + &item("new-2", "depends: [new-1]\n"))), vec![(20, "cycle")]),
        ];
        for (name, source, want) in cases {
            assert_eq!(run(&source, &empty_snapshot(), &Registry::builtin()).1, want, "{name}\n{source}");
        }
    }

    /// PLAN-1 exists with T-50 and T-51 (T-51 depends on T-50); T-52 is
    /// stored outside any plan. `t51` sets T-51's state.
    fn reimport_snapshot(t51: State) -> Snapshot {
        use crate::derive::fixture::Fx;
        use crate::model::PlanStatus;
        Fx::new()
            .plan("PLAN-1", PlanStatus::Active, &[])
            .item("T-50", |_| {})
            .item("T-51", |i| i.state = t51)
            .item("T-52", |_| {})
            .in_plan("T-50", "PLAN-1", 1)
            .in_plan("T-51", "PLAN-1", 2)
            .dep("T-51", "T-50")
            .build()
    }

    #[test]
    #[rustfmt::skip]
    fn reimport_owns_its_items_and_checks_the_resulting_graph() {
        let open = reimport_snapshot(State::Open);
        // The plan's own items may appear again; others are still taken.
        let source = plan(&(item("T-50", "") + &item("T-51", "depends: [T-50]\n") + &item("T-52", "")));
        assert_eq!(run(&source, &open, &Registry::builtin()).1, [(24, "id_taken")]);

        // Reversing the edge: open T-51's stored edge is replaced, so no cycle.
        let reversed = plan(&(item("T-50", "depends: [T-51]\n") + &item("T-51", "")));
        assert_eq!(run(&reversed, &open, &Registry::builtin()).1, []);

        // Started T-51 keeps its stored T-51 -> T-50, so T-50 -> T-51 closes a cycle.
        let started = reimport_snapshot(State::InProgress);
        assert_eq!(run(&reversed, &started, &Registry::builtin()).1, [(11, "cycle")]);
    }

    /// Review finding #38: a started item's new `depends` are checked after
    /// every edge that takes effect, so heading order doesn't matter.
    #[test]
    #[rustfmt::skip]
    fn started_items_cycle_check_ignores_heading_order() {
        use crate::derive::fixture::Fx;
        use crate::model::PlanStatus;
        // Started T-50 (no depends); open T-51 depends on it.
        let snap = Fx::new()
            .plan("PLAN-1", PlanStatus::Active, &[])
            .item("T-50", |i| i.state = State::InProgress)
            .item("T-51", |_| {})
            .in_plan("T-50", "PLAN-1", 1)
            .in_plan("T-51", "PLAN-1", 2)
            .dep("T-51", "T-50")
            .build();
        let started_first = plan(&(item("T-50", "depends: [T-51]\n") + &item("T-51", "depends: [T-50]\n")));
        let open_first = plan(&(item("T-51", "depends: [T-50]\n") + &item("T-50", "depends: [T-51]\n")));
        assert_eq!(run(&started_first, &snap, &Registry::builtin()).1, [(11, "cycle")]);
        assert_eq!(run(&open_first, &snap, &Registry::builtin()).1, [(20, "cycle")]);
    }

    #[test]
    fn plan_checks_default_to_operator_only_where_it_is_registered() {
        let source = "# P\n\n```yaml\nid: PLAN-1\n```\n";
        let (spec, got) = run(source, &empty_snapshot(), &Registry::builtin());
        assert_eq!(got, []);
        assert_eq!(spec.header.checks, ["operator"]);

        // A registry without `operator` gets no plan checks, and no error.
        let (spec, got) = run(source, &empty_snapshot(), &Registry::new(Vec::new()));
        assert_eq!(got, []);
        assert!(spec.header.checks.is_empty());

        // Writing `checks: []` opts out.
        let none = "# P\n\n```yaml\nid: PLAN-1\nchecks: []\n```\n";
        let (spec, got) = run(none, &empty_snapshot(), &Registry::builtin());
        assert_eq!(got, []);
        assert!(spec.header.checks.is_empty());
    }

    #[test]
    fn a_reimport_without_checks_keeps_the_stored_plan_checks() {
        let mut snap = empty_snapshot();
        snap.plans.insert(
            ItemId::parse("PLAN-1").unwrap(),
            crate::model::Plan {
                id: ItemId::parse("PLAN-1").unwrap(),
                title: "P".into(),
                status: crate::model::PlanStatus::Active,
                checks: Vec::new(),
                merge_target: None,
            },
        );
        let source = "# P\n\n```yaml\nid: PLAN-1\n```\n";
        let (spec, got) = run(source, &snap, &Registry::builtin());
        assert_eq!(got, []);
        assert!(spec.header.checks.is_empty(), "stored [] kept");

        // Written, it wins.
        let written = "# P\n\n```yaml\nid: PLAN-1\nchecks: [operator]\n```\n";
        let (spec, _) = run(written, &snap, &Registry::builtin());
        assert_eq!(spec.header.checks, ["operator"]);
    }
}
