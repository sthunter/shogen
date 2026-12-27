//! Argument definitions and text rendering only: no SQL, no business rules.
//! This module belongs to the binary, so the library never sees clap.

pub mod backup;
pub mod board;
pub mod export;
pub mod item;
pub mod lifecycle;
pub mod plan;
pub mod project;
pub mod prompt;
pub mod style;
pub mod usage;
pub mod verify;

use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use jiff::Timestamp;
use serde::Serialize;
use shogen::Error;
use shogen::output::{Render, to_json};
use shogen::project::{ResolveInput, Resolved, explicit_actor, resolve_actor, resolve_project};
use shogen::store::Store;

#[derive(Debug, Parser)]
#[command(
    name = "shogen",
    version,
    about = "Local-first plan tracker for AI coding agents"
)]
pub struct Cli {
    /// Print the result (or error) as JSON on stdout.
    #[arg(long, global = true)]
    pub json: bool,

    /// Project to act on (overrides SHOGEN_PROJECT and the current directory).
    #[arg(long, global = true, value_name = "NAME")]
    pub project: Option<String>,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Create a project and attach the current git repo, or the current folder outside one.
    Init {
        /// Project name; defaults to the repo or folder name.
        name: Option<String>,
    },
    /// Manage projects, repos and directories.
    #[command(subcommand)]
    Project(project::ProjectCommand),
    /// Change an item.
    Edit(item::EditArgs),
    /// List items, optionally filtered.
    List(item::ListArgs),
    /// Show an item's context: the item, its plan, readiness, upstream handoffs and notes.
    Show(item::ShowArgs),
    /// Print the prompt an agent session starts from: context plus the protocol.
    Prompt(prompt::PromptArgs),
    /// List ready items, in the order `next` picks them.
    Ready(board::ReadyArgs),
    /// Pick the next ready task, and say why.
    Next,
    /// List the open standalone backlog, or add a standalone item (`backlog add`).
    Backlog(board::BacklogArgs),
    /// The project at a glance: columns, what needs you, work in progress, what's next.
    Status,
    /// Claim a ready item to start work on it.
    Claim(lifecycle::ClaimArgs),
    /// Release an in-progress item back to open, with a handoff.
    Release(lifecycle::ReleaseArgs),
    /// Mark an in-progress item done, with a handoff.
    Done(lifecycle::DoneArgs),
    /// Run an item's declared verify commands here and record each result.
    Verify(verify::VerifyArgs),
    /// Attach a progress, finding, gap or assumption note to an item.
    Note(lifecycle::NoteArgs),
    /// Cancel one or more items.
    Cancel(lifecycle::CancelArgs),
    /// Operator: record approval of a finished plan.
    Approve(lifecycle::ApproveArgs),
    /// Operator: return a done item to open, with the reason it came back.
    Reopen(lifecycle::ReopenArgs),
    /// Operator: mark an item done because the work happened elsewhere.
    Close(lifecycle::CloseArgs),
    /// Operator: waive a check on an item, or let it go ahead without an upstream.
    Waive(lifecycle::WaiveArgs),
    /// Write an item or a plan to a Markdown file, as a snapshot (a plan export re-imports).
    Export(export::ExportArgs),
    /// Import, list, show, export and report on plans, and print the plan format.
    #[command(subcommand)]
    Plan(plan::PlanCommand),
    /// Copy the store to backups/, keeping the newest backup_retention copies.
    Backup,
}

/// What the commands need besides the store.
pub struct Ctx<'a> {
    pub home: &'a Path,
    pub project_flag: Option<&'a str>,
    pub json: bool,
}

impl Ctx<'_> {
    /// Explicitly supplied actor (`--as` or `SHOGEN_SESSION`), treating empty as unset.
    pub fn explicit_actor(&self, flag: Option<&str>) -> Option<String> {
        let session = std::env::var("SHOGEN_SESSION").ok();
        explicit_actor(flag, session.as_deref()).map(str::to_string)
    }

    /// Who is acting: the command's `--as`, else `SHOGEN_SESSION`, else `operator`.
    pub fn actor(&self, flag: Option<&str>) -> String {
        resolve_actor(flag, std::env::var("SHOGEN_SESSION").ok().as_deref())
    }

    /// The current time, read once per command. Debug builds take `SHOGEN_NOW`
    /// (RFC 3339) instead when it is set, so tests can pin timestamps and ages;
    /// release builds always use the clock.
    pub fn now(&self) -> Result<Timestamp, Error> {
        #[cfg(debug_assertions)]
        if let Some(text) = std::env::var("SHOGEN_NOW").ok().filter(|s| !s.is_empty()) {
            return text.parse().map_err(|e| Error::Usage {
                message: format!("SHOGEN_NOW is not an RFC 3339 time: {e}"),
            });
        }
        Ok(Timestamp::now())
    }

    /// The project for commands that act on "the current project".
    pub fn resolve(&self, store: &Store) -> Result<Resolved, Error> {
        let cwd = current_dir()?;
        let env = std::env::var("SHOGEN_PROJECT").ok();
        resolve_project(
            store,
            &ResolveInput {
                flag: self.project_flag,
                env: env.as_deref(),
                cwd: &cwd,
                home: self.home,
            },
        )
    }
}

pub fn current_dir() -> Result<PathBuf, Error> {
    std::env::current_dir().map_err(|e| Error::BadPath {
        path: PathBuf::from("."),
        reason: format!("cannot read the current directory: {e}"),
    })
}

/// Run a subcommand and return what to print on stdout.
pub fn dispatch(cli: &Cli, command: &Command, home: &Path) -> Result<String, Error> {
    // Commands that never touch the store run before it is opened.
    if let Command::Plan(plan::PlanCommand::Format) = command {
        return plan::format(cli.json);
    }
    let mut store = Store::open(home)?;
    let ctx = Ctx {
        home,
        project_flag: cli.project.as_deref(),
        json: cli.json,
    };
    match command {
        Command::Init { name } => project::init(&mut store, &ctx, name.as_deref()),
        Command::Project(sub) => project::run(&mut store, &ctx, sub),
        Command::Edit(args) => item::edit(&mut store, &ctx, args),
        Command::List(args) => item::list(&store, &ctx, args),
        Command::Show(args) => item::show(&store, &ctx, args),
        Command::Prompt(args) => prompt::prompt(&store, &ctx, args),
        Command::Ready(args) => board::ready(&store, &ctx, args),
        Command::Next => board::next(&store, &ctx),
        Command::Backlog(args) => board::backlog_cmd(&mut store, &ctx, args),
        Command::Status => board::status_cmd(&store, &ctx),
        Command::Claim(args) => lifecycle::claim(&mut store, &ctx, args),
        Command::Release(args) => lifecycle::release(&mut store, &ctx, args),
        Command::Done(args) => lifecycle::done(&mut store, &ctx, args),
        Command::Verify(args) => verify::verify(&mut store, &ctx, args),
        Command::Note(args) => lifecycle::note(&mut store, &ctx, args),
        Command::Cancel(args) => lifecycle::cancel(&mut store, &ctx, args),
        Command::Approve(args) => lifecycle::approve(&mut store, &ctx, args),
        Command::Reopen(args) => lifecycle::reopen(&mut store, &ctx, args),
        Command::Close(args) => lifecycle::close(&mut store, &ctx, args),
        Command::Waive(args) => lifecycle::waive(&mut store, &ctx, args),
        Command::Export(args) => export::export_cmd(&store, &ctx, args),
        Command::Plan(sub) => plan::run(&mut store, &ctx, sub),
        Command::Backup => backup::backup_store(&store, &ctx),
    }
}

/// Text and JSON come from the same value.
pub fn emit<T: Serialize + Render>(value: &T, json: bool) -> Result<String, Error> {
    if json {
        to_json(value)
    } else {
        Ok(value.render_text())
    }
}

/// The width to fit listings into: the `COLUMNS` variable when the shell
/// exports it, else 80. (No terminal crate, so no direct query.)
pub fn terminal_width() -> usize {
    std::env::var("COLUMNS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|w| *w > 0)
        .unwrap_or(80)
}

/// The least room a listing leaves for an item's text, however narrow the
/// terminal: below this the line wraps instead.
pub const MIN_TEXT: usize = 20;

/// Cut `text` to at most `max` characters, ending in `…` when it was cut.
pub fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let kept: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{kept}…")
}
