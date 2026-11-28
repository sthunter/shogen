//! Argument definitions and text rendering only: no SQL, no business rules.
//! This module belongs to the binary, so the library never sees clap.

pub mod board;
pub mod item;
pub mod project;
pub mod usage;

use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use serde::Serialize;
use shogen::Error;
use shogen::output::{Render, to_json};
use shogen::project::{ResolveInput, Resolved, resolve_actor, resolve_project};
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
    /// Create a project, and attach the current git repo if there is one.
    Init {
        /// Project name; defaults to the repo directory name.
        name: Option<String>,
    },
    /// Manage projects, repos and directories.
    #[command(subcommand)]
    Project(project::ProjectCommand),
    /// Add a task (or an operator item).
    Add(item::AddArgs),
    /// Change an item.
    Edit(item::EditArgs),
    /// List items, optionally filtered.
    List(item::ListArgs),
    /// Show an item.
    Show(item::ShowArgs),
    /// List ready items, in the order `next` picks them.
    Ready(board::ReadyArgs),
    /// Pick the next ready task, and say why.
    Next(board::NextArgs),
    /// The project at a glance: columns, what needs you, work in progress, what's next.
    Status,
}

/// What the commands need besides the store.
pub struct Ctx<'a> {
    pub home: &'a Path,
    pub project_flag: Option<&'a str>,
    pub json: bool,
}

impl Ctx<'_> {
    /// Who is acting: the command's `--as`, else `SHOGEN_SESSION`, else `operator`.
    pub fn actor(&self, flag: Option<&str>) -> String {
        resolve_actor(flag, std::env::var("SHOGEN_SESSION").ok().as_deref())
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
    let mut store = Store::open(home)?;
    let ctx = Ctx {
        home,
        project_flag: cli.project.as_deref(),
        json: cli.json,
    };
    match command {
        Command::Init { name } => project::init(&mut store, &ctx, name.as_deref()),
        Command::Project(sub) => project::run(&mut store, &ctx, sub),
        Command::Add(args) => item::add(&mut store, &ctx, args),
        Command::Edit(args) => item::edit(&mut store, &ctx, args),
        Command::List(args) => item::list(&store, &ctx, args),
        Command::Show(args) => item::show(&store, &ctx, args),
        Command::Ready(args) => board::ready(&store, &ctx, args),
        Command::Next(args) => board::next(&store, &ctx, args),
        Command::Status => board::status_cmd(&store, &ctx),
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
