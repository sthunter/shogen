//! `claim`, `release`, `done`, `note`, `triage` and `cancel`: clap
//! definitions, stdin/file input reading, result types and text rendering.

use std::io::Read;
use std::path::PathBuf;

use clap::Args;
use clap::builder::PossibleValuesParser;
use serde::Serialize;
use shogen::Error;
use shogen::derive::checks::Registry;
use shogen::item::lifecycle::{self, Cancelled, Claimed, Completed, Released, Triaged};
use shogen::model::{ItemId, Named, Note, NoteKind, Triage};
use shogen::output::Render;
use shogen::store::Store;

use super::item::ActorArg;
use super::{Ctx, emit};

// ---------------------------------------------------------------------- args

#[derive(Debug, Args)]
pub struct ClaimArgs {
    /// Item ID to claim.
    pub id: String,
    #[command(flatten)]
    pub actor: ActorArg,
}

#[derive(Debug, Args)]
pub struct HandoffArgs {
    /// Handoff text, or `-` to read it from stdin.
    #[arg(
        long,
        value_name = "TEXT|-",
        allow_hyphen_values = true,
        conflicts_with = "handoff_file"
    )]
    pub handoff: Option<String>,
    /// Path to a file containing the handoff text.
    #[arg(long, value_name = "PATH", conflicts_with = "handoff")]
    pub handoff_file: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct ReleaseArgs {
    /// Item ID to release back to open.
    pub id: String,
    #[command(flatten)]
    pub handoff: HandoffArgs,
    #[command(flatten)]
    pub actor: ActorArg,
}

#[derive(Debug, Args)]
pub struct DoneArgs {
    /// Item ID to mark done.
    pub id: String,
    #[command(flatten)]
    pub handoff: HandoffArgs,
    #[command(flatten)]
    pub actor: ActorArg,
}

#[derive(Debug, Args)]
pub struct NoteArgs {
    /// Item ID to attach the note to.
    pub id: String,
    /// Note kind: progress (default), finding, gap or assumption.
    #[arg(
        long,
        default_value = "progress",
        value_parser = PossibleValuesParser::new(NoteKind::user_names())
    )]
    pub kind: String,
    /// Note text, or `-` to read it from stdin.
    #[arg(value_name = "TEXT|-", allow_hyphen_values = true)]
    pub body: String,
    #[command(flatten)]
    pub actor: ActorArg,
}

#[derive(Debug, Args)]
pub struct TriageArgs {
    /// One or more item IDs followed by `ready` or `backlog`.
    #[arg(required = true, num_args = 2.., value_name = "ID... ready|backlog")]
    pub args: Vec<String>,
    #[command(flatten)]
    pub actor: ActorArg,
}

#[derive(Debug, Args)]
pub struct CancelArgs {
    /// One or more item IDs to cancel.
    #[arg(required = true, value_name = "ID")]
    pub ids: Vec<String>,
    /// Why the item is being cancelled (required once started or in an active plan).
    #[arg(long, value_name = "TEXT")]
    pub reason: Option<String>,
    #[command(flatten)]
    pub actor: ActorArg,
}

// ------------------------------------------------------------------ handlers

pub fn claim(store: &mut Store, ctx: &Ctx<'_>, args: &ClaimArgs) -> Result<String, Error> {
    let project = ctx.resolve(store)?.project;
    let id = ItemId::parse_item(&args.id)?;
    let now = ctx.now()?;
    let actor = ctx.actor(args.actor.actor.as_deref());
    let claimed = lifecycle::claim(store, &project, &id, &actor, &Registry::builtin(), now)?;
    emit(&ClaimResult(claimed), ctx.json)
}

pub fn release(store: &mut Store, ctx: &Ctx<'_>, args: &ReleaseArgs) -> Result<String, Error> {
    let project = ctx.resolve(store)?.project;
    let id = ItemId::parse_item(&args.id)?;
    let now = ctx.now()?;
    let actor = ctx.actor(args.actor.actor.as_deref());
    let handoff = read_handoff(&args.handoff)?;
    let released = lifecycle::release(store, &project, &id, handoff.as_deref(), &actor, now)?;
    emit(&ReleaseResult(released), ctx.json)
}

pub fn done(store: &mut Store, ctx: &Ctx<'_>, args: &DoneArgs) -> Result<String, Error> {
    let project = ctx.resolve(store)?.project;
    let id = ItemId::parse_item(&args.id)?;
    let now = ctx.now()?;
    let actor = ctx.actor(args.actor.actor.as_deref());
    let handoff = read_handoff(&args.handoff)?;
    let completed = lifecycle::done(
        store,
        &project,
        &id,
        handoff.as_deref(),
        &actor,
        &Registry::builtin(),
        now,
    )?;
    emit(&DoneResult(completed), ctx.json)
}

pub fn note(store: &mut Store, ctx: &Ctx<'_>, args: &NoteArgs) -> Result<String, Error> {
    let project = ctx.resolve(store)?.project;
    let id = ItemId::parse_item(&args.id)?;
    let kind = NoteKind::parse_user(&args.kind)?;
    let now = ctx.now()?;
    let actor = ctx.actor(args.actor.actor.as_deref());
    let body = if args.body == "-" {
        read_stdin("note")?
    } else {
        args.body.clone()
    };
    let saved = lifecycle::add_note(store, &project, &id, kind, &body, &actor, now)?;
    emit(&NoteResult { note: saved }, ctx.json)
}

pub fn triage(store: &mut Store, ctx: &Ctx<'_>, args: &TriageArgs) -> Result<String, Error> {
    let Some((triage_arg, id_args)) = args.args.split_last() else {
        return Err(Error::Usage {
            message: "expected at least one item ID followed by ready|backlog".to_string(),
        });
    };
    let target = Triage::parse(triage_arg).map_err(|_| Error::Usage {
        message: format!(
            "invalid triage {triage_arg:?}: expected one of: {}",
            Triage::names().join(", ")
        ),
    })?;
    let ids: Vec<ItemId> = id_args
        .iter()
        .map(|s| ItemId::parse_item(s))
        .collect::<Result<_, _>>()?;

    let project = ctx.resolve(store)?.project;
    let now = ctx.now()?;
    let actor = ctx.actor(args.actor.actor.as_deref());
    let triaged = lifecycle::triage(store, &project, &ids, target, &actor, now)?;
    emit(&TriageResult(triaged), ctx.json)
}

pub fn cancel(store: &mut Store, ctx: &Ctx<'_>, args: &CancelArgs) -> Result<String, Error> {
    let ids: Vec<ItemId> = args
        .ids
        .iter()
        .map(|s| ItemId::parse_item(s))
        .collect::<Result<_, _>>()?;
    let project = ctx.resolve(store)?.project;
    let now = ctx.now()?;
    let actor = ctx.actor(args.actor.actor.as_deref());
    let cancelled = lifecycle::cancel(store, &project, &ids, args.reason.as_deref(), &actor, now)?;
    emit(&CancelResult(cancelled), ctx.json)
}

fn read_stdin(label: &str) -> Result<String, Error> {
    let mut text = String::new();
    std::io::stdin()
        .read_to_string(&mut text)
        .map_err(|e| Error::Usage {
            message: format!("cannot read stdin for {label}: {e}"),
        })?;
    Ok(text)
}

fn read_handoff(args: &HandoffArgs) -> Result<Option<String>, Error> {
    if let Some(path) = &args.handoff_file {
        let text = std::fs::read_to_string(path).map_err(|e| Error::BadPath {
            path: path.clone(),
            reason: format!("cannot read handoff file: {e}"),
        })?;
        return Ok(Some(text));
    }
    match args.handoff.as_deref() {
        Some("-") => Ok(Some(read_stdin("--handoff")?)),
        Some(text) => Ok(Some(text.to_string())),
        None => Ok(None),
    }
}

// ------------------------------------------------------------------- results

#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct ClaimResult(pub Claimed);

impl Render for ClaimResult {
    fn render_text(&self) -> String {
        format!("claimed {} (owner: {})", self.0.id, self.0.owner)
    }
}

#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct ReleaseResult(pub Released);

impl Render for ReleaseResult {
    fn render_text(&self) -> String {
        with_warnings(
            format!("released {} ({})", self.0.id, self.0.state.as_str()),
            &self.0.warnings,
        )
    }
}

#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct DoneResult(pub Completed);

impl Render for DoneResult {
    fn render_text(&self) -> String {
        let status = if self.0.accepted {
            "accepted"
        } else {
            "awaiting checks"
        };
        with_warnings(format!("done {} ({status})", self.0.id), &self.0.warnings)
    }
}

#[derive(Debug, Serialize)]
pub struct NoteResult {
    pub note: Note,
}

impl Render for NoteResult {
    fn render_text(&self) -> String {
        format!(
            "noted {} ({}, #{})",
            self.note.item_id,
            self.note.kind.as_str(),
            self.note.id
        )
    }
}

#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct TriageResult(pub Triaged);

impl Render for TriageResult {
    fn render_text(&self) -> String {
        let target = self.0.triage.as_str();
        self.0
            .items
            .iter()
            .map(|item| {
                if item.changed {
                    format!("triaged {} → {target}", item.id)
                } else {
                    format!("{} already {target}", item.id)
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct CancelResult(pub Cancelled);

impl Render for CancelResult {
    fn render_text(&self) -> String {
        let suffix = match &self.0.reason {
            Some(r) => format!(" (reason: {r})"),
            None => String::new(),
        };
        self.0
            .items
            .iter()
            .map(|item| format!("cancelled {}{suffix}", item.id))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn with_warnings(head: String, warnings: &[String]) -> String {
    if warnings.is_empty() {
        return head;
    }
    let mut lines = vec![head];
    for w in warnings {
        lines.push(format!("warning: {w}"));
    }
    lines.join("\n")
}
