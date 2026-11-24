//! Argument definitions and text rendering only: no SQL, no business rules.
//! This module belongs to the binary, so the library never sees clap.

pub mod project;
pub mod usage;

use std::path::Path;

use clap::{Parser, Subcommand};
use serde::Serialize;
use shogen::Error;
use shogen::output::{Render, to_json};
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
}

/// Run a subcommand and return what to print on stdout.
pub fn dispatch(cli: &Cli, command: &Command, home: &Path) -> Result<String, Error> {
    let mut store = Store::open(home)?;
    let ctx = project::Ctx {
        home,
        project_flag: cli.project.as_deref(),
        json: cli.json,
    };
    match command {
        Command::Init { name } => project::init(&mut store, &ctx, name.as_deref()),
        Command::Project(sub) => project::run(&mut store, &ctx, sub),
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
