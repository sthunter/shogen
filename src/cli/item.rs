//! `add`, `edit`, `list` and `show --raw`: clap definitions, result types
//! and text rendering.

use std::io::Read;

use clap::Args;
use clap::builder::PossibleValuesParser;
use jiff::Timestamp;
use serde::Serialize;
use shogen::Error;
use shogen::item::{self, AddRequest, EditRequest, ListFilter, RawItem};
use shogen::model::{DepRef, Edge, Item, ItemId, ItemKind, ModelClass, Named, State, Triage, time};
use shogen::output::Render;
use shogen::store::Store;

use super::{Ctx, emit};

/// Possible values for a flag, taken from the library's list of names.
fn names<T: Named>() -> PossibleValuesParser {
    PossibleValuesParser::new(T::names())
}

#[derive(Debug, Args)]
pub struct ActorArg {
    /// Who is making this change; defaults to SHOGEN_SESSION, else "operator".
    #[arg(long = "as", value_name = "ACTOR")]
    pub actor: Option<String>,
}

#[derive(Debug, Args)]
pub struct AddArgs {
    /// The item's title.
    pub title: String,
    /// What to create: a todo (T-n) or a work package (WP-n).
    #[arg(long, default_value = "todo", value_parser = PossibleValuesParser::new(["todo", "wp"]))]
    pub kind: String,
    /// The spec text, or `-` to read it from stdin.
    #[arg(long, value_name = "TEXT|-", allow_hyphen_values = true)]
    pub spec: Option<String>,
    /// The acceptance criteria, or `-` to read them from stdin.
    #[arg(long, value_name = "TEXT|-", allow_hyphen_values = true)]
    pub criteria: Option<String>,
    /// Items this one depends on: `WP-3` (until done) or `WP-3@accepted`. Comma-separated or repeated.
    #[arg(long, value_delimiter = ',', value_name = "REF")]
    pub depends: Vec<String>,
    /// The plan this item belongs to.
    #[arg(long, value_name = "PLAN-n")]
    pub plan: Option<String>,
    #[arg(long)]
    pub track: Option<String>,
    /// A tag; repeat for several.
    #[arg(long = "tag", value_name = "TAG")]
    pub tags: Vec<String>,
    #[arg(long, default_value_t = 0, allow_negative_numbers = true)]
    pub priority: i64,
    /// The recommended implementer class.
    #[arg(long, value_parser = names::<ModelClass>())]
    pub model: Option<String>,
    #[command(flatten)]
    pub actor: ActorArg,
}

#[derive(Debug, Args)]
pub struct EditArgs {
    pub id: String,
    #[arg(long)]
    pub title: Option<String>,
    /// New spec text, or `-` to read it from stdin.
    #[arg(long, value_name = "TEXT|-", allow_hyphen_values = true)]
    pub spec: Option<String>,
    /// New acceptance criteria, or `-` to read them from stdin.
    #[arg(long, value_name = "TEXT|-", allow_hyphen_values = true)]
    pub criteria: Option<String>,
    /// New track; an empty value clears it.
    #[arg(long)]
    pub track: Option<String>,
    /// Add a tag; repeat for several.
    #[arg(long = "tag", value_name = "TAG")]
    pub tags: Vec<String>,
    /// Remove a tag; repeat for several.
    #[arg(long = "untag", value_name = "TAG")]
    pub untags: Vec<String>,
    #[arg(long, allow_negative_numbers = true)]
    pub priority: Option<i64>,
    #[arg(long, value_parser = names::<ModelClass>())]
    pub model: Option<String>,
    /// Add dependencies: `WP-3` or `WP-3@accepted`. Comma-separated or repeated.
    #[arg(long, value_delimiter = ',', value_name = "REF")]
    pub add_depends: Vec<String>,
    /// Remove dependencies by item ID. Comma-separated or repeated.
    #[arg(long, value_delimiter = ',', value_name = "ID")]
    pub remove_depends: Vec<String>,
    #[command(flatten)]
    pub actor: ActorArg,
}

#[derive(Debug, Args)]
pub struct ListArgs {
    #[arg(long, value_parser = names::<State>())]
    pub state: Option<String>,
    #[arg(long, value_parser = names::<Triage>())]
    pub triage: Option<String>,
    #[arg(long, value_name = "PLAN-n")]
    pub plan: Option<String>,
    #[arg(long)]
    pub track: Option<String>,
    /// Only items with this tag; repeat to require several.
    #[arg(long = "tag", value_name = "TAG")]
    pub tags: Vec<String>,
    #[arg(long, value_parser = names::<ModelClass>())]
    pub model: Option<String>,
}

#[derive(Debug, Args)]
pub struct ShowArgs {
    pub id: String,
    /// Print every field and the edges. Required for now: the readable
    /// view of an item arrives in a later release.
    #[arg(long, required = true)]
    pub raw: bool,
}

/// `--spec -` and `--criteria -` both want stdin, but it can only be read once.
#[derive(Default)]
struct Stdin {
    used: bool,
}

impl Stdin {
    fn text(&mut self, flag: &str, value: Option<&str>) -> Result<Option<String>, Error> {
        match value {
            Some("-") => {
                if self.used {
                    return Err(Error::Usage {
                        message: format!(
                            "{flag} - cannot read stdin: it was already used by another flag"
                        ),
                    });
                }
                self.used = true;
                let mut text = String::new();
                std::io::stdin()
                    .read_to_string(&mut text)
                    .map_err(|e| Error::Usage {
                        message: format!("cannot read stdin for {flag}: {e}"),
                    })?;
                Ok(Some(text.trim_end().to_string()))
            }
            Some(text) => Ok(Some(text.to_string())),
            None => Ok(None),
        }
    }
}

fn parse_all<T>(values: &[String], parse: fn(&str) -> Result<T, Error>) -> Result<Vec<T>, Error> {
    values.iter().map(|v| parse(v)).collect()
}

fn parse_opt<T: Named>(value: &Option<String>) -> Result<Option<T>, Error> {
    value.as_deref().map(T::parse).transpose()
}

pub fn add(store: &mut Store, ctx: &Ctx<'_>, args: &AddArgs) -> Result<String, Error> {
    let project = ctx.resolve(store)?.project;
    let kind = match args.kind.as_str() {
        "wp" => ItemKind::WorkPackage,
        _ => ItemKind::Todo,
    };
    let depends = parse_all(&args.depends, DepRef::parse)?;
    let plan = args.plan.as_deref().map(ItemId::parse_plan).transpose()?;
    let model = parse_opt::<ModelClass>(&args.model)?;

    let mut stdin = Stdin::default();
    let spec = stdin
        .text("--spec", args.spec.as_deref())?
        .unwrap_or_default();
    let criteria = stdin
        .text("--criteria", args.criteria.as_deref())?
        .unwrap_or_default();

    let added = item::add(
        store,
        &project,
        AddRequest {
            kind,
            title: args.title.clone(),
            spec,
            criteria,
            depends,
            plan,
            track: args.track.clone(),
            tags: args.tags.clone(),
            priority: args.priority,
            model,
        },
        &ctx.actor(args.actor.actor.as_deref()),
    )?;
    emit(
        &AddResult {
            item: added.item,
            depends: added.depends,
            plan: added.plan.map(|(id, ord)| PlanLink { id, ord }),
        },
        ctx.json,
    )
}

pub fn edit(store: &mut Store, ctx: &Ctx<'_>, args: &EditArgs) -> Result<String, Error> {
    let project = ctx.resolve(store)?.project;
    let id = ItemId::parse_item(&args.id)?;
    let add_depends = parse_all(&args.add_depends, DepRef::parse)?;
    let remove_depends = parse_all(&args.remove_depends, ItemId::parse_item)?;
    let model = parse_opt::<ModelClass>(&args.model)?;

    let mut stdin = Stdin::default();
    let spec = stdin.text("--spec", args.spec.as_deref())?;
    let criteria = stdin.text("--criteria", args.criteria.as_deref())?;

    let edited = item::edit(
        store,
        &project,
        &id,
        EditRequest {
            title: args.title.clone(),
            spec,
            criteria,
            track: args.track.clone(),
            tags_add: args.tags.clone(),
            tags_remove: args.untags.clone(),
            priority: args.priority,
            model,
            add_depends,
            remove_depends,
        },
        &ctx.actor(args.actor.actor.as_deref()),
    )?;
    emit(
        &EditResult {
            id: edited.item.id.clone(),
            changed: edited.changed(),
            fields: edited.fields,
            depends_added: edited.depends_added,
            depends_removed: edited.depends_removed,
        },
        ctx.json,
    )
}

pub fn list(store: &Store, ctx: &Ctx<'_>, args: &ListArgs) -> Result<String, Error> {
    let project = ctx.resolve(store)?.project;
    let filter = ListFilter {
        state: parse_opt::<State>(&args.state)?,
        triage: parse_opt::<Triage>(&args.triage)?,
        plan: args.plan.as_deref().map(ItemId::parse_plan).transpose()?,
        track: args.track.clone(),
        tags: args.tags.clone(),
        model: parse_opt::<ModelClass>(&args.model)?,
    };
    let items = item::list(store, &project, &filter)?;
    let rows = items.into_iter().map(ListRow::from_item).collect();
    emit(&ListResult { items: rows }, ctx.json)
}

pub fn show(store: &Store, ctx: &Ctx<'_>, args: &ShowArgs) -> Result<String, Error> {
    let project = ctx.resolve(store)?.project;
    let id = ItemId::parse_item(&args.id)?;
    let raw = item::show_raw(store, &project, &id)?;
    emit(&ShowRaw(raw), ctx.json)
}

// ------------------------------------------------------------------- results

#[derive(Debug, Serialize)]
pub struct AddResult {
    pub item: Item,
    /// The dependency edges written.
    pub depends: Vec<DepRef>,
    pub plan: Option<PlanLink>,
}

#[derive(Debug, Serialize)]
pub struct PlanLink {
    pub id: ItemId,
    pub ord: i64,
}

impl Render for AddResult {
    fn render_text(&self) -> String {
        let item = &self.item;
        let mut lines = vec![format!(
            "added {} \"{}\" ({}, {}, {})",
            item.id,
            item.title,
            item.kind.as_str(),
            item.state.as_str(),
            item.triage.as_str()
        )];
        for dep in &self.depends {
            lines.push(format!("  depends on {dep}"));
        }
        if let Some(plan) = &self.plan {
            lines.push(format!("  in plan {} (position {})", plan.id, plan.ord));
        }
        lines.join("\n")
    }
}

#[derive(Debug, Serialize)]
pub struct EditResult {
    pub id: ItemId,
    pub changed: bool,
    /// Fields whose value changed.
    pub fields: Vec<&'static str>,
    pub depends_added: Vec<DepRef>,
    pub depends_removed: Vec<ItemId>,
}

impl Render for EditResult {
    fn render_text(&self) -> String {
        if !self.changed {
            return format!("no changes to {}", self.id);
        }
        let mut head = format!("edited {}", self.id);
        if !self.fields.is_empty() {
            head = format!("{head}: {}", self.fields.join(", "));
        }
        let mut lines = vec![head];
        for dep in &self.depends_added {
            lines.push(format!("  added dependency {dep}"));
        }
        for id in &self.depends_removed {
            lines.push(format!("  removed dependency {id}"));
        }
        lines.join("\n")
    }
}

#[derive(Debug, Serialize)]
pub struct ListResult {
    pub items: Vec<ListRow>,
}

#[derive(Debug, Serialize)]
pub struct ListRow {
    pub id: ItemId,
    pub kind: ItemKind,
    pub state: State,
    pub triage: Triage,
    pub title: String,
    pub track: Option<String>,
    pub tags: Vec<String>,
    pub priority: i64,
    pub model: Option<ModelClass>,
}

impl ListRow {
    fn from_item(item: Item) -> ListRow {
        ListRow {
            id: item.id,
            kind: item.kind,
            state: item.state,
            triage: item.triage,
            title: item.title,
            track: item.track,
            tags: item.tags,
            priority: item.priority,
            model: item.model_class,
        }
    }
}

impl Render for ListResult {
    fn render_text(&self) -> String {
        if self.items.is_empty() {
            return "no items".to_string();
        }
        let rows: Vec<[String; 5]> = self
            .items
            .iter()
            .map(|i| {
                [
                    i.id.to_string(),
                    i.state.as_str().to_string(),
                    i.triage.as_str().to_string(),
                    i.title.clone(),
                    i.track.clone().unwrap_or_else(|| "-".to_string()),
                ]
            })
            .collect();
        let header = ["ID", "STATE", "TRIAGE", "TITLE", "TRACK"].map(String::from);
        // Pad every column but the last to its widest cell.
        let mut widths = [0usize; 4];
        for row in std::iter::once(&header).chain(rows.iter()) {
            for (w, cell) in widths.iter_mut().zip(row.iter()) {
                *w = (*w).max(cell.chars().count());
            }
        }
        std::iter::once(&header)
            .chain(rows.iter())
            .map(|row| {
                format!(
                    "{:<w0$}  {:<w1$}  {:<w2$}  {:<w3$}  {}",
                    row[0],
                    row[1],
                    row[2],
                    row[3],
                    row[4],
                    w0 = widths[0],
                    w1 = widths[1],
                    w2 = widths[2],
                    w3 = widths[3],
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// `show <id> --raw`. `transparent` makes the JSON the inner value as is.
#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct ShowRaw(pub RawItem);

impl Render for ShowRaw {
    fn render_text(&self) -> String {
        let item = &self.0.item;
        let now = Timestamp::now();
        let dash = |v: &Option<String>| v.clone().unwrap_or_else(|| "-".to_string());
        let mut lines = vec![
            format!("{}  {}", item.id, item.title),
            format!(
                "kind: {}  state: {}  triage: {}",
                item.kind.as_str(),
                item.state.as_str(),
                item.triage.as_str()
            ),
            format!(
                "review: {}  acceptance: {}  model: {}  priority: {}",
                item.review_mode.as_str(),
                item.acceptance_mode.as_str(),
                item.model_class.map_or("-", |m| m.as_str()),
                item.priority
            ),
            format!(
                "track: {}  tags: {}",
                dash(&item.track),
                if item.tags.is_empty() {
                    "-".to_string()
                } else {
                    item.tags.join(", ")
                }
            ),
            format!(
                "owner: {}  claimed: {}  done: {}",
                dash(&item.owner),
                item.claimed_at
                    .as_deref()
                    .map_or("-".to_string(), |t| time::relative(t, now)),
                item.done_at
                    .as_deref()
                    .map_or("-".to_string(), |t| time::relative(t, now)),
            ),
            format!(
                "from plan version: {}  locally edited: {}",
                item.source_plan_version
                    .map_or("-".to_string(), |v| v.to_string()),
                item.locally_edited
            ),
            format!(
                "created {}, updated {}",
                time::relative(&item.created_at, now),
                time::relative(&item.updated_at, now)
            ),
        ];
        if !item.spec.is_empty() {
            lines.push(format!("\nspec:\n{}", item.spec));
        }
        if !item.criteria.is_empty() {
            lines.push(format!("\ncriteria:\n{}", item.criteria));
        }
        lines.push(String::new());
        lines.push(edge_section("edges out", &self.0.edges_out, |e| &e.to));
        lines.push(edge_section("edges in", &self.0.edges_in, |e| &e.from));
        lines.join("\n")
    }
}

fn edge_section(title: &str, edges: &[Edge], other_end: fn(&Edge) -> &ItemId) -> String {
    if edges.is_empty() {
        return format!("{title}: none");
    }
    let mut lines = vec![format!("{title}:")];
    for edge in edges {
        let attrs = if edge.attrs.as_object().is_some_and(|o| !o.is_empty()) {
            format!(" {}", edge.attrs)
        } else {
            String::new()
        };
        lines.push(format!(
            "  {} {}{attrs}",
            edge.edge_type.as_str(),
            other_end(edge)
        ));
    }
    lines.join("\n")
}
