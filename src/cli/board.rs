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
use shogen::output::{Render, to_json};
use shogen::store::Store;
use shogen::store::snapshot::load_snapshot;

use super::style::{Style, padded};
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
    let report = Status(status(&eval, &snapshot));
    if ctx.json {
        to_json(&report)
    } else {
        Ok(report.render_styled(Style::for_stdout()))
    }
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
        self.render_styled(Style::PLAIN)
    }
}

impl Status {
    fn render_styled(&self, s: Style) -> String {
        let r = &self.0;
        let mut out = vec![format!("{} {}", s.dim("Project:"), r.project)];

        let sep = format!(" {} ", s.dim("·"));
        let mut counts: Vec<String> = Column::ALL
            .iter()
            .map(|c| {
                let n = r.columns.get(*c);
                let text = format!("{} {n}", c.label());
                if n == 0 {
                    return s.dim(&text);
                }
                match c {
                    Column::Ready | Column::Accepted => s.green(&text),
                    Column::Blocked => s.yellow(&text),
                    Column::CheckFailed => s.red(&text),
                    Column::AwaitingUpstream | Column::InProgress | Column::AwaitingChecks => {
                        s.dim(&text)
                    }
                }
            })
            .collect();
        counts.push(s.dim(&format!("Backlog {}", r.columns.backlog)));
        out.push(counts.join(&sep));

        let needs = &r.needs_you;
        if needs.is_empty() {
            out.push(s.dim("Needs you: nothing"));
        } else {
            let header = if needs.check_failed.is_empty() {
                s.yellow("Needs you:")
            } else {
                s.red("Needs you:")
            };
            out.push(header);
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
                    "  {}  {}",
                    status_line(line, width, |id| s.yellow(id)),
                    s.dim("(operator item ready)")
                ));
            }
            for plan in &needs.plans_awaiting_approval {
                out.push(format!(
                    "  {}  {}  {}",
                    padded(&plan.id.to_string(), width, |id| s.yellow(id)),
                    plan.title,
                    s.dim("(awaiting approval)")
                ));
            }
            for failed in &needs.check_failed {
                let tag = format!("(check failed: {})", failed.failed.join(", "));
                out.push(format!(
                    "  {}  {}",
                    status_line(&failed.item, width, |id| s.red(id)),
                    s.dim(&tag)
                ));
            }
            for pending in &needs.pending_revisions {
                let rev = &pending.revision;
                let tag = format!(
                    "(revision pending: {} v{} changes {})",
                    rev.plan,
                    rev.version,
                    rev.fields.join(", ")
                );
                out.push(format!(
                    "  {}  {}",
                    status_line(&pending.item, width, |id| s.yellow(id)),
                    s.dim(&tag)
                ));
            }
            for flagged in &needs.upstream_flags {
                let tag = format!("({})", flagged.flag.text);
                out.push(format!(
                    "  {}  {}",
                    status_line(&flagged.item, width, |id| s.yellow(id)),
                    s.dim(&tag)
                ));
            }
        }

        if r.in_progress.is_empty() {
            out.push(s.dim("In progress: none"));
        } else {
            out.push(s.dim("In progress:"));
            let width = id_width(r.in_progress.iter().map(|p| &p.item));
            for p in &r.in_progress {
                let age = |t: &Option<String>| {
                    t.as_deref()
                        .map_or("-".to_string(), |t| time::relative(t, r.now))
                };
                let meta = format!(
                    "({}, claimed {}, last event {})",
                    p.owner.as_deref().unwrap_or("no owner"),
                    age(&p.claimed_at),
                    age(&p.last_event_at)
                );
                out.push(format!(
                    "  {}  {}",
                    status_line(&p.item, width, |id| s.cyan(id)),
                    s.dim(&meta)
                ));
            }
        }

        if r.next.is_empty() {
            out.push(s.dim(&format!("Next: {NOTHING_READY}")));
        } else {
            out.push(s.dim("Next:"));
            let width = id_width(r.next.iter());
            let room = terminal_width().saturating_sub(2 + width + 2).max(MIN_TEXT);
            for line in &r.next {
                let text = line.summary.as_deref().unwrap_or(&line.title);
                out.push(format!(
                    "  {}  {}",
                    padded(&line.id.to_string(), width, |id| s.cyan(id)),
                    truncate(text, room)
                ));
            }
        }
        out.join("\n")
    }
}

fn status_line(line: &Line, width: usize, paint_id: impl FnOnce(&str) -> String) -> String {
    let mut text = format!(
        "{}  {}",
        padded(&line.id.to_string(), width, paint_id),
        line.title
    );
    if let Some(summary) = &line.summary {
        text.push_str(" — ");
        text.push_str(summary);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use shogen::derive::flags::{FlagKind, UpstreamFlag};
    use shogen::derive::status::{Counts, FailedItem, FlaggedItem, InProgress, NeedsYou, PlanLine};

    fn sample_status() -> Status {
        let now = "2026-11-28T12:00:00Z".parse().unwrap();
        let line = |id: &str, kind: ItemKind, title: &str, summary: Option<&str>| Line {
            id: ItemId::parse(id).unwrap(),
            kind,
            title: title.to_string(),
            summary: summary.map(str::to_string),
        };
        let counts = Counts {
            awaiting_upstream: 1,
            ready: 2,
            in_progress: 1,
            blocked: 1,
            check_failed: 1,
            accepted: 2,
            ..Counts::default()
        };

        Status(StatusReport {
            project: "alpha".to_string(),
            as_of: "2026-11-28T12:00:00.000Z".to_string(),
            now,
            columns: counts,
            needs_you: NeedsYou {
                operator_items: vec![line("OP-1", ItemKind::Operator, "Cutover", None)],
                plans_awaiting_approval: vec![PlanLine {
                    id: ItemId::parse("PLAN-1").unwrap(),
                    title: "Groundwork".to_string(),
                }],
                check_failed: vec![FailedItem {
                    item: line("T-10", ItemKind::Task, "Verify", Some("boom")),
                    failed: vec!["verify".to_string()],
                }],
                pending_revisions: vec![],
                upstream_flags: vec![FlaggedItem {
                    item: line("T-9", ItemKind::Task, "Needs dropped", None),
                    flag: UpstreamFlag {
                        kind: FlagKind::DependencyCancelled,
                        upstream: ItemId::parse("T-8").unwrap(),
                        text: "dependency T-8 cancelled: waive, cancel or replan".to_string(),
                    },
                }],
            },
            in_progress: vec![InProgress {
                item: line("T-3", ItemKind::Task, "Derived state", Some("columns")),
                owner: Some("agent-7".to_string()),
                claimed_at: Some("2026-11-28T09:00:00.000Z".to_string()),
                last_event_at: Some("2026-11-28T11:55:00.000Z".to_string()),
            }],
            next: vec![line(
                "T-5",
                ItemKind::Task,
                "Plan import",
                Some("create-only"),
            )],
        })
    }

    fn strip_ansi(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                for next in chars.by_ref() {
                    if next == 'm' {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    #[test]
    fn status_styled_matches_plain_text_once_ansi_is_stripped() {
        let status = sample_status();
        let plain = status.render_text();
        let styled = status.render_styled(Style::COLOR);

        assert!(!plain.contains('\x1b'));
        assert!(styled.contains("\x1b[2mProject:\x1b[0m alpha"));
        assert!(styled.contains("\x1b[2mUpcoming 1\x1b[0m"));
        assert!(styled.contains("\x1b[32mReady 2\x1b[0m"));
        assert!(styled.contains("\x1b[2mIn progress 1\x1b[0m"));
        assert!(styled.contains("\x1b[33mBlocked 1\x1b[0m"));
        assert!(styled.contains("\x1b[2mChecking 0\x1b[0m"));
        assert!(styled.contains("\x1b[31mCheck failed 1\x1b[0m"));
        assert!(styled.contains("\x1b[32mAccepted 2\x1b[0m"));
        assert!(styled.contains("\x1b[2mBacklog 0\x1b[0m"));
        assert!(styled.contains("\x1b[31mNeeds you:\x1b[0m"));
        assert!(
            styled.contains("\x1b[33mOP-1\x1b[0m    Cutover  \x1b[2m(operator item ready)\x1b[0m")
        );
        assert!(styled.contains(
            "\x1b[31mT-10\x1b[0m    Verify — boom  \x1b[2m(check failed: verify)\x1b[0m"
        ));
        assert!(styled.contains("\x1b[2mIn progress:\x1b[0m"));
        assert!(styled.contains("\x1b[36mT-3\x1b[0m  Derived state — columns  \x1b[2m(agent-7, claimed 3h ago, last event 5m ago)\x1b[0m"));
        assert!(styled.contains("\x1b[2mNext:\x1b[0m"));
        assert!(styled.contains("\x1b[36mT-5\x1b[0m  create-only"));
        assert_eq!(strip_ansi(&styled), plain);
    }

    #[test]
    fn status_empty_sections_dim_secondary_labels() {
        let now = "2026-11-28T12:00:00Z".parse().unwrap();
        let status = Status(StatusReport {
            project: "empty".to_string(),
            as_of: "2026-11-28T12:00:00.000Z".to_string(),
            now,
            columns: Counts::default(),
            needs_you: NeedsYou::default(),
            in_progress: vec![],
            next: vec![],
        });
        let plain = status.render_text();
        let styled = status.render_styled(Style::COLOR);

        assert!(styled.contains("\x1b[2mNeeds you: nothing\x1b[0m"));
        assert!(styled.contains("\x1b[2mIn progress: none\x1b[0m"));
        assert!(styled.contains("\x1b[2mNext: Nothing is ready.\x1b[0m"));
        assert_eq!(strip_ansi(&styled), plain);
    }

    #[test]
    fn status_needs_you_without_failures_uses_yellow_header() {
        let mut status = sample_status();
        status.0.needs_you.check_failed.clear();
        let styled = status.render_styled(Style::COLOR);
        assert!(styled.contains("\x1b[33mNeeds you:\x1b[0m"));
    }
}
