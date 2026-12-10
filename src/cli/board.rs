//! `ready`, `next` and `status`: clap definitions, result types and text
//! rendering over the library's derived state.

use clap::{Args, Subcommand};
use serde::Serialize;
use shogen::Error;
use shogen::derive::backlog::{BacklogRow, backlog};
use shogen::derive::checks::Registry;
use shogen::derive::columns::Column;
use shogen::derive::order::{self, Pick};
use shogen::derive::status::{Line, StatusReport, status};
use shogen::derive::{Evaluation, Snapshot, evaluate};
use shogen::model::{ItemId, ItemKind, Project, time};
use shogen::output::Render;
use shogen::store::Store;
use shogen::store::snapshot::load_snapshot;

use super::{Ctx, MIN_TEXT, emit, terminal_width, truncate};

#[derive(Debug, Args)]
pub struct ReadyArgs {
    /// Only items in this plan.
    #[arg(long, value_name = "PLAN-n")]
    pub plan: Option<String>,
}

/// Load the project's snapshot and evaluate it with this build's checks.
fn derive(
    store: &Store,
    ctx: &Ctx<'_>,
    project: &Project,
) -> Result<(Snapshot, Evaluation), Error> {
    let snapshot = load_snapshot(store.conn(), project)?;
    let eval = evaluate(&snapshot, &Registry::builtin(), ctx.now()?);
    Ok((snapshot, eval))
}

/// An item as `ready` and `next` show it: its line plus its plan.
#[derive(Debug, Serialize)]
pub struct Row {
    #[serde(flatten)]
    pub line: Line,
    pub plan: Option<ItemId>,
}

impl Row {
    fn of(snapshot: &Snapshot, id: &ItemId) -> Option<Row> {
        let item = snapshot.item(id)?;
        Some(Row {
            line: Line::of(item),
            plan: snapshot.plan_of.get(id).map(|slot| slot.plan.clone()),
        })
    }
}

/// `T-4  Title — summary`, with the ID padded to `id_width`.
fn title_line(line: &Line, id_width: usize, marker: &str) -> String {
    let mut text = format!("{:<id_width$}  {}{marker}", line.id.to_string(), line.title);
    if let Some(summary) = &line.summary {
        text.push_str(" — ");
        text.push_str(summary);
    }
    text
}

fn id_width<'a>(lines: impl Iterator<Item = &'a Line>) -> usize {
    lines.map(|l| l.id.to_string().len()).max().unwrap_or(0)
}

const NOTHING_READY: &str = "Nothing is ready.";

// --------------------------------------------------------------------- ready

pub fn ready(store: &Store, ctx: &Ctx<'_>, args: &ReadyArgs) -> Result<String, Error> {
    let project = ctx.resolve(store)?.project;
    let plan = args.plan.as_deref().map(ItemId::parse_plan).transpose()?;
    let (snapshot, eval) = derive(store, ctx, &project)?;
    let items = order::ready_items(&eval, &snapshot, plan.as_ref())
        .iter()
        .filter_map(|id| Row::of(&snapshot, id))
        .collect();
    emit(&ReadyResult { items }, ctx.json)
}

#[derive(Debug, Serialize)]
pub struct ReadyResult {
    pub items: Vec<Row>,
}

impl Render for ReadyResult {
    fn render_text(&self) -> String {
        if self.items.is_empty() {
            return NOTHING_READY.to_string();
        }
        let width = id_width(self.items.iter().map(|r| &r.line));
        self.items
            .iter()
            .map(|r| {
                let marker = if r.line.kind == ItemKind::Operator {
                    " (operator)"
                } else {
                    ""
                };
                title_line(&r.line, width, marker)
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

// ---------------------------------------------------------------------- next

pub fn next(store: &Store, ctx: &Ctx<'_>) -> Result<String, Error> {
    let project = ctx.resolve(store)?.project;
    let (snapshot, eval) = derive(store, ctx, &project)?;
    let result = match order::next(&eval, &snapshot) {
        Some(Pick { id, reason }) => NextResult {
            item: Row::of(&snapshot, &id),
            reason: Some(reason),
        },
        None => NextResult {
            item: None,
            reason: None,
        },
    };
    emit(&result, ctx.json)
}

#[derive(Debug, Serialize)]
pub struct NextResult {
    /// `null` when nothing is ready.
    pub item: Option<Row>,
    pub reason: Option<String>,
}

impl Render for NextResult {
    fn render_text(&self) -> String {
        match &self.item {
            None => NOTHING_READY.to_string(),
            Some(row) => format!(
                "{}\nwhy: {}",
                title_line(&row.line, 0, ""),
                self.reason.as_deref().unwrap_or("")
            ),
        }
    }
}

// ------------------------------------------------------------------- backlog

#[derive(Debug, Args)]
pub struct BacklogArgs {
    /// Only items with this type.
    #[arg(long = "type", value_name = "TEXT")]
    pub item_type: Option<String>,

    #[command(subcommand)]
    pub command: Option<BacklogCommand>,
}

#[derive(Debug, Subcommand)]
pub enum BacklogCommand {
    /// Add a standalone task (or operator item) to the backlog.
    Add(super::item::AddArgs),
}

pub fn backlog_cmd(store: &mut Store, ctx: &Ctx<'_>, args: &BacklogArgs) -> Result<String, Error> {
    if let Some(BacklogCommand::Add(add_args)) = &args.command {
        if args.item_type.is_some() {
            return Err(Error::Usage {
                message: "--type goes after `backlog add`, not before it".to_string(),
            });
        }
        return super::item::add(store, ctx, add_args);
    }
    let project = ctx.resolve(store)?.project;
    let (snapshot, eval) = derive(store, ctx, &project)?;
    let mut items = backlog(&snapshot, &eval);
    if let Some(want) = &args.item_type {
        items.retain(|r| r.item_type.as_deref() == Some(want.as_str()));
    }
    emit(&BacklogResult { items }, ctx.json)
}

#[derive(Debug, Serialize)]
pub struct BacklogResult {
    pub items: Vec<BacklogRow>,
}

impl Render for BacklogResult {
    fn render_text(&self) -> String {
        if self.items.is_empty() {
            return "The backlog is empty.".to_string();
        }
        self.render_lines(terminal_width())
    }
}

impl BacklogResult {
    /// `T-25  fix  summary   needs T-21   from T-11`. The `type`, `needs` and
    /// `from` columns are omitted when empty, and the text is cut with one `…`
    /// so every column stays on the line and lines up.
    fn render_lines(&self, width: usize) -> String {
        let len = |s: &str| s.chars().count();
        let sep = "   ";
        let id_w = self.items.iter().map(|r| len(&r.id.to_string())).max();
        let id_w = id_w.unwrap_or(0);
        let type_w = self
            .items
            .iter()
            .map(|r| r.item_type.as_deref().map_or(0, len))
            .max()
            .unwrap_or(0);
        let type_prefix_w = if type_w > 0 { type_w + 2 } else { 0 };
        let needs_of = |r: &BacklogRow| {
            let ids: Vec<String> = r.needs.iter().map(ToString::to_string).collect();
            if ids.is_empty() {
                String::new()
            } else {
                format!("needs {}", ids.join(", "))
            }
        };
        let needs_w = self.items.iter().map(|r| len(&needs_of(r))).max();
        let needs_w = needs_w.unwrap_or(0);
        let from_w = self
            .items
            .iter()
            .map(|r| r.from.as_ref().map_or(0, |f| len(&format!("from {f}"))))
            .max()
            .unwrap_or(0);
        let tail_w = [needs_w, from_w]
            .iter()
            .filter(|w| **w > 0)
            .map(|w| sep.len() + w)
            .sum::<usize>();
        let room = width
            .saturating_sub(id_w + 2 + type_prefix_w + tail_w)
            .max(MIN_TEXT);
        let text_w = self
            .items
            .iter()
            .map(|r| len(r.text()))
            .max()
            .unwrap_or(0)
            .min(room);

        self.items
            .iter()
            .map(|r| {
                let mut out = format!("{:<id_w$}  ", r.id.to_string());
                if type_w > 0 {
                    out.push_str(&format!(
                        "{:<type_w$}  ",
                        r.item_type.as_deref().unwrap_or("")
                    ));
                }
                let text = truncate(r.text(), room);
                if tail_w == 0 {
                    out.push_str(&text);
                    return out;
                }
                out.push_str(&format!("{text:<text_w$}"));
                if needs_w > 0 {
                    out.push_str(&format!("{sep}{:<needs_w$}", needs_of(r)));
                }
                if let Some(from) = &r.from {
                    out.push_str(&format!("{sep}from {from}"));
                }
                out.trim_end().to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

// -------------------------------------------------------------------- status

pub const NO_PROJECT: &str = "No Shogen project for this directory.";

pub fn status_cmd(store: &Store, ctx: &Ctx<'_>) -> Result<String, Error> {
    // Outside any project, status succeeds and says so, so agents can
    // ignore Shogen cleanly. A project named explicitly that doesn't exist
    // is still an error.
    let project = match ctx.resolve(store) {
        Ok(resolved) => resolved.project,
        Err(Error::NoProject) => return emit(&NoProject::new(), ctx.json),
        Err(e) => return Err(e),
    };
    let (snapshot, eval) = derive(store, ctx, &project)?;
    emit(&Status(status(&eval, &snapshot)), ctx.json)
}

#[derive(Debug, Serialize)]
pub struct NoProject {
    pub project: Option<String>,
    pub message: &'static str,
}

impl NoProject {
    fn new() -> NoProject {
        NoProject {
            project: None,
            message: NO_PROJECT,
        }
    }
}

impl Render for NoProject {
    fn render_text(&self) -> String {
        self.message.to_string()
    }
}

/// `transparent` makes the JSON the report itself.
#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct Status(pub StatusReport);

impl Render for Status {
    fn render_text(&self) -> String {
        let r = &self.0;
        let mut out = vec![format!("Project: {}", r.project)];

        let mut counts: Vec<String> = Column::ALL
            .iter()
            .map(|c| format!("{} {}", c.label(), r.columns.get(*c)))
            .collect();
        counts.push(format!("Backlog {}", r.columns.backlog));
        out.push(counts.join(" · "));

        let needs = &r.needs_you;
        if needs.is_empty() {
            out.push("Needs you: nothing".to_string());
        } else {
            out.push("Needs you:".to_string());
            let width = needs
                .operator_items
                .iter()
                .map(|l| l.id.to_string().len())
                .chain(
                    needs
                        .plans_awaiting_approval
                        .iter()
                        .map(|p| p.id.to_string().len()),
                )
                .chain(
                    needs
                        .check_failed
                        .iter()
                        .map(|f| f.item.id.to_string().len()),
                )
                .chain(
                    needs
                        .pending_revisions
                        .iter()
                        .map(|r| r.item.id.to_string().len()),
                )
                .chain(
                    needs
                        .upstream_flags
                        .iter()
                        .map(|f| f.item.id.to_string().len()),
                )
                .max()
                .unwrap_or(0);
            for line in &needs.operator_items {
                out.push(format!(
                    "  {}  (operator item ready)",
                    title_line(line, width, "")
                ));
            }
            for plan in &needs.plans_awaiting_approval {
                out.push(format!(
                    "  {:<width$}  {}  (awaiting approval)",
                    plan.id.to_string(),
                    plan.title
                ));
            }
            for failed in &needs.check_failed {
                out.push(format!(
                    "  {}  (check failed: {})",
                    title_line(&failed.item, width, ""),
                    failed.failed.join(", ")
                ));
            }
            for pending in &needs.pending_revisions {
                let rev = &pending.revision;
                out.push(format!(
                    "  {}  (revision pending: {} v{} changes {})",
                    title_line(&pending.item, width, ""),
                    rev.plan,
                    rev.version,
                    rev.fields.join(", ")
                ));
            }
            for flagged in &needs.upstream_flags {
                out.push(format!(
                    "  {}  ({})",
                    title_line(&flagged.item, width, ""),
                    flagged.flag.text
                ));
            }
        }

        if r.in_progress.is_empty() {
            out.push("In progress: none".to_string());
        } else {
            out.push("In progress:".to_string());
            let width = id_width(r.in_progress.iter().map(|p| &p.item));
            for p in &r.in_progress {
                let age = |t: &Option<String>| {
                    t.as_deref()
                        .map_or("-".to_string(), |t| time::relative(t, r.now))
                };
                out.push(format!(
                    "  {}  ({}, claimed {}, last event {})",
                    title_line(&p.item, width, ""),
                    p.owner.as_deref().unwrap_or("no owner"),
                    age(&p.claimed_at),
                    age(&p.last_event_at)
                ));
            }
        }

        if r.next.is_empty() {
            out.push(format!("Next: {NOTHING_READY}"));
        } else {
            out.push("Next:".to_string());
            let width = id_width(r.next.iter());
            let room = terminal_width().saturating_sub(2 + width + 2).max(MIN_TEXT);
            for line in &r.next {
                let text = line.summary.as_deref().unwrap_or(&line.title);
                out.push(format!(
                    "  {:<width$}  {}",
                    line.id.to_string(),
                    truncate(text, room)
                ));
            }
        }
        out.join("\n")
    }
}
