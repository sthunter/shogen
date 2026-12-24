//! `add`, `edit`, `list` and `show` (the context slice, `--raw` and
//! `--independent`): clap definitions, result types and text rendering.

use std::io::Read;

use clap::Args;
use clap::builder::PossibleValuesParser;
use jiff::Timestamp;
use serde::Serialize;
use shogen::Error;
use shogen::derive::checks::Registry;
use shogen::item::{self, AddRequest, EditRequest, FromChange, ListFilter, RawItem};
use shogen::model::{Edge, Item, ItemId, ItemKind, ModelClass, Named, State, time};
use shogen::output::Render;
use shogen::slice::{self, Independent, Rendered, ShowSlice};
use shogen::store::Store;

use super::{Ctx, MIN_TEXT, emit, terminal_width, truncate};

/// Possible values for a flag, taken from the library's list of names.
fn names<T: Named>() -> PossibleValuesParser {
    PossibleValuesParser::new(T::names())
}

#[derive(Debug, Args)]
pub struct ActorArg {
    /// Who is making this change; defaults to SHOGEN_SESSION, else the item owner (on verify/done/release), else "operator".
    #[arg(long = "as", value_name = "ACTOR")]
    pub actor: Option<String>,
}

#[derive(Debug, Args)]
pub struct AddArgs {
    /// The item's title.
    pub title: String,
    /// What to create: a task (T-n) or an operator item (OP-n, operator only).
    #[arg(long, default_value = "task", value_parser = names::<ItemKind>())]
    pub kind: String,
    /// One line describing the item, at most 120 characters.
    #[arg(long, value_name = "TEXT")]
    pub summary: Option<String>,
    /// The spec text, or `-` to read it from stdin.
    #[arg(long, value_name = "TEXT|-", allow_hyphen_values = true)]
    pub spec: Option<String>,
    /// The acceptance criteria, or `-` to read them from stdin.
    #[arg(long, value_name = "TEXT|-", allow_hyphen_values = true)]
    pub criteria: Option<String>,
    /// Items this one depends on, by ID (it waits until each is accepted). Comma-separated or repeated.
    #[arg(long, value_delimiter = ',', value_name = "REF")]
    pub depends: Vec<String>,
    /// The item this one came from (information only; it never affects readiness).
    #[arg(long, value_name = "ID")]
    pub from: Option<String>,
    #[arg(long)]
    pub track: Option<String>,
    /// Free-text classification (e.g. fix, chore, idea, spike).
    #[arg(long = "type", value_name = "TEXT")]
    pub item_type: Option<String>,
    /// The recommended implementer class.
    #[arg(long, value_parser = names::<ModelClass>())]
    pub model: Option<String>,
    /// Checks required to accept this item (`commit`, `merged`, or `none`). Comma-separated or repeated.
    #[arg(long, value_delimiter = ',', value_name = "LIST")]
    pub checks: Option<Vec<String>>,
    #[command(flatten)]
    pub actor: ActorArg,
}

#[derive(Debug, Args)]
pub struct EditArgs {
    pub id: String,
    #[arg(long)]
    pub title: Option<String>,
    /// New one-line summary (at most 120 characters); an empty value clears it.
    #[arg(long, value_name = "TEXT")]
    pub summary: Option<String>,
    /// New spec text, or `-` to read it from stdin.
    #[arg(long, value_name = "TEXT|-", allow_hyphen_values = true)]
    pub spec: Option<String>,
    /// New acceptance criteria, or `-` to read them from stdin.
    #[arg(long, value_name = "TEXT|-", allow_hyphen_values = true)]
    pub criteria: Option<String>,
    /// New track; an empty value clears it.
    #[arg(long)]
    pub track: Option<String>,
    /// New free-text type; an empty value clears it.
    #[arg(long = "type", value_name = "TEXT")]
    pub item_type: Option<String>,
    #[arg(long, value_parser = names::<ModelClass>())]
    pub model: Option<String>,
    /// Add dependencies by item ID. Comma-separated or repeated.
    #[arg(long, value_delimiter = ',', value_name = "REF")]
    pub add_depends: Vec<String>,
    /// Remove dependencies by item ID. Comma-separated or repeated.
    #[arg(long, value_delimiter = ',', value_name = "ID")]
    pub remove_depends: Vec<String>,
    /// Attach to the item this one came from; an empty value removes the attachment.
    #[arg(long, value_name = "ID")]
    pub from: Option<String>,
    #[command(flatten)]
    pub actor: ActorArg,
}

#[derive(Debug, Args)]
pub struct ListArgs {
    #[arg(long, value_parser = names::<State>())]
    pub state: Option<String>,
    #[arg(long, value_name = "PLAN-n")]
    pub plan: Option<String>,
    #[arg(long)]
    pub track: Option<String>,
    /// Only items with this type.
    #[arg(long = "type", value_name = "TEXT")]
    pub item_type: Option<String>,
    #[arg(long, value_parser = names::<ModelClass>())]
    pub model: Option<String>,
}

#[derive(Debug, Args)]
pub struct ShowArgs {
    pub id: String,
    /// Print every stored field and the edges instead of the context.
    #[arg(long, conflicts_with = "independent")]
    pub raw: bool,
    /// List every item that can run alongside this one (no dependency path either way).
    #[arg(long)]
    pub independent: bool,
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
    let kind = ItemKind::parse(&args.kind)?;
    let depends = parse_all(&args.depends, ItemId::parse_item)?;
    let from = args.from.as_deref().map(ItemId::parse_item).transpose()?;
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
            summary: args.summary.clone(),
            spec,
            criteria,
            depends,
            from,
            track: args.track.clone(),
            item_type: args.item_type.clone(),
            model,
            checks: args.checks.clone(),
        },
        &ctx.actor(args.actor.actor.as_deref()),
    )?;
    emit(
        &AddResult {
            item: added.item,
            depends: added.depends,
            from: added.from,
        },
        ctx.json,
    )
}

pub fn edit(store: &mut Store, ctx: &Ctx<'_>, args: &EditArgs) -> Result<String, Error> {
    let project = ctx.resolve(store)?.project;
    let id = ItemId::parse_item(&args.id)?;
    let add_depends = parse_all(&args.add_depends, ItemId::parse_item)?;
    let remove_depends = parse_all(&args.remove_depends, ItemId::parse_item)?;
    let model = parse_opt::<ModelClass>(&args.model)?;
    let from = match args.from.as_deref().map(str::trim) {
        None => None,
        Some("") => Some(FromChange::Clear),
        Some(text) => Some(FromChange::Set(ItemId::parse_item(text)?)),
    };

    let mut stdin = Stdin::default();
    let spec = stdin.text("--spec", args.spec.as_deref())?;
    let criteria = stdin.text("--criteria", args.criteria.as_deref())?;

    let edited = item::edit(
        store,
        &project,
        &id,
        EditRequest {
            title: args.title.clone(),
            summary: args.summary.clone(),
            spec,
            criteria,
            track: args.track.clone(),
            item_type: args.item_type.clone(),
            model,
            add_depends,
            remove_depends,
            from,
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
            from_set: edited.from_set,
            from_removed: edited.from_removed,
        },
        ctx.json,
    )
}

pub fn list(store: &Store, ctx: &Ctx<'_>, args: &ListArgs) -> Result<String, Error> {
    let project = ctx.resolve(store)?.project;
    let filter = ListFilter {
        state: parse_opt::<State>(&args.state)?,
        plan: args.plan.as_deref().map(ItemId::parse_plan).transpose()?,
        track: args.track.clone(),
        item_type: args.item_type.clone(),
        model: parse_opt::<ModelClass>(&args.model)?,
    };
    let items = item::list(store, &project, &filter)?;
    let rows = items.into_iter().map(ListRow::from_item).collect();
    emit(&ListResult { items: rows }, ctx.json)
}

pub fn show(store: &Store, ctx: &Ctx<'_>, args: &ShowArgs) -> Result<String, Error> {
    let project = ctx.resolve(store)?.project;
    let id = ItemId::parse_item(&args.id)?;
    if args.raw {
        let raw = item::show_raw(store, &project, &id)?;
        return emit(&ShowRaw(raw), ctx.json);
    }
    if args.independent {
        let found = slice::independent(store, &project, &id, &Registry::builtin(), ctx.now()?)?;
        return emit(&ShowIndependent(found), ctx.json);
    }
    let rendered = slice::show(store, &project, &id, &Registry::builtin(), ctx.now()?)?;
    emit(&ShowText(rendered), ctx.json)
}

/// `show <id>`: prints `text` as is, and omits `text` from `--json`.
#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct ShowText(pub ShowSlice);

impl Render for ShowText {
    fn render_text(&self) -> String {
        self.0.text.clone()
    }
}

/// `prompt <id>`. The library renders the text, because
/// `claim` stores the same string; text mode prints it as is.
#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct SliceText(pub Rendered);

impl Render for SliceText {
    fn render_text(&self) -> String {
        self.0.text.clone()
    }
}

/// `show <id> --independent`.
#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct ShowIndependent(pub Independent);

impl Render for ShowIndependent {
    fn render_text(&self) -> String {
        let found = &self.0;
        if found.items.is_empty() {
            return format!("Nothing can run alongside {}.", found.id);
        }
        let width = found
            .items
            .iter()
            .map(|i| i.id.to_string().len())
            .max()
            .unwrap_or(0);
        let mut lines = vec![format!("Can run alongside {}:", found.id)];
        for item in &found.items {
            lines.push(format!(
                "  {:<width$}  wave {:<2}  {:<11}  {}",
                item.id.to_string(),
                item.wave,
                item.state.as_str(),
                item.title
            ));
        }
        lines.join("\n")
    }
}

// ------------------------------------------------------------------- results

#[derive(Debug, Serialize)]
pub struct AddResult {
    pub item: Item,
    /// The dependency edges written.
    pub depends: Vec<ItemId>,
    /// The item it was attached to, if `--from` was given.
    pub from: Option<ItemId>,
}

impl Render for AddResult {
    fn render_text(&self) -> String {
        let item = &self.item;
        let mut lines = vec![format!(
            "added {} \"{}\" ({}, {})",
            item.id,
            item.title,
            item.kind.as_str(),
            item.state.as_str()
        )];
        for dep in &self.depends {
            lines.push(format!("  depends on {dep}"));
        }
        if let Some(origin) = &self.from {
            lines.push(format!("  from {origin}"));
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
    pub depends_added: Vec<ItemId>,
    pub depends_removed: Vec<ItemId>,
    pub from_set: Option<ItemId>,
    pub from_removed: Option<ItemId>,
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
        if let Some(old) = &self.from_removed {
            lines.push(format!("  detached from {old}"));
        }
        if let Some(origin) = &self.from_set {
            lines.push(format!("  attached to {origin}"));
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
    pub title: String,
    pub summary: Option<String>,
    pub track: Option<String>,
    #[serde(rename = "type")]
    pub item_type: Option<String>,
    pub model: Option<ModelClass>,
}

impl ListRow {
    fn from_item(item: Item) -> ListRow {
        ListRow {
            id: item.id,
            kind: item.kind,
            state: item.state,
            title: item.title,
            summary: item.summary,
            track: item.track,
            item_type: item.item_type,
            model: item.model_class,
        }
    }
}

impl Render for ListResult {
    fn render_text(&self) -> String {
        if self.items.is_empty() {
            return "no items".to_string();
        }
        self.render_table(terminal_width())
    }
}

impl ListResult {
    /// Columns: ID, STATE, TRACK, then the summary (the title when there is
    /// none). The text goes last and unpadded, and ends in one `…` when it
    /// would run past `width`.
    fn render_table(&self, width: usize) -> String {
        let len = |s: &str| s.chars().count();
        let cells: Vec<[String; 3]> = self
            .items
            .iter()
            .map(|i| {
                [
                    i.id.to_string(),
                    i.state.as_str().to_string(),
                    i.track.clone().unwrap_or_else(|| "-".to_string()),
                ]
            })
            .collect();
        let header = ["ID", "STATE", "TRACK"].map(String::from);
        // Widths of the ID, STATE and TRACK columns.
        let mut w = [0usize; 3];
        for row in std::iter::once(&header).chain(cells.iter()) {
            for (w, cell) in w.iter_mut().zip(row.iter()) {
                *w = (*w).max(len(cell));
            }
        }
        let line = |row: &[String; 3], text: &str| {
            let head = format!(
                "{:<w0$}  {:<w1$}  {:<w2$}  ",
                row[0],
                row[1],
                row[2],
                w0 = w[0],
                w1 = w[1],
                w2 = w[2],
            );
            let room = width.saturating_sub(len(&head)).max(MIN_TEXT);
            format!("{head}{}", truncate(text, room))
        };
        let mut lines = vec![line(&header, "SUMMARY")];
        for (row, item) in cells.iter().zip(&self.items) {
            lines.push(line(row, item.summary.as_deref().unwrap_or(&item.title)));
        }
        lines.join("\n")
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
            format!("summary: {}", dash(&item.summary)),
            format!(
                "kind: {}  state: {}",
                item.kind.as_str(),
                item.state.as_str()
            ),
            format!(
                "model: {}  track: {}  type: {}  checks: {}",
                item.model_class.map_or("-", |m| m.as_str()),
                dash(&item.track),
                dash(&item.item_type),
                if item.checks.is_empty() {
                    "-".to_string()
                } else {
                    item.checks.join(", ")
                }
            ),
            format!(
                "risk: {}  reason: {}",
                item.risk.map_or("-", |r| r.as_str()),
                dash(&item.risk_reason)
            ),
            format!(
                "owner: {}  claimed: {}  from plan version: {}",
                dash(&item.owner),
                item.claimed_at
                    .as_deref()
                    .map_or("-".to_string(), |t| time::relative(t, now)),
                item.source_plan_version
                    .map_or("-".to_string(), |v| v.to_string()),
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
